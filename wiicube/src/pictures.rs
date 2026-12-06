//! Pictures of items that depend on the one in hand: what colour a potion is, which trim armour has,
//! whose head it is, where a compass points. They are put together when first seen, and go to spare
//! places after the other items' pictures.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::look::{self, Look};
use crate::math::Random;
use crate::pack::{Interface, Item, Wardrobe};
use crate::things::GLINT;

/// How an item's picture is put together (wiicube-prepare's pictures.rs).
#[derive(Clone, Debug, Default)]
pub struct Recipe {
    pub layers: Vec<Layer>,
    /// What each trim's material adds.
    pub trims: Vec<(String, String)>,
    /// A compass (1), one to where the player died (2) or a clock (3), from its first picture on.
    pub dial: u8,
    pub dials: Vec<String>,
    pub broken: Option<String>,
    /// The sides of its model that a skin or patterns go on.
    pub sides: Vec<Side>,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub picture: String,
    /// What colours it: nothing, a dye, a potion, fireworks.
    pub by: u8,
    /// Only there when it has been dyed.
    pub optional: bool,
    pub color: [u8; 3],
}

/// Where it is in the slot, in sixteenths; what of its texture it shows; how bright it is.
#[derive(Clone, Debug)]
pub struct Side {
    pub pos: [[f32; 2]; 4],
    pub uv: [[f32; 2]; 4],
    pub shade: f32,
}

/// Rows of spare places, 64 in each.
const ROWS: u32 = 8;
const CELL: usize = 32;
/// How many are put together in a frame: more would be felt.
const A_FRAME: u32 = 4;
/// What of a skin a head's picture needs.
const HEAD: usize = 64 * 16 * 4;

struct Sheet {
    width: usize,
    icons_y: usize,
    /// The first spare place.
    spare: usize,
    pixels: Vec<u8>,
    places: HashMap<String, [u16; 4]>,
    items: std::sync::Arc<Vec<Item>>,
    /// Which texels of the finer pictures are there.
    fine: HashMap<i32, [u32; 32]>,
}

#[derive(Default)]
struct Made {
    places: HashMap<(i32, u16), u16>,
    next: u16,
    /// How many this frame.
    new: u32,
    wanted: Vec<(u16, Vec<u8>)>,
    skins: HashMap<u16, Vec<u8>>,
}

static SHEET: OnceLock<Sheet> = OnceLock::new();
static MADE: Mutex<Option<Made>> = Mutex::new(None);

/// Makes room after the pictures that are there. Called before they go to the GPU.
pub fn room(i: &mut Interface) -> u32 {
    let first = i.height;
    i.height += ROWS * CELL as u32;
    i.pixels.resize((i.width * i.height * 4) as usize, 0);
    first
}

/// `first` is what [`room`] said; `skins` the game's own, to take the heads from.
pub fn start(i: &mut Interface, first: u32, items: std::sync::Arc<Vec<Item>>, skins: &Wardrobe, (wide, _, skin_pixels): (u32, u32, &[u8])) {
    let pixels = std::mem::take(&mut i.pixels);
    let width = i.width as usize;
    let mut fine = HashMap::new();
    for (n, _) in items.iter().enumerate().filter(|(_, i)| i.key.ends_with("_spear_in_hand")) {
        let (x, y) = (n % (width / CELL) * CELL, i.icons_y as usize + n / (width / CELL) * CELL);
        fine.insert(n as i32, std::array::from_fn(|r| (0..CELL).fold(0u32, |m, c| m | u32::from(pixels[((y + r) * width + x + c) * 4 + 3] > 25) << c)));
    }
    let mut made = Made::default();
    for n in 0..18u16 {
        let Some(at) = skins.skins.get(usize::from(n)) else { break };
        let row = |r: usize| ((usize::from(at[1]) + r) * wide as usize + usize::from(at[0])) * 4;
        made.skins.insert(n, (0..16).flat_map(|r| skin_pixels[row(r)..][..256].to_vec()).collect());
    }
    if let Ok(mut m) = MADE.lock() {
        *m = Some(made);
    }
    let places = i.sprites.iter().map(|(n, s)| (n.clone(), s.at)).collect();
    let spare = ((first - i.icons_y) as usize).div_ceil(CELL) * (width / CELL);
    let _ = SHEET.set(Sheet { width, icons_y: i.icons_y as usize, spare, pixels, places, items, fine });
}

