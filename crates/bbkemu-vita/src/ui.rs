//! Software rasterized UI drawn directly into the 960x544 ABGR framebuffer:
//! the Deck 2 menu pages (icon rail + title strip + rows + detail column +
//! action pills), the touch keyboard, the in-game bezel and transient
//! messages.
//!
//! Text uses two embedded anti-aliased bitmap fonts: 16x16 hanzi (see
//! [`crate::cjk_font`]) and half-width 8x16 Latin (see [`crate::latin_font`]),
//! so game names such as `一中传奇.gam` render verbatim and file sizes line up
//! in a column; no external font library is needed.
//!
//! Layout follows `design/redesign/` (the v0.45 redesign, itself modelled on
//! the reference launcher the user supplied): a 48 px icon rail, a 44 px
//! title strip, full-width plain rows with a leading save dot, a 280 px
//! detail column of label-over-value fields, and fully-rounded action pills
//! on the bottom strip. No cards, no headers: hairlines and spacing carry
//! the structure. The palette still belongs entirely to the active skin.

use bbkemu_core::font_data::FONT_DATA;
use bbkemu_core::input::BbkKey;

use crate::cjk_font;
use crate::latin_font;
use crate::input_map::TouchKey;
use crate::text;
use crate::vita::SCREEN_HEIGHT;
use crate::vita::SCREEN_WIDTH;

/// ABGR pixel used by sceDisplay (SCE_DISPLAY_PIXEL_FORMAT_A8B8G8R8).
#[inline(always)]
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    (a as u32) << 24 | (b as u32) << 16 | (g as u32) << 8 | (r as u32)
}

// --- palette ---------------------------------------------------------------

/// Every color the chrome paints, gathered in one struct so a "skin" is a
/// single value that can be swapped at runtime (`Ui::skin`). The four named
/// skins below are the shippable set; the constants they replace used to be
/// scattered through the draw methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkinPalette {
    /// Page background behind the cards (also the opaque menu backdrop).
    pub menu_bg: u32,
    /// In-game backdrop around the LCD bezel.
    pub panel_backdrop: u32,
    /// Title strip / key-hint strip.
    pub bar_bg: u32,
    /// Card body.
    pub panel_bg: u32,
    /// Card header strip.
    pub panel_head: u32,
    /// Hairline borders and dividers.
    pub line: u32,
    /// Scrollbar groove, deliberately darker than a border.
    pub track: u32,
    /// Selected row fill.
    pub menu_sel: u32,
    /// Accent bar on the selection's leading edge, title tick, toast underline.
    pub green: u32,
    /// Primary button fill.
    pub primary: u32,
    /// Values / highlights.
    pub accent: u32,
    /// Ink drawn on a selection capsule (row, rail cell, field, chip).
    pub on_sel: u32,
    /// Ink drawn on the primary pill.
    pub on_primary: u32,
    pub text_main: u32,
    pub text_dim: u32,
    /// `存` badge fill.
    pub badge_bg: u32,
    pub keyboard_bg: u32,
    pub keyboard_key: u32,
    pub keyboard_key_pressed: u32,
}

/// Command Deck — the launch colour scheme: deep slate chrome with a cyan
/// instrument accent. This is what earlier versions shipped, so it stays the
/// default and the reference for every other skin.
pub const DECK: SkinPalette = SkinPalette {
    menu_bg: rgba(16, 18, 22, 255),
    panel_backdrop: rgba(26, 26, 26, 255),
    bar_bg: rgba(23, 26, 32, 255),
    panel_bg: rgba(31, 35, 43, 255),
    panel_head: rgba(38, 43, 52, 255),
    line: rgba(56, 63, 75, 255),
    track: rgba(40, 45, 54, 255),
    menu_sel: rgba(33, 84, 122, 255),
    green: rgba(126, 217, 87, 255),
    primary: rgba(36, 112, 70, 255),
    accent: rgba(255, 200, 87, 255),
    on_sel: rgba(236, 240, 246, 255),
    on_primary: rgba(236, 240, 246, 255),
    text_main: rgba(236, 240, 246, 255),
    text_dim: rgba(146, 154, 166, 255),
    badge_bg: rgba(30, 92, 58, 255),
    keyboard_bg: rgba(20, 22, 27, 235),
    keyboard_key: rgba(56, 62, 72, 245),
    keyboard_key_pressed: rgba(210, 210, 120, 255),
};

/// Paper — light print sheet: warm paper ground, near-black ink, one red
/// accent. Lines carry the structure, cards step back to a flat tone.
pub const PAPER: SkinPalette = SkinPalette {
    menu_bg: rgba(245, 242, 234, 255),
    panel_backdrop: rgba(233, 229, 218, 255),
    bar_bg: rgba(250, 248, 242, 255),
    panel_bg: rgba(252, 250, 245, 255),
    panel_head: rgba(238, 234, 224, 255),
    line: rgba(22, 22, 26, 255),
    track: rgba(207, 201, 187, 255),
    // The red is deep enough that paper-white ink clears 4.8:1 on it; at the
    // old (214, 69, 43) nothing reached 4.2:1, so every label on a selection
    // read as a smudge.
    menu_sel: rgba(196, 54, 32, 255),
    green: rgba(22, 22, 26, 255),
    primary: rgba(22, 22, 26, 255),
    accent: rgba(214, 69, 43, 255),
    // Ink on paper is nearly black, which is also the pill fill, so the two
    // surfaces carry their own ink: printed white on the red capsule and on
    // the black button.
    on_sel: rgba(246, 243, 236, 255),
    on_primary: rgba(246, 243, 236, 255),
    text_main: rgba(22, 22, 26, 255),
    text_dim: rgba(120, 114, 101, 255),
    badge_bg: rgba(214, 69, 43, 255),
    keyboard_bg: rgba(250, 248, 242, 245),
    keyboard_key: rgba(233, 228, 215, 245),
    keyboard_key_pressed: rgba(214, 69, 43, 255),
};

/// Pocket LCD — phosphor terminal: the UI drinks from the same well as the
/// emulated panel. Dark green shell, one luminous green, everything else
/// steps between them.
pub const POCKET: SkinPalette = SkinPalette {
    menu_bg: rgba(8, 18, 12, 255),
    panel_backdrop: rgba(5, 12, 8, 255),
    bar_bg: rgba(10, 24, 15, 255),
    panel_bg: rgba(12, 28, 18, 255),
    panel_head: rgba(16, 36, 23, 255),
    line: rgba(44, 90, 62, 255),
    track: rgba(20, 46, 30, 255),
    menu_sel: rgba(26, 58, 38, 255),
    green: rgba(183, 239, 154, 255),
    primary: rgba(34, 84, 52, 255),
    accent: rgba(183, 239, 154, 255),
    on_sel: rgba(223, 255, 190, 255),
    on_primary: rgba(223, 255, 190, 255),
    text_main: rgba(223, 255, 190, 255),
    text_dim: rgba(108, 152, 118, 255),
    badge_bg: rgba(34, 84, 52, 255),
    keyboard_bg: rgba(10, 24, 15, 240),
    keyboard_key: rgba(28, 62, 40, 245),
    keyboard_key_pressed: rgba(183, 239, 154, 255),
};

/// Aurora — soft glass on a violet night: cool lavender surfaces, a cyan
/// accent, generous contrast. The calmest of the four.
pub const AURORA: SkinPalette = SkinPalette {
    menu_bg: rgba(13, 15, 26, 255),
    panel_backdrop: rgba(9, 10, 18, 255),
    bar_bg: rgba(17, 20, 34, 255),
    panel_bg: rgba(24, 27, 46, 255),
    panel_head: rgba(30, 34, 56, 255),
    line: rgba(56, 62, 96, 255),
    track: rgba(32, 36, 60, 255),
    menu_sel: rgba(49, 46, 98, 255),
    green: rgba(103, 232, 249, 255),
    primary: rgba(99, 102, 241, 255),
    accent: rgba(165, 180, 252, 255),
    on_sel: rgba(238, 240, 250, 255),
    on_primary: rgba(238, 240, 250, 255),
    text_main: rgba(238, 240, 250, 255),
    text_dim: rgba(148, 152, 184, 255),
    badge_bg: rgba(30, 64, 82, 255),
    keyboard_bg: rgba(17, 20, 34, 240),
    keyboard_key: rgba(44, 48, 78, 245),
    keyboard_key_pressed: rgba(165, 180, 252, 255),
};

/// Palette names, in settings order.
pub const SKINS: [SkinPalette; 4] = [DECK, PAPER, POCKET, AURORA];

/// Relative luminance of a packed ABGR colour; alpha is ignored because every
/// chrome colour is painted over an opaque surface.
///
/// Gamma 2 instead of the WCAG sRGB curve: two multiplies per channel, no
/// `powf`, so the guard costs nothing in the frame path and stays off libm
/// (Vita's newlib needs an explicit `-lm` for `powf`). Ratios come out a bit
/// higher than the sRGB table; only the ordering and the guard threshold have
/// to hold, and they do on every shipped palette.
fn luminance(c: u32) -> f32 {
    fn channel(v: u32) -> f32 {
        let s = (v & 0xFF) as f32 / 255.0;
        s * s
    }
    0.2126 * channel(c) + 0.7152 * channel(c >> 8) + 0.0722 * channel(c >> 16)
}

/// WCAG contrast ratio between two opaque colours, 1.0 … 21.0.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Lowest legible ratio for the deck. Every label is drawn at 2x (16 px type
/// on a 32 px grid), which WCAG scores as large text: 3.0 is the bar.
pub const MIN_CONTRAST: f32 = 3.0;

/// `want` when it reads against `bg`, else `fallback`. Guards against a skin
/// that reuses one colour as both a surface and its own ink, which is how the
/// paper skin shipped an invisible button label.
pub fn legible(bg: u32, want: u32, fallback: u32) -> u32 {
    if contrast(bg, want) >= MIN_CONTRAST {
        want
    } else {
        fallback
    }
}

// Legacy aliases: the constants the chrome was built on. Tests and lib.rs
// reached for these directly; they now point at the default skin so the old
// call sites keep compiling while the draw code reads `self.skin`.
pub const MENU_BG: u32 = DECK.menu_bg;
pub const MENU_SEL: u32 = DECK.menu_sel;
pub const ACCENT: u32 = DECK.accent;
pub const TEXT_MAIN: u32 = DECK.text_main;
pub const TEXT_DIM: u32 = DECK.text_dim;

