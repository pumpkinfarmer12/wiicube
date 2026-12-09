//! Drawing what lives: a body in its pose, what changes its look, and what it wears, holds and carries.

use std::sync::Arc;

use horizon_mobs::{Mob, Poses, Species, bee, creaking, fox, golem, illager, panda, spear, stance, warden, wither};
use horizon_mobs::{Animations, body_anim};

use crate::draw::{Draw, Img, Mode, Vertex};
use crate::glint;
use crate::look::{self, Look};
use crate::math::{Place, Random};
use crate::pack::{Body, EntityPart, EntityType, Item, Layer, Models, Pick, Shape, Shine, Tint, Wardrobe, When};
use crate::things::{self, GLINT, Moving, Where};

const PIXEL: f32 = 1.0 / 16.0;

/// What drawing items needs, and where they are seen from.
#[derive(Clone, Copy)]
pub struct Things<'a> {
    pub items: &'a [Item],
    pub models: &'a Models,
    pub moving: &'a Moving,
    pub eye: [f32; 3],
}

impl Things<'_> {
    #[allow(clippy::too_many_arguments)]
    fn item(&self, id: i32, at: Where, place: &Place, light: [f32; 3], draw: &mut Draw) {
        things::item(draw, self.items, self.models, self.moving, id, at, place, &Place::HERE, light);
    }

    fn kind(&self, id: i32) -> Option<&Item> {
        self.items.get(look::item(id) as usize)
    }
}

/// How a model's sides are coloured.
#[derive(Clone, Copy)]
pub struct Paint {
    pub light: [f32; 3],
    pub alpha: u8,
    /// How much farther on in the image than where the model was made (texel × 16).
    pub shift: [u16; 2],
    pub mode: Mode,
}

impl Paint {
    pub fn lit(light: [f32; 3]) -> Paint {
        Paint { light, alpha: 255, shift: [0; 2], mode: Mode::Solid }
    }

    pub fn moved(self, from: [u16; 2], to: [u16; 2]) -> Paint {
        Paint { shift: [0, 1].map(|i| to[i].wrapping_sub(from[i]).wrapping_mul(16)), ..self }
    }
}

/// Somebody to draw.
pub struct Subject<'a> {
    pub ty: &'a EntityType,
    pub m: Option<&'a Mob>,
    /// An armour stand's pose, what it has (arms 4, no plate 8), and its way.
    pub stand: Option<(&'a [[f32; 3]; 6], u8, f32)>,
    pub baby: bool,
    /// Held right and left, then worn on the feet, legs, chest, head and body, and a saddle.
    pub worn: &'a [Option<i32>; 8],
    pub look: [i32; 4],
    /// Its skin's number and its cape's.
    pub skin: u16,
    pub cape: Option<u8>,
    pub name: &'a str,
    /// Only what it wears and holds shows.
    pub unseen: bool,
    /// Arrows and stingers in it.
    pub stuck: [i32; 2],
    /// Parrots on its shoulders, from 1.
    pub parrots: [i32; 2],
    /// How far into this tick it is.
    pub partial: f32,
}

/// `Sheep.createSheepColor`: the dyes, three quarters as bright; white wool a little grey.
const WOOL: [[u8; 3]; 16] = [
    [231, 236, 236], [186, 96, 21], [149, 58, 141], [43, 134, 163], [190, 162, 45], [96, 149, 23], [182, 104, 127], [53, 59, 61],
    [117, 117, 113], [16, 117, 117], [102, 37, 138], [45, 51, 127], [98, 63, 37], [70, 93, 16], [132, 34, 28], [21, 21, 24],
];

/// Leather nobody dyed.
const LEATHER: [u8; 3] = [0xA0, 0x65, 0x40];

/// Whether a skin is for slim arms, and where it is among the skins.
pub fn slim(skin: u16) -> bool {
    skin < 9 || skin >= 18 + crate::skins::ROOM as u16
}
pub fn skin_at(w: &Wardrobe, skin: u16) -> [u16; 2] {
    let n = if skin < 18 { skin } else { 18 + (skin - 18) % crate::skins::ROOM as u16 };
    w.skins.get(n as usize).copied().unwrap_or_default()
}

/// Trimmed armour's textures, coloured when somebody wears it: room for so many at a time.
const TRIMS: usize = 32;

#[derive(Default)]
struct Trims {
    /// What is in each room, when it was last worn, and whether the image has it yet.
    rooms: [(u32, u32, bool); TRIMS],
    wanted: Vec<(usize, Vec<u8>)>,
    frame: u32,
}

impl Trims {
    /// The room with a trim's texture, once it is there.
    fn room(&mut self, w: &Wardrobe, stuff: &str, material: &str, pattern: &str, legs: bool) -> Option<usize> {
        let find = |n: &str| w.shades.iter().position(|s| s.0 == n);
        // On armour of its own kind a material is darker, to be seen at all.
        let shades = if stuff.starts_with(material) || stuff == "gold" && material == "gold" { find(&format!("{material}_darker")).or_else(|| find(material)) } else { find(material) }?;
        let pattern = w.patterns.iter().position(|p| p.0 == pattern)?;
        let key = 1 + (pattern * 64 + shades) as u32 * 2 + u32::from(legs);
        if let Some(i) = self.rooms.iter().position(|r| r.0 == key) {
            self.rooms[i].1 = self.frame;
            return self.rooms[i].2.then_some(i);
        }
        let (i, oldest) = self.rooms.iter().enumerate().min_by_key(|(_, r)| r.1)?;
        if oldest.0 != 0 && oldest.1 + 4 > self.frame {
            return None;
        }
        self.rooms[i] = (key, self.frame, false);
        let colors = &w.shades[shades].1;
        let px = w.patterns[pattern].1[usize::from(legs)].iter().flat_map(|s| s.checked_sub(1).map_or([0; 4], |s| { let c = colors[s as usize & 7]; [c[0], c[1], c[2], 255] })).collect();
        self.wanted.push((i, px));
        None
    }
}

pub struct Mobs {
    animations: Animations,
    poses: Poses,
    /// Where each part of the model at hand is, and whether it shows, a bit each.
    places: Vec<Place>,
    shown: u128,
    frame: u32,
    trims: Trims,
    trim_at: [[u16; 2]; TRIMS],
    cape_at: Vec<[u16; 2]>,
    elytra_at: [u16; 2],
    /// The parrots' models, for shoulders.
    parrots: Vec<u16>,
}

impl Mobs {
    pub fn new(animations: Animations, types: &[EntityType], models: &Models) -> Mobs {
        let at = |n: &str| models.pictures.get(n).map_or([0; 2], |p| [p[0], p[1]]);
        Mobs {
            animations,
            poses: Poses::default(),
            places: Vec::new(),
            shown: 0,
            frame: 0,
            trims: Trims::default(),
            trim_at: std::array::from_fn(|i| at(&format!("trim{i}"))),
            cape_at: (0..crate::skins::ROOM).map(|i| at(&format!("cape{i}"))).collect(),
            elytra_at: at("entity/equipment/wings/elytra"),
            parrots: types.iter().find(|t| t.name == "parrot").and_then(|t| t.grown.first()).map(|l| l.models.iter().map(|m| m.0).collect()).unwrap_or_default(),
        }
    }

