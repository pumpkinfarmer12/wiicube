//! What moves but isn't drawn as mobs are: the ender dragon, its crystals, boats and minecarts, what is shot,
//! evokers' fangs, cushions; and what runs from one thing to another: beams and leads.

use core::f32::consts::{FRAC_PI_2, PI, TAU};

use horizon_mobs::{Mob, MobEvent, Species, guardian, leash, wrap};

use crate::draw::{Draw, Img, Mode, Phase, Vertex};
use crate::entities::{Entity, Scene, towards_eye};
use crate::math::{Place, Random};
use crate::mobs::{self, Mobs, Paint, Things};
use crate::pack::{Body, EntityType, Odd, Stands};
use crate::things;
use crate::world::World;

const PIXEL: f32 = 1.0 / 16.0;

/// EnderDragon, as a client has it.
#[derive(Clone, Debug)]
pub struct Dragon {
    /// Its height and way these ticks, the last at `head`.
    history: Box<[(f64, f32); 64]>,
    head: usize,
    flap: [f32; 2],
    pub phase: i32,
    pub health: f32,
    /// Ticks since it died.
    pub dead: i32,
    growls: i32,
    phase_ticks: i32,
}

impl Dragon {
    pub fn new(y: f64, yaw: f32) -> Dragon {
        Dragon { history: Box::new([(y, yaw); 64]), head: 0, flap: [0.0; 2], phase: 10, health: 200.0, dead: 0, growls: 100, phase_ticks: 0 }
    }

    pub fn say(&mut self, phase: i32) {
        (self.phase, self.phase_ticks) = (phase, 0);
    }

    fn sitting(&self) -> bool {
        matches!(self.phase, 5..=7 | 10)
    }

    /// DragonFlightHistory.get
    fn at(&self, delay: usize, partial: f32) -> (f64, f32) {
        let sample = |n: usize| self.history[(self.head + 64 - n) & 63];
        let partial = if self.dead > 0 { 0.0 } else { partial };
        let (a, b) = (sample(delay + 1), sample(delay));
        (a.0 + (b.0 - a.0) * f64::from(partial), a.1 + wrap(b.1 - a.1) * partial)
    }

    /// EnderDragon.aiStep, the client's part, and tickDeath.
    pub fn tick(&mut self, at: [f64; 3], moved: [f64; 3], yaw: f32, random: &mut horizon_mobs::mob::Random, did: &mut Vec<MobEvent>) {
        self.head = (self.head + 1) & 63;
        self.history[self.head] = (at[1], yaw);
        self.phase_ticks += 1;
        self.flap[0] = self.flap[1];
        if self.health <= 0.0 {
            self.dead += 1;
            if (180..=200).contains(&self.dead) {
                let mut off = |wide: f64, up: f64| f64::from(random.next_float() - 0.5) * wide + up;
                did.push(MobEvent::Particle("explosion_emitter", [at[0] + off(8.0, 0.0), at[1] + off(4.0, 2.0), at[2] + off(8.0, 0.0)], [0.0; 3]));
            }
            let mut off = |wide: f64, up: f64| f64::from(random.next_float() - 0.5) * wide + up;
            did.push(MobEvent::Particle("explosion", [at[0] + off(8.0, 0.0), at[1] + off(4.0, 2.0), at[2] + off(8.0, 0.0)], [0.0; 3]));
            return;
        }
        let flat = (moved[0] * moved[0] + moved[2] * moved[2]).sqrt();
        self.flap[1] += if self.sitting() { 0.1 } else { (0.2 / (flat * 10.0 + 1.0) * 2.0f64.powf(moved[1])) as f32 };
        let [old, new] = self.flap.map(|f| (f * TAU).cos());
        if old <= -0.3 && new >= -0.3 {
            did.push(MobEvent::Sound("entity.ender_dragon.flap", 5.0, 0.8 + random.next_float() * 0.3));
        }
        self.growls -= 1;
        if !self.sitting() && self.growls < 0 {
            did.push(MobEvent::Sound("entity.ender_dragon.growl", 2.5, 0.8 + random.next_float() * 0.3));
            self.growls = 200 + random.below(200);
        }
        // DragonLandingPhase and DragonSittingFlamingPhase.doClientTick: its breath.
        let flames = self.phase == 5 && self.phase_ticks % 2 == 0 && self.phase_ticks < 10;
        if self.phase == 3 || flames {
            let way = f64::from(yaw).to_radians();
            let tip = (self.at(5, 1.0).0 - self.at(10, 1.0).0) * 10.0f64.to_radians();
            let up = if self.sitting() { -1.0 } else { self.at(5, 1.0).0 - self.at(0, 1.0).0 };
            let head = [at[0] + way.sin() * 6.5 * tip.cos(), at[1] + up + tip.sin() * 6.5 + 0.5, at[2] - way.cos() * 6.5 * tip.cos()];
            let look = [-way.sin(), -0.2, way.cos()].map(|v| v * if flames { 1.0 } else { -1.0 });
            for _ in 0..8 {
                let from = head.map(|v| v + f64::from(random.next_float() + random.next_float() - 1.0));
                for j in 0..if flames { 6 } else { 1 } {
                    let k = if flames { 0.08 * f64::from(j) } else { 0.08 };
                    let v = [-look[0] * k, -look[1] * if flames { 0.6 } else { 0.3 }, -look[2] * k];
                    did.push(MobEvent::Particle("dragon_breath", from, v));
                }
            }
        }
    }
}

