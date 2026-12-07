//! What a broken block drops: LootTable.getRandomItems with a block's loot table, from
//! `world/loot.txt` (see `wiicube-prepare/src/world.rs`). A table is read from its line the first
//! time its block breaks.
//!
//! As vanilla, but: nothing comes of block entities (copy_components, the decorated pot's
//! contents) or copy_state, and no explosion breaks blocks yet, so explosion conditions all pass.

use std::collections::HashMap;
use std::path::Path;

use horizon_core::random::{LegacyRandom, RandomSource};
use horizon_world::chunk::BlockState;
use serde_json::Value;

pub struct Tables {
    text: String,
    /// Where each block's table is in `text`.
    lines: HashMap<String, (usize, usize)>,
    read: HashMap<String, Option<Value>>,
}

/// What breaks the block.
pub struct Breaking<'a> {
    pub block: &'a BlockState,
    /// The tool's item, and its enchantments by name.
    pub tool: Option<&'a str>,
    pub enchantments: &'a [(String, i32)],
    /// A player broke it (not water, nor a block it stood on).
    pub player: bool,
    /// The block so many above it.
    pub near: &'a dyn Fn(i32) -> Option<BlockState>,
}

impl Tables {
    pub fn load(path: &Path) -> Tables {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut lines = HashMap::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            if let Some((name, _)) = line.split_once('\t') {
                lines.insert(name.to_string(), (at + name.len() + 1, at + line.trim_end().len()));
            }
            at += line.len();
        }
        Tables { text, lines, read: HashMap::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The items and how many of each.
    pub fn drops(&mut self, b: &Breaking, random: &mut LegacyRandom) -> Vec<(String, i32)> {
        let name = &b.block.name;
        if !self.read.contains_key(name) {
            let table = self.lines.get(name).and_then(|&(from, to)| serde_json::from_str(&self.text[from..to]).ok());
            self.read.insert(name.clone(), table);
        }
        let Some(Some(table)) = self.read.get(name) else { return Vec::new() };
        let mut out = Vec::new();
        for pool in table["pools"].as_array().into_iter().flatten() {
            if !condition(&pool["condition"], b, random) {
                continue;
            }
            let rolls = number(&pool["rolls"], random).max(0.0) as i32;
            for _ in 0..rolls {
                // LootPool.addRandomItem: what may come, and one of them.
                let mut may = Vec::new();
                for entry in pool["entries"].as_array().into_iter().flatten() {
                    expand(entry, b, random, &mut may);
                }
                let chosen = match may.len() {
                    0 => continue,
                    1 => may[0],
                    n => may[random.next_int_bound(n as i32).unwrap_or(0) as usize],
                };
                let Some(item) = chosen["name"].as_str() else { continue };
                let mut count = 1;
                for modifiers in [&chosen["modifier"], &pool["modifier"], &table["modifier"]] {
                    count = modify(modifiers, count, b, random);
                }
                if count > 0 {
                    out.push((item.to_string(), count));
                }
            }
        }
        out
    }
}

/// LootPoolEntryContainer.expand: an item whose condition passes, or the first of the alternatives'
/// children that has one.
fn expand<'v>(entry: &'v Value, b: &Breaking, random: &mut LegacyRandom, out: &mut Vec<&'v Value>) -> bool {
    if !condition(&entry["condition"], b, random) {
        return false;
    }
    match entry["type"].as_str().unwrap_or_default() {
        "minecraft:item" => {
            out.push(entry);
            true
        }
        "minecraft:alternatives" => entry["children"].as_array().into_iter().flatten().any(|c| expand(c, b, random, out)),
        "minecraft:group" => {
            entry["children"].as_array().into_iter().flatten().for_each(|c| {
                expand(c, b, random, out);
            });
            true
        }
        "minecraft:sequence" => entry["children"].as_array().into_iter().flatten().all(|c| expand(c, b, random, out)),
        _ => false,
    }
}

fn level(b: &Breaking, enchantment: &str) -> i32 {
    b.enchantments.iter().find(|e| e.0 == enchantment).map_or(0, |e| e.1)
}

