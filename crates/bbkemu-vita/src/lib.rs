//! bbkemu-vita — BBK electronic dictionary game emulator for PSVita.
//!
//! Static-library homebrew frontend built on top of the platform
//! independent `bbkemu-core`. Renders the 159x96 monochrome LCD into a
//! 960x544 ABGR framebuffer through `sceDisplay`, pumps square-wave
//! audio through `sceAudioOut`, and maps `sceCtrl`/`sceTouch` input to
//! the 60-key BBK keyboard. The main loop is frame-locked to display
//! vblank; the CPU fast path (`Emulator::set_fast_step`) plus integer
//! LCD blending keep a full frame well under the 16.67 ms budget on a
//! stock 444 MHz Cortex-A9.
//!
//! Entry point: `module_start` (see build/vita main.c shim) or the C
//! ABI helpers at the bottom of this file.

#![allow(static_mut_refs)]

mod cjk_data;
mod cjk_font;
pub mod config;
mod input_map;
mod latin_font;
mod persistence;
#[cfg(test)]
mod behavior_tests;
#[cfg(test)]
mod perf_tests;
mod sprites;
mod text;
mod ui;
mod vita;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use persistence::{read_save, write_save};

use bbkemu_core::emulator::Emulator;
use bbkemu_core::gam::GamFile;
use bbkemu_core::input::BbkKey;
use bbkemu_core::model::BbkModel;
use bbkemu_core::save::SaveState;

use config::{Config, ScreenFilter};
use input_map::{is_os_exit_key, map_touch, touch_keyboard, ButtonMap, TouchKey};
use text as ui_text;
use ui::{InfoPanel, MenuEntry, Ui};
use ui as ui_helpers;
use vita::*;

/// Frame pacing: vblank lock when available, 16667 us fallback.
const FRAME_US: u64 = 16_667;
/// Length of one emulated frame in microseconds (66_666 CPU cycles at 4 MHz).
/// The LCD model is driven by this, never by the host's measured frame period:
/// the guest always advances exactly this much game time per `run_frame()`, so
/// a fade that followed wall-clock time would change strength whenever the host
/// stuttered.
const EMULATED_FRAME_US: u32 = 16_667;
/// Shown as a boot banner for the first seconds so a stale install (old
/// eboot.bin left by the installer) is immediately obvious on screen.
const BUILD_TAG: &str = "BBKEMU V0.81";
/// Audio pump: 256-frame blocks at 44100 Hz (~5.8 ms each, 4x fewer syscalls
/// and mutex wakeups than 64-frame blocks while keeping low latency).
const AUDIO_BLOCK_FRAMES: usize = 256;
const AUDIO_SAMPLE_RATE: u32 = 44100;

// ---------------------------------------------------------------------------
// Static app state. Plain `static mut` + single-threaded UI loop is the
// established homebrew pattern; the audio thread only touches the
// lock-free ring and the pre-computed SceAudioOutOptParam-free port id.
// ---------------------------------------------------------------------------

/// Filesystem answers the menu needs on every frame.
///
/// Each `Path::exists()` is a `stat` syscall. Probing from the render path
/// means dozens of calls per second - on the Vita and under Vita3K that shows
/// up as a wall of `Missing file ...` warnings, so the result is memoised and
/// only re-probed when something actually changes.
#[derive(Default)]
struct ProbeCache {
    /// Firmware cannot appear while the app runs, so one probe lasts the
    /// whole session.
    a4988_firmware: Option<bool>,
    /// `(game, model)` -> which save files exist, for the list badge and the
    /// details card. Only the rows on screen are ever probed, so this stays a
    /// page-sized map.
    saves: HashMap<String, persistence::SaveSlots>,
    /// Monotonic generation bumped whenever save/SRAM state changes on disk.
    epoch: u64,
    /// Number of stat syscalls issued, so a test can prove the render loop
    /// does not repeat them.
    #[cfg(test)]
    probes: u32,
}

impl ProbeCache {
    fn a4988(&mut self) -> bool {
        if self.a4988_firmware.is_none() {
            #[cfg(test)]
            {
                self.probes += 1;
            }
            self.a4988_firmware = Some(a4988_firmware_present());
        }
        self.a4988_firmware.unwrap_or(false)
    }

    /// One `stat` set per title, memoised for the session. Answers both the
    /// list badge and the `存档` field of the details card, so the two can
    /// never disagree.
    fn slots(&mut self, root: &Path, game: &str, model: &str) -> persistence::SaveSlots {
        let key = format!("{game}\u{1}{model}");
        if let Some(found) = self.saves.get(&key) {
            return *found;
        }
        #[cfg(test)]
        {
            self.probes += 1;
        }
        let found = persistence::save_slots(root, game, model);
        self.saves.insert(key, found);
        found
    }

    /// The save files change on load, on exit and when a slot is written; the
    /// firmware never does.
    fn forget_save(&mut self) {
        self.saves.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }
}

struct AppState {
    emu: Box<Emulator>,
    cfg: Config,
    ui: Ui,
    buttons: ButtonMap,
    /// Buffer being drawn into this frame.
    frame_fb: FrameBuffer,
    /// Buffer currently on screen (CPU display fallback) or clean HUD/banner
    /// scratch canvas when the sceGxm GPU compositor is active.
    fb_front: FrameBuffer,
    /// Triple-buffered sceGxm hardware compositor (`Some` on Vita hardware).
    gpu: Option<GpuDisplay>,
    audio_ring: Arc<Pcm16Ring>,
    audio_stop: Arc<AtomicBool>,
    audio_paused: Arc<AtomicBool>,
    audio_thread: Option<std::thread::JoinHandle<()>>,
    /// Heap-backed stereo PCM16 scratch buffer for one 60 Hz audio frame.
    audio_scratch: Box<[i16; 735 * 2]>,
    /// Precomputed touch-keyboard hit-test table (avoids per-frame Vec alloc).
    touch_keys: Vec<TouchKey>,
    /// Registered Vita power-event callback id (`-1` when unavailable).
    power_cb: SceUID,
    /// Last `emu.flash_write_count()` persisted to battery SRAM (`sram.bin`).
    sram_flushed_writes: u64,
    /// Timestamp of the last battery SRAM flush (rate-limits auto-flushes).
    sram_last_flush_us: u64,
    /// Guest CPU cycle count already persisted in the automatic `.state` slot.
    auto_saved_cycles: Option<u64>,
    /// Timestamp of the last automatic snapshot write.
    last_auto_save_us: u64,
    /// Timestamp of the last physical button or touch input during play.
    last_user_input_us: u64,
    /// Whether PSVita System UI / PS-button interception was active last frame.
    prev_system_ui_overlaid: bool,
    last_frame_us: u64,
    /// Measured frame period, fed to the LCD ghosting model so the trail
    /// fades over a fixed number of milliseconds rather than frames.
    frame_dt_us: u64,
    /// Conversion target for the emulated LCD, reused every frame.
    ///
    /// Allocating 30 KiB per frame is not just waste: the allocator's
    /// occasional slow path lengthens a frame, and a longer frame used to
    /// change the ghosting step, so the trail visibly pulsed. One buffer that
    /// lives as long as the app removes both the churn and the jitter.
    lcd_buf: Vec<u16>,
    keyboard_visible: bool,
    /// Performance overlay visibility, toggled manually with L + R (off by default).
    perf_hud_visible: bool,
    menu_open: bool,
    menu_index: usize,
    /// Explicit top visible row of the game list when scrolled via touch swipe
    /// or scrollbar drag (`None` follows `menu_index` via `ui::list_window`).
    menu_scroll: Option<usize>,
    /// Sub-row continuous pixel scroll offset (`0.0 ..= max_first * ROW_HEIGHT`).
    list_scroll_px: f32,
    /// Kinetic coasting velocity in pixels/sec after a touch flick on the list.
    list_vel_px_s: f32,
    /// Active multi-frame touch gesture on the Home game list / scrollbar.
    list_touch: ListTouchMode,
    /// Which page the START menu shows.
    menu_page: MenuPage,
    /// Selected row on the settings page.
    settings_index: usize,
    /// Selected row on the save page.
    save_index: usize,
    /// Title the save page acts on: the running game, or the row highlighted
    /// in the list. `None` only when nothing is loaded and no row is chosen.
    save_game: Option<String>,
    /// Envelope size of the automatic snapshot (`None` = empty), refreshed
    /// alongside `save_slots` when the save page opens or writes.
    save_auto_size: Option<u64>,
    /// Whether battery SRAM (`sram.bin`) exists for `save_game`.
    save_sram_present: bool,
    /// Envelope size of each manual save slot (`None` = empty), refreshed when
    /// the page opens or a slot is written. Reading three files every frame for
    /// a status line would be needless I/O on ux0.
    save_slots: [Option<u64>; SAVE_SLOTS],
    /// Decoded 159x96 RGB565 LCD preview for each save card (`AUTO` + `S01..S03`),
    /// populated once in `refresh_save_slots` from the leading ~4.2 KiB of each snapshot.
    save_slot_previews: [Option<Vec<u16>>; SAVE_CARDS],
    /// Wall-clock deadline (in ms) until which the non-overlapping fullscreen
    /// hardware hint bar stays visible; auto-fades afterwards and wakes on tap.
    fullscreen_hint_until_ms: u64,
    /// Smoothed frames per second, shown in the menu footer.
    fps: f64,
    file_browser: Option<FileBrowser>,
    prev_buttons: CtrlButtons,
    prev_menu_buttons: CtrlButtons,
    prev_select: bool,
    prev_start: bool,
    quit_hold_since: Option<u64>,
    running_game: bool,
    frames: u64,
    probe: ProbeCache,
    save_dir: PathBuf,
    held_key: Option<BbkKey>,
    input_blocked: CtrlButtons,
    next_key_repeat_us: u64,
    /// Direction the game list is currently repeating in, and when it fires next.
    menu_repeat_dir: i32,
    menu_repeat_next_us: u64,
    /// Last frame's front-touch state, so a tap is one event per press.
    prev_touch_down: bool,
    /// Primary pill label drawn on the games page last frame; the touch hit
    /// test needs it before the next compose can rebuild the panel.
    menu_primary: String,
    menu_can_save: bool,
    menu_resume_label: String,
    menu_counter: String,
    /// Scratch rows for the LCD upscale, reused instead of re-allocated.
    blit: Box<BlitScratch>,
    /// Per-stage frame cost, shown by the diagnostics HUD.
    perf: Perf,
    /// ARM/BUS clock in MHz the kernel granted at startup (0 on host builds).
    clocks: (i32, i32),
    /// Screen rows drawn over the game picture this frame (banner, toast,
    /// HUD), as half-open `(top, bottom)` ranges.
    overlay_rows: Vec<(i32, i32)>,
    /// The save page was opened with Square during play: leaving it goes
    /// straight back to the game instead of to the game list.
    save_from_game: bool,
    /// What the display blocks of `frame_fb` / `fb_front` currently show.
    /// Swapped together with the buffers.
    frame_shown: Box<Shown>,
    front_shown: Box<Shown>,
    /// Cached performance HUD lines and bounding box, rebuilt only on window
    /// boundaries or when displayed settings change.
    hud_cache: HudCache,
}

/// Cached text and bounding box of the performance HUD.
///
/// The numbers only change once every [`Perf::WINDOW`] frames (1 Hz), so
/// caching the formatted lines eliminates 5+ heap allocations per frame and
/// lets the incremental renderer skip redrawing the plate whenever no dirty
/// LCD row overlaps it.
#[derive(Default)]
struct HudCache {
    key: (u32, bool, u64, u32, u32, bool),
    gen: u64,
    lines: Vec<String>,
    /// Bounding box `(x0, y0, x1, y1)` in screen pixels.
    rect: (i32, i32, i32, i32),
}

/// Everything the in-game picture depends on apart from the LCD contents and
/// the overlays. A change here repaints the whole display block.
#[derive(Clone, Copy, PartialEq)]
struct Layout {
    landscape: bool,
    scale: u32,
    render: ScreenFilter,
    skin: ui::SkinPalette,
    keyboard: bool,
    pressed_key: Option<BbkKey>,
}

/// What one display block holds, as far as presentation is concerned.
#[derive(Default)]
struct Shown {
    /// `None` after a menu or keyboard frame, and before the first frame.
    layout: Option<Layout>,
    /// The emulated LCD (after ghosting) the block shows.
    lcd: Vec<u16>,
    /// Overlay rows drawn into the block.
    overlay: Vec<(i32, i32)>,
    /// Whether this buffer held a boot banner or toast message on its last render.
    had_transient: bool,
    /// Performance HUD generation and bounding rect currently baked into this buffer.
    hud: Option<(u64, (i32, i32, i32, i32))>,
}

/// Expand the dirty column span on screen rows `[top, bottom)` to include
/// `[x0, x1)` (aligned to 4-pixel / 16-byte boundaries for CDRAM bursts).
#[inline]
fn mark_span(spans: &mut RowSpans, top: i32, bottom: i32, x0: i32, x1: i32) {
    let r0 = top.clamp(0, SCREEN_HEIGHT as i32) as usize;
    let r1 = bottom.clamp(0, SCREEN_HEIGHT as i32) as usize;
    if r0 >= r1 || x0 >= x1 {
        return;
    }
    let ax0 = (x0.clamp(0, SCREEN_WIDTH as i32) as usize & !3) as u16;
    let ax1 = (((x1.clamp(0, SCREEN_WIDTH as i32) as usize) + 3).min(SCREEN_WIDTH) & !3) as u16;
    if ax0 >= ax1 {
        return;
    }
    for slot in &mut spans[r0..r1] {
        if slot.0 >= slot.1 {
            *slot = (ax0, ax1);
        } else {
            slot.0 = slot.0.min(ax0);
            slot.1 = slot.1.max(ax1);
        }
    }
}

/// Which screen rows must be copied so that a display block holding `shown`
/// ends up equal to the new frame (`None` = all of them). Updates `shown` to
/// describe the new frame.
///
/// A game frame depends only on the layout, the decoded LCD and the overlays.
/// The housing and the bezel come out identical every frame. So the only rows
/// to copy are the overlay rows (new and old) and the screen rows of LCD lines
/// that changed. Dots seams blend each cell with the line below it, so a
/// changed line also dirties the line above.
#[cfg_attr(not(test), allow(dead_code))]
fn plan_rows(
    shown: &mut Shown,
    layout: Option<Layout>,
    lcd: &[u16],
    overlay: &[(i32, i32)],
) -> Option<Vec<bool>> {
    let rows = match (layout, shown.layout) {
        (Some(now), Some(prev)) if now == prev && shown.lcd.len() == lcd.len() => {
            let mut rows = vec![false; SCREEN_HEIGHT];
            let mut mark = |top: i32, bottom: i32| {
                let top = top.clamp(0, SCREEN_HEIGHT as i32) as usize;
                let bottom = bottom.clamp(0, SCREEN_HEIGHT as i32) as usize;
                rows[top..bottom.max(top)].iter_mut().for_each(|r| *r = true);
            };
            for &(top, bottom) in overlay.iter().chain(shown.overlay.iter()) {
                mark(top, bottom);
            }
            let (lw, lh) = lcd_dims(now.landscape);
            let (_, oy, _, _) = lcd_rect_for(now.landscape, now.scale as u8, now.keyboard);
            let scale_u = effective_scale(now.landscape, now.scale as u8, now.keyboard);
            let scale = scale_u as i32;
            let edge = blit_edge_for(now.render, scale_u);
            let seams = edge != BlitEdge::Plain;
            let sym_soft = edge == BlitEdge::Soft && scale_u >= 3;
            for y in 0..lh {
                let line = y * lw..(y + 1) * lw;
                if lcd[line.clone()] != shown.lcd[line] {
                    let first = if seams { y.saturating_sub(1) } else { y } as i32;
                    let last = if sym_soft { (y + 1).min(lh - 1) } else { y } as i32;
                    mark(oy + first * scale, oy + (last + 1) * scale);
                }
            }
            Some(rows)
        }
        _ => None,
    };
    shown.layout = layout;
    shown.lcd.clear();
    if layout.is_some() {
        shown.lcd.extend_from_slice(lcd);
    }
    shown.overlay.clear();
    shown.overlay.extend_from_slice(overlay);
    rows
}

/// Layout of the frame `render` just drew, or `None` when the menu covers the
/// screen. Because the docked BBK 4988 keyboard surrounds the elevated LCD
/// without overlapping it, steady-state gameplay with the keyboard visible can
/// still use incremental LCD-only updates until a key press/release changes.
fn frame_layout(state: &AppState) -> Option<Layout> {
    (!state.menu_open).then(|| Layout {
        landscape: state.cfg.landscape,
        scale: state.cfg.scale,
        render: state.cfg.render,
        skin: state.ui.skin,
        keyboard: state.keyboard_visible,
        pressed_key: if state.keyboard_visible { state.held_key } else { None },
    })
}

/// Where one frame's microseconds went.
///
/// The Vita has 16_667 us per frame, and vblank quantises whatever we do: a
/// frame that overruns by a single microsecond costs a whole extra period, so
/// the loop snaps to 60/30/20/15 fps. Knowing *which* stage ate the budget is
/// the difference between tuning and guessing, so every frame accumulates its
/// stage costs here and the HUD shows the average once a second.
#[derive(Default, Clone, Copy)]
struct Perf {
    input: u32,
    emulate: u32,
    audio: u32,
    decode: u32,
    blit: u32,
    chrome: u32,
    present: u32,
    wait: u32,
    idle: u32,
    frames: u32,
    /// Consecutive frame budgets that came in over 17 ms; auto-shows the HUD.
    slow: u32,
    /// Whether the HUD is on because the machine is too slow to hit 60.
    auto: bool,
    /// Key presses re-sent by the hold-to-move logic in the current window.
    repeats: u32,
    /// `repeats` as of the last completed window (what the HUD prints).
    last_repeats: u32,
    /// Guest CPU cycles actually executed (not halted) in the current window.
    awake: u64,
    /// `awake` per frame over the last completed window.
    last_awake: u64,
    /// Physical flash writes in the current window (an erase is 128 KiB).
    flash_writes: u64,
    /// `flash_writes` per frame over the last completed window.
    last_flash_writes: u64,
    /// Display pixels copied to CDRAM in the current window.
    written_px: u64,
    /// Average percentage of display pixels copied per frame in the last window.
    last_out_pct: u32,
    /// Incremented whenever a window completes (drives HUD text caching).
    window_gen: u32,
    /// Milliseconds per stage over the last complete window, in the order
    /// `emulate, decode, blit, chrome, present, wait, idle`.
    ///
    /// Snapshotted on window boundaries so the on-screen numbers hold still
    /// instead of ramping up as the current window fills.
    avg: [f32; 7],
}

impl Perf {
    const WINDOW: u32 = 60;

    /// Fold the frame totals into "ms per stage" and decide about the HUD.
    fn tick(&mut self, frame_us: u64) {
        self.frames += 1;
        if self.frames < Self::WINDOW {
            return;
        }
        let avg_us = frame_us.max(1);
        if avg_us > 17_000 {
            self.slow = self.slow.saturating_add(1);
            if self.slow >= 2 {
                self.auto = true;
            }
        } else {
            self.slow = 0;
            if avg_us < 15_500 {
                self.auto = false;
            }
        }
        let window = Self::WINDOW as f32 * 1000.0;
        self.avg = [
            self.emulate as f32 / window,
            self.decode as f32 / window,
            self.blit as f32 / window,
            self.chrome as f32 / window,
            self.present as f32 / window,
            self.wait as f32 / window,
            self.idle as f32 / window,
        ];
        self.frames = 0;
        self.input = 0;
        self.emulate = 0;
        self.audio = 0;
        self.decode = 0;
        self.blit = 0;
        self.chrome = 0;
        self.present = 0;
        self.wait = 0;
        self.idle = 0;
        self.last_repeats = self.repeats;
        self.last_awake = self.awake / Self::WINDOW as u64;
        self.awake = 0;
        self.last_flash_writes = self.flash_writes / Self::WINDOW as u64;
        self.flash_writes = 0;
        let full_window_px = (SCREEN_WIDTH * SCREEN_HEIGHT) as u64 * Self::WINDOW as u64;
        self.last_out_pct = ((self.written_px * 100) / full_window_px.max(1)) as u32;
        self.written_px = 0;
        self.window_gen = self.window_gen.wrapping_add(1);
        self.repeats = 0;
    }

}

/// Multi-frame touch gesture state for the Home game list & scrollbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ListTouchMode {
    #[default]
    Idle,
    /// Finger went down inside the game list viewport; taps on release unless
    /// vertical movement crosses the drag threshold (or caught an active flick).
    ListGesture {
        start_x: i32,
        start_y: i32,
        last_y: i32,
        last_move_us: u64,
        dragging: bool,
    },
    /// Finger grabbed the scrollbar thumb or track; maps Y directly to scroll position.
    ScrollbarDrag {
        grab_offset_y: i32,
    },
}

/// The START menu has three pages: the game list, the settings panel and the
/// save slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuPage {
    Games,
    Settings,
    Save,
}

/// Manual save slots offered by the save page (cards 1..=3; card 0 is Auto).
const SAVE_SLOTS: usize = 3;
const SAVE_CARDS: usize = SAVE_SLOTS + 1;

struct FileBrowser {
    cwd: String,
    entries: Vec<FileEntry>,
}

struct FileEntry {
    name: String,
    is_dir: bool,
    /// Size in bytes, shown in the list and the details card.
    size: u64,
}

const SAVES_DIR: &str = "ux0:/data/bbkemu/saves";

/// Heartbeat: records which stage of the frame loop was last entered, so a
/// crash (which on Vita is silent - panics abort without a message) can be
/// diagnosed on the next launch instead of guessed at.
const DIAG_FILE: &str = "ux0:/data/bbkemu/last_run.txt";
const GAMES_DIR: &str = "ux0:/data/bbkemu/games";

// ---------------------------------------------------------------------------
// Startup / shutdown
// ---------------------------------------------------------------------------

/// Full init. Returns the boxed app state, or `None` if framebuffer allocation
/// fails; call `run_frame` repeatedly.
fn app_new() -> Option<Box<AppState>> {
    crate::vita::ensure_data_dir();
    io_mkdir("ux0:/data/bbkemu/saves");
    io_mkdir(GAMES_DIR);

    let cfg = Config::load();
    // One probe at startup is fine; the render loop uses the cached answer.
    let model = cfg.model.resolve(Path::new(FIRMWARE_4988_OS).exists());
    let mut emu = Emulator::new_boxed(model);
    emu.set_fast_step(true);
    emu.set_cpu_rate(cfg.cpu_rate);
    emu.set_lcd_orientation(core_orientation(cfg.landscape));
    emu.set_lcd_theme(cfg.theme.to_lcd_theme());
    emu.set_lcd_refresh_mode(cfg.display_core.to_core());
    load_firmware(&mut emu, model);

    let gpu = GpuDisplay::new();
    let (frame_fb, fb_front) = if gpu.is_some() {
        (FrameBuffer::new_staging(), FrameBuffer::new_staging())
    } else {
        (FrameBuffer::new().ok()?, FrameBuffer::new().ok()?)
    };

    let audio_ring = Arc::new(Pcm16Ring::new(4096));
    let audio_stop = Arc::new(AtomicBool::new(false));
    let audio_paused = Arc::new(AtomicBool::new(true));
    let audio_port = audio_out_open_bgm(AUDIO_BLOCK_FRAMES, AUDIO_SAMPLE_RATE);
    let audio_thread = spawn_audio_pump(
        audio_port,
        audio_ring.clone(),
        audio_stop.clone(),
        audio_paused.clone(),
    );

    ctrl_set_sampling_mode(SCE_CTRL_MODE_DIGITAL);
    touch_set_sampling_state(SCE_TOUCH_PORT_FRONT, 1);

    let keys = touch_keyboard();
    let ui = Ui::new(&keys);
    let now_us = now_micros();
    let power_cb = register_power_callback();
    let mut state = Box::new(AppState {
        emu,
        ui,
        cfg,
        buttons: ButtonMap::default(),
        frame_fb,
        fb_front,
        gpu,
        audio_ring,
        audio_stop,
        audio_paused,
        audio_thread,
        audio_scratch: Box::new([0i16; 735 * 2]),
        touch_keys: keys,
        power_cb,
        sram_flushed_writes: 0,
        sram_last_flush_us: now_us,
        auto_saved_cycles: None,
        last_auto_save_us: now_us,
        last_user_input_us: now_us,
        prev_system_ui_overlaid: false,
        last_frame_us: now_us,
        frame_dt_us: FRAME_US,
        lcd_buf: vec![0; 159 * 96],
        keyboard_visible: false,
        perf_hud_visible: false,
        menu_open: false,
        menu_index: 0,
        menu_scroll: None,
        list_scroll_px: 0.0,
        list_vel_px_s: 0.0,
        list_touch: ListTouchMode::Idle,
        menu_page: MenuPage::Games,
        settings_index: 0,
        save_index: 1,
        save_game: None,
        save_auto_size: None,
        save_sram_present: false,
        save_slots: [None; SAVE_SLOTS],
        save_slot_previews: std::array::from_fn(|_| None),
        fullscreen_hint_until_ms: 6000,
        fps: 0.0,
        file_browser: None,
        prev_buttons: 0,
        prev_menu_buttons: 0,
        prev_select: false,
        prev_start: false,
        quit_hold_since: None,
        running_game: false,
        frames: 0,
        probe: ProbeCache::default(),
        save_dir: PathBuf::from(SAVES_DIR),
        held_key: None,
        input_blocked: 0,
        next_key_repeat_us: 0,
        menu_repeat_dir: 0,
        menu_repeat_next_us: 0,
        prev_touch_down: false,
        menu_primary: String::new(),
        menu_can_save: false,
        menu_resume_label: String::new(),
        menu_counter: String::new(),
        blit: Box::new(BlitScratch::default()),
        overlay_rows: Vec::new(),
        save_from_game: false,
        frame_shown: Box::new(Shown::default()),
        front_shown: Box::new(Shown::default()),
        hud_cache: HudCache::default(),
        perf: Perf::default(),
        clocks: request_max_clocks(),
    });

    // Apply persisted settings that only matter through side effects.
    state.ui.skin = state.cfg.skin.palette();

    // Boot into the game browser. Resuming the last game silently skipped the
    // list, which read as "the menu is gone"; START reopens it from a game.
    open_menu(&mut state);
    Some(state)
}

