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

pub const SCE_GXM_TEXTURE_FORMAT_U8U8U8_BGR: c_uint = 0x9800_0000;
pub const SCE_GXM_TEXTURE_FILTER_LINEAR: c_uint = 1;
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

/// Half-open, 4-pixel-aligned column range `[x0, x1)` to copy on each screen
/// row (`x0 >= x1` means the row is completely unchanged and skipped).
pub(crate) type RowSpans = [(u16, u16); SCREEN_HEIGHT];

/// CPU rendering stays in cached memory. Vita scanout uses a separately owned
/// CDRAM block (256 KiB allocation granularity), not an unaligned heap pointer.
/// Call `scanout_ptr` only on the back buffer, after drawing; keep it alive and
/// unchanged until another buffer has been displayed and vblank has elapsed.
/// Black out the display before dropping the last displayed buffer.
pub struct FrameBuffer {
    pixels: Vec<u32>,
    #[cfg(target_os = "vita")]
    scanout: (SceUID, usize),
    /// Screen rows the last presentation wrote to display memory.
    last_written_rows: usize,
    /// Pixels the last presentation wrote to display memory.
    last_written_pixels: usize,
}

impl FrameBuffer {
    pub fn new() -> Result<Self, &'static str> {
        #[cfg(target_os = "vita")]
        let scanout = {
            const CDRAM_RW: c_uint = 0x0940_8060;
            const GRANULARITY: usize = 256 * 1024;
            let bytes = SCREEN_WIDTH * SCREEN_HEIGHT * std::mem::size_of::<u32>();
            let size = (bytes + GRANULARITY - 1) & !(GRANULARITY - 1);
            let (uid, base) = kernel_alloc_mem_block("bbkemu_scanout", CDRAM_RW, size as SceSize)
                .ok_or("cannot allocate Vita scanout buffer")?;
            (uid, base as usize)
        };
        Ok(Self {
            pixels: vec![0; SCREEN_WIDTH * SCREEN_HEIGHT],
            #[cfg(target_os = "vita")]
            scanout,
            last_written_rows: 0,
            last_written_pixels: 0,
        })
    }

    /// Screen rows the last presentation wrote to display memory.
    pub fn last_written_rows(&self) -> usize {
        self.last_written_rows
    }

    /// Pixels the last presentation wrote to display memory.
    pub fn last_written_pixels(&self) -> usize {
        self.last_written_pixels
    }

    /// Copy the completed cached frame to uncached CDRAM for display DMA.
    pub fn scanout_ptr(&mut self) -> *mut c_void {
        self.scanout_rows(None)
    }

    /// Like `scanout_ptr`, but copy only the screen rows flagged in `rows`.
    ///
    /// The caller vouches that every other row of this buffer's display
    /// block already holds exactly what `self` holds there. `None` copies
    /// the whole frame.
    pub fn scanout_rows(&mut self, rows: Option<&[bool]>) -> *mut c_void {
        #[cfg(target_os = "vita")]
        unsafe {
            let dst = self.scanout.1 as *mut u32;
            self.last_written_rows = copy_rows_to_scanout(&self.pixels, dst, rows);
            self.last_written_pixels = self.last_written_rows * SCREEN_WIDTH;
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
            dst.cast()
        }
        #[cfg(not(target_os = "vita"))]
        {
            self.last_written_rows =
                rows.map_or(SCREEN_HEIGHT, |r| r.iter().filter(|d| **d).count());
            self.last_written_pixels = self.last_written_rows * SCREEN_WIDTH;
            self.pixels.as_mut_ptr().cast()
        }
    }

    /// Copy only the dirty `(x0, x1)` column span on each row into CDRAM.
    ///
    /// `None` copies the entire frame. Adjacent full-width rows are coalesced
    /// into one contiguous burst; partial rows skip the untouched static
    /// housing on the left and right of the LCD or HUD.
    pub(crate) fn scanout_spans(&mut self, spans: Option<&RowSpans>) -> *mut c_void {
        #[cfg(target_os = "vita")]
        unsafe {
            let dst = self.scanout.1 as *mut u32;
            let (rows, pixels) = copy_spans_to_scanout(&self.pixels, dst, spans);
            self.last_written_rows = rows;
            self.last_written_pixels = pixels;
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
            dst.cast()
        }
        #[cfg(not(target_os = "vita"))]
        {
            let (rows, pixels) = match spans {
                None => (SCREEN_HEIGHT, SCREEN_WIDTH * SCREEN_HEIGHT),
                Some(sp) => {
                    let mut r = 0usize;
                    let mut p = 0usize;
                    for &(x0, x1) in sp.iter() {
                        if x0 < x1 {
                            r += 1;
                            p += (x1 - x0) as usize;
                        }
                    }
                    (r, p)
                }
            };
            self.last_written_rows = rows;
            self.last_written_pixels = pixels;
            self.pixels.as_mut_ptr().cast()
        }
    }
}

