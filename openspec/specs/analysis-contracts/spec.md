# analysis-contracts Specification

## Purpose
让库调用方和命令行用户准确解释分析结果的来源、覆盖边界和终止原因，避免把未扫描、取消、解析失败或不支持的内容误解为不存在或已经验证成功。本契约覆盖 artifact 枚举与物理导航、classfile Header/bytecode inspection、结构 XRef、显式运行环境下的解析与声明引用、方法分析报告，以及任务导向组合操作和 CLI。方法分析自身交付 IR 与独立报告平面；恢复入口另行交付 Java 呈现及其 content、quality、coverage 与 execution，不能把分析完成等同于恢复或语义验证成功。

## Requirements

### Requirement: Independent analysis planes

系统 SHALL 允许轻量打开 artifact 并按需组合查询与恢复平面，共享输入解码与身份契约，Query 与 Decompiler MUST NOT 隐式互相启动；同次组合操作 SHALL 复用已取得的类读取、成员列举与定义准备，保留逐方法独立阶段状态、覆盖、诊断与预算快照，顶层 execution SHALL 汇总搜索、成员读取与全部已请求方法体的停止状态，不得在部分未完成时发布顶层 Complete。

#### Scenario: 组合平面复用与独立阶段状态完整契约

- **WHEN** 打开 artifact 并执行独立查询、恢复或同次组合类视图操作
- **THEN** 系统 MUST 满足以下完整契约：

系统 SHALL 允许直接打开 artifact 请求事实或单个方法，不要求全程序加载、全局索引、持久数据库或预先反编译。Query 与 Decompiler MUST 共享输入解码和身份契约，但不得隐式互相启动；依赖默认只扩展 Header，Body 升级必须附理由和预算。任务导向操作 SHALL 在同一契约下组合这些平面：打开 artifact 自身保持轻量，组合操作 SHALL 在一次请求内复用同一次类读取与成员列举，并让每个方法保留自己的阶段结果、覆盖、执行状态与诊断，MUST NOT 为每个方法重新扫描、重新读取或重建已经取得的类事实。组合类视图的顶层 execution SHALL 汇总本次搜索、成员读取与所有已请求方法体的停止；任一请求部分未完成时不得发布顶层 Complete。各 coverage 维度 SHALL 仍按实际读取范围报告，不能因方法体失败而否认已完整读取的成员表。

同次组合操作在完成目标绑定和可信类准备后，随后选择的 driver 方法及必要的同类 callee SHALL 消费该次已取得的定义事实；对同一 selected physical definition，不得因从绑定进入准备、driver 解码或 callee 证据而再次读取或准备。未选择的方法和未被依赖的定义不得因此提前解码。该复用 MUST 保留每个方法独立的 stage、coverage、execution、diagnostics，并按既有报告边界发布完整 `Limits`、`UsageSnapshot`，不要求在每个条目重复复制共同配置；复用只能减少重复物化，不能把未请求的事实变成已读取或把局部停止改成 Complete。

#### Scenario: 独立分析平面与组合覆盖汇总完整契约

- **WHEN** 执行单方法、类视图或批量组合操作并汇总各维度 coverage 与 execution
- **THEN** 系统 MUST 满足以下完整契约：

显式批量恢复 SHALL 允许并行消费同一操作的可信类准备证据。共享准备只发布一次，逐方法引用该证据并保留自身结果；新并行操作的紧预算/取消部分集合可受调度影响，按 bulk-recovery 分别报告执行和交付覆盖，不承诺与串行取得相同部分集合。原有单请求和类视图的顺序、停止及按需契约保持。

#### Scenario: Artifact inspection before indexing

- **WHEN** 调用方首次打开一个 JAR，仅请求某 entry 的 Header
- **THEN** 系统不构建全局 XRef、CFG、SSA 或 Java AST，并记录实际读取/物化范围

#### Scenario: Class view shares one read

