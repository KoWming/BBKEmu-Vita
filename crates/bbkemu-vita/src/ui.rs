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
const MENU_BG: u32 = rgba(28, 30, 34, 242);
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

    /// Draw the emulator menu.
    pub fn draw_menu(&self, fb: &mut [u32], title: &str, items: &[MenuEntry], selected: usize) {
        let width = 640;
        let item_h = 40;
        let height = 70 + items.len() as i32 * item_h + 20;
        let x = (SCREEN_WIDTH as i32 - width) / 2;
        let y = (SCREEN_HEIGHT as i32 - height) / 2;

        // Border + background
        for i in 0..4 {
            fill_rect(fb, x - i, y - i, width + 2 * i, height + 2 * i, MENU_BORDER);
        }
        fill_rect(fb, x, y, width, height, MENU_BG);

        draw_text_scaled(fb, x + 20, y + 16, title.as_bytes(), ACCENT, 3);

        for (idx, item) in items.iter().enumerate() {
            let iy = y + 70 + idx as i32 * item_h;
            if idx == selected {
                fill_rect(fb, x + 12, iy - 4, width - 24, item_h - 4, MENU_SEL);
            }
            let color = if idx == selected { TEXT_MAIN } else { TEXT_DIM };
            draw_text_scaled(fb, x + 28, iy + 6, item.label.as_bytes(), color, 2);
            if let Some(value) = &item.value {
                let vw = value.len() as i32 * 16;
                draw_text_scaled(fb, x + width - vw - 40, iy + 6, value.as_bytes(), ACCENT, 2);
            }
        }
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
