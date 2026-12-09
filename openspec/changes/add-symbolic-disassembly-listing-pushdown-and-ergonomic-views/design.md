## Context

`jarde` 作为纯 Rust 分析与反编译引擎库，未来由 `reverse-engine` 的 `backend-jar` 在有界响应字节配额内调用。Change A 解决假 `Partial` 与平方级目录重扫后，实测暴露出的四类引擎级能力缺口均落在 `jarde` 本体（不涉及 MCP 协议）：

1. **P0-3 符号反汇编**：`crates/jarde-reader/src/classfile.rs:4107` 的 `MethodCodeFacts` 已完整解码 `instructions`、`operands: Vec<InstructionOperands>`（`L4328`）、`exception_handlers` 与 `LocalDebugTable`（`LocalVariableTable`，`[start_bci, end_bci)` 区间），但公开 `Engine::inspect_method_bytecode` 仅输出原始数字 `opcode: u8` 与字节偏移 `operands_span`。
2. **P1-2A 类列举下推过滤与分页**：`Engine::list_class_candidates`（`src/facade.rs:964`）与 `Engine::list_class_declarations`（`src/facade.rs:1036`）一次性返回全量 `Vec`，缺少在物化/读头前剪枝的下推过滤与分页入口。
3. **P1-2B `FocusSession` 盲区**：`collect_outgoing_neighbors`（`src/focus/session.rs:1799`）与 `collect_cp_outgoing_edge`（`L2491`）仅收集快照内跨类邻居，跳过同类自环成员调用/字段引用与快照外部符号引用。
4. **P2-1 `EmissionStyle::Ergonomic` 补齐与两处发射缺陷**：`EmissionStyle` 仅接入 `source_tree` 与 `focus`；`crates/jarde-java/src/emit/mod.rs:876, 1049, 1067` 的 `else if` 闭合大括号丢失整层 `4 * indent` 缩进；JDK 7/8 `javac` 在 `BinaryCodec.decode`/`encode` 等处生成的两条相邻同类型 `checkcast` 在 `render_checkcast_value`（`crates/jarde-java/src/method_build/lower.rs:18503-18521`）中被无条件叠加成双重强转 `(byte[]) (byte[]) x`。

## Goals / Non-Goals

**Goals:**
- 零重复解码器、零重复计费：在 `jarde-reader` 内拆分已解析结构复用路径，构建无损（`JvmBytes`）符号反汇编模型与 `Engine::disassemble_target_method` / `Engine::disassemble_method` / `jarde-cli disassemble`。
- 零破坏现有调用点：通过新增分页过滤入口、`FocusStrategy` 新变体与 `Engine::*_with_style` 兄弟方法暴露全部能力，保持既有 `ClassSourceRequest`、`FocusWindow`、`list_class_*`、`class_source`、`recover_method` 默认语义与测试零回归。
- 严格热区状态机保真与 `jarde-java` 边界单责：扩展 `ClosureCoverage` / `HotRegion::satisfies_window` / `observe_closure` 并隔离方法级种子与类级热区；所有 `Ergonomic` 文本重写及 `class_map` / 派生区间 / `RecoveryArtifact.binding` 同步由 `jarde-java` 统一拥有。

**Non-Goals:**
- 不引入任何 MCP/协议层依赖。
- 不修改 `enumswitch.rs` 已测试的 `jre_enumswitch_shape` 诊断行为。
- 不放宽 `ergonomic.rs` 对 `InheritedScopeProof::OpenUnproved` 的类型安全守卫。
- 不在反汇编中额外读取类级 `BootstrapMethods` 属性表（`InvokeDynamic`/`Dynamic` 仅输出 CP 字段）。
- 不扩充 `assignability.rs`（留待 Change C）。

## Decisions

### Decision 1: `jarde-reader` 单一真相、无损、零双扣的符号字节码反汇编（P0-3）

