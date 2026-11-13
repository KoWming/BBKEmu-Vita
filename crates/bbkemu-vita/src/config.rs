//! Persisted configuration (ux0:/data/bbkemu/config.txt).
//!
//! Kept deliberately line-based and human readable so users can edit it
//! with any text editor. Unknown keys and values fall back to defaults.

use std::fs;

use crate::vita::DATA_DIR;

pub const CONFIG_PATH: &str = "ux0:/data/bbkemu/config.txt";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UiTheme {
    Grey,
    Green,
    Blue,
    Yellow,
}

impl UiTheme {
    pub fn to_lcd_theme(&self) -> bbkemu_core::lcd::LcdTheme {
        use bbkemu_core::lcd::LcdTheme;
        match self {
            Self::Grey => LcdTheme::GREY,
            Self::Green => LcdTheme::GREEN,
            Self::Blue => LcdTheme::BLUE,
            Self::Yellow => LcdTheme::YELLOW,
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "grey" | "gray" => Some(Self::Grey),
            "green" => Some(Self::Green),
            "blue" => Some(Self::Blue),
            "yellow" => Some(Self::Yellow),
            _ => None,
        }
    }

    /// 写进 config.txt 的键值（保持英文，兼容旧存档）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Grey => "grey",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Yellow => "yellow",
        }
    }

    /// 设置页上显示的中文名。
    /// Every theme, in the order the settings page cycles them.
    pub const ALL: [Self; 4] = [Self::Grey, Self::Green, Self::Blue, Self::Yellow];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Grey => "灰",
            Self::Green => "绿",
            Self::Blue => "蓝",
            Self::Yellow => "黄",
        }
    }
}

/// How the 159x96 panel is blown up to the 960x544 screen.
///
/// Only the two block modes are left: smoothing the upscale (bilinear or a
/// blended cell border) was tried in v0.24 and dropped after real use — at five
/// times magnification it reads as out of focus on a 1-bit panel, which is
/// exactly what the hardware never looked like.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ScreenFilter {
    /// Plain nearest neighbour: hard blocks.
    #[default]
    Sharp,
    /// Nearest neighbour with dark segment gaps drawn between the dots.
    Dots,
}

impl ScreenFilter {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sharp" | "nearest" | "normal" => Some(Self::Sharp),
            "dots" | "dot" | "grid" => Some(Self::Dots),
            // Retired modes: keep loading so an old config.txt stays valid.
            "linear" | "bilinear" | "smooth" | "soft" => Some(Self::Sharp),
            _ => None,
        }
    }

    /// 写进 config.txt 的键值（保持英文，兼容旧存档）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Sharp => "sharp",
            Self::Dots => "dots",
        }
    }

    /// 设置页上显示的中文名。
    /// Every filter, in the order the settings page cycles them.
    pub const ALL: [Self; 2] = [Self::Sharp, Self::Dots];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Sharp => "锐利",
            Self::Dots => "点阵",
        }
    }

    pub fn cycle(&self, delta: i32) -> Self {
        let all = Self::ALL;
        let pos = all.iter().position(|f| f == self).unwrap_or(0) as i32;
        all[(pos + delta).rem_euclid(all.len() as i32) as usize]
    }
}

/// Which BBK model to emulate.
///
/// The desktop build takes this from `--model`; on Vita there is no command
/// line, so the settings page cycles the same choices. `Auto` keeps the
/// historical behaviour of preferring A4988 when its firmware directory
/// exists and falling back to A4980.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModelKind {
    Auto,
    A4980,
    A4988,
}

