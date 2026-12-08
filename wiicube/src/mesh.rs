//! Turning a section's blocks into vertices.
//!
//! A vertex carries its corner's smooth light (the average of the cells around it, as Minecraft's
//! smooth lighting does), its corner occlusion, and its biome colour blended across the blocks that
//! meet there. All of it is whole numbers: the Wii U's processor moves values between its integer
//! and float units through memory, which is slow.

use std::sync::Arc;

use crate::math::{Random, place_seed};
use crate::pack::{Fluid, Models, TINT_FOLIAGE, TINT_GRASS, TINT_WATER, TINTS};
use crate::terrain::{Mesh, Vertex};
use crate::world::{BiomeColors, Cells, K_AIR, K_BELOW, K_CUBE, K_MISSING, K_MODEL, K_SOLID, N, PLAINS};

/// Along each direction: the axis, and the step to the neighbour in the padded array.
const AXIS: [usize; 6] = [1, 1, 0, 0, 2, 2];
const STRIDE: [isize; 3] = [1, (N * N) as isize, N as isize];
const STEP: [isize; 6] = [STRIDE[1], -STRIDE[1], STRIDE[0], -STRIDE[0], STRIDE[2], -STRIDE[2]];
/// Minecraft's face shading, of 256: up, down, east, west, south, north.
const SHADE: [u32; 6] = [256, 128, 154, 154, 205, 205];
/// CardinalLighting.NETHER: there light comes from below as well.
const NETHER_SHADE: [u32; 6] = [230, 230, 154, 154, 205, 205];
/// Whether the level is lit like the Nether.
pub static NETHER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Light left at a corner with 0 to 4 of its cells full blocks (ambient occlusion), of 256: the mean of
/// their shade brightness, 0.2 for a full collision shape and 1 for anything else (BlockModelLighter).
const AO: [u16; 5] = [256, 205, 154, 102, 51];
/// What the lighting needs to know of each block state, a bit each; set once the pack is read.
pub struct States {
    /// Its collision shape is a full block (isCollisionShapeFullBlock): glass and leaves darken corners
    /// too, soul sand doesn't.
    pub full: Vec<u64>,
    /// It gives light, and so is lit flat (ModelBlockRenderer: no occlusion on what glows).
    pub glows: Vec<u64>,
}
pub static STATES: std::sync::OnceLock<States> = std::sync::OnceLock::new();

fn bit(bits: &[u64], s: u16) -> bool {
    bits.get(usize::from(s) >> 6).is_some_and(|w| w >> (s & 63) & 1 != 0)
}
/// The kinds that hide the face next to them.
const HIDES: u32 = 1 << K_SOLID | 1 << K_BELOW | 1 << K_MISSING;
/// 17 × 12 / n: turns a sum of n light levels into the 0..255 the vertex holds, times 12.
const MEAN: [u32; 5] = [0, 204, 102, 68, 51];

/// What one corner of a block's side gets: its light (sky, block) and occlusion.
#[derive(Clone, Copy)]
struct Corner {
    light: [u8; 2],
    ao: u16,
}

/// A light cell as two 16-bit sums.
fn spread(light: u8) -> u32 {
    u32::from(light >> 4) << 16 | u32::from(light & 15)
}

/// The mean of `n` spread light cells, as the vertex holds it.
fn mean(sum: u32, n: usize) -> [u8; 2] {
    [((sum >> 16) * MEAN[n] / 12) as u8, ((sum & 0xFFFF) * MEAN[n] / 12) as u8]
}

/// Whether the cell's block has a full collision shape (below the world and missing chunks don't count).
fn full(cells: &Cells, k: usize) -> bool {
    !matches!(cells.kind[k], K_BELOW | K_MISSING) && STATES.get().is_some_and(|f| bit(&f.full, cells.state[k]))
}

