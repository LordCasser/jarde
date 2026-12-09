## ADDED Requirements

### Requirement: Proof-obligation observations explain a run without changing it

恢复证据请求 SHALL 支持一个只读的 proof-obligation 观察类别。选择它 MUST NOT 改变已提交正文、恢复结果、核心诊断或既有证据记录，也 MUST NOT 重跑分析或授予新的改写权限。每条观察 MUST 说明所属规则与版本、涉及的驱动 BCI、该次运行是证明成立还是被有界前置条件拒绝，并 MUST 带物理方法身份以区分不同方法与重载上的相同 BCI。未观察、被驱动范围排除或被预算截断的条目 MUST NOT 被读成证明成功；`Unproved` MUST NOT 被读成该字节码无法用 Java 表达。

#### Scenario: Enabling the category leaves every decision unchanged

- **WHEN** 同一方法分别以仅基础证据、基础证据加该观察类别、基础证据加既有规则明细与该类别、以及全部证据请求恢复
- **THEN** 四种请求的正文、恢复结果、quality、representation、syntax status、content、fallbacks、核心诊断与 artifact 绑定完全相同，既有规则明细记录也相同

#### Scenario: No observation is not a proof

- **WHEN** 某方法没有触发某条规则的候选，或某观察的驱动 BCI 落在请求范围之外
- **THEN** 该规则不产生任何观察记录，调用方 MUST NOT 由此推断该义务已被证明；只有实际评估并成立的义务才产出证明成立记录

#### Scenario: A declined candidate is this run's bounded conclusion

- **WHEN** 一个拼接引导站点因配方前置条件不满足而被保守拒绝
- **THEN** 该站点产出一条被拒绝的观察，带拒绝码与简要原因，且不呈现为 lambda；该记录只说明本次运行未接纳，MUST NOT 被读成该区域无法用 Java 表达

#### Scenario: Region fallback keeps the ownership of its rejection

- **WHEN** 区域或其子区域因已登记规则的前置条件失败而被拒绝，或仅因区域遍历发现的结构缺口退回
- **THEN** 前者的观察 MUST 使用实际拒绝的规则、版本与驱动位置；后者 MUST 保留原有退回证据，且不产生带规则名的证明义务观察

#### Scenario: Identical BCIs keep distinct physical identities

- **WHEN** 两个不同方法或两个重载在同一 BCI 上各有一条观察
- **THEN** 两条观察的驱动 BCI 相同但物理方法身份不同，按 BCI 聚合它们不是同一义务

### Requirement: Proof-obligation materialization obeys the evidence budget and range contract

观察物化 MUST 遵守既有证据预算、取消与驱动范围契约：整方法级观察在请求该类别时总被选择，带位置观察仅在其任一驱动 BCI 落在请求的 `[start, end)` 内时被选择。每条观察 MUST 在构造前计入既有 IR 计费维度；预算耗尽或取消 MUST 截断为 `Partial { delivered }` 或未执行，保留已提交正文并原样报告停止原因，MUST NOT 发布半个观察或伪称完成。请求携带 `expected_artifact` 时，观察选择 MUST NOT 改写 artifact 一致性结论。

#### Scenario: Driver range excludes positioned observations only

- **WHEN** 以单 BCI 范围 `[0, 1)` 请求一个在 BCI 1 处有字段读取观察的方法
- **THEN** 该字段观察被排除，整方法级观察仍被选择，类别状态仍为完成

#### Scenario: A tight budget truncates honestly

- **WHEN** IR 维度预算只够在正文提交后再构造一条观察
- **THEN** 类别状态为 `Partial { delivered: 1 }`，只发布一条观察，正文与基准运行完全相同，execution 与诊断如实报告预算停止

#### Scenario: Tight budget preserves the available source map

- **WHEN** 同一方法以相同 IR 预算分别请求源映射，以及源映射加观察类别
- **THEN** 两次请求的源映射及其完成状态 MUST 相同；新增观察使用原有证据交付后的剩余预算，未完成时报告停止

#### Scenario: Cancellation publishes no observations

- **WHEN** 恢复以已取消的预算请求该观察类别
- **THEN** 操作干净停止且不声称完成，不发布任何观察记录，也不回退成成功的空正文

#### Scenario: Expected artifact agreement is untouched

- **WHEN** 请求同时携带已提交产物的 `expected_artifact` 与观察类别
- **THEN** artifact 一致性结论保持与不带该类别时相同，观察只附加解释
