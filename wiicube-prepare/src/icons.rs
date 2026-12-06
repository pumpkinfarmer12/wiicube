//! Item icons for the inventory, drawn on the Mac into 32×32 cells: flat items from their layer
//! textures, blocks from their model in the inventory's three-quarter view, as the game shows them.

use serde_json::Value;

use crate::entities;
use crate::fixtures::{self, M, Piece};
use crate::models::{self, Gui, Model, Models, Quad, rotate};
use crate::{SIZE, Textures};

pub const CELL: usize = 32;
/// Samples per pixel side, for smooth block edges.
const SUPER: usize = 4;
pub type Icon = Vec<u8>;

/// An item definition's plain look: the models it has when nothing special is going on, and how
/// each is moved. `slot`: in the inventory, where some have another than in a hand.
fn plain(m: &Value, slot: bool, at: M, out: &mut Vec<(Value, M)>) {
    let at = at.then(M::of(m.get("transformation")));
    match m.get("type").and_then(Value::as_str).unwrap_or("") {
        "minecraft:model" | "minecraft:special" => out.push((m.clone(), at)),
        "minecraft:composite" => {
            for c in m.get("models").and_then(Value::as_array).into_iter().flatten() {
                plain(c, slot, at, out);
            }
        }
        "minecraft:condition" => {
            if let Some(m) = m.get("on_false") {
                plain(m, slot, at, out);
            }
        }
        _ => {
            let shown = m["cases"].as_array().into_iter().flatten().find(|c| slot && c["when"].as_array().is_some_and(|w| w.iter().any(|w| w == "gui")));
            let first = |k: &str| m.get(k)?.as_array()?.first()?.get("model").cloned();
            if let Some(m) = shown.and_then(|c| c.get("model").cloned()).or_else(|| m.get("fallback").cloned()).or_else(|| first("entries")).or_else(|| first("cases")) {
                plain(&m, slot, at, out);
            }
        }
    }
}

fn tint(t: Option<&Value>) -> [f64; 3] {
    let Some(t) = t else { return [1.0; 3] };
    let n = t.get("value").or_else(|| t.get("default")).and_then(Value::as_i64);
    let n = match (n, t.get("type").and_then(Value::as_str)) {
        (Some(n), _) => n as u32,
        (None, Some("minecraft:grass")) => 0x7C_BD6B,
        _ => return [1.0; 3],
    };
    [16, 8, 0].map(|s| f64::from((n >> s) & 255) / 255.0)
}

/// What an item looks like in a hand or on the ground: as its flat picture, a pixel thick, or as a
/// block's sides.
pub struct Held {
    pub flat: bool,
    /// Which of the picture's 16 × 16 pixels are there, a bit each, for the flat ones' edges.
    pub mask: [u16; 16],
    pub quads: Vec<(Quad, [u8; 3])>,
    /// What the game's code draws instead, and where in the block.
    pub special: Vec<Piece>,
    pub place: M,
    /// Turn, move (sixteenths) and stretch: in the player's own view, in others' hands, lying about,
    /// and the first two for the left hand.
    pub poses: [[f32; 9]; 5],
}

/// A picture item's pose where its model says nothing.
fn pose(model: &Model, name: &str) -> [f32; 9] {
    let p = model.display.get(name);
    let three = |k: &str, or: f64| -> [f64; 3] { models::vec3(p.and_then(|p| p.get(k))).unwrap_or([or; 3]) };
    let (r, t, s) = (three("rotation", 0.0), three("translation", 0.0), three("scale", 1.0));
    [r[0], r[1], r[2], t[0], t[1], t[2], s[0], s[1], s[2]].map(|v| v as f32)
}

/// `textures`: the world's, as these are drawn with them.
pub fn held(definition: &Value, icon: &Icon, fallback: &[[f64; 6]], models: &mut Models, textures: &mut Textures) -> Held {
    let mut parts = Vec::new();
    if let Some(m) = definition.get("model") {
        plain(m, false, M::HERE, &mut parts);
    }
    let mut out = Held { flat: true, mask: [0; 16], quads: Vec::new(), special: Vec::new(), place: M::HERE, poses: [[0.0; 9]; 5] };
    for (y, row) in out.mask.iter_mut().enumerate() {
        for x in 0..16 {
            *row |= u16::from(icon[(y * 2 * CELL + x * 2) * 4 + 3] > 25) << x;
        }
    }
    for (i, (part, at)) in parts.iter().enumerate() {
        let Some(id) = part.get("model").and_then(Value::as_str).or_else(|| part.get("base").and_then(Value::as_str)) else { continue };
        let model = models.resolve(id);
        if i == 0 {
            let [own, hand, ground] = ["firstperson_righthand", "thirdperson_righthand", "ground"].map(|n| pose(&model, n));
            // The left hand's is the right's unless the model says; both are then mirrored.
            let left = |n: &str, or: [f32; 9]| {
                let p = if model.display.contains_key(n) { pose(&model, n) } else { or };
                [p[0], -p[1], -p[2], -p[3], p[4], p[5], p[6], p[7], p[8]]
            };
            out.poses = [own, hand, ground, left("firstperson_lefthand", own), left("thirdperson_lefthand", hand)];
        }
        if model.generated && model.elements.is_empty() {
            continue;
        }
        let tints = part.get("tints").and_then(Value::as_array);
        let pieces = part.get("model").map(fixtures::special).unwrap_or_default();
        if !pieces.is_empty() {
            (out.flat, out.special, out.place) = (false, pieces, *at);
            return out;
        }
        let quads: Vec<Quad> = if !model.elements.is_empty() {
            moved(models::bake(&model, [0.0; 3], false, textures), at)
        } else {
            let tex = model.texture("#particle").or_else(|| model.texture("#all")).unwrap_or_else(|| "missing".into());
            fallback.iter().flat_map(|b| models::plain_box([b[0], b[1], b[2]], [b[3], b[4], b[5]], &tex, textures)).collect()
        };
        out.flat = false;
        for q in quads {
            let c = if q.tinted { tint(tints.and_then(|t| t.first())) } else { [1.0; 3] };
            out.quads.push((q, c.map(|v| (v * 255.0) as u8)));
        }
    }
    out
}

