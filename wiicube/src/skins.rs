//! Players' skins: the game's own by their UUID, or the one their profile names, fetched from
//! Mojang's texture server and put in the entities' image where room was left for it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::queue::{self, Receiver, Sender};

/// How many skins there is room for, how many capes, and the game's own skins before them (slim, then wide).
pub const ROOM: usize = 160;
const CAPES: usize = 48;
const OWN: u16 = 18;
const HOST: &str = "textures.minecraft.net";
const SIDE: usize = 64;

/// DefaultPlayerSkin.get.
pub fn default(uuid: u128) -> u16 {
    let both = ((uuid >> 64) as u64) ^ uuid as u64;
    (((both >> 32) as i32) ^ both as i32).rem_euclid(i32::from(OWN)) as u16
}

/// Who wears what: the game's own until a fetched one is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Skin {
    own: u16,
    /// Its number among those heard of, and whether it is slim.
    fetched: Option<(u16, bool)>,
    cape: Option<u8>,
}

/// Skins come and go: there is no room for everybody's at once. These are by the number they were heard of with.
const HEARD: usize = 2048;
/// The room one is in, or:
const NOWHERE: u8 = 255;
const COMING: u8 = 254;
const NEVER: u8 = 253;
static ROOMS: [AtomicU8; HEARD] = [const { AtomicU8::new(NOWHERE) }; HEARD];
/// When each room's was last seen, in seconds.
static SEEN: [AtomicU32; ROOM] = [const { AtomicU32::new(0) }; ROOM];
static NOW: AtomicU32 = AtomicU32::new(1);
/// How long one is kept that nobody sees, and when there was last no room.
const KEPT: u32 = 15;
static FULL: AtomicU32 = AtomicU32::new(0);

pub fn now(seconds: u32) {
    NOW.store(seconds + 1, Ordering::Relaxed);
}

impl Skin {
    pub fn of(uuid: u128, textures: Option<&str>) -> Skin {
        let (fetched, cape) = textures.and_then(want).unwrap_or_default();
        Skin { own: default(uuid), fetched, cape }
    }

    /// Its number among the models made for every skin. Asks for it where it has to.
    pub fn number(self) -> u16 {
        let Some((heard, slim)) = self.fetched else { return self.own };
        match ROOMS[usize::from(heard)].load(Ordering::Acquire) {
            NOWHERE => bring(heard),
            COMING | NEVER => {}
            room => {
                SEEN[usize::from(room)].store(NOW.load(Ordering::Relaxed), Ordering::Relaxed);
                return OWN + u16::from(room) + if slim { ROOM as u16 } else { 0 };
            }
        }
        self.own
    }

    /// Its cape's number, once that is there.
    pub fn cape(self) -> Option<u8> {
        self.cape.filter(|n| CAPES_THERE[usize::from(*n)].load(Ordering::Acquire))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Skin,
    Cape,
}

static CAPES_THERE: [AtomicBool; CAPES] = [const { AtomicBool::new(false) }; CAPES];
static ASK: OnceLock<Mutex<Asked>> = OnceLock::new();

struct Job {
    kind: Kind,
    heard: u16,
    room: u8,
    path: String,
}

struct Asked {
    skins: HashMap<String, u16>,
    paths: Vec<String>,
    /// Whose skin is in each room.
    rooms: Vec<u16>,
    capes: HashMap<String, u8>,
    tx: Sender<Job>,
}

/// A fetched picture: the room it is for, and a skin's 64 × 64 pixels or a cape's 64 × 32.
pub struct Fetched {
    pub kind: Kind,
    pub room: u8,
    pub pixels: Vec<u8>,
    heard: u16,
}

/// Starts the threads that fetch; what they get comes back here.
pub fn start() -> Receiver<Fetched> {
    let (tx, jobs) = queue::channel::<Job>();
    let (out, fetched) = queue::channel();
    let _ = ASK.set(Mutex::new(Asked { skins: HashMap::new(), paths: Vec::new(), rooms: Vec::new(), capes: HashMap::new(), tx }));
    let jobs = Arc::new(Mutex::new(jobs));
    // A crowd, or a screen full of heads, comes sooner with a few at once.
    for _ in 0..3 {
        let (jobs, out) = (jobs.clone(), out.clone());
        let _ = crate::sys::thread("skins").spawn(move || {
            crate::sys::place(crate::sys::Core::Workers, 24);
            loop {
                let Some(job) = jobs.lock().ok().and_then(|j| j.recv().ok()) else { return };
                // Wi-Fi isn't there for every one of them at the first try.
                let mut got = fetch(&job.path);
                for wait in [1, 3, 6] {
                    if got.is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(wait));
                    got = fetch(&job.path);
                }
                let _work = crate::sys::work();
                match got.and_then(|png| if job.kind == Kind::Skin { decode(&png) } else { cape(&png) }) {
                    Ok(pixels) => {
                        let _ = out.send(Fetched { kind: job.kind, room: job.room, pixels, heard: job.heard });
                    }
                    Err(e) => {
                        crate::say!("no skin {}: {e}", job.path);
                        if job.kind == Kind::Skin {
                            ROOMS[usize::from(job.heard)].store(NEVER, Ordering::Release);
                        }
                    }
                }
            }
        });
    }
    fetched
}

