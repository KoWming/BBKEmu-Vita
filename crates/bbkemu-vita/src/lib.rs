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
mod config;
mod input_map;
mod latin_font;
mod text;
mod ui;
mod vita;

use std::fs;
use std::path::Path;

use bbkemu_core::emulator::Emulator;
use bbkemu_core::gam::GamFile;
use bbkemu_core::input::BbkKey;
use bbkemu_core::model::BbkModel;
use bbkemu_core::save::SaveState;

use config::{Config, ScreenFilter};
use input_map::{map_touch, touch_keyboard, ButtonMap, TouchKey};
use text as ui_text;
use ui::{InfoPanel, MenuEntry, Ui};
use ui as ui_helpers;
use vita::*;

/// Frame pacing: vblank lock when available, 16667 us fallback.
const FRAME_US: u64 = 16_667;
/// Shown as a boot banner for the first seconds so a stale install (old
/// eboot.bin left by the installer) is immediately obvious on screen.
const BUILD_TAG: &str = "BBKEMU V0.30";
/// Audio pump: 2 x 64-frame blocks at 44100 Hz (~2.9 ms each).
const AUDIO_BLOCK_FRAMES: usize = 64;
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
    /// A save belongs to the game loaded last; invalidated whenever that can
    /// change.
    save_state: Option<bool>,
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

    /// Whether `game` has a resumable state: the file has to exist *and* have
    /// been written by that game, otherwise "存档 有" would promise a resume
    /// that `try_load_state` then refuses.
    fn save(&mut self, game: &str) -> bool {
        if self.save_state.is_none() {
            #[cfg(test)]
            {
                self.probes += 1;
            }
            self.save_state = Some(state_belongs_to(game));
        }
        self.save_state.unwrap_or(false)
    }

    /// The save files change on load and on exit; the firmware never does.
    fn forget_save(&mut self) {
        self.save_state = None;
    }
}

struct AppState {
    emu: Emulator,
    cfg: Config,
    ui: Ui,
    buttons: ButtonMap,
    /// Buffer being drawn into this frame.
    frame_fb: Vec<u32>,
    /// Buffer currently on screen. Presenting the buffer we are about to
    /// overwrite makes the display hardware scan out a half-drawn image, which
    /// shows up as flicker on every screen change.
    fb_front: Vec<u32>,
    audio_ring: &'static AudioRing,
    audio_port: SceUID,
    last_frame_us: u64,
    /// Measured frame period, fed to the LCD ghosting model so the trail
    /// fades over a fixed number of milliseconds rather than frames.
    frame_dt_us: u64,
    keyboard_visible: bool,
    menu_open: bool,
    menu_index: usize,
    /// Which page the START menu shows.
    menu_page: MenuPage,
    /// Selected row on the settings page.
    settings_index: usize,
    /// Smoothed frames per second, shown in the menu footer.
    fps: f64,
    file_browser: Option<FileBrowser>,
    prev_buttons: CtrlButtons,
    prev_menu_buttons: CtrlButtons,
    prev_select: bool,
    prev_start: bool,
    quit_hold_since: Option<u64>,
    message_ms: u64,
    running_game: bool,
    frames: u64,
    probe: ProbeCache,
}

/// The START menu has two pages: the game list and the settings panel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuPage {
    Games,
    Settings,
}

struct FileBrowser {
    cwd: String,
    entries: Vec<FileEntry>,
    index: usize,
}

struct FileEntry {
    name: String,
    is_dir: bool,
    /// Size in bytes, shown in the list and the details card.
    size: u64,
}

const SAVE_SRAM: &str = "ux0:/data/bbkemu/saves/sram.bin";
const SAVE_STATE: &str = "ux0:/data/bbkemu/saves/state.bin";

/// Both save files start with the path of the game that wrote them.
///
/// A save belongs to exactly one title: restoring it while another game is
/// loaded copies the first game's RAM, flash and program counter into the
/// second one, which then "exits" on the next frame because the counter
/// resumes after the foreign BRK. Files without the header (written before
/// v0.30) are ignored, so an upgrade cannot resurrect the mix-up.
const SAVE_MAGIC: &[u8; 6] = b"BBKSV1";

