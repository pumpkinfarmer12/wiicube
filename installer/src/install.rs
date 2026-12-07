//! The work: make the packs from the player's own Minecraft, then put WiiCube on the SD card, in
//! the computer or (over Wi-Fi) in the Wii U.
//!
//! Horizon's prepare step runs in a folder of its own in the computer's cache folder: it gets
//! research-lock.json and the exporters' sources (both in this program), Mojang's server.jar
//! (downloaded from Mojang, checked by its sha1) and the player's own copy of the game, and writes
//! the game's resources under `.local/`. wiicube-prepare makes the packs from those. Then the
//! card gets the app, the packs and `world/`, and the folder is deleted again (it is over 1 GB).

use std::fs;
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

use crate::ftp::{self, Ftp};

pub mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));
}

const JARS: &str = "https://piston-data.mojang.com/v1/objects";

/// What the work tells whoever is watching.
pub trait Report: Sync {
    /// What it is doing now, for the player.
    fn stage(&self, text: &str);
    /// A line of detail.
    fn log(&self, text: &str);
    /// How much is done, 0 to 1.
    fn progress(&self, done: f32);
}

/// The Minecraft version WiiCube is made for.
pub fn version() -> String {
    lock()["minecraft"]["version"].as_str().unwrap_or("?").to_string()
}

fn lock() -> serde_json::Value {
    let (_, bytes) = embedded::HORIZON.iter().find(|(name, _)| *name == "research-lock.json").unwrap();
    serde_json::from_slice(bytes).expect("research-lock.json")
}

/// Where the player's copy of this version is: the folder chosen, else the launchers' own.
pub fn find_minecraft(chosen: Option<&Path>) -> Option<PathBuf> {
    let files = horizon_prepare::artifacts::game_files(chosen, &version());
    (files.manifest.is_file() && files.client.is_file()).then_some(files.folder)
}

/// The cache folder the work happens in.
fn work_folder() -> PathBuf {
    let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let base = if cfg!(target_os = "macos") {
        home().join("Library/Caches")
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home)
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache"))
    };
    base.join("WiiCube")
}

/// Where WiiCube goes.
#[derive(Clone)]
pub enum Target {
    /// An SD card (or any folder standing in for one).
    Card(PathBuf),
    /// The card in a Wii U, over Wi-Fi through Aroma's FTPiiU plugin: its address.
    WiiU(String),
}

/// All of it. `minecraft` is the folder the player chose, if they did.
pub fn install(minecraft: Option<&Path>, target: &Target, report: &dyn Report) -> Result<(), String> {
    // What can fail at once does, before the long part.
    match target {
        Target::Card(card) => room(card)?,
        Target::WiiU(address) => reach(address)?.quit(),
    }
    let root = work_folder();
    report.log(&format!("working in {}", root.display()));
    // Over a gigabyte when done, and made again next time anyway: gone either way.
    let result = work(&root, minecraft, target, report);
    report.stage("Cleaning up");
    if let Err(e) = fs::remove_dir_all(&root) {
        report.log(&format!("couldn't delete {}: {e}", root.display()));
    }
    result?;
    report.progress(1.0);
    Ok(())
}

/// About what WiiCube takes on the card: the sounds (375 MB), the blocks (75 MB), the world data
/// (46 MB) and the app (10 MB), with some to spare.
pub const ON_CARD: u64 = 560 << 20;

/// Whether the card has room, counting what an older WiiCube there takes (it is replaced).
fn room(card: &Path) -> Result<(), String> {
    let Some(free) = free_space(card) else { return Ok(()) };
    let data = card.join("wiiu/wiicube");
    let ours = size(&card.join("wiiu/apps/wiicube/wiicube.wuhb")) + size(&data.join("blocks.pack")) + size(&data.join("sounds.pack")) + size(&data.join("world"));
    let need = ON_CARD.saturating_sub(ours);
    if free < need {
        return Err(format!("the SD card is too full: WiiCube needs {} MB free on it, and it has {} MB", need >> 20, free >> 20));
    }
    Ok(())
}

fn size(path: &Path) -> u64 {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => fs::read_dir(path).into_iter().flatten().flatten().map(|e| size(&e.path())).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

#[cfg(unix)]
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut stat) } == 0).then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// (Not looked at on Windows: writing says so if it is full.)
#[cfg(not(unix))]
pub fn free_space(_: &Path) -> Option<u64> {
    None
}

/// The Wii U at `address`, signed in, with its SD card where FTPiiU puts it.
fn reach(address: &str) -> Result<Ftp, String> {
    let mut ftp = Ftp::connect(address).map_err(|e| format!("couldn't reach the Wii U at {address}: {e}. Is it on, with FTPiiU in Aroma?"))?;
    if !ftp.is_wiiu() {
        return Err(format!("{address} answered, but it isn't a Wii U with FTPiiU"));
    }
    Ok(ftp)
}

