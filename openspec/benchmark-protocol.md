# jarde Benchmark 协议（v2 · 2026-12-10）

本协议规定 `jarde` 性能、峰值内存（RSS）、交付构成与受控语义等价测试的统一测量方法、语料校验纪律与报告口径。所有正式轮次必须通过仓库内可复现套件 [`benchmarks/`](../benchmarks/README.md) 执行并保留完整 JSON 收据（受 `.gitignore` 规则约束，原始大体积输出留存本地，仓库仅入库人类可读 Markdown 报告与矢量/位图图表）。

## 1. 当前冻结基线

- **候选**：`78cf992e`（2026-12-10，`--release --locked`，`jarde-cli` SHA-256 `9a446cf04449428cafb979755e9c5b4e18df12b00839f2d2aab888210948b74d`）。
- **对照**：`jadx 1.5.7`（`/opt/homebrew/bin/jadx --no-res`）· OpenJDK `23.0.1` · `javac 23.0.1`。
- **完整结果**：见 [`docs/benchmark.md`](../docs/benchmark.md) 与 [`docs/benchmark_all.png`](../docs/benchmark_all.png)。
- **历史锚点**：`openspec/evidence/benchmark-ba2076a/` 与 `openspec/evidence/benchmark-d16419c/`（2026-09 测量，旧版无 `source-tree` 且 `export` 流载荷架构与现行不同）仅作历史记录保留，**不得与 v2 跨版本混读为性能涨跌**。

## 2. 真实语料与环境声明（每次测量前逐字节校验 SHA-256）

环境声明是测量承重件（决定容器遍历与类解析工作量），必须随收据一并记录并哈希：

| 语料 ID | 类型 | 字节数 | SHA-256（前 16 位） | 声明环境与物理范围 |
| --- | --- | ---: | --- | --- |
| `commons-codec-1.15.jar` | jar | 353,793 | `b3e9f6d63a790109` | `snapshot_all` + `plain-jar` |
| `gson-2.13.2.jar` | jar | 289,901 | `dd0ce1b55a3ed208` | `snapshot_all` + `plain-jar`（另设 `--boot-jmod java.base.jmod --release 23` 专项） |
| `commons-lang3-3.14.0.jar` | jar | 657,952 | `7b96bf3ee68949ab` | `snapshot_all` + `plain-jar` |
| `bcprov-jdk15on-152.jar` | jar | 2,903,072 | `5329ddefb3c92927` | `snapshot_all` + `plain-jar`（2,430 类；延续历史锚点） |
| `guava-33.4.8-jre.jar` | jar | 3,023,797 | `f3d7f57f67fd622f` | `snapshot_all` + `plain-jar`（1,968 类） |
| `S2-009.war` | war | 12,272,179 | `dda30ca7a2587391` | `artifact_tree(root)` + `explicit-classpath`（53 个显式 container root：`WEB-INF/classes/` + 52 个 `WEB-INF/lib/*.jar`，roots SHA-256 `8a44e50f18206335…`） |

> 任何语料字节与上表不符时，新收据必须显式声明新 SHA-256，不得沿用旧对照结论。

## 3. 五类标准测量维度

1. **整包 `.java` 源码树（`source_tree`）**：`jarde-cli source-tree --style ergonomic --jobs N` vs `jadx --no-res -j N`。同交付形态（落盘 `.java` 文件树），每格先逐配置预热 1 次，再交错执行 `n >= 3` 次独立冷进程；记录墙钟中位数/min–max、进程峰值 RSS（macOS `/usr/bin/time -l`、Linux `/usr/bin/time -v`）、退出码及 `manifest.json` 的物理类/折叠/失败/零引用文件与方法质量构成。
2. **流式批量导出扩展性（`bulk_export`）**：`jarde-cli export --jobs 1/2/4/8`，测量单线程至多线程扩展比、峰值 RSS 与 JSONL 体积/记录数；交付物与 `.java` 树不同，**单列不与 `jadx` 吞吐直接比胜负**。
3. **按需单点冷启动（`on_demand`）**：`n >= 10` 独立冷进程，覆盖同交付单位对照（`class-source --style ergonomic` vs `jadx --single-class`）、`--boot-jmod java.base.jmod --release 23`、单方法 `recover`、符号反汇编 `disassemble`、下推分页 `list-classes --prefix ... --limit 10`（核验实读 `class_headers`）以及 `focus` 热区闭包。
4. **受控语义等价预言机（`oracle_suite`）**：`benchmarks/oracle_suite.py` 自包含 22 组 Java 8/11/17/21 源码用例，隔离重编译（绝不将原 `.class` 放入重编译 classpath）并在 `java -Xverify:all` 下逐字节比对 stdout 与反射元数据。
5. **CI 固定形状计费回归**：[`tests/p5_bulk_corpus.rs`](../tests/p5_bulk_corpus.rs) 与 [`tests/p5_benchmark.rs`](../tests/p5_benchmark.rs)，零外部文件/JDK 依赖，守住确定性计费代理与默认零缓存/单调度器架构边界。

## 4. 测量纪律与解读红线

- **工具独占性**：`jadx` 启动期间可能绑定本地端口，计时期间任何时刻只允许运行单个 `jadx` 进程；正式采集期间避免并行编译等重负载干扰，并记录采集前后机器 load average。
- **指标严格分离**：
  - `Structured`、`Produced`、`contains_statements`、文件写出数与零引用比例均为**结构性/交付性指标**，**MUST NOT** 等同于可编译性或语义等价；
  - 语义等价只能由受控隔离重编译 + `java -Xverify:all` 运行对照证明，报告必须分开统计 `EQUIV`、`WRONG_OUT`（静默语义失真）与 `NO_COMPILE`（并区分带显式 `@bytecode`/诊断拒绝与静默报错）；
  - 预算计费代理（`archive_entries`、`read_bytes`、`analysis_steps`、`retained_bytes`）**MUST NOT** 混同于进程墙钟或峰值 RSS，也不得跨请求形状直接相减；
  - 诊断码（如 `resolution_definition_unbound`）标识该引擎版本在本次声明环境下的事实记录（例如多容器同名类遮蔽），**MUST NOT** 跨版本或脱离环境声明直接读作恢复失败。
- **诚实记录退化与未测项**：多 worker 争用、未覆盖语料或跳过的测试臂必须如实写入报告，禁止挑样本或事后改口径。
