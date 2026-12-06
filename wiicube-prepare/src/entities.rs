//! Entity models: every mob's parts and polygons (as Horizon exported them from the game), and one
//! image with all their textures.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use horizon_mobs::Key;

use crate::species::SPECIES;
use crate::{read_rgba, strip};

pub const WIDTH: usize = 2048;

/// What armour is made of, in the app's order.
pub const ARMOUR: [&str; 8] = ["leather", "copper", "chainmail", "iron", "gold", "diamond", "netherite", "turtle_scute"];

/// How a kind of entity stands, as the app reads it.
const LIVING: u8 = 0;
const BOAT: u8 = 1;
const MINECART: u8 = 2;
/// Flies point first.
const ARROW: u8 = 3;
/// Looks the other way.
const DRAGON: u8 = 4;
/// An item's picture, always towards the eye.
const THROWN: u8 = 5;
/// Just as it is made.
const FLOATS: u8 = 6;
/// A wind charge, which turns by itself.
const WIND_CHARGE: u8 = 7;
const BULLET: u8 = 8;
const SKULL: u8 = 9;
const CRYSTAL: u8 = 10;
const FANGS: u8 = 11;
const CUSHION: u8 = 12;
const SPIT: u8 = 13;

/// Players' skins: the game's own (DefaultPlayerSkin's order, slim and then wide), then room for fetched ones.
const OWN_SKINS: [&str; 9] = ["alex", "ari", "efe", "kai", "makena", "noor", "steve", "sunny", "zuri"];
pub const FETCHED: usize = 160;
pub const CAPES: usize = 48;

/// Armour with a trim, coloured by the app as somebody comes along who wears it.
pub const TRIMMED: usize = 32;

/// A skin's texture.
fn skin(i: usize) -> String {
    match i {
        0..18 => format!("entity/player/{}/{}", if i < 9 { "slim" } else { "wide" }, OWN_SKINS[i % 9]),
        _ => format!("room64x64 {}", i - 18),
    }
}

/// What a layer's model is chosen by, as the app reads it.
const FIRST: u8 = 0;
const VARIANT: u8 = 1;
const SECOND: u8 = 2;
const THIRD: u8 = 3;
const SKIN: u8 = 4;
/// By the item on its body, each model with its item's number.
const BODY_ITEM: u8 = 5;
/// By what it is up to or has been through: the app knows each kind's list.
const STATE: u8 = 6;
/// By how broken it or its armour is: not, a little, more, nearly.
const CRACKS: u8 = 7;

// What a layer is dyed like.
const WHITE: u8 = 0;
const COLOR: u8 = 1;
const WOOL: u8 = 2;
const SECOND_DYE: u8 = 3;
const THIRD_DYE: u8 = 4;
/// What is on its body: its dye, or leather's own brown.
const LEATHER: u8 = 5;
// A warden's, which come and go.
const SPOTS: u8 = 6;
const OTHER_SPOTS: u8 = 7;
const TENDRILS: u8 = 8;
const HEART: u8 = 9;

// When a layer shows.
const ALWAYS: u8 = 0;
const TAME: u8 = 1;
const UNSHEARED: u8 = 2;
const SADDLED: u8 = 3;
const HAS_JOB: u8 = 4;
const DYED: u8 = 5;
/// A charged creeper, a wither that can't be shot.
const POWERED: u8 = 6;
/// A happy ghast that holds on to others.
const ROPES: u8 = 7;
const EYES: u8 = 8;
/// A sulfur cube with nothing in it.
const EMPTY: u8 = 9;
/// Always, but without the hat if there is another over it: each model has its hat's kind with it.
const HATTED: u8 = 10;
/// A trader's llama's, unless it has a carpet.
const BARE: u8 = 11;

// How it shines.
const LIT: u8 = 0;
const GLOWS: u8 = 1;
const SEE_THROUGH: u8 = 2;
/// Added to what is there, and goes round: both ways, or a wither's way. The texture is there twice each way.
const SWIRL: u8 = 3;
const WITHER_SWIRL: u8 = 4;
/// Seen through, and goes round.
const WIND: u8 = 5;
/// Glows, as much as its tint says.
const FAINT: u8 = 6;

/// Registries whose order the server has, with the names in ours.
pub const REGISTRIES: [(&str, &[&str]); 7] = [
    ("minecraft:cat_variant", &["tabby", "black", "red", "siamese", "british_shorthair", "calico", "persian", "ragdoll", "white", "jellie", "all_black"]),
    ("minecraft:wolf_variant", &["pale", "spotted", "snowy", "black", "ashen", "rusty", "woods", "chestnut", "striped"]),
    ("minecraft:frog_variant", &["temperate", "warm", "cold"]),
    ("minecraft:pig_variant", &["temperate", "warm", "cold"]),
    ("minecraft:cow_variant", &["temperate", "warm", "cold"]),
    ("minecraft:chicken_variant", &["temperate", "warm", "cold"]),
    ("minecraft:zombie_nautilus_variant", &["temperate", "warm"]),
];

struct Layer {
    pick: u8,
    tint: u8,
    when: u8,
    shine: u8,
    /// Model layer and texture; for BODY_ITEM with the item.
    list: Vec<(String, String, u16)>,
}

impl Layer {
    fn one(model: &str, texture: &str) -> Layer {
        Layer { pick: FIRST, tint: WHITE, when: ALWAYS, shine: LIT, list: vec![(format!("{model}#main"), texture.into(), 0)] }
    }

    fn each(pick: u8, model: &str, textures: impl IntoIterator<Item = String>) -> Layer {
        Layer { pick, list: textures.into_iter().map(|t| (if model.contains('#') { model.into() } else { format!("{model}#main") }, t, 0)).collect(), ..Layer::one("", "") }
    }

