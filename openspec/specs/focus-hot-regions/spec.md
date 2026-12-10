# focus-hot-regions Specification

## Purpose

定义面向大型 JVM 产物的有界热区聚焦会话行为契约，规范种子绑定、多方向邻域闭包扩展、容量配额截断与会话内温命中复用以及按需源码恢复的完整性边界，确保温命中绝不把因配额、缩容或预算中断的截断结果伪装为完整闭包。

## Requirements

### Requirement: Hot-region warm reuse honors capacity and pagination completeness

热区聚焦会话在复用先前建立的热区闭包前，SHALL 按方向层核对扩展策略、有效深度以及核心类与边界类容量上限。若先前闭包曾因容量或反向引用分页上限截断，后续要求更大配额或完整反向覆盖时 MUST NOT 复用该截断闭包；若后续请求配额小于既有闭包，会话 MUST NOT 返回超出新配额的缓存集合。

#### Scenario: Increasing core or boundary capacity invalidates a cap-truncated warm region

- **WHEN** 同一会话先以较小的核心类或边界类上限聚焦某种子并丢弃了超额邻居，随后以更大的核心类或边界类上限再次聚焦同一主种子与方向
- **THEN** 第二次请求 MUST 重新扩展并返回与全新会话相同的新配额闭包，不得返回第一次被截断的较小集合

#### Scenario: Shrinking core or boundary capacity obeys the smaller budget without downgrading the warm region

- **WHEN** 同一会话先以较大配额聚焦并建立多类完整闭包，随后以更小的核心类或边界类上限聚焦同一主种子，之后再以原较大配额重复请求
- **THEN** 缩容请求 MUST 重新受限扩展并返回与全新会话一致的受限闭包，且随后的原较大配额请求仍 SHALL 复用原完整闭包

#### Scenario: An untruncated small closure remains reusable under larger capacity

- **WHEN** 某种子在给定方向与深度下的真实全部邻居均已纳入热区且未触及任何容量或分页截断，随后以更大的核心或边界上限再次请求同一方向与深度
- **THEN** 会话 SHALL 允许温命中复用既有完整闭包，且结果与全新会话一致

#### Scenario: Truncated incoming reference scan does not claim complete incoming coverage

- **WHEN** 反向引用扫描因单页条目上限提前停止且仍有未扫描候选
- **THEN** 会话 MUST NOT 将该热区标记为已完成完整反向引用覆盖

### Requirement: Only complete recovery artifacts enter session warm cache

热区会话在执行按需方法恢复或核心类源码恢复时，SHALL 仅缓存自身分析与恢复执行状态均完整的产物，且仅当本轮请求的全部目标均完整恢复后才标记反编译覆盖位。因预算耗尽、超时或取消产生的部分产物 MUST NOT 写入会话复用缓存，后续足额请求 MUST 重新恢复并交付完整源码。

#### Scenario: Budget-interrupted class recovery is not served as complete on retry

- **WHEN** 第一次聚焦并请求类级源码恢复时在紧预算下仅产出部分结果或非完整类报告，随后同一会话在充足预算下重试同一聚焦与恢复请求
- **THEN** 第二次请求 MUST 重新执行源码恢复并交付与全新会话一致的完整类源码与完整执行状态

#### Scenario: Budget-interrupted method recovery reports incomplete status and does not pollute cache

- **WHEN** 第一次聚焦并请求目标方法源码恢复时在紧预算下中断，随后同一会话在充足预算下重试同一方法恢复请求
- **THEN** 第一次请求 MUST 报告非完整执行状态且不得缓存残缺方法产物，第二次请求 MUST 重新恢复并返回与完整直接恢复一致的方法源码与完整状态

### Requirement: Focus sessions support opt-in same-class edges and external symbol summaries

热区聚焦会话 SHALL 支持显式可选的同类引用边策略（`SameClassRefs`）与外部符号摘要策略（`ExternalSymbols`）。未请求这两项策略时，聚焦闭包与边集 MUST 与既有默认语义一致；启用 `SameClassRefs` 时 SHALL 记录核心类/聚焦方法对自身成员的调用与字段引用边而不触发自循环重复展开；启用 `ExternalSymbols` 时 SHALL 确定性汇总指向快照外部类/成员的引用。热区温命中复用 MUST 分别校验这两项覆盖位，不得以未覆盖对应层的缓存闭包应答启用该策略的请求。

#### Scenario: Self-contained method exposes same-class and external references when opted in

- **WHEN** 调用方聚焦仅调用同类私有辅助方法与 JDK 外部类的目标方法，并启用 `SameClassRefs` 与 `ExternalSymbols`
- **THEN** 闭包返回对应同类自环调用/字段边与指向外部类的符号摘要条目，且结果按确定顺序去重

#### Scenario: Warm region built without opt-in strategies does not satisfy a later opt-in request

- **WHEN** 同一会话先以默认策略聚焦某类建立热区，随后对同一类追加 `SameClassRefs` 或 `ExternalSymbols`
- **THEN** 第二次请求 MUST 不直接复用缺少对应覆盖位的旧闭包，而是补齐同类边或外部符号并返回与冷启动一致的结果
