//! GX2 setup for the TV and the GamePad (DRC), following the official toolchain's WHBGfx.
//!
//! What lives across HOME-menu trips (command buffer pool, context states, shaders) is in the
//! normal heap (MEM2). Color and depth buffers go in MEM1 and the scan buffers in the foreground
//! bucket; both belong to the app only while it is in the foreground, so they are made in
//! [`Gfx::acquire`] and dropped in [`Gfx::release`]. Both come from the system's own frame heaps and
//! are rolled back by state tag, as WHBGfx and SDL do: whatever else is in them stays where it is.

use std::alloc::{Layout, alloc_zeroed};
use std::ptr;

use cafe_sys::coreinit::foreground;

use cafe_sys::coreinit::mem::{self, BaseHeapType, HeapHandle, frm_heap};
use cafe_sys::gx2::context::{self, ContextState};
use cafe_sys::gx2::enums::*;
use cafe_sys::gx2::surface::{self, ColorBuffer, DepthBuffer, SurfaceUsage};
use cafe_sys::gx2::{clear, display, event, registers, state, swap};

pub const TV_WIDTH: u32 = 1280;
pub const TV_HEIGHT: u32 = 720;
pub const DRC_WIDTH: u32 = 854;
pub const DRC_HEIGHT: u32 = 480;

const COLOR_FORMAT: SurfaceFormat = SurfaceFormat::UNORM_R8_G8_B8_A8;
const DEPTH_FORMAT: SurfaceFormat = SurfaceFormat::FLOAT_R32;
const HEAP_TAG: u32 = 0x4852_5A55; // "HRZU"

/// One screen: its color and depth buffer and the context state that draws into them.
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub color: Box<ColorBuffer>,
    pub depth: Box<DepthBuffer>,
    state: *mut ContextState,
}

pub struct Gfx {
    pub tv: Screen,
    pub drc: Screen,
    mem1: HeapHandle,
    /// The foreground bucket's heap: the scan buffers.
    bucket: HeapHandle,
    /// Where they went is in the log.
    told: bool,
}

fn leak_zeroed(size: usize, align: usize) -> *mut u8 {
    let ptr = unsafe { alloc_zeroed(Layout::from_size_align(size, align).unwrap()) };
    assert!(!ptr.is_null(), "out of memory in GX2 setup");
    ptr
}

fn heap_alloc(heap: HeapHandle, size: u32, align: u32) -> *mut core::ffi::c_void {
    let ptr = unsafe { frm_heap::alloc_ex(heap, size, align as i32) };
    assert!(!ptr.is_null(), "out of foreground memory ({size} bytes)");
    ptr
}

fn color_buffer(width: u32, height: u32, tv: bool) -> Box<ColorBuffer> {
    let mut cb: Box<ColorBuffer> = Box::new(unsafe { core::mem::zeroed() });
    let s = &mut cb.surface;
    s.dim = SurfaceDim::TEXTURE_2D;
    s.width = width;
    s.height = height;
    s.depth = 1;
    s.mip_levels = 1;
    s.format = COLOR_FORMAT;
    s.aa = AaMode::MODE1X;
    let use_ = if tv { SurfaceUse::TEXTURE_COLOR_BUFFER_TV } else { SurfaceUse(SurfaceUse::TEXTURE.0 | SurfaceUse::COLOR_BUFFER.0) };
    s.usage = SurfaceUsage { use_ };
    s.tile_mode = TileMode::DEFAULT;
    cb.view_num_slices = 1;
    unsafe {
        surface::calc_size_and_alignment(&mut cb.surface);
        surface::init_color_buffer_regs(&mut *cb);
    }
    cb
}

