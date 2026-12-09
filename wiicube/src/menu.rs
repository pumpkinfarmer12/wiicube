//! Java's menus: the title screen, the list of servers, the options, the game menu and the screens
//! about a connection. Buttons and sliders are its own sprites, in its own places as far as the
//! GamePad's screen has room.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use horizon_core::nbt::{JavaString, Tag};

use crate::account::{self, Step};
use crate::controls::{self, ACTIONS, Binds, Controls};
use crate::sys::{Config, GamePad, SOUNDS, Server};
use crate::text::{Words, rich};
use crate::ui::{Canvas, HEIGHT, WHITE, WIDTH};

#[derive(Clone, PartialEq, Debug)]
pub enum Page {
    Title,
    Servers,
    /// A server being added (no number) or changed.
    Edit(Option<usize>),
    Options,
    /// Who plays: signing in and out, and the name for servers that don't check.
    Account,
    Video,
    Controls,
    /// Which button does what; while one is being chosen, for which action.
    Buttons(Option<usize>),
    Sounds,
    Chat,
    Access,
    /// Credits & Attribution.
    Attribution,
    /// The game menu.
    Pause,
    /// Single player's world, played in survival or creative.
    Mode,
    Connecting,
    /// The server sends the player elsewhere.
    Reconfiguring,
    /// Single player's world being left.
    Saving,
    /// Why there is no connection.
    Lost(String),
    /// What killed the player.
    Dead { why: String, score: i32, hardcore: bool },
}

