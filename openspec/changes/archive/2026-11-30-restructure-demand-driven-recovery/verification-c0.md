# C.0 与 S5-6.3–6.5 类级通道阶段验收摘要

> 本摘要收敛当前有效实现边界、已核对证据与未闭环缺口。语义版本：`RECOVERY_SEMANTICS = 83`（见 `crates/jarde-java/src/artifact.rs`）。

## 1. 已交付边界

### 1.1 类型拼写与请求内工作台（`crates/jarde-java/src/class_unit/`）
- 普通字段、返回值和形参共用 `AnnotatedType`，保留 JLS §9.7.4 无包名单段引用类型的 `TYPE_USE` 拒绝边界，移除 `place_field_annotations` 字符串替换。
- `ClassRecoveryWorkspace` 承接请求内暂存：整数常量命名候选、枚举普通常量组、泛型返回候选、泛型类头擦除作用域与类型参数、同类泛型方法体证明及 `GenericSignatureDisposition`（`Physical` / `Refused` / `Projected`），均按完整物理方法身份与表行索引归属并在投影后释放。
- 枚举构造器 `Signature` 源参数形状与擦除拒绝证据内收于 `jarde-java` 请求内部，不再挂在公开 `ClassSourceMethod` 上。

### 1.2 结构化根类/嵌套类写出与 `ClassSourceMap`（`crates/jarde-java/src/emit/writer.rs`、`class_source_plan.rs`）
- `ClassModificationPlan` 移除旧 `Placement::Assembly`、`Placement::Splices` 与 `paired_spans_for_assembly`，统一为结构化单元写出与局部替换（`LocalReplacement` / `LocalReplacements` / `WriterReplacements` / `OverrideAnnotations`）。
- 窄成员族、折叠子声明、嵌套枚举、声明对与嵌套注解转为结构化单元交给 `write_root_class` / `write_nested_annotation` 渲染；`write_root_class` 成功时返回 `WrittenRoot`（正文、嵌套组区间与绑定该正文 BLAKE3 的 `ClassSourceMap`），失败不发布半份映射。
- `ClassSourceReport.class_map` 携带当前正文的活派生区间（含 `MethodBodyOrigin`）与 BLAKE3 摘要（不进入 JSON）；开关 `SourceMap` 不改变正文字节。
- `emit/writer.rs` 已收窄 7 个仅内部使用的写出函数，移除 `RootNestedDeclarations::FoldedSiblings => unreachable!()` 不可达分支，合并重复的访问标志常量与参数列表扫描器，并将 13/15 参原始元组签名收口为 `&NarrowMemberUnit` / `&FoldedMemberUnit`。

### 1.3 `synthetic_hide` 通道（`6.3` 已验收，`class_unit/channels/synthetic_hide.rs`、`port.rs`、`src/fact_port.rs`）
- `RecoveryFactPort` 新增 `demand_member_use_scan`（`FactPortImpl` 复用 `completed_ir` 缓存并同步记录预算/取消停止），`synthetic_hide.rs` 统一拥有 `environment_is_closed_jar`（单快照/单 domain/无 provider/无 parent loader/无运行期不确定性/禁多版本/完整 JAR 范围）、`collect_member_use_scans<P: RecoveryFactPort>` 与 `collect_referenced_class_names`（覆盖常量池 `Class`/`NameAndType`/`MethodType` 及声明字段/方法描述符，堵住仅在字段/方法描述符中引用缺失第三方类如 `javax/servlet/Filter` 时的漏检）。
- `SameClassMemberRef` 引入 `MemberRefSource`（`LdcMethodHandle` / `BootstrapMethod`）：即使同扫描采集了 `BootstrapMethods`，`ldc MethodHandle` 仍一律阻断 lambda/数组 helper 隐藏；`BootstrapMethod` 与跨类闭合 JAR `MentionsSymbol` 阻断协变/访问 `bridge` 隐藏。
- 源码省略 synthetic 成员后，`Engine::query` 的 `MentionsSymbol` 仍保留原物理成员与引用边；A5.2 门禁见 `tests/s53_synthetic_hide_closure.rs`（6/6）。

