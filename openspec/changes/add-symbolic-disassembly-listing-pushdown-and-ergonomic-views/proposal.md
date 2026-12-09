## Why

`jarde` 作为 `reverse-engine` 的纯 Rust JVM 分析与反编译引擎库，在面对真实中型/大型 JAR 及 `@bytecode` 拒绝方法时，存在四处面向宿主与下游调用方的核心能力缺口：

1. **缺少符号化字节码反汇编（P0-3）**：当方法降级为 `@bytecode` 时，现有 `Engine::inspect_method_bytecode` 仅返回数字 `opcode: u8` 与原始偏移 `operands_span`，无法呈现助记符、已解析常量池符号/字面量、跳转目标 BCI、局部槽位/LVT 名称与异常表，导致下游在 `@bytecode` 方法上陷入不可读死胡同。
2. **类列举缺少过滤与分页下推（P1-2A）**：`Engine::list_class_candidates` 与 `Engine::list_class_declarations` 只能一次全量返回所有类；在 `reverse-engine` worker 需要将响应控制在有界字节配额内时，被迫先全量读取/物化数百上千个类头再裁切。
3. **`FocusSession` 缺少同类调用/字段边与外部符号摘要（P1-2B）**：自包含工具方法或仅调用 JDK/外部库的方法在 `OutgoingCalls` 策略下返回空边集，缺少可选的同类引用边与外部符号引用摘要。
4. **单类/单方法视图缺少 `EmissionStyle::Ergonomic` 及两处发射瑕疵（P2-1）**：仅 `source_tree` 与 `focus` 支持 `Ergonomic` 风格，高频调用的 `class_source` 与 `recover_method` 无法按需输出精简可读风格；此外 `emit/mod.rs` 的 `else if` 闭合大括号丢失整层 `4 * indent` 缩进，且 JDK 7/8 `javac` 产生的相邻同类型 `checkcast` 在 `render_checkcast_value` 中被叠加成冗余双重强转 `(byte[]) (byte[]) x`。

## What Changes

- **符号化字节码反汇编（`jarde-reader`、`jarde`、`jarde-cli`）**：
  - 在 `jarde-reader::classfile` 统一维护 JVMS §6.5 助记符与 `newarray` 元素类型表，基于既有 `ClassFacts` + `MethodCodeFacts`（无损保留 `JvmBytes`、`MethodHandle` 严格 1 跳非递归、按 `effective_opcode` 确定性分派、遵循 JVMS §4.7.13 `store` 下一指令 LVT 区间）构建结构化 `MethodDisassembly` 与可读文本 `text`，零重复解码器、零双扣 `OutputBytes`/`ClassBytes`；
  - 暴露 `Engine::disassemble_target_method`（按 `ClassTarget` + `MethodSelector`）与 `Engine::disassemble_method`（复用 `bind_class` + `resolve_body_name`，支持类/方法歧义返回 `Ambiguous` 与截断成员表返回 `Incomplete`），并在 `jarde-cli` 增加 `disassemble` 子命令（`--class` 支持名称或 `PhysicalDefinitionId` JSON）。
- **类列举过滤与分页下推（`jarde`、`jarde-cli`）**：
  - 新增 `ClassFilterBasis`、`ClassListingFilter`（多条件逻辑 AND）、`ClassListingPage`（拒绝 `limit == Some(0)`）及 `PagedClassCandidateListing`（仅列 `.class` 候选，拒绝 `DeclaredName` 与无路径 `StandaloneClass` 非空过滤）与 `PagedClassDeclarationListing`；
  - 新增 `Engine::list_class_candidates_filtered` 与 `Engine::list_class_declarations_filtered`，在 `CandidatePath` 模式下过滤与分页剪枝先于 `.class` 头读取；同步为 `jarde-cli list-classes` 增加 `--prefix`/`--package`/`--contains`/`--match-basis`/`--offset`/`--limit`（无参数时保持既有输出不变）。
- **`FocusStrategy` 扩展同类边与外部符号摘要（`jarde`、`jarde-cli`）**：
  - 在 `FocusStrategy` 新增 `SameClassRefs` 与 `ExternalSymbols`（不改动 `FocusWindow` 字段布局），同步扩展 `ClosureCoverage`、`RegionCoverage`（`SAME_CLASS_REFS` / `EXTERNAL_SYMBOLS`）、`HotRegion`（全核覆盖合并语义、方法级种子不污染类级热区也不误命中类级边、合并单次扫描、数组描述符剥离元素类后判定外部性）与 `FocusClosure.external_symbols`；在 `jarde-cli focus` 增加 `--include-same-class` 与 `--include-external`。
