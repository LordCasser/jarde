## Context

结合 `D1_RecordPattern21.jar` 真实字节码与 `javac --release 21` 探针审计，核实两大支柱的精确阻断点：
1. **支柱 1（静态嵌套 `record`）**：
   - `RecordPattern21$Pair` 已由 `MemberFold` 折叠并在 `source_tree.rs:1345-1356` 记为 `folded_into_owner`，但因 `record_unit.rs:726, 891-904` 拒收 `NestHost` 与 `InnerClasses` 自记录而输出非法 `public static final class Pair extends Record`；
   - `record_unit.rs:121, 653-657, 758-763, 1037` 缺失四级嵌套可见性格（`protected` 嵌套记录 `ClassFile = 0x0031`、`InnerClasses = 0x001c`、隐式 `<init> = 0x0004`；`private` 嵌套记录 `ClassFile = 0x0030`、`InnerClasses = 0x001a`、隐式 `<init> = 0x0002` 且允许全部 4 级显式/紧凑构造器）；
   - `ClassSourceAssemblyContext`（`class_unit/model.rs:33`）尚未解析 `NestHost`/`NestMembers`；
   - `facade.rs` 与 `emit/writer.rs` 存在 6 处折叠障碍：`project_class_source_member_fold:26693` 的文本基线比对、多兄弟静态折叠中 `child.diagnostics.is_empty()` 连坐、`FoldedMemberUnit`/`render_folded_member_unit` 缺 `record` 路径、`hidden_fields` 误标 `HiddenAssertSwitchField`、自定义/紧凑构造器未持久化，以及 0 组件记录滑入窄静态成员路径。
2. **支柱 2（Java 21 `SwitchBootstraps.typeSwitch` 记录模式表达式）**：
   - 真实 `D1::describe` 字节码将共享 `Pair` 提取公因子为外层 `typeSwitch` + 装箱 `Integer.valueOf` + **内层嵌套 `typeSwitch`**（BSM 实参为 `CONSTANT_Dynamic` -> `ConstantBootstraps.primitiveClass`，当前被 `typeswitch.rs:125-133` 拒绝）；
   - 无守卫单原始组件记录模式亦生成 `iconst_1; ifeq restart` 永真循环与临时槽跨类型复用；嵌套记录模式按**广度优先**（`Box.p() -> instanceof Pair -> Box.k() -> Pair.a() -> Pair.b()`）求值；无环引用组件记录模式因 `report.rs:15222` 仅在 `view.cyclic_blocks() != 0` 触发预区域入口而被 `region::recover` 破坏；
   - `lower.rs:97-105`（`type_switch_label`）为保护 `SingleClass` 测试无条件拒绝同族嵌套标签；`lower.rs:532` 与 `guarded.rs:710` 硬编码 `java/lang/Object` 选择器；`Builder.type_switch_binding` 仅支持单一绑定；`ast::ExprKind::TypeSwitch` 强制 `default: Box<Expr>`；`source_proof.rs:13023` 静态折叠锚点未检查 `MethodRef` 返回描述符。

## Goals / Non-Goals

**Goals:**
- 严守 `AGENTS.md` 模块边界：`jarde-java` 拥有嵌套记录证明、渲染与 `typeSwitch` 决策树证明，`src/facade.rs` 拥有 `HeaderDemandScope` 外部依赖编排并通过不可变 `RecoveryRequest`（`ArtifactConfiguration` v12）传参；
- 完整恢复静态嵌套 `record`（4 级可见性、0 组件、显式/紧凑构造器）与 Java 21 记录模式表达式（含 `D1` 提取公因子嵌套分支、广度优先嵌套解构、守卫、非 `Object` 密封穷尽与 `MatchException` 语义）。

**Non-Goals:**
- 不支持局部 `record`（`EnclosingMethod`）、深度 `>= 2` 嵌套记录、记录内嵌记录、重写访问器的自定义 `record` 或语句位置记录模式 `switch`；
- 不在 `jarde-java` 内引入快照/加载器依赖。

## Decisions

### 1. 静态嵌套 `record` 证明、4 级可见性格与 `MemberFold` 渲染（Tasks 1A–1C）
- **Task 1A（`record_unit.rs`、`class_unit/model.rs`）**：引入不可分裂枚举 `RecordNesting { TopLevel, StaticMember { outer_class, simple_name, nest_host, member_access_flags } }` 与 `RecordConstructorVisibility` 四级模型（补齐 `Private`）；按 `InnerClasses` 自记录派生嵌套记录隐式构造器可见性（校验 `ACC_STATIC | ACC_FINAL`、`this_class == outer + "$" + inner_name` 及 `ClassFile.access_flags` 一致性），显式拒绝 `EnclosingMethod` 与 `outer_class_index == 0`；在 `ClassSourceAssemblyContext` 从 `attribute_facts` 解析 `nest_host` 与 `nest_members`。
- **Task 1B（`class_unit/{mod.rs, model.rs}`、`emit/writer.rs`）**：在 `ClassRecoveryWorkspace` 与 `FoldedMemberUnit` 承载 `Option<FoldedRecordUnit>`（`ProvedRecord` + 可选自定义/紧凑规范构造器文本）；在 `render_folded_member_unit` 渲染嵌套 `record` 头（省略冗余 `static`、按 `fold_targets` 重写组件与 `implements` 类型、隐藏生成字段/访问器/`Object` 方法/默认构造器而不污染 `HiddenAssertSwitchField`、将自定义/紧凑构造器重命名为 `simple_name`）。
- **Task 1C（`src/facade.rs`、`src/class_source.rs`）**：在 `MemberFold` 编排中校验 `root` 与子类的双向一级 `InnerClasses` + `NestHost`/`NestMembers` 闭合，将全部嵌套 `record`（含 0 组件）统一路由至 `MemberFold`（单一所有者，避免进入窄静态成员分支），保持独立查询 `Outer$Pair` 在顶层继续拒绝且不因单个失败嵌套记录污染同级兄弟静态折叠。`src/source_tree.rs:1345-1356` 已自动为 `PreparedStatic` 记 `FoldedIntoOwner`。