- **WHEN** 调用方请求一个类的视图（声明、字段、方法列表与按需方法体）
- **THEN** 同一请求内只有一次类 Header 读取与一次成员列举，每个方法的结果与阶段状态独立保留；为每个方法重新读取同一 Header 或重复列举必须使该计数检查失败（验收 A13、A16）

#### Scenario: Open stays lightweight

- **WHEN** 调用方只打开 artifact 而不请求任何事实或方法
- **THEN** 不读取任何 class Header/Body，也不构建 resolver、CFG、SSA、Region 或 Java AST；读取只发生在随后的按需操作中（验收 A16、A17）

#### Scenario: Repeated operations over one immutable artifact

- **WHEN** 同一不可变 snapshot 上重复执行既有串行操作，或以相同语义配置足额完整重复执行新增并行批量操作
- **THEN** 报告的事实、身份、顺序、coverage 与 execution 保持一致，snapshot 的字节不因源文件或外部状态变化而改变（验收 A18）；该路径存在复用时，启用与未启用复用得到相同结果（验收 A15）

#### Scenario: A requested body stops while another succeeds

- **WHEN** 成员表完整，一个被请求方法的指令解码在 BCI 0 停止，另一个被请求方法完整读取
- **THEN** 两个方法各自保留真实结果、coverage 与停止位置，顶层 execution 非 Complete；局部损坏不删除正常方法，已完成的类/成员结构覆盖仍按自身证据报告（验收 A13、A14）

#### Scenario: A body exhausts the shared operation budget

- **WHEN** 既有串行类视图/任务的方法体处理中耗尽共享预算或收到取消
- **THEN** 组合操作保留真实终止原因和已发布前缀，不重置预算、不继续启动后续方法体工作；顶层与逐方法执行状态一致（验收 A14、A16）

#### Scenario: Selected driver and callee share one prepared definition

- **WHEN** 同次操作已绑定并准备一个物理类，随后恢复一个选定 driver 方法并按需检查该类中被它命名的 callee
- **THEN** driver 与 callee 消费同一可信类定义和成员事实，不重复读取或准备该 selected definition；每个读取 reason、body 费用和证据仍按实际消费者报告

#### Scenario: Unselected methods remain undecoded

- **WHEN** 类视图或组合操作只选择部分方法体及其必要 callee，同类中还有其它大方法或损坏方法
- **THEN** 未选择且未被依赖的方法体指令解码次数为零；其存在仍由成员表反映，损坏不提前触发也不伪称该方法可读

#### Scenario: Reuse does not collapse per-method status

- **WHEN** 共享准备后一个选定方法完整结束，另一个选定方法损坏、取消或耗尽共享预算
- **THEN** 每个方法保留自己的阶段、coverage、execution 与 diagnostics，顶层 execution 汇总真实未完成状态；完整 `Limits` 和 `UsageSnapshot` 仍按既有契约发布，复用不得隐藏重复费用或停止原因

#### Scenario: Repeated consumers over one immutable artifact

- **WHEN** 同一不可变 snapshot/view 上先完成目标选择，再追问 driver 正文或局部 callee 证据
- **THEN** 后续消费者复用仍持有的可信定义事实并保持身份、顺序和 coverage 一致；若事实已释放，才可在新预算内重建并记入当前请求，不得把旧请求的费用当作当前命中

#### Scenario: A parallel bulk operation stops with work in flight

- **WHEN** 显式并行批量操作发生全局取消或总额度耗尽，已有类任务在运行
- **THEN** 不再派发新的工作，已有任务在许可及取消检查边界停止；保留实际付费工作和已确认交付范围，顶层非 Complete，不能清零已执行未交付任务（B04/B06）