/// Path of the A4988 OS ROM, used to resolve `ModelKind::Auto`.
const FIRMWARE_4988_OS: &str = "ux0:/data/bbkemu/firmware/a4988/E.BIN";

fn a4988_firmware_present() -> bool {
    Path::new(FIRMWARE_4988_OS).exists()
}

impl AppState {
    /// Model to emulate, with `Auto` resolved against the installed firmware.
    fn model(&mut self) -> &'static BbkModel {
        let present = self.probe.a4988();
        self.cfg.model.resolve(present)
    }

    /// Which save files exist for `game` under the active machine model.
    fn save_layout(&mut self, game: &str) -> persistence::SaveSlots {
        let model = self.model().id;
        let root = self.save_dir.clone();
        self.probe.slots(&root, game, model)
    }

    /// Write side (`sram.bin` / `state.bin`) - drop the memoised answer.
    fn forget_save_probe(&mut self) {
        self.probe.forget_save();
    }
}

/// Detect firmware presence and pick the model by which directory exists.
fn load_firmware(emu: &mut Emulator, model: &BbkModel) -> bool {
    let root = format!("ux0:/data/bbkemu/firmware/{}", model.id);
    let font_path = format!("{root}/8.BIN");
    let os_path = format!("{root}/E.BIN");
    let (Ok(font), Ok(os)) = (fs::read(&font_path), fs::read(&os_path)) else {
        return false;
    };
    emu.load_rom_8(&font);
    emu.load_rom_e(&os);
    true
}

// ---------------------------------------------------------------------------
// Game loading
// ---------------------------------------------------------------------------

/// Load a .gam file by absolute Vita path. Returns an error string on
/// failure so the UI can toast it.
fn load_game(state: &mut AppState, path: &str) -> Result<(), String> {
    let data = fs::read(path).map_err(|e| ui_text::read_failed(&e.to_string()))?;
    GamFile::parse(&data).map_err(|e| ui_text::bad_gam(&e.to_string()))?;

    // Model selection: explicit setting if the user picked one, otherwise the
    // A4988 firmware directory wins when installed and A4980 is the fallback.
    let model = state.model();
    // Stage the new machine before touching the active one. A failed load
    // must not destroy the paused game or leave UI and core flags disagreeing.
    let mut emu = Emulator::new_boxed(model);
    emu.set_fast_step(true);
    emu.set_cpu_rate(state.cfg.cpu_rate);
    emu.set_timer_rate(state.cfg.timer_rate);
    emu.set_key_repeat_interval(0); // paced by the frame loop, see below
    emu.set_lcd_orientation(core_orientation(state.cfg.landscape));
    emu.set_lcd_theme(state.cfg.theme.to_lcd_theme());
    emu.set_lcd_refresh_mode(state.cfg.display_core.to_core());
    let root = format!("ux0:/data/bbkemu/firmware/{}", model.id);
    let os = fs::read(format!("{root}/E.BIN"))
        .map_err(|_| format!("缺少系统 ROM: {root}/E.BIN"))?;
    if os.len() != 0x200000 { return Err("E.BIN 大小应为 2 MiB".into()); }
    emu.load_rom_e(&os);
    if let Ok(font) = fs::read(format!("{root}/8.BIN")) {
        if font.len() != 0x200000 { return Err("8.BIN 大小应为 2 MiB".into()); }
        emu.load_rom_8(&font);
    }
    // Persist A before replacing it with B (without overwriting a newly
    // constructed emulator under A's name).
    save_progress(state).map_err(|e| format!("存档失败: {e}"))?;
    // Seed the persisted battery-backed Flash filesystem windows (low FAT/sectors
    // `0x200000..0x20CFFF` + high sectors `0x3F8000..0x3FFFFF` + sparse overflow)
    // before `load_gam` runs `run_os_init()`.
    if let Some(block) = read_save(&state.save_dir, path, model.id, false) {
        emu.cpu.memory_mut().load_battery_sram(&block);
    }
    emu.load_gam(&data).map_err(|e| ui_text::load_failed(&e.to_string()))?;
    if state.cfg.cheats { load_cheats(&mut emu, path); }
    state.emu = emu;
    let loaded_us = now_micros();
    state.sram_flushed_writes = state.emu.flash_write_count();
    state.sram_last_flush_us = loaded_us;
    state.auto_saved_cycles = None;
    state.last_auto_save_us = loaded_us;
    state.last_user_input_us = loaded_us;
    state.held_key = None;
    state.keyboard_visible = state.cfg.keyboard_on_boot;
    state.cfg.last_game = path.to_string();
    state.ui.active_game_title = game_basename(path);
    state.fullscreen_hint_until_ms = (now_micros() / 1000).saturating_add(4000);
    state.cfg.save();
    state.forget_save_probe();
    state.running_game = true;
    state.menu_open = false;
    state.file_browser = None;
    Ok(())
}

/// Persist the 32 KiB battery SRAM window only when at least one byte differs
/// from erased `0xFF` flash; otherwise invalidate any stale `.sram` file.
fn persist_battery_sram(
    root: &Path,
    game: &str,
    model: &str,
    sram: &[u8],
) -> std::io::Result<()> {
    if persistence::sram_has_content(sram) {
        write_save(root, game, model, false, sram)
    } else if persistence::save_path(root, game, model, false).exists() {
        write_save(root, game, model, false, &[])
    } else {
        Ok(())
    }
}

/// Flush the 32 KiB battery SRAM window if the guest has written to flash
/// since the last persistence checkpoint.
fn flush_sram_if_dirty(state: &mut AppState, now_us: u64) -> std::io::Result<()> {
    if !state.running_game || state.cfg.last_game.is_empty() {
        return Ok(());
    }
    let writes = state.emu.flash_write_count();
    if writes == state.sram_flushed_writes {
        return Ok(());
    }
    let game = &state.cfg.last_game;
    let model = state.emu.model().id;
    let sram = state.emu.cpu.memory().export_battery_sram();
    persist_battery_sram(&state.save_dir, game, model, &sram)?;
    state.sram_flushed_writes = writes;
    state.sram_last_flush_us = now_us;
    state.forget_save_probe();
    Ok(())
}

/// Persist the flash save area + a full save state via streaming buffered I/O.
fn save_progress(state: &mut AppState) -> std::io::Result<()> {
    if !state.running_game || state.cfg.last_game.is_empty() { return Ok(()); }
    let game = &state.cfg.last_game;
    // Use the actual machine model, not a newly edited config selection.
    let model = state.emu.model().id;
    let sram = state.emu.cpu.memory().export_battery_sram();
    persist_battery_sram(&state.save_dir, game, model, &sram)?;
    if state.emu.is_running() {
        persistence::write_snapshot_with(&state.save_dir, game, model, None, |w| {
            state
                .emu
                .write_save_state(w)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
        })?;
    } else if matches!(
        state.emu.stop_reason(),
        bbkemu_core::emulator::StopReason::CpuFault { .. }
    ) {
        // Abnormal 6502 opcode fault: keep any existing valid AUTO snapshot
        // intact rather than overwriting it with a 0-byte BRK tombstone.
    } else if persistence::save_path(&state.save_dir, game, model, true).exists() {
        // Clean BRK exit: empty envelope invalidates any old resumable state.
        write_save(&state.save_dir, game, model, true, &[])?;
    }
    let now = now_micros();
    state.sram_flushed_writes = state.emu.flash_write_count();
    state.sram_last_flush_us = now;
    state.last_auto_save_us = now;
    state.auto_saved_cycles = state.emu.is_running().then(|| state.emu.cpu.cycles());
    state.forget_save_probe();
    Ok(())
}

/// Write an automatic snapshot for a live running game unless the exact same
/// guest CPU cycle and flash state are already synced on disk.
fn save_auto_checkpoint(state: &mut AppState) -> std::io::Result<()> {
    if !state.running_game || !state.emu.is_running() || state.cfg.last_game.is_empty() {
        return Ok(());
    }
    let cycles = state.emu.cpu.cycles();
    let flash_dirty = state.emu.flash_write_count() != state.sram_flushed_writes;
    if state.auto_saved_cycles == Some(cycles) && !flash_dirty {
        return Ok(());
    }
    save_progress(state)
}

/// Unload the running game and go back to the list, keeping the save.
///
/// Shared by the game's own soft exit (BRK) and the "退出游戏" setting: both
/// mean the same thing to the user, so they must land in the same place.
fn quit_game(state: &mut AppState) {
    if !state.running_game {
        return;
    }
    let faulted = matches!(
        state.emu.stop_reason(),
        bbkemu_core::emulator::StopReason::CpuFault { .. }
    );
    let saved = save_progress(state);
    state.running_game = false;
    state.keyboard_visible = false;
    state.ui.active_game_title.clear();
    release_game_key(state);
    open_menu(state);
    let msg = match saved {
        Ok(()) if faulted => ui_text::MSG_CPU_FAULT.to_string(),
        Ok(()) => ui_text::MSG_EXITED.to_string(),
        Err(e) => format!("存档失败: {e}"),
    };
    state.ui.set_message(&msg, now_micros() / 1000);
}

/// Restore a full save state written by `save_progress`. This is the automatic
/// slot, resumed when a game starts.
fn try_load_state(state: &mut AppState) -> bool {
    let Some(bytes) = read_save(&state.save_dir, &state.cfg.last_game, state.emu.model().id, true) else {
        return false;
    };
    let Ok(state_data) = SaveState::from_bytes(&bytes) else {
        return false;
    };
    if !state_data.runtime.running || state.emu.load_save_state(&state_data).is_err() { return false; }
    after_restore(state);
    state.auto_saved_cycles = Some(state.emu.cpu.cycles());
    true
}

/// Post-conditions shared by every restore path.
///
/// UI preferences are current-session policy; a snapshot must not silently
/// roll back the settings the user just chose. Keys held in the old timeline
/// are released, because the restored machine never saw them go down.
fn after_restore(state: &mut AppState) {
    state.emu.key_up();
    state.held_key = None;
    state.auto_saved_cycles = None;
    state.emu.set_cpu_rate(state.cfg.cpu_rate);
    state.emu.set_timer_rate(state.cfg.timer_rate);
    state.emu.set_key_repeat_interval(0); // paced by the frame loop, see below
    state.emu.set_lcd_orientation(core_orientation(state.cfg.landscape));
    state.emu.set_lcd_theme(state.cfg.theme.to_lcd_theme());
    state.emu.set_lcd_refresh_mode(state.cfg.display_core.to_core());
    set_cheats_enabled(state, state.cfg.cheats);
}

// ---------------------------------------------------------------------------
// Manual save slots
// ---------------------------------------------------------------------------

fn game_basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn game_clean_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn decode_slot_preview(
    root: &Path,
    game: &str,
    model: &str,
    slot: Option<u8>,
    theme: bbkemu_core::lcd::LcdTheme,
) -> Option<Vec<u16>> {
    let prefix = persistence::read_snapshot_prefix(
        root,
        game,
        model,
        slot,
        bbkemu_core::save::LCD_PREVIEW_PREFIX_BYTES,
    )?;
    let ram = bbkemu_core::save::SaveState::extract_ram_prefix(&prefix)?;
    let mut buf = vec![0u16; 159 * 96];
    bbkemu_core::emulator::render_ram_lcd_rgb565(ram, theme, &mut buf).then_some(buf)
}

/// Refresh the size and 159x96 LCD thumbnail of each slot. Called when the save
/// page opens and after a write, never from the frame loop.
fn refresh_save_slots(state: &mut AppState) {
    let Some(game) = state.save_game.clone() else {
        state.save_auto_size = None;
        state.save_sram_present = false;
        state.save_slots = [None; SAVE_SLOTS];
        state.save_slot_previews = std::array::from_fn(|_| None);
        return;
    };
    let model = save_page_model(state, &game);
    let theme = state.cfg.theme.to_lcd_theme();
    state.save_auto_size = persistence::snapshot_size(&state.save_dir, &game, model, None);
    state.save_sram_present = persistence::save_slots(&state.save_dir, &game, model).battery;
    state.save_slot_previews[0] = state
        .save_auto_size
        .and_then(|_| decode_slot_preview(&state.save_dir, &game, model, None, theme));
    for (i, slot) in state.save_slots.iter_mut().enumerate() {
        let slot_num = Some((i + 1) as u8);
        *slot = persistence::snapshot_size(&state.save_dir, &game, model, slot_num);
        state.save_slot_previews[i + 1] =
            slot.and_then(|_| decode_slot_preview(&state.save_dir, &game, model, slot_num, theme));
    }
}

/// Machine model the save files of `game` belong to: the live machine when that
/// is the game, otherwise the one the next launch would pick. Saves are stored
/// per model, so this has to agree with `load_game`.
fn save_page_model(state: &mut AppState, game: &str) -> &'static str {
    if state.running_game && state.cfg.last_game == game {
        state.emu.model().id
    } else {
        state.model().id
    }
}

/// The game the list has highlighted, when that row is a game (not a folder).
fn highlighted_game(state: &AppState) -> Option<String> {
    let browser = state.file_browser.as_ref()?;
    let offset = usize::from(browser.cwd != GAMES_DIR);
    if offset == 1 && state.menu_index == 0 {
        return None;
    }
    let entry = browser.entries.get(state.menu_index.saturating_sub(offset))?;
    if entry.is_dir {
        return None;
    }
    Some(format!("{}/{}", browser.cwd, entry.name))
}

/// Open the save page for the highlighted game, or for the game already
/// running when the list is closed. Saving needs that machine; reading a slot
/// starts the game first.
fn open_save_page(state: &mut AppState) {
    open_save_page_at(state, None);
}

fn open_save_page_at(state: &mut AppState, preferred_card: Option<usize>) {
    let target = highlighted_game(state).or_else(|| {
        (state.running_game && !state.cfg.last_game.is_empty()).then(|| state.cfg.last_game.clone())
    });
    let Some(target) = target else {
        state.ui.set_message(ui_text::MSG_NO_GAME, now_micros() / 1000);
        return;
    };
    let can_save = state.running_game && state.cfg.last_game == target;
    state.save_game = Some(target);
    refresh_save_slots(state);
    state.menu_page = MenuPage::Save;
    state.save_index = preferred_card.map(|i| i.min(SAVE_CARDS - 1)).unwrap_or_else(|| {
        if can_save {
            1
        } else if state.save_auto_size.is_some() {
            0
        } else {
            state
                .save_slots
                .iter()
                .position(|s| s.is_some())
                .map(|i| i + 1)
                .unwrap_or(1)
        }
    });
}

/// Snapshot the running machine into one manual slot.
///
/// Mirrors `save_progress`: the game's own battery save goes to the `.sram`
/// file as well, so a slot and the automatic save can never disagree about
/// what the game itself had written to flash.
fn save_to_slot(state: &mut AppState, slot: u8) -> Result<String, String> {
    let Some(target) = state.save_game.clone() else {
        return Err(ui_text::MSG_NO_GAME.to_string());
    };
    // The page can be opened from the list, where the highlighted game is not
    // the running one: snapshotting that machine would file it under the
    // wrong title.
    if !state.running_game || state.cfg.last_game != target {
        return Err(ui_text::MSG_SAVE_NEEDS_GAME.to_string());
    }
    // A BRK-terminated game has no live machine left to snapshot.
    if !state.emu.is_running() {
        return Err(ui_text::MSG_GAME_OVER.to_string());
    }
    let game = state.cfg.last_game.clone();
    let model = state.emu.model().id;
    let sram = state.emu.cpu.memory().export_battery_sram();
    persist_battery_sram(&state.save_dir, &game, model, &sram)
    .map_err(|e| format!("存档失败: {e}"))?;
    persistence::write_snapshot_with(&state.save_dir, &game, model, Some(slot), |w| {
        state
            .emu
            .write_save_state(w)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
    })
    .map_err(|e| format!("存档失败: {e}"))?;
    state.sram_flushed_writes = state.emu.flash_write_count();
    state.sram_last_flush_us = now_micros();
    state.forget_save_probe();
    Ok(ui_text::saved_message(slot as usize))
}

/// Restore one manual slot into the running machine.
fn load_from_slot(state: &mut AppState, slot: u8) -> Result<String, String> {
    let Some(game) = state.save_game.clone() else {
        return Err(ui_text::MSG_NO_GAME.to_string());
    };
    // Read and decode before touching the machine: a missing or broken slot
    // must not leave a half-started game behind.
    let model = save_page_model(state, &game).to_string();
    let Some(bytes) = persistence::read_snapshot(&state.save_dir, &game, &model, Some(slot)) else {
        return Err(ui_text::empty_slot_message(slot as usize));
    };
    let data = SaveState::from_bytes(&bytes).map_err(|e| format!("存档损坏: {e}"))?;
    if !data.runtime.running {
        return Err(ui_text::MSG_GAME_OVER.to_string());
    }
    // Reading from the list is also "resume this game from slot N": launch it
    // first, then drop the slot's machine state over the fresh one.
    if !state.running_game || state.cfg.last_game != game {
        load_game(state, &game)?;
    }
    state
        .emu
        .load_save_state(&data)
        .map_err(|e| format!("存档不兼容: {e}"))?;
    after_restore(state);
    Ok(ui_text::loaded_message(slot as usize))
}

/// Restore the automatic snapshot (`slot = None`) into the running machine.
fn load_from_auto_slot(state: &mut AppState) -> Result<String, String> {
    let Some(game) = state.save_game.clone() else {
        return Err(ui_text::MSG_NO_GAME.to_string());
    };
    let model = save_page_model(state, &game).to_string();
    let Some(bytes) = persistence::read_snapshot(&state.save_dir, &game, &model, None) else {
        return Err(ui_text::MSG_AUTO_EMPTY.to_string());
    };
    let data = SaveState::from_bytes(&bytes).map_err(|e| format!("存档损坏: {e}"))?;
    if !data.runtime.running {
        return Err(ui_text::MSG_GAME_OVER.to_string());
    }
    if !state.running_game || state.cfg.last_game != game {
        load_game(state, &game)?;
    }
    state
        .emu
        .load_save_state(&data)
        .map_err(|e| format!("存档不兼容: {e}"))?;
    after_restore(state);
    state.auto_saved_cycles = Some(state.emu.cpu.cycles());
    Ok(ui_text::MSG_AUTO_LOADED.to_string())
}

// ---------------------------------------------------------------------------
// Cheat files
// ---------------------------------------------------------------------------

/// Directory scanned for per-game cheat lists.
pub const CHEATS_DIR: &str = "ux0:/data/bbkemu/cheats";

