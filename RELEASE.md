Rikafish 是一个中国象棋 UCI 引擎，不带棋盘。在下方 **Assets** 选择适合你设备的平台 ZIP，完整解压即可。**已附带 `pikafish.nnue`，不需要另外下载。** 请将权重和程序保留在同一目录。GitHub 自动生成的 Source code 压缩包不含权重。

## v0.1.3 更新

- **x86-64 通用版自动启用 AVX2 加速。** 在支持 AVX2 的机器上，NNUE 累加器更新和特征转换现在也能使用 AVX2，无需自行编译或修改设置。不支持 AVX2 的机器继续使用通用路径。
- 搜索策略、UCI 选项和网络权重与 v0.1.2 相同。已有配置可直接沿用。已针对本机 CPU 启用 AVX2 编译的版本，不应预期同样的提速。
- 新增 AVX2 与通用整数实现的对照测试，覆盖不同数量的特征增删。

## 下载与使用

权重遵循独立的 [Pikafish NNUE 许可](https://github.com/official-pikafish/Networks#nnue-license)，使用即视为同意，仅限合法用途，未经许可不得商用。详见包内 `NNUE-LICENSE.txt`。

常见 Windows 电脑选 `windows-x64`，苹果 M 系列选 `macos-arm64`，Intel Mac 选 `macos-x64`，普通 Linux 电脑选 `linux-x64`，多数安卓手机选 `android-arm64-v8a`。安卓包是原生程序，不是 APK。

在象棋软件里添加 `Rikafish.exe` 或 `rikafish`，协议选 UCI。macOS、Linux 和 Termux 用户如遇权限问题，可以在解压目录运行 `chmod +x ./rikafish`。

`SHA256SUMS.txt` 用于校验 ZIP。Windows ARM64、苹果 M 系列和 Android 版经过交叉编译和架构检查，未在对应设备上试跑。Linux ARMv7 版用 QEMU 做了启动和走法测试。

[使用说明](https://github.com/JoeGuQwQ/Rikafish#readme) · [报告问题](https://github.com/JoeGuQwQ/Rikafish/issues)