### Requirement: Physical symbolic and resolved identities
系统 SHALL 区分物理定义、SymbolRef 和运行视图下的 ResolvedDefinition；物理定义身份包括 class bytes 身份、物理变体，以及显式的 standalone snapshot root 或真实 archive entry。Archive entry 身份 SHALL 保留 snapshot、当前容器、entry ordinal/raw name，以及逐层记录“父容器中的哪个 entry 产生哪个 child container”的有向 origin chain。成员身份保留完整 descriptor。相同字节可共享解析 facts，但 MUST 不合并不同物理 origin 或 loader binding；系统 MUST NOT 为 standalone CLASS 伪造 ZIP entry，也不得用无法复核边的容器 ID 列表代替 nested origin chain。

#### Scenario: Identical bytes at distinct origins
- **WHEN** 两个 entry 含完全相同的 class 字节但位于不同位置
- **THEN** 内容摘要可以相同，物理来源仍可独立定位，不能因解析缓存复用而合并定义

#### Scenario: Symbol without definition
- **WHEN** classfile 引用了没有提供定义的成员
- **THEN** 原始 owner/name/完整 descriptor 保留；定义解析和运行时派发不能从该符号的存在自动推断

#### Scenario: Standalone class root identity
- **WHEN** 调用方打开 standalone CLASS 并为其建立物理定义身份
- **THEN** 身份绑定真实 snapshot root 和 class bytes，不创建虚假的 container、entry ordinal 或 archive name

#### Scenario: Duplicate nested archive entries
- **WHEN** 父容器中两个不同 ordinal 的同名 entry 各自产生一个 child container
- **THEN** 两条 origin chain 分别保留其父 entry ordinal/raw name 和 child container ID，内层同名定义不得因容器名称相同而合并

### Requirement: Provenance and execution are explicit

所有公开报告 SHALL 显式携带来源、coverage、execution、diagnostics 与完整预算维度（含非累加高水位 `nested_depth` 与 `dependency_depth`）；批量操作 SHALL 分别报告发现、执行与交付覆盖及显式并发窗口配置。

#### Scenario: 预算高水位与批量三类覆盖完整契约

- **WHEN** 库或 CLI 生成单次或批量操作报告并校验预算维度与调度容量配置
- **THEN** 系统 MUST 满足以下完整契约：

系统 SHALL 为枚举、artifact-tree、Header、bytecode、解析/闭包和方法分析返回快照/entry 身份及适用的 container origin、class offset 或方法 BCI，并分别返回 coverage、execution、diagnostics 和预算消耗。非累加的高水位预算维度 SHALL 进入 limits、usage 和 BudgetExceeded 结果：`nested_depth` 表示已接受的容器嵌套深度（root container depth 为 0，直接 child 为 1），`dependency_depth` 表示已接受的依赖闭包深度；两者相互独立，任一维度不得代替或改写另一维度。任何计费维度 SHALL 同时出现在 `Limits`、`UsageSnapshot`、终止维度枚举以及库与 CLI 两个请求 schema 中，请求 schema 保持显式——缺失维度是协议错误，不静默取默认值。

批量操作 SHALL 另列发现覆盖、执行覆盖和交付覆盖，以及共享准备/逐方法工作对总 usage 的归属；三类范围不互相冒充。worker、在途 class 字节和结果窗口属于显式调度/容量配置，不伪造新的 IR 工作量维度；这些配置及其拒绝原因 MUST 同时在库与 CLI 有效配置中可见。

#### Scenario: Cancelled enumeration

- **WHEN** ZIP 根容器已经建立，且枚举开始前或过程中收到取消
- **THEN** 返回 `Ok(EnumerationReport)`，execution 为 Cancelled，并保留已完成的可靠前缀及其 coverage，不能将其标为 Complete

#### Scenario: Partial or failed enumeration after root open

- **WHEN** ZIP 根容器已经建立，枚举过程中耗尽预算或后续 entry 结构损坏
- **THEN** 返回 `Ok(EnumerationReport)` 并保留已验证前缀；预算耗尽为 Partial 和对应 BudgetExceeded 维度，结构损坏为 Failed 和错误 diagnostic，artifact coverage 为 Partial，未完成范围明确标为 skipped