/// What is to be done.
pub enum Wish {
    Join(Server),
    /// Single player: in creative, or survival.
    Play(bool),
    Resume,
    Leave,
    Respawn,
    /// Type something: the prompt, what is there, how much fits, what it is for.
    Type(&'static str, String, usize, Typing),
    /// The settings changed.
    Save,
    /// What the server added to the game menu.
    Custom,
    Advancements,
    Statistics,
    /// The credits, without the poem.
    Credits,
    /// A page on the web.
    Link(&'static str),
    /// Back to the console's own menu.
    Quit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Typing {
    Chat,
    Search,
    ServerName,
    ServerAddress,
    /// The anvil's item.
    ItemName,
    SignLine,
    /// A field of the server's dialog.
    Dialog,
    /// A page of a book, or what it is called.
    BookPage,
    BookTitle,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Id {
    /// Not there yet.
    Singleplayer,
    Attribution,
    Credits,
    Attributions,
    Licenses,
    Quit,
    Multiplayer,
    Options,
    Done,
    Join,
    Add,
    Edit,
    Delete,
    Refresh,
    Server(usize),
    EditName,
    EditAddress,
    Fov,
    Account,
    SignIn,
    SignOut,
    Video,
    Controls,
    Sounds,
    ViewDistance,
    Brightness,
    Bobbing,
    Clouds,
    Fps,
    GamePad,
    Vignette,
    Particles,
    Attack,
    Chat,
    Access,
    Sensitivity,
    Invert,
    ToggleSneak,
    ToggleSprint,
    AutoJump,
    SwapSticks,
    Hints,
    Buttons,
    Bind(usize),
    ResetBinds,
    Volume(usize),
    FovEffects,
    Tilt,
    ChatBack,
    ChatScale,
    Custom,
    Advancements,
    Statistics,
    Resume,
    Leave,
    Respawn,
    Title,
    Survival,
    Creative,
}

enum Look {
    Button,
    /// How far along it is, 0 to 1.
    Slider(f32),
    /// A server in the list.
    Row,
    Field,
}

struct Widget {
    id: Id,
    at: [f32; 4],
    label: String,
    look: Look,
    on: bool,
}

/// What a server said about itself.
#[derive(Clone, Default)]
pub struct Status {
    /// None while asking.
    pub answer: Option<Result<(String, String, u32), String>>,
}

pub struct Front {
    pub page: Page,
    /// The page that Options and the like go back to.
    under: Vec<Page>,
    focus: usize,
    chosen: usize,
    draft: Server,
    statuses: Arc<Mutex<Vec<Status>>>,
    asked: Option<Instant>,
    splash: String,
    since: Instant,
    /// The first row shown of a long list.
    row: usize,
    /// The slider under the finger.
    dragged: Option<Id>,
    /// What the server's button in the game menu says, if there is one.
    pub custom: Option<String>,
    /// Playing single player.
    pub alone: bool,
}

/// Asks a server for its message of the day, players and how long it takes to answer.
fn ask(server: &Server) -> Result<(String, String, u32), String> {
    use std::io::Write;
    let (host, port) = server.split();
    let words = |e: &dyn std::fmt::Display| e.to_string();
    let addr = std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port)).map_err(|_| "Can't resolve hostname".to_string())?.next().ok_or("Can't resolve hostname")?;
    let start = Instant::now();
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|_| "Can't connect to server".to_string())?;
    stream.write_all(&horizon_protocol::server_status::request(&host, port)).map_err(|e| words(&e))?;
    let answer = horizon_protocol::server_status::read_answer(&mut stream)?;
    let took = start.elapsed().as_millis() as u32;
    let v: serde_json::Value = serde_json::from_str(&answer).map_err(|e| words(&e))?;
    let n = |k: &str| v["players"][k].as_i64().unwrap_or(0);
    let version = v["version"]["protocol"].as_i64().unwrap_or(0);
    let players = if version == i64::from(horizon_protocol::PROTOCOL_VERSION) {
        format!("§7{}§8/§7{}", n("online"), n("max"))
    } else {
        format!("§c{}", v["version"]["name"].as_str().unwrap_or("Another version"))
    };
    Ok((rich(&tag(&v["description"]), &Words::new()), players, took))
}

/// JSON text as the tag a server sends in play.
pub fn tag(v: &serde_json::Value) -> Tag {
    use serde_json::Value as V;
    match v {
        V::String(s) => Tag::String(JavaString::from(s.as_str())),
        V::Bool(b) => Tag::Byte(i8::from(*b)),
        V::Number(n) => Tag::Int(n.as_i64().unwrap_or(0) as i32),
        V::Array(a) => Tag::List(a.iter().map(tag).collect()),
        V::Object(o) => Tag::Compound(o.iter().map(|(k, v)| (JavaString::from(k.as_str()), tag(v))).collect()),
        V::Null => Tag::String(JavaString::from("")),
    }
}

const GREY: [u8; 4] = [160, 160, 160, 255];

/// Single player isn't ready for the console yet: only builds that ask for it
/// (`WIICUBE_SINGLE_PLAYER=1`, or a demo build) show it.
pub const SINGLE_PLAYER: bool = option_env!("WIICUBE_SINGLE_PLAYER").is_some() || option_env!("WIICUBE_DEMO").is_some();

/// Who is signed in, or what is to be done for it.
fn draw_account(c: &mut Canvas) {
    let mid = (WIDTH / 2.0).floor();
    let dots = ["O o o", "o O o", "o o O", "o O o"][(c.now * 3.3) as usize % 4];
    let lines = |c: &mut Canvas, text: &str, y: f32, color| {
        for (i, l) in c.wrap(text, 320.0).iter().take(6).enumerate() {
            c.centred(l, y + i as f32 * 10.0, color);
        }
    };
    match account::step() {
        Step::Code(code) => {
            // The picture on the left, with the quiet rim that cameras want.
            let (side, dark) = (&code.picture.0, &code.picture.1);
            let size = (150 / (side + 8)).max(2) as f32;
            let all = (side + 8) as f32 * size;
            let (x, y) = ((mid - 24.0 - all).floor(), (119.0 - all / 2.0).floor());
            c.rect(x, y, all, all, WHITE);
            for row in 0..*side {
                let mut from = 0;
                while from < *side {
                    let here = dark[row * side + from];
                    let n = (from..*side).take_while(|i| dark[row * side + i] == here).count();
                    if here {
                        c.rect(x + (from + 4) as f32 * size, y + (row + 4) as f32 * size, n as f32 * size, size, [0, 0, 0, 255]);
                    }
                    from += n;
                }
            }
            let x = mid - 8.0;
            c.text("Scan this with your phone, or open", x, 52.0, GREY);
            c.text(&code.link, x, 64.0, WHITE);
            c.text("on a phone or computer, and type", x, 84.0, GREY);
            c.scaled(x, 98.0, 3.0, 0.0, |c| c.text(&code.code, 0.0, 0.0, [255, 255, 85, 255]));
            c.text("Then sign in there. Your password", x, 134.0, GREY);
            c.text("never goes through this console.", x, 144.0, GREY);
            let left = code.until.saturating_duration_since(Instant::now()).as_secs();
            c.text(&format!("Waiting... {}:{:02}", left / 60, left % 60), x, 164.0, GREY);
        }
        Step::Asking => {
            c.centred("Asking Microsoft for a code...", HEIGHT / 2.0 - 20.0, WHITE);
            c.centred(dots, HEIGHT / 2.0 - 6.0, [128, 128, 128, 255]);
        }
        Step::Checking(what) => {
            c.centred(what, HEIGHT / 2.0 - 20.0, WHITE);
            c.centred(dots, HEIGHT / 2.0 - 6.0, [128, 128, 128, 255]);
        }
        Step::Failed(why) => {
            c.centred("Couldn't sign in", 56.0, [255, 85, 85, 255]);
            lines(c, &why, 74.0, WHITE);
        }
        Step::None => match account::me() {
            Some((name, _)) => {
                c.centred("Signed in as", 78.0, GREY);
                let w = c.width(&name);
                c.scaled(mid, 92.0, 2.0, 0.0, |c| c.text(&name, (-w / 2.0).floor(), 0.0, WHITE));
                lines(c, "You can join any server, also those that check Microsoft accounts (online mode).", 124.0, GREY);
            }
            None => {
                c.centred("Not signed in", 56.0, WHITE);
                let text = match account::possible() {
                    true => "To play, sign in with the Microsoft account that owns Minecraft: Java Edition. You can then join any server, also those that check accounts (online mode).",
                    false => "This WiiCube has no Microsoft app ID yet, so nobody can sign in or play. MICROSOFT SIGN-IN.txt says how to get one.",
                };
                lines(c, text, 74.0, GREY);
            }
        },
    }
}

impl Front {
    pub fn new() -> Front {
        // A different line each start; the clock is random enough.
        let lines: Vec<&str> = SPLASHES.lines().collect();
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as usize);
        Front {
            page: Page::Title,
            under: Vec::new(),
            focus: 0,
            chosen: 0,
            draft: Server { name: String::new(), address: String::new() },
            statuses: Arc::default(),
            asked: None,
            splash: lines[(n / 7) % lines.len()].into(),
            since: Instant::now(),
            row: 0,
            custom: None,
            dragged: None,
            alone: false,
        }
    }

    /// Goes to a page; `under` is kept to come back to.
    pub fn open(&mut self, page: Page) {
        let old = std::mem::replace(&mut self.page, page);
        self.under.push(old);
        self.focus = 0;
        self.since = Instant::now();
        if self.page == Page::Servers {
            self.asked = None;
        }
    }

    /// Goes to a page that leads nowhere back.
    pub fn show(&mut self, page: Page) {
        self.under.clear();
        (self.page, self.focus, self.since) = (page, 0, Instant::now());
    }

    fn back(&mut self) {
        if self.page == Page::Account {
            account::cancel();
        }
        self.page = self.under.pop().unwrap_or(Page::Title);
        self.focus = 0;
    }

