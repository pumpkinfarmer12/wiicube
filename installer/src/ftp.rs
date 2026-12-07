//! Just enough FTP to put WiiCube on a Wii U's SD card over Wi-Fi, through Aroma's FTPiiU plugin
//! (ftpd underneath): port 21, empty credentials, the SD card at `/fs/vol/external01`.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where FTPiiU shows the SD card.
pub const SD: &str = "/fs/vol/external01";
/// FTPiiU's port. (WIICUBE_FTP_PORT changes it, for testing against a stand-in.)
fn port() -> u16 {
    std::env::var("WIICUBE_FTP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(21)
}

pub struct Ftp {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    host: IpAddr,
}

fn bad(text: String) -> io::Error {
    io::Error::other(text)
}

impl Ftp {
    /// Connects and signs in. `address` is "192.168.1.23", or with ":port".
    pub fn connect(address: &str) -> io::Result<Ftp> {
        Ftp::open(address, Duration::from_secs(60))
    }

    /// `connect`, waiting at most `wait` for each answer.
    fn open(address: &str, wait: Duration) -> io::Result<Ftp> {
        let address = address.trim();
        let with_port = if address.contains(':') { address.to_string() } else { format!("{address}:{}", port()) };
        let to: SocketAddr = with_port.to_socket_addrs()?.next().ok_or_else(|| bad(format!("no such address: {address}")))?;
        let stream = TcpStream::connect_timeout(&to, Duration::from_secs(4))?;
        stream.set_read_timeout(Some(wait))?;
        stream.set_write_timeout(Some(wait))?;
        let mut ftp = Ftp { reader: BufReader::new(stream.try_clone()?), writer: stream, host: to.ip() };
        match ftp.reply() {
            Ok((220, _)) => {}
            _ => return Err(bad("something answered there, but not like FTPiiU".into())),
        }
        let (code, _) = ftp.command("USER wiicube")?;
        if code == 331 {
            ftp.expect("PASS ", &[230, 202])?;
        } else if code != 230 {
            return Err(bad(format!("it didn't let us in ({code})")));
        }
        ftp.expect("TYPE I", &[200])?;
        Ok(ftp)
    }

    /// Whether this is a Wii U: its SD card is where FTPiiU puts it.
    pub fn is_wiiu(&mut self) -> bool {
        self.command(&format!("CWD {SD}")).is_ok_and(|(code, _)| code == 250)
    }

    /// A line of a reply. Anything answers on port 21 while we look for Wii Us: none gets to send
    /// more than a few KB a line.
    fn line(&mut self, into: &mut String) -> io::Result<usize> {
        (&mut self.reader).take(4096).read_line(into)
    }

    /// One reply, all its lines (at most a few hundred).
    fn reply(&mut self) -> io::Result<(u32, String)> {
        let mut line = String::new();
        if self.line(&mut line)? == 0 {
            return Err(bad("the Wii U closed the connection".into()));
        }
        let code: u32 = line.get(..3).and_then(|c| c.parse().ok()).ok_or_else(|| bad(format!("odd reply: {}", line.trim())))?;
        // "123-" goes on until "123 ".
        if line.as_bytes().get(3) == Some(&b'-') {
            let end = format!("{code} ");
            for lines in 0.. {
                let mut more = String::new();
                if self.line(&mut more)? == 0 || more.starts_with(&end) {
                    break;
                }
                if lines > 500 {
                    return Err(bad("too long a reply".into()));
                }
            }
        }
        Ok((code, line[3..].trim().to_string()))
    }

    fn command(&mut self, line: &str) -> io::Result<(u32, String)> {
        self.writer.write_all(format!("{line}\r\n").as_bytes())?;
        self.reply()
    }

    fn expect(&mut self, line: &str, ok: &[u32]) -> io::Result<String> {
        let (code, text) = self.command(line)?;
        if ok.contains(&code) {
            Ok(text)
        } else {
            let verb = line.split(' ').next().unwrap_or(line);
            Err(bad(format!("the Wii U said no to {verb} ({code} {text})")))
        }
    }

    /// A data connection, at the address we already talk to (whatever PASV says it is).
    fn passive(&mut self) -> io::Result<TcpStream> {
        let text = self.expect("PASV", &[227])?;
        let inside = text.split(['(', ')']).nth(1).ok_or_else(|| bad(format!("odd PASV reply: {text}")))?;
        let n: Vec<u16> = inside.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        if n.len() != 6 {
            return Err(bad(format!("odd PASV reply: {text}")));
        }
        let stream = TcpStream::connect_timeout(&SocketAddr::new(self.host, n[4] * 256 + n[5]), Duration::from_secs(10))?;
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        stream.set_write_timeout(Some(Duration::from_secs(60)))?;
        Ok(stream)
    }

    /// Makes a folder; one that is there already is fine.
    pub fn mkdir(&mut self, path: &str) -> io::Result<()> {
        let (code, text) = self.command(&format!("MKD {path}"))?;
        if code == 257 || self.command(&format!("CWD {path}"))?.0 == 250 {
            Ok(())
        } else {
            Err(bad(format!("couldn't make {path} ({code} {text})")))
        }
    }

    /// Whether a file is there.
    pub fn exists(&mut self, path: &str) -> io::Result<bool> {
        Ok(self.command(&format!("SIZE {path}"))?.0 == 213)
    }

    /// Writes a file: beside it first, then in its place, like on a card.
    pub fn put(&mut self, path: &str, mut from: impl Read, sent: &mut dyn FnMut(usize)) -> io::Result<()> {
        let new = format!("{path}.new");
        let mut data = self.passive()?;
        self.expect(&format!("STOR {new}"), &[125, 150])?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let n = from.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            data.write_all(&buffer[..n])?;
            sent(n);
        }
        data.flush()?;
        drop(data);
        self.expect_reply(&[226, 250])?;
        let _ = self.command(&format!("DELE {path}"))?;
        self.expect(&format!("RNFR {new}"), &[350])?;
        self.expect(&format!("RNTO {path}"), &[250])?;
        Ok(())
    }

    fn expect_reply(&mut self, ok: &[u32]) -> io::Result<()> {
        let (code, text) = self.reply()?;
        if ok.contains(&code) { Ok(()) } else { Err(bad(format!("the Wii U didn't take the file ({code} {text})"))) }
    }

    /// What is in a folder: names, and which are folders.
    fn list(&mut self, dir: &str) -> io::Result<Vec<(String, bool)>> {
        let mut data = self.passive()?;
        let (code, text) = self.command(&format!("MLSD {dir}"))?;
        if code != 125 && code != 150 {
            return if code == 550 { Ok(Vec::new()) } else { Err(bad(format!("couldn't list {dir} ({code} {text})"))) };
        }
        let mut body = String::new();
        (&mut data).take(16 << 20).read_to_string(&mut body)?;
        drop(data);
        self.expect_reply(&[226, 250])?;
        Ok(body
            .lines()
            .filter_map(|line| {
                let (facts, name) = line.split_once(' ')?;
                let kind = facts.split(';').find_map(|f| f.to_ascii_lowercase().strip_prefix("type=").map(str::to_string))?;
                // Never "." or "..", or a name with a slash: deleting a folder stays inside it.
                let plain = !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\r', '\n']);
                (plain && (kind == "file" || kind == "dir")).then(|| (name.to_string(), kind == "dir"))
            })
            .collect())
    }

    /// Deletes a folder and all in it. One that isn't there is fine.
    pub fn remove_tree(&mut self, dir: &str) -> io::Result<()> {
        for (name, is_dir) in self.list(dir)? {
            let path = format!("{dir}/{name}");
            if is_dir {
                self.remove_tree(&path)?;
            } else {
                self.expect(&format!("DELE {path}"), &[250])?;
            }
        }
        let _ = self.command(&format!("RMD {dir}"))?;
        Ok(())
    }

    pub fn quit(mut self) {
        let _ = self.command("QUIT");
    }
}