/// A skin has come: its head is shown from now on.
pub fn skin(slot: u8, pixels: &[u8]) {
    if let Ok(mut m) = MADE.lock()
        && let Some(m) = &mut *m
        && pixels.len() >= HEAD
    {
        m.skins.insert(18 + u16::from(slot), pixels[..HEAD].to_vec());
        // Its face is made again.
        m.places.remove(&(i32::MIN, 18 + u16::from(slot)));
    }
}

/// What was put together since the last call: where it goes, 32 wide, and its pixels.
pub fn new() -> Vec<([u32; 2], Vec<u8>)> {
    let (Some(s), Ok(mut m)) = (SHEET.get(), MADE.lock()) else { return Vec::new() };
    let Some(m) = &mut *m else { return Vec::new() };
    m.new = 0;
    m.wanted.drain(..).map(|(n, px)| (s.cell(s.spare + usize::from(n)), px)).collect()
}

/// An item's name in the game's files.
pub fn key(item: i32) -> &'static str {
    SHEET.get().and_then(|s| s.items.get(item as usize)).map_or("", |i| i.key.as_str())
}

/// Whether an item shines without being enchanted.
pub fn shines(item: i32) -> bool {
    SHEET.get().and_then(|s| s.items.get(item as usize)).is_some_and(|i| i.shines)
}

/// A finer picture's texels, 32 a side.
pub fn fine(item: i32) -> Option<&'static [u32; 32]> {
    SHEET.get()?.fine.get(&item)
}

impl Sheet {
    fn cell(&self, n: usize) -> [u32; 2] {
        let row = self.width / CELL;
        [(n % row * CELL) as u32, (self.icons_y + n / row * CELL) as u32]
    }

    fn own(&self, item: i32) -> [f32; 3] {
        let [x, y] = self.cell(item as usize);
        [x as f32, y as f32, CELL as f32]
    }

    fn texel(&self, x: usize, y: usize) -> [f32; 4] {
        let p = &self.pixels[(y * self.width + x) * 4..][..4];
        [0, 1, 2, 3].map(|i| f32::from(p[i]) / 255.0)
    }

    /// A picture laid over a slot's.
    fn lay(&self, out: &mut [[f32; 4]], name: &str, tint: [f32; 3]) {
        let Some(&[x, y, w, _]) = self.places.get(name) else { return };
        for (k, o) in out.iter_mut().enumerate() {
            let (u, v) = (k % CELL * usize::from(w) / CELL, k / CELL * usize::from(w) / CELL);
            over(o, self.texel(usize::from(x) + u, usize::from(y) + v), tint);
        }
    }