impl Fetched {
    /// It is in the image: everybody may wear it.
    pub fn arrived(&self) {
        match self.kind {
            Kind::Skin => {
                SEEN[usize::from(self.room)].store(NOW.load(Ordering::Relaxed), Ordering::Relaxed);
                ROOMS[usize::from(self.heard)].store(self.room, Ordering::Release);
            }
            Kind::Cape => CAPES_THERE[usize::from(self.room)].store(true, Ordering::Release),
        }
    }
}

/// Has a skin fetched, into a room of its own or that of one long unseen.
fn bring(heard: u16) {
    let now = NOW.load(Ordering::Relaxed);
    if FULL.load(Ordering::Relaxed) == now {
        return;
    }
    let Some(mut a) = ASK.get().and_then(|a| a.lock().ok()) else { return };
    if ROOMS[usize::from(heard)].load(Ordering::Acquire) != NOWHERE {
        return;
    }
    let room = if a.rooms.len() < ROOM {
        a.rooms.push(heard);
        a.rooms.len() - 1
    } else {
        let there = |r: &usize| ROOMS[usize::from(a.rooms[*r])].load(Ordering::Acquire) as usize == *r;
        let seen = |r: usize| SEEN[r].load(Ordering::Relaxed);
        let Some(r) = (0..ROOM).filter(there).min_by_key(|r| seen(*r)).filter(|r| seen(*r) + KEPT < now) else {
            FULL.store(now, Ordering::Relaxed);
            return;
        };
        ROOMS[usize::from(a.rooms[r])].store(NOWHERE, Ordering::Release);
        a.rooms[r] = heard;
        r
    };
    ROOMS[usize::from(heard)].store(COMING, Ordering::Release);
    SEEN[room].store(now, Ordering::Relaxed);
    let path = a.paths[usize::from(heard)].clone();
    let _ = a.tx.send(Job { kind: Kind::Skin, heard, room: room as u8, path });
}

/// What a profile's `textures` name: the skin's number and whether it is slim, and the room for the cape
/// (asked for, if new).
fn want(textures: &str) -> Option<(Option<(u16, bool)>, Option<u8>)> {
    let v: serde_json::Value = serde_json::from_slice(&base64(textures)?).ok()?;
    let textures = &v["textures"];
    let mut asked = ASK.get()?.lock().ok()?;
    let a = &mut *asked;
    // Only a plain path on Mojang's host: whatever else a server writes there goes nowhere, and
    // nothing of it gets into the request.
    let path = |name: &str| {
        let p = textures[name]["url"].as_str()?.split_once("://")?.1.strip_prefix(HOST)?;
        (p.starts_with('/') && p.len() < 200 && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))).then(|| p.to_string())
    };
    let skin = path("SKIN").and_then(|p| match a.skins.get(&p) {
        Some(n) => Some(*n),
        None if a.paths.len() < HEARD => {
            let n = a.paths.len() as u16;
            a.paths.push(p.clone());
            a.skins.insert(p, n);
            Some(n)
        }
        None => None,
    });
    let cape = path("CAPE").and_then(|p| match a.capes.get(&p) {
        Some(n) => Some(*n),
        None if a.capes.len() < CAPES => {
            let room = a.capes.len() as u8;
            a.tx.send(Job { kind: Kind::Cape, heard: 0, room, path: p.clone() }).ok()?;
            a.capes.insert(p, room);
            Some(room)
        }
        None => None,
    });
    let slim = textures["SKIN"]["metadata"]["model"] == "slim";
    Some((skin.map(|s| (s, slim)), cape))
}

