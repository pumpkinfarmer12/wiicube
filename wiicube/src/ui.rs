//! The interface: Java's sprites, fonts and screens, in its own GUI pixels (a screen is 426 × 240 of
//! them, Java's "GUI Scale 3" at 720p). Everything comes from one image and is drawn at once, over
//! the world, on both screens.

use std::alloc::{Layout, alloc};

use cafe_sys::gx2::draw;
use cafe_sys::gx2::enums::*;
use cafe_sys::gx2::registers;
use cafe_sys::gx2::shader::{self, AttribStream, Component, ComponentSelection, FetchShader};

use crate::gfd;
use crate::glint;
use crate::pictures;
use crate::pack::{Glyph, Interface, Item, Shape};
use crate::texture::ImageTexture;

pub const WIDTH: f32 = 426.0;
pub const HEIGHT: f32 = 240.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    /// x, y in clip space; the place in the image, 0..1.
    pos: [f32; 4],
    color: [u8; 4],
}

pub type Color = [u8; 4];
pub const WHITE: Color = [255; 4];
/// Titles and labels on the grey of Java's inventory screens.
pub const INK: Color = [64, 64, 64, 255];

/// A stack as screens know it: item, how many, how worn (0..1 left, 1 unworn), whether it glints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stack {
    pub item: i32,
    pub count: i32,
    pub worn: i32,
    pub glint: bool,
    /// Its number with its look ([`crate::look::of`]).
    pub look: i32,
    /// How full a bundle is ([`crate::bundle::bar`]).
    pub full: u8,
}

impl Stack {
    /// One like all of its kind.
    pub fn plain(item: i32, count: i32) -> Stack {
        Stack { item, count, worn: 0, glint: crate::pictures::shines(item), look: item, full: 0 }
    }
}

/// A frame's interface.
pub struct Canvas<'a> {
    image: &'a Interface,
    items: &'a [Item],
    vertices: Vec<Vertex>,
    /// Seconds since the game started, for what blinks and wobbles.
    pub now: f32,
    /// Everything is drawn this many times as big, from this corner.
    scale: f32,
    from: (f32, f32),
    /// Turned about the corner, as sine and cosine.
    turn: (f32, f32),
    /// Nothing is drawn outside: left, top, right, bottom.
    within: Option<[f32; 4]>,
    /// Items that can't be used again yet, and how long still, of 1.
    pub waits: Vec<(i32, f32)>,
    /// From which of the vertices on it goes over the figures; 0: there are none.
    front: usize,
    /// What is drawn inverted (RenderPipelines.CROSSHAIR), after everything else.
    inverted: Vec<Vertex>,
    /// Up and down are this many times as big as across, inside [`Canvas::squashed`].
    tall: f32,
}

/// How text looks, from the codes in it.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Style {
    pub color: Option<[u8; 3]>,
    pub bold: bool,
    pub italic: bool,
    pub underlined: bool,
    pub struck: bool,
    pub scrambled: bool,
}

const COLORS: [u32; 16] = [
    0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xFFAA00, 0xAAAAAA, 0x555555, 0x5555FF, 0x55FF55, 0x55FFFF, 0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF,
];

/// A chat colour's red, green and blue (ChatFormatting, 0 black to 15 white).
pub fn color_code(n: usize) -> [u8; 3] {
    let c = COLORS[n & 15];
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Letters with their styles. Codes are Java's (`§a`, `§l`), and `§#rrggbb` for any colour.
pub struct Letters<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    style: Style,
}

impl Iterator for Letters<'_> {
    type Item = (char, Style);
    fn next(&mut self) -> Option<(char, Style)> {
        loop {
            let c = self.chars.next()?;
            if c != '§' {
                return Some((c, self.style));
            }
            let code = self.chars.next()?.to_ascii_lowercase();
            let bytes = |n: u32| [(n >> 16) as u8, (n >> 8) as u8, n as u8];
            match code {
                '#' => {
                    let hex: String = self.chars.by_ref().take(6).collect();
                    self.style = Style { color: u32::from_str_radix(&hex, 16).ok().map(bytes), ..Style::default() };
                }
                'k' => self.style.scrambled = true,
                'l' => self.style.bold = true,
                'm' => self.style.struck = true,
                'n' => self.style.underlined = true,
                'o' => self.style.italic = true,
                'r' => self.style = Style::default(),
                c => {
                    if let Some(i) = c.to_digit(16) {
                        self.style = Style { color: Some(bytes(COLORS[i as usize])), ..Style::default() };
                    }
                }
            }
        }
    }
}

/// A text without its codes.
pub fn bare(text: &str) -> String {
    letters(text).map(|l| l.0).collect()
}

