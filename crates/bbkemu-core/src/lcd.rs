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

/// LCD display refresh core mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LcdRefreshMode {
    /// Original single-buffer BBK LCD scanning core (`SYSCON` Halt 2-frame latch
    /// + 4-slice sub-frame duty).
    #[default]
    ClassicLcd,
    /// Virtual Double-Buffer VSync Frame Presenter: treats guest VRAM as an
    /// off-screen backbuffer and atomically flips completed frames to the
    /// presented frontbuffer on multi-signal commit (`SYSCON` Halt, fullscreen
    /// `SysPicture` completion, or VRAM write-burst quiet windows with blanking
    /// protection), delivering tear-free, flash-free modern OLED/LCD refresh.
    VirtualDoubleBuffer,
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

/// Resolution of the liquid-crystal optical state `g` (`0..=1024`).
///
/// Using a single continuous state `g` mapped through one unified smoothstep
/// curve (rather than switching between separate rise/fall LUTs when `lit`
/// flips) guarantees C0 continuity: a pixel that turns off mid-rise or re-lights
/// mid-fade never jumps in brightness.
pub const GHOST_STEPS: u16 = 1024;
const GHOST_LUT_LEN: usize = GHOST_STEPS as usize + 1;

/// Unified electro-optic response curve `0..=255` over `0..=GHOST_STEPS`.
///
/// Blends 50% linear + 50% Hermite smoothstep `t^2 * (3 - 2t)`: bounded slope
/// everywhere (`0.5..=1.25`), soft inflection near full ink, and gentle
/// feathering into the LCD background without stalling.
const fn build_optical_curve() -> [u8; GHOST_LUT_LEN] {
    let mut lut = [0u8; GHOST_LUT_LEN];
    let mut i = 0usize;
    while i < GHOST_LUT_LEN {
        // t in 0..=1024 (10-bit fixed point)
        let t = i as u64;
        let t2 = (t * t) >> 10; // t^2 in 0..=1024
        let smooth = (t2 * (3072 - 2 * t)) >> 10; // t^2 * (3 - 2t) in 0..=1024
        let mixed = (t + smooth) >> 1; // 0.5*t + 0.5*smooth in 0..=1024
        lut[i] = ((mixed * 255 + 512) >> 10) as u8;
        i += 1;
    }
    lut
}

static GHOST_CURVE: [u8; GHOST_LUT_LEN] = build_optical_curve();

/// Round-to-nearest integer square root for `0..=65025` -> `0..=255`.
#[inline(always)]
const fn isqrt_round(n: u32) -> u32 {
    if n == 0 {
        return 0;
    }
    let mut x = 255u32;
    let mut i = 0;
    while i < 8 {
        x = (x + n / x) >> 1;
        i += 1;
    }
    if x * x > n {
        x -= 1;
    }
    // Round to nearest integer (`(x + 0.5)^2 = x^2 + x + 0.25`):
    if n > x * x + x {
        x + 1
    } else {
        x
    }
}

/// Exact round-to-nearest expansion of 5-bit (`0..=31`) and 6-bit (`0..=63`)
/// channels into `0..=255` (`|r8*31 - c5*255| <= 15`, `|g8*63 - c6*255| <= 31`).
#[inline(always)]
const fn expand5(v: u16) -> u32 {
    (((v & 0x1F) as u32) * 255 + 15) / 31
}

