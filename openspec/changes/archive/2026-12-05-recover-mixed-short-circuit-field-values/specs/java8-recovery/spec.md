## ADDED Requirements

### Requirement: A closed mixed-polarity Boolean decision graph preserves its field value

Java 8 方法将闭合的混合 `&&`/`||` 条件值写入一个静态布尔字段时，若可证明局部条件图、值和唯一消费，恢复结果 SHALL 呈现一次字段赋值，保持字段值以及 RHS 的惰性求值顺序和次数。候选无法证明时 MUST 明确保留受影响指令的字节码来源，并拒绝呈现该赋值。

#### Scenario: AND followed by OR

- **WHEN** `(a && b()) || c()` 的闭合条件值写入静态布尔字段
- **THEN** 赋值 SHALL 保持原字段值，`a=false` 时跳过 `b()`，`a=true` 且 `b()` 为真时跳过 `c()`

#### Scenario: OR followed by AND

- **WHEN** `(a || b()) && c()` 的闭合条件值写入静态布尔字段
- **THEN** 赋值 SHALL 保持原字段值，`a=true` 时跳过 `b()`，`a=false` 且 `b()` 为假时跳过 `c()`

#### Scenario: An unproved entry, effect, or use breaks graph closure

- **WHEN** 候选含未证明的外部入口、异常边、独立效果或额外值消费
- **THEN** 报告 MUST 拒绝呈现该字段赋值，并保留受影响的条件、值、消费和同块后缀来源
