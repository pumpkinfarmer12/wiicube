//! The world's border: where it is, how it moves, and the wall that shows near it (`WorldBorder`,
//! `WorldBorderRenderer`).

use horizon_protocol::packets::play::Clientbound;

use crate::draw::{Draw, Images, Mode, Vertex};

const MOST: f64 = 59_999_968.0;

pub struct Border {
    middle: [f64; 2],
    from: f64,
    to: f64,
    /// Ticks a change still takes, and takes in all.
    left: i64,
    all: i64,
    /// No farther out than this.
    limit: f64,
    warns_at: f64,
    warns_before: f64,
}

impl Default for Border {
    fn default() -> Border {
        Border { middle: [0.0; 2], from: MOST, to: MOST, left: 0, all: 0, limit: 29_999_984.0, warns_at: 5.0, warns_before: 300.0 }
    }
}

impl Border {
    /// Takes a packet that is about it.
    pub fn packet(&mut self, p: Clientbound) -> Option<Clientbound> {
        match p {
            Clientbound::InitializeBorder(p) => {
                self.middle = [p.center_x, p.center_z];
                self.change(p.old_size, p.new_size, p.lerp_time);
                self.limit = f64::from(p.absolute_max_size);
                (self.warns_at, self.warns_before) = (f64::from(p.warning_blocks), f64::from(p.warning_time));
            }
            Clientbound::SetBorderCenter(p) => self.middle = [p.x, p.z],
            Clientbound::SetBorderLerpSize(p) => self.change(p.old_size, p.new_size, p.lerp_time),
            Clientbound::SetBorderSize(p) => self.change(p.size, p.size, 0),
            Clientbound::SetBorderWarningDelay(p) => self.warns_before = f64::from(p.delay),
            Clientbound::SetBorderWarningDistance(p) => self.warns_at = f64::from(p.blocks),
            p => return Some(p),
        }
        None
    }

    fn change(&mut self, from: f64, to: f64, ticks: i64) {
        let ticks = if from == to { 0 } else { ticks.max(0) };
        (self.from, self.to, self.left, self.all) = (from, to, ticks, ticks);
    }

    pub fn tick(&mut self) {
        self.left = (self.left - 1).max(0);
    }

    fn size(&self, t: f32) -> f64 {
        if self.left == 0 {
            return self.to;
        }
        let gone = (self.all - self.left) as f64 + f64::from(t);
        self.from + (self.to - self.from) * (gone / self.all as f64).min(1.0)
    }

    /// Least x and z, most x and z.
    pub fn bounds(&self, t: f32) -> [f64; 4] {
        let (half, most) = (self.size(t) / 2.0, self.limit);
        let [x, z] = self.middle;
        [x - half, z - half, x + half, z + half].map(|v| v.clamp(-most, most))
    }

    /// How far it is from here; less than nothing outside.
    pub fn distance(&self, x: f64, z: f64) -> f64 {
        let [x0, z0, x1, z1] = self.bounds(0.0);
        (x - x0).min(x1 - x).min(z - z0).min(z1 - z)
    }

    /// Hud.extractVignette: how red the screen's edges are.
    pub fn warning(&self, x: f64, z: f64) -> f32 {
        let pace = if self.left > 0 { (self.to - self.from).abs() / self.all as f64 } else { 0.0 };
        let at = self.warns_at.max((pace * self.warns_before).min((self.to - self.size(0.0)).abs()));
        let d = self.distance(x, z);
        if d < at { (1.0 - d / at).clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    /// The walls near the eye. `view`: how far one sees, in blocks.
    pub fn draw(&self, t: f32, seconds: f32, eye: [f32; 3], view: f32, images: &Images, draw: &mut Draw) {
        let Some(img) = images.own("border") else { return };
        let [x0, z0, x1, z1] = self.bounds(t).map(|v| v as f32);
        let [x, y, z] = eye;
        let nearest = (x - x0).min(x1 - x).min(z - z0).min(z1 - z);
        if nearest > view || nearest < -view {
            return;
        }
        let a = (1.0 - nearest / view).clamp(0.0, 1.0).powi(4).min(1.0);
        let rgb = if self.left == 0 {
            [0x20, 0xA0, 0xFF]
        } else if self.to > self.from {
            [0x40, 0xFF, 0x80]
        } else {
            [0xFF, 0x30, 0x30]
        };
        let c = [rgb[0], rgb[1], rgb[2], (a * 255.0) as u8];
        let (w, h) = images.size(img);
        let off = (seconds / 3.0).fract();
        // In pieces: a picture can't be repeated without end.
        const PIECE: f32 = 16.0;
        let mut wall = |along_x: bool, at: f32, from: f32, to: f32| {
            let mut s = from;
            while s < to {
                let e = ((s / PIECE).floor() * PIECE + PIECE).min(to);
                let mut low = ((y - view) / PIECE).floor() * PIECE;
                while low < y + view {
                    let p = |s: f32, y: f32| if along_x { [s, y, at] } else { [at, y, s] };
                    let u = (s / 2.0).rem_euclid(1.0) + off;
                    let (u0, u1) = (u * w as f32, (u + (e - s) / 2.0) * w as f32);
                    let (v0, v1) = (off * h as f32, (off + PIECE / 2.0) * h as f32);
                    draw.quad(img, Mode::Glow, [Vertex::of(p(s, low), u0, v1, c), Vertex::of(p(e, low), u1, v1, c), Vertex::of(p(e, low + PIECE), u1, v0, c), Vertex::of(p(s, low + PIECE), u0, v0, c)]);
                    low += PIECE;
                }
                s = e;
            }
        };
        let (near_x, near_z) = ([(x - view).max(x0), (x + view).min(x1)], [(z - view).max(z0), (z + view).min(z1)]);
        for (along_x, at, here, ends) in [(true, z0, z, near_x), (true, z1, z, near_x), (false, x0, x, near_z), (false, x1, x, near_z)] {
            // A hair inside, so a block's side there doesn't cut it.
            let at = at + if at == x0 || at == z0 { 0.01 } else { -0.01 };
            if (here - at).abs() < view && ends[0] < ends[1] {
                wall(along_x, at, ends[0], ends[1]);
            }
        }
    }
}
