//! Embedded 8x16 half-width Latin font for the Vita menu.
//!
//! Printable ASCII used to come from the emulator's built-in 8x8 ROM font,
//! which was acceptable at 1x but lost all its shape once the menu drew it at
//! the 16 pixel CJK grid height: the 8x8 bitmap was simply stretched, so
//! filenames read as blobs. The generator now rasterises DejaVu Sans Mono at
//! 14 px into 8x16 cells sharing one baseline, giving the menu a normal
//! half-width Latin look next to the 16 px hanzi.
//!
//! * `assets/latin816.bin` - 64 bytes per glyph, row-major 8x16, 4-bit coverage
//! * slot index is simply `byte - 0x20` for 0x20..=0x7E

use crate::cjk_font::coverage;

static GLYPHS: &[u8] = include_bytes!("../assets/latin816.bin");
static TITLE_GLYPHS: &[u8] = include_bytes!("../assets/latin1632.bin");

const FIRST: u8 = 0x20;
const LAST: u8 = 0x7E;
const BYTES: usize = 64;
const TITLE_BYTES: usize = 16 * 32 / 2; // 4 bits per pixel

pub const WIDTH: usize = 8;
pub const HEIGHT: usize = 16;
pub const TITLE_W: usize = 16;
pub const TITLE_H: usize = 32;
/// Distance from the top of the cell to the baseline, shared with the hanzi.
#[allow(dead_code)]
pub const BASELINE: usize = 13;

/// Bitmap for ASCII `b`, or `None` outside 0x20..=0x7E.
pub fn glyph(b: u8) -> Option<&'static [u8]> {
    if !(FIRST..=LAST).contains(&b) {
        return None;
    }
    let slot = (b - FIRST) as usize;
    GLYPHS.get(slot * BYTES..slot * BYTES + BYTES)
}

/// 32 px bitmap for ASCII `b`, used by the 2x details-card title.
pub fn glyph32(b: u8) -> Option<&'static [u8]> {
    if !(FIRST..=LAST).contains(&b) {
        return None;
    }
    let slot = (b - FIRST) as usize;
    TITLE_GLYPHS.get(slot * TITLE_BYTES..slot * TITLE_BYTES + TITLE_BYTES)
}

/// Coverage (0..=255) of pixel `(x, y)` inside a body glyph.
#[allow(dead_code)]
#[inline]
pub fn cov(bits: &[u8], x: usize, y: usize) -> u32 {
    coverage(bits, WIDTH, x, y)
}

/// Coverage (0..=255) of pixel `(x, y)` inside a title glyph.
#[allow(dead_code)]
#[inline]
pub fn cov32(bits: &[u8], x: usize, y: usize) -> u32 {
    coverage(bits, TITLE_W, x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_ascii_is_covered_end_to_end() {
        assert!(glyph(0x1F).is_none());
        assert!(glyph(0x7F).is_none());
        for b in FIRST..=LAST {
            assert!(glyph(b).is_some(), "missing glyph for 0x{b:02X}");
        }
        assert_eq!(GLYPHS.len(), (LAST - FIRST + 1) as usize * BYTES);
        for b in FIRST..=LAST {
            assert!(glyph32(b).is_some(), "missing title glyph for 0x{b:02X}");
        }
        assert_eq!(
            TITLE_GLYPHS.len(),
            (LAST - FIRST + 1) as usize * TITLE_BYTES
        );
    }

    #[test]
    fn letters_have_ink_and_space_does_not() {
        for b in [b'A', b'a', b'0', b'.', b',', b':', b'/'] {
            let g = glyph(b).expect("glyph");
            assert!(g.iter().any(|v| *v != 0), "empty bitmap for {}", b as char);
        }
        let space = glyph(b' ').expect("glyph");
        assert!(space.iter().all(|v| *v == 0), "space should be blank");
    }

    #[test]
    fn glyphs_sit_on_the_shared_baseline() {
        // Descenders must reach below BASELINE, capitals must not.
        let bottom = |b: u8| {
            let g = glyph(b).expect("glyph");
            (0..HEIGHT)
                .rev()
                .find(|y| (0..WIDTH).any(|x| cov(g, x, *y) > 96))
                .unwrap_or(0)
        };
        assert!(bottom(b'g') > BASELINE, "g should descend");
        assert!(bottom(b'A') <= BASELINE, "A should stay above the baseline");
    }
}
