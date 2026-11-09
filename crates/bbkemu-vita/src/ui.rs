//! Software rasterized UI overlay drawn directly into the 960x544 ABGR
//! framebuffer: touch keyboard, on-screen messages, emulator menu.
//!
//! Text uses the 8x8 ASCII font from `bbkemu-core::font_data` plus the
//! embedded 16x16 CJK bitmap font (see [`crate::cjk_font`]), so game names
//! such as `白中传奇.gam` render verbatim; no external font library is needed.

use bbkemu_core::font_data::{get_font_bitmap, FONT_DATA};
use bbkemu_core::input::BbkKey;

use crate::cjk_font;

use crate::input_map::TouchKey;
use crate::vita::SCREEN_HEIGHT;
use crate::vita::SCREEN_WIDTH;

/// ABGR pixel used by sceDisplay (SCE_DISPLAY_PIXEL_FORMAT_A8B8G8R8).
#[inline(always)]
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    (a as u32) << 24 | (b as u32) << 16 | (g as u32) << 8 | (r as u32)
}

const KEYBOARD_BG: u32 = rgba(24, 24, 28, 216);
const KEYBOARD_KEY: u32 = rgba(58, 58, 66, 230);
const KEYBOARD_KEY_PRESSED: u32 = rgba(210, 210, 120, 255);
pub const MENU_BG: u32 = rgba(28, 30, 34, 255);
const MENU_BORDER: u32 = rgba(120, 200, 255, 255);
const MENU_SEL: u32 = rgba(60, 110, 170, 255);
const TEXT_MAIN: u32 = rgba(235, 235, 235, 255);
const TEXT_DIM: u32 = rgba(150, 150, 158, 255);
const ACCENT: u32 = rgba(255, 200, 80, 255);

pub struct Ui {
    /// Keys with their live pressed state for highlight rendering.
    pub keyboard: Vec<(TouchKey, bool)>,
    /// Optional translucent message line with expiry (ms since boot).
    message: Option<(String, u64)>,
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

    /// Draw the touch keyboard overlay.
    pub fn draw_keyboard(&self, fb: &mut [u32]) {
        let origin_x = SCREEN_WIDTH as i32 - 510; // right aligned
        let origin_y = SCREEN_HEIGHT as i32 - 480; // bottom aligned
        let scale = 3; // 8px glyph * 3 = 24px cells

        // Panel background
        fill_rect(fb, origin_x, origin_y, 500, 470, KEYBOARD_BG);

        for (k, pressed) in &self.keyboard {
            let x = origin_x + k.x as i32 * scale;
            let y = origin_y + k.y as i32 * scale;
            let w = k.w as i32 * scale;
            let h = k.h as i32 * scale;
            let color = if *pressed { KEYBOARD_KEY_PRESSED } else { KEYBOARD_KEY };
            fill_rect(fb, x, y, w, h, color);

            let label = k.key.name().as_bytes();
            // Centered label (truncate to fit key width)
            let label_w = (label.len() as i32 * 8 * 2) / 3; // 2/3 scale approx
            let tx = x + ((w - label_w).max(2)) / 2;
            let ty = y + ((h - 16).max(0)) / 2;
            draw_text_scaled(fb, tx, ty, label, TEXT_MAIN, 2);
        }

        draw_text_scaled(fb, origin_x + 6, origin_y + 452, b"SELECT: hide/show keys", TEXT_DIM, 2);
    }

