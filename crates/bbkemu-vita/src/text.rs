//! 界面文案。
#![allow(dead_code)]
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
/// 最后三项是动作行（退出游戏 / 重新开始游戏 / 返回），不取值。
pub const SETTING_DESCS: [&str; 16] = [
    "整数倍放大液晶屏，上限由屏幕方向决定。倍数越大，画面占的地方越多。",
    "液晶屏的配色。灰、绿、蓝、黄四套取自真机与实拍照片的取色。",
    "界面的皮肤。甲板是经典的深色仪表盘，纸面是浅色印刷风，磷光复刻机器的荧光屏，极光是柔和的冷色玻璃。只改菜单，不影响游戏画面。",
    "液晶缓释余晖强度。连续光学曲线配合帧内多扫采样，消除清屏闪烁并呈现柔和拖影。",
    "横屏把画面侧放九十度，贴合掌机的握法；竖屏保留机器的原始朝向。",
    "放大时像素边缘的处理。柔和对边界做亚像素过渡，锐利保留纯方块，点阵模拟真机像素暗缝。",
    "原版保留真机直扫采样；虚拟双缓冲整帧绘完同步上屏，零白闪无撕裂。",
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

/// 软键盘界面的页脚与步步高朗文 4988 机壳标签。
pub const KEYBOARD_FOOTER: &str = "SELECT: 显示/隐藏键盘";
pub const KEYBOARD_BRAND: &str = "步步高 朗文4988";
pub const KEYBOARD_SUBTITLE: &str = "电子词典键盘";
pub const KEYBOARD_HIDE_HINT: &str = "SELECT 隐藏键盘";
pub const KEYBOARD_MENU_HINT: &str = "START 菜单";
pub const KEYBOARD_LEFT_TITLE: &str = "词典功能";
pub const KEYBOARD_RIGHT_TITLE: &str = "编辑翻页";

/// 设置页页脚。
pub const SETTINGS_HINT: &str = "上下 选择   左右 修改   × 确认   ○ 返回";

/// 存读档、载入等瞬时提示。
pub const MSG_LOADED: &str = "已载入";
pub const MSG_EXITED: &str = "游戏已退出";
pub const MSG_CPU_FAULT: &str = "程序异常中止，已保留原自动存档";
pub const MSG_RESTARTED: &str = "已重新开始";
pub const MSG_NO_GAME: &str = "尚未载入游戏";
/// 步步高原机 0x00..=0x03（开关/菜单/双解/同反）会令 E.BIN 强退当前游戏。
pub const MSG_OS_KEY_BLOCKED: &str = "原机系统键已关闭，不会退出游戏";
/// 存档页里「保存」被拒绝的原因：游戏已经自己结束（BRK），没有可快照的机器状态。
pub const MSG_GAME_OVER: &str = "游戏已结束，无法存档";
/// 存档页能打开，但当前运行的机器不是这一栏对应的游戏。
pub const MSG_SAVE_NEEDS_GAME: &str = "先启动这个游戏才能存档";

/// 存档页的标题与页脚。
pub const SAVE_TITLE: &str = "存档";
pub const SAVE_HINT: &str = "上下 选择   × 执行   ○ 返回";
/// 存档页两张卡片的标题（设置页用的是「全部选项」「选项说明」）。
pub const SAVE_LIST_TITLE: &str = "存档槽位";
pub const SAVE_DETAIL_TITLE: &str = "说明";

/// 存档页动作行的按钮文字。
pub const BTN_SAVE: &str = "保存";
pub const BTN_LOAD: &str = "读取";
pub const BTN_BACK: &str = "返回";
pub const BTN_BACK_LIST: &str = "返回列表";

/// 槽位行标题：空槽位写「存入」，已有存档写「覆盖」，让破坏性动作不藏起来。
pub fn save_row_label(slot: usize, occupied: bool) -> String {
    if occupied {
        format!("覆盖槽位 {slot}")
    } else {
        format!("存入槽位 {slot}")
    }
}

/// 读取槽位行标题。
pub fn load_row_label(slot: usize) -> String {
    format!("读取槽位 {slot}")
}

/// 保存动作的说明。
pub fn save_row_desc(slot: usize, size: Option<u64>, can_save: bool) -> String {
    if !can_save {
        return "存档要写入正在运行的那台机器。先按 × 启动这个游戏，再回到这里保存。".to_string();
    }
    match size {
        Some(bytes) => format!(
            "把当前进度写进槽位 {slot}，覆盖那里原有的存档（{}）。",
            file_size(bytes)
        ),
        None => format!("把当前进度写进槽位 {slot}。这个槽位现在是空的。"),
    }
}

/// 读取动作的说明。
pub fn load_row_desc(slot: usize, size: Option<u64>, running: bool) -> String {
    match size {
        Some(bytes) => format!(
            "从槽位 {slot} 恢复进度（{}）。{}当前未保存的进度会丢失。",
            file_size(bytes),
            load_starts_game_note(running)
        ),
        None => format!("槽位 {slot} 还没有存档。"),
    }
}


/// 读取动作在游戏没运行时多出来的一句：读档会顺手把游戏启动起来。
pub fn load_starts_game_note(running: bool) -> &'static str {
    if running {
        ""
    } else {
        "这个游戏还没在运行，读取会先把它启动起来。"
    }
}

