//! Items and blocks as things in the world: in a hand, lying about, falling.

use crate::draw::{Draw, Img, Mode, Vertex};
use crate::glint;
use crate::math::Place;
use crate::mobs::{Paint, skin_at, still_turned};
use crate::pack::{Interface, Item, Models, Quad, Shape};
use crate::ui::letters;

/// Where an item is shown: which of its poses.
#[derive(Clone, Copy, PartialEq)]
pub enum Where {
    /// In the player's own view.
    Own,
    /// In somebody's hand.
    Hand,
    /// On the ground.
    Ground,
    /// The first two, on the left.
    OwnLeft,
    HandLeft,
    /// In a frame.
    Fixed,
    /// As it is made.
    Plain,
    /// A spyglass at the eye.
    Head,
}

/// Minecraft's two lamps over things (Lighting), and how bright a side that looks along `n` is.
pub fn lamps(n: [f32; 3]) -> f32 {
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1.0e-6);
    let lamp = |l: [f32; 3]| ((n[0] * l[0] + n[1] * l[1] + n[2] * l[2]) / length).max(0.0);
    (0.4 + 0.6 * (lamp([0.1617, 0.8085, -0.5659]) + lamp([-0.1617, 0.8085, 0.5659]))).min(1.0)
}

pub fn lit(light: [f32; 3], shade: f32) -> [u8; 4] {
    let c = light.map(|l| (l * shade).clamp(0.0, 1.0) * 255.0);
    [c[0] as u8, c[1] as u8, c[2] as u8, 255]
}

/// ItemTransform.apply, about the model's middle.
fn posed(p: &[f32; 9]) -> Place {
    Place::all(&[
        Place::moved(p[3] / 16.0, p[4] / 16.0, p[5] / 16.0),
        Place::turned(0, p[0]),
        Place::turned(1, p[1]),
        Place::turned(2, p[2]),
        Place::scaled(p[6], p[7], p[8]),
        Place::moved(-0.5, -0.5, -0.5),
    ])
}

/// Put to an item's number: it is enchanted.
pub const GLINT: i32 = 1 << 12;

/// Where the moving textures are: layers on from their own.
pub type Moving = [f32; crate::terrain::MOVING];

/// Draws an item at `place`. `turn` takes its directions to the world's, where the lamps are.
#[allow(clippy::too_many_arguments)]
pub fn item(draw: &mut Draw, items: &[Item], models: &Models, moving: &Moving, id: i32, at: Where, place: &Place, turn: &Place, light: [f32; 3]) {
    let look = crate::look::get(id);
    let (whole, id, shines) = (id, crate::look::item(id), id & GLINT != 0);
    let Some(item) = usize::try_from(id).ok().and_then(|i| items.get(i)) else { return };
    let flat_item = matches!(item.shape, Shape::Flat(_));
    let place = place.mul(&match at {
        Where::Fixed if flat_item => posed(&[0.0, 180.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0]),
        Where::Fixed => posed(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5]),
        Where::Plain => Place::moved(-0.5, -0.5, -0.5),
        Where::Head => posed(&[90.0, 0.0, 0.0, 0.0, 0.0, -16.0, 1.6, 1.6, 1.6]),
        _ => posed(&item.poses[at as usize]),
    });
    let mark = draw.mark();
    match &item.shape {
        Shape::Block(quads) => {
            block_sides(draw, quads.iter().map(|(q, t)| (q, *t)), models, moving, &place, turn, light);
        }
        Shape::Body(list, own) => {
            let place = place.mul(own);
            for (m, tint) in list {
                let light = std::array::from_fn(|i| light[i] * f32::from(tint[i]) / 255.0);
                let Some(body) = models.bodies.get(*m as usize) else { continue };
                let mut paint = Paint::lit(light);
                if *m == models.head
                    && let Some(skin) = look.as_ref().and_then(|l| l.skin)
                {
                    paint = paint.moved(skin_at(&models.wardrobe, 0), skin_at(&models.wardrobe, skin.number()));
                }
                still_turned(body, &place, turn, &paint, None, draw);
            }
            // A banner's patterns, and a shield's on its ground.
            if let Some(l) = look.as_ref().filter(|l| !l.patterns.is_empty() || l.dye.is_some()) {
                let shield = item.key.starts_with("shield");
                let ground = shield.then(|| [("shield_base", [255; 3]), ("base", l.dye.unwrap_or([255; 3]))]);
                if shield || item.key.ends_with("_banner") {
                    for (name, c) in ground.into_iter().flatten().chain(l.patterns.iter().map(|(n, c)| (n.trim_start_matches("minecraft:"), *c))) {
                        let Some(body) = models.patterns.get(name).and_then(|m| models.bodies.get(m[if shield { 2 } else { 0 }] as usize)) else { continue };
                        let light = std::array::from_fn(|i| light[i] * f32::from(c[i]) / 255.0);
                        still_turned(body, &place, turn, &Paint::lit(light), None, draw);
                    }
                }
            }
        }
        Shape::Flat(mask) => {
            flat(draw, mask, whole, &place, turn, light);
        }
    }
    if shines {
        draw.sheen(mark, if matches!(item.shape, Shape::Body(..)) { glint::ENTITY } else { glint::ITEM });
    }
}

