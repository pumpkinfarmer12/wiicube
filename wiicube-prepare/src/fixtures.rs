//! Blocks (and items) whose look the game's code draws from entity models: heads, banners, shulker
//! boxes, signs' texts, bells, pots, books. Each state of such a block names a fixture: the models
//! and where in the block they stand (Horizon's `block_entity_render.rs`).

use std::path::Path;

use serde_json::Value;

use crate::entities::Entities;

/// Rows of a 3 × 4 matrix; a block is 1 wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M(pub [[f64; 4]; 3]);

impl M {
    pub const HERE: M = M([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);

    pub fn moved(x: f64, y: f64, z: f64) -> M {
        M([[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]])
    }

    pub fn scaled(x: f64, y: f64, z: f64) -> M {
        M([[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, z, 0.0]])
    }

    /// About an axis, in radians.
    pub fn turned(axis: usize, by: f64) -> M {
        let (s, c) = by.sin_cos();
        match axis {
            0 => M([[1.0, 0.0, 0.0, 0.0], [0.0, c, -s, 0.0], [0.0, s, c, 0.0]]),
            1 => M([[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]]),
            _ => M([[c, -s, 0.0, 0.0], [s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]),
        }
    }

    fn quat([x, y, z, w]: [f64; 4]) -> M {
        M([
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
            [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
            [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
        ])
    }

    pub fn then(self, o: M) -> M {
        M(std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| self.0[r][k] * o.0[k][c]).sum::<f64>() + if c == 3 { self.0[r][3] } else { 0.0 })))
    }

    pub fn point(&self, p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|r| (0..3).map(|k| self.0[r][k] * p[k]).sum::<f64>() + self.0[r][3])
    }

    /// A part's own place, in pixels: z, then y, then x.
    pub fn pose(p: &[f64; 9]) -> M {
        M::moved(p[0], p[1], p[2]).then(M::turned(2, p[5])).then(M::turned(1, p[4])).then(M::turned(0, p[3])).then(M::scaled(p[6], p[7], p[8]))
    }

    /// An item definition's `transformation`.
    pub fn of(v: Option<&Value>) -> M {
        let Some(v) = v.filter(|v| v.is_object()) else { return M::HERE };
        let list = |k: &str| -> Vec<f64> { v[k].as_array().into_iter().flatten().filter_map(Value::as_f64).collect() };
        let three = |k: &str, or: f64| <[f64; 3]>::try_from(list(k)).unwrap_or([or; 3]);
        let turn = |k: &str| M::quat(<[f64; 4]>::try_from(list(k)).unwrap_or([0.0, 0.0, 0.0, 1.0]));
        let (t, s) = (three("translation", 0.0), three("scale", 1.0));
        M::moved(t[0], t[1], t[2]).then(turn("left_rotation")).then(M::scaled(s[0], s[1], s[2])).then(turn("right_rotation"))
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        for v in self.0.iter().flatten() {
            out.extend_from_slice(&(*v as f32).to_be_bytes());
        }
    }
}

const PIXEL: f64 = 1.0 / 16.0;

pub const DYES: [(&str, u32); 16] = [
    ("white", 0xF9FFFE), ("orange", 0xF9801D), ("magenta", 0xC74EBD), ("light_blue", 0x3AB3DA), ("yellow", 0xFED83D), ("lime", 0x80C71F), ("pink", 0xF38BAA), ("gray", 0x474F52),
    ("light_gray", 0x9D9D97), ("cyan", 0x169C9C), ("purple", 0x8932B8), ("blue", 0x3C44AA), ("brown", 0x835432), ("green", 0x5E7C16), ("red", 0xB02E26), ("black", 0x1D1D21),
];

