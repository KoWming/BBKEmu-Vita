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

    pub fn name(&self) -> &'static str {
        match self {
            Self::Grey => "grey",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Yellow => "yellow",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// LCD color scheme
    pub theme: UiTheme,
    /// Emulated LCD ghosting effect (true = on)
    pub ghosting: bool,
    /// CPU speed multiplier (1.0 = stock 4 MHz)
    pub cpu_rate: f32,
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
            ghosting: true,
            cpu_rate: 1.0,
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
                "ghosting" => cfg.ghosting = value != "0" && !value.eq_ignore_ascii_case("false"),
                "cpu_rate" => {
                    if let Ok(rate) = value.parse::<f32>() {
                        // clamped by core on use; keep sane bounds here too
                        cfg.cpu_rate = rate.clamp(0.25, 8.0);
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
            "theme={}\nghosting={}\ncpu_rate={}\nlandscape={}\nkeyboard_on_boot={}\nscale={}\nlast_game={}\n",
            self.theme.name(),
            if self.ghosting { 1 } else { 0 },
            self.cpu_rate,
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
