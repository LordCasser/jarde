## Context

在真实 JAR 端到端测试与后续接入 `reverse-engine` 的准备评估中，定位到两处独立的高优先级引擎本体缺陷：

1. **假 `Partial` 污染（`jarde-java`）**：[driver.rs:6171-6216](crates/jarde-java/src/class_unit/driver.rs) 在 `prepare_physical_class_source` 中收集 `anonymous_return_sites` 时仅检查 AST 形态与字节码唯一分配点，未检查分配目标类是否在根类 `InnerClasses`（`assembly_context.resolved_inner_classes`，已在 `driver.rs:2923-2956` 完成填充）中声明为匿名类。导致任何含单处普通工厂返回的普通类（如 `DoubleRange`、`BinaryCodec`）都在 [driver.rs:2513-2546](crates/jarde-java/src/class_unit/driver.rs) 触发 `qualify_anonymous_interface_root` 失败（`anonymous_typed_nesting_unproved`），将整类 `report.execution` 污染为 `Partial`，并跳过后续依赖 `Complete` 的 `@Override`（`driver.rs:2547`）与整型常量名投影（`driver.rs:2560`）。
2. **`O(N²)` 中央目录重扫（`jarde-reader` / `jarde-query` / `jarde-jvm` / `jarde`）**：全范围扫描入口在已经解析并计费容器中央目录之后，逐条读取候选字节（以及 `ArtifactTree` 枚举阶段展开嵌套归档候选）仍退回从头线性扫描中央目录 `0..=ordinal`，导致单次请求耗费 `N(N+1)/2` 次 `archive_entries`（`N >= 362` 即击穿默认 `65,536` 上限）。

## Goals / Non-Goals

**Goals:**
- 以 JVMS §4.7.6 `InnerClasses` 无内部名（`inner_name.is_none()`）结构事实精确门控 `anonymous_return_sites` 收集，根除普通类假 `Partial` 与 `@Override`/常量名被跳过的连锁 bug。
- 复用 `jarde-reader` 现有的 `ContainerFacts` 与 `ContainerFactsHandle`，让 `list_class_declarations`（含单 JAR 与多嵌套 JAR `ArtifactTree`）、`collect_source_tree_inventory`、`Engine::query`、`Engine::declaration_references`（全范围候选扫描 Phase 1）、`Engine::plugins` 与 `CensusPortImpl` 全范围扫描达到 `O(N)` `archive_entries` 与 `O(depth)` 额外容器内存。
- 将“同次遍历内复用当前已打开容器目录做 `O(1)` 条目读取（`WalkedLinear`）”与 `EntryReadMode::RetainedRoot`（查 `FactsCache` 跳过目录验证 + 跨 phase `UnitMaterialization`）正交解耦，保持 `tests/p5_facts_cache.rs`、`tests/p5_definition_read_reuse.rs`、`tests/p1_multi_release.rs`、`tests/p4_runtime_matrix.rs`、`crates/jarde-reader/tests/retained_root_entry_reads.rs`、`crates/jarde-query/tests/retained_root_read_mode.rs` 以及 3 份独立类 golden 测试 100% 绿灯。

**Non-Goals:**
- 不改动 `Limits::default()` 或默认任务预算上限。
- 不引入跨请求自动缓存，也不改变 `HeldContainerFacts` 与 `FactsCache` 的职责边界。
- 不将 `Engine::class_source_with_evidence` 切到跨方法共享 `HeaderDemandScope`（保留 `class_source_proof_inflight_tests.rs` 的逐方法 `ClassHeaders` 停止边界）；`class_source` 与 `declaration_references` Phase 2 的 `HeaderClosure` 在无 `FactsCache` 下的容器句柄复用（按去重被解析 owner 数 `O(D × N)`）留待独立后续优化。
- 不修改原 `ArtifactSnapshot::enumerate_artifact_tree` 的展开计费行为。

## Decisions

### Decision 1: 在 `driver.rs` 收集 `anonymous_return_sites` 与计算 `anonymous_candidate` 时统一以 `assembly_context.resolved_inner_classes` 门控

在 `crates/jarde-java/src/class_unit/driver.rs`（`prepare_physical_class_source`）中抽取共享辅助 `has_anonymous_inner_class_row(assembly_context, internal_name)`，以 JVMS §4.7.6 结构判断统一门控 `anonymous_return_sites` 收集（`L6171-6225`）与 `assert` 投影的 `anonymous_candidate` 计算（`L5413-5418`）：

