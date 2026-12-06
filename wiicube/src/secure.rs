//! Requests to Microsoft's and Mojang's services: HTTP over TLS, with everything in Rust (the
//! console's own libraries are too old for them). Each request is a connection of its own, for there
//! are few of them.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore};

use crate::queue;
use crate::sys;

/// What somebody answered.
pub struct Answer {
    pub status: u16,
    pub body: String,
}

impl Answer {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }
}

/// How far the console's clock is from everybody else's, in milliseconds: it is set by hand, and to
/// local time.
static AHEAD: Mutex<i64> = Mutex::new(0);

/// Milliseconds since 1970, as the services count them.
pub fn now() -> i64 {
    local() - AHEAD.lock().map_or(0, |a| *a)
}

fn local() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

// Randomness for the crates that ask by the older way; the newer has its own in horizon-cafe.
getrandom02::register_custom_getrandom!(random);

fn random(out: &mut [u8]) -> Result<(), getrandom02::Error> {
    horizon_protocol::crypto::random_bytes(out).map_err(|_| getrandom02::Error::UNSUPPORTED)
}

fn config() -> Result<Arc<ClientConfig>, String> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let c = ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(Arc::new(c))
        })
        .clone()
}

/// A connection that lies still while the system has the console, as long as nothing has come.
struct Wire<'a> {
    stream: &'a TcpStream,
    at_work: Option<sys::Work>,
}

impl Read for Wire<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.at_work = None;
        let mut s = self.stream;
        let got = s.read(buf);
        self.at_work = Some(sys::work());
        got
    }
}

impl Write for Wire<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut s = self.stream;
        s.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Asks for something and waits for the answer. An error is about the way there, in words for the
/// player, and never holds what was sent.
pub fn ask(method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Answer, String> {
    let (scheme, rest) = url.split_once("://").ok_or("a strange address")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    // Only the tests' own services are asked without TLS.
    let tls = scheme == "https";
    if !tls && !crate::DEMO {
        return Err("not a secure address".into());
    }
    let (name, port) = host.split_once(':').map_or((host, if tls { 443 } else { 80 }), |(n, p)| (n, p.parse().unwrap_or(0)));
    let wrong = |e: String| format!("Couldn't reach {name}: {e}");
    let at = (name, port).to_socket_addrs().map_err(|e| wrong(e.to_string()))?.find(|a| a.is_ipv4()).ok_or_else(|| wrong("no address".into()))?;
    let stream = Arc::new(TcpStream::connect_timeout(&at, Duration::from_secs(10)).map_err(|e| wrong(e.to_string()))?);
    // This system can't give up on a read by itself: somebody else has to hang up.
    let (done, wait) = queue::channel::<()>();
    let other = stream.clone();
    let _ = std::thread::Builder::new().name("patience".into()).stack_size(64 << 10).spawn(move || {
        if wait.recv_timeout(Duration::from_secs(25)) == Err(queue::RecvTimeoutError::Timeout) {
            let _ = other.shutdown(Shutdown::Both);
        }
    });
    let mut request = format!("{method} /{path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: wiicube\r\nAccept: application/json\r\nConnection: close\r\n");
    for (k, v) in headers {
        request += &format!("{k}: {v}\r\n");
    }
    if method != "GET" {
        request += &format!("Content-Length: {}\r\n", body.len());
    }
    request += "\r\n";
    request += body;
    let mut wire = Wire { stream: &stream, at_work: Some(sys::work()) };
    let mut all = Vec::new();
    let got = if tls {
        let to = ServerName::try_from(name.to_string()).map_err(|e| wrong(e.to_string()))?;
        let mut c = ClientConnection::new(config()?, to).map_err(|e| wrong(e.to_string()))?;
        let mut s = rustls::Stream::new(&mut c, &mut wire);
        s.write_all(request.as_bytes()).and_then(|()| read_all(&mut s, &mut all))
    } else {
        wire.write_all(request.as_bytes()).and_then(|()| read_all(&mut wire, &mut all))
    };
    drop(done);
    let _ = stream.shutdown(Shutdown::Both);
    match (got, parse(&all)) {
        (_, Some(a)) => Ok(a),
        (Err(e), _) => {
            let text = e.to_string();
            let clock = ["NotValidYet", "Expired", "not valid yet", "expired"].iter().any(|w| text.contains(w));
            Err(if clock { "The console's date is wrong. Set it in System Settings, then try again.".into() } else { wrong(text) })
        }
        _ => Err(wrong("half an answer".into())),
    }
}

/// Reads until the answer is whole, or nothing more comes.
fn read_all(from: &mut impl Read, all: &mut Vec<u8>) -> std::io::Result<()> {
    let mut part = [0; 4096];
    loop {
        match from.read(&mut part)? {
            0 => return Ok(()),
            n => all.extend_from_slice(&part[..n]),
        }
        if parse(all).is_some() || all.len() > 1 << 20 {
            return Ok(());
        }
    }
}

/// An answer, once it is all there.
fn parse(all: &[u8]) -> Option<Answer> {
    let end = all.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&all[..end]).ok()?;
    let rest = &all[end + 4..];
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let field = |name: &str| head.split("\r\n").skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim());
    let body = if field("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        let (mut out, mut at) = (Vec::new(), 0);
        loop {
            let line = at + rest.get(at..)?.windows(2).position(|w| w == b"\r\n")?;
            let size = std::str::from_utf8(&rest[at..line]).ok()?.split(';').next()?.trim();
            let size = usize::from_str_radix(size, 16).ok().filter(|s| *s <= 1 << 20)?;
            if size == 0 {
                break out;
            }
            out.extend_from_slice(rest.get(line + 2..line + 2 + size)?);
            at = line + 4 + size;
        }
    } else {
        match field("content-length") {
            Some(n) => rest.get(..n.parse().ok()?)?.to_vec(),
            None if matches!(status, 204 | 304) => Vec::new(),
            None => return None,
        }
    };
    if let Some(then) = field("date").and_then(date)
        && let Ok(mut a) = AHEAD.lock()
    {
        *a = local() - then;
    }
    Some(Answer { status, body: String::from_utf8_lossy(&body).into_owned() })
}

/// `Thu, 03 Dec 2026 10:20:30 GMT` in milliseconds since 1970.
fn date(text: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut words = text.split_once(", ")?.1.split(' ');
    let day: i64 = words.next()?.parse().ok()?;
    let month = words.next()?;
    let month = MONTHS.iter().position(|m| *m == month)? as i64 + 1;
    let year: i64 = words.next()?.parse().ok()?;
    let mut clock = words.next()?.split(':').map(|n| n.parse::<i64>().ok());
    let (h, m, s) = (clock.next()??, clock.next()??, clock.next()??);
    Some((((days(year, month, day) * 24 + h) * 60 + m) * 60 + s) * 1000)
}

/// `2026-12-03T10:20:30.123456Z` in milliseconds since 1970.
pub fn instant(text: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let seconds = ((days(n(0..4)?, n(5..7)?, n(8..10)?) * 24 + n(11..13)?) * 60 + n(14..16)?) * 60 + n(17..19)?;
    Some(seconds * 1000 + n(20..23).unwrap_or(0))
}

/// Days from 1970-01-01.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// Text as it goes into a form.
pub fn form(fields: &[(&str, &str)]) -> String {
    let plain = |t: &str| {
        t.bytes().fold(String::new(), |mut o, b| {
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
                _ => o += &format!("%{b:02X}"),
            }
            o
        })
    };
    fields.iter().map(|(k, v)| format!("{}={}", plain(k), plain(v))).collect::<Vec<_>>().join("&")
}