1. **规范助记符与数组类型表（`crates/jarde-reader/src/classfile.rs`）**：
   - 新增 `pub fn opcode_mnemonic(opcode: u8) -> Option<&'static str>`（覆盖 JVMS §6.5 全部 `0x00..=0xc9` 合法操作码，含 `jsr`/`ret`/`jsr_w`/`goto_w`）与 `pub fn newarray_type_name(atype: u8) -> Option<&'static str>`（`4..=11` → `"boolean"`, `"char"`, `"float"`, `"double"`, `"byte"`, `"short"`, `"int"`, `"long"`）。
   - 对 `wide`（`0xc4`）指令：`SymbolicInstruction.opcode` 保留原始 `0xc4`，`wide = true`，`mnemonic` 查 `InstructionOperands.effective_opcode` 对应的助记符，单行 `text` 渲染为 `wide <mnemonic> ...`。
2. **无损结构化输出模型（`crates/jarde-reader/src/classfile.rs`，经 `jarde-reader` 与 `jarde` 再导出）**：
   - 所有原始符号名、描述符、字符串值均使用 **`JvmBytes`**（对齐 `CpEntryKind` 与 `LocalDebugName`，绝不对非法 MUTF-8 强转 `JvmString` 导致失败或 panic；仅格式化 `text` 时以可读转义形式输出）。
   - `SymbolicCpRef`（`#[serde(tag = "kind", rename_all = "snake_case")]`）：完整覆盖 `CpEntryKind` 全部标签——`Utf8 { bytes }`、`Class { name }`、`Field { owner, name, descriptor }`、`Method { owner, name, descriptor }`、`InterfaceMethod { owner, name, descriptor }`、`String { value }`、`Integer { value }`、`Float { bits }`、`Long { value }`、`Double { bits }`、`NameAndType { name, descriptor }`、`MethodType { descriptor }`、`MethodHandle { reference_kind, reference_index, target: Option<Box<SymbolicCpTarget>> }`（**严格 1 跳非递归解析**：`SymbolicCpTarget` 仅含 `Field`/`Method`/`InterfaceMethod`/`Raw`，免疫自指循环栈溢出）、`Dynamic { bootstrap_method_attr_index, name, descriptor }`、`InvokeDynamic { bootstrap_method_attr_index, name, descriptor }`、`Module { name }`、`Package { name }`、`Raw { tag }`（CP 索引越界或损坏时安全降级为 `Raw`）。
   - `SymbolicOperand`（`#[serde(tag = "kind", rename_all = "snake_case")]`）按 **`effective_opcode` 确定性优先级**从 `InstructionOperands` 构造（消除 `ldc`/`multianewarray`/`invokeinterface`/`iinc` 多字段并存二义性）：
     1. `effective_opcode == 0x84`（`iinc`）→ `Iinc { index, name, increment }`
     2. `effective_opcode == 0xb9`（`invokeinterface`）→ `InvokeInterface { cp_index, symbol, count }`
     3. `effective_opcode == 0xc5`（`multianewarray`）→ `MultiANewArray { cp_index, class_name, dimensions }`
     4. `effective_opcode == 0xbc`（`newarray`）→ `NewArray { atype, element_type }`
     5. `switch.is_some()` → `TableSwitch { default_bci, low, high, targets }` / `LookupSwitch { default_bci, pairs }`（全部跳转目标使用 `i64::from(bci) + i64::from(offset)`）
     6. `branch_offset.is_some()` → `Branch { offset, target_bci }`
     7. `constant_pool_index.is_some()`（涵盖 `ldc`/`ldc_w`/`ldc2_w`/`getfield`/`invoke*`/`new`/`checkcast`/`instanceof`/`anewarray` 等，其中 `ldc` 常量值由 `symbol: Option<SymbolicCpRef>` 完整承载，不丢 `cp_index`）→ `ConstantPool { cp_index, symbol }`
     8. `local.is_some()` → `Local { index, name, descriptor }`
     9. `immediate.is_some()` → `Immediate(ImmediateValue)`（`ImmediateValue` 增加 `Serialize, Deserialize`）
     10. 其余无操作数指令 → `None`。
   - **JVMS §4.7.13 LVT 区间匹配规则**（`LocalDebugName` 持有 `[start_bci, end_bci)`）：
     - 对 `load`/`iinc`/`ret` 指令：匹配 `entry.index == slot && entry.start_bci <= bci && bci < entry.end_bci`；
     - 对 `store` 指令（`effective_opcode ∈ 0x36..=0x4e`）：先查 `start_bci <= bci < end_bci`，无匹配时再查 `entry.start_bci == bci.saturating_add(width)`（`javac` 局部变量表常自写入后的下一指令生效）；
     - 若匹配到多条冲突记录，保守返回 `None`（不猜测）。
   - `SymbolicExceptionHandler { ordinal, start_bci, end_bci, handler_bci, catch_type_index, catch_type: Option<JvmBytes> }`、`SymbolicLocalVariable { start_bci, end_bci, index, name: JvmBytes, descriptor: JvmBytes }`、`MethodDisassembly`。