/// A boat or a minecart.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ride {
    /// VehicleEntity: ticks it still shakes, which way, how hard.
    pub hurt: i32,
    pub way: i32,
    pub damage: f32,
    /// A boat's oars: whether they row and how far they are.
    pub rows: [bool; 2],
    row: [f32; 2],
    /// Over a bubble column: for how long, how much it rocks, and how far over it is.
    pub bubbles: i32,
    rocks: f32,
    tips: [f32; 2],
    /// A minecart's own block, if it isn't its kind's, and how high it is in it.
    pub block: i32,
    pub lift: Option<i32>,
    /// A TNT minecart's.
    pub fuse: Option<i32>,
}

impl Ride {
    pub fn tick(&mut self, time: i64) {
        self.hurt = (self.hurt - 1).max(0);
        self.damage = (self.damage - 1.0).max(0.0);
        for i in 0..2 {
            self.row[i] = if self.rows[i] { self.row[i] + PI / 8.0 } else { 0.0 };
        }
        self.rocks = (self.rocks + if self.bubbles > 0 { 0.05 } else { -0.1 }).clamp(0.0, 1.0);
        self.bubbles -= i32::from(self.bubbles > 0);
        self.tips = [self.tips[1], 10.0 * (0.5 * (time % 100_000) as f32).sin() * self.rocks];
        self.fuse = self.fuse.map(|f| f - 1).filter(|f| *f >= 0);
    }

    fn shake(&self, partial: f32) -> f32 {
        let h = self.hurt as f32 - partial;
        if h > 0.0 { h.sin() * h * (self.damage - partial).max(0.0) / 10.0 * self.way as f32 } else { 0.0 }
    }
}

/// The first model of an entity's, as its variant says.
fn body<'a>(ty: &EntityType, e: &Entity, t: &Things<'a>, layer: usize) -> Option<&'a Body> {
    let l = ty.grown.get(layer)?;
    let m = l.models.get(e.look[0].max(0) as usize).or(l.models.first())?;
    t.models.bodies.get(m.0 as usize)
}

/// Anything here that isn't a mob. `p` is where it is drawn, `light` the light there.
#[allow(clippy::too_many_arguments)]
pub fn draw(mobs: &mut Mobs, id: i32, e: &Entity, ty: &EntityType, p: [f32; 3], light: [f32; 3], t: &Things, scene: &Scene, draw: &mut Draw) {
    let [yaw, pitch] = e.way(scene.partial);
    let age = e.ticks as f32 + scene.partial;
    let here = Place::moved(p[0], p[1], p[2]);
    let flipped = Place::scaled(-1.0, -1.0, 1.0);
    let pixels = Place::scaled(PIXEL, PIXEL, PIXEL);
    let lit = Paint::lit(light);
    let eye = Some(t.eye);
    match ty.stands {
        Stands::Boat | Stands::Minecart => ride(mobs, id, e, ty, p, yaw, light, t, scene, draw),
        Stands::Dragon => dragon(mobs, e, ty, p, light, t, scene, draw),
        Stands::Arrow => {
            let Some(body) = body(ty, e, t, 0) else { return };
            // It shivers where it stuck.
            let shakes = e.shakes as f32 - scene.partial;
            let shiver = if shakes > 0.0 { -(shakes * 3.0).sin() * shakes } else { 0.0 };
            let tip = pitch + if ty.name == "trident" { 90.0 } else { shiver };
            let mark = draw.mark();
            mobs::still(body, &Place::all(&[here, Place::turned(1, yaw - 90.0), Place::turned(2, tip), pixels]), &lit, eye, draw);
            if ty.name == "trident" && e.glints {
                draw.sheen(mark, crate::glint::ENTITY);
            }
        }
        Stands::Still => {
            let Some(body) = body(ty, e, t, 0) else { return };
            mobs::still(body, &Place::all(&[here, flipped, pixels]), &lit, eye, draw);
        }
        Stands::WindCharge => {
            let Some(body) = body(ty, e, t, 0) else { return };
            let poses = mobs.rest(body);
            poses.yrot("wind_charge", -age * 16.0f32.to_radians());
            poses.yrot("wind", age * 16.0f32.to_radians());
            mobs.put(body, &Place::all(&[here, flipped, pixels]));
            // The texture, 64 wide, is there twice.
            let shift = [((age * 0.03).rem_euclid(1.0) * 1024.0) as u16, 0];
            mobs.paint(body, &Paint { shift, mode: Mode::Blend, ..lit }, eye, draw);
        }
        Stands::Bullet => {
            let Some(body) = body(ty, e, t, 0) else { return };
            let poses = mobs.rest(body);
            poses.yrot("main", yaw.to_radians());
            poses.xrot("main", pitch.to_radians());
            let place = Place::all(&[here, Place::moved(0.0, 0.15, 0.0), Place::turned(1, (age * 0.1).sin() * 180.0), Place::turned(0, (age * 0.1).cos() * 180.0), Place::turned(2, (age * 0.15).sin() * 360.0), Place::scaled(-0.5, -0.5, 0.5)]);
            let lit = Paint::lit(light.map(|l| l.max(0.9)));
            mobs.put(body, &place.mul(&pixels));
            mobs.paint(body, &lit, eye, draw);
            mobs.put(body, &Place::all(&[place, Place::scaled(1.5, 1.5, 1.5), pixels]));
            mobs.paint(body, &Paint { alpha: 0x26, mode: Mode::Blend, ..lit }, eye, draw);
        }
        Stands::Skull => {
            let Some(body) = body(ty, e, t, 0) else { return };
            let poses = mobs.rest(body);
            poses.yrot("head", yaw.to_radians());
            poses.xrot("head", pitch.to_radians());
            mobs.put(body, &Place::all(&[here, flipped, pixels]));
            mobs.paint(body, &Paint::lit(light.map(|l| l.max(0.9))), eye, draw);
        }
        Stands::Crystal => crystal(mobs, e, ty, p, age, light, t, scene, draw),
        Stands::Fangs => {
            let (Some(body), Some(left)) = (body(ty, e, t, 0), e.fangs) else { return };
            let i = left - 2;
            let bite = if i <= 0 { 1.0 } else { 1.0 - (i as f32 - scene.partial) / 20.0 };
            if bite == 0.0 || left > 22 {
                return;
            }
            let a = 1.0 - (bite * 2.0).min(1.0).powi(3);
            let poses = mobs.rest(body);
            poses.zrot("upper_jaw", PI - a * 0.35 * PI);
            poses.zrot("lower_jaw", PI + a * 0.35 * PI);
            let base = poses.get("base");
            base[1] -= (bite + (bite * 2.7).sin()) * 7.2;
            // It is pulled down again at the end.
            let size = if bite > 0.9 { (1.0 - bite) / 0.1 } else { 1.0 };
            let root = [Place::moved(0.0, 24.0 - 20.0 * size, 0.0), Place::scaled(size, size, size)];
            mobs.put(body, &Place::all(&[here, Place::turned(1, 90.0 - yaw), flipped, Place::moved(0.0, -1.501, 0.0), pixels, root[0], root[1]]));
            mobs.paint(body, &lit, eye, draw);
        }
        Stands::Cushion => {
            let Some(body) = body(ty, e, t, 0) else { return };
            let way = (yaw / 90.0).round() * 90.0;
            mobs::still(body, &Place::all(&[here, Place::turned(1, 180.0 - way), Place::turned(0, 180.0), Place::moved(0.0, -0.25, 0.0), pixels]), &lit, eye, draw);
        }
        Stands::Spit => {
            let Some(body) = body(ty, e, t, 0) else { return };
            mobs::still(body, &Place::all(&[here, Place::moved(0.0, 0.15, 0.0), Place::turned(1, yaw - 90.0), Place::turned(2, pitch), pixels]), &lit, eye, draw);
        }
        Stands::Living | Stands::Thrown => {}
    }
}

