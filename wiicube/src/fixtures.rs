//! Blocks the game's code draws from entity models (the pack's fixtures), where they are, and what
//! the server says about each: signs' texts, banners' patterns, whose head it is.

use std::collections::HashMap;

use horizon_core::nbt::Tag;

use crate::draw::{Draw, Img, Kept, Mode, Phase, Vertex};
use crate::entities::Scene;
use crate::math::{Frustum, Place};
use crate::mobs::{Paint, bare, sides, skin_at, still};
use crate::pack::{Fixture, What};
use crate::skins::Skin;
use crate::text::{Words, rich};
use crate::things;
use crate::tome::Tome;
use crate::world::Grid;

/// How far they are drawn (BlockEntityRenderer.getViewDistance), and signs' texts.
const REACH: f32 = 64.0;
const BEACON_REACH: f32 = 256.0;

/// DyeColor.getTextureDiffuseColor, in its names' order.
const DYES: [(&str, [u8; 3]); 16] = [
    ("white", [0xF9, 0xFF, 0xFE]), ("orange", [0xF9, 0x80, 0x1D]), ("magenta", [0xC7, 0x4E, 0xBD]), ("light_blue", [0x3A, 0xB3, 0xDA]), ("yellow", [0xFE, 0xD8, 0x3D]), ("lime", [0x80, 0xC7, 0x1F]),
    ("pink", [0xF3, 0x8B, 0xAA]), ("gray", [0x47, 0x4F, 0x52]), ("light_gray", [0x9D, 0x9D, 0x97]), ("cyan", [0x16, 0x9C, 0x9C]), ("purple", [0x89, 0x32, 0xB8]), ("blue", [0x3C, 0x44, 0xAA]),
    ("brown", [0x83, 0x54, 0x32]), ("green", [0x5E, 0x7C, 0x16]), ("red", [0xB0, 0x2E, 0x26]), ("black", [0x1D, 0x1D, 0x21]),
];
/// DyeColor.getTextColor.
const INKS: [u32; 16] = [0xFFFFFF, 0xFF681F, 0xFF00FF, 0x9AC0CD, 0xFFFF00, 0xBFFF00, 0xFF69B4, 0x808080, 0xD3D3D3, 0x00FFFF, 0xA020F0, 0x0000FF, 0x8B4513, 0x00FF00, 0xFF0000, 0x000000];

pub fn dye(n: usize) -> [u8; 3] {
    DYES[n & 15].1
}

pub fn dye_called(name: &str) -> Option<[u8; 3]> {
    DYES.iter().find(|d| d.0 == name).map(|d| d.1)
}

#[derive(Clone, Default)]
struct Text {
    lines: [String; 4],
    color: usize,
    glows: bool,
}

enum Says {
    Sign([Text; 2]),
    Banner(Vec<(String, [u8; 3])>),
    Head(Skin),
}

/// What moves for a while after the server says so (block events).
#[derive(Clone, Copy)]
struct Event {
    kind: u8,
    value: u8,
    at: f32,
}

/// A section's. What stands still is worked out once a second and kept in between.
#[derive(Default)]
struct Found {
    list: Vec<([i32; 3], u16)>,
    still: Vec<Kept>,
    /// When that was worked out.
    at: Option<f32>,
}

#[derive(Default)]
pub struct Fixtures {
    /// By chunk: what the server said of its blocks.
    says: Grid<HashMap<[i32; 3], Says>>,
    /// By chunk and section: the places the mesher found.
    places: Grid<Vec<Found>>,
    events: HashMap<[i32; 3], Event>,
    /// Enchanting tables' books, and up to when they have moved.
    tomes: HashMap<[i32; 3], (Tome, i64)>,
    /// How many were drawn last frame, for the log.
    pub drawn: usize,
}

fn string(t: Option<&Tag>) -> String {
    match t {
        Some(Tag::String(s)) => s.to_string_lossy().trim_start_matches("minecraft:").to_string(),
        _ => String::new(),
    }
}

fn color(t: Option<&Tag>, or: usize) -> usize {
    let name = string(t);
    DYES.iter().position(|d| d.0 == name).unwrap_or(or)
}

