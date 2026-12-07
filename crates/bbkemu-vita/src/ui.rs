//! Software rasterized UI drawn into the 960x544 ABGR framebuffer (Deck 3):
//! console navigation rail, hardware-sprite hint/action bars, cartridge
//! inspector cards, unified 4-slot save cards with live LCD preview, 6x2
//! value-pill settings grid with live description banner, docked 60-key BBK
//! 4988 keyboard, and non-overlapping fullscreen hint bar.

use bbkemu_core::font_data::FONT_DATA;
use bbkemu_core::input::BbkKey;

use crate::cjk_font;
use crate::input_map::TouchKey;
use crate::latin_font;
use crate::sprites::{sprite_data, BtnSprite};
use crate::text;
use crate::vita::{SCREEN_HEIGHT, SCREEN_WIDTH};

/// ABGR pixel used by sceDisplay (SCE_DISPLAY_PIXEL_FORMAT_A8B8G8R8).
#[inline(always)]
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    (a as u32) << 24 | (b as u32) << 16 | (g as u32) << 8 | (r as u32)
}

// --- palette ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkinPalette {
    pub menu_bg: u32,
    pub panel_backdrop: u32,
    pub bar_bg: u32,
    pub panel_bg: u32,
    pub panel_head: u32,
    pub rail_bg: u32,
    pub line: u32,
    pub line_hi: u32,
    pub track: u32,
    pub menu_sel: u32,
    pub menu_sel_hi: u32,
    pub on_sel: u32,
    pub on_sel_sub: u32,
    pub sel_chip_bg: u32,
    pub sel_chip_ink: u32,
    pub saved_bg: u32,
    pub saved_ink: u32,
    pub saved_line: u32,
    pub green: u32,
    pub primary: u32,
    pub primary_hi: u32,
    pub accent: u32,
    pub on_primary: u32,
    pub text_main: u32,
    pub text_dim: u32,
    pub badge_bg: u32,
    pub keyboard_bg: u32,
    pub keyboard_key: u32,
    pub keyboard_key_pressed: u32,
    pub kbd_fn: u32,
    pub kbd_sys: u32,
    pub kbd_key_line: u32,
    pub kbd_act_bg: u32,
    pub kbd_act_ink: u32,
    pub kbd_dir_bg: u32,
    pub kbd_dir_ink: u32,
    pub kbd_dir_line: u32,
}

/// Command Deck — deep slate chrome, ocean-blue selection, emerald primary, warm amber accent.
pub const DECK: SkinPalette = SkinPalette {
    menu_bg: rgba(16, 19, 24, 255),
    panel_backdrop: rgba(20, 23, 28, 255),
    bar_bg: rgba(23, 27, 34, 255),
    panel_bg: rgba(30, 35, 44, 255),
    panel_head: rgba(38, 44, 55, 255),
    rail_bg: rgba(25, 30, 38, 255),
    line: rgba(53, 61, 75, 255),
    line_hi: rgba(72, 84, 104, 255),
    track: rgba(37, 43, 53, 255),
    menu_sel: rgba(33, 76, 109, 255),
    menu_sel_hi: rgba(49, 104, 145, 255),
    on_sel: rgba(238, 243, 248, 255),
    on_sel_sub: rgba(190, 210, 228, 255),
    sel_chip_bg: rgba(22, 53, 77, 255),
    sel_chip_ink: rgba(155, 224, 142, 255),
    saved_bg: rgba(25, 43, 36, 255),
    saved_ink: rgba(130, 207, 106, 255),
    saved_line: rgba(43, 77, 62, 255),
    green: rgba(118, 196, 92, 255),
    primary: rgba(36, 102, 67, 255),
    primary_hi: rgba(48, 130, 87, 255),
    accent: rgba(230, 184, 92, 255),
    on_primary: rgba(238, 246, 241, 255),
    text_main: rgba(232, 237, 244, 255),
    text_dim: rgba(146, 155, 169, 255),
    badge_bg: rgba(25, 43, 36, 255),
    keyboard_bg: rgba(22, 26, 33, 255),
    keyboard_key: rgba(48, 55, 68, 255),
    keyboard_key_pressed: rgba(33, 76, 109, 255),
    kbd_fn: rgba(37, 43, 53, 255),
    kbd_sys: rgba(25, 29, 36, 255),
    kbd_key_line: rgba(60, 69, 85, 255),
    kbd_act_bg: rgba(38, 44, 55, 255),
    kbd_act_ink: rgba(230, 184, 92, 255),
    kbd_dir_bg: rgba(33, 72, 102, 255),
    kbd_dir_ink: rgba(236, 243, 249, 255),
    kbd_dir_line: rgba(49, 100, 140, 255),
};

/// Paper — clean ivory paper sheet with fresh coral-red selection/primary and soft blush-coral badges.
pub const PAPER: SkinPalette = SkinPalette {
    menu_bg: rgba(246, 244, 239, 255),
    panel_backdrop: rgba(237, 234, 226, 255),
    bar_bg: rgba(251, 250, 246, 255),
    panel_bg: rgba(253, 252, 249, 255),
    panel_head: rgba(240, 237, 229, 255),
    rail_bg: rgba(242, 239, 232, 255),
    line: rgba(216, 211, 198, 255),
    line_hi: rgba(181, 174, 158, 255),
    track: rgba(227, 223, 212, 255),
    menu_sel: rgba(216, 82, 72, 255),
    menu_sel_hi: rgba(190, 63, 54, 255),
    on_sel: rgba(255, 255, 255, 255),
    on_sel_sub: rgba(255, 235, 232, 255),
    sel_chip_bg: rgba(179, 57, 48, 255),
    sel_chip_ink: rgba(255, 255, 255, 255),
    saved_bg: rgba(252, 235, 233, 255),
    saved_ink: rgba(204, 68, 58, 255),
    saved_line: rgba(240, 190, 187, 255),
    green: rgba(216, 82, 72, 255),
    primary: rgba(216, 82, 72, 255),
    primary_hi: rgba(190, 63, 54, 255),
    accent: rgba(208, 72, 62, 255),
    on_primary: rgba(255, 255, 255, 255),
    text_main: rgba(34, 36, 41, 255),
    text_dim: rgba(110, 106, 97, 255),
    badge_bg: rgba(252, 235, 233, 255),
    keyboard_bg: rgba(251, 250, 246, 255),
    keyboard_key: rgba(238, 235, 226, 255),
    keyboard_key_pressed: rgba(216, 82, 72, 255),
    kbd_fn: rgba(229, 225, 214, 255),
    kbd_sys: rgba(245, 243, 237, 255),
    kbd_key_line: rgba(213, 208, 195, 255),
    kbd_act_bg: rgba(249, 229, 227, 255),
    kbd_act_ink: rgba(196, 62, 52, 255),
    kbd_dir_bg: rgba(247, 225, 223, 255),
    kbd_dir_ink: rgba(191, 59, 49, 255),
    kbd_dir_line: rgba(232, 180, 175, 255),
};

/// Pocket LCD — deep phosphor terminal green shell with softened luminous green ink.
pub const POCKET: SkinPalette = SkinPalette {
    menu_bg: rgba(9, 20, 13, 255),
    panel_backdrop: rgba(7, 16, 10, 255),
    bar_bg: rgba(12, 27, 18, 255),
    panel_bg: rgba(16, 34, 23, 255),
    panel_head: rgba(22, 46, 31, 255),
    rail_bg: rgba(13, 29, 19, 255),
    line: rgba(42, 84, 58, 255),
    line_hi: rgba(61, 120, 83, 255),
    track: rgba(21, 46, 31, 255),
    menu_sel: rgba(29, 64, 42, 255),
    menu_sel_hi: rgba(46, 99, 66, 255),
    on_sel: rgba(228, 247, 220, 255),
    on_sel_sub: rgba(180, 217, 170, 255),
    sel_chip_bg: rgba(18, 43, 28, 255),
    sel_chip_ink: rgba(168, 224, 144, 255),
    saved_bg: rgba(19, 43, 29, 255),
    saved_ink: rgba(156, 212, 132, 255),
    saved_line: rgba(41, 84, 57, 255),
    green: rgba(156, 212, 132, 255),
    primary: rgba(36, 82, 54, 255),
    primary_hi: rgba(49, 110, 73, 255),
    accent: rgba(166, 220, 142, 255),
    on_primary: rgba(230, 247, 223, 255),
    text_main: rgba(212, 240, 200, 255),
    text_dim: rgba(123, 166, 132, 255),
    badge_bg: rgba(19, 43, 29, 255),
    keyboard_bg: rgba(11, 25, 16, 255),
    keyboard_key: rgba(28, 60, 40, 255),
    keyboard_key_pressed: rgba(29, 64, 42, 255),
    kbd_fn: rgba(21, 46, 31, 255),
    kbd_sys: rgba(13, 29, 19, 255),
    kbd_key_line: rgba(42, 84, 58, 255),
    kbd_act_bg: rgba(23, 51, 34, 255),
    kbd_act_ink: rgba(166, 220, 142, 255),
    kbd_dir_bg: rgba(31, 69, 45, 255),
    kbd_dir_ink: rgba(228, 247, 220, 255),
    kbd_dir_line: rgba(49, 105, 70, 255),
};

/// Aurora — violet-night surfaces with deep indigo selection, softened indigo primary, and aurora cyan accents.
pub const AURORA: SkinPalette = SkinPalette {
    menu_bg: rgba(14, 16, 28, 255),
    panel_backdrop: rgba(11, 13, 23, 255),
    bar_bg: rgba(19, 22, 38, 255),
    panel_bg: rgba(25, 29, 48, 255),
    panel_head: rgba(33, 38, 62, 255),
    rail_bg: rgba(21, 25, 43, 255),
    line: rgba(53, 60, 94, 255),
    line_hi: rgba(75, 84, 130, 255),
    track: rgba(33, 38, 61, 255),
    menu_sel: rgba(51, 48, 99, 255),
    menu_sel_hi: rgba(75, 71, 138, 255),
    on_sel: rgba(240, 241, 251, 255),
    on_sel_sub: rgba(197, 199, 232, 255),
    sel_chip_bg: rgba(33, 31, 69, 255),
    sel_chip_ink: rgba(123, 219, 232, 255),
    saved_bg: rgba(24, 38, 59, 255),
    saved_ink: rgba(115, 210, 224, 255),
    saved_line: rgba(44, 70, 105, 255),
    green: rgba(102, 206, 220, 255),
    primary: rgba(76, 80, 186, 255),
    primary_hi: rgba(98, 102, 212, 255),
    accent: rgba(162, 176, 240, 255),
    on_primary: rgba(242, 243, 252, 255),
    text_main: rgba(235, 237, 250, 255),
    text_dim: rgba(149, 155, 191, 255),
    badge_bg: rgba(24, 38, 59, 255),
    keyboard_bg: rgba(19, 22, 38, 255),
    keyboard_key: rgba(42, 47, 76, 255),
    keyboard_key_pressed: rgba(51, 48, 99, 255),
    kbd_fn: rgba(32, 37, 61, 255),
    kbd_sys: rgba(21, 24, 41, 255),
    kbd_key_line: rgba(56, 63, 99, 255),
    kbd_act_bg: rgba(34, 39, 66, 255),
    kbd_act_ink: rgba(162, 176, 240, 255),
    kbd_dir_bg: rgba(50, 47, 97, 255),
    kbd_dir_ink: rgba(238, 240, 251, 255),
    kbd_dir_line: rgba(74, 70, 135, 255),
};

#[allow(dead_code)]
pub const SKINS: [SkinPalette; 4] = [DECK, PAPER, POCKET, AURORA];

fn luminance(c: u32) -> f32 {
    fn channel(v: u32) -> f32 {
        let s = (v & 0xFF) as f32 / 255.0;
        s * s
    }
    0.2126 * channel(c) + 0.7152 * channel(c >> 8) + 0.0722 * channel(c >> 16)
}

pub fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

pub const MIN_CONTRAST: f32 = 3.0;

pub fn legible(bg: u32, want: u32, fallback: u32) -> u32 {
    if contrast(bg, want) >= MIN_CONTRAST {
        want
    } else {
        fallback
    }
}

#[allow(dead_code)]
pub const MENU_BG: u32 = DECK.menu_bg;
#[allow(dead_code)]
pub const MENU_SEL: u32 = DECK.menu_sel;
#[allow(dead_code)]
pub const ACCENT: u32 = DECK.accent;
#[allow(dead_code)]
pub const TEXT_MAIN: u32 = DECK.text_main;
#[allow(dead_code)]
pub const TEXT_DIM: u32 = DECK.text_dim;

// --- geometry (Deck 3 · 960x544) -------------------------------------------

pub const RAIL_W: i32 = 58;
pub const TOP_H: i32 = 46;
pub const BOTTOM_H: i32 = 48;
const PAD: i32 = 16;
const CELL: i32 = 42;
const CELL_R: i32 = 10;
const CELL_GAP: i32 = 8;
const CELL_TOP: i32 = 44;
const RAIL_RETURN_Y: i32 = SCREEN_HEIGHT as i32 - 54;

const DETAIL_W: i32 = 320;
const CONTENT_TOP: i32 = TOP_H + 12;
const CONTENT_BOTTOM: i32 = SCREEN_HEIGHT as i32 - BOTTOM_H - 10;

pub const ROW_HEIGHT: i32 = ROW_H;
const ROW_H: i32 = 40;
const ROW_R: i32 = 9;
const DOT_D: i32 = 8;
const DOT_R: i32 = 4;
const SCROLL_W: i32 = 6;

const PILL_H: i32 = 32;
const PILL_R: i32 = 16;
const CHIP_H: i32 = 28;
const CHIP_R: i32 = 14;
const CHIP_PAD: i32 = 12;

/// Settings 7x2 card grid (up to 14 choice rows) + description/session banner.
const MAX_SETTINGS_CARDS: usize = 14;
const GRID_CARD_H: i32 = 44;
const GRID_GAP_X: i32 = 14;
const GRID_GAP_Y: i32 = 8;
const DESC_BANNER_Y: i32 = CONTENT_TOP + 7 * (GRID_CARD_H + GRID_GAP_Y) + 6;
const DESC_BANNER_H: i32 = 48;

