//! Host benchmark: measures full-frame emulation cost with the fast path
//! vs. the legacy instrumented path, plus LCD render cost. Synthetic
//! workload (JMP self loop + timer activity), no game assets required.
//!
//! Run:
//! ```text
//! cargo test -p bbkemu-core --release --test bench_fast_step -- --nocapture
//! ```

use bbkemu_core::emulator::Emulator;
use bbkemu_core::model::MODEL_4980;

const WARMUP_FRAMES: u64 = 20;
const MEASURE_FRAMES: u64 = 300;

fn make_emu(fast: bool) -> Emulator {
    let mut emu = Emulator::new(&MODEL_4980);
    emu.set_fast_step(fast);
    // Park the CPU in a JMP-self loop at 0x0400; timers keep ticking via
    // run_frame's update_timers path, matching idle-frame behaviour.
    emu.cpu.memory_mut().ram[0x400] = 0x4C;
    emu.cpu.memory_mut().ram[0x401] = 0x00;
    emu.cpu.memory_mut().ram[0x402] = 0x04;
    emu.cpu.set_pc(0x0400);
    emu
}

fn bench_frames(fast: bool, frames: u64) -> std::time::Duration {
    let mut emu = make_emu(fast);
    let mut lcd = [false; 159 * 96];
    let start = std::time::Instant::now();
    for _ in 0..frames {
        emu.run_frame();
        lcd.copy_from_slice(&emu.render_lcd_buffer());
    }
    start.elapsed() / frames as u32
}

#[test]
fn frame_cost_fast_vs_slow() {
    // Warmup both paths (populate caches, branch predictors are host-side
    // but JIT-free — this is plain interpretation).
    let _ = bench_frames(true, WARMUP_FRAMES);
    let _ = bench_frames(false, WARMUP_FRAMES);

    let fast = bench_frames(true, MEASURE_FRAMES);
    let slow = bench_frames(false, MEASURE_FRAMES);

    println!("fast_step frame cost : {fast:?} (target: <16.6ms for 60fps)");
    println!("instrumented frame   : {slow:?}");
    println!("speedup              : {:.2}x", slow.as_nanos() as f64 / fast.as_nanos() as f64);

    // The fast path must clear one emulated frame well inside the 60Hz
    // budget on this host (Vita has ~2.7x less single-core throughput than
    // a modern x86 core, so keep a 10x safety margin).
    assert!(
        fast < std::time::Duration::from_millis(16),
        "fast path frame cost {fast:?} exceeds host budget"
    );
}
