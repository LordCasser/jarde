## MODIFIED Requirements

### Requirement: One local variable's type is decided once, before its statements are built

一个局部变量（既有 `LocalVariable` 身份）的类型 MUST 在**语句被构建之前**、在既有的声明规划里决定一次，形成一个按该身份索引的类型结果，并由提升声明、就地声明、赋值、条件与返回共同消费；这些位置 MUST NOT 各自再作一次类型判定。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统处理既有 LocalVariable 身份的类型决定、声明规划与语句构建
- **THEN** 系统 MUST 满足以下全部约束：

一个局部变量（既有 `LocalVariable` 身份）的类型 MUST 在**语句被构建之前**、在既有的声明规划里决定一次，形成一个按该身份索引的类型结果，并由提升声明、就地声明、赋值、条件与返回共同消费；这些位置 MUST NOT 各自再作一次类型判定。同一个值在两条声明路径上 MUST 得到同一个类型：写在包含全部使用的区域起点上的**提升**声明与写在首个写入处的**就地**声明 MUST 一致，结论 MUST NOT 取决于遍历顺序（同一变量的两个分支先后不得改变其类型）。

#### Scenario: 完整契约 2

- **WHEN** 系统处理既有 LocalVariable 身份的类型决定、声明规划与语句构建
- **THEN** 系统 MUST 满足以下全部约束：

决定的证据 MUST 来自有限且可复核的约束域：原始 descriptor、Frame、已证明局部复制、已校验泛型声明沿实际继承路径的类型实参替换、引用赋值与全部使用位置的要求，以及入边相容的引用 phi。引用关系 MUST 绑定同次解析环境中的定义身份；源码变量分组 MUST 在类型决定前完成，拆分物理槽须有独立生命周期与使用边界证据。boolean 与窄原语继续遵循已声明转换规则，MUST NOT 从任意值链或引用约束推断 boolean。`0`/`1` 字面量 MUST NOT 独立发起 boolean 判断；目标已有合法 boolean 约束时按 `true`/`false` 适配。每个写入及使用 MUST 按共同类型决定核对，MUST NOT 只检查第一次写入或只检查声明。推导 SHALL 有界并接入同次预算与取消；不完整依赖、未决类型、已证明不兼容和执行停止 MUST 可区分，MUST NOT 通过任意 cast 或猜测声明掩盖冲突。

#### Scenario: 完整契约 3

- **WHEN** 系统处理既有 LocalVariable 身份的类型决定、声明规划与语句构建
- **THEN** 系统 MUST 满足以下全部约束：

类型未知（没有可决定的类型）或冲突（写入与已决定的类型矛盾）时，本层 MUST 终止该结构的生成，而不是发布一个猜测：受影响结构按既有 refusal 契约处理（保留 bytecode 与 origin、representation=Mixed、quality=Fallback、诊断点名相关 BCI 与物理方法），MUST NOT 发布类型矛盾的赋值（例如 `int local3; … local3 = <boolean 值>; …`）。声明的结果 MUST 区分「没有声明到期」与「声明失败（fallback 已写）」两种含义；后者之后 MUST NOT 继续写出那条赋值。本要求 MUST NOT 被读作类型保真或语义等价的声明：字面量单独构成的提升声明按其与就地路径一致的既有答案呈现，这一类型差异 MUST 被记录为边界。

#### Scenario: The two declaration paths decide the same type

- **WHEN** 一个变量由提升声明定型（它的首个写入不在包含全部使用的区域起点上），而该写入存放的值是一次对**本 body 已证明 boolean 的局部**的读取（源码形状 `boolean a = b; boolean c; if (n == 0) c = a; else c = b; if (c) …`）
- **THEN** 该声明 MUST 与就地声明路径对同一个值的决定一致：呈现为 `boolean localN`，MUST NOT 出现 `int local3; … local3 = <boolean 值>;`；把正文放进成员自己的签名后 javac MUST 接受，`boolean cannot be converted to int` 不得出现（验收 A13）

#### Scenario: The conclusion does not depend on the traversal order

- **WHEN** 同一个方法里的两个形状以交换后的分支顺序出现（`if (n == 0) c = b; else c = a;` 相对 `if (n == 0) c = a; else c = b;`），或同一变量在两条路径上分别被提升与就地声明
- **THEN** 该变量的类型、它的声明形态与它在每个使用处的拼写 MUST 与交换前一致（只有分支文本本身按源码位置不同）；依赖遍历顺序作出不同结论 MUST 使验收失败并指名该变量与相关 BCI（验收 A13）

