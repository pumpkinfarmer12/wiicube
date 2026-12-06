//! The sky and the light it gives: Java's day timeline (colours, sun, moon, stars, sunrise), the
//! lightmap, fog, and clouds. The numbers are from the game's own data (`timeline/day.json`,
//! `dimension_type`) and shaders, and from Horizon's ports of SkyRenderer, FogRenderer and
//! CloudRenderer.

use crate::draw::{Draw, Images, Img, Mode, Phase, Still, Vertex};
use crate::math::{Mat4, Place, Random};
use crate::pack::{Biome, Image, Interface};
use crate::texture::BlockTextures;

type Rgb = [f32; 3];

/// The light and fog a frame is drawn with.
#[derive(Clone, Copy, Debug)]
pub struct Air {
    pub eye: [f32; 3],
    pub fog_color: Rgb,
    /// Where fog starts and ends: all round, and sideways at the view distance.
    pub fog: [f32; 4],
    /// Sky light's colour times its strength, and the brightness setting.
    pub sky_light: [f32; 4],
    /// Light that is everywhere, and torchlight's strength.
    pub ambient: [f32; 4],
}

impl Air {
    /// lightmap.fsh: what colour levels of sky and block light (0..15) are.
    pub fn light(&self, sky: f32, block: f32) -> Rgb {
        let bright = |l: f32| l / (4.0 - 3.0 * l);
        let (sky, block) = (sky / 15.0, block / 15.0);
        let (s, b) = (bright(sky), bright(block) * self.ambient[3]);
        let p = 0.9 * (2.0 * block - 1.0) * (2.0 * block - 1.0);
        let tint = [1.0, 0.847, 0.549];
        let c: Rgb = std::array::from_fn(|i| (self.ambient[i] + self.sky_light[i] * s + (tint[i] + (1.0 - tint[i]) * p) * b).clamp(0.0, 1.0));
        let most = c[0].max(c[1]).max(c[2]).max(0.001);
        let less = (1.0 - most) * (1.0 - most);
        let up = (1.0 - less * less) / most;
        c.map(|v| v + (v * up - v) * self.sky_light[3])
    }
}

/// What the eye is in.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum EyeIn {
    #[default]
    Air,
    Water,
    Lava,
    Snow,
}

/// The dimension's look.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Skybox {
    Overworld,
    Nether,
    End,
}

/// What the sky depends on.
pub struct Weather<'a> {
    pub skybox: Skybox,
    /// World clock, ticks.
    pub time: f64,
    pub rain: f32,
    pub thunder: f32,
    pub biome: Option<&'a Biome>,
    pub view_distance: f32,
    pub eye: [f32; 3],
    pub forward: Rgb,
    pub eye_in: EyeIn,
    /// The brightness setting, 0 to 1.
    pub gamma: f32,
    pub night_vision: f32,
    /// How used the eye is to water (LocalPlayer.getWaterVision).
    pub water_vision: f32,
    /// How thick rain makes the air (AtmosphericFogEnvironment).
    pub rain_fog: f32,
    /// Torchlight's flicker.
    pub flicker: f32,
    /// Blinded: the ticks it lasts, below zero for ever.
    pub blind: Option<f32>,
    /// The Darkness effect: how far it has closed in, and how much light it takes just now.
    pub dark: Option<(f32, f32)>,
    /// A boss's: the world darker (a wither), and full of fog (the dragon).
    pub boss_dark: f32,
    pub boss_fog: bool,
    pub spectator: bool,
    pub fire_proof: bool,
    pub min_y: f32,
    /// A flat world: its horizon is at its bottom, and the dark below it nearly so.
    pub flat: bool,
}

