//! Item slots and the screens that show them, as Java lays them out: the player's inventory, the
//! creative one, and whatever the server opens. What a click does shows at once (`clicks.rs`); the
//! server has the last word.

use std::cell::{OnceCell, RefCell};
use std::sync::Arc;
use std::time::Instant;

use horizon_protocol::item::{Component, Stack, component};
use horizon_protocol::packets::play;

use crate::bundle;
use crate::cookbook::{self, Cookbook, Leaf};
use crate::clicks::{self, Clicks, Input, OUTSIDE};
use crate::maps::Maps;
use crate::pack::{Item, Tab, TabKind};
use crate::station::{self, Act, Cuts, Pressed, Station};
use crate::text::{Words, rich};
use crate::tome::Tome;
use crate::ui::{self, Canvas, HEIGHT, INK, WHITE, WIDTH};

pub type Slot = Option<Arc<Stack>>;

fn slot(stack: &Option<Stack>) -> Slot {
    stack.as_ref().filter(|s| s.count > 0).map(|s| Arc::new(s.clone()))
}

/// What the canvas needs to know of a stack.
pub fn seen(s: &Stack) -> ui::Stack {
    ui::Stack { item: s.item, count: s.count, worn: s.damage(), glint: shines(s), look: crate::look::of(s), full: crate::bundle::bar(s) }
}

/// Whether it has the enchanted sheen.
pub fn shines(s: &Stack) -> bool {
    if let Some(Component::Bool(b)) = s.component(component::ENCHANTMENT_GLINT_OVERRIDE) {
        return *b;
    }
    crate::pictures::shines(s.item)
        || matches!(s.component(component::ENCHANTMENTS), Some(Component::Enchantments(e)) if !e.is_empty())
        || s.component(component::LODESTONE_TRACKER).is_some()
}

/// What names and words screens need.
pub struct Names<'a> {
    pub items: &'a [String],
    pub uses: &'a [crate::pack::Item],
    pub words: &'a Words,
    /// The server's enchantments, in order.
    pub enchantments: &'a [String],
    pub effects: &'a [String],
    pub attributes: &'a [String],
    /// The player's levels, and whether they don't matter.
    pub level: i32,
    pub creative: bool,
    pub maps: &'a RefCell<Maps>,
}

/// Something with depth in a screen, drawn after what is flat.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Figure {
    /// The player, looking at the cursor.
    Me { to: (f32, f32) },
    /// An animal, by its number.
    Mount { id: i32, to: (f32, f32) },
    /// An armour stand with something on.
    Stand(Option<i32>),
    /// A map, with a sheet under it at this place from its corner.
    Map { id: i32, sheet: Option<(f32, f32)> },
    Tome,
}

/// A figure, where its middle (or corner) is, and how long a block (or a map's pixel) is there.
pub type Shown = (Figure, (f32, f32), f32);

/// The player's own slots, as container 0 numbers them: result and crafting 0..5, armour 5..9,
/// inventory 9..36, hotbar 36..45, off hand 45.
pub const HOTBAR: usize = 36;
pub const OFF_HAND: usize = 45;

/// The kinds of screen, by `minecraft:menu`'s numbers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Own,
    Rows(usize),
    Grid,
    Crafter,
    Anvil,
    Beacon,
    Furnace(&'static str),
    Brewing,
    Crafting,
    Enchanting,
    Grindstone,
    Hopper,
    Loom,
    Merchant,
    Shulker,
    Smithing,
    Cartography,
    Stonecutter,
    /// A horse or the like, with so many columns of chest.
    Mount(usize),
}

impl Kind {
    fn of(menu: i32) -> Kind {
        match menu {
            0..6 => Kind::Rows(menu as usize + 1),
            6 => Kind::Grid,
            7 => Kind::Crafter,
            8 => Kind::Anvil,
            9 => Kind::Beacon,
            10 => Kind::Furnace("blast_furnace"),
            11 => Kind::Brewing,
            12 => Kind::Crafting,
            13 => Kind::Enchanting,
            14 => Kind::Furnace("furnace"),
            15 => Kind::Grindstone,
            16 => Kind::Hopper,
            18 => Kind::Loom,
            19 => Kind::Merchant,
            20 => Kind::Shulker,
            21 => Kind::Smithing,
            22 => Kind::Furnace("smoker"),
            23 => Kind::Cartography,
            24 => Kind::Stonecutter,
            _ => Kind::Rows(3),
        }
    }

    /// Its picture, how big it is, where the slots of its own are, and where the player's start.
    pub(crate) fn layout(self) -> (&'static str, (f32, f32), Vec<(f32, f32)>, (f32, f32)) {
        let grid = |x: f32, y: f32, w: usize, h: usize| -> Vec<(f32, f32)> { (0..w * h).map(|i| (x + (i % w) as f32 * 18.0, y + (i / w) as f32 * 18.0)).collect() };
        let usual = (176.0, 166.0);
        let mine = (8.0, 84.0);
        match self {
            Kind::Own => {
                let mut s = vec![(154.0, 28.0)];
                s.extend(grid(98.0, 18.0, 2, 2));
                s.extend(grid(8.0, 8.0, 1, 4));
                ("container/inventory", usual, s, mine)
            }
            Kind::Rows(n) => ("container/generic_54", (176.0, 114.0 + n as f32 * 18.0), grid(8.0, 18.0, 9, n), (8.0, 31.0 + n as f32 * 18.0)),
            Kind::Grid => ("container/dispenser", usual, grid(62.0, 17.0, 3, 3), mine),
            Kind::Crafter => {
                let s = grid(26.0, 17.0, 3, 3);
                ("container/crafter", usual, s, mine)
            }
            Kind::Anvil => ("container/anvil", usual, vec![(27.0, 47.0), (76.0, 47.0), (134.0, 47.0)], mine),
            Kind::Beacon => ("container/beacon", (230.0, 219.0), vec![(136.0, 110.0)], (36.0, 137.0)),
            Kind::Furnace(name) => {
                let picture = match name {
                    "furnace" => "container/furnace",
                    "smoker" => "container/smoker",
                    _ => "container/blast_furnace",
                };
                (picture, usual, vec![(56.0, 17.0), (56.0, 53.0), (116.0, 35.0)], mine)
            }
            Kind::Brewing => ("container/brewing_stand", usual, vec![(56.0, 51.0), (79.0, 58.0), (102.0, 51.0), (79.0, 17.0), (17.0, 17.0)], mine),
            Kind::Crafting => {
                let mut s = vec![(124.0, 35.0)];
                s.extend(grid(30.0, 17.0, 3, 3));
                ("container/crafting_table", usual, s, mine)
            }
            Kind::Enchanting => ("container/enchanting_table", usual, vec![(15.0, 47.0), (35.0, 47.0)], mine),
            Kind::Grindstone => ("container/grindstone", usual, vec![(49.0, 19.0), (49.0, 40.0), (129.0, 34.0)], mine),
            Kind::Hopper => ("container/hopper", (176.0, 133.0), grid(44.0, 20.0, 5, 1), (8.0, 51.0)),
            Kind::Loom => ("container/loom", usual, vec![(13.0, 26.0), (33.0, 26.0), (23.0, 45.0), (143.0, 57.0)], mine),
            Kind::Merchant => ("container/villager", (276.0, 166.0), vec![(136.0, 37.0), (162.0, 37.0), (220.0, 37.0)], (108.0, 84.0)),
            Kind::Shulker => ("container/shulker_box", (176.0, 167.0), grid(8.0, 18.0, 9, 3), mine),
            Kind::Smithing => ("container/smithing", usual, vec![(8.0, 48.0), (26.0, 48.0), (44.0, 48.0), (98.0, 48.0)], mine),
            Kind::Cartography => ("container/cartography_table", usual, vec![(15.0, 15.0), (15.0, 52.0), (145.0, 39.0)], mine),
            Kind::Mount(n) => {
                let mut s = vec![(8.0, 18.0), (8.0, 36.0)];
                s.extend(grid(80.0, 18.0, n, 3));
                ("container/horse", usual, s, mine)
            }
            Kind::Stonecutter => ("container/stonecutter", usual, vec![(20.0, 33.0), (143.0, 33.0)], mine),
        }
    }
}

pub struct Menu {
    pub id: i32,
    kind: Kind,
    /// The server's count of changes, sent back with each click.
    state: i32,
    title: String,
    pub slots: Vec<Slot>,
    places: Vec<(f32, f32)>,
    size: (f32, f32),
    picture: &'static str,
    /// Numbers the server sends along: how far a furnace is, what enchanting costs.
    pub data: [i32; 12],
    pub state_of: station::State,
    /// Whose screen it is: the animal's number and kind.
    mount: (i32, String),
    /// The enchanting table's book, and what lay there last.
    tome: Tome,
    lay: Slot,
}

