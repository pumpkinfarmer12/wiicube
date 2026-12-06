//! Books: reading one that is written (`BookViewScreen`), also on a lectern, and writing and signing
//! one's own (`BookEditScreen`, `BookSignScreen`).

use horizon_core::nbt::Tag;
use horizon_protocol::item::{Component, Stack, component};
use horizon_protocol::packets::play::{self, Serverbound};
use horizon_protocol::text::format_java;

use crate::controls::Controls;
use crate::dialog::Click;
use crate::text::{Pressed, Words, marked};
use crate::ui::{Canvas, WIDTH, bare};

const INK: [u8; 4] = [0, 0, 0, 255];
/// The picture's corner.
const LEFT: f32 = (WIDTH - 192.0) / 2.0;
const TOP: f32 = 2.0;
/// A page's words: how wide, how many lines.
const WIDE: f32 = 114.0;
const LINES: usize = 14;
const PAGES: usize = 100;
pub const LETTERS: usize = 1023;
pub const TITLE: usize = 32;
const BACK: [f32; 4] = [LEFT + 43.0, TOP + 157.0, 23.0, 13.0];
const ON: [f32; 4] = [LEFT + 116.0, TOP + 157.0, 23.0, 13.0];
const LOW: f32 = 196.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Goal {
    Back,
    On,
    /// Words that do something, by their number.
    Word(usize),
    Page,
    Left,
    Right,
}

enum Kind {
    /// In a hand.
    Read,
    Lectern { id: i32, takes: bool },
    /// One's own: its slot, its pages, what is to be its title while signing.
    Write { slot: i32, pages: Vec<String>, changed: bool, title: Option<String> },
}

pub struct Book {
    kind: Kind,
    pages: Vec<Tag>,
    page: usize,
    focus: Goal,
    /// The page as it is drawn: its lines, what can be pressed, and where that is.
    plan: Option<(Vec<String>, Vec<Pressed>, Vec<(usize, [f32; 4])>)>,
    /// Said by the server before its book came.
    goes_to: Option<usize>,
}

/// What is to be done outside.
pub enum Wish {
    /// A page was turned.
    Turned,
    Clicked,
    Click(Click),
    Send(Serverbound),
    /// The book is closed, after this is said.
    Close(Option<Serverbound>),
    /// Type the page, or the title.
    Page(String),
    Title(String),
}

fn pages(s: &Stack) -> Option<Vec<Tag>> {
    if let Some(Component::WrittenBook(b)) = s.component(component::WRITTEN_BOOK_CONTENT) {
        return Some(b.pages.clone());
    }
    match s.component(component::WRITABLE_BOOK_CONTENT) {
        Some(Component::WritableBook { pages, .. }) => Some(pages.iter().map(|p| Tag::String(p.as_str().into())).collect()),
        _ => None,
    }
}

impl Book {
    fn new(kind: Kind, pages: Vec<Tag>) -> Book {
        Book { kind, pages, page: 0, focus: Goal::Left, plan: None, goes_to: None }
    }

    pub fn read(s: &Stack) -> Option<Book> {
        Some(Book::new(Kind::Read, pages(s)?))
    }

    pub fn lectern(id: i32, takes: bool) -> Book {
        Book::new(Kind::Lectern { id, takes }, Vec::new())
    }

    pub fn write(s: &Stack, slot: i32) -> Book {
        let mut pages = match s.component(component::WRITABLE_BOOK_CONTENT) {
            Some(Component::WritableBook { pages, .. }) => pages.clone(),
            _ => Vec::new(),
        };
        if pages.is_empty() {
            pages.push(String::new());
        }
        Book { focus: Goal::Page, ..Book::new(Kind::Write { slot, pages, changed: false, title: None }, Vec::new()) }
    }

    /// Whether the server's screen with this number is this book's lectern.
    pub fn is(&self, container: i32) -> bool {
        matches!(self.kind, Kind::Lectern { id, .. } if id == container)
    }

    /// The lectern's book.
    pub fn put(&mut self, s: Option<&Stack>) {
        self.pages = s.and_then(pages).unwrap_or_default();
        self.page = self.goes_to.unwrap_or(self.page).min(self.pages.len().saturating_sub(1));
        self.plan = None;
    }

    /// The lectern is at this page. True if that is another one.
    pub fn turn_to(&mut self, page: usize) -> bool {
        self.goes_to = Some(page);
        if page == self.page || page >= self.pages.len() {
            return false;
        }
        (self.page, self.plan) = (page, None);
        true
    }

    fn count(&self) -> usize {
        match &self.kind {
            Kind::Write { pages, .. } => pages.len(),
            _ => self.pages.len(),
        }
    }

