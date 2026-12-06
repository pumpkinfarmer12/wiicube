//! The recipe book: what can be made, beside the crafting grid and the furnaces (RecipeBookComponent
//! and its page, buttons and overlay), and recipes shown faintly in empty slots.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use horizon_protocol::item::{Component, Stack, component};
use horizon_protocol::packets::configuration::UpdateTags;
use horizon_protocol::packets::play::{Clientbound, Serverbound};
use horizon_protocol::packets::recipes::{HolderSet, PlaceRecipe, RecipeBookChangeSettings, RecipeBookSeenRecipe, RecipeDisplay, SlotDisplay};

use crate::screen::{Click, Names, Slot, seen};
use crate::station::{Act, Button, Pressed};
use crate::ui::{self, Canvas, WHITE};

/// Its picture.
pub const SIZE: (f32, f32) = (147.0, 166.0);
/// From the book's corner to the screen's beside it.
pub const ASIDE: f32 = 149.0;
/// Across and down a page.
const ACROSS: usize = 5;
const PAGE: usize = 20;

type Items = Arc<Vec<i32>>;

/// A button of the book's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Leaf {
    /// Opens and closes it.
    Toggle,
    /// Shows only what can be made.
    Filter,
    Search,
    Tab(usize),
    Back,
    Forward,
    /// One of the page's.
    Recipe(usize),
    /// One of several ways to make what was pressed.
    Way(usize),
}

struct Entry {
    display: RecipeDisplay,
    group: i32,
    category: i32,
    /// What it takes, each thing once.
    needs: Option<Vec<Items>>,
}

/// Recipes that are shown as one.
struct Shown {
    /// Those that can be made first, and how many they are.
    ids: Vec<i32>,
    makes: usize,
}

/// A tab: what is on it, and which categories are in it.
struct Tab {
    icons: &'static [&'static str],
    has: &'static [i32],
}

/// CraftingRecipeBookComponent's and FurnaceRecipeBookComponent's tabs, by RecipeBookType.
const TABS: [&[Tab]; 4] = [
    &[
        Tab { icons: &["compass"], has: &[2, 0, 3, 1] },
        Tab { icons: &["iron_axe", "golden_sword"], has: &[2] },
        Tab { icons: &["bricks"], has: &[0] },
        Tab { icons: &["lava_bucket", "apple"], has: &[3] },
        Tab { icons: &["redstone"], has: &[1] },
    ],
    &[
        Tab { icons: &["compass"], has: &[4, 5, 6] },
        Tab { icons: &["porkchop"], has: &[4] },
        Tab { icons: &["stone"], has: &[5] },
        Tab { icons: &["lava_bucket", "emerald"], has: &[6] },
    ],
    &[Tab { icons: &["compass"], has: &[7, 8] }, Tab { icons: &["redstone_ore"], has: &[7] }, Tab { icons: &["iron_shovel", "golden_leggings"], has: &[8] }],
    &[Tab { icons: &["compass"], has: &[9] }, Tab { icons: &["porkchop"], has: &[9] }],
];

/// Where it is used: which book, how big the grid is, and where its own button is.
#[derive(Clone, Copy, PartialEq)]
pub struct Use {
    pub book: usize,
    pub grid: (i32, i32),
    pub toggle: (f32, f32),
}

#[derive(Default)]
pub struct Cookbook {
    known: BTreeMap<i32, Entry>,
    /// Not looked at yet.
    fresh: HashSet<i32>,
    tags: HashMap<String, Items>,
    /// Each book: whether it is open, and shows only what can be made.
    settings: [(bool, bool); 4],
    tab: [usize; 4],
    page: usize,
    pub search: String,
    shown: Vec<Shown>,
    /// The tabs there is something on.
    tabs: Vec<usize>,
    /// What `shown` was worked out from.
    from: u64,
    changes: u32,
    /// Which of the shown has its ways laid out.
    ways: Option<usize>,
    /// What is shown faintly, and in which screen.
    ghost: Option<(i32, RecipeDisplay)>,
    /// New ones jump when they are first seen.
    jumps: Option<(Instant, HashSet<i32>)>,
}