pub fn letters(text: &str) -> Letters<'_> {
    Letters { chars: text.chars().peekable(), style: Style::default() }
}

/// How many steps [`Vignette`] has across and down.
const VIGNETTE: usize = 20;

/// misc/vignette.png as points on the screen. Java lets the GPU smooth it; this image's texels are sharp.
pub struct Vignette([[u8; VIGNETTE + 1]; VIGNETTE + 1]);

impl Vignette {
    pub fn new(image: &Interface) -> Vignette {
        let mut out = [[0; VIGNETTE + 1]; VIGNETTE + 1];
        let Some(s) = image.sprites.get("misc/vignette") else { return Vignette(out) };
        let [x, y, w, h] = s.at.map(usize::from);
        for (j, row) in out.iter_mut().enumerate() {
            for (i, p) in row.iter_mut().enumerate() {
                // The middle of nine: a few of its texels are a little off.
                let (cx, cy) = (x + (i * w / VIGNETTE).clamp(1, w - 2), y + (j * h / VIGNETTE).clamp(1, h - 2));
                let mut near: [u8; 9] = std::array::from_fn(|k| image.pixels[((cy + k / 3 - 1) * image.width as usize + cx + k % 3 - 1) * 4 + 3]);
                near.sort_unstable();
                *p = near[4];
            }
        }
        Vignette(out)
    }
}