#### Scenario: Root container cannot be established

- **WHEN** 输入不是 ZIP，或 ZIP 根容器无法建立
- **THEN** 枚举可以返回 `Err`，不得伪造可枚举的根容器或部分前缀

#### Scenario: Nested depth is a high-water limit

- **WHEN** artifact-tree 已接受 depth 1 的 child，随后请求 depth 2 而 `nested_depth` limit 为 1
- **THEN** usage 的 nested depth 高水位保持 1，execution 为 Partial 且 reason 指向 `nested_depth`，depth 2 child 标为未扫描而不是累加消费或空成功

#### Scenario: Dependency depth is an independent high-water limit

- **WHEN** 同一请求已接受容器深度 2（`nested_depth` limit 为 3），随后依赖闭包扩展到深度 5 而 `dependency_depth` limit 为 4
- **THEN** execution 为 Partial 且 reason 指向 `dependency_depth`，保留已接受的容器深度与依赖深度 usage；`usage.nested_depth` 与 `usage.dependency_depth` 分别记录各自高水位，任一维度超限不改写另一维度的 usage 或判定

#### Scenario: Work finished without being delivered

- **WHEN** 方法计算已经发生，但结果未获 sink 确认便终止
- **THEN** 工作计入执行覆盖和总 usage，交付覆盖不计入该方法；未读成员数保持未知，不能由线程退出或文件存在推断 Complete（B07）

### Requirement: Independent evidence and coverage dimensions
结构引用 SHALL 分开表示 relation、derivation、resolution、applicability 和 validity。结果 MUST 分开描述 artifact structural coverage、runtime resolution coverage、dynamic analysis coverage、execution 和分页；“对已声明 schema 完整”不得扩张为理解任意未知 attribute 或完整运行图。

#### Scenario: Complete structure with missing runtime definitions
- **WHEN** 声明范围内结构扫描完整，但运行时定义缺失或未请求解析
- **THEN** 结构覆盖可为 complete-within-schema，解析状态为 Missing/NotRequested，不能用一个 supported/complete 布尔值替代二者

### Requirement: Pure Rust library first
系统 SHALL 提供同步、可取消的库 API 和调用相同语义的 JSON CLI；运行不需要 JVM、外部反编译器、网络或持久索引。

#### Scenario: Offline inspection
- **WHEN** 未安装 JDK 的调用方打开本地 CLASS/JAR 并检查某方法
- **THEN** 库及 CLI 均可完成声明能力内的读取，且不会启动外部进程

### Requirement: Honest release matrix
项目 SHALL 分别列出 parse、X1、resolution、decompile-quality、output-level 的已实现状态；未完成阶段 MUST 保留未完成标记。

#### Scenario: P0 release
- **WHEN** 用户查看本阶段能力
- **THEN** 文档声明 Header/bytecode 能力及其限制，并将 X1、resolver、Java recovery 标记为未实现

### Requirement: Task-oriented target selection binds real physical identity

任务导向操作 SHALL 接受两种目标输入：friendly 名称（点分隔类名、成员名、descriptor 与可选过滤条件），或调用方已有的物理身份；两种输入 MUST 收敛到同一物理身份（definition location、class bytes、variant 与成员 descriptor），并复用与物理导航相同的名称匹配与歧义规则。匹配不唯一时操作 SHALL 返回候选及各自物理依据并不执行，MUST NOT 静默取第一个；调用方给出的身份不属于本次 artifact 时 MUST 返回可定位的输入错误，不得改用同名定义。名称搜索 SHALL 在范围与相关成员表完整后才作唯一或缺失判断；若搜索因损坏、预算或取消未完成，操作 MUST 返回独立的未完成选择结果，保留可靠候选、coverage、execution、diagnostics 与实际用量，不启动方法分析/恢复，不把零候选当成未找到，也不把一个候选当成唯一。

#### Scenario: Friendly name selects one definition