3. **单一解析路径与诚实计费（消除二次 `Class::new` 与双扣 `ClassBytes`/`OutputBytes`）**：
   - 在 `crates/jarde-reader/src/classfile.rs` 内部分解出共享入口：
     - `pub fn disassemble_method_bytecode(bytes: &[u8], selector: MethodSelector, budget: &mut Budget) -> Result<MethodDisassembly>`：调用一次 `Class::new(bytes)` + 常量池解析（仅解析常量池与目标方法 `Code` 属性，**不走**给全类所有字段/方法属性壳计费 `AttributeBytes` 的 `class_facts`），校验 `ClassBytes` 后解码该单个方法体（复用 `decode_code_attribute` / `MethodCodeFacts`，无 `Code` 返回 `Error::unsupported("classfile_method_has_no_code", ...)`）；
     - 内部共享 helper `disassemble_decoded_method(bytes, already_charged_class_bytes: bool, selector, budget)` 供 `Engine::disassemble_method` 在 `bind_class` 已读取并计费 `ClassBytes` 后传入 `already_charged_class_bytes = true`，**绝不二次计费 `ClassBytes`**；
     - 逐条组装 `SymbolicInstruction` 与渲染 `text` 时计费 `ResultItems` 与 `OutputBytes`（`text.len()`），循环前轮询 `budget.poll()?`；遇预算停止/取消保留已解码前缀、`stopped_at` 与非 `Complete` `execution`。
   - `crates/jarde-reader/src/inspect.rs` 新增 `EngineDisassemblyReport { source, disassembly, coverage }` 与 `pub fn disassemble_method(snapshot, target: ClassTarget<'_>, selector, budget)`：读取目标字节使用 **`Intermediate` 计费**（`root_bytes_for_analysis` / `read_entry_for_analysis`，绝不走 `CallerOutput` 导致对未返回的原始 `.class` 字节双扣 `OutputBytes`）。
   - `src/facade.rs` 暴露：
     - `Engine::disassemble_target_method(&self, snapshot, target, selector, budget) -> Result<EngineDisassemblyReport>`；
     - `Engine::disassemble_method(&self, snapshot, scope, class: &ClassRef, method_name: &JvmBytes, descriptor: Option<&JvmBytes>, budget) -> Result<OperationOutcome<MethodDisassemblyReport>>`：复用 `bind_class`（同名多类 → `OperationOutcome::Ambiguous` 返回 `ClassDeclaration` 候选）与 `resolve_body_name`（同类中同名多描述符重载 → `OperationOutcome::Ambiguous` 返回 `Method` 候选；成员表截断 `BodyResolution::NotReached` → `OperationOutcome::Incomplete`），再计费 `CountedBudgetDimension::MethodBodies(1)` 并复用已读字节调用 `disassemble_decoded_method(..., already_charged_class_bytes = true, ...)`。
   - `crates/jarde-cli/src/task.rs` 新增 `disassemble` 子命令：`--input`、`--class`（复用 `class_argument`，支持类名或 `PhysicalDefinitionId` JSON）、`--method`、可选 `--descriptor`、`--format text|json`（默认 `text` 输出 `report.text`），歧义/未完成沿用 `Answer::outcome`（退出码 `3` / `4`）。

### Decision 2: 类列举过滤与分页下推（P1-2A）

