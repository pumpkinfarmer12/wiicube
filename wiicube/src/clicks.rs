//! What a click on a slot does, worked out here at once as Java does (AbstractContainerMenu.doClick),
//! so that nothing waits for the server. It hears what we think came of it and puts right whatever
//! it sees otherwise: a wrong guess lasts as long as the way there and back.

use std::sync::Arc;

use horizon_protocol::item::{Component, Hashed, Stack, component};

use crate::bundle;
use crate::pack::Item;
use crate::screen::{Kind, Slot};

/// ContainerInput, with the button that goes along. (The app has no buttons for two of them yet.)
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Input {
    /// Take or put: all of it, or half and one.
    Pickup { half: bool },
    /// To the other part of the screen.
    QuickMove,
    /// With a place of the hotbar.
    Swap(usize),
    /// Creative: a whole stack like it.
    Clone,
    /// Out into the world: all, or one.
    Throw { all: bool },
    /// Everything like what is held, up to a stack.
    PickupAll,
}

impl Input {
    /// The number and the button.
    pub fn wire(self) -> (i32, i8) {
        match self {
            Input::Pickup { half } => (0, i8::from(half)),
            Input::QuickMove => (1, 0),
            Input::Swap(i) => (2, i as i8),
            Input::Clone => (3, 2),
            Input::Throw { all } => (4, i8::from(all)),
            Input::PickupAll => (6, 0),
        }
    }
}

/// Outside the window.
pub const OUTSIDE: i32 = -999;

pub struct Clicks<'a> {
    pub kind: Kind,
    pub slots: &'a mut Vec<Slot>,
    pub carried: &'a mut Slot,
    pub items: &'a [Item],
    /// Where the player's own slots begin.
    pub first: usize,
    /// Which of the things in the bundle there is chosen; -1: none.
    pub chosen: i32,
    /// The crafter's slots that are shut, a bit each.
    pub shut: u16,
    pub changed: Vec<usize>,
    /// What was to be heard.
    pub heard: Option<&'static str>,
    /// What a furnace cooks and what burns in it, by item: only the server knows.
    pub furnace: Option<(&'a dyn Fn(i32) -> bool, &'a dyn Fn(i32) -> bool)>,
}

/// How many of them make a stack.
pub fn most(items: &[Item], s: &Stack) -> i32 {
    match s.component(component::MAX_STACK_SIZE) {
        Some(Component::Int(n)) => *n,
        _ => items.get(s.item as usize).map_or(64, |u| i32::from(u.stack)),
    }
}

/// ItemStack.isSameItemSameComponents.
pub fn same(a: &Stack, b: &Stack) -> bool {
    a.item == b.item && a.added == b.added && a.removed == b.removed
}

fn some(s: Stack) -> Slot {
    (s.count > 0).then(|| Arc::new(s))
}

fn many(s: &Slot, count: i32) -> Slot {
    s.as_deref().and_then(|s| some(Stack { count, ..s.clone() }))
}

fn count(s: &Slot) -> i32 {
    s.as_ref().map_or(0, |s| s.count)
}

