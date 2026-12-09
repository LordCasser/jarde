# measured-execution Specification

## Purpose
让优化决策建立在可复现的真实成本数据上，并在冷/热、局部/全范围、正常/退化输入和取消场景下保持已有分析结果语义。

## Requirements

### Requirement: Reproducible measurement protocol

系统 SHALL 为 benchmark 记录输入 fixture fingerprint、snapshot/view/profile、registry/recovery 配置、query scope、预算、并发、缓存状态、耗时、读取字节、物化范围、内存代理和结果摘要。优化 MUST 先有基线和可重复对照。

#### Scenario: Cold and warm comparison

- **WHEN** 同一 snapshot/view/query 分别以关闭和开启缓存执行
- **THEN** 报告冷/热测量上下文和结果 fingerprint；性能差异不能隐藏输入或语义配置变化（验收 A15）

#### Scenario: Local versus full-range query

- **WHEN** 单方法请求和全范围 XRef 请求在相同语料上运行
- **THEN** 分别报告物化类/方法/字节范围，局部请求不得因优化预热而读取全局 Body（验收 A16）

### Requirement: Semantic-preserving scheduling

调度、合并和并行 SHALL 保持 snapshot/view identity、origin 顺序、coverage、Unknown/Partial、预算和取消语义；消费者取消不得无条件取消仍被其他订阅者使用的工作。

足额完整的批量恢复 SHALL 保持逐方法语义内容与物理发布顺序。并行预算/取消中止时，实际完成子集可受调度影响；MUST 如实报告执行孔洞、交付前缀、实际 usage 和停止原因，不承诺相同部分集合。这个例外只适用于显式并行操作的执行范围，不允许完整执行时遗漏或改变语义结果。

#### Scenario: Cancelled shared query

- **WHEN** 一个订阅者取消而另一个订阅者继续等待相同 single-flight 请求
- **THEN** 保留请求工作给仍在等待的订阅者，取消者只得到自己的终止状态，结果不混合不同 snapshot（验收 A14/A15）

#### Scenario: Reordered parallel results

- **WHEN** 多 worker 以不同完成顺序足额完成同一范围的扫描
- **THEN** 分页、evidence 和 aggregate coverage 以稳定排序发布，不因并行顺序改变结果（验收 A15）

#### Scenario: Parallel stop does not claim a serial prefix of work

- **WHEN** 同一并行工作负载在不同调度下中止
- **THEN** 分别核对实际执行和交付覆盖及资源总账；交付有序不等于执行没有孔洞，不能用相同的已交付排序伪造同一执行过程（B04/B07）

### Requirement: Repeated request optimization has attributable measurements

重复请求优化 SHALL 在固定输入和候选提交上记录 direct、cold、warm、容量不足的对照，区分同方法重复与同 snapshot 多方法。报告 MUST 分开记录实际目录解析、nested 物化、读取/展开字节、保留内存权重、请求 Budget 总量及墙钟分布，并携带结果 fingerprint 与环境配置。工作量计数不得直接解释成墙钟占比，retained weight 不得标成 RSS。

#### Scenario: Warm multi-method workload

- **WHEN** 同一 snapshot 连续请求多个方法，目标 container 的完整 facts 在预算容量内一直保留
- **THEN** 测量能验证首次构造与后续复用的区别，后续没有该 container 的目录重建或父容器重复物化，并对完整结果比较语义 fingerprint

#### Scenario: Constrained budget comparison

- **WHEN** 同一低预算下 direct 未完成而 warm 完成
- **THEN** 报告实际 usage、复用状态与两种完成程度，不伪造相同 usage，也不把该差别计成足额完整结果的语义不一致

#### Scenario: Performance claim remains bounded

- **WHEN** 比较含机器负载波动、不同输出单位或未测缓存路径的结果
- **THEN** 报告这些限制，只有固定并记录基线/候选构建、同工作单位与语义配置、隔离待比较因素且超出重复测量波动的证据才能支持相应耗时收益；同一候选的 cold/warm 比较不混入代码变更，不由当前基线发布固定加速倍数或延迟阈值

### Requirement: Optimization comparison preserves full determinism checks

评测 SHALL 区分同执行配置的完整报告确定性 fingerprint 与跨加速/多 worker 路径的语义 fingerprint，固定允许排除的资源/耗时白名单，MUST NOT 排除正文、身份、来源、拒绝、语义诊断或语义覆盖。