#### Scenario: A copy chain through a boolean local keeps it boolean

- **WHEN** 提升变量的值经另一个**本 run 已判为 boolean 的局部**间接得到（源码形状 `boolean x; boolean y; if (b) { x = b; y = x; } …`），链长在有限集合内
- **THEN** 传播 MUST 让链上的每个变量与其第一个变量同型（`boolean`），MUST NOT 因为「证据在看某个写入时还没写出来」而退化为帧的 `int`；链上的每个写入同样受一致性检查（验收 A13）

#### Scenario: Every write is checked against the decision

- **WHEN** 同一变量的不同分支各有一个写入（`if (n == 0) c = a; else c = b;`，或某个分支写入一个不能拼成该类型值的形态）
- **THEN** 每一个写入 MUST 按已决定的类型检查，MUST NOT 只检查第一次写入；与决定冲突的写入 MUST 终止该结构（见「A conflicting or unknown type terminates the structure」），MUST NOT 被静默写入（验收 A13）

#### Scenario: A conflicting or unknown type terminates the structure

- **WHEN** 某个写入的值与已决定的类型矛盾，或没有任何写入能决定出可拼写的类型
- **THEN** 受影响结构 MUST 按既有 refusal 契约终止：保留 bytecode 与 origin、representation=Mixed、quality=Fallback、诊断点名相关 BCI 与物理方法；MUST NOT 发布猜测的类型、MUST NOT 为了「保持一致」而临时换一个更强的类型，也 MUST NOT 只记录日志后继续发射（验收 A13）

#### Scenario: A failed declaration is not followed by its assignment

- **WHEN** 一次局部声明因未知或冲突而不能成立（若把这种结果与「没有声明到期」混淆，调用方可能继续写出赋值）
- **THEN** 两种含义 MUST 被区分，且「声明失败」之后 MUST NOT 继续写出那条赋值；产物 MUST NOT 出现一个没有声明却被赋值的名字，也 MUST NOT 出现与拒绝原因矛盾的语句（验收 A13）

#### Scenario: The propagation stays inside the run's budget and cancellation

- **WHEN** 证据传播（工作队列）在本次运行的预算或取消检查下走到停止
- **THEN** MUST 发布既有停止形态（`outcome = Stopped`、非 `Complete` 的 `execution`、诊断点名原因与位置、`content = not_produced`），MUST NOT 继续构建、继续传播或提交部分产物；规划本身 MUST NOT 新增预算维度、MUST NOT 跳过既有计费（验收 A13、A14）

#### Scenario: The literal does not initiate the decision

- **WHEN** 提升声明的首个写入值是 `0`/`1` 字面量，且没有别的 boolean 证据（源码形状 `boolean x; if (b) { x = true; } else { x = false; } if (x) …`）
- **THEN** 两条声明路径 MUST 对同一个值给出同一个答案（保持 `int`，其使用按整数形态拼写为一个自洽、可编译、两侧执行一致的文本）；MUST NOT 重新接纳字面量作为声明的发起证据，也 MUST NOT 声称该形状的类型已与源码一致——这一差异 MUST 被记录为边界（验收 A13）

#### Scenario: The decided type is consumed at every site

- **WHEN** 一个已决定的 `boolean` 局部同时出现在自己的声明、后续赋值、条件与 `Z` 方法的返回处
- **THEN** 各处的拼写 MUST 与该决定一致（`boolean localN;`、`localN = true;`、`if (localN)`、`return localN;`），MUST NOT 在任一位置退回帧的 int 拼写或与 `0` 比较；这些位置 MUST NOT 各自重新判定该变量的类型（验收 A13）

#### Scenario: The existing controls keep their types

- **WHEN** 修正后运行由 boolean 参数或返回 `Z` 的调用提升的局部，以及一个只被 `0`/`1` 填充的 `int` 局部
- **THEN** 前者 MUST 保持 `boolean`（既有 descriptor 证据路径），后者 MUST 保持 `int`，两者继续通过编译执行对照；本修正 MUST NOT 用普遍改写成 boolean 或普遍拒绝换取反例通过（验收 A13）

