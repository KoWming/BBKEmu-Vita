//! Host cost breakdown of one emulated frame.
//!
//! The Vita has to fit the whole frame - emulate, decode the LCD, upscale,
//! draw the bezel, hand the buffer to `sceDisplay` - into 16.7 ms. This module
//! measures each stage separately on the host so a regression can be attributed
//! to one stage instead of "it got slower".
//!
//! ```text
//! cargo test -p bbkemu-vita --release perf_ -- --ignored --nocapture
//! ```
//!
//! Set `BBK_GAME` (a `.gam` path) to profile a specific title, and
//! `BBK_PERF_SCALE` to try another zoom level.

use super::*;
use std::time::Instant;

const DEFAULT_GAME: &str = "魔塔.gam";
const FRAMES: u64 = 600;
const WARMUP: u64 = 60;

/// Load the game plus both ROMs, or `None` when the assets are absent (the
/// test then falls back to a synthetic frame so it still measures the drawing
/// stages).
fn load_real() -> Option<Emulator> {
    let game = std::env::var("BBK_GAME").unwrap_or_else(|_| DEFAULT_GAME.to_string());
    let games = std::env::var("BBK_GAME_DIR").unwrap_or_else(|_| {
        "/vol1/1000/DeepSeek Work/BBKEmu/BBK_ROM_GAMES/games".to_string()
    });
    let roms = std::env::var("BBK_ROM_DIR")
        .unwrap_or_else(|_| "/vol1/1000/DeepSeek Work/BBKEmu/BBK_ROM_GAMES/roms/4980".to_string());
    let gam = std::fs::read(Path::new(&games).join(&game)).ok()?;
    let quirks = std::fs::read(Path::new(&roms).join("8.BIN")).ok()?;
    let os = std::fs::read(Path::new(&roms).join("E.BIN")).ok()?;

    let mut emu = Emulator::new(&bbkemu_core::model::MODEL_4980);
    emu.set_fast_step(true);
    emu.load_rom_8(&quirks);
    emu.load_rom_e(&os);
    emu.load_gam(&gam);
    emu.start();
    Some(emu)
}

fn synthetic() -> Emulator {
    let mut emu = Emulator::new(&bbkemu_core::model::MODEL_4980);
    emu.set_fast_step(true);
    emu.cpu.memory_mut().bank_switch.set(5, 0x20D);
    emu.cpu.memory_mut().flash[0xD500..0xD503].copy_from_slice(&[0x4C, 0x00, 0x55]);
    emu.cpu.set_pc(0x5500);
    emu.start();
    emu
}

#[test]
#[ignore = "host benchmark; run explicitly with --release"]
fn perf_frame_breakdown() {
    let mut emu = load_real().unwrap_or_else(synthetic);
    let scale = std::env::var("BBK_PERF_SCALE")
        .ok()
        .and_then(|s| s.parse::<u8>().ok())
        .unwrap_or(5);
    let mut lcd = vec![0u16; 159 * 96];
    let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
    let cfg = Config::default();
    let ghost = ui_text::ghost_frames(cfg.ghosting);

    let mut t_emu = 0f64;
    let mut t_decode = 0f64;
    let mut t_blit = 0f64;

    let total = FRAMES + WARMUP;
    for frame in 0..total {
        let a = Instant::now();
        emu.run_frame();
        let b = Instant::now();
        emu.render_lcd_with_orientation(&mut lcd, ghost);
        let c = Instant::now();
        blit_lcd(&mut fb, &lcd, true, scale, ScreenFilter::Sharp, ui::DECK.panel_backdrop);
        let d = Instant::now();
        if frame >= WARMUP {
            t_emu += (b - a).as_secs_f64();
            t_decode += (c - b).as_secs_f64();
            t_blit += (d - c).as_secs_f64();
        }
    }

    let n = FRAMES as f64;
    let (emu_ms, dec_ms, blit_ms) = (t_emu / n * 1e3, t_decode / n * 1e3, t_blit / n * 1e3);
    let sum = emu_ms + dec_ms + blit_ms;
    println!("perf: scale={scale} frames={FRAMES}");
    println!("  emulate   {emu_ms:7.3} ms/frame");
    println!("  decode    {dec_ms:7.3} ms/frame");
    println!("  blit      {blit_ms:7.3} ms/frame");
    println!("  sum       {sum:7.3} ms/frame ({:.0} fps host)", 1e3 / sum);
    // A9 at 444 MHz is roughly an order of magnitude slower per core than a
    // desktop x86 core for this kind of scalar integer work.
    println!("  sum x8    {:7.1} ms/frame ({:.0} fps est. on Vita)", sum * 8.0, 1e3 / (sum * 8.0));

    assert!(sum < 12.0, "host frame budget regression: {sum:.3} ms");
}

