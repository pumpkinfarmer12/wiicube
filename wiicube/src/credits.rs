//! The end poem and the credits after leaving the End (WinScreen). The words come from the pack:
//! wiicube.end_poem, wiicube.credits.N (lines that start with C are centred, L not) and
//! wiicube.postcredits.

use crate::controls::Controls;
use crate::draw::{Draw, Images, Img, Mode, Phase, Vertex};
use crate::math::Random;
use crate::pack::Interface;
use crate::text::Words;
use crate::ui::{Canvas, HEIGHT, Vignette, WHITE, WIDTH};

/// RenderType END_PORTAL's colours, the sky's first, then one for each layer of stars.
const COLORS: [[f32; 3]; 16] = [
    [0.022087, 0.098399, 0.110818],
    [0.011892, 0.095924, 0.089485],
    [0.027636, 0.101689, 0.100326],
    [0.046564, 0.109883, 0.114838],
    [0.064901, 0.117696, 0.097189],
    [0.063761, 0.086895, 0.123646],
    [0.084817, 0.111994, 0.166380],
    [0.097489, 0.154120, 0.091064],
    [0.106152, 0.131144, 0.195191],
    [0.097721, 0.110188, 0.187229],
    [0.133516, 0.138278, 0.148582],
    [0.070006, 0.243332, 0.235792],
    [0.196766, 0.142899, 0.214696],
    [0.047281, 0.315338, 0.321970],
    [0.204675, 0.390010, 0.302066],
    [0.080955, 0.314821, 0.661491],
];

pub struct Credits {
    /// After leaving the End; else from the menu.
    pub poem: bool,
    /// Made the first time it is drawn, when there is a font to measure with.
    lines: Vec<(String, bool)>,
    made: bool,
    scroll: f32,
    speed: f32,
    /// Asks to be respawned.
    pub done: bool,
}

impl Credits {
    pub fn new(poem: bool) -> Credits {
        Credits { poem, lines: Vec::new(), made: false, scroll: 0.0, speed: if poem { 0.5 } else { 0.75 }, done: false }
    }

    /// The poem's music, or the credits'.
    pub const MUSIC: &str = "music.credits";

    /// addPoemFile: each line with an empty one after it, and eight at the end.
    fn poem_lines(&mut self, c: &Canvas, text: &str, name: &str) {
        const TOKEN: &str = "§f§k§a§b";
        let mut random = Random::new(8_124_371);
        for line in text.lines() {
            let mut line = line.replace("PLAYERNAME", name);
            while let Some(at) = line.find(TOKEN) {
                let n = (random.below(4) + 3) as usize;
                line = format!("{}§f§k{}{}", &line[..at], &"XXXXXXXX"[..n], &line[at + TOKEN.len()..]);
            }
            // Font.split: nothing at all for an empty line.
            self.lines.extend(c.wrap(&line, 256.0).into_iter().map(|l| (l, false)));
            self.lines.push((String::new(), false));
        }
        self.lines.extend((0..8).map(|_| (String::new(), false)));
    }

    /// WinScreen.init.
    fn make(&mut self, c: &Canvas, words: &Words, name: &str) {
        self.made = true;
        if self.poem {
            self.poem_lines(c, words.get("wiicube.end_poem").map_or("", |s| s.as_str()), name);
        }
        for part in (0..).map_while(|i| words.get(&format!("wiicube.credits.{i}"))) {
            for line in part.lines() {
                let (kind, rest) = line.split_at(line.chars().next().map_or(0, char::len_utf8));
                self.lines.push((rest.to_string(), kind == "C"));
            }
        }
        if self.poem {
            self.poem_lines(c, words.get("wiicube.postcredits").map_or("", |s| s.as_str()), name);
        }
    }

    /// keyPressed and keyReleased: A held speeds it up, and more with the sprint button; up runs it
    /// back; B or + is onClose, which respawns.
    pub fn input(&mut self, c: &Controls) {
        if c.b || c.menu || c.plus {
            self.done = true;
        }
        let fast = c.jump;
        let speed = if self.poem { 0.5 } else { 0.75 };
        let mods = f32::from(u8::from(c.sprint));
        let way = if c.move_y > 0.5 { -1.0 } else { 1.0 };
        self.speed = if fast { speed * (5.0 + mods * 15.0) } else { speed } * way;
    }

