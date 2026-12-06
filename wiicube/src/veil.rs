//! What lies over the whole view: flames, water, a block the head is in, a pumpkin, frost, a spyglass,
//! a portal's swirl (ScreenEffectRenderer and Hud's camera overlays), and the spin a portal and nausea
//! give the world (LocalPlayer.tickSpinningEffect).

use crate::draw::{Draw, Images, Img, Mode, Phase, Vertex};
use crate::math::Place;
use crate::pack::{Blocks, Interface, Kind, Models, Odd};
use crate::sky::{Air, EyeIn};
use crate::world::World;

/// How far in front of the eye it all is.
const NEAR: f32 = -0.5;

#[derive(Default)]
pub struct Veil {
    /// In a portal: how far gone, a tick ago and now; and the portal's state.
    portal: [f32; 2],
    portal_state: u16,
    nausea: [f32; 2],
    turned: f32,
    turning: f32,
}

/// What the player wears, is in and does.
pub struct Worn {
    pub burning: bool,
    /// Out of 1.
    pub frozen: f32,
    pub pumpkin: bool,
    pub scoping: bool,
    pub eye_in: EyeIn,
    /// In the view as one's own eyes, not a spectator's.
    pub solid: bool,
}

impl Veil {
    /// `nausea`: the ticks that effect lasts. True when a portal has just begun to pull.
    pub fn tick(&mut self, inside: Option<u16>, nausea: Option<i32>) -> bool {
        self.portal[0] = self.portal[1];
        let begins = inside.is_some() && self.portal[1] == 0.0;
        self.portal_state = inside.unwrap_or(self.portal_state);
        self.portal[1] = (self.portal[1] + if inside.is_some() { 0.0125 } else { -0.05 }).clamp(0.0, 1.0);
        self.nausea[0] = self.nausea[1];
        self.nausea[1] = match nausea {
            Some(left) if left < 0 || left > 60 => (self.nausea[1] + 1.0 / 150.0).min(1.0),
            Some(_) => (self.nausea[1] - 1.0 / 20.0).max(0.0),
            None => 0.0,
        };
        let (p, n) = (self.portal[1], self.nausea[1]);
        self.turning = if p + n > 0.0 { (p * 20.0 + n * 7.0) / (p + n) } else { 0.0 };
        self.turned = (self.turned + self.turning) % 360.0;
        begins
    }

    /// How the world is bent.
    pub fn spin(&self, t: f32) -> Place {
        let at = |v: [f32; 2]| v[0] + (v[1] - v[0]) * t;
        let much = at(self.portal).max(at(self.nausea));
        if much <= 0.0 {
            return Place::HERE;
        }
        let skew = (5.0 / (much * much + 5.0) - much * 0.04).powi(2);
        let (s, c) = ((self.turned + self.turning * t).to_radians() * 0.5).sin_cos();
        let s = s * core::f32::consts::FRAC_1_SQRT_2;
        Place::quat([0.0, s, s, c]).mul(&Place::scaled(1.0 / skew, 1.0, 1.0)).mul(&Place::quat([0.0, -s, -s, c]))
    }