impl Menu {
    fn new(id: i32, kind: Kind, title: String) -> Menu {
        let (picture, size, mut places, (x, y)) = kind.layout();
        places.extend((0..27).map(|i| (x + (i % 9) as f32 * 18.0, y + (i / 9) as f32 * 18.0)));
        places.extend((0..9).map(|i| (x + i as f32 * 18.0, y + 58.0)));
        if kind == Kind::Own {
            places.push((77.0, 62.0));
        }
        if kind == Kind::Crafter {
            places.push((134.0, 35.0));
        }
        Menu { id, kind, state: 0, title, slots: vec![None; places.len()], places, size, picture, data: if kind == Kind::Loom || kind == Kind::Stonecutter { [-1; 12] } else { [0; 12] }, state_of: station::State::default(), mount: (0, String::new()), tome: Tome::new(i64::from(id)), lay: None }
    }

    pub fn station(&self) -> Option<Station> {
        Some(match self.kind {
            Kind::Enchanting => Station::Enchanting,
            Kind::Stonecutter => Station::Stonecutter,
            Kind::Loom => Station::Loom,
            Kind::Merchant => Station::Merchant,
            Kind::Beacon => Station::Beacon,
            Kind::Anvil => Station::Anvil,
            _ => return None,
        })
    }

    /// How the recipe book goes with it.
    fn book(&self) -> Option<cookbook::Use> {
        Some(match self.kind {
            Kind::Own => cookbook::Use { book: 0, grid: (2, 2), toggle: (104.0, 61.0) },
            Kind::Crafting => cookbook::Use { book: 0, grid: (3, 3), toggle: (5.0, 34.0) },
            Kind::Furnace(name) => cookbook::Use { book: ["furnace", "blast_furnace", "smoker"].iter().position(|n| *n == name)? + 1, grid: (1, 1), toggle: (20.0, 34.0) },
            _ => return None,
        })
    }
}

/// What a press does to the slot under the cursor.
#[derive(Clone, Copy, PartialEq)]
pub enum Click {
    /// Take or put the stack.
    Whole,
    /// Take half or put one.
    Half,
    /// Send it to the other part of the screen.
    Quick,
    /// Out into the world: what is held, or what lies there.
    Drop,
}

/// How close together two presses are one double press.
const DOUBLE_MS: u128 = 300;

/// The creative inventory: what is on it is made here, not by the server.
struct Creative {
    tab: usize,
    /// The first row shown.
    row: usize,
    search: String,
    /// The cursor: 0..45 the items, 45..54 the hotbar, 54 the slot that destroys.
    at: usize,
    /// What the tab has, once it has been shown.
    list: OnceCell<Vec<Stack>>,
}

impl Creative {
    fn new(tab: usize) -> Creative {
        Creative { tab, row: 0, search: String::new(), at: 0, list: OnceCell::new() }
    }

    fn list(&self) -> &[Stack] {
        self.list.get().map_or(&[], Vec::as_slice)
    }
}

pub struct Screens {
    own: Menu,
    /// Ticks left of a hotbar stack's bounce, slots 36 to 45 (ItemStack.popTime).
    pops: [u8; 10],
    other: Option<Menu>,
    showing_own: bool,
    creative: Option<Creative>,
    /// Creative's last tab and search, kept between openings.
    last_tab: usize,
    carried: Slot,
    /// Which slot, or after them which button.
    cursor: usize,
    pub tabs: Vec<Tab>,
    items: Arc<Vec<Item>>,
    cuts: Cuts,
    /// Items' names.
    names: Arc<Vec<String>>,
    /// A name is to be typed, starting from this.
    pub asks: Option<String>,
    /// The player's inventory was opened from the creative one.
    from_creative: bool,
    /// Where the left stick has moved the pointer, until it is let go.
    pointer: Option<(f32, f32)>,
    /// The slot last taken from, and when.
    last: Option<(usize, Instant)>,
    /// A finger or the stylus: where it is, the slot it came down on, and whether it took from it.
    finger: Option<((f32, f32), Option<usize>, bool)>,
    pub book: Cookbook,
    /// What to look for in it is to be typed, starting from this.
    pub seeks: Option<String>,
    /// It was just opened: the cursor goes to its first recipe.
    enters: bool,
    started: Instant,
    /// The thing chosen in the bundle in a slot, and what the server knows of that.
    chosen: Option<(usize, i32)>,
    told: Option<(usize, i32)>,
    /// What is to be heard: its name, how loud, how high.
    pub heard: Vec<(&'static str, f32, f32)>,
}

impl Screens {
    pub fn new(tabs: Vec<Tab>, items: Arc<Vec<Item>>, names: Arc<Vec<String>>) -> Screens {
        Screens { own: Menu::new(0, Kind::Own, String::new()), pops: [0; 10], other: None, showing_own: false, creative: None, last_tab: 0, carried: None, cursor: HOTBAR, tabs, items, cuts: Vec::new(), names, asks: None, from_creative: false, pointer: None, last: None, finger: None, book: Cookbook::default(), seeks: None, enters: false, started: Instant::now(), chosen: None, told: None, heard: Vec::new() }
    }

    /// Forgets everything (a connection is over).
    pub fn clear(&mut self) {
        let tabs = std::mem::take(&mut self.tabs);
        *self = Screens::new(tabs, self.items.clone(), self.names.clone());
    }

    pub fn is_open(&self) -> bool {
        self.showing_own || self.other.is_some() || self.creative.is_some()
    }

    /// Ticks left of the bounce of hotbar slot `i` (0..9, then the off hand).
    pub fn pops(&self) -> [u8; 10] {
        self.pops
    }

    pub fn slot(&self, i: usize) -> Option<&Stack> {
        self.own.slots.get(i)?.as_deref()
    }

    /// Takes what the server says about slots and screens.
    pub fn packet(&mut self, p: play::Clientbound, words: &Words) {
        if self.book.packet(&p) {
            return;
        }
        match p {
            play::Clientbound::ContainerSetContent(p) => {
                let slots: Vec<Slot> = p.items.iter().map(slot).collect();
                let m = if p.container == 0 { Some(&mut self.own) } else { self.other.as_mut().filter(|m| m.id == p.container) };
                if let Some(m) = m {
                    m.state = p.state;
                    for (to, from) in m.slots.iter_mut().zip(slots) {
                        *to = from;
                    }
                }
                self.share(p.container == 0);
                if p.container == 0 {
                    self.pops = [0; 10];
                }
                if self.creative.is_none() {
                    self.carried = slot(&p.carried);
                }
            }
            play::Clientbound::ContainerSetSlot(p) => {
                let menu = if p.container == 0 { Some(&mut self.own) } else { self.other.as_mut().filter(|m| m.id == p.container) };
                if let Some(m) = menu {
                    m.state = p.state;
                    if let Some(s) = m.slots.get_mut(p.slot as usize) {
                        let new = slot(&p.item);
                        // ClientPacketListener.handleContainerSetSlot: a hotbar stack that is new or more pops.
                        if p.container == 0 && (HOTBAR..=OFF_HAND).contains(&(p.slot as usize)) {
                            let more = new.as_ref().is_some_and(|n| s.as_ref().is_none_or(|old| old.count < n.count));
                            self.pops[p.slot as usize - HOTBAR] = if more { 5 } else { 0 };
                        }
                        *s = new;
                    }
                    if m.kind == Kind::Anvil && p.slot == 0 {
                        let names = Names { items: &self.names, uses: &self.items, words, enchantments: &[], effects: &[], attributes: &[], level: 0, creative: false, maps: &RefCell::default() };
                        m.state_of.name = slot(&p.item).map(|s| names.plain_name(&s)).unwrap_or_default();
                    }
                }
                self.share(p.container == 0);
            }
            play::Clientbound::ContainerSetData(p) => {
                if let Some(d) = self.other.as_mut().filter(|m| m.id == p.container).and_then(|m| m.data.get_mut(p.id as usize)) {
                    *d = i32::from(p.value);
                }
                // The beacon's powers, one more than their numbers.
                if let Some(m) = self.other.as_mut().filter(|m| m.kind == Kind::Beacon && (1..3).contains(&p.id)) {
                    m.state_of.powers[p.id as usize - 1] = (p.value > 0).then(|| i32::from(p.value) - 1);
                }
            }
            play::Clientbound::SetPlayerInventory(p) => {
                // Inventory.java's numbers: hotbar 0..9, the rest 9..36, feet to head 36..40, off hand 40.
                let to = match p.slot {
                    i @ 0..9 => HOTBAR as i32 + i,
                    i @ 9..36 => i,
                    i @ 36..40 => 8 - (i - 36),
                    40 => OFF_HAND as i32,
                    _ => return,
                };
                self.own.slots[to as usize] = slot(&p.item);
                self.share(true);
            }
            play::Clientbound::UpdateRecipes(p) => self.cuts = station::cuts(p),
            play::Clientbound::MerchantOffers(p) => {
                if let Some(m) = self.other.as_mut().filter(|m| m.id == p.container) {
                    let s = &mut m.state_of;
                    (s.offers, s.level, s.xp, s.learns) = (p.offers, p.level, p.xp, p.show_progress);
                    if s.learns && (1..=5).contains(&s.level) && !s.named {
                        let level = words.get(&format!("merchant.level.{}", s.level)).cloned().unwrap_or_default();
                        s.named = true;
                        m.title = format!("{} - {level}", m.title);
                    }
                    // Straight to the offers: that is what one is here for.
                    self.cursor = m.places.len();
                }
            }
            play::Clientbound::MountScreenOpen(p) => {
                self.other = Some(Menu::new(p.container, Kind::Mount(p.columns.clamp(0, 5) as usize), "Horse".into()));
                self.share(true);
                (self.cursor, self.showing_own, self.creative) = (0, false, None);
                (self.chosen, self.told) = (None, None);
            }
            play::Clientbound::SetCursorItem(p) if self.creative.is_none() => self.carried = slot(&p.item),
            play::Clientbound::OpenScreen(p) => {
                self.other = Some(Menu::new(p.container, Kind::of(p.menu), rich(&p.title, words)));
                self.share(true);
                (self.pointer, self.finger, self.last) = (None, None, None);
                self.cursor = 0;
                self.showing_own = false;
                self.creative = None;
                (self.chosen, self.told) = (None, None);
            }
            play::Clientbound::ContainerClose(_) => {
                self.other = None;
                self.showing_own = false;
                self.carried = None;
            }
            _ => {}
        }
    }

