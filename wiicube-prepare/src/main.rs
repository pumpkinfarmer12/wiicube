//! Builds `blocks.pack` for the Wii U app from the game resources Horizon prepared from the
//! player's own Java Edition install (`horizon-prepare`). The pack goes on the SD card, so the app
//! itself carries nothing of Mojang's.
//!
//! ```text
//! wiicube-prepare [RESOURCES_DIR] [OUT_FILE]
//! ```
//!
//! RESOURCES_DIR is what `horizon-prepare` wrote (Horizon's `.local/horizon-client/26.3`); without it the
//! environment variable `HORIZON_RESOURCES` says. OUT_FILE defaults to `packs/blocks.pack` in this
//! repository; `sounds.pack` goes beside it. Both belong in `wiiu/wiicube/` on the SD card.
//!
//! The pack holds: for every block state, how it is drawn (a kind, a tint, what hides it, its
//! liquid, and the baked model parts it is made of); every biome's colours and every dimension
//! type's light; every state's physics (light emission and dampening, hardness, friction, outline
//! and collision boxes); entity sizes; item names; the block textures as a 16×16 RGBA array with
//! every mip level; and one image with the font, the HUD's sprites and an icon for every item. See
//! `src/pack.rs` in the app for the byte layout; both sides are big-endian. Single player's world data
//! goes into `world/` beside them (see `world.rs`).

mod atlas;
mod entities;
mod fixtures;
mod icons;
mod models;
mod pictures;
#[cfg(test)]
mod poses;
mod sounds;
mod species;
mod world;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use models::{Model, Models, Pick, Quad};

const MAGIC: &[u8; 4] = b"HZWB";
const VERSION: u32 = 12;
pub const SIZE: usize = 16;
const MIPS: usize = 5;

// Kinds, as the app reads them.
const AIR: u8 = 0;
const SOLID: u8 = 1;
const CUBE: u8 = 2;
const MODEL: u8 = 3;

// Tints: an index into the app's colour table (0 is none).
const TINT_GRASS: u8 = 1;
const TINT_FOLIAGE: u8 = 2;
const TINT_WATER: u8 = 3;
const TINT_SPRUCE: u8 = 4;
const TINT_BIRCH: u8 = 5;
const TINT_LILY: u8 = 6;
const TINT_REDSTONE: u8 = 7;
const TINT_STEM: u8 = 8;
const TINT_LITTER: u8 = 9;

/// Faces in the app's order: up, down, east (+x), west (-x), south (+z), north (-z).
pub const DIRS: [&str; 6] = ["up", "down", "east", "west", "south", "north"];

const AIR_LIKE: [&str; 6] = ["air", "cave_air", "void_air", "barrier", "light", "structure_void"];

#[derive(Clone, Default)]
struct Look {
    kind: u8,
    tint: u8,
    /// Faces between blocks of one group are hidden (glass by the same glass, leaves by leaves).
    group: u16,
    /// 0 none, else 1 water or 2 lava | amount (1..8) << 2 | falling << 6.
    fluid: u8,
    parts: Vec<u16>,
    /// The parts are alternatives: one is drawn, by where the block is.
    one_of: bool,
    /// Plants stand a little off the middle: 1 sideways, 2 and lower.
    offset: u8,
    /// The texture of its crumbs.
    particle: u16,
    /// What the game's code draws there, by number from 1.
    fixture: u16,
}

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn strip(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

pub struct Textures {
    root: PathBuf,
    pub layers: Vec<[u8; SIZE * SIZE * 4]>,
    index: HashMap<String, u16>,
    pub translucent: Vec<bool>,
}

impl Textures {
    fn new(root: PathBuf) -> Textures {
        // Layer 0: the missing texture, magenta and black.
        let mut missing = [0u8; SIZE * SIZE * 4];
        for (i, p) in missing.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % SIZE, i / SIZE);
            let on = (x / 8 + y / 8) % 2 == 0;
            p.copy_from_slice(if on { &[248, 0, 248, 255] } else { &[0, 0, 0, 255] });
        }
        Textures { root, layers: vec![missing], index: HashMap::new(), translucent: vec![false] }
    }

    /// The layer of a texture ("minecraft:block/stone"); 0 if it can't be read.
    pub fn layer(&mut self, id: &str) -> u16 {
        let id = strip(id).to_string();
        if let Some(&l) = self.index.get(&id) {
            return l;
        }
        let layer = match self.load(&id) {
            Some(px) => {
                // Translucent when over a third of its texels are neither clear nor opaque.
                let partial = px.chunks_exact(4).filter(|p| p[3] > 16 && p[3] < 240).count();
                self.translucent.push(partial * 3 > SIZE * SIZE);
                self.layers.push(px);
                (self.layers.len() - 1) as u16
            }
            None => 0,
        };
        self.index.insert(id, layer);
        layer
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every texture in use that is a file, with its layer.
    fn names(&self) -> Vec<(String, u16)> {
        self.index.iter().filter(|(n, l)| **l != 0 && !n.contains(['@', '#'])).map(|(n, l)| (n.clone(), *l)).collect()
    }

    /// A still texture with more than 16 texels a side: its pixels, and how many it is wide.
    pub fn large(&self, id: &str) -> Option<(Vec<u8>, usize)> {
        let path = self.root.join("textures").join(format!("{}.png", strip(id)));
        let (px, w) = read_rgba(&path)?;
        (w > SIZE && !path.with_extension("png.mcmeta").exists()).then_some((px, w))
    }

    /// A layer made of a piece of another texture, by name.
    pub fn piece(&mut self, name: &str, texel: impl Fn(usize, usize) -> [u8; 4]) -> u16 {
        if let Some(&l) = self.index.get(name) {
            return l;
        }
        let mut px = [0u8; SIZE * SIZE * 4];
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&texel(i % SIZE, i / SIZE));
        }
        self.layers.push(px);
        self.translucent.push(false);
        let layer = (self.layers.len() - 1) as u16;
        self.index.insert(name.into(), layer);
        layer
    }

    /// The first 16×16 frame, RGBA (an animated texture is a strip of frames).
    pub fn load(&self, id: &str) -> Option<[u8; SIZE * SIZE * 4]> {
        let path = self.root.join("textures").join(format!("{}.png", strip(id)));
        let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).ok()?));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let (ct, _) = reader.output_color_type();
        let (w, step) = (info.width as usize, ct.samples());
        let mut out = [0u8; SIZE * SIZE * 4];
        for y in 0..SIZE {
            for x in 0..SIZE {
                // Nearest sampling of the top square, for textures that aren't 16 wide. Flowing
                // liquids are the same 16 texels over and over: one lot of them.
                let whole = if id.ends_with("_flow") { SIZE } else { w };
                let (sx, sy) = (x * whole / SIZE, y * whole / SIZE);
                let p = &buf[(sy * w + sx) * step..][..step];
                let rgba = match ct {
                    png::ColorType::Rgba => [p[0], p[1], p[2], p[3]],
                    png::ColorType::Rgb => [p[0], p[1], p[2], 255],
                    png::ColorType::GrayscaleAlpha => [p[0], p[0], p[0], p[1]],
                    png::ColorType::Grayscale => [p[0], p[0], p[0], 255],
                    png::ColorType::Indexed => return None,
                };
                out[(y * SIZE + x) * 4..][..4].copy_from_slice(&rgba);
            }
        }
        Some(out)
    }
}

/// Mip level `level` of a layer, averaging 2×2 blocks weighted by alpha.
fn mip(base: &[u8; SIZE * SIZE * 4], level: usize) -> Vec<u8> {
    let (n, k) = (SIZE >> level, 1 << level);
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let (mut sum, mut alpha) = ([0f64; 3], 0f64);
            for dy in 0..k {
                for dx in 0..k {
                    let p = &base[((y * k + dy) * SIZE + x * k + dx) * 4..][..4];
                    let a = p[3] as f64;
                    for c in 0..3 {
                        sum[c] += p[c] as f64 * a;
                    }
                    alpha += a;
                }
            }
            let px = &mut out[(y * n + x) * 4..][..4];
            for c in 0..3 {
                px[c] = if alpha > 0.0 { (sum[c] / alpha).round() as u8 } else { 0 };
            }
            px[3] = (alpha / (k * k) as f64).round() as u8;
        }
    }
    out
}

/// The block's tint, for faces with a tintindex.
fn tint_of(name: &str) -> u8 {
    match name {
        "water" | "bubble_column" | "water_cauldron" => TINT_WATER,
        "spruce_leaves" => TINT_SPRUCE,
        "birch_leaves" => TINT_BIRCH,
        "lily_pad" => TINT_LILY,
        "redstone_wire" => TINT_REDSTONE,
        "pumpkin_stem" | "melon_stem" | "attached_pumpkin_stem" | "attached_melon_stem" => TINT_STEM,
        "leaf_litter" => TINT_LITTER,
        _ if name.ends_with("_leaves") || name == "vine" => TINT_FOLIAGE,
        _ => TINT_GRASS,
    }
}

/// The liquid in a state: water and lava by level, and the blocks that stand in water.
fn fluid_of(name: &str, props: &serde_json::Map<String, Value>) -> u8 {
    let source = |kind: u8| kind | 8 << 2;
    match name {
        "water" | "lava" => {
            let kind = if name == "water" { 1 } else { 2 };
            match props.get("level").and_then(Value::as_str).and_then(|l| l.parse::<u8>().ok()).unwrap_or(0) {
                0 => source(kind),
                l if l >= 8 => source(kind) | 1 << 6,
                l => kind | (8 - l) << 2,
            }
        }
        "bubble_column" | "kelp" | "kelp_plant" | "seagrass" | "tall_seagrass" => source(1),
        _ if props.get("waterlogged").and_then(Value::as_str) == Some("true") => source(1),
        _ => 0,
    }
}

/// Baked models, one per (model, turn): parts that states share.
#[derive(Default)]
struct Parts {
    index: HashMap<Pick, u16>,
    /// The same quads from different picks are one part.
    same: HashMap<String, u16>,
    quads: Vec<Vec<Quad>>,
}

impl Parts {
    fn add(&mut self, quads: Vec<Quad>) -> u16 {
        assert!(self.quads.len() < 65536, "too many model parts");
        let next = self.quads.len() as u16;
        let part = *self.same.entry(format!("{quads:?}")).or_insert(next);
        if part == next {
            self.quads.push(quads);
        }
        part
    }
}

fn boxes_of(v: Option<&Value>) -> Vec<[f64; 6]> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let v: Vec<f64> = b.as_array()?.iter().filter_map(Value::as_f64).collect();
            <[f64; 6]>::try_from(v).ok()
        })
        .collect()
}

pub fn put_name(pack: &mut Vec<u8>, name: &str) {
    let b = &name.as_bytes()[..name.len().min(255)];
    pack.push(b.len() as u8);
    pack.extend_from_slice(b);
}