```rust
fn has_anonymous_inner_class_row(
    assembly_context: &ClassSourceAssemblyContext,
    internal_name: &[u8],
) -> bool {
    assembly_context
        .resolved_inner_classes
        .iter()
        .any(|row| row.class == internal_name && row.inner_name.is_none())
}
```

**边界核查：**
- **普通类工厂方法（`DoubleRange`、`BinaryCodec`）与含 `assert` 的普通工厂类**：`assembly_context.resolved_inner_classes` 中无匹配项 → 不入队且 `anonymous_candidate = false` → `anonymous_interface_projection = Absent`，`execution = Complete`，`@Override`、`assert` 语法糖与整型常量名均正常执行。
- **具名内部类与局部类**：JVMS §4.7.6 规定具名成员类与局部类均必有 `inner_name.is_some()` → 不会误判为匿名类。
- **共存场景（1 个普通工厂返回 + 1 个真实匿名类返回）**：仅真实匿名类入队（`len == 1`），不再因普通工厂方法导致候选数冲突而被抑制。
- **畸形匿名行与策略测试**：使用 `.any(|row| row.class == site.class.0 && row.inner_name.is_none())`，包含重复匿名行、非法 `outer_class.is_some() && inner_name.is_none()`、Java > 8 真实匿名类以及 `anonymous_interface_source_policy_tests.rs` `"root-row"` 测试钩子的类均照常进入 `project_class_source_anonymous_interface` 并由 `qualify_anonymous_interface_root` 精确拒绝。

### Decision 2: `jarde-reader` 零新增缓存的线性读取原语

在 `crates/jarde-reader` 仅基于已有 `ContainerFacts` / `ContainerFactsHandle` 补齐 4 个内聚原语，**不修改** `ArtifactSnapshot::read_entry_for_analysis`、`ArtifactSnapshot::read_retained_entry_for_analysis` 与原 `ArtifactSnapshot::enumerate_artifact_tree` 的任何行为：

1. **`ContainerFactsHandle::read_entry_for_analysis(&self, entry: &PhysicalEntry, budget: &mut Budget) -> Result<MaterializedEntry>`**（`artifact.rs`）：
   - 按严格顺序执行前置校验：
     1. `entry.id.snapshot() != &self.facts.origin().snapshot` → `Error::invalid_input("entry_snapshot_mismatch", ...)`；
     2. `&entry.id.origin != self.facts.origin()` → `Error::invalid_input("entry_origin_mismatch", ...)`；
     3. `budget.poll()?`；
     4. 调用 `self.facts.read_caller_entry(entry, budget, MaterializationAccounting::Intermediate)`（完整校验 ordinal/raw_name/offsets/metadata/local header/CRC/uncompressed_size，计费 `ReadBytes`/`EntryBytes`，零 `ArchiveEntries`）。
2. **`ContainerFactsHandle::open_child_container_facts(&self, step: &ContainerOriginStep, budget: &mut Budget) -> Result<ContainerFactsHandle>`**（`artifact.rs`）：
   - 必须在查 `FactsCache` **之前**按严格顺序完成全部 6 项来源与结构校验（对齐 `artifact.rs:1630-1668, 2918-2963`）：
     1. `budget.poll()?`；
     2. 校验 `step.child_container == derive_child_container(self.facts.origin(), step.via_ordinal, &step.via_raw_name)`（否则 `child_container_mismatch`）；
     3. 计算子深度 `depth = self.facts.origin().steps.len() + 1` 并调用 `budget.check_nested_depth(depth)?`；
     4. 通过 `self.facts.record(position)` 定位父条目（缺失则 `entry_not_found`）；
     5. 比对 `parent_entry.id.raw_name.0 == step.via_raw_name.0`（否则 `entry_locator_mismatch`）；
     6. 校验 `parent_entry.nested_archive == NestedArchiveState::CandidateNotScanned`（否则 `nested_parent_not_candidate`）；
   - **全部校验通过后**才查询 `budget.facts_cache()`（命中即 0 解压、0 目录解析）；未命中时直接基于当前父句柄 `self.facts` 调用 `child_container_facts` 打开子容器，并将产物 offer 给 `budget.facts_cache()`（若挂载）；**绝不回溯重扫根容器或任意祖先容器**，且不写入 `held_facts`。
