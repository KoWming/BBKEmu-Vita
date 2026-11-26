//! Physical button → BbkKey mapping and the docked BBK 4988 touch keyboard.

use bbkemu_core::input::BbkKey;

use crate::vita::*;

/// PSVita physical button mapping (report-facing, model independent).
///
/// Face buttons follow the report layout (X = confirm, O = cancel),
/// d-pad = arrow keys, L/R shoulder = page turn, SELECT toggles the
/// docked touch keyboard, START opens the emulator menu.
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
            // Triangle used to send `BbkKey::HomeMenu` (0x01), which BBK OS
            // interprets as an application-switch exit request and kills the
            // running `.gam`. Space is widely used by games and never quits.
            triangle: BbkKey::Space,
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

/// Keys reserved by BBK OS (`E.BIN`) to terminate the active `.gam` and switch
/// to the dictionary's power/home/dictionary apps (`0x00..=0x03`).
///
/// Inside the emulator there is no dictionary desktop to switch into, so
/// injecting these four codes simply causes the game to return to the
/// synthetic `BRK` exit stub and dumps the player back to the game list.
#[inline]
pub const fn is_os_exit_key(key: BbkKey) -> bool {
    matches!(
        key,
        BbkKey::OnOff | BbkKey::HomeMenu | BbkKey::EcSj | BbkKey::EcSw
    )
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

/// Functional key styling groups modelled after the real BBK 4988 dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyGroup {
    /// Digits (1-0), QWERTY letters (Q-P / A-L / Z-M), and wide spacebar.
    AlphaNum,
    /// Dictionary / edit / paging hotkeys and input mode toggles.
    Function,
    /// Hardware OS-switch keys (`开关`/`菜单`/`双解`/`同反`) kept for authentic
    /// 4988 layout but shielded from terminating the running game.
    System,
    /// Inverted-T arrow cluster (Up over Left / Down / Right).
    Direction,
    /// Primary confirm key (Enter).
    Confirm,
    /// Delete / exit keys.
    Action,
}

/// One tappable key in physical 960x544 screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchKey {
    pub x: i16,
    pub y: i16,
    pub w: i16,
    pub h: i16,
    pub key: BbkKey,
    pub group: KeyGroup,
}

impl TouchKey {
    #[inline]
    fn contains(&self, sx: i32, sy: i32) -> bool {
        let kx = self.x as i32;
        let ky = self.y as i32;
        sx >= kx && sx < kx + self.w as i32 && sy >= ky && sy < ky + self.h as i32
    }
}

/// Screen-space geometry of the docked BBK 朗文 4988 housing on 960x544.
///
/// The game LCD sits elevated in the upper-center viewport (`x=230..730`,
/// `y=0..330`), completely unobstructed by any key or chrome panel:
/// - Upper-left badge (`y=14..96`): brand nameplate (also leaves `y<104` clear
///   for the diagnostics HUD when enabled, so HUD never hides a single key).
/// - Left wing (`y=104..322`): 2x4 dictionary/system hotkeys from the 4988's
///   top strip (`开关 菜单 / 双解 同反 / 对话 发音 / 下载 清除`).
/// - Upper-right badge (`y=14..96`): compact `SELECT` / `START` hints.
/// - Right wing (`y=104..322`): 2x3 edit & paging hotkeys (`帮助 查找 /
///   插入 修改 / 上页 下页`).
/// - Bottom main deck (`y=330..536`): full-width 5-row BBK 4988 QWERTY deck
///   (`1-0`, `Q-P`, `A-L + 删除`, `输入 + Z-M + 上 + 退出`,
///   `中英 + 宽空格 + 宽回车 + 左 下 右`).
pub const DOCKED_VIEWPORT_H: i32 = 330;
pub const TOP_LEFT_CARD_RECT: (i32, i32, i32, i32) = (10, 14, 216, 82);
pub const TOP_RIGHT_CARD_RECT: (i32, i32, i32, i32) = (734, 14, 216, 82);
pub const LEFT_WING_RECT: (i32, i32, i32, i32) = (10, 104, 216, 218);
pub const RIGHT_WING_RECT: (i32, i32, i32, i32) = (734, 104, 216, 218);
pub const BOTTOM_DECK_RECT: (i32, i32, i32, i32) = (10, 330, 940, 206);

pub const FRONT_TOUCH_WIDTH: u32 = 1920;
pub const FRONT_TOUCH_HEIGHT: u32 = 1088;