    /// The player's slots are the same ones in every screen: what is said of them in one holds in the
    /// other. `own`: it was said of the player's own.
    fn share(&mut self, own: bool) {
        if let Some(m) = &mut self.other {
            let first = m.kind.layout().2.len();
            for i in 0..36 {
                let (a, b) = (&mut self.own.slots[9 + i], &mut m.slots[first + i]);
                if own { b.clone_from(a) } else { a.clone_from(b) }
            }
        }
    }

    /// Whose screen it is that just opened: the animal, its kind and its name.
    pub fn mounted(&mut self, id: i32, kind: &str, name: String) {
        let Some(m) = self.other.as_mut().filter(|m| matches!(m.kind, Kind::Mount(_))) else { return };
        m.mount = (id, kind.into());
        m.title = name;
        if kind.contains("nautilus") {
            m.picture = "container/nautilus";
        }
        // HorseInventoryScreen and NautilusInventoryScreen: which of the two slots there are.
        let saddle = !kind.contains("llama");
        let armor = matches!(kind, "horse" | "zombie_horse") || kind.contains("llama") || kind.contains("nautilus");
        for (i, _) in [saddle, armor].into_iter().enumerate().filter(|a| !a.1) {
            m.places[i] = (-5000.0, 0.0);
        }
        self.cursor = usize::from(!saddle);
        if !saddle && !armor {
            self.cursor = 2;
        }
    }

    /// Twenty times a second.
    pub fn tick(&mut self) {
        // Inventory.tick: ItemStack.inventoryTick lowers popTime.
        for p in &mut self.pops {
            *p = p.saturating_sub(1);
        }
        let Some(m) = self.other.as_mut().filter(|m| m.kind == Kind::Enchanting) else { return };
        if m.lay != m.slots[0] {
            m.lay.clone_from(&m.slots[0]);
            m.tome.leaf();
        }
        m.tome.tick_screen(m.data[..3].iter().any(|c| *c != 0));
    }

    pub fn tome(&self) -> Option<&Tome> {
        self.other.as_ref().map(|m| &m.tome)
    }

    /// The bundle under the cursor, if there is something in it to choose.
    fn bundle_here(&self) -> Option<&Arc<Stack>> {
        if self.creative.is_some() || self.carried.is_some() || !self.is_open() {
            return None;
        }
        self.menu().slots.get(self.cursor)?.as_ref().filter(|s| bundle::shown(s) > 0)
    }

    /// Which of the things in the bundle in this slot is chosen; -1: none.
    fn chosen_in(&self, slot: usize) -> i32 {
        self.chosen.filter(|c| c.0 == slot).map_or(-1, |c| c.1)
    }

    /// Tells the server what is chosen in which bundle (BundleMouseActions).
    fn choose(&mut self) -> Vec<play::Serverbound> {
        if let Some((slot, i)) = self.chosen
            && (slot != self.cursor || self.bundle_here().is_none_or(|s| i >= bundle::shown(s)))
        {
            self.chosen = None;
        }
        if self.chosen == self.told {
            return Vec::new();
        }
        let say = |(slot, index): (usize, i32)| play::Serverbound::SelectBundleItem(play::SelectBundleItem { slot: slot as i32, index });
        let left = self.told.filter(|t| self.chosen.is_none_or(|c| c.0 != t.0)).map(|t| say((t.0, -1)));
        let out = left.into_iter().chain(self.chosen.map(say)).collect();
        self.told = self.chosen;
        out
    }

    /// `held`: which of the hotbar's is in hand.
    pub fn open_own(&mut self, creative: bool, held: usize) {
        (self.pointer, self.finger, self.last) = (None, None, None);
        if creative {
            self.creative = Some(Creative::new(self.last_tab));
        } else {
            self.showing_own = true;
            self.cursor = HOTBAR + held;
        }
    }

    /// The player lets one thing go, or all of them, out of the hand: gone at once, as the server takes
    /// for granted. False if there was nothing.
    pub fn drop_held(&mut self, held: usize, all: bool) -> bool {
        let s = &mut self.own.slots[HOTBAR + held];
        let Some(h) = s.clone() else { return false };
        *s = (!all && h.count > 1).then(|| Arc::new(Stack { count: h.count - 1, ..(*h).clone() }));
        self.share(true);
        true
    }

    /// Player.getInventory().setItem with the two hands swapped.
    pub fn swap_hands(&mut self, held: usize) {
        self.own.slots.swap(HOTBAR + held, OFF_HAND);
        self.share(true);
    }

    /// Closes what is open; the packet that tells the server so.
    pub fn close(&mut self) -> Option<play::Serverbound> {
        (self.carried, self.chosen, self.told) = (None, None, None);
        (self.pointer, self.finger, self.last) = (None, None, None);
        if let Some(c) = self.creative.take() {
            self.last_tab = c.tab;
            return None;
        }
        let id = self.other.take().map_or(0, |m| m.id);
        self.showing_own = false;
        self.from_creative = false;
        Some(play::Serverbound::ContainerClose(play::ContainerClose { container: id }))
    }

    /// The recipe book, where this screen has one.
    fn book_here(&self) -> Option<cookbook::Use> {
        // CreativeModeInventoryScreen has none.
        self.menu().book().filter(|_| self.creative.is_none() && !self.from_creative)
    }

    fn book_open(&self) -> Option<cookbook::Use> {
        self.book_here().filter(|b| self.book.is_open(*b))
    }

    /// The corner of a screen: aside, if the recipe book is open.
    fn corner_of(&self, m: &Menu) -> (f32, f32) {
        let x = if self.book_open().is_some() { 177.0 + (WIDTH - m.size.0 - 200.0) / 2.0 } else { (WIDTH - m.size.0) / 2.0 };
        (x.floor(), ((HEIGHT - m.size.1) / 2.0).floor())
    }

