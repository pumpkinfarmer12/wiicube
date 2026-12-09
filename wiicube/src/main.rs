//! WiiCube: a GX2 renderer drawing the server's world on the TV and the GamePad as Java
//! draws it, and the player in it (controls in `game.rs`; the free camera in the game menu flies with
//! the left stick, ZR / ZL up and down, R for speed).
//!
//! It joins a server from its list (kept in `config.txt`), and draws the chunks it sends with the
//! textures and models from `blocks.pack` and the sounds from `sounds.pack` (`wiicube-prepare`
//! builds both), in `wiiu/wiicube/` on the SD card. `log.txt` there tells what happened.

#![feature(alloc_error_hook)]

mod account;
mod ambience;
mod advance;
mod aim;
mod beasts;
mod book;
mod bundle;
mod border;
mod clicks;
mod controls;
mod cookbook;
mod credits;
mod dialog;
mod draw;
mod entities;
mod fixtures;
mod game;
mod gfd;
mod gfx;
mod glint;
mod hand;
mod heap;
mod hud;
mod keyboard;
mod locator;
mod look;
mod maps;
mod math;
mod menu;
mod mesh;
mod mesher;
mod mobs;
mod net;
mod overlay;
mod pack;
mod particles;
mod pictures;
mod player;
mod queue;
mod screen;
mod server;
mod secure;
mod skins;
mod spectate;
mod stats;
mod sky;
mod sound;
mod station;
mod suggest;
mod sys;
mod talk;
mod terrain;
mod text;
mod texture;
mod things;
mod tome;
mod tooltip;
mod ui;
mod vehicle;
mod veil;
mod weather;
mod world;

use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use cafe_sys::coreinit::foreground;
use cafe_sys::proc_ui;
use cafe_sys::vpad;

use horizon_protocol::packets::play;

use controls::Controls;
use draw::{Images, Mode, Phase, Vertex};
use math::{Frustum, Mat4, Place};
use menu::{Page, Typing, Wish};
use sky::{EyeIn, Sky, Skybox, Weather};
use terrain::{Mesh, TerrainPipeline};

/// Game ticks a second, as the server runs them.
const TICK: f32 = 1.0 / 20.0;
/// Meshes taken in a frame at most, so a burst of them doesn't hold a frame up.
const MESHES_A_FRAME: usize = 64;

struct Camera {
    eye: [f32; 3],
    yaw: f32,
    pitch: f32,
}

impl Camera {
    /// Flying on its own, with the GamePad.
    fn fly(&mut self, s: &vpad::Status, dt: f32) {
        let fast = s.hold.contains(vpad::Button::R);
        let speed = if fast { 40.0 } else { 12.0 } * dt;
        self.yaw += s.right_stick.x * 2.2 * dt;
        self.pitch = (self.pitch + s.right_stick.y * 1.8 * dt).clamp(-1.5, 1.5);
        let (sy, cy) = self.yaw.sin_cos();
        let (mx, mz) = (s.left_stick.x, s.left_stick.y);
        self.eye[0] += (sy * mz + cy * mx) * speed;
        self.eye[2] += (-cy * mz + sy * mx) * speed;
        if s.hold.contains(vpad::Button::ZR) {
            self.eye[1] += speed;
        }
        if s.hold.contains(vpad::Button::ZL) {
            self.eye[1] -= speed;
        }
    }

    /// Forward, right and up.
    fn ways(&self) -> [[f32; 3]; 3] {
        let ((sy, cy), (sp, cp)) = (self.yaw.sin_cos(), self.pitch.sin_cos());
        let (f, r) = ([sy * cp, sp, -cy * cp], [cy, 0.0, sy]);
        [f, r, math::cross(r, f)]
    }

    /// Java's angles in degrees: pitch (down positive), yaw.
    fn degrees(&self) -> [f32; 2] {
        [-self.pitch.to_degrees(), (self.yaw - core::f32::consts::PI).to_degrees()]
    }

    /// `shake`: how walking and being hurt move the view.
    fn view_proj(&self, aspect: f32, fov: f32, shake: &Place) -> Mat4 {
        Mat4::perspective(fov.to_radians(), aspect, 0.05, 640.0).mul(&shake.matrix()).mul(&Mat4::view(self.eye, self.yaw, self.pitch))
    }
}

/// The GamePad as it really is: its sticks never rest quite in the middle, now and then there is
/// nothing new to read, and which buttons were just pressed is worked out here.
#[derive(Default)]
struct Pad {
    last: vpad::Status,
    /// Which way the D-pad or the left stick is held, for menus, since when, and how often that has
    /// counted.
    way: Option<(usize, Instant, u32)>,
}

/// How far from the middle a stick counts as pushed, and how far as a press of the D-pad.
const REST: f32 = 0.14;
const PUSHED: f32 = 0.6;

impl Pad {
    fn read(&mut self) -> vpad::Status {
        let before = self.last.hold.0;
        match read_gamepad() {
            Ok(s) => self.last = s,
            // Nothing new: as before. No GamePad: nothing held.
            Err(vpad::Error::NO_SAMPLES) => {}
            Err(_) => self.last = vpad::Status::default(),
        }
        let mut s = self.last;
        s.trigger = vpad::Button(s.hold.0 & !before);
        for stick in [&mut s.left_stick, &mut s.right_stick] {
            let far = (stick.x * stick.x + stick.y * stick.y).sqrt();
            let k = if far <= REST { 0.0 } else { ((far - REST) / (0.96 - REST)).min(1.0) / far };
            (stick.x, stick.y) = (stick.x * k, stick.y * k);
        }
        s
    }

    /// Up, down, left and right for menus: a press, and again and again while held. `stick`: the left
    /// stick counts too.
    fn steps(&mut self, s: &vpad::Status, stick: bool) -> [bool; 4] {
        use vpad::Button as B;
        let held = [
            s.hold.contains(B::UP) || (stick && s.left_stick.y > PUSHED),
            s.hold.contains(B::DOWN) || (stick && s.left_stick.y < -PUSHED),
            s.hold.contains(B::LEFT) || (stick && s.left_stick.x < -PUSHED),
            s.hold.contains(B::RIGHT) || (stick && s.left_stick.x > PUSHED),
        ];
        let Some(way) = held.iter().position(|h| *h) else {
            self.way = None;
            return [false; 4];
        };
        let counts = match &mut self.way {
            Some((w, since, n)) if *w == way => {
                let due = 280 + *n as u128 * 75;
                let now = since.elapsed().as_millis() >= due;
                *n += u32::from(now);
                now
            }
            w => {
                *w = Some((way, Instant::now(), 0));
                true
            }
        };
        std::array::from_fn(|i| counts && i == way)
    }
}

fn read_gamepad() -> Result<vpad::Status, vpad::Error> {
    let mut status: vpad::Status = unsafe { core::mem::zeroed() };
    let mut error = vpad::Error::SUCCESS;
    let n = unsafe { vpad::read(vpad::Channel::C0, &mut status, 1, &mut error) };
    if n == 1 && error == vpad::Error::SUCCESS { Ok(status) } else { Err(error) }
}

/// Where the GamePad's screen is touched, in GUI pixels.
fn touch(s: &vpad::Status) -> Option<(f32, f32)> {
    let mut p = vpad::TouchData::default();
    unsafe { vpad::get_tp_calibrated_point(vpad::Channel::C0, &mut p, &s.tp_normal) };
    (p.touched != 0).then(|| (f32::from(p.x) / 1280.0 * ui::WIDTH, f32::from(p.y) / 720.0 * ui::HEIGHT))
}

/// Built with `WIICUBE_DEMO=1`, the GamePad is played from `pad.txt` on the SD card, for testing
/// without a controller (`dev.sh pad`). It holds a number, a time in milliseconds and what to hold
/// for that long: button names, `lx=`, `ly=`, `rx=`, `ry=` for the sticks, `touch=x,y` in GUI
/// pixels, `say=` for something to say (with _ for spaces), `type=` for what a keyboard has in it. A new number makes it count again.
const DEMO: bool = option_env!("WIICUBE_DEMO").is_some();

#[derive(Default)]
struct Script {
    number: String,
    until: Option<Instant>,
    looked: Option<Instant>,
    held: vpad::Status,
    say: Option<String>,
    typed: Option<String>,
}

