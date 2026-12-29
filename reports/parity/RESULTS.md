# 功能验收矩阵

本次对照程序及权重见 `matrix.log` 与 `../baseline/PLAN.md`，候选 `6b21121c9a0e1b5ff9875f78ad0643a0b97f83608ecfaaea8b08c46cf650b1de`。每次更新候选需重跑下列脚本。验证的是功能行为，非搜索过程、内部内存分配或可执行文件相同。

|功能|证据与结果|
|---|---|
|uci、isready、setoption、quit、ucinewgame|`protocol.log`：实际启动两个程序，比对所有 11 行 option，包括顺序、拼写和数值范围。搜索中可响应 isready；新局清状态保留当前棋盘。|
|Debug Log File|同上：临时文件，带中文及连续空格的路径，双向前缀，`<empty>` 关闭。|
|NumaPolicy、Threads|同上：auto/system/hardware/none/自定义 4:6:8:10；1、4 线程反复切换，验证可用掩码与自定义组。单物理节点和硬件限制详见并行阶段报告。|
|Hash、Clear Hash|16/32 MiB，`matrix.log` 中两边分别验证清表后可复现深度 8 的冷搜索。极值只测试解析，不在 32 GiB 主机申请 32 TiB；资源不足明确报错而不是静默缩小。|
|Ponder、Move Overhead、nodestime|`protocol.log`：思考完成与计时中两种 ponderhit；时钟、加秒、阶段与开销；80 节点/ms × 100 ms = 8000，结转和周期补时另有单元测试。|
|MultiPV、UCI_ShowWDL、EvalFile|3 条不同根着，逐条核对 WDL 合计 1000，切回单 PV 并关闭 WDL，重新指定绝对路径，验证内部 +79。|
|position startpos/fen moves、d、flip|`matrix.log`：默认 49 局及 speedtest 的 258 局，原局与翻转共 614 次逐一比较棋盘、FEN、Zobrist key 和将军来源；另有历史重复、吃子、普通走子。|
|eval、量化网络、增量更新|`matrix.log`：574 个可评估局面全部 32 桶分数、选择标记、内部整数和白方最终分一致，其余均被将军。跨 ply 增量与完整重算 1024 个分量均通过。|
|go depth/nodes/movetime/wtime/btime/winc/binc/movestogo/ponder/infinite、ponderhit、stop|`protocol.log`：固定节点、双边钟、思考、无限搜索、16 次中断，不提前输出 bestmove。|
|go mate、searchmoves、无合法着|`matrix.log`：限杀二，空过滤回退，困毙 bestmove (none)；`build.log` 含杀四/杀二 PV 重放。|
|go perft|`divides.log`：49 局第 3 层逐根着数；`matrix.log`：初始 5 层 133312995。|
|重复、长将、长捉、60 回合、子力不足、困毙|`matrix.log`：指定最后一着强制命中六种规则，两个引擎得分一致；`build.log` 包含吃子重置和 60 回合困毙优先级等单测。|
|bench、speedtest|`matrix.log`：双方 bench 16 1 3 default perft 得 2450899；speedtest 1 16 1 各 3 次预热及 258 次有计时的搜索，正 NPS。`tests/speedtest.fen` 是固定提交 `benchmark.cpp` 中五组 BenchmarkPositions，空行分局。|
|compiler、help/--help、license/--license、注释|`matrix.log` 逐一运行编译与帮助命令，输出 Rust 实际信息和 GPL 说明。以 # 开头的行和空行忽略。|
|构建及回归|`build.log`：`cargo fmt --check`、通用和 native 的 `cargo clippy --all-targets --locked -- -D warnings`、`cargo test --locked -- --include-ignored`，每组 21 项通过。|

复测命令（根目录，已编译 release）：`python scripts/compare.py .local/pikafish.exe --rounds 0`，`python scripts/protocol_test.py`，`python scripts/parity.py`。覆盖的是上述样本和接口，不声称穷尽合法棋局。非兼容性保证：引擎名称、编译器、搜索路径、诊断排版、异常输入的报错方式可能不同；Rust 额外支持 `wait`，无须 C++ 进程。物理跨 NUMA、跨 Windows 处理器组及超出资源的极限负载未实机测量。速度与棋力验收另计。