    /// A model's side with a texture on it, over a slot's picture. `texel` is asked for places in the texture.
    fn side(out: &mut [[f32; 4]], s: &Side, tint: [f32; 3], texel: impl Fn(f32, f32) -> [f32; 4]) {
        let p = s.pos.map(|p| p.map(|v| v * 2.0));
        let (a, b) = ([p[1][0] - p[0][0], p[1][1] - p[0][1]], [p[3][0] - p[0][0], p[3][1] - p[0][1]]);
        let d = a[0] * b[1] - a[1] * b[0];
        if d.abs() < 0.01 {
            return;
        }
        let low = |i: usize| p.iter().map(|q| q[i]).fold(f32::MAX, f32::min).floor().clamp(0.0, CELL as f32) as usize;
        let high = |i: usize| p.iter().map(|q| q[i]).fold(f32::MIN, f32::max).ceil().clamp(0.0, CELL as f32) as usize;
        let tint = tint.map(|t| t * s.shade);
        for y in low(1)..high(1) {
            for x in low(0)..high(0) {
                // Nine looks at each, for smooth edges.
                let mut sum = [0.0f32; 4];
                for k in 0..9 {
                    let (px, py) = (x as f32 + (k % 3) as f32 / 3.0 + 1.0 / 6.0 - p[0][0], y as f32 + (k / 3) as f32 / 3.0 + 1.0 / 6.0 - p[0][1]);
                    let (i, j) = ((px * b[1] - py * b[0]) / d, (py * a[0] - px * a[1]) / d);
                    if !(0.0..1.0).contains(&i) || !(0.0..1.0).contains(&j) {
                        continue;
                    }
                    let t = texel(s.uv[0][0] + i * (s.uv[1][0] - s.uv[0][0]) + j * (s.uv[3][0] - s.uv[0][0]), s.uv[0][1] + i * (s.uv[1][1] - s.uv[0][1]) + j * (s.uv[3][1] - s.uv[0][1]));
                    for c in 0..3 {
                        sum[c] += t[c] * t[3] / 9.0;
                    }
                    sum[3] += t[3] / 9.0;
                }
                if sum[3] > 0.0 {
                    over(&mut out[y * CELL + x], [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3], sum[3]], tint);
                }
            }
        }
    }

    /// The picture of an item with this look, where it has one of its own.
    fn make(&self, item: i32, l: &Look, skins: &HashMap<u16, Vec<u8>>) -> Option<Vec<u8>> {
        let r = self.items.get(item as usize)?.recipe.as_deref()?;
        let rgb = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.0);
        let plain = || -> Vec<[f32; 4]> {
            let [x, y] = self.cell(item as usize);
            (0..CELL * CELL).map(|k| self.texel(x as usize + k % CELL, y as usize + k / CELL)).collect()
        };
        let mut out;
        if !r.sides.is_empty() {
            out = plain();
            if let Some(skin) = l.skin {
                out.fill([0.0; 4]);
                // Both the thin-armed and the others have the same head.
                let n = skin.number();
                let n = if n < 18 { n } else { 18 + (n - 18) % crate::skins::ROOM as u16 };
                let px = skins.get(&n)?;
                for s in &r.sides {
                    Sheet::side(&mut out, s, [1.0; 3], |u, v| {
                        let (x, y) = ((u * 64.0) as usize, (v * 64.0) as usize);
                        px.get((y * 64 + x) * 4..).and_then(|p| p.get(..4)).map_or([0.0; 4], |p| [0, 1, 2, 3].map(|i| f32::from(p[i]) / 255.0))
                    });
                }
            } else {
                let shield = self.items[item as usize].key == "shield";
                let list = l.patterns.iter().map(|(n, c)| (n.trim_start_matches("minecraft:"), rgb(*c)));
                let ground = shield.then(|| [("shield_base", [1.0; 3]), ("base", l.dye.map_or([1.0; 3], rgb))]);
                for (name, tint) in ground.into_iter().flatten().chain(list) {
                    let Some(&[x, y, w, h]) = self.places.get(&format!("{}/{name}", if shield { "shield" } else { "banner" })) else { continue };
                    for s in &r.sides {
                        // The picture is cut out of the texture, a texel from its corner.
                        Sheet::side(&mut out, s, tint, |u, v| {
                            let (u, v) = (u * 64.0 - 1.0, v * 64.0 - 1.0);
                            self.texel(usize::from(x) + (u.max(0.0) as usize).min(usize::from(w) - 1), usize::from(y) + (v.max(0.0) as usize).min(usize::from(h) - 1))
                        });
                    }
                }
            }
        } else {
            if r.layers.is_empty() && r.broken.is_none() {
                return None;
            }
            out = vec![[0.0; 4]; CELL * CELL];
            if l.broken && let Some(n) = &r.broken {
                self.lay(&mut out, n, [1.0; 3]);
            }
            for a in &r.layers {
                let by = [None, l.dye, l.potion, l.bang][usize::from(a.by) & 3];
                if a.optional && by.is_none() {
                    continue;
                }
                self.lay(&mut out, &a.picture, rgb(by.unwrap_or(a.color)));
            }
            if let Some((material, _)) = &l.trim
                && let Some((_, n)) = r.trims.iter().find(|t| t.0 == *material)
            {
                self.lay(&mut out, n, [1.0; 3]);
            }
            if out.iter().all(|p| p[3] == 0.0) {
                return None;
            }
        }
        Some(out.iter().flatten().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect())
    }
}

