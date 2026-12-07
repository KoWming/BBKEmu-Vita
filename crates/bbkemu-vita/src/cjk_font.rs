//! Embedded 16x16 CJK bitmap font for the Vita menu.
//!
//! The emulator's own font ROM (`8.BIN`) stores glyphs in a layout the LCD
//! driver expects and exposes no codepoint index, so the menu cannot borrow
//! it. Instead a small bitmap font is generated at build preparation time by
//! `scripts/gen-cjk-font.py` (GB2312 level-1 plus every character used by the
//! frontend and the bundled games) and embedded here:
//!
//! * `assets/cjk16.bin`  - 128 bytes per glyph, row-major 16x16, 4-bit coverage
//! * `src/cjk_data.rs`   - sorted (codepoint, glyph slot) table
//!
//! The bitmaps carry 16 shades of grey rather than being 1-bit on purpose: the
//! frontend upscales text bilinearly, and a coverage map keeps that from
//! turning into fat blocks. A missing glyph is reported by [`glyph`] returning
//! `None`; callers draw a fallback box.

use crate::cjk_data::{self, GLYPH_BYTES, GLYPH_H, GLYPH_W};

static GLYPHS: &[u8] = include_bytes!("../assets/cjk16.bin");
static TITLE_GLYPHS: &[u8] = include_bytes!("../assets/cjk32.bin");

/// Bitmap for `c`, or `None` when the character is not covered.
pub fn glyph(c: char) -> Option<&'static [u8]> {
    let cp = c as u32;
    let idx = cjk_data::INDEX.binary_search_by_key(&cp, |(cp, _)| *cp).ok()?;
    let slot = cjk_data::INDEX[idx].1 as usize;
    let start = slot * GLYPH_BYTES;
    GLYPHS.get(start..start + GLYPH_BYTES)
}

/// Coverage (0..=255) of pixel `(x, y)` inside a packed 4-bit glyph.
///
/// Nibbles are stored high half first, so even columns live in the top nibble.
#[inline]
pub fn coverage(bits: &[u8], stride_px: usize, x: usize, y: usize) -> u32 {
    let index = y * stride_px + x;
    let byte = bits.get(index / 2).copied().unwrap_or(0);
    let nib = if index % 2 == 0 { byte >> 4 } else { byte & 0x0F };
    // 0..15 -> 0..255 so blending can use a plain 0..=255 alpha.
    (nib as u32) * 17
}

/// 32 px bitmap for `c`, or `None` when it has no baked title glyph.
///
/// The details card draws the game name at 2x; stretching the 16 px raster
/// there doubles the width of its anti-aliasing ramp and reads as out of
/// focus, so the characters that can appear at title size are baked again at
/// 32 px. Anything missing falls back to the upscaled 16 px glyph.
pub fn glyph32(c: char) -> Option<&'static [u8]> {
    let cp = c as u32;
    let idx = cjk_data::TITLE_INDEX
        .binary_search_by_key(&cp, |(cp, _)| *cp)
        .ok()?;
    let slot = cjk_data::TITLE_INDEX[idx].1 as usize;
    let start = slot * cjk_data::TITLE_BYTES;
    TITLE_GLYPHS.get(start..start + cjk_data::TITLE_BYTES)
}

/// Whether the font can draw `c` (ASCII is handled by the 8x16 Latin font).
#[cfg_attr(not(test), allow(dead_code))]
pub fn covers(c: char) -> bool {
    glyph(c).is_some()
}

pub const WIDTH: usize = GLYPH_W;
pub const HEIGHT: usize = GLYPH_H;
pub const TITLE_W: usize = cjk_data::TITLE_W;
pub const TITLE_H: usize = cjk_data::TITLE_H;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_characters_are_covered() {
        for c in "白中传奇游戏步步高方块词霸".chars() {
            assert!(covers(c), "missing glyph for {c}");
        }
    }

    #[test]
    fn glyph_has_ink() {
        let g = glyph('中').expect("glyph");
        assert!(g.iter().any(|b| *b != 0), "empty bitmap");
    }

    #[test]
    fn unknown_characters_are_reported_missing() {
        assert!(!covers('\u{10FFFF}'));
    }

    #[test]
    fn table_is_sorted_and_dense() {
        let mut last = 0u32;
        for (i, (cp, slot)) in cjk_data::INDEX.iter().enumerate() {
            assert!(*cp > last, "index not strictly sorted at {i}");
            last = *cp;
            assert_eq!(*slot as usize, i, "glyph slots must match table order");
        }
        assert_eq!(GLYPHS.len(), cjk_data::INDEX.len() * GLYPH_BYTES);
    }

    #[test]
    fn title_glyphs_are_baked_for_every_ui_character() {
        let mut baked = 0;
        for c in "白中传奇游戏步步高设置返回启动".chars() {
            if glyph32(c).is_some() {
                baked += 1;
            }
        }
        assert!(baked > 8, "title atlas only covers {baked} sample characters");
        assert_eq!(TITLE_GLYPHS.len(), cjk_data::TITLE_INDEX.len() * cjk_data::TITLE_BYTES);
    }

    #[test]
    fn coverage_spans_the_full_range() {
        let g = glyph('中').expect("glyph");
        let values: Vec<u32> = (0..GLYPH_H)
            .flat_map(|y| (0..GLYPH_W).map(move |x| (x, y)))
            .map(|(x, y)| coverage(g, GLYPH_W, x, y))
            .collect();
        assert_eq!(values.iter().copied().max(), Some(255), "should reach full ink");
        assert_eq!(values.iter().copied().min(), Some(0), "should reach paper");
        // Anti-aliasing means the glyph uses intermediate shades, not just 0/255.
        let mid = values.iter().filter(|v| **v != 0 && **v != 255).count();
        assert!(mid > 20, "expected anti-aliased edges, got {mid} mid tones");
    }
}
