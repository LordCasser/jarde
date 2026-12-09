## ADDED Requirements

### Requirement: Parameterized super and this constructor calls type arguments against substituted formals

当已证参数化子类或泛型类在构造器中调用 `super(...)` 或 `this(...)` 且目标构造器签名可按替换后形参唯一证明时，恢复流程 SHALL 按替换后形参类型降低实参，消除破坏编译的擦除父类强转，同时保留必要的多态 `null` 消歧强转与物理下转；若因缺失基类/JDK 依赖而无法证明 `super(...)` 兼容，MUST 回滚已发布的参数化父类头以维持类头与构造调用一致可编译。

#### Scenario: Parameterized subclass super constructor compiles without erased superclass cast

- **WHEN** `final` 子类继承参数化父类（如 `extends NumberRange<Double>`）且在具备所需父类与标准库头信息时调用 `super(a, b, null)`
- **THEN** 恢复产物 SHALL 生成合法的 `super(a, b, null)` 而不插入非法 `(Number)` 强转，经重编译执行后与原始类一致

#### Scenario: Unproved super constructor rolls back published parameterized superclass header

- **WHEN** 在缺失标准库头的独立归档模式下无法证明参数化父类的 `super(...)` 实参兼容性
- **THEN** 恢复流程 MUST 回滚父类泛型实参为原始父类声明，不得同时输出参数化父类头与擦除强转 `super(...)`

#### Scenario: Overloaded constructor null disambiguation and raw superclass casts stay preserved

- **WHEN** 父类或同类存在接收不同引用类型的重载构造器并以 `null` 调用，或子类以原始类型继承泛型父类
- **THEN** 恢复产物 SHALL 保留精确的消歧强转（如 `(Comparator<Double>) null`）或原始擦除语义，重编译不得产生重载歧义

### Requirement: External static calls do not spuriously reject same-named generic array method declarations

当类内静态泛型数组方法（如 `<T> T[] fill(T[], T)`）的字节码调用其他类的同名 `invokestatic`，且通过 `final`/接口类语义、物理定义解析或非本类 `java/*` 命名空间证明该调用不可能解析回本类时，恢复流程 SHALL 解除伪重载耦合并恢复完整泛型方法声明；同时 SHALL 支持具象异常与经 `Throwable` 子类型证明的 `throws` 类型变量，拒绝非 `final` 类未解析外部子类调用或伪造非 `Throwable` 异常变量。

#### Scenario: Generic array static helper calling Arrays.fill preserves caller compatibility

- **WHEN** `final` 工具类声明 `public static <T> T[] fill(T[] a, T val)` 且内部调用 `java.util.Arrays.fill` 并与原生类型 `fill` 重载共存
- **THEN** 恢复产物 SHALL 还原 `<T> T[] fill(T[], T)`，且独立调用方 `String[] s = Fill.fill(new String[2], "a")` 针对重编译类库能够通过 `javac` 编译并运行一致

#### Scenario: Non-final class unresolved external static call and forged non-Throwable throws are refused

- **WHEN** 非 `final` 非接口类内存在指向未解析外部非 `java/*` 类的同名 `invokestatic`，或字节码声明 `throws T` 但类型变量 `T` 未证明为 `Throwable` 子类型
- **THEN** 恢复流程 MUST 保持保守拒绝，不得跳过潜在子类静态解析或生成非法 `throws` 声明
