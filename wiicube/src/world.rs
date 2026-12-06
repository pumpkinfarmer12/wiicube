//! The chunks the server sent: blocks, biomes and light, and working out light again when a block
//! changes. `mesher.rs` fills it and turns it into meshes; the game reads it for collisions and the
//! crosshair.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use horizon_protocol::chunk::{ChunkData, LightData, SectionLight, nibble};

/// How tall a level is (its dimension type's min_y and height in sections of 16), and whether it
/// has sky light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub min_y: i32,
    pub sections: usize,
    pub has_sky_light: bool,
}

impl Layout {
    pub const OVERWORLD: Layout = Layout { min_y: -64, sections: 24, has_sky_light: true };
}

type Section = Box<[u16; 4096]>;
type Nibbles = Box<[u8; 2048]>;

/// A biome's grass, foliage and water colours.
pub type BiomeColors = [[u8; 3]; 3];
pub const PLAINS: BiomeColors = [[0x91, 0xBD, 0x59], [0x77, 0xAB, 0x2F], [0x3F, 0x76, 0xE4]];

pub struct Column {
    pub min_y: i32,
    sections: Vec<Option<Section>>,
    /// Per section, 4×4×4 biome registry ids ((y * 4 + z) * 4 + x).
    biomes: Vec<[u8; 64]>,
    /// Light sections: one below the lowest block section, one above the highest.
    sky: Vec<Option<Nibbles>>,
    block: Vec<Option<Nibbles>>,
    has_sky_light: bool,
    /// Per section, what can be seen through it.
    sight: Vec<Sight>,
}

fn boxed(layer: Vec<u8>) -> Option<Nibbles> {
    layer.into_boxed_slice().try_into().ok()
}

impl Column {
    /// A chunk as the server sent it. `block_bits` and `biome_bits` are the widths of the server's
    /// global palettes.
    pub fn decode(data: &ChunkData, light: &LightData, layout: Layout, block_bits: u8, biome_bits: u8) -> Result<Column, String> {
        let sections = data.sections(layout.sections, block_bits, biome_bits).map_err(|e| e.to_string())?;
        let biomes = sections
            .iter()
            .map(|s| std::array::from_fn(|i| s.biomes.get(i).clamp(0, 255) as u8))
            .collect();
        let sections = sections
            .iter()
            .map(|s| {
                let states = &s.states;
                if s.non_empty == 0 || (states.bits == 0 && states.palette.first().copied().unwrap_or(0) == 0) {
                    return None;
                }
                let mut blocks: Section = Box::new([0; 4096]);
                for (i, b) in blocks.iter_mut().enumerate() {
                    *b = states.get(i) as u16;
                }
                Some(blocks)
            })
            .collect();
        let mut column = Column {
            min_y: layout.min_y,
            sections,
            biomes,
            sky: vec![None; layout.sections + 2],
            block: vec![None; layout.sections + 2],
            has_sky_light: layout.has_sky_light,
            sight: vec![OPEN; layout.sections],
        };
        column.apply_light(light.layers(layout.sections + 2));
        Ok(column)
    }

    /// Works out what can be seen through each section (`kinds`: each state's, as in [`Cells`]).
    pub fn look_through_all(&mut self, kinds: &[u8]) {
        for s in 0..self.sections.len() {
            self.look_through(s, kinds);
        }
    }

    fn look_through(&mut self, section: usize, kinds: &[u8]) {
        if let Some(s) = self.sight.get_mut(section) {
            *s = self.sections[section].as_deref().map_or(OPEN, |b| sight(b, kinds));
        }
    }

    pub fn sight(&self, section: usize) -> Sight {
        self.sight.get(section).copied().unwrap_or(OPEN)
    }

    pub fn has_blocks(&self, section: usize) -> bool {
        self.sections.get(section).is_some_and(|s| s.is_some())
    }

    pub fn sections(&self) -> usize {
        self.sections.len()
    }

    /// Light layers from a chunk or a light update: those sent replace what was there.
    pub fn apply_light(&mut self, layers: Vec<SectionLight>) {
        for (i, (sky, block)) in layers.into_iter().enumerate().take(self.sky.len()) {
            if let Some(s) = sky {
                self.sky[i] = boxed(s);
            }
            if let Some(b) = block {
                self.block[i] = boxed(b);
            }
        }
    }

