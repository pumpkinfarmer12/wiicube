//! What single player's built-in server needs, in `world/` beside the packs: the generator's data
//! (`worldgen/`, `facts.json`), the block behaviours as a small snapshot (`behaviours.bin`; the
//! JSON they come from would take 600 MB to read on the console), and what the server says while
//! configuring (`config.bin`: its RegistryData and UpdateTags packets, each a big-endian length
//! then the body) and the items' names by number (`items.txt`).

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