fn work(root: &Path, minecraft: Option<&Path>, target: &Target, report: &dyn Report) -> Result<(), String> {
    let root = root.to_path_buf();
    unpack(&root).map_err(|e| format!("couldn't write to {}: {e}", root.display()))?;

    report.stage("Downloading Minecraft's server from Mojang");
    let server = root.join("server.jar");
    download_server(&server, report)?;

    report.stage(&format!("Making the game files from your Minecraft {}", version()));
    let options = horizon_prepare::Options {
        root: root.clone(),
        import: true,
        minecraft_dir: minecraft.map(Path::to_path_buf),
        server_jar: Some(server),
        java_home: None,
        inputs: Default::default(),
        output: None,
    };
    let log = |line: &str| report.log(line);
    let resources = horizon_prepare::prepare_with_progress(&options, &log, &|f| report.progress(0.05 + f * 0.45))?;
    report.stage("Copying the sounds");
    horizon_prepare::add_assets("sounds", &root, Some(&resources), options.minecraft_dir.as_deref(), &options.inputs, &log)?;
    let lacking = horizon_prepare::check(&root, &resources)?;
    if !lacking.is_empty() {
        return Err(format!("the game files aren't complete: {}", lacking.join("; ")));
    }
    report.progress(0.52);

    report.stage("Making WiiCube's packs");
    let packs = root.join("packs");
    let made = catch_unwind(AssertUnwindSafe(|| wiicube_prepare::make(&resources, &packs.join("blocks.pack"))));
    if let Err(panic) = made {
        let why = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()));
        return Err(format!("making the packs failed: {}", why.unwrap_or_default()));
    }
    report.progress(0.6);

    match target {
        Target::Card(card) => {
            report.stage("Writing to the SD card");
            write_card(card, &packs).map_err(|e| format!("couldn't write to the SD card: {e}"))?;
        }
        Target::WiiU(address) => {
            report.stage("Sending to your Wii U");
            let mut ftp = reach(address)?;
            send(&mut ftp, &packs, report).map_err(|e| format!("sending to the Wii U stopped: {e}"))?;
            ftp.quit();
        }
    }
    report.progress(0.99);
    Ok(())
}

/// `write_card`, over FTP: the same files, the same things left alone.
fn send(ftp: &mut Ftp, packs: &Path, report: &dyn Report) -> std::io::Result<()> {
    let sd = ftp::SD;
    for dir in ["wiiu", "wiiu/apps", "wiiu/apps/wiicube", "wiiu/wiicube"] {
        ftp.mkdir(&format!("{sd}/{dir}"))?;
    }
    // What goes, and where.
    let mut files: Vec<(String, Option<PathBuf>, u64)> = vec![("wiiu/apps/wiicube/wiicube.wuhb".into(), None, embedded::WUHB.len() as u64)];
    for name in ["blocks.pack", "sounds.pack"] {
        let path = packs.join(name);
        files.push((format!("wiiu/wiicube/{name}"), Some(path.clone()), fs::metadata(&path)?.len()));
    }
    let mut dirs = Vec::new();
    world_files(&packs.join("world"), "wiiu/wiicube/world", &mut dirs, &mut files)?;
    let total: u64 = files.iter().map(|f| f.2).sum();

    // world/ is all ours: made again each time.
    ftp.remove_tree(&format!("{sd}/wiiu/wiicube/world"))?;
    for dir in &dirs {
        ftp.mkdir(&format!("{sd}/{dir}"))?;
    }
    let mut done = 0u64;
    let mut told = 0u64;
    for (to, from, _) in &files {
        let mut sent = |n: usize| {
            done += n as u64;
            if done - told >= 4 << 20 || done == total {
                told = done;
                report.stage(&format!("Sending to your Wii U: {} of {} MB", done >> 20, total >> 20));
                report.progress(0.6 + 0.39 * done as f32 / total as f32);
            }
        };
        match from {
            Some(path) => ftp.put(&format!("{sd}/{to}"), fs::File::open(path)?, &mut sent)?,
            None => ftp.put(&format!("{sd}/{to}"), embedded::WUHB, &mut sent)?,
        }
    }
    let config = format!("{sd}/wiiu/wiicube/config.txt");
    if !ftp.exists(&config)? {
        ftp.put(&config, embedded::CONFIG, &mut |_| {})?;
    }
    Ok(())
}

