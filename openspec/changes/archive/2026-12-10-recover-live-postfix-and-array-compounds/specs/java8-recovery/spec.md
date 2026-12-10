## ADDED Requirements

### Requirement: Slot overwrites with live pre-update values preserve Java left-to-right evaluation order

当同一基本块内对局部或参数槽的覆写发生在该槽旧值仍被间接表达式消费之前（含 `dup`、`long`/`double` 宽槽与 `byte`/`short`/`char` 窄转型自增）且终端消费者表达式树闭合可恢复时，恢复流程 SHALL 按字节码顺序以写前快照局部保存旧值并保持从左到右求值与副作用顺序；跨短路门（`&&`/`||`/`?:`）提升或兄弟操作数不可证时 MUST 拒绝提前产出悬挂快照。

#### Scenario: Complex chained postfix and inline assignment match original evaluation order

- **WHEN** 方法执行 `int y = x + (x = 10) + x`、带副作用调用的 `x + (x = bump(10)) + x`、`x++ + ++x + x`、`long`/`double` 或 `byte` 写前存活读取
- **THEN** 恢复产物 SHALL 严格保持左到右求值顺序与副作用日志，重编译执行后结果与原始类一致

#### Scenario: Short-circuit arm and unprovable sibling do not hoist or leak snapshot declarations

- **WHEN** 写前存活局部读取位于 `&&`/`||`/`?:` 短路右臂内，或其终端消费表达式包含不可证兄弟操作数
- **THEN** 恢复流程 MUST NOT 将快照提升至短路门前执行，亦不得在拒绝分支旁残留未消费的孤立声明

### Requirement: Array compound and postfix updates evaluate base and index exactly once

当字节码通过 `dup2`、`dup_x2` 或 `dup2_x2` 实现数组复合赋值（全部 11 种复合运算符，含带 `i++` 后缀下标及 `byte`/`short`/`char`/`long`/`double` 元素类型）或表达式位前/后缀自增自减时，恢复流程 SHALL 保证数组引用与下标仅求值一次并保持 JLS 异常触发顺序；非单次求值双加载、操作数颠倒、缺失窄转型或跨写入重排的反例 MUST 被拒绝或安全回退。

#### Scenario: Array compound and expression-position postfix preserve single evaluation and side effects

- **WHEN** 方法执行 `a[i++] += bump(5)`、`a[i++] += a[i++]`、窄整型或 `long[]`/`double[]` 的 `a[i]++` / `++a[i]` / `(a[i] += v)`
- **THEN** 恢复产物 SHALL 保证数组与下标表达式仅求值一次且空指针/越界异常与副作用顺序与原始类完全一致

#### Scenario: Forged dup2 wiring or missing narrow cast refuses compound folding

- **WHEN** 字节码对数组和下标做两次独立求值、破坏 `dup2`/`dup2_x2` 同一性、颠倒非交换运算符或缺失窄数组截断指令
- **THEN** 恢复流程 MUST 拒绝将其错误折叠为单次求值数组复合或自增表达式

### Requirement: Disjoint catch-slot reuse and native Java 8 enum switch maps compile and fold cleanly

当多个互不嵌套且各自不逃逸的顺序 `try/catch` 处理器复用同一局部槽时，恢复流程 SHALL 在各 `catch` 头独立声明而不提升遮蔽（嵌套复用与逃逸读取仍 MUST 拒绝）。当原生 Java 8 枚举内联初始化 `$VALUES`（含自定义构造器与常量子类转发）并配合合法 `NoSuchFieldError` `$SwitchMap` 映射时，恢复流程 SHALL 折叠为枚举 `switch`，且独立辅助类在未证零外部引用时保持合法可编译输出。

#### Scenario: Sequential try-catch clauses and Corretto 8 enum switch maps compile and match execution

- **WHEN** 类包含多个顺序 `try/catch` 复用捕获槽（包括原生 Java 8 编译器生成的 `$SwitchMap` 初始化器与带常量体枚举的 `switch`）
- **THEN** 恢复产物 SHALL 合法还原各顺序 `catch` 头与已证枚举 `switch`，经双编译器重编译执行后与原始类输出完全一致

#### Scenario: Nested catch slot reuse or corrupted switch-map initializer is refused

- **WHEN** 嵌套 `catch` 子句复用同一局部槽、捕获参数逃逸出 `catch` 作用域，或 `$SwitchMap` 捕获非 `NoSuchFieldError`、含非空捕获体或破坏序数转发
- **THEN** 恢复流程 MUST 拒绝该捕获槽复用或枚举 `switch` 折叠并保持保守输出
