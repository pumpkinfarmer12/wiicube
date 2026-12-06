//! What an item is called, and the box over it (ItemStack.getStyledHoverName, addDetailsToTooltip); and
//! the creative inventory's stacks that are more than their item.

use std::collections::HashMap;
use std::sync::OnceLock;

use horizon_protocol::buf::{Codec, Reader};
use horizon_protocol::item::{Component, FireworkExplosion, Stack, Template, component as c};
use horizon_protocol::text::format_java;

use crate::look;
use crate::pack::Extra;
use crate::screen::Names;
use crate::text::{rich, rich_in};

/// DyeColor's names and getFireworkColor.
const DYES: [(&str, i32); 16] = [
    ("white", 0xF0F0F0), ("orange", 0xEB8844), ("magenta", 0xC354CD), ("light_blue", 0x6689D3), ("yellow", 0xDECF2A), ("lime", 0x41CD34), ("pink", 0xD88198), ("gray", 0x434343),
    ("light_gray", 0xABABAB), ("cyan", 0x287697), ("purple", 0x7B2FBE), ("blue", 0x253192), ("brown", 0x51301A), ("green", 0x3B511A), ("red", 0xB3312C), ("black", 0x1E1B1B),
];

/// Effects (id, for how many ticks, how strong), in a potion.
type Effects = &'static [(i32, i32, i32)];

/// The potions, in their order (Potions).
const POTIONS: [(&str, Effects); 46] = [
    ("water", &[]),
    ("mundane", &[]),
    ("thick", &[]),
    ("awkward", &[]),
    ("night_vision", &[(15, 3600, 0)]),
    ("night_vision", &[(15, 9600, 0)]),
    ("invisibility", &[(13, 3600, 0)]),
    ("invisibility", &[(13, 9600, 0)]),
    ("leaping", &[(7, 3600, 0)]),
    ("leaping", &[(7, 9600, 0)]),
    ("leaping", &[(7, 1800, 1)]),
    ("fire_resistance", &[(11, 3600, 0)]),
    ("fire_resistance", &[(11, 9600, 0)]),
    ("swiftness", &[(0, 3600, 0)]),
    ("swiftness", &[(0, 9600, 0)]),
    ("swiftness", &[(0, 1800, 1)]),
    ("slowness", &[(1, 1800, 0)]),
    ("slowness", &[(1, 4800, 0)]),
    ("slowness", &[(1, 400, 3)]),
    ("turtle_master", &[(1, 400, 3), (10, 400, 2)]),
    ("turtle_master", &[(1, 800, 3), (10, 800, 2)]),
    ("turtle_master", &[(1, 400, 5), (10, 400, 3)]),
    ("water_breathing", &[(12, 3600, 0)]),
    ("water_breathing", &[(12, 9600, 0)]),
    ("healing", &[(5, 1, 0)]),
    ("healing", &[(5, 1, 1)]),
    ("harming", &[(6, 1, 0)]),
    ("harming", &[(6, 1, 1)]),
    ("poison", &[(18, 900, 0)]),
    ("poison", &[(18, 1800, 0)]),
    ("poison", &[(18, 432, 1)]),
    ("regeneration", &[(9, 900, 0)]),
    ("regeneration", &[(9, 1800, 0)]),
    ("regeneration", &[(9, 450, 1)]),
    ("strength", &[(4, 3600, 0)]),
    ("strength", &[(4, 9600, 0)]),
    ("strength", &[(4, 1800, 1)]),
    ("weakness", &[(17, 1800, 0)]),
    ("weakness", &[(17, 4800, 0)]),
    ("luck", &[(25, 6000, 0)]),
    ("slow_falling", &[(27, 1800, 0)]),
    ("slow_falling", &[(27, 4800, 0)]),
    ("wind_charged", &[(35, 3600, 0)]),
    ("weaving", &[(36, 3600, 0)]),
    ("oozing", &[(37, 3600, 0)]),
    ("infested", &[(38, 3600, 0)]),
];

/// The effects' colours, in their order (MobEffects).
const COLORS: [i32; 40] = [
    3402751, 9154528, 14270531, 4866583, 16762624, 16262179, 11101546, 16646020, 5578058, 13458603, 9520880, 16750848, 10017472, 16185078, 2039587, 12779366, 5797459, 4738376, 8889187, 7561558,
    16284963, 2445989, 16262179, 9740385, 13565951, 5882118, 12624973, 15978425, 1950417, 8954814, 745784, 4521796, 2696993, 1484454, 14565464, 12438015, 7891290, 10092451, 9214860, 65518,
];
const HARMFUL: [i32; 16] = [1, 3, 6, 8, 14, 16, 17, 18, 19, 24, 26, 32, 35, 36, 37, 38];

