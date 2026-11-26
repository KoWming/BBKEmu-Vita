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
    emu.cpu.memory_mut().set_bank(5, 0x20D);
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
    let layout = Layout {
        landscape: cfg.landscape,
        scale: cfg.scale,
        render: cfg.render,
        skin: ui.skin,
        keyboard: false,
        pressed_key: None,
    };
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

#[test]
fn fast_avg3_and_half_rgb_match_reference() {
    for a in (0u32..=255).step_by(7) {
        for b in (0u32..=255).step_by(13) {
            for c in (0u32..=255).step_by(17) {
                let pa = 0xFF00_0000 | (c << 16) | (b << 8) | a;
                let pb = 0xFF00_0000 | (a << 16) | (c << 8) | b;
                let pc = 0xFF00_0000 | (b << 16) | (a << 8) | c;
                let got = avg3(pa, pb, pc);
                let expected_ch = ((a + b + c) / 3) & 0xFF;
                let expected = 0xFF00_0000 | (expected_ch << 16) | (expected_ch << 8) | expected_ch;
                assert_eq!(got, expected, "avg3 mismatch for ({a}, {b}, {c})");
                let h = half_rgb(pa);
                let exp_h = 0xFF00_0000 | ((c * 4 / 8) << 16) | ((b * 4 / 8) << 8) | (a * 4 / 8);
                assert_eq!(h, exp_h, "half_rgb mismatch for ({a}, {b}, {c})");
            }
        }
    }
    // Exhaustively check every single 3-channel sum 0..=765.
    for s in 0u32..=765 {
        let a = s.min(255);
        let b = s.saturating_sub(255).min(255);
        let c = s.saturating_sub(510).min(255);
        let got = avg3(0xFF00_0000 | a, 0xFF00_0000 | b, 0xFF00_0000 | c) & 0xFF;
        assert_eq!(got, s / 3, "sum {s}");
    }
}