/// A registry's names by protocol id.
fn registry(registries: &Value, name: &str) -> Vec<String> {
    let entries = registries[name]["entries"].as_object().unwrap_or_else(|| panic!("registry {name}"));
    let mut by_id: Vec<(u64, String)> = entries.iter().filter_map(|(k, v)| Some((v["protocol_id"].as_u64()?, k.clone()))).collect();
    by_id.sort();
    assert!(by_id.iter().enumerate().all(|(i, (id, _))| i as u64 == *id), "{name} has gaps");
    by_id.into_iter().map(|(_, n)| n).collect()
}

fn main() {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut args = std::env::args().skip(1);
    let told = args.next().or_else(|| std::env::var("HORIZON_RESOURCES").ok()).filter(|p| !p.is_empty());
    let Some(resources) = told.map(PathBuf::from) else {
        eprintln!("usage: wiicube-prepare RESOURCES_DIR [OUT_FILE]   (dev.sh packs does all of it)");
        std::process::exit(2);
    };
    let out = args.next().map(PathBuf::from).unwrap_or_else(|| here.join("../packs/blocks.pack"));
    if let Some(folder) = out.parent() {
        fs::create_dir_all(folder).expect("make the folder for the packs");
    }
    let definitions = read_json(&resources.join("render-definitions.json")).unwrap_or_else(|| {
        eprintln!("no prepared game resources at {} (run horizon-prepare first)", resources.display());
        std::process::exit(1);
    });
    let states_json = read_json(&resources.join("model-states.json")).expect("model-states.json");
    let facts = read_json(&resources.join("gameplay-facts.json")).expect("gameplay-facts.json");
    let facts = facts["states"].as_array().expect("gameplay facts states");
    let registries = read_json(&resources.join("registries.json")).expect("registries.json");
    let assets = resources.join("assets/minecraft");
    let mut models = Models { root: assets.clone(), cache: HashMap::new() };
    let mut textures = Textures::new(assets.clone());

    let blocks = definitions.as_object().expect("render-definitions.json is an object");
    let count = facts.len();
    let mut looks = vec![Look::default(); count];
    let mut kinds = [0usize; 4];
    let mut parts = Parts::default();
    let mut resolved: HashMap<String, Model> = HashMap::new();
    let empty = serde_json::Map::new();
    let dump = std::env::var("HZ_DUMP").unwrap_or_default();
    let mut bare = Vec::new();
    let shapes = read_json(&resources.join("entity-models.json")).expect("entity-models.json");
    let mut entities = entities::Entities::default();
    let mut fixtures: Vec<Vec<u8>> = Vec::new();
    for (group, (name, def)) in blocks.iter().enumerate() {
        let short = strip(name);
        let blockstate = read_json(&assets.join(format!("blockstates/{short}.json")));
        let ids: Vec<usize> = def["states"].as_array().unwrap().iter().filter_map(Value::as_u64).map(|v| v as usize).collect();
        let props = states_json.get(name).and_then(|s| s.get("states")).and_then(Value::as_array);
        let rule = def.get("rule").and_then(Value::as_str).unwrap_or("");
        for (i, &id) in ids.iter().enumerate() {
            let p = props.and_then(|p| p.get(i)).and_then(Value::as_object).unwrap_or(&empty);
            let fluid = fluid_of(short, p);
            let mut look = Look { tint: tint_of(short), fluid, ..Look::default() };
            if let Some(f) = fixtures::fixture(&shapes, &assets, short, p, &mut entities) {
                let n = fixtures.iter().position(|o| *o == f).unwrap_or_else(|| {
                    fixtures.push(f);
                    fixtures.len() - 1
                });
                look.fixture = n as u16 + 1;
            }
            if !AIR_LIKE.contains(&short) && rule != "liquid" {
                let (picks, one_of) = blockstate.as_ref().map(|b| models::picks(b, p)).unwrap_or_default();
                look.one_of = one_of && picks.len() > 1;
                for pick in picks {
                    if look.particle == 0 {
                        let model = resolved.entry(pick.model.clone()).or_insert_with(|| models.resolve(&pick.model));
                        look.particle = model.texture("#particle").or_else(|| model.texture("#all")).map_or(0, |t| textures.layer(&t));
                    }
                    let part = if let Some(&part) = parts.index.get(&pick) {
                        part
                    } else {
                        let model = resolved.entry(pick.model.clone()).or_insert_with(|| models.resolve(&pick.model)).clone();
                        let mut quads = models::bake(&model, pick.turn.map(f64::from), pick.uvlock, &mut textures);
                        if quads.is_empty() && let Some(tex) = model.texture("#particle") {
                            // Drawn by the game's code.
                            if look.fixture != 0 {
                                continue;
                            }
                            // The end's portals are stars in the dark.
                            if matches!(short, "end_portal" | "end_gateway") {
                                let stars = read_rgba(&assets.join("textures/entity/end_portal/end_portal.png"));
                                let layer = textures.piece("stars", |x, y| {
                                    let p = stars.as_ref().map_or(0, |(px, w)| u32::from(px[((y * 5 % w) * w + x * 5) * 4 + 1]));
                                    [(6 + p / 3).min(255) as u8, (24 + p / 2 + (x * 7 + y * 13) as u32 % 11).min(255) as u8, (30 + p * 2 / 3).min(255) as u8, 255]
                                });
                                let top = if short == "end_portal" { 12.0 } else { 16.0 };
                                let mut quads = models::plain_box([0.0, if top < 16.0 { 6.0 } else { 0.0 }, 0.0], [16.0, top, 16.0], "block/stone", &mut textures);
                                quads.iter_mut().for_each(|q| q.layer = layer);
                                let part = parts.add(quads);
                                look.parts.push(part);
                                continue;
                            }
                            // The rest as their outline, plainly.
                            for b in boxes_of(facts[id].get("outline")) {
                                let b = b.map(|v| v * 16.0);
                                quads.extend(models::plain_box([b[0], b[1], b[2]], [b[3], b[4], b[5]], &tex, &mut textures));
                            }
                            if bare.last() != Some(&short) {
                                bare.push(short);
                            }
                            // Outlines differ by state where models don't: not shared.
                            let part = parts.add(quads);
                            look.parts.push(part);
                            continue;
                        }
                        let part = parts.add(quads);
                        parts.index.insert(pick, part);
                        part
                    };
                    look.parts.push(part);
                }
            }
            if facts[id].get("offset").and_then(Value::as_bool) == Some(true) {
                // StateFacts.max_offset: how far sideways, and how far down.
                look.offset = match short {
                    "short_grass" | "fern" | "short_dry_grass" | "tall_dry_grass" => 2,
                    "pointed_dripstone" | "sulfur_spike" => 3,
                    "small_dripleaf" => 4,
                    _ => 1,
                };
            }
            look.parts.retain(|p| !parts.quads[*p as usize].is_empty());
            let solid = facts[id].get("solid_render").and_then(Value::as_bool).unwrap_or(false);
            look.kind = match (look.parts.is_empty() && fluid == 0 && look.fixture == 0, rule) {
                (true, _) => AIR,
                _ if solid => SOLID,
                (_, "leaves" | "same_block") => CUBE,
                _ => MODEL,
            };
            look.group = match rule {
                "leaves" => 1,
                _ => group as u16 + 2,
            };
            if dump.split(',').any(|d| d == short) {
                let quads: usize = look.parts.iter().map(|p| parts.quads[*p as usize].len()).sum();
                println!("{short} {p:?}: kind {} tint {} fluid {:#x} {} parts {quads} quads", look.kind, look.tint, look.fluid, look.parts.len());
            }
            kinds[look.kind as usize] += 1;
            looks[id] = look;
        }
    }
    // The cracks of a block being broken, one after the other.
    let cracks: [u16; 10] = std::array::from_fn(|i| textures.layer(&format!("block/destroy_stage_{i}")));
    let liquid = ["water_still", "water_flow", "lava_still", "lava_flow"].map(|t| textures.layer(&format!("block/{t}")));

    let mut pack = Vec::new();
    pack.extend_from_slice(MAGIC);
    for v in [VERSION, count as u32, 0, SIZE as u32, MIPS as u32] {
        pack.extend_from_slice(&v.to_be_bytes());
    }
    let fire = ["fire_0", "fire_1"].map(|t| textures.layer(&format!("block/{t}")));
    for l in liquid.into_iter().chain(cracks).chain(fire) {
        pack.extend_from_slice(&l.to_be_bytes());
    }
    // States, each naming a run of part numbers; equal runs are kept once.
    let mut runs: HashMap<Vec<u16>, u32> = HashMap::new();
    let mut part_numbers: Vec<u16> = Vec::new();
    for l in &looks {
        let start = *runs.entry(l.parts.clone()).or_insert_with(|| {
            let at = part_numbers.len() as u32;
            part_numbers.extend(&l.parts);
            at
        });
        pack.extend_from_slice(&[l.kind, l.tint]);
        pack.extend_from_slice(&l.group.to_be_bytes());
        pack.extend_from_slice(&[l.fluid, l.parts.len() as u8]);
        pack.extend_from_slice(&start.to_be_bytes());
        pack.extend_from_slice(&[u8::from(l.one_of), l.offset]);
        pack.extend_from_slice(&l.particle.to_be_bytes());
        pack.extend_from_slice(&l.fixture.to_be_bytes());
    }
    pack.extend_from_slice(&(part_numbers.len() as u32).to_be_bytes());
    for p in &part_numbers {
        pack.extend_from_slice(&p.to_be_bytes());
    }
    pack.extend_from_slice(&(parts.quads.len() as u32).to_be_bytes());
    for q in &parts.quads {
        pack.extend_from_slice(&(q.len() as u16).to_be_bytes());
    }
    for q in parts.quads.iter().flatten() {
        put_quad(&mut pack, q);
    }
    println!(
        "models: {} parts, {} quads, {} part runs; drawn as plain boxes: {} blocks",
        parts.quads.len(),
        parts.quads.iter().map(Vec::len).sum::<usize>(),
        runs.len(),
        bare.len()
    );

    let biomes = biomes(&resources, &assets, &registry(&registries, "minecraft:particle_type"));
    pack.extend_from_slice(&(biomes.len() as u32).to_be_bytes());
    for (name, colors, falls, more) in &biomes {
        put_name(&mut pack, name);
        for c in colors {
            pack.extend_from_slice(c);
        }
        pack.push(*falls);
        pack.extend(more);
    }
    let dimensions = dimensions(&resources);
    pack.extend_from_slice(&(dimensions.len() as u32).to_be_bytes());
    for (name, min_y, height, sky, ambient) in &dimensions {
        put_name(&mut pack, name);
        pack.extend_from_slice(&min_y.to_be_bytes());
        pack.extend_from_slice(&height.to_be_bytes());
        pack.push(u8::from(*sky));
        pack.extend_from_slice(&ambient.to_be_bytes());
    }
    let mut collision = collision_boxes(&resources.join("cached-collision.nbt"), count);
    // Which of the block lists that tools' rules name each block is in: a bit each.
    let components = read_json(&resources.join("items.json")).expect("items.json");
    // Each tag's own file, as text.
    let mut tags = read_json(&resources.join("block-tags.json")).expect("block-tags.json");
    for t in tags.as_object_mut().unwrap().values_mut() {
        if let Some(parsed) = t.as_str().and_then(|s| serde_json::from_str(s).ok()) {
            *t = parsed;
        }
    }
    let lists = tool_lists(&components);
    let mut in_lists = vec![0u32; count];
    let mut answers = vec![false; count];
    let mut menus = vec![false; count];
    let mut climbable = vec![false; count];
    let mut odd = vec![0u8; count];
    let ladders = Value::from("#minecraft:climbable");
    for (name, def) in blocks {
        let mask = lists.iter().enumerate().filter(|(_, l)| in_list(&tags, l, name, 0)).fold(0, |m, (i, _)| m | 1 << i);
        let props = states_json.get(name).and_then(|s| s.get("states")).and_then(Value::as_array);
        for (i, id) in def["states"].as_array().unwrap().iter().filter_map(Value::as_u64).enumerate() {
            let short = strip(name);
            let is = |k: &str, v: &str| props.and_then(|p| p.get(i)?.get(k)?.as_str()) == Some(v);
            // What it does to whoever is in or on it (the app's pack::Odd).
            odd[id as usize] = match short {
                "slime_block" => 1,
                "shelf_mushroom" => 2,
                // Beds by the way they face: south, west, north, east.
                n if n.ends_with("_bed") => {
                    let way = ["south", "west", "north", "east"].iter().position(|w| is("facing", w)).unwrap_or(0) as u8;
                    if n == "straw_bed" { 16 + way } else { 12 + way }
                }
                "honey_block" => 4,
                "nether_portal" => 20,
                "cobweb" => 5,
                "sweet_berry_bush" => 6,
                "powder_snow" => 7,
                "scaffolding" if is("bottom", "true") && !is("distance", "0") => 9,
                "scaffolding" => 8,
                "bubble_column" if is("drag", "true") => 11,
                "bubble_column" => 10,
                n if n.ends_with("rail") => {
                    let shapes = ["north_south", "east_west", "ascending_east", "ascending_west", "ascending_north", "ascending_south", "south_east", "south_west", "north_west", "north_east"];
                    24 + shapes.iter().position(|w| is("shape", w)).unwrap_or(0) as u8
                }
                _ => 0,
            };
            // Shapes that depend on more than the state, which the table leaves out: as they are to
            // someone standing on them (DynamicSupport).
            let outline = || boxes_of(facts[id as usize].get("outline")).into_iter().map(|b| b.map(halves)).collect();
            match short {
                "pointed_dripstone" | "sulfur_spike" => collision[id as usize] = outline(),
                "bamboo" => collision[id as usize] = vec![[13, 0, 13, 19, 32, 19]],
                n if n.ends_with("shulker_box") => collision[id as usize] = vec![[0, 0, 0, 32, 32, 32]],
                "scaffolding" => collision[id as usize] = vec![[0, 28, 0, 32, 32, 32], [0, 0, 0, 4, 32, 4], [28, 0, 0, 32, 32, 4], [28, 0, 28, 32, 32, 32], [0, 0, 28, 4, 32, 32]],
                _ => {}
            }
            in_lists[id as usize] = mask;
            answers[id as usize] = answers_use(strip(name));
            menus[id as usize] = opens_menu(strip(name));
            climbable[id as usize] = in_list(&tags, &ladders, name, 0);
        }
    }
    println!("{} states can be climbed", climbable.iter().filter(|c| **c).count());
    println!("{} of {count} states are in one of the tools' {} block lists", in_lists.iter().filter(|l| **l != 0).count(), lists.len());
    // What blocks sound like: break, step, place, hit and fall by the sound events' numbers, volume
    // and pitch; each state names one of these.
    let sounds = registry(&registries, "minecraft:sound_event");
    let sound_at: HashMap<&str, u16> = sounds.iter().enumerate().map(|(i, n)| (n.as_str(), i as u16)).collect();
    let mut sound_types: Vec<Vec<u8>> = Vec::new();
    let sound_of: Vec<u8> = facts
        .iter()
        .map(|f| {
            let mut t = Vec::new();
            for k in ["break", "step", "place", "hit", "fall"] {
                let id = f["sound"][k]["id"].as_str().and_then(|n| sound_at.get(n)).copied().unwrap_or(u16::MAX);
                t.extend_from_slice(&id.to_be_bytes());
            }
            for k in ["volume", "pitch"] {
                t.extend_from_slice(&(f["sound"][k].as_f64().unwrap_or(1.0) as f32).to_be_bytes());
            }
            sound_types.iter().position(|o| *o == t).unwrap_or_else(|| {
                sound_types.push(t);
                sound_types.len() - 1
            }) as u8
        })
        .collect();
    assert!(sound_types.len() <= 256);
    pack.extend_from_slice(&(sound_types.len() as u32).to_be_bytes());
    pack.extend(sound_types.iter().flatten());
    for (id, f) in facts.iter().enumerate() {
        let num = |k: &str| f.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let flag = |k: &str| f.get(k).and_then(Value::as_bool).unwrap_or(false);
        pack.push(num("emission") as u8);
        pack.push(num("dampening") as u8);
        pack.push(u8::from(flag("requires_tool")) | u8::from(flag("replaceable")) << 1 | u8::from(flag("liquid")) << 2 | u8::from(answers[id]) << 3 | u8::from(climbable[id]) << 4 | u8::from(menus[id]) << 5);
        pack.extend_from_slice(&(num("hardness") as f32).to_be_bytes());
        pack.extend_from_slice(&(f.get("friction").and_then(Value::as_f64).unwrap_or(0.6) as f32).to_be_bytes());
        pack.extend_from_slice(&in_lists[id].to_be_bytes());
        pack.push(sound_of[id]);
        for k in ["speed_factor", "jump_factor"] {
            pack.push((f.get(k).and_then(Value::as_f64).unwrap_or(1.0) * 100.0).round() as u8);
        }
        pack.push(odd[id]);
        pack.push(if flag("outline_offset") { looks[id].offset } else { 0 });
        let outline: Vec<[u8; 6]> = boxes_of(f.get("outline")).into_iter().take(16).map(|b| b.map(halves)).collect();
        for list in [&outline, &collision[id]] {
            pack.push(list.len() as u8);
            for b in list.iter() {
                pack.extend_from_slice(b);
            }
        }
    }
    // Entity types by protocol id: width, height (floats), a category, and what it is drawn with.
    let types = read_json(&resources.join("entity-types.json")).expect("entity-types.json");
    let names = registry(&registries, "minecraft:entity_type");
    let items = registry(&registries, "minecraft:item");
    let item_number = |n: &str| items.iter().position(|i| strip(i) == n).map(|i| i as u16);
    pack.extend_from_slice(&(names.len() as u32).to_be_bytes());
    for name in &names {
        let t = &types[name.as_str()];
        let category = match (name.as_str(), t["category"].as_str()) {
            ("minecraft:player", _) => 3u8,
            (_, Some("monster")) => 1,
            (_, Some("creature" | "ambient" | "axolotls" | "underground_water_creature" | "water_creature" | "water_ambient")) => 2,
            _ => 0,
        };
        pack.extend_from_slice(&(t["width"].as_f64().unwrap_or(0.5) as f32).to_be_bytes());
        pack.extend_from_slice(&(t["height"].as_f64().unwrap_or(0.5) as f32).to_be_bytes());
        pack.push(category);
        put_name(&mut pack, strip(name));
        let food = food(&resources, strip(name), &item_number);
        pack.push(food.len() as u8);
        food.iter().for_each(|i| pack.extend_from_slice(&i.to_be_bytes()));
        pack.extend(entities.describe(&shapes, &assets, name, &item_number));
    }
    let mut more = entities.worn(&shapes, &assets);
    more.extend(entities::animations(&read_json(&resources.join("mob-data.json")).expect("mob-data.json")));
    // Banners' patterns: the flag of a standing one and of one on a wall; and players' heads.
    let mut patterns: Vec<String> = fs::read_dir(assets.join("textures/entity/banner"))
        .expect("banner patterns")
        .filter_map(|f| Some(f.ok()?.file_name().to_str()?.strip_suffix(".png")?.to_string()))
        .filter(|n| n != "banner_base")
        .collect();
    // What a shield has under its patterns.
    patterns.push("shield_base".into());
    patterns.sort();
    more.extend_from_slice(&(patterns.len() as u16).to_be_bytes());
    for n in &patterns {
        put_name(&mut more, n);
        for flag in ["standing_banner#flag", "wall_banner#flag"] {
            more.extend_from_slice(&entities.model(&shapes, &assets, flag, &format!("entity/banner/{n}")).unwrap_or(0xFFFF).to_be_bytes());
        }
        // And a shield's plate.
        let shield = assets.join(format!("textures/entity/shield/{n}.png")).exists().then(|| entities.model(&shapes, &assets, "shield#main", &format!("entity/shield/{n}"))).flatten();
        more.extend_from_slice(&shield.unwrap_or(0xFFFF).to_be_bytes());
    }
    // A player's head, with the first skin.
    more.extend_from_slice(&entities.model(&shapes, &assets, "player_head#main", "entity/player/slim/alex").unwrap_or(0xFFFF).to_be_bytes());
    more.extend_from_slice(&(fixtures.len() as u16).to_be_bytes());
    fixtures.iter().for_each(|f| more.extend(f));
    // Pictures drawn without a model: paintings (with their size in blocks), beams, the bobber, and
    // where fetched skins go.
    let mut pictures: Vec<(String, [u16; 4])> = Vec::new();
    let mut paintings: Vec<String> = fs::read_dir(assets.join("textures/painting")).expect("paintings").filter_map(|f| Some(f.ok()?.file_name().to_str()?.strip_suffix(".png")?.to_string())).collect();
    paintings.sort();
    let others = [
        "entity/beacon/beacon_beam", "entity/fishing/fishing_hook", "entity/end_portal/end_gateway_beam", "entity/guardian/guardian_beam", "entity/end_crystal/end_crystal_beam",
        "entity/enderdragon/dragon_fireball", "entity/equipment/wings/elytra",
    ];
    for n in paintings.iter().map(|p| format!("painting/{p}")).chain(others.map(String::from)) {
        pictures.push((n.clone(), entities.picture(&assets, &n)));
    }
    // Where capes and trimmed armour go.
    for n in (0..entities::CAPES).map(|i| format!("cape{i}")).chain((0..entities::TRIMMED).map(|i| format!("trim{i}"))) {
        pictures.push((n.clone(), entities.picture(&assets, &format!("room64x32 {n}"))));
    }
    more.extend_from_slice(&(pictures.len() as u16).to_be_bytes());
    for (n, at) in &pictures {
        put_name(&mut more, n);
        at.iter().for_each(|v| more.extend_from_slice(&v.to_be_bytes()));
    }
    more.push(entities::REGISTRIES.len() as u8);
    for (n, list) in entities::REGISTRIES {
        put_name(&mut more, n);
        more.push(list.len() as u8);
        list.iter().for_each(|n| put_name(&mut more, n));
    }
    // What a beacon stands on.
    let bases = ["iron_block", "gold_block", "diamond_block", "emerald_block", "netherite_block"];
    more.push(bases.len() as u8);
    for b in bases {
        more.extend_from_slice(&(blocks[&format!("minecraft:{b}")]["default"].as_u64().unwrap() as u16).to_be_bytes());
    }
    // An item frame's back and the glowing one's, and their edges, then the same round a map: block models.
    for n in ["block/item_frame", "block/glow_item_frame", "block/item_frame_map", "block/glow_item_frame_map"] {
        let quads = models::bake(&models.resolve(n), [0.0; 3], false, &mut textures);
        more.push(quads.len() as u8);
        quads.iter().for_each(|q| put_quad(&mut more, q));
    }
    // The models themselves come here once the items have named theirs.
    let models_at = pack.len();
    // Items by protocol id: the name people see. Their icons follow in the same order.
    let language = language(&assets);
    // After them, what some look like in use: the app finds these by name.
    const IN_USE: [&str; 22] = [
        "bow_pulling_0", "bow_pulling_1", "bow_pulling_2", "crossbow_pulling_0", "crossbow_pulling_1", "crossbow_pulling_2", "crossbow_arrow", "crossbow_firework", "fishing_rod_cast", "shield_blocking",
        "trident_throwing", "tooting_goat_horn", "brush_brushing_0", "brush_brushing_1", "brush_brushing_2", "wooden_spear_in_hand", "stone_spear_in_hand", "copper_spear_in_hand", "iron_spear_in_hand",
        "golden_spear_in_hand", "diamond_spear_in_hand", "netherite_spear_in_hand",
    ];
    let items: Vec<String> = items.into_iter().chain(IN_USE.map(|n| format!("minecraft:{n}"))).collect();
    let in_use = |n: &str| -> Option<Value> {
        IN_USE.contains(&n).then_some(())?;
        let special = |item: &str| {
            let d = read_json(&assets.join(format!("items/{item}.json")))?;
            let m = if item == "trident" { d["model"]["fallback"].clone() } else { d["model"].clone() };
            let mut shown = m["on_true"].clone();
            if shown.get("transformation").is_none() {
                shown["transformation"] = m["transformation"].clone();
            }
            Some(serde_json::json!({ "model": shown }))
        };
        match n {
            "shield_blocking" => special("shield"),
            "trident_throwing" => special("trident"),
            _ => Some(serde_json::json!({ "model": { "type": "minecraft:model", "model": format!("minecraft:item/{n}") } })),
        }
    };
    pack.extend_from_slice(&(items.len() as u32).to_be_bytes());
    // Icons use their own textures: the block array holds only what blocks show.
    let mut icon_textures = Textures::new(assets.clone());
    let mut drawn = Vec::new();
    let mut pictures = pictures::Pictures::default();
    for name in &items {
        let short = strip(name);
        let shown = ["item", "block"].iter().find_map(|k| language.get(format!("{k}.minecraft.{short}"))?.as_str());
        put_name(&mut pack, shown.unwrap_or(short));
        put_name(&mut pack, short);
        // A tool's rules: the list of blocks, its speed (0: says nothing), and whether blocks in it
        // drop something (1 yes, 2 no, 0 says nothing).
        let rules = components[name.as_str()]["minecraft:tool"]["rules"].as_array().cloned().unwrap_or_default();
        // What using it does: 1 places a block, 2 goes on while held, for so many ticks (0: until
        // let go).
        let c = &components[name.as_str()];
        let eaten = c["minecraft:consumable"].as_object().map(|e| e.get("consume_seconds").and_then(Value::as_f64).unwrap_or(1.6));
        let held = eaten.is_some() || !c["minecraft:blocks_attacks"].is_null() || !c["minecraft:kinetic_weapon"].is_null() || ["bow", "crossbow", "trident", "spyglass", "brush", "goat_horn", "bundle"].contains(&short) || short.ends_with("_bundle");
        pack.push(u8::from(blocks.contains_key(name.as_str())) | u8::from(held) << 1 | u8::from(!c["minecraft:food"].is_null() && c["minecraft:food"]["can_always_eat"] != Value::Bool(true)) << 2);
        pack.extend_from_slice(&((eaten.unwrap_or(0.0) * 20.0) as u16).to_be_bytes());
        pack.push(rules.len() as u8);
        for rule in &rules {
            pack.push(lists.iter().position(|l| *l == rule["blocks"]).unwrap() as u8);
            pack.extend_from_slice(&(rule["speed"].as_f64().unwrap_or(0.0) as f32).to_be_bytes());
            pack.push(rule["correct_for_drops"].as_bool().map_or(0, |c| if c { 1 } else { 2 }));
        }
        let definition = in_use(short).or_else(|| read_json(&assets.join(format!("items/{short}.json")))).unwrap_or(Value::Null);
        let outline = blocks.get(name).and_then(|b| b.get("default")?.as_u64()).map(|s| boxes_of(facts[s as usize].get("outline"))).unwrap_or_default();
        let outline: Vec<[f64; 6]> = outline.into_iter().map(|b| b.map(|v| v * 16.0)).collect();
        let icon = icons::icon(&definition, &outline, &shapes, &mut models, &mut icon_textures);
        let held = icons::held(&definition, &icon, &outline, &mut models, &mut textures);
        for v in held.poses.iter().flatten() {
            pack.extend_from_slice(&v.to_be_bytes());
        }
        let special: Vec<(u16, [u8; 3])> = held.special.iter().filter_map(|(l, t, c)| Some((entities.model(&shapes, &assets, l, t)?, *c))).collect();
        if !special.is_empty() {
            // Entity models, in a block's place.
            pack.extend_from_slice(&[255, special.len() as u8]);
            for (m, c) in &special {
                pack.extend_from_slice(&m.to_be_bytes());
                pack.extend_from_slice(c);
            }
            held.place.then(fixtures::M::scaled(1.0 / 16.0, 1.0 / 16.0, 1.0 / 16.0)).write(&mut pack);
        } else if held.flat || held.quads.is_empty() {
            pack.push(0);
            for m in held.mask {
                pack.extend_from_slice(&m.to_be_bytes());
            }
        } else {
            let n = held.quads.len().min(254);
            pack.push(n as u8);
            for (q, tint) in &held.quads[..n] {
                put_quad(&mut pack, q);
                pack.extend_from_slice(tint);
            }
        }
        // How many stack, how long it lasts (0: for ever), and what it is worn as: the armour's
        // place (1 head to 4 feet) and its stuff's number.
        pack.push(c["minecraft:max_stack_size"].as_u64().unwrap_or(64) as u8);
        pack.extend_from_slice(&(c["minecraft:max_damage"].as_u64().unwrap_or(0) as u16).to_be_bytes());
        let worn = &c["minecraft:equippable"];
        let place = ["head", "chest", "legs", "feet"].iter().position(|p| worn["slot"] == *p).map_or(0, |i| i as u8 + 1);
        let stuff = worn["asset_id"].as_str().and_then(|a| entities::ARMOUR.iter().position(|s| *s == strip(a)));
        pack.extend_from_slice(&[if stuff.is_some() { place } else { 0 }, stuff.unwrap_or(0) as u8]);
        // How fast it strikes, on top of the hand's 4 a second.
        let fast = c["minecraft:attribute_modifiers"].as_array().into_iter().flatten().find(|m| m["type"] == "minecraft:attack_speed").and_then(|m| m["amount"].as_f64());
        pack.extend_from_slice(&(fast.unwrap_or(0.0) as f32).to_be_bytes());
        // What it sounds like put down.
        pack.push(blocks.get(name).and_then(|b| b["default"].as_u64()).map_or(0, |s| sound_of[s as usize]));
        // The state it puts down, where it is always the same: shown before the server answers.
        let placed = blocks.get(name).filter(|b| b["states"].as_array().is_some_and(|s| s.len() == 1)).and_then(|b| b["default"].as_u64()).unwrap_or(0);
        pack.extend_from_slice(&(placed as u16).to_be_bytes());
        // The colour of its name, and what its box says it does when used or worn.
        let rarity = match c["minecraft:rarity"].as_str() {
            Some("uncommon") => b'e',
            Some("rare") => b'b',
            Some("epic") => b'd',
            _ => b'f',
        };
        pack.push(rarity);
        let mut lines = attributes(c, &language);
        if short == "spawner" {
            let say = |k: &str| language[format!("block.minecraft.spawner.{k}")].as_str().unwrap_or("");
            lines.extend([String::new(), format!("§7{}", say("desc1")), format!("§9 {}", say("desc2"))]);
        }
        for lines in [about(short, c, &language), lines] {
            pack.push(lines.len() as u8);
            for l in &lines {
                put_name(&mut pack, l);
            }
        }
        pictures.recipe(&definition, &pictures::sides(&definition, &shapes, &mut models), &mut models, &mut pack);
        // Some shine by themselves.
        pack.push(u8::from(c["minecraft:enchantment_glint_override"] == Value::Bool(true)));
        drawn.push(icon);
    }
    creative(&resources, &items, &registries, &mut pack);
    let mut bodies = Vec::new();
    entities.write(&mut bodies);
    bodies.extend(more);
    pack.splice(models_at..models_at, bodies);
    let blank: Vec<&str> = items.iter().zip(&drawn).filter(|(_, i)| i.chunks_exact(4).all(|p| p[3] == 0)).map(|(n, _)| strip(n)).collect();
    println!("{} entity types, {} items; blank icons: {blank:?}", names.len(), items.len());
    // The words of messages the server sends as keys ("multiplayer.player.joined").
    let words: Vec<(&String, &str)> = language
        .as_object()
        .unwrap()
        .iter()
        .filter(|(k, _)| !["subtitles.", "mco.", "selectWorld.", "debug.", "telemetry.", "narrat", "test", "structure_block.", "jigsaw", "createWorld", "upgradeWorld.", "datapack", "dataPack", "snbt."].iter().any(|p| k.starts_with(p)))
        .filter_map(|(k, v)| Some((k, v.as_str()?)))
        .filter(|(k, _)| k.len() < 256)
        .collect();
    pack.extend_from_slice(&(words.len() as u32).to_be_bytes());
    for (k, v) in &words {
        put_name(&mut pack, k);
        pack.extend_from_slice(&(v.len() as u16).to_be_bytes());
        pack.extend_from_slice(v.as_bytes());
    }
    for list in ["minecraft:mob_effect", "minecraft:attribute"] {
        let names = registry(&registries, list);
        pack.extend_from_slice(&(names.len() as u32).to_be_bytes());
        for n in &names {
            put_name(&mut pack, strip(n));
        }
    }
    // Which item each block is, and what statistics there are besides blocks', items' and mobs'.
    let block_names = registry(&registries, "minecraft:block");
    pack.extend_from_slice(&(block_names.len() as u32).to_be_bytes());
    for b in &block_names {
        let state = blocks.get(b).and_then(|b| b["default"].as_u64()).unwrap_or(0) as usize;
        let item = items.iter().position(|i| i == b).or_else(|| {
            let of = facts[state]["item"].as_str()?;
            items.iter().position(|i| i == of)
        });
        pack.extend_from_slice(&(item.unwrap_or(0) as u16).to_be_bytes());
    }
    let counted = registry(&registries, "minecraft:custom_stat");
    pack.extend_from_slice(&(counted.len() as u32).to_be_bytes());
    for c in &counted {
        put_name(&mut pack, strip(c));
    }
    // Particles by type: the pictures each goes through, or shows one of.
    let particles = registry(&registries, "minecraft:particle_type");
    pack.extend_from_slice(&(particles.len() as u32).to_be_bytes());
    for p in &particles {
        put_name(&mut pack, strip(p));
        let shown = read_json(&assets.join(format!("particles/{}.json", strip(p))));
        let shown: Vec<String> = shown.iter().flat_map(|s| s["textures"].as_array().into_iter().flatten()).filter_map(|t| Some(strip(t.as_str()?).to_string())).collect();
        pack.push(shown.len() as u8);
        for t in &shown {
            put_name(&mut pack, &format!("particle/{t}"));
        }
    }
    let particle_at = |n: &str| particles.iter().position(|p| strip(p) == n).map_or(0xFFFF, |i| i as u16);
    let sound_at = |n: &str| sounds.iter().position(|s| strip(s) == n).map_or(0xFFFF, |i| i as u16);
    // What gives off smoke and flames by itself, by state: a number of one of these, 255 for nothing.
    let mut sources: Vec<Vec<u8>> = Vec::new();
    let mut source_of = vec![255u8; count];
    for (name, def) in blocks {
        let props = states_json.get(name).and_then(|s| s.get("states")).and_then(Value::as_array);
        for (i, id) in def["states"].as_array().unwrap().iter().filter_map(Value::as_u64).enumerate() {
            let p = props.and_then(|p| p.get(i)).and_then(Value::as_object).unwrap_or(&empty);
            let (seen, heard) = (ambient(strip(name), p), noise(strip(name), p));
            if seen.is_none() && heard.is_none() {
                continue;
            }
            let (what, at, spread, chance) = seen.unwrap_or((["", ""], [0.5; 3], 0.0, 0.0));
            let mut e = Vec::new();
            for w in what {
                e.extend_from_slice(&if w.is_empty() { 0xFFFF } else { particle_at(w) }.to_be_bytes());
            }
            for v in at.into_iter().chain([spread, chance]) {
                e.extend_from_slice(&v.to_be_bytes());
            }
            // Two sounds with their chances, how loud and how high they can be, and whether there
            // must be air above.
            let (list, volume, pitch) = heard.unwrap_or(([("", 0.0); 2], [0.0; 2], [0.0; 2]));
            for (s, chance) in list {
                e.extend_from_slice(&sound_at(s).to_be_bytes());
                e.extend_from_slice(&f32::to_be_bytes(chance));
            }
            for v in volume.into_iter().chain(pitch) {
                e.extend_from_slice(&f32::to_be_bytes(v));
            }
            e.push(u8::from(strip(name) == "lava"));
            let n = sources.iter().position(|o| *o == e).unwrap_or_else(|| {
                sources.push(e);
                sources.len() - 1
            });
            source_of[id as usize] = n as u8;
        }
    }
    assert!(sources.len() < 255);
    pack.extend_from_slice(&(sources.len() as u32).to_be_bytes());
    pack.extend(sources.iter().flatten());
    pack.extend_from_slice(&source_of);
    let turns = turns(blocks, &states_json, &sound_at);
    println!("{} states turn into others when used", turns.len());
    pack.extend_from_slice(&(turns.len() as u32).to_be_bytes());
    pack.extend(turns.iter().flatten());
    let mut atlas = atlas::Atlas::new(&assets, &registry(&registries, "minecraft:mob_effect"), &pictures);
    atlas.write(&assets, &drawn, &mut pack);
    let images = atlas::images(&assets, &mut pack);
    animations(&assets, &mut textures, &mut pack);
    assert!(textures.layers.len() <= 2048, "{} block textures: more than an array holds", textures.layers.len());
    // The number of layers is known only now.
    pack[12..16].copy_from_slice(&(textures.layers.len() as u32).to_be_bytes());
    for level in 0..MIPS {
        for layer in &textures.layers {
            pack.extend_from_slice(&mip(layer, level));
        }
    }
    pack.extend_from_slice(&atlas.image);
    pack.extend_from_slice(&entities.image);
    for i in &images {
        pack.extend_from_slice(i);
    }
    if let Some(dir) = out.parent() {
        fs::create_dir_all(dir).expect("create the pack's folder");
    }
    fs::write(&out, &pack).expect("write the pack");
    sounds::write(&assets, &sounds, &out.with_file_name("sounds.pack"));
    world::make(&resources, &out.with_file_name("world"));
    // HZ_IMAGE=file.png also writes the interface image, to look at.
    if let Ok(path) = std::env::var("HZ_IMAGE") {
        let mut e = png::Encoder::new(fs::File::create(path).expect("create the image"), atlas::WIDTH as u32, (atlas.image.len() / 4 / atlas::WIDTH) as u32);
        e.set_color(png::ColorType::Rgba);
        e.write_header().and_then(|mut w| w.write_image_data(&atlas.image)).expect("write the image");
    }
    let missing: Vec<&String> = textures.index.iter().filter(|(_, l)| **l == 0).map(|(k, _)| k).collect();
    println!(
        "{}: {count} states (air {}, solid {}, cube {}, model {}), {} block textures, {} biomes, {} dimension types, {} KiB",
        out.display(),
        kinds[0],
        kinds[1],
        kinds[2],
        kinds[3],
        textures.layers.len(),
        biomes.len(),
        dimensions.len(),
        pack.len() / 1024
    );
    if !missing.is_empty() {
        println!("textures not found ({}): {:?}", missing.len(), &missing[..missing.len().min(10)]);
    }
}