- **WHEN** 调用方用 friendly 名称发起操作，且范围内只有一个匹配的物理定义
- **THEN** 操作绑定该定义并发布所选择身份；结果与直接给出同一物理身份的请求一致，不以显示名作为身份

#### Scenario: Ambiguous name is not resolved silently

- **WHEN** 名称匹配多个物理定义或同类内多个同名 descriptor
- **THEN** 操作返回候选与选择依据，不执行分析、不选择第一个；调用方回传所选身份后才继续（验收 A07）

#### Scenario: Existing identity is used as given

- **WHEN** 调用方给出既有 `PhysicalMethodId`
- **THEN** 操作按该身份执行；身份属于另一 snapshot 或其他物理定义时返回可定位的输入错误，不替换为同名定义（验收 A18）

#### Scenario: One candidate precedes a damaged candidate

- **WHEN** 名称搜索已确认一个匹配方法，随后同名候选读取失败
- **THEN** 返回未完成选择及已确认候选和失败来源，不执行该方法、不丢弃搜索诊断；该候选只有在调用方显式选择其物理身份后才可用于独立操作（验收 A07、A14）

#### Scenario: No candidate is confirmed before a stop

- **WHEN** 损坏、预算或取消使搜索在确认任何目标之前停止
- **THEN** 返回零可靠候选的真实停止结果，不报告完整缺失或用法错误；完整搜索确实无匹配时才允许未找到结果（验收 A14）

#### Scenario: Member selection has an unread suffix

- **WHEN** 类声明已确认，但相关成员表在目标选择完成前中断
- **THEN** 保留成员表停止和已确认前缀，不把未到达的成员宣称为不存在，也不把部分重载集合宣称为唯一匹配

#### Scenario: Listed body identity does not select one duplicate record

- **WHEN** 完整类成员表含两个或更多 raw name 与完整 descriptor 相同的物理记录，调用方用其中任一列举项提供的不含 member ordinal 的物理方法身份请求 class-view 方法体
- **THEN** 操作 SHALL 返回既有歧义结果与全部匹配记录，保留每项原 index、flags 和物理来源；无论记录为 abstract、native 或有 Code，也无论记录顺序，MUST NOT 首取某项或返回唯一的无方法体结论

#### Scenario: Body name and identity share duplicate ambiguity

- **WHEN** 调用方对同一完整物理成员表分别用名称加精确 descriptor，以及任一匹配项的物理方法身份请求方法体
- **THEN** 两种请求 SHALL 使用一致的歧义判定与候选顺序；歧义结果 MUST 在类准备和方法体解码前产生，method_bodies、code_bytes 及 IR 用量不得因该歧义请求而增加

#### Scenario: Foreign owner remains an input error before body ambiguity

- **WHEN** 请求的物理方法 owner 不属于已绑定的类，而该类中存在相同 raw name/descriptor 的一个或多个记录
- **THEN** 操作 MUST 保留原 foreign-owner 输入错误，MUST NOT 用这些记录替代请求，也不得把该错误改为本类的歧义或无方法体结果

#### Scenario: Unique declarations retain their own body kind

- **WHEN** 完整成员表中请求的 raw name/descriptor 唯一，目标分别为 abstract、native 或有 Code 的声明
- **THEN** class-view SHALL 保留原逐 body 结果、原无方法体种类及实际 Code 解码；唯一 abstract/native 声明不得新增方法体准入，正常 Code 声明不得因新增歧义门而被拒绝

### Requirement: Task-oriented operations publish their stages and effective configuration

任务导向操作 SHALL 按固定 pass 表选择其所需 stage 并在报告中发布实际执行的 stage 集合，`Engine::analyze_method` 的显式 stage 列表保持为可用的底层控制且语义不变。操作 SHALL 应用有界默认预算、只允许少量显式覆盖，并在结果中发布生效的完整 `Limits` 与 `UsageSnapshot`；未知或不可用的覆盖 MUST 是输入错误，MUST NOT 静默取默认，也 MUST NOT 用默认值掩盖预算造成的停止。

