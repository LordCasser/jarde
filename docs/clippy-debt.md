# Clippy baseline debt

The CI Clippy gate denies warnings except for the lint names listed in `.github/workflows/ci.yml`.
This exception list records existing Clippy lint debt. Every warning outside those exact lint names
remains denied. The exception list is global, so new instances of one of these lint names will also
be allowed until that lint is removed from the list. Reduce this baseline incrementally and delete
each exception when its count reaches zero.

## Observed baseline

On 2026-09-28, `rustup run stable cargo clippy --workspace --all-targets --all-features --locked
--message-format=json` with Rust/Clippy 1.98.1 reported 322 warnings. The failing GitHub run
36365687753 used Clippy 1.98.0 and stopped in `jarde-java` after 85 warnings; those were the first
module-level failures, not the entire workspace baseline.

| Source file | Warnings |
| --- | ---: |
| `crates/jarde-java/src/build.rs` | 45 |
| `crates/jarde-java/src/concat.rs` | 4 |
| `crates/jarde-java/src/emit.rs` | 4 |
| `crates/jarde-java/src/enumswitch.rs` | 8 |
| `crates/jarde-java/src/field.rs` | 2 |
| `crates/jarde-java/src/guard.rs` | 5 |
| `crates/jarde-java/src/init.rs` | 4 |
| `crates/jarde-java/src/region.rs` | 66 |
| `crates/jarde-java/src/report.rs` | 33 |
| `crates/jarde-java/src/reuse.rs` | 6 |
| `crates/jarde-java/tests/p3_carried_conditional_arguments.rs` | 1 |
| `crates/jarde-java/tests/p3_conditional_field_writes.rs` | 1 |
| `crates/jarde-java/tests/p3_conditional_values.rs` | 1 |
| `crates/jarde-java/tests/p3_effectful_exits.rs` | 1 |
| `crates/jarde-java/tests/p3_exception_only_catchall.rs` | 1 |
| `crates/jarde-java/tests/p3_inner_assignment.rs` | 1 |
| `crates/jarde-java/tests/p3_intermediate_join.rs` | 1 |
| `crates/jarde-java/tests/p3_loop_exit_gateways.rs` | 1 |
| `crates/jarde-java/tests/p3_loop_terminal_return.rs` | 1 |
| `crates/jarde-java/tests/p3_shared_join_finally.rs` | 1 |
| `crates/jarde-java/tests/p3_shared_tail.rs` | 1 |
| `crates/jarde-java/tests/p3_short_circuit_chain_controls.rs` | 1 |
| `crates/jarde-reader/src/classfile.rs` | 1 |
| `src/class_source.rs` | 28 |
| `src/enum_constants.rs` | 3 |
| `src/facade.rs` | 84 |
| `src/member_inner.rs` | 3 |
| `tests/class_source.rs` | 5 |
| `tests/ordinary_generic_projection.rs` | 1 |
| `tests/p3_bitwise.rs` | 1 |
| `tests/p3_boolean_short_circuit_return.rs` | 1 |
| `tests/p3_loop_boolean_do.rs` | 1 |
| `tests/p3_loop_boolean_exit.rs` | 1 |
| `tests/p3_multi_resource_twr_geometry.rs` | 2 |
| `tests/p3_numeric_comparison.rs` | 1 |
| `tests/p3_postfix_handler_boundary.rs` | 1 |

| Clippy lint | Warnings |
| --- | ---: |
| `too_many_arguments` | 80 |
| `cloned_ref_to_slice_refs` | 56 |
| `collapsible_if` | 38 |
| `type_complexity` | 31 |
| `len_zero` | 26 |
| `needless_option_as_deref` | 14 |
| `needless_borrow` | 13 |
| `useless_conversion` | 12 |
| `large_enum_variant` | 8 |
| `question_mark` | 6 |
| `comparison_to_empty` | 4 |
| `op_ref` | 4 |
| `manual_range_patterns` | 3 |
| `if_same_then_else` | 3 |
| `filter_map_bool_then` | 2 |
| `filter_next` | 2 |
| `unneeded_struct_pattern` | 2 |
| `redundant_guards` | 2 |
| `map_identity` | 2 |
| `redundant_slicing` | 2 |
| `unnecessary_get_then_check` | 2 |
| `unnecessary_unwrap` | 2 |
| `redundant_locals` | 2 |
| `replace_box` | 1 |
| `map_clone` | 1 |
| `unnecessary_mut_passed` | 1 |
| `single_element_loop` | 1 |
| `unnecessary_to_owned` | 1 |
| `needless_lifetimes` | 1 |

## Follow-up

Pay down these warnings with focused changes in their owning modules. Start with mechanical
single-site fixes; review `too_many_arguments`, `type_complexity`, and `large_enum_variant` against
the intended API and proof-state design before changing those shapes. This baseline is a CI bridge,
not a conclusion that every warning should be fixed mechanically.

## 2026-11-10 严格门修复

Rust/Clippy1.99.1 的完整 workspace/all-targets/all-features 严格检查已通过。分层实际暴露并修复33项未被既有例外表覆盖的问题：19项生产代码等价写法、14项测试写法。没有新增 allow、删断言、改 fixture 身份或更改恢复语义版本。既有例外表和上方322项历史清单保持原记录，不声称重新清点了被允许的警告。