#[test]
fn perf_window_averages_the_stages_and_flags_a_slow_frame() {
    let mut perf = Perf::default();
    // One window of 45 ms frames: 2.4 emulate + 0.9 decode + 3.6 blit +
    // 0.6 chrome + 39.0 hand-over, parked on the vblank for 16 ms.
    perf.emulate = 144_000;
    perf.decode = 54_000;
    perf.blit = 216_000;
    perf.chrome = 36_000;
    perf.present = 2_340_000;
    perf.wait = 960_000;
    for _ in 0..Perf::WINDOW {
        perf.tick(45_000);
    }
    assert_eq!(perf.avg[0], 2.4);
    assert_eq!(perf.avg[2], 3.6);
    assert_eq!(perf.avg[4], 39.0);
    assert!(!perf.auto, "one slow window must not raise the HUD");

    // A second slow window confirms it, and the accumulators restarted.
    for _ in 0..Perf::WINDOW {
        perf.tick(45_000);
    }
    assert!(perf.auto, "two slow windows should show the HUD");
    assert_eq!(perf.avg[0], 0.0, "accumulators must reset each window");

    // A comfortable window hides it again.
    perf.emulate = 60_000;
    for _ in 0..Perf::WINDOW {
        perf.tick(2_000);
    }
    assert!(!perf.auto, "a fast window must hide the HUD");
}

#[test]
fn perf_hud_reports_each_stage_and_paints_over_the_lcd() {
    let mut perf = Perf {
        avg: [2.4, 0.9, 3.6, 0.6, 39.0, 16.0, 0.0],
        ..Default::default()
    };
    perf.auto = true;
    let lines = perf_hud_lines(&perf, 15.0, (444, 222));
    assert!(lines[0].starts_with("EMU  2.40"), "{}", lines[0]);
    assert!(lines[0].contains("BLT  3.60"), "{}", lines[0]);
    assert!(lines[1].starts_with("CPY 39.00"), "{}", lines[1]);
    assert!(lines[2].contains("FPS  15.0"), "{}", lines[2]);
    assert!(lines[2].ends_with("CLK 444/222"), "{}", lines[2]);

    // The plate must be visible over whatever the LCD drew underneath.
    let mut fb = vec![ui::DECK.panel_bg; SCREEN_WIDTH * SCREEN_HEIGHT];
    draw_overlay_lines(&mut fb, &lines);
    let ink = fb.iter().filter(|p| **p == PERF_HUD_INK).count();
    assert!(ink > 200, "hud ink barely drawn: {ink} px");
    let plate = fb.iter().filter(|p| **p == PERF_HUD_PLATE).count();
    assert!(plate > 5_000, "hud plate too small: {plate} px");
}

/// Idle vs. hold-to-move cost of one emulated frame.
///
/// A parked game sets the halt bit and `run_frame` skips it 400 cycles at a
/// time almost for free; a moving game redraws and executes every cycle. The
/// hardware readout dropped from 30 to 15 fps while walking, so this puts a
/// number on how much more emulate + decode + blit costs in that state.
///
/// ```text
/// BBK_GAME=七剑.gam cargo test -p bbkemu-vita --release perf_idle_vs_moving -- --ignored --nocapture
/// ```
#[test]
#[ignore = "host benchmark; run explicitly with --release"]
fn perf_idle_vs_moving() {
    use bbkemu_core::input::BbkKey;
    let Some(mut emu) = load_real() else { return };
    for f in 0..1200u32 {
        if f % 120 == 60 { emu.key_down(BbkKey::Enter); }
        if f % 120 == 64 { emu.key_up(); }
        emu.run_frame();
    }
    let mut lcd = vec![0u16; 159 * 96];
    let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
    let ghost = ui_text::ghost_frames(Config::default().ghosting);
    let mut measure = |label: &str, emu: &mut Emulator, hold: Option<BbkKey>| {
        let (mut te, mut tr) = (0f64, 0f64);
        let mut halted = 0u32;
        for f in 0..FRAMES {
            if let Some(k) = hold { if f % 7 == 0 { emu.key_down(k); } }
            let a = Instant::now();
            emu.run_frame();
            let b = Instant::now();
            if emu.cpu.memory().ram[0x200] & 0x08 != 0 { halted += 1; }
            emu.render_lcd_with_orientation(&mut lcd, ghost);
            blit_lcd(&mut fb, &lcd, true, 5, ScreenFilter::Sharp, ui::DECK.panel_backdrop);
            let c = Instant::now();
            te += (b - a).as_secs_f64();
            tr += (c - b).as_secs_f64();
        }
        let n = FRAMES as f64;
        println!("  {label:<6} emulate {:6.3} ms  render {:6.3} ms  halted-at-end {:3}/{}",
            te / n * 1e3, tr / n * 1e3, halted, FRAMES);
    };
    println!("perf_idle_vs_moving: {}", std::env::var("BBK_GAME").unwrap_or(DEFAULT_GAME.into()));
    measure("idle", &mut emu, None);
    measure("right", &mut emu, Some(BbkKey::Right));
    emu.key_up();
    measure("idle", &mut emu, None);
    measure("down", &mut emu, Some(BbkKey::Down));
    emu.key_up();
    measure("left", &mut emu, Some(BbkKey::Left));
    emu.key_up();
}


