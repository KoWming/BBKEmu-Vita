//! Software rasterized UI drawn directly into the 960x544 ABGR framebuffer:
//! the two-pane home screen, the settings page, the touch keyboard, the
//! in-game bezel and transient messages.
//!
//! Text uses two embedded anti-aliased bitmap fonts: 16x16 hanzi (see
//! [`crate::cjk_font`]) and half-width 8x16 Latin (see [`crate::latin_font`]),
//! so game names such as `一中传奇.gam` render verbatim and file sizes line up
//! in a column; no external font library is needed.
//!
//! Layout follows the reference launcher the user asked for: a title strip on
//! top, a scrolling game list on the left, a details card on the right with
//! the launch button, and a key-hint strip along the bottom. The palette is
//! BBK-flavoured - deep slate chrome, a green "LCD" accent for selection and
//! the primary action, amber for values (the machine's own label ink).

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

/// Page background behind the cards (also the opaque menu backdrop).
pub const MENU_BG: u32 = rgba(16, 18, 22, 255);
/// Title strip / key-hint strip.
const BAR_BG: u32 = rgba(23, 26, 32, 255);
/// Card body.
const PANEL_BG: u32 = rgba(31, 35, 43, 255);
/// Card header strip.
const PANEL_HEAD: u32 = rgba(38, 43, 52, 255);
/// Hairline borders and dividers.
const LINE: u32 = rgba(56, 63, 75, 255);
/// Scrollbar groove, deliberately darker than a border.
const TRACK: u32 = rgba(40, 45, 54, 255);
/// Selected row fill.
pub const MENU_SEL: u32 = rgba(33, 84, 122, 255);
/// LCD-green accent (selection edge, primary button rim).
const GREEN: u32 = rgba(126, 217, 87, 255);
/// Primary button fill.
const PRIMARY: u32 = rgba(36, 112, 70, 255);
/// Values / highlights.
pub const ACCENT: u32 = rgba(255, 200, 87, 255);
pub const TEXT_MAIN: u32 = rgba(236, 240, 246, 255);
pub const TEXT_DIM: u32 = rgba(146, 154, 166, 255);

const KEYBOARD_BG: u32 = rgba(20, 22, 27, 235);
const KEYBOARD_KEY: u32 = rgba(56, 62, 72, 245);
const KEYBOARD_KEY_PRESSED: u32 = rgba(210, 210, 120, 255);

// --- geometry --------------------------------------------------------------

const TOP_H: i32 = 46;
const BOTTOM_H: i32 = 44;
const PAD: i32 = 14;
/// Left (list) card width; the details card takes the rest.
const LIST_W: i32 = 424;
/// Settings list column. Slightly wider than the game list because every row
/// carries a value on its right edge.
const SET_LIST_W: i32 = 430;
const CARD_Y: i32 = TOP_H + 6;
const CARD_H: i32 = SCREEN_HEIGHT as i32 - BOTTOM_H - 6 - CARD_Y;
const HEAD_H: i32 = 30;
const ROW_H: i32 = 38;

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

