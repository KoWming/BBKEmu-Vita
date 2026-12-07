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

/// Chrome colour scheme for the menus (not the emulated LCD — that is
/// [`UiTheme`]). Four shipped skins; `Deck` is the launch look and stays the
/// default so an existing install sees no change until the player picks one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Skin {
    Deck,
    Paper,
    Pocket,
    Aurora,
}

impl Skin {
    /// The palette the UI paints with.
    pub fn palette(&self) -> crate::ui::SkinPalette {
        use crate::ui;
        match self {
            Self::Deck => ui::DECK,
            Self::Paper => ui::PAPER,
            Self::Pocket => ui::POCKET,
            Self::Aurora => ui::AURORA,
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "deck" => Some(Self::Deck),
            "paper" => Some(Self::Paper),
            "pocket" | "lcd" => Some(Self::Pocket),
            "aurora" => Some(Self::Aurora),
            _ => None,
        }
    }

    /// 写进 config.txt 的键值（英文，稳定）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Deck => "deck",
            Self::Paper => "paper",
            Self::Pocket => "pocket",
            Self::Aurora => "aurora",
        }
    }

    /// 设置页上显示的中文名。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Deck => "甲板",
            Self::Paper => "纸面",
            Self::Pocket => "磷光",
            Self::Aurora => "极光",
        }
    }

    /// Every skin, in the order the settings page cycles them.
    pub const ALL: [Self; 4] = [Self::Deck, Self::Paper, Self::Pocket, Self::Aurora];
}

/// How the 159x96 panel is blown up to the 960x544 screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ScreenFilter {
    /// Sharp-bilinear sub-pixel edge anti-aliasing: keeps pixel cores crisp
    /// while smoothly blending 1-px boundaries between neighbouring dots.
    Soft,
    /// Plain nearest neighbour: hard blocks.
    #[default]
    Sharp,
    /// Nearest neighbour with subtle FSTN segment gaps drawn between the dots.
    Dots,
}

impl ScreenFilter {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "soft" | "smooth" | "bilinear" | "linear" => Some(Self::Soft),
            "sharp" | "nearest" | "normal" => Some(Self::Sharp),
            "dots" | "dot" | "grid" => Some(Self::Dots),
            _ => None,
        }
    }

    /// 写进 config.txt 的键值（保持英文，兼容旧存档）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Sharp => "sharp",
            Self::Dots => "dots",
        }
    }

    /// 设置页上显示的中文名。
    /// Every filter, in the order the settings page cycles them.
    pub const ALL: [Self; 3] = [Self::Soft, Self::Sharp, Self::Dots];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Soft => "柔和",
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

/// Which LCD refresh core drives the emulated 159x96 panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DisplayCore {
    /// Original single-buffer BBK LCD scanning core (`SYSCON` Halt 2-frame latch
    /// + 4-slice sub-frame duty).
    #[default]
    Classic,
    /// Virtual Double-Buffer VSync Frame Presenter (tear-free, flash-free
    /// modern OLED/LCD refresh).
    VirtualVSync,
}

impl DisplayCore {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "classic" | "legacy" | "lcd" | "original" => Some(Self::Classic),
            "vsync" | "vdb" | "virtual_vsync" | "double_buffer" | "modern" | "oled" => {
                Some(Self::VirtualVSync)
            }
            _ => None,
        }
    }

    /// 写进 config.txt 的键值（英文，稳定）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::VirtualVSync => "vsync",
        }
    }

    /// 设置页上显示的中文名。
    pub const ALL: [Self; 2] = [Self::Classic, Self::VirtualVSync];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Classic => "原版液晶",
            Self::VirtualVSync => "虚拟双缓冲",
        }
    }

    pub fn to_core(&self) -> bbkemu_core::lcd::LcdRefreshMode {
        use bbkemu_core::lcd::LcdRefreshMode;
        match self {
            Self::Classic => LcdRefreshMode::ClassicLcd,
            Self::VirtualVSync => LcdRefreshMode::VirtualDoubleBuffer,
        }
    }

    pub fn cycle(&self, delta: i32) -> Self {
        let all = Self::ALL;
        let pos = all.iter().position(|c| c == self).unwrap_or(0) as i32;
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
    /// Menu chrome colour scheme
    pub skin: Skin,
    /// Emulated LCD ghosting strength: 0 = off, 1 = light, 2 = normal,
    /// 3 = strong. Stored as a number; the old `true`/`false` spelling is
    /// still accepted when loading so existing config files keep working.
    pub ghosting: u8,
    /// CPU speed multiplier (1.0 = stock 4 MHz)
    pub cpu_rate: f32,
    /// Timer speed multiplier (desktop: `--timer-rate`)
    pub timer_rate: f32,
    /// Minimum key repeat interval in ms (desktop: `--key-repeat-interval`)
    /// Milliseconds between repeated key presses while a direction is held.
    ///
    /// The pad has no auto-repeat of its own, so without this a held direction
    /// moves exactly one step. `0` turns the repeat off.
    pub key_repeat_ms: u64,
    /// Apply cheat codes found in `ux0:/data/bbkemu/cheats/<game>.txt`
    pub cheats: bool,
    /// Model selection (desktop: `--model`)
    pub model: ModelKind,
    /// How the panel is upscaled to the screen
    pub render: ScreenFilter,
    /// Which LCD refresh core drives the emulated panel (`Classic` vs `VirtualVSync`)
    pub display_core: DisplayCore,
    /// Landscape orientation (rotates the 159x96 LCD 90 degrees)
    pub landscape: bool,
    /// Show the touch keyboard overlay on boot
    pub keyboard_on_boot: bool,
    /// Write the crash-stage heartbeat to `last_run.txt` while a game runs.
    /// Off by default: it opens and rewrites a file four times a second on
    /// ux0, which is pure I/O churn (and flash wear) for a running game.
    pub diagnostics: bool,
    /// Last loaded game (absolute Vita path)
    pub last_game: String,
    /// Scale factor: integer upscale 159x96 -> screen (4 = 636x384, 5 = 795x480)
    pub scale: u32,
}