    fn now(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    /// Keeps the recipe book up with the slots; what to tell the server.
    pub fn read(&mut self, names: &Names) -> Vec<play::Serverbound> {
        let mut told = self.choose();
        let Some(of) = self.book_open() else { return told };
        let m = self.other.as_ref().unwrap_or(&self.own);
        // What is in the grid counts too, but not what comes out.
        let (own, grid) = (&self.own.slots[9..45], (of.grid.0 * of.grid.1) as usize);
        let from = if of.book == 0 { 1 } else { 0 };
        let slots: Vec<Slot> = own.iter().chain(&m.slots[from..from + grid]).cloned().collect();
        told.extend(self.book.look(of, &slots, names));
        if std::mem::take(&mut self.enters)
            && let Some(i) = self.book.buttons(of).iter().position(|b| b.act == Act::Book(Leaf::Recipe(0)))
        {
            self.cursor = self.menu().places.len() + i;
        }
        told
    }

    fn menu(&self) -> &Menu {
        self.other.as_ref().unwrap_or(&self.own)
    }

    /// Everywhere the cursor can be, from the screen's corner.
    fn spots(&self) -> Vec<[f32; 4]> {
        if self.creative.is_some() {
            return (0..54).map(creative_place).map(|(x, y)| [x - 1.0, y - 1.0, 18.0, 18.0]).collect();
        }
        let slots = self.menu().places.iter().map(|&(x, y)| [x - 1.0, y - 1.0, 18.0, 18.0]);
        slots.chain(self.buttons().iter().map(|b| b.at)).collect()
    }

    fn at(&self) -> usize {
        self.creative.as_ref().map_or(self.cursor, |c| c.at)
    }

    fn go(&mut self, to: usize) {
        match &mut self.creative {
            Some(c) => c.at = to,
            None => self.cursor = to,
        }
    }

    fn corner(&self) -> (f32, f32) {
        if self.creative.is_some() { creative_corner() } else { self.corner_of(self.menu()) }
    }

    /// Moves a list by rows, where there is one that goes on; false if not.
    pub fn roll(&mut self, by: i32) -> bool {
        if let Some(n) = self.bundle_here().map(|s| bundle::shown(s)) {
            // ScrollWheelHandler.getNextScrollWheelSelection.
            let to = (self.chosen_in(self.cursor) + by).max(-1).rem_euclid(n);
            self.chosen = Some((self.cursor, to));
            return true;
        }
        if self.book_open().is_some() {
            return self.book.turn_page(by);
        }
        if let Some(c) = &mut self.creative {
            let rows = c.list().len().div_ceil(9);
            let to = (c.row as i32 + by).clamp(0, rows.saturating_sub(5) as i32) as usize;
            return std::mem::replace(&mut c.row, to) != to;
        }
        let items = self.items.clone();
        self.other.as_mut().is_some_and(|m| station::roll(m, &items, &self.cuts, by))
    }

    /// The pointer follows the left stick, and the cursor the pointer; let go, it rests on its slot.
    pub fn steer(&mut self, x: f32, y: f32, dt: f32) {
        let far = (x * x + y * y).sqrt();
        if far < 0.01 {
            self.pointer = None;
            return;
        }
        let (cx, cy) = self.corner();
        let spots = self.spots();
        let here = spots.get(self.at()).map_or((WIDTH / 2.0, HEIGHT / 2.0), |s| (cx + s[0] + s[2] / 2.0, cy + s[1] + s[3] / 2.0));
        let p = self.pointer.unwrap_or(here);
        // Slow for a slot beside, fast across the screen.
        let speed = 60.0 + 190.0 * far * far;
        let p = ((p.0 + x / far * speed * dt).clamp(0.0, WIDTH - 1.0), (p.1 - y / far * speed * dt).clamp(0.0, HEIGHT - 1.0));
        self.pointer = Some(p);
        let away = |s: &[f32; 4]| {
            let dx = (s[0] - (p.0 - cx)).max(p.0 - cx - s[0] - s[2]).max(0.0);
            let dy = (s[1] - (p.1 - cy)).max(p.1 - cy - s[1] - s[3]).max(0.0);
            dx * dx + dy * dy
        };
        if let Some((i, _)) = spots.iter().enumerate().min_by(|a, b| away(a.1).total_cmp(&away(b.1))) {
            self.go(i);
        }
    }

    /// Moves the cursor one on with the D-pad: to what is straight that way if there is anything, and at
    /// the end of a row round to its other end.
    pub fn step(&mut self, dx: f32, dy: f32) {
        self.pointer = None;
        let spots = self.spots();
        let at = self.at();
        let Some(&here) = spots.get(at) else { return };
        // At the end of a list, the list moves.
        let in_list = |i: usize| if self.creative.is_some() { i < 45 } else { i >= self.menu().places.len() && self.book_here().is_none() };
        let edge = |s: &[f32; 4]| (s[0] - here[0]).abs() < 1.0 && (s[1] - here[1]) * dy > 1.0;
        if dy != 0.0 && in_list(at) && !spots.iter().enumerate().any(|(i, s)| in_list(i) && edge(s)) && self.roll(dy as i32) {
            return;
        }
        let middle = |s: &[f32; 4]| (s[0] + s[2] / 2.0, s[1] + s[3] / 2.0);
        let (x, y) = middle(&here);
        let across = usize::from(dx != 0.0);
        let apart = |s: &[f32; 4]| (s[across] - here[across] - here[across + 2]).max(here[across] - s[across] - s[across + 2]).max(0.0);
        let along = |s: &[f32; 4]| (middle(s).0 - x) * dx + (middle(s).1 - y) * dy;
        let off = |s: &[f32; 4]| ((middle(s).0 - x) * dy + (middle(s).1 - y) * dx).abs();
        let next = spots.iter().enumerate().filter(|(_, s)| along(s) > 4.0).map(|(i, s)| (along(s) + apart(s) * 6.0 + off(s) * 0.1, i));
        let round = || spots.iter().enumerate().filter(|(i, s)| *i != at && off(s) < 2.0 && apart(s) == 0.0).map(|(i, s)| (along(s), i)).min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, i)) = next.min_by(|a, b| a.0.total_cmp(&b.0)).or_else(|| if dx != 0.0 { round() } else { None }) {
            self.go(i);
        }
    }

    fn buttons(&self) -> Vec<station::Button> {
        match self.book_here() {
            Some(of) => self.book.buttons(of),
            None => station::buttons(self.menu(), &self.items, &self.cuts),
        }
    }

    /// The button the cursor is on, or one that is touched.
    pub fn press(&mut self, touch: Option<(f32, f32)>, how: Click) -> Option<Pressed> {
        let book = self.book_here();
        if self.creative.is_some() || self.other.is_none() && book.is_none() {
            return None;
        }
        let (cx, cy) = self.corner();
        let slots = self.menu().places.len();
        let list = self.buttons();
        let n = match touch {
            Some((x, y)) => list.iter().position(|b| (b.at[0]..b.at[0] + b.at[2]).contains(&(x - cx)) && (b.at[1]..b.at[1] + b.at[3]).contains(&(y - cy)))?,
            None => self.cursor.checked_sub(slots)?,
        };
        let b = list.get(n)?;
        self.cursor = slots + n;
        if let (Act::Book(leaf), Some(of)) = (b.act, book) {
            let (id, now) = (self.menu().id, self.now());
            return Some(self.book.press(of, leaf, how, touch.is_some(), id, now));
        }
        if how != Click::Whole {
            return None;
        }
        if !b.on {
            return Some(Pressed::Nothing);
        }
        let m = self.other.as_mut()?;
        Some(match station::press(m, b.act) {
            // One that has no name of its own starts from its kind's.
            Pressed::Type(name) if name.is_empty() => Pressed::Type(m.slots[0].as_ref().and_then(|s| self.names.get(s.item as usize)).cloned().unwrap_or_default()),
            p => p,
        })
    }

    /// The anvil's item gets a name.
    pub fn rename(&mut self, name: String) -> Option<play::Serverbound> {
        let m = self.other.as_mut().filter(|m| m.kind == Kind::Anvil)?;
        m.state_of.name.clone_from(&name);
        Some(play::Serverbound::RenameItem(play::RenameItem { name }))
    }

    /// Opens or closes the recipe book, where there is one.
    pub fn turn_book(&mut self) -> Option<Pressed> {
        let of = self.book_here().filter(|_| self.is_open())?;
        let (slots, id, now) = (self.menu().places.len(), self.menu().id, self.now());
        let pressed = self.book.press(of, Leaf::Toggle, Click::Whole, false, id, now);
        self.enters = self.book.is_open(of);
        self.cursor = self.cursor.min(slots);
        Some(pressed)
    }

    /// What a touch is on: a creative tab turns to it, a slot gets the cursor.
    fn find(&mut self, x: f32, y: f32) -> Option<usize> {
        let (cx, cy) = self.corner();
        let (x, y) = (x - cx, y - cy);
        if let Some(c) = &mut self.creative {
            for (i, t) in self.tabs.iter().enumerate() {
                let (tx, ty) = tab_place(t);
                if (tx..tx + 26.0).contains(&x) && (ty..ty + 32.0).contains(&y) {
                    *c = Creative::new(i);
                    self.own_tab();
                    return None;
                }
            }
        }
        let slots = if self.creative.is_some() { 54 } else { self.menu().places.len() };
        self.spots().iter().take(slots).position(|s| (s[0]..s[0] + s[2]).contains(&x) && (s[1]..s[1] + s[3]).contains(&y))
    }

    /// Whether a place on the screen is off the window, where what is held is let go.
    fn outside(&self, x: f32, y: f32) -> bool {
        let (cx, cy) = self.corner();
        let (w, h) = if self.creative.is_some() { (195.0, 136.0) } else { self.menu().size };
        // The book isn't outside (RecipeBookComponent.hasClickedOutside).
        if self.book_open().is_some() && x > cx - cookbook::ASIDE - 30.0 && x < cx && y > cy && y < cy + cookbook::SIZE.1 {
            return false;
        }
        let edge = if self.creative.is_some() { 32.0 } else { 4.0 };
        x < cx - 4.0 || y < cy - edge || x > cx + w + 4.0 || y > cy + h + edge
    }

