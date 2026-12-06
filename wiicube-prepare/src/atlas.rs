//! One image with everything flat the game draws: the interface's sprites and screens, the fonts,
//! particles, effect icons, the sun and moons, and an icon for every item; and the few images that
//! repeat or fill the screen, kept apart.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{icons, put_name, read_json, read_rgba, strip};

pub const WIDTH: usize = 2048;

struct Sprite {
    name: String,
    w: usize,
    h: usize,
    px: Vec<u8>,
    /// Nine slices: how wide the borders are, left, top, right, bottom (all 0: stretched whole).
    border: [u8; 4],
    /// The middle is stretched instead of repeated.
    stretch: bool,
}

#[derive(Default)]
pub struct Atlas {
    sprites: Vec<Sprite>,
    pub image: Vec<u8>,
    places: HashMap<String, [usize; 4]>,
    /// Letters of the sprite "font/unifont": where in it, and how wide.
    symbols: Vec<(char, [usize; 3])>,
}

/// What servers like to write that isn't in Java's own pictures of letters: punctuation, signs, arrows,
/// mathematics, boxes, shapes, symbols, kana.
const SYMBOLS: [std::ops::RangeInclusive<u32>; 5] = [0x2010..=0x205E, 0x2070..=0x27BF, 0x2900..=0x297F, 0x2B00..=0x2BFF, 0x3001..=0x30FF];

/// The only file in a zip that ends so.
fn unzipped(path: &Path, end: &str) -> Option<Vec<u8>> {
    let zip = fs::read(path).ok()?;
    let n = |at: usize, long: usize| (0..long).rev().try_fold(0, |n, i| Some(n << 8 | *zip.get(at + i)? as usize));
    let directory = zip.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let mut at = n(directory + 16, 4)?;
    for _ in 0..n(directory + 10, 2)? {
        let (packed, size, name) = (n(at + 20, 4)?, n(at + 24, 4)?, n(at + 28, 2)?);
        if zip.get(at + 46..at + 46 + name)?.ends_with(end.as_bytes()) {
            let from = n(at + 42, 4)?;
            let data = from + 30 + n(from + 26, 2)? + n(from + 28, 2)?;
            let data = zip.get(data..data + packed)?;
            if n(at + 10, 2)? == 0 {
                return Some(data.to_vec());
            }
            let mut out = Vec::with_capacity(size);
            std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(data), &mut out).ok()?;
            return Some(out);
        }
        at += 46 + name + n(at + 30, 2)? + n(at + 32, 2)?;
    }
    None
}

/// Every PNG under a folder, with its name from there.
fn pngs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|e| e == "png") {
                let name = p.strip_prefix(dir).unwrap().with_extension("").to_string_lossy().into_owned();
                out.push((name, p));
            }
        }
    }
    out.sort();
    out
}

impl Atlas {
    fn add(&mut self, name: String, path: &Path, crop: Option<(usize, usize)>) {
        let Some((mut px, w)) = read_rgba(path) else {
            println!("no picture {}", path.display());
            return;
        };
        let mut h = px.len() / 4 / w;
        let mut w = w;
        if let Some((cw, ch)) = crop.filter(|c| c.0 < w || c.1 < h) {
            let (cw, ch) = (cw.min(w), ch.min(h));
            px = (0..ch).flat_map(|y| px[y * w * 4..][..cw * 4].to_vec()).collect();
            (w, h) = (cw, ch);
        }
        let meta = read_json(&path.with_extension("png.mcmeta"));
        let scaling = meta.as_ref().and_then(|m| m.get("gui")?.get("scaling"));
        let mut border = [0u8; 4];
        if let Some(s) = scaling.filter(|s| s["type"] == "nine_slice") {
            border = match &s["border"] {
                Value::Object(o) => ["left", "top", "right", "bottom"].map(|k| o.get(k).and_then(Value::as_u64).unwrap_or(0) as u8),
                v => [v.as_u64().unwrap_or(0) as u8; 4],
            };
        }
        // An animated sprite: its first frame, or all of them where it says how high they are.
        if meta.as_ref().and_then(|m| m.get("animation")).is_some_and(|a| a.get("height").is_none()) && h > w {
            h = w;
            px.truncate(w * h * 4);
        }
        let stretch = scaling.is_none_or(|s| s["stretch_inner"] == true);
        self.sprites.push(Sprite { name, w, h, px, border, stretch });
    }