/// 存档页最后一行（回到列表）的说明。
pub const SAVE_BACK_DESC: &str = "回到游戏列表。游戏仍保持暂停，按 START 继续。";

/// 槽位写入成功。
pub fn saved_message(slot: usize) -> String {
    format!("已存入槽位 {slot}")
}

/// 槽位读取成功。
pub fn loaded_message(slot: usize) -> String {
    format!("已读取槽位 {slot}")
}

/// 读取一个空槽位。
pub fn empty_slot_message(slot: usize) -> String {
    format!("槽位 {slot} 没有存档")
}

/// 槽位上已存在的存档大小，写进列表页信息栏。
pub fn slot_size_label(size: Option<u64>) -> String {
    match size {
        Some(bytes) => file_size(bytes),
        None => "空".to_string(),
    }
}

/// 游戏列表页脚：操作提示 + 实时帧率。
///
/// 只有游戏正在运行时才提「□ 存档」：没有游戏时那一页什么也做不了，
/// 提示反而会让人以为能读档。
pub fn menu_hint(fps: f64) -> String {
    format!("× 启动   □ 存档   △ 设置   L/R 翻页   {fps:.0} 帧/秒")
}

/// 主页与子页标题、副标签及状态徽章（Deck 3）。
pub const HOME_TITLE: &str = "步步高游戏库";
pub const HOME_SUBTAG: &str = "ux0:/data/bbkemu/games";
pub const SETTINGS_SUBTAG: &str = "显示 · 核心 · 输入";
pub const SAVE_SUBTAG_SUFFIX: &str = "独立快照";
pub const BADGE_RUNNING: &str = "运行中";
pub const BADGE_SAVED: &str = "已存";
pub const BADGE_FREE: &str = "空闲";
pub const STATUS_SUSPENDED: &str = "内存挂起中";
pub const STATUS_READY: &str = "待机就绪";
pub const NOTE_RUNNING: &str = "已加载在内存，按×继续游玩";
pub const NOTE_READY: &str = "按×启动游戏，按□管理即时存档";
pub const SLOT_MATRIX_TITLE: &str = "即时快照槽位";
pub const SLOT_HAS_DATA: &str = "有档";
pub const SLOT_EMPTY_SHORT: &str = "空";
pub const SRAM_SYNCED: &str = "SRAM 84KB 已存";
pub const SRAM_NONE: &str = "SRAM 无记录";
pub const SRAM_GUARD_LABEL: &str = "84KB 电池 SRAM";
pub const SRAM_GUARD_ACTIVE: &str = "崩溃安全保护已启用";
pub const CARD_RAW_FILE: &str = "原始文件名";
pub const CARD_FILE_SIZE: &str = "卡带体积";
pub const CARD_DISPLAY_PRESET: &str = "显示预设";
pub const CARD_FIRMWARE_DIR: &str = "固件目录";
pub const FILTER_SUFFIX: &str = "滤镜";

