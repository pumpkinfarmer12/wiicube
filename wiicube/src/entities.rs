//! The entities around the player: where the server says they are, what it says about them, their ticks,
//! and drawing them. The vertices are worked out here every frame, in world space with the light
//! where the entity is, so each kind of image is one draw.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use glam::DVec3;
use horizon_mobs::{Mob, MobEvent, Species, mob, sync};
use horizon_protocol::entity_data::Value;
use horizon_protocol::item::{Component, Stack, component};
use horizon_protocol::packets::play;

use crate::beasts::{self, Dragon, Ride};
use crate::draw::{Draw, Img, Mode, Phase, Vertex};
use crate::look;
use crate::math::{Frustum, Mat4, Place};
use crate::mobs::{Mobs, Subject, Things, block};
use crate::pack::{EntityType, Interface, Item, Kind, Models, Odd, Stands};
use crate::screen::{Figure, Shown as Placed};
use crate::skins::Skin;
use crate::sky::Air;
use crate::text::{Words, rich};
use crate::things::{self, Moving, Where};
use crate::tome::Tome;
use crate::vehicle::{Beast, Kind as Reins};
use crate::world::{Grid, World};

/// What somebody sits on, and which of how many that do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seat {
    pub on: i32,
    /// 0 is in front.
    pub n: usize,
    of: usize,
}

/// An entity the server told us about. It moves from where it was drawn to where the server says
/// over three ticks, as in Minecraft.
#[derive(Clone, Debug)]
pub struct Entity {
    pub kind: i32,
    pub uuid: u128,
    from: [f64; 3],
    to: [f64; 3],
    moved: Instant,
    /// Where it was last tick.
    last: [f64; 3],
    /// Degrees: the way the server has it face, and up or down.
    yaw: f32,
    pitch: f32,
    /// Those as they are drawn, last tick and now, and in how many ticks they get there.
    ways: [[f32; 2]; 2],
    steps: i32,
    invisible: bool,
    sneaking: bool,
    /// A size, a worth, a block: the one number some things are about.
    number: i32,
    /// Its variant, second and third numbers and colour (see [`EntityType::slots`]).
    pub look: [i32; 4],
    skin: Option<Skin>,
    /// A name of its own, and whether it always shows.
    pub name: Option<String>,
    name_shows: bool,
    rides: Option<Seat>,
    /// The player steers it: it is where the player says.
    steered: bool,
    /// The stick was just used, for that many ticks; a strider shivers; a happy ghast holds still.
    boost: Option<i32>,
    shivers: bool,
    still: bool,
    /// What only some kinds have.
    more: Option<Box<More>>,
    pub mob: Option<Box<Mob>>,
    pub dragon: Option<Box<Dragon>>,
    pub ride: Option<Ride>,
    /// Ticks an evoker's fangs have left, once they bite.
    pub fangs: Option<i32>,
    /// What AddEntity said about it: a falling block's state, for one.
    data: i32,
    /// Held right and left, then worn on the feet, legs, chest, head and body, and a saddle
    /// (see [`look::of`]).
    worn: [Option<i32>; 8],
    burning: bool,
    /// Ticks in powder snow; 140 is frozen through.
    frozen: i32,
    /// Pose: 0 standing, 1 gliding, 2 sleeping, 3 swimming, 4 spinning, 5 crouching; and the bed, or where a
    /// crystal's beam goes.
    pose: i32,
    pub bed: Option<[i32; 3]>,
    /// The arrows and stingers in it, and the parrots on its shoulders.
    stuck: [i32; 2],
    parrots: [i32; 2],
    /// Who holds it on a lead.
    leash: Option<i32>,
    /// The crystal that heals it.
    pub crystal: Option<[f32; 3]>,
    /// An arrow shivers where it hit, and a trident shines.
    pub shakes: i32,
    pub glints: bool,
    /// The item it is, if it lies on the ground.
    item: Option<i32>,
    /// The map it shows.
    map: Option<i32>,
    /// A rocket's bursts.
    bangs: Vec<horizon_protocol::item::FireworkExplosion>,
    hurt: Option<Instant>,
    born: Instant,
    pub ticks: i32,
}

/// Displays, armour stands, frames and paintings.
#[derive(Clone, Debug)]
pub struct More {
    /// An armour stand's: small 1, arms 4, no base 8, marker 16; or a text's.
    flags: u8,
    /// An armour stand's head, body, left arm, right arm, left leg and right leg, in degrees.
    parts: [[f32; 3]; 6],
    /// Where a frame or painting hangs, and how its item is turned.
    side: i32,
    turn: i32,
    /// A display's: how long a change takes, when it began, and from where to where.
    takes: i32,
    since: Instant,
    from: Shown,
    to: Shown,
    billboard: i8,
    bright: i32,
    reach: f32,
    text: String,
    wide: i32,
    back: i32,
    opacity: i8,
}

/// Display's move, turn, stretch, turn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    moved: [f32; 3],
    left: [f32; 4],
    scale: [f32; 3],
    right: [f32; 4],
}

const PLAINLY: Shown = Shown { moved: [0.0; 3], left: [0.0, 0.0, 0.0, 1.0], scale: [1.0; 3], right: [0.0, 0.0, 0.0, 1.0] };

impl Shown {
    fn between(&self, o: &Shown, t: f32) -> Shown {
        fn mix<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
        }
        // Turns the short way round.
        let turn = |a: [f32; 4], b: [f32; 4]| {
            let near = (0..4).map(|i| a[i] * b[i]).sum::<f32>();
            let q = mix(a, if near < 0.0 { b.map(|v| -v) } else { b }, t);
            let long = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.0e-6);
            q.map(|v| v / long)
        };
        Shown { moved: mix(self.moved, o.moved, t), left: turn(self.left, o.left), scale: mix(self.scale, o.scale, t), right: turn(self.right, o.right) }
    }

    fn place(&self) -> Place {
        let [x, y, z] = self.moved;
        let [a, b, c] = self.scale;
        Place::all(&[Place::moved(x, y, z), Place::quat(self.left), Place::scaled(a, b, c), Place::quat(self.right)])
    }
}

impl Default for More {
    fn default() -> More {
        // ArmorStand's own pose.
        let parts = [[0.0; 3], [0.0; 3], [-10.0, 0.0, -10.0], [-15.0, 0.0, 10.0], [-1.0, 0.0, -1.0], [1.0, 0.0, 1.0]];
        More {
            flags: 0,
            parts,
            side: 3,
            turn: 0,
            takes: 0,
            since: Instant::now(),
            from: PLAINLY,
            to: PLAINLY,
            billboard: 0,
            bright: -1,
            reach: 1.0,
            text: String::new(),
            wide: 200,
            back: 0x4000_0000,
            opacity: -1,
        }
    }
}

/// How long a move takes: three ticks.
const MOVE_TIME: f64 = 0.15;

/// A value, as far as the mobs' own code has it.
fn plain(v: &Value) -> Option<horizon_mobs::data::Value> {
    use horizon_mobs::data::Value as V;
    Some(match v {
        Value::Byte(v) => V::Byte(*v),
        Value::Int(v) | Value::Id(v) => V::Int(*v),
        Value::Long(v) => V::Long(*v),
        Value::Float(v) => V::Float(*v),
        Value::Bool(v) => V::Bool(*v),
        _ => return None,
    })
}

impl Entity {
    fn new(p: &play::AddEntity, ty: Option<&EntityType>) -> Entity {
        let (now, turn) = (Instant::now(), |v: i8| f32::from(v) * 360.0 / 256.0);
        let name = ty.map_or("", |t| t.name.as_str());
        let has_more = name.ends_with("_display") || matches!(name, "armor_stand" | "painting" | "item_frame" | "glow_item_frame");
        let start = ty.map_or([0; 4], |t| t.start);
        let stands = ty.map_or(Stands::Still, |t| t.stands);
        let (yaw, pitch) = (turn(p.yaw), turn(p.pitch));
        Entity {
            kind: p.kind,
            uuid: p.uuid,
            from: p.position,
            to: p.position,
            moved: now,
            last: p.position,
            yaw,
            pitch,
            ways: [[yaw, pitch]; 2],
            steps: 0,
            invisible: false,
            sneaking: false,
            number: 0,
            look: if stands == Stands::Thrown { [0; 4] } else { start.map(i32::from) },
            skin: None,
            name: None,
            name_shows: false,
            rides: None,
            steered: false,
            boost: None,
            shivers: false,
            still: false,
            more: has_more.then(|| Box::new(More { side: p.data, ..More::default() })),
            mob: ty.and_then(|t| Mob::new(p.id, &t.name, [t.width, t.height], p.position, yaw, turn(p.head_yaw), pitch)).map(Box::new),
            dragon: (stands == Stands::Dragon).then(|| Box::new(Dragon::new(p.position[1], yaw))),
            ride: matches!(stands, Stands::Boat | Stands::Minecart).then(Ride::default),
            fangs: None,
            data: p.data,
            worn: [None; 8],
            burning: false,
            frozen: 0,
            pose: 0,
            bed: None,
            stuck: [0; 2],
            parrots: [0; 2],
            leash: None,
            crystal: None,
            shakes: 0,
            glints: false,
            item: (stands == Stands::Thrown).then(|| i32::from(u16::from_be_bytes([start[0], start[1]]))),
            map: None,
            bangs: Vec::new(),
            hurt: None,
            born: now,
            ticks: 0,
        }
    }

    /// Data about how it looks, by what the pack says its slot is.
    fn say(&mut self, what: u8, value: &Value, orders: &HashMap<String, Vec<u8>>, registries: &[crate::pack::Registry]) {
        match (what, value) {
            (1, Value::Byte(v)) => self.look[0] = i32::from(*v as u8),
            (1, Value::Int(v) | Value::Id(v)) => self.look[0] = *v,
            (1, Value::Bool(v)) => self.look[0] = i32::from(*v),
            (3, Value::Int(v) | Value::Id(v)) => self.look[3] = *v & 15,
            (5, Value::Byte(v)) => self.look[3] = i32::from(v & 15),
            (6, Value::Int(v)) => (self.look[0], self.look[1]) = (v & 255, v >> 8 & 255),
            // Type, job and level.
            (7, Value::Ids(v)) if v.len() == 3 => (self.look[0], self.look[1], self.look[2]) = (v[0], v[1], v[2].clamp(1, 5) - 1),
            // TropicalFish: size, pattern, its colour and the pattern's.
            (8, Value::Int(v)) => self.look = [(v & 1) * 6 + (v >> 8 & 255).min(5), v >> 16 & 15, v >> 24 & 15, 0],
            (9, Value::Int(v)) => self.number = *v,
            (11, Value::Byte(v)) => self.look[1] = i32::from(*v),
            // An arrow's potion.
            (13, Value::Int(v)) => self.look[0] = i32::from(*v > 0),
            (0x20.., Value::Id(v)) => {
                // Numbers in the server's order; a holder's are one more.
                let order = registries.get(usize::from(what - 0x20)).and_then(|r| orders.get(&r.name));
                self.look[0] = order.and_then(|o| o.get(*v as usize)).map_or(0, |v| i32::from(*v));
            }
            _ => {}
        }
    }

    /// What boats and minecarts, crystals and the like have.
    fn say_thing(&mut self, ty: &EntityType, slot: u8, value: &Value) {
        if let Some(r) = &mut self.ride {
            let cart = ty.stands == Stands::Minecart;
            match (slot, value) {
                (8, Value::Int(v)) => r.hurt = *v,
                (9, Value::Int(v)) => r.way = *v,
                (10, Value::Float(v)) => r.damage = *v,
                (11, Value::Bool(v)) if !cart => r.rows[0] = *v,
                (12, Value::Bool(v)) if !cart => r.rows[1] = *v,
                (13, Value::Int(v)) if !cart => r.bubbles = *v,
                (11, Value::Id(v) | Value::Int(v)) if cart => r.block = *v,
                (12, Value::Int(v)) if cart => r.lift = (*v != 6 || r.block > 0).then_some(*v),
                _ => {}
            }
            return;
        }
        match (ty.stands, slot, value) {
            (Stands::Crystal, 8, Value::OptPos(to)) => self.bed = *to,
            (Stands::Crystal, 9, Value::Bool(base)) => self.look[1] = i32::from(!base),
            (Stands::Dragon, 9, Value::Float(health)) => {
                if let Some(d) = &mut self.dragon {
                    d.health = *health;
                }
            }
            (Stands::Dragon, 16, Value::Int(phase)) => {
                if let Some(d) = &mut self.dragon {
                    d.say(*phase);
                }
            }
            (Stands::Arrow, 10, Value::Bool(true)) => self.shakes = 7,
            (Stands::Arrow, 12, Value::Bool(v)) if ty.name == "trident" => self.glints = *v,
            _ => {}
        }
    }