### 2. Java 21 记录模式表达式语义输入、决策树证明与多绑定降低（Tasks 2A–2D）
- **Task 2A（`report.rs`、`artifact_inputs.rs`、`typeswitch.rs`、`ast.rs`、`emit/mod.rs`）**：在 `RecoveryRequest` 新增 `RecordPatternTargetInput` 与 `SealedSelectorInput` 并纳入 `ArtifactConfiguration` 摘要（升级 `jarde-recovery-inputs-v12`）；扩展 `verify_type_switch` 解码 `CpEntryKind::Class` 与 `ConstantBootstraps.primitiveClass` 的 `CpEntryKind::Dynamic`；在 `ast::TypeSwitchLabel` 新增递归 `Record` 模式并将 `ExprKind::TypeSwitch::default` 改为 `Option<Box<Expr>>`。
- **Task 2B（`crates/jarde-java/src/typeswitch/`）**：实现基于 CFG/SSA/帧与外部语义输入的记录模式决策树证明：
  - 单指令访问器 `try [call_bci, next_bci) -> catch(Throwable t) { throw new MatchException(t.toString(), t); }` 合成处理器归约（拒绝非访问器调用、额外副作用或自定义消息字面量）；
  - 统一支持无提取公因子线性臂（含 `iconst_1; ifeq` 永真循环与临时槽复用）、提取公因子嵌套 `typeSwitch`（含原始类型装箱/`primitiveClass`/拆箱与引用子类型分支）、广度优先嵌套记录解构（`instanceof` + 递归组件访问器）、`when` 守卫、非 `Object` 选择器与 `SealedSelectorInput` 门控的合成 `default -> throw new MatchException(null, null)` 省略；
  - 强制整方法基本块/边/指令/异常行/Phi 全量对账零遗漏。
- **Task 2C（`report.rs`、`region.rs`、`method_build/lower.rs`、`source_proof.rs`）**：
  - `report.rs:15222` 在 `profile == SourceTarget::JAVA_21 && (view.cyclic_blocks() != 0 || !code.exception_handlers.is_empty())` 时进入预区域 `guarded_type_switch_for_source`（覆盖无环引用记录模式）；
  - 将 `Builder.type_switch_binding` 升级为多绑定列表 `Vec<(u16, ValueId, String, Type)>` 并解除 `lower.rs:532` 的 `java.lang.Object` 硬编码；
  - `type_switch_label`（`lower.rs:97-105`）仅在 `!pool_spelled_members` 时放行同族嵌套标签（保持 `SingleClass` 既有拒绝测试绿灯），并在 `prove_static_fold_body_references`（`source_proof.rs:13023`）补充 `MethodRef` 返回描述符锚点以覆盖 `case Box(Pair p, int k)`。
- **Task 2D（`src/facade.rs`）**：在 `source_target >= JAVA_21` 且方法含 `SwitchBootstraps.typeSwitch` 时，通过 `ctx.dependency_scope`/`HeaderDemandScope` 有界解析引导类标签、递归嵌套记录组件类与非 `Object` 选择器类，提取已证 `Record` 组件清单与 `PermittedSubclasses` 装配进 `RecoveryRequest`。

## Risks / Trade-offs

- **重写访问器的运行时 `MatchException` 验证**：因既有 `record_unit.rs` 契约明确拒收含自定义访问器的 `record` 声明（`TOCK` 测试锁定），运行时 `MatchException` 传播测试须将抛异常的 `ThrowingPair` 作为外部预编译依赖放在 classpath 上，对调用方 `switch` 类做反编译、重编译并验证 `MatchException` 及其 `cause`。

## Migration Plan

按 8 个单关注点任务分支柱推进：支柱 1（`1A` → `1B` → `1C`）与支柱 2（`2A` → `2B` → `2C` → `2D` → `2E`），两支柱之间文件交集极小，完成后在 `D1_RecordPattern21` 及全套 JDK 17/21 探针上执行 `export_source_tree` → `javac --release 21` → `java -Xverify:all` 端到端验收。

## Open Questions

无。
