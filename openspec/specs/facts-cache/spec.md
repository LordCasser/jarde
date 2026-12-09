# facts-cache Specification

## Purpose
为已证明有收益的 facts cache 或索引提供明确身份与失效边界，使缓存只加速读取而不改变结构、解析、恢复和降级结果。

## Requirements

### Requirement: Complete cache identity and invalidation

任何缓存或索引条目 SHALL 按所在缓存层（CP/Header、定义读取、X1、resolution、IR/source）完整绑定其实际依赖的内容摘要、物理位置或语义版本；物理 origin SHALL 在返回时单独绑定，输入或语义依赖变化时 MUST 失效。

#### Scenario: 分层缓存键与失效边界完整契约

- **WHEN** 各层物理事实或解析缓存写入、命中与失效校验
- **THEN** 系统 MUST 满足以下完整契约：

任何 cache/index entry SHALL 按所在缓存层绑定其实际依赖的语义维度：CP/Header 使用 class 内容摘要、parser/registry 版本和 parse policy；**定义读取层**使用不可变 snapshot、完整物理位置（origin chain 与 ordinal）、内容 digest、声明 length、变体（multi-release 选择结果）与读取 schema 版本，并记录当时完成的校验（CRC/size/span）；X1 使用 class/resource 摘要与 consumer/scanner schema；resolution 再加入 symbol/source context、view/domain/platform/dependency snapshot；IR/source 按需增加方法内容、analysis/recovery 版本、依赖事实、output level 与命名配置。物理 origin 在返回结果时单独绑定，MUST 不因内容缓存共享而合并；不完整结果不得覆盖完整项。输入或语义依赖改变时 MUST 失效或返回不命中。

#### Scenario: Dependency becomes available

- **WHEN** 缺失依赖导致的 negative/partial cache entry 之后补齐 Header provider
- **THEN** 旧 entry 不得覆盖新的可解析结果，系统必须重新查询或明确使用不同 key

#### Scenario: Runtime profile changes

- **WHEN** 同一物理 artifact 以另一个 RuntimeProfile 或 output level 查询
- **THEN** 不复用会改变选择/语法的旧 entry，结果携带新的 view/output key

#### Scenario: Cache key follows layer dependencies

- **WHEN** 同一 snapshot 的原始 CP/Header/X1 查询与 resolution、IR 或 source 查询分别建立缓存
- **THEN** 原始层 key 不因无关 RuntimeProfile、output level 或 recovery 变化而失效；resolution/IR/source 层按各自实际依赖加入 RuntimeView、platform、registry、IR 或 recovery 上下文

#### Scenario: A read is reused only under its own identity

- **WHEN** 同一物理位置在不同 snapshot、不同变体选择或不同读取 schema 下被再次请求
- **THEN** 定义读取层 MUST 不命中，除非上述每一维度都与保留时逐项相同；MUST NOT 只按位置或只按内容摘要作答

### Requirement: Cache is optional and transparent

cache/index 不得成为正确性前置条件；关闭、损坏或版本不兼容时系统 SHALL 在剩余预算内回退到同一语义的直接扫描，并报告 cache 状态。请求已取消或预算耗尽时 MUST 返回终止状态，不得重置预算重跑，也不得伪造 Complete。

#### Scenario: Corrupt cache entry

- **WHEN** cache entry 校验失败或格式版本未知
- **THEN** 丢弃该 entry 并在剩余预算内执行直接路径；相同配置的完整执行与无缓存路径语义一致，无法完整执行时返回 Partial（验收 A15）

#### Scenario: Index candidate requires verification

- **WHEN** 索引只提供潜在 candidate 而未证明 consumer/definition 关系
- **THEN** 查询仍需经过结构 consumer/解析验证，不把索引命中直接作为 XRef 事实（验收 A01）

#### Scenario: Cancelled or exhausted execution cannot reset the budget

- **WHEN** 直接路径或加速路径已经取消或耗尽预算
- **THEN** 系统返回已处理范围和终止原因；禁用或损坏缓存可在剩余预算内有界回退，取消或预算耗尽不得重置预算并自动重跑

### Requirement: Verified container facts are reusable within explicit bounds

系统 SHALL 支持显式启用的内存 container facts 复用，绑定不可变 snapshot、完整物理 container origin 和解析/验证版本。仅完整、已验证事实可作为完整目录发布；MUST 保留同 raw name 的全部物理 entries 及稳定顺序。关闭复用时仍可执行相同语义的直接路径。保留事实与 backing 的总量 SHALL 同时受显式 entry 数与 retained-byte 上限约束，并报告命中、驻留权重及容量拒绝；容量不足不改变分析语义。共享 store 中的 container、definition-read 与 CP/Header 已保留条目 MUST 全部计入同一总 entry 上限，与插入顺序无关。失效移除条目时 SHALL 同步扣减该 store 持有的权重，不把其他请求仍持有的引用声称为已释放内存。