/// What a place may hold.
fn stacks(d: &SlotDisplay, tags: &HashMap<String, Items>) -> Vec<Stack> {
    let plain = |i: &i32| Stack::new(*i, 1);
    match d {
        SlotDisplay::Empty | SlotDisplay::AnyFuel => Vec::new(),
        SlotDisplay::Item(i) => vec![plain(i)],
        SlotDisplay::ItemStack(s) => vec![s.clone()],
        SlotDisplay::Tag(HolderSet::Items(list)) => list.iter().map(plain).collect(),
        SlotDisplay::Tag(HolderSet::Tag(name)) => tags.get(name).map_or(Vec::new(), |l| l.iter().map(plain).collect()),
        SlotDisplay::WithRemainder { input: d, .. } | SlotDisplay::WithAnyPotion(d) | SlotDisplay::OnlyWithComponent(d, _) | SlotDisplay::SmithingTrim { base: d, .. } | SlotDisplay::Dyed { target: d, .. } => stacks(d, tags),
        SlotDisplay::Composite(list) => list.iter().flat_map(|d| stacks(d, tags)).collect(),
    }
}

/// SlotSelectTime: what may be several things is each of them for a second and a half.
fn turn(now: f32) -> usize {
    (now * 20.0 / 30.0) as usize
}

/// PlaceRecipeHelper.placeRecipe: which places of a grid a recipe's go to.
fn lay((gw, gh): (i32, i32), (w, h): (i32, i32), n: usize) -> Vec<usize> {
    let off = |grid: i32, size: i32| if (size as f32) < grid as f32 / 2.0 { ((grid - size) as f32 / 2.0).floor() as i32 } else { 0 };
    let (top, aside, w) = (off(gh, h), off(gw, w), w.max(1));
    (0..n as i32).map(|i| ((top + i / w) * gw + aside + i % w) as usize).collect()
}

/// StackedContents.canCraft: whether there is one of each, none counted twice.
fn enough(needs: &[Items], have: &[(i32, i32)]) -> bool {
    // Who takes from which heap; each new one may move those before it.
    fn give(n: usize, needs: &[Items], have: &[(i32, i32)], taken: &mut [Vec<usize>], tried: &mut [bool]) -> bool {
        for (h, (item, count)) in have.iter().enumerate() {
            if tried[h] || !needs[n].contains(item) {
                continue;
            }
            tried[h] = true;
            if (taken[h].len() as i32) < *count {
                taken[h].push(n);
                return true;
            }
            for k in 0..taken[h].len() {
                let other = taken[h][k];
                if give(other, needs, have, taken, tried) {
                    taken[h][k] = n;
                    return true;
                }
            }
        }
        false
    }
    if !needs.iter().all(|n| have.iter().any(|h| n.contains(&h.0))) {
        return false;
    }
    let mut taken = vec![Vec::new(); have.len()];
    (0..needs.len()).all(|n| give(n, needs, have, &mut taken, &mut vec![false; have.len()]))
}

impl Cookbook {
    /// What the server says of recipes; true if that was it.
    pub fn packet(&mut self, p: &Clientbound) -> bool {
        match p {
            Clientbound::RecipeBookAdd(p) => {
                if p.replace {
                    self.known.clear();
                    self.fresh.clear();
                }
                for e in &p.entries {
                    let items = |h: &HolderSet| match h {
                        HolderSet::Items(i) => Arc::new(i.clone()),
                        HolderSet::Tag(name) => self.tags.get(name).cloned().unwrap_or_default(),
                    };
                    let needs = e.requirements.as_ref().map(|r| r.iter().map(items).collect());
                    self.known.insert(e.id, Entry { display: e.display.clone(), group: e.group, category: e.category, needs });
                    if e.flags & 2 != 0 {
                        self.fresh.insert(e.id);
                    }
                }
            }
            Clientbound::RecipeBookRemove(p) => p.ids.iter().for_each(|i| {
                self.known.remove(i);
                self.fresh.remove(i);
            }),
            Clientbound::RecipeBookSettings(p) => self.settings = p.books,
            Clientbound::PlaceGhostRecipe(p) => self.ghost = Some((p.container, p.display.clone())),
            Clientbound::UpdateTags(p) => self.learn(p.clone()),
            _ => return false,
        }
        self.changes += 1;
        true
    }

