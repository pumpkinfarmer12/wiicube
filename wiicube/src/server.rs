//! Single player: a server of the console's own, on threads of its own, which the game talks to as
//! it does to any other (the same packets, through memory instead of a socket), as Java's
//! integrated server is. Horizon's world library does the work: its generator makes the land, and
//! its port of vanilla's block rules decides what placing and breaking do.
//!
//! What it needs is in `world/` beside the packs (see `wiicube-prepare/src/world.rs`); each world
//! is a folder in `saves/`, with vanilla's region files.
//!
//! So far: a world to play in creative or survival, saved as it goes. Survival has breaking with
//! the right tool, what blocks drop, items on the ground to pick up and throw, health, hunger,
//! eating, falling, dying and living again, crafting in the inventory and at a crafting table,
//! chests (single and large) and furnaces. Not yet: mobs, other block entities, drowning, burning,
//! random ticks, experience, the other dimensions, commands and chat.

mod chunks;
mod dropped;
mod furnace;
mod loot;
mod recipes;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use horizon_core::geometry::{BlockHit, Direction, Vec3};
use horizon_core::nbt::{self, Compound, JavaString, Limits, NamedTag, Tag};
use horizon_core::position::{BlockPos, ChunkPos};
use horizon_core::random::{LegacyRandom, RandomSource};
use horizon_world::food::{Difficulty, FoodData, FoodWorld};
use horizon_protocol::buf::Reader;
use horizon_protocol::item::Stack;
use horizon_protocol::packets::{Empty, configuration, play};
use horizon_world::compression::Compression;
use horizon_world::level::{self, Behaviours, LevelAccess, PlaceContext, PlayerContext, Ticks};
use horizon_world::registry::{BlockRegistry, BlockStateId};
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator};

use crate::queue::{Receiver, RecvTimeoutError, Sender};
use crate::sys;
use chunks::{Ask, Column, Got};
use dropped::Dropped;

/// What the game knows that the server needs too.
pub struct Given {
    /// Each state's (emission, dampening), for light.
    pub light: Arc<Vec<(u8, u8)>>,
    pub items: Arc<Vec<crate::pack::Item>>,
    pub blocks: Vec<Solid>,
    /// The item entity's type.
    pub item_entity: i32,
}

/// What a block state is like to break and to stand on.
#[derive(Clone, Copy, Default)]
pub struct Solid {
    /// -1: it can't be broken.
    pub hardness: f32,
    pub requires_tool: bool,
    /// Which tool rules' block lists it is in, a bit each.
    pub lists: u32,
    /// The top of its collision (0: none).
    pub top: f32,
    pub climbable: bool,
}

/// Where the world data is, and the worlds.
fn data_folder() -> PathBuf {
    PathBuf::from(format!("{}/world", sys::FOLDER))
}

pub fn saves_folder() -> PathBuf {
    PathBuf::from(format!("{}/saves", sys::FOLDER))
}

/// Starts the server for the world in `saves/<folder>`, for the player `me`: what the game sends
/// goes in the first, what the server says comes out of the second. An empty message from the
/// game means it has gone: the world is saved, and the server stops.
pub fn start(folder: String, me: (String, u128), view: i8, given: Arc<Given>, creative: bool) -> (Sender<Vec<u8>>, Receiver<Vec<u8>>) {
    let (to_server, inbox) = crate::queue::channel();
    let (outbox, from_server) = crate::queue::channel();
    sys::thread("server")
        .stack_size(1 << 20)
        .spawn(move || {
            sys::place(sys::Core::Workers, 17);
            let _work = sys::work();
            let out = Out(outbox);
            let started = Instant::now();
            let kept = KEPT.lock().ok().and_then(|mut k| k.take());
            let data = match kept.map_or_else(|| Data::load(given.clone()), Ok) {
                Ok(mut data) => {
                    data.given = given;
                    data
                }
                Err(e) => {
                    crate::say!("single player: {e}");
                    out.config(configuration::Clientbound::Disconnect(configuration::Disconnect { reason: Tag::String(JavaString::from(format!("This world can't be opened: {e}").as_str())) }));
                    return;
                }
            };
            crate::say!("single player: world data read in {:.1} s", started.elapsed().as_secs_f32());
            let mut server = match Server::open(data, &folder, me, view, creative) {
                Ok(server) => server,
                Err(e) => {
                    crate::say!("single player: {e}");
                    out.config(configuration::Clientbound::Disconnect(configuration::Disconnect { reason: Tag::String(JavaString::from(format!("This world can't be opened: {e}").as_str())) }));
                    return;
                }
            };
            drop(_work);
            let result = server.run(&inbox, &out);
            let _work = sys::work();
            // What is in a crafting grid goes back to the inventory, as on leaving a Java world.
            server.close_menu(&out);
            server.closed(0, &out);
            server.save_all(true);
            crate::say!("single player: stopped ({})", result.err().unwrap_or_else(|| "left".into()));
            if let Ok(mut k) = KEPT.lock() {
                *k = Some(server.data);
            }
        })
        .expect("server thread");
    (to_server, from_server)
}

/// The world data, once read: kept for the next world opened, which then opens at once (reading it
/// takes a minute or two).
static KEPT: std::sync::Mutex<Option<Data>> = std::sync::Mutex::new(None);

/// What the server says.
struct Out(Sender<Vec<u8>>);

impl Out {
    fn config(&self, p: configuration::Clientbound) {
        let _ = self.0.send(p.encode());
    }
    fn play(&self, p: play::Clientbound) {
        let _ = self.0.send(p.encode());
    }
    fn raw(&self, body: Vec<u8>) {
        let _ = self.0.send(body);
    }
}

/// What every world shares, read once from `world/`.
struct Data {
    registry: &'static BlockRegistry,
    /// Whether each state is air, and whether it holds a fluid.
    flags: Vec<(bool, bool)>,
    behaviours: Arc<Behaviours>,
    generator: Arc<GeneratorData>,
    /// RegistryData and UpdateTags, ready to send.
    config: Vec<Vec<u8>>,
    items: Vec<String>,
    item_ids: HashMap<String, i32>,
    biomes: Vec<String>,
    overworld: i32,
    air: Vec<bool>,
    damage_types: Vec<String>,
    enchantments: Vec<String>,
    /// Nutrition, saturation, whether it is eaten when full, ticks, what is left after.
    foods: HashMap<i32, (i32, f32, bool, i32, Option<i32>)>,
    loot: loot::Tables,
    recipes: recipes::Recipes,
    fuels: furnace::Fuels,
    given: Arc<Given>,
}

impl Data {
    fn load(given: Arc<Given>) -> Result<Data, String> {
        let dir = data_folder();
        if !dir.join("behaviours.bin").exists() {
            return Err("there is no world data on the SD card (wiiu/wiicube/world): make the packs again".into());
        }
        let (registry, flags) = horizon_world::level::data::load_registry_with_flags(&dir).map_err(|e| format!("blocks: {e}"))?;
        let registry: &'static BlockRegistry = Box::leak(Box::new(registry));
        let snapshot = std::fs::read(dir.join("behaviours.bin")).map_err(|e| e.to_string())?;
        let behaviours = Arc::new(Behaviours::from_snapshot(registry, &snapshot).map_err(|e| format!("block behaviours: {e}"))?);
        let generator = GeneratorData::load_given(&dir.join("worldgen"), registry, &Default::default(), Some(Some(behaviours.clone()))).map_err(|e| format!("world generation: {e}"))?;
        let bytes = std::fs::read(dir.join("config.bin")).map_err(|e| e.to_string())?;
        let mut config = Vec::new();
        let mut at = 0;
        while at + 4 <= bytes.len() {
            let n = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            config.push(bytes.get(at + 4..at + 4 + n).ok_or("config.bin is cut short")?.to_vec());
            at += 4 + n;
        }
        let names = |registry: &str| -> Vec<String> {
            config
                .iter()
                .find_map(|body| {
                    let mut r = Reader::new(body);
                    let id = r.varint().ok()?;
                    match configuration::Clientbound::decode(id, r.rest()).ok()? {
                        configuration::Clientbound::RegistryData(p) if p.registry == registry => Some(p.entries.into_iter().map(|e| e.id).collect()),
                        _ => None,
                    }
                })
                .unwrap_or_default()
        };
        let biomes = names("minecraft:worldgen/biome");
        let overworld = names("minecraft:dimension_type").iter().position(|n| n == "minecraft:overworld").unwrap_or(0) as i32;
        let items: Vec<String> = std::fs::read_to_string(dir.join("items.txt")).map_err(|e| e.to_string())?.lines().map(String::from).collect();
        let item_ids: HashMap<String, i32> = items.iter().enumerate().map(|(i, n)| (n.clone(), i as i32)).collect();
        let air = flags.iter().map(|f| f.0).collect();
        let damage_types = names("minecraft:damage_type");
        let enchantments = names("minecraft:enchantment");
        let mut foods = HashMap::new();
        for line in std::fs::read_to_string(dir.join("foods.txt")).unwrap_or_default().lines() {
            let w: Vec<&str> = line.split(' ').collect();
            if let [name, nutrition, saturation, always, ticks, left] = w[..]
                && let Some(&id) = item_ids.get(name)
            {
                let left = item_ids.get(left).copied();
                foods.insert(id, (nutrition.parse().unwrap_or(0), saturation.parse().unwrap_or(0.0), always == "1", ticks.parse().unwrap_or(32), left));
            }
        }
        let loot = loot::Tables::load(&dir.join("loot.txt"));
        if loot.is_empty() {
            crate::say!("single player: no loot.txt in the world data: blocks drop nothing (make the packs again)");
        }
        let recipes = recipes::Recipes::load(&dir.join("recipes.txt"), &item_ids);
        if recipes.len() == 0 {
            crate::say!("single player: no recipes.txt in the world data: nothing can be crafted (make the packs again)");
        }
        let fuels = furnace::Fuels::load(&dir.join("fuel.txt"), &item_ids);
        if fuels.len() == 0 {
            crate::say!("single player: no fuel.txt in the world data: nothing burns in furnaces (make the packs again)");
        }
        Ok(Data { registry, flags, behaviours, generator, config, items, item_ids, biomes, overworld, air, damage_types, enchantments, foods, loot, recipes, fuels, given })
    }
}

/// The player, as the server keeps them.
struct Player {
    uuid: u128,
    pos: [f64; 3],
    yaw: f32,
    pitch: f32,
    flying: bool,
    sneaking: bool,
    /// The hotbar slot in hand.
    held: usize,
    /// InventoryMenu's slots: 0 the result, 1-4 crafting, 5-8 armour, 9-35 the inventory, 36-44
    /// the hotbar, 45 the offhand.
    slots: Vec<Option<Stack>>,
    /// What the pointer holds in the inventory.
    carried: Option<Stack>,
    /// The inventory's state number, as AbstractContainerMenu counts.
    state: i32,
    health: f32,
    food: FoodData,
    /// How far fallen since last on the ground.
    fall: f64,
    on_ground: bool,
    sprinting: bool,
    dead: bool,
    /// The block being broken, the tick that started, and its state then.
    breaking: Option<(BlockPos, i64, BlockStateId)>,
    /// A block let go of too soon: it breaks when the time is up (ServerPlayerGameMode's delayed
    /// destroy).
    finishing: Option<(BlockPos, i64, BlockStateId)>,
    /// What is being eaten: the slot, and the ticks left.
    eating: Option<(usize, i32)>,
    /// What the game was last told of health and food.
    told: (f32, i32, f32),
    /// The menu open over a block, if one is.
    menu: Option<Open>,
    /// The last menu's number (AbstractContainerMenu's containerCounter).
    menus: i32,
}

const SLOTS: usize = 46;
const ME: i32 = 1;
/// A menu open over a block: a crafting table's or a chest's.
struct Open {
    id: i32,
    kind: crate::screen::Kind,
    /// Its own slots: a crafting table's result and grid, or what is in the chest.
    items: Vec<Option<Stack>>,
    /// The blocks it is of (a large chest's two, the first one's slots first) and their name.
    at: Vec<BlockPos>,
    block: String,
    /// A furnace's ContainerData, as the game was last told it.
    told: [i32; 4],
}

/// The block entities that hold items, with how many.
fn holds(block: &str) -> Option<usize> {
    match block {
        "minecraft:chest" | "minecraft:trapped_chest" | "minecraft:barrel" => Some(27),
        _ if furnace::kind(block).is_some() => Some(3),
        _ => None,
    }
}

struct Server {
    data: Data,
    folder: PathBuf,
    name: String,
    creative: bool,
    dropped: Vec<Dropped>,
    next_entity: i32,
    seed: i64,
    time: i64,
    spawn: Option<[i32; 3]>,
    player: Player,
    view: i32,
    chunks: HashMap<(i32, i32), Column>,
    /// What the client has.
    sent: HashSet<(i32, i32)>,
    /// The chunk the player is in, as last told to the chunk thread.
    center: Option<(i32, i32)>,
    ticks: Ticks,
    random: LegacyRandom,
    ask: Sender<Ask>,
    got: Receiver<Got>,
    /// A batch of chunks is on its way, and not yet acknowledged.
    batch_out: bool,
    /// The teleport the client has yet to accept.
    teleport: Option<i32>,
    teleports: i32,
    joined: bool,
}