/// DragonFireballRenderer: a picture that always faces the eye.
pub fn fireball(p: [f32; 3], scene: &Scene, draw: &mut Draw) {
    let Some([u, v, w, h]) = scene.models.pictures.get("entity/enderdragon/dragon_fireball").map(|p| p.map(f32::from)) else { return };
    let (yaw, pitch) = towards_eye(p, scene.air.eye);
    let place = Place::all(&[Place::moved(p[0], p[1], p[2]), Place::turned(1, yaw), Place::turned(0, pitch), Place::scaled(2.0, 2.0, 2.0)]);
    let at = |x: f32, y: f32, s: f32, t: f32| Vertex::of(place.point([x, y, 0.0]), u + s * w, v + t * h, [255; 4]);
    draw.quad(Img::Entities, Mode::Solid, [at(-0.5, -0.25, 0.0, 1.0), at(0.5, -0.25, 1.0, 1.0), at(0.5, 0.75, 1.0, 0.0), at(-0.5, 0.75, 0.0, 0.0)]);
}

/// What a minecart has in it: the item it looks like, and how high it is.
fn cargo(name: &str) -> Option<(&'static str, i32)> {
    Some(match name {
        "chest_minecart" => ("chest", 8),
        "tnt_minecart" => ("tnt", 6),
        "furnace_minecart" => ("furnace", 6),
        "hopper_minecart" => ("hopper", 1),
        "spawner_minecart" => ("spawner", 6),
        "command_block_minecart" => ("command_block", 6),
        _ => return None,
    })
}

