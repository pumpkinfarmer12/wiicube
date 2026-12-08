//! The local player's movement, as vanilla's does it (LivingEntity.travel, Player.travel,
//! Entity.move and Entity.collide), against the blocks' collision shapes from the block pack. The
//! server simulates the same moves and corrects a client that strays, so the rules here follow
//! vanilla's numbers: gravity 0.08 with 0.98 drag, ground friction × 0.91, a 0.42 jump, a 0.6
//! step-up. It ticks 20 times a second; the camera interpolates between ticks.

use crate::pack::{Blocks, Fluid, Models, Odd};
use crate::world::World;

// Vanilla keeps entity sizes as floats (EntityDimensions): the box is 0.6f wide, which as a
// double is 0.6000000238418579. The server builds its box from those; a box of exactly 0.6
// stops flush against a wall 1.2e-8 short of where the server's would, and Paper (Moonrise)
// counts that sliver as clipping into the wall and pulls the player back.
pub const WIDTH: f64 = 0.6f32 as f64;
pub const HEIGHT: f64 = 1.8f32 as f64;
pub const EYE: f64 = 1.62f32 as f64;
pub const SNEAK_EYE: f64 = 1.27f32 as f64;
const SNEAK_HEIGHT: f64 = 1.5;
/// Swimming, gliding, or crawling under something.
const LOW: f64 = 0.6f32 as f64;
const LOW_EYE: f64 = 0.4f32 as f64;
const STEP: f64 = 0.6;
/// The fastest along and down a ladder.
const CLIMB: f64 = 0.15f32 as f64;
const EPSILON: f64 = 1.0e-7;

/// What the controls ask for this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Input {
    /// -1..1, positive forward.
    pub forward: f32,
    /// -1..1, positive left (vanilla's xxa).
    pub strafe: f32,
    pub jump: bool,
    pub sneak: bool,
    /// The sprint button is down (or toggled on).
    pub sprint: bool,
    /// Too hungry or blind to sprint.
    pub tired: bool,
    /// Eating, drawing a bow: at a fifth of the speed.
    pub using: bool,
}

/// What effects, attributes and boots do to how one moves.
#[derive(Clone, Copy, Debug)]
pub struct Gifts {
    pub levitation: Option<i32>,
    pub grace: bool,
    pub weaving: bool,
    /// Leather boots, which powder snow carries.
    pub light_boots: bool,
    pub auto_jump: bool,
    /// What a jump boost adds to a jump, and whether the player falls slowly.
    pub lift: f64,
    pub floats: bool,
    pub jump: f64,
    pub gravity: f64,
    pub sneak_speed: f32,
    /// Depth strider, soul speed.
    pub in_water: f64,
    pub on_ground: f64,
}

impl Default for Gifts {
    fn default() -> Gifts {
        Gifts {
            levitation: None,
            grace: false,
            weaving: false,
            light_boots: false,
            auto_jump: false,
            lift: 0.0,
            floats: false,
            jump: f64::from(0.42f32),
            gravity: 0.08,
            sneak_speed: 0.3,
            in_water: 0.0,
            on_ground: 0.0,
        }
    }
}

/// What the server says of the player's body, which outlasts levels.
#[derive(Clone, Copy, Debug)]
pub struct Body {
    pub gifts: Gifts,
    pub walk_speed: f32,
    pub step: f64,
    pub may_fly: bool,
    pub fly_speed: f32,
    /// What speed the view counts as ordinary.
    pub usual_speed: f32,
}

impl Default for Body {
    fn default() -> Body {
        Body { gifts: Gifts::default(), walk_speed: 0.1, step: STEP, may_fly: false, fly_speed: 0.05, usual_speed: 0.1 }
    }
}

/// Who walks into blocks: some give way to some (scaffolding, powder snow).
#[derive(Clone, Copy)]
pub struct Who {
    feet: f64,
    sneaking: bool,
    light: bool,
    fall: f64,
    /// The world's border, if it is in the way.
    border: Option<[f64; 4]>,
    /// Still lava, if it carries them.
    strides: Option<u16>,
}

#[derive(Clone, Copy, Debug)]
pub struct Aabb {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Aabb {
    fn moved(&self, d: [f64; 3]) -> Aabb {
        Aabb { min: std::array::from_fn(|i| self.min[i] + d[i]), max: std::array::from_fn(|i| self.max[i] + d[i]) }
    }

