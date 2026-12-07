# BBKEmu —— 步步高电子词典模拟器（PS Vita 移植版）

<p align="center">
  <img src="res/logo-banner.png" alt="BBKEmu" width="580">
</p>

<p align="center">
  <a href="https://github.com/KoWming/BBKEmu-Vita/actions/workflows/ci.yml"><img src="https://github.com/KoWming/BBKEmu-Vita/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/KoWming/BBKEmu-Vita/actions/workflows/release-vita.yml"><img src="https://github.com/KoWming/BBKEmu-Vita/actions/workflows/release-vita.yml/badge.svg" alt="Build & Release VPK"></a>
  <a href="https://github.com/KoWming/BBKEmu-Vita/releases/latest"><img src="https://img.shields.io/github/v/release/KoWming/BBKEmu-Vita?label=Latest%20VPK" alt="Latest Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-GPLv3%2B-blue.svg" alt="License: GPLv3 or later"></a>
  <img src="https://img.shields.io/badge/Platform-PS%20Vita%20(HENkaku%20%2F%20Vita3K)-00439C?logo=playstationvita&logoColor=white" alt="Platform: PS Vita">
  <img src="https://img.shields.io/badge/Title%20ID-BBKE00001-246643" alt="Title ID: BBKE00001">
</p>

**BBKEmu（PS Vita 移植版）** 是基于 Rust 编写的步步高（BBK）A 系列电子词典（**A4980 / A4988**）`.gam` 游戏模拟器 PS Vita 原生自制软件（Homebrew），无需依赖 RetroArch 前端即可独立运行。

---

## 声明与致谢