### Requirement: A proved loop call return keeps its multi-call finally

系统 SHALL 仅在能证明数组循环中的正常返回、正常续接及异常重抛执行等价清理时，将这些副本恢复为一个 `finally`。输出 MUST 保持调用值的求值位置、清理顺序、异常优先级与物理来源。缺少证明时 SHALL 给出带物理位置的回退。停止 SHALL 保留原原因和已批准用量。

#### Scenario: The loop keeps normal and early return paths

- **WHEN** 已证明每轮正常续接与提前返回均执行等价的清理
- **THEN** 输出 SHALL 保持循环后继、提前返回和每轮一次的清理

#### Scenario: A call result is captured before cleanup

- **WHEN** 受保护调用在清理前保存结果，返回在清理后消费该值
- **THEN** 输出 SHALL 在原位置求值一次，并在清理后返回所保存的值

#### Scenario: All cleanup operations keep their order

- **WHEN** 三份清理已证明具有相同的读取、构造和调用效果
- **THEN** 合并的清理 SHALL 保持接收者与实参、对象生命周期和效果顺序

#### Scenario: Cleanup exceptions replace a pending return or continuation

- **WHEN** 清理抛出异常
- **THEN** 输出 SHALL 传播该异常，取代待返回值、循环续接或原异常

#### Scenario: Exception scopes and pretry effects remain distinct

- **WHEN** 数组读取在保护范围外，受保护调用的异常才会进入清理处理器
- **THEN** 输出 SHALL 保留原保护边界，保持清理正常完成后的原异常身份

#### Scenario: Origins cover every folded physical path

- **WHEN** 该 `finally` 结构经证明后发布
- **THEN** 调用、保存值、三份清理、重抛和循环边的物理位置 SHALL 可追溯

#### Scenario: Real proof stops publish no partial ownership

- **WHEN** 证明或发布阶段遇到预算、期限或取消停止
- **THEN** 结果 SHALL 保留原停止原因、位置及用量，MUST NOT 发布半个结构或来源

#### Scenario: Whole source execution and parent gaps stay explicit

- **WHEN** 报告完整源码已重编并执行对照
- **THEN** 该结论 SHALL 针对原样整类源码，未证明的其他方法或形状仍 SHALL 保留自己的回退记录

#### Scenario: A cleanup operand differs or cannot be proved equivalent

- **WHEN** 清理副本读取不同值，或任一副本的外部读取和调用效果缺少等价证明
- **THEN** 结果 SHALL 保留可定位的回退及物理来源，MUST NOT 合并这些清理副本

## ADDED Requirements

### Requirement: Runtime selection and source language target are independent

恢复请求 SHALL 独立声明运行时选择环境与源码语言目标，并在结果中分别回显。源码目标 SHALL 仅约束生成语法，不改变物理定义选择、依赖搜索顺序或解析身份；纯物理解析和纯 JVM 分析不因源码目标改变而引入源码阶段或无关失效。未注册的源码目标 MUST 明确拒绝；目标不支持的结构只能使用已证明的合法替代表达或显式降级。

#### Scenario: Same physical method with two source targets

- **WHEN** 相同 snapshot、runtime/loader、物理方法与足够预算分别以源码目标 7 和 8 恢复
- **THEN** 两次选择的 class、MR 变体及共同查询符号的依赖解析身份 SHALL 相同；输出语法遵循各自目标，报告分别回显两类版本配置。不同呈现需要的额外事实读取必须有理由，不得改变共同符号的绑定

#### Scenario: Source target cannot express a lambda

- **WHEN** Java 8 输入中的 lambda 请求以源码目标 7 呈现，且没有已证明的合法替代表达
- **THEN** 结果 SHALL 保留可定位缺口及低级事实，不发射 lambda 后声称满足目标 7，也不改选另一个 class

#### Scenario: Source configuration cannot select platform APIs

- **WHEN** 只改变源码目标，保持运行时环境及已提供依赖不变
- **THEN** 平台与用户定义的选择 SHALL 不变；源码配置不引入未提供的 Header 或联网下载

#### Scenario: Java 7 refuses unsupported whole-unit declarations with explicit reason