/// The cell one further in direction `d`, if the padded section holds it.
fn beyond(k: usize, d: usize) -> Option<usize> {
    let at = match AXIS[d] {
        0 => k % N,
        1 => k / (N * N),
        _ => k / N % N,
    };
    let to = at.checked_add_signed(STEP[d].signum())?;
    (to < N).then(|| k.wrapping_add_signed(STEP[d]))
}

/// The light and occlusion at the four corners of a side facing `d` (bit 0: far along the next axis,
/// bit 1: along the one after), as BlockModelLighter.prepareQuadAmbientOcclusion has them. A face on
/// the block's side (`cubic`) looks at the layer in front of it, one inside the block at its own: the
/// two cells beside the corner, the diagonal one (or, when neither side lets light through, the first
/// side again) and the one in the middle, their light blended (LightCoordsUtil.smoothBlend) and their
/// shade brightness averaged.
fn side_corners(cells: &Cells, i: usize, d: usize, cubic: bool) -> [Corner; 4] {
    let front = i.wrapping_add_signed(STEP[d]);
    let sample = if cubic { front } else { i };
    let at = if cells.kind[front] == K_MISSING || cells.kind[front] == K_SOLID { i } else { front };
    let center = cells.light[at];
    // Around a lit middle, a dark cell (a solid block) takes its light, and a skyless one its sky.
    let bright = center >> 4 > 2 || center & 15 > 2;
    let blend = |l: u8| if !bright { l } else if l == 0 { center } else if l >> 4 == 0 { l | center & 0xF0 } else { l };
    let middle = usize::from(full(cells, sample));
    let (a, b) = (STRIDE[(AXIS[d] + 1) % 3], STRIDE[(AXIS[d] + 2) % 3]);
    // isLightPermeable (anything but an opaque block) of the cell past a side one, out the way the face
    // looks; at the edge of what was copied, the side cell itself.
    let open = |k: usize| cells.kind[beyond(k, d).unwrap_or(k)] != K_SOLID;
    std::array::from_fn(|c| {
        let (sa, sb) = (if c & 1 != 0 { a } else { -a }, if c & 2 != 0 { b } else { -b });
        let (k1, k2) = (sample.wrapping_add_signed(sa), sample.wrapping_add_signed(sb));
        let k3 = if open(k1) || open(k2) { sample.wrapping_add_signed(sa + sb) } else { k1 };
        let sum = spread(center) + spread(blend(cells.light[k1])) + spread(blend(cells.light[k2])) + spread(blend(cells.light[k3]));
        let shade = usize::from(full(cells, k1)) + usize::from(full(cells, k2)) + usize::from(full(cells, k3)) + middle;
        Corner { light: mean(sum, 4), ao: AO[shade] }
    })
}

/// What a quad's four corners look like.
struct Corners {
    pos: [[u16; 3]; 4],
    uv: [[u8; 2]; 4],
    /// Tint, 0..255.
    tint: [[u8; 3]; 4],
    /// The side's shade, of 256.
    shade: u32,
    at: [Corner; 4],
}

/// `moving`: which moving texture the layer is, 255 for none.
fn push_quad(out: &mut Vec<Vertex>, q: &Corners, layer: u16, moving: u8) {
    // Split along the brighter diagonal, so occlusion doesn't streak across the quad.
    let start = usize::from(q.at[0].ao + q.at[2].ao < q.at[1].ao + q.at[3].ao);
    let quad: [Vertex; 4] = std::array::from_fn(|k| {
        let i = (start + k) & 3;
        let [x, y, z] = q.pos[i];
        let c = q.at[i];
        let level = q.shade * u32::from(c.ao);
        let [r, g, b] = q.tint[i].map(|t| ((u32::from(t) * level) >> 16) as u8);
        Vertex { pos: [x, y, z, layer], tex: [q.uv[i][0], q.uv[i][1], c.light[0], c.light[1]], color: [r, g, b, moving] }
    });
    out.extend_from_slice(&quad);
}

