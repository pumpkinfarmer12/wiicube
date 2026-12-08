//! Single player's chunks: a thread that reads them from the world's region files or has Horizon's
//! generator make them, and writes them back; the columns the server holds; and what a column
//! looks like on the wire, with its light.
//!
//! A chunk is done once every chunk around it has been decorated, for decoration writes into the
//! eight neighbours too (as `ChunkStatus.FEATURES` does in vanilla). Until then it is a proto chunk
//! here. Proto chunks aren't saved: a world left with some (at the edge of where the player went)
//! decorates them again next time, and what they would have put into chunks already done is lost.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use horizon_core::nbt::{Compound, JavaString, Limits, NamedTag, Tag};
use horizon_core::position::ChunkPos;
use horizon_protocol::chunk::{ChunkData, LightData, Paletted, Section, Strategy};
use horizon_protocol::packets::play::{self, LevelChunkWithLight};
use horizon_world::chunk::BlockSection;
use horizon_world::compression::Compression;
use horizon_world::region::{ChunkRecord, RegionFile};
use horizon_world::registry::{BlockRegistry, BlockStateId};
use horizon_world::worldgen::generator::{OverworldGenerator, ProtoChunk};

use crate::queue::{Receiver, Sender};

pub const MIN_Y: i32 = -64;
const AIR: BlockStateId = BlockStateId(0);
pub const SECTIONS: usize = 24;

/// A chunk the server holds: its sections' blocks, and their biomes (by the numbers the client
/// was given, 64 a section).
pub struct Column {
    pub sections: Vec<BlockSection<'static>>,
    pub biomes: Vec<[u8; 64]>,
    /// Changed since it was last saved.
    pub dirty: bool,
    /// Its block entities as vanilla saves them, by where they are in the world.
    pub entities: HashMap<(i32, i32, i32), Compound>,
}

impl Column {
    pub fn get(&self, x: i32, y: i32, z: i32) -> BlockStateId {
        let s = (y - MIN_Y) >> 4;
        match self.sections.get(s as usize) {
            Some(section) if s >= 0 => section.get(index(x, y, z)).unwrap_or(AIR),
            _ => AIR,
        }
    }

    pub fn set(&mut self, x: i32, y: i32, z: i32, state: BlockStateId) -> Option<BlockStateId> {
        let s = (y - MIN_Y) >> 4;
        if s < 0 {
            return None;
        }
        let old = self.sections.get_mut(s as usize)?.set(index(x, y, z), state).ok()?;
        self.dirty |= old != state;
        Some(old)
    }

    /// The highest block that isn't air in a column, if any.
    pub fn top(&self, x: i32, z: i32, air: &[bool]) -> Option<i32> {
        (MIN_Y..MIN_Y + SECTIONS as i32 * 16).rev().find(|&y| !air.get(self.get(x, y, z).0 as usize).copied().unwrap_or(true))
    }
}

