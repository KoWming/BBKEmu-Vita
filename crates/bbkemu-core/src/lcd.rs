//! LCD display emulation (159x96 monochrome)

pub const LCD_WIDTH: usize = 159;
pub const LCD_HEIGHT: usize = 96;
pub const FRAMEBUFFER_SIZE: usize = LCD_WIDTH * LCD_HEIGHT;

/// LCD display orientation
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LcdOrientation {
    /// Normal portrait orientation (159x96)
    Portrait,
    /// Swapped landscape orientation (96x159)
    Landscape,
}

impl LcdOrientation {
    /// Get the display width for this orientation
    pub fn width(&self) -> usize {
        match self {
            Self::Portrait => LCD_WIDTH,
            Self::Landscape => LCD_HEIGHT,
        }
    }

    /// Get the display height for this orientation
    pub fn height(&self) -> usize {
        match self {
            Self::Portrait => LCD_HEIGHT,
            Self::Landscape => LCD_WIDTH,
        }
    }
}

/// LCD color theme
#[derive(Clone, Copy)]
pub struct LcdTheme {
    /// Background color (RGB565)
    pub bg: u16,
    /// Foreground color (RGB565)
    pub fg: u16,
    /// Ghosting effect intensity (0 = off, higher = more ghosting)
    pub ghosting: u8,
}

impl LcdTheme {
    // The palettes are sampled off photographs of real BBK panels: a
    // desaturated sage green background with near-black ink, not the pale
    // grey/白 that a plain monochrome mapping produces.
    pub const GREY: Self = Self {
        // (120, 140, 104) on (13, 16, 12)
        bg: 0x7C6D,
        fg: 0x0881,
        ghosting: 20,
    };
    pub const GREEN: Self = Self {
        // (150, 168, 110) on (24, 32, 16)
        bg: 0x954D,
        fg: 0x1902,
        ghosting: 20,
    };
    pub const BLUE: Self = Self {
        // (110, 126, 152) on (16, 18, 26)
        bg: 0x6BF3,
        fg: 0x1083,
        ghosting: 20,
    };
    pub const YELLOW: Self = Self {
        // (196, 186, 120) on (36, 30, 14)
        bg: 0xC5CF,
        fg: 0x20E1,
        ghosting: 20,
    };

    /// Generate a random LCD color theme with sufficient contrast.
    ///
    /// Ensures each RGB channel of the background is at least 18 units
    /// brighter than the foreground, matching the hardware LCD behavior.
    pub fn random() -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();

        // Simple LCG seeded from system time
        let mut state = seed as u64;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((state >> 33) & 0xFFFF) as u16
        };

        loop {
            let bg = next();
            let fg = next();
            let bg_r = ((bg >> 11) & 0x1F) as i16;
            let bg_g = ((bg >> 6) & 0x1F) as i16;
            let bg_b = (bg & 0x1F) as i16;
            let fg_r = ((fg >> 11) & 0x1F) as i16;
            let fg_g = ((fg >> 6) & 0x1F) as i16;
            let fg_b = (fg & 0x1F) as i16;
            if bg_r >= fg_r + 18 && bg_g >= fg_g + 18 && bg_b >= fg_b + 18 {
                return Self {
                    bg,
                    fg,
                    ghosting: 20,
                };
            }
        }
    }
}

/// Resolution of the ghosting accumulator. The fade is tracked with 512
/// steps instead of one step per frame, so the residual image can advance by
/// fractions of a step every frame and still land on a clean endpoint. With
/// only ~20 steps (the old `i8` model) each frame of the fade jumped more than
/// one 5-bit colour level, which reads as a coarse staircase rather than a
/// smooth decay.
const GHOST_STEPS: u16 = 512;
const GHOST_LUT_LEN: usize = GHOST_STEPS as usize + 1;

/// Perceived brightness of a ghosting pixel, in 0..=255.
///
/// The LCD cell responds asymmetrically: turning on is fast (charge driven),
/// turning off is a slow discharge. `RISE` therefore eases out (bright
/// immediately, then settles) and `FALL` eases in (drops quickly, then leaves
/// a long faint tail), which is what the panel actually looks like.
const fn build_rise_lut() -> [u8; GHOST_LUT_LEN] {
    let mut lut = [0u8; GHOST_LUT_LEN];
    let mut i = 0usize;
    while i < GHOST_LUT_LEN {
        let f = (i as u32 * 255) / GHOST_STEPS as u32;
        let inv = 255 - f;
        lut[i] = (255 - (inv * inv) / 255) as u8;
        i += 1;
    }
    lut
}

