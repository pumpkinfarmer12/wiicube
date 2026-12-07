//! What single player's built-in server needs, in `world/` beside the packs: the generator's data
//! (`worldgen/`, `facts.json`), the block behaviours as a small snapshot (`behaviours.bin`; the
//! JSON they come from would take 600 MB to read on the console), and what the server says while
//! configuring (`config.bin`: its RegistryData and UpdateTags packets, each a big-endian length
//! then the body), the items' names by number (`items.txt`), what breaking each block drops
//! (`loot.txt`: a block's name, a tab, its loot table as one line of JSON, with the named tool
//! predicates and item tags written out), what food does (`foods.txt`), the recipes (`recipes.txt`)
//! and how long each fuel burns (`fuel.txt`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use horizon_protocol::packets::configuration::{self, RegistryData, RegistryEntry, RegistryTags, TagEntry, UpdateTags};
use serde_json::Value;

/// RegistryDataLoader.SYNCHRONIZED_REGISTRIES, in vanilla's order.
const SYNCHRONIZED: &[&str] = &[
    "minecraft:worldgen/biome",
    "minecraft:chat_type",
    "minecraft:trim_pattern",
    "minecraft:trim_material",
    "minecraft:wolf_variant",
    "minecraft:wolf_sound_variant",
    "minecraft:pig_variant",
    "minecraft:pig_sound_variant",
    "minecraft:frog_variant",
    "minecraft:cat_variant",
    "minecraft:cat_sound_variant",
    "minecraft:cow_sound_variant",
    "minecraft:cow_variant",
    "minecraft:chicken_sound_variant",
    "minecraft:chicken_variant",
    "minecraft:zombie_nautilus_variant",
    "minecraft:painting_variant",
    "minecraft:sulfur_cube_archetype",
    "minecraft:dimension_type",
    "minecraft:damage_type",
    "minecraft:banner_pattern",
    "minecraft:enchantment",
    "minecraft:jukebox_song",
    "minecraft:instrument",
    "minecraft:test_environment",
    "minecraft:test_instance",
    "minecraft:dialog",
    "minecraft:world_clock",
    "minecraft:timeline",
    "minecraft:decorated_pot_pattern",
    "minecraft:block_transformer",
    "minecraft:worldgen/block_state_provider",
];

pub fn make(resources: &Path, out: &Path) {
    let _ = fs::remove_dir_all(out);
    fs::create_dir_all(out).expect("make the world folder");
    copy(&resources.join("worldgen"), &out.join("worldgen"));
    fs::copy(resources.join("facts.json"), out.join("facts.json")).expect("copy facts.json");

    let registry = horizon_world::level::data::load_registry(resources).expect("block registry");
    let behaviours = horizon_world::level::Behaviours::load(&registry, resources).expect("block behaviours");
    fs::write(out.join("behaviours.bin"), behaviours.snapshot().expect("snapshot")).expect("write behaviours.bin");

    let data = resources.join("data/minecraft");
    let builtin: BTreeMap<String, Vec<String>> = {
        let file: Value = serde_json::from_slice(&fs::read(resources.join("registries.json")).expect("registries.json")).expect("registries.json");
        file.as_object()
            .expect("registries.json is an object")
            .iter()
            .map(|(key, r)| {
                let mut names: Vec<(i64, String)> = r["entries"].as_object().map(|e| e.iter().map(|(n, v)| (v["protocol_id"].as_i64().unwrap_or(0), n.clone())).collect()).unwrap_or_default();
                names.sort();
                (key.clone(), names.into_iter().map(|(_, n)| n).collect())
            })
            .collect()
    };
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut dynamic: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in SYNCHRONIZED {
        let dir = data.join(key.trim_start_matches("minecraft:"));
        let mut paths = Vec::new();
        walk(&dir, "", &mut paths);
        if paths.is_empty() {
            continue;
        }
        // ResourceManagerRegistryLoadTask: sorted by the file's name, `.json` and all.
        paths.sort_by_key(|p| format!("{p}.json"));
        let names: Vec<String> = paths.iter().map(|p| format!("minecraft:{p}")).collect();
        // From a pack both sides know (minecraft:core), so without their data.
        let entries = names.iter().map(|id| RegistryEntry { id: id.clone(), data: None }).collect();
        packets.push(configuration::Clientbound::RegistryData(RegistryData { registry: (*key).into(), entries }).encode());
        dynamic.insert((*key).into(), names);
    }

    // TagNetworkSerialization.serializeTagsToNetwork: every registry with tags, by name.
    let mut tags = Vec::new();
    let mut keys: Vec<&String> = builtin.keys().chain(dynamic.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let dir = data.join("tags").join(key.trim_start_matches("minecraft:"));
        let mut files = Vec::new();
        walk(&dir, "", &mut files);
        if files.is_empty() {
            continue;
        }
        let names = dynamic.get(key).or_else(|| builtin.get(key)).unwrap();
        let ids: HashMap<&str, i32> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i as i32)).collect();
        let read: BTreeMap<String, Value> = files
            .iter()
            .filter_map(|f| Some((f.clone(), serde_json::from_slice(&fs::read(dir.join(format!("{f}.json"))).ok()?).ok()?)))
            .collect();
        let mut list = Vec::new();
        for name in read.keys() {
            let mut out = Vec::new();
            expand(&read, name, &ids, &mut out, &mut HashSet::new());
            list.push(TagEntry { name: format!("minecraft:{name}"), ids: out });
        }
        tags.push(RegistryTags { registry: key.clone(), tags: list });
    }
    packets.push(configuration::Clientbound::UpdateTags(UpdateTags { registries: tags }).encode());

    let mut bytes = Vec::new();
    for p in &packets {
        bytes.extend_from_slice(&(p.len() as u32).to_be_bytes());
        bytes.extend_from_slice(p);
    }
    fs::write(out.join("config.bin"), bytes).expect("write config.bin");
    let items = builtin.get("minecraft:item").expect("the item registry");
    fs::write(out.join("items.txt"), items.join("\n")).expect("write items.txt");
    loot(&data, &out.join("loot.txt"));
    foods(resources, &out.join("foods.txt"));
    recipes(&data, &out.join("recipes.txt"));
    fuel(resources, &data, &out.join("fuel.txt"));
}

