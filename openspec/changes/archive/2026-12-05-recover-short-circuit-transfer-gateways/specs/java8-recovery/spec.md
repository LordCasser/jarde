## ADDED Requirements

### Requirement: A proved pure transfer inside a closed Boolean decision graph preserves its value

Java 8 闭合布尔条件图内的无效果前向转接可证明时，恢复 SHALL 呈现唯一的静态布尔字段赋值，保持字段值、求值顺序和 RHS 调用次数，并保留转接的指令来源。未证明的转接 MUST 显式引用其字节码来源且拒绝呈现字段赋值。

#### Scenario: Ternary arm transfers to a shared true producer

- **WHEN** 三元分支经已证明的纯前向转接进入共享真值生产者，合流值只用于写入同一静态布尔字段
- **THEN** 恢复源码 SHALL 保持赋值与短路行为，source map SHALL 包含参与的转接指令

#### Scenario: An unproved transfer breaks graph closure

- **WHEN** 转接含额外前驱、独立效果、异常边、回边，或条件值消费无法证明
- **THEN** 恢复 MUST 拒绝呈现该字段赋值，并保留受影响的已解码指令来源；恢复停止时 MUST 显式报告不完整