const fn build_fall_lut() -> [u8; GHOST_LUT_LEN] {
    let mut lut = [0u8; GHOST_LUT_LEN];
    let mut i = 0usize;
    while i < GHOST_LUT_LEN {
        let f = (i as u32 * 255) / GHOST_STEPS as u32;
        lut[i] = ((f * f) / 255) as u8;
        i += 1;
    }
    lut
}

static GHOST_RISE: [u8; GHOST_LUT_LEN] = build_rise_lut();

/// Frames a freshly lit dot needs to reach full ink at 60 Hz.
///
/// The discharge tail is what the eye reads as ghosting, so it gets the whole
/// configured span; the charge is quick (a couple of frames) - otherwise new
/// content would fade in through a haze and the picture would never look
/// crisp.
const GHOST_RISE_FRAMES: u64 = 2;
static GHOST_FALL: [u8; GHOST_LUT_LEN] = build_fall_lut();

/// Expand a 5- or 6-bit colour channel to 8 bits (bit replication).
#[inline(always)]
const fn expand5(v: u16) -> u32 {
    let c = (v & 0x1F) as u32;
    (c << 3) | (c >> 2)
}

#[inline(always)]
const fn expand6(v: u16) -> u32 {
    let c = (v & 0x3F) as u32;
    (c << 2) | (c >> 4)
}

/// x / 255 for x <= 65535 without a division.
#[inline(always)]
const fn div255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

/// Allocate a fixed-size array directly on the heap without placing a copy on
/// the caller's stack (keeps `Lcd::new` and `Emulator::new` off giant stack
/// frames on PSVita).
#[inline]
fn boxed_array<T: Copy, const N: usize>(val: T) -> Box<[T; N]> {
    let boxed: Box<[T]> = vec![val; N].into_boxed_slice();
    debug_assert_eq!(boxed.len(), N);
    // SAFETY: `boxed` was constructed with length `N`, so its allocation layout
    // matches `[T; N]`.
    unsafe { Box::from_raw(Box::into_raw(boxed) as *mut [T; N]) }
}

/// LCD framebuffer
pub struct Lcd {
    /// Pixel buffer (true = foreground, false = background)
    pixels: Box<[bool; FRAMEBUFFER_SIZE]>,
    /// Ghosting effect accumulator, 0..=GHOST_STEPS
    ghost: Box<[u16; FRAMEBUFFER_SIZE]>,
    /// Cached RGB565 LUTs for `(bg, fg)`, eliminating per-pixel 3-channel
    /// blending in `render_with_ghosting`.
    lut_colors: Option<(u16, u16)>,
    rise_lut: Box<[u16; GHOST_LUT_LEN]>,
    fall_lut: Box<[u16; GHOST_LUT_LEN]>,
    /// True once every pixel's ghost accumulator has reached its endpoint
    /// (`0` for off, `GHOST_STEPS` for on).
    settled: bool,
    /// Time covered by the last rendered frame, used to advance the fade so
    /// its duration in milliseconds is frame-rate independent.
    frame_dt_us: u32,
    /// Cursor X position
    cursor_x: u8,
    /// Cursor Y position
    cursor_y: u8,
    /// Whether the display has been updated since last render
    dirty: bool,
}

impl Default for Lcd {
    fn default() -> Self {
        Self::new()
    }
}

impl Lcd {
    pub fn new() -> Self {
        Self {
            pixels: boxed_array(false),
            ghost: boxed_array(0),
            lut_colors: None,
            rise_lut: boxed_array(0),
            fall_lut: boxed_array(0),
            settled: false,
            frame_dt_us: 16_667,
            cursor_x: 0,
            cursor_y: 0,
            dirty: true,
        }
    }

