//! The sheen that runs over enchanted things (RenderType.setupGlintTexturing).

use std::sync::OnceLock;

use crate::draw::Img;

/// How many of the sheen's texels one of a thing's own is long, across and down, and which of the two
/// pictures it is.
#[derive(Clone, Copy)]
pub struct Sheen(pub f32, pub f32, pub usize);

pub const ITEM: Sheen = Sheen(0.5, 0.5, 0);
pub const ENTITY: Sheen = Sheen(1.0, 1.0, 0);
pub const ARMOUR: Sheen = Sheen(0.32, 0.64, 1);

/// Its pictures' size.
const SIDE: f32 = 128.0;
/// How strong it is (the options' usual 75 %).
pub const STRENGTH: f32 = 0.75;

/// How bright the one on items is, for the interface.
static LIGHT: OnceLock<Vec<u8>> = OnceLock::new();
static IMAGES: OnceLock<[Img; 2]> = OnceLock::new();

pub fn set(images: [Img; 2], item: &[u8]) {
    let _ = IMAGES.set(images);
    let _ = LIGHT.set(item.chunks_exact(4).map(|p| p[2]).collect());
}

pub fn image(s: Sheen) -> Option<Img> {
    IMAGES.get().map(|i| i[s.2])
}

/// Where it is now, in texels (`age` in ticks): it runs across in 27.5 seconds and down in 7.5.
pub fn now(age: f32) -> [f32; 2] {
    let ms = age * 50.0 * 4.0;
    [-(ms % 110_000.0) / 110_000.0 * SIDE, (ms % 30_000.0) / 30_000.0 * SIDE]
}

/// A thing's texel, in the sheen's: turned by ten degrees.
pub fn at(s: Sheen, now: [f32; 2], u: f32, v: f32) -> [f32; 2] {
    let (u, v) = (u * s.0, v * s.1);
    [now[0] + u * 0.984_807_8 - v * 0.173_648_2, now[1] + u * 0.173_648_2 + v * 0.984_807_8]
}

/// How bright it is there, 0 to 1, smoothly.
pub fn light([u, v]: [f32; 2]) -> f32 {
    let Some(l) = LIGHT.get().filter(|l| l.len() == 128 * 128) else { return 0.0 };
    let (i, j) = (u.floor(), v.floor());
    let (fu, fv) = (u - i, v - j);
    let p = |x: i32, y: i32| f32::from(l[((y & 127) * 128 + (x & 127)) as usize]);
    let (i, j) = (i as i32, j as i32);
    let (a, b) = (p(i, j) + (p(i + 1, j) - p(i, j)) * fu, p(i, j + 1) + (p(i + 1, j + 1) - p(i, j + 1)) * fu);
    (a + (b - a) * fv) / 255.0
}