    fn over(model: &str, texture: &str) -> Layer {
        Layer { list: vec![(model.into(), texture.into(), 0)], ..Layer::one("", "") }
    }

    fn when(self, when: u8) -> Layer {
        Layer { when, ..self }
    }

    fn tint(self, tint: u8) -> Layer {
        Layer { tint, ..self }
    }

    fn shine(self, shine: u8) -> Layer {
        Layer { shine, ..self }
    }
}

#[derive(Default)]
pub struct Entities {
    models: Vec<u8>,
    count: u32,
    index: HashMap<(String, String), Option<u16>>,
    /// Where each texture is in the image, and its size.
    places: HashMap<String, Option<[usize; 4]>>,
    pub image: Vec<u8>,
    shelf: (usize, usize, usize),
    /// Models with a person's armour: what the layers' names begin with.
    wearers: Vec<String>,
    pub missing: Vec<String>,
}

impl Entities {
    pub fn height(&self) -> usize {
        self.image.len() / 4 / WIDTH
    }

    /// Puts a texture in the image, on shelves.
    pub fn texture(&mut self, assets: &Path, name: &str) -> Option<[usize; 4]> {
        if let Some(p) = self.places.get(name) {
            return *p;
        }
        // Room for what comes later: a skin, a cape.
        let room = name.strip_prefix("room").and_then(|n| n.split(' ').next()?.split_once('x')).and_then(|(w, h)| Some((w.parse::<usize>().ok()?, h.parse::<usize>().ok()?)));
        let file = match (room, name.strip_prefix("twice ")) {
            (Some((w, h)), _) => Some((vec![0; w * h * 4], w)),
            (_, Some(n)) => read_rgba(&assets.join(format!("textures/{n}.png"))).map(|(px, w)| {
                let rows = px.chunks_exact(w * 4).flat_map(|r| [r, r]).flatten().copied().collect::<Vec<u8>>();
                ([rows.clone(), rows].concat(), w * 2)
            }),
            _ => read_rgba(&assets.join(format!("textures/{name}.png"))),
        };
        let place = file.map(|(px, w)| {
            let h = px.len() / 4 / w;
            let (mut x, mut y, mut tall) = self.shelf;
            if x + w > WIDTH {
                (x, y, tall) = (0, y + tall, 0);
            }
            if (y + h) * WIDTH * 4 > self.image.len() {
                self.image.resize((y + h) * WIDTH * 4, 0);
            }
            for row in 0..h {
                self.image[((y + row) * WIDTH + x) * 4..][..w * 4].copy_from_slice(&px[row * w * 4..][..w * 4]);
            }
            self.shelf = (x + w, y, tall.max(h));
            [x, y, w, h]
        });
        self.places.insert(name.into(), place);
        place
    }

    /// The number of a model with a texture; none if either is missing. UVs are texels of the image times 16: the
    /// app divides by its size.
    pub fn model(&mut self, all: &Value, assets: &Path, layer: &str, texture: &str) -> Option<u16> {
        self.posed(all, assets, layer, texture, &[], "")
    }

    /// A model with some of its parts' places changed: part, which of its nine numbers, the number.
    pub fn posed(&mut self, all: &Value, assets: &Path, layer: &str, texture: &str, poses: &[(&str, usize, f64)], name: &str) -> Option<u16> {
        let key = (format!("{layer}{name}"), texture.to_string());
        if let Some(m) = self.index.get(&key) {
            return *m;
        }
        let made = all.get(format!("minecraft:{layer}")).and_then(|root| {
            let place = self.texture(assets, texture)?;
            // Half of the texture that is there twice.
            let place = if texture.starts_with("twice ") { [place[0], place[1], place[2] / 2, place[3] / 2] } else { place };
            let mut parts = Vec::new();
            // (ModelPart.createPartLookup calls it that.)
            flatten(root, "root", 255, &mut parts);
            self.models.extend_from_slice(&(parts.len() as u16).to_be_bytes());
            for (part, parent, called) in parts {
                self.models.extend_from_slice(&Key::from(called).0.to_be_bytes());
                self.models.push(parent);
                for (i, v) in part["pose"].as_array()?.iter().enumerate() {
                    let v = poses.iter().find(|p| p.0 == called && p.1 == i).map_or(v.as_f64()?, |p| p.2);
                    self.models.extend_from_slice(&(v as f32).to_be_bytes());
                }
                let (polygons, normals) = (part["polygons"].as_array()?, part["normals"].as_array()?);
                // Where a side can be seen through, the far sides' insides show.
                let clear = |p: &Value| {
                    let at = |i: usize, w: usize| {
                        let l = p.as_array().into_iter().flatten().map(|c| c[3 + i].as_f64().unwrap_or(0.0) * w as f64);
                        let (a, b) = l.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
                        (a.round().max(0.0) as usize, (b.round().max(0.0) as usize).min(w))
                    };
                    let ((u0, u1), (v0, v1)) = (at(0, place[2]), at(1, place[3]));
                    (v0..v1).any(|v| (u0..u1).any(|u| self.image[((place[1] + v) * WIDTH + place[0] + u) * 4 + 3] < 26))
                };
                let open = polygons.iter().any(clear);
                self.models.extend_from_slice(&(polygons.len() as u16 | if open { 0x8000 } else { 0 }).to_be_bytes());
                for (p, n) in polygons.iter().zip(normals) {
                    let corners: Vec<[f64; 5]> = p.as_array()?.iter().map(|c| std::array::from_fn(|i| c[i].as_f64().unwrap_or(0.0))).collect();
                    let middle: [f64; 2] = std::array::from_fn(|i| corners.iter().map(|c| c[3 + i]).sum::<f64>() / corners.len() as f64);
                    for v in n.as_array()? {
                        self.models.extend_from_slice(&(v.as_f64()? as f32).to_be_bytes());
                    }
                    for c in &corners {
                        for v in &c[..3] {
                            self.models.extend_from_slice(&(*v as f32).to_be_bytes());
                        }
                        for i in 0..2 {
                            // A little inwards, so a side never shows its neighbour's texels.
                            let texel = place[i] as f64 + c[3 + i] * place[2 + i] as f64 - (c[3 + i] - middle[i]).signum() * 0.07;
                            self.models.extend_from_slice(&((texel * 16.0).round().clamp(0.0, 65535.0) as u16).to_be_bytes());
                        }
                    }
                }
            }
            self.count += 1;
            Some((self.count - 1) as u16)
        });
        if made.is_none() {
            self.missing.push(format!("{layer} {texture}"));
        }
        self.index.insert(key, made);
        made
    }