/// AbstractBoatRenderer and AbstractMinecartRenderer.
#[allow(clippy::too_many_arguments)]
fn ride(mobs: &mut Mobs, id: i32, e: &Entity, ty: &EntityType, p: [f32; 3], yaw: f32, light: [f32; 3], t: &Things, scene: &Scene, draw: &mut Draw) {
    let (Some(body), Some(r)) = (body(ty, e, t, 0), &e.ride) else { return };
    let part = scene.partial;
    let shake = r.shake(part);
    let pixels = Place::scaled(PIXEL, PIXEL, PIXEL);
    if ty.stands == Stands::Boat {
        let tip = r.tips[0] + (r.tips[1] - r.tips[0]) * part;
        let (s, c) = (tip.to_radians() * 0.5).sin_cos();
        let k = s * core::f32::consts::FRAC_1_SQRT_2;
        let root = Place::all(&[Place::moved(p[0], p[1] + 0.375, p[2]), Place::turned(1, 180.0 - yaw), Place::turned(0, shake), Place::quat([k, 0.0, k, c]), Place::scaled(-1.0, -1.0, 1.0), Place::turned(1, 90.0), pixels]);
        let poses = mobs.rest(body);
        for (i, name) in ["left_paddle", "right_paddle"].into_iter().enumerate() {
            let t = if r.rows[i] { r.row[i] - PI / 8.0 * (1.0 - part) } else { 0.0 };
            let between = |k: f32, a: f32, b: f32| a + (b - a) * k.clamp(0.0, 1.0);
            let paddle = poses.get(name);
            paddle[3] = between(((-t).sin() + 1.0) / 2.0, -PI / 3.0, -PI / 12.0);
            let out = between(((1.0 - t).sin() + 1.0) / 2.0, -PI / 4.0, PI / 4.0);
            paddle[4] = if i == 0 { out } else { PI - out };
        }
        mobs.put(body, &root);
        mobs.paint(body, &Paint::lit(light), Some(t.eye), draw);
        if !ty.name.contains("raft") {
            // No water shows inside.
            let w = scene.atlas.sprites.get("white").map_or([0; 4], |s| s.at);
            let at = |x: f32, z: f32| Vertex::of(root.point([x, -3.0, z]), f32::from(w[0]) + 2.0, f32::from(w[1]) + 2.0, [255; 4]);
            draw.quad(Img::Atlas, Mode::Mask, [at(-14.0, -8.0), at(14.0, -8.0), at(14.0, 8.0), at(-14.0, 8.0)]);
        }
        return;
    }
    // Each stands a hair off the others, so none flicker.
    let seed = i64::from(id).wrapping_mul(493_286_711);
    let seed = seed.wrapping_mul(seed).wrapping_mul(4_392_167_121).wrapping_add(seed.wrapping_mul(98_761));
    let off = |n: u32| (((seed >> n & 7) as f32 + 0.5) / 8.0 - 0.5) * 0.004;
    let mut at = [p[0] + off(16), p[1] + off(20), p[2] + off(24)];
    let (mut way, mut tip) = (yaw, 0.0);
    if let Some((to, ahead)) = on_rail(scene.world, scene.blocks, p) {
        (at[0], at[1], at[2]) = (at[0] + to[0] - p[0], at[1] + to[1] - p[1], at[2] + to[2] - p[2]);
        let long = (ahead[0] * ahead[0] + ahead[1] * ahead[1] + ahead[2] * ahead[2]).sqrt().max(1.0e-6);
        way = ahead[2].atan2(ahead[0]).to_degrees();
        tip = (ahead[1] / long).atan() * 73.0;
    }
    let base = Place::all(&[Place::moved(at[0], at[1] + 0.375, at[2]), Place::turned(1, 180.0 - way), Place::turned(2, -tip), Place::turned(0, shake)]);
    let own = cargo(&ty.name);
    let lift = r.lift.unwrap_or(own.map_or(6, |o| o.1));
    let in_it = Place::all(&[base, Place::scaled(0.75, 0.75, 0.75), Place::moved(-0.5, (lift as f32 - 8.0) / 16.0, 0.5), Place::turned(1, 90.0)]);
    if r.block > 0 {
        mobs::block(r.block, &in_it, light, t, draw);
    } else if let Some(item) = own.and_then(|o| t.items.iter().position(|i| i.key == o.0)) {
        let mut place = in_it.mul(&Place::moved(0.5, 0.5, 0.5));
        let mut flashes = false;
        if let Some(f) = r.fuse {
            // TntMinecartRenderer: it swells, and flashes.
            let left = f as f32 - part + 1.0;
            if left < 10.0 {
                let s = 1.0 + (1.0 - left / 10.0).clamp(0.0, 1.0).powi(4) * 0.3;
                place = place.mul(&Place::scaled(s, s, s));
            }
            flashes = f / 5 % 2 == 0;
        }
        things::item(draw, t.items, t.models, t.moving, item as i32, things::Where::Plain, &place, &Place::HERE, light);
        if flashes {
            crate::entities::whitened(&place.mul(&Place::moved(-0.5, -0.5, -0.5)), scene, draw);
        }
    }
    mobs::still(body, &Place::all(&[base, Place::scaled(-1.0, -1.0, 1.0), pixels]), &Paint::lit(light), Some(t.eye), draw);
}

