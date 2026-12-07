//! Main emulator orchestrator

use std::collections::VecDeque;

use anyhow::{bail, ensure, Result};

use crate::audio::Audio;
use crate::cheat::CheatEngine;
use crate::cpu::CpuWrapper;
use crate::debug::Debugger;
use crate::gam::GamFile;
use crate::input::{BbkKey, Input};
use crate::lcd::{Lcd, LcdOrientation, LcdRefreshMode, LcdTheme};
use crate::memory::Memory;
use crate::model::{BbkModel, MODEL_4980};
use crate::save::SaveState;

#[cfg(test)]
#[path = "graphics_state_tests.rs"]
mod graphics_state_tests;

/// Reason why the 6502 execution loop stopped (`Emulator::is_running` became `false`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// Normal idle state or explicit [`Emulator::stop`] call.
    None,
    /// Clean guest program exit via `BRK` (`0x00`).
    Brk,
    /// Unrecoverable 6502 fault (invalid/jam opcode returning 0 cycles).
    CpuFault { pc: u16, opcode: u8 },
}

/// Main emulator struct
pub struct Emulator {
    /// 6502 CPU (owns memory)
    pub cpu: CpuWrapper,
    /// LCD display
    pub lcd: Lcd,
    /// Input system
    pub input: Input,
    /// Audio system
    pub audio: Audio,
    /// Debugger
    pub debug: Debugger,
    /// Cheat engine
    pub cheat: CheatEngine,
    /// Current model
    model: &'static BbkModel,
    /// LCD display orientation
    lcd_orientation: LcdOrientation,
    /// LCD color theme
    lcd_theme: LcdTheme,
    /// Active LCD display refresh engine (`ClassicLcd` vs `VirtualDoubleBuffer`)
    lcd_refresh_mode: LcdRefreshMode,
    /// CPU clock rate multiplier (1.0 = normal speed)
    cpu_rate: f32,
    /// Timer clock rate multiplier (1.0 = normal speed)
    timer_rate: f32,
    /// Whether the emulator is running
    running: bool,
    /// Why the emulator most recently stopped running
    stop_reason: StopReason,
    /// Frame counter
    frame_count: u64,
    /// CPU cycles accumulated toward the next 400-cycle timer tick.
    timer_cycle_remainder: u32,
    /// Return points for compiler-runtime far calls handled by HLE.
    hle_far_calls: Vec<HleFarCall>,
    /// Fast-path switch for the per-instruction prologue.
    ///
    /// When true (default) `step()` skips the per-instruction debugger
    /// probes and syscall logging and only keeps the semantics-bearing
    /// checks (HLE far return, BRK = game exit). Breakpoint debugging
    /// tools can turn this off to restore the fully instrumented path.
    fast_step: bool,
    /// Ring buffer of recently executed program counters.
    ///
    /// Empty (and free) unless [`Emulator::start_pc_trace`] asked for one;
    /// it exists so a rare runaway jump can be replayed after the fact on a
    /// target where no interactive debugger is available.
    pc_trace: VecDeque<u16>,
    /// Capacity of `pc_trace`; zero means tracing is off.
    pc_trace_cap: usize,
    /// Opcode byte seen at each recorded PC, packed as `pc << 8 | opcode`.
    pc_trace_ops: VecDeque<u16>,
    /// Heap-backed LCD RAM snapshot + decoded pixels + settled RGB565 cache.
    /// Keeps `render_lcd_with_orientation` off 45 KiB stack buffers and skips
    /// bit decoding / ghosting entirely on static frames.
    lcd_ram_cache: Box<[u8; 0x0C00]>,
    lcd_ram_valid: bool,
    lcd_pixels: Box<[bool; 159 * 96]>,
    lcd_duty: Box<[u8; 159 * 96]>,
    subframe_vram: Box<[[u8; 0x0C00]; 4]>,
    subframe_count: u8,
    /// Clean VRAM snapshot captured when the guest enters `SYSCON` Halt (`ram[0x200] & 0x08 != 0`),
    /// held for up to 2 non-halted frames so multi-frame `Clear -> Draw` passes never flash blank.
    latched_vram: Box<[u8; 0x0C00]>,
    last_frame_end_vram: Box<[u8; 0x0C00]>,
    last_frame_end_valid: bool,
    latched_valid: bool,
    latched_age: u8,
    /// Virtual Double-Buffer VSync Frame Presenter state (used when
    /// `lcd_refresh_mode == LcdRefreshMode::VirtualDoubleBuffer`).
    vdb: VdbPresenter,
    lcd_rgb_cache: Box<[u16; 159 * 96]>,
    lcd_scratch: Box<[u16; 159 * 96]>,
    lcd_rgb_key: Option<(u16, u16, u8, LcdOrientation)>,
    /// Test only: step through the reference `mos6502` core instead.
    #[cfg(test)]
    reference_cpu: Option<Box<mos6502::cpu::CPU<Memory, mos6502::instruction::Nmos6502>>>,
    /// Test only: running hash of the registers after every instruction.
    #[cfg(test)]
    trace_hash: u64,
    #[cfg(test)]
    trace_steps: u64,
}

#[inline]
fn boxed_array<T: Copy, const N: usize>(val: T) -> Box<[T; N]> {
    let boxed: Box<[T]> = vec![val; N].into_boxed_slice();
    debug_assert_eq!(boxed.len(), N);
    // SAFETY: `boxed` has length `N`, matching `[T; N]`.
    unsafe { Box::from_raw(Box::into_raw(boxed) as *mut [T; N]) }
}

#[inline]
fn snapshot_live_vram(ram: &[u8], dst: &mut [u8; 0x0C00]) {
    dst.copy_from_slice(&ram[0x0400..0x1000]);
    dst[0] = ram[0x1000];
}

#[inline]
fn count_slice_ink(slice: &[u8]) -> u32 {
    let mut total = 0u32;
    let (prefix, words, suffix) = unsafe { slice.align_to::<u64>() };
    for &b in prefix {
        total += b.count_ones();
    }
    for &w in words {
        total += w.count_ones();
    }
    for &b in suffix {
        total += b.count_ones();
    }
    total
}

/// Count lit pixels across the 4 contiguous horizontal screen bands of BBK LCD RAM:
/// - `bands[0]`: `y = 0..=23`  (`vram[0x0540..0x0840]`)
/// - `bands[1]`: `y = 24..=47` (`vram[0x0240..0x0540]`)
/// - `bands[2]`: `y = 48..=65` (`ram[0x1000]` + `vram[0x0001..0x0240]`)
/// - `bands[3]`: `y = 66..=95` (`vram[0x0840..0x0C00]`)
#[inline]
fn count_live_vram_bands(ram: &[u8]) -> ([u32; 4], u32) {
    let base = &ram[0x0400..0x1000];
    let b0 = count_slice_ink(&base[0x0540..0x0840]);
    let b1 = count_slice_ink(&base[0x0240..0x0540]);
    let b2 = ram[0x1000].count_ones() + count_slice_ink(&base[0x0001..0x0240]);
    let b3 = count_slice_ink(&base[0x0840..0x0C00]);
    ([b0, b1, b2, b3], b0 + b1 + b2 + b3)
}

#[inline]
fn count_vram_buf_bands(vram: &[u8; 0x0C00]) -> ([u32; 4], u32) {
    let b0 = count_slice_ink(&vram[0x0540..0x0840]);
    let b1 = count_slice_ink(&vram[0x0240..0x0540]);
    let b2 = count_slice_ink(&vram[0x0000..0x0240]);
    let b3 = count_slice_ink(&vram[0x0840..0x0C00]);
    ([b0, b1, b2, b3], b0 + b1 + b2 + b3)
}

#[derive(Clone, Copy, Debug)]
struct ActiveCallGate {
    /// Expected 6502 stack pointer once `JSR $D2F6` returns via `RTS`.
    return_sp: u8,
    /// `Memory::vram_write_ops` snapshot at `CALL_GATE` entry.
    start_write_ops: u32,
    /// Guest CPU cycles elapsed inside this `CALL_GATE` call.
    elapsed_cycles: u32,
    /// True when this firmware call is a fullscreen or full-playfield VRAM blit.
    is_large_blit: bool,
}

/// Virtual Double-Buffer VSync Frame Presenter.
///
/// Treats live guest VRAM (`ram[0x0401..=0x1000]`) as an off-screen backbuffer,
/// stages completed frames into `staged_vram` upon multi-signal end-of-draw
/// detection (`SYSCON` Halt, fullscreen/playfield `CALL_GATE` blit completion,
/// or VRAM write-burst quiet windows with regional blanking protection), and
/// atomically flips `presented_vram` on 60 Hz VSync boundaries.
///
/// All timing budgets are measured in emulated 4 MHz 6502 CPU cycles rather than
/// host frames so multi-frame CJK/RPG redraws (`200,000..750,000` cycles across
/// 3..8 host frames) are never force-committed mid-draw.
struct VdbPresenter {
    presented_vram: Box<[u8; 0x0C00]>,
    presented_bands: [u32; 4],
    presented_ink: u32,
    presented_valid: bool,
    staged_vram: Box<[u8; 0x0C00]>,
    staged_bands: [u32; 4],
    staged_ink: u32,
    staged_ready: bool,
    /// Memoized `(bands, total_ink)` of live VRAM since the most recent VRAM store.
    /// Avoids re-scanning 3 KiB of VRAM across quiet batches on PSVita Cortex-A9.
    cached_live_bands: Option<([u32; 4], u32)>,
    last_write_ops: u32,
    last_mutation_ops: u32,
    dirty_since_commit: bool,
    /// Consecutive guest CPU cycles with zero VRAM write operations.
    quiet_cycles: u32,
    /// Remaining guest CPU cycles during which the game is treated as `SYSCON` Halt-paced.
    halt_paced_cycles: u32,
    /// Guest CPU cycles elapsed since the first uncommitted VRAM mutation of the current draw pass.
    uncommitted_cycles: u32,
    /// Currently executing top-level `CALL_GATE` (`$D2F6`) firmware OS call, if any.
    active_gate: Option<ActiveCallGate>,
    /// Set when a fullscreen/playfield `CALL_GATE` blit returns; commits after a short
    /// grace window (`POST_BLIT_QUIET_CYCLES`) unless follow-up overlay writes arrive.
    post_blit_pending: bool,
}

impl VdbPresenter {
    /// Post-blit grace window (`0.6 ms` at 4 MHz) after a fullscreen/playfield
    /// `SysPicture` / `SysPutBlock` returns to game code with zero follow-up VRAM writes.
    const POST_BLIT_QUIET_CYCLES: u32 = 2_400;
    /// Shorter VBlank post-blit settle (`0.15 ms` = ~150 instructions in game code) so a
    /// backbuffer blit that finishes right before 60 Hz VSync does not slip an extra frame.
    const VBLANK_POST_BLIT_QUIET_CYCLES: u32 = 600;
    /// Quiet window (`1.8 ms` at 4 MHz) confirming end-of-frame in non-halting busy-poll games.
    /// Cleanly above intra-draw `8.BIN` glyph/tile gaps (`<= 6,229` cycles) and below
    /// end-of-frame logic/poll gaps (`>= 8,584` cycles across `抗日小兵`/`大乱斗`/`魔塔`/`伏魔记`/`新仙剑`).
    const BUSY_QUIET_CYCLES: u32 = 7_200;
    /// Fallback quiet window (`12.0 ms` at 4 MHz) while `halt_paced_cycles > 0`.
    const HALT_FALLBACK_QUIET_CYCLES: u32 = 48_000;
    /// Quiet window (`40.0 ms` at 4 MHz) required in non-halted mode when a screen band
    /// suffered a >58% regional clear (e.g. dialog box cleared while Flash script decompresses
    /// for ~108,000 cycles before `SysPrintString` and `SYSCON` Halt).
    const REGIONAL_DROP_QUIET_CYCLES: u32 = 160_000;
    /// Undisturbed Halt settle (`4.0 ms` at 4 MHz) required when total or regional ink
    /// suddenly dropped (e.g. partial dialog clear vs genuinely sparse new scene).
    const SPARSE_HALT_SETTLE_CYCLES: u32 = 16_000;
    /// Quiet cycles (`40.0 ms` at 4 MHz) with zero VRAM writes required to confirm an
    /// intentional all-blank (`0` ink) screen transition without `SYSCON` Halt.
    const BLANK_SETTLE_CYCLES: u32 = 160_000;
    /// Duration (`175 ms` at 1.0x / `116 ms` at 1.5x) to retain Halt-paced status across
    /// multi-frame `SYSCON`-halted CJK scroll/dialog steps (`450,000..550,000` cycles),
    /// while decaying within a single `120 ms` key-repeat step once entering live gameplay.
    const HALT_PACED_TTL_CYCLES: u32 = 700_000;
    /// Continuous-draw cap (`~24 FPS` floor at 1.5x) for active non-halting gameplay
    /// when screen density is intact (no blanking or regional band wipe).
    const ACTIVE_MAX_DRAW_CYCLES: u32 = 250_000;
    /// Continuous-draw cap (`~130 ms` at 1.5x) after a regional band drop in non-halting mode
    /// so `Clear -> Decompress -> Draw` dialog boxes (~650k cycles) finish cleanly without
    /// locking sparse new rooms in a stale-frame loop.
    const DROP_MAX_DRAW_CYCLES: u32 = 780_000;
    /// Protected continuous-draw upper bound (`300 ms` at 1.0x / `200 ms` at 1.5x) used
    /// during `SYSCON`-paced multi-frame scrolling CJK scenes or initial boot draw.
    const MAX_CONTINUOUS_DRAW_CYCLES: u32 = 1_200_000;

    fn new() -> Self {
        Self {
            presented_vram: boxed_array(0),
            presented_bands: [0; 4],
            presented_ink: 0,
            presented_valid: false,
            staged_vram: boxed_array(0),
            staged_bands: [0; 4],
            staged_ink: 0,
            staged_ready: false,
            cached_live_bands: None,
            last_write_ops: 0,
            last_mutation_ops: 0,
            dirty_since_commit: false,
            quiet_cycles: 0,
            halt_paced_cycles: 0,
            uncommitted_cycles: 0,
            active_gate: None,
            post_blit_pending: false,
        }
    }