    /// Joins a server, or goes where one signs in if that comes first.
    fn join(&mut self, config: &Config, i: usize) -> Option<Wish> {
        if account::player().is_err() {
            self.open(Page::Account);
            return None;
        }
        config.servers.get(i).cloned().map(Wish::Join)
    }

    /// Takes what was typed.
    pub fn typed(&mut self, what: Typing, text: String, config: &mut Config) {
        match what {
            Typing::ServerName => self.draft.name = text.trim().into(),
            Typing::ServerAddress => self.draft.address = text.trim().into(),
            _ => {}
        }
        config.save();
    }

    fn refresh(&mut self, config: &Config) {
        self.asked = Some(Instant::now());
        let list = Arc::new(Mutex::new(vec![Status::default(); config.servers.len()]));
        self.statuses = list.clone();
        for (i, s) in config.servers.iter().take(8).cloned().enumerate() {
            let list = list.clone();
            let _ = std::thread::Builder::new().name("ping".into()).stack_size(256 << 10).spawn(move || {
                crate::sys::place(crate::sys::Core::Workers, 17);
                let answer = ask(&s);
                let _work = crate::sys::work();
                if let Some(to) = list.lock().unwrap().get_mut(i) {
                    to.answer = Some(answer);
                }
            });
        }
    }