fn rgb(c: [u8; 3]) -> Rgb {
    c.map(|v| f32::from(v) / 255.0)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// A timeline's value at a tick of the day, between its key frames and round the end.
fn key<const N: usize>(frames: &[(f32, [f32; N])], time: f32) -> [f32; N] {
    let next = frames.iter().position(|f| f.0 > time).unwrap_or(0);
    let (a, b) = (&frames[(next + frames.len() - 1) % frames.len()], &frames[next]);
    let (length, past) = ((b.0 - a.0).rem_euclid(24000.0), (time - a.0).rem_euclid(24000.0));
    let t = if length == 0.0 { 0.0 } else { past / length };
    std::array::from_fn(|i| a.1[i] + (b.1[i] - a.1[i]) * t)
}

/// A frame of the day between light and dark.
fn day<const N: usize>(time: f32, (a, b, c, d): (f32, f32, f32, f32), light: [f32; N], dark: [f32; N]) -> [f32; N] {
    key(&[(a, light), (b, light), (c, dark), (d, dark)], time)
}

const STARS: [(f32, [f32; 1]); 12] = [
    (92.0, [0.037]), (627.0, [0.0]), (11373.0, [0.0]), (11732.0, [0.016]), (11959.0, [0.044]), (12399.0, [0.143]),
    (12729.0, [0.258]), (13228.0, [0.5]), (22772.0, [0.5]), (23032.0, [0.364]), (23356.0, [0.225]), (23758.0, [0.101]),
];

/// Sunrise and sunset, as ARGB.
const SUNRISE: [(f32, u32); 32] = [
    (71.0, 0x5fefa333), (310.0, 0x29f5ba33), (565.0, 0x06fbd433), (730.0, 0x00ffe533), (11270.0, 0x00ffe533), (11397.0, 0x04fcd833),
    (11522.0, 0x0ff9cb33), (11690.0, 0x29f5ba33), (11929.0, 0x5fefa333), (12243.0, 0xb1e78733), (12358.0, 0xcce47e33), (12512.0, 0xe9e07233),
    (12613.0, 0xf6dd6b33), (12732.0, 0xfeda6333), (12841.0, 0xfed75c33), (13035.0, 0xecd25133), (13252.0, 0xc1cc4733), (13775.0, 0x36be3733),
    (13888.0, 0x1fbb3533), (14039.0, 0x09b73333), (14192.0, 0x00b33333), (21807.0, 0x00b23333), (21961.0, 0x09b73333), (22112.0, 0x1fbb3533),
    (22225.0, 0x36be3733), (22748.0, 0xc1cc4733), (22965.0, 0xecd25133), (23159.0, 0xfed75c33), (23272.0, 0xfeda6333), (23488.0, 0xe9e07233),
    (23642.0, 0xcce47e33), (23757.0, 0xb1e78733),
];

fn sunrise(time: f32) -> [f32; 4] {
    let argb = |c: u32| [16, 8, 0, 24].map(|s| (c >> s & 255) as f32 / 255.0);
    let next = SUNRISE.iter().position(|f| f.0 > time).unwrap_or(0);
    let (a, b) = (SUNRISE[(next + 31) % 32], SUNRISE[next]);
    let t = (time - a.0).rem_euclid(24000.0) / (b.0 - a.0).rem_euclid(24000.0).max(1.0);
    let (a, b) = (argb(a.1), argb(b.1));
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// The sun's angle in degrees, 0 at noon: the day eased by a curve that lingers at noon and midnight.
pub fn sun_angle(time: f32) -> f32 {
    let x = ((time - 6000.0) / 24000.0).rem_euclid(1.0);
    let bezier = |t: f32, a: f32, b: f32| 3.0 * (1.0 - t) * (1.0 - t) * t * a + 3.0 * (1.0 - t) * t * t * b + t * t * t;
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..16 {
        let t = (lo + hi) * 0.5;
        if bezier(t, 0.362, 0.638) < x { lo = t } else { hi = t }
    }
    bezier((lo + hi) * 0.5, 0.241, 0.759) * 360.0
}

/// The sky now.
pub struct Sky {
    pub air: Air,
    /// The colour overhead.
    pub color: Rgb,
    /// From 0 at night to 1 by day; less in rain.
    pub daylight: f32,
    skybox: Skybox,
    hidden: bool,
    /// The eye is below the horizon.
    below: bool,
    sun: f32,
    stars: f32,
    sunrise: [f32; 4],
    clouds: [f32; 4],
    rain: f32,
    moon: usize,
    sky_end: f32,
    time: f64,
}

impl Sky {
    /// EnvironmentAttributes, FogRenderer.computeFogColor and setupFog.
    pub fn new(w: &Weather) -> Sky {
        let time = w.time.rem_euclid(24000.0) as f32;
        let biome = w.biome;
        let dims = (133.0, 11867.0, 13670.0, 22330.0);
        let (sky_base, fog_base, ambient, mut light_color, light_factor) = match w.skybox {
            Skybox::Overworld => {
                let t = (730.0, 11270.0, 13140.0, 22860.0);
                let factor = day(time, t, [1.0], [0.24])[0];
                let sky = biome.map_or([0x78, 0xA7, 0xFF], |b| b.sky);
                (rgb(sky), rgb([0xC0, 0xD8, 0xFF]), rgb([0x0A; 3]), day(time, t, [1.0; 3], rgb([0x7A, 0x7A, 0xFF])), factor)
            }
            Skybox::Nether => ([0.0; 3], rgb([0x33, 8, 8]), rgb([0x30, 0x28, 0x21]), rgb([0x7A, 0x7A, 0xFF]), 0.0),
            Skybox::End => ([0.0; 3], rgb([0x18, 0x13, 0x18]), rgb([0x3F, 0x47, 0x3F]), rgb([0xAC, 0x60, 0xCD]), 0.0),
        };
        let fog_base = biome.filter(|b| b.fog != [0; 3]).map_or(fog_base, |b| rgb(b.fog));
        let over = w.skybox == Skybox::Overworld;
        let (mut color, mut fog) = (sky_base, fog_base);
        let (mut rise, mut clouds, mut stars) = ([0.0; 4], [1.0, 1.0, 1.0, 0.8], 0.0);
        let mut factor = light_factor;
        if over {
            let (s, f) = (day(time, dims, [1.0; 3], [0.0; 3]), day(time, dims, [1.0; 3], rgb([0x0F, 0x0F, 0x16])));
            color = std::array::from_fn(|i| color[i] * s[i]);
            fog = std::array::from_fn(|i| fog[i] * f[i]);
            let c = day(time, dims, [1.0; 4], [0x19 as f32 / 255.0, 0x19 as f32 / 255.0, 0x26 as f32 / 255.0, 1.0]);
            clouds = [c[0], c[1], c[2], 0.8];
            rise = sunrise(time);
            stars = key(&STARS, time)[0];
            // WeatherAttributes: rain greys the sky, dims the light and hides the stars.
            let grey = |c: Rgb, by: f32, keep: f32| {
                let g = (c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11) * keep;
                mix(c, [g; 3], by)
            };
            // Rain is only the part that thunder isn't.
            let (thunder, rain) = (w.thunder.min(w.rain), (w.rain - w.thunder).max(0.0));
            color = grey(grey(color, rain * 0.75, 0.6), thunder * 0.94, 0.24);
            let less = |c: Rgb| -> Rgb {
                let by = [(0.5, 0.25), (0.5, 0.25), (0.6, 0.3)];
                std::array::from_fn(|i| c[i] * (1.0 - rain * (1.0 - by[i].0)) * (1.0 - thunder * (1.0 - by[i].1)))
            };
            fog = less(fog);
            let white = grey(grey([clouds[0], clouds[1], clouds[2]], rain * 0.5, 0.24), thunder * 0.94, 0.095);
            clouds = [white[0], white[1], white[2], 0.8];
            let glow = less([rise[0], rise[1], rise[2]]);
            rise = [glow[0], glow[1], glow[2], rise[3]];
            stars *= (1.0 - rain) * (1.0 - thunder);
            let dim = |v: f32, to: f32| {
                let v = v + (to - v) * 0.3125 * rain;
                v + (to - v) * 0.527_343_75 * thunder
            };
            factor = dim(factor, 0.24);
            let night = rgb([0x7A, 0x7A, 0xFF]);
            light_color = std::array::from_fn(|i| dim(light_color[i], night[i]));
        }
        let rd = w.view_distance;
        let sun = sun_angle(time);
        let mut range = [0.0, 1024.0, rd - (rd * 0.1).clamp(4.0, 64.0), rd];
        let mut fog_color = match w.eye_in {
            EyeIn::Lava => {
                range[..2].copy_from_slice(&if w.spectator { [-8.0, rd * 0.5] } else if w.fire_proof { [0.0, 5.0] } else { [0.25, 1.0] });
                rgb([0x99, 0x1A, 0])
            }
            EyeIn::Snow => {
                range[..2].copy_from_slice(&if w.spectator { [-8.0, rd * 0.5] } else { [0.0, 2.0] });
                rgb([0x9F, 0xBA, 0xCC])
            }
            EyeIn::Water => {
                let murky = if biome.is_some_and(|b| b.name.contains("swamp")) { 0.85 } else { 1.0 };
                range[..2].copy_from_slice(&[-8.0, 96.0 * murky * w.water_vision.max(0.25)]);
                biome.map_or(rgb([5, 5, 0x33]), |b| rgb(b.water_fog))
            }
            EyeIn::Air => {
                if over && rd >= 64.0 {
                    let x = if sun.to_radians().sin() > 0.0 { -1.0 } else { 1.0 };
                    let looking = w.forward[0] * x;
                    if looking > 0.0 {
                        fog = mix(fog, [rise[0], rise[1], rise[2]], looking * rise[3]);
                    }
                }
                if w.skybox == Skybox::Nether {
                    range[..2].copy_from_slice(&[10.0, 96.0]);
                } else {
                    range[..2].copy_from_slice(&[-160.0 * w.rain_fog, 1024.0 - 256.0 * w.rain_fog]);
                }
                if w.boss_fog {
                    (range[0], range[1]) = (range[0].min(10.0), range[1].min(96.0));
                }
                let t = 1.0 - ((rd / 16.0 / 32.0).clamp(0.0, 1.0) * 0.75 + 0.25).powf(0.25);
                let dim = if over { 1.0 - w.thunder * 0.5 } else { 1.0 };
                let rained = if over { [1.0 - w.rain * 0.5, 1.0 - w.rain * 0.5, 1.0 - w.rain * 0.4] } else { [1.0; 3] };
                mix(fog, std::array::from_fn(|i| color[i] * rained[i] * dim), t)
            }
        };
        // The dark near the bottom of the world.
        let onset = if w.flat { 1.0 } else { 32.0 };
        let mut dark = ((onset + w.min_y - w.eye[1]) / onset).clamp(0.0, 1.0);
        match (w.blind, w.dark) {
            (Some(left), _) => dark = if (0.0..20.0).contains(&left) { dark.max(left / 20.0) } else { 1.0 },
            (None, Some((in_, _))) => dark = dark.max(in_),
            _ => {}
        }
        if !matches!(w.eye_in, EyeIn::Lava | EyeIn::Snow) {
            fog_color = fog_color.map(|v| v * (1.0 - dark) * (1.0 - dark));
        }
        let wither = mix([1.0; 3], [0.7, 0.6, 0.6], w.boss_dark);
        fog_color = std::array::from_fn(|i| fog_color[i] * wither[i]);
        let most = fog_color[0].max(fog_color[1]).max(fog_color[2]);
        let brighten = if w.eye_in == EyeIn::Water { w.water_vision } else { w.night_vision };
        if brighten > 0.0 && fog_color.iter().all(|c| *c > 0.0) {
            fog_color = fog_color.map(|v| v + (v / most - v) * brighten);
        }
        let mut sky_end = match w.eye_in {
            EyeIn::Air if !w.boss_fog => rd.min(512.0),
            _ => range[1],
        };
        // BlindnessFogEnvironment and DarknessFogEnvironment.
        if !matches!(w.eye_in, EyeIn::Lava | EyeIn::Snow) {
            if let Some(left) = w.blind {
                let far = if left < 0.0 { 5.0 } else { rd + (5.0 - rd) * (left / 20.0).min(1.0) };
                range[..2].copy_from_slice(&[far * 0.25, far]);
                sky_end = far * 0.8;
            } else if let Some((in_, _)) = w.dark {
                let far = rd + (15.0 - rd) * in_;
                range[..2].copy_from_slice(&[far * 0.75, far]);
                sky_end = far;
            }
        }
        let (dark_gamma, pulse) = w.dark.unwrap_or_default();
        let ambient: Rgb = std::array::from_fn(|i| ambient[i].max(0.6 * w.night_vision) * wither[i] - pulse);
        light_color = std::array::from_fn(|i| light_color[i] * wither[i]);
        let air = Air {
            eye: w.eye,
            fog_color,
            fog: range,
            sky_light: [light_color[0] * factor, light_color[1] * factor, light_color[2] * factor, (w.gamma - dark_gamma).max(0.0)],
            ambient: [ambient[0], ambient[1], ambient[2], 1.4 + w.flicker],
        };
        Sky {
            air,
            color,
            daylight: ((factor - 0.24) / 0.76).clamp(0.0, 1.0),
            skybox: w.skybox,
            below: w.eye[1] < if w.flat { w.min_y } else { 63.0 } && w.eye_in != EyeIn::Water,
            hidden: matches!(w.eye_in, EyeIn::Lava | EyeIn::Snow) || w.blind.is_some() || w.dark.is_some() || w.boss_fog,
            sun,
            stars,
            sunrise: rise,
            clouds,
            rain: w.rain,
            moon: (w.time / 24000.0).floor().rem_euclid(8.0) as usize,
            sky_end,
            time: w.time,
        }
    }
}

fn bytes(c: Rgb, a: f32) -> [u8; 4] {
    [c[0], c[1], c[2], a].map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)
}

const MOONS: [&str; 8] = ["full_moon", "waning_gibbous", "third_quarter", "waning_crescent", "new_moon", "waxing_crescent", "first_quarter", "waxing_gibbous"];

pub struct SkyRenderer {
    stars: Still,
    clouds: Option<Still>,
    /// Which cloud cell the mesh was made round, and whether from below it.
    clouds_at: (i32, i32, i8),
    /// Where there are clouds, a bit a cell.
    map: Vec<bool>,
    side: i32,
    white: (f32, f32),
}

/// How high clouds are, and how far they are drawn, in cells of 12 blocks.
const CLOUD_HEIGHT: f32 = 192.33;
const CLOUD_CELLS: i32 = 22;

impl SkyRenderer {
    pub fn new(atlas: &Interface, clouds: Option<&Image>) -> SkyRenderer {
        let w = atlas.sprites.get("white").map_or([0; 4], |s| s.at);
        let white = (f32::from(w[0]) + 2.0, f32::from(w[1]) + 2.0);
        // SkyRenderer.buildStars, with its seed.
        let mut r = Random::new(10842);
        let mut v = Vec::new();
        for _ in 0..1500 {
            let p: Rgb = std::array::from_fn(|_| r.float() * 2.0 - 1.0);
            let size = 0.15 + r.float() * 0.1;
            let l = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
            if l <= 0.010_000_001 || l >= 1.0 {
                continue;
            }
            let at = p.map(|c| c / l.sqrt() * 100.0);
            let turn = (r.double() * std::f64::consts::TAU) as f32;
            let f = at.map(|c| -c / 100.0);
            let cross = crate::math::cross;
            let right = cross([0.0, 1.0, 0.0], f);
            let n = right.iter().map(|c| c * c).sum::<f32>().sqrt().max(1.0e-6);
            let right = right.map(|c| c / n);
            let up = cross(f, right);
            let (s, c) = (-turn).sin_cos();
            let corner = |a: f32, b: f32| {
                let p = std::array::from_fn(|i| at[i] + (right[i] * c + up[i] * s) * a + (up[i] * c - right[i] * s) * b);
                Vertex::of(p, white.0, white.1, [255; 4])
            };
            v.extend([corner(size, -size), corner(size, size), corner(-size, size), corner(-size, -size)]);
        }
        let (map, side) = clouds.map_or((Vec::new(), 0), |c| (c.pixels.chunks_exact(4).map(|p| p[3] >= 10).collect(), c.width as i32));
        SkyRenderer { stars: Still::new(&v), clouds: None, clouds_at: (i32::MAX, 0, 0), map, side, white }
    }

    fn cloud(&self, x: i32, z: i32) -> bool {
        self.side > 0 && self.map[(z.rem_euclid(self.side) * self.side + x.rem_euclid(self.side)) as usize]
    }

    /// The sky's shapes for this frame.
    pub fn prepare(&mut self, sky: &Sky, atlas: &Interface, images: &Images, draw: &mut Draw) -> Option<Still> {
        let mut old = None;
        if sky.hidden {
            return old;
        }
        draw.phase(Phase::Sky);
        let eye = sky.air.eye;
        let around = |p: Rgb| [p[0] + eye[0], p[1] + eye[1], p[2] + eye[2]];
        let (u, v) = self.white;
        match sky.skybox {
            Skybox::Nether => return old,
            Skybox::End => {
                if let Some(img) = images.own("end_sky") {
                    for turn in [Place::HERE, Place::turned(0, 90.0), Place::turned(0, -90.0), Place::turned(0, 180.0), Place::turned(2, 90.0), Place::turned(2, -90.0)] {
                        let c = [40, 40, 40, 255];
                        let q = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)]
                            .map(|(x, z)| Vertex::of(around(turn.point([x * 100.0, -100.0, z * 100.0])), (x + 1.0) * 1024.0, (z + 1.0) * 1024.0, c));
                        draw.quad(img, Mode::Sky, q);
                    }
                }
                return old;
            }
            Skybox::Overworld => {}
        }
        // The disc overhead, its colour running into the fog's towards the edge.
        const RINGS: [f32; 10] = [0.0, 10.0, 22.0, 38.0, 56.0, 80.0, 110.0, 150.0, 220.0, 512.0];
        const SIDES: usize = 12;
        let corner = |r: f32, i: usize| {
            let (s, c) = (i as f32 * core::f32::consts::TAU / SIDES as f32).sin_cos();
            let t = ((r * r + 256.0).sqrt() / sky.sky_end).min(1.0);
            Vertex::of(around([r * c, 16.0, r * s]), u, v, bytes(mix(sky.color, sky.air.fog_color, t), 1.0))
        };
        for r in RINGS.windows(2) {
            for i in 0..SIDES {
                draw.quad(Img::Atlas, Mode::Sky, [corner(r[0], i), corner(r[1], i), corner(r[1], i + 1), corner(r[0], i + 1)]);
            }
        }
        // Sunrise and sunset: a fan towards the sun.
        let a = sky.sunrise[3];
        if a > 0.001 {
            let turn = Place::all(&[
                Place::turned(0, 90.0),
                Place::turned(2, if sky.sun.to_radians().sin() < 0.0 { 180.0 } else { 0.0 }),
                Place::turned(2, 90.0),
            ]);
            let glow = [sky.sunrise[0], sky.sunrise[1], sky.sunrise[2]];
            let middle = Vertex::of(around(turn.point([0.0, 100.0, 0.0])), u, v, bytes(glow, a));
            let rim = |i: usize| {
                let (s, c) = (i as f32 * core::f32::consts::TAU / 16.0).sin_cos();
                Vertex::of(around(turn.point([s * 120.0, c * 120.0, -c * 40.0 * a])), u, v, bytes(glow, 0.0))
            };
            for i in 0..16 {
                draw.quad(Img::Atlas, Mode::Sky, [middle, rim(i), rim(i + 1), rim(i + 1)]);
            }
        }
        // Sun and moon.
        let clear = bytes([1.0; 3], 1.0 - sky.rain);
        for (name, size, angle) in [("sky/sun".to_string(), 30.0, sky.sun), (format!("sky/moon/{}", MOONS[sky.moon]), 20.0, sky.sun + 180.0)] {
            let Some(s) = atlas.sprites.get(&name) else { continue };
            let [x, y, w, h] = s.at.map(f32::from);
            let turn = Place::all(&[Place::turned(1, -90.0), Place::turned(0, angle)]);
            let q = [(-1.0, -1.0, 0.0, 0.0), (1.0, -1.0, 1.0, 0.0), (1.0, 1.0, 1.0, 1.0), (-1.0, 1.0, 0.0, 1.0)]
                .map(|(a, b, s, t)| Vertex::of(around(turn.point([a * size, 100.0, b * size])), x + w * s, y + h * t, clear));
            draw.quad(Img::Atlas, Mode::SkyGlow, q);
        }
        // Below the horizon, the black of what is under the world.
        if sky.below {
            let corner = |r: f32, i: usize| {
                let (s, c) = (i as f32 * core::f32::consts::TAU / SIDES as f32).sin_cos();
                let t = ((r * r + 16.0).sqrt() / sky.sky_end).min(1.0);
                Vertex::of(around([r * c, -4.0, r * s]), u, v, bytes(sky.air.fog_color.map(|f| f * t), 1.0))
            };
            for r in RINGS.windows(2) {
                for i in 0..SIDES {
                    draw.quad(Img::Atlas, Mode::Sky, [corner(r[0], i), corner(r[0], i + 1), corner(r[1], i + 1), corner(r[1], i)]);
                }
            }
        }
        // Clouds: a mesh round the cell the eye is under, made again when that changes.
        let (cx, cz, _, _) = self.drift(sky);
        let rel = CLOUD_HEIGHT - eye[1];
        let side = if rel > 0.0 { 0 } else if rel < -4.0 { 2 } else { 1 };
        if self.side > 0 && self.clouds_at != (cx, cz, side) {
            self.clouds_at = (cx, cz, side);
            let mesh = self.mesh(cx, cz, side);
            old = self.clouds.replace(Still::new(&mesh));
        }
        old
    }

    /// The cloud cell over the eye, and how far into it the eye is, in blocks.
    fn drift(&self, sky: &Sky) -> (i32, i32, f32, f32) {
        let (x, z) = (f64::from(sky.air.eye[0]) + sky.time.rem_euclid(1.0e6) * 0.030_000_001, f64::from(sky.air.eye[2]) + 3.96);
        let (cx, cz) = ((x / 12.0).floor(), (z / 12.0).floor());
        (cx as i32, cz as i32, (x - cx * 12.0) as f32, (z - cz * 12.0) as f32)
    }

    /// CloudRenderer.buildMesh, fancy: cells 12 wide and 4 tall, without the sides between them and
    /// those that face away.
    fn mesh(&self, cx: i32, cz: i32, side: i8) -> Vec<Vertex> {
        let mut out = Vec::new();
        for dz in -CLOUD_CELLS..=CLOUD_CELLS {
            for dx in -CLOUD_CELLS..=CLOUD_CELLS {
                if dx * dx + dz * dz > CLOUD_CELLS * CLOUD_CELLS || !self.cloud(cx + dx, cz + dz) {
                    continue;
                }
                let (x, z) = (dx as f32 * 12.0, dz as f32 * 12.0);
                let mut face = |shade: f32, p: [[f32; 3]; 4]| {
                    // Clouds end where the mesh does.
                    let c = p.map(|p| {
                        let far = ((p[0] * p[0] + p[2] * p[2]).sqrt() / (CLOUD_CELLS as f32 * 12.0)).min(1.0);
                        let fade = 1.0 - (far * 3.0 - 2.0).max(0.0);
                        Vertex::of(p, self.white.0, self.white.1, bytes([shade; 3], fade))
                    });
                    out.extend(c);
                };
                let (x1, z1) = (x + 12.0, z + 12.0);
                if side > 0 {
                    face(1.0, [[x, 4.0, z], [x, 4.0, z1], [x1, 4.0, z1], [x1, 4.0, z]]);
                }
                if side < 2 {
                    face(0.7, [[x, 0.0, z], [x1, 0.0, z], [x1, 0.0, z1], [x, 0.0, z1]]);
                }
                let near = side == 1 && dx.abs() <= 1 && dz.abs() <= 1;
                if (dz > 0 || near) && !self.cloud(cx + dx, cz + dz - 1) {
                    face(0.8, [[x, 0.0, z], [x, 4.0, z], [x1, 4.0, z], [x1, 0.0, z]]);
                }
                if (dz < 0 || near) && !self.cloud(cx + dx, cz + dz + 1) {
                    face(0.8, [[x, 0.0, z1], [x1, 0.0, z1], [x1, 4.0, z1], [x, 4.0, z1]]);
                }
                if (dx > 0 || near) && !self.cloud(cx + dx - 1, cz + dz) {
                    face(0.9, [[x, 0.0, z], [x, 0.0, z1], [x, 4.0, z1], [x, 4.0, z]]);
                }
                if (dx < 0 || near) && !self.cloud(cx + dx + 1, cz + dz) {
                    face(0.9, [[x1, 0.0, z], [x1, 4.0, z], [x1, 4.0, z1], [x1, 0.0, z1]]);
                }
            }
        }
        out
    }

    /// The sky's runs, then the stars.
    pub fn render(&self, sky: &Sky, view_proj: &Mat4, draw: &Draw, images: &Images, textures: &BlockTextures) {
        draw.render(Phase::Sky, view_proj, &sky.air, images, textures);
        if sky.hidden || sky.skybox != Skybox::Overworld || sky.stars < 0.005 {
            return;
        }
        let e = sky.air.eye;
        let turn = Place::all(&[Place::moved(e[0], e[1], e[2]), Place::turned(1, -90.0), Place::turned(0, sky.sun)]);
        draw.tint([sky.stars; 4]);
        draw.still(&self.stars, Img::Atlas, Mode::SkyGlow, &view_proj.mul(&turn.matrix()), &sky.air, 0.0, images, textures);
        draw.tint([1.0; 4]);
    }

    pub fn render_clouds(&self, sky: &Sky, view_proj: &Mat4, draw: &Draw, images: &Images, textures: &BlockTextures) {
        let Some(clouds) = self.clouds.as_ref().filter(|_| !sky.hidden && sky.skybox == Skybox::Overworld) else { return };
        let (_, _, fx, fz) = self.drift(sky);
        let e = sky.air.eye;
        let at = Place::moved(e[0] - fx, CLOUD_HEIGHT, e[2] - fz);
        draw.tint(sky.clouds);
        draw.still(clouds, Img::Atlas, Mode::BlendSolid, &view_proj.mul(&at.matrix()), &sky.air, 0.0, images, textures);
        draw.tint([1.0; 4]);
    }
}
