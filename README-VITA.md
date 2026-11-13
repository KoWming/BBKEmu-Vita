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

菜单内：方向键导航，×确认，○返回，**△ 打开设置页**，**L / R 按页翻（每页 10 项）**。

### 主界面（v0.21 起）

仿掌机游戏库的两栏布局：顶栏是标题、绿饰条与「第几项/总数」计数，左卡是
游戏列表（选中行蓝底 + 左侧绿条，右侧显示 `.gam` 文件大小，条目多时右缘有
滚动条），右卡是选中项的详情——大标题、机型 / 大小 / 存档 / 位置四行，
底部两个按钮「× 启动游戏」「△ 设置」。底栏是按键提示与实测帧率。

### 设置页（v0.19 起：覆盖上游全部选项）

游戏列表里按 △ 进入，改动即时生效并写回 `ux0:/data/bbkemu/config.txt`。

上游桌面版 **没有图形设置界面**，全部能力都在命令行里（官方 v1 二进制
`bbk-emu --help` 一览：`--system-dir --scale --fullscreen --model --debug
--output --frames --swap-lcd --cpu-rate --timer-rate --key-repeat-interval
--cheat --screenshot --screenshot-frames`）。Vita 没有命令行，所以这里把
**所有对用户有意义的选项**都做成了设置行：

界面文案全部为中文（v0.20 起），设置行显示如下：

| 设置行 | 取值 | 对应上游参数 |
|---|---|---|
| 缩放 | 2倍–5倍（上限随横竖屏自动夹紧） | `-s/--scale` |
| 主题 | 灰 / 绿 / 蓝 / 黄 | 无（Vita 端独有配色） |
| 残影 | 关 / 弱 / 中 / 强（12 / 22 / 36 帧的灭灯拖尾） | 核心 `render_lcd(buf, ghosting)` |
| 屏幕 | 横屏（159×96 铺满）/ 竖屏（旋转 90°） | `--swap-lcd` |
| 画面 | 锐利（默认）/ 点阵 | 无（Vita 端独有放大滤镜） |
| 机型 | 自动 / 4980 / 4988 | `-m/--model` |
| 主频 | 0.25倍 … 8倍（8 档） | `--cpu-rate` |
| 定时器 | 0.25倍 … 8倍（8 档） | `--timer-rate` |
| 按键重复 | 关 / 40 / 80 / 120 / 200 / 300 毫秒 | `--key-repeat-interval` |
| 作弊码 | 开 / 关（读取 `cheats/<游戏名>.txt`） | `--cheat` |
| 开机键盘 | 开机自动显示虚拟键盘 | 无（Vita 端独有） |
| 重新开始游戏 | 重新载入当前游戏 | 无 |
| 返回 | 回到游戏列表 | 无 |

`config.txt` 里的键名仍是英文（`scale=`、`theme=grey` …），写盘格式不变，
所以旧存档可以直接沿用。

`--system-dir` 在 Vita 上固定为 `ux0:/data/bbkemu/firmware/<model>/`；
`--fullscreen` 恒为真；`--output` / `--frames` / `-S/--screenshot` 是桌面
无头截图用的开发选项，Vita 端没有对应物；`--debug` 在 Vita 上改为屏内
fps 读数（菜单页脚）。

操作：上下选项，左右改值（× 也可正向改值），○ 返回列表。
**改「机型」会立即重新载入游戏**（模型在 `Emulator::new` 时确定，热切换无意义）。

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

### 液晶仿真与放大滤镜（v0.23 起，v0.24 重做放大）

配色按真机照片取样，不再用纯黑白/浅灰：默认「灰」是墨绿偏灰的底
`(120,140,104)` 配近黑墨 `(13,16,12)`，绿/蓝/黄三档同样按真机 LCD 的
低饱和颜料调过。RGB565→屏幕像素改为位复制展开，绿色通道原先少取一位的
错误一并修掉。