    pub fn new(assets: &Path, effects: &[String], pictures: &crate::pictures::Pictures) -> Atlas {
        let mut a = Atlas::default();
        let t = assets.join("textures");
        for (name, path) in pngs(&t.join("gui/sprites")) {
            if !["realm", "friends", "notification", "pending_invite", "social_interactions"].iter().any(|s| name.contains(s)) {
                a.add(name, &path, None);
            }
        }
        for (name, path) in pngs(&t.join("gui/container")) {
            let crop = match name.as_str() {
                "villager" => (276, 166),
                "beacon" => (230, 219),
                "creative_inventory/tab_inventory" | "creative_inventory/tab_items" | "creative_inventory/tab_item_search" => (195, 136),
                "generic_54" => (176, 222),
                _ => (176, 168),
            };
            a.add(format!("container/{name}"), &path, Some(crop));
        }
        for (name, path) in pngs(&t.join("particle")) {
            a.add(format!("particle/{name}"), &path, None);
        }
        for name in effects {
            a.add(format!("effect/{}", strip(name)), &t.join(format!("mob_effect/{}.png", strip(name))), None);
        }
        for (name, path) in pngs(&t.join("environment/celestial")) {
            a.add(format!("sky/{name}"), &path, None);
        }
        for (name, crop) in [("title/minecraft", (1024, 256)), ("title/edition", (512, 64)), ("book", (192, 192)), ("recipe_book", (148, 167))] {
            a.add(name.into(), &t.join(format!("gui/{name}.png")), Some(crop));
        }
        for (name, path) in [("shadow", "misc/shadow"), ("vignette", "misc/vignette"), ("orb", "entity/experience/experience_orb"), ("bubble_column", "misc/underwater")] {
            a.add(format!("misc/{name}"), &t.join(format!("{path}.png")), None);
        }
        // Darkness at the edges: how dark goes into how much is seen of it.
        if let Some(s) = a.sprites.iter_mut().find(|s| s.name == "misc/vignette") {
            for p in s.px.chunks_exact_mut(4) {
                p.copy_from_slice(&[0, 0, 0, p[0]]);
            }
        }
        // Banners' patterns for the loom: the front of the flag.
        for (name, path) in pngs(&t.join("entity/banner")) {
            let Some((px, w)) = read_rgba(&path) else { continue };
            let px = (0..40).flat_map(|y| px[((y + 1) * w + 1) * 4..][..80].to_vec()).collect();
            a.sprites.push(Sprite { name: format!("banner/{name}"), w: 20, h: 40, px, border: [0; 4], stretch: true });
        }
        // The same for shields, at their own size.
        for (name, path) in pngs(&t.join("entity/shield")) {
            let Some((px, w)) = read_rgba(&path) else { continue };
            let px = (0..22).flat_map(|y| px[((y + 1) * w + 1) * 4..][..48].to_vec()).collect();
            a.sprites.push(Sprite { name: format!("shield/{name}"), w: 12, h: 22, px, border: [0; 4], stretch: true });
        }
        // What some items' pictures are put together from.
        for (name, px, w) in pictures.read(assets) {
            a.sprites.push(Sprite { name, w, h: w, px: px[..w * w * 4].to_vec(), border: [0; 4], stretch: true });
        }
        a.add("advancements/window".into(), &t.join("gui/advancements/window.png"), Some((252, 140)));
        for (name, path) in pngs(&t.join("gui/advancements/backgrounds")) {
            a.add(format!("gui/advancements/backgrounds/{name}"), &path, None);
        }
        for (name, path) in pngs(&t.join("map")) {
            a.add(format!("map/{name}"), &path, None);
        }
        for name in ["ascii", "accented", "nonlatin_european", "ascii_sga"] {
            a.add(format!("font/{name}"), &t.join(format!("font/{name}.png")), None);
        }
        a.unifont(&assets.join("font/unifont.zip"));
        a.sprites.push(Sprite { name: "white".into(), w: 4, h: 4, px: vec![255; 64], border: [0; 4], stretch: true });
        a
    }