/// Whether a block does something when used, so that the held item isn't.
fn answers_use(name: &str) -> bool {
    let ends = ["_door", "_trapdoor", "_fence_gate", "_button", "chest", "shulker_box", "_bed", "_sign", "anvil", "furnace", "_table", "candle", "_cake", "cauldron"];
    let is = [
        "lever", "barrel", "smoker", "brewing_stand", "hopper", "dispenser", "dropper", "crafter", "note_block", "repeater", "comparator",
        "daylight_detector", "grindstone", "loom", "stonecutter", "lectern", "beacon", "jukebox", "bell", "flower_pot", "cake", "campfire",
        "soul_campfire", "respawn_anchor", "decorated_pot", "chiseled_bookshelf", "composter", "sweet_berry_bush", "cave_vines", "cave_vines_plant",
    ];
    !matches!(name, "iron_door" | "iron_trapdoor") && (is.contains(&name) || ends.iter().any(|e| name.ends_with(e)))
}

/// `BlockState.getMenuProvider` isn't null: a spectator sees a crosshair on it.
fn opens_menu(name: &str) -> bool {
    let is = [
        "barrel", "smoker", "brewing_stand", "hopper", "dispenser", "dropper", "crafter", "beacon", "lectern", "enchanting_table", "crafting_table",
        "cartography_table", "grindstone", "loom", "smithing_table", "stonecutter",
    ];
    let ends = ["chest", "shulker_box", "furnace", "anvil"];
    name != "ender_chest" && (is.contains(&name) || ends.iter().any(|e| name.ends_with(e)))
}