// --- geometry --------------------------------------------------------------
//
// Deck 2 layout (design/redesign, v0.45): a 48 px icon rail on the left, a
// 44 px title strip, a 36 px action strip along the bottom, and between them
// a full-width row list with a 280 px detail column on its right. The card
// frames are gone; hairlines and spacing carry the structure, exactly like
// the reference launcher the user pointed at.

const TOP_H: i32 = 44;
const BOTTOM_H: i32 = 36;
const PAD: i32 = 14;
/// Left icon rail: width, cell size, corner radius, gaps.
const RAIL_W: i32 = 48;
const CELL: i32 = 34;
const CELL_R: i32 = 8;
const CELL_GAP: i32 = 10;
const CELL_TOP: i32 = 10;
/// Detail column on the right of the list pages.
const DETAIL_W: i32 = 280;
const CONTENT_TOP: i32 = TOP_H + 8;
const CONTENT_BOTTOM: i32 = SCREEN_HEIGHT as i32 - BOTTOM_H - 8;
/// List rows and their plain selection capsule.
const ROW_H: i32 = 34;
const ROW_R: i32 = 8;
/// Leading dot: filled when a save exists for the row.
const DOT_D: i32 = 8;
const DOT_R: i32 = 4;
/// Scrollbar groove between the list and the detail divider.
const SCROLL_W: i32 = 4;
/// Bottom action pills: fully rounded, solid for the primary action.
/// 26 px inside the 36 px strip leaves a visible margin above and below;
/// the 34 px pill used to fill the footer top-to-bottom.
const PILL_H: i32 = 26;
const PILL_R: i32 = 13;
const PILL_PAD: i32 = 18;
/// Settings field grid: two columns of label-over-value cells.
const FIELD_H: i32 = 50;
const FIELD_GAP: i32 = 16;
const KEY_R: i32 = 5;
const PANEL_R: i32 = 10;
const TOAST_R: i32 = 8;

/// Rows the list viewport can show at once.
pub fn list_rows() -> usize {
    (((CONTENT_BOTTOM - CONTENT_TOP) / ROW_H).max(1)) as usize
}

/// Which of the two bottom-strip pills a touch hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pill {
    /// The solid primary action (launch / enter directory).
    Primary,
    /// The outlined secondary action (settings).
    Settings,
}

/// Geometry of the bottom-strip pills, shared by `draw_buttons` and the
/// touch hit tests: (top y, primary rect if any, (secondary x, width)).
fn pill_rects(primary: &str) -> (i32, Option<(i32, i32)>, (i32, i32)) {
    let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
    let mut right = SCREEN_WIDTH as i32 - PAD - 2;
    let secondary = format!("\u{25B3} {}", text::BTN_SETTINGS);
    let sw = text_width(&secondary, 2) + 2 * PILL_PAD;
    let sx = (right - sw).max(RAIL_W + 2);
    right = sx - 10;
    let primary_rect = if primary.is_empty() {
        None
    } else {
        let label = format!("\u{00D7} {}", primary);
        let pw = text_width(&label, 2) + 2 * PILL_PAD;
        Some(((right - pw).max(RAIL_W + 2), pw))
    };
    (by, primary_rect, (sx, sw))
}

/// First painted row and how many rows are painted, for a list of `len` rows
/// with `selected` on screen.
///
/// The caller uses this to probe save badges for exactly the rows that will be
/// drawn: a 152-title folder costs one page of stats, not 152.
pub fn list_window(len: usize, selected: usize) -> (usize, usize) {
    let visible = list_rows().max(1);
    let rows = len.min(visible);
    let first = if len <= visible {
        0
    } else {
        selected.saturating_sub(visible / 2).min(len - visible)
    };
    (first, rows)
}

/// Split `text` into lines that each fit in `max_px` pixels.
///
/// Both embedded fonts use fixed-width cells, so measuring glyph by glyph is
/// exact. Breaks fall between characters rather than between words: the UI is
/// Chinese, where that is the normal rule, and Latin runs in this text are
/// short enough (`4988`, `90`) not to be split awkwardly in practice.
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

/// Horizontal padding added to a chip label.
const CHIP_PAD: i32 = 12;

fn chip_width(label: &str) -> i32 {
    text_width(label, 2) + 2 * CHIP_PAD
}

/// One row of the settings page: what the list column shows plus what the
/// detail column explains.
pub struct SettingRow {
    pub label: String,
    /// Live value, right aligned in the list (`""` for action rows).
    pub value: String,
    /// One sentence about the option, wrapped by the detail column.
    pub desc: String,
    /// Every value the row cycles through, in cycle order. Empty for actions
    /// such as "Back", which take no value.
    pub options: Vec<String>,
    /// Index of the live value inside `options`.
    pub current: Option<usize>,
    /// Caption of the call-to-action button, for action rows such as "Back".
    pub cta: &'static str,
}

impl SettingRow {
    /// A row that runs a command instead of holding a value.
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

    /// A row whose value is one of `options`; the live one is found by label so
    /// the row cannot drift out of sync with what left/right cycles through.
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

pub struct Ui {
    /// Keys with their live pressed state for highlight rendering.
    pub keyboard: Vec<(TouchKey, bool)>,
    /// Active colour scheme. Swapped wholesale by the settings page.
    pub skin: SkinPalette,
    /// Optional translucent message line with expiry (ms since boot).
    message: Option<(String, u64)>,
}

/// One row of the game list.
#[derive(Clone)]
pub struct MenuEntry {
    pub label: String,
    /// Right-aligned secondary text (usually the file size).
    pub value: Option<String>,
    /// A save exists for this title, so the row carries the `存` badge.
    pub saved: bool,
}

impl MenuEntry {
    pub fn new(label: &str) -> Self {
        Self {
            label: label.to_string(),
            value: None,
            saved: false,
        }
    }

    pub fn with_value(label: &str, value: &str) -> Self {
        Self {
            label: label.to_string(),
            value: Some(value.to_string()),
            saved: false,
        }
    }