- **单类/单方法 `EmissionStyle::Ergonomic` 与两处发射修复（`jarde-java`、`jarde`、`jarde-cli`）**：
  - 在 `jarde-java` 新增 `format_ergonomic_source_with_import_scope`、`format_ergonomic_method`（支持裸方法体顶层 `{` 尾部 `return;` 省略），以及保持 `class_map` / 序列化派生区间 / `RecoveryArtifact.binding` 自洽的 `jarde-java` 侧应用方法；
  - 新增 `Engine::class_source_with_style`、`Engine::recover_method_with_style`、`Engine::recover_target_with_style` 与 CLI `--style canonical|ergonomic`（显式默认 `canonical`，与 `Ergonomic` 冲突的 `SourceMap` 请求直接拒绝为 `InvalidInput`）；
  - 修复 `crates/jarde-java/src/emit/mod.rs` 的 `else if` 闭合大括号缩进错位，修复 `crates/jarde-java/src/method_build/lower.rs`（`render_checkcast_value`）折叠相邻同类型无泛型覆写 `checkcast` 并保留派生 BCI 锚点，递增 `RECOVERY_SEMANTICS`（`100 -> 101`）并更新两处固化旧输出的既有测试。

## Non-Goals

- 不在 `jarde` 内引入 MCP、RPC 或任何 `reverse-engine` 宿主协议依赖。
- 不改变既有 `ClassSourceRequest`、`FocusWindow` 字段布局，不改变现有 `Engine::class_source` / `Engine::recover_method` / `Engine::list_class_*` 默认语义。
- 不改动 `enumswitch.rs` 已测试的 `jre_enumswitch_shape` 诊断契约，也不弱化 `ergonomic.rs` 对继承成员作用域的保守类型绑定安全守卫。
- 不在反汇编中额外解析类级 `BootstrapMethods` 属性表（`InvokeDynamic`/`Dynamic` 保留常量池索引与名称/描述符）。
- 不在本次变更中扩充 `assignability.rs` JDK 层次或 JDK boot-domain 辅助（归属 Change C）。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `classfile-inspection`: 新增受预算计费的符号化字节码反汇编能力，复用已有指令与常量池/LVT/异常表解码。
- `artifact-views`: 新增类候选与类声明列举的过滤与分页下推契约，支持在物化/读头前剪枝并报告精确分页状态。
- `focus-hot-regions`: 新增 `SameClassRefs` 与 `ExternalSymbols` 显式聚焦策略及对应热区覆盖位与外部符号输出（归档提示：本规格依赖未归档变更 `fix-focus-hot-region-truncation-coverage` 先行同步至 `openspec/specs/focus-hot-regions/spec.md`）。
- `class-source-view`: 新增单类与单方法视图的可选 `Ergonomic` 输出风格契约，以及正确的 `else if` 缩进与无冗余同类型 `checkcast` 呈现。

## Impact

- `crates/jarde-reader/src/classfile.rs`、`crates/jarde-reader/src/inspect.rs`、`crates/jarde-reader/src/lib.rs`
- `crates/jarde-java/src/artifact.rs`（`RECOVERY_SEMANTICS` 100→101）、`crates/jarde-java/src/emit/mod.rs`、`crates/jarde-java/src/emit/ergonomic.rs`、`crates/jarde-java/src/method_build/lower.rs`、`crates/jarde-java/src/class_unit/source_model.rs`、`crates/jarde-java/src/report.rs`、`crates/jarde-java/src/lib.rs`
- `src/facade.rs`、`src/focus/mod.rs`、`src/focus/hot_region.rs`、`src/focus/session.rs`、`src/lib.rs`
- `crates/jarde-cli/src/task.rs`、`crates/jarde-cli/src/main.rs`
- 既有测试显式更新：`tests/recover_covariant_array_store_receiver.rs`（`L222, L427`）、`tests/recover_loop_else_if_early_returns.rs`（`L291-329` 共 8 处缩进常量），以及新增单测、端到端集成测试与重编译回归测试。
