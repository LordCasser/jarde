# 结构化 `finally` 当前验收

根代理用 `class-source --policy single-class --format text` 读取冻结的 `ImplicitCleanup.class`。Essential 与 All 的完整源码逐字相同。未经编辑的 All 源码和独立 runner 用 `javac --release 8` 编译，原 class 与重编结果分别在 `java -Xverify:all` 下执行，四行逐字相同。

| 路径 | 返回或异常 | 效果轨迹 |
| --- | --- | --- |
| 正常 | 返回 `2` | `29` |
| 正文失败 | 同一个 `TRY_FAILURE` | `19` |
| 清理覆盖返回 | 同一个 `CLEANUP_FAILURE` | `29` |
| 清理覆盖正文异常 | 同一个 `CLEANUP_FAILURE` | `19` |

[冻结的 JADX 比较](../../../evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/analysis.md)记录了清理覆盖返回时的 `299`。本轮重新执行原 class 和 Jarde 输出，沿用已保存的 JADX 对照。

- 根包 `p3_finally_straight` 8 项、`p3_guard` 13 项、`recover_exception_only_finally_stops` 2 项通过，覆盖直线、分支、前导赋值、保护边界、退化来源归属及相邻形状的停止。`jarde-java` 的 `p3_branch_throw_return_finally` 2 项通过，覆盖两个编译器、完整来源和晚期预算停止。
- `jarde-java` 的 `p3_patterns structured_finally` 2 项通过，覆盖保存返回的作用域、All 与 Essential 正文和类级停止时的原子发布。`jarde-java --lib finally` 66 项通过，其中有冻结 `[0,20)` 范围、两份清理、返回和原异常身份的证书，以及扩围、副本差异、竞争行和额外正常出口拒绝。
- 将冻结类的唯一异常范围起点从 BCI 0 改为 6 后，BCI 3 的跳转与直落从区外进入不同保护块。原突变 class 通过 `java -Xverify:all`，四条路径保持表中的返回值、异常身份和轨迹。公开 Engine 报告 `jre_guard_finally_copy`，保留区外的 `if`，拒绝生成 `try/finally`。受影响的 15 条指令各引用一次，全部 17 个实际指令起点可在源码中追溯。此公共诊断不区分证书与 walker 的内部拒绝位置。
- 从冻结类生成 Java 5 classfile 变体，在保护区内用等宽 `jsr` 替换 `mark` 调用，将原调用移到真实子例程。原类与变体在 Corretto 8 和 OpenJDK 23 的 `-Xverify:all` 下均保持表中的四条路径及异常对象身份。公开分析从 BCI 6 的块得到调用点 BCI 7 到子例程 BCI 31 的 `Call` 边。公开 Engine 拒绝 `try/finally`，20 个真实指令起点各引用一次且均有来源。拒绝发生在证书阶段，后续 Frame 的边核对没有运行。
- 公开补充回归共 23 项通过。覆盖具名 catch 循环、try-with-resources 与外围 catch、monitor 完成语义，以及异常路径专用 `finally` 的两种编译器来源。包含 JVM 重编译和执行对照。
- Frame 定向测试直接使用 Reader 分析得到的 canonical 边。`ImplicitCleanup` 的 BCI 0、6、15 块由第 0 行 `[0,20) → 25` 授权，错行和不含该块实际指令的半开范围拒绝。`exception-overlap` 的块 4 同时有第 0、1、2 行到 11、14、11，任取可传入的一个或两个授权都会留下额外边并拒绝。`jsr-ret` 的块 0 即使授权了 `[0,8) → 11` 的异常边，也因调用点 BCI 5 到克隆子例程 17 的 `Call` 而拒绝。以 `jsr-ret` 的同 ordinal 实际 handler 11 对照 `ImplicitCleanup` 的出边目标 25，也必须拒绝。根代理独立复跑 `finally` 单测 68/68，随后单独复跑加入错误目标对照的最终 Frame 测试 1/1。公开旧式 `jsr` 变体仍在证书阶段拒绝。
- Region walker 在受限 Frame 中建立内部树，提交前比较预期块、实际块、实际访问差集、保存指令归属与边界。Frame 只消费证书允许的异常表行、目标及半开跨度。`Guard` 对外以计划持有物理块，内部树参与词法声明与条件预备。
- 保存返回的 Builder 按实际 `IrItems` 限额逐档执行。从成功树定位保护子句、保存返回、父 `if`、清理和外层 `try` 的停止点，分别对应 BCI 7、24、3、20、0。每次停止都恢复完整 `FinallyCheckpoint`，未发布部分 `try`。根代理独立复跑全部 66 项 `finally` 单测以及 94 项 `p3_patterns` 和 `p3_branch_throw_return_finally` 测试，均通过。此测试覆盖呈现阶段。
- Region walker 的定向测试复用同一冻结类真实 MethodIr 的 `SavedReturn` guard plan。无预占时，结果块集合与由实际 SSA 指令落在半开范围推得的保护块集合完全相等，每个块只出现一次。预先登记一个从保护区内部可达的非入口块时，拒绝子树并保持全部 TrialState。低 `AnalysisSteps` 限额和实际 ledger 回调触发的取消均覆盖非入口 BCI 上的停止。两种场景逐字段恢复原 visited、join、边排除与深度等状态，已计费的工作仍保留。根代理独立复跑定向用例通过。
