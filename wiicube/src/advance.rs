//! Advancements: what the server says of them, the note that slides in when one is made
//! (`AdvancementToast`, `RecipeToast`), and their screen (`AdvancementsScreen`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use horizon_protocol::packets::play::{self, Serverbound};
use horizon_protocol::packets::recipes::{HolderSet, RecipeBookAdd, RecipeDisplay, SlotDisplay};
use horizon_protocol::text::format_java;

use crate::controls::Controls;
use crate::text::{Words, rich};
use crate::ui::{Canvas, HEIGHT, Stack, WHITE, WIDTH};

const INSIDE: [f32; 2] = [234.0, 113.0];
const LEFT: f32 = (WIDTH - 252.0) / 2.0;
const TOP: f32 = (HEIGHT - 140.0) / 2.0;
const DONE: [f32; 4] = [WIDTH / 2.0 - 100.0, HEIGHT - 27.0, 200.0, 20.0];
/// How the game's own are ordered; others follow.
const FIRST: [&str; 5] = ["minecraft:story/root", "minecraft:nether/root", "minecraft:end/root", "minecraft:adventure/root", "minecraft:husbandry/root"];
/// Tabs above the window, then below it.
const TABS: usize = 8;

struct One {
    id: String,
    parent: Option<String>,
    shown: Option<Shown>,
    needs: Vec<Vec<String>>,
    at: [f32; 2],
}

struct Shown {
    title: String,
    about: String,
    icon: Stack,
    /// 0 a task, 1 a challenge, 2 a goal.
    frame: i32,
    toast: bool,
    hidden: bool,
    background: Option<String>,
}

/// One to be seen in the open tab: which, the one it follows, where.
struct Widget {
    one: usize,
    after: Option<usize>,
    at: [f32; 2],
    done: bool,
    /// Hidden until it is made.
    secret: bool,
}

struct Toast {
    label: String,
    /// What it is about; a recipe's is about recipes in general.
    text: String,
    icons: Vec<(Option<Stack>, Stack)>,
    /// 0 a task, 1 a challenge, 2 a goal, 3 recipes.
    frame: i32,
    slot: Option<usize>,
    showing: bool,
    /// Milliseconds since it began to come or go, and since it was all there.
    moved: f32,
    there: f32,
}

#[derive(Default)]
pub struct Advancements {
    list: Vec<One>,
    done: HashMap<String, HashSet<String>>,
    toasts: Vec<Toast>,
    last: Option<Instant>,
    pub open: bool,
    tab: Option<String>,
    widgets: Vec<Widget>,
    stale: bool,
    focus: usize,
    scroll: Option<[f32; 2]>,
    fade: f32,
    words: Arc<Words>,
}

fn frame(kind: i32, done: bool) -> String {
    let kind = ["task", "challenge", "goal"][kind.clamp(0, 2) as usize];
    format!("advancements/{kind}_frame_{}", if done { "obtained" } else { "unobtained" })
}

impl Advancements {
    pub fn new(words: Arc<Words>) -> Advancements {
        Advancements { words, ..Advancements::default() }
    }

    pub fn left(&mut self) {
        *self = Advancements::new(self.words.clone());
    }

    fn word(&self, key: &str) -> String {
        self.words.get(key).cloned().unwrap_or_else(|| key.into())
    }

    /// How many of its needs are met, of how many.
    fn counts(&self, i: usize) -> (usize, usize) {
        let one = &self.list[i];
        let met = self.done.get(&one.id).map_or(0, |d| one.needs.iter().filter(|any| any.iter().any(|c| d.contains(c))).count());
        (met, one.needs.len())
    }

    fn is_done(&self, i: usize) -> bool {
        let (met, all) = self.counts(i);
        all > 0 && met == all
    }

