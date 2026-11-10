//! 界面文案。
//!
//! Vita 前端的每一句给玩家看的文字都集中在这里，并且一律用中文。
//! 上游桌面版只有命令行参数、没有界面，所以这里的措辞按上游参数的含义
//! 重新写成中文（见 README-VITA.md 的「设置行 ↔ 上游参数」对照表）。
//!
//! 字库只内嵌 GB2312 一级汉字 + 少量符号，新增文案用字必须同时能在
//! `crates/bbkemu-vita/assets/cjk16.bin` 里找到；`scripts/gen-cjk-font.py`
//! 会扫描本目录所有 `.rs` 源码里的非 ASCII 字符，所以只要文案写进源码，
//! 重新生成字库时就会自动补上字形。

use bbkemu_core::input::BbkKey;

/// 程序名（品牌，保持原样）。
pub const APP_NAME: &str = "步步高模拟器";

/// 暂停中标题。
pub const APP_NAME_PAUSED: &str = "步步高模拟器 - 暂停";

/// 设置页标题。
pub const SETTINGS_TITLE: &str = "设置";

/// 文件浏览器里返回上级目录的条目。
pub const ENTRY_PARENT: &str = "..  上级目录";

/// 游戏目录里没有 .gam 文件时的提示。
pub const NO_GAMES: &str = "(该目录没有 .gam 游戏文件)";

/// 软键盘界面的页脚。
pub const KEYBOARD_FOOTER: &str = "SELECT: 显示/隐藏键盘";

/// 设置页页脚。
pub const SETTINGS_HINT: &str = "上下:选择  左右:修改  ×:确认  ○:返回";

/// 存读档、载入等瞬时提示。
pub const MSG_LOADED: &str = "已载入";
pub const MSG_EXITED: &str = "游戏已退出";
pub const MSG_RESTARTED: &str = "已重新开始";
pub const MSG_NO_GAME: &str = "尚未载入游戏";

/// 游戏列表页脚：操作提示 + 实时帧率。
pub fn menu_hint(fps: f64) -> String {
    format!("×:打开  ○:关闭  △:设置  {fps:.0} 帧/秒")
}

/// 开机横幅：版本号 + 两个常用快捷键。
pub fn banner(version: &str) -> String {
    format!("{version}   按 START 打开菜单   SELECT 切换键盘")
}

/// 「开 / 关」。
pub fn on_off(value: bool) -> &'static str {
    if value {
        "开"
    } else {
        "关"
    }
}

/// 倍速显示，如 `1x` → `1倍`。
pub fn rate(value: f32) -> String {
    format!("{value}倍")
}

/// 缩放倍数显示，如 `5` → `5倍`。
pub fn scale(value: u32) -> String {
    format!("{value}倍")
}

/// 屏幕方向。
pub fn screen(landscape: bool) -> &'static str {
    if landscape {
        "横屏"
    } else {
        "竖屏"
    }
}

/// 按键重复间隔；0 表示关闭。
pub fn key_repeat(ms: u64) -> String {
    if ms == 0 {
        "关".to_string()
    } else {
        format!("{ms} 毫秒")
    }
}

/// 读取到的作弊码条数。
pub fn cheat_count(n: usize) -> String {
    format!("作弊码 {n} 条")
}

/// 读取游戏文件失败的提示。
pub fn read_failed(err: &str) -> String {
    format!("读取失败: {err}")
}

/// GAM 文件格式不对的提示。
pub fn bad_gam(err: &str) -> String {
    format!("游戏文件格式错误: {err}")
}

/// 核心拒绝载入游戏的提示。
pub fn load_failed(err: &str) -> String {
    format!("载入游戏失败: {err}")
}

