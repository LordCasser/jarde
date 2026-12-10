# query-api Specification

## Purpose
提供稳定的查询入口和可序列化结果，使库、CLI 与 Agent 能够表达查询范围、关系种类、证据、分页、取消和未判定状态，而不把不完整扫描误报为否定结论。

## Requirements

### Requirement: Query compiler preserves soundness

查询 SHALL 先声明 P1 支持的目标关系（`mentions_symbol`、`literal_value` 或 raw CP）、artifact/runtime view、consumer 类别和预算，再选择过滤器。过滤器允许假阳性但 MUST 不因过滤造成假阴性；无法安全判定时 SHALL 将候选标记 Unknown 并继续 consumer 扫描或扩大范围，预算不足时显式 Partial。`Engine::query` 的 `references_definition` 与 `may_dispatch_to` 不在此入口解析：它们返回 `UnsupportedAnalysis`，声明解析与已知范围 dispatch 由显式运行环境下的独立入口 `Engine::resolve_symbol` 与 `Engine::declaration_references` 提供，把这两条关系接到 resolver 属独立变更。

#### Scenario: Definition relation requested from the query engine

- **WHEN** 调用方请求从调用点推导声明类或运行时派发目标
- **THEN** 响应为 `UnsupportedAnalysis`，保留原始 owner/name/descriptor 的 `mentions_symbol` 或 raw CP evidence，不将其误报为已解析关系；解析入口已存在也不改变本入口的关系语义，query 不因此启动 resolver

#### Scenario: Unknown filter continues scanning

- **WHEN** 过滤器无法安全判断某个候选是否匹配
- **THEN** 查询继续扫描该 consumer 类别或扩大扫描范围并保留候选；只有预算不足或取消导致扫描未完成时才返回 Partial，不得以 Unknown 直接跳过候选并报告 Complete

### Requirement: Coverage and pagination are explicit

每个查询结果 SHALL 独立返回 artifact/runtime/dynamic coverage、execution（Complete/Partial/Cancelled/Failed）、预算消耗、snapshot/view identity、evidence 和已扫描范围。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统执行查询请求
- **THEN** 系统 MUST 满足以下全部约束：

每个查询结果 SHALL 独立返回 artifact/runtime/dynamic coverage、execution（Complete/Partial/Cancelled/Failed）、预算消耗、snapshot/view identity、evidence 和已扫描范围。Unknown 是候选/解析状态，MUST 不与 execution 混为同一枚举。分页游标 SHALL 绑定 snapshot、完整 query identity、view、排序/扫描边界和 schema 版本；完整 query identity MUST 包括 relation、完整 target（symbol kind/owner/name/descriptor 或 literal kind/原始值与浮点位模式）和 consumer schema。改变 target MUST 在重放扫描边界前拒绝，不得按另一目标的匹配序号跳过结果。每页 max_items 和预算是执行参数，可以改变，但不能改变查询含义。page.has_more 不等于搜索完成。取消、缺失搜索范围和预算耗尽 MUST 不得映射为 NoMatch。

#### Scenario: 完整契约 2

- **WHEN** 系统执行查询请求
- **THEN** 系统 MUST 满足以下全部约束：

查询 SHALL 将续扫位置推进到实际 consumer/provider 边界，而不是只保存已返回结果的序号。页达到 `max_items` 时 MUST 停止后续 provider/consumer 工作，未访问 consumer、未解释位置和未验证后缀保持未知；游标 MUST 保留足以从该边界继续的排序、consumer 内偏移、必要的可复核结构边界和 schema 身份。必要的边界验证在续页重放时可重新读取，但其读取与解码费用 MUST 记入当前页的 usage，不能把旧页的工作当作免费命中。


#### Scenario: Cancelled full-range search

- **WHEN** 全范围查询在中途收到取消或发现请求纳入范围的 artifact 缺失
- **THEN** 响应包含已扫描范围、终止原因和 Cancelled/Partial，不报告 Complete（验收 A14）

#### Scenario: Symbolic query without platform headers

- **WHEN** 声明物理范围和 consumer schema 已完整扫描，但没有提供平台 Header
- **THEN** X1 仍可报告 complete-within-schema，runtime resolution 为 NotRequested；不因未请求的解析缺失而否定已经读取的结构事实

#### Scenario: Stable page continuation

- **WHEN** 调用方使用同一 snapshot/view 和返回的游标请求下一页
- **THEN** 结果不重复、不跳过已发布条目，并保留可追溯的 entry/member evidence

#### Scenario: Changed target cannot reuse a cursor

- **WHEN** 调用方取得目标 A 的第一页游标，保持 snapshot/view/relation/consumer schema 不变，但把目标改成 B 后请求续页
- **THEN** 库与 CLI 均返回 `query_cursor_mismatch`，不得跳过 B 的首项后返回 Complete；symbol 的 owner/name/descriptor 任一变化和 literal 的类型/原始值变化都适用