    fn widgets(&self, config: &Config) -> Vec<Widget> {
        let mut out = Vec::new();
        let mid = (WIDTH / 2.0).floor();
        let mut add = |id: Id, x: f32, y: f32, w: f32, label: String, look: Look| {
            let h = if matches!(look, Look::Row) { 36.0 } else { 20.0 };
            out.push(Widget { id, at: [x, y, w, h], label, look, on: true });
        };
        // Two columns of 150, as OptionsScreen has them.
        let two = |i: usize, top: f32| (mid - 155.0 + (i % 2) as f32 * 160.0, top + (i / 2) as f32 * 24.0);
        match &self.page {
            Page::Title => {
                let y = (HEIGHT / 4.0 + 48.0).floor();
                if SINGLE_PLAYER {
                    add(Id::Singleplayer, mid - 100.0, y, 200.0, "Singleplayer".into(), Look::Button);
                    add(Id::Multiplayer, mid - 100.0, y + 24.0, 200.0, "Multiplayer".into(), Look::Button);
                } else {
                    add(Id::Multiplayer, mid - 100.0, y + 12.0, 200.0, "Multiplayer".into(), Look::Button);
                }
                add(Id::Options, mid - 100.0, y + 60.0, 98.0, "Options...".into(), Look::Button);
                add(Id::Quit, mid + 2.0, y + 60.0, 98.0, "Quit Game".into(), Look::Button);
            }
            Page::Servers => {
                for (i, s) in config.servers.iter().enumerate().skip(self.first()).take(3) {
                    add(Id::Server(i), mid - 152.0, 36.0 + (i - self.first()) as f32 * 40.0, 305.0, s.name.clone(), Look::Row);
                }
                let y = HEIGHT - 54.0;
                add(Id::Join, mid - 154.0, y, 100.0, "Join Server".into(), Look::Button);
                add(Id::Add, mid - 50.0, y, 100.0, "Add Server".into(), Look::Button);
                add(Id::Edit, mid + 54.0, y, 100.0, "Edit".into(), Look::Button);
                add(Id::Delete, mid - 154.0, y + 24.0, 100.0, "Delete".into(), Look::Button);
                add(Id::Refresh, mid - 50.0, y + 24.0, 100.0, "Refresh".into(), Look::Button);
                add(Id::Done, mid + 54.0, y + 24.0, 100.0, "Back".into(), Look::Button);
            }
            Page::Edit(_) => {
                add(Id::EditName, mid - 100.0, 66.0, 200.0, self.draft.name.clone(), Look::Field);
                add(Id::EditAddress, mid - 100.0, 106.0, 200.0, self.draft.address.clone(), Look::Field);
                add(Id::Join, mid - 100.0, 150.0, 200.0, "Done".into(), Look::Button);
                add(Id::Done, mid - 100.0, 174.0, 200.0, "Cancel".into(), Look::Button);
            }
            Page::Options => {
                let fov = match config.fov as i32 {
                    70 => "Normal".into(),
                    110 => "Quake Pro".to_string(),
                    n => n.to_string(),
                };
                let (x, y) = two(0, 44.0);
                add(Id::Fov, x, y, 150.0, format!("FOV: {fov}"), Look::Slider((config.fov - 30.0) / 80.0));
                let (x, y) = two(1, 44.0);
                add(Id::Account, x, y, 150.0, format!("Account: {}", account::player().map_or("Not signed in".into(), |p| p.0)), Look::Button);
                let list = [(Id::Sounds, "Music & Sounds..."), (Id::Video, "Video Settings..."), (Id::Controls, "Controls..."), (Id::Chat, "Chat Settings..."), (Id::Access, "Accessibility Settings..."), (Id::Attribution, "Credits & Attribution...")];
                for (i, (id, label)) in list.into_iter().enumerate() {
                    let (x, y) = two(i, 80.0);
                    add(id, x, y, 150.0, label.into(), Look::Button);
                }
                add(Id::Done, mid - 100.0, HEIGHT - 28.0, 200.0, "Done".into(), Look::Button);
            }
            Page::Attribution => {
                // CreditsAndAttributionScreen: three in a column, eight apart, in the middle.
                let top = (HEIGHT / 2.0).floor() - 38.0;
                let list = [(Id::Credits, "Credits"), (Id::Attributions, "Attribution"), (Id::Licenses, "Licenses")];
                for (i, (id, label)) in list.into_iter().enumerate() {
                    add(id, mid - 105.0, top + i as f32 * 28.0, 210.0, label.into(), Look::Button);
                }
                add(Id::Done, mid - 100.0, HEIGHT - 28.0, 200.0, "Done".into(), Look::Button);
            }
            Page::Account => {
                let y = HEIGHT - 28.0;
                match (account::step(), account::me()) {
                    // Signing out isn't what is pressed by mistake.
                    (Step::None, Some(_)) => {
                        add(Id::Done, mid + 4.0, y, 150.0, "Done".into(), Look::Button);
                        add(Id::SignOut, mid - 154.0, y, 150.0, "Sign Out".into(), Look::Button);
                    }
                    (Step::None | Step::Failed(_), _) => {
                        let again = matches!(account::step(), Step::Failed(_));
                        add(Id::SignIn, mid - 100.0, 132.0, 200.0, if again { "Try Again" } else { "Sign in with Microsoft" }.into(), Look::Button);
                        add(Id::Done, mid - 100.0, y, 200.0, "Done".into(), Look::Button);
                    }
                    _ => add(Id::Done, mid - 100.0, y, 200.0, "Cancel".into(), Look::Button),
                }
            }
            Page::Buttons(_) => {
                for i in self.row..(self.row + BINDS_SHOWN).min(ACTIONS.len()) {
                    let waits = self.page == Page::Buttons(Some(i));
                    let label = controls::name(config.binds.0[i]);
                    add(Id::Bind(i), mid + 45.0, 36.0 + (i - self.row) as f32 * 21.0, 110.0, if waits { format!("> §n{label}§r <") } else { label.into() }, Look::Button);
                }
                add(Id::ResetBinds, mid - 154.0, HEIGHT - 28.0, 150.0, "Reset Keys".into(), Look::Button);
                add(Id::Done, mid + 4.0, HEIGHT - 28.0, 150.0, "Done".into(), Look::Button);
            }
            Page::Video | Page::Controls | Page::Sounds | Page::Chat | Page::Access => {
                for (i, (id, label, slide)) in self.options(config).into_iter().enumerate() {
                    // The master volume is as wide as both columns, and the rest go on below it.
                    let wide = self.page == Page::Sounds && i == 0;
                    let (x, y) = two(if self.page == Page::Sounds && i > 0 { i + 1 } else { i }, 40.0);
                    add(id, x, y, if wide { 310.0 } else { 150.0 }, label, slide.map_or(Look::Button, Look::Slider));
                }
                add(Id::Done, mid - 100.0, HEIGHT - 28.0, 200.0, "Done".into(), Look::Button);
            }
            Page::Pause => {
                let mut y = (HEIGHT / 4.0).floor();
                add(Id::Resume, mid - 102.0, y, 204.0, "Back to Game".into(), Look::Button);
                y += 24.0;
                add(Id::Advancements, mid - 102.0, y, 98.0, "Advancements".into(), Look::Button);
                add(Id::Statistics, mid + 4.0, y, 98.0, "Statistics".into(), Look::Button);
                y += 24.0;
                if let Some(label) = &self.custom {
                    add(Id::Custom, mid - 102.0, y, 204.0, label.clone(), Look::Button);
                    y += 24.0;
                }
                add(Id::Options, mid - 102.0, y, 204.0, "Options...".into(), Look::Button);
                // PauseScreen: the world is saved when single player is left.
                let leave = if self.alone { "Save and Quit to Title" } else { "Disconnect" };
                add(Id::Leave, mid - 102.0, y + 24.0, 204.0, leave.into(), Look::Button);
            }
            Page::Reconfiguring => add(Id::Leave, mid - 100.0, HEIGHT / 2.0 + 24.0, 200.0, "Disconnect".into(), Look::Button),
            Page::Connecting => add(Id::Leave, mid - 100.0, HEIGHT / 2.0 + 24.0, 200.0, "Cancel".into(), Look::Button),
            Page::Saving => {}
            Page::Mode => {
                let y = (HEIGHT / 4.0 + 48.0).floor();
                add(Id::Survival, mid - 100.0, y, 200.0, "Survival".into(), Look::Button);
                add(Id::Creative, mid - 100.0, y + 24.0, 200.0, "Creative".into(), Look::Button);
                add(Id::Done, mid - 100.0, y + 72.0, 200.0, "Cancel".into(), Look::Button);
            }
            Page::Lost(_) => add(Id::Title, mid - 100.0, (HEIGHT / 2.0 + 40.0).floor(), 200.0, "Back to Server List".into(), Look::Button),
            Page::Dead { hardcore, .. } => {
                let y = (HEIGHT / 4.0 + 72.0).floor();
                add(Id::Respawn, mid - 100.0, y, 200.0, if *hardcore { "Spectate World" } else { "Respawn" }.into(), Look::Button);
                add(Id::Leave, mid - 100.0, y + 24.0, 200.0, "Title Screen".into(), Look::Button);
            }
        }
        let chosen = self.chosen < config.servers.len();
        for w in &mut out {
            w.on = match (w.id, &self.page) {
                (Id::Join, Page::Edit(_)) => !self.draft.address.is_empty(),
                (Id::Join | Id::Edit | Id::Delete, _) => chosen,
                // Another name is another player.
                (Id::Account, _) => !self.under.contains(&Page::Pause),
                (Id::SignIn, _) => account::possible(),
                // Java lets go of a server that says nothing only after a while.
                (_, Page::Reconfiguring) => self.since.elapsed().as_secs() >= 30,
                // Java's death screen waits a second before its buttons work.
                (_, Page::Dead { .. }) => self.since.elapsed().as_millis() > 1000,
                _ => true,
            };
        }
        out
    }

