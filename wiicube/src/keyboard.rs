//! A keyboard on the screen, for chat, the server's address and the player's name: by touch, or
//! with the D-pad and A.

use crate::controls::Controls;
use crate::suggest::Aid;
use crate::ui::{Canvas, HEIGHT, WHITE, WIDTH};

const PLAIN: [&str; 4] = ["1234567890-_", "qwertyuiop/:", "asdfghjkl'\"@", "zxcvbnm,.?!&"];
const SHIFTED: [&str; 4] = ["!@#$%^&*()+=", "QWERTYUIOP\\;", "ASDFGHJKL[]~", "ZXCVBNM<>{}|"];
const WORDS: [&str; 4] = ["Shift", "Space", "Delete", "Done"];
const COLUMNS: usize = 12;
const KEY: (f32, f32) = (26.0, 18.0);
/// The keys' top left corner.
const LEFT: f32 = (WIDTH - COLUMNS as f32 * KEY.0) / 2.0;
const TOP: f32 = HEIGHT - 5.0 * KEY.1 - 16.0;

pub struct Keyboard {
    prompt: String,
    pub text: String,
    /// The most letters it takes.
    most: usize,
    shift: bool,
    at: (usize, usize),
    /// Minus starts a new line.
    pub lines: bool,
    /// What was said before, for L and R to bring back, and which of it this is.
    pub said: Option<Vec<String>>,
    back: usize,
    /// What the text can go on with, and which of it is chosen.
    aid: Aid,
    chosen: usize,
}

/// How many suggestions show at once, and how high each is.
const SHOWN: usize = 7;
const LINE: f32 = 12.0;

pub enum Typed {
    /// Still typing.
    More,
    Done(String),
    Cancelled,
}

impl Keyboard {
    pub fn new(prompt: &str, text: &str, most: usize) -> Keyboard {
        Keyboard { prompt: prompt.into(), text: text.into(), most, shift: false, at: (1, 0), lines: false, said: None, back: 0, aid: Aid::default(), chosen: 0 }
    }

    /// What is known of the text now.
    pub fn aid(&mut self, aid: &Aid) {
        if self.aid.version == aid.version {
            return;
        }
        if self.aid.list != aid.list {
            self.chosen = 0;
        }
        self.aid = aid.clone();
        // What was brought back isn't being changed yet.
        if self.back > 0 {
            self.aid.list.clear();
        }
    }

    /// A suggestion takes the begun word's place.
    fn take(&mut self) {
        let (from, to) = (self.aid.from, self.aid.to);
        if let Some(s) = self.aid.list.get(self.chosen)
            && self.text.is_char_boundary(from)
            && self.text.is_char_boundary(to)
            && from <= to
        {
            self.text.replace_range(from..to, s);
            self.text = self.text.chars().take(self.most).collect();
            self.aid.list.clear();
        }
    }

    /// The suggestions' box, and which of them is at its top.
    fn list(&self) -> ([f32; 4], usize) {
        let n = self.aid.list.len().min(SHOWN);
        let top = self.chosen.saturating_sub(SHOWN / 2).min(self.aid.list.len() - n);
        ([LEFT, TOP - 36.0 - n as f32 * LINE, COLUMNS as f32 * KEY.0, n as f32 * LINE], top)
    }

    /// L and R: through the suggestions, or what was said before.
    fn leaf(&mut self, back: bool) {
        let n = self.aid.list.len();
        if n > 0 {
            self.chosen = (self.chosen + if back { n - 1 } else { 1 }) % n;
            return;
        }
        let Some(said) = &self.said else { return };
        let to = if back { (self.back + 1).min(said.len()) } else { self.back.saturating_sub(1) };
        if to != self.back {
            self.back = to;
            self.text = said.len().checked_sub(to).and_then(|i| said.get(i)).cloned().unwrap_or_default();
        }
    }

    pub fn input(&mut self, c: &Controls) -> Typed {
        let (row, column) = &mut self.at;
        // The bottom row's four words are three columns wide each.
        let step = if *row == 4 { 3 } else { 1 };
        if c.left {
            *column = (*column / step * step + COLUMNS - step) % COLUMNS;
        }
        if c.right {
            *column = (*column / step * step + step) % COLUMNS;
        }
        if c.up {
            *row = (*row + 4) % 5;
        }
        if c.down {
            *row = (*row + 1) % 5;
        }
        if self.said.is_some() {
            if c.l || c.r {
                self.leaf(c.l);
            }
            if c.zr {
                self.take();
            }
        }
        if let Some((x, y)) = c.touch {
            let ([lx, ly, lw, lh], top) = self.list();
            if (lx..lx + lw).contains(&x) && (ly..ly + lh).contains(&y) {
                self.chosen = top + ((y - ly) / LINE) as usize;
                self.take();
                return Typed::More;
            }
            let (column, row) = (((x - LEFT) / KEY.0).floor(), ((y - TOP) / KEY.1).floor());
            if (0.0..COLUMNS as f32).contains(&column) && (0.0..5.0).contains(&row) {
                self.at = (row as usize, column as usize);
                return self.press();
            }
        }
        if c.a {
            return self.press();
        }
        if c.y {
            self.letter(' ');
        }
        if c.x {
            self.shift = !self.shift;
        }
        if c.minus && self.lines {
            self.letter('\n');
        }
        if c.plus {
            return Typed::Done(std::mem::take(&mut self.text));
        }
        // B takes letters back; with none left, it goes back.
        if c.b {
            self.back = 0;
            if self.text.pop().is_none() {
                return Typed::Cancelled;
            }
        }
        Typed::More
    }