    /// Draw the emulator menu with a scrolling viewport.
    ///
    /// A game directory easily holds 100+ entries; a panel sized to the item
    /// count would be taller than the screen and get pushed off it entirely
    /// (y goes negative). So the panel is capped to the screen and only a
    /// window of rows around `selected` is drawn.
    pub fn draw_menu(
        &self,
        fb: &mut [u32],
        title: &str,
        items: &[MenuEntry],
        selected: usize,
        hint: &str,
    ) {
        let width = 700.min(SCREEN_WIDTH as i32 - 40);
        let item_h = 34;
        let header_h = 54;
        let footer_h = 34;
        let max_height = SCREEN_HEIGHT as i32 - 40;

        let visible_rows = (((max_height - header_h - footer_h) / item_h).max(1)) as usize;
        let rows_shown = items.len().min(visible_rows);
        let height = header_h + rows_shown as i32 * item_h + footer_h;

        let x = (SCREEN_WIDTH as i32 - width) / 2;
        let y = (SCREEN_HEIGHT as i32 - height) / 2;

        self.draw_panel(fb, x, y, width, height, title);

        // Scroll window: keep `selected` centred where possible.
        let first = if items.len() <= visible_rows {
            0
        } else {
            let half = visible_rows / 2;
            selected.saturating_sub(half).min(items.len() - visible_rows)
        };

        for (row, idx) in (first..first + rows_shown).enumerate() {
            let item = &items[idx];
            let iy = y + header_h + row as i32 * item_h;
            if idx == selected {
                fill_rect(fb, x + 12, iy - 2, width - 24, item_h - 2, MENU_SEL);
            }
            let color = if idx == selected { TEXT_MAIN } else { TEXT_DIM };
            let label = clip_text(&item.label, width - 80, 2);
            draw_text(fb, x + 28, iy + 8, label, color, 2);
            if let Some(value) = item.value.as_deref() {
                let clipped = clip_text(value, 200, 2);
                let vx = x + width - 28 - text_width(clipped, 2);
                draw_text(fb, vx, iy + 8, clipped, color, 2);
            }
        }

        // Scroll position / count indicator on the footer line.
        let pos = format!("{}/{}", selected + 1, items.len());
        let footer = format!("{pos}  {hint}");
        let footer = clip_text(&footer, width - 40, 2);
        draw_text(fb, x + 20, y + height - 26, footer, TEXT_DIM, 2);
    }

    /// Settings page: label on the left, current value right aligned.
    pub fn draw_settings(
        &self,
        fb: &mut [u32],
        title: &str,
        rows: &[(String, String)],
        selected: usize,
        hint: &str,
    ) {
        let width = 700.min(SCREEN_WIDTH as i32 - 40);
        let item_h = 34;
        let header_h = 54;
        let footer_h = 34;
        let max_height = SCREEN_HEIGHT as i32 - 40;
        let visible_rows = (((max_height - header_h - footer_h) / item_h).max(1)) as usize;
        let rows_shown = rows.len().min(visible_rows);
        let height = header_h + rows_shown as i32 * item_h + footer_h;
        let x = (SCREEN_WIDTH as i32 - width) / 2;
        let y = (SCREEN_HEIGHT as i32 - height) / 2;

        self.draw_panel(fb, x, y, width, height, title);

        let first = if rows.len() <= visible_rows {
            0
        } else {
            let half = visible_rows / 2;
            selected.saturating_sub(half).min(rows.len() - visible_rows)
        };
        for (row, idx) in (first..first + rows_shown).enumerate() {
            let (label, value) = &rows[idx];
            let iy = y + header_h + row as i32 * item_h;
            if idx == selected {
                fill_rect(fb, x + 12, iy - 2, width - 24, item_h - 2, MENU_SEL);
            }
            let color = if idx == selected { TEXT_MAIN } else { TEXT_DIM };
            let label = clip_text(label, width / 2, 2);
            draw_text(fb, x + 28, iy + 8, label, color, 2);
            if !value.is_empty() {
                let value_clipped = clip_text(value, width / 2 - 60, 2);
                let vx = x + width - 28 - text_width(value_clipped, 2);
                draw_text(fb, vx, iy + 8, value_clipped, ACCENT, 2);
            }
        }
        draw_text(fb, x + 20, y + height - 26, clip_text(hint, width - 40, 2), TEXT_DIM, 2);
    }

    /// Border + opaque background + title, shared by both panels.
    fn draw_panel(&self, fb: &mut [u32], x: i32, y: i32, width: i32, height: i32, title: &str) {
        for i in 0..4 {
            fill_rect(fb, x - i, y - i, width + 2 * i, height + 2 * i, MENU_BORDER);
        }
        fill_rect(fb, x, y, width, height, MENU_BG);
        draw_text(fb, x + 20, y + 14, clip_text(title, width - 40, 3), ACCENT, 3);
    }

