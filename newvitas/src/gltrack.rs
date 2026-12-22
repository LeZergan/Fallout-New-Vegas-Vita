// SPDX-License-Identifier: GPL-3.0-or-later
//! What the renderer made on the GPU and has not deleted, so that all of it can go at once when
//! the game begins again in the same process ([`sweep`]). The renderer's functions come by name
//! ([`address`]); those that make and delete things are counted on the way.

use crate::sys;
use core::ffi::{c_char, c_void};
use std::collections::BTreeSet;
use std::ffi::CStr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;

type Many = unsafe extern "C" fn(i32, *mut u32);
type Make = unsafe extern "C" fn() -> u32;
type One = unsafe extern "C" fn(u32);

struct Kind {
    live: Mutex<BTreeSet<u32>>,
    make: AtomicPtr<c_void>,
    delete: AtomicPtr<c_void>,
}

impl Kind {
    const fn new() -> Kind {
        Kind { live: Mutex::new(BTreeSet::new()), make: AtomicPtr::new(core::ptr::null_mut()), delete: AtomicPtr::new(core::ptr::null_mut()) }
    }

    fn live(&self) -> std::sync::MutexGuard<'_, BTreeSet<u32>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// vitaGL's `glGen*`, then the names kept.
    unsafe fn gen(&self, n: i32, ids: *mut u32) {
        // SAFETY: `make` was set to vitaGL's function of this type when this one was handed out.
        let real: Many = unsafe { core::mem::transmute(self.make.load(Ordering::Relaxed)) };
        unsafe { real(n, ids) };
        self.live().extend((0..n.max(0) as usize).map(|k| unsafe { *ids.add(k) }));
    }

    unsafe fn delete(&self, n: i32, ids: *mut u32) {
        {
            let mut live = self.live();
            for k in 0..n.max(0) as usize {
                live.remove(unsafe { &*ids.add(k) });
            }
        }
        // SAFETY: as in `gen`.
        let real: Many = unsafe { core::mem::transmute(self.delete.load(Ordering::Relaxed)) };
        unsafe { real(n, ids) };
    }
}

static TEXTURES: Kind = Kind::new();
static BUFFERS: Kind = Kind::new();
static FRAMEBUFFERS: Kind = Kind::new();
static PROGRAMS: Kind = Kind::new();

unsafe extern "C" fn gen_textures(n: i32, ids: *mut u32) {
    unsafe { TEXTURES.gen(n, ids) }
}
unsafe extern "C" fn delete_textures(n: i32, ids: *mut u32) {
    unsafe { TEXTURES.delete(n, ids) }
}
unsafe extern "C" fn gen_buffers(n: i32, ids: *mut u32) {
    unsafe { BUFFERS.gen(n, ids) }
}
unsafe extern "C" fn delete_buffers(n: i32, ids: *mut u32) {
    unsafe { BUFFERS.delete(n, ids) }
}
unsafe extern "C" fn gen_framebuffers(n: i32, ids: *mut u32) {
    unsafe { FRAMEBUFFERS.gen(n, ids) }
}
unsafe extern "C" fn delete_framebuffers(n: i32, ids: *mut u32) {
    unsafe { FRAMEBUFFERS.delete(n, ids) }
}
unsafe extern "C" fn create_program() -> u32 {
    // SAFETY: as in `Kind::gen`.
    let real: Make = unsafe { core::mem::transmute(PROGRAMS.make.load(Ordering::Relaxed)) };
    let id = unsafe { real() };
    PROGRAMS.live().insert(id);
    id
}
unsafe extern "C" fn delete_program(id: u32) {
    PROGRAMS.live().remove(&id);
    // SAFETY: as in `Kind::gen`.
    let real: One = unsafe { core::mem::transmute(PROGRAMS.delete.load(Ordering::Relaxed)) };
    unsafe { real(id) };
}

/// The GL function called `name`.
pub fn address(name: &CStr) -> *const c_void {
    let get = |n: *const c_char| unsafe { sys::vglGetProcAddress(n) };
    let real = get(name.as_ptr());
    if real.is_null() {
        return real;
    }
    let (slot, ours) = match name.to_bytes() {
        b"glGenTextures" => (&TEXTURES.make, gen_textures as Many as *const c_void),
        b"glDeleteTextures" => (&TEXTURES.delete, delete_textures as Many as *const c_void),
        b"glGenBuffers" => (&BUFFERS.make, gen_buffers as Many as *const c_void),
        b"glDeleteBuffers" => (&BUFFERS.delete, delete_buffers as Many as *const c_void),
        b"glGenFramebuffers" => (&FRAMEBUFFERS.make, gen_framebuffers as Many as *const c_void),
        b"glDeleteFramebuffers" => (&FRAMEBUFFERS.delete, delete_framebuffers as Many as *const c_void),
        b"glCreateProgram" => (&PROGRAMS.make, create_program as Make as *const c_void),
        b"glDeleteProgram" => (&PROGRAMS.delete, delete_program as One as *const c_void),
        _ => return real,
    };
    slot.store(real, Ordering::Relaxed);
    ours
}

/// Deletes all that is left, and puts back the state a new renderer expects to find.
pub fn sweep() {
    unsafe fn call(name: &CStr, a: u32, b: Option<u32>) {
        let f = unsafe { sys::vglGetProcAddress(name.as_ptr()) };
        if f.is_null() {
            return;
        }
        // SAFETY: the callers below name functions of one or two 32-bit arguments.
        match b {
            None => unsafe { core::mem::transmute::<*mut c_void, One>(f)(a) },
            Some(b) => unsafe { core::mem::transmute::<*mut c_void, unsafe extern "C" fn(u32, u32)>(f)(a, b) },
        }
    }
    const ARRAY: u32 = 0x8892;
    const ELEMENTS: u32 = 0x8893;
    const TEXTURE_2D: u32 = 0x0DE1;
    const FRAMEBUFFER: u32 = 0x8D40;
    const TEXTURE0: u32 = 0x84C0;
    const STATES: [u32; 6] = [0x0BE2, 0x0B44, 0x0B71, 0x0C11, 0x8037, 0x0B90]; // blend, cull, depth, scissor, offset, stencil
    unsafe {
        call(c"glUseProgram", 0, None);
        call(c"glBindFramebuffer", FRAMEBUFFER, Some(0));
        call(c"glBindBuffer", ARRAY, Some(0));
        call(c"glBindBuffer", ELEMENTS, Some(0));
        for k in (0..8).rev() {
            call(c"glActiveTexture", TEXTURE0 + k, None);
            call(c"glBindTexture", TEXTURE_2D, Some(0));
            call(c"glDisableVertexAttribArray", k, None);
        }
        for s in STATES {
            call(c"glDisable", s, None);
        }
        call(c"glDepthMask", 1, None);
    }
    let mut n = [0usize; 4];
    for (k, kind) in [&FRAMEBUFFERS, &TEXTURES, &BUFFERS].into_iter().enumerate() {
        let mut ids: Vec<u32> = std::mem::take(&mut *kind.live()).into_iter().collect();
        n[k] = ids.len();
        if !ids.is_empty() {
            unsafe { kind.delete(ids.len() as i32, ids.as_mut_ptr()) };
        }
    }
    let programs = std::mem::take(&mut *PROGRAMS.live());
    n[3] = programs.len();
    for id in programs {
        unsafe { delete_program(id) };
    }
    crate::info!("Graphics: {} framebuffers, {} textures, {} buffers and {} programs let go", n[0], n[1], n[2], n[3]);
}