/// The biome colours of a section: the same everywhere, or worked out at each corner of the block
/// grid from the four blocks that meet there, so that borders blend.
struct Tints {
    colors: Arc<Vec<BiomeColors>>,
    fixed: [[u8; 3]; TINTS.len()],
    /// The section's only biome, if it has one.
    only: Option<u8>,
    /// Corners already worked out (17 × 17, by 5 biome layers, by 3 tints); alpha is 1 once set.
    corners: Box<[[u8; 4]; 17 * 17 * 5 * 3]>,
}

impl Tints {
    fn start(&mut self, biome: &[u8; 180]) {
        self.only = biome.iter().all(|b| *b == biome[0]).then_some(biome[0]);
        if self.only.is_none() {
            self.corners.fill([0; 4]);
        }
    }

    fn color(&self, biome: u8, pick: usize) -> [u8; 3] {
        self.colors.get(biome as usize).copied().unwrap_or(PLAINS)[pick]
    }

    fn at(&mut self, cells: &Cells, tint: u8, p: [u16; 3]) -> [u8; 3] {
        let pick = match tint {
            TINT_GRASS => 0,
            TINT_FOLIAGE => 1,
            TINT_WATER => 2,
            _ => return self.fixed.get(tint as usize).copied().unwrap_or([255; 3]),
        };
        if let Some(b) = self.only {
            return self.color(b, pick);
        }
        // Positions are in 1/128 block from a block below the corner: the nearest grid corner.
        let corner = |v: u16| (((i32::from(v) + 64) >> 7) - 1).clamp(0, 16) as usize;
        let (x, z) = (corner(p[0]), corner(p[2]));
        let y = ((i32::from(p[1]) >> 7) - 1).clamp(0, 16) as usize >> 2;
        let slot = ((y * 17 + z) * 17 + x) * 3 + pick;
        let [r, g, b, known] = self.corners[slot];
        if known != 0 {
            return [r, g, b];
        }
        // Biome cells along a side, from the one before the section: block b is in (b + 4) / 4.
        let mut sum = [0u32; 3];
        for (bx, bz) in [(x + 3, z + 3), (x + 4, z + 3), (x + 3, z + 4), (x + 4, z + 4)] {
            let c = self.color(cells.biome[(y * 6 + (bz >> 2)) * 6 + (bx >> 2)], pick);
            for k in 0..3 {
                sum[k] += u32::from(c[k]);
            }
        }
        let [r, g, b] = sum.map(|s| (s >> 2) as u8);
        self.corners[slot] = [r, g, b, 1];
        [r, g, b]
    }
}

/// Makes meshes, one section at a time, reusing its buffers.
pub struct SectionMesher {
    models: Arc<Models>,
    pub cells: Box<Cells>,
    tints: Tints,
    /// By the way they face, then those that face no one way ([`Mesh`] keeps them apart).
    opaque: [Vec<Vertex>; 7],
    translucent: Vec<Vertex>,
    /// Where the last mesh had blocks drawn from entity models, and their states.
    pub fixtures: Vec<([i32; 3], u16)>,
}

impl SectionMesher {
    pub fn new(models: Arc<Models>) -> SectionMesher {
        let tints = Tints {
            colors: Arc::new(Vec::new()),
            fixed: TINTS.map(|t| t.map(|c| (c * 255.0) as u8)),
            only: None,
            corners: vec![[0; 4]; 17 * 17 * 5 * 3].into_boxed_slice().try_into().unwrap(),
        };
        SectionMesher { models, cells: Cells::new(), tints, opaque: Default::default(), translucent: Vec::new(), fixtures: Vec::new() }
    }

    pub fn set_biomes(&mut self, colors: Arc<Vec<BiomeColors>>) {
        self.tints.colors = colors;
    }