/// Cheat list path for a game: `cheats/<stem>.txt`.
pub fn cheats_path_for(game_path: &str) -> String {
    let stem = Path::new(game_path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    format!("{CHEATS_DIR}/{stem}.txt")
}

/// Normalise one cheat line to the core's `AAAAAAVV` form.
///
/// Accepts `AABBCC=12`, `AABBCC:12`, `AABBCC 12` and plain `AABBCC12`;
/// everything after `#` is a comment. Returns `None` for blank/other lines.
pub fn parse_cheat_line(line: &str) -> Option<String> {
    let code: String = line
        .split(['#', ';'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '=' && *c != ':')
        .collect();
    if code.len() != 8 || !code.is_ascii() || !code.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(code.to_ascii_uppercase())
}

/// Read `<stem>.txt` and register every valid code. Returns how many were added.
pub fn load_cheats(emu: &mut Emulator, game_path: &str) -> usize {
    let Ok(text) = fs::read_to_string(cheats_path_for(game_path)) else {
        return 0;
    };
    let mut added = 0;
    for line in text.lines() {
        let Some(code) = parse_cheat_line(line) else {
            continue;
        };
        if emu.cheat.add_cheat(&code).is_some() {
            added += 1;
        }
    }
    added
}

/// Toggle the cheat list for the loaded game without a reload.
fn set_cheats_enabled(state: &mut AppState, enabled: bool) {
    state.cfg.cheats = enabled;
    state.emu.cheat.clear();
    if enabled {
        let game = state.cfg.last_game.clone();
        if !game.is_empty() {
            load_cheats(&mut state.emu, &game);
        }
    }
    state.cfg.save();
}

// ---------------------------------------------------------------------------
// Main loop
// ---------------------------------------------------------------------------

/// Handle PSVita power sleep/wake, PS-button input interception, and
/// `SceAppMgr` LiveArea / System UI transitions. Returns `true` while System UI
/// overlays the app so gameplay and audio stay paused until focus returns.
fn handle_system_lifecycle(
    state: &mut AppState,
    intercepted: bool,
    lc: AppLifecycle,
    power_suspended: bool,
    power_resumed: bool,
    clock_jumped: bool,
) -> bool {
    let ui_overlaid = intercepted || lc.ui_overlaid;
    let overlay_entered = ui_overlaid && !state.prev_system_ui_overlaid;
    state.prev_system_ui_overlaid = ui_overlaid;

    if power_suspended || lc.deactivated || lc.quit_requested || overlay_entered {
        release_game_key(state);
        state.audio_paused.store(true, Ordering::Release);
        state.audio_ring.clear();
        if power_suspended || lc.quit_requested {
            if let Some(ref gpu) = state.gpu {
                gpu.wait_idle();
            }
        }
        // Persist live AUTO snapshot immediately on PS-button / LiveArea entry,
        // before peeling the LiveArea card can hard-terminate the process.
        let _ = save_auto_checkpoint(state);
        let _ = flush_sram_if_dirty(state, now_micros());
    }
    if lc.quit_requested {
        unsafe {
            QUIT_REQUESTED = true;
        }
    }
    if power_resumed || lc.resumed || clock_jumped {
        state.clocks = request_max_clocks();
        state.audio_ring.clear();
        state.next_key_repeat_us = 0;
        state.menu_repeat_next_us = 0;
    }
    ui_overlaid
}

/// One composited frame: emulate (if running), draw UI overlays, flip.
fn run_frame(state: &mut AppState) {
    let now_us = now_micros();
    // True frame period (start-to-start) for the on-screen fps readout.
    let dt = now_us.saturating_sub(state.last_frame_us);
    if dt > 0 && dt < 1_000_000 {
        state.frame_dt_us = dt;
        let inst = 1_000_000.0 / dt as f64;
        state.fps = if state.fps <= 0.0 { inst } else { state.fps * 0.9 + inst * 0.1 };
    }

    // --- Input & System Lifecycle ----------------------------------------
    diag_mark("input");
    let mut ctrl = SceCtrlData::default();
    let _ = ctrl_peek_buffer_positive(&mut ctrl);
    let intercepted = (ctrl.buttons & SCE_CTRL_INTERCEPTED) != 0;
    let buttons = ctrl.buttons & !SCE_CTRL_INTERCEPTED;
    let mut touch_key = None;
    let (power_suspended, power_resumed) = poll_power_events();
    let app_lc = poll_app_lifecycle();
    let clock_jumped =
        state.last_frame_us != 0 && now_us.saturating_sub(state.last_frame_us) > 500_000;
    let ui_overlaid = handle_system_lifecycle(
        state,
        intercepted,
        app_lc,
        power_suspended,
        power_resumed,
        clock_jumped,
    );

    let mut game_tap: Option<(i32, i32)> = None;
    let mut touch = SceTouchData::default();
    let touched = !ui_overlaid
        && touch_get_touch_info(&mut touch, SCE_TOUCH_PORT_FRONT) > 0
        && touch.report_num > 0;
    if buttons != 0 || touched {
        state.last_user_input_us = now_us;
    }
    let touch_pos = touched.then(|| {
        let x = touch.report[0].x.max(0) as i32 * SCREEN_WIDTH as i32 / 1920;
        let y = touch.report[0].y.max(0) as i32 * SCREEN_HEIGHT as i32 / 1088;
        (x, y)
    });
    if let Some((x, y)) = touch_pos {
        if !state.prev_touch_down && !state.menu_open && state.running_game {
            game_tap = Some((x, y));
        }
    }
    let mut shortcut_consumed = false;
    if let Some((x, y)) = game_tap {
        shortcut_consumed = handle_game_touch(state, x, y, now_us / 1000);
    }
    if state.keyboard_visible && !state.menu_open && !shortcut_consumed {
        if touched && touch.report_num > 0 {
            touch_key = map_touch(
                &state.touch_keys,
                touch.report[0].x.max(0) as u32,
                touch.report[0].y.max(0) as u32,
            );
        }
    }
    let prev_touch_down = state.prev_touch_down;
    state.prev_touch_down = touched;
    if !ui_overlaid {
        update_menu_touch(state, touch_pos, prev_touch_down, now_us);
        process_input(state, buttons, touch_key, now_us);
    }
    let t_emulate = now_micros();
    state.perf.input += (t_emulate - now_us) as u32;

    // --- Emulation --------------------------------------------------------
    if state.running_game && !state.menu_open && !ui_overlaid {
        diag_mark("emulate");
        if state.frames % 60 == 0 {
            power_tick_disable_auto_suspend();
        }
        let awake0 = state.emu.cpu.cycles();
        let flash0 = state.emu.flash_write_count();
        state.emu.run_frame();
        state.perf.awake += state.emu.cpu.cycles().wrapping_sub(awake0);
        let flash_delta = state.emu.flash_write_count().wrapping_sub(flash0);
        state.perf.flash_writes += flash_delta;
        // Exit-to-menu when the game soft-exits (BRK). Without the menu the
        // panel would freeze on the last frame and nothing on screen would say
        // the game had ended.
        if !state.emu.is_running() {
            quit_game(state);
        } else if flash_delta == 0
            && state.emu.flash_write_count() != state.sram_flushed_writes
            && now_us.saturating_sub(state.sram_last_flush_us) >= 5_000_000
        {
            // Persist in-game battery SRAM once flash writes settle so closing
            // the LiveArea card without using the in-app exit keeps progress.
            let _ = flush_sram_if_dirty(state, now_us);
        }
    } else {
        // Still advance the frame counter for key repeat bookkeeping.
        state.frames += 1;
    }

    let t_audio = now_micros();
    state.perf.emulate += (t_audio - t_emulate) as u32;

    // --- Audio ------------------------------------------------------------
    let paused = !state.running_game || state.menu_open || ui_overlaid;
    if state.audio_paused.swap(paused, Ordering::AcqRel) != paused { state.audio_ring.clear(); }
    let mut audio_playing = false;
    if state.running_game && !state.menu_open && !ui_overlaid {
        diag_mark("audio");
        if state.emu.audio.mix_samples_i16_stereo(&mut *state.audio_scratch) {
            state.audio_ring.push_stereo(&state.audio_scratch[..]);
            audio_playing = true;
        }
    }

    // Silent-idle background checkpoint: when a game is settled with no input
    // for >= 4s, silent audio, and >= 20s since the last checkpoint, refresh
    // the AUTO snapshot proactively so sudden power loss or force-kill cannot
    // lose progress even without opening the menu.
    if state.running_game
        && state.emu.is_running()
        && !state.menu_open
        && !ui_overlaid
        && !audio_playing
        && buttons == 0
        && !touched
        && now_us.saturating_sub(state.last_user_input_us) >= 4_000_000
        && now_us.saturating_sub(state.last_auto_save_us) >= 20_000_000
    {
        let _ = save_auto_checkpoint(state);
    }

    let t_render = now_micros();
    state.perf.audio += (t_render - t_audio) as u32;

    // --- Render + Present -------------------------------------------------
    let _ = t_render;
    let wait_spent_us = if let Some(mut gpu) = state.gpu.take() {
        let w = render_and_present_gpu(state, &mut gpu, now_us / 1000);
        state.gpu = Some(gpu);
        w
    } else {
        diag_mark("render");
        let spans = render_and_plan(state);
        let t_present = now_micros();
        diag_mark("present");

        let fb = SceDisplayFrameBuf {
            p_base: state.frame_fb.scanout_spans(spans.as_ref()),
            pitch: SCREEN_WIDTH as u32,
            pixelformat: SCE_DISPLAY_PIXEL_FORMAT_A8B8G8R8,
            width: SCREEN_WIDTH as u32,
            height: SCREEN_HEIGHT as u32,
            ..Default::default()
        };
        state.perf.written_px += state.frame_fb.last_written_pixels() as u64;
        let display_result = display_set_frame_buf(&fb);
        let t_wait = now_micros();
        state.perf.present += (t_wait - t_present) as u32;
        if display_result >= 0 {
            display_wait_vblank_start();
            let t_vblank = now_micros();
            let w = t_vblank.saturating_sub(t_wait);
            state.perf.wait += w as u32;
            // Only recycle the old front buffer after successful presentation.
            std::mem::swap(&mut state.frame_fb, &mut state.fb_front);
            std::mem::swap(&mut state.frame_shown, &mut state.front_shown);
            w
        } else {
            if state.frames % 60 == 0 {
                let _ = fs::write("ux0:/data/bbkemu/display_error.txt", format!("sceDisplaySetFrameBuf: {display_result:#010x}\n"));
            }
            0
        }
    };

    // Software fallback limiter ONLY when vblank returned without blocking
    // (`wait_spent_us < 1_000`, e.g. Vita3K with vsync off). On real 59.94 Hz
    // Vita hardware (`16,683 us`), calling `sceKernelDelayThread` after vblank
    // adds ~300 us kernel wakeup slack and causes periodic missed vblanks.
    let elapsed = now_micros().saturating_sub(now_us);
    if wait_spent_us < 1_000 && elapsed + 500 < FRAME_US {
        delay_micros((FRAME_US - elapsed) as u32);
    }
    let frame_total = if power_suspended || power_resumed || clock_jumped {
        FRAME_US
    } else {
        now_micros().saturating_sub(now_us)
    };
    state.perf.idle += FRAME_US.saturating_sub(elapsed) as u32;
    state.perf.tick(frame_total);
    state.frames += 1;
    state.last_frame_us = now_us;
    state.prev_buttons = buttons;
}

/// Advance a repeating deadline without letting frame-boundary rounding drift
/// it slower than the requested interval. If the caller is more than one
/// interval behind (e.g. after a pause), re-anchor from `now_us` so repeats
/// never burst.
#[inline]
fn advance_repeat_deadline(next_us: u64, now_us: u64, interval_us: u64) -> u64 {
    let phased = next_us.saturating_add(interval_us);
    if phased > now_us {
        phased
    } else {
        now_us.saturating_add(interval_us)
    }
}

/// Whether holding a direction should step the list again.
///
/// The edge handlers above already moved once, so this waits an initial delay
/// before repeating, then follows the configured key-repeat pace. Returns
/// `false` whenever the repeat is off or the direction changed this frame.
fn menu_repeat_step(state: &mut AppState, dir: i32, now_us: u64) -> bool {
    /// How long a press must be held before the list starts scrolling.
    const DELAY_US: u64 = 320_000;
    let interval = state.cfg.key_repeat_ms;
    if dir == 0 || interval == 0 {
        state.menu_repeat_dir = 0;
        return false;
    }
    if state.menu_repeat_dir != dir {
        state.menu_repeat_dir = dir;
        state.menu_repeat_next_us = now_us.saturating_add(DELAY_US);
        return false;
    }
    if now_us < state.menu_repeat_next_us {
        return false;
    }
    state.menu_repeat_next_us = advance_repeat_deadline(
        state.menu_repeat_next_us,
        now_us,
        interval.saturating_mul(1000),
    );
    true
}

/// Whether a held key is due for another press.
///
/// A pad reports "held", not "pressed again", so a single key-down would move
/// exactly one step. The frame loop re-sends the press on the edge and then
/// every `interval_ms`; `0` disables the repeat, leaving one step per press.
fn key_repeat_due(interval_ms: u64, now_us: u64, next_us: u64) -> bool {
    interval_ms > 0 && now_us >= next_us
}

/// One input router: UI transitions consume the frame; held menu controls
/// remain blocked until released, and an absent touch never releases a pad key.
fn release_game_key(state: &mut AppState) {
    if let Some(k) = state.held_key.take() {
        if !is_os_exit_key(k) {
            state.emu.key_up();
        }
    }
    state.ui.clear_pressed();
}

fn process_input(state: &mut AppState, buttons: CtrlButtons, touch: Option<BbkKey>, now_us: u64) {
    let edge = |mask| buttons & mask != 0 && state.prev_buttons & mask == 0;
    let start_edge = edge(SCE_CTRL_START);
    let select_edge = edge(SCE_CTRL_SELECT);
    let chord = buttons & (SCE_CTRL_START | SCE_CTRL_SELECT) == (SCE_CTRL_START | SCE_CTRL_SELECT);
    const LR_CHORD: CtrlButtons = SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER;
    let lr_chord_edge =
        (buttons & LR_CHORD == LR_CHORD) && (state.prev_buttons & LR_CHORD != LR_CHORD);
    if chord {
        if let Some(t0) = state.quit_hold_since {
            if now_us.saturating_sub(t0) > 1_000_000 {
                unsafe { QUIT_REQUESTED = true; }
            }
        } else { state.quit_hold_since = Some(now_us); }
        release_game_key(state);
        state.input_blocked |= buttons;
    } else if lr_chord_edge {
        state.quit_hold_since = None;
        state.perf_hud_visible = !state.perf_hud_visible;
        release_game_key(state);
        state.input_blocked |= LR_CHORD;
        state.prev_menu_buttons |= LR_CHORD;
    } else {
        state.quit_hold_since = None;
        if start_edge {
            release_game_key(state);
            if state.menu_open && state.running_game {
                state.menu_open = false;
                state.file_browser = None;
                if !state.keyboard_visible {
                    state.fullscreen_hint_until_ms = (now_us / 1000).saturating_add(4000);
                }
            } else { open_menu(state); }
            state.input_blocked |= buttons;
        } else if state.menu_open {
            release_game_key(state);
            handle_menu_input(state, buttons, now_us);
            // Including launch/return buttons: never leak X/○ into the first
            // emulated frame even if navigation closed the menu just now.
            state.input_blocked |= buttons;
        } else if state.running_game && edge(SCE_CTRL_SQUARE) {
            // Square opens the save slots straight from play. It used to send
            // the dictionary's Del key, which games rarely use; Del stays on
            // the touch keyboard.
            open_save_from_game(state);
            state.input_blocked |= buttons;
        } else if state.running_game {
            if select_edge {
                state.keyboard_visible = !state.keyboard_visible;
                if !state.keyboard_visible {
                    state.fullscreen_hint_until_ms = (now_us / 1000).saturating_add(4000);
                }
            }
            state.input_blocked &= buttons;
            let key = state.buttons.map_buttons(buttons & !state.input_blocked & !SCE_CTRL_SQUARE)
                .or(if state.keyboard_visible { touch } else { None });
            if key != state.held_key {
                release_game_key(state);
                state.held_key = key;
                state.next_key_repeat_us =
                    now_us.saturating_add(state.cfg.key_repeat_ms.saturating_mul(1000));
                if let Some(k) = key {
                    state.ui.mark_pressed(k, true);
                    if is_os_exit_key(k) {
                        state.ui.set_message(ui_text::MSG_OS_KEY_BLOCKED, now_us / 1000);
                    } else {
                        state.emu.key_down(k);
                    }
                }
            } else if let Some(k) = key {
                // The pad only says "held"; walking needs another press, so the
                // frame loop re-sends it at the configured pace. Phase-locking
                // the deadline avoids drifting 120 ms out to 8 frames (133 ms).
                if !is_os_exit_key(k)
                    && key_repeat_due(state.cfg.key_repeat_ms, now_us, state.next_key_repeat_us)
                {
                    state.perf.repeats = state.perf.repeats.saturating_add(1);
                    state.emu.key_down(k);
                    state.next_key_repeat_us = advance_repeat_deadline(
                        state.next_key_repeat_us,
                        now_us,
                        state.cfg.key_repeat_ms.saturating_mul(1000),
                    );
                }
            }
        }
    }
    state.prev_start = buttons & SCE_CTRL_START != 0;
    state.prev_select = buttons & SCE_CTRL_SELECT != 0;
    state.prev_buttons = buttons;
}

/// Pause the running game on its save page (Square during play).
fn open_save_from_game(state: &mut AppState) {
    open_menu(state);
    state.save_game = Some(state.cfg.last_game.clone());
    refresh_save_slots(state);
    state.menu_page = MenuPage::Save;
    state.save_index = 1;
    state.save_from_game = true;
}

/// Leave the save page: back to the game when it was opened from play,
/// otherwise back to the game list.
fn leave_save_page(state: &mut AppState) {
    if state.save_from_game && state.running_game {
        state.menu_open = false;
        state.file_browser = None;
        if !state.keyboard_visible {
            state.fullscreen_hint_until_ms = (now_micros() / 1000).saturating_add(4000);
        }
    }
    state.menu_page = MenuPage::Games;
    state.save_from_game = false;
}

fn open_menu(state: &mut AppState) {
    let _ = save_auto_checkpoint(state);
    let _ = flush_sram_if_dirty(state, now_micros());
    release_game_key(state);
    state.save_from_game = false;
    state.menu_open = true;
    state.menu_page = MenuPage::Games;
    state.prev_menu_buttons = state.prev_buttons;
    let last = state.cfg.last_game.clone();
    let cwd = Path::new(&last).parent()
        .filter(|p| p.starts_with(GAMES_DIR) && p.is_dir())
        .map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| GAMES_DIR.to_owned());
    let mut browser = FileBrowser { cwd, entries: Vec::new() };
    refresh_browser(&mut browser);
    state.menu_index = select_in_browser(&browser, &last);
    state.menu_scroll = None;
    state.list_scroll_px = 0.0;
    state.list_vel_px_s = 0.0;
    state.list_touch = ListTouchMode::Idle;
    state.file_browser = Some(browser);
}

fn select_in_browser(browser: &FileBrowser, path: &str) -> usize {
    let Some((dir, name)) = path.rsplit_once('/') else { return 0; };
    if browser.cwd != dir { return 0; }
    browser.entries.iter().position(|e| !e.is_dir && e.name == name)
        .map(|i| i + usize::from(browser.cwd != GAMES_DIR)).unwrap_or(0)
}

fn refresh_browser(browser: &mut FileBrowser) {
    browser.entries.clear();
    let Ok(read_dir) = fs::read_dir(&browser.cwd) else {
        return;
    };
    let mut dirs = Vec::new();
    let mut games = Vec::new();
    for entry in read_dir.flatten() {
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_game = !is_dir && name.to_ascii_lowercase().ends_with(".gam");
        if is_dir || is_game {
            let size = if is_game {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            } else {
                0
            };
            let list = if is_dir { &mut dirs } else { &mut games };
            list.push(FileEntry { name, is_dir, size });
        }
    }
    dirs.sort_by(|a, b| a.name.cmp(&b.name));
    games.sort_by(|a, b| a.name.cmp(&b.name));
    browser.entries = dirs;
    browser.entries.extend(games);
}

/// Row count of the browser, without building the rows: the input handler only
/// needs the wrap-around length, and probing badges there would be wasted
/// filesystem work.
fn browser_row_count(browser: &FileBrowser) -> usize {
    let rows = browser.entries.len() + usize::from(browser.cwd != GAMES_DIR);
    rows.max(1)
}

fn browser_items(state: &mut AppState, browser: &FileBrowser) -> Vec<MenuEntry> {
    let has_parent = browser.cwd != GAMES_DIR;
    let raw_rows = usize::from(has_parent) + browser.entries.len();
    if raw_rows == 0 {
        return vec![MenuEntry::new(ui_text::NO_GAMES)];
    }

    // Only allocate formatted strings and probe saves for the 10 visible rows
    // on screen; offscreen entries stay zero-allocation placeholders while
    // preserving total row count and `running` status for header/scrollbar logic.
    let (first, rows) = ui::list_window_at(raw_rows, state.menu_index, state.menu_scroll);
    let win_end = first + rows;
    let mut items = Vec::with_capacity(raw_rows);

    for idx in 0..raw_rows {
        let on_screen = (first..win_end).contains(&idx);
        if has_parent && idx == 0 {
            items.push(if on_screen {
                MenuEntry::new(ui_text::ENTRY_PARENT)
            } else {
                MenuEntry::new("")
            });
            continue;
        }
        let e = &browser.entries[idx - usize::from(has_parent)];
        if e.is_dir {
            if on_screen {
                let label = format!("[目录] {}", e.name);
                items.push(MenuEntry::new(&label));
            } else {
                items.push(MenuEntry::new(""));
            }
            continue;
        }
        let is_running = state.running_game
            && state.cfg.last_game.len() == browser.cwd.len() + 1 + e.name.len()
            && state.cfg.last_game.starts_with(&browser.cwd)
            && state.cfg.last_game.as_bytes()[browser.cwd.len()] == b'/'
            && state.cfg.last_game.ends_with(&e.name);
        if !on_screen {
            items.push(MenuEntry::new("").with_running(is_running));
            continue;
        }
        let full = format!("{}/{}", browser.cwd, e.name);
        let saved = state.save_layout(&full).any();
        let mut item = MenuEntry::with_value(&e.name, &ui_text::file_size(e.size))
            .with_running(is_running);
        item.saved = saved;
        items.push(item);
    }
    items
}

/// Details card for the highlighted row: what it is, which machine it will
/// run on, how big it is, whether a save exists and where it lives.
fn info_panel(state: &mut AppState, browser: &FileBrowser) -> InfoPanel {
    let offset = usize::from(browser.cwd != GAMES_DIR);
    let idx = state.menu_index;

    let resume_banner = state
        .running_game
        .then(|| ui_text::resume_game_label(&game_clean_stem(&state.cfg.last_game)));

    if offset == 1 && idx == 0 {
        let parent = Path::new(&browser.cwd)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| GAMES_DIR.to_string());
        return InfoPanel {
            title: ui_text::ENTRY_PARENT.trim_start_matches('.').trim().to_string(),
            fields: vec![(ui_text::FIELD_PATH.to_string(), parent)],
            primary: ui_text::BTN_OPEN.to_string(),
            resume_banner,
            ..Default::default()
        };
    }

    let Some(entry) = browser.entries.get(idx.saturating_sub(offset)) else {
        let mut empty = InfoPanel::empty(ui_text::INFO_EMPTY);
        empty.resume_banner = resume_banner;
        return empty;
    };

    if entry.is_dir {
        return InfoPanel {
            title: format!("[{}] {}", ui_text::INFO_DIR, entry.name),
            fields: vec![(ui_text::FIELD_PATH.to_string(), browser.cwd.clone())],
            primary: ui_text::BTN_OPEN.to_string(),
            resume_banner,
            ..Default::default()
        };
    }

    let target = format!("{}/{}", browser.cwd, entry.name);
    let layout = state.save_layout(&target);
    let model_id = state.model().id.to_string();
    let is_running = state.running_game && target == state.cfg.last_game;
    let preset = format!(
        "{} · {}{}",
        ui_text::scale(state.cfg.scale),
        state.cfg.theme.label(),
        ui_text::FILTER_SUFFIX
    );
    InfoPanel {
        title: entry.name.clone(),
        fields: vec![
            (ui_text::CARD_RAW_FILE.to_string(), entry.name.clone()),
            (ui_text::CARD_FILE_SIZE.to_string(), ui_text::file_size(entry.size)),
            (ui_text::CARD_DISPLAY_PRESET.to_string(), preset),
            (ui_text::CARD_FIRMWARE_DIR.to_string(), format!("firmware/{model_id}")),
            (
                ui_text::FIELD_SAVE.to_string(),
                ui_text::save_slots_label(layout.auto, layout.manual, layout.battery),
            ),
        ],
        primary: if is_running {
            ui_text::BTN_CONTINUE.to_string()
        } else {
            ui_text::BTN_START.to_string()
        },
        empty: None,
        model_tag: format!("GAM · {}", model_id.to_ascii_uppercase()),
        running: is_running,
        subtitle: if is_running {
            ui_text::NOTE_RUNNING.to_string()
        } else {
            ui_text::NOTE_READY.to_string()
        },
        slot_occupied: Some([
            layout.auto,
            layout.manual[0],
            layout.manual[1],
            layout.manual[2],
        ]),
        sram_present: layout.battery,
        resume_banner,
        can_open_saves: true,
    }
}

fn handle_menu_input(state: &mut AppState, buttons: CtrlButtons, now_us: u64) {
    if state.menu_page == MenuPage::Settings {
        handle_settings_input(state, buttons);
        return;
    }
    if state.menu_page == MenuPage::Save {
        handle_save_input(state, buttons);
        return;
    }

    let prev = state.prev_menu_buttons;
    state.prev_menu_buttons = buttons;

    // Triangle opens the settings page from the game list.
    if buttons & SCE_CTRL_TRIANGLE != 0 && prev & SCE_CTRL_TRIANGLE == 0 {
        state.menu_page = MenuPage::Settings;
        state.settings_index = 0;
        return;
    }
    // Square opens the save page for the highlighted game. Reading a slot
    // starts that game, so the page is useful before anything is running.
    if buttons & SCE_CTRL_SQUARE != 0 && prev & SCE_CTRL_SQUARE == 0 {
        open_save_page(state);
        return;
    }

    let Some(browser) = state.file_browser.as_ref() else {
        return;
    };
    let item_count = browser_row_count(browser);

    let up = buttons & SCE_CTRL_UP != 0;
    let down = buttons & SCE_CTRL_DOWN != 0;
    let confirm = buttons & SCE_CTRL_CROSS != 0;
    let cancel = buttons & SCE_CTRL_CIRCLE != 0;

    if up && prev & SCE_CTRL_UP == 0 {
        step_menu_selection(state, -1, item_count);
    }
    if down && prev & SCE_CTRL_DOWN == 0 {
        step_menu_selection(state, 1, item_count);
    }
    // 152 titles are too many to walk one press at a time: holding the pad
    // keeps scrolling after a short delay, at the same pace as in-game keys.
    let held_dir = if up { -1 } else if down { 1 } else { 0 };
    if menu_repeat_step(state, held_dir, now_us) {
        state.perf.repeats = state.perf.repeats.saturating_add(1);
        step_menu_selection(state, held_dir, item_count);
    }
    // Shoulders jump a whole page, matching `ui::list_rows()`.
    let page_step = ui::list_rows() as i32;
    if buttons & SCE_CTRL_LTRIGGER != 0 && prev & SCE_CTRL_LTRIGGER == 0 {
        step_menu_selection(state, -page_step, item_count);
    }
    if buttons & SCE_CTRL_RTRIGGER != 0 && prev & SCE_CTRL_RTRIGGER == 0 {
        step_menu_selection(state, page_step, item_count);
    }
    if confirm && prev & SCE_CTRL_CROSS == 0 {
        menu_activate(state);
    }
    if cancel && prev & SCE_CTRL_CIRCLE == 0 {
        // "Back" only means something when a game is behind the list; with
        // nothing running it would uncover a frozen panel.
        if state.running_game {
            state.menu_open = false;
            state.file_browser = None;
            if !state.keyboard_visible {
                state.fullscreen_hint_until_ms = (now_us / 1000).saturating_add(4000);
            }
        }
    }
}

fn step_menu_selection(state: &mut AppState, delta: i32, count: usize) {
    state.list_vel_px_s = 0.0;
    let visible = ui::list_rows().max(1);
    if let Some(first) = state.menu_scroll {
        let rows = count.min(visible);
        if rows > 0 && !(first..first + rows).contains(&state.menu_index) {
            state.menu_index = if delta >= 0 {
                first.min(count.saturating_sub(1))
            } else {
                (first + rows - 1).min(count.saturating_sub(1))
            };
            return;
        }
    }
    let total = count as i32;
    state.menu_index = (state.menu_index as i32 + delta).rem_euclid(total.max(1)) as usize;
    if let Some(mut first) = state.menu_scroll {
        let max_first = count.saturating_sub(visible);
        if state.menu_index < first {
            first = state.menu_index;
        } else if state.menu_index >= first + visible {
            first = state.menu_index + 1 - visible;
        }
        first = first.min(max_first);
        state.menu_scroll = Some(first);
        state.list_scroll_px = (first as i32 * ui::ROW_HEIGHT) as f32;
    }
}

fn reset_list_scroll(state: &mut AppState) {
    state.menu_scroll = None;
    state.list_scroll_px = 0.0;
    state.list_vel_px_s = 0.0;
    state.list_touch = ListTouchMode::Idle;
}

fn menu_activate(state: &mut AppState) {
    let Some(browser) = state.file_browser.as_ref() else {
        return;
    };
    let offset = usize::from(browser.cwd != GAMES_DIR);
    let idx = state.menu_index;

    if idx == 0 && offset == 1 {
        // go up
        let parent = Path::new(&browser.cwd)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| GAMES_DIR.to_string());
        if let Some(browser) = state.file_browser.as_mut() {
            browser.cwd = parent;
            refresh_browser(browser);
        }
        state.menu_index = 0;
        reset_list_scroll(state);
        return;
    }

    let entry_idx = idx - offset;
    let Some(entry) = browser.entries.get(entry_idx) else {
        return;
    };
    let target = format!("{}/{}", browser.cwd, entry.name);
    if entry.is_dir {
        if let Some(browser) = state.file_browser.as_mut() {
            browser.cwd = target;
            refresh_browser(browser);
        }
        state.menu_index = 0;
        reset_list_scroll(state);
    } else {
        let path = target.clone();
        if let Err(e) = load_game(state, &path) {
            state.ui.set_message(&truncate_chars(&e, 40), now_micros() / 1000);
        } else {
            let _ = try_load_state(state);
            state.ui.set_message(ui_text::MSG_LOADED, now_micros() / 1000);
        }
    }
}

fn apply_game_shortcut(state: &mut AppState, sc: ui::KbdShortcut, now_ms: u64) {
    match sc {
        ui::KbdShortcut::ToggleKeyboard => {
            release_game_key(state);
            state.keyboard_visible = !state.keyboard_visible;
            if !state.keyboard_visible {
                state.fullscreen_hint_until_ms = now_ms.saturating_add(4000);
            }
        }
        ui::KbdShortcut::OpenMenu => {
            open_menu(state);
        }
        ui::KbdShortcut::OpenSaves => {
            open_save_from_game(state);
        }
        ui::KbdShortcut::TogglePerfHud => {
            state.perf_hud_visible = !state.perf_hud_visible;
            if !state.keyboard_visible {
                state.fullscreen_hint_until_ms = now_ms.saturating_add(4000);
            }
        }
    }
}

/// Touch on the in-game viewport (top-right docked keyboard shortcut card or
/// fullscreen bottom hardware hint bar / wake-on-tap).
fn handle_game_touch(state: &mut AppState, x: i32, y: i32, now_ms: u64) -> bool {
    if state.keyboard_visible {
        if let Some(sc) = ui::Ui::kbd_shortcut_at(x, y) {
            apply_game_shortcut(state, sc, now_ms);
            return true;
        }
        return false;
    }
    if now_ms < state.fullscreen_hint_until_ms {
        if let Some(sc) = ui::Ui::fullscreen_bar_at(x, y) {
            apply_game_shortcut(state, sc, now_ms);
            return true;
        }
    }
    state.fullscreen_hint_until_ms = now_ms.saturating_add(4000);
    true
}