    /// What a page of settings holds: each with its words, and how far along if it slides.
    fn options(&self, config: &Config) -> Vec<(Id, String, Option<f32>)> {
        let on = |v: bool| if v { "ON" } else { "OFF" };
        let percent = |v: f32| if v < 0.005 { "OFF".to_string() } else { format!("{:.0}%", v * 100.0) };
        let hold = |v: bool| if v { "Toggle" } else { "Hold" };
        match self.page {
            Page::Video => {
                let bright = match (config.brightness * 100.0).round() as i32 {
                    0 => "Moody".into(),
                    50 => "Default".into(),
                    100 => "Bright".to_string(),
                    n => format!("+{n}%"),
                };
                let pad = match config.gamepad {
                    GamePad::Same => "Same as TV",
                    GamePad::Sharp => "Sharp",
                    GamePad::Inventory => "Inventory",
                };
                vec![
                    (Id::ViewDistance, format!("Render Distance: {} chunks", config.view_distance), Some(f32::from(config.view_distance - 2) / 10.0)),
                    (Id::Brightness, format!("Brightness: {bright}"), Some(config.brightness)),
                    (Id::GamePad, format!("GamePad: {pad}"), None),
                    (Id::Clouds, format!("Clouds: {}", if config.clouds { "Fancy" } else { "OFF" }), None),
                    (Id::Particles, format!("Particles: {}", ["All", "Decreased", "Minimal"][config.particles as usize]), None),
                    (Id::Bobbing, format!("View Bobbing: {}", on(config.view_bobbing)), None),
                    (Id::Attack, format!("Attack Indicator: {}", if config.attack_indicator { "Crosshair" } else { "OFF" }), None),
                    (Id::Vignette, format!("Vignette: {}", on(config.vignette)), None),
                    (Id::Fps, format!("Show FPS: {}", on(config.show_fps)), None),
                ]
            }
            Page::Controls => vec![
                (Id::Buttons, "Key Binds...".into(), None),
                (Id::Sensitivity, format!("Sensitivity: {:.0}%", config.sensitivity * 100.0), Some((config.sensitivity - 0.1) / 2.9)),
                (Id::ToggleSneak, format!("Sneak: {}", hold(config.toggle_sneak)), None),
                (Id::ToggleSprint, format!("Sprint: {}", hold(config.toggle_sprint)), None),
                (Id::AutoJump, format!("Auto-Jump: {}", on(config.auto_jump)), None),
                (Id::Invert, format!("Invert Look: {}", on(config.invert_look)), None),
                (Id::SwapSticks, format!("Swap Sticks: {}", on(config.swap_sticks)), None),
                (Id::Hints, format!("Button Hints: {}", on(config.hints)), None),
            ],
            Page::Sounds => SOUNDS.iter().zip(config.volumes).enumerate().map(|(i, (s, v))| (Id::Volume(i), format!("{}: {}", s.1, percent(v)), Some(v))).collect(),
            Page::Chat => vec![
                (Id::ChatScale, format!("Chat Text Size: {}", percent(config.chat_scale)), Some((config.chat_scale - 0.5) * 2.0)),
                (Id::ChatBack, format!("Text Background: {}", percent(config.chat_background)), Some(config.chat_background)),
            ],
            _ => vec![
                (Id::FovEffects, format!("FOV Effects: {}", percent(config.fov_effects)), Some(config.fov_effects)),
                (Id::Tilt, format!("Damage Tilt: {}", percent(config.damage_tilt)), Some(config.damage_tilt)),
            ],
        }
    }

    /// The first server shown.
    fn first(&self) -> usize {
        self.chosen.saturating_sub(2)
    }