    /// What an entity type is drawn with: how it stands, where its looks start (variant, second,
    /// third, colour), which data changes them, then the layers of a grown one and of a baby.
    pub fn describe(&mut self, all: &Value, assets: &Path, name: &str, item: &dyn Fn(&str) -> Option<u16>) -> Vec<u8> {
        let short = strip(name);
        let mut stands = LIVING;
        let mut start = [0u8; 4];
        // The slot of its data, and what it is: see the app's `Says`.
        let mut slots: Vec<(u8, u8)> = Vec::new();
        let mut grown: Vec<Layer> = Vec::new();
        let mut baby: Vec<Layer> = Vec::new();
        let there = |t: &str| assets.join(format!("textures/{t}.png")).exists();
        let has = |m: &str| all.get(format!("minecraft:{m}")).is_some();
        // The models with armour that fits it, grown and small.
        let mut wears = [255u8; 2];
        if let Some((_, model, texture)) = SPECIES.iter().find(|s| s.0 == short) {
            grown.push(Layer::one(model, texture));
            if has(&format!("{model}_baby#main")) && there(&format!("{texture}_baby")) {
                baby.push(Layer::one(&format!("{model}_baby"), &format!("{texture}_baby")));
            }
            wears = [model.to_string(), format!("{model}_baby")].map(|m| self.wearer(&has, &m));
        }
        // MobRenderers' own textures and layers (Horizon's `mobs/render.rs`), in the slots of
        // `remote_mob_data.rs`.
        let names = |i: usize| REGISTRIES[i].1.iter().map(|n| (*n).to_string());
        let climate = |kind: &str, baby: &str, i: usize| names(i).map(|n| format!("entity/{kind}/{kind}_{n}{baby}")).collect::<Vec<_>>();
        match short {
            "cat" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    *list = vec![
                        Layer::each(VARIANT, &format!("cat{b}"), names(0).map(|n| format!("entity/cat/cat_{n}{b}"))),
                        Layer::over(&format!("cat{b}#collar"), &format!("entity/cat/cat_collar{b}")).when(TAME).tint(COLOR),
                    ];
                }
                (start, slots) = ([1, 0, 0, 14], vec![(20, 0x20), (18, 4), (23, 3)]);
            }
            "wolf" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    let files = names(1).map(|n| if n == "pale" { "wolf".to_string() } else { format!("wolf_{n}") });
                    *list = vec![
                        Layer::each(STATE, &format!("wolf{b}"), files.flat_map(|f| ["", "_tame", "_angry"].map(|s| format!("entity/wolf/{f}{s}{b}")))),
                        Layer::over(&format!("wolf{b}#main"), &format!("entity/wolf/wolf_collar{b}")).when(TAME).tint(COLOR),
                    ];
                }
                for (texture, tint) in [("armadillo_scute", WHITE), ("armadillo_scute_overlay", LEATHER)] {
                    let list = item("wolf_armor").map(|i| ("wolf_armor#main".into(), format!("entity/equipment/wolf_body/{texture}"), i));
                    grown.push(Layer { pick: BODY_ITEM, tint, list: list.into_iter().collect(), ..Layer::one("", "") });
                }
                let cracks = ["", "low", "medium", "high"].map(|n| if n.is_empty() { String::new() } else { format!("entity/wolf/wolf_armor_crackiness_{n}") });
                grown.push(Layer::each(CRACKS, "wolf_armor", cracks));
                (start, slots) = ([0, 0, 0, 14], vec![(23, 0x21), (18, 4), (21, 3)]);
            }
            "frog" => (grown, slots) = (vec![Layer::each(VARIANT, "frog", climate("frog", "", 2))], vec![(18, 0x22)]),
            "pig" | "cow" | "chicken" => {
                let i = match short {
                    "pig" => 3,
                    "cow" => 4,
                    _ => 5,
                };
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    let mut l = Layer::each(VARIANT, &format!("{short}{b}"), climate(short, b, i));
                    for (n, m) in [(1, "warm"), (2, "cold")] {
                        let model = format!("{m}_{short}{b}#main");
                        if has(&model) {
                            l.list[n].0 = model;
                        }
                    }
                    *list = vec![l];
                }
                if short == "pig" {
                    grown.push(Layer::over("pig#saddle", "entity/equipment/pig_saddle/saddle").when(SADDLED));
                }
                slots = vec![(if short == "pig" { 19 } else { 18 }, 0x20 + i as u8)];
            }
            "mooshroom" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    *list = vec![Layer::each(VARIANT, &format!("mooshroom{b}"), ["red", "brown"].map(|n| format!("entity/cow/mooshroom_{n}{b}")))];
                }
                slots = vec![(18, 1)];
            }
            "sheep" => {
                grown.push(Layer::over("sheep#wool_undercoat", "entity/sheep/sheep_wool_undercoat").when(DYED).tint(WOOL));
                grown.push(Layer::over("sheep#wool", "entity/sheep/sheep_wool").when(UNSHEARED).tint(WOOL));
                baby.push(Layer::over("sheep_baby#wool", "entity/sheep/sheep_wool_baby").when(UNSHEARED).tint(WOOL));
                slots = vec![(18, 5)];
            }
            "rabbit" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    let names = ["brown", "white", "black", "white_splotched", "gold", "salt", "caerbannog", "toast"];
                    *list = vec![Layer::each(STATE, &format!("rabbit{b}"), names.map(|n| format!("entity/rabbit/rabbit_{n}{b}")))];
                }
                slots = vec![(18, 1)];
            }
            "parrot" => {
                grown = vec![Layer::each(VARIANT, "parrot", ["red_blue", "blue", "green", "yellow_blue", "grey"].map(|n| format!("entity/parrot/parrot_{n}")))];
                slots = vec![(20, 1)];
            }
            "axolotl" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    *list = vec![Layer::each(VARIANT, &format!("axolotl{b}"), ["lucy", "wild", "gold", "cyan", "blue"].map(|n| format!("entity/axolotl/axolotl_{n}{b}")))];
                }
                slots = vec![(18, 1)];
            }
            "llama" | "trader_llama" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    *list = vec![Layer::each(VARIANT, &format!("{short}{b}"), ["creamy", "white", "brown", "gray"].map(|n| format!("entity/llama/llama_{n}{b}")))];
                }
                let carpets = crate::fixtures::DYES.iter().filter_map(|(d, _)| Some(("llama#decor".to_string(), format!("entity/equipment/llama_body/{d}"), item(&format!("{d}_carpet"))?)));
                grown.push(Layer { pick: BODY_ITEM, list: carpets.collect(), ..Layer::one("", "") });
                if short == "trader_llama" {
                    grown.push(Layer::over("llama#decor", "entity/equipment/llama_body/trader_llama").when(BARE));
                    baby.push(Layer::over("llama_baby#decor", "entity/equipment/llama_body/trader_llama_baby"));
                }
                slots = vec![(21, 1)];
            }
            "fox" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    *list = vec![Layer::each(STATE, &format!("fox{b}"), ["", "_snow", "_sleep", "_snow_sleep"].map(|n| format!("entity/fox/fox{n}{b}")))];
                }
                slots = vec![(18, 1)];
            }
            "panda" => {
                let genes = ["normal", "lazy", "worried", "playful", "brown", "weak", "aggressive"];
                grown = vec![Layer::each(STATE, "panda", genes.map(|g| if g == "normal" { "entity/panda/panda".into() } else { format!("entity/panda/panda_{g}") }))];
                baby = vec![Layer::each(STATE, "panda_baby", genes.map(|g| if g == "normal" { "entity/panda/panda_baby".into() } else { format!("entity/panda/{g}_panda_baby") }))];
                slots = vec![(21, 1), (22, 11)];
            }
            "horse" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    let model = format!("horse{b}");
                    *list = vec![
                        Layer::each(VARIANT, &model, ["white", "creamy", "chestnut", "brown", "black", "gray", "darkbrown"].map(|n| format!("entity/horse/horse_{n}{b}"))),
                        Layer::each(SECOND, &model, ["", "white", "whitefield", "whitedots", "blackdots"].map(|n| if n.is_empty() { String::new() } else { format!("entity/horse/horse_markings_{n}{b}") })),
                    ];
                }
                slots = vec![(19, 6)];
            }
            "tropical_fish" => {
                let sizes = [("small", "a"), ("large", "b")];
                let body = sizes.iter().flat_map(|(m, l)| (0..6).map(move |_| (format!("tropical_fish_{m}#main"), format!("entity/fish/tropical_{l}"), 0)));
                let pattern = sizes.iter().flat_map(|(m, l)| (1..7).map(move |n| (format!("tropical_fish_{m}#pattern"), format!("entity/fish/tropical_{l}_pattern_{n}"), 0)));
                grown = vec![
                    Layer { pick: VARIANT, tint: SECOND_DYE, list: body.collect(), ..Layer::one("", "") },
                    Layer { pick: VARIANT, tint: THIRD_DYE, list: pattern.collect(), ..Layer::one("", "") },
                ];
                slots = vec![(17, 8)];
            }
            "salmon" => {
                let sizes = ["salmon_small#main", "salmon#main", "salmon_large#main"];
                grown = vec![Layer { pick: VARIANT, list: sizes.map(|m| (m.into(), "entity/fish/salmon".into(), 0)).into(), ..Layer::one("", "") }];
                (start, slots) = ([1, 0, 0, 0], vec![(17, 1)]);
            }
            "pufferfish" => {
                let sizes = ["pufferfish_small#main", "pufferfish_medium#main", "pufferfish_big#main"];
                grown = vec![Layer { pick: VARIANT, list: sizes.map(|m| (m.into(), "entity/fish/pufferfish".into(), 0)).into(), ..Layer::one("", "") }];
                slots = vec![(17, 1)];
            }
            "shulker" => {
                let list = crate::fixtures::DYES.iter().map(|d| format!("entity/shulker/shulker_{}", d.0)).chain(["entity/shulker/shulker".to_string()]);
                grown = vec![Layer::each(VARIANT, "shulker", list)];
                (start, slots) = ([16, 0, 0, 0], vec![(18, 1)]);
            }
            "copper_golem" => {
                let stages = ["", "_exposed", "_weathered", "_oxidized"];
                grown = vec![
                    Layer::each(VARIANT, "copper_golem", stages.map(|n| format!("entity/copper_golem/copper_golem{n}"))),
                    Layer::each(VARIANT, "copper_golem", stages.map(|n| format!("entity/copper_golem/copper_golem_eyes{n}"))).shine(GLOWS),
                ];
                slots = vec![(16, 1)];
            }
            "villager" | "zombie_villager" => {
                let folder = format!("entity/{short}");
                let types = ["desert", "jungle", "plains", "savanna", "snow", "swamp", "taiga"];
                let jobs = ["", "armorer", "butcher", "cartographer", "cleric", "farmer", "fisherman", "fletcher", "leatherworker", "librarian", "mason", "nitwit", "shepherd", "toolsmith", "weaponsmith"];
                let file = |g: &str, n: &str| if n.is_empty() { String::new() } else { format!("{folder}/{g}/{n}") };
                // VillagerMetadataSection: what hat each has, 1 half a hat, 2 a whole one.
                let hats = |mut l: Layer| {
                    for m in &mut l.list {
                        let data = crate::read_json(&assets.join(format!("textures/{}.png.mcmeta", m.1)));
                        m.2 = data.and_then(|d| ["none", "partial", "full"].iter().position(|h| d["villager"]["hat"] == *h)).unwrap_or(0) as u16;
                    }
                    l
                };
                grown.push(hats(Layer::each(VARIANT, short, types.map(|t| file("type", t)))).when(HATTED));
                grown.push(hats(Layer::each(SECOND, short, jobs.map(|t| file("profession", t)))));
                grown.push(Layer::each(THIRD, short, ["stone", "iron", "gold", "emerald", "diamond"].map(|t| file("profession_level", t))).when(HAS_JOB));
                baby.push(Layer::each(VARIANT, &format!("{short}_baby"), types.map(|t| file("baby", t))));
                (start, slots) = ([2, 0, 0, 0], vec![(if short == "villager" { 19 } else { 20 }, 7)]);
            }
            "slime" => {
                grown.push(Layer::over("slime#outer", "entity/slime/slime").shine(SEE_THROUGH));
            }
            "sulfur_cube" => {
                // What is in it shows through.
                let inner = |b: &str| Layer::over(&format!("sulfur_cube{b}#inner"), &format!("entity/sulfur_cube/sulfur_cube_inner{b}")).when(EMPTY);
                let outer = |b: &str| Layer::one(&format!("sulfur_cube{b}"), &format!("entity/sulfur_cube/sulfur_cube_outer{b}")).shine(SEE_THROUGH);
                (grown, baby) = (vec![inner(""), outer("")], vec![inner("_small"), outer("_small")]);
            }
            "phantom" => grown.push(Layer::over("phantom#main", "entity/phantom/phantom_eyes").shine(GLOWS)),
            "spider" | "cave_spider" => grown.push(Layer::over(&format!("{short}#main"), "entity/spider/spider_eyes").shine(GLOWS)),
            "enderman" => grown.push(Layer::over("enderman#main", "entity/enderman/enderman_eyes").shine(GLOWS)),
            "breeze" => {
                grown.push(Layer::over("breeze#wind", "twice entity/breeze/breeze_wind").shine(WIND));
                grown.push(Layer::over("breeze#eyes", "entity/breeze/breeze_eyes").shine(GLOWS));
            }
            "bee" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    *list = vec![Layer::each(STATE, &format!("bee{b}"), ["", "_angry", "_nectar", "_angry_nectar"].map(|n| format!("entity/bee/bee{n}{b}")))];
                }
            }
            "ghast" => grown = vec![Layer::each(STATE, "ghast", ["", "_shooting"].map(|n| format!("entity/ghast/ghast{n}")))],
            "vex" => grown = vec![Layer::each(STATE, "vex", ["", "_charging"].map(|n| format!("entity/illager/vex{n}")))],
            "wither" => {
                grown = vec![
                    Layer::each(STATE, "wither", ["", "_invulnerable"].map(|n| format!("entity/wither/wither{n}"))),
                    Layer::over("wither#armor", "twice entity/wither/wither_armor").when(POWERED).shine(WITHER_SWIRL),
                ];
            }
            "creeper" => grown.push(Layer::over("creeper#armor", "twice entity/creeper/creeper_armor").when(POWERED).shine(SWIRL)),
            "creaking" => grown.push(Layer::over("creaking#eyes", "entity/creaking/creaking_eyes").when(EYES).shine(GLOWS)),
            "iron_golem" => {
                let cracks = ["", "low", "medium", "high"].map(|n| if n.is_empty() { String::new() } else { format!("entity/iron_golem/iron_golem_crackiness_{n}") });
                grown.push(Layer::each(CRACKS, "iron_golem", cracks));
            }
            "happy_ghast" => {
                let list = crate::fixtures::DYES.iter().filter_map(|(d, _)| Some(("happy_ghast_harness#main".to_string(), format!("entity/equipment/happy_ghast_body/{d}_harness"), item(&format!("{d}_harness"))?)));
                grown.push(Layer { pick: BODY_ITEM, list: list.collect(), ..Layer::one("", "") });
                grown.push(Layer::over("happy_ghast_ropes#main", "entity/ghast/happy_ghast_ropes").when(ROPES));
                baby.push(Layer::over("happy_ghast_baby_ropes#main", "entity/ghast/happy_ghast_ropes").when(ROPES));
            }
            "sniffer" => baby = vec![Layer::one("sniffer_baby", "entity/sniffer/snifflet")],
            "warden" => {
                for (model, texture, tint) in [
                    ("bioluminescent", "warden_bioluminescent_layer", WHITE), ("pulsating_spots", "warden_pulsating_spots_1", SPOTS),
                    ("pulsating_spots", "warden_pulsating_spots_2", OTHER_SPOTS), ("tendrils", "warden", TENDRILS), ("heart", "warden_heart", HEART),
                ] {
                    grown.push(Layer::over(&format!("warden#{model}"), &format!("entity/warden/{texture}")).tint(tint).shine(FAINT));
                }
            }
            "nautilus" | "zombie_nautilus" => {
                if short == "zombie_nautilus" {
                    let list = [("zombie_nautilus#main", "zombie_nautilus"), ("zombie_nautilus_coral#main", "zombie_nautilus_coral")];
                    grown = vec![Layer { pick: VARIANT, list: list.map(|(m, t)| (m.into(), format!("entity/nautilus/{t}"), 0)).into(), ..Layer::one("", "") }];
                    slots = vec![(21, 0x26)];
                }
                let armour = ["copper", "iron", "golden", "diamond", "netherite"].iter().filter_map(|m| {
                    let file = if *m == "golden" { "gold" } else { m };
                    Some(("nautilus_armor#main".to_string(), format!("entity/equipment/nautilus_body/{file}"), item(&format!("{m}_nautilus_armor"))?))
                });
                grown.push(Layer { pick: BODY_ITEM, list: armour.collect(), ..Layer::one("", "") });
                grown.push(Layer::over("nautilus#saddle", "entity/equipment/nautilus_saddle/saddle").when(SADDLED));
            }
            "drowned" => {
                grown.push(Layer::over("drowned#outer", "entity/zombie/drowned_outer_layer"));
                baby.push(Layer::over("drowned_baby#outer", "entity/zombie/drowned_outer_layer_baby"));
            }
            "stray" => grown.push(Layer::over("stray#outer", "entity/skeleton/stray_overlay")),
            "bogged" => {
                grown.push(Layer::over("bogged#outer", "entity/skeleton/bogged_overlay").when(UNSHEARED));
                slots = vec![(16, 12)];
            }
            "strider" => {
                for (list, b) in [(&mut grown, ""), (&mut baby, "_baby")] {
                    *list = vec![Layer::each(STATE, &format!("strider{b}"), ["", "_cold"].map(|n| format!("entity/strider/strider{n}{b}")))];
                }
                grown.push(Layer::over("strider#saddle", "entity/equipment/strider_saddle/saddle").when(SADDLED));
            }
            "player" | "mannequin" => {
                // The slim model and the wide one; the app moves them to the skin's place.
                grown = vec![Layer { pick: SKIN, list: vec![("player_slim#main".into(), skin(0), 0), ("player#main".into(), skin(9), 0)], ..Layer::one("", "") }];
                wears = [self.wearer(&has, "player"), self.wearer(&has, "player_slim")];
            }
            "armor_stand" => {
                grown = vec![Layer::one("armor_stand", "entity/armorstand/armorstand")];
                baby = vec![Layer::one("armor_stand_small", "entity/armorstand/armorstand")];
                wears = ["armor_stand", "armor_stand_small"].map(|m| self.wearer(&has, m));
            }
            "arrow" => (stands, grown, slots) = (ARROW, vec![Layer::each(VARIANT, "arrow", ["arrow", "arrow_tipped"].map(|n| format!("entity/projectiles/{n}")))], vec![(11, 13)]),
            "spectral_arrow" => (stands, grown) = (ARROW, vec![Layer::one("arrow", "entity/projectiles/arrow_spectral")]),
            "cushion" => {
                (stands, slots) = (CUSHION, vec![(8, 1)]);
                grown = vec![Layer::each(VARIANT, "cushion", crate::fixtures::DYES.iter().map(|d| format!("entity/cushion/{}_cushion", d.0)))];
            }
            "trident" => (stands, grown) = (ARROW, vec![Layer::one("trident", "entity/trident/trident")]),
            "end_crystal" => (stands, grown) = (CRYSTAL, vec![Layer::one("end_crystal", "entity/end_crystal/end_crystal")]),
            "ender_dragon" => (stands, grown) = (DRAGON, vec![Layer::one("ender_dragon", "entity/enderdragon/dragon"), Layer::over("ender_dragon#main", "entity/enderdragon/dragon_eyes").shine(GLOWS)]),
            "wither_skull" => (stands, grown, slots) = (SKULL, vec![Layer::each(VARIANT, "wither_skull", ["wither", "wither_invulnerable"].map(|n| format!("entity/wither/{n}")))], vec![(8, 1)]),
            "shulker_bullet" => (stands, grown) = (BULLET, vec![Layer::one("shulker_bullet", "entity/shulker/spark")]),
            "llama_spit" => (stands, grown) = (SPIT, vec![Layer::one("llama_spit", "entity/llama/llama_spit")]),
            "wind_charge" | "breeze_wind_charge" => (stands, grown) = (WIND_CHARGE, vec![Layer::over("wind_charge#main", "twice entity/projectiles/wind_charge").shine(WIND)]),
            "evoker_fangs" => (stands, grown) = (FANGS, vec![Layer::one("evoker_fangs", "entity/illager/evoker_fangs")]),
            "leash_knot" => (stands, grown) = (FLOATS, vec![Layer::one("leash_knot", "entity/lead_knot/lead_knot")]),
            "snowball" | "egg" | "ender_pearl" | "eye_of_ender" | "experience_bottle" | "splash_potion" | "lingering_potion" | "fireball" | "small_fireball" | "firework_rocket" | "ominous_item_spawner"
            | "dragon_fireball" => {
                stands = THROWN;
                let held = match short {
                    "eye_of_ender" => "ender_eye",
                    "fireball" | "small_fireball" | "dragon_fireball" => "fire_charge",
                    _ => short,
                };
                // Its item until it says another, in the variant and the second.
                let n = item(held).unwrap_or(0).to_be_bytes();
                start = [n[0], n[1], 0, 0];
            }
            _ if short.ends_with("_chest_boat") || short.ends_with("_chest_raft") => {
                stands = BOAT;
                let wood = &short[..short.len() - 11];
                grown = vec![Layer::one(&format!("chest_boat/{wood}"), &format!("entity/chest_boat/{wood}"))];
            }
            _ if short.ends_with("_boat") || short.ends_with("_raft") => {
                stands = BOAT;
                let wood = &short[..short.len() - 5];
                grown = vec![Layer::one(&format!("boat/{wood}"), &format!("entity/boat/{wood}"))];
            }
            _ if short.ends_with("minecart") => (stands, grown) = (MINECART, vec![Layer::one("minecart", "entity/minecart/minecart")]),
            _ => {}
        }
        let undead = matches!(short, "zombie_horse" | "skeleton_horse");
        if matches!(short, "horse" | "donkey" | "mule" | "camel" | "camel_husk") || undead {
            grown.push(Layer::over(&format!("{short}#saddle"), &format!("entity/equipment/{short}_saddle/saddle")).when(SADDLED));
        }
        if short == "horse" || undead {
            let model = if undead { "undead_horse_armor#main" } else { "horse_armor#main" };
            let (mut plain, mut leather) = (Vec::new(), Vec::new());
            for m in ["leather", "copper", "iron", "golden", "diamond", "netherite"] {
                let file = if m == "golden" { "gold" } else { m };
                let list = if m == "leather" { &mut leather } else { &mut plain };
                list.extend(item(&format!("{m}_horse_armor")).map(|i| (model.to_string(), format!("entity/equipment/horse_body/{file}"), i)));
            }
            let over = leather.iter().map(|l| (l.0.clone(), format!("{}_overlay", l.1), l.2)).collect();
            for (list, tint) in [(plain, WHITE), (leather, LEATHER), (over, WHITE)] {
                grown.push(Layer { pick: BODY_ITEM, tint, list, ..Layer::one("", "") });
            }
        }
        let mut out = vec![stands];
        out.extend_from_slice(&start);
        out.push(slots.len() as u8);
        out.extend(slots.iter().flat_map(|s| [s.0, s.1]));
        out.extend(wears);
        for list in [grown, baby] {
            out.push(list.len() as u8);
            for l in list {
                out.extend_from_slice(&[l.pick, l.tint, l.when, l.shine, l.list.len() as u8]);
                for (model, texture, item) in &l.list {
                    let m = if texture.is_empty() { None } else { self.model(all, assets, model, texture) };
                    out.extend_from_slice(&m.unwrap_or(0xFFFF).to_be_bytes());
                    out.extend_from_slice(&item.to_be_bytes());
                }
            }
        }
        out
    }

    /// Where a texture is in the image, for what is drawn without a model; nowhere is all zeros.
    pub fn picture(&mut self, assets: &Path, name: &str) -> [u16; 4] {
        self.texture(assets, name).map_or([0; 4], |p| p.map(|v| v as u16))
    }

    /// The number of a model's armour, if it has any.
    fn wearer(&mut self, has: &dyn Fn(&str) -> bool, model: &str) -> u8 {
        if !has(&format!("{model}#helmet")) {
            return 255;
        }
        let n = self.wearers.iter().position(|w| w == model).unwrap_or_else(|| {
            self.wearers.push(model.into());
            self.wearers.len() - 1
        });
        n as u8
    }

    /// What people wear, for the pack: every wearer's four models (made of leather, its first texture), where each
    /// folder has the textures of every stuff and then leather's overlay, skins' places, the models with a name,
    /// and the trims.
    pub fn worn(&mut self, all: &Value, assets: &Path) -> Vec<u8> {
        const FOLDERS: [&str; 3] = ["humanoid", "humanoid_leggings", "humanoid_baby"];
        let mut out = vec![self.wearers.len() as u8];
        for w in self.wearers.clone() {
            let small = w.ends_with("_baby");
            for (i, place) in ["helmet", "chestplate", "leggings", "boots"].iter().enumerate() {
                let folder = FOLDERS[if small { 2 } else { usize::from(i == 2) }];
                let m = self.model(all, assets, &format!("{w}#{place}"), &format!("entity/equipment/{folder}/leather"));
                out.extend_from_slice(&m.unwrap_or(0xFFFF).to_be_bytes());
            }
            out.push(if small { 2 } else { 0 });
        }
        for folder in FOLDERS {
            for stuff in ARMOUR.iter().chain(&["leather_overlay"]) {
                let at = self.texture(assets, &format!("entity/equipment/{folder}/{stuff}"));
                at.map_or([0xFFFF; 2], |p| [p[0] as u16, p[1] as u16]).iter().for_each(|v| out.extend_from_slice(&v.to_be_bytes()));
            }
        }
        out.push((18 + FETCHED) as u8);
        for i in 0..18 + FETCHED {
            self.picture(assets, &skin(i))[..2].iter().for_each(|v| out.extend_from_slice(&v.to_be_bytes()));
        }
        let named = [
            ("elytra", "elytra#main", "entity/equipment/wings/elytra"), ("elytra_baby", "elytra_baby#main", "entity/equipment/wings/elytra"), ("cape", "player#cape", "room64x32 cape0"),
            ("ears", "player#ears", "entity/player/wide/alex"), ("stinger", "bee_stinger#main", "entity/bee/bee_stinger"), ("arrow", "arrow#main", "entity/projectiles/arrow"),
            ("spin_attack", "spin_attack#main", "entity/trident/trident_riptide"),
        ];
        out.push(named.len() as u8);
        for (name, model, texture) in named {
            crate::put_name(&mut out, name);
            out.extend_from_slice(&self.model(all, assets, model, texture).unwrap_or(0xFFFF).to_be_bytes());
        }
        // Trims: which of the eight shades each texel is, nought for none, on a body and on leggings; then the shades.
        let files = |folder: &str| {
            let mut l: Vec<String> = std::fs::read_dir(assets.join(folder)).into_iter().flatten().filter_map(|f| Some(f.ok()?.file_name().to_str()?.strip_suffix(".png")?.to_string())).collect();
            l.sort();
            l
        };
        let shades = read_rgba(&assets.join("textures/palettes/trim_base.png")).map(|p| p.0).unwrap_or_default();
        let patterns = files("textures/trims/entity/humanoid");
        out.push(patterns.len() as u8);
        for p in &patterns {
            crate::put_name(&mut out, p);
            for folder in &FOLDERS[..2] {
                let px = read_rgba(&assets.join(format!("textures/trims/entity/{folder}/{p}.png"))).map(|p| p.0).unwrap_or_default();
                let mut at: Vec<u8> = px.chunks_exact(4).map(|t| if t[3] == 0 { 0 } else { shades.chunks_exact(4).position(|s| s[..3] == t[..3]).map_or(0, |i| i as u8 + 1) }).collect();
                at.resize(64 * 32, 0);
                out.extend(at);
            }
        }
        let palettes = files("textures/palettes/trim");
        out.push(palettes.len() as u8);
        for p in &palettes {
            crate::put_name(&mut out, p);
            let mut px = read_rgba(&assets.join(format!("textures/palettes/trim/{p}.png"))).map(|p| p.0).unwrap_or_default();
            px.resize(8 * 4, 255);
            out.extend(px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
        }
        out
    }

    /// The models, for the pack.
    pub fn write(&self, pack: &mut Vec<u8>) {
        pack.extend_from_slice(&self.count.to_be_bytes());
        pack.extend_from_slice(&self.models);
        pack.extend_from_slice(&(WIDTH as u32).to_be_bytes());
        pack.extend_from_slice(&(self.height() as u32).to_be_bytes());
        println!("{} entity models, {} KiB; their textures {WIDTH}x{}", self.count, self.models.len() / 1024, self.height());
        if !self.missing.is_empty() {
            println!("entity models not found: {:?}", self.missing);
        }
    }
}

