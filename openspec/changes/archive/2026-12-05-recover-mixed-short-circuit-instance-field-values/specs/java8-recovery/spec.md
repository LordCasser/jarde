## ADDED Requirements

### Requirement: 已证明的混合短路值可以赋给一个实例布尔字段

闭合的混合布尔决策图只有一个值消费者且准确绑定到普通实例布尔字段写入时，恢复 MAY 将其呈现为一次字段赋值。呈现 SHALL 保持原接收者的单次求值、短路条件的路径和效果、字段身份及异常顺序。任何未决的控制归属、值使用或接收者绑定 MUST 保留完整候选的字节码引用与真实拒绝原因。

#### Scenario: The receiver and right-hand side retain their evaluation order

- **WHEN** 字段赋值的接收者和短路右值均可能产生可见效果，且原接收者可能为空
- **THEN** 接收者 SHALL 先求值一次，右值 SHALL 按原分支求值；接收者为空时，字段写入抛错前 SHALL 保留原右值效果

#### Scenario: An unresolved overlap remains a physical gap

- **WHEN** 同一可达块在同一执行上下文中的归属存在未解决的重叠
- **THEN** 恢复 MUST 拒绝呈现该候选的赋值，并在引用和来源映射中保留参与指令

#### Scenario: An extra use or a different update refuses projection

- **WHEN** 短路值另有消费者，接收者无法按原字段身份仅求值一次，或指令序列执行复合更新
- **THEN** 恢复 MUST 保留原候选的效果及拒绝原因，MUST NOT 单独投影右值或重复接收者求值