/// Positions in 1/128 block from one block below the corner (models reach out by up to one), UVs in
/// 1/8 texel.
fn put_quad(pack: &mut Vec<u8>, q: &Quad) {
    for v in q.pos.iter().flatten() {
        pack.extend_from_slice(&(((v + 16.0) * 8.0).round().clamp(0.0, 65535.0) as u16).to_be_bytes());
    }
    for v in q.uv.iter().flatten() {
        pack.push((v * 8.0).round().clamp(0.0, 128.0) as u8);
    }
    pack.extend_from_slice(&q.layer.to_be_bytes());
    pack.extend_from_slice(&[u8::from(q.tinted) | u8::from(q.translucent) << 1, q.dir, q.cull.unwrap_or(255), 0]);
}

/// The creative inventory's tabs: title, icon, where the tab is, and its plain items (those that are
/// nothing but their kind).
fn creative(resources: &Path, items: &[String], registries: &Value, pack: &mut Vec<u8>) {
    let file = read_json(&resources.join("creative-inventory.json")).expect("creative-inventory.json");
    let between = |s: &str, from: &str, to: char| -> Option<String> { Some(s.split(from).nth(1)?.split(to).next()?.to_string()) };
    let number = |stack: &str| -> Option<u16> {
        let id = between(stack, "id:\"", '"')?;
        items.iter().position(|i| *i == id).map(|i| i as u16)
    };
    let (potions, effects) = (registry(registries, "minecraft:potion"), registry(registries, "minecraft:mob_effect"));
    // What makes a stack more than its item: a kind, and what it takes to make it again.
    let more = |stack: &str| -> Option<Vec<u8>> {
        // The item's own id comes last, after the components.
        let Some((c, _)) = stack.rsplit_once("},count:") else { return Some(vec![0]) };
        let named = |kind: u8, n: &str| {
            let mut out = vec![kind];
            put_name(&mut out, strip(n));
            out
        };
        let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u16>().ok();
        Some(if c.contains("banner_patterns") {
            let list: Vec<(String, String)> = c.split("{color:\"").skip(1).filter_map(|l| Some((l.split('"').next()?.to_string(), between(l, "pattern:\"", '"')?))).collect();
            let mut out = vec![8, list.len() as u8];
            for (color, pattern) in &list {
                put_name(&mut out, color);
                put_name(&mut out, pattern);
            }
            out
        } else if let Some(p) = between(c, "potion:\"", '"') {
            vec![1, potions.iter().position(|n| *n == p)? as u8]
        } else if let Some(n) = between(c, "painting/variant\":\"", '"') {
            named(2, &n)
        } else if let Some(n) = c.split("flight_duration:").nth(1) {
            vec![3, digits(n)? as u8]
        } else if let Some(n) = between(c, "instrument\":\"", '"') {
            named(4, &n)
        } else if c.contains("suspicious_stew_effects") {
            let effect = between(c, "id:\"", '"')?;
            // An effect without a duration has the usual one.
            let time = c.split("duration:").nth(1).map_or(Some(160), digits)?;
            let mut out = vec![5, effects.iter().position(|n| *n == effect)? as u8];
            out.extend_from_slice(&time.to_be_bytes());
            out
        } else if let Some(n) = c.split("ominous_bottle_amplifier\":").nth(1) {
            vec![6, digits(n)? as u8]
        } else if let Some(n) = c.split("stored_enchantments\":{\"").nth(1) {
            let (name, level) = n.split_once("\":")?;
            let mut out = named(7, name);
            out.push(digits(level)? as u8);
            out
        } else {
            return None;
        })
    };
    let tabs: Vec<&Value> = file["tabs"].as_array().unwrap().iter().filter(|t| t["type"] != "HOTBAR" && t["id"] != "minecraft:op_blocks").collect();
    pack.extend_from_slice(&(tabs.len() as u32).to_be_bytes());
    for t in tabs {
        put_name(pack, t["title"].as_str().unwrap_or(""));
        pack.extend_from_slice(&number(t["icon"].as_str().unwrap_or("")).unwrap_or(0).to_be_bytes());
        let kind = match t["type"].as_str() {
            Some("SEARCH") => 1,
            Some("INVENTORY") => 2,
            _ => 0,
        };
        pack.extend_from_slice(&[u8::from(t["row"] == "BOTTOM"), t["column"].as_u64().unwrap_or(0) as u8, kind]);
        let list: Vec<(u16, Vec<u8>)> = t["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|s| {
                let id = s.rsplit_once(",id:").map_or(s, |(_, id)| id);
                Some((items.iter().position(|i| *i == id.trim_matches(['"', '}']))? as u16, more(s)?))
            })
            .collect();
        pack.extend_from_slice(&(list.len() as u16).to_be_bytes());
        for (n, more) in list {
            pack.extend_from_slice(&n.to_be_bytes());
            pack.extend(more);
        }
    }
}

