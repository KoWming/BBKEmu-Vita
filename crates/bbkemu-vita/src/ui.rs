//! Software rasterized UI overlay drawn directly into the 960x544 ABGR
//! framebuffer: touch keyboard, on-screen messages, emulator menu.
//!
//! Uses the built-in 8x8 ASCII font from bbkemu-core::font_data; no
//! external font/text libraries are required.

use bbkemu_core::font_data::{get_font_bitmap, FONT_DATA};
use bbkemu_core::input::BbkKey;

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
pub const MENU_BG: u32 = rgba(28, 30, 34, 242);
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
    pub fn draw_menu(&self, fb: &mut [u32], title: &str, items: &[MenuEntry], selected: usize) {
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

        // Border + background
        for i in 0..4 {
            fill_rect(fb, x - i, y - i, width + 2 * i, height + 2 * i, MENU_BORDER);
        }
        fill_rect(fb, x, y, width, height, MENU_BG);

        draw_text_scaled(fb, x + 20, y + 14, title.as_bytes(), ACCENT, 3);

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
            // Clip labels to the panel width (8px glyph * scale 2 = 16px/char).
            let max_chars = ((width - 80) / 16).max(1) as usize;
            let label: String = item.label.chars().take(max_chars).collect();
            draw_text_scaled(fb, x + 28, iy + 6, label.as_bytes(), color, 2);
        }

        // Scroll position / count indicator on the footer line.
        // Keep the hint inside the panel: 8px glyphs at scale 2 = 16px/char,
        // so cap the text length to the usable width.
        let hint = "UP/DOWN  X:open  O:close";
        let pos = format!("{}/{}", selected + 1, items.len());
        let max_chars = ((width - 60) / 16).max(8) as usize;
        let footer = format!("{pos}  {hint}");
        let footer: String = footer.chars().take(max_chars).collect();
        draw_text_scaled(fb, x + 20, y + height - 26, footer.as_bytes(), TEXT_DIM, 2);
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

/// Draw 8x8 glyphs (FONT_DATA covers ASCII 0x20..=0x7E) at 1x or 2x/3x.
pub fn draw_text_scaled(fb: &mut [u32], x: i32, y: i32, text: &[u8], color: u32, scale: u32) {
    let mut cursor = x;
    for &ch in text {
        if !(0x20..=0x7E).contains(&ch) {
            // Non-ASCII (e.g. CJK filenames) has no glyph in the 8x8 font:
            // draw a small placeholder box so the column count stays true.
            let s = scale as i32;
            fill_rect(fb, cursor, y + 2 * s, 6 * s, s, color);
            fill_rect(fb, cursor, y + 5 * s, 6 * s, s, color);
            cursor += 8 * s;
            continue;
        }
        let glyph = get_font_bitmap(ch);
        draw_glyph(fb, cursor, y, &glyph, color, scale);
        cursor += 8 * scale as i32;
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
            ui.draw_menu(&mut buffer, "BBKEMU", &items, selected);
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
            ui.draw_menu(&mut buffer, "T", &items, selected);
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
        ui.draw_menu(&mut buffer, "BBKEMU", &[], 0);
        assert!(buffer.iter().any(|p| *p != 0), "empty menu drew nothing");
    }
}
