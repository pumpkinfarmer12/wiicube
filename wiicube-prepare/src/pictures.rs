//! Items whose picture depends on the one in hand: what colour a potion or a dyed coat is, which trim
//! armour has, where a compass points. For each, the pictures it is put together from, by name in the
//! interface's image; the app does the rest.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::entities;
use crate::fixtures;
use crate::models::{Gui, Models, rotate};
use crate::{put_name, read_rgba, strip};

/// The pictures the recipes name.
#[derive(Default)]
pub struct Pictures(pub BTreeSet<String>);

/// The textures of a flat model, the lowest first.
fn layers(model: &str, models: &mut Models) -> Vec<String> {
    let m = models.resolve(model);
    (0..8).map_while(|i| m.texture(&format!("#layer{i}"))).map(|t| strip(&t).to_string()).collect()
}

fn model(m: &Value) -> Option<&str> {
    m.get("model")?.as_str()
}

/// A dial's entries, wherever they are.
fn dial(m: &Value) -> Option<(&Value, u8)> {
    let kind = match m["property"].as_str().map_or("", strip) {
        "compass" if m["target"] == "recovery" => 2,
        "compass" => 1,
        "time" => 3,
        "has_component" => return dial(&m["on_false"]),
        "context_dimension" => return dial(&m["cases"][0]["model"]),
        _ => return None,
    };
    Some((m, kind))
}

impl Pictures {
    fn named(&mut self, name: &str, out: &mut Vec<u8>) {
        self.0.insert(name.to_string());
        put_name(out, name);
    }

    /// An item's recipe: its layers with what dyes them and the dye when there is none, the layer each
    /// trim adds, the pictures of a dial, the picture when it is worn out, and where the sides of its
    /// model are that other pictures go on.
    pub fn recipe(&mut self, definition: &Value, sides: &[Side], models: &mut Models, out: &mut Vec<u8>) {
        let m = &definition["model"];
        // A bundle with something chosen in it: what is behind that and in front.
        for part in m["cases"][0]["model"]["on_true"]["models"].as_array().into_iter().flatten().filter_map(model) {
            self.0.extend(layers(part, models));
        }
        let plain = match m["property"].as_str().map_or("", strip) {
            "trim_material" => &m["fallback"],
            // Wolf armour has another layer once it is dyed.
            "has_component" if strip(m["component"].as_str().unwrap_or("")) == "dyed_color" => &m["on_true"],
            _ => m,
        };
        let tints = plain["tints"].as_array().cloned().unwrap_or_default();
        let list = model(plain).map(|n| layers(n, models)).unwrap_or_default();
        let dyed = tints.iter().any(|t| matches!(t["type"].as_str().map_or("", strip), "dye" | "potion" | "firework"));
        let trims = if strip(m["property"].as_str().unwrap_or("")) == "trim_material" { m["cases"].as_array().cloned().unwrap_or_default() } else { Vec::new() };
        let list = if dyed || !trims.is_empty() { list } else { Vec::new() };
        out.push(list.len() as u8);
        for (i, name) in list.iter().enumerate() {
            self.named(name, out);
            let t = tints.get(i).unwrap_or(&Value::Null);
            let kind = match t["type"].as_str().map_or("", strip) {
                "dye" => 1u8,
                "potion" => 2,
                "firework" => 3,
                _ => 0,
            };
            let c = t.get("default").or_else(|| t.get("value")).and_then(Value::as_i64).unwrap_or(-1) as u32;
            // No colour at all: the layer is there only when it is dyed.
            out.push(if c == 0 { kind | 128 } else { kind });
            out.extend_from_slice(&c.to_be_bytes()[1..]);
        }
        let trims: Vec<(String, String)> = trims.iter().filter_map(|c| Some((strip(c["when"].as_str()?).to_string(), layers(model(&c["model"])?, models).pop()?))).collect();
        out.push(trims.len() as u8);
        for (material, name) in &trims {
            put_name(out, material);
            self.named(name, out);
        }
        match dial(m) {
            Some((d, kind)) => {
                let entries = d["entries"].as_array().unwrap();
                out.extend_from_slice(&[kind, entries.len() as u8 - 1]);
                for e in &entries[..entries.len() - 1] {
                    let name = layers(model(&e["model"]).unwrap(), models).remove(0);
                    self.named(&name, out);
                }
            }
            None => out.push(0),
        }
        if strip(m["property"].as_str().unwrap_or("")) == "broken" {
            let name = layers(model(&m["on_true"]).unwrap(), models).remove(0);
            out.push(1);
            self.named(&name, out);
        } else {
            out.push(0);
        }
        out.push(sides.len() as u8);
        for s in sides {
            for v in s.pos.iter().flatten().chain(s.uv.iter().flatten()).chain([&s.shade]) {
                out.extend_from_slice(&(*v as f32).to_be_bytes());
            }
        }
    }