    /// Displays, armour stands, frames, paintings.
    fn say_more(&mut self, name: &str, slot: u8, value: &Value, words: &Words) {
        let Some(m) = &mut self.more else { return };
        if name.ends_with("_display") {
            let change = |m: &mut More, f: &dyn Fn(&mut Shown)| {
                let mut to = m.to;
                f(&mut to);
                if to != m.to {
                    if m.since.elapsed().as_millis() > 0 {
                        (m.from, m.since) = (m.now(), Instant::now());
                    }
                    m.to = to;
                }
            };
            match (slot, value) {
                (9, Value::Int(v)) => m.takes = *v,
                (11, Value::Floats(v)) if v.len() == 3 => change(m, &|s| s.moved = [v[0], v[1], v[2]]),
                (12, Value::Floats(v)) if v.len() == 3 => change(m, &|s| s.scale = [v[0], v[1], v[2]]),
                (13, Value::Floats(v)) if v.len() == 4 => change(m, &|s| s.left = [v[0], v[1], v[2], v[3]]),
                (14, Value::Floats(v)) if v.len() == 4 => change(m, &|s| s.right = [v[0], v[1], v[2], v[3]]),
                (15, Value::Byte(v)) => m.billboard = *v,
                (16, Value::Int(v)) => m.bright = *v,
                (17, Value::Float(v)) => m.reach = *v,
                (23, Value::Text(t)) => m.text = rich(t, words),
                (23, Value::Id(v)) => self.number = *v,
                (23, Value::Item(stack)) => self.item = stack.as_ref().map(marked),
                (24, Value::Int(v)) => m.wide = *v,
                (24, Value::Byte(v)) => m.turn = i32::from(*v),
                (25, Value::Int(v)) => m.back = *v,
                (26, Value::Byte(v)) => m.opacity = *v,
                (27, Value::Byte(v)) => m.flags = *v as u8,
                _ => {}
            }
            return;
        }
        match (name, slot, value) {
            ("armor_stand", 15, Value::Byte(v)) => m.flags = *v as u8,
            ("armor_stand", 16..=21, Value::Floats(v)) if v.len() == 3 => m.parts[usize::from(slot - 16)] = [v[0], v[1], v[2]],
            ("armor_stand", ..) => {}
            (_, 8, Value::Id(v)) => m.side = *v,
            ("painting", 9, Value::Id(v)) => self.number = *v - 1,
            (_, 9, Value::Item(stack)) => (self.item, self.map) = (stack.as_ref().map(marked), stack.as_ref().and_then(map_of)),
            (_, 10, Value::Int(v)) => m.turn = *v & 7,
            _ => {}
        }
    }

    /// Where it is drawn now.
    pub fn at(&self) -> [f64; 3] {
        let takes = if self.steered { 0.05 } else { MOVE_TIME };
        let t = (self.moved.elapsed().as_secs_f64() / takes).min(1.0);
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
    }

    fn go(&mut self, to: [f64; 3]) {
        self.from = self.at();
        self.to = to;
        self.moved = Instant::now();
    }

    fn turn(&mut self, yaw: f32, pitch: f32) {
        (self.yaw, self.pitch, self.steps) = (yaw, pitch, 3);
        if let Some(m) = &mut self.mob {
            m.look(yaw, pitch);
        }
    }

    /// Its yaw and pitch as they are drawn, if it isn't a mob.
    pub fn way(&self, partial: f32) -> [f32; 2] {
        let [a, b] = self.ways;
        [a[0] + horizon_mobs::wrap(b[0] - a[0]) * partial, a[1] + (b[1] - a[1]) * partial]
    }

    /// The player steers it here, with these oars.
    pub fn steer(&mut self, from: [f64; 3], to: [f64; 3], yaw: f32, rows: [bool; 2]) {
        (self.steered, self.from, self.to, self.moved) = (true, from, to, Instant::now());
        self.turn(yaw, self.pitch);
        self.steps = 1;
        if let Some(r) = &mut self.ride {
            r.rows = rows;
        }
    }

    /// An armour stand nobody can touch.
    pub fn marker(&self) -> bool {
        self.more.as_ref().is_some_and(|m| m.flags & 16 != 0)
    }

    /// Something is in the frame.
    pub fn shows_item(&self) -> bool {
        self.item.is_some()
    }

    /// What it sits on.
    pub fn seat(&self) -> Option<Seat> {
        self.rides
    }

    pub fn saddled(&self) -> bool {
        self.worn[7].is_some()
    }

    /// Who sits on it in front holds the reins: as what, if it lets them. `sticks`: a carrot and a
    /// fungus are in somebody's hands.
    pub fn steers_as(&self, ty: &EntityType, sticks: [bool; 2]) -> Option<Reins> {
        let (saddled, grown) = (self.saddled(), self.mob.as_ref().is_none_or(|m| !m.is_baby()));
        match ty.name.as_str() {
            n if n.ends_with("_boat") || n.ends_with("_raft") => Some(Reins::Boat),
            "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" | "llama" | "trader_llama" if saddled => Some(Reins::Horse),
            "camel" | "camel_husk" if saddled => Some(Reins::Camel),
            "pig" if saddled && sticks[0] => Some(Reins::Pig),
            "strider" if saddled && sticks[1] => Some(Reins::Strider),
            "nautilus" | "zombie_nautilus" if saddled => Some(Reins::Nautilus),
            "happy_ghast" if self.worn[6].is_some() && !self.still && grown => Some(Reins::Ghast),
            _ => None,
        }
    }

    /// What steering it needs to know, besides its attributes.
    pub fn beast(&mut self, time: i64, forward: bool) -> Beast {
        if let Some(m) = self.mob.as_mut().filter(|m| forward && matches!(m.species(), Species::Camel | Species::CamelHusk)) {
            horizon_mobs::camel::stand_up(m, time);
        }
        let refuses = self.mob.as_ref().is_some_and(|m| matches!(m.species(), Species::Camel | Species::CamelHusk) && horizon_mobs::camel::refuses(m, time));
        Beast { refuses, cold: self.shivers, boost: self.boost.take(), ..Beast::default() }
    }

    /// How healthy it is, out of what, if it lives.
    pub fn health(&self) -> Option<(f32, f32)> {
        self.mob.as_ref().map(|m| (m.health, m.max_health))
    }

    /// Where it is and which way it looks.
    pub fn stands(&self) -> ([f64; 3], f32) {
        (self.to, self.yaw)
    }

    pub fn let_go(&mut self) {
        self.steered = false;
    }

    pub fn hurting(&self) -> bool {
        self.hurt.is_some_and(|t| t.elapsed().as_millis() < 500)
    }

    /// How wide and tall it is.
    pub fn size(&self, ty: &EntityType) -> [f32; 2] {
        match &self.mob {
            Some(m) => [m.width * m.model_scale() * if m.is_baby() { 0.5 } else { 1.0 } * self.swelling(), m.height() * self.swelling()],
            None => {
                let k = match &self.more {
                    Some(m) if ty.name == "armor_stand" && m.flags & 16 != 0 => 0.0,
                    Some(m) if ty.name == "armor_stand" && m.flags & 1 != 0 => 0.5,
                    _ => 1.0,
                };
                [ty.width * k, ty.height * k]
            }
        }
    }

    /// Slimes are as big as they say.
    fn swelling(&self) -> f32 {
        match &self.mob {
            Some(m) if matches!(m.species(), Species::Slime | Species::MagmaCube) => m.extra.size.max(1) as f32,
            _ => 1.0,
        }
    }

    fn eye(&self, ty: &EntityType) -> f64 {
        f64::from(self.size(ty)[1] * if ty.category == 3 { 0.9 } else { 0.85 })
    }

    /// How it looks, for drawing: from what it wears and is.
    fn dress(&mut self, slot: usize, stack: Option<Stack>, items: &[Item]) {
        self.worn[slot] = stack.as_ref().map(look::of);
        self.hold(slot, items);
    }

    /// Tells its mob what it has there.
    fn hold(&mut self, slot: usize, items: &[Item]) {
        let Some(m) = &mut self.mob else { return };
        let id = self.worn[slot];
        let held = id.and_then(|i| items.get(look::item(i) as usize)).map(|i| mob::held(&i.key));
        match slot {
            0 | 1 => {
                m.extra.hands[slot] = held;
                m.extra.charged = self.worn[..2].iter().flatten().any(|i| look::get(*i).is_some_and(|l| l.charged > 0));
            }
            6 => m.extra.body = held,
            _ => {}
        }
    }

    /// A game tick of a client. `sits` is where it sits, if it does, and the body it sits on.
    #[allow(clippy::too_many_arguments)]
    fn tick(&mut self, ty: &EntityType, sits: Option<([f64; 3], Option<(f32, f32)>)>, ridden: bool, targets: [Option<[f64; 3]>; 3], own: Option<[f32; 3]>, party: bool, now: &Now, did: &mut Vec<MobEvent>) {
        self.ticks += 1;
        let at = sits.map_or_else(|| self.at(), |s| s.0);
        let moved: [f64; 3] = std::array::from_fn(|i| at[i] - self.last[i]);
        self.last = at;
        self.ways[0] = self.ways[1];
        if self.steps > 0 {
            let k = 1.0 / self.steps as f32;
            self.ways[1][0] += horizon_mobs::wrap(self.yaw - self.ways[1][0]) * k;
            self.ways[1][1] += (self.pitch - self.ways[1][1]) * k;
            self.steps -= 1;
        }
        self.shakes -= i32::from(self.shakes > 0);
        if let Some(r) = &mut self.ride {
            r.tick(now.time);
        }
        if let Some(d) = &mut self.dragon {
            d.tick(at, moved, self.ways[1][0], &mut horizon_mobs::mob::Random::new(self.ticks.wrapping_mul(7919)), did);
        }
        if let Some(f) = &mut self.fangs {
            *f -= 1;
            if *f == 14 {
                for _ in 0..12 {
                    let mut r = horizon_mobs::mob::Random::new(did.len() as i32 * 31 + self.ticks);
                    let mut f = |a: f64, b: f64| a + f64::from(r.next_float()) * b;
                    let from = [at[0] + f(-1.0, 2.0) * f64::from(ty.width) * 0.5, at[1] + 0.05 + f(0.0, 1.0), at[2] + f(-1.0, 2.0) * f64::from(ty.width) * 0.5];
                    let v = [f(-0.3, 0.6), 0.3 + f(0.0, 0.3), f(-0.3, 0.6)];
                    did.push(MobEvent::Particle("crit", from, v));
                }
            }
        }
        let hurting = self.hurting();
        let Some(m) = &mut self.mob else { return };
        m.hurt = hurting;
        let e = &mut m.extra;
        (e.passenger, e.mount, e.ridden, e.leashed, e.party) = (self.rides.is_some(), self.rides.map(|r| r.on), ridden, self.leash.is_some(), party);
        e.targets = targets;
        e.bed = self.bed.filter(|_| self.pose == 2).map_or(0, |b| match world_state(now, b) {
            Some(Odd::Bed(way) | Odd::Straw(way)) => [2, 3, 1, 4][way as usize & 3],
            _ => 0,
        });
        let cell = at.map(|v| v.floor() as i32);
        let wet = |y: i32| now.world.state(cell[0], y, cell[2]).map(|s| now.models.look(s).fluid).filter(|f| f.is_water());
        let in_water = wet(cell[1]).is_some_and(|f| at[1] - f64::from(cell[1]) < f64::from(f.height())) || m.height > 1.0 && wet(cell[1] + 1).is_some();
        let rain = now.rain > 0.2 && now.world.light_at(cell[0], cell[1] + 1, cell[2]).is_some_and(|l| l.0 == 15);
        let around = mob::Around { position: DVec3::from_array(at), in_water, rain, game_time: now.time, vehicle: sits.and_then(|s| s.1), own, nether: now.nether, thunder: now.thunder > 0.9 };
        m.tick(&around, did);
        if matches!(m.species(), Species::Guardian | Species::ElderGuardian) {
            horizon_mobs::guardian::look_at(m, targets[0].unwrap_or(now.eye.map(f64::from)));
        }
    }
}