    /// A finger on the GamePad's screen, every frame. On a slot it takes what is there; let go over
    /// another, it puts it there, and on the same one it keeps it for the next touch. A second touch at
    /// once sends the stack across. Off the window, what is held is dropped.
    pub fn finger(&mut self, now: Option<(f32, f32)>) -> Vec<play::Serverbound> {
        let Some(p) = now else {
            let Some(((x, y), from, took)) = self.finger.take() else { return Vec::new() };
            let to = self.find(x, y);
            if took && to != from {
                if let Some(i) = to {
                    self.go(i);
                    return self.click(Click::Whole);
                }
                if self.outside(x, y) {
                    return self.click_at(OUTSIDE, Input::Pickup { half: false });
                }
            }
            return Vec::new();
        };
        if let Some(f) = &mut self.finger {
            f.0 = p;
            return Vec::new();
        }
        self.pointer = None;
        let held = self.carried.is_some();
        let Some(i) = self.find(p.0, p.1) else {
            self.finger = Some((p, None, false));
            return if held && self.outside(p.0, p.1) { self.click_at(OUTSIDE, Input::Pickup { half: false }) } else { Vec::new() };
        };
        self.go(i);
        let again = self.last.take().is_some_and(|(l, t)| l == i && t.elapsed().as_millis() < DOUBLE_MS);
        if again && held && self.creative.is_none() {
            self.finger = Some((p, Some(i), false));
            let mut sent = self.click_at(i as i32, Input::Pickup { half: false });
            sent.extend(self.click(Click::Quick));
            return sent;
        }
        let sent = self.click(Click::Whole);
        self.finger = Some((p, Some(i), !held && self.carried.is_some()));
        sent
    }

    /// Another creative tab, to the left or right.
    pub fn turn_tab(&mut self, by: isize) {
        if let Some(of) = self.book_open() {
            self.book.turn_tab(of, by);
            return;
        }
        if let Some(c) = &mut self.creative {
            *c = Creative::new((c.tab as isize + by).rem_euclid(self.tabs.len() as isize) as usize);
            self.own_tab();
        } else if self.from_creative {
            // From the inventory's tab on to the next.
            let at = self.tabs.iter().position(|t| t.kind == TabKind::Inventory).unwrap_or(0);
            let tab = (at as isize + by).rem_euclid(self.tabs.len() as isize) as usize;
            (self.from_creative, self.showing_own) = (false, false);
            self.creative = Some(Creative::new(tab));
        }
    }

    /// Creative's inventory tab is the player's own inventory, with its armour.
    fn own_tab(&mut self) {
        if self.creative.as_ref().is_some_and(|c| self.tabs[c.tab].kind == TabKind::Inventory) {
            self.creative = None;
            (self.showing_own, self.from_creative) = (true, true);
            self.cursor = HOTBAR;
        }
    }

    /// Creative's search tab is open: what is typed narrows it.
    pub fn searching(&self) -> Option<&str> {
        let c = self.creative.as_ref()?;
        (self.tabs[c.tab].kind == TabKind::Search).then_some(c.search.as_str())
    }

    pub fn search(&mut self, text: String) {
        if self.book_open().is_some() {
            self.book.seek(text);
            return;
        }
        if let Some(c) = &mut self.creative {
            *c = Creative { search: text.to_lowercase(), ..Creative::new(c.tab) };
        }
    }

    /// A click on the slot under the cursor: what to tell the server. In creative the slots are ours to
    /// set.
    pub fn click(&mut self, click: Click) -> Vec<play::Serverbound> {
        if let Some(c) = &self.creative {
            let set = |i: i16, s: &Slot| play::Serverbound::SetCreativeModeSlot(play::SetCreativeModeSlot { slot: i, item: s.as_deref().cloned() });
            let most = |id: i32| self.items.get(id as usize).map_or(64, |u| i32::from(u.stack));
            if click == Click::Drop && self.carried.is_some() {
                return vec![set(-1, &self.carried.take())];
            }
            if c.at < 45 {
                let Some(one) = c.list().get(c.row * 9 + c.at) else {
                    self.carried = None;
                    return Vec::new();
                };
                let some = |count: i32| Some(Arc::new(Stack { count, ..one.clone() }));
                let many = if click == Click::Half { 1 } else { most(one.item) };
                if click == Click::Drop {
                    return vec![set(-1, &some(1))];
                }
                if click == Click::Quick {
                    // Straight into the hotbar: an empty place, else nowhere.
                    let Some(to) = (HOTBAR..HOTBAR + 9).find(|i| self.own.slots[*i].is_none()) else { return Vec::new() };
                    self.own.slots[to] = some(many);
                    return vec![set(to as i16, &self.own.slots[to])];
                }
                self.carried = match &self.carried {
                    Some(s) if s.item == one.item && s.added == one.added => some((s.count + 1).min(most(one.item))),
                    Some(_) => None,
                    None => some(many),
                };
                return Vec::new();
            }
            let i = HOTBAR + c.at - 45;
            match click {
                Click::Quick => self.own.slots[i] = None,
                Click::Drop => {
                    let Some(s) = self.own.slots[i].take() else { return Vec::new() };
                    return vec![set(-1, &Some(s)), set(i as i16, &None)];
                }
                _ => std::mem::swap(&mut self.own.slots[i], &mut self.carried),
            }
            return vec![set(i as i16, &self.own.slots[i])];
        }
        let at = self.cursor;
        if at >= self.menu().places.len() {
            return Vec::new();
        }
        let (last, now) = (self.last.take(), Instant::now());
        let input = match click {
            // Twice in a row gathers everything like it.
            Click::Whole if self.carried.is_some() && last.is_some_and(|(l, t)| l == at && t.elapsed().as_millis() < DOUBLE_MS) => Input::PickupAll,
            Click::Whole => {
                self.last = self.carried.is_none().then_some((at, now));
                Input::Pickup { half: false }
            }
            Click::Half => Input::Pickup { half: true },
            Click::Quick => {
                self.chosen = None;
                let mut sent = self.choose();
                sent.extend(self.click_at(at as i32, Input::QuickMove));
                return sent;
            }
            Click::Drop if self.carried.is_some() => return self.click_at(OUTSIDE, Input::Pickup { half: false }),
            Click::Drop => Input::Throw { all: false },
        };
        self.click_at(at as i32, input)
    }

    /// Does a click here, and says so, with what we think came of it.
    fn click_at(&mut self, at: i32, input: Input) -> Vec<play::Serverbound> {
        if self.creative.is_some() {
            return if at == OUTSIDE { self.click(Click::Drop) } else { Vec::new() };
        }
        let items = self.items.clone();
        let own = self.other.is_none();
        let chosen = self.chosen_in(at as usize);
        let m = self.other.as_mut().unwrap_or(&mut self.own);
        let mut sent = Vec::new();
        // CrafterScreen.slotClicked: an empty slot is shut, and a shut one opened.
        if m.kind == Kind::Crafter && (0..9).contains(&at) && m.slots[at as usize].is_none() && matches!(input, Input::Pickup { .. }) {
            let shut = m.data[at as usize] == 1;
            if shut || self.carried.is_none() {
                m.data[at as usize] = i32::from(!shut);
                self.heard.push(("ui.button.click", 0.4, if shut { 1.0 } else { 0.75 }));
                sent.push(play::Serverbound::ContainerSlotStateChanged(play::ContainerSlotStateChanged { slot: at, container: m.id, enabled: shut }));
            }
        }
        let shut = if m.kind == Kind::Crafter { (0..9).fold(0, |s, i| s | u16::from(m.data[i] == 1) << i) } else { 0 };
        let mut c = Clicks { kind: m.kind, first: m.kind.layout().2.len(), slots: &mut m.slots, carried: &mut self.carried, items: &items, chosen, shut, changed: Vec::new(), heard: None, furnace: None };
        if (0..c.first as i32).contains(&at) {
            self.book.settle();
        }
        c.click(at, input, false);
        let changed = c.changed;
        if let Some(name) = c.heard {
            let fails = name.ends_with("fail");
            self.heard.push((name, if fails { 1.0 } else { 0.8 }, if fails { 1.0 } else { 0.8 + (self.started.elapsed().subsec_micros() % 400) as f32 / 1000.0 }));
        }
        // Taking something out, or taking the bundle, undoes the choice there too.
        if matches!(input, Input::Pickup { .. }) && changed.contains(&(at as usize)) {
            (self.chosen, self.told) = (None, None);
        }
        let (input, button) = input.wire();
        let p = play::ContainerClick {
            container: m.id,
            state: m.state,
            slot: at as i16,
            button,
            input,
            changed: changed.iter().map(|&i| (i as i16, clicks::hashed(&m.slots[i]))).collect(),
            carried: clicks::hashed(&self.carried),
        };
        self.share(own);
        sent.push(play::Serverbound::ContainerClick(p));
        sent
    }

    /// A finger is down on the screen.
    pub fn touched(&self) -> bool {
        self.finger.is_some()
    }

    /// The cursor is on a button, not a slot.
    fn on_button(&self) -> bool {
        self.creative.is_none() && self.cursor >= self.menu().places.len()
    }