### 1.4 `nested_family` 通道（`6.4` 已验收，`class_unit/channels/nested_family.rs`、`class_unit/model.rs`）
- `ClassSourceAssemblyContext`、`ResolvedEnclosingMethod`、`read_class_source_assembly_context`、`MemberCallProof`、`OuterSuperBridgeProof`、`OuterSuperCallProof` 与 `OuterSuperBridgeClosureProof` 迁入 `jarde-java::class_unit::model`（根包 `class_source` 零漂移重导出）。
- `src/member_inner.rs` 全部生产代码迁入 `crates/jarde-java/src/class_unit/channels/nested_family.rs` 并删除 `src/member_inner.rs`（集成验证迁至 `tests/nested_family_proofs.rs` 12/12）；清除生产代码中的字面 `caller.name == b"make"` 与 `b"V"`/`b"T"` 类型参数硬编码，改为结构化实例方法与声明类型参数匹配。
- 修复 `project_class_source_anonymous_super` 误拒 JLS 8 §15.9.5 匿名子类 `ACC_FINAL`（`0x0010`）标志的缺陷，打通真实 JDK 8（`Corretto 8`）匿名超类恢复；多创建点原子回滚、双括号预算防悬空、改名变形与双编译器（`Corretto 8` + `JDK 23 --release 8`）重编运行一致性由 `tests/s54_nested_family_closure.rs`（4/4）验证。

### 1.5 `enum_unit` 与 `initializers` 通道（`6.5` 已验收，`class_unit/channels/{enum_unit,initializers}.rs`）
- `src/enum_constants.rs` 全部生产代码迁入 `crates/jarde-java/src/class_unit/channels/enum_unit.rs`（以泛型 `<M>` 与 `EnumFieldView`/`EnumMethodView` 解耦根包类型）并删除 `src/enum_constants.rs`（原有 65 项观察单测迁入 `src/enum_constants_tests.rs` 全部通过）。
- 新增 `crates/jarde-java/src/class_unit/channels/initializers.rs` 承接静态/实例字段初始化证明、暂存与 `initializer_field_order_from_proof`。
- 补齐 `prove_ordinary_enum_group` 与 `prove_initializer_prefix` 对真实 JDK 8 `<clinit>` 内联 `$VALUES` 数组构造（无 JDK 15+ `$values()` 辅助方法）的结构化证明；JLS §12.4.2 / §12.5 跨外部调用、可抛错操作、后声明字段前向读取、`this`/`super` 构造委托链及双编译器（`Corretto 8` + `JDK 23 --release 8`）重编运行一致性由 `tests/s55_enum_and_initializer_barriers.rs`（4/4）验证。

### 1.6 冲突与停止边界（`src/facade.rs`、`tests/`）
- `project_class_source_integer_constant_names`、`project_direct_override_annotations`、`project_class_source_double_brace` 与 `rerun_pool_spelled_structural_reads` 统一经 `record_post_commit_conflict` 处理 `commit_post` 冲突：发出 `class_projection_conflict` 警告诊断，并在保留独立前置提交且原报告为 `Complete` 时标为 `Partial { Unsupported { code: "independent_commit_kept" } }`。
- `src/facade.rs` 四处按方法重放整类源码的 O(N × class_size) 循环改为单遍 `replayed_method_declaration_ranges`；`projected_body_span` 与 `source_range_for_method_projection` 收回为 `pub(crate)`。
- 27 个单波碎片集成测试整合为 3 个可移植套件（`tests/class_source_stop_boundaries.rs`、`tests/class_source_map_contracts.rs`、`tests/class_source_projection_boundaries.rs`），共用 `tests/common/mod.rs`，清除非 ignored 测试中的本机 macOS 路径硬编码。

## 2. 尚未闭环的剩余缺口（`6.6–6.9` 前置）