1. **上游项目仓库地址**
   - 本项目移植并演进自开源项目 **[AloysHF/BBKEmu](https://github.com/AloysHF/BBKEmu)**。感谢原作者 [@AloysHF](https://github.com/AloysHF) 及其社区贡献者构建了跨平台的步步高电子词典模拟核心与工具链生态。
   - 本项目严格遵循上游相同的 **[GNU General Public License v3.0 or later (GPL-3.0-or-later)](LICENSE)** 开源许可证发布。

2. **AI 辅助移植说明**
   - 本项目的 **PS Vita 原生前端架构（`bbkemu-vita`）、手写 6502 批执行核心优化、`sceGxm` / `libvita2d` 三缓冲硬件 GPU 渲染、Halt 同步防屏闪液晶仿真、触控与停靠式全键盘 UI、防断电多槽存档机制、GitHub Actions 自动构建工作流以及本文档中的移植运行说明，均由 AI 辅助完成开发、调优与编写。**

3. **无游戏与固件资源声明（重要）**
   - **本代码仓库及所有构建发布的 `BBKEmu-Vita-<版本号>.vpk` 安装包内，均不包含任何 `.gam` 游戏资源本体，也不包含步步高电子词典系统/字库固件（`8.BIN` / `E.BIN`）。**
   - 请用户从个人合法持有的步步高电子词典真机中自行提取固件与游戏文件，并按下方目录规范放置至存储卡后使用。

---

## 核心特性

- **原生 `sceGxm` 硬件合成渲染**：基于 `libvita2d` 实现三缓冲硬件 GPU 放大与叠绘，无需额外部署 `libshacccg.suprx` 等外部着色器插件；菜单静止帧自动缓存复用纹理，零冗余重绘。
- **双显示核心自由切换（原版液晶 / 虚拟双缓冲 VSync）**：
  - **原版液晶**：保留 `SYSCON` Halt 同步帧锁存 + 帧内 4 切片占空比采样 + Gamma-2.0 连续光学余晖曲线，还原真机直扫质感。
  - **虚拟双缓冲**：追踪固件调用门（`CALL_GATE $D2F6`）整屏/视窗传输事务、4 分区局部清屏保护与帧间动态静默窗口，整帧绘完后于 60Hz VSync 原子交换上屏，兼顾零白闪无撕裂与丝滑移动帧率。
- **针对 Cortex-A9 深度优化的核心**：手写寄存器驻留 NMOS 6502 解释器（与参考核心通过 256 操作码及上亿条实机指令锁步校验）、紧凑 256 页表直接寻址、2 MiB NOR 闪存全地址 1:1 物理映射与 400 周期批执行，在 PS Vita `444 MHz` 下流畅运行《武林新传》《伏魔记》《七剑》等大容量 RPG。
- **崩溃安全四槽快照与电池存档**：
  - 提供 **1 个系统自动保护槽（`AUTO`）+ 3 个手动独立存档槽（`S01`～`S03`）+ `84 KiB`（含文件系统目录表与稀疏溢出扇区）电池 SRAM 自动同步**。
  - 采用 `64 KiB` 流式零拷贝序列化与 `<slot>.tmp → <slot>.bak → <slot>` 四步原子替换协议，杜绝断电或闪退损坏存档。
  - 捕获 PS 键切出、系统待机休眠、退回菜单及静默挂机检查点自动保存进度；若客体程序触发非法指令异常中止，自动保留原有有效 `AUTO` 快照不被覆盖。
  - 重启模拟器后进入存档页可直接从快照头部快速解码并预览 **`159×96` 存档画面缩略图**。
- **全中文掌机交互与触控体验**：
  - 内置抗锯齿中英文双尺寸位图字库（完整覆盖 GB2312 一级字库与按键图标精灵），原样显示中文游戏名。
  - 四套界面主题皮肤（**甲板 / 纸面 / 磷光 / 极光**）+ 四套真机取色液晶配色（**灰 / 绿 / 蓝 / 黄**）+ 三档画面滤镜（**锐利 / 柔和 / 点阵**）。
  - 游戏列表支持 **触屏上下滑动（含惯性滑行与轻触急停）** 及 **右侧滚动条触屏拖拽**。
  - 集成 **无遮挡停靠式步步高朗文 4988 全 60 键触屏软键盘**，开启键盘时游戏画面自动上移居中，互不遮挡。

---

## 模拟器界面预览（原生 960×544 实机帧缓冲直出）

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/vita/01-home-deck.png" alt="游戏库主页 - 甲板皮肤" width="100%"><br>
      <sub><b>步步高游戏库（甲板皮肤）</b> · 运行状态、已存徽章与四槽矩阵</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/vita/02-home-paper.png" alt="游戏库主页 - 纸面皮肤" width="100%"><br>
      <sub><b>步步高游戏库（纸面皮肤）</b> · 珊瑚红主题适配与触控滚动条</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/vita/03-saves-preview.png" alt="四槽独立快照与实时画面预览" width="100%"><br>
      <sub><b>即时存档管理页</b> · AUTO 自动保护槽 + S01~S03 手动槽 + 159×96 画面预览</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/vita/04-settings-paper.png" alt="默认设置页 - 纸面皮肤" width="100%"><br>
      <sub><b>全中文默认设置页（纸面皮肤 · V0.81）</b> · 双显示核心切换与底部可选值胶囊条</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/vita/05-ingame-fullscreen.png" alt="横屏 5 倍满幅视窗与点阵滤镜" width="100%"><br>
      <sub><b>横屏 5 倍满幅游戏视窗</b> · 仿真点阵网格滤镜与无遮挡底部快捷栏</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/vita/06-ingame-keyboard.png" alt="停靠式朗文 4988 全 60 键软键盘" width="100%"><br>
      <sub><b>停靠式朗文 4988 全 60 键触屏键盘（极光皮肤）</b> · 画面上移零遮挡</sub>
    </td>
  </tr>
</table>

---

## PS Vita 安装与运行说明

### 1. 安装 VPK

1. 前往本仓库的 **[Releases](https://github.com/KoWming/BBKEmu-Vita/releases/latest)** 页面下载最新版本的 `BBKEmu-Vita-<版本号>.vpk`（如 `BBKEmu-Vita-v0.81.vpk`）。
2. **PS Vita 真机（已破解 HENkaku / Enso）**：将 `.vpk` 文件传入存储卡（如 `ux0:/`），打开 **VitaShell** 选中该文件按 `×` 确认安装（气泡 Title ID 为 `BBKE00001`，切勿直接将 VPK 解压拷入 `ux0:/app`）。
3. **Vita3K 模拟器**：通过菜单 `File → Install .vpk` 选择下载的 `.vpk` 文件安装。覆盖升级不会清除 `ux0:/data/bbkemu/` 下的游戏、配置与存档。

### 2. 固件与游戏资源准备及目录结构

> **外部资源参考链接（夸克网盘，本仓库及 VPK 本体不含以下资源）**：
>
> | 资源类型 | 下载链接 | 提取码 | 放置目标路径 |
> | :--- | :--- | :---: | :--- |
> | **系统与字库固件（ROMs）** | [https://pan.quark.cn/s/192bd8629f46?pwd=E2Jq](https://pan.quark.cn/s/192bd8629f46?pwd=E2Jq) | `E2Jq` | `ux0:/data/bbkemu/firmware/a4980/`（或 `a4988/`） |
> | **游戏合集（Games）** | [https://pan.quark.cn/s/8167c941e23f?pwd=1xYY](https://pan.quark.cn/s/8167c941e23f?pwd=1xYY) | `1xYY` | `ux0:/data/bbkemu/games/` |

首次启动应用会自动创建基础数据目录。请通过 VitaShell（USB / FTP）按以下结构放入固件与 `.gam` 游戏文件（**固件文件名严格区分大小写，必须大写 `8.BIN` 与 `E.BIN`**）：

```text
ux0:/data/bbkemu/
├── firmware/
│   ├── a4980/
│   │   ├── 8.BIN                 # A4980 字库 ROM（2 MiB，必需）
│   │   └── E.BIN                 # A4980 系统 ROM（2 MiB，必需）
│   └── a4988/
│       ├── 8.BIN                 # A4988 字库 ROM（2 MiB，可选，运行 4988 机型时使用）
│       └── E.BIN                 # A4988 系统 ROM（2 MiB，可选，运行 4988 机型时使用）
├── games/
│   └── *.gam                     # 步步高电子词典游戏文件（支持中文文件名与子目录浏览）
├── cheats/                       # 可选：同名金手指文件（如 魔塔.txt 或 魔塔.cht）
├── saves/                        # 自动生成：按「游戏路径哈希 + 机型」隔离的 .sram / .state / .state1..3
└── config.txt                    # 自动生成：画面、皮肤、倍速、连发等持久化设置
```

### 3. 按键映射与触屏操作

#### 游戏中操作

| PS Vita 输入 | 对应功能 / 步步高按键 |
| :--- | :--- |
| **方向键 / 左摇杆** | 上 / 下 / 左 / 右（支持长按连发移动，可在设置中调节间隔） |
| **×（Cross）** | 回车（确认） |
| **○（Circle）** | 退出（步步高机内返回/退出键） |
| **△（Triangle）** | 空格（Space） |
| **□（Square）** | 一键打开当前游戏的**即时存档页** |
| **L / R 肩键** | 上页（PgUp）/ 下页（PgDn） |
| **L + R 同时按下** | 显示 / 隐藏左上角实时帧耗时性能监控浮窗（HUD） |
| **SELECT** | 展开 / 隐藏 **停靠式步步高 4988 全 60 键触屏软键盘** |
| **START** | 打开系统暂停菜单（并自动更新当前进度至 `AUTO` 自动快照槽） |
| **START + SELECT 长按 1 秒** | 自动保存当前进度并安全退出模拟器 |
| **PS 键 / 待机休眠** | 自动触发进度快照落盘保护 |
| **前触屏** | 点击软键盘全部 60 键（系统开关/词典切出热键已做防误退屏蔽）、点击全屏底栏快捷胶囊 |

#### 菜单与存档页操作

- **游戏列表页**：
  - `方向键上下` 选择游戏，`L / R` 按页快翻（每页 10 项），`×` 启动或继续游戏，`□` 管理选中游戏存档，`△` 打开设置页，`SELECT` 返回正在运行的游戏。
  - **触屏交互**：支持直接在列表区手指上下滑动（带松手惯性滚动，轻触即停）、按住右侧滚动条滑块或轨道快速定位、点击左侧竖向导航栏切换页面、点击右侧四宫格槽位卡片直达对应存档槽。
- **存档管理页**：
  - `AUTO` 槽由系统在返回菜单、切换游戏、按 PS 键或退出模拟器时自动托管更新，按 `×` 可随时恢复自动快照。
  - `S01`～`S03` 手动槽位支持按 `□` 写入/覆盖当前运行进度，按 `×` 读取恢复（若该游戏尚未运行，读取存档会自动先加载游戏并切入存档现场）。
- **金手指格式**（放入 `ux0:/data/bbkemu/cheats/<游戏名>.txt` 并在设置中开启「作弊码」）：
  ```text
  # 每行一条：地址=十六进制数值（支持 =、: 或空格分隔）
  002010=63
  002011=0F   # 支持行尾注释
  ```

---

## 项目目录结构

本仓库保持 Cargo Workspace 多包模块化架构，核心模拟引擎与各平台前端解耦：

```text
BBKEmu/
├── .github/
│   └── workflows/
│       ├── ci.yml                # 推送/PR 自动执行：无游戏资源合规检查、零警告编译检查与全量单元测试
│       └── release-vita.yml      # 版本提交或 v* 标签推送时：自动交叉编译并发布 BBKEmu-Vita-<版本>.vpk 至 GitHub Releases
├── crates/
│   ├── bbkemu-core/              # 平台无关核心模拟引擎（手写 6502、页表内存总线、Halt 防闪 LCD、流式存档、方波音频）
│   ├── bbkemu-vita/              # PS Vita 原生自制前端（静态库 -> eboot.bin -> BBKEmu-Vita-<版本>.vpk）
│   │   ├── assets/               # 构建期生成的 16px/32px 4-bit 抗锯齿中英文 UI 字库图集
│   │   ├── src/                  # 主循环、sceGxm 硬件合成器、Deck 3 UI、触屏惯性列表、崩溃安全存档、VitaSDK FFI
│   │   └── vita/                 # C 入口 shim（main.c）、ABI 静态断言（abi_check.c）、LiveArea PNG-8 素材与 Makefile
│   ├── bbkemu/                   # 上游桌面端独立运行前端（CLI / 窗口模式）
│   ├── bbkemu-libretro/          # 上游 Libretro 核心前端（供 RetroArch / EmulatorJS 使用）
│   └── bbkemu-rom-analyzer/      # 上游步步高 OS ROM 辅助分析工具
├── docs/
│   ├── PSVita-Port.md            # PS Vita 移植版深度架构设计、性能优化与构建注意事项说明
│   ├── vita/                     # 模拟器原生 960×544 真实帧缓冲界面预览截图
│   └── *.md                      # 上游核心、文件格式与兼容性参考文档
├── res/                          # 项目图标与横幅矢量/位图源素材（用于生成 LiveArea 图标）
├── scripts/
│   ├── build-vita.sh             # PS Vita 一键交叉编译与 VPK 打包脚本
│   ├── gen-cjk-font.py           # 嵌入式抗锯齿中英文字库重生成脚本
│   ├── gen-vita-assets.py        # PS Vita LiveArea 8-bit 索引色 PNG-8 素材生成与合规校验脚本
│   └── gen-vita-sprites.py       # PS Vita 实体按键图标精灵表量化生成脚本
├── Cargo.toml                    # Workspace 根配置与统一 Release LTO 优化参数
└── LICENSE                       # GPL-3.0-or-later 开源许可证
```

更多关于 PS Vita 端底层架构、渲染管线与构建细节的说明，请参阅 **[docs/PSVita-Port.md](docs/PSVita-Port.md)**。

---

## 本地编译与测试

### 1. 环境依赖

- **Rust Nightly 工具链**（需包含 `rust-src` 组件以支持 `-Z build-std` 为 `armv7-sony-vita-newlibeabihf` 编译标准库）：
  ```bash
  rustup toolchain install nightly
  rustup component add rust-src --toolchain nightly
  ```
- **[VitaSDK](https://vitasdk.org/)**（默认路径 `$HOME/vitasdk` 或通过环境变量 `VITASDK` 指定，并安装 `libvita2d`）：
  ```bash
  git clone https://github.com/vitasdk/vdpm.git
  cd vdpm && VITASDK="$HOME/vitasdk" ./bootstrap-vitasdk.sh
  "$HOME/vitasdk/bin/vdpm" install libvita2d
  ```

### 2. 一键构建带版本号的 VPK 安装包

```bash
export VITASDK="$HOME/vitasdk"
export PATH="$VITASDK/bin:$PATH"

./scripts/build-vita.sh
```

构建完成后，安装包默认按 `Makefile` 中的 `APP_VER` 输出为 `crates/bbkemu-vita/vita/BBKEmu-Vita-v0.81.vpk`。

### 3. 运行宿主端单元测试（无需 PS Vita 真机）

`bbkemu-vita` 内置了完整的宿主端 FFI 桩与帧缓冲测试环境，可直接在 Linux / macOS / Windows 主机上验证核心指令一致性、防闪锁存、存档恢复、触控几何命中及 UI 渲染：

```bash
# 运行 PS Vita 前端全部单元测试（存档、输入、触控滑动、UI 字形与像素回归）
cargo test --release -p bbkemu-vita

# 运行模拟核心全部单元与状态回归测试
cargo test --release -p bbkemu-core
```

---

## GitHub Actions 自动构建与发布说明

仓库内已配置完整的自动化工作流（不含任何游戏或固件文件，并在流水线中内置无资源合规门禁）：

1. **日常持续集成（`.github/workflows/ci.yml`）**
   - 在每次推送或发起 Pull Request 时自动运行：检查工作区与构建脚本不包含任何 `.gam` / `8.BIN` / `E.BIN` / `.vpk` 文件、校验 `LiveArea` PNG-8 素材规格、校验版本号一致性，并以零警告标准执行 `bbkemu-core` 与 `bbkemu-vita` 测试套件。

2. **版本提交自动构建发布 VPK（`.github/workflows/release-vita.yml`）**
   - **如何发布新版本**：只需同步更新以下两处版本号并提交推送到主分支（`master` / `main`），**或**直接推送 `v*` 标签（如 `git tag v0.81 && git push origin v0.81`），亦可在 GitHub Actions 页面手动点击 `Run workflow`：
     1. `crates/bbkemu-vita/vita/Makefile` 中的 `APP_VER := 00.81`
     2. `crates/bbkemu-vita/src/lib.rs` 中的 `const BUILD_TAG: &str = "BBKEMU V0.81";`
   - 工作流检测到新版本后将自动：
     1. 拉取并缓存 VitaSDK（含 `libvita2d`）与 Rust Nightly 工具链；
     2. 执行宿主端回归测试与无游戏资源审计；
     3. 交叉编译并打包带发布版本号的 `BBKEmu-Vita-<版本号>.vpk`（如 `BBKEmu-Vita-v0.81.vpk`），二次扫描确认 VPK 压缩包内仅含可执行文件与系统图标；
     4. 自动创建对应版本标签（如 `v0.81`）并发布至 **GitHub Releases**，附上 `BBKEmu-Vita-<版本号>.vpk` 与对应的 `.sha256` 校验文件。
