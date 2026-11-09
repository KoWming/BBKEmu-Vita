//! Raw PSVita FFI layer.
//!
//! Everything `vitasdk`-specific lives here so the rest of the frontend
//! is plain Rust. On non-Vita hosts the same types compile against a
//! host-compatible layout (c_int = i32, c_ushort = u16, c_uint = u32,
//! c_ulong = u64) and the `sce*` calls are `unimplemented!()` stubs,
//! which the linker drops because host builds only exercise
//! `host_run_frame` / `host_run_frames`.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

pub type SceInt32 = i32;
pub type SceUInt32 = u32;
pub type c_int = i32;
pub type c_ushort = u16;
pub type c_uint = u32;
#[cfg(not(target_os = "vita"))]
pub type c_ulong = u64;
#[cfg(target_os = "vita")]
pub type c_ulong = u32;
pub type SceUID = SceInt32;
pub type SceSize = c_uint;
pub type SceSSize = c_int;

// ---------------------------------------------------------------------------
// Framebuffers / display
// ---------------------------------------------------------------------------

pub const SCE_DISPLAY_PIXEL_FORMAT_A8B8G8R8: c_uint = 0x00000000;
pub const SCE_DISPLAY_SETBUF_NEXTFRAME: c_uint = 1;
pub const SCE_DISPLAY_PRIMARY: c_int = 0;

pub const SCE_GXM_TEXTURE_FORMAT_U8U8U8_BGR: c_ushort = 0x0400_8000u32 as c_ushort;
pub const SCE_GXM_TEXTURE_FILTER_LINEAR: c_uint = 3;
pub const SCE_GXM_ADDRESS_SPACE_SIZE: usize = 0x1000000;

/// 64-byte alignment demanded by sceGxmTextureInitLinear.
pub const VITA_TEX_GXM_ALIGN: usize = 64;

/// Physical panel resolution (OLED, native landscape).
pub const SCREEN_WIDTH: usize = 960;
pub const SCREEN_HEIGHT: usize = 544;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SceDisplayFrameBuf {
    pub sizeof_this: c_uint, // sizeof(SceDisplayFramebuf)
    pub p_base: *mut c_void,
    pub pitch: c_uint, // pixels
    pub pixelformat: c_uint,
    pub width: c_uint,
    pub height: c_uint,
}