以下结构缺口尚未完成，`6.6–6.9` 不得提前勾选验收：
1. **单遍预算与结构化成员 AST（`6.6–6.7`）**：`emit/writer.rs` 仍未实现写出器内部单遍 `OutputBytes` 计费；`paired_writer_placement`、`replayed_method_declaration_ranges` 与构造器文本切片仍保留后处理替换路径，需在后续切片中以结构化成员 AST 替代并完成 `6.6` 事务前缀与 `6.7` 单遍 `Emitter` 门禁。
2. **跨包边界收口（`E7` / `6.9`）**：`jarde-java` 仍保留多个 `#[doc(hidden)] pub mod` 与隐藏 `pub` 导出，需在 `6.9` 收窄为 `pub(crate)` 并补齐 `tests/p2_contracts.rs` 静态守卫。
3. **S5 总门未执行（`6.8–6.9`）**：`fuzz/` 类级投影变异门、S5 两问题族组合矩阵、独立 holdout、固定真实包 `bcprov` 10 轮 `--release` 资源门待 `6.6–6.7` 闭合后统一落盘 `verification-s5.md`。
4. **独立历史事实核对与窄形态债务登记**：`javac8` 匿名超类 `anonymous_super_child_shape_unproved` 冻结集合实际为 6 组输入（其 `ACC_FINAL` 根因已在 `6.4` 修复）；另记录两处既有窄形态边界待后续独立评估：`prove_terminal_constructor_body`（10 指令枚举委托构造器）与 `qualify_nested_annotation_element`（`()F` 默认元素）。

## 3. 2026-11-30 回归与双编译器验证记录

在本地 OpenJDK 23.0.1（`javac --release 8`）与 Corretto 1.8.0_432、`CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 --offline -- --test-threads=1`、`RECOVERY_SEMANTICS = 83` 条件下实跑通过：
- **格式与静态门禁**：`cargo fmt --all -- --check` 通过；全仓 `cargo clippy --workspace --all-targets --all-features --locked --offline`（采用 `.github/workflows/ci.yml` 全部 29 项既有 `-A` 列表与 `-D warnings`）零警告通过；`git diff --check` 通过。
- **库单元测试**：`jarde-java --lib`（757 passed, 0 failed, 2 ignored）、`jarde-jvm --lib`（278 passed, 0 failed）、`jarde --lib`（297/297 passed, 0 failed，含 `enum_constants_tests` 65/65 与 `fact_port` 3/3）。
- **重点集成与双编译器门禁**：
  - 新增 `6.3–6.5` A5.2 门禁套件：`s53_synthetic_hide_closure`（6/6）、`s54_nested_family_closure`（4/4，双编译器）、`s55_enum_and_initializer_barriers`（4/4，双编译器）、`nested_family_proofs`（12/12）；
  - 既有门禁复核：`class_source`（114/114 active + 1 ignored）、`s51_class_modification_plan`（4/4）、`s52_generic_declaration_closure`（3/3）、`s53_recovery_fact_entry_parity`（4/4）、`class_source_stop_boundaries`（6/6）、`class_source_map_contracts`（7/7）、`class_source_projection_boundaries`（6/6）、`anonymous_parameterized_root`（4/4）、`anonymous_supertype_return`（6/6）、`ctor_reorder_dispatch_guard`（2/2）、`fixture_behavior_guards`（8/8 active + 6 ignored）、`class_static_initializer_projection`（6/6）、`interface_initializer_projection`（7/7）、`generic_constructor_projection`（4/4）、`s1_lambda_handle_names`（16/16）、`s1_array_helper_raw`（4/4）、`member_family_identity`（20/20）、`member_class_static_folding`（9/9）、`inner_class_static_mixed_folding`（10/10）、`p2_contracts`（32/32）、`member_fold_two_compilers -- --ignored`（1/1，Corretto 8 + JDK 23）。
- **编译残留清理**：已执行 `cargo clean --offline` 清除 `target/`。