fn encode_save(game: &str, payload: &[u8]) -> Vec<u8> {
    let name = game.as_bytes();
    let mut out = Vec::with_capacity(SAVE_MAGIC.len() + 4 + name.len() + payload.len());
    out.extend_from_slice(SAVE_MAGIC);
    out.extend_from_slice(&(name.len() as u32).to_le_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(payload);
    out
}

/// True when `state.bin` exists and was written by `game`.
fn state_belongs_to(game: &str) -> bool {
    let Ok(bytes) = fs::read(SAVE_STATE) else {
        return false;
    };
    matches!(decode_save(&bytes), Some((owner, _)) if owner == game)
}

fn decode_save(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let head = SAVE_MAGIC.len() + 4;
    if bytes.len() < head || &bytes[..SAVE_MAGIC.len()] != SAVE_MAGIC {
        return None;
    }
    let len = u32::from_le_bytes(bytes[SAVE_MAGIC.len()..head].try_into().ok()?) as usize;
    let end = head.checked_add(len)?;
    if bytes.len() < end {
        return None;
    }
    let game = std::str::from_utf8(&bytes[head..end]).ok()?;
    Some((game, &bytes[end..]))
}
/// Heartbeat: records which stage of the frame loop was last entered, so a
/// crash (which on Vita is silent - panics abort without a message) can be
/// diagnosed on the next launch instead of guessed at.
const DIAG_FILE: &str = "ux0:/data/bbkemu/last_run.txt";
const GAMES_DIR: &str = "ux0:/data/bbkemu/games";

fn screen_size() -> (usize, usize) {
    (SCREEN_WIDTH, SCREEN_HEIGHT)
}

fn screen_pixels() -> usize {
    SCREEN_WIDTH * SCREEN_HEIGHT
}

// ---------------------------------------------------------------------------
// Startup / shutdown
// ---------------------------------------------------------------------------

/// Full init. Returns the boxed app state; call `run_frame` repeatedly.
pub fn app_new() -> Box<AppState> {
    crate::vita::ensure_data_dir();
    io_mkdir("ux0:/data/bbkemu/saves");
    io_mkdir(GAMES_DIR);

    let cfg = Config::load();
    // One probe at startup is fine; the render loop uses the cached answer.
    let model = cfg.model.resolve(Path::new(FIRMWARE_4988_OS).exists());
    let mut emu = Emulator::new(model);
    emu.set_fast_step(true);
    emu.set_cpu_rate(cfg.cpu_rate);
    emu.set_lcd_orientation(core_orientation(cfg.landscape));
    emu.set_lcd_theme(cfg.theme.to_lcd_theme());
    load_firmware(&mut emu, model);

    let audio_ring: &'static AudioRing = Box::leak(Box::new(AudioRing::new(4096)));
    let audio_port = audio_out_open_port(
        SCE_AUDIO_OUT_PORT_TYPE_BGM,
        AUDIO_BLOCK_FRAMES as SceInt32,
        AUDIO_SAMPLE_RATE as SceInt32,
        SCE_AUDIO_OUT_MODE_MONO,
    );
    if audio_port >= 0 {
        let vol = [SCE_AUDIO_MAX_VOLUME; 2];
        let _ = audio_out_set_volume(audio_port, &vol);
    }
    spawn_audio_pump(audio_port, audio_ring);

    ctrl_set_sampling_mode(SCE_CTRL_MODE_DIGITAL);
    touch_set_sampling_state(SCE_TOUCH_PORT_FRONT, 1);

    let keys = touch_keyboard();
    let mut state = Box::new(AppState {
        emu,
        ui: Ui::new(&keys),
        cfg,
        buttons: ButtonMap::default(),
        frame_fb: vec![0u32; screen_pixels()],
        fb_front: vec![0u32; screen_pixels()],
        audio_ring,
        audio_port,
        last_frame_us: now_micros(),
        frame_dt_us: FRAME_US,
        keyboard_visible: false,
        menu_open: false,
        menu_index: 0,
        menu_page: MenuPage::Games,
        settings_index: 0,
        fps: 0.0,
        file_browser: None,
        prev_buttons: 0,
        prev_menu_buttons: 0,
        prev_select: false,
        prev_start: false,
        quit_hold_since: None,
        message_ms: 0,
        running_game: false,
        frames: 0,
        probe: ProbeCache::default(),
    });

    // Boot into the game browser. Resuming the last game silently skipped the
    // list, which read as "the menu is gone"; START reopens it from a game.
    open_menu(&mut state);
    state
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

    fn save_state_present(&mut self) -> bool {
        let game = self.cfg.last_game.clone();
        self.probe.save(&game)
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
pub fn load_game(state: &mut AppState, path: &str) -> Result<(), String> {
    let data = fs::read(path).map_err(|e| ui_text::read_failed(&e.to_string()))?;
    GamFile::parse(&data).map_err(|e| ui_text::bad_gam(&e.to_string()))?;

    // Model selection: explicit setting if the user picked one, otherwise the
    // A4988 firmware directory wins when installed and A4980 is the fallback.
    let model = state.model();
    // Fresh emulator (drop any previous machine state), then firmware.
    state.emu = Emulator::new(model);
    state.emu.set_fast_step(true);
    state.emu.set_cpu_rate(state.cfg.cpu_rate);
    state.emu.set_timer_rate(state.cfg.timer_rate);
    state
        .emu
        .set_key_repeat_interval(state.cfg.key_repeat_ms);
    state
        .emu
        .set_lcd_orientation(core_orientation(state.cfg.landscape));
    state.emu.set_lcd_theme(state.cfg.theme.to_lcd_theme());
    // Firmware is optional: without 8.BIN/E.BIN the core runs games in
    // HLE mode (far-call shims at 0x02F0), same as the libretro core.
    let firmware_loaded = load_firmware(&mut state.emu, model);
    let _ = firmware_loaded;

    // HLE mode needs no OS ROM; core loads game + OS init itself.
    state
        .emu
        .load_gam(&data)
        .map_err(|e| ui_text::load_failed(&e.to_string()))?;

    // Optional cheat list: ux0:/data/bbkemu/cheats/<game stem>.txt
    if state.cfg.cheats {
        let count = load_cheats(&mut state.emu, path);
        if count > 0 {
            state
                .ui
                .set_message(&ui_text::cheat_count(count), now_micros() / 1000);
        }
    }

    // Restore the flash save area (sram.bin holds the physical save block),
    // but only when it was written by this very game.
    if let Ok(sram) = fs::read(SAVE_SRAM) {
        if let Some((owner, block)) = decode_save(&sram) {
            if owner == path {
                let flash = &mut state.emu.cpu.memory_mut().flash;
                let n = block.len().min(0x8000);
                flash[0x1F8000..0x1F8000 + n].copy_from_slice(&block[..n]);
            }
        }
    }

    state.cfg.last_game = path.to_string();
    state.cfg.save();
    state.forget_save_probe();
    state.running_game = true;
    state.menu_open = false;
    state.file_browser = None;
    Ok(())
}

/// Persist the flash save area + a full save state.
pub fn save_progress(state: &mut AppState) {
    if !state.running_game {
        return;
    }
    let game = state.cfg.last_game.clone();
    let flash = &state.emu.cpu.memory().flash;
    let block = flash[0x1F8000..0x200000].to_vec();
    let _ = fs::write(SAVE_SRAM, encode_save(&game, &block));

    // A machine that has already stopped is not resumable: writing it would
    // make the next launch of this very game resume at the BRK that ended it.
    if state.emu.is_running() {
        let bytes = state.emu.save_state().to_bytes();
        let _ = fs::write(SAVE_STATE, encode_save(&game, &bytes));
    }
    state.forget_save_probe();
}

/// Unload the running game and go back to the list, keeping the save.
///
/// Shared by the game's own soft exit (BRK) and the "退出游戏" setting: both
/// mean the same thing to the user, so they must land in the same place.
fn quit_game(state: &mut AppState) {
    if !state.running_game {
        return;
    }
    save_progress(state);
    state.running_game = false;
    open_menu(state);
    state.ui.set_message(ui_text::MSG_EXITED, now_micros() / 1000);
}

/// Restore a full save state written by `save_progress`.
pub fn try_load_state(state: &mut AppState) -> bool {
    let Ok(bytes) = fs::read(SAVE_STATE) else {
        return false;
    };
    let Some((owner, payload)) = decode_save(&bytes) else {
        return false;
    };
    if owner != state.cfg.last_game {
        return false;
    }
    let Ok(state_data) = SaveState::from_bytes(payload) else {
        return false;
    };
    state.emu.load_save_state(&state_data).is_ok()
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
pub fn set_cheats_enabled(state: &mut AppState, enabled: bool) {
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

/// One composited frame: emulate (if running), draw UI overlays, flip.
pub fn run_frame(state: &mut AppState) {
    let now_us = now_micros();
    // True frame period (start-to-start) for the on-screen fps readout.
    let dt = now_us.saturating_sub(state.last_frame_us);
    if dt > 0 && dt < 1_000_000 {
        state.frame_dt_us = dt;
        let inst = 1_000_000.0 / dt as f64;
        state.fps = if state.fps <= 0.0 { inst } else { state.fps * 0.9 + inst * 0.1 };
    }

    // --- Input -----------------------------------------------------------
    diag_mark("input");
    let mut ctrl = SceCtrlData::default();
    let _ = ctrl_peek_buffer_positive(&mut ctrl);
    let buttons = ctrl.buttons;
    let pressed = |mask: CtrlButtons| buttons & mask != 0;

    let mut emu_key: Option<BbkKey> = state.buttons.map_buttons(buttons);
    let prev_key: Option<BbkKey> = state.buttons.map_buttons(state.prev_buttons);
    if emu_key == prev_key {
        emu_key = None; // only fire on press edges
    }
    if let Some(key) = emu_key {
        state.ui.mark_pressed(key, true);
        state.emu.key_down(key);
    } else if prev_key.is_some() {
        state.emu.key_up();
        state.ui.clear_pressed();
    }

    let select_now = pressed(SCE_CTRL_SELECT);
    if select_now && !state.prev_select {
        state.keyboard_visible = !state.keyboard_visible;
    }
    state.prev_select = select_now;

    let start_now = pressed(SCE_CTRL_START);
    if start_now && !state.prev_start {
        // START toggles: open the browser from a game, return to the game.
        // With no game running there is nothing to uncover, so the list stays.
        if state.menu_open {
            if state.running_game {
                state.menu_open = false;
                state.file_browser = None;
            }
        } else {
            open_menu(state);
        }
    }
    state.prev_start = start_now;

    // Quit: hold START+SELECT together for one second (works even when the
    // menu is open or a game crashed into a bad state).
    if pressed(SCE_CTRL_START) && pressed(SCE_CTRL_SELECT) {
        if let Some(t0) = state.quit_hold_since {
            if now_us.saturating_sub(t0) > 1_000_000 {
                unsafe { QUIT_REQUESTED = true };
                save_progress(state);
            }
        } else {
            state.quit_hold_since = Some(now_us);
        }
    } else {
        state.quit_hold_since = None;
    }

    // --- Touch keyboard --------------------------------------------------
    if state.keyboard_visible && !state.menu_open {
        let mut touch = SceTouchData::default();
        if touch_get_touch_info(&mut touch, SCE_TOUCH_PORT_FRONT) > 0 && touch.report_num > 0 {
            let tx = touch.report[0].x as u32;
            let ty = touch.report[0].y as u32;
            let keys: Vec<TouchKey> = state.ui.keyboard.iter().map(|(k, _)| *k).collect();
            if let Some(key) = map_touch(&keys, tx, ty) {
                state.emu.key_down(key);
                state.ui.mark_pressed(key, true);
            }
        } else {
            state.emu.key_up();
            state.ui.clear_pressed();
        }
    }

    // --- Menu navigation --------------------------------------------------
    if state.menu_open {
        handle_menu_input(state, buttons);
    }

    // --- Emulation --------------------------------------------------------
    if state.running_game && !state.menu_open {
        diag_mark("emulate");
        state.emu.run_frame();
        // Exit-to-menu when the game soft-exits (BRK). Without the menu the
        // panel would freeze on the last frame and nothing on screen would say
        // the game had ended.
        if !state.emu.is_running() {
            quit_game(state);
        }
    } else {
        // Still advance the frame counter for key repeat bookkeeping.
        state.frames += 1;
    }

    // --- Audio ------------------------------------------------------------
    if state.running_game && !state.menu_open {
        diag_mark("audio");
        let mut mono = [0f32; 735];
        state.emu.audio.mix_samples(&mut mono);
        // Up-mix mono square wave into the stereo ring.
        let mut stereo = [0f32; 735 * 2];
        for (i, s) in mono.iter().enumerate() {
            stereo[i * 2] = *s;
            stereo[i * 2 + 1] = *s;
        }
        state.audio_ring.push_stereo(&stereo);
    }

    // --- Render -----------------------------------------------------------
    diag_mark("render");
    render(state);
    diag_mark("present");

    // --- Present + pacing --------------------------------------------------
    // Order matters. sceDisplaySetFrameBuf(NEXTFRAME) installs the buffer at
    // the *next* vblank, so the sequence has to be
    //     paint -> hand over -> wait for the hand-over -> flip
    // Waiting before handing over (what this used to do) makes the display
    // latch the buffer one vblank late, which leaves the painter drawing into
    // the buffer that is currently being scanned out: the LCD then shimmers
    // exactly as reported. Painting, presenting and only then flipping keeps
    // the write target off-screen in both semantics (NEXTFRAME on hardware,
    // immediate switch on emulators).
    let fb = SceDisplayFrameBuf {
        p_base: state.frame_fb.as_mut_ptr() as *mut _,
        pitch: SCREEN_WIDTH as u32,
        pixelformat: SCE_DISPLAY_PIXEL_FORMAT_A8B8G8R8,
        width: SCREEN_WIDTH as u32,
        height: SCREEN_HEIGHT as u32,
        ..Default::default()
    };
    let _ = display_set_frame_buf(&fb);
    display_wait_vblank_start();
    // Now this buffer is on screen; the other one is free to paint into.
    std::mem::swap(&mut state.frame_fb, &mut state.fb_front);

    // Frame limiter. On hardware `sceDisplayWaitVblankStart` already paces the
    // loop, so this normally does nothing; it matters on Vita3K and any other
    // host where vblank returns early, because an unthrottled loop re-renders
    // the LCD far faster than 60 Hz and reads as flicker.
    let elapsed = now_micros().saturating_sub(now_us);
    if elapsed < FRAME_US {
        delay_micros((FRAME_US - elapsed) as u32);
    }
    state.frames += 1;
    state.last_frame_us = now_us;
    state.prev_buttons = buttons;
}

fn open_menu(state: &mut AppState) {
    state.menu_open = true;
    state.menu_page = MenuPage::Games;
    state.menu_index = 0;
    let last = state.cfg.last_game.clone();
    state.file_browser = Some(FileBrowser {
        cwd: GAMES_DIR.to_string(),
        entries: Vec::new(),
        index: 0,
    });
    if let Some(fb) = state.file_browser.as_mut() {
        refresh_browser(fb);
        select_in_browser(fb, &last);
    }
}

/// Highlight the entry `path` names when the browser is already showing its
/// directory. Keeps the cursor on the game that just exited instead of
/// dropping the user back at the top of a 152-entry list.
fn select_in_browser(browser: &mut FileBrowser, path: &str) {
    if path.is_empty() {
        return;
    }
    let (dir, name) = match path.rsplit_once('/') {
        Some(pair) => pair,
        None => ("", path),
    };
    if browser.cwd != dir {
        return;
    }
    if let Some(i) = browser
        .entries
        .iter()
        .position(|e| !e.is_dir && e.name == name)
    {
        browser.index = i;
    }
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
    browser.index = 0;
}

fn browser_items(browser: &FileBrowser) -> Vec<MenuEntry> {
    let mut items = Vec::new();
    if browser.cwd != GAMES_DIR {
        items.push(MenuEntry::new(ui_text::ENTRY_PARENT));
    }
    for e in browser.entries.iter() {
        // Names are shown verbatim: the embedded 16x16 CJK font covers the
        // GB2312 range, so "一中传奇.gam" no longer needs a "Game 03" alias.
        let prefix = if e.is_dir { "[目录] " } else { "" };
        let label = format!("{prefix}{}", e.name);
        items.push(if e.is_dir {
            MenuEntry::new(&label)
        } else {
            // Right-aligned size, like the launcher the layout follows.
            MenuEntry::with_value(&label, &ui_text::file_size(e.size))
        });
    }
    if items.is_empty() {
        items.push(MenuEntry::new(ui_text::NO_GAMES));
    }
    items
}

/// Details card for the highlighted row: what it is, which machine it will
/// run on, how big it is, whether a save exists and where it lives.
fn info_panel(state: &mut AppState, browser: &FileBrowser) -> InfoPanel {
    let offset = usize::from(browser.cwd != GAMES_DIR);
    let idx = state.menu_index;

    if offset == 1 && idx == 0 {
        let parent = Path::new(&browser.cwd)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| GAMES_DIR.to_string());
        return InfoPanel {
            title: ui_text::ENTRY_PARENT.trim_start_matches('.').trim().to_string(),
            fields: vec![(ui_text::FIELD_PATH.to_string(), parent)],
            primary: ui_text::BTN_OPEN.to_string(),
            empty: None,
        };
    }

    let Some(entry) = browser.entries.get(idx.saturating_sub(offset)) else {
        return InfoPanel::empty(ui_text::INFO_EMPTY);
    };

    if entry.is_dir {
        return InfoPanel {
            title: format!("[{}] {}", ui_text::INFO_DIR, entry.name),
            fields: vec![(ui_text::FIELD_PATH.to_string(), browser.cwd.clone())],
            primary: ui_text::BTN_OPEN.to_string(),
            empty: None,
        };
    }

    // Saves are per machine, not per cartridge: sram.bin/state.bin belong to
    // the game that was loaded last, so a save only exists for that one.
    let target = format!("{}/{}", browser.cwd, entry.name);
    let saved = state.cfg.last_game == target && state.save_state_present();
    let model_id = state.model().id.to_string();
    InfoPanel {
        title: entry.name.clone(),
        fields: vec![
            (ui_text::FIELD_MODEL.to_string(), model_id),
            (
                ui_text::FIELD_SIZE.to_string(),
                ui_text::file_size(entry.size),
            ),
            (
                ui_text::FIELD_SAVE.to_string(),
                if saved {
                    ui_text::SAVE_PRESENT
                } else {
                    ui_text::SAVE_MISSING
                }
                .to_string(),
            ),
            (ui_text::FIELD_PATH.to_string(), browser.cwd.clone()),
        ],
        primary: ui_text::BTN_START.to_string(),
        empty: None,
    }
}

/// Rows a single shoulder press skips; matches the list viewport
/// (`(CARD_H - HEAD_H - 8) / ROW_H` in the UI layout).
const LIST_PAGE: usize = 10;

fn handle_menu_input(state: &mut AppState, buttons: CtrlButtons) {
    if state.menu_page == MenuPage::Settings {
        handle_settings_input(state, buttons);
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

    let Some(browser) = state.file_browser.as_ref() else {
        return;
    };
    let items = browser_items(browser);
    let item_count = items.len();

    let up = buttons & SCE_CTRL_UP != 0;
    let down = buttons & SCE_CTRL_DOWN != 0;
    let confirm = buttons & SCE_CTRL_CROSS != 0;
    let cancel = buttons & SCE_CTRL_CIRCLE != 0;

    let nav = |idx: &mut usize, delta: i32, count: usize| {
        let total = count as i32;
        let next = (*idx as i32 + delta).rem_euclid(total.max(1));
        *idx = next as usize;
    };

    if up && prev & SCE_CTRL_UP == 0 {
        nav(&mut state.menu_index, -1, item_count);
    }
    if down && prev & SCE_CTRL_DOWN == 0 {
        nav(&mut state.menu_index, 1, item_count);
    }
    // Shoulders jump a whole page, like the launcher the layout follows.
    if buttons & SCE_CTRL_LTRIGGER != 0 && prev & SCE_CTRL_LTRIGGER == 0 {
        nav(&mut state.menu_index, -(LIST_PAGE as i32), item_count);
    }
    if buttons & SCE_CTRL_RTRIGGER != 0 && prev & SCE_CTRL_RTRIGGER == 0 {
        nav(&mut state.menu_index, LIST_PAGE as i32, item_count);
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
        }
    }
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
        let browser = state.file_browser.as_mut().unwrap();
        browser.cwd = parent;
        refresh_browser(browser);
        state.menu_index = 0;
        return;
    }

    let entry_idx = idx - offset;
    let Some(entry) = browser.entries.get(entry_idx) else {
        return;
    };
    let target = format!("{}/{}", browser.cwd, entry.name);
    if entry.is_dir {
        let browser = state.file_browser.as_mut().unwrap();
        browser.cwd = target;
        refresh_browser(browser);
        state.menu_index = 0;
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

fn render(state: &mut AppState) {
    let now_ms = now_micros() / 1000;

    if state.menu_open {
        // The menu owns the whole screen: no LCD decode, no blit, no ghosting
        // update. Skipping the LCD means nothing behind the panel can change
        // from one frame to the next, so the menu has no source of flicker.
        compose_menu(state);
    } else {
        // Fade duration is expressed in milliseconds on the core side; passing
        // the measured frame period keeps the trail equally smooth whether the
        // host runs at 60 Hz or drops frames.
        let dt_us = state.frame_dt_us.clamp(1_000, 200_000) as u32;
        state.emu.set_lcd_frame_dt_us(dt_us);
        let fb = &mut state.frame_fb;
        let mut lcd_buf = vec![0u16; 159 * 96];
        let ghost = ui_text::ghost_frames(state.cfg.ghosting);
        state.emu.render_lcd_with_orientation(&mut lcd_buf, ghost);
        blit_lcd(
            fb,
            &lcd_buf,
            state.cfg.landscape,
            state.cfg.scale as u8,
            state.cfg.render,
        );
        // Bezel: the LCD reads as a screen set into the machine, not a
        // rectangle floating on black. Drawn after the blit so the inner black
        // edge overlaps the panel by one pixel.
        let (bx, by, bw, bh) = lcd_rect(state.cfg.landscape, state.cfg.scale as u8);
        state
            .ui
            .draw_bezel(fb, bx, by, bw, bh);
        if state.keyboard_visible {
            state.ui.draw_keyboard(fb);
        }
    }

    let fb = &mut state.frame_fb;
    // Boot banner: proves which build is running and gives the user a hint
    // about the controls (the emulator has no on-screen chrome otherwise).
    if now_ms < 6000 {
        let msg = ui_text::banner(BUILD_TAG);
        let w = ui_helpers::text_width(&msg, 2) + 20;
        ui_helpers::fill_rect(fb, 8, 8, w, 34, 0xFF000000);
        ui_helpers::draw_text(fb, 18, 16, &msg, 0xFFFFC857, 2);
    }
    state.ui.draw_message(fb, now_ms);
}

/// Paint the menu over an opaque backdrop. Kept apart from [`render`] so the
/// menu path provably never touches the emulated LCD.
fn compose_menu(state: &mut AppState) {
    // Page contents are assembled *before* the framebuffer is borrowed: the
    // details panel reads the config and the file browser, which would clash
    // with the mutable borrow of `frame_fb` used for drawing.
    let fps = state.fps;
    let games = matches!(state.menu_page, MenuPage::Games).then(|| {
        let title = if state.running_game {
            ui_text::APP_NAME_PAUSED
        } else {
            ui_text::APP_NAME
        };
        // The browser is moved out for the duration of the call so the
        // details panel can reach the probe cache through `&mut AppState`.
        let browser = state.file_browser.take();
        let (items, info) = match browser.as_ref() {
            Some(b) => (browser_items(b), info_panel(state, b)),
            None => (Vec::new(), InfoPanel::empty(ui_text::INFO_EMPTY)),
        };
        state.file_browser = browser;
        (title.to_string(), items, info, state.menu_index)
    });
    let settings = matches!(state.menu_page, MenuPage::Settings).then(|| {
        let rows = settings_rows(&state.cfg, state.running_game);
        let selected = state.settings_index.min(rows.len().saturating_sub(1));
        (rows, selected)
    });

    let fb: &mut [u32] = &mut state.frame_fb;
    ui_helpers::fill_rect(
        fb,
        0,
        0,
        SCREEN_WIDTH as i32,
        SCREEN_HEIGHT as i32,
        ui_helpers::MENU_BG,
    );

    if let Some((title, items, info, index)) = games {
        let index = index.min(items.len().saturating_sub(1));
        let hint = ui_text::menu_hint(fps);
        state.ui.draw_home(fb, &title, &items, index, &info, &hint);
    } else if let Some((rows, selected)) = settings {
        state
            .ui
            .draw_settings(fb, ui_text::SETTINGS_TITLE, &rows, selected, ui_text::settings_hint());
    }
}

// ---------------------------------------------------------------------------
// Crash diagnostics
// ---------------------------------------------------------------------------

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

fn diag_begin() {
    let prev = fs::read_to_string(DIAG_FILE).ok();
    unsafe {
        DIAG_PREV = prev.filter(|t| !t.starts_with("clean"));
        DIAG_FRAME = 0;
        DIAG_LAST = "";
        DIAG_TICK = 0;
    }
}

fn diag_end() {
    let _ = fs::write(DIAG_FILE, "clean");
}

/// Record the stage the frame loop is entering, at most four times a second.
/// The point is that the file survives a hard abort, which prints nothing.
fn diag_mark(stage: &'static str) {
    unsafe {
        if stage == "input" {
            DIAG_FRAME = DIAG_FRAME.wrapping_add(1);
        }
        DIAG_LAST = stage;
        let now = now_micros();
        if now.wrapping_sub(DIAG_TICK) < 250_000 {
            return;
        }
        DIAG_TICK = now;
        let _ = fs::write(DIAG_FILE, format!("{stage} frame {}", DIAG_FRAME));
    }
}

// ---------------------------------------------------------------------------
// Audio pump thread
// ---------------------------------------------------------------------------

fn spawn_audio_pump(port: SceUID, ring: &'static AudioRing) {
    if port < 0 {
        return;
    }
    std::thread::Builder::new()
        .stack_size(16 * 1024)
        .spawn(move || {
            let mut block = vec![0f32; AUDIO_BLOCK_FRAMES * 2];
            loop {
                ring.pop_stereo_into(&mut block);
                if audio_out_output(port, block.as_ptr() as *const _) < 0 {
                    break; // port closed / fatal
                }
            }
        })
        .ok();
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
        diag_begin();
        let state = app_new();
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
            save_progress(state);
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

/// Where the emulated panel lands on screen: `(x, y, width, height)` in
/// pixels, centred, after applying the requested integer upscale. Shared by
/// the blit and the bezel so the frame is drawn around the picture that is
/// actually there.
fn lcd_rect(landscape: bool, scale_cfg: u8) -> (i32, i32, i32, i32) {
    let (lw, lh) = lcd_dims(landscape);
    let scale = (scale_cfg as usize).clamp(1, max_scale(landscape));
    let dw = (lw * scale) as i32;
    let dh = (lh * scale) as i32;
    let ox = (crate::vita::SCREEN_WIDTH as i32 - dw).max(0) / 2;
    let oy = (crate::vita::SCREEN_HEIGHT as i32 - dh).max(0) / 2;
    (ox, oy, dw, dh)
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn a_save_knows_which_game_wrote_it() {
        let bytes = encode_save("ux0:/data/bbkemu/games/B.gam", b"payload");
        let (owner, payload) = decode_save(&bytes).expect("header must round-trip");
        assert_eq!(owner, "ux0:/data/bbkemu/games/B.gam");
        assert_eq!(payload, b"payload");
    }

    #[test]
    fn a_save_written_before_the_header_existed_is_ignored() {
        // Old files are raw bincode; restoring them is what made a freshly
        // launched game exit on its first frame.
        assert!(decode_save(&[0x20, 0x00, 0x01, 0x02]).is_none());
        assert!(decode_save(b"BBKSV1").is_none(), "truncated header");
        let mut short = encode_save("a.gam", b"x");
        short[7] = 0xFF; // length longer than the file
        assert!(decode_save(&short).is_none());
    }

    #[test]
    fn another_games_save_is_not_applied() {
        let bytes = encode_save("ux0:/data/bbkemu/games/A.gam", b"payload");
        let (owner, _) = decode_save(&bytes).unwrap();
        assert_ne!(owner, "ux0:/data/bbkemu/games/B.gam");
        assert_eq!(owner, "ux0:/data/bbkemu/games/A.gam");
    }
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
            index: 0,
        }
    }

    #[test]
    fn exiting_a_game_lands_on_that_game_in_the_list() {
        let mut b = browser(
            "ux0:/data/bbkemu/games",
            &[("sub", true), ("A.gam", false), ("B.gam", false)],
        );
        select_in_browser(&mut b, "ux0:/data/bbkemu/games/B.gam");
        assert_eq!(b.index, 2, "cursor should sit on the game that just exited");
    }

    #[test]
    fn selection_ignores_other_directories_and_directories_themselves() {
        let mut b = browser("ux0:/data/bbkemu/games", &[("sub", true), ("A.gam", false)]);
        select_in_browser(&mut b, "ux0:/data/bbkemu/other/A.gam");
        assert_eq!(b.index, 0, "a path outside the shown directory moves nothing");
        select_in_browser(&mut b, "ux0:/data/bbkemu/games/sub");
        assert_eq!(b.index, 0, "a directory is not a game");
        select_in_browser(&mut b, "");
        assert_eq!(b.index, 0, "an empty last_game leaves the cursor alone");
    }
}

#[cfg(test)]
mod layout_tests {
    use super::{
        blit_lcd, lcd_dims, rgb565_to_argb, Emulator, ScreenFilter, SCREEN_HEIGHT, SCREEN_WIDTH,
    };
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
        blit_lcd(&mut fb, &lcd, true, 5, ScreenFilter::Dots);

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
        blit_lcd(&mut fb, &lcd, true, 5, ScreenFilter::Sharp);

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
        blit_lcd(&mut hard, &lcd, true, 5, ScreenFilter::Sharp);
        let mixed = (ox as usize..boundary)
            .chain(boundary..(ox as usize + 159 * 5))
            .filter(|x| {
                let g = rgb(hard[row * SCREEN_WIDTH + x]).1;
                g > ink_g + 4 && g < bg_g - 4
            })
            .count();
        assert_eq!(mixed, 0, "sharp should only ever show the two panel colours");

        let mut dots = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        blit_lcd(&mut dots, &lcd, true, 5, ScreenFilter::Dots);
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
        blit_lcd(&mut sharp, &lcd, true, 5, ScreenFilter::Sharp);
        blit_lcd(&mut dots, &lcd, true, 5, ScreenFilter::Dots);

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
        for filter in [ScreenFilter::Sharp, ScreenFilter::Dots] {
            let mut best = f64::MAX;
            for _ in 0..5 {
                blit_lcd(&mut fb, &lcd, true, 5, filter);
                let start = std::time::Instant::now();
                for _ in 0..50 {
                    blit_lcd(&mut fb, &lcd, true, 5, filter);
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
) {
    let (lw, lh) = lcd_dims(landscape);
    let (ox, oy, _dw, _dh) = lcd_rect(landscape, scale_cfg);
    let scale = (scale_cfg as usize).clamp(1, max_scale(landscape));
    let ox = ox as usize;
    let oy = oy as usize;

    fill_backdrop(fb, ox, oy, lw * scale, lh * scale);

    match filter {
        ScreenFilter::Sharp => blit_blocks(fb, lcd, lw, lh, ox, oy, scale, false),
        ScreenFilter::Dots => blit_blocks(fb, lcd, lw, lh, ox, oy, scale, true),
    }
}

/// The colour around the panel (the housing seen through the bezel).
const PANEL_BACKDROP: u32 = 0xFF1A_1A1A;

/// Clear only the housing around the panel.
///
/// Filling the whole 960x544 buffer would touch 2 MB every frame for the sake
/// of a 141k-pixel border; the picture itself repaints its own rectangle.
fn fill_backdrop(fb: &mut [u32], ox: usize, oy: usize, dw: usize, dh: usize) {
    let w = SCREEN_WIDTH;
    let h = SCREEN_HEIGHT;
    let oy = oy.min(h);
    let oy_end = (oy + dh).min(h);
    fb[..oy * w].fill(PANEL_BACKDROP);
    fb[oy_end * w..].fill(PANEL_BACKDROP);
    for y in oy..oy_end {
        let row = y * w;
        let left_end = (row + ox).min(row + w);
        fb[row..left_end].fill(PANEL_BACKDROP);
        let right_start = (row + ox + dw).min(row + w).max(left_end);
        fb[right_start..row + w].fill(PANEL_BACKDROP);
    }
}

/// Nearest-neighbour upscale: every source pixel becomes a solid `scale`×`scale`
/// square, optionally with a darkened one-pixel border that imitates the gaps
/// between real LCD segments.
fn blit_blocks(
    fb: &mut [u32],
    lcd: &[u16],
    lw: usize,
    lh: usize,
    ox: usize,
    oy: usize,
    scale: usize,
    dark_seams: bool,
) {
    for y in 0..lh {
        let src_row = &lcd[y * lw..(y + 1) * lw];
        let next_row = if y + 1 < lh {
            Some(&lcd[(y + 1) * lw..(y + 2) * lw])
        } else {
            None
        };
        for (x, px) in src_row.iter().enumerate() {
            let body = rgb565_to_argb(*px);
            // A cell border is not the background colour: it picks up a little
            // of the dots around it, which is what keeps a hard black/white
            // edge from looking like a cut-out square.
            let right = src_row
                .get(x + 1)
                .map(|p| rgb565_to_argb(*p))
                .unwrap_or(body);
            let down = next_row
                .and_then(|r| r.get(x))
                .map(|p| rgb565_to_argb(*p))
                .unwrap_or(body);
            let seam = shade(avg3(body, right, down), 4, 8);

            let dst_x = ox + x * scale;
            let top = oy + y * scale;
            for sy in 0..scale {
                let row = (top + sy) * SCREEN_WIDTH + dst_x;
                if row + scale <= fb.len() {
                    fb[row..row + scale].fill(body);
                }
            }
            if dark_seams && scale >= 3 {
                if x + 1 < lw {
                    for sy in 0..scale {
                        let p = (top + sy) * SCREEN_WIDTH + dst_x + scale - 1;
                        if p < fb.len() {
                            fb[p] = seam;
                        }
                    }
                }
                if y + 1 < lh {
                    let row = (top + scale - 1) * SCREEN_WIDTH + dst_x;
                    if row + scale <= fb.len() {
                        fb[row..row + scale].fill(seam);
                    }
                }
            }
        }
    }
}

/// Unpack RGB565 into the packed A8B8G8R8 word the display wants, expanding
/// each channel by bit replication so the panel colours survive exactly.
#[inline]
fn rgb565_to_argb(px: u16) -> u32 {
    let r = ((px >> 11) & 0x1F) as u32;
    let g = ((px >> 5) & 0x3F) as u32;
    let b = (px & 0x1F) as u32;
    let r8 = (r << 3) | (r >> 2);
    let g8 = (g << 2) | (g >> 4);
    let b8 = (b << 3) | (b >> 2);
    0xFF00_0000 | (b8 << 16) | (g8 << 8) | r8
}

/// Average three packed colours channel-wise.
#[inline]
fn avg3(a: u32, b: u32, c: u32) -> u32 {
    let ch = |x: u32, y: u32, z: u32| ((x & 0xFF) + (y & 0xFF) + (z & 0xFF)) / 3;
    let r = ch(a, b, c);
    let g = ch(a >> 8, b >> 8, c >> 8);
    let bl = ch(a >> 16, b >> 16, c >> 16);
    0xFF00_0000 | (bl << 16) | (g << 8) | r
}

/// `p * num / den` on every channel, keeping alpha.
#[inline]
fn shade(p: u32, num: u32, den: u32) -> u32 {
    let ch = |shift: u32| (((p >> shift) & 0xFF) * num / den) & 0xFF;
    0xFF00_0000 | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}
#[cfg(test)]
mod preview_tests {
    use super::*;
    use crate::input_map::touch_keyboard;
    use bbkemu_core::model::MODEL_4980;
    use crate::ui::{InfoPanel, MenuEntry, Ui};

    /// Which upscale the previews should use; `BBKEMU_FILTER` picks a mode,
    /// default is what a fresh install runs.
    fn preview_filter() -> ScreenFilter {
        match std::env::var("BBKEMU_FILTER").ok().as_deref() {
            Some("dots") => ScreenFilter::Dots,
            _ => ScreenFilter::Sharp,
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
        ui::fill_rect(&mut fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, ui::MENU_BG);

        let games = sample_games();
        let items: Vec<MenuEntry> = games
            .iter()
            .map(|(name, size)| MenuEntry::with_value(name, &ui_text::file_size(*size)))
            .collect();
        let selected = 3.min(items.len().saturating_sub(1));
        let (title, size) = games.get(selected).cloned().unwrap_or_default();
        let info = InfoPanel {
            title,
            fields: vec![
                (ui_text::FIELD_MODEL.to_string(), "a4980".to_string()),
                (ui_text::FIELD_SIZE.to_string(), ui_text::file_size(size)),
                (ui_text::FIELD_SAVE.to_string(), ui_text::SAVE_MISSING.to_string()),
                (ui_text::FIELD_PATH.to_string(), GAMES_DIR.to_string()),
            ],
            primary: ui_text::BTN_START.to_string(),
            empty: None,
        };

        let ui = Ui::new(&touch_keyboard());
        ui.draw_home(&mut fb, ui_text::APP_NAME, &items, selected, &info, &ui_text::menu_hint(60.0));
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
        let cfg = Config::default();
        let rows = settings_rows(&cfg, true);
        let selected: usize = std::env::var("BBKEMU_SEL")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2);
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        let ui = Ui::new(&touch_keyboard());
        ui::fill_rect(&mut fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, ui::MENU_BG);
        ui.draw_settings(
            &mut fb,
            ui_text::SETTINGS_TITLE,
            &rows,
            selected,
            ui_text::settings_hint(),
        );
        write_ppm(&path, &fb);
    }

    /// Soft keyboard preview: checks that the Chinese key captions fit inside
    /// their 57x21 px cells (a label wider than its key would bleed into the
    /// neighbour and look like a layout bug).
    #[test]
    #[ignore = "writes a preview image; needs BBKEMU_PREVIEW"]
    fn preview_keyboard_screen() {
        let Ok(path) = std::env::var("BBKEMU_PREVIEW") else {
            return;
        };
        let mut fb = vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        ui::fill_rect(&mut fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, ui::MENU_BG);
        let ui = Ui::new(&touch_keyboard());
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
        for _ in 0..frames {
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
        blit_lcd(&mut fb, &lcd, true, scale, preview_filter());
        let (bx, by, bw, bh) = lcd_rect(true, scale);
        Ui::new(&touch_keyboard()).draw_bezel(&mut fb, bx, by, bw, bh);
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
        blit_lcd(&mut fb, &buf, true, 5, preview_filter());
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
const SET_GHOSTING: usize = 2;
const SET_SCREEN: usize = 3;
const SET_RENDER: usize = 4;
const SET_MODEL: usize = 5;
const SET_CPU: usize = 6;
const SET_TIMER: usize = 7;
const SET_KEY_REPEAT: usize = 8;
const SET_CHEATS: usize = 9;
const SET_KEYBOARD: usize = 10;

/// 设置行的标题（中文）。顺序与 `SET_*` 常量一致。
const SETTING_LABELS: [&str; 11] = [
    "缩放",       // Scale
    "主题",       // Theme
    "残影",       // Ghosting
    "屏幕",       // Screen
    "画面",       // Upscale filter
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
    let ghosts: Vec<String> = (0..4).map(|l| ui_text::ghost_level(l).to_string()).collect();
    let screens = vec![
        ui_text::screen(true).to_string(),
        ui_text::screen(false).to_string(),
    ];
    let renders: Vec<String> = config::ScreenFilter::ALL
        .iter()
        .map(|f| f.label().to_string())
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
        act += 1;
    }
    rows.push(Row::action("返回", desc[act], "返回列表"));
    rows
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
    state.emu.set_cpu_rate(state.cfg.cpu_rate);
    state.emu.set_timer_rate(state.cfg.timer_rate);
    state.emu.set_key_repeat_interval(state.cfg.key_repeat_ms);
    state.cfg.save();
}

fn restart_game(state: &mut AppState) {
    let path = state.cfg.last_game.clone();
    if path.is_empty() {
        state.ui.set_message(ui_text::MSG_NO_GAME, now_micros() / 1000);
        return;
    }
    match load_game(state, &path) {
        Ok(()) => {
            state.menu_page = MenuPage::Games;
            state.ui.set_message(ui_text::MSG_RESTARTED, now_micros() / 1000);
        }
        Err(e) => state.ui.set_message(&truncate_chars(&e, 40), now_micros() / 1000),
    }
}

fn handle_settings_input(state: &mut AppState, buttons: CtrlButtons) {
    let rows = settings_rows(&state.cfg, state.running_game);
    if rows.is_empty() {
        return;
    }
    let count = rows.len();
    let back = count - 1;
    let restart = if state.running_game { Some(count - 2) } else { None };
    let quit = if state.running_game { Some(count - 3) } else { None };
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

    let delta = if edge(SCE_CTRL_LEFT) {
        -1
    } else if edge(SCE_CTRL_RIGHT) || edge(SCE_CTRL_CROSS) {
        1
    } else {
        0
    };
    if delta == 0 {
        return;
    }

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
        SET_MODEL => {
            // The model is baked into the machine at construction time, so a
            // change only takes effect after the game is reloaded.
            state.cfg.model = state.cfg.model.cycle(delta);
            state.cfg.save();
            if state.running_game {
                restart_game(state);
            }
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
        _ if Some(idx) == restart => restart_game(state),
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
        let mut cfg = Config::default();
        cfg.scale = 4;
        cfg.ghosting = 0;
        cfg.landscape = false;
        let rows = settings_rows(&cfg, false);
        assert_eq!(rows[SET_SCALE].label, "缩放");
        assert_eq!(rows[SET_SCALE].value, "4倍");
        assert_eq!(rows[SET_GHOSTING].value, "关");
        assert_eq!(rows[SET_SCREEN].value, "竖屏");
        assert_eq!(rows[SET_THEME].value, "灰");
        assert_eq!(rows[SET_CPU].value, "1倍");
        assert_eq!(rows[SET_MODEL].value, "自动");
        assert_eq!(rows[SET_TIMER].value, "1倍");
        assert_eq!(rows[SET_KEY_REPEAT].value, "关");
        assert_eq!(rows[SET_CHEATS].value, "关");
        assert_eq!(rows[SET_KEYBOARD].value, "关");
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
                "主题",
                "残影",
                "屏幕",
                "画面",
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
    use super::ProbeCache;

    /// The menu asks for both answers on every frame. Probing once and then
    /// serving the memo is what keeps `stat` out of the render loop (and the
    /// console free of `Missing file ...` walls).
    #[test]
    fn probes_run_once_until_invalidated() {
        let mut cache = ProbeCache::default();
        assert_eq!(cache.probes, 0);

        let first = cache.a4988();
        let saved_first = cache.save("ux0:/data/bbkemu/games/x.gam");
        assert_eq!(cache.probes, 2, "each answer must come from one stat");

        for _ in 0..100 {
            assert_eq!(cache.a4988(), first);
            assert_eq!(cache.save("ux0:/data/bbkemu/games/x.gam"), saved_first);
        }
        assert_eq!(cache.probes, 2, "repeated frames must not stat again");

        // Loading a different game can create or drop the save, so that one
        // answer is dropped - the firmware answer must survive.
        cache.forget_save();
        cache.a4988();
        assert_eq!(cache.probes, 2, "firmware probe was repeated");
        cache.save("ux0:/data/bbkemu/games/x.gam");
        assert_eq!(cache.probes, 3, "save probe was not refreshed");
    }
}
