//! What screens have besides slots: a villager's offers, the stonecutter's and the loom's choices,
//! the beacon's powers, enchanting's offers, the anvil's name. All are buttons the cursor can be on.

use horizon_protocol::packets::play::{self, NetOffer, Serverbound};
use horizon_protocol::item::Stack;
use horizon_protocol::text::format_java;
use horizon_protocol::packets::recipes::{HolderSet, SlotDisplay, UpdateRecipes};

use crate::cookbook::Leaf;
use crate::math::Random;
use crate::pack::Item;
use crate::screen::{Menu, Names, seen};
use crate::ui::{Canvas, INK, WHITE};

/// The kinds of screen that have buttons.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Station {
    Enchanting,
    Stonecutter,
    Loom,
    Merchant,
    Beacon,
    Anvil,
}

/// What a press does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    /// The server's button of this number.
    Button(i32),
    Trade(usize),
    Rename,
    /// A beacon's power: an effect, and whether it is the second.
    Power(i32, bool),
    Confirm,
    Cancel,
    /// The recipe book's.
    Book(Leaf),
}

pub struct Button {
    pub at: [f32; 4],
    pub act: Act,
    pub on: bool,
}

/// What a press leads to.
pub enum Pressed {
    Nothing,
    Send(Serverbound),
    /// Send it, and close the screen.
    Last(Option<Serverbound>),
    /// A name is wanted.
    Type(String),
    /// What to look for in the recipe book.
    Search(String),
}

/// What a screen's buttons depend on.
#[derive(Default)]
pub struct State {
    pub offers: Vec<NetOffer>,
    /// The villager's, with what it has learnt, if that shows.
    pub level: i32,
    pub xp: i32,
    pub learns: bool,
    /// That is part of the title by now.
    pub named: bool,
    pub chosen: usize,
    /// The first row shown.
    pub row: usize,
    pub name: String,
    /// The beacon's powers as chosen here.
    pub powers: [Option<i32>; 2],
}

/// The stonecutter's recipes: what goes in, what comes out.
pub type Cuts = Vec<(Vec<i32>, i32)>;

pub fn cuts(p: UpdateRecipes) -> Cuts {
    let out = |d: &SlotDisplay| match d {
        SlotDisplay::Item(i) => Some(*i),
        SlotDisplay::ItemStack(s) => Some(s.item),
        _ => None,
    };
    let list = p.stonecutter.iter().filter_map(|(i, d)| if let HolderSet::Items(items) = i { Some((items.clone(), out(d)?)) } else { None });
    list.collect()
}

/// Patterns any banner may have, in the game's order (the tag no_item_required).
const PATTERNS: [&str; 32] = [
    "square_bottom_left", "square_bottom_right", "square_top_left", "square_top_right", "stripe_bottom", "stripe_top", "stripe_left", "stripe_right", "stripe_center", "stripe_middle", "stripe_downright",
    "stripe_downleft", "small_stripes", "cross", "straight_cross", "triangle_bottom", "triangle_top", "triangles_bottom", "triangles_top", "diagonal_left", "diagonal_up_right", "diagonal_up_left",
    "diagonal_right", "circle", "rhombus", "half_vertical", "half_horizontal", "half_vertical_right", "half_horizontal_bottom", "border", "gradient", "gradient_up",
];

fn patterns(m: &Menu, items: &[Item]) -> Vec<&'static str> {
    if m.slots[0].is_none() || m.slots[1].is_none() {
        return Vec::new();
    }
    let Some(s) = &m.slots[2] else { return PATTERNS.to_vec() };
    match items.get(s.item as usize).and_then(|i| i.key.strip_suffix("_banner_pattern")) {
        Some("field_masoned") => vec!["bricks"],
        Some("bordure_indented") => vec!["curly_border"],
        Some("flower") => vec!["flower"],
        Some("creeper") => vec!["creeper"],
        Some("skull") => vec!["skull"],
        Some("mojang") => vec!["mojang"],
        Some("globe") => vec!["globe"],
        Some("piglin") => vec!["piglin"],
        Some("flow") => vec!["flow"],
        Some("guster") => vec!["guster"],
        _ => Vec::new(),
    }
}

fn cut_choices(m: &Menu, cuts: &Cuts) -> Vec<i32> {
    let Some(s) = &m.slots[0] else { return Vec::new() };
    cuts.iter().filter(|c| c.0.contains(&s.item)).map(|c| c.1).collect()
}

