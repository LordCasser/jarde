## 1. 证明与降低

- [x] 1.1 `makeConcatWithConstants` 的配方只含字面量与个数等于栈操作数的 U+0001 时，按配方顺序证明成既有 `+` 的片段序列；字面量按字符串字面量、U+0001 按栈操作数顺序对应，不新增区域或表达式。证据：`tests/recover_indy_string_concat.rs:195-499`（`join`/`plain`/`pairInts`/`arithmeticPrecedence`/`storeLocal`/`withSideEffects` 的精确拼写断言）。
- [x] 1.2 第一个片段不是字符串时仍写出 `"" +`，保住操作数转换；单 `int`/`char` 操作数不得直接返回操作数。证据：`tests/recover_indy_string_concat.rs:360-400`。
- [x] 1.3 无引导参数的 `makeConcat` 按操作数顺序连成同一条 `+`；单引用操作数仍写出 `"" + arg0`。证据：`tests/recover_indy_string_concat.rs:798-931`。
- [x] 1.4 每个片段的 source map 必须覆盖该方法的全部物理 BCI：逐段 origin 的 primary 与 derived 锚点并集不得留下缺口。证据：`tests/recover_indy_string_concat.rs:172-193`、各方法的 `assert_full_source_map_coverage` 调用。

## 2. 拒绝与不变项

- [x] 2.1 真实 `javac` 产出的 U+0002 常量占位配方保持 A04 拒绝：质量不得为 `Structured`，记录未呈现的 `jre_lambda_bootstrap` 拒绝，正文不得含 `->` 或 `::`。证据：`tests/recover_indy_string_concat.rs:617-663`。
- [x] 2.2 手工构造的 Java 11 类文件覆盖四类非法形状（U+0002、引导参数超出配方、占位个数失配、`makeConcat` 带引导参数），全部保持 A04 拒绝且不写成 lambda。证据：`tests/recover_indy_string_concat.rs:933-1060`。
- [x] 2.3 `--release 8` 的 `StringBuilder` 链文本与拼接记录不变：`join` 仍是 `arg0 + "/" + arg1` 且只有一条拼接记录。证据：`tests/recover_indy_string_concat.rs:501-538`。
- [x] 2.4 同一类里的真实 lambda 站点仍是已呈现的 lambda/方法引用，不被拼接恢复吞掉。证据：`tests/recover_indy_string_concat.rs:467-484`。

## 3. 端到端等价

- [x] 3.1 未改 major（>= 55）的现代 `javac` 产物恢复后，整类在隔离目录重编并以 `java -Xverify:all` 运行，输出与原产物逐行相同（含 `null` 实参、混合基本类型、`char[]` 与副作用计数）。证据：`tests/recover_indy_string_concat.rs:310-334`、`:486-498`。
- [x] 3.2 变形验证：改名、改包、改字面量（含 `"`、`\`、U+2603、U+1F600）并位移 BCI 后，恢复文本仍可重编并与原产物运行输出相同。证据：`tests/recover_indy_string_concat.rs:541-615`。
- [x] 3.3 取消门保持不变：预先取消的预算下 `class_source` 以取消结果停止，不声称完成。证据：`tests/recover_indy_string_concat.rs:1082-1118`。

## 4. 交付收尾

- [x] 4.1 在 `java8-recovery` 统一定义 `StringConcatFactory` 的呈现和物理拒绝契约。
- [x] 4.2 阶段验收摘要与对照索引写入 `verification.md`。

## 5. 动态站点重编边界

- [x] 5.1 常量拼接无法保留引用身份时，公开恢复保留带来源的拒绝。覆盖零动态操作数和动态 `String` 字面量。
- [x] 5.2 无法保留对象转换相对于后续动态操作数的求值顺序时，公开恢复保留带来源的拒绝。两种引导方法均覆盖后续调用。
- [x] 5.3 保留一元有缓存的字符串转换在不同源码目标下的引用身份。覆盖一元布尔值、非有限浮点值，以及动态空字符串被重编移除后退化成一元的情况。
- [x] 5.4 引导描述符超过 200 参数槽时保持拒绝。覆盖双槽参数的合法边界及越界链接失败。
- [x] 5.5 根据端到端证据同步净契约并复跑拼接与相关回归。
