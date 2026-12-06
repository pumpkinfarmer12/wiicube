//! Statistics: what the server counted of the player, and their screen (`StatsScreen`).

use std::collections::HashMap;
use std::sync::Arc;

use horizon_protocol::text::format_java;

use crate::controls::Controls;
use crate::pack::EntityType;
use crate::text::Words;
use crate::ui::{Canvas, Color, HEIGHT, Stack, WHITE, WIDTH};

const LEFT: f32 = (WIDTH - 280.0) / 2.0;
const TOP: f32 = 24.0;
const BOTTOM: f32 = HEIGHT - 33.0;
const DONE: [f32; 4] = [WIDTH / 2.0 - 100.0, HEIGHT - 27.0, 200.0, 20.0];
const TAB: f32 = 124.0;
const TABS: [f32; 3] = [WIDTH / 2.0 - TAB * 1.5, WIDTH / 2.0 - TAB * 0.5, WIDTH / 2.0 + TAB * 0.5];
const GREY: Color = [186, 186, 186, 255];
const DARK: Color = [128, 128, 128, 255];
/// Kinds of statistics by id.
const MINED: i32 = 0;
const KILLED: i32 = 6;
const KILLED_BY: i32 = 7;
const CUSTOM: i32 = 8;
/// The columns of items: the kind, its picture.
const COLUMNS: [(i32, &str); 6] = [(MINED, "block_mined"), (3, "item_broken"), (1, "item_crafted"), (2, "item_used"), (4, "item_picked_up"), (5, "item_dropped")];
const ROWS: [f32; 3] = [14.0, 22.0, 36.0];

struct Thing {
    item: i32,
    /// None for what can't be mined.
    counts: [Option<i32>; 6],
}

#[derive(Default)]
pub struct Stats {
    counted: HashMap<(i32, i32), i32>,
    pub open: bool,
    tab: usize,
    scroll: f32,
    /// The column the buttons are at, and how the things are sorted: by which, whether the least first.
    column: usize,
    sorted: Option<(usize, bool)>,
    stale: bool,
    general: Vec<(String, String)>,
    things: Vec<Thing>,
    mobs: Vec<(String, (String, Color), (String, Color))>,
    words: Arc<Words>,
    pub types: Arc<Vec<EntityType>>,
    /// Which item each block is (by protocol ids), and the names of what is counted besides.
    pub block_items: Vec<u16>,
    pub names: Vec<String>,
}

