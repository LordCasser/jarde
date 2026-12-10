# jarde

**jarde** 是纯 Rust、library-first、零 JVM 运行依赖的 JVM artifact 分析与按需反编译引擎，原生支持 `.class`、`.jar`、`.war`、Multi-Release JAR 与 `.jmod` 归档。核心库完全离线同步运行，不依赖宿主 JVM、外部反编译器或持久数据库，CLI（`jarde-cli`）与未来宿主/MCP 适配器均作为薄适配层位于引擎之外。

> **核心理念**：*Artifact as database, demand-driven reconstruction.*  
> 引擎只读请求真正需要的物理条目、Header、方法体与最小依赖闭包；所有扩展工作受 18 项显式预算与协作取消约束；无法证明的字节码显式以 `@bytecode` 与诊断原因保守降级，绝不静默伪造语义。

---

## 核心能力与分层架构

Workspace 采用单向无环六包分层（CI 依赖闭包门禁强制校验）：

```text
jarde-cli  ──▶  jarde (Facade / Engine / Bulk / SourceTree / Focus / Composite)
                  ├── jarde-java   (Region / AST / 证明门控 Java 7·8·17·21 恢复 / ClassUnit / Canonical & Ergonomic Emitter)
                  ├── jarde-jvm    (Demand Resolver / LoadDomain / CFG / jsr-ret 规范化 / Frame / SSA)
                  ├── jarde-query  (X0/X1 结构化 XRef / 11 类 consumer / 游标分页 / 线性归档扫描)
                  └── jarde-reader (Bounded Snapshot / rawzip + flate2 rust_backend / noak / 202 操作码符号反汇编 / Budget & FactsCache)
```

| 能力域 | 核心入口（Library / CLI） | 关键特性 |
| --- | --- | --- |
| **物理导航与下推过滤** | `list_class_candidates` / `list_class_declarations` / `list_class_*_filtered` / `list_members` · `list-classes` / `list-members` | 零 Header 候选盘点、线性归档扫描、按 `--prefix`/`--package`/`--contains` + `--offset`/`--limit` 下推跳过未命中类 Header、完整物理身份交接（绝不 first-wins 合并同名多 origin） |
| **结构 XRef 与三阶段组合查询** | `query` / `declaration_references` / `composite_query` · `references` / `composite` | X1 零 CFG/SSA/AST 隔离；11 类 consumer（Invocation/Field/Type/Constant/Exception/Signature/Annotation/InnerNest/Module/Bootstrap/Resource）；显式三阶段管线（结构过滤 → 声明/CHA-lite 派发解析 → 按需源码交付）与全维度绑定续页游标 |
| **符号化字节码反汇编** | `disassemble_method` / `disassemble_target_method` · `disassemble` | 覆盖全部 202 条 JVMS 操作码、无损 `JvmBytes` 常量池符号解析（含 1-hop `MethodHandle`）、`wide` 有效操作码、精确跳转目标与 JVMS §4.7.13 `LocalVariableTable` 局部名，零 IR/反编译开销 |
| **热区聚焦闭包（Focus）** | `FocusSession::{focus, export_hot_region}` · `focus` | 按类/方法种子有界扩展继承层次、出/入引用、同包、类内引用（`--include-same-class`）与外部符号摘要（`--include-external`），支持容量/覆盖感知的会话温复用与窗口化懒恢复 |
| **按需 Java 源码恢复** | `recover_target` / `class_source` / `export_source_tree` / `recover_all` · `recover` / `class-source` / `source-tree` / `export` | 支持单方法、单类、整包 `.java` 源码树 + 机器可读 `manifest.json` 及流式 JSONL 批量导出；双呈现风格（`canonical` 全限定锚定 / `ergonomic` 安全导入与简化）；源码目标支持 Java **`7` / `8` / `17` / `21`**（含 `StringConcatFactory`、`record`、`sealed`、`switch` 表达式、`instanceof` 绑定与 Java 21 pattern switch 已证子集） |
| **显式解析环境与 Boot 域** | `EnvironmentRequest::with_boot_domain` / `LoadRoot::{jar_root, jmod_classes}` · `--boot-jar` / `--boot-jmod` | 纯声明式 `ParentFirst` 委派（永不探测 `JAVA_HOME`），内置实机核验的 JDK 8（326 行）与 JDK 23（333 行）核心标准库直接父类型表，支持显式挂载真实 `rt.jar` / `java.base.jmod` |