impl Server {
    fn open(data: Data, folder: &str, me: (String, u128), view: i8, creative: bool) -> Result<Server, String> {
        let folder = saves_folder().join(folder);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let saved = read_level(&folder.join("level.dat"));
        let seed = saved.as_ref().and_then(|d| long(d, "seed")).unwrap_or_else(new_seed);
        let mut player = Player {
            uuid: me.1,
            pos: [0.0, 100.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            flying: false,
            sneaking: false,
            held: 0,
            slots: vec![None; SLOTS],
            carried: None,
            state: 0,
            health: 20.0,
            food: FoodData::default(),
            fall: 0.0,
            on_ground: true,
            sprinting: false,
            dead: false,
            breaking: None,
            finishing: None,
            eating: None,
            menu: None,
            menus: 0,
            told: (-1.0, -1, -1.0),
        };
        let mut spawn = None;
        let mut time = 0;
        if let Some(d) = &saved {
            time = long(d, "Time").unwrap_or(0);
            if let Some(Tag::IntArray(p)) = d.get("spawn").and_then(|s| s.get("pos"))
                && p.len() == 3
            {
                spawn = Some([p[0], p[1], p[2]]);
            }
            if let Some(p) = d.get("Player") {
                read_player(p, &mut player, &data.items);
            }
        }
        let generator = OverworldGenerator::new(data.generator.clone(), seed).map_err(|e| e.to_string())?;
        let searched = Instant::now();
        let spawn_column = generator.spawn_position().unwrap_or([0, 0]);
        crate::say!("single player: spawn search {:.1} s", searched.elapsed().as_secs_f32());
        let biome_ids = Arc::new(data.biomes.iter().enumerate().map(|(i, n)| (n.clone(), i as u8)).collect());
        let (ask, got) = chunks::start(folder.clone(), generator, biome_ids);
        if spawn.is_none() {
            player.pos = [f64::from(spawn_column[0]) + 0.5, f64::MIN, f64::from(spawn_column[1]) + 0.5];
        }
        crate::say!("single player: world {} (seed {seed})", folder.display());
        // Left dead: alive again where the world begins.
        if player.health <= 0.0 {
            (player.health, player.food) = (20.0, FoodData::default());
            if let Some([x, y, z]) = spawn {
                player.pos = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
            }
        }
        if !creative {
            player.flying = false;
        }
        Ok(Server {
            folder,
            name: me.0,
            creative,
            dropped: Vec::new(),
            next_entity: ME + 1,
            seed,
            time,
            spawn: spawn.or(Some([spawn_column[0], i32::MIN, spawn_column[1]])),
            player,
            view: i32::from(view).clamp(2, 12),
            chunks: HashMap::new(),
            sent: HashSet::new(),
            center: None,
            ticks: Ticks::new(seed as i32),
            random: LegacyRandom::new(seed),
            ask,
            got,
            batch_out: false,
            teleport: None,
            teleports: 0,
            joined: false,
            data,
        })
    }

    /// Configures the client, then plays until it goes.
    fn run(&mut self, inbox: &Receiver<Vec<u8>>, out: &Out) -> Result<(), String> {
        self.configure(inbox, out)?;
        self.login(out);
        let tick = Duration::from_millis(50);
        let mut next = Instant::now() + tick;
        let mut last_keep_alive = Instant::now();
        let mut last_save = Instant::now();
        // For the log: how the ticks keep up.
        let (mut told, mut ticks, mut slowest, mut heard) = (Instant::now(), 0u32, Duration::ZERO, 0u32);
        loop {
            if told.elapsed() >= Duration::from_secs(30) {
                crate::say!(
                    "single player: {ticks} ticks in {:.0} s (slowest {} ms), {heard} packets heard; {} chunks held, player at {:.0} {:.0} {:.0}",
                    told.elapsed().as_secs_f32(),
                    slowest.as_millis(),
                    self.chunks.len(),
                    self.player.pos[0],
                    self.player.pos[1].max(-9999.0),
                    self.player.pos[2]
                );
                (told, ticks, slowest, heard) = (Instant::now(), 0, Duration::ZERO, 0);
            }
            match inbox.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(body) if body.is_empty() => return Ok(()),
                Ok(body) => {
                    let _work = sys::work();
                    self.heard(&body, out);
                    heard += 1;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let _work = sys::work();
            next += tick;
            if next < Instant::now() {
                next = Instant::now() + tick;
            }
            let started = Instant::now();
            self.tick(out);
            (ticks, slowest) = (ticks + 1, slowest.max(started.elapsed()));
            if last_keep_alive.elapsed() > Duration::from_secs(10) {
                last_keep_alive = Instant::now();
                out.play(play::Clientbound::KeepAlive(configuration::KeepAlive { id: self.time }));
            }
            // MinecraftServer's autosave: every 6000 ticks.
            if last_save.elapsed() > Duration::from_secs(300) {
                last_save = Instant::now();
                self.save_all(false);
            }
        }
    }

    fn configure(&mut self, inbox: &Receiver<Vec<u8>>, out: &Out) -> Result<(), String> {
        let (ns, id, version) = ("minecraft", "core", horizon_protocol::GAME_VERSION);
        out.config(configuration::Clientbound::SelectKnownPacks(configuration::SelectKnownPacks {
            packs: vec![configuration::KnownPack { namespace: ns.into(), id: id.into(), version: version.into() }],
        }));
        let mut sent_registries = false;
        loop {
            let body = inbox.recv().map_err(|_| "left".to_string())?;
            if body.is_empty() {
                return Err("left".into());
            }
            let mut r = Reader::new(&body);
            let packet_id = r.varint().map_err(|e| e.to_string())?;
            match configuration::Serverbound::decode(packet_id, r.rest()) {
                Ok(configuration::Serverbound::SelectKnownPacks(p)) if !sent_registries => {
                    if !p.packs.iter().any(|k| k.namespace == ns && k.id == id && k.version == version) {
                        return Err("the game doesn't know this version's data".into());
                    }
                    for body in &self.data.config {
                        out.raw(body.clone());
                    }
                    out.config(configuration::Clientbound::FinishConfiguration(Empty));
                    sent_registries = true;
                }
                Ok(configuration::Serverbound::ClientInformation(p)) => self.view = i32::from(p.view_distance).clamp(2, 12),
                Ok(configuration::Serverbound::FinishConfiguration(_)) => return Ok(()),
                _ => {}
            }
        }
    }

    /// PlayerList.placeNewPlayer, as far as it goes here.
    fn login(&mut self, out: &Out) {
        out.play(play::Clientbound::Login(play::Login {
            player_id: ME,
            hardcore: false,
            levels: vec!["minecraft:overworld".into(), "minecraft:the_nether".into(), "minecraft:the_end".into()],
            max_players: 8,
            chunk_radius: self.view,
            simulation_distance: self.view,
            reduced_debug_info: false,
            show_death_screen: true,
            limited_crafting: false,
            spawn: self.spawn_info(),
            online_mode: false,
            enforces_secure_chat: false,
        }));
        self.tell_player(out);
        self.joined = true;
    }

    fn spawn_info(&self) -> play::SpawnInfo {
        play::SpawnInfo {
            dimension_type: self.data.overworld,
            dimension: "minecraft:overworld".into(),
            seed: hashed_seed(self.seed),
            game_type: if self.creative { 1 } else { 0 },
            previous_game_type: None,
            debug: false,
            flat: false,
            last_death: None,
            portal_cooldown: 0,
            sea_level: 63,
        }
    }

    /// What the game is told of the player on joining and on living again.
    fn tell_player(&mut self, out: &Out) {
        // Abilities.pack: invulnerable, flying, may fly, instabuild.
        let flags = if self.creative { 1 | if self.player.flying { 2 } else { 0 } | 4 | 8 } else { 0 };
        out.play(play::Clientbound::PlayerAbilities(play::PlayerAbilities { flags, flying_speed: 0.05, walking_speed: 0.1 }));
        out.play(play::Clientbound::SetHeldSlot(play::SetHeldSlot { slot: self.player.held as i32 }));
        self.tell_inventory(out);
        self.player.told = (-1.0, -1, -1.0);
        self.tell_health(out);
        out.play(play::Clientbound::SetTime(play::SetTime { game_time: self.time, clocks: Vec::new() }));
        // LEVEL_CHUNKS_LOAD_START: "Loading terrain" until the chunk the player is in comes.
        out.play(play::Clientbound::GameEvent(play::GameEvent { event: 13, param: 0.0 }));
        for d in &self.dropped {
            for p in d.spawn(self.data.given.item_entity) {
                out.play(p);
            }
        }
    }

    fn tell_inventory(&mut self, out: &Out) {
        self.player.state = (self.player.state + 1) & 32767;
        out.play(play::Clientbound::ContainerSetContent(play::ContainerSetContent { container: 0, state: self.player.state, items: self.player.slots.clone(), carried: self.player.carried.clone() }));
    }

    fn tell_slots(&mut self, changed: &[usize], out: &Out) {
        for &i in changed {
            out.play(play::Clientbound::ContainerSetSlot(play::ContainerSetSlot { container: 0, state: self.player.state, slot: i as i16, item: self.player.slots[i].clone() }));
        }
    }

    fn tell_health(&mut self, out: &Out) {
        let now = (self.player.health, self.player.food.food, self.player.food.saturation);
        if !self.creative && now != self.player.told {
            self.player.told = now;
            out.play(play::Clientbound::SetHealth(play::SetHealth { health: now.0, food: now.1, saturation: now.2 }));
        }
    }

    fn tick(&mut self, out: &Out) {
        self.time += 1;
        // Chunks the chunk thread has made.
        while let Ok(got) = self.got.try_recv() {
            match got {
                Got::Chunk(x, z, column) => {
                    let _ = self.ticks.add_empty_chunk(ChunkPos::new(x, z));
                    if column.dirty {
                        // New: saved straight away, so a proto chunk isn't needed for it again.
                        if let Ok(root) = chunks::save(x, z, &column, &self.data.biomes) {
                            let _ = self.ask.send(Ask::Save(x, z, Some(Box::new(root)), false));
                        }
                    }
                    let mut column = column;
                    column.dirty = false;
                    self.chunks.insert((x, z), *column);
                }
                Got::Failed(e) => crate::say!("single player: {e}"),
            }
        }
        self.place_player(out);
        self.follow(out);
        if self.teleport.is_none() {
            let mut changed = Vec::new();
            {
                let mut level = Level { chunks: &mut self.chunks, random: &mut self.random, time: self.time, changed: &mut changed };
                self.data.behaviours.tick_scheduled(&mut level, &mut self.ticks);
            }
            self.fallen_off(&changed, None, out);
            self.tell_changes(&changed, out);
        }
        self.send_chunks(out);
        if self.joined && self.teleport.is_none() {
            self.tick_player(out);
            self.tick_dropped(out);
            self.tick_furnaces(out);
            self.tick_menu(out);
        }
        if self.time % 20 == 0 {
            out.play(play::Clientbound::SetTime(play::SetTime { game_time: self.time, clocks: Vec::new() }));
        }
    }

    /// ServerPlayer.tick, for survival: hunger, eating, a block let go of too soon, the void.
    fn tick_player(&mut self, out: &Out) {
        // (A new world's player isn't anywhere until the ground under the spawn point is.)
        if self.creative || self.player.dead || self.player.pos[1] == f64::MIN || self.teleports == 0 {
            return;
        }
        let mut food = self.player.food;
        let mut hooks = Hunger { health: self.player.health, starved: false };
        let _ = food.tick(&mut hooks);
        self.player.food = food;
        self.player.health = hooks.health;
        if hooks.starved {
            self.hurt(1.0, "minecraft:starve", out);
        }
        if let Some((slot, ticks)) = self.player.eating {
            if ticks > 1 {
                self.player.eating = Some((slot, ticks - 1));
            } else {
                self.player.eating = None;
                self.eaten(slot, out);
            }
        }
        if let Some((pos, start, state)) = self.player.finishing {
            if self.block_at(pos) != state {
                self.player.finishing = None;
            } else if self.progress(state) * (self.time - start + 1) as f32 >= 1.0 {
                self.player.finishing = None;
                self.break_block(pos, out);
            }
        }
        // Entity.onBelowWorld.
        if self.player.pos[1] < f64::from(chunks::MIN_Y - 64) && self.time % 10 == 0 {
            self.hurt(4.0, "minecraft:out_of_world", out);
        }
        self.tell_health(out);
    }

    /// Items about: they move, go when their time is up, and are picked up.
    fn tick_dropped(&mut self, out: &Out) {
        if self.dropped.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        let mut dropped = std::mem::take(&mut self.dropped);
        {
            let ground = Ground { chunks: &self.chunks, data: &self.data };
            for d in &mut dropped {
                if !d.tick(&ground) {
                    gone.push(d.id);
                } else if let Some(p) = d.moved() {
                    out.play(p);
                }
            }
        }
        dropped.retain(|d| !gone.contains(&d.id));
        // Player.touch: what is near enough comes to the player (ItemEntity.playerTouch).
        if !self.player.dead {
            let [x, y, z] = self.player.pos;
            let mut changed = Vec::new();
            for d in &mut dropped {
                let near = (d.pos[0] - x).abs() <= 1.425 && (d.pos[2] - z).abs() <= 1.425 && d.pos[1] >= y - 0.75 && d.pos[1] <= y + 2.3;
                if !near || d.wait > 0 {
                    continue;
                }
                let (took, slots) = dropped::add(&mut self.player.slots, self.player.held, &d.stack, &self.data.given.items);
                if took == 0 {
                    continue;
                }
                out.play(play::Clientbound::TakeItemEntity(play::TakeItemEntity { item: d.id, player: ME, amount: took }));
                d.stack.count -= took;
                if d.stack.count <= 0 {
                    gone.push(d.id);
                } else {
                    out.play(d.data());
                }
                changed.extend(slots);
            }
            changed.sort_unstable();
            changed.dedup();
            self.tell_slots(&changed, out);
        }
        dropped.retain(|d| d.stack.count > 0);
        if !gone.is_empty() {
            out.play(play::Clientbound::RemoveEntities(play::RemoveEntities { ids: gone }));
        }
        self.dropped = dropped;
    }

    /// Something in the world as an item: Block.popResource (`thrown` none) or Player.drop.
    fn drop_item(&mut self, at: [f64; 3], stack: Stack, thrown: Option<bool>, out: &Out) {
        if stack.count <= 0 {
            return;
        }
        let r = &mut self.random;
        let (pos, vel, wait) = match thrown {
            None => {
                let mut jitter = || f64::from(r.next_float()) * 0.5 - 0.25;
                let pos = [at[0] + jitter(), at[1] + jitter() - 0.125, at[2] + jitter()];
                let vel = [r.next_double() * 0.2 - 0.1, 0.2, r.next_double() * 0.2 - 0.1];
                (pos, vel, 10)
            }
            // Dying: every way.
            Some(false) => {
                let (f, turn) = (f64::from(r.next_float()) * 0.5, f64::from(r.next_float()) * std::f64::consts::TAU);
                ([at[0], at[1] + 1.32, at[2]], [-turn.sin() * f, 0.2, turn.cos() * f], dropped::THROWN_WAIT)
            }
            // Thrown: where the player looks.
            Some(true) => {
                let (yaw, pitch) = (f64::from(self.player.yaw).to_radians(), f64::from(self.player.pitch).to_radians());
                let (spread, turn) = (f64::from(r.next_float()) * 0.02, f64::from(r.next_float()) * std::f64::consts::TAU);
                let up = f64::from(r.next_float() - r.next_float()) * 0.1;
                let vel = [-yaw.sin() * pitch.cos() * 0.3 + turn.cos() * spread, -pitch.sin() * 0.3 + 0.1 + up, yaw.cos() * pitch.cos() * 0.3 + turn.sin() * spread];
                ([at[0], at[1] + 1.32, at[2]], vel, dropped::THROWN_WAIT)
            }
        };
        let uuid = (u128::from(self.random.next_long() as u64) << 64 | u128::from(self.random.next_long() as u64)) & !(0xF000 << 64) | (0x4000 << 64);
        let d = Dropped { id: self.next_entity, uuid, pos, vel, stack, age: 0, wait, on_ground: false, told: pos };
        self.next_entity += 1;
        for p in d.spawn(self.data.given.item_entity) {
            out.play(p);
        }
        self.dropped.push(d);
    }

    fn block_at(&self, pos: BlockPos) -> BlockStateId {
        self.chunks.get(&(pos.x >> 4, pos.z >> 4)).map_or(BlockStateId(0), |c| c.get(pos.x & 15, pos.y, pos.z & 15))
    }

    fn solid(&self, state: BlockStateId) -> Solid {
        self.data.given.blocks.get(state.0 as usize).copied().unwrap_or_default()
    }

    /// The held stack's enchantments, by name.
    fn enchantments(&self, slot: usize) -> Vec<(String, i32)> {
        let Some(stack) = self.player.slots.get(slot).and_then(Option::as_ref) else { return Vec::new() };
        match stack.component(horizon_protocol::item::component::ENCHANTMENTS) {
            Some(horizon_protocol::item::Component::Enchantments(list)) => list.iter().filter_map(|&(id, level)| Some((self.data.enchantments.get(id as usize)?.clone(), level))).collect(),
            _ => Vec::new(),
        }
    }

    /// The held tool's speed on a block and whether the block drops anything for it
    /// (Player.getDestroySpeed, hasCorrectToolForDrops).
    fn tool_for(&self, state: BlockStateId) -> (f32, bool) {
        let solid = self.solid(state);
        let held = self.player.slots[36 + self.player.held].as_ref();
        let (mut speed, right) = held.and_then(|s| self.data.given.items.get(s.item as usize)).map_or((1.0, false), |i| i.mining(solid.lists));
        if speed > 1.0
            && let Some(&(_, k)) = self.enchantments(36 + self.player.held).iter().find(|e| e.0 == "minecraft:efficiency")
        {
            speed += (k * k + 1) as f32;
        }
        (speed, !solid.requires_tool || right)
    }

    /// BlockBehaviour.getDestroyProgress: how much of the block a tick breaks.
    fn progress(&self, state: BlockStateId) -> f32 {
        let solid = self.solid(state);
        if solid.hardness < 0.0 {
            return 0.0;
        }
        if solid.hardness == 0.0 {
            return 1.0;
        }
        let (speed, right) = self.tool_for(state);
        speed / solid.hardness / if right { 30.0 } else { 100.0 }
    }

    /// ServerPlayerGameMode.destroyBlock in survival: it breaks, drops what its loot table says if
    /// the tool is right, and the tool wears.
    fn break_block(&mut self, pos: BlockPos, out: &Out) {
        let state = self.block_at(pos);
        let (_, right) = self.tool_for(state);
        let mut changed = Vec::new();
        {
            let mut level = Level { chunks: &mut self.chunks, random: &mut self.random, time: self.time, changed: &mut changed };
            self.data.behaviours.player_destroy_block(&mut level, &mut self.ticks, pos, false, right, None);
        }
        if self.block_at(pos) == state {
            self.tell_changes(&changed, out);
            return;
        }
        self.player.food.add_exhaustion(0.005);
        if right && let Some(block) = self.data.registry.state(state).cloned() {
            let slot = 36 + self.player.held;
            let tool = self.player.slots[slot].as_ref().and_then(|s| self.data.items.get(s.item as usize)).cloned();
            let enchantments = self.enchantments(slot);
            let drops = self.loot(&block, pos, tool.as_deref(), &enchantments, true);
            for stack in drops {
                self.drop_item(centre(pos), stack, None, out);
            }
        }
        self.fallen_off(&changed, Some(pos), out);
        self.tell_changes(&changed, out);
        // Item.mineBlock: tools wear on all but blocks that break at once.
        if self.solid(state).hardness != 0.0 {
            self.wear(36 + self.player.held, out);
        }
    }

    /// A block's drops as stacks.
    fn loot(&mut self, block: &horizon_world::chunk::BlockState, pos: BlockPos, tool: Option<&str>, enchantments: &[(String, i32)], player: bool) -> Vec<Stack> {
        // Tables look a block up or down (tall plants' halves).
        let around: Vec<Option<horizon_world::chunk::BlockState>> = (-2..=2).map(|dy| self.data.registry.state(self.block_at(BlockPos::new(pos.x, pos.y + dy, pos.z))).cloned()).collect();
        let near = |dy: i32| around.get((dy + 2) as usize).cloned().flatten();
        let breaking = loot::Breaking { block, tool, enchantments, player, near: &near };
        let mut random = LegacyRandom::new(self.random.next_long());
        let drops = self.data.loot.drops(&breaking, &mut random);
        drops.into_iter().filter_map(|(name, count)| Some(Stack::new(*self.data.item_ids.get(&name)?, count))).collect()
    }

    /// Blocks that went because others did (a torch on a broken block, the other half of a door,
    /// sugar cane on nothing): Block.updateOrDestroy drops what they drop, as if by nobody.
    fn fallen_off(&mut self, changed: &[(BlockPos, Option<BlockStateId>)], broken: Option<BlockPos>, out: &Out) {
        let mut seen = HashSet::new();
        let mut drops = Vec::new();
        for &(pos, old) in changed {
            let Some(old) = old else { continue };
            if Some(pos) == broken || !seen.insert((pos.x, pos.y, pos.z)) || self.data.air.get(old.0 as usize).copied().unwrap_or(true) {
                continue;
            }
            let Some(block) = self.data.registry.state(old).cloned() else { continue };
            if matches!(block.name.as_str(), "minecraft:water" | "minecraft:lava" | "minecraft:bubble_column") {
                continue;
            }
            let now = self.block_at(pos);
            let gone = self.data.air.get(now.0 as usize).copied().unwrap_or(false)
                || self.data.registry.state(now).is_some_and(|s| s.name == "minecraft:water" || s.name == "minecraft:lava");
            if gone {
                drops.extend(self.loot(&block, pos, None, &[], false).into_iter().map(|s| (pos, s)));
            }
        }
        for (pos, stack) in drops {
            self.drop_item(centre(pos), stack, None, out);
        }
    }

    /// ItemStack.hurtAndBreak by one: unbreaking may spare it; worn out, it is gone.
    fn wear(&mut self, slot: usize, out: &Out) {
        let Some(stack) = self.player.slots[slot].as_ref() else { return };
        let lasts = match stack.component(horizon_protocol::item::component::MAX_DAMAGE) {
            Some(horizon_protocol::item::Component::Int(n)) => *n,
            _ => self.data.given.items.get(stack.item as usize).map_or(0, |i| i32::from(i.lasts)),
        };
        if lasts <= 0 || stack.component(horizon_protocol::item::component::UNBREAKABLE).is_some() {
            return;
        }
        let unbreaking = self.enchantments(slot).iter().find(|e| e.0 == "minecraft:unbreaking").map_or(0, |e| e.1);
        if unbreaking > 0 && self.random.next_int_bound(unbreaking + 1).unwrap_or(0) > 0 {
            return;
        }
        let Some(stack) = self.player.slots[slot].as_mut() else { return };
        let worn = stack.damage() + 1;
        if worn >= lasts {
            self.player.slots[slot] = None;
            // EntityEvent 47: the main hand's item broke.
            out.play(play::Clientbound::EntityEvent(play::EntityEvent { id: ME, event: 47 }));
        } else {
            stack.added.retain(|(k, _)| *k != horizon_protocol::item::component::DAMAGE);
            stack.added.push((horizon_protocol::item::component::DAMAGE, horizon_protocol::item::Component::Int(worn)));
            stack.wire = Default::default();
        }
        self.tell_slots(&[slot], out);
    }

    /// Player.hurt, as much as there is to it here.
    fn hurt(&mut self, amount: f32, kind: &str, out: &Out) {
        if self.creative || self.player.dead || amount <= 0.0 {
            return;
        }
        self.player.health = (self.player.health - amount).max(0.0);
        self.player.food.add_exhaustion(0.1);
        let source_type = self.data.damage_types.iter().position(|d| d == kind).unwrap_or(0) as i32;
        out.play(play::Clientbound::DamageEvent(play::DamageEvent { id: ME, source_type, cause: None, direct: None, position: None }));
        self.tell_health(out);
        if self.player.health <= 0.0 {
            self.die(kind, out);
        }
    }

    /// ServerPlayer.die: the death screen, and everything carried left where it happened.
    fn die(&mut self, kind: &str, out: &Out) {
        self.player.dead = true;
        (self.player.breaking, self.player.finishing, self.player.eating) = (None, None, None);
        let what = match kind {
            "minecraft:fall" => "death.attack.fall",
            "minecraft:starve" => "death.attack.starve",
            "minecraft:out_of_world" => "death.attack.outOfWorld",
            _ => "death.attack.generic",
        };
        let mut message = Compound::new();
        message.insert(key("translate"), Tag::String(JavaString::from(what)));
        message.insert(key("with"), Tag::List(vec![Tag::String(JavaString::from(self.name.as_str()))]));
        out.play(play::Clientbound::PlayerCombatKill(play::PlayerCombatKill { id: ME, message: Tag::Compound(message) }));
        let at = self.player.pos;
        let mut all: Vec<Stack> = self.player.slots.iter_mut().filter_map(Option::take).collect();
        all.extend(self.player.carried.take());
        if let Some(id) = self.player.menu.as_ref().map(|m| m.id) {
            if self.player.menu.as_ref().is_some_and(|m| m.kind == crate::screen::Kind::Crafting) {
                all.extend(self.player.menu.as_mut().into_iter().flat_map(|m| m.items.drain(1..)).flatten());
            }
            self.close_menu(out);
            out.play(play::Clientbound::ContainerClose(play::ContainerClose { container: id }));
        }
        for stack in all {
            self.drop_item(at, stack, Some(false), out);
        }
        self.tell_inventory(out);
    }

    /// ServerboundClientCommand PERFORM_RESPAWN: alive again at the world's spawn.
    fn respawn(&mut self, out: &Out) {
        if !self.player.dead {
            return;
        }
        self.player.dead = false;
        (self.player.health, self.player.food, self.player.fall) = (20.0, FoodData::default(), 0.0);
        if let Some([x, y, z]) = self.spawn.filter(|s| s[1] != i32::MIN) {
            self.player.pos = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
        }
        out.play(play::Clientbound::Respawn(play::Respawn { spawn: self.spawn_info(), keep: 0 }));
        // The game starts its world again: everything is sent again.
        self.sent.clear();
        self.center = None;
        self.batch_out = false;
        self.teleport_to(self.player.pos, out);
        self.tell_player(out);
    }

    /// LivingEntity.completeUsingItem, for food.
    fn eaten(&mut self, slot: usize, out: &Out) {
        let Some(stack) = self.player.slots[slot].as_mut() else { return };
        let Some(&(nutrition, saturation, _, _, left)) = self.data.foods.get(&stack.item) else { return };
        self.player.food.eat_properties(nutrition, saturation);
        stack.count -= 1;
        if stack.count <= 0 {
            self.player.slots[slot] = left.map(|i| Stack::new(i, 1));
        } else if let Some(left) = left {
            let rest = Stack::new(left, 1);
            let (took, changed) = dropped::add(&mut self.player.slots, self.player.held, &rest, &self.data.given.items);
            self.tell_slots(&changed, out);
            if took == 0 {
                let at = self.player.pos;
                self.drop_item(at, rest, Some(true), out);
            }
        }
        out.play(play::Clientbound::EntityEvent(play::EntityEvent { id: ME, event: 9 }));
        self.tell_slots(&[slot], out);
        self.tell_health(out);
    }

    /// A new world's player waits for the ground under the spawn point.
    fn place_player(&mut self, out: &Out) {
        if self.player.pos[1] != f64::MIN {
            if self.teleports == 0 {
                self.teleport_to(self.player.pos, out);
            }
            return;
        }
        let (x, z) = (self.player.pos[0].floor() as i32, self.player.pos[2].floor() as i32);
        let Some(column) = self.chunks.get(&(x >> 4, z >> 4)) else { return };
        let y = column.top(x, z, &self.data.air).map_or(64, |y| y + 1);
        self.player.pos[1] = f64::from(y);
        self.spawn = Some([x, y, z]);
        out.play(play::Clientbound::SetDefaultSpawnPosition(play::SetDefaultSpawnPosition {
            pos: play::GlobalPos { dimension: "minecraft:overworld".into(), pos: [x, y, z] },
            yaw: 0.0,
            pitch: 0.0,
        }));
        self.teleport_to(self.player.pos, out);
    }

    fn teleport_to(&mut self, pos: [f64; 3], out: &Out) {
        self.teleports += 1;
        self.teleport = Some(self.teleports);
        out.play(play::Clientbound::PlayerPosition(play::PlayerPosition { teleport: self.teleports, position: pos, delta: [0.0; 3], yaw: self.player.yaw, pitch: self.player.pitch, relatives: 0 }));
    }

    /// ChunkMap.move: what the player should have, and what they shouldn't any more.
    fn follow(&mut self, out: &Out) {
        let here = ((self.player.pos[0].floor() as i32) >> 4, (self.player.pos[2].floor() as i32) >> 4);
        if self.center == Some(here) {
            return;
        }
        self.center = Some(here);
        out.play(play::Clientbound::SetChunkCacheCenter(play::SetChunkCacheCenter { x: here.0, z: here.1 }));
        // One more all round than is sent: a chunk's light needs its neighbours'.
        let reach = self.view + 1;
        let mut want: Vec<(i32, i32)> = Vec::new();
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let p = (here.0 + dx, here.1 + dz);
                if !self.chunks.contains_key(&p) {
                    want.push(p);
                }
            }
        }
        want.sort_by_key(|p| (p.0 - here.0).pow(2) + (p.1 - here.1).pow(2));
        let _ = self.ask.send(Ask::Want(want));
        let far = |p: &(i32, i32), by: i32| (p.0 - here.0).abs().max((p.1 - here.1).abs()) > by;
        let forget: Vec<(i32, i32)> = self.sent.iter().filter(|p| far(p, self.view)).copied().collect();
        for p in forget {
            self.sent.remove(&p);
            out.play(play::Clientbound::ForgetLevelChunk(play::ForgetLevelChunk { pos: [p.0, p.1] }));
        }
        let unload: Vec<(i32, i32)> = self.chunks.keys().filter(|p| far(p, reach + 1)).copied().collect();
        for p in unload {
            if let Some(column) = self.chunks.remove(&p) {
                self.ticks.remove_chunk(ChunkPos::new(p.0, p.1));
                let root = if column.dirty { chunks::save(p.0, p.1, &column, &self.data.biomes).ok().map(Box::new) } else { None };
                let _ = self.ask.send(Ask::Save(p.0, p.1, root, true));
            }
        }
    }

