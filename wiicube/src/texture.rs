//! The block textures as one GX2 2D texture array: a layer per texture, every mip level.
//!
//! Textures are kept as the GPU likes them: in tiles of 8 × 8 texels that lie together
//! (TILED_1D_THIN1), which it reads much better than rows. The CPU puts the texels in their places.
//! Level 0 is at `image`, level 1 at `mipmaps`, level n ≥ 2 at `mipmaps + mip_level_offset[n - 1]`;
//! each level holds all its slices, a slice every `GX2GetSurfaceMipSliceSize` bytes.

use std::alloc::{Layout, alloc_zeroed};

use cafe_sys::gx2::enums::*;
use cafe_sys::gx2::sampler::{self, Sampler};
use cafe_sys::gx2::shader::{Component, ComponentSelection};
use cafe_sys::gx2::surface::{self, SurfaceUsage};
use cafe_sys::gx2::texture::{self, Texture};

use crate::pack::Pack;

/// Texels are 4 bytes, a tile 256.
const TILE: usize = 8;
const TILE_BYTES: usize = TILE * TILE * 4;

/// Where a texel is in its tile: the lowest bits of x and y, in the order x x y x y y
/// (AddrLib's computePixelIndexWithinMicroTile for 32 bits a texel).
const PLACES: [u8; TILE * TILE] = {
    let mut out = [0; TILE * TILE];
    let mut i = 0;
    while i < out.len() {
        let (x, y) = (i % TILE, i / TILE);
        out[i] = (x & 1 | (x >> 1 & 1) << 1 | (y & 1) << 2 | (x >> 2 & 1) << 3 | (y >> 1 & 1) << 4 | (y >> 2 & 1) << 5) as u8;
        i += 1;
    }
    out
};

/// Puts `w` texels a row at `x`, `y` of a tiled surface `pitch` texels wide.
///
/// # Safety
/// They must all be inside the surface at `to`.
unsafe fn put_tiled(to: *mut u8, pitch: usize, (x, y): (usize, usize), w: usize, pixels: &[u8]) {
    let across = pitch / TILE;
    for (j, row) in pixels.chunks_exact(w * 4).enumerate() {
        let y = y + j;
        let line = unsafe { to.add(y / TILE * across * TILE_BYTES) }.cast::<[u8; 4]>();
        let places = &PLACES[y % TILE * TILE..][..TILE];
        for (i, p) in row.chunks_exact(4).enumerate() {
            let x = x + i;
            unsafe { line.add(x / TILE * TILE * TILE + places[x % TILE] as usize).write([p[0], p[1], p[2], p[3]]) };
        }
    }
}

pub struct BlockTextures {
    texture: Box<Texture>,
    sampler: Sampler,
}

fn leak(size: u32, align: u32) -> *mut core::ffi::c_void {
    let ptr = unsafe { alloc_zeroed(Layout::from_size_align(size.max(1) as usize, align.max(1) as usize).unwrap()) };
    assert!(!ptr.is_null(), "out of memory for block textures ({size} bytes)");
    ptr.cast()
}

impl BlockTextures {
    pub fn new(pack: &Pack) -> BlockTextures {
        let mut t: Box<Texture> = Box::new(unsafe { core::mem::zeroed() });
        let s = &mut t.surface;
        s.dim = SurfaceDim::TEXTURE_2D_ARRAY;
        s.width = pack.size;
        s.height = pack.size;
        s.depth = pack.layers;
        s.mip_levels = pack.mips;
        s.format = SurfaceFormat::UNORM_R8_G8_B8_A8;
        s.aa = AaMode::MODE1X;
        s.usage = SurfaceUsage { use_: SurfaceUse::TEXTURE };
        s.tile_mode = TileMode::TILED_1D_THIN1;
        t.view_first_mip = 0;
        t.view_num_mips = pack.mips;
        t.view_first_slice = 0;
        t.view_num_slices = pack.layers;
        t.comp_map = ComponentSelection::new(Component::X, Component::Y, Component::Z, Component::W);
        unsafe {
            surface::calc_size_and_alignment(&mut t.surface);
            texture::init_texture_regs(&mut *t);
        }
        let s = &mut t.surface;
        s.image = leak(s.image_size, s.alignment);
        if pack.mips > 1 {
            s.mipmaps = leak(s.mipmap_size, s.alignment);
        }

        let mut src = 0usize;
        for level in 0..pack.mips {
            let n = (pack.size >> level).max(1) as usize;
            let base = match level {
                0 => s.image.cast::<u8>(),
                1 => s.mipmaps.cast::<u8>(),
                _ => unsafe { s.mipmaps.cast::<u8>().add(s.mip_level_offset[level as usize - 1] as usize) },
            };
            // The smallest levels take a whole tile. GX2 knows, and is trusted if it answers
            // something that fits (Cemu may not implement these queries).
            let mut pitch = unsafe { surface::get_mip_pitch(&*s, level) } as usize;
            let mut slice = unsafe { surface::get_mip_slice_size(&*s, level) } as usize;
            let whole = n.next_multiple_of(TILE);
            if pitch < whole || pitch % TILE != 0 || slice < pitch * whole * 4 {
                (pitch, slice) = (whole, whole * whole * 4);
            }
            for layer in 0..pack.layers as usize {
                unsafe { put_tiled(base.add(layer * slice), pitch, (0, 0), n, &pack.pixels[src + layer * n * n * 4..][..n * n * 4]) };
            }
            src += n * n * 4 * pack.layers as usize;
        }
        unsafe {
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_TEXTURE, s.image, s.image_size);
            if !s.mipmaps.is_null() {
                cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_TEXTURE, s.mipmaps, s.mipmap_size);
            }
        }

        // Nearest texels and mip levels, like Minecraft; layers are never blended.
        let mut sampler = Sampler::default();
        unsafe {
            sampler::init_sampler(&mut sampler, TexClampMode::Wrap, TexXYFilterMode::Point);
            sampler::init_sampler_xy_filter(&mut sampler, TexXYFilterMode::Point, TexXYFilterMode::Point, TexAnisoRatio::None);
            sampler::init_sampler_zm_filter(&mut sampler, TexZFilterMode::Point, TexMipFilterMode::Point);
        }
        crate::say!(
            "block textures: {} layers, {} KiB",
            pack.layers,
            (t.surface.image_size + t.surface.mipmap_size) / 1024
        );
        BlockTextures { texture: t, sampler }
    }

    pub fn bind(&self, unit: u32) {
        unsafe {
            texture::set_pixel_texture(&*self.texture, unit);
            sampler::set_pixel_sampler(&self.sampler, unit);
        }
    }
}

