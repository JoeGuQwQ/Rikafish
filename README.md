# Rikafish

Rikafish 是一个用 Rust 写的中国象棋引擎。你可以让它陪你下棋。
它负责算棋，棋盘由象棋软件提供。你需要一款能添加 **UCI 中国象棋引擎** 的软件。只支持 UCCI 的软件不能直接使用 Rikafish。

**[下载引擎](https://github.com/JoeGuQwQ/Rikafish/releases/latest) · [备用权重下载](https://github.com/official-pikafish/Networks/releases/download/master-net/pikafish.nnue) · [反馈问题](https://github.com/JoeGuQwQ/Rikafish/issues)**

## 选哪个包？

在发布页的 **Assets** 里找文件名带有下列字样的 ZIP。只想下棋的话，不用下载 `Source code`。

| 你的设备 | 选这个版本 |
| --- | --- |
| Windows，常见的 Intel 或 AMD 电脑 | `windows-x64` |
| Windows，骁龙等 ARM 电脑 | `windows-arm64` |
| Mac，苹果 M 系列芯片 | `macos-arm64` |
| Mac，Intel 处理器 | `macos-x64` |
| Linux，Intel 或 AMD 电脑 | `linux-x64` |
| Linux，运行 64 位系统的 ARM 设备 | `linux-arm64` |
| 大多数安卓手机和平板 | `android-arm64-v8a` |

32 位系统另有 `windows-x86`、`linux-x86`、`linux-armv7` 和 `android-armeabi-v7a`。安卓模拟器按系统架构选 `android-x86_64` 或 `android-x86`。Linux 版使用 glibc，32 位 ARM 版使用硬浮点 ABI。

## 装进象棋软件

1. 解压下载的 ZIP，找到 `Rikafish.exe`（Windows）或 `rikafish`（其他系统）。
2. 从 v0.1.2 起，平台 ZIP 已包含 `pikafish.nnue`。阅读 `NNUE-LICENSE.txt`，保留引擎和权重在同一目录即可离线使用。旧版或自行编译的程序需要另外准备权重。
3. 打开象棋软件，找到“引擎管理”或“添加引擎”，选择刚解压的**程序**，协议选 **UCI**。不要选 `.nnue` 文件。
4. 摆好棋局，开启分析。如果想同时比较三种走法，把引擎设置中的 `MultiPV` 改为 `3`。

**安卓用户**：下载包里是原生引擎，不是 APK，不能点开安装。需要支持导入外部 UCI 程序的象棋软件，或者在 Termux 里把文件解压到自己的主目录再运行。不同应用能读取的文件夹可能不同。

## 怎么知道装好了？

双击程序后只看到一个空窗口是正常的，它在等象棋软件发指令。也可以在解压目录打开终端，让它从初始局面想一秒：

**Windows PowerShell**

```powershell
.\Rikafish.exe go movetime 1000
```

**macOS、Linux 或 Termux**

```sh
chmod +x ./rikafish
./rikafish go movetime 1000
```

最后一行出现 `bestmove` 和四位走法就说明引擎能算棋了。例如 `bestmove h2e2` 表示把右炮平到中路。每次推荐的走法不一定相同。

如果看到 `ERROR: EvalFile`，先检查文件名是不是 `pikafish.nnue`。也可以在象棋软件的 `EvalFile` 设置里填入文件的完整路径。仍然报错时，请对照[已验证的网络版本](UPSTREAM.md)检查文件是否完整、格式是否兼容。

## UCI 选项

选项列表对照 **Pikafish 2026-09-25 普通版**，不是 Complex 或 GitHub master。20 项的顺序与取值见 `tests/uci-20260925.txt`。默认 `Move Overhead` 为 30 毫秒，常规分析直接输出胜和负比例（WDL），不再注册 `UCI_ShowWDL`。`LU_Output` 控制同一深度的中间上下界，不控制 WDL。`ScoreType` 在 Elo、兵值归一化和原始分数之间切换，不改变搜索本身。

默认 `Skill Level=20` 且 `UCI_LimitStrength=false`，不限制棋力。降低等级会从最多四个候选中按分数抽选；开启 `UCI_LimitStrength` 后以 `UCI_Elo` 替代等级。数值按[皮卡鱼 Wiki](https://www.pikafish.com/wiki/reference/uci-options.html)的等级锚点插值，不是 Rikafish 的实测等级分。

默认使用 `AsianRule`，开启自然限着，120 个半步。`Draw Rule` 可指定和棋或仅重复和棋的获胜方。`Mate Threat Depth` 仅用于 `ChineseRule` 和 `SkyRule`，0 表示不判断杀势。特殊平台棋规为近似实现，杀势探测仅检查有限预算内的连续将军；未验证复杂循环裁决、分数换算和限强效果与原版逐局相同。

## 自动选择 SIMD

首次加载权重时，引擎只对当前平台能运行的 NNUE 点积实现测速。先用 8 个局面逐项核对两层整数输出，再按 5 轮前向计算耗时的中位数选择最快的实现。所有搜索线程共用结果，不会每步重测。各平台保留通用实现。

| 平台 | 可选点积实现 |
| --- | --- |
| x86-64 | SSE2、SSSE3、SSE4.1-POPCNT、AVX2、AVX-VNNI、AVX512、AVX512-VNNI、AVX512-ICL（VBMI2） |
| x86 32 位 | MMX、SSE2、SSSE3、SSE4.1-POPCNT；发布包仍要求 CPU 满足 Rust i686 目标的基础指令集 |
| ARM64（含 Apple Silicon） | NEON、NEON-DotProd |
| ARMv7 小端 Linux / Android | NEON |
| LoongArch64 | LSX、LASX |
| RISC-V 64 位 Linux | RVV（含支持向量扩展的 RVA23，需系统启用向量状态） |
| PowerPC64 Linux | AltiVec、VSX |
| WebAssembly | SIMD128、Relaxed SIMD，需编译时启用相应特性及兼容的运行时 |

从 v0.1.3 起，x86-64 通用版在支持 AVX2 的机器上还会自动加速 NNUE 累加器更新和特征转换。这个判断独立于点积测速，不需要更换权重或手动设置；不支持 AVX2 时仍使用通用实现。

x64 还会单独比较马腿、象眼查表的通用实现与 BMI2-PEXT，结果显示为 `move index`。点积测速不切换整套搜索程序。表中的源码支持不等于已有对应的 Release 安装包；当前 Rust 工具链没有 Elbrus E2K 目标。

运行 `Rikafish.exe simd`（其他平台 `./rikafish simd`）或在 UCI 会话中输入 `simd` 查看各候选耗时和 `selected` 结果。单位为纳秒，越低越好；这里测的是网络前向计算，不是整机搜索 NPS。

## 给开发者

安装 [Rust stable](https://rustup.rs/) 后，在仓库根目录运行：

```sh
cargo build --release --locked
cargo test --locked
```

程序在 `target/release/`。基础测试不需要权重。阅读 [NNUE 许可](https://github.com/official-pikafish/Networks#nnue-license)后，可运行 `python3 scripts/net.py` 下载并校验权重，再用 `cargo test --locked -- --include-ignored` 跑完整测试。Windows 可用 `python` 代替 `python3`。

Rikafish 是独立的 Rust 移植，参考了 [Pikafish](https://github.com/official-pikafish/Pikafish) 和 Stockfish。它和 Pikafish 使用相同的棋力文件，但搜索方式不同。在[一次 2,000 盘的对局测试](https://github.com/JoeGuQwQ/Rikafish/blob/main/reports/arena-001/RESULTS.md)中，Rikafish 的棋力仍落后于 Pikafish。

[引擎源码](https://github.com/JoeGuQwQ/Rikafish)采用 [GPL-3.0-or-later](LICENSE)。感谢[上游贡献者](AUTHORS)。平台 ZIP 附带的权重由 Pikafish 项目[单独授权](NNUE-LICENSE.txt)，仅限合法用途，未经许可不得商用。源码仓库不存放权重。