#### Scenario: 串行确定性与并行语义对照完整契约

- **WHEN** 在串行、冷热缓存或多 worker 批量配置下执行优化对照评测
- **THEN** 系统 MUST 满足以下完整契约：

评测 SHALL 区分同执行配置的完整报告确定性 fingerprint 与跨加速路径的语义 fingerprint；执行配置 MUST 包含 cache policy、容量、初始预热状态以及 worker 数和调度模式。既有串行入口及新批量单 worker 的完整报告重复对照 SHALL 继续只排除 elapsed_millis，保留其它字段及预算计数；跨 direct/cold/warm 的语义对照仅排除实际工作 usage、cache 状态/计数和耗时。两类记录 MUST 分别命名，不能用语义子集通过替代完整报告的确定性门禁。

新批量多 worker 另有明确的 parallel 记录：足额完整时 SHALL 对展开共享证据后的逐方法语义、顺序及覆盖做全量对照；实际 usage、cache 计数、worker 配置及耗时进入独立的资源记录。资源归属可能随共享准入/调度变化，不承诺这些字段逐字节相同，但 MUST 检查全局额度、归属求和及差异来源。对照允许排除的路径须固定白名单，不能排除正文、身份、来源、规则/拒绝、语义诊断或语义覆盖。此项不得放宽旧串行门禁，也不允许把非完整运行混入完整语义对照。

#### Scenario: Identically warmed repeats

- **WHEN** 两个独立串行运行使用相同输入/profile/limits，并从相同配置及预热步骤建立相同 cache 初始状态
- **THEN** 完整报告除 elapsed_millis 外逐字段一致，预算计数差异必须作为确定性问题暴露；另保留与 direct 路径的语义对照

#### Scenario: Parallel payload and accounting are checked separately

- **WHEN** 以 1/2/4/6 worker 完整导出同一清单
- **THEN** 逐方法语义 fingerprint 一致；资源记录按实际计数独立验证守恒与上限；更高拒绝率、缺失方法或仅解释占比上升不能当作加速（B07/B10）

### Requirement: Counting dimensions are read within one request shape

每个计数字段 SHALL 被读作「本次请求在其声明范围与请求形状下实际做了多少工作」的代理，MUST NOT 被当作跨请求形状可比的单位。以 `archive_entries` 为例，standalone class、flat jar 的根目录枚举、WAR 中单个 container、以及 active container tree 的整树遍历具有不同 scope——实测两个 flat jar 为 28 与 29、一个大 flat jar 约 6,009、一个 WAR 为 500–1,296、另一个为 3,702，且 container tree root 会走子容器。比较行 MUST 声明请求形状、声明的 roots/profile（含 multi-release/layout 策略）与引擎版本，并明确该 scope 下这个数「数的是什么」；MUST NOT 跨形状直接比较计数，也 MUST NOT 用未声明形状的数字得出收益或回归结论。

#### Scenario: Counter rows state their shape

- **WHEN** 报告或文档并列 `archive_entries` 等计数
- **THEN** 每一行 MUST 声明请求形状、范围与声明（roots/profile），不同形状的行 MUST 标注不可直接比较；缺失这些声明的数字 MUST NOT 作为结论进入发布材料

#### Scenario: A tree traversal counts what it walked

- **WHEN** 请求从 active container tree root 出发并走到子容器
- **THEN** 报告 MUST 说明该计数包含被接受的子容器条目，与只声明单个 container 的请求并列时 MUST 标注范围不同；不得让读者按同一单位相减

#### Scenario: A counter is a work proxy, not a claim about time or memory

- **WHEN** 报告给出计数字段
- **THEN** 该数字 MUST 保持「实际工作代理」的含义，MUST NOT 被表述为墙钟占比、RSS 或收益本身；时间与内存结论仍按既有测量协议单独测量

### Requirement: Bulk performance includes the complete export lifecycle

全量性能 SHALL 以固定输入清单的冷端到端总时间为主指标，包含启动/open、发现、准备、恢复、编码、全部写出及最终 flush/close；同时记录总 CPU、峰值 RSS、首次结果、方法延迟分布和产出分类。cache 初态、容量、worker、OS page cache 状态及 sink 条件 MUST 登记。串行直接/共享 store/类内复用/并行 SHALL 单因素与组合对照；每配置至少十个独立交错重复。请求 p50 不得代替总时间除以完成工作量，analysis_steps 不变不得作为分析耗时不变的证明。

#### Scenario: A warm median appears competitive