/// The crafting recipes, a line each, tab between fields, tags opened up and patterns shrunk:
/// `shaped W H result count cell...` (a cell is `-` or its items with commas between), or
/// `shapeless result count ingredient...`. Not those whose result has components, nor the special,
/// dye and transmute ones. And the furnaces': `cook TYPE result count ticks experience ingredient`
/// (TYPE smelting, blasting or smoking).
fn recipes(data: &Path, to: &Path) {
    let mut names = Vec::new();
    walk(&data.join("recipe"), "", &mut names);
    names.sort();
    let ingredient = |v: &Value| -> String {
        let listed: Vec<String> = match v {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        };
        let mut out = Vec::new();
        for item in listed {
            match item.strip_prefix('#') {
                Some(tag) => item_tag(data, tag.trim_start_matches("minecraft:"), &mut out, &mut HashSet::new()),
                None if !out.contains(&item) => out.push(item),
                None => {}
            }
        }
        out.join(",")
    };
    let mut text = String::new();
    for name in names {
        let Some(r) = fs::read(data.join("recipe").join(format!("{name}.json"))).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
        let result = &r["result"];
        let (Some(id), None) = (result["id"].as_str(), result.get("components")) else { continue };
        let count = result["count"].as_i64().unwrap_or(1);
        match r["type"].as_str().unwrap_or_default() {
            "minecraft:crafting_shaped" => {
                let rows: Vec<Vec<char>> = r["pattern"].as_array().into_iter().flatten().filter_map(|l| l.as_str()).map(|l| l.chars().collect()).collect();
                // ShapedRecipePattern.shrink: the blank rows and columns at the edges go.
                let used = |c: &char| *c != ' ';
                let width = rows.iter().map(Vec::len).max().unwrap_or(0);
                let (Some(top), Some(bottom)) = (rows.iter().position(|r| r.iter().any(used)), rows.iter().rposition(|r| r.iter().any(used))) else { continue };
                let column = |x: usize| rows.iter().any(|r| r.get(x).is_some_and(used));
                let (Some(left), Some(right)) = ((0..width).find(|&x| column(x)), (0..width).rev().find(|&x| column(x))) else { continue };
                let mut cells = Vec::new();
                for row in &rows[top..=bottom] {
                    for x in left..=right {
                        let c = row.get(x).copied().unwrap_or(' ');
                        cells.push(if c == ' ' { "-".to_string() } else { ingredient(&r["key"][c.to_string()]) });
                    }
                }
                if cells.iter().any(String::is_empty) {
                    continue;
                }
                text.push_str(&format!("shaped\t{}\t{}\t{id}\t{count}\t{}\n", right - left + 1, bottom - top + 1, cells.join("\t")));
            }
            "minecraft:crafting_shapeless" => {
                let parts: Vec<String> = r["ingredients"].as_array().into_iter().flatten().map(ingredient).collect();
                if parts.is_empty() || parts.iter().any(String::is_empty) {
                    continue;
                }
                text.push_str(&format!("shapeless\t{id}\t{count}\t{}\n", parts.join("\t")));
            }
            kind @ ("minecraft:smelting" | "minecraft:blasting" | "minecraft:smoking") => {
                let item = ingredient(&r["ingredient"]);
                if item.is_empty() {
                    continue;
                }
                let kind = &kind["minecraft:".len()..];
                let ticks = r["cookingtime"].as_i64().unwrap_or(if kind == "smelting" { 200 } else { 100 });
                let experience = r["experience"].as_f64().unwrap_or(0.0);
                text.push_str(&format!("cook\t{kind}\t{id}\t{count}\t{ticks}\t{experience}\t{item}\n"));
            }
            _ => {}
        }
    }
    fs::write(to, text).expect("write recipes.txt");
}

