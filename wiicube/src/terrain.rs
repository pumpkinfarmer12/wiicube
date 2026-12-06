//! Drawing terrain meshes: one vertex buffer per 16×16×16 section, four vertices a quad; one index buffer
//! shared by every mesh turns each quad into two triangles.

use std::alloc::{Layout, alloc, dealloc};

use cafe_sys::gx2::draw;
use cafe_sys::gx2::enums::*;
use cafe_sys::gx2::shader::{self, AttribStream, Component, ComponentSelection, FetchShader};

use cafe_sys::gx2::registers;

use crate::gfd;
use crate::math::{Frustum, Mat4};
use crate::sky::Air;
use crate::texture::BlockTextures;

/// What one screen's frame is drawn with.
pub struct Frame<'a> {
    pub view_proj: Mat4,
    pub air: Air,
    /// How many layers on from its own each moving texture is.
    pub moving: &'a [f32; MOVING],
}

/// How many moving textures the shader has room for.
pub const MOVING: usize = 40;

/// 16 bytes. `pos`: x, y, z in 1/128 block from one block below the section's corner (models reach
/// out of their block by up to one), and the texture layer. `tex`: u, v in 1/8 texel, sky light and block light (level × 17, smoothed across the corner).
/// `color`: tint × face shade × corner occlusion, and which moving texture it is (255 none). The CPU writes big-endian; the fetch shader
/// swaps the u16s back (8-in-16).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub pos: [u16; 4],
    pub tex: [u8; 4],
    pub color: [u8; 4],
}

/// A section's vertices in GPU-readable memory, with where the section is: the opaque and cutout
/// quads first, by the way they face, then the translucent ones (drawn blended, after everything
/// opaque).
pub struct Mesh {
    ptr: *mut Vertex,
    count: usize,
    opaque: usize,
    /// Where the opaque quads of each direction end, in [`ORDER`].
    ends: [u32; 7],
    /// The section's corner in world space.
    pub origin: [f32; 3],
}

// SAFETY: the vertices belong to the mesh alone.
unsafe impl Send for Mesh {}

/// The order directions (up, down, east, west, south, north; 6 for none in particular) are kept in:
/// of two opposites the eye usually sees one, so the ones seen together lie together.
const ORDER: [usize; 7] = [1, 3, 5, 6, 4, 2, 0];

impl Mesh {
    /// Copies the vertices where the GPU can read them. Any thread may do this; the render loop
    /// then calls [`Mesh::arrive`] before drawing it.
    pub fn new(opaque: &[Vec<Vertex>; 7], translucent: &[Vertex], origin: [f32; 3]) -> Mesh {
        let opaque_count = opaque.iter().map(Vec::len).sum::<usize>();
        let count = opaque_count + translucent.len();
        let size = count * size_of::<Vertex>();
        let ptr = unsafe { alloc(Mesh::layout(count)) }.cast::<Vertex>();
        assert!(!ptr.is_null(), "out of memory for a mesh");
        let mut at = 0;
        let mut ends = [0; 7];
        unsafe {
            for (d, end) in ORDER.into_iter().zip(&mut ends) {
                ptr.add(at).copy_from_nonoverlapping(opaque[d].as_ptr(), opaque[d].len());
                at += opaque[d].len();
                *end = at as u32;
            }
            ptr.add(at).copy_from_nonoverlapping(translucent.as_ptr(), translucent.len());
            // Out of this core's cache; the GPU reads memory.
            cafe_sys::coreinit::cache::dc_flush_range(ptr.cast(), size as u32);
        }
        Mesh { ptr, count, opaque: opaque_count, ends, origin }
    }

    /// Makes the GPU forget what it knows of this memory. For the thread that draws.
    pub fn arrive(&self) {
        unsafe { cafe_sys::gx2::mem::invalidate(InvalidateMode::ATTRIBUTE_BUFFER, self.ptr.cast(), (self.count * size_of::<Vertex>()) as u32) };
    }