/// 软键盘右上快捷区与全屏底栏提示词。
pub const KBD_TOUCH_DIRECT: &str = "触屏直按";
pub const KBD_RUNNING_SUFFIX: &str = "运行中";
pub const KBD_SHORT_HIDE: &str = "隐藏键盘";
pub const KBD_SHORT_MENU: &str = "菜单";
pub const KBD_SHORT_SAVE: &str = "即时存档";
pub const KBD_SHORT_PERF: &str = "帧率窗";
pub const FULL_HINT_KBD: &str = "展开软键盘";
pub const FULL_HINT_SAVE: &str = "即时存档";
pub const FULL_HINT_PERF: &str = "性能浮窗";
pub const FULL_HINT_MENU: &str = "系统菜单";
pub const HINT_NAV_SELECT: &str = "选择游戏";
pub const HINT_PAGE: &str = "翻页";
pub const HINT_SOFT_KBD: &str = "软键盘";
pub const HINT_PICK_SLOT: &str = "选择槽位";
pub const HINT_BACK_LIST: &str = "返回列表";
pub const HINT_STEP_OPT: &str = "切换项/改值";
pub const HEADER_SETTINGS_NOTE: &str = "改动即时生效并同步 config.txt";
pub const SAVE_PREVIEW_TITLE: &str = "当前机器画面预览";
pub const SAVE_SLOT_PREVIEW_TITLE: &str = "当前槽位画面预览";

/// 卡片式存档页文案。
pub const SAVE_AUTO_TITLE: &str = "自动快照槽";
pub const SAVE_AUTO_BADGE: &str = "自动保护";
pub const SAVE_AUTO_SUB: &str = "切换游戏或返回菜单时自动更新";
pub const SAVE_AUTO_EMPTY_SUB: &str = "尚未生成自动快照";
pub const SAVE_AUTO_NOTE: &str = "系统托管";
pub const SAVE_MANUAL_NOTE: &str = "支持读写";
pub const SAVE_AUTO_DESC: &str = "退出程序、切换卡带或待机休眠前自动保存完整 2 MiB 闪存、32 KiB 内存与处理器现场。";
pub const SAVE_SLOT_OCC_SUB: &str = "已存独立快照";
pub const SAVE_SLOT_EMPTY_SUB: &str = "尚未写入进度";
pub const SAVE_EMPTY_SIZE: &str = "空槽位";

pub fn manual_slot_title(slot: usize) -> String {
    format!("手动存档槽 {slot}")
}

pub fn manual_slot_badge(slot: usize) -> String {
    format!("槽位 {slot}")
}

pub fn manual_slot_desc(slot: usize, size: Option<u64>, can_save: bool, running_other: bool) -> String {
    match (size, can_save) {
        (Some(bytes), true) => format!(
            "独立快照文件（{}），采用四步原子写入防断电损坏。按 × 读取恢复，按 □ 覆盖写入当前进度。",
            file_size(bytes)
        ),
        (Some(bytes), false) => format!(
            "已存快照（{}）。按 × 将自动启动该游戏并恢复至此进度{}。",
            file_size(bytes),
            if running_other { "（当前运行游戏会先自动存档）" } else { "" }
        ),
        (None, true) => format!("当前槽位 {slot} 为空。按 □ 可将正在运行的游戏进度写入此槽。"),
        (None, false) => format!("当前槽位 {slot} 为空。请先按 × 启动该游戏后再写入存档。"),
    }
}

pub fn resume_game_label(title: &str) -> String {
    format!("返回 {title}")
}

/// 动作胶囊按钮文案。
pub const BTN_CONTINUE: &str = "继续游戏";
pub const BTN_SAVE_SHORT: &str = "存档";
pub const BTN_WRITE_SLOT: &str = "存入此槽";
pub const BTN_OVERWRITE_SLOT: &str = "覆盖此槽";
pub const BTN_LOAD_SLOT: &str = "读取进度";
pub const BTN_RESTART_GAME: &str = "重新开始";
pub const BTN_QUIT_GAME: &str = "结束游戏";
pub const MSG_AUTO_LOADED: &str = "已恢复自动快照";
pub const MSG_AUTO_EMPTY: &str = "自动快照槽还没有存档";
pub const MSG_AUTO_SLOT_READONLY: &str = "自动快照由系统托管，请选择手动槽位";