pub fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// A model layer, its texture and its tint.
pub type Piece = (&'static str, String, [u8; 3]);

fn head(kind: &str) -> Option<Piece> {
    let (layer, texture) = match kind {
        "skeleton" => ("skeleton_skull#main", "entity/skeleton/skeleton"),
        "wither_skeleton" => ("wither_skeleton_skull#main", "entity/skeleton/wither_skeleton"),
        "zombie" => ("zombie_head#main", "entity/zombie/zombie"),
        "creeper" => ("creeper_head#main", "entity/creeper/creeper"),
        "dragon" => ("dragon_skull#main", "entity/enderdragon/dragon"),
        "piglin" => ("piglin_head#main", "entity/piglin/piglin"),
        "player" => ("player_head#main", "entity/player/slim/steve"),
        _ => return None,
    };
    Some((layer, texture.into(), [255; 3]))
}

fn dye(name: &str) -> [u8; 3] {
    DYES.iter().find(|d| d.0 == name).map_or([255; 3], |d| rgb(d.1))
}

/// What an item definition's special model is made of.
pub fn special(m: &Value) -> Vec<Piece> {
    let name = |k: &str| m[k].as_str().map(crate::strip).unwrap_or("").to_string();
    let white = [255; 3];
    match m["type"].as_str().map_or("", crate::strip) {
        "shulker_box" => vec![("shulker_box#main", format!("entity/shulker/{}", name("texture")), white)],
        "head" => head(&name("kind")).into_iter().collect(),
        "player_head" => head("player").into_iter().collect(),
        "banner" => vec![
            ("standing_banner#main", "entity/banner/banner_base".into(), white),
            ("standing_banner#flag", "entity/banner/banner_base".into(), white),
            ("standing_banner#flag", "entity/banner/base".into(), dye(&name("color"))),
        ],
        "conduit" => vec![("conduit#shell", "entity/conduit/base".into(), white)],
        "decorated_pot" => pot(),
        "shield" => vec![("shield#main", "entity/shield/shield_base_nopattern".into(), white)],
        "trident" => vec![("trident#main", "entity/trident/trident".into(), white)],
        "chest" => vec![("chest#main", format!("entity/chest/{}", name("texture")), white)],
        "copper_golem_statue" => {
            let texture = name("texture").trim_start_matches("textures/").trim_end_matches(".png").to_string();
            vec![(statue(&name("pose")), texture, white)]
        }
        _ => Vec::new(),
    }
}

fn pot() -> Vec<Piece> {
    vec![
        ("decorated_pot_base#main", "entity/decorated_pot/decorated_pot_base".into(), [255; 3]),
        ("decorated_pot_sides#main", "entity/decorated_pot/decorated_pot_side".into(), [255; 3]),
    ]
}

fn statue(pose: &str) -> &'static str {
    match pose {
        "running" => "copper_golem_running#main",
        "sitting" => "copper_golem_sitting#main",
        "star" => "copper_golem_star#main",
        _ => "copper_golem#main",
    }
}

/// Degrees to radians, the way the game's `Axis.YP` takes them here.
fn facing(p: &serde_json::Map<String, Value>) -> f64 {
    match p.get("facing").and_then(Value::as_str) {
        Some("west") => 90.0,
        Some("north") => 180.0,
        Some("east") => 270.0,
        _ => 0.0,
    }
}

// What a fixture is, as the app reads it.
const PLAIN: u8 = 0;
/// Two places: the texts of its front and its back.
const SIGN: u8 = 1;
const HANGING_SIGN: u8 = 2;
const BANNER: u8 = 3;
const WALL_BANNER: u8 = 4;
/// A player's head: whose, the block entity says.
const HEAD: u8 = 5;
const BELL: u8 = 6;
/// A closed and an open book.
const TABLE: u8 = 7;
const SHULKER: u8 = 8;
const BEACON: u8 = 9;
/// Its lid opens.
const CHEST: u8 = 10;