    fn letter(&mut self, c: char) {
        self.back = 0;
        if self.text.chars().count() < self.most {
            self.text.push(c);
        }
    }

    fn press(&mut self) -> Typed {
        let (row, column) = self.at;
        match (row, column / 3) {
            (4, 0) => self.shift = !self.shift,
            (4, 1) => self.letter(' '),
            (4, 2) => {
                self.back = 0;
                self.text.pop();
            }
            (4, _) => return Typed::Done(std::mem::take(&mut self.text)),
            _ => {
                let rows = if self.shift { SHIFTED } else { PLAIN };
                self.letter(char::from(rows[row].as_bytes()[column]));
                self.shift = false;
            }
        }
        Typed::More
    }

    pub fn draw(&self, c: &mut Canvas) {
        c.rect(0.0, TOP - 34.0, WIDTH, HEIGHT - TOP + 34.0, [0, 0, 0, 200]);
        c.text(&self.prompt, LEFT, TOP - 30.0, [170, 170, 170, 255]);
        c.rect(LEFT, TOP - 19.0, COLUMNS as f32 * KEY.0, 14.0, [40, 40, 40, 255]);
        // The end of a long text, so the place being typed at shows.
        let mut from = self.text.rfind('\n').map_or(0, |i| i + 1);
        while c.width(&self.text[from..]) > COLUMNS as f32 * KEY.0 - 14.0 {
            from += self.text[from..].chars().next().map_or(1, char::len_utf8);
        }
        let (mut x, mut at) = (LEFT + 4.0, from);
        let mut color = WHITE;
        for (next, after) in self.aid.colors.iter().copied().chain([(self.text.len(), WHITE)]) {
            let next = next.min(self.text.len());
            if next > at && self.text.is_char_boundary(next) {
                c.text(&self.text[at..next], x, TOP - 16.0, color);
                (x, at) = (x + c.width(&self.text[at..next]), next);
            }
            color = after;
        }
        c.text("_", x, TOP - 16.0, WHITE);
        let ([lx, ly, lw, lh], top) = self.list();
        if !self.aid.list.is_empty() {
            c.rect(lx, ly, lw, lh, [0, 0, 0, 208]);
            for (i, s) in self.aid.list.iter().enumerate().skip(top).take(SHOWN) {
                let here = i == self.chosen;
                c.text(s, lx + 4.0, ly + (i - top) as f32 * LINE + 2.0, if here { [255, 255, 0, 255] } else { [170, 170, 170, 255] });
            }
            let more = format!("{}/{}", self.chosen + 1, self.aid.list.len());
            let w = c.width(&more);
            c.text(&more, lx + lw - w - 4.0, ly + lh - LINE + 2.0, [120, 120, 120, 255]);
        } else if !self.aid.usage.is_empty() {
            c.rect(lx, ly - LINE, lw, LINE, [0, 0, 0, 208]);
            c.clip(Some([lx, ly - LINE, lw, LINE]));
            c.text(&self.aid.usage, lx + 4.0, ly - LINE + 2.0, [170, 170, 170, 255]);
            c.clip(None);
        }
        let mut key = |x: f32, y: f32, w: f32, label: &str, here: bool| {
            c.rect(x + 1.0, y + 1.0, w - 2.0, KEY.1 - 2.0, if here { [230, 230, 230, 255] } else { [70, 70, 70, 255] });
            let color = if here { [20, 20, 20, 255] } else { WHITE };
            c.plain(label, x + ((w - c.width(label)) / 2.0).round(), y + 5.0, color);
        };
        let rows = if self.shift { SHIFTED } else { PLAIN };
        for (r, row) in rows.iter().enumerate() {
            for (i, _) in row.bytes().enumerate() {
                key(LEFT + i as f32 * KEY.0, TOP + r as f32 * KEY.1, KEY.0, &row[i..=i], self.at == (r, i));
            }
        }
        for (i, word) in WORDS.iter().enumerate() {
            key(LEFT + i as f32 * 3.0 * KEY.0, TOP + 4.0 * KEY.1, KEY.0 * 3.0, word, self.at.0 == 4 && self.at.1 / 3 == i);
        }
        c.centred(if self.said.is_some() { "A press   B delete   Y space   X shift   L R choose   ZR take   + done" } else if self.lines { "A press   B delete   Y space   X shift   - new line   + done" } else { "A press   B delete   Y space   X shift   + done" }, HEIGHT - 12.0, [150, 150, 150, 255]);
    }
}
