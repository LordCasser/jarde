## Why

合法的 `PostfixHandlerBoundary.update()` 在异常表跨越后置更新链时由 Region 保守拒绝。旧报告只映射 BCI 0、13，遗漏了 BCI 3 和 6–12 等实际指令起点。来源采集误把 `CanonicalBlock::blocks()` 的原始块起点当成完整指令列表，导致读者无法从拒绝引用定位所覆盖的全部指令。

## What Changes

- 在 Region fallback 的既有来源路径中，以可核对的已解码指令事实列出被拒 canonical 块内的物理指令起点，并保留未覆盖指令的原有来源。
- 对普通块、融合块、克隆与部分解码分别验证范围、去重、顺序、预算和停止语义；不改变 Region 是否拒绝或 Java 语法投影规则。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java8-recovery`: Region 拒绝报告的来源覆盖到已证明属于拒绝范围的物理指令，而非仅覆盖块起点。

## Impact

主要涉及 `jarde-java` 方法构建器的 fallback 来源采集以及公开 Engine 的验收。Region 继续拥有拒绝选择和控制流归属。异常表根策略、`try` 词法归属和后置递增证明各自独立。样本及核对结果见 [验收记录](verification.md)。
