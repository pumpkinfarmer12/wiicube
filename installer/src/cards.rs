//! The SD cards plugged in: removable drives, the ones with Aroma on them first.

use std::fs;
use std::path::PathBuf;

#[derive(Clone, PartialEq)]
pub struct Card {
    pub name: String,
    pub path: PathBuf,
    /// Aroma is on it (`wiiu/environments/aroma`): it has been in a Wii U set up for homebrew.
    pub aroma: bool,
    /// WiiCube is on it already.
    pub wiicube: bool,
    /// Bytes free, where the system says.
    pub free: Option<u64>,
}

impl Card {
    pub fn at(path: PathBuf) -> Card {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
        Card {
            name,
            aroma: path.join("wiiu/environments/aroma").is_dir(),
            wiicube: path.join("wiiu/apps/wiicube").is_dir(),
            free: crate::install::free_space(&path),
            path,
        }
    }

    /// "WIIUSD — Aroma, 28.1 GB free"
    pub fn label(&self) -> String {
        let what = if self.wiicube {
            "WiiCube"
        } else if self.aroma {
            "Aroma"
        } else {
            "no Aroma"
        };
        match self.free {
            Some(free) => format!("{} — {what}, {} free", self.name, bytes(free)),
            None => format!("{} — {what}", self.name),
        }
    }
}

/// 28.1 GB, 512 MB.
pub fn bytes(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1} GB", n as f64 / (1u64 << 30) as f64)
    } else {
        format!("{} MB", n >> 20)
    }
}

/// The drives that could be an SD card.
pub fn find() -> Vec<Card> {
    let mut found: Vec<Card> = places().into_iter().map(Card::at).collect();
    found.sort_by_key(|c| (!c.wiicube, !c.aroma, c.name.to_lowercase()));
    found
}

fn places() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(windows) {
        for letter in b'D'..=b'Z' {
            let path = PathBuf::from(format!("{}:\\", letter as char));
            if fs::read_dir(&path).is_ok() {
                out.push(path);
            }
        }
        return out;
    }
    let user = std::env::var("USER").unwrap_or_default();
    let roots: Vec<PathBuf> = if cfg!(target_os = "macos") {
        vec!["/Volumes".into()]
    } else {
        vec![format!("/media/{user}").into(), format!("/run/media/{user}").into(), "/media".into()]
    };
    for root in roots {
        let Ok(read) = fs::read_dir(&root) else { continue };
        for entry in read.flatten() {
            let path = entry.path();
            // The Mac's own disk is in /Volumes too, as a link to /.
            let link = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
            if !link && path.is_dir() && !out.contains(&path) && !path.ends_with(&user) && writable_drive(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// Not one the system hides (the Mac's Recovery) or a read-only one (a mounted disk image).
#[cfg(target_os = "macos")]
fn writable_drive(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut stat) } != 0 {
        return false;
    }
    let flags = stat.f_flags as u64;
    flags & (libc::MNT_DONTBROWSE as u64 | libc::MNT_RDONLY as u64) == 0
}

#[cfg(not(target_os = "macos"))]
fn writable_drive(_: &std::path::Path) -> bool {
    true
}
