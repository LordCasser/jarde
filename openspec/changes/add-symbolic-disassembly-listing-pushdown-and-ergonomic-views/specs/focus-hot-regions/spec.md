## ADDED Requirements

### Requirement: Focus sessions support opt-in same-class edges and external symbol summaries

热区聚焦会话 SHALL 支持显式可选的同类引用边策略（`SameClassRefs`）与外部符号摘要策略（`ExternalSymbols`）。未请求这两项策略时，聚焦闭包与边集 MUST 与既有默认语义一致；启用 `SameClassRefs` 时 SHALL 记录核心类/聚焦方法对自身成员的调用与字段引用边而不触发自循环重复展开；启用 `ExternalSymbols` 时 SHALL 确定性汇总指向快照外部类/成员的引用。热区温命中复用 MUST 分别校验这两项覆盖位，不得以未覆盖对应层的缓存闭包应答启用该策略的请求。

#### Scenario: Self-contained method exposes same-class and external references when opted in

- **WHEN** 调用方聚焦仅调用同类私有辅助方法与 JDK 外部类的目标方法，并启用 `SameClassRefs` 与 `ExternalSymbols`
- **THEN** 闭包返回对应同类自环调用/字段边与指向外部类的符号摘要条目，且结果按确定顺序去重

#### Scenario: Warm region built without opt-in strategies does not satisfy a later opt-in request

- **WHEN** 同一会话先以默认策略聚焦某类建立热区，随后对同一类追加 `SameClassRefs` 或 `ExternalSymbols`
- **THEN** 第二次请求 MUST 不直接复用缺少对应覆盖位的旧闭包，而是补齐同类边或外部符号并返回与冷启动一致的结果
