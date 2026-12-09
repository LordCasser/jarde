## ADDED Requirements

### Requirement: A proved terminal value join stays in its named catch

普通具名 `catch` 的两条分支若在子句私有的尾块中汇合并返回值，且控制流与值已获证明，恢复 SHALL 在原 handler 内呈现结果，保留条件求值、仅选中分支的效果、返回及对应物理来源。

#### Scenario: Both handler arms feed one private return

- **WHEN** handler 进入一条有两个值分支的条件，且这两臂独占消费该值的终结返回
- **THEN** 恢复 SHALL 将该返回呈现在 `catch` 内，并在请求来源映射时保留其条件、分支与返回指令的来源

#### Scenario: The continuation belongs to another path

- **WHEN** 续接可从子句外进入、属于其他结构，或归属与值流无法证明
- **THEN** 恢复 MUST 保留原执行边界或给出可定位的拒绝