    /// A frame begins.
    pub fn begin(&mut self) {
        self.trims.frame += 1;
    }

    /// What has to be put in the entities' image: where, and 64 pixels a row.
    pub fn painted(&mut self) -> Vec<([u16; 2], Vec<u8>)> {
        let wanted = std::mem::take(&mut self.trims.wanted);
        wanted
            .into_iter()
            .map(|(i, px)| {
                self.trims.rooms[i].2 = true;
                (self.trim_at[i], px)
            })
            .collect()
    }

    /// A model's parts where they are at rest, for somebody else to pose.
    pub fn rest(&mut self, body: &Body) -> &mut Poses {
        self.frame = 0;
        self.poses.reset(body.parts.iter().map(|p| (p.key, p.pose)));
        &mut self.poses
    }

    /// Works out where the parts are from how they are turned.
    pub fn put(&mut self, body: &Body, root: &Place) {
        self.places.clear();
        self.shown = 0;
        for (i, part) in body.parts.iter().enumerate() {
            let p = self.poses.at(i);
            let (outer, over) = part.parent.map_or((root, true), |q| (&self.places[q as usize], self.shown >> q & 1 != 0));
            let place = outer.mul(&Place::pose([p[0], p[1], p[2]], [p[3], p[4], p[5]], [p[6], p[7], p[8]]));
            self.shown |= u128::from(over && !self.poses.is_hidden(i)) << i.min(127);
            self.places.push(place);
        }
    }

    pub fn paint(&self, body: &Body, paint: &Paint, eye: Option<[f32; 3]>, draw: &mut Draw) {
        self.paint_but(body, None, paint, eye, draw);
    }

    /// Draws the model at hand, without a part (and what hangs on it).
    fn paint_but(&self, body: &Body, but: Option<usize>, paint: &Paint, eye: Option<[f32; 3]>, draw: &mut Draw) {
        let mut shown = self.shown;
        for (i, (part, place)) in body.parts.iter().zip(&self.places).enumerate() {
            if Some(i) == but || but.is_some() && part.parent.is_some_and(|q| shown >> q & 1 == 0) {
                shown &= !(1 << i);
            }
            if shown >> i & 1 != 0 && !self.poses.is_skipped(i) {
                sides(part, place, &Place::HERE, paint, eye, draw);
            }
        }
    }

    /// Poses a model as somebody holds it, unless the last one was the same.
    fn pose(&mut self, body: &Body, s: &Subject, root: &Place) {
        if self.frame == body.frame {
            return;
        }
        self.rest(body);
        self.frame = body.frame;
        if let Some(m) = s.m {
                horizon_mobs::pose(m, s.partial, &self.animations, &mut self.poses);
        } else if let Some((parts, flags, way)) = s.stand {
            // ArmorStandModel.setupAnim
            let p = &mut self.poses;
            for (name, n) in [("head", 0), ("body", 1), ("left_arm", 2), ("right_arm", 3), ("left_leg", 4), ("right_leg", 5), ("right_body_stick", 1), ("left_body_stick", 1), ("shoulder_stick", 1)] {
                let to = p.get(name);
                for i in 0..3 {
                    to[3 + i] = parts[n][i].to_radians();
                }
            }
            p.visible("left_arm", flags & 4 != 0 || body.find("base_plate").is_none());
            p.visible("right_arm", flags & 4 != 0 || body.find("base_plate").is_none());
            p.visible("base_plate", flags & 8 == 0);
            p.yrot("base_plate", -way.to_radians());
        }
        self.put(body, root);
    }

    /// Where a part is.
    fn at(&self, body: &Body, name: &str) -> Option<Place> {
        body.find(name).map(|i| self.places[i])
    }