/// Enchantments in the order a box lists them (the tag tooltip_order), and those with only one level.
const ORDER: [&str; 43] = [
    "binding_curse", "vanishing_curse", "riptide", "channeling", "wind_burst", "frost_walker", "lunge", "sharpness", "smite", "bane_of_arthropods", "impaling", "power", "density", "breach",
    "piercing", "sweeping_edge", "multishot", "fire_aspect", "flame", "knockback", "punch", "protection", "blast_protection", "fire_protection", "projectile_protection", "feather_falling",
    "fortune", "looting", "silk_touch", "luck_of_the_sea", "efficiency", "quick_charge", "lure", "respiration", "aqua_affinity", "soul_speed", "swift_sneak", "depth_strider", "thorns", "loyalty",
    "unbreaking", "infinity", "mending",
];
const ONCE: [&str; 9] = ["aqua_affinity", "binding_curse", "channeling", "flame", "infinity", "mending", "multishot", "silk_touch", "vanishing_curse"];

/// Whether an enchantment has only one level, so that isn't said.
pub fn only_once(name: &str) -> bool {
    ONCE.contains(&short(name))
}

/// TropicalFish.Pattern and its COMMON_VARIANTS: a pattern, the fish's colour and the pattern's.
const FISH: [(&str, i32); 12] = [
    ("kob", 0), ("sunstreak", 256), ("snooper", 512), ("dasher", 768), ("brinely", 1024), ("spotty", 1280), ("flopper", 1), ("stripey", 257), ("glitter", 513), ("blockfish", 769), ("betty", 1025),
    ("clayfish", 1281),
];
const COMMON_FISH: [(&str, i32, i32); 22] = [
    ("stripey", 1, 7), ("flopper", 7, 7), ("flopper", 7, 11), ("clayfish", 0, 7), ("sunstreak", 11, 7), ("kob", 1, 0), ("spotty", 6, 3), ("blockfish", 10, 4), ("clayfish", 0, 14), ("spotty", 0, 4),
    ("glitter", 0, 7), ("clayfish", 0, 1), ("dasher", 9, 6), ("brinely", 5, 3), ("betty", 14, 0), ("snooper", 7, 14), ("blockfish", 14, 0), ("flopper", 0, 4), ("kob", 14, 0), ("sunstreak", 7, 0),
    ("dasher", 9, 4), ("flopper", 4, 4),
];

/// Paintings' sizes in blocks.
static PAINTINGS: OnceLock<HashMap<String, [u16; 2]>> = OnceLock::new();

/// The pictures paintings have, as the pack names them.
pub fn paintings<S>(pictures: &HashMap<String, [u16; 4], S>) {
    let _ = PAINTINGS.set(pictures.iter().filter_map(|(n, at)| Some((n.strip_prefix("painting/")?.to_string(), [at[2] / 16, at[3] / 16]))).collect());
}

/// What a potion, arrow or stew does (PotionContents.getAllEffects).
pub fn effects(part: &Component) -> Vec<(i32, i32, i32)> {
    let Component::Potion { potion, rest, .. } = part else { return Vec::new() };
    let mut out = potion.and_then(|p| POTIONS.get(p as usize)).map_or(Vec::new(), |p| p.1.to_vec());
    let mut r = Reader::new(rest);
    for _ in 0..r.count(256).unwrap_or(0) {
        let mut one = || -> Result<(i32, i32, i32), horizon_protocol::Error> {
            let id = r.varint()?;
            let (level, time) = (r.varint()?, r.varint()?);
            // How it is shown, and what it hides.
            loop {
                r.bytes(3)?;
                if !r.bool()? {
                    return Ok((id, time, level));
                }
                (r.varint()?, r.varint()?);
            }
        };
        let Ok(e) = one() else { break };
        out.push(e);
    }
    out
}

/// PotionContents.getColor.
pub fn potion_color(part: &Component) -> i32 {
    if let Component::Potion { color: Some(c), .. } = part {
        return *c;
    }
    let (mut sum, mut all) = ([0; 3], 0);
    for (id, _, level) in effects(part) {
        let Some(color) = COLORS.get(id as usize) else { continue };
        for (s, v) in sum.iter_mut().zip(look::rgb(*color)) {
            *s += i32::from(v) * (level + 1);
        }
        all += level + 1;
    }
    if all == 0 { 0x385DC6 } else { sum.iter().fold(0, |c, s| c << 8 | s / all) }
}