    fn reset(&mut self, write_ops: u32, mutation_ops: u32) {
        self.presented_bands = [0; 4];
        self.presented_ink = 0;
        self.presented_valid = false;
        self.staged_bands = [0; 4];
        self.staged_ink = 0;
        self.staged_ready = false;
        self.cached_live_bands = None;
        self.last_write_ops = write_ops;
        self.last_mutation_ops = mutation_ops;
        self.dirty_since_commit = false;
        self.quiet_cycles = 0;
        self.halt_paced_cycles = 0;
        self.uncommitted_cycles = 0;
        self.active_gate = None;
        self.post_blit_pending = false;
    }

    fn seed_from_vram(&mut self, src: &[u8; 0x0C00], write_ops: u32, mutation_ops: u32) {
        self.reset(write_ops, mutation_ops);
        self.presented_vram.copy_from_slice(src);
        let (bands, ink) = count_vram_buf_bands(src);
        self.presented_bands = bands;
        self.presented_ink = ink;
        self.presented_valid = true;
    }

    fn seed_from_ram(&mut self, ram: &[u8], write_ops: u32, mutation_ops: u32) {
        self.reset(write_ops, mutation_ops);
        snapshot_live_vram(ram, &mut self.presented_vram);
        let (bands, ink) = count_vram_buf_bands(&self.presented_vram);
        self.presented_bands = bands;
        self.presented_ink = ink;
        self.presented_valid = true;
    }

    #[inline]
    fn reference_bands(&self) -> ([u32; 4], u32) {
        if self.staged_ready {
            (self.staged_bands, self.staged_ink)
        } else if self.presented_valid {
            (self.presented_bands, self.presented_ink)
        } else {
            ([0; 4], 0)
        }
    }

    #[inline]
    fn live_bands_cached(&mut self, ram: &[u8]) -> ([u32; 4], u32) {
        if let Some(cached) = self.cached_live_bands {
            cached
        } else {
            let res = count_live_vram_bands(ram);
            self.cached_live_bands = Some(res);
            res
        }
    }

    /// True when live VRAM suffered either a >40% whole-screen ink drop (`ClearScreen`)
    /// or a >45% regional collapse in any populated horizontal band (e.g. clearing a
    /// bottom dialog box over a dense RPG map or wiping a top title banner mid-scroll).
    #[inline]
    fn is_sudden_ink_drop(&self, live_bands: &[u32; 4], live_ink: u32) -> bool {
        let (ref_bands, ref_ink) = self.reference_bands();
        if live_ink == 0 {
            return ref_ink > 0;
        }
        if ref_ink >= 48 && (live_ink as u64) * 10 < (ref_ink as u64) * 6 {
            return true;
        }
        let mut b = 0usize;
        while b < 4 {
            let rb = ref_bands[b];
            if rb >= 160 && (live_bands[b] as u64) * 20 < (rb as u64) * 11 {
                return true;
            }
            b += 1;
        }
        false
    }

    #[inline]
    fn in_large_blit(&self, now_in_picture: bool) -> bool {
        now_in_picture || self.active_gate.is_some_and(|g| g.is_large_blit)
    }

    /// Record entry into firmware `CALL_GATE` (`$D2F6`) from guest game code (`PC < $D000`),
    /// identifying fullscreen or full-playfield blits (`SysPicture` `$E78E`, `SysPutBlock` `$E87A`).
    #[inline]
    fn on_call_gate(&mut self, cpu: &CpuWrapper) {
        let sp = cpu.sp();
        let mem = cpu.memory();
        let ret = u16::from_le_bytes([
            mem.ram[0x100 | sp.wrapping_add(1) as usize],
            mem.ram[0x100 | sp.wrapping_add(2) as usize],
        ]);
        if ret >= 0xD000 {
            return;
        }
        if let Some(prev) = self.active_gate {
            let depth = prev.return_sp.wrapping_sub(sp);
            if depth <= 2 || depth > 0xC0 {
                if prev.is_large_blit {
                    self.post_blit_pending = true;
                }
                self.active_gate = None;
            } else {
                // Nested CALL_GATE from an IRQ handler inside an active syscall: preserve outer.
                return;
            }
        }
        let api = mem.read16(0x26);
        let args = mem.read16(0x28);
        let mut is_large_blit = false;
        if matches!(api, 0xE78E | 0xE87A)
            && args >= 0x0200
            && (args as usize + 3) <= crate::memory::RAM_SIZE
        {
            let ax = cpu.a();
            let b0 = mem.read(args);
            let b1 = mem.read(args + 1);
            let b2 = mem.read(args + 2);
            if ax < 160 && b1 < 160 && b0 < 96 && b2 < 96 {
                let w = ax.abs_diff(b1);
                let h = b0.abs_diff(b2);
                if w >= 112 && h >= 64 {
                    is_large_blit = true;
                }
            }
        }
        self.active_gate = Some(ActiveCallGate {
            return_sp: sp.wrapping_add(2),
            start_write_ops: mem.vram_write_ops,
            elapsed_cycles: 0,
            is_large_blit,
        });
    }

    #[inline]
    fn stage_live(&mut self, ram: &[u8], live_bands: [u32; 4], live_ink: u32) {
        snapshot_live_vram(ram, &mut self.staged_vram);
        self.staged_bands = live_bands;
        self.staged_ink = live_ink;
        self.staged_ready = true;
        self.dirty_since_commit = false;
        self.uncommitted_cycles = 0;
        self.post_blit_pending = false;
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn on_step(
        &mut self,
        ram: &[u8],
        cycles: u32,
        pc: u16,
        sp: u8,
        status: u8,
        was_halted: bool,
        now_halted: bool,
        was_in_picture: bool,
        now_in_picture: bool,
        write_ops: u32,
        mutation_ops: u32,
    ) {
        if write_ops != self.last_write_ops {
            self.last_write_ops = write_ops;
            self.quiet_cycles = 0;
            self.post_blit_pending = false;
            self.cached_live_bands = None;
            if mutation_ops != self.last_mutation_ops {
                self.last_mutation_ops = mutation_ops;
                self.dirty_since_commit = true;
            }
        } else {
            self.quiet_cycles = self.quiet_cycles.saturating_add(cycles);
        }

        if let Some(mut gate) = self.active_gate {
            gate.elapsed_cycles = gate.elapsed_cycles.saturating_add(cycles);
            if !gate.is_large_blit && write_ops.wrapping_sub(gate.start_write_ops) >= 960 {
                gate.is_large_blit = true;
            }
            let depth = gate.return_sp.wrapping_sub(sp);
            let returned = depth == 0
                || depth > 0xC0
                || ((0x0400..0xD000).contains(&pc) && depth <= 4 && (status & 0x04 == 0));
            if returned || gate.elapsed_cycles >= 350_000 {
                if returned && gate.is_large_blit {
                    self.post_blit_pending = true;
                }
                self.active_gate = None;
            } else {
                self.active_gate = Some(gate);
            }
        }

        if self.dirty_since_commit {
            self.uncommitted_cycles = self.uncommitted_cycles.saturating_add(cycles);
        }

        if was_halted || now_halted {
            self.halt_paced_cycles = Self::HALT_PACED_TTL_CYCLES;
        } else if self.halt_paced_cycles > 0 {
            self.halt_paced_cycles = self.halt_paced_cycles.saturating_sub(cycles);
        }

        // Signal 1a: Verified vertical-bitmap `SysPicture(0, 0, 158, 95)` atomic completion.
        if was_in_picture && !now_in_picture {
            let (bands, live_ink) = self.live_bands_cached(ram);
            self.stage_live(ram, bands, live_ink);
            return;
        }
        if self.in_large_blit(now_in_picture) || !self.dirty_since_commit {
            return;
        }

        // Signal 1b: Standard horizontal `CALL_GATE` fullscreen/playfield blit (`$E78E` / `$E87A`)
        // returned to game code with no follow-up overlay writes during the post-blit grace window.
        if self.post_blit_pending {
            let post_quiet_ready = (self.active_gate.is_none()
                && self.quiet_cycles >= Self::POST_BLIT_QUIET_CYCLES)
                || self.quiet_cycles >= Self::BUSY_QUIET_CYCLES;
            if post_quiet_ready {
                self.post_blit_pending = false;
                let (bands, live_ink) = self.live_bands_cached(ram);
                if live_ink > 0 && !self.is_sudden_ink_drop(&bands, live_ink) {
                    self.stage_live(ram, bands, live_ink);
                    return;
                }
            }
        }

        // Signal 2: Intentional all-blank or permanently cleared band settled across >= 40 ms.
        if self.quiet_cycles >= Self::BLANK_SETTLE_CYCLES {
            let (bands, live_ink) = self.live_bands_cached(ram);
            self.stage_live(ram, bands, live_ink);
            return;
        }

        // Signal 3: `SYSCON` Halt commit (immediate when ink density is normal;
        // brief 4 ms undisturbed Halt settle after regional/global ink drop).
        if now_halted {
            if !was_halted || self.quiet_cycles >= Self::SPARSE_HALT_SETTLE_CYCLES {
                let (bands, live_ink) = self.live_bands_cached(ram);
                if live_ink > 0
                    && (!self.is_sudden_ink_drop(&bands, live_ink)
                        || self.quiet_cycles >= Self::SPARSE_HALT_SETTLE_CYCLES)
                {
                    self.stage_live(ram, bands, live_ink);
                }
            }
            return;
        }

        // Signal 4: VRAM write-burst quiet window for busy-polling games that
        // poll keyboard/timers in a loop without invoking `SYSCON` Halt.
        let quiet_threshold = if self.halt_paced_cycles == 0 {
            Self::BUSY_QUIET_CYCLES
        } else {
            Self::HALT_FALLBACK_QUIET_CYCLES
        };
        if self.quiet_cycles >= quiet_threshold {
            let (bands, live_ink) = self.live_bands_cached(ram);
            if live_ink > 0
                && (!self.is_sudden_ink_drop(&bands, live_ink)
                    || self.quiet_cycles >= Self::REGIONAL_DROP_QUIET_CYCLES)
            {
                self.stage_live(ram, bands, live_ink);
            }
        }
    }

    fn on_vblank(&mut self, ram: &[u8], frame_had_writes: bool, now_in_picture: bool) {
        let in_blit = self.in_large_blit(now_in_picture);
        if self.dirty_since_commit && !in_blit {
            let (bands, live_ink) = self.live_bands_cached(ram);
            let drop = self.is_sudden_ink_drop(&bands, live_ink);
            if self.post_blit_pending
                && self.active_gate.is_none()
                && self.quiet_cycles >= Self::VBLANK_POST_BLIT_QUIET_CYCLES
                && live_ink > 0
                && !drop
            {
                self.stage_live(ram, bands, live_ink);
            } else {
                let max_draw_cycles = if self.halt_paced_cycles > 0 || self.presented_ink < 64 {
                    Self::MAX_CONTINUOUS_DRAW_CYCLES
                } else if drop {
                    Self::DROP_MAX_DRAW_CYCLES
                } else {
                    Self::ACTIVE_MAX_DRAW_CYCLES
                };
                if self.uncommitted_cycles >= max_draw_cycles {
                    self.stage_live(ram, bands, live_ink);
                }
            }
        } else if !self.dirty_since_commit {
            self.uncommitted_cycles = 0;
        }

        // Atomic VSync pointer swap (`staged_vram` -> `presented_vram`).
        if self.staged_ready {
            std::mem::swap(&mut self.presented_vram, &mut self.staged_vram);
            self.presented_bands = self.staged_bands;
            self.presented_ink = self.staged_ink;
            self.presented_valid = true;
            self.staged_ready = false;
        } else if !self.presented_valid && !in_blit {
            let (bands, live_ink) = self.live_bands_cached(ram);
            if !frame_had_writes || live_ink > 0 {
                snapshot_live_vram(ram, &mut self.presented_vram);
                self.presented_bands = bands;
                self.presented_ink = live_ink;
                self.presented_valid = true;
                self.dirty_since_commit = false;
                self.uncommitted_cycles = 0;
            }
        }
    }
}

struct HleFarCall {
    return_pc: u16,
    banks: [u32; 4],
}

const HLE_FAR_RETURN: u16 = 0x02F0;

impl Emulator {
    /// Create a new emulator instance
    pub fn new(model: &'static BbkModel) -> Self {
        let audio = Audio::new(44100);
        let memory = Memory::new();
        let cpu = CpuWrapper::new(memory);

        Self {
            cpu,
            lcd: Lcd::new(),
            input: Input::new(),
            audio,
            debug: Debugger::new(),
            cheat: CheatEngine::new(),
            model,
            lcd_orientation: LcdOrientation::Portrait,
            lcd_theme: LcdTheme::GREY,
            lcd_refresh_mode: LcdRefreshMode::ClassicLcd,
            cpu_rate: 1.0,
            timer_rate: 1.0,
            running: false,
            stop_reason: StopReason::None,
            frame_count: 0,
            timer_cycle_remainder: 0,
            hle_far_calls: Vec::new(),
            fast_step: true,
            pc_trace: VecDeque::new(),
            pc_trace_cap: 0,
            pc_trace_ops: VecDeque::new(),
            lcd_ram_cache: boxed_array(0),
            lcd_ram_valid: false,
            lcd_pixels: boxed_array(false),
            lcd_duty: boxed_array(0),
            subframe_vram: boxed_array([0u8; 0x0C00]),
            subframe_count: 0,
            latched_vram: boxed_array(0),
            last_frame_end_vram: boxed_array(0),
            last_frame_end_valid: false,
            latched_valid: false,
            latched_age: 0,
            vdb: VdbPresenter::new(),
            lcd_rgb_cache: boxed_array(0),
            lcd_scratch: boxed_array(0),
            lcd_rgb_key: None,
            #[cfg(test)]
            reference_cpu: None,
            #[cfg(test)]
            trace_hash: 0,
            #[cfg(test)]
            trace_steps: 0,
        }
    }

