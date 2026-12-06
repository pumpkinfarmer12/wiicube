//! Lines in the world: the outline of the block the crosshair is on. Vertices are built every frame
//! into one of three buffers in turn, so the GPU never reads a buffer the CPU is rewriting.

use std::alloc::{Layout, alloc};

use cafe_sys::gx2::draw;
use cafe_sys::gx2::enums::*;
use cafe_sys::gx2::registers;
use cafe_sys::gx2::shader::{self, AttribStream, Component, ComponentSelection, FetchShader};

use crate::gfd;
use crate::math::Mat4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub color: [u8; 4],
}

const CAPACITY: usize = 4096;
const BUFFERS: usize = 3;

pub struct Hud {
    shaders: gfd::Shaders,
    fetch: Box<FetchShader>,
    view_proj: u32,
    buffers: [*mut Vertex; BUFFERS],
    current: usize,
    used: usize,
}

/// What to draw in the world this frame.
#[derive(Default)]
pub struct Shapes {
    pub world_lines: Vec<Vertex>,
}

impl Shapes {
    /// The twelve edges of a box, grown a little so they don't fight the block's faces.
    pub fn box_outline(&mut self, lo: [f64; 3], hi: [f64; 3], color: [u8; 4]) {
        let g = 0.002;
        let (a, b) = (lo.map(|v| (v - g) as f32), hi.map(|v| (v + g) as f32));
        let c = |x: bool, y: bool, z: bool| [if x { b[0] } else { a[0] }, if y { b[1] } else { a[1] }, if z { b[2] } else { a[2] }];
        for (p, q) in [
            ((0, 0, 0), (1, 0, 0)), ((0, 1, 0), (1, 1, 0)), ((0, 0, 1), (1, 0, 1)), ((0, 1, 1), (1, 1, 1)),
            ((0, 0, 0), (0, 1, 0)), ((1, 0, 0), (1, 1, 0)), ((0, 0, 1), (0, 1, 1)), ((1, 0, 1), (1, 1, 1)),
            ((0, 0, 0), (0, 0, 1)), ((1, 0, 0), (1, 0, 1)), ((0, 1, 0), (0, 1, 1)), ((1, 1, 0), (1, 1, 1)),
        ] {
            for (x, y, z) in [p, q] {
                self.world_lines.push(Vertex { pos: c(x == 1, y == 1, z == 1), color });
            }
        }
    }
}

impl Hud {
    pub fn new() -> Hud {
        let shaders = gfd::load(include_bytes!("hud.gsh"));
        let xyz1 = ComponentSelection::new(Component::X, Component::Y, Component::Z, Component::One);
        let xyzw = ComponentSelection::new(Component::X, Component::Y, Component::Z, Component::W);
        let attribs = [
            AttribStream {
                location: gfd::attrib_location(shaders.vertex, "aPos"),
                buffer: 0,
                offset: 0,
                // Float formats need the SCALED flag (see the terrain pipeline).
                format: AttribFormat(AttribFormat::TYPE_32_32_32_FLOAT.0 | AttribFormat::FLAG_SCALED.0),
                index_type: AttribIndexType::VERTEX,
                alu_divisor: 0,
                mask: xyz1,
                endian_swap: EndianSwapMode::DEFAULT,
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
        let layout = Layout::from_size_align(CAPACITY * size_of::<Vertex>(), VERTEX_BUFFER_ALIGNMENT as usize).unwrap();
        let buffers = std::array::from_fn(|_| {
            let p = unsafe { alloc(layout) }.cast::<Vertex>();
            assert!(!p.is_null(), "out of memory for the HUD");
            p
        });
        Hud { view_proj: gfd::vertex_uniform(shaders.vertex, "uViewProj"), shaders, fetch, buffers, current: 0, used: 0 }
    }

    /// Moves on to the next buffer; call once a frame before drawing.
    pub fn next_frame(&mut self) {
        self.current = (self.current + 1) % BUFFERS;
        self.used = 0;
    }

    fn bind(&self, view_proj: &Mat4) {
        unsafe {
            shader::set_fetch_shader(&*self.fetch);
            shader::set_vertex_shader(&*self.shaders.vertex);
            shader::set_pixel_shader(&*self.shaders.pixel);
            shader::set_shader_mode_ex(ShaderMode::UNIFORM_REGISTER, 48, 64, 0, 0, 200, 192);
            shader::set_vertex_uniform_reg(self.view_proj, 16, view_proj.0.as_ptr().cast());
            registers::set_cull_only_control(FrontFace::CCW, false as _, false as _);
        }
    }

    /// Copies vertices into this frame's buffer and draws them.
    fn draw(&mut self, mode: PrimitiveMode, vertices: &[Vertex]) {
        let n = vertices.len().min(CAPACITY - self.used);
        if n == 0 {
            return;
        }
        unsafe {
            let at = self.buffers[self.current].add(self.used);
            at.copy_from_nonoverlapping(vertices.as_ptr(), n);
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_ATTRIBUTE_BUFFER, at.cast(), (n * size_of::<Vertex>()) as u32);
            draw::set_attrib_buffer(0, (n * size_of::<Vertex>()) as u32, size_of::<Vertex>() as u32, at.cast());
            draw::draw_ex(mode, n as u32, 0, 1);
        }
        self.used += n;
    }

    /// The lines, depth-tested against the world, not written.
    pub fn render(&mut self, shapes: &Shapes, view_proj: &Mat4) {
        unsafe {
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
            registers::set_line_width(2.0);
            registers::set_depth_only_control(true as _, false as _, CompareFunction::LEQUAL);
        }
        self.bind(view_proj);
        self.draw(PrimitiveMode::Lines, &shapes.world_lines);
    }
}