/// BeaconBlockEntity.BEACON_EFFECTS, by their numbers.
const POWERS: [&[i32]; 4] = [&[0, 2], &[10, 7], &[4], &[9]];

/// How many rows there are, and how many show.
fn rows(m: &Menu, items: &[Item], cuts: &Cuts) -> (usize, usize) {
    match m.station() {
        Some(Station::Merchant) => (m.state_of.offers.len(), 7),
        Some(Station::Stonecutter) => (cut_choices(m, cuts).len().div_ceil(4), 3),
        Some(Station::Loom) => (patterns(m, items).len().div_ceil(4), 4),
        _ => (0, 1),
    }
}

pub fn buttons(m: &Menu, items: &[Item], cuts: &Cuts) -> Vec<Button> {
    let s = &m.state_of;
    let (all, shown) = rows(m, items, cuts);
    let row = s.row.min(all.saturating_sub(shown));
    let grid = |n: usize, x: f32, y: f32, w: f32, h: f32, shown: usize| -> Vec<Button> {
        (row * 4..n.min((row + shown) * 4)).map(|i| Button { at: [x + (i % 4) as f32 * w, y + (i / 4 - row) as f32 * h, w, h], act: Act::Button(i as i32), on: true }).collect()
    };
    match m.station() {
        None => Vec::new(),
        Some(Station::Enchanting) => (0..3).map(|i| Button { at: [60.0, 14.0 + i as f32 * 19.0, 108.0, 19.0], act: Act::Button(i), on: m.data[i as usize] > 0 }).collect(),
        Some(Station::Stonecutter) => grid(cut_choices(m, cuts).len(), 52.0, 15.0, 16.0, 18.0, shown),
        Some(Station::Loom) => grid(patterns(m, items).len(), 60.0, 13.0, 14.0, 14.0, shown),
        Some(Station::Merchant) => (row..all.min(row + shown)).map(|i| Button { at: [5.0, 18.0 + (i - row) as f32 * 20.0, 88.0, 20.0], act: Act::Trade(i), on: true }).collect(),
        Some(Station::Anvil) => vec![Button { at: [59.0, 20.0, 110.0, 16.0], act: Act::Rename, on: m.slots[0].is_some() }],
        Some(Station::Beacon) => {
            let levels = m.data[0];
            let mut out = Vec::new();
            for (tier, list) in POWERS.iter().enumerate().take(3) {
                let wide = list.len() as f32 * 22.0 + (list.len() - 1) as f32 * 2.0;
                for (i, e) in list.iter().enumerate() {
                    out.push(Button { at: [76.0 + i as f32 * 24.0 - wide / 2.0, 22.0 + tier as f32 * 25.0, 22.0, 22.0], act: Act::Power(*e, false), on: (tier as i32) < levels });
                }
            }
            out.push(Button { at: [167.0 - 23.0, 47.0, 22.0, 22.0], act: Act::Power(9, true), on: levels > 3 });
            if let Some(p) = s.powers[0] {
                out.push(Button { at: [167.0 + 1.0, 47.0, 22.0, 22.0], act: Act::Power(p, true), on: levels > 3 });
            }
            out.push(Button { at: [164.0, 107.0, 22.0, 22.0], act: Act::Confirm, on: s.powers[0].is_some() && m.slots[0].is_some() });
            out.push(Button { at: [190.0, 107.0, 22.0, 22.0], act: Act::Cancel, on: true });
            out
        }
    }
}

/// Rolls a list on by a row, if there is more that way.
pub fn roll(m: &mut Menu, items: &[Item], cuts: &Cuts, by: i32) -> bool {
    let (all, shown) = rows(m, items, cuts);
    let to = (m.state_of.row as i32 + by).clamp(0, all.saturating_sub(shown) as i32) as usize;
    std::mem::replace(&mut m.state_of.row, to) != to
}

pub fn press(m: &mut Menu, act: Act) -> Pressed {
    match act {
        Act::Button(n) => Pressed::Send(Serverbound::ContainerButtonClick(play::ContainerButtonClick { container: m.id, button: n })),
        Act::Trade(n) => {
            m.state_of.chosen = n;
            Pressed::Send(Serverbound::SelectTrade(play::SelectTrade { item: n as i32 }))
        }
        Act::Rename => Pressed::Type(m.state_of.name.clone()),
        Act::Power(e, false) => {
            // The second can only be the first again, or regeneration.
            if m.state_of.powers[1].is_some_and(|p| p != 9) {
                m.state_of.powers[1] = Some(e);
            }
            m.state_of.powers[0] = Some(e);
            Pressed::Nothing
        }
        Act::Power(e, true) => {
            m.state_of.powers[1] = Some(e);
            Pressed::Nothing
        }
        Act::Confirm => Pressed::Last(Some(Serverbound::SetBeacon(play::SetBeacon { primary: m.state_of.powers[0], secondary: m.state_of.powers[1] }))),
        Act::Cancel => Pressed::Last(None),
        Act::Book(_) => Pressed::Nothing,
    }
}