3. **`ArtifactSnapshot::enumerate_with_handle(&self, budget: &mut Budget) -> Result<(EnumerationReport, Option<ContainerFactsHandle>)>`** 与 **`ArtifactSnapshot::enumerate_artifact_tree_with_root_handle(&self, budget: &mut Budget) -> Result<(ArtifactTreeReport, Option<ContainerFactsHandle>)>`**（`artifact.rs`）：
   - `enumerate_with_handle` 复用 `parse_container_directory(..., DirectoryIntent::Publish, ...)`，零额外解析、100% 保留 `DirectoryIntent::Publish` 计费与损坏前缀；仅当 `parsed.execution` 为 `Complete` 时直接由已解析目录构造 `Some(ContainerFactsHandle)`（零拷贝共享 `self.bytes`，不查/不写 `FactsCache` 或 `held_facts`），非 `Complete` 返回 `None`。
   - 将 `enumerate_artifact_tree_with_hook` 抽为内部辅助 `enumerate_artifact_tree_inner(..., reuse_container_handle: bool, ...)`：
     - 既有公开 `enumerate_artifact_tree` 传 `reuse_container_handle = false`，100% 保留 `tests/p1_multi_release.rs:1936-1939, 2092-2093` 与 `tests/p4_runtime_matrix.rs:464-465`；
     - `enumerate_artifact_tree_with_root_handle` 传 `reuse_container_handle = true`：每层容器通过 `temporary.enumerate_with_handle(budget)?` 得 `(report, current_handle)`（`depth == 0` 时保留为返回值 `root_handle`），在 `L545` 展开每个嵌套归档候选时若 `current_handle` 为 `Some(handle)`，改调 `handle.read_entry_for_analysis(&local_entry, budget)` 彻底消除 Phase 1 的 `O(M × N_root)` 父目录重扫，同时 100% 保留 `PhysicalCoverage`（含 `nested_archive_candidates`）与部分损坏子前缀。
4. **`EntryCursor` 与 `ScopeCursor` 句柄暴露**（`entry_cursor.rs`、`scope_cursor.rs`）：
   - `EntryCursor` 新增持久化字段 `root_facts: Option<Arc<ContainerFacts>>`，在 `advance()` 首次打开根容器时保存 `Arc::clone(&facts)`（不写入 `held_facts`），并提供 `root_container_facts(&self) -> Option<ContainerFactsHandle>`（遍历结束后 `stack` 已弹空仍有效）；
   - `EntryCursor` 新增 `container_facts(&self) -> Option<ContainerFactsHandle>`（镜像 `ScopeCursor::container_facts`，返回 `self.stack.last()`）；
   - `EntryCursor` 与 `ScopeCursor` 均提供 `read_current_entry_for_analysis(&self, entry: &PhysicalEntry, budget: &mut Budget) -> Result<MaterializedEntry>`。

### Decision 3: 跨 crate 契约闭合与消费层精准接线

1. **`Engine::list_class_declarations`（`src/facade.rs`）**：
   - 保持现有两阶段结构（Phase 1 枚举全范围得 `candidates` 与 `unconfirmed`，Phase 2 确认类头，绝不触碰 definition-read 层）；
   - Phase 1 通过内部辅助 `scan_scope_with_root_handle` 调用 `enumerate_with_handle`（`SnapshotAll`）或 `enumerate_artifact_tree_with_root_handle`（`ArtifactTree`），Phase 1 本身已是严格 `O(N)`；
   - Phase 2 维护 `root_handle: Option<ContainerFactsHandle>`、祖先链 `active_chain: Vec<ContainerFactsHandle>`（长度 `<= limits.nested_depth`，峰值额外内存 `O(depth)`）与损坏子容器防重试槽 `last_failed_origin: Option<ContainerOrigin>`：
     - 根条目（`steps.is_empty()`）：命中 `root_handle` 调 `root_handle.read_entry_for_analysis`；
     - 嵌套条目（`!steps.is_empty()`）：若 `entry.id.origin` 与 `last_failed_origin` 相同，直接回退 `snapshot.read_entry_for_analysis`（避免对损坏嵌套 JAR 内其余 K 个前缀条目重复解压 K 次）；否则对齐 `active_chain` 公共前缀并自最深匹配父句柄（无前缀从 `root_handle`）逐层调用 `open_child_container_facts` 打开子容器，再由叶子句柄读取；若 `open_child_container_facts` 返回非停止错误则记录 `last_failed_origin` 并回退 `snapshot.read_entry_for_analysis`（停止错误 `Cancelled`/`BudgetExceeded` 立即向上终止）。