fn moved(mut quads: Vec<Quad>, at: &M) -> Vec<Quad> {
    if *at != M::HERE {
        for p in quads.iter_mut().flat_map(|q| &mut q.pos) {
            *p = at.point(p.map(|v| v / 16.0)).map(|v| v * 16.0);
        }
    }
    quads
}

/// `fallback`: the block's outline boxes, for blocks drawn by the game's code that nothing is known of.
pub fn icon(definition: &Value, fallback: &[[f64; 6]], shapes: &Value, models: &mut Models, textures: &mut Textures) -> Icon {
    let n = CELL * SUPER;
    let (mut color, mut depth) = (vec![[0f64; 4]; n * n], vec![f64::NEG_INFINITY; n * n]);
    let mut parts = Vec::new();
    if let Some(m) = definition.get("model") {
        plain(m, true, M::HERE, &mut parts);
    }
    let mut flat: Option<Icon> = None;
    for (part, at) in &parts {
        let Some(id) = part.get("model").and_then(Value::as_str).or_else(|| part.get("base").and_then(Value::as_str)) else { continue };
        let model = models.resolve(id);
        let tints = part.get("tints").and_then(Value::as_array);
        let tint_at = |i: usize| tint(tints.and_then(|t| t.get(i)));
        if model.generated && model.elements.is_empty() {
            let out = flat.get_or_insert_with(|| vec![0; CELL * CELL * 4]);
            for i in 0..8 {
                let Some(t) = model.texture(&format!("#layer{i}")) else { break };
                let c = tint_at(i);
                // Some are drawn finer.
                let (px, w) = match textures.large(&t) {
                    Some((px, w)) if w == CELL => (px, w),
                    _ => match textures.load(&t) {
                        Some(px) => (px.to_vec(), SIZE),
                        None => continue,
                    },
                };
                for (k, o) in out.chunks_exact_mut(4).enumerate() {
                    let (x, y) = (k % CELL * w / CELL, k / CELL * w / CELL);
                    let p = &px[(y * w + x) * 4..][..4];
                    if p[3] > 0 {
                        for j in 0..3 {
                            o[j] = (f64::from(p[j]) * c[j]) as u8;
                        }
                        o[3] = o[3].max(p[3]);
                    }
                }
            }
            continue;
        }
        let gui = model.gui.unwrap_or(Gui { rotation: [30.0, 225.0, 0.0], translation: [0.0; 3], scale: [0.625; 3] });
        // Model space to the slot: about the block's centre, z then y then x, then scaled.
        let turned = |p: [f64; 3]| {
            let mut p: [f64; 3] = std::array::from_fn(|i| p[i] * gui.scale[i]);
            for axis in [2, 1, 0] {
                p = rotate(p, axis, gui.rotation[axis], [0.0; 3]);
            }
            p
        };
        let shown = |p: [f64; 3]| {
            let p = turned(p.map(|v| v - 8.0));
            let p: [f64; 3] = std::array::from_fn(|i| p[i] + 8.0 + gui.translation[i]);
            [p[0] / 16.0 * n as f64, (1.0 - p[1] / 16.0) * n as f64, p[2]]
        };
        let pieces = part.get("model").map(fixtures::special).unwrap_or_default();
        for (layer, texture, dye) in &pieces {
            let Some((px, w)) = crate::read_rgba(&textures.root().join(format!("textures/{texture}.png"))) else { continue };
            let h = px.len() / 4 / w;
            for s in entities::sides(shapes, layer) {
                let pos = s.pos.map(|p| at.point(p.map(|v| v / 16.0)).map(|v| v * 16.0));
                let (a, b): ([f64; 3], [f64; 3]) = (std::array::from_fn(|i| pos[2][i] - pos[0][i]), std::array::from_fn(|i| pos[3][i] - pos[1][i]));
                let (a, b) = (turned(a), turned(b));
                let mut out = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                let long = out.iter().map(|v| v * v).sum::<f64>().sqrt().max(1.0e-9) * if out[2] < 0.0 { -1.0 } else { 1.0 };
                out = out.map(|v| v / long);
                let shade = 0.5 + 0.5 * (out[1] * 0.55 - out[0] * 0.2 + out[2] * 0.85).clamp(0.0, 1.0);
                let c = dye.map(|v| f64::from(v) / 255.0 * shade);
                let (pos, uv) = (pos.map(shown), s.uv.map(|t| [t[0] * w as f64, t[1] * h as f64]));
                for t in [[0, 1, 2], [0, 2, 3], [2, 1, 0], [3, 2, 0]] {
                    triangle(t.map(|i| pos[i]), t.map(|i| uv[i]), c, (&px, w, h), n, &mut color, &mut depth);
                }
            }
        }
        if !pieces.is_empty() {
            continue;
        }
        let quads: Vec<Quad> = if model.elements.is_empty() {
            let tex = model.texture("#particle").or_else(|| model.texture("#all")).unwrap_or_else(|| "missing".into());
            fallback.iter().flat_map(|b| models::plain_box([b[0], b[1], b[2]], [b[3], b[4], b[5]], &tex, textures)).collect()
        } else {
            moved(models::bake(&model, [0.0; 3], false, textures), at)
        };
        for q in &quads {
            let pos = q.pos.map(shown);
            let shade = [1.0, 0.5, 0.6, 0.6, 0.8, 0.8][q.dir as usize];
            let c = if q.tinted { tint_at(0) } else { [1.0; 3] }.map(|v| v * shade);
            let px = textures.layers[q.layer as usize];
            for t in [[0, 1, 2], [0, 2, 3]] {
                triangle(t.map(|i| pos[i]), t.map(|i| q.uv[i]), c, (&px, SIZE, SIZE), n, &mut color, &mut depth);
            }
        }
    }
    if let Some(f) = flat {
        return f;
    }
    let mut out = vec![0u8; CELL * CELL * 4];
    for (k, o) in out.chunks_exact_mut(4).enumerate() {
        let (mut sum, mut alpha) = ([0.0; 3], 0.0);
        for y in 0..SUPER {
            for x in 0..SUPER {
                let c = color[(k / CELL * SUPER + y) * n + k % CELL * SUPER + x];
                alpha += c[3];
                for j in 0..3 {
                    sum[j] += c[j] * c[3];
                }
            }
        }
        if alpha > 0.0 {
            for j in 0..3 {
                o[j] = (sum[j] / alpha).round() as u8;
            }
            o[3] = (alpha / (SUPER * SUPER) as f64 * 255.0).round() as u8;
        }
    }
    out
}