    /// What the buttons do now.
    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let held = self.carried.is_some();
        let mut out = Vec::new();
        if self.on_button() {
            let recipe = self.cursor.checked_sub(self.menu().places.len()).and_then(|i| self.buttons().get(i).map(|b| b.act));
            if let Some(Act::Book(Leaf::Recipe(_) | Leaf::Way(_))) = recipe {
                out.extend([("A", "Place"), ("X", "Place All"), ("Y", "More")]);
            } else {
                out.push(("A", "Select"));
            }
        } else if held {
            out.extend([("A", "Place"), ("Y", "Place One"), ("ZL", "Drop")]);
        } else {
            let there = match &self.creative {
                Some(c) if c.at < 45 => c.row * 9 + c.at < c.list().len(),
                Some(c) => self.own.slots[HOTBAR + c.at - 45].is_some(),
                None => self.menu().slots.get(self.cursor).is_some_and(|s| s.is_some()),
            };
            if let Some(s) = self.bundle_here() {
                out.extend([("A", "Take"), ("Y", "Take Out"), ("R-Stick", "Choose"), ("X", "Quick Move"), ("ZL", "Drop")]);
                let _ = s;
            } else if there {
                let half = if self.creative.is_some() { "Take One" } else { "Take Half" };
                out.extend([("A", "Take"), ("Y", half), ("X", if self.creative.is_some() { "To Hotbar" } else { "Quick Move" }), ("ZL", "Drop")]);
            }
        }
        if self.creative.is_some() || self.from_creative {
            out.push(("L R", "Tabs"));
        }
        if self.book_open().is_some() {
            out.push(("L R", "Tabs"));
        }
        if self.book_here().is_some() {
            out.push(("-", "Recipes"));
        }
        if self.searching().is_some() {
            out.push(("-", "Search"));
        }
        out.push(("B", "Close"));
        out
    }

    /// The player's own slots are what shows.
    pub fn shows_own(&self) -> bool {
        self.creative.is_none() && self.other.is_none()
    }

    /// What in this screen has depth (InventoryScreen, HorseInventoryScreen, SmithingScreen,
    /// CartographyTableScreen, EnchantmentScreen).
    pub fn figures(&self, zoom: f32, maps: &Maps) -> Vec<Shown> {
        if self.creative.is_some() {
            return Vec::new();
        }
        let m = self.menu();
        let (x, y) = self.corner_of(m);
        let out = |(a, b): (f32, f32)| (WIDTH / 2.0 + (x + a - WIDTH / 2.0) * zoom, HEIGHT / 2.0 + (y + b - HEIGHT / 2.0) * zoom);
        // Java's look at the mouse.
        let to = self.pointer.unwrap_or_else(|| {
            let s = self.spots().get(self.cursor).copied().unwrap_or_default();
            (x + s[0] + s[2] / 2.0, y + s[1] + s[3] / 2.0)
        });
        let way = |(a, b): (f32, f32)| (x + a - to.0, y + b - to.1);
        match m.kind {
            Kind::Own => vec![(Figure::Me { to: way((50.5, 43.0)) }, out((50.5, 43.0)), 30.0 * zoom)],
            Kind::Mount(_) if m.mount.0 != 0 => vec![(Figure::Mount { id: m.mount.0, to: way((52.0, 44.0)) }, out((52.0, 44.0)), 17.0 * zoom)],
            Kind::Smithing => vec![(Figure::Stand(m.slots[3].as_deref().map(crate::look::of)), out((141.0, 50.0)), 25.0 * zoom)],
            Kind::Enchanting => vec![(Figure::Tome, out((33.0, 31.0)), 40.0 * zoom)],
            Kind::Cartography => {
                let (Some(id), kind) = self.charts(m) else { return Vec::new() };
                if maps.about(id).is_none() {
                    return Vec::new();
                }
                let map = |at, size: f32, sheet| (Figure::Map { id, sheet }, out(at), size * zoom);
                match kind {
                    "paper" if !self.chart_fails(m, maps) => vec![map((85.0, 31.0), 0.226, None)],
                    "map" => vec![map((86.0, 16.0), 0.34, None), map((70.0, 32.0), 0.34, Some((-3.0 / 0.34, -3.0 / 0.34)))],
                    _ => vec![map((71.0, 17.0), 0.45, None)],
                }
            }
            _ => Vec::new(),
        }
    }

    /// The cartography table's map, and what is done to it.
    fn charts(&self, m: &Menu) -> (Option<i32>, &str) {
        let id = m.slots[0].as_ref().and_then(|s| if let Some(Component::Int(n)) = s.component(component::MAP_ID) { Some(*n) } else { None });
        (id, m.slots[1].as_ref().and_then(|s| self.items.get(s.item as usize)).map_or("", |i| i.key.as_str()))
    }

    /// What can't be done to a map: one that is locked stays as it is, the biggest gets no bigger.
    fn chart_fails(&self, m: &Menu, maps: &Maps) -> bool {
        let (id, kind) = self.charts(m);
        id.and_then(|id| maps.about(id)).is_some_and(|(scale, locked)| locked && matches!(kind, "paper" | "glass_pane") || kind == "paper" && scale >= 4)
    }

    /// How much bigger a screen is drawn where it has the GamePad to itself: three dots for each of its
    /// pixels, if it fits.
    pub fn zoom(&self) -> f32 {
        let (w, h) = self.menu().size;
        if self.creative.is_none() && self.book_open().is_none() && w <= 280.0 && h <= 167.0 { 1.5 } else { 1.0 }
    }

    /// The screen that is open, or the player's own slots. `focus`: the buttons are for it.
    pub fn draw(&self, c: &mut Canvas, names: &Names, focus: bool, hints: bool, zoom: f32) {
        c.scaled((WIDTH - WIDTH * zoom) / 2.0, (HEIGHT - HEIGHT * zoom) / 2.0, zoom, 0.0, |c| {
            if let Some(m) = &self.creative {
                self.draw_creative(m, c, names, focus);
            } else {
                self.draw_menu(c, names, focus);
            }
            if let Some((x, y)) = self.pointer.filter(|_| focus) {
                c.pointer(x, y);
            }
        });
        if focus && hints {
            if self.book_open().is_some() {
                c.hints_row(&self.hints());
            } else {
                c.hints(&self.hints());
            }
        }
    }

    fn draw_menu(&self, c: &mut Canvas, names: &Names, focus: bool) {
        let m = self.menu();
        let (x, y) = self.corner_of(m);
        match m.kind {
            Kind::Rows(n) => {
                let top = n as f32 * 18.0 + 17.0;
                c.part(m.picture, 0.0, 0.0, 176.0, top, x, y);
                c.part(m.picture, 0.0, 126.0, 176.0, 96.0, x, y + top);
            }
            _ => c.sprite(m.picture, x, y),
        }
        self.draw_extras(m, c, names, x, y);
        let here = self.cursor.checked_sub(m.places.len()).filter(|_| focus);
        if let Some(of) = self.book_here() {
            self.book.draw(of, c, names, x, y, here);
        }
        station::draw(m, c, names, &self.cuts, names.effects, x, y, here);
        if let Kind::Mount(n) = m.kind {
            if n > 0 {
                c.part("container/horse/chest_slots", 0.0, 0.0, n as f32 * 18.0, 54.0, x + 79.0, y + 17.0);
            }
            let armor = match m.mount.1.as_str() {
                k if k.contains("llama") => "container/slot/llama_armor",
                k if k.contains("nautilus") => "container/slot/nautilus_armor_inventory",
                _ => "container/slot/horse_armor",
            };
            for (i, name) in ["container/slot/saddle", armor].iter().enumerate().filter(|(i, _)| m.places[*i].0 > 0.0) {
                c.sprite("container/slot", x + 7.0, y + 17.0 + i as f32 * 18.0);
                if m.slots[i].is_none() {
                    c.sprite(name, x + 8.0, y + 18.0 + i as f32 * 18.0);
                }
            }
        }
        for (i, (s, &(sx, sy))) in m.slots.iter().zip(&m.places).enumerate() {
            let here = i == self.cursor && focus;
            if here {
                c.sprite("container/slot_highlight_back", x + sx - 4.0, y + sy - 4.0);
            }
            match s {
                Some(s) => self.draw_item(c, names, i, s, x + sx, y + sy),
                None if m.kind == Kind::Crafter && i < 9 && m.data[i] == 1 => c.sprite("container/crafter/disabled_slot", x + sx - 1.0, y + sy - 1.0),
                None if m.kind == Kind::Smithing && i < 3 => self.draw_smithing(c, m, i, x + sx, y + sy),
                None if m.kind == Kind::Own => {
                    let empty = match i {
                        5 => "container/slot/helmet",
                        6 => "container/slot/chestplate",
                        7 => "container/slot/leggings",
                        8 => "container/slot/boots",
                        45 => "container/slot/shield",
                        _ => "",
                    };
                    c.sprite(empty, x + sx, y + sy);
                }
                None => {
                    // What belongs in an empty place.
                    let empty = match (m.kind, i) {
                        (Kind::Enchanting, 1) => "lapis_lazuli",
                        (Kind::Brewing, 0..=2) => "potion",
                        (Kind::Brewing, 4) => "brewing_fuel",
                        (Kind::Loom, 0) => "banner",
                        (Kind::Loom, 1) => "dye",
                        (Kind::Loom, 2) => "banner_pattern",
                        _ => "",
                    };
                    if !empty.is_empty() {
                        c.sprite(&format!("container/slot/{empty}"), x + sx, y + sy);
                    }
                }
            }
            if here {
                c.sprite("container/slot_highlight_front", x + sx - 4.0, y + sy - 4.0);
            }
        }
        // GhostSlots.extractRenderState.
        let ghosts = self.book_here().map_or(Vec::new(), |of| self.book.ghosts(m.id, of, self.now()));
        for (i, s) in ghosts {
            let Some(&(sx, sy)) = m.places.get(i) else { continue };
            let (sx, sy) = (x + sx, y + sy);
            let result = i == 0 && m.kind == Kind::Crafting;
            let wide = if result { 4.0 } else { 0.0 };
            c.rect(sx - wide, sy - wide, 16.0 + wide * 2.0, 16.0 + wide * 2.0, [255, 0, 0, 48]);
            c.item(ui::Stack { count: if i == 0 { s.count } else { 1 }, ..seen(&s) }, sx, sy);
            c.rect(sx, sy, 16.0, 16.0, [255, 255, 255, 48]);
        }
        // Titles.
        let across = |c: &Canvas, t: &str| ((m.size.0 - c.width(t)) / 2.0).floor();
        let (tx, ty) = match m.kind {
            Kind::Own => (97.0, 8.0),
            Kind::Grid | Kind::Crafter | Kind::Furnace(_) | Kind::Brewing => (across(c, &m.title), 6.0),
            Kind::Loom | Kind::Cartography => (8.0, 4.0),
            Kind::Stonecutter => (8.0, 5.0),
            Kind::Crafting => (29.0, 6.0),
            Kind::Anvil => (60.0, 6.0),
            Kind::Smithing => (44.0, 15.0),
            Kind::Merchant => (187.0 - (c.width(&m.title) / 2.0).floor(), 6.0),
            _ => (8.0, 6.0),
        };
        if m.kind == Kind::Own {
            c.plain("Crafting", x + tx, y + ty, INK);
        } else if m.kind != Kind::Beacon {
            c.plain(&m.title, x + tx, y + ty, INK);
            let mine = m.places[m.places.len() - 36 - usize::from(m.kind == Kind::Crafter)];
            c.plain("Inventory", x + mine.0 - if m.kind == Kind::Merchant { 1.0 } else { 0.0 }, y + mine.1 - 12.0, INK);
        }
        c.before();
        // Held, though nobody points: it waits where it was touched.
        if !focus && self.finger.is_none() && self.carried.is_none() {
            return;
        }
        let Some(&(sx, sy)) = m.places.get(self.cursor) else {
            // On a button: what it gives.
            let b = self.buttons();
            if let Some(b) = self.cursor.checked_sub(m.places.len()).and_then(|i| b.get(i)) {
                if let Some(s) = &self.carried {
                    c.item(seen(s), x + b.at[0] + b.at[2] / 2.0, y + b.at[1] + b.at[3] / 2.0);
                }
                if let (station::Act::Trade(n), None) = (b.act, &self.carried)
                    && let Some(o) = m.state_of.offers.get(n)
                {
                    c.tooltip(&names.lines(&o.result, false), x + b.at[0] + 84.0, y + b.at[1] + 8.0);
                }
                if let (Act::Book(leaf), Some(of)) = (b.act, self.book_here()) {
                    c.tooltip(&self.book.about(of, leaf, names, self.now()), x + b.at[0] + 12.0, y + b.at[1] + 12.0);
                }
                if let (station::Act::Button(n), Kind::Enchanting) = (b.act, m.kind) {
                    let (px, py) = self.pointer.unwrap_or((x + b.at[0] + 12.0, y + b.at[1] + 12.0));
                    c.tooltip(&station::offer(m, n as usize, names), px, py);
                }
                if let station::Act::Power(e, _) = b.act {
                    let name = names.effects.get(e as usize).and_then(|n| names.words.get(&format!("effect.minecraft.{n}"))).cloned().unwrap_or_default();
                    c.tooltip(&[name], x + b.at[0] + 8.0, y + b.at[1] + 8.0);
                }
            }
            return;
        };
        let under = m.slots.get(self.cursor).and_then(|s| s.as_deref());
        if under.is_none() && self.carried.is_none() {
            let word = |key: &str| names.words.get(key).cloned().unwrap_or_default();
            let template = |part: &str| {
                let key = self.items.get(m.slots[0].as_ref()?.item as usize)?.key.strip_suffix("_smithing_template")?;
                Some(word(&format!("item.minecraft.smithing_template.{}.{part}_slot_description", if key == "netherite_upgrade" { key } else { "armor_trim" })))
            };
            let about = match (m.kind, self.cursor) {
                (Kind::Crafter, 0..9) if m.data[self.cursor] != 1 => Some(word("gui.togglable_slot")),
                (Kind::Smithing, 0) => Some(word("container.upgrade.missing_template_tooltip")),
                (Kind::Smithing, 1) => template("base"),
                (Kind::Smithing, 2) => template("additions"),
                _ => None,
            };
            if let Some(t) = about {
                let (px, py) = self.pointer.unwrap_or((x + sx + 8.0, y + sy + 8.0));
                let lines = c.wrap(&t, 115.0);
                c.tooltip(&lines, px, py);
            }
        }
        self.pointer(c, names, under, x + sx, y + sy);
    }

    /// What lies in a slot; a bundle something is chosen in is open, with that in it.
    fn draw_item(&self, c: &mut Canvas, names: &Names, slot: usize, s: &Stack, x: f32, y: f32) {
        let i = self.chosen_in(slot);
        let Some(one) = usize::try_from(i).ok().and_then(|i| bundle::inside(s).get(i)) else { return c.item(seen(s), x, y) };
        let key = names.uses.get(s.item as usize).map_or("bundle", |u| &u.key);
        c.sprite(&format!("item/{key}_open_back"), x, y);
        c.item(ui::Stack { count: 1, worn: 0, full: 0, ..seen(one) }, x, y);
        c.sprite(&format!("item/{key}_open_front"), x, y);
    }

    /// CyclingSlotBackground: what belongs here, one after another.
    fn draw_smithing(&self, c: &mut Canvas, m: &Menu, i: usize, x: f32, y: f32) {
        let template = m.slots[0].as_ref().and_then(|s| self.items.get(s.item as usize)).map(|i| i.key.starts_with("netherite_upgrade"));
        let list: &[&str] = match (i, template) {
            (0, _) => &["smithing_template_armor_trim", "smithing_template_netherite_upgrade"],
            (_, None) => return,
            (1, Some(true)) => &["helmet", "sword", "chestplate", "pickaxe", "leggings", "axe", "boots", "hoe", "shovel", "nautilus_armor", "spear"],
            (1, _) => &["helmet", "chestplate", "leggings", "boots"],
            (_, Some(true)) => &["ingot"],
            _ => &["ingot", "redstone_dust", "lapis_lazuli", "quartz", "diamond", "emerald", "amethyst_shard"],
        };
        let ticks = self.now() * 20.0;
        let (n, into) = ((ticks / 30.0) as usize, ticks % 30.0);
        let shows = if list.len() > 1 && n > 0 { (into / 4.0).min(1.0) } else { 1.0 };
        for (n, a) in [(n + list.len() - 1, 1.0 - shows), (n, shows)].into_iter().filter(|a| a.1 > 0.0) {
            c.sprite_color(&format!("container/slot/{}", list[n % list.len()]), x, y, [255, 255, 255, (a * 255.0) as u8]);
        }
    }

    /// What is carried, at the cursor; or else the box about the item there.
    fn pointer(&self, c: &mut Canvas, names: &Names, under: Option<&Stack>, x: f32, y: f32) {
        if let Some(s) = &self.carried {
            // In a hand that moves, it moves along.
            let (x, y) = match (self.finger, self.pointer) {
                (Some((p, ..)), _) => (p.0 - 8.0, p.1 - 14.0),
                (_, Some(p)) => (p.0 + 1.0, p.1 + 1.0),
                _ => (x + 4.0, y + 4.0),
            };
            c.item(seen(s), x, y);
        } else if let Some(s) = under {
            let (x, y) = self.pointer.unwrap_or((x + 8.0, y + 8.0));
            // CreativeModeInventoryScreen.getTooltipFromContainerItem: which tabs have it, where that isn't
            // plain to see.
            let offered = self.creative.as_ref().is_some_and(|m| m.at < 45);
            let mut lines = names.lines(s, offered);
            let seen = self.creative.as_ref().is_some_and(|m| offered && self.tabs[m.tab].kind == TabKind::Items);
            if !lines.is_empty() && !seen && (self.creative.is_some() || self.from_creative) {
                let has = |t: &&Tab| t.kind == TabKind::Items && t.items.iter().any(|(id, more)| i32::from(*id) == s.item && crate::tooltip::made(*id, more).is_some_and(|o| o.added == s.added));
                for (i, t) in self.tabs.iter().filter(has).enumerate() {
                    lines.insert(1 + i, format!("§9{}", t.title));
                }
            }
            if bundle::is(s) && !lines.is_empty() && self.creative.is_none() {
                let chosen = self.chosen_in(self.cursor);
                let (bx, by, w) = c.tooltip_with(&lines, Some(bundle::size(s, c, names)), x, y);
                bundle::draw(s, chosen, c, names, bx, by, w);
                // extractSelectedItemTooltip.
                if let Some(one) = usize::try_from(chosen).ok().and_then(|i| bundle::inside(s).get(i)) {
                    let name = names.name(one);
                    let wide = c.width(&name);
                    c.tooltip(&[name], bx + ((w - wide) / 2.0).floor() - 12.0, by - 15.0);
                }
                return;
            }
            c.tooltip(&lines, x, y);
        }
    }

    /// Flames, arrows and offers.
    fn draw_extras(&self, m: &Menu, c: &mut Canvas, names: &Names, x: f32, y: f32) {
        let d = &m.data;
        match m.kind {
            Kind::Furnace(name) => {
                // Lit time, what it was, cooked so far, how long it takes.
                if d[0] > 0 {
                    let h = (d[0] as f32 * 13.0 / d[1].max(1) as f32).ceil().clamp(0.0, 13.0) + 1.0;
                    c.part(&format!("container/{name}/lit_progress"), 0.0, 14.0 - h, 14.0, h, x + 56.0, y + 36.0 + 14.0 - h);
                }
                let w = (d[2] as f32 * 24.0 / d[3].max(1) as f32).ceil().clamp(0.0, 24.0);
                c.part(&format!("container/{name}/burn_progress"), 0.0, 0.0, w, 16.0, x + 79.0, y + 34.0);
            }
            Kind::Brewing => {
                let fuel = ((18 * d[1] + 19) / 20).clamp(0, 18) as f32;
                c.part("container/brewing_stand/fuel_length", 0.0, 0.0, fuel, 4.0, x + 60.0, y + 44.0);
                if d[0] > 0 {
                    let h = (28.0 * (1.0 - d[0] as f32 / 400.0)).floor();
                    c.part("container/brewing_stand/brew_progress", 0.0, 0.0, 9.0, h, x + 97.0, y + 16.0);
                    let b = [29.0, 24.0, 20.0, 16.0, 11.0, 6.0, 0.0][(d[0] / 2 % 7) as usize];
                    c.part("container/brewing_stand/bubbles", 0.0, 29.0 - b, 12.0, b, x + 63.0, y + 14.0 + 29.0 - b);
                }
            }
            Kind::Anvil => {
                if (m.slots[0].is_some() || m.slots[1].is_some()) && m.slots[2].is_none() {
                    c.sprite("container/anvil/error", x + 99.0, y + 45.0);
                }
                let word = |key: &str, with: String| horizon_protocol::text::format_java(names.words.get(key).map_or("", |w| w), &[with]);
                let (red, green) = ([255, 96, 96, 255], [128, 255, 32, 255]);
                let line = match d[0] {
                    ..=0 => None,
                    40.. if !names.creative => Some((word("container.repair.expensive", String::new()), red)),
                    _ if m.slots[2].is_none() => None,
                    n => Some((word("container.repair.cost", n.to_string()), if names.creative || names.level >= n { green } else { red })),
                };
                if let Some((t, color)) = line {
                    let from = x + 166.0 - c.width(&t);
                    c.rect(from - 2.0, y + 67.0, x + 168.0 - from + 2.0, 12.0, [0, 0, 0, 79]);
                    c.text(&t, from, y + 69.0, color);
                }
            }
            Kind::Grindstone if (m.slots[0].is_some() || m.slots[1].is_some()) && m.slots[2].is_none() => c.sprite("container/grindstone/error", x + 92.0, y + 31.0),
            Kind::Smithing if d[0] > 0 => c.sprite("container/smithing/error", x + 65.0, y + 46.0),
            Kind::Crafter => c.sprite(if d[9] > 0 { "container/crafter/powered_redstone" } else { "container/crafter/unpowered_redstone" }, x + 97.0, y + 35.0),
            Kind::Cartography => {
                let maps = names.maps.borrow();
                let fails = self.chart_fails(m, &maps);
                if fails {
                    c.sprite("container/cartography_table/error", x + 35.0, y + 31.0);
                }
                let (fx, fy) = (x + 67.0, y + 13.0);
                match self.charts(m).1 {
                    "paper" if !fails => c.sprite("container/cartography_table/scaled_map", fx, fy),
                    "map" => {
                        c.sprite("container/cartography_table/duplicated_map", fx + 16.0, fy);
                        c.sprite("container/cartography_table/duplicated_map", fx, fy + 16.0);
                    }
                    kind => {
                        c.sprite("container/cartography_table/map", fx, fy);
                        if kind == "glass_pane" {
                            c.sprite("container/cartography_table/locked", x + 118.0, y + 60.0);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn draw_creative(&self, m: &Creative, c: &mut Canvas, names: &Names, focus: bool) {
        let (x, y) = creative_corner();
        let tab = &self.tabs[m.tab];
        let tabs = |c: &mut Canvas, chosen: bool| {
            for (i, t) in self.tabs.iter().enumerate().filter(|(i, _)| (*i == m.tab) == chosen) {
                let _ = i;
                let (tx, ty) = tab_place(t);
                let name = format!("container/creative_inventory/tab_{}_{}_{}", if t.bottom { "bottom" } else { "top" }, if chosen { "selected" } else { "unselected" }, t.column + 1);
                c.sprite(&name, x + tx, y + ty);
                c.item(ui::Stack::plain(i32::from(t.icon), 1), x + tx + 5.0, y + ty + if t.bottom { 7.0 } else { 9.0 });
            }
        };
        tabs(c, false);
        let picture = match tab.kind {
            TabKind::Search => "container/creative_inventory/tab_item_search",
            _ => "container/creative_inventory/tab_items",
        };
        c.sprite(picture, x, y);
        tabs(c, true);
        if tab.kind == TabKind::Search {
            let blink = if (c.now * 2.0) as i32 % 2 == 0 { "_" } else { "" };
            c.text(&format!("{}{blink}", m.search), x + 82.0, y + 6.0, WHITE);
        }
        c.plain(&tab.title, x + 8.0, y + 6.0, INK);
        let list = m.list.get_or_init(|| creative_list(tab, &m.search, names));
        let rows = list.len().div_ceil(9).saturating_sub(5);
        let down = if rows > 0 { m.row as f32 / rows as f32 * 95.0 } else { 0.0 };
        c.sprite(if rows > 0 { "container/creative_inventory/scroller" } else { "container/creative_inventory/scroller_disabled" }, x + 175.0, y + 18.0 + down);
        let mut under = None;
        let mut at = (0.0, 0.0);
        for i in 0..54 {
            let (sx, sy) = creative_place(i);
            let here = i == m.at && focus;
            if here {
                c.sprite("container/slot_highlight_back", x + sx - 4.0, y + sy - 4.0);
            }
            let s = if i < 45 { list.get(m.row * 9 + i) } else { self.own.slots[HOTBAR + i - 45].as_deref() };
            if let Some(s) = s {
                c.item(seen(s), x + sx, y + sy);
            }
            if here {
                c.sprite("container/slot_highlight_front", x + sx - 4.0, y + sy - 4.0);
                under = s.cloned();
                at = (x + sx, y + sy);
            }
        }
        self.pointer(c, names, under.as_ref(), at.0, at.1);
    }
}

/// Where the creative screen's slots are: the items, then the hotbar.
fn creative_place(i: usize) -> (f32, f32) {
    if i < 45 { (9.0 + (i % 9) as f32 * 18.0, 18.0 + (i / 9) as f32 * 18.0) } else { (9.0 + (i - 45) as f32 * 18.0, 112.0) }
}

fn creative_corner() -> (f32, f32) {
    (((WIDTH - 195.0) / 2.0).floor(), ((HEIGHT - 136.0) / 2.0).floor())
}

/// CreativeModeInventoryScreen.getTabX and getTabY; the last column sits at the right.
fn tab_place(t: &Tab) -> (f32, f32) {
    let x = if t.column >= 5 { 195.0 - 27.0 * f32::from(7 - t.column) + 1.0 } else { f32::from(t.column) * 27.0 };
    (x, if t.bottom { 132.0 } else { -28.0 })
}

/// What a tab shows, and of that only what its box says something of.
fn creative_list(tab: &Tab, search: &str, names: &Names) -> Vec<Stack> {
    let all = tab.items.iter().filter_map(|(id, more)| crate::tooltip::made(*id, more));
    if search.is_empty() {
        return all.collect();
    }
    all.filter(|s| names.uses.get(s.item as usize).is_some_and(|u| u.key.contains(search)) || names.lines(s, true).iter().any(|l| ui::bare(l).to_lowercase().contains(search))).collect()
}
