## ADDED Requirements

### Requirement: 限定外部实例构造识别两种 null 检查

外部实例的 null 检查由构造字节码证明且其余构造前置条件成立时，系统 SHALL 恢复限定的成员构造语法，保留限定表达式的求值、空值异常及其顺序。系统 SHALL 依据实际调用和构造的关系识别检查，同时接受 `Object.getClass()` 与 `Objects.requireNonNull(Object)` 的有效拼写。

#### Scenario: 参数限定符使用已证明的 null 检查

- **WHEN** 构造序列用 `invokevirtual Object.getClass()` 或 `invokestatic Objects.requireNonNull(Object)` 检查同一外部实例，丢弃返回值，并满足限定的构造顺序
- **THEN** 系统 SHALL 输出 `outer.new Inner(…)`，保留限定表达式求值和对空限定符的异常行为

#### Scenario: 独立用户语句与后续构造

- **WHEN** 构造序列之前有独立的用户 `outer.getClass()` 调用，随后另有已证明的限定构造
- **THEN** 系统 SHALL 保留独立调用及其效果顺序，并恢复后续限定构造

#### Scenario: 调用无法证明为限定符检查

- **WHEN** 调用种类与被调用成员不匹配，调用结果仍被后续读取，或调用与构造之间的必要关系无法证明
- **THEN** 系统 MUST 保留实际调用和来源，且 MUST NOT 通过折叠该调用恢复限定构造