/// This computer's address on the local network (no packet is sent to find it).
fn local_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

/// The Wii Us on this network with FTPiiU on: every address beside this computer's whose port 21
/// answers like ftpd and has the SD card where FTPiiU puts it.
pub fn find() -> Vec<String> {
    let Some(me) = local_address() else { return Vec::new() };
    let [a, b, c, _] = me.octets();
    let found = Arc::new(Mutex::new(Vec::new()));
    let mut threads = Vec::new();
    for chunk in (1..=254u8).collect::<Vec<_>>().chunks(32) {
        let (chunk, found) = (chunk.to_vec(), found.clone());
        threads.push(std::thread::spawn(move || {
            for d in chunk {
                let ip = Ipv4Addr::new(a, b, c, d);
                let to = SocketAddr::new(IpAddr::V4(ip), port());
                if TcpStream::connect_timeout(&to, Duration::from_millis(250)).is_err() {
                    continue;
                }
                if let Ok(mut ftp) = Ftp::open(&to.to_string(), Duration::from_secs(2))
                    && ftp.is_wiiu()
                {
                    ftp.quit();
                    found.lock().unwrap().push((d, if port() == 21 { ip.to_string() } else { to.to_string() }));
                }
            }
        }));
    }
    for t in threads {
        let _ = t.join();
    }
    let mut found = found.lock().unwrap().clone();
    found.sort();
    found.into_iter().map(|(_, a)| a).collect()
}