fn world_state(now: &Now, b: [i32; 3]) -> Option<Odd> {
    Some(now.blocks.get(now.world.state(b[0], b[1], b[2])?).odd)
}

impl More {
    /// A display's change so far.
    fn now(&self) -> Shown {
        let t = if self.takes <= 0 { 1.0 } else { (self.since.elapsed().as_secs_f32() * 20.0 / self.takes as f32).min(1.0) };
        self.from.between(&self.to, t)
    }
}

/// Something picked up: for three ticks it flies to who did.
pub struct Taken {
    entity: Entity,
    by: i32,
    at: Instant,
    pub orb: bool,
    /// The sound of it was made.
    pub heard: bool,
}

impl Taken {
    pub fn place(&self) -> [f64; 3] {
        self.entity.at()
    }
}

/// Something the server says happened to an entity, as that was then: it may be gone by the time
/// anybody looks.
pub struct Happened {
    pub id: i32,
    /// Entity.handleEntityEvent's number, or one of those here.
    pub event: i8,
    pub kind: i32,
    pub at: [f64; 3],
    /// Wide and tall.
    pub size: [f32; 2],
    pub item: Option<i32>,
    pub worn: [Option<i32>; 8],
    /// A rocket's bursts, and how it flew.
    pub bangs: Vec<horizon_protocol::item::FireworkExplosion>,
    pub flies: [f64; 3],
}

impl Happened {
    pub const CRIT: i8 = -2;
    pub const MAGIC_CRIT: i8 = -3;
}

/// What an entity did by itself in its tick, to be heard or seen.
pub struct Did {
    pub kind: i32,
    pub at: [f64; 3],
    pub what: MobEvent,
}

/// The player, as others see it.
pub struct Own {
    pub id: i32,
    pub kind: i32,
    pub uuid: u128,
    /// Where it was and is.
    pub from: [f64; 3],
    pub to: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub sneaking: bool,
    pub on_ground: bool,
    pub pose: i32,
    pub bed: Option<[i32; 3]>,
    pub worn: [Option<i32>; 8],
    /// The hand it uses something with.
    pub using: Option<i32>,
    pub seat: Option<i32>,
}

#[derive(Default)]
pub struct Around {
    pub map: HashMap<i32, Entity>,
    pub happened: Vec<Happened>,
    pub did: Vec<Did>,
    pub taken: Vec<Taken>,
    /// Players' names and skins by their UUIDs.
    pub names: HashMap<u128, (String, Skin)>,
    /// What the pack knows of them.
    pub types: Arc<Vec<EntityType>>,
    pub items: Arc<Vec<Item>>,
    pub registries: Arc<Vec<crate::pack::Registry>>,
    pub words: Arc<Words>,
    /// The server's order of those registries: our number by its own.
    pub orders: HashMap<String, Vec<u8>>,
    /// Paintings' names in the server's order.
    pub paintings: Vec<String>,
    /// The level's own time, in ticks.
    pub time: i64,
    /// Where jukeboxes play.
    pub music: Vec<[i32; 3]>,
    /// The player's own entity.
    pub me: Option<i32>,
}

impl Around {
    /// Where a spectator looking out of this entity sees from, and its yaw and pitch (Camera.setup).
    pub fn view(&self, id: i32, partial: f32) -> Option<([f64; 3], f32, f32)> {
        let e = self.map.get(&id)?;
        let ty = self.types.get(e.kind as usize)?;
        let mut at = e.at();
        at[1] += e.eye(ty);
        let [yaw, pitch] = match &e.mob {
            Some(m) => [m.previous_yaw + horizon_mobs::wrap(m.yaw - m.previous_yaw) * partial, m.previous_head_pitch + (m.head_pitch - m.previous_head_pitch) * partial],
            None => e.way(partial),
        };
        Some((at, yaw, pitch))
    }

    /// The world is gone; what is known stays.
    pub fn clear(&mut self) {
        self.map.clear();
        self.happened.clear();
        self.did.clear();
        self.music.clear();
    }

    /// Something happened to one of them.
    fn happens(&mut self, id: i32, event: i8) {
        let Some(e) = self.map.get(&id) else { return };
        let size = self.types.get(e.kind as usize).map_or([0.6, 1.8], |t| e.size(t));
        let takes = e.moved.elapsed().as_secs_f64().max(0.05);
        self.happened.push(Happened {
            id,
            event,
            kind: e.kind,
            at: e.at(),
            size,
            item: e.item.map(look::item),
            worn: e.worn,
            bangs: e.bangs.clone(),
            flies: std::array::from_fn(|i| (e.to[i] - e.from[i]) / (takes / 0.05).max(1.0)),
        });
        // Nobody looks while the console is the system's.
        if self.happened.len() > 500 {
            self.happened.clear();
        }
    }

    /// The player's own, for seeing it from outside.
    pub fn own(&mut self, o: Own) {
        self.me = Some(o.id);
        let types = &self.types;
        let e = self.map.entry(o.id).or_insert_with(|| {
            let p = play::AddEntity { id: o.id, uuid: o.uuid, kind: o.kind, position: o.to, velocity: [0.0; 3], pitch: 0, yaw: 0, head_yaw: 0, data: 0 };
            Entity::new(&p, types.get(o.kind as usize))
        });
        e.steer(o.from, o.to, o.yaw, [false; 2]);
        (e.pitch, e.sneaking, e.pose, e.bed) = (o.pitch, o.sneaking, o.pose, o.bed);
        e.rides = o.seat.map(|on| e.rides.filter(|r| r.on == on).unwrap_or(Seat { on, n: 0, of: 1 }));
        for slot in 0..6 {
            if e.worn[slot] != o.worn[slot] {
                e.worn[slot] = o.worn[slot];
                e.hold(slot, &self.items);
            }
        }
        let Some(m) = &mut e.mob else { return };
        m.on_ground = o.on_ground;
        if i32::from(m.extra.pose) != o.pose {
            sync::set_pose(m, o.pose as u8);
        }
        m.use_item(o.using.is_some(), o.using == Some(1));
    }

    /// Whether it burns, and how frozen it is, out of 1.
    pub fn suffers(&self, id: i32) -> (bool, f32) {
        self.map.get(&id).map_or((false, 0.0), |e| (e.burning, (e.frozen as f32 / 140.0).clamp(0.0, 1.0)))
    }

    /// Its arm swings.
    pub fn struck(&mut self, id: i32, (off_hand, stab, takes): (bool, bool, i32)) {
        if let Some(m) = self.map.get_mut(&id).and_then(|e| e.mob.as_mut()) {
            m.swing_for(off_hand, stab, takes);
        }
    }

    /// Whether a rocket is pushing somebody.
    pub fn rocket_on(&self, id: i32) -> bool {
        self.map.values().any(|e| e.number == id + 1 && self.types.get(e.kind as usize).is_some_and(|t| t.name == "firework_rocket"))
    }

    /// Whether somebody's line is out.
    pub fn bobber_of(&self, id: i32) -> bool {
        self.map.values().any(|e| e.data == id && self.types.get(e.kind as usize).is_some_and(|t| t.name == "fishing_bobber"))
    }

    /// The skin of somebody in the list of players.
    pub fn skin(&self, uuid: u128) -> Option<Skin> {
        self.names.get(&uuid).map(|n| n.1)
    }

    /// Where the feet are of somebody who sits on something; on what the player steers, when it is
    /// there.
    pub fn seat(&self, rider: i32, steered: Option<([f64; 3], f32)>) -> Option<[f64; 3]> {
        let e = self.map.get(&rider)?;
        let on = self.map.get(&e.rides?.on)?;
        Some(seat(on, self.types.get(on.kind as usize)?, e, self.types.get(e.kind as usize)?, steered, 1.0))
    }
}

/// The entities around the player, shared by the network thread and the render loop.
pub type Entities = Arc<Mutex<Around>>;

/// Which map a thing is.
pub fn map_of(s: &Stack) -> Option<i32> {
    match s.component(component::MAP_ID) {
        Some(Component::Int(id)) => Some(*id),
        _ => None,
    }
}

/// An item's number, with its sheen and its look.
fn marked(s: &Stack) -> i32 {
    look::of(s)
}

