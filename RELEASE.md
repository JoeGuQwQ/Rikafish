Rikafish 是一个中国象棋 UCI 引擎，不带棋盘。第一次使用需要下载两个文件：

1. 在下方 **Assets** 选一个适合你设备的 ZIP，解压。
2. 读过[权重许可](https://github.com/official-pikafish/Networks#nnue-license)后，下载 [pikafish.nnue](https://github.com/official-pikafish/Networks/releases/download/master-net/pikafish.nnue)，和解压出的程序放在一起。

常见 Windows 电脑选 `windows-x64`，苹果 M 系列选 `macos-arm64`，Intel Mac 选 `macos-x64`，普通 Linux 电脑选 `linux-x64`，多数安卓手机选 `android-arm64-v8a`。安卓包是原生程序，不是 APK。

在象棋软件里添加 `Rikafish.exe` 或 `rikafish`，协议选 UCI。macOS、Linux 和 Termux 用户如遇权限问题，可以在解压目录运行 `chmod +x ./rikafish`。

`SHA256SUMS.txt` 用于校验 ZIP。Windows ARM64、苹果 M 系列和 Android 版经过交叉编译和架构检查，未在对应设备上试跑。Linux ARMv7 版用 QEMU 做了启动和走法测试。

[使用说明](https://github.com/JoeGuQwQ/Rikafish#readme) · [报告问题](https://github.com/JoeGuQwQ/Rikafish/issues)
