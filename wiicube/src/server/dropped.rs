//! Items lying about (ItemEntity), and the player's inventory taking them (Inventory.add).
//!
//! Simpler than vanilla: they fall, slide and stop on blocks' tops, float up in water, and aren't
//! merged with others alike. They aren't saved: those about when the world is left are gone.

use horizon_protocol::entity_data::{Value, serializer};
use horizon_protocol::item::Stack;
use horizon_protocol::packets::play;

use crate::pack::Item;

/// Ticks before what was thrown can be picked up, and before what lies about goes.
pub const THROWN_WAIT: i32 = 40;
const LASTS: i32 = 6000;

pub struct Dropped {
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub stack: Stack,
    pub age: i32,
    /// Ticks before it can be picked up.
    pub wait: i32,
    pub on_ground: bool,
    /// Where the game was last told it is.
    pub told: [f64; 3],
}

/// What the world is like where an item is.
pub trait Ground {
    /// The top of the block's collision at a block (0 for none; above 1 for fences).
    fn top(&self, at: [i32; 3]) -> f32;
    fn wet(&self, at: [i32; 3]) -> bool;
}

impl Dropped {
    /// `kind`: the item entity's type.
    pub fn spawn(&self, kind: i32) -> [play::Clientbound; 2] {
        [
            play::Clientbound::AddEntity(play::AddEntity { id: self.id, uuid: self.uuid, kind, position: self.pos, velocity: self.vel, pitch: 0, yaw: 0, head_yaw: 0, data: 0 }),
            self.data(),
        ]
    }

    /// ItemEntity.DATA_ITEM.
    pub fn data(&self) -> play::Clientbound {
        play::Clientbound::SetEntityData(play::SetEntityData { id: self.id, values: vec![(8, serializer::ITEM_STACK, Value::Item(Some(self.stack.clone())))] })
    }

    /// ItemEntity.tick, as far as it goes here. False once it is gone.
    pub fn tick(&mut self, ground: &impl Ground) -> bool {
        self.age += 1;
        if self.wait > 0 {
            self.wait -= 1;
        }
        let block = |p: [f64; 3]| [p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32];
        if ground.wet(block([self.pos[0], self.pos[1] + 0.1, self.pos[2]])) {
            // ItemEntity.setUnderwaterMovement.
            self.vel = [self.vel[0] * 0.99, self.vel[1] + if self.vel[1] < 0.06 { 5.0e-4 } else { 0.0 }, self.vel[2] * 0.99];
        } else {
            self.vel[1] -= 0.04;
        }
        // Down (or up) first, then across, a block's top at a time.
        let mut next = self.pos;
        next[1] += self.vel[1];
        let under = block(next);
        let top = ground.top(under);
        self.on_ground = false;
        if self.vel[1] <= 0.0 && top > 0.0 && next[1] < f64::from(under[1]) + f64::from(top) {
            next[1] = f64::from(under[1]) + f64::from(top);
            self.vel[1] = 0.0;
            self.on_ground = true;
        } else if self.vel[1] > 0.0 && ground.top(block([next[0], next[1] + 0.25, next[2]])) > 0.0 {
            next[1] = self.pos[1];
            self.vel[1] = 0.0;
        }
        for axis in [0, 2] {
            let mut moved = next;
            moved[axis] += self.vel[axis];
            let at = block(moved);
            let height = next[1] - f64::from(at[1]);
            let top = ground.top(at);
            if top > 0.0 && height < f64::from(top) - 1.0e-3 {
                self.vel[axis] = 0.0;
            } else {
                next = moved;
            }
        }
        // Stuck in a block (it was put back): up out of it.
        let inside = block(next);
        let top = ground.top(inside);
        if top > 0.0 && next[1] - f64::from(inside[1]) < f64::from(top) - 0.01 && top <= 1.0 {
            next[1] = f64::from(inside[1]) + f64::from(top);
        }
        self.pos = next;
        let slide = if self.on_ground { 0.6 * 0.98 } else { 0.98 };
        self.vel = [self.vel[0] * slide, self.vel[1] * 0.98, self.vel[2] * slide];
        self.age < LASTS && self.pos[1] > -128.0
    }

    /// Where it is, if it has moved since the game was told.
    pub fn moved(&mut self) -> Option<play::Clientbound> {
        if (0..3).all(|i| (self.pos[i] - self.told[i]).abs() < 1.0 / 4096.0) {
            return None;
        }
        self.told = self.pos;
        Some(play::Clientbound::EntityPositionSync(play::EntityPositionSync { id: self.id, path: play::PositionPath::Linear(self.pos), yaw: 0.0, pitch: 0.0, on_ground: self.on_ground }))
    }
}

/// Inventory.add: into stacks like it that have room (the hand, the offhand, the hotbar, the rest),
/// then into empty slots (the hotbar first). How many went, and the menu slots changed.
pub fn add(slots: &mut [Option<Stack>], held: usize, stack: &Stack, items: &[Item]) -> (i32, Vec<usize>) {
    let most = crate::clicks::most(items, stack);
    let mut left = stack.count;
    let mut changed = Vec::new();
    let order: Vec<usize> = [36 + held, 45].into_iter().chain(36..45).chain(9..36).collect();
    for &i in &order {
        if left == 0 {
            break;
        }
        if let Some(s) = &mut slots[i]
            && same(s, stack)
            && s.count < most
        {
            let n = left.min(most - s.count);
            s.count += n;
            left -= n;
            if !changed.contains(&i) {
                changed.push(i);
            }
        }
    }
    for i in (36..45).chain(9..36) {
        if left == 0 {
            break;
        }
        if slots[i].is_none() {
            let n = left.min(most);
            slots[i] = Some(Stack { count: n, ..stack.clone() });
            left -= n;
            changed.push(i);
        }
    }
    (stack.count - left, changed)
}

pub fn same(a: &Stack, b: &Stack) -> bool {
    a.item == b.item && a.added == b.added && a.removed == b.removed
}
