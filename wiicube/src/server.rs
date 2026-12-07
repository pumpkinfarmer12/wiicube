//! Single player: a server of the console's own, on threads of its own, which the game talks to as
//! it does to any other (the same packets, through memory instead of a socket), as Java's
//! integrated server is. Horizon's world library does the work: its generator makes the land, and
//! its port of vanilla's block rules decides what placing and breaking do.
//!
//! What it needs is in `world/` beside the packs (see `wiicube-prepare/src/world.rs`); each world
//! is a folder in `saves/`, with vanilla's region files.
//!
//! So far: a creative world to walk about in, build and break, saved as it goes. Not yet: other
//! game modes, mobs and items on the ground, block entities (chests keep nothing), random ticks,
//! the other dimensions, commands and chat.

mod chunks;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use horizon_core::geometry::{BlockHit, Direction, Vec3};
use horizon_core::nbt::{self, Compound, JavaString, Limits, NamedTag, Tag};
use horizon_core::position::{BlockPos, ChunkPos};
use horizon_core::random::LegacyRandom;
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
pub fn start(folder: String, me: (String, u128), view: i8, light: Arc<Vec<(u8, u8)>>) -> (Sender<Vec<u8>>, Receiver<Vec<u8>>) {
    let (to_server, inbox) = crate::queue::channel();
    let (outbox, from_server) = crate::queue::channel();
    sys::thread("server")
        .stack_size(1 << 20)
        .spawn(move || {
            sys::place(sys::Core::Workers, 17);
            let _work = sys::work();
            let out = Out(outbox);
            let started = Instant::now();
            let data = match Data::load(light) {
                Ok(data) => data,
                Err(e) => {
                    println!("single player: {e}");
                    out.config(configuration::Clientbound::Disconnect(configuration::Disconnect { reason: Tag::String(JavaString::from(format!("This world can't be opened: {e}").as_str())) }));
                    return;
                }
            };
            println!("single player: world data read in {:.1} s", started.elapsed().as_secs_f32());
            let mut server = match Server::open(data, &folder, me, view) {
                Ok(server) => server,
                Err(e) => {
                    println!("single player: {e}");
                    out.config(configuration::Clientbound::Disconnect(configuration::Disconnect { reason: Tag::String(JavaString::from(format!("This world can't be opened: {e}").as_str())) }));
                    return;
                }
            };
            drop(_work);
            let result = server.run(&inbox, &out);
            let _work = sys::work();
            server.save_all(true);
            println!("single player: stopped ({})", result.err().unwrap_or_else(|| "left".into()));
        })
        .expect("server thread");
    (to_server, from_server)
}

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
    biomes: Vec<String>,
    overworld: i32,
    light: Arc<Vec<(u8, u8)>>,
    air: Vec<bool>,
}