    fn ensure_lut(&mut self, bg: u16, fg: u16) {
        if self.lut_colors == Some((bg, fg)) {
            return;
        }
        let bg_r = expand5(bg >> 11);
        let bg_g = expand6(bg >> 5);
        let bg_b = expand5(bg);
        let fg_r = expand5(fg >> 11);
        let fg_g = expand6(fg >> 5);
        let fg_b = expand5(fg);

        for i in 0..GHOST_LUT_LEN {
            let ra = GHOST_RISE[i] as u32;
            let rinv = 255 - ra;
            let rr = div255(bg_r * rinv + fg_r * ra);
            let rg = div255(bg_g * rinv + fg_g * ra);
            let rb = div255(bg_b * rinv + fg_b * ra);
            self.rise_lut[i] =
                (((rr as u16) >> 3) << 11) | (((rg as u16) >> 2) << 5) | ((rb as u16) >> 3);

            let fa = GHOST_FALL[i] as u32;
            let finv = 255 - fa;
            let fr = div255(bg_r * finv + fg_r * fa);
            let fg8 = div255(bg_g * finv + fg_g * fa);
            let fb = div255(bg_b * finv + fg_b * fa);
            self.fall_lut[i] =
                (((fr as u16) >> 3) << 11) | (((fg8 as u16) >> 2) << 5) | ((fb as u16) >> 3);
        }
        self.lut_colors = Some((bg, fg));
    }

    /// True when the last ghosting pass had no pixel still fading.
    #[inline]
    pub fn is_settled(&self) -> bool {
        self.settled
    }

    /// Mark the ghosting accumulator as needing another pass (e.g. LCD RAM changed).
    #[inline]
    pub fn mark_unsettled(&mut self) {
        self.settled = false;
    }

    /// Clear the entire display
    pub fn clear(&mut self) {
        self.pixels.fill(false);
        self.dirty = true;
        self.settled = false;
    }

    /// Set a single pixel
    pub fn set_pixel(&mut self, x: u8, y: u8, color: bool) {
        if (x as usize) < LCD_WIDTH && (y as usize) < LCD_HEIGHT {
            self.pixels[y as usize * LCD_WIDTH + x as usize] = color;
            self.dirty = true;
            self.settled = false;
        }
    }

    /// Get a single pixel
    pub fn get_pixel(&self, x: u8, y: u8) -> bool {
        if (x as usize) < LCD_WIDTH && (y as usize) < LCD_HEIGHT {
            self.pixels[y as usize * LCD_WIDTH + x as usize]
        } else {
            false
        }
    }

    /// Set cursor position
    pub fn set_cursor(&mut self, x: u8, y: u8) {
        self.cursor_x = x;
        self.cursor_y = y;
    }

    /// Get cursor X position
    pub fn cursor_x(&self) -> u8 {
        self.cursor_x
    }

    /// Get cursor Y position
    pub fn cursor_y(&self) -> u8 {
        self.cursor_y
    }

    /// Draw a character at cursor position and advance cursor
    pub fn draw_char(&mut self, ch: u8, font: &FontData) {
        if let Some(glyph) = font.get_glyph(ch) {
            for row in 0..font.height {
                for col in 0..font.width {
                    if glyph.get_pixel(col, row) {
                        self.set_pixel(self.cursor_x + col, self.cursor_y + row, true);
                    }
                }
            }
            self.cursor_x = self.cursor_x.saturating_add(font.width);
        }
    }

    /// Draw a string at cursor position
    pub fn draw_string(&mut self, s: &[u8], font: &FontData) {
        for &ch in s {
            self.draw_char(ch, font);
        }
    }

    /// Fill a rectangle
    pub fn fill_rect(&mut self, x: u8, y: u8, w: u8, h: u8, color: bool) {
        for dy in 0..h {
            for dx in 0..w {
                self.set_pixel(x + dx, y + dy, color);
            }
        }
    }

    /// Scroll the display up by N lines
    pub fn scroll_up(&mut self, lines: u8) {
        let offset = lines as usize * LCD_WIDTH;
        if offset < FRAMEBUFFER_SIZE {
            self.pixels.copy_within(offset.., 0);
            self.pixels[FRAMEBUFFER_SIZE - offset..].fill(false);
        }
        self.dirty = true;
        self.settled = false;
    }