/// The fixture of a block's state, for the pack: kind, tint, models, places.
pub fn fixture(all: &Value, assets: &Path, name: &str, p: &serde_json::Map<String, Value>, entities: &mut Entities) -> Option<Vec<u8>> {
    let prop = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
    let rotation = || prop("rotation").parse::<f64>().unwrap_or(0.0) * 22.5;
    let y = |d: f64| M::turned(1, -d.to_radians());
    let half = M::moved(0.5, 0.0, 0.5);
    let middle = M::moved(0.5, 0.5, 0.5);
    let small = M::scaled(PIXEL, PIXEL, PIXEL);
    let (mut kind, mut tint) = (PLAIN, [255u8; 3]);
    let mut pieces: Vec<Piece> = Vec::new();
    let mut models: Vec<u16> = Vec::new();
    let mut places = vec![M::HERE];
    let wall = name.contains("_wall_");
    if let Some(kind_name) = name.strip_suffix("_head").or_else(|| name.strip_suffix("_skull")) {
        let kind_name = kind_name.strip_suffix("_wall").unwrap_or(kind_name);
        if kind_name == "player" {
            kind = HEAD;
        } else {
            pieces.extend(head(kind_name));
        }
        places[0] = if wall {
            let d = facing(p);
            let (sx, sz) = match d as i32 {
                90 => (-1.0, 0.0),
                180 => (0.0, -1.0),
                270 => (1.0, 0.0),
                _ => (0.0, 1.0),
            };
            M::moved(0.5 - sx * 0.25, 0.25, 0.5 - sz * 0.25).then(y(d + 180.0))
        } else {
            half.then(y(rotation()))
        }
        .then(M::scaled(-PIXEL, -PIXEL, PIXEL));
    } else if let Some(color) = name.strip_suffix("_banner") {
        let on_wall = color.strip_suffix("_wall");
        tint = dye(on_wall.unwrap_or(color));
        kind = if on_wall.is_some() { WALL_BANNER } else { BANNER };
        let base = "entity/banner/banner_base";
        let (pole, flag) = if on_wall.is_some() { ("wall_banner#main", "wall_banner#flag") } else { ("standing_banner#main", "standing_banner#flag") };
        pieces.extend([(pole, base.into(), [255; 3]), (flag, base.into(), [255; 3]), (flag, "entity/banner/base".into(), [255; 3])]);
        let s = 2.0 / 3.0 * PIXEL;
        places[0] = half.then(y(if on_wall.is_some() { facing(p) } else { rotation() })).then(M::scaled(s, -s, -s));
    } else if name.ends_with("_sign") {
        let hanging = name.ends_with("hanging_sign");
        kind = if hanging { HANGING_SIGN } else { SIGN };
        let angle = if wall { facing(p) } else { rotation() };
        let back = M::turned(1, std::f64::consts::PI);
        let (base, text) = if hanging {
            (M::moved(0.5, 0.9375, 0.5).then(y(angle)).then(M::moved(0.0, -0.3125, 0.0)), M::moved(0.0, -0.32, 0.073).then(M::scaled(0.0140625, -0.0140625, 0.0140625)))
        } else {
            let at = if wall { M::moved(0.0, -0.3125, -0.4375) } else { M::HERE };
            (middle.then(y(angle)).then(at), M::moved(0.0, 1.0 / 3.0, 0.046_666_667).then(M::scaled(0.010_416_667, -0.010_416_667, 0.010_416_667)))
        };
        places = vec![base.then(text), base.then(back).then(text)];
    } else if name.ends_with("shulker_box") {
        kind = SHULKER;
        let color = name.strip_suffix("_shulker_box").map_or("shulker".into(), |c| format!("shulker_{c}"));
        pieces.push(("shulker_box#main", format!("entity/shulker/{color}"), [255; 3]));
        let q = std::f64::consts::FRAC_PI_2;
        let turn = match prop("facing") {
            "down" => M::turned(0, 2.0 * q),
            "north" => M::turned(0, q).then(M::turned(2, 2.0 * q)),
            "south" => M::turned(0, q),
            "west" => M::turned(0, q).then(M::turned(2, q)),
            "east" => M::turned(0, q).then(M::turned(2, -q)),
            _ => M::HERE,
        };
        places[0] = middle.then(M::scaled(0.9995, 0.9995, 0.9995)).then(turn).then(M::scaled(1.0, -1.0, -1.0)).then(M::moved(0.0, -1.0, 0.0)).then(small);
    } else if name.ends_with("copper_golem_statue") {
        let weather = name.strip_prefix("waxed_").unwrap_or(name).strip_suffix("copper_golem_statue").unwrap_or("").trim_end_matches('_');
        let texture = if weather.is_empty() { "entity/copper_golem/copper_golem".to_string() } else { format!("entity/copper_golem/copper_golem_{weather}") };
        pieces.push((statue(prop("copper_golem_pose")), texture, [255; 3]));
        places[0] = half.then(y(facing(p) + 180.0)).then(M::turned(2, std::f64::consts::PI)).then(small);
    } else {
        let book = "entity/enchantment/enchanting_table_book";
        match name {
            "decorated_pot" => {
                pieces = pot();
                places[0] = middle.then(M::turned(1, (180.0 - facing(p)).to_radians())).then(M::moved(-0.5, -0.5, -0.5)).then(small);
            }
            "conduit" => {
                pieces.push(("conduit#shell", "entity/conduit/base".into(), [255; 3]));
                places[0] = middle.then(small);
            }
            "bell" => {
                kind = BELL;
                pieces.push(("bell#main", "entity/bell/bell_body".into(), [255; 3]));
                places[0] = small;
            }
            "enchanting_table" => {
                kind = TABLE;
                models.extend(entities.model(all, assets, "book#main", book));
                places[0] = M::moved(0.5, 0.75, 0.5);
            }
            "lectern" if prop("has_book") == "true" => {
                models.extend(entities.posed(all, assets, "book#main", book, &book_pose(1.5, 0.1, 0.9), "lectern"));
                places[0] = M::moved(0.5, 1.0625, 0.5).then(y(facing(p) + 90.0)).then(M::turned(2, 67.5f64.to_radians())).then(M::moved(0.0, -0.125, 0.0)).then(small);
            }
            "beacon" => kind = BEACON,
            _ => {
                let stuff = match name {
                    "chest" => "normal".to_string(),
                    "trapped_chest" => "trapped".into(),
                    "ender_chest" => "ender".into(),
                    _ => {
                        let weather = name.strip_prefix("waxed_").unwrap_or(name).strip_suffix("copper_chest")?.trim_end_matches('_');
                        if weather.is_empty() { "copper".into() } else { format!("copper_{weather}") }
                    }
                };
                let (layer, side) = match prop("type") {
                    "left" => ("double_chest_left#main", "_left"),
                    "right" => ("double_chest_right#main", "_right"),
                    _ => ("chest#main", ""),
                };
                kind = CHEST;
                pieces.push((layer, format!("entity/chest/{stuff}{side}"), [255; 3]));
                places[0] = middle.then(y(facing(p))).then(M::moved(-0.5, -0.5, -0.5)).then(small);
            }
        }
    }
    for (layer, texture, _) in &pieces {
        models.push(entities.model(all, assets, layer, texture)?);
    }
    let mut out = vec![kind];
    out.extend_from_slice(&tint);
    out.push(models.len() as u8);
    for m in models {
        out.extend_from_slice(&m.to_be_bytes());
    }
    out.push(places.len() as u8);
    places.iter().for_each(|m| m.write(&mut out));
    Some(out)
}

/// BookModel.setupAnim: parts that have another place or turn.
fn book_pose(open: f64, flip1: f64, flip2: f64) -> Vec<(&'static str, usize, f64)> {
    let x = open.sin();
    vec![
        ("left_lid", 4, std::f64::consts::PI + open),
        ("right_lid", 4, -open),
        ("left_pages", 4, open),
        ("left_pages", 0, x),
        ("right_pages", 4, -open),
        ("right_pages", 0, x),
        ("flip_page1", 4, open - open * 2.0 * flip1),
        ("flip_page1", 0, x),
        ("flip_page2", 4, open - open * 2.0 * flip2),
        ("flip_page2", 0, x),
    ]
}