    fn goals(&self) -> Vec<(Goal, [f32; 4])> {
        let (left, right) = ([WIDTH / 2.0 - 100.0, LOW, 98.0, 20.0], [WIDTH / 2.0 + 2.0, LOW, 98.0, 20.0]);
        let mut list = Vec::new();
        match &self.kind {
            Kind::Write { title: Some(_), .. } => return vec![(Goal::Page, [LEFT + 36.0, TOP + 44.0, WIDE, 14.0]), (Goal::Left, left), (Goal::Right, right)],
            Kind::Write { .. } => list.push((Goal::Page, [LEFT + 34.0, TOP + 28.0, WIDE + 4.0, 128.0])),
            _ => list.extend(self.plan.iter().flat_map(|p| p.2.iter().map(|(n, at)| (Goal::Word(*n), *at)))),
        }
        if self.page > 0 {
            list.push((Goal::Back, BACK));
        }
        if self.page + 1 < self.count() || matches!(&self.kind, Kind::Write { pages, .. } if pages.len() < PAGES) {
            list.push((Goal::On, ON));
        }
        match self.kind {
            Kind::Read | Kind::Lectern { takes: false, .. } => list.push((Goal::Left, [WIDTH / 2.0 - 100.0, LOW, 200.0, 20.0])),
            _ => list.extend([(Goal::Left, left), (Goal::Right, right)]),
        }
        list
    }

    /// Turns the page, or asks the lectern to.
    fn turn(&mut self, on: bool) -> Option<Wish> {
        let wanted = if on { Goal::On } else { Goal::Back };
        if !self.goals().iter().any(|g| g.0 == wanted) {
            return None;
        }
        if let Kind::Lectern { id, .. } = self.kind {
            return Some(Wish::Send(button(id, if on { 2 } else { 1 })));
        }
        self.page = if on { self.page + 1 } else { self.page - 1 };
        if let Kind::Write { pages, .. } = &mut self.kind
            && pages.len() <= self.page
        {
            pages.push(String::new());
        }
        self.plan = None;
        if !self.goals().iter().any(|g| g.0 == self.focus) {
            self.focus = Goal::Left;
        }
        Some(Wish::Turned)
    }

    /// What is said when something else closes it.
    pub fn closed(&self) -> Option<Serverbound> {
        self.done(false)
    }

    /// What is said as the book is closed. Empty pages at the end go.
    fn done(&self, sign: bool) -> Option<Serverbound> {
        match &self.kind {
            Kind::Read => None,
            Kind::Lectern { id, .. } => Some(Serverbound::ContainerClose(play::ContainerClose { container: *id })),
            Kind::Write { changed: false, .. } if !sign => None,
            Kind::Write { slot, pages, title, .. } => {
                let last = pages.iter().rposition(|p| !p.is_empty()).map_or(0, |i| i + 1);
                let title = title.as_ref().filter(|_| sign).map(|t| t.trim().to_string());
                Some(Serverbound::EditBook(play::EditBook { slot: *slot, pages: pages[..last].to_vec(), title }))
            }
        }
    }

    pub fn typed(&mut self, text: String, is_title: bool) {
        let Kind::Write { pages, changed, title, .. } = &mut self.kind else { return };
        if is_title {
            *title = Some(text);
            self.focus = Goal::Left;
        } else if let Some(p) = pages.get_mut(self.page) {
            *changed |= *p != text;
            *p = text;
        }
        self.plan = None;
    }