fn index(x: i32, y: i32, z: i32) -> usize {
    ((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize
}

/// What the server asks of the chunk thread.
pub enum Ask {
    /// These chunks, nearest first, in place of what was asked before.
    Want(Vec<(i32, i32)>),
    /// Write a chunk (if there is anything to write); `true` when the server lets go of it, so it
    /// may be asked for again.
    Save(i32, i32, Option<Box<NamedTag>>, bool),
    /// Write everything out, then say so.
    Flush(Sender<()>),
}

pub enum Got {
    Chunk(i32, i32, Box<Column>),
    Failed(String),
}

/// The biomes' numbers on the wire, by name.
pub type BiomeIds = Arc<HashMap<String, u8>>;

pub fn start(folder: PathBuf, generator: OverworldGenerator, biomes: BiomeIds) -> (Sender<Ask>, Receiver<Got>) {
    let (ask, asked) = crate::queue::channel();
    let (tell, told) = crate::queue::channel();
    crate::sys::thread("chunks")
        .stack_size(1 << 20)
        .spawn(move || {
            // Below the meshers: a chunk made is no use until it is meshed, and the meshers wait
            // for chunks anyway. (Cafe OS gives a core to the first thread by priority, for as
            // long as it wants it.)
            crate::sys::place(crate::sys::Core::Workers, 21);
            let mut worker = Worker {
                generator: generator.worker(),
                protos: HashMap::new(),
                done: HashSet::new(),
                held: HashSet::new(),
                regions: HashMap::new(),
                folder,
                biomes,
                registry: generator.data().registry(),
                asked,
                wanted: Vec::new(),
                made: Made { said: Some(std::time::Instant::now()), ..Made::default() },
            };
            worker.run(tell);
            crate::say!("single player: the chunk thread has stopped");
        })
        .expect("chunk thread");
    (ask, told)
}

/// How chunk making goes, for the log.
#[derive(Default)]
struct Made {
    protos: u32,
    decorated: u32,
    read: u32,
    /// Since the last line.
    seconds: f32,
    said: Option<std::time::Instant>,
    first: bool,
}

/// Why a chunk wasn't finished.
const LEFT: &str = "the world was left";

struct Worker {
    generator: horizon_world::worldgen::generator::GeneratorWorker,
    protos: HashMap<(i32, i32), ProtoChunk>,
    /// Finished this time: never generated again.
    done: HashSet<(i32, i32)>,
    /// Given to the server and not let go of yet.
    held: HashSet<(i32, i32)>,
    regions: HashMap<(i32, i32), RegionFile>,
    folder: PathBuf,
    biomes: BiomeIds,
    registry: &'static BlockRegistry,
    asked: Receiver<Ask>,
    /// What the server wants, the nearest last.
    wanted: Vec<(i32, i32)>,
    made: Made,
}

impl Worker {
    fn run(&mut self, tell: Sender<Got>) {
        loop {
            let next = if self.wanted.is_empty() {
                // The server has gone (its world was left): so does this. Going round again instead
                // would take the workers' cores from the mesher for good.
                match self.asked.recv() {
                    Ok(ask) => Some(ask),
                    Err(_) => return,
                }
            } else {
                self.asked.try_recv().ok()
            };
            if let Some(ask) = next {
                let _work = crate::sys::work();
                self.hear(ask);
                continue;
            }
            if self.asked.alone() {
                return;
            }
            let Some((x, z)) = self.wanted.pop() else { continue };
            if self.held.contains(&(x, z)) {
                continue;
            }
            let _work = crate::sys::work();
            let started = std::time::Instant::now();
            let column = match self.read(x, z) {
                Ok(Some(column)) => {
                    self.made.read += 1;
                    Ok(column)
                }
                Ok(None) => self.finish(x, z),
                Err(e) => Err(e),
            };
            self.made.seconds += started.elapsed().as_secs_f32();
            match column {
                Ok(column) => {
                    if !std::mem::replace(&mut self.made.first, true) {
                        crate::say!("single player: the first chunk took {:.1} s", started.elapsed().as_secs_f32());
                    }
                    self.held.insert((x, z));
                    if tell.send(Got::Chunk(x, z, Box::new(column))).is_err() {
                        return;
                    }
                }
                Err(e) if e == LEFT => return,
                Err(e) => {
                    let _ = tell.send(Got::Failed(format!("chunk {x} {z}: {e}")));
                }
            }
            self.forget_far(x, z);
            self.tell_progress();
        }
    }

    /// Does what the server asks.
    fn hear(&mut self, ask: Ask) {
        match ask {
            Ask::Want(list) => self.wanted = list.into_iter().rev().collect(),
            Ask::Save(x, z, root, let_go) => {
                if let Some(root) = root
                    && let Err(e) = self.write(x, z, &root)
                {
                    crate::say!("single player: saving chunk {x} {z}: {e}");
                }
                if let_go {
                    self.held.remove(&(x, z));
                }
            }
            Ask::Flush(said) => {
                for region in self.regions.values() {
                    let _ = region.sync();
                }
                let _ = said.send(());
            }
        }
    }

    /// Between the pieces of a chunk being made (which may take seconds on the console): what the
    /// server asks is done at once (it waits for saves), the HOME menu is let in, and leaving
    /// stops it.
    fn between(&mut self) -> Result<(), String> {
        crate::sys::breathe();
        while let Ok(ask) = self.asked.try_recv() {
            self.hear(ask);
        }
        if self.asked.alone() { Err(LEFT.into()) } else { Ok(()) }
    }

    /// Every 10 s while chunks are made: how many, and how long they take.
    fn tell_progress(&mut self) {
        let now = std::time::Instant::now();
        let said = *self.made.said.get_or_insert(now);
        if now.duration_since(said).as_secs() < 10 {
            return;
        }
        let m = &self.made;
        crate::say!(
            "single player: {} chunks made ({} decorated), {} read, in {:.1} s of the last {:.0}; {} wanted",
            m.protos,
            m.decorated,
            m.read,
            m.seconds,
            now.duration_since(said).as_secs_f32(),
            self.wanted.len()
        );
        self.made = Made { said: Some(now), first: true, ..Made::default() };
    }

    fn region(&mut self, x: i32, z: i32, create: bool) -> std::io::Result<Option<&mut RegionFile>> {
        let key = (x >> 5, z >> 5);
        if !self.regions.contains_key(&key) {
            let path = self.folder.join("region").join(format!("r.{}.{}.mca", key.0, key.1));
            if !create && !path.exists() {
                return Ok(None);
            }
            std::fs::create_dir_all(self.folder.join("region"))?;
            self.regions.insert(key, RegionFile::open_writable(&path, true)?);
        }
        Ok(self.regions.get_mut(&key))
    }

    fn read(&mut self, x: i32, z: i32) -> Result<Option<Column>, String> {
        let Some(region) = self.region(x, z, false).map_err(|e| e.to_string())? else { return Ok(None) };
        let Some(record) = region.read(ChunkPos::new(x, z)).map_err(|e| e.to_string())? else { return Ok(None) };
        let root = record.nbt(Limits::default()).map_err(|e| e.to_string())?;
        // A chunk vanilla left unfinished is made again.
        if root.tag.get("Status").and_then(string).as_deref() != Some("minecraft:full") {
            return Ok(None);
        }
        load(&root.tag, self.registry, &self.biomes).map(Some)
    }

    fn write(&mut self, x: i32, z: i32, root: &NamedTag) -> std::io::Result<()> {
        let record = ChunkRecord::from_nbt(root, Compression::Zlib, now(), Limits::default())?;
        if let Some(region) = self.region(x, z, true)? {
            region.write(ChunkPos::new(x, z), &record)?;
        }
        Ok(())
    }

    /// Decorates every chunk around (x, z) that isn't yet, and hands it over.
    fn finish(&mut self, x: i32, z: i32) -> Result<Column, String> {
        for (nx, nz) in around(x, z) {
            if self.done.contains(&(nx, nz)) || self.protos.get(&(nx, nz)).is_some_and(ProtoChunk::is_decorated) {
                continue;
            }
            for (mx, mz) in around(nx, nz) {
                if !self.protos.contains_key(&(mx, mz)) {
                    self.between()?;
                    let proto = self.generator.generate_proto(ChunkPos::new(mx, mz)).map_err(|e| e.to_string())?;
                    self.protos.insert((mx, mz), proto);
                    self.made.protos += 1;
                }
            }
            self.between()?;
            let mut taken = around(nx, nz).map(|k| self.protos.remove(&k));
            if taken.iter().any(Option::is_none) {
                return Err("a neighbour went missing".into());
            }
            let mut region: [ProtoChunk; 9] = std::array::from_fn(|i| taken[i].take().unwrap());
            let result = self.generator.decorate(&mut region);
            for (k, proto) in around(nx, nz).into_iter().zip(region) {
                self.protos.insert(k, proto);
            }
            result.map_err(|e| e.to_string())?;
            self.made.decorated += 1;
        }
        let proto = self.protos.remove(&(x, z)).ok_or("no chunk made")?;
        self.done.insert((x, z));
        let column = from_proto(&proto, &self.biomes)?;
        Ok(column)
    }

    /// Proto chunks far from where chunks are made now, and those standing in for chunks already
    /// done, go: they are made again if needed.
    fn forget_far(&mut self, x: i32, z: i32) {
        let done = &self.done;
        self.protos.retain(|&(px, pz), _| !done.contains(&(px, pz)) && (px - x).abs().max((pz - z).abs()) <= 24);
    }
}

/// The 3×3 chunks around one, in the order `decorate` takes them.
fn around(x: i32, z: i32) -> [(i32, i32); 9] {
    std::array::from_fn(|i| (x + i as i32 % 3 - 1, z + i as i32 / 3 - 1))
}

fn now() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32)
}