impl Script {
    fn read(&mut self) -> (vpad::Status, Option<(f32, f32)>) {
        self.held.trigger = vpad::Button(0);
        let mut touch = None;
        if self.looked.is_none_or(|t| t.elapsed().as_millis() > 50) {
            self.looked = Some(Instant::now());
            let text = std::fs::read_to_string(format!("{}/pad.txt", sys::FOLDER)).unwrap_or_default();
            let mut words = text.split_whitespace();
            let number = words.next().unwrap_or_default();
            if !number.is_empty() && number != self.number {
                // Whatever was there when the game started has been played.
                let first = self.number.is_empty();
                self.number = number.into();
                let ms = words.next().and_then(|w| w.parse().ok()).unwrap_or(100);
                self.until = Some(Instant::now() + std::time::Duration::from_millis(if first { 0 } else { ms }));
                self.held = vpad::Status::default();
                for w in words.filter(|_| !first) {
                    use vpad::Button as B;
                    let stick = |v: &str| v.parse().unwrap_or(0.0);
                    let mut button = B(0);
                    match w.split_once('=') {
                        Some(("lx", v)) => self.held.left_stick.x = stick(v),
                        Some(("ly", v)) => self.held.left_stick.y = stick(v),
                        Some(("rx", v)) => self.held.right_stick.x = stick(v),
                        Some(("ry", v)) => self.held.right_stick.y = stick(v),
                        Some(("say", v)) => self.say = Some(v.replace('_', " ")),
                        Some(("type", v)) => self.typed = Some(v.replace('_', " ")),
                        Some(("touch", v)) => touch = v.split_once(',').map(|(x, y)| (stick(x), stick(y))),
                        _ => {
                            button = match w {
                                "a" => B::A,
                                "b" => B::B,
                                "x" => B::X,
                                "y" => B::Y,
                                "l" => B::L,
                                "r" => B::R,
                                "zl" => B::ZL,
                                "zr" => B::ZR,
                                "up" => B::UP,
                                "down" => B::DOWN,
                                "left" => B::LEFT,
                                "right" => B::RIGHT,
                                "plus" => B::PLUS,
                                "minus" => B::MINUS,
                                "stickl" => B::STICK_L,
                                "stickr" => B::STICK_R,
                                _ => B(0),
                            }
                        }
                    }
                    self.held.hold = B(self.held.hold.0 | button.0);
                }
                self.held.trigger = self.held.hold;
            }
        }
        if self.until.is_none_or(|t| t <= Instant::now()) {
            self.held = vpad::Status::default();
        }
        (self.held, touch)
    }
}

/// What the system tells a game when HOME is pressed and, three seconds later, pressed again, or the game closed
/// from there. Cemu has no HOME menu, so a demo build says it itself.
fn home_button(close: bool) {
    use cafe_sys::coreinit::message_queue::{self as queue, Message, MessageFlags, SystemMessage};
    let tell = |what: SystemMessage| {
        let mut message = Message { args: [what.0, 0, 0], ..Default::default() };
        unsafe { queue::send(queue::get_system_message_queue(), &mut message, MessageFlags::NONE) };
    };
    tell(SystemMessage::RELEASE_FOREGROUND);
    sys::thread("home").spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        tell(if close { SystemMessage::EXIT } else { SystemMessage::ACQUIRED_FOREGROUND });
    }).unwrap();
}

/// The moving textures' places: which layer each shows now.
fn moving(list: &[pack::Moving], tick: u32) -> things::Moving {
    let mut out = [0.0; terrain::MOVING];
    for (m, to) in list.iter().zip(&mut out) {
        let all: u32 = m.steps.iter().map(|s| u32::from(s.1)).sum();
        let mut t = tick % all.max(1);
        for (layer, stays) in &m.steps {
            if t < u32::from(*stays) {
                *to = f32::from(*layer) - f32::from(m.base);
                break;
            }
            t -= u32::from(*stays);
        }
    }
    out
}

/// The title screen's slowly turning view (CubeMap).
fn panorama(draw: &mut draw::Draw, images: &Images, seconds: f32) {
    draw.phase(Phase::Sky);
    let turn = Place::all(&[Place::turned(0, 180.0), Place::turned(0, (seconds * 0.1).sin() * 5.0 + 25.0), Place::turned(1, -seconds * 2.0)]);
    let faces: [[[f32; 3]; 4]; 6] = [
        [[-1., -1., 1.], [-1., 1., 1.], [1., 1., 1.], [1., -1., 1.]],
        [[1., -1., 1.], [1., 1., 1.], [1., 1., -1.], [1., -1., -1.]],
        [[1., -1., -1.], [1., 1., -1.], [-1., 1., -1.], [-1., -1., -1.]],
        [[-1., -1., -1.], [-1., 1., -1.], [-1., 1., 1.], [-1., -1., 1.]],
        [[-1., -1., -1.], [-1., -1., 1.], [1., -1., 1.], [1., -1., -1.]],
        [[-1., 1., 1.], [-1., 1., -1.], [1., 1., -1.], [1., 1., 1.]],
    ];
    for (i, f) in faces.iter().enumerate() {
        let Some(img) = images.own(&format!("panorama{i}")) else { return };
        let uv = [(0.5, 0.5), (0.5, 511.5), (511.5, 511.5), (511.5, 0.5)];
        draw.quad(img, Mode::Sky, std::array::from_fn(|k| Vertex::of(turn.point(f[k]), uv[k].0, uv[k].1, [255; 4])));
    }
}

#[global_allocator]
static HEAP: heap::Heap = heap::Heap::new();