/// EnchantmentNames' words.
const RUNES: [&str; 62] = [
    "the", "elder", "scrolls", "klaatu", "berata", "niktu", "xyzzy", "bless", "curse", "light", "darkness", "fire", "air", "earth", "water", "hot", "dry", "cold", "wet", "ignite", "snuff", "embiggen",
    "twist", "shorten", "stretch", "fiddle", "destroy", "imbue", "galvanize", "enchant", "free", "limited", "range", "of", "towards", "inside", "sphere", "cube", "self", "other", "ball", "mental",
    "physical", "grow", "shrink", "demon", "elemental", "spirit", "animal", "creature", "beast", "humanoid", "undead", "fresh", "stale", "phnglui", "mglwnafh", "cthulhu", "rlyeh", "wgahnagl",
    "fhtagn", "baguette",
];

fn runes(r: &mut Random) -> String {
    let words: Vec<&str> = (0..r.below(2) + 3).map(|_| RUNES[r.below(62) as usize]).collect();
    words.join(" ").chars().map(|c| if c == ' ' { c } else { char::from_u32(0xE000 + c as u32).unwrap_or(c) }).collect()
}

/// The box about an offer to enchant (EnchantmentScreen.extractRenderState).
pub fn offer(m: &Menu, n: usize, names: &Names) -> Vec<String> {
    let (cost, lapis) = (m.data[n], n as i32 + 1);
    let Some(e) = usize::try_from(m.data[4 + n]).ok().and_then(|e| names.enchantments.get(e)).filter(|_| cost > 0) else { return Vec::new() };
    let word = |key: &str, with: String| format_java(names.words.get(key).map_or(key, |w| w), &[with]);
    let many = |key: &str, n: i32| word(&format!("container.enchant.{key}.{}", if n == 1 { "one" } else { "many" }), n.to_string());
    let mut name = word(&format!("enchantment.{}", e.replace(':', ".")), String::new());
    let level = m.data[7 + n];
    if level != 1 || !crate::tooltip::only_once(e) {
        name += &format!(" {}", word(&format!("enchantment.level.{level}"), String::new()));
    }
    let mut out = vec![word("container.enchant.clue", name)];
    if !names.creative {
        out.push(String::new());
        if names.level < cost {
            out.push(format!("§c{}", word("container.enchant.level.requirement", cost.to_string())));
        } else {
            let enough = m.slots[1].as_ref().map_or(0, |s| s.count) >= lapis;
            out.push(format!("{}{}", if enough { "§7" } else { "§c" }, many("lapis", lapis)));
            out.push(format!("§7{}", many("level", lapis)));
        }
    }
    out
}