/// How bright the sides of something at `place` are that look up, down, east, west, south and north.
fn shades(place: &Place, turn: &Place) -> [f32; 6] {
    const WAYS: [[f32; 3]; 3] = [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let mut out = [0.0; 6];
    for (i, w) in WAYS.iter().enumerate() {
        let n = turn.way(place.way(*w));
        (out[i * 2], out[i * 2 + 1]) = (lamps(n), lamps(n.map(|v| -v)));
    }
    out
}

/// Sides of a block's model, with their tints, at `place`.
#[allow(clippy::too_many_arguments)]
pub fn block_sides<'a>(draw: &mut Draw, quads: impl Iterator<Item = (&'a Quad, [u8; 3])>, models: &Models, moving: &Moving, place: &Place, turn: &Place, light: [f32; 3]) {
    let shades = shades(place, turn);
    for (q, tint) in quads {
        let l = shades[q.dir as usize % 6] / 255.0;
        let c = lit(std::array::from_fn(|i| light[i] * f32::from(tint[i])), l);
        let m = models.moving[q.layer as usize] as usize;
        let layer = q.layer.wrapping_add(moving.get(m).map_or(0, |m| *m as i16 as u16));
        let v = std::array::from_fn(|i| Vertex {
            pos: place.point(q.pos[i].map(|v| f32::from(v) * (1.0 / 128.0) - 1.0)),
            uv: q.uv[i].map(|t| u16::from(t) * 32),
            layer,
            spare: 0,
            color: c,
        });
        draw.quad(Img::Blocks, if q.translucent { Mode::Blend } else { Mode::Solid }, v);
    }
}

/// A picture a pixel thick (ItemModelGenerator): its front and back, and a side wherever a pixel ends.
/// `id` with its look; the mask has as many lines as the picture has texels.
/// One side of a flat item: corners in the item's space, texels, and which way it looks.
struct Side {
    corners: [[f32; 3]; 4],
    texels: [[f32; 2]; 4],
    way: u8,
}

/// Flat items' sides, by item, worked out the first time each is drawn: a sword has dozens, and a
/// crowd holds many.
static SIDES: std::sync::Mutex<Vec<Option<std::sync::Arc<(f32, Vec<Side>)>>>> = std::sync::Mutex::new(Vec::new());