    pub fn input(&mut self, c: &Controls, config: &mut Config) -> Option<Wish> {
        if self.page == Page::Servers && self.asked.is_none() {
            self.refresh(config);
        }
        // A button is being chosen: whatever is pressed next.
        if let Page::Buttons(Some(i)) = self.page {
            if c.plus || c.touch.is_some() {
                self.page = Page::Buttons(None);
                return None;
            }
            let b = c.pressed?;
            config.binds.set(i, b);
            self.page = Page::Buttons(None);
            return Some(Wish::Save);
        }
        let widgets = self.widgets(config);
        self.focus = self.focus.min(widgets.len().saturating_sub(1));
        // Not on one that can't be pressed.
        if self.page == Page::Title && !widgets[self.focus].on {
            self.focus = widgets.iter().position(|w| w.on).unwrap_or(0);
        }
        let (mut press, mut slide) = (c.a, None);
        let here = widgets.get(self.focus)?;
        let sliding = matches!(here.look, Look::Slider(_)) && (c.left || c.right);
        if sliding && let Look::Slider(v) = here.look {
            let step = match here.id {
                Id::ViewDistance => 0.1,
                Id::Fov => 1.0 / 16.0,
                Id::Sensitivity => 0.1 / 2.9,
                _ => 0.05,
            };
            slide = Some((v + if c.right { step } else { -step }).clamp(0.0, 1.0));
        } else {
            for (go, dx, dy) in [(c.left, -1.0, 0.0), (c.right, 1.0, 0.0), (c.up, 0.0, -1.0), (c.down, 0.0, 1.0f32)] {
                if !go {
                    continue;
                }
                // Past the list's end, the list moves.
                if let Id::Server(i) = here.id {
                    let to = i as i32 + dy as i32;
                    if dy != 0.0 && (0..config.servers.len() as i32).contains(&to) {
                        self.chosen = to as usize;
                        self.focus = self.widgets(config).iter().position(|w| w.id == Id::Server(to as usize)).unwrap_or(0);
                        continue;
                    }
                }
                if let (Id::Bind(i), true) = (here.id, dy != 0.0) {
                    let to = i as i32 + dy as i32;
                    if (0..ACTIONS.len() as i32).contains(&to) {
                        let to = to as usize;
                        self.row = self.row.clamp((to + 1).saturating_sub(BINDS_SHOWN), to);
                        self.focus = to - self.row;
                        continue;
                    }
                }
                // The nearest that way; being beside it counts only where the two don't overlap.
                let middle = |w: &Widget| (w.at[0] + w.at[2] / 2.0, w.at[1] + w.at[3] / 2.0);
                let (x, y) = middle(here);
                let next = widgets.iter().enumerate().filter(|(_, w)| w.on).filter_map(|(i, w)| {
                    let (wx, wy) = middle(w);
                    let along = (wx - x) * dx + (wy - y) * dy;
                    let i0 = usize::from(dx != 0.0);
                    let apart = (w.at[i0] - here.at[i0] - here.at[i0 + 2]).max(here.at[i0] - w.at[i0] - w.at[i0 + 2]).max(0.0);
                    let across = ((wx - x) * dy + (wy - y) * dx).abs();
                    (along > 4.0).then_some((along + apart * 20.0 + across * 0.02, i))
                });
                if let Some((_, i)) = next.min_by(|a, b| a.0.total_cmp(&b.0)) {
                    self.focus = i;
                    if let Id::Server(n) = widgets[i].id {
                        self.chosen = n;
                    }
                }
            }
        }
        if let Some((x, y)) = c.touch
            && let Some(i) = widgets.iter().position(|w| (w.at[0]..w.at[0] + w.at[2]).contains(&x) && (w.at[1]..w.at[1] + w.at[3]).contains(&y))
        {
            self.focus = i;
            press = true;
            if matches!(widgets[i].look, Look::Slider(_)) {
                slide = Some(((x - widgets[i].at[0] - 4.0) / (widgets[i].at[2] - 8.0)).clamp(0.0, 1.0));
            }
            if let Id::Server(n) = widgets[i].id {
                // The first touch chooses, the second joins.
                press = self.chosen == n;
                self.chosen = n;
            }
        }
        if c.finger.is_none() {
            self.dragged = None;
        } else if c.touch.is_some() && slide.is_some() {
            self.dragged = Some(widgets[self.focus].id);
        } else if let (Some((x, _)), true) = (c.finger, self.dragged == Some(here.id)) {
            slide = Some(((x - here.at[0] - 4.0) / (here.at[2] - 8.0)).clamp(0.0, 1.0));
        }
        if let Some(v) = slide {
            match widgets[self.focus].id {
                Id::ViewDistance => config.view_distance = 2 + (v * 10.0).round() as i8,
                Id::Fov => config.fov = 30.0 + (v * 80.0).round(),
                Id::Brightness => config.brightness = (v * 20.0).round() / 20.0,
                Id::Sensitivity => config.sensitivity = ((0.1 + v * 2.9) * 10.0).round() / 10.0,
                Id::Volume(i) => config.volumes[i] = (v * 20.0).round() / 20.0,
                Id::FovEffects => config.fov_effects = (v * 20.0).round() / 20.0,
                Id::Tilt => config.damage_tilt = (v * 20.0).round() / 20.0,
                Id::ChatBack => config.chat_background = (v * 20.0).round() / 20.0,
                Id::ChatScale => config.chat_scale = 0.5 + (v * 10.0).round() / 20.0,
                _ => {}
            }
            return Some(Wish::Save);
        }
        if c.b || (c.plus && self.page == Page::Pause) {
            match self.page {
                Page::Pause => return Some(Wish::Resume),
                Page::Title | Page::Connecting | Page::Reconfiguring | Page::Saving | Page::Dead { .. } => {}
                Page::Lost(_) => {
                    self.show(Page::Title);
                    self.open(Page::Servers);
                }
                _ => self.back(),
            }
            return None;
        }
        let w = widgets.get(self.focus).filter(|w| press && w.on)?;
        match w.id {
            Id::Multiplayer => self.open(Page::Servers),
            // As joining a server: signed in first.
            Id::Singleplayer if account::player().is_err() => self.open(Page::Account),
            Id::Singleplayer => self.open(Page::Mode),
            Id::Survival => return Some(Wish::Play(false)),
            Id::Creative => return Some(Wish::Play(true)),
            Id::Options => self.open(Page::Options),
            Id::Quit => return Some(Wish::Quit),
            Id::Account => self.open(Page::Account),
            Id::SignIn => account::sign_in(),
            Id::SignOut => account::sign_out(),
            Id::Video => self.open(Page::Video),
            Id::Controls => self.open(Page::Controls),
            Id::Sounds => self.open(Page::Sounds),
            Id::Chat => self.open(Page::Chat),
            Id::Access => self.open(Page::Access),
            Id::Attribution => self.open(Page::Attribution),
            Id::Credits => return Some(Wish::Credits),
            Id::Attributions => return Some(Wish::Link("https://aka.ms/MinecraftJavaAttribution")),
            Id::Licenses => return Some(Wish::Link("https://aka.ms/MinecraftJavaLicenses")),
            Id::Buttons => {
                self.row = 0;
                self.open(Page::Buttons(None));
            }
            Id::Bind(i) => {
                self.page = Page::Buttons(Some(i));
                return None;
            }
            Id::ResetBinds => {
                config.binds = Binds::default();
                return Some(Wish::Save);
            }
            Id::Custom => return Some(Wish::Custom),
            Id::Advancements => return Some(Wish::Advancements),
            Id::Statistics => return Some(Wish::Statistics),
            Id::Done => self.back(),
            Id::Title => {
                self.show(Page::Title);
                self.open(Page::Servers);
            }
            Id::Join => match self.page {
                Page::Edit(which) => {
                    if self.draft.name.is_empty() {
                        self.draft.name = "Minecraft Server".into();
                    }
                    match which {
                        Some(i) => config.servers[i] = self.draft.clone(),
                        None => {
                            config.servers.push(self.draft.clone());
                            self.chosen = config.servers.len() - 1;
                        }
                    }
                    self.back();
                    self.asked = None;
                    return Some(Wish::Save);
                }
                _ => return self.join(config, self.chosen),
            },
            Id::Server(i) => return self.join(config, i),
            Id::Add => {
                self.draft = Server { name: "Minecraft Server".into(), address: String::new() };
                self.open(Page::Edit(None));
                self.focus = 1;
            }
            Id::Edit => {
                self.draft = config.servers[self.chosen].clone();
                self.open(Page::Edit(Some(self.chosen)));
            }
            Id::Delete => {
                config.servers.remove(self.chosen);
                self.chosen = self.chosen.saturating_sub(1);
                self.asked = None;
                return Some(Wish::Save);
            }
            Id::Refresh => self.asked = None,
            Id::EditName => return Some(Wish::Type("Server Name", self.draft.name.clone(), 40, Typing::ServerName)),
            Id::EditAddress => return Some(Wish::Type("Server Address", self.draft.address.clone(), 100, Typing::ServerAddress)),
            Id::Bobbing => config.view_bobbing ^= true,
            Id::Clouds => config.clouds ^= true,
            Id::Fps => config.show_fps ^= true,
            Id::GamePad => {
                config.gamepad = match config.gamepad {
                    GamePad::Same => GamePad::Inventory,
                    GamePad::Inventory => GamePad::Sharp,
                    GamePad::Sharp => GamePad::Same,
                }
            }
            Id::Invert => config.invert_look ^= true,
            Id::Vignette => config.vignette ^= true,
            Id::Particles => config.particles = (config.particles + 1) % 3,
            Id::Attack => config.attack_indicator ^= true,
            Id::ToggleSneak => config.toggle_sneak ^= true,
            Id::ToggleSprint => config.toggle_sprint ^= true,
            Id::AutoJump => config.auto_jump ^= true,
            Id::SwapSticks => config.swap_sticks ^= true,
            Id::Hints => config.hints ^= true,
            Id::Resume => return Some(Wish::Resume),
            Id::Leave => return Some(Wish::Leave),
            Id::Respawn => return Some(Wish::Respawn),
            _ => return None,
        }
        let set = matches!(
            w.id,
            Id::Bobbing | Id::Clouds | Id::Fps | Id::GamePad | Id::Invert | Id::Vignette | Id::Particles | Id::Attack | Id::ToggleSneak | Id::ToggleSprint | Id::AutoJump | Id::SwapSticks | Id::Hints
        );
        set.then_some(Wish::Save)
    }

