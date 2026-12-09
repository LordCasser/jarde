## ADDED Requirements

### Requirement: Java 21 source target preserves the selected definition

公开恢复 SHALL 接受 Java 21 源码目标。独立声明的运行时环境 SHALL 继续决定物理类、成员与共同依赖的选择。

#### Scenario: Selecting Java 21 source does not change physical identity

- **WHEN** 同一运行时环境分别请求 Java 17 和 Java 21 源码
- **THEN** 结果 SHALL 保留相同的物理绑定并分别回显源码目标

### Requirement: A proved single type switch preserves dispatch and null behaviour

Java 21 源码目标的 `Object` 选择器、一个已证类型臂与独立默认臂均证明产生整数常量并返回时，系统 SHALL 呈现直接返回的类型模式 switch。匹配、未匹配、null 的现有行为、局部绑定及来源 SHALL 保留。

#### Scenario: The type case and default are proved

- **WHEN** 类型派发、选择器空检查及成功臂绑定已由真实字节码证明
- **THEN** 结果 SHALL 发射类型模式，匹配与默认返回保持原值，null 保持原异常

#### Scenario: This source form is unsupported or unproved

- **WHEN** 源码目标无法表达该模式，或遇到 null 标签、guard 重启或任一未证关系
- **THEN** 结果 MUST 保持现有适用呈现或明确拒绝