//! Furnaces, blast furnaces and smokers: AbstractFurnaceBlockEntity.serverTick as 26.3 has it, where
//! fuel is the `cooking_fuel` component (from `world/fuel.txt`: how long each burns, and how fast it
//! cooks, in each kind of furnace; see `wiicube-prepare/src/world.rs`).
//!
//! Not yet: the experience from what was cooked, and hoppers.

use std::collections::HashMap;
use std::path::Path;

use horizon_protocol::item::Stack;

use super::recipes::{Cooking, Recipes};

/// The furnace blocks, in the order of `fuel.txt`'s columns and `Cooking.furnace`.
pub const BLOCKS: [&str; 3] = ["minecraft:furnace", "minecraft:blast_furnace", "minecraft:smoker"];

pub fn kind(block: &str) -> Option<usize> {
    BLOCKS.iter().position(|b| *b == block)
}

/// What burns: ticks and speed in each kind of furnace, by item.
pub struct Fuels(HashMap<i32, ([i32; 3], [f32; 3])>);

impl Fuels {
    pub fn load(path: &Path, ids: &HashMap<String, i32>) -> Fuels {
        let mut map = HashMap::new();
        for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
            let f: Vec<&str> = line.split('\t').collect();
            let [name, t0, t1, t2, s0, s1, s2] = f[..] else { continue };
            let Some(&id) = ids.get(name) else { continue };
            let ticks = [t0, t1, t2].map(|t| t.parse().unwrap_or(0));
            let speeds = [s0, s1, s2].map(|s| s.parse().unwrap_or(1.0));
            map.insert(id, (ticks, speeds));
        }
        Fuels(map)
    }

    pub fn burns(&self, item: i32) -> bool {
        self.0.contains_key(&item)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// A furnace's block entity.
#[derive(Clone, PartialEq)]
pub struct Furnace {
    /// The input, the fuel, the result.
    pub items: [Option<Stack>; 3],
    pub lit: i32,
    pub lit_total: i32,
    pub timer: i32,
    pub total: i32,
    pub speed: f32,
}

impl Default for Furnace {
    fn default() -> Furnace {
        Furnace { items: [None, None, None], lit: 0, lit_total: 0, timer: 0, total: 0, speed: 1.0 }
    }
}

/// What the furnace needs to know of the items and the world.
pub struct World<'a> {
    pub recipes: &'a Recipes,
    pub fuels: &'a Fuels,
    /// How many of an item make a stack.
    pub most: &'a dyn Fn(&Stack) -> i32,
    /// What is left of an item used up (a lava bucket's bucket), by item.
    pub remainder: &'a dyn Fn(i32) -> Option<i32>,
    pub wet_sponge: Option<i32>,
    pub bucket: Option<i32>,
    pub water_bucket: Option<i32>,
}

/// What came of a tick.
#[derive(Default)]
pub struct Ticked {
    /// The block's `lit` is now this.
    pub lit: Option<bool>,
    pub changed: bool,
    /// Left over from the fuel with no room for it: dropped where the furnace is.
    pub dropped: Option<Stack>,
}

impl Furnace {
    /// ContainerData: lit time, its total, cooking progress, its total.
    pub fn data(&self) -> [i32; 4] {
        [self.lit, self.lit_total, self.timer, self.total]
    }

    /// getTotalCookTime: a recipe's time at this burning's speed.
    fn cook_time(&self, c: &Cooking) -> i32 {
        if self.speed > 0.0 { (c.ticks as f32 / self.speed).ceil() as i32 } else { c.ticks }
    }

    /// setItem on the input slot: something else there starts cooking afresh.
    pub fn input_set(&mut self, before: &Option<Stack>, kind: usize, w: &World) {
        let now = &self.items[0];
        let same = before.as_ref().zip(now.as_ref()).is_some_and(|(b, n)| super::dropped::same(b, n));
        if !same {
            self.total = now.as_ref().and_then(|s| w.recipes.cooked(kind, s.item)).map_or(200, |c| self.cook_time(c));
            self.timer = 0;
        }
    }

    /// AbstractFurnaceBlockEntity.serverTick.
    pub fn tick(&mut self, kind: usize, w: &World) -> Ticked {
        let mut out = Ticked::default();
        let was = self.lit > 0;
        let mut lit = if self.lit > 0 {
            self.lit -= 1;
            self.lit > 0
        } else {
            false
        };
        let has_input = self.items[0].is_some();
        let has_fuel = self.items[1].is_some();
        if lit || (has_fuel && has_input) {
            if let Some(input) = self.items[0].clone() {
                if let Some(recipe) = w.recipes.cooked(kind, input.item) {
                    let result = Stack::new(recipe.result, recipe.count);
                    if self.can_burn(&result, w) {
                        if !lit {
                            let fuel = self.items[1].as_ref().and_then(|f| w.fuels.0.get(&f.item));
                            let burn = fuel.map_or(0, |f| f.0[kind]);
                            let speed = fuel.map_or(1.0, |f| f.1[kind]);
                            self.lit = burn;
                            self.lit_total = burn;
                            self.speed = speed;
                            if self.total > 0 && self.timer < self.total {
                                let done = self.timer as f32 / self.total as f32;
                                self.total = self.cook_time(recipe);
                                self.timer = (done * self.total as f32).ceil() as i32;
                            }
                            if burn > 0 {
                                out.dropped = self.consume_fuel(w);
                                lit = true;
                                out.changed = true;
                            }
                        }
                        if lit {
                            self.timer += 1;
                            if self.timer >= self.total {
                                self.timer = 0;
                                self.total = self.cook_time(recipe);
                                self.burn(&result, w);
                                out.changed = true;
                            }
                        } else {
                            self.timer = 0;
                        }
                    } else {
                        self.timer = 0;
                    }
                }
            } else {
                self.timer = 0;
            }
        } else if self.timer > 0 {
            self.timer = (self.timer - 2).clamp(0, self.total.max(0));
        }
        if was != lit {
            out.changed = true;
            out.lit = Some(lit);
        }
        out
    }

    /// canBurn: there is room in the result slot (a furnace's stacks go to 99 at most).
    fn can_burn(&self, result: &Stack, w: &World) -> bool {
        match &self.items[2] {
            None => true,
            Some(r) if !super::dropped::same(r, result) => false,
            Some(r) => r.count + result.count <= 99.min((w.most)(r)),
        }
    }

    /// burn: the result made, the input used (a wet sponge also fills a bucket used as fuel).
    fn burn(&mut self, result: &Stack, w: &World) {
        match &mut self.items[2] {
            None => self.items[2] = Some(result.clone()),
            Some(r) => r.count += result.count,
        }
        let input = self.items[0].as_ref().map(|s| s.item);
        if input.is_some() && input == w.wet_sponge && self.items[1].as_ref().is_some_and(|f| Some(f.item) == w.bucket) {
            self.items[1] = w.water_bucket.map(|b| Stack::new(b, 1));
        }
        take_one(&mut self.items[0]);
    }

    /// consumeFuel: one used; what it leaves takes its place, or else is dropped.
    fn consume_fuel(&mut self, w: &World) -> Option<Stack> {
        let item = self.items[1].as_ref()?.item;
        let left = (w.remainder)(item);
        take_one(&mut self.items[1]);
        let left = left.map(|l| Stack::new(l, 1))?;
        if self.items[1].is_none() {
            self.items[1] = Some(left);
            None
        } else {
            Some(left)
        }
    }
}

fn take_one(slot: &mut Option<Stack>) {
    if let Some(s) = slot {
        s.count -= 1;
        if s.count <= 0 {
            *slot = None;
        }
    }
}