/// The name a holder in another's data goes by, where it is one of a registry's.
fn named(part: &Component, registry: usize) -> Option<String> {
    let id = match part {
        Component::Instrument(id) | Component::PaintingVariant(id) => *id,
        Component::Raw(b) => Reader::new(b).varint().ok()? - 1,
        _ => return None,
    };
    look::name(registry, id)
}

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// ItemAttributeModifiers' figures: at most two behind the point.
fn figure(v: f64) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').into()
}

impl Names<'_> {
    fn word(&self, key: &str) -> String {
        self.words.get(key).cloned().unwrap_or_else(|| key.into())
    }

    fn says(&self, key: &str, with: &[String]) -> String {
        format_java(&self.word(key), with)
    }

    fn key(&self, s: &Stack) -> &str {
        self.uses.get(s.item as usize).map_or("", |u| u.key.as_str())
    }

    /// What it is called, whatever somebody named it (Item.getName).
    fn own_name(&self, s: &Stack) -> String {
        let key = self.key(s);
        if matches!(key, "potion" | "splash_potion" | "lingering_potion" | "tipped_arrow") && !s.removed.contains(&c::POTION_CONTENTS) {
            let mut kind = "empty".to_string();
            if let Some(Component::Potion { potion, rest, .. }) = s.component(c::POTION_CONTENTS) {
                kind = potion.and_then(|p| POTIONS.get(p as usize)).map_or("empty", |p| p.0).into();
                // Its own kind of name comes at the end.
                if let Some(n) = (1..rest.len()).find_map(|i| {
                    let mut r = Reader::new(&rest[i..]);
                    (rest[i - 1] == 1).then(|| r.string(256).ok()).flatten().filter(|n| r.remaining() == 0 && !n.is_empty())
                }) {
                    kind = n;
                }
            }
            return self.word(&format!("item.minecraft.{key}.effect.{kind}"));
        }
        if let Some(Component::Text(t)) = s.component(c::ITEM_NAME) {
            return rich(t, self.words);
        }
        match (key, s.component(c::BASE_COLOR), s.component(c::PROFILE)) {
            ("shield", Some(Component::Int(d)), _) => return self.word(&format!("item.minecraft.shield.{}", DYES[*d as usize & 15].0)),
            ("player_head", _, Some(Component::Profile(p))) if p.name.is_some() => return self.says("block.minecraft.player_head.named", &[p.name.clone().unwrap_or_default()]),
            ("compass", ..) if s.component(c::LODESTONE_TRACKER).is_some() => return self.word("item.minecraft.lodestone_compass"),
            _ => {}
        }
        self.items.get(s.item as usize).cloned().unwrap_or_else(|| "?".into())
    }

    /// Its name with the colour of how rare it is.
    pub fn name(&self, s: &Stack) -> String {
        let usual = match s.component(c::RARITY) {
            Some(Component::Int(n)) => ['f', 'e', 'b', 'd'][(*n).clamp(0, 3) as usize],
            _ => self.uses.get(s.item as usize).map_or('f', |u| u.color),
        };
        // ItemStack.getRarity: enchantments make common things rare, and rare ones epic.
        let color = match s.component(c::ENCHANTMENTS) {
            Some(Component::Enchantments(e)) if !e.is_empty() => if matches!(usual, 'b' | 'd') { 'd' } else { 'b' },
            _ => usual,
        };
        match s.component(c::CUSTOM_NAME) {
            Some(Component::Text(t)) => rich_in(t, self.words, color, true),
            _ => match s.component(c::ITEM_NAME) {
                Some(Component::Text(t)) if !self.key(s).contains("potion") => rich_in(t, self.words, color, false),
                _ => format!("§{color}{}", self.own_name(s)),
            },
        }
    }

    /// The name alone, as an anvil's field starts with it.
    pub fn plain_name(&self, s: &Stack) -> String {
        crate::ui::bare(&match s.component(c::CUSTOM_NAME) {
            Some(Component::Text(t)) => rich(t, self.words),
            _ => self.own_name(s),
        })
    }

    /// An enchantment with its level (Enchantment.getFullname).
    pub fn enchantment(&self, id: i32, level: i32) -> String {
        let name = self.enchantments.get(id as usize).map_or("", String::as_str);
        let (said, most) = match look::own_enchantment(id) {
            Some((t, most)) => (rich(&t, self.words), most),
            None => (self.word(&format!("enchantment.{}", name.replace(':', "."))), if ONCE.contains(&short(name)) { 1 } else { 5 }),
        };
        let color = if name.ends_with("_curse") { 'c' } else { '7' };
        let level = if level == 1 && most == 1 { String::new() } else { format!(" {}", self.words.get(&format!("enchantment.level.{level}")).cloned().unwrap_or_else(|| level.to_string())) };
        format!("§{color}{said}{level}")
    }

    /// PotionContents.addPotionTooltip; `scale`: how much of the time.
    fn effect_lines(&self, list: &[(i32, i32, i32)], scale: f32, out: &mut Vec<String>) {
        if list.is_empty() {
            out.push(format!("§7{}", self.word("effect.none")));
        }
        let name = |id: i32| self.effects.get(id as usize).map_or("", String::as_str);
        for &(id, time, level) in list {
            let mut line = self.word(&format!("effect.minecraft.{}", name(id)));
            if level > 0 {
                let potency = self.words.get(&format!("potion.potency.{level}")).cloned().unwrap_or_else(|| self.word(&format!("enchantment.level.{}", level + 1)));
                line = self.says("potion.withAmplifier", &[line, potency]);
            }
            // As long as it lasts, where it isn't over at once.
            let ticks = if time < 0 { time } else { (time as f32 * scale) as i32 };
            if ticks < 0 {
                line = self.says("potion.withDuration", &[line, self.word("effect.duration.infinite")]);
            } else if ticks > 20 {
                let s = ticks / 20;
                let t = if s >= 3600 { format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) };
                line = self.says("potion.withDuration", &[line, t]);
            }
            out.push(format!("§{}{line}", if HARMFUL.contains(&id) { 'c' } else { '9' }));
        }
        let mut first = true;
        for &(id, _, level) in list {
            let (attribute, amount, way) = match name(id) {
                "speed" => ("movement_speed", 0.2, 2),
                "slowness" => ("movement_speed", -0.15, 2),
                "haste" => ("attack_speed", 0.1, 2),
                "mining_fatigue" => ("attack_speed", -0.1, 2),
                "strength" => ("attack_damage", 3.0, 0),
                "weakness" => ("attack_damage", -4.0, 0),
                "jump_boost" => ("safe_fall_distance", 1.0, 0),
                "health_boost" => ("max_health", 4.0, 0),
                "absorption" => ("max_absorption", 4.0, 0),
                "luck" => ("luck", 1.0, 0),
                "unluck" => ("luck", -1.0, 0),
                "invisibility" => ("waypoint_transmit_range", -1.0, 2),
                _ => continue,
            };
            if std::mem::take(&mut first) {
                out.extend([String::new(), format!("§5{}", self.word("potion.whenDrank"))]);
            }
            let amount = amount * f64::from(level + 1);
            let shown = figure(amount.abs() * if way == 0 { 1.0 } else { 100.0 });
            let (kind, color) = if amount > 0.0 { ("plus", '9') } else { ("take", 'c') };
            out.push(format!("§{color}{}", self.says(&format!("attribute.modifier.{kind}.{way}"), &[shown, self.word(&format!("attribute.name.{attribute}"))])));
        }
    }

    /// FireworkExplosion.addAdditionalTooltip.
    fn bang(&self, e: &FireworkExplosion, indent: &str, out: &mut Vec<String>) {
        let word = |k: &str| self.word(&format!("item.minecraft.firework_star.{k}"));
        let colors = |l: &[i32]| l.iter().map(|c| DYES.iter().find(|d| d.1 == *c).map_or_else(|| word("custom_color"), |d| word(d.0))).collect::<Vec<_>>().join(", ");
        if !e.colors.is_empty() {
            out.push(format!("§7{indent}{}", colors(&e.colors)));
        }
        if !e.fade.is_empty() {
            out.push(format!("§7{indent}{} {}", word("fade_to"), colors(&e.fade)));
        }
        for (on, k) in [(e.trail, "trail"), (e.twinkle, "flicker")] {
            if on {
                out.push(format!("§7{indent}{}", word(k)));
            }
        }
    }

    /// ItemStack.addAttributeTooltips, where the stack has its own.
    fn attributes(&self, bytes: &[u8], out: &mut Vec<String>) -> Result<(), horizon_protocol::Error> {
        const SLOTS: [&str; 11] = ["any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body", "saddle"];
        let mut r = Reader::new(bytes);
        let mut list = Vec::new();
        for _ in 0..r.count(1024)? {
            let (attribute, id, amount, way, slot) = (r.varint()?, r.string(32767)?, r.f64()?, r.varint()?, r.varint()?);
            // Shown as usual, not at all, or as it says.
            let own = match r.varint()? {
                0 => None,
                1 => Some(None),
                _ => Some(Some(r.nbt()?)),
            };
            list.push((attribute, id, amount, way, slot, own));
        }
        for (n, slot) in SLOTS.iter().enumerate() {
            let mut first = true;
            for (attribute, id, amount, way, _, own) in list.iter().filter(|m| m.4 == n as i32) {
                let name = self.attributes.get(*attribute as usize).map_or("", String::as_str);
                let line = match own {
                    Some(None) => continue,
                    Some(Some(t)) => rich(t, self.words),
                    None => {
                        // With the player's own: a hand strikes for 1, four times a second.
                        let base = match id.as_str() {
                            "minecraft:base_attack_damage" => Some(1.0),
                            "minecraft:base_attack_speed" => Some(4.0),
                            _ => None,
                        };
                        let v = amount + base.unwrap_or(0.0);
                        let shown = v * if *way != 0 { 100.0 } else if name == "knockback_resistance" { 10.0 } else { 1.0 };
                        let kind = match base {
                            Some(_) => "equals",
                            None if *amount > 0.0 => "plus",
                            None if *amount < 0.0 => "take",
                            None => continue,
                        };
                        let shown = if base.is_some() { figure(shown) } else { figure(shown.abs()) };
                        let line = self.says(&format!("attribute.modifier.{kind}.{way}"), &[shown, self.word(&format!("attribute.name.{name}"))]);
                        match (base, name) {
                            (Some(_), _) => format!("§2 {line}"),
                            (_, "gravity" | "scale" | "waypoint_transmit_range" | "waypoint_receive_range") => format!("§7{line}"),
                            (_, "burning_time" | "fall_damage_multiplier") => format!("§{}{line}", if *amount > 0.0 { 'c' } else { '9' }),
                            _ => format!("§{}{line}", if *amount > 0.0 { '9' } else { 'c' }),
                        }
                    }
                };
                if std::mem::take(&mut first) {
                    out.extend([String::new(), format!("§7{}", self.word(&format!("item.modifiers.{slot}")))]);
                }
                out.push(line);
            }
        }
        Ok(())
    }

    /// The box over an item. `creative`: it is offered there.
    pub fn lines(&self, s: &Stack, creative: bool) -> Vec<String> {
        let hidden = match s.component(c::TOOLTIP_DISPLAY) {
            Some(Component::TooltipDisplay { hide: true, .. }) => return Vec::new(),
            Some(Component::TooltipDisplay { hidden, .. }) => hidden.as_slice(),
            _ => &[],
        };
        let shows = |kind: i32| !hidden.contains(&kind);
        let part = |kind: i32| s.component(kind).filter(|_| shows(kind));
        let key = self.key(s);
        let kind = self.uses.get(s.item as usize);
        let mut out = vec![self.name(s)];
        if let Some(u) = kind {
            out.extend(u.about.iter().cloned());
        }
        if key == "painting" && shows(c::PAINTING_VARIANT) {
            if let Some(n) = part(c::PAINTING_VARIANT).and_then(|p| named(p, look::PAINTING)) {
                let at = format!("painting.{}", n.replace(':', "."));
                for (k, color) in [("title", 'e'), ("author", '7')] {
                    out.extend(self.words.get(&format!("{at}.{k}")).map(|w| format!("§{color}{w}")));
                }
                if let Some([w, h]) = PAINTINGS.get().and_then(|p| p.get(short(&n))) {
                    out.push(self.says("painting.dimensions", &[w.to_string(), h.to_string()]));
                }
            } else if creative {
                out.push(format!("§7{}", self.word("painting.random")));
            }
        }
        let number = |kind: i32| match s.component(kind) {
            Some(Component::Raw(b)) => Reader::new(b).varint().ok(),
            Some(Component::Int(n)) => Some(*n),
            _ => None,
        };
        if let Some(p) = number(c::TROPICAL_FISH_PATTERN).filter(|_| shows(c::TROPICAL_FISH_PATTERN)).and_then(|p| FISH.iter().find(|f| f.1 == p)) {
            let (base, over) = (number(c::TROPICAL_FISH_BASE_COLOR).unwrap_or(0), number(c::TROPICAL_FISH_PATTERN_COLOR).unwrap_or(0));
            if let Some(n) = COMMON_FISH.iter().position(|f| *f == (p.0, base, over)) {
                out.push(format!("§7§o{}", self.word(&format!("entity.minecraft.tropical_fish.predefined.{n}"))));
            } else {
                out.push(format!("§7§o{}", self.word(&format!("entity.minecraft.tropical_fish.type.{}", p.0))));
                let color = |d: i32| self.word(&format!("color.minecraft.{}", DYES[d as usize & 15].0));
                out.push(format!("§7§o{}{}", color(base), if base == over { String::new() } else { format!(", {}", color(over)) }));
            }
        }
        if shows(c::INSTRUMENT) && (key == "goat_horn" || s.component(c::INSTRUMENT).is_some()) {
            let n = s.component(c::INSTRUMENT).and_then(|p| named(p, look::INSTRUMENT)).unwrap_or_else(|| "minecraft:ponder_goat_horn".into());
            out.push(format!("§7{}", self.word(&format!("instrument.{}", n.replace(':', ".")))));
        }
        if let Some(Component::Int(id)) = part(c::MAP_ID)
            && s.component(c::CUSTOM_NAME).is_none()
            && s.component(c::MAP_POST_PROCESSING).is_none()
        {
            out.push(format!("§7{}", self.says("filled_map.id", &[id.to_string()])));
        }
        if matches!(part(c::MAP_POST_PROCESSING), Some(Component::Int(0))) {
            out.push(format!("§7{}", self.word("filled_map.locked")));
        }
        let hive = matches!(key, "beehive" | "bee_nest");
        if shows(c::BEES) && (hive || s.component(c::BEES).is_some()) {
            let n = number(c::BEES).unwrap_or(0);
            out.push(format!("§7{}", self.says("container.beehive.bees", &[n.to_string(), "3".into()])));
        }
        if part(c::CONTAINER_LOOT).is_some() {
            out.push(self.word("item.container.loot_table.unknown"));
        }
        if let Some(Component::Raw(b)) = part(c::CONTAINER) {
            let list = contents(b);
            for s in list.iter().take(5) {
                let name = match s.component(c::CUSTOM_NAME) {
                    Some(Component::Text(t)) => rich_in(t, self.words, 'f', true),
                    _ => self.own_name(s),
                };
                out.push(self.says("item.container.item_count", &[name + "§r", s.count.to_string()]));
            }
            if list.len() > 5 {
                out.push(format!("§o{}", self.says("item.container.more_items", &[(list.len() - 5).to_string()])));
            }
        }
        if let Some(Component::BannerPatterns(list)) = part(c::BANNER_PATTERNS) {
            for (p, d) in list.iter().take(6) {
                let Some(n) = look::name(look::BANNER, *p) else { continue };
                out.push(format!("§7{}", self.word(&format!("block.minecraft.banner.{}.{}", short(&n), DYES[*d as usize & 15].0))));
            }
        }
        if let Some(Component::Raw(b)) = part(c::POT_DECORATIONS) {
            let mut r = Reader::new(b);
            let sides: Vec<Option<Stack>> = (0..4).map_while(|_| Some(if r.bool().ok()? { Some(Template::read(&mut r).ok()?) } else { None })).collect();
            if sides.iter().any(Option::is_some) {
                out.push(String::new());
                for side in &sides {
                    let name = side.as_ref().map_or_else(|| self.word("item.minecraft.brick"), |s| self.own_name(s));
                    out.push(format!("§7{name}"));
                }
            }
        }
        if let Some(Component::WrittenBook(b)) = part(c::WRITTEN_BOOK_CONTENT) {
            if !b.author.trim().is_empty() {
                out.push(format!("§7{}", self.says("book.byAuthor", std::slice::from_ref(&b.author))));
            }
            out.push(format!("§7{}", self.word(&format!("book.generation.{}", b.generation))));
        }
        if let Some(Component::Stacks(list)) = part(c::CHARGED_PROJECTILES) {
            for same in list.chunk_by(|a, b| a == b) {
                let name = self.name(&same[0]);
                out.push(if same.len() == 1 {
                    self.says("item.minecraft.crossbow.projectile.single", &[format!("[{name}§r]")])
                } else {
                    self.says("item.minecraft.crossbow.projectile.multiple", &[same.len().to_string(), format!("[{name}§r]")])
                });
                // And what there is to say of it, further in.
                out.extend(self.lines(&same[0], false).into_iter().skip(1).map(|l| format!("  §7{l}")));
            }
        }
        if shows(c::FIREWORKS) {
            let own = match s.component(c::FIREWORKS) {
                Some(Component::Fireworks { flight, explosions }) => Some((*flight, explosions.as_slice())),
                _ => (key == "firework_rocket").then_some((1, [].as_slice())),
            };
            if let Some((flight, bangs)) = own {
                if flight > 0 {
                    out.push(format!("§7{}", self.says("item.minecraft.firework_rocket.flight_duration", &[flight.to_string()])));
                }
                for same in bangs.chunk_by(|a, b| a == b) {
                    let shape = self.shape(&same[0]);
                    out.push(format!("§7{}", match same.len() {
                        1 => self.says("item.minecraft.firework_rocket.single_star", &[shape]),
                        n => self.says("item.minecraft.firework_rocket.multiple_stars", &[n.to_string(), shape]),
                    }));
                    self.bang(&same[0], "  ", &mut out);
                }
            }
        }
        if let Some(Component::FireworkExplosion(e)) = part(c::FIREWORK_EXPLOSION) {
            out.push(format!("§7{}", self.shape(e)));
            self.bang(e, "", &mut out);
        }
        if let Some(p @ Component::Potion { .. }) = part(c::POTION_CONTENTS) {
            let scale = match (s.component(c::POTION_DURATION_SCALE), key) {
                (Some(Component::Raw(b)), _) => Reader::new(b).f32().unwrap_or(1.0),
                (_, "lingering_potion") => 0.25,
                (_, "tipped_arrow") => 0.125,
                _ => 1.0,
            };
            self.effect_lines(&effects(p), scale, &mut out);
        }
        if let Some(Component::Trim { material, pattern }) = part(c::TRIM)
            && let Some((m, p)) = look::name(look::MATERIAL, *material).zip(look::name(look::PATTERN, *pattern))
        {
            out.push(format!("§7{}", self.word("item.minecraft.smithing_template.upgrade")));
            let ink = trim_color(short(&m));
            for (k, n) in [("pattern", &p), ("material", &m)] {
                out.push(format!(" {ink}{}", self.word(&format!("trim_{k}.{}", n.replace(':', ".")))));
            }
        }
        for kind in [c::STORED_ENCHANTMENTS, c::ENCHANTMENTS] {
            if let Some(Component::Enchantments(list)) = part(kind) {
                let mut list = list.clone();
                list.sort_by_key(|(id, _)| self.enchantments.get(*id as usize).and_then(|n| ORDER.iter().position(|o| *o == short(n))).unwrap_or(ORDER.len()));
                out.extend(list.iter().map(|(id, level)| self.enchantment(*id, *level)));
            }
        }
        if part(c::DYED_COLOR).is_some() {
            out.push(format!("§7§o{}", self.word("item.dyed")));
        }
        if let Some(Component::Lore(lines)) = part(c::LORE) {
            out.extend(lines.iter().map(|l| rich_in(l, self.words, '5', true)));
        }
        if let Some(Component::Raw(b)) = part(c::SULFUR_CUBE_CONTENT)
            && let Ok(inside) = Template::read(&mut Reader::new(b))
        {
            out.push(format!("§7§o{}", self.says("entity.minecraft.sulfur_cube.content", &[self.name(&inside)])));
        }
        match part(c::ATTRIBUTE_MODIFIERS) {
            Some(Component::Raw(b)) => {
                let _ = self.attributes(b, &mut out);
            }
            _ if shows(c::ATTRIBUTE_MODIFIERS) && !s.removed.contains(&c::ATTRIBUTE_MODIFIERS) => out.extend(kind.into_iter().flat_map(|u| u.says.iter().cloned())),
            _ => {}
        }
        if part(c::INTANGIBLE_PROJECTILE).is_some() {
            out.push(format!("§7{}", self.word("item.intangible")));
        }
        if part(c::UNBREAKABLE).is_some() {
            out.push(format!("§9{}", self.word("item.unbreakable")));
        }
        if shows(c::OMINOUS_BOTTLE_AMPLIFIER) && (key == "ominous_bottle" || s.component(c::OMINOUS_BOTTLE_AMPLIFIER).is_some()) {
            let level = number(c::OMINOUS_BOTTLE_AMPLIFIER).unwrap_or(0);
            self.effect_lines(&[(30, 120_000, level)], 1.0, &mut out);
        }
        if creative && let Some(Component::StewEffects(list)) = part(c::SUSPICIOUS_STEW_EFFECTS) {
            let list: Vec<_> = list.iter().map(|(id, time)| (*id, *time, 0)).collect();
            self.effect_lines(&list, 1.0, &mut out);
        }
        if hive && shows(c::BLOCK_STATE) {
            let mut honey = "0".to_string();
            if let Some(Component::Raw(b)) = s.component(c::BLOCK_STATE) {
                let mut r = Reader::new(b);
                for _ in 0..r.count(64).unwrap_or(0) {
                    let (Ok(k), Ok(v)) = (r.string(256), r.string(256)) else { break };
                    if k == "honey_level" {
                        honey = v;
                    }
                }
            }
            out.push(format!("§7{}", self.says("container.beehive.honey", &[honey, "5".into()])));
        }
        out
    }

    fn shape(&self, e: &FireworkExplosion) -> String {
        self.word(&format!("item.minecraft.firework_star.shape.{}", ["small_ball", "large_ball", "star", "creeper", "burst"][e.shape.clamp(0, 4) as usize]))
    }
}

