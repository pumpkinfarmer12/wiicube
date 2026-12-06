//! Filled maps: what the server says of them (`MapItemSavedData`), and how they look in a hand and in
//! a frame (`MapRenderer`, `ItemInHandRenderer`).

use std::cell::RefCell;
use std::collections::HashMap;

use horizon_protocol::packets::play::MapItemData;

use crate::draw::{Draw, Images, Img, Mode, Vertex};
use crate::math::Place;
use crate::pack::Interface;
use crate::text::{Words, rich};
use crate::things;

const SIDE: usize = 128;
/// The image they are drawn from: so many across and down.
const ACROSS: usize = 16;
const DOWN: usize = 8;
pub const IMAGE: (u32, u32) = ((ACROSS * SIDE) as u32, (DOWN * SIDE) as u32);
/// What that image is called.
pub const NAME: &str = "maps";

/// `MapColor`.
const COLORS: [u32; 62] = [
    0, 8368696, 16247203, 13092807, 16711680, 10526975, 10987431, 31744, 16777215, 10791096, 9923917, 7368816, 4210943, 9402184, 16776437, 14188339, 11685080, 6724056, 15066419, 8375321, 15892389, 5000268,
    10066329, 5013401, 8339378, 3361970, 6704179, 6717235, 10040115, 1644825, 16445005, 6085589, 4882687, 55610, 8476209, 7340544, 13742497, 10441252, 9787244, 7367818, 12223780, 6780213, 10505550, 3746083,
    8874850, 5725276, 8014168, 4996700, 4993571, 5001770, 9321518, 2430480, 12398641, 9715553, 6035741, 1474182, 3837580, 5647422, 1356933, 6579300, 14200723, 8365974,
];

/// `MapDecorationTypes` by number: the pictures.
const MARKS: [&str; 40] = [
    "player", "frame", "red_marker", "blue_marker", "target_x", "target_point", "player_off_map", "player_off_limits", "woodland_mansion", "ocean_monument", "white_banner", "orange_banner", "magenta_banner",
    "light_blue_banner", "yellow_banner", "lime_banner", "pink_banner", "gray_banner", "light_gray_banner", "cyan_banner", "purple_banner", "blue_banner", "brown_banner", "green_banner", "red_banner",
    "black_banner", "red_x", "desert_village", "plains_village", "savanna_village", "snowy_village", "taiga_village", "jungle_temple", "swamp_hut", "trial_chambers", "abandoned_camp", "ancient_city",
    "desert_pyramid", "mineshaft", "warm_ocean_ruins",
];
/// Players and markers aren't shown in frames.
const NOT_FRAMED: [usize; 5] = [0, 2, 3, 6, 7];

fn color(packed: u8) -> [u8; 4] {
    let c = COLORS.get(usize::from(packed >> 2)).copied().unwrap_or(0);
    if packed < 4 {
        return [0; 4];
    }
    let much = [180, 220, 255, 135][usize::from(packed & 3)];
    let part = |s: u32| ((c >> s & 255) * much / 255) as u8;
    [part(16), part(8), part(0), 255]
}

struct Mark {
    kind: usize,
    x: f32,
    y: f32,
    turn: f32,
    name: Option<String>,
}

struct Map {
    scale: i8,
    locked: bool,
    colors: Vec<u8>,
    marks: Vec<Mark>,
    /// Its place in the image, and what of it isn't there yet: left, top, right, bottom.
    slot: Option<usize>,
    stale: Option<[usize; 4]>,
}

/// All maps the server has spoken of. The image has room for those seen last.
#[derive(Default)]
pub struct Maps {
    known: HashMap<i32, Map>,
    /// Who has each place, and when it was last wanted.
    slots: Vec<(i32, u32)>,
    now: u32,
}

impl Maps {
    pub fn clear(&mut self) {
        *self = Maps::default();
    }