    /// Allocate a new emulator directly on the heap (avoids placing `Emulator`
    /// on the caller's stack on memory-constrained targets like PSVita).
    pub fn new_boxed(model: &'static BbkModel) -> Box<Self> {
        Box::new(Self::new(model))
    }

    /// Create emulator with default model (A4980)
    pub fn new_default() -> Self {
        Self::new(&MODEL_4980)
    }
}

impl Default for Emulator {
    fn default() -> Self {
        Self::new(&MODEL_4980)
    }
}

impl Emulator {
    /// Load a GAM file
    pub fn load_gam(&mut self, data: &[u8]) -> Result<()> {
        let gam = GamFile::parse(data)?;
        log::info!(
            "Loading game: {} (entry: 0x{:04X})",
            gam.name(),
            gam.entry_point
        );

        ensure!(self.cpu.memory().rom_e.is_some(), "OS ROM E.BIN is required; HLE boot is not implemented");
        // A new game must not inherit RAM, bank selectors, CPU flags or timers.
        // Keep the SRAM window so frontends can restore it before OS startup.
        self.running = false;
        self.stop_reason = StopReason::None;
        self.frame_count = 0;
        self.timer_cycle_remainder = 0;
        self.hle_far_calls.clear();
        let repeat_interval = self.input.min_repeat_interval();
        self.input = Input::new();
        self.input.set_min_repeat_interval(repeat_interval);
        self.cpu.memory_mut().reset_game();
        self.cpu.memory_mut().init();
        self.lcd_ram_valid = false;
        self.subframe_count = 0;
        self.latched_valid = false;
        self.latched_age = 0;
        self.last_frame_end_valid = false;
        let (w_ops, m_ops) = {
            let mem = self.cpu.memory();
            (mem.vram_write_ops, mem.vram_mutation_ops)
        };
        self.vdb.reset(w_ops, m_ops);
        // Stage cartridge payload + FAT headers in Flash BEFORE `run_os_init()` so the
        // BBK OS Flash filesystem scan at boot sees the exact live directory & occupied sectors.
        let flash_offset = 0xD000;
        let game_data = &gam.data;
        let end = (flash_offset + game_data.len()).min(self.cpu.memory().flash.len());
        self.cpu.memory_mut().flash[flash_offset..end]
            .copy_from_slice(&game_data[..end - flash_offset]);
        self.cpu.memory_mut().set_gam_flash_end(end);

        let sys_hdr = [
            0xC0u8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
            0x00, 0x2F,
        ];
        let mut gam_hdr = [0u8; 16];
        gam_hdr[0] = 0xD0;
        gam_hdr[1] = 0x00;
        gam_hdr[2..12].copy_from_slice(&gam.info);
        let size = game_data.len();
        gam_hdr[12] = (size & 0xFF) as u8;
        gam_hdr[13] = ((size >> 8) & 0xFF) as u8;
        gam_hdr[14] = ((size >> 16) & 0xFF) as u8;
        gam_hdr[15] = 0x3D;

        let flash_base = 0x8000;
        self.cpu.memory_mut().flash[flash_base..flash_base + 16].copy_from_slice(&sys_hdr);
        self.cpu.memory_mut().flash[flash_base + 16..flash_base + 32].copy_from_slice(&gam_hdr);
        self.cpu.memory_mut().refresh_pages();

        self.lcd_rgb_key = None;
        self.lcd.clear();
        self.cpu.power_on();
        self.cpu.reset();
        self.run_os_init()?;

        // Setup bank mappings
        self.cpu.memory_mut().set_bank(0x5, 0x20D);
        self.cpu.memory_mut().set_bank(0x6, 0x20E);
        self.cpu.memory_mut().set_bank(0x7, 0x20F);
        self.cpu.memory_mut().set_bank(0x8, 0x210);

        let data_bank = 0x20D + (gam.data_offset >> 12);
        self.cpu.memory_mut().set_bank(0x9, data_bank);
        self.cpu.memory_mut().set_bank(0xA, data_bank + 1);
        self.cpu.memory_mut().set_bank(0xB, data_bank + 2);
        self.cpu.memory_mut().set_bank(0xC, data_bank + 3);

        // The upstream code poked an 8-byte "save area" signature at
        // `flash_base + save_base + 0xF8` (0xF0F8 for A4980, 0x100F8 for
        // A4988).  That address is inside the game payload window that starts
        // at 0xD000, so for games whose loadable image is longer than 0x20F8
        // bytes the poke overwrites live code.  魔塔 is one of them: the bytes
        // it clobbered are the tail of its flash-write helper, which then runs
        // into `02 02 ...` (an NMOS JAM opcode our CPU steps over) and jumps
        // into zeroed RAM, where a BRK ends the "game".  The signature is not
        // read back by anything we emulate, so it is not written at all.

        // Set system control
        self.cpu.memory_mut().write(0x2029, 0x0D);
        self.cpu.memory_mut().write(0x202A, 0x02);

        // Push BRK exit handler address onto stack
        let sp = self.cpu.sp();
        self.cpu.memory_mut().ram[0x100 | sp as usize] = 0x02;
        self.cpu.memory_mut().ram[0x100 | sp.wrapping_sub(1) as usize] = 0x60;
        self.cpu.set_sp(sp.wrapping_sub(2));
        self.cpu.set_pc(gam.entry_point);

        // Debug: check what's at the entry point
        let entry_opcode = self.cpu.memory().read(gam.entry_point);
        log::info!(
            "Entry point 0x{:04X} opcode: 0x{:02X}",
            gam.entry_point,
            entry_opcode
        );

        // Debug: check bank mapping
        let bank5 = self.cpu.memory().bank_switch.banks[5];
        log::info!("Bank 5 mapped to: 0x{:04X}", bank5);

        // Debug: check flash content at expected location
        let flash_offset = 0xD000 + (gam.entry_point & 0x0FFF) as usize;
        if flash_offset < self.cpu.memory().flash.len() {
            log::info!(
                "Flash[0x{:04X}] = 0x{:02X}",
                flash_offset,
                self.cpu.memory().flash[flash_offset]
            );
        }

        // Debug: check physical address translation
        let paddr = self.cpu.memory().bank_switch.translate(gam.entry_point);
        log::info!(
            "Physical address for 0x{:04X}: 0x{:08X}",
            gam.entry_point,
            paddr
        );

        // Debug: check read_physical
        let read_result = self.cpu.memory().read_physical(paddr);
        log::info!("read_physical(0x{:08X}) = 0x{:02X}", paddr, read_result);

        self.running = true;
        log::info!(
            "Game loaded, starting execution at 0x{:04X}",
            gam.entry_point
        );

        Ok(())
    }

    /// Load font ROM (8.BIN) - optional
    pub fn load_rom_8(&mut self, data: &[u8]) {
        self.cpu.memory_mut().load_rom_8(data);
        log::info!("Font ROM loaded ({} bytes)", data.len());
    }

    /// Load OS ROM (E.BIN) - optional, for LLE fallback
    pub fn load_rom_e(&mut self, data: &[u8]) {
        self.cpu.memory_mut().load_rom_e(data);
        log::info!("OS ROM loaded ({} bytes)", data.len());
    }

    /// Run OS initialization sequence
    /// This runs the OS code at 0x350 until _MTCT register becomes 0xFE
    pub fn run_os_init(&mut self) -> Result<()> {
        log::info!("Running OS initialization...");

        // Set PC to OS entry point
        self.cpu.set_pc(0x350);

        // Run until _MTCT becomes 0xFE
        let mut max_cycles = 10_000_000; // Safety limit
        while max_cycles > 0 {
            let cycles = self.cpu_step();
            ensure!(cycles != 0, "OS initialization encountered an unsupported instruction");
            max_cycles -= cycles as i64;

            // Check if OS init is complete
            let mtct = self.cpu.memory().ram[0x22B]; // _MTCT register
            if mtct == 0xFE {
                log::info!("OS initialization complete");
                return Ok(());
            }
        }

        bail!("OS initialization timed out");
    }

    /// Run one frame (~16.67ms at 60fps)
    pub fn run_frame(&mut self) {
        // Apply cheats at the start of each frame
        if self.cheat.has_active_cheats() {
            let (ram, flash) = self.cpu.memory_mut().get_ram_and_flash();
            self.cheat.apply_cheats(ram, flash);
        }

        // BBK runs at 4MHz, 60fps = 66666.67 cycles per frame
        // Apply CPU rate multiplier
        let cycles_per_frame = (4_000_000.0 / 60.0 * self.cpu_rate) as u32;
        let mut cycles_run = 0u32;

        // Calculate timer step based on timer rate
        // Timer ticks every 400 CPU cycles at normal speed
        let timer_step = (400.0 / self.timer_rate) as u32;

        let base_batch = self.fast_step && self.pc_trace_cap == 0;
        #[cfg(test)]
        let base_batch = base_batch && self.reference_cpu.is_none();

        let mut next_slice = 0usize;
        let slice_thresholds = [
            cycles_per_frame / 4,
            cycles_per_frame / 2,
            (cycles_per_frame * 3) / 4,
            cycles_per_frame,
        ];
        let mut frame_saw_halt = false;
        let use_vdb = self.lcd_refresh_mode == LcdRefreshMode::VirtualDoubleBuffer;
        let frame_start_write_ops = self.cpu.memory().vram_write_ops;

        while cycles_run < cycles_per_frame && self.running {
            let halted = self.cpu.memory().ram[0x200] & 0x08 != 0;
            let was_in_picture = self.cpu.memory().picture_read.is_some();
            if halted && !frame_saw_halt {
                if !use_vdb {
                    let ram = &self.cpu.memory().ram;
                    self.latched_vram.copy_from_slice(&ram[0x0400..0x1000]);
                    self.latched_vram[0] = ram[0x1000];
                    self.latched_valid = true;
                    self.latched_age = 0;
                }
                frame_saw_halt = true;
            }
            let cycles = if halted {
                400
            } else if base_batch
                && self.hle_far_calls.is_empty()
                && self.cpu.memory().picture_read.is_none()
            {
                let rem_frame = cycles_per_frame - cycles_run;
                let rem_timer = timer_step.saturating_sub(self.timer_cycle_remainder).max(1);
                let budget = rem_frame.min(rem_timer);
                let mem = self.cpu.memory();
                let check_irq = ((mem.ram[0x04] & mem.ram[0x23A] & 0x83)
                    | (mem.ram[0x05] & mem.ram[0x23B] & 0xEF))
                    != 0;
                if check_irq && (self.cpu.status() & 0x04) == 0 {
                    // Unmasked IRQ already pending: run one instruction then service it.
                    self.step()
                } else {
                    self.cpu.memory_mut().irq_masked_pending = check_irq;
                    #[cfg(test)]
                    let (done, stop) = self.cpu.run_fast_batch(
                        budget,
                        &mut self.trace_hash,
                        &mut self.trace_steps,
                    );
                    #[cfg(not(test))]
                    let (done, stop) = self.cpu.run_fast_batch(budget);
                    self.cpu.memory_mut().irq_masked_pending = false;
                    match stop {
                        crate::cpu::BatchStop::Budget => done,
                        crate::cpu::BatchStop::Break => {
                            self.handle_interrupts();
                            done
                        }
                        crate::cpu::BatchStop::SlowPage => {
                            let s = self.step();
                            if s == 0 { 0 } else { done + s }
                        }
                        crate::cpu::BatchStop::Brk
                        | crate::cpu::BatchStop::CallGate
                        | crate::cpu::BatchStop::InvalidOp => {
                            if done > 0 {
                                done
                            } else {
                                self.step()
                            }
                        }
                    }
                }
            } else {
                self.step()
            };
            if cycles == 0 {
                let fault_pc = self.cpu.pc();
                let fault_op = self.cpu.memory().read(fault_pc);
                log::error!(
                    "CPU made no progress at 0x{:04X} (opcode 0x{:02X}); stopping",
                    fault_pc,
                    fault_op
                );
                self.stop_reason = StopReason::CpuFault {
                    pc: fault_pc,
                    opcode: fault_op,
                };
                self.running = false;
                break;
            }
            let now_halted = self.cpu.memory().ram[0x200] & 0x08 != 0;
            if !halted && now_halted {
                if !use_vdb {
                    let ram = &self.cpu.memory().ram;
                    self.latched_vram.copy_from_slice(&ram[0x0400..0x1000]);
                    self.latched_vram[0] = ram[0x1000];
                    self.latched_valid = true;
                    self.latched_age = 0;
                }
                frame_saw_halt = true;
            }
            cycles_run += cycles;
            // One instruction is a handful of cycles against a 400-cycle tick,
            // so this is a compare almost every time. It used to be `/` and
            // `%` by a runtime divisor: Cortex-A9 has no hardware divide, so
            // that was two library calls per emulated instruction - a cost that
            // only shows once a game stops halting, i.e. while the player moves.
            self.timer_cycle_remainder += cycles;
            if self.timer_cycle_remainder >= timer_step {
                let mut ticks = 0u32;
                while self.timer_cycle_remainder >= timer_step {
                    self.timer_cycle_remainder -= timer_step;
                    ticks += 1;
                }
                self.cpu.memory_mut().update_timers(ticks);
            }
            if use_vdb {
                let (pc, sp, status) = (self.cpu.pc(), self.cpu.sp(), self.cpu.status());
                let mem = self.cpu.memory();
                self.vdb.on_step(
                    &mem.ram,
                    cycles,
                    pc,
                    sp,
                    status,
                    halted,
                    mem.ram[0x200] & 0x08 != 0,
                    was_in_picture,
                    mem.picture_read.is_some(),
                    mem.vram_write_ops,
                    mem.vram_mutation_ops,
                );
            } else {
                while next_slice < 4 && cycles_run >= slice_thresholds[next_slice] {
                    let ram = &self.cpu.memory().ram;
                    self.subframe_vram[next_slice].copy_from_slice(&ram[0x0400..0x1000]);
                    self.subframe_vram[next_slice][0] = ram[0x1000];
                    next_slice += 1;
                }
            }
        }
        if self.running {
            if use_vdb {
                let mem = self.cpu.memory();
                let frame_had_writes = mem.vram_write_ops != frame_start_write_ops;
                self.vdb.on_vblank(
                    &mem.ram,
                    frame_had_writes,
                    mem.picture_read.is_some(),
                );
                self.subframe_count = 0;
            } else {
                let ram = &self.cpu.memory().ram;
                while next_slice < 4 {
                    self.subframe_vram[next_slice].copy_from_slice(&ram[0x0400..0x1000]);
                    self.subframe_vram[next_slice][0] = ram[0x1000];
                    next_slice += 1;
                }
                self.subframe_count = 4;
                if !frame_saw_halt && self.latched_valid {
                    self.latched_age = self.latched_age.saturating_add(1);
                    if self.latched_age > 2 {
                        self.latched_valid = false;
                    }
                }
            }
        } else {
            self.subframe_count = 0;
            self.latched_valid = false;
            let mem = self.cpu.memory();
            self.vdb.reset(mem.vram_write_ops, mem.vram_mutation_ops);
        }
        {
            let ram = &self.cpu.memory().ram;
            self.last_frame_end_vram.copy_from_slice(&ram[0x0400..0x1000]);
            self.last_frame_end_vram[0] = ram[0x1000];
            self.last_frame_end_valid = true;
        }

        // Update RTC once per second (every 60 frames)
        if self.frame_count.is_multiple_of(60) {
            self.cpu.memory_mut().update_rtc();
        }

        self.frame_count += 1;
    }

