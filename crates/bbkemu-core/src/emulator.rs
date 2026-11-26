//! Main emulator orchestrator

use std::collections::VecDeque;

use anyhow::{bail, ensure, Result};

use crate::audio::Audio;
use crate::cheat::CheatEngine;
use crate::cpu::CpuWrapper;
use crate::debug::Debugger;
use crate::gam::GamFile;
use crate::input::{BbkKey, Input};
use crate::lcd::{Lcd, LcdOrientation, LcdTheme};
use crate::memory::Memory;
use crate::model::{BbkModel, MODEL_4980};
use crate::save::SaveState;

#[cfg(test)]
#[path = "graphics_state_tests.rs"]
mod graphics_state_tests;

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
    /// CPU clock rate multiplier (1.0 = normal speed)
    cpu_rate: f32,
    /// Timer clock rate multiplier (1.0 = normal speed)
    timer_rate: f32,
    /// Whether the emulator is running
    running: bool,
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
            cpu_rate: 1.0,
            timer_rate: 1.0,
            running: false,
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
        self.frame_count = 0;
        self.timer_cycle_remainder = 0;
        self.hle_far_calls.clear();
        let repeat_interval = self.input.min_repeat_interval();
        self.input = Input::new();
        self.input.set_min_repeat_interval(repeat_interval);
        self.cpu.memory_mut().reset_game();
        self.cpu.memory_mut().init();
        self.lcd_ram_valid = false;
        self.lcd_rgb_key = None;
        self.lcd.clear();
        self.cpu.power_on();
        self.cpu.reset();
        self.run_os_init()?;

        // Load game into flash at 0x20D000
        let flash_offset = 0xD000;
        let game_data = &gam.data;
        let end = (flash_offset + game_data.len()).min(self.cpu.memory().flash.len());
        self.cpu.memory_mut().flash[flash_offset..end]
            .copy_from_slice(&game_data[..end - flash_offset]);

        // Setup flash headers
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

        while cycles_run < cycles_per_frame && self.running {
            let halted = self.cpu.memory().ram[0x200] & 0x08 != 0;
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
                log::error!("CPU made no progress at 0x{:04X}; stopping", self.cpu.pc());
                self.running = false;
                break;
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

    /// Decode LCD RAM into `self.lcd_pixels`, skipping work when `ram[0x0400..0x1000]`
    /// has not changed since the previous decode. Returns `true` if decoded pixels updated.
    fn decode_lcd_ram_cached(&mut self) -> bool {
        self.cpu.memory_mut().ram[0x400] = self.cpu.memory().ram[0x1000];
        let src = &self.cpu.memory().ram[0x0400..0x1000];
        if self.lcd_ram_valid && src == &self.lcd_ram_cache[..] {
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

        if theme.ghosting > 0 {
            self.lcd.render_with_ghosting(buf, &self.lcd_pixels, &theme);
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
        let key = (self.lcd_theme.bg, self.lcd_theme.fg, ghosting, self.lcd_orientation);
        if !pixels_changed && self.lcd_rgb_key == Some(key) && (ghosting == 0 || self.lcd.is_settled()) {
            buf[..159 * 96].copy_from_slice(&self.lcd_rgb_cache[..]);
            return;
        }

        let mut theme = self.lcd_theme;
        theme.ghosting = ghosting;

        match self.lcd_orientation {
            LcdOrientation::Portrait => {
                if theme.ghosting > 0 {
                    self.lcd.render_with_ghosting(buf, &self.lcd_pixels, &theme);
                } else {
                    for (dst, &lit) in buf.iter_mut().zip(self.lcd_pixels.iter()) {
                        *dst = if lit { theme.fg } else { theme.bg };
                    }
                }
                if ghosting == 0 || self.lcd.is_settled() {
                    self.lcd_rgb_cache.copy_from_slice(&buf[..159 * 96]);
                    self.lcd_rgb_key = Some(key);
                } else {
                    self.lcd_rgb_key = None;
                }
            }
            LcdOrientation::Landscape => {
                let portrait = &mut *self.lcd_scratch;
                if theme.ghosting > 0 {
                    self.lcd.render_with_ghosting(portrait, &self.lcd_pixels, &theme);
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
                if ghosting == 0 || self.lcd.is_settled() {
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

    /// Stop the emulator
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// (Re)start the emulator loop without reloading a game.
    /// Used by front ends to resume after stop(), and by tests/headsless
    /// harnesses that program memory directly instead of load_gam().
    pub fn start(&mut self) {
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
        self.lcd_ram_valid = false;
        self.lcd_rgb_key = None;
        self.lcd.mark_unsettled();
        Ok(())
    }

    /// Get debugger
    pub fn debugger(&mut self) -> &mut Debugger {
        &mut self.debug
    }
}

fn decode_lcd_byte(pixels: &mut [bool; 159 * 96], y: usize, x: usize, byte: u8) {
    for bit in 0..8 {
        if x + bit < 159 {
            pixels[y * 159 + x + bit] = byte & (1 << (7 - bit)) != 0;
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
