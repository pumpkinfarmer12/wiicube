//! Block and item models baked into quads, as vanilla's FaceBakery and blockstate files have them:
//! every element, element rotations, variant rotations (with uvlock), and multipart blocks.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::{DIRS, Textures, read_json, strip};

const VECS: [[f64; 3]; 6] = [[0., 1., 0.], [0., -1., 0.], [1., 0., 0.], [-1., 0., 0.], [0., 0., 1.], [0., 0., -1.]];

/// Four corners, counter-clockwise seen from the front, in sixteenths of a block.
#[derive(Clone, Debug, PartialEq)]
pub struct Quad {
    pub pos: [[f64; 3]; 4],
    /// Texels, 0..16.
    pub uv: [[f64; 2]; 4],
    pub layer: u16,
    pub tinted: bool,
    pub translucent: bool,
    /// The direction it is shaded as (an index into DIRS).
    pub dir: u8,
    /// The neighbour that hides it when solid.
    pub cull: Option<u8>,
    /// Its model says "ambientocclusion": false: lit flat, without darkened corners.
    pub flat: bool,
}

/// How a model sits in an inventory slot.
#[derive(Clone, Copy, Debug)]
pub struct Gui {
    pub rotation: [f64; 3],
    pub translation: [f64; 3],
    pub scale: [f64; 3],
}

/// A model with its parents folded in: textures (the child's win), elements and GUI transform (the
/// nearest), and whether it is a flat item made of its layer textures.
#[derive(Clone, Default)]
pub struct Model {
    pub textures: HashMap<String, String>,
    pub elements: Vec<Value>,
    pub gui: Option<Gui>,
    /// How it is held and lies about, by name; the child's say wins.
    pub display: Map<String, Value>,
    pub generated: bool,
    /// "ambientocclusion", the child's say winning.
    pub ao: Option<bool>,
}

pub struct Models {
    pub root: PathBuf,
    pub cache: HashMap<String, Option<Value>>,
}

pub fn vec3(v: Option<&Value>) -> Option<[f64; 3]> {
    let a = v?.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

impl Models {
    fn get(&mut self, id: &str) -> Option<Value> {
        let id = strip(id).to_string();
        let root = &self.root;
        self.cache.entry(id.clone()).or_insert_with(|| read_json(&root.join("models").join(format!("{id}.json")))).clone()
    }

    pub fn resolve(&mut self, id: &str) -> Model {
        let mut model = Model::default();
        let mut next = Some(id.to_string());
        for _ in 0..16 {
            let Some(id) = next.take() else { break };
            model.generated |= strip(&id) == "builtin/generated";
            let Some(m) = self.get(&id) else { break };
            if model.ao.is_none() {
                model.ao = m.get("ambientocclusion").and_then(Value::as_bool);
            }
            if let Some(t) = m.get("textures").and_then(Value::as_object) {
                for (k, v) in t {
                    // A name, or (26.x) an object with the name in `sprite`.
                    if let Some(v) = v.as_str().or_else(|| v.get("sprite")?.as_str()) {
                        model.textures.entry(k.clone()).or_insert_with(|| v.to_string());
                    }
                }
            }
            if model.elements.is_empty()
                && let Some(e) = m.get("elements").and_then(Value::as_array)
            {
                model.elements = e.clone();
            }
            for (k, v) in m.get("display").and_then(Value::as_object).into_iter().flatten() {
                model.display.entry(k.clone()).or_insert_with(|| v.clone());
            }
            if model.gui.is_none()
                && let Some(g) = m.get("display").and_then(|d| d.get("gui"))
            {
                model.gui = Some(Gui {
                    rotation: vec3(g.get("rotation")).unwrap_or([0.0; 3]),
                    translation: vec3(g.get("translation")).unwrap_or([0.0; 3]),
                    scale: vec3(g.get("scale")).unwrap_or([1.0; 3]),
                });
            }
            next = m.get("parent").and_then(Value::as_str).map(str::to_string);
        }
        model
    }
}

impl Model {
    pub fn texture(&self, reference: &str) -> Option<String> {
        let mut v = reference.to_string();
        for _ in 0..8 {
            match v.strip_prefix('#') {
                Some(r) => v = self.textures.get(r)?.clone(),
                None => return Some(v),
            }
        }
        None
    }
}

/// `p` turned by `degrees` about an axis (right-handed) through `origin`.
pub fn rotate(p: [f64; 3], axis: usize, degrees: f64, origin: [f64; 3]) -> [f64; 3] {
    let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
    // Exact for quarter turns, so culled faces stay on the block's sides.
    let (s, c) = match degrees.rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        d => d.to_radians().sin_cos(),
    };
    let (u, v) = (p[a] - origin[a], p[b] - origin[b]);
    let mut out = p;
    out[a] = origin[a] + u * c - v * s;
    out[b] = origin[b] + u * s + v * c;
    out
}