    /// PlayerChunkSender: a batch at a time, nearest first, of chunks whose neighbours are here.
    fn send_chunks(&mut self, out: &Out) {
        if self.batch_out || !self.joined {
            return;
        }
        let Some(here) = self.center else { return };
        let mut ready: Vec<(i32, i32)> = Vec::new();
        for dz in -self.view..=self.view {
            for dx in -self.view..=self.view {
                let p = (here.0 + dx, here.1 + dz);
                if !self.sent.contains(&p) && self.chunks.contains_key(&p) && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|d| self.chunks.contains_key(&(p.0 + d.0, p.1 + d.1))) {
                    ready.push(p);
                }
            }
        }
        if ready.is_empty() {
            return;
        }
        ready.sort_by_key(|p| (p.0 - here.0).pow(2) + (p.1 - here.1).pow(2));
        ready.truncate(9);
        let wire = chunks::Wire { flags: &self.data.flags, light: &self.data.given.light, block_bits: bits(self.data.registry.len()), biome_bits: bits(self.data.biomes.len()) };
        out.play(play::Clientbound::ChunkBatchStart(Empty));
        for p in &ready {
            let edges = self.edge_tops(*p);
            out.raw(wire.packet(p.0, p.1, &self.chunks[p], &edges));
            self.sent.insert(*p);
        }
        out.play(play::Clientbound::ChunkBatchFinished(play::ChunkBatchFinished { size: ready.len() as i32 }));
        self.batch_out = true;
    }

    /// One above the highest block in each column beside a chunk: north, south, west, east.
    fn edge_tops(&self, (x, z): (i32, i32)) -> [i32; 64] {
        let mut tops = [chunks::MIN_Y; 64];
        let own = &self.chunks[&(x, z)];
        for (i, top) in tops.iter_mut().enumerate() {
            let k = (i % 16) as i32;
            let (dx, dz, cx, cz) = match i / 16 {
                0 => (0, -1, k, 15),
                1 => (0, 1, k, 0),
                2 => (-1, 0, 15, k),
                _ => (1, 0, 0, k),
            };
            let column = self.chunks.get(&(x + dx, z + dz)).unwrap_or(own);
            *top = column.top(cx, cz, &self.data.air).map_or(chunks::MIN_Y, |y| y + 1);
        }
        tops
    }

    fn heard(&mut self, body: &[u8], out: &Out) {
        let mut r = Reader::new(body);
        let Ok(id) = r.varint() else { return };
        let Ok(packet) = play::Serverbound::decode(id, r.rest()) else { return };
        use play::Serverbound as S;
        match packet {
            S::AcceptTeleportation(p) => {
                if self.teleport == Some(p.id) {
                    self.teleport = None;
                }
            }
            S::MovePlayerPos(p) => self.moved(Some([p.x, p.y, p.z]), None, p.flags & 1 != 0, out),
            S::MovePlayerPosRot(p) => self.moved(Some([p.x, p.y, p.z]), Some((p.yaw, p.pitch)), p.flags & 1 != 0, out),
            S::MovePlayerRot(p) => self.moved(None, Some((p.yaw, p.pitch)), p.flags & 1 != 0, out),
            S::MovePlayerStatus(p) => self.moved(None, None, p.flags & 1 != 0, out),
            S::ChunkBatchReceived(_) => self.batch_out = false,
            S::ClientInformation(p) => self.view = i32::from(p.view_distance).clamp(2, 12),
            S::PlayerInput(p) => self.player.sneaking = p.flags & 32 != 0,
            S::PlayerAbilities(p) => self.player.flying = self.creative && p.flags & 2 != 0,
            S::SetCarriedItem(p) => {
                if (0..9).contains(&p.slot) {
                    self.player.held = p.slot as usize;
                    self.player.eating = None;
                }
            }
            S::SetCreativeModeSlot(p) if self.creative => {
                if let Some(slot) = self.player.slots.get_mut(p.slot as usize) {
                    *slot = p.item.filter(|s| s.count > 0);
                }
            }
            // The creative inventory's throwing.
            S::SetCreativeModeSlot(p) if p.slot < 0 => {
                let _ = p;
            }
            S::PlayerCommand(p) if p.id == ME => match p.action {
                1 => self.player.sprinting = true,
                2 => self.player.sprinting = false,
                _ => {}
            },
            S::ClientCommand(p) if p.action == 0 => self.respawn(out),
            S::UseItem(p) => self.use_item(p, out),
            S::ContainerClick(p) => self.clicked(p, out),
            S::ContainerClose(p) if p.container == 0 => self.closed(0, out),
            S::ContainerClose(p) if self.player.menu.as_ref().is_some_and(|m| m.id == p.container) => self.close_menu(out),
            S::PickItemFromBlock(p) => self.pick(p, out),
            S::PlayerAction(p) => self.action(p, out),
            S::UseItemOn(p) => self.use_on(p, out),
            _ => {}
        }
    }

    fn moved(&mut self, pos: Option<[f64; 3]>, look: Option<(f32, f32)>, on_ground: bool, out: &Out) {
        // Until the client has gone where it was sent, where it says it is counts for nothing.
        if self.teleport.is_some() || self.teleports == 0 || self.player.dead {
            return;
        }
        let was = self.player.pos;
        if let Some(pos) = pos
            && pos.iter().all(|v| v.is_finite() && v.abs() < 3.0e7)
        {
            self.player.pos = pos;
        }
        if let Some((yaw, pitch)) = look {
            (self.player.yaw, self.player.pitch) = (yaw, pitch);
        }
        if self.creative {
            return;
        }
        let now = self.player.pos;
        let (dx, dy, dz) = (now[0] - was[0], now[1] - was[1], now[2] - was[2]);
        let feet = BlockPos::new(now[0].floor() as i32, now[1].floor() as i32, now[2].floor() as i32);
        let in_fluid = self.data.flags.get(self.block_at(feet).0 as usize).is_some_and(|f| f.1);
        // Player.checkMovementStatistics' exhaustion: swimming, sprinting, jumping.
        let across = (dx * dx + dz * dz).sqrt();
        if across < 10.0 {
            if in_fluid {
                self.player.food.add_exhaustion(0.01 * across as f32);
            } else if self.player.sprinting && self.player.on_ground {
                self.player.food.add_exhaustion(0.1 * across as f32);
            }
        }
        if self.player.on_ground && !on_ground && dy > 0.0 {
            self.player.food.add_exhaustion(if self.player.sprinting { 0.2 } else { 0.05 });
        }
        // LivingEntity.checkFallDamage and causeFallDamage.
        if in_fluid || self.solid(self.block_at(feet)).climbable {
            self.player.fall = 0.0;
        } else if on_ground {
            let fall = std::mem::take(&mut self.player.fall);
            if fall > 3.0 {
                let under = BlockPos::new(feet.x, (now[1] - 0.2).floor() as i32, feet.z);
                let name = self.data.registry.state(self.block_at(under)).map(|s| s.name.clone()).unwrap_or_default();
                let times = match name.as_str() {
                    "minecraft:slime_block" if !self.player.sneaking => 0.0,
                    "minecraft:hay_block" | "minecraft:honey_block" => 0.2,
                    n if n.ends_with("_bed") => 0.5,
                    _ => 1.0,
                };
                let damage = ((fall - 3.0) * times).ceil() as f32;
                self.hurt(damage, "minecraft:fall", out);
            }
        } else if dy < 0.0 {
            self.player.fall -= dy;
        }
        self.player.on_ground = on_ground;
    }

    fn held_item(&self) -> Option<&str> {
        let stack = self.player.slots.get(36 + self.player.held)?.as_ref()?;
        self.data.items.get(stack.item as usize).map(String::as_str)
    }

    /// ServerGamePacketListenerImpl.handlePickItemFromBlock and tryPickItem, for creative: the
    /// block's item goes into the hand (`Inventory.addAndPickItem`) unless it is in the inventory.
    fn pick(&mut self, p: play::PickItemFromBlock, out: &Out) {
        let Some(column) = self.chunks.get(&(p.pos[0] >> 4, p.pos[2] >> 4)) else { return };
        let state = column.get(p.pos[0] & 15, p.pos[1], p.pos[2] & 15);
        let Some(block) = self.data.registry.state(state).map(|s| s.name.to_string()) else { return };
        // Block.getCloneItemStack: the block's own item, mostly of its name.
        let name = if self.data.items.contains(&block) { block } else { block.replace("wall_", "") };
        let Some(item) = self.data.items.iter().position(|n| *n == name).filter(|&i| i > 0) else { return };
        let slots = &mut self.player.slots;
        // Inventory order: the hotbar, then the rest.
        let order: Vec<usize> = (36..45).chain(9..36).collect();
        let mut changed = Vec::new();
        if let Some(&at) = order.iter().find(|&&i| slots[i].as_ref().is_some_and(|s| s.item == item as i32)) {
            if at >= 36 {
                self.player.held = at - 36;
            } else {
                // Inventory.pickSlot: swapped with a hotbar slot.
                let to = 36 + suitable(slots, self.player.held);
                self.player.held = to - 36;
                slots.swap(at, to);
                changed.extend([at, to]);
            }
        } else {
            self.player.held = suitable(slots, self.player.held);
            let held = 36 + self.player.held;
            if slots[held].is_some()
                && let Some(&free) = order.iter().find(|&&i| slots[i].is_none())
            {
                slots[free] = slots[held].take();
                changed.push(free);
            }
            slots[held] = Some(Stack { item: item as i32, count: 1, added: Vec::new(), removed: Vec::new(), wire: Default::default() });
            changed.push(held);
        }
        out.play(play::Clientbound::SetHeldSlot(play::SetHeldSlot { slot: self.player.held as i32 }));
        for i in changed {
            out.play(play::Clientbound::ContainerSetSlot(play::ContainerSetSlot { container: 0, state: 0, slot: i as i16, item: self.player.slots[i].clone() }));
        }
    }

    /// ServerGamePacketListenerImpl.handlePlayerAction: what is in hand, and breaking blocks.
    fn action(&mut self, p: play::PlayerAction, out: &Out) {
        if self.player.dead {
            return;
        }
        match p.action {
            // Drop the stack in hand, or one of it.
            4 | 5 => {
                let slot = 36 + self.player.held;
                let Some(stack) = self.player.slots[slot].as_mut() else { return };
                let thrown = if p.action == 4 || stack.count <= 1 {
                    self.player.slots[slot].take()
                } else {
                    stack.count -= 1;
                    Some(Stack { count: 1, ..stack.clone() })
                };
                self.player.eating = None;
                self.tell_slots(&[slot], out);
                if let Some(stack) = thrown {
                    let at = self.player.pos;
                    self.drop_item(at, stack, Some(true), out);
                }
                return;
            }
            6 => {
                self.player.eating = None;
                return;
            }
            // The hands swap.
            7 => {
                self.player.slots.swap(36 + self.player.held, 45);
                self.player.eating = None;
                self.tell_slots(&[36 + self.player.held, 45], out);
                return;
            }
            _ => {}
        }
        if !self.creative {
            self.survival_action(p, out);
            return;
        }
        if p.action != 0 {
            return;
        }
        let pos = BlockPos::new(p.pos[0], p.pos[1], p.pos[2]);
        let mut changed = Vec::new();
        // Item.canDestroyBlock: these can't break blocks in creative.
        let can = !self.held_item().is_some_and(|i| i.ends_with("_sword") || i == "minecraft:trident" || i == "minecraft:mace" || i == "minecraft:debug_stick");
        if can {
            let mut level = Level { chunks: &mut self.chunks, random: &mut self.random, time: self.time, changed: &mut changed };
            self.data.behaviours.player_destroy_block(&mut level, &mut self.ticks, pos, true, true, None);
        } else {
            changed.push((pos, None));
        }
        self.fallen_off(&changed, Some(pos), out);
        self.tell_changes(&changed, out);
        out.play(play::Clientbound::BlockChangedAck(play::BlockChangedAck { sequence: p.sequence }));
    }

    /// ServerPlayerGameMode.handleBlockBreakAction, in survival: started, let go of, or done.
    fn survival_action(&mut self, p: play::PlayerAction, out: &Out) {
        let pos = BlockPos::new(p.pos[0], p.pos[1], p.pos[2]);
        let state = self.block_at(pos);
        let near = (0..3).all(|i| (f64::from(p.pos[i]) + 0.5 - self.player.pos[i] - if i == 1 { 1.5 } else { 0.0 }).abs() < 7.0);
        let mut broke = false;
        match p.action {
            0 if near => {
                self.player.finishing = None;
                if self.progress(state) >= 1.0 {
                    self.break_block(pos, out);
                    broke = true;
                } else {
                    self.player.breaking = Some((pos, self.time, state));
                }
            }
            2 => self.player.breaking = None,
            3 => {
                if let Some((at, start, was)) = self.player.breaking.take()
                    && at == pos
                    && was == state
                {
                    // As vanilla: most of the way is near enough, else it finishes when it would have.
                    if self.progress(state) * (self.time - start + 1) as f32 >= 0.7 {
                        self.break_block(pos, out);
                        broke = true;
                    } else {
                        self.player.finishing = Some((pos, start, state));
                    }
                }
            }
            _ => {}
        }
        if !broke {
            self.tell_changes(&[(pos, None)], out);
        }
        out.play(play::Clientbound::BlockChangedAck(play::BlockChangedAck { sequence: p.sequence }));
    }

    /// ServerGamePacketListenerImpl.handleUseItem, for food: eating starts, and takes its time.
    fn use_item(&mut self, p: play::UseItem, out: &Out) {
        out.play(play::Clientbound::BlockChangedAck(play::BlockChangedAck { sequence: p.sequence }));
        if self.creative || self.player.dead {
            return;
        }
        let slot = if p.hand == 0 { 36 + self.player.held } else { 45 };
        let Some(stack) = self.player.slots[slot].as_ref() else { return };
        if let Some(&(_, _, always, ticks, _)) = self.data.foods.get(&stack.item)
            && (always || self.player.food.needs_food())
        {
            self.player.eating = Some((slot, ticks.max(1)));
        }
    }

    /// The slots of a menu as the game numbers them: the player's own (0), or the open one's (its
    /// own, then the inventory and the hotbar).
    fn menu_slots(&self, container: i32) -> Option<Vec<Option<Stack>>> {
        match &self.player.menu {
            _ if container == 0 => Some(self.player.slots.clone()),
            Some(m) if m.id == container => Some(m.items.iter().cloned().chain(self.player.slots[9..45].iter().cloned()).collect()),
            _ => None,
        }
    }

    fn set_menu_slots(&mut self, container: i32, view: Vec<Option<Stack>>) {
        if container == 0 {
            self.player.slots = view;
        } else if let Some(m) = &mut self.player.menu {
            let n = m.items.len();
            m.items.clone_from_slice(&view[..n]);
            self.player.slots[9..45].clone_from_slice(&view[n..n + 36]);
            self.keep_menu();
        }
    }

    /// What is in an open chest or furnace goes into its block entities at once, so it is saved
    /// with them.
    fn keep_menu(&mut self) {
        let Some(m) = &self.player.menu else { return };
        if m.kind == crate::screen::Kind::Crafting {
            return;
        }
        let n = m.items.len() / m.at.len().max(1);
        for (k, pos) in m.at.iter().enumerate() {
            let part = &m.items[k * n..(k + 1) * n];
            let tag = items_tag(part, &self.data.items);
            if let Some(column) = self.chunks.get_mut(&(pos.x >> 4, pos.z >> 4))
                && let Some(e) = column.entities.get_mut(&(pos.x, pos.y, pos.z))
            {
                e.insert(key("Items"), tag);
                column.dirty = true;
            }
        }
    }

    fn tell_menu(&mut self, container: i32, out: &Out) {
        if container == 0 {
            return self.tell_inventory(out);
        }
        let Some(items) = self.menu_slots(container) else { return };
        self.player.state = (self.player.state + 1) & 32767;
        out.play(play::Clientbound::ContainerSetContent(play::ContainerSetContent { container, state: self.player.state, items, carried: self.player.carried.clone() }));
    }

    /// ServerboundContainerClick, in the player's own menu or the open one. Worked out here as the
    /// game does (both use `clicks.rs`); if the game thinks otherwise, it is told everything again.
    fn clicked(&mut self, p: play::ContainerClick, out: &Out) {
        if self.player.dead || (p.container == 0 && self.creative) {
            // The creative inventory sends slots whole; a click is only told back.
            return;
        }
        let Some(before) = self.menu_slots(p.container) else { return };
        use crate::clicks::{Clicks, Input, OUTSIDE};
        use crate::screen::Kind;
        let kind = if p.container == 0 { Kind::Own } else { self.player.menu.as_ref().map_or(Kind::Own, |m| m.kind) };
        let crafts = matches!(kind, Kind::Own | Kind::Crafting);
        let first = kind.layout().2.len();
        let input = match (p.input, p.button) {
            (0, b) => Some(Input::Pickup { half: b == 1 }),
            (1, _) => Some(Input::QuickMove),
            (2, b) if (0..9).contains(&b) || b == 40 => Some(Input::Swap(b as usize)),
            (4, b) => Some(Input::Throw { all: b == 1 }),
            (6, _) => Some(Input::PickupAll),
            _ => None,
        };
        let carried_before = self.player.carried.clone();
        let slot = i32::from(p.slot);
        let mut view = before.clone();
        let mut done = false;
        let wide = if kind == Kind::Own { 2 } else { 3 };
        if crafts && slot == 0 && matches!(input, Some(Input::QuickMove)) {
            self.craft_all(&mut view, wide, first);
            done = true;
        } else if kind == Kind::Crafting && matches!(input, Some(Input::QuickMove)) && slot > 0 && (slot as usize) < view.len() {
            quick_crafting(&mut view, slot as usize, &self.data.given.items);
            done = true;
        } else if let Some(input) = input {
            let mut slots: Vec<crate::screen::Slot> = view.iter().map(|s| s.clone().map(Arc::new)).collect();
            let mut carried: crate::screen::Slot = self.player.carried.clone().map(Arc::new);
            let items = self.data.given.items.clone();
            let furnace = self.player.menu.as_ref().and_then(|m| furnace::kind(&m.block));
            let cooks = |item: i32| furnace.is_some_and(|k| self.data.recipes.cooked(k, item).is_some());
            let burns = |item: i32| self.data.fuels.burns(item);
            let furnace = furnace.map(|_| (&cooks as &dyn Fn(i32) -> bool, &burns as &dyn Fn(i32) -> bool));
            let mut c = Clicks { kind, first, slots: &mut slots, carried: &mut carried, items: &items, chosen: -1, shut: 0, changed: Vec::new(), heard: None, furnace };
            done = c.click(slot, input, false);
            if done {
                view = slots.into_iter().map(|s| s.map(|s| (*s).clone())).collect();
                self.player.carried = carried.map(|s| (*s).clone());
                // Something taken out of the result: what made it is used.
                let had = before[0].as_ref().map_or(0, |s| s.count);
                if crafts && slot == 0 && had > 0 && view[0].as_ref().map_or(0, |s| s.count) < had {
                    self.use_grid(&mut view, wide, out);
                }
            }
        }
        if done {
            if crafts {
                view[0] = self.crafted(&view, wide);
            }
            let input = (matches!(kind, Kind::Furnace(_)) && view[0] != before[0]).then(|| view[0].clone());
            self.set_menu_slots(p.container, view);
            if let Some(now) = input
                && let Some(m) = &self.player.menu
            {
                let pos = m.at[0];
                self.furnace_input(pos, &before[0], &now);
            }
            // What went out into the world.
            let at = self.player.pos;
            if slot == OUTSIDE {
                if let Some(c) = carried_before {
                    let left = self.player.carried.as_ref().map_or(0, |s| s.count);
                    self.drop_item(at, Stack { count: c.count - left, ..c }, Some(true), out);
                }
            } else if p.input == 4
                && let Some(Some(was)) = before.get(p.slot as usize)
            {
                let now = self.menu_slots(p.container).unwrap_or_default();
                let left = now.get(p.slot as usize).and_then(Option::as_ref).map_or(0, |s| s.count);
                self.drop_item(at, Stack { count: was.count - left, ..was.clone() }, Some(true), out);
            }
        }
        // Does the game see it so?
        let now = self.menu_slots(p.container).unwrap_or_default();
        let hashed = |s: &Option<Stack>| s.as_ref().map(horizon_protocol::item::Hashed::of);
        let agrees = done
            && p.changed.iter().all(|(i, h)| now.get(*i as usize).is_some_and(|s| hashed(s) == *h))
            && hashed(&self.player.carried) == p.carried
            && (0..now.len()).all(|i| before.get(i) == now.get(i) || p.changed.iter().any(|c| c.0 as usize == i));
        if !agrees {
            self.tell_menu(p.container, out);
        }
    }

    /// CraftingMenu.slotChangedCraftingGrid: what a menu's grid makes (a grid of 4 is the
    /// player's own, of 9 a crafting table's).
    fn crafted(&self, view: &[Option<Stack>], wide: usize) -> Option<Stack> {
        let grid: Vec<Option<i32>> = view[1..1 + wide * wide].iter().map(|s| s.as_ref().map(|s| s.item)).collect();
        self.data.recipes.result(&grid, wide).map(|(item, count)| Stack::new(item, count))
    }

    /// ResultSlot.onTake: one of each thing in the grid is used, and what it leaves stays.
    fn use_grid(&mut self, view: &mut [Option<Stack>], wide: usize, out: &Out) {
        for i in 1..1 + wide * wide {
            let Some(s) = view[i].as_mut() else { continue };
            let left = self.data.items.get(s.item as usize).and_then(|n| recipes::remainder(n)).and_then(|n| self.data.item_ids.get(n).copied());
            s.count -= 1;
            if s.count <= 0 {
                view[i] = left.map(|l| Stack::new(l, 1));
            } else if let Some(l) = left {
                let stack = Stack::new(l, 1);
                let (took, changed) = dropped::add(&mut self.player.slots, self.player.held, &stack, &self.data.given.items);
                self.tell_slots(&changed, out);
                if took == 0 {
                    let at = self.player.pos;
                    self.drop_item(at, stack, Some(true), out);
                }
            }
        }
    }

    /// Shift on the result: crafted and moved to the inventory again and again, while what comes
    /// out is the same and all of it fits (CraftingMenu.quickMoveStack, then doClick's repeat).
    fn craft_all(&mut self, view: &mut Vec<Option<Stack>>, wide: usize, first: usize) {
        let Some(made) = self.crafted(view, wide) else { return };
        let items = self.data.given.items.clone();
        for _ in 0..64 {
            let Some(now) = self.crafted(view, wide) else { break };
            if !dropped::same(&now, &made) {
                break;
            }
            let mut tried = view.clone();
            if move_to(&mut tried, now, (first..first + 36).rev(), &items) > 0 {
                break;
            }
            *view = tried;
            self.use_grid_quiet(view, wide);
        }
    }

    /// use_grid without telling: for crafting many at once, told after.
    fn use_grid_quiet(&mut self, view: &mut [Option<Stack>], wide: usize) {
        for i in 1..1 + wide * wide {
            let Some(s) = view[i].as_mut() else { continue };
            let left = self.data.items.get(s.item as usize).and_then(|n| recipes::remainder(n)).and_then(|n| self.data.item_ids.get(n).copied());
            s.count -= 1;
            if s.count <= 0 {
                view[i] = left.map(|l| Stack::new(l, 1));
            }
        }
    }

    /// InventoryMenu.removed: what is in the crafting grid and on the pointer goes back to the
    /// inventory, or to the ground.
    fn closed(&mut self, container: i32, out: &Out) {
        let mut back: Vec<Stack> = Vec::new();
        let mut changed: Vec<usize> = Vec::new();
        if container == 0 && !self.creative {
            back.extend((1..5).filter_map(|i| self.player.slots[i].take()));
            self.player.slots[0] = None;
            changed.extend(0..5);
            back.extend(self.player.carried.take());
        }
        self.give_back(back, changed, out);
    }

    /// Into the inventory, or else onto the ground; then the game is told the slots.
    fn give_back(&mut self, back: Vec<Stack>, mut changed: Vec<usize>, out: &Out) {
        for stack in back {
            let (took, slots) = dropped::add(&mut self.player.slots, self.player.held, &stack, &self.data.given.items);
            changed.extend(slots);
            if took < stack.count {
                let at = self.player.pos;
                self.drop_item(at, Stack { count: stack.count - took, ..stack }, Some(true), out);
            }
        }
        changed.sort_unstable();
        changed.dedup();
        self.tell_slots(&changed, out);
    }

    /// AbstractContainerMenu.removed for the open menu: a crafting table's grid goes back, a
    /// chest is shut.
    fn close_menu(&mut self, out: &Out) {
        let Some(mut m) = self.player.menu.take() else { return };
        let mut back: Vec<Stack> = self.player.carried.take().into_iter().collect();
        if m.kind == crate::screen::Kind::Crafting {
            back.extend(m.items.drain(1..).flatten());
        } else {
            self.player.menu = Some(m);
            self.keep_menu();
            let m = self.player.menu.take().unwrap();
            if furnace::kind(&m.block).is_none() {
                self.chest_heard(&m, false, out);
            }
        }
        self.give_back(back, Vec::new(), out);
    }

    /// stillValid: the menu closes once its block is gone or more than 8 blocks away.
    fn tick_menu(&mut self, out: &Out) {
        let Some(m) = &self.player.menu else { return };
        let (id, at, block) = (m.id, m.at[0], m.block.clone());
        let there = m.at.iter().all(|&pos| self.data.registry.state(self.block_at(pos)).is_some_and(|s| s.name == block));
        let p = self.player.pos;
        let far = (0..3).map(|i| p[i] - (f64::from([at.x, at.y, at.z][i]) + 0.5)).map(|d| d * d).sum::<f64>() > 64.0;
        if !there || far {
            self.close_menu(out);
            out.play(play::Clientbound::ContainerClose(play::ContainerClose { container: id }));
        }
    }

    /// A menu over a block opens: `title` is translated, `menu` the menu type's number.
    fn open_menu(&mut self, kind: crate::screen::Kind, menu: i32, title: &str, items: Vec<Option<Stack>>, at: Vec<BlockPos>, block: &str, out: &Out) {
        if let Some(id) = self.player.menu.as_ref().map(|m| m.id) {
            self.close_menu(out);
            out.play(play::Clientbound::ContainerClose(play::ContainerClose { container: id }));
        }
        self.player.menus = self.player.menus % 100 + 1;
        let id = self.player.menus;
        self.player.menu = Some(Open { id, kind, items, at, block: block.to_string(), told: [-1; 4] });
        let mut text = Compound::new();
        text.insert(key("translate"), Tag::String(JavaString::from(title)));
        out.play(play::Clientbound::OpenScreen(play::OpenScreen { container: id, menu, title: Tag::Compound(text) }));
        self.tell_menu(id, out);
    }

    /// CraftingTableBlock.useWithoutItem.
    fn open_table(&mut self, at: BlockPos, out: &Out) {
        // minecraft:crafting.
        self.open_menu(crate::screen::Kind::Crafting, 12, "container.crafting", vec![None; 10], vec![at], "minecraft:crafting_table", out);
    }

    /// ChestBlock and BarrelBlock.useWithoutItem: a chest, with the one beside it if they are a
    /// large chest (the "right" one's slots first, as ChestBlock.combine has it).
    fn open_chest(&mut self, pos: BlockPos, block: &horizon_world::chunk::BlockState, out: &Out) {
        let mut at = vec![pos];
        if block.name != "minecraft:barrel" {
            let facing = block.properties.get("facing").map(String::as_str).unwrap_or("north");
            let clockwise = |f: &str| match f {
                "north" => [1, 0],
                "east" => [0, 1],
                "south" => [-1, 0],
                _ => [0, -1],
            };
            let side = match block.properties.get("type").map(String::as_str) {
                Some("left") => Some(clockwise(facing)),
                Some("right") => Some(clockwise(facing).map(|v| -v)),
                _ => None,
            };
            if let Some([dx, dz]) = side {
                let other = BlockPos::new(pos.x + dx, pos.y, pos.z + dz);
                if self.data.registry.state(self.block_at(other)).is_some_and(|s| s.name == block.name) {
                    if block.properties.get("type").map(String::as_str) == Some("right") {
                        at.push(other);
                    } else {
                        at.insert(0, other);
                    }
                }
            }
        }
        let mut items = Vec::new();
        for &p in &at {
            let Some(e) = self.entity(p, &block.name) else { return };
            let tag = e.get(&key("Items")).cloned();
            items.extend(items_from(tag.as_ref(), 27, &self.data.item_ids));
        }
        let large = at.len() == 2;
        let title = match block.name.as_str() {
            "minecraft:barrel" => "container.barrel",
            _ if large => "container.chestDouble",
            _ => "container.chest",
        };
        // minecraft:generic_9x3 and generic_9x6.
        let (kind, menu) = if large { (crate::screen::Kind::Rows(6), 5) } else { (crate::screen::Kind::Rows(3), 2) };
        self.open_menu(kind, menu, title, items, at, &block.name, out);
        if let Some(m) = self.player.menu.take() {
            self.chest_heard(&m, true, out);
            self.player.menu = Some(m);
        }
    }

    /// The lid and the sound of a chest opened or shut.
    fn chest_heard(&self, m: &Open, open: bool, out: &Out) {
        let barrel = m.block == "minecraft:barrel";
        for pos in &m.at {
            if !barrel {
                out.play(play::Clientbound::BlockEvent(play::BlockEvent { pos: [pos.x, pos.y, pos.z], b0: 1, b1: u8::from(open), block: 0 }));
            }
        }
        let [x, z] = [m.at.iter().map(|p| f64::from(p.x)).sum::<f64>(), m.at.iter().map(|p| f64::from(p.z)).sum::<f64>()].map(|v| v / m.at.len() as f64 + 0.5);
        let y = f64::from(m.at[0].y) + 0.5;
        let name = match (barrel, open) {
            (true, true) => "minecraft:block.barrel.open",
            (true, false) => "minecraft:block.barrel.close",
            (false, true) => "minecraft:block.chest.open",
            (false, false) => "minecraft:block.chest.close",
        };
        // Sound sources: 4 is blocks.
        out.play(play::Clientbound::Sound(play::Sound { sound: (0, Some((name.into(), None))), source: 4, x: (x * 8.0) as i32, y: (y * 8.0) as i32, z: (z * 8.0) as i32, volume: 0.5, pitch: 0.95, seed: 0 }));
    }

    /// Containers.dropContents: a chest that is gone leaves what was in it.
    fn emptied(&mut self, changed: &[(BlockPos, Option<BlockStateId>)], out: &Out) {
        let mut drops = Vec::new();
        for &(pos, _) in changed {
            let name = self.data.registry.state(self.block_at(pos)).map(|s| s.name.clone()).unwrap_or_default();
            let Some(column) = self.chunks.get_mut(&(pos.x >> 4, pos.z >> 4)) else { continue };
            let k = (pos.x, pos.y, pos.z);
            let Some(Tag::String(id)) = column.entities.get(&k).and_then(|e| e.get(&key("id"))) else { continue };
            let id = id.to_string_lossy();
            let Some(n) = holds(&id).filter(|_| id != name) else { continue };
            let e = column.entities.remove(&k).unwrap_or_default();
            column.dirty = true;
            drops.extend(items_from(e.get(&key("Items")), n, &self.data.item_ids).into_iter().flatten().map(|s| (pos, s)));
        }
        for (pos, stack) in drops {
            self.drop_item(centre(pos), stack, None, out);
        }
    }

    /// The block entity at a place, made if there is none (as placing the block would have).
    fn entity(&mut self, p: BlockPos, block: &str) -> Option<&mut Compound> {
        let column = self.chunks.get_mut(&(p.x >> 4, p.z >> 4))?;
        Some(column.entities.entry((p.x, p.y, p.z)).or_insert_with(|| {
            let mut c = Compound::new();
            c.insert(key("id"), Tag::String(key(block)));
            c.insert(key("x"), Tag::Int(p.x));
            c.insert(key("y"), Tag::Int(p.y));
            c.insert(key("z"), Tag::Int(p.z));
            c
        }))
    }

    /// FurnaceBlock.openContainer (and the blast furnace's and smoker's).
    fn open_furnace(&mut self, pos: BlockPos, kind: usize, out: &Out) {
        let block = furnace::BLOCKS[kind];
        let Some(e) = self.entity(pos, block) else { return };
        let tag = e.get(&key("Items")).cloned();
        let items = items_from(tag.as_ref(), 3, &self.data.item_ids);
        // minecraft:furnace, blast_furnace and smoker.
        let (title, menu, name) = [("container.furnace", 14, "furnace"), ("container.blast_furnace", 10, "blast_furnace"), ("container.smoker", 22, "smoker")][kind];
        self.open_menu(crate::screen::Kind::Furnace(name), menu, title, items, vec![pos], block, out);
    }

    /// What a furnace needs to know, for `then`.
    fn furnace_world<R>(&self, then: impl FnOnce(&furnace::World) -> R) -> R {
        let most = |s: &Stack| crate::clicks::most(&self.data.given.items, s);
        let remainder = |item: i32| self.data.items.get(item as usize).and_then(|n| recipes::remainder(n)).and_then(|n| self.data.item_ids.get(n).copied());
        let id = |n: &str| self.data.item_ids.get(n).copied();
        then(&furnace::World { recipes: &self.data.recipes, fuels: &self.data.fuels, most: &most, remainder: &remainder, wet_sponge: id("minecraft:wet_sponge"), bucket: id("minecraft:bucket"), water_bucket: id("minecraft:water_bucket") })
    }

    /// A furnace's input set from its menu.
    fn furnace_input(&mut self, pos: BlockPos, before: &Option<Stack>, now: &Option<Stack>) {
        let Some((kind, mut f)) = self.furnace_at(pos) else { return };
        f.items[0] = now.clone();
        self.furnace_world(|w| f.input_set(before, kind, w));
        self.set_furnace(pos, &f);
    }

    fn furnace_at(&self, pos: BlockPos) -> Option<(usize, furnace::Furnace)> {
        let e = self.chunks.get(&(pos.x >> 4, pos.z >> 4))?.entities.get(&(pos.x, pos.y, pos.z))?;
        let Some(Tag::String(id)) = e.get(&key("id")) else { return None };
        let kind = furnace::kind(&id.to_string_lossy())?;
        let int = |k: &str| match e.get(&key(k)) {
            Some(Tag::Int(n)) => *n,
            Some(Tag::Short(n)) => i32::from(*n),
            _ => 0,
        };
        let items = items_from(e.get(&key("Items")), 3, &self.data.item_ids);
        let speed = match e.get(&key("speed_multiplier")) {
            Some(Tag::Float(bits)) => f32::from_bits(*bits),
            _ => 1.0,
        };
        let f = furnace::Furnace { items: [items[0].clone(), items[1].clone(), items[2].clone()], lit: int("lit_time_remaining"), lit_total: int("lit_total_time"), timer: int("cooking_time_spent"), total: int("cooking_total_time"), speed };
        Some((kind, f))
    }

    /// AbstractFurnaceBlockEntity.saveAdditional, into the block entity kept with its chunk.
    fn set_furnace(&mut self, pos: BlockPos, f: &furnace::Furnace) {
        let tag = items_tag(&f.items, &self.data.items);
        let Some(column) = self.chunks.get_mut(&(pos.x >> 4, pos.z >> 4)) else { return };
        let Some(e) = column.entities.get_mut(&(pos.x, pos.y, pos.z)) else { return };
        for (k, v) in [("cooking_time_spent", f.timer), ("cooking_total_time", f.total), ("lit_time_remaining", f.lit), ("lit_total_time", f.lit_total)] {
            e.insert(key(k), Tag::Int(v));
        }
        e.insert(key("speed_multiplier"), Tag::Float(f.speed.to_bits()));
        e.insert(key("Items"), tag);
        column.dirty = true;
    }

    /// Every furnace in the loaded chunks burns and cooks; one open is shown how it goes.
    fn tick_furnaces(&mut self, out: &Out) {
        let mut at = Vec::new();
        for column in self.chunks.values() {
            for (&(x, y, z), e) in &column.entities {
                if let Some(Tag::String(id)) = e.get(&key("id"))
                    && furnace::kind(&id.to_string_lossy()).is_some()
                {
                    at.push(BlockPos::new(x, y, z));
                }
            }
        }
        let mut changed = Vec::new();
        for pos in at {
            let Some((kind, mut f)) = self.furnace_at(pos) else { continue };
            // Only while its block is there (a broken one's contents are dropped).
            let state = self.block_at(pos);
            let Some(block) = self.data.registry.state(state).filter(|b| b.name == furnace::BLOCKS[kind]).cloned() else { continue };
            let before = f.clone();
            let ticked = self.furnace_world(|w| f.tick(kind, w));
            if f != before {
                self.set_furnace(pos, &f);
            }
            if let Some(lit) = ticked.lit {
                let mut b = block.clone();
                b.properties.insert("lit".into(), lit.to_string());
                if let Some(id) = self.data.registry.id(&b)
                    && let Some(column) = self.chunks.get_mut(&(pos.x >> 4, pos.z >> 4))
                    && column.set(pos.x & 15, pos.y, pos.z & 15, id).is_some()
                {
                    changed.push((pos, Some(state)));
                }
            }
            if let Some(stack) = ticked.dropped {
                self.drop_item(centre(pos), stack, None, out);
            }
            // The menu open on it: what changed in its slots, and its progress.
            if let Some(m) = self.player.menu.as_mut()
                && m.at[0] == pos
                && m.block == block.name
            {
                let state_id = self.player.state;
                for i in 0..3 {
                    if m.items[i] != f.items[i] {
                        m.items[i] = f.items[i].clone();
                        out.play(play::Clientbound::ContainerSetSlot(play::ContainerSetSlot { container: m.id, state: state_id, slot: i as i16, item: f.items[i].clone() }));
                    }
                }
                let data = f.data();
                for i in 0..4 {
                    if data[i] != m.told[i] {
                        m.told[i] = data[i];
                        out.play(play::Clientbound::ContainerSetData(play::ContainerSetData { container: m.id, id: i as i16, value: data[i] as i16 }));
                    }
                }
            }
        }
        self.tell_changes(&changed, out);
    }

    /// ServerPlayerGameMode.useItemOn: the block first unless sneaking with something in hand,
    /// then the item.
    fn use_on(&mut self, p: play::UseItemOn, out: &Out) {
        let pos = BlockPos::new(p.pos[0], p.pos[1], p.pos[2]);
        let face = [Direction::Down, Direction::Up, Direction::North, Direction::South, Direction::West, Direction::East][p.face.clamp(0, 5) as usize];
        let hit = Vec3 { x: f64::from(p.pos[0]) + f64::from(p.cursor[0]), y: f64::from(p.pos[1]) + f64::from(p.cursor[1]), z: f64::from(p.pos[2]) + f64::from(p.cursor[2]) };
        let item = if p.hand == 0 { self.held_item().map(String::from) } else { None };
        let mut changed = Vec::new();
        let mut placed = false;
        if self.player.dead {
            out.play(play::Clientbound::BlockChangedAck(play::BlockChangedAck { sequence: p.sequence }));
            return;
        }
        // The blocks with menus here so far.
        let block = self.data.registry.state(self.block_at(pos)).cloned().filter(|_| !(self.player.sneaking && item.is_some()));
        let name = block.as_ref().map_or("", |b| b.name.as_str());
        if name == "minecraft:crafting_table" {
            self.open_table(pos, out);
        } else if let Some(kind) = furnace::kind(name) {
            self.open_furnace(pos, kind, out);
        } else if let Some(block) = block.as_ref().filter(|b| holds(&b.name).is_some()) {
            self.open_chest(pos, block, out);
        } else {
            let mut level = Level { chunks: &mut self.chunks, random: &mut self.random, time: self.time, changed: &mut changed };
            let b = &self.data.behaviours;
            let mut done = false;
            if !(self.player.sneaking && item.is_some()) {
                let state = level.block_state(pos);
                let player = PlayerContext { yaw: self.player.yaw, pitch: self.player.pitch, may_build: true, can_eat: true, game_master: false, respawn_point: None };
                done = b.use_without_item(&mut level, &mut self.ticks, state, BlockHit { location: hit, direction: face, block: pos, inside: p.inside }, player).consumes_action();
            }
            if !done && let Some(item) = item {
                let ctx = PlaceContext { clicked_pos: pos, face, hit, inside: p.inside, yaw: self.player.yaw, pitch: self.player.pitch, sneaking: self.player.sneaking, item, can_use_game_master_blocks: false };
                placed = matches!(b.place_block(&mut level, &mut self.ticks, &ctx), horizon_world::level::PlaceOutcome::Placed { .. });
            }
        }
        // BlockItem.place: one of them is used up.
        if placed && !self.creative {
            let slot = 36 + self.player.held;
            if let Some(stack) = self.player.slots[slot].as_mut() {
                stack.count -= 1;
                if stack.count <= 0 {
                    self.player.slots[slot] = None;
                }
            }
            self.tell_slots(&[slot], out);
        }
        // What the client guessed is set right either way.
        changed.push((pos, None));
        let n = face.normal();
        changed.push((BlockPos::new(pos.x + n[0], pos.y + n[1], pos.z + n[2]), None));
        self.tell_changes(&changed, out);
        out.play(play::Clientbound::BlockChangedAck(play::BlockChangedAck { sequence: p.sequence }));
    }

    fn tell_changes(&mut self, changed: &[(BlockPos, Option<BlockStateId>)], out: &Out) {
        self.emptied(changed, out);
        let mut told = HashSet::new();
        for (pos, _) in changed {
            if !told.insert((pos.x, pos.y, pos.z)) {
                continue;
            }
            let p = ((pos.x >> 4), (pos.z >> 4));
            let Some(column) = self.chunks.get(&p) else { continue };
            if self.sent.contains(&p) {
                out.play(play::Clientbound::BlockUpdate(play::BlockUpdate { pos: [pos.x, pos.y, pos.z], state: column.get(pos.x & 15, pos.y, pos.z & 15).0 as i32 }));
            }
        }
    }

    /// Writes every changed chunk and the level; `all` lets go of the chunks too.
    fn save_all(&mut self, all: bool) {
        for (&(x, z), column) in self.chunks.iter_mut() {
            if column.dirty {
                if let Ok(root) = chunks::save(x, z, column, &self.data.biomes) {
                    let _ = self.ask.send(Ask::Save(x, z, Some(Box::new(root)), all));
                }
                column.dirty = false;
            }
        }
        let (said, done) = crate::queue::channel();
        if self.ask.send(Ask::Flush(said)).is_ok() {
            let _ = done.recv_timeout(Duration::from_secs(30));
        }
        if let Err(e) = write_level(&self.folder.join("level.dat"), self) {
            crate::say!("single player: saving level.dat: {e}");
        }
    }
}

