//! The connection to the server, on its own thread: joins (as the Microsoft account if somebody is
//! signed in), answers what a
//! client must answer, and passes chunks and block changes to the mesher.
//!
//! It says it is `wiicube` (minecraft:brand).
//!
//! What a chunk means depends on the server: the world's height comes from the dimension type the
//! player is in (registry data during configuration, then Login and Respawn), and the biome
//! palette's width from how many biomes the server has (datapacks add some).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use horizon_core::nbt::Tag;
use horizon_protocol::PROTOCOL_VERSION;
use horizon_protocol::buf::Writer;
use horizon_protocol::connection::{ConnReader, ConnWriter, Connection};
use horizon_protocol::crypto;
use horizon_protocol::rsa::RsaPublicKey;
use horizon_protocol::ids;
use horizon_protocol::packets::{
    Empty, configuration,
    handshake::{self, Intention},
    login::{self, ServerHello},
    play,
};

use crate::entities::{self, Entities};
use crate::pack::{Biome, Dimension};
use crate::queue::Sender;
use crate::sys;
use crate::talk::{self, Word};
use crate::account;
use crate::mesher::ToMesher;
use crate::world::{BiomeColors, Column, Layout};

/// When something was last heard from the server ([`sys::seconds`]). The system can't give up on a
/// silent connection by itself, so the render loop watches this.
pub static HEARD: AtomicU32 = AtomicU32::new(0);

pub const BRAND: &str = "wiicube";
/// Chunks a tick the server may send: a fixed rate the console's mesher keeps up with (vanilla
/// measures how long its batches take instead).
const CHUNKS_PER_TICK: f32 = 9.0;

/// What the connection is up to. Only in play may the game send what it likes: the same numbers mean
/// other things while configuring, and a server (or a proxy in front) hangs up on them.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    Configuring,
    /// Configured; the level is still to come.
    Entering,
    Playing,
}

/// Where packets go: a server over the network, or single player's own (`server.rs`), which gets
/// the same bytes through memory.
pub enum Wire {
    Net(ConnWriter),
    Local(Sender<Vec<u8>>),
}

impl Wire {
    fn send(&mut self, body: &[u8]) -> Result<(), String> {
        match self {
            Wire::Net(w) => w.send(body).map_err(err),
            Wire::Local(to) => to.send(body.to_vec()).map_err(|_| "closed".to_string()),
        }
    }

    fn shutdown(&self) {
        match self {
            Wire::Net(w) => w.shutdown(),
            // Nothing: the built-in server saves the world and stops.
            Wire::Local(to) => {
                let _ = to.send(Vec::new());
            }
        }
    }
}

/// Where packets come from.
enum Tap {
    Net(ConnReader),
    Local(crate::queue::Receiver<Vec<u8>>),
}

impl Tap {
    fn recv(&mut self) -> Result<(i32, Vec<u8>), String> {
        match self {
            Tap::Net(r) => r.recv().map_err(err),
            Tap::Local(from) => {
                let body = from.recv().map_err(|_| "closed".to_string())?;
                let mut r = horizon_protocol::buf::Reader::new(&body);
                let id = r.varint().map_err(err)?;
                Ok((id, r.rest().to_vec()))
            }
        }
    }
}

/// The sending half of the connection.
pub struct Line {
    writer: Wire,
    stage: Stage,
}

impl Line {
    pub fn shutdown(&self) {
        self.writer.shutdown();
    }
}

/// The sending half, for the render loop (movement, block actions).
pub type Outbox = Arc<Mutex<Line>>;

/// Sends one packet, if the game may; a failure means the connection is closing, which the network
/// thread reports.
pub fn send(outbox: &Outbox, packet: &play::Serverbound) {
    if let Ok(mut l) = outbox.lock()
        && l.stage == Stage::Playing
    {
        let _ = l.writer.send(&packet.encode());
    }
}

/// A dialog's answer: these go while configuring too.
pub fn answer(outbox: &Outbox, id: String, payload: Option<Tag>) {
    let Ok(mut l) = outbox.lock() else { return };
    let click = configuration::CustomClickAction { id, payload };
    let body = match l.stage {
        Stage::Configuring => configuration::Serverbound::CustomClickAction(click).encode(),
        _ => play::Serverbound::CustomClickAction(click).encode(),
    };
    let _ = l.writer.send(&body);
}

/// What outlives a connection when a server hands the player on to another: what it asked to keep,
/// and where to go next.
#[derive(Default)]
struct Session {
    cookies: HashMap<String, Vec<u8>>,
    next: Option<(String, u16)>,
}

impl Session {
    fn cookie(&self, key: String) -> configuration::CookieResponse {
        configuration::CookieResponse { payload: self.cookies.get(&key).cloned(), key }
    }

    fn keep(&mut self, p: configuration::StoreCookie) {
        // ClientCommonPacketListenerImpl keeps no more than 5 KiB of each.
        if p.payload.len() <= 5120 && self.cookies.len() < 64 {
            self.cookies.insert(p.key, p.payload);
        }
    }

    /// The connection is over, and another follows.
    fn go(&mut self, p: configuration::Transfer) -> String {
        self.next = u16::try_from(p.port).ok().map(|port| (p.host, port));
        "sent on to another server".into()
    }
}

