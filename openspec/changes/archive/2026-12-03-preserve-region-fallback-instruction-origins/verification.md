# Region 拒绝物理来源验收（2026-12-03）

验收覆盖普通块、融合块、`jsr` 克隆、不可达与部分解码。公开 Engine 的普通和完整证据请求共用同一恢复路径。以下检查分别核对每条拒绝引用的物理指令起点及实际发布的来源，避免把其他引用、操作数字节或未解码尾部算进去。

## Handler boundary 与相邻回归复跑

冻结的 `PostfixHandlerBoundary` 原 class 与 JADX 1.5.6 的完整源码对照通过。后者由 Corretto 8 在隔离目录重编，两条腿均以 `java -Xverify:all` 运行，标准输出均为 `escaped=IllegalArgumentException` 和 `calls=2`。Jarde 继续按预期给出带来源的拒绝引用。公共 Engine 的 `p3_postfix_handler_boundary`、`p3_region_fallback_origins`、`p3_region_owner_overlap` 共 4 项复跑通过。当前 `ChainExtraBoundary.assign` 的额外入口已进入结构化字段链。公开 CLI 仍覆盖包括 BCI 8、26、29 在内的全部 16 个指令起点，且没有 fallback 代码。该用例用于相邻回归。

## 融合节点

冻结 `FinallyOnce.escaping()V` 的 BCI 6 跳到 BCI 13，形成一个包含两条原始块路径的融合节点。该节点的 `jre_guard_finally_copy` 引用与来源段均精确列出 `6, 13, 14, 17, 20, 21, 23, 26`，排除数值区间内独立块的 BCI 9、10。来源锚点都指向同一物理方法。默认/all 正文一致，默认未物化来源表。`p3_finally_straight` 和 `p3_shared_catchall_finally` 共 11 项通过。独立块是否由其它路径给出来源属于另一个所有权问题。

## 部分解码

内存中将 `PostfixHandlerBoundary.update()I` 的 BCI 14 换成未定义操作码时，Reader 以 `classfile_instruction_decode` 停在 14，仍能发布截至 BCI 13 的可靠前缀。公开 Engine 在默认和完整模式下输出同一正文和拒绝理由。完整证据中的两条引用及其来源分别是 `0, 3, 6, 7, 8, 9, 10, 11, 12` 和 `13`。把同一损坏提前至 handler 入口 BCI 13 时，公开报告以 `IrTableMissing { table: "canonical" }` 停止，正文、拒绝引用和来源表均为空。`p3_postfix_handler_boundary` 3 项通过。来源的完整状态只针对实际发布的前缀引用。

## 不可达指令与独立拒绝

`p3_method_ir` 6 项通过。测试在现有 `SwitchLoopJsrClone` 的 Code 末尾追加一段与入口无连边的 `jsr`。公开 Method IR 将 `(71, [])`、`(74, [])`、`(76, [71])` 发布为不可达 canonical 节点。对应的 BCI 71、74、75、76、77 均不进入可达引用，`jre_region_irreducible` 和原来 24 个来源保持不变。相同变体经 Corretto 8 的 `java -Xverify:all` 执行原驱动，仍输出 `run(0)=0` 与 `run(3)=12`。

`Cf03Ambiguous.f(ZII)I` 的 BCI 18 不属于任何 canonical 节点。公开报告的所有权冲突引用精确覆盖其余 18 个指令起点，独立的 `jre_region_unaccounted_instruction` 引用及来源只覆盖 18。两条引用的来源并集等于 Reader 解码的 19 个物理指令起点，默认/all 正文一致。`p3_region_fallback_origins` 与 `p3_region_owner_overlap` 共 4 项通过。

## `jsr` 克隆来源回归

冻结 `SwitchLoopJsrClone.run(I)I` 的不可约 Region 经公共 Engine 产生 `jre_region_irreducible` 引用。引用序列和源锚均精确覆盖独立 reader 解码的 24 个物理指令起点。两个 canonical 克隆共享的 BCI 只出现一次，锚点均归同一物理方法。默认及完整证据正文一致，默认未物化来源表。`cargo test --offline --locked -p jarde --features test-support --test p3_accessor_edges switch_loop_jsr_clone_fallback_quotes_every_physical_instruction_once -- --exact --test-threads=1` 通过。该回归覆盖正常预算的克隆样本。`preserve_region_fallback_instruction_origins_source_map_budget` 用同一方法的默认 `IrItems` 实测消耗限定公开证据重放。取得 `Partial` 和 `IrItems` 耗尽，正文、结果状态及拒绝理由保持一致，来源表为空且未标记为完整。充足预算仅为唯一引用段多支付一个 `IrItems`，随后得到完整的 24 个来源。该测试定位在来源发布阶段。

逐条采集用例以同一公开请求的完整 `AnalysisSteps` 为基线，分别减 6 和减 5。在 BCI 63 与 66 各拒绝 1 个分析步，报告 `Stopped`/`NotProduced`，没有正文或来源表。该用例与来源发布用例分别验证正文提交前后的停止结果。预先取消同一公开请求并显式请求 SourceMap 时，执行报告保留 `Cancelled`，正文与来源表为空。采集每条 BCI 前轮询同一取消令牌，采集中途取消没有确定性端到端测试。

## 门禁范围

最终一次运行覆盖 `p3_accessor_edges`、`p3_method_ir`、`p3_postfix_handler_boundary`、`p3_region_fallback_origins`、`p3_region_owner_overlap`、`p3_finally_straight`、`p3_shared_catchall_finally` 和相邻 `p3_twr_lead_sequence`，共 40 项通过。定向严格 Clippy 报告工作区已有的 lambda helper `unnecessary_lazy_evaluations`、整数 switch `useless_conversion` 和 `SealedSource` 的 `result_large_err`。仅在命令行临时排除这三项后，五个新增回归所在测试目标通过定向 Clippy，仓库门禁配置未变。本轮未运行全量 Cargo 测试。
