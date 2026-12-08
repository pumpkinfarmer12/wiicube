//! Drawing what moves: the sky's bodies, clouds, entities, items, particles, cracks, the hand, rain.
//! The CPU works out where its corners are and they go into one buffer a frame, in runs that share an
//! image and a way of blending. Things that stay the same (stars, clouds) keep a buffer of their own.

use std::alloc::{Layout, alloc};

use cafe_sys::gx2::draw;
use cafe_sys::gx2::enums::*;
use cafe_sys::gx2::registers;
use cafe_sys::gx2::shader::{self, AttribStream, Component, ComponentSelection, FetchShader};

use crate::gfd;
use crate::math::Mat4;
use crate::sky::Air;
use crate::texture::{BlockTextures, ImageTexture};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Vertex {
    pub pos: [f32; 3],
    /// Texel × 16 of an image, × 256 of a block texture (see [`Vertex::of`], [`Vertex::block`]).
    pub uv: [u16; 2],
    pub layer: u16,
    pub spare: u16,
    pub color: [u8; 4],
}

impl Vertex {
    /// On an image, at a texel.
    pub fn of(pos: [f32; 3], u: f32, v: f32, color: [u8; 4]) -> Vertex {
        Vertex { pos, uv: [(u * 16.0 + 0.5) as u16, (v * 16.0 + 0.5) as u16], layer: 0, spare: 0, color }
    }

    /// On a block texture, at a texel (0..16).
    pub fn block(pos: [f32; 3], u: f32, v: f32, layer: u16, color: [u8; 4]) -> Vertex {
        Vertex { pos, uv: [(u * 256.0 + 0.5) as u16, (v * 256.0 + 0.5) as u16], layer, spare: 0, color }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Img {
    Atlas,
    Entities,
    Blocks,
    /// One of the images of its own, by its place in [`Images::others`].
    Own(u8),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// Drawn or not, texel by texel.
    Solid,
    Blend,
    /// Blended, and hides what is behind it.
    BlendSolid,
    /// Blended over the sky: nothing is nearer or farther.
    Sky,
    /// Added to the sky.
    SkyGlow,
    /// Added to what is there, where nothing is before it.
    Glow,
    /// Darkens and lightens what is there (cracks).
    Crack,
    /// Light added right on what was drawn just before, and nowhere else.
    Sheen,
    /// Not seen, but hides what is behind it.
    Mask,
    /// The colour alone, in the picture's shape, added right on what was drawn just before
    /// (OverlayTexture: a hurt body's red, a creeper's white).
    Overlay,
}

/// When it is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Sky,
    /// With the solid ground.
    World,
    /// After water and glass.
    Late,
    /// Over the world, in the player's own space.
    Hand,
    /// Over the interface, in its pixels: the player's figure in the inventory.
    Figure,
}

struct Run {
    phase: Phase,
    img: Img,
    mode: Mode,
    start: usize,
    count: usize,
}

pub struct Images {
    pub atlas: ImageTexture,
    pub entities: ImageTexture,
    pub others: Vec<(String, ImageTexture)>,
}

impl Images {
    pub fn size(&self, img: Img) -> (u32, u32) {
        match img {
            Img::Atlas => self.atlas.size,
            Img::Entities => self.entities.size,
            Img::Own(i) => self.others[i as usize].1.size,
            Img::Blocks => (16, 16),
        }
    }

    pub fn own(&self, name: &str) -> Option<Img> {
        self.others.iter().position(|(n, _)| n == name).map(|i| Img::Own(i as u8))
    }
}

const CAPACITY: usize = 100_000;
/// Both screens draw the same vertices; three buffers in turn.
const BUFFERS: usize = 3;

struct Program {
    shaders: gfd::Shaders,
    view_proj: u32,
    eye: u32,
    fog: u32,
    size: u32,
    fog_color: u32,
    cutout: u32,
    tint: u32,
    sampler: u32,
}

impl Program {
    fn new(file: &[u8]) -> Program {
        let shaders = gfd::load(file);
        Program {
            view_proj: gfd::vertex_uniform(shaders.vertex, "uViewProj"),
            eye: gfd::vertex_uniform(shaders.vertex, "uEye"),
            fog: gfd::vertex_uniform(shaders.vertex, "uFog"),
            size: gfd::vertex_uniform(shaders.vertex, "uSize"),
            fog_color: gfd::pixel_uniform(shaders.pixel, "uFogColor"),
            cutout: gfd::pixel_uniform(shaders.pixel, "uCutout"),
            tint: gfd::pixel_uniform(shaders.pixel, "uTint"),
            sampler: gfd::pixel_sampler(shaders.pixel, "uImage"),
            shaders,
        }
    }
}

/// Vertices that stay: four a side, in memory of their own.
pub struct Still {
    ptr: *mut Vertex,
    count: usize,
}

impl Still {
    pub fn new(vertices: &[Vertex]) -> Still {
        let layout = Layout::from_size_align(size_of_val(vertices).max(64), VERTEX_BUFFER_ALIGNMENT as usize).unwrap();
        let ptr = unsafe { alloc(layout) }.cast::<Vertex>();
        assert!(!ptr.is_null(), "out of memory for a picture");
        unsafe {
            ptr.copy_from_nonoverlapping(vertices.as_ptr(), vertices.len());
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_ATTRIBUTE_BUFFER, ptr.cast(), size_of_val(vertices) as u32);
        }
        Still { ptr, count: vertices.len() }
    }
}