    pub fn with_save(mut self) -> Self {
        self.saved = true;
        self
    }
}

/// Everything the right-hand card shows about the highlighted entry.
#[derive(Clone, Default)]
pub struct InfoPanel {
    /// Big heading: game name, directory name, or empty.
    pub title: String,
    /// Formatted `字段 / 值` rows.
    pub fields: Vec<(String, String)>,
    /// Label of the primary button (`启动游戏` / `进入目录`); empty when the
    /// highlighted row cannot be launched.
    pub primary: String,
    /// Placeholder text when nothing is highlighted.
    pub empty: Option<String>,
}

impl InfoPanel {
    pub fn empty(message: &str) -> Self {
        Self {
            empty: Some(message.to_string()),
            ..Default::default()
        }
    }
}

impl Ui {
    pub fn new(keys: &[TouchKey]) -> Self {
        Self {
            keyboard: keys.iter().map(|k| (*k, false)).collect(),
            skin: DECK,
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

    // -- shell ----------------------------------------------------------

    /// Rail + title strip + bottom strip + the hairline that separates the
    /// content from the bottom strip. `nav` is the highlighted rail cell,
    /// `counter` the "n / total" read-out, `hint` the left bottom text.
    fn draw_shell(
        &self,
        fb: &mut [u32],
        nav: usize,
        title: &str,
        cat: &str,
        counter: &str,
        hint: &str,
    ) {
        let sk = self.skin;
        // Ground, rail, and the two strips. The rail is painted with the
        // panel colour (v0.49: it used panel_backdrop, the near-black mat
        // behind the in-game LCD, which read as a pure-black bar; the user
        // asked for a lifted sidebar instead).
        fill_rect(fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, sk.menu_bg);
        fill_rect(fb, 0, 0, RAIL_W, SCREEN_HEIGHT as i32, sk.panel_bg);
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

        self.draw_rail(fb, nav);

        // Title, category, counter.
        let tx = RAIL_W + 18;
        let end = draw_text(fb, tx, 14, clip_text(title, 240, 2), sk.text_main, 2);
        if !cat.is_empty() {
            fill_rect(fb, end + 12, 14, 1, 16, sk.line);
            draw_text(fb, end + 24, 14, clip_text(cat, 200, 2), sk.text_dim, 2);
        }
        if !counter.is_empty() {
            // Top-right corner. Centring it (v0.50) left it stranded in a
            // strip that has no right-hand content, reading as a list caption.
            let cw = text_width(counter, 2);
            draw_text(fb, SCREEN_WIDTH as i32 - PAD - cw, 14, counter, sk.accent, 2);
        }

        // Bottom strip: hint left, action captions right (the pills themselves
        // are drawn by the page, which knows which actions are live).
        if !hint.is_empty() {
            self.draw_hint_line(
                fb,
                RAIL_W + 18,
                SCREEN_HEIGHT as i32 - BOTTOM_H + 10,
                SCREEN_WIDTH as i32 - RAIL_W - 300,
                hint,
            );
        }
    }

    /// Draws a bottom footer hint line with key symbols highlighted in `self.skin.green`.
    fn draw_hint_line(&self, fb: &mut [u32], x: i32, y: i32, max_w: i32, hint: &str) {
        let sk = self.skin;
        let clipped = clip_text(hint, max_w, 2);
        let mut cur_x = x;
        let mut first = true;
        for pair in clipped.split("   ") {
            if !first {
                cur_x = draw_text(fb, cur_x, y, "   ", sk.text_dim, 2);
            }
            first = false;
            if let Some(space_idx) = pair.find(' ') {
                let key = &pair[..space_idx];
                let rest = &pair[space_idx..];
                let is_key = matches!(
                    key,
                    "×" | "□" | "△" | "○" | "上下" | "左右" | "L/R" | "START" | "SELECT" | "↑↓" | "←→"
                ) || key.starts_with('\u{00D7}')
                    || key.starts_with('\u{25B3}')
                    || key.starts_with('\u{25A1}')
                    || key.starts_with('\u{25CB}');
                let key_color = if is_key { sk.green } else { sk.text_dim };
                cur_x = draw_text(fb, cur_x, y, key, key_color, 2);
                cur_x = draw_text(fb, cur_x, y, rest, sk.text_dim, 2);
            } else {
                cur_x = draw_text(fb, cur_x, y, pair, sk.text_dim, 2);
            }
        }
    }

    /// The four rail cells (games / saves / settings / keyboard). Selected
    /// cell gets a filled capsule in the SAME colour as the list selection
    /// (v0.48: one selection colour across the whole deck); the icon itself
    /// is a handful of rounded rects, the same shapes as
    /// `design/redesign/gen.py` ICONS.
    fn draw_rail(&self, fb: &mut [u32], nav: usize) {
        let sk = self.skin;
        for idx in 0..4usize {
            let cy = CELL_TOP + idx as i32 * (CELL + CELL_GAP);
            let cx = (RAIL_W - CELL) / 2;
            let on = idx == nav;
            if on {
                fill_round(fb, cx, cy, CELL, CELL, [CELL_R; 4], sk.menu_sel);
            }
            let ink = if on { sk.on_sel } else { sk.text_dim };
            let cut = if on { sk.menu_sel } else { sk.panel_bg };
            draw_icon(fb, idx, RAIL_W / 2 - 12, cy + (CELL - 24) / 2, ink, cut);
        }
    }

    // -- home screen --------------------------------------------------------

    /// Home page: full-width game rows on the left, detail fields on the
    /// right, action pills along the bottom.
    ///
    /// The list is a scrolling viewport, not a panel sized to the item count:
    /// a directory easily holds 150+ games, and a panel that tall used to be
    /// centred at a negative y and vanish off-screen entirely.
    pub fn draw_home(
        &self,
        fb: &mut [u32],
        title: &str,
        items: &[MenuEntry],
        selected: usize,
        info: &InfoPanel,
        hint: &str,
    ) {
        self.draw_shell(
            fb,
            0,
            title,
            "GAM · 步步高",
            &format!("{} / {}", (selected + 1).min(items.len()), items.len()),
            hint,
        );
        self.draw_list(fb, items, selected);
        self.draw_info(fb, info);
    }

    /// Plain full-width rows: leading dot marks a saved title, the selection
    /// is a capsule fill only (no bar), a hair-thin scrollbar sits against the
    /// detail divider.
    fn draw_list(&self, fb: &mut [u32], items: &[MenuEntry], selected: usize) {
        let sk = self.skin;
        let x = RAIL_W + 18;
        let list_right = SCREEN_WIDTH as i32 - DETAIL_W - 8;
        let row_w = list_right - x - SCROLL_W - 10;
        let top = CONTENT_TOP;
        let visible = list_rows();
        let (first, rows) = list_window(items.len(), selected);

        for (row, idx) in (first..first + rows).enumerate() {
            let item = &items[idx];
            let iy = top + row as i32 * ROW_H;
            let is_sel = idx == selected;
            if is_sel {
                fill_round(fb, x, iy, row_w, ROW_H - 2, [ROW_R; 4], sk.menu_sel);
            }
            if item.saved {
                let dy = iy + (ROW_H - 2 - DOT_D) / 2;
                fill_round(fb, x + 12, dy, DOT_D, DOT_D, [DOT_R; 4], sk.green);
            }
            let color = if is_sel { sk.on_sel } else { sk.text_dim };
            let value_w = item.value.as_deref().map(|v| text_width(v, 2) + 20).unwrap_or(0);
            let label = clip_text(&item.label, row_w - 36 - value_w, 2);
            draw_text(fb, x + 32, iy + (ROW_H - 18) / 2, label, color, 2);
            if let Some(value) = item.value.as_deref() {
                let vx = x + row_w - 14 - text_width(value, 2);
                let val_color = if is_sel {
                    legible(sk.menu_sel, sk.accent, sk.on_sel)
                } else {
                    sk.text_dim
                };
                draw_text(fb, vx, iy + (ROW_H - 18) / 2, value, val_color, 2);
            }
        }

        if items.is_empty() {
            draw_text(fb, x + 32, top + (ROW_H - 18) / 2, text::NO_GAMES, sk.text_dim, 2);
        }

        // Thin scrollbar against the detail divider: with 150+ cartridges the
        // viewport only ever shows a slice, so the position needs to be
        // visible at a glance.
        if items.len() > visible {
            let track_x = x + row_w + 6;
            let track_h = (rows as i32 * ROW_H - 6).max(1);
            fill_round(fb, track_x, top + 3, SCROLL_W, track_h, [2; 4], sk.track);
            let thumb_h = ((visible as i32 * track_h) / items.len() as i32).max(24);
            let span = (track_h - thumb_h).max(1);
            let pos = (first as i32 * span) / (items.len() - visible).max(1) as i32;
            fill_round(fb, track_x, top + 3 + pos, SCROLL_W, thumb_h, [2; 4], sk.text_dim);
        }
    }

    /// Detail column: fields as label-over-value cells with hairlines, then
    /// the action pills on the bottom strip.
    fn draw_info(&self, fb: &mut [u32], info: &InfoPanel) {
        let sk = self.skin;
        let x = SCREEN_WIDTH as i32 - DETAIL_W;
        fill_rect(fb, x - 8, CONTENT_TOP - 4, 1, CONTENT_BOTTOM - CONTENT_TOP, sk.line);
        let left = x + 10;
        let width = DETAIL_W - 24;

        let mut y = CONTENT_TOP + 2;
        if info.title.is_empty() {
            if let Some(msg) = info.empty.as_deref() {
                draw_text(fb, left, y + 6, clip_text(msg, width, 2), sk.text_dim, 2);
            }
        } else {
            // The row's name heads the column in accent ink, then the fields
            // follow as label-over-value cells.
            draw_text(fb, left, y + 4, clip_text(&info.title, width, 2), sk.accent, 2);
            y += FIELD_H + 4;
            for (label, value) in &info.fields {
                if y + FIELD_H > CONTENT_BOTTOM {
                    break;
                }
                draw_text(fb, left, y + 4, clip_text(label, width, 2), sk.text_dim, 2);
                draw_text(fb, left, y + 24, clip_text(value, width, 2), sk.text_main, 2);
                y += FIELD_H;
                fill_rect(fb, left, y - 8, width, 1, sk.line);
            }
        }

        self.draw_buttons(fb, info);
    }

    /// Action pills, right-aligned on the bottom strip. The primary action
    /// (launch / enter) is a solid capsule; the secondary one (settings) is
    /// outlined so the two read apart without any rim decoration.
    fn draw_buttons(&self, fb: &mut [u32], info: &InfoPanel) {
        let sk = self.skin;
        let (by, primary_rect, (sx, sw)) = pill_rects(&info.primary);

        let secondary = format!("\u{25B3} {}", text::BTN_SETTINGS);
        round_frame(fb, sx, by, sw, PILL_H, PILL_R, sk.line, sk.panel_head);
        self.center_label(
            fb,
            sx,
            by,
            sw,
            PILL_H,
            &secondary,
            sk.text_main,
            legible(sk.panel_head, sk.green, sk.text_main),
        );

        if let Some((px, pw)) = primary_rect {
            let primary = format!("\u{00D7} {}", info.primary);
            fill_round(fb, px, by, pw, PILL_H, [PILL_R; 4], sk.primary);
            self.center_label(
                fb,
                px,
                by,
                pw,
                PILL_H,
                &primary,
                sk.on_primary,
                legible(sk.primary, sk.green, sk.on_primary),
            );
        }
    }

    // -- touch hit tests --------------------------------------------------
    //
    // Every helper mirrors the geometry the draw functions above use, so a
    // tap lands exactly where the eye sees the target. The frame loop calls
    // these when the menu is open; nothing here reads app state.

    /// Rail cell under a point (0 games, 1 saves, 2 settings, 3 keyboard).
    pub fn rail_cell_at(x: i32, y: i32) -> Option<usize> {
        if x >= RAIL_W {
            return None;
        }
        for idx in 0..4usize {
            let cy = CELL_TOP + idx as i32 * (CELL + CELL_GAP);
            if (cy..cy + CELL).contains(&y) {
                return Some(idx);
            }
        }
        None
    }

    /// Offset into the painted list window for a point; the caller adds the
    /// window's first index. Outside the list column returns None.
    pub fn list_row_at(x: i32, y: i32) -> Option<usize> {
        let lx = RAIL_W + 18;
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

    /// Field index of the settings grid under a point, given the row count.
    pub fn grid_field_at(x: i32, y: i32, rows: usize) -> Option<usize> {
        let gx = RAIL_W + 18;
        let right = SCREEN_WIDTH as i32 - PAD - 10;
        let col_w = (right - gx - FIELD_GAP) / 2;
        let top = CONTENT_TOP + 2;
        if y < top {
            return None;
        }
        let line = (y - top) / FIELD_H;
        let col = if (gx - 8..gx + col_w + 8).contains(&x) {
            0
        } else if (gx + col_w + FIELD_GAP - 8..gx + 2 * col_w + FIELD_GAP + 8).contains(&x) {
            1
        } else {
            return None;
        };
        let fy = top + line * FIELD_H;
        if fy + FIELD_H > CONTENT_BOTTOM {
            return None;
        }
        let idx = (line * 2 + col) as usize;
        if idx < rows {
            Some(idx)
        } else {
            None
        }
    }

    /// Option-chip index on the bottom strip for a point, mirroring
    /// `draw_optstrip`'s left-to-right layout.
    pub fn optstrip_chip_at(x: i32, y: i32, caption: &str, row: &SettingRow) -> Option<usize> {
        let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
        if !(by..by + PILL_H).contains(&y) {
            return None;
        }
        let mut cx = RAIL_W + 18 + text_width(caption, 2) + 18;
        let limit = SCREEN_WIDTH as i32 - PAD - 10;
        for idx in 0..row.options.len() {
            let w = chip_width(&row.options[idx]);
            if cx + w > limit {
                break;
            }
            if (cx..cx + w).contains(&x) {
                return Some(idx);
            }
            cx += w + 8;
        }
        None
    }

    /// Which bottom-strip pill (if any) is under a point.
    pub fn pill_at(x: i32, y: i32, primary: &str) -> Option<Pill> {
        let (by, primary_rect, (sx, sw)) = pill_rects(primary);
        if !(by..by + PILL_H).contains(&y) {
            return None;
        }
        if let Some((px, pw)) = primary_rect {
            if (px..px + pw).contains(&x) {
                return Some(Pill::Primary);
            }
        }
        if (sx..sx + sw).contains(&x) {
            Some(Pill::Settings)
        } else {
            None
        }
    }

    /// True when a point lands on the save page's action pill for `cta`.
    pub fn row_action_at(x: i32, y: i32, cta: &str) -> bool {
        if cta.is_empty() {
            return false;
        }
        let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
        let label = format!("\u{00D7} {}", cta);
        let w = text_width(&label, 2) + 2 * PILL_PAD;
        let ax = SCREEN_WIDTH as i32 - PAD - w;
        (ax..ax + w).contains(&x) && (by..by + PILL_H).contains(&y)
    }

    /// Flat solid pill: one fill, no rim, no top rule, so the label is the
    /// only thing on it.
    fn button(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, label: &str) {
        let sk = self.skin;
        fill_round(fb, x, y, w, h, [PILL_R.min(h / 2); 4], sk.primary);
        self.center_label(
            fb,
            x,
            y,
            w,
            h,
            label,
            sk.on_primary,
            legible(sk.primary, sk.green, sk.on_primary),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn center_label(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, label: &str, color: u32, key_color: u32) {
        let tw = text_width(label, 2);
        let start_x = x + (w - tw).max(2) / 2;
        let start_y = y + (h - 16) / 2;

        let mut chars = label.chars();
        if let Some(first) = chars.next() {
            if matches!(first, '\u{00D7}' | '\u{25B3}' | '\u{25A1}' | '\u{25CB}') && chars.as_str().starts_with(' ') {
                let mut buf = [0u8; 4];
                let s = first.encode_utf8(&mut buf);
                let next_x = draw_text(fb, start_x, start_y, s, key_color, 2);
                draw_text(fb, next_x, start_y, chars.as_str(), color, 2);
                return;
            }
        }
        draw_text(fb, start_x, start_y, label, color, 2);
    }

    // -- settings page ------------------------------------------------------

    /// Settings page: a two-column grid of label-over-value fields instead of
    /// a list-plus-detail split; the selected field gets the same capsule the
    /// list rows use, and the option chips for the selected row sit in a
    /// strip along the bottom.
    pub fn draw_settings(
        &self,
        fb: &mut [u32],
        title: &str,
        rows: &[SettingRow],
        selected: usize,
        hint: &str,
    ) {
        self.draw_page(
            fb,
            title,
            text::SETTINGS_CARD_TITLE,
            text::SETTINGS_DETAIL_TITLE,
            rows,
            selected,
            hint,
        );
    }

    /// The row page, shared by settings and the save menu. Settings paints a
    /// field grid; the save page keeps the list/detail split because its
    /// right column explains one selected slot in prose.
    pub fn draw_page(
        &self,
        fb: &mut [u32],
        title: &str,
        list_title: &str,
        detail_title: &str,
        rows: &[SettingRow],
        selected: usize,
        hint: &str,
    ) {
        let _ = detail_title; // kept for the call-site shape; the deck has no column headers
        let grid = list_title == text::SETTINGS_CARD_TITLE;
        let nav = if grid { 2 } else { 1 };
        // The settings grid puts its option chips on the bottom strip, so the
        // shell hint would collide; the grid draws its own hint instead.
        self.draw_shell(
            fb,
            nav,
            title,
            if grid { "BBKEMU" } else { "" },
            &format!("{} / {}", selected + 1, rows.len()),
            if grid { "" } else { hint },
        );
        if grid {
            self.draw_settings_grid(fb, rows, selected, hint);
        } else {
            self.draw_settings_list(fb, rows, selected);
            if let Some(row) = rows.get(selected) {
                self.draw_settings_detail(fb, row);
            }
            self.draw_row_actions(fb, rows.get(selected));
        }
    }

    /// Two columns of label-over-value fields, selection capsule included.
    /// Every field shows its live value as text — booleans included (the
    /// 关/开 chips on the bottom strip are the tap target for them).
    fn draw_settings_grid(&self, fb: &mut [u32], rows: &[SettingRow], selected: usize, hint: &str) {
        let sk = self.skin;
        let x = RAIL_W + 18;
        let right = SCREEN_WIDTH as i32 - PAD - 10;
        let col_w = (right - x - FIELD_GAP) / 2;
        let top = CONTENT_TOP + 2;

        for (idx, row) in rows.iter().enumerate() {
            let col = idx % 2;
            let line = idx / 2;
            let fx = x + col as i32 * (col_w + FIELD_GAP);
            let fy = top + line as i32 * FIELD_H;
            if fy + FIELD_H > CONTENT_BOTTOM {
                break;
            }
            let is_sel = idx == selected;
            if is_sel {
                // Capsule ends above the hairline so the rule stays visible
                // on the selected row too, matching the other column.
                fill_round(fb, fx - 8, fy - 2, col_w + 16, FIELD_H - 8, [ROW_R; 4], sk.menu_sel);
            }
            let label_color = if is_sel {
                legible(sk.menu_sel, sk.accent, sk.on_sel)
            } else {
                sk.text_dim
            };
            draw_text(fb, fx, fy + 4, clip_text(&row.label, col_w - 20, 2), label_color, 2);
            // Boolean rows read as plain text like every other field: the
            // user asked for the switch graphic gone (v0.47), and the bottom
            // chip strip already offers 关/开 as direct taps.
            if !row.value.is_empty() {
                let value_color = if is_sel { sk.on_sel } else { sk.text_main };
                draw_text(fb, fx, fy + 22, clip_text(&row.value, col_w - 20, 2), value_color, 2);
            }
            fill_rect(fb, fx, fy + FIELD_H - 6, col_w - 12, 1, sk.line);
        }

        // Selected row's option chips, in a strip along the bottom; when the
        // row has no chips the plain key hint keeps the strip.
        let mut chips = false;
        if let Some(row) = rows.get(selected) {
            if !row.options.is_empty() && !row.value.is_empty() {
                self.draw_optstrip(fb, &row.label, row);
                chips = true;
            }
        }
        if !chips && !hint.is_empty() {
            self.draw_hint_line(
                fb,
                RAIL_W + 18,
                SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - 16) / 2,
                SCREEN_WIDTH as i32 - RAIL_W - 36,
                hint,
            );
        }
    }

    /// Option chips for the selected setting, laid out left to right on the
    /// bottom strip: caption, then one capsule per value. The current value
    /// is filled with the list-selection colour (v0.48), not the accent.
    fn draw_optstrip(&self, fb: &mut [u32], caption: &str, row: &SettingRow) {
        let sk = self.skin;
        let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
        let mut cx = RAIL_W + 18;
        let cw = text_width(caption, 2);
        draw_text(fb, cx, by + (PILL_H - 16) / 2, caption, sk.text_main, 2);
        cx += cw + 18;
        let limit = SCREEN_WIDTH as i32 - PAD - 10;
        for idx in 0..row.options.len() {
            let label = &row.options[idx];
            let w = chip_width(label);
            if cx + w > limit {
                break;
            }
            let on = row.current == Some(idx);
            if on {
                fill_round(fb, cx, by, w, PILL_H, [PILL_R; 4], sk.menu_sel);
            } else {
                round_frame(fb, cx, by, w, PILL_H, PILL_R, sk.line, sk.panel_head);
            }
            let ink = if on { sk.on_sel } else { sk.text_dim };
            draw_text(fb, cx + CHIP_PAD, by + (PILL_H - 16) / 2, label, ink, 2);
            cx += w + 8;
        }
    }

    /// Save page list: plain rows like the home list, with the row's live
    /// value (slot size) right-aligned.
    fn draw_settings_list(&self, fb: &mut [u32], rows: &[SettingRow], selected: usize) {
        let sk = self.skin;
        let x = RAIL_W + 18;
        let list_right = SCREEN_WIDTH as i32 - DETAIL_W - 8;
        let row_w = list_right - x - SCROLL_W - 10;
        let top = CONTENT_TOP;
        let visible = list_rows().max(1);
        let count = rows.len().min(visible);
        let first = if rows.len() <= visible {
            0
        } else {
            selected.saturating_sub(visible / 2).min(rows.len() - visible)
        };

        for (row, idx) in (first..first + count).enumerate() {
            let item = &rows[idx];
            let iy = top + row as i32 * ROW_H;
            let is_sel = idx == selected;
            if is_sel {
                fill_round(fb, x, iy, row_w, ROW_H - 2, [ROW_R; 4], sk.menu_sel);
            }
            let color = if is_sel { sk.on_sel } else { sk.text_dim };
            let value_w = if item.value.is_empty() { 0 } else { text_width(&item.value, 2) + 20 };
            draw_text(fb, x + 14, iy + (ROW_H - 18) / 2, clip_text(&item.label, row_w - 28 - value_w, 2), color, 2);
            if !item.value.is_empty() {
                let v = clip_text(&item.value, row_w / 2, 2);
                let vx = x + row_w - 14 - text_width(v, 2);
                let vc = if is_sel {
                    legible(sk.menu_sel, sk.accent, sk.on_sel)
                } else {
                    sk.accent
                };
                draw_text(fb, vx, iy + (ROW_H - 18) / 2, v, vc, 2);
            }
        }
    }

    /// Detail column for one row: prose explanation, wrapped.
    fn draw_settings_detail(&self, fb: &mut [u32], row: &SettingRow) {
        let sk = self.skin;
        let x = SCREEN_WIDTH as i32 - DETAIL_W;
        fill_rect(fb, x - 8, CONTENT_TOP - 4, 1, CONTENT_BOTTOM - CONTENT_TOP, sk.line);
        let left = x + 10;
        let width = DETAIL_W - 24;

        let mut y = CONTENT_TOP + 2;
        for line in wrap_text(&row.desc, width, 2) {
            if y + 26 > CONTENT_BOTTOM {
                break;
            }
            draw_text(fb, left, y, line, sk.text_dim, 2);
            y += 26;
        }
    }

    /// Save page actions: the row's CTA as a solid pill on the bottom strip,
    /// plus a ○ 读取 pill when the row is a load row.
    fn draw_row_actions(&self, fb: &mut [u32], row: Option<&SettingRow>) {
        let Some(row) = row else { return };
        if row.cta.is_empty() {
            return;
        }
        let sk = self.skin;
        let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
        let label = format!("\u{00D7} {}", row.cta);
        let w = text_width(&label, 2) + 2 * PILL_PAD;
        let x = SCREEN_WIDTH as i32 - PAD - w;
        fill_round(fb, x, by, w, PILL_H, [PILL_R; 4], sk.primary);
        self.center_label(
            fb,
            x,
            by,
            w,
            PILL_H,
            &label,
            sk.on_primary,
            legible(sk.primary, sk.green, sk.on_primary),
        );
    }
    // -- in-game chrome -----------------------------------------------------

    /// Thin bezel around the emulated LCD so it reads as a screen set into the
    /// machine instead of a rectangle floating on black.
    pub fn draw_bezel(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32) {
        // Outer frame, then a darker gap, then the LCD itself.
        for i in 0..3 {
            fill_rect(fb, x - 4 - i, y - 4 - i, w + 8 + 2 * i, 1, self.skin.line);
            fill_rect(fb, x - 4 - i, y + h + 3 + i, w + 8 + 2 * i, 1, self.skin.line);
            fill_rect(fb, x - 4 - i, y - 4 - i, 1, h + 8 + 2 * i, self.skin.line);
            fill_rect(fb, x + w + 3 + i, y - 4 - i, 1, h + 8 + 2 * i, self.skin.line);
        }
        fill_rect(fb, x - 1, y - 1, w + 2, 1, rgba(0, 0, 0, 255));
        fill_rect(fb, x - 1, y + h, w + 2, 1, rgba(0, 0, 0, 255));
        fill_rect(fb, x - 1, y - 1, 1, h + 2, rgba(0, 0, 0, 255));
        fill_rect(fb, x + w, y - 1, 1, h + 2, rgba(0, 0, 0, 255));
    }

    // -- overlays -----------------------------------------------------------

    /// Resolve fill and high-contrast ink for one touch-keyboard keycap.
    fn keycap_colors(&self, group: crate::input_map::KeyGroup, pressed: bool) -> (u32, u32) {
        use crate::input_map::KeyGroup;
        let sk = self.skin;
        if pressed {
            let bg = sk.keyboard_key_pressed;
            return (bg, legible(bg, sk.on_sel, sk.menu_bg));
        }
        match group {
            KeyGroup::AlphaNum => (sk.keyboard_key, legible(sk.keyboard_key, sk.text_main, sk.menu_bg)),
            KeyGroup::Function => (sk.panel_head, legible(sk.panel_head, sk.text_main, sk.on_sel)),
            KeyGroup::System => (sk.menu_bg, legible(sk.menu_bg, sk.text_dim, sk.text_main)),
            KeyGroup::Direction => (sk.menu_sel, legible(sk.menu_sel, sk.on_sel, sk.text_main)),
            KeyGroup::Confirm => (sk.primary, legible(sk.primary, sk.on_primary, sk.text_main)),
            KeyGroup::Action => (sk.track, legible(sk.track, sk.accent, sk.text_main)),
        }
    }

    /// Draw a docked keyboard housing panel with a continuous 1 px rounded border.
    fn draw_kbd_panel(&self, fb: &mut [u32], rect: (i32, i32, i32, i32)) {
        let (x, y, w, h) = rect;
        let r = 10;
        fill_round(fb, x, y, w, h, [r; 4], self.skin.line);
        fill_round(fb, x + 1, y + 1, w - 2, h - 2, [r - 1; 4], self.skin.keyboard_bg);
    }

    /// Draw the docked BBK 朗文 4988 keyboard surrounding the elevated LCD.
    pub fn draw_keyboard(&self, fb: &mut [u32]) {
        use crate::input_map::{
            BOTTOM_DECK_RECT, LEFT_WING_RECT, RIGHT_WING_RECT, TOP_LEFT_CARD_RECT,
            TOP_RIGHT_CARD_RECT,
        };
        let sk = self.skin;

        // 1. Upper-left BBK 4988 nameplate card.
        self.draw_kbd_panel(fb, TOP_LEFT_CARD_RECT);
        let (lx, ly, lw, _) = TOP_LEFT_CARD_RECT;
        let brand_ink = legible(sk.keyboard_bg, sk.accent, sk.text_main);
        let brand_w = text_width(text::KEYBOARD_BRAND, 2);
        draw_text(fb, lx + (lw - brand_w) / 2, ly + 16, text::KEYBOARD_BRAND, brand_ink, 2);
        fill_rect(fb, lx + 28, ly + 40, lw - 56, 1, sk.line);
        let sub_w = text_width(text::KEYBOARD_SUBTITLE, 2);
        draw_text(fb, lx + (lw - sub_w) / 2, ly + 50, text::KEYBOARD_SUBTITLE, sk.text_dim, 2);

        // 2. Upper-right shortcut hint card.
        self.draw_kbd_panel(fb, TOP_RIGHT_CARD_RECT);
        let (rx, ry, rw, _) = TOP_RIGHT_CARD_RECT;
        let hide_w = text_width(text::KEYBOARD_HIDE_HINT, 2);
        draw_text(fb, rx + (rw - hide_w) / 2, ry + 16, text::KEYBOARD_HIDE_HINT, sk.text_main, 2);
        fill_rect(fb, rx + 28, ry + 40, rw - 56, 1, sk.line);
        let menu_w = text_width(text::KEYBOARD_MENU_HINT, 2);
        draw_text(fb, rx + (rw - menu_w) / 2, ry + 50, text::KEYBOARD_MENU_HINT, sk.text_dim, 2);

        // 3. Left & right functional wing housings + bottom 4988 main deck.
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

        // 4. Tactile color-grouped keycaps across all three zones.
        for (k, pressed) in &self.keyboard {
            let x = k.x as i32;
            let y = k.y as i32;
            let w = k.w as i32;
            let h = k.h as i32;
            let (bg, ink) = self.keycap_colors(k.group, *pressed);
            if k.group == crate::input_map::KeyGroup::System && !*pressed {
                // Recessed 1 px outline distinguishes shielded hardware switches
                // (`开关`/`菜单`/`双解`/`同反`) from active game keys.
                fill_round(fb, x, y, w, h, [KEY_R; 4], sk.line);
                fill_round(fb, x + 1, y + 1, w - 2, h - 2, [KEY_R - 1; 4], bg);
            } else {
                fill_round(fb, x, y, w, h, [KEY_R; 4], bg);
                // Crisp bottom lip gives each key physical keycap depth.
                fill_rect(fb, x + KEY_R, y + h - 2, w - 2 * KEY_R, 1, sk.line);
            }

            let label = clip_text(text::key_label(k.key), w - 8, 2);
            let label_w = text_width(label, 2);
            let tx = x + ((w - label_w).max(2)) / 2;
            let ty = y + ((h - 16).max(0)) / 2;
            draw_text(fb, tx, ty, label, ink, 2);
        }
    }

    /// Whether `draw_message` paints anything at `now_ms`.
    pub fn message_visible(&self, now_ms: u64) -> bool {
        self.message.as_ref().is_some_and(|(_, at)| now_ms.saturating_sub(*at) <= 2000)
    }

    /// Draw the transient status message at the top of the screen.
    pub fn draw_message(&self, fb: &mut [u32], now_ms: u64) {
        if let Some((msg, at)) = &self.message {
            if now_ms.saturating_sub(*at) > 2000 {
                return;
            }
            let w = (text_width(msg, 2) + 40).min(SCREEN_WIDTH as i32 - 20);
            let x = (SCREEN_WIDTH as i32 - w) / 2;
            fill_round(fb, x, 56, w, 40, [TOAST_R; 4], self.skin.bar_bg);
            fill_rect(fb, x + TOAST_R, 94, w - 2 * TOAST_R, 2, self.skin.green);
            draw_text(fb, x + 20, 66, clip_text(msg, w - 40, 2), self.skin.text_main, 2);
        }
    }
}

// ---------------------------------------------------------------------------
// Rail icons
// ---------------------------------------------------------------------------

/// One rounded-rect shape of a rail icon, on a 24x24 canvas: x, y, w, h,
/// corner radius, and whether it is ink (drawn in the icon colour) or cut
/// (drawn in the ground behind it, punching the shape out of the ink).
/// Same table as `design/redesign/gen.py` ICONS, so the shipped UI and the
/// design deck are one and the same drawing.
type IconShape = (i32, i32, i32, i32, i32, bool);

const ICON_PAD: [IconShape; 6] = [
    (2, 8, 20, 10, 5, true),
    (4, 10, 16, 6, 3, false),
    (7, 10, 2, 6, 1, true),
    (5, 12, 6, 2, 1, true),
    (14, 11, 3, 3, 2, true),
    (17, 13, 3, 3, 2, true),
];
const ICON_FLOPPY: [IconShape; 6] = [
    (2, 2, 20, 20, 4, true),
    (4, 4, 16, 16, 2, false),
    (7, 2, 10, 5, 2, true),
    (9, 3, 6, 2, 1, false),
    (6, 13, 12, 5, 2, true),
    (8, 14, 8, 3, 1, false),
];
const ICON_FADER: [IconShape; 6] = [
    (2, 5, 20, 2, 1, true),
    (2, 12, 20, 2, 1, true),
    (2, 19, 20, 2, 1, true),
    (5, 3, 6, 6, 3, true),
    (12, 10, 6, 6, 3, true),
    (16, 17, 6, 6, 3, true),
];
const ICON_KEYBOARD: [IconShape; 7] = [
    (2, 6, 20, 12, 3, true),
    (4, 8, 16, 8, 2, false),
    (6, 9, 2, 2, 1, true),
    (9, 9, 2, 2, 1, true),
    (12, 9, 2, 2, 1, true),
    (15, 9, 2, 2, 1, true),
    (7, 13, 10, 2, 1, true),
];

/// Draw icon `idx` (games / saves / settings / keyboard) at (ox, oy).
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
// Pixel primitives
// ---------------------------------------------------------------------------

pub fn fill_rect(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, color: u32) {
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(SCREEN_WIDTH as i32);
    let y1 = (y + h).min(SCREEN_HEIGHT as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for py in y0..y1 {
        let row = py as usize * SCREEN_WIDTH;
        for px in x0..x1 {
            fb[row + px as usize] = color;
        }
    }
}

/// Coverage of one pixel by a disc, in 0..=255 units, by 4x4 supersampling.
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

/// Blend `color` over one pixel: 0 keeps the canvas, 255 replaces it.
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
    let mix = |shift: u32| -> u32 {
        let s = ((color >> shift) & 0xff) as i32;
        let d = ((dst >> shift) & 0xff) as i32;
        (d + (s - d) * coverage as i32 / 255) as u32
    };
    fb[idx] = 0xff00_0000 | (mix(16) << 16) | (mix(8) << 8) | mix(0);
}

/// Fill a rect with rounded corners, radii in (top-left, top-right,
/// bottom-right, bottom-left) order, clamped to half the shorter side.
/// Corner pixels are anti-aliased so the radius reads as a curve rather than
/// a stair step; every other pixel is a plain fill.
pub fn fill_round(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, radii: [i32; 4], color: u32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let limit = w.min(h) / 2;
    let r = [
        radii[0].clamp(0, limit),
        radii[1].clamp(0, limit),
        radii[2].clamp(0, limit),
        radii[3].clamp(0, limit),
    ];
    for row in 0..h {
        let py = y + row;
        let left = if row < r[0] {
            Some((r[0], y + r[0]))
        } else if row >= h - r[3] {
            Some((r[3], y + h - r[3]))
        } else {
            None
        };
        let right = if row < r[1] {
            Some((r[1], y + r[1]))
        } else if row >= h - r[2] {
            Some((r[2], y + h - r[2]))
        } else {
            None
        };
        let left_rad = left.map_or(0, |c| c.0);
        let right_rad = right.map_or(0, |c| c.0);
        if let Some((rad, cy)) = left {
            let cx = (x + rad) as f32;
            for dx in 0..rad {
                let cov = disc_coverage(x + dx, py, cx, cy as f32, rad as f32);
                blend_px(fb, x + dx, py, color, cov);
            }
        }
        let inner_w = w - left_rad - right_rad;
        if inner_w > 0 {
            fill_rect(fb, x + left_rad, py, inner_w, 1, color);
        }
        if let Some((rad, cy)) = right {
            let cx = (x + w - rad) as f32;
            for dx in 0..rad {
                let px = x + w - rad + dx;
                let cov = disc_coverage(px, py, cx, cy as f32, rad as f32);
                blend_px(fb, px, py, color, cov);
            }
        }
    }
}

/// One pixel outline plus body, both rounded — a card frame that keeps its
/// hairline border on the curve instead of stopping at a square corner.
fn round_frame(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, radius: i32, border: u32, body: u32) {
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
}

/// Both embedded fonts are baked for a 16 pixel line grid, so the menu halves
/// the caller's scale: `scale` 2 draws text at its native 16 px size and 4
/// doubles it for titles. Hanzi and half-width Latin therefore share a line
/// height, which is what keeps mixed strings like `白中传奇.gam` level.
#[inline]
fn cjk_scale(scale: u32) -> u32 {
    (scale / 2).max(1)
}

/// Horizontal advance of `c` in pixels.
#[inline]
pub fn advance(c: char, scale: u32) -> i32 {
    let s = cjk_scale(scale) as i32;
    if c.is_ascii() {
        latin_font::WIDTH as i32 * s
    } else {
        cjk_font::WIDTH as i32 * s
    }
}

/// Rendered width of `text` in pixels.
pub fn text_width(text: &str, scale: u32) -> i32 {
    text.chars().map(|c| advance(c, scale)).sum()
}

/// Longest prefix of `text` that fits in `max_px` pixels.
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

/// Draw mixed ASCII/CJK text at 1x..4x. Returns the x cursor after the run.
///
/// Both fonts are 16 pixels tall and carry 16 shades of coverage, so the whole
/// run sits on one line: ASCII advances by half a hanzi (8 px), which is what
/// makes `ux0:/data/bbkemu/games` fit in a panel. Characters with no glyph
/// fall back to a small double dash, keeping the advance predictable for
/// column alignment.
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

/// A glyph ready to blit: coverage bits, cell size, and the integer upscale
/// still needed (1 when a 2x raster was baked, otherwise the UI scale).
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

/// Draw a coverage bitmap (0..=255 ink per source pixel), upscaled by `scale`.
///
/// The glyphs already carry anti-aliasing from the generator, so at `scale` 1
/// this is an exact source-over copy and the text is smooth without any
/// resampling. Above 1x the coverage map is sampled bilinearly and the result
/// blended into the framebuffer, which keeps 2x titles from turning into fat
/// blocks - while the emulated LCD, drawn by `blit_lcd`, keeps its hard pixels.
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
    // Output pixel `o` samples the source at `(o + 0.5) / s - 0.5`, kept in
    // 1/256th of a source pixel so the whole thing stays integer arithmetic.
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

/// Source-over blend of `color` at `alpha`/255 into one framebuffer pixel.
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
    // `/255` without a division: `(t + (t >> 8)) >> 8` is exact for t < 65536.
    let ch = |shift: u32| {
        let t = ((dst >> shift) & 0xFF) * inv + ((color >> shift) & 0xFF) * alpha + 128;
        (t + (t >> 8)) >> 8
    };
    *slot = 0xFF00_0000 | (ch(16) << 16) | (ch(8) << 8) | ch(0);
}

/// Whether a byte sequence contains only drawable ASCII.
#[allow(dead_code)]
pub fn is_ascii_drawable(text: &str) -> bool {
    text.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

/// Unused today, kept for parity with FONT_DATA size checks in tests.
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
                ("机型".to_string(), "4980".to_string()),
                ("大小".to_string(), "304.9 KB".to_string()),
                ("存档".to_string(), "有".to_string()),
            ],
            primary: text::BTN_START.to_string(),
            empty: None,
        }
    }