/// What a shulker box and the like hold (ItemContainerContents).
pub fn contents(bytes: &[u8]) -> Vec<Stack> {
    let mut r = Reader::new(bytes);
    let mut out = Vec::new();
    for _ in 0..r.count(256).unwrap_or(0) {
        match r.bool() {
            Ok(true) => match Template::read(&mut r) {
                Ok(s) => out.push(s),
                Err(_) => break,
            },
            Ok(false) => {}
            Err(_) => break,
        }
    }
    out
}

/// The colour a trim's material is written in.
fn trim_color(material: &str) -> &'static str {
    match material {
        "amethyst" => "§#9A5CC6",
        "copper" => "§#B4684D",
        "diamond" => "§#6EECD2",
        "emerald" => "§#11A036",
        "gold" => "§#DEB12D",
        "iron" => "§#ECECEC",
        "lapis" => "§#416E97",
        "netherite" => "§#625859",
        "quartz" => "§#E3D4C4",
        "redstone" => "§#971607",
        "resin" => "§#FC7812",
        _ => "§7",
    }
}

/// A stack of the creative inventory, as the server's lists number things; none if it doesn't have them.
pub fn made(item: u16, more: &Extra) -> Option<Stack> {
    let mut s = Stack::new(i32::from(item), 1);
    let mut add = |kind: i32, part: Component| s.added.push((kind, part));
    match more {
        Extra::None => {}
        Extra::Potion(p) => add(c::POTION_CONTENTS, Component::Potion { potion: Some(i32::from(*p)), color: None, rest: Vec::new() }),
        Extra::Painting(n) => add(c::PAINTING_VARIANT, Component::PaintingVariant(look::find(look::PAINTING, n)?)),
        Extra::Flight(n) => add(c::FIREWORKS, Component::Fireworks { flight: i32::from(*n), explosions: Vec::new() }),
        Extra::Horn(n) => add(c::INSTRUMENT, Component::Instrument(look::find(look::INSTRUMENT, n)?)),
        Extra::Stew(effect, time) => add(c::SUSPICIOUS_STEW_EFFECTS, Component::StewEffects(vec![(i32::from(*effect), i32::from(*time))])),
        Extra::Omen(n) => add(c::OMINOUS_BOTTLE_AMPLIFIER, Component::Int(i32::from(*n))),
        Extra::Book(n, level) => add(c::STORED_ENCHANTMENTS, Component::Enchantments(vec![(look::find(look::ENCHANTMENT, n)?, i32::from(*level))])),
        Extra::Banner(list) => {
            let list = list.iter().map(|(d, p)| Some((look::find(look::BANNER, p)?, DYES.iter().position(|o| o.0 == d)? as i32))).collect::<Option<Vec<_>>>()?;
            add(c::BANNER_PATTERNS, Component::BannerPatterns(list));
            let key = |s: &str| horizon_core::nbt::JavaString::from(s);
            let name = horizon_core::nbt::Tag::Compound([(key("translate"), horizon_core::nbt::Tag::String(key("block.minecraft.ominous_banner")))].into_iter().collect());
            add(c::ITEM_NAME, Component::Text(name));
            add(c::RARITY, Component::Int(1));
            add(c::TOOLTIP_DISPLAY, Component::TooltipDisplay { hide: false, hidden: vec![c::BANNER_PATTERNS] });
        }
    }
    Some(s)
}
