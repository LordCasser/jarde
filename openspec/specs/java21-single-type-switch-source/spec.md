# java21-single-type-switch-source Specification

## Purpose

约定独立的 Java 21 源码目标，以及单类型臂、单 String 守卫、双基本类型数组臂和独立 null 分支的 switch 表达式恢复条件、可观察行为和回退。

## Requirements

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

- **WHEN** 源码目标无法表达该模式，或遇到任一未证关系
- **THEN** 结果 MUST 保持现有适用呈现或明确拒绝

### Requirement: A proved pair of primitive-array patterns preserves the type switch result

针对 Java 21 源码目标，`Object` 选择器的两个不同基本类型数组模式和独立默认分支均证明直接返回整数常量时，恢复 SHALL 呈现两条数组模式及默认分支，保留匹配顺序、数组类型、局部绑定、物理来源和 null 行为。

#### Scenario: Each array label reaches its own constant result

- **WHEN** 两个不同基本类型数组标签各有确定的类型检查、绑定和整数结果，并且默认分支独立
- **THEN** 呈现 SHALL 保留两种匹配及未匹配的值，null SHALL 保留原异常

#### Scenario: The pattern or dispatch cannot be proved

- **WHEN** 标签、绑定与其派发关系无法证明，或当前源码目标无法表达类型模式
- **THEN** 恢复 MUST 保持已有适用呈现或可定位的拒绝

### Requirement: A proved independent null case preserves its own result

针对 Java 21 源码目标，`Object` 选择器的一个类型模式、独立 null 分支和独立默认分支均证明直接返回整数常量时，系统 SHALL 呈现三条分支，保留选择器求值、各自结果、类型绑定和物理来源。

#### Scenario: Null and unmatched references have distinct paths

- **WHEN** null 与类型标签各自派发到已证分支，其他引用独立派发到默认分支
- **THEN** null、匹配和未匹配输入 SHALL 分别得到原结果

#### Scenario: The null dispatch or source form is unproved

- **WHEN** null 的实际派发无法证明，或源码目标无法表达该模式
- **THEN** 结果 MUST 保持现有适用呈现或可定位的拒绝

### Requirement: A proved single String guard preserves the restart result

针对 Java 21 源码目标，`Object` 选择器的单个 `String` 模式、绑定上的 `isEmpty()` 守卫及独立默认分支证明返回整数常量时，系统 SHALL 呈现类型模式和 `when`，保留选择器求值、守卫、结果、null 异常及物理来源。

#### Scenario: The guard and default are proved

- **WHEN** 匹配类型且守卫为真时走类型结果，守卫失败和未匹配时均走独立默认结果
- **THEN** 源码 SHALL 保留上述结果，守卫只在类型匹配后执行，null 保持原异常

#### Scenario: The guard or its restart is unproved

- **WHEN** 守卫的绑定、调用、条件或失败后的派发无法证明，或无法证明当前源码作用域能准确引用类型
- **THEN** 恢复 MUST 保持已有适用呈现或可定位的拒绝