---

## 正确性契约（必读）

恢复报告独立表达 **representation / quality / content / syntax / compile / semantic / verification / coverage / execution / diagnostics** 多个正交平面：

- **`Produced`、`contains_statements`、`Structured` 或 `Complete` 均不等于可编译或语义等价**；
- 生产引擎从不执行被分析字节码，也不运行 JVM verifier（`verification` 恒为 `NotPerformed`）；
- 需要语义等价证明时，必须保留原 `.class` 并执行隔离 `javac` 重编译 + `java -Xverify:all` 运行比对（见 [`benchmarks/oracle_suite.py`](benchmarks/oracle_suite.py) 与 [recovery-validation](openspec/specs/recovery-validation/spec.md)）。

---

## Benchmark 摘要（2026-12-10）

同机实测 `jarde 78cf992e`（`--release --locked`）vs `jadx 1.5.7`（`--no-res`，OpenJDK 23.0.1，Apple Silicon arm64，12 cores）：

| 维度 | 场景 / 语料 | `jarde` | `jadx 1.5.7`（对照） | 说明 |
| --- | --- | ---: | ---: | --- |
| **按需单类（冷进程，n=10）** | `bcprov` (`ASN1Object`) | **16.0 ms / 23.8 MiB** | 919.0 ms / 401.2 MiB | **57.4× 更快，16.8× 更低 RSS** |
| **按需单类（冷进程，n=10）** | `guava` (`Joiner`) | **34.1 ms / 29.5 MiB** | 1,008.3 ms / 400.0 MiB | **29.6× 更快，13.6× 更低 RSS** |
| **按需单类 + JDK 23 JMOD** | `gson` (`JsonParser` + `java.base.jmod`) | **55.5 ms / 63.7 MiB** | — | 显式挂载 19.7 MiB / 7,645 条目模块 |
| **反汇编 / 下推分页 / Focus** | `codec` / `guava`（冷进程，n=10） | **6.4–14.4 ms / 6–18 MiB** | — | `list-classes --limit 10` 仅读 10 个 Header |
| **整包 `.java` 源码树（-j 6）** | `gson-2.13.2.jar`（204 类） | **0.66 s / 63 MiB** | 0.98 s / 388 MiB | **1.48× 更快，6.2× 更低 RSS** |
| **整包 `.java` 源码树（-j 6）** | `guava-33.4.8-jre.jar`（1,968 类） | 7.99 s / **226 MiB** | **2.40 s** / 1,513 MiB | **6.7× 更低 RSS**；整包吞吐仍有并行优化空间 |
| **整包 `.java` 源码树（-j 6）** | `S2-009.war`（7,200 类，53 roots） | 43.71 s / **1,126 MiB** | **5.10 s** / 3,835 MiB | **3.4× 更低 RSS**；100% 物理类交代（41,882 结构化方法） |
| **受控语义等价预言机（22 组）** | Java 8 / 11 / 17 / 21 隔离重编 + `-Xverify:all` | **19/22 EQUIV · 0 值错误**\* | 12/22 EQUIV · **4 静默错误** | \*`jarde` 1 处 `WRONG_OUT` 仅未折叠泛型嵌套类反射名 |

![jarde vs jadx benchmark](docs/benchmark_all.png)

完整数据表、多 worker 扩展性、22 组逐案差异与复现命令见 [**Benchmark 报告**](docs/benchmark.md)、[**复现套件**](benchmarks/README.md) 与 [**Benchmark 协议**](openspec/benchmark-protocol.md)。

---

## 快速上手

### 1. 构建要求

- **Rust**：Edition 2024，MSRV **1.88.0**，64-bit 平台（Linux x86_64 CI 验证，macOS arm64 本地复核）。
- 生产构建完全离线，不触发网络或 JVM 调用。

```sh
cargo build --release -p jarde-cli --locked
```

### 2. CLI 任务命令

`jarde-cli` 提供 11 个面向任务的友好子命令（退出码：`0` 完整完成、`1` 交付 I/O 失败、`2` 参数/输入错误、`3` 名称歧义、`4` 执行未完整/部分交付），同时保留 `--request FILE` / stdin 的底层 JSON 控制面（18 项 limit 逐项必填）：

