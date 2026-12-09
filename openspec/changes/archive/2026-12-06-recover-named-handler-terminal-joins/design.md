## 当前行为

公开 Engine 对普通 `catch (ArithmeticException)` 的直接条件返回已经产出 `Region::If`。`two_way_two_armed_finish` 把 `If` 与 join 交给 handler 走访，`try_level_handler` 在普通路径丢弃这个返回的续接。`CaughtChoice.inlineReturn(IZ)I` 因而在 handler 内引用两臂，另在外部引用消费值的 `ireturn`。冻结 `Patrol2.multiCatch(I)I` 有同一缺口。现有 Builder 可证明冻结样本中的条件值，但没有已归属的消费块可以呈现语句。

## 归属与失败语义

由 `jarde-java::region` 的普通具名 handler 保有本地的续接块。在已有 handler frame 下，将已恢复的末尾条件与返回的同一 canonical join 核对。该 join 必须尚未归属、位于子帧允许的范围且与当前异常处理上下文一致，仅由已恢复两臂的普通边进入。两臂交付到同一终结值返回，不能从保护体、其他处理器或结构边界进入；没有后继供外层继续。保留已有 Region 的顺序和归属，将这一块接在条件之后。沿用 handler 子帧的边界和 canonical 边索引。先证明两条精确入边、单指令终结块、外围结构以及异常入口边界，预算检查后一次性认领该块。发生停止时沿既有预算传播；无法封闭时保留原呈现及来源。

Builder 仍按已有条件值规则检验 SSA 汇合、求值、转换和消费者。未满足值前置的样本不能靠新 Region 归属宣称已恢复。新增边界仅承诺单个终结返回消费，局部写入再继续、一般多块 handler 续接、循环转移、cleanup 与跨子句 join 分别处理。具名多捕获的冻结样本只有一个物理 handler；如果通过相同的归属和值证明，复验其新行为，原拒绝断言只对仍然缺少所有权的反例有效。

## 验证

通过公共 `class_source` 和方法恢复检查终结 `return` 位于 `catch` 内，其来源指向实际物理消费指令。两种 Java 8 编译输入均原样重编，执行普通路径、捕获后的两臂与只执行一次的分支效果。用来自保护体的共享续接或外部入边反证私有归属。组装路径复跑 typed catch、普通条件值及停止边界。