/// Hold-to-move pace for the pad, matching a comfortable keyboard repeat.
pub const DEFAULT_KEY_REPEAT_MS: u64 = 120;

/// Layout version of `config.txt`.
///
/// v2 is the first file that can mean "repeat off" on purpose: before it the
/// only value ever written was `0`, which used to be the sole option and is
/// now a choice. Files without the marker are read with the v1 meaning, so an
/// upgraded install still gets hold-to-move without touching its settings.
pub const CONFIG_VERSION: u32 = 2;

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: UiTheme::Grey,
            skin: Skin::Paper,
            ghosting: 0,
            cpu_rate: 1.5,
            timer_rate: 1.5,
            key_repeat_ms: DEFAULT_KEY_REPEAT_MS,
            cheats: false,
            model: ModelKind::Auto,
            render: ScreenFilter::Sharp,
            display_core: DisplayCore::Classic,
            landscape: true,
            keyboard_on_boot: true,
            diagnostics: false,
            last_game: String::new(),
            scale: 3,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        fs::read_to_string(CONFIG_PATH).map(|text| Self::parse(&text)).unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::default();
        let mut version = 1u32;
        let mut stored_repeat: Option<u64> = None;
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
                "skin" => {
                    if let Some(sk) = Skin::parse(value) {
                        cfg.skin = sk;
                    }
                }
                "ghosting" => {
                    cfg.ghosting = if value.eq_ignore_ascii_case("true") {
                        2
                    } else if value.eq_ignore_ascii_case("false") {
                        0
                    } else {
                        value.parse::<u8>().unwrap_or(0).min(3)
                    }
                }
                "cpu_rate" => {
                    if let Some(rate) = value.parse::<f32>().ok().filter(|r| r.is_finite()) {
                        // clamped by core on use; keep sane bounds here too
                        cfg.cpu_rate = rate.clamp(0.25, 8.0);
                    }
                }
                "timer_rate" => {
                    if let Some(rate) = value.parse::<f32>().ok().filter(|r| r.is_finite()) {
                        cfg.timer_rate = rate.clamp(0.25, 8.0);
                    }
                }
                "key_repeat" | "key_repeat_ms" => {
                    if let Ok(ms) = value.parse::<u64>() {
                        stored_repeat = Some(ms.min(1000));
                    }
                }
                "cfg_version" => version = value.parse().unwrap_or(1),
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
                "display_core" => {
                    if let Some(dc) = DisplayCore::parse(value) {
                        cfg.display_core = dc;
                    }
                }
                "landscape" => cfg.landscape = value == "1" || value.eq_ignore_ascii_case("true"),
                "keyboard_on_boot" => {
                    cfg.keyboard_on_boot = value == "1" || value.eq_ignore_ascii_case("true")
                }
                "diagnostics" | "diag" => {
                    cfg.diagnostics = value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("on")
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
        // A v1 file could only say "off" because nothing else existed yet.
        if version >= 2 {
            if let Some(ms) = stored_repeat {
                cfg.key_repeat_ms = ms;
            }
        }
        cfg.scale = cfg.scale.clamp(2, if cfg.landscape { 5 } else { 3 });
        cfg
    }

    pub fn save(&self) {
        let body = self.to_text();
        // Best effort: config loss is not fatal.
        let _ = crate::persistence::atomic_write(std::path::Path::new(CONFIG_PATH), body.as_bytes());
    }

    /// The exact file body written by `save`, exposed so tests can round-trip it.
    pub fn to_text(&self) -> String {
        format!(
            "cfg_version={}\ntheme={}\nskin={}\nghosting={}\ncpu_rate={}\ntimer_rate={}\nkey_repeat={}\ncheats={}\nmodel={}\nrender={}\ndisplay_core={}\nlandscape={}\nkeyboard_on_boot={}\ndiagnostics={}\nscale={}\nlast_game={}\n",
            CONFIG_VERSION,
            self.theme.name(),
            self.skin.name(),
            self.ghosting,
            self.cpu_rate,
            self.timer_rate,
            self.key_repeat_ms,
            if self.cheats { 1 } else { 0 },
            self.model.name(),
            self.render.name(),
            self.display_core.name(),
            if self.landscape { 1 } else { 0 },
            if self.keyboard_on_boot { 1 } else { 0 },
            if self.diagnostics { 1 } else { 0 },
            self.scale,
            self.last_game,
        )
    }

    /// Data directory (already ensured on Vita startup).
    pub fn dir() -> &'static str {
        DATA_DIR
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn nonfinite_rates_and_oversized_scale_are_rejected() {
        for value in ["NaN", "inf", "-inf"] {
            let cfg = Config::parse(&format!("cpu_rate={value}\ntimer_rate={value}\nscale=6\nlandscape=0"));
            assert_eq!(cfg.cpu_rate, 1.5);
            assert_eq!(cfg.timer_rate, 1.5);
            assert_eq!(cfg.scale, 3);
        }
        assert_eq!(Config::parse("scale=6\nlandscape=1").scale, 5);
        assert_eq!(Config::parse("cpu_rate=99\ntimer_rate=0").timer_rate, 0.25);
    }

    #[test]
    fn diagnostics_is_off_unless_asked_for() {
        assert!(!Config::default().diagnostics);
        assert!(!Config::parse("theme=green\nscale=4").diagnostics);
        for value in ["1", "true", "on", "TRUE"] {
            assert!(Config::parse(&format!("diagnostics={value}")).diagnostics, "{value}");
        }
        assert!(Config::parse("diag=1").diagnostics);
        assert!(!Config::parse("diagnostics=0").diagnostics);
        assert!(!Config::parse("diagnostics=off").diagnostics);
        // and it survives a save/parse round trip
        let mut cfg = Config::default();
        cfg.diagnostics = true;
        cfg.scale = 4;
        assert!(Config::parse(&cfg.to_text()).diagnostics);
    }

    /// Before v0.55 the only value ever written was `0` (repeat did not
    /// exist), so an upgraded install must not keep the old meaning.
    #[test]
    fn old_config_files_still_get_hold_to_move() {
        let v1 = Config::parse("theme=green\nkey_repeat=0\nscale=4");
        assert_eq!(v1.key_repeat_ms, DEFAULT_KEY_REPEAT_MS);
        // v2 files mean what they say, including "off".
        assert_eq!(Config::parse("cfg_version=2\nkey_repeat=0").key_repeat_ms, 0);
        assert_eq!(Config::parse("cfg_version=2\nkey_repeat=80").key_repeat_ms, 80);
        // the writer stamps the version so the next launch is unambiguous
        assert!(Config::default().to_text().starts_with("cfg_version=2\n"));
        let mut cfg = Config::default();
        cfg.key_repeat_ms = 0;
        assert_eq!(Config::parse(&cfg.to_text()).key_repeat_ms, 0);
    }

    #[test]
    fn skin_defaults_to_paper_and_round_trips() {
        assert_eq!(Config::default().skin, Skin::Paper);
        // unknown value keeps the default rather than guessing
        assert_eq!(Config::parse("skin=nope").skin, Skin::Paper);
        // lcd is an accepted alias for pocket
        assert_eq!(Config::parse("skin=lcd").skin, Skin::Pocket);
        for skin in Skin::ALL {
            assert_eq!(Config::parse(&format!("skin={}", skin.name())).skin, skin);
        }
        // save/parse round trip
        let mut cfg = Config::default();
        cfg.skin = Skin::Aurora;
        assert_eq!(Config::parse(&cfg.to_text()).skin, Skin::Aurora);
        // an old config without the key still parses
        assert_eq!(Config::parse("theme=blue\nscale=4").skin, Skin::Paper);
    }

    #[test]
    fn display_core_defaults_to_classic_and_round_trips() {
        assert_eq!(Config::default().display_core, DisplayCore::Classic);
        assert_eq!(Config::parse("display_core=nope").display_core, DisplayCore::Classic);
        for alias in ["vsync", "vdb", "double_buffer", "modern", "oled"] {
            assert_eq!(
                Config::parse(&format!("display_core={alias}")).display_core,
                DisplayCore::VirtualVSync
            );
        }
        for dc in DisplayCore::ALL {
            assert_eq!(
                Config::parse(&format!("display_core={}", dc.name())).display_core,
                dc
            );
        }
        let mut cfg = Config::default();
        cfg.display_core = DisplayCore::VirtualVSync;
        assert_eq!(Config::parse(&cfg.to_text()).display_core, DisplayCore::VirtualVSync);
    }
}