/// A profile's UUID and its textures, as components have them.
pub fn profile(t: &Tag) -> (u128, Option<String>) {
    let uuid = match t.get("id") {
        Some(Tag::IntArray(v)) if v.len() == 4 => v.iter().fold(0u128, |a, b| a << 32 | u128::from(*b as u32)),
        _ => 0,
    };
    let textures = match t.get("properties") {
        Some(Tag::List(list)) => list.iter().find(|p| string(p.get("name")) == "textures").map(|p| string(p.get("value"))),
        _ => None,
    };
    (uuid, textures)
}

fn read(tag: &Tag, words: &Words) -> Option<Says> {
    let side = |k: &str| {
        let t = tag.get(k)?;
        let mut lines: [String; 4] = Default::default();
        if let Some(Tag::List(list)) = t.get("messages") {
            for (to, l) in lines.iter_mut().zip(list) {
                *to = rich(l, words);
            }
        }
        Some(Text { lines, color: color(t.get("color"), 15), glows: matches!(t.get("has_glowing_text"), Some(Tag::Byte(1))) })
    };
    if let Some(front) = side("front_text") {
        return Some(Says::Sign([front, side("back_text").unwrap_or_default()]));
    }
    if let Some(Tag::List(list)) = tag.get("patterns") {
        return Some(Says::Banner(list.iter().take(16).map(|p| (string(p.get("pattern")), DYES[color(p.get("color"), 0)].1)).collect()));
    }
    let p = tag.get("profile")?;
    let (uuid, textures) = profile(p);
    Some(Says::Head(Skin::of(uuid, textures.as_deref())))
}

fn fixture_of<'a>(scene: &Scene<'a>, state: u16) -> Option<&'a Fixture> {
    let n = scene.models.looks.get(state as usize)?.fixture;
    scene.models.fixtures.get(usize::from(n).checked_sub(1)?)
}

impl Fixtures {
    pub fn clear(&mut self) {
        *self = Fixtures::default();
    }

