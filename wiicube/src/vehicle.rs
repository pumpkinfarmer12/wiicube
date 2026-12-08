//! What the player rides and steers itself: boats (AbstractBoat), horses and camels (AbstractHorse),
//! pigs and striders after their sticks (ItemBasedSteering), nautiluses and happy ghasts. The server
//! takes the rider's word for where they are, within reason.

use crate::pack::{Blocks, Models};
use crate::player::{Input, Player};
use crate::world::World;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Boat,
    Horse,
    Camel,
    Pig,
    Strider,
    Nautilus,
    Ghast,
}

/// What is known of the entity each tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct Beast {
    /// A camel that sits, gets up or lies down.
    pub refuses: bool,
    /// A strider out of the lava.
    pub cold: bool,
    /// Its steering item was just used: it runs for that many ticks.
    pub boost: Option<i32>,
    /// Attributes: how fast it walks and flies, and how strongly it jumps.
    pub speed: f64,
    pub flying: f64,
    pub jump: f64,
}

/// Where a boat is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Status {
    Water,
    Under,
    UnderFlowing,
    Land,
    Air,
}

pub struct Vehicle {
    pub id: i32,
    pub kind: Kind,
    /// Where it is, how it moves and which way it looks; its size too.
    pub body: Player,
    /// A boat's turning, in degrees a tick.
    pub spin: f32,
    pub paddles: [bool; 2],
    status: Status,
    /// How fast a boat came down.
    fell: f64,
    /// Ticks the jump button has been held (below 0 just after a jump), and how hard that makes the jump.
    charging: i32,
    held: bool,
    pub charge: f32,
    /// A jump let go: how hard, in hundredths.
    pub leaps: Option<i32>,
    /// A jump that waits for the ground.
    pending: f32,
    /// Ticks until a camel or a nautilus can dash again.
    pub cooldown: i32,
    /// How far it is into a boost, and how long that takes.
    boost: Option<(i32, i32)>,
}

impl Vehicle {
    pub fn new(id: i32, kind: Kind, pos: [f64; 3], yaw: f32, width: f32, height: f32, models: &Models) -> Vehicle {
        let mut body = Player::new(pos);
        (body.yaw, body.width, body.height) = (yaw, f64::from(width), f64::from(height));
        body.step = match kind {
            Kind::Boat => 0.0,
            Kind::Camel => 1.5,
            _ => 1.0,
        };
        if kind == Kind::Strider {
            body.strides = models.lava();
        }
        Vehicle {
            id,
            kind,
            body,
            spin: 0.0,
            paddles: [false; 2],
            status: Status::Water,
            fell: 0.0,
            charging: 0,
            held: false,
            charge: 0.0,
            leaps: None,
            pending: 0.0,
            cooldown: 0,
            boost: None,
        }
    }

    /// LocalPlayer.jumpableVehicle.
    pub fn jumps(&self) -> bool {
        matches!(self.kind, Kind::Horse | Kind::Camel | Kind::Nautilus)
    }

    /// Whether running makes it faster.
    pub fn sprints(&self) -> bool {
        self.kind == Kind::Camel
    }

    /// One tick. `yaw` and `pitch` are the rider's.
    pub fn tick(&mut self, input: Input, (yaw, pitch): (f32, f32), beast: Beast, world: &World, blocks: &Blocks, models: &Models) {
        if self.kind == Kind::Boat {
            self.boat(input, world, blocks, models);
            return;
        }
        if let Some(total) = beast.boost {
            self.boost = Some((0, total));
        }
        if self.jumps() && !beast.refuses {
            self.charges(input.jump);
        }
        match self.kind {
            Kind::Nautilus => self.nautilus(input, yaw, pitch, beast, world, blocks, models),
            Kind::Ghast => self.ghast(input, yaw, pitch, beast, world, blocks, models),
            _ => self.mount(input, yaw, beast, world, blocks, models),
        }
        self.cooldown -= i32::from(self.cooldown > 0);
    }

    /// LocalPlayer.aiStep: the jump grows while the button is held.
    fn charges(&mut self, jump: bool) {
        let was = std::mem::replace(&mut self.held, jump);
        if self.cooldown > 0 {
            self.charge = 0.0;
            return;
        }
        if self.charging < 0 {
            self.charging += 1;
            if self.charging == 0 {
                self.charge = 0.0;
            }
        }
        if was && !jump {
            self.charging = -10;
            let n = (self.charge * 100.0) as i32;
            self.leaps = Some(n);
            if self.kind != Kind::Camel || self.body.on_ground {
                // PlayerRideableJumping.getPlayerJumpPendingScale.
                self.pending = if n >= 90 { 1.0 } else { 0.4 + 0.4 * n as f32 / 90.0 };
            }
        } else if jump && !was {
            (self.charging, self.charge) = (0, 0.0);
        } else if was {
            self.charging += 1;
            self.charge = if self.charging < 10 { self.charging as f32 * 0.1 } else { 0.8 + 2.0 / (self.charging - 9) as f32 * 0.1 };
        }
    }