- **WHEN** retaining store 的方法请求 p50 接近另一个工具的整包总时间除以方法数
- **THEN** 仅报告该延迟观察，直到实际测得同范围冷导出总时间才声明吞吐收益；不把 p50 乘数量当作实测总账（B10）

#### Scenario: A comparison with jadx is published

- **WHEN** 发布接近或超过 jadx 的结论
- **THEN** 保存两侧工具/构建/JVM/线程配置和完整命令，核对同一物理类/方法集合、构造器/内联差异、nested/resources 范围、输出单位及真实产出质量；无法等价的整类源码与方法产物流单列产品场景，不声明无条件等价或胜出；完整运行的重复总时间及区间支持该结论（B10）

#### Scenario: A candidate saves time by doing less recovery

- **WHEN** 候选总时间下降但有更多失败、提前停止、遗漏或 explanation_only
- **THEN** 正确性/覆盖门禁拒绝将其认定为性能收益，独立登记能力变化；性能测量不修改正文来补齐质量（B10）

#### Scenario: The same class name has several physical definitions

- **WHEN** 全物理 scope 中多个 origin 声明同一类名，而对照工具只发布其中一份或没有发布来源
- **THEN** 完整物理清单保留每个定义及其成员 multiplicity；对账使用完整来源和原始声明，不按 basename 或内容相同合并身份；另一版本独有签名、重复物理记录和对照来源未决分别统计，来源不足不能标为物理一一覆盖；同工作集耗时只能来自预先固定该工作集的运行（B01/B07/B10）

### Requirement: Optimization investigations have explicit scope and disposition

性能专项 SHALL 为每组方案保留可审查的调查档案，包含目标工作负载、必要工作与重复工作、固定证据、收益与代价假设、备选方案、受影响行为契约、实验、回退和最终处置。调查 MUST 覆盖容器访问、操作内 class/方法复用、按需查询/续扫、批处理生命周期、分层缓存、预热/预取、并行/相同计算合并以及字节/摘要/输出路径；未经测量或不存在目标需求的项 SHALL 明确标记证据缺口，不得伪装成已实现或已验证收益。

#### Scenario: A plausible optimization has no workload evidence

- **WHEN** 某方案在理论上能减少等待，但尚无实际重复访问或并发工作负载
- **THEN** 调查记录缺失证据、暂缓原因和重新进入条件，不默认实施、不填写虚构命中率或加速比

#### Scenario: An implementation is admitted

- **WHEN** 调查决定进入会改变产品行为的优化实现
- **THEN** 记录负责该方案的独立 change、受影响 specs、验证与回退范围；总专项和其它子项不重复拥有同一实现

#### Scenario: Full export has an explicit parallel workload

- **WHEN** 调用方已声明全量导出及多 worker 需求
- **THEN** 调查将其登记为具体工作负载，指定批量/并行实现的唯一子 change；其它宿主的跨请求合并缺少需求时可以单独暂缓，不能把已声明需求也标成缺失或把完成规划标为交付

#### Scenario: Investigation closure differs from feature completion

- **WHEN** 所有方案已完成调查，但部分被否决或暂缓
- **THEN** 交付记录分别列出调查结论、实际交付和未交付能力；已准入但未完成的实现不得计为完成

### Requirement: Workload measurements preserve end-to-end boundaries

评测 SHALL 区分冷单次、同 snapshot 多 class、同 class 多方法、查询与分页、超过 cache 容量的扫描、已明确的全量并行导出，以及有独立需求时的跨请求并发宿主。每组 MUST 记录进程/快照/请求生命周期、工作单位、目标顺序、预算、cache 初态和主指标，并分别给出准备/预热、请求或首次结果、完整序列总成本。全量导出 MUST 包含打开、发现、准备、计算、编码和输出关闭，不以逐方法 p50 替代总耗时。不得把库内请求、CLI 进程、不同输出单位或不同语义配置的数字混为同口径结论。

#### Scenario: Warm navigation has nonzero preparation cost

- **WHEN** 多方法导航在已打开 snapshot 和已填充 store 上测得较低请求延迟
- **THEN** 报告打开、发现和填充成本及全序列时长，warm latency 不被直接报告成冷启动或完整序列加速

#### Scenario: A one-shot scan exceeds retention capacity

- **WHEN** 工作负载只访问每个 class 一次且数据超过 cache 容量
- **THEN** 单独报告总时间、容量拒绝/淘汰/重建和内存代价，不用同方法反复命中的结果代替该工作负载