/// 触屏软键盘上的按键名。
///
/// 字母、数字保持按键上的原始字符（它们本来就是英文字母），其余功能键
/// 一律用机器上印的中文/中文缩写，和真机丝印一致。
pub fn key_label(key: BbkKey) -> &'static str {
    match key {
        BbkKey::OnOff => "开关",
        BbkKey::HomeMenu => "菜单",
        BbkKey::EcSj => "双解",
        BbkKey::EcSw => "同反",
        BbkKey::Ce => "清除",
        BbkKey::Dlg => "对话",
        BbkKey::Download => "下载",
        BbkKey::Spk => "发音",
        BbkKey::Input => "输入",
        BbkKey::Zy => "中英",
        BbkKey::Help => "帮助",
        BbkKey::Search => "查找",
        BbkKey::Insert => "插入",
        BbkKey::Modify => "修改",
        BbkKey::Del => "删除",
        BbkKey::Exit => "退出",
        BbkKey::Enter => "回车",
        BbkKey::Up => "上",
        BbkKey::Down => "下",
        BbkKey::Left => "左",
        BbkKey::Right => "右",
        BbkKey::PgUp => "上页",
        BbkKey::PgDn => "下页",
        BbkKey::Space => "空格",
        // 字母与数字沿用按键字符。
        other => other.name(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cjk_font;

    /// 每一条界面文案的每个非 ASCII 字符都必须有字形，否则屏幕上会出现
    /// 双横线占位符。
    #[test]
    fn every_ui_string_has_a_glyph() {
        let mut samples: Vec<String> = vec![
            APP_NAME.to_string(),
            APP_NAME_PAUSED.to_string(),
            SETTINGS_TITLE.to_string(),
            ENTRY_PARENT.to_string(),
            NO_GAMES.to_string(),
            KEYBOARD_FOOTER.to_string(),
            SETTINGS_HINT.to_string(),
            MSG_LOADED.to_string(),
            MSG_EXITED.to_string(),
            MSG_RESTARTED.to_string(),
            MSG_NO_GAME.to_string(),
            menu_hint(60.0),
            banner("BBKEMU V0.20"),
            on_off(true).to_string(),
            rate(1.5),
            scale(5),
            screen(true).to_string(),
            screen(false).to_string(),
            key_repeat(0),
            key_repeat(120),
            cheat_count(3),
            read_failed("x"),
            bad_gam("x"),
            load_failed("x"),
        ];
        for key in [
            BbkKey::OnOff,
            BbkKey::HomeMenu,
            BbkKey::EcSj,
            BbkKey::EcSw,
            BbkKey::Ce,
            BbkKey::Dlg,
            BbkKey::Download,
            BbkKey::Spk,
            BbkKey::Input,
            BbkKey::Zy,
            BbkKey::Help,
            BbkKey::Search,
            BbkKey::Insert,
            BbkKey::Modify,
            BbkKey::Del,
            BbkKey::Exit,
            BbkKey::Enter,
            BbkKey::Up,
            BbkKey::Down,
            BbkKey::Left,
            BbkKey::Right,
            BbkKey::PgUp,
            BbkKey::PgDn,
            BbkKey::Space,
        ] {
            samples.push(key_label(key).to_string());
        }

        let mut missing: Vec<String> = Vec::new();
        for text in &samples {
            for c in text.chars() {
                if c.is_ascii() {
                    continue;
                }
                if cjk_font::glyph(c).is_none() {
                    missing.push(format!("{c} ({text})"));
                }
            }
        }
        assert!(missing.is_empty(), "字符缺字形: {missing:?}");
    }

    /// 功能键必须是中文；字母数字保持原样。
    #[test]
    fn function_keys_are_chinese_but_letters_stay() {
        for key in [
            BbkKey::OnOff,
            BbkKey::HomeMenu,
            BbkKey::EcSj,
            BbkKey::EcSw,
            BbkKey::Ce,
            BbkKey::Dlg,
            BbkKey::Download,
            BbkKey::Spk,
            BbkKey::Input,
            BbkKey::Zy,
            BbkKey::Help,
            BbkKey::Search,
            BbkKey::Insert,
            BbkKey::Modify,
            BbkKey::Del,
            BbkKey::Exit,
            BbkKey::Enter,
            BbkKey::Up,
            BbkKey::Down,
            BbkKey::Left,
            BbkKey::Right,
            BbkKey::PgUp,
            BbkKey::PgDn,
            BbkKey::Space,
        ] {
            let label = key_label(key);
            assert!(
                label.chars().any(|c| !c.is_ascii()),
                "功能键 {} 没有汉化: {label:?}",
                key.name()
            );
        }
        assert_eq!(key_label(BbkKey::A), "A");
        assert_eq!(key_label(BbkKey::Key5), "5");
    }
}
