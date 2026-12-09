# JV-D 阶段验收摘要与对照索引

本文件记录 `add-proof-obligation-evidence` 的验收结论摘要，仅供审计与追溯；可观察契约写在 `specs/analysis-contracts/spec.md`。

## 1. 验收口径

只读观察的验收要同时成立三件事：**开启与关闭不改变任何决策**（正文、outcome、quality、representation、syntax status、content、fallbacks、核心诊断、既有规则明细、artifact 绑定全部相同）；**观察只来自本次运行实际评估的义务**（未触发的规则不产生记录，拒绝产生带拒绝码的记录）；**物化遵守既有预算、取消与范围契约**（紧预算截断为 `Partial { delivered }` 且保留完整正文，取消不发布观察）。

## 2. 结论摘要

| 维度 | 结论 |
| --- | --- |
| 只读性 | 四种证据选择组合下正文与全部核心平面一致，既有规则明细记录也一致 |
| 来源 | 观察派生于本次运行已决定的规则计划与区域 fallback，不重跑分析、不新增权限 |
| 未观察 | 未触发规则的候选不产生记录；`NotRequested`/`NotPerformed` 状态对应零记录 |
| 拒绝 | 被拒绝的候选产出 `Unproved` 记录并带拒绝码与原因，成立者无拒绝码 |
| 物理身份 | 相同 BCI 在不同方法/重载上带不同物理方法身份 |
| 范围 | 带位置观察按 `[start, end)` 选择，整方法级观察总被选择 |
| 预算 | 每条记录构造前计入 IR 维度；紧预算得 `Partial { delivered: 1 }`，正文不变，停止如实报告 |
| 取消 | 干净停止，不发布观察 |
| 期望产物 | `expected_artifact` 一致性结论不受观察影响 |

## 3. 对照索引（验收点 → 证据位置）

| 验收点 | 证据位置 |
| --- | --- |
| 类别在证据选择中的定义与名称/序号 | `crates/jarde-java/src/evidence.rs:157`、`:168`、`:187`、`:207` |
| 公开观察记录字段 | `crates/jarde-java/src/proof_obligation.rs:29-59` |
| 范围选择与排序键 | `crates/jarde-java/src/proof_obligation.rs:106-137` |
| 构造前计费 | `crates/jarde-java/src/proof_obligation.rs:134-145` |
| 开关不改变决策 | `tests/jvd_proof_obligations.rs:229-341` |
| 未观察不伪造记录 | `tests/jvd_proof_obligations.rs:350-376` |
| 拒绝产出 `Unproved` | `tests/jvd_proof_obligations.rs:381-436` |
| 同 BCI 不同物理身份 | `tests/jvd_proof_obligations.rs:437-521` |
| 驱动 BCI 范围 | `tests/jvd_proof_obligations.rs:523-550` |
| 紧预算截断 | `tests/jvd_proof_obligations.rs:552-645` |
| 取消 | `tests/jvd_proof_obligations.rs:646-670` |
| 期望产物一致性 | `tests/jvd_proof_obligations.rs:577-594` |
| 状态与记录数一致 | `tests/d1_evidence_selection.rs:183-206`、`:214-226` |
| 语义对照投影 | `tests/d5_semantic_comparison.rs:496-500` |

## 4. 覆盖限制

- 不规定哪些规则必须产生观察；规则集合仍由既有恢复实现拥有，本 change 只约束观察的来源与语义。
- 观察的序列化字段布局与 CLI 呈现不是本 change 的契约；只要求只读语义与状态/记录一致性。
- 整方法与物理 BCI 是观察的定位粒度。同一方法内的多个规范化 `jsr` 副本可共享原始 BCI。不同物理定义、方法或重载的身份分别保存。

## 5. 本轮复核与回归

JDK 23.0.1 下运行 `cargo test --offline --locked -p jarde --features test-support` 并显式选择 `jvd_proof_obligations`、`d1_evidence_selection`、`d3_artifact_binding`、`d5_semantic_comparison`、`p3_guard`、`p3_region_fallback_origins` 和 `s60_composite_query_pipeline`。七个目标共 56 项通过，默认忽略的一个 D5 JDK 测试单独运行，其既有失败见下文。公开 CLI 重建后，通过 IR 上限 136 和 135 分别对照完整 5 段与部分 4 段映射。不可约和 `jsr` 的退回信息保留，两个有主的拒绝各按实际 BCI 15 和 21 选中。

- **共享预算。** 公开 Engine 从完整 SourceMap 请求实测精确预算。旧实现加选观察后，映射从 `Complete` 变成 `Partial { delivered: 14 }`。观察改为使用既有证据交付后的余额。修复后的定额请求保持完整映射、正文和产物绑定，由观察类别与执行状态报告未完成。D1 的既有用例显式选择原有类别，仍验证 SourceMap 自身的非空截断前缀。独立公开 CLI 的旧实现对 `RefusedCast.chainCast` 使用 `ir_items=136` 时，映射从 5 段降到 2 段。
- **区域拒绝归因。** 公开 CLI 的旧实现把 `jre_region_irreducible`（同次 RegionDetails 的规则为空）归为 `straight@1`。JDK 23.0.1 以 `-Xverify:all` 独立加载该类。新公开 Engine 回归检查不可约退回留在正文、区域明细和诊断中，观察只引用有主拒绝。另用真实 `javac --release 8` 编译嵌套循环，旧实现把 `loop@1` 在 BCI 21 的前置条件拒绝归给父 `if@1` 的 BCI 0。新回归要求 `loop@1`、`Unproved`、实际拒绝码及 BCI 21，并分别测试实际拒绝范围与父范围。
- **物理身份与范围。** GLM-5.4 用真实 `javac --release 8` 编译两个包中的同名方法并打包。两条 field 观察均在 BCI 1，分别指向各自的归档条目。`[0,1)` 留下整方法级声明，`[0,2)` 因右边界不在当前方法的指令起点而被拒绝。
- **受控 JVM 对照。** 用公开 CLI 在有无观察下各恢复 `RefusedCast.chainCast`，比较正文、映射、绑定和核心诊断。JDK 23.0.1 `javac --release 8` 生成逐字节一致的回放类，`java -Xverify:all` 对照原方法，四种结果均吻合：字符串 `chained`、`null`、`ClassCastException`、`NullPointerException`。这是方法级对照，共享受控字段载体与类初始化辅助代码。
- **既有测试债务。** `d5_semantic_comparison` 的 ignored JDK 套件在修复前就因 `chainCast` 的旧 `compiles: false` 表项失败，两个选择实际上都编译通过。活动变更 `recover-enclosing-named-catch` 的验收记录也列出该既有失败。本次保留旧表，并单独记录上面的直接行为证据。
- **相邻物理读取边界。** GLM-5.4 同时碰到两个同名 JAR 条目的物理定向请求无法进入方法体。我以 `list-classes` 返回的 ordinal 0 与 1 分别构造 `recover --method` 再验证，两者都停止于 canonical IR 缺失，`method_bodies=0`，无观察记录。此项只验证了读取停止和无错误附着，根因留给方法物理定位单独排查。