/// 主页两栏的标题。
pub const GAME_LIST_TITLE: &str = "游戏列表";
/// Badge after a title that already has a save (list rows).
pub const BADGE_SAVE: &str = "存";
pub const GAME_INFO_TITLE: &str = "游戏信息";

/// 右侧信息栏的字段名。
pub const FIELD_MODEL: &str = "机型";
pub const FIELD_SIZE: &str = "大小";
pub const FIELD_SAVE: &str = "存档";
pub const FIELD_PATH: &str = "位置";

/// 没有存档 / 有存档。
pub const SAVE_PRESENT: &str = "有";
pub const SAVE_MISSING: &str = "无";
/// 信息栏「存档」一栏里各来源的名字。
pub const SAVE_AUTO: &str = "自动";
pub const SAVE_BATTERY: &str = "电池";

/// 「存档」一栏的内容：列出真正存在的槽位。
///
/// 自动槽是游戏结束时写的那份，手动槽是菜单里存的三个。电池存档不是槽位，
/// 所以只在没有任何快照时才单独出现——否则每个玩过的游戏都会变成
/// 「自动、电池」，那一行就没有信息量了。
pub fn save_slots_label(auto: bool, manual: [bool; 3], battery: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if auto {
        parts.push(SAVE_AUTO.to_string());
    }
    for (i, filled) in manual.iter().enumerate() {
        if *filled {
            parts.push(format!("{} {}", SAVE_SLOT, i + 1));
        }
    }
    if parts.is_empty() {
        return if battery { SAVE_BATTERY } else { SAVE_MISSING }.to_string();
    }
    parts.join("、")
}

