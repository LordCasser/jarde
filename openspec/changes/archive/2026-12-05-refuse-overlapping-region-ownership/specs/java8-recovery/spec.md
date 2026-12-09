## ADDED Requirements

### Requirement: A method with unresolved overlapping control flow is visibly refused

Java 8 源恢复若无法为同一可达字节码块在其执行上下文中确定唯一的源码归属，MUST 拒绝整段方法正文的 Java 呈现。解释 MUST 报告重叠归属，正文引用与源映射 MUST 保留所有可达指令的来源。已解码但未被控制流纳入的指令也 MUST 可查。独立的子程序调用上下文不因使用相同字节码地址而构成重叠。

#### Scenario: An unresolved overlap leaves the complete body quoted

- **WHEN** 两处拟呈现的结构重复认领同一个执行上下文中的可达字节码块，且无法证明其唯一归属
- **THEN** 恢复 SHALL 报告重叠并引用全部可达指令，保留独立未覆盖指令，不发布依赖该归属的 Java 语句

#### Scenario: Closed control flow is presented normally

- **WHEN** 分支汇合、展开子程序或转接路径的每个可达块在其执行上下文中的归属均可证明
- **THEN** 恢复 SHALL 按原有呈现规则处理该方法

#### Scenario: Ownership verification is interrupted

- **WHEN** 证明归属或采集来源时预算用尽，或调用方取消
- **THEN** 恢复 SHALL 报告停止，且不得发布部分正文或将部分来源标为完整