    pub fn input(&mut self, c: &Controls) -> Option<Wish> {
        let goals = self.goals();
        let signing = matches!(self.kind, Kind::Write { title: Some(_), .. });
        if c.b {
            if let Kind::Write { title: title @ Some(_), .. } = &mut self.kind {
                (*title, self.focus) = (None, Goal::Page);
                return Some(Wish::Clicked);
            }
            return Some(Wish::Close(self.done(false)));
        }
        let row = matches!(self.focus, Goal::Left | Goal::Right) && goals.iter().any(|g| g.0 == Goal::Right);
        if c.l || c.left && !row {
            return self.turn(false);
        }
        if c.r || c.right && !row {
            return self.turn(true);
        }
        if row && (c.left || c.right) {
            self.focus = if c.left { Goal::Left } else { Goal::Right };
        }
        if c.up || c.down {
            // The arrows have buttons of their own, and the lowest two are one row.
            let mut list: Vec<Goal> = goals.iter().map(|g| g.0).filter(|g| !matches!(g, Goal::Back | Goal::On | Goal::Right)).collect();
            list.dedup();
            let here = if self.focus == Goal::Right { Goal::Left } else { self.focus };
            let at = list.iter().position(|g| *g == here).unwrap_or(list.len() - 1);
            self.focus = list[if c.up { at.saturating_sub(1) } else { (at + 1).min(list.len() - 1) }];
        }
        let mut press = c.a.then_some(self.focus);
        if let Some((x, y)) = c.touch {
            press = goals.iter().find(|(_, [gx, gy, w, h])| (*gx..gx + w).contains(&x) && (*gy..gy + h).contains(&y)).map(|g| g.0);
            if let Some(g) = press.filter(|g| !matches!(g, Goal::Back | Goal::On)) {
                self.focus = g;
            }
        }
        match press? {
            Goal::Back => self.turn(false),
            Goal::On => self.turn(true),
            Goal::Word(n) => match self.plan.as_ref()?.1.get(n)?.click.clone()? {
                Click::Page(p) => {
                    let p = (p.max(1) as usize - 1).min(self.count().saturating_sub(1));
                    if let Kind::Lectern { id, .. } = self.kind {
                        return Some(Wish::Send(button(id, 100 + p as i32)));
                    }
                    if p == self.page {
                        return None;
                    }
                    (self.page, self.plan, self.focus) = (p, None, Goal::Left);
                    Some(Wish::Turned)
                }
                click => Some(Wish::Click(click)),
            },
            Goal::Page => match &self.kind {
                Kind::Write { title: Some(t), .. } => Some(Wish::Title(t.clone())),
                Kind::Write { pages, .. } => Some(Wish::Page(pages.get(self.page).cloned().unwrap_or_default())),
                _ => None,
            },
            Goal::Left if signing => {
                let Kind::Write { title: Some(t), .. } = &self.kind else { return None };
                if t.trim().is_empty() { Some(Wish::Title(String::new())) } else { Some(Wish::Close(self.done(true))) }
            }
            Goal::Right if signing => {
                if let Kind::Write { title, .. } = &mut self.kind {
                    *title = None;
                }
                self.focus = Goal::Page;
                Some(Wish::Clicked)
            }
            Goal::Left => match &mut self.kind {
                Kind::Write { title, .. } => {
                    *title = Some(String::new());
                    self.focus = Goal::Page;
                    Some(Wish::Title(String::new()))
                }
                _ => Some(Wish::Close(self.done(false))),
            },
            Goal::Right => match self.kind {
                // The server closes it then.
                Kind::Lectern { id, .. } => Some(Wish::Send(button(id, 3))),
                _ => Some(Wish::Close(self.done(false))),
            },
        }
    }