    /// The mesh of the section in `cells`, whose corner is at `origin`; `None` if nothing in it
    /// can be seen.
    pub fn mesh(&mut self, origin: [f32; 3]) -> Option<Mesh> {
        let SectionMesher { models, cells, tints, opaque, translucent, fixtures } = self;
        fixtures.clear();
        let shades = if NETHER.load(std::sync::atomic::Ordering::Relaxed) { NETHER_SHADE } else { SHADE };
        opaque.iter_mut().for_each(Vec::clear);
        translucent.clear();
        tints.start(&cells.biome);
        let corner = origin.map(|v| v as i32);
        for y in 0..16usize {
            for z in 0..16usize {
                let row = ((y + 1) * N + z + 1) * N + 1;
                for x in 0..16usize {
                    let i = row + x;
                    let kind = cells.kind[i];
                    if kind == K_AIR {
                        continue;
                    }
                    // SAFETY: i is inside the padded section, so its neighbours are in the array.
                    let neighbour = |d: usize| unsafe { *cells.kind.get_unchecked(i.wrapping_add_signed(STEP[d])) };
                    // Which sides a neighbour hides: a solid one, or the unknown.
                    let hides = |d: usize| (HIDES >> neighbour(d) & 1) << d;
                    let mut hidden = hides(0) | hides(1) | hides(2) | hides(3) | hides(4) | hides(5);
                    if hidden == 0x3F && kind != K_MODEL {
                        continue;
                    }
                    let look = models.look(cells.state[i]);
                    if look.fixture != 0 {
                        fixtures.push(([corner[0] + x as i32, corner[1] + y as i32, corner[2] + z as i32], cells.state[i]));
                    }
                    if kind == K_CUBE {
                        // Glass and leaves hide their own kind's sides.
                        for (d, step) in STEP.iter().enumerate() {
                            let same = neighbour(d) == K_CUBE && models.look(cells.state[i.wrapping_add_signed(*step)]).group == look.group;
                            hidden |= u32::from(same) << d;
                        }
                    }
                    let mut base = [(x * 128) as u16, (y * 128) as u16, (z * 128) as u16];
                    if look.offset != 0 {
                        // BlockBehaviour.OffsetType: plants stand a little off the middle.
                        let off = crate::pack::stray(look.offset, corner[0] + x as i32, corner[2] + z as i32);
                        for (b, o) in base.iter_mut().zip(off) {
                            *b = b.wrapping_add((o * 128.0).round() as i16 as u16);
                        }
                    }
                    if look.fluid.is_some() {
                        // Inside a sea: the same on every side, so nothing of it shows.
                        if look.parts.1 == 0 && STEP.iter().all(|s| cells.state[i.wrapping_add_signed(*s)] == cells.state[i]) {
                            continue;
                        }
                        mesh_fluid(models, cells, i, base, look.fluid, tints, if look.fluid.is_water() { translucent } else { &mut opaque[6] });
                    }
                    // Each side's occlusion and light at its four corners, when a quad needs them: on the
                    // block's side, and inside it.
                    let mut sides: [Option<[Corner; 4]>; 12] = [None; 12];
                    let glows = STATES.get().is_some_and(|f| bit(&f.glows, cells.state[i]));
                    let pick = |n: u32| Random::new(place_seed(corner[0] + x as i32, corner[1] + y as i32, corner[2] + z as i32)).below(n as i32) as u32;
                    for q in models.quads(&look, pick) {
                        if q.cull < 6 && hidden & 1 << q.cull != 0 {
                            continue;
                        }
                        let d = usize::from(q.dir.min(5));
                        // On the block's side: every corner on the plane it faces.
                        let edge = if d & 1 == 0 { 256 } else { 128 };
                        let cubic = q.cull < 6 || q.pos.iter().all(|p| p[AXIS[d]] == edge);
                        let at = if q.flat || glows {
                            // Lit flat, by the cell in front on the side, else its own; one too thick
                            // to hold light takes its neighbour's.
                            let own = cells.light[i];
                            let front = cells.light[i.wrapping_add_signed(STEP[d])];
                            let l = if cubic && cells.kind[i.wrapping_add_signed(STEP[d])] != K_MISSING || own == 0 { front } else { own };
                            [Corner { light: mean(spread(l), 1), ao: 256 }; 4]
                        } else {
                            let side = sides[d + 6 * usize::from(!cubic)].get_or_insert_with(|| side_corners(cells, i, d, cubic));
                            let (a, b) = ((AXIS[d] + 1) % 3, (AXIS[d] + 2) % 3);
                            // The four corners weighed by where each of the quad's lies on the side.
                            std::array::from_fn(|k| {
                                let f = |v: u16| f32::from(v.clamp(128, 256) - 128) / 128.0;
                                let (u, v) = (f(q.pos[k][a]), f(q.pos[k][b]));
                                let w = [(1.0 - u) * (1.0 - v), u * (1.0 - v), (1.0 - u) * v, u * v];
                                let (mut l, mut o) = ([0.0f32; 2], 0.0f32);
                                for (c, w) in side.iter().zip(w) {
                                    l = [l[0] + f32::from(c.light[0]) * w, l[1] + f32::from(c.light[1]) * w];
                                    o += f32::from(c.ao) * w;
                                }
                                Corner { light: l.map(|x| (x + 0.5) as u8), ao: (o + 0.5) as u16 }
                            })
                        };
                        let pos = q.pos.map(|p| [base[0].wrapping_add(p[0]), base[1].wrapping_add(p[1]), base[2].wrapping_add(p[2])]);
                        let tint = if q.tinted { pos.map(|p| tints.at(cells, look.tint, p)) } else { [[255; 3]; 4] };
                        let corners = Corners { pos, uv: q.uv, tint, shade: shades[q.dir as usize], at };
                        // A side at the block's edge faces out of it; others may be turned any way.
                        push_quad(if q.translucent { translucent } else { &mut opaque[usize::from(q.cull.min(6))] }, &corners, q.layer, models.moving[q.layer as usize]);
                    }
                }
            }
        }
        (!translucent.is_empty() || opaque.iter().any(|o| !o.is_empty())).then(|| Mesh::new(opaque, translucent, origin))
    }
}