pub enum FromNet {
    Status(String),
    /// There is a connection: what hangs it up and answers it.
    Linked(Outbox),
    /// The server (or the proxy before it) changes everything: the level is gone until the next.
    Reconfiguring,
    /// What configuration said about dialogs and links.
    Dialogs(Box<Dialogs>),
    /// Show a dialog, or take it away.
    Dialog(Option<Tag>),
    /// Something the game itself handles: slots and screens, health, experience, chat.
    Packet(Box<play::Clientbound>),
    /// What can be commanded here, and what the server says a command can go on with.
    Commands(Arc<play::Commands>),
    Suggestions(Vec<u8>),
    /// How each kind of message is shown (minecraft:chat_type).
    ChatTypes(Vec<(String, Option<Tag>)>),
    /// In play: where to send, who the player is to this server, their entity id and game mode.
    /// `hardcore`: one life; `asks`: whether one is asked before living again.
    Joined { outbox: Outbox, talk: Sender<Word>, me: (String, u128), entity_id: i32, game_mode: i32, hardcore: bool, asks: bool, online: bool },
    /// The server moved the player (feet), with yaw and pitch in degrees, and set its velocity
    /// (`delta`); `relatives` says which of them add to the player's own. The game accepts it
    /// (`id`) from its tick, as vanilla's client does: answered at once, the acceptance reaches the
    /// server inside the tick that sent it, fails its movement check against a position not yet
    /// reset, and the server teleports again, round and round.
    Teleport { id: i32, pos: [f64; 3], yaw: f32, pitch: f32, delta: [f64; 3], relatives: i32 },
    GameMode(i32),
    /// A game event and its number: rain starts (1), stops (2), how hard (7), thunder (8).
    Event(u8, f32),
    /// What blocks say about themselves: a whole new chunk's, or one's.
    Blocks(Option<(i32, i32)>, Vec<([i32; 3], Tag)>),
    /// The server's biomes, as places in the pack's list, and the names of its enchantments, kinds of
    /// damage and records.
    Registries(Vec<Option<usize>>, [Vec<String>; 3]),
    /// Flags (invulnerable 1, flying 2, may fly 4, instant build 8), fly and walk speeds.
    Abilities { flags: i8, fly_speed: f32, walk_speed: f32 },
    /// The hotbar slot the server selected.
    HeldSlot(i32),
    /// The player is in a new level: its name (like minecraft:overworld), its type's (servers may
    /// have many levels of one type), and its lowest block.
    Level { name: String, kind: String, min_y: i32, flat: bool },
    /// How far the server sends the world, in chunks.
    Radius(i32),
    /// The world clock: ticks so far and how many pass a tick (0 when the daylight cycle is off).
    Time { ticks: i64, rate: f32 },
    /// The connection is over, with why.
    Ended(String),
}

/// Whether what a block says is something we draw.
fn speaks(tag: &Tag) -> bool {
    ["front_text", "patterns", "profile"].iter().any(|k| tag.get(k).is_some())
}

/// The server's dialogs in order, with what their tags hold, and its links.
#[derive(Clone, Default)]
pub struct Dialogs {
    pub list: Vec<(String, Option<Tag>)>,
    pub tags: HashMap<String, Vec<i32>>,
    pub links: Vec<configuration::ServerLink>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The connection once logged in: this thread reads, the render loop writes too.
struct Split {
    reader: Tap,
    writer: Outbox,
    at_work: Option<sys::Work>,
}

impl Split {
    fn recv(&mut self) -> Result<(i32, Vec<u8>), String> {
        // Nothing is done with it while the system has the console.
        self.at_work = None;
        let got = self.reader.recv();
        self.at_work = Some(sys::work());
        HEARD.store(sys::seconds(), Ordering::Relaxed);
        got
    }

    /// Sends what the connection itself has to say, whatever the stage.
    fn send(&mut self, body: &[u8]) -> Result<(), String> {
        self.writer.lock().map_err(err)?.writer.send(body).map_err(err)
    }

    /// Sends something and goes on to another stage, with nothing of the game's in between.
    fn turn(&mut self, body: &[u8], stage: Stage) -> Result<(), String> {
        let mut l = self.writer.lock().map_err(err)?;
        l.writer.send(body).map_err(err)?;
        l.stage = stage;
        Ok(())
    }
}

/// What the block pack knows of vanilla's registries, for entries the server leaves out.
pub struct Known {
    pub biomes: Vec<Biome>,
    pub dimensions: Vec<Dimension>,
    /// The width of the global block-state palette.
    pub block_bits: u8,
}

/// A dimension type: its layout and ambient light.
#[derive(Clone, Copy)]
struct DimensionType {
    layout: Layout,
    ambient_light: f32,
}

/// What configuration told us that chunks depend on.
#[derive(Default)]
struct Registries {
    /// minecraft:dimension_type in registry order: names, and the type when the server sent its
    /// data (it leaves it out for entries of packs both sides know).
    dimensions: Vec<(String, Option<DimensionType>)>,
    /// minecraft:worldgen/biome in registry order.
    biomes: Vec<String>,
    /// minecraft:world_clock in registry order (SetTime's clocks are ids into it).
    clocks: Vec<String>,
    enchantments: Vec<String>,
    /// What it says of those that aren't the game's own.
    own_enchantments: Vec<Option<(Tag, i32)>>,
    dialogs: Dialogs,
    chat_types: Vec<(String, Option<Tag>)>,
    /// Other registries' names in the server's order: mobs' variants, paintings.
    others: std::collections::HashMap<String, Vec<String>>,
}

impl Registries {
    fn biome_bits(&self) -> u8 {
        // The global palette is as wide as the registry needs (ceil(log2(n))); vanilla's 65 → 7.
        let n = if self.biomes.is_empty() { 65 } else { self.biomes.len() };
        (usize::BITS - (n.max(2) - 1).leading_zeros()) as u8
    }

    /// A dimension type by registry id: the server's data, else vanilla's from the pack.
    fn dimension(&self, dimension_type: i32, known: &Known) -> (String, DimensionType) {
        let overworld = DimensionType { layout: Layout::OVERWORLD, ambient_light: 0.0 };
        let Some((name, data)) = self.dimensions.get(dimension_type as usize) else {
            return ("minecraft:overworld".into(), overworld);
        };
        let vanilla = known.dimensions.iter().find(|d| &d.name == name).map(|d| DimensionType {
            layout: Layout { min_y: d.min_y, sections: (d.height / 16).max(1) as usize, has_sky_light: d.has_sky_light },
            ambient_light: d.ambient_light,
        });
        (name.clone(), data.or(vanilla).unwrap_or(overworld))
    }