/// OldMinecartBehavior.getPos and getPosOffs: where a cart is on its rail, and how the rail runs there.
fn on_rail(world: &World, blocks: &crate::pack::Blocks, p: [f32; 3]) -> Option<([f32; 3], [f32; 3])> {
    /// RailShape's exits.
    const EXITS: [[[i32; 3]; 2]; 10] = [
        [[0, 0, -1], [0, 0, 1]], [[-1, 0, 0], [1, 0, 0]], [[-1, -1, 0], [1, 0, 0]], [[-1, 0, 0], [1, -1, 0]], [[0, 0, -1], [0, -1, 1]], [[0, -1, -1], [0, 0, 1]],
        [[0, 0, 1], [1, 0, 0]], [[0, 0, 1], [-1, 0, 0]], [[0, 0, -1], [-1, 0, 0]], [[0, 0, -1], [1, 0, 0]],
    ];
    let rail = |p: [f32; 3]| {
        let mut c = p.map(|v| v.floor() as i32);
        let odd = |c: [i32; 3]| match blocks.get(world.state(c[0], c[1], c[2])?).odd {
            Odd::Rail(n) => Some(n),
            _ => None,
        };
        if let Some(n) = odd([c[0], c[1] - 1, c[2]]) {
            c[1] -= 1;
            return Some((c, n));
        }
        odd(c).map(|n| (c, n))
    };
    let pos = |p: [f32; 3]| {
        let (c, n) = rail(p)?;
        let [a, b] = EXITS[n as usize % 10];
        let start = [0, 1, 2].map(|i| c[i] as f32 + a[i] as f32 * 0.5 + [0.5, 0.0625, 0.5][i]);
        let end = [0, 1, 2].map(|i| c[i] as f32 + b[i] as f32 * 0.5 + [0.5, 0.0625, 0.5][i]);
        let d = [end[0] - start[0], (end[1] - start[1]) * 2.0, end[2] - start[2]];
        let along = if d[0] == 0.0 {
            p[2] - c[2] as f32
        } else if d[2] == 0.0 {
            p[0] - c[0] as f32
        } else {
            ((p[0] - start[0]) * d[0] + (p[2] - start[2]) * d[2]) * 2.0
        };
        let up = if d[1] < 0.0 { 1.0 } else if d[1] > 0.0 { 0.5 } else { 0.0 };
        Some([start[0] + d[0] * along, start[1] + d[1] * along + up, start[2] + d[2] * along])
    };
    let beside = |p: [f32; 3], by: f32| {
        let (c, n) = rail(p)?;
        let [a, b] = EXITS[n as usize % 10];
        let y = if (2..6).contains(&n) { (c[1] + 1) as f32 } else { c[1] as f32 };
        let (dx, dz) = ((b[0] - a[0]) as f32, (b[2] - a[2]) as f32);
        let long = (dx * dx + dz * dz).sqrt();
        let (x, z) = (p[0] + dx / long * by, p[2] + dz / long * by);
        let mut y = y;
        for e in [a, b] {
            if e[1] != 0 && x.floor() as i32 - c[0] == e[0] && z.floor() as i32 - c[2] == e[2] {
                y += e[1] as f32;
            }
        }
        pos([x, y, z])
    };
    let at = pos(p)?;
    let (front, back) = (beside(p, 0.3).unwrap_or(at), beside(p, -0.3).unwrap_or(at));
    Some(([at[0], (front[1] + back[1]) / 2.0, at[2]], std::array::from_fn(|i| back[i] - front[i])))
}

/// EndCrystalRenderer.getY
fn bob(age: f32) -> f32 {
    let h = (age * 0.2).sin() / 2.0 + 0.5;
    (h * h + h) * 0.4 - 1.4
}

/// EndCrystalRenderer and EndCrystalModel.
#[allow(clippy::too_many_arguments)]
fn crystal(mobs: &mut Mobs, e: &Entity, ty: &EntityType, p: [f32; 3], age: f32, light: [f32; 3], t: &Things, scene: &Scene, draw: &mut Draw) {
    let Some(body) = body(ty, e, t, 0) else { return };
    let poses = mobs.rest(body);
    poses.visible("base", e.look[1] == 0);
    poses.get("outer_glass")[1] += bob(age) * 8.0;
    let spin = glam::Quat::from_rotation_y((age * 3.0).to_radians());
    let k = core::f32::consts::FRAC_1_SQRT_2;
    let tilt = glam::Quat::from_axis_angle(glam::Vec3::new(k, 0.0, k), 60.0f32.to_radians());
    for (name, q) in [("outer_glass", spin * tilt), ("inner_glass", tilt * spin), ("cube", tilt * spin)] {
        let (z, y, x) = q.to_euler(glam::EulerRot::ZYX);
        let part = poses.get(name);
        (part[3], part[4], part[5]) = (x, y, z);
    }
    mobs.put(body, &Place::all(&[Place::moved(p[0], p[1], p[2]), Place::scaled(2.0, 2.0, 2.0), Place::moved(0.0, -0.5, 0.0), Place::scaled(PIXEL, PIXEL, PIXEL)]));
    mobs.paint(body, &Paint::lit(light), Some(t.eye), draw);
    if let Some(b) = e.bed {
        let to = b.map(|v| v as f32 + 0.5);
        beam(to, [p[0], p[1] + bob(age), p[2]], scene, draw);
    }
}

/// EnderDragonRenderer.submitCrystalBeams: a tube from two above `from` towards `to`.
fn beam(from: [f32; 3], to: [f32; 3], scene: &Scene, draw: &mut Draw) {
    let Some([u, v, w, h]) = scene.models.pictures.get("entity/end_crystal/end_crystal_beam").map(|p| p.map(f32::from)) else { return };
    let d: [f32; 3] = std::array::from_fn(|i| to[i] - from[i]);
    let flat = (d[0] * d[0] + d[2] * d[2]).sqrt();
    let long = (flat * flat + d[1] * d[1]).sqrt();
    let place = Place::all(&[Place::moved(from[0], from[1] + 2.0, from[2]), Place::turned(1, -d[2].atan2(d[0]).to_degrees() - 90.0), Place::turned(0, -flat.atan2(d[1]).to_degrees() - 90.0)]);
    let ring = |i: usize| ((i as f32 * TAU / 8.0).sin() * 0.75, (i as f32 * TAU / 8.0).cos() * 0.75);
    let start = (-scene.age * 0.01).rem_euclid(1.0);
    let all = long / 32.0;
    // Cut wherever the picture begins again.
    let mut at = 0.0;
    while at < all {
        let v0 = (start + at).fract();
        let on = (1.0 - v0).min(all - at).max(1.0e-3);
        for i in 0..8 {
            let point = |n: usize, along: f32, tv: f32| {
                let ((x, y), k) = (ring(n % 8), along / all);
                let s = 0.2 + 0.8 * k;
                let c = (k * 255.0) as u8;
                Vertex::of(place.point([x * s, y * s, k * long]), u + (n as f32 / 8.0 * w).clamp(0.05, w - 0.05), v + (tv * h).clamp(0.05, h - 0.05), [c, c, c, 255])
            };
            draw.quad(Img::Entities, Mode::Solid, [point(i, at, v0), point(i, at + on, v0 + on), point(i + 1, at + on, v0 + on), point(i + 1, at, v0)]);
        }
        at += on;
    }
}

