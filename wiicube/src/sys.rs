//! What a real console needs around the game: settings from the SD card, a log and crash file
//! there (nobody sees the OS console), an error screen that says what is wrong, and keeping the
//! worker threads off the core that draws.

use std::fs;
use std::io::Write;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cafe_sys::coreinit::{debug, thread};
use cafe_sys::vpad::Button;

use crate::controls::{ACTIONS, BUTTONS, Binds};
use crate::queue::{self, Sender};

pub const FOLDER: &str = "/vol/external01/wiiu/wiicube";
/// Where the app kept its files when it was called Horizon.
const OLD_FOLDER: &str = "/vol/external01/wiiu/horizon";

static LOG: OnceLock<Sender<Line>> = OnceLock::new();

enum Line {
    Text(String),
    /// Everything before this is on the card now.
    Written(Sender<()>),
}

// Space in the code for `espresso-atomics.py`, which works around a bug of the console's
// processor after the app is linked.
core::arch::global_asm!(
    ".section .text.espresso_stubs,\"ax\",@progbits",
    ".p2align 2",
    ".globl espresso_stubs",
    ".type espresso_stubs,@function",
    "espresso_stubs:",
    ".space 131072",
    ".size espresso_stubs, 131072",
    ".text",
);

unsafe extern "C" {
    fn espresso_stubs();
}

/// Says something on the OS console and in `log.txt`.
#[macro_export]
macro_rules! say {
    ($($t:tt)*) => { $crate::sys::log(format!($($t)*)) };
}

pub fn log(line: String) {
    println!("{line}");
    if let Some(log) = LOG.get() {
        let _ = log.send(Line::Text(line));
    }
}

/// Waits until what was said is on the card: before steps that could stop the console for good.
pub fn flush() {
    let (tx, rx) = queue::channel();
    if LOG.get().is_some_and(|log| log.send(Line::Written(tx)).is_ok()) {
        let _ = rx.recv_timeout(Duration::from_secs(1));
    }
}

/// Whether the other threads may work (not while the HOME menu has the console), and how many do.
static GATE: (Mutex<(bool, u32)>, Condvar) = (Mutex::new((true, 0)), Condvar::new());

/// Held by a thread while it works.
pub struct Work;

/// Asks to work, and waits while that may not be. While the system has the console, a game's threads
/// must lie still: what they touch may be the system's, and they get next to no time to do it in.
pub fn work() -> Work {
    let mut g = GATE.0.lock().unwrap();
    while !g.0 {
        g = GATE.1.wait(g).unwrap();
    }
    g.1 += 1;
    Work
}

impl Drop for Work {
    fn drop(&mut self) {
        if let Ok(mut g) = GATE.0.lock() {
            g.1 -= 1;
            GATE.1.notify_all();
        }
    }
}

/// For somebody at a long piece of work (holding a [`Work`]): lies still here while that is asked for.
pub fn breathe() {
    let mut g = GATE.0.lock().unwrap();
    if g.0 {
        return;
    }
    g.1 -= 1;
    GATE.1.notify_all();
    while !g.0 {
        g = GATE.1.wait(g).unwrap();
    }
    g.1 += 1;
}

/// Lets nobody begin anything, and waits until everybody has finished what they were at (or
/// breathes); false if somebody hasn't within 3 s.
pub fn rest() -> bool {
    let until = Instant::now() + Duration::from_millis(3000);
    let mut g = GATE.0.lock().unwrap();
    g.0 = false;
    while g.1 > 0 {
        let Some(left) = until.checked_duration_since(Instant::now()) else { return false };
        g = GATE.1.wait_timeout(g, left).unwrap().0;
    }
    true
}

pub fn wake() {
    GATE.0.lock().unwrap().0 = true;
    GATE.1.notify_all();
}