/// What an animal eats (the item tags), by items' numbers.
fn food(resources: &Path, kind: &str, number: &impl Fn(&str) -> Option<u16>) -> Vec<u16> {
    fn list(tags: &Path, tag: &str, out: &mut Vec<String>) {
        let Some(file) = read_json(&tags.join(format!("{tag}.json"))) else { return };
        for v in file["values"].as_array().into_iter().flatten() {
            let Some(n) = v.as_str().or_else(|| v["id"].as_str()) else { continue };
            match n.strip_prefix('#') {
                Some(t) => list(tags, strip(t), out),
                None => out.push(strip(n).into()),
            }
        }
    }
    let tag = match kind {
        "mooshroom" => "cow_food",
        "donkey" | "mule" => "horse_food",
        "trader_llama" => "llama_food",
        "nautilus" | "zombie_nautilus" => "nautilus_food",
        "tadpole" => "frog_food",
        k => &format!("{k}_food"),
    };
    let mut names = Vec::new();
    list(&resources.join("data/minecraft/tags/item"), tag, &mut names);
    let mut out: Vec<u16> = names.iter().filter_map(|n| number(n)).collect();
    out.sort();
    out.dedup();
    out.truncate(255);
    out
}

/// The English words, with those that go by a new name (DeprecatedTranslationsInfo).
fn language(assets: &Path) -> Value {
    let mut words = read_json(&assets.join("lang/en_us.json")).expect("lang/en_us.json");
    let old = read_json(&assets.join("lang/deprecated.json")).unwrap_or(Value::Null);
    let all = words.as_object_mut().unwrap();
    for k in old["removed"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        all.remove(k);
    }
    for (from, to) in old["renamed"].as_object().into_iter().flatten() {
        if let (Some(v), Some(to)) = (all.remove(from), to.as_str()) {
            all.insert(to.into(), v);
        }
    }
    // The end poem and the credits (WinScreen), whose lines start with C when centred and L when not.
    let text = |n: &str| std::fs::read_to_string(assets.join("texts").join(n)).unwrap_or_default();
    all.insert("wiicube.end_poem".into(), text("end.txt").into());
    all.insert("wiicube.postcredits".into(), text("postcredits.txt").into());
    let mut lines = Vec::new();
    for section in read_json(&assets.join("texts/credits.json")).and_then(|c| c.as_array().cloned()).unwrap_or_default() {
        let bar = "C§f============".to_string();
        lines.extend([bar.clone(), format!("C§e{}", section["section"].as_str().unwrap_or("")), bar, String::new(), String::new()]);
        for d in section["disciplines"].as_array().into_iter().flatten() {
            let name = d["discipline"].as_str().unwrap_or("");
            if !name.is_empty() {
                lines.extend([format!("C§e{name}"), String::new(), String::new()]);
            }
            for t in d["titles"].as_array().into_iter().flatten() {
                lines.push(format!("L§7{}", t["title"].as_str().unwrap_or("")));
                lines.extend(t["names"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|n| format!("L§f           {n}")));
                lines.extend([String::new(), String::new()]);
            }
        }
    }
    // A word holds at most 65535 bytes.
    let mut part = String::new();
    let mut parts = 0;
    for line in lines {
        if part.len() + line.len() > 60000 {
            all.insert(format!("wiicube.credits.{parts}"), std::mem::take(&mut part).into());
            parts += 1;
        }
        part.push_str(&line);
        part.push('\n');
    }
    if !part.is_empty() {
        all.insert(format!("wiicube.credits.{parts}"), part.into());
    }
    words
}