impl Drop for Still {
    fn drop(&mut self) {
        let layout = Layout::from_size_align((self.count * size_of::<Vertex>()).max(64), VERTEX_BUFFER_ALIGNMENT as usize).unwrap();
        unsafe { std::alloc::dealloc(self.ptr.cast(), layout) };
    }
}

/// Vertices kept from one frame to the next.
pub struct Kept {
    img: Img,
    mode: Mode,
    list: Vec<Vertex>,
}

pub struct Draw {
    images: Program,
    blocks: Program,
    fetch: Box<FetchShader>,
    buffers: [*mut Vertex; BUFFERS],
    current: usize,
    used: usize,
    runs: Vec<Run>,
    phase: Phase,
    tint: std::cell::Cell<[f32; 4]>,
    age: f32,
}

impl Draw {
    pub fn new() -> Draw {
        let (images, blocks) = (Program::new(include_bytes!("dynamic.gsh")), Program::new(include_bytes!("dynamic_blocks.gsh")));
        let stream = |name: &str, offset: u32, format: AttribFormat, w: Component, endian_swap: EndianSwapMode| AttribStream {
            location: gfd::attrib_location(images.shaders.vertex, name),
            buffer: 0,
            offset,
            format,
            index_type: AttribIndexType::VERTEX,
            alu_divisor: 0,
            mask: ComponentSelection::new(Component::X, Component::Y, Component::Z, w),
            endian_swap,
        };
        let attribs = [
            // Float formats need the SCALED flag (see the terrain pipeline).
            stream("aPos", 0, AttribFormat(AttribFormat::TYPE_32_32_32_FLOAT.0 | AttribFormat::FLAG_SCALED.0), Component::One, EndianSwapMode::SWAP_8_IN_32),
            stream("aUV", 12, AttribFormat::TYPE_16_16_16_16, Component::W, EndianSwapMode::SWAP_8_IN_16),
            stream("aColor", 20, AttribFormat::TYPE_8_8_8_8, Component::W, EndianSwapMode::NONE),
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
            assert!(!p.is_null(), "out of memory for what moves");
            p
        });
        Draw { images, blocks, fetch, buffers, current: 0, used: 0, runs: Vec::new(), phase: Phase::World, tint: std::cell::Cell::new([1.0; 4]), age: 0.0 }
    }

    /// Starts a frame's vertices.
    pub fn begin(&mut self, age: f32) {
        self.age = age;
        self.current = (self.current + 1) % BUFFERS;
        self.used = 0;
        self.runs.clear();
    }

    /// When what comes next is drawn.
    pub fn phase(&mut self, phase: Phase) {
        self.phase = phase;
    }

    /// One four-sided piece.
    pub fn quad(&mut self, img: Img, mode: Mode, q: [Vertex; 4]) {
        if self.used + 4 > CAPACITY {
            return;
        }
        // SAFETY: in the buffer, which the GPU is done with (it is two frames old).
        unsafe { self.buffers[self.current].add(self.used).cast::<[Vertex; 4]>().write(q) };
        let phase = self.phase;
        match self.runs.last_mut() {
            Some(r) if r.phase == phase && r.img == img && r.mode == mode => r.count += 4,
            _ => self.runs.push(Run { phase, img, mode, start: self.used, count: 4 }),
        }
        self.used += 4;
    }

    /// Room for `n` sides to be written straight into the buffer; [`Draw::took`] says how many were.
    pub fn room(&mut self, n: usize) -> Option<&mut [[Vertex; 4]]> {
        if self.used + n * 4 > CAPACITY {
            return None;
        }
        // SAFETY: as in `quad`; the vertices are plain numbers, written before they are read.
        Some(unsafe { std::slice::from_raw_parts_mut(self.buffers[self.current].add(self.used).cast(), n) })
    }

    pub fn took(&mut self, img: Img, mode: Mode, n: usize) {
        if n == 0 {
            return;
        }
        let phase = self.phase;
        match self.runs.last_mut() {
            Some(r) if r.phase == phase && r.img == img && r.mode == mode => r.count += n * 4,
            _ => self.runs.push(Run { phase, img, mode, start: self.used, count: n * 4 }),
        }
        self.used += n * 4;
    }

    /// How much there is so far, for [`Draw::since`].
    pub fn mark(&self) -> usize {
        self.used
    }

    /// A copy of what was drawn since a mark, to be drawn again with [`Draw::again`].
    pub fn since(&self, mark: usize) -> Vec<Kept> {
        let mut out = Vec::new();
        for r in self.runs.iter().filter(|r| r.start + r.count > mark) {
            let from = r.start.max(mark);
            // SAFETY: vertices written this frame, in the buffer.
            let list = unsafe { std::slice::from_raw_parts(self.buffers[self.current].add(from), r.start + r.count - from) };
            out.push(Kept { img: r.img, mode: r.mode, list: list.to_vec() });
        }
        out
    }

    pub fn again(&mut self, kept: &[Kept]) {
        for k in kept {
            let Some(room) = self.room(k.list.len() / 4) else { return };
            room.as_flattened_mut().copy_from_slice(&k.list);
            self.took(k.img, k.mode, k.list.len() / 4);
        }
    }

    /// The enchanted sheen over what was drawn since a mark.
    pub fn sheen(&mut self, mark: usize, s: crate::glint::Sheen) {
        let Some(img) = crate::glint::image(s) else { return };
        let now = crate::glint::now(self.age);
        let c = (crate::glint::STRENGTH * 255.0) as u8;
        let runs: Vec<(Img, usize, usize)> = self.runs.iter().filter(|r| r.start + r.count > mark && r.mode == Mode::Solid).map(|r| (r.img, r.start.max(mark), r.start + r.count)).collect();
        for (from, start, end) in runs {
            let Some(room) = self.room((end - start) / 4) else { return };
            let room = room.as_mut_ptr().cast::<Vertex>();
            let per = if from == Img::Blocks { 1.0 / 256.0 } else { 1.0 / 16.0 };
            for q in (0..end - start).step_by(4) {
                // SAFETY: vertices of this frame, and the room behind them.
                let corners = unsafe { self.buffers[self.current].add(start + q).cast::<[Vertex; 4]>().read() };
                let to = corners.map(|v| crate::glint::at(s, now, f32::from(v.uv[0]) * per, f32::from(v.uv[1]) * per));
                // It repeats every 128 texels: near the start, where the numbers are fine.
                let base = [0, 1].map(|i| 256.0 - (to[0][i] / 128.0).floor() * 128.0);
                let out = std::array::from_fn(|i| Vertex::of(corners[i].pos, to[i][0] + base[0], to[i][1] + base[1], [c, c, c, 255]));
                unsafe { room.add(q).cast::<[Vertex; 4]>().write(out) };
            }
            self.took(img, Mode::Sheen, (end - start) / 4);
        }
    }

    /// The frame's vertices are all there.
    pub fn finish(&mut self) {
        if self.used > 0 {
            let at = self.buffers[self.current];
            unsafe { cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_ATTRIBUTE_BUFFER, at.cast(), (self.used * size_of::<Vertex>()) as u32) };
        }
    }

    /// Sets up for an image and a way of blending. `fog` 0 leaves it out.
    fn set(&self, img: Img, mode: Mode, view_proj: &Mat4, air: &Air, fog: f32, images: &Images, textures: &BlockTextures) {
        let p = if img == Img::Blocks { &self.blocks } else { &self.images };
        let size = |(w, h): (u32, u32)| [65535.0 / (16.0 * w as f32), 65535.0 / (16.0 * h as f32), 0.0, 0.0];
        let image = match img {
            Img::Atlas => Some(&images.atlas),
            Img::Entities => Some(&images.entities),
            Img::Own(i) => images.others.get(i as usize).map(|o| &o.1),
            Img::Blocks => None,
        };
        let size = image.map_or([65535.0 / 4096.0, 65535.0 / 4096.0, 0.0, 0.0], |i| size(i.size));
        let (eye, range) = ([air.eye[0], air.eye[1], air.eye[2], fog], air.fog);
        let fog_color = [air.fog_color[0], air.fog_color[1], air.fog_color[2], 1.0];
        let cutout = [if mode == Mode::Solid { 0.1f32 } else { 0.004 }, f32::from(u8::from(mode == Mode::Overlay)), 0.0, 0.0];
        unsafe {
            shader::set_fetch_shader(&*self.fetch);
            shader::set_vertex_shader(&*p.shaders.vertex);
            shader::set_pixel_shader(&*p.shaders.pixel);
            shader::set_shader_mode_ex(ShaderMode::UNIFORM_REGISTER, 48, 64, 0, 0, 200, 192);
            shader::set_vertex_uniform_reg(p.view_proj, 16, view_proj.0.as_ptr().cast());
            shader::set_vertex_uniform_reg(p.eye, 4, eye.as_ptr().cast());
            shader::set_vertex_uniform_reg(p.fog, 4, range.as_ptr().cast());
            shader::set_vertex_uniform_reg(p.size, 4, size.as_ptr().cast());
            shader::set_pixel_uniform_reg(p.fog_color, 4, fog_color.as_ptr().cast());
            shader::set_pixel_uniform_reg(p.cutout, 4, cutout.as_ptr().cast());
            shader::set_pixel_uniform_reg(p.tint, 4, self.tint.get().as_ptr().cast());
            let sky = matches!(mode, Mode::Sky | Mode::SkyGlow);
            registers::set_depth_only_control(u32::from(!sky) as _, u32::from(matches!(mode, Mode::Solid | Mode::BlendSolid | Mode::Mask)) as _, if matches!(mode, Mode::Sheen | Mode::Overlay) { CompareFunction::EQUAL } else { CompareFunction::LEQUAL });
            registers::set_cull_only_control(FrontFace::CCW, false as _, false as _);
            registers::set_color_control(LogicOp::COPY, u32::from(mode != Mode::Solid) as _, false as _, true as _);
            let (from, to) = match mode {
                Mode::SkyGlow | Mode::Glow | Mode::Overlay => (BlendMode::SRC_ALPHA, BlendMode::ONE),
                Mode::Sheen => (BlendMode::SRC_COLOR, BlendMode::ONE),
                Mode::Mask => (BlendMode::ZERO, BlendMode::ONE),
                Mode::Crack => (BlendMode::DST_COLOR, BlendMode::SRC_COLOR),
                _ => (BlendMode::SRC_ALPHA, BlendMode::INV_SRC_ALPHA),
            };
            registers::set_blend_control(RenderTarget::TARGET_0, from, to, BlendCombineMode::ADD, true as _, BlendMode::ZERO, BlendMode::ONE, BlendCombineMode::ADD);
        }
        match image {
            Some(i) => i.bind(p.sampler),
            None => textures.bind(p.sampler),
        }
    }

    /// Draws a phase's runs.
    pub fn render(&self, phase: Phase, view_proj: &Mat4, air: &Air, images: &Images, textures: &BlockTextures) {
        // What is solid first: what shines through a slime has to be there before it.
        let solid = |r: &&Run| matches!(r.mode, Mode::Solid | Mode::Sheen | Mode::Mask);
        let (first, then) = (self.runs.iter().filter(solid), self.runs.iter().filter(|r| !solid(r)));
        for r in first.chain(then).filter(|r| r.phase == phase) {
            let fog = if matches!(phase, Phase::Sky | Phase::Hand | Phase::Figure) || matches!(r.mode, Mode::Crack | Mode::Sheen | Mode::Glow) { 0.0 } else { 1.0 };
            self.set(r.img, r.mode, view_proj, air, fog, images, textures);
            self.go(self.buffers[self.current], self.used, r.start, r.count);
        }
    }

    /// Colours everything drawn from now on.
    pub fn tint(&self, tint: [f32; 4]) {
        self.tint.set(tint);
    }

    /// Draws something that stays, where `view_proj` puts it.
    #[allow(clippy::too_many_arguments)]
    pub fn still(&self, still: &Still, img: Img, mode: Mode, view_proj: &Mat4, air: &Air, fog: f32, images: &Images, textures: &BlockTextures) {
        if still.count > 0 {
            self.set(img, mode, view_proj, air, fog, images, textures);
            self.go(still.ptr, still.count, 0, still.count);
        }
    }

    fn go(&self, buffer: *mut Vertex, all: usize, start: usize, count: usize) {
        unsafe {
            draw::set_attrib_buffer(0, (all * size_of::<Vertex>()) as u32, size_of::<Vertex>() as u32, buffer.cast());
            // A draw takes at most 65 535 vertices.
            for first in (0..count).step_by(65_532) {
                draw::draw_ex(PrimitiveMode::Quads, (count - first).min(65_532) as u32, (start + first) as u32, 1);
            }
        }
    }
}