    /// Takes what is said of them (ClientAdvancements.update).
    pub fn update(&mut self, p: play::UpdateAdvancements) {
        if p.reset {
            self.list.clear();
            self.done.clear();
        }
        self.stale = true;
        self.list.retain(|o| !p.removed.contains(&o.id));
        for a in p.added {
            self.list.retain(|o| o.id != a.id);
            let shown = a.display.map(|d| Shown {
                title: rich(&d.title, &self.words),
                about: rich(&d.description, &self.words),
                icon: crate::screen::seen(&d.icon),
                frame: d.frame,
                toast: d.show_toast,
                hidden: d.hidden,
                background: d.background.map(|b| b.strip_prefix("minecraft:").unwrap_or(&b).to_string()),
            });
            self.list.push(One { id: a.id, parent: a.parent, shown, needs: a.requirements, at: [(a.x * 28.0).floor(), (a.y * 27.0).floor()] });
        }
        for (id, criteria) in p.progress {
            let got: HashSet<String> = criteria.into_iter().filter(|c| c.1.is_some()).map(|c| c.0).collect();
            self.done.insert(id.clone(), got);
            let Some(i) = self.list.iter().position(|o| o.id == id).filter(|i| !p.reset && p.show && self.is_done(*i)) else { continue };
            let Some(s) = self.list[i].shown.as_ref().filter(|s| s.toast) else { continue };
            let label = self.word(["advancements.toast.task", "advancements.toast.challenge", "advancements.toast.goal"][s.frame.clamp(0, 2) as usize]);
            self.toasts.push(Toast { label, text: s.title.clone(), icons: vec![(None, s.icon)], frame: s.frame, slot: None, showing: true, moved: 0.0, there: 0.0 });
        }
    }

    /// Recipes were learned: where each is made, and what it makes.
    pub fn learned(&mut self, recipes: Vec<(Option<Stack>, Stack)>) {
        if recipes.is_empty() {
            return;
        }
        if let Some(t) = self.toasts.iter_mut().find(|t| t.frame == 3 && t.showing) {
            t.icons.extend(recipes);
            t.there = 0.0;
            return;
        }
        let (label, text) = (self.word("recipe.toast.title"), self.word("recipe.toast.description"));
        self.toasts.push(Toast { label, text, icons: recipes, frame: 3, slot: None, showing: true, moved: 0.0, there: 0.0 });
    }