/// Every keyframe animation, for the pack.
pub fn animations(data: &Value) -> Vec<u8> {
    fn three(out: &mut Vec<u8>, v: &Value) {
        (0..3).for_each(|i| out.extend_from_slice(&(v[i].as_f64().unwrap_or(0.0) as f32).to_be_bytes()));
    }
    let mut out = Vec::new();
    let all = data["animations"].as_object().expect("animations in mob-data.json");
    out.extend_from_slice(&(all.len() as u16).to_be_bytes());
    for (name, a) in all {
        out.extend_from_slice(&Key::from(name.as_str()).0.to_be_bytes());
        out.extend_from_slice(&(a["length"].as_f64().unwrap_or(0.0) as f32).to_be_bytes());
        out.push(u8::from(a["looping"] == true));
        let channels: Vec<(&String, &Value)> = a["bones"].as_object().into_iter().flatten().flat_map(|(b, l)| l.as_array().into_iter().flatten().map(move |c| (b, c))).collect();
        out.push(channels.len() as u8);
        for (bone, c) in channels {
            out.extend_from_slice(&Key::from(bone.as_str()).0.to_be_bytes());
            let frames = c["keyframes"].as_array().map_or(&[][..], |k| k);
            out.extend_from_slice(&[["position", "rotation", "scale"].iter().position(|t| c["target"] == *t).expect("a known target") as u8, frames.len() as u8]);
            for k in frames {
                out.extend_from_slice(&(k[0].as_f64().unwrap_or(0.0) as f32).to_be_bytes());
                three(&mut out, &k[1]);
                three(&mut out, &k[2]);
                out.push(u8::from(k[3] == "catmullrom"));
            }
        }
    }
    out
}