同一代码另通过受影响的688个原生测试：feature-enabled 根层选定6项、p3_scope12项、shared prepared callee4项、Java库621项、两个S2b套件45项；默认栈、源码冻结、target清理。全量双seed执行属于后续独立回归门，不由Clippy或本组选定测试替代。

## 2026-11-30 机械项清债（CI 例外表 29 → 6）

第一波清零并从 `.github/workflows/ci.yml` 永久移除 18 项 Clippy 例外（`map_clone`、`unneeded_struct_pattern`、`filter_map_bool_then`、`replace_box`、`map_identity`、`redundant_slicing`、`unnecessary_mut_passed`、`comparison_to_empty`、`redundant_locals`、`unnecessary_to_owned`、`unnecessary_get_then_check`、`if_same_then_else`、`redundant_guards`、`unnecessary_unwrap`、`single_element_loop`、`needless_option_as_deref`、`filter_next`、`op_ref`）；第二波继续清零并永久移除 5 项机械例外（`len_zero`、`manual_range_patterns`、`needless_lifetimes`、`question_mark`、`useless_conversion`）。剩余 6 项高密度/结构性例外（`too_many_arguments`、`cloned_ref_to_slice_refs`、`collapsible_if`、`type_complexity`、`needless_borrow`、`large_enum_variant`）留在 CI 例外表中按所属模块增量收敛。

## 2026-12-09 Track 3A 清债（CI 例外表 6 → 1）

按 `migrate-facade-proofs-and-hygiene-debt` 任务 3.1–3.3（C1–C3）清零并从 `.github/workflows/ci.yml` 永久移除 5 项全局 CI `-A` 豁免，本变更（Change 9）不引入任何新增 `#[allow(clippy::...)]` 或新依赖（仓库基线既有的局部 `#[allow]` 属性保持另案管理，不宣称全仓局部豁免归零）：

- **C1**：清零 124 处 `clippy::cloned_ref_to_slice_refs`（改用 `std::slice::from_ref`）与 79 处 `clippy::needless_borrow`；
- **C2**：清零 75 处 `clippy::collapsible_if`（保持 Edition 2024 / MSRV Rust 1.88.0 `let`-chains 兼容）；
- **C3**：清零 18 处 `clippy::large_enum_variant`（初始 17 个枚举加上因收缩 `ClassSourceMemberCapture` 暴露出的 `ClassSourceMemberFamily`，对大变体载荷执行 `Box` 化并保持 `serde` JSON 线协议一致）与 107 处 `clippy::type_complexity`（收敛为具名类型别名与辅助结构）。

CI Clippy 门禁现仅剩 1 项全局 `-A` 例外（`clippy::too_many_arguments`），留待任务 3.4（C4）清零。

## 2026-12-09 Track 3B 清债（CI 例外表 1 → 0，裸 `-D warnings` 生效）

按 `migrate-facade-proofs-and-hygiene-debt` 任务 3.4（C4）从 `.github/workflows/ci.yml` 永久移除最后 1 项全局 CI `-A` 豁免（`clippy::too_many_arguments`），本变更（Change 9）引入 **0 处**新增 `#[allow(clippy::...)]`、**0 项**新依赖（同时清理了 Track 2 迁移阶段临时挂接的全部 26 处 `#[allow(clippy::too_many_arguments)]` 与 `crates/jarde-java/src/init.rs` 中 1 处既有测试辅助局部 `#[allow]`；工作区基线其他文件既有的历史局部 `#[allow]` 另案收敛）：

- 累计重构 **151 个** `>7` 参数函数为内聚上下文结构或所有者方法（覆盖 129 处初始全局告警、1 处 `init.rs` 退休局部豁免，以及移除 26 处 Change-9 临时 `#[allow]` 后暴露的 21 处活跃函数，另删除 5 处已满足 `<=7` 参数的冗余 `#[allow]`）：
  - **`jarde-jvm`（3 处）**：`providers.rs`（2）、`resolver.rs`（1）；
  - **根 crate `jarde`（9 处）**：`src/facade.rs`（3 处私有/适配器函数 + 6 处 `#[cfg(test)]` 辅助封装，另删除 1 处冗余 `#[allow]`，未改动任何公开 `jarde::*` / `jarde-cli` API 签名或 JSON 线协议）；
  - **`jarde-java` 集成测试（1 处）**：`tests/array_invocation_widening.rs`（1）；
  - **`jarde-java` 库与库内单测（138 处）**：`class_unit/`（55：初始 41 处 + 移除 Change-9 临时 `#[allow]` 后重构的 14 处 `nested_family`/`commit`/`driver`/`projections` 函数，另删除 4 处冗余 `#[allow]`）、核心恢复与发射模块（24，含 `init.rs` 退休的既有局部 `#[allow]` 单测辅助）、`method_build/`（15）、`report.rs`（7）、`region/guard/finally.rs`（1）、`region.rs`（22）、`region/*_tests.rs`（14）。

`.github/workflows/ci.yml` 的 Clippy 步骤现已收敛为无任何全局 `-A` 豁免的裸 `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`（CI 全局例外表 **6 → 0**）。