    /// The state at local `x`, `z` (0..16) and world `y`: `None` below the world.
    fn get(&self, x: i32, y: i32, z: i32) -> Option<u16> {
        let sy = (y - self.min_y) >> 4;
        if sy < 0 {
            return None;
        }
        let Some(section) = self.sections.get(sy as usize) else { return Some(0) };
        Some(section.as_ref().map_or(0, |s| s[((((y - self.min_y) & 15) << 8) | (z << 4) | x) as usize]))
    }

    /// Sky and block light (0..15) at local `x`, `z` and world `y`.
    fn light(&self, x: i32, y: i32, z: i32) -> (u8, u8) {
        let ls = ((y - self.min_y) >> 4) + 1;
        let open_sky = if self.has_sky_light { 15 } else { 0 };
        if ls < 0 {
            return (0, 0);
        }
        if ls as usize >= self.sky.len() {
            return (open_sky, 0);
        }
        let i = ((((y - self.min_y) & 15) << 8) | (z << 4) | x) as usize;
        // A section the server sent no sky layer for is open air above the terrain.
        let sky = self.sky[ls as usize].as_ref().map_or(open_sky, |l| nibble(&l[..], i));
        let block = self.block[ls as usize].as_ref().map_or(0, |l| nibble(&l[..], i));
        (sky, block)
    }

    /// Sets one light value (`sky` true for sky light) at local `x`, `z` and world `y`; a layer
    /// that wasn't there is made, as full sky (where the level has sky light) or darkness.
    fn set_light(&mut self, x: i32, y: i32, z: i32, sky: bool, level: u8) {
        let ls = ((y - self.min_y) >> 4) + 1;
        if ls < 0 || ls as usize >= self.sky.len() {
            return;
        }
        let fill = if sky && self.has_sky_light { 0xFF } else { 0 };
        let layers = if sky { &mut self.sky } else { &mut self.block };
        let layer = layers[ls as usize].get_or_insert_with(|| Box::new([fill; 2048]));
        let i = ((((y - self.min_y) & 15) << 8) | (z << 4) | x) as usize;
        let b = &mut layer[i >> 1];
        *b = if i & 1 == 0 { (*b & 0xF0) | level } else { (*b & 0x0F) | (level << 4) };
    }

    fn set(&mut self, x: i32, y: i32, z: i32, state: u16) {
        let sy = (y - self.min_y) >> 4;
        if sy < 0 || sy as usize >= self.sections.len() {
            return;
        }
        let section = &mut self.sections[sy as usize];
        if section.is_none() {
            if state == 0 {
                return;
            }
            *section = Some(Box::new([0; 4096]));
        }
        section.as_mut().unwrap()[((((y - self.min_y) & 15) << 8) | (z << 4) | x) as usize] = state;
    }
}

pub struct World {
    pub columns: Grid<Column>,
    /// Each state's kind, as [`Cells`] has it.
    pub kinds: Arc<Vec<u8>>,
    pub biomes: Arc<Vec<BiomeColors>>,
    /// Per state: (light emission, light dampening).
    light: Vec<(u8, u8)>,
}

impl World {
    /// `light`: each state's (emission, dampening), for relighting block changes.
    pub fn new(kinds: Vec<u8>, light: Vec<(u8, u8)>) -> World {
        World { columns: Grid::new(), kinds: Arc::new(kinds), biomes: Arc::new(Vec::new()), light }
    }

    fn emission_dampening(&self, state: u16) -> (u8, u8) {
        self.light.get(state as usize).copied().unwrap_or((0, 15))
    }

    /// Sky and block light at a world position; none where no chunk is loaded.
    pub fn light_at(&self, x: i32, y: i32, z: i32) -> Option<(u8, u8)> {
        Some(self.columns.get(x >> 4, z >> 4)?.light(x & 15, y, z & 15))
    }

    fn set_light_at(&mut self, x: i32, y: i32, z: i32, sky: bool, level: u8) {
        if let Some(c) = self.columns.get_mut(x >> 4, z >> 4) {
            c.set_light(x & 15, y, z & 15, sky, level);
        }
    }