2. **`collect_source_tree_inventory`（`src/facade.rs:1120-1288`）**：
   - 复用 `cursor.root_container_facts()` 与同一 `active_chain` + `last_failed_origin` 辅助读取 `.class` 声明；当根目录损坏回退 `scan_scope`（`root_handle == None`）或子容器打开失败回退时，仍使用 `read_class_declaration_with_read_mode(..., EntryReadMode::RetainedRoot, budget)`（绝不误退回 `Direct`）。
3. **`jarde-query/src/plugin.rs`（`Engine::plugins`）**：
   - 将 `L549` 的 `snapshot.enumerate(budget)?` 改为 `snapshot.enumerate_with_handle(budget)?`，将 `root_handle.as_ref()` 传入 `scan()`；`L831` 命中 `Some(handle)` 时调用 `handle.read_entry_for_analysis(entry, budget)`，损坏根目录（`None`）时回退 `snapshot.read_entry_for_analysis(entry, budget)`。
4. **跨 crate `ScanReadPolicy` 契约（`jarde-query` → `jarde-jvm` → `src/fact_port.rs` / `src/facade.rs`）**：
   - 在 `crates/jarde-query` 公开 `pub enum ScanReadPolicy { Direct, WalkedLinear, RetainedRoot }`，以及显式跨 crate 入口：
     - `jarde_query::query::execute_with_policy_and_prefilter`
     - `jarde_query::xref::scan_candidates_with_policy_and_prefilter`
     - `jarde_jvm::declaration_references_with_scan_policy_and_prefilter`（其内部 `HeaderClosure` 仍只接收 `EntryReadMode`，不引入跨方法缓存副作用）；
   - 三态精确语义：
     - **`ScanReadPolicy::Direct`**：原样保留（`entry_cursor`/`scope_cursor` + `snapshot.read_entry_for_analysis`，无 `UnitMaterialization`），所有既有 `*_with_read_mode(..., EntryReadMode::Direct)` 与 `*_with_read_mode_and_prefilter(..., EntryReadMode::Direct, ...)` 保持映射为 `Direct`；
     - **`ScanReadPolicy::WalkedLinear`**：`entry_cursor`/`scope_cursor` 直接验证容器目录（不经 `FactsCache` 跳过目录 → **`tests/p5_facts_cache.rs:1279-1340` 100% 保持绿灯**）；通过 `ScanContext` 单槽 `active_container: Option<ContainerFactsHandle>`（由 `UnitStream::current_container_facts()` 填充，origin 不变不重复克隆，unit/pass 结束清零，`container_handles_live` 峰值恒为 1，**无需改动 `resource`/`code`/`metadata`/`bootstrap` 4 个子模块签名**）实现 `O(1)` 单元直读；不开启跨 phase `UnitMaterialization`（→ **独立 `.class` 3 份 golden `code.json`/`metadata.json`/`bootstrap.json` 100% 保持绿灯**）；
     - **`ScanReadPolicy::RetainedRoot`**：`entry_cursor_retained_root`/`scope_cursor_retained_root` + `UnitMaterialization`；热 `FactsCache` 保持 `0` `archive_entries`，冷路径（无 `FactsCache`）也经 `ScanContext.active_container` 降至 `O(N)`。
   - 默认入口接线：
     - `jarde_query::query::execute`（及 `Engine::query`）与 `jarde_jvm::declaration_references`（及 `Engine::declaration_references`）默认走 `ScanReadPolicy::WalkedLinear`；
     - `CensusPortImpl`（`src/fact_port.rs:509-549, 667-891`，生产构造点 `src/facade.rs:2792, 2926`）全部 **3 处**扫描调用（`L714 census_owner_references`、`L809 has_external_method_mentions`、`L857 census_declaration_references`）将 `EntryReadMode::Direct` 映射为 `ScanReadPolicy::WalkedLinear`、`EntryReadMode::RetainedRoot` 映射为 `ScanReadPolicy::RetainedRoot`（而 `HeaderDemandScope` 仍保持 `EntryReadMode::Direct`，保护 `class_source_proof_inflight_tests.rs`）。

### Decision 4: 显式清单化的既有测试断言更新（8 处）