/// Moves what an older version left in `wiiu/horizon` to the new folder, before anything reads it.
/// The player's own files (settings, sign-in) win over the fresh ones a new package brings; for
/// the rest, what the new folder already has stays.
fn move_old() -> usize {
    const OWN: [&str; 3] = ["config.txt", "account.dat", "services.txt"];
    let Ok(old) = fs::read_dir(OLD_FOLDER) else { return 0 };
    let _ = fs::create_dir_all(FOLDER);
    let mut moved = 0;
    for entry in old.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let to = format!("{FOLDER}/{name}");
        if OWN.contains(&name.as_str()) {
            let _ = fs::remove_file(&to);
        }
        if !fs::exists(&to).unwrap_or(true) && fs::rename(entry.path(), &to).is_ok() {
            moved += 1;
        }
    }
    // Only if nothing is left in it.
    let _ = fs::remove_dir(OLD_FOLDER);
    moved
}

/// Starts the log file (written by its own thread: the SD card is slow) and makes a panic leave
/// `crash.txt` and show its message.
pub fn start() {
    horizon_cafe::start();
    // Not a panic: there is no memory for one.
    std::alloc::set_alloc_error_hook(|_| fatal(c"WiiCube stopped: out of memory."));
    // Used, so the linker keeps it.
    std::hint::black_box(espresso_stubs as *const ());
    let moved = move_old();
    let (tx, rx) = queue::channel::<Line>();
    let _ = LOG.set(tx);
    if moved > 0 {
        say!("moved {moved} files from wiiu/horizon");
    }
    let _ = thread("log").spawn(move || {
        // Above every busy thread: it mostly waits, and a log that stops when the cores are busy
        // tells nothing about what kept them busy.
        place(Core::Workers, 12);
        let _ = fs::create_dir_all(FOLDER);
        let path = format!("{FOLDER}/log.txt");
        // The last run's is kept: after a freeze, that is the one that tells.
        let before = format!("{FOLDER}/log-before.txt");
        let _ = fs::remove_file(&before);
        let _ = fs::rename(&path, &before);
        if fs::write(&path, "").is_err() {
            return;
        }
        while let Ok(line) = rx.recv() {
            let (mut text, mut asked) = (String::new(), Vec::new());
            for l in std::iter::once(line).chain(rx.try_iter()) {
                match l {
                    Line::Text(l) => {
                        text += &l;
                        text.push('\n');
                    }
                    Line::Written(tx) => asked.push(tx),
                }
            }
            // Closed every time, so it is on the card: the lines before a crash matter most.
            if !text.is_empty()
                && let Ok(mut file) = fs::OpenOptions::new().append(true).open(&path)
            {
                let _ = file.write_all(text.as_bytes());
            }
            for tx in asked {
                let _ = tx.send(());
            }
        }
    });
    std::panic::set_hook(Box::new(|info| {
        let who = std::thread::current().name().unwrap_or("?").to_string();
        let text = format!("WiiCube stopped ({who}): {info}");
        stop(&text);
    }));
}

/// Shows a message on the console's error screen and stops; the way out is holding POWER.
pub fn stop(message: &str) -> ! {
    println!("{message}");
    let _ = fs::write(format!("{FOLDER}/crash.txt"), message);
    fatal(&std::ffi::CString::new(message.replace('\0', " ")).unwrap_or_default())
}

fn fatal(text: &core::ffi::CStr) -> ! {
    // Cemu doesn't implement OSFatal and comes back from it.
    let fatal: unsafe extern "C" fn(*const core::ffi::c_char) -> ! = debug::fatal;
    let fatal: unsafe extern "C" fn(*const core::ffi::c_char) = unsafe { core::mem::transmute(fatal) };
    unsafe {
        fatal(text.as_ptr());
        cafe_sys::coreinit::exit::exit(1)
    }
}

/// A thread to start, with a name and a stack like a computer's. (A stack that is too small writes over other memory:
/// nothing on the console notices.)
pub fn thread(name: &str) -> std::thread::Builder {
    std::thread::Builder::new().name(name.into()).stack_size(2 << 20)
}

