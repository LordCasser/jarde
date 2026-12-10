# Jarde 工作交接单（Handoff · 2026-12-10）

## 1. 当前基线与工程红线

- **最高约束**：[`AGENTS.md`](AGENTS.md)（第一性原理、单一所有者、禁止样本专属 BCI/fixture 指纹、结构化类模型、完成 Rust 验证后必清 `target/` 与 `fuzz/target/`、OpenSpec 净契约归档纪律）。
- **核心定位**：纯 Rust、library-first、零 JVM/网络/协议依赖的 JVM artifact 分析与按需反编译引擎；MCP/多后端宿主包装由 `reverse-engine` 侧独立承接，本仓不引入任何 MCP/宿主协议依赖。
- **契约版本**：`RECOVERY_SEMANTICS = 102`、`RESOLUTION_SEMANTICS = 6`、`ARTIFACT_SCHEMA = 15`、`QUERY_ENGINE_SCHEMA = 3`、`SOURCE_TREE_MANIFEST_SCHEMA = 1`、`COMPOSITE_QUERY_SCHEMA = 1`。
- **OpenSpec 状态**：全部已完成变更均已同步并归档至 [`openspec/changes/archive/`](openspec/changes/archive/)（活跃变更 `0` 项，主规格 **28 份**，`openspec validate --all --strict --no-interactive` 全绿）。
- **Clippy 门禁**：CI 全局 `-A` 豁免已归零（`29 → 0`，裸 `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` 生效，记录见 [`docs/clippy-debt.md`](docs/clippy-debt.md)）。

---

## 2. 已完成里程碑总览（均已归档）

1. **基础引擎与架构收敛（P0–P5 / `restructure-demand-driven-recovery` S0–S6）**：
   - 六包单向分层（`jarde-reader` ← `jarde-query` ← `jarde-jvm` ← `jarde-java` ← `jarde` ← `jarde-cli`），18 项显式预算与协作取消，默认关闭且单一所有者的 `FactsCache`，`ClassUnit` 结构化单遍发射器与 `ClassSourceMap`，三阶段组合查询 `src/query_pipeline.rs`。
   - 门面收薄与可见面收口（`migrate-facade-proofs-and-hygiene-debt`）：5 个内部证明模块封为 `pub(crate)`，`jarde-java` `#[doc(hidden)]` 棘轮收紧至 `<= 15`（实测 12），CI 全局 Clippy 豁免清零。
2. **验证矩阵、源码树、现代语法与证明观察（`JV-A`–`JV-D`）**：
   - 三编译器语义矩阵（Corretto 8 + JDK 23 `--release 8` + JDK 23 native）、整包 `.java` 源码树与机器可读 `manifest.json`（`src/source_tree.rs`）、Java 11 `StringConcatFactory`、Java 17 `record`/`sealed`/`switch` 表达式/`instanceof` 绑定、Java 21 单类型/双基本数组/显式 `null`/单守卫/record 解构 pattern switch、只读 `ProofObligations` 观察。
3. **真实语料正确性与性能优化（2026-12-08 至 2026-12-10）**：
   - **恢复正确性与真 JAR 收口**：修复 `Ergonomic` 继承成员遮蔽（`Thread.State`）与包级 `record` 公开构造器可见性；修复桥方法隐藏、枚举常量体与嵌套 `record` 折叠、直接超类泛型 `super(...)` 与泛型数组静态方法、突兀 `finally` 与拆分 multi-catch、活旧值后缀与数组复合更新、A3 `SwitchMap` 折叠与 A5 直接超类构造。
   - **线性扫描与类源误判修复**：用 JVMS §4.7.6 `InnerClasses` 守卫消除普通工厂类误判 `Partial`；在 `jarde-reader` / `jarde-query` / `jarde-jvm` / `facade` 引入 `ContainerFactsHandle` 与 `ScanReadPolicy`，彻底消除大归档列类与扫描的二次方目录重扫；精确 CP 索引与发射器热路径优化。
   - **面向逆向分析与 Agent 消费的新能力**：完整 202 操作码符号化字节码反汇编（`disassemble`）、类清单下推过滤与分页（`list-classes --prefix/--package/--contains/--offset/--limit`）、`Focus` 热区增量闭包（`SameClassRefs` + `ExternalSymbols` + 容量/截断完备性修复）、单类/单方法 `Ergonomic` 视图（含三处闭合同包作用域守卫、修复 `else if` 缩进与折叠相邻重复 `checkcast`）。
   - **JDK 平台父类型表与声明式 Boot 域**：离线实机核验扩充 JDK 8（326 行）/ JDK 23（333 行）标准核心直接父类型表；公开 `ROOT_CONTAINER`、`LoadRoot::{jar_root, jmod_classes}`、`BOOT_LOADER_ID`、`EnvironmentRequest::with_boot_domain` 并接入全部 6 个环境类 CLI 子命令（`--boot-jar` / `--boot-jmod`）。