/// Inventory.getSuitableHotbarSlot: the held slot if empty, else the next empty one, else the held one.
fn suitable(slots: &[Option<Stack>], held: usize) -> usize {
    (0..9).map(|k| (held + k) % 9).find(|&i| slots[36 + i].is_none()).unwrap_or(held)
}

/// The width of a global palette's numbers.
fn bits(n: usize) -> u8 {
    (usize::BITS - n.saturating_sub(1).leading_zeros()) as u8
}

/// BiomeManager.obfuscateSeed: the first eight bytes of the seed's SHA-256.
fn hashed_seed(seed: i64) -> i64 {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(seed.to_be_bytes());
    i64::from_be_bytes(digest[..8].try_into().unwrap())
}

fn new_seed() -> i64 {
    let mut b = [0u8; 8];
    if getrandom02::getrandom(&mut b).is_err() {
        b = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)).to_be_bytes();
    }
    i64::from_be_bytes(b)
}

/// The world as Horizon's block rules see it. What changes is kept, with what was there (none:
/// only to be told again).
struct Level<'a> {
    chunks: &'a mut HashMap<(i32, i32), Column>,
    random: &'a mut LegacyRandom,
    time: i64,
    changed: &'a mut Vec<(BlockPos, Option<BlockStateId>)>,
}