impl Data {
    fn load(light: Arc<Vec<(u8, u8)>>) -> Result<Data, String> {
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
        let items = std::fs::read_to_string(dir.join("items.txt")).map_err(|e| e.to_string())?.lines().map(String::from).collect();
        let air = flags.iter().map(|f| f.0).collect();
        Ok(Data { registry, flags, behaviours, generator, config, items, biomes, overworld, light, air })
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
}

const SLOTS: usize = 46;

struct Server {
    data: Data,
    folder: PathBuf,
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
    fn open(data: Data, folder: &str, me: (String, u128), view: i8) -> Result<Server, String> {
        let folder = saves_folder().join(folder);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let saved = read_level(&folder.join("level.dat"));
        let seed = saved.as_ref().and_then(|d| long(d, "seed")).unwrap_or_else(new_seed);
        let mut player = Player { uuid: me.1, pos: [0.0, 100.0, 0.0], yaw: 0.0, pitch: 0.0, flying: false, sneaking: false, held: 0, slots: vec![None; SLOTS], };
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
        let spawn_column = generator.spawn_position().unwrap_or([0, 0]);
        let biome_ids = Arc::new(data.biomes.iter().enumerate().map(|(i, n)| (n.clone(), i as u8)).collect());
        let (ask, got) = chunks::start(folder.clone(), generator, biome_ids);
        if spawn.is_none() {
            player.pos = [f64::from(spawn_column[0]) + 0.5, f64::MIN, f64::from(spawn_column[1]) + 0.5];
        }
        println!("single player: world {} (seed {seed})", folder.display());
        Ok(Server {
            folder,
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
        loop {
            match inbox.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(body) if body.is_empty() => return Ok(()),
                Ok(body) => {
                    let _work = sys::work();
                    self.heard(&body, out);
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
            self.tick(out);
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
            player_id: 1,
            hardcore: false,
            levels: vec!["minecraft:overworld".into(), "minecraft:the_nether".into(), "minecraft:the_end".into()],
            max_players: 8,
            chunk_radius: self.view,
            simulation_distance: self.view,
            reduced_debug_info: false,
            show_death_screen: true,
            limited_crafting: false,
            spawn: play::SpawnInfo {
                dimension_type: self.data.overworld,
                dimension: "minecraft:overworld".into(),
                seed: hashed_seed(self.seed),
                game_type: 1,
                previous_game_type: None,
                debug: false,
                flat: false,
                last_death: None,
                portal_cooldown: 0,
                sea_level: 63,
            },
            online_mode: false,
            enforces_secure_chat: false,
        }));
        // Abilities.pack: invulnerable, flying, may fly, instabuild.
        out.play(play::Clientbound::PlayerAbilities(play::PlayerAbilities { flags: 1 | if self.player.flying { 2 } else { 0 } | 4 | 8, flying_speed: 0.05, walking_speed: 0.1 }));
        out.play(play::Clientbound::SetHeldSlot(play::SetHeldSlot { slot: self.player.held as i32 }));
        out.play(play::Clientbound::ContainerSetContent(play::ContainerSetContent { container: 0, state: 0, items: self.player.slots.clone(), carried: None }));
        out.play(play::Clientbound::SetTime(play::SetTime { game_time: self.time, clocks: Vec::new() }));
        // LEVEL_CHUNKS_LOAD_START: "Loading terrain" until the chunk the player is in comes.
        out.play(play::Clientbound::GameEvent(play::GameEvent { event: 13, param: 0.0 }));
        self.joined = true;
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
                Got::Failed(e) => println!("single player: {e}"),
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
            self.tell_changes(&changed, out);
        }
        self.send_chunks(out);
        if self.time % 20 == 0 {
            out.play(play::Clientbound::SetTime(play::SetTime { game_time: self.time, clocks: Vec::new() }));
        }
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
        let wire = chunks::Wire { flags: &self.data.flags, light: &self.data.light, block_bits: bits(self.data.registry.len()), biome_bits: bits(self.data.biomes.len()) };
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
            S::MovePlayerPos(p) => self.moved(Some([p.x, p.y, p.z]), None),
            S::MovePlayerPosRot(p) => self.moved(Some([p.x, p.y, p.z]), Some((p.yaw, p.pitch))),
            S::MovePlayerRot(p) => self.moved(None, Some((p.yaw, p.pitch))),
            S::ChunkBatchReceived(_) => self.batch_out = false,
            S::ClientInformation(p) => self.view = i32::from(p.view_distance).clamp(2, 12),
            S::PlayerInput(p) => self.player.sneaking = p.flags & 32 != 0,
            S::PlayerAbilities(p) => self.player.flying = p.flags & 2 != 0,
            S::SetCarriedItem(p) => {
                if (0..9).contains(&p.slot) {
                    self.player.held = p.slot as usize;
                }
            }
            S::SetCreativeModeSlot(p) => {
                if let Some(slot) = self.player.slots.get_mut(p.slot as usize) {
                    *slot = p.item.filter(|s| s.count > 0);
                }
            }
            S::PickItemFromBlock(p) => self.pick(p, out),
            S::PlayerAction(p) => self.action(p, out),
            S::UseItemOn(p) => self.use_on(p, out),
            _ => {}
        }
    }