fn sync_scroll_px_from_window(state: &mut AppState, total: usize) {
    let max_first = total.saturating_sub(ui::list_rows().max(1));
    let max_px = (max_first as i32 * ui::ROW_HEIGHT) as f32;
    if state.menu_scroll.is_none() {
        let (first, _) = ui::list_window(total, state.menu_index);
        state.list_scroll_px = (first as i32 * ui::ROW_HEIGHT) as f32;
    }
    state.list_scroll_px = state.list_scroll_px.clamp(0.0, max_px);
}

fn apply_scrollbar_drag(
    state: &mut AppState,
    y: i32,
    grab_offset_y: i32,
    total: usize,
    max_scroll_px: f32,
) {
    let Some((track_top, track_h, _thumb_top, thumb_h)) = ui::Ui::list_scrollbar_metrics(total, 0.0)
    else {
        return;
    };
    let span = (track_h - thumb_h).max(1);
    let new_thumb_top = (y - grab_offset_y).clamp(track_top, track_top + span);
    let ratio = (new_thumb_top - track_top) as f32 / span as f32;
    state.list_scroll_px = (ratio * max_scroll_px).clamp(0.0, max_scroll_px);
    let max_first = total.saturating_sub(ui::list_rows().max(1));
    let first = (state.list_scroll_px / ui::ROW_HEIGHT as f32).round() as usize;
    state.menu_scroll = Some(first.min(max_first));
}

fn activate_or_select_row_at(state: &mut AppState, x: i32, y: i32) -> bool {
    let Some(row) = ui::Ui::list_row_at(x, y) else {
        return false;
    };
    let Some(browser) = state.file_browser.as_ref() else {
        return true;
    };
    let total = browser_row_count(browser);
    let (first, rows) = ui::list_window_at(total, state.menu_index, state.menu_scroll);
    let target = first + row;
    if target < first + rows && target < total {
        if state.menu_index == target {
            menu_activate(state);
        } else {
            state.menu_index = target;
            state.menu_scroll = Some(first);
            state.list_scroll_px = (first as i32 * ui::ROW_HEIGHT) as f32;
        }
    }
    true
}

/// Drive multi-frame touch gestures on the menu:
/// - Vertical finger drag & kinetic flick momentum on the Home game list;
/// - Direct thumb/track drag on the Home scrollbar;
/// - Clean single-tap selection/activation for rows, pills, rail, and subpages.
fn update_menu_touch(
    state: &mut AppState,
    touch_pos: Option<(i32, i32)>,
    prev_down: bool,
    now_us: u64,
) {
    const DRAG_THRESHOLD_PX: i32 = 9;
    const FLICK_STOP_VEL: f32 = 20.0;
    const FLICK_MAX_VEL: f32 = 3600.0;

    if !state.menu_open {
        state.list_touch = ListTouchMode::Idle;
        state.list_vel_px_s = 0.0;
        return;
    }
    if state.menu_page != MenuPage::Games {
        state.list_touch = ListTouchMode::Idle;
        state.list_vel_px_s = 0.0;
        if let Some((x, y)) = touch_pos.filter(|_| !prev_down) {
            handle_menu_touch(state, x, y);
        }
        return;
    }

    let total = state.file_browser.as_ref().map_or(0, browser_row_count);
    let visible = ui::list_rows().max(1);
    let max_first = total.saturating_sub(visible);
    let max_scroll_px = (max_first as i32 * ui::ROW_HEIGHT) as f32;

    match (touch_pos, prev_down) {
        (Some((x, y)), false) => {
            if ui::Ui::list_scrollbar_hit(x, y, total) {
                sync_scroll_px_from_window(state, total);
                state.list_vel_px_s = 0.0;
                let cur_ratio = if max_scroll_px > 0.0 {
                    state.list_scroll_px / max_scroll_px
                } else {
                    0.0
                };
                if let Some((_track_top, _track_h, thumb_top, thumb_h)) =
                    ui::Ui::list_scrollbar_metrics(total, cur_ratio)
                {
                    let grab_offset_y = if (thumb_top - 14..=thumb_top + thumb_h + 14).contains(&y)
                    {
                        y - thumb_top
                    } else {
                        thumb_h / 2
                    };
                    state.list_touch = ListTouchMode::ScrollbarDrag { grab_offset_y };
                    apply_scrollbar_drag(state, y, grab_offset_y, total, max_scroll_px);
                }
            } else if ui::Ui::list_viewport_hit(x, y) {
                sync_scroll_px_from_window(state, total);
                let caught_flick = state.list_vel_px_s.abs() > 120.0;
                state.list_vel_px_s = 0.0;
                state.list_touch = ListTouchMode::ListGesture {
                    start_x: x,
                    start_y: y,
                    last_y: y,
                    last_move_us: now_us,
                    dragging: caught_flick,
                };
            } else {
                state.list_touch = ListTouchMode::Idle;
                state.list_vel_px_s = 0.0;
                handle_menu_touch(state, x, y);
            }
        }
        (Some((_x, y)), true) => match state.list_touch {
            ListTouchMode::ScrollbarDrag { grab_offset_y } => {
                apply_scrollbar_drag(state, y, grab_offset_y, total, max_scroll_px);
            }
            ListTouchMode::ListGesture {
                start_x,
                start_y,
                mut last_y,
                mut last_move_us,
                mut dragging,
            } => {
                if !dragging && (y - start_y).abs() >= DRAG_THRESHOLD_PX {
                    dragging = true;
                    last_y = y;
                    last_move_us = now_us;
                } else if dragging && max_scroll_px > 0.0 {
                    let dy = last_y - y;
                    if dy != 0 {
                        let dt_us = now_us.saturating_sub(last_move_us).clamp(4_000, 100_000);
                        let inst_v = (dy as f32) * 1_000_000.0 / (dt_us as f32);
                        state.list_vel_px_s = if state.list_vel_px_s == 0.0 {
                            inst_v
                        } else {
                            state.list_vel_px_s * 0.45 + inst_v * 0.55
                        };
                        state.list_scroll_px =
                            (state.list_scroll_px + dy as f32).clamp(0.0, max_scroll_px);
                        let first = (state.list_scroll_px / ui::ROW_HEIGHT as f32).round() as usize;
                        state.menu_scroll = Some(first.min(max_first));
                        last_y = y;
                        last_move_us = now_us;
                    } else if now_us.saturating_sub(last_move_us) > 50_000 {
                        state.list_vel_px_s *= 0.5;
                    }
                }
                state.list_touch = ListTouchMode::ListGesture {
                    start_x,
                    start_y,
                    last_y,
                    last_move_us,
                    dragging,
                };
            }
            ListTouchMode::Idle => {}
        },
        (None, true) => match std::mem::take(&mut state.list_touch) {
            ListTouchMode::ListGesture {
                start_x,
                start_y,
                last_move_us,
                dragging,
                ..
            } => {
                if !dragging {
                    activate_or_select_row_at(state, start_x, start_y);
                } else if now_us.saturating_sub(last_move_us) > 65_000 || max_scroll_px <= 0.0 {
                    state.list_vel_px_s = 0.0;
                } else {
                    state.list_vel_px_s =
                        state.list_vel_px_s.clamp(-FLICK_MAX_VEL, FLICK_MAX_VEL);
                }
            }
            ListTouchMode::ScrollbarDrag { .. } | ListTouchMode::Idle => {
                state.list_vel_px_s = 0.0;
            }
        },
        (None, false) => {
            if state.list_vel_px_s.abs() > FLICK_STOP_VEL && max_scroll_px > 0.0 {
                let dt_s = (state.frame_dt_us.clamp(1_000, 50_000) as f32) * 1e-6;
                state.list_scroll_px =
                    (state.list_scroll_px + state.list_vel_px_s * dt_s).clamp(0.0, max_scroll_px);
                let first = (state.list_scroll_px / ui::ROW_HEIGHT as f32).round() as usize;
                state.menu_scroll = Some(first.min(max_first));
                state.list_vel_px_s *= (-6.0 * dt_s).exp();
                if state.list_vel_px_s.abs() <= FLICK_STOP_VEL
                    || state.list_scroll_px <= 0.0
                    || state.list_scroll_px >= max_scroll_px
                {
                    state.list_vel_px_s = 0.0;
                }
            }
        }
    }
}

/// Touch on the menu: one tap, one action, mirroring the drawn geometry
/// through the `ui::…_at` hit tests. Returns true when the tap was consumed
/// so the frame loop can keep it out of the game key path.
fn handle_menu_touch(state: &mut AppState, x: i32, y: i32) -> bool {
    // The rail is live on every page.
    if let Some(cell) = ui::Ui::rail_cell_at(x, y) {
        match cell {
            0 => state.menu_page = MenuPage::Games,
            1 => open_save_page(state),
            2 => {
                state.menu_page = MenuPage::Settings;
                state.settings_index = 0;
            }
            _ => {
                // Bottom return/keyboard cell: resume running game with soft keyboard.
                if state.running_game {
                    state.keyboard_visible = !state.keyboard_visible;
                    state.menu_open = false;
                    state.file_browser = None;
                    if !state.keyboard_visible {
                        state.fullscreen_hint_until_ms = (now_micros() / 1000).saturating_add(4000);
                    }
                }
            }
        }
        return true;
    }

    match state.menu_page {
        MenuPage::Games => {
            if state.running_game
                && !state.menu_resume_label.is_empty()
                && ui::Ui::header_resume_at(x, y, &state.menu_resume_label, &state.menu_counter)
            {
                state.menu_open = false;
                state.file_browser = None;
                if !state.keyboard_visible {
                    state.fullscreen_hint_until_ms = (now_micros() / 1000).saturating_add(4000);
                }
                return true;
            }
            if state.menu_can_save {
                if let Some(slot_idx) = ui::Ui::home_slot_at(x, y) {
                    open_save_page_at(state, Some(slot_idx));
                    return true;
                }
            }
            if let Some(pill) = ui::Ui::pill_at(x, y, &state.menu_primary, state.menu_can_save) {
                match pill {
                    ui::Pill::Primary => menu_activate(state),
                    ui::Pill::Settings => {
                        state.menu_page = MenuPage::Settings;
                        state.settings_index = 0;
                    }
                    ui::Pill::Save => open_save_page(state),
                }
                return true;
            }
            if activate_or_select_row_at(state, x, y) {
                return true;
            }
            false
        }
        MenuPage::Settings => {
            if ui::Ui::settings_back_at(x, y) {
                state.menu_page = MenuPage::Games;
                return true;
            }
            if let Some(btn) = ui::Ui::settings_session_at(x, y, state.running_game) {
                match btn {
                    ui::SessionBtn::Restart => {
                        let _ = restart_game(state);
                    }
                    ui::SessionBtn::Quit => quit_game(state),
                }
                return true;
            }
            let rows = settings_rows(&state.cfg, state.running_game);
            if rows.is_empty() {
                return false;
            }
            let sel_idx = state.settings_index.min(rows.len() - 1);
            if let Some(sel) = rows.get(sel_idx) {
                if let Some(hit) = ui::Ui::optstrip_hit_at(x, y, sel) {
                    match hit {
                        ui::OptStripHit::Chip(target) => {
                            if let Some(cur) = sel.current {
                                apply_setting_delta(state, sel_idx, target as i32 - cur as i32);
                            }
                        }
                        ui::OptStripHit::Prev => apply_setting_delta(state, sel_idx, -1),
                        ui::OptStripHit::Next => apply_setting_delta(state, sel_idx, 1),
                    }
                    return true;
                }
            }
            if let Some(idx) = ui::Ui::grid_field_at(x, y, SETTING_LABELS.len()) {
                state.settings_index = idx;
                return true;
            }
            false
        }
        MenuPage::Save => {
            let target = state.save_game.clone().unwrap_or_default();
            let can_save = state.running_game && state.cfg.last_game == target;
            let running_other = state.running_game && !can_save;
            let cards = save_cards(can_save, running_other, state.save_auto_size, state.save_slots);
            let sel = state.save_index.min(cards.len().saturating_sub(1));
            let cur_card = cards.get(sel);
            let can_write = can_save && cur_card.is_some_and(|c| c.writable);
            let write_occ = cur_card.is_some_and(|c| c.occupied);
            let can_load = cur_card.is_some_and(|c| c.occupied);
            if let Some(pill) = ui::Ui::save_pill_at(x, y, can_write, write_occ, can_load) {
                match pill {
                    ui::SavePill::Back => leave_save_page(state),
                    ui::SavePill::Write => execute_save_write(state, sel),
                    ui::SavePill::Load => execute_save_load(state, sel),
                }
                return true;
            }
            if let Some(idx) = ui::Ui::save_card_at(x, y, cards.len()) {
                state.save_index = idx;
                return true;
            }
            false
        }
    }
}

/// 按字符（不是字节）截断，给提示条留一点余量；中文一字算一个字符。
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

#[inline]
fn fullscreen_bar_visible(state: &AppState, now_ms: u64) -> bool {
    !state.keyboard_visible && now_ms < state.fullscreen_hint_until_ms
}

#[inline]
fn sync_keyboard_hud(state: &mut AppState) {
    state.ui.fps_hint = if state.fps <= 0.0 || state.fps >= 57.5 {
        60
    } else {
        (state.fps.round() as u32).clamp(1, 60)
    };
}

/// Stable cache key for the docked BBK 4988 keyboard background texture.
fn keyboard_cache_key(state: &AppState, landscape: bool, scale: usize) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let sk = state.ui.skin;
    mix(&mut h, sk.panel_backdrop as u64);
    mix(&mut h, sk.keyboard_bg as u64);
    mix(&mut h, sk.keyboard_key as u64);
    mix(&mut h, sk.keyboard_key_pressed as u64);
    mix(&mut h, sk.kbd_fn as u64);
    mix(&mut h, sk.kbd_sys as u64);
    mix(&mut h, sk.kbd_key_line as u64);
    mix(&mut h, sk.kbd_act_bg as u64);
    mix(&mut h, sk.kbd_dir_bg as u64);
    mix(&mut h, sk.primary as u64);
    mix(&mut h, sk.menu_sel as u64);
    mix(&mut h, sk.accent as u64);
    mix(&mut h, landscape as u64);
    mix(&mut h, scale as u64);
    mix(&mut h, state.ui.fps_hint as u64);
    for b in state.ui.active_game_title.bytes() {
        mix(&mut h, b as u64);
    }
    mix(&mut h, state.held_key.map_or(0xFF, |k| k as u64));
    h
}

/// Content hash covering every state field that can alter `compose_menu`,
/// `draw_message`, or the diagnostics HUD while `state.menu_open` is true.
fn menu_scene_key(state: &AppState, now_ms: u64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let mix_str = |h: &mut u64, s: &str| {
        mix(h, s.len() as u64);
        for b in s.bytes() {
            mix(h, b as u64);
        }
    };
    mix(&mut h, state.menu_page as u64);
    mix(&mut h, state.cfg.theme as u64);
    mix(&mut h, state.cfg.skin as u64);
    mix(&mut h, state.cfg.ghosting as u64);
    mix(&mut h, state.cfg.cpu_rate.to_bits() as u64);
    mix(&mut h, state.cfg.timer_rate.to_bits() as u64);
    mix(&mut h, state.cfg.key_repeat_ms);
    mix(&mut h, state.cfg.cheats as u64);
    mix(&mut h, state.cfg.model as u64);
    mix(&mut h, state.cfg.render as u64);
    mix(&mut h, state.cfg.display_core as u64);
    mix(&mut h, state.cfg.landscape as u64);
    mix(&mut h, state.cfg.keyboard_on_boot as u64);
    mix(&mut h, state.cfg.diagnostics as u64);
    mix(&mut h, state.cfg.scale as u64);
    mix_str(&mut h, &state.cfg.last_game);

    mix(&mut h, state.running_game as u64);
    mix(&mut h, state.emu.is_running() as u64);
    mix(&mut h, state.emu.frame_count());
    mix(&mut h, state.probe.epoch);

    mix(&mut h, state.menu_index as u64);
    mix(&mut h, state.menu_scroll.unwrap_or(usize::MAX) as u64);
    mix(&mut h, state.list_scroll_px.to_bits() as u64);
    mix(
        &mut h,
        matches!(state.list_touch, ListTouchMode::ScrollbarDrag { .. }) as u64,
    );
    mix(&mut h, state.settings_index as u64);
    mix(&mut h, state.save_index as u64);

    if let Some(ref sg) = state.save_game {
        mix_str(&mut h, sg);
    } else {
        mix(&mut h, u64::MAX);
    }
    mix(&mut h, state.save_auto_size.unwrap_or(u64::MAX));
    mix(&mut h, state.save_sram_present as u64);
    for s in state.save_slots {
        mix(&mut h, s.unwrap_or(u64::MAX));
    }

    if let Some(ref b) = state.file_browser {
        mix_str(&mut h, &b.cwd);
        mix(&mut h, b.entries.len() as u64);
        let offset = usize::from(b.cwd != GAMES_DIR);
        if let Some(e) = b.entries.get(state.menu_index.saturating_sub(offset)) {
            mix_str(&mut h, &e.name);
            mix(&mut h, e.size);
        }
    }

    mix(&mut h, state.perf_hud_visible as u64);
    if state.perf_hud_visible {
        mix(&mut h, state.hud_cache.gen);
    }
    if let Some(((tx, _, tw, _), tkey)) = state.ui.message_rect_and_key(now_ms) {
        mix(&mut h, tkey);
        mix(&mut h, ((tx as u64) << 16) ^ (tw as u64));
    } else {
        mix(&mut h, 0);
    }
    h
}

/// Render and present one frame through the triple-buffered sceGxm GPU path.
///
/// Steady-state gameplay (both full-screen and with the non-overlapping docked
/// BBK 4988 keyboard open) uploads only the raw 159x96 RGB565 LCD (~30.5 KiB,
/// or 0 bytes when unchanged) and lets SGX543MP4 draw the backdrop/bezel (or
/// cached keyboard housing), scaled LCD quad, and cached HUD/banner/toast
/// overlays. Idle menu frames reuse the cached `ui_tex` with zero CPU redraw.
fn render_and_present_gpu(state: &mut AppState, gpu: &mut GpuDisplay, now_ms: u64) -> u64 {
    diag_mark("render");
    if state.menu_open {
        if state.perf_hud_visible {
            ensure_hud_cache(state);
        }
        let ui_key = menu_scene_key(state, now_ms);
        let mut uploaded = 0usize;
        if gpu.ui_needs_upload(ui_key) {
            let _ = render_and_plan_at(state, now_ms);
            // Invalidate Dots staging cache because software UI painted `frame_fb`.
            state.frame_shown.layout = None;
            state.frame_shown.lcd.clear();
            uploaded = gpu.upload_ui_cached(&state.frame_fb, ui_key);
        }
        let t_present = now_micros();
        diag_mark("present");
        gpu.draw_ui_scene();
        let t_wait = now_micros();
        state.perf.written_px += uploaded as u64;
        state.perf.present += (t_wait - t_present) as u32;
        gpu.swap_buffers();
        let t_vblank = now_micros();
        let wait_us = t_vblank.saturating_sub(t_wait);
        state.perf.wait += wait_us as u32;
        return wait_us;
    }

    let hud_on = state.perf_hud_visible;
    if hud_on {
        ensure_hud_cache(state);
    }

    state.emu.set_lcd_frame_dt_us(EMULATED_FRAME_US);
    let ghost = ui_text::ghost_frames(state.cfg.ghosting);
    let t0 = now_micros();
    state.emu.render_lcd_with_orientation(&mut state.lcd_buf, ghost);
    let t1 = now_micros();
    state.perf.decode += (t1 - t0) as u32;

    let landscape = state.cfg.landscape;
    let keyboard = state.keyboard_visible;
    if keyboard {
        sync_keyboard_hud(state);
    }
    let (lw, lh) = lcd_dims(landscape);
    let scale = effective_scale(landscape, state.cfg.scale as u8, keyboard);
    let (ox_i, oy_i, _, _) = lcd_rect_for(landscape, state.cfg.scale as u8, keyboard);
    let ox = ox_i as usize;
    let oy = oy_i as usize;
    let edge = blit_edge_for(state.cfg.render, scale);
    let seams = edge != BlitEdge::Plain;
    let sym_soft = edge == BlitEdge::Soft && scale >= 3;
    let show_banner = fullscreen_bar_visible(state, now_ms);

    let mut use_dots = false;
    let mut uploaded_px = 0usize;

    let t_blt = now_micros();
    if seams {
        let layout = frame_layout(state);
        if state.frame_shown.layout == layout && state.frame_shown.lcd.len() == state.lcd_buf.len() {
            let mut dirty_lcd = [false; 160];
            let mut any_dirty = false;
            for y in 0..lh {
                let line = y * lw..(y + 1) * lw;
                if state.lcd_buf[line.clone()] != state.frame_shown.lcd[line] {
                    dirty_lcd[y] = true;
                    if y > 0 {
                        dirty_lcd[y - 1] = true;
                    }
                    if sym_soft && y + 1 < lh {
                        dirty_lcd[y + 1] = true;
                    }
                    any_dirty = true;
                }
            }
            if any_dirty {
                blit_blocks_dirty(
                    &mut state.frame_fb,
                    &state.lcd_buf,
                    lw,
                    lh,
                    ox,
                    oy,
                    scale,
                    edge,
                    Some(&dirty_lcd[..lh]),
                    &mut state.blit,
                );
                for y in 0..lh {
                    if dirty_lcd[y] {
                        let line = y * lw..(y + 1) * lw;
                        state.frame_shown.lcd[line.clone()].copy_from_slice(&state.lcd_buf[line]);
                    }
                }
            }
        } else {
            blit_blocks_dirty(
                &mut state.frame_fb,
                &state.lcd_buf,
                lw,
                lh,
                ox,
                oy,
                scale,
                edge,
                None,
                &mut state.blit,
            );
            state.frame_shown.layout = layout;
            state.frame_shown.lcd.clear();
            state.frame_shown.lcd.extend_from_slice(&state.lcd_buf);
        }
    }
    let t_chr = now_micros();
    state.perf.blit += (t_chr - t_blt) as u32;

    let banner_key = (state.ui.skin.bar_bg as u64) << 32 | (state.ui.skin.text_dim as u64);
    if show_banner && gpu.banner_needs_upload(banner_key) {
        let (bx, by, bw, bh) = ui::Ui::fullscreen_bar_rect();
        ui_helpers::fill_rect(
            &mut state.fb_front,
            bx,
            by,
            bw,
            bh,
            state.ui.skin.panel_backdrop,
        );
        state.ui.draw_fullscreen_bar(&mut state.fb_front);
        uploaded_px += gpu.upload_banner_rect(
            &state.fb_front,
            bx.max(0) as usize,
            by.max(0) as usize,
            bw.max(0) as usize,
            bh.max(0) as usize,
            banner_key,
        );
    }
    if hud_on {
        let (hx0, hy0, hx1, hy1) = state.hud_cache.rect;
        let rect = (
            hx0.max(0) as usize,
            hy0.max(0) as usize,
            (hx1 - hx0).max(0) as usize,
            (hy1 - hy0).max(0) as usize,
        );
        if gpu.hud_needs_upload(state.hud_cache.gen, rect) {
            let _ = draw_overlay_lines(&mut state.fb_front, &state.hud_cache.lines);
            uploaded_px += gpu.upload_hud_rect(
                &state.fb_front,
                rect.0,
                rect.1,
                rect.2,
                rect.3,
                state.hud_cache.gen,
            );
        }
    }
    let toast_info = state.ui.message_rect_and_key(now_ms);
    let show_toast = toast_info.is_some();
    if let Some(((tx, ty, tw, th), toast_key)) = toast_info {
        let rect = (
            tx.max(0) as usize,
            ty.max(0) as usize,
            tw.max(0) as usize,
            th.max(0) as usize,
        );
        if gpu.toast_needs_upload(toast_key, rect) {
            ui_helpers::fill_rect(&mut state.fb_front, tx, ty, tw, th, 0x0000_0000);
            state.ui.draw_message(&mut state.fb_front, now_ms);
            uploaded_px += gpu.upload_toast_rect(
                &state.fb_front,
                rect.0,
                rect.1,
                rect.2,
                rect.3,
                toast_key,
            );
        }
    }
    // Docked keyboard background: rasterize into `fb_front` only when the
    // keyboard opens, skin/layout changes, or a key press state toggles.
    let kbd_key = if keyboard { keyboard_cache_key(state, landscape, scale) } else { 0 };
    let kbd_dirty = keyboard && gpu.kbd_needs_upload(kbd_key);
    if kbd_dirty {
        state.fb_front.fill(state.ui.skin.panel_backdrop);
        state.ui.draw_bezel(
            &mut state.fb_front,
            ox_i,
            oy_i,
            (lw * scale) as i32,
            (lh * scale) as i32,
        );
        state.ui.draw_keyboard(&mut state.fb_front);
    }
    let t_present = now_micros();
    state.perf.chrome += (t_present - t_chr) as u32;

    diag_mark("present");
    if kbd_dirty {
        uploaded_px += gpu.upload_keyboard_scene(&state.fb_front, kbd_key);
    }
    if seams {
        let mode = match edge {
            BlitEdge::Soft => 1,
            _ => 0,
        };
        if let Some(px) = gpu.upload_dots_dirty(
            &state.frame_fb,
            ox,
            oy,
            lw * scale,
            lh * scale,
            &state.lcd_buf,
            lw,
            lh,
            scale,
            mode,
        ) {
            uploaded_px += px;
            use_dots = true;
        }
    }
    if !use_dots {
        uploaded_px += gpu.upload_lcd_rgb565(&state.lcd_buf, lw, lh);
    }

    gpu.draw_game_scene(
        state.ui.skin.panel_backdrop,
        state.ui.skin.line_hi,
        ox_i,
        oy_i,
        lw,
        lh,
        scale,
        use_dots,
        keyboard,
        show_banner,
        hud_on,
        show_toast,
    );
    let t_wait = now_micros();
    state.perf.written_px += uploaded_px as u64;
    state.perf.present += (t_wait - t_present) as u32;
    gpu.swap_buffers();
    let t_vblank = now_micros();
    let wait_us = t_vblank.saturating_sub(t_wait);
    state.perf.wait += wait_us as u32;
    wait_us
}

