## ADDED Requirements

### Requirement: A proved pair of primitive-array patterns preserves the type switch result

针对 Java 21 源码目标，`Object` 选择器的两个不同基本类型数组模式和独立默认分支均证明直接返回整数常量时，恢复 SHALL 呈现两条数组模式及默认分支，保留匹配顺序、数组类型、局部绑定、物理来源和 null 行为。

#### Scenario: Each array label reaches its own constant result

- **WHEN** 两个不同基本类型数组标签各有确定的类型检查、绑定和整数结果，并且默认分支独立
- **THEN** 呈现 SHALL 保留两种匹配及未匹配的值，null SHALL 保留原异常

#### Scenario: The pattern or dispatch cannot be proved

- **WHEN** 标签、绑定与其派发关系无法证明，或当前源码目标无法表达类型模式
- **THEN** 恢复 MUST 保持已有适用呈现或可定位的拒绝