/// Save 4-card vertical stack.
const SAVE_CARD_H: i32 = 96;
const SAVE_CARD_GAP: i32 = 11;

/// Non-overlapping fullscreen bottom hardware hint bar (`y = 504..536`).
pub const FULLSCREEN_BAR_Y: i32 = 504;
pub const FULLSCREEN_BAR_H: i32 = 32;

const KEY_R: i32 = 6;
const TOAST_R: i32 = 16;

/// Rows the game list viewport shows at once (10 rows at 40px).
pub fn list_rows() -> usize {
    (((CONTENT_BOTTOM - CONTENT_TOP) / ROW_H).max(1)) as usize
}

pub fn list_window(len: usize, selected: usize) -> (usize, usize) {
    list_window_at(len, selected, None)
}

pub fn list_window_at(len: usize, selected: usize, scroll_first: Option<usize>) -> (usize, usize) {
    let visible = list_rows().max(1);
    let rows = len.min(visible);
    if len <= visible {
        return (0, rows);
    }
    let max_first = len - visible;
    let first = match scroll_first {
        Some(f) => f.min(max_first),
        None => selected.saturating_sub(visible / 2).min(max_first),
    };
    (first, rows)
}

pub fn wrap_text(text: &str, max_px: i32, scale: u32) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut used = 0;
    for (i, c) in text.char_indices() {
        let a = advance(c, scale);
        if used > 0 && used + a > max_px {
            lines.push(&text[start..i]);
            start = i;
            used = 0;
        }
        used += a;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn chip_width(label: &str) -> i32 {
    text_width(label, 2) + 2 * CHIP_PAD
}

fn sprite_pill_width(sp: BtnSprite, label: &str) -> i32 {
    let sd = sprite_data(sp, false);
    8 + sd.w + 7 + text_width(label, 2) + 14
}

// --- interactive hit-test enums --------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pill {
    Primary,
    Settings,
    Save,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavePill {
    Back,
    Write,
    Load,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionBtn {
    Restart,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptStripHit {
    Chip(usize),
    Prev,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KbdShortcut {
    ToggleKeyboard,
    OpenMenu,
    OpenSaves,
    TogglePerfHud,
}

// --- page models -----------------------------------------------------------

pub struct SettingRow {
    pub label: String,
    pub value: String,
    pub desc: String,
    pub options: Vec<String>,
    pub current: Option<usize>,
    #[allow(dead_code)]
    pub cta: &'static str,
}

impl SettingRow {
    pub fn action(label: &str, desc: impl Into<String>, cta: &'static str) -> Self {
        SettingRow {
            label: label.to_string(),
            value: String::new(),
            desc: desc.into(),
            options: Vec::new(),
            current: None,
            cta,
        }
    }

    pub fn choice(label: &str, value: String, desc: impl Into<String>, options: Vec<String>) -> Self {
        let current = options.iter().position(|o| *o == value);
        SettingRow {
            label: label.to_string(),
            value,
            desc: desc.into(),
            options,
            current,
            cta: "",
        }
    }
}

#[derive(Clone)]
pub struct MenuEntry {
    pub label: String,
    pub value: Option<String>,
    pub saved: bool,
    pub running: bool,
}

impl MenuEntry {
    pub fn new(label: &str) -> Self {
        Self {
            label: label.to_string(),
            value: None,
            saved: false,
            running: false,
        }
    }

    pub fn with_value(label: &str, value: &str) -> Self {
        Self {
            label: label.to_string(),
            value: Some(value.to_string()),
            saved: false,
            running: false,
        }
    }

    #[allow(dead_code)]
    pub fn with_save(mut self) -> Self {
        self.saved = true;
        self
    }

    pub fn with_running(mut self, running: bool) -> Self {
        self.running = running;
        self
    }
}

#[derive(Clone, Default)]
pub struct InfoPanel {
    pub title: String,
    pub fields: Vec<(String, String)>,
    pub primary: String,
    pub empty: Option<String>,
    /// Rich Deck 3 cartridge inspector metadata (populated for `.gam` files).
    pub model_tag: String,
    pub running: bool,
    pub subtitle: String,
    pub slot_occupied: Option<[bool; 4]>,
    pub sram_present: bool,
    /// Optional top-right `[START] 返回 <title>` header pill when a game is active.
    pub resume_banner: Option<String>,
    /// Whether the highlighted row is a `.gam` file that supports opening Save page.
    pub can_open_saves: bool,
}

impl InfoPanel {
    pub fn empty(message: &str) -> Self {
        Self {
            empty: Some(message.to_string()),
            ..Default::default()
        }
    }
}

#[derive(Clone)]
pub struct SaveCard {
    pub code: String,
    pub title: String,
    pub badge: String,
    pub subtitle: String,
    pub size_text: String,
    pub note: String,
    pub desc: String,
    pub occupied: bool,
    pub writable: bool,
}

pub struct Ui {
    pub keyboard: Vec<(TouchKey, bool)>,
    pub skin: SkinPalette,
    pub active_game_title: String,
    pub fps_hint: u32,
    message: Option<(String, u64)>,
}

fn clean_game_title(raw: &str) -> &str {
    raw.strip_suffix(".gam")
        .or_else(|| raw.strip_suffix(".GAM"))
        .unwrap_or(raw)
}

/// Home bottom-right pill layout: returns `(by, primary_rect, settings_rect, save_rect)`.
fn home_pill_rects(
    primary: &str,
    show_save: bool,
) -> (i32, Option<(i32, i32)>, (i32, i32), Option<(i32, i32)>) {
    let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
    let mut right = SCREEN_WIDTH as i32 - PAD;

    let primary_rect = if primary.is_empty() {
        None
    } else {
        let pw = sprite_pill_width(BtnSprite::Cross, primary);
        let px = (right - pw).max(RAIL_W + 4);
        right = px - 8;
        Some((px, pw))
    };

    let sw = sprite_pill_width(BtnSprite::Triangle, text::BTN_SETTINGS);
    let sx = (right - sw).max(RAIL_W + 4);
    right = sx - 8;

    let save_rect = if show_save {
        let qw = sprite_pill_width(BtnSprite::Square, text::BTN_SAVE_SHORT);
        let qx = (right - qw).max(RAIL_W + 4);
        Some((qx, qw))
    } else {
        None
    };

    (by, primary_rect, (sx, sw), save_rect)
}

/// Save page bottom-right pill layout: returns `(by, back_rect, write_rect, load_rect)`.
fn save_pill_rects(
    can_write: bool,
    write_occupied: bool,
    can_load: bool,
) -> (i32, (i32, i32), Option<(i32, i32)>, Option<(i32, i32)>) {
    let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
    let mut right = SCREEN_WIDTH as i32 - PAD;

    let load_rect = if can_load {
        let lw = sprite_pill_width(BtnSprite::Cross, text::BTN_LOAD_SLOT);
        let lx = right - lw;
        right = lx - 8;
        Some((lx, lw))
    } else {
        None
    };

    let write_rect = if can_write {
        let label = if write_occupied {
            text::BTN_OVERWRITE_SLOT
        } else {
            text::BTN_WRITE_SLOT
        };
        let ww = sprite_pill_width(BtnSprite::Square, label);
        let wx = right - ww;
        right = wx - 8;
        Some((wx, ww))
    } else {
        None
    };

    let bw = sprite_pill_width(BtnSprite::Circle, text::BTN_BACK);
    let bx = right - bw;
    (by, (bx, bw), write_rect, load_rect)
}

/// Top-right `[START] 返回 <title>` header pill rect when `resume_label` is non-empty.
fn header_resume_rect(resume_label: &str, counter: &str) -> Option<(i32, i32, i32, i32)> {
    if resume_label.is_empty() {
        return None;
    }
    let counter_box_w = if counter.is_empty() {
        0
    } else {
        text_width(counter, 2) + 22 + 10
    };
    let sd = sprite_data(BtnSprite::Start, true);
    let clipped = clip_text(resume_label, 180, 2);
    let pw = 8 + sd.w + 6 + text_width(clipped, 2) + 12;
    let ph = 28;
    let px = SCREEN_WIDTH as i32 - PAD - counter_box_w - pw;
    let py = (TOP_H - ph) / 2;
    Some((px, py, pw, ph))
}

/// Right-hand 4-slot matrix cell rects `(x, y, w, h)` on the Home page.
fn home_slot_matrix_rects() -> [(i32, i32, i32, i32); 4] {
    let col_left = SCREEN_WIDTH as i32 - DETAIL_W + 14;
    let card_w = DETAIL_W - 28;
    let inner_x = col_left + 10;
    let inner_w = card_w - 20;
    let gap = 6;
    let cell_w = (inner_w - 3 * gap) / 4;
    let cell_y = CONTENT_TOP + 114 + 10 + 34;
    let cell_h = 46;
    let mut out = [(0, 0, 0, 0); 4];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = (inner_x + i as i32 * (cell_w + gap), cell_y, cell_w, cell_h);
    }
    out
}

/// Session action buttons (`重新开始` / `结束游戏`) inside the Settings description banner.
fn settings_session_rects() -> ((i32, i32, i32, i32), (i32, i32, i32, i32)) {
    let right = SCREEN_WIDTH as i32 - PAD - 12;
    let bh = 30;
    let by = DESC_BANNER_Y + (DESC_BANNER_H - bh) / 2;
    let qw = text_width(text::BTN_QUIT_GAME, 2) + 24;
    let qx = right - qw;
    let rw = text_width(text::BTN_RESTART_GAME, 2) + 24;
    let rx = qx - 8 - rw;
    ((rx, by, rw, bh), (qx, by, qw, bh))
}

impl Ui {
    pub fn new(keys: &[TouchKey]) -> Self {
        Self {
            keyboard: keys.iter().map(|k| (*k, false)).collect(),
            skin: DECK,
            active_game_title: String::new(),
            fps_hint: 60,
            message: None,
        }
    }

    pub fn set_message(&mut self, msg: &str, now_ms: u64) {
        self.message = Some((msg.to_string(), now_ms));
    }

    #[allow(dead_code)]
    pub fn clear_message(&mut self) {
        self.message = None;
    }

    #[cfg(test)]
    pub fn message_text(&self) -> Option<&str> {
        self.message.as_ref().map(|(m, _)| m.as_str())
    }

    pub fn mark_pressed(&mut self, key: BbkKey, pressed: bool) {
        for (k, down) in self.keyboard.iter_mut() {
            if k.key == key {
                *down = pressed;
            }
        }
    }

    pub fn clear_pressed(&mut self) {
        for (_, down) in self.keyboard.iter_mut() {
            *down = false;
        }
    }

    // -- hardware button sprite helpers -------------------------------------

    pub fn draw_sprite(&self, fb: &mut [u32], sp: BtnSprite, x: i32, y: i32, compact: bool) -> i32 {
        let sd = sprite_data(sp, compact);
        for oy in 0..sd.h {
            let row = (oy * sd.w) as usize;
            for ox in 0..sd.w {
                let idx = sd.idx[row + ox as usize] as usize;
                if idx == 0 {
                    continue;
                }
                let abgr = sd.pal[idx];
                let alpha = (abgr >> 24) & 0xFF;
                blend_pixel(fb, x + ox, y + oy, abgr, alpha);
            }
        }
        x + sd.w
    }

    fn draw_sprite_hint(&self, fb: &mut [u32], x: i32, center_y: i32, sprites: &[BtnSprite], compact: bool, label: &str) -> i32 {
        let mut cur = x;
        for &sp in sprites {
            let sd = sprite_data(sp, compact);
            self.draw_sprite(fb, sp, cur, center_y - sd.h / 2, compact);
            cur += sd.w + 3;
        }
        cur += 3;
        draw_text(fb, cur, center_y - 8, label, self.skin.text_dim, 2)
    }

    fn draw_sprite_pill(
        &self,
        fb: &mut [u32],
        x: i32,
        y: i32,
        sp: BtnSprite,
        label: &str,
        primary: bool,
    ) -> i32 {
        let sk = self.skin;
        let w = sprite_pill_width(sp, label);
        let (border, body, ink) = if primary {
            (sk.primary_hi, sk.primary, sk.on_primary)
        } else {
            (sk.line_hi, sk.panel_head, sk.text_main)
        };
        round_frame(fb, x, y, w, PILL_H, PILL_R, border, body);
        let sd = sprite_data(sp, false);
        let sx = x + 8;
        let sy = y + (PILL_H - sd.h) / 2;
        self.draw_sprite(fb, sp, sx, sy, false);
        draw_text(fb, sx + sd.w + 7, y + (PILL_H - 16) / 2, label, ink, 2);
        w
    }

    // -- shell --------------------------------------------------------------

    fn draw_shell(
        &self,
        fb: &mut [u32],
        nav: usize,
        title: &str,
        subtag: &str,
        counter: &str,
        resume_label: Option<&str>,
        running_game: bool,
    ) {
        let sk = self.skin;
        fill_rect(fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, sk.menu_bg);
        fill_rect(fb, 0, 0, RAIL_W, SCREEN_HEIGHT as i32, sk.rail_bg);
        fill_rect(fb, RAIL_W - 1, 0, 1, SCREEN_HEIGHT as i32, sk.line);
        fill_rect(fb, RAIL_W, 0, SCREEN_WIDTH as i32 - RAIL_W, TOP_H, sk.bar_bg);
        fill_rect(
            fb,
            RAIL_W,
            SCREEN_HEIGHT as i32 - BOTTOM_H,
            SCREEN_WIDTH as i32 - RAIL_W,
            BOTTOM_H,
            sk.bar_bg,
        );
        fill_rect(fb, RAIL_W, TOP_H - 1, SCREEN_WIDTH as i32 - RAIL_W, 1, sk.line);
        fill_rect(
            fb,
            RAIL_W,
            SCREEN_HEIGHT as i32 - BOTTOM_H,
            SCREEN_WIDTH as i32 - RAIL_W,
            1,
            sk.line,
        );

        self.draw_rail(fb, nav, running_game);

        // Left header: Title + hairline + rounded subtag badge.
        let tx = RAIL_W + 18;
        let end = draw_text(fb, tx, (TOP_H - 16) / 2, clip_text(title, 260, 2), sk.text_main, 2);
        if !subtag.is_empty() {
            fill_rect(fb, end + 12, (TOP_H - 14) / 2, 1, 14, sk.line);
            let clipped = clip_text(subtag, 240, 2);
            let tw = text_width(clipped, 2) + 18;
            let bx = end + 22;
            let by = (TOP_H - 24) / 2;
            round_frame(fb, bx, by, tw, 24, 6, sk.line, sk.panel_bg);
            draw_text(fb, bx + 9, by + 4, clipped, sk.text_dim, 2);
        }

        // Right header: optional `[START] 返回 <game>` pill + counter badge.
        if let Some(res) = resume_label.filter(|s| !s.is_empty()) {
            if let Some((rx, ry, rw, rh)) = header_resume_rect(res, counter) {
                round_frame(fb, rx, ry, rw, rh, rh / 2, sk.line, sk.panel_bg);
                let sd = sprite_data(BtnSprite::Start, true);
                self.draw_sprite(fb, BtnSprite::Start, rx + 8, ry + (rh - sd.h) / 2, true);
                let clipped = clip_text(res, 180, 2);
                draw_text(fb, rx + 8 + sd.w + 6, ry + (rh - 16) / 2, clipped, sk.text_main, 2);
            }
        }
        if !counter.is_empty() {
            let cw = text_width(counter, 2) + 22;
            let cx = SCREEN_WIDTH as i32 - PAD - cw;
            let cy = (TOP_H - 26) / 2;
            round_frame(fb, cx, cy, cw, 26, 7, sk.line, sk.panel_bg);
            draw_text(fb, cx + 11, cy + 5, counter, sk.accent, 2);
        }
    }

    fn draw_rail(&self, fb: &mut [u32], nav: usize, running_game: bool) {
        let sk = self.skin;
        // Top BBK micro-badge.
        let bw = 42;
        let bx = (RAIL_W - bw) / 2;
        round_frame(fb, bx, 10, bw, 24, 6, sk.line, sk.panel_bg);
        let tw = text_width("BBK", 2);
        draw_text(fb, bx + (bw - tw) / 2, 14, "BBK", sk.accent, 2);

        // Primary 3 navigation cells (0=Games, 1=Saves, 2=Settings).
        for idx in 0..3usize {
            let cy = CELL_TOP + idx as i32 * (CELL + CELL_GAP);
            let cx = (RAIL_W - CELL) / 2;
            let on = idx == nav;
            if on {
                round_frame(fb, cx, cy, CELL, CELL, CELL_R, sk.menu_sel_hi, sk.menu_sel);
            }
            let ink = if on { sk.on_sel } else { sk.text_dim };
            let cut = if on { sk.menu_sel } else { sk.rail_bg };
            draw_icon(fb, idx, RAIL_W / 2 - 12, cy + (CELL - 24) / 2, ink, cut);
        }

        // Bottom pinned Return-to-Game / Keyboard cell (index 3).
        let cx = (RAIL_W - CELL) / 2;
        let cy = RAIL_RETURN_Y;
        round_frame(fb, cx, cy, CELL, CELL, CELL_R, sk.line, sk.panel_bg);
        let kbd_ink = if running_game { sk.green } else { sk.text_dim };
        draw_icon(fb, 3, RAIL_W / 2 - 12, cy + (CELL - 24) / 2, kbd_ink, sk.panel_bg);
        if running_game {
            fill_round(fb, cx + CELL - 11, cy + 5, 6, 6, [3; 4], sk.green);
        }
    }

    // -- Page 1: Home / Game Library ----------------------------------------

    #[allow(dead_code)]
    pub fn draw_home(
        &self,
        fb: &mut [u32],
        title: &str,
        items: &[MenuEntry],
        selected: usize,
        info: &InfoPanel,
        hint: &str,
    ) {
        self.draw_home_scrolled(fb, title, items, selected, None, None, false, info, hint);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_home_scrolled(
        &self,
        fb: &mut [u32],
        title: &str,
        items: &[MenuEntry],
        selected: usize,
        scroll_first: Option<usize>,
        scroll_ratio: Option<f32>,
        scrollbar_dragging: bool,
        info: &InfoPanel,
        _hint: &str,
    ) {
        let counter = if items.is_empty() {
            "00 / 00".to_string()
        } else {
            format!("{:02} / {:02}", (selected + 1).min(items.len()), items.len())
        };
        let has_running = info.resume_banner.is_some() || items.iter().any(|i| i.running);
        self.draw_shell(
            fb,
            0,
            title,
            text::HOME_SUBTAG,
            &counter,
            info.resume_banner.as_deref(),
            has_running,
        );
        self.draw_list(fb, items, selected, scroll_first, scroll_ratio, scrollbar_dragging);
        self.draw_info(fb, info);
        self.draw_home_footer(fb, info);
    }

    fn draw_list(
        &self,
        fb: &mut [u32],
        items: &[MenuEntry],
        selected: usize,
        scroll_first: Option<usize>,
        scroll_ratio: Option<f32>,
        scrollbar_dragging: bool,
    ) {
        let sk = self.skin;
        let x = RAIL_W + 16;
        let list_right = SCREEN_WIDTH as i32 - DETAIL_W - 8;
        let row_w = list_right - x - SCROLL_W - 10;
        let top = CONTENT_TOP;
        let (first, rows) = list_window_at(items.len(), selected, scroll_first);

        for (row, idx) in (first..first + rows).enumerate() {
            let item = &items[idx];
            let iy = top + row as i32 * ROW_H;
            let is_sel = idx == selected;
            if is_sel {
                round_frame(fb, x, iy, row_w, ROW_H - 2, ROW_R, sk.menu_sel_hi, sk.menu_sel);
            }

            // Leading save/status dot.
            let dy = iy + (ROW_H - 2 - DOT_D) / 2;
            let dot_color = if item.saved {
                if is_sel { sk.sel_chip_ink } else { sk.green }
            } else if is_sel {
                sk.menu_sel_hi
            } else {
                sk.track
            };
            fill_round(fb, x + 12, dy, DOT_D, DOT_D, [DOT_R; 4], dot_color);

            let clean_name = clean_game_title(&item.label);
            let value_w = item.value.as_deref().map(|v| text_width(v, 2) + 18).unwrap_or(0);
            let badge_txt = if item.running {
                Some(text::BADGE_RUNNING)
            } else if item.saved {
                Some(text::BADGE_SAVED)
            } else {
                None
            };
            let badge_w = badge_txt.map(|b| text_width(b, 2) + 22).unwrap_or(0);

            let name_color = if is_sel { sk.on_sel } else { sk.text_main };
            let clipped = clip_text(clean_name, (row_w - 38 - value_w - badge_w).max(40), 2);
            let name_end = draw_text(fb, x + 28, iy + (ROW_H - 2 - 16) / 2, clipped, name_color, 2);

            if let Some(btxt) = badge_txt {
                let bw = text_width(btxt, 2) + 14;
                let bh = 20;
                let bx = name_end + 8;
                let by = iy + (ROW_H - 2 - bh) / 2;
                let (b_border, b_bg, b_ink) = if is_sel {
                    (sk.menu_sel_hi, sk.sel_chip_bg, sk.sel_chip_ink)
                } else if item.running {
                    (sk.primary_hi, sk.primary, sk.on_primary)
                } else {
                    (sk.saved_line, sk.saved_bg, sk.saved_ink)
                };
                round_frame(fb, bx, by, bw, bh, 6, b_border, b_bg);
                draw_text(fb, bx + 7, by + 2, btxt, b_ink, 2);
            }

            if let Some(value) = item.value.as_deref() {
                let vx = x + row_w - 12 - text_width(value, 2);
                let vc = if is_sel { sk.on_sel_sub } else { sk.text_dim };
                draw_text(fb, vx, iy + (ROW_H - 2 - 16) / 2, value, vc, 2);
            }
        }

        if items.is_empty() {
            draw_text(fb, x + 28, top + (ROW_H - 16) / 2, text::NO_GAMES, sk.text_dim, 2);
        }

        let visible = list_rows().max(1);
        if items.len() > visible {
            let max_first = items.len() - visible;
            let ratio = scroll_ratio
                .unwrap_or_else(|| first as f32 / max_first.max(1) as f32)
                .clamp(0.0, 1.0);
            if let Some((track_top, track_h, thumb_top, thumb_h)) =
                Self::list_scrollbar_metrics(items.len(), ratio)
            {
                let track_x = x + row_w + 6;
                if scrollbar_dragging {
                    fill_round(fb, track_x - 1, track_top, SCROLL_W + 2, track_h, [3; 4], sk.track);
                    fill_round(fb, track_x - 1, thumb_top, SCROLL_W + 2, thumb_h, [4; 4], sk.accent);
                } else {
                    fill_round(fb, track_x, track_top, SCROLL_W, track_h, [3; 4], sk.track);
                    fill_round(fb, track_x, thumb_top, SCROLL_W, thumb_h, [3; 4], sk.text_dim);
                }
            }
        }
    }

    fn draw_info(&self, fb: &mut [u32], info: &InfoPanel) {
        let sk = self.skin;
        let divider_x = SCREEN_WIDTH as i32 - DETAIL_W;
        fill_rect(fb, divider_x, TOP_H, 1, SCREEN_HEIGHT as i32 - TOP_H - BOTTOM_H, sk.line);

        let left = divider_x + 14;
        let card_w = DETAIL_W - 28;
        let mut y = CONTENT_TOP;

        if info.title.is_empty() {
            round_frame(fb, left, y, card_w, 110, 10, sk.line, sk.panel_bg);
            if let Some(msg) = info.empty.as_deref() {
                let mut ty = y + 20;
                for line in wrap_text(msg, card_w - 28, 2) {
                    draw_text(fb, left + 14, ty, line, sk.text_dim, 2);
                    ty += 24;
                }
            }
            return;
        }

        if let Some(slots) = info.slot_occupied {
            // 1. Hero Cartridge Card (height 114).
            let hero_h = 114;
            round_frame(fb, left, y, card_w, hero_h, 10, sk.line, sk.panel_bg);
            let tag = if info.model_tag.is_empty() { "GAM CARTRIDGE" } else { &info.model_tag };
            draw_text(fb, left + 12, y + 10, clip_text(tag, 160, 2), sk.accent, 2);

            let st_txt = if info.running { text::STATUS_SUSPENDED } else { text::STATUS_READY };
            let st_color = if info.running { sk.green } else { sk.text_dim };
            let st_w = text_width(st_txt, 2);
            let sx = left + card_w - 12 - st_w;
            fill_round(fb, sx - 11, y + 14, 7, 7, [3; 4], st_color);
            draw_text(fb, sx, y + 10, st_txt, st_color, 2);

            let clean_title = clean_game_title(&info.title);
            if text_width(clean_title, 4) <= card_w - 24 {
                draw_text(fb, left + 12, y + 36, clean_title, sk.text_main, 4);
            } else {
                draw_text(fb, left + 12, y + 44, clip_text(clean_title, card_w - 24, 2), sk.text_main, 2);
            }
            let sub = if info.subtitle.is_empty() { text::NOTE_READY } else { &info.subtitle };
            draw_text(fb, left + 12, y + 84, clip_text(sub, card_w - 24, 2), sk.text_dim, 2);
            y += hero_h + 10;

            // 2. Visual 4-Slot Matrix Card (height 94).
            let mat_h = 94;
            round_frame(fb, left, y, card_w, mat_h, 10, sk.line, sk.panel_bg);
            draw_text(fb, left + 10, y + 10, text::SLOT_MATRIX_TITLE, sk.text_dim, 2);
            let sram_txt = if info.sram_present { text::SRAM_SYNCED } else { text::SRAM_NONE };
            let sram_col = if info.sram_present { sk.green } else { sk.text_dim };
            draw_text(
                fb,
                left + card_w - 10 - text_width(sram_txt, 2),
                y + 10,
                sram_txt,
                sram_col,
                2,
            );

            let slot_names = [text::SAVE_AUTO, "槽 1", "槽 2", "槽 3"];
            let rects = home_slot_matrix_rects();
            for i in 0..4 {
                let (cx, cy, cw, ch) = rects[i];
                let has = slots[i];
                let (bd, bg, top_ink, bot_ink) = if has {
                    (sk.menu_sel_hi, sk.menu_sel, sk.on_sel, sk.sel_chip_ink)
                } else {
                    (sk.line, sk.menu_bg, sk.text_dim, sk.text_dim)
                };
                round_frame(fb, cx, cy, cw, ch, 7, bd, bg);
                let nw = text_width(slot_names[i], 2);
                draw_text(fb, cx + (cw - nw) / 2, cy + 5, slot_names[i], top_ink, 2);
                let st = if has { text::SLOT_HAS_DATA } else { text::SLOT_EMPTY_SHORT };
                let sw = text_width(st, 2);
                draw_text(fb, cx + (cw - sw) / 2, cy + 25, st, bot_ink, 2);
            }
            y += mat_h + 10;

            // 3. 2x2 Compact Specs Grid (2 rows x 2 cols).
            let gap = 8;
            let cell_w = (card_w - gap) / 2;
            let cell_h = 54;
            for (i, (k, v)) in info.fields.iter().take(4).enumerate() {
                let col = (i % 2) as i32;
                let row = (i / 2) as i32;
                let fx = left + col * (cell_w + gap);
                let fy = y + row * (cell_h + gap);
                round_frame(fb, fx, fy, cell_w, cell_h, 8, sk.line, sk.panel_bg);
                draw_text(fb, fx + 10, fy + 8, clip_text(k, cell_w - 18, 2), sk.text_dim, 2);
                draw_text(fb, fx + 10, fy + 29, clip_text(v, cell_w - 18, 2), sk.text_main, 2);
            }
        } else {
            // Directory or generic info fallback card.
            round_frame(fb, left, y, card_w, 220, 10, sk.line, sk.panel_bg);
            draw_text(fb, left + 14, y + 14, clip_text(&info.title, card_w - 28, 2), sk.accent, 2);
            let mut fy = y + 46;
            for (label, value) in &info.fields {
                if fy + 48 > y + 210 {
                    break;
                }
                draw_text(fb, left + 14, fy, clip_text(label, card_w - 28, 2), sk.text_dim, 2);
                draw_text(fb, left + 14, fy + 20, clip_text(value, card_w - 28, 2), sk.text_main, 2);
                fy += 46;
            }
        }
    }

    fn draw_home_footer(&self, fb: &mut [u32], info: &InfoPanel) {
        let cy = SCREEN_HEIGHT as i32 - BOTTOM_H / 2;
        let mut hx = RAIL_W + 16;
        hx = self.draw_sprite_hint(fb, hx, cy, &[BtnSprite::DPad], false, text::HINT_NAV_SELECT) + 16;
        hx = self.draw_sprite_hint(
            fb,
            hx,
            cy,
            &[BtnSprite::LTrigger, BtnSprite::RTrigger],
            false,
            text::HINT_PAGE,
        ) + 16;
        let _ = self.draw_sprite_hint(fb, hx, cy, &[BtnSprite::Select], true, text::HINT_SOFT_KBD);

        let show_save = info.can_open_saves || info.slot_occupied.is_some();
        let (by, primary_rect, (sx, _), save_rect) = home_pill_rects(&info.primary, show_save);
        if let Some((qx, _)) = save_rect {
            self.draw_sprite_pill(fb, qx, by, BtnSprite::Square, text::BTN_SAVE_SHORT, false);
        }
        self.draw_sprite_pill(fb, sx, by, BtnSprite::Triangle, text::BTN_SETTINGS, false);
        if let Some((px, _)) = primary_rect {
            self.draw_sprite_pill(fb, px, by, BtnSprite::Cross, &info.primary, true);
        }
    }

    // -- Page 2: Unified 4-Card Save State Manager --------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn draw_saves(
        &self,
        fb: &mut [u32],
        title: &str,
        subtag: &str,
        cards: &[SaveCard],
        selected: usize,
        can_save: bool,
        sram_present: bool,
        preview_lcd: Option<&[u16]>,
        running_game: bool,
    ) {
        let sel = selected.min(cards.len().saturating_sub(1));
        let counter = format!("{:02} / {:02}", (sel + 1).min(cards.len()), cards.len());
        self.draw_shell(fb, 1, title, subtag, &counter, None, running_game);

        let sk = self.skin;
        let left_x = RAIL_W + 16;
        let card_w = SCREEN_WIDTH as i32 - DETAIL_W - left_x - 16;

        for (idx, card) in cards.iter().take(4).enumerate() {
            let cy = CONTENT_TOP + idx as i32 * (SAVE_CARD_H + SAVE_CARD_GAP);
            let is_sel = idx == sel;
            let (bd, bg) = if is_sel {
                (sk.menu_sel_hi, sk.menu_sel)
            } else {
                (sk.line, sk.panel_bg)
            };
            round_frame(fb, left_x, cy, card_w, SAVE_CARD_H, 10, bd, bg);

            // Left 68x60 slot code badge box.
            let bx = left_x + 14;
            let by = cy + (SAVE_CARD_H - 60) / 2;
            let (box_bd, box_bg, code_ink, st_ink) = if is_sel {
                (
                    sk.menu_sel_hi,
                    sk.sel_chip_bg,
                    if card.occupied { sk.sel_chip_ink } else { sk.on_sel_sub },
                    sk.on_sel,
                )
            } else if card.occupied {
                (sk.saved_line, sk.saved_bg, sk.green, sk.saved_ink)
            } else {
                (sk.line, sk.menu_bg, sk.text_dim, sk.text_dim)
            };
            round_frame(fb, bx, by, 68, 60, 8, box_bd, box_bg);
            let cw = text_width(&card.code, 2);
            draw_text(fb, bx + (68 - cw) / 2, by + 10, &card.code, code_ink, 2);
            let st_lbl = if card.occupied { text::BADGE_SAVED } else { text::BADGE_FREE };
            let sw = text_width(st_lbl, 2);
            draw_text(fb, bx + (68 - sw) / 2, by + 33, st_lbl, st_ink, 2);

            // Middle title + badge + subtitle.
            let tx = bx + 68 + 14;
            let title_ink = if is_sel { sk.on_sel } else { sk.text_main };
            let tend = draw_text(fb, tx, cy + 20, clip_text(&card.title, 220, 2), title_ink, 2);
            if !card.badge.is_empty() {
                let tag_w = text_width(&card.badge, 2) + 14;
                let (t_bd, t_bg, t_ink) = if is_sel {
                    (sk.menu_sel_hi, sk.sel_chip_bg, sk.sel_chip_ink)
                } else {
                    (sk.line, sk.panel_head, sk.text_dim)
                };
                round_frame(fb, tend + 8, cy + 18, tag_w, 20, 6, t_bd, t_bg);
                draw_text(fb, tend + 15, cy + 20, &card.badge, t_ink, 2);
            }
            let sub_ink = if is_sel { sk.on_sel_sub } else { sk.text_dim };
            draw_text(fb, tx, cy + 52, clip_text(&card.subtitle, card_w - 220, 2), sub_ink, 2);

            // Right size + note.
            let rx = left_x + card_w - 14;
            let sz_ink = if card.occupied {
                if is_sel { sk.on_sel } else { sk.accent }
            } else if is_sel {
                sk.on_sel_sub
            } else {
                sk.text_dim
            };
            draw_text(fb, rx - text_width(&card.size_text, 2), cy + 20, &card.size_text, sz_ink, 2);
            draw_text(fb, rx - text_width(&card.note, 2), cy + 52, &card.note, sub_ink, 2);
        }

        // Right Inspector Column (Live 159x96 LCD preview + Slot explanation + SRAM guard).
        let div_x = SCREEN_WIDTH as i32 - DETAIL_W;
        fill_rect(fb, div_x, TOP_H, 1, SCREEN_HEIGHT as i32 - TOP_H - BOTTOM_H, sk.line);
        let rx = div_x + 14;
        let rw = DETAIL_W - 28;

        // 1. Live / Saved Slot LCD Preview Card (y = CONTENT_TOP, h = 190).
        let cur_occupied = cards.get(sel).is_some_and(|c| c.occupied);
        let prev_title = if cur_occupied || !can_save {
            text::SAVE_SLOT_PREVIEW_TITLE
        } else {
            text::SAVE_PREVIEW_TITLE
        };
        let prev_h = 190;
        round_frame(fb, rx, CONTENT_TOP, rw, prev_h, 10, sk.line, sk.panel_bg);
        draw_text(fb, rx + 12, CONTENT_TOP + 9, prev_title, sk.text_dim, 2);
        let dim_lbl = "159x96";
        draw_text(fb, rx + rw - 12 - text_width(dim_lbl, 2), CONTENT_TOP + 9, dim_lbl, sk.text_dim, 2);

        let pw = 238i32;
        let ph = 144i32;
        let px = rx + (rw - pw) / 2;
        let py = CONTENT_TOP + 32;
        round_frame(fb, px - 3, py - 3, pw + 6, ph + 6, 4, sk.line_hi, rgba(11, 13, 16, 255));
        if let Some(lcd) = preview_lcd.filter(|b| b.len() >= 159 * 96) {
            for oy in 0..ph {
                let sy = (oy as usize * 96) / ph as usize;
                let dst_row = (py + oy) as usize * SCREEN_WIDTH;
                for ox in 0..pw {
                    let sx = (ox as usize * 159) / pw as usize;
                    let c565 = lcd[sy * 159 + sx] as u32;
                    let r5 = (c565 >> 11) & 0x1F;
                    let g6 = (c565 >> 5) & 0x3F;
                    let b5 = c565 & 0x1F;
                    let r = (r5 << 3) | (r5 >> 2);
                    let g = (g6 << 2) | (g6 >> 4);
                    let b = (b5 << 3) | (b5 >> 2);
                    fb[dst_row + (px + ox) as usize] = 0xFF00_0000 | (b << 16) | (g << 8) | r;
                }
            }
        } else {
            fill_rect(fb, px, py, pw, ph, sk.menu_bg);
            let msg = if !cur_occupied && !can_save {
                text::SAVE_SLOT_EMPTY_SUB
            } else if can_save {
                text::SAVE_PREVIEW_TITLE
            } else {
                text::MSG_NO_GAME
            };
            let mw = text_width(msg, 2);
            draw_text(fb, px + (pw - mw) / 2, py + (ph - 16) / 2, msg, sk.text_dim, 2);
        }

        // 2. Slot Description Card.
        let desc_y = CONTENT_TOP + prev_h + 10;
        let desc_h = 172;
        round_frame(fb, rx, desc_y, rw, desc_h, 10, sk.line, sk.panel_bg);
        if let Some(card) = cards.get(sel) {
            draw_text(fb, rx + 12, desc_y + 12, clip_text(&card.title, rw - 24, 2), sk.accent, 2);
            let mut ty = desc_y + 40;
            for line in wrap_text(&card.desc, rw - 24, 2) {
                if ty + 22 > desc_y + desc_h - 8 {
                    break;
                }
                draw_text(fb, rx + 12, ty, line, sk.text_dim, 2);
                ty += 24;
            }
        }

        // 3. Battery SRAM Protection Footer Card.
        let sram_y = desc_y + desc_h + 10;
        round_frame(fb, rx, sram_y, rw, 42, 8, sk.line, sk.panel_bg);
        draw_text(fb, rx + 12, sram_y + 13, text::SRAM_GUARD_LABEL, sk.text_dim, 2);
        let (g_txt, g_col) = if sram_present {
            (text::SRAM_SYNCED, sk.green)
        } else {
            (text::SRAM_NONE, sk.text_dim)
        };
        let gw = text_width(g_txt, 2);
        draw_text(fb, rx + rw - 12 - gw, sram_y + 13, g_txt, g_col, 2);

        // Bottom Sprite Hints & Action Pills.
        let cy = SCREEN_HEIGHT as i32 - BOTTOM_H / 2;
        let mut hx = RAIL_W + 16;
        hx = self.draw_sprite_hint(fb, hx, cy, &[BtnSprite::DPad], false, text::HINT_PICK_SLOT) + 16;
        let _ = self.draw_sprite_hint(fb, hx, cy, &[BtnSprite::Circle], false, text::HINT_BACK_LIST);

        let cur_card = cards.get(sel);
        let can_write = can_save && cur_card.is_some_and(|c| c.writable);
        let write_occ = cur_card.is_some_and(|c| c.occupied);
        let can_load = cur_card.is_some_and(|c| c.occupied);
        let (by, (bx, _), write_rect, load_rect) = save_pill_rects(can_write, write_occ, can_load);
        self.draw_sprite_pill(fb, bx, by, BtnSprite::Circle, text::BTN_BACK, false);
        if let Some((wx, _)) = write_rect {
            let lbl = if write_occ {
                text::BTN_OVERWRITE_SLOT
            } else {
                text::BTN_WRITE_SLOT
            };
            self.draw_sprite_pill(fb, wx, by, BtnSprite::Square, lbl, false);
        }
        if let Some((lx, _)) = load_rect {
            self.draw_sprite_pill(fb, lx, by, BtnSprite::Cross, text::BTN_LOAD_SLOT, true);
        }
    }

    // -- Page 3: Settings Page ----------------------------------------------

    pub fn draw_settings(
        &self,
        fb: &mut [u32],
        title: &str,
        rows: &[SettingRow],
        selected: usize,
        _hint: &str,
    ) {
        let choice_count = rows.iter().take_while(|r| !r.options.is_empty()).count();
        let running_game = rows.iter().any(|r| r.label == "重新开始游戏" || r.label == "退出游戏");
        let total_shown = if selected < choice_count {
            choice_count.max(1)
        } else {
            rows.len().max(1)
        };
        let counter = format!("{:02} / {:02}", (selected + 1).min(total_shown), total_shown);
        self.draw_shell(
            fb,
            2,
            title,
            text::SETTINGS_SUBTAG,
            &counter,
            Some(text::HEADER_SETTINGS_NOTE).filter(|_| false),
            running_game,
        );

        let sk = self.skin;
        // Subtle right-side note in header before counter.
        let note = text::HEADER_SETTINGS_NOTE;
        let cw = text_width(&counter, 2) + 22;
        let nx = SCREEN_WIDTH as i32 - PAD - cw - 14 - text_width(note, 2);
        if nx > RAIL_W + 340 {
            draw_text(fb, nx, (TOP_H - 16) / 2, note, sk.text_dim, 2);
        }

        // 7x2 Setting Value Cards (up to 14 choice rows).
        let gx = RAIL_W + 18;
        let right = SCREEN_WIDTH as i32 - PAD;
        let col_w = (right - gx - GRID_GAP_X) / 2;

        for (idx, row) in rows.iter().take(MAX_SETTINGS_CARDS).enumerate() {
            if row.options.is_empty() {
                break;
            }
            let col = (idx % 2) as i32;
            let line = (idx / 2) as i32;
            let fx = gx + col * (col_w + GRID_GAP_X);
            let fy = CONTENT_TOP + line * (GRID_CARD_H + GRID_GAP_Y);
            let is_sel = idx == selected;
            let (bd, bg) = if is_sel {
                (sk.menu_sel_hi, sk.menu_sel)
            } else {
                (sk.line, sk.panel_bg)
            };
            round_frame(fb, fx, fy, col_w, GRID_CARD_H, 9, bd, bg);

            let mut lx = fx + 14;
            if is_sel {
                fill_round(fb, lx, fy + (GRID_CARD_H - 18) / 2, 4, 18, [2; 4], sk.sel_chip_ink);
                lx += 10;
            }
            let lbl_ink = if is_sel { sk.on_sel } else { sk.text_main };
            draw_text(fb, lx, fy + (GRID_CARD_H - 16) / 2, clip_text(&row.label, col_w - 130, 2), lbl_ink, 2);

            if !row.value.is_empty() {
                let vw = text_width(&row.value, 2) + 22;
                let vh = 24;
                let vx = fx + col_w - 12 - vw;
                let vy = fy + (GRID_CARD_H - vh) / 2;
                let (v_bd, v_bg, v_ink) = if is_sel {
                    (sk.menu_sel_hi, sk.sel_chip_bg, sk.sel_chip_ink)
                } else {
                    (sk.line, sk.panel_head, sk.accent)
                };
                round_frame(fb, vx, vy, vw, vh, 12, v_bd, v_bg);
                draw_text(fb, vx + 11, vy + 4, &row.value, v_ink, 2);
            }
        }

        // Restored Live Description Banner + Session Action Buttons (`重新开始` / `结束游戏`).
        let banner_w = right - gx;
        round_frame(fb, gx, DESC_BANNER_Y, banner_w, DESC_BANNER_H, 10, sk.line, sk.panel_bg);

        let ((rx, ry, rw, rh), (qx, qy, qw, qh)) = settings_session_rects();
        let desc_limit = if running_game { rx - 14 } else { gx + banner_w - 14 };

        if let Some(sel_row) = rows.get(selected.min(rows.len().saturating_sub(1))) {
            let tag_w = text_width(&sel_row.label, 2) + 16;
            let ty = DESC_BANNER_Y + (DESC_BANNER_H - 22) / 2;
            round_frame(fb, gx + 12, ty, tag_w, 22, 6, sk.line, sk.panel_head);
            draw_text(fb, gx + 20, ty + 3, &sel_row.label, sk.accent, 2);

            let dx = gx + 12 + tag_w + 10;
            let max_desc = (desc_limit - dx).max(40);
            draw_text(
                fb,
                dx,
                DESC_BANNER_Y + (DESC_BANNER_H - 16) / 2,
                clip_text(&sel_row.desc, max_desc, 2),
                sk.text_dim,
                2,
            );
        }

        if running_game {
            let quit_idx = choice_count;
            let restart_idx = choice_count + 1;
            let r_sel = selected == restart_idx;
            let q_sel = selected == quit_idx;
            round_frame(
                fb,
                rx,
                ry,
                rw,
                rh,
                8,
                if r_sel { sk.menu_sel_hi } else { sk.line_hi },
                if r_sel { sk.menu_sel } else { sk.panel_head },
            );
            draw_text(
                fb,
                rx + 12,
                ry + (rh - 16) / 2,
                text::BTN_RESTART_GAME,
                if r_sel { sk.on_sel } else { sk.text_main },
                2,
            );

            round_frame(
                fb,
                qx,
                qy,
                qw,
                qh,
                8,
                if q_sel { sk.menu_sel_hi } else { sk.line_hi },
                if q_sel { sk.menu_sel } else { sk.panel_head },
            );
            draw_text(
                fb,
                qx + 12,
                qy + (qh - 16) / 2,
                text::BTN_QUIT_GAME,
                if q_sel { sk.on_sel } else { sk.accent },
                2,
            );
        }

        // Bottom Bar: `[L] [chips...] [R]` on left, `[DPad] 切换项/改值` + `[○ 返回]` on right.
        let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
        let back_w = sprite_pill_width(BtnSprite::Circle, text::BTN_BACK);
        let back_x = SCREEN_WIDTH as i32 - PAD - back_w;
        self.draw_sprite_pill(fb, back_x, by, BtnSprite::Circle, text::BTN_BACK, true);

        let cy = SCREEN_HEIGHT as i32 - BOTTOM_H / 2;
        let hint_w = sprite_data(BtnSprite::DPad, false).w + 6 + text_width(text::HINT_STEP_OPT, 2);
        let hint_x = back_x - 14 - hint_w;
        let _ = self.draw_sprite_hint(fb, hint_x, cy, &[BtnSprite::DPad], false, text::HINT_STEP_OPT);

        if let Some(row) = rows.get(selected).filter(|r| !r.options.is_empty()) {
            self.draw_optstrip(fb, row, hint_x - 14);
        }
    }

    fn draw_optstrip(&self, fb: &mut [u32], row: &SettingRow, max_right: i32) {
        let sk = self.skin;
        let cy = SCREEN_HEIGHT as i32 - BOTTOM_H / 2;
        let by = cy - CHIP_H / 2;
        let mut cx = RAIL_W + 16;

        let l_sd = sprite_data(BtnSprite::LTrigger, true);
        self.draw_sprite(fb, BtnSprite::LTrigger, cx, cy - l_sd.h / 2, true);
        cx += l_sd.w + 8;

        let r_sd = sprite_data(BtnSprite::RTrigger, true);
        let chips_limit = max_right - r_sd.w - 8;

        for (idx, label) in row.options.iter().enumerate() {
            let w = chip_width(label);
            if cx + w > chips_limit {
                break;
            }
            let on = row.current == Some(idx);
            if on {
                round_frame(fb, cx, by, w, CHIP_H, CHIP_R, sk.menu_sel_hi, sk.menu_sel);
            } else {
                round_frame(fb, cx, by, w, CHIP_H, CHIP_R, sk.line, sk.panel_head);
            }
            let ink = if on { sk.on_sel } else { sk.text_dim };
            draw_text(fb, cx + CHIP_PAD, by + (CHIP_H - 16) / 2, label, ink, 2);
            cx += w + 6;
        }

        self.draw_sprite(fb, BtnSprite::RTrigger, cx + 2, cy - r_sd.h / 2, true);
    }

    /// Legacy compatibility entry point for callers/tests passing `SettingRow` slices.
    #[allow(dead_code)]
    pub fn draw_page(
        &self,
        fb: &mut [u32],
        title: &str,
        list_title: &str,
        _detail_title: &str,
        rows: &[SettingRow],
        selected: usize,
        hint: &str,
    ) {
        if list_title == text::SETTINGS_CARD_TITLE {
            self.draw_settings(fb, title, rows, selected, hint);
            return;
        }
        let cards: Vec<SaveCard> = rows
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, r)| SaveCard {
                code: format!("S{:02}", i + 1),
                title: r.label.clone(),
                badge: String::new(),
                subtitle: String::new(),
                size_text: r.value.clone(),
                note: String::new(),
                desc: r.desc.clone(),
                occupied: !r.value.is_empty() && r.value != "空",
                writable: true,
            })
            .collect();
        self.draw_saves(fb, title, "", &cards, selected, true, true, None, false);
    }

    #[allow(dead_code)]
    pub fn button(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, label: &str) {
        let sk = self.skin;
        round_frame(fb, x, y, w, h, PILL_R.min(h / 2), sk.primary_hi, sk.primary);
        let tw = text_width(label, 2);
        draw_text(fb, x + (w - tw).max(2) / 2, y + (h - 16) / 2, label, sk.on_primary, 2);
    }

    // -- Touch hit tests (1:1 aligned with drawn geometry) ------------------

    pub fn rail_cell_at(x: i32, y: i32) -> Option<usize> {
        if !(0..RAIL_W).contains(&x) {
            return None;
        }
        for idx in 0..3usize {
            let cy = CELL_TOP + idx as i32 * (CELL + CELL_GAP);
            if (cy..cy + CELL).contains(&y) {
                return Some(idx);
            }
        }
        if (RAIL_RETURN_Y..RAIL_RETURN_Y + CELL).contains(&y) {
            return Some(3);
        }
        None
    }

    pub fn header_resume_at(x: i32, y: i32, resume_label: &str, counter: &str) -> bool {
        let Some((rx, ry, rw, rh)) = header_resume_rect(resume_label, counter) else {
            return false;
        };
        (rx..rx + rw).contains(&x) && (ry..ry + rh).contains(&y)
    }

    pub fn list_row_at(x: i32, y: i32) -> Option<usize> {
        let lx = RAIL_W + 16;
        let list_right = SCREEN_WIDTH as i32 - DETAIL_W - 8;
        let row_w = list_right - lx - SCROLL_W - 10;
        if !(lx..lx + row_w).contains(&x) || y < CONTENT_TOP {
            return None;
        }
        let rel = (y - CONTENT_TOP) / ROW_H;
        if (rel as usize) < list_rows() {
            Some(rel as usize)
        } else {
            None
        }
    }

    /// Scrollbar vertical geometry `(track_top, track_h, thumb_top, thumb_h)`
    /// shared by both rendering and touch-dragging when `total > list_rows()`.
    pub fn list_scrollbar_metrics(total: usize, ratio: f32) -> Option<(i32, i32, i32, i32)> {
        let visible = list_rows().max(1);
        if total <= visible {
            return None;
        }
        let track_top = CONTENT_TOP + 2;
        let track_h = (visible as i32 * ROW_H - 4).max(1);
        let thumb_h = ((visible as i32 * track_h) / total as i32).max(28).min(track_h);
        let span = (track_h - thumb_h).max(1);
        let pos = (ratio.clamp(0.0, 1.0) * span as f32).round() as i32;
        Some((track_top, track_h, track_top + pos, thumb_h))
    }

    /// Generous 42px-wide horizontal touch hit zone around the Home scrollbar
    /// (`track_x - 20 .. divider_x + 4`) when `total > list_rows()`.
    pub fn list_scrollbar_hit(x: i32, y: i32, total: usize) -> bool {
        let visible = list_rows().max(1);
        if total <= visible {
            return false;
        }
        let lx = RAIL_W + 16;
        let list_right = SCREEN_WIDTH as i32 - DETAIL_W - 8;
        let row_w = list_right - lx - SCROLL_W - 10;
        let track_x = lx + row_w + 6;
        let divider_x = SCREEN_WIDTH as i32 - DETAIL_W;
        let bottom = CONTENT_TOP + visible as i32 * ROW_H;
        (track_x - 20..divider_x + 4).contains(&x) && (CONTENT_TOP - 6..bottom + 6).contains(&y)
    }

    /// Touch hit test for the swipeable/tappable game list viewport.
    pub fn list_viewport_hit(x: i32, y: i32) -> bool {
        let lx = RAIL_W + 16;
        let list_right = SCREEN_WIDTH as i32 - DETAIL_W - 8;
        let row_w = list_right - lx - SCROLL_W - 10;
        let bottom = CONTENT_TOP + list_rows() as i32 * ROW_H;
        (lx..lx + row_w + 6).contains(&x) && (CONTENT_TOP..bottom).contains(&y)
    }

    pub fn home_slot_at(x: i32, y: i32) -> Option<usize> {
        for (i, (cx, cy, cw, ch)) in home_slot_matrix_rects().into_iter().enumerate() {
            if (cx..cx + cw).contains(&x) && (cy..cy + ch).contains(&y) {
                return Some(i);
            }
        }
        None
    }

    pub fn pill_at(x: i32, y: i32, primary: &str, show_save: bool) -> Option<Pill> {
        let (by, primary_rect, (sx, sw), save_rect) = home_pill_rects(primary, show_save);
        if !(by..by + PILL_H).contains(&y) {
            return None;
        }
        if let Some((px, pw)) = primary_rect {
            if (px..px + pw).contains(&x) {
                return Some(Pill::Primary);
            }
        }
        if (sx..sx + sw).contains(&x) {
            return Some(Pill::Settings);
        }
        if let Some((qx, qw)) = save_rect {
            if (qx..qx + qw).contains(&x) {
                return Some(Pill::Save);
            }
        }
        None
    }

    pub fn save_card_at(x: i32, y: i32, count: usize) -> Option<usize> {
        let left_x = RAIL_W + 16;
        let card_w = SCREEN_WIDTH as i32 - DETAIL_W - left_x - 16;
        if !(left_x..left_x + card_w).contains(&x) || y < CONTENT_TOP {
            return None;
        }
        for idx in 0..count.min(4) {
            let cy = CONTENT_TOP + idx as i32 * (SAVE_CARD_H + SAVE_CARD_GAP);
            if (cy..cy + SAVE_CARD_H).contains(&y) {
                return Some(idx);
            }
        }
        None
    }

    pub fn save_pill_at(
        x: i32,
        y: i32,
        can_write: bool,
        write_occupied: bool,
        can_load: bool,
    ) -> Option<SavePill> {
        let (by, (bx, bw), write_rect, load_rect) =
            save_pill_rects(can_write, write_occupied, can_load);
        if !(by..by + PILL_H).contains(&y) {
            return None;
        }
        if let Some((lx, lw)) = load_rect {
            if (lx..lx + lw).contains(&x) {
                return Some(SavePill::Load);
            }
        }
        if let Some((wx, ww)) = write_rect {
            if (wx..wx + ww).contains(&x) {
                return Some(SavePill::Write);
            }
        }
        if (bx..bx + bw).contains(&x) {
            return Some(SavePill::Back);
        }
        None
    }

    pub fn grid_field_at(x: i32, y: i32, choice_rows: usize) -> Option<usize> {
        let gx = RAIL_W + 18;
        let right = SCREEN_WIDTH as i32 - PAD;
        let col_w = (right - gx - GRID_GAP_X) / 2;
        if y < CONTENT_TOP {
            return None;
        }
        for idx in 0..choice_rows.min(MAX_SETTINGS_CARDS) {
            let col = (idx % 2) as i32;
            let line = (idx / 2) as i32;
            let fx = gx + col * (col_w + GRID_GAP_X);
            let fy = CONTENT_TOP + line * (GRID_CARD_H + GRID_GAP_Y);
            if (fx..fx + col_w).contains(&x) && (fy..fy + GRID_CARD_H).contains(&y) {
                return Some(idx);
            }
        }
        None
    }

    pub fn settings_session_at(x: i32, y: i32, running_game: bool) -> Option<SessionBtn> {
        if !running_game {
            return None;
        }
        let ((rx, ry, rw, rh), (qx, qy, qw, qh)) = settings_session_rects();
        if (rx..rx + rw).contains(&x) && (ry..ry + rh).contains(&y) {
            return Some(SessionBtn::Restart);
        }
        if (qx..qx + qw).contains(&x) && (qy..qy + qh).contains(&y) {
            return Some(SessionBtn::Quit);
        }
        None
    }

    pub fn settings_back_at(x: i32, y: i32) -> bool {
        let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
        let bw = sprite_pill_width(BtnSprite::Circle, text::BTN_BACK);
        let bx = SCREEN_WIDTH as i32 - PAD - bw;
        (bx..bx + bw).contains(&x) && (by..by + PILL_H).contains(&y)
    }

    pub fn optstrip_hit_at(x: i32, y: i32, row: &SettingRow) -> Option<OptStripHit> {
        if row.options.is_empty() {
            return None;
        }
        let cy = SCREEN_HEIGHT as i32 - BOTTOM_H / 2;
        if !(cy - 18..cy + 18).contains(&y) {
            return None;
        }
        let back_w = sprite_pill_width(BtnSprite::Circle, text::BTN_BACK);
        let back_x = SCREEN_WIDTH as i32 - PAD - back_w;
        let hint_w = sprite_data(BtnSprite::DPad, false).w + 6 + text_width(text::HINT_STEP_OPT, 2);
        let max_right = back_x - 14 - hint_w - 14;

        let mut cx = RAIL_W + 16;
        let l_sd = sprite_data(BtnSprite::LTrigger, true);
        if (cx - 4..cx + l_sd.w + 4).contains(&x) {
            return Some(OptStripHit::Prev);
        }
        cx += l_sd.w + 8;

        let r_sd = sprite_data(BtnSprite::RTrigger, true);
        let chips_limit = max_right - r_sd.w - 8;

        for (idx, label) in row.options.iter().enumerate() {
            let w = chip_width(label);
            if cx + w > chips_limit {
                break;
            }
            if (cx..cx + w).contains(&x) {
                return Some(OptStripHit::Chip(idx));
            }
            cx += w + 6;
        }

        if (cx..cx + r_sd.w + 8).contains(&x) {
            return Some(OptStripHit::Next);
        }
        None
    }

    // -- In-Game Chrome, Docked 60-Key Keyboard & Fullscreen Bar ------------

    pub fn draw_bezel(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32) {
        let outer = self.skin.line_hi;
        let lip = rgba(10, 12, 16, 255);
        // 1px outer frame strictly outside the LCD [x..x+w, y..y+h]
        fill_rect(fb, x - 4, y - 4, w + 8, 1, outer);
        fill_rect(fb, x - 4, y + h + 3, w + 8, 1, outer);
        fill_rect(fb, x - 4, y - 3, 1, h + 6, outer);
        fill_rect(fb, x + w + 3, y - 3, 1, h + 6, outer);
        // 3px inner dark lip strictly outside the LCD [x..x+w, y..y+h]
        fill_rect(fb, x - 3, y - 3, w + 6, 3, lip);
        fill_rect(fb, x - 3, y + h, w + 6, 3, lip);
        fill_rect(fb, x - 3, y, 3, h, lip);
        fill_rect(fb, x + w, y, 3, h, lip);
    }

    /// Non-overlapping fullscreen bottom hardware hint bar (`y = 504..536`).
    /// Returns `(x, y, w, h)` of the painted capsule.
    pub fn fullscreen_bar_rect() -> (i32, i32, i32, i32) {
        let items = [
            (BtnSprite::Select, None, text::FULL_HINT_KBD),
            (BtnSprite::Square, None, text::FULL_HINT_SAVE),
            (BtnSprite::LTrigger, Some(BtnSprite::RTrigger), text::FULL_HINT_PERF),
            (BtnSprite::Start, None, text::FULL_HINT_MENU),
        ];
        let mut w = 32;
        for (i, (s1, s2, lbl)) in items.iter().enumerate() {
            if i > 0 {
                w += 18;
            }
            w += sprite_data(*s1, true).w + 5;
            if let Some(s2) = s2 {
                w += sprite_data(*s2, true).w + 4;
            }
            w += text_width(lbl, 2);
        }
        let x = (SCREEN_WIDTH as i32 - w) / 2;
        (x, FULLSCREEN_BAR_Y, w, FULLSCREEN_BAR_H)
    }

    pub fn draw_fullscreen_bar(&self, fb: &mut [u32]) -> (i32, i32, i32, i32) {
        let sk = self.skin;
        let (bx, by, bw, bh) = Self::fullscreen_bar_rect();
        round_frame(fb, bx, by, bw, bh, bh / 2, sk.line, sk.bar_bg);
        let cy = by + bh / 2;
        let mut cx = bx + 16;
        cx = self.draw_sprite_hint(fb, cx, cy, &[BtnSprite::Select], true, text::FULL_HINT_KBD) + 18;
        cx = self.draw_sprite_hint(fb, cx, cy, &[BtnSprite::Square], true, text::FULL_HINT_SAVE) + 18;
        cx = self.draw_sprite_hint(
            fb,
            cx,
            cy,
            &[BtnSprite::LTrigger, BtnSprite::RTrigger],
            true,
            text::FULL_HINT_PERF,
        ) + 18;
        let _ = self.draw_sprite_hint(fb, cx, cy, &[BtnSprite::Start], true, text::FULL_HINT_MENU);
        (bx, by, bw, bh)
    }

    pub fn fullscreen_bar_at(x: i32, y: i32) -> Option<KbdShortcut> {
        let (bx, by, bw, bh) = Self::fullscreen_bar_rect();
        if !(bx..bx + bw).contains(&x) || !(by..by + bh).contains(&y) {
            return None;
        }
        let rel = (x - bx) * 4 / bw.max(1);
        match rel {
            0 => Some(KbdShortcut::ToggleKeyboard),
            1 => Some(KbdShortcut::OpenSaves),
            2 => Some(KbdShortcut::TogglePerfHud),
            _ => Some(KbdShortcut::OpenMenu),
        }
    }

    pub fn kbd_shortcut_at(x: i32, y: i32) -> Option<KbdShortcut> {
        use crate::input_map::TOP_RIGHT_CARD_RECT;
        let (rx, ry, rw, rh) = TOP_RIGHT_CARD_RECT;
        if !(rx..rx + rw).contains(&x) || !(ry..ry + rh).contains(&y) {
            return None;
        }
        let col = if x < rx + rw / 2 { 0 } else { 1 };
        let row = if y < ry + rh / 2 { 0 } else { 1 };
        match (row, col) {
            (0, 0) => Some(KbdShortcut::ToggleKeyboard),
            (0, 1) => Some(KbdShortcut::OpenMenu),
            (1, 0) => Some(KbdShortcut::OpenSaves),
            _ => Some(KbdShortcut::TogglePerfHud),
        }
    }

    pub fn keycap_colors(&self, group: crate::input_map::KeyGroup, pressed: bool) -> (u32, u32) {
        use crate::input_map::KeyGroup;
        let sk = self.skin;
        if pressed {
            return (sk.menu_sel, sk.on_sel);
        }
        match group {
            KeyGroup::AlphaNum => (sk.keyboard_key, legible(sk.keyboard_key, sk.text_main, sk.menu_bg)),
            KeyGroup::Function => (sk.kbd_fn, legible(sk.kbd_fn, sk.text_main, sk.on_sel)),
            KeyGroup::System => (sk.kbd_sys, legible(sk.kbd_sys, sk.text_dim, sk.text_main)),
            KeyGroup::Direction => (sk.kbd_dir_bg, legible(sk.kbd_dir_bg, sk.kbd_dir_ink, sk.text_main)),
            KeyGroup::Confirm => (sk.primary, legible(sk.primary, sk.on_primary, sk.text_main)),
            KeyGroup::Action => (sk.kbd_act_bg, legible(sk.kbd_act_bg, sk.kbd_act_ink, sk.text_main)),
        }
    }

    fn draw_kbd_panel(&self, fb: &mut [u32], rect: (i32, i32, i32, i32)) {
        let (x, y, w, h) = rect;
        round_frame(fb, x, y, w, h, 10, self.skin.line, self.skin.keyboard_bg);
    }

    pub fn draw_keyboard(&self, fb: &mut [u32]) {
        use crate::input_map::{
            BOTTOM_DECK_RECT, LEFT_WING_RECT, RIGHT_WING_RECT, TOP_LEFT_CARD_RECT,
            TOP_RIGHT_CARD_RECT,
        };
        let sk = self.skin;

        // 1. Top-Left BBK 4988 Hardware Nameplate Card (10, 14, 216, 82).
        self.draw_kbd_panel(fb, TOP_LEFT_CARD_RECT);
        let (lx, ly, lw, _) = TOP_LEFT_CARD_RECT;
        let brand_ink = legible(sk.keyboard_bg, sk.accent, sk.text_main);
        draw_text(fb, lx + 12, ly + 13, text::KEYBOARD_BRAND, brand_ink, 2);

        let fps_txt = format!("{}FPS", self.fps_hint.clamp(1, 60));
        let fw = text_width(&fps_txt, 2) + 10;
        let fx = lx + lw - 10 - fw;
        round_frame(fb, fx, ly + 11, fw, 20, 5, sk.saved_line, sk.saved_bg);
        draw_text(fb, fx + 5, ly + 13, &fps_txt, sk.saved_ink, 2);

        fill_rect(fb, lx + 12, ly + 41, lw - 24, 1, sk.line);

        let sub_left = if self.active_game_title.is_empty() {
            text::KEYBOARD_SUBTITLE.to_string()
        } else {
            clean_game_title(&self.active_game_title).to_string()
        };
        draw_text(fb, lx + 12, ly + 52, clip_text(&sub_left, 102, 2), sk.text_dim, 2);
        let td_sd = sprite_data(BtnSprite::TouchScreen, true);
        let td_w = td_sd.w + 4 + text_width(text::KBD_TOUCH_DIRECT, 2);
        let td_x = lx + lw - 10 - td_w;
        self.draw_sprite(fb, BtnSprite::TouchScreen, td_x, ly + 52, true);
        draw_text(fb, td_x + td_sd.w + 4, ly + 52, text::KBD_TOUCH_DIRECT, sk.text_dim, 2);

        // 2. Top-Right PS Vita Hardware Sprite Shortcut Card (734, 14, 216, 82).
        self.draw_kbd_panel(fb, TOP_RIGHT_CARD_RECT);
        let (rx, ry, rw, _) = TOP_RIGHT_CARD_RECT;
        let col2_x = rx + rw / 2 + 8;

        // Top-left cell: [SELECT] 隐藏键盘
        let sel_sd = sprite_data(BtnSprite::Select, true);
        self.draw_sprite(fb, BtnSprite::Select, rx + 10, ry + 14, true);
        draw_text(fb, rx + 10 + sel_sd.w + 4, ry + 14, text::KBD_SHORT_HIDE, sk.text_main, 2);

        // Top-right cell: [START] 菜单
        let st_sd = sprite_data(BtnSprite::Start, true);
        self.draw_sprite(fb, BtnSprite::Start, col2_x, ry + 14, true);
        draw_text(fb, col2_x + st_sd.w + 4, ry + 14, text::KBD_SHORT_MENU, sk.text_main, 2);

        // Bottom-left cell: [□] 即时存档
        let sq_sd = sprite_data(BtnSprite::Square, true);
        self.draw_sprite(fb, BtnSprite::Square, rx + 10, ry + 50, true);
        draw_text(fb, rx + 10 + sq_sd.w + 5, ry + 51, text::KBD_SHORT_SAVE, sk.text_dim, 2);

        // Bottom-right cell: [L][R] 帧率窗
        let l_sd = sprite_data(BtnSprite::LTrigger, true);
        let r_sd = sprite_data(BtnSprite::RTrigger, true);
        self.draw_sprite(fb, BtnSprite::LTrigger, col2_x, ry + 51, true);
        self.draw_sprite(fb, BtnSprite::RTrigger, col2_x + l_sd.w + 2, ry + 51, true);
        draw_text(fb, col2_x + l_sd.w + r_sd.w + 5, ry + 51, text::KBD_SHORT_PERF, sk.text_dim, 2);

        // 3. Left & Right Functional Wings + Bottom 4988 Main Deck.
        self.draw_kbd_panel(fb, LEFT_WING_RECT);
        let lt_w = text_width(text::KEYBOARD_LEFT_TITLE, 2);
        draw_text(
            fb,
            LEFT_WING_RECT.0 + (LEFT_WING_RECT.2 - lt_w) / 2,
            LEFT_WING_RECT.1 + 9,
            text::KEYBOARD_LEFT_TITLE,
            sk.text_dim,
            2,
        );

        self.draw_kbd_panel(fb, RIGHT_WING_RECT);
        let rt_w = text_width(text::KEYBOARD_RIGHT_TITLE, 2);
        draw_text(
            fb,
            RIGHT_WING_RECT.0 + (RIGHT_WING_RECT.2 - rt_w) / 2,
            RIGHT_WING_RECT.1 + 9,
            text::KEYBOARD_RIGHT_TITLE,
            sk.text_dim,
            2,
        );

        self.draw_kbd_panel(fb, BOTTOM_DECK_RECT);

        // 4. Tactile 60 Keycaps.
        for (k, pressed) in &self.keyboard {
            let x = k.x as i32;
            let y = k.y as i32;
            let w = k.w as i32;
            let h = k.h as i32;
            let (bg, ink) = self.keycap_colors(k.group, *pressed);
            let border = if *pressed {
                sk.menu_sel_hi
            } else {
                match k.group {
                    crate::input_map::KeyGroup::Direction => sk.kbd_dir_line,
                    crate::input_map::KeyGroup::Confirm => sk.primary_hi,
                    _ => sk.kbd_key_line,
                }
            };
            round_frame(fb, x, y, w, h, KEY_R, border, bg);
            if k.group != crate::input_map::KeyGroup::System && !*pressed {
                fill_rect(fb, x + KEY_R, y + h - 2, w - 2 * KEY_R, 1, border);
            }

            let label = clip_text(text::key_label(k.key), w - 8, 2);
            let label_w = text_width(label, 2);
            let tx = x + ((w - label_w).max(2)) / 2;
            let ty = y + ((h - 16).max(0)) / 2;
            draw_text(fb, tx, ty, label, ink, 2);
        }
    }

    pub fn message_visible(&self, now_ms: u64) -> bool {
        self.message.as_ref().is_some_and(|(_, at)| now_ms.saturating_sub(*at) <= 2000)
    }

    /// Bounding box `(x, y, w, h)` and stable content+skin key for the active
    /// transient toast capsule, or `None` once expired.
    pub fn message_rect_and_key(&self, now_ms: u64) -> Option<((i32, i32, i32, i32), u64)> {
        let (msg, at) = self.message.as_ref()?;
        if now_ms.saturating_sub(*at) > 2000 {
            return None;
        }
        let w = (text_width(msg, 2) + 46).min(SCREEN_WIDTH as i32 - 24);
        let x = (SCREEN_WIDTH as i32 - w) / 2;
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for &b in msg.as_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
        h = (h ^ self.skin.panel_head as u64).wrapping_mul(0x100_0000_01b3);
        h = (h ^ self.skin.green as u64).wrapping_mul(0x100_0000_01b3);
        h = (h ^ self.skin.text_main as u64).wrapping_mul(0x100_0000_01b3);
        Some(((x, 14, w, 34), h))
    }

    pub fn draw_message(&self, fb: &mut [u32], now_ms: u64) {
        if let Some((msg, at)) = &self.message {
            if now_ms.saturating_sub(*at) > 2000 {
                return;
            }
            let sk = self.skin;
            let w = (text_width(msg, 2) + 46).min(SCREEN_WIDTH as i32 - 24);
            let x = (SCREEN_WIDTH as i32 - w) / 2;
            round_frame(fb, x, 14, w, 34, TOAST_R, sk.green, sk.panel_head);
            fill_round(fb, x + 14, 27, 8, 8, [4; 4], sk.green);
            draw_text(fb, x + 28, 23, clip_text(msg, w - 42, 2), sk.text_main, 2);
        }
    }
}

// ---------------------------------------------------------------------------
// Rail icons
// ---------------------------------------------------------------------------

type IconShape = (i32, i32, i32, i32, i32, bool);

const ICON_PAD: [IconShape; 6] = [
    (2, 6, 20, 12, 4, true),
    (4, 8, 16, 8, 2, false),
    (7, 9, 2, 6, 1, true),
    (5, 11, 6, 2, 1, true),
    (15, 9, 2, 2, 1, true),
    (17, 12, 2, 2, 1, true),
];
const ICON_FLOPPY: [IconShape; 6] = [
    (3, 3, 18, 18, 3, true),
    (5, 5, 14, 14, 2, false),
    (7, 3, 10, 6, 1, true),
    (9, 4, 6, 3, 1, false),
    (7, 13, 10, 5, 1, true),
    (9, 14, 6, 3, 1, false),
];
const ICON_FADER: [IconShape; 6] = [
    (3, 6, 18, 2, 1, true),
    (3, 12, 18, 2, 1, true),
    (3, 18, 18, 2, 1, true),
    (6, 4, 6, 6, 3, true),
    (13, 10, 6, 6, 3, true),
    (8, 16, 6, 6, 3, true),
];
const ICON_KEYBOARD: [IconShape; 7] = [
    (2, 5, 20, 14, 3, true),
    (4, 7, 16, 10, 2, false),
    (6, 9, 2, 2, 1, true),
    (9, 9, 2, 2, 1, true),
    (12, 9, 2, 2, 1, true),
    (15, 9, 2, 2, 1, true),
    (6, 13, 12, 2, 1, true),
];

fn draw_icon(fb: &mut [u32], idx: usize, ox: i32, oy: i32, ink: u32, cut: u32) {
    let shapes: &[IconShape] = match idx {
        0 => &ICON_PAD,
        1 => &ICON_FLOPPY,
        2 => &ICON_FADER,
        _ => &ICON_KEYBOARD,
    };
    for (x, y, w, h, r, is_ink) in shapes {
        let color = if *is_ink { ink } else { cut };
        fill_round(fb, ox + x, oy + y, *w, *h, [*r; 4], color);
    }
}

// ---------------------------------------------------------------------------
// Pixel primitives & Anti-aliased font rasterizer
// ---------------------------------------------------------------------------

pub fn fill_rect(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, color: u32) {
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(SCREEN_WIDTH as i32);
    let y1 = (y + h).min(SCREEN_HEIGHT as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let sx = x0 as usize;
    let ex = x1 as usize;
    for py in y0..y1 {
        let row = py as usize * SCREEN_WIDTH;
        fb[row + sx..row + ex].fill(color);
    }
}

const MAX_LUT_RADIUS: usize = 16;

/// Precomputed 4x4 subpixel disc coverage (`0..=255`) for top-left quadrant
/// offsets `(dx, dy)` at integer radii `1..=16`, eliminating 16 float distance
/// evaluations per rounded-corner pixel at runtime.
const DISC_LUT: [[[u8; MAX_LUT_RADIUS]; MAX_LUT_RADIUS]; MAX_LUT_RADIUS + 1] = {
    let mut lut = [[[0u8; MAX_LUT_RADIUS]; MAX_LUT_RADIUS]; MAX_LUT_RADIUS + 1];
    let mut rad = 1usize;
    while rad <= MAX_LUT_RADIUS {
        let r8 = (rad as i32) * 8;
        let r2 = r8 * r8;
        let mut dy = 0usize;
        while dy < rad {
            let mut dx = 0usize;
            while dx < rad {
                let mut hits = 0u32;
                let mut j = 0i32;
                while j < 4 {
                    let fy = (dy as i32 - rad as i32) * 8 + 2 * j + 1;
                    let mut i = 0i32;
                    while i < 4 {
                        let fx = (dx as i32 - rad as i32) * 8 + 2 * i + 1;
                        if fx * fx + fy * fy <= r2 {
                            hits += 1;
                        }
                        i += 1;
                    }
                    j += 1;
                }
                lut[rad][dy][dx] = ((hits * 255) / 16) as u8;
                dx += 1;
            }
            dy += 1;
        }
        rad += 1;
    }
    lut
};

fn disc_coverage(px: i32, py: i32, cx: f32, cy: f32, radius: f32) -> u32 {
    let mut hits = 0u32;
    for j in 0..4 {
        for i in 0..4 {
            let dx = px as f32 + (i as f32 + 0.5) * 0.25 - cx;
            let dy = py as f32 + (j as f32 + 0.5) * 0.25 - cy;
            if dx * dx + dy * dy <= radius * radius {
                hits += 1;
            }
        }
    }
    hits * 255 / 16
}

#[inline(always)]
fn corner_coverage(rad: i32, lut_x: i32, lut_y: i32, px: i32, py: i32, cx: f32, cy: f32) -> u32 {
    if (1..=MAX_LUT_RADIUS as i32).contains(&rad) {
        DISC_LUT[rad as usize][lut_y as usize][lut_x as usize] as u32
    } else {
        disc_coverage(px, py, cx, cy, rad as f32)
    }
}

fn blend_px(fb: &mut [u32], x: i32, y: i32, color: u32, coverage: u32) {
    if coverage == 0 || x < 0 || y < 0 || x >= SCREEN_WIDTH as i32 || y >= SCREEN_HEIGHT as i32 {
        return;
    }
    let idx = y as usize * SCREEN_WIDTH + x as usize;
    if coverage >= 255 {
        fb[idx] = color;
        return;
    }
    let dst = fb[idx];
    if (dst >> 24) == 0 {
        fb[idx] = (coverage << 24) | (color & 0x00ff_ffff);
        return;
    }
    let mix = |shift: u32| -> u32 {
        let s = ((color >> shift) & 0xff) as i32;
        let d = ((dst >> shift) & 0xff) as i32;
        (d + (s - d) * coverage as i32 / 255) as u32
    };
    fb[idx] = 0xff00_0000 | (mix(16) << 16) | (mix(8) << 8) | mix(0);
}

#[allow(clippy::too_many_arguments)]
fn fill_round_rows(
    fb: &mut [u32],
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radii: [i32; 4],
    color: u32,
    row_start: i32,
    row_end: i32,
) {
    if w <= 0 || h <= 0 || row_start >= row_end {
        return;
    }
    let limit = w.min(h) / 2;
    let r = [
        radii[0].clamp(0, limit),
        radii[1].clamp(0, limit),
        radii[2].clamp(0, limit),
        radii[3].clamp(0, limit),
    ];
    for row in row_start.max(0)..row_end.min(h) {
        let py = y + row;
        if py < 0 || py >= SCREEN_HEIGHT as i32 {
            continue;
        }
        let left = if row < r[0] {
            Some((r[0], row, true))
        } else if row >= h - r[3] {
            Some((r[3], row - (h - r[3]), false))
        } else {
            None
        };
        let right = if row < r[1] {
            Some((r[1], row, true))
        } else if row >= h - r[2] {
            Some((r[2], row - (h - r[2]), false))
        } else {
            None
        };
        let left_rad = left.map_or(0, |c| c.0);
        let right_rad = right.map_or(0, |c| c.0);
        if let Some((rad, local_y, is_top)) = left {
            let cy = if is_top { y + rad } else { y + h - rad };
            let lut_y = if is_top { local_y } else { rad - 1 - local_y };
            let cx = (x + rad) as f32;
            for dx in 0..rad {
                let cov = corner_coverage(rad, dx, lut_y, x + dx, py, cx, cy as f32);
                blend_px(fb, x + dx, py, color, cov);
            }
        }
        let inner_w = w - left_rad - right_rad;
        if inner_w > 0 {
            fill_rect(fb, x + left_rad, py, inner_w, 1, color);
        }
        if let Some((rad, local_y, is_top)) = right {
            let cy = if is_top { y + rad } else { y + h - rad };
            let lut_y = if is_top { local_y } else { rad - 1 - local_y };
            let cx = (x + w - rad) as f32;
            for dx in 0..rad {
                let px = x + w - rad + dx;
                let lut_x = rad - 1 - dx;
                let cov = corner_coverage(rad, lut_x, lut_y, px, py, cx, cy as f32);
                blend_px(fb, px, py, color, cov);
            }
        }
    }
}

pub fn fill_round(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, radii: [i32; 4], color: u32) {
    fill_round_rows(fb, x, y, w, h, radii, color, 0, h);
}

pub fn round_frame(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, radius: i32, border: u32, body: u32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let r = radius.clamp(0, w.min(h) / 2);
    let cap = r.max(1);
    if w < 2 || h <= 2 * cap {
        fill_round(fb, x, y, w, h, [radius; 4], border);
        fill_round(
            fb,
            x + 1,
            y + 1,
            w - 2,
            h - 2,
            [(radius - 1).max(0); 4],
            body,
        );
        return;
    }
    let body_r = [(r - 1).max(0); 4];
    fill_round_rows(fb, x, y, w, h, [r; 4], border, 0, cap);
    fill_round_rows(fb, x + 1, y + 1, w - 2, h - 2, body_r, body, 0, cap - 1);

    let mid_h = h - 2 * cap;
    fill_rect(fb, x, y + cap, 1, mid_h, border);
    if w > 2 {
        fill_rect(fb, x + 1, y + cap, w - 2, mid_h, body);
    }
    fill_rect(fb, x + w - 1, y + cap, 1, mid_h, border);

    fill_round_rows(fb, x, y, w, h, [r; 4], border, h - cap, h);
    fill_round_rows(
        fb,
        x + 1,
        y + 1,
        w - 2,
        h - 2,
        body_r,
        body,
        (h - 2) - (cap - 1),
        h - 2,
    );
}

#[inline]
fn cjk_scale(scale: u32) -> u32 {
    (scale / 2).max(1)
}

#[inline]
pub fn advance(c: char, scale: u32) -> i32 {
    let s = cjk_scale(scale) as i32;
    if c.is_ascii() {
        latin_font::WIDTH as i32 * s
    } else {
        cjk_font::WIDTH as i32 * s
    }
}

pub fn text_width(text: &str, scale: u32) -> i32 {
    text.chars().map(|c| advance(c, scale)).sum()
}

pub fn clip_text(text: &str, max_px: i32, scale: u32) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        let a = advance(c, scale);
        if used + a > max_px {
            return &text[..i];
        }
        used += a;
    }
    text
}