    /// Relights around a block that changed from `old` to `new` (the server sends no light
    /// updates for block changes; vanilla's client works them out too). For each of sky and
    /// block light: take away what came through or from the old block (BFS outward over cells
    /// darker than where it came from), then spread again from the block's own emission and from
    /// the brighter cells at the edge of what was taken. A step costs max(1, dampening) levels;
    /// full sky light falls straight down through clear blocks without losing any. Returns the
    /// sections (chunk x, section, chunk z) whose faces see a changed cell.
    /// Many changes at once cost little more than one: they share the two walks.
    fn relight(&mut self, changes: &[([i32; 3], u16, u16)], min_y: i32, touched: &mut Sections) {
        const DIRS: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]];
        let changes: Vec<([i32; 3], u8)> = changes
            .iter()
            .filter(|(_, old, new)| self.emission_dampening(*old) != self.emission_dampening(*new))
            .map(|(p, _, new)| (*p, self.emission_dampening(*new).0))
            .collect();
        for sky in [true, false] {
            let get = |w: &World, p: [i32; 3]| w.light_at(p[0], p[1], p[2]).map(|(s, b)| if sky { s } else { b });
            let mut refill: Vec<[i32; 3]> = Vec::new();
            // Take away: everything that may have come through or from these blocks.
            let mut queue = VecDeque::new();
            for (pos, emit) in &changes {
                if sky && !self.columns.get(pos[0] >> 4, pos[2] >> 4).is_some_and(|c| c.has_sky_light) {
                    continue;
                }
                let Some(here) = get(self, *pos) else { continue };
                if here > 0 {
                    self.set_light_at(pos[0], pos[1], pos[2], sky, 0);
                    queue.push_back((*pos, here));
                }
                // The block's own light, and light from outside flowing back in.
                if !sky && *emit > 0 {
                    refill.push(*pos);
                }
                refill.extend(DIRS.map(|d| [pos[0] + d[0], pos[1] + d[1], pos[2] + d[2]]));
            }
            while let Some((p, level)) = queue.pop_front() {
                touched.around(p, min_y);
                for d in DIRS {
                    let n = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                    let Some(l) = get(self, n) else { continue };
                    // Sky light falling straight down kept its level all the way.
                    let fed = l < level || (sky && d[1] == -1 && level == 15 && l == 15);
                    if l > 0 && fed {
                        // What glows by itself goes on glowing.
                        let own = if sky { 0 } else { self.state(n[0], n[1], n[2]).map_or(0, |s| self.emission_dampening(s).0) };
                        self.set_light_at(n[0], n[1], n[2], sky, own);
                        queue.push_back((n, l));
                        if own > 0 {
                            refill.push(n);
                        }
                    } else if l > 0 {
                        refill.push(n);
                    }
                }
            }
            if !sky {
                for (pos, emit) in changes.iter().filter(|c| c.1 > 0) {
                    self.set_light_at(pos[0], pos[1], pos[2], false, *emit);
                    touched.around(*pos, min_y);
                }
            }
            // Spread.
            let mut queue: VecDeque<[i32; 3]> = refill.into();
            while let Some(p) = queue.pop_front() {
                let Some(level) = get(self, p) else { continue };
                if level <= 1 {
                    continue;
                }
                for d in DIRS {
                    let n = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                    let Some(l) = get(self, n) else { continue };
                    if l >= level.saturating_sub(1) && !(sky && d[1] == -1 && level == 15) {
                        continue;
                    }
                    let Some(state) = self.state(n[0], n[1], n[2]) else { continue };
                    let damp = self.emission_dampening(state).1;
                    let next = if sky && d[1] == -1 && level == 15 && damp == 0 { 15 } else { level.saturating_sub(damp.max(1)) };
                    if next > l {
                        self.set_light_at(n[0], n[1], n[2], sky, next);
                        touched.around(n, min_y);
                        queue.push_back(n);
                    }
                }
            }
        }
    }

    /// The state at a world position; `None` where no chunk is loaded or below the world.
    pub fn state(&self, x: i32, y: i32, z: i32) -> Option<u16> {
        self.columns.get(x >> 4, z >> 4)?.get(x & 15, y, z & 15)
    }

    /// The biome at a world position, by the server's number.
    pub fn biome(&self, x: i32, y: i32, z: i32) -> Option<u8> {
        let c = self.columns.get(x >> 4, z >> 4)?;
        let s = ((y - c.min_y) >> 4).clamp(0, c.biomes.len() as i32 - 1) as usize;
        Some(c.biomes[s][((((y & 15) >> 2) << 4) | (((z & 15) >> 2) << 2) | (x & 15) >> 2) as usize])
    }

    /// Whether the chunk holding a world x, z is loaded.
    pub fn loaded(&self, x: i32, z: i32) -> bool {
        self.columns.contains(x >> 4, z >> 4)
    }

    /// Copies a section, a one-block border around it and its biomes out for the mesher, which
    /// then works without holding the world up. False if there is nothing in it to draw.
    pub fn copy_section(&self, cx: i32, cz: i32, sy: i32, out: &mut Cells) -> bool {
        let Some(middle) = self.columns.get(cx, cz) else { return false };
        if !middle.has_blocks(sy as usize) {
            return false;
        }
        out.kind.fill(K_MISSING);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let Some(c) = self.columns.get(cx + dx, cz + dz) else { continue };
                let open_sky = if c.has_sky_light { 0xFF } else { 0 };
                let (xs, x0) = span(dx);
                let (zs, z0) = span(dz);
                for dy in -1..=1 {
                    let (ys, y0) = span(dy);
                    let s = sy + dy;
                    let blocks = usize::try_from(s).ok().and_then(|s| c.sections.get(s)).and_then(|b| b.as_deref());
                    let light_layer = usize::try_from(s + 1).ok();
                    let sky = light_layer.and_then(|l| c.sky.get(l)?.as_ref());
                    let block = light_layer.and_then(|l| c.block.get(l)?.as_ref());
                    // Above the light sections is open sky, below them dark.
                    let no_sky = if s + 1 < 0 { 0 } else { open_sky };
                    for ly in ys.clone() {
                        for lz in zs.clone() {
                            let from = (ly << 8) | (lz << 4);
                            let to = ((ly as i32 + y0) as usize * N + (lz as i32 + z0) as usize) * N + (xs.start as i32 + x0) as usize;
                            let n = xs.len();
                            // A row at a time, one array after the other.
                            let (state, kind) = (&mut out.state[to..to + n], &mut out.kind[to..to + n]);
                            match blocks {
                                Some(b) => {
                                    let row = &b[from + xs.start..][..n];
                                    state.copy_from_slice(row);
                                    for (k, s) in kind.iter_mut().zip(row) {
                                        *k = self.kinds.get(*s as usize).copied().unwrap_or(K_SOLID);
                                    }
                                }
                                None => {
                                    let (s, k) = if s < 0 { (UNKNOWN, K_BELOW) } else { (0, K_AIR) };
                                    state.fill(s);
                                    kind.fill(k);
                                }
                            }
                            let light = &mut out.light[to..to + n];
                            let row = |layer: Option<&Nibbles>| layer.map(|l| <[u8; 8]>::try_from(&l[from >> 1..][..8]).unwrap());
                            let (sky, block) = (row(sky), row(block));
                            if sky.is_none() && block.is_none() {
                                light.fill(no_sky & 0xF0);
                                continue;
                            }
                            let (sky, block) = (sky.unwrap_or([no_sky; 8]), block.unwrap_or([0; 8]));
                            if n == 16 {
                                // Nibbles: two cells a byte, the first in the low half.
                                for ((l, s), b) in light.chunks_exact_mut(2).zip(sky).zip(block) {
                                    l[0] = s << 4 | b & 15;
                                    l[1] = s & 0xF0 | b >> 4;
                                }
                            } else {
                                let (k, high) = (xs.start >> 1, (xs.start & 1) << 2);
                                light[0] = (sky[k] >> high & 15) << 4 | block[k] >> high & 15;
                            }
                        }
                    }
                }
                // Biomes by 4×4×4 cells: four layers, and the one above for the top corners.
                let (xs, x0) = biome_span(dx);
                let (zs, z0) = biome_span(dz);
                for by in 0..5 {
                    let (s, qy) = ((sy + by / 4).min(c.biomes.len() as i32 - 1) as usize, (by & 3) as usize);
                    for bz in zs.clone() {
                        for bx in xs.clone() {
                            out.biome[((by * 6 + bz + z0) * 6 + bx + x0) as usize] = c.biomes[s][qy << 4 | (bz << 2 | bx) as usize];
                        }
                    }
                }
            }
        }
        true
    }

    /// Changes blocks, and the light round them. Returns the sections (chunk x, section, chunk z) to
    /// mesh again.
    pub fn set_blocks(&mut self, list: &[([i32; 3], u16)]) -> HashSet<[i32; 3]> {
        let mut changed = Sections::default();
        let solid = |w: &World, s: u16| w.kinds.get(s as usize).copied().unwrap_or(K_SOLID) == K_SOLID;
        let mut looks: HashSet<[i32; 3]> = HashSet::new();
        let mut light = Vec::with_capacity(list.len());
        let mut low = 0;
        for &([x, y, z], state) in list {
            let old = self.state(x, y, z).unwrap_or(0);
            let opens = solid(self, old) != solid(self, state);
            let Some(c) = self.columns.get_mut(x >> 4, z >> 4) else { continue };
            c.set(x & 15, y, z & 15, state);
            low = c.min_y;
            if opens {
                looks.insert([x >> 4, (y - low) >> 4, z >> 4]);
            }
            changed.around_corners([x, y, z], low);
            light.push(([x, y, z], old, state));
        }
        let kinds = self.kinds.clone();
        for [x, s, z] in looks {
            if let Some(c) = self.columns.get_mut(x, z) {
                c.look_through(s as usize, &kinds);
            }
        }
        self.relight(&light, low, &mut changed);
        changed.list
    }
}