pub enum Core {
    /// The main thread's core: drawing and the game's ticks.
    Draw,
    /// The other two.
    Workers,
}

/// Seconds since the app started, for what threads tell each other.
pub fn seconds() -> u32 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs() as u32
}

/// Puts the current thread where it belongs. Cafe OS doesn't share a core between threads of the
/// same priority: a chunk being meshed on the drawing core would hold up frames until it is done.
/// Lower numbers run first; threads start at 16.
pub fn place(core: Core, priority: i32) {
    use thread::ThreadAttributes as A;
    let cores = match core {
        Core::Draw => A::AFFINITY_CPU1,
        Core::Workers => A(A::AFFINITY_CPU0.0 | A::AFFINITY_CPU2.0),
    };
    unsafe {
        let me = thread::get_current();
        thread::set_priority(me, thread::Priority(priority));
        thread::set_affinity(me, cores);
        // It counts from when the thread is next put on a core.
        if cores.0 & (A::AFFINITY_CPU0.0 << cafe_sys::coreinit::core::get_core_id()) == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// A server in the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub name: String,
    pub address: String,
}

impl Server {
    /// Host and port.
    pub fn split(&self) -> (String, u16) {
        horizon_protocol::server_status::split_address(&self.address).unwrap_or((self.address.clone(), 25565))
    }
}

/// `config.txt` on the SD card.
#[derive(Clone, Debug)]
pub struct Config {
    pub servers: Vec<Server>,
    /// Who the game is to Microsoft, if not what it was built with; only the file says it.
    pub microsoft_app: String,
    pub view_distance: i8,
    pub fov: f32,
    pub sensitivity: f32,
    pub invert_look: bool,
    /// 0 to 1.
    pub brightness: f32,
    pub view_bobbing: bool,
    pub clouds: bool,
    /// How loud each kind of sound is, as [`SOUNDS`] lists them.
    pub volumes: [f32; SOUNDS.len()],
    pub show_fps: bool,
    pub gamepad: GamePad,
    /// Sneaking and sprinting go on until pressed again.
    pub toggle_sneak: bool,
    pub toggle_sprint: bool,
    pub auto_jump: bool,
    pub swap_sticks: bool,
    pub binds: Binds,
    /// Screens say what the buttons do.
    pub hints: bool,
    /// How much speed changes the view, and how much a blow shakes it.
    pub fov_effects: f32,
    pub damage_tilt: f32,
    pub vignette: bool,
    /// All, some or few.
    pub particles: i32,
    pub attack_indicator: bool,
    /// How dark behind chat, and how big it is.
    pub chat_background: f32,
    pub chat_scale: f32,
}

/// What the GamePad shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum GamePad {
    /// The TV's picture, scaled down.
    Same,
    /// A picture of its own: sharper, at about twice the work.
    Sharp,
    /// The inventory and nothing else, always there; the TV never shows it.
    Inventory,
}

const GAMEPAD: [(GamePad, &str); 3] = [(GamePad::Same, "same"), (GamePad::Sharp, "sharp"), (GamePad::Inventory, "inventory")];

/// SoundSource: each kind of sound's name in `config.txt` and in Java's options.
pub const SOUNDS: [(&str, &str); 11] = [
    ("master", "Master Volume"),
    ("music", "Music"),
    ("jukebox", "Jukebox/Note Blocks"),
    ("weather", "Weather"),
    ("block", "Blocks"),
    ("hostile", "Hostile Creatures"),
    ("friendly", "Friendly Creatures"),
    ("player", "Players"),
    ("ambient", "Ambient/Environment"),
    ("voice", "Voice/Speech"),
    ("ui", "UI"),
];

/// What the settings file says before anyone changes it.
const TEMPLATE: &str = include_str!("config.txt");

/// A line's key and value; none for notes.
fn setting(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once('=')?;
    (!k.trim_start().starts_with('#')).then(|| (k.trim(), v.trim()))
}