#### Scenario: CLI continuation starts a new process

- **WHEN** 每页查询都由独立 CLI 进程执行
- **THEN** 全序列成本包含重复打开和准备，不能声称复用了上一个进程的内存缓存

### Requirement: Amdahl estimates use attributable time and declared assumptions

优化优先级记录 SHALL 使用同一目标工作负载的互斥阶段时间占比、局部加速和新增开销，或明确记录缺失项。阿姆达尔估计 SHALL 区分理想上界、带假设预测和实测端到端结果；目录条目、读取字节、命中率与分析步数 MUST NOT 直接替代墙钟占比。重叠阶段和多项优化不得重复计入收益，后续决策 MUST 基于前一阶段完成后的剩余成本。

#### Scenario: Work counts prove duplication but not wall-time share

- **WHEN** 记录表明一次请求多次枚举同一目录，但没有阶段计时
- **THEN** 可以据此准入访问范围或重复工作修正，耗时占比与整体倍数仍标为未测

#### Scenario: A small fraction has a bounded ideal benefit

- **WHEN** 目标部分互斥耗时占总时长 5%，且估计假设完全消除该部分、零新增开销
- **THEN** 记录的理想整体加速上界约为 1.053 倍，并标注假设，不将局部无限加速表达为整体无限加速

#### Scenario: Several changes affect the same cost

- **WHEN** 定向访问与 cache 都减少原来的目录遍历成本
- **THEN** 通过分阶段和组合消融归因，不相加重复占比或相乘独立测得的整体加速比

### Requirement: Optimization experiments separate algorithm and policy effects

实验 SHALL 固定基线与候选构建、输入及语义配置，分开比较算法直接路径、显式保留的冷/热路径和容量/失效退化路径。与目标无关的 cache 产品、并发和输出策略 MUST 保持一致或作为独立因素报告。实验 SHALL 保存原始样本、预先声明的统计方法及退化/资源界限，并校准仪表开销；无法区分的差异必须标为收益未证实。

#### Scenario: Container and class facts caching are enabled together

- **WHEN** 实验同时减少目录读取和 CP/Header parse，工具尚不能独立控制两个因素
- **THEN** 结果只能标为组合收益，容器单项归因保持缺失，不能通过该项归因验收

#### Scenario: Instrumentation changes measured cost

- **WHEN** 阶段计时自身产生可见开销，或父子阶段计时重叠
- **THEN** 报告校准与未归因部分，采用互斥或扣除子阶段后的时间，不能将重叠时间用于占比推导

#### Scenario: The candidate does not separate from baseline variation

- **WHEN** 按预先声明的方法重复测量后，候选收益仍无法与波动区分
- **THEN** 保留所有有效样本并报告未证实；不事后挑选样本或改阈值宣称成功，启用与继续投入按调查门禁重新决定

### Requirement: Reuse and lazy execution admission preserve evidence boundaries

复用、索引、lazy 执行或续扫方案进入实现前，验收计划 MUST 覆盖 snapshot/物理 origin、原始名字、解析策略、实际语义依赖、完整性、确定性顺序、coverage、预算和取消。局部性或结果生产时机变化引起可观察语义变化时 SHALL 先由实施 change 声明，不能通过删除诊断/coverage、合并重复来源或减少验证来获得透明性结论。

#### Scenario: A lazy page stops before a malformed suffix

- **WHEN** 可停止查询未访问后缀，而原始实现曾在返回该页前访问后缀
- **THEN** 验收明确比较观察范围，未扫描范围如实保留；page、coverage 与 execution 按其各自契约报告，`page.has_more` 不等于搜索完成，不把页满自动等同取消、预算耗尽或完整无命中；完整扫描且确实无命中的空结果仍然合法

#### Scenario: A candidate index cannot prove absence

- **WHEN** 索引或预过滤无法安全排除目标，或目录仅构造出不完整前缀
- **THEN** 验收要求保留候选/未决范围并继续必要验证或真实停止，不允许跳过后报告完整 Missing/NoMatch

#### Scenario: A cached product depends on a changed environment

- **WHEN** 类名相同但物理内容、loader/view、依赖或适用规则发生影响该产品的变化
- **THEN** 验收证明旧项不代答新身份；纯物理事实不因无关配置扩大 key，环境相关结论也不因省略依赖而复用

### Requirement: Speculation and concurrency require lifecycle-specific evidence