/// Sections something changed in, or beside.
#[derive(Default)]
struct Sections {
    list: HashSet<[i32; 3]>,
    /// The last one put in: most changes are in the same.
    last: Option<[i32; 3]>,
}

impl Sections {
    fn put(&mut self, s: [i32; 3]) {
        if self.last != Some(s) {
            self.list.insert(s);
            self.last = Some(s);
        }
    }

    /// A changed cell shows on its own section's faces and those it borders.
    fn around(&mut self, p: [i32; 3], min_y: i32) {
        let p = [p[0], p[1] - min_y, p[2]];
        let s = p.map(|v| v >> 4);
        self.put(s);
        for i in 0..3 {
            let d = match p[i] & 15 {
                0 => -1,
                15 => 1,
                _ => continue,
            };
            let mut n = s;
            n[i] += d;
            self.list.insert(n);
        }
    }

    /// A changed block also darkens the corners across edges.
    fn around_corners(&mut self, p: [i32; 3], min_y: i32) {
        let p = [p[0], p[1] - min_y, p[2]];
        let s = p.map(|v| v >> 4);
        self.put(s);
        if p.iter().all(|v| (1..15).contains(&(v & 15))) {
            return;
        }
        for dy in -1..=1 {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    self.list.insert([(p[0] + dx) >> 4, (p[1] + dy) >> 4, (p[2] + dz) >> 4]);
                }
            }
        }
    }
}

