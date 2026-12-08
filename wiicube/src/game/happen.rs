//! What Java's client makes of things by itself, for the server leaves the player out of it or only
//! says that something happened: sounds of one's own doing, crumbs, hearts, fireworks, totems.

use horizon_protocol::entity_data::ParticleData;
use horizon_protocol::packets::play;

use super::*;
use crate::entities::{Did, Happened};
use horizon_mobs::MobEvent;
use crate::math::Random;
use crate::particles::gauss;

/// What goes on throwing particles about an entity for a while (TrackingEmitter).
pub struct Emitter {
    id: i32,
    kind: u16,
    left: u32,
    size: [f32; 2],
    at: [f64; 3],
}

/// LevelEventHandler: the events that are a sound, how loud it is, how high in the middle and how far
/// off that.
fn level_sound(kind: i32) -> Option<(&'static str, f32, f32, f32)> {
    let (name, volume) = match kind {
        1000 => ("block.dispenser.dispense", 1.0),
        1001 => return Some(("block.dispenser.fail", 1.0, 1.2, 0.0)),
        1002 => return Some(("block.dispenser.launch", 1.0, 1.2, 0.0)),
        1004 => return Some(("entity.firework_rocket.shoot", 1.0, 1.2, 0.0)),
        1009 => return Some(("block.fire.extinguish", 0.5, 2.6, 0.8)),
        1015 => return Some(("entity.ghast.warn", 10.0, 1.0, 0.2)),
        1016 | 1018 => return Some(("entity.ghast.shoot", if kind == 1016 { 10.0 } else { 2.0 }, 1.0, 0.2)),
        1017 => return Some(("entity.ender_dragon.shoot", 10.0, 1.0, 0.2)),
        1019 => return Some(("entity.zombie.attack_wooden_door", 2.0, 1.0, 0.2)),
        1020 => return Some(("entity.zombie.attack_iron_door", 2.0, 1.0, 0.2)),
        1021 => return Some(("entity.zombie.break_wooden_door", 2.0, 1.0, 0.2)),
        1022 => return Some(("entity.wither.break_block", 2.0, 1.0, 0.2)),
        1024 => return Some(("entity.wither.shoot", 2.0, 1.0, 0.2)),
        1025 => return Some(("entity.bat.takeoff", 0.05, 1.0, 0.2)),
        1026 => return Some(("entity.zombie.infect", 2.0, 1.0, 0.2)),
        1027 => return Some(("entity.zombie_villager.converted", 2.0, 1.0, 0.2)),
        1028 => return Some(("entity.ender_dragon.death", 5.0, 1.0, 0.0)),
        1023 => return Some(("entity.wither.spawn", 1.0, 1.0, 0.0)),
        1029 => ("block.anvil.destroy", 1.0),
        1030 => ("block.anvil.use", 1.0),
        1031 => ("block.anvil.land", 0.3),
        1032 => return Some(("block.portal.travel", 0.25, 1.0, 0.2)),
        1033 => return Some(("block.chorus_flower.grow", 1.0, 1.0, 0.0)),
        1034 => return Some(("block.chorus_flower.death", 1.0, 1.0, 0.0)),
        1035 => return Some(("block.brewing_stand.brew", 1.0, 1.0, 0.0)),
        1038 => return Some(("block.end_portal.spawn", 1.0, 1.0, 0.0)),
        1039 => ("entity.phantom.bite", 0.3),
        1040 => return Some(("entity.zombie.converted_to_drowned", 2.0, 1.0, 0.2)),
        1041 => return Some(("entity.husk.converted_to_zombie", 2.0, 1.0, 0.2)),
        1042 => ("block.grindstone.use", 1.0),
        1043 => ("item.book.page_turn", 1.0),
        1044 => ("block.smithing_table.use", 1.0),
        1045 => ("block.pointed_dripstone.land", 2.0),
        1046 => ("block.pointed_dripstone.drip_lava_into_cauldron", 2.0),
        1047 => ("block.pointed_dripstone.drip_water_into_cauldron", 2.0),
        1048 => return Some(("entity.skeleton.converted_to_stray", 2.0, 1.0, 0.2)),
        1049 => return Some(("block.crafter.craft", 1.0, 1.0, 0.0)),
        1050 => return Some(("block.crafter.fail", 1.0, 1.0, 0.0)),
        1051 => return Some(("entity.wind_charge.throw", 0.5, 0.4, 0.0)),
        1052 => ("block.sulfur_spike.land", 2.0),
        1053 | 1054 => ("entity.splash_potion.break", 1.0),
        1500 => return Some(("block.composter.fill", 1.0, 1.0, 0.0)),
        1501 => return Some(("block.lava.extinguish", 0.5, 2.6, 0.8)),
        1502 => return Some(("block.redstone_torch.burnout", 0.5, 2.6, 0.8)),
        1503 => return Some(("block.end_portal_frame.fill", 1.0, 1.0, 0.0)),
        1505 => return Some(("item.bone_meal.use", 1.0, 1.0, 0.0)),
        3000 => return Some(("block.end_gateway.spawn", 10.0, 0.7, 0.14)),
        3001 => return Some(("entity.ender_dragon.growl", 64.0, 0.95, 0.15)),
        3003 => return Some(("item.honeycomb.wax_on", 1.0, 1.0, 0.0)),
        _ => return None,
    };
    Some((name, volume, 0.95, 0.05))
}