/// Render the current frame into `state.frame_fb` and return the dirty CDRAM
/// column spans to copy (`None` = full screen), updating `state.frame_shown`.
///
/// During steady-state gameplay (`!menu_open && !keyboard_visible`), the
/// housing backdrop and bezel never change and only a subset of the 96 LCD
/// rows differ from what `state.frame_fb` already holds from two frames ago.
/// Diffing against `state.frame_shown.lcd` lets us skip `fill_backdrop`,
/// `draw_bezel`, unchanged LCD rows, unchanged HUD frames, and the static
/// margins during CDRAM scanout — while guaranteeing pixel-exact parity with
/// a full redraw whenever layout, transient overlays, or HUD geometry change.
fn render_and_plan(state: &mut AppState) -> Option<RowSpans> {
    render_and_plan_at(state, now_micros() / 1000)
}

fn render_and_plan_at(state: &mut AppState, now_ms: u64) -> Option<RowSpans> {
    state.overlay_rows.clear();
    let hud_on = state.perf_hud_visible;
    if hud_on {
        ensure_hud_cache(state);
    }

    if state.menu_open {
        // The menu owns the whole screen: no LCD decode, no blit, no ghosting
        // update. Skipping the LCD means nothing behind the panel can change
        // from one frame to the next, so the menu has no source of flicker.
        let t0 = now_micros();
        compose_menu(state);
        draw_transient_overlays(state, now_ms);
        if hud_on {
            draw_cached_hud(state);
        }
        state.perf.chrome += (now_micros() - t0) as u32;
        state.frame_shown.layout = None;
        state.frame_shown.lcd.clear();
        state.frame_shown.had_transient = false;
        state.frame_shown.hud = None;
        return None;
    }

    // Ghosting follows *emulated* time. One `run_frame()` is exactly 66_666
    // CPU cycles at 4 MHz, i.e. 16.667 ms of game time, however long the
    // host machine actually took.
    state.emu.set_lcd_frame_dt_us(EMULATED_FRAME_US);
    let ghost = ui_text::ghost_frames(state.cfg.ghosting);
    let t0 = now_micros();
    state.emu.render_lcd_with_orientation(&mut state.lcd_buf, ghost);
    let t1 = now_micros();
    state.perf.decode += (t1 - t0) as u32;

    if state.keyboard_visible {
        sync_keyboard_hud(state);
    }
    let layout = frame_layout(state);
    let transient = fullscreen_bar_visible(state, now_ms) || state.ui.message_visible(now_ms);
    let prev_hud = state.frame_shown.hud;
    let hud_compatible = match (hud_on, prev_hud) {
        (false, None) | (true, None) => true,
        (false, Some(_)) => false,
        (true, Some((_, pr))) => {
            let nr = state.hud_cache.rect;
            nr.0 <= pr.0 && nr.1 <= pr.1 && nr.2 >= pr.2 && nr.3 >= pr.3
        }
    };
    let incremental = matches!((layout, state.frame_shown.layout), (Some(now), Some(prev)) if now == prev)
        && state.frame_shown.lcd.len() == state.lcd_buf.len()
        && !transient
        && !state.frame_shown.had_transient
        && hud_compatible;

    if let Some(now) = layout.filter(|_| incremental) {
        let (lw, lh) = lcd_dims(now.landscape);
        let (ox_i, oy_i, _, _) = lcd_rect_for(now.landscape, now.scale as u8, now.keyboard);
        let scale = effective_scale(now.landscape, now.scale as u8, now.keyboard);
        let ox = ox_i as usize;
        let oy = oy_i as usize;
        let edge = blit_edge_for(now.render, scale);
        let seams = edge != BlitEdge::Plain;
        let sym_soft = edge == BlitEdge::Soft && scale >= 3;

        let t_blt = now_micros();
        let mut dirty_lcd = [false; 160];
        let mut any_dirty = false;
        for y in 0..lh {
            let line = y * lw..(y + 1) * lw;
            if state.lcd_buf[line.clone()] != state.frame_shown.lcd[line] {
                dirty_lcd[y] = true;
                if seams && y > 0 {
                    dirty_lcd[y - 1] = true;
                }
                if sym_soft && y + 1 < lh {
                    dirty_lcd[y + 1] = true;
                }
                any_dirty = true;
            }
        }

        let mut spans: RowSpans = [(0, 0); SCREEN_HEIGHT];
        if any_dirty {
            blit_blocks_dirty(
                &mut state.frame_fb,
                &state.lcd_buf,
                lw,
                lh,
                ox,
                oy,
                scale,
                edge,
                Some(&dirty_lcd[..lh]),
                &mut state.blit,
            );
            let lcd_x0 = ox_i;
            let lcd_x1 = ox_i + (lw * scale) as i32;
            for y in 0..lh {
                if dirty_lcd[y] {
                    let line = y * lw..(y + 1) * lw;
                    state.frame_shown.lcd[line.clone()].copy_from_slice(&state.lcd_buf[line]);
                    let top = oy_i + (y * scale) as i32;
                    mark_span(&mut spans, top, top + scale as i32, lcd_x0, lcd_x1);
                }
            }
        }
        let t_chr = now_micros();
        state.perf.blit += (t_chr - t_blt) as u32;

        if hud_on {
            let (hx0, hy0, hx1, hy1) = state.hud_cache.rect;
            let hud_stale = prev_hud.is_none_or(|(g, _)| g != state.hud_cache.gen);
            let hud_overlapped = any_dirty
                && hx0 < ox_i + (lw * scale) as i32
                && hx1 > ox_i
                && {
                    let r0 = hy0.clamp(0, SCREEN_HEIGHT as i32) as usize;
                    let r1 = hy1.clamp(0, SCREEN_HEIGHT as i32) as usize;
                    spans[r0..r1].iter().any(|&(a, b)| a < b)
                };
            if hud_stale || hud_overlapped {
                draw_cached_hud(state);
                mark_span(&mut spans, hy0, hy1, hx0, hx1);
                state.frame_shown.hud = Some((state.hud_cache.gen, state.hud_cache.rect));
            }
        }
        let t_end = now_micros();
        state.perf.chrome += (t_end - t_chr) as u32;
        return Some(spans);
    }

    // Full redraw path (first frames, menu/keyboard toggle, layout change,
    // boot banner / toast appearing or vanishing, or HUD turning off/shrinking).
    let t_blt = now_micros();
    blit_lcd_into_for(
        &mut state.frame_fb,
        &state.lcd_buf,
        state.cfg.landscape,
        state.cfg.scale as u8,
        state.keyboard_visible,
        state.cfg.render,
        state.ui.skin.panel_backdrop,
        &mut state.blit,
    );
    let t_chr = now_micros();
    // Bezel: the LCD reads as a screen set into the machine, not a
    // rectangle floating on black. Drawn after the blit so the inner black
    // edge overlaps the panel by one pixel.
    let (bx, by, bw, bh) = lcd_rect_for(
        state.cfg.landscape,
        state.cfg.scale as u8,
        state.keyboard_visible,
    );
    state.ui.draw_bezel(&mut state.frame_fb, bx, by, bw, bh);
    if state.keyboard_visible {
        state.ui.draw_keyboard(&mut state.frame_fb);
    }
    draw_transient_overlays(state, now_ms);
    if hud_on {
        draw_cached_hud(state);
    }
    let t_end = now_micros();
    state.perf.blit += (t_chr - t_blt) as u32;
    state.perf.chrome += (t_end - t_chr) as u32;

    state.frame_shown.layout = layout;
    state.frame_shown.lcd.clear();
    if layout.is_some() {
        state.frame_shown.lcd.extend_from_slice(&state.lcd_buf);
    }
    state.frame_shown.had_transient = transient;
    state.frame_shown.hud = hud_on.then_some((state.hud_cache.gen, state.hud_cache.rect));
    None
}

#[cfg(test)]
fn render(state: &mut AppState) {
    let _ = render_and_plan(state);
}

fn draw_transient_overlays(state: &mut AppState, now_ms: u64) {
    let show_bar = !state.menu_open && fullscreen_bar_visible(state, now_ms);
    let fb = &mut state.frame_fb;
    if show_bar {
        let (_, by, _, bh) = state.ui.draw_fullscreen_bar(fb);
        state.overlay_rows.push((by - 2, by + bh + 2));
    }
    if state.ui.message_visible(now_ms) {
        state.overlay_rows.push((10, 52));
    }
    state.ui.draw_message(fb, now_ms);
}

/// Where the last second of frames went, drawn straight onto the framebuffer.
///
/// Shown when `diagnostics` is on, or automatically once the loop has missed
/// its budget for two seconds in a row: a screenshot of this strip is enough to
/// tell a slow emulator from a slow blit from an uncached copy that costs more
/// than the whole rest of the frame.
/// Ink and plate of the on-screen frame counter.
const PERF_HUD_INK: u32 = 0xFFFFC857;
/// Plate behind the counter, 84% opaque so the LCD stays readable underneath.
const PERF_HUD_PLATE: u32 = 0xD8000000;

/// Where the last [`Perf::WINDOW`] frames went, as three short lines.
///
/// `CPY` is the display hand-over (cache flush plus `sceDisplaySetFrameBuf`)
/// and `WAI` is time parked on the vblank, which is the one cost the emulator
/// cannot remove: it says how far the frame missed the 16.7 ms deadline.
fn perf_hud_lines(perf: &Perf, fps: f64, clocks: (i32, i32)) -> [String; 3] {
    let a = perf.avg;
    [
        format!("EMU {:5.2} DEC {:5.2} BLT {:5.2}", a[0], a[1], a[2]),
        format!("CPY {:5.2} WAI {:5.2} IDL {:5.2}", a[4], a[5], a[6]),
        format!("CHR {:5.2} FPS {:5.1} CLK {}/{}", a[3], fps, clocks.0, clocks.1),
    ]
}

/// Compute the pixel bounding rect `(x0, y0, x1, y1)` of an overlay plate.
fn overlay_lines_rect(lines: &[String]) -> (i32, i32, i32, i32) {
    let width = lines
        .iter()
        .map(|line| ui_helpers::text_width(line, 1))
        .max()
        .unwrap_or(0)
        + 12;
    let height = lines.len() as i32 * 16 + 8;
    let w = width.max(120);
    (6, 6, 6 + w, 6 + height)
}

/// Draw `lines` as a translucent plate in the top-left corner.
/// Returns the screen rows the plate covers.
fn draw_overlay_lines(fb: &mut [u32], lines: &[String]) -> (i32, i32) {
    let (x0, y0, x1, y1) = overlay_lines_rect(lines);
    ui_helpers::fill_rect(fb, x0, y0, x1 - x0, y1 - y0, PERF_HUD_PLATE);
    let mut y = y0 + 4;
    for line in lines {
        ui_helpers::draw_text(fb, x0 + 6, y, line, PERF_HUD_INK, 1);
        y += 16;
    }
    (y0, y1)
}

fn ensure_hud_cache(state: &mut AppState) {
    let key = (
        state.perf.window_gen,
        state.cfg.diagnostics,
        state.cfg.key_repeat_ms,
        state.emu.cpu_rate().to_bits(),
        state.emu.timer_rate().to_bits(),
        state.emu.cheat.has_active_cheats(),
    );
    if state.hud_cache.gen != 0 && state.hud_cache.key == key {
        return;
    }
    let base = perf_hud_lines(&state.perf, state.fps, state.clocks);
    state.hud_cache.lines.clear();
    state.hud_cache.lines.extend(base);
    state.hud_cache.lines.push(format!(
        "SPD {:.2}/{:.2} CHT {} AWK {:5} FLW {}",
        state.emu.cpu_rate(),
        state.emu.timer_rate(),
        if state.emu.cheat.has_active_cheats() { 1 } else { 0 },
        state.perf.last_awake,
        state.perf.last_flash_writes
    ));
    if state.cfg.diagnostics {
        state.hud_cache.lines.push(format!(
            "INP RPT {:2}/{} INT {:3}ms OUT {:3}%",
            state.perf.last_repeats,
            Perf::WINDOW,
            state.cfg.key_repeat_ms,
            state.perf.last_out_pct,
        ));
    }
    state.hud_cache.rect = overlay_lines_rect(&state.hud_cache.lines);
    state.hud_cache.key = key;
    state.hud_cache.gen = state.hud_cache.gen.wrapping_add(1).max(1);
}

fn draw_cached_hud(state: &mut AppState) {
    let rows = draw_overlay_lines(&mut state.frame_fb, &state.hud_cache.lines);
    state.overlay_rows.push(rows);
}

/// Paint the menu over an opaque backdrop. Kept apart from [`render`] so the
/// menu path provably never touches the emulated LCD.
fn compose_menu(state: &mut AppState) {
    // Page contents are assembled *before* the framebuffer is borrowed: the
    // details panel reads the config and the file browser, which would clash
    // with the mutable borrow of `frame_fb` used for drawing.
    let fps = state.fps;
    let games = matches!(state.menu_page, MenuPage::Games).then(|| {
        let title = ui_text::HOME_TITLE;
        // The browser is moved out for the duration of the call so the
        // details panel can reach the probe cache through `&mut AppState`.
        let browser = state.file_browser.take();
        let (items, info) = match browser.as_ref() {
            Some(b) => (browser_items(state, b), info_panel(state, b)),
            None => (Vec::new(), InfoPanel::empty(ui_text::INFO_EMPTY)),
        };
        state.file_browser = browser;
        let clamped_idx = state.menu_index.min(items.len().saturating_sub(1));
        state.menu_primary = info.primary.clone();
        state.menu_can_save = info.can_open_saves;
        state.menu_resume_label = info.resume_banner.clone().unwrap_or_default();
        state.menu_counter = if items.is_empty() {
            "00 / 00".to_string()
        } else {
            format!("{:02} / {:02}", (clamped_idx + 1).min(items.len()), items.len())
        };
        (title.to_string(), items, info, clamped_idx)
    });
    let settings = matches!(state.menu_page, MenuPage::Settings).then(|| {
        state.menu_primary.clear();
        state.menu_can_save = false;
        let rows = settings_rows(&state.cfg, state.running_game);
        let selected = state.settings_index.min(rows.len().saturating_sub(1));
        (rows, selected)
    });
    let saves = matches!(state.menu_page, MenuPage::Save).then(|| {
        state.menu_primary.clear();
        state.menu_can_save = false;
        let target = state.save_game.clone().unwrap_or_default();
        let can_save = state.running_game && state.cfg.last_game == target;
        let running_other = state.running_game && !can_save;
        let cards = save_cards(can_save, running_other, state.save_auto_size, state.save_slots);
        let selected = state.save_index.min(cards.len().saturating_sub(1));
        let title = save_page_title(&target);
        let model_id = save_page_model(state, &target).to_ascii_uppercase();
        let subtag = format!("{model_id} · {}", ui_text::SAVE_SUBTAG_SUFFIX);
        let preview = state
            .save_slot_previews
            .get(selected)
            .and_then(|p| p.clone())
            .or_else(|| {
                can_save.then(|| {
                    let mut buf = vec![0u16; 159 * 96];
                    state.emu.set_lcd_orientation(core_orientation(true));
                    state.emu.render_lcd_with_orientation(&mut buf, 0);
                    if !state.cfg.landscape {
                        state.emu.set_lcd_orientation(core_orientation(false));
                    }
                    buf
                })
            });
        (
            cards,
            selected,
            title,
            subtag,
            can_save,
            state.save_sram_present,
            preview,
            state.running_game,
        )
    });

    let fb: &mut [u32] = &mut state.frame_fb;
    ui_helpers::fill_rect(
        fb,
        0,
        0,
        SCREEN_WIDTH as i32,
        SCREEN_HEIGHT as i32,
        state.ui.skin.menu_bg,
    );

    if let Some((title, items, info, index)) = games {
        let hint = ui_text::menu_hint(fps);
        let max_first = items.len().saturating_sub(ui::list_rows().max(1));
        let max_px = (max_first as i32 * ui::ROW_HEIGHT) as f32;
        let scroll_ratio = state
            .menu_scroll
            .map(|_| if max_px > 0.0 { state.list_scroll_px / max_px } else { 0.0 });
        let sb_drag = matches!(state.list_touch, ListTouchMode::ScrollbarDrag { .. });
        state.ui.draw_home_scrolled(
            fb,
            &title,
            &items,
            index,
            state.menu_scroll,
            scroll_ratio,
            sb_drag,
            &info,
            &hint,
        );
    } else if let Some((rows, selected)) = settings {
        let settings_title = format!("{} · {}", ui_text::SETTINGS_TITLE, BUILD_TAG);
        state
            .ui
            .draw_settings(fb, &settings_title, &rows, selected, ui_text::settings_hint());
    } else if let Some((cards, selected, title, subtag, can_save, sram, preview, running)) = saves {
        state.ui.draw_saves(
            fb,
            &title,
            &subtag,
            &cards,
            selected,
            can_save,
            sram,
            preview.as_deref(),
            running,
        );
    }
}

// ---------------------------------------------------------------------------
// Crash diagnostics
// ---------------------------------------------------------------------------

/// Off unless `diagnostics=1` is set in config.txt. When off the frame loop
/// never touches the filesystem: rewrites of `last_run.txt` four times a second
/// while a game runs are needless I/O churn on ux0, not to mention flash wear.
static mut DIAG_ENABLED: bool = false;
static mut DIAG_FRAME: u32 = 0;
static mut DIAG_LAST: &str = "";
/// Microsecond timestamp of the last heartbeat write. The frame loop touches
/// five stages per frame, so writing on every stage change would mean hundreds
/// of file opens per second; a quarter second of granularity is plenty to tell
/// which stage a silent abort happened in.
static mut DIAG_TICK: u64 = 0;
/// Filled in by `diag_begin` with the previous run's last stage when it did
/// not shut down cleanly.
static mut DIAG_PREV: Option<String> = None;

fn diag_begin(enabled: bool) {
    unsafe {
        DIAG_ENABLED = enabled;
        DIAG_FRAME = 0;
        DIAG_LAST = "";
        DIAG_TICK = 0;
        DIAG_PREV = None;
        if !enabled {
            return;
        }
    }
    let prev = fs::read_to_string(DIAG_FILE).ok();
    unsafe {
        DIAG_PREV = prev.filter(|t| !t.starts_with("clean"));
    }
}

fn diag_end() {
    unsafe {
        if !DIAG_ENABLED {
            return;
        }
    }
    let _ = fs::write(DIAG_FILE, "clean");
}

/// Whether a heartbeat write is due. Kept separate from the writing path so the
/// two rules that matter — never write when diagnostics are off, and never more
/// than four times a second when they are on — are testable without a filesystem.
fn diag_due(enabled: bool, now: u64, last: u64) -> bool {
    enabled && now.wrapping_sub(last) >= 250_000
}

/// Record the stage the frame loop is entering, at most four times a second.
/// The point is that the file survives a hard abort, which prints nothing.
fn diag_mark(stage: &'static str) {
    unsafe {
        if !DIAG_ENABLED {
            return;
        }
        if stage == "input" {
            DIAG_FRAME = DIAG_FRAME.wrapping_add(1);
        }
        DIAG_LAST = stage;
        let now = now_micros();
        if !diag_due(true, now, DIAG_TICK) {
            return;
        }
        DIAG_TICK = now;
        let _ = fs::write(DIAG_FILE, format!("{stage} frame {}", DIAG_FRAME));
    }
}

// ---------------------------------------------------------------------------
// Audio pump thread
// ---------------------------------------------------------------------------

fn sleep_interruptible(mut rem_us: u32, stop: &AtomicBool) {
    while rem_us > 0 && !stop.load(Ordering::Acquire) {
        let step = rem_us.min(10_000);
        delay_micros(step);
        rem_us -= step;
    }
}

fn spawn_audio_pump(
    initial_port: SceUID,
    ring: Arc<Pcm16Ring>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
) -> Option<std::thread::JoinHandle<()>> {
    if initial_port < 0 {
        return None;
    }
    let thread = std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut port = initial_port;
            let mut pcm = vec![0i16; AUDIO_BLOCK_FRAMES * 2];
            let mut retry_delay_us = 50_000u32;
            while !stop.load(Ordering::Acquire) {
                if paused.load(Ordering::Acquire) {
                    sleep_interruptible(16_000, &stop);
                    continue;
                }
                if port < 0 {
                    port = audio_out_open_bgm(AUDIO_BLOCK_FRAMES, AUDIO_SAMPLE_RATE);
                    if port < 0 {
                        sleep_interruptible(retry_delay_us, &stop);
                        retry_delay_us = (retry_delay_us.saturating_mul(2)).min(250_000);
                        continue;
                    }
                    retry_delay_us = 50_000;
                }
                ring.pop_stereo_into(&mut pcm);
                // SDK consumes signed 16-bit interleaved stereo. On Vita a
                // sleep/LiveArea switch can invalidate the port or return a
                // transient error: release & reopen instead of dying forever.
                if unsafe { audio_out_output(port, pcm.as_ptr().cast()) } < 0 {
                    audio_out_release_port(port);
                    port = -1;
                    sleep_interruptible(retry_delay_us, &stop);
                    retry_delay_us = (retry_delay_us.saturating_mul(2)).min(250_000);
                } else {
                    retry_delay_us = 50_000;
                }
            }
            if port >= 0 {
                audio_out_release_port(port);
            }
        })
        .ok();
    if thread.is_none() {
        audio_out_release_port(initial_port);
    }
    thread
}

impl Drop for AppState {
    fn drop(&mut self) {
        let _ = display_blackout();
        unregister_power_callback(self.power_cb);
        self.audio_stop.store(true, Ordering::Release);
        if let Some(thread) = self.audio_thread.take() {
            let _ = thread.join();
        }
    }
}

// ---------------------------------------------------------------------------
// C ABI for the Vita entry shim
// ---------------------------------------------------------------------------

static mut APP_STATE: Option<Box<AppState>> = None;
static mut QUIT_REQUESTED: bool = false;

/// vite: module bootstrap called by the C shim (`main` in main.c).
#[no_mangle]
pub extern "C" fn bbkemu_vita_start() -> i32 {
    unsafe {
        QUIT_REQUESTED = false;
        let Some(state) = app_new() else {
            return -1;
        };
        diag_begin(state.cfg.diagnostics);
        APP_STATE = Some(state);
    }
    0
}

/// vite: one frame tick, called from the shim's main loop.
#[no_mangle]
pub extern "C" fn bbkemu_vita_frame() {
    unsafe {
        let Some(state_box) = APP_STATE.as_mut() else { return };
        let state_ptr: *mut AppState = state_box.as_mut() as *mut AppState;
        let state = &mut *state_ptr;
        run_frame(state);
    }
}

/// vite: 1 when the frontend asked to quit (Exit held in the main menu).
#[no_mangle]
pub extern "C" fn bbkemu_vita_should_quit() -> i32 {
    unsafe { QUIT_REQUESTED as i32 }
}

/// vite: flush saves before shutdown.
#[no_mangle]
pub extern "C" fn bbkemu_vita_shutdown() {
    unsafe {
        if let Some(state) = APP_STATE.as_mut() {
            let _ = save_progress(state);
        }
        APP_STATE = None;
        diag_end();
    }
}

/// On-screen LCD dimensions for the chosen layout.
///
/// The core's `Portrait` output is the native 159x96 panel (identity) and its
/// `Landscape` rotates that into a 96x159 tall strip. A handheld held sideways
/// wants the native panel, so `landscape == true` keeps 159x96 and disables the
/// core rotation; portrait layout uses the rotated strip.
fn lcd_dims(landscape: bool) -> (usize, usize) {
    if landscape {
        (159, 96)
    } else {
        (96, 159)
    }
}

/// Core orientation that produces the buffer shape `lcd_dims` expects.
///
/// The core's `Landscape` rotates the panel into a 96 wide x 159 tall strip,
/// i.e. it is the *portrait* layout for us; a handheld held sideways wants the
/// native 159x96 panel and therefore the core's `Portrait` (identity). Both the
/// startup path and the game-load path must go through here: they used to carry
/// their own copy of the mapping, and the copy in `load_game` was inverted,
/// which squashed every game screen into garbage.
fn core_orientation(landscape: bool) -> bbkemu_core::lcd::LcdOrientation {
    if landscape {
        bbkemu_core::lcd::LcdOrientation::Portrait
    } else {
        bbkemu_core::lcd::LcdOrientation::Landscape
    }
}

/// Largest integer upscale that still fits the 960x544 panel.
fn max_scale(landscape: bool) -> usize {
    let (w, h) = lcd_dims(landscape);
    (crate::vita::SCREEN_WIDTH / w).min(crate::vita::SCREEN_HEIGHT / h).max(1)
}

/// Largest integer upscale that fits either full-screen or the elevated upper
/// viewport when the docked BBK 4988 keyboard is visible.
fn max_scale_for(landscape: bool, keyboard_visible: bool) -> usize {
    if !keyboard_visible {
        return max_scale(landscape);
    }
    let (w, h) = lcd_dims(landscape);
    // Keep 6 px clearance on every side for the LCD bezel inside the wing
    // gap and above the bottom deck so nothing touches or overlaps.
    let wing_gap = input_map::RIGHT_WING_RECT.0
        - (input_map::LEFT_WING_RECT.0 + input_map::LEFT_WING_RECT.2);
    let avail_w = (wing_gap - 16).max(w as i32) as usize;
    let avail_h = (input_map::DOCKED_VIEWPORT_H - 12).max(h as i32) as usize;
    (avail_w / w).min(avail_h / h).max(1)
}