    /// Tells the entities what the server's numbers for their variants mean.
    fn order(&self, entities: &Entities) {
        let Ok(mut around) = entities.lock() else { return };
        let known = around.registries.clone();
        for r in known.iter() {
            let list = self.others.get(&r.name).into_iter().flatten();
            let ours = list.map(|n| r.list.iter().position(|o| n.strip_prefix("minecraft:") == Some(o)).unwrap_or(0) as u8).collect();
            around.orders.insert(r.name.clone(), ours);
        }
        let list = |n| if n == "minecraft:enchantment" { self.enchantments.clone() } else { self.others.get(n).cloned().unwrap_or_default() };
        crate::look::names(crate::look::REGISTRIES.map(list), self.own_enchantments.clone());
        around.paintings = self.others.get("minecraft:painting_variant").cloned().unwrap_or_default();
    }

    /// What the rest of the game wants to know of them.
    fn tell(&self, known: &Known) -> FromNet {
        let biomes = self.biomes.iter().map(|n| known.biomes.iter().position(|b| &b.name == n)).collect();
        let list = |n: &str| self.others.get(n).cloned().unwrap_or_default();
        FromNet::Registries(biomes, [self.enchantments.clone(), list("minecraft:damage_type"), list("minecraft:jukebox_song")])
    }

