## Why

经源码与架构审校核实，工作区存在四项相互独立但影响长期维护与持续集成门禁的架构与卫生债务：
1. **孤立未跟踪重复目录与有限超时时钟步长缺陷**：未接入 Cargo 的孤立目录 `crates/class_unit/`（仅含过时的 `record_unit.rs` 副本）残留在仓库内；且 `crates/jarde-reader/src/budget.rs:640-667` 的有限超时 `clock_stride_remaining` 缓存在线程休眠、等待条件变量或慢回调后仍跳过后续 63 次 `Instant::now()` 校验，直接导致 `bulk::tests::infrastructure_drain_checks_the_original_elapsed_deadline_before_callbacks` 失败并在生产上产生超时滞后交付风险；同时 `handoff.md` §2.9 所列旧失败清单（2026-12-02）已过时，需在真实工作区状态上重新基线排查。
2. **根门面承载类级 Java 语义导致 `src/facade.rs` 膨胀（34,786 行）与 `#[doc(hidden)]` 越界**：内部类折叠、合成访问器重写、枚举/密封类普查、S2b 泛型声明投影与 `prepare_physical_class_source` 仍滞留在 `src/facade.rs`（根本障碍不仅在于 6 处 `jarde-query` 普查，还在于 `src/class_source.rs` 的类源码领域模型与 4 个纯读事实 POD 定义在根 crate 形成依赖倒置），迫使 `crates/jarde-java` 暴露超过百处 `#[doc(hidden)]` 内部项并紧逼 `tests/p2_contracts.rs:4814` 棘轮上限。
3. **CI 仍保留 6 项全局 Clippy 豁免**：`.github/workflows/ci.yml:52-57` 仍以 `-A` 放行 `needless_borrow`、`cloned_ref_to_slice_refs`、`collapsible_if`、`large_enum_variant`、`type_complexity`、`too_many_arguments`，屏蔽了真实代码结构债务。

## What Changes

- **Track 1（工作区卫生与基线稳定：H1–H3）**：永久删除孤立目录 `crates/class_unit/`；根治 `crates/jarde-reader/src/budget.rs` 有限超时时钟步长漏洞（保持 `Deadline::Unlimited` 零系统调用快路径，补齐回归单测）；在变更落地后重测全工作区基线并按单根因清零真实失败项（更新 `handoff.md`）。
- **Track 2（闭合所有权单元迁移与棘轮下调：M0–M5）**：
  - **M0 前置解耦**：将 4 个纯读事实 POD（`MemberBodyEvidence`/`ClassDeclarationItem`/`FieldItem`/`MethodItem`）迁至 `jarde-reader::model`，将 `src/class_source.rs` 纯领域模型与拼装辅助迁至 `jarde-java::class_unit`，并在根 crate 原样 `pub use` 保持公开路径与 JSON 线协议 100% 不变；
  - **M1 端口解耦**：在 `crates/jarde-java/src/port.rs` 定义不依赖 `jarde-query` 的 `ClassScopeCensusPort`，由根适配器统一封装全部 6 处普查（复用 `ExactCensusIndex` 与 `EntryReadMode`）；
  - **M2–M5 四批闭合迁移**：按枚举/桥/隐藏与 `@Override` → S2b 声明泛型 → 嵌套/匿名成员折叠 → `prepare_physical_class_source` 与提交驱动的顺序迁移至 `crates/jarde-java/src/class_unit/`，逐步收敛 `#[doc(hidden)]` 并将 `tests/p2_contracts.rs` 棘轮锁至最终目标，将 `src/facade.rs` 瘦身为纯请求编排薄门面（保留 `tests/p5_benchmark.rs` 要求的单一 `impl Engine` 块与全部 13 个常规入口）。
- **Track 3（分批清零 CI 6 项 Clippy `-A` 豁免：C1–C4）**：在 M0–M5 迁移完成后按 `needless_borrow`+`cloned_ref_to_slice_refs` → `collapsible_if`（兼容 MSRV 1.88.0）→ `large_enum_variant`+`type_complexity`（区分内部枚举装箱与公开 `pub enum` 审慎评估）→ `too_many_arguments`（结构化上下文入参，禁用批量 `#[allow]`）顺序移除全部 `-A` 标志并更新 `docs/clippy-debt.md`。

## Non-Goals

- 不修改任何外部可观察 Java 源码恢复契约、JSON 线协议或公开 `Engine` 方法行为（故 `skip_specs: true`）。
- 不引入 `jarde-java -> jarde-query` 依赖，不破坏 `tests/p2_contracts.rs` 与 `tests/p5_benchmark.rs` 全部源码守卫。
- 不借清理 Clippy 豁免之际通过批量添加 `#[allow(...)]` 或 `#[ignore]` 掩盖问题。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

无（纯内部架构所有权迁移、计时缺陷修复与工作区/CI 卫生重构，不改变外部行为规格）。

## Impact

涉及 `crates/class_unit/`（删除）、`crates/jarde-reader/src/{budget.rs, model.rs}`、`src/bulk/coordinator.rs`、`crates/jarde-java/src/{port.rs, lib.rs, report.rs, bridge.rs, enumswitch.rs, class_unit/**}`、`src/{class_source.rs, fact_port.rs, facade.rs, lib.rs}`、`tests/p2_contracts.rs`、`.github/workflows/ci.yml`、`docs/clippy-debt.md` 与 `handoff.md`。