/// What an item's box says first, whatever the stack has.
fn about(item: &str, c: &Value, language: &Value) -> Vec<String> {
    let say = |k: &str| language[k].as_str().unwrap_or("").to_string();
    if item.ends_with("_smithing_template") {
        let kind = if item.starts_with("netherite_upgrade") { "netherite_upgrade" } else { "armor_trim" };
        let part = |k: &str| say(&format!("item.minecraft.smithing_template.{k}"));
        return vec![
            format!("§7{}", say("item.minecraft.smithing_template")),
            String::new(),
            format!("§7{}", part("applies_to")),
            format!("§9 {}", part(&format!("{kind}.applies_to"))),
            format!("§7{}", part("ingredients")),
            format!("§9 {}", part(&format!("{kind}.ingredients"))),
        ];
    }
    if item == "disc_fragment_5" {
        return vec![format!("§7{}", say("item.minecraft.disc_fragment_5.desc"))];
    }
    let song = &c["minecraft:jukebox_playable"];
    song.as_str().or_else(|| song["song"].as_str()).map(|s| format!("§7{}", say(&format!("jukebox_song.{}", s.replace(':', "."))))).into_iter().collect()
}

/// Textures that move: their frames become layers of their own. For each: its layer, and the layers
/// it shows with how many ticks each stays.
fn animations(assets: &Path, textures: &mut Textures, pack: &mut Vec<u8>) {
    // Rarely seen, and the array is full.
    const STILL: [&str; 4] = ["command_block", "respawn_anchor", "sculk_s", "sculk_c"];
    let mut names: Vec<(String, u16)> = textures.names();
    names.sort_by_key(|n| n.1);
    let mut out = Vec::new();
    for (name, base) in names {
        let path = assets.join(format!("textures/{name}.png"));
        let Some(meta) = read_json(&path.with_extension("png.mcmeta")).filter(|m| m.get("animation").is_some()) else { continue };
        if STILL.iter().any(|s| name.contains(s)) {
            continue;
        }
        let Some((px, w)) = read_rgba(&path) else { continue };
        let frames = px.len() / 4 / w / w;
        let a = &meta["animation"];
        let time = a["frametime"].as_u64().unwrap_or(1);
        let order: Vec<(usize, u64)> = match a["frames"].as_array() {
            Some(list) => list
                .iter()
                .filter_map(|f| match f.as_u64() {
                    Some(i) => Some((i as usize, time)),
                    None => Some((f["index"].as_u64()? as usize, f["time"].as_u64().unwrap_or(time))),
                })
                .collect(),
            None => (0..frames).map(|i| (i, time)).collect(),
        };
        let layer = |i: usize, textures: &mut Textures| {
            if i == 0 {
                return base;
            }
            let l = textures.piece(&format!("{name}#{i}"), |x, y| {
                let whole = if name.ends_with("_flow") { SIZE } else { w };
                let (x, y) = (x * whole / SIZE, i * w + y * whole / SIZE);
                px[(y * w + x) * 4..][..4].try_into().unwrap()
            });
            textures.translucent[l as usize] = textures.translucent[base as usize];
            l
        };
        let steps: Vec<(u16, u16)> = order.into_iter().filter(|(i, _)| *i < frames).map(|(i, t)| (layer(i, textures), t as u16)).collect();
        out.push((base, steps));
    }
    assert!(out.len() < 100);
    pack.extend_from_slice(&(out.len() as u32).to_be_bytes());
    for (base, steps) in &out {
        pack.extend_from_slice(&base.to_be_bytes());
        pack.extend_from_slice(&(steps.len() as u16).to_be_bytes());
        for (l, t) in steps {
            pack.extend_from_slice(&l.to_be_bytes());
            pack.extend_from_slice(&t.to_be_bytes());
        }
    }
    println!("{} textures move; {} layers in all", out.len(), textures.layers.len());
}

