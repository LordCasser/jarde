## Context

逐文件静态核对当前工作区确认了以下精确事实与边界：
1. **孤立目录与 `Budget::poll()` 有限超时漏洞**：`crates/class_unit/` 为未跟踪目录，仅含 229 行旧版 `record_unit.rs` 草案且零引用；`crates/jarde-reader/src/budget.rs:640-667` 对 `elapsed_millis >= 1000ms` 启用 `clock_stride_remaining = 63` 且未在 `Budget::usage()`、休眠、条件变量等待或 `RecoverySink` 回调边界失效，导致 `bulk::tests::infrastructure_drain_checks_the_original_elapsed_deadline_before_callbacks` 在超时后仍继续交付 4 条回调。
2. **根 crate 类型倒置与 6 处普查入口**：`src/facade.rs` 当前 34,786 行，四个证明批次直接依赖 `src/class_source.rs` 的领域类型与 `src/facade.rs:29735-29795` 的 4 个纯读事实 POD（`MemberBodyEvidence`/`ClassDeclarationItem`/`FieldItem`/`MethodItem`）；静态检查证实 `src/class_source.rs` 零依赖 `ArtifactSnapshot`/`Engine`/`jarde_query`/`ExactCensusIndex`。全部 `jarde-query` 普查严格收敛于 6 处调用点（`facade.rs:7589, 23060, 26223, 26378, 28244, 28405`）。
3. **源码守卫与 `#[doc(hidden)]` 棘轮约束**：
   - `tests/p2_contracts.rs:4693-4816` 锁定 7 个旧文件已删、禁止旧字符串拼接、锁定 5 个 `pub(crate) mod`、要求 `src/fact_port.rs` 仅经 `jarde_java::port` 导入，并限制生产代码 `#[doc(hidden)]` 数量；同时 8 个集成测试仍直接导入 `jarde_java::class_unit::*`、`report::recover_for_class_source` 与 `CapturedOuterReadInput`；
   - `tests/p5_benchmark.rs:2180-2186, 2486-2543, 3550-3574, 3846-3892` 禁止全仓出现 `"mod index"`，要求 `src/facade.rs` 保留**恰好一个** `impl Engine { ... }` 块声明全部 13 个 `ORDINARY_ENTRIES` + `recover_all` 且 `recover_all` 之外零 `bulk::` 引用，并将 `facts_cache` 词面锁定在 7 个白名单文件内。
4. **6 项 CI Clippy 豁免**：`.github/workflows/ci.yml:52-57` 豁免项中，当前未豁免 `>7` 参数函数约 134 处（集中于 `src/facade.rs`、`generic_source_proof.rs`、`class_source.rs`、`region.rs`、`source_proof.rs`、`report.rs`）；部分大枚举为 `pub enum`，装箱其变体会影响外部模式匹配签名，须区分内部枚举与公开枚举处理；MSRV 为 Rust 1.88.0（Edition 2024 已稳定 `let`-chains）。

## Goals / Non-Goals

**Goals:**
- 按闭合所有权单元将类级 Java 语义与提交逻辑彻底迁回 `jarde-java`，使 `src/facade.rs` 收敛为薄编排门面并显著下调 `#[doc(hidden)]` 棘轮；
- 修复 `Budget::poll()` 有限超时步长健全性缺陷、清除孤立目录并重测清零全工作区基线失败项；
- 最终以零 `-A` 豁免跑通 CI `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`。

**Non-Goals:**
- 不为迁移向 `crates/jarde-java/Cargo.toml` 引入 `jarde-query` 依赖；
- 不破坏公开 `jarde::*` / `jarde::class_source::*` / `jarde::facade::*` 路径或 JSON 线协议；
- 不通过全局/函数级批量 `#[allow(clippy::...)]` 或测试 `#[ignore]` 绕过质量门禁。

## Decisions

### 1. Track 1 — 孤立目录删除、有限超时步长修复与基线重测（Tasks H1–H3）
- **H1**：直接删除未跟踪目录 `crates/class_unit/`。
- **H2**：在单一所有者 `crates/jarde-reader/src/budget.rs` 中修复有限超时（`elapsed_millis`）的步长跳过漏洞——保留 `Deadline::Unlimited` 零系统调用快路径，对有限超时在 `usage()`、`Delivery::deliver`/协调器等待边界失效步长，或当缺乏实时界保障时将快路径严格限定为 `Deadline::Unlimited`，确保睡眠/阻塞后下一次 `poll()`/`charge()` 立即返回 `BudgetExceeded { ElapsedMillis }`。
- **H3**：在所有前置业务变更与 H2 落地后重跑完整工作区测试，逐根因建立真实失败清单并按单根因修复清零，同步更新 `handoff.md`。

