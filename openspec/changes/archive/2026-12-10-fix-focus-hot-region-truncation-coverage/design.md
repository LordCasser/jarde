## Context

`src/focus/hot_region.rs` 与 `src/focus/session.rs` 当前仅在 `HotRegion` 上记录单一全局 `depth` 与 `RegionCoverage` 位掩码，未按方向层追踪容量上限与截断状态，存在六类耦合缺陷：
1. 正交方向归并、边界类晋升为新种子、先浅后深截断以及策略单独深度小于 `max_depth` 时，全局 `(depth, coverage)` 会导致跨请求伪温命中；
2. 缩容请求（如先 `(16, 64)` 后 `(2, 3)`）会绕过 `FocusWindowBudget` 直接返回超限集合，且 `SamePackage` 与 `OutgoingCalls` 交错可导致峰值边界数大于最终边界数；
3. 种子溢出及 `!has_capacity` 四处提前跳过分支从未记录截断；
4. `collect_incoming_neighbors` 在多跳 `IncomingRefs` 中丢弃了 `report.page.has_more` / `scan.has_more`；
5. `recover_focused_methods` 未合并 `rec.analysis().execution` 与 `rec.recovery().execution`（`RecoveredMethod` 无顶层 `.execution` 字段），且 `load_header_and_bloom` 会将预算停止当作 `Err` 抛出；
6. `recover_core_classes` 与 `focus()` 未校验单类/整阶段 `ExecutionReport::Complete`、`inventory_complete`（`Ergonomic` 同包集合完整性）及 `matching_method_ids_for_window` 头文件完整性即缓存产物并盖上 `DECOMPILED`。

## Goals / Non-Goals

**Goals:**
- 用不可分裂的按方向层状态模型（`ClosureCoverage` / `LayerCoverageState` / `RegionCapState`）作为唯一事实源，同时覆盖扩容、缩容、正交方向归并、边界晋升与多跳深度；
- 在种子溢出与全部邻居早停分支精确追踪 `core_capped`、`boundary_capped`、`peak_core`、`peak_boundary` 与多跳 `incoming_truncated`；
- 确保 `recovered_classes`、`recovered_methods` 与 `RegionCoverage::DECOMPILED` 严格仅接纳完整恢复产物且正确合并方法分析/恢复执行态。

**Non-Goals:**
- 不改变冷启动单次请求在 `(max_core=1, max_boundary=0)` 下的候选懒确认顺序（保持 `<= 2` 个类头解析）；
- 不改变 `ContainerFactsHandle` LRU 容量或引入跨会话共享状态；
- 不在本变更中处理无关既有债务（`observe_closure` 跨种子边界合集设计、`focus()` 纯缓存温命中前的 `budget.poll()`）。

## Decisions

### 1. 按方向层不可分裂的覆盖与容量状态模型（`src/focus/hot_region.rs`）
- 取代 `HotRegion` 上松散并行的全局 `depth` + `coverage` 位掩码，使用单一事实源：
  - `enum RegionCapState { Exhausted { peak: usize }, CappedAt(usize) }`：
    - `Exhausted { peak }` 满足 `req_cap` 当且仅当 `req_cap >= peak`（包含运行期峰值边界数，杜绝 `SamePackage` 后晋升导致的峰值大于终值误判）；
    - `CappedAt(limit)` 满足 `req_cap` 当且仅当 `req_cap == limit`；绝不对 `BTreeSet<PhysicalDefinitionId>` 做顺序切片；
    - 提供 `meet`（保守取交：任一截断则取最小截断）与 `join`（同核心同深度重跑合并：自然耗尽吸收截断）。
  - `struct RegionCapBounds { core: RegionCapState, boundary: RegionCapState }`；
  - `struct LayerCoverageState { depth: u32, bounds: RegionCapBounds }`；
  - `struct ClosureCoverage { hierarchy, outgoing, incoming, same_package: Option<LayerCoverageState>, decompiled: bool }`，由 `ClosureCoverage::mask()` 派生 `RegionCoverage`。
- `observe_closure` 同时在 `HotRegion` 维护已从深度 0 展开过的 `seed_classes: BTreeSet<PhysicalDefinitionId>`，按 `prev_subset_new = region.core_classes.is_subset(&new_core_set)`、`new_subset_prev = new_core_set.is_subset(&region.core_classes)` 与 `prev_seeds_covered = region.seed_classes.is_subset(&new_seed_set)` 逐层合并：
  - 正交方向 `(None, x)` / `(x, None)` 保留原层不互相覆盖；
  - 仅当 `prev_subset_new && prev_seeds_covered` 时，才允许更深运行替代浅层、同深度同集合走 `join`、同深度严格扩容采用新层；
  - 仅当 `new_subset_prev && prev_seeds_covered`（同种子缩容子闭包重跑）时，保留原超集层不降级；
  - 其余情形（如回边边界类晋升为新种子、仅在 `depth >= 1` 拉入旧核心而未从深度 0 重扩旧种子）一律保守走 `min(depth)` + `meet(bounds)`，绝不擦除原种子截断标记；
  - `decompiled` 采用对称规则：`(true, true) => true`、`(false, true) => prev_subset_new`、`(true, false) => new_subset_prev`、`(false, false) => false`；
  - `focus()` 中 `expanded_core_set.insert(current_def)` 必须位于当前类全部策略循环完成后，且仅当 `!stopped && inventory_complete` 时才调用 `observe_closure`（若仅恢复阶段预算中断，扩展已完成仍调用 `observe_closure` 且 `decompiled = false`），绝不让半扩展结果污染既有热区。
