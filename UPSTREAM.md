# 上游同步说明

## 已对照的版本

- [Pikafish 24d602e5](https://github.com/official-pikafish/Pikafish/tree/24d602e583645eec55e82eba0966fbc07856962f)，完整提交 `24d602e583645eec55e82eba0966fbc07856962f`。Rikafish 是独立 Rust 移植，不是官方版本，不链接、调用或捆绑 Pikafish 可执行文件。`.local/` 是可删除的本机对照环境，不进入 Git。
- [master-net](https://github.com/official-pikafish/Networks/releases/download/master-net/pikafish.nnue) 是可变地址。此次使用 50,308,806 字节的 Zstandard 文件，SHA-256 `071aefc0730e124876a97609a4a75624d62fa5d3155858c9646a1a8272e9e458`。`scripts/net.py` 在覆盖前校验；运行时允许通过 `EvalFile` 加载同架构的其他权重，不强制同一摘要。
- `tests/positions.fen` 取自本次上游 `src/benchmark.cpp` 的 Defaults（Chinese Chess Perft Results）。`tests/reference.tsv` 按相同行序记录上游 perft(3) 总数及未缩放的 NNUE 内部值；`none` 意味着将军状态不作静态估值。

## v0.1.2 增量对照

[24d602e583645eec55e82eba0966fbc07856962f → b9efe77830495d2ebdba9a8bbfc13b865477cb34](https://github.com/official-pikafish/Pikafish/compare/24d602e583645eec55e82eba0966fbc07856962f...b9efe77830495d2ebdba9a8bbfc13b865477cb34) 共 10 个提交。以下是按行为移植的范围，不代表整个 C++ 仓库已合并。原有测试数据和权重基线不变。

| 提交 | 处理及 Rust 对应位置 |
| --- | --- |
| `495b9310fdce` | 不适用。只改 MSYS2 的 GCC 链接并行度；本项目 `Cargo.toml` 使用 rustc ThinLTO，不经过该 Makefile。 |
| `ae84705d3c61` | 不适用。上游 pyshbench 无法绑核时只警告一次；`scripts/speed.py` 的固定核对照要求绑核成功，不降级为无约束测速。 |
| `b89273e385f8` | 已等价。`src/nnue/mod.rs` 的 `Network::read` 校验后直接构造网络，没有单行初始化包装。 |
| `97d70186305a` | 已移植。`src/nnue/kernels.rs::apply_single` 在 Apple ARM64 的单行加减循环中提前两块预取权重，每块 128 字节，不跨行；PRFM 本身不依赖 DotProd。 |
| `fd916a88b463` | 不适用。`src/tt.rs::Table::try_new` 用 Vec，不申请 Windows 大页权限，也没有需关闭的进程令牌。 |
| `2ad59c460902` | 不适用。`scripts/speed.py` 不解析 Windows CACHE_DESCRIPTOR 或上游的 CPU 名称结构。 |
| `d28c9fe605a8` | 不适用。`scripts/speed.py` 报中位数与几何平均比，不计算 pyshbench 的均值置信区间。 |
| `6babf5cf685a` | 不采用。原版为 Linux x64 禁用 PIE；`scripts/package.py` 保持 Rust 平台默认的地址随机化支持，不将 C++ 链接参数套用到发布版。 |
| `24f66dc6cc02` | 按用途移植。`src/search/ordering.rs::Correction::learn` 在奖励为零时跳过两次写入；普通截断奖励始终非零。`src/rules.rs::History` 已只压入键、走法和将军标记，无上游 StateInfo；`src/nnue/features.rs::Active` 改存紧凑快照，不再复制完整 Board。 |
| `b9efe7783049` | 按用途移植。`src/nnue/features.rs::changed_squares` 直接比较棋子编号，x64 用 SSE2，其余用分块字比较；尾块重叠但不越界。保留 `src/board.rs` 的 90 格数组，不扩成 128 格。双方均重算时跳过旧局面扫描。 |

## 维护边界

| 上游 | Rust | 回归标准 |
| --- | --- | --- |
| attacks, bitboard, movegen, position | `src/attacks.rs`, `src/board.rs` | FEN、合法着、走子后状态、perft 根节点分项 |
| position: rule_judge / chased | `src/rules.rs` | 独立复现重复、长将、长捉、60 回合及子力不足的棋谱 |
| nnue/features | `src/nnue/features.rs` | 排序、有效格、镜像、威胁对、维度；`MIRROR` 由走子同步维护 |
| network, nnue_architecture, evaluate | `src/nnue/mod.rs` | 分层文件头、回退表、量化及缩放；不同网络不能沿用旧缓存 |
| simd, layers | `src/nnue/kernels.rs` | 同一组测试分别运行通用构建、AVX2 和 AVX-VNNI 构建 |
| search, movepick, history, tt | `src/search.rs`, `src/search/ordering.rs`, `src/tt.rs` | 分别测固定节点耗时、等时棋力和战术棋谱，不要求同一 PV |
| timeman, thread, numa | `src/time.rs`, `src/search/pool.rs`, `src/numa.rs` | 双边时钟、节点时钟、并发停止、线程绑定和扩展性 |
| uci, engine, benchmark | `src/main.rs`, `src/protocol.rs`, `src/diagnostics.rs` | `scripts/protocol_test.py` 对照 2026-09-25 普通版的 20 行选项，`tests/uci-20260925.txt` 保存 Windows x64 注册样本。GitHub master 的 11 项不是该版本的对照基准 |

## 验收版构建与复核

本机根目录 `Rikafish.exe` 是独立的 Windows GNU PGO 构建，非 `target/release` 的普通构建。基线编译命令在 `reports/baseline/PLAN.md`。复现时保留冻结程序，新版本使用不同输出名，不要覆盖正在对局的可执行文件。

1. 使用 Rust 1.101.0、`x86_64-pc-windows-gnu`、LLVM 23.1.8。先 `cargo fetch --locked`，再用 `python scripts/net.py` 核对权重。`scripts/pgo.py` 的编译阶段为离线模式。
2. 准备 Rust `llvm-tools-preview` 的 `llvm-profdata.exe` 和 MSYS2 UCRT64 `compiler-rt` 23.1.8-2 的 `libclang_rt.profile-x86_64.a`。本机分别在 `.local/pgo/verified/` 下和 `.local/pgo/libprofile.a`；外部工具可通过 `--profdata`、`--rt` 指定。构建日志及精确摘要在 `reports/candidate/pgo-build.log`。
3. `python scripts/pgo.py --out .local/rebuilt.exe`。GNU 目标缺少 profiler_builtins，脚本只对插桩子进程启用 `-Zno-profiler-runtime` 并链接上述运行库。用 258 个独立局面 `bench 16 1 12500 tests/speedtest.fen nodes` 生成统计，再用 profile-use 构建；正式二进制不链接插桩库。工具链、路径、CPU 和运行环境会影响二进制摘要。
4. 按 README 复测，将 `--rust` 指向实际候选。两次测速的原始文件和摘要见 `reports/speed/signs/`、`reports/speed/signs-confirm/`。`tests/speedtest.fen` 来自同一上游 `src/benchmark.cpp` 的 `BenchmarkPositions`，空行区分五场棋；三局测速样本未用于插桩训练。

## 配对对局

正式方案在 `reports/arena-001/plan.json`，摘要在 `frozen.json`。Windows 本机使用 Python 3.13、NumPy 2.5.5，另执行 `python -m pip install --only-binary=:all: --target .local/arena pyffish==0.0.91`。裁判使用 1 至 10 的行号，由 `scripts/arena.py` 转换 UCI 0 至 9 行号。单盘文件 `gNNNN-0.json`、`gNNNN-1.json` 是同一开局互换先手的两盘，含开局全谱、每着纳秒耗时、时钟余额、终局 FEN 和判罚原因。两组试赛不进入统计。

- 首次冻结用 `python scripts/arena.py freeze reports/arena-001`，已有目录禁止重复冻结。核验器绑定了候选、对手、权重、脚本和裁判模块的路径与摘要。移动机器后应保留原始记录，另建独立实验，不能替换已有清单。
- 运行或恢复用 `python scripts/arena.py run reports/arena-001`。先确认没有活跃的比赛进程；完成的棋谱不会覆盖。比赛过程中不能修改冻结文件。不要在核验完成前删除 `.local/`。
- 完整赛后执行 `python scripts/arena.py audit reports/arena-001`，逐着重放所有对局，并按开局对重采样 30,000 次。胜率变换为 `400 log10(p/(1-p))`，双侧 95% 置信区间下限须至少 −10 Elo；只有结果文件中的 `passed` 为真才算通过。候选更新时需重新测速、冻结并重跑完整试验，禁止将两版棋谱混用。

## 更新流程

1. 在独立上游检出中记录新 SHA，比较上表中的源码差异。优先处理规则及特征变更，再移植搜索调整。不要直接以可变的 master 作为基准版本。
2. 若权重改变，先核对官方发布的摘要、许可及上游对应的文件头。新架构应独立解析，保留旧格式的测试；不要删除版本、层哈希、长度或回退表检查来强行加载。先用单独文件和 `--net` 跑对照，验证后才更新下载脚本的摘要、此文档及参考值。
3. 构建对应上游原生版本。在项目根目录执行 `python scripts/compare.py PATH_TO_PIKAFISH --rounds 0`，它对同一网络逐局比较每一步 perft(3) 分项和原始分数。若有差异，先判断是否上游有意改变，再更新固定样本。另运行 `cargo test --locked -- --include-ignored`，包括跨局面和父子节点增量与重算的一致性检查。
4. 保留上一版二进制，固定逻辑核、线程、Hash 和网络重复测速。以同开局交换先后手、等时限的引擎对局检验搜索调整，记录胜和负与置信区间。仅凭 NPS、深度或若干最佳着一致不能认定棋力追平。

## 归属

Rikafish, Rust adaptation and modifications, 2026. Derived from Pikafish and Stockfish (Copyright © 2004–2026 the Stockfish developers; see `AUTHORS`), under GPL v3 or later; see `LICENSE`. 继承的内容包括特征索引、网络布局与常数、材料和 WDL 参数、规则处理及测试局面。Rust 走法表、增量缓存、搜索与 UCI 实现并非上游逐行翻译。权重不在 GPL 源码许可范围内，另见 [NNUE-License](https://github.com/official-pikafish/Networks#nnue-license)。
