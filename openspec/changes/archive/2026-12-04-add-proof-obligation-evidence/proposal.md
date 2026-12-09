## Why

恢复结果只公布「呈现了什么」和「拒绝了什么」，不公布「这次运行到底评估了哪些证明义务、哪些成立、哪些被有界前置条件拒绝」。调用方因此无法区分三种情况：某区域根本没有规则候选、候选被证明成立、候选被拒绝。缺少这层只读观察，两个方向的误读都会发生：把没有观察当成证明成功，或把 `Unproved` 当成 `Unprovable`。

## What Changes

- 在恢复证据请求中增加只读的 proof-obligation 观察类别，物化本次运行已经评估过的证明义务记录。
- 每条观察只陈述本次运行的结构化事实：规则与版本、涉及的驱动 BCI、成立或被拒绝、拒绝码与简要原因，并带物理方法身份以区分不同方法/重载上的相同 BCI。
- 观察物化遵守既有证据预算、取消与驱动 BCI 范围契约；选择该类别不改变已提交正文、恢复结果、核心诊断或既有证据记录，不重跑分析，也不授予新的改写权限。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `analysis-contracts`：新增两条 Requirement，规定 proof-obligation 观察类别的只读语义与「未观察 ≠ 证明成功」的读法，以及它在证据预算、取消、驱动 BCI 范围与 `expected_artifact` 下的行为。

选择 `analysis-contracts` 而非 `recovery-validation` 的理由：`recovery-validation` 的 Purpose 是语料、重编译与受控行为对照的质量门槛，而本类别不构成任何质量门槛；它是让调用方正确解释恢复结果来源与覆盖边界的证据平面，与 `analysis-contracts` 的「来源、覆盖边界和终止原因」「独立证据与覆盖维度」直接同属。

## Impact

- `jarde-java` 拥有观察记录、证据选择、实际区域拒绝来源和提交后的证据物化。
- 复用既有规则计划与区域 fallback 结论，不新建 shadow SSA、不重跑证明、不改预算维度定义。
- 不影响 `RECOVERY_SEMANTICS` 账本、Java 8 语法覆盖计数、CLI 输出格式以外的既有 API。

## 未成文/假设

- 「观察类别在 JSON/CLI 面上的字段名与序列化形态」属实现细节，未写成 Requirement；只要求可观察的只读语义。
- 「哪些规则会产生观察」不由本 change 规定：规则集合仍是既有恢复规则的所有者，本 change 只规定观察必须来自本次运行实际评估的义务。
- 「观察条目的数量或稳定顺序」不是外部契约；测试固定了确定性排序辅助，但排序本身未升为 Requirement。