- **WHEN** 源码目标低于 8，且整类输入包含带方法体的接口 `default`/`static` 方法或字段/方法类型注解
- **THEN** 系统 SHALL 拒绝生成不符合源码目标 7 的整类单元并保留原始物理声明、逐方法恢复与具体拒绝原因，MUST NOT 伪造符合目标 7 的完整成功标记

### Requirement: Source types agree across declarations and uses

恢复 SHALL 在已声明有限类型域内共同检查局部、字段、参数、返回值与调用位置，保持源码声明、赋值、必要转换和重载选择一致。该域 SHALL 包含 null/具体引用合流、引用数组、已解析父类/接口关系、已声明泛型类与接口沿继承路径的实参传递。未决关系与已证明不兼容 MUST 区分；普通请求的类型恢复不自动取得编译或语义验证状态。

#### Scenario: Declared generic type flows through independent containers

- **WHEN** 同次事实证明泛型接口及实现的实参替换，元素经过字段、局部、参数和返回使用，输入分别采用平台集合和自定义泛型容器
- **THEN** 恢复 SHALL 在上述位置保持相容的具体类型与必要转换，MUST NOT 依赖容器类名特判或越过原始类型（raw supertype）擦除屏障；缺少证明的位置保留可定位缺口

#### Scenario: Reference joins preserve all incoming constraints

- **WHEN** 一个变量从 null 与可赋值引用入边汇合，并在多个有明确类型要求的位置使用
- **THEN** 声明 SHALL 满足所有入边与使用；调换分支遍历顺序不改变类型决定，不以首个写入替代全部约束

#### Scenario: Distinct lifetimes share a physical local slot

- **WHEN** 同一物理槽承载两个已证明互不重叠且没有跨界使用的源码变量生命周期
- **THEN** 恢复 SHALL 为两个生命周期分别形成一致声明；存在跨界使用或不可区分入边时不得仅靠拆名掩盖冲突

#### Scenario: Published declarations determine overload checks

- **WHEN** 泛型或局部声明的呈现改变了调用实参的源码静态类型
- **THEN** 调用 SHALL 按最终声明重新核对最具体重载与最小必要转换，确保重编后的字节码调用目标与原 class 相符；无法保持原调用语义时撤销相关转换或明确拒绝

#### Scenario: Missing hierarchy facts are not incompatible types

- **WHEN** 某个赋值关系因缺 Header 或歧义无法决定
- **THEN** 结果 SHALL 保留原始符号和缺失/歧义原因，不将其报告为已证明不兼容，也不按同名类猜测关系

#### Scenario: Same numeric BCI does not share widening proof across methods or loader definitions

- **WHEN** 同一请求内两个不同物理方法在相同数值 BCI 处触发引用拓宽检查，或父/子 loader 存在同名不同物理定义的类型
- **THEN** 拓宽证明与消费 SHALL 严格绑定各自物理方法、数值 BCI 与实际 `defining_loader` 定义链，MUST NOT 因数值 BCI 相等、类名相同或字节相同而串用证明结论

### Requirement: Source variables satisfy scope assignment and edge value semantics

在承诺的可恢复域内，源码变量 SHALL 根据值流与生命周期形成合法作用域，声明支配其全部使用，每条到达路径满足 definite assignment，合流与循环回边的赋值保持原始值关系。debug 信息 SHALL 只作为受校验命名/范围线索；系统 MUST NOT 用默认初始化、仅改名或合并物理槽掩盖未证明的使用关系。

#### Scenario: Branch values are used after the join

- **WHEN** 一个值由不同分支定义并在合流后使用，所有到达边均可证明
- **THEN** 声明 SHALL 对各分支及合流后使用可见，赋值和读取合法；缺少必要到达值时明确拒绝，不能填默认值来通过编译

#### Scenario: Loop edge assignments exchange live values

- **WHEN** 循环回边的两个或更多活跃值通过 phi 边赋值交换或形成复制环
- **THEN** 源码 SHALL 保持同时复制的值关系，必要时使用合法临时值，不能因顺序覆盖而改变下一轮值

#### Scenario: Catch or captured values cross a source scope

- **WHEN** 候选使用 catch 参数、循环局部或被捕获值，并可能跨越其源码作用域
- **THEN** 系统 SHALL 仅在合法声明/捕获关系可证明时呈现；否则保留明确缺口，不把同槽或同名误作同一源码变量

#### Scenario: Debug metadata is removed or renamed