批量恢复 SHALL 额外发布 scope/环境、请求和实际 worker 数、共享总限制、类准备/逐方法局部限制、结果窗口及保留容量；固定恢复 stage 与单方法入口相同。auto 只在适配器解析成具体 worker 数，库操作收到明确正整数。

#### Scenario: Operation selects its stages and publishes them

- **WHEN** 调用方不提供 stage 列表而使用任务导向操作
- **THEN** 报告发布实际执行的 stage 集合，且与同一 fixture 上用显式 stage 复现的调度一致；显式 stage 的 `analyze_method` 请求保持原校验、调度与停止语义

#### Scenario: Effective configuration is published

- **WHEN** 调用方只覆盖部分预算维度
- **THEN** 结果包含生效的完整 `Limits` 与 `UsageSnapshot`；覆盖导致工作中断时返回真实 Partial/Cancelled 与终止维度，不伪装成功（验收 A14）

#### Scenario: Unknown override is rejected

- **WHEN** 请求包含未知维度或非法覆盖值
- **THEN** 返回输入错误，不静默取默认值继续执行

#### Scenario: Bulk execution publishes its effective limits

- **WHEN** 调用批量恢复并覆盖 worker 数或某项容量
- **THEN** 完整有效配置随开始记录发布；0、未知项或不可满足的配置在派发前拒绝，不暗改总预算或隐藏调度降级（B03/B08）

### Requirement: Task-oriented CLI is a thin adapter over library operations

CLI SHALL 作为库级任务操作的薄适配器，共享唯一报告来源、输出字节检查与可区分退出码，MUST NOT 重新扫描或补造结果；`export` 子命令 SHALL 直接流式消费库级批量事件写出 JSONL。

#### Scenario: 薄 CLI 单文档与流式导出完整契约

- **WHEN** 通过 CLI 执行单次任务命令或流式 `export` 批量导出
- **THEN** 系统 MUST 满足以下完整契约：

CLI SHALL 提供任务链命令，每条命令直接调用相应的库操作，并把该操作的报告（含 coverage、execution、diagnostics 与 usage）作为唯一结果来源；CLI MUST NOT 重新扫描 artifact、重新选择目标、重新分析文本或补造结果。既有单次任务请求 SHALL 支持文本与 JSON 两种输出，两者 MUST 由同一份报告派生且语义一致。诊断 MUST 与正文分离：正文进入标准输出或输出文件，诊断进入独立字段或标准错误，不得混入代码正文。输出文件选项 SHALL 在写入前执行与标准输出相同的 `output_bytes` 检查，文件内容 MUST 与标准输出模式一致，执行未完整时 MUST NOT 写出伪装成功的文档。命令 SHALL 使用显式、稳定、可区分的退出状态：成功为 0，用法/输入错误、需要调用方选择（名称歧义）与执行未完整（Partial/Cancelled/Stopped）各自给出不同的非零状态。任务链内的后续命令 SHALL 接受前一条命令返回的物理身份，MUST NOT 要求调用方手工重拼身份。

新增 `export` SHALL 直接消费库级批量事件并逐记录写 JSONL；它是新的流式输出契约，允许明确未完成的可靠前缀，不将既有单文档命令改成流式。方法正文仅位于产物字段；开始和最终记录声明范围、有效配置、执行及交付状态。最终 Complete 记录未成功交付时 MUST NOT exit 0；输出额度和 I/O 错误同时终止生产。

#### Scenario: Text and JSON come from one report

- **WHEN** 同一请求分别以文本与 JSON 运行
- **THEN** 两者的方法身份、content/quality、coverage、execution 与诊断集合一致，仅渲染不同，且没有额外的 artifact 读取（验收 A13、A16）

#### Scenario: Diagnostics are separated from the body

- **WHEN** 恢复产生诊断并以文本模式输出
- **THEN** 诊断不进入代码正文；JSON 输出把 diagnostics 放在独立字段，正文与诊断都可定位（验收 A13）