    /// Which items are what.
    pub fn learn(&mut self, p: UpdateTags) {
        for r in p.registries.into_iter().filter(|r| r.registry == "minecraft:item") {
            self.tags = r.tags.into_iter().map(|t| (t.name, Arc::new(t.ids))).collect();
        }
        self.changes += 1;
    }

    pub fn is_open(&self, of: Use) -> bool {
        self.settings[of.book].0
    }

    /// A screen opened or closed, or its slots were touched.
    pub fn settle(&mut self) {
        (self.ghost, self.ways) = (None, None);
    }

    /// Works out what to show, where anything has changed; what to tell the server of it.
    pub fn look(&mut self, of: Use, slots: &[Slot], names: &Names) -> Vec<Serverbound> {
        let mut h = DefaultHasher::new();
        let have = || slots.iter().flatten().filter(|s| usable(s));
        (of.book, of.grid, self.settings[of.book].1, self.tab[of.book], self.changes, &self.search).hash(&mut h);
        have().for_each(|s| (s.item, s.count).hash(&mut h));
        let from = h.finish();
        if from != self.from {
            self.from = from;
            let mut heaps: BTreeMap<i32, i32> = BTreeMap::new();
            have().for_each(|s| *heaps.entry(s.item).or_default() += s.count);
            self.find(of, &heaps.into_iter().collect::<Vec<_>>(), names);
        }
        // Those on the page have been seen now.
        let on_page = self.shown.iter().skip(self.page * PAGE).take(PAGE).flat_map(|s| &s.ids).filter(|i| self.fresh.contains(i));
        let new: HashSet<i32> = on_page.copied().collect();
        if new.is_empty() {
            return Vec::new();
        }
        self.fresh.retain(|i| !new.contains(i));
        let told = new.iter().map(|i| Serverbound::RecipeBookSeenRecipe(RecipeBookSeenRecipe { recipe: *i })).collect();
        self.jumps = Some((Instant::now(), new));
        told
    }

    /// RecipeBookComponent.updateCollections.
    fn find(&mut self, of: Use, have: &[(i32, i32)], names: &Names) {
        let fits = |e: &Entry| match &e.display {
            RecipeDisplay::Shaped { width, height, .. } => *width <= of.grid.0 && *height <= of.grid.1,
            RecipeDisplay::Shapeless { ingredients, .. } => ingredients.len() as i32 <= of.grid.0 * of.grid.1,
            RecipeDisplay::Furnace { .. } => of.book > 0,
            _ => false,
        };
        let tabs = TABS[of.book];
        let fitting: Vec<(i32, &Entry)> = self.known.iter().map(|(i, e)| (*i, e)).filter(|(_, e)| tabs[0].has.contains(&e.category) && fits(e)).collect();
        self.tabs = (0..tabs.len()).filter(|t| *t == 0 || fitting.iter().any(|(_, e)| tabs[*t].has.contains(&e.category))).collect();
        if !self.tabs.contains(&self.tab[of.book]) {
            self.tab[of.book] = 0;
        }
        let only = self.settings[of.book].1;
        let search = self.search.to_lowercase();
        let mut shown: Vec<Shown> = Vec::new();
        for category in tabs[self.tab[of.book]].has {
            let mut groups: HashMap<i32, usize> = HashMap::new();
            let first = shown.len();
            for (id, e) in fitting.iter().filter(|(_, e)| e.category == *category) {
                match groups.get(&e.group).filter(|_| e.group > 0) {
                    Some(at) => shown[*at].ids.push(*id),
                    None => {
                        groups.insert(e.group, shown.len());
                        shown.push(Shown { ids: vec![*id], makes: 0 });
                    }
                }
            }
            for s in &mut shown[first..] {
                let makes = |i: &i32| self.known[i].needs.as_ref().is_some_and(|n| enough(n, have));
                s.ids.sort_by_key(|i| !makes(i));
                s.makes = s.ids.iter().filter(|i| makes(i)).count();
                if only {
                    s.ids.truncate(s.makes);
                }
            }
        }
        shown.retain(|s| !s.ids.is_empty());
        if !search.is_empty() {
            let named = |s: &Stack| names.uses.get(s.item as usize).is_some_and(|u| u.key.contains(&search)) || names.lines(s, false).iter().any(|l| ui::bare(l).to_lowercase().contains(&search));
            shown.retain(|s| s.ids.iter().any(|i| stacks(self.known[i].display.result(), &self.tags).iter().any(named)));
        }
        self.shown = shown;
        self.page = self.page.min(self.pages() - 1);
        self.ways = None;
    }