/// The middle of a block.
fn centre(pos: BlockPos) -> [f64; 3] {
    [f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5]
}

/// The world as items lying about see it.
struct Ground<'a> {
    chunks: &'a HashMap<(i32, i32), Column>,
    data: &'a Data,
}

impl Ground<'_> {
    fn state(&self, [x, y, z]: [i32; 3]) -> Option<BlockStateId> {
        self.chunks.get(&(x >> 4, z >> 4)).map(|c| c.get(x & 15, y, z & 15))
    }
}

impl dropped::Ground for Ground<'_> {
    fn top(&self, at: [i32; 3]) -> f32 {
        // Unloaded: as if solid, so nothing falls out of the world.
        self.state(at).map_or(1.0, |s| self.data.given.blocks.get(s.0 as usize).map_or(0.0, |b| b.top))
    }
    fn wet(&self, at: [i32; 3]) -> bool {
        self.state(at).is_some_and(|s| self.data.flags.get(s.0 as usize).is_some_and(|f| f.1))
    }
}

/// FoodData's hooks: the player's health, at normal difficulty with natural regeneration on.
struct Hunger {
    health: f32,
    starved: bool,
}

impl FoodWorld for Hunger {
    type Error = ();
    type Level = ();
    fn level(&mut self, _: &mut FoodData) -> Result<(), ()> {
        Ok(())
    }
    fn difficulty(&mut self, _: (), _: &mut FoodData) -> Result<Difficulty, ()> {
        Ok(Difficulty::Normal)
    }
    fn natural_regeneration(&mut self, _: (), _: &mut FoodData) -> Result<bool, ()> {
        Ok(true)
    }
    fn is_hurt(&mut self, _: &mut FoodData) -> Result<bool, ()> {
        Ok(self.health > 0.0 && self.health < 20.0)
    }
    fn heal(&mut self, _: &mut FoodData, amount: f32) -> Result<(), ()> {
        self.health = (self.health + amount).min(20.0);
        Ok(())
    }
    fn health(&mut self, _: &mut FoodData) -> Result<f32, ()> {
        Ok(self.health)
    }
    fn hurt_starvation(&mut self, _: (), _: &mut FoodData, _: f32) -> Result<(), ()> {
        self.starved = true;
        Ok(())
    }
}

