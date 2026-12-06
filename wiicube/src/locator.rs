//! The locator bar: where the server's waypoints are, other players most of all, as dots along the
//! bar above the hotbar (Java's LocatorBar, ClientWaypointManager and TrackedWaypoint).

use horizon_protocol::packets::play::{TrackedWaypoint, WaypointId, WaypointTarget};

use crate::math::Mat4;
use crate::ui::{Canvas, Color, HEIGHT, WHITE, WIDTH};

/// A dot: how far from the middle, its picture, its colour, and whether it is above (1) or below.
pub struct Dot {
    along: f32,
    picture: &'static str,
    color: Color,
    beyond: i8,
}

/// Where the player looks from.
pub struct View<'a> {
    pub eye: [f32; 3],
    /// Where the player stands.
    pub feet: [f64; 3],
    /// Degrees as Java has them, and the angle from top to bottom.
    pub pitch: f32,
    pub yaw: f32,
    pub fov: f32,
    pub view_proj: &'a Mat4,
    pub me: u128,
    /// The eyes of somebody who is near enough to be seen.
    pub somebody: &'a dyn Fn(u128) -> Option<[f64; 3]>,
}

#[derive(Default)]
pub struct Waypoints(Vec<TrackedWaypoint>);

impl Waypoints {
    /// `ClientboundTrackedWaypointPacket.apply`: 0 starts, 1 ends, 2 moves.
    pub fn hear(&mut self, p: TrackedWaypoint) {
        let at = self.0.iter().position(|w| w.id == p.id);
        match (p.operation, at) {
            (0, Some(i)) => self.0[i] = p,
            (0, None) => self.0.push(p),
            (1, Some(i)) => {
                self.0.remove(i);
            }
            (2, Some(i)) if std::mem::discriminant(&self.0[i].target) == std::mem::discriminant(&p.target) => self.0[i].target = p.target,
            _ => {}
        }
    }

    pub fn any(&self) -> bool {
        !self.0.is_empty()
    }

    /// The dots on the bar, the farthest first.
    pub fn dots(&self, v: &View) -> Vec<Dot> {
        let middle = |b: [i32; 3]| b.map(|c| f64::from(c) + 0.5);
        let chunk = |c: [i32; 2], y: f64| middle([c[0] * 16 + 8, y.floor() as i32, c[1] * 16 + 8]);
        let mut out: Vec<(f64, Dot)> = Vec::new();
        for w in self.0.iter().filter(|w| w.id != WaypointId::Uuid(v.me)) {
            // Where it shows, and where it counts from.
            let (shown, real) = match w.target {
                WaypointTarget::Block(b) => {
                    let eyes = match w.id {
                        WaypointId::Uuid(u) => (v.somebody)(u).filter(|e| (0..3).map(|i| (e[i].floor() as i32 - b[i]).abs()).sum::<i32>() <= 4),
                        _ => None,
                    };
                    (Some(eyes.unwrap_or_else(|| middle(b))), Some(middle(b)))
                }
                WaypointTarget::Chunk(c) => (Some(chunk(c, f64::from(v.eye[1]))), Some(chunk(c, v.feet[1]))),
                _ => (None, None),
            };
            let turned = match (w.target, shown) {
                (WaypointTarget::Azimuth(a), _) => a.to_degrees(),
                (_, Some(p)) => (p[2] as f32 - v.eye[2]).atan2(p[0] as f32 - v.eye[0]).to_degrees() - 90.0,
                _ => v.yaw,
            };
            let angle = (turned - v.yaw + 180.0).rem_euclid(360.0) - 180.0;
            if angle <= -60.0 || angle > 60.0 {
                continue;
            }
            let far = real.map_or(f64::INFINITY, |p| (0..3).map(|i| (p[i] - v.feet[i]).powi(2)).sum::<f64>().sqrt());
            let beyond = match (w.target, shown) {
                (WaypointTarget::Block(_), Some(p)) => {
                    let m = &v.view_proj.0;
                    let at = |row: usize| m[row] * p[0] as f32 + m[4 + row] * p[1] as f32 + m[8 + row] * p[2] as f32 + m[12 + row];
                    let (y, depth) = (at(1), at(3));
                    // Behind the eye it is the other way up.
                    if depth.abs() < 1.0e-4 { 0.0 } else if depth < 0.0 { if y / depth > 0.0 { -2.0 } else { 2.0 } } else { y / depth }
                }
                (WaypointTarget::Empty, _) => 0.0,
                // How far up the screen the horizon is.
                _ => v.pitch.to_radians().tan() / (v.fov / 2.0).to_radians().tan(),
            };
            let color = w.color.map_or_else(
                || {
                    let hash = match &w.id {
                        WaypointId::Uuid(u) => {
                            let both = (u >> 64) as u64 ^ *u as u64;
                            (both >> 32) as u32 ^ both as u32
                        }
                        WaypointId::Name(n) => n.encode_utf16().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c))),
                    };
                    bright([(hash >> 16) as u8, (hash >> 8) as u8, hash as u8])
                },
                |c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255],
            );
            let dot = Dot { along: (angle * 173.0 / 2.0 / 60.0).floor(), picture: picture(&w.style, far as f32), color, beyond: if beyond > 1.0 { 1 } else if beyond < -1.0 { -1 } else { 0 } };
            out.push((far, dot));
        }
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out.into_iter().map(|d| d.1).collect()
    }
}

/// `WaypointStyle.sprite`, of the two styles the game has.
fn picture(style: &str, far: f32) -> &'static str {
    const DOTS: [&str; 5] = ["hud/locator_bar_dot/bowtie", "hud/locator_bar_dot/default_0", "hud/locator_bar_dot/default_1", "hud/locator_bar_dot/default_2", "hud/locator_bar_dot/default_3"];
    let (near, list) = if style.ends_with("bowtie") { (64.0, &DOTS[..]) } else { (128.0, &DOTS[1..]) };
    if far < near {
        return list[0];
    }
    if far >= 332.0 {
        return list[list.len() - 1];
    }
    list[1 + ((far - near) / (332.0 - near) * (list.len() as f32 - 2.0)).floor() as usize]
}

/// `ARGB.setBrightness` at 0.9: the same hue and saturation.
fn bright(c: [u8; 3]) -> Color {
    let most = f32::from(*c.iter().max().unwrap());
    let v = |c: u8| if most == 0.0 { 230 } else { (f32::from(c) / most * 0.9 * 255.0).round() as u8 };
    [v(c[0]), v(c[1]), v(c[2]), 255]
}

pub fn draw(c: &mut Canvas, dots: &[Dot]) {
    let top = HEIGHT - 29.0;
    c.stretched("hud/locator_bar_background", (WIDTH / 2.0).floor() - 91.0, top, 182.0, 5.0, WHITE);
    let middle = ((WIDTH - 9.0) / 2.0).ceil();
    // The arrows blink: ten ticks, then four.
    let frame = if (c.now * 20.0) as u32 % 14 < 10 { 0.0 } else { 5.0 };
    for d in dots {
        c.sprite_color(d.picture, middle + d.along, top - 2.0, d.color);
        if d.beyond != 0 {
            let (name, y) = if d.beyond > 0 { ("hud/locator_bar_arrow_up", -6.0) } else { ("hud/locator_bar_arrow_down", 6.0) };
            c.part(name, 0.0, frame, 7.0, 5.0, middle + d.along + 1.0, top + y);
        }
    }
}