预热/预取、批处理、并行或相同计算合并方案进入实现前 SHALL 指定独立的工作/保留/在途资源边界、输出顺序、排队与取消行为。相同计算合并 MUST 明确产品 key 的身份及实际语义依赖，并保持每个订阅者的预算、coverage、结果过滤和取消状态独立，不以共享整份报告替代共享事实。评测 MUST 包含准备及放弃成本、资源竞争、容量退化和部分输出，不得仅以 warm latency 或吞吐证明全部用户场景获益。取消隔离、失败重试及最后需求释放必须有可复现验证。

#### Scenario: Prefetched data is never used

- **WHEN** 宿主提前准备后用户改变目标或关闭输入
- **THEN** 统计未使用工作及驻留代价，验证可停止/释放，且不扩大前台请求的已扫描 coverage

#### Scenario: One shared-work consumer cancels

- **WHEN** 多个请求等待同一事实，其中一个取消而其它仍有合法需求
- **THEN** 取消者终止，其它请求仍按各自限制完成或真实失败；共享生产者失败不得使 key 永久挂起或污染后续请求

#### Scenario: Batch or parallel execution reaches a total limit

- **WHEN** 某些方法或 worker 已消耗额度且总量到达请求上限
- **THEN** 验证停止与已发布前缀，不通过更换方法、worker 或 fallback 重置总预算，不因完成顺序改变已声明的确定性契约

### Requirement: Performance evidence keeps distinct determinism checks

专项 SHALL 分别保存同执行配置的确定性对照、跨策略的语义对照及外部性能记录。既有串行及批量 workers=1 在未触发 elapsed 截止或外部取消时，同配置完整领域报告对照 MUST 继续只排除 `elapsed_millis`，保留预算计数；配置包含 cache 产品、容量及初态。新增并行路径 MUST 先由实施 spec 明确完整语义与资源归属的确定性边界，并保留独立资源总账；不得把语义 fingerprint 冒充原始报告字节一致。跨策略足额完整结果的语义对照只排除实际工作 usage、cache 状态/计数和耗时，MUST 保留身份、顺序、语义诊断、coverage、规则及输出证据。harness 阶段时间不得写入领域报告以规避该边界。

#### Scenario: Warm and direct paths spend different work

- **WHEN** 两个策略足额完成且 warm 实际少读了数据
- **THEN** 跨策略语义对照允许真实 usage 不同；两个相同 warm 初态的串行完整确定性对照仍核对预算计数，不能用语义子集替代

#### Scenario: Parallel admission changes resource ownership

- **WHEN** 新并行路径的 cache 准入次序或总额度竞争随调度发生变化
- **THEN** 按其已声明的契约保留足额完整语义、实际 usage 及中止范围；受控调度扰动必须证明总预算不突破、已执行未交付工作不丢失，差异白名单不能移除语义诊断或来源证据

#### Scenario: A deadline terminates at different physical points

- **WHEN** 真实墙钟截止在不同重复中发生于不同计算位置
- **THEN** 将其作为取消/截止响应和真实前缀的实验，另用受控停止点验证终止语义，不从完整确定性对照中任意删除结果字段

### Requirement: Optimization rollback cannot restart terminated work

每个准入方案 SHALL 提供可验证的实验撤销、运行期降级与发布回退路径。可选 cache/索引失效或容量不足时，只能在同一 snapshot、同一语义和剩余预算内转直接路径；取消或预算耗尽 MUST 保持终止。已发布前缀不得因回退自动重复发布。语义、身份、预算或确定性回归 MUST 阻止启用，不能以性能收益抵消。

#### Scenario: Optional acceleration fails with budget remaining

- **WHEN** 可选事实失效/损坏且直接路径仍有可用预算
- **THEN** 丢弃对应可选状态，有界回退并报告实际工作；不丢弃当前仍有效的已取得事实，不重复计成一次成功命中

#### Scenario: An exhausted request encounters an available fallback

- **WHEN** 请求已经终止，但禁用 cache 或改用串行可能重新开始计算
- **THEN** 返回实际停止与已处理范围，不重新创建预算或自动重跑

#### Scenario: A release candidate violates evidence or resource limits

- **WHEN** 候选更快但改变物理身份/语义结果，或超过预先声明的资源/退化界限
- **THEN** 阻止该策略启用或回退其独立改动，保留其它已验证正确性修复和可复现失败证据

### Requirement: Optimization programs close with auditable decisions