/// The world folder's files, as (where on the card, where here, size), and its folders.
fn world_files(dir: &Path, on_card: &str, dirs: &mut Vec<String>, files: &mut Vec<(String, Option<PathBuf>, u64)>) -> std::io::Result<()> {
    dirs.push(on_card.to_string());
    let mut entries: Vec<_> = fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let to = format!("{on_card}/{}", entry.file_name().to_string_lossy());
        if path.is_dir() {
            world_files(&path, &to, dirs, files)?;
        } else {
            files.push((to, Some(path.clone()), entry.metadata()?.len()));
        }
    }
    Ok(())
}

/// What Horizon's prepare step reads from its folder.
fn unpack(root: &Path) -> std::io::Result<()> {
    for (name, bytes) in embedded::HORIZON {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        if fs::read(&path).ok().as_deref() != Some(*bytes) {
            fs::write(&path, bytes)?;
        }
    }
    Ok(())
}

fn sha1_hex(bytes: &[u8]) -> String {
    Sha1::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Mojang's server.jar for this version: the exporters need its data generators.
fn download_server(to: &Path, report: &dyn Report) -> Result<(), String> {
    let sha1 = lock()["minecraft"]["server_sha1"].as_str().ok_or("research-lock.json has no server_sha1")?.to_string();
    if fs::read(to).is_ok_and(|b| sha1_hex(&b) == sha1) {
        report.log("server.jar: already here");
        return Ok(());
    }
    let url = format!("{JARS}/{sha1}/server.jar");
    report.log(&format!("downloading {url}"));
    let failed = |e: &dyn std::fmt::Display| format!("couldn't download Minecraft's server from Mojang: {e}");
    let response = ureq::get(&url).call().map_err(|e| failed(&e))?;
    let size: usize = response.header("Content-Length").and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut reader = response.into_reader();
    // It is about 60 MB: what says it is far more isn't it.
    const MOST: usize = 256 << 20;
    let mut bytes = Vec::with_capacity(size.min(MOST));
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer).map_err(|e| failed(&e))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..n]);
        if bytes.len() > MOST {
            return Err(failed(&"it is far bigger than it should be"));
        }
        if size > 0 {
            report.progress(0.05 * bytes.len() as f32 / size as f32);
        }
    }
    if sha1_hex(&bytes) != sha1 {
        return Err("the server Mojang sent isn't the one expected (its sha1 differs)".into());
    }
    fs::write(to, bytes).map_err(|e| format!("couldn't save server.jar: {e}"))
}

/// The app into `wiiu/apps/wiicube`, the packs and `world/` into `wiiu/wiicube`. The player's
/// saves, sign-in and settings there are left as they are, and so is everything else on the card.
fn write_card(card: &Path, packs: &Path) -> std::io::Result<()> {
    let wiiu = card.join("wiiu");
    let apps = wiiu.join("apps/wiicube");
    let data = wiiu.join("wiicube");
    fs::create_dir_all(&apps)?;
    fs::create_dir_all(&data)?;
    write(&apps.join("wiicube.wuhb"), embedded::WUHB)?;
    for name in ["blocks.pack", "sounds.pack"] {
        write(&data.join(name), &fs::read(packs.join(name))?)?;
    }
    // world/ is all ours: made again each time.
    let world = data.join("world");
    if world.exists() {
        fs::remove_dir_all(&world)?;
    }
    copy_folder(&packs.join("world"), &world)?;
    let config = data.join("config.txt");
    if !config.exists() {
        write(&config, embedded::CONFIG)?;
    }
    forget_mac_files(&apps);
    forget_mac_files(&data);
    for ours in [wiiu.join("._wiicube"), wiiu.join("apps/._wiicube")] {
        let _ = fs::remove_file(ours);
    }
    Ok(())
}

/// Written beside it first, then put in its place, so a pulled card never has half a file under
/// the real name. The old one goes first: a card may not have room for both.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let new = path.with_extension("new");
    let _ = fs::remove_file(path);
    let written = (|| {
        let mut file = fs::File::create(&new)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&new, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&new);
        forget_mac_files(path.parent().unwrap());
    }
    written
}

/// A Mac keeps what it knows of a file in a `._` file beside it on a card like this (FAT): the
/// Wii U would see `._wiicube.wuhb` as another app. Only WiiCube's own are taken away.
fn forget_mac_files(folder: &Path) {
    let Ok(read) = fs::read_dir(folder) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            forget_mac_files(&path);
        } else if entry.file_name().to_string_lossy().starts_with("._") {
            let _ = fs::remove_file(&path);
        }
    }
}

fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            copy_folder(&path, &to.join(entry.file_name()))?;
        } else {
            write(&to.join(entry.file_name()), &fs::read(&path)?)?;
        }
    }
    Ok(())
}