    /// UnihexProvider: letters sixteen pixels high, drawn half as big.
    fn unifont(&mut self, path: &Path) {
        let Some(hex) = unzipped(path, ".hex") else {
            println!("no letters in {}", path.display());
            return;
        };
        let letters: Vec<(char, Vec<u32>)> = String::from_utf8_lossy(&hex)
            .lines()
            .filter_map(|l| {
                let (code, rows) = l.split_once(':')?;
                let code = u32::from_str_radix(code, 16).ok().filter(|c| SYMBOLS.iter().any(|s| s.contains(c)))?;
                let each = rows.len() / 16;
                // Every row as sixteen pixels, the first one highest.
                let rows = (0..16).map(|i| Some(u32::from_str_radix(rows.get(i * each..(i + 1) * each)?, 16).ok()? << (16 - each * 4))).collect::<Option<_>>()?;
                (each <= 4).then_some((char::from_u32(code)?, rows))
            })
            .collect();
        const ACROSS: usize = 96;
        let (w, h) = (ACROSS * 17, letters.len().div_ceil(ACROSS) * 17);
        let mut px = vec![0; w * h * 4];
        for (n, (letter, rows)) in letters.iter().enumerate() {
            let all = rows.iter().fold(0, |a, r| a | r);
            // Kana stand in squares; others are as wide as they are.
            let (left, right) = if all == 0 || *letter as u32 >= 0x3001 { (0, 15) } else { (all.leading_zeros() as usize - 16, 15 - all.trailing_zeros() as usize) };
            let (x, y) = (n % ACROSS * 17, n / ACROSS * 17);
            for (j, row) in rows.iter().enumerate() {
                for i in (0..16).filter(|i| row >> (15 - i) & 1 == 1) {
                    px[((y + j) * w + x + i) * 4..][..4].fill(255);
                }
            }
            self.symbols.push((*letter, [x + left, y, right - left + 1]));
        }
        self.sprites.push(Sprite { name: "font/unifont".into(), w, h, px, border: [0; 4], stretch: true });
    }

    /// Lays everything out, the items' icons last, and writes the tables: sprites (name, place,
    /// borders, whether the middle stretches), the first row of icons, the glyphs.
    pub fn write(&mut self, assets: &Path, drawn: &[icons::Icon], pack: &mut Vec<u8>) {
        let mut order: Vec<usize> = (0..self.sprites.len()).collect();
        order.sort_by_key(|i| std::cmp::Reverse(self.sprites[*i].h));
        let (mut x, mut y, mut shelf) = (0, 0, 0);
        for i in order {
            let s = &self.sprites[i];
            if x + s.w > WIDTH {
                (x, y, shelf) = (0, y + shelf + 1, 0);
            }
            if (y + s.h) * WIDTH * 4 > self.image.len() {
                self.image.resize((y + s.h) * WIDTH * 4, 0);
            }
            for row in 0..s.h {
                self.image[((y + row) * WIDTH + x) * 4..][..s.w * 4].copy_from_slice(&s.px[row * s.w * 4..][..s.w * 4]);
            }
            self.places.insert(s.name.clone(), [x, y, s.w, s.h]);
            x += s.w + 1;
            shelf = shelf.max(s.h);
        }
        let icons_y = y + shelf + 1;
        let per_row = WIDTH / icons::CELL;
        self.image.resize((icons_y + drawn.len().div_ceil(per_row) * icons::CELL) * WIDTH * 4, 0);
        for (i, icon) in drawn.iter().enumerate() {
            let (cx, cy) = (i % per_row * icons::CELL, icons_y + i / per_row * icons::CELL);
            for row in 0..icons::CELL {
                self.image[((cy + row) * WIDTH + cx) * 4..][..icons::CELL * 4].copy_from_slice(&icon[row * icons::CELL * 4..][..icons::CELL * 4]);
            }
        }
        let height = self.image.len() / 4 / WIDTH;
        for v in [WIDTH, height, icons_y, self.sprites.len()] {
            pack.extend_from_slice(&(v as u32).to_be_bytes());
        }
        for s in &self.sprites {
            put_name(pack, &s.name);
            for v in self.places[&s.name] {
                pack.extend_from_slice(&(v as u16).to_be_bytes());
            }
            pack.extend_from_slice(&s.border);
            pack.push(u8::from(s.stretch));
        }
        self.glyphs(assets, pack);
        println!("{} sprites and {} icons in {WIDTH}x{height}", self.sprites.len(), drawn.len());
    }