### 2. Track 2 — 前置类型解耦 + `ClassScopeCensusPort` + 4 批闭合迁移（Tasks M0–M5）
- **M0（前置）**：将 `MemberBodyEvidence`/`ClassDeclarationItem`/`FieldItem`/`MethodItem` 迁至 `crates/jarde-reader/src/model.rs`，将 `src/class_source.rs` 纯模型与拼装辅助（除依赖 `ClassRef`/`EnvironmentRequest` 的 `ClassSourceRequest`）迁至 `crates/jarde-java/src/class_unit/source_model.rs`，在 `src/class_source.rs`/`src/facade.rs`/`src/lib.rs` 保留原样 `pub use`。
- **M1（`ClassScopeCensusPort`）**：在 `crates/jarde-java/src/port.rs` 定义纯 `jarde-reader`/`jarde-jvm` 领域值类型的 `pub trait ClassScopeCensusPort`（3 个方法统一覆盖全部 6 处普查：`census_owner_references`、`has_external_method_mentions`、`census_declaration_references`），由 `src/fact_port.rs`（或 `src/census_port.rs`，严禁命名 `index.rs`）实现根适配器并封装 `ArtifactSnapshot`、`EntryReadMode` 与 `Option<&ExactCensusIndex>`。
- **M2–M5（四批闭合迁移与渐进棘轮）**：
  - **M2（Batch A）**：迁移枚举、枚举 switch、桥、合成隐藏与直接 `@Override`（`facade.rs:16327-16929, 20028-20706, 21119-21265, 21720-21981, 22164-23242, 26188-26273` 及对应单测）至 `class_unit/channels/{enum_unit,synthetic_hide,initializers}.rs` 与 `bridge.rs`，棘轮下调至 `<= 100`；
  - **M3（Batch B）**：迁移 S2b 声明泛型与泛型调用组件（`facade.rs:16930-19982` 及对应单测）至 `class_unit/channels/generic_decl.rs`，棘轮下调至 `<= 80`；
  - **M4（Batch C）**：迁移嵌套/成员/匿名/双括号折叠（`facade.rs:3306-7893, 23243-28858`）至 `class_unit/channels/nested_family/`（经 `ClassScopeCensusPort` 与窄回调 `ClassUnitPreparationPort`），棘轮下调至 `<= 55`；
  - **M5（Batch D）**：迁移 `prepare_physical_class_source`、`FirstPassLedger`、`RootClassPlan`、全部 `commit_*` 与 record/sealed/assert 驱动（`facade.rs:7894-16326`）至 `class_unit/{driver,commit}.rs`（以具名 `PreparedClassUnit` 替代 8 元组返回），保持 `src/facade.rs` 单一 `impl Engine` 块及全部 13 个常规入口 + `recover_all`，将 `tests/p2_contracts.rs` 棘轮锁至 `<= 15`。

### 3. Track 3 — 渐进清零 6 项 CI Clippy `-A` 豁免（Tasks C1–C4）
- 安排在 M0–M5 之后执行以避免在即将迁移的代码上重复改造：
  - **C1**：清零 `needless_borrow` 与 `cloned_ref_to_slice_refs`；
  - **C2**：清零 `collapsible_if`（遵循 Rust 1.88.0 MSRV 兼容语法）；
  - **C3**：清零 `large_enum_variant`（私有/`pub(crate)`/`#[doc(hidden)]` 大变体 `Box` 化；若触及对外 `pub enum` 须显式评估不破坏公开模式匹配契约）与 `type_complexity`（具名结构/类型别名）；
  - **C4**：清零 `too_many_arguments`（提炼内聚上下文结构或所有者方法，严禁以新增 `#[allow]` 敷衍），同步清空 `.github/workflows/ci.yml:52-57` 全部 `-A` 标志与更新 `docs/clippy-debt.md`。

## Risks / Trade-offs

- **公开枚举 `large_enum_variant` 边界**：对 `pub enum` 的大变体装箱属于签名变更；C3 阶段对外部可见 `pub enum` 需单独复核（仅当无外部调用破坏或仅针对内部 crate 枚举时装箱）。
- **`p5_benchmark.rs` 源码守卫**：迁移全过程严禁引入 `mod index`、`thread::scope` 或在 `src/facade.rs` 拆分第二个 `impl Engine` 块，每批均执行 `p2_contracts` 与 `p5_benchmark` 双门禁校验。

## Migration Plan

严格按 Track 1（H1 → H2 → H3）→ Track 2（M0 → M1 → M2 → M3 → M4 → M5）→ Track 3（C1 → C2 → C3 → C4）顺序执行，每一步保持全绿可回退。

## Open Questions

无。