/// The furnaces, in the order of `fuel.txt`'s columns.
const FURNACES: [&str; 3] = ["minecraft:furnace", "minecraft:blast_furnace", "minecraft:smoker"];

/// Each fuel (an item with `cooking_fuel`), a line: its name, then how many ticks it burns in a
/// furnace, a blast furnace and a smoker, then how fast each cooks with it. The numbers are the
/// context providers the component names, worked out for each block.
fn fuel(resources: &Path, data: &Path, to: &Path) {
    let components: Value = serde_json::from_slice(&fs::read(resources.join("items.json")).expect("items.json")).expect("items.json");
    let mut text = String::new();
    for (name, c) in components.as_object().into_iter().flatten() {
        let fuel = &c["minecraft:cooking_fuel"];
        if fuel.is_null() {
            continue;
        }
        let ticks: Option<Vec<f64>> = FURNACES.iter().map(|b| provided(&fuel["burn_time"], "context_int_provider", b, data).map(f64::trunc)).collect();
        let speeds: Option<Vec<f64>> = FURNACES.iter().map(|b| if fuel["speed_multiplier"].is_null() { Some(1.0) } else { provided(&fuel["speed_multiplier"], "context_float_provider", b, data) }).collect();
        let (Some(ticks), Some(speeds)) = (ticks, speeds) else {
            eprintln!("fuel.txt: can't work out {name}'s burning");
            continue;
        };
        let list = |v: &[f64]| v.iter().map(f64::to_string).collect::<Vec<_>>().join("\t");
        text.push_str(&format!("{name}\t{}\t{}\n", list(&ticks), list(&speeds)));
    }
    fs::write(to, text).expect("write fuel.txt");
}

