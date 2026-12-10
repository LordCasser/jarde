## Context

结合 `commons-lang3-3.14.0.jar` / `3.18.0.jar` 真实字节码与 `crates/jarde-java/src/`、`src/facade.rs` 全链路核对，确认以下精确根因与边界：
1. **`--policy plain-jar` 与 `ExplicitDomains` 边界**：在 `--policy plain-jar` 下，JDK 类（`java/lang/Object`、`java/lang/Double`、`java/lang/Number`、`java/util/Comparator`）在快照中返回 `DependencyResult::Missing`，导致 `declared_method_types` 跳过 `DoubleRange.<init>` 与 `ArrayFill.fill`；而 `project_class_signature_source_header` 仅凭 JAR 内的 `NumberRange.class` 已提前发布 `extends NumberRange<Double>`，且 `prove_declared_generic_components:6939` 忽略 `<init>` 未触发回滚。采用 **Option A**（保持 `DeclaredGenericTypes` 严格依赖真实 `RecoveryHeaders`，不伪造 JDK 存根）：在显式挂载 boot JDK 域下完整恢复参数化 `super(...)` 与 `ArrayFill.<T> T[] fill(T[], T)`，并在 `plain-jar` 无 JDK 域下由 `<init>` 头体一致性门禁回滚为可编译的原始 `extends NumberRange`。
2. **参数化 `super(...)` / `this(...)` 五处实际阻断点**：
   - `generic_types.rs:3873-3950`：`<init>` 接收者 `aload_0` 的 SSA 类型为 `Value::UninitializedThis`（非 `Value::Ref`），`values.get(&receiver)` 恒为 `None`，且绝不能误放 `new Foo(...)` 的 `Value::Uninitialized { bci }`；
   - `generic_types.rs:2687`：`overload_inventory` 调用 `walk_hierarchy` 导致 `NumberRange<Double>.<init>` 与 `Range<Double>.<init>` 重载冲突（违反 JLS §8.8 构造器不继承）；
   - `generic_types.rs:2721-2739, 2963`：拒收 `protected` 与同包级构造器（如 `commons-lang3` 的 `Range.<init>` 为包级可见）；
   - `lower.rs:19384`、`ast.rs`、`report.rs:4324, 4618`、`facade.rs:17273`：四处下游路径未消费 `<init>` 的 `unique_calls` 绑定，且 `DoubleRange` 在 `header_candidate.is_none()` 时直接跳过 `<init>` 重放；
   - 父类 `<init>` 泛型 `Signature` 已由 `ReferenceClassHeader::with_generic_signatures` 与 `declared_member_types` 解析代换，原始父类擦除（JLS §4.8）及 `<U>`/变参/通配符/参数化外层拒绝均已就位并须完整保留。
3. **外部 `invokestatic` 与 `throws TypeVariable`**：
   - 私有构造非 `final` 类可被自身嵌套类继承（不可作排除条件），`javax/*` 与 `jdk/*` 在 Java 8 下非 boot 独占且若本类在 `java/*` 则 `java/*` 也可为子类；真正安全的排除条件仅限：已解析非本类目标、`ACC_FINAL | ACC_INTERFACE`、或 `invoke.owner.starts_with(b"java/") && !class_internal.starts_with(b"java/")`（同时自动消除 `ArrayFill` 7 个原生重载调用 `Arrays.fill` 对泛型重载的兄弟耦合）；
   - `generic_types.rs:1321-1341`（无需修改 `declaration.rs`）：当 `signature.throws.is_empty()` 时应保留 `physical_throws`（JVMS §4.7.9.1 省略 `^`），当存在 `SignatureType::TypeVariable` 时须校验词法作用域（静态方法排除类类型参数）、`admissible_tree`、擦除与 `physical_throws[i]` 相等，并额外验证该类型变量已证为 `java/lang/Throwable` 子类型（防止伪造 `<T extends Object> void f() throws T`）。

## Goals / Non-Goals

**Goals:**
- 在具备所需父类与标准库头信息时完整恢复参数化 `super(...)`/`this(...)` 调用与 `ArrayFill.<T> T[] fill(T[], T)` 及 `throws TypeVariable`，在缺失 JDK 头的 `plain-jar` 模式下通过 `<init>` 头体一致性回滚保证产物无条件可编译；
- 全程零伪造 JDK 存根、零启发式跳过子类继承检查。

**Non-Goals:**
- 不改动 `crates/jarde-java/src/declaration.rs`；
- 不放开泛型构造器 `<U>`、变参构造器 `T...`、通配符 `? extends`/`? super` 或参数化外层 `Outer<T>.Inner` 绑定；
- 不将独立构造器自身泛型头改写混入 `super(...)`/`this(...)` 主体降低任务。

## Decisions