/// Copy only the `(x0, x1)` 4-pixel-aligned column span of each row of `src`
/// into `dst` (or the whole frame when `spans` is `None`).
///
/// Returns `(rows_touched, pixels_copied)`.
///
/// # Safety
/// `dst` must point at `src.len()` writable `u32`s, 16-byte aligned, and every
/// active `(x0, x1)` in `spans` must be 4-pixel aligned with `x0 < x1 <= SCREEN_WIDTH`.
pub(crate) unsafe fn copy_spans_to_scanout(
    src: &[u32],
    dst: *mut u32,
    spans: Option<&RowSpans>,
) -> (usize, usize) {
    debug_assert_eq!(src.len(), SCREEN_WIDTH * SCREEN_HEIGHT);
    let Some(spans) = spans else {
        copy_to_scanout(src.as_ptr(), dst, src.len());
        return (SCREEN_HEIGHT, src.len());
    };
    let mut rows = 0usize;
    let mut pixels = 0usize;
    let mut y = 0usize;
    while y < SCREEN_HEIGHT {
        let (x0, x1) = spans[y];
        if x0 >= x1 {
            y += 1;
            continue;
        }
        if x0 == 0 && x1 as usize == SCREEN_WIDTH {
            let start = y;
            while y < SCREEN_HEIGHT && spans[y] == (0, SCREEN_WIDTH as u16) {
                y += 1;
            }
            let count = (y - start) * SCREEN_WIDTH;
            let at = start * SCREEN_WIDTH;
            copy_to_scanout(src.as_ptr().add(at), dst.add(at), count);
            rows += y - start;
            pixels += count;
        } else {
            let x0 = (x0 as usize) & !3;
            let x1 = ((x1 as usize) + 3).min(SCREEN_WIDTH) & !3;
            let len = x1 - x0;
            let at = y * SCREEN_WIDTH + x0;
            copy_to_scanout(src.as_ptr().add(at), dst.add(at), len);
            rows += 1;
            pixels += len;
            y += 1;
        }
    }
    (rows, pixels)
}

/// Copy the flagged rows of `src` (every row for `None`) into `dst`, joining
/// adjacent rows into one run. Returns the number of rows copied.
///
/// # Safety
/// `dst` must point at `src.len()` writable `u32`s, 16-byte aligned, and
/// `src` must hold `SCREEN_HEIGHT` rows of `SCREEN_WIDTH` pixels.
pub(crate) unsafe fn copy_rows_to_scanout(src: &[u32], dst: *mut u32, rows: Option<&[bool]>) -> usize {
    debug_assert_eq!(src.len(), SCREEN_WIDTH * SCREEN_HEIGHT);
    let Some(rows) = rows else {
        copy_to_scanout(src.as_ptr(), dst, src.len());
        return SCREEN_HEIGHT;
    };
    let mut copied = 0;
    let mut y = 0;
    while y < SCREEN_HEIGHT {
        if !rows[y] {
            y += 1;
            continue;
        }
        let start = y;
        while y < SCREEN_HEIGHT && rows[y] {
            y += 1;
        }
        let at = start * SCREEN_WIDTH;
        copy_to_scanout(src.as_ptr().add(at), dst.add(at), (y - start) * SCREEN_WIDTH);
        copied += y - start;
    }
    copied
}