impl<'a> Canvas<'a> {
    pub fn new(image: &'a Interface, items: &'a [Item], now: f32) -> Canvas<'a> {
        Canvas { image, items, vertices: Vec::with_capacity(8192), now, scale: 1.0, from: (0.0, 0.0), turn: (0.0, 1.0), within: None, waits: Vec::new(), front: 0, inverted: Vec::new(), tall: 1.0 }
    }

    /// Draws with everything `scale` times as big, from `x`, `y`, turned by degrees.
    pub fn scaled(&mut self, x: f32, y: f32, scale: f32, degrees: f32, then: impl FnOnce(&mut Canvas)) {
        let before = (self.scale, self.from, self.turn);
        let ((s, c), (ds, dc)) = (self.turn, degrees.to_radians().sin_cos());
        let (px, py) = (x * self.scale, y * self.scale * self.tall);
        self.from = (self.from.0 + px * c - py * s, self.from.1 + px * s + py * c);
        (self.scale, self.turn) = (self.scale * scale, (s * dc + c * ds, c * dc - s * ds));
        then(self);
        (self.scale, self.from, self.turn) = before;
    }

    /// Draws with the corner at `x`, `y`, across `across` times as big and up and down `down` times (Gui's
    /// pop: scale(1 / g, (g + 1) / 2) about the item's middle), not turned.
    pub fn squashed(&mut self, x: f32, y: f32, across: f32, down: f32, then: impl FnOnce(&mut Canvas)) {
        // The corner moves as things are now; only what is drawn there is squashed.
        self.scaled(x, y, across, 0.0, |c| {
            let tall = c.tall;
            c.tall = tall * down / across;
            then(c);
            c.tall = tall;
        });
    }

    /// Draws what `then` does inverted: the colour already there against the colour drawn (BlendFunction.INVERT).
    pub fn inverting(&mut self, then: impl FnOnce(&mut Canvas)) {
        std::mem::swap(&mut self.vertices, &mut self.inverted);
        then(self);
        std::mem::swap(&mut self.vertices, &mut self.inverted);
    }

    fn corner(&self, x: f32, y: f32) -> [f32; 2] {
        let (s, c) = self.turn;
        let (x, y) = (x * self.scale, y * self.scale * self.tall);
        let (x, y) = (self.from.0 + x * c - y * s, self.from.1 + x * s + y * c);
        [x / WIDTH * 2.0 - 1.0, 1.0 - y / HEIGHT * 2.0]
    }

    /// A piece of the image on any four corners: top left, top right, bottom right, bottom left.
    fn four(&mut self, [mut u, mut v, mut w, mut h]: [f32; 4], mut p: [[f32; 2]; 4], colors: [Color; 4]) {
        // Only what lies straight is cut; nothing else is drawn inside something that cuts.
        if let Some([l, t, r, b]) = self.within {
            let (top, tall) = (p[0][1], p[3][1] - p[0][1]);
            if top >= b || top + tall <= t || p[0][0].min(p[3][0]) >= r || p[1][0].max(p[2][0]) <= l {
                return;
            }
            let (from, to) = (((t - top) / tall).max(0.0), ((b - top) / tall).min(1.0));
            let side = |a: [f32; 2], z: [f32; 2], k: f32| [a[0] + (z[0] - a[0]) * k, a[1] + (z[1] - a[1]) * k];
            p = [side(p[0], p[3], from), side(p[1], p[2], from), side(p[1], p[2], to), side(p[0], p[3], to)];
            (v, h) = (v + h * from, h * (to - from));
            if p[0][0] == p[3][0] {
                let (left, wide) = (p[0][0], p[1][0] - p[0][0]);
                let (from, to) = (((l - left) / wide).max(0.0), ((r - left) / wide).min(1.0));
                (u, w) = (u + w * from, w * (to - from));
                let (a, b) = (left + wide * from, left + wide * to);
                (p[0][0], p[3][0], p[1][0], p[2][0]) = (a, a, b, b);
            }
        }
        let (iw, ih) = (self.image.width as f32, self.image.height as f32);
        let uv = [[u, v], [u + w, v], [u + w, v + h], [u, v + h]];
        let c: [Vertex; 4] = std::array::from_fn(|i| {
            let [x, y] = self.corner(p[i][0], p[i][1]);
            Vertex { pos: [x, y, uv[i][0] / iw, uv[i][1] / ih], color: colors[i] }
        });
        self.vertices.extend([c[0], c[3], c[2], c[0], c[2], c[1]]);
    }

    /// A piece of the image (`u`, `v`, `w`, `h` in its pixels) at `x`, `y`, sized `dw` × `dh`.
    fn piece(&mut self, at: [f32; 4], x: f32, y: f32, dw: f32, dh: f32, color: Color) {
        self.four(at, [[x, y], [x + dw, y], [x + dw, y + dh], [x, y + dh]], [color; 4]);
    }

    /// A player's face with the hat over it (PlayerFaceExtractor), `size` square; nothing until it is made.
    pub fn face(&mut self, skin: u16, x: f32, y: f32, size: f32, color: Color) {
        if let Some([u, v, wide]) = pictures::face(skin) {
            self.piece([u, v, wide, wide], x, y, size, size, color);
        }
    }

    pub fn sprite(&mut self, name: &str, x: f32, y: f32) {
        self.sprite_color(name, x, y, WHITE);
    }

    pub fn sprite_color(&mut self, name: &str, x: f32, y: f32, color: Color) {
        let Some(s) = self.image.sprites.get(name) else { return };
        let at = s.at.map(f32::from);
        self.piece(at, x, y, at[2], at[3], color);
    }

    /// Part of a sprite, from `u`, `v` in it.
    pub fn part(&mut self, name: &str, u: f32, v: f32, w: f32, h: f32, x: f32, y: f32) {
        let Some(s) = self.image.sprites.get(name) else { return };
        let at = s.at.map(f32::from);
        if w > 0.0 && h > 0.0 {
            self.piece([at[0] + u, at[1] + v, w, h], x, y, w, h, WHITE);
        }
    }

    /// A sprite made as big as wanted: whole, or with its borders kept and its middle repeated.
    pub fn stretched(&mut self, name: &str, x: f32, y: f32, w: f32, h: f32, color: Color) {
        let Some(s) = self.image.sprites.get(name).copied() else { return };
        let [u, v, sw, sh] = s.at.map(f32::from);
        if s.border == [0; 4] {
            self.piece([u, v, sw, sh], x, y, w, h, color);
            return;
        }
        let [l, t, r, b] = s.border.map(f32::from);
        let (l, r, t, b) = (l.min(w / 2.0), r.min(w / 2.0), t.min(h / 2.0), b.min(h / 2.0));
        // Along each side: the border, the middle in steps of its own size, the border.
        let steps = |lo: f32, hi: f32, size: f32, wide: f32| -> Vec<[f32; 3]> {
            let mut out = vec![[0.0, lo, 0.0]];
            let (inner, want) = (size - lo - hi, wide - lo - hi);
            let mut at = 0.0;
            while !s.stretch && at < want - 0.01 && inner > 0.0 {
                let n = inner.min(want - at);
                out.push([lo, n, lo + at]);
                at += n;
            }
            if s.stretch {
                out.push([-1.0, want, lo]);
            }
            out.push([size - hi, hi, wide - hi]);
            out
        };
        let (xs, ys) = (steps(l, r, sw, w), steps(t, b, sh, h));
        for [sv, dh, dy] in &ys {
            for [su, dw, dx] in &xs {
                if *dw <= 0.0 || *dh <= 0.0 {
                    continue;
                }
                let (pu, pw) = if *su < 0.0 { (l, sw - l - r) } else { (*su, *dw) };
                let (pv, ph) = if *sv < 0.0 { (t, sh - t - b) } else { (*sv, *dh) };
                self.piece([u + pu, v + pv, pw, ph], x + dx, y + dy, *dw, *dh, color);
            }
        }
    }

    /// Darkness at the edges of the whole screen, from [`Vignette`]: it runs softly between its points.
        /// `red`: how near the world's border is.
    pub fn vignette(&mut self, v: &Vignette, much: f32, red: f32) {
        let Some(s) = self.image.sprites.get("white").filter(|_| much > 0.004 || red > 0.0) else { return };
        // What is taken of green and blue, and how much more that is than of red.
        let all = much + (1.0 - much) * red;
        let tint = (90.0 * (1.0 - much * (1.0 - red) / all.max(0.01))) as u8;
        let [white_u, white_v, ..] = s.at.map(f32::from);
        let n = VIGNETTE as f32;
        let at = |i: usize, j: usize| ([i as f32 / n * WIDTH, j as f32 / n * HEIGHT], [tint, 0, 0, (f32::from(v.0[j][i]) * all) as u8]);
        for j in 0..VIGNETTE {
            for i in 0..VIGNETTE {
                let c = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                self.four([white_u + 1.0, white_v + 1.0, 2.0, 2.0], c.map(|c| c.0), c.map(|c| c.1));
            }
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.shade(x, y, w, h, color, color);
    }

    /// A rectangle running from one colour at the top to another at the bottom.
    pub fn shade(&mut self, x: f32, y: f32, w: f32, h: f32, top: Color, bottom: Color) {
        let Some(s) = self.image.sprites.get("white") else { return };
        let [u, v, ..] = s.at.map(f32::from);
        self.four([u + 1.0, v + 1.0, 2.0, 2.0], [[x, y], [x + w, y], [x + w, y + h], [x, y + h]], [top, top, bottom, bottom]);
    }

    /// An item's icon in a 16 × 16 slot, with how many and how worn it is.
    pub fn item(&mut self, s: Stack, x: f32, y: f32) {
        self.item_count(s, x, y, None);
    }

    pub fn item_count(&mut self, s: Stack, x: f32, y: f32, count: Option<&str>) {
        self.item_face(s, x, y);
        self.item_decorations(s, x, y, count);
    }

    /// The item's picture and its sheen, without the bar, cooldown and number over it.
    pub fn item_face(&mut self, s: Stack, x: f32, y: f32) {
        if s.item <= 0 || s.item as usize >= self.items.len() || s.count <= 0 {
            return;
        }
        let [u, v, wide] = pictures::at(s.look);
        self.piece([u, v, wide, wide], x, y, 16.0, 16.0, WHITE);
        if s.glint {
            // The enchanted sheen, over each of its pixels.
            let now = glint::now(self.now * 20.0);
            // What the game adds: the light's colour times itself.
            let color = |i: f32, j: f32| {
                let l = glint::light(glint::at(glint::ITEM, now, i * 2.0, j * 2.0)) * glint::STRENGTH;
                [235, 160, 255, (l * l * 255.0) as u8]
            };
            let rows = if let Shape::Flat(mask) = &self.items[s.item as usize].shape { *mask } else { [0x7FFE; 16] };
            let [u, v] = self.image.sprites.get("white").map_or([0.0; 2], |s| [f32::from(s.at[0]) + 1.0, f32::from(s.at[1]) + 1.0]);
            for (j, row) in rows.into_iter().enumerate() {
                let mut i = 0;
                while i < 16 {
                    let long = (row >> i).trailing_ones().min(4).min(16 - i);
                    if long > 0 {
                        let (a, b, c) = (i as f32, (i + long) as f32, j as f32);
                        self.four([u, v, 2.0, 2.0], [[x + a, y + c], [x + b, y + c], [x + b, y + c + 1.0], [x + a, y + c + 1.0]], [color(a, c), color(b, c), color(b, c + 1.0), color(a, c + 1.0)]);
                    }
                    i += long.max(1);
                }
            }
        }
    }

    /// The bar, the cooldown and the number (GuiGraphicsExtractor.itemDecorations).
    pub fn item_decorations(&mut self, s: Stack, x: f32, y: f32, count: Option<&str>) {
        if s.item <= 0 || s.item as usize >= self.items.len() || s.count <= 0 {
            return;
        }
        let lasts = i32::from(self.items[s.item as usize].lasts);
        if s.worn > 0 && lasts > 0 {
            // ItemStack.getBarWidth and getBarColor: from green to red.
            let left = ((lasts - s.worn) as f32 / lasts as f32).clamp(0.0, 1.0);
            let (r, g) = if left < 0.5 { (1.0, left * 2.0) } else { (2.0 - left * 2.0, 1.0) };
            self.rect(x + 2.0, y + 13.0, 13.0, 2.0, [0, 0, 0, 255]);
            self.rect(x + 2.0, y + 13.0, (13.0 * left).round(), 1.0, [(r * 255.0) as u8, (g * 255.0) as u8, 0, 255]);
        }
        if s.full > 0 {
            self.rect(x + 2.0, y + 13.0, 13.0, 2.0, [0, 0, 0, 255]);
            self.rect(x + 2.0, y + 13.0, f32::from(s.full & 127), 1.0, if s.full > 127 { [255, 84, 84, 255] } else { [112, 135, 255, 255] });
        }
        // GuiGraphics.renderItemCooldown.
        if let Some((_, f)) = self.waits.iter().find(|w| w.0 == s.item) {
            let top = (16.0 * (1.0 - f)).floor();
            self.rect(x, y + top, 16.0, (16.0 * f).ceil(), [255, 255, 255, 127]);
        }
        let many = if s.count > 1 { s.count.to_string() } else { String::new() };
        let text = count.unwrap_or(&many);
        if !text.is_empty() {
            self.text(text, x + 17.0 - self.width(text), y + 9.0, WHITE);
        }
    }

    fn glyph(&self, c: char) -> Option<&Glyph> {
        self.image.glyphs.get(&c).or_else(|| self.image.glyphs.get(&'?'))
    }

    /// How wide a line is, in GUI pixels.
    pub fn width(&self, text: &str) -> f32 {
        letters(text).filter_map(|(c, s)| Some(f32::from(self.glyph(c)?.advance) + f32::from(u8::from(s.bold)))).sum()
    }

    /// One line with Minecraft's shadow.
    pub fn text(&mut self, text: &str, x: f32, y: f32, color: Color) {
        self.line(text, x + 1.0, y + 1.0, color, true);
        self.line(text, x, y, color, false);
    }

    /// One line without the shadow.
    pub fn plain(&mut self, text: &str, x: f32, y: f32, color: Color) {
        self.line(text, x, y, color, false);
    }

    fn line(&mut self, text: &str, x: f32, y: f32, color: Color, shadow: bool) {
        let mut at = x;
        for (i, (c, s)) in letters(text).enumerate() {
            let mut c = c;
            if s.scrambled && c != ' ' {
                // Another letter about as wide, a new one every twentieth of a second.
                let n = (self.now * 20.0) as u32 ^ (i as u32).wrapping_mul(0x9E37_79B9);
                c = char::from(b'A' + (n.wrapping_mul(2_654_435_761) >> 16) as u8 % 26);
            }
            let Some(g) = self.glyph(c).copied() else { continue };
            let rgb = s.color.unwrap_or([color[0], color[1], color[2]]);
            let rgb = if shadow { rgb.map(|v| v / 4) } else { rgb };
            let ink = [rgb[0], rgb[1], rgb[2], color[3]];
            let k = f32::from(g.tall) / f32::from(g.cell[1]);
            let (w, h, top) = (f32::from(g.cell[0]) * k, f32::from(g.tall), y + 7.0 - f32::from(g.ascent));
            if c != ' ' {
                let place = [f32::from(g.at[0]), f32::from(g.at[1]), f32::from(g.cell[0]), f32::from(g.cell[1])];
                for step in 0..=u8::from(s.bold) {
                    let x = at + f32::from(step);
                    // Italics lean a quarter pixel a row.
                    let (over, under) = if s.italic { (1.0 - 0.25 * (top - y), 1.0 - 0.25 * (top - y + h)) } else { (0.0, 0.0) };
                    self.four(place, [[x + over, top], [x + w + over, top], [x + w + under, top + h], [x + under, top + h]], [ink; 4]);
                }
            }
            let on = f32::from(g.advance) + f32::from(u8::from(s.bold));
            if s.struck {
                self.rect(at - 1.0, y + 3.5, on + 1.0, 1.0, ink);
            }
            if s.underlined {
                self.rect(at - 1.0, y + 8.0, on + 1.0, 1.0, ink);
            }
            at += on;
        }
    }

    pub fn centred(&mut self, text: &str, y: f32, color: Color) {
        self.centred_at(text, WIDTH / 2.0, y, color);
    }

    pub fn centred_at(&mut self, text: &str, x: f32, y: f32, color: Color) {
        let x = (x - self.width(text) / 2.0).floor();
        self.text(text, x, y, color);
    }

    /// Draws only inside left, top, right, bottom, or everywhere again.
    pub fn clip(&mut self, within: Option<[f32; 4]>) {
        self.within = within;
    }

    /// A line around something.
    pub fn outline(&mut self, [x, y, w, h]: [f32; 4], color: Color) {
        self.rect(x, y, w, 1.0, color);
        self.rect(x, y + h - 1.0, w, 1.0, color);
        self.rect(x, y + 1.0, 1.0, h - 2.0, color);
        self.rect(x + w - 1.0, y + 1.0, 1.0, h - 2.0, color);
    }

    /// Words in the middle of a button; too many of them go to and fro, as Java's do.
    pub fn label(&mut self, text: &str, [x, y, w, h]: [f32; 4], color: Color) {
        let (inside, wide) = (w - 4.0, self.width(text));
        let y = y + ((h - 8.0) / 2.0).floor();
        if wide <= inside {
            return self.centred_at(text, x + w / 2.0, y, color);
        }
        let over = wide - inside;
        let time = core::f32::consts::TAU * self.now / (over * 0.5).max(3.0);
        let at = (core::f32::consts::FRAC_PI_2 * time.cos()).sin() / 2.0 + 0.5;
        let before = self.within;
        self.within = Some(match before {
            None => [x + 2.0, y - 2.0, x + w - 2.0, y + 11.0],
            Some([l, t, r, b]) => [l.max(x + 2.0), t.max(y - 2.0), r.min(x + w - 2.0), b.min(y + 11.0)],
        });
        self.text(text, (x + 2.0 - over * at).floor(), y, color);
        self.within = before;
    }

    pub fn push_button(&mut self, label: &str, at: [f32; 4], here: bool, on: bool) {
        let name = if !on { "widget/button_disabled" } else if here { "widget/button_highlighted" } else { "widget/button" };
        self.stretched(name, at[0], at[1], at[2], at[3], WHITE);
        self.label(label, at, if on { WHITE } else { [160, 160, 160, 255] });
    }

    pub fn push_slider(&mut self, label: &str, at: [f32; 4], along: f32, here: bool) {
        let [x, y, w, h] = at;
        self.stretched(if here { "widget/slider_highlighted" } else { "widget/slider" }, x, y, w, h, WHITE);
        self.stretched(if here { "widget/slider_handle_highlighted" } else { "widget/slider_handle" }, x + (along * (w - 8.0)).floor(), y, 8.0, h, WHITE);
        self.label(label, at, WHITE);
    }

    /// Splits text into lines no wider than `max`, at spaces where it can. A line starts with the
    /// codes the one before ended with.
    pub fn wrap(&self, text: &str, max: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut codes = String::new();
        for paragraph in text.lines() {
            let mut line = codes.clone();
            let mut empty = true;
            for word in paragraph.split_inclusive(' ') {
                if !empty && self.width(&line) + self.width(word.trim_end()) > max {
                    lines.push(std::mem::replace(&mut line, codes.clone()));
                }
                let mut chars = word.chars();
                while let Some(c) = chars.next() {
                    if c == '§' {
                        let Some(code) = chars.next() else { break };
                        let mut whole = String::from_iter(['§', code]);
                        if code == '#' {
                            whole.extend(chars.by_ref().take(6));
                        }
                        // A colour undoes what came before it.
                        if code == '#' || code == 'r' || code.is_ascii_hexdigit() {
                            codes.clear();
                        }
                        codes += &whole;
                        line += &whole;
                        continue;
                    }
                    line.push(c);
                    empty = false;
                    // A space may hang over the edge; nobody sees it.
                    if c != ' ' && self.width(&line) > max {
                        line.pop();
                        lines.push(std::mem::replace(&mut line, format!("{codes}{c}")));
                    }
                }
            }
            lines.push(line);
        }
        lines
    }

    /// What the GamePad's buttons do here, one under another, up from the corner at the bottom left.
    pub fn hints(&mut self, list: &[(&str, &str)]) {
        let mut y = HEIGHT - 14.0;
        for (button, does) in list.iter().rev() {
            let w = self.button(button, 4.0, y);
            self.text(does, 4.0 + w + 4.0, y + 1.0, [225, 225, 225, 255]);
            y -= 13.0;
        }
    }

    /// The same in a row along the bottom, where the corner is taken.
    pub fn hints_row(&mut self, list: &[(&str, &str)]) {
        let wide: f32 = list.iter().map(|(b, d)| (self.width(b) + 5.0).max(11.0) + self.width(d) + 12.0).sum();
        let mut x = ((WIDTH - wide + 8.0) / 2.0).floor().max(4.0);
        for (button, does) in list {
            let w = self.button(button, x, HEIGHT - 14.0);
            self.text(does, x + w + 4.0, HEIGHT - 13.0, [225, 225, 225, 255]);
            x += w + self.width(does) + 12.0;
        }
    }

    /// A button of the GamePad, 10 high; how wide it is.
    pub fn button(&mut self, name: &str, x: f32, y: f32) -> f32 {
        let w = (self.width(name) + 5.0).max(11.0);
        let face = [222, 222, 222, 255];
        self.rect(x + 2.0, y - 1.0, w - 4.0, 1.0, face);
        self.rect(x + 1.0, y, w - 2.0, 1.0, face);
        self.rect(x, y + 1.0, w, 7.0, face);
        self.rect(x + 1.0, y + 8.0, w - 2.0, 1.0, face);
        self.rect(x + 2.0, y + 9.0, w - 4.0, 1.0, [150, 150, 150, 255]);
        self.plain(name, x + ((w - self.width(name) + 1.0) / 2.0).floor(), y + 1.0, [40, 40, 40, 255]);
        w
    }

    /// The pointer the left stick moves.
    pub fn pointer(&mut self, x: f32, y: f32) {
        for (i, w) in [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 4.0, 2.0f32].into_iter().enumerate() {
            let y = y + i as f32;
            self.rect(x - 1.0, y - 1.0, w + 2.0, 3.0, [0, 0, 0, 200]);
        }
        for (i, w) in [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 4.0, 2.0f32].into_iter().enumerate() {
            self.rect(x, y + i as f32, w, 1.0, WHITE);
        }
    }

    /// Java's box for what something is, at the pointer: kept on the screen.
    pub fn tooltip(&mut self, lines: &[String], x: f32, y: f32) {
        self.tooltip_with(lines, None, x, y);
    }

    /// The same with room for a picture under the first line; where that goes, and how wide the box is.
    pub fn tooltip_with(&mut self, lines: &[String], picture: Option<(f32, f32)>, x: f32, y: f32) -> (f32, f32, f32) {
        if lines.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let (wide, high) = picture.unwrap_or_default();
        let w = lines.iter().map(|l| self.width(l)).fold(wide, f32::max);
        let h = high + if lines.len() == 1 && picture.is_none() { 8.0 } else { lines.len() as f32 * 10.0 };
        // What of the screen shows, if everything is drawn bigger.
        let (left, top) = (-self.from.0 / self.scale, -self.from.1 / self.scale);
        let (right, bottom) = (left + WIDTH / self.scale, top + HEIGHT / self.scale);
        let (mut x, mut y) = (x + 12.0, y - 12.0);
        if x + w + 4.0 > right {
            x = (x - 24.0 - w).max(left + 4.0);
        }
        if y + h + 4.0 > bottom {
            y = bottom - h - 4.0;
        }
        let (x, y) = (x.round(), y.max(top + 4.0).round());
        self.stretched("tooltip/background", x - 12.0, y - 12.0, w + 24.0, h + 24.0, WHITE);
        self.stretched("tooltip/frame", x - 12.0, y - 12.0, w + 24.0, h + 24.0, WHITE);
        for (i, l) in lines.iter().enumerate() {
            self.text(l, x, y + i as f32 * 10.0 + if i > 0 { 2.0 + high } else { 0.0 }, WHITE);
        }
        (x, y + 12.0, w)
    }

    /// What is drawn from here on comes over the figures of a screen ([`Ui::render`]).
    pub fn before(&mut self) {
        self.front = self.vertices.len();
    }
}