    /// AbstractBoat.tick: getStatus, the fluid's push (Entity.baseTick), floatBoat, controlBoat and move.
    fn boat(&mut self, input: Input, world: &World, blocks: &Blocks, models: &Models) {
        let b = &mut self.body;
        b.previous = b.pos;
        let bb = b.bounds();
        let cells = |lo: [f64; 3], hi: [f64; 3]| {
            let (lo, hi) = (lo.map(|v| v.floor() as i32), hi.map(|v| v.ceil() as i32));
            (lo[0]..hi[0]).flat_map(move |x| (lo[1]..hi[1]).flat_map(move |y| (lo[2]..hi[2]).map(move |z| [x, y, z])))
        };
        let fluid = |p: [i32; 3]| world.state(p[0], p[1], p[2]).map(|s| models.look(s).fluid).unwrap_or_default();
        // FluidState.getHeight: a whole block with water over it, else its own height (a float).
        let height = |p: [i32; 3]| {
            let f = fluid(p);
            f.is_water().then(|| if fluid([p[0], p[1] + 1, p[2]]).is_water() { 1.0f32 } else { f.height() })
        };
        // The float sum Java makes of the block's y and that height.
        let top = |p: [i32; 3]| height(p).map(|h| f64::from(p[1] as f32 + h));
        // isUnderwater, checkInWater, getGroundFriction.
        let mut level = f64::MIN;
        let mut status = None;
        for p in cells([bb.min[0], bb.max[1], bb.min[2]], [bb.max[0], bb.max[1] + 0.001, bb.max[2]]) {
            if top(p).is_some_and(|t| bb.max[1] + 0.001 < t) {
                let f = fluid(p);
                level = bb.max[1];
                if f.falls() || f.height() < 0.88 {
                    status = Some(Status::UnderFlowing);
                    break;
                }
                status = Some(Status::Under);
            }
        }
        if status.is_none() {
            for p in cells(bb.min, [bb.max[0], bb.min[1] + 0.001, bb.max[2]]) {
                if let Some(t) = top(p) {
                    level = level.max(t);
                }
            }
            if level > bb.min[1] {
                status = Some(Status::Water);
            }
        }
        // The friction the boat slows by (invFriction), a float.
        let mut slow = 0.9f32;
        let mut status = status.unwrap_or_else(|| {
            // getGroundFriction: the blocks whose shape meets a thin box under it, their friction averaged.
            let (lo, hi) = ([bb.min[0], bb.min[1] - 0.001, bb.min[2]], [bb.max[0], bb.min[1], bb.max[2]]);
            let (x0, x1) = (lo[0].floor() as i32 - 1, hi[0].ceil() as i32 + 1);
            let (z0, z1) = (lo[2].floor() as i32 - 1, hi[2].ceil() as i32 + 1);
            let (y0, y1) = (lo[1].floor() as i32 - 1, hi[1].ceil() as i32 + 1);
            let (mut sum, mut n) = (0.0f32, 0u32);
            for x in x0..x1 {
                for z in z0..z1 {
                    let edge = i32::from(x == x0 || x == x1 - 1) + i32::from(z == z0 || z == z1 - 1);
                    if edge == 2 {
                        continue;
                    }
                    for y in y0..y1 {
                        if edge > 0 && (y == y0 || y == y1 - 1) {
                            continue;
                        }
                        let Some(s) = world.state(x, y, z).filter(|s| *s != 0) else { continue };
                        let (o, at) = (crate::pack::stray(blocks.get(s).strays, x, z), [x, y, z].map(f64::from));
                        if blocks.collision(s).iter().any(|c| (0..3).all(|i| lo[i] < at[i] + c[i + 3] + o[i] && hi[i] > at[i] + c[i] + o[i])) {
                            sum += blocks.get(s).friction;
                            n += 1;
                        }
                    }
                }
            }
            if n == 0 {
                return Status::Air;
            }
            // floatBoat slows by the whole friction this tick: the halving for a player rider only
            // changes the field, which getStatus sets again before it is used.
            slow = sum / n as f32;
            Status::Land
        });
        // Entity.updateFluidInteraction (from baseTick, after getStatus): water and lava push it along.
        {
            let (min, max) = (bb.min.map(|v| v + 0.001), bb.max.map(|v| v - 0.001));
            let mut deep = [0.0f64; 2];
            let mut push = [[0.0f64; 3]; 2];
            let mut n = [0u32; 2];
            for p in cells(min, max) {
                let f = fluid(p);
                if !f.is_some() {
                    continue;
                }
                let above = fluid([p[0], p[1] + 1, p[2]]);
                let t = f64::from(p[1]) + if above.is_some() && above.same(f) { 1.0 } else { f64::from(f.height()) };
                if t < min[1] {
                    continue;
                }
                let k = usize::from(!f.is_water());
                deep[k] = deep[k].max(t - min[1]);
                let mut flow = crate::player::flow(p, f, world, blocks, models);
                if deep[k] < 0.4 {
                    flow = flow.map(|v| v * deep[k]);
                }
                push[k] = std::array::from_fn(|i| push[k][i] + flow[i]);
                n[k] += 1;
            }
            for (k, strength) in [(0, 0.014), (1, 0.007 / 3.0)] {
                let length = push[k].iter().map(|v| v * v).sum::<f64>().sqrt();
                if length < 1.0e-5 {
                    continue;
                }
                let mut by = push[k].map(|v| v / f64::from(n[k]) * strength);
                let l = by.iter().map(|v| v * v).sum::<f64>().sqrt();
                if b.vel[0].abs() < 0.003 && b.vel[2].abs() < 0.003 && l < 0.0045 {
                    by = by.map(|v| v / l * 0.0045);
                }
                b.vel = std::array::from_fn(|i| b.vel[i] + by[i]);
            }
        }
        // floatBoat.
        let (mut gravity, mut lift) = (0.04, 0.0);
        if self.status == Status::Air && !matches!(status, Status::Air | Status::Land) {
            // It comes down on the water and stays on top (getWaterLevelAbove, in floats).
            let mut over = bb.max[1].floor() as i32;
            let end = (bb.max[1] - self.fell).ceil() as i32;
            let above = loop {
                if over >= end {
                    break (end + 1) as f32;
                }
                let h = cells([bb.min[0], f64::from(over), bb.min[2]], [bb.max[0], f64::from(over) + 1.0, bb.max[2]]).filter_map(|p| height(p)).fold(0.0f32, f32::max);
                if h < 1.0 {
                    break over as f32 + h;
                }
                over += 1;
            };
            let y = f64::from(above - b.height as f32) + 0.101;
            if b.fits(y - b.pos[1], world, blocks) {
                (b.pos[1], b.vel[1]) = (y, 0.0);
                self.fell = 0.0;
            }
            status = Status::Water;
        } else {
            match status {
                Status::Water => lift = (level - bb.min[1]) / b.height,
                Status::UnderFlowing => gravity = 7.0e-4,
                Status::Under => (lift, slow) = (f64::from(0.01f32), 0.45),
                Status::Land | Status::Air => {}
            }
            let slow64 = f64::from(slow);
            b.vel = [b.vel[0] * slow64, b.vel[1] - gravity, b.vel[2] * slow64];
            self.spin *= slow;
            if lift > 0.0 {
                b.vel[1] = (b.vel[1] + lift * (0.04 / 0.65)) * 0.75;
            }
        }
        self.status = status;
        // controlBoat.
        let (left, right, up, down) = (input.strafe > 0.3, input.strafe < -0.3, input.forward > 0.3, input.forward < -0.3);
        self.spin += f32::from(i8::from(right) - i8::from(left));
        let mut push = 0.0f32;
        if left != right && !up && !down {
            push += 0.005;
        }
        b.yaw += self.spin;
        if up {
            push += 0.04;
        }
        if down {
            push -= 0.005;
        }
        // Mth.sin and Mth.cos: the table's values, of the float angle.
        b.vel[0] += f64::from(mth_sin(f64::from(-b.yaw * 0.017_453_292)) * push);
        b.vel[2] += f64::from(mth_cos(f64::from(b.yaw * 0.017_453_292)) * push);
        self.paddles = [right && !left || up, left && !right || up];
        // checkFallDamage (inside Entity.move, before a collision zeroes it) keeps lastYd.
        self.fell = b.vel[1];
        let v = b.vel;
        b.move_by(v, world, blocks);
    }