pub fn base64(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut n) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        (bits, n) = (bits << 6 | u32::from(v), n + 6);
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

fn fetch(path: &str) -> Result<Vec<u8>, String> {
    let words = |e: std::io::Error| e.to_string();
    let addr = std::net::ToSocketAddrs::to_socket_addrs(&(HOST, 80)).map_err(words)?.next().ok_or("no address")?;
    let mut c = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(words)?;
    // (There are no read timeouts on this system; only this thread waits.)
    c.write_all(format!("GET {path} HTTP/1.0\r\nHost: {HOST}\r\nConnection: close\r\n\r\n").as_bytes()).map_err(words)?;
    let mut all = Vec::new();
    c.take(1 << 20).read_to_end(&mut all).map_err(words)?;
    let head = all.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no answer")?;
    let status = all.split(|b| *b == b' ').nth(1).unwrap_or_default().to_vec();
    if status != b"200" {
        return Err(format!("answer {}", String::from_utf8_lossy(&status)));
    }
    Ok(all.split_off(head + 4))
}

/// Any PNG of 8 bits a channel as RGBA, with its width.
pub fn png(bytes: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let mut d = ::png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(::png::Transformations::normalize_to_color8() | ::png::Transformations::ALPHA);
    let mut reader = d.read_info().map_err(|e| e.to_string())?;
    if reader.info().width > 1024 || reader.info().height > 1024 {
        return Err("too big a picture".into());
    }
    let mut px = vec![0; reader.output_buffer_size().ok_or("too big a picture")?];
    let info = reader.next_frame(&mut px).map_err(|e| e.to_string())?;
    let px = match info.color_type {
        ::png::ColorType::Rgba => px,
        ::png::ColorType::GrayscaleAlpha => px.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        _ => return Err("strange colours".into()),
    };
    Ok((px, info.width as usize))
}

/// SkinTextureDownloader.processLegacySkin: the old half-height skins get their left arm and leg from
/// the right ones, and what is under the hat and jacket is never clear.
fn decode(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (px, w) = png(bytes)?;
    let h = px.len() / 4 / w.max(1);
    if w != SIDE || !matches!(h, 32 | 64) {
        return Err(format!("a skin {w} by {h}"));
    }
    let mut out = px;
    out.resize(SIDE * SIDE * 4, 0);
    if h == 32 {
        for (x, y, dx, dy, w, h) in [
            (4, 16, 16, 32, 4, 4), (8, 16, 16, 32, 4, 4), (0, 20, 24, 32, 4, 12), (4, 20, 16, 32, 4, 12), (8, 20, 8, 32, 4, 12), (12, 20, 16, 32, 4, 12),
            (44, 16, -8, 32, 4, 4), (48, 16, -8, 32, 4, 4), (40, 20, 0, 32, 4, 12), (44, 20, -8, 32, 4, 12), (48, 20, -16, 32, 4, 12), (52, 20, -8, 32, 4, 12i32),
        ] {
            for j in 0..h {
                for i in 0..w {
                    let from = (((y + j) * 64 + x + i) * 4) as usize;
                    let to = (((y + dy + j) * 64 + x + dx + w - 1 - i) * 4) as usize;
                    let p: [u8; 4] = out[from..from + 4].try_into().unwrap();
                    out[to..to + 4].copy_from_slice(&p);
                }
            }
        }
    }
    // doNotchTransparencyHack: old skins without a hat fill its place, which then isn't one.
    let hat = || (0..32).flat_map(|y| (32..64).map(move |x| (y * SIDE + x) * 4 + 3));
    if h == 32 && hat().all(|i| out[i] >= 128) {
        hat().for_each(|i| out[i] = 0);
    }
    for (x0, y0, x1, y1) in [(0, 0, 32, 16), (0, 16, 64, 32), (16, 48, 48, 64)] {
        for y in y0..y1 {
            for x in x0..x1 {
                out[(y * SIDE + x) * 4 + 3] = 255;
            }
        }
    }
    Ok(out)
}

/// A cape: 64 × 32, whatever more there is.
fn cape(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (px, w) = png(bytes)?;
    let h = px.len() / 4 / w.max(1);
    if w != SIDE || h < 32 {
        return Err(format!("a cape {w} by {h}"));
    }
    Ok(px[..SIDE * 32 * 4].to_vec())
}