fn main() {
    sys::start();
    sys::place(sys::Core::Draw, 16);
    say!("WiiCube {}", env!("CARGO_PKG_VERSION"));
    unsafe {
        proc_ui::init(Some(foreground::ready_to_release));
    }
    let mut config = sys::Config::load();
    account::start(&config.microsoft_app);
    account::check();
    // log.txt goes into bug reports: no names, addresses or chat in it, except in demo builds.
    if DEMO {
        say!("settings: {config:?}");
    } else {
        say!("settings: {:?}", sys::Config { servers: Vec::new(), microsoft_app: String::new(), ..config.clone() });
    }
    let started = Instant::now();
    let mut gfx = gfx::Gfx::init();
    gfx.acquire();
    // Reading the card takes a while. Java's red is no good without its logo (in the game data
    // being read): a bare red screen looks like an error. Black, as its monochrome option has it.
    for _ in 0..2 {
        gfx.tv.begin([0.0, 0.0, 0.0]);
        gfx.swap(false);
    }
    let pack = pack::Pack::load().unwrap_or_else(|e| {
        sys::stop(&format!(
            "WiiCube can't find its game data.\n\n{e}\n\nMake blocks.pack on the computer with wiicube-prepare and\ncopy it to the SD card as wiiu/wiicube/blocks.pack.\n\nHold POWER to turn the console off."
        ))
    });
    say!("game data loaded in {:.1} s", started.elapsed().as_secs_f32());
    let pipeline = TerrainPipeline::new();
    let textures = texture::BlockTextures::new(&pack);
    let mut ui = ui::Ui::new();
    let mut hud = hud::Hud::new();
    let mut draw = draw::Draw::new();
    let block_bits = pack.state_bits();
    // The pixels go to the GPU and then away; the rest stays.
    let pack::Pack {
        models, blocks, entities: entity_types, registries, entity_image, items, uses, tabs, animations, effects, attributes, block_items, stats, particles, sources, source_of, images, moving: moves, biomes, dimensions, words, mut interface, pixels, ..
    } = pack;
    drop(pixels);
    let mut sky_renderer = sky::SkyRenderer::new(&interface, images.iter().find(|i| i.name == "clouds"));
    let spare = pictures::room(&mut interface);
    let shine = images.iter().find(|i| i.name == "glint_item").map(|i| i.pixels.clone()).unwrap_or_default();
    let mut images = Images {
        atlas: texture::ImageTexture::new(interface.width, interface.height, &interface.pixels, false),
        entities: texture::ImageTexture::new(entity_image.0, entity_image.1, &entity_image.2, false),
        others: images
            .into_iter()
            .map(|i| (i.name, texture::ImageTexture::new(i.width, i.height, &i.pixels, true)))
            .chain([(maps::NAME.into(), texture::ImageTexture::new(maps::IMAGE.0, maps::IMAGE.1, &vec![0; (maps::IMAGE.0 * maps::IMAGE.1 * 4) as usize], false))])
            .collect(),
    };
    let uses = Arc::new(uses);
    if let (Some(a), Some(b)) = (images.own("glint_item"), images.own("glint_armor")) {
        images.others.iter_mut().filter(|i| i.0.starts_with("glint_")).for_each(|i| i.1.soften());
        glint::set([a, b], &shine);
    }
    drop(shine);
    let edges = ui::Vignette::new(&interface);
    pictures::start(&mut interface, spare, uses.clone(), &models.wardrobe, (entity_image.0, entity_image.1, &entity_image.2));
    drop(entity_image);
    let entity_types = Arc::new(entity_types);
    let player_type = entity_types.iter().position(|t| t.name == "player").unwrap_or(0);
    let mut entity_renderer = entities::EntityRenderer::new(entity_types.clone(), mobs::Mobs::new(animations, &entity_types, &models));
    let mut particles = particles::Particles::new(particles, sources, source_of);
    let biome_looks = biomes.clone();
    let known = Arc::new(net::Known { block_bits, biomes, dimensions });
    let models = Arc::new(models);
    let words = Arc::new(words);
    let entities: entities::Entities = Arc::new(Mutex::new(entities::Around { types: entity_types.clone(), items: uses.clone(), registries: Arc::new(registries), words: words.clone(), ..Default::default() }));
    let mut fixtures = fixtures::Fixtures::default();
    let fetched_skins = skins::start();
    let light: Arc<Vec<(u8, u8)>> = Arc::new(blocks.physics.iter().map(|p| (p.emission, p.dampening)).collect());
    // What single player's server needs to know of the blocks and items.
    let given = Arc::new(server::Given {
        light: light.clone(),
        items: uses.clone(),
        blocks: (0..blocks.physics.len())
            .map(|i| {
                let p = &blocks.physics[i];
                let top = blocks.collision(i as u16).iter().map(|b| b[4] as f32).fold(0.0, f32::max);
                server::Solid { hardness: p.hardness, requires_tool: p.requires_tool, lists: p.lists, top, climbable: p.climbable }
            })
            .collect(),
        item_entity: entity_types.iter().position(|t| t.name == "item").unwrap_or(0) as i32,
    });
    let kinds = models.looks.iter().map(|l| l.kind as u8).collect();
    let mut states = mesh::States { full: vec![0u64; models.looks.len().div_ceil(64)], glows: vec![0u64; models.looks.len().div_ceil(64)] };
    for s in 0..models.looks.len() {
        let boxes = blocks.collision(s as u16);
        if boxes.len() == 1 && boxes[0] == [0.0, 0.0, 0.0, 1.0, 1.0, 1.0] {
            states.full[s >> 6] |= 1 << (s & 63);
        }
        if blocks.physics.get(s).is_some_and(|p| p.emission > 0) {
            states.glows[s >> 6] |= 1 << (s & 63);
        }
    }
    let _ = mesh::STATES.set(states);
    let world = Arc::new(RwLock::new(world::World::new(kinds, light.to_vec())));
    particles.few = config.particles;
    tooltip::paintings(&models.pictures);
    bundle::learn(&uses);
    let mut game = game::Game::new(words.clone(), uses.clone(), items, effects, attributes, tabs, config.clone());
    game.types = entity_types.clone();
    (game.stats.types, game.stats.block_items, game.stats.names) = (entity_types.clone(), block_items, stats);
    let mut controls = Controls::default();
    let (mut away, mut stale) = (true, 0);
    let mut tick_time = 0.0f32;

    let sound = sound::Sound::start();
    sound.loud(config.volumes[0] * config.volumes[1], config.volumes[0]);
    let mut camera = Camera { eye: [0.0, 82.0, 48.0], yaw: 0.0, pitch: 0.0 };
    let eye = Arc::new(Mutex::new(camera.eye));
    let (to_mesher, mesher_rx) = queue::channel();
    let (mesher_tx, meshes) = queue::channel();
    // Each connection has a channel of its own: one that was given up on is heard no more.
    let (_, mut net) = queue::channel();
    let view_distance = Arc::new(std::sync::atomic::AtomicI32::new(i32::from(config.view_distance)));
    mesher::start(mesher_rx, mesher_tx, eye.clone(), world.clone(), models.clone(), view_distance.clone());
    let join = |config: &sys::Config, target: net::Target| {
        let view = config.view_distance;
        view_distance.store(i32::from(view), std::sync::atomic::Ordering::Relaxed);
        let (known, entities, to_mesher) = (known.clone(), entities.clone(), to_mesher.clone());
        let (net_tx, net) = queue::channel();
        crate::sys::thread("net").spawn(move || net::run(target, view, known, entities, net_tx, to_mesher)).unwrap();
        net
    };
    let mut front = menu::Front::new();
    // Whether the menus are up, and whether there is a world behind them.
    let (mut menu_open, mut playing) = (true, false);
    let mut typing: Option<(keyboard::Keyboard, Typing)> = None;
    // How far the server sends the world, and when the player last wished for another distance.
    let (mut sent_view, mut view_wished) = (32i32, None::<Instant>);
    if DEMO && let Some(s) = config.servers.first() {
        front.show(Page::Connecting);
        let (host, port) = s.split();
        net = join(&config, net::Target::Server(host, port));
    }

    // A chunk's sections' meshes, and the sections to draw, nearest first.
    let mut chunks: world::Grid<Vec<Option<Mesh>>> = world::Grid::new();
    let mut seen: Vec<mesher::Key> = Vec::new();
    let mut seen_open: world::Grid<u64> = world::Grid::new();
    // What the GPU may still be reading (the frame in flight): freed a few frames later.
    let mut retired: Vec<(u64, Mesh)> = Vec::new();
    let mut old_clouds: Vec<(u64, draw::Still)> = Vec::new();
    let mut frame = 0u64;
    let begun = Instant::now();
    let mut last = Instant::now();
    let (mut frames, mut second, mut busy, mut fps_text) = (0u32, Instant::now(), 0.0f32, String::new());
    // The longest frame of the second, and how many took longer than a 60th.
    let (mut worst, mut slow) = (0.0f32, 0u32);
    let mut seconds = 0u32;
    let mut foreground = true;
    let (mut skybox, mut min_y, mut flat) = (Skybox::Overworld, -64, false);
    let mut server_biomes: Vec<Option<usize>> = Vec::new();
    let (mut ticks, mut tick_rate) = (6000.0f64, 0.0f32);
    let mut age = 0u32;
    // Rain and thunder: now, and where they are going.
    let (mut rain, mut thunder) = ([0.0f32; 2], [0.0f32; 2]);
    let mut weather = weather::Weather::new();
    let (mut ambience, mut here) = (ambience::Ambience::default(), None);
    let mut flicker = 0.0f32;
    let mut seeing = Seeing::default();
    let mut veil = veil::Veil::default();
    let mut vignette = 0.0f32;
    let (mut drawn_total, mut drawn_vertices) = (0usize, 0usize);
    let mut was_touched = false;
    let mut script = Script::default();
    let mut pad_state = Pad::default();
    let mut left = false;
    // The top of the End's fountain, which the dragon comes down to.
    let mut podium = None;
    let (mut silent, mut quit, mut quitting) = (false, false, false);
    let mut list_held = false;
    *text::BINDS.write().unwrap() = Some(config.binds);
    let mut sheets = dialog::Sheets::new(words.clone());
    let mut parts = sys::Parts::default();
    let mut last_status = proc_ui::Status::IN_FOREGROUND;
    loop {
        let status = unsafe { proc_ui::process_messages(true as _) };
        if status == proc_ui::Status::EXITING || quit {
            break;
        }
        if status == proc_ui::Status::RELEASE_FOREGROUND {
            // The system takes the console: for the HOME menu, or for good. Everything of ours lies
            // still first; threads that go on meshing or mixing meanwhile can stop the console dead.
            let last = unsafe { proc_ui::in_shutdown() } != 0;
            // Each step is in the log before it is taken: should one stop the console, it is the last line.
            say!("the system takes the screens{}", if last { " for good" } else { "" });
            sys::flush();
            let still = sys::rest();
            if last {
                game.hang_up();
                sound.end();
            } else {
                sound.rest();
            }
            say!("quiet");
            sys::flush();
            gfx.release();
            foreground = false;
            say!("gave them up{}", if still { "" } else { ", with somebody still at work" });
            sys::flush();
            unsafe { proc_ui::draw_done_release() };
            say!("released");
            sys::flush();
            continue;
        }
        if status != proc_ui::Status::IN_FOREGROUND {
            if status != last_status {
                say!("system: {}", status.0);
                sys::flush();
                last_status = status;
            }
            continue;
        }
        last_status = status;
        if !foreground {
            // As on the way out: each step is in the log before it is taken.
            say!("the screens come back");
            sys::flush();
            gfx.acquire();
            foreground = true;
            say!("screens taken; sound");
            sys::flush();
            sound.wake();
            say!("sound back");
            sys::flush();
            sys::wake();
            // The server was silent to us, but we weren't listening either.
            net::HEARD.store(sys::seconds(), std::sync::atomic::Ordering::Relaxed);
            (last, pad_state) = (Instant::now(), Pad::default());
            say!("has the screens again");
            // Java pauses when its window isn't looked at any more.
            if playing && !menu_open && typing.is_none() && !game.screens.is_open() && game.book.is_none() {
                front.show(Page::Pause);
                menu_open = true;
                game.stop_playing();
            }
        }

        if DEMO && script.held.trigger.contains(vpad::Button::STICK_R) && script.held.hold.contains(vpad::Button::MINUS) {
            home_button(script.held.hold.contains(vpad::Button::ZL));
        }
        parts.start();
        while let Ok(msg) = net.try_recv() {
            match msg {
                net::FromNet::Status(s) => say!("{s}"),
                net::FromNet::Packet(p) if matches!(&*p, play::Clientbound::BlockEvent(_)) => {
                    if let play::Clientbound::BlockEvent(e) = *p {
                        fixtures.event(e.pos, e.b0, e.b1, age as f32);
                    }
                }
                net::FromNet::Blocks(chunk, list) => fixtures.hear(chunk, list, &words),
                net::FromNet::Packet(p) => game.packet(*p, &entities, &blocks, &models, &mut particles),
                net::FromNet::Registries(biomes, names) => {
                    server_biomes = biomes;
                    [game.enchantments, game.damages, game.songs] = names;
                }
                net::FromNet::Level { name, kind, min_y: low, flat: level } => {
                    game.new_level();
                    particles.clear();
                    let known = ["minecraft:overworld", "minecraft:overworld_caves", "minecraft:the_nether", "minecraft:the_end"].contains(&kind.as_str());
                    skybox = match if known { &kind } else { &name }.as_str() {
                        n if n.ends_with("the_nether") || n.ends_with("_nether") => Skybox::Nether,
                        n if n.ends_with("the_end") || n.ends_with("_the_end") => Skybox::End,
                        _ => Skybox::Overworld,
                    };
                    (min_y, flat) = (low, level);
                    (rain, thunder) = ([0.0; 2], [0.0; 2]);
                }
                net::FromNet::Event(e, v) => match e {
                    1 => rain[1] = 1.0,
                    2 => (rain[1], thunder[1]) = (0.0, 0.0),
                    7 => rain = [v.clamp(0.0, 1.0); 2],
                    8 => thunder = [v.clamp(0.0, 1.0); 2],
                    e => game.event(e, v),
                },
                net::FromNet::Time { ticks: t, rate } => {
                    ticks = t as f64;
                    tick_rate = rate;
                }
                net::FromNet::Ended(why) => {
                    say!("connection ended: {why}");
                    sheets.close();
                    sheets.known = net::Dialogs::default();
                    front.custom = None;
                    game.left();
                    (playing, menu_open, typing) = (false, true, None);
                    if std::mem::take(&mut left) {
                        front.show(Page::Title);
                    } else {
                        front.show(Page::Lost(if std::mem::take(&mut silent) { "Timed out".into() } else { why }));
                    }
                    if let Ok(mut around) = entities.lock() {
                        around.clear();
                    }
                    fixtures.clear();
                    particles.clear();
                    sound.hush();
                    let _ = to_mesher.send(mesher::ToMesher::Reset);
                }
                net::FromNet::Linked(outbox) => {
                    // Given up on meanwhile.
                    if left && !playing {
                        if let Ok(l) = outbox.lock() {
                            l.shutdown();
                        }
                    } else {
                        game.linked(outbox);
                    }
                }
                // As Java does: the level goes, and a page says so until the next is there.
                net::FromNet::Reconfiguring => {
                    let outbox = game.take_outbox();
                    sheets.close();
                    game.left();
                    if let Some(o) = outbox {
                        game.linked(o);
                    }
                    (playing, menu_open, typing) = (false, true, None);
                    front.show(Page::Reconfiguring);
                    fixtures.clear();
                    particles.clear();
                    sound.hush();
                }
                net::FromNet::Radius(r) => {
                    sent_view = r.max(2);
                    view_distance.store(sent_view.min(i32::from(config.view_distance)), std::sync::atomic::Ordering::Relaxed);
                }
                net::FromNet::Dialogs(d) => {
                    sheets.known = *d;
                    front.custom = sheets.pause_button();
                }
                net::FromNet::Dialog(Some(d)) => sheets.show(&d),
                net::FromNet::Dialog(None) => sheets.taken_back(),
                net::FromNet::Commands(tree) => game.suggest.tree = Some(tree),
                net::FromNet::Suggestions(body) => game.suggest.answer(&body),
                net::FromNet::ChatTypes(types) => game.overlay.chat_types = types,
                net::FromNet::Joined { outbox, talk, me, entity_id, game_mode, hardcore, asks, online } => {
                    (game.overlay.online, game.overlay.me) = (online, me.0.clone());
                    (playing, menu_open) = (true, false);
                    (game.advancements.open, game.stats.open) = (false, false);
                    sheets.close();
                    game.joined(outbox, talk, me, entity_id, game_mode);
                    (game.overlay.hardcore, game.overlay.asks) = (hardcore, asks);
                }
                net::FromNet::GameMode(mode) => game.set_game_mode(mode),
                net::FromNet::Abilities { flags, fly_speed, walk_speed } => game.abilities(flags, fly_speed, walk_speed),
                net::FromNet::HeldSlot(slot) => game.slot = slot.clamp(0, 8),
                net::FromNet::Teleport { id, pos, yaw, pitch, delta, relatives } => game.teleport(id, pos, yaw, pitch, delta, relatives),
            }
        }
        skins::now(begun.elapsed().as_secs() as u32);
        while let Ok(new) = fetched_skins.try_recv() {
            let at = match new.kind {
                skins::Kind::Skin => models.wardrobe.skins.get(18 + usize::from(new.room)).copied(),
                skins::Kind::Cape => models.pictures.get(&format!("cape{}", new.room)).map(|p| [p[0], p[1]]),
            };
            if let Some([x, y]) = at {
                images.entities.put(u32::from(x), u32::from(y), 64, &new.pixels);
                if new.kind == skins::Kind::Skin {
                    pictures::skin(new.room, &new.pixels);
                }
                new.arrived();
            }
        }
        for _ in 0..MESHES_A_FRAME {
            let Ok(msg) = meshes.try_recv() else { break };
            let old = match msg {
                mesher::FromMesher::Section([x, y, z], mesh, found) => {
                    fixtures.found([x, y, z], found);
                    if let Some(m) = &mesh {
                        m.arrive();
                    }
                    if !chunks.contains(x, z)
                        && let Some(stale) = chunks.insert(x, z, Vec::new())
                    {
                        retired.extend(stale.into_iter().flatten().map(|m| (frame, m)));
                    }
                    let sections = chunks.get_mut(x, z).unwrap();
                    if sections.len() <= y as usize {
                        sections.resize_with(y as usize + 1, || None);
                    }
                    std::mem::replace(&mut sections[y as usize], mesh)
                }
                mesher::FromMesher::Forget(x, z) => {
                    fixtures.forget(x, z);
                    retired.extend(chunks.remove(x, z).into_iter().flatten().flatten().map(|m| (frame, m)));
                    None
                }
                mesher::FromMesher::Clear => {
                    retired.extend(chunks.drain().flatten().flatten().map(|m| (frame, m)));
                    seen.clear();
                    None
                }
                mesher::FromMesher::Visible(sections, open) => {
                    seen = sections;
                    seen_open = world::Grid::new();
                    for ((x, z), mask) in open {
                        seen_open.insert(x, z, mask);
                    }
                    None
                }
            };
            retired.extend(old.map(|m| (frame, m)));
        }
        retired.retain(|(f, _)| frame < f + 3);
        old_clouds.retain(|(f, _)| frame < f + 3);

        // Java gives up after thirty silent seconds too.
        if playing && sys::seconds().saturating_sub(net::HEARD.load(std::sync::atomic::Ordering::Relaxed)) > 30 && game.connected() {
            say!("nothing heard for 30 seconds");
            silent = true;
            game.hang_up();
        }
        parts.done("news");
        let now = Instant::now();
        let elapsed = now.duration_since(last).as_secs_f32();
        let dt = elapsed.min(0.1);
        last = now;
        let (pad, touched) = if DEMO {
            script.read()
        } else {
            let s = pad_state.read();
            (s, touch(&s))
        };
        // What was pressed for a screen or a menu does nothing in the game until it is let go.
        let was_away = std::mem::replace(&mut away, true);
        stale = if was_away { pad.hold.0 } else { stale & pad.hold.0 };
        if let Some(text) = script.say.take() {
            game.type_chat(&text);
        }
        let mut now_controls = Controls::from_gamepad(&pad, stale, &config.binds, config.swap_sticks);
        if !DEMO {
            [now_controls.up, now_controls.down, now_controls.left, now_controls.right] = pad_state.steps(&pad, menu_open || typing.is_some() || sheets.is_open() || game.book.is_some());
        }
        if game.scoping() {
            now_controls.look_x /= 8.0;
            now_controls.look_y /= 8.0;
        }
        now_controls.look_x *= config.sensitivity;
        now_controls.look_y *= if config.invert_look { -config.sensitivity } else { config.sensitivity };
        now_controls.touch = touched.filter(|_| !was_touched);
        now_controls.finger = touched;
        was_touched = touched.is_some();
        if let Some(why) = game.died.take() {
            sheets.close();
            game.book = None;
            (game.advancements.open, game.stats.open) = (false, false);
            if game.overlay.asks {
                front.show(Page::Dead { why, score: game.overlay.score, hardcore: game.overlay.hardcore });
                (menu_open, typing) = (true, None);
            } else {
                game.respawn();
            }
        }
        // Who the GamePad is for: the keyboard, a menu, or the game and its screens.
        let mut busy_with = true;
        let click = || sound::Cue { what: sound::What::Named("ui.button.click".into()), at: None, volume: 0.25, pitch: 1.0, source: 10 };
        if let Some((keyboard, what)) = &mut typing {
            if let Some(text) = script.typed.take() {
                keyboard.text = text;
            }
            if matches!(what, Typing::Chat) {
                game.help(&keyboard.text);
                keyboard.aid(&game.suggest.aid);
            }
            match keyboard.input(&now_controls) {
                keyboard::Typed::More => {}
                keyboard::Typed::Cancelled => {
                    if matches!(what, Typing::SignLine) {
                        game.write_sign(None);
                    }
                    typing = None;
                }
                keyboard::Typed::Done(text) => {
                    match what {
                        Typing::Chat => game.type_chat(&text),
                        Typing::Search => game.screens.search(text),
                        Typing::ItemName => game.rename(text),
                        Typing::SignLine => game.write_sign(Some(text)),
                        Typing::Dialog => sheets.typed(text),
                        Typing::BookPage | Typing::BookTitle => {
                            if let Some(b) = &mut game.book {
                                b.typed(text, matches!(what, Typing::BookTitle));
                            }
                        }
                        what => front.typed(*what, text, &mut config),
                    }
                    game.settings = config.clone();
                    typing = None;
                }
            }
        } else if let Some(credits) = &mut game.credits {
            credits.input(&now_controls);
            if credits.done {
                // After the poem the server waits; from the menu, back to it.
                if credits.poem {
                    game.respawn();
                }
                game.credits = None;
            }
        } else if sheets.is_open() {
            let wish = sheets.input(&now_controls, dt);
            if wish.is_some() {
                sound.play(click());
            }
            match wish {
                None | Some(dialog::Wish::Clicked) => {}
                Some(dialog::Wish::Command(c)) => game.clicked(c),
                Some(dialog::Wish::Custom(id, payload)) => game.answer(id, payload),
                Some(dialog::Wish::Type(prompt, text, most)) => typing = Some((keyboard::Keyboard::new(&prompt, &text, most), Typing::Dialog)),
                Some(dialog::Wish::Leave) => {
                    left = true;
                    game.hang_up();
                }
            }
        } else if let Some(wish) = game.book.as_mut().filter(|_| !menu_open).map(|b| b.input(&now_controls)) {
            match wish {
                Some(book::Wish::Turned) => game.cue_named("item.book.page_turn", None, 1.0, 1.0),
                Some(_) => sound.play(click()),
                None => {}
            }
            let mut type_it = |prompt: &str, text: &str, most, what| {
                let mut k = keyboard::Keyboard::new(prompt, text, most);
                k.lines = matches!(what, Typing::BookPage);
                typing = Some((k, what));
            };
            match wish {
                None | Some(book::Wish::Turned | book::Wish::Clicked) => {}
                Some(book::Wish::Page(text)) => type_it("Book page", &text, book::LETTERS, Typing::BookPage),
                Some(book::Wish::Title(text)) => type_it("Book title", &text, book::TITLE, Typing::BookTitle),
                Some(book::Wish::Send(p)) => game.says(p),
                Some(book::Wish::Close(p)) => {
                    game.book = None;
                    if let Some(p) = p {
                        game.says(p);
                    }
                }
                Some(book::Wish::Click(c)) => {
                    let closes = matches!(c, dialog::Click::Command(_));
                    match sheets.press(c) {
                        Some(dialog::Wish::Command(c)) => game.clicked(c),
                        Some(dialog::Wish::Custom(id, payload)) => game.answer(id, payload),
                        _ => {}
                    }
                    if closes
                        && let Some(b) = game.book.take()
                        && let Some(p) = b.closed()
                    {
                        game.says(p);
                    }
                }
            }
        } else if game.advancements.open {
            let (heard, p) = game.advancements.input(&now_controls, dt);
            if heard {
                sound.play(click());
            }
            if let Some(p) = p {
                game.says(p);
            }
        } else if game.stats.open {
            if game.stats.input(&now_controls, dt) {
                sound.play(click());
            }
        } else if menu_open {
            let before = front.page.clone();
            let wish = front.input(&now_controls, &mut config);
            if (wish.is_some() && !matches!(wish, Some(Wish::Save))) || front.page != before {
                sound.play(click());
            }
            match wish {
                None => {}
                Some(Wish::Join(server)) => {
                    front.alone = false;
                    front.show(Page::Connecting);
                    left = false;
                    let (host, port) = server.split();
                    net = join(&config, net::Target::Server(host, port));
                }
                Some(Wish::Play(creative)) => {
                    front.alone = true;
                    front.show(Page::Connecting);
                    left = false;
                    net = join(&config, net::Target::World("world".into(), given.clone(), creative));
                }
                Some(Wish::Resume) => menu_open = false,
                Some(Wish::Type(prompt, text, most, what)) => typing = Some((keyboard::Keyboard::new(prompt, &text, most), what)),
                Some(Wish::Quit) if !quitting => unsafe {
                    say!("quitting");
                    sys::flush();
                    // Once only: the system then takes the screens, and tells us to end.
                    quitting = true;
                    cafe_sys::sysapp::launch_menu();
                    // Cemu has no menu to go to; a demo build ends by itself, to see that it can.
                    quit = DEMO;
                },
                Some(Wish::Quit) => {}
                Some(Wish::Save) => {
                    if config.view_distance != game.settings.view_distance {
                        view_wished = Some(Instant::now());
                    }
                    particles.few = config.particles;
                    sound.loud(config.volumes[0] * config.volumes[1], config.volumes[0]);
                    config.save();
                    game.settings = config.clone();
                    *text::BINDS.write().unwrap() = Some(config.binds);
                }
                Some(Wish::Custom) => sheets.open_addition(),
                Some(Wish::Credits) => game.credits = Some(credits::Credits::new(false)),
                Some(Wish::Link(url)) => sheets.link(url),
                Some(Wish::Advancements) => {
                    let p = game.advancements.show();
                    game.says(p);
                }
                Some(Wish::Statistics) => {
                    game.stats.show();
                    // Asks for them.
                    game.says(play::Serverbound::ClientCommand(play::ClientCommand { action: 1 }));
                }
                Some(Wish::Respawn) => {
                    game.respawn();
                    menu_open = false;
                }
                Some(Wish::Leave) => {
                    if playing {
                        left = true;
                        game.hang_up();
                        // Java's "Saving world" until the built-in server has stopped.
                        if front.alone {
                            front.show(Page::Saving);
                        }
                    } else {
                        // Still connecting: let it come to nothing.
                        left = true;
                        game.hang_up();
                        front.show(Page::Title);
                    }
                }
            }
        } else if let Some(name) = game.screens.asks.take() {
            typing = Some((keyboard::Keyboard::new("Item name", &name, 50), Typing::ItemName));
        } else if let Some((_, _, lines)) = &game.sign {
            let prompt = ["Sign: first line", "Sign: second line", "Sign: third line", "Sign: fourth line"][lines.len().min(3)];
            typing = Some((keyboard::Keyboard::new(prompt, "", 30), Typing::SignLine));
        } else if now_controls.menu && !game.screens.is_open() {
            front.show(Page::Pause);
            menu_open = true;
            game.stop_playing();
        } else if let Some(text) = game.screens.seeks.take() {
            typing = Some((keyboard::Keyboard::new("Search recipes", &text, 50), Typing::Search));
        } else if now_controls.minus && game.turn_book() {
        } else if now_controls.minus && game.screens.searching().is_some() {
            let text = game.screens.searching().unwrap_or("").to_string();
            typing = Some((keyboard::Keyboard::new("Search Items", &text, 40), Typing::Search));
        } else if now_controls.chat && !game.screens.is_open() {
            let mut k = keyboard::Keyboard::new("Chat (a command starts with /)", "", 256);
            k.said = Some(game.suggest.said.clone());
            game.suggest.forget();
            typing = Some((k, Typing::Chat));
            game.stop_playing();
        } else if now_controls.quick && !game.screens.is_open() && sheets.open_quick() {
            game.stop_playing();
        } else {
            busy_with = false;
            game.screen_input(&now_controls, dt, &entities);
        }
        let idle = busy_with || game.screens.is_open();
        list_held = now_controls.list && !idle || (list_held && now_controls.list);
        game.overlay.list_open = list_held;
        if now_controls.perspective && !idle {
            game.perspective = (game.perspective + 1) % 3;
        }
        away = idle;
        controls.merge(if idle || was_away { Controls::idle() } else { now_controls });
        parts.done("input");
        // Ticks at 20 a second; looking and drawing every frame, between ticks. Minecraft.runTick: after a
        // slow frame, up to ten to catch up (the rest is lost); fewer, and the world goes slow after every hitch.
        tick_time += elapsed;
        let due = (tick_time / TICK) as u32;
        tick_time -= due as f32 * TICK;
        for _ in 0..due.min(10) {
            age = age.wrapping_add(1);
            let w = world.read().unwrap();
            if playing {
                game.tick(&mut controls, &w, &blocks, &models, &entities, &entity_types, &mut particles);
                let eye = camera.eye;
                let day = (skybox == Skybox::Overworld).then(|| sky::sun_angle(ticks as f32 % 24000.0) / 360.0);
                pictures::tick(eye[0], eye[2], camera.yaw, day);
                if age % 20 == 0 {
                    podium = if skybox == Skybox::End { (40..120).rev().find(|y| w.state(0, *y, 0).is_some_and(|s| s != 0)).map(|y| y + 1) } else { None };
                }
                entities::tick(&entities, entities::Now { world: &w, blocks: &blocks, models: &models, rain: rain[0], thunder: thunder[0], nether: skybox == Skybox::Nether, time: 0, eye });
            }
            for v in [&mut rain, &mut thunder] {
                v[0] += (v[1] - v[0]).clamp(-0.01, 0.01);
            }
            let r = &mut particles.random;
            // LightmapRenderStateExtractor.tick: torchlight flickers.
            flicker = (flicker + (r.float() - r.float()) * r.float() * r.float() * 0.1) * 0.9;
            // LocalPlayer.aiStep, AtmosphericFogEnvironment, GameRenderer.tick and the Darkness
            // effect's blending.
            let c = camera.eye.map(|v| v.floor() as i32);
            let wet = playing && game.eye_in(camera.eye, &w, &models, &blocks) == EyeIn::Water;
            let used = if game.game_mode == 3 { 10.0 } else { 1.0 };
            seeing.water = if wet { (seeing.water + used).min(600.0) } else { (seeing.water - 10.0).max(0.0) };
            let open = w.light_at(c[0], c[1], c[2]).map_or(0.0, |(s, _)| ((f32::from(s) - 8.0) / 7.0).clamp(0.0, 1.0));
            let falls = if here.as_ref().is_some_and(|b: &pack::Biome| b.falls > 0) { 1.0 } else { 0.5 };
            seeing.rain += (rain[0] * open * falls - seeing.rain) * 0.2;
            // Level.isRainingAt, for the player's feet and head.
            game.rained_on = rain[0] > 0.2
                && here.as_ref().is_some_and(|b: &pack::Biome| b.falls == 1)
                && game.player.as_ref().is_some_and(|p| [0.0, p.height].iter().any(|h| w.light_at(p.pos[0].floor() as i32, (p.pos[1] + h).floor() as i32, p.pos[2].floor() as i32).is_some_and(|l| l.0 == 15)));
            let (boss_dark, _) = game.overlay.boss_weather();
            seeing.boss = (seeing.boss + if boss_dark { 0.05 } else { -0.05 }).clamp(0.0, 1.0);
            seeing.dark = match game.overlay.effects.get(&overlay::effect::DARKNESS) {
                Some(e) => (seeing.dark + if e.left < 0 || e.left > 22 { 1.0 } else { -1.0 } / 22.0).clamp(0.0, 1.0),
                None => 0.0,
            };
            let pos = game.player.as_ref().filter(|_| playing).map(|p| p.pos);
            let portal = pos.and_then(|p| veil::portal_at(p, &w, &blocks));
            if veil.tick(portal, game.overlay.effects.get(&overlay::effect::NAUSEA).map(|e| e.left)) {
                game.cues.push(sound::Cue { what: sound::What::Named("block.portal.trigger".into()), at: None, volume: 0.25, pitch: 0.8 + particles.random.float() * 0.4, source: 8 });
            }
            if playing {
                ambience.tick(camera.eye, &w, here.as_ref(), &mut particles, &mut game.cues);
            }
            weather.tick(camera.eye, rain[0], &w, &models, &biome_looks, &server_biomes, age, &mut particles, &mut game.cues);
        }
        if !game.changes.is_empty() {
            let _ = to_mesher.send(mesher::ToMesher::Blocks(std::mem::take(&mut game.changes)));
        }
        parts.done("ticks");
        let t = tick_time / TICK;
        if game.free_camera {
            camera.fly(&pad, dt);
        } else if playing {
            game.look(&controls, dt);
            if let Some((eye, yaw, pitch)) = game.camera(f64::from(t), &world.read().unwrap(), &blocks) {
                camera = Camera { eye, yaw, pitch };
            }
            if let Some((eye, yaw, pitch)) = game.watching.and_then(|id| entities.lock().ok()?.view(id, t)) {
                camera = Camera { eye: eye.map(|v| v as f32), yaw: yaw.to_radians() + core::f32::consts::PI, pitch: -pitch.to_radians() };
            }
        }
        *eye.lock().unwrap() = camera.eye;
        let [forward, right, up] = camera.ways();
        sound.ear(camera.eye, right);
        for (at, song) in game.discs.drain(..) {
            sound.disc(at, song, config.volumes[2]);
        }
        for quiet in game.quiets.drain(..) {
            sound.quiet(quiet);
        }
        for mut cue in game.cues.drain(..) {
            cue.volume *= config.volumes[usize::from(cue.source).clamp(1, 10)];
            if cue.volume > 0.0 {
                sound.play(cue);
            }
        }

        // The world clock runs on between the server's time packets (20 ticks a second).
        ticks += f64::from(tick_rate) * 20.0 * f64::from(dt);
        // Java waits a moment too, while the slider moves.
        if view_wished.is_some_and(|w| w.elapsed().as_millis() > 600) {
            view_wished = None;
            view_distance.store(sent_view.min(i32::from(config.view_distance)), std::sync::atomic::Ordering::Relaxed);
            game.tell_settings();
        }
        let view_blocks = view_distance.load(std::sync::atomic::Ordering::Relaxed) as f32 * 16.0;
        let moving_now = moving(&moves, age);
        let w = world.read().unwrap();
        let eye_in = if playing { game.eye_in(camera.eye, &w, &models, &blocks) } else { EyeIn::Air };
        let biome = blended(&w, camera.eye, &biome_looks, &server_biomes);
        let of = |b: &pack::Biome| if b.music.is_empty() { "music.game".to_string() } else { b.music.clone() };
        sound.tune(match () {
            _ if game.credits.is_some() => sound::Tune { now: true, ..sound::Tune::game(credits::Credits::MUSIC) },
            _ if !playing => sound::Tune::menu(),
            _ if skybox == Skybox::End => sound::Tune { now: true, ..sound::Tune::game(if game.overlay.fights_dragon() { "music.dragon" } else { "music.end" }) },
            _ if eye_in == EyeIn::Water && biome.as_ref().is_some_and(|b| b.name.contains("ocean") || b.name.contains("river")) => sound::Tune::game("music.under_water"),
            _ if game.game_mode == 1 && skybox == Skybox::Overworld => sound::Tune::game("music.creative"),
            _ => sound::Tune::game(&biome.as_ref().map_or("music.game".into(), of)),
        });
        sound.hum(if !playing { "" } else if eye_in == EyeIn::Water { "ambient.underwater.loop" } else { biome.as_ref().map_or("", |b| b.hum.as_str()) });
        here = biome.clone();
        let water_vision = (seeing.water / 100.0).min(1.0) * 0.6 + ((seeing.water - 100.0) / 500.0).clamp(0.0, 1.0) * 0.4;
        let sky = Sky::new(&Weather {
            skybox,
            time: ticks,
            rain: rain[0],
            thunder: thunder[0],
            biome: biome.as_ref(),
            view_distance: view_blocks,
            eye: camera.eye,
            forward,
            eye_in,
            gamma: config.brightness,
            night_vision: match game.overlay.effects.get(&overlay::effect::NIGHT_VISION) {
                Some(e) if e.left < 0 || e.left > 200 => 1.0,
                // It flashes before it goes.
                Some(e) => 0.7 + ((e.left as f32 - t) * core::f32::consts::PI * 0.2).sin() * 0.3,
                None if eye_in == EyeIn::Water && game.overlay.has(overlay::effect::CONDUIT_POWER).is_some() => water_vision,
                None => 0.0,
            },
            water_vision,
            rain_fog: seeing.rain,
            flicker,
            blind: game.overlay.effects.get(&overlay::effect::BLINDNESS).map(|e| e.left as f32),
            dark: game.overlay.has(overlay::effect::DARKNESS).map(|_| {
                let pulse = ((age as f32 + t) * core::f32::consts::PI * 0.025).cos() * 0.45 * seeing.dark;
                (seeing.dark, pulse.max(0.0))
            }),
            boss_dark: seeing.boss,
            boss_fog: game.overlay.boss_weather().1,
            spectator: game.game_mode == 3,
            fire_proof: game.overlay.has(overlay::effect::FIRE_RESISTANCE).is_some(),
            min_y: min_y as f32,
            flat,
        });

        // Camera.calculateFov and modifyFovBasedOnDeathOrFluid: the speed's effect is scaled already.
        let mut fov = config.fov * game.zoom(t);
        if let Some(time) = game.hand.death_time(t) {
            fov /= (1.0 - 500.0 / (time.min(20.0) + 500.0)) * 2.0 + 1.0;
        }
        if matches!(eye_in, EyeIn::Water | EyeIn::Lava) {
            fov *= 1.0 + (0.857_142_87 - 1.0) * config.fov_effects;
        }
        let shake = if playing && !game.free_camera { game.hand.shake(t, config.view_bobbing, config.damage_tilt).mul(&veil.spin(t)) } else { Place::HERE };
        parts.done("sky");
        let my_uuid = game.me.1;
        let my_looks = entities.lock().ok().and_then(|a| a.skin(my_uuid));
        let my_skin = my_looks.map_or_else(|| skins::default(my_uuid), skins::Skin::number);
        let mut canvas = ui::Canvas::new(&interface, &uses, begun.elapsed().as_secs_f32());
        // The GamePad's own, where it shows the inventory and nothing else.
        let mut pad_canvas = ui::Canvas::new(&interface, &uses, begun.elapsed().as_secs_f32());
        let on_pad = playing && game.pad_inventory() && game.player.is_some();
        let covered = menu_open || sheets.is_open() || game.book.is_some() || game.credits.is_some() || on_pad && typing.is_some();
        draw.begin(age as f32 + t);
        let mut figures = false;
        if playing {
            let aspect = gfx.tv.width as f32 / gfx.tv.height as f32;
            let view_proj = camera.view_proj(aspect, fov, &shake);
            if let Some(old) = sky_renderer.prepare(&sky, &interface, &images, &mut draw) {
                old_clouds.push((frame, old));
            }
            let all_maps = game.maps.clone();
            let paper = maps::Paper { maps: &all_maps, image: images.own(maps::NAME).unwrap(), atlas: &interface };
            let scene = entities::Scene {
                world: &w,
                blocks: &blocks,
                models: &models,
                items: &uses,
                atlas: &interface,
                moving: &moving_now,
                air: &sky.air,
                view_proj: &view_proj,
                age: age as f32 + t,
                partial: t,
                open: &seen_open,
                min_y,
                me: game.entity_id,
                aimed: game.entity_target,
                outside: game.outside(),
                podium,
                rod: std::array::from_fn(|i| camera.eye[i] + forward[i] * 0.8 + right[i] * 0.45 - up[i] * 0.2),
                paper: &paper,
                board: &game.overlay,
                // LevelExtractor: the render distance over 8, from 1 to 2.5 (times the
                // entity distance setting, 100%).
                view_scale: f64::from(view_blocks / 16.0 / 8.0).clamp(1.0, 2.5),
            };
            fixtures.prepare(&seen, &scene, &mut draw);
            let names = on_pad || !game.screens.is_open() && !menu_open;
            parts.done("fixtures");
            entity_renderer.prepare(&entities, if game.outside() || game.free_camera { i32::MIN } else { game.watching.unwrap_or(game.entity_id) }, names, &scene, &mut draw);
            parts.done("entities");
            game.draw_cracks(&w, &models, &mut draw);
            weather.draw(camera.eye, rain[0], age as f32 + t, &sky.air, &w, &images, &mut draw);
            game.border.draw(t, begun.elapsed().as_secs_f32() % 300.0, camera.eye, view_blocks, &images, &mut draw);
            particles.draw(t, &sky.air, right, up, &w, &interface, &mut draw);
            parts.done("particles");
            // The hand, in its own space in front of the eye.
            if !game.free_camera && game.game_mode != 3 && game.perspective == 0 && game.overlay.bed.is_none() && !game.scoping() {
                draw.phase(Phase::Hand);
                let c = camera.eye.map(|v| v.floor() as i32);
                let (s, b) = w.light_at(c[0], c[1], c[2]).unwrap_or((15, 0));
                let lit = sky.air.light(f32::from(s), f32::from(b));
                // Out of the hand's space, for the lamps.
                let turn = Place(std::array::from_fn(|i| [right[i], up[i], -forward[i], 0.0]));
                let space = game.hand.space(t, camera.degrees(), config.view_bobbing, config.damage_tilt);
                let arm = |left: bool, place: &Place, draw: &mut draw::Draw| mobs::arm(&models, &entity_types[player_type], my_skin, left, &space.mul(place), &turn, lit, draw);
                let hands = game.hands_shown();
                if !hands[1] {
                } else if let Some(map) = game.map_in(1) {
                    let (place, under) = game.hand.small_map(t, true);
                    arm(true, &under, &mut draw);
                    paper.held(map, &space.mul(&place), lit, &mut draw);
                } else if let Some(id) = game.shown(1) {
                    let place = space.mul(&game.hand.item(t, game.use_pose(1), game.held(1), true));
                    things::item(&mut draw, &uses, &models, &moving_now, id, things::Where::OwnLeft, &place, &turn, lit);
                }
                match game.shown(0).filter(|_| hands[0]) {
                    _ if !hands[0] => {}
                    Some(_) if game.map_in(0).is_some() => {
                        let map = game.map_in(0).unwrap();
                        let place = if game.shown(1).is_none() {
                            let (place, arms) = game.hand.map(t, camera.degrees()[0]);
                            arm(false, &arms[0], &mut draw);
                            arm(true, &arms[1], &mut draw);
                            place
                        } else {
                            let (place, under) = game.hand.small_map(t, false);
                            arm(false, &under, &mut draw);
                            place
                        };
                        paper.held(map, &space.mul(&place), lit, &mut draw);
                    }
                    Some(id) => {
                        let place = space.mul(&game.hand.item(t, game.use_pose(0), game.held(0), false));
                        things::item(&mut draw, &uses, &models, &moving_now, id, things::Where::Own, &place, &turn, lit);
                    }
                    None => arm(false, &game.hand.arm(t), &mut draw),
                }
            }
            // ScreenEffectRenderer.renderItemActivationAnimation: a totem comes at the screen.
            if let Some((id, left, off)) = game.activated {
                draw.phase(Phase::Hand);
                let turn = Place(std::array::from_fn(|i| [right[i], up[i], -forward[i], 0.0]));
                let place = hand::activated((40 - left) as f32 + t, off);
                things::item(&mut draw, &uses, &models, &moving_now, id, things::Where::Fixed, &place, &turn, [1.0; 3]);
            }
            if !game.free_camera && game.perspective == 0 {
                let (burning, frozen) = entities.lock().map_or((false, 0.0), |a| a.suffers(game.entity_id));
                let solid = game.game_mode != 3 && game.overlay.bed.is_none();
                let worn = veil::Worn { burning, frozen, pumpkin: game.in_pumpkin(), scoping: game.scoping(), eye_in, solid };
                let [pitch, yaw] = camera.degrees();
                veil.draw(t, camera.eye, [yaw, pitch], &worn, &w, &models, &blocks, &moving_now, &sky.air, &interface, &images, &mut draw);
            }
            parts.done("hand");
            // Gui.renderVignette: darker at the edges where it is dark.
            let c = camera.eye.map(|v| v.floor() as i32);
            let bright = w.light_at(c[0], c[1], c[2]).map_or(1.0, |(s, b)| {
                let level = (f32::from(s) - (11.0 * (1.0 - sky.daylight)).floor()).max(f32::from(b)) / 15.0;
                level / (4.0 - 3.0 * level)
            });
            vignette += ((1.0 - bright).clamp(0.0, 1.0) - vignette) * (dt * 0.2).min(1.0);
            if config.vignette {
                canvas.vignette(&edges, vignette, game.border.warning(f64::from(camera.eye[0]), f64::from(camera.eye[2])));
            }
            if game.overlay.waypoints.any()
                && let Some(p) = &game.player
            {
                let [pitch, yaw] = camera.degrees();
                let somebody = |u: u128| {
                    let around = entities.lock().ok()?;
                    let e = around.map.values().find(|e| e.uuid == u)?;
                    let [x, y, z] = e.at();
                    Some([x, y + f64::from(entity_types[e.kind as usize].height) * 0.9, z])
                };
                let view = locator::View { eye: camera.eye, feet: p.pos, pitch, yaw, fov, view_proj: &view_proj, me: my_uuid, somebody: &somebody };
                *game.overlay.dots.borrow_mut() = game.overlay.waypoints.dots(&view);
            }
            game.draw(&mut canvas, on_pad.then_some(&mut pad_canvas), t, list_held, covered);
            if !covered && (on_pad || game.screens.is_open()) {
                let list = game.screens.figures(if on_pad { game.screens.zoom() } else { 1.0 }, &game.maps.borrow());
                // Held right and left, then feet, legs, chest, head; the slots run the other way.
                let slot = |i: usize| game.screens.slot(i).map(|s| look::of(s));
                let worn = [slot(screen::HOTBAR + game.slot as usize), slot(screen::OFF_HAND), slot(8), slot(7), slot(6), slot(5), None, None];
                figures = !list.is_empty();
                entity_renderer.figures(&list, (&entity_types[player_type], my_looks, my_uuid), &worn, game.screens.tome(), &entities, &scene, &mut draw);
            }
        } else {
            panorama(&mut draw, &images, begun.elapsed().as_secs_f32());
        }
        if let Some(credits) = game.credits.as_ref().filter(|c| c.poem) {
            credits.backdrop(&mut draw, &images, &interface, age as f32 + t);
            figures = true;
        }
        drop(w);
        for ([x, y], pixels) in entity_renderer.mobs.painted() {
            images.entities.put(u32::from(x), u32::from(y), 64, &pixels);
        }
        for ([x, y], pixels) in pictures::new() {
            images.atlas.put(x, y, 32, &pixels);
        }
        game.maps.borrow_mut().upload(&images);
        draw.finish();
        if let Some(credits) = &mut game.credits {
            canvas.before();
            credits.draw(&mut canvas, &words, &game.me.0, &edges, dt);
        }
        // Menus and the keyboard are on both: the GamePad is where they are touched.
        for c in [&mut canvas, &mut pad_canvas].into_iter().take(if on_pad { 2 } else { 1 }) {
            if let Some(b) = game.book.as_mut().filter(|_| playing && !menu_open) {
                let live = typing.as_ref().filter(|t| matches!(t.1, Typing::BookPage | Typing::BookTitle)).map(|t| t.0.text.as_str());
                b.draw(c, &words, &game.me.0, live);
            }
            if sheets.is_open() {
                sheets.draw(c, &uses);
            } else if game.advancements.open {
                game.advancements.draw(c, dt);
            } else if game.stats.open {
                game.stats.draw(c);
            } else if menu_open && game.credits.is_none() {
                front.draw(c, &config, playing);
            } else if playing && game.terrain_loading() {
                // LevelLoadingScreen: until the chunk the player stands in is there.
                c.rect(0.0, 0.0, ui::WIDTH, ui::HEIGHT, [0, 0, 0, 200]);
                c.centred("Loading terrain...", ui::HEIGHT / 2.0 - 30.0, [255, 255, 255, 255]);
            }
            if let Some((keyboard, what)) = &typing {
                if matches!(what, Typing::Chat) {
                    game.overlay.draw_chat(c, 100.0, true, &config);
                }
                keyboard.draw(c);
            }
        }
        if playing && let Some(s) = game.advancements.draw_toasts(&mut canvas) {
            sound.play(sound::Cue { what: sound::What::Named(s.into()), at: None, volume: 1.0, pitch: 1.0, source: 10 });
        }
        if config.show_fps {
            canvas.text(&fps_text, 2.0, 2.0, ui::WHITE);
        }
        ui.upload([&canvas, &pad_canvas]);
        parts.done("interface");
        hud.next_frame();
        let shapes = if playing && (!idle || on_pad && !busy_with) { game.shapes(&world.read().unwrap(), &blocks) } else { hud::Shapes::default() };

        let own_picture = on_pad || config.gamepad == sys::GamePad::Sharp;
        for (which, screen) in [&mut gfx.tv, &mut gfx.drc].into_iter().take(if own_picture { 2 } else { 1 }).enumerate() {
            if on_pad && which == 1 {
                screen.begin([0.1, 0.1, 0.12]);
                ui.render(&images.atlas, 1, false);
                if figures {
                    screen.clear_depth();
                    draw.render(Phase::Figure, &Mat4::flat(ui::WIDTH, ui::HEIGHT, 400.0), &sky.air, &images, &textures);
                }
                ui.render(&images.atlas, 1, true);
                continue;
            }
            let aspect = screen.width as f32 / screen.height as f32;
            screen.begin(sky.air.fog_color);
            if playing {
                let view_proj = camera.view_proj(aspect, fov, &shake);
                let frustum = Frustum::new(&view_proj);
                sky_renderer.render(&sky, &view_proj, &draw, &images, &textures);
                let light = terrain::Frame { view_proj, air: sky.air, moving: &moving_now };
                pipeline.begin(&light, &textures);
                // Nearest first: what they cover isn't coloured in again.
                let visible: Vec<&Mesh> =
                    seen.iter().filter_map(|&[x, y, z]| chunks.get(x, z)?.get(y as usize)?.as_ref()).filter(|m| m.visible(&frustum, camera.eye, view_blocks)).collect();
                for mesh in &visible {
                    drawn_vertices += pipeline.draw(mesh, camera.eye);
                }
                drawn_total += visible.len();
                draw.render(Phase::World, &view_proj, &sky.air, &images, &textures);
                hud.render(&shapes, &view_proj);
                // Translucent quads last, the farthest chunks first, so nearer water covers farther.
                pipeline.begin(&light, &textures);
                pipeline.begin_translucent();
                for mesh in visible.iter().rev().filter(|m| m.has_translucent()) {
                    pipeline.draw_translucent(mesh);
                }
                if config.clouds {
                    sky_renderer.render_clouds(&sky, &view_proj, &draw, &images, &textures);
                }
                draw.render(Phase::Late, &view_proj, &sky.air, &images, &textures);
                screen.clear_depth();
                let own = Mat4::perspective(70f32.to_radians(), aspect, 0.05, 100.0);
                draw.render(Phase::Hand, &own, &sky.air, &images, &textures);
            } else {
                draw.render(Phase::Sky, &Mat4::perspective(85f32.to_radians(), aspect, 0.05, 10.0), &sky.air, &images, &textures);
            }
            ui.render(&images.atlas, 0, false);
            if figures && (!on_pad || game.credits.is_some()) {
                screen.clear_depth();
                draw.render(Phase::Figure, &Mat4::flat(ui::WIDTH, ui::HEIGHT, 400.0), &sky.air, &images, &textures);
            }
            ui.render(&images.atlas, 0, true);
        }
        parts.done("drawing");
        let took = now.elapsed().as_secs_f32() * 1000.0;
        busy += took;
        worst = worst.max(took);
        slow += u32::from(took > 1000.0 / 60.0);
        gfx.swap(own_picture);
        frame += 1;

        frames += 1;
        if second.elapsed().as_secs_f32() >= 1.0 {
            let work = busy / frames as f32;
            fps_text = format!("{frames} fps, {work:.1} ms");
            // Every five seconds is enough for the log.
            seconds += 1;
            if seconds.is_multiple_of(5) && playing {
                let meshes = || chunks.iter().flat_map(|(_, sections)| sections.iter().flatten());
                say!(
                    "{frames} fps ({work:.1} ms of work a frame, {slow} over 16.7, the longest {worst:.1}), at {:.0} {:.0} {:.0}; drawing {} sections, {} K vertices; keeping {} ({} MiB); {} MiB free, {} MiB in small pieces",
                    camera.eye[0],
                    camera.eye[1],
                    camera.eye[2],
                    drawn_total / frames as usize,
                    drawn_vertices / frames as usize / 1000,
                    meshes().count(),
                    (meshes().map(Mesh::len).sum::<usize>() * size_of::<terrain::Vertex>()) >> 20,
                    heap::left() >> 20,
                    heap::pieces() >> 20,
                );
            }
            if seconds.is_multiple_of(5) && playing {
                say!("a frame's work, ms:{}; {} entities near, {} drawn; {} block entities drawn", parts.tell(frames), entity_renderer.near, entity_renderer.drawn, fixtures.drawn);
            }
            parts.clear();
            (drawn_total, drawn_vertices, frames, busy, second, worst, slow) = (0, 0, 0, 0.0, Instant::now(), 0.0, 0);
        }
    }
    say!("exiting");
    sys::flush();
    // In order: nobody talks to the server, the mixer or the card any more when they go. (Closed from the HOME
    // menu, the game is in the background: there is no network then, and the system ends the connection.)
    sys::rest();
    if foreground {
        game.hang_up();
    }
    sound.end();
    // ProcUI releases the foreground before EXITING; if it didn't, give MEM1 back here.
    if foreground {
        gfx.release();
    }
    say!("shutting down the graphics");
    sys::flush();
    unsafe {
        cafe_sys::gx2::state::shutdown();
        say!("shutting down ProcUI");
        sys::flush();
        proc_ui::shutdown();
        say!("gone");
        sys::flush();
        // Not by returning: that would give back piece by piece what the graphics were made of, after their end,
        // and wake the threads that wait for more to do.
        cafe_sys::coreinit::exit::exit(0)
    }
}