    pub fn forget(&mut self, x: i32, z: i32) {
        self.places.remove(x, z);
        self.tomes.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (x, z));
    }

    /// What the server says of one block, or of a whole new chunk's.
    pub fn hear(&mut self, chunk: Option<(i32, i32)>, list: Vec<([i32; 3], Tag)>, words: &Words) {
        if let Some((x, z)) = chunk {
            self.says.remove(x, z);
        }
        for (pos, tag) in list {
            let Some(says) = read(&tag, words) else { continue };
            let (x, z) = (pos[0] >> 4, pos[2] >> 4);
            if !self.says.contains(x, z) {
                self.says.insert(x, z, HashMap::new());
            }
            self.says.get_mut(x, z).unwrap().insert(pos, says);
            // A new text shows at once.
            self.places.get_mut(x, z).into_iter().flatten().for_each(|f| f.at = None);
        }
    }

    /// Lids and bells.
    pub fn event(&mut self, pos: [i32; 3], kind: u8, value: u8, age: f32) {
        self.events.insert(pos, Event { kind, value, at: age });
        self.places.get_mut(pos[0] >> 4, pos[2] >> 4).into_iter().flatten().for_each(|f| f.at = None);
    }

    /// The mesher's list for a section.
    pub fn found(&mut self, [x, y, z]: [i32; 3], list: Vec<([i32; 3], u16)>) {
        if list.is_empty() && !self.places.contains(x, z) {
            return;
        }
        if !self.places.contains(x, z) {
            self.places.insert(x, z, Vec::new());
        }
        let sections = self.places.get_mut(x, z).unwrap();
        if sections.len() <= y as usize {
            sections.resize_with(y as usize + 1, Found::default);
        }
        sections[y as usize] = Found { list, ..Found::default() };
    }

    /// This frame's, into `draw`, for the sections that can be seen.
    pub fn prepare(&mut self, seen: &[[i32; 3]], scene: &Scene, draw: &mut Draw) {
        let frustum = Frustum::new(scene.view_proj);
        let eye = scene.air.eye;
        let mut beacons = Vec::new();
        let Fixtures { says, places, events, tomes, drawn } = self;
        *drawn = 0;
        // A few sections a frame, so they don't all come up at once.
        let mut turns = 3;
        for &[x, y, z] in seen {
            let Some(found) = places.get_mut(x, z).and_then(|s| s.get_mut(y as usize)).filter(|f| !f.list.is_empty()) else { continue };
            let low = [x * 16, found.list[0].0[1] & !15, z * 16].map(|v| v as f32);
            let near = (0..3).map(|i| (eye[i] - eye[i].clamp(low[i], low[i] + 16.0)).powi(2)).sum::<f32>();
            let beacon = |state: u16| fixture_of(scene, state).is_some_and(|f| f.what == What::Beacon);
            if near > REACH * REACH {
                beacons.extend(found.list.iter().filter(|f| near < BEACON_REACH * BEACON_REACH && beacon(f.1)).map(|f| f.0));
                continue;
            }
            let shown = frustum.contains_box([low[0] - 1.0, low[1] - 1.0, low[2] - 1.0], [low[0] + 17.0, low[1] + 18.0, low[2] + 17.0]);
            let old = found.at.is_none_or(|at| scene.age - at > 20.0 && turns > 0);
            draw.phase(Phase::World);
            let mark = draw.mark();
            if !shown {
                beacons.extend(found.list.iter().filter(|f| beacon(f.1)).map(|f| f.0));
                continue;
            }
            *drawn += found.list.len();
            if !old {
                draw.again(&found.still);
            } else {
                turns -= 1;
            }
            // What stands still first, then what moves.
            for moves in [false, true] {
                if !moves && !old {
                    continue;
                }
                if moves && old {
                    found.still = draw.since(mark);
                    found.at = Some(scene.age);
                }
                for (pos, state) in &found.list {
                let Some(f) = fixture_of(scene, *state) else { continue };
                let event = events.get(pos).filter(|e| e.kind == 1);
                let moving = match f.what {
                    What::Banner | What::WallBanner | What::Table | What::Beacon => true,
                    What::Bell => event.is_some_and(|e| scene.age - e.at < 50.0),
                    What::Shulker | What::Chest => event.is_some_and(|e| e.value > 0 || scene.age - e.at < 11.0),
                    _ => false,
                };
                if moving != moves {
                    continue;
                }
                let at = pos.map(|v| v as f32);
                let far = (0..3).map(|i| (at[i] + 0.5 - eye[i]).powi(2)).sum::<f32>();
                if f.what == What::Beacon {
                    beacons.push(*pos);
                    continue;
                }
                // Kept things are seen from anywhere later, so all their sides are there.
                let eye = moves.then_some(eye);
                // In the light of the block itself, or the one above a full one.
                let (sky, block) = scene.world.light_at(pos[0], pos[1], pos[2]).unwrap_or((15, 0));
                let light = scene.air.light(f32::from(sky), f32::from(block));
                let says = says.get(x, z).and_then(|s| s.get(pos));
                let here = Place::moved(at[0], at[1], at[2]);
                let put = |m: usize| here.mul(&f.places[m]);
                match f.what {
                    What::Plain => f.models.iter().for_each(|m| bare(scene.models, *m, &put(0), light, eye, draw)),
                    What::Sign | What::HangingSign => {
                        let Some(Says::Sign(texts)) = says else { continue };
                        // Too far away to be read.
                        if far < 36.0 * 36.0 {
                            for (i, t) in texts.iter().enumerate().filter(|(_, t)| t.lines.iter().any(|l| !l.is_empty())) {
                                sign(t, &put(i), f.what == What::HangingSign, light, scene, draw);
                            }
                        }
                    }
                    What::Banner | What::WallBanner => {
                        let place = put(0);
                        bare(scene.models, f.models[0], &place, light, eye, draw);
                        // It waves.
                        let beat = ((pos[0] * 7 + pos[1] * 9 + pos[2] * 13) as f32 + scene.age).rem_euclid(100.0) / 100.0;
                        let turn = (-0.0125 + 0.01 * (beat * core::f32::consts::TAU).cos()) * 180.0;
                        let pivot = if f.what == What::Banner { [0.0, -44.0, 0.0] } else { [0.0, -20.5, 10.5] };
                        let place = Place::all(&[place, Place::moved(0.0, pivot[1], pivot[2]), Place::turned(0, turn), Place::moved(0.0, -pivot[1], -pivot[2])]);
                        let dyed = |c: [u8; 3]| std::array::from_fn(|i| light[i] * f32::from(c[i]) / 255.0);
                        bare(scene.models, f.models[1], &place, light, eye, draw);
                        bare(scene.models, f.models[2], &place, dyed(f.tint), eye, draw);
                        if let Some(Says::Banner(list)) = says {
                            for (name, c) in list {
                                if let Some(m) = scene.models.patterns.get(name) {
                                    bare(scene.models, m[usize::from(f.what == What::WallBanner)], &place, dyed(*c), eye, draw);
                                }
                            }
                        }
                    }
                    What::Head => {
                        // Steve's, slim, when it is nobody's.
                        let skin = if let Some(Says::Head(s)) = says { s.number() } else { 6 };
                        if let Some(body) = scene.models.bodies.get(scene.models.head as usize) {
                            let w = &scene.models.wardrobe;
                            still(body, &put(0), &Paint::lit(light).moved(skin_at(w, 0), skin_at(w, skin)), eye, draw);
                        }
                    }
                    What::Bell => {
                        let place = match event {
                            // BellModel.setupAnim: towards the side it was struck on.
                            Some(e) if scene.age - e.at < 50.0 => {
                                let t = scene.age - e.at;
                                let by = ((t / core::f32::consts::PI).sin() / (4.0 + t / 3.0)).to_degrees();
                                let (axis, by) = match e.value {
                                    2 => (0, -by),
                                    3 => (0, by),
                                    5 => (2, -by),
                                    _ => (2, by),
                                };
                                Place::all(&[here, Place::moved(0.5, 0.75, 0.5), Place::turned(axis, by), Place::moved(-0.5, -0.75, -0.5)]).mul(&f.places[0])
                            }
                            _ => put(0),
                        };
                        bare(scene.models, f.models[0], &place, light, eye, draw);
                    }
                    What::Table => {
                        let (dx, dz) = (scene.air.eye[0] - at[0] - 0.5, scene.air.eye[2] - at[2] - 0.5);
                        let up = scene.air.eye[1] - 2.12 - at[1];
                        let near = (dx * dx + dz * dz + up * up < 9.0).then_some((dx, dz));
                        let now = scene.age.floor() as i64;
                        let (tome, then) = tomes.entry(*pos).or_insert_with(|| (Tome::new(i64::from(pos[0]) << 32 ^ i64::from(pos[2])), now - 1));
                        for _ in 0..(now - *then).clamp(0, 20) {
                            tome.tick(near);
                        }
                        *then = now;
                        tome.draw(f.models[0], scene.models, &here.mul(&tome.place(scene.age.fract())), false, scene.age.fract(), light, eye, draw);
                    }
                    What::Shulker => {
                        // Its lid rises for half a second once somebody looks in.
                        let open = event.map_or(0.0, |e| lid(e, scene.age));
                        shulker(f.models[0], &put(0), open, light, eye, scene, draw);
                    }
                    What::Chest => {
                        let open = event.map_or(0.0, |e| lid(e, scene.age));
                        chest(f.models[0], &put(0), open, light, eye, scene, draw);
                    }
                    What::Beacon => {}
                }
                }
            }
        }
        for pos in beacons {
            beam(pos, scene, draw);
        }
    }
}