/// EnderDragonRenderer and EnderDragonModel.
#[allow(clippy::too_many_arguments)]
fn dragon(mobs: &mut Mobs, e: &Entity, ty: &EntityType, p: [f32; 3], light: [f32; 3], t: &Things, scene: &Scene, draw: &mut Draw) {
    let (Some(body), Some(d)) = (body(ty, e, t, 0), &e.dragon) else { return };
    let part = scene.partial;
    let h = |delay: usize| d.at(delay, part);
    let flipped = Place::scaled(-1.0, -1.0, 1.0);
    let base = Place::all(&[
        Place::moved(p[0], p[1], p[2]),
        Place::turned(1, -h(7).1),
        Place::turned(0, (h(5).0 - h(10).0) as f32 * 10.0),
        Place::moved(0.0, 0.0, 1.0),
        flipped,
        Place::moved(0.0, -1.501, 0.0),
    ]);
    let flap = (d.flap[0] + (d.flap[1] - d.flap[0]) * part) * TAU;
    let bounce = (flap - 1.0).sin() + 1.0;
    let bounce = (bounce * bounce + bounce * 2.0) * 0.05;
    let root = Place::all(&[base, Place::moved(0.0, bounce - 2.0, -3.0), Place::turned(0, bounce * 2.0), Place::scaled(PIXEL, PIXEL, PIXEL)]);
    let poses = mobs.rest(body);
    poses.xrot("jaw", (flap.sin() + 1.0) * 0.2);
    let egg = {
        let top = scene.podium.map_or([0.5, 64.0, 0.5], |y| [0.5, y as f32, 0.5]);
        (0..3).map(|i| (top[i] - p[i]).powi(2)).sum::<f32>().sqrt()
    };
    let head_offset = |n: usize, start: (f64, f32), point: (f64, f32)| match d.phase {
        3 | 4 => n as f32 / (egg / 4.0).max(1.0),
        _ if d.sitting() => n as f32,
        _ if n == 6 => 0.0,
        _ => (point.0 - start.0) as f32,
    };
    let start = h(6);
    let twist = wrap(h(5).1 - h(10).1);
    let rot = wrap(h(5).1 + twist / 2.0);
    let deg = PI / 180.0;
    let on = |at: &mut [f32; 3], x: f32, y: f32| {
        at[0] -= y.sin() * x.cos() * 10.0;
        at[1] += x.sin() * 10.0;
        at[2] -= y.cos() * x.cos() * 10.0;
    };
    const NECK: [&str; 5] = ["neck0", "neck1", "neck2", "neck3", "neck4"];
    let mut at = [0.0f32, 20.0, -12.0];
    for (i, name) in NECK.into_iter().enumerate() {
        let point = h(5 - i);
        let x = (i as f32 * 0.45 + flap).cos() * 0.15 + head_offset(i, start, point) * deg * 7.5;
        let y = wrap(point.1 - start.1) * deg * 1.5;
        let z = -wrap(point.1 - rot) * deg * 1.5;
        poses.get(name)[..6].copy_from_slice(&[at[0], at[1], at[2], x, y, z]);
        on(&mut at, x, y);
    }
    let now = h(0);
    let turn = [wrap(head_offset(6, start, now)) * deg * 7.5, wrap(now.1 - start.1) * deg, -wrap(now.1 - rot) * deg];
    poses.get("head")[..6].copy_from_slice(&[at[0], at[1], at[2], turn[0], turn[1], turn[2]]);
    poses.zrot("body", -twist * 1.5 * deg);
    let wing = [0.125 - flap.cos() * 0.2, -0.25, -(flap.sin() + 0.125) * 0.8];
    let tip = ((flap + 2.0).sin() + 0.5) * 0.75;
    poses.get("left_wing")[3..6].copy_from_slice(&wing);
    poses.get("right_wing")[3..6].copy_from_slice(&[wing[0], -wing[1], -wing[2]]);
    poses.zrot("left_wing_tip", tip);
    poses.zrot("right_wing_tip", -tip);
    for (name, x) in [
        ("left_hind_leg", 1.0), ("right_hind_leg", 1.0), ("left_hind_leg_tip", 0.5), ("right_hind_leg_tip", 0.5), ("left_hind_foot", 0.75), ("right_hind_foot", 0.75),
        ("left_front_leg", 1.3), ("right_front_leg", 1.3), ("left_front_leg_tip", -0.5), ("right_front_leg_tip", -0.5), ("left_front_foot", 0.75), ("right_front_foot", 0.75),
    ] {
        poses.xrot(name, x + if x < 0.0 { -bounce * 0.1 } else { bounce * 0.1 });
    }
    const TAIL: [&str; 12] = ["tail0", "tail1", "tail2", "tail3", "tail4", "tail5", "tail6", "tail7", "tail8", "tail9", "tail10", "tail11"];
    let mut at = [0.0f32, 10.0, 60.0];
    let start = h(11);
    let mut sway = 0.0;
    for (i, name) in TAIL.into_iter().enumerate() {
        let point = h(12 + i);
        sway += (i as f32 * 0.45 + flap).sin() * 0.05;
        let x = sway + (point.0 - start.0) as f32 * deg * 7.5;
        let y = (wrap(point.1 - start.1) * 1.5 + 180.0) * deg;
        let z = wrap(point.1 - rot) * deg * 1.5;
        poses.get(name)[..6].copy_from_slice(&[at[0], at[1], at[2], x, y, z]);
        on(&mut at, x, y);
    }
    mobs.put(body, &root);
    let death = if d.dead > 0 { d.dead as f32 + part } else { 0.0 };
    let red = death == 0.0 && e.hurting();
    let light = if red { [light[0] * 0.7 + 0.3, light[1] * 0.7, light[2] * 0.7] } else { light };
    let mut paint = Paint::lit(light);
    if death > 0.0 {
        // It fades as the light breaks out of it.
        (paint.alpha, paint.mode) = (((1.0 - death / 200.0).clamp(0.0, 1.0) * 255.0) as u8, Mode::BlendSolid);
    }
    mobs.paint(body, &paint, Some(t.eye), draw);
    if let Some(eyes) = self::body(ty, e, t, 1) {
        mobs.paint(eyes, &Paint::lit([1.0; 3]), Some(t.eye), draw);
    }
    if death > 0.0 {
        rays(&base.mul(&Place::moved(0.0, -1.0, -2.0)), death / 200.0, scene, draw);
    }
    if let Some(c) = e.crystal {
        beam(p, [c[0], c[1] + bob(scene.age), c[2]], scene, draw);
    }
}

