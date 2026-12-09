## MODIFIED Requirements

### Requirement: A proved single type switch preserves dispatch and null behaviour

Java 21 源码目标的 `Object` 选择器、一个已证类型臂与独立默认臂均证明产生整数常量并返回时，系统 SHALL 呈现直接返回的类型模式 switch。匹配、未匹配、null 的现有行为、局部绑定及来源 SHALL 保留。

#### Scenario: The type case and default are proved

- **WHEN** 类型派发、选择器空检查及成功臂绑定已由真实字节码证明
- **THEN** 结果 SHALL 发射类型模式，匹配与默认返回保持原值，null 保持原异常

#### Scenario: This source form is unsupported or unproved

- **WHEN** 源码目标无法表达该模式，或遇到 guard 重启或任一未证关系
- **THEN** 结果 MUST 保持现有适用呈现或明确拒绝

## ADDED Requirements

### Requirement: A proved independent null case preserves its own result

针对 Java 21 源码目标，`Object` 选择器的一个类型模式、独立 null 分支和独立默认分支均证明直接返回整数常量时，系统 SHALL 呈现三条分支，保留选择器求值、各自结果、类型绑定和物理来源。

#### Scenario: Null and unmatched references have distinct paths

- **WHEN** null 与类型标签各自派发到已证分支，其他引用独立派发到默认分支
- **THEN** null、匹配和未匹配输入 SHALL 分别得到原结果

#### Scenario: The null dispatch or source form is unproved

- **WHEN** null 的实际派发无法证明，或源码目标无法表达该模式
- **THEN** 结果 MUST 保持现有适用呈现或可定位的拒绝