    /// The block the eye is in, if it can't be seen out of (getViewBlockingState): its texture.
    fn stuck_in(eye: [f32; 3], world: &World, models: &Models, blocks: &Blocks) -> Option<u16> {
        (0..8).find_map(|i| {
            let off = |bit: i32, by: f32| if i >> bit & 1 == 1 { by } else { -by };
            let p = [eye[0] + off(0, 0.24), eye[1] + off(1, 0.05), eye[2] + off(2, 0.24)].map(|v| v.floor() as i32);
            let state = world.state(p[0], p[1], p[2])?;
            let look = models.look(state);
            (look.kind == Kind::Solid && blocks.get(state).dampening > 0).then_some(look.particle)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, t: f32, eye: [f32; 3], look: [f32; 2], w: &Worn, world: &World, models: &Models, blocks: &Blocks, moving: &[f32], air: &Air, atlas: &Interface, images: &Images, draw: &mut Draw) {
        draw.phase(Phase::Hand);
        let now = |layer: u16| {
            let m = models.moving[layer as usize] as usize;
            layer.wrapping_add(moving.get(m).map_or(0, |m| *m as i16 as u16))
        };
        let block = |p: [[f32; 2]; 4], layer: u16, c: [u8; 4], draw: &mut Draw| {
            let uv = [[16.0, 16.0], [0.0, 16.0], [0.0, 0.0], [16.0, 0.0]];
            draw.quad(Img::Blocks, Mode::Blend, std::array::from_fn(|i| Vertex::block([p[i][0], p[i][1], NEAR], uv[i][0], uv[i][1], now(layer), c)));
        };
        let full = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
        if w.solid {
            if let Some(layer) = Veil::stuck_in(eye, world, models, blocks) {
                block(full, layer, [25, 25, 25, 255], draw);
            }
            if let Some(img) = images.own("underwater").filter(|_| w.eye_in == EyeIn::Water) {
                let c = eye.map(|v| v.floor() as i32);
                let (s, b) = world.light_at(c[0], c[1], c[2]).unwrap_or((15, 0));
                let lit = air.light(f32::from(s), f32::from(b)).into_iter().fold(0.0, f32::max);
                let size = images.size(img).0 as f32;
                // Never below nothing, where the corners' numbers end.
                let (u, v) = ((-look[0] / 64.0).rem_euclid(1.0), (look[1] / 64.0).rem_euclid(1.0));
                let uv = [[u + 4.0, v + 4.0], [u, v + 4.0], [u, v], [u + 4.0, v]];
                let c = [(lit * 255.0) as u8; 3];
                draw.quad(img, Mode::Blend, std::array::from_fn(|i| Vertex::of([full[i][0], full[i][1], NEAR], uv[i][0] * size, uv[i][1] * size, [c[0], c[1], c[2], 26])));
            }
            if w.burning {
                for (dx, turn) in [(0.24f32, -10.0f32), (-0.24, 10.0)] {
                    let (s, c) = turn.to_radians().sin_cos();
                    let at = |x: f32, y: f32| [x * c - 0.5 * s + dx, y - 0.3];
                    block([at(-0.5, -0.5), at(0.5, -0.5), at(0.5, 0.5), at(-0.5, 0.5)], models.fire[1], [255, 255, 255, 229], draw);
                }
            }
        }
        // Over the whole screen, a hair more.
        let (h, half) = (0.5 * 35f32.to_radians().tan() * 1.002, 16.0 / 9.0);
        let whole = |name: &str, tall: f32, wide: f32, alpha: f32, draw: &mut Draw| {
            let Some(img) = images.own(name) else { return };
            let (sw, sh) = images.size(img);
            let uv = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
            let c = [255, 255, 255, (alpha.clamp(0.0, 1.0) * 255.0) as u8];
            draw.quad(img, Mode::Blend, std::array::from_fn(|i| Vertex::of([full[i][0] * wide, full[i][1] * tall, NEAR], uv[i][0] * sw as f32, uv[i][1] * sh as f32, c)));
        };
        if w.scoping {
            let r = h * 1.125;
            whole("scope", r, r, 1.0, draw);
            // Dark to both sides of it.
            for side in [-1.0, 1.0] {
                let (a, b) = (side * r, side * h * half * 1.2);
                let [u, v, ..] = atlas.sprites.get("white").map_or([0; 4], |s| s.at).map(f32::from);
                draw.quad(Img::Atlas, Mode::Blend, [[a, -r], [b, -r], [b, r], [a, r]].map(|p| Vertex::of([p[0], p[1], NEAR], u + 2.0, v + 2.0, [0, 0, 0, 255])));
            }
        } else if w.pumpkin {
            whole("pumpkin", h, h * half, 1.0, draw);
        }
        if w.frozen > 0.0 {
            whole("frost", h, h * half, w.frozen, draw);
        }
        let portal = self.portal[0] + (self.portal[1] - self.portal[0]) * t;
        if portal > 0.0 {
            let a = if portal < 1.0 { portal.powi(4) * 0.8 + 0.2 } else { 1.0 };
            let (x, y) = (h * half, h);
            block([[-x, -y], [x, -y], [x, y], [-x, y]], models.look(self.portal_state).particle, [255, 255, 255, (a * 255.0) as u8], draw);
        }
    }
}

/// The portal a body stands in.
pub fn portal_at(pos: [f64; 3], world: &World, blocks: &Blocks) -> Option<u16> {
    let c = pos.map(|v| v.floor() as i32);
    (0..2).find_map(|up| world.state(c[0], c[1] + up, c[2]).filter(|s| blocks.get(*s).odd == Odd::Portal))
}