/// EnderDragonRenderer.submitRays
fn rays(base: &Place, t: f32, scene: &Scene, draw: &mut Draw) {
    let w = scene.atlas.sprites.get("white").map_or([0; 4], |s| s.at);
    let (u, v) = (f32::from(w[0]) + 2.0, f32::from(w[1]) + 2.0);
    let mut random = Random::new(432);
    let fade = if t > 0.8 { ((t - 0.8) / 0.2).min(1.0) } else { 0.0 };
    draw.phase(Phase::Late);
    let mut place = *base;
    for _ in 0..((t + t * t) / 2.0 * 60.0) as i32 {
        // Each goes on from where the last one was turned to.
        for i in 0..6 {
            let more = if i == 5 { t * 90.0 } else { 0.0 };
            place = place.mul(&Place::turned(i % 3, random.float() * 360.0 + more));
        }
        let long = random.float() * 20.0 + 5.0 + fade * 10.0;
        let wide = random.float() * 2.0 + 1.0 + fade * 2.0;
        let tip = Vertex::of(place.point([0.0; 3]), u, v, [255, 255, 255, (255.0 * (1.0 - fade)) as u8]);
        let end = |x: f32, z: f32| Vertex::of(place.point([x * wide, long, z * wide]), u, v, [255, 0, 255, 0]);
        let k = 0.866;
        let (a, b, c) = (end(-k, -0.5), end(k, -0.5), end(0.0, 1.0));
        for (p, q) in [(a, b), (b, c), (c, a)] {
            draw.quad(Img::Atlas, Mode::Glow, [tip, p, q, tip]);
        }
    }
    draw.phase(Phase::World);
}

/// GuardianRenderer: the beam from its eye to whom it is after.
pub fn guardian_beam(m: &Mob, p: [f32; 3], to: [f64; 3], scene: &Scene, draw: &mut Draw) {
    let Some([u, v, w, h]) = scene.models.pictures.get("entity/guardian/guardian_beam").map(|p| p.map(f32::from)) else { return };
    let time = m.extra.counter2 as f32 + scene.partial;
    let s = time / guardian::attack_duration(m) as f32;
    let eye = m.height() * 0.5;
    let from = [p[0], p[1] + eye, p[2]];
    let d: [f32; 3] = std::array::from_fn(|i| to[i] as f32 - from[i]);
    let long = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0e-4);
    let d = d.map(|v| v / long);
    let long = long + 1.0;
    let place = Place::all(&[Place::moved(from[0], from[1], from[2]), Place::turned(1, (FRAC_PI_2 - d[2].atan2(d[0])).to_degrees()), Place::turned(0, d[1].clamp(-1.0, 1.0).acos().to_degrees())]);
    let rot = (time * 0.05 * -1.5) % TAU;
    let strong = (s * s).min(1.0);
    let c = [64 + (strong * 191.0) as u8, 32 + (strong * 191.0) as u8, 128 - (strong * 64.0) as u8, 255];
    let ring = |r: f32, a: f32| [(rot + a).cos() * r, (rot + a).sin() * r];
    let at = |p: [f32; 2], y: f32, tu: f32, tv: f32| Vertex::of(place.point([p[0], y, p[1]]), u + (tu * w).clamp(0.02, w - 0.02), v + (tv * h).clamp(0.02, h - 0.02), c);
    // The picture runs along it, 2.5 times a block.
    let start = (time * 0.5).rem_euclid(1.0) - 1.0;
    let mut along = 0.0;
    while along < long * 2.5 {
        let v0 = (start + along).rem_euclid(1.0);
        let on = (1.0 - v0).max(1.0e-3).min(long * 2.5 - along);
        let (y0, y1) = (along / 2.5, (along + on) / 2.5);
        for (a, b) in [(PI, 0.0), (FRAC_PI_2, FRAC_PI_2 * 3.0)] {
            let (a, b) = (ring(0.2, a), ring(0.2, b));
            // Seen from both sides.
            draw.quad(Img::Entities, Mode::Solid, [at(a, y1, 0.4999, v0 + on), at(a, y0, 0.4999, v0), at(b, y0, 0.0, v0), at(b, y1, 0.0, v0 + on)]);
        }
        along += on;
    }
    let half = if time.floor() as i32 % 2 == 0 { 0.5 } else { 0.0 };
    let q = [(3.0, 0.5, half + 0.5), (1.0, 1.0, half + 0.5), (7.0, 1.0, half), (5.0, 0.5, half)].map(|(a, tu, tv)| at(ring(0.282, a * PI / 4.0), long, tu, tv));
    draw.quad(Img::Entities, Mode::Solid, q);
}