#[inline(always)]
const fn expand6(v: u16) -> u32 {
    (((v & 0x3F) as u32) * 255 + 31) / 63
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
    /// Cached linear-light RGB565 LUT for `(bg, fg)`, eliminating per-pixel
    /// blending in `render_with_ghosting` while keeping smooth gamma-correct
    /// midtones and exact `bg`/`fg` endpoints.
    lut_colors: Option<(u16, u16)>,
    optical_lut: Box<[u16; GHOST_LUT_LEN]>,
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
            optical_lut: boxed_array(0),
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
        // Blend in gamma-2.0 linear light (`c * c` in 0..=65025) so midtone
        // liquid-crystal trails keep translucent colour purity instead of
        // darkening muddily.
        let bg_r = expand5(bg >> 11);
        let bg_g = expand6(bg >> 5);
        let bg_b = expand5(bg);
        let fg_r = expand5(fg >> 11);
        let fg_g = expand6(fg >> 5);
        let fg_b = expand5(fg);

        let bg_rl = bg_r * bg_r;
        let bg_gl = bg_g * bg_g;
        let bg_bl = bg_b * bg_b;
        let fg_rl = fg_r * fg_r;
        let fg_gl = fg_g * fg_g;
        let fg_bl = fg_b * fg_b;

        for i in 0..=GHOST_STEPS as usize {
            let a = GHOST_CURVE[i] as u32;
            let inv = 255 - a;
            let r8 = isqrt_round((bg_rl * inv + fg_rl * a + 127) / 255).min(255);
            let g8 = isqrt_round((bg_gl * inv + fg_gl * a + 127) / 255).min(255);
            let b8 = isqrt_round((bg_bl * inv + fg_bl * a + 127) / 255).min(255);

            let r5 = ((r8 * 31 + 127) / 255).min(31) as u16;
            let g6 = ((g8 * 63 + 127) / 255).min(63) as u16;
            let b5 = ((b8 * 31 + 127) / 255).min(31) as u16;
            self.optical_lut[i] = (r5 << 11) | (g6 << 5) | b5;
        }
        self.optical_lut[0] = bg;
        self.optical_lut[GHOST_STEPS as usize] = fg;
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
    /// Advance the liquid-crystal state for one frame from boolean pixels and
    /// blend into `buf` (RGB565).
    pub fn render_with_ghosting(
        &mut self,
        buf: &mut [u16],
        pixels: &[bool; FRAMEBUFFER_SIZE],
        theme: &LcdTheme,
    ) {
        self.render_internal(buf, theme, |idx| if pixels[idx] { GHOST_STEPS } else { 0 });
    }

    /// Advance the liquid-crystal state from sub-frame scan duty (`0..=4`
    /// quarter-frame energized slices) and blend into `buf` (RGB565).
    pub fn render_with_ghosting_duty(
        &mut self,
        buf: &mut [u16],
        duty: &[u8; FRAMEBUFFER_SIZE],
        theme: &LcdTheme,
    ) {
        self.render_internal(buf, theme, |idx| {
            (duty[idx].min(4) as u16) * (GHOST_STEPS / 4)
        });
    }

    #[inline]
    fn render_internal<F>(&mut self, buf: &mut [u16], theme: &LcdTheme, target_at: F)
    where
        F: Fn(usize) -> u16,
    {
        self.ensure_lut(theme.bg, theme.fg);

        // Asymmetric RC liquid-crystal relaxation scaled by `frame_dt_us`:
        // - Active charge (rising): fast exponential approach (~62% per 60 Hz
        //   frame + small floor) so text/sprites lock in within ~2.5 frames
        //   without harsh 1-frame binary strobe.
        // - Passive discharge (falling): smooth exponential release + tail
        //   drain calibrated to `theme.ghosting` 60 Hz frames.
        let frames = theme.ghosting.max(1) as u64;
        let dt = self.frame_dt_us as u64;
        let rise_alpha = ((dt * 640) / 16_667).clamp(64, 1024) as u32;
        let rise_floor = ((dt * 180) / 16_667).clamp(1, GHOST_STEPS as u64) as u16;
        let fall_alpha = ((dt * 2_400) / (frames * 16_667)).clamp(12, 896) as u32;
        let fall_floor = ((dt * 380) / (frames * 16_667)).clamp(1, 256) as u16;

        let lut = &*self.optical_lut;
        let mut any_moving = false;

        for (idx, (pixel, g)) in buf
            .iter_mut()
            .zip(self.ghost.iter_mut())
            .enumerate()
            .take(FRAMEBUFFER_SIZE)
        {
            let target = target_at(idx);
            let cur = *g;
            let next = if cur < target {
                let diff = target - cur;
                let step = (((diff as u32 * rise_alpha) >> 10) as u16).max(rise_floor);
                let v = (cur + step).min(target);
                *g = v;
                any_moving = true;
                v
            } else if cur > target {
                let diff = cur - target;
                let step = (((diff as u32 * fall_alpha) >> 10) as u16).max(fall_floor);
                let v = cur.saturating_sub(step).max(target);
                *g = v;
                any_moving = true;
                v
            } else {
                if cur != 0 && cur != GHOST_STEPS {
                    any_moving = true;
                }
                cur
            };
            // SAFETY: `next <= GHOST_STEPS == GHOST_LUT_LEN - 1`.
            *pixel = unsafe { *lut.get_unchecked(next as usize) };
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
        assert_eq!(GHOST_CURVE[0], 0, "ramp must start at the background");
        assert_eq!(GHOST_CURVE[GHOST_LUT_LEN - 1], 255, "ramp must reach full ink");
        for w in GHOST_CURVE.windows(2) {
            assert!(w[1] >= w[0], "ramp is not monotonic: {w:?}");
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
            assert_eq!(lcd.optical_lut[0], th.bg, "must start at exact bg");
            assert_eq!(lcd.optical_lut[GHOST_STEPS as usize], th.fg, "must end at exact fg");
            for w in lcd.optical_lut.windows(2) {
                assert!(
                    lum(w[1]) <= lum(w[0]),
                    "darkened non-monotonically: {:04x} -> {:04x}",
                    w[0],
                    w[1]
                );
            }
        }
        // Re-lighting mid-fade must never jump backwards in brightness (C0 continuity).
        let mut buf = [0u16; FRAMEBUFFER_SIZE];
        let lit = [true; FRAMEBUFFER_SIZE];
        let dark = [false; FRAMEBUFFER_SIZE];
        let th = theme(20);
        for _ in 0..10 {
            lcd.render_with_ghosting(&mut buf, &lit, &th);
        }
        assert!(lcd.is_settled(), "accumulator should settle once all pixels hit endpoints");
        for _ in 0..6 {
            lcd.render_with_ghosting(&mut buf, &dark, &th);
        }
        let mid_lum = lum(buf[0]);
        lcd.render_with_ghosting(&mut buf, &lit, &th);
        assert!(
            lum(buf[0]) <= mid_lum,
            "re-lighting mid-fade must smoothly darken from current state"
        );
    }
}