/// Whether a condition passes; none (null) always does, and a list passes when all do.
fn condition(c: &Value, b: &Breaking, random: &mut LegacyRandom) -> bool {
    match c {
        Value::Null => true,
        Value::Array(all) => all.iter().all(|c| condition(c, b, random)),
        Value::Object(_) => match c["type"].as_str().unwrap_or_default() {
            "minecraft:survives_explosion" => true,
            "minecraft:inverted" => !condition(&c["term"], b, random),
            "minecraft:any_of" => c["terms"].as_array().into_iter().flatten().any(|t| condition(t, b, random)),
            "minecraft:all_of" => c["terms"].as_array().into_iter().flatten().all(|t| condition(t, b, random)),
            "minecraft:random_chance" => random.next_float() < number(&c["chance"], random) as f32,
            "minecraft:table_bonus" => {
                let chances: Vec<f64> = c["chances"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
                let k = level(b, c["enchantment"].as_str().unwrap_or_default()).max(0) as usize;
                chances.get(k.min(chances.len().saturating_sub(1))).is_some_and(|&p| random.next_float() < p as f32)
            }
            "minecraft:match_block" => block_matches(&c["blocks"], &c["state"], Some(b.block)),
            "minecraft:location_check" => {
                let dy = c["offsetY"].as_i64().unwrap_or(0) as i32;
                let block = &c["predicate"]["block"];
                block.is_null() || block_matches(&block["blocks"], &block["state"], (b.near)(dy).as_ref())
            }
            // As far as block tables use it: whether there is a player.
            "minecraft:entity_properties" => b.player,
            "minecraft:match_tool" => tool_matches(&c["predicate"], b),
            _ => false,
        },
        _ => false,
    }
}

fn block_matches(blocks: &Value, state: &Value, block: Option<&BlockState>) -> bool {
    let Some(block) = block else { return false };
    let named = match blocks {
        Value::Null => true,
        Value::String(s) => *s == block.name,
        Value::Array(list) => list.iter().any(|n| n.as_str() == Some(&block.name)),
        _ => false,
    };
    named
        && state.as_object().into_iter().flatten().all(|(k, v)| {
            let have = block.properties.get(k.as_str());
            match v {
                Value::String(want) => have == Some(want),
                Value::Object(range) => have.and_then(|h| h.parse::<f64>().ok()).is_some_and(|h| range.get("min").and_then(Value::as_f64).is_none_or(|m| h >= m) && range.get("max").and_then(Value::as_f64).is_none_or(|m| h <= m)),
                other => have.is_some_and(|h| *h == other.to_string()),
            }
        })
}

/// ItemPredicate, as block tables use it: the items, and the enchantments.
fn tool_matches(p: &Value, b: &Breaking) -> bool {
    if let Some(items) = p["items"].as_array()
        && !b.tool.is_some_and(|t| items.iter().any(|i| i.as_str() == Some(t)))
    {
        return false;
    }
    p["predicates"]["minecraft:enchantments"].as_array().into_iter().flatten().all(|e| {
        let name = e["enchantments"].as_str().unwrap_or_default();
        let have = level(b, name);
        let least = e["levels"]["min"].as_i64().or_else(|| e["levels"].as_i64()).unwrap_or(1) as i32;
        have > 0 && have >= least && e["levels"]["max"].as_i64().is_none_or(|m| have <= m as i32)
    })
}

/// A NumberProvider: a number, or constant, uniform and binomial ones.
fn number(v: &Value, random: &mut LegacyRandom) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::Object(_) => match v["type"].as_str().unwrap_or("minecraft:uniform") {
            "minecraft:constant" => v["value"].as_f64().unwrap_or(0.0),
            "minecraft:uniform" => {
                let (lo, hi) = (number(&v["min"], random), number(&v["max"], random));
                lo + f64::from(random.next_float()) * (hi - lo)
            }
            "minecraft:binomial" => {
                let (n, p) = (number(&v["n"], random) as i32, number(&v["p"], random) as f32);
                (0..n).filter(|_| random.next_float() < p).count() as f64
            }
            _ => 0.0,
        },
        _ => 0.0,
    }
}

/// NumberProvider.getInt: uniform ones pick a whole number between theirs.
fn whole(v: &Value, random: &mut LegacyRandom) -> i32 {
    if v["type"].as_str().unwrap_or(if v.is_object() { "minecraft:uniform" } else { "" }) == "minecraft:uniform" {
        let (lo, hi) = (number(&v["min"], random).floor() as i32, number(&v["max"], random).floor() as i32);
        return if lo >= hi { lo } else { random.next_int_between_inclusive(lo, hi).unwrap_or(lo) };
    }
    number(v, random).round() as i32
}

/// The item functions block tables use.
fn modify(m: &Value, mut count: i32, b: &Breaking, random: &mut LegacyRandom) -> i32 {
    if let Value::Array(all) = m {
        return all.iter().fold(count, |n, m| modify(m, n, b, random));
    }
    if !m.is_object() || !condition(&m["condition"], b, random) {
        return count;
    }
    match m["type"].as_str().unwrap_or_default() {
        "minecraft:set_count" => {
            let n = whole(&m["count"], random);
            count = if m["add"].as_bool() == Some(true) { count + n } else { n };
        }
        "minecraft:limit_count" => {
            let limit = &m["limit"];
            if let Some(lo) = limit["min"].as_f64() {
                count = count.max(lo as i32);
            }
            if let Some(hi) = limit["max"].as_f64() {
                count = count.min(hi as i32);
            }
            if let Some(n) = limit.as_f64() {
                count = n as i32;
            }
        }
        "minecraft:apply_bonus" => {
            let k = level(b, m["enchantment"].as_str().unwrap_or_default());
            let p = &m["parameters"];
            match m["formula"].as_str().unwrap_or_default() {
                "minecraft:ore_drops" if k > 0 => {
                    let extra = (random.next_int_bound(k + 2).unwrap_or(0) - 1).max(0);
                    count *= extra + 1;
                }
                "minecraft:uniform_bonus_count" => {
                    let per = p["bonusMultiplier"].as_i64().unwrap_or(1) as i32;
                    count += random.next_int_bound(per * k + 1).unwrap_or(0);
                }
                "minecraft:binomial_with_bonus_count" => {
                    let (extra, chance) = (p["extra"].as_i64().unwrap_or(0) as i32, p["probability"].as_f64().unwrap_or(0.0) as f32);
                    count += (0..k + extra).filter(|_| random.next_float() < chance).count() as i32;
                }
                _ => {}
            }
        }
        // explosion_decay (no explosions yet), copy_components and copy_state (nothing to copy).
        _ => {}
    }
    count
}