    /// The poem's background, in the figures' pass: the End portal's stars. `time`: the world's age
    /// in ticks.
    pub fn backdrop(&self, draw: &mut Draw, images: &Images, atlas: &Interface, time: f32) {
        draw.phase(Phase::Figure);
        let corners = [[0.0, 0.0], [WIDTH, 0.0], [WIDTH, HEIGHT], [0.0, HEIGHT]];
        let at = |i: usize| [corners[i][0], corners[i][1], -1.0];
        let rgb = |c: [f32; 3]| [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, 255];
        let [u, v] = atlas.sprites.get("white").map_or([0.0; 2], |s| [f32::from(s.at[0]) + 2.0, f32::from(s.at[1]) + 2.0]);
        draw.quad(Img::Atlas, Mode::Blend, std::array::from_fn(|i| Vertex::of(at(i), u, v, [0, 0, 0, 255])));
        // Where on the screen, 0 to 1 and up from the bottom, as the shader's projection has it.
        let screen = |i: usize| [corners[i][0] / WIDTH, 1.0 - corners[i][1] / HEIGHT];
        if let Some(sky) = images.own("end_sky") {
            let size = images.size(sky).0 as f32;
            draw.quad(sky, Mode::Glow, std::array::from_fn(|i| Vertex::of(at(i), screen(i)[0] * size, screen(i)[1] * size, rgb(COLORS[0]))));
        }
        let Some(stars) = images.own("end_portal") else { return };
        let size = images.size(stars).0 as f32;
        let game_time = (time / 24000.0).fract();
        // Fewer layers than the shader's fifteen: the brightest.
        for layer in 9..=15 {
            let l = layer as f32;
            // end_portal_layer: halved and moved a quarter, moved along, turned, made bigger.
            let shift = [17.0 / l, (2.0 + l / 1.5) * (game_time * 1.5)];
            let (s, c) = ((l * l * 4321.0 + l * 9.0) * 2.0).to_radians().sin_cos();
            let scale = (4.5 - l / 4.0) * 2.0;
            let turn = |p: [f32; 2]| [scale * (c * p[0] - s * p[1]), scale * (s * p[0] + c * p[1])];
            // Around the middle, with whole repeats taken off so the numbers stay small and above 0.
            let middle = turn([0.5 + shift[0], 0.5 + shift[1]]).map(|v| v.rem_euclid(1.0) + 4.0);
            let uv = |i: usize| {
                let p = screen(i);
                let d = turn([(p[0] - 0.5) * 0.5, (p[1] - 0.5) * 0.5]);
                [(middle[0] + d[0]) * size, (middle[1] + d[1]) * size]
            };
            draw.quad(stars, Mode::Glow, std::array::from_fn(|i| Vertex::of(at(i), uv(i)[0], uv(i)[1], rgb(COLORS[layer]))));
        }
    }

    /// WinScreen.extractRenderState, `dt` seconds after the last time.
    pub fn draw(&mut self, c: &mut Canvas, words: &Words, name: &str, vignette: &Vignette, dt: f32) {
        if !self.made {
            self.make(c, words, name);
        }
        self.scroll = (self.scroll + dt * 20.0 * self.speed).max(0.0);
        // tick: done once all of it has gone by.
        if self.scroll > (self.lines.len() * 12) as f32 + HEIGHT * 2.0 + 24.0 {
            self.done = true;
        }
        // Else the menu's: gui/menu_background is a quarter black all over, so its moving shows
        // nothing (and Java blurs what is under it).
        if !self.poem {
            c.rect(0.0, 0.0, WIDTH, HEIGHT, [0, 0, 0, 64]);
        }
        c.vignette(vignette, 1.0, 0.0);
        let x = (WIDTH / 2.0).floor() - 128.0;
        let top = HEIGHT + 50.0 - self.scroll;
        c.scaled(x, top, 0.25, 0.0, |c| c.part("title/minecraft", 0.0, 0.0, 1024.0, 176.0, 0.0, 0.0));
        c.scaled(x + 64.0, top + 37.0, 0.25, 0.0, |c| c.part("title/edition", 0.0, 0.0, 512.0, 56.0, 0.0, 0.0));
        let last = self.lines.len().saturating_sub(1);
        for (i, (line, centred)) in self.lines.iter().enumerate() {
            let mut y = top + 100.0 + i as f32 * 12.0;
            // The last stays in the middle.
            if i == last {
                y = y.max((HEIGHT / 2.0).floor() - 6.0);
            }
            if y + 20.0 <= 0.0 || y >= HEIGHT || line.is_empty() {
                continue;
            }
            let at = if *centred { x + 128.0 - (c.width(line) / 2.0).floor() } else { x };
            c.text(line, at, y, WHITE);
        }
    }
}