    /// Execute a single CPU step
    fn step(&mut self) -> u32 {
        crate::graphics_compat::prepare(&mut self.cpu);
        let pc = self.cpu.pc();
        if self.lcd_refresh_mode == LcdRefreshMode::VirtualDoubleBuffer
            && pc == crate::graphics_compat::CALL_GATE
        {
            self.vdb.on_call_gate(&self.cpu);
        }

        if self.pc_trace_cap != 0 {
            if self.pc_trace.len() == self.pc_trace_cap {
                self.pc_trace.pop_front();
                self.pc_trace_ops.pop_front();
            }
            self.pc_trace.push_back(pc);
            let opcode = self.cpu.memory().read(pc) as u16;
            self.pc_trace_ops.push_back(opcode);
        }

        if pc == HLE_FAR_RETURN {
            if let Some(call) = self.hle_far_calls.pop() {
                for (index, bank) in call.banks.into_iter().enumerate() {
                    self.cpu.memory_mut().set_bank(5 + index as u8, bank);
                }
                self.cpu.set_pc(call.return_pc);
                return 1;
            }
        }

        // Check for BRK instruction (game exit). The BRK stack layout is
        // only inspected for logging, so the fast path just checks the
        // opcode and stops like the instrumented path does.
        let opcode = self.cpu.memory().read(pc);
        if opcode == 0x00 {
            if !self.fast_step {
                let sp = self.cpu.sp();
                let ret_lo = self.cpu.memory().read(0x100 | (sp.wrapping_add(1) as u16));
                let ret_hi = self.cpu.memory().read(0x100 | (sp.wrapping_add(2) as u16));
                let ret_addr = ret_lo as u16 | (ret_hi as u16) << 8;
                log::info!(
                    "BRK at 0x{:04X} SP=0x{:02X} ret=0x{:04X}, game exiting",
                    pc,
                    sp,
                    ret_addr
                );
            }
            self.stop_reason = StopReason::Brk;
            self.running = false;
            return 1;
        }

        if self.fast_step {
            // IRQ checks are semantics, not debug instrumentation. Sparse polls can
            // alias a CLI/SEI loop forever and silently lose enabled interrupts.
            let cycles = self.step_cpu_fetched(opcode);
            self.handle_interrupts();
            cycles
        } else {
            // Instrumented legacy path: breakpoint + syscall logging and
            // interrupt handling after every instruction.
            if self.debug.has_breakpoint(pc) {
                log::info!("Breakpoint hit at 0x{:04X}", pc);
                self.debug.set_stepping(true);
            }

            // Check for JSR instruction - potential syscall
            if opcode == 0x20 {
                let target = self.cpu.memory().read16(pc.wrapping_add(1));
                if target >= 0xD000 {
                    log::info!(
                        "OS call caller=0x{pc:04X} target=0x{target:04X} A={:02X} X={:02X} Y={:02X}",
                        self.cpu.a(),
                        self.cpu.x(),
                        self.cpu.y()
                    );
                }

                // Other JSR calls execute normally
            }

            // Execute the instruction normally
            let cycles = self.step_cpu();

            // Handle interrupts
            self.handle_interrupts();

            cycles
        }
    }

    /// One CPU instruction. Tests can route it through the reference core.
    #[inline(always)]
    fn cpu_step(&mut self) -> u32 {
        #[cfg(test)]
        {
            let cycles = match self.reference_cpu.as_mut() {
                Some(r) => {
                    // Same Memory, moved in and out (only Vec headers move).
                    std::mem::swap(self.cpu.memory_mut(), &mut r.memory);
                    r.registers.program_counter = self.cpu.pc();
                    r.registers.accumulator = self.cpu.a();
                    r.registers.index_x = self.cpu.x();
                    r.registers.index_y = self.cpu.y();
                    r.registers.stack_pointer.0 = self.cpu.sp();
                    r.registers.status =
                        mos6502::registers::Status::from_bits_truncate(self.cpu.status());
                    r.cycles = self.cpu.cycles();
                    let before = r.cycles;
                    if let Some(d) = r.fetch_next_and_decode() {
                        r.execute_instruction(d);
                    }
                    self.cpu.set_pc(r.registers.program_counter);
                    self.cpu.set_a(r.registers.accumulator);
                    self.cpu.set_x(r.registers.index_x);
                    self.cpu.set_y(r.registers.index_y);
                    self.cpu.set_sp(r.registers.stack_pointer.0);
                    self.cpu.set_status(r.registers.status.bits());
                    self.cpu.set_cycles(r.cycles);
                    std::mem::swap(self.cpu.memory_mut(), &mut r.memory);
                    (r.cycles - before) as u32
                }
                None => self.cpu.step(),
            };
            return self.trace_after(cycles);
        }
        #[cfg(not(test))]
        self.cpu.step()
    }

    #[cfg(test)]
    fn trace_after(&mut self, cycles: u32) -> u32 {
        {
            let regs = (self.cpu.pc() as u64) << 40
                | (self.cpu.a() as u64) << 32
                | (self.cpu.x() as u64) << 24
                | (self.cpu.y() as u64) << 16
                | (self.cpu.sp() as u64) << 8
                | self.cpu.status() as u64;
            self.trace_hash = (self.trace_hash ^ regs ^ (self.cpu.cycles() << 48))
                .wrapping_mul(0x100_0000_01B3)
                .rotate_left(29);
            self.trace_steps += 1;
        }
        cycles
    }

    /// `step_cpu` reusing the opcode the BRK check already read.
    ///
    /// The core's own fetch is `Memory::get_byte(pc)`. That equals the plain
    /// `read(pc)` done for the BRK check, with no side effect, when both of
    /// these hold:
    /// - `pc` is above the DATA1..DATA4 channel registers (0x00..=0x03),
    ///   whose reads auto-increment;
    /// - the picture-compat view is off. `prepare` cleared it before the
    ///   BRK read, and `enable_source_read` may have turned it on since.
    ///
    /// Nothing writes memory in between. Otherwise the core fetches again.
    #[inline]
    fn step_cpu_fetched(&mut self, opcode: u8) -> u32 {
        crate::graphics_compat::enable_source_read(&mut self.cpu);
        let reuse = self.cpu.pc() > crate::memory::registers::DATA4
            && !self.cpu.memory().picture_read_enabled;
        #[cfg(test)]
        let cycles = if reuse && self.reference_cpu.is_none() {
            let c = self.cpu.step_with_opcode(opcode);
            self.trace_after(c)
        } else {
            self.cpu_step()
        };
        #[cfg(not(test))]
        let cycles = {
            let op = if reuse {
                opcode
            } else {
                let pc = self.cpu.pc();
                self.cpu.memory_mut().get_byte(pc)
            };
            self.cpu.step_with_opcode(op)
        };
        self.cpu.memory_mut().picture_read_enabled = false;
        cycles
    }

    fn step_cpu(&mut self) -> u32 {
        crate::graphics_compat::enable_source_read(&mut self.cpu);
        let cycles = self.cpu_step();
        // Never let the transient firmware view leak into IRQ entry, debug or UI.
        self.cpu.memory_mut().picture_read_enabled = false;
        cycles
    }

    /// Toggle the fast execution path (default: enabled).
    ///
    /// Disabling restores the per-instruction debugger probes and the
    /// OS-call logging used by the desktop debug tooling.
    pub fn set_fast_step(&mut self, enabled: bool) {
        self.fast_step = enabled;
    }

    /// Whether the fast execution path is enabled.
    pub fn fast_step(&self) -> bool {
        self.fast_step
    }

    /// Begin recording the last `capacity` program counters.
    ///
    /// Cheap per-instruction (one push, one pop) and off by default; the
    /// trace is a debugging aid for runaway jumps, not a feature of the
    /// emulation itself.
    pub fn start_pc_trace(&mut self, capacity: usize) {
        self.pc_trace = VecDeque::with_capacity(capacity.min(1 << 20));
        self.pc_trace_cap = capacity.min(1 << 20);
    }

    /// Stop recording and drop what was recorded.
    pub fn stop_pc_trace(&mut self) {
        self.pc_trace.clear();
        self.pc_trace_cap = 0;
    }

    /// Recently executed program counters, oldest first.
    pub fn pc_trace(&self) -> impl Iterator<Item = u16> + '_ {
        self.pc_trace.iter().copied()
    }

