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
/// Light left at a corner with 3, 2, 1 or 0 solid blocks around it (ambient occlusion), of 256.
const AO: [u16; 4] = [115, 166, 210, 256];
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

/// The light and occlusion at a side's four corners (bit 0: far along the next axis, bit 1: along
/// the one after): the two blocks beside the corner and the one diagonal, in the layer the side
/// looks into. Solid ones darken it and give no light; the others are averaged in.
fn side_corners(cells: &Cells, i: usize, d: usize) -> [Corner; 4] {
    let front = i.wrapping_add_signed(STEP[d]);
    let light = spread(if cells.kind[front] == K_MISSING { cells.light[i] } else { cells.light[front] });
    let (a, b) = (STRIDE[(AXIS[d] + 1) % 3], STRIDE[(AXIS[d] + 2) % 3]);
    std::array::from_fn(|c| {
        let (sa, sb) = (if c & 1 != 0 { a } else { -a }, if c & 2 != 0 { b } else { -b });
        let around = [front.wrapping_add_signed(sa), front.wrapping_add_signed(sb), front.wrapping_add_signed(sa + sb)];
        let [s1, s2, s3] = around.map(|k| cells.kind[k] == K_SOLID);
        let s3 = (s1 && s2) || s3;
        let (mut sum, mut n) = (light, 1);
        for (blocked, k) in [(s1, around[0]), (s2, around[1]), (s3, around[2])] {
            if !blocked && cells.kind[k] != K_MISSING {
                sum += spread(cells.light[k]);
                n += 1;
            }
        }
        Corner { light: mean(sum, n), ao: AO[3 - (usize::from(s1) + usize::from(s2) + usize::from(s3))] }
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
                    // Each side's occlusion and light at its four corners, when a quad needs them.
                    let mut sides: [Option<[Corner; 4]>; 6] = [None; 6];
                    let pick = |n: u32| Random::new(place_seed(corner[0] + x as i32, corner[1] + y as i32, corner[2] + z as i32)).below(n as i32) as u32;
                    for q in models.quads(&look, pick) {
                        let at = if q.cull < 6 {
                            let d = q.cull as usize;
                            if hidden & 1 << d != 0 {
                                continue;
                            }
                            let side = sides[d].get_or_insert_with(|| side_corners(cells, i, d));
                            let (a, b) = ((AXIS[d] + 1) % 3, (AXIS[d] + 2) % 3);
                            // Which corner of the side a quad's corner is nearest to.
                            std::array::from_fn(|k| side[usize::from(q.pos[k][a] >= 192) | usize::from(q.pos[k][b] >= 192) << 1])
                        } else {
                            // Inside the block; one too thick to hold light takes its neighbour's.
                            let own = cells.light[i];
                            let l = if own == 0 { cells.light[i.wrapping_add_signed(STEP[q.dir as usize])] } else { own };
                            [Corner { light: mean(spread(l), 1), ao: 256 }; 4]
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