```sh
CLI=target/release/jarde-cli

# 1. 下推过滤 + 分页列类（仅读命中页的 Class Header）
$CLI list-classes --input app.jar --evidence declarations \
  --prefix com/example/service --limit 20 --format json

# 2. 查看单个类的成员与物理方法身份
$CLI list-members --input app.jar --definition @definition.json --format json

# 3. 符号化反汇编（202 操作码 + 常量池解析 + LVT，零 IR 开销）
$CLI disassemble --input app.jar --class com/example/Main \
  --method run --descriptor '([Ljava/lang/String;)V' --format text

# 4. 单类 / 单方法源码恢复（支持 --style canonical|ergonomic 与 --boot-jmod）
$CLI class-source --input app.jar --policy plain-jar \
  --class com/example/Main --style ergonomic --source-target 17 --format text

$CLI class-source --input app.jar --policy plain-jar \
  --boot-jmod /path/to/java.base.jmod --release 23 \
  --class com/example/Main --style ergonomic --format text

# 5. 热区聚焦（类/方法邻域闭包 + 类内边 + 外部符号）
$CLI focus --input app.jar --policy plain-jar --class-name com/example/Main \
  --direction foreground --include-same-class --include-external --format json

# 6. 整包 .java 源码树与机器可读 manifest
$CLI source-tree --input app.jar --policy plain-jar --style ergonomic \
  --jobs 4 --output-dir ./out-src --manifest ./out-src/manifest.json --format json

# 7. 流式 JSONL 批量导出（逐方法报告 + 四平面 + 诊断）
$CLI export --input app.jar --policy plain-jar --jobs auto --output ./out.jsonl

# 8. 结构 XRef 与三阶段组合查询
$CLI references --input app.jar --class-name com/example/Base --member method \
  --member-name foo --descriptor '()V' --consumer invocation --format text
$CLI composite --input app.jar --class-name com/example/Base --member method \
  --member-name foo --consumer invocation --resolve --recover-mode method --format json
```

### 3. Rust Library 示例

仓库内置 7 个可编译检查的公共 API 示例（`examples/`）：

```sh
cargo run --example inspect_class_header -- tests/fixtures/historical/ecj-4.6.1/v52/HistoricalControlFlow.class
cargo run --example navigate_artifact -- fuzz/corpus/query/minimal-jar
cargo run --example task_operations -- tests/fixtures/historical/ecj-4.6.1/v52/HistoricalControlFlow.class
cargo run --example resolve_and_analyze -- tests/fixtures/historical/ecj-4.6.1/v52/HistoricalControlFlow.class
cargo run --example class_source_file -- tests/fixtures/historical/ecj-4.6.1/v52/HistoricalControlFlow.class
```

---

## 当前契约版本与文档导航

当前引擎契约版本：`RECOVERY_SEMANTICS = 103` · `RESOLUTION_SEMANTICS = 6` · `ARTIFACT_SCHEMA = 15` · `QUERY_ENGINE_SCHEMA = 3` · `SOURCE_TREE_MANIFEST_SCHEMA = 1` · `COMPOSITE_QUERY_SCHEMA = 1`。

| 文档 | 内容 |
| --- | --- |
| [能力与支持边界](docs/support-matrix.md) | 输入格式、版本、查询、解析、反汇编与恢复边界总表 |
| [Benchmark 报告](docs/benchmark.md) · [复现套件](benchmarks/README.md) | 2026-12-10 实测性能/内存/按需延迟/22 组语义预言机 |
| [工作交接与剩余债务](handoff.md) | 当前基线、验证门禁、已归档里程碑与下一步重点 |
| [OpenSpec 规格入口](openspec/README.md) | 28 份现行行为主规格与归档纪律 |
| [总体架构基线](JVM_Rust_Engine_Final_Architecture.md) | 架构不变量（I1–I12）、模块职责与数据流设计 |
| [Benchmark 协议](openspec/benchmark-protocol.md) | 语料校验、测量口径与解读红线 |
| [依赖选型与验收映射](openspec/dependencies.md) · [acceptance](openspec/acceptance.md) | 第三方依赖准入边界与 A01–A18 验收映射 |
| [Clippy 清债记录](docs/clippy-debt.md) | CI 全局 Clippy 例外 29 → 0 清零历程 |

## 本地验证门禁

```sh
cargo fmt --all -- --check
cargo clippy --offline --workspace --all-targets --all-features --locked -- -D warnings
openspec validate --all --strict --no-interactive
cargo test --offline --workspace --locked
cargo clean --offline && rm -rf fuzz/target
```