impl Clicks<'_> {
    fn set(&mut self, i: usize, s: Slot) {
        self.slots[i] = s;
        if !self.changed.contains(&i) {
            self.changed.push(i);
        }
    }

    /// What comes out of a slot only (a result), and is taken whole.
    fn gives(&self, i: usize) -> bool {
        match self.kind {
            Kind::Own | Kind::Crafting => i == 0,
            Kind::Furnace(_) | Kind::Anvil | Kind::Grindstone | Kind::Merchant | Kind::Cartography => i == 2,
            Kind::Loom | Kind::Smithing => i == 3,
            Kind::Stonecutter => i == 1,
            Kind::Crafter => i == 45,
            _ => false,
        }
    }

    /// Whether a thing may lie in a slot; none if only the server knows.
    fn takes(&self, i: usize, s: &Stack) -> Option<bool> {
        if self.gives(i) {
            return Some(false);
        }
        let item = self.items.get(s.item as usize);
        let key = item.map_or("", |u| u.key.as_str());
        if i >= self.first {
            return Some(true);
        }
        match self.kind {
            Kind::Own if (5..9).contains(&i) => Some(self.worn(s) == Some(i)),
            Kind::Own | Kind::Crafting | Kind::Rows(_) | Kind::Grid | Kind::Hopper | Kind::Anvil | Kind::Merchant => Some(true),
            Kind::Shulker => Some(!key.ends_with("shulker_box")),
            Kind::Furnace(_) if i == 0 => Some(true),
            // FurnaceFuelSlot (buckets aren't let in here).
            Kind::Furnace(_) => self.furnace.map(|(_, burns)| burns(s.item)),
            Kind::Enchanting => Some(i == 0 || key == "lapis_lazuli"),
            Kind::Crafter => Some(self.shut >> i & 1 == 0),
            _ => None,
        }
    }

    /// Where it is worn, as a slot of the player's.
    fn worn(&self, s: &Stack) -> Option<usize> {
        let item = self.items.get(s.item as usize)?;
        match item.key.as_str() {
            "elytra" => Some(6),
            "carved_pumpkin" | "turtle_helmet" => Some(5),
            "shield" => Some(45),
            k if k.ends_with("_head") || k.ends_with("_skull") => Some(5),
            _ => item.worn.map(|(w, _)| 5 + w as usize),
        }
    }

    /// The most of it that lies in one slot.
    fn room(&self, i: usize, s: &Stack) -> i32 {
        let one = (self.kind == Kind::Own && (5..9).contains(&i)) || (self.kind == Kind::Enchanting && i == 0);
        if one { 1 } else { most(self.items, s) }
    }

    /// Does it; false if that is for the server to work out.
    pub fn click(&mut self, at: i32, input: Input, creative: bool) -> bool {
        if at == OUTSIDE {
            let Input::Pickup { half } = input else { return false };
            *self.carried = if half { many(self.carried, count(self.carried) - 1) } else { None };
            return true;
        }
        let i = at as usize;
        if i >= self.slots.len() {
            return false;
        }
        let here = self.slots[i].clone();
        match input {
            Input::Pickup { half } => self.pick(i, here, half),
            Input::QuickMove => self.quick(i, here),
            Input::Swap(to) => {
                let to = if to == 40 { if self.kind == Kind::Own { 45 } else { return false } } else { self.first + 27 + to };
                self.swap(i, here, to)
            }
            Input::Clone => {
                if let (true, None, Some(s)) = (creative, &self.carried, &here) {
                    *self.carried = many(&here, most(self.items, s));
                }
                true
            }
            Input::Throw { all } => {
                if self.carried.is_none() && here.is_some() {
                    self.set(i, if all || self.gives(i) { None } else { many(&here, count(&here) - 1) });
                }
                true
            }
            Input::PickupAll => {
                self.gather(i, here);
                true
            }
        }
    }

    /// BundleItem.overrideStackedOnOther and overrideOtherStackedOnMe: things go into a bundle and out of
    /// it. None if the click is like any other; else whether it is done.
    fn pack(&mut self, i: usize, here: &Slot, half: bool) -> Option<bool> {
        const IN: &str = "item.bundle.insert";
        const OUT: &str = "item.bundle.remove_one";
        const FULL: &str = "item.bundle.insert_fail";
        if let Some(c) = self.carried.clone().filter(|c| bundle::is(c)) {
            match here {
                Some(h) if !half => {
                    if self.gives(i) {
                        return Some(false);
                    }
                    let n = bundle::room(&c, h);
                    self.heard = Some(if n > 0 { IN } else { FULL });
                    if n > 0 {
                        *self.carried = some(bundle::put(&c, h, n));
                        self.set(i, many(here, h.count - n));
                    }
                    return Some(true);
                }
                None if half => {
                    let Some((rest, out)) = bundle::take(&c, -1) else { return Some(true) };
                    let n = match self.takes(i, &out) {
                        None => return Some(false),
                        Some(ok) => if ok { out.count.min(self.room(i, &out)) } else { 0 },
                    };
                    if n == out.count {
                        self.heard = Some(OUT);
                    }
                    let left = out.count - n;
                    *self.carried = some(if left > 0 { bundle::put(&rest, &out, left) } else { rest });
                    self.set(i, some(Stack { count: n, ..out }));
                    return Some(true);
                }
                _ => {}
            }
        }
        let h = here.as_ref().filter(|h| bundle::is(h))?;
        let c = self.carried.clone();
        if c.is_some() == half {
            return None;
        }
        if self.takes(i, h) != Some(true) {
            return Some(false);
        }
        if let Some(c) = c {
            let n = bundle::room(h, &c);
            self.heard = Some(if n > 0 { IN } else { FULL });
            if n > 0 {
                self.set(i, some(bundle::put(h, &c, n)));
                *self.carried = many(self.carried, c.count - n);
            }
        } else if let Some((rest, out)) = bundle::take(h, self.chosen) {
            self.heard = Some(OUT);
            self.set(i, some(rest));
            *self.carried = some(out);
        }
        Some(true)
    }

    fn pick(&mut self, i: usize, here: Slot, half: bool) -> bool {
        if let Some(done) = self.pack(i, &here, half) {
            return done;
        }
        let (Some(h), Some(c)) = (here.as_deref(), self.carried.clone()) else {
            match (&here, self.carried.clone()) {
                (Some(h), None) => {
                    let n = if half && !self.gives(i) { (h.count + 1) / 2 } else { h.count };
                    *self.carried = many(&here, n);
                    self.set(i, many(&here, h.count - n));
                }
                (None, Some(c)) => {
                    match self.takes(i, &c) {
                        None => return false,
                        Some(false) => return true,
                        Some(true) => {}
                    }
                    let n = if half { 1 } else { c.count }.min(self.room(i, &c));
                    self.set(i, many(self.carried, n));
                    *self.carried = many(self.carried, c.count - n);
                }
                _ => {}
            }
            return true;
        };
        let alike = same(h, &c);
        match self.takes(i, &c) {
            None => return false,
            Some(true) if alike => {
                let n = if half { 1 } else { c.count }.min(self.room(i, &c) - h.count).max(0);
                if n > 0 {
                    self.set(i, many(&here, h.count + n));
                    *self.carried = many(self.carried, c.count - n);
                }
            }
            Some(true) => {
                if c.count <= self.room(i, &c) {
                    let was = std::mem::replace(self.carried, here.clone());
                    self.set(i, was);
                }
            }
            Some(false) if alike => {
                // Out of a result, onto what is held, if all of it fits.
                let room = most(self.items, &c) - c.count;
                let n = if self.gives(i) { h.count } else { h.count.min(room) };
                if n <= room && n > 0 {
                    *self.carried = many(self.carried, c.count + n);
                    self.set(i, many(&here, h.count - n));
                }
            }
            Some(false) => {}
        }
        true
    }

    fn swap(&mut self, i: usize, here: Slot, to: usize) -> bool {
        let source = self.slots[to].clone();
        match (&source, &here) {
            (None, None) => {}
            (None, Some(_)) => {
                self.set(to, here);
                self.set(i, None);
            }
            (Some(s), _) => {
                match self.takes(i, s) {
                    None => return false,
                    Some(false) => return true,
                    Some(true) => {}
                }
                let room = self.room(i, s);
                if s.count > room {
                    // The rest stays, if there was nothing to come back.
                    if here.is_none() {
                        self.set(i, many(&source, room));
                        self.set(to, many(&source, s.count - room));
                    }
                } else {
                    self.set(to, here);
                    self.set(i, source);
                }
            }
        }
        true
    }

    /// quickMoveStack of the screens that are only chests, of the player's own, and (on the server) furnaces.
    fn quick(&mut self, i: usize, here: Slot) -> bool {
        let Some(h) = here.as_deref() else { return true };
        let (first, end) = (self.first, self.slots.len());
        let ways: Vec<(usize, usize, bool)> = match self.kind {
            // The outcome of crafting, and crafting again, is the server's.
            Kind::Own if i == 0 => return false,
            Kind::Own => {
                let wear = self.worn(h).filter(|w| i >= 9 && i != *w && self.slots[*w].is_none());
                match i {
                    1..9 => vec![(9, 45, false)],
                    _ if wear.is_some() => vec![(wear.unwrap_or(0), wear.unwrap_or(0) + 1, false)],
                    9..36 => vec![(36, 45, false)],
                    36..45 => vec![(9, 36, false)],
                    _ => vec![(9, 45, false)],
                }
            }
            Kind::Rows(_) | Kind::Grid | Kind::Hopper | Kind::Shulker => vec![if i < first { (first, end, true) } else { (0, first, false) }],
            // AbstractFurnaceMenu.quickMoveStack.
            Kind::Furnace(_) => {
                let Some((cooks, burns)) = self.furnace else { return false };
                match i {
                    2 => vec![(3, 39, true)],
                    0 | 1 => vec![(3, 39, false)],
                    _ if cooks(h.item) => vec![(0, 1, false)],
                    _ if burns(h.item) => vec![(1, 2, false)],
                    3..30 => vec![(30, 39, false)],
                    _ => vec![(3, 30, false)],
                }
            }
            _ => return false,
        };
        let mut left = h.count;
        for (from, to, back) in ways {
            left = self.into(h, left, from, to, back);
        }
        if left != h.count {
            self.set(i, many(&here, left));
        }
        true
    }

    /// AbstractContainerMenu.moveItemStackTo: first onto what is like it, then into an empty place.
    fn into(&mut self, s: &Stack, mut left: i32, from: usize, to: usize, back: bool) -> i32 {
        let order: Vec<usize> = if back { (from..to).rev().collect() } else { (from..to).collect() };
        if most(self.items, s) > 1 {
            for &k in &order {
                let there = self.slots[k].clone();
                let Some(t) = there.as_deref().filter(|t| left > 0 && same(t, s)) else { continue };
                let n = left.min(self.room(k, s) - t.count).max(0);
                if n > 0 {
                    self.set(k, many(&there, t.count + n));
                    left -= n;
                }
            }
        }
        if left > 0
            && let Some(&k) = order.iter().find(|k| self.slots[**k].is_none() && self.takes(**k, s) == Some(true))
        {
            let n = left.min(self.room(k, s));
            self.set(k, some(Stack { count: n, ..s.clone() }));
            left -= n;
        }
        left
    }

    fn gather(&mut self, i: usize, here: Slot) {
        let Some(c) = self.carried.clone() else { return };
        if here.is_some() && !self.gives(i) {
            return;
        }
        let (full, mut have) = (most(self.items, &c), c.count);
        // First what isn't a whole stack.
        for whole in [false, true] {
            for k in 0..self.slots.len() {
                let there = self.slots[k].clone();
                let Some(t) = there.as_deref().filter(|t| have < full && same(t, &c) && !self.gives(k)) else { continue };
                if !whole && t.count >= full {
                    continue;
                }
                let n = t.count.min(full - have);
                have += n;
                self.set(k, many(&there, t.count - n));
            }
        }
        *self.carried = many(self.carried, have);
    }
}

/// As the server is told of a stack.
pub fn hashed(s: &Slot) -> Option<Hashed> {
    s.as_deref().map(Hashed::of)
}
