## Context

Java 8 将 `result = left || rhs()` 编译为共享 true 值的两测试图。外层跳转直接到 true 生产者，外层顺序边求值 RHS。原有共享 false 证明已能认领相同控制流形状，但按共享 false 的边极性判断，因而拒绝该正例。见[两测试三方实测](../../../evidence/java-syntax-2026-09-25/short-circuit-shared-true/analysis.md)。

## Decisions

1. 在现有 `ShortCircuitValue` 证明中按解码目标和 canonical 边确定共享生产者。共享生产者必须恰有两个测试前驱，另一个生产者仅由内层测试抵达。两个生产者的 SSA 值分别对应两个 Phi 输入，Phi 必须唯一供给同一个已识别的 `putstatic Z`。
2. 用外层顺序边条件构造条件表达式，顺序边才求值内层 RHS，跳转边直接产生已证明的共享值。沿用字段写入的 `Z` 转换，在源映射中保留每个测试、生产者和字段指令。表达式证明失败时一次引用整个候选及同块后缀。
3. 真正的额外普通入口由 [条件字段写入的 Region 规则](../2026-12-05-recover-conditional-field-writes/design.md)处理，两种共享值使用同一归属规则。保护区中的真实异常边沿用已有异常 Region 的引用路径。

## Acceptance

重编冻结 OR 样本的完整呈现并与原 class 比较。左真跳过 RHS，左假执行一次，字段都写为 true。交换同一冻结图的外层计划边顺序，用内部证明拒绝约束分支方向。用 JVM 可验证的额外入口、异常边、非规范整数及第二写入约束公开拒绝与来源。见[独立验收](verification.md)。