impl Config {
    /// Reads the settings, writing the file with the defaults if there is none.
    pub fn load() -> Config {
        let path = format!("{FOLDER}/config.txt");
        let text = fs::read_to_string(&path).unwrap_or_else(|_| {
            let _ = fs::create_dir_all(FOLDER);
            let _ = fs::write(&path, TEMPLATE);
            TEMPLATE.into()
        });
        let get = |key: &str| text.lines().filter_map(setting).find(|(k, _)| *k == key).map(|(_, v)| v.to_string());
        let number = |key: &str, default: f32, lo: f32, hi: f32| get(key).and_then(|v| v.parse::<f32>().ok()).unwrap_or(default).clamp(lo, hi);
        let yes = |key: &str, default: bool| get(key).map_or(default, |v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "1" | "on"));
        let server = |v: &str| match v.rsplit_once(" @ ") {
            Some((n, a)) => Server { name: n.trim().into(), address: a.trim().into() },
            None => Server { name: "Minecraft Server".into(), address: v.into() },
        };
        Config {
            servers: text.lines().filter_map(setting).filter(|(k, v)| *k == "server" && !v.is_empty()).map(|(_, v)| server(v)).collect(),
            microsoft_app: get("microsoft_app").unwrap_or_default(),
            view_distance: number("view_distance", 8.0, 2.0, 12.0) as i8,
            fov: number("fov", 70.0, 30.0, 110.0),
            sensitivity: number("sensitivity", 1.0, 0.1, 5.0),
            invert_look: yes("invert_look", false),
            brightness: number("brightness", 50.0, 0.0, 100.0) / 100.0,
            view_bobbing: yes("view_bobbing", true),
            clouds: yes("clouds", true),
            volumes: std::array::from_fn(|i| number(&format!("{}_volume", SOUNDS[i].0), if i == 1 { 50.0 } else { 100.0 }, 0.0, 100.0) / 100.0),
            show_fps: yes("show_fps", false),
            gamepad: match get("gamepad") {
                Some(v) => GAMEPAD.iter().find(|g| g.1 == v).map_or(GamePad::Same, |g| g.0),
                // As it was called before.
                None if yes("sharp_gamepad", false) => GamePad::Sharp,
                None => GamePad::Same,
            },
            toggle_sneak: yes("toggle_sneak", false),
            toggle_sprint: yes("toggle_sprint", true),
            auto_jump: yes("auto_jump", false),
            swap_sticks: yes("swap_sticks", false),
            binds: Binds(std::array::from_fn(|i| {
                let (_, name, _, default) = ACTIONS[i];
                match get(&format!("button_{name}")) {
                    Some(v) => BUTTONS.iter().find(|b| b.1 == v).map_or(Button::NONE, |b| b.0),
                    None => default,
                }
            })),
            hints: yes("button_hints", true),
            fov_effects: number("fov_effects", 100.0, 0.0, 100.0) / 100.0,
            damage_tilt: number("damage_tilt", 100.0, 0.0, 100.0) / 100.0,
            vignette: yes("vignette", true),
            particles: number("particles", 0.0, 0.0, 2.0) as i32,
            attack_indicator: yes("attack_indicator", true),
            chat_background: number("chat_background", 50.0, 0.0, 100.0) / 100.0,
            chat_scale: number("chat_scale", 100.0, 50.0, 100.0) / 100.0,
        }
    }

    /// Writes the settings back, keeping the file's notes.
    pub fn save(&self) {
        let path = format!("{FOLDER}/config.txt");
        let text = fs::read_to_string(&path).unwrap_or_else(|_| TEMPLATE.into());
        let yes = |v: bool| if v { "yes" } else { "no" }.to_string();
        let percent = |v: f32| format!("{:.0}", v * 100.0);
        let servers: Vec<String> = self.servers.iter().map(|s| format!("{} @ {}", s.name, s.address)).collect();
        let mut values = vec![
            ("server", if servers.is_empty() { String::new() } else { servers.join("\nserver = ") }),
            ("view_distance", self.view_distance.to_string()),
            ("fov", format!("{:.0}", self.fov)),
            ("sensitivity", format!("{:.1}", self.sensitivity)),
            ("invert_look", yes(self.invert_look)),
            ("brightness", percent(self.brightness)),
            ("view_bobbing", yes(self.view_bobbing)),
            ("clouds", yes(self.clouds)),
            ("show_fps", yes(self.show_fps)),
            ("gamepad", GAMEPAD.iter().find(|g| g.0 == self.gamepad).map_or("same", |g| g.1).into()),
            ("toggle_sneak", yes(self.toggle_sneak)),
            ("toggle_sprint", yes(self.toggle_sprint)),
            ("auto_jump", yes(self.auto_jump)),
            ("swap_sticks", yes(self.swap_sticks)),
            ("button_hints", yes(self.hints)),
            ("fov_effects", percent(self.fov_effects)),
            ("damage_tilt", percent(self.damage_tilt)),
            ("vignette", yes(self.vignette)),
            ("particles", self.particles.to_string()),
            ("attack_indicator", yes(self.attack_indicator)),
            ("chat_background", percent(self.chat_background)),
            ("chat_scale", percent(self.chat_scale)),
        ];
        let mut values: Vec<(String, String)> = values.drain(..).map(|(k, v)| (k.to_string(), v)).collect();
        values.extend(SOUNDS.iter().zip(self.volumes).map(|(s, v)| (format!("{}_volume", s.0), percent(v))));
        values.extend(ACTIONS.iter().zip(self.binds.0).map(|(a, b)| (format!("button_{}", a.1), BUTTONS.iter().find(|n| n.0 == b).map_or("none", |n| n.1).into())));
        let mut out = String::new();
        for line in text.lines() {
            let key = setting(line).map(|(k, _)| k);
            match values.iter().position(|(k, _)| Some(k.as_str()) == key) {
                Some(i) => {
                    let (key, value) = values.remove(i);
                    out += &format!("{key} = {value}\n");
                }
                // The other servers are in the first one's place now.
                None if matches!(key, Some("server" | "sharp_gamepad" | "sound_volume")) => {}
                None => out += &format!("{line}\n"),
            }
        }
        for (key, value) in values {
            out += &format!("{key} = {value}\n");
        }
        if let Err(e) = fs::write(&path, out) {
            crate::say!("couldn't save the settings: {e}");
        }
    }
}