/// Effective integer upscale after clamping to the active viewport.
fn effective_scale(landscape: bool, scale_cfg: u8, keyboard_visible: bool) -> usize {
    (scale_cfg as usize).clamp(1, max_scale_for(landscape, keyboard_visible))
}

/// Where the emulated panel lands on screen: `(x, y, width, height)` in
/// pixels, centred (or elevated above the docked keyboard when visible),
/// after applying the requested integer upscale.
fn lcd_rect_for(landscape: bool, scale_cfg: u8, keyboard_visible: bool) -> (i32, i32, i32, i32) {
    let (lw, lh) = lcd_dims(landscape);
    let scale = effective_scale(landscape, scale_cfg, keyboard_visible);
    let dw = (lw * scale) as i32;
    let dh = (lh * scale) as i32;
    let ox = (crate::vita::SCREEN_WIDTH as i32 - dw).max(0) / 2;
    let oy = if keyboard_visible {
        (input_map::DOCKED_VIEWPORT_H - dh).max(0) / 2
    } else if dh > 440 {
        // Leave 8px gap between the 4px outer bezel (y = 8..496 at 5x) and
        // `ui::FULLSCREEN_BAR_Y` (504..536) so the bottom bar never overlaps.
        12
    } else {
        (crate::vita::SCREEN_HEIGHT as i32 - dh).max(0) / 2
    };
    (ox, oy, dw, dh)
}

/// Full-screen centred panel rect (keyboard hidden).
#[cfg_attr(not(test), allow(dead_code))]
fn lcd_rect(landscape: bool, scale_cfg: u8) -> (i32, i32, i32, i32) {
    lcd_rect_for(landscape, scale_cfg, false)
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    fn browser(cwd: &str, entries: &[(&str, bool)]) -> FileBrowser {
        FileBrowser {
            cwd: cwd.to_string(),
            entries: entries
                .iter()
                .map(|(name, is_dir)| FileEntry {
                    name: name.to_string(),
                    is_dir: *is_dir,
                    size: 0,
                })
                .collect(),
            }
    }

    #[test]
    fn exiting_a_game_lands_on_that_game_in_the_list() {
        let b = browser(GAMES_DIR, &[("sub", true), ("A.gam", false), ("B.gam", false)]);
        assert_eq!(select_in_browser(&b, &format!("{GAMES_DIR}/B.gam")), 2);
        let b = browser(&format!("{GAMES_DIR}/sub"), &[("A.gam", false), ("B.gam", false)]);
        assert_eq!(select_in_browser(&b, &format!("{GAMES_DIR}/sub/B.gam")), 2, "include parent row");
        assert_eq!(select_in_browser(&b, "elsewhere/A.gam"), 0);
        assert_eq!(select_in_browser(&b, ""), 0);
    }

}

#[cfg(test)]
mod layout_tests {
    use super::{
        blit_lcd, lcd_dims, rgb565_to_argb, Emulator, ScreenFilter, SCREEN_HEIGHT, SCREEN_WIDTH,
    };
    use crate::ui;
    use bbkemu_core::model::MODEL_4980;

    fn rgb(argb: u32) -> (u32, u32, u32) {
        (argb & 0xFF, (argb >> 8) & 0xFF, (argb >> 16) & 0xFF)
    }

    #[test]
    fn rgb565_expands_to_the_exact_panel_colour() {
        // The sage background sampled off a real panel: (120, 140, 104).
        let (r, g, b) = rgb(rgb565_to_argb(0x7C6D));
        assert!((r as i32 - 120).abs() <= 4, "red {r}");
        assert!((g as i32 - 140).abs() <= 4, "green {g}");
        assert!((b as i32 - 104).abs() <= 4, "blue {b}");
    }

    /// A 5x block of one colour must be broken up by the matrix seam, and the
    /// seam has to be darker than the dot itself - otherwise the upscaled
    /// picture is just fat squares again.
    #[test]
    fn upscaled_pixels_keep_a_dot_matrix() {
        let mut lcd = vec![0x7C6Du16; 159 * 96];
        lcd[50 * 159 + 50] = 0x0881;
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut fb, &lcd, true, 5, ScreenFilter::Dots, ui::DECK.panel_backdrop);

        let (ox, oy, _, _) = super::lcd_rect(true, 5);
        let cell_x = ox as usize + 50 * 5;
        let cell_y = oy as usize + 50 * 5;
        let dot = fb[cell_y * SCREEN_WIDTH + cell_x];
        let seam = fb[cell_y * SCREEN_WIDTH + cell_x + 4];
        let (_, dot_g, _) = rgb(dot);
        let (_, seam_g, _) = rgb(seam);
        assert!(dot_g < 40, "dot is not ink: {dot:x}");
        assert!(seam_g > dot_g, "seam {seam:x} is not lighter than the dot {dot:x}");

        // Away from the ink the background is a grid of sage dots with darker
        // seams, not a flat field.
        let bg_dot = fb[(cell_y + 10) * SCREEN_WIDTH + cell_x + 10];
        let bg_seam = fb[(cell_y + 10) * SCREEN_WIDTH + cell_x + 14];
        let (_, a, _) = rgb(bg_dot);
        let (_, b, _) = rgb(bg_seam);
        assert!(b < a, "background seam {b} is not darker than the dot {a}");
    }

    /// The dot-matrix mode draws seams between the cells, so a flat field is
    /// no longer one colour; the plain mode must leave it exactly flat.
    #[test]
    fn sharp_keeps_a_flat_field_flat() {
        let lcd = vec![0x7C6Du16; 159 * 96];
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut fb, &lcd, true, 5, ScreenFilter::Sharp, ui::DECK.panel_backdrop);

        let (ox, oy, dw, dh) = super::lcd_rect(true, 5);
        let want = rgb565_to_argb(0x7C6D);
        let mut mismatched = 0;
        for y in oy as usize..(oy + dh) as usize {
            for x in ox as usize..(ox + dw) as usize {
                if fb[y * SCREEN_WIDTH + x] != want {
                    mismatched += 1;
                }
            }
        }
        assert_eq!(mismatched, 0, "the flat background is not flat any more");
    }

    /// Only the seam mode may mix colours: the plain upscale has to show the
    /// two panel colours and nothing in between.
    #[test]
    fn sharp_shows_only_panel_colours_while_dots_mixes_seams() {
        let mut lcd = vec![0x7C6Du16; 159 * 96];
        for y in 0..96 {
            for x in 0..80 {
                lcd[y * 159 + x] = 0x0881;
            }
        }
        let (ox, oy, _, _) = super::lcd_rect(true, 5);
        let (_, bg_g, _) = rgb(rgb565_to_argb(0x7C6D));
        let (_, ink_g, _) = rgb(rgb565_to_argb(0x0881));
        let row = oy as usize + 10 * 5 + 2;
        let boundary = ox as usize + 80 * 5;

        let mut hard = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut hard, &lcd, true, 5, ScreenFilter::Sharp, ui::DECK.panel_backdrop);
        let mixed = (ox as usize..boundary)
            .chain(boundary..(ox as usize + 159 * 5))
            .filter(|x| {
                let g = rgb(hard[row * SCREEN_WIDTH + x]).1;
                g > ink_g + 4 && g < bg_g - 4
            })
            .count();
        assert_eq!(mixed, 0, "sharp should only ever show the two panel colours");

        let mut dots = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut dots, &lcd, true, 5, ScreenFilter::Dots, ui::DECK.panel_backdrop);
        let seams = (ox as usize..(ox as usize + 159 * 5))
            .filter(|x| {
                let g = rgb(dots[row * SCREEN_WIDTH + x]).1;
                g > ink_g + 4 && g < bg_g - 4
            })
            .count();
        assert!(seams > 0, "the dot mode drew no seam colour at all");
    }

    /// Both remaining modes are plain nearest neighbour, so they must agree on
    /// every pixel that is not a seam.
    #[test]
    fn dots_only_differ_from_sharp_on_the_seams() {
        let mut lcd = vec![0x7C6Du16; 159 * 96];
        for y in 20..60 {
            for x in 20..120 {
                lcd[y * 159 + x] = 0x0881;
            }
        }
        let mut sharp = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        let mut dots = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut sharp, &lcd, true, 5, ScreenFilter::Sharp, ui::DECK.panel_backdrop);
        blit_lcd(&mut dots, &lcd, true, 5, ScreenFilter::Dots, ui::DECK.panel_backdrop);

        let (ox, oy, _, _) = super::lcd_rect(true, 5);
        // Interior of a cell, two pixels away from either seam.
        let px = ox as usize + 40 * 5 + 2;
        let py = oy as usize + 40 * 5 + 2;
        assert_eq!(sharp[py * SCREEN_WIDTH + px], dots[py * SCREEN_WIDTH + px]);
        // The seam column itself must be darker in dot mode.
        let seam_x = ox as usize + 40 * 5 + 4;
        let a = rgb(sharp[py * SCREEN_WIDTH + seam_x]).1;
        let b = rgb(dots[py * SCREEN_WIDTH + seam_x]).1;
        assert!(b < a, "dot seam {b} is not darker than the plain cell {a}");
    }

    #[test]
    fn soft_keeps_flat_fields_clean_and_antialiases_edges() {
        let mut lcd = vec![0x7C6Du16; 159 * 96];
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut fb, &lcd, true, 5, ScreenFilter::Soft, ui::DECK.panel_backdrop);
        let (ox, oy, dw, dh) = super::lcd_rect(true, 5);
        let bg_want = rgb565_to_argb(0x7C6D);
        for y in oy as usize..(oy + dh) as usize {
            for x in ox as usize..(ox + dw) as usize {
                assert_eq!(fb[y * SCREEN_WIDTH + x], bg_want, "soft filter must keep flat bg clean");
            }
        }

        // Light one dot and verify crisp 4x4 interior + blended 5th-pixel boundary.
        lcd[30 * 159 + 30] = 0x0881;
        blit_lcd(&mut fb, &lcd, true, 5, ScreenFilter::Soft, ui::DECK.panel_backdrop);
        let cx = ox as usize + 30 * 5;
        let cy = oy as usize + 30 * 5;
        let fg_want = rgb565_to_argb(0x0881);
        assert_eq!(fb[(cy + 2) * SCREEN_WIDTH + cx + 2], fg_want, "interior stays crisp ink");
        let edge_g = rgb(fb[(cy + 2) * SCREEN_WIDTH + cx + 4]).1;
        let ink_g = rgb(fg_want).1;
        let bg_g = rgb(bg_want).1;
        assert!(edge_g > ink_g + 20 && edge_g < bg_g - 20, "boundary {edge_g} must smoothly blend {ink_g}..{bg_g}");
    }

    /// Host-side timing of the upscale. The Vita runs a 444 MHz Cortex-A9, so
    /// treat these numbers as a lower bound: what matters is whether the
    /// slowest mode still fits a 16.6 ms frame.
    ///   cargo test -p bbkemu-vita --release bench_blit_filters -- --ignored --nocapture
    #[test]
    #[ignore = "timing run; prints numbers"]
    fn bench_blit_filters() {
        // A real game frame if BBKEMU_GAME/BBKEMU_FIRMWARE are set (the honest
        // number), otherwise the worst case: every cell is on a boundary.
        let mut lcd = vec![0x7C6Du16; 159 * 96];
        let real = std::env::var("BBKEMU_GAME").ok().zip(std::env::var("BBKEMU_FIRMWARE").ok());
        match real {
            Some((game, fw)) => {
                let mut emu = Emulator::new(&MODEL_4980);
                emu.set_fast_step(true);
                if let Ok(rom) = std::fs::read(format!("{fw}/8.BIN")) {
                    emu.cpu.memory_mut().load_rom_8(&rom);
                }
                if let Ok(rom) = std::fs::read(format!("{fw}/E.BIN")) {
                    emu.cpu.memory_mut().load_rom_e(&rom);
                }
                emu.load_gam(&std::fs::read(&game).unwrap()).unwrap();
                for _ in 0..600 {
                    emu.run_frame();
                }
                emu.render_lcd_with_orientation(&mut lcd, 0);
                println!("using {game}");
            }
            None => {
                for y in 0..96 {
                    for x in 0..159 {
                        if (x / 3 + y / 3) % 2 == 0 {
                            lcd[y * 159 + x] = 0x0881;
                        }
                    }
                }
                println!("worst case: checkerboard");
            }
        }
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        for filter in [ScreenFilter::Soft, ScreenFilter::Sharp, ScreenFilter::Dots] {
            let mut best = f64::MAX;
            for _ in 0..5 {
                blit_lcd(&mut fb, &lcd, true, 5, filter, ui::DECK.panel_backdrop);
                let start = std::time::Instant::now();
                for _ in 0..50 {
                    blit_lcd(&mut fb, &lcd, true, 5, filter, ui::DECK.panel_backdrop);
                }
                best = best.min(start.elapsed().as_secs_f64() * 20.0);
            }
            println!("{:?}: {:.2} ms/frame", filter, best);
        }
    }

    #[test]
    fn landscape_uses_native_panel() {
        assert_eq!(lcd_dims(true), (159, 96));
    }

    #[test]
    fn portrait_uses_rotated_strip() {
        assert_eq!(lcd_dims(false), (96, 159));
    }

    #[test]
    fn core_orientation_matches_the_blit_dims() {
        for landscape in [true, false] {
            let orientation = super::core_orientation(landscape);
            let (w, h) = lcd_dims(landscape);
            assert_eq!((orientation.width(), orientation.height()), (w, h),
                "landscape={landscape}: core orientation and blit dims disagree");
        }
    }

    #[test]
    fn max_scale_keeps_the_picture_inside_the_screen() {
        for landscape in [true, false] {
            let (w, h) = lcd_dims(landscape);
            let s = super::max_scale(landscape);
            assert!(s >= 1, "scale must be at least 1");
            assert!(w * s <= crate::vita::SCREEN_WIDTH, "width overflows at {s}x");
            assert!(h * s <= crate::vita::SCREEN_HEIGHT, "height overflows at {s}x");
        }
    }

    #[test]
    fn landscape_allows_a_larger_scale_than_portrait() {
        assert!(super::max_scale(true) > super::max_scale(false));
    }
}

/// Blit the emulated 159x96 LCD into the 960x544 display buffer.
///
/// Split out of `render()` so it can be exercised (and previewed) on the
/// host without any Vita hardware. `Orientation` note: the core's `Portrait`
/// output is the native 159x96 panel (identity) and its `Landscape` rotates
/// that into a 96x159 tall strip; a handheld held sideways wants the native
/// panel, so `landscape == true` keeps 159x96.
pub fn blit_lcd(
    fb: &mut [u32],
    lcd: &[u16],
    landscape: bool,
    scale_cfg: u8,
    filter: ScreenFilter,
    backdrop: u32,
) {
    // Convenience path for tests and previews: allocate the scratch here.
    let mut scratch = BlitScratch::default();
    blit_lcd_into(fb, lcd, landscape, scale_cfg, filter, backdrop, &mut scratch);
}

/// Reusable buffers for one upscale. Hoisted out of the blit so the frame loop
/// does not allocate 9 KiB on every frame (and so the compiler can keep the
/// scratch rows in registers/L1 instead of re-zeroing them).
pub struct BlitScratch {
    /// Converted source row, plus the rows above and beneath it.
    above: [u32; 160],
    src: [u32; 160],
    below: [u32; 160],
    /// Expanded horizontal row plus top/bottom blended sub-pixel rows.
    top_row: [u32; 960],
    row: [u32; 960],
    seam_row: [u32; 960],
}

impl Default for BlitScratch {
    fn default() -> Self {
        Self {
            above: [0; 160],
            src: [0; 160],
            below: [0; 160],
            top_row: [0; 960],
            row: [0; 960],
            seam_row: [0; 960],
        }
    }
}