/// An image (the interface's, the entities') as a plain 2D texture: no mip levels, nearest texels.
pub struct ImageTexture {
    texture: Box<Texture>,
    sampler: Sampler,
    pub size: (u32, u32),
}

impl ImageTexture {
    pub fn new(width: u32, height: u32, pixels: &[u8], repeats: bool) -> ImageTexture {
        let mut t: Box<Texture> = Box::new(unsafe { core::mem::zeroed() });
        let s = &mut t.surface;
        s.dim = SurfaceDim::TEXTURE_2D;
        s.width = width;
        s.height = height;
        s.depth = 1;
        s.mip_levels = 1;
        s.format = SurfaceFormat::UNORM_R8_G8_B8_A8;
        s.aa = AaMode::MODE1X;
        s.usage = SurfaceUsage { use_: SurfaceUse::TEXTURE };
        s.tile_mode = TileMode::TILED_1D_THIN1;
        t.view_num_mips = 1;
        t.view_num_slices = 1;
        t.comp_map = ComponentSelection::new(Component::X, Component::Y, Component::Z, Component::W);
        unsafe {
            surface::calc_size_and_alignment(&mut t.surface);
            texture::init_texture_regs(&mut *t);
        }
        let s = &mut t.surface;
        s.image = leak(s.image_size, s.alignment);
        unsafe { put_tiled(s.image.cast(), s.pitch.max(width).next_multiple_of(8) as usize, (0, 0), width as usize, pixels) };
        let mut sampler = Sampler::default();
        unsafe {
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU_TEXTURE, s.image, s.image_size);
            sampler::init_sampler(&mut sampler, if repeats { TexClampMode::Wrap } else { TexClampMode::Clamp }, TexXYFilterMode::Point);
        }
        ImageTexture { texture: t, sampler, size: (width, height) }
    }

    /// Its texels run into each other.
    pub fn soften(&mut self) {
        unsafe { sampler::init_sampler(&mut self.sampler, TexClampMode::Wrap, TexXYFilterMode::Linear) };
    }

    /// Writes pixels into it, `w` wide.
    pub fn put(&self, x: u32, y: u32, w: u32, pixels: &[u8]) {
        let s = &self.texture.surface;
        let (x, y, w) = (x as usize, y as usize, w as usize);
        let h = pixels.len() / 4 / w;
        assert!(x + w <= s.width as usize && y + h <= s.height as usize);
        let pitch = s.pitch.max(s.width).next_multiple_of(8) as usize;
        unsafe {
            put_tiled(s.image.cast(), pitch, (x, y), w, pixels);
            // Only what changed out of the cache: the whole image is tens of megabytes.
            for row in y / TILE..(y + h).div_ceil(TILE) {
                let from = s.image.cast::<u8>().add((row * (pitch / TILE) + x / TILE) * TILE_BYTES);
                cafe_sys::coreinit::cache::dc_flush_range(from.cast(), ((w.div_ceil(TILE) + 1) * TILE_BYTES) as u32);
            }
            cafe_sys::gx2::mem::invalidate(InvalidateMode::TEXTURE, s.image, s.image_size);
        }
    }

    pub fn bind(&self, unit: u32) {
        unsafe {
            texture::set_pixel_texture(&*self.texture, unit);
            sampler::set_pixel_sampler(&self.sampler, unit);
        }
    }
}