/// What the entity packets say.
pub fn track(entities: &Entities, packet: play::Clientbound) {
    let Ok(mut around) = entities.lock() else { return };
    match &packet {
        play::Clientbound::EntityEvent(p) => around.happens(p.id, p.event),
        play::Clientbound::Animate(p) if p.action == 4 => around.happens(p.id, Happened::CRIT),
        play::Clientbound::Animate(p) if p.action == 5 => around.happens(p.id, Happened::MAGIC_CRIT),
        _ => {}
    }
    let Around { map, names, types, registries, words, orders, taken, items, did, time, .. } = &mut *around;
    let turn = |v: i8| f32::from(v) * 360.0 / 256.0;
    match packet {
        play::Clientbound::SetTime(p) => *time = p.game_time,
        play::Clientbound::AddEntity(p) => {
            let mut e = Entity::new(&p, types.get(p.kind as usize));
            if let Some(m) = e.mob.as_mut().filter(|m| m.avatar()) {
                m.upside_down = names.get(&p.uuid).is_some_and(|n| matches!(n.0.as_str(), "Dinnerbone" | "Grumm"));
            }
            map.insert(p.id, e);
        }
        play::Clientbound::MoveEntityPos(play::MoveEntityPos(m))
        | play::Clientbound::MoveEntityPosRot(play::MoveEntityPosRot(m))
        | play::Clientbound::MoveEntityRot(play::MoveEntityRot(m)) => {
            if let Some(e) = map.get_mut(&m.id) {
                if let Some(delta) = &m.delta {
                    e.go(delta.end(e.to));
                }
                if let Some(mob) = &mut e.mob {
                    mob.on_ground = m.on_ground;
                }
                if let Some((yaw, pitch)) = m.rotation {
                    e.turn(turn(yaw), turn(pitch));
                }
            }
        }
        play::Clientbound::RotateHead(p) => {
            if let Some(m) = map.get_mut(&p.id).and_then(|e| e.mob.as_mut()) {
                m.look_head(turn(p.head_yaw));
            }
        }
        play::Clientbound::EntityPositionSync(p) => {
            if let Some(e) = map.get_mut(&p.id) {
                e.go(p.path.end());
            }
        }
        play::Clientbound::TeleportEntity(p) => {
            if let Some(e) = map.get_mut(&p.id) {
                let was = [e.to[0], e.to[1], e.to[2]];
                e.go(std::array::from_fn(|i| p.position[i] + if p.relatives & 1 << i != 0 { was[i] } else { 0.0 }));
                let yaw = p.yaw + if p.relatives & 8 != 0 { e.yaw } else { 0.0 };
                let pitch = p.pitch + if p.relatives & 16 != 0 { e.pitch } else { 0.0 };
                e.turn(yaw, pitch);
                if let Some(m) = &mut e.mob {
                    m.on_ground = p.on_ground;
                }
            }
        }
        // It flies to who takes it.
        play::Clientbound::TakeItemEntity(p) => {
            if let Some(e) = map.get(&p.item) {
                let orb = types.get(e.kind as usize).is_some_and(|t| t.name == "experience_orb");
                taken.push(Taken { entity: e.clone(), by: p.player, at: Instant::now(), orb, heard: false });
            }
        }
        play::Clientbound::DamageEvent(p) => {
            if let Some(e) = map.get_mut(&p.id) {
                e.hurt = Some(Instant::now());
                if let Some(m) = &mut e.mob {
                    // LivingEntity.handleDamageEvent: it starts.
                    m.limb_speed = 1.5;
                }
            }
        }
        play::Clientbound::EntityEvent(p) => {
            let Some(e) = map.get_mut(&p.id) else { return };
            let Some(ty) = types.get(e.kind as usize) else { return };
            if let Some(m) = &mut e.mob {
                match (m.species(), p.event) {
                    (Species::Squid | Species::GlowSquid, 19) => horizon_mobs::aquatic::squid_cycle_event(m),
                    (Species::Rabbit, 1) => horizon_mobs::rabbit::hop_event(m),
                    (_, 3) => m.health = 0.0,
                    _ => sync::entity_event(m, p.event as u8),
                }
            }
            match (ty.name.as_str(), p.event) {
                ("evoker_fangs", 4) => {
                    e.fangs = Some(22);
                    let pitch = 0.85 + (e.born.elapsed().subsec_nanos() % 1000) as f32 * 0.0002;
                    did.push(Did { kind: e.kind, at: e.at(), what: MobEvent::Sound("entity.evoker_fangs.attack", 1.0, pitch) });
                }
                ("tnt_minecart", 10) => {
                    if let Some(r) = &mut e.ride {
                        r.fuse = Some(80);
                    }
                }
                // It was hit, and sways.
                ("armor_stand", 32) => e.shakes = 5,
                _ => {}
            }
        }
        play::Clientbound::SetEntityLink(p) => {
            if let Some(e) = map.get_mut(&p.source) {
                e.leash = (p.dest > 0).then_some(p.dest);
            }
        }
        play::Clientbound::UpdateAttributes(p) => {
            let Some(m) = map.get_mut(&p.id).and_then(|e| e.mob.as_mut()) else { return };
            for a in &p.values {
                let v = crate::overlay::attribute(a, &[]) as f32;
                match a.attribute {
                    MAX_HEALTH => m.max_health = v,
                    SCALE => m.extra.model_scale = v,
                    _ => {}
                }
            }
        }
        play::Clientbound::SetEntityData(p) => {
            let Some(e) = map.get_mut(&p.id) else { return };
            let Some(ty) = types.get(e.kind as usize) else { return };
            for (slot, _, value) in p.values {
                if let (Some(m), Some(v)) = (&mut e.mob, plain(&value)) {
                    // Its crouching and looking are the player's own business.
                    if !e.steered || !matches!(slot, 6 | 8) || e.more.is_some() || ty.category != 3 {
                        horizon_mobs::data::apply(m, slot, v);
                    }
                }
                if let Some((_, what)) = ty.slots.iter().find(|s| s.0 == slot) {
                    e.say(*what, &value, orders, registries);
                    continue;
                }
                e.say_thing(ty, slot, &value);
                match (slot, value) {
                    (18, Value::Int(n)) if matches!(ty.name.as_str(), "pig" | "strider") => e.boost = Some(n),
                    (19, Value::Bool(v)) if ty.name == "strider" => e.shivers = v,
                    (19, Value::Bool(v)) if ty.name == "happy_ghast" => e.still = v,
                    (0, Value::Byte(flags)) => (e.burning, e.invisible, e.sneaking) = (flags & 1 != 0, flags & 0x20 != 0, flags & 2 != 0),
                    (2, Value::OptText(name)) => {
                        e.name = name.map(|n| rich(&n, words));
                        if let Some(m) = &mut e.mob {
                            m.upside_down = e.name.as_deref().is_some_and(|n| matches!(n, "Dinnerbone" | "Grumm"));
                        }
                    }
                    (3, Value::Bool(shows)) => e.name_shows = shows,
                    (6, Value::Id(pose)) => e.pose = pose,
                    (7, Value::Int(ticks)) => e.frozen = ticks,
                    (14, Value::OptPos(bed)) if e.mob.is_some() => e.bed = bed,
                    (12 | 13, Value::Int(n)) if e.mob.is_some() => e.stuck[usize::from(slot - 12)] = n,
                    (19 | 20, Value::Id(n) | Value::Int(n)) if ty.category == 3 => e.parrots[usize::from(slot - 19)] = n,
                    (slot @ 8.., value) if e.more.is_some() => e.say_more(&ty.name, slot, &value, words),
                    (8, Value::Item(stack)) => {
                        if let Some(Component::Fireworks { explosions, .. }) = stack.as_ref().and_then(|s| s.component(component::FIREWORKS)) {
                            e.bangs.clone_from(explosions);
                        }
                        e.map = stack.as_ref().and_then(map_of);
                        e.item = stack.map(|s| marked(&s));
                    }
                    // A rocket somebody glides with, one more than their number.
                    (9, Value::Id(v)) if ty.name == "firework_rocket" => e.number = v,
                    (17, Value::Profile(p)) => {
                        let textures = p.properties.iter().find(|p| p.name == "textures").map(|p| p.value.as_str());
                        e.skin = Some(Skin::of(p.uuid.unwrap_or(0), textures));
                    }
                    (8 | 18, Value::Int(v) | Value::Id(v)) if ty.category == 0 => e.number = v,
                    _ => {}
                }
            }
        }
        play::Clientbound::SetPassengers(p) => {
            for e in map.values_mut().filter(|e| e.rides.is_some_and(|r| r.on == p.vehicle)) {
                // It gets off where it sat.
                e.rides = None;
            }
            let of = p.passengers.len();
            for (n, id) in p.passengers.into_iter().enumerate() {
                if let Some(e) = map.get_mut(&id) {
                    e.rides = Some(Seat { on: p.vehicle, n, of });
                }
            }
        }
        play::Clientbound::SetEquipment(p) => {
            if let Some(e) = map.get_mut(&p.id) {
                for (slot, stack) in p.slots {
                    if (slot as usize) < e.worn.len() {
                        e.dress(slot as usize, stack, items);
                    }
                }
            }
        }
        play::Clientbound::Animate(p) => {
            // 0: the main hand strikes, 3: the other.
            if let Some(m) = map.get_mut(&p.id).and_then(|e| e.mob.as_mut())
                && matches!(p.action, 0 | 3)
            {
                m.swing(p.action == 3);
            }
        }
        play::Clientbound::SwingAnimation(p) => {
            if let Some(m) = map.get_mut(&p.id).and_then(|e| e.mob.as_mut()) {
                // 0: not at all, 1: a blow, 2: a stab.
                if p.kind != 0 {
                    m.swing_for(p.hand != 0, p.kind == 2, p.duration.clamp(1, 1000));
                }
            }
        }
        play::Clientbound::RemoveEntities(p) => {
            for id in p.ids {
                map.remove(&id);
            }
        }
        play::Clientbound::PlayerInfoUpdate(p) => {
            for e in p.entries {
                if let Some(name) = e.name {
                    let textures = e.properties.iter().find(|p| p.name == "textures").map(|p| p.value.as_str());
                    names.insert(e.uuid, (name, Skin::of(e.uuid, textures)));
                }
            }
        }
        _ => {}
    }
}

/// minecraft:attribute, by number.
const MAX_HEALTH: i32 = 23;
const SCALE: i32 = 29;

/// What a tick knows of the world.
pub struct Now<'a> {
    pub world: &'a World,
    pub blocks: &'a crate::pack::Blocks,
    pub models: &'a Models,
    pub rain: f32,
    pub thunder: f32,
    pub nether: bool,
    pub time: i64,
    pub eye: [f32; 3],
}

/// Mobs farther away than this only go where they are told.
const ALIVE: f64 = 80.0;

/// A game tick for all of them.
pub fn tick(entities: &Entities, mut now: Now) {
    let Ok(mut around) = entities.lock() else { return };
    around.time += 1;
    now.time = around.time;
    let Around { map, types, taken, did, music, me, .. } = &mut *around;
    taken.retain(|t| t.at.elapsed().as_millis() < 150);
    // What they need to know of each other: who is sat on, whom guardians and withers look at, the dragon's
    // crystal.
    let ridden: Vec<i32> = map.values().filter_map(|e| Some(e.rides?.on)).collect();
    let mut seen: Vec<(i32, [Option<[f64; 3]>; 3])> = Vec::new();
    for (id, e) in &*map {
        let ids = match e.mob.as_ref().map(|m| (m.species(), m.extra.ints)) {
            Some((Species::Guardian | Species::ElderGuardian, n)) if n[0] != 0 => [n[0], 0, 0],
            Some((Species::Wither, n)) if n[..3] != [0; 3] => [n[0], n[1], n[2]],
            _ => continue,
        };
        let eye = |id: i32| {
            let e = map.get(&id)?;
            let [x, y, z] = e.at();
            Some([x, y + e.eye(types.get(e.kind as usize)?), z])
        };
        seen.push((*id, ids.map(eye)));
    }
    for id in map.iter().filter(|(_, e)| e.dragon.is_some()).map(|(id, _)| *id).collect::<Vec<_>>() {
        let at = map[&id].at();
        let far = |e: &Entity| (0..3).map(|i| (e.to[i] - at[i]).powi(2)).sum::<f64>();
        let crystals = map.values().filter(|e| types.get(e.kind as usize).is_some_and(|t| t.stands == Stands::Crystal));
        let near = crystals.filter(|e| far(e) < 32.0 * 32.0).min_by(|a, b| far(a).total_cmp(&far(b))).map(|e| e.to.map(|v| v as f32));
        map.get_mut(&id).unwrap().crystal = near;
    }
    let mut list = Vec::new();
    // Those who sit on others after those.
    for riders in [false, true] {
        let mut sits: Vec<(i32, [f64; 3], Option<(f32, f32)>)> = Vec::new();
        if riders {
            for (id, e) in &*map {
                let Some(r) = e.rides else { continue };
                let (Some(on), Some(ty)) = (map.get(&r.on), types.get(e.kind as usize)) else { continue };
                let Some(on_type) = types.get(on.kind as usize) else { continue };
                sits.push((*id, seat(on, on_type, e, ty, None, 1.0), on.mob.as_ref().map(|m| (m.previous_body_yaw, m.body_yaw))));
            }
        }
        for (id, e) in map.iter_mut().filter(|(_, e)| e.rides.is_some() == riders) {
            let Some(ty) = types.get(e.kind as usize) else { continue };
            let sat = sits.iter().find(|s| s.0 == *id).map(|s| (s.1, s.2));
            let at = e.to;
            if (0..3).map(|i| (at[i] - f64::from(now.eye[i])).powi(2)).sum::<f64>() > ALIVE * ALIVE && e.dragon.is_none() {
                e.last = at;
                if let Some(m) = &mut e.mob {
                    (m.position, m.velocity) = (DVec3::from_array(at), DVec3::ZERO);
                }
                continue;
            }
            let targets = seen.iter().find(|s| s.0 == *id).map_or([None; 3], |s| s.1);
            let party = !music.is_empty() && music.iter().any(|b| (0..3).map(|i| (f64::from(b[i]) + 0.5 - at[i]).powi(2)).sum::<f64>() < 12.0);
            let own = (Some(*id) == *me).then_some([e.yaw, e.yaw, e.pitch]);
            e.tick(ty, sat, ridden.contains(id), targets, own, party, &now, &mut list);
            let (kind, at) = (e.kind, e.last);
            did.extend(list.drain(..).map(|what| Did { kind, at, what }));
        }
    }
    if did.len() > 500 {
        did.clear();
    }
}

/// `Entity.positionRider`: where the feet of `e` are, on `on`.
fn seat(on: &Entity, on_type: &EntityType, e: &Entity, ty: &EntityType, there: Option<([f64; 3], f32)>, partial: f32) -> [f64; 3] {
    let p = there.map_or_else(|| on.at(), |t| t.0);
    let (n, of) = e.rides.map_or((0, 1), |r| (r.n, r.of));
    let animal = ty.category != 3 && e.mob.as_ref().is_some_and(|m| horizon_mobs::data::baby_slot(m.species()).is_some());
    let (at, yaw) = match &on.mob {
        Some(m) => (horizon_mobs::riders::passenger(m, n, of, animal), if on.steered { on.way(partial)[0] } else { horizon_mobs::anim::body_rot(m, partial) }),
        None => {
            let y = match on_type.stands {
                Stands::Boat if on_type.name.contains("raft") => 0.8888889 * f64::from(on_type.height),
                Stands::Boat => f64::from(on_type.height) / 3.0,
                Stands::Minecart => 0.1875,
                _ => f64::from(on_type.height),
            };
            // AbstractBoat.getPassengerAttachmentPoint
            let mut z = if on_type.stands == Stands::Boat && on_type.name.contains("chest") { 0.15 } else { 0.0 };
            if on_type.stands == Stands::Boat && of > 1 {
                z = if n == 0 { 0.2 } else { -0.6 } + if animal { 0.2 } else { 0.0 };
            }
            ([0.0, y, z], on.way(partial)[0])
        }
    };
    let yaw = there.map_or(yaw, |t| t.1);
    let deep = match &e.mob {
        Some(m) => horizon_mobs::riders::vehicle(m, on_type.width),
        None => 0.0,
    };
    let (s, c) = (-f64::from(yaw).to_radians()).sin_cos();
    [p[0] + at[0] * c + at[2] * s, p[1] + at[1] - deep, p[2] + at[2] * c - at[0] * s]
}