    /// The notes at the top right; says what is to be heard.
    pub fn draw_toasts(&mut self, c: &mut Canvas) -> Option<&'static str> {
        let now = Instant::now();
        let ms = self.last.replace(now).map_or(0.0, |l| now.duration_since(l).as_secs_f32() * 1000.0).min(100.0);
        let mut heard = None;
        for i in 0..self.toasts.len() {
            if self.toasts[i].slot.is_some() {
                continue;
            }
            let Some(free) = (0..5).find(|s| !self.toasts.iter().any(|t| t.slot == Some(*s))) else { break };
            self.toasts[i].slot = Some(free);
            heard = Some(if self.toasts[i].frame == 1 { "ui.toast.challenge_complete" } else { "ui.toast.in" });
        }
        for t in &mut self.toasts {
            let Some(slot) = t.slot else { continue };
            t.moved += ms;
            if t.showing && t.moved > 600.0 {
                t.there += ms;
                if t.there >= 5000.0 {
                    (t.showing, t.moved) = (false, 0.0);
                    heard = heard.or(Some("ui.toast.out"));
                }
            }
            let along = (t.moved / 600.0).clamp(0.0, 1.0).powi(2);
            let x = WIDTH - 160.0 * if t.showing { along } else { 1.0 - along };
            let y = 32.0 * slot as f32;
            if t.frame == 3 {
                c.sprite("toast/recipe", x, y);
                c.plain(&t.label, x + 30.0, y + 7.0, [0x50, 0, 0x50, 255]);
                c.plain(&t.text, x + 30.0, y + 18.0, [0, 0, 0, 255]);
                let n = (t.there / (5000.0 / t.icons.len() as f32).max(1.0)) as usize % t.icons.len();
                let (station, made) = t.icons[n];
                if let Some(s) = station {
                    c.scaled(x + 3.0 * 0.6, y + 3.0 * 0.6, 0.6, 0.0, |c| c.item(s, 0.0, 0.0));
                }
                c.item(made, x + 8.0, y + 8.0);
                continue;
            }
            c.sprite("toast/advancement", x, y);
            let ink = if t.frame == 1 { [255, 136, 255, 255] } else { [255, 255, 0, 255] };
            let lines = c.wrap(&t.text, 125.0);
            if lines.len() == 1 {
                c.plain(&t.label, x + 30.0, y + 7.0, ink);
                c.plain(&lines[0], x + 30.0, y + 18.0, WHITE);
            } else if t.there < 1500.0 {
                let a = ((1500.0 - t.there) / 300.0).clamp(0.0, 1.0);
                c.plain(&t.label, x + 30.0, y + 11.0, [ink[0], ink[1], ink[2], (a * 255.0) as u8]);
            } else {
                let a = ((t.there - 1500.0) / 300.0).clamp(0.0, 1.0);
                for (i, l) in lines.iter().enumerate() {
                    c.plain(l, x + 30.0, y + 16.0 - (lines.len() * 9 / 2) as f32 + 9.0 * i as f32, [255, 255, 255, (a * 252.0) as u8]);
                }
            }
            c.item(t.icons[0].1, x + 8.0, y + 8.0);
        }
        self.toasts.retain(|t| t.showing || t.moved <= 600.0);
        heard
    }

    /// The first of each tree, in the order of the tabs.
    fn tabs(&self) -> Vec<usize> {
        let mut t: Vec<usize> = (0..self.list.len()).filter(|&i| self.list[i].parent.is_none() && self.list[i].shown.as_ref().is_some_and(|s| s.background.is_some())).collect();
        t.sort_by_key(|&i| (FIRST.iter().position(|f| *f == self.list[i].id).unwrap_or(FIRST.len()), self.list[i].id.clone()));
        t.truncate(TABS * 2);
        t
    }

    pub fn show(&mut self) -> Serverbound {
        self.open = true;
        self.pick(0)
    }

    /// Another tab, so many on.
    fn pick(&mut self, by: isize) -> Serverbound {
        let tabs = self.tabs();
        let at = tabs.iter().position(|&i| Some(&self.list[i].id) == self.tab.as_ref()).unwrap_or(0);
        self.tab = (!tabs.is_empty()).then(|| self.list[tabs[(at as isize + by).rem_euclid(tabs.len() as isize) as usize]].id.clone());
        (self.stale, self.scroll, self.fade) = (true, None, 0.0);
        self.focus = 0;
        Serverbound::SeenAdvancements(play::SeenAdvancements { action: 0, tab: self.tab.clone() })
    }

    /// What is in the open tab, and where.
    fn plan(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, o) in self.list.iter().enumerate() {
            if let Some(p) = &o.parent {
                children.entry(p).or_default().push(i);
            }
        }
        let root = self.list.iter().position(|o| Some(&o.id) == self.tab.as_ref());
        let mut out: Vec<Widget> = Vec::new();
        let mut todo: Vec<(usize, Option<usize>)> = root.map(|r| (r, None)).into_iter().collect();
        while let Some((i, after)) = todo.pop() {
            let mut next = after;
            if let Some(s) = &self.list[i].shown {
                let done = self.is_done(i);
                out.push(Widget { one: i, after, at: self.list[i].at, done, secret: s.hidden && !done });
                next = Some(out.len() - 1);
            }
            todo.extend(children.get(self.list[i].id.as_str()).into_iter().flatten().rev().map(|k| (*k, next)));
        }
        self.widgets = out;
        self.focus = self.focus.min(self.widgets.len().saturating_sub(1));
    }

    /// Least and most of where they are.
    fn bounds(&self) -> [f32; 4] {
        self.widgets.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, w| [b[0].min(w.at[0]), b[1].min(w.at[1]), b[2].max(w.at[0] + 28.0), b[3].max(w.at[1] + 27.0)])
    }

    fn held(&self, s: [f32; 2]) -> [f32; 2] {
        let b = self.bounds();
        let middle = [(INSIDE[0] / 2.0 - (b[2] + b[0]) / 2.0).floor(), (INSIDE[1] / 2.0 - (b[3] + b[1]) / 2.0).floor()];
        std::array::from_fn(|i| if b[i + 2] - b[i] > INSIDE[i] { s[i].clamp(-(b[i + 2] - INSIDE[i]), -b[i]) } else { middle[i] })
    }

    /// True if there was something to hear, and what is to be sent.
    pub fn input(&mut self, c: &Controls, dt: f32) -> (bool, Option<Serverbound>) {
        self.plan();
        let mut close = c.b || c.a || c.plus;
        let mut moved = false;
        let s = self.scroll.unwrap_or([0.0; 2]);
        if let Some((x, y)) = c.touch {
            close |= (DONE[0]..DONE[0] + DONE[2]).contains(&x) && (DONE[1]..DONE[1] + DONE[3]).contains(&y);
            let tabs = self.tabs();
            let on = (0..tabs.len()).find(|n| {
                let [tx, ty] = place(*n);
                (tx..tx + 28.0).contains(&x) && (ty..ty + 32.0).contains(&y)
            });
            if let Some(n) = on.filter(|_| tabs.len() > 1) {
                self.tab = Some(self.list[tabs[n]].id.clone());
                return (true, Some(self.pick(0)));
            }
            let (ix, iy) = (x - LEFT - 9.0 - s[0], y - TOP - 18.0 - s[1]);
            if let Some(n) = self.widgets.iter().position(|w| !w.secret && (w.at[0]..w.at[0] + 28.0).contains(&ix) && (w.at[1]..w.at[1] + 27.0).contains(&iy)) {
                self.focus = n;
            }
        }
        if close {
            self.open = false;
            return (true, Some(Serverbound::SeenAdvancements(play::SeenAdvancements { action: 1, tab: None })));
        }
        if c.l || c.r || c.zl || c.zr {
            return (true, Some(self.pick(if c.l || c.zl { -1 } else { 1 })));
        }
        for (go, dx, dy) in [(c.left, -1.0, 0.0), (c.right, 1.0, 0.0), (c.up, 0.0, -1.0), (c.down, 0.0, 1.0f32)] {
            let Some(from) = self.widgets.get(self.focus).filter(|_| go).map(|w| w.at) else { continue };
            let cost = |w: &Widget| {
                let (x, y) = (w.at[0] - from[0], w.at[1] - from[1]);
                let (along, across): (f32, f32) = (x * dx + y * dy, (x * dy).abs() + (y * dx).abs());
                (along > 1.0).then_some(along + across * 2.0)
            };
            let next = self.widgets.iter().enumerate().filter(|(_, w)| !w.secret).filter_map(|(i, w)| Some((i, cost(w)?))).min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, _)) = next {
                (self.focus, moved) = (i, true);
            }
        }
        if moved
            && let Some(w) = self.widgets.get(self.focus)
        {
            // Far enough in for its words.
            let to = [(-w.at[0] + 30.0, -w.at[0] + INSIDE[0] - 60.0), (-w.at[1] + 25.0, -w.at[1] + INSIDE[1] - 50.0)];
            self.scroll = Some(std::array::from_fn(|i| s[i].clamp(to[i].0.min(to[i].1), to[i].1.max(to[i].0))));
        }
        let (rx, ry) = c.right_stick;
        if rx.abs() > 0.2 || ry.abs() > 0.2 {
            let s = self.scroll.unwrap_or_default();
            self.scroll = Some([s[0] - rx * dt * 240.0, s[1] + ry * dt * 240.0]);
        }
        self.scroll = self.scroll.map(|s| self.held(s));
        (false, None)
    }

    pub fn draw(&mut self, c: &mut Canvas, dt: f32) {
        self.plan();
        let scroll = match self.scroll {
            Some(s) => s,
            None => {
                let b = self.bounds();
                let s = if self.widgets.is_empty() { [0.0; 2] } else { self.held([117.0 - (b[2] + b[0]) / 2.0, 56.0 - (b[3] + b[1]) / 2.0]) };
                // Where one begins: the first of them.
                let s = if b[2] - b[0] > INSIDE[0] { self.held([0.0, s[1]]) } else { s };
                self.scroll = Some(s);
                s
            }
        };
        let [sx, sy] = scroll.map(f32::floor);
        let (ix, iy) = (LEFT + 9.0, TOP + 18.0);
        c.rect(0.0, 0.0, WIDTH, HEIGHT, [16, 16, 16, 160]);
        c.centred(&self.word("gui.advancements"), 12.0, WHITE);
        let tabs = self.tabs();
        let root = tabs.iter().copied().find(|&i| Some(&self.list[i].id) == self.tab.as_ref());
        let inside = Some([ix, iy, ix + INSIDE[0], iy + INSIDE[1]]);
        if let Some(root) = root {
            let bg = self.list[root].shown.as_ref().and_then(|s| s.background.clone()).unwrap_or_default();
            c.clip(inside);
            c.rect(ix, iy, INSIDE[0], INSIDE[1], [0, 0, 0, 255]);
            for x in -1..=15 {
                for y in -1..=8 {
                    c.sprite(&bg, ix + sx % 16.0 + 16.0 * x as f32, iy + sy % 16.0 + 16.0 * y as f32);
                }
            }
            // What can be seen of it.
            let seen = |p: [f32; 2], q: [f32; 2]| p[0].max(q[0]) + sx > -32.0 && p[0].min(q[0]) + sx < INSIDE[0] && p[1].max(q[1]) + sy > -32.0 && p[1].min(q[1]) + sy < INSIDE[1];
            for dark in [true, false] {
                let ink = if dark { [0, 0, 0, 255] } else { WHITE };
                for w in &self.widgets {
                    let Some(p) = w.after.map(|p| self.widgets[p].at) else { continue };
                    if !seen(p, w.at) {
                        continue;
                    }
                    let (ox, oy) = (ix + sx, iy + sy);
                    let (from, split, py) = (ox + p[0] + 13.0, ox + p[0] + 30.0, oy + p[1] + 13.0);
                    let (mx, my) = (ox + w.at[0] + 13.0, oy + w.at[1] + 13.0);
                    let (g, t) = if dark { (1.0, 3.0) } else { (0.0, 1.0) };
                    c.rect(from, py - g, split - from + 1.0, t, ink);
                    c.rect(split, my - g, mx - split, t, ink);
                    c.rect(split - g, py.min(my) - g, t, (py - my).abs() + t, ink);
                }
            }
            for w in self.widgets.iter().filter(|w| !w.secret && seen(w.at, w.at)) {
                let Some(s) = &self.list[w.one].shown else { continue };
                let (x, y) = (ix + sx + w.at[0], iy + sy + w.at[1]);
                c.sprite(&frame(s.frame, w.done), x + 3.0, y);
                c.item(s.icon, x + 8.0, y + 5.0);
            }
            c.clip(None);
        } else {
            c.rect(ix, iy, INSIDE[0], INSIDE[1], [0, 0, 0, 255]);
            c.centred_at(&self.word("advancements.empty"), ix + 117.0, iy + 52.0, WHITE);
            c.centred_at(&self.word("advancements.sad_label"), ix + 117.0, iy + 104.0, WHITE);
        }
        if tabs.len() > 1 {
            for (n, &t) in tabs.iter().enumerate() {
                let [x, y] = place(n);
                let part = ["left", "middle", "right"][if n % TABS == 0 { 0 } else if n % TABS == TABS - 1 { 2 } else { 1 }];
                let side = if n < TABS { "above" } else { "below" };
                c.sprite(&format!("advancements/tab_{side}_{part}{}", if Some(t) == root { "_selected" } else { "" }), x, y);
                if let Some(s) = &self.list[t].shown {
                    c.item(s.icon, x + 6.0, y + if n < TABS { 9.0 } else { 6.0 });
                }
            }
        }
        c.sprite("advancements/window", LEFT, TOP);
        if tabs.len() > 1
            && let Some(n) = tabs.iter().position(|t| Some(*t) == root)
        {
            // The open one's tab runs into the window.
            let [x, y] = place(n);
            let part = ["left", "middle", "right"][if n % TABS == 0 { 0 } else if n % TABS == TABS - 1 { 2 } else { 1 }];
            c.sprite(&format!("advancements/tab_{}_{part}_selected", if n < TABS { "above" } else { "below" }), x, y);
            if let Some(s) = &self.list[tabs[n]].shown {
                c.item(s.icon, x + 6.0, y + if n < TABS { 9.0 } else { 6.0 });
            }
        }
        let title = root.and_then(|r| self.list[r].shown.as_ref()).map_or_else(|| self.word("gui.advancements"), |s| s.title.clone());
        c.plain(&title, LEFT + 8.0, TOP + 6.0, [64, 64, 64, 255]);
        c.push_button(&self.word("gui.done"), DONE, false, true);
        if tabs.len() > 1 {
            c.button("L", LEFT - 16.0, TOP - 18.0);
            c.button("R", LEFT + 256.0, TOP - 18.0);
        }
        if root.is_some() && !self.widgets.is_empty() {
            self.fade = (self.fade + 1.2 * dt).min(0.3);
            c.rect(ix, iy, INSIDE[0], INSIDE[1], [0, 0, 0, (self.fade * 255.0) as u8]);
            self.draw_focus(c, ix, iy, sx, sy);
        }
    }

    /// AdvancementWidget.extractHover: what the chosen one is about.
    fn draw_focus(&self, c: &mut Canvas, ix: f32, iy: f32, sx: f32, sy: f32) {
        let Some(w) = self.widgets.get(self.focus).filter(|w| !w.secret) else { return };
        let Some(s) = &self.list[w.one].shown else { return };
        let (x, y) = (sx + w.at[0], sy + w.at[1]);
        let (got, all) = self.counts(w.one);
        let title = c.wrap(&s.title, 163.0);
        let count = |got: usize| format_java(&self.word("advancements.progress"), &[got.to_string(), all.to_string()]);
        let progress = (all > 1).then(|| count(got));
        let mut wide = 29.0 + title.iter().map(|l| c.width(l)).fold(80.0, f32::max) + if all > 1 { c.width(&count(all)) + 8.0 } else { 0.0 };
        let about = format!("{}{}", if s.frame == 1 { "§5" } else { "§a" }, s.about);
        let mut lines = Vec::new();
        let mut best = f32::MAX;
        for off in [0.0, 10.0, -10.0, 25.0, -25.0] {
            let l = c.wrap(&about, wide - off);
            let d = (l.iter().map(|l| c.width(l)).fold(0.0, f32::max) - wide).abs();
            if d < best {
                (best, lines) = (d, l);
            }
            if d <= 10.0 {
                break;
            }
        }
        wide = lines.iter().map(|l| c.width(l)).fold(wide, f32::max) + 8.0;
        let bar = 9.0 * title.len() as f32 + 17.0;
        let top = y + ((26.0 - bar) / 2.0).trunc();
        let (text, left_side) = (lines.len() as f32 * 9.0, LEFT + x + wide + 26.0 >= WIDTH);
        let up = top + bar + 6.0 + text >= INSIDE[1];
        let part = if all == 0 { 0.0 } else { got as f32 / all as f32 };
        let mut first = (part * wide).floor();
        let (a, b, whole) = if part >= 1.0 {
            first = (wide / 2.0).floor();
            (true, true, true)
        } else if first < 2.0 {
            first = (wide / 2.0).floor();
            (false, false, false)
        } else if first > wide - 2.0 {
            first = (wide / 2.0).floor();
            (true, true, false)
        } else {
            (true, false, false)
        };
        let from = if left_side { x - wide + 32.0 } else { x };
        if !lines.is_empty() {
            let tall = bar + 6.0 + text;
            c.stretched("advancements/title_box", ix + from, iy + if up { top + bar - tall } else { top }, wide, tall, WHITE);
        }
        let boxed = |done: bool| if done { "advancements/box_obtained" } else { "advancements/box_unobtained" };
        if a == b {
            c.stretched(boxed(a), ix + from, iy + top, wide, bar, WHITE);
        } else {
            for (done, l, r) in [(a, from, from + first), (b, from + first, from + wide)] {
                c.clip(Some([ix + l, iy + top, ix + r, iy + top + bar]));
                c.stretched(boxed(done), ix + from, iy + top, wide, bar, WHITE);
            }
            c.clip(None);
        }
        c.sprite(&frame(s.frame, whole), ix + x + 3.0, iy + y);
        let pw = progress.as_ref().map_or(0.0, |p| c.width(p));
        let (tx, px) = if left_side { (from + 5.0, x - pw) } else { (x + 32.0, x + wide - pw - 5.0) };
        for (i, l) in title.iter().enumerate() {
            c.text(l, ix + tx, iy + top + 9.0 + 9.0 * i as f32, WHITE);
        }
        if let Some(p) = &progress {
            c.text(p, ix + px, iy + top + 9.0, WHITE);
        }
        for (i, l) in lines.iter().enumerate() {
            c.text(l, ix + from + 5.0, iy + if up { top - text + 1.0 } else { top + bar } + 9.0 * i as f32, [85, 255, 85, 255]);
        }
        c.item(s.icon, ix + x + 8.0, iy + y + 5.0);
    }
}