#### Scenario: Different methods reuse the same container

- **WHEN** 同一 snapshot/container 的完整目录与 backing 已保留，后续足额请求访问其中另一个方法
- **THEN** 后续请求复用目录与 nested backing，不重新解析整个目录或重复解压已保留父容器，不因查名遍历或复制全部目录；只处理查询实际需要的候选和方法

#### Scenario: Duplicate physical entries survive reuse

- **WHEN** 同一查名位置含两个 raw name 相同、内容也相同的 entries
- **THEN** direct 和 warm 均保留各自 ordinal/origin，仍返回该位置的 Ambiguous，不按名字或内容摘要合并

#### Scenario: Snapshot or validation identity changes

- **WHEN** 输入内容、origin chain 或解析/验证版本改变
- **THEN** 旧目录/locator 不作为新输入的权威事实，系统重新验证或明确返回不命中

#### Scenario: Retained capacity is insufficient

- **WHEN** 新完整事实超过单项可容纳范围或剩余 retained-byte/entry 容量
- **THEN** 报告容量拒绝，当前请求继续消费已取得事实而不重做扫描；后续请求可在剩余预算内走直接路径，保留量不越限

#### Scenario: Partial construction and release

- **WHEN** container 构造中途停止，或持有复用事实的最后一个使用者释放该缓存
- **THEN** 未完成事实不冒充完整项；无使用者的保留 backing 与目录引用被释放，不能由隐式全局 store 无限保留

#### Scenario: Clearing retention preserves live request references

- **WHEN** store 被清空或释放，而活动请求仍持有已验证目录或 backing 的有效引用
- **THEN** 只释放 store 的持有关系，活动引用继续有效并允许该请求在自身剩余预算内消费事实；不得因此重建、悬挂或错误终止，不把仍被活动请求持有的内存报告为已经释放

#### Scenario: Mixed retained layers share one entry allowance

- **WHEN** entry 上限为二，store 已保留一个 container 和一个 definition-read，后续得到完整 CP/Header 事实；或同样三类事实以其他顺序到达
- **THEN** 第三个新条目被拒绝保留，总条目数仍为二，报告 entry 容量拒绝而非字节容量拒绝，当前请求仍可消费已取得的完整事实

#### Scenario: Incompatible facts release their store weight

- **WHEN** store 的 CP/Header 项因 format、registry 或 product 不兼容被丢弃，随后相同容量下完成一次兼容解析
- **THEN** store 的总条目及 retained-byte 权重只包含仍保留项；兼容结果可以再次保留，不因被移除项的旧权重永久拒绝，也不需要调用 clear 才恢复容量

#### Scenario: Removing one entry preserves other retention and live payloads

- **WHEN** 混合 store 中一个不兼容 CP/Header 项被移除，而其他层条目和一个先前请求的有效 payload 引用仍存在
- **THEN** 仅扣减被移除项的 store 权重，其他保留项的命中和权重保持正确，活动 payload 引用继续有效

### Requirement: Reuse preserves current request limits and evidence

复用 SHALL 使用当前请求的取消、时间和适用的结构/大小/深度限制；实际工作计费与复用证据 MUST 分开。命中不得伪造本次读取或重放旧 usage，不得重置已耗尽预算；当前返回结果仍受输出限制。两个足额完整执行的语义结果 SHALL 相同；工作量节省导致紧预算下完成程度不同可以报告，但不得伪造 Complete。

#### Scenario: Precancelled warm request

- **WHEN** 完整 facts 已预热但新请求进入时已取消
- **THEN** 返回 Cancelled，不因命中直接提交成功产物

#### Scenario: Warmed under a wider depth allowance

- **WHEN** 深层 nested container 在较宽限制下预热，新请求的 nested depth 限制不足
- **THEN** 新请求仍按当前深度限制停止，不绕过结构安全边界

#### Scenario: Physical metadata cannot be forged

- **WHEN** 调用方提交 snapshot、origin、ordinal 或 metadata 被篡改的 entry，且 store 中有相近事实
- **THEN** 拒绝不匹配身份；命中不能替代对物理 locator 和所选 entry 内容的完整性检查

#### Scenario: Verified backing saves work but does not grant a fresh budget

- **WHEN** 新请求命中已验证的 DEFLATED backing 和目录，随后仍需取得所选 class
- **THEN** 仍须在该目录上**定位该 entry 并核对变体与调用方声明的身份**（内容、origin chain、解析/验证版本），该核对不得跳过；读取本身可由该定义的已保留读取作答。被复用部分不重复计入 archive_entries/read_bytes/entry_bytes，实际发生的工作按当前剩余额度计费；超过限额立即保持真实停止，不从旧请求借用额度或重新创建 Budget