    /// `typing`: what the keyboard has so far, for the page or the title.
    pub fn draw(&mut self, c: &mut Canvas, words: &Words, me: &str, typing: Option<&str>) {
        let word = |key: &str| words.get(key).cloned().unwrap_or_else(|| key.into());
        c.shade(0.0, 0.0, crate::ui::WIDTH, crate::ui::HEIGHT, [16, 16, 16, 192], [16, 16, 16, 208]);
        if let Kind::Write { title: Some(title), .. } = &self.kind {
            c.sprite("book", LEFT, TOP);
            let middle = |c: &mut Canvas, t: &str, y: f32, ink| c.plain(t, LEFT + 36.0 + ((WIDE - c.width(t)) / 2.0).floor(), y, ink);
            middle(c, &word("book.editTitle"), TOP + 32.0, INK);
            let shown = match typing {
                Some(t) => format!("{t}_"),
                None => title.clone(),
            };
            middle(c, &shown, TOP + 48.0, INK);
            middle(c, &format_java(&word("book.byAuthor"), &[me.to_string()]), TOP + 58.0, [85, 85, 85, 255]);
            for (i, l) in c.wrap(&word("book.finalizeWarning"), WIDE).iter().enumerate() {
                c.plain(l, LEFT + 36.0, TOP + 80.0 + 9.0 * i as f32, INK);
            }
            if typing.is_none() {
                if self.focus == Goal::Page {
                    c.outline([LEFT + 36.0, TOP + 44.0, WIDE, 14.0], [0, 0, 0, 100]);
                }
                for (g, at) in self.goals() {
                    let label = match g {
                        Goal::Left => word("book.finalizeButton"),
                        Goal::Right => word("gui.cancel"),
                        _ => continue,
                    };
                    c.push_button(&label, at, g == self.focus, g != Goal::Left || !title.trim().is_empty());
                }
            }
            return;
        }
        // No more than fits on the page.
        if let Kind::Write { pages, .. } = &mut self.kind
            && let Some(p) = pages.get_mut(self.page)
            && self.plan.is_none()
        {
            while lines(c, p) > LINES {
                p.pop();
            }
        }
        let (text, pressed) = match &self.kind {
            Kind::Write { pages, .. } => (typing.map_or_else(|| pages.get(self.page).cloned().unwrap_or_default(), |t| format!("{t}_")), None),
            _ => (String::new(), self.pages.get(self.page).filter(|_| self.plan.is_none())),
        };
        if matches!(self.kind, Kind::Write { .. }) {
            let mut lines = c.wrap(&text, WIDE);
            if text.ends_with('\n') {
                lines.push(String::new());
            }
            self.plan = Some((lines, Vec::new(), Vec::new()));
        } else if self.plan.is_none() {
            let mut marks = Vec::new();
            let text = pressed.map(|p| marked(p, words, &mut marks)).unwrap_or_default();
            let mut lines = c.wrap(&text, WIDE);
            lines.truncate(LINES);
            let mut places = Vec::new();
            for (i, l) in lines.iter().enumerate() {
                for (n, from, to) in spans(c, l) {
                    places.push((n, [LEFT + 36.0 + from, TOP + 30.0 + 9.0 * i as f32, to - from, 9.0]));
                }
            }
            self.focus = places.first().map_or(Goal::Left, |p| Goal::Word(p.0));
            self.plan = Some((lines, marks, places));
        }
        let Some((lines, marks, places)) = &self.plan else { return };
        // The keyboard covers the lower half: the line being typed stays above it.
        let up = if typing.is_some() { (lines.len() as f32 * 9.0 - 60.0).max(0.0) } else { 0.0 };
        c.sprite("book", LEFT, TOP - up);
        let label = format_java(&word("book.pageIndicator"), &[(self.page + 1).to_string(), self.count().max(1).to_string()]);
        c.plain(&label, LEFT + 148.0 - c.width(&label), TOP + 16.0 - up, INK);
        for (i, l) in lines.iter().enumerate() {
            c.plain(l, LEFT + 36.0, TOP + 30.0 + 9.0 * i as f32 - up, INK);
        }
        if typing.is_some() {
            return;
        }
        for (g, at) in self.goals() {
            let here = g == self.focus;
            match g {
                Goal::Back | Goal::On => {
                    let name = if g == Goal::On { "widget/page_forward" } else { "widget/page_backward" };
                    c.sprite(name, at[0], at[1]);
                }
                Goal::Page if here => c.outline(at, [0, 0, 0, 70]),
                Goal::Word(_) if here => c.rect(at[0] - 1.0, at[1] - 1.0, at[2] + 1.0, at[3] + 1.0, [0, 0, 0, 40]),
                Goal::Left | Goal::Right => {
                    let label = match (&self.kind, g) {
                        (Kind::Write { .. }, Goal::Left) => word("book.signButton"),
                        (Kind::Lectern { .. }, Goal::Right) => word("lectern.take_book"),
                        _ => word("gui.done"),
                    };
                    c.push_button(&label, at, here, true);
                }
                _ => {}
            }
        }
        if let Goal::Word(n) = self.focus
            && let Some(tip) = marks.get(n).and_then(|m| m.hover.as_ref())
            && let Some((_, at)) = places.iter().find(|p| p.0 == n)
        {
            let lines = c.wrap(tip, 100.0);
            c.tooltip(&lines, LEFT + 172.0, at[1] + 14.0);
        }
    }
}

fn button(container: i32, button: i32) -> Serverbound {
    Serverbound::ContainerButtonClick(play::ContainerButtonClick { container, button })
}

fn lines(c: &Canvas, text: &str) -> usize {
    c.wrap(text, WIDE).len() + usize::from(text.ends_with('\n'))
}

/// Where the marked words of a line are: their number, from where to where.
fn spans(c: &Canvas, line: &str) -> Vec<(usize, f32, f32)> {
    let mut out: Vec<(usize, f32, f32)> = Vec::new();
    let mut mark = None;
    let mut chars = line.char_indices();
    while let Some((i, ch)) = chars.next() {
        if ch != '§' {
            let Some(n) = mark else { continue };
            let (from, to) = (c.width(&line[..i]), c.width(&line[..i + ch.len_utf8()]));
            match out.last_mut().filter(|s| s.0 == n && s.2 == from) {
                Some(s) => s.2 = to,
                None => out.push((n, from, to)),
            }
            continue;
        }
        match chars.next().map(|c| c.1) {
            Some('r') => mark = None,
            Some(code) => {
                if let Some(n) = crate::text::mark(code) {
                    mark = Some(n);
                }
            }
            None => {}
        }
    }
    out.retain(|s| !bare(line).is_empty() && s.2 > s.1);
    out
}