impl level::BlockEntityNeighbors for Level<'_> {}

impl LevelAccess for Level<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockStateId {
        self.chunks.get(&(pos.x >> 4, pos.z >> 4)).map_or(BlockStateId(0), |c| c.get(pos.x & 15, pos.y, pos.z & 15))
    }
    fn set_raw(&mut self, pos: BlockPos, state: BlockStateId) -> Option<BlockStateId> {
        let old = self.chunks.get_mut(&(pos.x >> 4, pos.z >> 4))?.set(pos.x & 15, pos.y, pos.z & 15, state)?;
        self.changed.push((pos, Some(old)));
        Some(old)
    }
    fn is_loaded(&self, pos: BlockPos) -> bool {
        self.chunks.contains_key(&(pos.x >> 4, pos.z >> 4))
    }
    fn random(&mut self) -> &mut LegacyRandom {
        self.random
    }
    fn game_time(&self) -> i64 {
        self.time
    }
}

fn key(s: &str) -> JavaString {
    JavaString::from(s)
}

fn long(c: &Tag, name: &str) -> Option<i64> {
    match c.get(name)? {
        Tag::Long(v) => Some(*v),
        Tag::Int(v) => Some(i64::from(*v)),
        _ => None,
    }
}

fn read_level(path: &Path) -> Option<Tag> {
    let bytes = std::fs::read(path).ok()?;
    let raw = Compression::Gzip.decode(&bytes, 64 << 20).ok()?;
    let root = nbt::read_named(&raw, Limits::default()).ok()?.0;
    let data = root.tag.get("Data")?.clone();
    // The seed is kept where vanilla keeps it.
    let mut data = data;
    if let (Tag::Compound(d), Some(seed)) = (&mut data, root.tag.get("Data").and_then(|d| d.get("WorldGenSettings")).and_then(|w| long(w, "seed"))) {
        d.insert(key("seed"), Tag::Long(seed));
    }
    Some(data)
}