pub fn blit_lcd_into(
    fb: &mut [u32],
    lcd: &[u16],
    landscape: bool,
    scale_cfg: u8,
    filter: ScreenFilter,
    backdrop: u32,
    scratch: &mut BlitScratch,
) {
    blit_lcd_into_for(fb, lcd, landscape, scale_cfg, false, filter, backdrop, scratch);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlitEdge {
    Plain,
    Soft,
    Dots,
}

#[inline]
fn blit_edge_for(filter: ScreenFilter, scale: usize) -> BlitEdge {
    match filter {
        ScreenFilter::Sharp => BlitEdge::Plain,
        ScreenFilter::Soft if scale >= 2 => BlitEdge::Soft,
        ScreenFilter::Dots if scale >= 3 => BlitEdge::Dots,
        _ => BlitEdge::Plain,
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_lcd_into_for(
    fb: &mut [u32],
    lcd: &[u16],
    landscape: bool,
    scale_cfg: u8,
    keyboard_visible: bool,
    filter: ScreenFilter,
    backdrop: u32,
    scratch: &mut BlitScratch,
) {
    let (lw, lh) = lcd_dims(landscape);
    let (ox, oy, _dw, _dh) = lcd_rect_for(landscape, scale_cfg, keyboard_visible);
    let scale = effective_scale(landscape, scale_cfg, keyboard_visible);
    let ox = ox as usize;
    let oy = oy as usize;

    fill_backdrop(fb, ox, oy, lw * scale, lh * scale, backdrop);
    blit_blocks_dirty(
        fb,
        lcd,
        lw,
        lh,
        ox,
        oy,
        scale,
        blit_edge_for(filter, scale),
        None,
        scratch,
    );
}

/// Clear only the housing around the panel.
///
/// Filling the whole 960x544 buffer would touch 2 MB every frame for the sake
/// of a 141k-pixel border; the picture itself repaints its own rectangle.
/// The colour is the active skin's panel backdrop.
fn fill_backdrop(fb: &mut [u32], ox: usize, oy: usize, dw: usize, dh: usize, backdrop: u32) {
    let w = SCREEN_WIDTH;
    let h = SCREEN_HEIGHT;
    let oy = oy.min(h);
    let oy_end = (oy + dh).min(h);
    fb[..oy * w].fill(backdrop);
    fb[oy_end * w..].fill(backdrop);
    for y in oy..oy_end {
        let row = y * w;
        let left_end = (row + ox).min(row + w);
        fb[row..left_end].fill(backdrop);
        let right_start = (row + ox + dw).min(row + w).max(left_end);
        fb[right_start..row + w].fill(backdrop);
    }
}

/// Nearest-neighbour upscale for either all LCD rows (`dirty == None`) or only
/// the changed subset (`dirty == Some(&flags)`).
///
/// Every dirty source row is expanded once into `scratch.row` and stamped into
/// `scale` destination rows with a single `copy_from_slice` per row. `Sharp`
/// skips converting `scratch.below` altogether; `Dots` uses exact division-free
/// channel averaging and 1-instruction half-brightness darkening.
#[allow(clippy::too_many_arguments)]
fn blit_blocks_dirty(
    fb: &mut [u32],
    lcd: &[u16],
    lw: usize,
    lh: usize,
    ox: usize,
    oy: usize,
    scale: usize,
    edge: BlitEdge,
    dirty: Option<&[bool]>,
    scratch: &mut BlitScratch,
) {
    let lw = lw.min(scratch.src.len());
    let row_len = (lw * scale).min(SCREEN_WIDTH);

    for y in 0..lh {
        if let Some(mask) = dirty {
            if !mask[y] {
                continue;
            }
        }
        let src_row = &lcd[y * lw..y * lw + lw];
        if edge == BlitEdge::Plain {
            let row = &mut scratch.row[..row_len];
            match scale {
                3 => {
                    for (x, &px) in src_row.iter().enumerate() {
                        let body = rgb565_to_argb(px);
                        let base = x * 3;
                        row[base] = body;
                        row[base + 1] = body;
                        row[base + 2] = body;
                    }
                }
                4 => {
                    for (x, &px) in src_row.iter().enumerate() {
                        let body = rgb565_to_argb(px);
                        let base = x * 4;
                        row[base] = body;
                        row[base + 1] = body;
                        row[base + 2] = body;
                        row[base + 3] = body;
                    }
                }
                5 => {
                    for (x, &px) in src_row.iter().enumerate() {
                        let body = rgb565_to_argb(px);
                        let base = x * 5;
                        row[base] = body;
                        row[base + 1] = body;
                        row[base + 2] = body;
                        row[base + 3] = body;
                        row[base + 4] = body;
                    }
                }
                _ => {
                    for (x, &px) in src_row.iter().enumerate() {
                        let body = rgb565_to_argb(px);
                        let base = x * scale;
                        row[base..base + scale].fill(body);
                    }
                }
            }
            for sy in 0..scale {
                let top = (oy + y * scale + sy) * SCREEN_WIDTH + ox;
                if top + row_len > fb.len() {
                    break;
                }
                fb[top..top + row_len].copy_from_slice(row);
            }
            continue;
        }

        for (dst, px) in scratch.src[..lw].iter_mut().zip(src_row) {
            *dst = rgb565_to_argb(*px);
        }
        if y + 1 < lh {
            let next = &lcd[(y + 1) * lw..(y + 1) * lw + lw];
            for (dst, px) in scratch.below[..lw].iter_mut().zip(next) {
                *dst = rgb565_to_argb(*px);
            }
        } else {
            scratch.below[..lw].copy_from_slice(&scratch.src[..lw]);
        }

        // Expand the cell row according to `edge`:
        // - `Soft` (`scale >= 3`): symmetric centered sub-pixel anti-aliasing
        //   (`25% prev, 100% core..., 25% next` horizontally & vertically),
        //   producing a smooth 2-px `0% -> 25% -> 75% -> 100%` bevel across
        //   every horizontal, vertical, and diagonal stroke with zero phase shift.
        // - `Soft` (`scale == 2`): 1-px `avg2` boundary blend.
        // - `Dots`: refined 75%-luminance FSTN liquid-crystal segment seams.
        if edge == BlitEdge::Soft && scale >= 3 {
            if y > 0 {
                let prev = &lcd[(y - 1) * lw..(y - 1) * lw + lw];
                for (dst, px) in scratch.above[..lw].iter_mut().zip(prev) {
                    *dst = rgb565_to_argb(*px);
                }
            } else {
                scratch.above[..lw].copy_from_slice(&scratch.src[..lw]);
            }
            for x in 0..lw {
                let body = scratch.src[x];
                let left = if x > 0 { scratch.src[x - 1] } else { body };
                let right = if x + 1 < lw { scratch.src[x + 1] } else { body };
                let base = x * scale;
                let end = base + scale;
                let row_l = blend_3_1(body, left);
                let row_r = blend_3_1(body, right);
                scratch.row[base] = row_l;
                scratch.row[base + 1..end - 1].fill(body);
                scratch.row[end - 1] = row_r;

                let up = scratch.above[x];
                let up_l = if x > 0 { scratch.above[x - 1] } else { up };
                let up_r = if x + 1 < lw { scratch.above[x + 1] } else { up };
                scratch.top_row[base] = blend_3_1(row_l, blend_3_1(up, up_l));
                scratch.top_row[base + 1..end - 1].fill(blend_3_1(body, up));
                scratch.top_row[end - 1] = blend_3_1(row_r, blend_3_1(up, up_r));

                let dn = scratch.below[x];
                let dn_l = if x > 0 { scratch.below[x - 1] } else { dn };
                let dn_r = if x + 1 < lw { scratch.below[x + 1] } else { dn };
                scratch.seam_row[base] = blend_3_1(row_l, blend_3_1(dn, dn_l));
                scratch.seam_row[base + 1..end - 1].fill(blend_3_1(body, dn));
                scratch.seam_row[end - 1] = blend_3_1(row_r, blend_3_1(dn, dn_r));
            }
            let top_blend = y > 0;
            let bot_blend = y + 1 < lh;
            for sy in 0..scale {
                let top = (oy + y * scale + sy) * SCREEN_WIDTH + ox;
                if top + row_len > fb.len() {
                    break;
                }
                let src = if top_blend && sy == 0 {
                    &scratch.top_row[..row_len]
                } else if bot_blend && sy == scale - 1 {
                    &scratch.seam_row[..row_len]
                } else {
                    &scratch.row[..row_len]
                };
                fb[top..top + row_len].copy_from_slice(src);
            }
            continue;
        }

        match edge {
            BlitEdge::Soft => {
                for x in 0..lw {
                    let body = scratch.src[x];
                    let base = x * scale;
                    let end = base + scale;
                    let right = if x + 1 < lw { scratch.src[x + 1] } else { body };
                    let below = scratch.below[x];
                    let diag = if x + 1 < lw { scratch.below[x + 1] } else { below };
                    scratch.row[base..end - 1].fill(body);
                    let h_blend = avg2(body, right);
                    scratch.row[end - 1] = h_blend;
                    let v_blend = avg2(body, below);
                    scratch.seam_row[base..end - 1].fill(v_blend);
                    scratch.seam_row[end - 1] = avg2(h_blend, avg2(below, diag));
                }
            }
            _ => {
                for x in 0..lw {
                    let body = scratch.src[x];
                    let base = x * scale;
                    let end = base + scale;
                    scratch.row[base..end].fill(body);
                    let right = if x + 1 < lw { scratch.src[x + 1] } else { body };
                    let cell_seam = soft_dot_seam(avg3(body, right, scratch.below[x]));
                    scratch.row[end - 1] = cell_seam;
                    scratch.seam_row[base..end].fill(cell_seam);
                }
            }
        }
        // A cell's bottom edge picks up the seam ink; the last cell row keeps
        // the plain blocks (there is nothing below it to blend with).
        let bottom_row = y + 1 < lh;
        for sy in 0..scale {
            let top = (oy + y * scale + sy) * SCREEN_WIDTH + ox;
            if top + row_len > fb.len() {
                break;
            }
            let src = if bottom_row && sy == scale - 1 {
                &scratch.seam_row[..row_len]
            } else {
                &scratch.row[..row_len]
            };
            fb[top..top + row_len].copy_from_slice(src);
        }
    }
}

/// Unpack RGB565 into the packed A8B8G8R8 word the display wants, expanding
/// each channel by bit replication so the panel colours survive exactly.
#[inline(always)]
fn rgb565_to_argb(px: u16) -> u32 {
    let r = ((px >> 11) & 0x1F) as u32;
    let g = ((px >> 5) & 0x3F) as u32;
    let b = (px & 0x1F) as u32;
    let r8 = (r << 3) | (r >> 2);
    let g8 = (g << 2) | (g >> 4);
    let b8 = (b << 3) | (b >> 2);
    0xFF00_0000 | (b8 << 16) | (g8 << 8) | r8
}

/// Average three packed colours channel-wise without hardware division
/// (`(s * 43691) >> 17 == s / 3` exactly for every `s in 0..=765`).
#[inline(always)]
fn avg3(a: u32, b: u32, c: u32) -> u32 {
    let ch = |x: u32, y: u32, z: u32| (((x & 0xFF) + (y & 0xFF) + (z & 0xFF)) * 43_691) >> 17;
    let r = ch(a, b, c);
    let g = ch(a >> 8, b >> 8, c >> 8);
    let bl = ch(a >> 16, b >> 16, c >> 16);
    0xFF00_0000 | (bl << 16) | (g << 8) | r
}

/// Exact channel-wise average of two packed ABGR colours (`avg2(c, c) == c`).
#[inline(always)]
fn avg2(a: u32, b: u32) -> u32 {
    0xFF00_0000
        | (((a & 0x00FE_FEFE) >> 1) + ((b & 0x00FE_FEFE) >> 1) + (a & b & 0x0001_0101))
}

/// 75% `a` + 25% `b` channel-wise (`blend_3_1(c, c) == c` exact).
#[inline(always)]
fn blend_3_1(a: u32, b: u32) -> u32 {
    avg2(a, avg2(a, b))
}

/// Subtle 75%-luminance FSTN dot-matrix seam (`c - (c >> 2)` per RGB channel).
#[inline(always)]
fn soft_dot_seam(p: u32) -> u32 {
    p - ((p & 0x00FC_FCFC) >> 2)
}

/// Halve every RGB channel while keeping full alpha (bit-exact `shade(p, 4, 8)`).
#[cfg_attr(not(test), allow(dead_code))]
#[inline(always)]
fn half_rgb(p: u32) -> u32 {
    0xFF00_0000 | ((p & 0x00FE_FEFE) >> 1)
}
#[cfg(test)]
mod preview_tests {
    /// BBKEMU_SKIN=deck|paper|pocket|aurora selects the preview's palette.
    fn preview_skin() -> crate::ui::SkinPalette {
        let name = std::env::var("BBKEMU_SKIN").unwrap_or_default();
        let skin = match name.trim().to_ascii_lowercase().as_str() {
            "deck" => crate::config::Skin::Deck,
            "paper" => crate::config::Skin::Paper,
            "pocket" | "lcd" => crate::config::Skin::Pocket,
            "aurora" => crate::config::Skin::Aurora,
            _ => Config::default().skin,
        };
        skin.palette()
    }


    use super::*;
    use crate::input_map::touch_keyboard;
    use bbkemu_core::model::MODEL_4980;
    use crate::ui::{InfoPanel, MenuEntry, Ui};

    /// Which upscale the previews should use; `BBKEMU_FILTER` picks a mode,
    /// default is what a fresh install runs.
    fn preview_filter() -> ScreenFilter {
        match std::env::var("BBKEMU_FILTER").ok().as_deref() {
            Some("sharp") => ScreenFilter::Sharp,
            Some("dots") => ScreenFilter::Dots,
            Some("soft") => ScreenFilter::Soft,
            _ => ScreenFilter::default(),
        }
    }

    /// Writes the framebuffer as a binary PPM; `script/preview-to-png.sh` (or
    /// PIL on the host) turns it into a PNG for inspection.
    fn write_ppm(path: &str, fb: &[u32]) {
        let mut out = Vec::new();
        out.extend_from_slice(format!("P6\n{} {}\n255\n", SCREEN_WIDTH, SCREEN_HEIGHT).as_bytes());
        for px in fb {
            out.push((*px & 0xFF) as u8);
            out.push(((*px >> 8) & 0xFF) as u8);
            out.push(((*px >> 16) & 0xFF) as u8);
        }
        std::fs::write(path, out).unwrap();
        println!("wrote {path}");
    }

    /// Composes the real home screen (two panes over the opaque menu backdrop)
    /// so the layout can be inspected without a Vita. Run with:
    ///   BBKEMU_PREVIEW=/tmp/menu.ppm BBKEMU_GAMES=.../games \
    ///       cargo test -p bbkemu-vita --release preview_menu_screen -- --ignored --nocapture
    #[test]
    #[ignore = "writes a preview image; needs BBKEMU_PREVIEW"]
    fn preview_menu_screen() {
        let Ok(path) = std::env::var("BBKEMU_PREVIEW") else {
            return;
        };

        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        let mut ui = Ui::new(&touch_keyboard());
        ui.skin = preview_skin();
        ui::fill_rect(&mut fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, ui.skin.menu_bg);

        let games = sample_games();
        // BBKEMU_BADGES="1,4" paints the save badge on those rows so the
        // preview shows both states.
        let badges: Vec<usize> = std::env::var("BBKEMU_BADGES")
            .ok()
            .map(|s| s.split(',').filter_map(|n| n.trim().parse().ok()).collect())
            .unwrap_or_else(|| vec![1, 4]);
        let running_row: Option<usize> = std::env::var("BBKEMU_RUNNING")
            .ok()
            .and_then(|n| n.trim().parse::<usize>().ok());
        let items: Vec<MenuEntry> = games
            .iter()
            .enumerate()
            .map(|(i, (name, size))| {
                let mut entry = MenuEntry::with_value(name, &ui_text::file_size(*size))
                    .with_running(running_row == Some(i));
                if badges.contains(&i) {
                    entry.saved = true;
                }
                entry
            })
            .collect();
        let selected = std::env::var("BBKEMU_SEL")
            .ok()
            .and_then(|n| n.trim().parse::<usize>().ok())
            .unwrap_or(3)
            .min(items.len().saturating_sub(1));
        let (title, size) = games.get(selected).cloned().unwrap_or_default();
        let save_root = std::env::var("BBKEMU_SAVES")
            .ok()
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var("BBKEMU_GAMES").ok().map(std::path::PathBuf::from))
            .unwrap_or_else(|| std::path::PathBuf::from(GAMES_DIR));
        let mut layout = persistence::save_slots(
            &save_root,
            &format!("{GAMES_DIR}/{title}"),
            "a4980",
        );
        if let Ok(occ) = std::env::var("BBKEMU_SLOT_OCC") {
            let flags: Vec<bool> = occ.split(',').map(|s| s.trim() == "1").collect();
            if flags.len() >= 4 {
                layout.auto = flags[0];
                layout.manual = [flags[1], flags[2], flags[3]];
            }
        }
        if let Ok(sr) = std::env::var("BBKEMU_SRAM") {
            layout.battery = sr.trim() == "1";
        }
        let sel_running = running_row == Some(selected);
        let resume_banner = running_row
            .and_then(|r| games.get(r))
            .map(|(n, _)| ui_text::resume_game_label(&game_clean_stem(n)));
        let info = InfoPanel {
            title: title.clone(),
            fields: vec![
                (ui_text::CARD_RAW_FILE.to_string(), title),
                (ui_text::CARD_FILE_SIZE.to_string(), ui_text::file_size(size)),
                (ui_text::CARD_DISPLAY_PRESET.to_string(), "3倍 · 灰滤镜".to_string()),
                (ui_text::CARD_FIRMWARE_DIR.to_string(), "firmware/a4980".to_string()),
                (
                    ui_text::FIELD_SAVE.to_string(),
                    ui_text::save_slots_label(layout.auto, layout.manual, layout.battery),
                ),
            ],
            primary: if sel_running {
                ui_text::BTN_CONTINUE.to_string()
            } else {
                ui_text::BTN_START.to_string()
            },
            empty: None,
            model_tag: "GAM · A4980".to_string(),
            running: sel_running,
            subtitle: if sel_running {
                ui_text::NOTE_RUNNING.to_string()
            } else {
                ui_text::NOTE_READY.to_string()
            },
            slot_occupied: Some([
                layout.auto,
                layout.manual[0],
                layout.manual[1],
                layout.manual[2],
            ]),
            sram_present: layout.battery,
            resume_banner,
            can_open_saves: true,
        };

        ui.draw_home(&mut fb, ui_text::HOME_TITLE, &items, selected, &info, &ui_text::menu_hint(60.0));
        write_ppm(&path, &fb);
    }

    /// Game names used by the previews: the real bundled list when
    /// `BBKEMU_GAMES` points at it, otherwise a representative sample with
    /// plausible cartridge sizes.
    fn sample_games() -> Vec<(String, u64)> {
        if let Ok(dir) = std::env::var("BBKEMU_GAMES") {
            let mut names: Vec<(String, u64)> = std::fs::read_dir(&dir)
                .map(|entries| {
                    entries
                        .filter_map(|e| e.ok())
                        .map(|e| {
                            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                            (e.file_name().to_string_lossy().into_owned(), size)
                        })
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            if !names.is_empty() {
                return names;
            }
        }
        [
            "DIYtheGAME.gam",
            "Eros\u{65b9}\u{5757}.gam",
            "\u{4e00}\u{4e2d}\u{4f20}\u{5947}.gam",
            "\u{642c}\u{8fd0}\u{5de5}.gam",
            "\u{6bd4}\u{5927}\u{5c0f}.gam",
            "\u{6b65}\u{6b65}\u{9ad8}\u{7f51}\u{53cb}\u{4ff1}\u{4e50}\u{90e8}.gam",
            "\u{8d64}\u{58c1}\u{4e4b}\u{6218}\u{4e71}\u{4e16}\u{67ad}\u{96c4}.gam",
            "\u{5ba0}\u{7269}\u{7cbe}\u{7075}.gam",
            "\u{5927}\u{8bdd}\u{4e09}\u{56fd}.gam",
        ]
        .iter()
        .map(|s| (s.to_string(), 312_000))
        .collect()
    }

    /// Settings panel preview (layout check for the new page).
    #[test]
    #[ignore = "writes a preview image; needs BBKEMU_PREVIEW"]
    fn preview_settings_screen() {
        let Ok(path) = std::env::var("BBKEMU_PREVIEW") else {
            return;
        };
        // Keep the preview self-consistent: BBKEMU_SKIN=paper should show
        // 「皮肤 / 纸面」 in the settings row, not the default skin's name.
        let mut cfg = Config::default();
        if let Some(skin) =
            std::env::var("BBKEMU_SKIN").ok().and_then(|n| crate::config::Skin::parse(n.trim()))
        {
            cfg.skin = skin;
        }
        let rows = settings_rows(&cfg, true);
        let selected: usize = std::env::var("BBKEMU_SEL")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2);
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        let mut ui = Ui::new(&touch_keyboard());
        ui.skin = preview_skin();
        ui::fill_rect(&mut fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, ui.skin.menu_bg);
        let settings_title = format!("{} · {}", ui_text::SETTINGS_TITLE, BUILD_TAG);
        ui.draw_settings(
            &mut fb,
            &settings_title,
            &rows,
            selected,
            ui_text::settings_hint(),
        );
        write_ppm(&path, &fb);
    }

    /// Save page preview: three slots with mixed states, so the row labels,
    /// the size column and the detail column can be inspected in one image.
    #[test]
    #[ignore = "writes a preview image; needs BBKEMU_PREVIEW"]
    fn preview_save_screen() {
        let Ok(path) = std::env::var("BBKEMU_PREVIEW") else {
            return;
        };
        // BBKEMU_SLOTS lets a preview show an empty / occupied mix, e.g.
        // "2130132,,2130118" (blank field = empty slot).
        let mut slots = [Some(2_130_132u64), None, Some(2_130_118)];
        if let Ok(spec) = std::env::var("BBKEMU_SLOTS") {
            for (slot, field) in slots.iter_mut().zip(spec.split(',')) {
                *slot = field.trim().parse().ok().filter(|n| *n > 0);
            }
        }
        // BBKEMU_CAN_SAVE=0 previews the page opened from the list, where the
        // highlighted game is not the running machine.
        let can_save = std::env::var("BBKEMU_CAN_SAVE").ok().as_deref() != Some("0");
        let cards = save_cards(can_save, false, Some(2_130_140), slots);
        let selected: usize = std::env::var("BBKEMU_SEL")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        let mut ui = Ui::new(&touch_keyboard());
        ui.skin = preview_skin();
        let mut lcd = vec![0x7C6Du16; 159 * 96];
        for y in 16..80 {
            for x in 20..139 {
                if (x == 20 || x == 138 || y == 16 || y == 79) || ((x + y) % 11 == 0) {
                    lcd[y * 159 + x] = 0x0881;
                }
            }
        }
        let mut game_name = "魔塔.gam".to_string();
        if let (Ok(game_path), Ok(fw_dir)) = (
            std::env::var("BBKEMU_GAME"),
            std::env::var("BBKEMU_FIRMWARE"),
        ) {
            game_name = game_basename(&game_path);
            if let Ok(data) = std::fs::read(&game_path) {
                let mut emu = Emulator::new_boxed(&MODEL_4980);
                emu.set_fast_step(true);
                emu.set_lcd_orientation(core_orientation(true));
                emu.set_lcd_theme(bbkemu_core::lcd::LcdTheme::GREY);
                if let Ok(rom) = std::fs::read(format!("{fw_dir}/8.BIN")) {
                    emu.cpu.memory_mut().load_rom_8(&rom);
                }
                if let Ok(rom) = std::fs::read(format!("{fw_dir}/E.BIN")) {
                    emu.cpu.memory_mut().load_rom_e(&rom);
                }
                if emu.load_gam(&data).is_ok() {
                    let frames: u64 = std::env::var("BBKEMU_FRAMES")
                        .ok()
                        .and_then(|f| f.parse().ok())
                        .unwrap_or(240);
                    for f in 0..frames {
                        if f == 60 || f == 140 {
                            emu.key_down(BbkKey::Enter);
                        }
                        if f == 64 || f == 144 {
                            emu.key_up();
                        }
                        emu.run_frame();
                    }
                    emu.render_lcd_with_orientation(&mut lcd, 0);
                }
            }
        }
        ui::fill_rect(&mut fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, ui.skin.menu_bg);
        ui.draw_saves(
            &mut fb,
            &save_page_title(&format!("{GAMES_DIR}/{game_name}")),
            "A4980 · 独立快照",
            &cards,
            selected,
            can_save,
            true,
            Some(lcd.as_slice()),
            can_save,
        );
        write_ppm(&path, &fb);
    }

    /// Soft keyboard preview: renders the docked BBK 4988 keyboard around
    /// the elevated game LCD (optionally running a real `.gam` when
    /// `BBKEMU_GAME` and `BBKEMU_FIRMWARE` are set, with `BBKEMU_SKIN` =
    /// `deck|paper|pocket|aurora`).
    #[test]
    #[ignore = "writes a preview image; needs BBKEMU_PREVIEW"]
    fn preview_keyboard_screen() {
        let Ok(path) = std::env::var("BBKEMU_PREVIEW") else {
            return;
        };
        let skin = match std::env::var("BBKEMU_SKIN").ok().as_deref() {
            Some("paper") => ui::PAPER,
            Some("pocket") => ui::POCKET,
            Some("aurora") => ui::AURORA,
            _ => ui::DECK,
        };
        let mut fb = vec![skin.panel_backdrop; SCREEN_WIDTH * SCREEN_HEIGHT];
        let mut ui = Ui::new(&touch_keyboard());
        ui.skin = skin;
        ui.active_game_title = std::env::var("BBKEMU_GAME")
            .ok()
            .map(|p| game_basename(&p))
            .unwrap_or_else(|| "魔塔.gam".to_string());
        ui.fps_hint = 60;
        if let Ok(pressed) = std::env::var("BBKEMU_PRESSED") {
            match pressed.as_str() {
                "enter" => ui.mark_pressed(BbkKey::Enter, true),
                "right" => ui.mark_pressed(BbkKey::Right, true),
                "a" => ui.mark_pressed(BbkKey::A, true),
                _ => {}
            }
        }
        let mut lcd = vec![0x7C6Du16; 159 * 96];
        if let (Ok(game_path), Ok(fw_dir)) = (
            std::env::var("BBKEMU_GAME"),
            std::env::var("BBKEMU_FIRMWARE"),
        ) {
            if let Ok(data) = std::fs::read(&game_path) {
                let mut emu = Emulator::new_boxed(&MODEL_4980);
                emu.set_fast_step(true);
                emu.set_lcd_orientation(core_orientation(true));
                let lcd_theme = match std::env::var("BBKEMU_THEME").ok().as_deref() {
                    Some("grey") => bbkemu_core::lcd::LcdTheme::GREY,
                    Some("blue") => bbkemu_core::lcd::LcdTheme::BLUE,
                    Some("yellow") => bbkemu_core::lcd::LcdTheme::YELLOW,
                    _ => bbkemu_core::lcd::LcdTheme::GREEN,
                };
                emu.set_lcd_theme(lcd_theme);
                if let Ok(rom) = std::fs::read(format!("{fw_dir}/8.BIN")) {
                    emu.cpu.memory_mut().load_rom_8(&rom);
                }
                if let Ok(rom) = std::fs::read(format!("{fw_dir}/E.BIN")) {
                    emu.cpu.memory_mut().load_rom_e(&rom);
                }
                if emu.load_gam(&data).is_ok() {
                    let frames: u64 = std::env::var("BBKEMU_FRAMES")
                        .ok()
                        .and_then(|f| f.parse().ok())
                        .unwrap_or(240);
                    for f in 0..frames {
                        if f == 60 || f == 140 {
                            emu.key_down(BbkKey::Enter);
                        }
                        if f == 64 || f == 144 {
                            emu.key_up();
                        }
                        emu.run_frame();
                    }
                    emu.render_lcd_with_orientation(&mut lcd, 0);
                }
            }
        }
        let mut scratch = BlitScratch::default();
        blit_lcd_into_for(&mut fb, &lcd, true, 5, true, ScreenFilter::Sharp, skin.panel_backdrop, &mut scratch);
        let (bx, by, bw, bh) = lcd_rect_for(true, 5, true);
        ui.draw_bezel(&mut fb, bx, by, bw, bh);
        ui.draw_keyboard(&mut fb);
        write_ppm(&path, &fb);
    }

    /// Composes what the emulator path actually shows after a game is loaded:
    /// the core renders in the orientation `load_game` installs, `blit_lcd`
    /// places it on the panel and the bezel frames it. Guards the regression
    /// where `load_game` used the unswapped orientation map and every game
    /// screen came out as streaks.
    ///   BBKEMU_PREVIEW=/tmp/game.ppm BBKEMU_GAME=...gam \
    ///   BBKEMU_FIRMWARE=.../roms/4980 cargo test -p bbkemu-vita --release \
    ///       preview_game_screen -- --ignored --nocapture
    #[test]
    #[ignore = "writes a preview image; needs BBKEMU_PREVIEW and BBKEMU_GAME"]
    fn preview_game_screen() {
        let (Ok(out_path), Ok(game_path), Ok(fw_dir)) = (
            std::env::var("BBKEMU_PREVIEW"),
            std::env::var("BBKEMU_GAME"),
            std::env::var("BBKEMU_FIRMWARE"),
        ) else {
            return;
        };
        let data = std::fs::read(&game_path).unwrap();

        let mut emu = Emulator::new(&MODEL_4980);
        emu.set_fast_step(true);
        emu.set_lcd_orientation(core_orientation(true));
        let theme = match std::env::var("BBKEMU_THEME").ok().as_deref() {
            Some("green") => bbkemu_core::lcd::LcdTheme::GREEN,
            Some("blue") => bbkemu_core::lcd::LcdTheme::BLUE,
            Some("yellow") => bbkemu_core::lcd::LcdTheme::YELLOW,
            _ => bbkemu_core::lcd::LcdTheme::GREY,
        };
        emu.set_lcd_theme(theme);
        if let Ok(rom) = std::fs::read(format!("{fw_dir}/8.BIN")) {
            emu.cpu.memory_mut().load_rom_8(&rom);
        }
        if let Ok(rom) = std::fs::read(format!("{fw_dir}/E.BIN")) {
            emu.cpu.memory_mut().load_rom_e(&rom);
        }
        emu.load_gam(&data).unwrap();
        let frames: u64 = std::env::var("BBKEMU_FRAMES")
            .ok()
            .and_then(|f| f.parse().ok())
            .unwrap_or(300);
        for f in 0..frames {
            if f == 60 || f == 140 {
                emu.key_down(BbkKey::Enter);
            }
            if f == 64 || f == 144 {
                emu.key_up();
            }
            emu.run_frame();
        }

        // Same upscale the frontend uses by default, so the preview shows the
        // picture at the size a player actually sees.
        let scale = std::env::var("BBKEMU_SCALE")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5u8);
        let mut lcd = vec![0u16; 159 * 96];
        emu.render_lcd_with_orientation(&mut lcd, 0);
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        let skin = preview_skin();
        blit_lcd(&mut fb, &lcd, true, scale, preview_filter(), skin.panel_backdrop);
        let (bx, by, bw, bh) = lcd_rect(true, scale);
        let mut ui = Ui::new(&touch_keyboard());
        ui.skin = skin;
        ui.draw_bezel(&mut fb, bx, by, bw, bh);
        if std::env::var("BBKEMU_HINT_BAR").ok().as_deref() == Some("1") {
            ui.draw_fullscreen_bar(&mut fb);
        }
        write_ppm(&out_path, &fb);
    }

    /// Ghosting preview: the same frame faded for a few frames after a full
    /// black refresh, so the trail can be inspected for banding. Writes the
    /// raw panel at 1x.
    ///   BBKEMU_PREVIEW=/tmp/ghost.ppm cargo test -p bbkemu-vita --release \
    ///       preview_ghosting -- --ignored --nocapture
    #[test]
    #[ignore = "writes a preview image; needs BBKEMU_PREVIEW"]
    fn preview_ghosting() {
        let Ok(path) = std::env::var("BBKEMU_PREVIEW") else {
            return;
        };
        let mut lcd = bbkemu_core::lcd::Lcd::new();
        let mut theme = bbkemu_core::lcd::LcdTheme::GREEN;
        theme.ghosting = ui_text::ghost_frames(3);
        let mut buf = vec![0u16; 159 * 96];
        let mut pixels;

        // A three-column bar sweeps across the panel one column per frame; the
        // still is taken mid-sweep, so what lands in the picture is the trail
        // the bar leaves behind.
        for step in 0..260 {
            pixels = [false; 159 * 96];
            let head = (step as i32 % 200) - 20;
            for y in 0..96 {
                for dx in 0..3 {
                    let x = head + dx;
                    if x >= 0 && (x as usize) < 159 {
                        pixels[y * 159 + x as usize] = true;
                    }
                }
            }
            lcd.render_with_ghosting(&mut buf, &pixels, &theme);
        }

        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut fb, &buf, true, 5, preview_filter(), ui::DECK.panel_backdrop);
        let (bx, by, bw, bh) = lcd_rect(true, 5);
        Ui::new(&[]).draw_bezel(&mut fb, bx, by, bw, bh);
        write_ppm(&path, &fb);
    }
}

// ---------------------------------------------------------------------------
// Settings page
// ---------------------------------------------------------------------------

/// Row order of the settings panel; keep in sync with [`settings_rows`].
const SET_SCALE: usize = 0;
const SET_THEME: usize = 1;
const SET_SKIN: usize = 2;
const SET_GHOSTING: usize = 3;
const SET_SCREEN: usize = 4;
const SET_RENDER: usize = 5;
const SET_DISPLAY_CORE: usize = 6;
const SET_MODEL: usize = 7;
const SET_CPU: usize = 8;
const SET_TIMER: usize = 9;
const SET_KEY_REPEAT: usize = 10;
const SET_CHEATS: usize = 11;
const SET_KEYBOARD: usize = 12;

/// 设置行的标题（中文）。顺序与 `SET_*` 常量一致。
const SETTING_LABELS: [&str; 13] = [
    "缩放",       // Scale
    "滤镜",       // LCD palette (was 主题)
    "皮肤",       // Menu skin
    "残影",       // Ghosting
    "屏幕",       // Screen
    "画面",       // Upscale filter
    "显示核心",   // LCD refresh core (Classic vs Virtual Double-Buffer VSync)
    "机型",       // Model
    "主频",       // CPU speed
    "定时器",     // Timer speed
    "按键重复",   // Key repeat
    "作弊码",     // Cheats
    "开机键盘",   // Keyboard on boot
];

fn on_off(value: bool) -> String {
    ui_text::on_off(value).to_string()
}

/// Page title: which game these slots belong to.
fn save_page_title(game: &str) -> String {
    let stem = Path::new(game)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if stem.is_empty() {
        ui_text::SAVE_TITLE.to_string()
    } else {
        format!("{} · {}", ui_text::SAVE_TITLE, truncate_chars(&stem, 12))
    }
}

/// Unified 4-card save slots (`AUTO` at 0 + `S01..S03` at 1..=3).
fn save_cards(
    can_save: bool,
    running_other: bool,
    auto_size: Option<u64>,
    slots: [Option<u64>; SAVE_SLOTS],
) -> Vec<ui::SaveCard> {
    let mut cards = Vec::with_capacity(SAVE_CARDS);
    cards.push(ui::SaveCard {
        code: "AUTO".to_string(),
        title: ui_text::SAVE_AUTO_TITLE.to_string(),
        badge: ui_text::SAVE_AUTO_BADGE.to_string(),
        subtitle: if auto_size.is_some() {
            ui_text::SAVE_AUTO_SUB.to_string()
        } else {
            ui_text::SAVE_AUTO_EMPTY_SUB.to_string()
        },
        size_text: auto_size
            .map(ui_text::file_size)
            .unwrap_or_else(|| ui_text::SAVE_EMPTY_SIZE.to_string()),
        note: ui_text::SAVE_AUTO_NOTE.to_string(),
        desc: ui_text::SAVE_AUTO_DESC.to_string(),
        occupied: auto_size.is_some(),
        writable: false,
    });
    for slot in 1..=SAVE_SLOTS {
        let sz = slots[slot - 1];
        cards.push(ui::SaveCard {
            code: format!("S{slot:02}"),
            title: ui_text::manual_slot_title(slot),
            badge: ui_text::manual_slot_badge(slot),
            subtitle: if sz.is_some() {
                ui_text::SAVE_SLOT_OCC_SUB.to_string()
            } else {
                ui_text::SAVE_SLOT_EMPTY_SUB.to_string()
            },
            size_text: sz
                .map(ui_text::file_size)
                .unwrap_or_else(|| ui_text::SAVE_EMPTY_SIZE.to_string()),
            note: ui_text::SAVE_MANUAL_NOTE.to_string(),
            desc: ui_text::manual_slot_desc(slot, sz, can_save, running_other),
            occupied: sz.is_some(),
            writable: true,
        });
    }
    cards
}

fn handle_save_input(state: &mut AppState, buttons: CtrlButtons) {
    let max_idx = SAVE_CARDS - 1;
    let idx = state.save_index.min(max_idx);
    state.save_index = idx;

    let prev = state.prev_menu_buttons;
    state.prev_menu_buttons = buttons;
    let edge = |mask: CtrlButtons| buttons & mask != 0 && prev & mask == 0;

    if edge(SCE_CTRL_CIRCLE) {
        leave_save_page(state);
        return;
    }
    if edge(SCE_CTRL_UP) {
        state.save_index = idx.saturating_sub(1);
        return;
    }
    if edge(SCE_CTRL_DOWN) {
        state.save_index = (idx + 1).min(max_idx);
        return;
    }
    if edge(SCE_CTRL_SQUARE) {
        execute_save_write(state, idx);
        return;
    }
    if edge(SCE_CTRL_CROSS) {
        execute_save_load(state, idx);
    }
}

fn execute_save_write(state: &mut AppState, idx: usize) {
    if idx == 0 {
        state
            .ui
            .set_message(ui_text::MSG_AUTO_SLOT_READONLY, now_micros() / 1000);
        return;
    }
    let slot = idx.min(SAVE_SLOTS) as u8;
    match save_to_slot(state, slot) {
        Ok(msg) => state.ui.set_message(&msg, now_micros() / 1000),
        Err(e) => state
            .ui
            .set_message(&truncate_chars(&e, 40), now_micros() / 1000),
    }
    refresh_save_slots(state);
}

fn execute_save_load(state: &mut AppState, idx: usize) {
    let result = if idx == 0 {
        load_from_auto_slot(state)
    } else {
        load_from_slot(state, idx.min(SAVE_SLOTS) as u8)
    };
    match result {
        Ok(msg) => {
            state.menu_open = false;
            state.file_browser = None;
            state.menu_page = MenuPage::Games;
            state.save_from_game = false;
            if !state.keyboard_visible {
                state.fullscreen_hint_until_ms = (now_micros() / 1000).saturating_add(4000);
            }
            state.ui.set_message(&msg, now_micros() / 1000);
        }
        Err(e) => state
            .ui
            .set_message(&truncate_chars(&e, 40), now_micros() / 1000),
    }
    refresh_save_slots(state);
}

/// Rows of the settings page. The trailing rows are actions: "Back" is
/// always last, and "Restart game" sits before it while a game is loaded.
fn settings_rows(cfg: &Config, running: bool) -> Vec<ui::SettingRow> {
    use ui::SettingRow as Row;

    // Candidate values are built with the very same formatters that produce
    // the live value, so the chip that lights up is the one left/right selects.
    let scales: Vec<String> = (2..=max_scale(cfg.landscape).max(2) as u32)
        .map(ui_text::scale)
        .collect();
    let themes: Vec<String> = config::UiTheme::ALL.iter().map(|t| t.label().to_string()).collect();
    let skins: Vec<String> = config::Skin::ALL.iter().map(|sk| sk.label().to_string()).collect();
    let ghosts: Vec<String> = (0..4).map(|l| ui_text::ghost_level(l).to_string()).collect();
    let screens = vec![
        ui_text::screen(true).to_string(),
        ui_text::screen(false).to_string(),
    ];
    let renders: Vec<String> = config::ScreenFilter::ALL
        .iter()
        .map(|f| f.label().to_string())
        .collect();
    let display_cores: Vec<String> = config::DisplayCore::ALL
        .iter()
        .map(|c| c.label().to_string())
        .collect();
    let models: Vec<String> = config::ModelKind::ALL.iter().map(|m| m.label().to_string()).collect();
    let rates: Vec<String> = RATE_STEPS.iter().map(|r| ui_text::rate(*r)).collect();
    let repeats: Vec<String> = KEY_REPEAT_STEPS.iter().map(|ms| ui_text::key_repeat(*ms)).collect();
    let flags = vec![
        ui_text::on_off(false).to_string(),
        ui_text::on_off(true).to_string(),
    ];

    let desc = &ui_text::SETTING_DESCS;
    let mut rows = vec![
        Row::choice(SETTING_LABELS[SET_SCALE], ui_text::scale(cfg.scale), desc[SET_SCALE], scales),
        Row::choice(
            SETTING_LABELS[SET_THEME],
            cfg.theme.label().to_string(),
            desc[SET_THEME],
            themes,
        ),
        Row::choice(
            SETTING_LABELS[SET_SKIN],
            cfg.skin.label().to_string(),
            desc[SET_SKIN],
            skins,
        ),
        Row::choice(
            SETTING_LABELS[SET_GHOSTING],
            ui_text::ghost_level(cfg.ghosting).to_string(),
            desc[SET_GHOSTING],
            ghosts,
        ),
        Row::choice(
            SETTING_LABELS[SET_SCREEN],
            ui_text::screen(cfg.landscape).to_string(),
            desc[SET_SCREEN],
            screens,
        ),
        Row::choice(
            SETTING_LABELS[SET_RENDER],
            cfg.render.label().to_string(),
            desc[SET_RENDER],
            renders,
        ),
        Row::choice(
            SETTING_LABELS[SET_DISPLAY_CORE],
            cfg.display_core.label().to_string(),
            desc[SET_DISPLAY_CORE],
            display_cores,
        ),
        Row::choice(
            SETTING_LABELS[SET_MODEL],
            cfg.model.label().to_string(),
            desc[SET_MODEL],
            models,
        ),
        Row::choice(SETTING_LABELS[SET_CPU], ui_text::rate(cfg.cpu_rate), desc[SET_CPU], rates.clone()),
        Row::choice(
            SETTING_LABELS[SET_TIMER],
            ui_text::rate(cfg.timer_rate),
            desc[SET_TIMER],
            rates,
        ),
        Row::choice(
            SETTING_LABELS[SET_KEY_REPEAT],
            ui_text::key_repeat(cfg.key_repeat_ms),
            desc[SET_KEY_REPEAT],
            repeats,
        ),
        Row::choice(
            SETTING_LABELS[SET_CHEATS],
            on_off(cfg.cheats),
            desc[SET_CHEATS],
            flags.clone(),
        ),
        Row::choice(
            SETTING_LABELS[SET_KEYBOARD],
            on_off(cfg.keyboard_on_boot),
            desc[SET_KEYBOARD],
            flags,
        ),
    ];
    let mut act = SETTING_LABELS.len();
    if running {
        rows.push(Row::action("退出游戏", desc[act], "退出"));
        act += 1;
        rows.push(Row::action("重新开始游戏", desc[act], "重新开始"));
    }
    rows.push(Row::action("返回", *desc.last().unwrap(), "返回列表"));
    rows
}

fn cycle_skin(skin: config::Skin, delta: i32) -> config::Skin {
    let all = config::Skin::ALL;
    let pos = all.iter().position(|s| *s == skin).unwrap_or(0) as i32;
    all[(pos + delta).rem_euclid(all.len() as i32) as usize]
}

fn cycle_theme(theme: config::UiTheme, delta: i32) -> config::UiTheme {
    use config::UiTheme::*;
    let all = [Grey, Green, Blue, Yellow];
    let pos = all.iter().position(|t| *t == theme).unwrap_or(0) as i32;
    let next = (pos + delta).rem_euclid(all.len() as i32) as usize;
    all[next]
}

/// Speed steps shared by CPU and timer rate.
///
/// The core clamps to 0.25..=8.0 (same range as the desktop flags), so the
/// cycle covers the whole usable span rather than only slowing down.
const RATE_STEPS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0, 8.0];

