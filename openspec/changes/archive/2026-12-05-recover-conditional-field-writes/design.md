## Context

冻结的 Java 8 `Base()` 在虚调用后执行两次条件测试，共用 false 值生产者，在汇合后用一次 `putstatic` 写入静态结果。两层普通 `If` 曾重复进入汇合块并省略字段副作用，重编的 `Base.java` 把 `visibleDuringSuper` 留为 false。见[匿名捕获虚分派证据](../../../evidence/java-syntax-2026-09-25/anonymous-super-dispatch/evidence.md)。

## Decisions

1. Region 在普通 `If` 前识别共享生产者并一次认领测试、生产者与消费块。用私有 `ShortCircuitValue` 表达该归属。Region 可以认领仍需证明的近邻，保证后续拒绝包含原写入与同块后缀。
2. Builder 以 canonical CFG、解码目标和 SSA 对应每条正常边、两个精确 1/0 值、Phi 及唯一 `putstatic Z` 消费。证明字段身份和原位求值，没有额外入口或效果时，复用条件表达式和字段赋值。已证明的写入和后缀按原顺序呈现。
3. 已识别的 `try` 保护范围若存在真实异常边，测试图与字段消费一次引用，处理器沿用原 Region 归属。报告仍保留处理器和后续指令的来源。
4. 对外层直接产出第三个布尔值、另一臂含已识别的两测试短路形状的局部图，Region 核对物理块、精确正常边和三条消费前驱。消费块的首条指令须是 `putstatic Z`。证明通过时使用现有 fallback 一次认领全部参与块，Lower 沿既有路径逐指令引用，并保留同一消费块的后缀。三个生产者不进入两值发射证明。

## Acceptance

`Base.java` 单类重编后在冻结调用者和匿名类上观察虚分派结果。左假控制验证 RHS 不被调用，普通条件值和非规范 JVM `Z` 控制约束原有语义。真实异常边、第二消费及三条正常入口验证可见拒绝与来源。实例字段接收者、匿名类投影和任意 Phi 的发射由独立变更处理。见[独立验收](verification.md)。