### 1. 外部 `invokestatic` 安全隔离（Task T1）
- 在 `crates/jarde-java/src/generic_source_proof.rs:7083`（`invoke.owner != class_internal`）中，当且仅当满足下列之一时跳过伪同名重载耦合：
  - `binding.is_some_and(|(_, _, target)| target.definition != method.identity.owner)`（既有物理解析证明）；或
  - `invoke.opcode == 0xb8` 且（`class.access_flags & (ACC_FINAL | ACC_INTERFACE) != 0` 或 `invoke.owner.starts_with(b"java/") && !class_internal.starts_with(b"java/")`）。
- 严格保留 `invoke.owner == class_internal`、非 `invokestatic` 调用、`javax/*`/`jdk/*` 以及非 `final` 私有构造类的保守检查。

### 2. `throws TypeVariable` 与省略 `^` 后缀支持（Task T2）
- 在 `crates/jarde-java/src/generic_types.rs:1321-1341`：
  - `signature.throws.is_empty()` 时返回 `physical_throws.to_vec()`；
  - 非空时要求长度匹配，并对 `SignatureType::TypeVariable(var_name)` 依次证明：① 词法作用域解析（方法参数遮蔽类参数，且 `ACC_STATIC` 排除类类型参数）；② `admissible_tree` 通过；③ 擦除描述符拼写等于 `physical_throws[i]`；④ 经 `types.bounds`/`types.relations` 证明该类型变量可赋值至 `java/lang/Throwable`。

### 3. `<init>` 声明类型绑定与 JLS §8.8 / §6.6 重载规划（Task T3）
- 在 `crates/jarde-java/src/generic_types.rs:3873-4032`：仅当 `InvokeKind::Special && target.raw_name().0 == b"<init>"`、栈底接收者 SSA 类型为 `Value::UninitializedThis` 且 `types.receiver == Some(this_node)` 时，直接使用 `BTreeSet::from([this_node])` 作为接收者应用（绝不读 `values.get(&val)`，绝不放行 `Value::Uninitialized { bci }`）。
- `overload_inventory`（`generic_types.rs:2687`）对 `name.0 == b"<init>"` 仅检查 `vec![lookup_application]`（不调 `walk_hierarchy`），并按 JLS §6.6 判定构造器可访问性（`this`：全部同类非桥非合成 `<init>`；`super`：`public`/`protected` 以及同 loader 同包的包级构造器；跳过不可访问竞争者，若 `actual` 本身不可访问则拒收 `Found(None)`）；`plan_declared_call_binding:2963` 允许全部已筛可访问构造器参与强转适配。

### 4. `Builder::constructor_call` 声明实参降低与 AST 消费标记（Task T4）
- 在 `crates/jarde-java/src/ast.rs` 为 `Stmt` 增加 `declared_call: bool`（与 `declared_field` 对称）；
- 在 `crates/jarde-java/src/method_build/lower.rs:19384-19422` 新增 `declared_constructor_call` 路径，复刻 `declared_call_expr` 的证明纪律（对 `erased` 与 `parameter` 同时校验 `original_reference_type` 以保留物理 `checkcast` 下转，按 `declared_argument_source` 降低实参，按 `planned.cast_to_formal` 决定裸 `null` 或 `declared_formal_cast`），消费成功后置 `stmt.declared_call = true`；
- 在 `crates/jarde-java/src/report.rs:4324, 4618` 将 `StmtKind::ConstructorCall`（`statement.declared_call`）纳入 `class_source_declared_call_consumed` 与 `class_source_declared_header_consumers` 校验。

### 5. 门面 `<init>` 重放与 `plain-jar` 头体一致性回滚（Task T5）
- 在 `crates/jarde-java/src/generic_source_proof.rs:6939-6940` 追踪非平凡 `super(...)`（`invoke.opcode == 0xb7 && invoke.name == b"<init>" && invoke.owner != class_internal` 且带参数或父类 `<init>` 含泛型 `Signature`），未证时在 `PublishedWithGenericParents` 下触发 `erase_published_parents_on_header_refusal`；
- 在 `src/facade.rs:17273` 允许 `header_candidate.is_some() || raw_parent_fallback.is_some()` 时重放 `<init>` 声明体（保持 `17294` 对构造器自身泛型 `Signature` 头改写的既有隔离）。

## Risks / Trade-offs

- **`plain-jar` 模式下 `DoubleRange` 回滚为原始父类**：在未挂载 JDK 类时，`DoubleRange` 会安全回滚为 `extends NumberRange` + `super((Number) ...)`（单文件 100% 通过 `javac` 编译）；挂载 boot JDK 域后恢复完整 `extends NumberRange<Double>` + `super(number1, number2, null)`。

## Migration Plan

按 5 个单关注点任务落地（T1 ∥ T2 独立并行 → T3 → T4 → T5），最终在 `commons-lang3-3.14.0.jar` 的 `DoubleRange`/`IntegerRange`/`LongRange`/`ArrayFill`（双模式：`ExplicitDomains` + `--policy plain-jar`）上完成 `javac --release 8` 重编与 `-Xverify:all` 执行验收。

## Open Questions

无。