/// 槽位前缀，配合序号显示成「槽 1」。
pub const SAVE_SLOT: &str = "槽";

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
        1 => 10,
        2 => 20,
        _ => 34,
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
    format!("{version}   START 菜单   □ 存档   SELECT 键盘")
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
            KEYBOARD_BRAND.to_string(),
            KEYBOARD_SUBTITLE.to_string(),
            KEYBOARD_HIDE_HINT.to_string(),
            KEYBOARD_MENU_HINT.to_string(),
            KEYBOARD_LEFT_TITLE.to_string(),
            KEYBOARD_RIGHT_TITLE.to_string(),
            SETTINGS_HINT.to_string(),
            MSG_LOADED.to_string(),
            MSG_EXITED.to_string(),
            MSG_CPU_FAULT.to_string(),
            MSG_RESTARTED.to_string(),
            MSG_NO_GAME.to_string(),
            MSG_OS_KEY_BLOCKED.to_string(),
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
            // 存档页：槽位文案带数字，保存/覆盖/空三种状态都要有字形。
            SAVE_TITLE.to_string(),
            SAVE_HINT.to_string(),
            BTN_SAVE.to_string(),
            BTN_LOAD.to_string(),
            BTN_BACK.to_string(),
            BTN_BACK_LIST.to_string(),
            SAVE_BACK_DESC.to_string(),
            MSG_GAME_OVER.to_string(),
            save_row_label(1, true),
            save_row_label(2, false),
            load_row_label(3),
            save_row_desc(1, Some(2_130_132), true),
            save_row_desc(2, None, true),
            save_row_desc(3, None, false),
            load_row_desc(1, Some(2_130_132), true),
            load_row_desc(2, None, true),
            // 「存档」一栏：没有、只有电池、自动槽、三个手动槽。
            save_slots_label(false, [false; 3], false),
            save_slots_label(false, [false; 3], true),
            save_slots_label(true, [false; 3], true),
            save_slots_label(true, [true, false, true], true),
            load_row_desc(3, None, false),
            MSG_SAVE_NEEDS_GAME.to_string(),
            load_starts_game_note(false).to_string(),
            saved_message(1),
            loaded_message(2),
            empty_slot_message(3),
            slot_size_label(Some(2_130_132)),
            slot_size_label(None),
            HOME_TITLE.to_string(),
            HOME_SUBTAG.to_string(),
            SETTINGS_SUBTAG.to_string(),
            SAVE_SUBTAG_SUFFIX.to_string(),
            BADGE_RUNNING.to_string(),
            BADGE_SAVED.to_string(),
            BADGE_FREE.to_string(),
            STATUS_SUSPENDED.to_string(),
            STATUS_READY.to_string(),
            NOTE_RUNNING.to_string(),
            NOTE_READY.to_string(),
            SLOT_MATRIX_TITLE.to_string(),
            SLOT_HAS_DATA.to_string(),
            SLOT_EMPTY_SHORT.to_string(),
            SRAM_SYNCED.to_string(),
            SRAM_NONE.to_string(),
            SRAM_GUARD_LABEL.to_string(),
            SRAM_GUARD_ACTIVE.to_string(),
            CARD_RAW_FILE.to_string(),
            CARD_FILE_SIZE.to_string(),
            CARD_DISPLAY_PRESET.to_string(),
            CARD_FIRMWARE_DIR.to_string(),
            FILTER_SUFFIX.to_string(),
            KBD_TOUCH_DIRECT.to_string(),
            KBD_RUNNING_SUFFIX.to_string(),
            KBD_SHORT_HIDE.to_string(),
            KBD_SHORT_MENU.to_string(),
            KBD_SHORT_SAVE.to_string(),
            KBD_SHORT_PERF.to_string(),
            FULL_HINT_KBD.to_string(),
            FULL_HINT_SAVE.to_string(),
            FULL_HINT_PERF.to_string(),
            FULL_HINT_MENU.to_string(),
            HINT_NAV_SELECT.to_string(),
            HINT_PAGE.to_string(),
            HINT_SOFT_KBD.to_string(),
            HINT_PICK_SLOT.to_string(),
            HINT_BACK_LIST.to_string(),
            HINT_STEP_OPT.to_string(),
            HEADER_SETTINGS_NOTE.to_string(),
            SAVE_PREVIEW_TITLE.to_string(),
            SAVE_SLOT_PREVIEW_TITLE.to_string(),
            SAVE_AUTO_TITLE.to_string(),
            SAVE_AUTO_BADGE.to_string(),
            SAVE_AUTO_SUB.to_string(),
            SAVE_AUTO_EMPTY_SUB.to_string(),
            SAVE_AUTO_NOTE.to_string(),
            SAVE_MANUAL_NOTE.to_string(),
            SAVE_AUTO_DESC.to_string(),
            SAVE_SLOT_OCC_SUB.to_string(),
            SAVE_SLOT_EMPTY_SUB.to_string(),
            SAVE_EMPTY_SIZE.to_string(),
            manual_slot_title(1),
            manual_slot_badge(2),
            manual_slot_desc(1, Some(2_100_000), true, false),
            manual_slot_desc(2, Some(2_100_000), false, true),
            manual_slot_desc(3, None, true, false),
            manual_slot_desc(3, None, false, false),
            resume_game_label("魔塔"),
            BTN_CONTINUE.to_string(),
            BTN_SAVE_SHORT.to_string(),
            BTN_WRITE_SLOT.to_string(),
            BTN_OVERWRITE_SLOT.to_string(),
            BTN_LOAD_SLOT.to_string(),
            BTN_RESTART_GAME.to_string(),
            BTN_QUIT_GAME.to_string(),
            MSG_AUTO_LOADED.to_string(),
            MSG_AUTO_EMPTY.to_string(),
            MSG_AUTO_SLOT_READONLY.to_string(),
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
    /// 「存档」一栏报的是真正存在的槽位：自动槽、三个手动槽，以及只写了
    /// 电池存档的老游戏。列表徽标和这一栏来自同一次探测，不该互相矛盾。
    #[test]
    fn save_field_names_the_slots_that_exist() {
        assert_eq!(save_slots_label(false, [false; 3], false), SAVE_MISSING);
        assert_eq!(save_slots_label(false, [false; 3], true), SAVE_BATTERY);
        assert_eq!(save_slots_label(true, [false; 3], false), "自动");
        assert_eq!(save_slots_label(false, [true, false, false], false), "槽 1");
        assert_eq!(save_slots_label(true, [true, false, true], true), "自动、槽 1、槽 3");
        // 电池存档永远排在槽位之后，且不会单独和槽位并列。
        assert_eq!(save_slots_label(false, [false, true, false], true), "槽 2");
    }

}