const CAPACITY: usize = 60_000;
/// Both screens draw the same vertices, so one buffer a frame; three in turn.
const BUFFERS: usize = 3;

pub struct Ui {
    shaders: gfd::Shaders,
    fetch: Box<FetchShader>,
    sampler: u32,
    buffers: [*mut Vertex; BUFFERS],
    current: usize,
    /// Each canvas's vertices: from where, how many, and how many of them are behind its figures.
    parts: [(usize, usize, usize, usize); 2],
}

impl Ui {
    pub fn new() -> Ui {
        let shaders = gfd::load(include_bytes!("ui.gsh"));
        let xyzw = ComponentSelection::new(Component::X, Component::Y, Component::Z, Component::W);
        let stream = |name: &str, offset: u32, format: AttribFormat, endian_swap: EndianSwapMode| AttribStream {
            location: gfd::attrib_location(shaders.vertex, name),
            buffer: 0,
            offset,
            format,
            index_type: AttribIndexType::VERTEX,
            alu_divisor: 0,
            mask: xyzw,
            endian_swap,
        };
        let attribs = [
            // Float formats need the SCALED flag (see the terrain pipeline).
            stream("aPos", 0, AttribFormat(AttribFormat::TYPE_32_32_32_32_FLOAT.0 | AttribFormat::FLAG_SCALED.0), EndianSwapMode::SWAP_8_IN_32),
            stream("aColor", 16, AttribFormat::TYPE_8_8_8_8, EndianSwapMode::NONE),
        ];
        let mut fetch: Box<FetchShader> = Box::new(unsafe { core::mem::zeroed() });
        unsafe {
            let size = shader::calc_fetch_shader_size_ex(attribs.len() as u32, FetchShaderType::NONE, TessellationMode::Discrete);
            let program = alloc(Layout::from_size_align(size as usize, SHADER_PROGRAM_ALIGNMENT as usize).unwrap());
            shader::init_fetch_shader_ex(&mut *fetch, program.cast(), attribs.len() as u32, attribs.as_ptr(), FetchShaderType::NONE, TessellationMode::Discrete);
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_SHADER, program.cast(), size);
        }
        let layout = Layout::from_size_align(CAPACITY * size_of::<Vertex>(), VERTEX_BUFFER_ALIGNMENT as usize).unwrap();
        let buffers = std::array::from_fn(|_| {
            let p = unsafe { alloc(layout) }.cast::<Vertex>();
            assert!(!p.is_null(), "out of memory for the interface");
            p
        });
        Ui { sampler: gfd::pixel_sampler(shaders.pixel, "uImage"), shaders, fetch, buffers, current: 0, parts: [(0, 0, 0, 0); 2] }
    }

    /// Takes a frame's canvases into the next buffer; then [`Ui::render`] them, each where it belongs.
    pub fn upload(&mut self, canvases: [&Canvas; 2]) {
        self.current = (self.current + 1) % BUFFERS;
        let (at, mut from) = (self.buffers[self.current], 0);
        for (part, canvas) in self.parts.iter_mut().zip(canvases) {
            let count = canvas.vertices.len().min(CAPACITY - from) / 3 * 3;
            unsafe { at.add(from).copy_from_nonoverlapping(canvas.vertices.as_ptr(), count) };
            // The inverted ones follow, to be drawn last.
            let flipped = canvas.inverted.len().min(CAPACITY - from - count) / 3 * 3;
            unsafe { at.add(from + count).copy_from_nonoverlapping(canvas.inverted.as_ptr(), flipped) };
            *part = (from, count, if canvas.front == 0 { count } else { canvas.front.min(count) }, flipped);
            from += count + flipped;
        }
        unsafe { cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_ATTRIBUTE_BUFFER, at.cast(), (from * size_of::<Vertex>()) as u32) };
    }

    /// Draws one over everything, blended: what is behind its figures, or what goes over them. The 3D
    /// passes before it set their own state again.
    pub fn render(&self, atlas: &ImageTexture, which: usize, front: bool) {
        let (from, count, behind, flipped) = self.parts[which];
        let inverted = (from + count, if front { flipped } else { 0 });
        let (from, count) = if front { (from + behind, count - behind) } else { (from, behind) };
        if count == 0 && inverted.1 == 0 {
            return;
        }
        unsafe {
            shader::set_fetch_shader(&*self.fetch);
            shader::set_vertex_shader(&*self.shaders.vertex);
            shader::set_pixel_shader(&*self.shaders.pixel);
            shader::set_shader_mode_ex(ShaderMode::UNIFORM_REGISTER, 48, 64, 0, 0, 200, 192);
            registers::set_depth_only_control(false as _, false as _, CompareFunction::ALWAYS);
            registers::set_cull_only_control(FrontFace::CCW, false as _, false as _);
            registers::set_color_control(LogicOp::COPY, 1, false as _, true as _);
            registers::set_blend_control(
                RenderTarget::TARGET_0,
                BlendMode::SRC_ALPHA,
                BlendMode::INV_SRC_ALPHA,
                BlendCombineMode::ADD,
                true as _,
                BlendMode::ONE,
                BlendMode::INV_SRC_ALPHA,
                BlendCombineMode::ADD,
            );
        }
        atlas.bind(self.sampler);
        unsafe {
            draw::set_attrib_buffer(0, ((inverted.0 + inverted.1).max(from + count) * size_of::<Vertex>()) as u32, size_of::<Vertex>() as u32, self.buffers[self.current].cast());
            if count > 0 {
                draw::draw_ex(PrimitiveMode::Triangles, count as u32, from as u32, 1);
            }
            if inverted.1 > 0 {
                // BlendFunction.INVERT: the colour drawn over the colour there, each by what the other lacks.
                registers::set_blend_control(
                    RenderTarget::TARGET_0,
                    BlendMode::INV_DST_COLOR,
                    BlendMode::INV_SRC_COLOR,
                    BlendCombineMode::ADD,
                    true as _,
                    BlendMode::ONE,
                    BlendMode::ZERO,
                    BlendCombineMode::ADD,
                );
                draw::draw_ex(PrimitiveMode::Triangles, inverted.1 as u32, inverted.0 as u32, 1);
            }
        }
    }
}