/// Move one finished span into the uncached CDRAM display block.
///
/// Unrolls four 16-byte NEON-sized bursts (64 bytes per iteration) so CDRAM
/// write-combining runs at full burst speed with minimal loop overhead, then
/// drains any trailing 16-byte chunks.
///
/// # Safety
/// `src` must point at `words` readable `u32`s; `dst` at `words` writable
/// `u32`s, 16-byte aligned. `words` must be a multiple of four.
#[inline]
unsafe fn copy_to_scanout(src: *const u32, dst: *mut u32, words: usize) {
    debug_assert_eq!(words % 4, 0, "scanout copy needs whole 16-byte chunks");
    let mut i = 0;
    while i + 16 <= words {
        let q0 = std::ptr::read(src.add(i).cast::<[u32; 4]>());
        let q1 = std::ptr::read(src.add(i + 4).cast::<[u32; 4]>());
        let q2 = std::ptr::read(src.add(i + 8).cast::<[u32; 4]>());
        let q3 = std::ptr::read(src.add(i + 12).cast::<[u32; 4]>());
        std::ptr::write(dst.add(i).cast::<[u32; 4]>(), q0);
        std::ptr::write(dst.add(i + 4).cast::<[u32; 4]>(), q1);
        std::ptr::write(dst.add(i + 8).cast::<[u32; 4]>(), q2);
        std::ptr::write(dst.add(i + 12).cast::<[u32; 4]>(), q3);
        i += 16;
    }
    while i + 4 <= words {
        let quad = std::ptr::read(src.add(i).cast::<[u32; 4]>());
        std::ptr::write(dst.add(i).cast::<[u32; 4]>(), quad);
        i += 4;
    }
}

impl std::ops::Deref for FrameBuffer {
    type Target = [u32];
    fn deref(&self) -> &Self::Target { &self.pixels }
}

impl std::ops::DerefMut for FrameBuffer {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.pixels }
}

