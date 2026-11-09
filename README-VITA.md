# BBKEmu Vita 移植

BBK 步步高电子词典游戏模拟器的 PSVita 原生移植（Rust 核心直译，无 RetroArch 依赖）。

## 产物

| 文件 | 说明 |
|---|---|
| `crates/bbkemu-vita/vita/BBKE00001.vpk` | Vita 安装包（eboot.bin + param.sfo） |
| `target/armv7-sony-vita-newlibeabihf/release/libbbkemu_vita.a` | Rust 交叉编译静态库 |
| `crates/bbkemu-vita/vita/eboot.bin` | 链接后的 Vita 可执行（safe self） |

## 一键构建

```bash
# 依赖：rustup nightly + rust-src 组件；VitaSDK（默认 $HOME/vitasdk）
rustup component add rust-src
./scripts/build-vita.sh          # 可用 NIGHTLY=nightly-2026-05-28 指定工具链
```

三步流程（脚本自动执行）：

1. **交叉编译** Rust 静态库
   ```bash
   RUSTFLAGS="-Zunstable-options -Cpanic=immediate-abort" \
   cargo +nightly build --release -p bbkemu-vita \
       -Z build-std=std,panic_abort --target armv7-sony-vita-newlibeabihf
   ```
   `armv7-sony-vita-newlibeabihf` 是 Rust 官方 tier-3 target（os=vita，链 VitaSDK newlib）。
2. **链接**（`crates/bbkemu-vita/vita/`）
   ```bash
   make RUST_LIB='../../target/armv7-sony-vita-newlibeabihf/release/libbbkemu_vita.a'
   ```
   main.c 仅做进程入口 shim：`bbkemu_vita_start → frame 循环 → shutdown`。
3. **打包** `make vpk` → BBKE00001.vpk

> GNU make 无法处理含空格的路径（"DeepSeek Work"），所以 `.a` 路径只能经 `RUST_LIB=`（shell 引号在 recipe 内生效）传入，路径推导一律放在 shell 层。

## 运行时数据布局（Vita 上）

```
ux0:/data/bbkemu/
├── games/            *.gam 游戏文件
├── firmware/
│   ├── a4980/        8.BIN（字体 ROM，可选）+ E.BIN（OS ROM，可选）
│   └── a4988/        同上（放哪个模型目录即按哪个机型跑）
├── saves/sram.bin    flash 末 32KiB 存档区（进游戏/退出时自动同步）
├── saves/state.bin   完整模拟器状态（bincode，下次进同一游戏自动恢复）
└── config.txt        主题/缩放/横竖屏等
```

- **固件可选**：没有 8.BIN/E.BIN 时核心走 HLE 模式（far-call shim），大部分游戏可玩。
- 游戏 BRK 退出（机内"退出"键）会自动存档并回菜单。

## 操作

| Vita 按键 | BBK 键 |
|---|---|
| ×（Cross） | Enter |
| ○（Circle） | 退出 |
| △（Triangle） | HOME/MENU |
| □（Square） | 删除 |
| 方向键 | 上下左右 |
| L / R | PgUp / PgDn |
| SELECT | 开关触屏虚拟键盘 |
| START | 菜单（游戏列表 ⇄ 设置页） |
| START+SELECT 同按 1 秒 | 保存并退出 |
| 前触屏 | 虚拟键盘（60 键全布局，键盘可见时） |

菜单内：方向键导航，×确认，○返回，**△ 打开设置页**。

### 设置页（v0.19 起：覆盖上游全部选项）

游戏列表里按 △ 进入，改动即时生效并写回 `ux0:/data/bbkemu/config.txt`。

上游桌面版 **没有图形设置界面**，全部能力都在命令行里（官方 v1 二进制
`bbk-emu --help` 一览：`--system-dir --scale --fullscreen --model --debug
--output --frames --swap-lcd --cpu-rate --timer-rate --key-repeat-interval
--cheat --screenshot --screenshot-frames`）。Vita 没有命令行，所以这里把
**所有对用户有意义的选项**都做成了设置行：

