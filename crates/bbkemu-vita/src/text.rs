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
/// 左栏（选项列表）的卡片标题。
pub const SETTINGS_CARD_TITLE: &str = "全部选项";
/// 右栏（详细说明）的卡片标题。
pub const SETTINGS_DETAIL_TITLE: &str = "选项说明";
/// 右栏里那排候选值上方的标签。
pub const SETTINGS_VALUES_TITLE: &str = "可选值";

/// 每个设置项的说明，序号与 `lib.rs` 的 `SET_*` 常量一致；
/// 最后两项是动作行（重新开始游戏 / 返回），不取值。
pub const SETTING_DESCS: [&str; 14] = [
    "整数倍放大液晶屏，上限由屏幕方向决定。倍数越大，画面占的地方越多。",
    "液晶屏的配色。灰、绿、蓝、黄四套取自真机与实拍照片的取色。",
    "液晶余晖的强度。越大越接近真机的拖影，开销也略高。",
    "横屏把画面侧放九十度，贴合掌机的握法；竖屏保留机器的原始朝向。",
    "放大时像素边缘的处理。锐利是纯方块，点阵加一圈暗缝模拟像素栅格。",
    "选择模拟的机型。自动会按是否找到 4988 的系统 ROM 来决定。",
    "模拟 CPU 的时钟倍率。调快可以快进慢节奏的过场，调慢更容易操作。",
    "定时器的时钟倍率。与主频分开调节，用来对齐游戏里的计时。",
    "按住方向键时的重复间隔。关闭后一次按下只触发一次。",
    "启动游戏时是否载入同名的 .cht 作弊码文件。",
    "进入游戏后是否自动弹出屏幕软键盘。",
    "结束当前游戏，回到游戏列表。进度会先写进存档。",
    "重新载入当前游戏，未保存的进度会丢失。",
    "回到游戏列表。设置改动已经即时保存。",
];

/// 文件浏览器里返回上级目录的条目。
pub const ENTRY_PARENT: &str = "..  上级目录";

/// 游戏目录里没有 .gam 文件时的提示。
pub const NO_GAMES: &str = "(该目录没有 .gam 游戏文件)";

/// 软键盘界面的页脚。
pub const KEYBOARD_FOOTER: &str = "SELECT: 显示/隐藏键盘";

/// 设置页页脚。
pub const SETTINGS_HINT: &str = "上下 选择   左右 修改   × 确认   ○ 返回";

/// 存读档、载入等瞬时提示。
pub const MSG_LOADED: &str = "已载入";
pub const MSG_EXITED: &str = "游戏已退出";
pub const MSG_RESTARTED: &str = "已重新开始";
pub const MSG_NO_GAME: &str = "尚未载入游戏";

/// 游戏列表页脚：操作提示 + 实时帧率。
pub fn menu_hint(fps: f64) -> String {
    format!("× 启动   △ 设置   L/R 翻页   {fps:.0} 帧/秒")
}

/// 主页两栏的标题。
pub const GAME_LIST_TITLE: &str = "游戏列表";
pub const GAME_INFO_TITLE: &str = "游戏信息";

/// 右侧信息栏的字段名。
pub const FIELD_MODEL: &str = "机型";
pub const FIELD_SIZE: &str = "大小";
pub const FIELD_SAVE: &str = "存档";
pub const FIELD_PATH: &str = "位置";

/// 没有存档 / 有存档。
pub const SAVE_PRESENT: &str = "有";
pub const SAVE_MISSING: &str = "无";

/// 信息栏底部的两个按钮。
pub const BTN_START: &str = "启动游戏";
pub const BTN_SETTINGS: &str = "设置";
pub const BTN_OPEN: &str = "进入目录";

/// 列表为空或没有选中游戏时，信息栏的占位文案。
pub const INFO_EMPTY: &str = "选择一个游戏，× 启动";
pub const INFO_DIR: &str = "目录";

/// 设置页页脚改成与主页一致的按键写法。
pub fn settings_hint() -> &'static str {
    SETTINGS_HINT
}

/// 残影强度名称。
pub fn ghost_level(level: u8) -> &'static str {
    match level {
        0 => "关",
        1 => "弱",
        2 => "中",
        _ => "强",
    }
}

/// 残影强度对应的淡化时长（60Hz 帧数），供核心使用。
pub fn ghost_frames(level: u8) -> u8 {
    match level {
        0 => 0,
        1 => 12,
        2 => 22,
        _ => 36,
    }
}

/// 字节数 → `304.9 KB`。
pub fn file_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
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
            SETTINGS_CARD_TITLE.to_string(),
            SETTINGS_DETAIL_TITLE.to_string(),
            SETTINGS_VALUES_TITLE.to_string(),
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
            GAME_LIST_TITLE.to_string(),
            GAME_INFO_TITLE.to_string(),
            FIELD_MODEL.to_string(),
            FIELD_SIZE.to_string(),
            FIELD_SAVE.to_string(),
            FIELD_PATH.to_string(),
            SAVE_PRESENT.to_string(),
            SAVE_MISSING.to_string(),
            BTN_START.to_string(),
            BTN_SETTINGS.to_string(),
            BTN_OPEN.to_string(),
            INFO_EMPTY.to_string(),
            INFO_DIR.to_string(),
            settings_hint().to_string(),
            file_size(304_900),
            file_size(1_500_000),
            ghost_level(0).to_string(),
            ghost_level(1).to_string(),
            ghost_level(2).to_string(),
            ghost_level(3).to_string(),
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
        for desc in SETTING_DESCS {
            samples.push(desc.to_string());
        }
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
        for desc in SETTING_DESCS {
            samples.push(desc.to_string());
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