/// ItemModelGenerator: the picture front and back, and a side along every run of pixel edges.
fn flat(draw: &mut Draw, mask: &[u16; 16], id: i32, place: &Place, turn: &Place, light: [f32; 3]) {
    let [u0, v0, wide] = crate::pictures::at(id);
    let item = crate::look::item(id);
    let shape = {
        let Ok(mut sides) = SIDES.lock() else { return };
        let i = usize::try_from(item).unwrap_or(0);
        if sides.len() <= i {
            sides.resize_with(i + 1, || None);
        }
        sides[i].get_or_insert_with(|| std::sync::Arc::new(extrude(mask, crate::pictures::fine(item)))).clone()
    };
    let (side_of, list) = (&shape.0, &shape.1);
    let texel = wide / side_of;
    let colors = shades(place, turn).map(|s| lit(light, s));
    for side in list {
        let c = colors[usize::from(side.way)];
        let v = std::array::from_fn(|i| Vertex::of(place.point(side.corners[i]), u0 + side.texels[i][0] * texel, v0 + side.texels[i][1] * texel, c));
        draw.quad(Img::Atlas, Mode::Solid, v);
    }
}

/// A flat item's sides, and how many texels a row of its picture has.
fn extrude(mask: &[u16; 16], fine: Option<&[u32; 32]>) -> (f32, Vec<Side>) {
    // Texels, and how much of the image each is.
    let n = if fine.is_some() { 32 } else { 16 };
    let side_of = n as f32;
    let (back, front) = (7.5 / 16.0, 8.5 / 16.0);
    let mut out = Vec::new();
    let mut side = |corners: [[f32; 3]; 4], texels: [[f32; 2]; 4], way: u8| out.push(Side { corners, texels, way });
    let (low, high) = (0.05, side_of - 0.05);
    let whole = [[low, high], [high, high], [high, low], [low, low]];
    side([[0.0, 0.0, front], [1.0, 0.0, front], [1.0, 1.0, front], [0.0, 1.0, front]], whole, 4);
    side([[0.0, 0.0, back], [1.0, 0.0, back], [1.0, 1.0, back], [0.0, 1.0, back]], whole, 5);
    let there = |x: i32, y: i32| (0..n).contains(&x) && (0..n).contains(&y) && fine.map_or_else(|| u32::from(mask[y as usize]), |f| f[y as usize]) >> x & 1 != 0;
    // Along each line between pixels, runs where one side has a pixel and the other doesn't.
    for line in 0..n {
        for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
            let mut k = 0;
            while k < n {
                let (x, y) = if dx == 0 { (k, line) } else { (line, k) };
                if !there(x, y) || there(x + dx, y + dy) {
                    k += 1;
                    continue;
                }
                let start = k;
                while k < n {
                    let (x, y) = if dx == 0 { (k, line) } else { (line, k) };
                    if !there(x, y) || there(x + dx, y + dy) {
                        break;
                    }
                    k += 1;
                }
                let (a, b, mid) = (start as f32, k as f32, line as f32 + 0.5);
                if dx == 0 {
                    let y = 1.0 - (line + i32::from(dy > 0)) as f32 / side_of;
                    let p = [[a / side_of, y, back], [b / side_of, y, back], [b / side_of, y, front], [a / side_of, y, front]];
                    side(p, [[a, mid], [b, mid], [b, mid], [a, mid]], u8::from(dy > 0));
                } else {
                    let x = (line + i32::from(dx > 0)) as f32 / side_of;
                    let p = [[x, 1.0 - a / side_of, back], [x, 1.0 - b / side_of, back], [x, 1.0 - b / side_of, front], [x, 1.0 - a / side_of, front]];
                    side(p, [[mid, a], [mid, b], [mid, b], [mid, a]], if dx > 0 { 2 } else { 3 });
                }
            }
        }
    }
    (side_of, out)
}

fn glyph(atlas: &Interface, c: char) -> Option<&crate::pack::Glyph> {
    atlas.glyphs.get(&c).or_else(|| atlas.glyphs.get(&'?'))
}

/// How wide a line is, in the font's pixels.
pub fn width(atlas: &Interface, text: &str) -> f32 {
    letters(text).filter_map(|(c, s)| Some(f32::from(glyph(atlas, c)?.advance) + f32::from(u8::from(s.bold)))).sum()
}

pub fn scaled(a: u8, b: u8) -> u8 {
    (u16::from(a) * u16::from(b) / 255) as u8
}