- **WHEN** code 与值流保持不变，LVT/debug 缺失或名称变化
- **THEN** 恢复 SHALL 保持相同赋值/使用关系与行为，允许确定性名称差异；无 debug 不豁免声明合法性

#### Scenario: Edge copies do not execute on sibling transfers

- **WHEN** 一个多后继前驱到多前驱合流点的特定边需要传递 phi 值，而兄弟路径不需要这些赋值
- **THEN** 生成源码 SHALL 只在所属边执行赋值，必要临时值不能覆盖其他活跃值；不能在共享前驱或合流处无条件执行这些复制，改变未经过该边的路径

#### Scenario: A handler observes locals before the throwing instruction

- **WHEN** 已支持保护范围内的指令可能抛错，handler 使用此前局部值，而正常完成路径产生后继值
- **THEN** 源码 SHALL 保持 handler 可观察的 throw 前局部状态与原保护范围；catch 参数仅在进入 handler 后绑定，不能用它生成 throw 前赋值；无法证明该关系时明确拒绝，不重算可能抛错的定义以补值

### Requirement: Expression transformations preserve a complete conservative baseline

对可用顺序语句和临时变量合法表达的恢复域，系统 SHALL 先保持效果完整的表示，再提交表达式合并。一次转换 MUST 共同核对消费位置、所有吸收效果、执行次数、控制与异常归属及来源；候选拒绝不丢失已经存在的有效表示。全局预算或取消停止 MUST 保持真实停止，不通过回退继续额外分析或发射。

#### Scenario: Rejected sugar preserves a legal sequential representation

- **WHEN** 前后缀更新、赋值值或多消费点候选不能合并，但同次已有顺序语句与临时值完整表达原效果且满足源码目标
- **THEN** 恢复 SHALL 交付该保守表示，保留旧值与更新的次数和顺序，不仅因糖化失败而删除效果或伪造默认值

#### Scenario: A consumer fails after an update was considered for absorption

- **WHEN** 候选计划吸收字段、数组或局部更新，随后其消费语句不能成立
- **THEN** 系统 MUST 撤销该候选的吸收和改写；原更新仍有可靠语句或明确低级呈现与 origin，不能留下一份静默少执行更新的源码

#### Scenario: Short circuit and throwing operands retain their positions

- **WHEN** 候选涉及短路分支、调用、数组访问或可能抛错的操作数
- **THEN** 恢复 SHALL 保持条件执行及异常顺序，不为增加临时变量而提前执行分支效果，不重复求值左值地址或移动至另一 handler 范围

#### Scenario: Global stop is not a local candidate refusal

- **WHEN** 候选检查或输出准入发生预算耗尽或取消
- **THEN** 请求 SHALL 停止并报告原始原因，保留按已有合同已经提交的内容；未提交候选不得部分发布，也不得在停止后重新发射基线

#### Scenario: Throwing operands preserve the first observable failure

- **WHEN** 接收者、索引、RHS、cast 或调用实参在不同受控输入下分别抛错
- **THEN** 转换 SHALL 保留原求值次数、此前可见效果、首个异常及其 handler 归属；不能因正常输入返回相同就接受改变异常顺序的候选

#### Scenario: Numeric or lifecycle boundaries constrain a transformation

- **WHEN** 候选涉及窄化、溢出、装箱拆箱、浮点值、类初始化、volatile、monitor 或未初始化对象
- **THEN** 系统 SHALL 按实际涉及的操作保持原数值和生命周期语义，包括适用的 NaN/有符号零；没有足够证明的域保持原有表示或明确拒绝，不以普通纯表达式规则放宽

#### Scenario: A legal sequential baseline is available without expression sugar

- **WHEN** 承诺域的局部更新/赋值值多消费或普通字段/数组/调用参数组合已有合法类型、变量、控制及异常边界，表达式糖化尚未支持或被拒绝
- **THEN** 系统 SHALL 能交付完整的顺序语句及必要临时值，保持每次接收者/索引/RHS/参数计算的次数和先后、旧值、窄化与首个异常；不能仅因没有漂亮表达式退回整方法 fallback。未证明的特殊生命周期或类型域仍按原边界拒绝

### Requirement: Structured regions compose through owned entries and exits