1. **请求与报告模型（`src/facade.rs`，再导出于 `src/lib.rs`）**：
   - `ClassFilterBasis`: `CandidatePath`（默认） | `DeclaredName`。
   - `ClassListingFilter`（`Default` 全空表示不过滤；多条件之间为逻辑 **AND**）：
     - `pub prefix: Option<String>`（`.` 归一化为 `/`）
     - `pub package: Option<String>`（`.` 归一化为 `/`；空串 `""` 匹配不含 `/` 的默认包，非空匹配 `<pkg>/<SimpleName>` 且 `<SimpleName>` 不含 `/`）
     - `pub contains: Option<String>`（区分大小写子串）
     - `pub match_basis: ClassFilterBasis`
     - 非 UTF-8 原始字节路径按字节安全比较（基于归一化字节前缀/包段/子串），绝不因非 UTF-8 panic；`module-info` / `package-info` 照常视为合法 `.class` 候选。
   - `ClassListingPage`（`Default { offset: 0, limit: None }`）：`limit == Some(0)` 显式返回 `Error::invalid_input("invalid_page_limit", ...)`。
   - `PagedClassCandidateListing` / `PagedClassDeclarationListing`：含 `view`, `items`, `total_candidates: u64`, `matched_candidates: Option<u64>`（仅当完整扫描完所有候选时填充 `Some(n)`，因分页提前止步或中途中断时为 `None`）, `offset: usize`, `has_more: bool`, `next_offset: Option<usize>`, `unconfirmed`（声明列举：仅记录本页窗口内因失败/中断未确认的项，绝不把页尾之后未触达的数千候选塞入 `unconfirmed`）, `coverage`, `execution`, `diagnostics`。
2. **下推剪枝、边界与覆盖率语义**：
   - 将 `candidate_internal_name_from_raw_path` 抽为共享辅助供 `focus` 与 `facade` 共同调用（支持 `WEB-INF/classes/`、`BOOT-INF/classes/`、`META-INF/versions/N/` 与普通根目录）。
   - **`Engine::list_class_candidates_filtered`**：
     - **仅列 `.class` 候选**（跳过非 `.class` `Resource`，对齐 `total_candidates` 语义）；
     - 传入 `ClassFilterBasis::DeclaredName` 时立即返回 `Error::invalid_input("candidate_listing_declared_filter_unsupported", ...)`；
     - 在 `ArtifactKind::StandaloneClass` 上（无物理路径名），若 filter 非空立即返回 `Error::invalid_input("standalone_class_path_filter_unsupported", ...)`，若 filter 为空则按 `(offset, limit)` 返回该唯一独立类根候选；
     - 流式匹配跳过前 `offset` 项（不付 `ResultItems`），收集最多 `limit` 项（逐条付 `ResultItems`），向后探测 1 条匹配置 `has_more = true` 后止步；`next_offset = has_more.then_some(offset + items.len())`。
   - **`Engine::list_class_declarations_filtered`**：
     - 复用 Change A 的 `scan_scope_with_root_handle` + `ScopedContainerReader` 保持 `O(N)` `archive_entries`；
     - 在 `ArtifactKind::StandaloneClass` 上（无路径名），两种 `match_basis` 均读取其唯一类头并按声明 `this_class` 执行过滤匹配；
     - **`CandidatePath` 模式**：先用路径过滤候选，跳过前 `offset` 个匹配候选，仅对窗口 `[offset .. offset + limit]` 读取类头（计费 `ClassHeaders`/`ResultItems`），通过检查第 `offset + limit + 1` 个匹配路径候选判定 `has_more`（**无需多读第 `limit + 1` 个类头**）；路径名与 `this_class` 不一致的类照常返回 `PathNameDiffers` + `navigation_path_name_mismatch` 诊断；
     - **`DeclaredName` 模式**：顺序读类头并按 `this_class` 匹配，跳过前 `offset` 个匹配声明，收集 `limit` 条，探测到第 `offset + limit + 1` 个匹配声明即止步并置 `has_more = true`；
     - **中断与分页覆盖率语义**：
       - 页内读取失败、预算耗尽或取消：`execution` 为非 `Complete`，仅将当前失败/未读窗口项记入 `unconfirmed`，`next_offset = Some(offset + items.len())`，`has_more = true`（若后仍有未处理候选）；
       - 正常分页止步（`execution == Complete`, `has_more == true`）：`coverage` 显式记录已检查前缀范围与未检查后缀范围（`CoverageState::Partial` 表示存在未翻页的后续范围，而 `execution` 保持 `Complete` 区分“分页截断”与“执行失败”）；翻到末页（`has_more == false` 且枚举完整）时 `CoverageState::CompleteWithinSchema` 且 `matched_candidates = Some(...)`。
   - 既有 `list_class_candidates` / `list_class_declarations` 保持签名与行为 100% 不变；`jarde-cli list-classes` 新增 `--prefix`/`--package`/`--contains`/`--match-basis path|declared`/`--offset`/`--limit`（无任何新参数时走旧路径，输出结构零变动）。