/// Cells along one axis of the section `d` away (-1, 0, 1) that the padded copy takes, and what to
/// add to them to get their place in it.
fn span(d: i32) -> (std::ops::Range<usize>, i32) {
    match d {
        -1 => (15..16, -15),
        0 => (0..16, 1),
        _ => (0..1, 17),
    }
}

/// The same for biome cells, of which there are six along a side.
fn biome_span(d: i32) -> (std::ops::Range<i32>, i32) {
    match d {
        -1 => (3..4, -3),
        0 => (0..4, 1),
        _ => (0..1, 5),
    }
}

/// The padded section's side.
pub const N: usize = 18;
/// A cell below the world.
pub const UNKNOWN: u16 = u16::MAX;

/// What a cell does to its neighbours (the first four as [`crate::pack::Kind`] has them).
pub const K_AIR: u8 = 0;
pub const K_SOLID: u8 = 1;
pub const K_CUBE: u8 = 2;
pub const K_MODEL: u8 = 3;
/// Below the world, and where no chunk is: hides faces, but casts no shadow on corners.
pub const K_BELOW: u8 = 4;
pub const K_MISSING: u8 = 5;

/// A section and the cells around it, copied out of the world: small enough for the L1 cache.
pub struct Cells {
    pub kind: [u8; N * N * N],
    /// Sky light in the high half, block light in the low one.
    pub light: [u8; N * N * N],
    pub state: [u16; N * N * N],
    /// 6 × 6 × 5 biome cells (y, z, x), from one before the section.
    pub biome: [u8; 180],
}

impl Cells {
    pub fn new() -> Box<Cells> {
        Box::new(Cells { kind: [K_MISSING; N * N * N], light: [0; N * N * N], state: [0; N * N * N], biome: [0; 180] })
    }
}

/// Chunks by position: a 32 × 32 window that wraps around, which is wider than any view distance
/// this client asks for. Finding one is an index, not a hash.
pub struct Grid<T> {
    slots: Vec<Option<((i32, i32), T)>>,
}