    /// The pictures themselves.
    pub fn read(&self, assets: &Path) -> Vec<(String, Vec<u8>, usize)> {
        let base = read_rgba(&assets.join("textures/palettes/trim_base.png")).map(|p| p.0).unwrap_or_default();
        self.0
            .iter()
            .filter_map(|name| {
                if let Some((px, w)) = read_rgba(&assets.join(format!("textures/{name}.png"))) {
                    return Some((name.clone(), px, w));
                }
                // PalettedPermutations: a grey picture in a material's colours.
                let (grey, material) = name.split_once("_trim_")?;
                let (mut px, w) = read_rgba(&assets.join(format!("textures/{grey}_trim.png")))?;
                let (colors, _) = read_rgba(&assets.join(format!("textures/palettes/trim/{material}.png")))?;
                for p in px.chunks_exact_mut(4).filter(|p| p[3] > 0) {
                    if let Some(i) = base.chunks_exact(4).position(|c| c[..3] == p[..3]) {
                        p[..3].copy_from_slice(&colors[i * 4..][..3]);
                    }
                }
                Some((name.clone(), px, w))
            })
            .collect()
    }
}

/// A side of a model as the inventory shows it: where its corners are in the slot's sixteenths, what
/// of its texture they show, how bright it is.
pub struct Side {
    pub pos: [[f64; 2]; 4],
    pub uv: [[f64; 2]; 4],
    pub shade: f64,
}

/// The sides one sees of an item's model that somebody's skin, or a banner's patterns, go on.
pub fn sides(definition: &Value, shapes: &Value, models: &mut Models) -> Vec<Side> {
    let mut part = &definition["model"];
    if part["property"].is_string() {
        part = &part["on_false"];
    }
    let special = &part["model"];
    let layer = match special["type"].as_str().map_or("", strip) {
        "player_head" => fixtures::special(special)[0].0,
        "banner" => "standing_banner#flag",
        "shield" => "shield#main",
        _ => return Vec::new(),
    };
    let Some(base) = part["base"].as_str() else { return Vec::new() };
    let at = fixtures::M::of(definition["model"].get("transformation")).then(if std::ptr::eq(part, &definition["model"]) { fixtures::M::HERE } else { fixtures::M::of(part.get("transformation")) });
    let gui = models.resolve(base).gui.unwrap_or(Gui { rotation: [30.0, 225.0, 0.0], translation: [0.0; 3], scale: [0.625; 3] });
    let turned = |p: [f64; 3]| {
        let mut p: [f64; 3] = std::array::from_fn(|i| p[i] * gui.scale[i]);
        for axis in [2, 1, 0] {
            p = rotate(p, axis, gui.rotation[axis], [0.0; 3]);
        }
        p
    };
    let mut all = Vec::new();
    for s in entities::sides(shapes, layer) {
        let pos = s.pos.map(|p| turned(at.point(p.map(|v| v / 16.0)).map(|v| v * 16.0 - 8.0)));
        let (a, b): ([f64; 3], [f64; 3]) = (std::array::from_fn(|i| pos[2][i] - pos[0][i]), std::array::from_fn(|i| pos[3][i] - pos[1][i]));
        let way = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let long = way.iter().map(|v| v * v).sum::<f64>().sqrt().max(1.0e-9);
        all.push((pos, way.map(|v| v / long), s.uv));
    }
    // Outwards is away from the middle of it all.
    let middle = |list: &[[f64; 3]]| -> [f64; 3] { std::array::from_fn(|i| list.iter().map(|p| p[i]).sum::<f64>() / list.len().max(1) as f64) };
    let centre = middle(&all.iter().flat_map(|s| s.0).collect::<Vec<_>>());
    let mut out = Vec::new();
    for (pos, way, uv) in all {
        let at = middle(&pos);
        let away = if (0..3).map(|i| way[i] * (at[i] - centre[i])).sum::<f64>() < 0.0 { way.map(|v| -v) } else { way };
        if away[2] > 0.05 {
            out.push(Side {
                pos: pos.map(|p| [p[0] + 8.0 + gui.translation[0], 8.0 - p[1] - gui.translation[1]]),
                uv,
                shade: 0.5 + 0.5 * (away[1] * 0.55 - away[0] * 0.2 + away[2] * 0.85).clamp(0.0, 1.0),
            });
        }
    }
    if !layer.contains("head") {
        let size = |s: &Side| ((s.pos[2][0] - s.pos[0][0]) * (s.pos[3][1] - s.pos[1][1]) - (s.pos[3][0] - s.pos[1][0]) * (s.pos[2][1] - s.pos[0][1])).abs();
        out.sort_by(|a, b| size(b).total_cmp(&size(a)));
        out.truncate(1);
    }
    out
}
