## Context

`O-M3` 引入的 `CensusBloomIndex` 使用固定 2,048 bit（`k = 4`）的 `CpBloom`。在真实大型产物中，单个大类往往含 400–1,200 个常量池键，位占用率达 54%–90%；同时 `DeclarationRefQuery` 按 `MemberShape { name, descriptor }` 过滤 `<init>`、`this$0`、`access$000` 时退化为单 `Utf8` 探针，导致每轮折叠普查仍有大量无关大类假阳性通过，且每个通过类在 `jarde-query` 内被 `Code`/`Metadata`/`Bootstrap` 重复解压 3 次。此外，`src/facade.rs` 中 29 处依赖绑定每次重建瞬态 `HeaderDemandScope`、`FactPortImpl`（含 `AccessBridgeUseScans`）与 13 处内部 `analyze_method_ir` 仍走 `Direct` 模式、`EntryCursor::descend` 与 `ScopeCursor` 在嵌套 WAR 容器上绕过已保留子容器事实。

## Goals / Non-Goals

**Goals:**
- 在 `export_source_tree` 足额预算路径下，100% 保持生成的 `.java` 文本、折叠结论、诊断与 `SourceTreeManifest` 语义不变；
- 将折叠普查的无关类假阳性解压降至 **0**（0% 假阴性），将命中类的单遍扫描解压次数从 `3×` 降至 `1×`；
- 闭合 `class_source_for_tree` 内全部依赖头查询、`FactPortImpl`、方法 IR 分析与 WAR 嵌套子容器游标（`EntryCursor` + `ScopeCursor`）的 `RetainedRoot` 复用链路。

**Non-Goals:**
- 不改动 `EntryReadMode::Direct` 下 `Engine::query` 与公开 `Engine::class_source`/`Engine::recover_method` 的逐消费步独立读取计费（保留 `p1_xref_golden`、`p5_corpus_fingerprint`、`p5_benchmark` 与 `p5_facts_cache` 全部锁定断言）；
- 不把阶段 1 的全量类字节无条件塞入固定槽位缓存以免饿死类事实槽位。

## Decisions

### 1. 零假阴性常量池枚举器 + 精简双表 CSR 倒排索引 `ExactCensusIndex`
- **单一提取所有权（`crates/jarde-reader/src/cp_bloom.rs`）**：提取共享的常量池引用符号枚举器供 `CpBloom` 与 `ExactCensusIndex` 复用（不改 `CpBloom` 256B 格式），并修复 `extract_descriptor_and_signature_classes` 与 `DescriptorCursor::object_name` 的边界差异：对含 `b';'` 的 `CONSTANT_Utf8` 同时执行 JVMS §4.7.9.1 泛型签名扫描和 `descriptor_types`（`b'('` 按方法描述符，`b'[' | b'L'` 按字段描述符，忽略非描述符字符串错误），完整覆盖含 `.`、`:`、`<`、`>`、`[` 的 `L...;` 描述符。
- **精简双表 CSR 布局（零普通 `Utf8` 膨胀）**：全量核对 `jarde-query/src/xref/{code,metadata,bootstrap,resource}.rs` 全部 `SymbolRef` 构造点证实：100% 的 `SymbolRef::Field`/`Method` 均来自 `CONSTANT_NameAndType`（含 `FieldRef`/`MethodRef`/`InterfaceMethodRef`/`Dynamic`/`InvokeDynamic`/`EnclosingMethod`），不存在无 `NameAndType` 的单 `Utf8` 成员路径。因此 `ExactCensusIndex` 仅构建两张扁平 CSR 倒排表（`postings: Vec<u32>` + `HashMap<Key, (u32, u32)>`）+ `StringArena`（只驻留类名与 `NameAndType` 名/描述符）+ `locations: HashMap<PhysicalClassLocation, u32>`：
  1. `classes: HashMap<u32, (u32, u32)>`：`CONSTANT_Class`（原始名与剥离 `[`/`L...;` 后的元素类名）、成员引用 owner、`Utf8` 描述符与泛型签名类名；
  2. `member_shapes: HashMap<(u32, u32), (u32, u32)>`：所有 `NameAndType`、`FieldRef`、`MethodRef`、`InterfaceMethodRef`、`Dynamic`、`InvokeDynamic` 的 `(name_id, descriptor_id)`。
- **精确查询谓词（未入表位置保守返回 `true`）**：
  - `may_mention_owner(loc, owner)`：`owner.is_empty()` 或 `classes` 命中 `(owner, unit_id)`；
  - `may_mention_member_shape(loc, name, desc)`：`member_shapes` 命中 `((name, desc), unit_id)`（无单 `Utf8` 回退）；
  - `may_mention_symbol(loc, sym)`：`Class` 查 `may_mention_owner`，`Field`/`Method` 查 `(owner.is_empty() || may_mention_owner) && may_mention_member_shape`（天然覆盖 `Dynamic`/`InvokeDynamic` 空 owner `b""` 与 `EnclosingMethod`）；
  - `may_mention_owner_member(loc, owner, _name)`（`SignaturePolymorphic`）：`owner.is_empty() || may_mention_owner(loc, owner)`（零假阴性、零饱和误报、省去大表内存）。