#### Scenario: Output file matches stdout

- **WHEN** 既有单文档任务请求使用输出文件选项
- **THEN** 文件内容与标准输出模式一致；预算不足或取消时保留真实停止状态，不写出部分成功文档（A14）

#### Scenario: Exit statuses are explicit

- **WHEN** 请求成功、用法/输入错误、名称歧义需要选择、或执行未完整
- **THEN** 退出状态分别为 0 与三个相互不同的非零值，原因可定位；执行未完整即使有可靠前缀也 MUST NOT 以 0 退出（验收 A14）

#### Scenario: Task chain reuses returned identities

- **WHEN** 调用方先列类、列方法取得物理身份，再用该身份发起恢复
- **THEN** 后续命令按该身份执行，读取范围与库操作一致，不要求手工重拼或重新查找（验收 A16）

#### Scenario: Incomplete selection is an incomplete command

- **WHEN** 库操作返回名称选择未完成，可靠候选可以是零个或一个
- **THEN** CLI 的 JSON 与库结果同源并保留停止证据，文本呈现同一事实；命令退出 4，不映射为成功 0、输入错误 2 或确定歧义 3，也不自行选择候选继续恢复

#### Scenario: Library and CLI agree on a stopped class view

- **WHEN** 类视图包含一个停止的方法体和一个正常方法体
- **THEN** 库的顶层执行状态已体现未完成，CLI 据该报告以未完整状态退出；直接库调用与 CLI 得到相同的逐方法事实，停止判定不只存在于适配器中

#### Scenario: Bulk JSONL keeps an honest prefix

- **WHEN** export 在若干完整记录之后停止写出
- **THEN** 完整记录保持可消费，残缺末行忽略；缺少最终 Complete 记录即未确认完成；全局/方法执行不完整用 exit 4，输入或 I/O/基础设施失败用现有失败退出约定，不能重跑来补齐输出（B08）

### Requirement: Diagnostic codes are version-scoped identities

诊断码 SHALL 标识「该引擎版本在本次运行中记录了哪个事实」，MUST NOT 被读作跨版本可比的量。同一个码在不同版本的含义变化（例如声明事实交接前 `jre_declaration_class_not_in_run` 在单个 artifact 上出现 10,720 次、交接后语料全局 0 次，而 `jre_declaration` 出现在每个 artifact 上）MUST 被登记为词汇/事实来源的变化；消费方、比较报告与文档 MUST NOT 把某个码的出现次数下降直接读作质量或覆盖改善，比较 MUST 同时声明两个引擎版本与各自的 code 词汇。

新并行批量操作中，由预算、取消、I/O 或调度停止触发的诊断 SHALL 随实际执行范围报告；不要求中止运行具有同一诊断计数。每个相同、完整执行的方法，其语义诊断 MUST 保持稳定；资源诊断差异不能被用来忽略语义诊断回归。

#### Scenario: A declaration code changes meaning

- **WHEN** 两个版本或两份报告之间某个诊断码的出现次数发生变化，或一个码消失而另一个码出现
- **THEN** 报告与文档 MUST 说明这是词汇/事实来源变化而不是结论；比较 MUST 带上两个引擎版本与 code 词汇，MUST NOT 只给出「从 N 次降到 0 次」的差值

#### Scenario: A code count is not a quality metric

- **WHEN** 报告按码或按 artifact 呈现诊断计数
- **THEN** 这些计数 MUST 被表述为某声明版本下记录的事实数量，MUST NOT 被表述为正确性、覆盖或语义改善；某个码缺席 MUST NOT 在没有版本与词汇上下文时被当作对应风险消失的证据

#### Scenario: Diagnostic codes are stable within one version