/// Build all 60 BBK 4988 keys arranged around the elevated game viewport.
pub fn touch_keyboard() -> Vec<TouchKey> {
    let mut keys = Vec::with_capacity(60);

    // 1. Left wing (2x4 = 8 keys): BBK 4988 dictionary & system hotkeys.
    // Top four (`开关`/`菜单`/`双解`/`同反`) are BBK OS-switch keys shielded
    // from exiting the active game (`KeyGroup::System`).
    let left_rows: [[(BbkKey, KeyGroup); 2]; 4] = [
        [(BbkKey::OnOff, KeyGroup::System), (BbkKey::HomeMenu, KeyGroup::System)],
        [(BbkKey::EcSj, KeyGroup::System), (BbkKey::EcSw, KeyGroup::System)],
        [(BbkKey::Dlg, KeyGroup::Function), (BbkKey::Spk, KeyGroup::Function)],
        [(BbkKey::Download, KeyGroup::Function), (BbkKey::Ce, KeyGroup::Function)],
    ];
    for (r, pair) in left_rows.iter().enumerate() {
        let y = 136 + r as i16 * 45;
        for (c, &(key, group)) in pair.iter().enumerate() {
            keys.push(TouchKey {
                x: 20 + c as i16 * 102,
                y,
                w: 94,
                h: 39,
                key,
                group,
            });
        }
    }

    // 2. Right wing (2x3 = 6 keys): BBK 4988 edit, search & paging keys.
    let right_rows: [[(BbkKey, KeyGroup); 2]; 3] = [
        [(BbkKey::Help, KeyGroup::Function), (BbkKey::Search, KeyGroup::Function)],
        [(BbkKey::Insert, KeyGroup::Function), (BbkKey::Modify, KeyGroup::Function)],
        [(BbkKey::PgUp, KeyGroup::Function), (BbkKey::PgDn, KeyGroup::Function)],
    ];
    for (r, pair) in right_rows.iter().enumerate() {
        let y = 136 + r as i16 * 61;
        for (c, &(key, group)) in pair.iter().enumerate() {
            keys.push(TouchKey {
                x: 744 + c as i16 * 102,
                y,
                w: 94,
                h: 53,
                key,
                group,
            });
        }
    }

    // 3. Bottom main deck (5 rows, 10-column grid = 46 keys):
    //    col_x(c) = 22 + c * 92, col_w = 87, gap_x = 5 -> 915 px centred in 940 px deck.
    //    row_y(r) = 338 + r * 39, key_h = 34, gap_y = 5 -> 190 px centred in 206 px deck.
    const COL_X0: i16 = 22;
    const COL_W: i16 = 87;
    const GAP_X: i16 = 5;
    const ROW_Y0: i16 = 338;
    const KEY_H: i16 = 34;
    const ROW_STEP: i16 = 39;

    let push_key = |keys: &mut Vec<TouchKey>, row: i16, col: i16, span: i16, key: BbkKey, group: KeyGroup| {
        let x = COL_X0 + col * (COL_W + GAP_X);
        let y = ROW_Y0 + row * ROW_STEP;
        let w = span * COL_W + (span - 1) * GAP_X;
        keys.push(TouchKey { x, y, w, h: KEY_H, key, group });
    };

    // Row 0: 1 2 3 4 5 6 7 8 9 0
    let digits = [
        BbkKey::Key1, BbkKey::Key2, BbkKey::Key3, BbkKey::Key4, BbkKey::Key5,
        BbkKey::Key6, BbkKey::Key7, BbkKey::Key8, BbkKey::Key9, BbkKey::Key0,
    ];
    for (c, &k) in digits.iter().enumerate() {
        push_key(&mut keys, 0, c as i16, 1, k, KeyGroup::AlphaNum);
    }

    // Row 1: Q W E R T Y U I O P
    let row_q = [
        BbkKey::Q, BbkKey::W, BbkKey::E, BbkKey::R, BbkKey::T,
        BbkKey::Y, BbkKey::U, BbkKey::I, BbkKey::O, BbkKey::P,
    ];
    for (c, &k) in row_q.iter().enumerate() {
        push_key(&mut keys, 1, c as i16, 1, k, KeyGroup::AlphaNum);
    }

    // Row 2: A S D F G H J K L + 删除
    let row_a = [
        BbkKey::A, BbkKey::S, BbkKey::D, BbkKey::F, BbkKey::G,
        BbkKey::H, BbkKey::J, BbkKey::K, BbkKey::L,
    ];
    for (c, &k) in row_a.iter().enumerate() {
        push_key(&mut keys, 2, c as i16, 1, k, KeyGroup::AlphaNum);
    }
    push_key(&mut keys, 2, 9, 1, BbkKey::Del, KeyGroup::Action);

    // Row 3: 输入 + Z X C V B N M + 上 + 退出
    push_key(&mut keys, 3, 0, 1, BbkKey::Input, KeyGroup::Function);
    let row_z = [
        BbkKey::Z, BbkKey::X, BbkKey::C, BbkKey::V, BbkKey::B, BbkKey::N, BbkKey::M,
    ];
    for (i, &k) in row_z.iter().enumerate() {
        push_key(&mut keys, 3, 1 + i as i16, 1, k, KeyGroup::AlphaNum);
    }
    push_key(&mut keys, 3, 8, 1, BbkKey::Up, KeyGroup::Direction);
    push_key(&mut keys, 3, 9, 1, BbkKey::Exit, KeyGroup::Action);

    // Row 4: 中英 + 空格(4col) + 回车(2col) + 左 下 右 (true inverted-T with 上 at col 8)
    push_key(&mut keys, 4, 0, 1, BbkKey::Zy, KeyGroup::Function);
    push_key(&mut keys, 4, 1, 4, BbkKey::Space, KeyGroup::AlphaNum);
    push_key(&mut keys, 4, 5, 2, BbkKey::Enter, KeyGroup::Confirm);
    push_key(&mut keys, 4, 7, 1, BbkKey::Left, KeyGroup::Direction);
    push_key(&mut keys, 4, 8, 1, BbkKey::Down, KeyGroup::Direction);
    push_key(&mut keys, 4, 9, 1, BbkKey::Right, KeyGroup::Direction);

    keys
}