### Decision 3: `FocusStrategy` 扩展同类边与外部符号摘要（P1-2B）

1. **枚举与模型（`src/focus/mod.rs`）**：
   - `FocusStrategy` 新增 `SameClassRefs` 与 `ExternalSymbols`（零改动 `FocusWindow` 字段）。
   - 新增 `FocusExternalSymbol { pub from: PhysicalDefinitionId, pub target_class: String, pub kind: FocusEdgeKind, pub member: Option<String> }`（`Ord`/`Eq`/`Hash`/`Serialize`/`Deserialize`）；`FocusClosure` 新增 `#[serde(default)] pub external_symbols: Vec<FocusExternalSymbol>`。
2. **热区状态机保真（`src/focus/hot_region.rs`、`src/focus/session.rs`）**：
   - **`RegionCoverage`**（`u8`，现有 6 位 `0..=5`）新增 `SAME_CLASS_REFS = 1 << 6` 与 `EXTERNAL_SYMBOLS = 1 << 7`，同步更新 `from_strategies` 与 `labels`（`"same_class_refs"` / `"external_symbols"`）。
   - **`ClosureCoverage`（真实温命中判定点，见 `hot_region.rs:226-267, 350-399`）** 新增：
     - `pub same_class_refs: Option<LayerCoverageState>`
     - `pub external_symbols: Option<LayerCoverageState>`
     在 `HotRegion::satisfies_window` 中显式校验这两个字段（包括 `RegionCapBounds` 完整性）；在 `HotRegionTracker::observe_closure` 合并热区时，采用与 `decompiled` 相同的**全核覆盖规则**（`hot_region.rs:536-541`）：若合并引入了尚未扫描的新 `core_classes`（即 `merged_core != prev_core` 且本次未扫该层），必须清空对应 `same_class_refs` / `external_symbols` 层，防止假温命中。
   - **方法级种子（`is_member_scoped_seed`）隔离**：
     - 在 `try_hot_region_fast_path` 中，当 `is_member_scoped_seed` 且请求包含 `OutgoingCalls`、`SameClassRefs` 或 `ExternalSymbols` 任一策略时，跳过类级热区边复用，走方法窗口精确扫描（防止把全类的同类边/外部符号塞给单方法请求）；
     - 写回热区时，`is_member_scoped_seed` 绝不将方法窗口的 `SameClassRefs` / `ExternalSymbols` 写入类级 `ClosureCoverage` 或污染 `HotRegion.edges` / `external_symbols`（防止随后类级或其他方法请求假温命中）。
   - **单次合并扫描与精确过滤（`src/focus/session.rs`）**：
     - 对每个出队的 `(current_def, depth)`，合并处理 `OutgoingCalls` / `SameClassRefs` / `ExternalSymbols`（即使调用方仅传 `[SameClassRefs, ExternalSymbols]` 不含 `OutgoingCalls` 也能执行，且对 `FocusSeed::Method` 仅解码方法字节码 **1 次**、对类级仅遍历常量池 **1 次**）；
     - **`SameClassRefs`**：仅对 `MethodRef` / `InterfaceMethodRef` / `FieldRef` 且 `owner == current_this_class` 生成 `FocusEdge { from: current_def, to: current_def, kind: Calls | ReferencesField, member: Some(label) }`（不入队 BFS，且不生成无意义的 `ReferencesType` 指向自身的常量池自环）；
     - **`ExternalSymbols`**：对 `MethodRef` / `InterfaceMethodRef` / `FieldRef` / `Class` 先做**数组描述符归一化**（若 `owner` 以 `[` 开头：剥离前导 `[`，若是 `L<internal>;` 提取 `<internal>` 再用 `inv.has_candidates_for_name` 判定——快照内类的数组 `[Lcom/in_snapshot/Foo;` 不得误报为外部符号；原始类型数组如 `[B`/`[I` 跳过不计为外部类符号），仅当归一化后的类名 `!inv.has_candidates_for_name(...)` 时记录 `FocusExternalSymbol`（`BTreeSet` 确定性去重排序）；
     - **温命中反向裁剪自洽**：当温命中热区包含 `SameClassRefs`/`ExternalSymbols` 但当前请求未请求时，过滤掉 `from == to` 边与清空 `external_symbols`，并同步从返回的 `FocusClosure.coverage_bits` / `coverage_labels` 清除未请求位。
   - `jarde-cli focus` 新增 `--include-same-class` 与 `--include-external` 开关。