impl Default for SceDisplayFrameBuf {
    fn default() -> Self {
        Self {
            sizeof_this: std::mem::size_of::<SceDisplayFrameBuf>() as c_uint,
            p_base: std::ptr::null_mut(),
            pitch: 0,
            pixelformat: 0,
            width: 0,
            height: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SceGxmTexture {
    /// 32 bits: format(u16) | type(u8) | gemetry-aspects...
    pub control0: u32,
    pub control1: u32,
    pub control2: u32,
    pub control3: u32,
}

// ---------------------------------------------------------------------------
// Controls
// ---------------------------------------------------------------------------

pub const SCE_CTRL_SELECT: c_uint = 1 << 0;
pub const SCE_CTRL_START: c_uint = 1 << 3;
pub const SCE_CTRL_UP: c_uint = 1 << 4;
pub const SCE_CTRL_RIGHT: c_uint = 1 << 5;
pub const SCE_CTRL_DOWN: c_uint = 1 << 6;
pub const SCE_CTRL_LEFT: c_uint = 1 << 7;
pub const SCE_CTRL_LTRIGGER: c_uint = 1 << 8;
pub const SCE_CTRL_RTRIGGER: c_uint = 1 << 9;
pub const SCE_CTRL_TRIANGLE: c_uint = 1 << 12;
pub const SCE_CTRL_CIRCLE: c_uint = 1 << 13;
pub const SCE_CTRL_CROSS: c_uint = 1 << 14;
pub const SCE_CTRL_SQUARE: c_uint = 1 << 15;

pub const SCE_CTRL_MODE_DIGITAL: c_int = 0;
pub const SCE_CTRL_MODE_ANALOG: c_int = 1;

pub const SCE_TOUCH_PORT_FRONT: c_int = 0;
pub const SCE_TOUCH_PORT_BACK: c_int = 1;

/// Alias mirroring SceCtrlPadButtons (unsigned int on Vita).
pub type CtrlButtons = c_uint;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SceCtrlData {
    pub time_stamp: u64,
    pub buttons: CtrlButtons,
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub reserved0: u8,
    pub reserved1: u8,
    pub lx2: u16,
    pub ly2: u16,
    pub rx2: u16,
    pub ry2: u16,
    pub reserved2: [u16; 4],
}

impl Default for SceCtrlData {
    fn default() -> Self {
        Self {
            time_stamp: 0,
            buttons: 0,
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            reserved0: 0,
            reserved1: 0,
            lx2: 0,
            ly2: 0,
            rx2: 0,
            ry2: 0,
            reserved2: [0; 4],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SceTouchData {
    pub report_num: c_uint,
    pub report: [SceTouchReport; 6],
    pub reserved: [u16; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SceTouchReport {
    pub x: c_ushort,
    pub y: c_ushort,
    pub reserved: u8,
    pub id: u8,
}

// ---------------------------------------------------------------------------
// Audio
// ---------------------------------------------------------------------------

pub const SCE_AUDIO_SAMPLE_ALIGN: SceInt32 = 64;
/// 0 dB gain on the hardware mixer, which takes 0..=32768 per channel.
pub const SCE_AUDIO_MAX_VOLUME: c_int = 0x8000;
pub const SCE_AUDIO_OUT_PORT_TYPE_BGM: c_int = 1;
pub const SCE_AUDIO_OUT_MODE_MONO: c_int = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SceAudioOutOptParam {
    pub size_of_this: c_uint,
    pub type_: c_int,
    pub gain: c_int,
    pub threshold: SceInt32,
}

// ---------------------------------------------------------------------------
// Raw imports. On Vita these bind to the loaded SDK stubs; on host builds
// plain Rust stub functions stand in (unreachable: host tests never call
// the safe wrappers that touch hardware).
// ---------------------------------------------------------------------------

#[cfg(target_os = "vita")]
extern "C" {
    fn sceDisplaySetFrameBuf(p_fb: *const SceDisplayFrameBuf, mode: c_int) -> c_int;
    fn sceDisplayGetVblankWaitInterval() -> c_int;
    fn sceDisplayWaitVblankStart() -> c_int;
    fn sceCtrlSetSamplingMode(mode: c_int) -> c_int;
    fn sceCtrlPeekBufferPositive(port: c_int, data: *mut SceCtrlData, count: c_int) -> c_int;
    fn sceTouchSetSamplingState(port: c_int, state: c_int) -> c_int;
    fn sceTouchPeek(port: c_uint, data: *mut SceTouchData, count: c_uint) -> c_int;
    fn sceAudioOutOpenPort(
        port_type: c_int,
        sample_num: SceInt32,
        freq: SceInt32,
        mode: c_int,
    ) -> SceUID;
    fn sceAudioOutOutput(port: SceUID, buffer: *const c_void) -> c_int;
    fn sceAudioOutSetVolume(port: SceUID, vol_flag: c_int, vol: *const c_int) -> c_int;
    fn sceIoMkdir(path: *const u8, mode: u32) -> c_int;
    fn sceKernelGetProcessTimeWide() -> u64;
    fn sceKernelDelayThread(micros: u32) -> c_int;
    fn sceGxmTextureInitLinear(
        texture: *mut SceGxmTexture,
        memory_data: *const c_void,
        tex_format: c_ushort,
        width: c_uint,
        height: c_uint,
        filter: c_uint,
    ) -> c_int;
    fn sceKernelAllocMemBlockWithHint(
        name: *const u8,
        alignment: c_int,
        size: SceSize,
        opt: *mut c_void,
    ) -> SceUID;
    fn sceKernelGetMemBlockBase(block: SceUID, base: *mut *mut c_void) -> c_int;
    fn sceKernelFreeMemBlock(block: SceUID) -> c_int;
}

#[cfg(not(target_os = "vita"))]
mod host_stubs {
    use super::*;

    pub unsafe fn sceDisplaySetFrameBuf(_p_fb: *const SceDisplayFrameBuf, _mode: c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceDisplayGetVblankWaitInterval() -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceDisplayWaitVblankStart() -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceCtrlSetSamplingMode(_mode: c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceCtrlPeekBufferPositive(
        _port: c_int,
        _data: *mut SceCtrlData,
        _count: c_int,
    ) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceTouchSetSamplingState(_port: c_int, _state: c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceTouchPeek(
        _port: c_uint,
        _data: *mut SceTouchData,
        _count: c_uint,
    ) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceAudioOutOpenPort(
        _port_type: c_int,
        _sample_num: SceInt32,
        _freq: SceInt32,
        _mode: c_int,
    ) -> SceUID {
        unimplemented!("host build")
    }
    pub unsafe fn sceAudioOutOutput(_port: SceUID, _buffer: *const c_void) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceAudioOutSetVolume(_port: SceUID, _vol_flag: c_int, _vol: *const c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceIoMkdir(_path: *const u8, _mode: u32) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceKernelGetProcessTimeWide() -> u64 {
        unimplemented!("host build")
    }
    pub unsafe fn sceKernelDelayThread(_micros: u32) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceGxmTextureInitLinear(
        _texture: *mut SceGxmTexture,
        _memory_data: *const c_void,
        _tex_format: c_ushort,
        _width: c_uint,
        _height: c_uint,
        _filter: c_uint,
    ) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceKernelAllocMemBlockWithHint(
        _name: *const u8,
        _alignment: c_int,
        _size: SceSize,
        _opt: *mut c_void,
    ) -> SceUID {
        unimplemented!("host build")
    }
    pub unsafe fn sceKernelGetMemBlockBase(_block: SceUID, _base: *mut *mut c_void) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceKernelFreeMemBlock(_block: SceUID) -> c_int {
        unimplemented!("host build")
    }
}

#[cfg(not(target_os = "vita"))]
use host_stubs::*;

// ---------------------------------------------------------------------------
// Safe wrappers
// ---------------------------------------------------------------------------

/// msec-resolution monotonic clock (Vita: microseconds since boot).
pub fn now_micros() -> u64 {
    #[cfg(target_os = "vita")]
    unsafe {
        sceKernelGetProcessTimeWide()
    }
    #[cfg(not(target_os = "vita"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64
    }
}

pub fn delay_micros(micros: u32) {
    #[cfg(target_os = "vita")]
    unsafe {
        sceKernelDelayThread(micros);
    }
    #[cfg(not(target_os = "vita"))]
    {
        let _ = micros;
    }
}

pub fn display_set_frame_buf(fb: &SceDisplayFrameBuf) -> c_int {
    unsafe { sceDisplaySetFrameBuf(fb, SCE_DISPLAY_SETBUF_NEXTFRAME as c_int) }
}

pub fn display_vblank_wait_interval() -> c_int {
    unsafe { sceDisplayGetVblankWaitInterval() }
}

pub fn display_wait_vblank_start() {
    unsafe {
        sceDisplayWaitVblankStart();
    }
}

pub fn ctrl_set_sampling_mode(mode: c_int) -> c_int {
    unsafe { sceCtrlSetSamplingMode(mode) }
}

pub fn ctrl_peek_buffer_positive(data: &mut SceCtrlData) -> c_int {
    unsafe { sceCtrlPeekBufferPositive(0, data as *mut SceCtrlData, 1) }
}

pub fn touch_set_sampling_state(port: c_int, state: c_int) -> c_int {
    unsafe { sceTouchSetSamplingState(port, state) }
}

pub fn touch_get_touch_info(data: &mut SceTouchData, port: c_int) -> c_int {
    unsafe { sceTouchPeek(port as c_uint, data as *mut SceTouchData, 1 as c_uint) }
}

pub fn audio_out_open_port(
    port_type: c_int,
    sample_num: SceInt32,
    freq: SceInt32,
    mode: c_int,
) -> SceUID {
    unsafe { sceAudioOutOpenPort(port_type, sample_num, freq, mode) }
}

pub fn audio_out_output(port: SceUID, buffer: *const c_void) -> c_int {
    unsafe { sceAudioOutOutput(port, buffer) }
}

/// Sets left/right gain in 0..=32768 units. The SDK takes an `int[2]`; passing
/// a byte array here made the console read past it, reject the gain and leave
/// the mixer at whatever happened to be in memory.
pub fn audio_out_set_volume(port: SceUID, vol: &[c_int; 2]) -> c_int {
    unsafe { sceAudioOutSetVolume(port, 0x1 | 0x2, vol.as_ptr()) }
}

pub fn io_mkdir(path: &str) -> c_int {
    let c = std::ffi::CString::new(path).unwrap_or_default();
    unsafe { sceIoMkdir(c.as_ptr() as *const u8, 0o777) }
}

pub fn gxm_texture_init_linear(
    texture: &mut SceGxmTexture,
    memory_data: *const c_void,
    tex_format: c_ushort,
    width: c_uint,
    height: c_uint,
    filter: c_uint,
) -> c_int {
    unsafe { sceGxmTextureInitLinear(texture, memory_data, tex_format, width, height, filter) }
}

pub fn kernel_alloc_mem_block_with_hint(
    name: &str,
    alignment: c_int,
    size: SceSize,
) -> Option<(SceUID, *mut c_void)> {
    let c_name = std::ffi::CString::new(name).ok()?;
    unsafe {
        let block = sceKernelAllocMemBlockWithHint(c_name.as_ptr() as *const u8, alignment, size, std::ptr::null_mut());
        if block < 0 {
            return None;
        }
        let mut base: *mut c_void = std::ptr::null_mut();
        if sceKernelGetMemBlockBase(block, &mut base) < 0 || base.is_null() {
            sceKernelFreeMemBlock(block);
            return None;
        }
        Some((block, base))
    }
}

pub fn kernel_free_mem_block(block: SceUID) {
    unsafe {
        sceKernelFreeMemBlock(block);
    }
}

/// Ensure ux0:/data/bbkemu exists (and parents).
pub fn ensure_data_dir() {
    io_mkdir("ux0:/data");
    io_mkdir(DATA_DIR);
}

pub const DATA_DIR: &str = "ux0:/data/bbkemu";

// ---------------------------------------------------------------------------
// Lock-free SPSC audio ring shared between the emulator thread and the
// sceAudioOut pump thread. Single producer (emulator) / single consumer
// (audio thread), plain atomics with Acquire/Release ordering. The sample
// slots live in an UnsafeCell guarded by the ring indices protocol.
// ---------------------------------------------------------------------------

pub struct AudioRing {
    buf: std::cell::UnsafeCell<Box<[f32]>>,
    mask: usize,
    write_pos: std::sync::atomic::AtomicUsize,
    read_pos: std::sync::atomic::AtomicUsize,
}

unsafe impl Sync for AudioRing {}

impl AudioRing {
    /// `frames_power_of_two` = ring capacity in *stereo frame pairs*.
    pub fn new(frames_power_of_two: usize) -> Self {
        let cap = frames_power_of_two.next_power_of_two();
        Self {
            buf: std::cell::UnsafeCell::new(vec![0.0f32; cap * 2].into_boxed_slice()),
            mask: cap - 1,
            write_pos: std::sync::atomic::AtomicUsize::new(0),
            read_pos: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn push_stereo(&self, samples: &[f32]) {
        use std::sync::atomic::Ordering;
        let mut w = self.write_pos.load(Ordering::Relaxed);
        let r = self.read_pos.load(Ordering::Acquire);
        let buf = unsafe { &mut *self.buf.get() };
        let mut i = 0;
        while i + 2 <= samples.len() {
            let next_w = (w + 1) & self.mask;
            if next_w == r {
                break; // ring full: drop oldest-side remainder (rare, 344 Hz pump)
            }
            buf[w * 2] = samples[i];
            buf[w * 2 + 1] = samples[i + 1];
            w = next_w;
            i += 2;
        }
        self.write_pos.store(w, Ordering::Release);
    }

    pub fn pop_stereo_into(&self, out: &mut [f32]) {
        use std::sync::atomic::Ordering;
        let r = self.read_pos.load(Ordering::Relaxed);
        let w = self.write_pos.load(Ordering::Acquire);
        let buf = unsafe { &*self.buf.get() };
        let mut i = 0;
        let mut pos = r;
        while i + 2 <= out.len() {
            if pos == w {
                break; // underrun: leave remaining samples at zero
            }
            out[i] = buf[pos * 2];
            out[i + 1] = buf[pos * 2 + 1];
            pos = (pos + 1) & self.mask;
            i += 2;
        }
        for sample in out[i..].iter_mut() {
            *sample = 0.0;
        }
        self.read_pos.store(pos, Ordering::Release);
    }
}