impl ModelKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "a4980" => Some(Self::A4980),
            "a4988" => Some(Self::A4988),
            _ => None,
        }
    }

    /// 写进 config.txt 的键值（保持英文，兼容旧存档）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::A4980 => "a4980",
            Self::A4988 => "a4988",
        }
    }

    /// 设置页上显示的中文名。
    /// Every model choice, in the order the settings page cycles them.
    pub const ALL: [Self; 3] = [Self::Auto, Self::A4980, Self::A4988];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::A4980 => "4980",
            Self::A4988 => "4988",
        }
    }

    /// Resolve to a concrete model; `Auto` probes which firmware is installed.
    pub fn resolve(&self, a4988_firmware_present: bool) -> &'static bbkemu_core::model::BbkModel {
        use bbkemu_core::model::{MODEL_4980, MODEL_4988};
        match self {
            Self::A4980 => &MODEL_4980,
            Self::A4988 => &MODEL_4988,
            Self::Auto => {
                if a4988_firmware_present {
                    &MODEL_4988
                } else {
                    &MODEL_4980
                }
            }
        }
    }

    pub fn cycle(&self, delta: i32) -> Self {
        let all = Self::ALL;
        let pos = all.iter().position(|m| m == self).unwrap_or(0) as i32;
        all[(pos + delta).rem_euclid(all.len() as i32) as usize]
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// LCD color scheme
    pub theme: UiTheme,
    /// Emulated LCD ghosting strength: 0 = off, 1 = light, 2 = normal,
    /// 3 = strong. Stored as a number; the old `true`/`false` spelling is
    /// still accepted when loading so existing config files keep working.
    pub ghosting: u8,
    /// CPU speed multiplier (1.0 = stock 4 MHz)
    pub cpu_rate: f32,
    /// Timer speed multiplier (desktop: `--timer-rate`)
    pub timer_rate: f32,
    /// Minimum key repeat interval in ms (desktop: `--key-repeat-interval`)
    pub key_repeat_ms: u64,
    /// Apply cheat codes found in `ux0:/data/bbkemu/cheats/<game>.txt`
    pub cheats: bool,
    /// Model selection (desktop: `--model`)
    pub model: ModelKind,
    /// How the panel is upscaled to the screen
    pub render: ScreenFilter,
    /// Landscape orientation (rotates the 159x96 LCD 90 degrees)
    pub landscape: bool,
    /// Show the touch keyboard overlay on boot
    pub keyboard_on_boot: bool,
    /// Last loaded game (absolute Vita path)
    pub last_game: String,
    /// Scale factor: integer upscale 159x96 -> screen (4 = 636x384, 5 = 795x480)
    pub scale: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: UiTheme::Grey,
            ghosting: 2,
            cpu_rate: 1.0,
            timer_rate: 1.0,
            key_repeat_ms: 0,
            cheats: false,
            model: ModelKind::Auto,
            render: ScreenFilter::Sharp,
            landscape: true,
            keyboard_on_boot: false,
            last_game: String::new(),
            scale: 5,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut cfg = Self::default();
        let Ok(text) = fs::read_to_string(CONFIG_PATH) else {
            return cfg;
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "theme" => {
                    if let Some(t) = UiTheme::parse(value) {
                        cfg.theme = t;
                    }
                }
                "ghosting" => {
                    cfg.ghosting = if value.eq_ignore_ascii_case("true") {
                        2
                    } else if value.eq_ignore_ascii_case("false") {
                        0
                    } else {
                        value.parse::<u8>().unwrap_or(2).min(3)
                    }
                }
                "cpu_rate" => {
                    if let Ok(rate) = value.parse::<f32>() {
                        // clamped by core on use; keep sane bounds here too
                        cfg.cpu_rate = rate.clamp(0.25, 8.0);
                    }
                }
                "timer_rate" => {
                    if let Ok(rate) = value.parse::<f32>() {
                        cfg.timer_rate = rate.clamp(0.25, 8.0);
                    }
                }
                "key_repeat" | "key_repeat_ms" => {
                    if let Ok(ms) = value.parse::<u64>() {
                        cfg.key_repeat_ms = ms.min(1000);
                    }
                }
                "cheats" => cfg.cheats = value == "1" || value.eq_ignore_ascii_case("true"),
                "model" => {
                    if let Some(m) = ModelKind::parse(value) {
                        cfg.model = m;
                    }
                }
                "render" | "filter" => {
                    if let Some(f) = ScreenFilter::parse(value) {
                        cfg.render = f;
                    }
                }
                "landscape" => cfg.landscape = value == "1" || value.eq_ignore_ascii_case("true"),
                "keyboard_on_boot" => {
                    cfg.keyboard_on_boot = value == "1" || value.eq_ignore_ascii_case("true")
                }
                "last_game" => cfg.last_game = value.to_string(),
                "scale" => {
                    if let Ok(s) = value.parse::<u32>() {
                        cfg.scale = s.clamp(2, 6);
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    pub fn save(&self) {
        let body = format!(
            "theme={}\nghosting={}\ncpu_rate={}\ntimer_rate={}\nkey_repeat={}\ncheats={}\nmodel={}\nrender={}\nlandscape={}\nkeyboard_on_boot={}\nscale={}\nlast_game={}\n",
            self.theme.name(),
            self.ghosting,
            self.cpu_rate,
            self.timer_rate,
            self.key_repeat_ms,
            if self.cheats { 1 } else { 0 },
            self.model.name(),
            self.render.name(),
            if self.landscape { 1 } else { 0 },
            if self.keyboard_on_boot { 1 } else { 0 },
            self.scale,
            self.last_game,
        );
        // Best effort: config loss is not fatal.
        let _ = fs::write(CONFIG_PATH, body);
    }

    /// Data directory (already ensured on Vita startup).
    pub fn dir() -> &'static str {
        DATA_DIR
    }
}