/// `Vec3.yRot`
fn yrot(v: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s]
}

/// One end of a lead: where, and how light it is there (sky, block).
pub type End = ([f32; 3], [f32; 2]);

/// Where leads on something hang: one, or four for those a ghast carries.
pub fn leads_of(e: &Entity, ty: &EntityType, p: [f64; 3], four: bool, partial: f32) -> ([[f64; 3]; 4], usize) {
    let on = |o: [f64; 3], yaw: f32| {
        let r = yrot(o, -f64::from(yaw).to_radians());
        std::array::from_fn(|i| p[i] + r[i])
    };
    match &e.mob {
        Some(m) => {
            let yaw = horizon_mobs::anim::body_rot(m, partial);
            match leash::quad(m).filter(|_| four) {
                Some(q) => (q.map(|o| on(o, yaw)), 4),
                None => ([on(leash::offset(m), yaw); 4], 1),
            }
        }
        None => {
            let yaw = e.way(partial)[0];
            if four {
                (leash::four(ty.width, ty.height, 0.0, 0.64, 0.382, 0.88).map(|o| on(o, yaw)), 4)
            } else {
                ([on([0.0, 0.88 * f64::from(ty.height), 0.64 * f64::from(ty.width)], yaw); 4], 1)
            }
        }
    }
}

/// Whether four leads hang from somebody, and where.
pub fn leads_to(e: &Entity, p: [f64; 3], partial: f32) -> Option<[[f64; 3]; 4]> {
    let m = e.mob.as_ref().filter(|m| matches!(m.species(), Species::Ghast | Species::HappyGhast))?;
    let yaw = -f64::from(horizon_mobs::anim::body_rot(m, partial)).to_radians();
    leash::holder(m).map(|q| {
        q.map(|o| {
            let r = yrot(o, yaw);
            std::array::from_fn(|i| p[i] + r[i])
        })
    })
}

/// LeashFeatureRenderer: a ribbon of 24 pieces that sags, or a straight one.
pub fn lead(from: End, to: End, sags: bool, scene: &Scene, draw: &mut Draw) {
    let w = scene.atlas.sprites.get("white").map_or([0; 4], |s| s.at);
    let (u, v) = (f32::from(w[0]) + 2.0, f32::from(w[1]) + 2.0);
    let d: [f32; 3] = std::array::from_fn(|i| to.0[i] - from.0[i]);
    let flat = (d[0] * d[0] + d[2] * d[2]).sqrt().max(1.0e-4);
    let k = 0.05 / 2.0 / flat;
    let (x, z) = (d[2] * k, d[0] * k);
    let point = |i: usize| {
        let t = i as f32 / 24.0;
        let y = if !sags { d[1] * t } else if d[1] > 0.0 { d[1] * t * t } else { d[1] - d[1] * (1.0 - t) * (1.0 - t) };
        let light = scene.air.light(from.1[0] + (to.1[0] - from.1[0]) * t, from.1[1] + (to.1[1] - from.1[1]) * t);
        let shade = if i % 2 == 0 { 0.7 } else { 1.0 };
        let c = [0.5 * shade, 0.4 * shade, 0.3 * shade];
        ([from.0[0] + d[0] * t, from.0[1] + y, from.0[2] + d[2] * t], [0, 1, 2].map(|i| (c[i] * light[i] * 255.0) as u8))
    };
    for i in 0..24 {
        let ((a, c), (b, _)) = (point(i), point(i + 1));
        let c = [c[0], c[1], c[2], 255];
        let at = |p: [f32; 3], dx: f32, dy: f32, dz: f32| Vertex::of([p[0] + dx, p[1] + dy, p[2] + dz], u, v, c);
        // One stands, one lies.
        draw.quad(Img::Atlas, Mode::Solid, [at(a, -x, 0.05, z), at(a, x, 0.0, -z), at(b, x, 0.0, -z), at(b, -x, 0.05, z)]);
        draw.quad(Img::Atlas, Mode::Solid, [at(a, -x, 0.0, z), at(a, x, 0.05, -z), at(b, x, 0.05, -z), at(b, -x, 0.0, z)]);
    }
}