    pub fn take(&mut self, p: MapItemData, words: &Words) {
        let m = self.known.entry(p.map_id).or_insert_with(|| Map { scale: p.scale, locked: p.locked, colors: vec![0; SIDE * SIDE], marks: Vec::new(), slot: None, stale: Some([0, 0, SIDE, SIDE]) });
        (m.scale, m.locked) = (p.scale, p.locked);
        if let Some(marks) = p.decorations {
            m.marks = marks
                .into_iter()
                .map(|d| Mark { kind: d.kind as usize, x: f32::from(d.x) / 2.0 + 64.0, y: f32::from(d.y) / 2.0 + 64.0, turn: f32::from(d.rot) * 22.5, name: d.name.map(|n| rich(&n, words)) })
                .collect();
        }
        if let Some(patch) = p.patch {
            let (x, y, w, h) = (patch.start_x as usize, patch.start_y as usize, patch.width as usize, patch.height as usize);
            if w == 0 || x + w > SIDE || y + h > SIDE || patch.colors.len() < w * h {
                return;
            }
            for (j, row) in patch.colors.chunks_exact(w).take(h).enumerate() {
                m.colors[(y + j) * SIDE + x..][..w].copy_from_slice(row);
            }
            let [l, t, r, b] = m.stale.unwrap_or([x, y, x + w, y + h]);
            m.stale = Some([l.min(x), t.min(y), r.max(x + w), b.max(y + h)]);
        }
    }

    /// How much of the world a map shows, and whether it is locked; none if it isn't known.
    pub fn about(&self, id: i32) -> Option<(i8, bool)> {
        self.known.get(&id).map(|m| (m.scale, m.locked))
    }

    /// A map is to be seen this frame: where it is in the image.
    fn want(&mut self, id: i32) -> Option<usize> {
        let m = self.known.get_mut(&id)?;
        let slot = match m.slot {
            Some(s) => s,
            None => {
                let s = if self.slots.len() < ACROSS * DOWN {
                    self.slots.push((id, 0));
                    self.slots.len() - 1
                } else {
                    // The one not seen for longest; none of this frame's.
                    let s = (0..self.slots.len()).min_by_key(|s| self.slots[*s].1).filter(|s| self.slots[*s].1 < self.now)?;
                    let old = std::mem::replace(&mut self.slots[s], (id, 0)).0;
                    if let Some(old) = self.known.get_mut(&old) {
                        (old.slot, old.stale) = (None, Some([0, 0, SIDE, SIDE]));
                    }
                    s
                };
                self.known.get_mut(&id)?.slot = Some(s);
                s
            }
        };
        self.slots[slot].1 = self.now;
        Some(slot)
    }

    /// Puts what has changed of the ones wanted into the image.
    pub fn upload(&mut self, images: &Images) {
        let Some((_, image)) = images.others.iter().find(|i| i.0 == NAME) else { return };
        for (slot, (id, when)) in self.slots.iter().enumerate() {
            if *when != self.now {
                continue;
            }
            let Some(m) = self.known.get_mut(id) else { continue };
            let Some([l, t, r, b]) = m.stale.take() else { continue };
            let px: Vec<u8> = (t..b).flat_map(|y| m.colors[y * SIDE + l..y * SIDE + r].iter().flat_map(|c| color(*c))).collect();
            image.put((slot % ACROSS * SIDE + l) as u32, (slot / ACROSS * SIDE + t) as u32, (r - l) as u32, &px);
        }
        self.now += 1;
    }
}

/// What drawing one takes.
pub struct Paper<'a> {
    pub maps: &'a RefCell<Maps>,
    pub image: Img,
    pub atlas: &'a Interface,
}