在可约控制流、闭合普通 named catch、可证明入口与延续的域内，循环、分支、catch 及 break/continue/return/throw SHALL 根据实际块归属、出口目的地、跨边界值与异常范围组合。组合 MUST 保留操作次数、执行顺序与异常处理优先级，不以某个子结构单独成功推导整体成功。

#### Scenario: Supported loop and catch structures are nested

- **WHEN** 已支持循环与分支分别出现在普通 catch 的保护体或处理体中，且归属、入口、延续和异常边界满足声明域
- **THEN** 结果 SHALL 保留完整组合及非局部退出；增加无关前后语句或改变变量名字不使同一合同退回样例专用路径

#### Scenario: Transfer targets a particular enclosing loop

- **WHEN** 子区域通过 break 或 continue 指向特定外层循环，或经正常路径 return/throw
- **THEN** 呈现 SHALL 保持原目的地和先行效果；不能将外层退出误写成内层退出或丢失返回前操作

#### Scenario: Foreign entry or overlapping ownership invalidates composition

- **WHEN** 外部边进入子区域内部、两个候选重复拥有块、出口未决，或异常范围不满足组合条件
- **THEN** 系统 SHALL 拒绝该组合并保留低级事实和原因；候选失败不能污染后续归属或发布只覆盖部分实际路径的成功结构

#### Scenario: Nested regions retain handler and transfer semantics

- **WHEN** 域内区域组合包含多个 handler 或经过已支持的 finally/TWR/monitor 子结构
- **THEN** 系统 SHALL 保留 throw site 的保护范围、handler 优先级及 return/throw/清理行为，跨区域值仍满足变量和效果合同；未支持嵌套保持拒绝，不能由单个子结构成功推导整体成功

### Requirement: Class projections commit declarations and affected uses together

类级恢复 SHALL 在所声明的覆盖范围内共同核对声明、调用/创建点、隐藏成员、捕获和初始化顺序，然后原子提交一项完整投影。未证明所有相关使用、外部可见性或构造效果时，MUST 保留有效原成员或显式拒绝。源码投影 MUST NOT 删除原始物理事实与查询关系。

#### Scenario: One anonymous class has multiple allocation sites

- **WHEN** 同一匿名或嵌套类有多个已纳入范围的创建点，其中一个点的捕获或构造顺序无法证明
- **THEN** 系统 SHALL 撤销整项相关投影，保留各点有效原表示或缺口，不只隐藏子声明而留下未改写引用

#### Scenario: Generic declaration and callers form one projection

- **WHEN** 类级恢复准备改变泛型类头、方法或字段声明，且相关调用或赋值受该变化影响
- **THEN** 声明与连通分量内所有受影响的已覆盖使用 SHALL 一起通过类型和调用检查后原子提交；任一失败不产生半项改写

#### Scenario: Synthetic member may have callers outside the covered range

- **WHEN** accessor、bridge 或合成 helper 在当前类无剩余未投影调用，但处于开放世界外部可见、存在依赖缺失或使用扫描因预算/取消停止
- **THEN** 恢复 SHALL 保留该可访问成员或明确受限输出范围，MUST NOT 仅凭合成标志或局部无引用将其当作全局零使用隐藏

#### Scenario: Platform and inherited bridge contracts require exact raw member identity

- **WHEN** 合成 bridge 候选对缺失的平台接口（如 `java/lang/Comparable`）或已提供的父接口检查擦除契约
- **THEN** 平台契约兜底 SHALL 仅在完整搜索 clean-Missing 且原始成员名与描述符精确匹配时生效；若提供了输入定义则 SHALL 按真实声明核对，不匹配时继续检查其余父接口或保守保留物理方法

#### Scenario: Initializer projection preserves construction and exception order

- **WHEN** 字段初始化准备从静态初始化器或构造器组中提取至字段声明处
- **THEN** 只有类/接口初始化阶段、构造委托链、字段声明次序、可见写入与首个异常顺序全部保持一致时才可提交；跨越外部调用、可抛错操作或后声明字段前向读取的赋值 MUST 保留在原初始化块或构造器体内

#### Scenario: Projection stops before commit

- **WHEN** 类级转换在读取相关使用、检查依赖（含嵌套 helper 或外层闭合链）或提交前耗尽预算、超时或取消
- **THEN** 结果 SHALL 保留原始类型化停止原因、诊断和已提交内容，停止后不再启动后续依赖 Body/IR 分析，未提交转换不得局部隐藏声明或修改调用