#### Scenario: Expired or already terminated warm request

- **WHEN** 缓存可命中，但当前请求 elapsed 已到期，或先前操作已使该请求取消/预算终止
- **THEN** 命中不能恢复该请求或提交 Complete，报告实际终止原因

### Requirement: A verified definition read is reusable within explicit bounds

系统 SHALL 支持显式启用的**定义读取**复用：一次已经完成的、可信的 class 定义读取，可绑定其定义身份（不可变 snapshot、完整物理位置、digest、length、变体）、读取 schema 版本与当时的验证结果被保留，并在后续足额请求上按同一身份作答。只发布**完整**的读取：部分构造、被取消、被限额终止或校验未完成的读取 MUST NOT 作为可复用事实发布。该层 SHALL 与 container/CP/Header 层**共用**同两个显式上限（entry 数与 retained-byte），满则拒绝、不淘汰，并报告命中、驻留权重与容量拒绝。命中 MUST NOT 计入本次 `archive_entries`/`read_bytes`/`entry_bytes`/`class_bytes`，MUST NOT 重放旧 usage、MUST NOT 重置已耗尽的预算或借用旧请求的额度；关闭、未命中或被拒绝时 SHALL 在**当前剩余预算**内走直读，语义与关闭时相同。

#### Scenario: The second request for the same definition

- **WHEN** 同一 snapshot 上同一定义的第二次足额请求到来，其身份（位置、digest、length、变体、schema）与已保留读取完全一致
- **THEN** 本次请求不再读取该 entry，`archive_entries`/`read_bytes`/`entry_bytes`/`class_bytes` 不因这次命中共增加；解析、准备与分析工作照常执行，且结果与直读路径的 fingerprint 相同

#### Scenario: A different snapshot with the same coordinates

- **WHEN** 两个 snapshot 的内容 digest 与物理坐标相同但 snapshot 身份不同
- **THEN** 第二个 snapshot 上的请求 MUST NOT 命中第一个 snapshot 的读取

#### Scenario: A declaration that does not match the read

- **WHEN** 调用方声明的 entry、变体或 digest 与已保留读取的任一身份维度不符
- **THEN** 不命中，走直读；MUST NOT 以"内容相近"作答

#### Scenario: Capacity refuses before it evicts

- **WHEN** 新读取超过单项可容纳范围或剩余 entry/retained-byte 容量
- **THEN** 报告容量拒绝并继续以直读完成当前请求；保留量不越限，已有事实不被淘汰

#### Scenario: Hit under an exhausted or cancelled request

- **WHEN** 当前请求已到期、已取消或预算已终止，而读取可命中
- **THEN** 返回该请求的真实终止原因，不因命中提交产物或恢复已耗尽的预算

### Requirement: Immutable facts can be consumed without per-method reconstruction

同一可信读取的完整结构 SHALL 可由活动消费者共享；仍持有事实时，逐方法消费不得重新解析、重新摘要同一 backing 或完整复制其 CP/成员 payload。cache 保留权与活动请求的持有权 MUST 分开；清空、满容量或禁用跨请求保留不撤销当前操作的有效事实。共享参数和声明性配置 MUST 不成为可变的跨方法状态，返回结果仍绑定各自 origin。

#### Scenario: Cache hit hands facts to several methods

- **WHEN** 同一 class 的完整事实被多个方法消费
- **THEN** 验证计数中不出现每方法一次完整 payload 复制或同 backing 重哈希，逐方法结果拥有各自的来源和执行记录；清空 store 后活动消费继续有效（B02/B09；A15/A18）

### Requirement: Bulk retention belongs to the operation

显式批量操作 SHALL 拥有有界的事实保留作用域，直到相关消费结束；启用该操作不改变普通 Budget/单请求的默认保留策略。完整容器/backing 的容量限制、完整发布和失效规则继续适用。首版不得引入隐式进程全局 store；超容量时允许在剩余额度内直接执行，并报告重建代价。活动事实、store 保留权重、等待结果和 RSS MUST 独立报告，不能通过释放 store 引用伪造活动内存已经释放。

#### Scenario: One sweep crosses the store capacity

- **WHEN** 导出语料大于保留容量，且各类只处理一次
- **THEN** 处理完的类事实/IR 可以释放；当前消费不因准入拒绝重读，保留和在途上限不被突破，结果语义不变，后续确需重建的成本如实计费（B09；A15）

#### Scenario: Ordinary requests still have explicit retention

- **WHEN** 另一个调用方使用普通单请求入口且没有提供 store
- **THEN** 不因批量功能安装隐式共享 cache 或后台任务；批量导出清理后不保留属于它的无主事实（B09；A16/A18）