pub fn draw_text(fb: &mut [u32], x: i32, y: i32, text: &str, color: u32, scale: u32) -> i32 {
    let mut cursor = x;
    let s = cjk_scale(scale);
    for c in text.chars() {
        if c.is_ascii() {
            if let Some(cell) = latin_cell(c as u8, s) {
                draw_cell(fb, cursor, y, cell, color);
            }
            cursor += latin_font::WIDTH as i32 * s as i32;
            continue;
        }
        match cjk_cell(c, s) {
            Some(cell) => draw_cell(fb, cursor, y, cell, color),
            None => {
                let s = s as i32;
                fill_rect(fb, cursor, y + 4 * s, 12 * s, s, color);
                fill_rect(fb, cursor, y + 11 * s, 12 * s, s, color);
            }
        }
        cursor += cjk_font::WIDTH as i32 * s as i32;
    }
    cursor
}

type Cell = (&'static [u8], usize, usize, u32);

fn latin_cell(b: u8, s: u32) -> Option<Cell> {
    if s >= 2 {
        if let Some(bits) = latin_font::glyph32(b) {
            return Some((bits, latin_font::TITLE_W, latin_font::TITLE_H, 1));
        }
    }
    let bits = latin_font::glyph(b)?;
    Some((bits, latin_font::WIDTH, latin_font::HEIGHT, s))
}

fn cjk_cell(c: char, s: u32) -> Option<Cell> {
    if s >= 2 {
        if let Some(bits) = cjk_font::glyph32(c) {
            return Some((bits, cjk_font::TITLE_W, cjk_font::TITLE_H, 1));
        }
    }
    let bits = cjk_font::glyph(c)?;
    Some((bits, cjk_font::WIDTH, cjk_font::HEIGHT, s))
}

fn draw_cell(fb: &mut [u32], x: i32, y: i32, cell: Cell, color: u32) {
    let (bits, w, h, s) = cell;
    draw_bitmap(fb, x, y, w, h, color, s, |cx, cy| {
        cjk_font::coverage(bits, w, cx, cy)
    });
}

fn draw_bitmap<F>(
    fb: &mut [u32],
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    color: u32,
    scale: u32,
    ink: F,
) where
    F: Fn(usize, usize) -> u32,
{
    if w == 0 || h == 0 {
        return;
    }
    let s = scale.max(1) as i32;
    let sample = |o: i32, len: usize| {
        let pos = (o * 2 + 1) * 128 / s - 128;
        let base = pos.div_euclid(256);
        let frac = (pos - base * 256) as u32;
        let i0 = base.clamp(0, len as i32 - 1) as usize;
        (i0, (i0 + 1).min(len - 1), frac)
    };

    for oy in 0..h as i32 * s {
        let (y0, y1, wy) = sample(oy, h);
        for ox in 0..w as i32 * s {
            let (x0, x1, wx) = sample(ox, w);
            let top = (ink(x0, y0) * (256 - wx) + ink(x1, y0) * wx) >> 8;
            let bottom = (ink(x0, y1) * (256 - wx) + ink(x1, y1) * wx) >> 8;
            let coverage = (top * (256 - wy) + bottom * wy) >> 8;
            blend_pixel(fb, x + ox, y + oy, color, coverage);
        }
    }
}

#[inline]
fn blend_pixel(fb: &mut [u32], x: i32, y: i32, color: u32, alpha: u32) {
    if alpha == 0 || x < 0 || y < 0 || x >= SCREEN_WIDTH as i32 || y >= SCREEN_HEIGHT as i32 {
        return;
    }
    let idx = y as usize * SCREEN_WIDTH + x as usize;
    let Some(slot) = fb.get_mut(idx) else {
        return;
    };
    if alpha >= 255 {
        *slot = color;
        return;
    }
    let dst = *slot;
    let inv = 255 - alpha;
    let ch = |shift: u32| {
        let t = ((dst >> shift) & 0xFF) * inv + ((color >> shift) & 0xFF) * alpha + 128;
        (t + (t >> 8)) >> 8
    };
    *slot = 0xFF00_0000 | (ch(16) << 16) | (ch(8) << 8) | ch(0);
}

#[allow(dead_code)]
pub fn is_ascii_drawable(text: &str) -> bool {
    text.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

#[allow(dead_code)]
pub const FONT_GLYPH_COUNT: usize = FONT_DATA.len();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_map::touch_keyboard;

    const HINT: &str = "× 启动   △ 设置";

    fn fb() -> Vec<u32> {
        vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT]
    }

    fn info(name: &str) -> InfoPanel {
        InfoPanel {
            title: name.to_string(),
            fields: vec![
                ("原始文件名".to_string(), name.to_string()),
                ("卡带体积".to_string(), "304.9 KB".to_string()),
                ("显示预设".to_string(), "5倍 · 灰滤镜".to_string()),
                ("固件目录".to_string(), "firmware/a4980".to_string()),
            ],
            primary: text::BTN_START.to_string(),
            model_tag: "GAM · A4980".to_string(),
            slot_occupied: Some([true, true, false, true]),
            sram_present: true,
            can_open_saves: true,
            ..Default::default()
        }
    }

    #[test]
    fn home_selection_is_a_capsule_clear_of_the_scrollbar() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..152)
            .map(|i| MenuEntry::new(&format!("Game {i:02}")))
            .collect();
        let mut fb = fb();
        ui.draw_home(&mut fb, "步步高游戏库", &items, 0, &info("x.gam"), HINT);

        let x = RAIL_W + 16;
        let iy = CONTENT_TOP;
        let row_w = SCREEN_WIDTH as i32 - DETAIL_W - 8 - x - SCROLL_W - 10;
        let at = |x: i32, y: i32| fb[y as usize * SCREEN_WIDTH + x as usize];
        let mid = iy + ROW_H / 2;

        assert_ne!(at(x, iy), MENU_SEL, "top-left corner must be rounded");
        assert_eq!(at(x + 4, mid), MENU_SEL, "interior of selected row is MENU_SEL");

        let track_x = x + row_w + 6;
        for y in iy..iy + ROW_H {
            for tx in track_x..track_x + SCROLL_W {
                assert_ne!(at(tx, y), MENU_SEL, "selection covers scrollbar at ({tx},{y})");
            }
        }
    }

    #[test]
    fn rows_with_a_save_carry_the_dot_and_saved_badge() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items = vec![MenuEntry::new("A.gam").with_save(), MenuEntry::new("B.gam")];
        let mut fb = fb();
        ui.draw_home(&mut fb, "步步高游戏库", &items, 1, &info("B.gam"), HINT);

        let x = RAIL_W + 16 + 12;
        let dot_hits = |row: i32| -> usize {
            let iy = CONTENT_TOP + row * ROW_H;
            let dy = iy + (ROW_H - 2 - DOT_D) / 2;
            let mut hits = 0;
            for dxi in 0..DOT_D {
                for dyi in 0..DOT_D {
                    if fb[(dy + dyi) as usize * SCREEN_WIDTH + (x + dxi) as usize] == DECK.green {
                        hits += 1;
                    }
                }
            }
            hits
        };
        assert!(dot_hits(0) > 20, "saved row has no dot");
        assert_eq!(dot_hits(1), 0, "unsaved row gained a dot");
        assert!(fb.iter().any(|&p| p == DECK.saved_bg), "saved badge fill not painted");
    }

    #[test]
    fn rail_highlights_the_current_page_and_bottom_return_cell_hits() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let cell_on = |fb: &[u32], idx: usize| -> usize {
            let cx = (RAIL_W - CELL) / 2;
            let cy = CELL_TOP + idx as i32 * (CELL + CELL_GAP);
            let mut hits = 0;
            for y in 0..CELL {
                for x in 0..CELL {
                    if fb[(cy + y) as usize * SCREEN_WIDTH + (cx + x) as usize] == DECK.menu_sel {
                        hits += 1;
                    }
                }
            }
            hits
        };
        let items = vec![MenuEntry::new("A.gam")];
        let mut home = fb();
        ui.draw_home(&mut home, "t", &items, 0, &info("A.gam"), HINT);
        assert!(cell_on(&home, 0) > 200);
        assert!(cell_on(&home, 1) < 20);

        let rows = vec![SettingRow::action("槽位 1", "", "保存")];
        let mut save = fb();
        ui.draw_page(&mut save, "t", "存档槽位", "说明", &rows, 0, HINT);
        assert!(cell_on(&save, 1) > 200);

        let set_rows = vec![SettingRow::choice("缩放", "5倍".into(), "说明", vec!["4倍".into(), "5倍".into()])];
        let mut set = fb();
        ui.draw_settings(&mut set, "t", &set_rows, 0, HINT);
        assert!(cell_on(&set, 2) > 200);

        assert_eq!(Ui::rail_cell_at(RAIL_W / 2, RAIL_RETURN_Y + CELL / 2), Some(3));
    }

    #[test]
    fn hit_tests_land_on_painted_geometry() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..20)
            .map(|i| MenuEntry::new(&format!("G{i:02}.gam")))
            .collect();
        let panel = info("搬运工.gam");
        let mut buffer = fb();
        ui.draw_home(&mut buffer, "步步高游戏库", &items, 3, &panel, HINT);

        assert_eq!(Ui::rail_cell_at(RAIL_W / 2, CELL_TOP + CELL / 2), Some(0));
        assert_eq!(Ui::rail_cell_at(RAIL_W + 4, CELL_TOP + CELL / 2), None);

        let (first, rows) = list_window(items.len(), 3);
        let rel = 3 - first;
        assert!(rel < rows);
        assert_eq!(
            Ui::list_row_at(RAIL_W + 40, CONTENT_TOP + rel as i32 * ROW_H + ROW_H / 2),
            Some(rel)
        );

        let (by, primary_rect, (sx, sw), save_rect) = home_pill_rects(&panel.primary, true);
        let (px, pw) = primary_rect.unwrap();
        let (qx, qw) = save_rect.unwrap();
        assert_eq!(Ui::pill_at(px + pw / 2, by + PILL_H / 2, &panel.primary, true), Some(Pill::Primary));
        assert_eq!(Ui::pill_at(sx + sw / 2, by + PILL_H / 2, &panel.primary, true), Some(Pill::Settings));
        assert_eq!(Ui::pill_at(qx + qw / 2, by + PILL_H / 2, &panel.primary, true), Some(Pill::Save));

        // 4-slot matrix on Home inspector card is tappable.
        let slot_rects = home_slot_matrix_rects();
        assert_eq!(Ui::home_slot_at(slot_rects[1].0 + 10, slot_rects[1].1 + 10), Some(1));
    }

    #[test]
    fn every_skin_keeps_all_deck3_surfaces_legible() {
        for sk in SKINS {
            let pairs = [
                ("selection label", sk.menu_sel, sk.on_sel),
                ("selection subtext", sk.menu_sel, sk.on_sel_sub),
                ("selection inner chip", sk.sel_chip_bg, sk.sel_chip_ink),
                ("saved badge", sk.saved_bg, sk.saved_ink),
                ("primary pill", sk.primary, sk.on_primary),
                ("card value", sk.panel_bg, sk.text_main),
                ("card label", sk.panel_bg, sk.text_dim),
                ("counter", sk.panel_bg, sk.accent),
                ("hint text", sk.bar_bg, sk.text_dim),
                ("empty-state text", sk.menu_bg, sk.text_dim),
            ];
            for (name, bg, ink) in pairs {
                let ratio = contrast(bg, ink);
                assert!(
                    ratio >= MIN_CONTRAST,
                    "{name} {ink:#010x} on {bg:#010x} is {ratio:.2}:1 in {sk:?}"
                );
            }
            let mut ui = Ui::new(&touch_keyboard());
            ui.skin = sk;
            for group in [
                crate::input_map::KeyGroup::AlphaNum,
                crate::input_map::KeyGroup::Function,
                crate::input_map::KeyGroup::System,
                crate::input_map::KeyGroup::Direction,
                crate::input_map::KeyGroup::Confirm,
                crate::input_map::KeyGroup::Action,
            ] {
                for pressed in [false, true] {
                    let (bg, ink) = ui.keycap_colors(group, pressed);
                    let ratio = contrast(bg, ink);
                    assert!(
                        ratio >= MIN_CONTRAST,
                        "keyboard {group:?} pressed={pressed}: {ink:#010x} on {bg:#010x} is {ratio:.2}:1"
                    );
                }
            }
        }
        // Paper skin keeps fresh coral-red primary matching selection.
        assert_eq!(PAPER.primary, PAPER.menu_sel);
    }

    #[test]
    fn button_sprites_render_non_transparent_pixels() {
        let ui = Ui::new(&[]);
        let mut buf = fb();
        for (i, sp) in [
            BtnSprite::Circle,
            BtnSprite::Cross,
            BtnSprite::Triangle,
            BtnSprite::Square,
            BtnSprite::LTrigger,
            BtnSprite::RTrigger,
            BtnSprite::Start,
            BtnSprite::Select,
            BtnSprite::DPad,
            BtnSprite::TouchScreen,
        ]
        .into_iter()
        .enumerate()
        {
            ui.draw_sprite(&mut buf, sp, 10 + i as i32 * 50, 20, false);
        }
        let painted = buf.iter().filter(|&&p| p != 0).count();
        assert!(painted > 1500, "sprites painted too few pixels: {painted}");
    }

    #[test]
    fn disc_lut_and_single_pass_round_frame_match_reference_pixel_for_pixel() {
        fn ref_fill_round(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, radius: i32, color: u32) {
            if w <= 0 || h <= 0 {
                return;
            }
            let r = radius.clamp(0, w.min(h) / 2);
            for row in 0..h {
                let py = y + row;
                let side = if row < r {
                    Some((r, y + r))
                } else if row >= h - r {
                    Some((r, y + h - r))
                } else {
                    None
                };
                let rad = side.map_or(0, |c| c.0);
                if let Some((rad, cy)) = side {
                    let cx_l = (x + rad) as f32;
                    let cx_r = (x + w - rad) as f32;
                    for dx in 0..rad {
                        blend_px(
                            fb,
                            x + dx,
                            py,
                            color,
                            disc_coverage(x + dx, py, cx_l, cy as f32, rad as f32),
                        );
                        let px = x + w - rad + dx;
                        blend_px(
                            fb,
                            px,
                            py,
                            color,
                            disc_coverage(px, py, cx_r, cy as f32, rad as f32),
                        );
                    }
                }
                if w - 2 * rad > 0 {
                    fill_rect(fb, x + rad, py, w - 2 * rad, 1, color);
                }
            }
        }

        let mut actual = vec![DECK.menu_bg; SCREEN_WIDTH * SCREEN_HEIGHT];
        let mut expected = actual.clone();
        for (i, &rad) in [0, 1, 4, 6, 9, 10, 14, 16, 18].iter().enumerate() {
            let x = 20 + (i as i32 % 3) * 290;
            let y = 16 + (i as i32 / 3) * 160;
            let w = 240 + (i as i32 % 2) * 17;
            let h = 96 + (i as i32 % 3) * 11;
            round_frame(&mut actual, x, y, w, h, rad, DECK.line_hi, DECK.panel_bg);
            ref_fill_round(&mut expected, x, y, w, h, rad, DECK.line_hi);
            ref_fill_round(
                &mut expected,
                x + 1,
                y + 1,
                w - 2,
                h - 2,
                (rad - 1).max(0),
                DECK.panel_bg,
            );
        }
        assert_eq!(actual, expected);
    }
}
