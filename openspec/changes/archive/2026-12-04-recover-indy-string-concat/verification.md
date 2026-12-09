# 2c.22 / JV-C.2 阶段验收摘要与对照索引

本文件记录 `recover-indy-string-concat` 的验收摘要与复现依据。可观察契约见本变更的 `specs/java8-recovery/spec.md`。

## 1. 验收口径

一个 indy 拼接站点的验收要求同时成立：恢复文本使用既有 `+` 表达该拼接、逐片段转换与分组正确、source map 覆盖该方法的全部物理 BCI、整类重编后在真实 JVM 上 `-Xverify:all` 运行输出与原产物逐行相同。无法证明的配方必须保持 A04 拒绝且不呈现为 lambda；提高通过率不能替代拒绝正确性。

## 2. 结论摘要

| 维度 | 结论 |
| --- | --- |
| `makeConcatWithConstants` 主路径 | 配方只含字面量与按序 U+0001 时呈现为既有 `+`；第一个片段非字符串时保留 `"" +` |
| 单引用操作数 | `String`/`char` 操作数仍写 `"" + arg0`，不折叠为直接返回（`null` 语义保持） |
| `makeConcat` | 无引导参数时按操作数顺序连成一条 `+`，含单引用操作数的转换形态 |
| A04 拒绝 | U+0002 常量占位、引导参数超出配方、占位个数失配、`makeConcat` 带引导参数四类均保持拒绝且不写成 lambda |
| `--release 8` | `StringBuilder` 链文本与拼接记录不变 |
| 真实 lambda 站点 | 同类中的 lambda 仍呈现为 lambda/方法引用，未被拼接恢复吞掉 |
| source map | 方法内每个物理 BCI 都被某段的 primary 或 derived 锚点覆盖，无缺口 |
| 端到端等价 | 未改 major 的现代产物与手工 Java 11 类文件均可整类重编并以 `-Xverify:all` 运行，输出与原产物一致 |
| 变形 | 改名、改包、改字面量（含 `"`、`\`、U+2603、U+1F600）与位移后仍成立 |
| 取消 | 预先取消的预算干净停止，不声称完成 |

## 3. 对照索引（验收点 → 证据位置）

| 验收点 | 证据位置 |
| --- | --- |
| 现代 `javac` 产物的 major 版本未被改动 | `tests/recover_indy_string_concat.rs:315-323` |
| `join`/`plain`/`pairInts`/`storeLocal`/`withSideEffects` 精确拼写 | `tests/recover_indy_string_concat.rs:336-465` |
| 单 `int`/`String`/`char` 操作数写 `"" + arg0` | `tests/recover_indy_string_concat.rs:360-400` |
| 算术优先分组 `"" + (arg0 + arg1) + "!"` | `tests/recover_indy_string_concat.rs:424-434` |
| 同类 lambda 站点不受影响 | `tests/recover_indy_string_concat.rs:467-484` |
| 整类重编 + 运行对照 | `tests/recover_indy_string_concat.rs:486-498` |
| `--release 8` 链不变 | `tests/recover_indy_string_concat.rs:501-538` |
| 变形与 Unicode 字面量 | `tests/recover_indy_string_concat.rs:541-615` |
| 真实 `javac` U+0002 拒绝 | `tests/recover_indy_string_concat.rs:617-663` |
| `makeConcat` 路径与运行对照 | `tests/recover_indy_string_concat.rs:798-931` |
| 四类非法形状保持拒绝 | `tests/recover_indy_string_concat.rs:933-1080` |
| 取消门 | `tests/recover_indy_string_concat.rs:1082-1118` |
| source map 全覆盖检查 | `tests/recover_indy_string_concat.rs:172-193` |

## 4. 覆盖限制

- 只覆盖 `java/lang/invoke/StringConcatFactory` 的两个引导方法；其他引导方法不在本 change 范围。
- 只覆盖 `--release 8` 的 `StringBuilder`/`StringBuffer` 链作为不变项，不重新论证该链的拼接契约。
- 使用 OpenJDK 23.0.1 执行 `cargo test --offline --locked -p jarde --test recover_indy_string_concat -- --test-threads=1`，现有 6 项公开测试均通过。

## 当前反例

- 61.0 `FreshText` 含两个真实可执行站点。`only` 将 `ldc "left"` 交给单 `String` 参数的 `makeConcatWithConstants`，`zero` 使用零参数与字面配方 `left`。公开 `class-source` 发射 `"" + "left"` 和 `"left"`。原件两次调用之间以及对同值字面量的四项引用相等检查均为 `false`，完整输出经 `javac --release 17` 重编后均为 `true`。两组均用 `java -Xverify:all`。
- 真 javac 23 `--release 17` 生成的一元 `boolean` 拼接，在 Java 17、23、27 运行时返回 `"true"` / `"false"` 字面量的同一引用。公开入口目前在目标 8 和 17 都发射 `"" + arg0`，按各自目标重编后，17 保留上述身份，8 的 `StringBuilder` 每次生成新引用。一元 `float` 和 `double` 的 NaN 也重现引用身份差异，`int`、`long` 和 `char` 的对照值无此差异。另有手工类把 `boolean` 与一个动态空 `String` 传给同一站点，原件返回新引用。公开输出 `"" + arg0 + ""` 用 `--release 17` 重编时，javac 去除空串并改成一元布尔转换，导致生成相同的缓存引用。这些都是与编译期常量折叠不同的重编边界。
- Grok 4.7 Fast 生成 55.0 `IndyOrder`。对象参数和 `Side.hit()` 的返回值共同进入两个合法 `StringConcatFactory` 引导。原件的两条路径均产生事件 `side;toString;` 和结果 `WS`，公开恢复后的完整源码重编则产生 `toString;side;`，返回值仍为 `WS`。这个反例适用于无引导参数的 `makeConcat` 和配方为两个动态占位符的 `makeConcatWithConstants`。
- GLM-5.4 用现代 `javac` 原生及 `--release 17`、release 8 的旧拼接链，以及动态描述符直接使用 `char[]` 与 `Object[]` 的手工类，独立核对数组转换。四组公开整类源码重编后，屏蔽数组引用哈希的输出均与原件一致。对照验证了 `null` 的转换及 `String.valueOf(Object)` 与 `String.valueOf(char[])` 的重载区别。
- 61.0 `WideSlots` 对同一长整型参数分别做 100 与 101 次加载。原件的 200 槽 `makeConcat` 返回长度 100，202 槽在 JVM 抛 `BootstrapMethodError`；公开恢复重编后，后一方法改为正常返回长度 101。`StringConcatFactory` 的 200 槽限制按参数槽宽计算。

## 修复验收

Astra 将常量折叠判定放在动态参数降低及类型转换之后。只有实际源码至少有一个可证明的运行时操作数时，才进入拼接呈现。公开回归在旧实现上失败，修复后零动态参数与单 `String` 字面量均明确拒绝，并映射全部原始物理指令。既有运行时 `String` 单操作数仍可整类重编。OpenJDK 23 下该专项 7 项通过。

Luna 在引导描述符验证中实现实际槽宽计数。底层拼接 5 项通过。独立公开 CLI 在源码目标 8、17、21 下都接纳 200 槽，并以带来源的 A04 拒绝 201 槽的 `makeConcatWithConstants` 和 202 槽的 `makeConcat`。原件在 JDK 17 与 23 上均于超限处抛出 `BootstrapMethodError`。从公开报告重编已接受的 200 槽方法，JDK 23 输出与原方法一致。

Astra 在表达式降低时检查转换与剩余求值能否交换。两种引导在后续调用或可能抛异常的数组读取前会拒绝提前转换，公开映射保留全部物理来源。Luna 复核并补齐一维 `Object[]` 取元素的判据，真实数组仍可与后续调用一起呈现。原始 class 通过 `-Xverify:all`，正例经完整重编运行一致，相关专项 8 项通过。

Astra 按源码目标和实际表达式验证一元缓存转换。目标 8 拒绝现代的一元布尔与浮点，目标 17 整类重编保持布尔、NaN、无穷值、有限值的引用比较。手工布尔加空串站点在目标 17 拒绝，在目标 8 输出重编后仍生成新字符串。非空配方和第二个运行时操作数继续呈现。负例的物理映射包括实际 indy 及输入依赖。恢复语义版本为 92。

最终 CLI 在同一运行时定义下分别验证四个源码目标。7/8 拒绝一元布尔，17/21 的完整源码以对应版本重编，并在 JDK 23 与 27 上保持原件四项布尔引用比较；两个现代目标都拒绝动态空串被消除的站点。8/17/21 的常量折叠与两种引导的求值顺序负例都明确拒绝，后者的方法映射包含全部四条原始指令。

最终离线锁定构建及定向测试全部通过。`recover_indy_string_concat` 10 项，相邻拼接、源码目标、证明观察与组合查询 38 项，显式运行原标记忽略的双 JDK 重编用例 1 项，`jarde-java` 底层拼接 5 项。公开 CLI 的源码目标与 JVM 对照另如上所列。