fn depth_buffer(width: u32, height: u32) -> Box<DepthBuffer> {
    let mut db: Box<DepthBuffer> = Box::new(unsafe { core::mem::zeroed() });
    let s = &mut db.surface;
    s.dim = SurfaceDim::TEXTURE_2D;
    s.width = width;
    s.height = height;
    s.depth = 1;
    s.mip_levels = 1;
    s.format = DEPTH_FORMAT;
    s.aa = AaMode::MODE1X;
    s.usage = SurfaceUsage { use_: SurfaceUse(SurfaceUse::TEXTURE.0 | SurfaceUse::DEPTH_BUFFER.0) };
    s.tile_mode = TileMode::DEFAULT;
    db.view_num_slices = 1;
    db.depth_clear = 1.0;
    unsafe {
        surface::calc_size_and_alignment(&mut db.surface);
        surface::init_depth_buffer_regs(&mut *db);
    }
    db
}

impl Screen {
    fn new(width: u32, height: u32, tv: bool) -> Screen {
        let state = leak_zeroed(size_of::<ContextState>(), CONTEXT_STATE_ALIGNMENT as usize).cast();
        Screen { width, height, color: color_buffer(width, height, tv), depth: depth_buffer(width, height), state }
    }

    /// Puts the buffers in MEM1 and records the context state that draws into them.
    fn acquire(&mut self, mem1: HeapHandle) {
        unsafe {
            let c = &mut self.color.surface;
            c.image = heap_alloc(mem1, c.image_size, c.alignment);
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU, c.image, c.image_size);
            let d = &mut self.depth.surface;
            d.image = heap_alloc(mem1, d.image_size, d.alignment);
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU, d.image, d.image_size);

            context::setup_context_state_ex(self.state, false as _);
            context::set_context_state(self.state);
            surface::set_color_buffer(&*self.color, RenderTarget::TARGET_0);
            surface::set_depth_buffer(&*self.depth);
            registers::set_viewport(0.0, 0.0, self.width as f32, self.height as f32, 0.0, 1.0);
            registers::set_scissor(0, 0, self.width, self.height);
        }
    }

    /// Starts drawing into this screen: cleared to `sky`, depth cleared.
    pub fn begin(&mut self, sky: [f32; 3]) {
        unsafe {
            context::set_context_state(self.state);
            clear::clear_color(&mut *self.color, sky[0], sky[1], sky[2], 1.0);
            clear::clear_depth_stencil_ex(&mut *self.depth, 1.0, 0, ClearFlags::BOTH);
            // Clears change state; draw with this screen's again.
            context::set_context_state(self.state);
        }
    }

    /// Forgets how far everything is, for what is drawn over the world (the hand).
    pub fn clear_depth(&mut self) {
        unsafe {
            clear::clear_depth_stencil_ex(&mut *self.depth, 1.0, 0, ClearFlags::DEPTH);
            context::set_context_state(self.state);
        }
    }

    pub fn present(&self, target: ScanTarget) {
        unsafe { swap::copy_color_buffer_to_scan_buffer(&*self.color, target) };
    }
}

impl Gfx {
    /// GX2 itself, once per run. The screens get their memory in [`Gfx::acquire`].
    pub fn init() -> Gfx {
        let pool_size = COMMAND_BUFFER_SIZE;
        let pool = leak_zeroed(pool_size as usize, COMMAND_BUFFER_ALIGNMENT as usize);
        // GX2_INIT_CMD_BUF_BASE, _SIZE, _ARGC, _ARGV, _END
        let mut attrs: [u32; 9] = [1, pool as u32, 2, pool_size, 7, 0, 8, 0, 0];
        unsafe { state::init(attrs.as_mut_ptr()) };
        Gfx {
            tv: Screen::new(TV_WIDTH, TV_HEIGHT, true),
            drc: Screen::new(DRC_WIDTH, DRC_HEIGHT, false),
            mem1: unsafe { mem::get_base_heap_handle(BaseHeapType::MEM1) },
            bucket: unsafe { mem::get_base_heap_handle(BaseHeapType::FG) },
            told: false,
        }
    }

