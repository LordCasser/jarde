## 1. 证据类别与记录模型

- [x] 1.1 在恢复证据选择中新增只读的 proof-obligation 观察类别，并让统一的选择/计数路径覆盖它，不新增分支式的第二套调度。证据：`crates/jarde-java/src/evidence.rs:157`、`:168`、`:187`、`:207`。
- [x] 1.2 观察记录公开：物理方法身份、规则与版本、主驱动 BCI（整方法级判定为无）、全部相关驱动 BCI、成立/被拒绝、拒绝码与原因。证据：`crates/jarde-java/src/proof_obligation.rs:29-59`。
- [x] 1.3 观察只从本次运行已决定的规则计划与区域 fallback 结论派生，不重跑分析、不新增改写权限、不改已提交正文与核心诊断。证据：`crates/jarde-java/src/proof_obligation.rs:1-20`（模块契约）。

## 2. 只读性与读法

- [x] 2.1 打开与关闭该类别（以及是否同时请求既有规则明细）时，正文、outcome、quality、representation、syntax status、content、fallbacks、核心诊断与 artifact 绑定完全一致，既有规则明细记录也一致。证据：`tests/jvd_proof_obligations.rs:229-341`。
- [x] 2.2 未触发规则的候选不产生记录：无候选的方法不得为任何规则伪造观察。证据：`tests/jvd_proof_obligations.rs:350-376`。
- [x] 2.3 被拒绝的候选产生 `Unproved` 观察并带拒绝码（如拼接引导的 A04 拒绝），成立者不带拒绝码。证据：`tests/jvd_proof_obligations.rs:381-436`。
- [x] 2.4 相同 BCI 在不同方法、不同重载上带不同物理方法身份，不得按 BCI 聚合。证据：`tests/jvd_proof_obligations.rs:437-521`。

## 3. 范围、预算与取消

- [x] 3.1 驱动 BCI 范围选择：带位置观察仅在其任一驱动 BCI 落在 `[start, end)` 时被选中，整方法级观察总被选中，状态仍为完成。证据：`tests/jvd_proof_obligations.rs:523-550`、`crates/jarde-java/src/proof_obligation.rs:106-113`。
- [x] 3.2 每条记录在构造前计入既有 IR 计费维度；紧预算得到 `Partial { delivered: 1 }`、只发布 1 条记录、正文与基准相同、execution 与诊断原样报告预算停止。证据：`tests/jvd_proof_obligations.rs:552-645`。
- [x] 3.3 预先取消干净停止，不发布观察，不声称完成。证据：`tests/jvd_proof_obligations.rs:646-669`。
- [x] 3.4 带 `expected_artifact` 时观察选择不改写 artifact 一致性结论（仍为 Agreed）。证据：`tests/jvd_proof_obligations.rs:577-594`。

## 4. 与既有证据模型的一致性

- [x] 4.1 该类别纳入既有证据类别枚举与可选记录计数，且状态与记录数一致（未请求/未执行则记录为空，`Partial { delivered }` 则记录数等于 delivered）。证据：`tests/d1_evidence_selection.rs:183-206`、`:214-226`。
- [x] 4.2 与 artifact 绑定的交互沿用既有契约：开启该类别不改变绑定，带 `expected_artifact` 时一致性仍为 Agreed，不新增绑定语义。证据：`tests/jvd_proof_obligations.rs:208`、`:303-310`、`:577-594`。
- [x] 4.3 语义对照把观察记录按值投影比较，不改变对照结论。证据：`tests/d5_semantic_comparison.rs:496-500`。

## 5. 交付收尾

- [x] 5.1 不动 Java 8 语法覆盖账本与 `RECOVERY_SEMANTICS` 计数；不新增预算维度。
- [x] 5.2 阶段验收摘要与对照索引写入 `verification.md`。
- [x] 5.3 公开恢复在紧共享预算下增加证明义务时，保持已有 `SourceMap` 的交付前缀，额外观察如实截断。
- [x] 5.4 区域拒绝的观察继承实际评估者和驱动位置，无登记规则的遍历缺口仅在原有证据中交付。