/// Drive real game frames through decode, blit, bezel, a toggling HUD and
/// the dirty-row presentation into two simulated display blocks. After every
/// frame the block that was presented must equal the frame exactly. Returns
/// the share of screen rows copied per frame.
fn present_rows_run(frames: usize, filter: ScreenFilter) -> Option<f64> {
    use bbkemu_core::input::BbkKey;
    let mut emu = load_real()?;
    for f in 0..1200u32 {
        if f % 120 == 60 { emu.key_down(BbkKey::Enter); }
        if f % 120 == 64 { emu.key_up(); }
        emu.run_frame();
    }
    let cfg = Config { render: filter, ..Config::default() };
    let ghost = ui_text::ghost_frames(cfg.ghosting);
    let ui = Ui::new(&touch_keyboard());
    let layout = Layout { landscape: cfg.landscape, scale: cfg.scale, render: cfg.render, skin: ui.skin };
    let mut lcd = vec![0u16; 159 * 96];
    let mut scratch = BlitScratch::default();
    let n = SCREEN_WIDTH * SCREEN_HEIGHT;
    let mut fbs = [vec![0u32; n], vec![0u32; n]];
    let mut dsts = [vec![0u32; n], vec![0u32; n]];
    let mut shown = [Shown::default(), Shown::default()];
    let dirs = [BbkKey::Right, BbkKey::Down, BbkKey::Left, BbkKey::Up];
    let mut copied_total = 0usize;
    for f in 0..frames {
        if f % 7 == 0 { emu.key_down(dirs[(f / 150) % 4]); }
        emu.run_frame();
        emu.set_lcd_frame_dt_us(EMULATED_FRAME_US);
        emu.render_lcd_with_orientation(&mut lcd, ghost);
        let b = f % 2;
        blit_lcd_into(&mut fbs[b], &lcd, cfg.landscape, cfg.scale as u8, cfg.render, ui.skin.panel_backdrop, &mut scratch);
        let (bx, by, bw, bh) = lcd_rect(cfg.landscape, cfg.scale as u8);
        ui.draw_bezel(&mut fbs[b], bx, by, bw, bh);
        let mut overlay = Vec::new();
        if (f / 90) % 2 == 1 {
            overlay.push(draw_overlay_lines(&mut fbs[b], &["HUD".to_string(), format!("FRAME {f}")]));
        }
        let rows = plan_rows(&mut shown[b], Some(layout), &lcd, &overlay);
        let copied = unsafe { copy_rows_to_scanout(&fbs[b], dsts[b].as_mut_ptr(), rows.as_deref()) };
        assert!(dsts[b] == fbs[b], "{filter:?} frame {f}: display block differs from the frame");
        if f >= 2 { copied_total += copied; }
    }
    Some(copied_total as f64 * 100.0 / ((frames - 2) * SCREEN_HEIGHT) as f64)
}

/// Presenting only the dirty rows must leave each display block exactly
/// equal to the frame drawn for it, for both screen filters.
#[test]
fn dirty_row_presentation_matches_full_frames() {
    for filter in [ScreenFilter::Sharp, ScreenFilter::Dots] {
        if present_rows_run(400, filter).is_none() {
            return;
        }
    }
}

/// Share of screen rows copied per frame while walking.
///
/// ```text
/// BBK_GAME=魔塔.gam cargo test -p bbkemu-vita --release perf_present_rows -- --ignored --nocapture
/// ```
#[test]
#[ignore = "host benchmark; run explicitly with --release"]
fn perf_present_rows() {
    for filter in [ScreenFilter::Sharp, ScreenFilter::Dots] {
        if let Some(share) = present_rows_run(900, filter) {
            println!(
                "perf_present_rows: {} {filter:?}: {share:.1}% of screen rows copied per frame",
                std::env::var("BBK_GAME").unwrap_or(DEFAULT_GAME.into())
            );
        }
    }
}
