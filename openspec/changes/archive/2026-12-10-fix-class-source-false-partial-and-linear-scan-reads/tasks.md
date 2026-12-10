## 1. 匿名类返回候选结构门控（P0-1）

- [x] 1.1 在 `crates/jarde-java/src/class_unit/driver.rs`（`prepare_physical_class_source`）收集 `anonymous_return_sites` 时增加 `assembly_context.resolved_inner_classes` 结构门控（`row.class == site.class.0 && row.inner_name.is_none()`），确保普通类、具名内部类与局部类分配保持 `Absent` 且不污染 `execution`，同时畸形匿名行（重复行或非法 `outer_class`）仍进入拒绝通道。
- [x] 1.2 收紧 `tests/s53_synthetic_hide_closure.rs`（`L1500-1511`、`L1862-1873`）的假 `Partial` 宽容断言为 `Complete`，并补充回归测试：普通工厂类（含 `@Override`）返回 `Complete` 且保留 `@Override`；普通工厂返回与真实匿名类共存时正常折叠；畸形匿名行仍按契约拒绝。

## 2. `jarde-reader` 线性容器句柄原语（P0-2 基础层）

- [x] 2.1 在 `crates/jarde-reader/src/artifact.rs` 为 `ContainerFactsHandle` 增加 `read_entry_for_analysis`（按序校验 `entry_snapshot_mismatch`、`entry_origin_mismatch`、前置 `budget.poll()?` 后委托 `read_caller_entry`）与 `open_child_container_facts`（先按严格顺序完成 `poll`、`derive_child_container`、`check_nested_depth`、`record`、`via_raw_name`、`CandidateNotScanned` 6 项校验，再查 `FactsCache`，未命中由当前父句柄直接打开子容器，绝不重扫根/祖先目录）。
- [x] 2.2 在 `crates/jarde-reader/src/artifact.rs` 增加 `ArtifactSnapshot::enumerate_with_handle` 与内部 `enumerate_artifact_tree_inner(..., reuse_container_handle: bool, ...)` 支撑的 `enumerate_artifact_tree_with_root_handle`（`reuse_container_handle = true` 复用当前容器句柄展开嵌套归档消除 Phase 1 平方重扫，原 `enumerate_artifact_tree` 传 `false` 保持 `p1_multi_release.rs` 与 `p4_runtime_matrix.rs` 不变）。
- [x] 2.3 在 `crates/jarde-reader/src/entry_cursor.rs` 增加持久化 `root_facts: Option<Arc<ContainerFacts>>`、`root_container_facts()`、`container_facts()` 与 `read_current_entry_for_analysis`，在 `crates/jarde-reader/src/scope_cursor.rs` 增加 `read_current_entry_for_analysis`，并补充单测覆盖遍历结束后取根句柄、跨快照/伪造条目拒绝、前置校验顺序与取消提前停止。

## 3. 全范围列举、查询、插件与盘点路径线性读取接线（P0-2 消费层）

- [x] 3.1 改造 `src/facade.rs` 的 `Engine::list_class_declarations` 与 `collect_source_tree_inventory`：复用根句柄、`O(depth)` 祖先链 `active_chain` 与损坏子容器防重试记忆 `last_failed_origin` 读取 `.class` 字节（`collect_source_tree_inventory` 回退时保持 `EntryReadMode::RetainedRoot`），保留既有覆盖率、诊断、顺序与非定义读取层契约。
- [x] 3.2 改造 `crates/jarde-query/src/plugin.rs`：改用 `snapshot.enumerate_with_handle(budget)?` 并在 `scan()` 复用 `root_handle` 读取匹配条目，损坏目录回退直读；同步更新 `tests/p4_plugins.rs:882-892` 断言。
- [x] 3.3 在 `crates/jarde-query` 公开 `ScanReadPolicy { Direct, WalkedLinear, RetainedRoot }` 及 `execute_with_policy_and_prefilter` / `scan_candidates_with_policy_and_prefilter`，在 `crates/jarde-jvm` 公开 `declaration_references_with_scan_policy_and_prefilter`；在 `xref/mod.rs` 通过 `ScanContext` 单槽 `active_container: Option<ContainerFactsHandle>` 支撑 `WalkedLinear` 与无缓存 `RetainedRoot`（不改 4 个 consumer 子模块签名、不破坏 `Direct` 与 `tests/p5_facts_cache.rs`）；将 `Engine::query`、`Engine::declaration_references` 及 `CensusPortImpl`（`src/fact_port.rs:667-891` 全部 3 处扫描，生产构造点 `src/facade.rs:2792, 2926`）接入 `WalkedLinear`。
- [x] 3.4 同步更新受线性读取影响的既有测试断言：`tests/p1_query_demand.rs:835`、`tests/d0_demand_counts.rs:596-599`、`tests/jvb_source_tree_delivery.rs:1084, 1642-1654, 1685`、`tests/member_family_external_use.rs:296-321`、`tests/fixtures/p1-golden/nested.json`、`tests/fixtures/p1-golden/multi-release.json`。

## 4. 端到端验证与回归门禁

- [x] 4.1 新增 >400 类的合成单 JAR 与含大量嵌套 JAR（如 >200 个嵌套 JAR 或 >400 类的嵌套 WAR）端到端测试：验证无 `FactsCache` + 默认 `task_budget`（`archive_entries = 65536`）下 `list_class_declarations`、`Engine::query`（多 consumer）、`declaration_references` 与 `plugins` 均以 `Complete` 完成且 `archive_entries` 呈线性。
- [x] 4.2 在真实 JAR（`commons-lang3` `DoubleRange` 与全量 `list-classes --evidence declarations`、`gson` `references`、`commons-codec` `BinaryCodec`）上端到端验证退出码 `0` 与 `execution = Complete`，运行全工作区 `cargo test`、`cargo clippy --offline --workspace --all-targets --all-features --locked -- -D warnings`、`cargo fmt --all -- --check`、`openspec validate --all --strict --no-interactive`，最后清理编译产物。
