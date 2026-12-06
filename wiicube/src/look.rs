//! What makes one item look unlike another of its kind: dye, a trim, a banner's patterns, somebody's
//! head. Each way of looking there is gets a number, which goes along with the item's own.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use horizon_core::nbt::Tag;
use horizon_protocol::item::{Component, Stack, component};

use crate::skins::Skin;
use crate::things::GLINT;

/// An item's number is below this; from here up is the number of its look.
const SHIFT: u32 = 13;
const MOST: usize = 100_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Look {
    /// Dyed leather, or a shield's or banner's ground.
    pub dye: Option<[u8; 3]>,
    /// A trim's material and pattern.
    pub trim: Option<(String, String)>,
    /// A crossbow is loaded: 1 with an arrow, 2 with a rocket.
    pub charged: u8,
    /// Wolf armour's cracks, 1 to 3.
    pub cracks: u8,
    pub skin: Option<Skin>,
    pub patterns: Vec<(String, [u8; 3])>,
    /// What is in a bottle, or on an arrow.
    pub potion: Option<[u8; 3]>,
    /// A firework star's colour.
    pub bang: Option<[u8; 3]>,
    /// An elytra that is worn out.
    pub broken: bool,
    /// Where a compass points, if anywhere, instead of where the others do.
    pub lodestone: Option<Option<(String, [i32; 3])>>,
}

#[derive(Default)]
struct Looks {
    list: Vec<Arc<Look>>,
    numbers: HashMap<Arc<Look>, i32>,
}

static LOOKS: RwLock<Option<Looks>> = RwLock::new(None);
/// The server's names of these, in its order.
static NAMES: Mutex<[Vec<String>; 6]> = Mutex::new([const { Vec::new() }; 6]);
/// The enchantments it describes itself: what they are called, and their highest level.
static OWN: Mutex<Vec<Option<(Tag, i32)>>> = Mutex::new(Vec::new());

pub const REGISTRIES: [&str; 6] =
    ["minecraft:trim_material", "minecraft:trim_pattern", "minecraft:banner_pattern", "minecraft:painting_variant", "minecraft:instrument", "minecraft:enchantment"];
pub const MATERIAL: usize = 0;
pub const PATTERN: usize = 1;
pub const BANNER: usize = 2;
pub const PAINTING: usize = 3;
pub const INSTRUMENT: usize = 4;
pub const ENCHANTMENT: usize = 5;

pub fn names(all: [Vec<String>; 6], own: Vec<Option<(Tag, i32)>>) {
    if let Ok(mut n) = NAMES.lock() {
        *n = all;
    }
    if let Ok(mut o) = OWN.lock() {
        *o = own;
    }
}

/// What the server calls the `id`th of one of [`REGISTRIES`].
pub fn name(registry: usize, id: i32) -> Option<String> {
    NAMES.lock().ok()?[registry].get(usize::try_from(id).ok()?).cloned()
}

/// Where it has the game's own thing of that name.
pub fn find(registry: usize, name: &str) -> Option<i32> {
    let name = name.trim_start_matches("minecraft:");
    NAMES.lock().ok()?[registry].iter().position(|n| n.strip_prefix("minecraft:") == Some(name)).map(|i| i as i32)
}

pub fn own_enchantment(id: i32) -> Option<(Tag, i32)> {
    OWN.lock().ok()?.get(usize::try_from(id).ok()?)?.clone()
}

pub fn rgb(c: i32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// An item's number with its sheen and its look.
pub fn of(s: &Stack) -> i32 {
    let key = crate::pictures::key(s.item);
    let mut look = Look::default();
    let mut plain = true;
    for (kind, c) in &s.added {
        let short = |n: &String| n.trim_start_matches("minecraft:").to_string();
        match (*kind, c) {
            (component::DYED_COLOR, Component::Int(c)) => look.dye = Some(rgb(*c)),
            (component::BASE_COLOR, Component::Int(c)) => look.dye = Some(crate::fixtures::dye(*c as usize)),
            (component::TRIM, Component::Trim { material, pattern }) => {
                let Ok(names) = NAMES.lock() else { continue };
                look.trim = names[0].get(*material as usize).zip(names[1].get(*pattern as usize)).map(|(m, p)| (short(m), short(p)));
            }
            (component::CHARGED_PROJECTILES, Component::Stacks(l)) if !l.is_empty() => {
                // The rocket is the only other thing that fits.
                look.charged = if l[0].component(component::FIREWORKS).is_some() { 2 } else { 1 };
            }
            (component::DAMAGE, Component::Int(d)) if key == "wolf_armor" => {
                let left = 1.0 - *d as f32 / 64.0;
                look.cracks = if left < 0.32 { 3 } else if left < 0.69 { 2 } else if left < 0.95 { 1 } else { 0 };
            }
            (component::PROFILE, Component::Profile(p)) => {
                let textures = p.properties.iter().find(|p| p.0 == "textures").map(|p| p.1.as_str());
                look.skin = Some(Skin::of(p.id.unwrap_or(0), textures));
            }
            (component::BANNER_PATTERNS, Component::BannerPatterns(l)) => {
                let Ok(names) = NAMES.lock() else { continue };
                look.patterns = l.iter().filter_map(|(p, c)| Some((names[2].get(*p as usize)?.clone(), crate::fixtures::dye(*c as usize)))).collect();
            }
            (component::POTION_CONTENTS, p) => look.potion = Some(rgb(crate::tooltip::potion_color(p))),
            (component::DAMAGE, Component::Int(d)) if key == "elytra" => look.broken = *d >= 431,
            (component::FIREWORK_EXPLOSION, Component::FireworkExplosion(e)) if !e.colors.is_empty() => {
                // FireworkExplosion's colours, mixed.
                let n = e.colors.len() as u32;
                look.bang = Some(std::array::from_fn(|i| (e.colors.iter().map(|c| u32::from(rgb(*c)[i])).sum::<u32>() / n) as u8));
            }
            (component::LODESTONE_TRACKER, Component::LodestoneTracker { target, .. }) => look.lodestone = Some(target.clone()),
            _ => continue,
        }
        plain = false;
    }
    let glint = if crate::screen::shines(s) { GLINT } else { 0 };
    s.item | glint | if plain { 0 } else { number(look) << SHIFT }
}

/// The number of a look, from 1; 0 is the plain one.
fn number(look: Look) -> i32 {
    if look == Look::default() {
        return 0;
    }
    if let Some(n) = LOOKS.read().ok().and_then(|l| l.as_ref()?.numbers.get(&look).copied()) {
        return n;
    }
    let Ok(mut l) = LOOKS.write() else { return 0 };
    let l = l.get_or_insert_default();
    if let Some(n) = l.numbers.get(&look) {
        return *n;
    }
    if l.list.len() >= MOST {
        return 0;
    }
    let look = Arc::new(look);
    l.list.push(look.clone());
    let n = l.list.len() as i32;
    l.numbers.insert(look, n);
    n
}

/// How it looks, if not like all of its kind.
pub fn get(id: i32) -> Option<Arc<Look>> {
    let n = (id >> SHIFT) as usize;
    LOOKS.read().ok()?.as_ref()?.list.get(n.checked_sub(1)?).cloned()
}

/// The item's own number.
pub fn item(id: i32) -> i32 {
    id & (GLINT - 1)
}