/// How far entities are drawn at most, in blocks: nearer than Java's for big ones, for the console's sake.
const REACH: f64 = 64.0;

/// Entity.shouldRenderAtSqrDistance and its overrides: as far as 64 times the box's average side, by
/// how far the view reaches.
fn java_reach(e: &Entity, ty: &EntityType, view_scale: f64) -> f64 {
    let [w, h] = e.size(ty);
    let side = f64::from(w + w + h) / 3.0;
    let side = match ty.name.as_str() {
        "item_frame" | "glow_item_frame" => 16.0,
        "arrow" | "spectral_arrow" | "trident" => side * 10.0,
        _ if side.is_nan() => 1.0,
        _ => side,
    };
    side * 64.0 * view_scale
}
/// A dragon and its crystals farther.
const FAR: f64 = 160.0;

/// What drawing entities needs besides them.
pub struct Scene<'a> {
    pub world: &'a World,
    pub blocks: &'a crate::pack::Blocks,
    pub models: &'a Models,
    pub items: &'a [Item],
    pub atlas: &'a Interface,
    pub moving: &'a Moving,
    pub air: &'a Air,
    pub view_proj: &'a Mat4,
    /// Ticks, for what keeps moving by itself, and how far into this one.
    pub age: f32,
    pub partial: f32,
    /// The sections that can be seen, a bit each by chunk, and the lowest one's bottom.
    pub open: &'a Grid<u64>,
    pub min_y: i32,
    /// The player's own entity, what it looks at, and where its fishing line starts.
    pub me: i32,
    pub aimed: Option<i32>,
    /// The player is seen from outside.
    pub outside: bool,
    pub rod: [f32; 3],
    /// The top of the End's fountain.
    pub podium: Option<i32>,
    pub paper: &'a crate::maps::Paper<'a>,
    /// Teams and scores, for players' names.
    pub board: &'a crate::overlay::Overlay,
    /// Entity.viewScale: how far the view reaches, as entities' distances count it.
    pub view_scale: f64,
}

impl Scene<'_> {
    /// Whether a thing can be seen from where the eye is: its feet's section or its head's.
    fn sees(&self, p: [f32; 3], height: f32) -> bool {
        let Some(mask) = self.open.get(p[0].floor() as i32 >> 4, p[2].floor() as i32 >> 4) else { return false };
        [p[1], p[1] + height].iter().any(|y| {
            let s = (y.floor() as i32 - self.min_y) >> 4;
            !(0..63).contains(&s) || mask >> s & 1 != 0
        })
    }

    /// The light somewhere: the sky's and blocks'.
    fn light(&self, p: [f32; 3]) -> [f32; 2] {
        let c = p.map(|v| v.floor() as i32);
        self.world.light_at(c[0], c[1], c[2]).map_or([15.0, 0.0], |l| [f32::from(l.0), f32::from(l.1)])
    }
}

pub struct EntityRenderer {
    types: Arc<Vec<EntityType>>,
    pub mobs: Mobs,
    /// The player's figure in the inventory.
    doll: Option<Box<Mob>>,
    /// Where it looks, as that catches up.
    looks: (f32, f32),
    /// Last frame's: how many were near enough to draw, and how many were in sight. For the log.
    pub near: usize,
    pub drawn: usize,
}

impl EntityRenderer {
    pub fn new(types: Arc<Vec<EntityType>>, mobs: Mobs) -> EntityRenderer {
        EntityRenderer { types, mobs, doll: None, looks: (0.0, 0.0), near: 0, drawn: 0 }
    }

    /// This frame's entities into `draw`. `me` is the player's own entity, `names` whether to write
    /// names.
    pub fn prepare(&mut self, entities: &Entities, me: i32, names: bool, scene: &Scene, draw: &mut Draw) {
        let frustum = Frustum::new(scene.view_proj);
        let types = self.types.clone();
        let Ok(around) = entities.lock() else { return };
        self.mobs.begin();
        let eye = scene.air.eye;
        let t = Things { items: scene.items, models: scene.models, moving: scene.moving, eye };
        // Shadows go together at the end, as names do: each way of drawing costs a change.
        let mut shadows: Vec<([f32; 3], f32, f32)> = Vec::new();
        let mut tags: Vec<([f32; 3], String, bool)> = Vec::new();
        (self.near, self.drawn) = (0, 0);
        for (id, e) in &around.map {
            let Some(ty) = types.get(e.kind as usize) else { continue };
            let at = where_is(e, ty, &around, scene.partial);
            let reach = if matches!(ty.stands, Stands::Dragon | Stands::Crystal) { FAR } else { REACH.min(java_reach(e, ty, scene.view_scale)) };
            if (0..3).map(|i| (at[i] - f64::from(eye[i])).powi(2)).sum::<f64>() > reach * reach {
                continue;
            }
            self.near += 1;
            draw.phase(Phase::World);
            if e.leash.is_some() {
                leads(e, ty, at, &around, scene, draw);
            }
            if *id == me {
                continue;
            }
            let p = at.map(|v| v as f32);
            let far = (0..3).map(|i| (p[i] - eye[i]).powi(2)).sum::<f32>();
            let [w, h] = e.size(ty);
            let (mut tall, mut wide) = (h, w.max(1.0));
            if ty.name.ends_with("_display") {
                // They may be anywhere near where they are.
                (tall, wide) = (4.0, 4.0);
            } else if reach == FAR {
                (tall, wide) = (12.0, 12.0);
            }
            let target = e.mob.as_ref().and_then(|m| m.extra.targets[0].filter(|_| m.extra.flag && matches!(m.species(), Species::Guardian | Species::ElderGuardian)));
            if let Some(to) = target {
                beasts::guardian_beam(e.mob.as_ref().unwrap(), p, to, scene, draw);
            }
            if !(reach == FAR || scene.sees(p, tall)) || !frustum.contains_box([p[0] - wide, p[1] - 0.5, p[2] - wide], [p[0] + wide, p[1] + tall + 1.0, p[2] + wide]) {
                continue;
            }
            self.drawn += 1;
            // Players' names show as their teams allow, with a score under them close by; others'
            // that should, or that are looked at.
            let (name, score) = if ty.category == 3 {
                around.names.get(&e.uuid).and_then(|n| scene.board.tag(&n.0, e.invisible, far < 100.0)).unzip()
            } else {
                (e.name.clone().filter(|_| e.name_shows || scene.aimed == Some(*id)), None)
            };
            if let Some(name) = name.filter(|_| names && *id != scene.me && far < if e.sneaking { 1024.0 } else { 4096.0 }) {
                let at = [p[0], p[1] + h + 0.5 - if e.sneaking { 0.3 } else { 0.0 }, p[2]];
                // AvatarRenderer.submitNameTag: the score in the name's place, the name above it.
                let up = if let Some(score) = score.flatten() {
                    tags.push((at, score, e.sneaking));
                    9.0 * 1.15 * 0.025
                } else {
                    0.0
                };
                tags.push(([at[0], at[1] + up, at[2]], name, e.sneaking));
            }
            let mut lamp = scene.light([p[0], p[1] + h * 0.85, p[2]]);
            if e.burning {
                lamp[1] = 15.0;
            }
            let light = scene.air.light(lamp[0], lamp[1]);
            match ty.name.as_str() {
                "item" => {
                    self.lying(*id, e, p, light, scene, draw);
                    shadows.push((p, 0.15, 0.75));
                }
                "experience_orb" => {
                    orb(e, p, scene, draw);
                    shadows.push((p, 0.15, 0.75));
                }
                "falling_block" => {
                    block(e.data, &Place::moved(p[0] - 0.5, p[1], p[2] - 0.5), light, &t, draw);
                    shadows.push((p, 0.5, 1.0));
                }
                "tnt" => {
                    tnt(e, p, light, &t, scene, draw);
                    shadows.push((p, 0.5, 1.0));
                }
                "text_display" | "block_display" | "item_display" => display(e, ty, p, light, &t, scene, draw),
                "item_frame" | "glow_item_frame" => frame(e, ty, p, light, scene, draw),
                "painting" => painting(e, &around.paintings, p, scene, draw),
                "lightning_bolt" => bolt(*id, p, draw),
                "fishing_bobber" => bobber(e, p, light, &around, scene, draw),
                "dragon_fireball" => beasts::fireball(p, scene, draw),
                "armor_stand" => self.living(e, ty, p, light, &around, &t, scene, draw),
                _ if e.mob.is_some() => self.living(e, ty, p, light, &around, &t, scene, draw),
                _ if e.invisible => {}
                _ if ty.stands == Stands::Thrown => thrown(e, ty, p, light, scene, draw),
                _ => beasts::draw(&mut self.mobs, *id, e, ty, p, light, &t, scene, draw),
            }
            if let Some(m) = &e.mob
                && m.death_time == 0
                && !e.invisible
            {
                let (radius, dark) = shadow_of(m);
                shadows.push((p, radius, dark));
            } else if ty.stands == Stands::Boat || ty.stands == Stands::Minecart {
                shadows.push((p, if ty.stands == Stands::Boat { 0.8 } else { 0.7 }, 1.0));
            }
            if e.burning && (ty.category != 3 || e.mob.as_ref().is_none_or(|m| !m.extra.spectator)) {
                fire(p, [w, h], scene, draw);
            }
        }
        for t in &around.taken {
            // ItemPickupParticle: ever faster towards the middle of who takes it.
            let Some(by) = around.map.get(&t.by) else { continue };
            let (a, b) = (t.entity.at(), by.at());
            let k = (t.at.elapsed().as_secs_f64() / 0.15).min(1.0).powi(2);
            let tall = types.get(by.kind as usize).map_or(1.8, |t| f64::from(t.height)) * 0.45;
            let p = [0, 1, 2].map(|i| (a[i] + (b[i] + if i == 1 { tall } else { 0.0 } - a[i]) * k) as f32);
            let [sky, lamp] = scene.light(p);
            draw.phase(Phase::World);
            if t.orb {
                orb(&t.entity, p, scene, draw);
            } else {
                self.lying(0, &t.entity, p, scene.air.light(sky, lamp), scene, draw);
            }
        }
        for (p, radius, dark) in shadows {
            shadow(p, radius, dark, scene, draw);
        }
        // The farthest first: they are seen through.
        let from = |p: &[f32; 3]| (0..3).map(|i| (p[i] - eye[i]).powi(2)).sum::<f32>();
        tags.sort_by(|a, b| from(&b.0).total_cmp(&from(&a.0)));
        for (p, name, sneaking) in tags {
            name_tag(p, &name, sneaking, scene, draw);
        }
    }

    /// Anybody alive, and armour stands.
    #[allow(clippy::too_many_arguments)]
    fn living(&mut self, e: &Entity, ty: &EntityType, p: [f32; 3], light: [f32; 3], around: &Around, t: &Things, scene: &Scene, draw: &mut Draw) {
        let part = scene.partial;
        let (base, red, baby) = match &e.mob {
            Some(m) => {
                let down = if m.avatar() && m.extra.crouching { -0.125 * m.model_scale() } else { 0.0 };
                let origin = glam::Mat4::from_translation(glam::Vec3::new(p[0], p[1] + down, p[2]));
                (Place::from(horizon_mobs::stance::base_transform_at(m, part, origin)), horizon_mobs::stance::red_overlay(m), m.is_baby())
            }
            None => {
                let sway = e.shakes as f32 - part;
                let sway = if sway > 0.0 { ((5.0 - sway) / 1.5 * core::f32::consts::PI).sin() * 3.0 } else { 0.0 };
                let place = Place::all(&[Place::moved(p[0], p[1], p[2]), Place::turned(1, 180.0 - e.way(part)[0] + sway), Place::scaled(-1.0, -1.0, 1.0), Place::moved(0.0, -1.501, 0.0)]);
                (place, false, e.more.as_ref().is_some_and(|m| m.flags & 1 != 0))
            }
        };
        let person = ty.category == 3;
        let skin = if person { around.names.get(&e.uuid).map(|n| n.1) } else { e.skin };
        let name = if person { around.names.get(&e.uuid).map(|n| n.0.as_str()) } else { e.name.as_deref() };
        let subject = Subject {
            ty,
            m: e.mob.as_deref(),
            stand: e.more.as_ref().map(|m| (&m.parts, m.flags, e.way(part)[0])),
            baby,
            worn: &e.worn,
            look: e.look,
            skin: skin.map_or_else(|| crate::skins::default(e.uuid), Skin::number),
            cape: skin.and_then(Skin::cape),
            name: name.unwrap_or_default(),
            unseen: e.invisible,
            stuck: e.stuck,
            parrots: e.parrots,
            partial: part,
        };
        self.mobs.draw(&subject, base, light, red, t, draw);
    }

