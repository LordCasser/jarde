## 1. 静态嵌套 Java 17 `record` 证明、4 级可见性与 `MemberFold` 内联折叠（Tasks 1A–1C）

- [x] 1.1 在 `crates/jarde-java/src/class_unit/channels/record_unit.rs` 与 `model.rs` 引入 `RecordNesting` 枚举与四级 `RecordConstructorVisibility`（补齐 `Private`），依据 `InnerClasses` 自记录推导嵌套 `record` 隐式构造器可见性并显式拒绝 `EnclosingMethod` / `outer_class_index == 0` / 标志冲突，并在 `ClassSourceAssemblyContext` 解析 `NestHost`/`NestMembers`。验证：`java17_records` 既有测试全绿，新增四级可见性、显式/紧凑构造器、局部记录与标志冲突单测。
- [x] 1.2 在 `crates/jarde-java/src/class_unit/{mod.rs, model.rs}` 与 `emit/writer.rs` 经 `ClassRecoveryWorkspace`/`FoldedMemberUnit` 承载 `Option<FoldedRecordUnit>`，在 `render_folded_member_unit` 渲染嵌套 `record` 头（省略冗余 `static`、`fold_targets` 重写组件与 `implements`、不污染 `HiddenAssertSwitchField`、重命名显式/紧凑构造器）。验证：`writer.rs` 单测覆盖四级可见性、0 组件、`implements` 与自定义构造器渲染及源码映射。
- [x] 1.3 在 `src/facade.rs` 与 `src/class_source.rs` 校验 `root` 与嵌套 `record` 的一级双向 `InnerClasses` + `NestHost`/`NestMembers` 闭合，将全部嵌套 `record`（含 0 组件）统一路由至 `MemberFold` 而不连坐同级兄弟折叠，且保持独立查询 `Outer$Pair` 不按顶层记录投影。验证：`tests/p2_modern_java17_21.rs` 经 `export_source_tree` + `javac --release 17/21` + `java -Xverify:all` 验证单/多兄弟嵌套记录、四级可见性与显式 `public`/紧凑构造器、`sealed interface` 嵌套记录，以及 `NestHost`/`NestMembers` 破损与局部记录反例。

## 2. Java 21 `SwitchBootstraps.typeSwitch` 记录模式表达式恢复（Tasks 2A–2D）

- [x] 2.1 在 `crates/jarde-java/src/{report.rs, artifact_inputs.rs, typeswitch.rs, ast.rs, emit/mod.rs, field.rs, asserts.rs, source_proof.rs}` 新增 `RecordPatternTargetInput`/`SealedSelectorInput`（升级 `jarde-recovery-inputs-v12`）、解码 `ConstantBootstraps.primitiveClass` `CONSTANT_Dynamic`、新增递归 `TypeSwitchLabel::Record` 并使 `ExprKind::TypeSwitch::default` 可选。验证：`typeswitch.rs` 8 种原始类型动态引导常量与非法 condy 拒绝单测，以及 `emit/mod.rs` 嵌套记录模式与可选 `default` 格式单测。
- [x] 2.2 在 `crates/jarde-java/src/typeswitch/` 实现记录模式决策树与合成 `MatchException` 证明（单指令访问器处理器归约、线性与提取公因子嵌套 `typeSwitch`、`iconst_1; ifeq` 永真循环、广度优先嵌套解构、`when` 守卫、非 `Object` 选择器与 `SealedSelectorInput` 门控 `MatchException(null, null)` 省略，强制全方法块/边/异常行对账）。验证：基于真实 `javac --release 21` 字节码覆盖 `D1::describe`、单记录、无环引用记录、嵌套记录、密封穷尽、混合臂与 5 类反例及预算中断单测。
- [x] 2.3 在 `crates/jarde-java/src/{report.rs, region.rs, method_build/lower.rs, source_proof.rs}` 放开 `JAVA_21` 含异常表预区域入口、将 `Builder.type_switch_binding` 升级为多绑定环境并解除 `java.lang.Object` 选择器硬编码、仅在 `!pool_spelled_members` 放行同族嵌套标签并在 `prove_static_fold_body_references` 补齐 `MethodRef` 返回描述符锚点。验证：`tests/java21_single_type_switch_source.rs`（含 `SingleClass` 拒绝回归）与 `method_build` 单测全绿。
- [x] 2.4 在 `src/facade.rs` 为 `source_target >= JAVA_21` 且含 `typeSwitch` 的方法通过 `ctx.dependency_scope`/`HeaderDemandScope` 有界解析引导类、递归嵌套记录组件与非 `Object` 密封选择器并装配进 `RecoveryRequest`。验证：公开 `Engine::class_source` 与 `export_source_tree` 在 `D1`（`RecordPattern21`）上经 `javac --release 21` 重编译并 `java -Xverify:all` 运行输出完全一致。

## 3. 里程碑端到端、变形与反例验收（Task 2E）

- [x] 3.1 在 `tests/p2_modern_java17_21.rs` 补齐 `D1`、无环引用记录、嵌套 `Box(Pair(x, s), k)`、密封接口穷尽、`case null`、外置抛异常访问器 `MatchException` 传播及变形/反例端到端测试；运行 `cargo fmt --all -- --check`、CI `clippy -D warnings`、`java17_records`/`java17_record_source`/`java21_single_type_switch_source`/`p2_modern_java17_21`/`jvb_source_tree_delivery` 与 `openspec validate --all --strict --no-interactive`。