/// Anywhere in a block.
fn within(r: &mut Random, p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + f64::from(r.float()))
}

fn slow(r: &mut Random, much: f64) -> [f64; 3] {
    std::array::from_fn(|_| f64::from(gauss(r)) * much)
}

impl Game {
    /// A voice of the player's own.
    fn voice(&mut self, name: &'static str, volume: f32) {
        let pitch = 1.0 + (self.random.float() - self.random.float()) * 0.2;
        self.cue_named(name, None, volume, pitch);
    }

    /// LivingEntity.handleDamageEvent: one's own cry, which the server leaves to the client.
    pub(super) fn hurt_by(&mut self, kind: i32) {
        // LivingEntity.handleDamageEvent: hurtTime goes back to ten.
        self.hand.hurt_now();
        let what = self.damages.get(kind as usize).map_or("", |n| n.trim_start_matches("minecraft:"));
        self.voice(
            match what {
                "drown" => "entity.player.hurt_drown",
                "in_fire" | "on_fire" | "lava" | "hot_floor" | "campfire" | "fireball" | "unattributed_fireball" => "entity.player.hurt_on_fire",
                "sweet_berry_bush" => "entity.player.hurt_sweet_berry_bush",
                "freeze" => "entity.player.hurt_freeze",
                _ => "entity.player.hurt",
            },
            1.0,
        );
    }

    /// Consumable.emitParticlesAndSounds: a bite.
    pub(super) fn bite(&mut self, item: &Item, crumbs: u32, particles: &mut Particles) {
        let drink = matches!(item.key.as_str(), "potion" | "milk_bucket" | "honey_bottle" | "ominous_bottle");
        if !drink && let Some(p) = &self.player {
            let id = self.in_hand_id(self.using_hand).unwrap_or(0);
            let (eye, yaw, pitch) = (p.eye(1.0), f64::from(p.yaw).to_radians(), f64::from(p.pitch).to_radians());
            // Vec3.xRot and yRot by minus the way one looks.
            let turned = |v: [f64; 3]| {
                let (s, c) = (-pitch).sin_cos();
                let v = [v[0], v[1] * c + v[2] * s, v[2] * c - v[1] * s];
                let (s, c) = (-yaw).sin_cos();
                [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s]
            };
            for _ in 0..crumbs {
                let r = &mut particles.random;
                let mut f = || f64::from(r.float());
                let mut v = turned([(f() - 0.5) * 0.1, f() * 0.1 + 0.1, 0.0]);
                let at = turned([(f() - 0.5) * 0.3, -f() * 0.6 - 0.3, 0.6]);
                v[1] += 0.05;
                particles.bit(std::array::from_fn(|i| eye[i] + at[i]), v, id);
            }
        }
        let name = match item.key.as_str() {
            "honey_bottle" => "item.honey_bottle.drink",
            "potion" | "milk_bucket" | "ominous_bottle" => "entity.generic.drink",
            _ => "entity.generic.eat",
        };
        let r = &mut self.random;
        let (volume, pitch) = if drink { (0.5, 0.9 + r.float() * 0.1) } else { (if r.float() < 0.5 { 0.5 } else { 1.0 }, 1.0 + (r.float() - r.float()) * 0.2) };
        self.cue_named(name, None, volume, pitch);
    }

