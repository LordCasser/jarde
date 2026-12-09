## ADDED Requirements

### Requirement: A proved shared-true short-circuit value writes its static field exactly once

Java 8 源恢复遇到两次条件分支共用 true 值生产者、false 值另由一条分支产生，并在汇合后写入静态 `Z` 字段时，若所有路径、值来源、字段身份和唯一消费均可证明，SHALL 生成可重编且与原 class 字段值、短路求值次数及异常顺序相同的 Java 正文。右侧条件 MUST 只在左侧没有直接产生 true 时求值，`putstatic` MUST 恰好表现一次。证明不充分时 MUST 引用分支、生产者、字段写入及同块后续指令，MUST NOT 把缺写入的可编译文本标为完整等价恢复。

#### Scenario: A true left operand skips the right call

- **WHEN** Java 8 编译的 `result = left || rhs()` 以共享 true 生产者汇合，`rhs()` 递增可观察计数
- **THEN** 恢复源码 SHALL 保持原字段值，对每次执行只写一次字段，且只在 `left=false` 时调用一次 `rhs()`

#### Scenario: An unproved shared-true value remains a complete gap

- **WHEN** 两次测试共用 true 生产者，外层条件的另一臂直接推入额外布尔值并到达同一 `putstatic Z` 直线消费块，或原两值候选存在非唯一汇合值、第二消费者、无法原位呈现的效果或未证明的异常边
- **THEN** 恢复 MUST 在同一可见缺口保留参与分支、值生产者、原字段写入及同块后缀的指令来源。报告 MUST NOT 将该局部标为完整结构化 Java，异常处理器的来源仍须保留

#### Scenario: A static boolean field does not erase raw integer evidence

- **WHEN** 汇合两臂供给 JVM 可接受但不是精确 1/0 的整数，而目标字段描述符是 `Z`
- **THEN** 恢复 MUST 保留整数最低位存储语义或保守拒绝该折叠，MUST NOT 因字段类型把任意整数生产者改写成布尔字面量