    /// Grown toward a movement (AABB.expandTowards).
    fn expanded(&self, d: [f64; 3]) -> Aabb {
        Aabb {
            min: std::array::from_fn(|i| self.min[i] + d[i].min(0.0)),
            max: std::array::from_fn(|i| self.max[i] + d[i].max(0.0)),
        }
    }
}

/// How far the box can move along `axis` (at most `d`) before it hits one of `boxes`
/// (VoxelShape.collide, with its 1e-7 tolerance).
fn clip(boxes: &[Aabb], bb: &Aabb, axis: usize, mut d: f64) -> f64 {
    if d == 0.0 {
        return 0.0;
    }
    let (a1, a2) = ((axis + 1) % 3, (axis + 2) % 3);
    for b in boxes {
        let overlaps = |a: usize| b.max[a] - EPSILON > bb.min[a] && b.min[a] + EPSILON < bb.max[a];
        if !overlaps(a1) || !overlaps(a2) {
            continue;
        }
        if d > 0.0 && b.min[axis] >= bb.max[axis] - EPSILON {
            d = d.min(b.min[axis] - bb.max[axis]);
        } else if d < 0.0 && b.max[axis] <= bb.min[axis] + EPSILON {
            d = d.max(b.max[axis] - bb.min[axis]);
        }
    }
    d
}

/// Entity.collideWithShapes: y first, then the larger horizontal axis.
pub fn collide_with(boxes: &[Aabb], bb: Aabb, m: [f64; 3]) -> [f64; 3] {
    let mut out = [0.0; 3];
    let mut bb = bb;
    out[1] = clip(boxes, &bb, 1, m[1]);
    bb = bb.moved([0.0, out[1], 0.0]);
    let order = if m[0].abs() < m[2].abs() { [2, 0] } else { [0, 2] };
    for axis in order {
        out[axis] = clip(boxes, &bb, axis, m[axis]);
        let mut d = [0.0; 3];
        d[axis] = out[axis];
        bb = bb.moved(d);
    }
    out
}

/// The collision boxes of every block the region touches, in world space. Where no chunk is
/// loaded the space counts as solid.
pub fn colliders(region: &Aabb, who: &Who, world: &World, blocks: &Blocks) -> Vec<Aabb> {
    let lo: [i32; 3] = std::array::from_fn(|i| (region.min[i] - EPSILON).floor() as i32 - if i == 1 { 1 } else { 0 });
    let hi: [i32; 3] = std::array::from_fn(|i| (region.max[i] + EPSILON).floor() as i32);
    let mut out = Vec::new();
    if let Some([x0, z0, x1, z1]) = who.border {
        let (x0, z0, x1, z1, far) = (x0.floor(), z0.floor(), x1.ceil(), z1.ceil(), 1.0e9);
        out.push(Aabb { min: [-far; 3], max: [x0, far, far] });
        out.push(Aabb { min: [-far; 3], max: [far, far, z0] });
        out.push(Aabb { min: [x1, -far, -far], max: [far; 3] });
        out.push(Aabb { min: [-far, -far, z1], max: [far; 3] });
    }
    for x in lo[0]..=hi[0] {
        for z in lo[2]..=hi[2] {
            if !world.loaded(x, z) {
                out.push(Aabb { min: [x as f64, lo[1] as f64, z as f64], max: [x as f64 + 1.0, hi[1] as f64 + 1.0, z as f64 + 1.0] });
                continue;
            }
            for y in lo[1]..=hi[1] {
                let Some(state) = world.state(x, y, z) else { continue };
                if state == 0 {
                    continue;
                }
                let at = [x, y, z].map(f64::from);
                // LiquidBlock.getCollisionShape: what can stand on it does.
                if who.strides == Some(state) && who.feet > at[1] + 0.5 - f64::from(1.0e-5f32) && !lava(world.state(x, y + 1, z), blocks) {
                    out.push(Aabb { min: at, max: [at[0] + 1.0, at[1] + 0.5, at[2] + 1.0] });
                    continue;
                }
                let p = blocks.get(state);
                let mut put = |b: [f64; 6]| out.push(Aabb { min: std::array::from_fn(|i| at[i] + b[i]), max: std::array::from_fn(|i| at[i] + b[i + 3]) });
                let above = |top: f64| who.feet > top - f64::from(1.0e-5f32);
                match p.odd {
                    // ScaffoldingBlock.getCollisionShape: it carries who stands on it, unless sneaking.
                    Odd::Scaffold | Odd::ScaffoldFloor if !above(at[1] + 1.0) || who.sneaking => {
                        if p.odd == Odd::ScaffoldFloor && above(at[1]) {
                            put([0.0, 0.0, 0.0, 1.0, 0.125, 1.0]);
                        }
                        continue;
                    }
                    Odd::Snow => {
                        if who.fall > 2.5 {
                            put([0.0, 0.0, 0.0, 1.0, f64::from(0.9f32), 1.0]);
                        } else if who.light && above(at[1] + 1.0) && !who.sneaking {
                            put([0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
                        }
                        continue;
                    }
                    _ => {}
                }
                let o = crate::pack::stray(p.strays, x, z);
                for b in blocks.collision(state) {
                    put(std::array::from_fn(|i| b[i] + o[i % 3]));
                }
            }
        }
    }
    out
}

/// Lava, as against water: it shines.
fn lava(state: Option<u16>, blocks: &Blocks) -> bool {
    state.is_some_and(|s| blocks.get(s).liquid && blocks.get(s).emission == 15)
}

pub struct Player {
    /// Feet, at the middle of the box's bottom.
    pub pos: [f64; 3],
    /// Where it was last tick, for drawing between ticks.
    pub previous: [f64; 3],
    pub vel: [f64; 3],
    pub on_ground: bool,
    pub horizontal_collision: bool,
    /// Vanilla's angles in degrees (yaw 0 faces +z; pitch positive looks down).
    pub yaw: f32,
    pub pitch: f32,
    pub flying: bool,
    pub may_fly: bool,
    /// Least x and z, most x and z of the world.
    pub border: [f64; 4],
    /// Spectators pass through blocks.
    pub no_clip: bool,
    pub fly_speed: f32,
    pub walk_speed: f32,
    pub sprinting: bool,
    pub sneaking: bool,
    pub in_water: bool,
    pub swimming: bool,
    /// Gliding on an elytra.
    pub gliding: bool,
    /// A rocket pushes.
    pub pushed: bool,
    /// Ticks a riptide's spin still has.
    pub spin: u8,
    /// How high the eye is, a tick ago and now.
    eye: [f64; 2],
    pub gifts: Gifts,
    /// A collision that only grazes a wall.
    minor: bool,
    /// The block that carries it, if any.
    support: Option<[i32; 3]>,
    /// How far it has fallen.
    pub fall: f64,
    /// Webs and such: what the next move is cut to.
    stuck: [f64; 3],
    jump_delay: u8,
    /// LocalPlayer.sprintTriggerTime: a second push forward within it sprints.
    sprint_trigger: u8,
    /// Pushing forward last tick.
    had_impulse: bool,
    /// How deep it stands in water and in lava.
    wet: f64,
    lava: f64,
    pub eye_wet: bool,
    in_snow: [bool; 2],
    /// Jumps by itself at a step.
    hop: bool,
    /// What it wants to move, for what walls stop.
    wish: [f32; 2],
    /// Its speed last tick, sprinting counted.
    pace: f64,
    /// Its box, and how high it steps: mounts move by the same rules.
    pub width: f64,
    pub height: f64,
    pub step: f64,
    /// Still lava's number, for a strider.
    pub strides: Option<u16>,
}

impl Player {
    pub fn new(pos: [f64; 3]) -> Player {
        Player {
            pos,
            previous: pos,
            vel: [0.0; 3],
            on_ground: false,
            horizontal_collision: false,
            yaw: 0.0,
            pitch: 0.0,
            flying: false,
            may_fly: false,
            border: [-3.0e7, -3.0e7, 3.0e7, 3.0e7],
            no_clip: false,
            fly_speed: 0.05,
            walk_speed: 0.1,
            sprinting: false,
            sneaking: false,
            in_water: false,
            swimming: false,
            gliding: false,
            pushed: false,
            spin: 0,
            eye: [EYE; 2],
            gifts: Gifts::default(),
            minor: false,
            support: None,
            fall: 0.0,
            stuck: [0.0; 3],
            jump_delay: 0,
            sprint_trigger: 0,
            had_impulse: false,
            wet: 0.0,
            lava: 0.0,
            eye_wet: false,
            in_snow: [false; 2],
            hop: false,
            wish: [0.0; 2],
            pace: 0.1,
            width: WIDTH,
            height: HEIGHT,
            step: STEP,
            strides: None,
        }
    }

    pub fn bounds(&self) -> Aabb {
        // EntityDimensions.makeBoundingBox: half the float width, as a float, then widened.
        let h = f64::from(self.width as f32 / 2.0);
        let [x, y, z] = self.pos;
        Aabb { min: [x - h, y, z - h], max: [x + h, y + self.height, z + h] }
    }

    /// Whether it stands in a block's space.
    pub fn touches(&self, p: [i32; 3]) -> bool {
        let b = self.bounds();
        (0..3).all(|i| b.min[i] < f64::from(p[i]) + 1.0 && b.max[i] > f64::from(p[i]))
    }

    fn who(&self) -> Who {
        // WorldBorder.isInsideCloseToBorder: one who is outside may walk back in.
        let ([x0, z0, x1, z1], [x, _, z]) = (self.border, self.pos);
        let border = (-1.0..2.0).contains(&(x - x0).min(x1 - x).min(z - z0).min(z1 - z)).then_some(self.border);
        Who { feet: self.pos[1], sneaking: self.sneaking, light: self.gifts.light_boots, fall: self.fall, border, strides: self.strides }
    }

    fn gravity(&self) -> f64 {
        if self.gifts.floats && self.vel[1] <= 0.0 { self.gifts.gravity.min(0.01) } else { self.gifts.gravity }
    }

    /// Player.updatePlayerPose: as tall as what it does, or as there is room for.
    fn pose(&mut self, world: &World, blocks: &Blocks) {
        if self.width != WIDTH {
            return;
        }
        let wanted = if self.swimming || self.gliding || self.spin > 0 { LOW } else if self.sneaking { SNEAK_HEIGHT } else { HEIGHT };
        let mut tall = wanted;
        if !self.no_clip {
            for h in [wanted, SNEAK_HEIGHT, LOW] {
                tall = tall.min(h);
                let mut b = Player::new(self.pos).bounds();
                b = Aabb { min: b.min.map(|v| v + 1.0e-7), max: [b.max[0] - 1.0e-7, self.pos[1] + tall - 1.0e-7, b.max[2] - 1.0e-7] };
                if !colliders(&b, &self.who(), world, blocks).iter().any(|c| (0..3).all(|i| c.min[i] < b.max[i] && c.max[i] > b.min[i])) {
                    break;
                }
            }
        }
        self.height = tall;
        let eye = if tall == LOW { LOW_EYE } else if tall == SNEAK_HEIGHT { SNEAK_EYE } else { EYE };
        // Camera.tick: halfway there each tick.
        self.eye = [self.eye[1], self.eye[1] + (eye - self.eye[1]) * 0.5];
    }

    fn look(&self) -> [f64; 3] {
        let (sp, cp) = f64::from(self.pitch).to_radians().sin_cos();
        let (sy, cy) = f64::from(self.yaw).to_radians().sin_cos();
        [-sy * cp, -sp, cy * cp]
    }

    /// Lets go into a glide, if it is falling.
    pub fn glide(&mut self) -> bool {
        let can = !self.on_ground && !self.flying && !self.in_water && !self.gliding && !self.no_clip;
        self.gliding |= can;
        can
    }

    /// TridentItem.releaseUsing: a riptide throws its bearer.
    pub fn riptide(&mut self, strength: f64, world: &World, blocks: &Blocks) {
        let look = self.look();
        self.vel = std::array::from_fn(|i| self.vel[i] + look[i] * strength);
        self.spin = 20;
        if self.on_ground {
            self.move_by([0.0, f64::from(1.199_999_9f32), 0.0], world, blocks);
        }
    }

    /// LivingEntity.updateFallFlyingMovement.
    fn travel_gliding(&mut self, world: &World, blocks: &Blocks) {
        let look = self.look();
        if self.pushed {
            // FireworkRocketEntity.tick.
            for i in 0..3 {
                self.vel[i] += look[i] * 0.1 + (look[i] * 1.5 - self.vel[i]) * 0.5;
            }
        }
        let f = f64::from(self.pitch).to_radians();
        let flat = (look[0] * look[0] + look[2] * look[2]).sqrt();
        let fast = (self.vel[0] * self.vel[0] + self.vel[2] * self.vel[2]).sqrt();
        let c = f.cos().powi(2);
        self.vel[1] += self.gravity() * (c * 0.75 - 1.0);
        if flat > 0.0 {
            if self.vel[1] < 0.0 {
                let d = self.vel[1] * -0.1 * c;
                self.vel = [self.vel[0] + look[0] * d / flat, self.vel[1] + d, self.vel[2] + look[2] * d / flat];
            }
            if f < 0.0 {
                let d = fast * -f.sin() * 0.04;
                self.vel = [self.vel[0] - look[0] * d / flat, self.vel[1] + d * 3.2, self.vel[2] - look[2] * d / flat];
            }
            self.vel[0] += (look[0] / flat * fast - self.vel[0]) * 0.1;
            self.vel[2] += (look[2] / flat * fast - self.vel[2]) * 0.1;
        }
        self.vel = [self.vel[0] * 0.99, self.vel[1] * 0.98, self.vel[2] * 0.99];
        let v = self.vel;
        self.move_by(v, world, blocks);
        self.gliding = !self.on_ground;
    }

    /// Entity.collide: blocks in the way, then stepping up onto ones no higher than 0.6.
    fn collide(&self, m: [f64; 3], world: &World, blocks: &Blocks) -> [f64; 3] {
        let bb = self.bounds();
        if self.no_clip {
            return m;
        }
        let boxes = colliders(&bb.expanded(m), &self.who(), world, blocks);
        let out = collide_with(&boxes, bb, m);
        let (cx, cz, cy) = (m[0] != out[0], m[2] != out[2], m[1] != out[1]);
        let landed = cy && m[1] < 0.0;
        if (landed || self.on_ground) && (cx || cz) {
            let raised = if landed { bb.moved([0.0, out[1], 0.0]) } else { bb };
            let mut region = raised.expanded([m[0], self.step, m[2]]);
            if !landed {
                region = region.expanded([0.0, -1.0e-5, 0.0]);
            }
            let boxes = colliders(&region, &self.who(), world, blocks);
            // Candidate heights: the tops and bottoms of boxes within a step, lowest first.
            let mut heights: Vec<f64> = boxes
                .iter()
                .flat_map(|b| [b.min[1], b.max[1]])
                .map(|y| ((y - raised.min[1]) as f32) as f64)
                .filter(|&h| (0.0..=self.step).contains(&h) && h != out[1])
                .collect();
            heights.sort_by(f64::total_cmp);
            heights.dedup();
            for h in heights {
                let stepped = collide_with(&boxes, raised, [m[0], h, m[2]]);
                if stepped[0] * stepped[0] + stepped[2] * stepped[2] > out[0] * out[0] + out[2] * out[2] {
                    let d = bb.min[1] - raised.min[1];
                    return [stepped[0], stepped[1] - d, stepped[2]];
                }
            }
        }
        out
    }

    /// Entity.move, as far as a player walking needs it: collide, land, bounce, stop against walls.
    pub fn move_by(&mut self, mut m: [f64; 3], world: &World, blocks: &Blocks) {
        if self.no_clip {
            self.pos = std::array::from_fn(|i| self.pos[i] + m[i]);
            (self.horizontal_collision, self.on_ground, self.support) = (false, false, None);
            return;
        }
        if self.stuck != [0.0; 3] {
            let s = std::mem::take(&mut self.stuck);
            m = std::array::from_fn(|i| m[i] * s[i]);
            self.vel = [0.0; 3];
        }
        let m = self.back_off(m, world, blocks);
        let out = self.collide(m, world, blocks);
        for (p, d) in self.pos.iter_mut().zip(out) {
            *p += d;
        }
        let (cx, cz, cy) = ((m[0] - out[0]).abs() >= f64::from(1.0e-5f32), (m[2] - out[2]).abs() >= f64::from(1.0e-5f32), m[1] != out[1]);
        self.horizontal_collision = cx || cz;
        self.minor = self.horizontal_collision && self.grazes(out);
        let landed = cy && m[1] < 0.0;
        self.on_ground = landed;
        self.support = landed.then(|| self.carried_by(out, world, blocks)).flatten();
        let under = self.under(0.2, world);
        // Entity.restituteMovementAfterCollisions: slime and beds throw back who falls on them.
        let old = self.vel[1];
        if cx {
            self.vel[0] = 0.0;
        }
        if cz {
            self.vel[2] = 0.0;
        }
        if cy {
            let gravity = self.gravity();
            let back = match blocks.get(under).odd {
                _ if !landed || self.sneaking || -old <= gravity => 0.0,
                Odd::Slime => 1.0,
                Odd::Bed(_) | Odd::Springy => 0.75,
                _ => 0.0,
            };
            self.vel[1] = 0.0;
            if back > 0.0 {
                let part = out[1] / old;
                self.vel[1] = (part * gravity - old) * (1.0 + part * (f64::from(0.98f32) - 1.0)) * back;
            }
        }
        if self.on_ground {
            self.fall = 0.0;
        } else if out[1] < 0.0 {
            self.fall -= out[1];
        }
        // Entity.getBlockSpeedFactor: soul sand, honey.
        if !self.flying && !self.gliding {
            let slow = self.speed_factor(world, blocks);
            let slow = slow + self.gifts.on_ground * (1.0 - slow);
            self.vel[0] *= slow;
            self.vel[2] *= slow;
        }
    }

    /// LocalPlayer.isHorizontalCollisionMinor: walls nearly along the way don't end a sprint.
    fn grazes(&self, out: [f64; 3]) -> bool {
        let (s, c) = f64::from(self.yaw).to_radians().sin_cos();
        let (x, z) = (f64::from(self.wish[0]), f64::from(self.wish[1]));
        let (gx, gz) = (x * c - z * s, z * c + x * s);
        let (a, b) = (gx * gx + gz * gz, out[0] * out[0] + out[2] * out[2]);
        a >= 1.0e-5 && b >= 1.0e-5 && ((gx * out[0] + gz * out[2]) / (a * b).sqrt()).clamp(-1.0, 1.0).acos() < 0.139_626_34
    }

    /// Entity.checkSupportingBlock: of the blocks the box stands on, the nearest.
    fn carried_by(&self, moved: [f64; 3], world: &World, blocks: &Blocks) -> Option<[i32; 3]> {
        let bb = self.bounds();
        let thin = Aabb { min: [bb.min[0], bb.min[1] - 1.0e-6, bb.min[2]], max: [bb.max[0], bb.min[1], bb.max[2]] };
        let find = |b: Aabb| {
            let mut best: Option<(f64, [i32; 3])> = None;
            for x in b.min[0].floor() as i32..=b.max[0].floor() as i32 {
                for z in b.min[2].floor() as i32..=b.max[2].floor() as i32 {
                    // Fences reach into the block over them.
                    for y in b.min[1].floor() as i32 - 1..=b.max[1].floor() as i32 {
                        let Some(state) = world.state(x, y, z).filter(|s| *s != 0) else { continue };
                        let o = crate::pack::stray(blocks.get(state).strays, x, z);
                        let at = [x, y, z].map(f64::from);
                        if blocks.collision(state).iter().any(|c| (0..3).all(|i| b.min[i] < at[i] + c[i + 3] + o[i] && b.max[i] > at[i] + c[i] + o[i])) {
                            let d: f64 = (0..3).map(|i| (at[i] + 0.5 - self.pos[i]).powi(2)).sum();
                            if best.is_none_or(|(n, _)| d < n) {
                                best = Some((d, [x, y, z]));
                            }
                        }
                    }
                }
            }
            best.map(|b| b.1)
        };
        find(thin).or_else(|| find(thin.moved([-moved[0], 0.0, -moved[2]])))
    }

    /// Entity.getOnPos: the block that far below the feet, or of what carries them.
    fn under(&self, off: f64, world: &World) -> u16 {
        let [x, _, z] = self.support.unwrap_or(self.pos.map(|v| v.floor() as i32));
        world.state(x, (self.pos[1] - off).floor() as i32, z).unwrap_or(0)
    }

    /// Entity.moveRelative: the input turned by the yaw, scaled to `speed`.
    fn move_relative(&mut self, speed: f64, input: &Input) {
        let (mut x, mut z) = (f64::from(input.strafe), f64::from(input.forward));
        let length = x * x + z * z;
        if length < 1.0e-7 {
            return;
        }
        if length > 1.0 {
            let l = length.sqrt();
            x /= l;
            z /= l;
        }
        x *= speed;
        z *= speed;
        let (sin, cos) = (f64::from(self.yaw.to_radians().sin()), f64::from(self.yaw.to_radians().cos()));
        self.vel[0] += x * cos - z * sin;
        self.vel[2] += z * cos + x * sin;
    }

    /// Entity.updateFluidInteraction: how deep it is in water and lava, and what their currents do.
    fn fluids(&mut self, world: &World, blocks: &Blocks, models: &Models) {
        let bb = self.bounds();
        let (min, max) = (bb.min.map(|v| v + 0.001), bb.max.map(|v| v - 0.001));
        let fluid = |p: [i32; 3]| world.state(p[0], p[1], p[2]).map(|s| models.look(s).fluid).unwrap_or_default();
        let mut deep = [0.0f64; 2];
        let mut push = [[0.0f64; 3]; 2];
        let mut n = [0u32; 2];
        for x in min[0].floor() as i32..max[0].ceil() as i32 {
            for y in min[1].floor() as i32..max[1].ceil() as i32 {
                for z in min[2].floor() as i32..max[2].ceil() as i32 {
                    let f = fluid([x, y, z]);
                    if !f.is_some() {
                        continue;
                    }
                    let above = fluid([x, y + 1, z]);
                    let top = f64::from(y) + if above.is_some() && above.same(f) { 1.0 } else { f64::from(f.height()) };
                    if top < min[1] {
                        continue;
                    }
                    let k = usize::from(!f.is_water());
                    deep[k] = deep[k].max(top - min[1]);
                    let mut flow = flow([x, y, z], f, world, blocks, models);
                    if deep[k] < 0.4 {
                        flow = flow.map(|v| v * deep[k]);
                    }
                    push[k] = std::array::from_fn(|i| push[k][i] + flow[i]);
                    n[k] += 1;
                }
            }
        }
        (self.wet, self.lava) = (deep[0], deep[1]);
        if !self.flying {
            for (k, strength) in [(0, 0.014), (1, 0.007 / 3.0)] {
                let length = push[k].iter().map(|v| v * v).sum::<f64>().sqrt();
                if length < 1.0e-5 {
                    continue;
                }
                let mut by = push[k].map(|v| v / f64::from(n[k]) * strength);
                let l = by.iter().map(|v| v * v).sum::<f64>().sqrt();
                if self.vel[0].abs() < 0.003 && self.vel[2].abs() < 0.003 && l < 0.0045 {
                    by = by.map(|v| v / l * 0.0045);
                }
                self.vel = std::array::from_fn(|i| self.vel[i] + by[i]);
            }
        }
        let eye = [self.pos[0], self.pos[1] + self.eye[1], self.pos[2]];
        let c = eye.map(|v| v.floor() as i32);
        let f = fluid(c);
        self.eye_wet = f.is_water() && (fluid([c[0], c[1] + 1, c[2]]).is_water() || eye[1] < f64::from(c[1]) + f64::from(f.height()));
    }

    /// Whether the feet are in something to climb.
    fn climbing(&self, world: &World, blocks: &Blocks) -> bool {
        let [x, y, z] = self.pos.map(|v| v.floor() as i32);
        world.state(x, y, z).is_some_and(|s| blocks.get(s).climbable)
    }

    /// Player.maybeBackOffFromEdge: sneaking on the ground, a step that would leave nothing to stand
    /// on is cut short.
    fn back_off(&self, mut m: [f64; 3], world: &World, blocks: &Blocks) -> [f64; 3] {
        if !self.sneaking || !self.on_ground || m[1] > 0.0 {
            return m;
        }
        let bb = self.bounds();
        let e = 1.0e-7;
        let drop = |dx: f64, dz: f64| {
            let below = Aabb {
                min: [bb.min[0] + e + dx, bb.min[1] - self.step - e, bb.min[2] + e + dz],
                max: [bb.max[0] - e + dx, bb.min[1], bb.max[2] - e + dz],
            };
            !colliders(&below, &self.who(), world, blocks).iter().any(|b| (0..3).all(|i| b.min[i] < below.max[i] && b.max[i] > below.min[i]))
        };
        let shorter = |v: f64| if v.abs() <= 0.05 { 0.0 } else { v - 0.05 * v.signum() };
        while m[0] != 0.0 && drop(m[0], 0.0) {
            m[0] = shorter(m[0]);
        }
        while m[2] != 0.0 && drop(0.0, m[2]) {
            m[2] = shorter(m[2]);
        }
        while m[0] != 0.0 && m[2] != 0.0 && drop(m[0], m[2]) {
            (m[0], m[2]) = (shorter(m[0]), shorter(m[2]));
        }
        m
    }

    /// One tick (LocalPlayer.aiStep, LivingEntity.aiStep and travel).
    pub fn tick(&mut self, input: Input, world: &World, blocks: &Blocks, models: &Models) {
        self.previous = self.pos;
        // The player doesn't move until the chunk it stands in has arrived.
        if !world.loaded(self.pos[0].floor() as i32, self.pos[2].floor() as i32) {
            return;
        }
        let mut input = input;
        let person = self.width == WIDTH;
        self.in_snow = [false, self.in_snow[0]];
        self.fluids(world, blocks, models);
        self.in_water = self.wet > 0.0 && !self.no_clip;
        input.jump |= std::mem::take(&mut self.hop);
        self.sneaking = input.sneak && !self.flying;
        // Entity.updateSwimming.
        let feet = self.pos.map(|v| v.floor() as i32);
        let fluid = |p: [i32; 3]| world.state(p[0], p[1], p[2]).map(|s| models.look(s).fluid).unwrap_or_default();
        self.swimming = person && !self.flying && self.sprinting && self.in_water && (self.swimming || self.eye_wet && fluid(feet).is_water());
        // LocalPlayer.isMovingSlowly: sneaking, or under something low.
        let low = person && !self.flying && !self.swimming && !self.gliding && (self.sneaking || self.height < HEIGHT);
        self.sprint(&input, low);
        if input.using {
            input.forward *= 0.2;
            input.strafe *= 0.2;
        }
        if low {
            input.forward *= self.gifts.sneak_speed;
            input.strafe *= self.gifts.sneak_speed;
        }
        input.forward *= 0.98;
        input.strafe *= 0.98;
        self.wish = [input.strafe, input.forward];
        // LocalPlayer.goDownInWater.
        if self.in_water && self.sneaking {
            self.vel[1] -= f64::from(0.04f32);
        }
        if self.flying {
            let lift = f64::from(self.fly_speed) * 3.0;
            self.vel[1] += lift * f64::from(i8::from(input.jump) - i8::from(input.sneak));
        }
        self.jump_delay = self.jump_delay.saturating_sub(1);
        if self.vel[0] * self.vel[0] + self.vel[2] * self.vel[2] < 9.0e-6 {
            (self.vel[0], self.vel[2]) = (0.0, 0.0);
        }
        if self.vel[1].abs() < 0.003 {
            self.vel[1] = 0.0;
        }
        self.jump(&input, world, blocks);
        self.pose(world, blocks);
        let before = self.pos;
        self.travel(&input, fluid, world, blocks);
        self.touch(world, blocks, models);
        self.spin = if self.horizontal_collision { 0 } else { self.spin.saturating_sub(1) };
        if person && self.gifts.auto_jump {
            let m = [self.pos[0] - before[0], self.pos[2] - before[2]];
            self.hop = self.on_ground && !self.sneaking && (input.forward != 0.0 || input.strafe != 0.0) && self.steps_up(before, m, world, blocks);
        }
        self.pace = f64::from(self.walk_speed) * if self.sprinting { f64::from(1.3f32) } else { 1.0 };
        // Strider.floatStrider.
        if self.strides.is_some() && self.lava > 0.0 {
            let [x, y, z] = self.pos.map(|v| v.floor() as i32);
            if self.pos[1] > f64::from(y) + 0.5 - f64::from(1.0e-5f32) && !lava(world.state(x, y + 1, z), blocks) {
                self.on_ground = true;
            } else {
                self.vel = [self.vel[0] * 0.5, self.vel[1] * 0.5 + 0.05, self.vel[2] * 0.5];
            }
        }
    }

    /// LivingEntity.floatInLiquidWhileRidden.
    /// PotentSulfurBlockEntity's LAUNCH_ENTITY_TICKER, which the client runs for its own player
    /// after the entities' ticks: every erupting geyser whose plume holds the player pushes it up.
    pub fn geysers(&mut self, world: &World, blocks: &Blocks, models: &Models) {
        let passable = |x, y, z| blocks.collision(world.state(x, y, z).unwrap_or(0)).is_empty();
        let source = |x, y, z| {
            let f = models.look(world.state(x, y, z).unwrap_or(0)).fluid;
            f.is_water() && !f.falls() && f.0 >> 2 & 15 == 8
        };
        let bb = self.bounds();
        let lo = bb.min.map(|v| v.floor() as i32);
        let hi = bb.max.map(|v| v.ceil() as i32 - 1);
        for x in lo[0]..=hi[0] {
            for z in lo[2]..=hi[2] {
                // A plume reaches at most 6 × 4 blocks above its block.
                for y in lo[1] - 26..=hi[1] {
                    let Some(state) = world.state(x, y, z) else { continue };
                    if blocks.get(state).odd != Odd::Geyser {
                        continue;
                    }
                    // findNoxiousGasSourceBlock: the top of the water over it, up to four deep.
                    let mut top = None;
                    for up in y + 1..=y + 5 {
                        if !passable(x, up, z) {
                            break;
                        }
                        if !source(x, up, z) {
                            top = Some(up);
                            break;
                        }
                    }
                    let Some(top) = top else { continue };
                    let deep = top - y - 1;
                    // getUnobstructedBlockCount.
                    let clear = (0..6 * deep).find(|&k| !passable(x, y + 1 + k, z)).unwrap_or(6 * deep);
                    // The block above, stretched up by clear - 1 (down by one when nothing is clear).
                    let (bottom, roof) = if clear >= 1 { (y + 1, y + 1 + clear) } else { (y, y + 2) };
                    let inside = bb.min[0] < f64::from(x + 1)
                        && bb.max[0] > f64::from(x)
                        && bb.min[2] < f64::from(z + 1)
                        && bb.max[2] > f64::from(z)
                        && bb.min[1] < f64::from(roof)
                        && bb.max[1] > f64::from(bottom);
                    if !inside {
                        continue;
                    }
                    // Entity.checkFallDistanceAccumulation.
                    if self.vel[1] > -0.5 && self.fall > 1.0 {
                        self.fall = 1.0;
                    }
                    if !self.flying && self.vel[1] < f64::from(0.3f32) + f64::from(deep) * 0.1 {
                        self.vel[1] += f64::from(0.2f32);
                    }
                }
            }
        }
    }

    pub fn float(&mut self) {
        if self.wet > 0.4 {
            self.vel[1] += f64::from(0.04f32);
        }
    }

    /// Whether it is in water now; its currents push.
    pub fn wets(&mut self, world: &World, blocks: &Blocks, models: &Models) -> bool {
        self.fluids(world, blocks, models);
        self.in_water = self.wet > 0.0;
        self.in_water
    }

    /// LivingEntity.travelFlying: any way it wants, then a little slower.
    pub fn drift(&mut self, way: [f64; 3], speed: f64, slow: f64, world: &World, blocks: &Blocks) {
        self.previous = self.pos;
        if !world.loaded(self.pos[0].floor() as i32, self.pos[2].floor() as i32) {
            return;
        }
        for v in &mut self.vel {
            if v.abs() < 0.003 {
                *v = 0.0;
            }
        }
        let l = way.iter().map(|v| v * v).sum::<f64>();
        if l >= 1.0e-7 {
            let [x, y, z] = way.map(|v| v / l.sqrt().max(1.0) * speed);
            let (s, c) = f64::from(self.yaw).to_radians().sin_cos();
            self.vel = [self.vel[0] + x * c - z * s, self.vel[1] + y, self.vel[2] + z * c + x * s];
        }
        let v = self.vel;
        self.move_by(v, world, blocks);
        self.vel = self.vel.map(|v| v * slow);
        self.fall = 0.0;
    }

    /// Whether there is room that much higher.
    pub fn fits(&self, up: f64, world: &World, blocks: &Blocks) -> bool {
        let there = self.bounds().moved([0.0, up, 0.0]);
        !colliders(&there, &self.who(), world, blocks).iter().any(|b| (0..3).all(|i| b.min[i] + EPSILON < there.max[i] && b.max[i] - EPSILON > there.min[i]))
    }

    /// Entity.getBlockJumpFactor: honey holds back.
    pub fn jump_factor(&self, world: &World, blocks: &Blocks) -> f64 {
        let [x, y, z] = self.pos.map(|v| v.floor() as i32);
        let factor = blocks.get(world.state(x, y, z).unwrap_or(0)).jump_factor;
        f64::from(if factor == 1.0 { blocks.get(self.under(0.500_001, world)).jump_factor } else { factor })
    }

    /// Entity.getBlockSpeedFactor: soul sand, honey.
    pub fn speed_factor(&self, world: &World, blocks: &Blocks) -> f64 {
        let [x, y, z] = self.pos.map(|v| v.floor() as i32);
        let here = blocks.get(world.state(x, y, z).unwrap_or(0));
        f64::from(if here.speed_factor == 1.0 && !here.liquid { blocks.get(self.under(0.500_001, world)).speed_factor } else { here.speed_factor })
    }

    /// LocalPlayer.aiStep: when a sprint begins and ends.
    fn sprint(&mut self, input: &Input, low: bool) {
        self.sprint_trigger = self.sprint_trigger.saturating_sub(1);
        // ClientInput.hasForwardImpulse: any push forward at all.
        let impulse = input.forward > 1.0e-5;
        let had = core::mem::replace(&mut self.had_impulse, impulse);
        if input.sneak || input.using || input.forward < 0.0 {
            self.sprint_trigger = 0;
        }
        // isSprintingPossible: not in shallow water unless flying (or swimming).
        let possible = |deep_ok: bool| !input.tired && (deep_ok || !self.in_water || self.eye_wet);
        // canStartSprinting.
        if !self.sprinting && impulse && possible(self.flying) && !input.using && (!self.gliding || self.eye_wet) && (!low || self.eye_wet) {
            if !had {
                // Options.sprintWindow, 7 ticks.
                if self.sprint_trigger > 0 {
                    self.sprinting = true;
                } else {
                    self.sprint_trigger = 7;
                }
            }
            self.sprinting |= input.sprint;
        }
        // shouldStopSwimSprinting / shouldStopRunSprinting; the button needn't stay down.
        if self.sprinting {
            self.sprinting = !if self.swimming {
                !possible(true) || !self.in_water || (!impulse && !self.on_ground && !input.sneak)
            } else {
                !possible(self.flying) || !impulse || (self.horizontal_collision && !self.minor)
            };
        }
    }

    /// LivingEntity.aiStep's jumping, out of water too.
    fn jump(&mut self, input: &Input, world: &World, blocks: &Blocks) {
        if !input.jump || self.flying {
            self.jump_delay = 0;
            return;
        }
        let depth = if self.lava > 0.0 { self.lava } else { self.wet };
        // Entity.getFluidJumpThreshold.
        let shallow = if self.eye[1] < 0.4 { 0.0 } else { 0.4 };
        let wet = self.in_water && depth > 0.0;
        if (wet || self.lava > 0.0) && !(self.on_ground && depth <= shallow) {
            self.vel[1] += f64::from(0.04f32);
        } else if (self.on_ground || wet) && self.jump_delay == 0 {
            // LivingEntity.jumpFromGround; the block underfoot may hold it back (honey).
            let power = f64::from((self.gifts.jump * self.jump_factor(world, blocks) + self.gifts.lift) as f32);
            if power > 1.0e-5 {
                self.vel[1] = self.vel[1].max(power);
                if self.sprinting {
                    let f = f64::from(self.yaw.to_radians());
                    self.vel[0] -= f.sin() * 0.2;
                    self.vel[2] += f.cos() * 0.2;
                }
            }
            self.jump_delay = 10;
        }
    }

    fn travel(&mut self, input: &Input, fluid: impl Fn([i32; 3]) -> Fluid, world: &World, blocks: &Blocks) {
        if self.swimming {
            // Player.travel: up and down where one looks.
            let up = self.look()[1];
            let over = [self.pos[0], self.pos[1] + 0.9, self.pos[2]].map(|v| v.floor() as i32);
            if up <= 0.0 || input.jump || fluid(over).is_some() {
                self.vel[1] += (up - self.vel[1]) * if up < -0.2 { 0.085 } else { 0.06 };
            }
        }
        if !self.flying && !self.no_clip && (self.in_water || self.lava > 0.0 && self.strides.is_none()) {
            self.travel_in_fluid(input, world, blocks);
            return;
        }
        if self.gliding {
            if !self.climbing(world, blocks) {
                self.travel_gliding(world, blocks);
                return;
            }
            self.gliding = false;
        }
        // LivingEntity.travelInAir.
        let friction = if self.on_ground { f64::from(blocks.get(self.under(0.500_001, world)).friction) } else { 1.0 };
        let drag = friction * f64::from(0.91f32);
        let speed = if self.on_ground {
            self.pace * if friction > 0.6001 { f64::from(0.216_000_02f32) / (friction * friction * friction) } else { 1.0 }
        } else if self.flying {
            f64::from(self.fly_speed) * if self.sprinting { 2.0 } else { 1.0 }
        } else if self.sprinting {
            f64::from(0.025_999_999f32)
        } else if self.width != WIDTH {
            // LivingEntity.getFlyingSpeed, of something ridden.
            self.pace * 0.1
        } else {
            0.02
        };
        let flying_y = self.vel[1];
        self.move_relative(speed, input);
        // LivingEntity.handleOnClimbable.
        if self.climbing(world, blocks) {
            self.fall = 0.0;
            self.vel = [self.vel[0].clamp(-CLIMB, CLIMB), self.vel[1].max(-CLIMB), self.vel[2].clamp(-CLIMB, CLIMB)];
            let here = self.pos.map(|v| v.floor() as i32);
            let scaffold = world.state(here[0], here[1], here[2]).is_some_and(|s| matches!(blocks.get(s).odd, Odd::Scaffold | Odd::ScaffoldFloor));
            if self.sneaking && !scaffold {
                self.vel[1] = self.vel[1].max(0.0);
            }
        }
        let v = self.vel;
        self.move_by(v, world, blocks);
        if (self.horizontal_collision || input.jump) && (self.climbing(world, blocks) || self.in_snow[1] && self.gifts.light_boots) {
            self.vel[1] = 0.2;
        }
        if self.flying {
            // Player.travel: no gravity while flying; vertical speed eases off.
            self.vel = [self.vel[0] * drag, flying_y * 0.6, self.vel[2] * drag];
            self.fall = 0.0;
            if self.on_ground && !self.no_clip {
                self.flying = false;
            }
            return;
        }
        let y = match self.gifts.levitation {
            Some(level) => self.vel[1] + (0.05 * f64::from(level + 1) - self.vel[1]) * 0.2,
            None => self.vel[1] - self.gravity(),
        };
        self.vel = [self.vel[0] * drag, y * f64::from(0.98f32), self.vel[2] * drag];
    }

    /// LivingEntity.travelInFluid.
    fn travel_in_fluid(&mut self, input: &Input, world: &World, blocks: &Blocks) {
        let (falling, old_y, gravity) = (self.vel[1] <= 0.0, self.pos[1], self.gravity());
        // getFluidFallingAdjustedMovement: what floats sinks slowly.
        let sink = |y: f64, sprinting: bool| {
            if gravity == 0.0 || sprinting {
                y
            } else if falling && (y - 0.005).abs() >= 0.003 && (y - gravity / 16.0).abs() < 0.003 {
                -0.003
            } else {
                y - gravity / 16.0
            }
        };
        self.fall = 0.0;
        if self.in_water {
            // LivingEntity.travelInWater works in floats.
            let mut slow: f32 = if self.sprinting { 0.9 } else { 0.8 };
            let mut speed: f32 = 0.02;
            let gift = self.gifts.in_water as f32 * if self.on_ground { 1.0 } else { 0.5 };
            if gift > 0.0 {
                slow += (0.546_000_06 - slow) * gift;
                speed += (self.pace as f32 - speed) * gift;
            }
            if self.gifts.grace {
                slow = 0.96;
            }
            let slow = f64::from(slow);
            self.move_relative(f64::from(speed), input);
            let v = self.vel;
            self.move_by(v, world, blocks);
            if self.horizontal_collision && self.climbing(world, blocks) {
                self.vel[1] = 0.2;
            }
            self.vel = [self.vel[0] * slow, sink(self.vel[1] * f64::from(0.8f32), self.sprinting), self.vel[2] * slow];
        } else {
            self.move_relative(f64::from(0.02f32), input);
            let v = self.vel;
            self.move_by(v, world, blocks);
            if self.lava <= if self.eye[1] < 0.4 { 0.0 } else { 0.4 } {
                self.vel = [self.vel[0] * 0.5, sink(self.vel[1] * f64::from(0.8f32), self.sprinting), self.vel[2] * 0.5];
            } else {
                self.vel = self.vel.map(|v| v * 0.5);
            }
            self.vel[1] -= gravity / 4.0;
        }
        // jumpOutOfFluid: climbing out over a ledge.
        if self.horizontal_collision {
            let up = [self.vel[0], self.vel[1] + f64::from(0.6f32) - self.pos[1] + old_y, self.vel[2]];
            let bb = self.bounds();
            let boxes = colliders(&bb.expanded(up), &self.who(), world, blocks);
            let there = bb.moved(up);
            if !boxes.iter().any(|b| (0..3).all(|i| b.min[i] < there.max[i] && b.max[i] > there.min[i])) {
                self.vel[1] = f64::from(0.3f32);
            }
        }
    }

    /// Entity.applyEffectsFromBlocks: what the blocks it stands in do to it.
    fn touch(&mut self, world: &World, blocks: &Blocks, models: &Models) {
        if self.no_clip {
            return;
        }
        let bb = self.bounds();
        let e = f64::from(1.0e-5f32);
        let (lo, hi) = (bb.min.map(|v| (v + e).floor() as i32), bb.max.map(|v| (v - e).ceil() as i32));
        for x in lo[0]..hi[0] {
            for y in lo[1]..hi[1] {
                for z in lo[2]..hi[2] {
                    let Some(state) = world.state(x, y, z).filter(|s| *s != 0) else { continue };
                    let stuck = match blocks.get(state).odd {
                        Odd::Web if self.gifts.weaving => [0.5, 0.25, 0.5],
                        Odd::Web => [0.25, f64::from(0.05f32), 0.25],
                        Odd::Berries => [f64::from(0.8f32), 0.75, f64::from(0.8f32)],
                        Odd::Snow => {
                            self.in_snow[0] = true;
                            let [x, y, z] = self.pos.map(|v| v.floor() as i32);
                            if world.state(x, y, z).is_none_or(|s| blocks.get(s).odd != Odd::Snow) {
                                continue;
                            }
                            [f64::from(0.9f32), 1.5, f64::from(0.9f32)]
                        }
                        o @ (Odd::BubblesUp | Odd::BubblesDown) if !self.flying => {
                            let over = world.state(x, y + 1, z).unwrap_or(0);
                            let top = blocks.collision(over).is_empty() && !models.look(over).fluid.is_some();
                            let v = self.vel[1];
                            self.vel[1] = match (top, o == Odd::BubblesDown) {
                                (true, true) => (v - 0.03).max(-0.9),
                                (true, false) => (v + 0.1).min(1.8),
                                (false, true) => (v - 0.03).max(-0.3),
                                (false, false) => (v + 0.06).min(0.7),
                            };
                            self.fall = 0.0;
                            continue;
                        }
                        Odd::Honey => {
                            self.slide([x, y, z]);
                            continue;
                        }
                        _ => continue,
                    };
                    if !self.flying {
                        self.fall = 0.0;
                        self.stuck = stuck;
                    }
                }
            }
        }
    }

    /// HoneyBlock.entityInside: slowly down its sides.
    fn slide(&mut self, at: [i32; 3]) {
        let was = self.vel[1] / f64::from(0.98f32) + 0.08;
        if self.on_ground || self.pos[1] > f64::from(at[1]) + 0.9375 - 1.0e-7 || was >= -0.08 {
            return;
        }
        let far = 0.4375 + self.width / 2.0;
        if (0..3).step_by(2).all(|i| (f64::from(at[i]) + 0.5 - self.pos[i]).abs() + 1.0e-7 <= far) {
            return;
        }
        if was < -0.13 {
            let f = -0.05 / was;
            self.vel[0] *= f;
            self.vel[2] *= f;
        }
        self.vel[1] = (-0.05 - 0.08) * f64::from(0.98f32);
        self.fall = 0.0;
    }

    /// LocalPlayer.updateAutoJump: whether there is a step ahead a jump gets up on.
    fn steps_up(&self, from: [f64; 3], m: [f64; 2], world: &World, blocks: &Blocks) -> bool {
        if blocks.get(self.under(0.500_001, world)).jump_factor < 1.0 {
            return false;
        }
        let mut way = m;
        let mut far = way[0] * way[0] + way[1] * way[1];
        if far <= 0.001 {
            let (s, c) = f64::from(self.yaw).to_radians().sin_cos();
            let [x, z] = self.wish.map(|v| f64::from(v) * self.pace);
            way = [x * c - z * s, z * c + x * s];
            far = way[0] * way[0] + way[1] * way[1];
            if far <= 0.001 {
                return false;
            }
        }
        let length = far.sqrt();
        let dir = way.map(|v| v / length);
        let look = self.look();
        if look[0] * dir[0] + look[2] * dir[1] < -0.15 {
            return false;
        }
        let who = self.who();
        let solid = |p: [i32; 3]| world.state(p[0], p[1], p[2]).is_some_and(|s| !blocks.collision(s).is_empty());
        let mut ceiling = [from[0], from[1] + self.height, from[2]].map(|v| v.floor() as i32);
        if solid(ceiling) || solid([ceiling[0], ceiling[1] + 1, ceiling[2]]) {
            return false;
        }
        ceiling[1] += 1;
        let high = 1.2 + self.gifts.lift * 7.5;
        let ahead = (self.pace * 7.0).max(length);
        let to = [from[0] + m[0] + dir[0] * ahead, from[2] + m[1] + dir[1] * ahead];
        let w = self.width;
        let region = Aabb {
            min: [from[0].min(to[0]) - w, from[1], from[2].min(to[1]) - w],
            max: [from[0].max(to[0]) + w, from[1] + self.height, from[2].max(to[1]) + w],
        };
        let side = [-dir[1] * w * 0.5, dir[0] * w * 0.5];
        for b in colliders(&region, &who, world, blocks) {
            let y = from[1] + f64::from(0.51f32);
            let hit = [-1.0, 1.0].iter().any(|s| {
                let (a, c) = ([from[0] + side[0] * s, from[2] + side[1] * s], [to[0] + side[0] * s, to[1] + side[1] * s]);
                b.min[0] < a[0].max(c[0]) && b.max[0] > a[0].min(c[0]) && b.min[2] < a[1].max(c[1]) && b.max[2] > a[1].min(c[1]) && b.min[1] < y && b.max[1] > y
            });
            if !hit {
                continue;
            }
            let mut top = b.max[1];
            let at: [i32; 3] = std::array::from_fn(|i| ((b.min[i] + b.max[i]) / 2.0).floor() as i32);
            let mut steps = 1;
            while f64::from(steps) < high {
                let over = [at[0], at[1] + steps, at[2]];
                let tall = world.state(over[0], over[1], over[2]).and_then(|s| blocks.collision(s).iter().map(|b| b[4]).reduce(f64::max));
                if let Some(t) = tall {
                    top = t + f64::from(over[1]);
                    if top - from[1] > high {
                        return false;
                    }
                }
                if steps > 1 {
                    ceiling[1] += 1;
                    if solid(ceiling) {
                        return false;
                    }
                }
                steps += 1;
            }
            let up = top - from[1];
            return up > 0.5 && up <= high;
        }
        false
    }

    /// Where the eye is, `t` (0..1) of the way from last tick to this one.
    pub fn eye(&self, t: f64) -> [f64; 3] {
        let p: [f64; 3] = std::array::from_fn(|i| self.previous[i] + (self.pos[i] - self.previous[i]) * t);
        [p[0], p[1] + self.eye[0] + (self.eye[1] - self.eye[0]) * t, p[2]]
    }
}

/// FlowingFluid.getFlow: which way a liquid runs.
pub fn flow(at: [i32; 3], here: Fluid, world: &World, blocks: &Blocks, models: &Models) -> [f64; 3] {
    const SIDES: [[i32; 2]; 4] = [[0, -1], [1, 0], [0, 1], [-1, 0]];
    let state = |p: [i32; 3]| world.state(p[0], p[1], p[2]).unwrap_or(0);
    let fluid = |p: [i32; 3]| models.look(state(p)).fluid;
    let joins = |f: Fluid| !f.is_some() || f.same(here);
    let mut out = [0.0f64; 3];
    for [dx, dz] in SIDES {
        let p = [at[0] + dx, at[1], at[2] + dz];
        let there = fluid(p);
        if !joins(there) {
            continue;
        }
        let mut down = 0.0;
        if there.is_some() {
            down = here.height() - there.height();
        } else if blocks.collision(state(p)).is_empty() {
            let below = fluid([p[0], p[1] - 1, p[2]]);
            if joins(below) && below.is_some() {
                down = here.height() - (below.height() - 0.888_888_9);
            }
        }
        out[0] += f64::from(dx as f32 * down);
        out[2] += f64::from(dz as f32 * down);
    }
    let normal = |v: [f64; 3]| {
        let l = v.iter().map(|v| v * v).sum::<f64>().sqrt();
        if l < 1.0e-5 { [0.0; 3] } else { v.map(|v| v / l) }
    };
    if here.falls() {
        let wall = |p: [i32; 3]| !fluid(p).is_some() && blocks.collision(state(p)).first() == Some(&[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        if SIDES.iter().any(|[dx, dz]| wall([at[0] + dx, at[1], at[2] + dz]) || wall([at[0] + dx, at[1] + 1, at[2] + dz])) {
            out = normal(out);
            out[1] -= 6.0;
        }
    }
    normal(out)
}

/// What the crosshair points at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub pos: [i32; 3],
    /// Minecraft's Direction: down 0, up 1, north 2, south 3, west 4, east 5.
    pub face: u8,
    /// Where on the block, from its corner (0..1).
    pub cursor: [f32; 3],
}

/// The first block outline the ray from `eye` along `dir` meets within `reach` blocks
/// (stepping cell by cell, then testing each cell's outline boxes).
pub fn ray(eye: [f64; 3], dir: [f64; 3], reach: f64, world: &World, blocks: &Blocks) -> Option<Hit> {
    cast(eye, dir, reach, world, |state, at| blocks.outline(state, at)).map(|h| h.0)
}

/// The same, but still water and lava are hit too, as a bucket does.
pub fn scoop(eye: [f64; 3], dir: [f64; 3], reach: f64, world: &World, blocks: &Blocks, models: &Models) -> Option<Hit> {
    let full = |state: u16| {
        let f = models.look(state).fluid;
        f.is_some() && !f.falls() && f.height() > 0.85
    };
    cast(eye, dir, reach, world, |state, at| if full(state) { vec![[0.0, 0.0, 0.0, 1.0, 8.0 / 9.0, 1.0]] } else { blocks.outline(state, at) }).map(|h| h.0)
}

/// How far back the camera can go (Camera.getMaxZoom).
pub fn room(eye: [f64; 3], dir: [f64; 3], far: f64, world: &World, blocks: &Blocks) -> f64 {
    let mut room = far;
    for i in 0..8 {
        let from = std::array::from_fn(|k| eye[k] + if i >> k & 1 == 0 { -0.1 } else { 0.1 });
        if let Some((_, d)) = cast(from, dir, room, world, |state, _| blocks.collision(state)) {
            room = room.min(d);
        }
    }
    room
}

/// The first box on a ray's way, and how far off it is.
fn cast(eye: [f64; 3], dir: [f64; 3], reach: f64, world: &World, shape: impl Fn(u16, [i32; 3]) -> Vec<[f64; 6]>) -> Option<(Hit, f64)> {
    let mut cell: [i32; 3] = std::array::from_fn(|i| eye[i].floor() as i32);
    let step: [i32; 3] = std::array::from_fn(|i| if dir[i] > 0.0 { 1 } else { -1 });
    let delta: [f64; 3] = std::array::from_fn(|i| if dir[i] == 0.0 { f64::INFINITY } else { (1.0 / dir[i]).abs() });
    let mut next: [f64; 3] = std::array::from_fn(|i| {
        if dir[i] == 0.0 {
            f64::INFINITY
        } else if dir[i] > 0.0 {
            (cell[i] as f64 + 1.0 - eye[i]) * delta[i]
        } else {
            (eye[i] - cell[i] as f64) * delta[i]
        }
    });
    for _ in 0..64 {
        if let Some(state) = world.state(cell[0], cell[1], cell[2])
            && state != 0
        {
            let mut best: Option<(f64, usize, bool)> = None;
            for b in shape(state, cell) {
                let lo = [cell[0] as f64 + b[0], cell[1] as f64 + b[1], cell[2] as f64 + b[2]];
                let hi = [cell[0] as f64 + b[3], cell[1] as f64 + b[4], cell[2] as f64 + b[5]];
                // Slab test: where the ray enters the box, and through which side.
                let (mut t0, mut t1, mut axis) = (0.0f64, reach, 0usize);
                let mut miss = false;
                for i in 0..3 {
                    if dir[i] == 0.0 {
                        if eye[i] < lo[i] || eye[i] > hi[i] {
                            miss = true;
                        }
                        continue;
                    }
                    let (a, b) = ((lo[i] - eye[i]) / dir[i], (hi[i] - eye[i]) / dir[i]);
                    let (near, far) = if a < b { (a, b) } else { (b, a) };
                    if near > t0 {
                        t0 = near;
                        axis = i;
                    }
                    t1 = t1.min(far);
                }
                if !miss && t0 <= t1 && best.is_none_or(|(t, _, _)| t0 < t) {
                    best = Some((t0, axis, dir[axis] > 0.0));
                }
            }
            if let Some((t, axis, positive)) = best {
                let at: [f64; 3] = std::array::from_fn(|i| eye[i] + dir[i] * t);
                let face = match (axis, positive) {
                    (1, true) => 0,
                    (1, false) => 1,
                    (2, true) => 2,
                    (2, false) => 3,
                    (0, true) => 4,
                    _ => 5,
                };
                return Some((Hit { pos: cell, face, cursor: std::array::from_fn(|i| (at[i] - cell[i] as f64) as f32) }, t));
            }
        }
        let i = if next[0] < next[1] && next[0] < next[2] { 0 } else if next[1] < next[2] { 1 } else { 2 };
        if next[i] > reach {
            return None;
        }
        cell[i] += step[i];
        next[i] += delta[i];
    }
    None
}

/// How far along a ray a box begins, if the ray meets it (0 from inside).
pub fn enter(eye: [f64; 3], dir: [f64; 3], lo: [f64; 3], hi: [f64; 3]) -> Option<f64> {
    let (mut t0, mut t1) = (0.0f64, f64::INFINITY);
    for i in 0..3 {
        let (a, b) = ((lo[i] - eye[i]) / dir[i], (hi[i] - eye[i]) / dir[i]);
        if dir[i] == 0.0 {
            if eye[i] < lo[i] || eye[i] > hi[i] {
                return None;
            }
            continue;
        }
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    (t0 <= t1).then_some(t0)
}
