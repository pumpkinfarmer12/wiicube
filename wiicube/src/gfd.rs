//! Loads GX2 shaders from a GFD (`.gsh`) file, as CafeGLSL's `glslcompiler` writes them.
//!
//! A GFD file is a `Gfx2` header followed by `BLK{` blocks. A shader-header block holds the
//! `GX2VertexShader`/`GX2PixelShader` struct, its arrays and strings, and ends with a `}BLK`
//! relocation record listing which words are pointers. Those words hold offsets from the block's
//! start, tagged 0xD06xxxxx (data) or 0xCA7xxxxx (text). The next block is the shader program,
//! which the GPU reads, so it goes into 256-byte aligned memory and is flushed from the CPU cache.

use std::alloc::{Layout, alloc_zeroed};
use std::ffi::CStr;

use cafe_sys::gx2::enums::InvalidateMode;
use cafe_sys::gx2::shader::{PixelShader, VertexShader};

const BLOCK_VERTEX_HEADER: u32 = 0x03;
const BLOCK_VERTEX_PROGRAM: u32 = 0x05;
const BLOCK_PIXEL_HEADER: u32 = 0x06;
const BLOCK_PIXEL_PROGRAM: u32 = 0x07;
const BLOCK_END: u32 = 0x01;

const TAG_MASK: u32 = 0xFFF0_0000;
const TAG_DATA: u32 = 0xD060_0000;
const TAG_TEXT: u32 = 0xCA70_0000;
const RELOCATION_SIZE: usize = 0x28;

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

/// The first vertex and pixel shader in a `.gsh` file. They live for the rest of the program.
pub struct Shaders {
    pub vertex: &'static mut VertexShader,
    pub pixel: &'static mut PixelShader,
}

/// Copies `bytes` into memory aligned to `align` that is never freed.
fn leak_aligned(bytes: &[u8], align: usize) -> *mut u8 {
    let layout = Layout::from_size_align(bytes.len().max(1), align).unwrap();
    let ptr = unsafe { alloc_zeroed(layout) };
    assert!(!ptr.is_null(), "out of memory loading a shader");
    unsafe { ptr.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    ptr
}

/// A header block's struct and data, with its pointers made absolute.
fn relocated(data: &[u8]) -> *mut u8 {
    let base = leak_aligned(data, 64);
    let reloc = &data[data.len() - RELOCATION_SIZE..];
    assert_eq!(&reloc[..4], b"}BLK", "GFD block without a relocation record");
    let count = be32(reloc, 0x20) as usize;
    let table = (be32(reloc, 0x24) & !TAG_MASK) as usize;
    for i in 0..count {
        let entry = be32(data, table + i * 4);
        if entry == 0 {
            continue;
        }
        let at = (entry & !TAG_MASK) as usize;
        let value = be32(data, at);
        if matches!(value & TAG_MASK, TAG_DATA | TAG_TEXT) {
            let absolute = (base as usize + (value & !TAG_MASK) as usize) as u32;
            unsafe { base.add(at).cast::<u32>().write_unaligned(absolute) };
        }
    }
    base
}

/// The shader program in GPU-readable memory.
fn program(data: &[u8]) -> *mut core::ffi::c_void {
    let ptr = leak_aligned(data, cafe_sys::gx2::enums::SHADER_PROGRAM_ALIGNMENT as usize);
    unsafe { cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_SHADER, ptr.cast(), data.len() as u32) };
    ptr.cast()
}

pub fn load(file: &[u8]) -> Shaders {
    assert_eq!(&file[..4], b"Gfx2", "not a GFD file");
    let mut at = be32(file, 4) as usize;
    let (mut vertex, mut pixel): (*mut VertexShader, *mut PixelShader) =
        (core::ptr::null_mut(), core::ptr::null_mut());
    while at + 0x20 <= file.len() {
        assert_eq!(&file[at..at + 4], b"BLK{", "bad GFD block at {at:#x}");
        let header = be32(file, at + 4) as usize;
        let kind = be32(file, at + 0x10);
        let len = be32(file, at + 0x14) as usize;
        let data = &file[at + header..at + header + len];
        match kind {
            BLOCK_VERTEX_HEADER if vertex.is_null() => vertex = relocated(data).cast(),
            BLOCK_PIXEL_HEADER if pixel.is_null() => pixel = relocated(data).cast(),
            BLOCK_VERTEX_PROGRAM if !vertex.is_null() => unsafe {
                if (*vertex).program.is_null() {
                    (*vertex).program = program(data);
                    (*vertex).size = len as u32;
                }
            },
            BLOCK_PIXEL_PROGRAM if !pixel.is_null() => unsafe {
                if (*pixel).program.is_null() {
                    (*pixel).program = program(data);
                    (*pixel).size = len as u32;
                }
            },
            BLOCK_END => break,
            _ => {}
        }
        at += header + len;
    }
    assert!(!vertex.is_null() && !pixel.is_null(), "GFD file without a vertex and a pixel shader");
    unsafe { Shaders { vertex: &mut *vertex, pixel: &mut *pixel } }
}

fn name_is(name: *const core::ffi::c_char, wanted: &str) -> bool {
    !name.is_null() && unsafe { CStr::from_ptr(name) }.to_bytes() == wanted.as_bytes()
}

/// The register offset of a vertex shader uniform, by name.
pub fn vertex_uniform(shader: &VertexShader, name: &str) -> u32 {
    (0..shader.uniform_var_count as usize)
        .map(|i| unsafe { &*shader.uniform_vars.add(i) })
        .find(|v| name_is(v.name, name))
        .unwrap_or_else(|| panic!("vertex shader has no uniform {name}"))
        .offset
}

/// The register offset of a pixel shader uniform, by name.
pub fn pixel_uniform(shader: &PixelShader, name: &str) -> u32 {
    (0..shader.uniform_var_count as usize)
        .map(|i| unsafe { &*shader.uniform_vars.add(i) })
        .find(|v| name_is(v.name, name))
        .unwrap_or_else(|| panic!("pixel shader has no uniform {name}"))
        .offset
}

/// The location of a vertex shader input, by name.
pub fn attrib_location(shader: &VertexShader, name: &str) -> u32 {
    (0..shader.attrib_var_count as usize)
        .map(|i| unsafe { &*shader.attrib_vars.add(i) })
        .find(|v| name_is(v.name, name))
        .unwrap_or_else(|| panic!("vertex shader has no input {name}"))
        .location
}

/// The texture unit of a pixel shader sampler, by name.
pub fn pixel_sampler(shader: &PixelShader, name: &str) -> u32 {
    (0..shader.sampler_var_count as usize)
        .map(|i| unsafe { &*shader.sampler_vars.add(i) })
        .find(|v| name_is(v.name, name))
        .unwrap_or_else(|| panic!("pixel shader has no sampler {name}"))
        .location
}