    /// Opcode byte fetched at each traced program counter, oldest first.
    pub fn pc_trace_opcodes(&self) -> impl Iterator<Item = u8> + '_ {
        self.pc_trace_ops.iter().map(|v| *v as u8)
    }

    fn handle_interrupts(&mut self) {
        if self.cpu.status() & 0x04 != 0 {
            return;
        }
        let isr = self.cpu.memory().ram[0x04]; // ISR register
        let ier = self.cpu.memory().ram[0x23A]; // IER register
        let tisr = self.cpu.memory().ram[0x05]; // TISR register
        let tier = self.cpu.memory().ram[0x23B]; // TIER register
        // 1. Keyboard interrupt (PI) — highest priority
        if (isr & 0x80) != 0 && (ier & 0x80) != 0 {
            self.cpu.memory_mut().ram[0x04] &= 0x7F; // Clear PI flag
            return;
        }

        // 2. Alarm interrupt (ALM)
        if (isr & 0x01) != 0 && (ier & 0x01) != 0 {
            self.trigger_interrupt(0x13); // ALM
            return;
        }

        // 3. Counter interrupt (CT)
        if (isr & 0x02) != 0 && (ier & 0x02) != 0 {
            self.trigger_interrupt(0x12); // CT
            return;
        }

        // 4. Main timer (MT)
        if (tisr & 0x20) != 0 && (tier & 0x20) != 0 {
            self.trigger_interrupt(0x11); // MT
            return;
        }

        // 5. General timer high (GTH)
        if (tisr & 0x80) != 0 && (tier & 0x80) != 0 {
            self.trigger_interrupt(0x10); // GTH
            return;
        }

        // 6. General timer low (GTL)
        if (tisr & 0x40) != 0 && (tier & 0x40) != 0 {
            self.trigger_interrupt(0x0F); // GTL
            return;
        }

        // 7. Software timer 1 (ST1) — inline counter handling
        if (tisr & 0x01) != 0 && (tier & 0x01) != 0 {
            let ram = &mut self.cpu.memory_mut().ram;
            ram[0x05] &= 0xFE;
            ram[0x2018] = ram[0x2018].wrapping_add(1);
            if ram[0x2018] >= ram[0x2019] {
                ram[0x201E] |= 0x01;
                ram[0x2018] = 0;
            }
            return;
        }

        // 8-10. Software timers 2-4 (ST2-ST4)
        if (tisr & 0x02) != 0 && (tier & 0x02) != 0 {
            self.trigger_interrupt(0x04); // ST2
            return;
        }
        if (tisr & 0x04) != 0 && (tier & 0x04) != 0 {
            self.trigger_interrupt(0x05); // ST3
            return;
        }
        if (tisr & 0x08) != 0 && (tier & 0x08) != 0 {
            self.trigger_interrupt(0x06); // ST4
        }
    }

    /// Trigger an interrupt
    fn trigger_interrupt(&mut self, vector_idx: u8) {
        // Push PC and status to stack
        let pc = self.cpu.pc();
        let status = self.cpu.status();
        let sp = self.cpu.sp();

        // Write to stack
        self.cpu.memory_mut().ram[0x100 | sp as usize] = (pc >> 8) as u8;
        self.cpu.memory_mut().ram[0x100 | sp.wrapping_sub(1) as usize] = (pc & 0xFF) as u8;
        self.cpu.memory_mut().ram[0x100 | sp.wrapping_sub(2) as usize] = (status & !0x10) | 0x20;
        self.cpu.set_sp(sp.wrapping_sub(3));
        self.cpu.set_status(status | 0x04);

        // Each vector slot contains an executable ROM jump stub.
        self.cpu.set_pc(0x0300 + (vector_idx as u16) * 4);
    }

    /// Handle key down event
    pub fn key_down(&mut self, key: BbkKey) {
        let code = key as u8;
        let ram = &mut self.cpu.memory_mut().ram;
        ram[0x200] &= 0xF7;
        ram[0x24E] = code | 0x80;
        ram[0x04] |= 0x80;
        if ram[0x23A] & 0x80 != 0 {
            ram[0x2003] = 0;
            ram[0x2004] = 0x0F;
            ram[0x2017] = code & 0x3F;
            ram[0x24E] = 0;
        }
        // Emulated milliseconds, not `frames * 16`: 16 ms per frame made the
        // repeat floor drift slower than wall time and swallow presses.
        self.input.key_down(key, self.frame_count * 1000 / 60);
    }

    /// Handle key up event
    pub fn key_up(&mut self) {
        self.cpu.memory_mut().ram[0x24E] = 0;
        self.input.key_up();
    }

    /// Get the LCD framebuffer
    pub fn get_framebuffer(&self) -> &[bool; 159 * 96] {
        // TODO: Return actual framebuffer from RAM
        static FB: [bool; 159 * 96] = [false; 159 * 96];
        &FB
    }

    /// Set LCD display orientation
    pub fn set_lcd_orientation(&mut self, orientation: LcdOrientation) {
        self.lcd_orientation = orientation;
    }

    /// Get LCD display orientation
    pub fn lcd_orientation(&self) -> LcdOrientation {
        self.lcd_orientation
    }

    /// Set LCD color theme
    pub fn set_lcd_theme(&mut self, theme: LcdTheme) {
        self.lcd_theme = theme;
    }

    /// Get LCD color theme
    pub fn lcd_theme(&self) -> &LcdTheme {
        &self.lcd_theme
    }

    /// Set LCD display refresh engine (`ClassicLcd` vs `VirtualDoubleBuffer`).
    pub fn set_lcd_refresh_mode(&mut self, mode: LcdRefreshMode) {
        if self.lcd_refresh_mode == mode {
            return;
        }
        self.lcd_refresh_mode = mode;
        let (w_ops, m_ops) = {
            let mem = self.cpu.memory();
            (mem.vram_write_ops, mem.vram_mutation_ops)
        };
        match mode {
            LcdRefreshMode::VirtualDoubleBuffer => {
                if self.latched_valid {
                    self.vdb.seed_from_vram(&self.latched_vram, w_ops, m_ops);
                } else if self.running {
                    let ram = &self.cpu.memory().ram;
                    self.vdb.seed_from_ram(ram, w_ops, m_ops);
                } else {
                    self.vdb.reset(w_ops, m_ops);
                }
                self.subframe_count = 0;
            }
            LcdRefreshMode::ClassicLcd => {
                if self.vdb.presented_valid && self.running {
                    self.latched_vram.copy_from_slice(&*self.vdb.presented_vram);
                    self.latched_valid = true;
                    self.latched_age = 0;
                }
                self.vdb.reset(w_ops, m_ops);
            }
        }
        self.lcd_ram_valid = false;
        self.lcd_rgb_key = None;
        self.lcd.mark_unsettled();
    }

    /// Get active LCD display refresh engine.
    pub fn lcd_refresh_mode(&self) -> LcdRefreshMode {
        self.lcd_refresh_mode
    }

    /// Get the display width considering orientation
    pub fn display_width(&self) -> usize {
        self.lcd_orientation.width()
    }

    /// Get the display height considering orientation
    pub fn display_height(&self) -> usize {
        self.lcd_orientation.height()
    }

    /// Set CPU clock rate multiplier
    pub fn set_cpu_rate(&mut self, rate: f32) {
        if rate.is_finite() { self.cpu_rate = rate.clamp(0.25, 8.0); }
    }

    /// Get CPU clock rate multiplier
    pub fn cpu_rate(&self) -> f32 {
        self.cpu_rate
    }

    /// Set timer clock rate multiplier
    pub fn set_timer_rate(&mut self, rate: f32) {
        if rate.is_finite() {
            self.timer_rate = rate.clamp(0.25, 8.0);
            self.timer_cycle_remainder %= (400.0 / self.timer_rate) as u32;
        }
    }

    /// Get timer clock rate multiplier
    pub fn timer_rate(&self) -> f32 {
        self.timer_rate
    }

    /// Set minimum key repeat interval in milliseconds
    pub fn set_key_repeat_interval(&mut self, ms: u64) {
        self.input.set_min_repeat_interval(ms);
    }

    /// Get minimum key repeat interval in milliseconds
    pub fn key_repeat_interval(&self) -> u64 {
        self.input.min_repeat_interval()
    }

    /// Reported frame duration, used to keep the ghosting fade time-based.
    pub fn set_lcd_frame_dt_us(&mut self, dt_us: u32) {
        self.lcd.set_frame_dt_us(dt_us);
    }

    /// Synchronize `ram[0x400]` mirror and drop frame-latch / sub-frame state if
    /// host or test code mutated VRAM directly outside `run_frame()`.
    fn sync_external_vram_mutations(&mut self) {
        self.cpu.memory_mut().ram[0x400] = self.cpu.memory().ram[0x1000];
        if self.last_frame_end_valid {
            let mut cur = [0u8; 0x0C00];
            snapshot_live_vram(&self.cpu.memory().ram, &mut cur);
            if cur[..] != self.last_frame_end_vram[..] {
                self.latched_valid = false;
                self.latched_age = 0;
                self.subframe_count = 0;
                let mem = self.cpu.memory();
                self.vdb.reset(mem.vram_write_ops, mem.vram_mutation_ops);
                self.last_frame_end_valid = false;
            }
        }
    }

    /// Decode LCD RAM into `self.lcd_pixels`, using `vdb.presented_vram` (in
    /// `VirtualDoubleBuffer` mode) or `latched_vram` (in `ClassicLcd` mode) when
    /// active and skipping work when the source bytes have not changed since the
    /// previous decode. Returns `true` if updated.
    fn decode_lcd_ram_cached(&mut self) -> bool {
        self.sync_external_vram_mutations();
        let src: &[u8; 0x0C00] = match self.lcd_refresh_mode {
            LcdRefreshMode::VirtualDoubleBuffer if self.vdb.presented_valid => {
                &self.vdb.presented_vram
            }
            LcdRefreshMode::ClassicLcd if self.latched_valid => &self.latched_vram,
            _ => self.cpu.memory().ram[0x0400..0x1000]
                .try_into()
                .expect("0x0C00 LCD RAM window"),
        };
        if self.lcd_ram_valid && src[..] == self.lcd_ram_cache[..] {
            return false;
        }
        self.lcd_ram_cache.copy_from_slice(src);
        let pixels = &mut *self.lcd_pixels;
        let mut v = 0usize;

        for j in (-30i32..=65).rev() {
            let y = if j >= 0 { j } else { -j + 65 } as usize;
            for i in 1..20 {
                decode_lcd_byte(pixels, y, i * 8, src[v]);
                v += 1;
            }
            v += 13;
        }

        v = 0x13;
        for j in (-30i32..=64).rev() {
            let y = if j >= 0 { j } else { -j + 65 } as usize;
            decode_lcd_byte(pixels, y, 0, src[v]);
            v += 32;
        }
        decode_lcd_byte(pixels, 65, 0, src[0x0bf3]);

        self.lcd_ram_valid = true;
        self.lcd.mark_unsettled();
        true
    }

    /// Build per-pixel sub-frame duty (`0..=4`) when `run_frame` observed
    /// mid-frame VRAM changes (e.g. a 6502 game clearing VRAM and redrawing
    /// layers across thousands of cycles). Returns `true` when `self.lcd_duty`
    /// holds sub-frame duty that differs from binary end-of-frame `lcd_pixels`.
    fn prepare_subframe_duty(&mut self) -> bool {
        if self.lcd_refresh_mode == LcdRefreshMode::VirtualDoubleBuffer
            || self.latched_valid
            || self.subframe_count < 4
        {
            self.subframe_count = 0;
            return false;
        }
        self.subframe_count = 0;
        let cur = &self.cpu.memory().ram[0x0400..0x1000];
        if cur != &self.subframe_vram[3][..] {
            return false;
        }
        let [ref s0, ref s1, ref s2, ref s3] = *self.subframe_vram;
        if s0 == s3 && s1 == s3 && s2 == s3 {
            return false;
        }
        let duty = &mut *self.lcd_duty;
        let mut v = 0usize;
        for j in (-30i32..=65).rev() {
            let y = if j >= 0 { j } else { -j + 65 } as usize;
            for i in 1..20 {
                decode_lcd_duty_byte(duty, y, i * 8, s0[v], s1[v], s2[v], s3[v]);
                v += 1;
            }
            v += 13;
        }
        v = 0x13;
        for j in (-30i32..=64).rev() {
            let y = if j >= 0 { j } else { -j + 65 } as usize;
            decode_lcd_duty_byte(duty, y, 0, s0[v], s1[v], s2[v], s3[v]);
            v += 32;
        }
        decode_lcd_duty_byte(duty, 65, 0, s0[0x0bf3], s1[0x0bf3], s2[0x0bf3], s3[0x0bf3]);
        self.lcd.mark_unsettled();
        true
    }

    /// Render LCD to boolean buffer (true = foreground, false = background)
    pub fn render_lcd_buffer(&mut self) -> [bool; 159 * 96] {
        self.decode_lcd_ram_cached();
        *self.lcd_pixels
    }

    /// Render LCD to RGB565 buffer.
    ///
    /// `ghosting` is the fade length in 60 Hz frames (0 turns the effect off
    /// entirely), so callers can offer several strengths instead of a toggle.
    pub fn render_lcd(&mut self, buf: &mut [u16], ghosting: u8) {
        let mut theme = self.lcd_theme;
        theme.ghosting = ghosting;
        self.decode_lcd_ram_cached();
        let use_duty = self.prepare_subframe_duty();

        if theme.ghosting > 0 {
            if use_duty {
                self.lcd.render_with_ghosting_duty(buf, &self.lcd_duty, &theme);
            } else {
                self.lcd.render_with_ghosting(buf, &self.lcd_pixels, &theme);
            }
        } else if use_duty {
            for (dst, &d) in buf.iter_mut().zip(self.lcd_duty.iter()) {
                *dst = if d >= 2 { theme.fg } else { theme.bg };
            }
        } else {
            for (dst, &lit) in buf.iter_mut().zip(self.lcd_pixels.iter()) {
                *dst = if lit { theme.fg } else { theme.bg };
            }
        }
    }

    /// Render LCD to RGB565 buffer with orientation support. `ghosting` is
    /// the fade length in 60 Hz frames (0 disables the effect).
    pub fn render_lcd_with_orientation(&mut self, buf: &mut [u16], ghosting: u8) {
        let pixels_changed = self.decode_lcd_ram_cached();
        let use_duty = self.prepare_subframe_duty();
        let key = (self.lcd_theme.bg, self.lcd_theme.fg, ghosting, self.lcd_orientation);
        if !pixels_changed && !use_duty && self.lcd_rgb_key == Some(key) && (ghosting == 0 || self.lcd.is_settled()) {
            buf[..159 * 96].copy_from_slice(&self.lcd_rgb_cache[..]);
            return;
        }

        let mut theme = self.lcd_theme;
        theme.ghosting = ghosting;

        match self.lcd_orientation {
            LcdOrientation::Portrait => {
                if theme.ghosting > 0 {
                    if use_duty {
                        self.lcd.render_with_ghosting_duty(buf, &self.lcd_duty, &theme);
                    } else {
                        self.lcd.render_with_ghosting(buf, &self.lcd_pixels, &theme);
                    }
                } else if use_duty {
                    for (dst, &d) in buf.iter_mut().zip(self.lcd_duty.iter()) {
                        *dst = if d >= 2 { theme.fg } else { theme.bg };
                    }
                } else {
                    for (dst, &lit) in buf.iter_mut().zip(self.lcd_pixels.iter()) {
                        *dst = if lit { theme.fg } else { theme.bg };
                    }
                }
                if !use_duty && (ghosting == 0 || self.lcd.is_settled()) {
                    self.lcd_rgb_cache.copy_from_slice(&buf[..159 * 96]);
                    self.lcd_rgb_key = Some(key);
                } else {
                    self.lcd_rgb_key = None;
                }
            }
            LcdOrientation::Landscape => {
                let portrait = &mut *self.lcd_scratch;
                if theme.ghosting > 0 {
                    if use_duty {
                        self.lcd.render_with_ghosting_duty(portrait, &self.lcd_duty, &theme);
                    } else {
                        self.lcd.render_with_ghosting(portrait, &self.lcd_pixels, &theme);
                    }
                } else if use_duty {
                    for (dst, &d) in portrait.iter_mut().zip(self.lcd_duty.iter()) {
                        *dst = if d >= 2 { theme.fg } else { theme.bg };
                    }
                } else {
                    for (dst, &lit) in portrait.iter_mut().zip(self.lcd_pixels.iter()) {
                        *dst = if lit { theme.fg } else { theme.bg };
                    }
                }
                // Rotate 90 degrees clockwise: portrait[y*159+x] -> buf[x*96+(95-y)]
                for y in 0..96 {
                    let row = y * 159;
                    let col = 95 - y;
                    for x in 0..159 {
                        buf[x * 96 + col] = portrait[row + x];
                    }
                }
                if !use_duty && (ghosting == 0 || self.lcd.is_settled()) {
                    self.lcd_rgb_cache.copy_from_slice(&buf[..159 * 96]);
                    self.lcd_rgb_key = Some(key);
                } else {
                    self.lcd_rgb_key = None;
                }
            }
        }
    }

    /// Get current model
    pub fn model(&self) -> &'static BbkModel {
        self.model
    }

    /// Check if emulator is running
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Reason why the emulator most recently stopped (`Brk`, `CpuFault`, or `None`).
    pub fn stop_reason(&self) -> StopReason {
        self.stop_reason
    }

    /// Stop the emulator
    pub fn stop(&mut self) {
        self.stop_reason = StopReason::None;
        self.running = false;
    }

    /// (Re)start the emulator loop without reloading a game.
    /// Used by front ends to resume after stop(), and by tests/headsless
    /// harnesses that program memory directly instead of load_gam().
    pub fn start(&mut self) {
        self.stop_reason = StopReason::None;
        self.running = true;
    }

    /// Get frame count
    /// Physical flash writes so far; the frontend diffs it per frame.
    pub fn flash_write_count(&self) -> u64 {
        self.cpu.memory().flash_writes
    }

    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// Create a save state
    pub fn save_state(&self) -> SaveState {
        SaveState {
            version: crate::save::SAVE_STATE_VERSION,
            ram: self.cpu.memory().ram.to_vec(),
            flash: self.cpu.memory().flash.clone(),
            cpu: crate::save::CpuState {
                pc: self.cpu.pc(),
                sp: self.cpu.sp(),
                a: self.cpu.a(),
                x: self.cpu.x(),
                y: self.cpu.y(),
                status: self.cpu.status(),
                cycles: self.cpu.cycles(),
            },
            bank_switch: crate::save::BankState {
                banks: self.cpu.memory().bank_switch.banks.to_vec(),
                selected: self.cpu.memory().bank_switch.selected(),
            },
            bank_sys_d: self.model.bank_sys_d,
            flash_cmd: self.cpu.memory().flash_cmd(),
            flash_cycles: self.cpu.memory().flash_cycles(),
            runtime: crate::save::RuntimeState {
                running: self.running,
                frame_count: self.frame_count,
                timer_cycle_remainder: self.timer_cycle_remainder,
                timer_counters: self.cpu.memory().timer_counters(),
                cpu_rate: self.cpu_rate,
                timer_rate: self.timer_rate,
                fast_step: self.fast_step,
                far_calls: self.hle_far_calls.iter().map(|c| crate::save::FarCallState {
                    return_pc: c.return_pc, banks: c.banks,
                }).collect(),
                input: self.input.clone(),
                picture_read: self.cpu.memory().picture_read,
            },
        }
    }

    /// Stream a machine snapshot directly into `writer` without cloning the
    /// 2 MiB flash or 32 KiB RAM buffers onto the heap. Produces the exact
    /// same wire bytes as `self.save_state().to_bytes()`.
    pub fn write_save_state<W: std::io::Write>(&self, writer: W) -> Result<()> {
        let mem = self.cpu.memory();
        let state = crate::save::SaveStateRef {
            version: crate::save::SAVE_STATE_VERSION,
            ram: &mem.ram,
            flash: &mem.flash,
            cpu: crate::save::CpuState {
                pc: self.cpu.pc(),
                sp: self.cpu.sp(),
                a: self.cpu.a(),
                x: self.cpu.x(),
                y: self.cpu.y(),
                status: self.cpu.status(),
                cycles: self.cpu.cycles(),
            },
            bank_switch: crate::save::BankStateRef {
                banks: &mem.bank_switch.banks,
                selected: mem.bank_switch.selected(),
            },
            bank_sys_d: self.model.bank_sys_d,
            flash_cmd: mem.flash_cmd(),
            flash_cycles: mem.flash_cycles(),
            runtime: crate::save::RuntimeStateRef {
                running: self.running,
                frame_count: self.frame_count,
                timer_cycle_remainder: self.timer_cycle_remainder,
                timer_counters: mem.timer_counters(),
                cpu_rate: self.cpu_rate,
                timer_rate: self.timer_rate,
                fast_step: self.fast_step,
                far_calls: self
                    .hle_far_calls
                    .iter()
                    .map(|c| crate::save::FarCallState {
                        return_pc: c.return_pc,
                        banks: c.banks,
                    })
                    .collect(),
                input: &self.input,
                picture_read: mem.picture_read,
            },
        };
        SaveState::write_ref_into(&state, writer)
    }

    /// Load a save state
    pub fn load_save_state(&mut self, state: &SaveState) -> Result<()> {
        state.validate()?;
        ensure!(state.bank_sys_d == self.model.bank_sys_d, "save state model mismatch");
        if let Some(view) = state.runtime.picture_read {
            ensure!(crate::graphics_compat::call_gate_matches(self.cpu.memory(), state.bank_switch.banks[13]),
                "save state picture dispatcher mismatch");
            ensure!(view.rom_entry == 0 || crate::graphics_compat::picture_function_matches(self.cpu.memory(), view.rom_entry),
                "save state picture firmware mismatch");
        }
        // No fallible operation remains after validation: rejected saves are atomic.
        self.cpu.memory_mut().ram.copy_from_slice(&state.ram);
        self.cpu.memory_mut().flash.copy_from_slice(&state.flash);
        self.cpu.reset(); // clear hidden CPU reset/wait bookkeeping
        self.cpu.set_pc(state.cpu.pc);
        self.cpu.set_sp(state.cpu.sp);
        self.cpu.set_a(state.cpu.a);
        self.cpu.set_x(state.cpu.x);
        self.cpu.set_y(state.cpu.y);
        self.cpu.set_status(state.cpu.status);
        self.cpu.set_cycles(state.cpu.cycles);
        self.cpu.memory_mut().bank_switch.banks.copy_from_slice(&state.bank_switch.banks);
        self.cpu.memory_mut().bank_switch.set_selected(state.bank_switch.selected);
        self.cpu.memory_mut().set_flash_state(state.flash_cmd, state.flash_cycles);
        self.cpu.memory_mut().set_timer_counters(state.runtime.timer_counters);
        self.cpu.memory_mut().picture_read = state.runtime.picture_read;
        self.cpu.memory_mut().picture_read_enabled = false;
        // Rebuild the 256-page table after banks, flash mode, and picture_read are restored.
        self.cpu.memory_mut().refresh_pages();
        self.running = state.runtime.running;
        self.frame_count = state.runtime.frame_count;
        self.timer_cycle_remainder = state.runtime.timer_cycle_remainder;
        self.cpu_rate = state.runtime.cpu_rate;
        self.timer_rate = state.runtime.timer_rate;
        self.fast_step = state.runtime.fast_step;
        self.hle_far_calls = state.runtime.far_calls.iter().map(|c| HleFarCall {
            return_pc: c.return_pc, banks: c.banks,
        }).collect();
        self.input = state.runtime.input.clone();
        self.stop_reason = StopReason::None;
        self.lcd_ram_valid = false;
        self.subframe_count = 0;
        self.latched_valid = false;
        self.latched_age = 0;
        self.last_frame_end_valid = false;
        {
            let mem = self.cpu.memory();
            let (w_ops, m_ops) = (mem.vram_write_ops, mem.vram_mutation_ops);
            if self.lcd_refresh_mode == LcdRefreshMode::VirtualDoubleBuffer && self.running {
                self.vdb.seed_from_ram(&mem.ram, w_ops, m_ops);
            } else {
                self.vdb.reset(w_ops, m_ops);
            }
        }
        self.lcd_rgb_key = None;
        self.lcd.mark_unsettled();
        Ok(())
    }

    /// Get debugger
    pub fn debugger(&mut self) -> &mut Debugger {
        &mut self.debug
    }
}