/// A context number provider (ContextIntProvider and ContextFloatProvider) where `block` is: as
/// far as fuel uses them.
fn provided(v: &Value, kind: &str, block: &str, data: &Path) -> Option<f64> {
    let read = |path: &str, kind: &str| -> Option<Value> {
        let path = path.trim_start_matches("minecraft:");
        fs::read(data.join(kind).join(format!("{path}.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok())
    };
    let int = kind == "context_int_provider";
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(path) => provided(&read(path, kind)?, kind, block, data),
        // Only the kinds fuel uses; any other leaves the item out, said when packs are made.
        Value::Object(_) => {
            let side = |k: &str| provided(&v[k], kind, block, data);
            match v["type"].as_str()?.trim_start_matches("minecraft:") {
                "conditional" => {
                    let condition = match &v["condition"] {
                        Value::String(path) => read(path, "predicate")?,
                        other => other.clone(),
                    };
                    if condition["type"].as_str()? != "minecraft:match_block" {
                        return None;
                    }
                    let blocks: Vec<&str> = match &condition["blocks"] {
                        Value::String(s) => vec![s.as_str()],
                        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                        _ => return None,
                    };
                    side(if blocks.contains(&block) { "on_true" } else { "on_false" })
                }
                // Java's: whole numbers divide to whole numbers, towards 0.
                "div" if int => Some((side("left")? / side("right")?).trunc()),
                "div" => Some(side("left")? / side("right")?),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The blocks' loot tables, one a line, made simpler to read on the console: a condition that names
/// a predicate file is that file, and `#tag` in a tool's items is the tag's items.
fn loot(data: &Path, to: &Path) {
    let mut names = Vec::new();
    walk(&data.join("loot_table/blocks"), "", &mut names);
    names.sort();
    let mut text = String::new();
    for name in names {
        let Ok(bytes) = fs::read(data.join("loot_table/blocks").join(format!("{name}.json"))) else { continue };
        let Ok(mut table) = serde_json::from_slice::<Value>(&bytes) else { continue };
        inline(&mut table, data);
        text.push_str(&format!("minecraft:{name}\t{table}\n"));
    }
    fs::write(to, text).expect("write loot.txt");
}

fn inline(v: &mut Value, data: &Path) {
    match v {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if (key == "condition" || key == "term") && value.is_string() {
                    let name = value.as_str().unwrap_or_default().trim_start_matches("minecraft:").to_string();
                    if let Some(p) = fs::read(data.join("predicate").join(format!("{name}.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
                        *value = p;
                    }
                }
                if key == "terms"
                    && let Value::Array(list) = value
                {
                    for t in list.iter_mut().filter(|t| t.is_string()) {
                        let name = t.as_str().unwrap_or_default().trim_start_matches("minecraft:").to_string();
                        if let Some(p) = fs::read(data.join("predicate").join(format!("{name}.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
                            *t = p;
                        }
                    }
                }
                if key == "items" {
                    let listed: Vec<String> = match value {
                        Value::String(s) => vec![s.clone()],
                        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                        _ => continue,
                    };
                    let mut out = Vec::new();
                    for item in listed {
                        match item.strip_prefix('#') {
                            Some(tag) => item_tag(data, tag.trim_start_matches("minecraft:"), &mut out, &mut HashSet::new()),
                            None => out.push(item),
                        }
                    }
                    *value = Value::Array(out.into_iter().map(Value::String).collect());
                    continue;
                }
                inline(value, data);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|x| inline(x, data)),
        _ => {}
    }
}

/// An item tag's items, tags in it opened up.
fn item_tag(data: &Path, tag: &str, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    if !seen.insert(tag.to_owned()) {
        return;
    }
    let file: Value = fs::read(data.join("tags/item").join(format!("{tag}.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    for value in file["values"].as_array().into_iter().flatten() {
        let id = value.as_str().or_else(|| value["id"].as_str()).unwrap_or_default();
        match id.strip_prefix('#') {
            Some(inner) => item_tag(data, inner.trim_start_matches("minecraft:"), out, seen),
            None if !out.iter().any(|o| o == id) => out.push(id.to_owned()),
            None => {}
        }
    }
}

/// Each food, a line: its name, nutrition, saturation, whether it can be eaten when full, how many
/// ticks eating takes, and what is left in the hand after (or -).
fn foods(resources: &Path, to: &Path) {
    let components: Value = serde_json::from_slice(&fs::read(resources.join("items.json")).expect("items.json")).expect("items.json");
    let mut text = String::new();
    for (name, c) in components.as_object().into_iter().flatten() {
        let food = &c["minecraft:food"];
        if food.is_null() {
            continue;
        }
        let ticks = (c["minecraft:consumable"]["consume_seconds"].as_f64().unwrap_or(1.6) * 20.0) as i32;
        let left = c["minecraft:use_remainder"]["id"].as_str().unwrap_or("-");
        text.push_str(&format!(
            "{name} {} {} {} {ticks} {left}\n",
            food["nutrition"].as_i64().unwrap_or(0),
            food["saturation"].as_f64().unwrap_or(0.0),
            u8::from(food["can_always_eat"].as_bool().unwrap_or(false)),
        ));
    }
    fs::write(to, text).expect("write foods.txt");
}

/// The JSON files under `dir`, as paths without `.json`.
fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() {
            walk(&path, &format!("{prefix}{name}/"), out);
        } else if let Some(stem) = name.strip_suffix(".json") {
            out.push(format!("{prefix}{stem}"));
        }
    }
}

/// A tag's members, tags in it opened up, in the order they are listed (TagLoader.build).
fn expand(files: &BTreeMap<String, Value>, tag: &str, ids: &HashMap<&str, i32>, out: &mut Vec<i32>, seen: &mut HashSet<String>) {
    if !seen.insert(tag.to_owned()) {
        return;
    }
    for value in files.get(tag).and_then(|f| f["values"].as_array()).into_iter().flatten() {
        let id = value.as_str().or_else(|| value["id"].as_str()).unwrap_or_default();
        if let Some(inner) = id.strip_prefix('#') {
            expand(files, inner.trim_start_matches("minecraft:"), ids, out, seen);
        } else if let Some(&n) = ids.get(id)
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    seen.remove(tag);
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("make a world folder");
    for entry in fs::read_dir(from).expect("read the worldgen folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            copy(&path, &to.join(entry.file_name()));
        } else {
            fs::copy(&path, to.join(entry.file_name())).expect("copy worldgen data");
        }
    }
}