    /// AbstractHorse.tickRidden, getRiddenInput and executeRidersJump.
    fn mount(&mut self, input: Input, yaw: f32, beast: Beast, world: &World, blocks: &Blocks, models: &Models) {
        let b = &mut self.body;
        if !beast.refuses {
            b.yaw = yaw;
        }
        let mut forward = if input.forward <= 0.0 { input.forward * 0.25 } else { input.forward };
        let mut strafe = input.strafe * 0.5;
        if b.on_ground {
            let power = f64::from(std::mem::take(&mut self.pending));
            if power > 0.0 {
                let (s, c) = f64::from(b.yaw).to_radians().sin_cos();
                let up = beast.jump * b.jump_factor(world, blocks);
                if self.kind == Kind::Camel {
                    // Camel.executeRidersJump: it dashes.
                    let far = f64::from(22.2222f32) * power * beast.speed * b.speed_factor(world, blocks);
                    b.vel = [b.vel[0] - s * far, b.vel[1] + f64::from(1.4285f32) * power * up, b.vel[2] + c * far];
                    self.cooldown = 55;
                } else {
                    b.vel[1] = up * power;
                    if forward > 0.0 {
                        b.vel[0] -= 0.4 * s * power;
                        b.vel[2] += 0.4 * c * power;
                    }
                }
            }
        }
        let mut speed = beast.speed;
        match self.kind {
            Kind::Camel => {
                if beast.refuses {
                    (forward, strafe) = (0.0, 0.0);
                }
                speed += if input.sprint && self.cooldown == 0 { f64::from(0.1f32) } else { 0.0 };
            }
            Kind::Pig | Kind::Strider => {
                // ItemBasedSteering: it walks by itself, the rider says where.
                (forward, strafe) = (1.0, 0.0);
                let mut faster = 1.0;
                if let Some((at, total)) = &mut self.boost {
                    *at += 1;
                    if *at > *total {
                        self.boost = None;
                    } else {
                        faster += 1.15 * (f64::from(*at) / f64::from(*total) * core::f64::consts::PI).sin();
                    }
                }
                speed *= faster * if self.kind == Kind::Pig { 0.225 } else if beast.cold { f64::from(0.35f32) } else { f64::from(0.55f32) };
            }
            _ => {}
        }
        b.walk_speed = speed as f32;
        b.tick(Input { forward, strafe, ..Input::default() }, world, blocks, models);
        if matches!(self.kind, Kind::Horse | Kind::Camel) {
            b.float();
        }
    }