/// One colour over another.
fn over(to: &mut [f32; 4], c: [f32; 4], tint: [f32; 3]) {
    if c[3] <= 0.0 {
        return;
    }
    let a = c[3] + to[3] * (1.0 - c[3]);
    for i in 0..3 {
        to[i] = (c[i] * tint[i] * c[3] + to[i] * to[3] * (1.0 - c[3])) / a;
    }
    to[3] = a;
}

/// Where an item's picture is in the interface's image, and how many texels wide. The number is as
/// [`look::of`] gives it.
pub fn at(id: i32) -> [f32; 3] {
    let Some(s) = SHEET.get() else { return [0.0; 3] };
    let item = look::item(id);
    let look = look::get(id);
    if look.as_ref().is_some_and(|l| l.charged > 0) {
        return s.own(look::item(crate::mobs::in_use(&s.items, id, 0.0)));
    }
    let Some(r) = s.items.get(item as usize).and_then(|i| i.recipe.as_deref()) else { return s.own(item) };
    if r.dial != 0 {
        let n = r.dials.len();
        let turn = dial(r.dial, look.as_deref());
        let name = &r.dials[(turn * n as f32).round() as usize % n];
        return s.places.get(name).map_or(s.own(item), |p| [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]);
    }
    let Some(l) = look else { return s.own(item) };
    let Ok(mut m) = MADE.lock() else { return s.own(item) };
    let Some(m) = &mut *m else { return s.own(item) };
    let id = id & !GLINT;
    // A head that has been made stays, whether or not there is still room for the skin.
    let key = match l.skin {
        Some(_) if m.places.contains_key(&(id, 0)) => (id, 0),
        Some(s) => (id, if s.number() < 18 { 1 + s.number() } else { 0 }),
        None => (id, 0),
    };
    let there = |n: u16| {
        let [x, y] = s.cell(s.spare + usize::from(n));
        [x as f32, y as f32, CELL as f32]
    };
    if let Some(n) = m.places.get(&key) {
        return if *n == u16::MAX { s.own(item) } else { there(*n) };
    }
    if m.new >= A_FRAME {
        return s.own(item);
    }
    m.new += 1;
    let Some(px) = s.make(item, &l, &m.skins) else {
        m.places.insert(key, u16::MAX);
        return s.own(item);
    };
    there(m.put(s, key, px))
}

impl Made {
    /// A new picture's spare place.
    fn put(&mut self, s: &Sheet, key: (i32, u16), px: Vec<u8>) -> u16 {
        let most = ROWS as u16 * (s.width / CELL) as u16;
        if self.next == most {
            // They start again; what is still seen comes back in a moment.
            self.places.clear();
            self.next = 0;
        }
        let n = self.next;
        self.next += 1;
        self.places.insert(key, n);
        self.wanted.push((n, px));
        n
    }
}