    /// Draws the page. `playing`: the world is behind it.
    pub fn draw(&self, c: &mut Canvas, config: &Config, playing: bool) {
        match &self.page {
            Page::Title => self.draw_title(c),
            Page::Dead { why, score, hardcore } => {
                c.shade(0.0, 0.0, WIDTH, HEIGHT, [80, 0, 0, 96], [128, 48, 48, 160]);
                let title = if *hardcore { "Game Over!" } else { "You Died!" };
                let w = c.width(title);
                c.scaled(WIDTH / 2.0, 60.0, 2.0, 0.0, |c| c.text(title, (-w / 2.0).floor(), 0.0, WHITE));
                c.centred(&format!("Score: §e{score}"), 100.0, WHITE);
                c.centred(why, 85.0, WHITE);
            }
            _ => {
                let dim = if playing { 120 } else { 100 };
                c.rect(0.0, 0.0, WIDTH, HEIGHT, [0, 0, 0, dim]);
            }
        }
        let title = match &self.page {
            Page::Servers => "Play Multiplayer",
            Page::Edit(None) => "Add Server",
            Page::Edit(_) => "Edit Server Info",
            Page::Options => "Options",
            Page::Account => "Account",
            Page::Video => "Video Settings",
            Page::Controls => "Controls",
            Page::Buttons(_) => "Key Binds",
            Page::Chat => "Chat Settings",
            Page::Access => "Accessibility Settings",
            Page::Sounds => "Music & Sound Options",
            Page::Pause => "Game Menu",
            Page::Attribution => "Credits and Attribution",
            Page::Mode => "Singleplayer",
            _ => "",
        };
        let list = matches!(self.page, Page::Servers | Page::Options | Page::Account | Page::Video | Page::Controls | Page::Buttons(_) | Page::Sounds | Page::Chat | Page::Access);
        if list {
            // The darker band between the header and the footer.
            let bottom = if self.page == Page::Servers { HEIGHT - 60.0 } else { HEIGHT - 33.0 };
            c.rect(0.0, 32.0, WIDTH, bottom - 32.0, [0, 0, 0, 110]);
            for (y, color) in [(31.0, [255, 255, 255, 40]), (32.0, [0, 0, 0, 120]), (bottom - 1.0, [0, 0, 0, 120]), (bottom, [255, 255, 255, 40])] {
                c.rect(0.0, y, WIDTH, 1.0, color);
            }
        }
        c.centred(title, if self.page == Page::Pause { 40.0 } else { 12.0 }, WHITE);
        match &self.page {
            Page::Servers if config.servers.is_empty() => c.centred("No servers yet. Add one to play.", 90.0, [160, 160, 160, 255]),
            Page::Buttons(_) => {
                for i in self.row..(self.row + BINDS_SHOWN).min(ACTIONS.len()) {
                    c.text(ACTIONS[i].2, WIDTH / 2.0 - 155.0, 42.0 + (i - self.row) as f32 * 21.0, WHITE);
                }
                // How far down the list is.
                let (all, shown) = (ACTIONS.len() as f32, BINDS_SHOWN as f32);
                let h = (168.0 * shown / all).floor();
                c.stretched("widget/scroller_background", WIDTH / 2.0 + 162.0, 36.0, 6.0, 168.0, WHITE);
                c.stretched("widget/scroller", WIDTH / 2.0 + 162.0, (36.0 + (168.0 - h) * self.row as f32 / (all - shown)).floor(), 6.0, h, WHITE);
            }
            Page::Edit(_) => {
                c.text("Server Name", WIDTH / 2.0 - 99.0, 54.0, [160, 160, 160, 255]);
                c.text("Server Address", WIDTH / 2.0 - 99.0, 94.0, [160, 160, 160, 255]);
            }
            Page::Account => draw_account(c),
            Page::Reconfiguring => c.centred("Reconfiguring...", HEIGHT / 2.0 - 30.0, WHITE),
            Page::Saving => c.centred("Saving world", HEIGHT / 2.0 - 30.0, WHITE),
            Page::Mode => {
                let grey = [160, 160, 160, 255];
                c.centred("The same world either way: choose how to play it.", (HEIGHT / 4.0 + 20.0).floor(), grey);
                c.centred("Survival: gather, build, and keep fed and alive.", (HEIGHT / 4.0 + 100.0).floor(), grey);
                c.centred("Creative: every block, flying, nothing can hurt you.", (HEIGHT / 4.0 + 110.0).floor(), grey);
            }
            Page::Connecting => {
                let dots = ["O o o", "o O o", "o o O", "o O o"][(c.now * 3.3) as usize % 4];
                c.centred("Connecting to the server...", HEIGHT / 2.0 - 30.0, WHITE);
                c.centred(dots, HEIGHT / 2.0 - 16.0, [128, 128, 128, 255]);
            }
            Page::Lost(why) => {
                c.centred("Connection Lost", HEIGHT / 2.0 - 50.0, [170, 170, 170, 255]);
                for (i, l) in c.wrap(why, 340.0).iter().take(6).enumerate() {
                    c.centred(l, HEIGHT / 2.0 - 30.0 + i as f32 * 9.0, WHITE);
                }
            }
            _ => {}
        }
        for (i, w) in self.widgets(config).iter().enumerate() {
            self.draw_widget(c, w, i == self.focus);
        }
        let playing_hint = matches!(self.page, Page::Title);
        if playing_hint {
            // TitleScreen: the version, bottom left (ours, and the game's it plays).
            c.text(concat!("WiiCube ", env!("CARGO_PKG_VERSION"), " (Java Edition 26.3)"), 2.0, HEIGHT - 10.0, WHITE);
            let t = "Not affiliated with Mojang or Microsoft";
            c.text(t, WIDTH - 2.0 - c.width(t), HEIGHT - 10.0, WHITE);
        }
    }

