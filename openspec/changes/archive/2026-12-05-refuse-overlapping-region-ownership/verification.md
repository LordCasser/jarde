# 方法所有权的独立验收

## 当前重叠控制

`p3_region_fallback_origins::dead_instruction_outside_the_canonical_graph_has_its_own_region_quote` 通过公开 Engine 检查冻结的 `Cf03Ambiguous.f(ZII)I`。重复归属触发 `jre_region_ownership_overlap`，一条整方法引用保留所有 18 个可达指令的 BCI 与物理方法身份。不可达 `athrow` 的 BCI 18 独立标为 `jre_region_unaccounted_instruction`。两条引用的来源并集等于公开字节码检查返回的全部 19 个 BCI。默认与 All 证据返回相同正文。Grok 4.7 Fast 另以 `javac --release 8` 编译调用 runner，并用 OpenJDK 23.0.1 `java -Xverify:all` 执行冻结原件。对 gate 的两个值，`(x,y)=(0,0),(0,1),(1,0),(1,1)` 各自返回 100、100、0、200。可达路径没有执行独立引用的 `athrow`。

## 已证明转接的正向控制

[原始调查](../../../evidence/java-syntax-2026-09-25/short-circuit-chain-extra-entry/analysis.md)记录了 `ChainExtraBoundary.assign` 曾产生的实际重复归属。后续转接图证明已使该冻结样本成为正例。当前合同 95 下，CLI 以 All 证据返回 `structured`、零 fallback、完整的 16 个物理 BCI，字段 BCI 30 的 `presented=true` 与正文相符。用 `javac --release 8` 编译完整恢复类和冻结 Runner，再与原 class 分别执行 `java -Xverify:all`，32 行输出逐字一致。历史版本遗漏效果时的输出仍属历史对照。

## 相邻验证

独立执行公开 `p3_region_fallback_origins`、`p3_region_owner_overlap`、`p3_short_circuit_transfer_gateway`、两套短路异常及 `class_source`，启用 JDK 项后合计 129 项通过。Java 库套件通过 871 项、忽略 2 项。`canonical_edge_index_matches_linear_scan_for_all_edge_kinds_and_clone_paths` 核对不同 `jsr` 上下文的 canonical 输入；公开来源套件还验证额度不足不能产出完整恢复。这两项是相邻控制，尚无专门把 `jsr` 同地址的两个路径传入重复归属扫描，或将停止精确注入该扫描的测试。