impl Paper<'_> {
    /// `MapRenderer.render`: at `place`, where a map's pixel is one long and y goes down.
    pub fn map(&self, id: i32, framed: bool, place: &Place, light: [f32; 3], draw: &mut Draw) -> bool {
        let mut maps = self.maps.borrow_mut();
        let Some(slot) = maps.want(id) else { return false };
        let c = things::lit(light, 1.0);
        let side = SIDE as f32;
        let (u, v) = ((slot % ACROSS * SIDE) as f32, (slot / ACROSS * SIDE) as f32);
        let quad = |img, draw: &mut Draw, place: &Place, [x0, y0, x1, y1]: [f32; 4], [u, v, w, h]: [f32; 4]| {
            let at = |x, y, s, t| Vertex::of(place.point([x, y, 0.0]), u + s * w, v + t * h, c);
            draw.quad(img, Mode::Solid, [at(x0, y1, 0.0, 1.0), at(x1, y1, 1.0, 1.0), at(x1, y0, 1.0, 0.0), at(x0, y0, 0.0, 0.0)]);
        };
        quad(self.image, draw, &place.mul(&Place::moved(0.0, 0.0, -0.01)), [0.0, 0.0, side, side], [u, v, side, side]);
        for (n, m) in maps.known[&id].marks.iter().filter(|m| !framed || !NOT_FRAMED.contains(&m.kind)).enumerate() {
            // A little farther apart than in Java, whose depth is finer.
            let z = -0.1 - n as f32 * 0.02;
            let Some(s) = MARKS.get(m.kind).and_then(|k| self.atlas.sprites.get(&format!("map/decorations/{k}"))) else { continue };
            let at = Place::all(&[*place, Place::moved(m.x, m.y, z), Place::turned(2, m.turn), Place::scaled(4.0, 4.0, 4.0), Place::moved(-0.125, 0.125, 0.0)]);
            // Its picture's top is at the bottom here.
            quad(Img::Atlas, draw, &at, [-1.0, 1.0, 1.0, -1.0], [f32::from(s.at[0]), f32::from(s.at[1]), f32::from(s.at[2]), f32::from(s.at[3])]);
            if let Some(name) = m.name.as_ref().filter(|n| !n.is_empty()) {
                let w = things::width(self.atlas, name).max(1.0);
                let k = (25.0 / w).clamp(0.0, 6.0 / 9.0);
                let at = Place::all(&[*place, Place::moved(m.x - w * k / 2.0, m.y + 4.0, -0.2 - n as f32 * 0.02), Place::scaled(k, k, 1.0)]);
                things::patch(draw, self.atlas, &at, [-1.0, -1.0, w, 9.0], [0, 0, 0, 128], Mode::Blend);
                let tint = things::lit(light, 1.0);
                things::words(draw, self.atlas, name, &at.mul(&Place::moved(0.0, 0.0, -0.05)), 0.0, 0.0, [255; 4], [tint[0], tint[1], tint[2]], true, Mode::Solid, 0.0);
            }
        }
        true
    }

    /// `ItemInHandRenderer.renderMap`: with its paper round it.
    pub fn held(&self, id: i32, place: &Place, light: [f32; 3], draw: &mut Draw) {
        let place = Place::all(&[
            *place,
            Place::turned(1, 180.0),
            Place::turned(2, 180.0),
            Place::scaled(0.38, 0.38, 0.38),
            Place::moved(-0.5, -0.5, 0.0),
            Place::scaled(1.0 / 128.0, 1.0 / 128.0, 1.0 / 128.0),
        ]);
        let known = self.maps.borrow().known.contains_key(&id);
        let paper = if known { "map/map_background_checkerboard" } else { "map/map_background" };
        if let Some(s) = self.atlas.sprites.get(paper) {
            let [u, v, w, h] = s.at.map(f32::from);
            let c = things::lit(light, 1.0);
            let at = |x, y, s: f32, t: f32| Vertex::of(place.point([x, y, 0.0]), u + s * w, v + t * h, c);
            draw.quad(Img::Atlas, Mode::Solid, [at(-7.0, 135.0, 0.0, 1.0), at(135.0, 135.0, 1.0, 1.0), at(135.0, -7.0, 1.0, 0.0), at(-7.0, -7.0, 0.0, 0.0)]);
        }
        self.map(id, false, &place, light, draw);
    }
}