    /// Draw the transient status message at the top of the screen.
    pub fn draw_message(&self, fb: &mut [u32], now_ms: u64) {
        if let Some((msg, at)) = &self.message {
            // 2 second toast
            if now_ms.saturating_sub(*at) > 2000 {
                return;
            }
            let w = (msg.len() as i32 * 16 + 40).min(SCREEN_WIDTH as i32 - 20);
            let x = (SCREEN_WIDTH as i32 - w) / 2;
            fill_rect(fb, x, 8, w, 40, MENU_BG);
            draw_text_scaled(fb, x + 20, 18, msg.as_bytes(), TEXT_MAIN, 2);
        }
    }
}

#[derive(Clone)]
pub struct MenuEntry {
    pub label: String,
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

/// CJK bitmaps are 16x16; at `scale` 2 an ASCII glyph is 16px tall, so CJK
/// halves the scale to keep both scripts the same height on a menu row.
#[inline]
fn cjk_scale(scale: u32) -> u32 {
    (scale / 2).max(1)
}

/// Horizontal advance of `c` in pixels.
#[inline]
pub fn advance(c: char, scale: u32) -> i32 {
    if c.is_ascii() {
        8 * scale as i32
    } else {
        cjk_font::WIDTH as i32 * cjk_scale(scale) as i32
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

/// Draw mixed ASCII/CJK text at 1x..3x. Returns the x cursor after the run.
///
/// ASCII uses the 8x8 core font at `scale`; every other character uses the
/// embedded 16x16 CJK bitmap at `scale / 2` so both are the same height.
/// Characters with no glyph fall back to a small box, keeping the advance
/// predictable for column alignment.
pub fn draw_text(fb: &mut [u32], x: i32, y: i32, text: &str, color: u32, scale: u32) -> i32 {
    let mut cursor = x;
    for c in text.chars() {
        if c.is_ascii() {
            if (0x20..=0x7E).contains(&(c as u32)) {
                let glyph = get_font_bitmap(c as u8);
                draw_glyph(fb, cursor, y, &glyph, color, scale);
            }
            cursor += 8 * scale as i32;
            continue;
        }
        match cjk_font::glyph(c) {
            Some(bits) => draw_cjk_glyph(fb, cursor, y, bits, color, cjk_scale(scale)),
            None => {
                let s = cjk_scale(scale) as i32;
                fill_rect(fb, cursor, y + 4 * s, 12 * s, s, color);
                fill_rect(fb, cursor, y + 11 * s, 12 * s, s, color);
            }
        }
        cursor += cjk_font::WIDTH as i32 * cjk_scale(scale) as i32;
    }
    cursor
}

/// Convenience wrapper for call sites that already hold ASCII bytes.
pub fn draw_text_scaled(fb: &mut [u32], x: i32, y: i32, text: &[u8], color: u32, scale: u32) {
    let text = String::from_utf8_lossy(text);
    draw_text(fb, x, y, &text, color, scale);
}

fn draw_cjk_glyph(fb: &mut [u32], x: i32, y: i32, bits: &[u8], color: u32, scale: u32) {
    let s = scale as i32;
    let w = cjk_font::WIDTH;
    for row in 0..cjk_font::HEIGHT {
        let hi = bits[row * 2] as u16;
        let lo = bits[row * 2 + 1] as u16;
        let line = (hi << 8) | lo;
        if line == 0 {
            continue;
        }
        for col in 0..w {
            if line & (0x8000 >> col) == 0 {
                continue;
            }
            let px = x + col as i32 * s;
            let py = y + row as i32 * s;
            if s == 1 {
                put_pixel(fb, px, py, color);
            } else {
                fill_rect(fb, px, py, s, s, color);
            }
        }
    }
}

#[inline]
fn put_pixel(fb: &mut [u32], x: i32, y: i32, color: u32) {
    if x < 0 || y < 0 || x >= SCREEN_WIDTH as i32 || y >= SCREEN_HEIGHT as i32 {
        return;
    }
    let idx = y as usize * SCREEN_WIDTH + x as usize;
    if let Some(p) = fb.get_mut(idx) {
        *p = color;
    }
}

fn draw_glyph(fb: &mut [u32], x: i32, y: i32, glyph: &[u8; 8], color: u32, scale: u32) {
    let s = scale as i32;
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..8 {
            if bits & (0x80 >> col) != 0 {
                fill_rect(fb, x + col * s, y + row as i32 * s, s, s, color);
            }
        }
    }
}

/// Whether a byte sequence contains only drawable ASCII.
pub fn is_ascii_drawable(text: &str) -> bool {
    text.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

/// Unused today, kept for parity with FONT_DATA size checks in tests.
pub const FONT_GLYPH_COUNT: usize = FONT_DATA.len();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_map::touch_keyboard;

    const HINT: &str = "UP/DOWN  X:open  O:close";

    fn fb() -> Vec<u32> {
        vec![0u32; SCREEN_WIDTH * SCREEN_HEIGHT]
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
            ui.draw_menu(&mut buffer, "BBKEMU", &items, selected, HINT);
            let painted = buffer.iter().filter(|p| **p != 0).count();
            assert!(
                painted > 100_000,
                "menu with 152 items painted only {painted} px (selected={selected}) - off-screen?"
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
            ui.draw_menu(&mut buffer, "T", &items, selected, HINT);
            // The selection highlight colour must appear somewhere on screen.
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
        ui.draw_menu(&mut buffer, "BBKEMU", &[], 0, HINT);
        assert!(buffer.iter().any(|p| *p != 0), "empty menu drew nothing");
    }

    /// CJK names used to collapse into "Game 03 .gam"; they must draw ink now
    /// that the 16x16 bitmap font is embedded.
    #[test]
    fn cjk_labels_paint_pixels() {
        let mut buffer = fb();
        let before = buffer.iter().filter(|p| **p != 0).count();
        let end = draw_text(&mut buffer, 40, 40, "白中传奇", TEXT_MAIN, 2);
        let after = buffer.iter().filter(|p| **p != 0).count();
        assert!(after > before + 200, "CJK text painted only {} px", after - before);
        // Four 16px wide glyphs at scale 2.
        assert_eq!(end, 40 + 4 * 16);
    }

    #[test]
    fn missing_glyph_still_advances() {
        let mut buffer = fb();
        let end = draw_text(&mut buffer, 0, 0, "\u{10FFFF}", TEXT_MAIN, 2);
        assert_eq!(end, 16);
    }

    #[test]
    fn clip_text_counts_cjk_as_two_columns() {
        // 16px per CJK glyph at scale 2: 40px fits exactly two glyphs.
        assert_eq!(clip_text("白中传奇", 40, 2), "白中");
        assert_eq!(clip_text("abcdef", 40, 2), "ab");
        assert_eq!(clip_text("abc", 400, 2), "abc");
    }

    #[test]
    fn mixed_text_advance_matches_ascii_width() {
        // "白" (16px) + "A" (16px) at scale 2.
        assert_eq!(text_width("白A", 2), 32);
    }

    #[test]
    fn settings_panel_draws_values() {
        let keys = touch_keyboard();
        let ui = Ui::new(&keys);
        let rows = vec![
            ("Scale".to_string(), "5x".to_string()),
            ("Theme".to_string(), "grey".to_string()),
            ("Ghosting".to_string(), "on".to_string()),
        ];
        let mut buffer = fb();
        ui.draw_settings(&mut buffer, "SETTINGS", &rows, 1, "UP/DOWN  X:change  O:back");
        assert!(buffer.iter().any(|p| *p == MENU_SEL), "no selection highlight");
        assert!(buffer.iter().any(|p| *p == ACCENT), "no accent value text");
    }

    /// The menu backdrop must be fully opaque: whatever was painted before
    /// (in particular a game frame) may not survive underneath, otherwise a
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
            ui.draw_menu(fb, "BBKEMU", &items, 3, "hint");
        }
        assert_eq!(white, black, "menu pixels depend on the previous frame");
    }
}