    /// The colours of each biome in the server's registry, by name from the pack (plains for a
    /// biome it doesn't know, like a datapack's).
    fn biome_colors(&self, known: &Known) -> Vec<BiomeColors> {
        self.biomes
            .iter()
            .map(|name| {
                let b = known.biomes.iter().find(|b| &b.name == name).or_else(|| known.biomes.iter().find(|b| b.name == "minecraft:plains"));
                b.map_or([[0x91, 0xBD, 0x59], [0x77, 0xAB, 0x2F], [0x3F, 0x76, 0xE4]], |b| [b.grass, b.foliage, b.water])
            })
            .collect()
    }
}

fn int(tag: &Tag, key: &str) -> Option<i32> {
    match tag.get(key)? {
        Tag::Int(v) => Some(*v),
        _ => None,
    }
}

fn float(tag: &Tag, key: &str) -> Option<f32> {
    match tag.get(key)? {
        Tag::Float(bits) => Some(f32::from_bits(*bits)),
        Tag::Double(bits) => Some(f64::from_bits(*bits) as f32),
        _ => None,
    }
}

fn boolean(tag: &Tag, key: &str) -> Option<bool> {
    match tag.get(key)? {
        Tag::Byte(v) => Some(*v != 0),
        _ => None,
    }
}

fn read_registry(r: &mut Registries, p: &configuration::RegistryData) {
    match p.registry.as_str() {
        "minecraft:dimension_type" => {
            r.dimensions = p
                .entries
                .iter()
                .map(|e| {
                    let data = e.data.as_ref().and_then(|d| {
                        let (min_y, height) = (int(d, "min_y")?, int(d, "height")?);
                        let has_sky_light = boolean(d, "has_skylight").unwrap_or(true);
                        Some(DimensionType {
                            layout: Layout { min_y, sections: (height / 16).max(1) as usize, has_sky_light },
                            ambient_light: float(d, "ambient_light").unwrap_or(0.0),
                        })
                    });
                    (e.id.clone(), data)
                })
                .collect();
        }
        "minecraft:worldgen/biome" => r.biomes = p.entries.iter().map(|e| e.id.clone()).collect(),
        "minecraft:enchantment" => {
            r.enchantments = p.entries.iter().map(|e| e.id.clone()).collect();
            r.own_enchantments = p.entries.iter().map(|e| e.data.as_ref().and_then(|d| Some((d.get("description")?.clone(), int(d, "max_level")?)))).collect();
        }
        "minecraft:dialog" => r.dialogs.list = p.entries.iter().map(|e| (e.id.clone(), e.data.clone())).collect(),
        "minecraft:chat_type" => r.chat_types = p.entries.iter().map(|e| (e.id.clone(), e.data.clone())).collect(),
        "minecraft:world_clock" => r.clocks = p.entries.iter().map(|e| e.id.clone()).collect(),
        n if n.ends_with("_variant") || matches!(n, "minecraft:damage_type" | "minecraft:jukebox_song" | "minecraft:trim_material" | "minecraft:trim_pattern" | "minecraft:banner_pattern" | "minecraft:instrument") => {
            r.others.insert(n.into(), p.entries.iter().map(|e| e.id.clone()).collect());
        }
        _ => {}
    }
}

/// Logs in, and says who the player is to this server.
fn login(c: &mut Connection, host: &str, port: u16, session: &Session, handed_on: bool) -> Result<(String, u128), String> {
    let (name, uuid) = account::player()?;
    c.send(
        &handshake::Serverbound::Intention(Intention {
            protocol: PROTOCOL_VERSION,
            host: host.into(),
            port,
            intent: if handed_on { handshake::TRANSFER } else { handshake::LOGIN },
        })
        .encode(),
    )
    .map_err(err)?;
    c.send(&login::Serverbound::Hello(ServerHello { name, uuid }).encode())
        .map_err(err)?;
    loop {
        let (id, body) = c.recv().map_err(err)?;
        match login::Clientbound::decode(id, &body).map_err(err)? {
            login::Clientbound::Compression(p) => c.set_compression(p.threshold),
            login::Clientbound::LoginFinished(p) => {
                c.send(&login::Serverbound::LoginAcknowledged(Empty).encode()).map_err(err)?;
                return Ok((p.profile.name, p.profile.uuid));
            }
            login::Clientbound::Disconnect(p) => {
                let reason = serde_json::from_str(&p.reason_json).map(|v| crate::text::rich(&crate::menu::tag(&v), &Default::default()));
                return Err(reason.unwrap_or(p.reason_json));
            }
            // ClientHandshakePacketListenerImpl.handleHello.
            login::Clientbound::Hello(p) => {
                let key = RsaPublicKey::from_der(&p.public_key).map_err(err)?;
                let secret = crypto::generate_secret().map_err(err)?;
                if p.should_authenticate {
                    account::join(&crypto::server_hash(&p.server_id, &secret, &p.public_key)).map_err(|e| format!("Failed to log in: {e}"))?;
                }
                let answer = login::Key { key: key.encrypt(&secret).map_err(err)?, challenge: key.encrypt(&p.challenge).map_err(err)? };
                c.send(&login::Serverbound::Key(answer).encode()).map_err(err)?;
                c.enable_encryption(&secret);
            }
            login::Clientbound::CustomQuery(p) => c
                .send(
                    &login::Serverbound::CustomQueryAnswer(login::CustomQueryAnswer {
                        transaction: p.transaction,
                        payload: None,
                    })
                    .encode(),
                )
                .map_err(err)?,
            login::Clientbound::CookieRequest(p) => c
                .send(&login::Serverbound::CookieResponse(login::CookieResponse { payload: session.cookies.get(&p.key).cloned(), key: p.key }).encode())
                .map_err(err)?,
            login::Clientbound::Unknown(..) => {}
        }
    }
}

/// What the console is asked to wear: it says it does, for what a server wants worn is mostly looks,
/// and one that insists lets nobody in without.
fn packs(id: u128) -> [configuration::ResourcePackResponse; 3] {
    // Accepted, downloaded, loaded.
    [3, 4, 0].map(|action| configuration::ResourcePackResponse { id, action })
}

/// Tells the server about the player's console, once a connection as Java does.
fn introduce(c: &mut Split, view_distance: i8) -> Result<(), String> {
    c.send(&configuration::Serverbound::ClientInformation(configuration::ClientInformation::new(view_distance)).encode())
        .map_err(err)?;
    let mut w = Writer::new();
    w.string(BRAND);
    c.send(
        &configuration::Serverbound::CustomPayload(configuration::CustomPayload {
            channel: "minecraft:brand".into(),
            data: w.data,
        })
        .encode(),
    )
}

/// The configuration phase, after login and whenever the server sends the client back to it.
fn configure(c: &mut Split, registries: &mut Registries, session: &mut Session, status: &Sender<FromNet>) -> Result<(), String> {
    use ids::configuration::clientbound as cb;
    loop {
        let (id, body) = c.recv()?;
        if !matches!(
            id,
            cb::REGISTRY_DATA
                | cb::UPDATE_TAGS
                | cb::RESOURCE_PACK_PUSH
                | cb::STORE_COOKIE
                | cb::TRANSFER
                | cb::SERVER_LINKS
                | cb::SHOW_DIALOG
                | cb::CLEAR_DIALOG
                | cb::SELECT_KNOWN_PACKS
                | cb::KEEP_ALIVE
                | cb::PING
                | cb::CODE_OF_CONDUCT
                | cb::COOKIE_REQUEST
                | cb::DISCONNECT
                | cb::FINISH_CONFIGURATION
        ) {
            continue;
        }
        let reply = match configuration::Clientbound::decode(id, &body).map_err(err)? {
            configuration::Clientbound::RegistryData(p) => {
                read_registry(registries, &p);
                continue;
            }
            configuration::Clientbound::UpdateTags(p) => {
                for r in p.registries.iter().filter(|r| r.registry == "minecraft:dialog") {
                    registries.dialogs.tags = r.tags.iter().map(|t| (t.name.clone(), t.ids.clone())).collect();
                }
                let _ = status.send(FromNet::Packet(Box::new(play::Clientbound::UpdateTags(p))));
                continue;
            }
            configuration::Clientbound::ServerLinks(p) => {
                registries.dialogs.links = p.links;
                continue;
            }
            configuration::Clientbound::ShowDialog(p) => {
                let _ = status.send(FromNet::Dialogs(Box::new(registries.dialogs.clone())));
                let _ = status.send(FromNet::Dialog(Some(p.dialog)));
                continue;
            }
            configuration::Clientbound::ClearDialog(_) => {
                let _ = status.send(FromNet::Dialog(None));
                continue;
            }
            configuration::Clientbound::StoreCookie(p) => {
                session.keep(p);
                continue;
            }
            configuration::Clientbound::Transfer(p) => return Err(session.go(p)),
            configuration::Clientbound::ResourcePackPush(p) => {
                for r in packs(p.id) {
                    c.send(&configuration::Serverbound::ResourcePack(r).encode())?;
                }
                continue;
            }
            // Only what both have: an entry of a pack we don't know would come without its data.
            configuration::Clientbound::SelectKnownPacks(mut p) => {
                p.packs.retain(|k| k.namespace == "minecraft");
                configuration::Serverbound::SelectKnownPacks(p)
            }
            configuration::Clientbound::KeepAlive(p) => configuration::Serverbound::KeepAlive(p),
            configuration::Clientbound::Ping(p) => configuration::Serverbound::Pong(p),
            configuration::Clientbound::CodeOfConduct(_) => configuration::Serverbound::AcceptCodeOfConduct(Empty),
            configuration::Clientbound::CookieRequest(p) => {
                configuration::Serverbound::CookieResponse(session.cookie(p.key))
            }
            configuration::Clientbound::Disconnect(p) => return Err(reason(&p.reason)),
            configuration::Clientbound::FinishConfiguration(_) => {
                return c.turn(&configuration::Serverbound::FinishConfiguration(Empty).encode(), Stage::Entering);
            }
            _ => continue,
        };
        c.send(&reply.encode()).map_err(err)?;
    }
}

/// Why a server hung up, with its colours.
fn reason(tag: &Tag) -> String {
    let text = crate::text::rich(tag, &Default::default());
    if crate::ui::bare(&text).trim().is_empty() { "Disconnected".into() } else { text }
}

/// Where to play.
pub enum Target {
    Server(String, u16),
    /// Single player: a world's folder, what the server needs from the game's data, and whether
    /// it is played in creative.
    World(String, Arc<crate::server::Given>, bool),
}

/// Plays until the connection ends; the reason goes to `status`.
#[allow(clippy::too_many_arguments)]
pub fn run(
    target: Target,
    view_distance: i8,
    known: Arc<Known>,
    entities: Entities,
    status: Sender<FromNet>,
    mesher: Sender<ToMesher>,
) {
    sys::place(sys::Core::Workers, 17);
    let mut session = Session::default();
    let (mut host, mut port, world) = match target {
        Target::Server(host, port) => (host, port, None),
        Target::World(folder, given, creative) => (String::new(), 0, Some((folder, given, creative))),
    };
    let mut hops = 0;
    let result = loop {
        let result = (|| {
            let (me, reader, writer) = match &world {
                Some((folder, given, creative)) => {
                    let me = account::player()?;
                    let (to, from) = crate::server::start(folder.clone(), me.clone(), view_distance, given.clone(), *creative);
                    (me, Tap::Local(from), Wire::Local(to))
                }
                None => {
                    let _ = status.send(FromNet::Status(if crate::DEMO { format!("connecting to {host}:{port}") } else { "connecting".into() }));
                    let mut c = Connection::connect(&host, port, Duration::from_secs(10)).map_err(|e| {
                        let _ = status.send(FromNet::Status(format!("no connection: {e}")));
                        "Can't connect to the server".to_string()
                    })?;
                    let me = login(&mut c, &host, port, &session, hops > 0)?;
                    let _ = status.send(FromNet::Status(if crate::DEMO { format!("logged in as {}", me.0) } else { "logged in".into() }));
                    let (reader, writer) = c.split();
                    (me, Tap::Net(reader), Wire::Net(writer))
                }
            };
            let mut link = Split { reader, writer: Arc::new(Mutex::new(Line { writer, stage: Stage::Configuring })), at_work: None };
            HEARD.store(sys::seconds(), Ordering::Relaxed);
            if status.send(FromNet::Linked(link.writer.clone())).is_err() {
                return Err("given up".into());
            }
            introduce(&mut link, view_distance)?;
            play(&mut link, &me, &known, &entities, &status, &mesher, &mut session)
        })();
        // A server may hand the player on to another, and that one too, but not for ever.
        match session.next.take() {
            Some(next) if hops < 8 => {
                (host, port) = next;
                hops += 1;
                let _ = status.send(FromNet::Reconfiguring);
            }
            _ => break result,
        }
    };
    let _ = status.send(FromNet::Ended(match result {
        Ok(()) => "closed".into(),
        Err(e) => e,
    }));
}

/// Configures, and tells everybody what came of it.
fn settle(c: &mut Split, known: &Known, entities: &Entities, status: &Sender<FromNet>, mesher: &Sender<ToMesher>, session: &mut Session) -> Result<Registries, String> {
    let mut registries = Registries::default();
    configure(c, &mut registries, session, status)?;
    let _ = mesher.send(ToMesher::Biomes(Arc::new(registries.biome_colors(known))));
    let _ = status.send(registries.tell(known));
    let _ = status.send(FromNet::Dialogs(Box::new(registries.dialogs.clone())));
    let _ = status.send(FromNet::ChatTypes(std::mem::take(&mut registries.chat_types)));
    registries.order(entities);
    Ok(registries)
}

#[allow(clippy::too_many_arguments)]
fn play(c: &mut Split, who: &(String, u128), known: &Known, entities: &Entities, status: &Sender<FromNet>, mesher: &Sender<ToMesher>, session: &mut Session) -> Result<(), String> {
    use ids::play::clientbound as cb;
    let mut registries = settle(c, known, entities, status, mesher, session)?;
    let mut layout = Layout::OVERWORLD;
    let (mut chunks, mut bytes, mut decode_time) = (0u64, 0u64, Duration::ZERO);
    let (mut light_updates, mut light_failed) = (0u64, 0u64);
    let mut report = Instant::now();
    // What the network thread does besides waiting, for the log.
    let mut handled = Duration::ZERO;
    // The server's game time when the report began and as last heard, for how many ticks a second it
    // makes; and a ping on its way (ServerboundPingRequestPacket, which Java's debug chart sends too: the
    // server answers it at once, so the time back is the network's and what waits ahead of it here).
    let (mut game_time, mut pinged, mut pings) = (None::<((Instant, i64), (Instant, i64))>, None::<Instant>, Vec::new());
    let counters = match &c.reader {
        Tap::Net(r) => Some(r.counters.clone()),
        Tap::Local(_) => None,
    };
    // The player's own entity.
    let mut me = 0;
    // Who counts the messages.
    let mut talk: Option<Sender<Word>> = None;
    loop {
        let (id, body) = c.recv()?;
        let handling = Instant::now();
        let reply = match id {
            cb::PONG_RESPONSE => {
                if let Some(sent) = pinged.take() {
                    pings.push(sent.elapsed());
                }
                None
            }
            cb::KEEP_ALIVE | cb::PING => match play::Clientbound::decode(id, &body).map_err(err)? {
                play::Clientbound::KeepAlive(p) => Some(play::Serverbound::KeepAlive(p)),
                play::Clientbound::Ping(p) => Some(play::Serverbound::Pong(p)),
                _ => None,
            },
            cb::CHUNK_BATCH_FINISHED => {
                Some(play::Serverbound::ChunkBatchReceived(play::ChunkBatchReceived { chunks_per_tick: CHUNKS_PER_TICK }))
            }
            // A new level (joining, respawning, changing dimension): its height, and no old chunks.
            cb::LOGIN | cb::RESPAWN => {
                let spawn = match play::Clientbound::decode(id, &body).map_err(err)? {
                    play::Clientbound::Login(p) => {
                        me = p.player_id;
                        c.writer.lock().map_err(err)?.stage = Stage::Playing;
                        // Messages are signed with the account's keys, so only where the player is it.
                        let mine = p.online_mode && account::me().is_some_and(|m| m.1 == who.1);
                        let words = talk::start(c.writer.clone(), mine);
                        talk = Some(words.clone());
                        let _ = status.send(FromNet::Joined {
                            outbox: c.writer.clone(),
                            talk: words,
                            me: who.clone(),
                            entity_id: p.player_id,
                            game_mode: p.spawn.game_type,
                            hardcore: p.hardcore,
                            asks: p.show_death_screen,
                            online: p.online_mode,
                        });
                        let _ = status.send(FromNet::Radius(p.chunk_radius));
                        Some(p.spawn)
                    }
                    play::Clientbound::Respawn(p) => {
                        let _ = status.send(FromNet::GameMode(p.spawn.game_type));
                        Some(p.spawn)
                    }
                    _ => None,
                };
                if let Some(spawn) = spawn {
                    let (type_name, dimension) = registries.dimension(spawn.dimension_type, known);
                    layout = dimension.layout;
                    let _ = status.send(FromNet::Status(format!(
                        "in {} ({type_name}: y {} to {}, sky light {}, ambient {}, {} biome bits)",
                        spawn.dimension,
                        layout.min_y,
                        layout.min_y + layout.sections as i32 * 16,
                        layout.has_sky_light,
                        dimension.ambient_light,
                        registries.biome_bits()
                    )));
                    if let Ok(mut around) = entities.lock() {
                        around.clear();
                    }
                    crate::mesh::NETHER.store(type_name.ends_with("the_nether"), std::sync::atomic::Ordering::Relaxed);
                    crate::pictures::level(&spawn.dimension, spawn.last_death.as_ref().map(|p| (p.dimension.clone(), p.pos)));
                    let _ = status.send(FromNet::Level {
                        kind: type_name.clone(),
                        name: spawn.dimension.clone(),
                        min_y: layout.min_y,
                        flat: spawn.flat,
                    });
                    if mesher.send(ToMesher::Reset).is_err() {
                        return Ok(());
                    }
                }
                None
            }
            cb::LEVEL_CHUNK_WITH_LIGHT => {
                let start = Instant::now();
                if let Ok(play::Clientbound::LevelChunkWithLight(p)) = play::Clientbound::decode(id, &body) {
                    match Column::decode(&p.chunk, &p.light, layout, known.block_bits, registries.biome_bits()) {
                        Ok(column) => {
                            if mesher.send(ToMesher::Chunk(p.x, p.z, column)).is_err() {
                                return Ok(());
                            }
                            let says = p.chunk.block_entities.into_iter().filter(|b| speaks(&b.tag)).map(|b| ([p.x * 16 + i32::from(b.packed_xz >> 4 & 15), i32::from(b.y), p.z * 16 + i32::from(b.packed_xz & 15)], b.tag));
                            let _ = status.send(FromNet::Blocks(Some((p.x, p.z)), says.collect()));
                        }
                        Err(e) => {
                            let _ = status.send(FromNet::Status(format!("chunk {} {}: {e}", p.x, p.z)));
                        }
                    }
                }
                chunks += 1;
                bytes += body.len() as u64;
                decode_time += start.elapsed();
                None
            }
            cb::BLOCK_ENTITY_DATA => {
                if let Ok(play::Clientbound::BlockEntityData(p)) = play::Clientbound::decode(id, &body) {
                    let _ = status.send(FromNet::Blocks(None, vec![(p.pos, p.tag)]));
                }
                None
            }
            cb::FORGET_LEVEL_CHUNK => {
                if let Ok(play::Clientbound::ForgetLevelChunk(p)) = play::Clientbound::decode(id, &body) {
                    let _ = mesher.send(ToMesher::Forget(p.pos[0], p.pos[1]));
                }
                None
            }
            cb::ADD_ENTITY
            | cb::MOVE_ENTITY_POS
            | cb::MOVE_ENTITY_POS_ROT
            | cb::MOVE_ENTITY_ROT
            | cb::ROTATE_HEAD
            | cb::ENTITY_POSITION_SYNC
            | cb::SET_ENTITY_DATA
            | cb::DAMAGE_EVENT
            | cb::ENTITY_EVENT
            | cb::SET_EQUIPMENT
            | cb::SWING_ANIMATION
            | cb::ANIMATE
            | cb::TELEPORT_ENTITY
            | cb::TAKE_ITEM_ENTITY
            | cb::REMOVE_ENTITIES
            | cb::SET_PASSENGERS
            | cb::SET_ENTITY_LINK
            | cb::UPDATE_ATTRIBUTES
            | cb::PLAYER_INFO_UPDATE => {
                if let Ok(p) = play::Clientbound::decode(id, &body) {
                    // What is about the player too, or about the list of players, goes both ways.
                    if matches!(&p, play::Clientbound::PlayerInfoUpdate(_) | play::Clientbound::UpdateAttributes(_) | play::Clientbound::SetPassengers(_) | play::Clientbound::Animate(_)) || matches!(&p, play::Clientbound::SetEntityData(d) if d.id == me)
                        || matches!(&p, play::Clientbound::DamageEvent(d) if d.id == me)
                        || matches!(&p, play::Clientbound::EntityEvent(d) if d.id == me)
                    {
                        // (Read again rather than cloned: Cemu's recompiler gets that clone wrong.)
                        if let Ok(p) = play::Clientbound::decode(id, &body) {
                            let _ = status.send(FromNet::Packet(Box::new(p)));
                        }
                    }
                    entities::track(entities, p);
                }
                None
            }
            cb::PLAYER_ABILITIES => {
                if let Ok(play::Clientbound::PlayerAbilities(p)) = play::Clientbound::decode(id, &body) {
                    let _ = status.send(FromNet::Abilities { flags: p.flags, fly_speed: p.flying_speed, walk_speed: p.walking_speed });
                }
                None
            }
            cb::GAME_EVENT => {
                if let Ok(play::Clientbound::GameEvent(p)) = play::Clientbound::decode(id, &body) {
                    let _ = status.send(match p.event {
                        3 => FromNet::GameMode(p.param as i32),
                        e => FromNet::Event(e, p.param),
                    });
                }
                None
            }
            cb::SET_CHUNK_CACHE_RADIUS => {
                if let Ok(play::Clientbound::SetChunkCacheRadius(p)) = play::Clientbound::decode(id, &body) {
                    let _ = status.send(FromNet::Radius(p.distance));
                }
                None
            }
            cb::SET_HELD_SLOT => {
                if let Ok(play::Clientbound::SetHeldSlot(p)) = play::Clientbound::decode(id, &body) {
                    let _ = status.send(FromNet::HeldSlot(p.slot));
                }
                None
            }
            cb::PLAYER_CHAT => {
                if let Ok(play::Clientbound::PlayerChat(mut p)) = play::Clientbound::decode(id, &body) {
                    if let Some(t) = &talk {
                        let _ = t.send(Word::Heard(p.signature.take(), std::mem::take(&mut p.last_seen)));
                    }
                    let _ = status.send(FromNet::Packet(Box::new(play::Clientbound::PlayerChat(p))));
                }
                None
            }
            cb::DELETE_CHAT => {
                if let (Ok(play::Clientbound::DeleteChat(p)), Some(t)) = (play::Clientbound::decode(id, &body), &talk) {
                    let _ = t.send(Word::Deleted(p.signature));
                }
                None
            }
            cb::COMMANDS => {
                if let Ok(play::Clientbound::Commands(tree)) = play::Clientbound::decode(id, &body) {
                    let tree = Arc::new(tree);
                    if let Some(t) = &talk {
                        let _ = t.send(Word::Commands(tree.clone()));
                    }
                    let _ = status.send(FromNet::Commands(tree));
                }
                None
            }
            cb::COMMAND_SUGGESTIONS => {
                let _ = status.send(FromNet::Suggestions(body));
                None
            }
            cb::SET_ENTITY_MOTION
            | cb::WAYPOINT
            | cb::CUSTOM_CHAT_COMPLETIONS
            | cb::PLAYER_ROTATION
            | cb::COOLDOWN
            | cb::STOP_SOUND
            | cb::PLAYER_LOOK_AT
            | cb::SET_HEALTH
            | cb::MOVE_VEHICLE
            | cb::SET_EXPERIENCE
            | cb::CONTAINER_SET_CONTENT
            | cb::CONTAINER_SET_SLOT
            | cb::CONTAINER_SET_DATA
            | cb::CONTAINER_CLOSE
            | cb::OPEN_SCREEN
            | cb::SET_PLAYER_INVENTORY
            | cb::SET_CURSOR_ITEM
            | cb::SYSTEM_CHAT
            | cb::DISGUISED_CHAT
            | cb::UPDATE_MOB_EFFECT
            | cb::REMOVE_MOB_EFFECT
            | cb::SET_ACTION_BAR_TEXT
            | cb::SET_TITLES_ANIMATION
            | cb::SET_TITLE_TEXT
            | cb::SET_SUBTITLE_TEXT
            | cb::CLEAR_TITLES
            | cb::BOSS_EVENT
            | cb::SET_OBJECTIVE
            | cb::SET_DISPLAY_OBJECTIVE
            | cb::SET_SCORE
            | cb::RESET_SCORE
            | cb::SET_PLAYER_TEAM
            | cb::TAB_LIST
            | cb::PLAYER_INFO_REMOVE
            | cb::PLAYER_COMBAT_KILL
            | cb::HURT_ANIMATION
            | cb::BLOCK_EVENT
            | cb::UPDATE_RECIPES
            | cb::MERCHANT_OFFERS
            | cb::MOUNT_SCREEN_OPEN
            | cb::OPEN_SIGN_EDITOR
            | cb::OPEN_BOOK
            | cb::UPDATE_ADVANCEMENTS
            | cb::AWARD_STATS
            | cb::RECIPE_BOOK_ADD
            | cb::RECIPE_BOOK_REMOVE
            | cb::RECIPE_BOOK_SETTINGS
            | cb::PLACE_GHOST_RECIPE
            | cb::UPDATE_TAGS
            | cb::INITIALIZE_BORDER
            | cb::SET_BORDER_CENTER
            | cb::SET_BORDER_LERP_SIZE
            | cb::SET_BORDER_SIZE
            | cb::SET_BORDER_WARNING_DELAY
            | cb::SET_BORDER_WARNING_DISTANCE
            | cb::MAP_ITEM_DATA
            | cb::BLOCK_DESTRUCTION
            | cb::LEVEL_EVENT
            | cb::LEVEL_PARTICLES
            | cb::EXPLODE
            | cb::SOUND
            | cb::SOUND_ENTITY => {
                if let Ok(p) = play::Clientbound::decode(id, &body) {
                    let _ = status.send(FromNet::Packet(Box::new(p)));
                }
                None
            }
            cb::LIGHT_UPDATE => {
                match play::Clientbound::decode(id, &body) {
                    Ok(play::Clientbound::LightUpdate(p)) => {
                        light_updates += 1;
                        let _ = mesher.send(ToMesher::Light(p.x, p.z, p.light.layers(layout.sections + 2)));
                    }
                    _ => light_failed += 1,
                }
                None
            }
            cb::SET_DEFAULT_SPAWN_POSITION => {
                // LevelData.RespawnData: a level, a block, and which way to look there.
                let mut r = horizon_protocol::buf::Reader::new(&body);
                if let (Ok(level), Ok(p)) = (r.string(32767), r.i64()) {
                    let at = [(p >> 38) as i32, (p << 52 >> 52) as i32, (p << 26 >> 38) as i32];
                    crate::pictures::spawn(Some((level, at)));
                }
                None
            }
            cb::SET_TIME => {
                // The overworld's clock drives the day; the End has its own. A packet may carry only
                // some clocks, so one without the overworld's changes nothing (the first clock is
                // used only when the server sent no clock names).
                let wanted = |c: &&play::ClockState| match registries.clocks.is_empty() {
                    true => c.clock == 0,
                    false => registries.clocks.get(c.clock as usize).is_some_and(|n| n == "minecraft:overworld"),
                };
                if let Ok(play::Clientbound::SetTime(p)) = play::Clientbound::decode(id, &body) {
                    let heard = (Instant::now(), p.game_time);
                    game_time = Some((game_time.map_or(heard, |g| g.0), heard));
                    if let Some(clock) = p.clocks.iter().find(wanted) {
                        let _ = status.send(FromNet::Time { ticks: clock.total_ticks, rate: clock.rate });
                    }
                    entities::track(entities, play::Clientbound::SetTime(p));
                }
                None
            }
            cb::BLOCK_UPDATE => {
                if let Ok(play::Clientbound::BlockUpdate(p)) = play::Clientbound::decode(id, &body) {
                    let _ = mesher.send(ToMesher::Blocks(vec![(p.pos, p.state as u16)]));
                }
                None
            }
            cb::SECTION_BLOCKS_UPDATE => {
                if let Ok(play::Clientbound::SectionBlocksUpdate(p)) = play::Clientbound::decode(id, &body) {
                    let [sx, sy, sz] = p.section;
                    let list = p.changes.iter().map(|change| {
                        let pos = [
                            sx * 16 + ((change >> 8) & 15) as i32,
                            sy * 16 + (change & 15) as i32,
                            sz * 16 + ((change >> 4) & 15) as i32,
                        ];
                        (pos, (change >> 12) as u16)
                    });
                    let _ = mesher.send(ToMesher::Blocks(list.collect()));
                }
                None
            }
            cb::PLAYER_POSITION => {
                if let Ok(play::Clientbound::PlayerPosition(p)) = play::Clientbound::decode(id, &body) {
                    let _ = status.send(FromNet::Teleport {
                        id: p.teleport,
                        pos: p.position,
                        yaw: p.yaw,
                        pitch: p.pitch,
                        delta: p.delta,
                        relatives: p.relatives,
                    });
                }
                None
            }
            cb::START_CONFIGURATION => {
                // Proxies do this when switching servers: acknowledge, and from then on nothing of the
                // game's until there is a level again.
                c.turn(&play::Serverbound::ConfigurationAcknowledged(Empty).encode(), Stage::Configuring)?;
                let _ = status.send(FromNet::Status("reconfiguring".into()));
                let _ = status.send(FromNet::Reconfiguring);
                let _ = mesher.send(ToMesher::Reset);
                if let Ok(mut around) = entities.lock() {
                    around.clear();
                }
                registries = settle(c, known, entities, status, mesher, session)?;
                None
            }
            cb::COOKIE_REQUEST | cb::STORE_COOKIE | cb::TRANSFER | cb::RESOURCE_PACK_PUSH | cb::SERVER_LINKS | cb::SHOW_DIALOG | cb::CLEAR_DIALOG => {
                match play::Clientbound::decode(id, &body).map_err(err)? {
                    play::Clientbound::CookieRequest(p) => Some(play::Serverbound::CookieResponse(session.cookie(p.key))),
                    play::Clientbound::StoreCookie(p) => {
                        session.keep(p);
                        None
                    }
                    play::Clientbound::Transfer(p) => return Err(session.go(p)),
                    play::Clientbound::ResourcePackPush(p) => {
                        for r in packs(p.id) {
                            c.send(&play::Serverbound::ResourcePack(r).encode())?;
                        }
                        None
                    }
                    play::Clientbound::ServerLinks(p) => {
                        registries.dialogs.links = p.links;
                        let _ = status.send(FromNet::Dialogs(Box::new(registries.dialogs.clone())));
                        None
                    }
                    play::Clientbound::ShowDialog(p) => {
                        let dialog = match p.dialog {
                            play::DialogHolder::Registry(i) => registries.dialogs.list.get(i as usize).map(|(name, _)| Tag::String(name.as_str().into())),
                            play::DialogHolder::Direct(tag) => Some(tag),
                        };
                        if dialog.is_some() {
                            let _ = status.send(FromNet::Dialog(dialog));
                        }
                        None
                    }
                    play::Clientbound::ClearDialog(_) => {
                        let _ = status.send(FromNet::Dialog(None));
                        None
                    }
                    _ => None,
                }
            }
            cb::DISCONNECT => {
                return Err(match play::Clientbound::decode(id, &body) {
                    Ok(play::Clientbound::Disconnect(p)) => reason(&p.reason),
                    _ => "Disconnected".into(),
                });
            }
            _ => None,
        };
        if let Some(reply) = reply {
            c.send(&reply.encode()).map_err(err)?;
        }
        handled += handling.elapsed();
        let due = report.elapsed() >= Duration::from_secs(5);
        if due {
            // The server's ticks a second, and the times pings took.
            let mut line = String::new();
            if let Some(((t0, g0), (t1, g1))) = game_time
                && t1 > t0
            {
                line += &format!("server: {:.1} ticks a second", (g1 - g0) as f64 / (t1 - t0).as_secs_f64());
            }
            if !pings.is_empty() {
                let ms: Vec<u128> = pings.iter().map(Duration::as_millis).collect();
                line += &format!("{}ping {} ms (up to {})", if line.is_empty() { "" } else { "; " }, ms.iter().sum::<u128>() / ms.len() as u128, ms.iter().max().unwrap_or(&0));
            } else if let Some(sent) = pinged {
                line += &format!("{}no answer to a ping for {} ms", if line.is_empty() { "" } else { "; " }, sent.elapsed().as_millis());
            }
            if !line.is_empty() {
                let _ = status.send(FromNet::Status(line));
            }
            game_time = game_time.map(|g| (g.1, g.1));
            pings.clear();
            if pinged.is_none() && counters.is_some() && c.writer.lock().is_ok_and(|l| l.stage == Stage::Playing) {
                pinged = Some(Instant::now());
                c.send(&play::Serverbound::PingRequest(horizon_protocol::packets::status::Ping { time: i64::from(sys::seconds()) }).encode()).map_err(err)?;
            }
        }
        if due && chunks > 0 {
            let _ = status.send(FromNet::Status(format!(
                "{chunks} chunks, {} KiB, decoding {:.1} ms each; {light_updates} light updates ({light_failed} unreadable)",
                bytes / 1024,
                decode_time.as_secs_f64() * 1000.0 / chunks as f64
            )));
            // A second's worth: how busy the network thread is, and with what.
            let seconds = report.elapsed().as_secs_f64();
            let per_second = |ns: i64| ns as f64 / 1e6 / seconds;
            if let Some(n) = &counters {
                use std::sync::atomic::Ordering::Relaxed;
                let _ = status.send(FromNet::Status(format!(
                    "network, ms a second: handling {:.0}, decrypting {:.0}, inflating {:.0}; {:.0} KiB a second in",
                    handled.as_secs_f64() * 1000.0 / seconds,
                    per_second(n.decrypt_ns.swap(0, Relaxed)),
                    per_second(n.inflate_ns.swap(0, Relaxed)),
                    n.bytes_in.swap(0, Relaxed) as f64 / 1024.0 / seconds,
                )));
            }
            handled = Duration::ZERO;
        }
        if due {
            report = Instant::now();
        }
    }
}