- **WHEN** 同一引擎版本对同一受控输入重复运行既有串行操作，或以相同语义配置足额完整重复运行新增并行批量操作
- **THEN** 诊断码集合与计数保持确定；本 requirement 要求的是把码读作带版本的词汇身份，不改变任何码在单个版本内的含义或确定性

### Requirement: Physical method selection precedes body admission

对于物理 classfile 的 direct/prepared 方法分析和 callee 读取，系统 SHALL 在完整成员表中按 raw name 与 descriptor 确认唯一匹配，之后才判定是否存在 Code 或准入方法体。存在多个匹配时 MUST 返回既有 `classfile_method_ambiguous` 输入错误，无论成员是否有 Code、是否 abstract/native、记录顺序如何；不得选择首条或输出确定的 no-body。

#### Scenario: Duplicate with a no-Code first record

- **WHEN** 同名且同 descriptor 的完整物理成员中，一条为 abstract/native 无 Code 声明，另一条具有 Code，调用者以 direct 或 prepared 输入分析或读取 callee
- **THEN** 两种记录顺序均返回 `classfile_method_ambiguous`，不进入方法体读取或返回 no-body

#### Scenario: Both duplicate declarations share body availability

- **WHEN** 完整成员表中的同名同 descriptor 两条声明均无 Code，或均有 Code
- **THEN** direct/prepared 方法分析与 callee 读取均按歧义拒绝，abstract/native 组合与记录顺序不影响结果

#### Scenario: Unique and unrelated members retain their outcomes

- **WHEN** 请求的 raw name 与 descriptor 只有一个匹配，或没有匹配，或仅其他 descriptor/其他方法出现重复声明
- **THEN** 系统保留原有唯一有 Code、唯一无 Code、缺失结果；其他成员的歧义不得污染本次请求

### Requirement: Ambiguous selection retains header evidence without body work

在完整成员表证明选择歧义后，方法分析 SHALL 将 RawFacts 阶段报告为 Failed，错误码为 `classfile_method_ambiguous`，保留已取得的 Header 证据，后续阶段 NotPerformed、方法体 NotInspected。方法分析与 callee 读取 MUST 不为该选择准入 body、消费 Code 字节或生成 IR；prepared 输入以 preparation 完成后的新增用量衡量本次读取。

#### Scenario: Ambiguity stops before any body budget is consumed

- **WHEN** direct/prepared 输入中的重复声明被完整成员表识别为歧义
- **THEN** 方法分析的 execution 为 Failed/Error/`classfile_method_ambiguous`，RawFacts 为 Failed、后续阶段 NotPerformed、body 为 NotInspected；本次 method_bodies、code_bytes 和 ir_items 增量均为零
- **AND** callee 读取返回既有输入错误且同样不消费 body、Code 或 IR 额度

#### Scenario: Existing binding and completeness failures stay authoritative

- **WHEN** prepared 输入绑定不一致或尚未取得完整成员表
- **THEN** 系统保留既有绑定/完整性拒绝，不能以局部成员推断唯一、歧义或确定的 no-body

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

### Requirement: Bulk class execution spans the whole class task

bulk 恢复操作 SHALL 从一个类任务开始执行到该任务正常返回、早返回或异常退出为止连续计入正在执行的类任务；公开并发峰值 MUST 使用这个统一区间，并保持在配置的类任务窗口上限内。任务准备前的可观察等待 MUST 属于该任务的执行区间，不能因调度顺序而漏记已经实际重叠的任务。

#### Scenario: Two tasks overlap before preparation

- **WHEN** 两个已启动的类任务在准备前的同一观测 gate 内同时驻留
- **THEN** 操作最终报告的并发类任务峰值为 2，且不超过配置窗口；不能在 gate 已观察到 2 时报告 1

#### Scenario: All exits release the same task interval

- **WHEN** 类任务正常结束、读取失败、预算或取消停止，或在任务入口触发 panic
- **THEN** 任务执行计数随同一任务调用离开释放，操作保持既有失败/停止结果且返回时没有遗留 worker；单 worker 配置的峰值不超过 1