/// How far a lid is open: it takes half a second.
fn lid(e: &Event, age: f32) -> f32 {
    let t = ((age - e.at) / 10.0).clamp(0.0, 1.0);
    if e.value > 0 { t } else { 1.0 - t }
}

/// ChestModel: the lid and the lock turn about the back.
fn chest(model: u16, place: &Place, open: f32, light: [f32; 3], eye: Option<[f32; 3]>, scene: &Scene, draw: &mut Draw) {
    let Some(parts) = scene.models.bodies.get(model as usize).map(|b| &b.parts) else { return };
    let turn = -(1.0 - (1.0 - open).powi(3)) * core::f32::consts::FRAC_PI_2;
    for p in parts {
        // Both hang at the back's top; the bottom doesn't.
        let turn = if p.pose[1] > 0.0 { turn } else { 0.0 };
        let place = place.mul(&Place::pose([p.pose[0], p.pose[1], p.pose[2]], [p.pose[3] + turn, p.pose[4], p.pose[5]], [1.0; 3]));
        sides(p, &place, &Place::HERE, &Paint::lit(light), eye, draw);
    }
}

/// A shulker box: its lid turns as it rises (ShulkerBoxModel).
fn shulker(model: u16, place: &Place, open: f32, light: [f32; 3], eye: Option<[f32; 3]>, scene: &Scene, draw: &mut Draw) {
    let Some(parts) = scene.models.bodies.get(model as usize).map(|b| &b.parts) else { return };
    for (i, p) in parts.iter().enumerate() {
        // The root, the lid, the base.
        let up = if i == 1 { open } else { 0.0 };
        let place = place.mul(&Place::pose([p.pose[0], p.pose[1] - up * 8.0, p.pose[2]], [p.pose[3], p.pose[4] + (270.0 * up).to_radians(), p.pose[5]], [1.0; 3]));
        sides(p, &place, &Place::HERE, &Paint::lit(light), eye, draw);
    }
}