    /// ItemEntityRenderer: it turns and bobs, and there are several of many.
    fn lying(&self, id: i32, e: &Entity, p: [f32; 3], light: [f32; 3], scene: &Scene, draw: &mut Draw) {
        let Some(item) = e.item else { return };
        let off = (id.wrapping_mul(31) & 0xFF) as f32 / 255.0 * core::f32::consts::TAU;
        let age = e.born.elapsed().as_secs_f32() * 20.0;
        let bob = (age / 10.0 + off).sin() * 0.1 + 0.1;
        let shown = scene.items.get(look::item(item) as usize);
        let lift = shown.map_or(0.25, |i| i.poses[2][7] * 0.25);
        let flat = shown.is_some_and(|i| matches!(i.shape, crate::pack::Shape::Flat(_)));
        let place = Place::all(&[Place::moved(p[0], p[1] + bob + lift, p[2]), Place::turned(1, (age / 20.0 + off).to_degrees())]);
        let many = match e.number {
            ..=1 => 1,
            2..=16 => 2,
            17..=32 => 3,
            33..=48 => 4,
            _ => 5,
        };
        let mut random = crate::math::Random::new(i64::from(item));
        for n in 0..many {
            // ItemClusterRenderState: the others lie about the first.
            let place = if flat {
                let z = (n as f32 - (many - 1) as f32 * 0.5) * 0.09375;
                let (x, y) = if n > 0 { (random.between(-0.075, 0.075), random.between(-0.075, 0.075)) } else { (0.0, 0.0) };
                place.mul(&Place::moved(x, y, z))
            } else if n > 0 {
                place.mul(&Place::moved(random.between(-0.15, 0.15), random.between(-0.15, 0.15), random.between(-0.15, 0.15)))
            } else {
                place
            };
            things::item(draw, scene.items, scene.models, scene.moving, item, Where::Ground, &place, &Place::HERE, light);
        }
    }

    /// What stands in the open screen (GuiGraphicsExtractor.entity and its kin): the player, an animal,
    /// an armour stand, a book, maps. Places are the interface's; what is nearer has a greater z.
    #[allow(clippy::too_many_arguments)]
    pub fn figures(&mut self, list: &[Placed], (player, skin, uuid): (&EntityType, Option<Skin>, u128), worn: &[Option<i32>; 8], tome: Option<&Tome>, entities: &Entities, scene: &Scene, draw: &mut Draw) {
        draw.phase(Phase::Figure);
        let t = scene.age.fract();
        for (figure, (x, y), s) in list {
            let (x, y, s) = (*x, *y, *s);
            let near = [x, y, 10_000.0];
            let things = || Things { items: scene.items, models: scene.models, moving: scene.moving, eye: near };
            // extractEntityInInventoryFollowsMouse.
            let look = |to: (f32, f32)| ((to.0 / 40.0).atan() * 20.0, (to.1 / 40.0).atan() * 20.0);
            match *figure {
                Figure::Me { to } => {
                    let to = look(to);
                    // The cursor jumps from slot to slot; the head doesn't.
                    let way = &mut self.looks;
                    (way.0, way.1) = (way.0 + (to.0 - way.0) * 0.2, way.1 + (to.1 - way.1) * 0.2);
                    let (yaw, pitch) = (way.0, -way.1);
                    let doll = self.doll.get_or_insert_with(|| Box::new(Mob::new(0, "player", [0.6, 1.8], [0.0; 3], 0.0, 0.0, 0.0).expect("a player")));
                    (doll.body_yaw, doll.previous_body_yaw) = (yaw, yaw);
                    (doll.head_yaw, doll.previous_head_yaw) = (yaw * 2.0, yaw * 2.0);
                    (doll.head_pitch, doll.previous_head_pitch) = (pitch, pitch);
                    doll.age = scene.age as i32;
                    for (slot, held) in doll.extra.hands.iter_mut().enumerate() {
                        *held = worn[slot].and_then(|i| scene.items.get(look::item(i) as usize)).map(|i| mob::held(&i.key));
                    }
                    let origin = glam::Mat4::from_scale_rotation_translation(glam::Vec3::new(s, -s, s), glam::Quat::IDENTITY, glam::Vec3::new(x, y, 0.0))
                        * glam::Mat4::from_rotation_x(-pitch.to_radians())
                        * glam::Mat4::from_translation(glam::Vec3::new(0.0, -0.9625, 0.0));
                    let doll = &*doll;
                    let base = Place::from(horizon_mobs::stance::base_transform_at(doll, t, origin));
                    let subject = Subject {
                        ty: player,
                        m: Some(doll),
                        stand: None,
                        baby: false,
                        worn,
                        look: [0; 4],
                        skin: skin.map_or_else(|| crate::skins::default(uuid), Skin::number),
                        cape: skin.and_then(Skin::cape),
                        name: "",
                        unseen: false,
                        stuck: [0; 2],
                        parrots: [0; 2],
                        partial: t,
                    };
                    self.mobs.draw(&subject, base, [1.0; 3], false, &things(), draw);
                }
                Figure::Mount { id, to } => {
                    let Ok(around) = entities.lock() else { continue };
                    let Some(e) = around.map.get(&id) else { continue };
                    let (Some(ty), Some(m)) = (around.types.get(e.kind as usize), e.mob.as_deref()) else { continue };
                    let (yaw, up) = look(to);
                    let size = m.model_scale();
                    let k = s / size.max(0.01);
                    let origin = glam::Mat4::from_scale_rotation_translation(glam::Vec3::new(k, -k, k), glam::Quat::IDENTITY, glam::Vec3::new(x, y, 0.0))
                        * glam::Mat4::from_rotation_x(up.to_radians())
                        * glam::Mat4::from_translation(glam::Vec3::new(0.0, -(ty.height / 2.0 + 0.25) * size, 0.0))
                        // Whichever way it stands out there.
                        * glam::Mat4::from_rotation_y((m.previous_body_yaw + (m.body_yaw - m.previous_body_yaw) * t - yaw).to_radians());
                    let base = Place::from(horizon_mobs::stance::base_transform_at(m, t, origin));
                    let subject = Subject {
                        ty,
                        m: Some(m),
                        stand: None,
                        baby: m.is_baby(),
                        worn: &e.worn,
                        look: e.look,
                        skin: 0,
                        cape: None,
                        name: "",
                        unseen: false,
                        stuck: [0; 2],
                        parrots: [0; 2],
                        partial: t,
                    };
                    self.mobs.draw(&subject, base, [1.0; 3], false, &things(), draw);
                }
                Figure::Stand(item) => {
                    let Some(ty) = self.types.iter().find(|t| t.name == "armor_stand") else { continue };
                    let mut worn = [None; 8];
                    if let Some(i) = item {
                        // Feet to head here, the other way round there; anything else in its left hand.
                        let at = scene.items.get(look::item(i) as usize).and_then(|u| u.worn).map_or(1, |(w, _)| 5 - usize::from(w.min(3)));
                        worn[at] = Some(i);
                    }
                    let base = Place::all(&[
                        Place::moved(x, y, 0.0),
                        Place::scaled(s, s, -s),
                        Place::moved(0.0, 1.0, 0.0),
                        Place::turned(0, 25.0),
                        Place::turned(2, 180.0),
                        Place::turned(1, 180.0 - 210.0),
                        Place::scaled(-1.0, -1.0, 1.0),
                        Place::moved(0.0, -1.501, 0.0),
                    ]);
                    let parts = More::default().parts;
                    let subject =
                        Subject { ty, m: None, stand: Some((&parts, 4 | 8, 210.0)), baby: false, worn: &worn, look: [0; 4], skin: 0, cape: None, name: "", unseen: false, stuck: [0; 2], parrots: [0; 2], partial: t };
                    self.mobs.draw(&subject, base, [1.0; 3], false, &things(), draw);
                }
                Figure::Tome => {
                    let table = scene.models.fixtures.iter().find(|f| f.what == crate::pack::What::Table);
                    if let (Some(tome), Some(f)) = (tome, table) {
                        let place = Place::all(&[Place::moved(x, y, 0.0), Place::scaled(s, s, -s), tome.lies(t)]);
                        tome.draw(f.models[0], scene.models, &place, true, t, [1.0; 3], Some(near), draw);
                    }
                }
                Figure::Map { id, sheet } => {
                    // The second lies on the first.
                    let place = Place::all(&[Place::moved(x, y, if sheet.is_some() { 10.0 } else { 0.0 }), Place::scaled(s, s, -s)]);
                    if let Some((dx, dy)) = sheet
                        && let Some(s) = scene.atlas.sprites.get("container/cartography_table/duplicated_map")
                    {
                        let [u, v, w, h] = s.at.map(f32::from);
                        let k = 1.0 / 0.34;
                        let at = |a: f32, b: f32| Vertex::of(place.point([dx + a * w * k, dy + b * h * k, 1.0]), u + a * w, v + b * h, [255; 4]);
                        draw.quad(Img::Atlas, Mode::Solid, [at(0.0, 1.0), at(1.0, 1.0), at(1.0, 0.0), at(0.0, 0.0)]);
                    }
                    scene.paper.map(id, true, &place, [1.0; 3], draw);
                }
            }
        }
    }
}

/// Where something is drawn: where it is, or where it sits.
fn where_is(e: &Entity, ty: &EntityType, around: &Around, partial: f32) -> [f64; 3] {
    let seat_of = |r: Seat| {
        let on = around.map.get(&r.on)?;
        Some((on, around.types.get(on.kind as usize)?))
    };
    match e.rides.and_then(seat_of) {
        Some((on, on_type)) => seat(on, on_type, e, ty, None, partial),
        None => e.at(),
    }
}

/// How wide and dark the shadow of somebody is (each renderer's `shadowRadius`).
fn shadow_of(m: &Mob) -> (f32, f32) {
    use Species as S;
    let wide = match m.species() {
        S::Chicken | S::Rabbit | S::Silverfish | S::Endermite | S::Cod | S::Salmon | S::Frog | S::Armadillo | S::Vex | S::Parrot | S::TropicalFish => 0.3,
        S::Bat | S::Pufferfish => 0.25,
        S::Pig | S::Cow | S::Mooshroom | S::Goat | S::Sheep | S::Llama | S::TraderLlama | S::Panda | S::Camel | S::CamelHusk | S::Squid | S::GlowSquid | S::Axolotl | S::Dolphin => 0.7,
        S::Horse | S::Donkey | S::Mule | S::SkeletonHorse | S::ZombieHorse => 0.75,
        S::Wolf | S::Allay | S::Bee | S::Fox | S::Cat | S::Ocelot => 0.4,
        S::Spider => 0.8,
        S::CaveSpider => 0.56,
        S::PolarBear => 0.9,
        S::Hoglin | S::Zoglin | S::IronGolem | S::Turtle => 0.7,
        S::Ravager | S::Sniffer => 1.1,
        S::Phantom => 0.75,
        S::ElderGuardian => 1.2,
        S::Ghast => 1.5,
        S::HappyGhast => 2.0,
        S::Giant => 3.0,
        S::Wither => 1.0,
        S::Warden => 0.9,
        S::Shulker => 0.0,
        S::Slime | S::MagmaCube | S::SulfurCube => 0.25 * m.extra.size.max(1) as f32,
        S::Tadpole => 0.14,
        _ => 0.5,
    };
    (wide * m.model_scale() * if m.is_baby() { 0.5 } else { 1.0 }, 1.0)
}

/// TntRenderer: it swells and flashes.
fn tnt(e: &Entity, p: [f32; 3], light: [f32; 3], t: &Things, scene: &Scene, draw: &mut Draw) {
    let fuse = if e.number > 0 { e.number } else { 80 } - e.ticks;
    let left = fuse as f32 - scene.partial + 1.0;
    let s = if left < 10.0 { 1.0 + (1.0 - left / 10.0).clamp(0.0, 1.0).powi(4) * 0.3 } else { 1.0 };
    let place = Place::all(&[Place::moved(p[0], p[1] + 0.5, p[2]), Place::scaled(s, s, s), Place::moved(-0.5, -0.5, -0.5)]);
    let state = if e.data > 0 { e.data } else { t.items.iter().find(|i| i.key == "tnt").map_or(0, |i| i32::from(i.state)) };
    block(state, &place, light, t, draw);
    if fuse / 5 % 2 == 0 {
        // OverlayTexture: white over it.
        whitened(&place, scene, draw);
    }
}