fn cycle_rate(rate: f32, delta: i32) -> f32 {
    let pos = RATE_STEPS
        .iter()
        .position(|r| (r - rate).abs() < 0.01)
        .unwrap_or(3) as i32;
    let next = (pos + delta).rem_euclid(RATE_STEPS.len() as i32) as usize;
    RATE_STEPS[next]
}

fn cycle_cpu(rate: f32, delta: i32) -> f32 {
    cycle_rate(rate, delta)
}

/// Key repeat steps in milliseconds; 0 disables the limiter like the desktop
/// `--key-repeat-interval 0` default.
const KEY_REPEAT_STEPS: [u64; 6] = [0, 40, 80, 120, 200, 300];

fn cycle_key_repeat(ms: u64, delta: i32) -> u64 {
    let pos = KEY_REPEAT_STEPS
        .iter()
        .position(|m| *m == ms)
        .unwrap_or(0) as i32;
    let next = (pos + delta).rem_euclid(KEY_REPEAT_STEPS.len() as i32) as usize;
    KEY_REPEAT_STEPS[next]
}

/// Push the live settings into the running emulator and persist them.
fn apply_config(state: &mut AppState) {
    state.emu.set_lcd_theme(state.cfg.theme.to_lcd_theme());
    state.emu.set_lcd_orientation(core_orientation(state.cfg.landscape));
    state.emu.set_lcd_refresh_mode(state.cfg.display_core.to_core());
    state.emu.set_cpu_rate(state.cfg.cpu_rate);
    state.emu.set_timer_rate(state.cfg.timer_rate);
    state.emu.set_key_repeat_interval(0); // paced by the frame loop, see below
    state.ui.skin = state.cfg.skin.palette();
    state.cfg.save();
}

fn restart_game(state: &mut AppState) -> bool {
    let path = state.cfg.last_game.clone();
    if path.is_empty() {
        state.ui.set_message(ui_text::MSG_NO_GAME, now_micros() / 1000);
        return false;
    }
    match load_game(state, &path) {
        Ok(()) => {
            state.menu_page = MenuPage::Games;
            state.ui.set_message(ui_text::MSG_RESTARTED, now_micros() / 1000);
            true
        }
        Err(e) => { state.ui.set_message(&truncate_chars(&e, 40), now_micros() / 1000); false },
    }
}

fn handle_settings_input(state: &mut AppState, buttons: CtrlButtons) {
    let rows = settings_rows(&state.cfg, state.running_game);
    if rows.is_empty() {
        return;
    }
    let count = rows.len();
    let back = count - 1;
    let idx = state.settings_index.min(back);
    state.settings_index = idx;

    let prev = state.prev_menu_buttons;
    state.prev_menu_buttons = buttons;
    let edge = |mask: CtrlButtons| buttons & mask != 0 && prev & mask == 0;

    // The footer promises "○ 返回" and the 返回 row says the same: leaving the
    // page must not depend on scrolling to the bottom of the list.
    if edge(SCE_CTRL_CIRCLE) {
        state.menu_page = MenuPage::Games;
        return;
    }

    if edge(SCE_CTRL_UP) {
        state.settings_index = idx.saturating_sub(1);
        return;
    }
    if edge(SCE_CTRL_DOWN) {
        state.settings_index = (idx + 1).min(back);
        return;
    }

    let delta = if edge(SCE_CTRL_LEFT) || edge(SCE_CTRL_LTRIGGER) {
        -1
    } else if edge(SCE_CTRL_RIGHT) || edge(SCE_CTRL_RTRIGGER) || edge(SCE_CTRL_CROSS) {
        1
    } else {
        0
    };
    if delta == 0 {
        return;
    }

    // Destructive/action rows require an explicit confirm, not left/right.
    if idx >= SETTING_LABELS.len() && !edge(SCE_CTRL_CROSS) { return; }
    apply_setting_delta(state, idx, delta);
}

/// Move one settings row by `delta` steps. Shared by the pad path above and
/// the touch path (a chip tap becomes the delta between current and target).
fn apply_setting_delta(state: &mut AppState, idx: usize, delta: i32) {
    let count = settings_rows(&state.cfg, state.running_game).len();
    let back = count - 1;
    let restart = if state.running_game { Some(count - 2) } else { None };
    let quit = if state.running_game { Some(count - 3) } else { None };
    match idx {
        SET_SCALE => {
            let max = max_scale(state.cfg.landscape) as i32;
            let mut next = state.cfg.scale as i32 + delta;
            if next > max {
                next = 2;
            }
            if next < 2 {
                next = max;
            }
            state.cfg.scale = next.clamp(2, max) as u32;
            apply_config(state);
        }
        SET_THEME => {
            state.cfg.theme = cycle_theme(state.cfg.theme, delta);
            apply_config(state);
        }
        SET_SKIN => {
            state.cfg.skin = cycle_skin(state.cfg.skin, delta);
            apply_config(state);
        }
        SET_GHOSTING => {
            // Four steps rather than on/off: the trail is the part of the
            // picture users tune most, and a single toggle either shows none
            // or too much.
            let next = state.cfg.ghosting as i32 + delta;
            state.cfg.ghosting = next.rem_euclid(4) as u8;
            apply_config(state);
        }
        SET_SCREEN => {
            state.cfg.landscape = !state.cfg.landscape;
            let max = max_scale(state.cfg.landscape) as u32;
            state.cfg.scale = state.cfg.scale.clamp(2, max);
            apply_config(state);
        }
        SET_RENDER => {
            state.cfg.render = state.cfg.render.cycle(delta);
            apply_config(state);
        }
        SET_DISPLAY_CORE => {
            state.cfg.display_core = state.cfg.display_core.cycle(delta);
            apply_config(state);
        }
        SET_MODEL => {
            // The model is baked into the machine at construction time, so a
            // change only takes effect after the game is reloaded.
            let old = state.cfg.model;
            state.cfg.model = old.cycle(delta);
            if state.running_game && !restart_game(state) { state.cfg.model = old; }
            state.cfg.save();
        }
        SET_CPU => {
            state.cfg.cpu_rate = cycle_cpu(state.cfg.cpu_rate, delta);
            apply_config(state);
        }
        SET_TIMER => {
            state.cfg.timer_rate = cycle_rate(state.cfg.timer_rate, delta);
            apply_config(state);
        }
        SET_KEY_REPEAT => {
            state.cfg.key_repeat_ms = cycle_key_repeat(state.cfg.key_repeat_ms, delta);
            apply_config(state);
        }
        SET_CHEATS => {
            let enabled = !state.cfg.cheats;
            set_cheats_enabled(state, enabled);
        }
        SET_KEYBOARD => {
            state.cfg.keyboard_on_boot = !state.cfg.keyboard_on_boot;
            apply_config(state);
        }
        _ if Some(idx) == quit => quit_game(state),
        _ if Some(idx) == restart => { restart_game(state); },
        _ if idx == back => state.menu_page = MenuPage::Games,
        _ => {}
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn back_is_last_and_restart_precedes_it() {
        let cfg = Config::default();
        let idle = settings_rows(&cfg, false);
        assert_eq!(idle.last().unwrap().label, "返回");
        assert!(!idle.iter().any(|r| r.label == "重新开始游戏"));

        let running = settings_rows(&cfg, true);
        assert_eq!(running.last().unwrap().label, "返回");
        assert_eq!(running[running.len() - 2].label, "重新开始游戏");
    }

    /// Every choice row must light exactly one chip, and every row must carry
    /// an explanation for the detail column.
    #[test]
    fn every_choice_row_lights_one_chip() {
        let mut cfg = Config::default();
        cfg.scale = 3;
        cfg.key_repeat_ms = 120;
        let rows = settings_rows(&cfg, true);
        for (i, row) in rows.iter().enumerate() {
            assert!(!row.desc.is_empty(), "row {i} ({}) has no description", row.label);
            if row.options.is_empty() {
                assert!(row.current.is_none(), "action row {i} must not light a chip");
                assert!(row.value.is_empty(), "action row {i} must not hold a value");
            } else {
                let cur = row
                    .current
                    .unwrap_or_else(|| panic!("row {i} ({}) lights no chip", row.label));
                assert_eq!(row.options[cur], row.value, "row {i} ({}) chip mismatch", row.label);
            }
        }
    }

    #[test]
    fn values_reflect_config() {
        let fresh = Config::default();
        let def_rows = settings_rows(&fresh, false);
        assert_eq!(def_rows[SET_SCALE].value, "3倍");
        assert_eq!(def_rows[SET_THEME].value, "灰");
        assert_eq!(def_rows[SET_SKIN].value, "纸面");
        assert_eq!(def_rows[SET_GHOSTING].value, "关");
        assert_eq!(def_rows[SET_SCREEN].value, "横屏");
        assert_eq!(def_rows[SET_RENDER].value, "锐利");
        assert_eq!(def_rows[SET_DISPLAY_CORE].value, "原版液晶");
        assert_eq!(def_rows[SET_MODEL].value, "自动");
        assert_eq!(def_rows[SET_CPU].value, "1.5倍");
        assert_eq!(def_rows[SET_TIMER].value, "1.5倍");
        assert_eq!(def_rows[SET_KEY_REPEAT].value, "120 毫秒");
        assert_eq!(def_rows[SET_CHEATS].value, "关");
        assert_eq!(def_rows[SET_KEYBOARD].value, "开");

        let mut cfg = Config::default();
        cfg.scale = 4;
        cfg.ghosting = 2;
        cfg.landscape = false;
        let rows = settings_rows(&cfg, false);
        assert_eq!(rows[SET_SCALE].label, "缩放");
        assert_eq!(rows[SET_SCALE].value, "4倍");
        assert_eq!(rows[SET_GHOSTING].value, "中");
        assert_eq!(rows[SET_SCREEN].value, "竖屏");
        assert_eq!(rows[SET_THEME].value, "灰");
        assert_eq!(rows[SET_CPU].value, "1.5倍");
        assert_eq!(rows[SET_MODEL].value, "自动");
        assert_eq!(rows[SET_TIMER].value, "1.5倍");
        assert_eq!(rows[SET_KEY_REPEAT].value, "120 毫秒");
        assert_eq!(rows[SET_CHEATS].value, "关");
        assert_eq!(rows[SET_KEYBOARD].value, "开");
    }

    #[test]
    fn theme_cycles_and_wraps() {
        use config::UiTheme;
        assert_eq!(cycle_theme(UiTheme::Grey, 1), UiTheme::Green);
        assert_eq!(cycle_theme(UiTheme::Yellow, 1), UiTheme::Grey);
        assert_eq!(cycle_theme(UiTheme::Grey, -1), UiTheme::Yellow);
    }

    #[test]
    fn cpu_steps_cycle_and_wrap() {
        assert_eq!(cycle_cpu(1.0, 1), 1.5);
        assert_eq!(cycle_cpu(1.0, -1), 0.75);
        assert_eq!(cycle_cpu(8.0, 1), 0.25);
        assert_eq!(cycle_cpu(0.25, -1), 8.0);
        // Every step must stay inside the core's clamp range.
        for step in RATE_STEPS {
            assert!((0.25..=8.0).contains(&step));
        }
    }

    #[test]
    fn timer_rate_uses_the_same_steps_as_cpu() {
        assert_eq!(cycle_rate(1.0, 1), 1.5);
        assert_eq!(cycle_rate(1.0, -1), 0.75);
        assert_eq!(cycle_rate(8.0, 1), 0.25);
    }

    #[test]
    fn key_repeat_cycles_through_disabled_and_delays() {
        assert_eq!(cycle_key_repeat(0, 1), 40);
        assert_eq!(cycle_key_repeat(0, -1), 300);
        assert_eq!(cycle_key_repeat(300, 1), 0);
        // An unknown value falls back to the first step instead of panicking.
        assert_eq!(cycle_key_repeat(12345, 1), 40);
    }

    #[test]
    fn model_cycles_and_resolves() {
        use config::ModelKind;
        assert_eq!(ModelKind::Auto.cycle(1), ModelKind::A4980);
        assert_eq!(ModelKind::A4988.cycle(1), ModelKind::Auto);
        assert_eq!(ModelKind::Auto.cycle(-1), ModelKind::A4988);
        // Explicit choices never probe the firmware directory.
        assert_eq!(ModelKind::A4988.resolve(false).id, "a4988");
        assert_eq!(ModelKind::A4980.resolve(true).id, "a4980");
        // Auto follows what is installed.
        assert_eq!(ModelKind::Auto.resolve(false).id, "a4980");
        assert_eq!(ModelKind::Auto.resolve(true).id, "a4988");
    }

    #[test]
    fn cheat_lines_are_normalised_to_the_core_format() {
        assert_eq!(parse_cheat_line("AABBCC12").as_deref(), Some("AABBCC12"));
        assert_eq!(parse_cheat_line("aabbcc=12").as_deref(), Some("AABBCC12"));
        assert_eq!(parse_cheat_line("  AABBCC : 12  ").as_deref(), Some("AABBCC12"));
        assert_eq!(parse_cheat_line("AABBCC12  # hp freeze").as_deref(), Some("AABBCC12"));
        assert_eq!(parse_cheat_line("# comment only"), None);
        assert_eq!(parse_cheat_line(""), None);
        assert_eq!(parse_cheat_line("AABBCC"), None);
        assert_eq!(parse_cheat_line("ZZZZZZZZ"), None);
    }

    #[test]
    fn cheat_path_is_derived_from_the_game_name() {
        assert_eq!(
            cheats_path_for("ux0:/data/bbkemu/games/七剑.gam"),
            "ux0:/data/bbkemu/cheats/七剑.txt"
        );
    }

    #[test]
    fn every_option_has_a_row() {
        let cfg = Config::default();
        let rows = settings_rows(&cfg, false);
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "缩放",
                "滤镜",
                "皮肤",
                "残影",
                "屏幕",
                "画面",
                "显示核心",
                "机型",
                "主频",
                "定时器",
                "按键重复",
                "作弊码",
                "开机键盘",
                "返回",
            ]
        );
        assert_eq!(SET_KEYBOARD, labels.len() - 2);
        assert_eq!(SETTING_LABELS.len(), labels.len() - 1);
    }

    /// Changing orientation must clamp the scale, or the blit code would ask
    /// for an upscale that no longer fits the 960x544 panel.
    #[test]
    fn portrait_clamps_scale() {
        let max = max_scale(false) as u32;
        let scale = 6u32;
        assert_eq!(scale.clamp(2, max), max);
        assert!(max < max_scale(true) as u32);
    }
}

#[cfg(test)]
mod probe_tests {
    use std::path::Path;
    use super::ProbeCache;

    /// The menu asks for both answers on every frame. Probing once and then
    /// serving the memo is what keeps `stat` out of the render loop (and the
    /// console free of `Missing file ...` walls).
    #[test]
    fn probes_run_once_until_invalidated() {
        let mut cache = ProbeCache::default();
        assert_eq!(cache.probes, 0);

        let root = Path::new("/nonexistent-bbk-save-root");
        let first = cache.a4988();
        let slots_first = cache.slots(root, "x.gam", "a4980");
        assert_eq!(cache.probes, 2, "each answer must come from one stat set");

        for _ in 0..100 {
            assert_eq!(cache.a4988(), first);
            assert_eq!(cache.slots(root, "x.gam", "a4980"), slots_first);
        }
        assert_eq!(cache.probes, 2, "repeated frames must not stat again");

        // Loading a different game can create or drop saves, so those answers
        // are dropped - the firmware answer must survive.
        cache.forget_save();
        cache.a4988();
        assert_eq!(cache.probes, 2, "firmware probe was repeated");
        cache.slots(root, "x.gam", "a4980");
        assert_eq!(cache.probes, 3, "save probe was not refreshed");

        // A different title is a different answer.
        cache.slots(root, "y.gam", "a4980");
        assert_eq!(cache.probes, 4);
    }
}

#[cfg(test)]
mod diagnostics_tests {
    use super::diag_due;

    /// Regression for the reported churn: with diagnostics off the frame loop
    /// must not rewrite ux0:/data/bbkemu/last_run.txt at all.
    #[test]
    fn disabled_diagnostics_never_write() {
        for now in [0u64, 1, 250_000, 999_999_999, u64::MAX] {
            assert!(!diag_due(false, now, 0));
            assert!(!diag_due(false, now, now));
        }
    }

    #[test]
    fn enabled_diagnostics_write_at_most_four_times_a_second() {
        assert!(diag_due(true, 250_000, 0));
        assert!(!diag_due(true, 249_999, 0));
        assert!(!diag_due(true, 499_999, 250_000));
        assert!(diag_due(true, 500_000, 250_000));
        // steady state at 60 fps: one write per 15 frames, i.e. 4 per second
        let mut last = 0u64;
        let mut writes = 0;
        for frame in 0..600u64 {
            let now = frame * 16_667;
            if diag_due(true, now, last) {
                last = now;
                writes += 1;
            }
        }
        // 600 frames is 9.998 s; allow the boundary frame either side of 4 Hz.
        assert!((39..=41).contains(&writes), "writes = {writes}, expected ~40 in 10 s");
    }
}
