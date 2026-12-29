# 初始冻结及验收协议（性能改动之前）

## 二进制和环境

- `git -C .local/upstream rev-parse HEAD` = `24d602e583645eec55e82eba0966fbc07856962f`，工作树干净。`.local/pikafish.exe` 由该树的 `src` 编译（Zig 0.15.2 的 Clang 20.1.2，非 universal，-O3 -march=native，无 PGO）：

```bash
zig c++ -std=c++17 -Wno-date-time -O3 -DNDEBUG -march=native -DIS_64BIT -DUSE_POPCNT -DUSE_AVX2 -DUSE_AVXVNNI -DUSE_VNNI -DUSE_SSE2 -DUSE_SSSE3 -DUSE_SSE41 -DUSE_PEXT -fconstexpr-steps=100000000 *.cpp nnue/*.cpp nnue/features/*.cpp $(find external -name '*.cpp' -o -name '*.S') -o ../../pikafish.exe
```

- `RUSTFLAGS='-C target-cpu=native' cargo build --locked --release`，Rust 1.101.0 x86_64-pc-windows-gnu，LLVM 23.1.8，thin LTO，1 codegen unit。未修改版备份 `.local/baseline/Rikafish.exe`，源码归档 `.local/baseline/source.tar.gz`（SHA256 `74ab2ef5c9973fcc8c1f88cf0b580be2f0d8d274228250f9713e9d46750d3e96`）。
- i7-14700KF，20 核 28 线程，Windows build 26300，32 GiB，GetNumaHighestNodeNumber = 0，无法验证物理跨节点加速。双方程序、master-net 网络、局面表和脚本的 SHA256 见 `speed.json`，其中权重为 `071aefc0730e124876a97609a4a75624d62fa5d3155858c9646a1a8272e9e458`。两边均使用此文件的绝对路径。

## 接口与功能缺口（初始，不代表通过）

按上游 `src/uci.cpp:loop/parse_limits` 和 `src/engine.cpp` 枚举。原始握手见 `upstream-uci.txt`、`rust-uci.txt`。后续逐项核对，不要求引擎标识、内部键、搜索 PV、WDL 以外的诊断格式相同。

|范围|初始实现及待验证/待补|
|---|---|
|uci, isready, quit, setoption, ucinewgame|已有；新局清表与局面重置语义需核对，补日志|
|Threads, Hash, Clear Hash, MultiPV, Ponder, Move Overhead, UCI_ShowWDL, EvalFile|已有；范围与上游不同，需安全处理超资源配置，验证重新加载、多线程和 WDL|
|NumaPolicy, Debug Log File, nodestime|缺；验证 auto/system/hardware/none/自定义、日志收发、节点时钟跨着更新|
|position startpos/fen moves|有；补棋谱、异常输入、重复/长将长捉/子力/60 回合与困毙|
|go nodes/depth/movetime/wtime/btime/winc/binc/movestogo/perft/searchmoves|有；核实节点上限、并发停搜、非法参数、空走法、计时开销|
|go mate/infinite/ponder, stop, ponderhit|mate 仅深度近似，需正确处理限杀；验证 ponderhit 和异步状态|
|d, eval, bench|已有简版，补棋盘和详细分桶诊断、基准参数与输出|
|flip, speedtest, compiler, help/--help, license/--license, # 注释|缺或未适配|
|K6H4, FullThreats, 量化 NNUE|已有，49 局静态对照和增量回归；需降低复制、随机行访问、重复扫描成本|
|搜索、并行|已有基础 PVS、共享 TT 及历史；缺分阶段排序、历史修正等优化，线程分工和限时策略需改进|

## 测速

`python scripts/speed.py reports/baseline --rust .local/baseline/Rikafish.exe`。最终同命令更换输出目录和候选路径。父子进程固定逻辑核 4 或 4/6/8/10，运行中检查两子进程亲和性。预热，16 MiB Hash，每次 `ucinewgame`、`position fen`、`isready` 后从 `go nodes 500000` 到 `bestmove` 计墙钟，交替顺序。`speed.jsonl` 含 60 条原始记录（末条 info 可能是最后完成的深度而非最终节点），`speed.json` 含中位数。初始 1T、4T 三局几何平均分别为 **0.4786×、0.4931×**，均未达标。验收要求每个配置分别 ≥1.00×，固定第 1、2、4 局各至少 5 轮；中途短测不用于验收。不得把 perft 或短时 NPS 当作棋力。

## 对局预案（正式运行前另存不可变清单）

- 双方单线程、同一性能核轮流搜索，同网络、16 MiB Hash，关闭 ponder，每局清状态。建议 5 s + 50 ms/着，统一 Move Overhead。由外部裁判按墙钟扣时、检查合法性，先后手交换，每个开局两盘；不使用引擎估值裁决输赢。记录超时、崩溃和完整走子，正常规则含困毙、长将、长捉与 60 回合。若固定安全手数上限，事先公布并对双方一致。并发按互不重叠的物理核分配。
- 正式开始前固定双方文件及权重摘要、独立于测试局的多样开局集与生成方法、随机种子、时控、规则、样本数（至少 1000 对），保存清单与脚本。不得按胜率筛开局，不混入调参局，不中途可选停止。更新候选必须新建试验。
- 以每对两局 Rust 总得分除以 2 为观测值（胜 1 和 0.5 负 0），整对重采样 bootstrap，固定种子至少 20000 次；取双侧 2.5% / 97.5% 分位点后以 `400 log10(p/(1-p))` 转 Elo。置信区间下限至少 −10 Elo 且样本完整才通过。若样本退化或裁判失败则不作通过结论。最终报告保留原始胜和负、五项配对频数、故障计数和复算命令。
