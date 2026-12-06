//! Bundles: what is in them, what still fits, and how that is shown (BundleContents, BundleItem,
//! ClientBundleTooltip).

use std::sync::OnceLock;

use horizon_protocol::item::{Component, Stack, component as c};

use crate::pack::Item;
use crate::screen::{Names, seen};
use crate::ui::{Canvas, WHITE};

/// For each item: how many make a stack, whether it is a bundle, whether it may go into one.
static KINDS: OnceLock<Vec<(u8, bool, bool)>> = OnceLock::new();

pub fn learn(items: &[Item]) {
    let _ = KINDS.set(items.iter().map(|i| (i.stack.max(1) as u8, i.key.ends_with("bundle"), !i.key.ends_with("shulker_box"))).collect());
}

fn kind(s: &Stack) -> (u8, bool, bool) {
    KINDS.get().and_then(|k| k.get(s.item as usize)).copied().unwrap_or((64, false, true))
}

pub fn is(s: &Stack) -> bool {
    kind(s).1
}

/// What is in one, the last thing put in first.
pub fn inside(s: &Stack) -> &[Stack] {
    match s.component(c::BUNDLE_CONTENTS) {
        Some(Component::Stacks(list)) => list,
        _ => &[],
    }
}

/// How much of a bundle one of these takes.
fn weight(s: &Stack) -> f64 {
    if is(s) {
        return 1.0 / 16.0 + full(s);
    }
    if matches!(s.component(c::BEES), Some(Component::Raw(b)) if b.first().is_some_and(|n| *n > 0)) {
        return 1.0;
    }
    let most = match s.component(c::MAX_STACK_SIZE) {
        Some(Component::Int(n)) => *n,
        _ => i32::from(kind(s).0),
    };
    1.0 / f64::from(most.max(1))
}

/// How full one is, up to 1.
pub fn full(s: &Stack) -> f64 {
    inside(s).iter().map(|s| weight(s) * f64::from(s.count)).sum()
}

/// What the sums of fractions are off by.
const CLOSE: f64 = 1.0e-9;

/// How many of `what` still fit.
pub fn room(bundle: &Stack, what: &Stack) -> i32 {
    if what.count <= 0 || !kind(what).2 { 0 } else { (((1.0 - full(bundle)) / weight(what) + CLOSE) as i32).clamp(0, what.count) }
}

fn with(bundle: &Stack, list: Vec<Stack>) -> Stack {
    let mut s = Stack { item: bundle.item, count: bundle.count, added: bundle.added.clone(), removed: bundle.removed.clone(), wire: Default::default() };
    s.added.retain(|a| a.0 != c::BUNDLE_CONTENTS);
    if !list.is_empty() {
        s.added.push((c::BUNDLE_CONTENTS, Component::Stacks(list)));
    }
    s
}

/// The bundle with so many of `what` in it.
pub fn put(bundle: &Stack, what: &Stack, count: i32) -> Stack {
    let mut list = inside(bundle).to_vec();
    let alike = (kind(what).0 > 1).then(|| list.iter().position(|s| crate::clicks::same(s, what))).flatten();
    let had = alike.map_or(0, |i| list.remove(i).count);
    list.insert(0, Stack { count: had + count, ..what.clone() });
    with(bundle, list)
}

/// The bundle without the chosen thing, or else the last one put in, and that.
pub fn take(bundle: &Stack, chosen: i32) -> Option<(Stack, Stack)> {
    let mut list = inside(bundle).to_vec();
    if list.is_empty() {
        return None;
    }
    let i = usize::try_from(chosen).ok().filter(|i| *i < list.len()).unwrap_or(0);
    let out = list.remove(i);
    Some((with(bundle, list), out))
}

/// How many of the things in one are shown (getNumberOfItemsToShow).
pub fn shown(s: &Stack) -> i32 {
    let n = inside(s).len() as i32;
    n.min(if n > 12 { 11 } else { 12 } - (4 - n % 4) % 4)
}

/// The bar under its picture: how wide, and whether it is full.
pub fn bar(s: &Stack) -> u8 {
    if !is(s) || inside(s).is_empty() {
        return 0;
    }
    let f = full(s) + CLOSE;
    (1 + (f * 12.0) as u8).min(13) | if f >= 1.0 { 128 } else { 0 }
}

const WIDE: f32 = 96.0;

fn rows(s: &Stack) -> f32 {
    inside(s).len().min(12).div_ceil(4) as f32
}

/// How big the picture in the box about one is.
pub fn size(s: &Stack, canvas: &Canvas, names: &Names) -> (f32, f32) {
    let h = if inside(s).is_empty() { canvas.wrap(&about(names), WIDE).len() as f32 * 9.0 } else { rows(s) * 24.0 };
    (WIDE, h + 21.0)
}

fn word(names: &Names, key: &str) -> String {
    names.words.get(key).cloned().unwrap_or_default()
}

fn about(names: &Names) -> String {
    word(names, "item.minecraft.bundle.empty.description")
}

/// What is in it, in rows from the bottom right, and how full it is. `w`: how wide the box is.
pub fn draw(s: &Stack, chosen: i32, c: &mut Canvas, names: &Names, x: f32, y: f32, w: f32) {
    let x = x + ((w - WIDE) / 2.0).floor();
    let list = inside(s);
    let mut bottom = y + rows(s) * 24.0;
    if list.is_empty() {
        for (i, l) in c.wrap(&about(names), WIDE).iter().enumerate() {
            c.text(l, x, y + i as f32 * 9.0, [170, 170, 170, 255]);
            bottom = y + (i + 1) as f32 * 9.0;
        }
    }
    let shown = shown(s) as usize;
    let mut n = 0;
    for row in 1..=rows(s) as i32 {
        for column in 1..=4 {
            let (sx, sy) = (x + WIDE - column as f32 * 24.0, y + (rows(s) - row as f32) * 24.0);
            if list.len() > 12 && row == 1 && column == 1 {
                let hidden: i32 = list[shown..].iter().map(|s| s.count).sum();
                c.centred_at(&format!("+{hidden}"), sx + 12.0, sy + 10.0, WHITE);
                continue;
            }
            n += 1;
            let Some(i) = shown.checked_sub(n) else { continue };
            let here = i as i32 == chosen;
            c.sprite(if here { "container/bundle/slot_highlight_back" } else { "container/bundle/slot_background" }, sx, sy);
            c.item(seen(&list[i]), sx + 4.0, sy + 4.0);
            if here {
                c.sprite("container/bundle/slot_highlight_front", sx, sy);
            }
        }
    }
    let f = full(s) + CLOSE;
    let y = bottom + 4.0;
    c.stretched(if f >= 1.0 { "container/bundle/bundle_progressbar_full" } else { "container/bundle/bundle_progressbar_fill" }, x + 1.0, y, (f * 94.0).floor().clamp(0.0, 94.0) as f32, 13.0, WHITE);
    c.stretched("container/bundle/bundle_progressbar_border", x, y, WIDE, 13.0, WHITE);
    if list.is_empty() || f >= 1.0 {
        c.centred_at(&word(names, if list.is_empty() { "item.minecraft.bundle.empty" } else { "item.minecraft.bundle.full" }), x + 48.0, y + 3.0, WHITE);
    }
}