fn commas(v: i32) -> String {
    let digits = v.unsigned_abs().to_string();
    let mut out = String::from(if v < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `StatFormatter`, which one by the name.
fn written(name: &str, v: i32) -> String {
    let n = f64::from(v);
    if name.ends_with("_one_cm") {
        match n / 100.0 {
            m if m > 500.0 => format!("{:.2} km", m / 1000.0),
            m if m > 0.5 => format!("{m:.2} m"),
            _ => format!("{v} cm"),
        }
    } else if name.ends_with("_time") || name.starts_with("time_since") {
        let s = n / 20.0;
        let (min, h, d) = (s / 60.0, s / 3600.0, s / 86400.0);
        match d / 365.0 {
            y if y > 0.5 => format!("{y:.2} y"),
            _ if d > 0.5 => format!("{d:.2} d"),
            _ if h > 0.5 => format!("{h:.2} h"),
            _ if min > 0.5 => format!("{min:.2} min"),
            _ => format!("{s:?} s"),
        }
    } else if name.starts_with("damage_") {
        format!("{:.2}", n * 0.1)
    } else {
        commas(v)
    }
}

impl Stats {
    pub fn new(words: Arc<Words>) -> Stats {
        Stats { words, ..Stats::default() }
    }

    pub fn left(&mut self) {
        self.counted.clear();
        (self.open, self.stale) = (false, true);
    }

    pub fn show(&mut self) {
        (self.open, self.tab, self.scroll, self.column, self.sorted, self.stale) = (true, 0, 0.0, 0, None, true);
    }

    pub fn update(&mut self, counts: Vec<(i32, i32, i32)>) {
        self.counted.extend(counts.into_iter().map(|(kind, what, n)| ((kind, what), n)));
        self.stale = true;
    }

    fn get(&self, kind: i32, what: i32) -> i32 {
        self.counted.get(&(kind, what)).copied().unwrap_or(0)
    }

    fn word(&self, key: &str) -> String {
        self.words.get(key).cloned().unwrap_or_else(|| key.into())
    }

    fn plan(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        self.general = self.names.iter().enumerate().map(|(i, n)| (self.word(&format!("stat.minecraft.{n}")), written(n, self.get(CUSTOM, i as i32)))).collect();
        self.general.sort();
        // The block an item puts down: its namesake, or the first that is the item.
        let mut block_of: HashMap<i32, i32> = HashMap::new();
        for (b, i) in self.block_items.iter().enumerate().filter(|(_, i)| **i != 0) {
            block_of.entry(i32::from(*i)).or_insert(b as i32);
        }
        let mut items: Vec<i32> = Vec::new();
        for ((kind, what), n) in &self.counted {
            let item = match *kind {
                MINED => self.block_items.get(*what as usize).map_or(0, |i| i32::from(*i)),
                1..=5 => *what,
                _ => continue,
            };
            if *n > 0 && item > 0 {
                items.push(item);
            }
        }
        items.sort_unstable();
        items.dedup();
        self.things = items
            .into_iter()
            .map(|item| Thing { item, counts: COLUMNS.map(|(kind, _)| if kind == MINED { block_of.get(&item).map(|b| self.get(MINED, *b)) } else { Some(self.get(kind, item)) }) })
            .collect();
        if let Some((by, up)) = self.sorted {
            self.things.sort_by_key(|t| (t.counts[by].unwrap_or(-1), t.item));
            if !up {
                self.things.reverse();
            }
        }
        let mut mobs: Vec<i32> = self.counted.iter().filter(|((kind, _), n)| (*kind == KILLED || *kind == KILLED_BY) && **n > 0).map(|((_, what), _)| *what).collect();
        mobs.sort_unstable();
        mobs.dedup();
        self.mobs = mobs
            .into_iter()
            .map(|m| {
                let name = self.types.get(m as usize).map_or_else(String::new, |t| self.word(&format!("entity.minecraft.{}", t.name)));
                let line = |kind, key: &str, count_first: bool| match self.get(kind, m) {
                    0 => (format_java(&self.word(&format!("stat_type.minecraft.{key}.none")), std::slice::from_ref(&name)), DARK),
                    n if count_first => (format_java(&self.word(&format!("stat_type.minecraft.{key}")), &[n.to_string(), name.clone()]), GREY),
                    n => (format_java(&self.word(&format!("stat_type.minecraft.{key}")), &[name.clone(), n.to_string()]), GREY),
                };
                let (k, b) = (line(KILLED, "killed", true), line(KILLED_BY, "killed_by", false));
                (name, k, b)
            })
            .collect();
        if !self.has(self.tab) {
            self.tab = 0;
        }
    }

    /// A tab with nothing in it can't be opened.
    fn has(&self, tab: usize) -> bool {
        [true, !self.things.is_empty(), !self.mobs.is_empty()][tab]
    }

    fn tall(&self) -> f32 {
        ROWS[self.tab] * [self.general.len(), self.things.len() + 1, self.mobs.len()][self.tab] as f32 + 4.0
    }

    fn sort(&mut self, by: usize) {
        self.sorted = match self.sorted {
            Some((b, false)) if b == by => Some((by, true)),
            Some((b, true)) if b == by => None,
            _ => Some((by, false)),
        };
        (self.column, self.stale) = (by, true);
    }

    /// True if there was something to hear.
    pub fn input(&mut self, c: &Controls, dt: f32) -> bool {
        self.plan();
        let mut close = c.b || c.plus || (c.a && self.tab != 1);
        let mut to = None;
        if c.l || c.r || c.zl || c.zr {
            let step = if c.l || c.zl { 2 } else { 1 };
            to = (1..3).map(|n| (self.tab + step * n) % 3).find(|t| self.has(*t));
        }
        let mut heard = false;
        if let Some((x, y)) = c.touch {
            close |= (DONE[0]..DONE[0] + DONE[2]).contains(&x) && (DONE[1]..DONE[1] + DONE[3]).contains(&y);
            if y < TOP {
                to = to.or((0..3).find(|t| (TABS[*t]..TABS[*t] + TAB).contains(&x) && self.has(*t)));
            } else if self.tab == 1 {
                let top = TOP + 4.0 - self.scroll;
                if let Some(n) = (0..6).find(|n| (column(*n) - 18.0..column(*n)).contains(&x) && (top..top + 20.0).contains(&y)) {
                    self.sort(n);
                    heard = true;
                }
            }
        }
        if close {
            self.open = false;
            return true;
        }
        if let Some(t) = to.filter(|t| *t != self.tab) {
            (self.tab, self.scroll) = (t, 0.0);
            return true;
        }
        if self.tab == 1 {
            if c.left || c.right {
                self.column = (self.column + if c.left { 5 } else { 1 }) % 6;
                self.scroll = 0.0;
            }
            if c.a {
                self.sort(self.column);
                self.plan();
                heard = true;
            }
        }
        let step = ROWS[self.tab] * if self.tab == 0 { 2.0 } else { 1.0 };
        self.scroll += if c.down { step } else if c.up { -step } else { 0.0 };
        if c.right_stick.1.abs() > 0.2 {
            self.scroll -= c.right_stick.1 * dt * 300.0;
        }
        self.scroll = self.scroll.clamp(0.0, (self.tall() - (BOTTOM - TOP)).max(0.0));
        heard
    }

    pub fn draw(&mut self, c: &mut Canvas) {
        self.plan();
        c.rect(0.0, 0.0, WIDTH, HEIGHT, [0, 0, 0, 120]);
        c.rect(0.0, TOP, WIDTH, BOTTOM - TOP, [0, 0, 0, 110]);
        for (y, color) in [(TOP - 1.0, [255, 255, 255, 40]), (TOP, [0, 0, 0, 120]), (BOTTOM - 1.0, [0, 0, 0, 120]), (BOTTOM, [255, 255, 255, 40])] {
            c.rect(0.0, y, WIDTH, 1.0, color);
        }
        for (i, key) in ["stat.generalButton", "stat.itemsButton", "stat.mobsButton"].into_iter().enumerate() {
            let here = i == self.tab;
            c.stretched(if here { "widget/tab_selected" } else { "widget/tab" }, TABS[i], 0.0, TAB, TOP, WHITE);
            let label = self.word(key);
            let w = c.width(&label);
            let x = (TABS[i] + (TAB - w) / 2.0).floor();
            c.text(&label, x, if here { 8.0 } else { 10.0 }, if self.has(i) { WHITE } else { [160, 160, 160, 255] });
            if here {
                c.rect(x, TOP - 5.0, w, 1.0, WHITE);
            }
        }
        c.button("L", TABS[0] - 16.0, 8.0);
        c.button("R", TABS[2] + TAB + 5.0, 8.0);
        c.clip(Some([0.0, TOP + 1.0, WIDTH, BOTTOM - 1.0]));
        let (row, scroll) = (ROWS[self.tab], self.scroll.floor());
        let at = |i: usize| Some(TOP + 4.0 + row * i as f32 - scroll).filter(|y| *y > TOP - row && *y < BOTTOM);
        let right = |c: &mut Canvas, s: &str, x: f32, y: f32, color: Color| c.text(s, x - c.width(s), y, color);
        match self.tab {
            0 => {
                for (i, (label, value)) in self.general.iter().enumerate() {
                    let Some(y) = at(i) else { continue };
                    let color = if i % 2 == 0 { WHITE } else { GREY };
                    c.text(label, LEFT + 2.0, y + 3.0, color);
                    right(c, value, LEFT + 276.0, y + 3.0, color);
                }
            }
            1 => {
                if let Some(y) = at(0) {
                    for (n, (_, picture)) in COLUMNS.iter().enumerate() {
                        let x = column(n) - 18.0;
                        c.sprite(if n == self.column { "statistics/header" } else { "container/slot" }, x, y + 1.0);
                        c.sprite(&format!("statistics/{picture}"), x, y + 1.0);
                        if let Some((_, up)) = self.sorted.filter(|s| s.0 == n) {
                            c.sprite(if up { "statistics/sort_up" } else { "statistics/sort_down" }, x, y + 1.0);
                        }
                    }
                }
                let none = self.word("stats.none");
                for (i, t) in self.things.iter().enumerate() {
                    let Some(y) = at(i + 1) else { continue };
                    c.sprite("container/slot", LEFT + 1.0, y + 1.0);
                    c.item(Stack::plain(t.item, 1), LEFT + 2.0, y + 2.0);
                    let color = if i % 2 == 1 { WHITE } else { GREY };
                    for (n, v) in t.counts.iter().enumerate() {
                        right(c, &v.map_or_else(|| none.clone(), commas), column(n), y + 7.0, color);
                    }
                }
            }
            _ => {
                for (i, (name, killed, by)) in self.mobs.iter().enumerate() {
                    let Some(y) = at(i) else { continue };
                    c.text(name, LEFT + 2.0, y + 1.0, WHITE);
                    c.text(&killed.0, LEFT + 12.0, y + 10.0, killed.1);
                    c.text(&by.0, LEFT + 12.0, y + 19.0, by.1);
                }
            }
        }
        c.clip(None);
        let (all, shown) = (self.tall(), BOTTOM - TOP);
        if all > shown {
            let h = (shown * shown / all).clamp(32.0, shown - 8.0).floor();
            c.stretched("widget/scroller_background", LEFT + 286.0, TOP, 6.0, shown, WHITE);
            c.stretched("widget/scroller", LEFT + 286.0, TOP + ((shown - h) * self.scroll / (all - shown)).floor(), 6.0, h, WHITE);
        }
        // Which thing a column tells of.
        if self.tab == 1 {
            let kind = ["mined", "broken", "crafted", "used", "picked_up", "dropped"][self.column];
            c.text(&self.word(&format!("stat_type.minecraft.{kind}")), 8.0, HEIGHT - 21.0, GREY);
        }
        c.push_button(&self.word("gui.done"), DONE, self.tab != 1, true);
    }
}

/// Where a column ends.
fn column(n: usize) -> f32 {
    LEFT + 75.0 + 40.0 * n as f32
}