fn read_player(p: &Tag, player: &mut Player, items: &[String]) {
    if let Some(Tag::List(pos)) = p.get("Pos")
        && let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = pos.as_slice()
    {
        player.pos = [f64::from_bits(*x), f64::from_bits(*y), f64::from_bits(*z)];
    }
    if let Some(Tag::List(r)) = p.get("Rotation")
        && let [Tag::Float(yaw), Tag::Float(pitch)] = r.as_slice()
    {
        (player.yaw, player.pitch) = (f32::from_bits(*yaw), f32::from_bits(*pitch));
    }
    if let Some(Tag::Int(s)) = p.get("SelectedItemSlot") {
        player.held = (*s).clamp(0, 8) as usize;
    }
    if let Some(Tag::Byte(f)) = p.get("abilities").and_then(|a| a.get("flying")) {
        player.flying = *f != 0;
    }
    if let Some(Tag::Float(h)) = p.get("Health") {
        player.health = f32::from_bits(*h).clamp(0.0, 20.0);
    }
    if let Some(Tag::Int(f)) = p.get("foodLevel") {
        player.food.food = (*f).clamp(0, 20);
    }
    let float = |name: &str| match p.get(name) {
        Some(Tag::Float(v)) => Some(f32::from_bits(*v)),
        _ => None,
    };
    if let Some(v) = float("foodSaturationLevel") {
        player.food.saturation = v.clamp(0.0, 20.0);
    }
    if let Some(v) = float("foodExhaustionLevel") {
        player.food.exhaustion = v.clamp(0.0, 40.0);
    }
    if let Some(Tag::Int(t)) = p.get("foodTickTimer") {
        player.food.timer = *t;
    }
    if let Some(Tag::Double(f)) = p.get("fall_distance") {
        player.fall = f64::from_bits(*f).clamp(0.0, 1.0e4);
    }
    if let Some(Tag::List(list)) = p.get("Inventory") {
        for s in list {
            let (Some(Tag::Byte(slot)), Some(Tag::String(id))) = (s.get("Slot"), s.get("id")) else { continue };
            let count = match s.get("count") {
                Some(Tag::Int(c)) => *c,
                _ => 1,
            };
            let id = id.to_string_lossy();
            let Some(item) = items.iter().position(|n| *n == id) else { continue };
            // Player.Inventory's slots: 0-8 the hotbar, 9-35 the rest, 100-103 armour, -106 the offhand.
            let menu = match *slot {
                0..=8 => 36 + *slot as usize,
                9..=35 => *slot as usize,
                -106 => 45,
                _ => continue,
            };
            player.slots[menu] = Some(Stack { item: item as i32, count, added: Vec::new(), removed: Vec::new(), wire: Default::default() });
        }
    }
}

