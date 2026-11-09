//! Embedded 16x16 CJK bitmap font for the Vita menu.
//!
//! The emulator's own font ROM (`8.BIN`) stores glyphs in a layout the LCD
//! driver expects and exposes no codepoint index, so the menu cannot borrow
//! it. Instead a small bitmap font is generated at build preparation time by
//! `scripts/gen-cjk-font.py` (GB2312 level-1 plus every character used by the
//! bundled games) and embedded here:
//!
//! * `assets/cjk16.bin`  - 32 bytes per glyph, row-major, MSB first
//! * `src/cjk_data.rs`   - sorted (codepoint, glyph slot) table
//!
//! Sizes: 120 KB of bitmap data, ~55 KB of lookup table. A missing glyph is
//! reported by [`glyph`] returning `None`; callers draw a fallback box.

use crate::cjk_data::{self, GLYPH_BYTES, GLYPH_H, GLYPH_W};

static GLYPHS: &[u8] = include_bytes!("../assets/cjk16.bin");

/// Bitmap for `c`, or `None` when the character is not covered.
pub fn glyph(c: char) -> Option<&'static [u8]> {
    let cp = c as u32;
    let idx = cjk_data::INDEX.binary_search_by_key(&cp, |(cp, _)| *cp).ok()?;
    let slot = cjk_data::INDEX[idx].1 as usize;
    let start = slot * GLYPH_BYTES;
    GLYPHS.get(start..start + GLYPH_BYTES)
}

/// Whether the font can draw `c` (ASCII is handled by the 8x8 font instead).
pub fn covers(c: char) -> bool {
    glyph(c).is_some()
}

pub const WIDTH: usize = GLYPH_W;
pub const HEIGHT: usize = GLYPH_H;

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
}
