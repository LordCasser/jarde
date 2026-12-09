## ADDED Requirements

### Requirement: Recovered local declarations remain within lexical scope

恢复源码 SHALL 使各局部读取处于对应声明的 Java 词法范围内，并在所有到达读取的可执行路径上保证已赋值。相关路径无法呈现时，输出 MUST 拒绝能覆盖该依赖的最小完整结构，保留其 bytecode、来源及拒绝位置。

#### Scenario: A handler-only local stays inside its catch clause

- **WHEN** 局部的定义和使用只属于一个 catch
- **THEN** 声明和使用 SHALL 留在该 catch 内

#### Scenario: A local written in try and catch is read after their join

- **WHEN** try 和 catch 都向一个局部赋值，汇合后读取它，各路径的赋值都可呈现
- **THEN** 源码 SHALL 在共同可见范围声明该局部，并保持各写入位置和异常行为

#### Scenario: A preinitialized local has a computed update inside a loop's try

- **WHEN** 已初始化局部在循环的 try 内由一次可能抛错的调用参与计算，catch 另行赋值，循环后读取
- **THEN** 在各路径可呈现时，源码 SHALL 在原保护区内执行一次该调用并保留计算和 catch 写入
- **AND** 必需写入无法呈现时，输出 MUST 拒绝覆盖该局部依赖的结构

#### Scenario: A fallback region prevents a sound cross-region declaration

- **WHEN** 后续局部读取依赖一个无法呈现的写入或必需异常路径
- **THEN** 拒绝范围 SHALL 覆盖相关定义和读取，并保留相应 bytecode 与来源

#### Scenario: Nested or overlapping handlers do not leak sibling locals

- **WHEN** 嵌套或交叉 handler 中的局部无法合法放在共同可见范围
- **THEN** 输出 SHALL 保留不依赖该局部的已证结构，并拒绝覆盖该依赖的结构

#### Scenario: Independent catch parameters reuse one JVM slot

- **WHEN** 两个独立的 catch 参数复用了同一个 JVM slot，各自只在本子句内消费
- **THEN** 源码 SHALL 按原异常表次序恢复各子句及其独立的参数绑定

#### Scenario: Missing debug tables do not weaken scope checks

- **WHEN** 输入缺失局部变量表或源码行号
- **THEN** 恢复的局部声明、确定赋值和拒绝范围 MUST 遵守同一词法契约