#### Scenario: Independent committed projections survive a later member failure

- **WHEN** 一项闭合投影已经提交，另一项互不依赖的成员或候选随后局部拒绝或停止
- **THEN** 系统 SHALL 保留允许交付的已提交内容及其来源并如实报告 partial；同一投影中相关使用失败则不能发布半项改写，全局停止后不读取新 Body 或重建整类基线

#### Scenario: Projection candidates overlap in edits or hidden members

- **WHEN** 两个候选准备改写同一物理槽位、交叠作用域或共同隐藏同一成员
- **THEN** 系统 SHALL 在提交前检测冲突并拒绝矛盾组合，不得交付相互覆盖的半项结果

#### Scenario: The observable domain is narrower than all Java behavior

- **WHEN** 使用闭包仅覆盖已声明类族或受控调用，ABI、反射、序列化或类名可观察性尚未验证
- **THEN** 结果及验收 SHALL 明确该范围，不把当前无引用、依赖缺失或扫描停止当作全局不存在使用，也不宣称生成包可直接替换原应用

### Requirement: Recovery inputs and entry contexts preserve trusted provenance

恢复入口 SHALL 以同次读取的物理方法、事实、环境与配置形成可核对决定。相同事实和等价词法/投影上下文下，不同入口 SHALL 作出一致语义决定；可选 evidence 的选择不改变已决定源码。公开底层入口接受的外供断言 MUST NOT 冒充本次读取证明，矛盾输入不得用于可信产物绑定。

#### Scenario: Equivalent method and class contexts are compared

- **WHEN** 方法、bulk 与类入口具有相同物理事实、完整环境、源码目标和等价词法/投影上下文及足够预算
- **THEN** 语义决定 SHALL 一致，方法级父类字段写入、引用重载消歧、接口 `super` 调用与已声明泛型类型证明 MUST 在单方法、批量与整类入口间按同一环境事实供给执行，不得因缺少外层类组装上下文而静默跳过方法级证明；类级声明折叠、缩进或匿名投影造成的合法文本差异有明确来源，各 map 绑定各自文本

#### Scenario: A caller supplies inconsistent facts or proof context

- **WHEN** 底层恢复入口收到与实际方法/声明/环境矛盾的 facts、subject 或未经可信路径证明的预览输入
- **THEN** 系统 SHALL 拒绝矛盾输入，或明确隔离为不能参与可信决定和产物绑定的预览来源；MUST NOT 仅因输入字段可构造就签发可信绑定

#### Scenario: Optional evidence stops after source commitment

- **WHEN** 相同恢复配置产生已提交正文，但额外选择的 evidence 在物化时预算停止
- **THEN** 核心正文及主体身份 SHALL 保留其原决定，证据载荷与请求 execution 如实报告停止；不得修改正文或把未完成证据标为完成

#### Scenario: A family projection needs origins without requesting a public map

- **WHEN** 等价类级上下文和充分预算下，essential、source_map-only、all 三种选择进入需要精确 BCI origins 的类族投影
- **THEN** 必要内部证明 SHALL 独立于公开 map 发布按需取得，三者保持同一类族决定与逐字节一致的正文；真实缺失证明仍拒绝

#### Scenario: Raw JVM names and descriptors cross the recovery boundary faithfully

- **WHEN** 类、字段、方法、类型参数、枚举常量体或嵌套路径的原始名称/descriptor 含合法增补字符（supplementary MUTF-8）、Java 7/8 单独 `_`、字面 `$`、源码不可表达名称或损坏 MUTF-8
- **THEN** 物理身份、描述符配对、常量唯一性与 `InnerClasses` 边核验 SHALL 始终使用原始 MUTF-8 字节（不以标准 UTF-8、lossy 字符串或字面 `$` 猜测嵌套替代物理键）；合法名称在共享严格命名边界解码拼写，不可表达名称使用带 raw 证据的一致别名或明确拒绝，损坏 MUTF-8 按解码错误边界报告而不伪造 Complete

#### Scenario: Two dynamic sites share a constant-pool entry