/// Resolve a front-screen point (1920x1088) to the key actually drawn beneath
/// it on the 960x544 display. Out-of-range coordinates (including negative i16
/// cast to u32) and touches on gaps or the LCD viewport return `None`.
pub fn map_touch(keys: &[TouchKey], tx: u32, ty: u32) -> Option<BbkKey> {
    if tx >= FRONT_TOUCH_WIDTH || ty >= FRONT_TOUCH_HEIGHT {
        return None;
    }
    let sx = (tx * SCREEN_WIDTH as u32 / FRONT_TOUCH_WIDTH) as i32;
    let sy = (ty * SCREEN_HEIGHT as u32 / FRONT_TOUCH_HEIGHT) as i32;
    keys.iter().find(|k| k.contains(sx, sy)).map(|k| k.key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
        a.0 < b.0 + b.2 && a.0 + a.2 > b.0 && a.1 < b.1 + b.3 && a.1 + a.3 > b.1
    }

    #[test]
    fn every_drawn_key_center_maps_back_to_that_key() {
        let keys = touch_keyboard();
        assert_eq!(keys.len(), 60);
        // Every one of the 60 BbkKey codes (0x00..=0x3B) appears exactly once.
        let mut seen = [false; 60];
        for key in &keys {
            let code = key.key as usize;
            assert!(!seen[code], "duplicate key {:?}", key.key);
            seen[code] = true;
            assert!(key.x >= 0 && key.y >= 0);
            assert!(key.x as usize + key.w as usize <= SCREEN_WIDTH);
            assert!(key.y as usize + key.h as usize <= SCREEN_HEIGHT);
            let sx = key.x as i32 + key.w as i32 / 2;
            let sy = key.y as i32 + key.h as i32 / 2;
            assert_eq!(map_touch(&keys, sx as u32 * 2, sy as u32 * 2), Some(key.key));
        }
        assert!(seen.iter().all(|&s| s), "missing key in 0x00..=0x3B");
    }

    #[test]
    fn keys_do_not_overlap_each_other_or_elevated_lcd_and_bezel() {
        let keys = touch_keyboard();
        for i in 0..keys.len() {
            let a = (keys[i].x as i32, keys[i].y as i32, keys[i].w as i32, keys[i].h as i32);
            for j in (i + 1)..keys.len() {
                let b = (keys[j].x as i32, keys[j].y as i32, keys[j].w as i32, keys[j].h as i32);
                assert!(
                    !rects_overlap(a, b),
                    "keys {:?} and {:?} overlap",
                    keys[i].key,
                    keys[j].key
                );
            }
        }

        // Neither keys nor housing panels may overlap the elevated LCD + 6px bezel
        // in either landscape (scale<=3) or portrait (scale<=2).
        let lcd_bezel_cases = [
            // landscape 3x: lcd (241, 21, 477, 288) -> bezel (235, 15, 489, 300)
            ("landscape-3x", (235, 15, 489, 300)),
            // portrait 2x: lcd (384, 6, 192, 318) -> bezel (378, 0, 204, 330)
            ("portrait-2x", (378, 0, 204, 330)),
        ];
        let panels = [
            ("top-left", TOP_LEFT_CARD_RECT),
            ("top-right", TOP_RIGHT_CARD_RECT),
            ("left-wing", LEFT_WING_RECT),
            ("right-wing", RIGHT_WING_RECT),
            ("bottom-deck", BOTTOM_DECK_RECT),
        ];
        for (mode, bezel) in lcd_bezel_cases {
            for (name, panel) in panels {
                assert!(
                    !rects_overlap(panel, bezel),
                    "{mode}: panel {name} {panel:?} overlaps LCD bezel {bezel:?}"
                );
            }
            for k in &keys {
                let r = (k.x as i32, k.y as i32, k.w as i32, k.h as i32);
                assert!(
                    !rects_overlap(r, bezel),
                    "{mode}: key {:?} {r:?} overlaps LCD bezel {bezel:?}",
                    k.key
                );
            }
        }
    }

    #[test]
    fn qwerty_and_inverted_t_arrows_match_4988_structure() {
        let keys = touch_keyboard();
        let find = |k: BbkKey| keys.iter().find(|t| t.key == k).unwrap();
        // Digits 1..0 sit on one unbroken horizontal row.
        let y_digits = find(BbkKey::Key1).y;
        for k in [BbkKey::Key2, BbkKey::Key5, BbkKey::Key9, BbkKey::Key0] {
            assert_eq!(find(k).y, y_digits);
        }
        assert!(find(BbkKey::Key1).x < find(BbkKey::Key9).x && find(BbkKey::Key9).x < find(BbkKey::Key0).x);
        // Q..P sit on one row, A..L on the next, Z..M on the next.
        assert_eq!(find(BbkKey::Q).y, find(BbkKey::P).y);
        assert_eq!(find(BbkKey::A).y, find(BbkKey::L).y);
        assert_eq!(find(BbkKey::Z).y, find(BbkKey::M).y);
        assert!(find(BbkKey::Q).y < find(BbkKey::A).y && find(BbkKey::A).y < find(BbkKey::Z).y);
        // True inverted-T arrows: Up sits directly above Down; Left and Right flank Down.
        let (up, dn, lt, rt) = (find(BbkKey::Up), find(BbkKey::Down), find(BbkKey::Left), find(BbkKey::Right));
        assert_eq!(up.x, dn.x);
        assert!(up.y < dn.y);
        assert_eq!(lt.y, dn.y);
        assert_eq!(rt.y, dn.y);
        assert!(lt.x < dn.x && dn.x < rt.x);
    }

    #[test]
    fn touch_gaps_outside_panel_and_invalid_coordinates_do_not_press_keys() {
        let keys = touch_keyboard();
        // Screen corners, center of elevated LCD viewport, and out-of-range coordinates.
        for (x, y) in [(0, 0), (960, 300), (1919, 1087), (1920, 0),
                       (0, 1088), (u32::MAX, u32::MAX)] {
            assert_eq!(map_touch(&keys, x, y), None);
        }
        // Gap right after the first key.
        let first = keys[0];
        let sx = first.x as i32 + first.w as i32 + 1;
        let sy = first.y as i32 + first.h as i32 / 2;
        assert_eq!(map_touch(&keys, sx as u32 * 2, sy as u32 * 2), None);
    }

    #[test]
    fn buttons_use_report_mapping_and_documented_priority() {
        let map = ButtonMap::default();
        for (mask, key) in [(SCE_CTRL_CROSS, BbkKey::Enter),
                            (SCE_CTRL_CIRCLE, BbkKey::Exit),
                            (SCE_CTRL_TRIANGLE, BbkKey::Space),
                            (SCE_CTRL_SQUARE, BbkKey::Del),
                            (SCE_CTRL_UP, BbkKey::Up),
                            (SCE_CTRL_DOWN, BbkKey::Down),
                            (SCE_CTRL_LEFT, BbkKey::Left),
                            (SCE_CTRL_RIGHT, BbkKey::Right),
                            (SCE_CTRL_LTRIGGER, BbkKey::PgUp),
                            (SCE_CTRL_RTRIGGER, BbkKey::PgDn)] {
            assert_eq!(map.map_buttons(mask), Some(key));
        }
        assert_eq!(map.map_buttons(SCE_CTRL_CROSS | SCE_CTRL_UP), Some(BbkKey::Enter));
        assert_eq!(map.map_buttons(SCE_CTRL_START | SCE_CTRL_SELECT), None);
    }

    #[test]
    fn os_exit_keys_match_exactly_four_system_hotkeys() {
        let mut blocked = Vec::new();
        for code in 0u8..60 {
            let k = BbkKey::from_code(code).unwrap();
            if is_os_exit_key(k) {
                blocked.push(k);
            }
        }
        assert_eq!(
            blocked,
            vec![BbkKey::OnOff, BbkKey::HomeMenu, BbkKey::EcSj, BbkKey::EcSw]
        );
        assert!(!is_os_exit_key(BbkKey::Exit));
        assert!(!is_os_exit_key(ButtonMap::default().triangle));
    }
}
