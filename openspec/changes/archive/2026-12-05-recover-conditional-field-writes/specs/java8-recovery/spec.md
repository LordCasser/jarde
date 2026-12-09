## ADDED Requirements

### Requirement: A short-circuit value consumed by one static field write keeps its effect

Java 8 恢复结果遇到短路条件经控制流汇合后供给一次 `putstatic` 时，MUST 保留原条件的短路求值、异常顺序、目标字段身份和恰好一次写入。若这些事实已证明，正文 SHALL 把该条件值写入原字段，且重编执行的字段值与原 class 相同。若无法证明等价 Java 表达式，MUST 保留该 `putstatic` 及必要值生产者的来源缺口，MUST NOT 把只有部分分支而没有字段写入的可编译正文标为完整恢复。此要求不凭目标字段的 `Z` 描述符把任意 JVM 整数归一为布尔值。

#### Scenario: A constructor writes a short-circuit result after virtual dispatch

- **WHEN** `Base()` 虚调用子类方法后，把 `inBaseConstructor && "captured-value".equals(observed)` 的结果通过汇合栈值写入静态布尔字段
- **THEN** 已证明的 Java 8 正文执行 SHALL 与原 class 一样输出 `visibleDuringSuper=true`；条件右侧只在左侧为真时执行，字段写入恰好一次

#### Scenario: An unproved join retains the write as a visible gap

- **WHEN** 两次短路测试的布尔值汇入以 `putstatic Z` 开始的直线消费块，外层条件的另一臂直接推入额外布尔值并到达同一消费块，或原两值候选的条件臂带有无法原位呈现的效果
- **THEN** 恢复 MUST 在同一可见缺口保留参与分支、值生产者、目标字段写入与其同块后缀的指令来源，报告 MUST NOT 把缺写入的正文标为完整结构化 Java

#### Scenario: A near-miss diamond is not split into incomplete nested ifs

- **WHEN** 两层条件经两个值生产者汇入静态字段写入，但值不是可证明的布尔值，或合流值还有另一个消费者
- **THEN** 恢复 MUST 在可见缺口保留分支、生产者、字段写入和同块后缀，并报告该局部不完整

#### Scenario: A protected short-circuit candidate has a throwing right operand

- **WHEN** `javac --release 8` 的 `result = left && mayThrow()` 位于带真实 `RuntimeException` 处理边的 `try` 内，且两次测试、两个生产者汇入一个 `putstatic`
- **THEN** 在无法证实正常路径与异常路径的等价语义时，恢复 MUST 一次引用局部的测试、生产者、字段写入和同块后缀，source map MUST 保留所引用指令及 `catch` 的来源。报告 MUST 将该局部标为不完整

#### Scenario: An integer phi is not inferred as a boolean literal

- **WHEN** 目标字段为 `Z`，但汇合两臂供给非规范的整数值而非可证明的布尔表达式
- **THEN** 恢复 MUST 保留原 JVM 字段存储语义或拒绝表达式，MUST NOT 仅凭 `Z` 把两臂改写成 `true`/`false`
