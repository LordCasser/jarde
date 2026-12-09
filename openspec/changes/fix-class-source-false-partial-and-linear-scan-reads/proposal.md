## Why

实测多个真实 JAR（`commons-lang3`、`gson`、`commons-codec`）时发现两处直接影响外部正确性与可用性的 P0 缺陷：

1. **普通类因单处 `return new T(...)` 触发假 `Partial` 并静默跳过后续类级投影**：`class_unit` 驱动在收集匿名返回分配点时未校验目标类是否在根类 `InnerClasses` 中声明为无内部名的匿名类记录（`inner_name == None`），导致任何含单处工厂返回的普通类（如 `DoubleRange`、`BinaryCodec`）均落入匿名接口投影并因 `anonymous_typed_nesting_unproved` 将整类 `execution` 降级为 `Partial`（CLI 返回码 `4`），同时跳过后续依赖 `Complete` 的 `@Override` 与整型常量名投影。
2. **全范围列举、查询与插件扫描重复线性扫描 ZIP 中央目录导致 `O(N²)` `archive_entries` 预算耗尽**：`Engine::list_class_declarations`、`Engine::query`、`Engine::declaration_references`、`Engine::plugins`、单类 `class_source` 内的跨类 `owner_census` 扫描以及无 `FactsCache` 时的 `collect_source_tree_inventory`，在已经完整解析并计费容器中央目录后，读取每个候选条目（以及 `ArtifactTree` 展开每个嵌套归档候选）仍退回从头线性扫描中央目录 `0..=ordinal`；对条目数超过 ~362 的普通 JAR 或多嵌套 JAR 的 WAR 直接击穿默认 `archive_entries = 65536` 上限并截断结果。

## What Changes

- **JVMS §4.7.6 匿名类候选结构守卫（`jarde-java`）**：在 `crates/jarde-java/src/class_unit/driver.rs` 中仅当根类 `InnerClasses`（`assembly_context.resolved_inner_classes`）包含至少一条匹配分配目标类且 `inner_name.is_none()` 的匿名类记录时，才将该返回分配点纳入匿名接口/父类投影候选；普通类、具名内部类与局部类分配保持 `ClassSourceAnonymousInterfaceProjection::Absent`，不再污染 `execution` 平面或阻塞 `@Override`/常量名投影，畸形匿名行（如重复行或非法 `outer_class`）仍进入拒绝通道。
- **复用已验证容器目录的线性 `O(N)` 条目读取（`jarde-reader`、`jarde-query`、`jarde-jvm`、`jarde`）**：
  - 在 `jarde-reader` 的 `ContainerFactsHandle` 增加带完整前置校验的 `read_entry_for_analysis` 与先全量校验再查缓存/直开子容器的 `open_child_container_facts`；扩展 `ArtifactSnapshot::enumerate_with_handle` 与内部复用容器句柄展开子归档的 `enumerate_artifact_tree_with_root_handle`（同时保留原 `enumerate_artifact_tree` 计费不变）；为 `EntryCursor` 持久化 `root_facts` 字段并提供 `container_facts` / `root_container_facts` / `read_current_entry_for_analysis`（同步为 `ScopeCursor` 提供 `read_current_entry_for_analysis`）；
  - `Engine::list_class_declarations` 与 `collect_source_tree_inventory` 复用根容器句柄、`O(depth)` 祖先链 `active_chain` 与损坏子容器防重试记忆，在 `SnapshotAll` 与 `ArtifactTree` 下均消除对根/嵌套容器的平方级目录重扫，完整保留既有覆盖率、损坏目录前缀、重复诊断与非定义读取层契约；
  - 在 `jarde-query` 公开 `ScanReadPolicy { Direct, WalkedLinear, RetainedRoot }` 及对应 `*_with_policy_and_prefilter` 入口（并在 `jarde-jvm` 公开 `declaration_references_with_scan_policy_and_prefilter`），将“同遍历内复用当前已打开容器目录直读”与 `EntryReadMode::RetainedRoot` 正交解耦：`Engine::query`、`Engine::declaration_references` 与 `CensusPortImpl` 全部 3 处扫描默认走 `WalkedLinear`，`RetainedRoot` 无缓存时也经当前游标降至 `O(N)`，`plugin.rs` 通过 `enumerate_with_handle` 消除重复目录扫；
  - 保留 `ArtifactSnapshot::read_entry_for_analysis`、`ArtifactSnapshot::read_retained_entry_for_analysis` 与显式 `EntryReadMode::Direct` 入口的既有记账与安全不变量，并同步更新 8 处锁死旧平方级目录重扫费或假 `Partial` 的既有测试断言。

## Non-Goals

- 不修改默认 `Limits` 数值来掩盖 `O(N²)` 问题。
- 不引入跨请求隐式全局缓存，不改变 `FactsCache` 的显式挂载、容量边界与 `tests/p5_facts_cache.rs` 的计费一致性契约。
- 不在 `Engine::class_source_with_evidence` 中开启跨方法共享 `HeaderDemandScope`（保留逐方法 `ClassHeaders` 停止边界）；`class_source` 与 `declaration_references` Phase 2 中 `HeaderClosure` 在无 `FactsCache` 下的容器句柄复用留作独立后续优化。
- 不改变原 `ArtifactSnapshot::enumerate_artifact_tree` 的独立计费语义，也不改变 Java > 8 真实匿名类（确实携带匿名 `InnerClasses` 行）的拒绝语义。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `class-source-view`: 明确非匿名类分配不得触发匿名投影拒绝、不得污染整类执行平面或阻塞后续类级投影。
- `artifact-views`: 明确类声明列举在单次调用内按线性 `archive_entries` 预算读取范围内已打开容器的候选头，不随候选数平方增长。
- `query-api`: 明确全范围结构查询、声明引用扫描与插件扫描在单次调用内以线性 `archive_entries` 预算读取已枚举容器条目，不随条目序号平方增长。

## Impact

- `crates/jarde-java/src/class_unit/driver.rs`
- `crates/jarde-reader/src/artifact.rs`、`crates/jarde-reader/src/entry_cursor.rs`、`crates/jarde-reader/src/scope_cursor.rs`
- `crates/jarde-query/src/lib.rs`、`crates/jarde-query/src/query.rs`、`crates/jarde-query/src/xref/mod.rs`、`crates/jarde-query/src/plugin.rs`
- `crates/jarde-jvm/src/engine.rs`、`crates/jarde-jvm/src/resolver.rs`
- `src/facade.rs`、`src/fact_port.rs`
- 受影响既有测试的显式更新：`tests/s53_synthetic_hide_closure.rs`、`tests/p4_plugins.rs`、`tests/p1_query_demand.rs`、`tests/d0_demand_counts.rs`、`tests/jvb_source_tree_delivery.rs`、`tests/member_family_external_use.rs`、`tests/fixtures/p1-golden/nested.json`、`tests/fixtures/p1-golden/multi-release.json`，以及新增回归与大条目数线性预算测试。