/// Group chip indices into rows that fit `width`; used to size the block
/// before it is drawn (chips are bottom-aligned, so the height must be known
/// in advance).
fn chip_rows(options: &[String], width: i32) -> Vec<Vec<usize>> {
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut row: Vec<usize> = Vec::new();
    let mut used = 0;
    for (i, option) in options.iter().enumerate() {
        let w = chip_width(option);
        let gap = if row.is_empty() { 0 } else { 8 };
        if !row.is_empty() && used + gap + w > width {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        used += if used == 0 { w } else { gap + w };
        row.push(i);
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

/// One row of the settings page: what the list column shows plus what the
/// detail column explains.
pub struct SettingRow {
    pub label: String,
    /// Live value, right aligned in the list (`""` for action rows).
    pub value: String,
    /// One sentence about the option, wrapped by the detail column.
    pub desc: &'static str,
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
    pub fn action(label: &str, desc: &'static str, cta: &'static str) -> Self {
        SettingRow {
            label: label.to_string(),
            value: String::new(),
            desc,
            options: Vec::new(),
            current: None,
            cta,
        }
    }

    /// A row whose value is one of `options`; the live one is found by label so
    /// the row cannot drift out of sync with what left/right cycles through.
    pub fn choice(label: &str, value: String, desc: &'static str, options: Vec<String>) -> Self {
        let current = options.iter().position(|o| *o == value);
        SettingRow {
            label: label.to_string(),
            value,
            desc,
            options,
            current,
            cta: "",
        }
    }
}

pub struct Ui {
    /// Keys with their live pressed state for highlight rendering.
    pub keyboard: Vec<(TouchKey, bool)>,
    /// Optional translucent message line with expiry (ms since boot).
    message: Option<(String, u64)>,
}

/// One row of the game list.
#[derive(Clone)]
pub struct MenuEntry {
    pub label: String,
    /// Right-aligned secondary text (usually the file size).
    pub value: Option<String>,
}

impl MenuEntry {
    pub fn new(label: &str) -> Self {
        Self {
            label: label.to_string(),
            value: None,
        }
    }

    pub fn with_value(label: &str, value: &str) -> Self {
        Self {
            label: label.to_string(),
            value: Some(value.to_string()),
        }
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

    // -- home screen --------------------------------------------------------

    /// Two-pane home screen: game list on the left, details on the right.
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
        self.draw_shell(fb, title, &format!("{}/{}", (selected + 1).min(items.len()), items.len()), hint);

        let list_x = PAD;
        let info_x = PAD + LIST_W + 10;
        let info_w = SCREEN_WIDTH as i32 - info_x - PAD;

        self.draw_card(fb, list_x, CARD_Y, LIST_W, CARD_H, text::GAME_LIST_TITLE);
        self.draw_card(fb, info_x, CARD_Y, info_w, CARD_H, text::GAME_INFO_TITLE);

        self.draw_list(fb, list_x, items, selected);
        self.draw_info(fb, info_x, info_w, info);
    }

    /// Title strip + key-hint strip shown on every page.
    fn draw_shell(&self, fb: &mut [u32], title: &str, counter: &str, hint: &str) {
        fill_rect(fb, 0, 0, SCREEN_WIDTH as i32, TOP_H, BAR_BG);
        fill_rect(fb, 0, TOP_H - 2, SCREEN_WIDTH as i32, 2, LINE);
        // Green tick before the title, echoing the LCD edge of the machine.
        fill_rect(fb, PAD, TOP_H / 2 - 8, 4, 16, GREEN);
        let tx = PAD + 12;
        draw_text(fb, tx, 15, clip_text(title, 600, 2), TEXT_MAIN, 2);
        let cw = text_width(counter, 2);
        draw_text(fb, SCREEN_WIDTH as i32 - PAD - cw, 15, counter, ACCENT, 2);

        fill_rect(fb, 0, SCREEN_HEIGHT as i32 - BOTTOM_H, SCREEN_WIDTH as i32, BOTTOM_H, BAR_BG);
        fill_rect(fb, 0, SCREEN_HEIGHT as i32 - BOTTOM_H, SCREEN_WIDTH as i32, 2, LINE);
        draw_text(
            fb,
            PAD,
            SCREEN_HEIGHT as i32 - BOTTOM_H + 14,
            clip_text(hint, SCREEN_WIDTH as i32 - 2 * PAD, 2),
            TEXT_DIM,
            2,
        );
    }

    /// Card frame: header strip with a title and a hairline body border.
    fn draw_card(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, title: &str) {
        fill_rect(fb, x, y, w, h, PANEL_BG);
        fill_rect(fb, x, y, w, HEAD_H, PANEL_HEAD);
        fill_rect(fb, x, y + HEAD_H, w, 1, LINE);
        // 1px outline, drawn last so the header cannot cover it.
        for (px, py, pw, ph) in [
            (x, y, w, 1),
            (x, y + h - 1, w, 1),
            (x, y, 1, h),
            (x + w - 1, y, 1, h),
        ] {
            fill_rect(fb, px, py, pw, ph, LINE);
        }
        draw_text(fb, x + 14, y + 8, clip_text(title, w - 28, 2), TEXT_DIM, 2);
    }

    fn draw_list(&self, fb: &mut [u32], x: i32, items: &[MenuEntry], selected: usize) {
        let top = CARD_Y + HEAD_H + 4;
        let visible = ((CARD_H - HEAD_H - 8) / ROW_H).max(1) as usize;
        let rows = items.len().min(visible);
        let first = if items.len() <= visible {
            0
        } else {
            let half = visible / 2;
            selected.saturating_sub(half).min(items.len() - visible)
        };

        for (row, idx) in (first..first + rows).enumerate() {
            let item = &items[idx];
            let iy = top + row as i32 * ROW_H;
            let is_sel = idx == selected;
            if is_sel {
                fill_rect(fb, x + 4, iy, LIST_W - 8, ROW_H - 4, MENU_SEL);
                fill_rect(fb, x + 4, iy, 4, ROW_H - 4, GREEN);
            }
            let color = if is_sel { TEXT_MAIN } else { TEXT_DIM };
            let text_x = x + 18;
            let value_w = item.value.as_deref().map(|v| text_width(v, 2) + 26).unwrap_or(0);
            let label = clip_text(&item.label, LIST_W - 36 - value_w, 2);
            draw_text(fb, text_x, iy + 10, label, color, 2);
            if let Some(value) = item.value.as_deref() {
                let vx = x + LIST_W - 24 - text_width(value, 2);
                draw_text(fb, vx, iy + 10, value, TEXT_DIM, 2);
            }
        }

        if items.is_empty() {
            draw_text(fb, x + 18, top + 10, text::NO_GAMES, TEXT_DIM, 2);
        }

        // Thin scrollbar on the card's right edge: with 150+ cartridges the
        // viewport only ever shows a slice, so the position needs to be
        // visible at a glance.
        if items.len() > visible {
            let track_x = x + LIST_W - 9;
            let track_h = rows as i32 * ROW_H - 6;
            fill_rect(fb, track_x, top, 3, track_h, TRACK);
            let thumb_h = ((visible as i32 * track_h) / items.len() as i32).max(24);
            let span = (track_h - thumb_h).max(1);
            let pos = (first as i32 * span) / (items.len() - visible).max(1) as i32;
            fill_rect(fb, track_x, top + pos, 3, thumb_h, TEXT_DIM);
        }
    }

    fn draw_info(&self, fb: &mut [u32], x: i32, w: i32, info: &InfoPanel) {
        let inner = w - 36;
        let mut y = CARD_Y + HEAD_H + 16;

        if info.title.is_empty() {
            if let Some(msg) = info.empty.as_deref() {
                draw_text(fb, x + 18, y, clip_text(msg, inner, 2), TEXT_DIM, 2);
            }
            self.draw_buttons(fb, x, w, info);
            return;
        }

        // Heading: scale 4 keeps ASCII and 16px CJK at the same 32px height.
        draw_text(fb, x + 18, y, clip_text(&info.title, inner, 4), ACCENT, 4);
        y += 44;
        fill_rect(fb, x + 18, y, inner, 1, LINE);
        y += 14;

        for (label, value) in &info.fields {
            draw_text(fb, x + 18, y, clip_text(label, 80, 2), TEXT_DIM, 2);
            draw_text(
                fb,
                x + 100,
                y,
                clip_text(value, inner - 82, 2),
                TEXT_MAIN,
                2,
            );
            y += 28;
        }

        self.draw_buttons(fb, x, w, info);
    }

    /// Primary (launch) and secondary (settings) buttons along the card floor.
    fn draw_buttons(&self, fb: &mut [u32], x: i32, w: i32, info: &InfoPanel) {
        let h = 44;
        let by = CARD_Y + CARD_H - h - 16;
        let gap = 12;
        let bw = (w - 36 - gap) / 2;

        if !info.primary.is_empty() {
            let bx = x + 18;
            fill_rect(fb, bx, by, bw, h, PRIMARY);
            fill_rect(fb, bx, by, bw, 2, GREEN);
            self.center_label(fb, bx, by, bw, h, &format!("\u{00D7} {}", info.primary), TEXT_MAIN);
        }

        let bx = x + 18 + bw + gap;
        fill_rect(fb, bx, by, bw, h, PANEL_HEAD);
        fill_rect(fb, bx, by, bw, 1, LINE);
        fill_rect(fb, bx, by + h - 1, bw, 1, LINE);
        fill_rect(fb, bx, by, 1, h, LINE);
        fill_rect(fb, bx + bw - 1, by, 1, h, LINE);
        self.center_label(fb, bx, by, bw, h, &format!("\u{25B3} {}", text::BTN_SETTINGS), TEXT_MAIN);
    }

    /// Filled primary button with the green rim used on the home screen.
    fn button(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, label: &str) {
        fill_rect(fb, x, y, w, h, PRIMARY);
        fill_rect(fb, x, y, w, 2, GREEN);
        self.center_label(fb, x, y, w, h, label, TEXT_MAIN);
    }

    fn center_label(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, label: &str, color: u32) {
        let tw = text_width(label, 2);
        draw_text(fb, x + (w - tw).max(2) / 2, y + (h - 16) / 2, label, color, 2);
    }

    // -- settings page ------------------------------------------------------

    /// Settings page: the option list on the left, and on the right what the
    /// highlighted option does plus every value it can take. Two cards keeps
    /// the page in the same visual language as the home screen instead of a
    /// single narrow column with dead margins.
    pub fn draw_settings(
        &self,
        fb: &mut [u32],
        title: &str,
        rows: &[SettingRow],
        selected: usize,
        hint: &str,
    ) {
        self.draw_shell(fb, title, &format!("{}/{}", selected + 1, rows.len()), hint);

        let list_x = PAD;
        self.draw_card(fb, list_x, CARD_Y, SET_LIST_W, CARD_H, text::SETTINGS_CARD_TITLE);
        self.draw_settings_list(fb, list_x, rows, selected);

        let info_x = list_x + SET_LIST_W + 10;
        let info_w = SCREEN_WIDTH as i32 - PAD - info_x;
        self.draw_card(fb, info_x, CARD_Y, info_w, CARD_H, text::SETTINGS_DETAIL_TITLE);
        if let Some(row) = rows.get(selected) {
            self.draw_settings_detail(fb, info_x, info_w, row);
        }
    }

    fn draw_settings_list(&self, fb: &mut [u32], x: i32, rows: &[SettingRow], selected: usize) {
        let w = SET_LIST_W;
        // 28 px keeps all fourteen rows on one screen once a game is running.
        let row_h = 28;
        let top = CARD_Y + HEAD_H + 4;
        let visible = ((CARD_H - HEAD_H - 8) / row_h).max(1) as usize;
        let count = rows.len().min(visible);
        let first = if rows.len() <= visible {
            0
        } else {
            let half = visible / 2;
            selected.saturating_sub(half).min(rows.len() - visible)
        };

        for (row, idx) in (first..first + count).enumerate() {
            let item = &rows[idx];
            let iy = top + row as i32 * row_h;
            let is_sel = idx == selected;
            if is_sel {
                fill_rect(fb, x + 4, iy, w - 8, row_h - 2, MENU_SEL);
                fill_rect(fb, x + 4, iy, 4, row_h - 2, GREEN);
            }
            let color = if is_sel { TEXT_MAIN } else { TEXT_DIM };
            draw_text(fb, x + 18, iy + 6, clip_text(&item.label, w / 2 - 20, 2), color, 2);
            if !item.value.is_empty() {
                let v = clip_text(&item.value, w / 2 - 30, 2);
                let vx = x + w - 20 - text_width(v, 2);
                draw_text(fb, vx, iy + 6, v, ACCENT, 2);
            }
        }
    }

    /// Detail column: the option name and its live value in large type at the
    /// top, the explanation centered in the space that is left, and the chips
    /// with every value the option cycles through pinned to the bottom edge -
    /// so the card is anchored on both sides instead of bottom-heavy.
    fn draw_settings_detail(&self, fb: &mut [u32], x: i32, w: i32, row: &SettingRow) {
        const CHIP_H: i32 = 34;
        const CHIP_GAP: i32 = 8;
        const LINE_H: i32 = 26;
        const BIG_H: i32 = 34;

        let left = x + 20;
        let width = w - 40;
        let bottom = CARD_Y + CARD_H - 16;

        // Top block: name, then the live value underneath in accent ink.
        let mut y = CARD_Y + HEAD_H + 16;
        draw_text(fb, left, y, clip_text(&row.label, width, 4), TEXT_MAIN, 4);
        y += BIG_H;
        if !row.value.is_empty() {
            draw_text(fb, left, y, clip_text(&row.value, width, 4), ACCENT, 4);
            y += BIG_H;
        }
        y += 6;
        fill_rect(fb, left, y, width, 1, LINE);
        y += 12;

        // Bottom block: the chips and their caption, measured bottom-up.
        let groups = chip_rows(&row.options, width);
        let chips_h = if groups.is_empty() {
            0
        } else {
            groups.len() as i32 * (CHIP_H + CHIP_GAP) - CHIP_GAP
        };
        let chips_y = bottom - chips_h;
        let band_bottom = if chips_h > 0 { chips_y - 38 } else { bottom };

        // Explanation: anchored under the top block so the header and its
        // sentence read as one unit; the slack falls before the chips, which
        // are pinned to the bottom edge.
        let lines = wrap_text(row.desc, width, 2);
        let desc_h = lines.len() as i32 * LINE_H - (LINE_H - 16);
        let _ = (band_bottom, desc_h);
        let mut ly = y;
        for line in lines {
            draw_text(fb, left, ly, line, TEXT_DIM, 2);
            ly += LINE_H;
        }

        if chips_h == 0 {
            // Action rows get a button on the card floor, matching the home
            // screen's primary button so "press X" reads as the same gesture.
            if !row.cta.is_empty() {
                let h = 44;
                let bw = width.min(260);
                self.button(fb, left, bottom - h, bw, h, &format!("\u{00D7} {}", row.cta));
            }
            return;
        }
        draw_text(fb, left, chips_y - 26, text::SETTINGS_VALUES_TITLE, TEXT_DIM, 2);
        let mut cy = chips_y;
        for group in groups {
            let mut cx = left;
            for idx in group {
                let label = &row.options[idx];
                let cw = chip_width(label);
                let on = row.current == Some(idx);
                fill_rect(fb, cx, cy, cw, CHIP_H, if on { ACCENT } else { PANEL_HEAD });
                if !on {
                    // 1px outline keeps the chips readable on the card body.
                    fill_rect(fb, cx, cy, cw, 1, LINE);
                    fill_rect(fb, cx, cy + CHIP_H - 1, cw, 1, LINE);
                    fill_rect(fb, cx, cy, 1, CHIP_H, LINE);
                    fill_rect(fb, cx + cw - 1, cy, 1, CHIP_H, LINE);
                }
                let ink = if on { MENU_BG } else { TEXT_DIM };
                draw_text(fb, cx + CHIP_PAD, cy + (CHIP_H - 16) / 2, label, ink, 2);
                cx += cw + CHIP_GAP;
            }
            cy += CHIP_H + CHIP_GAP;
        }
    }

    // -- in-game chrome -----------------------------------------------------

    /// Thin bezel around the emulated LCD so it reads as a screen set into the
    /// machine instead of a rectangle floating on black.
    pub fn draw_bezel(&self, fb: &mut [u32], x: i32, y: i32, w: i32, h: i32) {
        // Outer frame, then a darker gap, then the LCD itself.
        for i in 0..3 {
            fill_rect(fb, x - 4 - i, y - 4 - i, w + 8 + 2 * i, 1, LINE);
            fill_rect(fb, x - 4 - i, y + h + 3 + i, w + 8 + 2 * i, 1, LINE);
            fill_rect(fb, x - 4 - i, y - 4 - i, 1, h + 8 + 2 * i, LINE);
            fill_rect(fb, x + w + 3 + i, y - 4 - i, 1, h + 8 + 2 * i, LINE);
        }
        fill_rect(fb, x - 1, y - 1, w + 2, 1, rgba(0, 0, 0, 255));
        fill_rect(fb, x - 1, y + h, w + 2, 1, rgba(0, 0, 0, 255));
        fill_rect(fb, x - 1, y - 1, 1, h + 2, rgba(0, 0, 0, 255));
        fill_rect(fb, x + w, y - 1, 1, h + 2, rgba(0, 0, 0, 255));
    }

    // -- overlays -----------------------------------------------------------

    /// Draw the touch keyboard overlay.
    pub fn draw_keyboard(&self, fb: &mut [u32]) {
        let origin_x = SCREEN_WIDTH as i32 - 510; // right aligned
        let origin_y = SCREEN_HEIGHT as i32 - 480; // bottom aligned
        let scale = 3; // 8px glyph * 3 = 24px cells

        fill_rect(fb, origin_x, origin_y, 500, 470, KEYBOARD_BG);

        for (k, pressed) in &self.keyboard {
            let x = origin_x + k.x as i32 * scale;
            let y = origin_y + k.y as i32 * scale;
            let w = k.w as i32 * scale;
            let h = k.h as i32 * scale;
            let color = if *pressed { KEYBOARD_KEY_PRESSED } else { KEYBOARD_KEY };
            fill_rect(fb, x, y, w, h, color);

            // 按键名走 `text::key_label`：功能键是中文，字母数字保持原样。
            let label = clip_text(text::key_label(k.key), w - 8, 2);
            let label_w = text_width(label, 2);
            let tx = x + ((w - label_w).max(2)) / 2;
            let ty = y + ((h - 16).max(0)) / 2;
            draw_text(fb, tx, ty, label, TEXT_MAIN, 2);
        }

        draw_text(
            fb,
            origin_x + 6,
            origin_y + 452,
            text::KEYBOARD_FOOTER,
            TEXT_DIM,
            2,
        );
    }

    /// Draw the transient status message at the top of the screen.
    pub fn draw_message(&self, fb: &mut [u32], now_ms: u64) {
        if let Some((msg, at)) = &self.message {
            if now_ms.saturating_sub(*at) > 2000 {
                return;
            }
            let w = (text_width(msg, 2) + 40).min(SCREEN_WIDTH as i32 - 20);
            let x = (SCREEN_WIDTH as i32 - w) / 2;
            fill_rect(fb, x, 56, w, 40, BAR_BG);
            fill_rect(fb, x, 94, w, 2, GREEN);
            draw_text(fb, x + 20, 66, clip_text(msg, w - 40, 2), TEXT_MAIN, 2);
        }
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

    /// The two panes must not overlap: the list card ends before the info card
    /// starts, otherwise long names would be painted twice on top of each
    /// other.
    #[test]
    fn panes_do_not_overlap() {
        let list_right = PAD + LIST_W;
        let info_left = PAD + LIST_W + 10;
        assert!(info_left > list_right);
        assert_eq!(info_left + (SCREEN_WIDTH as i32 - info_left - PAD) + PAD, SCREEN_WIDTH as i32);
    }

    /// The launch button and the selected row share the green accent; both are
    /// the primary affordances of the home screen.
    #[test]
    fn home_paints_primary_button_and_selection() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let items: Vec<MenuEntry> = (0..12).map(|i| MenuEntry::new(&format!("game{i}.gam"))).collect();
        let mut buffer = fb();
        ui.draw_home(&mut buffer, "步步高模拟器", &items, 3, &info("game3.gam"), HINT);
        assert!(buffer.iter().any(|p| *p == PRIMARY), "no primary button");
        assert!(buffer.iter().any(|p| *p == MENU_SEL), "no selected row");
        assert!(buffer.iter().any(|p| *p == GREEN), "no accent edge");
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
            SettingRow::choice("主题", "灰".to_string(), "", vec!["灰".into(), "绿".into()]),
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
}