/// Draws the buttons; `here` is the one the cursor is on.
pub fn draw(m: &Menu, c: &mut Canvas, names: &Names, cuts: &Cuts, effects: &[String], x: f32, y: f32, here: Option<usize>) {
    let Some(station) = m.station() else { return };
    let list = buttons(m, names.uses, cuts);
    let (all, shown) = rows(m, names.uses, cuts);
    let icon = |item: i32, count: i32| crate::ui::Stack::plain(item, count);
    // How far down a list is, along its bar.
    let along = |long: f32| if all > shown { m.state_of.row.min(all - shown) as f32 / (all - shown) as f32 * long } else { 0.0 };
    let bar = |name: &str| format!("container/{name}/scroller{}", if all > shown { "" } else { "_disabled" });
    let choices = if station == Station::Stonecutter { cut_choices(m, cuts) } else { Vec::new() };
    let flags = if station == Station::Loom { patterns(m, names.uses) } else { Vec::new() };
    match station {
        Station::Stonecutter => c.sprite(&bar("stonecutter"), x + 119.0, y + 15.0 + along(41.0)),
        Station::Loom => {
            c.sprite(&bar("loom"), x + 119.0, y + 13.0 + along(41.0));
            let layers = |s: &Stack| crate::look::get(crate::look::of(s)).map_or(Vec::new(), |l| l.patterns.clone());
            if m.slots[0].as_ref().is_some_and(|s| layers(s).len() >= 6) {
                c.sprite("container/loom/error", x + 138.0, y + 52.0);
            }
            // What it will be, as big as a banner is.
            if let Some(s) = &m.slots[3] {
                let ground = names.uses.get(s.item as usize).and_then(|u| crate::fixtures::dye_called(u.key.strip_suffix("_banner")?)).unwrap_or([255; 3]);
                for (name, [r, g, b]) in std::iter::once(("base".to_string(), ground)).chain(layers(s)) {
                    c.sprite_color(&format!("banner/{}", name.trim_start_matches("minecraft:")), x + 141.0, y + 8.0, [r, g, b, 255]);
                }
            }
        }
        Station::Merchant => {
            if all > shown {
                c.sprite(&bar("villager"), x + 94.0, y + 18.0 + along(113.0));
            }
            let w = c.width("Trades");
            c.plain("Trades", x + 53.0 - (w / 2.0).floor(), y + 6.0, INK);
            let s = &m.state_of;
            if s.learns && s.level < 5 {
                // MerchantScreen.extractProgressBar, VillagerData.NEXT_LEVEL_XP_THRESHOLDS.
                let steps = [0, 10, 70, 150, 250];
                let (bx, by) = (x + 136.0, y + 16.0);
                c.sprite("container/villager/experience_bar_background", bx, by);
                if s.level > 0 && s.xp >= steps[s.level as usize - 1] {
                    let from = steps[s.level as usize - 1];
                    let each = 102.0 / (steps[s.level as usize] - from) as f32;
                    let done = (each * (s.xp - from) as f32).floor().min(102.0);
                    c.part("container/villager/experience_bar_current", 0.0, 0.0, done, 5.0, bx, by);
                    if let Some(o) = s.offers.get(s.chosen).filter(|_| m.slots[2].is_some()) {
                        let more = (o.xp as f32 * each).floor().min(102.0 - done);
                        c.part("container/villager/experience_bar_result", done, 0.0, more, 5.0, bx + done, by);
                    }
                }
            }
        }
        Station::Beacon => {
            c.centred_at("Primary Power", x + 62.0, y + 10.0, [224, 224, 224, 255]);
            c.centred_at("Secondary Power", x + 169.0, y + 10.0, [224, 224, 224, 255]);
            for (i, key) in ["netherite_ingot", "emerald", "diamond", "gold_ingot", "iron_ingot"].iter().enumerate() {
                let at = [20.0, 41.0, 41.0 + 22.0, 42.0 + 44.0, 42.0 + 66.0][i];
                if let Some(item) = names.uses.iter().position(|u| u.key == *key) {
                    c.item(icon(item as i32, 1), x + at, y + 109.0);
                }
            }
        }
        _ => {}
    }
    let mut random = None;
    for (i, b) in list.iter().enumerate() {
        let hot = here == Some(i);
        let [bx, by, w, h] = [x + b.at[0], y + b.at[1], b.at[2], b.at[3]];
        match (station, b.act) {
            (Station::Stonecutter, Act::Button(n)) => {
                let look = if m.data[0] == n { "recipe_selected" } else if hot { "recipe_highlighted" } else { "recipe" };
                c.sprite(&format!("container/stonecutter/{look}"), bx, by);
                if let Some(item) = choices.get(n as usize) {
                    c.item(icon(*item, 1), bx, by + 1.0);
                }
            }
            (Station::Loom, Act::Button(n)) => {
                let look = if m.data[0] == n { "pattern_selected" } else if hot { "pattern_highlighted" } else { "pattern" };
                c.sprite(&format!("container/loom/{look}"), bx, by);
                c.rect(bx + 4.5, by + 2.0, 5.0, 10.0, [0x47, 0x4F, 0x52, 255]);
                if let Some(name) = flags.get(n as usize) {
                    c.scaled(bx + 4.5, by + 2.0, 0.25, 0.0, |c| c.sprite(&format!("banner/{name}"), 0.0, 0.0));
                }
            }
            (Station::Merchant, Act::Trade(n)) => {
                let Some(o) = m.state_of.offers.get(n) else { continue };
                let look = if hot || m.state_of.chosen == n { "widget/button_highlighted" } else { "widget/button" };
                c.stretched(look, bx, by, w, h, WHITE);
                // MerchantOffer.getCostA: dearer with demand, cheaper for friends.
                let base = o.cost_a.count;
                let more = ((base * o.demand) as f32 * o.price_multiplier).floor().max(0.0) as i32;
                let cost = (base + more + o.special_price).clamp(1, 64);
                let at = by + 1.0;
                if cost == base {
                    c.item(icon(o.cost_a.item, cost), bx + 5.0, at);
                } else {
                    // What it was, struck out, and what it is.
                    c.item_count(icon(o.cost_a.item, 1), bx + 5.0, at, Some(&base.to_string()));
                    let t = cost.to_string();
                    c.text(&t, bx + 19.0 + 17.0 - c.width(&t), at + 9.0, WHITE);
                    c.sprite("container/villager/discount_strikethrough", bx + 12.0, at + 12.0);
                }
                if let Some(b) = &o.cost_b {
                    c.item(icon(b.item, b.count), bx + 35.0, at);
                }
                let gone = o.out_of_stock || o.uses >= o.max_uses;
                c.sprite(if gone { "container/villager/trade_arrow_out_of_stock" } else { "container/villager/trade_arrow" }, bx + 55.0, by + 5.0);
                c.item(seen(&o.result), bx + 68.0, at);
            }
            (Station::Anvil, _) => {
                c.sprite(if b.on { "container/anvil/text_field" } else { "container/anvil/text_field_disabled" }, bx, by);
                if b.on {
                    let blink = if hot && (c.now * 2.0) as i32 % 2 == 0 { "_" } else { "" };
                    c.text(&format!("{}{blink}", m.state_of.name), bx + 3.0, by + 4.0, WHITE);
                }
            }
            (Station::Beacon, act) => {
                let chosen = match act {
                    Act::Power(e, second) => m.state_of.powers[usize::from(second)] == Some(e),
                    _ => false,
                };
                let look = if !b.on { "button_disabled" } else if chosen { "button_selected" } else if hot { "button_highlighted" } else { "button" };
                c.sprite(&format!("container/beacon/{look}"), bx, by);
                match act {
                    Act::Power(e, _) => c.sprite(&format!("effect/{}", effects.get(e as usize).map_or("", |n| n)), bx + 2.0, by + 2.0),
                    Act::Confirm => c.sprite("container/beacon/confirm", bx + 2.0, by + 2.0),
                    _ => c.sprite("container/beacon/cancel", bx + 2.0, by + 2.0),
                }
            }
            (Station::Enchanting, Act::Button(n)) => {
                let cost = m.data[n as usize];
                if cost <= 0 {
                    c.sprite("container/enchanting_table/enchantment_slot_disabled", bx, by);
                    continue;
                }
                // Too dear for the player's levels, or too little lapis.
                let lapis = m.slots[1].as_ref().map_or(0, |s| s.count);
                let able = lapis > n && names.level >= cost || names.creative;
                let look = if !able { "enchantment_slot_disabled" } else if hot { "enchantment_slot_highlighted" } else { "enchantment_slot" };
                c.sprite(&format!("container/enchanting_table/{look}"), bx, by);
                c.sprite(&format!("container/enchanting_table/level_{}{}", n + 1, if able { "" } else { "_disabled" }), bx + 1.0, by + 1.0);
                // EnchantmentNames: words in letters nobody reads, the same ones for the same offers.
                let t = cost.to_string();
                let room = 86.0 - c.width(&t);
                let mut words = random.take().unwrap_or_else(|| {
                    let mut r = Random::new(i64::from(m.data[3]));
                    (0..n).for_each(|_| drop(runes(&mut r)));
                    r
                });
                let text = runes(&mut words);
                random = Some(words);
                let ink = if !able { [0x34, 0x2F, 0x25, 255] } else if hot { [255, 255, 128, 255] } else { [0x68, 0x5E, 0x4A, 255] };
                let mut left = room;
                let fits: String = text.chars().take_while(|l| { left -= c.width(l.encode_utf8(&mut [0; 4])); left >= 0.0 }).collect();
                for (i, l) in c.wrap(&fits, room).iter().take(2).enumerate() {
                    c.plain(l, bx + 20.0, by + 2.0 + i as f32 * 9.0, ink);
                }
                c.text(&t, bx + 106.0 - c.width(&t), by + 9.0, if able { [128, 255, 32, 255] } else { [64, 127, 16, 255] });
            }
            _ => {}
        }
    }
    if station == Station::Merchant && m.state_of.offers.get(m.state_of.chosen).is_some_and(|o| o.out_of_stock || o.uses >= o.max_uses) {
        c.sprite("container/villager/out_of_stock", x + 182.0, y + 35.0);
    }
}