    fn moved(&mut self, pos: Option<[f64; 3]>, look: Option<(f32, f32)>) {
        // Until the client has gone where it was sent, where it says it is counts for nothing.
        if self.teleport.is_some() {
            return;
        }
        if let Some(pos) = pos
            && pos.iter().all(|v| v.is_finite() && v.abs() < 3.0e7)
        {
            self.player.pos = pos;
        }
        if let Some((yaw, pitch)) = look {
            (self.player.yaw, self.player.pitch) = (yaw, pitch);
        }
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

    /// ServerGamePacketListenerImpl.handlePlayerAction, for creative: a block breaks at once.
    fn action(&mut self, p: play::PlayerAction, out: &Out) {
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
            changed.push(pos);
        }
        self.tell_changes(&changed, out);
        out.play(play::Clientbound::BlockChangedAck(play::BlockChangedAck { sequence: p.sequence }));
    }

    /// ServerPlayerGameMode.useItemOn: the block first unless sneaking with something in hand,
    /// then the item.
    fn use_on(&mut self, p: play::UseItemOn, out: &Out) {
        let pos = BlockPos::new(p.pos[0], p.pos[1], p.pos[2]);
        let face = [Direction::Down, Direction::Up, Direction::North, Direction::South, Direction::West, Direction::East][p.face.clamp(0, 5) as usize];
        let hit = Vec3 { x: f64::from(p.pos[0]) + f64::from(p.cursor[0]), y: f64::from(p.pos[1]) + f64::from(p.cursor[1]), z: f64::from(p.pos[2]) + f64::from(p.cursor[2]) };
        let item = if p.hand == 0 { self.held_item().map(String::from) } else { None };
        let mut changed = Vec::new();
        {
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
                b.place_block(&mut level, &mut self.ticks, &ctx);
            }
        }
        // What the client guessed is set right either way.
        changed.push(pos);
        let n = face.normal();
        changed.push(BlockPos::new(pos.x + n[0], pos.y + n[1], pos.z + n[2]));
        self.tell_changes(&changed, out);
        out.play(play::Clientbound::BlockChangedAck(play::BlockChangedAck { sequence: p.sequence }));
    }

    fn tell_changes(&mut self, changed: &[BlockPos], out: &Out) {
        let mut told = HashSet::new();
        for pos in changed {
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
            println!("single player: saving level.dat: {e}");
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

/// The world as Horizon's block rules see it.
struct Level<'a> {
    chunks: &'a mut HashMap<(i32, i32), Column>,
    random: &'a mut LegacyRandom,
    time: i64,
    changed: &'a mut Vec<BlockPos>,
}

impl level::BlockEntityNeighbors for Level<'_> {}

impl LevelAccess for Level<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockStateId {
        self.chunks.get(&(pos.x >> 4, pos.z >> 4)).map_or(BlockStateId(0), |c| c.get(pos.x & 15, pos.y, pos.z & 15))
    }
    fn set_raw(&mut self, pos: BlockPos, state: BlockStateId) -> Option<BlockStateId> {
        let old = self.chunks.get_mut(&(pos.x >> 4, pos.z >> 4))?.set(pos.x & 15, pos.y, pos.z & 15, state)?;
        self.changed.push(pos);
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
    player.insert(key("playerGameType"), Tag::Int(1));
    player.insert(key("SelectedItemSlot"), Tag::Int(s.player.held as i32));
    let mut abilities = Compound::new();
    for (name, on) in [("flying", s.player.flying), ("mayfly", true), ("instabuild", true), ("invulnerable", true), ("mayBuild", true)] {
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
    data.insert(key("GameType"), Tag::Int(1));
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