/// AbstractSignRenderer.submitSignText.
fn sign(t: &Text, place: &Place, hanging: bool, light: [f32; 3], scene: &Scene, draw: &mut Draw) {
    let (line, most) = if hanging { (9.0, 60.0) } else { (10.0, 90.0) };
    let ink = INKS[t.color];
    let full = [(ink >> 16) as u8, (ink >> 8) as u8, ink as u8];
    let dark = if t.glows && ink == 0 { [0xF0, 0xEB, 0xCC] } else { full.map(|v| (f32::from(v) * 0.4) as u8) };
    let light = light.map(|l| (l * 255.0).min(255.0) as u32);
    for (i, text) in t.lines.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
        let wide = things::width(scene.atlas, text);
        let y = i as f32 * line - 2.0 * line;
        let x = -(wide.min(most) / 2.0).floor();
        if t.glows {
            for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-1.0, -1.0), (1.0, 1.0), (-1.0, 1.0), (1.0, -1.0)] {
                let back = place.mul(&Place::moved(0.0, 0.0, -0.15));
                things::words(draw, scene.atlas, text, &back, x + dx, y + dy, [dark[0], dark[1], dark[2], 255], [255; 3], false, Mode::Solid, scene.age);
            }
            things::words(draw, scene.atlas, text, place, x, y, [full[0], full[1], full[2], 255], [255; 3], true, Mode::Solid, scene.age);
        } else {
            things::words(draw, scene.atlas, text, place, x, y, [dark[0], dark[1], dark[2], 255], light.map(|l| l as u8), true, Mode::Solid, scene.age);
        }
    }
}

/// BeaconRenderer, for a beacon that stands on enough and sees the sky.
fn beam([x, y, z]: [i32; 3], scene: &Scene, draw: &mut Draw) {
    let based = (-1..=1).all(|dx| (-1..=1).all(|dz| scene.world.state(x + dx, y - 1, z + dz).is_some_and(|s| scene.models.bases.contains(&s))));
    let Some([u, v, w, _]) = scene.models.pictures.get("entity/beacon/beacon_beam").map(|p| p.map(f32::from)).filter(|_| based) else { return };
    if scene.world.light_at(x, y + 1, z).is_some_and(|l| l.0 < 15) {
        return;
    }
    let (mx, mz, low) = (x as f32 + 0.5, z as f32 + 0.5, y as f32);
    let time = scene.age % 40.0;
    let (s, c) = (time * 2.25 - 45.0).to_radians().sin_cos();
    let shift = (-time * 0.2).rem_euclid(1.0);
    let side = |p: [[f32; 2]; 4], mode: Mode, alpha: u8, draw: &mut Draw| {
        for i in 0..4 {
            let (a, b) = (p[i], p[(i + 1) % 4]);
            // The picture is 16 high: a piece a block, up to where it can't be told from the sky.
            for n in 0..64 {
                let (y0, y1) = (low + n as f32 * 4.0 + shift * 4.0 - 4.0, low + n as f32 * 4.0 + shift * 4.0);
                let (y0, y1) = (y0.max(low), y1.max(low));
                let t = |p: [f32; 2], y: f32, du: f32, dv: f32| Vertex::of([mx + p[0], y, mz + p[1]], u + du * w, v + dv * 16.0, [255, 255, 255, alpha]);
                draw.quad(Img::Entities, mode, [t(a, y1, 0.0, 0.02), t(a, y0, 0.0, 0.98), t(b, y0, 0.98, 0.98), t(b, y1, 0.98, 0.02)]);
            }
        }
    };
    let turned = |r: f32| [[-r, -r], [r, -r], [r, r], [-r, r]].map(|[a, b]| [a * c - b * s, a * s + b * c]);
    draw.phase(Phase::World);
    side(turned(0.141), Mode::Solid, 255, draw);
    draw.phase(Phase::Late);
    side([[-0.25, -0.25], [0.25, -0.25], [0.25, 0.25], [-0.25, 0.25]], Mode::Blend, 32, draw);
    draw.phase(Phase::World);
}
