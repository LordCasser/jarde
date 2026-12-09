# 2026-09-25 独立验收记录

冻结 `SharedTrueShortCircuit.assign(Z)V` 的原 class、JADX 1.5.6、当前 Jarde 完整类各自经 `javac --release 8` 重编，`java -Xverify:all` 两行一致：`left=true,result=true,calls=0`、`left=false,result=true,calls=1`。Jarde 当前源码仅有一次静态 `result` 赋值，`assign` 的全证据报告是 `quality=structured`、`representation=java`、`fallbacks=[]`，source map 覆盖 BCI 0/1/4/7/10/11/14/15。见 [三方对照与实现后 JSON](../../../evidence/java-syntax-2026-09-25/short-circuit-shared-true/analysis.md)。

拒绝边界分成两个可验证控制：[双字段写入](../../../../tests/fixtures/p3-conditional-values/short-circuit-shared-true-controls/README.md)来自 `javac --release 8`；非规范生产者从已有单写入 class 的 BCI 10 `iconst_1` 改为 `iconst_2`，StackMap 仍是 `int`。两者均经 `java -Xverify:all`；后者 JVM `Z` 最低位令左真结果从 true 变 false，恢复 proof 精确拒绝为 `Producer`。fresh recovery 测试核对方法 Fallback、所有必要 BCI 同时出现在引用和 source map、没有结构化字段赋值。旧 shared-false 的非 1/0、独立效果、第二写入与错误字段身份控制继续通过。

架构师独立运行 `cargo test -p jarde-java --lib` 为 161/161、`p3_conditional_values` 为 2/2、`class_source` 为 47/47、CLI `class_source_cli` 为 16/16；重新生成并重编 Base，原/Jarde 仍输出 `observed=captured-value`、`visibleDuringSuper=true`；左假控制原/Jarde仍为 `false-result=false,calls=0` 与 `true-result=true,calls=1`；非规范 `Z` JDK 控制 1/1。`cargo fmt --all -- --check`、`git diff --check`、`openspec validate recover-disjunctive-field-writes --strict --no-interactive` 均通过。严格 `jarde-java` Clippy 被 16 个既存 lint 阻断，详见 [条件字段 change 的门禁记录](../2026-12-05-recover-conditional-field-writes/verification.md)。

两测试 shared-true 正例已通过。GLM 5.4 补齐真实异常边控制：把冻结 AND 类 BCI 1 改为 `ifne 10`，为新分支目标加入 BCI 10 的栈映射帧，保留 `[0,18)→21` 的 `RuntimeException` 表项。补丁类经 `java -Xverify:all` 执行，左假调用 RHS 一次并进入处理器，左真跳过 RHS 并写入 true。根代理独立复跑 `p3_short_circuit_exception_edge` 和 `p3_short_circuit_exception_chain` 共 4 项。公开 Engine 用一次 `jre_region_exception_edge` 引用 BCI 0/1/4/7/10/11/14/15/18，All 另保留处理器和后续返回的来源。BCI 15 的字段 `presented=false` 与正文一致。Grok 4.7 Fast 在同一冻结 class 的 CFG、SSA 和数据上，先验证原 Region 可证明，再只交换外层 `test_edges[0]` 的顺序，保持后继集合。证明精确返回 `ShortCircuitValueRefusal::Test`。根代理独立复跑 `cargo test --locked -p jarde-java --lib shared_true`，6 项通过。测试的是 Region 与解码分支极性的内部契约。`javac --release 8 -g:none` 的 `result = extra ? false : first || second; tail++;` 另验证两测试 shared-true 的真实额外入口。原 class 在 `-Xverify:all` 的八条路径均正确，消费块有三个正常前驱。合同 94 的基线只引用 BCI 21，All 来源缺 BCI 4/5/13/16/17/20。该缺口与 shared-false 对照共用一次 Region 所有权修复。

合同 95 下，根代理在隔离 classpath 中用 `javac --release 8` 重编当前 CLI 产生的完整 `SharedTrueShortCircuit.java`，与冻结原 class 分别用同一 runner 执行 `java -Xverify:all`。两行逐字相同：`left=true,result=true,calls=0` 与 `left=false,result=true,calls=1`。`assign` 仍是 `structured`，无 fallback，来源覆盖物理 BCI 0/1/4/7/10/11/14/15/18。

合同 95 的公开回归 `p3_short_circuit_extra_entry` 将 OR 类、方法及字段改名，在外层测试前插入有可观察效果的字段写入。解码后 `putstatic` 消费点由 21 移至 25，三条独立入边仍汇合，全部 19 个物理指令在一次 `jre_region_short_circuit_value_unproved` 引用及 All source map 中可追。字段 `answer` 保持未呈现。原类八条路径经 `-Xverify:all`，均保留前缀写入、短路值和 `tailCount` 递增。JDK 17、23、27 通过。

三测试 `extra || left || rhs()` 的共享生产者和来源已由[独立归档](../2026-12-05-recover-short-circuit-field-chains/verification.md)验收。