    /// BitmapProvider: which character is where, how tall it stands and how far it moves on.
    fn glyphs(&self, assets: &Path, pack: &mut Vec<u8>) {
        let providers = read_json(&assets.join("font/include/default.json")).expect("the default font");
        // The enchanting table's letters go by numbers of their own.
        let runes = read_json(&assets.join("font/alt.json")).expect("the other font");
        let mut seen: HashMap<char, Vec<u8>> = HashMap::new();
        for p in providers["providers"].as_array().unwrap().iter().chain(runes["providers"].as_array().unwrap()) {
            let Some(file) = p["file"].as_str() else { continue };
            let name = format!("font/{}", strip(file).trim_start_matches("font/").trim_end_matches(".png"));
            let Some(&[px, py, w, h]) = self.places.get(&name) else { continue };
            let rows: Vec<Vec<char>> = p["chars"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().chars().collect()).collect();
            let (cw, ch) = (w / rows[0].len(), h / rows.len());
            let tall = p["height"].as_u64().unwrap_or(8) as usize;
            let ascent = p["ascent"].as_i64().unwrap() as i8;
            for (r, row) in rows.iter().enumerate() {
                for (c, &letter) in row.iter().enumerate() {
                    let letter = if letter > '\0' && name.ends_with("_sga") { char::from_u32(0xE000 + letter as u32).unwrap() } else { letter };
                    if letter == '\0' || seen.contains_key(&letter) {
                        continue;
                    }
                    let (gx, gy) = (px + c * cw, py + r * ch);
                    let drawn = |x: usize| (0..ch).any(|y| self.image[((gy + y) * WIDTH + gx + x) * 4 + 3] > 0);
                    let wide = (0..cw).rev().find(|x| drawn(*x)).map_or(0, |x| x + 1);
                    let advance = if letter == ' ' { 4 } else { (wide as f64 * tall as f64 / ch as f64 + 0.5) as usize + 1 };
                    let mut g = (letter as u32).to_be_bytes().to_vec();
                    for v in [gx, gy] {
                        g.extend_from_slice(&(v as u16).to_be_bytes());
                    }
                    g.extend_from_slice(&[cw as u8, ch as u8, tall as u8, ascent as u8, advance as u8]);
                    seen.insert(letter, g);
                }
            }
        }
        for (letter, [x, y, w]) in &self.symbols {
            let [px, py, ..] = self.places["font/unifont"];
            let mut g = (*letter as u32).to_be_bytes().to_vec();
            for v in [px + x, py + y] {
                g.extend_from_slice(&(v as u16).to_be_bytes());
            }
            g.extend_from_slice(&[*w as u8, 16, 8, 7, (w / 2 + 1) as u8]);
            seen.entry(*letter).or_insert(g);
        }
        let mut all: Vec<(char, Vec<u8>)> = seen.into_iter().collect();
        all.sort();
        pack.extend_from_slice(&(all.len() as u32).to_be_bytes());
        for (_, g) in &all {
            pack.extend_from_slice(g);
        }
        println!("{} letters", all.len());
    }
}

/// Images that repeat (clouds, rain) or fill the screen, by name: width, height; the pixels follow
/// the pack's other images in this order.
pub fn images(assets: &Path, pack: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let t = assets.join("textures");
    let mut list: Vec<(String, PathBuf, usize)> = [
        ("clouds", "environment/clouds"),
        ("glint_item", "misc/enchanted_glint_item"),
        ("glint_armor", "misc/enchanted_glint_armor"),
        ("rain", "environment/rain"),
        ("snow", "environment/snow"),
        ("end_sky", "environment/end_sky"),
        ("end_portal", "entity/end_portal/end_portal"),
        ("menu", "gui/menu_background"),
        ("menu_world", "gui/inworld_menu_background"),
        ("list", "gui/menu_list_background"),
        ("glint", "misc/enchanted_glint_item"),
        ("underwater", "misc/underwater"),
        ("frost", "misc/powder_snow_outline"),
        ("pumpkin", "misc/pumpkinblur"),
        ("scope", "misc/spyglass_scope"),
        ("border", "misc/forcefield"),
    ]
    .iter()
    .map(|(n, p)| (n.to_string(), t.join(format!("{p}.png")), 1))
    .collect();
    for i in 0..6 {
        list.push((format!("panorama{i}"), t.join(format!("gui/title/background/panorama_{i}.png")), 2));
    }
    let mut out = Vec::new();
    let mut table = Vec::new();
    for (name, path, shrink) in list {
        let Some((px, w)) = read_rgba(&path) else {
            println!("no picture {}", path.display());
            continue;
        };
        let h = px.len() / 4 / w;
        let (sw, sh) = (w / shrink, h / shrink);
        let small: Vec<u8> = (0..sw * sh * 4)
            .map(|i| {
                let (x, y, c) = (i / 4 % sw, i / 4 / sw, i % 4);
                let sum: u32 = (0..shrink * shrink).map(|k| u32::from(px[((y * shrink + k / shrink) * w + x * shrink + k % shrink) * 4 + c])).sum();
                (sum / (shrink * shrink) as u32) as u8
            })
            .collect();
        table.push((name, sw, sh));
        out.push(small);
    }
    pack.extend_from_slice(&(table.len() as u32).to_be_bytes());
    for (name, w, h) in table {
        put_name(pack, &name);
        for v in [w, h] {
            pack.extend_from_slice(&(v as u32).to_be_bytes());
        }
    }
    out
}