    /// Somebody's whole look. `base` is where the model is, in blocks; `red` whether it was just hurt.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, s: &Subject, base: Place, light: [f32; 3], red: bool, t: &Things, draw: &mut Draw) {
        self.frame = 0;
        let root = base.mul(&Place::scaled(PIXEL, PIXEL, PIXEL));
        let bodies = &t.models.bodies;
        let w = &t.models.wardrobe;
        let layers = if s.baby && !s.ty.baby.is_empty() { &s.ty.baby } else { &s.ty.grown };
        // A creeper about to burst flickers white.
        let white = s.m.filter(|m| m.species() == Species::Creeper).map_or(0.0, |m| {
            let g = stance::creeper_swelling(m, s.partial);
            // CreeperRenderer.getWhiteOverlayProgress; OverlayTexture.u: fifteen steps, up to three quarters white.
            let progress = if (g * 10.0) as i32 % 2 == 0 { 0.0 } else { g.clamp(0.5, 1.0) };
            (progress * 15.0) as i32 as f32 / 15.0 * 0.75
        });
        // OverlayTexture, as the entity shader mixes it in before the light: (0.7 × texture + 0.3 × red) × light
        // when hurt (which wins), else the texture toward white. Drawn as the texture dimmed, then the
        // overlay's colour added in its shape.
        let (keep, overlay) = if red {
            (0.7, [light[0] * 0.3, 0.0, 0.0])
        } else {
            (1.0 - white, light.map(|l| l * white))
        };
        let skin_light = light.map(|l| l * keep);
        for layer in layers.iter().filter(|_| !s.unseen) {
            let Some((body, n)) = which(s, layer).and_then(|n| Some((bodies.get(layer.models[n].0 as usize)?, n))) else { continue };
            let Some((tint, alpha)) = tint(s, layer) else { continue };
            let mut paint = Paint::lit(match layer.shine {
                Shine::Glows | Shine::Faint => [1.0; 3],
                Shine::Swirl | Shine::WitherSwirl => [0.5; 3],
                _ => skin_light,
            });
            paint.light = [0, 1, 2].map(|i| paint.light[i] * tint[i]);
            paint.alpha = alpha;
            paint.mode = match layer.shine {
                Shine::Lit | Shine::Glows => Mode::Solid,
                Shine::SeeThrough => Mode::BlendSolid,
                Shine::Swirl | Shine::WitherSwirl => Mode::Glow,
                Shine::Wind | Shine::Faint => Mode::Blend,
            };
            let on = s.m.map_or(0.0, |m| m.age as f32) + s.partial;
            let (u, v) = match layer.shine {
                Shine::Swirl => (on * 0.01, on * 0.01),
                Shine::WitherSwirl => ((on * 0.02).cos() * 3.0, on * 0.01),
                Shine::Wind => (on * 0.02, 0.0),
                _ => (0.0, 0.0),
            };
            if u != 0.0 || v != 0.0 {
                // The texture is there twice each way.
                let (wide, tall) = match s.ty.name.as_str() {
                    "breeze" => (128.0, 128.0),
                    "wither" => (64.0, 64.0),
                    _ => (64.0, 32.0),
                };
                paint.shift = [(u.rem_euclid(1.0) * wide * 16.0) as u16, (v.rem_euclid(1.0) * tall * 16.0) as u16];
            }
            if layer.pick == Pick::Skin {
                paint = paint.moved(w.skins[if n == 0 { 0 } else { 9 }], skin_at(w, s.skin));
            }
            self.pose(body, s, &root);
            let hat = (layer.when == When::Hatted && !hatted(s, layers, n)).then(|| body.find("head")).flatten();
            self.paint_but(body, hat, &paint, Some(t.eye), draw);
            if keep < 1.0 && matches!(layer.shine, Shine::Lit | Shine::SeeThrough) {
                self.paint_but(body, hat, &Paint { light: overlay, alpha: 255, mode: Mode::Overlay, ..paint }, Some(t.eye), draw);
            }
        }
        // What hangs on the body hangs on its first model.
        let Some(body) = layers.first().and_then(|l| Some((l, which(s, l)?))).and_then(|(l, n)| bodies.get(l.models[n].0 as usize)) else { return };
        self.pose(body, s, &root);
        self.on_head(s, body, light, t, draw);
        self.held(s, body, &base, &root, light, t, draw);
        if let Some(m) = s.m {
            self.carried(s, m, body, &base, light, t, draw);
            if m.avatar() {
                self.person(s, m, body, &base, &root, light, t, draw);
            }
        }
        self.elytra(s, &base, light, t, draw);
        // Last: it poses its own models, and the body would have to be posed again after it.
        self.armour(s, &root, light, t, draw);
    }

    /// HumanoidArmorLayer.
    fn armour(&mut self, s: &Subject, root: &Place, light: [f32; 3], t: &Things, draw: &mut Draw) {
        let (w, bodies) = (&t.models.wardrobe, &t.models.bodies);
        let who = s.ty.wears[usize::from(if s.ty.category == 3 || s.ty.name == "mannequin" { slim(s.skin) } else { s.baby })];
        let Some((models, folder)) = w.wearers.get(who as usize) else { return };
        for (slot, part) in [(4, 1), (3, 2), (2, 3), (5, 0)] {
            let Some(id) = s.worn[slot] else { continue };
            let Some((_, stuff)) = t.kind(id).and_then(|i| i.worn).filter(|w| w.0 as usize == part && w.1 < 8) else { continue };
            let Some(body) = bodies.get(models[part] as usize) else { continue };
            let folder = if *folder == 2 { 2 } else { usize::from(part == 2) };
            let from = w.stuffs[folder][0];
            let to = w.stuffs[folder][stuff as usize];
            if to[0] == 0xFFFF || from[0] == 0xFFFF {
                continue;
            }
            self.pose(body, s, root);
            let look = look::get(id);
            let mark = draw.mark();
            let mut paint = Paint::lit(light).moved(from, to);
            if stuff == 0 {
                paint.light = dyed(light, look.as_ref().and_then(|l| l.dye).unwrap_or(LEATHER));
            }
            self.paint(body, &paint, Some(t.eye), draw);
            if stuff == 0 && w.stuffs[folder][8][0] != 0xFFFF {
                self.paint(body, &Paint::lit(light).moved(from, w.stuffs[folder][8]), Some(t.eye), draw);
            }
            if let Some((material, pattern)) = look.as_ref().and_then(|l| l.trim.as_ref()).filter(|_| folder < 2)
                && let Some(room) = self.trims.room(w, STUFFS[stuff as usize], material, pattern, folder == 1)
            {
                self.paint(body, &Paint::lit(light).moved(from, self.trim_at[room]), Some(t.eye), draw);
            }
            if id & GLINT != 0 {
                draw.sheen(mark, glint::ARMOUR);
            }
        }
    }

    /// CustomHeadLayer: a head, a block or a banner on the head.
    fn on_head(&mut self, s: &Subject, body: &Body, light: [f32; 3], t: &Things, draw: &mut Draw) {
        let villager = matches!(s.ty.name.as_str(), "villager" | "wandering_trader" | "zombie_villager");
        let illager = matches!(s.ty.name.as_str(), "pillager" | "vindicator" | "evoker" | "illusioner" | "witch" | "copper_golem");
        if s.ty.wears == [255; 2] && !villager && !illager {
            return;
        }
        let Some(id) = s.worn[5] else { return };
        let Some(item) = t.kind(id).filter(|i| i.worn.is_none_or(|w| w.1 >= 8)) else { return };
        let Some(head) = self.at(body, "head").map(|h| h.mul(&Place::scaled(16.0, 16.0, 16.0))) else { return };
        let skull = matches!(item.shape, Shape::Body(..)) && (item.key.ends_with("_head") || item.key.ends_with("_skull"));
        if skull {
            let drop = if villager { -0.074_218_75 } else { 0.0 };
            let at = Place::all(&[head, Place::moved(0.0, drop, 0.0), Place::scaled(1.1875, -1.1875, -1.1875), Place::moved(0.0, 0.5, 0.0)]);
            t.item(id, Where::Plain, &at, light, draw);
            return;
        }
        let drop = if villager { -0.117_187_5 } else { 0.0 };
        let at = Place::all(&[head, Place::moved(0.0, -0.25 + drop, 0.0), Place::turned(1, 180.0), Place::scaled(0.625, -0.625, -0.625)]);
        let at = if item.key.ends_with("_banner") { Place::all(&[at, Place::moved(0.0, 1.0, 0.4375), Place::turned(1, 180.0), Place::scaled(1.5, 1.5, 1.5)]) } else { at };
        t.item(id, Where::Plain, &at, light, draw);
    }

    /// Where an arm is, moved sideways by as much as some hands are beside their arms' middles.
    fn arm(&self, body: &Body, root: &Place, left: bool, aside: f32) -> Option<Place> {
        let i = body.find(if left { "left_arm" } else { "right_arm" })?;
        if aside == 0.0 {
            return Some(self.places[i]);
        }
        let p = self.poses.at(i);
        let outer = body.parts[i].parent.map_or(root, |q| &self.places[q as usize]);
        Some(outer.mul(&Place::pose([p[0] + if left { -aside } else { aside }, p[1], p[2]], [p[3], p[4], p[5]], [p[6], p[7], p[8]])))
    }

    /// ItemInHandLayer and its relatives.
    #[allow(clippy::too_many_arguments)]
    fn held(&mut self, s: &Subject, body: &Body, base: &Place, root: &Place, light: [f32; 3], t: &Things, draw: &mut Draw) {
        let left_handed = s.m.is_some_and(Mob::main_arm_left);
        for hand in 0..2 {
            let Some(id) = s.worn[hand] else { continue };
            let left = (hand == 1) != left_handed;
            let Some((place, at)) = self.hand(s, body, base, root, hand, left, t) else { continue };
            let id = match s.m {
                Some(m) if m.extra.using_item > 0 && usize::from(m.extra.using_off_hand) == hand => in_use(t.items, id, m.extra.using_item as f32),
                _ => in_use(t.items, id, 0.0),
            };
            t.item(id, at, &place, light, draw);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hand(&mut self, s: &Subject, body: &Body, base: &Place, root: &Place, hand: usize, left: bool, t: &Things) -> Option<(Place, Where)> {
        let sides = if left { Where::HandLeft } else { Where::Hand };
        let big = Place::scaled(16.0, 16.0, 16.0);
        let Some(m) = s.m else {
            let arm = self.arm(body, root, left, 0.0)?;
            return Some((in_hand(arm.mul(&big), left, s.baby), sides));
        };
        let look = horizon_mobs::anim::state(m, s.partial);
        // In its mouth, or over folded arms: only the main hand's.
        let first = hand == 0;
        match m.species() {
            Species::Panda => return panda::item_offset(m, s.partial).filter(|_| first).map(|o| (base.mul(&o.into()), Where::Ground)),
            Species::Dolphin => {
                let part = look.x_rot.abs() / 60.0;
                let (y, z) = if look.x_rot < 0.0 { (1.0 - part * 0.5, -1.0 + part * 0.5) } else { (1.0 + part * 0.8, -1.0 + part * 0.2) };
                return first.then(|| (base.mul(&Place::moved(0.0, y, z)), Where::Ground));
            }
            Species::Fox => {
                let h = *self.poses.get("head");
                let sleeps = fox::flag(m, fox::SLEEPING);
                let out = match (sleeps, s.baby) {
                    (true, false) => [0.46, 0.26, 0.22],
                    (true, true) => [0.4, 0.26, 0.15],
                    (false, false) => [0.06, 0.27, -0.5],
                    (false, true) => [0.06, 0.26, -0.5],
                };
                let k = if s.baby { 0.75 } else { 1.0 };
                return first.then(|| {
                    let place = Place::all(&[
                        *base,
                        Place::moved(h[0] * PIXEL, h[1] * PIXEL, h[2] * PIXEL),
                        Place::scaled(k, k, k),
                        Place::turned(2, fox::pose(m, s.partial).head_roll_angle.to_degrees()),
                        Place::turned(1, look.y_rot),
                        Place::turned(0, look.x_rot),
                        Place::moved(out[0], out[1], out[2]),
                        Place::turned(0, 90.0),
                        Place::turned(2, if sleeps { 90.0 } else { 0.0 }),
                    ]);
                    (place, Where::Ground)
                });
            }
            Species::Witch | Species::Villager | Species::WanderingTrader => {
                if !first {
                    return None;
                }
                if m.species() == Species::Witch && t.kind(s.worn[0]?).is_some_and(|i| i.key.ends_with("potion")) {
                    let nose = self.at(body, "nose")?;
                    let place = Place::all(&[nose, big, Place::moved(0.0625, 0.25, 0.0), Place::turned(2, 180.0), Place::turned(0, 140.0), Place::turned(2, 10.0), Place::turned(0, 180.0)]);
                    return Some((place, Where::Ground));
                }
                let arms = self.at(body, "arms")?;
                let place = Place::all(&[arms, big, Place::turned(0, 0.75f32.to_degrees()), Place::scaled(1.07, 1.07, 1.07), Place::moved(0.0, 0.13, -0.34), Place::turned(0, 180.0)]);
                return Some((place, Where::Ground));
            }
            _ => {}
        }
        if !illager::shows_item(m) {
            return None;
        }
        // PlayerItemInHandLayer.renderItemHeldToEye
        if m.avatar() && m.extra.using_item > 0 && usize::from(m.extra.using_off_hand) == hand && t.kind(s.worn[hand]?).is_some_and(|i| i.key == "spyglass") {
            let i = body.find("head")?;
            let p = *self.poses.at(i);
            let outer = body.parts[i].parent.map_or(*root, |q| self.places[q as usize]);
            let head = outer.mul(&Place::pose([p[0], p[1], p[2]], [p[3].clamp(-core::f32::consts::FRAC_PI_6, core::f32::consts::FRAC_PI_2), p[4], p[5]], [1.0; 3]));
            let place = Place::all(&[head, big, Place::moved(0.0, -0.25, 0.0), Place::turned(1, 180.0), Place::scaled(0.625, -0.625, -0.625), Place::moved(if left { -0.156_25 } else { 0.156_25 }, -0.0625, 0.0)]);
            return Some((place, Where::Head));
        }
        let aside = match m.species() {
            Species::Skeleton | Species::Stray | Species::Bogged | Species::Parched | Species::WitherSkeleton => 1.0,
            _ if m.avatar() && slim(s.skin) => 0.5,
            _ => 0.0,
        };
        let mut place = if m.species() == Species::Allay {
            let turn = self.poses.get("right_arm")[3];
            Place::all(&[self.at(body, "body")?, big, Place::moved(0.0, 0.0625, 0.1875), Place::turned(0, turn.to_degrees()), Place::scaled(0.7, 0.7, 0.7), Place::moved(0.0625, 0.0, 0.0)])
        } else {
            self.arm(body, root, left, aside)?.mul(&big)
        };
        let side = if left { -1.0 } else { 1.0 };
        match m.species() {
            Species::Vex => place = Place::all(&[place, Place::scaled(0.55, 0.55, 0.55), Place::moved(side * 0.046_875, -0.156_25, 0.078_125)]),
            // CopperGolemModel.translateToHand
            Species::CopperGolem if m.extra.variant3 == 0 => place = Place::all(&[place, Place::turned(1, side * -90.0), Place::moved(0.0, 0.0, 0.125)]),
            Species::CopperGolem => place = Place::all(&[place, Place::scaled(0.55, 0.55, 0.55), Place::moved(-0.125, 0.3125, -0.1875)]),
            _ => {}
        }
        let mut place = in_hand(place, left, s.baby);
        // SpearAnimations
        let swings_left = m.extra.swing_right_arm.map_or(m.main_arm_left(), |r| !r);
        if m.extra.swing_stab && swings_left == left {
            let forward = m.extra.hands[0].and_then(spear::Kinetic::of).map_or(0.0, |k| k.forward_movement);
            place = place.mul(&spear::third_person_attack_item(look.swing, forward).into());
        }
        if m.extra.using_item > 0
            && usize::from(m.extra.using_off_hand) == hand
            && let Some(k) = m.extra.hands[hand].and_then(spear::Kinetic::of)
        {
            place = place.mul(&spear::third_person_use_item(&k, m.extra.using_item as f32 + s.partial, look.swing, m.extra.met as f32 + s.partial, !left).into());
        }
        Some((place, sides))
    }

    /// Blocks on mobs.
    #[allow(clippy::too_many_arguments)]
    fn carried(&mut self, s: &Subject, m: &Mob, body: &Body, base: &Place, light: [f32; 3], t: &Things, draw: &mut Draw) {
        let by_key = |key: &str| t.items.iter().position(|i| i.key == key).map(|i| i as i32);
        let half = Place::moved(0.5, 0.5, 0.5);
        let back = Place::moved(-0.5, -0.5, -0.5);
        let big = Place::scaled(16.0, 16.0, 16.0);
        let flipped = Place::scaled(-1.0, -1.0, 1.0);
        match m.species() {
            Species::Enderman => {
                let Some(state) = m.extra.carried else { return };
                let at = Place::all(&[*base, Place::moved(0.0, 0.6875, -0.75), Place::turned(0, 20.0), Place::turned(1, 45.0), Place::moved(0.25, 0.1875, 0.25), Place::scaled(-0.5, -0.5, 0.5), Place::turned(1, 90.0)]);
                block(state, &at, light, t, draw);
            }
            Species::SnowGolem if !m.extra.sheared => {
                let (Some(head), Some(id)) = (self.at(body, "head"), by_key("carved_pumpkin")) else { return };
                let at = Place::all(&[head, big, Place::moved(0.0, -0.343_75, 0.0), Place::turned(1, 180.0), Place::scaled(0.625, -0.625, -0.625)]);
                t.item(id, Where::Plain, &at, light, draw);
            }
            Species::Mooshroom if !s.baby => {
                let (Some(head), Some(id)) = (self.at(body, "head"), by_key(if s.look[0] == 1 { "brown_mushroom" } else { "red_mushroom" })) else { return };
                let Some(state) = t.kind(id).map(|i| i32::from(i.state)) else { return };
                let on = |list: &[Place], draw: &mut Draw| block(state, &Place::all(list).mul(&back), light, t, draw);
                on(&[*base, Place::moved(0.2, -0.35, 0.5), Place::turned(1, -48.0), flipped], draw);
                on(&[*base, Place::moved(0.2, -0.35, 0.5), Place::turned(1, 42.0), Place::moved(0.1, 0.0, -0.6), Place::turned(1, -48.0), flipped], draw);
                on(&[head, big, Place::moved(0.0, -0.7, -0.2), Place::turned(1, -78.0), flipped], draw);
            }
            Species::IronGolem if m.extra.counter > 0 => {
                let (Some(arm), Some(id)) = (self.at(body, "right_arm"), by_key("poppy")) else { return };
                let Some(state) = t.kind(id).map(|i| i32::from(i.state)) else { return };
                let at = Place::all(&[arm, big, Place::moved(-1.1875, 1.0625, -0.9375), half, Place::scaled(0.5, 0.5, 0.5), Place::turned(0, -90.0), back]);
                block(state, &at, light, t, draw);
            }
            Species::CopperGolem => {
                let (Some(head), Some(id)) = (self.at(body, "head"), s.worn[7]) else { return };
                let Some(i) = t.kind(id).filter(|i| i.state != 0) else { return };
                let aside = if matches!(i.key.as_str(), "wildflowers" | "pink_petals") { 0.25 } else { 0.0 };
                let at = Place::all(&[head, big, Place::moved(0.0, -1.75, 0.0), Place::turned(2, 180.0), back, Place::moved(aside, -0.5, aside)]);
                block(i32::from(i.state), &at, light, t, draw);
            }
            Species::SulfurCube => {
                let Some(id) = s.worn[6].filter(|id| t.kind(*id).is_some_and(|i| i.state != 0 || matches!(i.shape, crate::pack::Shape::Block(_)))) else { return };
                let k = if s.baby { 0.5 } else { 1.0 };
                let at = Place::all(&[*base, Place::scaled(k, -k, -k), Place::moved(0.0, -0.018, 0.0)]);
                t.item(id, Where::Plain, &at, light, draw);
            }
            _ => {}
        }
    }

    /// What only people have: capes, what sticks in them, parrots.
    #[allow(clippy::too_many_arguments)]
    fn person(&mut self, s: &Subject, m: &Mob, body: &Body, base: &Place, root: &Place, light: [f32; 3], t: &Things, draw: &mut Draw) {
        let (w, bodies) = (&t.models.wardrobe, &t.models.bodies);
        let named = |n: &str| w.named.get(n).and_then(|m| bodies.get(*m as usize));
        // StuckInBodyLayer
        for (n, (count, name)) in s.stuck.into_iter().zip(["arrow", "stinger"]).enumerate() {
            let Some(model) = named(name).filter(|_| count > 0) else { continue };
            let mut random = Random::new(i64::from(m.id));
            for _ in 0..count.min(40) {
                let part = ["head", "body", "left_arm", "right_arm", "left_leg", "right_leg"][random.below(6) as usize];
                let Some(i) = body.find(part) else { break };
                let cubes = body.parts[i].quads.len().div_ceil(6);
                if cubes == 0 {
                    break;
                }
                let cube = random.below(cubes as i32) as usize;
                let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                for (p, _) in body.parts[i].quads[cube * 6..].iter().take(6).flat_map(|q| &q.corners) {
                    for k in 0..3 {
                        (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]));
                    }
                }
                let mut mid = [random.float(), random.float(), random.float()];
                if n == 1 {
                    let k = random.below(3) as usize;
                    mid[k] = if mid[k] > 0.5 { 1.0 } else { 0.5 };
                }
                let d = mid.map(|v| -(v * 2.0 - 1.0));
                let flat = (d[0] * d[0] + d[2] * d[2]).sqrt();
                let p: [f32; 3] = std::array::from_fn(|k| lo[k] + mid[k] * (hi[k] - lo[k]));
                let at = Place::all(&[self.places[i], Place::moved(p[0], p[1], p[2]), Place::turned(1, d[0].atan2(d[2]).to_degrees() - 90.0), Place::turned(2, d[1].atan2(flat).to_degrees())]);
                still(model, &at, &Paint::lit(light), Some(t.eye), draw);
            }
        }
        // ParrotOnShoulderLayer
        for (side, n) in s.parrots.into_iter().enumerate().filter(|p| p.1 > 0) {
            let Some(model) = self.parrots.get(n as usize - 1).and_then(|m| bodies.get(*m as usize)) else { continue };
            let state = horizon_mobs::anim::State { baby: false, ..horizon_mobs::anim::state(m, s.partial) };
            body_anim::parrot(self.rest(model), &state, body_anim::ParrotPose::OnShoulder, 0.0);
            let at = Place::all(&[*base, Place::moved(if side == 0 { 0.4 } else { -0.4 }, if m.extra.crouching { -1.3 } else { -1.5 }, 0.0), Place::scaled(PIXEL, PIXEL, PIXEL)]);
            self.put(model, &at);
            self.paint(model, &Paint::lit(light), Some(t.eye), draw);
        }
        // SpinAttackEffectLayer
        if m.extra.auto_spin_attack
            && let Some(model) = named("spin_attack")
        {
            let poses = self.rest(model);
            for i in 0..2 {
                let turn = (m.age as f32 + s.partial) * -(45.0 + (i as f32 + 1.0) * 5.0);
                poses.yrot(if i == 0 { "box0" } else { "box1" }, horizon_mobs::wrap(turn).to_radians());
            }
            self.put(model, root);
            self.paint(model, &Paint::lit(light), None, draw);
        }
        // Deadmau5EarsLayer
        if s.name == "deadmau5"
            && let Some(model) = named("ears")
        {
            self.pose(model, s, root);
            self.paint(model, &Paint::lit(light).moved(w.skins[9], skin_at(w, s.skin)), Some(t.eye), draw);
        }
        // CapeLayer
        let wings = s.worn[4].is_some_and(|i| t.kind(i).is_some_and(|i| i.key == "elytra"));
        if let Some(slot) = s.cape.filter(|_| !wings && !s.unseen && m.extra.hidden_model_parts & 1 == 0)
            && let Some(model) = named("cape")
            && let Some(i) = model.find("cape")
        {
            let armoured = s.worn[4].is_some_and(|i| t.kind(i).is_some_and(|i| i.worn.is_some()));
            let root = if armoured { root.mul(&Place::moved(0.0, -0.053_125 * 16.0, 0.068_75 * 16.0)) } else { *root };
            self.frame = 0;
            self.pose(model, s, &root);
            let (c, t2) = (&m.extra.cloak, f64::from(s.partial));
            let before = m.position - m.velocity;
            let d: [f32; 3] = std::array::from_fn(|i| ((c.old[i] + (c.at[i] - c.old[i]) * t2) - (before[i] + m.velocity[i] * t2)) as f32);
            let way = horizon_mobs::anim::body_rot(m, s.partial).to_radians();
            let (sx, cz) = (way.sin(), -way.cos());
            let glide = if m.extra.fall_flying { ((m.extra.fall_fly_ticks as f32 + s.partial).powi(2) / 100.0).min(1.0) } else { 0.0 };
            let between = |a: f32, b: f32| a + (b - a) * s.partial;
            let flap = (d[1] * 10.0).clamp(-6.0, 32.0) + (between(c.old_walk, c.walk) * 6.0).sin() * 32.0 * between(c.old_bob, c.bob);
            let lean = ((d[0] * sx + d[2] * cz) * 100.0 * (1.0 - glide)).clamp(0.0, 150.0);
            let lean2 = ((d[0] * cz - d[2] * sx) * 100.0).clamp(-20.0, 20.0);
            let place = Place::all(&[self.places[i], Place::turned(1, -180.0), Place::turned(0, 6.0 + lean / 2.0 + flap), Place::turned(2, lean2 / 2.0), Place::turned(1, 180.0 - lean2 / 2.0)]);
            let paint = Paint::lit(light).moved(self.cape_at[0], self.cape_at[slot as usize]);
            sides(&model.parts[i], &place, &Place::HERE, &paint, Some(t.eye), draw);
        }
    }

    /// WingsLayer.
    fn elytra(&mut self, s: &Subject, base: &Place, light: [f32; 3], t: &Things, draw: &mut Draw) {
        let Some(id) = s.worn[4].filter(|i| t.kind(*i).is_some_and(|i| i.key == "elytra")) else { return };
        let w = &t.models.wardrobe;
        let Some(model) = w.named.get(if s.baby { "elytra_baby" } else { "elytra" }).and_then(|m| t.models.bodies.get(*m as usize)) else { return };
        let turn = s.m.filter(|m| m.avatar()).map_or([0.261_799_4, 0.0, -0.261_799_4], |m| {
            let e = &m.extra.elytra;
            std::array::from_fn(|i| e.old[i] + (e.angles[i] - e.old[i]) * s.partial)
        });
        let down = if s.m.is_some_and(|m| m.extra.crouching) { 3.0 } else { 0.0 };
        let poses = self.rest(model);
        for (name, side) in [("left_wing", 1.0), ("right_wing", -1.0)] {
            let p = poses.get(name);
            p[1] = down;
            (p[3], p[4], p[5]) = (turn[0], turn[1] * side, turn[2] * side);
        }
        self.put(model, &Place::all(&[*base, Place::moved(0.0, 0.0, 0.125), Place::scaled(PIXEL, PIXEL, PIXEL)]));
        let mut paint = Paint::lit(light);
        if let Some(slot) = s.cape {
            paint = paint.moved(self.elytra_at, self.cape_at[slot as usize]);
        }
        let mark = draw.mark();
        self.paint(model, &paint, Some(t.eye), draw);
        if id & GLINT != 0 {
            draw.sheen(mark, glint::ARMOUR);
        }
    }
}