消除假 `Partial` 与平方级目录重扫后，以下 8 处既有测试明确锁死了旧行为，需按实测值精准更新：
1. `tests/s53_synthetic_hide_closure.rs:1500-1511, 1862-1873`：移除原 `|| code == "anonymous_typed_nesting_unproved"` 宽容断言，收紧为 `ExecutionReport::Complete`。
2. `tests/p4_plugins.rs:882-892`：`usage.archive_entries` 从 `entries.len() + services.id.ordinal + 1` 更新为 `entries.len()`。
3. `tests/p1_query_demand.rs:835`：`usage.archive_entries` 从 `5` 更新为 `4`（4 条根目录，读 manifest 不再重扫 1 条）。
4. `tests/fixtures/p1-golden/nested.json`：更新 `archive_entries`（`L74`）以及因不再重复解压嵌套 JAR 而下降的 `entry_bytes`（`L80`）与 `read_bytes`（`L88`）；`tests/fixtures/p1-golden/multi-release.json`：更新 `archive_entries`（`L3351`）。3 份独立类 golden（`code.json`/`metadata.json`/`bootstrap.json`）保持零改动。
5. `tests/d0_demand_counts.rs:596-599`：`page_usage.archive_entries` 与 `full_usage.archive_entries` 均等于 2（单层 2 条目 ZIP 打开根目录 1 次），将 `L597` 改为 `assert_eq!(page_usage.archive_entries, 2)` 且 `page_usage.archive_entries <= full_usage.archive_entries`（保留 `L600` 的 `page_usage.read_bytes < full_usage.read_bytes` 严格不等式，继续验证翻页提前停止读取第二条目）。
6. `tests/jvb_source_tree_delivery.rs:1642-1654, 1685`（`public_class_source_keeps_direct_read_mode_on_warm_store`）：删除硬编码 `42 * 43 / 2` 平方下界，改为验证真实不变量——热缓存 `Engine::class_source` 仍独立验证全部 42 条根目录（`warm_budget.usage().archive_entries >= 42`，绝不泄露 `RetainedRoot` 降为 `0`），且同一热缓存下 `export_source_tree` 的 `tree_budget.usage().archive_entries < warm_budget.usage().archive_entries`。
7. `tests/jvb_source_tree_delivery.rs:1084`（`declaration_references_with_read_mode_matches_direct_and_skips_root_scans`）：将基线调用改为显式 `jarde_jvm::declaration_references_with_read_mode(..., EntryReadMode::Direct, &mut direct_b)`，保持 `L1125-1130` 的 `Direct` vs `RetainedRoot` 对照契约不变。
8. `tests/member_family_external_use.rs:296-321`（`stopped_external_census_keeps_physical_family_and_refuses_projection`）：将 `L299` 的 `limits.archive_entries` 从 `150` 收紧到“物理族准备完成（116）之后、两次 `WalkedLinear` 声明扫描完成之前”的精确阈值，并更新注释，继续验证外部扫描中途超限停止保留物理族并拒绝投影。

## Risks / Trade-offs

- **风险 1：`enumerate_with_handle` 构造 `ContainerFacts` 时的结构完整性**
  - 缓解：仅当 `parse_container_directory` 返回 `ExecutionReport::Complete` 时构造 `ContainerFactsHandle`，复用 `ContainerFacts` 既有构造不变量，不写入 `held_facts` 或 `FactsCache`。
- **风险 2：`ArtifactTree` 无 `FactsCache` 下嵌套容器的两阶段打开**
  - 缓解：Phase 1 通过 `enumerate_artifact_tree_with_root_handle` 以线性 `archive_entries` 展开子归档（零父目录重扫），Phase 2 通过 `active_chain` + `open_child_container_facts` 对每个嵌套 JAR 至多再打开一次（常数 `2×` 线性，且带 `last_failed_origin` 防止损坏子容器重复重试）；挂载 `FactsCache` 时 Phase 2 命中缓存为 `0` 次二次解压；`specs/artifact-views/spec.md` 与该实情严格对齐。
- **风险 3：`ScanContext.active_container` 在 `UnitStream::Walked` 与分页续扫中的生命周期**
  - 缓解：每次 `stream.next_unit()` 返回新 `unit` 后、调用 `scan.step` 前更新 `ctx.set_active_container(stream.current_container_facts())`；每次 pass 结束或 `stream` 耗尽后调用 `ctx.clear_active_container()`，确保任何时刻存活句柄数 `<= 1` 且绝不跨 pass 泄漏。