impl<T> Default for Grid<T> {
    fn default() -> Grid<T> {
        Grid::new()
    }
}

impl<T> Grid<T> {
    const SIDE: i32 = 32;

    pub fn new() -> Grid<T> {
        Grid { slots: (0..Self::SIDE * Self::SIDE).map(|_| None).collect() }
    }

    fn slot(x: i32, z: i32) -> usize {
        ((x & (Self::SIDE - 1)) * Self::SIDE + (z & (Self::SIDE - 1))) as usize
    }

    pub fn get(&self, x: i32, z: i32) -> Option<&T> {
        self.slots[Self::slot(x, z)].as_ref().filter(|(k, _)| *k == (x, z)).map(|(_, t)| t)
    }

    pub fn get_mut(&mut self, x: i32, z: i32) -> Option<&mut T> {
        self.slots[Self::slot(x, z)].as_mut().filter(|(k, _)| *k == (x, z)).map(|(_, t)| t)
    }

    pub fn contains(&self, x: i32, z: i32) -> bool {
        self.get(x, z).is_some()
    }

    /// Puts a chunk in, in place of any other that has its slot (one 32 chunks away, long gone).
    pub fn insert(&mut self, x: i32, z: i32, t: T) -> Option<T> {
        self.slots[Self::slot(x, z)].replace(((x, z), t)).map(|(_, t)| t)
    }

    pub fn remove(&mut self, x: i32, z: i32) -> Option<T> {
        self.get(x, z)?;
        self.slots[Self::slot(x, z)].take().map(|(_, t)| t)
    }

    pub fn iter(&self) -> impl Iterator<Item = ((i32, i32), &T)> {
        self.slots.iter().flatten().map(|(k, t)| (*k, t))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = ((i32, i32), &mut T)> {
        self.slots.iter_mut().flatten().map(|(k, t)| (*k, t))
    }

    /// Takes everything out.
    pub fn drain(&mut self) -> impl Iterator<Item = T> + '_ {
        self.slots.iter_mut().filter_map(Option::take).map(|(_, t)| t)
    }
}

/// Which faces of a section see each other through it: for each face, a bit per face.
pub type Sight = [u8; 6];
pub const OPEN: Sight = [0x3F; 6];

/// Fills each connected space of non-solid blocks in a section and notes the faces it reaches
/// (VisGraph). Rows of 16 blocks are bits, so a space spreads a row at a time.
fn sight(blocks: &[u16; 4096], kinds: &[u8]) -> Sight {
    let mut open = [0u16; 256];
    let mut solid = 0;
    for (row, bits) in blocks.chunks_exact(16).zip(&mut open) {
        for (x, b) in row.iter().enumerate() {
            if kinds.get(*b as usize).copied().unwrap_or(K_SOLID) == K_SOLID {
                solid += 1;
            } else {
                *bits |= 1 << x;
            }
        }
    }
    // Too few to wall anything off.
    if solid < 256 {
        return OPEN;
    }
    let mut sight = [0u8; 6];
    let mut stack: Vec<(usize, u16)> = Vec::new();
    for first in 0..256 {
        while open[first] != 0 {
            let mut faces = 0u8;
            stack.push((first, open[first] & open[first].wrapping_neg()));
            while let Some((row, mut bits)) = stack.pop() {
                bits &= open[row];
                if bits == 0 {
                    continue;
                }
                loop {
                    let wider = (bits | bits << 1 | bits >> 1) & open[row];
                    if wider == bits {
                        break;
                    }
                    bits = wider;
                }
                open[row] &= !bits;
                let (y, z) = (row >> 4, row & 15);
                faces |= u8::from(y == 15) | u8::from(y == 0) << 1 | u8::from(bits & 0x8000 != 0) << 2 | u8::from(bits & 1 != 0) << 3;
                faces |= u8::from(z == 15) << 4 | u8::from(z == 0) << 5;
                if y < 15 {
                    stack.push((row + 16, bits));
                }
                if y > 0 {
                    stack.push((row - 16, bits));
                }
                if z < 15 {
                    stack.push((row + 1, bits));
                }
                if z > 0 {
                    stack.push((row - 1, bits));
                }
            }
            for (f, s) in sight.iter_mut().enumerate() {
                if faces & 1 << f != 0 {
                    *s |= faces;
                }
            }
        }
    }
    sight
}
