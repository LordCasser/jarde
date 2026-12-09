## Why

在真实泛型库（如 Commons Lang 3.14.0 的 `DoubleRange`、`IntegerRange`、`LongRange`、`NumberRange` 与 `ArrayFill`）的批量验证中暴露出两类高影响的泛型声明/调用不自洽问题：
1. **参数化父类/同类构造调用退化及 `plain-jar` 头体分裂**：`declared_value_types` 跳过 `<init>`（且未处理 `Value::UninitializedThis`）、`overload_inventory` 对 `<init>` 错误遍历父类层次并拒收 `protected`/同包级构造器、`Builder::constructor_call` 与下游门面消费检查未接入声明类型，导致 `DoubleRange extends NumberRange<Double>` 写出非法强转 `super((Number) number1, (Number) number2, (Comparator) null)`；同时在无 JDK 类的 `--policy plain-jar` 下，`project_class_signature_source_header` 提前发布了 `extends NumberRange<Double>` 而 `<init>` 未纳入一致性回滚，导致类头与擦除 `super(...)` 自相矛盾无法编译。
2. **泛型静态数组方法被外部同名 `invokestatic` 误拒及 `throws` 泛型签名缺口**：`prove_declared_generic_components` 将类内全部 `fill` 重载调用的外部 `invokestatic java/util/Arrays.fill` 误与本类同名方法耦合，导致 `ArrayFill.<T> T[] fill(T[], T)` 退化为 `Object[]`（自身可编译但破坏调用方 `String[] filled = ArrayFill.fill(new String[2], "a")`）；同时 `declared_method_declaration` 尚未支持无 `^` 后缀的具象 `Exceptions` 及带 `Throwable` 子类型证明的 `throws TypeVariable`。

## What Changes

- **声明类型下的参数化 `super(...)`/`this(...)` 绑定、降低与一致性回滚**：在 `generic_types.rs` 中仅对 `Value::UninitializedThis` 接收者绑定 `invokespecial <init>`，对 `<init>` 禁用继承链重载收集并按 JLS §6.6 判定构造器可见性；在 `ast.rs`/`method_build/lower.rs`/`report.rs`/`src/facade.rs` 贯通声明类型构造调用的实参降低（保留必要 `null` 消歧强转与物理 `checkcast` 下转）；并在 `generic_source_proof.rs` 将 `super(...)` 纳入头体一致性门禁，确保在 `--policy plain-jar` 等缺失 JDK 头的场景下安全回滚父类泛型头，彻底消除 `extends Parent<Arg>` 与 `super((Erased) ...)` 矛盾。
- **外部 `invokestatic` 安全隔离与 `throws TypeVariable` 声明支持**：在 `prove_declared_generic_components` 中仅对数学上不可能解析回本类的外部 `invokestatic`（本类为 `ACC_FINAL | ACC_INTERFACE`、已解析至非本类目标、或外部 owner 属 `java/*` 且本类非 `java/*`）解除伪重载耦合；在 `declared_method_declaration` 中支持省略 `^` 后缀的具象异常列表及经词法作用域（静态方法排除类类型参数）与 `Throwable` 子类型证明的 `throws TypeVariable`。

## Non-Goals

- 不在无 JDK 类的 `--policy plain-jar` 中伪造 JDK 类型存根（完整声明类型投影以显式 JDK 域为前提，`plain-jar` 通过头体一致性回滚保证可编译）。
- 不在本变更中放开泛型构造器自身 `<U>` 类型参数、变参构造器 `T...`、通配符 `? extends`/`? super` 绑定或参数化外层 `Outer<T>.Inner`。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java8-recovery`: 补充参数化 `super(...)`/`this(...)` 实参类型代换与未证头体一致性回滚、外部 `invokestatic` 安全隔离与 `throws TypeVariable` 声明恢复的外部契约。

## Impact

涉及 `crates/jarde-java/src/{generic_types.rs, generic_source_proof.rs, ast.rs, report.rs}`、`crates/jarde-java/src/method_build/lower.rs`、`src/facade.rs` 及配套重编译执行与调用方兼容测试。不修改 `crates/jarde-java/src/declaration.rs`。