/// A tab's corner.
fn place(n: usize) -> [f32; 2] {
    [LEFT + 32.0 * (n % TABS) as f32, if n < TABS { TOP - 28.0 } else { TOP + 136.0 }]
}

/// The recipes the server wants shown (a toast each): where each is made, and what it makes.
pub fn recipes(p: &RecipeBookAdd) -> Vec<(Option<Stack>, Stack)> {
    fn one(d: &SlotDisplay) -> Option<Stack> {
        let plain = |item| Stack::plain(item, 1);
        match d {
            SlotDisplay::Item(i) => Some(plain(*i)),
            SlotDisplay::ItemStack(s) => Some(crate::screen::seen(s)),
            SlotDisplay::Tag(HolderSet::Items(i)) => i.first().map(|i| plain(*i)),
            SlotDisplay::WithRemainder { input: d, .. } | SlotDisplay::WithAnyPotion(d) | SlotDisplay::OnlyWithComponent(d, _) | SlotDisplay::SmithingTrim { base: d, .. } | SlotDisplay::Dyed { target: d, .. } => one(d),
            SlotDisplay::Composite(list) => list.iter().find_map(one),
            _ => None,
        }
    }
    let station = |d: &RecipeDisplay| match d {
        RecipeDisplay::Shapeless { station, .. } | RecipeDisplay::Shaped { station, .. } | RecipeDisplay::Furnace { station, .. } | RecipeDisplay::Stonecutter { station, .. } | RecipeDisplay::Smithing { station, .. } => one(station),
    };
    p.entries.iter().filter(|e| e.flags & 1 != 0).filter_map(|e| Some((station(&e.display), one(e.display.result())?))).collect()
}