/// What changes slowly in how things are seen: how used the eye is to water (ticks), how thick rain
/// makes the air, how far a boss and the Darkness effect have darkened things.
#[derive(Default)]
struct Seeing {
    water: f32,
    rain: f32,
    boss: f32,
    dark: f32,
}

/// The look of the biomes round a place, mixed, so that colours change softly.
fn blended(world: &world::World, eye: [f32; 3], looks: &[pack::Biome], server: &[Option<usize>]) -> Option<pack::Biome> {
    let c = eye.map(|v| v.floor() as i32);
    let mut found: Option<pack::Biome> = None;
    let (mut sky, mut fog, mut water, mut n) = ([0u32; 3], [0u32; 3], [0u32; 3], 0u32);
    for (dx, dz) in [(0, 0), (-12, 0), (12, 0), (0, -12), (0, 12), (-8, -8), (8, 8), (-8, 8), (8, -8)] {
        let Some(b) = world.biome(c[0] + dx, c[1], c[2] + dz).and_then(|b| *server.get(b as usize)?).and_then(|i| looks.get(i)) else { continue };
        for i in 0..3 {
            sky[i] += u32::from(b.sky[i]);
            fog[i] += u32::from(b.fog[i]);
            water[i] += u32::from(b.water_fog[i]);
        }
        n += 1;
        found.get_or_insert_with(|| b.clone());
    }
    let mut b = found?;
    let mean = |v: [u32; 3]| v.map(|c| (c / n) as u8);
    (b.sky, b.fog, b.water_fog) = (mean(sky), mean(fog), mean(water));
    Some(b)
}
