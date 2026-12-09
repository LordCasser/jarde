# Java 17 整数 switch 表达式验收

- `javac 23.0.1 --release 17 -g` 产生实际 61.0 类。`javap` 确认密集 `tableswitch`、稀疏 `lookupswitch` 及分组键。每臂只产生一个整数常量并汇合到同一个 `ireturn`。默认臂可顺序进入汇合。源码目标 17 输出单一 `return switch`，每个实际 Code 指令都可在该方法的 SourceMap 追溯，包括 `goto` 和 `ireturn`。
- 对正例类 `Consts` 分别以 Java 17 和 8 源码目标取得完整源码，以对应 `javac --release` 重编。Driver 在 `java -Xverify:all` 下与原类逐字节输出一致；含负例的 `Switches.class` 始终取原 class。正例的联动变体改类名、键和值及真实指令位置，Java 17 对照通过。同源变体用于验证结构准入。
- 算术、调用、异常完成、独立返回和语句穿透用例确认未误发箭头表达式。其中负例的原类参加 Driver 执行，已有回退文本的完整重编未作为本片验收。
- 旧 Java 7/8 源码目标的 2c.25 要求已明确目标范围。`p3_switch_value` 保留原逐臂 `return` 与局部存储及返回，`p3_char_switch`、`p3_switch_fallthrough` 及 `p3_conditional_switch_fallthrough` 均通过。
- 另测真实 `case` 键与 `default` 的共同目标。由 `SwitchOperands` 确认它们同时指向同一条臂的入口；Java 17 和 8 保留普通语句。基线及改名、改键值与指令位置的变形通过整类重编与 JVM 对照。

## 独立复跑

- `cargo test --offline --locked -p jarde --test java17_integer_switch_source --test p3_switch_value --test p3_char_switch --test p3_switch_fallthrough --test p3_two_exit_return --test p3_region_fallback_origins --test java17_sealed_source --test s1_source_target -- --test-threads=1`：32 项通过，包含最终实现和公开回归。
- `cargo test --offline --locked -p jarde-java --test p3_conditional_switch_fallthrough -- --test-threads=1`：8 项通过。
- 本地 AST 发射测试通过 3 项，验证分组键与默认臂、同次回放来源及输出停止。生产者沿原值证明和发射复用同一次臂值渲染，证明不足时退回原形。
- 独立完整类 `IntLimits` 使用 `Integer.MIN_VALUE`、`Integer.MAX_VALUE`、分组键和有副作用的 `int` 选择器。公共 CLI 对同一 Java 17 物理输入在 Java 7/8 逐臂返回，在 Java 17/21 输出 `return switch`。全部完整源码原样重编，验证运行依次输出 `2147483647:1`、`-2147483648:2`、`-2147483648:3`、`-1234567:4`、`-1234567:5`，与原 class 一致。Java 7 用 Corretto 8 `-source 7 -target 7` 重编，其余用 OpenJDK 23 `--release`。
- `byte`、`short`、`char` 选择器保留逐臂 `return`。`byte` 参数参与 `x + 2` 后，源类型为 `int`，使用箭头表达式。对照类全部完整重编并执行。另有 JVM 验证通过的 `(Z)I` 字节码用 `iload_0` 和 `lookupswitch`。Java 8 和 17 的旧语句路径均输出 `switch (boolean)`，`javac` 拒绝编译。该输入已被整数表达式准入拒绝。

## 共享返回的拒绝来源

- Grok 4.7 Fast 实编 `SharedJoin.mix(ZI)I`，找到来自 `switch` 之外的常量路径加入同一 `ireturn` 的反例。Sol 的公开 Engine 回归在旧实现精确复现 Java 8 和 17 遗漏 `4, 6, 36, 41, 46`。Astra 在实际普通返回拒绝中核对 SSA 输入与真实正常入边，补充常量与转移。Luna 随后在回归中按实际解码目标核对跳转、直接返回锚点和物理方法身份。GLM-5.4 交付了独立的 `case` 与 `default` 共目标回归及变形。
- 公开 CLI 对 `SharedJoin` 实测的拒绝引用为 `[4, 6, 36, 38, 41, 43, 46, 47]`，同一方法的全部 12 条解码指令均可追溯。改名、改键值、加入 `iinc` 并改变整数指令宽度的 `ShiftedGate` 引用为 `[7, 10, 40, 42, 45, 47, 50, 52]`，同一方法的全部 13 条指令均可追溯。两组在 Java 8/17 均无箭头，切换 SourceMap 与全部证据时正文相同。普通已证 `switch` 和 `void return` 对照均无回退。原 JVM 六条路径分别得到 `7, 10, 7, 20, 7, 0` 与 `-32000, 314159, -32000, -2097134, -32000, 33`。拒绝输出只作为解释证据。
- 原始 JSON 公开请求以 `AnalysisSteps=1137` 在 `ShiftedGate` 的 `ireturn` 拒绝本次九条边扫描，返回 `budget_exceeded/analysis_steps`、空正文和空 SourceMap。完整同请求可返回全部来源。