    fn pages(&self) -> usize {
        self.shown.len().div_ceil(PAGE).max(1)
    }

    /// Its buttons, from the corner of the screen beside it.
    pub fn buttons(&self, of: Use) -> Vec<Button> {
        let button = |leaf, x: f32, y: f32, w: f32, h: f32| Button { at: [x, y, w, h], act: Act::Book(leaf), on: true };
        let mut out = vec![button(Leaf::Toggle, of.toggle.0, of.toggle.1, 20.0, 18.0)];
        if !self.is_open(of) {
            return out;
        }
        if let Some((at, (w, _), n)) = self.laid() {
            out.extend((0..n).map(|i| button(Leaf::Way(i), at.0 + 4.0 + (i % w) as f32 * 25.0, at.1 + 5.0 + (i / w) as f32 * 25.0, 24.0, 24.0)));
            return out;
        }
        out.push(button(Leaf::Search, 25.0 - ASIDE, 13.0, 81.0, 14.0));
        out.push(button(Leaf::Filter, 110.0 - ASIDE, 12.0, 26.0, 16.0));
        out.extend(self.tabs.iter().enumerate().map(|(i, t)| button(Leaf::Tab(*t), -30.0 - ASIDE, 3.0 + i as f32 * 27.0, 35.0, 27.0)));
        let here = self.shown.len().saturating_sub(self.page * PAGE).min(PAGE);
        out.extend((0..here).map(|i| button(Leaf::Recipe(i), 11.0 - ASIDE + (i % ACROSS) as f32 * 25.0, 31.0 + (i / ACROSS) as f32 * 25.0, 25.0, 25.0)));
        if self.page > 0 {
            out.push(button(Leaf::Back, 38.0 - ASIDE, 137.0, 12.0, 17.0));
        }
        if self.page + 1 < self.pages() {
            out.push(button(Leaf::Forward, 93.0 - ASIDE, 137.0, 12.0, 17.0));
        }
        out
    }

    /// OverlayRecipeComponent.init: where the ways lie, how many across and down, and how many.
    fn laid(&self) -> Option<((f32, f32), (usize, usize), usize)> {
        let i = self.ways?;
        let n = self.shown.get(self.page * PAGE + i)?.ids.len();
        let most = if n <= 16 { 4 } else { 5 };
        let (w, h) = (n.min(most), n.div_ceil(most));
        let (mut x, mut y) = (11.0 - ASIDE + (i % ACROSS) as f32 * 25.0, 31.0 + (i / ACROSS) as f32 * 25.0);
        // Back onto the page, by whole buttons.
        let over = x + w as f32 * 25.0 - (SIZE.0 / 2.0 - ASIDE + 50.0);
        if over > 0.0 {
            x -= (over / 25.0).ceil() * 25.0;
        }
        let under = y + h as f32 * 25.0 - (SIZE.1 / 2.0 + 50.0);
        if under > 0.0 {
            y -= (under / 25.0).ceil() * 25.0;
        }
        let above = y - (SIZE.1 / 2.0 - 100.0);
        if above < 0.0 {
            y -= (above / 25.0).ceil() * 25.0;
        }
        Some(((x, y), (w, h), n))
    }

    /// Which recipe a button is now.
    fn chosen(&self, leaf: Leaf, now: f32) -> Option<i32> {
        let at = |i: usize| self.shown.get(self.page * PAGE + i);
        match leaf {
            Leaf::Recipe(i) => at(i).map(|s| s.ids[turn(now) % s.ids.len()]),
            Leaf::Way(i) => at(self.ways?)?.ids.get(i).copied(),
            _ => None,
        }
    }