专项 SHALL 为每项调查和每个准入实现分别记录状态、证据、收益/代价及后续进入条件；每阶段后重测剩余成本。调查否决/暂缓不等于功能交付，工作计数下降不等于已证明耗时改善；尚未完成的准入子项不得在专项归档时隐藏。总专项不自动启用新策略或自动实施未准入候选。

#### Scenario: The required locality correction passes but timing benefit is unproven

- **WHEN** 不必要读取已消除、行为与资源门禁通过，但端到端耗时差异未超过测量波动
- **THEN** 交付记录分别说明访问范围修正和未证实的速度收益，保持未获启用证据的策略关闭，不编造性能成功阈值

#### Scenario: The previous optimization changes the dominant cost

- **WHEN** 一个子项完成后原热点占比下降
- **THEN** 重新排列剩余调查优先级，必要时停止后续策略，不继续沿用原热点的占比和收益预估

#### Scenario: A delivered child change does not finish the investigation program

- **WHEN** 某独立子 change 已归档并通过其正确性和工作计数门禁，但专项工作负载、原始样本、归因或其余调查处置尚未完成
- **THEN** 记录该子项已交付与专项仍未完成，不重复实施子项，也不把归档、格式验证或工作计数下降当成整个专项完成

#### Scenario: A frozen candidate has an independently reproduced correctness gap

- **WHEN** 已冻结候选在声明的目标工作负载中被反例证明会丢失搜索停止证据、误报完整结果，或输出类型非法/行为不等价的代码
- **THEN** 保留该提交作为注明缺口的历史比较臂，由独立正确性 change 修复并验收后重新冻结当前候选；性能专项不得降低行为契约或删除失败样本以通过准入

### Requirement: Agent workloads remain demand scoped across preparation and delivery

性能专项 SHALL 将核心库的导航、选定方法、查询首屏/续页及证据追问作为独立于全量导出的工作负载。核心 crate SHALL 维持按请求范围读取/计算的边界，不得通过全量恢复再过滤来实现普通单点请求。候选设计 SHALL 区分必要分析、证据构造、序列化投影与跨请求保留，复用已验证事实不能依赖可选 cache 恰好准入。默认策略的决策 MUST 同时验证继续与放弃、首条结果、实际工作、资源和真实停止。

#### Scenario: An agent requests members and then one method body

- **WHEN** 同一 snapshot 上先列举成员，再请求一个确定物理方法的正文
- **THEN** 成员步骤不恢复 Body；后续只执行所选方法及既有恢复规则实际要求的依赖，能够复用的 prepared 实现不分叉，未选择的其它方法不因性能策略被全部恢复

#### Scenario: Compact delivery and full evidence have different cost

- **WHEN** 相同请求提供必要结果及显式完整证据视图
- **THEN** 两者分别记录实际序列化与必要分析成本，最小结果保留身份、四平面和真实停止；较少输出字节不得被宣传为同产出恢复算法加速

#### Scenario: Product implementation has one owner

- **WHEN** 普通 prepared 交接、增量查询或可选证据产品进入实现
- **THEN** 由按需结果产品的契约与任务验收，本专项记录归因和处置；bulk 的 worker/总账/窗口仍由其自身契约负责，不重复实施或重复计完成

### Requirement: 导出保留首次停止原因

导出适配层 SHALL 保留操作报告记录的首次停止原因，MUST NOT 将唤醒导致的次生取消误报为原始停止。真实输出文件错误 SHALL 保留其失败优先级。

#### Scenario: 内部预算停止后输出回调看到取消

- **WHEN** worker 首先耗尽 ir_items 并取消共享操作，输出回调随后因该取消拒绝输出额度
- **THEN** 导出 SHALL 返回未完成状态，失败文档 SHALL 包含原始 ir_items 首次预算停止；没有交付 final 的文件 SHALL 仍为已确认前缀

#### Scenario: 真正的输出额度拒绝

- **WHEN** 首次停止为 Delivery 的 OutputBytes 预算拒绝，且输出回调记录该拒绝
- **THEN** 导出 SHALL 保留该错误的维度、limit、consumed、requested；未获许可记录 MUST NOT 写入文件

#### Scenario: 外部取消与文件失败

- **WHEN** 外部取消是首次停止，或输出文件写入关闭失败
- **THEN** 外部取消 SHALL 保持取消语义且不得改称预算耗尽；真实文件错误 SHALL 保持失败状态及实际 I/O 原因