    fn in_hand_id(&self, hand: i32) -> Option<i32> {
        self.screens.slot(if hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND }).map(|s| s.item)
    }

    /// Doors, gates, levers and the like, and what tools make of blocks: at once, as it will be, for the
    /// server's own sound of it leaves the player out. Whether it was anything.
    pub(super) fn turn(&mut self, hit: &Hit, with: u8, world: &World, blocks: &Blocks) -> bool {
        let [x, y, z] = hit.pos;
        let Some(state) = world.state(x, y, z) else { return false };
        let Some(t) = blocks.turn(state, with) else { return false };
        // HoeItem and ShovelItem: from the side or above, with air over it.
        if with >= 2 && (hit.face == 0 || world.state(x, y + 1, z).is_some_and(|s| s != 0)) {
            return false;
        }
        let mut to = t.to;
        if let Some((faces, turned)) = t.gate
            && let Some(p) = &self.player
        {
            let way = (p.yaw / 90.0 + 0.5).floor().rem_euclid(4.0) as u8;
            if way == (faces + 2) % 4 {
                to = turned;
            }
        }
        self.changes.push((hit.pos, to));
        if t.half != 0
            && let Some(other) = world.state(x, y + t.half, z).and_then(|s| blocks.turn(s, 0))
        {
            self.changes.push(([x, y + t.half, z], other.to));
        }
        let exact = t.volume < 1.0 || with > 0;
        let pitch = if exact { t.pitch } else { 0.9 + self.random.float() * 0.1 };
        self.cue(t.sound, Some(middle(hit.pos)), t.volume, pitch);
        true
    }

    /// What an item does where it points, besides blocks put down: whether the arm swings for it.
    pub(super) fn does(&mut self, key: &str, hand: i32, sneaking: bool, world: &World, blocks: &Blocks, models: &Models) -> bool {
        let tool = if key.ends_with("_axe") { 1 } else if key.ends_with("_hoe") { 2 } else if key.ends_with("_shovel") { 3 } else { 0 };
        let target = self.target;
        if tool > 0 {
            // AxeItem.playerHasBlockingItemUseIntent: a shield in the other hand comes first.
            let shield = hand == 0 && !sneaking && self.in_hand(1).is_some_and(|i| i.key == "shield");
            return !(tool == 1 && shield) && target.is_some_and(|h| self.turn(&h, tool, world, blocks));
        }
        const OUT: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]];
        let next = |h: &Hit| -> [i32; 3] { std::array::from_fn(|k| h.pos[k] + OUT[h.face as usize % 6][k]) };
        let free = |p: [i32; 3]| world.state(p[0], p[1], p[2]).is_some_and(|s| s == 0 || blocks.get(s).replaceable);
        match key {
            "flint_and_steel" => {
                if !target.is_some_and(|h| world.state(h.pos[0], h.pos[1], h.pos[2]).is_some_and(|s| blocks.get(s).answers) || free(next(&h))) {
                    return false;
                }
                let pitch = 0.8 + self.random.float() * 0.4;
                self.cue_named("item.flintandsteel.use", target.map(|h| middle(h.pos)), 1.0, pitch);
                true
            }
            "bucket" | "glass_bottle" => {
                let Some(eye) = self.player.as_ref().map(|p| p.eye(1.0)) else { return false };
                let Some(h) = player::scoop(eye, self.look_vector(), self.reach[0], world, blocks, models) else { return false };
                let Some(state) = world.state(h.pos[0], h.pos[1], h.pos[2]) else { return false };
                let fluid = models.look(state).fluid;
                let bucket = key == "bucket";
                if !fluid.is_some() || !bucket && !fluid.is_water() {
                    return false;
                }
                let name = match (bucket, fluid.is_water()) {
                    (false, _) => "item.bottle.fill",
                    (true, true) => "item.bucket.fill",
                    (true, false) => "item.bucket.fill_lava",
                };
                if bucket && blocks.outline(state, h.pos).is_empty() {
                    self.changes.push((h.pos, 0));
                }
                self.cue_named(name, None, 1.0, 1.0);
                true
            }
            "water_bucket" | "lava_bucket" | "cod_bucket" | "salmon_bucket" | "pufferfish_bucket" | "tropical_fish_bucket" | "axolotl_bucket" | "tadpole_bucket" => {
                let Some(h) = target else { return false };
                if !free(h.pos) && !free(next(&h)) {
                    return false;
                }
                let name = match key {
                    "water_bucket" => "item.bucket.empty",
                    "lava_bucket" => "item.bucket.empty_lava",
                    "axolotl_bucket" => "item.bucket.empty_axolotl",
                    "tadpole_bucket" => "item.bucket.empty_tadpole",
                    _ => "item.bucket.empty_fish",
                };
                self.cue_named(name, Some(middle(h.pos)), 1.0, 1.0);
                true
            }
            _ => swings(key),
        }
    }

    /// ClientPacketListener.handleEntityEvent and the entities' own: hearts, poofs, last cries, what broke,
    /// fireworks and totems.
    pub(super) fn happened(&mut self, e: Happened, particles: &mut Particles) {
        let name = self.types.get(e.kind as usize).map_or(String::new(), |t| t.name.clone());
        let [wide, tall] = e.size.map(f64::from);
        let own = e.id == self.entity_id;
        // Entity.getRandomX, Y and Z.
        let about = |r: &mut Random, up: f64| [e.at[0] + wide * (f64::from(r.float()) * 2.0 - 1.0), e.at[1] + tall * f64::from(r.float()) + up, e.at[2] + wide * (f64::from(r.float()) * 2.0 - 1.0)];
        let several = |particles: &mut Particles, kind: &str, n: usize, up: f64| {
            let kind = particles.kind(kind);
            for _ in 0..n {
                let v = slow(&mut particles.random, 0.02);
                let at = about(&mut particles.random, up);
                particles.spawn(kind, at, v, None);
            }
        };
        match (name.as_str(), e.event) {
            ("snowball" | "egg" | "blue_egg" | "brown_egg", 3) => {
                let item = e.item.or_else(|| self.uses.iter().position(|u| u.key == name).map(|i| i as i32)).unwrap_or(0);
                for _ in 0..8 {
                    let r = &mut particles.random;
                    let v = if name == "snowball" { [0.0; 3] } else { std::array::from_fn(|_| (f64::from(r.float()) - 0.5) * 0.08) };
                    particles.bit(e.at, v, item);
                }
            }
            (_, 3) if own => self.voice("entity.player.death", 1.0),
            (_, 6) => several(particles, "smoke", 7, 0.5),
            (_, 7 | 18) => several(particles, "heart", 7, 0.5),
            ("villager" | "wandering_trader", 12) => several(particles, "heart", 5, 1.0),
            ("villager" | "wandering_trader", 13) => several(particles, "angry_villager", 5, 1.0),
            ("villager" | "wandering_trader", 14) => several(particles, "happy_villager", 5, 1.0),
            ("villager", 42) => several(particles, "splash", 5, 1.0),
            ("dolphin", 38) => several(particles, "happy_villager", 7, 0.2),
            ("witch", 15) => {
                let kind = particles.kind("witch");
                for _ in 0..10 + particles.random.below(20) {
                    let off = slow(&mut particles.random, 0.13);
                    particles.spawn(kind, [e.at[0] + off[0], e.at[1] + tall + 0.5 + off[1], e.at[2] + off[2]], [0.0; 3], None);
                }
            }
            ("zombie_villager", 16) => {
                let (volume, pitch) = (1.0 + self.random.float(), 0.3 + self.random.float() * 0.7);
                self.cue_named("entity.zombie_villager.cure", Some(e.at), volume, pitch);
            }
            ("firework_rocket", 17) => self.firework(e, particles),
            // LivingEntity.makePoofParticles: it died and is gone.
            (_, 60) => {
                let kind = particles.kind("poof");
                for _ in 0..20 {
                    let v = slow(&mut particles.random, 0.02);
                    let at = about(&mut particles.random, 0.0);
                    particles.spawn(kind, std::array::from_fn(|i| at[i] - v[i] * 10.0), v, None);
                }
            }
            (_, 35) => {
                let kind = particles.kind("totem_of_undying");
                self.emitters.push(Emitter { id: e.id, kind, left: 30, size: e.size, at: e.at });
                self.cue_named("item.totem.use", Some(e.at), 1.0, 1.0);
                if own && let Some(item) = self.uses.iter().position(|u| u.key == "totem_of_undying") {
                    let r = &mut self.random;
                    self.activated = Some((item as i32, 40, [r.float() * 2.0 - 1.0, r.float() * 2.0 - 1.0]));
                }
            }
            (_, 46) => {
                // Teleported: a trail of purple.
                let kind = particles.kind("portal");
                for _ in 0..64 {
                    let r = &mut particles.random;
                    let v = std::array::from_fn(|_| (f64::from(r.float()) - 0.5) * 0.2);
                    let at = about(r, 0.0);
                    particles.spawn(kind, at, v, None);
                }
            }
            // LivingEntity.breakItem: main hand, other hand, head, chest, legs, feet.
            (_, 47..=52) => {
                let item = e.worn[[0, 1, 5, 4, 3, 2][usize::from(e.event as u8 - 47)]];
                let pitch = 0.8 + self.random.float() * 0.4;
                self.cue_named("entity.item.break", Some(e.at), 0.8, pitch);
                let item = item.map_or(0, |i| crate::look::item(i));
                for _ in 0..if item > 0 { 5 } else { 0 } {
                    let r = &mut particles.random;
                    let v = [(f64::from(r.float()) - 0.5) * 0.1, f64::from(r.float()) * 0.1 + 0.15, (f64::from(r.float()) - 0.5) * 0.1];
                    particles.bit([e.at[0], e.at[1] + tall * 0.75, e.at[2]], v, item);
                }
            }
            // Struck hard (4), or with an enchantment that counts (5).
            (_, Happened::CRIT | Happened::MAGIC_CRIT) => {
                let kind = particles.kind(if e.event == Happened::CRIT { "crit" } else { "enchanted_hit" });
                self.emitters.push(Emitter { id: e.id, kind, left: 3, size: e.size, at: e.at });
            }
            _ => {}
        }
    }

    /// What mobs' own clients make of them.
    fn did(&mut self, d: Did, world: &World, models: &Models, particles: &mut Particles) {
        let name = self.types.get(d.kind as usize).map_or("", |t| t.name.as_str());
        match d.what {
            MobEvent::Sound(name, volume, pitch) => {
                // Monsters' sounds and friendly ones have their own volumes.
                let source = if self.types.get(d.kind as usize).is_some_and(|t| t.category == 2) { 5 } else { 6 };
                self.cues.push(Cue { what: What::Named(name.into()), at: Some(d.at), volume, pitch, source });
            }
            MobEvent::Particle(kind, at, v) => {
                let kind = particles.kind(kind);
                particles.spawn(kind, at, v, None);
            }
            // Slime.tick: bits of it all round.
            MobEvent::Landed(size) => {
                let bit = match name {
                    "slime" => "slime_ball",
                    "sulfur_cube" => "sulfur",
                    _ => "",
                };
                let item = self.uses.iter().position(|u| u.key == bit);
                let flame = particles.kind("flame");
                for _ in 0..size.clamp(1, 16) * 8 {
                    let r = &mut particles.random;
                    let (way, far) = (f64::from(r.float()) * core::f64::consts::TAU, (f64::from(r.float()) * 0.5 + 0.5) * f64::from(size) * 0.5);
                    let at = [d.at[0] + way.sin() * far, d.at[1], d.at[2] + way.cos() * far];
                    match item {
                        Some(i) => particles.bit(at, [0.0; 3], i as i32),
                        None => particles.spawn(flame, at, [0.0; 3], None),
                    }
                }
            }
            // Warden.clientDiggingParticles.
            MobEvent::Digs => {
                let c = d.at.map(|v| v.floor() as i32);
                let Some(state) = world.state(c[0], c[1] - 1, c[2]).filter(|s| *s != 0) else { return };
                for _ in 0..30 {
                    let r = &mut particles.random;
                    let at = [d.at[0] + f64::from(r.float()) * 1.4 - 0.7, d.at[1], d.at[2] + f64::from(r.float()) * 1.4 - 0.7];
                    particles.underfoot(at, [0.0; 3], state, models);
                }
            }
        }
    }

    /// FireworkParticles.Starter.
    fn firework(&mut self, e: Happened, particles: &mut Particles) {
        if e.bangs.is_empty() {
            let kind = particles.kind("poof");
            for _ in 0..particles.random.below(3) + 2 {
                let r = &mut particles.random;
                let v = [f64::from(gauss(r)) * 0.05, 0.005, f64::from(gauss(r)) * 0.05];
                particles.spawn(kind, e.at, v, None);
            }
            return;
        }
        let far = self.player.as_ref().is_some_and(|p| (0..3).map(|i| (p.pos[i] - e.at[i]).powi(2)).sum::<f64>() >= 256.0);
        let large = e.bangs.len() >= 3 || e.bangs.iter().any(|b| b.shape == 1);
        let name = match (large, far) {
            (true, true) => "entity.firework_rocket.large_blast_far",
            (true, false) => "entity.firework_rocket.large_blast",
            (false, true) => "entity.firework_rocket.blast_far",
            (false, false) => "entity.firework_rocket.blast",
        };
        let pitch = 0.95 + self.random.float() * 0.1;
        self.cues.push(Cue { what: What::Named(name.into()), at: Some(e.at), volume: 20.0, pitch, source: 8 });
        if e.bangs.iter().any(|b| b.twinkle) {
            let name = if far { "entity.firework_rocket.twinkle_far" } else { "entity.firework_rocket.twinkle" };
            self.twinkles.push((e.at, name, 2 * e.bangs.len() as u32 + 14));
        }
        particles.firework(e.at, e.flies, e.bangs);
    }

    /// A tick of what goes on for a while.
    pub(super) fn go_on(&mut self, entities: &Entities, world: &World, models: &Models, particles: &mut Particles) {
        let (mut list, mut did) = (Vec::new(), Vec::new());
        if let Ok(mut around) = entities.lock() {
            list = std::mem::take(&mut around.happened);
            did = std::mem::take(&mut around.did);
            for (at, plays) in self.dances.drain(..) {
                around.music.retain(|p| *p != at);
                if plays {
                    around.music.push(at);
                }
            }
            for e in &mut self.emitters {
                if let Some(there) = around.map.get(&e.id) {
                    e.at = there.at();
                }
            }
        }
        for e in list {
            self.happened(e, particles);
        }
        for d in did {
            self.did(d, world, models, particles);
        }
        self.emitters.retain_mut(|e| {
            for _ in 0..16 {
                let r = &mut particles.random;
                let d: [f64; 3] = std::array::from_fn(|_| f64::from(r.float()) * 2.0 - 1.0);
                if d.iter().map(|v| v * v).sum::<f64>() > 1.0 {
                    continue;
                }
                let [w, h] = e.size.map(f64::from);
                let at = [e.at[0] + w * d[0] / 4.0, e.at[1] + h * (0.5 + d[1] / 4.0), e.at[2] + w * d[2] / 4.0];
                particles.spawn(e.kind, at, [d[0], d[1] + 0.2, d[2]], None);
            }
            e.left -= 1;
            e.left > 0
        });
        let mut heard = Vec::new();
        self.twinkles.retain_mut(|t| {
            t.2 -= 1;
            if t.2 == 0 {
                heard.push((t.0, t.1));
            }
            t.2 > 0
        });
        for (at, name) in heard {
            let pitch = 0.9 + self.random.float() * 0.15;
            self.cues.push(Cue { what: What::Named(name.into()), at: Some(at), volume: 20.0, pitch, source: 8 });
        }
        if let Some(a) = &mut self.activated {
            a.1 -= 1;
            if a.1 <= 0 {
                self.activated = None;
            }
        }
    }

    /// ClientPacketListener.handleGameEvent, besides the weather and the game mode.
    pub fn event(&mut self, event: u8, value: f32) {
        match event {
            0 => {
                let text = self.words.get("block.minecraft.spawn.not_valid").cloned().unwrap_or_default();
                self.overlay.say(text);
            }
            // Out of the End the first time (ServerPlayer.showEndCredits): the poem and the credits; the
            // server waits to be asked to respawn.
            4 => {
                self.book = None;
                self.credits = Some(crate::credits::Credits::new(true));
            }
            6 => self.cue_named("entity.arrow.hit_player", None, 0.18, 0.45),
            9 => self.cue_named("entity.puffer_fish.sting", None, 1.0, 1.0),
            10 if value as i32 == 1 => self.cue_named("entity.elder_guardian.curse", None, 1.0, 1.0),
            11 => self.overlay.asks = value == 0.0,
            _ => {}
        }
    }

    /// LevelEventHandler.levelEvent.
    pub(super) fn level_event(&mut self, p: &play::LevelEvent, world_blocks: (&Blocks, &Models), particles: &mut Particles) {
        let (blocks, models) = world_blocks;
        if let Some((name, volume, pitch, off)) = level_sound(p.kind) {
            let name = if p.kind == 1500 && p.data == 1 { "block.composter.fill_success" } else { name };
            let pitch = pitch + (self.random.float() - self.random.float()) * off;
            // What the whole world hears, and one's own way through a portal, come from nowhere.
            let at = (!matches!(p.kind, 1023 | 1028 | 1032 | 1038)).then(|| middle(p.pos));
            self.cue_named(name, at, volume, pitch);
        }
        let mid = middle(p.pos);
        let corner = p.pos.map(f64::from);
        let r = |particles: &mut Particles| f64::from(particles.random.float());
        // ParticleUtils.spawnParticlesOnBlockFaces.
        let faces = |particles: &mut Particles, kind: &str, least: i32, most: i32| {
            let kind = particles.kind(kind);
            for face in 0..6 {
                for _ in 0..least + particles.random.below(most - least + 1) {
                    let r = &mut particles.random;
                    let mut at: [f64; 3] = std::array::from_fn(|i| mid[i] + f64::from(r.float()) - 0.5);
                    at[face / 2] = mid[face / 2] + if face % 2 == 0 { 0.55 } else { -0.55 };
                    let v = std::array::from_fn(|_| f64::from(r.float()) * 2.0 - 1.0);
                    particles.spawn(kind, at, v, None);
                }
            }
        };
        match p.kind {
            // A block broken by somebody else.
            2001 => {
                particles.destroy(p.pos, p.data as u16, models, blocks);
                if let Some(s) = blocks.sounds.get(blocks.get(p.data as u16).sound as usize).copied() {
                    self.cue(s.breaking, Some(mid), (s.volume + 1.0) / 2.0, s.pitch * 0.8);
                }
            }
            2014 => particles.destroy(p.pos, p.data as u16, models, blocks),
            1010 => {
                let song = self.songs.get(p.data as usize).map(|s| s.trim_start_matches("minecraft:").to_string());
                if let Some(song) = song {
                    let title = self.words.get(&format!("jukebox_song.minecraft.{song}")).cloned().unwrap_or_else(|| song.clone());
                    self.overlay.say_song(format!("Now Playing: {title}"));
                    self.discs.push((p.pos, Some(format!("music_disc.{song}"))));
                    self.dances.push((p.pos, true));
                }
            }
            1011 => {
                self.discs.push((p.pos, None));
                self.dances.push((p.pos, false));
            }
            1500 => {
                let kind = particles.kind("composter");
                for _ in 0..10 {
                    let v = slow(&mut particles.random, 0.02);
                    let at = [corner[0] + 0.15 + 0.7 * r(particles), corner[1] + 0.2 + 0.8 * r(particles), corner[2] + 0.15 + 0.7 * r(particles)];
                    particles.spawn(kind, at, v, None);
                }
            }
            1501 | 2009 => {
                let kind = particles.kind(if p.kind == 1501 { "large_smoke" } else { "cloud" });
                for _ in 0..8 {
                    let at = [corner[0] + r(particles), corner[1] + 1.2, corner[2] + r(particles)];
                    particles.spawn(kind, at, [0.0; 3], None);
                }
            }
            1502 | 1503 => {
                let kind = particles.kind("smoke");
                for _ in 0..if p.kind == 1502 { 5 } else { 16 } {
                    let (low, wide) = if p.kind == 1502 { (0.2, 0.6) } else { (5.0 / 16.0, 6.0 / 16.0) };
                    let y = if p.kind == 1502 { 0.2 + 0.6 * r(particles) } else { 0.8125 };
                    let at = [corner[0] + low + wide * r(particles), corner[1] + y, corner[2] + low + wide * r(particles)];
                    particles.spawn(kind, at, [0.0; 3], None);
                }
            }
            // Bone meal, a bee's help, a turtle's egg.
            1505 | 2005 | 2011 | 2012 => {
                let kind = particles.kind("happy_villager");
                for _ in 0..if p.data > 0 { p.data.min(45) } else { 15 } {
                    let at = within(&mut particles.random, p.pos);
                    let v = slow(&mut particles.random, 0.02);
                    particles.spawn(kind, at, v, None);
                }
            }
            // A dispenser's puff, by the way it faces (down, up, north, south, west, east).
            2000 | 2010 => {
                let way = [[0.0, -1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]][p.data.rem_euclid(6) as usize];
                let kind = particles.kind(if p.kind == 2000 { "smoke" } else { "white_smoke" });
                for _ in 0..10 {
                    let speed = r(particles) * 0.2 + 0.01;
                    let at = std::array::from_fn(|i| mid[i] + way[i] * 0.6 + (r(particles) - 0.5) * 0.3 * f64::from(u8::from(way[i] == 0.0)));
                    let off = slow(&mut particles.random, 0.01);
                    particles.spawn(kind, at, std::array::from_fn(|i| way[i] * speed + off[i]), None);
                }
            }
            // A potion's splash, in its colour.
            2002 | 2007 => {
                let item = self.uses.iter().position(|u| u.key == "splash_potion").unwrap_or(0) as i32;
                let at = [mid[0], corner[1], mid[2]];
                for _ in 0..8 {
                    let g = slow(&mut particles.random, 0.15);
                    let v = [g[0], r(particles) * 0.2, g[2]];
                    particles.bit(at, v, item);
                }
                let tint = [16, 8, 0].map(|s| (p.data >> s & 255) as f32 / 255.0);
                let kind = particles.kind(if p.kind == 2002 { "effect" } else { "instant_effect" });
                for _ in 0..100 {
                    let (far, way) = (r(particles) * 4.0, r(particles) * core::f64::consts::TAU);
                    let v = [way.cos() * far, 0.01 + r(particles) * 0.5, way.sin() * far];
                    particles.spawn_fast(kind, [at[0] + v[0] * 0.1, at[1] + 0.3, at[2] + v[2] * 0.1], v, far, tint);
                }
            }
            // An eye of ender breaks.
            2003 => {
                let item = self.uses.iter().position(|u| u.key == "ender_eye").unwrap_or(0) as i32;
                for _ in 0..8 {
                    let g = slow(&mut particles.random, 0.15);
                    let v = [g[0], r(particles) * 0.2, g[2]];
                    particles.bit([mid[0], corner[1], mid[2]], v, item);
                }
                let kind = particles.kind("portal");
                for i in 0..40 {
                    let way = f64::from(i) * core::f64::consts::PI / 20.0;
                    let at = [mid[0] + way.cos() * 5.0, corner[1] - 0.4, mid[2] + way.sin() * 5.0];
                    particles.spawn(kind, at, [way.cos() * -5.0, 0.0, way.sin() * -5.0], None);
                    particles.spawn(kind, at, [way.cos() * -7.0, 0.0, way.sin() * -7.0], None);
                }
            }
            // A spawner at work.
            2004 => {
                let kinds = [particles.kind("smoke"), particles.kind("flame")];
                for _ in 0..20 {
                    let at = std::array::from_fn(|i| mid[i] + (r(particles) - 0.5) * 2.0);
                    for k in kinds {
                        particles.spawn(k, at, [0.0; 3], None);
                    }
                }
            }
            2006 => {
                let kind = particles.kind("dragon_breath");
                for _ in 0..200 {
                    let (far, way) = (r(particles) * 4.0, r(particles) * core::f64::consts::TAU);
                    let v = [way.cos() * far, 0.01 + r(particles) * 0.5, way.sin() * far];
                    particles.spawn(kind, [corner[0] + v[0] * 0.1, corner[1] + 0.3, corner[2] + v[2] * 0.1], v.map(|v| v * 0.1), Some([0.85, 0.2, 0.95]));
                }
                if p.data == 1 {
                    self.cue_named("entity.dragon_fireball.explode", Some(mid), 1.0, 0.95);
                }
            }
            2008 | 3000 => {
                let kind = particles.kind("explosion");
                for _ in 0..if p.kind == 2008 { 1 } else { 12 } {
                    let at = std::array::from_fn(|i| mid[i] + if p.kind == 2008 { 0.0 } else { (r(particles) - 0.5) * 8.0 });
                    particles.spawn(kind, at, [0.0; 3], None);
                }
            }
            3002 => faces(particles, "electric_spark", 3, 5),
            3003 => faces(particles, "wax_on", 3, 5),
            3004 => faces(particles, "wax_off", 3, 5),
            3005 => faces(particles, "scrape", 3, 5),
            _ => {}
        }
    }

    /// Crumbs and puffs the server sends.
    pub(super) fn level_particles(&mut self, p: &play::LevelParticles, models: &Models, particles: &mut Particles) {
        let rgb = |c: i32| [16, 8, 0].map(|s| (c >> s & 255) as f32 / 255.0);
        let tint = match p.particle.data {
            Some(ParticleData::Color(c) | ParticleData::ColorScale(c, _)) => Some(rgb(c)),
            Some(ParticleData::State(state)) => {
                for _ in 0..p.count.clamp(1, 100) {
                    let r = &mut particles.random;
                    let at = [0, 1, 2].map(|i| p.pos[i] + f64::from((r.float() - 0.5) * 2.0 * p.dist[i]));
                    particles.underfoot(at, [0.0, 0.1, 0.0], state as u16, models);
                }
                return;
            }
            _ => None,
        };
        particles.from_server(p, tint);
    }

    /// ItemCooldowns: how much is left, 1 to 0, of what a stack has to wait.
    pub(super) fn waits(&self, s: &horizon_protocol::item::Stack) -> f32 {
        if self.cooldowns.is_empty() {
            return 0.0;
        }
        let group = s.use_cooldown().and_then(|c| c.1).unwrap_or_else(|| self.uses.get(s.item as usize).map_or(String::new(), |u| format!("minecraft:{}", u.key)));
        self.cooldowns.get(&group).map_or(0.0, |(from, to)| (to.saturating_sub(self.now) as f32 / (to - from).max(1) as f32).min(1.0))
    }
}