/// What armour is made of, as the pack numbers it.
const STUFFS: [&str; 8] = ["leather", "copper", "chainmail", "iron", "gold", "diamond", "netherite", "turtle_scute"];

fn dyed(light: [f32; 3], c: [u8; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| light[i] * f32::from(c[i]) / 255.0)
}

/// ItemInHandLayer.submitArmWithItem, from where the arm is.
fn in_hand(arm: Place, left: bool, baby: bool) -> Place {
    let [x, y, z] = if baby { [0.0, 1.0, -4.5] } else { [1.0, 2.0, -10.0] };
    Place::all(&[arm, Place::turned(0, -90.0), Place::turned(1, 180.0), Place::moved(if left { -x } else { x } * PIXEL, y * PIXEL, z * PIXEL)])
}

/// How an item looks while it is used, or loaded: another picture of the pack's.
pub fn in_use(items: &[Item], id: i32, ticks: f32) -> i32 {
    let Some(item) = items.get(look::item(id) as usize) else { return id };
    let name = match item.key.as_str() {
        "bow" if ticks > 0.0 => ["bow_pulling_0", "bow_pulling_1", "bow_pulling_2"][usize::from(ticks >= 13.0) + usize::from(ticks >= 18.0)],
        "crossbow" if ticks > 0.0 => ["crossbow_pulling_0", "crossbow_pulling_1", "crossbow_pulling_2"][usize::from(ticks > 14.5) + usize::from(ticks >= 25.0)],
        "crossbow" => match look::get(id).map_or(0, |l| l.charged) {
            0 => return id,
            1 => "crossbow_arrow",
            _ => "crossbow_firework",
        },
        "shield" if ticks > 0.0 => "shield_blocking",
        "trident" if ticks > 0.0 => "trident_throwing",
        "goat_horn" if ticks > 0.0 => "tooting_goat_horn",
        // UseCycle: a tenth of what is left of a brush's 200, round and round.
        "brush" if ticks > 0.0 => match (200.0 - ticks).rem_euclid(10.0) * 0.1 {
            r if r < 0.25 => return id,
            r if r < 0.5 => "brush_brushing_0",
            r if r < 0.75 => "brush_brushing_1",
            _ => "brush_brushing_2",
        },
        k if k.ends_with("_spear") => {
            let k = k.trim_end_matches("_spear");
            return items.iter().rposition(|i| i.key.strip_suffix("_spear_in_hand") == Some(k)).map_or(id, |i| i as i32 | id & GLINT);
        }
        _ => return id,
    };
    items.iter().rposition(|i| i.key == name).map_or(id, |i| i as i32 | id & !(GLINT - 1))
}