4. **文档与可复现 Benchmark 重写（2026-12-10）**：
   - 新增零外部依赖的可复现套件 [`benchmarks/`](benchmarks/README.md)（`run_benchmark.py`、`oracle_suite.py`、`render_charts.py`），重测 6 个真实 JAR/WAR 与 22 组 Java 8/11/17/21 受控预言机，刷新 [`docs/benchmark.md`](docs/benchmark.md)、[`docs/benchmark_all.png`](docs/benchmark_all.png)、[`openspec/benchmark-protocol.md`](openspec/benchmark-protocol.md)、[`README.md`](README.md) 与 [`docs/support-matrix.md`](docs/support-matrix.md)。

---

## 3. 已知债务与后续独立闭环

1. **大包多线程 `source-tree` / `export` 并发争用与吞吐优化**：
   - 2026-12-10 基准实测显示：按需单点延迟（6–34 ms）与峰值内存（低 2.6–17×）表现优异，但大包整包导出存在明显扩展性瓶颈——`bcprov` `source-tree` 出现 `j1 = 16.12 s` 快于 `j6 = 20.75 s`（0.78×），`export` 在 `w=4/8` 扩展停滞（且 `RecoveryEvidenceRequest::all()` 使 `S2-009.war` JSONL 流达 6.56 GiB）。
   - 后续按独立 OpenSpec change 剖析热点（`FactsCache` / `OperationLedger` 锁粒度、类级泛型/引用普查复用、以及 `export` 可选 `--evidence essential|all` 开关）。
2. **泛型静态嵌套类折叠与长尾语法恢复**：
   - 受控预言机 22 组中，`A5_GenericsAndBridge` 因未折叠泛型静态嵌套类导致 `getSimpleName()` 保留 `$` 前缀；`A2_ExceptionsAndTwr`（无调试信息 TWR + 抑制异常组合）与 `D2_IrreducibleControlFlow`（不可规约异常循环）保持显式 `@bytecode` 保守引用。按需拆独立证明闭环推进。
3. **历史遗留局部 `#[allow(clippy::...)]` 属性**：
   - CI 全局豁免已归零；仓库基线遗留的少量文件级/函数级局部 `#[allow]` 随各自所属模块改动增量清理。

---

## 4. 日常验证与磁盘纪律

```sh
# 静态与规格门禁
cargo fmt --all -- --check
cargo clippy --offline --workspace --all-targets --all-features --locked -- -D warnings
openspec validate --all --strict --no-interactive

# 全工作区测试（含 test-support 进程计数器的套件可加 -- --test-threads=1）
cargo test --offline --workspace --locked

# 复现 benchmark（需先 cargo build --release -p jarde-cli --locked）
python3 benchmarks/oracle_suite.py --jarde-bin target/release/jarde-cli --output /tmp/jarde-bench/oracle.json
python3 benchmarks/run_benchmark.py --jarde-bin target/release/jarde-cli --output /tmp/jarde-bench/perf.json

# 强制收尾清理（AGENTS.md 硬约束，防止 target/ 膨胀占满磁盘）
cargo clean --offline && rm -rf fuzz/target
```

> 截至 2026-10-19 的早期逐日交接快照保存在 [`docs/history/handoff-through-2026-10-19.md`](docs/history/handoff-through-2026-10-19.md)。
