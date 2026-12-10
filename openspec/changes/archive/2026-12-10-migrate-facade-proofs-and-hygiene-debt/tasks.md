## 1. 工作区卫生、有限超时步长修复与基线清零（Track 1：H1–H3）

- [x] 1.1 （H1）删除未接入 Cargo 的孤立未跟踪目录 `crates/class_unit/`。验证：`test ! -e crates/class_unit` 且全仓无引用。
- [x] 1.2 （H2）修复 `crates/jarde-reader/src/budget.rs`（及必要时 `src/bulk/coordinator.rs`）有限超时 `elapsed_millis` 时钟步长跳过缺陷（保持 `Deadline::Unlimited` 零系统调用快路径），确保睡眠/阻塞后下一次 `poll()`/`charge()` 立即按超时中止。验证：`bulk::tests::infrastructure_drain_checks_the_original_elapsed_deadline_before_callbacks` 及新增 `budget.rs` 有限超时休眠单测全部通过。
- [x] 1.3 （H3）全工作区重跑测试建立真实失败清单并按单根因修复清零（绝不靠 `#[ignore]` 绕过），同步更新 `handoff.md`。验证：工作区基线测试 0 失败。

## 2. 纯模型下沉、`ClassScopeCensusPort` 与四批闭合所有权迁移（Track 2：M0–M5）

- [x] 2.1 （M0）将 4 个纯读事实 POD（`MemberBodyEvidence`/`ClassDeclarationItem`/`FieldItem`/`MethodItem`）迁至 `crates/jarde-reader/src/model.rs`，将 `src/class_source.rs` 纯领域模型与拼装辅助迁至 `crates/jarde-java/src/class_unit/source_model.rs`，并在根 crate 保留原样 `pub use`。验证：`jarde-java` 零新增依赖，`class_source`/`p2_contracts`/`p5_benchmark`/`source_tree_cli` 全绿且 `#[doc(hidden)]` 未增长。
- [x] 2.2 （M1）在 `crates/jarde-java/src/port.rs` 定义不依赖 `jarde-query` 的 `ClassScopeCensusPort` 及领域值类型，在根适配器封装 `ArtifactSnapshot`/`EntryReadMode`/`Option<&ExactCensusIndex>` 并贯通 `src/facade.rs` 全部 6 处普查调用（严禁命名 `mod index`）。验证：`exact_census_tests`/`owner_census_policy_tests`/`outer_super_bridge_closure_tests`/`p2_contracts`/`p5_benchmark` 全绿。
- [x] 2.3 （M2 — Batch A）迁移枚举、枚举 switch、桥、合成隐藏与直接 `@Override` 闭合单元及单测至 `crates/jarde-java/src/class_unit/channels/` 与 `bridge.rs`，收敛对应 `#[doc(hidden)]` 并将 `tests/p2_contracts.rs` 棘轮下调至 `<= 100`。验证：`p1_class_generics_and_enums`/`s53_synthetic_hide_closure`/`s1_lambda_handle_names`/`p2_contracts`/`p5_benchmark` 全绿。
- [x] 2.4 （M3 — Batch B）迁移 S2b 声明泛型与泛型调用组件闭合单元及单测至 `crates/jarde-java/src/class_unit/channels/generic_decl.rs`，将 `tests/p2_contracts.rs` 棘轮下调至 `<= 80`。验证：`s2b_engine_declared_methods`/`s2b_generic_loader_hierarchy`/`ordinary_generic_projection`/`s2a_reference_constraints`/`p2_contracts` 全绿。
- [x] 2.5 （M4 — Batch C）迁移嵌套/成员/匿名/双括号折叠闭合单元至 `crates/jarde-java/src/class_unit/channels/nested_family/`，将 `tests/p2_contracts.rs` 棘轮下调至 `<= 55`。验证：`s54_nested_family_closure`/`nested_family_proofs`/`generic_static_member_family`/`lambda_root_member_folding`/`p2_contracts`/`p5_benchmark` 全绿。
- [x] 2.6 （M5 — Batch D）迁移 `prepare_physical_class_source`、计划提交器与驱动至 `crates/jarde-java/src/class_unit/{driver,commit}.rs`（以具名 `PreparedClassUnit` 取代 8 元组返回，保持 `src/facade.rs` 单一 `impl Engine` 块与全部 13 常规入口 + `recover_all`），并将 `tests/p2_contracts.rs` 棘轮锁至 `<= 15`。验证：`class_source`/`java17_record_source`/`java17_sealed_source`/`source_tree_cli`/`p2_contracts`/`p5_benchmark`/`p5_corpus_fingerprint` 全绿。

## 3. 分批清零 CI 6 项 Clippy `-A` 豁免（Track 3：C1–C4）

- [x] 3.1 （C1）清零全仓 `clippy::needless_borrow` 与 `clippy::cloned_ref_to_slice_refs`，从 `.github/workflows/ci.yml` 移除对应 `-A` 标志并更新 `docs/clippy-debt.md`。
- [x] 3.2 （C2）清零全仓 `clippy::collapsible_if`（保持 MSRV 1.88.0 兼容），从 `.github/workflows/ci.yml` 移除对应 `-A` 标志并更新 `docs/clippy-debt.md`。
- [x] 3.3 （C3）清零全仓 `clippy::large_enum_variant`（内部大变体 `Box` 化，公开枚举谨慎核验）与 `clippy::type_complexity`（具名类型/结构体），从 `.github/workflows/ci.yml` 移除对应 `-A` 标志并更新 `docs/clippy-debt.md`。
- [x] 3.4 （C4）将剩余 `>7` 参数函数重构为内聚上下文结构或所有者方法（严禁批量 `#[allow]`），移除 `-A clippy::too_many_arguments`，使裸 `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` 零警告通过，跑通 `cargo fmt --all -- --check`、`bounded_workspace_tests.py` 与 `openspec validate --all --strict --no-interactive`。