/// A block's tint where no biome gives it one.
pub fn untold(tint: u8) -> [u8; 3] {
    match tint {
        crate::pack::TINT_GRASS => [124, 189, 107],
        crate::pack::TINT_FOLIAGE => [72, 181, 24],
        n => crate::pack::TINTS[n as usize % 10].map(|v| (v * 255.0) as u8),
    }
}

/// A block by itself.
pub fn block(state: i32, place: &Place, light: [f32; 3], t: &Things, draw: &mut Draw) {
    let look = t.models.look(state as u16);
    let tint = untold(look.tint);
    things::block_sides(draw, t.models.quads(&look, |_| 0).map(|q| (q, if q.tinted { tint } else { [255; 3] })), t.models, t.moving, place, &Place::HERE, light);
    if let Some(f) = usize::from(look.fixture).checked_sub(1).and_then(|i| t.models.fixtures.get(i)).filter(|f| !matches!(f.what, crate::pack::What::Table)) {
        for m in &f.models {
            bare(t.models, *m, &place.mul(&f.places[0]), light, Some(t.eye), draw);
        }
    }
}

/// What a mob is up to, where its texture says so.
fn state(m: &Mob, s: &Subject) -> i32 {
    let e = &m.extra;
    match m.species() {
        Species::Wolf => s.look[0] * 3 + if e.tame { 1 } else { i32::from(e.anger > 0) * 2 },
        // Panda.getVariant: two of the genes show only when there are two of them.
        Species::Panda => if matches!(e.variant, 4 | 5) && e.variant != e.variant2 { 0 } else { i32::from(e.variant) },
        Species::Bee => i32::from(bee::angry(m)) + 2 * i32::from(bee::has_nectar(m)),
        Species::Strider | Species::Ghast | Species::Vex => i32::from(e.flag),
        Species::Wither => i32::from(e.counter > 0 && (e.counter > 80 || e.counter / 5 % 2 != 1)),
        Species::Fox => s.look[0] + 2 * i32::from(fox::flag(m, fox::SLEEPING)),
        Species::Rabbit => if s.name == "Toast" { 7 } else if s.look[0] == 99 { 6 } else { s.look[0].clamp(0, 5) },
        _ => 0,
    }
}