fn string(tag: &Tag) -> Option<String> {
    match tag {
        Tag::String(s) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn from_proto(proto: &ProtoChunk, biomes: &BiomeIds) -> Result<Column, String> {
    let registry = proto.data().registry();
    let mut sections = Vec::with_capacity(SECTIONS);
    let mut quarts = Vec::with_capacity(SECTIONS);
    for i in 0..SECTIONS {
        let section = match proto.terrain.section(i) {
            Some(s) => BlockSection::from_nbt(&s.to_nbt().map_err(|e| e.to_string())?, registry).map_err(|e| e.to_string())?,
            None => BlockSection::uniform(AIR, registry).map_err(|e| e.to_string())?,
        };
        sections.push(section);
        let mut ids = [0u8; 64];
        if let Some(cells) = proto.biomes().section(i) {
            for (to, id) in ids.iter_mut().zip(cells) {
                *to = biomes.get(proto.data().biome_name(*id)).copied().unwrap_or(0);
            }
        }
        quarts.push(ids);
    }
    Ok(Column { sections, biomes: quarts, dirty: true, entities: HashMap::new() })
}

/// A chunk as vanilla saves it (`SerializableChunkData`): enough of it for Java to open the world.
pub fn save(x: i32, z: i32, column: &Column, names: &[String]) -> Result<NamedTag, String> {
    let mut sections = Vec::new();
    for (i, (blocks, biomes)) in column.sections.iter().zip(&column.biomes).enumerate() {
        let mut s = Compound::new();
        s.insert(key("Y"), Tag::Byte((i as i32 + MIN_Y / 16) as i8));
        s.insert(key("block_states"), blocks.to_nbt().map_err(|e| e.to_string())?);
        let mut palette: Vec<u8> = Vec::new();
        for b in biomes {
            if !palette.contains(b) {
                palette.push(*b);
            }
        }
        let mut b = Compound::new();
        b.insert(key("palette"), Tag::List(palette.iter().map(|id| Tag::String(key(names.get(*id as usize).map_or("minecraft:plains", String::as_str)))).collect()));
        if palette.len() > 1 {
            let bits = (usize::BITS - (palette.len() - 1).leading_zeros()) as usize;
            let per = 64 / bits;
            let mut longs = vec![0i64; 64usize.div_ceil(per)];
            for (i, id) in biomes.iter().enumerate() {
                let v = palette.iter().position(|p| p == id).unwrap() as u64;
                longs[i / per] |= (v << ((i % per) * bits)) as i64;
            }
            b.insert(key("data"), Tag::LongArray(longs));
        }
        s.insert(key("biomes"), Tag::Compound(b));
        sections.push(Tag::Compound(s));
    }
    let mut root = Compound::new();
    root.insert(key("DataVersion"), Tag::Int(horizon_world::DATA_VERSION));
    root.insert(key("xPos"), Tag::Int(x));
    root.insert(key("zPos"), Tag::Int(z));
    root.insert(key("yPos"), Tag::Int(MIN_Y / 16));
    root.insert(key("Status"), Tag::String(key("minecraft:full")));
    root.insert(key("LastUpdate"), Tag::Long(0));
    root.insert(key("InhabitedTime"), Tag::Long(0));
    root.insert(key("sections"), Tag::List(sections));
    root.insert(key("block_entities"), Tag::List(column.entities.values().cloned().map(Tag::Compound).collect()));
    Ok(NamedTag { name: key(""), tag: Tag::Compound(root) })
}

fn load(root: &Tag, registry: &'static BlockRegistry, biomes: &BiomeIds) -> Result<Column, String> {
    let mut sections: Vec<Option<(BlockSection<'static>, [u8; 64])>> = (0..SECTIONS).map(|_| None).collect();
    let Some(Tag::List(list)) = root.get("sections") else { return Err("no sections".into()) };
    for s in list {
        let y = match s.get("Y") {
            Some(Tag::Byte(y)) => i32::from(*y),
            Some(Tag::Int(y)) => *y,
            _ => continue,
        };
        let i = y - MIN_Y / 16;
        if !(0..SECTIONS as i32).contains(&i) {
            continue;
        }
        let blocks = match s.get("block_states") {
            Some(tag) => BlockSection::from_nbt(tag, registry).map_err(|e| e.to_string())?,
            None => BlockSection::uniform(AIR, registry).map_err(|e| e.to_string())?,
        };
        let mut ids = [0u8; 64];
        if let Some(b) = s.get("biomes") {
            let palette: Vec<u8> = match b.get("palette") {
                Some(Tag::List(p)) => p.iter().map(|n| string(n).and_then(|n| biomes.get(&n).copied()).unwrap_or(0)).collect(),
                _ => Vec::new(),
            };
            match (b.get("data"), palette.len()) {
                (Some(Tag::LongArray(longs)), n) if n > 1 => {
                    let bits = (usize::BITS - (n - 1).leading_zeros()) as usize;
                    let per = 64 / bits;
                    for (i, id) in ids.iter_mut().enumerate() {
                        let v = (longs.get(i / per).copied().unwrap_or(0) as u64 >> ((i % per) * bits)) & ((1 << bits) - 1);
                        *id = palette.get(v as usize).copied().unwrap_or(0);
                    }
                }
                (_, n) if n >= 1 => ids = [palette[0]; 64],
                _ => {}
            }
        }
        sections[i as usize] = Some((blocks, ids));
    }
    let mut entities = HashMap::new();
    if let Some(Tag::List(list)) = root.get("block_entities") {
        for e in list {
            let (Some(Tag::Int(x)), Some(Tag::Int(y)), Some(Tag::Int(z)), Tag::Compound(c)) = (e.get("x"), e.get("y"), e.get("z"), e) else { continue };
            entities.insert((*x, *y, *z), c.clone());
        }
    }
    let mut column = Column { sections: Vec::with_capacity(SECTIONS), biomes: Vec::with_capacity(SECTIONS), dirty: false, entities };
    for s in sections {
        let (blocks, ids) = match s {
            Some(s) => s,
            None => (BlockSection::uniform(AIR, registry).map_err(|e| e.to_string())?, [0; 64]),
        };
        column.sections.push(blocks);
        column.biomes.push(ids);
    }
    Ok(column)
}

fn key(s: &str) -> JavaString {
    JavaString::from(s)
}

/// What a column looks like on the wire, with light worked out from its blocks: sky light falls
/// straight down until something takes some away, then light spreads a step at a time, each
/// step costing what the block it goes into takes (at least 1). Light from neighbouring chunks
/// isn't counted, except the open sky beside the chunk's edges.
pub struct Wire<'a> {
    /// Whether a state is air, and whether it holds a fluid.
    pub flags: &'a [(bool, bool)],
    /// (emission, dampening) of each state.
    pub light: &'a [(u8, u8)],
    pub block_bits: u8,
    pub biome_bits: u8,
}

impl Wire<'_> {
    pub fn packet(&self, x: i32, z: i32, column: &Column, edge_tops: &[i32; 64]) -> Vec<u8> {
        let mut states = vec![0u16; SECTIONS * 4096];
        let mut sections = Vec::with_capacity(SECTIONS);
        for (i, (blocks, biomes)) in column.sections.iter().zip(&column.biomes).enumerate() {
            let cells = &mut states[i * 4096..(i + 1) * 4096];
            let (mut non_empty, mut fluids) = (0i16, 0i16);
            for (j, cell) in cells.iter_mut().enumerate() {
                let s = blocks.get(j).unwrap_or(AIR).0;
                *cell = s as u16;
                let (air, fluid) = self.flags.get(s as usize).copied().unwrap_or((false, false));
                non_empty += i16::from(!air);
                fluids += i16::from(fluid);
            }
            let values: Vec<i32> = cells.iter().map(|&s| i32::from(s)).collect();
            let biomes: Vec<i32> = biomes.iter().map(|&b| i32::from(b)).collect();
            sections.push(Section {
                non_empty,
                fluids,
                states: Paletted::from_values(&values, Strategy::Blocks, self.block_bits),
                biomes: Paletted::from_values(&biomes, Strategy::Biomes, self.biome_bits),
            });
        }
        let light = self.light_data(&states, edge_tops);
        let packet = play::Clientbound::LevelChunkWithLight(LevelChunkWithLight {
            x,
            z,
            chunk: ChunkData { heightmaps: Vec::new(), buffer: ChunkData::from_sections(&sections), block_entities: Vec::new() },
            light,
        });
        packet.encode()
    }

    fn damp(&self, state: u16) -> u8 {
        self.light.get(state as usize).map_or(15, |l| l.1)
    }

    fn light_data(&self, states: &[u16], edge_tops: &[i32; 64]) -> LightData {
        let height = SECTIONS * 16;
        let at = |x: usize, y: usize, z: usize| y << 8 | z << 4 | x;
        let mut sky = vec![0u8; SECTIONS * 4096];
        let mut block = vec![0u8; SECTIONS * 4096];
        let mut queue: Vec<(usize, u8)> = Vec::new();
        // Straight down from the sky.
        for z in 0..16 {
            for x in 0..16 {
                let mut level = 15u8;
                for y in (0..height).rev() {
                    let d = self.damp(states[at(x, y, z)]);
                    if d > 0 {
                        level = level.saturating_sub(d.max(1));
                    }
                    if level == 0 {
                        break;
                    }
                    sky[at(x, y, z)] = level;
                    queue.push((at(x, y, z), level));
                }
            }
        }
        // The open sky beside the edges shines in.
        for (i, &top) in edge_tops.iter().enumerate() {
            let (side, k) = (i / 16, i % 16);
            let (x, z) = match side {
                0 => (k, 0),
                1 => (k, 15),
                2 => (0, k),
                _ => (15, k),
            };
            for y in (top - MIN_Y).max(0) as usize..height {
                let c = at(x, y, z);
                let d = self.damp(states[c]).max(1);
                let level = 15u8.saturating_sub(d);
                if level > sky[c] {
                    sky[c] = level;
                    queue.push((c, level));
                }
            }
        }
        self.spread(&mut sky, &mut queue, states);
        for (c, &s) in states.iter().enumerate() {
            let e = self.light.get(s as usize).map_or(0, |l| l.0);
            if e > 0 {
                block[c] = e;
                queue.push((c, e));
            }
        }
        self.spread(&mut block, &mut queue, states);
        // Light sections: one below the world, the world's, one above.
        let n = SECTIONS + 2;
        let mut data = LightData { sky_mask: Vec::new(), block_mask: Vec::new(), empty_sky_mask: Vec::new(), empty_block_mask: Vec::new(), sky: Vec::new(), block: Vec::new() };
        for i in 0..n {
            let (s, b) = if i == 0 {
                (vec![0u8; 2048], vec![0u8; 2048])
            } else if i == n - 1 {
                (vec![0xFFu8; 2048], vec![0u8; 2048])
            } else {
                (pack(&sky[(i - 1) * 4096..i * 4096]), pack(&block[(i - 1) * 4096..i * 4096]))
            };
            put(&mut data.sky_mask, &mut data.empty_sky_mask, &mut data.sky, i, s);
            put(&mut data.block_mask, &mut data.empty_block_mask, &mut data.block, i, b);
        }
        data
    }

    fn spread(&self, levels: &mut [u8], queue: &mut Vec<(usize, u8)>, states: &[u16]) {
        let height = SECTIONS * 16;
        while let Some((c, level)) = queue.pop() {
            if levels[c] != level || level <= 1 {
                continue;
            }
            let (x, y, z) = (c & 15, c >> 8, c >> 4 & 15);
            let mut go = |n: usize| {
                let next = level.saturating_sub(self.damp(states[n]).max(1));
                if next > levels[n] {
                    levels[n] = next;
                    queue.push((n, next));
                }
            };
            if x > 0 { go(c - 1) }
            if x < 15 { go(c + 1) }
            if z > 0 { go(c - 16) }
            if z < 15 { go(c + 16) }
            if y > 0 { go(c - 256) }
            if y + 1 < height { go(c + 256) }
        }
    }
}

/// DataLayer: two cells a byte, the low nibble first.
fn pack(levels: &[u8]) -> Vec<u8> {
    levels.chunks(2).map(|p| p[0] | p[1] << 4).collect()
}

fn put(mask: &mut Vec<u8>, empty: &mut Vec<u8>, layers: &mut Vec<Vec<u8>>, i: usize, layer: Vec<u8>) {
    if layer.iter().all(|&b| b == 0) {
        horizon_protocol::buf::set_bit(empty, i);
    } else {
        horizon_protocol::buf::set_bit(mask, i);
        layers.push(layer);
    }
}