/// Block.animateTick for what burns: two kinds of particle, where in the block, how far round there,
/// and how likely each time the block is looked at.
fn ambient(name: &str, p: &serde_json::Map<String, Value>) -> Option<([&'static str; 2], [f32; 3], f32, f32)> {
    let get = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
    let lit = get("lit") == "true";
    let facing = match get("facing") {
        "north" => [0.0, -1.0],
        "south" => [0.0, 1.0],
        "west" => [-1.0, 0.0],
        "east" => [1.0, 0.0f32],
        _ => [0.0, 0.0],
    };
    let wall = |up: f32| [0.5 - 0.27 * facing[0], up + 0.22, 0.5 - 0.27 * facing[1]];
    let torch = |flame: &'static str| {
        let at = if name.contains("wall") { wall(0.7) } else { [0.5, 0.7, 0.5] };
        Some((["smoke", flame], at, 0.0, 1.0))
    };
    match name {
        "torch" | "wall_torch" => torch("flame"),
        "soul_torch" | "soul_wall_torch" => torch("soul_fire_flame"),
        "copper_torch" | "copper_wall_torch" => torch("copper_fire_flame"),
        "furnace" | "smoker" | "blast_furnace" if lit => Some((["smoke", if name == "furnace" { "flame" } else { "" }], [0.5 + facing[0] * 0.52, 0.2, 0.5 + facing[1] * 0.52], 0.25, 0.6)),
        "fire" | "soul_fire" => Some((["large_smoke", ""], [0.5, 0.8, 0.5], 0.5, 1.0)),
        "campfire" | "soul_campfire" if lit => Some((["campfire_cosy_smoke", ""], [0.5, 1.0, 0.5], 0.3, 0.5)),
        "lava" => Some((["lava", ""], [0.5, 1.0, 0.5], 0.5, 0.01)),
        "nether_portal" => Some((["portal", "portal"], [0.5, 0.5, 0.5], 0.5, 1.0)),
        "end_rod" => Some((["end_rod", ""], [0.5, 0.6, 0.5], 0.1, 0.2)),
        "ender_chest" => Some((["portal", ""], [0.5, 0.6, 0.5], 0.4, 1.0)),
        "brewing_stand" => Some((["smoke", ""], [0.5, 0.8, 0.5], 0.1, 1.0)),
        "cherry_leaves" => Some((["cherry_leaves", ""], [0.5, -0.1, 0.5], 0.5, 0.1)),
        "enchanting_table" => Some((["enchant", ""], [0.5, 1.5, 0.5], 0.8, 0.5)),
        _ if name.ends_with("candle") && lit => Some((["small_flame", "smoke"], [0.5, 0.5, 0.5], 0.0, 0.6)),
        _ => None,
    }
}

/// What a block sounds like while nobody touches it: up to two sounds and their chances at each look,
/// how loud and how high.
type Noise = ([(&'static str, f32); 2], [f32; 2], [f32; 2]);
fn noise(name: &str, p: &serde_json::Map<String, Value>) -> Option<Noise> {
    let get = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
    let lit = get("lit") == "true";
    let one = |n: &'static str, chance: f32, volume: [f32; 2], pitch: [f32; 2]| Some(([(n, chance), ("", 0.0)], volume, pitch));
    match name {
        "water" if (1..8).contains(&get("level").parse::<i32>().unwrap_or(0)) => one("block.water.ambient", 1.0 / 64.0, [0.75, 1.0], [0.5, 1.5]),
        "lava" => Some(([("block.lava.pop", 0.01), ("block.lava.ambient", 0.005)], [0.2, 0.4], [0.9, 1.05])),
        "furnace" if lit => one("block.furnace.fire_crackle", 0.1, [1.0; 2], [1.0; 2]),
        "blast_furnace" if lit => one("block.blastfurnace.fire_crackle", 0.1, [1.0; 2], [1.0; 2]),
        "smoker" if lit => one("block.smoker.smoke", 0.1, [1.0; 2], [1.0; 2]),
        "campfire" | "soul_campfire" if lit => one("block.campfire.crackle", 0.1, [0.5, 1.5], [0.6, 1.3]),
        "nether_portal" => one("block.portal.ambient", 0.01, [0.5; 2], [0.8, 1.2]),
        "respawn_anchor" if get("charges") != "0" => one("block.respawn_anchor.ambient", 0.01, [1.0; 2], [1.0; 2]),
        "bubble_column" => one(if get("drag") == "true" { "block.bubble_column.whirlpool_ambient" } else { "block.bubble_column.upwards_ambient" }, 0.005, [0.2, 0.4], [0.9, 1.05]),
        "fire" | "soul_fire" => one("block.fire.ambient", 1.0 / 24.0, [1.0, 2.0], [0.3, 1.0]),
        _ if name.contains("candle") && lit => one("block.candle.ambient", 0.17, [1.0, 2.0], [0.3, 1.0]),
        _ => None,
    }
}

/// What states become when used, as the client works it out at once: by hand (0), with an axe (1), a
/// hoe (2) or a shovel (3). Each: state, what it turns into, the sound, how it goes on (the low bits;
/// 16: the other half above goes along, 32: below, 64: a gate, the way it faces in the bits of 128+),
/// how loud and how high in sixteenths, and for a gate what it turns into from the other side.
fn turns(blocks: &serde_json::Map<String, Value>, states: &Value, sound_at: &dyn Fn(&str) -> u16) -> Vec<Vec<u8>> {
    let ids = |name: &str| -> Vec<u64> { blocks.get(&format!("minecraft:{name}")).and_then(|d| d["states"].as_array()).into_iter().flatten().filter_map(Value::as_u64).collect() };
    let mut out: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut put = |state: u64, to: u64, sound: &str, kind: u16, volume: f32, pitch: f32, turned: u64| {
        let mut e = (state as u16).to_be_bytes().to_vec();
        for v in [to as u16, sound_at(sound), kind, turned as u16] {
            e.extend_from_slice(&v.to_be_bytes());
        }
        e.extend([(volume * 16.0) as u8, (pitch * 16.0).round() as u8]);
        out.push((state, e));
    };
    for (full, _) in blocks {
        let name = strip(full);
        let ids_here = ids(name);
        let props: Vec<&serde_json::Map<String, Value>> = states.get(full).and_then(|s| s.get("states")).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object).collect();
        // The state that differs in this one property.
        let with = |i: usize, key: &str, value: &str| -> Option<u64> {
            let j = props.iter().position(|p| p.iter().all(|(k, v)| if k == key { v == value } else { props[i].get(k) == Some(v) }))?;
            ids_here.get(j).copied()
        };
        // BlockSetType and WoodType: some woods have sounds of their own.
        let wood = if name.contains("cherry") {
            "cherry_wood"
        } else if name.contains("bamboo") {
            "bamboo_wood"
        } else if name.contains("crimson") || name.contains("warped") {
            "nether_wood"
        } else {
            ""
        };
        for (i, id) in ids_here.iter().enumerate() {
            let Some(p) = props.get(i) else { break };
            let get = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
            let open = get("open") == "true";
            let part = if name.ends_with("_trapdoor") { "trapdoor" } else if name.ends_with("_door") { "door" } else if name.ends_with("_fence_gate") { "fence_gate" } else { "" };
            if !part.is_empty() && !name.starts_with("iron") {
                let Some(to) = with(i, "open", if open { "false" } else { "true" }) else { continue };
                let kind = if name.contains("copper") { format!("block.copper_{part}") } else if !wood.is_empty() { format!("block.{wood}_{part}") } else if part == "fence_gate" { "block.fence_gate".into() } else { format!("block.wooden_{part}") };
                let sound = format!("{kind}.{}", if open { "close" } else { "open" });
                let (mut how, mut turned) = (0, to);
                if part == "door" {
                    how = if get("half") == "lower" { 16 } else { 32 };
                }
                if part == "fence_gate" && !open {
                    // Opened from the side it faces, it turns round.
                    let (n, back) = match get("facing") {
                        "south" => (0, "north"),
                        "west" => (1, "east"),
                        "north" => (2, "south"),
                        _ => (3, "west"),
                    };
                    how = 64 | n << 7;
                    let j = props.iter().position(|q| q.iter().all(|(k, v)| match k.as_str() { "facing" => v == back, "open" => v == "true", _ => p.get(k) == Some(v) }));
                    turned = j.and_then(|j| ids_here.get(j).copied()).unwrap_or(to);
                }
                put(*id, to, &sound, how, 1.0, 1.0, turned);
            } else if name == "lever" {
                // The server makes its sound.
                if let Some(to) = with(i, "powered", if get("powered") == "true" { "false" } else { "true" }) {
                    put(*id, to, "", 0, 0.0, 1.0, to);
                }
            } else if name.ends_with("_button") && get("powered") == "false" {
                if let Some(to) = with(i, "powered", "true") {
                    let sound = if name.contains("stone") { "block.stone_button.click_on".into() } else if wood.is_empty() { "block.wooden_button.click_on".into() } else { format!("block.{wood}_button.click_on") };
                    put(*id, to, &sound, 0, 1.0, 1.0, to);
                }
            } else if name == "repeater" {
                let next = (get("delay").parse::<i32>().unwrap_or(1) % 4 + 1).to_string();
                if let Some(to) = with(i, "delay", &next) {
                    put(*id, to, "", 0, 0.0, 1.0, to);
                }
            } else if name == "comparator" {
                let minus = get("mode") == "subtract";
                if let Some(to) = with(i, "mode", if minus { "compare" } else { "subtract" }) {
                    put(*id, to, "block.comparator.click", 0, 0.3, if minus { 0.5 } else { 0.55 }, to);
                }
            }
            // Tools: the other block's state with the same properties.
            let other = |n: &str| ids(n).get(i).copied();
            if let Some(to) = other(&format!("stripped_{name}")) {
                put(*id, to, "item.axe.strip", 1, 1.0, 1.0, to);
            }
            if let Some(to) = name.strip_prefix("waxed_").and_then(other) {
                put(*id, to, "item.axe.wax_off", 1, 1.0, 1.0, to);
            } else {
                let fresher = [("weathered_", "exposed_"), ("oxidized_", "weathered_"), ("exposed_", "")].iter().find_map(|(a, b)| Some(format!("{b}{}", name.strip_prefix(a)?)));
                if let Some(to) = fresher.and_then(|n| other(&n).or_else(|| other(if n == "copper" { "copper_block" } else { "" }))) {
                    put(*id, to, "item.axe.scrape", 1, 1.0, 1.0, to);
                }
            }
            let plain = |n: &str| ids(n).first().copied().unwrap_or(0);
            match name {
                "grass_block" | "dirt" | "dirt_path" => put(*id, plain("farmland"), "item.hoe.till", 2, 1.0, 1.0, 0),
                "coarse_dirt" | "rooted_dirt" => put(*id, plain("dirt"), "item.hoe.till", 2, 1.0, 1.0, 0),
                _ => {}
            }
            if matches!(name, "grass_block" | "dirt" | "coarse_dirt" | "podzol" | "mycelium" | "rooted_dirt") {
                put(*id, plain("dirt_path"), "item.shovel.flatten", 3, 1.0, 1.0, 0);
            }
        }
    }
    out.sort_by_key(|e| e.0);
    out.into_iter().map(|e| e.1).collect()
}

/// ItemStack.addAttributeTooltips.
fn attributes(c: &Value, language: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last = String::new();
    for m in c["minecraft:attribute_modifiers"].as_array().into_iter().flatten() {
        let (slot, kind) = (m["slot"].as_str().unwrap_or(""), m["type"].as_str().map_or("", strip));
        if slot != last {
            out.push(String::new());
            out.push(format!("§7{}", language[format!("item.modifiers.{slot}")].as_str().unwrap_or("")));
            last = slot.into();
        }
        let name = language[format!("attribute.name.{kind}")].as_str().unwrap_or(kind);
        let amount = m["amount"].as_f64().unwrap_or(0.0);
        let shown = |v: f64| {
            let t = format!("{v:.2}");
            t.trim_end_matches('0').trim_end_matches('.').to_string()
        };
        // With the player's own: a hand strikes for 1, four times a second.
        out.push(match m["id"].as_str() {
            Some("minecraft:base_attack_damage") => format!("§2 {} {name}", shown(amount + 1.0)),
            Some("minecraft:base_attack_speed") => format!("§2 {} {name}", shown(amount + 4.0)),
            _ => {
                let v = if kind == "knockback_resistance" { amount * 10.0 } else { amount };
                let part = if m["operation"] == "add_value" { "" } else { "%" };
                let v = if part.is_empty() { v } else { v * 100.0 };
                format!("{}{}{part} {name}", if v > 0.0 { "§9+" } else { "§c" }, shown(v))
            }
        });
    }
    out
}

/// Every block list a tool's rule names (a tag, a block, or several).
fn tool_lists(items: &Value) -> Vec<Value> {
    let mut lists: Vec<Value> = Vec::new();
    for item in items.as_object().unwrap().values() {
        for rule in item["minecraft:tool"]["rules"].as_array().into_iter().flatten() {
            if !lists.contains(&rule["blocks"]) {
                lists.push(rule["blocks"].clone());
            }
        }
    }
    assert!(lists.len() <= 32, "more block lists than bits");
    lists
}

/// Whether a block is in a list: its name, a tag (#name) that holds it, or any of several.
fn in_list(tags: &Value, list: &Value, block: &str, depth: usize) -> bool {
    match list {
        Value::Array(a) => a.iter().any(|l| in_list(tags, l, block, depth)),
        Value::String(s) => match s.strip_prefix('#') {
            Some(tag) => depth < 16 && in_list(tags, &tags[tag]["values"], block, depth + 1),
            None => s == block,
        },
        Value::Object(o) => o.get("id").is_some_and(|id| in_list(tags, id, block, depth)),
        _ => false,
    }
}

fn hex(v: Option<&Value>) -> Option<[u8; 3]> {
    let v = v?;
    let n = match v {
        Value::String(s) => u32::from_str_radix(s.trim_start_matches('#'), 16).ok()?,
        Value::Number(n) => n.as_u64()? as u32,
        _ => return None,
    };
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// A colormap's colour for a temperature and downfall (BiomeColors / GrassColor.get).
fn colormap(map: &Option<(Vec<u8>, usize)>, temperature: f64, downfall: f64) -> Option<[u8; 3]> {
    let (px, w) = map.as_ref()?;
    let t = temperature.clamp(0.0, 1.0);
    let d = downfall.clamp(0.0, 1.0) * t;
    let (x, y) = (((1.0 - t) * 255.0) as usize, ((1.0 - d) * 255.0) as usize);
    let p = &px[(y * w + x) * 4..][..4];
    Some([p[0], p[1], p[2]])
}

pub fn read_rgba(path: &Path) -> Option<(Vec<u8>, usize)> {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).ok()?));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let buf = match reader.output_color_type().0 {
        png::ColorType::Rgba => buf,
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        _ => return None,
    };
    Some((buf, info.width as usize))
}

