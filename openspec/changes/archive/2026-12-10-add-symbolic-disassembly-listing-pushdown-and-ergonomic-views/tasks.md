## 1. 符号化字节码反汇编（P0-3）

- [x] 1.1 在 `crates/jarde-reader/src/classfile.rs` 添加单一真相的 `opcode_mnemonic` 与 `newarray_type_name` 表，以及无损（`JvmBytes`）模型 `SymbolicCpRef`、`SymbolicCpTarget`（`MethodHandle` 严格 1 跳非递归）、`SymbolicOperand`（按 `effective_opcode` 确定性优先级与 JVMS §4.7.13 `store` 下一指令 LVT 区间规则）、`SymbolicInstruction`（支持 `wide`）、`SymbolicExceptionHandler`、`SymbolicLocalVariable`、`MethodDisassembly` 与受预算计费的 `disassemble_method_bytecode` / 内部共享 `disassemble_decoded_method`（单次 `Class::new`、不经 `class_facts` 过度扣全类 `AttributeBytes`、支持 `already_charged_class_bytes` 防双扣）。
- [x] 1.2 在 `crates/jarde-reader/src/inspect.rs` 增加 `EngineDisassemblyReport` 与采用 `Intermediate` 字节读取的 `disassemble_method`（绝不对未返回原始类字节双扣 `OutputBytes`）；在 `src/facade.rs` 与 `src/lib.rs` 暴露 `Engine::disassemble_target_method` 与 `Engine::disassemble_method`（复用 `bind_class` + `resolve_body_name` + `MethodBodies(1)`，类/重载歧义返回 `Ambiguous`、成员表截断返回 `Incomplete`）；在 `crates/jarde-cli/src/task.rs` 新增 `disassemble` 子命令（`--class` 复用 `class_argument`，歧义走 `Answer::outcome`）；补充单测与端到端测试（覆盖普通/switch/wide/lvt/异常表/自指 `MethodHandle`/非法 MUTF-8/`abstract`/`native`/未知 opcode/预算停止前缀与 CLI 文本/JSON）。

## 2. 类列举过滤与分页下推（P1-2A）

- [x] 2.1 抽取共享路径逻辑名解析 helper，在 `src/facade.rs` 与 `src/lib.rs` 新增 `ClassFilterBasis`、`ClassListingFilter`（多条件 AND、安全字节比较、`module-info`/`package-info` 兼容）、`ClassListingPage`（拒绝 `limit == Some(0)`）、`PagedClassCandidateListing`、`PagedClassDeclarationListing` 以及 `Engine::list_class_candidates_filtered`（仅列 `.class` 候选，拒绝 `DeclaredName` 与 `StandaloneClass` 非空路径过滤）与 `Engine::list_class_declarations_filtered`（`CandidatePath` 模式在读类头前剪枝、`DeclaredName` 模式按需止步、页内失败/预算中断仅记录当前窗口 `unconfirmed`、正常分页止步诚实标注 `Partial` 覆盖与 `matched_candidates = None`）。
- [x] 2.2 在 `crates/jarde-cli/src/task.rs` 为 `list-classes` 增加 `--prefix`、`--package`、`--contains`、`--match-basis`、`--offset`、`--limit` 参数（无参数时走原路径保兼容），并补充端到端测试验证大 JAR 前缀分页仅计费窗口内 `class_headers`、连续翻页拼接与全量过滤一致、多 origin 重复定义不合并、`StandaloneClass` 与页内中断行为。

## 3. `FocusStrategy` 扩展同类边与外部符号摘要（P1-2B）

- [x] 3.1 在 `src/focus/mod.rs`、`src/focus/hot_region.rs`、`src/focus/session.rs` 新增 `FocusStrategy::{SameClassRefs, ExternalSymbols}`、`FocusExternalSymbol`、`FocusClosure.external_symbols`、`RegionCoverage::{SAME_CLASS_REFS, EXTERNAL_SYMBOLS}` 与 `ClosureCoverage.{same_class_refs, external_symbols}`；在 `satisfies_window` 与 `observe_closure` 实现全核覆盖合并语义与 `is_member_scoped_seed` 双向隔离；将每出队节点的 `OutgoingCalls`/`SameClassRefs`/`ExternalSymbols` 合并为单次扫描（方法窗口一次解码、类级一次 CP 遍历），对数组描述符剥离元素类后判定外部性，并在温命中裁剪时同步清理 `coverage_bits`/`coverage_labels`。
- [x] 3.2 在 `crates/jarde-cli/src/task.rs` 为 `focus` 增加 `--include-same-class` 与 `--include-external` 开关，并在 `tests/focus_hot_regions.rs` 补充独立策略、自包含方法、`Method <-> Class` 双向隔离、核集扩张重算、温命中裁剪自洽及数组描述符外部性测试。

## 4. `jarde-java` 单责 `Ergonomic` 视图与两处发射修复（P2-1）

- [x] 4.1 在 `crates/jarde-java/src/emit/ergonomic.rs` 拆分 `omit_trailing_void_returns_inner(tokens, bare_method_root)` 并新增 `format_ergonomic_source_with_import_scope` 与 `format_ergonomic_method`；在 `crates/jarde-java/src/class_unit/source_model.rs` 与 `report.rs` 新增 `ClassSourceReport::apply_ergonomic_style`（同步重绑 `class_map` 并清理序列化派生字节偏移区间）与 `RecoveryReport::apply_ergonomic_method_style`（同步刷新 `artifact.binding`）；在 `src/facade.rs` 与 `crates/jarde-cli/src/task.rs` 新增 `Engine::class_source_with_style`、`Engine::recover_method_with_style`、`Engine::recover_target_with_style` 与 CLI `--style`（显式 `default_value = "canonical"`；拒绝 `Ergonomic` + `SourceMap`/`expected_artifact` 冲突；单类同包集合仅在单快照 `SnapshotAll` 非 `SingleClass` 完整扫描时启用并复用 `ClassRef::Name` 扫描且传播 `Cancelled`）。
- [x] 4.2 修复 `crates/jarde-java/src/emit/mod.rs`（`L1049, L1067` 改用 `indent_text(indent)` 恢复整层 `4 * indent` 缩进）与 `crates/jarde-java/src/method_build/lower.rs`（`render_checkcast_value` 折叠相邻同类型 `source_type_name: None` `checkcast` 并保留 `derived_from(bci)`）；递增 `RECOVERY_SEMANTICS`（`crates/jarde-java/src/artifact.rs` `100 -> 101`）；更新 `tests/recover_covariant_array_store_receiver.rs:222,427`、`tests/recover_loop_else_if_early_returns.rs:291-329`（8 处常量）及新增重编译等价、裸方法 `Ergonomic`、单类同包/无同包 `Ergonomic` 与 JSON 偏移一致性测试。

## 5. 全量验证与真实 JAR 实测

- [x] 5.1 在真实 JAR（`commons-codec-1.15` `BinaryCodec.fromAscii` 反汇编与 `BinaryCodec.decode` 单层 `(byte[])` 及对齐 `else if`、`Hex.decodeHex([C[BI)I` 反汇编、`gson` `JsonParser.parseReader` 反汇编、`commons-lang3` 前缀分页列举与 `focus --include-same-class --include-external`）上端到端实测验证，运行 `cargo fmt --all -- --check`、`cargo clippy --offline --workspace --all-targets --all-features --locked -- -D warnings`、`openspec validate --all --strict --no-interactive` 与全工作区定向/全量测试。