/// Decode the native 159x96 monochrome LCD directly from a guest RAM slice
/// (`ram.len() > 0x1000`) into an RGB565 buffer (`159 * 96` pixels) using
/// `theme.fg` / `theme.bg`, without mutating `ram` or needing a live `Emulator`.
pub fn render_ram_lcd_rgb565(
    ram: &[u8],
    theme: crate::lcd::LcdTheme,
    out: &mut [u16],
) -> bool {
    if ram.len() <= 0x1000 || out.len() < 159 * 96 {
        return false;
    }
    let src = &ram[0x0400..0x1000];
    let byte0 = ram[0x1000];
    let mut pixels = [false; 159 * 96];
    let mut v = 0usize;
    for j in (-30i32..=65).rev() {
        let y = if j >= 0 { j } else { -j + 65 } as usize;
        for i in 1..20 {
            let b = if v == 0 { byte0 } else { src[v] };
            decode_lcd_byte(&mut pixels, y, i * 8, b);
            v += 1;
        }
        v += 13;
    }
    v = 0x13;
    for j in (-30i32..=64).rev() {
        let y = if j >= 0 { j } else { -j + 65 } as usize;
        let b = if v == 0 { byte0 } else { src[v] };
        decode_lcd_byte(&mut pixels, y, 0, b);
        v += 32;
    }
    decode_lcd_byte(&mut pixels, 65, 0, src[0x0bf3]);
    for (dst, &lit) in out[..159 * 96].iter_mut().zip(pixels.iter()) {
        *dst = if lit { theme.fg } else { theme.bg };
    }
    true
}

fn decode_lcd_byte(pixels: &mut [bool; 159 * 96], y: usize, x: usize, byte: u8) {
    for bit in 0..8 {
        if x + bit < 159 {
            pixels[y * 159 + x + bit] = byte & (1 << (7 - bit)) != 0;
        }
    }
}

#[inline(always)]
fn decode_lcd_duty_byte(
    duty: &mut [u8; 159 * 96],
    y: usize,
    x: usize,
    b0: u8,
    b1: u8,
    b2: u8,
    b3: u8,
) {
    let row = y * 159 + x;
    if ((b0 ^ b3) | (b1 ^ b3) | (b2 ^ b3)) == 0 {
        for bit in 0..8 {
            if x + bit < 159 {
                duty[row + bit] = if b3 & (1 << (7 - bit)) != 0 { 4 } else { 0 };
            }
        }
        return;
    }
    for bit in 0..8 {
        if x + bit < 159 {
            let mask = 1u8 << (7 - bit);
            duty[row + bit] = if b3 & mask != 0 {
                // Lit at end of frame: full duty (prevents mid-frame clear+redraw shimmer).
                4
            } else {
                // Cleared at end of frame: retain sub-frame energized slices to
                // bridge incomplete mid-clear tears smoothly across vblank.
                u8::from(b0 & mask != 0) + u8::from(b1 & mask != 0) + u8::from(b2 & mask != 0)
            };
        }
    }
}

#[cfg(test)]
mod lcd_render_tests {
    use super::*;

    #[test]
    fn decodes_most_significant_bit_on_left() {
        let mut pixels = [false; 159 * 96];
        decode_lcd_byte(&mut pixels, 2, 8, 0b1000_0001);
        assert!(pixels[2 * 159 + 8]);
        assert!(pixels[2 * 159 + 15]);
        assert!(!pixels[2 * 159 + 9]);
    }

    #[test]
    fn clips_the_unused_160th_column() {
        let mut pixels = [false; 159 * 96];
        decode_lcd_byte(&mut pixels, 0, 152, 0xff);
        assert_eq!(pixels[..159].iter().filter(|pixel| **pixel).count(), 7);
    }

    #[test]
    fn subframe_duty_bridges_mid_frame_clear_without_shimmer() {
        let mut duty = [0u8; 159 * 96];
        // Completed clear+redraw within one frame (1 -> 0 -> 0 -> 1): full duty 4.
        decode_lcd_duty_byte(&mut duty, 0, 8, 0x80, 0x00, 0x00, 0x80);
        assert_eq!(duty[8], 4);
        // Incomplete mid-clear tear at vblank (1, 1, 1 -> 0): retains duty 3 instead of 0.
        decode_lcd_duty_byte(&mut duty, 0, 8, 0x80, 0x80, 0x80, 0x00);
        assert_eq!(duty[8], 3);
        // Settled blank (0, 0, 0, 0): duty 0.
        decode_lcd_duty_byte(&mut duty, 0, 8, 0x00, 0x00, 0x00, 0x00);
        assert_eq!(duty[8], 0);
    }

    #[test]
    fn snapshot_ram_prefix_renders_identical_159x96_lcd() {
        let mut emu = Emulator::new_default();
        for idx in 0x0400..=0x1000 {
            emu.cpu.memory_mut().ram[idx] = ((idx * 37 + 19) & 0xFF) as u8;
        }
        let snap = emu.save_state().to_bytes();
        let prefix = &snap[..crate::save::LCD_PREVIEW_PREFIX_BYTES];
        let ram_prefix = crate::save::SaveState::extract_ram_prefix(prefix)
            .expect("must extract RAM prefix from snapshot header");

        let theme = crate::lcd::LcdTheme::GREY;
        emu.set_lcd_theme(theme);
        emu.set_lcd_orientation(crate::lcd::LcdOrientation::Portrait);
        let mut expected = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut expected, 0);