/// Water or lava in one block (LiquidBlockRenderer): its surface slopes between the heights of the
/// blocks around it, and shows from below too.
fn mesh_fluid(models: &Models, cells: &Cells, i: usize, base: [u16; 3], fluid: Fluid, tints: &mut Tints, out: &mut Vec<Vertex>) {
    let cell = |dx: isize, dy: isize, dz: isize| i.wrapping_add_signed(dx + dz * N as isize + dy * (N * N) as isize);
    let solid = |k: usize| HIDES >> cells.kind[k] & 1 != 0;
    let fluid_in = |k: usize| if matches!(cells.kind[k], K_MODEL | K_CUBE) { models.look(cells.state[k]).fluid } else { Fluid(0) };
    let same = |k: usize| {
        let f = fluid_in(k);
        f.is_some() && f.same(fluid)
    };
    let open = |k: usize| !solid(k) && !same(k);
    let up = cell(0, 1, 0);
    let covered = same(up);
    let sides = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(dx, dz)| open(cell(dx, 0, dz)));
    let bottom = open(cell(0, -1, 0));
    // Deep in the sea: nothing of it shows.
    if covered && !bottom && sides == [false; 4] {
        return;
    }
    // A cell's surface: full under more of the same, its own height, 0 in the open, -1 in a wall.
    let height = |dx: isize, dz: isize| -> f32 {
        let k = cell(dx, 0, dz);
        let f = fluid_in(k);
        if f.is_some() && f.same(fluid) {
            if same(cell(dx, 1, dz)) { 1.0 } else { f.height() }
        } else if solid(k) {
            -1.0
        } else {
            0.0
        }
    };
    let own = if covered { 1.0 } else { fluid.height() };
    // A corner's height: the four cells around it, nearly full ones counting ten times.
    let corner = |sx: isize, sz: isize| -> f32 {
        if own >= 1.0 {
            return 1.0;
        }
        let (a, b) = (height(sx, 0), height(0, sz));
        if a >= 1.0 || b >= 1.0 {
            return 1.0;
        }
        let (mut sum, mut weight) = (0.0, 0.0);
        let mut add = |h: f32| {
            let w = if h >= 0.8 { 10.0 } else if h >= 0.0 { 1.0 } else { 0.0 };
            sum += h * w;
            weight += w;
        };
        if a > 0.0 || b > 0.0 {
            let d = height(sx, sz);
            if d >= 1.0 {
                return 1.0;
            }
            add(d);
        }
        add(own);
        add(a);
        add(b);
        if weight > 0.0 { sum / weight } else { own }
    };
    let (nw, ne, sw, se) = (corner(-1, -1), corner(1, -1), corner(-1, 1), corner(1, 1));
    let (l, u) = (cells.light[i], cells.light[up]);
    let light = [(l >> 4).max(u >> 4) * 17, (l & 15).max(u & 15) * 17];
    let water = fluid.is_water();
    let (still, flow) = if water { (models.liquid[0], models.liquid[1]) } else { (models.liquid[2], models.liquid[3]) };
    let point = |x: u16, h: f32, z: u16| [base[0] + 128 + x * 128, base[1] + 128 + (h * 128.0) as u16, base[2] + 128 + z * 128];
    let mut quad = |pos: [[u16; 3]; 4], uv: [[f32; 2]; 4], shade: u32, layer: u16| {
        let tint = pos.map(|p| if water { tints.at(cells, TINT_WATER, p) } else { [255; 3] });
        let uv = uv.map(|t| t.map(|v| (v * 128.0 + 0.5) as u8));
        push_quad(out, &Corners { pos, uv, tint, shade, at: [Corner { light, ao: 256 }; 4] }, layer, models.moving[layer as usize]);
    };
    if !covered && !(solid(up) && own >= 1.0) {
        let top = [point(0, sw, 1), point(1, se, 1), point(1, ne, 0), point(0, nw, 0)];
        let (fx, fz) = (nw + sw - ne - se, nw + ne - sw - se);
        let (uv, layer) = if fx.abs() + fz.abs() < 1.0e-3 {
            ([[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]], still)
        } else {
            // The flowing texture, turned along the way it flows: one lot of texels a block.
            let (s, c) = (fz.atan2(fx) - core::f32::consts::FRAC_PI_2).sin_cos();
            let (s, c) = (s * 0.25, c * 0.25);
            ([[0.5 - c + s, 0.5 + c + s], [0.5 + c + s, 0.5 + c - s], [0.5 + c - s, 0.5 - c - s], [0.5 - c - s, 0.5 - c + s]].map(|t| t.map(|v| v * 2.0)), flow)
        };
        quad(top, uv, 256, layer);
        quad([top[1], top[0], top[3], top[2]], [uv[1], uv[0], uv[3], uv[2]], 256, layer);
    }
    if bottom {
        quad([point(0, 0.0, 0), point(1, 0.0, 0), point(1, 0.0, 1), point(0, 0.0, 1)], [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]], 128, still);
    }
    for (open, (x0, z0, h0), (x1, z1, h1), shade) in [
        (sides[0], (1, 1, se), (1, 0, ne), 154),
        (sides[1], (0, 0, nw), (0, 1, sw), 154),
        (sides[2], (0, 1, sw), (1, 1, se), 205),
        (sides[3], (1, 0, ne), (0, 0, nw), 205),
    ] {
        if open {
            let v = |h: f32| 1.0 - h;
            quad([point(x0, 0.0, z0), point(x1, 0.0, z1), point(x1, h1, z1), point(x0, h0, z0)], [[0.0, 1.0], [1.0, 1.0], [1.0, v(h1)], [0.0, v(h0)]], shade, flow);
        }
    }
}
