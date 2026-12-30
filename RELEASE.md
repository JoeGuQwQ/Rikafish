Rikafish 是一个中国象棋 UCI 引擎，不带棋盘。在下方 **Assets** 选择适合你设备的平台 ZIP，完整解压即可。**已附带 `pikafish.nnue`，不需要另外下载。** 请将权重和程序保留在同一目录。GitHub 自动生成的 Source code 压缩包不含权重。

UCI 选项列表改为皮卡鱼 2026-09-25 普通版的 20 项。旧配置请删除 `UCI_ShowWDL`，胜和负比例默认输出。棋力等级与特殊平台棋规的适用范围见 README。

首次加载权重时，引擎会实测本机支持的 NNUE 点积实现并自动选择最快的一种；x86-64 还会比较 BMI2-PEXT 的走法查表实现。输入 `simd` 可查看耗时和选择结果。源码支持 x86、ARM/ARM64、LoongArch、RISC-V、PowerPC 和 WebAssembly 的对应 SIMD 后端；各架构是否有本发行版资产，以 Assets 列表为准。

权重遵循独立的 [Pikafish NNUE 许可](https://github.com/official-pikafish/Networks#nnue-license)，使用即视为同意，仅限合法用途，未经许可不得商用。详见包内 `NNUE-LICENSE.txt`。

常见 Windows 电脑选 `windows-x64`，苹果 M 系列选 `macos-arm64`，Intel Mac 选 `macos-x64`，普通 Linux 电脑选 `linux-x64`，多数安卓手机选 `android-arm64-v8a`。安卓包是原生程序，不是 APK。

在象棋软件里添加 `Rikafish.exe` 或 `rikafish`，协议选 UCI。macOS、Linux 和 Termux 用户如遇权限问题，可以在解压目录运行 `chmod +x ./rikafish`。

`SHA256SUMS.txt` 用于校验 ZIP。Windows ARM64、苹果 M 系列和 Android 版经过交叉编译和架构检查，未在对应设备上试跑。Linux ARMv7 版用 QEMU 做了启动和走法测试。

[使用说明](https://github.com/JoeGuQwQ/Rikafish#readme) · [报告问题](https://github.com/JoeGuQwQ/Rikafish/issues)