    /// A press on a button of its. `touched`: by a finger, which has only one way to press.
    pub fn press(&mut self, of: Use, leaf: Leaf, how: Click, touched: bool, container: i32, now: f32) -> Pressed {
        let settings = |s: &mut Cookbook| {
            let (open, filtering) = s.settings[of.book];
            Pressed::Send(Serverbound::RecipeBookChangeSettings(RecipeBookChangeSettings { book_type: of.book as i32, open, filtering }))
        };
        match leaf {
            Leaf::Toggle => {
                self.settings[of.book].0 ^= true;
                self.settle();
                return settings(self);
            }
            Leaf::Filter => {
                self.settings[of.book].1 ^= true;
                return settings(self);
            }
            Leaf::Search => return Pressed::Search(self.search.clone()),
            Leaf::Tab(t) => (self.tab[of.book], self.page) = (t, 0),
            Leaf::Back => self.page = self.page.saturating_sub(1),
            Leaf::Forward => self.page = (self.page + 1).min(self.pages() - 1),
            Leaf::Recipe(i) if (how == Click::Half || touched) && self.shown.get(self.page * PAGE + i).is_some_and(|s| s.ids.len() > 1) => self.ways = Some(i),
            Leaf::Recipe(_) | Leaf::Way(_) => {
                let Some(recipe) = self.chosen(leaf, now) else { return Pressed::Nothing };
                self.settle();
                return Pressed::Send(Serverbound::PlaceRecipe(PlaceRecipe { container, recipe, use_max: how == Click::Quick }));
            }
        }
        Pressed::Nothing
    }

    /// The ways are put away again; true if they were there.
    pub fn back(&mut self) -> bool {
        self.ways.take().is_some()
    }

    pub fn turn_tab(&mut self, of: Use, by: isize) {
        let at = self.tabs.iter().position(|t| *t == self.tab[of.book]).unwrap_or(0);
        if let Some(t) = self.tabs.get((at as isize + by).rem_euclid(self.tabs.len().max(1) as isize) as usize) {
            (self.tab[of.book], self.page, self.ways) = (*t, 0, None);
        }
    }

    pub fn turn_page(&mut self, by: i32) -> bool {
        let to = (self.page as i32 + by).clamp(0, self.pages() as i32 - 1) as usize;
        self.ways = None;
        std::mem::replace(&mut self.page, to) != to
    }

    /// Typed into its search box.
    pub fn seek(&mut self, text: String) {
        (self.search, self.page) = (text, 0);
    }