/// level.dat, gzipped, with what vanilla keeps there that this server uses.
fn write_level(path: &Path, s: &Server) -> Result<(), String> {
    let mut player = Compound::new();
    let list = |v: Vec<Tag>| Tag::List(v);
    player.insert(key("Pos"), list(s.player.pos.iter().map(|v| Tag::Double(v.to_bits())).collect()));
    player.insert(key("Rotation"), list(vec![Tag::Float(s.player.yaw.to_bits()), Tag::Float(s.player.pitch.to_bits())]));
    player.insert(key("Dimension"), Tag::String(key("minecraft:overworld")));
    player.insert(key("playerGameType"), Tag::Int(if s.creative { 1 } else { 0 }));
    player.insert(key("Health"), Tag::Float(s.player.health.to_bits()));
    player.insert(key("foodLevel"), Tag::Int(s.player.food.food));
    player.insert(key("foodSaturationLevel"), Tag::Float(s.player.food.saturation.to_bits()));
    player.insert(key("foodExhaustionLevel"), Tag::Float(s.player.food.exhaustion.to_bits()));
    player.insert(key("foodTickTimer"), Tag::Int(s.player.food.timer));
    player.insert(key("fall_distance"), Tag::Double(s.player.fall.to_bits()));
    player.insert(key("SelectedItemSlot"), Tag::Int(s.player.held as i32));
    let mut abilities = Compound::new();
    let c = s.creative;
    for (name, on) in [("flying", s.player.flying), ("mayfly", c), ("instabuild", c), ("invulnerable", c), ("mayBuild", true)] {
        abilities.insert(key(name), Tag::Byte(i8::from(on)));
    }
    abilities.insert(key("flySpeed"), Tag::Float(0.05f32.to_bits()));
    abilities.insert(key("walkSpeed"), Tag::Float(0.1f32.to_bits()));
    player.insert(key("abilities"), Tag::Compound(abilities));
    let mut inventory = Vec::new();
    for (menu, stack) in s.player.slots.iter().enumerate() {
        let Some(stack) = stack else { continue };
        let slot: i8 = match menu {
            36..=44 => (menu - 36) as i8,
            9..=35 => menu as i8,
            45 => -106,
            _ => continue,
        };
        let Some(id) = s.data.items.get(stack.item as usize) else { continue };
        let mut t = Compound::new();
        t.insert(key("Slot"), Tag::Byte(slot));
        t.insert(key("id"), Tag::String(key(id)));
        t.insert(key("count"), Tag::Int(stack.count));
        inventory.push(Tag::Compound(t));
    }
    player.insert(key("Inventory"), list(inventory));
    player.insert(key("UUID"), Tag::IntArray({
        let u = s.player.uuid;
        vec![(u >> 96) as i32, (u >> 64) as i32, (u >> 32) as i32, u as i32]
    }));
    let mut data = Compound::new();
    data.insert(key("DataVersion"), Tag::Int(horizon_world::DATA_VERSION));
    data.insert(key("LevelName"), Tag::String(key(&s.folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())));
    data.insert(key("GameType"), Tag::Int(if s.creative { 1 } else { 0 }));
    data.insert(key("Time"), Tag::Long(s.time));
    data.insert(key("DayTime"), Tag::Long(s.time));
    data.insert(key("LastPlayed"), Tag::Long(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)));
    data.insert(key("allowCommands"), Tag::Byte(0));
    data.insert(key("initialized"), Tag::Byte(1));
    let mut settings = Compound::new();
    settings.insert(key("seed"), Tag::Long(s.seed));
    settings.insert(key("generate_features"), Tag::Byte(1));
    settings.insert(key("bonus_chest"), Tag::Byte(0));
    data.insert(key("WorldGenSettings"), Tag::Compound(settings));
    if let Some([x, y, z]) = s.spawn.filter(|p| p[1] != i32::MIN) {
        let mut spawn = Compound::new();
        spawn.insert(key("dimension"), Tag::String(key("minecraft:overworld")));
        spawn.insert(key("pos"), Tag::IntArray(vec![x, y, z]));
        spawn.insert(key("yaw"), Tag::Float(0f32.to_bits()));
        spawn.insert(key("pitch"), Tag::Float(0f32.to_bits()));
        data.insert(key("spawn"), Tag::Compound(spawn));
    }
    if s.player.pos[1] != f64::MIN {
        data.insert(key("Player"), Tag::Compound(player));
    }
    let mut root = Compound::new();
    root.insert(key("Data"), Tag::Compound(data));
    let bytes = nbt::write_named(&NamedTag { name: key(""), tag: Tag::Compound(root) }, Limits::default()).map_err(|e| e.to_string())?;
    let packed = Compression::Gzip.encode(&bytes).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("dat_new");
    std::fs::write(&tmp, packed).map_err(|e| e.to_string())?;
    // As vanilla does: the old one is kept until the new one is whole.
    let _ = std::fs::rename(path, path.with_extension("dat_old"));
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// AbstractContainerMenu.moveItemStackTo: into stacks like it first, then into the first empty
/// slot, in the order given. How many are left.
fn move_to(view: &mut [Option<Stack>], mut stack: Stack, order: impl Iterator<Item = usize> + Clone, items: &[crate::pack::Item]) -> i32 {
    let most = crate::clicks::most(items, &stack);
    for i in order.clone() {
        if stack.count == 0 {
            break;
        }
        if let Some(s) = &mut view[i]
            && dropped::same(s, &stack)
            && s.count < most
        {
            let n = stack.count.min(most - s.count);
            s.count += n;
            stack.count -= n;
        }
    }
    if stack.count > 0
        && let Some(i) = order.into_iter().find(|&i| view[i].is_none())
    {
        let n = stack.count.min(most);
        view[i] = Some(Stack { count: n, ..stack.clone() });
        stack.count -= n;
    }
    stack.count
}

/// CraftingMenu.quickMoveStack for all but the result: the grid to the inventory; the inventory to
/// the grid, or else between the inventory and the hotbar. Again while some moves.
fn quick_crafting(view: &mut [Option<Stack>], i: usize, items: &[crate::pack::Item]) {
    for _ in 0..4 {
        let Some(stack) = view[i].take() else { return };
        let count = stack.count;
        let left = match i {
            1..10 => move_to(view, stack.clone(), 10..46, items),
            10..46 => {
                let left = move_to(view, stack.clone(), 1..10, items);
                if left < count {
                    left
                } else if i < 37 {
                    move_to(view, stack.clone(), 37..46, items)
                } else {
                    move_to(view, stack.clone(), 10..37, items)
                }
            }
            _ => count,
        };
        view[i] = (left > 0).then(|| Stack { count: left, ..stack });
        if left == 0 || left == count {
            return;
        }
    }
}


/// A container's `Items`, as vanilla saves them (components aren't kept yet).
fn items_tag(items: &[Option<Stack>], names: &[String]) -> Tag {
    let mut list = Vec::new();
    for (slot, stack) in items.iter().enumerate() {
        let Some(stack) = stack else { continue };
        let Some(id) = names.get(stack.item as usize) else { continue };
        let mut t = Compound::new();
        t.insert(key("Slot"), Tag::Byte(slot as i8));
        t.insert(key("id"), Tag::String(key(id)));
        t.insert(key("count"), Tag::Int(stack.count));
        list.push(Tag::Compound(t));
    }
    Tag::List(list)
}

fn items_from(tag: Option<&Tag>, n: usize, ids: &HashMap<String, i32>) -> Vec<Option<Stack>> {
    let mut out = vec![None; n];
    let Some(Tag::List(list)) = tag else { return out };
    for t in list {
        let (Some(Tag::Byte(slot)), Some(Tag::String(id))) = (t.get("Slot"), t.get("id")) else { continue };
        let count = match t.get("count") {
            Some(Tag::Int(c)) => *c,
            Some(Tag::Byte(c)) => i32::from(*c),
            _ => 1,
        };
        if let (Some(&item), Some(place)) = (ids.get(&id.to_string_lossy()), out.get_mut(*slot as u8 as usize)) {
            *place = Some(Stack::new(item, count.clamp(1, 99)));
        }
    }
    out
}