/// A white box a hair over a whole block.
pub fn whitened(place: &Place, scene: &Scene, draw: &mut Draw) {
    let w = scene.atlas.sprites.get("white").map_or([0; 4], |s| s.at);
    let (u, v) = (f32::from(w[0]) + 2.0, f32::from(w[1]) + 2.0);
    draw.phase(Phase::Late);
    let (a, b) = (-0.003, 1.003);
    for q in [
        [[a, b, a], [a, b, b], [b, b, b], [b, b, a]], [[a, a, a], [b, a, a], [b, a, b], [a, a, b]], [[a, a, b], [b, a, b], [b, b, b], [a, b, b]],
        [[b, a, a], [a, a, a], [a, b, a], [b, b, a]], [[b, a, b], [b, a, a], [b, b, a], [b, b, b]], [[a, a, a], [a, a, b], [a, b, b], [a, b, a]],
    ] {
        draw.quad(Img::Atlas, Mode::Blend, q.map(|c| Vertex::of(place.point(c), u, v, [255, 255, 255, 190])));
    }
    draw.phase(Phase::World);
}

/// LeashFeatureRenderer: from where leads hang on something to who holds them.
fn leads(e: &Entity, ty: &EntityType, at: [f64; 3], around: &Around, scene: &Scene, draw: &mut Draw) {
    let part = scene.partial;
    let Some((holder, by)) = e.leash.and_then(|id| Some((id, around.map.get(&id)?))) else { return };
    let Some(by_type) = around.types.get(by.kind as usize) else { return };
    let p = where_is(by, by_type, around, part);
    let four = beasts::leads_to(by, p, part);
    let (from, n) = beasts::leads_of(e, ty, at, four.is_some(), part);
    let turned = |v: [f64; 3], pitch: f64, yaw: f64| {
        let (s, c) = (-pitch).to_radians().sin_cos();
        let v = [v[0], v[1] * c + v[2] * s, v[2] * c - v[1] * s];
        let (s, c) = (-yaw).to_radians().sin_cos();
        [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s]
    };
    let to = match &by.mob {
        _ if by_type.name == "leash_knot" => [p[0], p[1] + 0.2, p[2]],
        Some(m) if m.avatar() => {
            let side = if m.main_arm_left() { 1.0 } else { -1.0 };
            if holder == scene.me && !scene.outside {
                let o = turned([0.39 * side, -0.6, 0.3], f64::from(by.pitch), f64::from(by.yaw));
                std::array::from_fn(|i| f64::from(scene.air.eye[i]) + o[i])
            } else {
                let o = turned([0.22 * side, f64::from(m.height()) - 1.0, if m.extra.crouching { -0.2 } else { 0.07 }], 0.0, f64::from(horizon_mobs::anim::body_rot(m, part)));
                std::array::from_fn(|i| p[i] + o[i])
            }
        }
        Some(_) => [p[0], p[1] + by.eye(by_type) * 0.7, p[2]],
        None => [p[0], p[1] + f64::from(by_type.height) * 0.7, p[2]],
    };
    for i in 0..n {
        let (a, b) = (from[i].map(|v| v as f32), four.map_or(to, |f| f[i]).map(|v| v as f32));
        beasts::lead((a, scene.light(a)), (b, scene.light(b)), n == 1, scene, draw);
    }
}

/// The eye's way as turns: what always faces it has these.
pub fn towards_eye(p: [f32; 3], eye: [f32; 3]) -> (f32, f32) {
    let d: [f32; 3] = std::array::from_fn(|i| eye[i] - p[i]);
    (d[0].atan2(d[2]).to_degrees(), -d[1].atan2((d[0] * d[0] + d[2] * d[2]).sqrt()).to_degrees())
}

/// ThrownItemRenderer.
fn thrown(e: &Entity, ty: &EntityType, p: [f32; 3], light: [f32; 3], scene: &Scene, draw: &mut Draw) {
    let Some(item) = e.item else { return };
    let (yaw, pitch) = towards_eye(p, scene.air.eye);
    let (s, bright) = match ty.name.as_str() {
        "fireball" => (3.0, true),
        "small_fireball" => (0.75, true),
        _ => (1.0, false),
    };
    let place = Place::all(&[Place::moved(p[0], p[1] + ty.height * 0.5, p[2]), Place::turned(1, yaw), Place::turned(0, pitch), Place::scaled(s, s, s)]);
    things::item(draw, scene.items, scene.models, scene.moving, item, Where::Ground, &place, &Place::HERE, if bright { [1.0; 3] } else { light });
}

/// DisplayRenderer.
fn display(e: &Entity, ty: &EntityType, p: [f32; 3], light: [f32; 3], t: &Things, scene: &Scene, draw: &mut Draw) {
    let Some(m) = &e.more else { return };
    let far = (0..3).map(|i| (p[i] - scene.air.eye[i]).powi(2)).sum::<f32>().sqrt();
    if far > m.reach * 64.0 {
        return;
    }
    let light = if m.bright >= 0 { scene.air.light((m.bright >> 20 & 15) as f32, (m.bright >> 4 & 15) as f32) } else { light };
    let (to_yaw, to_pitch) = towards_eye(p, scene.air.eye);
    let [yaw, pitch] = e.way(scene.partial);
    let (yaw, pitch) = match m.billboard {
        1 => (to_yaw, pitch),
        2 => (-yaw, to_pitch),
        3 => (to_yaw, to_pitch),
        _ => (-yaw, pitch),
    };
    let place = Place::all(&[Place::moved(p[0], p[1], p[2]), Place::turned(1, yaw), Place::turned(0, pitch), m.now().place()]);
    match ty.name.as_str() {
        "block_display" => block(e.number, &place, light, t, draw),
        "item_display" => {
            let Some(item) = e.item else { return };
            let at = match m.turn {
                1 => Where::HandLeft,
                2 => Where::Hand,
                3 => Where::OwnLeft,
                4 => Where::Own,
                7 => Where::Ground,
                8 => Where::Fixed,
                _ => Where::Plain,
            };
            things::item(draw, scene.items, scene.models, scene.moving, item, at, &place.mul(&Place::turned(1, 180.0)), &Place::HERE, light);
        }
        _ => {
            // TextDisplayRenderer.
            let lines = things::wrap(scene.atlas, &m.text, m.wide as f32);
            let wide = lines.iter().map(|l| things::width(scene.atlas, l)).fold(0.0, f32::max);
            let tall = lines.len() as f32 * 10.0;
            let place = place.mul(&Place::scaled(0.025, -0.025, 0.025)).mul(&Place::moved(1.0 - wide / 2.0, -tall, 0.0));
            let see_through = m.flags & 2 != 0;
            let alpha = m.opacity as u8;
            let back = if m.flags & 4 != 0 { 0x4000_0000 } else { m.back as u32 };
            let light = light.map(|l| (l * 255.0).min(255.0) as u8);
            draw.phase(Phase::Late);
            let mode = if see_through { Mode::Sky } else { Mode::Blend };
            if back >> 24 > 0 {
                let c = [(back >> 16) as u8, (back >> 8) as u8, back as u8, (back >> 24) as u8];
                let c = [things::scaled(c[0], light[0]), things::scaled(c[1], light[1]), things::scaled(c[2], light[2]), c[3]];
                things::patch(draw, scene.atlas, &place.mul(&Place::moved(0.0, 0.0, -0.1)), [-1.0, -1.0, wide, tall], c, mode);
            }
            for (i, l) in lines.iter().enumerate() {
                let x = match m.flags & 24 {
                    8 => 0.0,
                    16 => wide - things::width(scene.atlas, l),
                    _ => ((wide - things::width(scene.atlas, l)) / 2.0).floor(),
                };
                let y = i as f32 * 10.0;
                if m.flags & 1 != 0 {
                    things::words(draw, scene.atlas, l, &place, x + 1.0, y + 1.0, [64, 64, 64, alpha], light.map(|v| v / 4), true, mode, scene.age);
                }
                let place = place.mul(&Place::moved(0.0, 0.0, 0.1));
                things::words(draw, scene.atlas, l, &place, x, y, [255, 255, 255, alpha], light, true, mode, scene.age);
            }
            draw.phase(Phase::World);
        }
    }
}

/// EntityRenderer.submitNameTag: faint through walls, clear where it can be seen.
fn name_tag(p: [f32; 3], name: &str, sneaking: bool, scene: &Scene, draw: &mut Draw) {
    let eye = scene.air.eye;
    let (yaw, pitch) = towards_eye(p, eye);
    let place = Place::all(&[Place::moved(p[0], p[1], p[2]), Place::turned(1, yaw), Place::turned(0, pitch), Place::scaled(0.025, -0.025, 0.025)]);
    draw.phase(Phase::Late);
    for (i, line) in name.lines().enumerate() {
        let wide = things::width(scene.atlas, line);
        let (x, y) = (-(wide / 2.0).floor(), i as f32 * 10.0);
        let mode = if sneaking { Mode::Blend } else { Mode::Sky };
        things::patch(draw, scene.atlas, &place, [x - 1.0, y - 1.0, x + wide, y + 9.0], [0, 0, 0, 64], mode);
        things::words(draw, scene.atlas, line, &place, x, y, [255, 255, 255, 32], [255; 3], true, mode, scene.age);
        if !sneaking {
            things::words(draw, scene.atlas, line, &place.mul(&Place::moved(0.0, 0.0, 0.4)), x, y, [255, 255, 255, 255], [255; 3], true, Mode::Blend, scene.age);
        }
    }
    draw.phase(Phase::World);
}

/// Which way a side looks: degrees about the up axis, for the sides of a block.
fn hangs(side: i32) -> ([f32; 3], f32, f32) {
    match side {
        0 => ([0.0, -1.0, 0.0], 90.0, 180.0),
        1 => ([0.0, 1.0, 0.0], -90.0, 180.0),
        2 => ([0.0, 0.0, -1.0], 0.0, 0.0),
        4 => ([-1.0, 0.0, 0.0], 0.0, 90.0),
        5 => ([1.0, 0.0, 0.0], 0.0, 270.0),
        _ => ([0.0, 0.0, 1.0], 0.0, 180.0),
    }
}

/// ItemFrameRenderer.
fn frame(e: &Entity, ty: &EntityType, p: [f32; 3], light: [f32; 3], scene: &Scene, draw: &mut Draw) {
    let Some(m) = &e.more else { return };
    let glows = ty.name.starts_with("glow");
    let light = if glows { light.map(|l| l.max(0.35)) } else { light };
    let (d, tip, way) = hangs(m.side);
    let place = Place::all(&[Place::moved(p[0] + d[0] * 0.46875, p[1] + d[1] * 0.46875, p[2] + d[2] * 0.46875), Place::turned(0, tip), Place::turned(1, way)]);
    if !e.invisible {
        let corner = place.mul(&Place::moved(-0.5, -0.5, -0.5));
        things::block_sides(draw, scene.models.frames[usize::from(glows) + if e.map.is_some() { 2 } else { 0 }].iter().map(|q| (q, [255; 3])), scene.models, scene.moving, &corner, &Place::HERE, light);
    }
    let Some(item) = e.item else { return };
    let out = Place::moved(0.0, 0.0, if e.invisible { 0.5 } else { 0.4375 });
    if let Some(id) = e.map {
        let k = 1.0 / 128.0;
        let place = Place::all(&[place, out, Place::turned(2, (m.turn % 4) as f32 * 90.0 + 180.0), Place::scaled(k, k, k), Place::moved(-64.0, -64.0, -1.0)]);
        scene.paper.map(id, true, &place, if glows { [1.0; 3] } else { light }, draw);
        return;
    }
    let place = Place::all(&[place, out, Place::turned(2, m.turn as f32 * 45.0), Place::scaled(0.5, 0.5, 0.5)]);
    things::item(draw, scene.items, scene.models, scene.moving, item, Where::Fixed, &place, &Place::HERE, if glows { [1.0; 3] } else { light });
}