v0.23 曾把每个源像素画成「4×4 实色点 + 1 像素矩阵缝」，缝色压暗 50%。
问题很直接：**整屏被缝线压暗**，5 倍放大时一格画面有 1/5 的像素在变暗，
画面发灰、不通透。

v0.24 试过两条柔化路线（双线性插值、以及实块配 1 像素混色边），实测下来
都不行：1 bit 的黑白点阵在 5 倍放大下柔化，笔画会糊成一片、像失焦，反而不
像真机。于是 v0.25 把这两档删掉，只留两种硬边放大：

| 取值 | 做法 | host 实测（5 倍，159×96→795×480） |
|---|---|---|
| 锐利（默认） | 纯最近邻，硬边方块，只有面板配色 | 0.55–0.8 ms/帧 |
| 点阵 | 最近邻 + 暗缝网格（缝色取邻格均值的 50%） | 0.7–1.0 ms/帧 |

旧 `config.txt` 里的 `render=bilinear` / `render=soft` 仍然能读，会被当成
「锐利」，不会因为升级而丢掉配置。

面板外的机身底色只重绘 LCD 矩形之外的一圈（14 万像素），而不是整屏
52 万像素——否则每帧白写 2 MB。

### LCD 残影（v0.21 重做）

原来的模型给每个像素一个 `i8` 计数（约 20 级）并直接在 5 位 RGB565 通道上
混合，每帧跨好几个色阶，拖尾是一级级台阶。

现在每个像素有 512 级累加器，混合在 8 位线性空间做、最后才量化一次，所以
两级之间总能落到中间值；充放电再按真实液晶的非对称曲线分开：

- 点亮：`255 - (255-f)²/255`，2 帧内到满墨（新画面立刻清晰，不会"雾里淡入"）；
- 熄灭：`f²/255`，先掉得快、尾部拖得长，那是残影真正被人眼看到的形状。

推进量由实测帧间隔换算（`Lcd::set_frame_dt_us`），所以拖尾的**毫秒时长恒定**，
30 / 60 / 120 Hz 下观感一致。`ghosting-preview.png` 是一根 3 像素宽竖条扫过
面板后留下的拖尾，可以看到是连续渐变而不是色阶。

### 中文名与字库

游戏名按文件名原样显示（如 `一中传奇.gam`），不再退化成 `Game 03`；
菜单、设置页、提示条、虚拟键盘的按键名也全部是中文。

字模在构建期由 `scripts/gen-cjk-font.py` 生成，两套字体、四个文件：

| 文件 | 内容 | 规格 | 体积 |
|---|---|---|---|
| `assets/cjk16.bin` | 正文汉字 | 16×16，4 bit 覆盖度 | 473 KB |
| `assets/latin816.bin` | 正文 ASCII | 8×16 半角，4 bit | 6 KB |
| `assets/cjk32.bin` | 详情卡大标题汉字（界面用字 + 游戏名） | 32×32，4 bit | 273 KB |
| `assets/latin1632.bin` | 大标题 ASCII | 16×32，4 bit | 24 KB |

汉字覆盖 GB2312 一级字（3755 字）加源码与游戏文件名里出现的所有字符；
拉丁字母来自 DejaVu Sans Mono（正文 14 px、标题 26 px），统一落在一套
16 px 行网格上，所以 `2005.6 KB` 这类数字和汉字能对齐在同一行。

**为什么不是 1 bit 位图**：1 bit 源位图放大时无论怎么插值都缺信息，
8×8 的 ASCII 拉到 2 倍就是一团糊。字模因此存的是 16 级覆盖度（抗锯齿），
正文按原生尺寸绘制（不插值，边缘本身就是灰阶），大标题另存 32×32 版本，
2 倍时直接取原生字形——如果拿 16×16 硬拉 2 倍，抗锯齿斜坡也被拉宽一倍，
标题会看着像失焦。只有标题里没烤进 32×32 的冷僻字才回落到插值放大。

