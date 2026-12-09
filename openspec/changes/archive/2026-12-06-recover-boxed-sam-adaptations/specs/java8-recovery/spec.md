## ADDED Requirements

### Requirement: SAM adaptation proves wrapper-primitive slot pairs

系统 SHALL 逐槽验证擦除 SAM、instantiated 与实现方法的参数和返回转换。允许恒等、已证明的引用检查或上溯，以及基本类型与其唯一包装类之间的装箱或拆箱。捕获值保持精确类型。若零捕获站点的实现仅用唯一 SAM 参数分配并返回一个目标数组，已证明的独立方法站点 SHALL 呈现为 `T[]::new`。类源码仅在目标类型允许 Java 8 重编且选定范围内全部使用均可投影时 SHALL 省略合成声明，并保留物理方法报告。未证明的类级投影 MUST 保留对应的物理依赖和独立已证的普通 lambda 表达。

#### Scenario: Primitive implementation behind a boxed SAM

- **WHEN** `Supplier<Integer>` 绑定 `this::supply`（impl `()I`），另一站点以 `Function<String, Integer>` 使用方法引用，方法体串联多个此类站点
- **THEN** 该方法 SHALL 恢复为含这些箭头调用点的语句，MUST NOT 因包装类/基本类型槽位配对整方法引用

#### Scenario: Array constructor reference

- **WHEN** `Function<Integer, int[]>` 绑定 `int[]::new`，实现为编译器生成的合成分配方法
- **THEN** 独立方法使用点 SHALL 呈现 `int[]::new` 箭头，合成分配方法的物理报告 SHALL 保留；类源码仅在其函数式目标声明已证可写且 helper 所有用途均已投影时 SHALL 原子省略物理声明，并通过 Java 8 重编译，不得与重新生成的合成方法冲突；raw `Function` 声明不能承载引用时 SHALL 保留普通 helper 调用和声明

#### Scenario: Two branch returns share a physical array allocation helper

- **WHEN** 一个方法的两条条件分支各直接返回同一确切合成数组分配方法创建的函数式值，两个站点及其返回目标均已证明，且该合成方法在选定范围内的用途已全部证明可投影
- **THEN** 类源码 SHALL 在各自分支中呈现数组构造器引用、原子省略物理合成方法声明，并保留其物理报告；任一用途无法投影时 MUST 保留整组物理依赖

#### Scenario: Whole local initializer is an array constructor reference

- **WHEN** 一个已证站点是顶层局部声明的整个初始器，声明的函数式类型已证可写且同一物理合成方法的用途均已投影
- **THEN** 类源码 SHALL 在初始器原位置呈现数组构造器引用，保留声明类型和周围语句，原子省略合成方法声明并保留其物理报告

#### Scenario: A later write to a declared local is an array constructor reference

- **WHEN** 一个已证站点是顶层局部写入的整个右值，前面的实际声明含初始器且声明的函数式类型已证可写，两个写入属于同一个已证局部，合成方法的用途均可投影
- **THEN** 类源码 SHALL 保留声明、初始器、局部身份和周围语句，只在该赋值右值呈现数组构造器引用，原子省略合成声明并保留其物理报告

#### Scenario: Exact functional cast in a direct static argument

- **WHEN** 末尾顶层 `return` 直接调用普通同类静态方法，已证数组站点是直接实参转换的整个操作数，且保持该转换可保留实际重载选择
- **THEN** 类源码 SHALL 在转换内呈现数组构造器引用，保持实际转换、实参求值顺序和被调用重载，并以整组为单位处理同一合成方法的声明与站点

#### Scenario: Captured allocation length is a lambda

- **WHEN** `Supplier<int[]>` 的站点捕获一个 `int` 长度，实现 helper 同样恰为 `load; newarray; areturn`
- **THEN** 站点 MUST 保留零参数 lambda 调用形状，MUST NOT 呈现需要一个 SAM 参数的 `int[]::new`

#### Scenario: Unprovable pairs keep the refusal

- **WHEN** 擦除 SAM→instantiated→impl 的任一槽位对不是上述任一类（arity 不同、`String`↔`int`、包装类不对应、静态性不匹配），数组 impl 的候选/Code 读不到或含额外效果，或类级用途证明发现其它引用或停止
- **THEN** 未证明的配对 SHALL 保持原有引用；仅数组投影未证明时 MAY 使用独立已证的普通 lambda 调用并保留物理成员，MUST NOT 发明适配、丢掉 impl 的效果或发表会发生 helper 名称冲突的类源码

#### Scenario: Execution through the adapted SAM

- **WHEN** 重编译后的恢复文本经 SAM 调用传入边界值（含 Integer.MIN_VALUE、null 接收者路径）与原 class 同输入运行
- **THEN** 返回值与异常 SHALL 一致