/// Where a skin's face is (its front with the hat's over it), made when first wanted.
pub fn face(skin: u16) -> Option<[f32; 3]> {
    let s = SHEET.get()?;
    let mut m = MADE.lock().ok()?;
    let m = m.as_mut()?;
    let n = if skin < 18 { skin } else { 18 + (skin - 18) % crate::skins::ROOM as u16 };
    let key = (i32::MIN, n);
    let there = |n: u16| {
        let [x, y] = s.cell(s.spare + usize::from(n));
        [x as f32, y as f32, CELL as f32]
    };
    if let Some(n) = m.places.get(&key) {
        return Some(there(*n));
    }
    if m.new >= A_FRAME {
        return None;
    }
    let skin = m.skins.get(&n)?;
    m.new += 1;
    let texel = |x: usize, y: usize| -> [f32; 4] { std::array::from_fn(|i| f32::from(skin[(y * 64 + x) * 4 + i]) / 255.0) };
    let px = (0..CELL * CELL)
        .flat_map(|k| {
            let (u, v) = (k % CELL * 8 / CELL, k / CELL * 8 / CELL);
            let mut out = texel(8 + u, 8 + v);
            out[3] = 1.0;
            over(&mut out, texel(40 + u, 8 + v), [1.0; 3]);
            out.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
        })
        .collect();
    Some(there(m.put(s, key, px)))
}

/// A dial's hand: it follows with a swing (NeedleDirectionHelper).
#[derive(Clone, Copy)]
struct Hand {
    at: f32,
    speed: f32,
    drag: f32,
}

impl Hand {
    const fn new(drag: f32) -> Hand {
        Hand { at: 0.0, speed: 0.0, drag }
    }

    fn follow(&mut self, to: f32) {
        self.speed = (self.speed + ((to - self.at + 0.5).rem_euclid(1.0) - 0.5) * 0.1) * self.drag;
        self.at = (self.at + self.speed).rem_euclid(1.0);
    }
}

type Spot = Option<(String, [i32; 3])>;

struct Dials {
    level: String,
    /// Where the world's compasses point, and where the player last died.
    spawn: Spot,
    death: Spot,
    eye: [f32; 2],
    heading: Hand,
    lost: Hand,
    time: Hand,
    random: Random,
}

static DIALS: Mutex<Dials> = Mutex::new(Dials { level: String::new(), spawn: None, death: None, eye: [0.0; 2], heading: Hand::new(0.8), lost: Hand::new(0.8), time: Hand::new(0.9), random: Random::new(5) });

/// The player is in another level, or died somewhere.
pub fn level(name: &str, death: Spot) {
    if let Ok(mut d) = DIALS.lock() {
        d.level = name.into();
        d.death = death;
    }
}

pub fn spawn(at: Spot) {
    if let Ok(mut d) = DIALS.lock() {
        d.spawn = at;
    }
}

/// Each tick: where the player is and which way they look (degrees), and how far the day is (0 is noon), where there is one.
pub fn tick(x: f32, z: f32, yaw: f32, day: Option<f32>) {
    if let Ok(mut d) = DIALS.lock() {
        d.eye = [x, z];
        d.heading.follow(0.5 - ((yaw / 360.0).rem_euclid(1.0) - 0.25));
        let (a, b) = (d.random.float(), d.random.float());
        d.lost.follow(a);
        d.time.follow(day.unwrap_or(b));
    }
}

/// How far round a dial's hand is.
fn dial(kind: u8, look: Option<&Look>) -> f32 {
    let Ok(d) = DIALS.lock() else { return 0.0 };
    if kind == 3 {
        return d.time.at;
    }
    let to = match look.and_then(|l| l.lodestone.as_ref()) {
        Some(l) => l.as_ref(),
        None if kind == 2 => d.death.as_ref(),
        None => d.spawn.as_ref(),
    };
    match to.filter(|t| t.0 == d.level) {
        Some((_, p)) => {
            let way = [p[0] as f32 + 0.5 - d.eye[0], p[2] as f32 + 0.5 - d.eye[1]];
            (way[1].atan2(way[0]) / core::f32::consts::TAU + d.heading.at).rem_euclid(1.0)
        }
        None => d.lost.at,
    }
}