/// One textured triangle, nearest to the viewer (largest z) on top; back faces are skipped.
fn triangle(p: [[f64; 3]; 3], uv: [[f64; 2]; 3], tint: [f64; 3], (px, w, h): (&[u8], usize, usize), n: usize, color: &mut [[f64; 4]], depth: &mut [f64]) {
    let edge = |a: [f64; 3], b: [f64; 3], x: f64, y: f64| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    let area = edge(p[0], p[1], p[2][0], p[2][1]);
    // Counter-clockwise in the model is clockwise here: the screen's y points down.
    if area > -1.0e-9 {
        return;
    }
    let bound = |i: usize, f: fn(f64, f64) -> f64| f(f(p[0][i], p[1][i]), p[2][i]).clamp(0.0, n as f64);
    for y in bound(1, f64::min) as usize..(bound(1, f64::max).ceil() as usize).min(n) {
        for x in bound(0, f64::min) as usize..(bound(0, f64::max).ceil() as usize).min(n) {
            let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
            let part = [edge(p[1], p[2], cx, cy) / area, edge(p[2], p[0], cx, cy) / area, edge(p[0], p[1], cx, cy) / area];
            if part.iter().any(|w| *w < 0.0) {
                continue;
            }
            let at = |f: &dyn Fn(usize) -> f64| (0..3).map(|i| part[i] * f(i)).sum::<f64>();
            let z = at(&|i| p[i][2]);
            let k = y * n + x;
            let texel = |v: f64, n: usize| (v.max(0.0) as usize).min(n - 1);
            let t = &px[(texel(at(&|i| uv[i][1]), h) * w + texel(at(&|i| uv[i][0]), w)) * 4..][..4];
            // Later layers of one model sit on the same plane (the grass block's side).
            if t[3] < 26 || z < depth[k] - 1.0e-6 {
                continue;
            }
            let (a, under) = (f64::from(t[3]) / 255.0, color[k]);
            for j in 0..3 {
                color[k][j] = f64::from(t[j]) * tint[j] * a + under[j] * (1.0 - a);
            }
            color[k][3] = a + under[3] * (1.0 - a);
            depth[k] = z;
        }
    }
}
