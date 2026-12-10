## Why

在完成 `O-M1~O-M3` 后，`Engine::export_source_tree` 对大型 JAR 的冗余解压虽已大幅下降，但在 `byte-buddy-1.18.17.jar`（3,076 类）与 `groovy-6.0.1.jar`（5,510 类）上仍分别残余约 `1.21 GiB` 与 `3.31 GiB` 的重复解压（`groovy` 仍触发 5 次单类 `entry_bytes` 超限），且 `sample` 采样显示 `blake3` 与 `miniz_oxide` 已成为第一大剩余 CPU 热点。根因来自四处纯内部实现冗余：① 256 字节定长 `CpBloom` 在大常量池类与高频成员名（如 `<init>`）上发生位饱和与析取退化；② `jarde-query` 在 `EntryReadMode::RetainedRoot` 内部普查中对同一命中类仍按 `Code`/`Metadata`/`Bootstrap` 重复解压哈希 3 次；③ `class_source_for_tree` 内 29 处依赖头查询每次新建瞬态 `HeaderDemandScope`、`FactPortImpl`（含 `AccessBridgeUseScans`）与剩余 13 处 `analyze_method_ir` 仍走 `Direct` 线性目录扫描；④ `EntryCursor::descend` 与 `ScopeCursor` 在 WAR 嵌套容器上未复用已保留的子容器目录。

## What Changes

- **精简双表 CSR 精确常量池倒排索引（`ExactCensusIndex`）**：在 `export_source_tree` 单遍盘点阶段，用只读双表 CSR 倒排表（`classes` 类名表 + `member_shapes` `(name_id, descriptor_id)` 表，绝不驻留任意普通 `Utf8` 字面量，同时修正 `DescriptorCursor::object_name` 与空 owner `b""` 边界，外加未确认/停机/畸形常量池类的保守兜底）替代 `CensusBloomIndex` 中的 256 字节有损 `CpBloom`，在不改变公开 `CpBloom`（`FocusSession` 继续使用）的前提下消除 100% 假阳性类解压且将大语料内存压在数十 MiB 内。
- **`RetainedRoot` 内部普查单次单元物化**：在 `jarde-query` 中仅当 `EntryReadMode::RetainedRoot` 时，将单次单元迭代内的 `OnceCell<UnitContent>` 与 `OnceCell<Arc<ClassFacts>>` 共享给 `Code`、`Metadata` 与 `Bootstrap` 三个消费步（每次命中均执行 `budget.poll()?`）；公开 `Engine::query`（`EntryReadMode::Direct`）保持原样不动。
- **WAR 嵌套子容器保留复用（覆盖 `EntryCursor` 与 `ScopeCursor`）**：在 `EntryCursor::descend`（`retained_root == true`）及新增 `ArtifactSnapshot::scope_cursor_retained_root`（供 `UnitStream::Walked` 在 `RetainedRoot` 下调用，覆盖 WAR `ArtifactTree` 的普查点 3–6）中优先查询 `retained_container_facts(&origin, budget)`，且保持 `NestedDepth` 超限沿原有 `walk_stops` 分支非停机降级。
- **类任务级 `HeaderDemandScope` 复用与 `FactPortImpl` / 13 处 `analyze_method_ir` 读模式闭环**：为 `HeaderDemandScope` 与 `FactPortImpl` 增加 `EntryReadMode` 支持，在 `class_source_inner`（仅 `RetainedRoot`）栈帧上持有独立的无字节缺失 hint 的类任务级 `RefCell<HeaderDemandScope>` 服务 `resolve_class_source_dependency_binding`（增量切片 `confirmed_reads()[reads_before..]` 并记录 memo 命中依赖）与 `prove_sealed_base_and_children`，并将 `src/facade.rs` 剩余 13 处内部 `analyze_method_ir` 统一接入 `ctx.read_mode`。

## Non-Goals

- 不修改任何公开查询或单类接口（`Engine::query`、`Engine::declaration_references`、`Engine::class_source`、`Engine::recover_method`、`Engine::list_class_declarations`）的读取路径、预算计费数字或外部行为契约（故 `skip_specs: true`）。
- 不修改 `FocusSession` 的 `CP_BLOOM_BYTES = 256` 序列化格式与接口。
- 不引入淘汰策略或无上限全局缓存。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

无（纯内部语义等价算法与工作量优化，不改变任何外部行为规格）。

## Impact

涉及 `crates/jarde-reader/src/{cp_bloom.rs, entry_cursor.rs, scope_cursor.rs, artifact.rs}`、`crates/jarde-query/src/xref/{mod.rs, code.rs, metadata.rs, bootstrap.rs}`、`crates/jarde-jvm/src/{header_demand.rs, providers.rs}`、`src/{fact_port.rs, facade.rs, source_tree.rs}` 及配套等价回归测试。不新增第三方依赖、不修改 `Cargo.lock`、不使用 `unsafe`，严格遵守 `tests/p5_benchmark.rs` 源码守卫禁用词清单（禁止在生产源码与注释中出现 `mod index` 或保留缓存类名/模块名）。