#### Scenario: Page size does not change query identity

- **WHEN** 调用方保持完整查询身份不变，仅调整下一页 max_items 或资源预算
- **THEN** 合法游标仍可续读；在各页均有足够预算且读到末尾时，拼接的有序结果与同身份无分页运行相同，预算中断仍返回真实状态

#### Scenario: Supported category with an unread standard location

- **WHEN** 已请求的 consumer 类别包含一个标准位置，但扫描器尚不能解释该位置或解析在该位置失败
- **THEN** 返回可定位的位置和未覆盖原因，coverage 不得为 CompleteWithinSchema；不得以该类别的其他位置已扫描为由报告无命中的完整搜索

#### Scenario: Continuation resumes inside a consumer

- **WHEN** 一页在一个 consumer 的候选或位置序列中达到 `max_items`
- **THEN** 游标保存该 consumer 的可复核后继位置和已完成验证边界；下一页从该位置继续，不重复已发布条目、不跳过同一 consumer 的未发布条目，也不把页满报告为搜索完成

#### Scenario: Page full is distinct from complete scan

- **WHEN** 当前页已达到 `max_items` 但请求范围仍有未访问 consumer 或未解释后缀
- **THEN** 该页在没有其它停止的情况下 execution=Complete，查询范围 coverage 仍未完整并保留未扫描范围与可续读游标；只有实际扫描到声明范围末尾且无未知后缀时才可报告 CompleteWithinSchema。页满不是预算耗尽或取消

#### Scenario: Unknown suffix remains visible after continuation

- **WHEN** 当前页结束时 consumer 后缀尚未访问，而后续位置实际存在损坏或未支持形态
- **THEN** 当前页保留已确认候选及“未访问”范围，不提前发布尚未观察到的损坏诊断；续页实际到达后报告错误与位置，未覆盖范围不能压成 NoMatch 或 complete-within-schema

#### Scenario: Old cursor schema is rejected before scanning

- **WHEN** 调用方提交旧 schema、不同排序/consumer schema 或缺少新续扫边界字段的游标
- **THEN** 库与 CLI 在重放任何查询扫描前返回可识别的 `query_cursor_mismatch`，不按旧匹配序号继续、不产生新的候选或 Complete 结果

#### Scenario: Replayed boundary validation is charged honestly

- **WHEN** 续页为了验证 cursor 绑定、物理定义或 consumer 边界而重新读取必要 Header/Body 事实
- **THEN** 当前页的 `usage`、`execution`、`coverage` 和终止原因包含这次实际工作；验证失败、预算耗尽或取消保留真实前缀，不能借用前页费用或把重放隐藏成缓存命中

#### Scenario: Concatenated pages equal the unpaged query

- **WHEN** 同一完整 query identity 在足够预算下分别执行不分页查询和连续分页查询
- **THEN** 按稳定排序拼接各页得到相同的有序 evidence；汇总各页实际检查范围和观察到的缺口后得到相同覆盖结论，单页不得继承未验证的旧前缀，也不要求早页预知后缀诊断；必要验证允许重新计费

#### Scenario: Cursor data does not prove a prefix was scanned

- **WHEN** 调用方提供经过编辑的 consumer 位置或自行声称前缀已验证的游标
- **THEN** 系统在当前预算内校验身份和位置，拒绝无效边界；即使结构位置有效，也不能将游标携带的断言作为当前页已经扫描前缀的证据

### Requirement: Explicit composite requests connect query resolution and recovery

系统 SHALL 提供显式阶段组合请求，声明物理筛选、可选声明解析或有界派发条件、可选源码交付、运行环境、源码目标和预算。各阶段 SHALL 保留独立身份、范围、证据与状态，结构事实不因源码投影而改变。独立物理查询 SHALL 保持现有解析边界，不因解析与恢复能力存在而自动启动它们。

#### Scenario: Structural selection requests source delivery

- **WHEN** 调用方明确请求先筛选引用候选，再在给定环境解析匹配成员并恢复其源码
- **THEN** 系统 SHALL 按显式计划执行，只为确认需要的成员及有理由依赖启动方法分析；每个交付项同时保留原始引用、解析依据和恢复状态

#### Scenario: Structural or declaration results are sufficient

- **WHEN** 调用方只请求物理关系，或组合请求只到声明解析而没有源码交付
- **THEN** 前者 SHALL 不启动 resolver/IR/恢复，后者 SHALL 不构建 Region 或 Java AST；未请求的更高阶段报告 NotRequested

#### Scenario: A filter cannot decide a semantic predicate

- **WHEN** 缺依赖或开放世界条件使候选是否匹配未决
- **THEN** 结果 SHALL 保留未决候选与原因，不把 Unknown 过滤成 NoMatch，也不将已知派发候选声称为全部运行目标