    /// Render to RGB565 buffer for frontend display
    pub fn render(&self, buf: &mut [u16], theme: &LcdTheme) {
        for (i, pixel) in buf.iter_mut().enumerate().take(FRAMEBUFFER_SIZE) {
            let color = if self.pixels[i] { theme.fg } else { theme.bg };
            *pixel = color;
        }
    }

    /// Render to RGB565 buffer with specified orientation
    pub fn render_with_orientation(
        &self,
        buf: &mut [u16],
        theme: &LcdTheme,
        orientation: LcdOrientation,
    ) {
        match orientation {
            LcdOrientation::Portrait => self.render(buf, theme),
            LcdOrientation::Landscape => {
                // Rotate 90 degrees clockwise: pixel[x][y] -> pixel[y][LCD_WIDTH-1-x]
                for y in 0..LCD_HEIGHT {
                    for x in 0..LCD_WIDTH {
                        let src_idx = y * LCD_WIDTH + x;
                        let dst_idx = x * LCD_HEIGHT + (LCD_HEIGHT - 1 - y);
                        buf[dst_idx] = if self.pixels[src_idx] {
                            theme.fg
                        } else {
                            theme.bg
                        };
                    }
                }
            }
        }
    }

    /// Tell the LCD how much wall-clock time the next rendered frame covers,
    /// so the ghosting fade keeps a constant duration in milliseconds no
    /// matter whether the frontend runs at 30, 60 or 120 Hz.
    pub fn set_frame_dt_us(&mut self, dt_us: u32) {
        self.frame_dt_us = dt_us.clamp(1_000, 200_000);
    }

    /// Advance the ghosting accumulator for one frame and blend the result
    /// into an RGB565 buffer.
    ///
    /// `theme.ghosting` is the fade length in 60 Hz frames (0 disables the
    /// effect). Blending happens in 8-bit linear space and is quantised once
    /// at the end, so the ramp between the two panel colours keeps every
    /// intermediate level instead of stepping through the 5-bit targets.
    pub fn render_with_ghosting(
        &mut self,
        buf: &mut [u16],
        pixels: &[bool; FRAMEBUFFER_SIZE],
        theme: &LcdTheme,
    ) {
        self.ensure_lut(theme.bg, theme.fg);

        let fall_span_us = theme.ghosting.max(1) as u64 * 16_667;
        // Both advances are derived from the measured frame period, so a fade
        // lasts the same number of milliseconds at 30, 60 or 120 Hz.
        let dt = self.frame_dt_us as u64;
        let rise = (dt * GHOST_STEPS as u64 / (GHOST_RISE_FRAMES * 16_667)).clamp(1, GHOST_STEPS as u64) as u16;
        let fall = (dt * GHOST_STEPS as u64 / fall_span_us).clamp(1, 64) as u16;

        let rise_lut = &*self.rise_lut;
        let fall_lut = &*self.fall_lut;
        let mut any_moving = false;

        for ((pixel, g), &lit) in buf
            .iter_mut()
            .zip(self.ghost.iter_mut())
            .zip(pixels.iter())
        {
            if lit {
                let next = if *g < GHOST_STEPS {
                    let v = (*g + rise).min(GHOST_STEPS);
                    *g = v;
                    if v < GHOST_STEPS {
                        any_moving = true;
                    }
                    v
                } else {
                    GHOST_STEPS
                };
                // SAFETY: `next <= GHOST_STEPS == GHOST_LUT_LEN - 1`.
                *pixel = unsafe { *rise_lut.get_unchecked(next as usize) };
            } else {
                let next = if *g > 0 {
                    let v = g.saturating_sub(fall);
                    *g = v;
                    if v > 0 {
                        any_moving = true;
                    }
                    v
                } else {
                    0
                };
                // SAFETY: `next <= GHOST_STEPS == GHOST_LUT_LEN - 1`.
                *pixel = unsafe { *fall_lut.get_unchecked(next as usize) };
            }
        }
        self.settled = !any_moving;
    }

    /// Get pixel buffer reference
    pub fn pixels(&self) -> &[bool; FRAMEBUFFER_SIZE] {
        &self.pixels
    }