    /// Draws the book beside a screen at `x`, `y`; `here` is the button the cursor is on.
    pub fn draw(&self, of: Use, c: &mut Canvas, names: &Names, x: f32, y: f32, here: Option<usize>) {
        let list = self.buttons(of);
        let hot = |i: usize| if here == Some(i) { "_highlighted" } else { "" };
        c.sprite(&format!("recipe_book/button{}", hot(0)), x + of.toggle.0, y + of.toggle.1);
        if !self.is_open(of) {
            return;
        }
        let left = x - ASIDE;
        // The tabs lie under the book, but for the one that is open.
        let tabs: Vec<&Button> = list.iter().filter(|b| matches!(b.act, Act::Book(Leaf::Tab(_)))).collect();
        let tab = |c: &mut Canvas, n: usize, t: usize| {
            let open = t == self.tab[of.book];
            let (tx, ty) = (left - 30.0 - if open { 2.0 } else { 0.0 }, y + 3.0 + n as f32 * 27.0);
            c.sprite(if open { "recipe_book/tab_selected" } else { "recipe_book/tab" }, tx, ty);
            let icons = TABS[of.book][t].icons;
            for (i, key) in icons.iter().enumerate() {
                if let Some(item) = names.uses.iter().position(|u| u.key == *key) {
                    c.item(ui::Stack::plain(item as i32, 1), tx + if icons.len() == 1 { 9.0 } else { [3.0, 14.0][i] }, ty + 5.0);
                }
            }
        };
        c.part("recipe_book", 1.0, 1.0, SIZE.0, SIZE.1, left, y);
        self.tabs.iter().enumerate().for_each(|(n, t)| tab(c, n, *t));
        if let Some(b) = here.and_then(|i| list.get(i)).filter(|b| tabs.iter().any(|t| t.at == b.at)) {
            c.outline([x + b.at[0] + 2.0, y + b.at[1] + 2.0, 26.0, 23.0], WHITE);
        }
        let hint = || names.words.get("gui.recipebook.search_hint").cloned().unwrap_or_default();
        let blink = if here == Some(1) && self.ways.is_none() && (c.now * 2.0) as i32 % 2 == 0 { "_" } else { "" };
        if self.search.is_empty() && blink.is_empty() {
            c.text(&format!("§o{}", hint()), left + 27.0, y + 16.0, [112, 112, 112, 255]);
        } else {
            c.text(&format!("{}{blink}", self.search), left + 27.0, y + 16.0, WHITE);
        }
        let find = |leaf: Leaf| list.iter().position(|b| b.act == Act::Book(leaf));
        let filter = format!("recipe_book/{}filter_{}{}", if of.book > 0 { "furnace_" } else { "" }, if self.settings[of.book].1 { "enabled" } else { "disabled" }, find(Leaf::Filter).map_or("", hot));
        c.sprite(&filter, left + 110.0, y + 12.0);
        let jump = self.jumps.as_ref().and_then(|(at, who)| Some(((15.0 - at.elapsed().as_secs_f32() * 20.0).max(0.0) / 15.0, who))).filter(|j| j.0 > 0.0);
        for (i, s) in self.shown.iter().skip(self.page * PAGE).take(PAGE).enumerate() {
            let (bx, by) = (left + 11.0 + (i % ACROSS) as f32 * 25.0, y + 31.0 + (i / ACROSS) as f32 * 25.0);
            let many = s.ids.len() > 1;
            let look = format!("recipe_book/slot_{}{}", if many { "many_" } else { "" }, if s.makes > 0 { "craftable" } else { "uncraftable" });
            let icon = |c: &mut Canvas, bx: f32, by: f32| {
                c.sprite(&look, bx, by);
                // RecipeButton.getDisplayStack: each recipe in turn, and each time another of what it may make.
                let turn = turn(c.now);
                let made = stacks(self.known[&s.ids[turn % s.ids.len()]].display.result(), &self.tags);
                let Some(made) = made.get(turn / s.ids.len() % made.len().max(1)) else { return };
                let one = ui::Stack { count: if many { 1 } else { made.count }, ..seen(made) };
                if many {
                    c.item(one, bx + 5.0, by + 5.0);
                }
                c.item(one, bx + if many { 3.0 } else { 4.0 }, by + if many { 3.0 } else { 4.0 });
            };
            match jump.as_ref().filter(|j| s.ids.iter().any(|i| j.1.contains(i))) {
                Some((t, _)) => {
                    let k = 1.0 + 0.1 * (t * core::f32::consts::PI).sin();
                    c.scaled(bx + 8.0 * (1.0 - k), by + 12.0 * (1.0 - k), k, 0.0, |c| icon(c, 0.0, 0.0));
                }
                None => icon(c, bx, by),
            }
        }
        if self.pages() > 1 {
            let t = format!("{}/{}", self.page + 1, self.pages());
            let w = c.width(&t);
            c.text(&t, left + 73.0 - (w / 2.0).floor(), y + 141.0, WHITE);
        }
        for (leaf, name) in [(Leaf::Back, "page_backward"), (Leaf::Forward, "page_forward")] {
            if let Some(i) = find(leaf) {
                c.sprite(&format!("recipe_book/{name}{}", hot(i)), x + list[i].at[0], y + list[i].at[1]);
            }
        }
        if let Some((at, (w, h), _)) = self.laid() {
            c.stretched("recipe_book/overlay_recipe", x + at.0, y + at.1, w as f32 * 25.0 + 8.0, h as f32 * 25.0 + 8.0, WHITE);
            for (i, b) in list.iter().enumerate().skip(1) {
                let Act::Book(leaf @ Leaf::Way(_)) = b.act else { continue };
                if let Some(e) = self.chosen(leaf, c.now).and_then(|r| self.known.get(&r)) {
                    let able = self.ways.and_then(|w| self.shown.get(self.page * PAGE + w)).is_some_and(|s| matches!(leaf, Leaf::Way(n) if n < s.makes));
                    self.way(of, e, c, x + b.at[0], y + b.at[1], &format!("{}{}", if able { "" } else { "_disabled" }, hot(i)));
                }
            }
        }
    }

