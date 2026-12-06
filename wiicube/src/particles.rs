//! Particles: crumbs of blocks, flames and smoke, rain's splashes, and what the server sends. Their
//! sizes, lives and falls are Java's (Particle and its kin).

use std::collections::HashMap;

use horizon_protocol::item::FireworkExplosion;
use horizon_protocol::packets::play::LevelParticles;

use crate::draw::{Draw, Img, Mode, Phase, Vertex};
use crate::math::Random;
use crate::pack::{Blocks, Interface, Models, Particle, Physics, Source, TINTS};
use crate::sky::Air;
use crate::sound::{Cue, What};
use crate::world::World;

/// A number round nothing, as RandomSource.nextGaussian has them.
pub fn gauss(r: &mut Random) -> f32 {
    let (a, b) = (r.float().max(1.0e-6), r.float());
    (-2.0 * a.ln()).sqrt() * (b * core::f32::consts::TAU).cos()
}

enum Shape {
    /// A quarter of a block's texture.
    Crumb(u16, f32, f32),
    /// A kind of particle's pictures, one after the other as it ages.
    Runs(u16),
    /// One of them.
    One(u16, u8),
    /// A quarter of an item's picture.
    Item(u16, f32, f32),
}

/// A firework's: what colour it goes over to, whether it leaves others behind, and whether it blinks.
#[derive(Clone, Copy)]
struct Spark {
    fade: Option<[f32; 3]>,
    trail: bool,
    twinkle: bool,
}

/// A rocket going off: its bursts come one after the other, two ticks apart.
struct Burst {
    pos: [f64; 3],
    vel: [f64; 3],
    list: Vec<FireworkExplosion>,
    age: usize,
}

struct One {
    pos: [f64; 3],
    last: [f64; 3],
    vel: [f64; 3],
    age: f32,
    life: f32,
    size: f32,
    color: [f32; 4],
    shape: Shape,
    gravity: f64,
    friction: f64,
    /// Stops at blocks.
    solid: bool,
    /// Lit by itself.
    bright: bool,
    /// Shrinks as it burns down.
    shrinks: bool,
    /// Fades in the second half of its life.
    fades: bool,
    spark: Option<Spark>,
    on_ground: bool,
}

pub struct Particles {
    list: Vec<One>,
    pub random: Random,
    kinds: Vec<Particle>,
    by_name: HashMap<String, u16>,
    sources: Vec<Source>,
    source_of: Vec<u8>,
    /// How many the player wants: all (0), some (1) or hardly any (2).
    pub few: i32,
    /// The server insists on those it sends just now.
    insists: bool,
    bursts: Vec<Burst>,
}

const MOST: usize = 2000;