        let mut actual = vec![0u16; 159 * 96];
        assert!(render_ram_lcd_rgb565(ram_prefix, theme, &mut actual));
        assert_eq!(actual, expected);
    }

    #[test]
    fn halt_latch_eliminates_multiframe_clear_flash_even_with_ghosting_off() {
        let mut emu = Emulator::new_default();
        let theme = crate::lcd::LcdTheme::GREY;
        emu.set_lcd_theme(theme);
        emu.set_lcd_orientation(crate::lcd::LcdOrientation::Portrait);

        // Frame 1: guest has drawn a full scene (0xFF at 0x0401 -> row 65 cols 16..24)
        // and sits in SYSCON Halt (ram[0x200] & 0x08 != 0).
        emu.cpu.memory_mut().ram[0x0401] = 0xFF;
        emu.cpu.memory_mut().ram[0x0200] = 0x08;
        // Infinite JMP loop at 0x0350 when woken.
        emu.cpu.memory_mut().ram[0x0350] = 0x4C;
        emu.cpu.memory_mut().ram[0x0351] = 0x50;
        emu.cpu.memory_mut().ram[0x0352] = 0x03;
        emu.cpu.set_pc(0x0350);
        emu.start();
        emu.run_frame();

        let mut frame1 = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut frame1, 0);
        let px_idx = 65 * 159 + 16;
        assert_eq!(frame1[px_idx], theme.fg);

        // Frame 2: guest wakes up (SYSCON bit 3 cleared), clears VRAM (0x00), and is
        // still busy redrawing when the 66,666-cycle vblank arrives (has NOT halted yet).
        emu.cpu.memory_mut().ram[0x0200] = 0x00;
        emu.cpu.memory_mut().ram[0x0401] = 0x00;
        // Sync last_frame_end_vram by simulating the clear happening inside the guest loop:
        // write `LDA #$00; STA $0401; JMP $0355` at 0x0350.
        emu.cpu.memory_mut().ram[0x0401] = 0xFF;
        emu.last_frame_end_vram[1] = 0xFF;
        emu.cpu.memory_mut().ram[0x0350..0x0358]
            .copy_from_slice(&[0xA9, 0x00, 0x8D, 0x01, 0x04, 0x4C, 0x55, 0x03]);
        emu.cpu.set_pc(0x0350);
        emu.run_frame();
        assert_eq!(emu.cpu.memory().ram[0x0401], 0x00, "live VRAM is mid-clear blank");

        let mut frame2 = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut frame2, 0);
        assert_eq!(
            frame2[px_idx], theme.fg,
            "Halt latch must hold clean Frame 1 across mid-redraw vblank even when ghosting == 0"
        );

        // Frame 3: guest finishes drawing new scene (0x0402 = 0xFF, 0x0401 = 0x00) and halts.
        // `LDA #$FF; STA $0402; LDA #$08; STA $0200; JMP $035A`
        emu.cpu.memory_mut().ram[0x0350..0x035D].copy_from_slice(&[
            0xA9, 0xFF, 0x8D, 0x02, 0x04, 0xA9, 0x08, 0x8D, 0x00, 0x02, 0x4C, 0x5A, 0x03,
        ]);
        emu.cpu.set_pc(0x0350);
        emu.run_frame();

        let mut frame3 = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut frame3, 0);
        assert_eq!(frame3[px_idx], theme.bg, "old sprite cleanly retired at new Halt");
        assert_eq!(frame3[65 * 159 + 24], theme.fg, "new sprite presented at new Halt");
    }

    #[test]
    fn streaming_save_state_matches_to_bytes_bit_for_bit() {
        let mut emu = Emulator::new_default();
        emu.cpu.memory_mut().ram[0x0405] = 0xA5;
        emu.cpu.memory_mut().flash[0x1234] = 0x5A;
        emu.cpu.set_pc(0x4321);
        emu.cpu.set_a(0x7E);
        emu.hle_far_calls.push(HleFarCall {
            return_pc: 0x5678,
            banks: [0x20D, 0x20E, 0x20F, 0x210],
        });

        let expected = emu.save_state().to_bytes();
        let mut streamed = Vec::with_capacity(expected.len());
        emu.write_save_state(&mut streamed)
            .expect("stream save state");
        assert_eq!(streamed, expected);
    }

    #[test]
    fn virtual_double_buffer_holds_clean_frame_across_4_frame_heavy_redraw() {
        let mut emu = Emulator::new_default();
        let theme = crate::lcd::LcdTheme::GREY;
        emu.set_lcd_theme(theme);
        emu.set_lcd_orientation(crate::lcd::LcdOrientation::Portrait);
        emu.set_lcd_refresh_mode(LcdRefreshMode::VirtualDoubleBuffer);

        // Frame 1: guest has drawn a full scene (0x401..0x420 = 0xFF) and halts.
        for addr in 0x0401..=0x0420 {
            emu.cpu.memory_mut().ram[addr] = 0xFF;
        }
        emu.cpu.memory_mut().ram[0x0200] = 0x08;
        emu.cpu.memory_mut().ram[0x0350..0x0353].copy_from_slice(&[0x4C, 0x50, 0x03]);
        emu.cpu.set_pc(0x0350);
        emu.start();
        emu.run_frame();

        let mut buf = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut buf, 0);
        let old_px = 65 * 159 + 16; // byte 0x0401 MSB
        let new_px = 64 * 159 + 16; // byte 0x0421 MSB
        assert_eq!(buf[old_px], theme.fg);
        assert_eq!(buf[new_px], theme.bg);

        // Frames 2..=5 (4 non-halted frames > ClassicLcd's 2-frame latch cap!):
        // Guest wakes up, wipes VRAM (`0x0401..=0x0420 = 0x00`), and actively writes
        // VRAM in a drawing loop across 4 full host frames before halting in Frame 6.
        emu.cpu.memory_mut().ram[0x0200] = 0x00;
        for step in 0..4u8 {
            // Program clears old bytes and trickles partial progress into `0x0401 + step`
            // continuously (`LDA #0; STA $0401..; JMP loop_that_writes_vram`).
            for addr in 0x0401..=0x0420 {
                emu.cpu.memory_mut().write(addr, 0x00);
            }
            // Tight loop continuously writing 0x00 to $0401 + step (simulating active draw pass):
            // 0350: LDA #$00; STA $0401+step; JMP $0350
            let target_lo = 1u8.wrapping_add(step);
            emu.cpu.memory_mut().ram[0x0350..0x0358].copy_from_slice(&[
                0xA9, 0x00, 0x8D, target_lo, 0x04, 0x4C, 0x50, 0x03,
            ]);
            emu.cpu.set_pc(0x0350);
            // Sync baseline so sync_external_vram_mutations treats above writes as in-band.
            snapshot_live_vram(&emu.cpu.memory().ram, &mut emu.last_frame_end_vram);
            emu.run_frame();

            emu.render_lcd_with_orientation(&mut buf, 0);
            assert_eq!(
                buf[old_px], theme.fg,
                "redraw frame {}: VDB must hold clean Frame 1 without mid-draw blank flash",
                step + 2
            );
        }

        // Frame 6: guest finishes drawing the new scene (`0x0421..=0x0440 = 0xFF`) and halts.
        for addr in 0x0421..=0x043F {
            emu.cpu.memory_mut().write(addr, 0xFF);
        }
        // 0350: LDA #$FF; STA $0440; LDA #$08; STA $0200; JMP $035A
        emu.cpu.memory_mut().ram[0x0350..0x035D].copy_from_slice(&[
            0xA9, 0xFF, 0x8D, 0x40, 0x04, 0xA9, 0x08, 0x8D, 0x00, 0x02, 0x4C, 0x5A, 0x03,
        ]);
        emu.cpu.set_pc(0x0350);
        snapshot_live_vram(&emu.cpu.memory().ram, &mut emu.last_frame_end_vram);
        emu.run_frame();

        emu.render_lcd_with_orientation(&mut buf, 0);
        assert_eq!(buf[old_px], theme.bg, "old scene retired cleanly on VSync commit");
        assert_eq!(buf[new_px], theme.fg, "completed new scene presented atomically");
    }

    #[test]
    fn virtual_double_buffer_eliminates_tearing_in_non_halting_busy_poll_games() {
        let mut emu = Emulator::new_default();
        let theme = crate::lcd::LcdTheme::GREY;
        emu.set_lcd_theme(theme);
        emu.set_lcd_orientation(crate::lcd::LcdOrientation::Portrait);
        emu.set_lcd_refresh_mode(LcdRefreshMode::VirtualDoubleBuffer);

        // Program a non-halting 6502 game loop at $0350 (NEVER touches SYSCON $0200!):
        // 1) Draws scene (`$0401..$0404 = $FF`),
        // 2) Runs a ~6,000-cycle busy-poll delay loop (256 * ~23 cycles = 5,888 quiet cycles
        //    reading KEYCODE $024E with zero VRAM writes -> triggers VDB Quiet-Window Commit!),
        // 3) Immediately clears `$0401..$0404 = $00` and parks in a tight VRAM-clear loop for
        //    the rest of the 66,666-cycle host frame (so at vblank live VRAM is 100% BLANK!).
        let prog: &[u8] = &[
            // Draw scene:
            0xA9, 0xFF, // LDA #$FF
            0x8D, 0x01, 0x04, // STA $0401
            0x8D, 0x02, 0x04, // STA $0402
            0x8D, 0x03, 0x04, // STA $0403
            0x8D, 0x04, 0x04, // STA $0404
            // Busy-poll input / delay (~19,200 cycles, 0 VRAM writes):
            0xA0, 0x0F, // LDY #$0F
            // .outer ($0360):
            0xA2, 0x00, // LDX #$00
            // .inner ($0362):
            0xAD, 0x4E, 0x02, // LDA $024E (poll KEYCODE)
            0xCA, // DEX
            0xD0, 0xFA, // BNE .inner (-6 -> $0362)
            0x88, // DEY
            0xD0, 0xF5, // BNE .outer (-11 -> $0360)
            // Start next frame's ClearScreen right before host vblank!
            // .clear_hold ($036B):
            0xA9, 0x00, // LDA #$00
            0x8D, 0x01, 0x04, // STA $0401
            0x8D, 0x02, 0x04, // STA $0402
            0x8D, 0x03, 0x04, // STA $0403
            0x8D, 0x04, 0x04, // STA $0404
            0x4C, 0x6B, 0x03, // JMP .clear_hold ($036B)
        ];
        emu.cpu.memory_mut().ram[0x0350..0x0350 + prog.len()].copy_from_slice(prog);
        emu.cpu.set_pc(0x0350);
        emu.start();
        emu.run_frame();

        // Verify live VRAM at end of frame really is completely cleared to 0x00:
        assert_eq!(
            &emu.cpu.memory().ram[0x0401..=0x0404],
            &[0, 0, 0, 0],
            "live VRAM at vblank is mid-clear blank"
        );

        // Yet VirtualDoubleBuffer staged the completed frame during the input-poll quiet window
        // and presents it atomically at VSync with zero flash!
        let mut buf = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut buf, 0);
        assert_eq!(
            buf[65 * 159 + 16],
            theme.fg,
            "VDB must present the completed busy-poll frame despite end-of-frame ClearScreen"
        );
    }

    #[test]
    fn virtual_double_buffer_commits_intentional_blank_screen_after_quiet_frame() {
        let mut emu = Emulator::new_default();
        let theme = crate::lcd::LcdTheme::GREY;
        emu.set_lcd_theme(theme);
        emu.set_lcd_orientation(crate::lcd::LcdOrientation::Portrait);
        emu.set_lcd_refresh_mode(LcdRefreshMode::VirtualDoubleBuffer);

        // Frame 1: draw visible content and halt.
        emu.cpu.memory_mut().ram[0x0401] = 0xFF;
        emu.cpu.memory_mut().ram[0x0200] = 0x08;
        emu.cpu.memory_mut().ram[0x0350..0x0353].copy_from_slice(&[0x4C, 0x50, 0x03]);
        emu.cpu.set_pc(0x0350);
        emu.start();
        emu.run_frame();

        let mut buf = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut buf, 0);
        let px = 65 * 159 + 16;
        assert_eq!(buf[px], theme.fg);

        // Frame 2: guest intentionally clears screen (`STA $0401 = 0`) and halts permanently.
        emu.cpu.memory_mut().ram[0x0200] = 0x00;
        emu.cpu.memory_mut().ram[0x0350..0x035D].copy_from_slice(&[
            0xA9, 0x00, 0x8D, 0x01, 0x04, 0xA9, 0x08, 0x8D, 0x00, 0x02, 0x4C, 0x5A, 0x03,
        ]);
        emu.cpu.set_pc(0x0350);
        snapshot_live_vram(&emu.cpu.memory().ram, &mut emu.last_frame_end_vram);
        emu.run_frame();

        // Frame 2 holds previous frame for 1 vblank in case redraw follows:
        emu.render_lcd_with_orientation(&mut buf, 0);
        assert_eq!(buf[px], theme.fg);

        // Zero VRAM writes continue past 160,000 cycles (~3 frames at 1.0x) -> intentional blank screen commits!
        emu.run_frame();
        emu.run_frame();
        emu.run_frame();
        emu.render_lcd_with_orientation(&mut buf, 0);
        assert_eq!(buf[px], theme.bg, "intentional blank screen must settle cleanly");
    }

    #[test]
    #[ignore = "requires BBK_GAME_DIR and BBK_ROM_DIR; real-ROM anti-flicker regression"]
    fn real_games_virtual_double_buffer_zero_flicker() {
        let game_dir = std::env::var("BBK_GAME_DIR").expect("BBK_GAME_DIR");
        let rom_dir = std::env::var("BBK_ROM_DIR").expect("BBK_ROM_DIR");
        let rom_8 = std::fs::read(format!("{rom_dir}/8.BIN")).unwrap();
        let rom_e = std::fs::read(format!("{rom_dir}/E.BIN")).unwrap();

        // 1. Full 3,600-frame regression on `伏魔记 加秘籍.gam` covering opening logo,
        //    1-px scrolling CJK prologue, multi-box dialogues, and village map movement.
        let fumo_path = format!("{game_dir}/伏魔记 加秘籍.gam");
        if let Ok(gam) = std::fs::read(&fumo_path) {
            let mut emu = Emulator::new_default();
            emu.set_fast_step(true);
            emu.set_cpu_rate(1.5);
            emu.set_timer_rate(1.5);
            emu.set_lcd_refresh_mode(LcdRefreshMode::VirtualDoubleBuffer);
            emu.load_rom_8(&rom_8);
            emu.load_rom_e(&rom_e);
            emu.load_gam(&gam).unwrap();

            let mut prev_top_ink = 0usize;
            let mut prev_ink = 0usize;
            let mut distinct_frames = 0usize;
            let mut last_px = [false; 159 * 96];

            for f in 0..3600u64 {
                if matches!(f, 620 | 2800 | 2880 | 2960 | 3040) {
                    emu.key_down(crate::input::BbkKey::Enter);
                }
                if matches!(f, 624 | 2804 | 2884 | 2964 | 3044) {
                    emu.key_up();
                }
                if (3250..3550).contains(&f) && f % 40 == 0 {
                    emu.key_down(crate::input::BbkKey::Right);
                }
                if (3250..3550).contains(&f) && f % 40 == 8 {
                    emu.key_up();
                }
                emu.run_frame();
                let px = emu.render_lcd_buffer();
                if px != last_px {
                    distinct_frames += 1;
                    last_px = px;
                }
                let ink = px.iter().filter(|p| **p).count();
                let top_ink = px[..16 * 159].iter().filter(|p| **p).count();
                let bot_ink = px[83 * 159..].iter().filter(|p| **p).count();

                if (700..2650).contains(&f) {
                    assert!(
                        !(prev_top_ink >= 900 && top_ink + 20 < prev_top_ink),
                        "frame {f}: top banner tore ({prev_top_ink} -> {top_ink})"
                    );
                    assert_eq!(
                        bot_ink, 0,
                        "frame {f}: unmasked bottom-margin glyph leaked ({bot_ink} px)"
                    );
                }
                if (3295..3550).contains(&f) {
                    assert!(
                        ink >= 5500,
                        "frame {f}: empty half-screen dialog clear flashed ({prev_ink} -> {ink})"
                    );
                }
                prev_top_ink = top_ink;
                prev_ink = ink;
            }
            assert!(
                distinct_frames >= 80,
                "expected smooth scrolling & map updates, got only {distinct_frames} distinct frames"
            );
        }

        // 2. Multi-game anti-flicker check: 0 transient 1..2 frame sudden blank flashes.
        for title in [
            "魔塔.gam",
            "七剑.gam",
            "五子棋.gam",
            "侠客行.gam",
            "搬运工.gam",
            "坦克大战.gam",
        ] {
            let Ok(gam) = std::fs::read(format!("{game_dir}/{title}")) else {
                continue;
            };
            let mut emu = Emulator::new_default();
            emu.set_fast_step(true);
            emu.set_cpu_rate(1.5);
            emu.set_timer_rate(1.5);
            emu.set_lcd_refresh_mode(LcdRefreshMode::VirtualDoubleBuffer);
            emu.load_rom_8(&rom_8);
            emu.load_rom_e(&rom_e);
            emu.load_gam(&gam).unwrap();

            let mut inks = Vec::with_capacity(600);
            for f in 0..600u64 {
                if matches!(f, 90 | 180 | 270) {
                    emu.key_down(crate::input::BbkKey::Enter);
                }
                if matches!(f, 94 | 184 | 274) {
                    emu.key_up();
                }
                if (320..560).contains(&f) && f % 7 == 0 {
                    emu.key_down(crate::input::BbkKey::Right);
                }
                emu.run_frame();
                let px = emu.render_lcd_buffer();
                inks.push(px.iter().filter(|p| **p).count());
            }
            for i in 1..inks.len() - 2 {
                let before = inks[i - 1];
                let cur = inks[i];
                let after = inks[i + 1].max(inks[i + 2]);
                assert!(
                    !(before >= 400 && after >= 400 && cur * 4 < before.min(after)),
                    "{title} frame {i}: transient blank flash ({before} -> {cur} -> {after})"
                );
            }
        }

        // 3. Movement smoothness benchmark across RPG + Action games:
        for (title, warmup, min_vdb_updates) in [
            ("伏魔记 加秘籍.gam", 4000u64, 34usize),
            ("魔塔.gam", 240u64, 50usize),
            ("七剑.gam", 420u64, 48usize),
            ("侠客行.gam", 420u64, 58usize),
            ("冒险岛.gam", 300u64, 60usize),
            ("大乱斗之火影忍者.gam", 360u64, 70usize),
            ("抗日小兵.gam", 300u64, 60usize),
            ("新仙剑奇侠传.gam", 600u64, 70usize),
            ("坦克大战.gam", 300u64, 70usize),
        ] {
            let Ok(gam) = std::fs::read(format!("{game_dir}/{title}")) else {
                continue;
            };
            let mut results = [0usize; 2];
            for (idx, mode) in [
                LcdRefreshMode::ClassicLcd,
                LcdRefreshMode::VirtualDoubleBuffer,
            ]
            .into_iter()
            .enumerate()
            {
                let mut emu = Emulator::new_default();
                emu.set_fast_step(true);
                emu.set_cpu_rate(1.5);
                emu.set_timer_rate(1.5);
                emu.set_lcd_refresh_mode(mode);
                emu.load_rom_8(&rom_8);
                emu.load_rom_e(&rom_e);
                let Ok(()) = emu.load_gam(&gam) else { continue; };

                for f in 0..warmup {
                    if title.starts_with("伏魔记") {
                        if f == 620 || (2750..3950).contains(&f) && f % 45 == 0 {
                            emu.key_down(crate::input::BbkKey::Enter);
                        }
                        if f == 624 || (2750..3950).contains(&f) && f % 45 == 4 {
                            emu.key_up();
                        }
                    } else if f >= 60 && f % 45 == 0 {
                        emu.key_down(crate::input::BbkKey::Enter);
                    } else if f >= 60 && f % 45 == 4 {
                        emu.key_up();
                    }
                    emu.run_frame();
                }

                let mut last_px = emu.render_lcd_buffer();
                let mut updates = 0usize;
                let dirs = [
                    crate::input::BbkKey::Right,
                    crate::input::BbkKey::Down,
                    crate::input::BbkKey::Left,
                    crate::input::BbkKey::Up,
                ];
                for f in 0..300u64 {
                    if f % 4 == 0 {
                        emu.key_down(dirs[((f / 75) % 4) as usize]);
                    }
                    emu.run_frame();
                    let px = emu.render_lcd_buffer();
                    if px != last_px {
                        updates += 1;
                        last_px = px;
                    }
                }
                results[idx] = updates;
            }
            assert!(
                results[1] >= min_vdb_updates,
                "{title}: VDB movement updates {} below minimum {} (ClassicLcd={})",
                results[1],
                min_vdb_updates,
                results[0]
            );
        }
    }

    #[test]
    #[ignore = "requires BBK_GAME_DIR and BBK_ROM_DIR; real-ROM Flash filesystem regression"]
    fn real_game_wulin_xinchuan_new_game_and_continue_do_not_corrupt_flash() {
        let game_dir = std::env::var("BBK_GAME_DIR").expect("BBK_GAME_DIR");
        let rom_dir = std::env::var("BBK_ROM_DIR").expect("BBK_ROM_DIR");
        let Ok(gam) = std::fs::read(format!("{game_dir}/武林新传.gam")) else {
            return;
        };
        let rom_8 = std::fs::read(format!("{rom_dir}/8.BIN")).unwrap();
        let rom_e = std::fs::read(format!("{rom_dir}/E.BIN")).unwrap();

        let mut emu = Emulator::new_default();
        emu.set_fast_step(true);
        emu.set_cpu_rate(1.5);
        emu.set_timer_rate(1.5);
        emu.load_rom_8(&rom_8);
        emu.load_rom_e(&rom_e);
        emu.load_gam(&gam).unwrap();

        for f in 0..1200u64 {
            if matches!(f, 120 | 240 | 360 | 480) {
                emu.key_down(crate::input::BbkKey::Enter);
            }
            if matches!(f, 124 | 244 | 364 | 484) {
                emu.key_up();
            }
            emu.run_frame();
            assert!(
                emu.is_running(),
                "武林新传.gam crashed during initial New Game (`踏上红尘`) at frame {f}: {:?}",
                emu.stop_reason()
            );
        }
        assert_eq!(
            &emu.cpu.memory().flash[0x00D000..0x00D000 + gam.len()],
            gam.as_slice(),
            "loaded .gam payload must remain bit-identical after OS Flash filesystem writes"
        );

        let sram = emu.cpu.memory().export_battery_sram();
        assert!(
            sram.iter().any(|&b| b != 0xFF),
            "expected 武林新传.gam to persist non-empty Flash filesystem save data"
        );

        // Verify both `踏上红尘` (overwrite save) and `再续前缘` (continue save) after cold reboot:
        for (action, press_down) in [("踏上红尘", false), ("再续前缘", true)] {
            let mut rebooted = Emulator::new_default();
            rebooted.set_fast_step(true);
            rebooted.set_cpu_rate(1.5);
            rebooted.set_timer_rate(1.5);
            rebooted.load_rom_8(&rom_8);
            rebooted.load_rom_e(&rom_e);
            rebooted.cpu.memory_mut().load_battery_sram(&sram);
            rebooted.load_gam(&gam).unwrap();

            for f in 0..1000u64 {
                if f == 120 {
                    rebooted.key_down(crate::input::BbkKey::Enter);
                }
                if f == 124 {
                    rebooted.key_up();
                }
                if press_down && f == 220 {
                    rebooted.key_down(crate::input::BbkKey::Down);
                }
                if press_down && f == 224 {
                    rebooted.key_up();
                }
                if matches!(f, 250 | 380 | 500) {
                    rebooted.key_down(crate::input::BbkKey::Enter);
                }
                if matches!(f, 254 | 384 | 504) {
                    rebooted.key_up();
                }
                rebooted.run_frame();
                assert!(
                    rebooted.is_running(),
                    "武林新传.gam crashed on `{action}` after cold reboot at frame {f}: {:?}",
                    rebooted.stop_reason()
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "lockstep_tests.rs"]
mod lockstep_tests;

#[cfg(test)]
mod fast_step_tests {
    use super::*;

    /// BRK (opcode 0x00) must stop the emulator in BOTH step modes — it is
    /// how games signal exit.
    #[test]
    fn brk_stops_emulator_in_both_modes() {
        for fast in [true, false] {
            let mut emu = Emulator::new(&MODEL_4980);
            emu.set_fast_step(fast);
            emu.cpu.memory_mut().ram[0x400] = 0x00; // BRK at PC
            emu.cpu.set_pc(0x0400);
            emu.start();
            let mut guard = 0;
            while emu.is_running() && guard < 100 {
                emu.step();
                guard += 1;
            }
            assert!(!emu.is_running(), "fast_step={} must stop on BRK", fast);
        }
    }

    /// HLE far-call return (PC == 0x02F0) must pop the saved banks and PC in
    /// BOTH step modes. A pushed far call (return_pc 0x0350) comes back.
    #[test]
    fn hle_far_return_works_in_both_modes() {
        for fast in [true, false] {
            let mut emu = Emulator::new(&MODEL_4980);
            emu.set_fast_step(fast);
            // Match the shape load_gam() sets up: banks 5-8 mapped at
            // 0x20D-0x210, HLE return lands on the game entry 0x0350.
            emu.hle_far_calls.push(HleFarCall {
                return_pc: 0x0350,
                banks: [0x20D, 0x20E, 0x20F, 0x210],
            });
            emu.cpu.set_pc(0x02F0);
            let cycles = emu.step();
            assert_eq!(emu.cpu.pc(), 0x0350, "fast_step={} restores entry PC", fast);
            assert_eq!(cycles, 1, "fast_step={} HLE return costs 1 cycle", fast);
        }
    }

    #[test]
    fn irq_entry_masks_interrupts_until_handler_restores_status() {
        let mut emu = Emulator::new_default();
        emu.cpu.set_pc(0x5500);
        emu.cpu.set_sp(0xFF);
        emu.cpu.set_status(0x30);
        emu.cpu.memory_mut().ram[0x04] = 1;
        emu.cpu.memory_mut().ram[0x23A] = 1;
        emu.handle_interrupts();
        assert_eq!(emu.cpu.pc(), 0x034C);
        assert_ne!(emu.cpu.status() & 4, 0);
        assert_eq!(emu.cpu.memory().ram[0x1FD] & 0x10, 0, "IRQ stacks B clear");
        emu.handle_interrupts();
        assert_eq!(emu.cpu.sp(), 0xFC, "pending IRQ must not recursively enter");
    }

    #[test]
    fn fast_interrupt_polling_cannot_alias_cli_sei_loop() {
        let mut emu = Emulator::new_default();
        // 64 instructions: CLI, 62 NOPs, SEI. Old polling always lands masked.
        emu.cpu.memory_mut().ram[0x400] = 0x58;
        emu.cpu.memory_mut().ram[0x401..0x43F].fill(0xEA);
        emu.cpu.memory_mut().ram[0x43F] = 0x78;
        emu.cpu.memory_mut().ram[0x23A] = 0x80;
        emu.cpu.memory_mut().ram[0x04] = 0x80;
        emu.cpu.set_status(0x24);
        for _ in 0..4 {
            emu.cpu.set_pc(0x400);
            for _ in 0..64 { emu.step(); }
        }
        assert_eq!(emu.cpu.memory().ram[0x04] & 0x80, 0);
    }

    /// Key press must raise IRQ line (ISR bit7) and KEYCODE in both modes.
    #[test]
    fn key_down_sets_irq_registers_in_both_modes() {
        for fast in [true, false] {
            let mut emu = Emulator::new(&MODEL_4980);
            emu.set_fast_step(fast);
            emu.key_down(crate::input::BbkKey::Enter);
            assert_eq!(emu.cpu.memory().ram[0x24E] & 0x80, 0x80);
            assert_eq!(emu.cpu.memory().ram[0x04] & 0x80, 0x80);
            emu.key_up();
            assert_eq!(emu.cpu.memory().ram[0x24E], 0);
        }
    }

    /// Sparse interrupt polling must still service a pending keyboard IRQ
    /// within one frame (≤66666 cycles) at 4MHz: the PI flag (ISR bit7)
    /// gets acknowledged (cleared) by handle_interrupts.
    #[test]
    fn fast_mode_services_keyboard_irq_within_a_frame() {
        let mut emu = Emulator::new(&MODEL_4980);
        emu.set_fast_step(true);
        // Enable keyboard interrupt: IER bit7. Keep the I flag CLEAR so
        // handle_interrupts actually runs (status & 0x04 == 0).
        emu.cpu.memory_mut().ram[0x23A] = 0x80; // IER PI enable
        emu.cpu.set_status(emu.cpu.status() & !0x04);
        // Park PC in an infinite loop: JMP self (4C 00 04).
        emu.cpu.memory_mut().ram[0x400] = 0x4C;
        emu.cpu.memory_mut().ram[0x401] = 0x00;
        emu.cpu.memory_mut().ram[0x402] = 0x04;
        emu.cpu.set_pc(0x0400);
        emu.key_down(crate::input::BbkKey::Enter);
        assert_eq!(emu.cpu.memory().ram[0x04] & 0x80, 0x80, "PI flag raised");
        for _ in 0..66666 {
            emu.step();
            if emu.cpu.memory().ram[0x04] & 0x80 == 0 {
                // PI flag acknowledged — the sparse poll served the IRQ.
                return;
            }
        }
        panic!("keyboard PI flag never serviced within one frame");
    }

    /// The legacy instrumented path must still serve interrupts too
    /// (behavioural parity between the two step modes).
    #[test]
    fn slow_mode_services_keyboard_irq_within_a_frame() {
        let mut emu = Emulator::new(&MODEL_4980);
        emu.set_fast_step(false);
        emu.cpu.memory_mut().ram[0x23A] = 0x80;
        emu.cpu.set_status(emu.cpu.status() & !0x04);
        emu.cpu.memory_mut().ram[0x400] = 0x4C;
        emu.cpu.memory_mut().ram[0x401] = 0x00;
        emu.cpu.memory_mut().ram[0x402] = 0x04;
        emu.cpu.set_pc(0x0400);
        emu.key_down(crate::input::BbkKey::Enter);
        for _ in 0..66666 {
            emu.step();
            if emu.cpu.memory().ram[0x04] & 0x80 == 0 {
                return;
            }
        }
        panic!("keyboard PI flag never serviced within one frame");
    }
}
