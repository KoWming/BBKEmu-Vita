//! Physical button → BbkKey mapping and the touch keyboard layout.

use bbkemu_core::input::BbkKey;

use crate::vita::*;

/// PSVita physical button mapping (report-facing, model independent).
///
/// Face buttons follow the report layout (X = confirm, O = cancel),
/// d-pad = arrow keys, L/R shoulder = page turn, SELECT toggles the
/// touch keyboard overlay, START opens the emulator menu.
#[derive(Clone, Copy)]
pub struct ButtonMap {
    pub cross: BbkKey,
    pub circle: BbkKey,
    pub triangle: BbkKey,
    pub square: BbkKey,
    pub up: BbkKey,
    pub down: BbkKey,
    pub left: BbkKey,
    pub right: BbkKey,
    pub l_shoulder: BbkKey,
    pub r_shoulder: BbkKey,
}

impl Default for ButtonMap {
    fn default() -> Self {
        Self {
            cross: BbkKey::Enter,
            circle: BbkKey::Exit,
            triangle: BbkKey::HomeMenu,
            square: BbkKey::Del,
            up: BbkKey::Up,
            down: BbkKey::Down,
            left: BbkKey::Left,
            right: BbkKey::Right,
            l_shoulder: BbkKey::PgUp,
            r_shoulder: BbkKey::PgDn,
        }
    }
}

impl ButtonMap {
    /// Map a pressed ctrl bitmask to the corresponding BbkKey, if any.
    /// Two-button simultaneous presses resolve in the order below
    /// (face buttons first, which matches game expectations).
    pub fn map_buttons(&self, buttons: CtrlButtons) -> Option<BbkKey> {
        let m = |mask: CtrlButtons, key: BbkKey| {
            if buttons & mask != 0 {
                Some(key)
            } else {
                None
            }
        };
        m(SCE_CTRL_CROSS, self.cross)
            .or_else(|| m(SCE_CTRL_CIRCLE, self.circle))
            .or_else(|| m(SCE_CTRL_TRIANGLE, self.triangle))
            .or_else(|| m(SCE_CTRL_SQUARE, self.square))
            .or_else(|| m(SCE_CTRL_UP, self.up))
            .or_else(|| m(SCE_CTRL_DOWN, self.down))
            .or_else(|| m(SCE_CTRL_LEFT, self.left))
            .or_else(|| m(SCE_CTRL_RIGHT, self.right))
            .or_else(|| m(SCE_CTRL_LTRIGGER, self.l_shoulder))
            .or_else(|| m(SCE_CTRL_RTRIGGER, self.r_shoulder))
    }
}

/// One tappable region of the touch keyboard overlay.
#[derive(Clone, Copy)]
pub struct TouchKey {
    /// LCD-coordinate rect (portrait space, 159x96)
    pub x: u8,
    pub y: u8,
    pub w: u8,
    pub h: u8,
    pub key: BbkKey,
}

impl TouchKey {
    fn contains(&self, x: u32, y: u32) -> bool {
        let (kx, ky) = (self.x as u32, self.y as u32);
        x >= kx && x < kx + self.w as u32 && y >= ky && y < ky + self.h as u32
    }
}

/// 60-key BBK keyboard laid out in LCD coordinates on two stacked banks.
///
/// Rows (portrait 159x96 LCD space), 8 px tall, 2 px gap:
///   bank 0 rows y=4..36:  digits 1-8, Q W E R T Y U I
///   bank 1 rows y=44..76: A S D F G H J K, Z X C V B N M + extras
///   bottom row y=84..92:  Input Space Enter Del Exit arrows… (core keys)
pub fn touch_keyboard() -> Vec<TouchKey> {
    let mut keys = Vec::new();

    let mut push_row = |keys: &mut Vec<TouchKey>, y: u8, keys_row: &[BbkKey]| {
        let n = keys_row.len();
        // 159 px wide, keep 3px margins: usable 153 px
        let w = 153 / n as u8;
        for (i, k) in keys_row.iter().enumerate() {
            keys.push(TouchKey {
                x: (3 + i as u8 * w),
                y,
                w: w.saturating_sub(1), // 1px gap between keys
                h: 7,
                key: *k,
            });
        }
    };

    push_row(&mut keys, 4, &[
        BbkKey::Key1, BbkKey::Key2, BbkKey::Key3, BbkKey::Key4,
        BbkKey::Key5, BbkKey::Key6, BbkKey::Key7, BbkKey::Key8,
    ]);
    push_row(&mut keys, 14, &[
        BbkKey::Q, BbkKey::W, BbkKey::E, BbkKey::R,
        BbkKey::T, BbkKey::Y, BbkKey::U, BbkKey::I,
    ]);
    push_row(&mut keys, 24, &[
        BbkKey::A, BbkKey::S, BbkKey::D, BbkKey::F,
        BbkKey::G, BbkKey::H, BbkKey::J, BbkKey::K,
    ]);
    push_row(&mut keys, 34, &[
        BbkKey::Z, BbkKey::X, BbkKey::C, BbkKey::V,
        BbkKey::B, BbkKey::N, BbkKey::M, BbkKey::O,
    ]);
    push_row(&mut keys, 44, &[
        BbkKey::P, BbkKey::L, BbkKey::Input, BbkKey::Zy,
        BbkKey::Space, BbkKey::Key9, BbkKey::Key0,
    ]);
    push_row(&mut keys, 54, &[
        BbkKey::Help, BbkKey::Search, BbkKey::Insert, BbkKey::Modify,
        BbkKey::Download, BbkKey::Dlg, BbkKey::Ce,
    ]);
    push_row(&mut keys, 64, &[
        BbkKey::EcSj, BbkKey::EcSw, BbkKey::Spk, BbkKey::OnOff,
        BbkKey::HomeMenu, BbkKey::PgUp, BbkKey::PgDn,
    ]);
    push_row(&mut keys, 78, &[
        BbkKey::Left, BbkKey::Up, BbkKey::Down, BbkKey::Right,
        BbkKey::Del, BbkKey::Exit, BbkKey::Enter,
    ]);

    keys
}

/// Resolve a front-screen touch point (0..1919 x 0..0879) to a BbkKey.
///
/// The touch surface is first mapped into the 159x96 LCD coordinate
/// space of the keyboard overlay, then hit-tested against `keys`.
pub fn map_touch(keys: &[TouchKey], tx: u32, ty: u32) -> Option<BbkKey> {
    // Vita front touch surface: 1920 x 887.
    const TW: u32 = 1920;
    const TH: u32 = 887;
    let lx = tx.min(TW - 1) * 159 / TW;
    let ly = ty.min(TH - 1) * 96 / TH;
    keys.iter().find(|k| k.contains(lx as u32, ly as u32)).map(|k| k.key)
}
