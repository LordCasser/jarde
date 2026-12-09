## ADDED Requirements

### Requirement: A proved mixed short-circuit value may initialize one Boolean local

恢复 Java 8 方法时，若闭合的混合 `&&`/`||` 值只写入一次可命名的局部变量，且其后全部读取均可证明处在声明的词法范围内并用于布尔上下文，系统 SHALL 在该写入位置呈现一次惰性布尔表达式。后续读取 SHALL 使用同一局部名，保持原求值顺序和副作用。类型、局部身份、使用范围或候选完整性无法证明时，系统 MUST 整体引用受影响候选及其续体所拥有的已解码指令。

#### Scenario: A Boolean local feeds later field and return reads

- **WHEN** 一个可证明的混合短路值只写入一个布尔局部变量，随后由布尔字段写入和布尔返回读取
- **THEN** 恢复结果 SHALL 只在该局部写入处呈现短路求值，两处后续读取 SHALL 引用该变量，重编执行保持原来的返回值、字段值与调用顺序

#### Scenario: Local use extends outside the proved declaration range

- **WHEN** 候选局部存在非布尔读取、第二个写入、不可声明的槽身份或声明范围外的读取
- **THEN** 系统 MUST 保留候选及其续体的指令来源，且 SHALL 避免发布部分局部声明或使用未声明的名字

#### Scenario: The graph or the value has an extra consumer

- **WHEN** 待存的条件值另有直接消费者，或候选图含未经证明的额外入口、异常边或独立副作用
- **THEN** 系统 MUST 拒绝该候选的布尔局部恢复并保留其已解码来源