/// The direction a vector points most along.
fn nearest(v: [f64; 3]) -> u8 {
    (0..6).max_by(|&a, &b| dot(v, VECS[a]).total_cmp(&dot(v, VECS[b]))).unwrap() as u8
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normal(p: &[[f64; 3]; 4]) -> [f64; 3] {
    let (u, v): ([f64; 3], [f64; 3]) = (std::array::from_fn(|i| p[2][i] - p[0][i]), std::array::from_fn(|i| p[3][i] - p[1][i]));
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

/// Where a point of a face looking along `dir` is on the texture when it isn't turned with the
/// block (uvlock), and the default UVs of FaceBakery.
fn project(dir: usize, p: [f64; 3]) -> [f64; 2] {
    match dir {
        0 => [p[0], p[2]],
        1 => [p[0], 16.0 - p[2]],
        2 => [16.0 - p[2], 16.0 - p[1]],
        3 => [p[2], 16.0 - p[1]],
        4 => [p[0], 16.0 - p[1]],
        _ => [16.0 - p[0], 16.0 - p[1]],
    }
}

/// A box face's corners: bottom-left, bottom-right, top-right, top-left of its texture.
fn corners(lo: [f64; 3], hi: [f64; 3], dir: usize) -> [[f64; 3]; 4] {
    let ([x0, y0, z0], [x1, y1, z1]) = (lo, hi);
    match dir {
        0 => [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]],
        1 => [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
        2 => [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]],
        3 => [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
        4 => [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
        _ => [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
    }
}

/// A plain box with one texture on every side (blocks whose model is drawn by the game's code).
pub fn plain_box(lo: [f64; 3], hi: [f64; 3], texture: &str, textures: &mut Textures) -> Vec<Quad> {
    let layer = textures.layer(texture);
    (0..6)
        .map(|d| {
            let pos = corners(lo, hi, d);
            Quad { pos, uv: pos.map(|p| project(d, p)), layer, tinted: false, translucent: false, dir: d as u8, cull: None, flat: false }
        })
        .collect()
}

/// A model's quads, turned as a blockstate variant says (degrees, x then y then z).
pub fn bake(model: &Model, turn: [f64; 3], uvlock: bool, textures: &mut Textures) -> Vec<Quad> {
    let mut out = Vec::new();
    let centre = [8.0; 3];
    for e in &model.elements {
        let (Some(from), Some(to)) = (vec3(e.get("from")), vec3(e.get("to"))) else { continue };
        let Some(faces) = e.get("faces").and_then(Value::as_object) else { continue };
        for (d, name) in DIRS.iter().enumerate() {
            let Some(face) = faces.get(*name) else { continue };
            let Some(tex) = face.get("texture").and_then(Value::as_str).and_then(|t| model.texture(t)) else { continue };
            // One with more than 16 texels a side takes several layers.
            let large = textures.large(&tex);
            let layer = if large.is_some() { 0 } else { textures.layer(&tex) };
            let mut pos = corners(from, to, d);
            let uv = match face.get("uv").and_then(Value::as_array) {
                Some(a) if a.len() == 4 => {
                    let [u0, v0, u1, v1] = std::array::from_fn(|i| a[i].as_f64().unwrap_or(0.0));
                    [[u0, v1], [u1, v1], [u1, v0], [u0, v0]]
                }
                _ => pos.map(|p| project(d, p)),
            };
            let quarter = (face.get("rotation").and_then(Value::as_i64).unwrap_or(0) / 90) as usize & 3;
            let mut uv: [[f64; 2]; 4] = std::array::from_fn(|k| uv[(k + quarter) % 4]);
            if let Some(r) = e.get("rotation") {
                let origin = vec3(r.get("origin")).unwrap_or(centre);
                if let (Some(axis), Some(angle)) = (r.get("axis").and_then(Value::as_str), r.get("angle").and_then(Value::as_f64)) {
                    let axis = ["x", "y", "z"].iter().position(|a| *a == axis).unwrap_or(0);
                    // Rescaled, a turned plane still reaches the block's sides.
                    let scale = if r.get("rescale").and_then(Value::as_bool) == Some(true) { 1.0 / angle.to_radians().cos().abs() } else { 1.0 };
                    for p in &mut pos {
                        *p = rotate(*p, axis, angle, origin);
                        for a in 0..3 {
                            if a != axis {
                                p[a] = origin[a] + (p[a] - origin[a]) * scale;
                            }
                        }
                    }
                } else {
                    for (axis, k) in ["x", "y", "z"].iter().enumerate() {
                        let angle = r.get(*k).and_then(Value::as_f64).unwrap_or(0.0);
                        pos = pos.map(|p| rotate(p, axis, angle, origin));
                    }
                }
            }
            // BlockModelRotation: a variant's angles turn the other way round from the axes.
            for (axis, degrees) in turn.iter().enumerate() {
                pos = pos.map(|p| rotate(p, axis, -degrees, centre));
            }
            let dir = nearest(normal(&pos));
            if uvlock {
                uv = pos.map(|p| project(dir as usize, p));
            }
            let turned = |name: &str| {
                let d = DIRS.iter().position(|n| *n == name)?;
                let v = turn.iter().enumerate().fold(VECS[d], |v, (axis, degrees)| rotate(v, axis, -degrees, [0.0; 3]));
                Some(nearest(v))
            };
            let cull = face.get("cullface").and_then(Value::as_str).map(|c| if c == "bottom" { "down" } else { c }).and_then(turned);
            let shade = e.get("shade_direction_override").and_then(Value::as_str).and_then(|n| DIRS.iter().position(|d| *d == n));
            let q = Quad {
                pos,
                uv,
                layer,
                tinted: face.get("tintindex").is_some_and(|t| t.as_i64() != Some(-1)),
                translucent: textures.translucent[layer as usize],
                dir: shade.map_or(dir, |d| d as u8),
                cull,
                flat: model.ao == Some(false),
            };
            match large {
                Some((px, w)) => cut(&q, &tex, &px, w, textures, &mut out),
                None => out.push(q),
            }
        }
    }
    out
}

/// A side with a texture `w` texels wide, cut where its lots of 16 meet.
fn cut(q: &Quad, name: &str, px: &[u8], w: usize, textures: &mut Textures, out: &mut Vec<Quad>) {
    let k = w as f64 / 16.0;
    let uv = q.uv.map(|t| t.map(|v| v * k));
    let end = |i: usize, f: fn(f64, f64) -> f64, from: f64| uv.iter().map(|t| t[i]).fold(from, f);
    let (lo, hi) = ([end(0, f64::min, f64::MAX), end(1, f64::min, f64::MAX)], [end(0, f64::max, 0.0), end(1, f64::max, 0.0)]);
    // Where a texel is: the corners are the ends of both ways.
    let corner = |u: bool, v: bool| q.pos[uv.iter().position(|t| (t[0] > (lo[0] + hi[0]) / 2.0) == u && (t[1] > (lo[1] + hi[1]) / 2.0) == v).unwrap_or(0)];
    let (o, a, b) = (corner(false, false), corner(true, false), corner(false, true));
    let place = |t: [f64; 2]| -> [f64; 3] {
        let (s, t) = ((t[0] - lo[0]) / (hi[0] - lo[0]).max(1.0e-9), (t[1] - lo[1]) / (hi[1] - lo[1]).max(1.0e-9));
        std::array::from_fn(|i| o[i] + (a[i] - o[i]) * s + (b[i] - o[i]) * t)
    };
    let lots = |i: usize| (lo[i] / 16.0 + 1.0e-6) as usize..(hi[i] / 16.0 - 1.0e-6).ceil() as usize;
    for y in lots(1) {
        for x in lots(0) {
            let layer = textures.piece(&format!("{name}@{x},{y}"), |i, j| px[((y * 16 + j) * w + x * 16 + i) * 4..][..4].try_into().unwrap());
            let at = [x as f64 * 16.0, y as f64 * 16.0];
            let part = uv.map(|t| -> [f64; 2] { std::array::from_fn(|i| t[i].clamp(at[i], at[i] + 16.0)) });
            out.push(Quad { pos: part.map(place), uv: part.map(|t| std::array::from_fn(|i| t[i] - at[i])), layer, ..q.clone() });
        }
    }
}

/// A model a blockstate picks: its id, turns and uvlock.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Pick {
    pub model: String,
    pub turn: [i32; 3],
    pub uvlock: bool,
}

/// Every model to choose from at random, as often as its weight says.
fn choices(v: &Value) -> Vec<Pick> {
    let Some(list) = v.as_array() else { return pick(v).into_iter().collect() };
    let weight = |v: &Value| v.get("weight").and_then(Value::as_u64).unwrap_or(1) as usize;
    list.iter().filter_map(|v| Some((pick(v)?, weight(v)))).flat_map(|(p, w)| std::iter::repeat_n(p, w)).take(64).collect()
}

fn pick(v: &Value) -> Option<Pick> {
    let v = if let Some(a) = v.as_array() { a.first()? } else { v };
    let angle = |k: &str| v.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
    Some(Pick {
        model: v.get("model")?.as_str()?.to_string(),
        turn: [angle("x"), angle("y"), angle("z")],
        uvlock: v.get("uvlock").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn holds(when: &Value, props: &Map<String, Value>) -> bool {
    let Some(w) = when.as_object() else { return true };
    w.iter().all(|(k, v)| match (k.as_str(), v.as_array()) {
        ("OR", Some(list)) => list.iter().any(|c| holds(c, props)),
        ("AND", Some(list)) => list.iter().all(|c| holds(c, props)),
        _ => {
            let want = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            let have = props.get(k).and_then(Value::as_str).unwrap_or("");
            match want.strip_prefix('!') {
                Some(not) => !not.split('|').any(|x| x == have),
                None => want.split('|').any(|x| x == have),
            }
        }
    })
}

/// The models one block state is made of, and whether they are alternatives, one of which is drawn.
pub fn picks(blockstate: &Value, props: &Map<String, Value>) -> (Vec<Pick>, bool) {
    if let Some(variants) = blockstate.get("variants").and_then(Value::as_object) {
        let matches = |key: &str| {
            key.is_empty() || key.split(',').all(|c| c.split_once('=').is_some_and(|(k, v)| props.get(k).and_then(Value::as_str) == Some(v)))
        };
        let list = variants.iter().find(|(k, _)| matches(k)).map(|(_, v)| choices(v)).unwrap_or_default();
        return (list, true);
    }
    let Some(parts) = blockstate.get("multipart").and_then(Value::as_array) else { return (Vec::new(), false) };
    (parts.iter().filter(|p| p.get("when").is_none_or(|w| holds(w, props))).filter_map(|p| pick(p.get("apply")?)).collect(), false)
}