    /// Check if display has been updated
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Clear dirty flag
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }
}

/// Bitmap font data
pub struct FontData {
    pub width: u8,
    pub height: u8,
    /// Glyph data, each glyph is width*height bits packed into bytes
    glyphs: Vec<u8>,
}

impl FontData {
    pub fn new(width: u8, height: u8) -> Self {
        Self {
            width,
            height,
            glyphs: vec![0; 256 * (width as usize * height as usize).div_ceil(8)],
        }
    }

    /// Get glyph bitmap for a character
    pub fn get_glyph(&self, ch: u8) -> Option<GlyphView<'_>> {
        let glyph_size = (self.width as usize * self.height as usize).div_ceil(8);
        let offset = ch as usize * glyph_size;
        if offset + glyph_size <= self.glyphs.len() {
            Some(GlyphView {
                data: &self.glyphs[offset..offset + glyph_size],
                width: self.width,
                height: self.height,
            })
        } else {
            None
        }
    }
}

/// View into a single glyph's bitmap data
pub struct GlyphView<'a> {
    data: &'a [u8],
    width: u8,
    height: u8,
}

impl<'a> GlyphView<'a> {
    /// Check if a pixel is set in the glyph
    pub fn get_pixel(&self, x: u8, y: u8) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let bit = y as usize * self.width as usize + x as usize;
        let byte = bit / 8;
        let bit = bit % 8;
        if byte < self.data.len() {
            (self.data[byte] >> (7 - bit)) & 1 != 0
        } else {
            false
        }
    }
}

#[cfg(test)]
mod ghosting_tests {
    use super::*;

    /// Both ramps must be monotonically brightening and cover the full range,
    /// otherwise a lit dot could settle below full ink (washed-out picture) or
    /// a dark dot could never fully clear.
    #[test]
    fn ramps_cover_the_full_range_monotonically() {
        for lut in [&GHOST_RISE, &GHOST_FALL] {
            assert_eq!(lut[0], 0, "ramp must start at the background");
            assert_eq!(lut[GHOST_LUT_LEN - 1], 255, "ramp must reach full ink");
            for w in lut.windows(2) {
                assert!(w[1] >= w[0], "ramp is not monotonic: {w:?}");
            }
        }
    }

    fn theme(frames: u8) -> LcdTheme {
        let mut theme = LcdTheme::GREY;
        theme.ghosting = frames;
        theme
    }

    fn channel565(rgb: u16, shift: u16, mask: u16) -> u32 {
        ((rgb >> shift) & mask) as u32
    }

    /// A dot held on must sit at full ink; the fog must not leak into content
    /// that never changes.
    #[test]
    fn steady_light_stays_at_full_ink() {
        let mut lcd = Lcd::new();
        let lit = [true; FRAMEBUFFER_SIZE];
        let th = theme(22);
        let mut buf = [0u16; FRAMEBUFFER_SIZE];
        for _ in 0..60 {
            lcd.render_with_ghosting(&mut buf, &lit, &th);
        }
        let fg = th.fg;
        let got = buf[0];
        // Within one 5-bit level of the theme ink.
        assert!(
            (channel565(got, 11, 0x1F) as i32 - channel565(fg, 11, 0x1F) as i32).abs() <= 1,
            "steady dot is not at full ink: {got:04x} vs {fg:04x}"
        );
    }

    /// Sum of the three channels, i.e. how the pixel reads to the eye. On a
    /// light panel with dark ink the value climbs back to the background
    /// level as the trail drains.
    fn lum(rgb: u16) -> i32 {
        (channel565(rgb, 11, 0x1F) + channel565(rgb, 5, 0x3F) + channel565(rgb, 0, 0x1F)) as i32
    }

