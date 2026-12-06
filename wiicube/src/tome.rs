//! The book on an enchanting table and in its screen: how it opens and turns its pages
//! (EnchantingTableBlockEntity, EnchantmentScreen, BookModel).

use core::f32::consts::{PI, TAU};

use horizon_mobs::poses::Key;

use crate::draw::Draw;
use crate::math::{Place, Random};
use crate::mobs::{Paint, sides};
use crate::pack::Models;

pub struct Tome {
    ticks: i32,
    open: [f32; 2],
    flip: [f32; 2],
    way: [f32; 2],
    to_way: f32,
    to_flip: f32,
    flips: f32,
    random: Random,
}

/// The short way round.
fn round(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

impl Tome {
    pub fn new(seed: i64) -> Tome {
        Tome { ticks: 0, open: [0.0; 2], flip: [0.0; 2], way: [0.0; 2], to_way: 0.0, to_flip: 0.0, flips: 0.0, random: Random::new(seed) }
    }

    /// Other pages.
    pub fn leaf(&mut self) {
        let was = self.to_flip;
        while was == self.to_flip {
            self.to_flip += (self.random.below(4) - self.random.below(4)) as f32;
        }
    }

    fn turn(&mut self) {
        self.flip[0] = self.flip[1];
        let d = ((self.to_flip - self.flip[1]) * 0.4).clamp(-0.2, 0.2);
        self.flips += (d - self.flips) * 0.9;
        self.flip[1] += self.flips;
    }

    /// A tick on a table; `to`: from it to whoever is near.
    pub fn tick(&mut self, to: Option<(f32, f32)>) {
        (self.open[0], self.way[0]) = (self.open[1], self.way[1]);
        if let Some((x, z)) = to {
            self.to_way = z.atan2(x);
            self.open[1] += 0.1;
            if self.open[1] < 0.5 || self.random.below(40) == 0 {
                self.leaf();
            }
        } else {
            self.to_way += 0.02;
            self.open[1] -= 0.1;
        }
        self.open[1] = self.open[1].clamp(0.0, 1.0);
        self.way[1] = round(self.way[1]);
        self.to_way = round(self.to_way);
        self.way[1] += round(self.to_way - self.way[1]) * 0.4;
        self.ticks += 1;
        self.turn();
    }

    /// A tick in the screen.
    pub fn tick_screen(&mut self, offers: bool) {
        self.open = [self.open[1], (self.open[1] + if offers { 0.2 } else { -0.2 }).clamp(0.0, 1.0)];
        self.turn();
    }

    /// Where it lies over its table (EnchantTableRenderer), from the block's corner.
    pub fn place(&self, t: f32) -> Place {
        let time = self.ticks as f32 + t;
        let way = self.way[0] + round(self.way[1] - self.way[0]) * t;
        Place::all(&[Place::moved(0.5, 0.85 + (time * 0.1).sin() * 0.01, 0.5), Place::turned(1, -way.to_degrees()), Place::turned(2, 80.0)])
    }

    /// How it lies in the screen (GuiBookModelRenderer).
    pub fn lies(&self, t: f32) -> Place {
        let open = self.open[0] + (self.open[1] - self.open[0]) * t;
        Place::all(&[
            Place::turned(1, 180.0),
            Place::turned(0, 25.0),
            Place::moved((1.0 - open) * 0.2, (1.0 - open) * 0.1, (1.0 - open) * 0.25),
            Place::turned(1, -(1.0 - open) * 90.0 - 90.0),
            Place::turned(0, 180.0),
        ])
    }

    /// `place`: where a block is one long.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, model: u16, models: &Models, place: &Place, still: bool, t: f32, light: [f32; 3], eye: Option<[f32; 3]>, draw: &mut Draw) {
        let Some(body) = models.bodies.get(model as usize) else { return };
        let open = self.open[0] + (self.open[1] - self.open[0]) * t;
        let flip = self.flip[0] + (self.flip[1] - self.flip[0]) * t;
        let page = |by: f32| ((flip + by).rem_euclid(1.0) * 1.6 - 0.3).clamp(0.0, 1.0);
        let time = if still { 0.0 } else { self.ticks as f32 + t };
        let wide = ((time * 0.02).sin() * 0.1 + 1.25) * open;
        let place = place.mul(&Place::scaled(1.0 / 16.0, 1.0 / 16.0, 1.0 / 16.0));
        const LEFT: Key = Key::START.then("left_lid");
        const RIGHT: Key = Key::START.then("right_lid");
        const PAGES: [Key; 4] = [Key::START.then("left_pages"), Key::START.then("right_pages"), Key::START.then("flip_page1"), Key::START.then("flip_page2")];
        for p in &body.parts {
            let (mut at, mut turn) = ([p.pose[0], p.pose[1], p.pose[2]], p.pose[4]);
            if p.key == LEFT {
                turn = PI + wide;
            } else if p.key == RIGHT {
                turn = -wide;
            } else if let Some(i) = PAGES.iter().position(|k| *k == p.key) {
                at[0] = wide.sin();
                turn = [wide, -wide, wide - wide * 2.0 * page(0.25), wide - wide * 2.0 * page(0.75)][i];
            }
            sides(p, &place.mul(&Place::pose(at, [p.pose[3], turn, p.pose[5]], [1.0; 3])), &Place::HERE, &Paint::lit(light), eye, draw);
        }
    }
}