    /// Home rows: the selection is a rounded capsule that stops short of the
    /// scrollbar groove, which in turn stops short of the detail divider.
    #[test]
    fn home_selection_is_a_capsule_clear_of_the_scrollbar() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..152)
            .map(|i| MenuEntry::new(&format!("Game {i:02}")))
            .collect();
        let mut fb = fb();
        ui.draw_home(&mut fb, "t", &items, 0, &info("x"), HINT);

        let x = RAIL_W + 18;
        let iy = CONTENT_TOP;
        let row_w = SCREEN_WIDTH as i32 - DETAIL_W - 8 - x - SCROLL_W - 10;
        let at = |x: i32, y: i32| fb[y as usize * SCREEN_WIDTH + x as usize];
        let mid = iy + ROW_H / 2;

        // Rounded corners: the page ground shows through the capsule corners.
        assert_ne!(at(x, iy), MENU_SEL, "top-left corner is square");
        assert_ne!(at(x + row_w - 1, iy), MENU_SEL, "top-right corner is square");
        assert_eq!(at(x, mid), MENU_SEL);
        assert_eq!(at(x + row_w - 1, mid), MENU_SEL);

        // The capsule must not run under the scrollbar groove.
        let track_x = x + row_w + 6;
        for y in iy..iy + ROW_H {
            for tx in track_x..track_x + SCROLL_W {
                assert_ne!(at(tx, y), MENU_SEL, "selection covers the scrollbar at ({tx},{y})");
            }
        }
    }

    /// Home rows and save rows share the same capsule treatment: same left
    /// edge, same row pitch, same fill.
    #[test]
    fn list_and_save_rows_share_the_capsule() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let rows = vec![
            SettingRow::action("A", "first", "go"),
            SettingRow::action("B", "second", "go"),
        ];
        let mut save = fb();
        ui.draw_page(&mut save, "t", "存档槽位", "说明", &rows, 1, HINT);

        let items = vec![MenuEntry::new("A"), MenuEntry::new("B")];
        let mut home = fb();
        ui.draw_home(&mut home, "t", &items, 1, &info("B"), HINT);

        let x = RAIL_W + 18;
        let at = |fb: &[u32], x: i32, y: i32| fb[y as usize * SCREEN_WIDTH + x as usize];
        // Mid-height of the selected row, away from the corner arcs.
        let iy = CONTENT_TOP + ROW_H + (ROW_H - 2) / 2;
        assert_eq!(at(&save, x + 2, iy), MENU_SEL, "save row lost the capsule");
        assert_eq!(at(&home, x + 2, iy), MENU_SEL, "home row lost the capsule");
    }

    /// The leading dot marks a saved title and nothing else.
    #[test]
    fn rows_with_a_save_carry_the_dot() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items = vec![MenuEntry::new("A.gam").with_save(), MenuEntry::new("B.gam")];
        let mut fb = fb();
        ui.draw_home(&mut fb, "t", &items, 1, &info("x"), HINT);

        let x = RAIL_W + 18 + 12;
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
    }

    /// The rail marks the live page: home lights cell 0, the save page cell
    /// 1, settings cell 2 - and only its own cell. The lit cell uses the
    /// same colour as a selected list row (v0.48), so count that.
    #[test]
    fn rail_highlights_the_current_page() {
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
        assert!(cell_on(&home, 0) > 200, "home page did not light cell 0");
        assert!(cell_on(&home, 1) < 20, "home page lit the save cell");

        let rows = vec![SettingRow::action("返回", "", "返回列表")];
        let mut save = fb();
        ui.draw_page(&mut save, "t", "存档槽位", "说明", &rows, 0, HINT);
        assert!(cell_on(&save, 1) > 200, "save page did not light cell 1");

        let mut set = fb();
        ui.draw_settings(&mut set, "t", &rows, 0, HINT);
        assert!(cell_on(&set, 2) > 200, "settings page did not light cell 2");
    }

    /// Long game lists used to produce a panel taller than the screen, which
    /// centred it at a negative y and drew it entirely off-screen.
    #[test]
    fn menu_stays_on_screen_with_many_items() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..152).map(|i| MenuEntry::new(&format!("Game {i:02}"))).collect();

        for selected in [0usize, 75, 151] {
            let mut buffer = fb();
            ui.draw_home(&mut buffer, "步步高模拟器", &items, selected, &info("Game 75"), HINT);
            let painted = buffer.iter().filter(|p| **p != 0).count();
            assert!(
                painted > 200_000,
                "home with 152 items painted only {painted} px (selected={selected}) - off-screen?"
            );
        }
    }

    #[test]
    fn selected_row_is_visible_for_any_index() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..200).map(|i| MenuEntry::new(&format!("G{i}"))).collect();
        for selected in [0usize, 1, 50, 199] {
            let mut buffer = fb();
            ui.draw_home(&mut buffer, "测", &items, selected, &info("G50"), HINT);
            assert!(
                buffer.iter().any(|p| *p == MENU_SEL),
                "selection highlight missing for selected={selected}"
            );
        }
    }

    #[test]
    fn empty_item_list_still_draws_panel() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let mut buffer = fb();
        ui.draw_home(
            &mut buffer,
            "步步高模拟器",
            &[],
            0,
            &InfoPanel::empty(text::INFO_EMPTY),
            HINT,
        );
        assert!(buffer.iter().any(|p| *p != 0), "empty home drew nothing");
    }

    /// The list viewport, the scrollbar and the detail divider never share
    /// pixels: rows stop at the groove, the groove stops at the divider.
    #[test]
    fn panes_do_not_overlap() {
        let x = RAIL_W + 18;
        let list_right = SCREEN_WIDTH as i32 - DETAIL_W - 8;
        let row_w = list_right - x - SCROLL_W - 10;
        assert!(row_w > 0, "no room for rows");
        let track_x = x + row_w + 6;
        assert!(
            track_x + SCROLL_W < SCREEN_WIDTH as i32 - DETAIL_W,
            "scrollbar runs into the detail divider"
        );
    }

    /// The selected row keeps the capsule; the launch pill is a plain solid
    /// fill so the two are told apart by shape, not by a shared rim. The
    /// accent green now survives only on the saved-row dot.
    #[test]
    fn home_paints_primary_button_and_selection() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..12)
            .map(|i| MenuEntry::new(&format!("game{i}.gam")).with_save())
            .collect();
        let mut buffer = fb();
        ui.draw_home(&mut buffer, "步步高模拟器", &items, 3, &info("game3.gam"), HINT);
        assert!(buffer.iter().any(|p| *p == DECK.primary), "no primary button");
        assert!(buffer.iter().any(|p| *p == MENU_SEL), "no selected row");
        assert!(buffer.iter().any(|p| *p == DECK.green), "no saved dot");
    }

    /// Pills are rounded capsules: the exact corner keeps the backdrop, one
    /// radius in is solid fill, and no accent strip or selection colour
    /// survives inside the pill rectangle.
    #[test]
    fn pills_are_rounded_and_flat() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..12).map(|i| MenuEntry::new(&format!("game{i}.gam"))).collect();
        let mut buffer = fb();
        fill_rect(&mut buffer, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, MENU_BG);
        ui.draw_home(&mut buffer, "步步高模拟器", &items, 3, &info("game3.gam"), HINT);
        let px = |buf: &[u32], x: i32, y: i32| buf[y as usize * SCREEN_WIDTH + x as usize];

        // Re-derive the primary pill rectangle the way draw_buttons places it.
        let by = SCREEN_HEIGHT as i32 - BOTTOM_H + (BOTTOM_H - PILL_H) / 2;
        let right = SCREEN_WIDTH as i32 - PAD - 2;
        let secondary = format!("\u{25B3} {}", text::BTN_SETTINGS);
        let sx = right - (text_width(&secondary, 2) + 2 * PILL_PAD);
        let primary = format!("\u{00D7} {}", text::BTN_START);
        let pw = text_width(&primary, 2) + 2 * PILL_PAD;
        let bx = sx - 10 - pw;
        assert_ne!(px(&buffer, bx, by), DECK.primary, "pill corner is cut back");
        assert_eq!(px(&buffer, bx + PILL_R, by + 1), DECK.primary, "pill body is a solid fill");

        assert_ne!(px(&buffer, bx + PILL_R, by), DECK.green, "pill top rim has no accent strip");
        assert_ne!(px(&buffer, bx + PILL_R, by + PILL_H - 1), DECK.green, "pill bottom rim has no accent strip");
        let mut has_green_glyph = false;
        for y in by..by + PILL_H {
            for x in bx..bx + pw {
                let p = px(&buffer, x, y);
                assert_ne!(p, MENU_SEL, "selection colour on the pill at ({x},{y})");
                if p == DECK.green {
                    has_green_glyph = true;
                }
            }
        }
        assert!(has_green_glyph, "key glyph on the pill must be highlighted with green");

        // The shared helper (save page CTA) is the same flat capsule.
        let mut buffer = fb();
        ui.button(&mut buffer, 40, 60, 260, 44, "\u{00D7} 返回列表");
        assert_eq!(px(&buffer, 40 + 22, 61), DECK.primary, "cta is a solid fill");
        assert_ne!(px(&buffer, 40 + 22, 60), DECK.green, "cta top rim has no accent strip");
        assert_ne!(px(&buffer, 40 + 22, 103), DECK.green, "cta bottom rim has no accent strip");
        let mut cta_has_green = false;
        for y in 60..104 {
            for x in 40..300 {
                let p = px(&buffer, x, y);
                assert_ne!(p, MENU_SEL, "selection colour on cta at ({x},{y})");
                if p == DECK.green {
                    cta_has_green = true;
                }
            }
        }
        assert!(cta_has_green, "cta key glyph must be highlighted with green");
    }

    /// The settings grid paints the selected field as a capsule, values as
    /// plain text, and the selected field's options as chips on the bottom
    /// strip.
    #[test]
    fn settings_grid_uses_text_values_and_chips() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let rows = vec![
            SettingRow::choice(
                "缩放",
                "3倍".to_string(),
                "",
                vec!["2倍".into(), "3倍".into(), "4倍".into()],
            ),
            SettingRow::choice("作弊码", "开".to_string(), "", vec!["关".into(), "开".into()]),
            SettingRow::action("返回", "", "返回列表"),
        ];
        let strip_sel = |fb: &[u32]| -> usize {
            fb.iter()
                .enumerate()
                .filter(|(i, p)| {
                    **p == DECK.menu_sel && (i / SCREEN_WIDTH) as i32 >= SCREEN_HEIGHT as i32 - BOTTOM_H
                })
                .count()
        };

        // Chip row: current option is a filled capsule on the bottom strip,
        // in the same colour as the selected field (v0.48).
        let mut chips = fb();
        ui.draw_settings(&mut chips, "设置", &rows, 0, text::settings_hint());
        assert!(chips.iter().any(|p| *p == MENU_SEL), "no selection capsule");
        assert!(strip_sel(&chips) > 100, "no option chip on the bottom strip");

        // Boolean row: no switch graphic any more — the field area stays
        // free of the accent ground, and the strip still offers 关/开 chips.
        let mut bools = fb();
        ui.draw_settings(&mut bools, "设置", &rows, 1, text::settings_hint());
        let x = RAIL_W + 18;
        let col_w = (SCREEN_WIDTH as i32 - PAD - 10 - x - FIELD_GAP) / 2;
        let fx = x + col_w + FIELD_GAP;
        let fy = CONTENT_TOP + 2;
        let field_green = (fy..fy + FIELD_H)
            .flat_map(|y| (fx..fx + col_w).map(move |xx| (xx, y)))
            .filter(|(xx, y)| bools[*y as usize * SCREEN_WIDTH + *xx as usize] == DECK.green)
            .count();
        assert_eq!(field_green, 0, "boolean field still paints a toggle");
        assert!(strip_sel(&bools) > 100, "no chip strip for the boolean row");
    }

    /// The touch hit tests must land where the eye sees the target: every
    /// rectangle they return is checked against the pixels the draw pass
    /// painted for the same control.
    #[test]
    fn hit_tests_land_on_the_painted_geometry() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..20)
            .map(|i| MenuEntry::new(&format!("G{i:02}.gam")))
            .collect();
        let panel = info("搬运工.gam");
        let mut buffer = fb();
        ui.draw_home(&mut buffer, "BBKEmu", &items, 3, &panel, HINT);

        // Rail: the lit cell for the games page is cell 0.
        let cell_mid = (CELL_TOP + CELL / 2, CELL_TOP + CELL / 2);
        assert_eq!(
            Ui::rail_cell_at(CELL / 2, cell_mid.1),
            Some(0),
            "rail cell 0 must hit"
        );
        assert_eq!(Ui::rail_cell_at(RAIL_W + 4, cell_mid.1), None, "rail must stop at RAIL_W");

        // List: row 3 (the selection capsule) must hit and its centre pixel
        // must be the capsule colour.
        let (first, rows) = list_window(items.len(), 3);
        let rel = 3 - first;
        assert!(rel < rows);
        let hit = Ui::list_row_at(RAIL_W + 40, CONTENT_TOP + rel as i32 * ROW_H + ROW_H / 2);
        assert_eq!(hit, Some(rel), "selected row must hit its own slot");
        let lx = RAIL_W + 18;
        let row_w = SCREEN_WIDTH as i32 - DETAIL_W - 8 - lx - SCROLL_W - 10;
        let top = CONTENT_TOP + rel as i32 * ROW_H;
        let capsule = (top..top + ROW_H)
            .flat_map(|y| (lx..lx + row_w).map(move |x| (x, y)))
            .filter(|(x, y)| buffer[*y as usize * SCREEN_WIDTH + *x as usize] == DECK.menu_sel)
            .count();
        assert!(capsule > 500, "hit row is not where the capsule was painted");

        // Pills: the primary pill centre pixel is primary ink.
        let (by, primary_rect, (sx, sw)) = pill_rects(&panel.primary);
        let (px, pw) = primary_rect.unwrap();
        assert_eq!(
            Ui::pill_at(px + pw / 2, by + PILL_H / 2, &panel.primary),
            Some(Pill::Primary)
        );
        assert_eq!(
            Ui::pill_at(sx + sw / 2, by + PILL_H / 2, &panel.primary),
            Some(Pill::Settings)
        );
        assert_eq!(
            buffer[(by + PILL_H / 2) as usize * SCREEN_WIDTH + (px + pw / 2) as usize],
            DECK.primary,
            "pill hit missed the painted pill"
        );
        // The pill must not be flush with the strip: one margin row above it
        // shows the bar, not the pill.
        assert_ne!(
            buffer[(by - 2) as usize * SCREEN_WIDTH + (px + pw / 2) as usize],
            DECK.primary,
            "pill still fills the footer"
        );

        // Settings grid: field 0 centre hits index 0 and shows the capsule.
        let rows = vec![
            SettingRow::choice("缩放", "3倍".to_string(), "", vec!["2倍".into(), "3倍".into()]),
            SettingRow::choice("作弊码", "开".to_string(), "", vec!["关".into(), "开".into()]),
        ];
        let mut grid = fb();
        ui.draw_settings(&mut grid, "设置", &rows, 0, text::settings_hint());
        let gx = RAIL_W + 18;
        let col_w = (SCREEN_WIDTH as i32 - PAD - 10 - gx - FIELD_GAP) / 2;
        let (fx, fy) = (gx, CONTENT_TOP + 2);
        assert_eq!(Ui::grid_field_at(fx + col_w / 2, fy + FIELD_H / 2, rows.len()), Some(0));
        assert_eq!(
            grid[(fy + FIELD_H / 2) as usize * SCREEN_WIDTH + (fx + col_w / 2) as usize],
            DECK.menu_sel,
            "grid hit missed the capsule"
        );
        // Option chip strip: first chip of row 0 centre.
        let chip0_x = gx + text_width("缩放", 2) + 18 + chip_width("2倍") / 2;
        assert_eq!(
            Ui::optstrip_chip_at(chip0_x, by + PILL_H / 2, "缩放", &rows[0]),
            Some(0)
        );
    }


    #[test]
    fn cjk_labels_paint_pixels() {
        let mut buffer = fb();
        let before = buffer.iter().filter(|p| **p != 0).count();
        let end = draw_text(&mut buffer, 40, 40, "一中传奇", TEXT_MAIN, 2);
        let after = buffer.iter().filter(|p| **p != 0).count();
        assert!(after > before + 200, "CJK text painted only {} px", after - before);
        assert_eq!(end, 40 + 4 * 16);
    }

    /// The UI text is upscaled bilinearly (v0.26): at 2x every stroke edge
    /// must land on a blend of ink and background, while the emulated LCD keeps
    /// hard pixels. At 1x there is nothing to interpolate, so it stays 2-tone.
    #[test]
    fn text_is_antialiased_at_every_size() {
        let mid_tones = |scale: u32| {
            let mut buffer = fb();
            fill_rect(&mut buffer, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, MENU_BG);
            draw_text(&mut buffer, 40, 40, "测 A", TEXT_MAIN, scale);
            buffer
                .iter()
                .filter(|p| **p != MENU_BG && **p != TEXT_MAIN)
                .count()
        };
        let native = mid_tones(2);
        assert!(native > 20, "16px text painted no in-between tone");
        let title = mid_tones(4);
        assert!(
            title > native * 2,
            "2x text should carry more soft pixels: {title} vs {native}"
        );
    }

    #[test]
    fn text_scale_snaps_to_the_sixteen_pixel_grid() {
        assert_eq!(advance('中', 2), 16);
        assert_eq!(advance('A', 2), 8, "ASCII is half-width next to a hanzi");
        assert_eq!(advance('A', 4), 16);
        assert_eq!(text_width("中A", 2), 24);
    }

    #[test]
    fn missing_glyph_still_advances() {
        let mut buffer = fb();
        let end = draw_text(&mut buffer, 0, 0, "\u{10FFFF}", TEXT_MAIN, 2);
        assert_eq!(end, 16);
    }

    #[test]
    fn clip_text_counts_cjk_as_two_columns() {
        assert_eq!(clip_text("一中传奇", 40, 2), "一中");
        assert_eq!(clip_text("abcdef", 40, 2), "abcde");
        assert_eq!(clip_text("abc", 400, 2), "abc");
    }

    #[test]
    fn settings_panel_draws_values() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let rows = vec![
            SettingRow::choice("缩放", "5倍".to_string(), "", vec!["4倍".into(), "5倍".into()]),
            SettingRow::choice("滤镜", "灰".to_string(), "", vec!["灰".into(), "绿".into()]),
            SettingRow::action("返回", "", "返回列表"),
        ];
        let mut buffer = fb();
        ui.draw_settings(&mut buffer, "设置", &rows, 1, text::settings_hint());
        assert!(buffer.iter().any(|p| *p == MENU_SEL), "no selection highlight");
        assert!(buffer.iter().any(|p| *p == ACCENT), "no accent value text");
    }

    /// The menu backdrop must be fully opaque: whatever was painted before (in
    /// particular a game frame) may not survive underneath, otherwise a
    /// changing LCD image would show through as flicker.
    #[test]
    fn menu_backdrop_is_opaque() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..12).map(|i| MenuEntry::new(&format!("game{i}.gam"))).collect();
        let mut white = vec![0xFFFFFFFFu32; SCREEN_WIDTH * SCREEN_HEIGHT];
        let mut black = vec![0xFF000000u32; SCREEN_WIDTH * SCREEN_HEIGHT];
        for fb in [&mut white, &mut black] {
            fill_rect(fb, 0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, MENU_BG);
            ui.draw_home(fb, "步步高模拟器", &items, 3, &info("game3.gam"), HINT);
        }
        assert_eq!(white, black, "menu pixels depend on the previous frame");
    }

    /// Every shipped skin must paint its own page ground, selection fill and
    /// counter accent — the three colours that define a skin at a glance — and
    /// they must differ from Deck so switching is visible at all.
    /// (v0.48: rail cells and option chips now share the selection fill, so
    /// the old "selection bar" green is no longer painted on this page.)
    #[test]
    fn every_skin_paints_its_own_chrome() {
        let items: Vec<MenuEntry> = (0..12)
            .map(|i| MenuEntry::with_value(&format!("game{i}.gam"), "304 KB"))
            .collect();
        for palette in SKINS {
            let mut ui = Ui::new(&touch_keyboard());
            ui.skin = palette;
            let mut buffer = fb();
            fill_rect(
                &mut buffer,
                0,
                0,
                SCREEN_WIDTH as i32,
                SCREEN_HEIGHT as i32,
                palette.menu_bg,
            );
            ui.draw_home(&mut buffer, "步步高模拟器", &items, 3, &info("game3.gam"), HINT);
            assert!(
                buffer.iter().any(|p| *p == palette.menu_bg),
                "skin {:?} never paints its page ground",
                palette
            );
            assert!(
                buffer.iter().any(|p| *p == palette.menu_sel),
                "skin {:?} never paints its selection fill",
                palette
            );
            assert!(
                buffer.iter().any(|p| *p == palette.accent),
                "skin {:?} never paints its counter accent",
                palette
            );
        }
        // And the three non-default skins are each distinguishable from Deck.
        for palette in [PAPER, POCKET, AURORA] {
            assert_ne!(palette.menu_bg, DECK.menu_bg);
            assert_ne!(palette.menu_sel, DECK.menu_sel);
            assert_ne!(palette.accent, DECK.accent);
        }
    }

    /// A light skin must keep its ink readable: text colours on light ground
    /// are dark, on dark ground light. Guards against a future palette edit
    /// that swaps ground but keeps Deck's light ink (invisible on paper).
    #[test]
    fn skin_ink_contrasts_with_its_ground() {
        fn luminance(c: u32) -> u32 {
            let r = c & 0xFF;
            let g = (c >> 8) & 0xFF;
            let b = (c >> 16) & 0xFF;
            (r * 299 + g * 587 + b * 114) / 1000
        }
        for palette in SKINS {
            let ground = luminance(palette.menu_bg);
            for (name, ink) in [("text_main", palette.text_main), ("text_dim", palette.text_dim)] {
                let ink_l = luminance(ink);
                let gap = ink_l.abs_diff(ground);
                assert!(gap >= 60, "{name} ink {ink_l} is lost on ground {ground} for {palette:?}");
            }
        }
    }

    /// Every ink the chrome paints on a filled surface must clear the 3:1 bar.
    /// The paper skin used to set `accent == menu_sel` and `primary ==
    /// text_main`, which painted a red label on a red capsule and a black
    /// button label on a black pill — both invisible on hardware.
    #[test]
    fn every_skin_keeps_its_surface_ink_legible() {
        for sk in SKINS {
            let pairs = [
                ("selection label", sk.menu_sel, sk.on_sel),
                (
                    "selection value",
                    sk.menu_sel,
                    legible(sk.menu_sel, sk.accent, sk.on_sel),
                ),
                (
                    "selection field label",
                    sk.menu_sel,
                    legible(sk.menu_sel, sk.accent, sk.on_sel),
                ),
                ("primary label", sk.primary, sk.on_primary),
                (
                    "primary key glyph",
                    sk.primary,
                    legible(sk.primary, sk.green, sk.on_primary),
                ),
                (
                    "outlined pill key glyph",
                    sk.panel_head,
                    legible(sk.panel_head, sk.green, sk.text_main),
                ),
                ("card value", sk.panel_bg, sk.text_main),
                ("card label", sk.panel_bg, sk.text_dim),
                ("counter", sk.panel_bg, sk.accent),
                ("detail title", sk.panel_bg, sk.accent),
                ("hint key", sk.bar_bg, sk.green),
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
                        "keyboard {group:?} pressed={pressed}: {ink:#010x} on {bg:#010x} is {ratio:.2}:1 in {sk:?}"
                    );
                }
            }
        }
    }

    /// The guard itself has to fire only when the wanted ink really is lost.
    #[test]
    fn legible_falls_back_only_when_the_ink_would_disappear() {
        let bg = PAPER.menu_sel;
        assert_eq!(legible(bg, PAPER.accent, PAPER.on_sel), PAPER.on_sel);
        assert_eq!(legible(bg, PAPER.on_sel, 0), PAPER.on_sel);
        // Deck's amber reads on its blue capsule, so the accent survives.
        assert_eq!(legible(DECK.menu_sel, DECK.accent, DECK.on_sel), DECK.accent);
        assert!(contrast(0xFF000000, 0xFFFFFFFF) > 20.0);
        assert!((contrast(PAPER.menu_bg, PAPER.menu_bg) - 1.0).abs() < 0.001);
    }
}