/// How long each part of a frame's work takes, for the log.
pub struct Parts {
    last: std::time::Instant,
    /// Each part's time, and its longest in one frame.
    sums: Vec<(&'static str, f32, f32)>,
}

impl Default for Parts {
    fn default() -> Parts {
        Parts { last: std::time::Instant::now(), sums: Vec::new() }
    }
}

impl Parts {
    pub fn start(&mut self) {
        self.last = std::time::Instant::now();
    }

    /// The part since the last one is over.
    pub fn done(&mut self, name: &'static str) {
        let now = std::time::Instant::now();
        let ms = now.duration_since(self.last).as_secs_f32() * 1000.0;
        self.last = now;
        match self.sums.iter_mut().find(|s| s.0 == name) {
            Some(s) => (s.1, s.2) = (s.1 + ms, s.2.max(ms)),
            None => self.sums.push((name, ms, ms)),
        }
    }

    /// Each part's time in an average frame; and in the worst, where that was long.
    pub fn tell(&self, frames: u32) -> String {
        let one = |&(n, ms, most): &(&str, f32, f32)| {
            let average = ms / frames.max(1) as f32;
            if most >= 4.0 && most > average * 2.0 { format!(" {n} {average:.2} (up to {most:.1})") } else { format!(" {n} {average:.2}") }
        };
        self.sums.iter().map(one).collect()
    }

    pub fn clear(&mut self) {
        self.sums.clear();
    }
}