### Decision 4: `jarde-java` 单责的 `Ergonomic` 单类/单方法视图与两处发射修复（P2-1）

1. **裸方法体与安全导入作用域（`crates/jarde-java/src/emit/ergonomic.rs`）**：
   - 将 `omit_trailing_void_returns` 拆出 `omit_trailing_void_returns_inner(tokens, bare_method_root: bool)`：当 `bare_method_root == true` 且 `brace_stack.is_empty()` 时，首个顶层 `{` 压入 `BraceKind::MethodBody`（嵌套控制块仍走原 `classify_open_brace`）。
   - 新增 `pub fn format_ergonomic_source_with_import_scope(source: &str, same_package_types: Option<&BTreeSet<String>>) -> String`：`Some(same_pkg)` 等价于 `format_ergonomic_source`；`None` 跳过 `plan_and_apply_imports`，仅运行作用域无关安全简化。
   - 新增 `pub fn format_ergonomic_method(source: &str) -> String`：运行 `strip_boilerplate_comments` → `rewrite_hex_floats` → `simplify_null_negations` → `omit_trailing_void_returns_inner(tokens, true)`，绝不插入 `import`。
2. **`jarde-java` 侧报告状态自洽方法（`class_unit/source_model.rs`、`report.rs`、`artifact.rs`）**：
   - `ClassSourceReport::apply_ergonomic_style(&mut self, same_package_types: Option<&BTreeSet<String>>)`（`crates/jarde-java/src/class_unit/source_model.rs`）：
     - 重写 `self.text = format_ergonomic_source_with_import_scope(&self.text, same_package_types)`；
     - 用 `ClassSourceMap::bind_full(&self.text, ClassSourceMapState::NotRequested, Vec::new(), Vec::new(), Vec::new())` 重新绑定 `self.class_map`（保证 BLAKE3 摘要与重写后 `self.text` 一致）；
     - 清理序列化到 JSON 的顶层 canonical 字节偏移区间（`integer_constant_projections.clear()`，以及清空 `member_family`/`nested_enum_family`/`nested_annotation_family`/`anonymous_interface_projection` 中的 `derived` 字节偏移切片），确保 JSON 中不出现指向错位字节的区间（各方法 `self.methods[i].outcome.report` 仍保持自身 canonical 文本与自身锚定 `source_map` 一致）。
   - `RecoveryReport::apply_ergonomic_method_style(&mut self)`（`crates/jarde-java/src/report.rs`）：
     - 重写 `self.text = format_ergonomic_method(&self.text)`；
     - 同步通过 `self.artifact.binding` 重算 `text_bytes` 与 `text_digest`（FNV-1a-128），保证 `artifact.binding` 与 `self.text` 100% 一致。