| 设置行 | 取值 | 对应上游参数 |
|---|---|---|
| Scale | 2x–5x（上限随横竖屏自动夹紧） | `-s/--scale` |
| Theme | grey / green / blue / yellow | 无（Vita 端独有配色） |
| Ghosting | on / off（LCD 残影） | 核心 `render_lcd(ghosting)` |
| Screen | landscape（159×96 铺满）/ portrait（旋转 90°） | `--swap-lcd` |
| Model | auto / a4980 / a4988 | `-m/--model` |
| CPU speed | 0.25x … 8x（8 档） | `--cpu-rate` |
| Timer speed | 0.25x … 8x（8 档） | `--timer-rate` |
| Key repeat | off / 40 / 80 / 120 / 200 / 300 ms | `--key-repeat-interval` |
| Cheats | on / off（读取 `cheats/<游戏名>.txt`） | `--cheat` |
| Keyboard on boot | 开机自动显示虚拟键盘 | 无（Vita 端独有） |
| Restart game | 重新载入当前游戏 | 无 |
| Back | 回到游戏列表 | 无 |

`--system-dir` 在 Vita 上固定为 `ux0:/data/bbkemu/firmware/<model>/`；
`--fullscreen` 恒为真；`--output` / `--frames` / `-S/--screenshot` 是桌面
无头截图用的开发选项，Vita 端没有对应物；`--debug` 在 Vita 上改为屏内
fps 读数（菜单页脚）。

操作：上下选项，左右改值（× 也可正向改值），○ 返回列表。
**Model 修改会立即重新载入游戏**（模型在 `Emulator::new` 时确定，热切换无意义）。

### 作弊码

把金手指文件放到 `ux0:/data/bbkemu/cheats/<游戏名>.txt`（与 .gam 同名），
设置页把 Cheats 打开即生效：

```
# 每行一条；AABBCC=12 表示把 12 写到地址 AABBCC
AABBCC=12
A1B2C3=FF   # 行尾注释也支持
```

`=` 可以写成 `:`、空格或直接省略（`AABBCC12`）；开关 Cheats 会即时
增删作弊码，不需要重开游戏。

### 中文名与字库

游戏名按文件名原样显示（如 `白中传奇.gam`），不再退化成 `Game 03`。
字模在构建期由 `scripts/gen-cjk-font.py` 从 Droid Sans Fallback 生成：
GB2312 一级字（3755 字）+ 全部分发包内出现的字符 + 按钮符号，
16×16 位图，`assets/cjk16.bin` 120 KB + 查找表，已打进 eboot，运行时零依赖。

重新生成（宿主需 `python3` + `Pillow` + 该字体）：`python3 scripts/gen-cjk-font.py`

## host 侧验证（无真机也能测）

```bash
cargo test -p bbkemu-core --release          # 14 测试：fast/slow 双模式语义等价
cargo test -p bbkemu-core --release --test headless_synthetic -- --nocapture
cargo test -p bbkemu-core --release --test bench_fast_step -- --nocapture
```

- `headless_synthetic`：直写 flash 布置 JMP-self 程序，双模式各跑 60 帧 + 300 帧计时（idle 帧 ~2ms @x86，Vita 预算 16.6ms 大裕量）。
- 合成像素级验证需真实 ROM：`BBK_GAME_DIR=<目录> cargo test --release -p bbkemu-core`（默认忽略的 smoke 测试会启用）。

## 架构（新 crate）

```
crates/bbkemu-vita/
├── src/
│   ├── lib.rs       主循环/菜单/存档/音频泵（C ABI: start/frame/should_quit/shutdown）
│   ├── vita.rs      VitaSDK FFI + host stub（host 编译零依赖）
│   ├── input_map.rs 实体键映射 + 触屏 60 键虚拟键盘布局
│   ├── ui.rs        2D 叠加层（键盘/菜单/设置页/toast，8x8 ASCII + 16x16 CJK）
│   ├── cjk_font.rs  嵌入式 16×16 中文字库查询/绘制
│   ├── cjk_data.rs  自动生成的字库索引（勿手改）
│   └── config.rs    配置持久化
└── vita/            main.c shim + Makefile（链接+VPK 打包）
```

- 渲染：软件 blit 159×96 RGB565 → 960×544 ABGR（`sceDisplaySetFrameBuf`，vblank 同步），无 GPU 依赖。
- 音频：`mix_samples` 方波 → SPSC 无锁环形缓冲 → 泵线程 `sceAudioOutOutput`（44.1kHz mono 735 样本/帧）。
- 性能：`Emulator::set_fast_step(true)`（默认开）跳过调试探针、中断轮询稀疏化至每 64 指令；LCD 残影整数化混合；热路径 `#[inline]` + fat LTO + `codegen-units=1`。