/// Verify that incremental dirty-row `blit_blocks_dirty` + `copy_spans_to_scanout`
/// + cached HUD produces pixel-for-pixel identical output to a full redraw on
/// both double buffers, including when the HUD overlaps the LCD (scale=5),
/// when the HUD updates/toggles/shrinks, and across Sharp & Dots filters.
#[test]
fn incremental_render_and_column_spans_match_full_redraw() {
    let dir = std::env::temp_dir().join(format!(
        "bbkemu-inc-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);

    for (scale, filter) in [
        (3u32, ScreenFilter::Sharp),
        (5u32, ScreenFilter::Sharp),
        (3u32, ScreenFilter::Dots),
        (5u32, ScreenFilter::Dots),
    ] {
        let mut state = behavior_tests::app(&dir);
        state.menu_open = false;
        state.keyboard_visible = false;
        state.cfg.landscape = true;
        state.cfg.scale = scale;
        state.cfg.render = filter;
        state.cfg.ghosting = 0;
        state.cfg.diagnostics = false;
        state.perf.auto = false;
        state.perf_hud_visible = false;
        state.ui.skin = state.cfg.skin.palette();

        let n = SCREEN_WIDTH * SCREEN_HEIGHT;
        let mut cdram = [vec![0u32; n], vec![0u32; n]];
        let mut ref_fb = vec![0u32; n];
        let mut ref_scratch = BlitScratch::default();

        // Advance host clock past the 6s boot banner by mutating RAM LCD bytes directly.
        // We exercise `render_and_plan` via a deterministic synthetic sequence:
        // f=0..1: full redraw (both buffers warm)
        // f=2..3: unchanged LCD (0 pixels copied!)
        // f=4..7: partial LCD top/middle/bottom row writes
        // f=8..11: HUD turns ON (overlaps LCD at scale=5!)
        // f=12..15: HUD window_gen bumps with shrinking width (AWK 66667 -> AWK 0)
        // f=16..19: LCD changes right underneath HUD + elsewhere
        // f=20..23: HUD turns OFF cleanly restoring backdrop/bezel/LCD
        // f=24..25: menu opens then closes -> full redraw recovery
        let mut zero_copy_frames = 0usize;
        let mut incremental_frames = 0usize;
        for f in 0..28usize {
            // f=0..1: boot banner visible (now_ms=1000) -> full redraw
            // f=2..3: boot banner vanished (now_ms=10_000) -> full redraw clears banner on both buffers
            // f=4..5: unchanged LCD -> incremental, 0 pixels copied!
            // f=6..8: partial LCD top/middle/bottom row writes -> incremental partial spans
            // f=9: unchanged LCD -> incremental, 0 pixels copied!
            // f=10..13: HUD turns ON (overlaps LCD at scale=5!)
            // f=14..17: HUD window_gen bumps with shrinking width (AWK 66667 -> AWK 0)
            // f=18..21: LCD changes right underneath HUD + elsewhere
            // f=22..25: HUD turns OFF cleanly restoring backdrop/bezel/LCD
            // f=26..27: menu opens then closes -> full redraw recovery
            let now_ms = if f < 2 { 1_000 } else { 10_000 };
            let ram = &mut state.emu.cpu.memory_mut().ram;
            match f {
                6 => {
                    ram[0x0400 + 20 * 20] ^= 0xAA;
                }
                7 => {
                    ram[0x0400 + 21 * 20 + 5] ^= 0x55;
                }
                8 => {
                    ram[0x0400 + 50 * 20 + 10] ^= 0xFF;
                }
                10 => {
                    state.perf_hud_visible = true;
                    state.perf.last_awake = 66_667;
                    state.perf.window_gen = state.perf.window_gen.wrapping_add(1);
                }
                14 => {
                    state.perf.last_awake = 0;
                    state.perf.window_gen = state.perf.window_gen.wrapping_add(1);
                }
                18 => {
                    // Row 2 of LCD sits under the HUD at scale=5!
                    ram[0x0400 + 2 * 20 + 2] ^= 0xF0;
                    ram[0x0400 + 40 * 20 + 8] ^= 0x0F;
                }
                22 => {
                    state.perf_hud_visible = false;
                }
                26 => {
                    state.menu_open = true;
                }
                27 => {
                    state.menu_open = false;
                }
                _ => {}
            }

            let b = f % 2;
            let spans = render_and_plan_at(&mut state, now_ms);
            let (_rows, pixels) = unsafe {
                copy_spans_to_scanout(&state.frame_fb, cdram[b].as_mut_ptr(), spans.as_ref())
            };
            if spans.is_some() {
                incremental_frames += 1;
                if pixels == 0 {
                    zero_copy_frames += 1;
                }
            }

            // Build independent full-redraw reference for game frames!
            if !state.menu_open {
                blit_lcd_into_for(
                    &mut ref_fb,
                    &state.lcd_buf,
                    state.cfg.landscape,
                    state.cfg.scale as u8,
                    state.keyboard_visible,
                    state.cfg.render,
                    state.ui.skin.panel_backdrop,
                    &mut ref_scratch,
                );
                let (bx, by, bw, bh) = lcd_rect_for(
                    state.cfg.landscape,
                    state.cfg.scale as u8,
                    state.keyboard_visible,
                );
                state.ui.draw_bezel(&mut ref_fb, bx, by, bw, bh);
                if state.keyboard_visible {
                    state.ui.draw_keyboard(&mut ref_fb);
                }
                if now_ms < 6000 {
                    let msg = ui_text::banner(BUILD_TAG);
                    let w = ui_helpers::text_width(&msg, 2) + 20;
                    ui_helpers::fill_rect(&mut ref_fb, 8, 8, w, 34, 0xFF000000);
                    ui_helpers::draw_text(&mut ref_fb, 18, 16, &msg, 0xFFFFC857, 2);
                }
                if state.perf_hud_visible {
                    draw_overlay_lines(&mut ref_fb, &state.hud_cache.lines);
                }
                assert!(
                    cdram[b] == ref_fb,
                    "scale={scale} filter={filter:?} frame={f}: incremental scanout differs from full redraw"
                );
            }
            std::mem::swap(&mut state.frame_fb, &mut state.fb_front);
            std::mem::swap(&mut state.frame_shown, &mut state.front_shown);
        }
        assert!(
            incremental_frames >= 16,
            "scale={scale} filter={filter:?}: expected incremental path on most frames, got {incremental_frames}"
        );
        assert!(
            zero_copy_frames >= 4,
            "scale={scale} filter={filter:?}: expected unchanged frames to copy 0 px, got {zero_copy_frames}"
        );
    }

    // Also verify docked BBK 4988 keyboard mode: elevated LCD stays crisp and
    // incremental scanout skips keyboard redraws & unchanged frames, while
    // pressing/releasing a key repaints the key highlight pixel-identically.
    let mut state = behavior_tests::app(&dir);
    state.running_game = true;
    state.menu_open = false;
    state.keyboard_visible = true;
    state.cfg.landscape = true;
    state.cfg.scale = 5; // must clamp to 3x in docked upper viewport
    state.cfg.render = ScreenFilter::Sharp;
    state.cfg.ghosting = 0;
    state.cfg.diagnostics = false;
    state.perf.auto = false;
    state.ui.skin = state.cfg.skin.palette();
    state.emu.set_lcd_orientation(core_orientation(true));
    let mut cdram = [
        vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT],
        vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT],
    ];
    let mut ref_fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
    let mut ref_scratch = BlitScratch::default();
    let mut inc = 0usize;
    let mut zero = 0usize;
    for f in 0..16 {
        let now_ms = 8000 + f as u64 * 17;
        match f {
            4 => { state.emu.cpu.memory_mut().ram[0x0400 + 20 * 20 + 5] ^= 0xFF; }
            8 => { state.held_key = Some(BbkKey::Enter); state.ui.mark_pressed(BbkKey::Enter, true); }
            12 => { state.held_key = None; state.ui.clear_pressed(); }
            _ => {}
        }
        let b = f % 2;
        let spans = render_and_plan_at(&mut state, now_ms);
        let (_rows, pixels) = unsafe {
            copy_spans_to_scanout(&state.frame_fb, cdram[b].as_mut_ptr(), spans.as_ref())
        };
        if spans.is_some() {
            inc += 1;
            if pixels == 0 {
                zero += 1;
            }
        }
        blit_lcd_into_for(&mut ref_fb, &state.lcd_buf, true, 5, true, ScreenFilter::Sharp, state.ui.skin.panel_backdrop, &mut ref_scratch);
        let (bx, by, bw, bh) = lcd_rect_for(true, 5, true);
        state.ui.draw_bezel(&mut ref_fb, bx, by, bw, bh);
        state.ui.draw_keyboard(&mut ref_fb);
        assert!(cdram[b] == ref_fb, "docked keyboard frame={f} diverged from full redraw");
        std::mem::swap(&mut state.frame_fb, &mut state.fb_front);
        std::mem::swap(&mut state.frame_shown, &mut state.front_shown);
    }
    assert!(inc >= 8, "expected incremental updates with docked keyboard open, got {inc}");
    assert!(zero >= 2, "expected 0-px scanout on steady docked keyboard frames, got {zero}");
    let _ = std::fs::remove_dir_all(&dir);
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