- **WHEN** 同一物理方法的两个不同 BCI 引用同一 invokedynamic CP entry，或部分未闭合引用触发整方法 bytecode quote
- **THEN** 最终消费与来源 SHALL 按物理方法及各自 BCI/CP 独立区分；若整方法回退为 quote，SHALL 保留完整指令包络并撤销被丢弃候选的已呈现状态

### Requirement: Recovery evidence bindings distinguish semantic context and implementation

恢复 evidence 的产物绑定 SHALL 包含适用物理主体及来源、完整运行环境、源码目标、词法/投影语义配置、确切文本身份及解析/恢复语义版本。格式 schema、cursor schema、包版本、支持的 major 上限和构建来源 SHALL 按其实际含义区分；同包版本或相同文本 MUST NOT 独立证明 evidence 可互认。

#### Scenario: Same text is recovered under a changed parent environment

- **WHEN** 输出文本相同，但父 domain 的 roots/prefix/delegation 或依赖 snapshot 改变，调用方持有旧产物绑定
- **THEN** 新请求 SHALL 按完整环境/依赖身份拒绝不匹配旧绑定，不把新证据附着到旧上下文的产物

#### Scenario: Proof semantics change without a package version change

- **WHEN** 两个构建的包版本与输出文本相同，但解析或恢复证明语义发生变化
- **THEN** 其适用语义标识 SHALL 可区分，旧绑定不得静默互认；不能仅以 registered major 上限或未更新的规则表判定一致

#### Scenario: Presentation semantics change but evidence selection alone does not

- **WHEN** 请求改变源码目标或影响语义的词法/投影配置，或仅改变可选 evidence 类别
- **THEN** 前者 SHALL 按适用配置拒绝旧绑定；后者保持主体与正文身份，独立报告所选 evidence 的载荷范围，不因选择不同改变恢复决定

### Requirement: Class source provenance is bound to the complete source unit

请求类级来源时，系统 SHALL 为已交付的声明、语句、派生和降级片段提供绑定该类单元文本身份的来源范围，复用物理定义/方法/BCI 与 metadata 证据。范围 SHALL 使用明确的 UTF-8 byte 半开坐标；缺口与未完成映射显式报告，MUST NOT 把方法局部 map 当作整类 map 或仅凭局部 derived spans 声称覆盖完整。

#### Scenario: Formatting and repeated edits change class offsets

- **WHEN** 类文本包含缩进、声明折叠、多处重复代码片段、非 ASCII 或 4 字节非 BMP 增补字符
- **THEN** 已提交来源区间 SHALL 精确对应最终类文本并位于合法 UTF-8 字符边界，文本摘要与区间一致，不将未平移的方法局部坐标直接当成整类坐标

#### Scenario: Structured single-pass class emission avoids substring splicing and preserves single-segment type-use refusal

- **WHEN** 类级恢复将已证明的声明装饰（含限定路径上的类型注解）、成员重写、内联嵌套单元与隐藏合成成员组装为完整类文本及来源映射
- **THEN** 系统 SHALL 由结构化类单元模型单遍同步写出 UTF-8 文本、输出字节计费与半开字节来源区间，MUST NOT 依赖对已渲染声明文本做未锚定子串替换或前后缀字节差分来回推坐标；当类型注解作用于无包名单段引用类型（如 `Lt;`）且无法证明外部注解 `@Target` 时，系统 SHALL 继续按 JLS §9.7.4 拒绝将该类型注解发射为歧义修饰符前缀，同时允许合法多段限定类型在精确目标段上结构化放置注解

#### Scenario: One projection combines several physical sources

- **WHEN** accessor、枚举常量专属类体、匿名或成员类投影把不同物理定义/方法的片段组合成一段 Java
- **THEN** 映射 SHALL 保留多个实际物理来源及派生关系，相同 BCI/CP index 在不同物理主体下不合并为同一位置

#### Scenario: A declaration comes from metadata rather than an instruction

- **WHEN** 类/字段/方法声明、签名或注解来自 metadata
- **THEN** 映射 SHALL 使用其实际属性/CP/声明来源，不伪造 BCI；不可映射范围说明缺口，普通标点可随所属语法片段定位

#### Scenario: Class source mapping is not requested or cannot finish

- **WHEN** 类正文已决定，而映射未请求或在物化时停止
- **THEN** 正文 SHALL 不因可选映射改变，map 状态明确区分未请求、部分和完成，只交付绑定本份文本的有效范围，停止不引发新 Body 分析
