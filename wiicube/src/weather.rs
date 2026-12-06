//! Rain and snow: sheets that fall round the player, and what rain does where it lands
//! (WeatherEffectRenderer).

use crate::draw::{Draw, Images, Mode, Phase, Vertex};
use crate::pack::{Biome, Models};
use crate::particles::Particles;
use crate::sky::Air;
use crate::sound::{Cue, What};
use crate::world::World;

/// How far round the player it is drawn, in blocks.
const REACH: i32 = 7;

struct Sheet {
    x: i32,
    z: i32,
    /// Where the open air over the ground starts.
    bottom: i32,
    snow: bool,
}

pub struct Weather {
    sheets: Vec<Sheet>,
}

impl Weather {
    pub fn new() -> Weather {
        Weather { sheets: Vec::new() }
    }

    /// Finds out where it falls, splashes there and sounds.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(&mut self, eye: [f32; 3], rain: f32, world: &World, models: &Models, looks: &[Biome], server: &[Option<usize>], age: u32, particles: &mut Particles, cues: &mut Vec<Cue>) {
        if rain <= 0.0 {
            self.sheets.clear();
            return;
        }
        let c = eye.map(|v| v.floor() as i32);
        if age.is_multiple_of(4) || self.sheets.is_empty() {
            self.sheets.clear();
            for z in c[2] - REACH..=c[2] + REACH {
                for x in c[0] - REACH..=c[0] + REACH {
                    let falls = world.biome(x, c[1], z).and_then(|b| *server.get(b as usize)?).and_then(|i| looks.get(i)).map_or(0, |b| b.falls);
                    if falls == 0 {
                        continue;
                    }
                    // Down from well over the head to the first block; open sky there means it falls.
                    let top = c[1] + 12;
                    if world.light_at(x, top, z).is_none_or(|l| l.0 < 15) {
                        continue;
                    }
                    let solid = |y: i32| world.state(x, y, z).is_some_and(|s| s != 0 && (models.look(s).kind != crate::pack::Kind::Model || models.look(s).fluid.is_some()));
                    let bottom = (c[1] - 10..top).rev().find(|y| solid(*y)).map_or(c[1] - 10, |y| y + 1);
                    self.sheets.push(Sheet { x, z, bottom, snow: falls == 2 });
                }
            }
        }
        let wet: Vec<&Sheet> = self.sheets.iter().filter(|s| !s.snow).collect();
        if wet.is_empty() {
            return;
        }
        let splash = particles.kind("rain");
        for _ in 0..(rain * 8.0) as usize {
            let s = wet[particles.random.below(wet.len() as i32) as usize];
            let at = [f64::from(s.x) + f64::from(particles.random.float()), f64::from(s.bottom) + 0.05, f64::from(s.z) + f64::from(particles.random.float())];
            particles.spawn(splash, at, [0.0; 3], None);
        }
        if particles.random.below(4) == 0 {
            let s = wet[particles.random.below(wet.len() as i32) as usize];
            let above = s.bottom > c[1] + 1;
            let (name, volume, pitch) = if above { ("weather.rain.above", 0.1, 0.5) } else { ("weather.rain", 0.2, 1.0) };
            let at = [f64::from(s.x) + 0.5, f64::from(s.bottom), f64::from(s.z) + 0.5];
            cues.push(Cue { what: What::Named(name.into()), at: Some(at), volume: volume * rain, pitch, source: 3 });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, eye: [f32; 3], rain: f32, age: f32, air: &Air, world: &World, images: &Images, draw: &mut Draw) {
        let (Some(wet), Some(white)) = (images.own("rain"), images.own("snow")) else { return };
        draw.phase(Phase::Late);
        let cy = eye[1].floor() as i32;
        for s in &self.sheets {
            let (y0, y1) = (s.bottom.max(cy - 10), cy + 10);
            if y0 >= y1 {
                continue;
            }
            let (dx, dz) = (s.x as f32 + 0.5 - eye[0], s.z as f32 + 0.5 - eye[2]);
            let far = (dx * dx + dz * dz).sqrt().max(0.1);
            // A sheet a block wide, across the line of sight.
            let (ax, az) = (-dz / far * 0.5, dx / far * 0.5);
            let near = 1.0 - (far / REACH as f32).powi(2);
            if near <= 0.0 {
                continue;
            }
            let seed = (s.x.wrapping_mul(s.x).wrapping_mul(3121).wrapping_add(s.x.wrapping_mul(45_238_971)) ^ s.z.wrapping_mul(s.z).wrapping_mul(418_711).wrapping_add(s.z.wrapping_mul(13_761))) & 0xFFFF;
            let own = (seed & 255) as f32;
            // Blocks of picture a tick: 64 texels are 16 blocks' worth of fall.
            let (img, down, alpha) = if s.snow {
                (white, (age + own) / 512.0 * 8.0, (near * 0.3 + 0.5) * rain)
            } else {
                (wet, (age + own) / 32.0 * (3.0 + own / 255.0), (near * 0.5 + 0.5) * rain)
            };
            let l = world.light_at(s.x, cy.max(s.bottom), s.z).unwrap_or((15, 0));
            let c = air.light(f32::from(l.0), f32::from(l.1));
            let color = [c[0], c[1], c[2], alpha].map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
            let (x, z) = (s.x as f32 + 0.5, s.z as f32 + 0.5);
            // The picture is 256 tall, a quarter of it a block; it repeats.
            let off = -(down.fract()) * 256.0;
            let v = |y: i32| (y1 - y) as f32 * 64.0 + off + 256.0;
            let (u0, u1) = if s.snow { (own % 64.0, own % 64.0 + 64.0) } else { (0.0, 64.0) };
            let (a, b) = (y0 as f32, y1 as f32);
            draw.quad(
                img,
                Mode::Blend,
                [
                    Vertex::of([x - ax, a, z - az], u0, v(y0), color),
                    Vertex::of([x + ax, a, z + az], u1, v(y0), color),
                    Vertex::of([x + ax, b, z + az], u1, v(y1), color),
                    Vertex::of([x - ax, b, z - az], u0, v(y1), color),
                ],
            );
        }
    }
}