    /// The whole point of the accumulator: the trail has to fade away through
    /// many small steps rather than a handful of jumps.
    #[test]
    fn trail_decays_smoothly_and_reaches_background() {
        let mut lcd = Lcd::new();
        let th = theme(22);
        let lit = [true; FRAMEBUFFER_SIZE];
        let dark = [false; FRAMEBUFFER_SIZE];
        let mut buf = [0u16; FRAMEBUFFER_SIZE];
        for _ in 0..60 {
            lcd.render_with_ghosting(&mut buf, &lit, &th);
        }
        let full_ink = lum(buf[0]);
        assert!(full_ink < 10, "lit dot is not at full ink: {full_ink}");

        let mut samples = Vec::new();
        for _ in 0..40 {
            lcd.render_with_ghosting(&mut buf, &dark, &th);
            samples.push(lum(buf[0]));
        }
        for w in samples.windows(2) {
            assert!(w[1] >= w[0], "trail darkened while fading out: {w:?}");
        }
        // 22 frames to cross ~106 luminance levels: a coarse ramp would jump a
        // quarter of the range at a time, a smooth one stays under a tenth.
        let worst = samples
            .windows(2)
            .map(|w| w[1] - w[0])
            .max()
            .unwrap_or(0);
        assert!(worst <= 12, "fade steps by {worst} levels per frame: {samples:?}");
        let distinct = {
            let mut seen = samples.clone();
            seen.sort_unstable();
            seen.dedup();
            seen.len()
        };
        assert!(distinct >= 10, "fade only produced {distinct} distinct levels: {samples:?}");
        assert_eq!(samples[samples.len() - 1], lum(th.bg), "trail never cleared");
        assert!(samples[0] > full_ink, "first faded frame was still at full ink");
    }

    /// Same fade duration at half the frame rate: the accumulator advance is
    /// scaled by the measured frame period, so 30 fps needs about half as many
    /// frames to clear.
    #[test]
    fn fade_duration_is_frame_rate_independent() {
        fn frames_to_clear(dt_us: u32) -> usize {
            let mut lcd = Lcd::new();
            lcd.set_frame_dt_us(dt_us);
            let th = theme(22);
            let lit = [true; FRAMEBUFFER_SIZE];
            let dark = [false; FRAMEBUFFER_SIZE];
            let mut buf = [0u16; FRAMEBUFFER_SIZE];
            for _ in 0..120 {
                lcd.render_with_ghosting(&mut buf, &lit, &th);
            }
            let bg = channel565(th.bg, 11, 0x1F);
            for frame in 1..120 {
                lcd.render_with_ghosting(&mut buf, &dark, &th);
                if channel565(buf[0], 11, 0x1F) == bg {
                    return frame;
                }
            }
            120
        }
        let at60 = frames_to_clear(16_667);
        let at30 = frames_to_clear(33_333);
        assert!(at30 * 2 <= at60 + 4, "30 fps cleared in {at30}, 60 fps in {at60}");
    }

    #[test]
    fn ghost_lut_matches_reference_blend_and_tracks_settled() {
        let mut lcd = Lcd::new();
        for th in [LcdTheme::GREY, LcdTheme::GREEN, LcdTheme::BLUE, LcdTheme::YELLOW] {
            lcd.ensure_lut(th.bg, th.fg);
            let bg_r = expand5(th.bg >> 11);
            let bg_g = expand6(th.bg >> 5);
            let bg_b = expand5(th.bg);
            let fg_r = expand5(th.fg >> 11);
            let fg_g = expand6(th.fg >> 5);
            let fg_b = expand5(th.fg);
            for i in 0..GHOST_LUT_LEN {
                for (alpha, got) in [(GHOST_RISE[i] as u32, lcd.rise_lut[i]), (GHOST_FALL[i] as u32, lcd.fall_lut[i])] {
                    let inv = 255 - alpha;
                    let r = div255(bg_r * inv + fg_r * alpha);
                    let g = div255(bg_g * inv + fg_g * alpha);
                    let b = div255(bg_b * inv + fg_b * alpha);
                    let expected = (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3);
                    assert_eq!(got, expected, "LUT mismatch at level {i}");
                }
            }
        }
        let lit = [true; FRAMEBUFFER_SIZE];
        let mut buf = [0u16; FRAMEBUFFER_SIZE];
        let th = theme(2);
        lcd.render_with_ghosting(&mut buf, &lit, &th);
        assert!(!lcd.is_settled(), "first rising frame should still be fading");
        for _ in 0..10 {
            lcd.render_with_ghosting(&mut buf, &lit, &th);
        }
        assert!(lcd.is_settled(), "accumulator should settle once all pixels hit endpoints");
    }
}