/// Text split at its line ends, and at spaces where it is wider than `most`.
pub fn wrap(atlas: &Interface, text: &str, most: f32) -> Vec<String> {
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        if width(atlas, paragraph) <= most {
            out.push(paragraph.to_string());
            continue;
        }
        let mut line = String::new();
        for word in paragraph.split_inclusive(' ') {
            if !line.is_empty() && width(atlas, &line) + width(atlas, word.trim_end()) > most {
                // The next line starts with the styles this one ended with.
                let codes = codes(&line);
                out.push(std::mem::replace(&mut line, codes));
            }
            line += word;
        }
        out.push(line);
    }
    out
}

/// The formatting in force at a line's end.
fn codes(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '§' {
            continue;
        }
        let Some(code) = chars.next() else { break };
        if code == '#' || code == 'r' || code.is_ascii_hexdigit() {
            out.clear();
        }
        out.extend(['§', code]);
        if code == '#' {
            out.extend(chars.by_ref().take(6));
        }
    }
    out
}

/// A plain rectangle of the world: left, top, right, bottom at `place`.
pub fn patch(draw: &mut Draw, atlas: &Interface, place: &Place, [x0, y0, x1, y1]: [f32; 4], color: [u8; 4], mode: Mode) {
    let Some(s) = atlas.sprites.get("white") else { return };
    let (u, v) = (f32::from(s.at[0]) + 2.0, f32::from(s.at[1]) + 2.0);
    let at = |x: f32, y: f32| Vertex::of(place.point([x, y, 0.0]), u, v, color);
    draw.quad(Img::Atlas, mode, [at(x0, y0), at(x0, y1), at(x1, y1), at(x1, y0)]);
}

/// A line of text in the world: pixels right and down at `place`, as the canvas draws it on the
/// screen. `own`: whether its parts may have colours of their own.
#[allow(clippy::too_many_arguments)]
pub fn words(draw: &mut Draw, atlas: &Interface, text: &str, place: &Place, x: f32, y: f32, color: [u8; 4], light: [u8; 3], own: bool, mode: Mode, age: f32) {
    let mut at = x;
    for (i, (c, s)) in letters(text).enumerate() {
        let c = if s.scrambled && c != ' ' { char::from(b'A' + ((age as u32 ^ (i as u32).wrapping_mul(0x9E37_79B9)).wrapping_mul(2_654_435_761) >> 16) as u8 % 26) } else { c };
        let Some(g) = glyph(atlas, c) else { continue };
        let rgb = s.color.filter(|_| own).unwrap_or([color[0], color[1], color[2]]);
        let ink = [scaled(rgb[0], light[0]), scaled(rgb[1], light[1]), scaled(rgb[2], light[2]), color[3]];
        let k = f32::from(g.tall) / f32::from(g.cell[1]);
        let (w, h, top) = (f32::from(g.cell[0]) * k, f32::from(g.tall), y + 7.0 - f32::from(g.ascent));
        if c != ' ' {
            let [u, v] = g.at.map(f32::from);
            let (gw, gh) = (f32::from(g.cell[0]), f32::from(g.cell[1]));
            for step in 0..=u8::from(s.bold) {
                let x = at + f32::from(step);
                let (over, under) = if s.italic { (1.0 - 0.25 * (top - y), 1.0 - 0.25 * (top - y + h)) } else { (0.0, 0.0) };
                let p = |x: f32, y: f32, u: f32, v: f32| Vertex::of(place.point([x, y, 0.0]), u, v, ink);
                draw.quad(Img::Atlas, mode, [p(x + over, top, u, v), p(x + under, top + h, u, v + gh), p(x + w + under, top + h, u + gw, v + gh), p(x + w + over, top, u + gw, v)]);
            }
        }
        let on = f32::from(g.advance) + f32::from(u8::from(s.bold));
        for (is, y) in [(s.struck, y + 3.5), (s.underlined, y + 8.0)] {
            if is {
                patch(draw, atlas, place, [at - 1.0, y, at + on, y + 1.0], ink, mode);
            }
        }
        at += on;
    }
}