- `HotRegion::satisfies_window(...)` 统一校验：
  - `max_core` 统一与 `focus()` 一致按 `.max(1)` 归一化；
  - `self.core_classes.len() <= req_max_core && self.boundary_classes.len() <= req_max_boundary`；
  - 若请求恢复且 `!self.layers.decompiled` 返回 `false`；
  - 对每个策略逐项核对对应层存在、`layer.depth >= strategy_depth.min(max_depth)` 且 `layer.bounds.satisfies(req_max_core, req_max_boundary)`。自然耗尽闭包在更大配额下可安全温命中，无需额外按 `depth > 0` 拒绝（非截断边界类仅来自深度前沿或 `SamePackage`，调大 `max_core` 不会改变 `can_promote_core`）。

### 2. 全路径截断埋点与多跳 `IncomingRefs` 累积（`src/focus/session.rs`）
- 覆盖全部 6 处容量截断路径，且在 `!has_capacity` 跳过未确认候选时**绝不**额外读取类头：
  1. `seed_defs` 超过 `max_core` 时置 `core_capped = true`；
  2. `record_resolved_neighbor` 中 `can_promote_core && core_set.len() >= max_core` 时置 `core_capped = true`（即使目标已在 `boundary_set`），新边界类因 `boundary_set.len() >= max_boundary` 被丢弃时置 `boundary_capped = true`，插入边界时更新 `peak_boundary`；
  3. `record_neighbors` `ByName` 已确认位置早停；
  4. `record_neighbors` `ByName` 未确认位置早停；
  5. `record_neighbors` `ByName` `confirmed_by_name` 早停；
  6. `record_neighbors` `ByPackageLocation` 已确认与未确认早停。
- `collect_incoming_neighbors` 返回 `incoming_truncated: bool`（汇总 `report.page.has_more || scan.has_more`），在多跳 `'expand` 循环中单调累积 `incoming_truncated |= truncated`，仅当 `!stopped && inventory_complete && incoming_ran && !incoming_truncated` 时生成 `incoming` 层状态。

### 3. 完整恢复缓存、执行态合并与头文件完整性（`src/focus/session.rs`）
- `recover_focused_methods`：
  - 捕获 `load_header_and_bloom` 的停止错误转为部分 `FocusReport` 而非 `Err`；
  - 同步合并 `rec.analysis().execution` 与 `rec.recovery().execution` 到本轮 `execution`；
  - 仅当两者均为 `ExecutionReport::Complete` 时才缓存 `rec` 到 `self.recovered_methods`；未完成时仅在 `rec.recovery().produced()` 下附加部分切片并立即停止循环。
- `recover_core_classes`：
  - 仅当 `matches!(report.execution, ExecutionReport::Complete { .. }) && (window.style != EmissionStyle::Ergonomic || inventory_complete)` 时才写入 `self.recovered_classes`；
  - 若 `!class_complete`，仅在 `report.declaration.is_some()` 时输出部分切片并 `break`。
- `matching_method_ids_for_window` 返回 `Option<Vec<...>>`：若任意核心类头在 `self.headers` 缺失（如受 `max_header_entries` 上限淘汰）则返回 `None`，禁止温路径返回残缺方法列表。
- `focus()` 仅当 `!stopped && inventory_complete && rec_complete` 且对应模式产出完整切片（`CoreClasses` 要求 `!core_set.is_empty() && class_slices.len() == core_set.len()`，`CoreMethodsOnly` 要求 `!method_slices.is_empty()`）时才置位 `decompiled = true`。

## Risks / Trade-offs

- **缩容或扩容未命中时重新扩展**：会话内已缓存的 `confirmed_*`、`headers_by_def`、`blooms_by_location` 与 `pinned_containers` 仍保持复用，仅需补读新增邻居，同时守住单次冷启动 `<= 2` 类头解析预算。

## Migration Plan

单提交闭环修改 `src/focus/{hot_region.rs, session.rs}` 并扩充 `src/focus/hot_region.rs` 状态机单测与 `tests/focus_hot_regions.rs` 端到端对抗回归测试；保持公开 API 签名兼容。

## Open Questions

无。
