## MODIFIED Requirements

### Requirement: A proved single type switch preserves dispatch and null behaviour

Java 21 源码目标的 `Object` 选择器、一个已证类型臂与独立默认臂均证明产生整数常量并返回时，系统 SHALL 呈现直接返回的类型模式 switch。匹配、未匹配、null 的现有行为、局部绑定及来源 SHALL 保留。

#### Scenario: The type case and default are proved

- **WHEN** 类型派发、选择器空检查及成功臂绑定已由真实字节码证明
- **THEN** 结果 SHALL 发射类型模式，匹配与默认返回保持原值，null 保持原异常

#### Scenario: This source form is unsupported or unproved

- **WHEN** 源码目标无法表达该模式，或遇到任一未证关系
- **THEN** 结果 MUST 保持现有适用呈现或明确拒绝

## ADDED Requirements

### Requirement: A proved single String guard preserves the restart result

针对 Java 21 源码目标，`Object` 选择器的单个 `String` 模式、绑定上的 `isEmpty()` 守卫及独立默认分支证明返回整数常量时，系统 SHALL 呈现类型模式和 `when`，保留选择器求值、守卫、结果、null 异常及物理来源。

#### Scenario: The guard and default are proved

- **WHEN** 匹配类型且守卫为真时走类型结果，守卫失败和未匹配时均走独立默认结果
- **THEN** 源码 SHALL 保留上述结果，守卫只在类型匹配后执行，null 保持原异常

#### Scenario: The guard or its restart is unproved

- **WHEN** 守卫的绑定、调用、条件或失败后的派发无法证明，或无法证明当前源码作用域能准确引用类型
- **THEN** 恢复 MUST 保持已有适用呈现或可定位的拒绝