/// PaintingRenderer.
fn painting(e: &Entity, names: &[String], p: [f32; 3], scene: &Scene, draw: &mut Draw) {
    let (Some(m), Some(name)) = (&e.more, names.get(e.number.max(0) as usize)) else { return };
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    let pictures = &scene.models.pictures;
    let (Some(front), Some(back)) = (pictures.get(&format!("painting/{short}")), pictures.get("painting/back")) else { return };
    let (_, _, way) = hangs(m.side);
    let place = Place::all(&[Place::moved(p[0], p[1], p[2]), Place::turned(1, way)]);
    let [u, v, w, h] = front.map(f32::from);
    let (bu, bv) = (f32::from(back[0]), f32::from(back[1]));
    let (wide, tall) = (w / 16.0, h / 16.0);
    let thick = 1.0 / 32.0;
    let seen = place.point([0.0, 0.0, -1.0]);
    // A piece a block, each in its own light.
    for j in 0..tall.ceil() as i32 {
        for i in 0..wide.ceil() as i32 {
            let (x0, y0) = (i as f32 - wide / 2.0, j as f32 - tall / 2.0);
            let (x1, y1) = ((x0 + 1.0).min(wide / 2.0), (y0 + 1.0).min(tall / 2.0));
            let mid = place.point([(x0 + x1) / 2.0, (y0 + y1) / 2.0, -0.1]).map(|v| v.floor() as i32);
            let (sky, block) = scene.world.light_at(mid[0], mid[1], mid[2]).unwrap_or((15, 0));
            let n: [f32; 3] = std::array::from_fn(|i| seen[i] - p[i]);
            let c = things::lit(scene.air.light(f32::from(sky), f32::from(block)), things::lamps(n));
            // The front looks along -z here, so its left is at the far x.
            let at = |x: f32, y: f32| Vertex::of(place.point([x, y, -thick]), u + (wide / 2.0 - x) * 16.0, v + (tall / 2.0 - y) * 16.0, c);
            draw.quad(Img::Entities, Mode::Solid, [at(x1, y0), at(x0, y0), at(x0, y1), at(x1, y1)]);
            let edge = |a: [f32; 2], b: [f32; 2], draw: &mut Draw| {
                let t = |p: [f32; 2], z: f32, s: f32, t: f32| Vertex::of(place.point([p[0], p[1], z]), bu + s * 16.0, bv + t, c);
                draw.quad(Img::Entities, Mode::Solid, [t(a, -thick, 0.01, 0.1), t(a, thick, 0.01, 0.9), t(b, thick, 0.99, 0.9), t(b, -thick, 0.99, 0.1)]);
            };
            if i == 0 {
                edge([x0, y0], [x0, y1], draw);
            }
            if x1 >= wide / 2.0 {
                edge([x1, y0], [x1, y1], draw);
            }
            if j == 0 {
                edge([x0, y0], [x1, y0], draw);
            }
            if y1 >= tall / 2.0 {
                edge([x0, y1], [x1, y1], draw);
            }
        }
    }
}

/// LightningBoltRenderer, more or less: a bright crooked line down from the sky.
fn bolt(id: i32, p: [f32; 3], draw: &mut Draw) {
    let mut random = crate::math::Random::new(i64::from(id));
    draw.phase(Phase::Late);
    for wide in [0.35f32, 0.2, 0.08] {
        let mut random = random.clone();
        let (mut x, mut z) = (p[0], p[2]);
        for n in 0..8 {
            let (nx, nz) = (x + random.between(-2.5, 2.5), z + random.between(-2.5, 2.5));
            let (y0, y1) = (p[1] + n as f32 * 16.0, p[1] + n as f32 * 16.0 + 16.0);
            for (dx, dz) in [(wide, 0.0), (0.0, wide)] {
                let at = |x: f32, y: f32, z: f32| Vertex::of([x, y, z], 1.0, 1.0, [115, 115, 128, 90]);
                draw.quad(Img::Atlas, Mode::SkyGlow, [at(x - dx, y0, z - dz), at(x + dx, y0, z + dz), at(nx + dx, y1, nz + dz), at(nx - dx, y1, nz - dz)]);
            }
            (x, z) = (nx, nz);
        }
    }
    let _ = random.float();
    draw.phase(Phase::World);
}

/// FishingHookRenderer: the bobber, and the line to its owner's hand.
fn bobber(e: &Entity, p: [f32; 3], light: [f32; 3], around: &Around, scene: &Scene, draw: &mut Draw) {
    let Some([u, v, w, h]) = scene.models.pictures.get("entity/fishing/fishing_hook").map(|p| p.map(f32::from)) else { return };
    let (right, up) = facing(p, scene.air.eye);
    let c = things::lit(light, 1.0);
    let at = |a: f32, b: f32, s: f32, t: f32| Vertex::of(std::array::from_fn(|i| p[i] + (right[i] * a + up[i] * b) * 0.5), u + s * w, v + t * h, c);
    draw.quad(Img::Entities, Mode::Solid, [at(-0.5, -0.5, 0.0, 1.0), at(0.5, -0.5, 1.0, 1.0), at(0.5, 0.5, 1.0, 0.0), at(-0.5, 0.5, 0.0, 0.0)]);
    // From the owner's hand, or from in front of the eye when it is the player.
    let hand = match around.map.get(&e.data).and_then(|o| Some((o, o.mob.as_ref()?))) {
        Some((o, m)) if e.data != scene.me || scene.outside => {
            let (s, c) = horizon_mobs::anim::body_rot(m, scene.partial).to_radians().sin_cos();
            let k = m.model_scale();
            let rod = m.extra.hands[0].is_some_and(|h| h.ends_with("fishing_rod"));
            let side = if rod == m.main_arm_left() { -0.35 } else { 0.35 } * k;
            let a = o.at().map(|v| v as f32);
            let eye = a[1] + if m.extra.crouching { 1.27 - 0.1875 } else { 1.62 } * k;
            [a[0] - c * side - s * 0.8 * k, eye - 0.45 * k, a[2] - s * side + c * 0.8 * k]
        }
        _ => scene.rod,
    };
    let (from, to) = (hand, [p[0], p[1] + 0.25, p[2]]);
    let point = |t: f32| -> [f32; 3] { [to[0] + (from[0] - to[0]) * t, to[1] + (from[1] - to[1]) * (t * t + t) * 0.5, to[2] + (from[2] - to[2]) * t] };
    for n in 0..16 {
        let (a, b) = (point(n as f32 / 16.0), point((n + 1) as f32 / 16.0));
        let far = (0..3).map(|i| (a[i] - scene.air.eye[i]).powi(2)).sum::<f32>().sqrt();
        let half = (far * 0.0012).max(0.002);
        let side = |p: [f32; 3], s: f32| Vertex::of([p[0] + right[0] * half * s, p[1] + half * s, p[2] + right[2] * half * s], 1.0, 1.0, [0, 0, 0, 255]);
        draw.quad(Img::Atlas, Mode::Solid, [side(a, -1.0), side(a, 1.0), side(b, 1.0), side(b, -1.0)]);
    }
}

/// The round shadow under something, on the solid blocks up to two below it.
fn shadow(p: [f32; 3], radius: f32, strong: f32, scene: &Scene, draw: &mut Draw) {
    let Some(s) = scene.atlas.sprites.get("misc/shadow") else { return };
    let [u, v, w, h] = s.at.map(f32::from);
    draw.phase(Phase::World);
    for z in (p[2] - radius).floor() as i32..=(p[2] + radius).floor() as i32 {
        for x in (p[0] - radius).floor() as i32..=(p[0] + radius).floor() as i32 {
            for y in ((p[1] - 2.0).floor() as i32..=(p[1] - 0.01).floor() as i32).rev() {
                let Some(state) = scene.world.state(x, y, z) else { break };
                if !matches!(scene.models.look(state).kind, Kind::Solid | Kind::Cube) {
                    continue;
                }
                let top = (y + 1) as f32;
                let light = scene.world.light_at(x, y + 1, z).map_or(15, |l| l.0.max(l.1));
                let dark = ((1.0 - (p[1] - top) * 0.5) * 0.5 * (0.3 + f32::from(light) / 15.0 * 0.7) * strong).clamp(0.0, 1.0);
                let (x0, x1) = ((x as f32).max(p[0] - radius), ((x + 1) as f32).min(p[0] + radius));
                let (z0, z1) = ((z as f32).max(p[2] - radius), ((z + 1) as f32).min(p[2] + radius));
                let at = |x: f32, z: f32| {
                    let (a, b) = ((x - p[0] + radius) / (2.0 * radius), (z - p[2] + radius) / (2.0 * radius));
                    Vertex::of([x, top + 0.01, z], u + a * w, v + b * h, [255, 255, 255, (dark * 255.0) as u8])
                };
                draw.quad(Img::Atlas, Mode::Blend, [at(x0, z0), at(x0, z1), at(x1, z1), at(x1, z0)]);
                break;
            }
        }
    }
}

/// ExperienceOrbRenderer.
fn orb(e: &Entity, p: [f32; 3], scene: &Scene, draw: &mut Draw) {
    let Some(s) = scene.atlas.sprites.get("misc/orb") else { return };
    let value = if e.number > 0 { e.number } else { e.data };
    let icon = [2477, 1237, 617, 307, 149, 73, 37, 17, 7, 3].iter().position(|v| value >= *v).map_or(0, |i| 10 - i);
    let (u, v) = (f32::from(s.at[0]) + (icon % 4 * 16) as f32, f32::from(s.at[1]) + (icon / 4 * 16) as f32);
    let t = e.born.elapsed().as_secs_f32() * 10.0;
    let c = [((t.sin() + 1.0) * 0.5 * 255.0) as u8, 255, (((t + 4.188_79).sin() + 1.0) * 0.1 * 255.0) as u8, 128];
    let (right, up) = facing(p, scene.air.eye);
    let at = |a: f32, b: f32, s: f32, t: f32| Vertex::of(std::array::from_fn(|i| p[i] + right[i] * a * 0.3 + up[i] * (b * 0.3) + if i == 1 { 0.1 } else { 0.0 }), u + s, v + t, c);
    draw.quad(Img::Atlas, Mode::Blend, [at(-0.5, -0.25, 0.0, 16.0), at(0.5, -0.25, 16.0, 16.0), at(0.5, 0.75, 16.0, 0.0), at(-0.5, 0.75, 0.0, 0.0)]);
}

/// Flames round something that burns (FlameFeatureRenderer), facing the eye.
fn fire(p: [f32; 3], [wide, tall]: [f32; 2], scene: &Scene, draw: &mut Draw) {
    let w = wide * 1.4;
    let (right, _) = facing([p[0], scene.air.eye[1], p[2]], scene.air.eye);
    let mut left = tall / w;
    // Each is a little farther from the eye than the one under it.
    let (mut half, mut near) = (0.5 * w, (0.3 - left.trunc() * 0.02) * w);
    let layers = scene.models.fire.map(|l| l.wrapping_add(scene.moving.get(scene.models.moving[l as usize] as usize).map_or(0, |m| *m as i16 as u16)));
    for i in 0.. {
        if left <= 0.0 {
            break;
        }
        let (layer, flip) = (layers[i % 2], i / 2 % 2 == 0);
        let y = p[1] + i as f32 * 0.45 * w;
        let at = |a: f32, b: f32, u: f32, v: f32| {
            Vertex::block([p[0] + right[0] * a - right[2] * near, y + b, p[2] + right[2] * a + right[0] * near], if flip { 16.0 - u } else { u }, v, layer, [255; 4])
        };
        draw.quad(Img::Blocks, Mode::Solid, [at(-half, 0.0, 0.0, 16.0), at(half, 0.0, 16.0, 16.0), at(half, 1.4 * w, 16.0, 0.0), at(-half, 1.4 * w, 0.0, 0.0)]);
        (left, half, near) = (left - 0.45, half * 0.9, near - 0.03 * w);
    }
}

/// Right and up for something at `p` that always faces the eye.
pub fn facing(p: [f32; 3], eye: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let f: [f32; 3] = std::array::from_fn(|i| eye[i] - p[i]);
    let flat = (f[0] * f[0] + f[2] * f[2]).sqrt().max(1.0e-4);
    let right = [f[2] / flat, 0.0, -f[0] / flat];
    let n = (flat * flat + f[1] * f[1]).sqrt();
    let up = crate::math::cross(f.map(|v| v / n), right);
    (right, up)
}