impl Particles {
    pub fn new(kinds: Vec<Particle>, sources: Vec<Source>, source_of: Vec<u8>) -> Particles {
        let by_name = kinds.iter().enumerate().map(|(i, k)| (k.name.clone(), i as u16)).collect();
        Particles { list: Vec::new(), random: Random::new(7), kinds, by_name, sources, source_of, few: 0, insists: false, bursts: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.list.clear();
        self.bursts.clear();
    }

    pub fn kind(&self, name: &str) -> u16 {
        self.by_name.get(name).copied().unwrap_or(0xFFFF)
    }

    fn add(&mut self, p: One) {
        if self.list.len() < MOST {
            self.list.push(p);
        }
    }

    /// Particle's constructor: a push, made random and evened out.
    fn push(&mut self, v: [f64; 3]) -> [f64; 3] {
        let r = &mut self.random;
        let w: [f64; 3] = std::array::from_fn(|i| v[i] + (f64::from(r.float()) * 2.0 - 1.0) * 0.4);
        let speed = (f64::from(r.float()) + f64::from(r.float()) + 1.0) * 0.15;
        let d = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt().max(1.0e-6);
        [w[0] / d * speed * 0.4, w[1] / d * speed * 0.4 + 0.1, w[2] / d * speed * 0.4]
    }

    fn crumb(&mut self, pos: [f64; 3], vel: [f64; 3], models: &Models, state: u16, power: f64, scale: f32) {
        let look = models.look(state);
        if look.particle == 0 {
            return;
        }
        let mut v = self.push(vel);
        v = [v[0] * power, (v[1] - 0.1) * power + 0.1, v[2] * power];
        let r = &mut self.random;
        // Grass's crumbs are dirt; what else is tinted takes its plain colour.
        let tint = if look.tint > 1 { TINTS.get(look.tint as usize).copied().unwrap_or([1.0; 3]) } else { [1.0; 3] };
        let p = One {
            pos,
            last: pos,
            vel: v,
            age: 0.0,
            life: 4.0 / (r.float() * 0.9 + 0.1),
            size: 0.1 * (r.float() * 0.5 + 0.5) * scale,
            color: [0.6 * tint[0], 0.6 * tint[1], 0.6 * tint[2], 1.0],
            shape: Shape::Crumb(look.particle, r.float() * 3.0, r.float() * 3.0),
            gravity: 1.0,
            friction: 0.98,
            solid: true,
            bright: false,
            shrinks: false,
            fades: false,
            spark: None,
            on_ground: false,
        };
        self.add(p);
    }

    /// BreakingItemParticle: a bit of an item.
    pub fn bit(&mut self, pos: [f64; 3], vel: [f64; 3], item: i32) {
        let v = self.push([0.0; 3]);
        let r = &mut self.random;
        let p = One {
            pos,
            last: pos,
            vel: std::array::from_fn(|i| v[i] * 0.1 + vel[i]),
            age: 0.0,
            life: 4.0 / (r.float() * 0.9 + 0.1),
            size: 0.1 * (r.float() * 0.5 + 0.5),
            color: [1.0; 4],
            shape: Shape::Item(item as u16, r.float() * 3.0, r.float() * 3.0),
            gravity: 1.0,
            friction: 0.98,
            solid: true,
            bright: false,
            shrinks: false,
            fades: false,
            spark: None,
            on_ground: false,
        };
        self.add(p);
    }

    /// FireworkParticles.Starter: a rocket's bursts, one after the other.
    pub fn firework(&mut self, pos: [f64; 3], vel: [f64; 3], list: Vec<FireworkExplosion>) {
        self.bursts.push(Burst { pos, vel, list, age: 0 });
    }

    fn spark(&mut self, pos: [f64; 3], vel: [f64; 3], e: &FireworkExplosion) {
        let rgb = |c: i32| [16, 8, 0].map(|s| (c >> s & 255) as f32 / 255.0);
        let kind = self.kind("firework");
        let r = &mut self.random;
        let mut pick = |l: &[i32]| if l.is_empty() { None } else { l.get(r.below(l.len() as i32) as usize).copied().map(rgb) };
        let (color, fade) = (pick(&e.colors).unwrap_or([0.1; 3]), pick(&e.fade));
        let p = One {
            pos,
            last: pos,
            vel,
            age: 0.0,
            life: 48.0 + (r.float() * 12.0).floor(),
            size: 0.1 * (r.float() * 0.5 + 0.5) * 2.0 * 0.75,
            color: [color[0], color[1], color[2], 0.99],
            shape: Shape::Runs(kind),
            gravity: 0.1,
            friction: 0.91,
            solid: true,
            bright: true,
            shrinks: false,
            fades: true,
            spark: Some(Spark { fade, trail: e.trail, twinkle: e.twinkle }),
            on_ground: false,
        };
        self.add(p);
    }

    fn burst(&mut self) {
        let mut all = std::mem::take(&mut self.bursts);
        all.retain_mut(|b| {
            if b.age % 2 == 0
                && let Some(e) = b.list.get(b.age / 2)
            {
                self.explode(b.pos, b.vel, e);
            }
            b.age += 1;
            b.age < b.list.len() * 2
        });
        self.bursts.append(&mut all);
    }

    fn explode(&mut self, pos: [f64; 3], vel: [f64; 3], e: &FireworkExplosion) {
        // FireworkExplosion.Shape: small ball, large ball, star, creeper, burst.
        match e.shape {
            2 | 3 => {
                const STAR: [[f64; 2]; 7] = [[0.0, 1.0], [0.3455, 0.309], [0.9511, 0.309], [0.3795918367346939, -0.12653061224489795], [0.6122448979591837, -0.8040816326530612], [0.0, -0.35918367346938773], [0.0, -0.35918367346938773]];
                const CREEPER: [[f64; 2]; 12] = [[0.0, 0.2], [0.2, 0.2], [0.2, 0.6], [0.6, 0.6], [0.6, 0.2], [0.2, 0.2], [0.2, 0.0], [0.4, 0.0], [0.4, -0.6], [0.2, -0.6], [0.2, -0.4], [0.0, -0.4]];
                let (points, flat): (&[[f64; 2]], f64) = if e.shape == 2 { (&STAR, 0.34) } else { (&CREEPER, 0.034) };
                self.spark(pos, [0.0, points[0][1] * 0.5, 0.0], e);
                let turn = f64::from(self.random.float()) * core::f64::consts::PI;
                for i in 0..3 {
                    let way = turn + f64::from(i) * core::f64::consts::PI * flat;
                    for w in points.windows(2) {
                        for step in [0.25, 0.5, 0.75, 1.0] {
                            let x = (w[0][0] + (w[1][0] - w[0][0]) * step) * 0.5;
                            let y = (w[0][1] + (w[1][1] - w[0][1]) * step) * 0.5;
                            for side in [-1.0, 1.0] {
                                self.spark(pos, [x * way.cos() * side, y, -x * way.sin() * side], e);
                            }
                        }
                    }
                }
            }
            4 => {
                let gauss = |r: &mut Random| f64::from(gauss(r));
                let (a, b) = (gauss(&mut self.random) * 0.05, gauss(&mut self.random) * 0.05);
                for _ in 0..70 {
                    let x = vel[0] * 0.5 + gauss(&mut self.random) * 0.15 + a;
                    let z = vel[2] * 0.5 + gauss(&mut self.random) * 0.15 + b;
                    let y = vel[1] * 0.5 + f64::from(self.random.float()) * 0.5;
                    self.spark(pos, [x, y, z], e);
                }
            }
            shape => {
                let (speed, size) = if shape == 1 { (0.5, 4i32) } else { (0.25, 2) };
                for i in -size..=size {
                    for j in -size..=size {
                        for k in -size..=size {
                            if i.abs() != size && j.abs() != size && k.abs() != size {
                                continue;
                            }
                            let r = &mut self.random;
                            let v = [j, i, k].map(|n| f64::from(n) + f64::from(r.float() - r.float()) * 0.5);
                            let far = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() / speed + f64::from(gauss(r)) * 0.05;
                            self.spark(pos, v.map(|v| v / far), e);
                        }
                    }
                }
            }
        }
    }

    /// ClientLevel.addDestroyBlockEffect: a block's shape full of crumbs.
    pub fn destroy(&mut self, pos: [i32; 3], state: u16, models: &Models, blocks: &Blocks) {
        for b in blocks.outline(state, pos) {
            let wide: [f64; 3] = std::array::from_fn(|i| (b[i + 3] - b[i]).min(1.0));
            let n: [usize; 3] = wide.map(|w| ((w / 0.25).ceil() as usize).max(2));
            for x in 0..n[0] {
                for y in 0..n[1] {
                    for z in 0..n[2] {
                        let part: [f64; 3] = std::array::from_fn(|i| ([x, y, z][i] as f64 + 0.5) / n[i] as f64);
                        let at = std::array::from_fn(|i| f64::from(pos[i]) + part[i] * wide[i] + b[i]);
                        self.crumb(at, part.map(|v| v - 0.5), models, state, 1.0, 1.0);
                    }
                }
            }
        }
    }

    /// ClientLevel.addBreakingBlockEffect: a crumb off the side being hit.
    pub fn hit(&mut self, pos: [i32; 3], face: u8, state: u16, models: &Models, blocks: &Blocks) {
        let Some(b) = blocks.outline(state, pos).into_iter().next() else { return };
        let mut at: [f64; 3] = std::array::from_fn(|i| f64::from(pos[i]) + b[i] + 0.1 + f64::from(self.random.float()) * (b[i + 3] - b[i] - 0.2));
        // Direction: down, up, north, south, west, east.
        let (axis, far) = [(1, false), (1, true), (2, false), (2, true), (0, false), (0, true)][face as usize % 6];
        at[axis] = f64::from(pos[axis]) + if far { b[axis + 3] + 0.1 } else { b[axis] - 0.1 };
        self.crumb(at, [0.0; 3], models, state, 0.2, 0.6);
    }

    /// Entity.spawnSprintParticle, and what a landing throws up.
    pub fn underfoot(&mut self, at: [f64; 3], vel: [f64; 3], state: u16, models: &Models) {
        self.crumb(at, vel, models, state, 1.0, 1.0);
    }

    /// One of a kind, as its provider makes it.
    pub fn spawn(&mut self, kind: u16, pos: [f64; 3], vel: [f64; 3], tint: Option<[f32; 3]>) {
        let Some(k) = self.kinds.get(kind as usize) else { return };
        let (name, frames) = (k.name.clone(), k.pictures.len() as u8);
        if frames == 0 {
            return;
        }
        // LevelRenderer.calculateParticleLevel: of "Decreased", a third falls away too.
        if !self.insists && (self.few == 2 || self.few == 1 && self.random.float() < 1.0 / 3.0) {
            return;
        }
        let rnd = self.random.float();
        let pushed = self.push(vel);
        let size = 0.1 * (self.random.float() * 0.5 + 0.5) * 2.0;
        let mut p = One {
            pos,
            last: pos,
            vel: pushed,
            age: 0.0,
            life: 4.0 / (rnd * 0.9 + 0.1),
            size,
            color: [1.0, 1.0, 1.0, 1.0],
            shape: Shape::Runs(kind),
            gravity: 0.0,
            friction: 0.98,
            solid: true,
            bright: false,
            shrinks: false,
            fades: false,
            spark: None,
            on_ground: false,
        };
        let one = Shape::One(kind, (self.random.float() * f32::from(frames)) as u8);
        let small = |v: [f64; 3], k: f64| [v[0] * k, v[1] * k, v[2] * k];
        let plus = |a: [f64; 3], b: [f64; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
        match name.as_str() {
            "crimson_spore" | "warped_spore" | "ash" | "white_ash" | "spore_blossom_air" => {
                // SuspendedParticle and AshParticle: specks that hang in the air.
                let drift = |r: &mut Random, k: f64| f64::from(r.float() * 2.0 - 1.0) * k;
                let r = &mut self.random;
                let (color, fall) = match name.as_str() {
                    "crimson_spore" => ([0.9, 0.4, 0.5], 0.0),
                    "warped_spore" => ([0.1, 0.1, 0.3], -0.02),
                    "white_ash" => ([0.73, 0.71, 0.68], -0.03),
                    "ash" => ([0.3, 0.3, 0.3], -0.02),
                    _ => ([0.32, 0.5, 0.22], -0.01),
                };
                p.vel = [drift(r, 0.01), fall, drift(r, 0.01)];
                (p.color, p.shape) = ([color[0], color[1], color[2], 1.0], one);
                (p.size, p.life, p.friction, p.solid) = (0.08 + rnd * 0.06, 16.0 / (rnd * 0.8 + 0.2), 1.0, false);
            }
            "flame" | "soul_fire_flame" | "copper_fire_flame" | "small_flame" => {
                p.vel = plus(small(pushed, 0.01), vel);
                p.life = 8.0 / (rnd * 0.8 + 0.2) + 4.0;
                (p.friction, p.bright, p.shrinks, p.solid) = (0.96, true, true, false);
                p.size *= if name == "small_flame" { 0.5 } else { 1.0 };
            }
            "smoke" | "large_smoke" | "white_smoke" | "dust_plume" => {
                let k = if name == "large_smoke" { 2.5 } else { 1.0 };
                p.vel = plus(small(pushed, 0.1), vel);
                let grey = if name == "white_smoke" { 0.73 } else { rnd * 0.3 };
                p.color = [grey, grey, grey, 1.0];
                p.size *= 0.75 * k;
                p.life = 8.0 / (self.random.float() * 0.8 + 0.2) * k;
                (p.gravity, p.friction) = (-0.1, 0.96);
            }
            "campfire_cosy_smoke" | "campfire_signal_smoke" => {
                p.vel = [vel[0], vel[1].max(0.07), vel[2]];
                (p.size, p.life, p.friction, p.solid) = (0.25 + rnd * 0.15, 80.0 + rnd * 50.0, 1.0, false);
                (p.color, p.shape) = ([1.0, 1.0, 1.0, 0.9], one);
            }
            // ExplodeParticle.
            "poof" => {
                let r = &mut self.random;
                p.vel = vel.map(|v| v + f64::from(r.float() * 2.0 - 1.0) * 0.05);
                let c = 0.7 + r.float() * 0.3;
                p.color = [c, c, c, 1.0];
                p.size = 0.1 * (r.float() * r.float() * 6.0 + 1.0);
                p.life = 16.0 / (r.float() * 0.8 + 0.2) + 2.0;
                (p.gravity, p.friction) = (-0.1, 0.9);
            }
            "effect" | "instant_effect" | "entity_effect" | "witch" => {
                // SpellParticle.
                p.vel = [pushed[0] * if vel[0] == 0.0 { 0.1 } else { 1.0 }, pushed[1] * 0.2, pushed[2] * if vel[2] == 0.0 { 0.1 } else { 1.0 }];
                (p.gravity, p.friction, p.solid) = (-0.1, 0.96, false);
                p.life = 8.0 / (self.random.float() * 0.8 + 0.2);
                p.size *= 0.75;
                if name == "witch" {
                    let c = self.random.float() * 0.5 + 0.35;
                    p.color = [c, 0.0, c, 1.0];
                }
            }
            "cloud" | "explosion_emitter" | "gust" => {
                p.vel = plus(small(pushed, 0.5), vel);
                let c = 0.7 + rnd * 0.3;
                p.color = [c, c, c, 1.0];
                (p.gravity, p.friction) = (-0.1, 0.9);
                p.life = 16.0 / (self.random.float() * 0.8 + 0.2) + 2.0;
            }
            "explosion" => {
                (p.size, p.life, p.vel, p.solid, p.bright) = (2.0 * (1.0 - vel[0] as f32 * 0.5), 6.0 + rnd * 4.0, [0.0; 3], false, true);
                let c = 0.4 + rnd * 0.6;
                p.color = [c, c, c, 1.0];
            }
            "crit" | "enchanted_hit" | "damage_indicator" => {
                p.vel = plus(small(pushed, 0.1), small(vel, 0.4));
                (p.friction, p.gravity, p.solid, p.shape) = (0.7, 0.5, false, one);
                p.life = 6.0 / (rnd * 0.8 + 0.6);
                p.size *= 0.75;
            }
            "heart" | "angry_villager" => {
                p.vel = [pushed[0] * 0.01, pushed[1] * 0.01 + 0.1, pushed[2] * 0.01];
                (p.friction, p.life, p.solid, p.shape) = (0.86, 16.0, false, one);
                p.size *= 1.5;
            }
            "happy_villager" | "composter" | "mycelium" => {
                p.vel = small(pushed, 0.02);
                (p.friction, p.life, p.shape) = (0.99, 20.0 / (rnd * 0.8 + 0.2), one);
                p.size *= 0.6;
            }
            "lava" => {
                p.vel = [pushed[0] * 0.8, f64::from(self.random.float()) * 0.4 + 0.05, pushed[2] * 0.8];
                (p.gravity, p.friction, p.bright, p.shrinks) = (0.75, 0.999, true, true);
                p.size *= rnd * 2.0 + 0.2;
                p.life = 16.0 / (self.random.float() * 0.8 + 0.2);
                p.shape = one;
            }
            "rain" | "splash" | "fishing" => {
                p.vel = [pushed[0] * 0.3, f64::from(self.random.float()) * 0.2 + 0.1, pushed[2] * 0.3];
                (p.gravity, p.shape) = (1.2, one);
                p.size = 0.1 * (rnd * 0.5 + 0.5);
                p.life = 8.0 / (self.random.float() * 0.8 + 0.2);
                p.color = [1.0, 1.0, 1.0, 1.0];
            }
            "bubble" | "bubble_pop" | "underwater" => {
                p.vel = small(pushed, 0.1);
                (p.gravity, p.friction) = (-0.05, 0.85);
                p.size *= 0.6;
            }
            "portal" | "reverse_portal" | "enchant" => {
                let c = rnd * 0.6 + 0.4;
                p.color = if name == "enchant" { [c * 0.9, c * 0.9, c, 1.0] } else { [c * 0.9, c * 0.3, c, 1.0] };
                p.vel = small(vel, 0.1);
                (p.life, p.size, p.solid, p.shape, p.bright) = (40.0 + rnd * 10.0, 0.1 * (rnd * 0.2 + 0.5), false, one, true);
            }
            "cherry_leaves" | "pale_oak_leaves" | "tinted_leaves" => {
                p.vel = [(f64::from(rnd) - 0.5) * 0.05, -0.02, 0.02];
                (p.gravity, p.friction, p.life, p.shape) = (0.01, 1.0, 150.0, one);
                p.size = 0.06;
            }
            "dust" | "dust_color_transition" => {
                p.vel = small(pushed, 0.1);
                p.color = [1.0, 0.0, 0.0, 1.0];
                p.friction = 0.96;
                p.size *= 0.75;
                p.life = 8.0 / (rnd * 0.8 + 0.2);
            }
            "totem_of_undying" => {
                let r = &mut self.random;
                let c = [r.float(), r.float(), r.float()];
                p.color = if r.below(4) == 0 { [0.6 + c[0] * 0.2, 0.6 + c[1] * 0.3, c[2] * 0.2, 0.99] } else { [0.1 + c[0] * 0.2, 0.4 + c[1] * 0.3, c[2] * 0.2, 0.99] };
                (p.vel, p.friction, p.gravity, p.bright, p.fades) = (vel, 0.6, 1.25, true, true);
                p.life = 60.0 + (r.float() * 12.0).floor();
                p.size *= 0.75;
            }
            "wax_on" | "wax_off" | "scrape" | "electric_spark" => {
                // GlowParticle's kin.
                let r = &mut self.random;
                let c = match (name.as_str(), r.below(2)) {
                    ("wax_on", _) => [0.91, 0.55, 0.08],
                    ("wax_off", _) => [1.0, 0.9, 1.0],
                    ("scrape", 0) => [0.29, 0.58, 0.51],
                    ("scrape", _) => [0.43, 0.77, 0.62],
                    _ => [1.0, 0.9, 1.0],
                };
                p.color = [c[0], c[1], c[2], 1.0];
                p.vel = if name == "electric_spark" { small(vel, 0.25) } else { [vel[0] * 0.005, vel[1] * 0.01, vel[2] * 0.005] };
                (p.friction, p.bright, p.solid) = (0.96, true, false);
                p.life = if name == "electric_spark" { 2.0 + r.float() * 2.0 } else { 10.0 + r.float() * 30.0 };
                p.size *= 0.75;
            }
            "end_rod" | "glow" | "firework" => {
                p.vel = plus(small(pushed, 0.05), vel);
                (p.friction, p.bright, p.life) = (0.91, true, 60.0 + rnd * 12.0);
                p.size *= 0.75;
            }
            _ => p.vel = plus(small(pushed, 0.1), vel),
        }
        if let Some(t) = tint {
            let k = 0.8 + self.random.float() * 0.2;
            p.color = [t[0] * k, t[1] * k, t[2] * k, p.color[3]];
        }
        p.life = p.life.max(1.0);
        self.add(p);
    }

    /// LevelEventHandler's splash: a spell's particle as fast as it flew out.
    pub fn spawn_fast(&mut self, kind: u16, pos: [f64; 3], vel: [f64; 3], power: f64, tint: [f32; 3]) {
        let before = self.list.len();
        self.spawn(kind, pos, vel, Some(tint));
        if let Some(p) = self.list.get_mut(before) {
            // Particle.setPower.
            p.vel = [p.vel[0] * power, (p.vel[1] - 0.1) * power + 0.1, p.vel[2] * power];
        }
    }

    /// What the server sends (ClientPacketListener.handleParticleEvent).
    pub fn from_server(&mut self, p: &LevelParticles, tint: Option<[f32; 3]>) {
        let kind = p.particle.id as u16;
        let gauss = |r: &mut Random| f64::from(gauss(r));
        if let Some(horizon_protocol::entity_data::ParticleData::Item(s)) = &p.particle.data {
            for _ in 0..p.count.clamp(1, 200) {
                let at = std::array::from_fn(|i| p.pos[i] + gauss(&mut self.random) * f64::from(p.dist[i]));
                let v = std::array::from_fn(|i| if p.count == 0 { f64::from(p.max_speed[i] * p.dist[i]) } else { gauss(&mut self.random) * f64::from(p.max_speed[i]) });
                self.bit(at, v, s.item);
            }
            return;
        }
        self.insists = p.override_limiter;
        if p.count == 0 {
            let v = std::array::from_fn(|i| f64::from(p.max_speed[i] * p.dist[i]));
            self.spawn(kind, p.pos, v, tint);
            self.insists = false;
            return;
        }
        for _ in 0..p.count.min(500) {
            let at = std::array::from_fn(|i| p.pos[i] + gauss(&mut self.random) * f64::from(p.dist[i]));
            let v = std::array::from_fn(|i| gauss(&mut self.random) * f64::from(p.max_speed[i]));
            self.spawn(kind, at, v, tint);
        }
        self.insists = false;
    }

    /// ClientLevel.animateTick: looks at random blocks round the player for what smokes and what is
    /// to be heard.
    pub fn look_around(&mut self, eye: [f64; 3], world: &World, cues: &mut Vec<Cue>) {
        let c = eye.map(|v| v.floor() as i32);
        for (reach, times) in [(16, 500), (32, 300)] {
            for _ in 0..times {
                let mut off = || self.random.below(reach) - self.random.below(reach);
                let at = [c[0] + off(), c[1] + off(), c[2] + off()];
                let Some(state) = world.state(at[0], at[1], at[2]).filter(|s| *s != 0) else { continue };
                let s = self.source_of.get(state as usize).copied().unwrap_or(255);
                let Some(s) = self.sources.get(s as usize) else { continue };
                let (what, place, spread) = (s.what, s.at, s.spread);
                for (event, chance) in s.heard {
                    if event != 0xFFFF && self.random.float() < chance && !(s.open && world.state(at[0], at[1] + 1, at[2]).is_some_and(|s| s != 0)) {
                        let r = &mut self.random;
                        let mut between = |v: [f32; 2]| v[0] + r.float() * (v[1] - v[0]);
                        let (volume, pitch) = (between(s.volume), between(s.pitch));
                        cues.push(Cue { what: What::Number(event), at: Some(at.map(|v| f64::from(v) + 0.5)), volume, pitch, source: 4 });
                    }
                }
                if self.random.float() >= s.chance {
                    continue;
                }
                for w in what {
                    if w != 0xFFFF {
                        let p = std::array::from_fn(|i| f64::from(at[i]) + f64::from(place[i] + (self.random.float() * 2.0 - 1.0) * spread * if i == 1 { 0.3 } else { 1.0 }));
                        self.spawn(w, p, [0.0; 3], None);
                    }
                }
            }
        }
    }

    pub fn tick(&mut self, world: &World, blocks: &Blocks) {
        if !self.bursts.is_empty() {
            self.burst();
        }
        let mut trails = Vec::new();
        let solid = |p: [f64; 3]| {
            let c = p.map(|v| v.floor() as i32);
            let Some(state) = world.state(c[0], c[1], c[2]).filter(|s| *s != 0) else { return false };
            let physics: Physics = blocks.get(state);
            let (start, n) = physics.collision;
            blocks.boxes.get(start as usize..start as usize + n as usize).is_some_and(|b| {
                b.iter().any(|b| (0..3).all(|i| (f64::from(b[i]) / 32.0..f64::from(b[i + 3]) / 32.0).contains(&(p[i] - f64::from(c[i])))))
            })
        };
        self.list.retain_mut(|p| {
            p.last = p.pos;
            p.age += 1.0;
            if p.age >= p.life {
                return false;
            }
            if let Some(s) = p.spark {
                if s.trail && p.age < p.life / 2.0 && p.age as i32 % 2 == 0 {
                    trails.push((p.pos, p.color, s.fade, p.life));
                }
                if let Some(f) = s.fade.filter(|_| p.age > p.life / 2.0) {
                    for i in 0..3 {
                        p.color[i] += (f[i] - p.color[i]) * 0.2;
                    }
                }
            }
            p.vel[1] -= 0.04 * p.gravity;
            for i in [1, 0, 2] {
                let mut to = p.pos;
                to[i] += p.vel[i];
                if p.solid && p.vel[i] != 0.0 && solid(to) {
                    if i == 1 {
                        p.on_ground = p.vel[1] < 0.0;
                    }
                    p.vel[i] = 0.0;
                } else {
                    p.pos = to;
                }
            }
            p.vel = p.vel.map(|v| v * p.friction);
            if p.on_ground {
                p.vel[0] *= 0.7;
                p.vel[2] *= 0.7;
            }
            true
        });
        let kind = self.kind("firework");
        for (pos, color, fade, life) in trails {
            let size = 0.1 * (self.random.float() * 0.5 + 0.5) * 2.0 * 0.75;
            let spark = Some(Spark { fade, trail: false, twinkle: false });
            let p = One { pos, last: pos, vel: [0.0; 3], age: life / 2.0, life, size, color, shape: Shape::Runs(kind), gravity: 0.1, friction: 0.91, solid: true, bright: true, shrinks: false, fades: true, spark, on_ground: false };
            self.add(p);
        }
    }

    /// `t`: how far between ticks. `right` and `up` are the view's.
    pub fn draw(&self, t: f32, air: &Air, right: [f32; 3], up: [f32; 3], world: &World, atlas: &Interface, draw: &mut Draw) {
        draw.phase(Phase::Late);
        for p in &self.list {
            let at: [f32; 3] = std::array::from_fn(|i| (p.last[i] + (p.pos[i] - p.last[i]) * f64::from(t)) as f32);
            if (0..3).map(|i| (at[i] - air.eye[i]).powi(2)).sum::<f32>() > if p.spark.is_some() { 96.0 * 96.0 } else { 48.0 * 48.0 } {
                continue;
            }
            // SparkParticle.render: the twinkling ones go on and off.
            if p.spark.is_some_and(|s| s.twinkle) && p.age >= p.life / 3.0 && ((p.age + p.life) / 3.0) as i32 % 2 != 0 {
                continue;
            }
            let c = at.map(|v| v.floor() as i32);
            let light = if p.bright {
                [1.0; 3]
            } else {
                let (s, b) = world.light_at(c[0], c[1], c[2]).unwrap_or((15, 0));
                air.light(f32::from(s), f32::from(b))
            };
            let age = (p.age + t) / p.life;
            let size = if p.shrinks { p.size * (1.0 - age * age * 0.5) } else { p.size };
            let fade = if p.fades { (1.0 - (p.age - p.life / 2.0).max(0.0) / p.life).clamp(0.0, 1.0) } else if p.color[3] < 1.0 { p.color[3] * ((1.0 - age) * 4.0).min(1.0) } else { 1.0 };
            let color = [p.color[0] * light[0], p.color[1] * light[1], p.color[2] * light[2], fade].map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
            let corner = |a: f32, b: f32| -> [f32; 3] { std::array::from_fn(|i| at[i] + (right[i] * a + up[i] * b) * size) };
            let q = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
            let (kind, n) = match p.shape {
                Shape::Crumb(layer, u, v) => {
                    let (u, v) = (u * 4.0, v * 4.0);
                    let uv = [(u, v + 4.0), (u + 4.0, v + 4.0), (u + 4.0, v), (u, v)];
                    draw.quad(Img::Blocks, Mode::Solid, std::array::from_fn(|i| Vertex::block(q[i], uv[i].0, uv[i].1, layer, color)));
                    continue;
                }
                Shape::Item(id, u, v) => {
                    let per_row = (atlas.width / 32).max(1);
                    let (x, y) = ((u32::from(id) % per_row * 32) as f32 + u * 8.0, (atlas.icons_y + u32::from(id) / per_row * 32) as f32 + v * 8.0);
                    let uv = [(x, y + 8.0), (x + 8.0, y + 8.0), (x + 8.0, y), (x, y)];
                    draw.quad(Img::Atlas, Mode::Solid, std::array::from_fn(|i| Vertex::of(q[i], uv[i].0, uv[i].1, color)));
                    continue;
                }
                Shape::Runs(k) => (k, (age * self.kinds[k as usize].pictures.len() as f32) as usize),
                Shape::One(k, n) => (k, n as usize),
            };
            let pictures = &self.kinds[kind as usize].pictures;
            let Some(s) = pictures.get(n.min(pictures.len() - 1)).and_then(|n| atlas.sprites.get(n.as_str())) else { continue };
            let [x, y, w, h] = s.at.map(f32::from);
            let uv = [(x, y + h), (x + w, y + h), (x + w, y), (x, y)];
            draw.quad(Img::Atlas, Mode::Blend, std::array::from_fn(|i| Vertex::of(q[i], uv[i].0, uv[i].1, color)));
        }
    }
}