    /// OverlayRecipeButton: a whole recipe, small.
    fn way(&self, of: Use, e: &Entry, c: &mut Canvas, x: f32, y: f32, look: &str) {
        c.sprite(&format!("recipe_book/{}_overlay{look}", if of.book > 0 { "furnace" } else { "crafting" }), x, y);
        let turn = turn(c.now);
        let mut small = |d: &SlotDisplay, px: f32, py: f32| {
            let s = stacks(d, &self.tags);
            if let Some(s) = s.get(turn % s.len().max(1)) {
                // Its middle is where it belongs.
                c.scaled(x + px - 3.0, y + py - 3.0, 0.375, 0.0, |c| c.item(seen(s), 0.0, 0.0));
            }
        };
        let mut grid = |size: (i32, i32), list: &[SlotDisplay]| {
            for (d, at) in list.iter().zip(lay((3, 3), size, list.len())) {
                small(d, 3.0 + (at % 3) as f32 * 7.0 + 3.0 - 1.0, 3.0 + (at / 3) as f32 * 7.0 + 3.0 - 1.0);
            }
        };
        match &e.display {
            RecipeDisplay::Shaped { width, height, ingredients, .. } => grid((*width, *height), ingredients),
            RecipeDisplay::Shapeless { ingredients, .. } => grid((3, 3), ingredients),
            RecipeDisplay::Furnace { ingredient, .. } => small(ingredient, 12.0, 12.0),
            _ => {}
        }
    }

    /// The box about the button the cursor is on.
    pub fn about(&self, of: Use, leaf: Leaf, names: &Names, now: f32) -> Vec<String> {
        let word = |k: &str| names.words.get(k).cloned().unwrap_or_default();
        match leaf {
            Leaf::Filter if !self.settings[of.book].1 => vec![word("gui.recipebook.toggleRecipes.all")],
            Leaf::Filter => vec![word(&format!("gui.recipebook.toggleRecipes.{}", ["craftable", "smeltable", "blastable", "smokable"][of.book]))],
            Leaf::Recipe(i) => {
                let Some(id) = self.chosen(leaf, now) else { return Vec::new() };
                let made = stacks(self.known[&id].display.result(), &self.tags);
                let mut lines = made.first().map_or(Vec::new(), |s| names.lines(s, false));
                if self.shown.get(self.page * PAGE + i).is_some_and(|s| s.ids.len() > 1) {
                    lines.push("Y for More".into());
                }
                lines
            }
            _ => Vec::new(),
        }
    }

    /// GhostSlots: what is to go into each of a screen's slots, where a recipe's things were missing.
    pub fn ghosts(&self, container: i32, of: Use, now: f32) -> Vec<(usize, Stack)> {
        let Some((_, d)) = self.ghost.as_ref().filter(|g| g.0 == container) else { return Vec::new() };
        let one = |d: &SlotDisplay| {
            let s = stacks(d, &self.tags);
            s.get(turn(now) % s.len().max(1)).cloned()
        };
        let grid = |size: (i32, i32), list: &[SlotDisplay], result: &SlotDisplay| -> Vec<(usize, Stack)> {
            let placed = list.iter().zip(lay(of.grid, size, list.len())).filter_map(|(d, at)| Some((1 + at, one(d)?)));
            one(result).map(|s| (0, s)).into_iter().chain(placed).collect()
        };
        match d {
            RecipeDisplay::Shaped { width, height, ingredients, result, .. } => grid((*width, *height), ingredients, result),
            RecipeDisplay::Shapeless { ingredients, result, .. } => grid(of.grid, ingredients, result),
            RecipeDisplay::Furnace { ingredient, fuel, result, .. } => [(0, ingredient), (1, fuel), (2, result)].into_iter().filter_map(|(i, d)| Some((i, one(d)?))).collect(),
            _ => Vec::new(),
        }
    }
}

/// Inventory.isUsableForCrafting.
fn usable(s: &Stack) -> bool {
    s.damage() == 0 && s.component(component::CUSTOM_NAME).is_none() && !matches!(s.component(component::ENCHANTMENTS), Some(Component::Enchantments(e)) if !e.is_empty())
}