/// A model's parts, parents first.
fn flatten<'a>(part: &'a Value, name: &'a str, parent: u8, out: &mut Vec<(&'a Value, u8, &'a str)>) {
    let me = out.len() as u8;
    out.push((part, parent, name));
    for (name, child) in part["children"].as_object().into_iter().flatten() {
        flatten(child, name, me, out);
    }
}

/// One side of a model: its corners in pixels and where they are in the texture, 0 to 1.
pub struct Side {
    pub pos: [[f64; 3]; 4],
    pub uv: [[f64; 2]; 4],
}

/// A model's sides as they stand, for pictures of items.
pub fn sides(all: &Value, layer: &str) -> Vec<Side> {
    fn walk(part: &Value, at: crate::fixtures::M, out: &mut Vec<Side>) {
        let pose: Vec<f64> = part["pose"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        let Ok(pose) = <[f64; 9]>::try_from(pose) else { return };
        let at = at.then(crate::fixtures::M::pose(&pose));
        for p in part["polygons"].as_array().into_iter().flatten().filter_map(Value::as_array) {
            let c: Vec<[f64; 5]> = p.iter().map(|c| std::array::from_fn(|i| c[i].as_f64().unwrap_or(0.0))).collect();
            if c.len() == 4 {
                out.push(Side { pos: std::array::from_fn(|k| at.point([c[k][0], c[k][1], c[k][2]])), uv: std::array::from_fn(|k| [c[k][3], c[k][4]]) });
            }
        }
        for child in part["children"].as_object().into_iter().flat_map(|c| c.values()) {
            walk(child, at, out);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = all.get(format!("minecraft:{layer}")) {
        walk(root, crate::fixtures::M::HERE, &mut out);
    }
    out
}