/// Which of a layer's models shows, if it does.
fn which(s: &Subject, l: &Layer) -> Option<usize> {
    let shown = match l.when {
        When::Always | When::Hatted => true,
        When::Tame => s.m.is_some_and(|m| m.extra.tame),
        When::Unsheared => s.m.is_none_or(|m| !m.extra.sheared),
        When::Saddled => s.worn[7].is_some(),
        // Nitwits have no level.
        When::HasJob => !matches!(s.look[1], 0 | 11),
        When::Dyed => s.look[3] != 0 || s.name == "jeb_",
        When::Powered => s.m.is_some_and(|m| if m.species() == Species::Wither { wither::powered(m) } else { m.extra.flag }),
        When::Ropes => s.m.is_some_and(|m| m.extra.scratch[1] != 0),
        When::Eyes => s.m.is_some_and(creaking::eyes_glowing),
        When::Empty | When::Bare => s.worn[6].is_none(),
    };
    if !shown {
        return None;
    }
    let n = match l.pick {
        Pick::First => 0,
        Pick::Variant => s.look[0],
        Pick::Second => s.look[1],
        Pick::Third => s.look[2],
        Pick::Skin => i32::from(!slim(s.skin)),
        Pick::BodyItem => {
            let item = look::item(s.worn[6]?);
            l.models.iter().position(|m| i32::from(m.1) == item)? as i32
        }
        Pick::State => s.m.map_or(0, |m| state(m, s)),
        Pick::Cracks => match s.m {
            Some(m) if m.species() == Species::IronGolem => golem::crackiness(m).map_or(0, |n| if n.ends_with("low") { 1 } else if n.ends_with("medium") { 2 } else { 3 }),
            _ => i32::from(look::get(s.worn[6]?)?.cracks),
        },
    };
    // A number from a newer game: the first will do.
    let n = if (n as usize) < l.models.len() { n as usize } else { 0 };
    (l.models.get(n)?.0 != 0xFFFF).then_some(n)
}