    fn layout(count: usize) -> Layout {
        Layout::from_size_align((count * size_of::<Vertex>()).max(64), VERTEX_BUFFER_ALIGNMENT as usize).unwrap()
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn has_translucent(&self) -> bool {
        self.count > self.opaque
    }

    /// Whether any of it is on the screen and nearer than the fog's end.
    pub fn visible(&self, frustum: &Frustum, eye: [f32; 3], fog: f32) -> bool {
        // From the eye to the nearest of the section's columns.
        let away = |a: usize| (self.origin[a] - 1.0 - eye[a]).max(eye[a] - self.origin[a] - 17.0).max(0.0);
        if away(0).powi(2) + away(2).powi(2) > fog * fog {
            return false;
        }
        // Models reach out of their blocks by up to one.
        frustum.contains_box(self.origin.map(|v| v - 1.0), self.origin.map(|v| v + 17.0))
    }
}

impl Drop for Mesh {
    fn drop(&mut self) {
        unsafe { dealloc(self.ptr.cast(), Mesh::layout(self.count)) };
    }
}

/// Quads one indexed draw covers; longer meshes are drawn in parts.
const MAX_QUADS: usize = 1 << 16;

pub struct TerrainPipeline {
    indices: *mut u32,
    shaders: gfd::Shaders,
    fetch: Box<FetchShader>,
    view_proj: u32,
    chunk: u32,
    eye: u32,
    fog: u32,
    sky_light: u32,
    ambient: u32,
    moving: u32,
    fog_color: u32,
    cutout: u32,
    sampler: u32,
}

impl TerrainPipeline {
    pub fn new() -> TerrainPipeline {
        let shaders = gfd::load(include_bytes!("terrain.gsh"));
        let xyzw = ComponentSelection::new(Component::X, Component::Y, Component::Z, Component::W);
        let attribs = [
            AttribStream {
                location: gfd::attrib_location(shaders.vertex, "aPos"),
                buffer: 0,
                offset: 0,
                format: AttribFormat::TYPE_16_16_16_16,
                index_type: AttribIndexType::VERTEX,
                alu_divisor: 0,
                mask: xyzw,
                // Big-endian u16s; said outright (Cemu doesn't derive it from DEFAULT).
                endian_swap: EndianSwapMode::SWAP_8_IN_16,
            },
            AttribStream {
                location: gfd::attrib_location(shaders.vertex, "aTex"),
                buffer: 0,
                offset: 8,
                format: AttribFormat::TYPE_8_8_8_8,
                index_type: AttribIndexType::VERTEX,
                alu_divisor: 0,
                mask: xyzw,
                endian_swap: EndianSwapMode::NONE,
            },
            AttribStream {
                location: gfd::attrib_location(shaders.vertex, "aColor"),
                buffer: 0,
                offset: 12,
                format: AttribFormat::TYPE_8_8_8_8,
                index_type: AttribIndexType::VERTEX,
                alu_divisor: 0,
                mask: xyzw,
                endian_swap: EndianSwapMode::NONE,
            },
        ];
        let mut fetch: Box<FetchShader> = Box::new(unsafe { core::mem::zeroed() });
        unsafe {
            let size = shader::calc_fetch_shader_size_ex(attribs.len() as u32, FetchShaderType::NONE, TessellationMode::Discrete);
            let program = alloc(Layout::from_size_align(size as usize, SHADER_PROGRAM_ALIGNMENT as usize).unwrap());
            shader::init_fetch_shader_ex(&mut *fetch, program.cast(), attribs.len() as u32, attribs.as_ptr(), FetchShaderType::NONE, TessellationMode::Discrete);
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_SHADER, program.cast(), size);
        }
        let size = MAX_QUADS * 6 * 4;
        let indices = unsafe { alloc(Layout::from_size_align(size, INDEX_BUFFER_ALIGNMENT as usize).unwrap()) }.cast::<u32>();
        assert!(!indices.is_null(), "out of memory for the index buffer");
        for q in 0..MAX_QUADS {
            let v = (q * 4) as u32;
            for (k, i) in [v, v + 1, v + 2, v, v + 2, v + 3].into_iter().enumerate() {
                unsafe { indices.add(q * 6 + k).write(i) };
            }
        }
        unsafe { cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_ATTRIBUTE_BUFFER, indices.cast(), size as u32) };
        TerrainPipeline {
            indices,
            view_proj: gfd::vertex_uniform(shaders.vertex, "uViewProj"),
            chunk: gfd::vertex_uniform(shaders.vertex, "uChunk"),
            eye: gfd::vertex_uniform(shaders.vertex, "uEye"),
            fog: gfd::vertex_uniform(shaders.vertex, "uFog"),
            sky_light: gfd::vertex_uniform(shaders.vertex, "uSkyLight"),
            ambient: gfd::vertex_uniform(shaders.vertex, "uAmbient"),
            moving: gfd::vertex_uniform(shaders.vertex, "uMoving"),
            fog_color: gfd::pixel_uniform(shaders.pixel, "uFogColor"),
            cutout: gfd::pixel_uniform(shaders.pixel, "uCutout"),
            sampler: gfd::pixel_sampler(shaders.pixel, "uBlocks"),
            shaders,
            fetch,
        }
    }

    /// Binds the shaders, textures and per-frame uniforms for the opaque pass; then
    /// [`TerrainPipeline::draw`] each mesh, [`TerrainPipeline::begin_translucent`], and
    /// [`TerrainPipeline::draw_translucent`] the meshes far to near.
    pub fn begin(&self, frame: &Frame, textures: &BlockTextures) {
        let air = &frame.air;
        let eye = [air.eye[0], air.eye[1], air.eye[2], 1.0];
        let fog_color = [air.fog_color[0], air.fog_color[1], air.fog_color[2], 1.0];
        let view_proj = &frame.view_proj;
        unsafe {
            shader::set_fetch_shader(&*self.fetch);
            shader::set_vertex_shader(&*self.shaders.vertex);
            shader::set_pixel_shader(&*self.shaders.pixel);
            // The values WUT's GX2SetShaderMode passes.
            shader::set_shader_mode_ex(ShaderMode::UNIFORM_REGISTER, 48, 64, 0, 0, 200, 192);
            shader::set_vertex_uniform_reg(self.view_proj, 16, view_proj.0.as_ptr().cast());
            shader::set_vertex_uniform_reg(self.eye, 4, eye.as_ptr().cast());
            shader::set_vertex_uniform_reg(self.fog, 4, air.fog.as_ptr().cast());
            shader::set_vertex_uniform_reg(self.sky_light, 4, air.sky_light.as_ptr().cast());
            shader::set_vertex_uniform_reg(self.ambient, 4, air.ambient.as_ptr().cast());
            shader::set_vertex_uniform_reg(self.moving, MOVING as u32, frame.moving.as_ptr().cast());
            shader::set_pixel_uniform_reg(self.fog_color, 4, fog_color.as_ptr().cast());
            shader::set_pixel_uniform_reg(self.cutout, 4, [0.5f32, 0.0, 0.0, 0.0].as_ptr().cast());
            registers::set_depth_only_control(true as _, true as _, CompareFunction::LEQUAL);
            registers::set_cull_only_control(FrontFace::CCW, false as _, true as _);
            registers::set_color_control(LogicOp::COPY, 0, false as _, true as _);
        }
        textures.bind(self.sampler);
    }

    /// Alpha blending on, depth writes off: translucent quads after every opaque one.
    pub fn begin_translucent(&self) {
        unsafe {
            shader::set_pixel_uniform_reg(self.cutout, 4, [0.01f32, 0.0, 0.0, 0.0].as_ptr().cast());
            registers::set_depth_only_control(true as _, false as _, CompareFunction::LEQUAL);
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
            registers::set_color_control(LogicOp::COPY, 1, false as _, true as _);
        }
    }

    pub fn draw_translucent(&self, mesh: &Mesh) {
        self.draw_range(mesh, mesh.opaque, mesh.count);
    }

    /// Draws a mesh's opaque quads, but not those that face away from the eye; returns how many
    /// vertices that was.
    pub fn draw(&self, mesh: &Mesh, eye: [f32; 3]) -> usize {
        let (above, below) = (|a: usize| eye[a] > mesh.origin[a], |a: usize| eye[a] < mesh.origin[a] + 16.0);
        let seen = [above(1), below(1), above(0), below(0), above(2), below(2), true];
        let (mut start, mut end, mut drawn) = (0, 0, 0);
        for (d, &to) in ORDER.into_iter().zip(&mesh.ends) {
            if seen[d] {
                end = to as usize;
            } else {
                self.draw_range(mesh, start, end);
                drawn += end - start;
                (start, end) = (to as usize, to as usize);
            }
        }
        self.draw_range(mesh, start, end);
        drawn + end - start
    }

    /// Vertices `start..end` of a mesh (whole quads).
    fn draw_range(&self, mesh: &Mesh, start: usize, end: usize) {
        if end <= start {
            return;
        }
        let chunk = [mesh.origin[0], mesh.origin[1], mesh.origin[2], 0.0];
        unsafe {
            shader::set_vertex_uniform_reg(self.chunk, 4, chunk.as_ptr().cast());
            draw::set_attrib_buffer(0, (mesh.count * size_of::<Vertex>()) as u32, size_of::<Vertex>() as u32, mesh.ptr.cast());
            let (first_quad, quads) = (start / 4, (end - start) / 4);
            for first in (0..quads).step_by(MAX_QUADS) {
                let n = (quads - first).min(MAX_QUADS);
                draw::draw_indexed_ex(
                    PrimitiveMode::Triangles,
                    (n * 6) as u32,
                    IndexType::U32,
                    self.indices.cast(),
                    ((first_quad + first) * 4) as u32,
                    1,
                );
            }
        }
    }
}