#[cfg(target_os = "vita")]
impl Drop for FrameBuffer {
    fn drop(&mut self) { kernel_free_mem_block(self.scanout.0); }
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
    pub up: u8,
    pub right: u8,
    pub down: u8,
    pub left: u8,
    pub lt: u8,
    pub rt: u8,
    pub l1: u8,
    pub r1: u8,
    pub triangle: u8,
    pub circle: u8,
    pub cross: u8,
    pub square: u8,
    pub reserved: [u8; 4],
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
            up: 0,
            right: 0,
            down: 0,
            left: 0,
            lt: 0,
            rt: 0,
            l1: 0,
            r1: 0,
            triangle: 0,
            circle: 0,
            cross: 0,
            square: 0,
            reserved: [0; 4],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SceTouchData {
    pub time_stamp: u64,
    pub status: c_uint,
    pub report_num: c_uint,
    pub report: [SceTouchReport; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SceTouchReport {
    pub id: u8,
    pub force: u8,
    pub x: i16,
    pub y: i16,
    pub reserved: [u8; 8],
    pub info: u16,
}

// ---------------------------------------------------------------------------
// Audio
// ---------------------------------------------------------------------------

pub const SCE_AUDIO_SAMPLE_ALIGN: SceInt32 = 64;
/// 0 dB gain on the hardware mixer, which takes 0..=32768 per channel.
pub const SCE_AUDIO_MAX_VOLUME: c_int = 0x8000;
pub const SCE_AUDIO_OUT_PORT_TYPE_BGM: c_int = 1;
pub const SCE_AUDIO_OUT_MODE_MONO: c_int = 0;
pub const SCE_AUDIO_OUT_MODE_STEREO: c_int = 1;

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
    fn sceDisplayWaitVblankStart() -> c_int;
    fn sceCtrlSetSamplingMode(mode: c_int) -> c_int;
    fn sceCtrlPeekBufferPositive(port: c_int, data: *mut SceCtrlData, count: c_int) -> c_int;
    fn sceTouchSetSamplingState(port: c_uint, state: c_int) -> c_int;
    fn sceTouchPeek(port: c_uint, data: *mut SceTouchData, count: c_uint) -> c_int;
    fn sceAudioOutOpenPort(
        port_type: c_int,
        sample_num: SceInt32,
        freq: SceInt32,
        mode: c_int,
    ) -> SceUID;
    fn sceAudioOutOutput(port: SceUID, buffer: *const c_void) -> c_int;
    fn sceAudioOutReleasePort(port: SceUID) -> c_int;
    fn sceAudioOutSetVolume(port: SceUID, vol_flag: c_int, vol: *const c_int) -> c_int;
    fn sceIoMkdir(path: *const u8, mode: u32) -> c_int;
    fn sceKernelGetProcessTimeWide() -> u64;
    fn sceKernelDelayThread(micros: u32) -> c_int;
    fn sceGxmTextureInitLinear(
        texture: *mut SceGxmTexture,
        memory_data: *const c_void,
        tex_format: c_uint,
        width: c_uint,
        height: c_uint,
        mip_count: c_uint,
    ) -> c_int;
    fn sceKernelAllocMemBlock(
        name: *const u8,
        mem_type: c_uint,
        size: SceSize,
        opt: *mut c_void,
    ) -> SceUID;
    fn sceKernelGetMemBlockBase(block: SceUID, base: *mut *mut c_void) -> c_int;
    fn sceKernelFreeMemBlock(block: SceUID) -> c_int;
    fn scePowerSetArmClockFrequency(freq: c_int) -> c_int;
    fn scePowerSetBusClockFrequency(freq: c_int) -> c_int;
    fn scePowerSetGpuClockFrequency(freq: c_int) -> c_int;
    fn scePowerSetGpuXbarClockFrequency(freq: c_int) -> c_int;
    fn scePowerGetArmClockFrequency() -> c_int;
    fn scePowerGetBusClockFrequency() -> c_int;
    fn scePowerRegisterCallback(cbid: SceUID) -> c_int;
    fn scePowerUnregisterCallback(cbid: SceUID) -> c_int;
    fn sceKernelCreateCallback(
        name: *const u8,
        attr: c_uint,
        func: extern "C" fn(c_int, c_int, c_int, *mut c_void) -> c_int,
        arg: *mut c_void,
    ) -> SceUID;
    fn sceKernelDeleteCallback(cbid: SceUID) -> c_int;
    fn sceKernelCheckCallback() -> c_int;
    fn sceKernelPowerTick(tick_type: c_int) -> c_int;
}

#[cfg(not(target_os = "vita"))]
mod host_stubs {
    use super::*;

    pub unsafe fn sceDisplaySetFrameBuf(_p_fb: *const SceDisplayFrameBuf, _mode: c_int) -> c_int {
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
    pub unsafe fn sceTouchSetSamplingState(_port: c_uint, _state: c_int) -> c_int {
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
    pub unsafe fn sceAudioOutReleasePort(_port: SceUID) -> c_int {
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
        _tex_format: c_uint,
        _width: c_uint,
        _height: c_uint,
        _mip_count: c_uint,
    ) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn sceKernelAllocMemBlock(
        _name: *const u8,
        _mem_type: c_uint,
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
    pub unsafe fn scePowerSetArmClockFrequency(_freq: c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn scePowerSetBusClockFrequency(_freq: c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn scePowerSetGpuClockFrequency(_freq: c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn scePowerSetGpuXbarClockFrequency(_freq: c_int) -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn scePowerGetArmClockFrequency() -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn scePowerGetBusClockFrequency() -> c_int {
        unimplemented!("host build")
    }
    pub unsafe fn scePowerRegisterCallback(_cbid: SceUID) -> c_int {
        0
    }
    pub unsafe fn scePowerUnregisterCallback(_cbid: SceUID) -> c_int {
        0
    }
    pub unsafe fn sceKernelCreateCallback(
        _name: *const u8,
        _attr: c_uint,
        _func: extern "C" fn(c_int, c_int, c_int, *mut c_void) -> c_int,
        _arg: *mut c_void,
    ) -> SceUID {
        -1
    }
    pub unsafe fn sceKernelDeleteCallback(_cbid: SceUID) -> c_int {
        0
    }
    pub unsafe fn sceKernelCheckCallback() -> c_int {
        0
    }
    pub unsafe fn sceKernelPowerTick(_tick_type: c_int) -> c_int {
        0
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

/// Ask the kernel for the fastest clocks it will grant.
///
/// A homebrew process starts on the conservative profile (333 MHz ARM /
/// 166 MHz bus), while the emulator's frame is pure integer work plus a 2 MB
/// uncached copy - both scale with the ARM and BUS clock. The kernel silently
/// clamps a frequency it does not support, so ask for the documented maximum
/// and report what actually stuck (the value is shown on the diagnostics HUD).
pub fn request_max_clocks() -> (c_int, c_int) {
    #[cfg(target_os = "vita")]
    unsafe {
        scePowerSetArmClockFrequency(444);
        scePowerSetBusClockFrequency(222);
        scePowerSetGpuClockFrequency(222);
        // Hardware maximum for GPU Xbar on PSVita is 166 MHz (222 is rejected).
        scePowerSetGpuXbarClockFrequency(166);
        (scePowerGetArmClockFrequency(), scePowerGetBusClockFrequency())
    }
    #[cfg(not(target_os = "vita"))]
    {
        (0, 0)
    }
}

/// Prevent automatic display dim/suspend while a game is actively running.
pub fn power_tick_disable_auto_suspend() {
    #[cfg(target_os = "vita")]
    unsafe {
        const SCE_KERNEL_POWER_TICK_DISABLE_AUTO_SUSPEND: c_int = 1;
        let _ = sceKernelPowerTick(SCE_KERNEL_POWER_TICK_DISABLE_AUTO_SUSPEND);
    }
}

#[cfg(target_os = "vita")]
mod power_cb_state {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const SCE_POWER_CB_AFTER_SYSTEM_RESUME: c_int = 0x0000_0080;
    const SCE_POWER_CB_SYSTEM_SUSPEND: c_int = 0x0001_0000;
    const SCE_POWER_CB_SYSTEM_RESUME: c_int = 0x0004_0000;
    const SCE_POWER_CB_APP_RESUME: c_int = 0x0020_0000;
    const SCE_POWER_CB_APP_SUSPEND: c_int = 0x0040_0000;

    static SUSPENDED: AtomicBool = AtomicBool::new(false);
    static RESUMED: AtomicBool = AtomicBool::new(false);

    pub extern "C" fn callback(
        _notify_id: c_int,
        _notify_count: c_int,
        power_info: c_int,
        _common: *mut c_void,
    ) -> c_int {
        if (power_info & (SCE_POWER_CB_SYSTEM_SUSPEND | SCE_POWER_CB_APP_SUSPEND)) != 0 {
            SUSPENDED.store(true, Ordering::Release);
        }
        if (power_info
            & (SCE_POWER_CB_SYSTEM_RESUME
                | SCE_POWER_CB_APP_RESUME
                | SCE_POWER_CB_AFTER_SYSTEM_RESUME))
            != 0
        {
            RESUMED.store(true, Ordering::Release);
        }
        0
    }

    pub fn take_events() -> (bool, bool) {
        (
            SUSPENDED.swap(false, Ordering::AcqRel),
            RESUMED.swap(false, Ordering::AcqRel),
        )
    }
}

/// Register a PSVita power-state callback so the frame loop notices sleep/wake
/// transitions (flushing saves on suspend and re-requesting max clocks on wake).
pub fn register_power_callback() -> SceUID {
    #[cfg(target_os = "vita")]
    unsafe {
        let cbid = sceKernelCreateCallback(
            b"bbkemu_pwr\0".as_ptr(),
            0,
            power_cb_state::callback,
            std::ptr::null_mut(),
        );
        if cbid < 0 {
            return -1;
        }
        if scePowerRegisterCallback(cbid) < 0 {
            let _ = sceKernelDeleteCallback(cbid);
            return -1;
        }
        cbid
    }
    #[cfg(not(target_os = "vita"))]
    {
        -1
    }
}

pub fn unregister_power_callback(cbid: SceUID) {
    #[cfg(target_os = "vita")]
    if cbid >= 0 {
        unsafe {
            let _ = scePowerUnregisterCallback(cbid);
            let _ = sceKernelDeleteCallback(cbid);
        }
    }
    #[cfg(not(target_os = "vita"))]
    {
        let _ = cbid;
    }
}

/// Dispatch pending kernel callbacks and return `(suspended, resumed)` flags.
pub fn poll_power_events() -> (bool, bool) {
    #[cfg(target_os = "vita")]
    unsafe {
        let _ = sceKernelCheckCallback();
        power_cb_state::take_events()
    }
    #[cfg(not(target_os = "vita"))]
    {
        (false, false)
    }
}

/// Open a stereo BGM audio port and set its gain to maximum.
pub fn audio_out_open_bgm(block_frames: usize, sample_rate: u32) -> SceUID {
    let port = audio_out_open_port(
        SCE_AUDIO_OUT_PORT_TYPE_BGM,
        block_frames as SceInt32,
        sample_rate as SceInt32,
        SCE_AUDIO_OUT_MODE_STEREO,
    );
    if port >= 0 {
        let vol = [SCE_AUDIO_MAX_VOLUME; 2];
        let _ = audio_out_set_volume(port, &vol);
    }
    port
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

/// SDK documents a null framebuffer as black output. Wait before freeing
/// scanout allocations that may still be in use by the display controller.
pub fn display_blackout() -> c_int {
    #[cfg(target_os = "vita")]
    unsafe {
        let result = sceDisplaySetFrameBuf(std::ptr::null(), SCE_DISPLAY_SETBUF_NEXTFRAME as c_int);
        if result >= 0 { sceDisplayWaitVblankStart(); }
        result
    }
    #[cfg(not(target_os = "vita"))]
    { 0 }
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
    unsafe { sceTouchSetSamplingState(port as c_uint, state) }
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

/// The caller must supply enough signed 16-bit samples for the configured port.
/// The buffer must remain valid until the blocking output call returns.
pub unsafe fn audio_out_output(port: SceUID, buffer: *const c_void) -> c_int {
    sceAudioOutOutput(port, buffer)
}

pub fn audio_out_release_port(port: SceUID) -> c_int {
    unsafe { sceAudioOutReleasePort(port) }
}

/// SDK audio output is signed PCM16, not IEEE float. NaNs become silence.
pub fn pcm_f32_to_i16(sample: f32) -> i16 {
    if sample.is_nan() {
        0
    } else {
        (sample.clamp(-1.0, 1.0) * 32768.0) as i16
    }
}

pub fn convert_stereo_to_pcm16(samples: &[f32], out: &mut [i16]) {
    assert_eq!(samples.len(), out.len());
    for (sample, pcm) in samples.iter().zip(out) {
        *pcm = pcm_f32_to_i16(*sample);
    }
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
    tex_format: c_uint,
    width: c_uint,
    height: c_uint,
    mip_count: c_uint,
) -> c_int {
    unsafe { sceGxmTextureInitLinear(texture, memory_data, tex_format, width, height, mip_count) }
}

pub fn kernel_alloc_mem_block(
    name: &str,
    mem_type: c_uint,
    size: SceSize,
) -> Option<(SceUID, *mut c_void)> {
    let c_name = std::ffi::CString::new(name).ok()?;
    unsafe {
        let block = sceKernelAllocMemBlock(c_name.as_ptr() as *const u8, mem_type, size, std::ptr::null_mut());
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
// Bounded stereo ring shared between emulator and audio pump. The mutex
// protects the sample slots as well as the indices: the former UnsafeCell
// implementation created overlapping whole-buffer &mut / & references even
// under SPSC use, and safe callers could start multiple producers/consumers.
// The hardware's blocking sceAudioOutOutput call must stay OUTSIDE this lock.
// ---------------------------------------------------------------------------

pub struct AudioRing {
    state: std::sync::Mutex<AudioRingState>,
}

struct AudioRingState {
    buf: Box<[[f32; 2]]>,
    mask: usize,
    write_pos: usize,
    read_pos: usize,
}

impl AudioRing {
    /// `frames_power_of_two` counts stereo pairs; one slot marks empty/full.
    pub fn new(frames_power_of_two: usize) -> Self {
        let cap = frames_power_of_two.max(2).next_power_of_two();
        Self {
            state: std::sync::Mutex::new(AudioRingState {
                buf: vec![[0.0; 2]; cap].into_boxed_slice(),
                mask: cap - 1,
                write_pos: 0,
                read_pos: 0,
            }),
        }
    }

    pub fn push_stereo(&self, samples: &[f32]) {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        for pair in samples.chunks_exact(2) {
            let w = state.write_pos;
            let next_w = (w + 1) & state.mask;
            if next_w == state.read_pos {
                break; // full: drop the newest remainder, preserving queued pairs
            }
            state.buf[w] = [pair[0], pair[1]];
            state.write_pos = next_w;
        }
    }

    pub fn pop_stereo_into(&self, out: &mut [f32]) {
        out.fill(0.0);
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        for pair in out.chunks_exact_mut(2) {
            if state.read_pos == state.write_pos {
                break;
            }
            pair.copy_from_slice(&state.buf[state.read_pos]);
            state.read_pos = (state.read_pos + 1) & state.mask;
        }
    }

    /// Drop queued sound when entering a menu or switching games.
    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        state.read_pos = state.write_pos;
    }
}

/// Bounded stereo signed-16-bit PCM ring buffer shared between the emulator
/// main loop and the Vita audio pump thread. Avoids f32 conversion and lets
/// silent frames skip locking entirely.
pub struct Pcm16Ring {
    state: std::sync::Mutex<Pcm16RingState>,
}

struct Pcm16RingState {
    buf: Box<[[i16; 2]]>,
    mask: usize,
    write_pos: usize,
    read_pos: usize,
}

impl Pcm16Ring {
    /// `frames_power_of_two` counts stereo pairs; one slot marks empty/full.
    pub fn new(frames_power_of_two: usize) -> Self {
        let cap = frames_power_of_two.max(2).next_power_of_two();
        Self {
            state: std::sync::Mutex::new(Pcm16RingState {
                buf: vec![[0; 2]; cap].into_boxed_slice(),
                mask: cap - 1,
                write_pos: 0,
                read_pos: 0,
            }),
        }
    }

    pub fn clear(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.read_pos = s.write_pos;
    }

    /// Push interleaved `[L, R, ...]` signed 16-bit samples. Drops excess pairs
    /// when full.
    pub fn push_stereo(&self, samples: &[i16]) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mask = s.mask;
        for pair in samples.chunks_exact(2) {
            let next = (s.write_pos + 1) & mask;
            if next == s.read_pos {
                break;
            }
            let pos = s.write_pos;
            s.buf[pos] = [pair[0], pair[1]];
            s.write_pos = next;
        }
    }

    /// Pop interleaved `[L, R, ...]` into `dst`, zero-filling any underrun tail.
    pub fn pop_stereo_into(&self, dst: &mut [i16]) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mask = s.mask;
        let mut written = 0;
        for pair in dst.chunks_exact_mut(2) {
            if s.read_pos == s.write_pos {
                break;
            }
            let pos = s.read_pos;
            let [l, r] = s.buf[pos];
            pair[0] = l;
            pair[1] = r;
            s.read_pos = (pos + 1) & mask;
            written += 2;
        }
        dst[written..].fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn ffi_layouts_match_vitasdk() {
        // Also compiled against the real SDK in vita/abi_check.c.
        assert_eq!(size_of::<SceCtrlData>(), 32);
        assert_eq!(offset_of!(SceCtrlData, buttons), 8);
        assert_eq!(offset_of!(SceCtrlData, lx), 12);
        assert_eq!(offset_of!(SceCtrlData, reserved), 28);
        assert_eq!(size_of::<SceTouchReport>(), 16);
        assert_eq!(offset_of!(SceTouchReport, x), 2);
        assert_eq!(offset_of!(SceTouchReport, info), 14);
        assert_eq!(size_of::<SceTouchData>(), 144);
        assert_eq!(offset_of!(SceTouchData, report_num), 12);
        assert_eq!(offset_of!(SceTouchData, report), 16);
        assert_eq!(size_of::<SceGxmTexture>(), 16);
        #[cfg(target_pointer_width = "32")]
        {
            assert_eq!(size_of::<SceDisplayFrameBuf>(), 24);
            assert_eq!(offset_of!(SceDisplayFrameBuf, p_base), 4);
            assert_eq!(offset_of!(SceDisplayFrameBuf, pitch), 8);
        }
    }

    #[test]
    fn pcm16_conversion_clips_and_handles_nonfinite() {
        let input = [f32::NEG_INFINITY, -2.0, -1.0, -0.5, 0.0, 0.5, 1.0, 2.0,
                     f32::INFINITY, f32::NAN];
        let mut pcm = [0i16; 10];
        convert_stereo_to_pcm16(&input, &mut pcm);
        assert_eq!(pcm, [i16::MIN, i16::MIN, i16::MIN, -16384, 0, 16384,
                         i16::MAX, i16::MAX, i16::MAX, 0]);
    }

    #[test]
    fn ring_preserves_pairs_on_full_wrap_and_underrun() {
        let ring = AudioRing::new(4); // three usable stereo frames
        ring.push_stereo(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        let mut out = [99.0; 4];
        ring.pop_stereo_into(&mut out);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);
        ring.push_stereo(&[9.0, 10.0, 11.0, 12.0]);
        let mut out = [99.0; 9];
        ring.pop_stereo_into(&mut out);
        assert_eq!(out, [5.0, 6.0, 9.0, 10.0, 11.0, 12.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn ring_clear_and_odd_input_do_not_replay_samples() {
        let ring = AudioRing::new(0);
        ring.push_stereo(&[1.0, 2.0, 3.0]);
        let mut out = [99.0; 3];
        ring.pop_stereo_into(&mut out);
        assert_eq!(out, [1.0, 2.0, 0.0]);
        ring.push_stereo(&[4.0, 5.0]);
        ring.clear();
        ring.pop_stereo_into(&mut out);
        assert_eq!(out, [0.0; 3]);
    }

    #[test]
    fn ring_safe_api_supports_multiple_threads() {
        let ring = std::sync::Arc::new(AudioRing::new(128));
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let ring = ring.clone();
                scope.spawn(move || {
                    for _ in 0..1000 { ring.push_stereo(&[1.0, -1.0]); }
                });
            }
            for _ in 0..2 {
                let ring = ring.clone();
                scope.spawn(move || {
                    for _ in 0..1000 {
                        let mut out = [0.0; 32];
                        ring.pop_stereo_into(&mut out);
                        for pair in out.chunks_exact(2) {
                            assert!(pair == [1.0, -1.0] || pair == [0.0, 0.0]);
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn row_copy_writes_exactly_the_flagged_rows() {
        let n = SCREEN_WIDTH * SCREEN_HEIGHT;
        let src: Vec<u32> = (0..n as u32).collect();
        let mut dst = vec![0u32; n];
        let mut rows = vec![false; SCREEN_HEIGHT];
        for y in [0, 1, 2, 100, 543] {
            rows[y] = true;
        }
        let copied = unsafe { copy_rows_to_scanout(&src, dst.as_mut_ptr(), Some(&rows)) };
        assert_eq!(copied, 5);
        for y in 0..SCREEN_HEIGHT {
            let row = y * SCREEN_WIDTH..(y + 1) * SCREEN_WIDTH;
            if rows[y] {
                assert_eq!(dst[row.clone()], src[row], "row {y} must be copied");
            } else {
                assert!(dst[row].iter().all(|p| *p == 0), "row {y} must be left alone");
            }
        }
        assert_eq!(unsafe { copy_rows_to_scanout(&src, dst.as_mut_ptr(), None) }, SCREEN_HEIGHT);
        assert_eq!(dst, src);
    }

    #[test]
    fn pcm16_ring_wraps_clears_and_zero_fills_underrun() {
        let ring = Pcm16Ring::new(4); // 3 usable stereo frames
        ring.push_stereo(&[10, 20, 30, 40, 50, 60, 70, 80]);
        let mut out = [99i16; 4];
        ring.pop_stereo_into(&mut out);
        assert_eq!(out, [10, 20, 30, 40]);
        ring.push_stereo(&[90, 100, 110, 120]);
        let mut out = [99i16; 8];
        ring.pop_stereo_into(&mut out);
        assert_eq!(out, [50, 60, 90, 100, 110, 120, 0, 0]);
        ring.push_stereo(&[1, 2]);
        ring.clear();
        ring.pop_stereo_into(&mut out);
        assert_eq!(out, [0; 8]);
    }

    #[test]
    fn host_framebuffer_exposes_full_native_surface() {
        let mut frame = FrameBuffer::new().unwrap();
        assert_eq!(frame.len(), SCREEN_WIDTH * SCREEN_HEIGHT);
        assert!(frame.iter().all(|pixel| *pixel == 0));
        frame[0] = 0xff12_3456;
        let ptr = frame.scanout_ptr().cast::<u32>();
        assert_eq!(unsafe { *ptr }, 0xff12_3456);
    }
}