按钮符号（`△ ○ □ × ↑ ↓ ← → … ·`）在 Droid Sans Fallback 里是 .notdef
方框，所以脚本对它们做**几何合成**（4× 超采样后缩到目标尺寸），不走字体。
改 `text.rs` 里的界面文案后要重跑脚本，否则新字没有字形（`text::tests::
every_ui_string_has_a_glyph` 会在测试阶段拦住）。

重新生成（宿主需 `python3` + `Pillow` + 上述两款字体）：
`python3 scripts/gen-cjk-font.py`；加 `--no-title-atlas` 可只出 16 px 字库
（体积减 300 KB，标题改走插值放大）。

### 界面文字（v0.26）

界面文字走抗锯齿字库 + 双线性放大两级：

- 文本缩放量化到 16 px 网格（`scale` 2 = 原生 16 px，4 = 32 px），
  汉字与半角 ASCII 共用同一行高，混排不跳行；
- 16 px 时直接贴覆盖度位图，得到原生抗锯齿；更大尺寸取 32 px 字模，
  再不够才做 `draw_bitmap` 的双线性采样（采样点在 1/256 源像素定点上，
  边缘 clamp，避免顶部淡出）；
- 混色用 0..=255 alpha，`/255` 走 `(t + (t>>8)) >> 8`，不调用除法。

游戏画面**不受影响**：`blit_lcd` 依旧是硬边最近邻（锐利/点阵两档），
柔化只发生在 UI 文字上。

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
│   ├── ui.rs        2D 叠加层（键盘/菜单/设置页/toast，抗锯齿文字渲染）
│   ├── cjk_font.rs  嵌入式 16×16 正文 / 32×32 标题中文字库查询
│   ├── latin_font.rs 嵌入式 8×16 正文 / 16×32 标题半角拉丁字库
│   ├── cjk_data.rs  自动生成的字库索引（勿手改）
│   ├── text.rs      全部界面文案（中文，改这里后要重跑字库脚本）
│   └── config.rs    配置持久化
└── vita/            main.c shim + Makefile（链接+VPK 打包）
```

- 渲染：软件 blit 159×96 RGB565 → 960×544 ABGR（`sceDisplaySetFrameBuf`，vblank 同步），无 GPU 依赖。
- 音频：`mix_samples` 方波 → SPSC 无锁环形缓冲 → 泵线程 `sceAudioOutOutput`（44.1kHz mono 735 样本/帧）。
- 性能：`Emulator::set_fast_step(true)`（默认开）跳过调试探针、中断轮询稀疏化至每 64 指令；LCD 残影整数化混合；热路径 `#[inline]` + fat LTO + `codegen-units=1`。

## 两个已知的构建陷阱（踩过，别再踩）

1. **`--gc-sections` 会静默吃掉 Rust 静态库里的字符串常量。**
   静态库 `.a` 里明明有 `缩放`/`主题`/`残影`/`屏幕`/`机型`/`主频`，链接出的
   `eboot.bin` 里这些 UTF-8 字节一个都没有（同一批里 3–4 汉字的却没丢）。
   原因是 rustc 把 `&str` 放在 `SHF_MERGE|SHF_STRINGS` 段、代码只通过只读
   指针表间接引用，LLD 在 `-Wl,-q` 下把这些 6 字节的 piece 判成不可达。
   `crates/bbkemu-vita/vita/Makefile` 的 `LDFLAGS` 因此**不加** `--gc-sections`
   （代价：ELF 674 KB → 812 KB，运行时无影响）。
   校验方法：中文不能用 `arm-vita-eabi-strings`（它只打 ASCII），
   要用 `grep -ac '缩放' eboot.bin` 或 Python `bytes.count`。

2. **GNU make 对含空格路径失效，所以静态库不能当 prerequisite。**
   本仓库路径 `.../DeepSeek Work/...` 会被 make 切成两个词；因此
   `RUST_LIB` 只能从命令行传入，且 `build/bbkemu.elf` 依赖一个 `FORCE`
   虚目标强制重链接——否则改了 Rust 代码仍会留下旧的 `eboot.bin`，
   表现为「param.sfo 写的是 0.14，屏上横幅还是 V0.13」。