    /// Where a rider wants to go who looks up and down too.
    fn heads(input: Input, pitch: f32) -> [f64; 3] {
        let (s, c) = f64::from(pitch).to_radians().sin_cos();
        let z = f64::from(input.forward) * 0.98;
        let (forward, up) = match z {
            0.0 => (0.0, 0.0),
            z if z < 0.0 => (c * -0.5, s * 0.5),
            _ => (c, -s),
        };
        [f64::from(input.strafe) * 0.98, up, forward]
    }

    /// AbstractNautilus.
    #[allow(clippy::too_many_arguments)]
    fn nautilus(&mut self, input: Input, yaw: f32, pitch: f32, beast: Beast, world: &World, blocks: &Blocks, models: &Models) {
        let b = &mut self.body;
        b.yaw += wrap(yaw - b.yaw) * 0.5;
        let power = f64::from(std::mem::take(&mut self.pending));
        if power > 0.0 {
            let far = if b.in_water { f64::from(1.2f32) } else { 0.5 } * power * beast.speed * b.speed_factor(world, blocks);
            let ((sp, cp), (sy, cy)) = (f64::from(pitch).to_radians().sin_cos(), f64::from(yaw).to_radians().sin_cos());
            b.vel = [b.vel[0] - sy * cp * far, b.vel[1] - sp * far, b.vel[2] + cy * cp * far];
            self.cooldown = 40;
        }
        let way = Self::heads(input, pitch);
        if b.wets(world, blocks, models) {
            b.drift(way, f64::from(0.0325f32) * beast.speed, 0.9, world, blocks);
        } else {
            b.walk_speed = (0.02 * beast.speed) as f32;
            b.tick(Input { forward: way[2] as f32, strafe: way[0] as f32, ..Input::default() }, world, blocks, models);
        }
    }

    /// HappyGhast.
    #[allow(clippy::too_many_arguments)]
    fn ghast(&mut self, input: Input, yaw: f32, pitch: f32, beast: Beast, world: &World, blocks: &Blocks, models: &Models) {
        let b = &mut self.body;
        b.yaw += wrap(yaw - b.yaw) * 0.08;
        let mut way = Self::heads(input, pitch);
        way[1] += if input.jump { 0.5 } else { 0.0 };
        let way = way.map(|v| v * f64::from(3.9f32) * beast.flying);
        let slow = if b.wets(world, blocks, models) { f64::from(0.8f32) } else { f64::from(0.91f32) };
        b.drift(way, beast.flying * 5.0 / 3.0, slow, world, blocks);
    }
}

fn wrap(d: f32) -> f32 {
    (d + 180.0).rem_euclid(360.0) - 180.0
}

/// Mth.sin: the table's value (65536 steps to a turn), not the exact sine.
fn mth_sin(d: f64) -> f32 {
    (((d * 10430.378350470453) as i64 & 65535) as f64 / 10430.378350470453).sin() as f32
}

/// Mth.cos.
fn mth_cos(d: f64) -> f32 {
    (((d * 10430.378350470453 + 16384.0) as i64 & 65535) as f64 / 10430.378350470453).sin() as f32
}