3. **Engine 与 CLI 风格接线（`src/facade.rs`、`crates/jarde-cli/src/task.rs`）**：
   - 新增 `Engine::class_source_with_style(&self, content, request, style, evidence, budget)`、`Engine::recover_method_with_style(&self, content, source_target, request, style, evidence, budget)` 与 `Engine::recover_target_with_style(...)`：
     - `Canonical` 零开销委托原路径；
     - `Ergonomic` 显式校验冲突组合：若调用方在 `evidence` 中请求了 `RecoveryEvidenceKind::SourceMap`（或 `recover` 中传入了 `expected_artifact`），直接返回 `Error::invalid_input("ergonomic_source_map_unsupported", ...)`（绝不先付 `IrItems` 生成映射再清空破坏 `RecoveryEvidence::agrees_with`）；
     - `class_source_with_style(Ergonomic)` 同包类型收集严格遵循闭合作用域安全守卫：
       - **仅当** `content.len() == 1`、`snapshot.kind() == ArtifactKind::Zip`、`environment.scope == PhysicalScope::SnapshotAll`、且 `request.environment.policy` 不是 `EnvironmentPolicy::SingleClass` 时，才收集同包简单名集合；
       - 若 `request.class` 为 `ClassRef::Name`，直接复用绑定阶段的目录扫描结果（零双扣 `ArchiveEntries`）；若为 `ClassRef::Definition`，仅扫描根目录条目名（不读任何兄弟 `.class` 头，`ClassHeaders = 0`）；
       - 遇 `Error::Cancelled` 立即向上传播（绝不吞取消）；若目录扫描因预算或其他原因未完整完成或处于多快照/`ArtifactTree`/`SingleClass`/单 `.class` 场景，保守传入 `None`（跳过导入缩写，绝不制造错误类型绑定）；
       - 调用 `report.apply_ergonomic_style(same_pkg.as_ref())`（若文本变长则补扣差值 `OutputBytes`）。
   - `jarde-cli`：`class-source` 与 `recover` 新增 `--style canonical|ergonomic`，**显式设置 `default_value = "canonical"`**（注意 `EmissionStyle::default()` 是 `Ergonomic`，CLI 必须显式指定 `canonical` 保持默认兼容）；当 CLI `class-source --style ergonomic` 运行时，向库传入 `RecoveryEvidenceRequest::essential()`（不附加 `SourceMap`）。
4. **两处精准发射缺陷修复与语义版本递增**：
   - **`else if` 闭合大括号缩进（`crates/jarde-java/src/emit/mod.rs:1044-1069`）**：`L1044` 保留 `pad`（`write_indent == false` 时为空串），`L1049` 与 `L1067` 改用 `let block_pad = indent_text(indent);`，恢复整层 `4 * indent` 缩进。同步更新 `tests/recover_loop_else_if_early_returns.rs:291-329` 中 8 处硬编码旧缩进常量。
   - **相邻同类型 `checkcast` 折叠（`crates/jarde-java/src/method_build/lower.rs:18503-18521`，`render_checkcast_value`）**：在调用 `reference_check_operand` 之后、构造外层 `ExprKind::Cast` 之前，若 `matches!(&value.kind, ExprKind::Cast { ty, source_type_name: None, .. } if ty == &target)`，直接返回 `value.derived_from(bci)`（合并外层 `checkcast` 的 BCI 锚点，与同函数 `bridge_owns` 风格一致；天然仅作用于引用/数组 `checkcast`，绝不触碰基本类型窄化强转，也不吞掉 `source_type_name: Some(_)` 泛型强转）。同步更新 `tests/recover_covariant_array_store_receiver.rs:222, 427` 的 `UB_JAVAC8_V8` 双重强转断言。
   - 递增 `RECOVERY_SEMANTICS`（`crates/jarde-java/src/artifact.rs:159`，`100 -> 101`）。

## Risks / Trade-offs

- **风险 1：`RECOVERY_SEMANTICS` 递增（`100 -> 101`）影响固定语义版本断言的测试**
  - 缓解：在实施时全局检索 `RECOVERY_SEMANTICS` 或硬编码 `100` 的测试并逐项核实同步（保留现有规则版本不变）。
- **风险 2：`class_source_with_style(Ergonomic)` 清理序列化派生偏移区间时遗漏某字段**
  - 缓解：在 `ClassSourceReport::apply_ergonomic_style` 中用显式穷尽匹配覆盖全部 5 个携带字节偏移区间的字段，并补充 JSON 断言单测确认 `Ergonomic` 模式下不存在指向错位字节的 `start..end` 偏移且 `class_map` 摘要与 `report.text` 匹配。
- **风险 3：`FocusSession` 扩展 `ClosureCoverage` 与 `HotRegion` 截断/缩容组合复杂度**
  - 缓解：在 `tests/focus_hot_regions.rs` 穷举覆盖：(a) 仅传 `[SameClassRefs, ExternalSymbols]`（不含 `OutgoingCalls`）；(b) `Method -> Class` 与 `Class -> Method` 双向隔离；(c) 核集扩张后全核覆盖失效重算；(d) 先全开后不含新策略的裁剪与 `coverage_bits`/`coverage_labels` 一致性；(e) 快照内数组 `[Lcom/app/Foo;` 与原始数组 `[B` 不误报为外部符号。