/// What a layer is coloured with, and how much of it there is.
fn tint(s: &Subject, l: &Layer) -> Option<([f32; 3], u8)> {
    let of = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.0);
    let age = s.m.map_or(0.0, |m| m.age as f32) + s.partial;
    let faint = |a: f32| (a > 0.01).then(|| ([1.0; 3], (a.min(1.0) * 255.0) as u8));
    let plain = match l.tint {
        // Wolf.getWetShade
        Tint::None => match s.m.filter(|m| m.species() == Species::Wolf) {
            Some(m) => [horizon_mobs::tame::wet_shade(m, s.partial); 3],
            None => [1.0; 3],
        },
        Tint::Color => of(crate::fixtures::dye(s.look[3] as usize)),
        Tint::Wool if s.name == "jeb_" => {
            // A colour after the other, 25 ticks each.
            let (n, part) = (age as i32 / 25 + s.m.map_or(0, |m| m.id), (age % 25.0) / 25.0);
            let (a, b) = (of(WOOL[n.rem_euclid(16) as usize]), of(WOOL[(n + 1).rem_euclid(16) as usize]));
            [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * part)
        }
        Tint::Wool => of(WOOL[(s.look[3] & 15) as usize]),
        Tint::SecondDye => of(crate::fixtures::dye(s.look[1] as usize)),
        Tint::ThirdDye => of(crate::fixtures::dye(s.look[2] as usize)),
        Tint::Leather => {
            let dye = s.worn[6].and_then(look::get).and_then(|l: Arc<Look>| l.dye);
            // A wolf's armour has a dyed layer only if it is dyed.
            if dye.is_none() && s.ty.name == "wolf" {
                return None;
            }
            of(dye.unwrap_or(LEATHER))
        }
        Tint::Spots => return faint((age * 0.045).cos() * 0.25),
        Tint::OtherSpots => return faint((age * 0.045 + core::f32::consts::PI).cos() * 0.25),
        Tint::Tendrils => return faint(s.m.map_or(0.0, |m| warden::tendril_animation(m, s.partial))),
        Tint::Heart => return faint(s.m.map_or(0.0, |m| warden::heart_animation(m, s.partial))),
    };
    Some((plain, 255))
}

