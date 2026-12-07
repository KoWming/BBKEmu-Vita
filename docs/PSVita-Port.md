# BBKEmu PS Vita 移植架构与工程技术说明

本文档记录 `crates/bbkemu-vita`（及配套 `crates/bbkemu-core` 性能优化）在 PS Vita 平台上的核心架构设计、渲染防闪策略、存档可靠性保障与工具链注意事项。

> 本移植工程及相关说明文档由 AI 辅助完成开发与整理，上游基础项目参见 [AloysHF/BBKEmu](https://github.com/AloysHF/BBKEmu)。

---

## 1. 模块职责划分

```text
crates/bbkemu-vita/
├── Cargo.toml               # staticlib 目标（libbbkemu_vita.a），Release 开启全局 LTO 与日志编译期剥离
├── armv7-sony-vita.json     # 目标平台参考配置（构建使用 Rust 内置 tier-3 target: armv7-sony-vita-newlibeabihf）
├── assets/
│   ├── cjk16.bin            # 16×16 4-bit 抗锯齿正文中文字库（GB2312 一级字 + 界面扩展字符）
│   ├── cjk32.bin            # 32×32 4-bit 抗锯齿大标题中文字库
│   ├── latin816.bin         # 8×16 半角 ASCII 正文字库
│   └── latin1632.bin        # 16×32 半角 ASCII 标题字库
├── src/
│   ├── lib.rs               # 帧主循环、菜单状态机、流式存读档调度、无锁音频泵线程与 C ABI 导出
│   ├── vita.rs              # VitaSDK / libvita2d (sceGxm) 硬件合成器 FFI 封装，以及非 Vita 宿主测试桩
│   ├── ui.rs                # 960×544 Deck 3 界面光栅器、圆角覆盖率查找表（DISC_LUT）、触屏几何命中检测
│   ├── sprites.rs           # 预量化 256 色 PS Vita 实体按键精灵数据（○/×/△/□/L/R/START/SELECT/方向键/触屏）
│   ├── input_map.rs         # 实体按键映射与停靠式步步高朗文 4988 全 60 键触屏布局（屏蔽 0x00..=0x03 系统退出热键）
│   ├── persistence.rs       # 64 KiB 流式快照写入、4.2 KiB 头部缩略图读取、有效电池 SRAM 检测与四步原子落盘
│   ├── config.rs            # ux0:/data/bbkemu/config.txt 版本化解析与持久化
│   ├── text.rs              # 集中式中文界面文案表（带全字符字形覆盖率单元测试）
│   ├── cjk_font.rs          # 中文字形二分检索与采样
│   ├── latin_font.rs        # 半角拉丁字形检索
│   ├── cjk_data.rs          # scripts/gen-cjk-font.py 自动生成的码位索引表
│   ├── behavior_tests.rs    # 存读档、生命周期拦截、触控手势、按键连发与 CPU 异常保护回归测试
│   └── perf_tests.rs        # 增量渲染一致性校验与宿主侧分段耗时基准测试
└── vita/
    ├── main.c               # 1 MiB 主线程栈与 64 MiB libc 堆声明，驱动 start -> frame -> shutdown
    ├── abi_check.c          # 编译期 _Static_assert 校验 Rust repr(C) 结构体与 VitaSDK 头文件字节级一致
    ├── Makefile             # 链接 libvita2d / Sce* 桩库、生成安全 eboot.bin 并打包 BBKEmu-Vita-<版本>.vpk
    └── assets/sce_sys/      # 符合真机安装器要求的 8-bit 索引色 PNG-8 LiveArea 素材与 template.xml
```

---

## 2. 模拟器视窗防屏闪与 GPU 硬件合成管线

步步高 6502 游戏直接在单缓冲显存 `ram[0x0400..0x1000]`（首字节由 `ram[0x1000]` 镜像）上执行「清屏 → 画背景地图 → 画人物/文字」。在复杂 RPG 场景中，一轮重绘往往耗时 `80,000～170,000` 周期（跨越 1.5～2.5 个 60Hz 帧），若在固定 `66,666` 周期边界直接取样显存，极易采到刚清屏后的全白帧或半截地图。

为此，模拟器采用三级协同刷新机制：

1. **`SYSCON` Halt 同步帧锁存（`latched_vram`）**
   - 步步高 OS 在完成整帧绘制等待按键或定时器中断时，会将 `SYSCON`（`ram[0x0200]`）第 3 位置 1 进入 Halt。
   - `Emulator::run_frame` 在客体置位 Halt 的精确周期锁存干净显存，并在随后最多 2 个未 Halt 的重绘帧（`≤ 33 ms`）内维持输出该完整画面，直到新画面绘制完毕再次进入 Halt 时原子切换。
   - 若某款动作游戏连续超过 2 帧完全不调用 Halt，锁存自动释放并平滑切换至帧内 4 切片占空比模式，不引入额外输入延迟。
2. **帧内 4 切片占空比与光学余晖 LUT**
   - 在 `1/4、2/4、3/4、4/4` 帧周期处记录子帧显存切片，即使在非 Halt 紧循环或 `残影 = 关`（`duty >= 2` 判定）下也能滤除瞬时清屏闪烁。
   - 开启残影时，使用 1024 阶预计算 Hermite S 曲线与 Gamma-2.0 线性光混合查找表驱动点亮（快速起墨）与熄灭（柔和拖尾）。
3. **`sceGxm` 三缓冲纹理合成（`GpuDisplay`）**
   - 游戏进行中每帧仅向 `160×160` RGB565 环形纹理上传发生变化的 `159×96` 液晶画面（约 `30.5 KiB`，画面静止时上传 `0 B`），由 SGX543MP4 硬件放大并叠绘边框、停靠键盘背景、底栏、HUD 与带 Alpha 抗锯齿边缘的即时提示胶囊（`toast_tex`）。
   - 菜单开启且状态未变时，通过 `menu_scene_key` 直接复用已上传的 `ui_tex`，跳过整屏软件光栅化与 `2.09 MB` 纹理传输。

---

## 3. 存档可靠性与生命周期保护

1. **流式零拷贝序列化**：`Emulator::write_save_state` 通过借用式 `SaveStateRef` 配合 `64 KiB` `BufWriter` 直接写入临时文件，省去每次存档 `~4.2 MiB` 的峰值堆内存拷贝，同时生成的 `BBKSNP\0\0` 数据流与 `SaveState::to_bytes` 逐字节一致。
2. **四步防断电原子替换**：所有存档统一执行 `写入并 sync_all 至 <path>.tmp → 原文件移至 <path>.bak → <path>.tmp 重命名为 <path> → 清理 <path>.bak`。即使在 Vita newlib `rename`（内部先删除后改名）中途断电，下次启动也能自动从 `.bak` 无损恢复。
3. **有效电池 SRAM 识别**：未写入过的 NOR Flash 扇区全为 `0xFF`。`sram_has_content` 仅在至少一个字节非 `0xFF` 时才落盘并标记「已存」，避免进入游戏后未存档直接按「退出」（`BRK`）在列表上误标「已存」。
4. **正常退出与 CPU 异常隔离**：核心通过 `StopReason` 严格区分客体正常 `BRK` 退出（清空过期的 `AUTO` 快照）与非法操作码停机 `CpuFault`（保留磁盘上原有的有效 `AUTO` 快照不被破坏，并提示用户）。
5. **系统事件全覆盖**：同时监听 `ScePower` 待机回调、`SCE_CTRL_INTERCEPTED`（PS 键拦截）、`_sceAppMgrGetAppState` 系统界面覆盖状态以及 `SCE_APPMGR_SYSTEMEVENT_ON_DEACTIVATE / REQUEST_QUIT`，确保玩家按 PS 键划掉气泡前已完成自动快照落盘。

---

## 4. 构建与链接关键注意事项

1. **禁止在 `Makefile` 中启用 `--gc-sections`**
   - `rustc` 会将短字符串常量放入 `SHF_MERGE | SHF_STRINGS` 段并通过只读表间接引用；VitaSDK 的链接器在 `-Wl,-q` 重定位模式下开启 `--gc-sections` 会误判并静默丢弃部分 2 字中文常量（如设置项标签）。保留完整静态库仅增加约 `140 KiB` 体积，运行时零开销。
2. **`.init_array` 段地址偏移（`-Wl,--section-start=.init_array=0x81200000`）**
   - `vita-elf-create` 需要在第一个段末尾追加约 `1.8 KiB` 的 SCE 模块信息，固定 `.init_array` 起始地址可预留充足段间余量，避免 `.rodata` 增长后与 RW 段发生重叠报错。
3. **LiveArea 素材必须为 8-bit 索引色 PNG（Colour Type 3）**
   - PS Vita 真机安装器在校验 24/32-bit 真彩色 PNG 时会直接报 `0x8010113D` 拒绝安装（Vita3K 不报错）。所有 `sce_sys/` 图像均由 `scripts/gen-vita-assets.py` 生成并通过 `--check` 自动校验位深与调色板。
