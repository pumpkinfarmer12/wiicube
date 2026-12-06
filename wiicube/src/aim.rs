//! What the crosshair can be on, and which of them answer a click (`Entity.isPickable` and
//! `Player.interactOn`, as the game's own client asks before it goes on to the item in hand).

use horizon_mobs::{Species, armadillo, equine, panda};

use crate::entities::Entity;
use crate::pack::EntityType;

/// Whether it can be hit and clicked at all.
pub fn solid(ty: &EntityType, e: &Entity) -> bool {
    let n = ty.name.as_str();
    if e.mob.is_some() {
        return !e.mob.as_ref().is_some_and(|m| m.extra.spectator);
    }
    match n {
        "fireball" | "wind_charge" | "breeze_wind_charge" | "shulker_bullet" | "tnt" | "falling_block" | "interaction" | "painting" | "item_frame" | "glow_item_frame" | "leash_knot" | "end_crystal" | "ender_dragon" => true,
        "armor_stand" => !e.marker(),
        _ => ["boat", "raft", "minecart"].iter().any(|k| n.ends_with(k)),
    }
}

/// What is done to it.
pub struct With<'a> {
    /// The item, "" for none, and whether a name tag has a name.
    pub item: &'a str,
    pub number: i32,
    pub named: bool,
    pub sneaking: bool,
    /// Somebody sits on it.
    pub taken: bool,
}

/// Whether a click ends at it, and then whether the hand swings (`InteractionResult.SUCCESS`, not
/// `CONSUME`). None: the item in the hand has its turn.
pub fn answers(e: &Entity, ty: &EntityType, w: &With) -> Option<bool> {
    let (n, item) = (ty.name.as_str(), w.item);
    let Some(m) = &e.mob else {
        return match n {
            "armor_stand" => (!matches!(item, "name_tag") && !e.marker()).then_some(false),
            "item_frame" | "glow_item_frame" => (e.shows_item() || !item.is_empty()).then_some(true),
            "leash_knot" | "interaction" => Some(true),
            "minecart" => (!w.sneaking && !w.taken).then_some(true),
            "tnt_minecart" => None,
            _ if n.ends_with("minecart") => Some(true),
            _ if n.contains("chest_") => Some(true),
            _ if n.ends_with("boat") || n.ends_with("raft") => (!w.sneaking).then_some(true),
            _ => None,
        };
    };
    let x = &m.extra;
    let (s, baby) = (m.species(), m.is_baby());
    // Mob.checkAndHandleImportantInteractions.
    if item == "lead" && !matches!(s, Species::Mannequin) && ty.category != 1 && ty.category != 3 {
        return Some(s != Species::WanderingTrader);
    }
    if item == "name_tag" && w.named && ty.category != 3 || item.strip_suffix("_spawn_egg") == Some(n) {
        return Some(true);
    }
    let food = ty.food.binary_search(&(w.number as u16)).is_ok() && !item.is_empty();
    let hurt = m.health < m.max_health;
    match s {
        Species::Armadillo if armadillo::scared(m) && item != "brush" => return None,
        Species::Panda if panda::is_on_back(m) => return Some(true),
        Species::Panda if food => return baby.then_some(false),
        Species::Cat if food && (!x.tame || hurt) => return Some(true),
        Species::Wolf if food && x.tame && hurt => return Some(true),
        Species::Nautilus | Species::ZombieNautilus => return (food || x.tame && !baby).then_some(true),
        Species::Tadpole => return (item == "water_bucket" || food).then_some(true),
        // A horse's food swings only where the server says so.
        s if food && equine::is_equine(s) => return Some(false),
        _ if food => return Some(baby),
        _ => {}
    }
    let yes = match s {
        Species::Villager => x.pose != 2,
        Species::WanderingTrader => return Some(false),
        s if equine::is_equine(s) => !baby,
        Species::Pig | Species::Strider => item == "saddle" && !e.saddled() || e.saddled() && !w.sneaking && !w.taken,
        Species::HappyGhast => !baby && (x.body.is_some() || item.ends_with("_harness")),
        Species::Wolf | Species::Cat | Species::Parrot => x.tame,
        Species::Allay => !item.is_empty() && x.hands[0].is_none() || item.is_empty() && x.hands[0].is_some(),
        Species::Cow | Species::Goat => item == "bucket" && !baby,
        Species::Mooshroom => !baby && matches!(item, "bucket" | "bowl" | "shears"),
        Species::Sheep if item == "shears" => return Some(false),
        Species::Sheep => item.strip_suffix("_dye").is_some() && !x.sheared,
        Species::SnowGolem | Species::Bogged => item == "shears" && !x.sheared,
        Species::Dolphin => matches!(item, "cod" | "salmon" | "cooked_cod" | "cooked_salmon" | "pufferfish" | "tropical_fish"),
        Species::IronGolem => item == "iron_ingot" && hurt,
        Species::CopperGolem => item.is_empty() && x.hands[0].is_some() || item == "shears",
        Species::Cod | Species::Salmon | Species::TropicalFish | Species::Pufferfish | Species::Axolotl => item == "water_bucket",
        Species::SulfurCube => item == "bucket" && !baby,
        Species::Armadillo => item == "brush" && !baby,
        Species::ZombieVillager if item == "golden_apple" => return Some(false),
        Species::Creeper => matches!(item, "flint_and_steel" | "fire_charge"),
        Species::Piglin => !baby && item == "gold_ingot",
        _ => false,
    };
    yes.then_some(true)
}
