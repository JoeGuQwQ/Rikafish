# Rikafish

Rikafish 是一个用 Rust 写的中国象棋引擎。你可以让它陪你下棋。
它负责算棋，棋盘由象棋软件提供。你需要一款能添加 **UCI 中国象棋引擎** 的软件。只支持 UCCI 的软件不能直接使用 Rikafish。

**[下载引擎](https://github.com/JoeGuQwQ/Rikafish/releases/latest) · [下载棋力文件 pikafish.nnue](https://github.com/official-pikafish/Networks/releases/download/master-net/pikafish.nnue) · [反馈问题](https://github.com/JoeGuQwQ/Rikafish/issues)**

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
2. 单独下载上面的 `pikafish.nnue`，把它和引擎放在同一个文件夹里。引擎靠这个文件判断局面好坏。安装好后可以离线使用。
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

## 给开发者

安装 [Rust stable](https://rustup.rs/) 后，在仓库根目录运行：

```sh
cargo build --release --locked
cargo test --locked
```

程序在 `target/release/`。基础测试不需要权重。阅读 [NNUE 许可](https://github.com/official-pikafish/Networks#nnue-license)后，可运行 `python3 scripts/net.py` 下载并校验权重，再用 `cargo test --locked -- --include-ignored` 跑完整测试。Windows 可用 `python` 代替 `python3`。

Rikafish 是独立的 Rust 移植，参考了 [Pikafish](https://github.com/official-pikafish/Pikafish) 和 Stockfish。它和 Pikafish 使用相同的棋力文件，但搜索方式不同。在[一次 2,000 盘的对局测试](https://github.com/JoeGuQwQ/Rikafish/blob/main/reports/arena-001/RESULTS.md)中，Rikafish 的棋力仍落后于 Pikafish。

[引擎源码](https://github.com/JoeGuQwQ/Rikafish)采用 [GPL-3.0-or-later](LICENSE)。感谢[上游贡献者](AUTHORS)。权重由 Pikafish 项目单独授权，不随本项目分发。
