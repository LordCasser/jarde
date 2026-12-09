# 混合短路值作为调用实参的独立 parity 边界

`call(Z)V` 把 `(a && b()) || c()` 传给 `sink(Z)V`。`javac --release 8 -g:none` 产物 SHA-256 为 `5dbdfc2e66a44bab18c3ab39b824a0173a09cc38fa1bdf33d5ff9fdf04a2eeaa`。Runner 遍历 `a/bValue/cValue` 的八组输入，记录最终字段值以及 `b()`、`c()`、`sink()` 各自调用次数。原 class 与 JADX 1.5.6 的重编完整类均经 `java -Xverify:all`，八行输出逐字一致。临时重编副本去掉了 JADX 生成的 `package defpackage;`。[冻结 Java 8 源码、class 和 Runner](../../../../tests/fixtures/p3-conditional-values/mixed-short-circuit-argument/README.md)

反汇编中的 BCI 1/7/13 三次测试汇入 BCI 16/20 的 `1/0` producer，BCI 21 是唯一 `invokestatic sink:(Z)V`，BCI 24 返回 `void`。该闭合图同时用于混合字段写入和直接返回。字段图验收后，旧版 Jarde 生成 `jre_region_ownership_overlap` 引用，重编后八条路径均为 `sinkCalls=0`，而原件每条路径均为 1。直接返回任务完成后，同一输入仍得到 `fallback/mixed/explanation_only`，引用 BCI `{0,1,4,7,10,13,16,17,20,21,24}`。[混合字段写入](../mixed-short-circuit-field/analysis.md) · [直接返回](../mixed-short-circuit-return/analysis.md)

调用实参任务交付后，`call(Z)V` 为 `structured/java/contains_statements`，正文恰有一次 `sink(...)` 且没有 `@bytecode`。重编完整类经 `java -Xverify:all`，八行输出与冻结原件及 JADX 逐字相同。多参数 `(ZI)V` 与实例 `invokevirtual (Z)V` 近例仍整图拒绝。[可复跑验收](../../../changes/archive/2026-12-05-recover-short-circuit-invocation-arguments/verification.md)