    fn draw_title(&self, c: &mut Canvas) {
        // LogoRenderer: the logo is 256 × 44 of a picture four times as big.
        let x = (WIDTH / 2.0 - 128.0).floor();
        c.scaled(x, 30.0, 0.25, 0.0, |c| c.part("title/minecraft", 0.0, 0.0, 1024.0, 176.0, 0.0, 0.0));
        c.scaled((WIDTH / 2.0 - 64.0).floor(), 67.0, 0.25, 0.0, |c| c.part("title/edition", 0.0, 0.0, 512.0, 56.0, 0.0, 0.0));
        // SplashRenderer: yellow, turned and breathing.
        let w = c.width(&self.splash);
        let size = (1.8 - ((c.now * core::f32::consts::TAU).sin() * 0.1).abs()) * 100.0 / (w + 32.0);
        let text = self.splash.clone();
        c.scaled(WIDTH / 2.0 + 123.0, 69.0, size, -20.0, |c| c.text(&text, (-w / 2.0).floor(), -8.0, [255, 255, 0, 255]));
    }

    fn draw_widget(&self, c: &mut Canvas, w: &Widget, here: bool) {
        let [x, y, ww, h] = w.at;
        match w.look {
            Look::Button => {
                c.push_button(&w.label, w.at, here, w.on);
            }
            Look::Slider(v) => {
                c.push_slider(&w.label, w.at, v, here);
            }
            Look::Field => {
                c.stretched(if here { "widget/text_field_highlighted" } else { "widget/text_field" }, x, y, ww, h, WHITE);
                c.text(&w.label, x + 4.0, y + 6.0, [224, 224, 224, 255]);
            }
            Look::Row => {
                let Id::Server(i) = w.id else { return };
                if i == self.chosen {
                    c.rect(x - 2.0, y - 2.0, ww, 36.0, if here { WHITE } else { [128, 128, 128, 255] });
                    c.rect(x - 1.0, y - 1.0, ww - 2.0, 34.0, [0, 0, 0, 255]);
                }
                c.rect(x, y, 32.0, 32.0, [70, 70, 70, 255]);
                c.centred_at("?", x + 16.0, y + 12.0, [160, 160, 160, 255]);
                c.text(&w.label, x + 35.0, y + 1.0, WHITE);
                let status = self.statuses.lock().ok().and_then(|s| s.get(i).cloned()).unwrap_or_default();
                let (motd, players, ping) = match status.answer {
                    None => ("§7Pinging...".to_string(), String::new(), format!("server_list/pinging_{}", (c.now * 10.0) as i32 % 5 + 1)),
                    Some(Err(e)) => (format!("§4{e}"), String::new(), "server_list/unreachable".into()),
                    Some(Ok((motd, players, took))) => {
                        let bars = 5 - [150, 300, 600, 1000].iter().filter(|v| took >= **v).count();
                        (motd, players, format!("server_list/ping_{bars}"))
                    }
                };
                for (i, l) in c.wrap(&motd, ww - 40.0).iter().take(2).enumerate() {
                    c.text(l, x + 35.0, y + 12.0 + i as f32 * 9.0, [128, 128, 128, 255]);
                }
                c.sprite(&ping, x + ww - 15.0, y);
                c.text(&players, x + ww - 17.0 - c.width(&players), y + 1.0, WHITE);
            }
        }
    }
}

/// How many of the buttons' rows fit.
const BINDS_SHOWN: usize = 8;

/// The title screen's yellow lines: our own, in its spirit.
const SPLASHES: &str = include_str!("splashes.txt");