    /// The app has the foreground: scan buffers, color and depth buffers, context states.
    pub fn acquire(&mut self) {
        unsafe {
            // The bucket's own heap, as WHB and SDL use it; Cemu's doesn't give out enough, and there the
            // buffers are placed in the free area by hand.
            let (mut base, mut size) = (ptr::null_mut(), 0u32);
            foreground::get_bucket_free_area(&mut base, &mut size);
            let heap = !self.bucket.0.is_null() && frm_heap::get_allocatable_size_ex(self.bucket, SCAN_BUFFER_ALIGNMENT as i32) >= 12 << 20;
            if heap {
                frm_heap::record_state(self.bucket, HEAP_TAG);
            }
            if !self.told {
                self.told = true;
                crate::say!("scan buffers in the {}", if heap { "foreground heap" } else { "bucket's free area" });
            }
            let (bucket, mut at, end) = (self.bucket, base as u32, base as u32 + size);
            let mut place = |size: u32| {
                if heap {
                    return heap_alloc(bucket, size, SCAN_BUFFER_ALIGNMENT);
                }
                let p = at.next_multiple_of(SCAN_BUFFER_ALIGNMENT);
                at = p + size;
                assert!(at <= end, "out of foreground memory ({size} bytes)");
                p as *mut core::ffi::c_void
            };
            frm_heap::record_state(self.mem1, HEAP_TAG);

            let (mut tv_size, mut drc_size, mut scale) = (0u32, 0u32, false as _);
            display::calc_tv_size(TvRenderMode::Wide720p, COLOR_FORMAT, BufferingMode::Double, &mut tv_size, &mut scale);
            let tv_scan = place(tv_size);
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU, tv_scan, tv_size);
            display::set_tv_buffer(tv_scan, tv_size, TvRenderMode::Wide720p, COLOR_FORMAT, BufferingMode::Double);
            display::set_tv_scale(TV_WIDTH, TV_HEIGHT);

            display::calc_drc_size(DrcRenderMode::SINGLE, COLOR_FORMAT, BufferingMode::Double, &mut drc_size, &mut scale);
            let drc_scan = place(drc_size);
            cafe_sys::gx2::mem::invalidate(InvalidateMode::CPU, drc_scan, drc_size);
            display::set_drc_buffer(drc_scan, drc_size, DrcRenderMode::SINGLE, COLOR_FORMAT, BufferingMode::Double);
            display::set_drc_scale(DRC_WIDTH, DRC_HEIGHT);
        }
        self.tv.acquire(self.mem1);
        self.drc.acquire(self.mem1);
        unsafe {
            display::set_tv_enable(true as _);
            display::set_drc_enable(true as _);
            swap::set_swap_interval(1);
        }
    }

    /// The system takes the foreground back: wait for the GPU, then give MEM1 and the bucket up.
    pub fn release(&mut self) {
        unsafe {
            event::draw_done();
            frm_heap::free_by_state(self.mem1, HEAP_TAG);
            if !self.bucket.0.is_null() {
                frm_heap::free_by_state(self.bucket, HEAP_TAG);
            }
            // As SDL does: no black frame on the way out.
            display::set_tv_enable(true as _);
            display::set_drc_enable(true as _);
        }
        self.tv.color.surface.image = ptr::null_mut();
        self.tv.depth.surface.image = ptr::null_mut();
        self.drc.color.surface.image = ptr::null_mut();
        self.drc.depth.surface.image = ptr::null_mut();
    }

    /// Shows the frame on both screens at the next vsync: the GamePad its own picture, or the TV's
    /// scaled to fit.
    pub fn swap(&self, own_gamepad_picture: bool) {
        self.tv.present(ScanTarget::TV);
        if own_gamepad_picture { &self.drc } else { &self.tv }.present(ScanTarget::DRC);
        unsafe {
            swap::swap_scan_buffers();
            state::flush();
            // One frame may still be in the making while the next is begun (what they are drawn from
            // is kept three times over); more wait here. Asking how many are shown, rather than
            // waiting for a signal, can't miss one; and a GPU that hangs doesn't hang this for ever.
            for _ in 0..60 {
                let (mut made, mut shown) = (0u32, 0u32);
                let (mut flip, mut vsync) = (core::mem::zeroed(), core::mem::zeroed());
                swap::get_swap_status(&mut made, &mut shown, &mut flip, &mut vsync);
                if made.wrapping_sub(shown) as i32 <= 1 {
                    break;
                }
                event::wait_for_vsync();
            }
        }
    }
}
