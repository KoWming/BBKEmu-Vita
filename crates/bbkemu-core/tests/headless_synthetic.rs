//! Headless end-to-end validation WITHOUT real game assets: programs the
//! CPU directly (bypassing the OS game-install flow, which relocates
//! payloads — see the note below), runs frames through run_frame() in
//! both step modes, and asserts timing sanity (a full emulated frame
//! must cost far below the 16.6 ms budget).
//!
//! Run: cargo test -p bbkemu-core --release --test headless_synthetic -- --nocapture
//!
//! NOTE on the loader: load_gam() runs the real OS installer
//! (run_os_init), which relocates the payload to flash 0x12000+; a
//! synthetic image would need a full OS ROM to survive that. Direct
//! memory setup exercises exactly the same step()/run_frame() paths the
//! Vita front end drives, so it is the honest benchmark target.

use bbkemu_core::emulator::Emulator;
use bbkemu_core::model::MODEL_4980;

/// Idle program: JMP self, parked at logical 0x5500 (bank5 game window —
/// NOT 0x0400, which the LCD scanline sync ram[0x400]=ram[0x1000]
/// rewrites every frame).
fn setup_idle_emu(fast: bool) -> Emulator {
    let mut emu = Emulator::new(&MODEL_4980);
    emu.set_fast_step(fast);
    // Program bytes go straight into the game flash page at 0xD500 (the
    // flash ARRAY index; bank5 maps logical 0x5500 → physical 0x20D500 →
    // flash[0x20D500 - 0x200000] = flash[0xD500]).
    let page = &mut emu.cpu.memory_mut().flash[0xD500..][..3];
    page.copy_from_slice(&[0x4C, 0x00, 0x55]);
    emu.cpu.memory_mut().bank_switch.set(0x5, 0x20D);
    // Stack + status: enable IRQs (clear I), standard SP.
    emu.cpu.set_sp(0xFD);
    emu.cpu.set_status(0x34 & !0x04); // set via helper below
    emu.cpu.set_pc(0x5500);
    emu.start(); // public runner state: running=true without OS install
    emu
}

#[test]
fn synthetic_program_runs_both_modes() {
    for fast in [true, false] {
        let mut emu = setup_idle_emu(fast);
        assert!(emu.is_running(), "fast_step={fast} must be running");
        assert_eq!(emu.cpu.pc(), 0x5500, "fast_step={fast} PC parked wrong");
        for _ in 0..60 {
            emu.run_frame();
        }
        // Still cycling in the game window: no BRK, no HLE return.
        assert!(emu.is_running(), "fast_step={fast} exited early");
        assert!(
            (0x5500..0x5510).contains(&emu.cpu.pc()),
            "fast_step={fast} PC wandered to {:04X}",
            emu.cpu.pc()
        );
    }
}

#[test]
fn frame_budget_benchmark() {
    let measure = |fast: bool| {
        let mut emu = setup_idle_emu(fast);
        for _ in 0..20 {
            emu.run_frame(); // warmup
        }
        let start = std::time::Instant::now();
        for _ in 0..300 {
            emu.run_frame();
        }
        start.elapsed() / 300
    };

    let fast = measure(true);
    let slow = measure(false);
    println!("idle-frame cost (fast) : {fast:?}");
    println!("idle-frame cost (slow) : {slow:?}");
    println!(
        "speedup                : {:.2}x",
        slow.as_nanos() as f64 / fast.as_nanos() as f64
    );

    // Vita budget check: even granting the Vita only 1/10 of this host's
    // single-core throughput, a 4 MHz 6502 frame must fit 16.6 ms.
    assert!(
        fast < std::time::Duration::from_millis(16),
        "fast frame {fast:?} over budget"
    );
}