- 严格避开 `tests/p5_benchmark.rs` 禁止词（不使用 `mod index`）。

### 2. `jarde-query` 在 `EntryReadMode::RetainedRoot` 下共享单单元 `UnitContent` 与 `ClassFacts`
- 在 `crates/jarde-query/src/xref/mod.rs` 的 `run_pass` 栈帧上，当 `ctx.entry_read_mode() == EntryReadMode::RetainedRoot` 时，通过 `OnceCell<UnitContent>` 与 `OnceCell<Arc<ClassFacts>>` 在 `Code`、`Metadata`、`Bootstrap` 间共享单次解压与解析结果。
- 每次 `OnceCell` 命中返回前**必须**执行 `ctx.budget().poll()?`，确保单元内中途取消或超时表现与 `Direct` 一致；`EntryReadMode::Direct` 路径保持原样不动。

### 3. `EntryCursor::descend` 与 `ScopeCursor` 双游标 WAR 嵌套子容器复用
- 在 `crates/jarde-reader/src/entry_cursor.rs`（`retained_root == true`）及新增 `ArtifactSnapshot::scope_cursor_retained_root`（`crates/jarde-reader/src/scope_cursor.rs`，并在 `xref/mod.rs` `UnitStream::open` 的 `RetainedRoot` 分支调用，覆盖 WAR `ArtifactTree` 的普查点 3–6）中，进入嵌套子归档前先查 `snapshot.retained_container_facts(&origin, budget)`，未命中再回退 `child_container_facts`（绝不查 `held_facts`，命中时仍执行 `note_container` 维持诊断与覆盖率一致）。
- **禁止**在 `match opened` / `match child` 之前对 `retained_container_facts` 使用裸 `?`：必须让 `BudgetExceeded { NestedDepth }` 走既有 `walk_stops` 非停机降级分支，记录子树诊断并继续扫描兄弟容器。

### 4. 类任务级无 hint `HeaderDemandScope` 复用 + `FactPortImpl` 与 13 处 `analyze_method_ir` 闭环
- 为 `HeaderDemandScope` 与 `FactPortImpl` 增加 `open_with_read_mode(..., EntryReadMode)`，将 `src/facade.rs:7840, 25422, 31347` 的 `FactPortImpl` 接入 `ctx.read_mode`（`providers.rs:2249` 可顺带使用 `class_facts_shared` 避免命中克隆）。
- 在 `class_source_inner` 仅当 `ctx.read_mode == EntryReadMode::RetainedRoot` 时在单类任务栈帧上建立独立的**无 `with_prepared_class` hint** 的 `RefCell<HeaderDemandScope<'_>>`（绝不与 `FactPortImpl` 无字节 hint 作用域混用，保证 `selected.bytes().is_some()`），经 `ClassSourceContext<'a>` 的 `dependency_scope: Option<&'a RefCell<HeaderDemandScope<'a>>>` 透传给 `resolve_class_source_dependency_binding` 与 `prove_sealed_base_and_children`：
  - 每次查询记录 `reads_before = scope.confirmed_reads().len()`，仅遍历新增切片 `&scope.confirmed_reads()[reads_before..]`，避免先前查询读记录串入后续 `inputs`；
  - 若新增切片为空（memo 命中）且 `inputs` 为 `Some` 且结果为 `Found(selected)`，补充调用 `note_recovery_dependency(inputs, &selected.defining_loader, &selected.definition, budget)?`；
  - 严格将 `borrow_mut()` 限定在 `demand_from_loader` + 切片读取内，消除重入风险。
- 将 `src/facade.rs` 剩余 13 处内部 `jarde_jvm::analyze_method_ir` 调用全部改为 `analyze_method_ir_with_read_mode(..., ctx.read_mode, ...)`；公开 `Engine::class_source` 与 `Engine::recover_method` 保持 `Direct` 与 `dependency_scope: None`。

## Risks / Trade-offs

- **紧单类 `entry_bytes` 预算下的完成度提升**：消除假阳性与 3× 解压后，原先在 `groovy-6.0.1.jar` 上因 64 MiB 单类 `entry_bytes` 超限而退回未折叠的 5 个类将正常完成折叠普查，这是消除冗余工作后的预期正向结果。
- **P5 源码守卫**：所有非白名单生产源码与注释严禁出现 `mod index` 或被 `tests/p5_benchmark.rs` 锁定的缓存构造/模块字面串；新增带缓存的集成测试统一放在 `crates/jarde-reader/tests/retained_root_entry_reads.rs` 与 `crates/jarde-query/tests/retained_root_read_mode.rs`。

## Migration Plan

按 4 个顺序独立增量落地（增量 1 `ExactCensusIndex` → 增量 2 `RetainedRoot` 单单元共享 → 增量 3 `EntryCursor` + `ScopeCursor` 嵌套容器复用 → 增量 4 类任务 `HeaderDemandScope` + `FactPortImpl` + 13 处 `analyze_method_ir`），每步均保持 `p5_*` 与 `p1_xref_golden` 全绿。

## Open Questions

无。
