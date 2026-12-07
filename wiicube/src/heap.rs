//! Memory for small things. The console's own heap keeps every free piece in one list, behind one lock,
//! and walks along it for each request; the game makes and drops thousands of small things a second,
//! on three cores. Here each size has pieces of its own, and taking or giving one back is a few steps.
//! Anything bigger goes to the console's heap.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::null_mut;

use cafe_sys::coreinit::spinlock::{self, SpinLock};

/// Sizes of pieces. Each lies at a multiple of the biggest power of two its size is a multiple of.
const SIZES: [u32; 17] = [16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096, 8192];
const MOST: usize = 8192;
/// The size for a request, by how many 64 bytes it is, rounded up; and for those up to 64 by 16.
const FEW: [u8; 5] = [0, 0, 1, 2, 3];
const MANY: [u8; MOST / 64 + 1] = {
    let mut out = [0u8; MOST / 64 + 1];
    let (mut i, mut k) = (0, 0);
    while i < out.len() {
        while (SIZES[k] as usize) < i * 64 {
            k += 1;
        }
        out[i] = k as u8;
        i += 1;
    }
    out
};
/// How much is asked of the console's heap at a time, and how it lies.
const SMALL_CHUNK: usize = 64 << 10;
const BIG_CHUNK: usize = 256 << 10;
const CHUNK_ALIGN: usize = 8192;
/// What the chunks come to: the pieces are never given back to the console, only kept for reuse.
static CHUNKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One size's pieces: those given back, and what is left of the last chunk.
#[repr(align(64))]
struct Pieces {
    lock: UnsafeCell<SpinLock>,
    free: UnsafeCell<*mut *mut u8>,
    rest: UnsafeCell<(*mut u8, usize)>,
}

pub struct Heap {
    pieces: [Pieces; SIZES.len()],
}

// SAFETY: each size's pieces are only touched with its lock held.
unsafe impl Sync for Heap {}

impl Heap {
    pub const fn new() -> Heap {
        Heap {
            pieces: [const {
                Pieces { lock: UnsafeCell::new(SpinLock { owner: 0, id: 0, recursion: 0, interrupts_enabled: 0 }), free: UnsafeCell::new(null_mut()), rest: UnsafeCell::new((null_mut(), 0)) }
            }; SIZES.len()],
        }
    }
}

/// Which size a layout gets; none for the console's heap. The same for the same layout, always.
#[inline]
fn size_for(l: Layout) -> Option<usize> {
    if l.size() > MOST || l.align() > 4096 {
        return None;
    }
    let mut k = if l.size() <= 64 { FEW[l.size().div_ceil(16)] } else { MANY[l.size().div_ceil(64)] } as usize;
    while SIZES[k] as usize & (l.align() - 1) != 0 {
        k += 1;
    }
    Some(k)
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let Some(k) = size_for(l) else { return unsafe { System.alloc(l) } };
        let (p, size) = (&self.pieces[k], SIZES[k] as usize);
        // Interrupts are off while a piece changes hands: a thread that waits here can't be keeping
        // the one that holds the lock from running.
        unsafe {
            spinlock::uninterruptible_acquire(p.lock.get());
            let first = *p.free.get();
            let out = if !first.is_null() {
                *p.free.get() = *first.cast();
                first.cast()
            } else {
                let rest = &mut *p.rest.get();
                if rest.1 >= size {
                    let out = rest.0;
                    *rest = (out.add(size), rest.1 - size);
                    out
                } else {
                    null_mut()
                }
            };
            spinlock::uninterruptible_release(p.lock.get());
            if !out.is_null() {
                return out;
            }
            // A new chunk, asked for without the lock; what is left of the old one is too small for any.
            let chunk = if size > 1024 { BIG_CHUNK } else { SMALL_CHUNK };
            let new = System.alloc(Layout::from_size_align_unchecked(chunk, CHUNK_ALIGN));
            if new.is_null() {
                return null_mut();
            }
            CHUNKS.fetch_add(chunk, std::sync::atomic::Ordering::Relaxed);
            spinlock::uninterruptible_acquire(p.lock.get());
            let rest = &mut *p.rest.get();
            if rest.1 < size {
                *rest = (new.add(size), chunk - size);
            } else {
                // Somebody else brought one meanwhile: this one's pieces go with those given back.
                for i in 1..chunk / size {
                    let piece = new.add(i * size).cast::<*mut u8>();
                    piece.write((*p.free.get()).cast());
                    *p.free.get() = piece.cast();
                }
            }
            spinlock::uninterruptible_release(p.lock.get());
            new
        }
    }

    unsafe fn dealloc(&self, at: *mut u8, l: Layout) {
        let Some(k) = size_for(l) else { return unsafe { System.dealloc(at, l) } };
        let p = &self.pieces[k];
        unsafe {
            spinlock::uninterruptible_acquire(p.lock.get());
            at.cast::<*mut u8>().write((*p.free.get()).cast());
            *p.free.get() = at.cast();
            spinlock::uninterruptible_release(p.lock.get());
        }
    }

    unsafe fn realloc(&self, at: *mut u8, l: Layout, size: usize) -> *mut u8 {
        unsafe {
            let new = Layout::from_size_align_unchecked(size, l.align());
            let k = size_for(l);
            if k.is_some() && k == size_for(new) {
                return at;
            }
            let to = self.alloc(new);
            if !to.is_null() {
                to.copy_from_nonoverlapping(at, l.size().min(size));
                self.dealloc(at, l);
            }
            to
        }
    }
}

/// How much the small pieces have taken of the console's heap, in bytes, used or not.
pub fn pieces() -> usize {
    CHUNKS.load(std::sync::atomic::Ordering::Relaxed)
}

/// How much the console's heap has left, in bytes.
pub fn left() -> u32 {
    use cafe_sys::coreinit::mem::{self, BaseHeapType, exp_heap};
    unsafe { exp_heap::get_total_free_size(mem::get_base_heap_handle(BaseHeapType::MEM2)) }
}