/// Every biome: its name, its grass, foliage, water, sky, fog and underwater fog colours (black: its
/// dimension's), and whether it rains there (1) or snows (2).
fn biomes(resources: &Path, assets: &Path, particles: &[String]) -> Vec<(String, [[u8; 3]; 6], u8, Vec<u8>)> {
    let grass = read_rgba(&assets.join("textures/colormap/grass.png"));
    let foliage = read_rgba(&assets.join("textures/colormap/foliage.png"));
    let dir = resources.join("data/minecraft/worldgen/biome");
    let mut out = Vec::new();
    let mut names: Vec<_> = fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    names.sort();
    for path in names {
        let Some(b) = read_json(&path) else { continue };
        let name = format!("minecraft:{}", path.file_stem().unwrap().to_string_lossy());
        let effects = b.get("effects");
        let (t, d) = (b.get("temperature").and_then(Value::as_f64).unwrap_or(0.8), b.get("downfall").and_then(Value::as_f64).unwrap_or(0.4));
        let mut g = hex(effects.and_then(|e| e.get("grass_color"))).or_else(|| colormap(&grass, t, d)).unwrap_or([145, 189, 89]);
        match effects.and_then(|e| e.get("grass_color_modifier")).and_then(Value::as_str) {
            // GrassColorModifier.DARK_FOREST: halfway to 0x28340A.
            Some("dark_forest") => g = [((g[0] as u16 + 0x28) / 2) as u8, ((g[1] as u16 + 0x34) / 2) as u8, ((g[2] as u16 + 0x0A) / 2) as u8],
            // SWAMP: noise between two colours; the common one.
            Some("swamp") => g = [0x6A, 0x70, 0x39],
            _ => {}
        }
        let f = hex(effects.and_then(|e| e.get("foliage_color"))).or_else(|| colormap(&foliage, t, d)).unwrap_or([119, 171, 47]);
        let w = hex(effects.and_then(|e| e.get("water_color"))).unwrap_or([0x3F, 0x76, 0xE4]);
        let visual = |k: &str| hex(b.get("attributes").and_then(|a| a.get(format!("minecraft:visual/{k}"))));
        let sky = visual("sky_color").unwrap_or([0x78, 0xA7, 0xFF]);
        let fog = visual("fog_color").unwrap_or_default();
        let water_fog = visual("water_fog_color").unwrap_or([0x05, 0x05, 0x33]);
        let falls = match b.get("has_precipitation").and_then(Value::as_bool) {
            Some(true) if t < 0.15 => 2,
            Some(true) => 1,
            _ => 0,
        };
        // What it sounds like (music, a loop, odd noises, dark ones) and what drifts in its air.
        let a = |k: &str| b["attributes"][format!("minecraft:{k}")].clone();
        let sounds = a("audio/ambient_sounds");
        let mut more = Vec::new();
        for s in [&a("audio/background_music")["default"]["sound"], &sounds["loop"], &sounds["additions"]["sound"], &sounds["mood"]["sound"]] {
            put_name(&mut more, strip(s.as_str().unwrap_or("")));
        }
        let drifts = &a("visual/ambient_particles")["argument"][0];
        let kind = drifts["particle"]["type"].as_str().and_then(|n| particles.iter().position(|p| p == n)).map_or(0xFFFF, |i| i as u16);
        more.extend_from_slice(&kind.to_be_bytes());
        more.extend_from_slice(&(drifts["probability"].as_f64().unwrap_or(0.0) as f32).to_be_bytes());
        out.push((name, [g, f, w, sky, fog, water_fog], falls, more));
    }
    out
}

/// Every dimension type: name, min_y, height, whether it has sky light, its ambient light.
fn dimensions(resources: &Path) -> Vec<(String, i32, u32, bool, f32)> {
    let dir = resources.join("data/minecraft/dimension_type");
    let mut names: Vec<_> = fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    names.sort();
    names
        .into_iter()
        .filter_map(|path| {
            let d = read_json(&path)?;
            Some((
                format!("minecraft:{}", path.file_stem()?.to_string_lossy()),
                d.get("min_y")?.as_i64()? as i32,
                d.get("height")?.as_u64()? as u32,
                d.get("has_skylight").and_then(Value::as_bool).unwrap_or(true),
                d.get("ambient_light").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            ))
        })
        .collect()
}

/// A coordinate in block units as halves (fences reach 1.5 blocks: 24).
fn halves(v: f64) -> u8 {
    (v * 32.0).round().clamp(0.0, 255.0) as u8
}

/// Every state's collision shape (`cached-collision.nbt`, vanilla's getCollisionShape) as boxes
/// in half pixels (some need them: lily pads, chains): the shape's occupied grid cells, merged along z, then y, then x.
fn collision_boxes(path: &Path, states: usize) -> Vec<Vec<[u8; 6]>> {
    use horizon_core::nbt::{Limits, Tag, read_named};
    let bytes = fs::read(path).expect("cached-collision.nbt");
    let (root, _) = read_named(&bytes, Limits::tables()).expect("read cached-collision.nbt");
    let Some(Tag::List(shapes)) = root.tag.get("shapes") else { panic!("no collision shapes") };
    let Some(Tag::IntArray(mapping)) = root.tag.get("cached_shapes") else { panic!("no collision mapping") };
    let boxes: Vec<Vec<[u8; 6]>> = shapes
        .iter()
        .map(|shape| {
            let coords: [Vec<f64>; 3] = std::array::from_fn(|i| match shape.get(["x", "y", "z"][i]) {
                Some(Tag::LongArray(bits)) => bits.iter().map(|b| f64::from_bits(*b as u64)).collect(),
                _ => Vec::new(),
            });
            let Some(Tag::ByteArray(occupied)) = shape.get("occupied") else { return Vec::new() };
            let n: [usize; 3] = std::array::from_fn(|i| coords[i].len().saturating_sub(1));
            let index = |x: usize, y: usize, z: usize| (x * n[1] + y) * n[2] + z;
            let mut used = vec![false; occupied.len()];
            let open = |used: &[bool], x: usize, y: usize, z: usize| {
                let i = index(x, y, z);
                occupied.get(i).is_some_and(|b| *b != 0) && !used[i]
            };
            let mut out = Vec::new();
            for x in 0..n[0] {
                for y in 0..n[1] {
                    for z in 0..n[2] {
                        if !open(&used, x, y, z) {
                            continue;
                        }
                        let mut z1 = z + 1;
                        while z1 < n[2] && open(&used, x, y, z1) {
                            z1 += 1;
                        }
                        let mut y1 = y + 1;
                        while y1 < n[1] && (z..z1).all(|zz| open(&used, x, y1, zz)) {
                            y1 += 1;
                        }
                        let mut x1 = x + 1;
                        while x1 < n[0] && (y..y1).all(|yy| (z..z1).all(|zz| open(&used, x1, yy, zz))) {
                            x1 += 1;
                        }
                        for xx in x..x1 {
                            for yy in y..y1 {
                                for zz in z..z1 {
                                    used[index(xx, yy, zz)] = true;
                                }
                            }
                        }
                        out.push([
                            halves(coords[0][x]),
                            halves(coords[1][y]),
                            halves(coords[2][z]),
                            halves(coords[0][x1]),
                            halves(coords[1][y1]),
                            halves(coords[2][z1]),
                        ]);
                    }
                }
            }
            out.truncate(16);
            out
        })
        .collect();
    (0..states)
        .map(|s| match mapping.get(s) {
            Some(&i) if i >= 0 => boxes.get(i as usize).cloned().unwrap_or_default(),
            _ => Vec::new(),
        })
        .collect()
}