#### Scenario: A projection hides an accessor in generated source

- **WHEN** 匹配成员在源码交付中被安全投影隐藏
- **THEN** 组合结果 SHALL 保留其物理声明、原始引用和到投影的来源关系，查询匹配不因隐藏而消失

### Requirement: Composite pagination and stopping preserve the declared plan

组合请求的游标 SHALL 绑定完整阶段配置、谓词、snapshot/view、全部参与 domain/provider 的有效环境声明、适用的源码目标及词法/投影配置、稳定顺序和相关游标/解析/恢复语义版本。预算和页大小为执行参数；全局停止 SHALL 保留已提交前缀并终止后续工作，未分析范围不得解释为否定结果。

#### Scenario: A caller changes the stage plan while continuing

- **WHEN** 调用方使用原游标但改变谓词、运行环境、阶段集合或源码目标
- **THEN** 系统 SHALL 在继续扫描前拒绝游标，不按旧边界跳过新请求的结果

#### Scenario: Paged and unpaged composite operations finish

- **WHEN** 同一计划在足够预算下分别分页读到末尾与不分页执行
- **THEN** 拼接后的语义结果、物理身份、稳定顺序和源码映射 SHALL 一致；页间实际资源使用分别报告，不伪造相同计费

#### Scenario: Recovery stops after structural selection completed

- **WHEN** 结构筛选已完成，而后续请求的恢复阶段遇到取消或预算停止
- **THEN** 结构 coverage SHALL 保留其实际完成事实，整体 execution 非 Complete，未开始方法标为未处理；不能继续启动后续 Body 或把它们当作不匹配

#### Scenario: Composite and separate execution have the same declared context

- **WHEN** 相同输入事实、环境、源码目标与充分预算通过组合操作和对应分立操作执行
- **THEN** 两者 SHALL 得到相同语义决定、物理身份与适用来源；复用造成的实际读取/计费差异单独说明，不能隐藏结果差异

#### Scenario: A parent loader changes without changing the caller

- **WHEN** 使用旧游标时 caller domain、loader/provider ID 列表和内容顺序未变，但父 roots、prefix、delegation 或有效 provider 内容声明改变
- **THEN** 系统 SHALL 在继续工作前拒绝环境不匹配的游标，不以简化 identity 相等跳过新环境下的候选

#### Scenario: Semantic versions or projection policy change while continuing

- **WHEN** 游标续读时相关解析/恢复语义版本或影响源码交付的投影配置改变，即使包版本与先前文本相同
- **THEN** 系统 SHALL 拒绝不匹配计划；只改变页大小或预算仍按执行参数处理，不把格式版本、实现版本与运行参数混为一项

#### Scenario: A composite source unit carries class provenance

- **WHEN** 显式组合请求交付具有类级投影的源码及所选映射
- **THEN** 结果 SHALL 保留同分立类恢复一致的物理来源、文本绑定与映射状态；方法局部 map 不得被解释为整类坐标，未请求映射不改变筛选或源码语义

#### Scenario: Global stop preserves completed stages without starting later bodies

- **WHEN** 组合操作在候选需求、恢复或交付期间被取消或耗尽全局预算
- **THEN** 已完成阶段及合法提交前缀 SHALL 保留各自状态，后续 Body/候选需求不启动，未处理项不变成 NoMatch；局部候选拒绝与全局停止不能混淆

### Requirement: Scope-walking queries materialize entries linearly without quadratic central-directory rescans

`Engine::query`、`Engine::declaration_references` 与 `Engine::plugins` 在单次全范围扫描中读取候选条目字节时，`archive_entries` 消耗 MUST 与本次请求实际打开容器的总条目数呈线性关系，MUST NOT 按条目序号重复全表扫描中央目录。该线性读取 MUST NOT 绕过单次请求自身对所达容器的目录验证，MUST NOT 改变结果项、分页游标、覆盖率、取消停止边界或缓存计费一致性；显式 `EntryReadMode::Direct` 路径保持既有独立定位记账契约。

#### Scenario: Multi-consumer reference query on a medium JAR completes under default task budget

- **WHEN** 调用方在默认单请求预算（无 `FactsCache`）下对包含数百个类的合法 JAR 执行启用多个 consumer 的 `Engine::query` 或 `Engine::declaration_references`
- **THEN** 扫描以 `Complete` 完成，`archive_entries` 消耗与容器条目数呈线性关系而非平方增长，且匹配项与覆盖率与直接读取模式一致

#### Scenario: Explicit Direct read mode retains its standalone accounting contract

- **WHEN** 调用方显式通过 `EntryReadMode::Direct` 接口执行查询或单独调用 `ArtifactSnapshot::read_entry_for_analysis`
- **THEN** 该显式直读路径仍保持既有逐条定位记账语义，不受默认线性扫描路径影响