/// VillagerProfessionLayer: whether the clothes' own hat shows with that of the job.
fn hatted(s: &Subject, layers: &[Layer], n: usize) -> bool {
    let kind = |pick: Pick, n: usize| layers.iter().filter(|l| l.pick == pick && l.models.len() > 1).find_map(|l| l.models.get(n)).map_or(0, |m| m.1);
    let (mine, job) = (kind(Pick::Variant, n), kind(Pick::Second, s.look[1].max(0) as usize));
    job == 0 || job == 1 && mine != 2
}

/// A model just as it is made, at `place`.
pub fn bare(models: &Models, model: u16, place: &Place, light: [f32; 3], eye: Option<[f32; 3]>, draw: &mut Draw) {
    if let Some(body) = models.bodies.get(model as usize) {
        still(body, place, &Paint::lit(light), eye, draw);
    }
}

pub fn still(body: &Body, place: &Place, paint: &Paint, eye: Option<[f32; 3]>, draw: &mut Draw) {
    still_turned(body, place, &Place::HERE, paint, eye, draw);
}

/// As [`still`], in the hand's space: `turn` takes its directions to the lamps.
pub fn still_turned(body: &Body, place: &Place, turn: &Place, paint: &Paint, eye: Option<[f32; 3]>, draw: &mut Draw) {
    let mut places: [Place; 32] = [*place; 32];
    for (i, part) in body.parts.iter().enumerate().take(32) {
        let p = &part.pose;
        let outer = part.parent.map_or(*place, |q| places[q as usize & 31]);
        places[i] = outer.mul(&Place::pose([p[0], p[1], p[2]], [p[3], p[4], p[5]], [p[6], p[7], p[8]]));
        sides(part, &places[i], turn, paint, eye, draw);
    }
}

/// One of the player's own arms, with nothing in the hand (AvatarRenderer.renderHand).
#[allow(clippy::too_many_arguments)]
pub fn arm(models: &Models, player: &EntityType, skin: u16, left: bool, place: &Place, turn: &Place, light: [f32; 3], draw: &mut Draw) {
    let wide = usize::from(!slim(skin));
    let Some(body) = player.grown.first().and_then(|l| l.models.get(wide)).and_then(|m| models.bodies.get(m.0 as usize)) else { return };
    let Some(arm) = body.find(if left { "left_arm" } else { "right_arm" }) else { return };
    let w = &models.wardrobe;
    let paint = Paint::lit(light).moved(w.skins[wide * 9], skin_at(w, skin));
    let mut places = [None; 64];
    for (i, part) in body.parts.iter().enumerate().take(64) {
        let p = &part.pose;
        let outer = if i == arm { *place } else if let Some(p) = part.parent.and_then(|q| places[q as usize & 63]) { p } else { continue };
        let own = [p[3], p[4], p[5] + if i != arm { 0.0 } else if left { -0.1 } else { 0.1 }];
        let here = outer.mul(&Place::pose([p[0] / 16.0, p[1] / 16.0, p[2] / 16.0], own, [p[6], p[7], p[8]]));
        places[i] = Some(here);
        sides(part, &here.mul(&Place::scaled(PIXEL, PIXEL, PIXEL)), turn, &paint, Some([0.0; 3]), draw);
    }
}

/// A part's sides. What can be is worked out in the part's own space: which sides face the eye, and
/// how the lamps fall on them. (No roots: this processor has none.)
pub fn sides(part: &EntityPart, place: &Place, turn: &Place, paint: &Paint, eye: Option<[f32; 3]>, draw: &mut Draw) {
    if part.quads.is_empty() || place.0.iter().all(|r| r[..3] == [0.0; 3]) {
        return;
    }
    let m = &place.0;
    // Columns: what the part's own directions become. Their length is the model's scale, squared here.
    let dot = |i: usize, v: [f32; 3]| m[0][i] * v[0] + m[1][i] * v[1] + m[2][i] * v[2];
    let size = dot(0, [m[0][0], m[1][0], m[2][0]]).max(1.0e-12);
    // What is seen through shows its far side too.
    let all = eye.is_none() || part.open || paint.mode == Mode::Glow || paint.mode == Mode::Blend;
    let eye = eye.unwrap_or_default();
    let away = [eye[0] - m[0][3], eye[1] - m[1][3], eye[2] - m[2][3]];
    let eye: [f32; 3] = std::array::from_fn(|i| dot(i, away) / size);
    // The lamps, brought into the part's space: turned back, and evened out for its scale.
    let even = 0.6 * fast_inverse_root(size);
    let lamp = |l: [f32; 3]| -> [f32; 3] {
        let t = &turn.0;
        let l = std::array::from_fn(|i| t[0][i] * l[0] + t[1][i] * l[1] + t[2][i] * l[2]);
        std::array::from_fn(|i| dot(i, l) * even)
    };
    let (a, b) = (lamp([0.1617, 0.8085, -0.5659]), lamp([-0.1617, 0.8085, 0.5659]));
    let light = paint.light.map(|l| l.min(1.0) * 255.0);
    let [du, dv] = paint.shift;
    let Some(room) = draw.room(part.quads.len()) else { return };
    let mut n = 0;
    for q in &part.quads {
        let (w, c) = (q.normal, q.corners[0].0);
        if !all && w[0] * (eye[0] - c[0]) + w[1] * (eye[1] - c[1]) + w[2] * (eye[2] - c[2]) <= 0.0 {
            continue;
        }
        let on = |l: &[f32; 3]| (w[0] * l[0] + w[1] * l[1] + w[2] * l[2]).max(0.0);
        let shade = (0.4 + on(&a) + on(&b)).min(1.0);
        let color = [(light[0] * shade) as u8, (light[1] * shade) as u8, (light[2] * shade) as u8, paint.alpha];
        let to: &mut [Vertex; 4] = &mut room[n];
        for (v, (p, uv)) in to.iter_mut().zip(&q.corners) {
            v.pos = place.point(*p);
            v.uv = [uv[0].wrapping_add(du), uv[1].wrapping_add(dv)];
            v.layer = 0;
            v.color = color;
        }
        n += 1;
    }
    draw.took(Img::Entities, paint.mode, n);
}

/// One over the root of `x`, near enough for light.
fn fast_inverse_root(x: f32) -> f32 {
    let y = f32::from_bits(0x5F37_59DF - (x.to_bits() >> 1));
    let y = y * (1.5 - 0.5 * x * y * y);
    y * (1.5 - 0.5 * x * y * y)
}
