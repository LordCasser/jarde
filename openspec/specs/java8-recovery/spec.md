# java8-recovery Specification

## Purpose
在 Java 8 RuntimeProfile 下，将有可靠 IR 证据的历史与 Java 8 字节码恢复为可读 Java 结构，同时保持求值顺序、异常、副作用和原始引用事实。

## Requirements

### Requirement: Evidence-gated Java 8 recovery

系统 SHALL 仅在对应 IR、descriptor、异常/effect 和编译器模式前置条件满足时启用 Structured recovery；证据不足时 MUST 返回 representation=Mixed/Bytecode、quality=Conservative/Fallback，并说明缺失条件。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试从 IR、descriptor、异常/effect 与编译器模式证据恢复并呈现 Java 8 方法
- **THEN** 系统 MUST 满足以下全部约束：

系统 SHALL 仅在对应 IR、descriptor、异常/effect 和编译器模式前置条件满足时启用 Structured recovery；证据不足时 MUST 返回 representation=Mixed/Bytecode、quality=Conservative/Fallback，并说明缺失条件。值的正确性 SHALL 按生成代码实际求值的位置与顺序验证，嵌套表达式不能以其原始生产位置代替当前求值位置；当一个算术的结果作为另一个算术的操作数时，呈现 MUST 使用该操作数自己的值并保留这一嵌套，MUST NOT 省略外层运算、也不得把某个操作数改写成另一种运算（例如把 `i * (2 - d * i)` 写成 `i * 2 - d * i`）。**该嵌套也 MUST 体现在输出文本的分组上**：表达式树到文本的转换 MUST 按运算优先级与结合性补足括号（或写成不依赖默认结合的形式），使文本解析回同一棵树；仅凭「树是对的」不满足本要求，因为调用方收到的是文本。分组 MUST 按子表达式所在的**语法位置**判定，而不只按它的父运算符：同一个子表达式写在调用或字段读取的 receiver、方法引用限定符、一元操作数与数组位置时 MUST 同样保持自己的分组（例如 `return (a + b).substring(1);` 的接收者），而 Java 语法已经界定该子表达式的位置（调用/构造实参、下标、lambda 体）MUST NOT 增加无谓括号。层不能证明某操作数的值或求值点时 MUST 拒绝该区域而不是呈现，并保留被拒区域的 bytecode 与 origin；quality、content、execution 等结构性平面 MUST NOT 代替这一证据。fallback MUST 保留被省略表达式所依赖的可观察生产者及其物理 origin，包括字段读取、类初始化与可能抛异常的操作。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试从 IR、descriptor、异常/effect 与编译器模式证据恢复并呈现 Java 8 方法
- **THEN** 系统 MUST 满足以下全部约束：

证据选择只改变可选证据的物化与交付，不改变规则前提、值/控制流/effect 验证、Structured 接受集或拒绝决定。规则验证仍必须完整执行到本次请求允许的范围；完整证据选择 SHALL 保留本 requirement 原有的全部审计语义，任何较精简选择都必须交付核心缺口、拒绝原因、可观察生产者及可按精确产物重建的 origin。关闭详细规则、区域、命名或映射明细 MUST NOT 改变正文、名称、类型、分组、求值顺序、quality/content 或拒绝范围；若详细证据本身在正文提交后停止，必须单独报告证据覆盖与真实 execution。

#### Scenario: 完整契约 3

- **WHEN** 系统尝试从 IR、descriptor、异常/effect 与编译器模式证据恢复并呈现 Java 8 方法
- **THEN** 系统 MUST 满足以下全部约束：

本 capability 中有关规则审计记录及公开 source map 的交付要求统一遵循所选证据范围：完整选择继续执行原场景的全部交付断言；未选择时保留内部依据、核心拒绝与可核对的产物绑定，不构造完整公开明细。所有模式的值、类型、分组、求值顺序、异常与副作用要求不受选择影响。

#### Scenario: Java 8 lambda and method reference

- **WHEN** invokedynamic 符合已验证的 LambdaMetafactory 形态且实现 handle、SAM descriptor 和 capture 可追溯
- **THEN** 输出可读 lambda/method reference，并保留 bootstrap/use-site/origin evidence；任意 bootstrap 不得套用该模式（验收 A04）

#### Scenario: String concatenation order

- **WHEN** IR 证明 StringBuilder/StringBuffer 拼接模式及每个转换的求值顺序
- **THEN** 输出拼接表达式或等价结构，不重复调用、移动可能抛异常的操作或丢失转换语义

#### Scenario: Generic output without a compiler-specific match

- **WHEN** 方法已满足支持范围内的普通控制流、类型与 effect 前提，但没有命中编译器语法糖规则
- **THEN** 仍能生成带稳定名称与 source map 的通用 Java 表达；不得仅因没有语法糖匹配就放弃已证明的基础结构或声称恢复了原始源码写法

#### Scenario: Loop header has observable effects

- **WHEN** 可恢复循环的条件或 header 包含调用、读取或可能抛异常的操作
- **THEN** 输出保持这些操作在每条正常/异常路径上的执行次数与次序；不能把每轮执行的操作移到循环外，证明不足时保留可靠表示与降级原因

#### Scenario: A loaded value survives a later local write

- **WHEN** 一个值经 load 留在 operand stack 上，原 local 随后被 iinc/store 覆盖，旧值之后才被 return、调用或条件消费
- **THEN** 恢复 SHALL 使用 load 时的 SSA 值，不重新读取已经改变的 slot；例如 `return x++` 必须返回递增前的值，不能因结构可识别而标记语义不同的 Java 为 Structured

#### Scenario: A consumer falls back after reading a call result

- **WHEN** 调用结果的消费者属于未证明的 cast/field/其他形态，消费者最终不能生成表达式
- **THEN** 生产者调用及其求值顺序 SHALL 保留为可靠语句或完整 fallback 范围与 origin；不能先省略生产者，再仅引用消费者 BCI，不能因 quality=Fallback 就丢失 effect

#### Scenario: A nested expression is evaluated after a local write

- **WHEN** 一个局部变量先参与子表达式求值，其后被写入，而该子表达式的结果更晚才被消费，例如 `(x + 1) + ++x`
- **THEN** 输出 SHALL 保留先前子表达式的值；输入 7 时若生成可执行 Java，结果必须为 16。无法证明时 MUST 明确降级并保留相关生产者/消费处证据，不能生成返回 17 的 Java/Structured，也不能因子表达式原始 BCI 位于写入前而放行

#### Scenario: A refused cast depends on a static field read

- **WHEN** `getstatic External.value; checkcast String; areturn` 的 cast 不能可靠呈现，字段读取可能触发类初始化或异常
- **THEN** 输出 SHALL 保留字段读取的语句或完整 fallback 引用，并为读取 BCI、消费 BCI 和物理方法提供 source map；仅保留 cast/return 或独立的字段识别记录不满足产物的 effect 与来源完整性。无需执行类初始化或读取无关 Body 来保留此证据

#### Scenario: An arithmetic operand is the result of another arithmetic

- **WHEN** 字节码把一个算术的结果作为另一个算术的操作数，例如 `iload_1; iconst_2; iload_0; iload_1; imul; isub; imul; istore_1`（源码形状 `i = i * (2 - d * i)`）
- **THEN** 呈现 MUST 使用该操作数自己的值并保留嵌套，输出 `local1 * (2 - arg0 * local1)`；MUST NOT 省略外层 `imul` 或把 `isub` 的常量左操作数写成乘法（`local1 * 2 - arg0 * local1`），因为那会计算另一个值

#### Scenario: A presented body computes what its bytecode computes

- **WHEN** 受控 fixture 以一组输入（至少包含 `d = -1` 与一个正向输入）分别执行原 class 与呈现文本
- **THEN** 每个输入的返回值/可观察行为 MUST 与原 class 相同；`d = -1` 时原 class 返回 `-1`，呈现文本不得返回 `-81`。呈现被拒绝时改由拒绝边界验收，不给「未生成 Java」留通过路径

#### Scenario: An unproven arithmetic operand is refused

- **WHEN** 层无法证明某个算术操作数的值或它实际被求值的位置
- **THEN** 该区域 MUST 拒绝并保留 bytecode 与 origin（representation=Mixed、quality=Fallback、拒绝诊断点名相关 BCI），MUST NOT 省略该操作数或换一个定义后继续呈现；拒绝产物按既有 refusal 契约可定位

#### Scenario: The structural planes do not stand in for this

- **WHEN** 一份产物报告 quality=Structured、content=contains_statements、execution=complete 且没有诊断
- **THEN** 这些平面 MUST NOT 被当作值正确性的证据；本 requirement 的证据只能是受控执行对照，或对相关操作数值与求值点的证明。已知反例表明同时满足上述三个平面的产物仍可计算与字节码不同的值

#### Scenario: Grouping survives printing

- **WHEN** 表达式树把一个优先级更低或结合方向不同的子表达式放在某个运算的操作数位置，例如 `a * (2 - b * a)`、`a - (b - c)`、`a / (b * c)`、`a - (b + 1) * 2`
- **THEN** 呈现文本 MUST 保持该树的分组：打印时按运算优先级与结合性补足括号（或等价地写成不依赖默认结合的方式），使文本按 Java 语法解析回同一棵树；MUST NOT 依赖默认优先级与结合性直接拼接子表达式。四个形状中的每一个都必须解析回原树，且以受控执行对照验收（`a * (2 - b * a)` 已实测被打印成 `arg0 * 2 - arg1 * arg0`，其余三个同样丢失分组）

#### Scenario: A receiver keeps its own grouping

- **WHEN** 呈现把某个子表达式写在调用或字段读取的 receiver 位置，例如受控样本 `return (a + b).substring(1);`（receiver 是拼接链构造的加法表达式）
- **THEN** 文本 MUST 保持该 receiver 自己的分组，输出 `return (arg0 + arg1).substring(1);`；MUST NOT 直接拼接成 `return arg0 + arg1.substring(1);`——后者按 Java 语法解析为 `arg0 + (arg1.substring(1))`，是与字节码不同的程序（已实测：该文本编译执行后在 `("a", "bc")` 上返回 `"ac"`）

#### Scenario: Grouping is decided per position

- **WHEN** 打印机把子表达式写入任意位置（二元操作数、调用与构造实参、调用 receiver、字段 receiver、方法引用限定符、数组与下标、一元操作数、lambda 体）
- **THEN** 该位置需要分组时才补括号，Java 语法已经界定该子表达式的位置 MUST NOT 增加括号；判定 MUST 按位置作出，不能只看父运算符是哪种二元运算，也不能因为某个位置由同一个打印臂写出就认为它已受检

#### Scenario: A receiver's text is executed, not inferred

- **WHEN** receiver 受控样本的原 class 与呈现文本在各自正确签名下分别编译执行，输入为 `("a", "bc")`
- **THEN** 两侧返回值 MUST 相同：原 class 返回 `"bc"`，呈现文本 MUST NOT 返回 `"ac"`；呈现被拒绝时改由拒绝边界验收（拒绝范围、被引用 BCI 与物理方法映射），不给「未生成 Java」留通过路径

#### Scenario: Essential and complete evidence use the same rule decision

- **WHEN** 同一不可变方法在足够预算下分别请求默认精简结果与完整规则/区域/映射证据
- **THEN** 两次都执行相同的规则前提验证，正文、名称、类型、分组、求值顺序、Structured/拒绝决定和核心缺口逐字一致；完整选择只增加可定位审计记录

#### Scenario: A minimal result still retains a refusal boundary

- **WHEN** 某区域因未证明值、求值点、转换或 effect 被拒绝，调用方关闭详细规则记录
- **THEN** 结果仍保留拒绝区域、原因、相关可观察生产者和可重建 origin；关闭明细不得把拒绝区域变成 Java、删除字段/调用/类初始化等 effect，或升级 quality/content

#### Scenario: Cross-method evidence remains reconstructible

- **WHEN** accessor、lambda、callee 或静态字段的规则证据被精简交付，正文仍引用其结果
- **THEN** 核心结果保留重建所需的 caller/callee 物理身份、BCI/CP 和派生关系；后续在新预算中展开明细时只能绑定同一确切产物，不能凭同名成员或相同 BCI 改指向

#### Scenario: Detail delivery stops after a committed artifact

- **WHEN** 正文已提交，随后选择的详细规则/区域/映射记录因预算或取消停止
- **THEN** 已提交正文及其语义质量保持不变，详细证据报告实际前缀/未完成和费用，整体 execution 诚实为非 Complete；不得删除正文、补造完整审计或把证据停止解释为恢复拒绝

#### Scenario: Full evidence preserves every original audit scenario

- **WHEN** 调用方选择完整证据模式并给予足够预算
- **THEN** 本 requirement 现有每个规则场景的原有输出、source map、拒绝和受控行为验收全部继续成立；精简模式不得成为绕过任一场景的替代成功路径

### Requirement: Historical and Java 8 compiler patterns

系统 SHALL 覆盖已验证的 synthetic accessor、inner/local/anonymous capture、bridge、enum/enum switch、try-with-resources、default/static interface、synchronized/finally 和构造器/字段初始化模式；编译器来源未知时 MUST 使用 generic JVM semantics。对于嵌套 enum，系统 SHALL 仅在完整证明父类/enum 与 child enum 的词法成员关系、选定物理定义和 child 的完整 enum 声明组后，将 enum 声明放回其实际 owner；类名中的 `$` 本身 MUST NOT 被用作成员关系证据。无法证明任一环节、表被截断或请求停止时 MUST 拒绝整个相关子树的内联投影并保留物理类报告，不得发布部分嵌套源码。普通 enum 的接口列表仍按 class header facts 输出；该要求不把枚举常量匿名类体视为普通 enum 声明的一部分。

#### Scenario: Nested enum hierarchy is restored at its lexical owners

- **WHEN** 一个完整 Java 8 类家族包含 `Outer.Inner` 和 `Outer.Inner.Deep` 两级嵌套 enum；每级选定定义唯一，class/member facts 具有相互一致的 `InnerClasses` owner/name/flags，且每个 enum 的常量组完整获证
- **THEN** 完整源码 SHALL 在 `Outer` 与 `Inner` 的词法位置声明 `Inner`、`Deep`，对外可通过 `Outer.Inner` 与 `Outer.Inner.Deep` 引用；三方源码按 Java 8 编译后，原始 API consumer SHALL 编译并与原始 class 行为一致

#### Scenario: Dollar-named top-level class remains top-level

- **WHEN** 物理类名包含 `$`，但没有完整且一致的 InnerClasses 成员关系证明其属于当前父类型
- **THEN** 系统 MUST NOT 根据 `$` 将其改写为嵌套 enum；保持独立物理类输出或按现有策略拒绝项目级内联

#### Scenario: Incomplete or conflicting nested enum evidence is rejected atomically

- **WHEN** owner 与 child 的关系行缺失、重复、冲突，child 定义不唯一，enum 组不完整，class/member table 截断，或预算/取消使证明停止
- **THEN** 系统 MUST 拒绝该 owner 下相关 enum 子树的源投影，不得只内联部分深度或部分 enum 常量，并 SHALL 保留每个可读取物理 class 的独立报告及拒绝/停止事实

#### Scenario: Interface declaration remains attached to the enum

- **WHEN** 完整 enum class header 声明一个或多个接口，且没有涉及常量专属匿名类体
- **THEN** 源声明 SHALL 保留 `implements` 接口列表；无接口 enum SHALL 不获得推测接口，普通实现接口的 class 仍按 class kind 输出

#### Scenario: Synthetic accessor recovery

- **WHEN** accessor 的 flags、body 和调用适配满足已验证模式
- **THEN** Java 输出可显示直接字段访问，同时 X1 保留调用 accessor 和 accessor-to-field 两条原始边（验收 A12）

#### Scenario: Missing debug metadata

- **WHEN** Java 8 方法没有 LVT 或 LineNumberTable
- **THEN** 恢复使用确定性 arg/local 名称或 Conservative 输出，不因缺少 debug metadata 伪造源码作用域（验收 A10）

### Requirement: Semantics-preserving fallback

恢复 MUST 保留异常优先级、资源关闭/抑制异常、monitor、类初始化和副作用顺序；未获本规范明确的完整源码变换证明的不可约 CFG、非法 Java 名称或不满足模式时 MUST 降级，不生成伪等价空代码。明确受证的条件初始int前缀循环仅按其独立要求恢复，不将该例外推广至其它不可约图。

#### Scenario: TWR and exceptional close

- **WHEN** 方法包含 try-with-resources 的正常和异常 close 路径
- **THEN** 输出保留 close 顺序、primary/suppressed exception 关系；无法证明时返回 representation=Mixed/Bytecode、quality=Conservative/Fallback 和诊断

#### Scenario: Unstructured control flow

- **WHEN** 方法的区域恢复遇到没有明确完整变换证明的不可约 CFG 或交叉异常区域
- **THEN** 结果保留可靠低级结构和 origin，不能输出空 body 或成功 Structured 标志；若扫描完整，coverage 仍可为 CompleteWithinSchema，只有扫描失败才为 Partial（验收 A13）

### Requirement: Read-only IR handoff owned by jarde-jvm

恢复层 SHALL 只通过 `jarde-jvm` 自有的只读载荷取得一个方法请求的真实 IR（canonical CFG、frames、SSA/effects 及其 origin），该载荷 MUST 就是该次运行发布的那三张表本身，MUST NOT 由 `MethodAnalysisReport` 的摘要字段重建，也 MUST NOT 给恢复侧留下可变访问或伪造表的构造路径。所有权 SHALL 为“一次请求产生一份载荷、调用方在其作用域内以 `&` 交给恢复层”；交接 MUST NOT 重复运行 P2、重复计费或改变既有停止/取消语义。恢复侧实现（`jarde-java`）只在 1.3 随首个真实闭环创建，1.1 不为它建通用 backend trait、动态 pass 注册或跨层 IR 抽象。

#### Scenario: Recovery input is the published table

- **WHEN** 一个方法请求跑到某阶段并发布了 canonical/frames/SSA 表
- **THEN** 恢复侧能读到这些表的只读内容（块/边/throw site/handler row/帧/值/phi/effect 与 origin），且其中至少一个量（例如块数、BCI 或 phi 数）在报告里没有对应字段

#### Scenario: Stopped or refused run

- **WHEN** 请求因预算、取消或环境被拒而停止
- **THEN** 载荷只含停止前已发布的那部分表（环境被拒时为空载荷），报告保持原有阶段/执行/诊断语义，且两个入口对同一请求的计费与停止一致

#### Scenario: Accessor evidence is demanded through the public entry

- **WHEN** 公开恢复入口决定检查某个 accessor 候选
- **THEN** callee 声明/Body/CP SHALL 绑定到实际物理定义并由同一请求预算按需读取，报告读取 reason；普通方法不因此预装其他 Body。没有可靠 callee 证据时保留原调用和拒绝原因，低层 API 的独立成功不能替代公开入口的呈现验收

### Requirement: Recovery artifact content is observable independently

恢复报告 SHALL 返回 `content`，取值为 `not_produced`、`explanation_only`、`contains_statements`。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统处理恢复报告与产物交付
- **THEN** 系统 MUST 满足以下全部约束：

恢复报告 SHALL 返回 `content`，取值为 `not_produced`、`explanation_only`、`contains_statements`。该字段 SHALL 描述最终交付产物：Stopped 为 not_produced；Produced 且只有包装、理由、BCI 引用等说明为 explanation_only；Produced 且含至少一个实际发射的 Java 语句为 contains_statements。Produced MUST 仅表示产物已交付，不能解释为存在语句、语义完整、可编译或已验证。

#### Scenario: 完整契约 2

- **WHEN** 系统处理恢复报告与产物交付
- **THEN** 系统 MUST 满足以下全部约束：

声明、赋值、调用、return 和控制流语句均可构成 contains_statements；该分类不改变 representation、quality、syntax、coverage、execution 或验证状态。分类 MUST 不依赖注释剥离、token 相似度或调用方二次解析文本。库与 CLI SHALL 返回同一分类。

#### Scenario: 完整契约 3

- **WHEN** 系统处理恢复报告与产物交付
- **THEN** 系统 MUST 满足以下全部约束：

`Produced` 与 `content` MUST 分开统计与表述：同一轮 sweep 的 182,883 个请求中有 30,452 个是 Produced 而产物不含语句；报告、README、支持矩阵与 benchmark 协议 MUST NOT 把这类计数表述为语句恢复率或语义恢复率，MUST 分别命名「引擎 content 分类」与旧 token/启发式口径。content 与其余平面一样是结构性的，MUST NOT 被读作值等价或语义正确的证据。

#### Scenario: Explanation-only produced artifact

- **WHEN** 方法产物只有 BCI 引用、降级理由和成员包装说明
- **THEN** outcome 仍为 Produced，content 为 explanation_only，不因文本非空或存在 fallback 节点被统计为 contains_statements

#### Scenario: Partial structure has a statement

- **WHEN** 产物包含 `if (arg0) {}` 或已证明的 `return;`，同时仍有未恢复区域的说明
- **THEN** content 为 contains_statements；既有 Mixed/Fallback 与未证明语义保持原状，不标为完整 Java 恢复

#### Scenario: Text emission stops

- **WHEN** 构建已产生语句但输出阶段被预算或取消终止，最终未提交产物
- **THEN** content 为 not_produced，与 Stopped 及实际 text/source map 契约一致，不报告未交付 AST 的内容

#### Scenario: Formatting and literals do not change classification

- **WHEN** 同一结构改变注释措辞、空白，或字符串字面量包含注释分隔符
- **THEN** 内容分类不因这些文本变化而改变；公开库和 JSON CLI 对同一请求报告相同分类

#### Scenario: A produced count is not a statement count

- **WHEN** 报告或文档给出某组请求的 Produced 数量或比例
- **THEN** MUST 同时给出 content 分类（或明确声明该数不含内容分类），MUST NOT 把它标注为语句恢复率、语义正确率或行为等价率；两个口径分别命名，不合并成一个数字

#### Scenario: Produced without a statement stays visible as such

- **WHEN** 一组请求的产物只有包装、理由与 BCI 引用
- **THEN** 它们计入 Produced 且 content 为 explanation_only；报告与文档 MUST 能同时读出这两个数，不得因「有产物」就把它们计成含语句

### Requirement: Driver class declarations use the already-read physical evidence

公开恢复入口 SHALL 向声明恢复提供本次 driver Header 已取得的 class internal name 和 class access flags，并绑定该读取的物理定义；MUST NOT 要求调用方再次读取或手工补充这些已有事实。事实交接 SHALL 不新增 Header/Body 扫描，也不从 entry 显示名、CP 引用或宿主 classpath 推断声明类。名称的安全显示不能改变原始身份。

#### Scenario: Ordinary and interface method declarations

- **WHEN** 公开入口分析普通类实例/static 方法及 interface default/static 方法，相关 Header 已完整读取
- **THEN** 声明记录基于实际 class/member flags 给出对应 form，不产生因交接丢失导致的 class-not-in-run 诊断；正常方法不额外读取其它 Header 或 Body

#### Scenario: Same name with different physical declarations

- **WHEN** 两个物理定义或 loader 下存在相同内部名但 class flags 不同的类
- **THEN** 每个恢复请求使用其实际绑定定义的 class facts，不因同名或相同显示文本串用声明

#### Scenario: No declaration was published

- **WHEN** 本次分析在取得可靠 driver 声明前停止，或低层恢复输入本来缺少声明类事实
- **THEN** 继续报告缺失事实与原停止语义，不通过请求参数猜测 flags 或伪造 body

#### Scenario: Declaration evidence is not a body quality claim

- **WHEN** 声明类事实交接成功，但方法内部某个结构仍无可靠恢复证据
- **THEN** 声明可正确呈现，方法继续保留原 fallback/未证明状态，不仅因声明诊断消失升级 body quality、编译或验证标志

### Requirement: Recovery presentation leads with delivered content

任务导向的恢复结果 SHALL 先表达交付内容（`contains_statements`、`explanation_only`、`not_produced`），再表达 quality，最后表达任何停止原因；上述三者 MUST 从报告的既有字段读取，MUST NOT 通过重新分析 `text`、剥离注释、统计 token 相似度或第二次构建结构来判定。呈现顺序 MUST NOT 改变任何既有契约：content 仍不证明完整恢复、可编译或语义等价，representation、quality、syntax/compile/semantic/verification、execution 与 text/source map 保持原语义，停止时继续遵循既有停止契约。

#### Scenario: Statement-bearing result leads with content

- **WHEN** 产物含实际发射的语句
- **THEN** 呈现先给出 contains_statements 再给 quality；不得把该分类读作完整恢复、验证通过或可编译（验收 A13）

#### Scenario: Explanation-only and stopped results

- **WHEN** 产物只有说明，或运行在交付产物前停止
- **THEN** 呈现分别先给 explanation_only 或 not_produced，再给 quality 与停止原因；停止时 text/source map 与 execution 保持原有契约（验收 A13、A14）

#### Scenario: Presentation does not re-analyse text

- **WHEN** 交付文本的注释措辞或字面量内容变化而结构不变，例如说明中出现 `return`
- **THEN** 呈现的 content、quality 与停止原因不变，库与 CLI 对同一请求给出相同字段（验收 A13）

### Requirement: Recovery recursion is bounded and a stop is published

恢复调用 MUST 返回 `RecoveryReport`，MUST NOT 因递归耗尽进程栈而让进程以 signal 终止。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统执行恢复调用（包含递归下降）
- **THEN** 系统 MUST 满足以下全部约束：

恢复调用 MUST 返回 `RecoveryReport`，MUST NOT 因递归耗尽进程栈而让进程以 signal 终止。恢复层 SHALL 只在能证明递归会完成时继续加深；每次递归下降前 MUST 检查一个显式的深度界，界内递归照常完成，超过界 MUST 在继续加深之前结束为已发布停止：`outcome = Stopped`、非 `Complete` 的 `execution`（Partial 或 Cancelled）、以及点名停止原因与位置的诊断，全部复用既有停止词汇与平面。停止 MUST 保留本次运行的真实 usage 与停止位置，MUST NOT 提交部分构建的文本/段表（`content = not_produced`，与既有停止语义一致），MUST NOT 以空产物冒充成功，也 MUST NOT 只记录日志后返回成功。结构性平面（representation/quality/content/execution）MUST NOT 被当作本要求的证据：本要求的证据是入口返回的报告与其中的停止平面。

#### Scenario: 完整契约 2

- **WHEN** 系统执行恢复调用（包含递归下降）
- **THEN** 系统 MUST 满足以下全部约束：

本要求同样约束恢复层**自己构造的表示**：一条拼接链在输入里的 append 数 MUST NOT 变成这一层的递归深度——链的构造、发射、克隆与释放（以及任何复制该表示所在结构的路径）的递归深度 MUST NOT 随该链的 append 数增长，增加一个片段 MUST NOT 加深这些路径的嵌套。片段**内部**真正嵌套的子表达式仍按既有的值嵌套界受限，本要求不改变那条界（真正的递归下降前仍 MUST 检查它），也不得用「更大的界」或「放大线程栈」（更大的 `RUST_MIN_STACK`、大栈线程或等价手段）替代上述性质。可观察结果：链长达到复核记录的区间（debug 构建在 N = 1536/2048 以 signal 结束、N = 1024 完成）与更大规模时，公开入口与 CLI MUST 返回报告而不是 signal；链**能**呈现时 MUST 正常完成（MUST NOT 把「2048 个片段必须停止」写成契约），不能呈现时 MUST 结束为既有已发布停止；预算或取消在深链的构建/发射过程中生效时，MUST 发布既有停止形态并在释放该结构后返回，MUST NOT abort。debug 与 release 是同一份代码的两条边界证据，两个构建 MUST 都返回报告；MUST NOT 用 release 对更深输入完成代替 debug 的 signal 证据，也 MUST NOT 用任一构建的完成深度代替界的依据。

#### Scenario: A request that used to abort now answers

- **WHEN** 对固定复现（默认预算、公开入口、standalone class）发起恢复，且修正前同一输入使进程以 `stack overflow, aborting` 结束
- **THEN** 调用返回报告：`outcome` 为 Stopped、`execution` 非 Complete、诊断点名递归界与位置；CLI 以既有「执行未完整」状态（exit 4）退出且 stdout 为报告。MUST NOT 出现 signal 终止、空 stdout 或无报告的失败（验收 A13、A14）

#### Scenario: The bound is checked before the descent

- **WHEN** 下一次递归会超过显式界
- **THEN** 在该次递归开始之前结束并发布停止，位置与原因可定位；不能在递归内栈耗尽后再补救，也不能先写出部分产物再撤回

#### Scenario: Re-entering a state inside the bound

- **WHEN** 递归在界内重新进入本次运行已经访问过的状态（同一 SSA 值、同一块或同一表达式节点的重复进入），说明该递归不能自行完成
- **THEN** 结果 MUST 是已发布停止，或该层能把它局部化时按既有 refusal 语义处理：被拒区域保留 bytecode 与 origin、不得标记结构化，其余工作如实报告；两种结果都 MUST NOT 继续加深直到栈溢出，诊断 MUST 说明是重新进入而不是输入过深（验收 A13）

#### Scenario: In-bound recovery is unchanged

- **WHEN** 已提交语料与受控 fixture 的递归在界内完成
- **THEN** 结果与修正前逐字段一致（仅 elapsed_millis 可不同），不因新增界升级拒绝、降级 quality、改变 content 或改变停止/取消语义（验收 A13）

#### Scenario: The stop is the existing stop shape

- **WHEN** 一个运行因超界停止
- **THEN** 其 `execution`、诊断形态、`content = not_produced` 与 text/段表为空的性质与其他既有停止一致（仅 code 与位置不同）；不得新增 `StopReason` 变体、预算维度或报告平面

#### Scenario: A chain's length does not become this layer's depth

- **WHEN** 一条已验证的拼接链含数千个 `append` 片段
- **THEN** 构造、发射、克隆与释放的递归深度 MUST NOT 随 append 数增长（增加一个片段 MUST NOT 加深这些路径的嵌套）；片段内部真正嵌套的值仍按既有值嵌套界受限，本要求 MUST NOT 被表述为取消该界（验收 A13）

#### Scenario: A deep chain answers without a signal

- **WHEN** 链长落在复核记录的区间（N = 1536/2048；N = 1024 是修正前的完成对照）或更大，且分别在 debug 与 release 构建上恢复
- **THEN** 两个构建 MUST 都返回报告（能呈现时为产物，不能呈现时为既有已发布停止），MUST NOT 出现 signal、exit 134、空 stdout 或 `fatal runtime error: stack overflow, aborting`；MUST NOT 通过放大线程栈取得该结果（验收 A13、A14）

#### Scenario: A deep chain may complete normally

- **WHEN** 深链的每个片段都能按本要求呈现
- **THEN** 该运行 MUST 正常完成并给出链自己的文本与 content 分类，MUST NOT 被一个防御性界停止；「N 个片段必须停止」MUST NOT 被写成产品契约（验收 A13）

#### Scenario: A stop inside the deep path still answers

- **WHEN** 预算或取消在深链的构造或发射过程中生效
- **THEN** MUST 发布既有停止形态（`outcome = Stopped`、非 `Complete` 的 `execution`、点名原因与位置的诊断、`content = not_produced`），并在释放该结构后返回；MUST NOT abort、MUST NOT 提交部分文本（验收 A13、A14）

### Requirement: Boolean contexts are presented as booleans

值出现在 boolean 上下文时，呈现 MUST 按该上下文的类型定型，而不是按值在帧里的 int 形状拼写：返回类型为 `Z` 的方法的 `return` MUST 以 boolean 呈现（`return true;`/`return false;`，MUST NOT 为 `return 1;`/`return 0;`）；条件的分支测试在其操作数被证明为 boolean（返回 descriptor 为 `Z` 的调用结果，或既有 P3-R5 证据所证明的 boolean 参数、由它声明的局部、字面量与否定）时 MUST 写成真值测试（`if (flag())`、`if (arg0)`），MUST NOT 写成与 `0` 的整数比较（`if (flag() != 0)`）。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试呈现 boolean 返回、分支测试与其它值上下文
- **THEN** 系统 MUST 满足以下全部约束：

值出现在 boolean 上下文时，呈现 MUST 按该上下文的类型定型，而不是按值在帧里的 int 形状拼写：返回类型为 `Z` 的方法的 `return` MUST 以 boolean 呈现（`return true;`/`return false;`，MUST NOT 为 `return 1;`/`return 0;`）；条件的分支测试在其操作数被证明为 boolean（返回 descriptor 为 `Z` 的调用结果，或既有 P3-R5 证据所证明的 boolean 参数、由它声明的局部、字面量与否定）时 MUST 写成真值测试（`if (flag())`、`if (arg0)`），MUST NOT 写成与 `0` 的整数比较（`if (flag() != 0)`）。层不能证明上下文所要求的值是 boolean 时 MUST 拒绝该区域并保留 bytecode 与 origin，MUST NOT 发布另一个编译器拒绝的文本；上下文没有 boolean 要求的位置（真正 `int` 返回、两个 int 值的比较）MUST 保持原有整数形态。本要求只使用返回 descriptor、参数槽类型与既有 callee descriptor 证据，MUST NOT 由它引入通用类型系统或推断。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试呈现 boolean 返回、分支测试与其它值上下文
- **THEN** 系统 MUST 满足以下全部约束：

本要求同样约束判定的**顺序与操作数范围**：某个位置是否要求 boolean MUST 在该位置的**全部**操作数被拼写之前判定，且 MUST 由该位置的形态与已证明的证据作出，而不是由操作数各自的值形态作出。值自身的类型证据（`Z` 参数槽的读取、返回 descriptor 为 `Z` 的调用结果、descriptor 为 `Z` 的字段读取、被本 run 证明 boolean 的局部的读取，以及真正 `int` 操作数的整数形状）只回答「这个值是什么」；目标位置的要求回答「这个位置要不要 boolean」；`0`/`1` 到 `false`/`true` 的拼写只是后者的**适配**，MUST NOT 反过来成为前者的证据。因此整数二元比较（`if_icmp*` 形态）的两个操作数 MUST 保持各自的整数文本：`1 == n`、`n == 1`、`0 < n`、`n > 0` 的常量操作数写成 `1`/`0`，变量操作数按自己的值写出；常量在左、常量在右、相等与大小比较一律相同，MUST NOT 出现 `true == arg0`、`false < arg0`、`true < arg0` 一类 javac 拒绝的文本。**比较的结果是 boolean，这一事实 MUST NOT 被当作它操作数的类型证据。** 操作数被**证明**为 boolean 的零值测试（`ifeq`/`ifne` 形态）仍 MUST 写成真值测试（`if (b)`、`if (!b)`、`if (flag())`），而不是 `if (b != 0)`。同一个 `iconst_1` 在二元比较里 MUST 是 `1`，在真值测试与 `Z` 返回里 MUST 是 `true`。

#### Scenario: 完整契约 3

- **WHEN** 系统尝试呈现 boolean 返回、分支测试与其它值上下文
- **THEN** 系统 MUST 满足以下全部约束：

这条修正是对本项目自己上一轮 boolean 修正（已归档的 `type-boolean-contexts`，`5a8c36a`）所引入回归的纠正：该修正之前（`fa6dc6e`）`1 == n`、`0 < n`、`1 < n` 三个形状输出正确的整数文本；本要求 MUST NOT 被表述为新发现的缺陷，MUST NOT 重开该 change 的其它结论。前一轮已经落地的 boolean 形状与 int 形态 MUST 逐字保留。

#### Scenario: A boolean return presents true or false

- **WHEN** 方法 descriptor 的返回类型是 `Z`，正文是 `if (x == 0) { return true; } return false;`（`iconst_1`/`iconst_0; ireturn`）
- **THEN** 呈现 MUST 为 `return true;`/`return false;`，MUST NOT 为 `return 1;`/`return 0;`；把正文放进方法自己的签名后 javac MUST 接受，`int cannot be converted to boolean` 不得出现

#### Scenario: A boolean call result as a condition

- **WHEN** 分支测试的操作数是返回 descriptor 为 `Z` 的调用结果（源码形状 `if (flag()) { return 1; } return 0;`）
- **THEN** 呈现 MUST 是真值测试 `if (flag())`，MUST NOT 是 `if (flag() != 0)`；javac MUST 接受该正文，`incomparable types: boolean and int` 不得出现，且执行结果与原 class 相同

#### Scenario: An unproven boolean context is refused

- **WHEN** 上下文要求 boolean，而该值的 boolean 类型没有证据（不是返回 `Z` 的调用结果、不是 descriptor 声明为 `Z` 的参数或由其声明的局部、也不是 boolean 字面量/否定）
- **THEN** 该区域 MUST 拒绝并保留 bytecode 与 origin（representation=Mixed、quality=Fallback、拒绝诊断点名相关 BCI 与物理方法），MUST NOT 以 `1`/`0` 或与 `0` 比较的形式发布；拒绝产物按既有 refusal 契约可定位

#### Scenario: An int context keeps its int shape

- **WHEN** 方法真正返回 `int`（descriptor 返回 `I`），或分支测试比较两个 int 值（`if (x != 0) { return 1; } return 0;`）
- **THEN** 呈现 MUST 保持 `return 1;`/`return 0;` 与 `if (arg0 != 0)` 的整数形态，MUST NOT 改成 `true`/`false` 或真值测试；本要求 MUST NOT 用普遍改写成 boolean 换取反例通过

#### Scenario: An integer comparison keeps its integer literals

- **WHEN** 分支测试是整数二元比较，且其中一个操作数是 `0`/`1` 字面量（源码形状 `if (1 == n)`、`if (0 < n)`、`if (1 < n)`，字节形态为 `iconst_1; iload_0; if_icmpne` 一类）
- **THEN** 呈现 MUST 是 `if (1 == arg0)`、`if (0 < arg0)`、`if (1 < arg0)` 的整数文本，MUST NOT 是 `if (true == arg0)`、`if (false < arg0)`、`if (true < arg0)`；把正文放进成员自己的签名后 javac MUST 接受

#### Scenario: Either side of the comparison keeps its own spelling

- **WHEN** 常量 `0`/`1` 出现在整数二元比较的右侧（源码形状 `if (n == 1)`、`if (n > 0)`），或该比较是相等与大小两个方向中的另一个
- **THEN** 两个操作数 MUST 各自保持整数文本（`if (arg0 == 1)`、`if (arg0 > 0)`），MUST NOT 出现 `if (arg0 == true)`、`if (arg0 > false)`；本要求 MUST NOT 只检查左操作数，MUST NOT 只以一个比较方向作为证据

#### Scenario: The same literal is spelled by its context

- **WHEN** 同一段字节里的一个 `iconst_1` 分别被二元比较、被证明 boolean 的操作数的零值测试、以及 `Z` 方法的 `return` 读取
- **THEN** 它在二元比较里 MUST 是 `1`，在真值测试与 `Z` 返回里 MUST 是 `true`（`if (arg0)` 与 `return true;`）；文本由上下文决定，MUST NOT 由字面量自身的形状或渲染顺序决定

#### Scenario: A proven boolean operand keeps the truth test

- **WHEN** 零值测试的操作数是一次返回 descriptor 为 `Z` 的调用，或一个由 descriptor 证明 boolean 的参数/局部（字节形态 `invokestatic flag()Z; ifeq` 一类）
- **THEN** 呈现 MUST 仍是非比较的真值测试（`if (flag())`、`if (!flag())`、`if (arg0)`），MUST NOT 因为本修正退回 `if (flag() != 0)`；本条与整数比较的修复 MUST 同时成立

#### Scenario: An append parameter keeps its own width

- **WHEN** 一个 `StringBuilder.append` 调用的参数被窄化（例如 `append((int) c)`，`c` 为 `char`）
- **THEN** 呈现文本 MUST 让该片段按 `int` 求值（例如 `(int) arg0` 形态）；当 `c == 'A'` 时执行结果 MUST 与原类一致（`"65!"`），MUST NOT 得到 `"A!"`（C01）

#### Scenario: A call argument meets the parameter's type

- **WHEN** 实参的呈现类型与目标形参类型不一致（`char`/`short`/`byte` 与 `int`/`long` 混排）
- **THEN** 文本 MUST 显式转换到形参要求的类型，或按证据不足拒绝该区域；MUST NOT 靠上下文隐式转换发布（C02）

#### Scenario: Classification planes do not stand in for values

- **WHEN** 一个样本的四个报告平面全部为 Complete 且文本能被 `javac` 接受，但两者执行结果不同
- **THEN** 该样本 MUST 被当作失败；验收证据 MUST 是原类与呈现文本在同一输入集合上的执行对照，MUST NOT 是平面状态或编译通过（C01/C03）

### Requirement: A type position is spelled as a legal Java type

类型位置上的类型 MUST 以合法 Java 源类型拼写，而不是原样输出 class file 的 descriptor：数组 descriptor MUST 拼成 `元素类型[]`（原始、引用与多维形态，例如 `byte[]`、`java.lang.String[]`、`int[][]`、`java.lang.String[][]`），元素名的拼写 MUST 复用既有的对象名拼写（`L…;` 去掉包装、`/` 换成 `.`）；对象类型与基本类型的既有拼写 MUST 逐字不变。层无法把某个 descriptor 拼成合法 Java 类型时 MUST 拒绝该区域并保留 bytecode 与 origin，MUST NOT 把 descriptor 原样写进文本，也 MUST NOT 用占位类型替换一个已读到的类型。representation/quality/content/execution 等结构平面 MUST NOT 被当作本要求的证据。

#### Scenario: A primitive array in a type position

- **WHEN** 局部声明由数组参数或返回数组的调用填充，帧事实给出的 descriptor 是 `[B`（源码形状 `byte[] local = value;`）
- **THEN** 呈现 MUST 是该位置的合法 Java 数组类型（`byte[] local1 = …;`），MUST NOT 含 `[B`；产物声称 Java 时 javac MUST 接受该声明

#### Scenario: A reference array in a type position

- **WHEN** 同一位置上的 descriptor 是 `[Ljava/lang/String;`
- **THEN** 呈现 MUST 是元素名按既有对象名规则拼写后的数组类型（`java.lang.String[] local1 = …;`），MUST NOT 含 `[Ljava.lang.String;`；javac MUST 接受

#### Scenario: Multi-dimensional arrays in a type position

- **WHEN** 同一位置上的 descriptor 是 `[[I` 或 `[[Ljava/lang/String;`
- **THEN** 呈现 MUST 分别是 `int[][]` 与 `java.lang.String[][]`，MUST NOT 含 `[[I` 或 `[[Ljava.lang.String;`；javac MUST 接受

#### Scenario: A legal non-array type is unchanged

- **WHEN** 类型位置上是对象类型或基本类型（例如 `Ljava/lang/String;` → `java.lang.String`）
- **THEN** 呈现 MUST 与修正前逐字相同；本要求 MUST NOT 用普遍改写拼写换取反例通过

#### Scenario: An unspellable descriptor is refused

- **WHEN** 类型位置上的 descriptor 不能被拼成合法 Java 类型（畸形、截断或非字段 descriptor 形态）
- **THEN** 该区域 MUST 拒绝并保留 bytecode 与 origin（representation=Mixed、quality=Fallback、拒绝诊断点名相关 BCI 与物理方法），MUST NOT 原样输出该 descriptor；拒绝产物按既有 refusal 契约可定位

#### Scenario: An array parameter occupies one slot whatever its elements are

- **WHEN** 一个方法声明 `long[]`、`double[][]` 或 `String[]` 形式的参数，后面还跟着其它参数
- **THEN** 该参数 MUST 占一个槽，后续参数的槽位 MUST 因此相邻；呈现文本里签名写出的参数名与正文中引用同一参数的位置 MUST 指向同一槽（F01）

#### Scenario: Wide primitives keep their two slots

- **WHEN** 一个方法把 `long`/`double` 与数组或一槽基本类型混排
- **THEN** `long`/`double` 参数 MUST 占两个槽、其余各占一个，且这一规则 MUST 与数组维数、元素类型无关（F01）

#### Scenario: Spelling never re-parses a descriptor

- **WHEN** 呈现层需要写出一个类型（参数、局部声明、返回类型或强制转换）
- **THEN** 它 MUST 使用读取层事实的投影；源码里 MUST NOT 存在第二份按描述符计算槽宽或维数的实现（F02）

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

#### Scenario: 完整契约 4

- **WHEN** 系统处理既有 LocalVariable 身份的类型决定、声明规划与语句构建
- **THEN** 系统 MUST 满足以下全部约束：

普通首写定型的非参数标量引用局部，当另一物理写入准确给出 Object、所有写均可赋给 Object、全部局部读取的完整消费仅是直接 Object 返回时，系统 MUST 统一选择 Object，保留各写入和返回的执行位置及物理来源。Unknown frame 的 Object 拼写、debug 类型、名称或物理 slot 相同 MUST NOT 单独作为这项证明；参数、专门类型证明、数组形状和未完整覆盖的 handler 访问 MUST NOT 被该候选放宽。准确 Object 写与原窄声明矛盾且读侧未闭合时，系统 MUST 按既有冲突/refusal 契约停止受影响结构，MUST NOT 继续发布该矛盾赋值或自行插入 cast。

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

#### Scenario: A literal seeded local accommodates a proved Object write and return

- **WHEN** 普通 body 局部首写 String 字面量、后写准确返回 Object 的 Iterator.next()，同 identity 的全部写均为 reference、每个读取输出唯一直接进入 Object 返回且完整来源/访问证明成立
- **THEN** 系统 MUST 将该局部统一声明为 Object、保持 seed 与 next 写和 return，不发布 String 接收 Object 的矛盾赋值；未手修的完整生成类 MUST 在双 JDK 编译运行并与原类值、状态、异常及调用顺序一致

#### Scenario: The candidate does not require debug local types

- **WHEN** 上述相同 Java 源码分别以 debug 和无 debug 编译且实际 SSA/identity/消费证明成立
- **THEN** 系统 MUST 得到相同 Object 类型决定，名字按已有证据变化；MUST NOT 依赖 LVT/LVTT 类型或用相同 slot 合并不同生命周期

#### Scenario: A narrower consumer cannot borrow the Object return proof

- **WHEN** 准确 Object 写局部随后经显式 cast 作成员调用，或候选读取参与数组/调用/复制/Phi 等并非唯一直接 Object Return 的消费
- **THEN** 候选 MUST 拒绝统一 Object 决定并按既有冲突契约保守处理，MUST NOT 绕过读约束、删除原 cast 或插入新 cast；合法 CharSequence 成员与数组生命周期控制 MUST NOT 被无条件 Object 化

#### Scenario: Whole variable proof stays atomic under stop

- **WHEN** 所有写及读消费检查中触发预算或取消，或有缺失 path/handler 写/歧义消费而无法闭合
- **THEN** 系统 MUST 分别发布既有 Stopped 或准确 refusal，不发布部分 Object 决定、文本或 source map；default/all/no-rule-details 请求 MUST 不改变恢复决定

### Requirement: A presented concatenation keeps each append's own conversion

一条被判为拼接链（`StringBuilder`/`StringBuffer` 链）的呈现 MUST 逐片段保留该 `append` overload 自己的转换语义：文本 MUST 计算与该链相同的值，且每个片段的转换 MUST 发生在该片段自己的位置。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试呈现 StringBuilder 或 StringBuffer 的 append 拼接链
- **THEN** 系统 MUST 满足以下全部约束：

一条被判为拼接链（`StringBuilder`/`StringBuffer` 链）的呈现 MUST 逐片段保留该 `append` overload 自己的转换语义：文本 MUST 计算与该链相同的值，且每个片段的转换 MUST 发生在该片段自己的位置。链的呈现 MUST 从一个**字符串上下文**开始：需要经 `String.valueOf` 转换的片段（int/long/float/double/boolean/对象）出现在第一个字符串操作数之前时，字符串拼接 MUST 从这些片段处开始（例如在它们之前插入一个空字符串片段，或用同等语义的 `String.valueOf` 形态），MUST NOT 先把相邻的数值片段加成数值、再对求和结果做一次转换——`append(a).append(b).append("!")` MUST NOT 呈现为 `arg0 + arg1 + "!"`（输入 `(1, 2)` 时原 class 返回 `"12!"`，该文本返回 `"3!"`）。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试呈现 StringBuilder 或 StringBuffer 的 append 拼接链
- **THEN** 系统 MUST 满足以下全部约束：

MUST 按 `append` 的参数 descriptor 拼写每个片段：参数类型为 `boolean` 的片段里的 `0`/`1` 字面量 MUST 呈现为 `true`/`false`，MUST NOT 呈现为 `1`/`0`（`append(true)` 的 `iconst_1` 在文本里不是数值 `1`）；`null` 片段 MUST 呈现为 `null` 字面量；对象片段 MUST 按其 overload 的转换呈现（对象经 `String.valueOf` 等价的转换）。呈现 MUST 保持每个片段的求值次数与左到右顺序（不重复调用、不移动可能抛异常的操作、不改变异常次序），每个片段 MUST 保留自己的 BCI/source-map 锚点，插入的空字符串片段 MUST 只携带由链派生的锚点而不是一条它没有执行的指令。

#### Scenario: 完整契约 3

- **WHEN** 系统尝试呈现 StringBuilder 或 StringBuffer 的 append 拼接链
- **THEN** 系统 MUST 满足以下全部约束：

片段序列 MUST NOT 被任意平衡、合并或重排：把相邻片段合并、把片段移出它自己的求值位置、或为「少一层」改变某个片段被转换的时机都会改变值或副作用，MUST NOT 出现。片段自己的表达式 MUST 保持自己的分组，MUST NOT 被拆进链的加法：链 `append(int a).append(int b)`（**两个**片段）MUST 呈现为 `"" + arg0 + arg1`（两个转换各自发生，输入 `(1, 2)` 得 `"12!"`），而链 `append(int a + int b)`（**一个**片段，其表达式本身是加法）MUST 呈现为 `"" + (arg0 + arg1)` 的形态（该加法先按数值求出再转换，同一输入得 `"3!"`）；把后者的片段拆成两个片段、或把前者两个片段合并成一次数值加法，都改变值，MUST NOT 出现。链的识别与本规则接受的 overload 集合 MUST NOT 因此改变。某个片段的转换无法用呈现表达时，该区域 MUST 按既有 refusal 契约拒绝并保留 bytecode 与 origin。representation/quality/content/execution 与「两侧都能编译」MUST NOT 被当作本要求的证据：本要求的证据是原 class 与呈现文本在同一输入集合上的执行对照。

#### Scenario: A numeric fragment keeps its conversion where the chain converts it

- **WHEN** IR 证明确认的链是 `append(int a).append(int b).append(String "!")`（源码形状 `new StringBuilder().append(a).append(b).append("!").toString()`），且该链被呈现为表达式
- **THEN** 文本 MUST 在第一个数值片段处进入字符串拼接，MUST NOT 是 `arg0 + arg1 + "!"`；输入 `(1, 2)` 时原 class 返回 `"12!"`，呈现文本 MUST NOT 返回 `"3!"`（验收 A13）

#### Scenario: A boolean fragment is spelled by its append descriptor

- **WHEN** 链的某个 `append` 的参数类型是 `boolean`，且该片段的值是 `0`/`1` 字面量
- **THEN** 文本里该片段 MUST 是 `true`/`false`，MUST NOT 是 `1`/`0`；两侧以 `true` 与 `false` 两个输入执行时返回值 MUST 相同（`"" + 1` 的 `"1"` 与 `append(true)` 的 `"true"` 的差异 MUST 被该对照捕获）

#### Scenario: Null and object fragments keep their conversion

- **WHEN** 链里有 `append((Object) null)` 或 `append(someObject)` 形态的片段
- **THEN** `null` 片段 MUST 呈现为 `null`，对象片段 MUST 按 `String.valueOf` 等价的转换呈现；两侧执行（含 `null` 输入与一个非 `null` 对象）返回值 MUST 逐项相同（验收 A13）

#### Scenario: A part that is itself an addition keeps its own grouping

- **WHEN** 链的**一个**片段的表达式本身是一次数值加法（源码形状 `new StringBuilder().append(a + b).append("!")`，两个 int 参数），或**两个**片段各自是一个数值（`append(a).append(b).append("!")`）
- **THEN** 前者 MUST 呈现为 `"" + (arg0 + arg1)` 一类保持该加法分组的形态（输入 `(1, 2)` 得 `"3!"`），后者 MUST 呈现为 `"" + arg0 + arg1`（同一输入得 `"12!"`）；MUST NOT 把前者的片段拆成两个片段、也 MUST NOT 把后者的两个片段合并成一次数值加法，两种改写都会让执行对照在至少一个输入上以值不同变红（验收 A13）

#### Scenario: The order and count of evaluations are unchanged

- **WHEN** 链的某个片段是可能抛异常或可观察的求值（调用、字段读取），且它夹在需要转换的片段之间
- **THEN** 插入的字符串上下文 MUST NOT 重复、移动或删除该片段自己的求值；两侧的调用次数、顺序与异常 MUST 逐项相同（验收 A12）

#### Scenario: Chains already in a string context are unchanged

- **WHEN** 链的每个 `append` 参数都是 `java.lang.String`（全字符串），或首个片段已经是字符串、需要转换的片段在其后（源码形状 `append("x").append(a)`）
- **THEN** 文本 MUST 与修正前逐字相同，MUST NOT 增加空字符串片段或其它装饰

#### Scenario: An unstateable conversion is refused

- **WHEN** 某个片段的 `append` overload 的转换无法用呈现表达（既有识别规则不接受的 overload，或任何拼不出同一转换的形态）
- **THEN** 该区域 MUST 按既有 refusal 契约拒绝并保留 bytecode 与 origin（representation=Mixed、quality=Fallback、拒绝诊断点名相关 BCI 与物理方法）；本要求 MUST NOT 通过扩大接受范围、猜测类型或改写转换来换取反例通过

### Requirement: Output admission preserves the actual stop

恢复输出 SHALL 保留检查与计费期间的真实停止类别及位置。取消 MUST 报告为 Cancelled；deadline 中断 MUST 保持既有 Interrupted 形态。只有实际输出额度不足时 SHALL 报告 OutputBytes 预算停止，并保留真实已写字节及适用限值。停止 MUST 丢弃未提交的正文与来源，不能交付部分产物。

#### Scenario: Cancellation during output admission

- **WHEN** 取消在最初轮询通过之后、输出额度检查或计费期间被观察到
- **THEN** 输出 SHALL 返回 Cancelled 与当前写入位置，MUST NOT 报告虚构的 OutputBytes 额度不足；正文与来源不提交

#### Scenario: Interrupted output admission

- **WHEN** deadline 在输出检查或计费期间终止该次工作
- **THEN** 输出 SHALL 保留既有中断类别、原因与位置，MUST NOT 将其重新归类为 OutputBytes 额度不足

#### Scenario: Actual output quota refusal

- **WHEN** 已写入一段正文后，下一段因实际输出额度不足而被拒
- **THEN** 输出 SHALL 报告 OutputBytes 预算停止及真实已写进度、限值与拒绝位置；未提交的正文和来源 MUST 全部丢弃

#### Scenario: Exact quota and replay remain consistent

- **WHEN** 完整输出正好适合额度，且同一已决定产物进行来源重放
- **THEN** 输出 SHALL 正常完成，正文、物理来源、额度费用与重放一致性 SHALL 保持既有契约；停止分类修复 MUST NOT 改变正常产物

### Requirement: Interface-super proof stops remain visible in recovery results

接口限定 `super` 调用的源码证明在本请求中因预算、取消或期限停止时，公共恢复结果 SHALL 保留该次停止的原原因、预算维度、可用位置与真实 usage，返回非 Complete 的恢复 execution 和对应停止呈现。MUST NOT 以空证明、普通源码拒绝或 Complete fallback 隐藏停止；停止前已完成的 raw analysis SHALL 保留，停止后 MUST NOT 继续恢复或提交该方法的文本及 source map。

#### Scenario: Dependency depth refuses a public method proof

- **WHEN** 同一真实接口特殊调用在宽预算下能完成证明并呈现，公开恢复请求仅将 dependency_depth 限额降到证明所需深度以下
- **THEN** 结果 MUST 保留已完成 analysis，恢复 execution 为 Partial 且预算原因明确为 DependencyDepth；恢复 outcome 为 Stopped、content 为 not_produced，text/source map 为空，presentation 显示同一停止。MUST NOT 返回仅含缺证明说明的 Produced/Complete，也 MUST NOT 将合法请求变成没有恢复报告的裸错误

#### Scenario: Counted proof budget keeps its actual dimension

- **WHEN** 接口源码证明已开始且其实际元数据读取或分析计费因本请求预算拒绝继续
- **THEN** 公共报告 MUST 命名原拒绝维度，保留停止时 usage 和可用定位，不得因后续正文使用另一种预算而改报 OutputBytes、IrItems 或一个普通缺证明理由；调用方能够区分实际预算停止与完整读取后未能证明

#### Scenario: Cancellation occurs during proof work

- **WHEN** 本请求的取消 token 初始未置位，并在接口源码证明的一次真实收费中被确定性置位，随后的真实 checkpoint 观察到取消
- **THEN** 公共恢复报告 MUST 为 Cancelled，保留停止前 analysis 与实际已准许的收费，停止后没有正文或 source-map 产物；MUST NOT 用入口预取消、测试线程 sleep 或纯内部证明函数替代这一公共路径验收

#### Scenario: Deadline interrupts proof before recovery starts

- **WHEN** 请求已抵达接口源码证明，证明中的 checkpoint 首次观察到真实期限停止
- **THEN** 公共恢复结果 MUST 保留既有期限停止语义及可用定位，非 Complete 且未提交文本，MUST NOT 伪装成正常空证明、Cancelled 或正文输出预算耗尽；验收 SHALL 能证明期限停止发生在证明路径中

#### Scenario: The first proof stop is not replaced by later work

- **WHEN** 接口证明因 DependencyDepth 或其它原预算停止，而继续正文恢复还可能触发不同的预算或期限
- **THEN** 恢复 SHALL 在原停止处终止，不再启动正文恢复或证据物化；最终原因和 usage 不得被这些本不该执行的工作改写，已完成 analysis 不得被重跑或重复计费

#### Scenario: Missing or ambiguous evidence remains an ordinary refusal

- **WHEN** 实际证明读取完整且未发生执行停止，但层级定义缺失、选择歧义、限定接口冗余或目标被抽象声明遮蔽
- **THEN** 恢复 SHALL 保持既有保守拒绝、物理方法/BCI 来源和接收者/实参生产者效果；MUST NOT 将这种普通拒绝伪造为预算或取消停止，也不得借修复停止传播放行非法接口限定调用

#### Scenario: Wide public recovery preserves a legal interface call

- **WHEN** 实际选定环境能够完整证明合法接口限定调用，且请求预算足够
- **THEN** 公共恢复 SHALL 仍正常完成，保留原限定调用、物理来源和声明事实；合法 fixture 的完整生成源 SHALL 继续通过既有编译执行对照。MUST NOT 用普遍停止或普遍拒绝替代本修复

#### Scenario: Public consumers share the recovery stop

- **WHEN** 单方法恢复或 class-source 成员恢复在接口源码证明处停止
- **THEN** 恢复报告、任务 presentation 及已有 CLI 消费 SHALL 表达同一非 Complete 停止；class-source SHALL 合并该成员停止并保留允许保留的其他成员与 raw 事实。MUST NOT 依赖调用方解析文本重建原因，质量降级不能替代 execution

### Requirement: Class-source snapshot proof stops before body recovery

class-source 的同快照层级 widening 证明因预算、取消或期限停止时，系统 SHALL 保留原执行原因、用量及诊断，并在方法正文恢复前交付既有 Stopped/not_produced。系统 MUST 保留本次已完成 raw analysis 与可靠前缀，MUST NOT 将停止转换为空证明后继续正文或后继投影，也不得把合法请求变成无报告的裸错误。

#### Scenario: Snapshot header budget stops the pending body

- **WHEN** 真实公共 class-source 请求已取得方法分析，但所需同快照层级证明在 Header 预算处停止
- **THEN** 该方法尚未交付的恢复产物 MUST 为 Stopped、content=not_produced、无未提交文本或段表；execution 为 Partial 且保留原 ClassHeaders 维度与诊断，raw analysis 与已发布兄弟前缀保持，类 execution 非 Complete，CLI 以既有未完整状态退出4

#### Scenario: A stopped dependency report is not absence

- **WHEN** 同快照层级证明所需依赖读取已返回非 Complete 执行报告，其中承载结束共享请求的原预算/取消/期限停止，且没有产生可用证明事实
- **THEN** 系统 MUST 将该原始报告的执行停止及诊断交给恢复与类汇总，MUST NOT 仅凭无证明事实判为普通拒绝；原预算字段仅在原报告/错误确实提供时保留，不编造 limit、consumed、requested 或位置

#### Scenario: No recovery work follows the first proof stop

- **WHEN** 前置证明在本次真实收费或检查点首次观察到执行停止
- **THEN** 原停止 SHALL 保留，之后不再启动正文、optional evidence 或后继类投影收费；为发布停止保留原有报告与可靠前缀，不重跑分析、重置预算或重试收费以改换原因

### Requirement: Class-source postbody dependency stops retain committed content

class-source 的 double-brace 依赖证明在正文已交付后因预算、取消或期限停止时，系统 SHALL 保留已提交方法正文、逐方法结果及可靠兄弟/raw/source 前缀，将原停止汇入类 execution 与 diagnostics，结束后继投影。系统 MUST NOT 因已有正文而发布类 Complete，也不得将已提交产物改成 not_produced 或清空。

#### Scenario: Header budget stops only the postbody projection

- **WHEN** 公共 class-source 请求已交付含语句的 main，随后 double-brace 依赖 Header 读取因预算拒绝，且前置证明已完成
- **THEN** main 的已提交正文、content、执行结果与 source map SHALL 保留，类 execution MUST 为 Partial、reason 保留原 ClassHeaders、diagnostics 保留原停止；类汇总不能因 main Complete 而变 Complete，CLI 退出4

#### Scenario: Later projections do not resume a stopped request

- **WHEN** double-brace 依赖证明停止且报告仍有可读正文
- **THEN** 系统 MUST 保留这些已提交结果并终止后继 anonymous-interface 等本次恢复投影，不再花费其预算或以其后续结果覆盖首次停止；结构 coverage 仍按实际已读范围报告，不伪造未完成或已完成范围

### Requirement: Dependency proof absence and execution stop remain distinct

上述两条证明消费路径 SHALL 区分完整读取后的普通保守拒绝与实际执行停止。缺失、歧义、不适用或固定算法搜索界造成的无证明事实 MUST 保持既有 refusal；原错误或依赖报告承载的预算/取消/期限共享请求停止 MUST 保留原执行语义，不从文本推断或伪造原因。content、quality、syntax、compile 和 verification MUST NOT 代替 execution。

#### Scenario: Wide proof and ordinary refusal keep their source behavior

- **WHEN** 宽预算下同快照层级/double-brace 证明完整完成，或完整读取后因缺失、歧义、不适用、无关联、固定算法界而普通拒绝
- **THEN** 系统 SHALL 保持既有合法正文或拒绝边界、物理来源及效果，不将所有无证明事实变成 Stop；普通拒绝可为 Complete，不能普遍停止以通过预算反例；value-level Unsupported/decode 不完整 SHALL 按现有隔离与汇总契约处理，不一律升级为共享请求结束

#### Scenario: Cancellation is observed during real proof work

- **WHEN** token 初始未取消，真实公共请求在上述任一路径的实际证明收费中收到取消并于检查点观察到
- **THEN** 执行 SHALL 为 Cancelled 并保留真实停止位置/诊断，按前置或后置交付边界保留对应结果，不改为 BudgetExceeded、不再继续后继恢复工作

#### Scenario: Deadline and earlier causes are not rewritten

- **WHEN** 实际证明检查点观察到期限耗尽，或在此之前已发生另一真实预算停止
- **THEN** 系统 SHALL 保留实际先发生且已观察到的停止；期限保持原 ElapsedMillis 语义，其他预算保持原维度，不将非累加维度改成输出/IR预算，也不以稍后的 poll 覆盖先前原因

### Requirement: Direct-parent dependency proof stops remain visible

class-source 的直接父类 accessor 调用与字段写入证明 SHALL 保留实际预算、取消、期限停止及原诊断，涵盖 source 直接父类关系和 owner 成员表的必需读取。停止 MUST 在正文恢复前结束后继工作，保留本次分析、真实用量及已合法交付的成员前缀，MUST NOT 降格为空证明或 Complete。完整读取后的普通拒绝和值级停止仍遵循既有隔离契约。

#### Scenario: A field dependency header stops the pending body

- **WHEN** 真实公共 class-source 在无更早停止时，直接父类字段证明取得依赖读取的原 ClassHeaders 预算停止报告
- **THEN** 恢复与类汇总 MUST 保留该原维度及全部原诊断，正文尚未提交，恢复为 Stopped/not_produced，类 execution 非 Complete，JSON CLI 退出4；不得凭当前用量编造原错误未提供的额度数字

#### Scenario: An accessor stop ends later field proof work

- **WHEN** 直接父类 accessor 证明先观察到本请求的实际停止
- **THEN** 系统 MUST 保留该原停止，不再执行字段证明、正文恢复、可选证据或后继收费投影；修复前继续发生的第二次拒绝不构成应保留的工作

#### Scenario: Required source and owner reads share the stop contract

- **WHEN** 任一直接父类消费者核对实际 source 的直接父类关系或读取 owner 的方法/字段表时发生共享请求停止
- **THEN** 原停止 SHALL 在公共报告可见，不能只保护 owner 读点而将 source 读取中断解释为普通缺证；已由本次 IR 提供的关系不要求额外读取

#### Scenario: A directly returned failure preserves its cause

- **WHEN** 实际证明检查或收费直接返回结束请求的原错误
- **THEN** 原错误具备的维度和额度数字 MUST 保留；Cancelled 不得改写为预算，非 counted 期限不得冒充 IrItems 或 OutputBytes；合法请求仍须返回带分析与恢复停止的报告

#### Scenario: Cancellation or deadline is observed inside proof work

- **WHEN** token 初始未取消，实际证明收费内发生取消并由 checkpoint 观察，或真实期限在实际证明边界到期
- **THEN** 系统 SHALL 保留实际 Cancelled 或 ElapsedMillis 停止，结束后继工作，不再次 poll/charge 重建原因，不回滚停止前已获准用量；预取消、sleep 或伪造错误不能替代该验收

#### Scenario: Publication keeps the reliable prefix and admission boundary

- **WHEN** 较早成员已合法交付，而后续直接父类证明在正文恢复前停止
- **THEN** 较早 text/source map MUST 保留，当前正文不得伪称已产出；无法合法支付当前 stopped member 发布费用时，不强迫发布该 record，类汇总仍须保存原诊断与真实 coverage 缺口

#### Scenario: Ordinary absence and value-level stops retain isolation

- **WHEN** 完整读取后 source/owner 缺失或歧义、字段/accessor 不满足原身份访问条件，或遇既有值级 Unsupported/decode 情况
- **THEN** 系统 MUST 保持既有普通拒绝、物理来源与隔离，不制造预算或取消停止，不将所有非 Complete 无差别终结为共享请求停止

#### Scenario: Wide recovery preserves field ownership and helper behavior

- **WHEN** 合法同包直接父类字段/accessor 在宽预算下完成证明
- **THEN** 原字段身份、访问约束、receiver 与 BCI 来源、显式父 owner cast 及物理 helper 调用 SHALL 保持；完整生成类族与原 Runner 的编译执行行为须一致，不以普遍拒绝或停止通过反例

### Requirement: Reference-overload proof stops before later recovery work

class-source 的引用实参重载证明 SHALL 保留其必需依赖读取与平台缺失检查中实际发生的共享请求预算、取消、期限停止，以及原诊断、用量和可用定位。停止 MUST 在正文恢复前结束后继证明、正文与可选证据工作，保留已完成 raw analysis 和合法发布的成员前缀，MUST NOT 转换为空证明、普通拒绝或由后续停止改写原因。完整读取后的普通拒绝和值级隔离仍遵循既有契约。

#### Scenario: The first overload proof stop ends later proofs

- **WHEN** 公共 class-source 的引用实参重载证明首次在实际收费或检查点观察到共享请求停止
- **THEN** 系统 MUST 保留原停止，结束后继证明、正文及可选证据收费；不得继续到另一次拒付才把请求标为未完整。尚未交付的当前正文 SHALL 为 Stopped/not_produced，text/source map 为空，已完成 analysis 不重跑、不重复计费

#### Scenario: A direct failure retains its original cause

- **WHEN** 实际证明检查或读取直接返回结束本请求的预算、取消或期限错误
- **THEN** 公共报告 MUST 保留原原因、实际维度、原有额度数字与可用位置；Cancelled 不得改写成预算，期限不得变成输出或 IR 额度停止。合法请求 SHALL 返回分析及恢复报告，不能以空证明或无报告裸错误代替

#### Scenario: A dependency stop report remains distinguishable from absence

- **WHEN** 该证明必需的 owner/source 读取或平台缺失检查返回承载共享请求停止的原执行报告
- **THEN** 原 execution、全部原诊断与真实 usage MUST 进入恢复及类汇总；无可用事实不得成为普通缺失，原报告未提供的 limit/consumed/requested/位置不得被编造。预算报告仍保留原维度

#### Scenario: Cancellation and deadline are observed within real proof work

- **WHEN** 初始未取消的 token 在实际证明收费中置位并被真实 checkpoint 观察，或请求真实期限在该证明内首次被观察到
- **THEN** 系统 SHALL 保留原 Cancelled 或期限停止，停止后无后继证明/正文/证据工作及新增收费；停止前已获准用量不退款。入口预取消、sleep 或伪造错误不能替代该验收

#### Scenario: Publication preserves the paid prefix

- **WHEN** 较早成员已合法交付，而当前重载证明在正文恢复前停止
- **THEN** 已交付正文、来源和逐方法结果 SHALL 保留；当前正文不得伪称已产出。当前 stopped record 仅在既有发布费用允许时交付，否则类汇总 MUST 保留原诊断与真实 coverage 缺口；库及 JSON CLI 表达同一停止，CLI 使用既有未完整退出码4

#### Scenario: Complete absence and isolated value failures keep their meaning

- **WHEN** 读取完整但缺失、歧义、访问/descriptor/调用形态不满足原条件，或出现既有值级 Unsupported/decode 不完整
- **THEN** 系统 MUST 保持既有普通拒绝、物理来源和隔离；不得将所有无事实或所有非 Complete 都升级为共享请求停止。真正完整无候选的平台缺失判据 SHALL 保持，不能把读不到 Header 当作平台不存在

#### Scenario: Wide proof preserves overload binding and source behavior

- **WHEN** 宽预算下原有合法引用实参重载证明完成
- **THEN** 系统 SHALL 保持原调用目标、descriptor、必要显式转换、物理方法及 BCI 来源，不增加可接受重载或放宽缺证。受控完整生成源码按原样重编后的固定输入行为 MUST 与原始类一致，不能用结构平面、单一方法片段或原始源码可编译代替生成源码验收

### Requirement: A proved static int prefix update returns its new value

系统 SHALL 恢复可证明的本类非final、非volatile静态int字段加一后直接返回新值，在完整无异常处理单块内保持同一字段身份、一次读取、一次写回及相同新值的返回。输出 MUST 保持int溢出、求值顺序与物理来源，MUST NOT 以写回后再次读取字段代替原返回值。无法证明时遵循既有拒绝契约，实际预算或取消停止保持原执行语义。

#### Scenario: A static increment returns the computed sum

- **WHEN** 方法完整地读取已证明的本类可更新静态int字段，加一后将同一新值写回并直接返回，没有其它消费者、插入效果或异常范围
- **THEN** 输出 SHALL 呈现该次前置更新的新值返回，字段读取、写入和返回分别执行一次；初值-1及7分别返回并保存0及8，初值MAX_VALUE返回并保存MIN_VALUE，不得返回旧值、常量或另一次字段读取

#### Scenario: A saved return precedes the finally effect

- **WHEN** 完整FO的 `evalThenFin` 先调用上述 `bump` 并保存返回值，随后finally把字段置为100
- **THEN** 完整恢复源码 SHALL 保持原有return/finally顺序，初值7得到8/100，初值MAX_VALUE得到MIN_VALUE/100；固定main初值0的输出为1/100。MUST NOT 通过删除辅助方法、改原Java或oracle、仅编译方法片段来通过验收

#### Scenario: Field identity and value consumers must be proved

- **WHEN** 读写字段的物理声明、owner/name/descriptor/staticness或可更新性不能闭合，或写回与返回并非同一新加法值、存在额外alias消费者/插入效果/跨块或handler范围
- **THEN** 本能力 MUST NOT 将候选呈现为已证明的前置更新；受影响范围保留可定位的bytecode与物理来源，不能只比较显示字段名、猜测目标或认领部分链。其它既有规则能正确恢复的形态继续由其原契约处理

#### Scenario: Origins retain the read and the returned write

- **WHEN** 上述静态前置更新经公共库或JSON CLI恢复
- **THEN** 正文与source map SHALL 保留同一物理方法的字段读、常量、加法、复制、写回和return锚点；复制或算术不能因被折叠而丢失来源，字段producer与写入/返回consumer身份不得串用

#### Scenario: A stop commits no partial update

- **WHEN** 候选证明或发射期间观察到本次真实预算、取消或期限停止
- **THEN** 结果 MUST 保持既有停止原因、位置与真实usage，不发布部分前置更新正文或source map；不得将停止当普通缺证后继续后继构建，也不得用入口预取消代替证明期停止验证

#### Scenario: Existing updates keep their own returned values

- **WHEN** 同时运行既有实例字段前置/后置更新、静态postfix旧值消费者及无值字段单位更新
- **THEN** 原更新的返回值、求值次数、拒绝边界及物理来源 SHALL 保持；本片不得将旧值返回改成新值，也不得把减一、窄/宽型或不满足原条件的字段纳入本能力

#### Scenario: Whole source execution proves recovery

- **WHEN** 受控javac23 --release8与真实javac8的FO分别经最终冻结CLI恢复，并将每份完整生成Java原样重编后在Java8/23运行
- **THEN** 固定main与独立driver的非零/溢出/return-before-finally结果 SHALL 与对应原class逐项相同；rebuilt classpath不得混入原class/JAR，不允许改生成文本或删方法。CLI exit0、Complete或语法/质量平面不能替代实际重编与运行证据

### Requirement: A proved conditional return and fallthrough share one finally

系统 SHALL 恢复可证明的无循环条件try，其一个正常出口先保存int返回值、另一个正常出口落穿，两个出口与唯一catch-all异常出口各执行同一条直线副作用清理。输出 MUST 保持值求得位置、每路径一次清理、原异常或清理异常的优先级与物理来源；缺证保持既有拒绝，真实执行停止保持原原因和用量。成功 MUST 以完整生成源码原样重编及隔离运行对照验收。

#### Scenario: Return and fallthrough keep separate completions

- **WHEN** 固定条件体对空数组或[2]正常落穿，对[3]在try内取得返回字段的值，并在两条出口各执行同一清理
- **THEN** 恢复 SHALL 保持落穿后返回-1及条件成立时返回已取得的3000；每次清理一次，MUST NOT 把正常落穿改为条件返回或丢失方法后继

#### Scenario: The return value is captured before cleanup

- **WHEN** 未改driver把返回字段置3000，清理中原有println的受控实现把该字段改为99
- **THEN** 原类与完整重建类 SHALL 都返回3000且字段变99、清理次数为1；MUST NOT 在清理后重新读取字段来取得返回值

#### Scenario: An exception runs cleanup once and keeps its identity

- **WHEN** null输入在受保护数组读取处抛NullPointerException，清理正常完成
- **THEN** 系统 SHALL 保持一次清理及原异常的传播，不把该路径转为返回值、不生成吞异常的catch，也不重执行抛异常的producer

#### Scenario: A cleanup exception replaces the pending completion

- **WHEN** 固定driver令原println调用抛专用清理异常，分别覆盖待返回3000与受保护NullPointerException两条路径
- **THEN** 两条路径 SHALL 都只执行一次清理并传播专用清理异常；MUST NOT 让自身handler再次捕获清理操作、重复执行清理、恢复原返回或优先抛原NullPointerException

#### Scenario: Copies and physical ownership are complete

- **WHEN** 三份清理经证明折叠为一个finally
- **THEN** 正文与来源 SHALL 保留受保护条件、值保存/返回、两条正常清理与异常保存/重抛的实际方法及BCI；没有被证明的入口、额外消费者、跨范围效果或副本差异 MUST 阻止本规则认领。其它规则已正确恢复的形态保持原契约

#### Scenario: Proof work preserves actual stops

- **WHEN** 新候选证明已开始，真实预算、取消或期限在该证明或正文提交前被观察到
- **THEN** 恢复 MUST 保留原停止原因、位置与已准许用量，不发布部分证书、ownership或未提交正文/来源，不把停止当普通缺证继续后继恢复；真实证明收费中的预算/取消验证不能由入口预取消或伪造错误代替

#### Scenario: Full source and independent driver prove recovery

- **WHEN** 真实javac8及javac23 --release8生成的独立完整类分别经最终CLI恢复
- **THEN** 每份完整report.text SHALL 原样重编，未改driver仅对rebuilt类编译后在Java8/23运行，六组固定观察逐字匹配原类oracle；classpath不得混原class/JAR，不得修生成文本或删方法，CLI exit0或结构平面不替代执行证据

#### Scenario: The parent finally work keeps its remaining gaps

- **WHEN** 本片验收独立完整类及原FY.loopless方法
- **THEN** 原完整FY与FX的所有方法 SHALL 继续如实报告并另存整类重编结果；只恢复loopless不得被标为noCall/finReturn或整个父计划已完成。既有FO、直线/条件清理及其它finally控制保持原契约，不通过删除失败方法、调整oracle或改旧计费表完成本片

### Requirement: A proved loop-local finally preserves its pending return and next iteration

系统 SHALL 恢复有完整证据的int数组循环内条件try：命中条件时先保存int返回值，未命中时继续，finally在每条离开try的路径上对同一int局部作相同更新。输出 MUST 保持求值顺序、每路径一次清理、循环更新与真实异常范围及来源；缺证保留原拒绝，实际执行停止保留原原因与用量。成功 MUST 经完整生成源码原样重编及隔离执行对照验收。

#### Scenario: A pending return retains the value before local cleanup

- **WHEN** 固定noCall形状从c=0开始，每轮x==3时取得c+7、finally令c加100
- **THEN** 输出 SHALL 让[3]返回7、[1,3]返回107、[1,2,3]返回207、[3,1]和[3,3]返回7；MUST NOT 在清理后重新计算c+7、漏掉return或继续执行后续轮次

#### Scenario: Fallthrough performs cleanup and loop update exactly once

- **WHEN** 输入为空、[1]、[1,2]或[1,2,1]，没有触发提前返回
- **THEN** 输出 SHALL 分别返回0、100、200、300，保持每个有效轮次一次清理及一次索引更新，不丢失方法最终return、不重复或提前清理

#### Scenario: Array reads keep their actual exception boundary

- **WHEN** 原方法在进入try前读取数组长度与本轮元素，null输入于循环准备处抛NullPointerException
- **THEN** 恢复 SHALL 保持读取在try外并传播原异常；MUST NOT 扩大保护范围、把数组读取移入finally或为假定的受保护异常执行额外清理

#### Scenario: Incompatible copies or value flow remain unclaimed

- **WHEN** 清理副本的局部或增量不同、待返回值有额外消费者、存在未解释的写入/入口/异常范围，或清理所读的实际值流无法完整证明
- **THEN** 本规则 MUST 不认领未证明结构，保留bytecode、拒绝原因和物理来源；同slot或显示名称相同不能代替值流证据，不能普遍放宽其它finally规则

#### Scenario: Physical origins include the lead and every completion

- **WHEN** 公共库或JSON CLI交付该已证明循环finally
- **THEN** source map SHALL 保留同一物理方法的try外数组读取、受保护条件、返回值保存与消费、三个清理副本、handler绑定/重抛以及循环更新的实际BCI；折叠副本不得丢失异常表事实或原始分析

#### Scenario: A late proof stop commits no partial ownership

- **WHEN** 候选已经开始实际证明，预算、取消或期限在证明或正文提交前首次被观察到
- **THEN** 系统 MUST 保留实际原因、位置和已批准用量，不发布部分证书、块ownership或未提交正文/来源，不将停止当普通缺证继续；预算与取消须有真实证明期检查验证

#### Scenario: Whole source and the unchanged driver prove the bounded slice

- **WHEN** 真实javac8及javac23 --release8的独立NoCallFinally完整类经最终冻结CLI恢复
- **THEN** 两份完整text SHALL 原样重编，未改driver只对rebuilt类编译后在Java8/23运行，十组固定观察逐字匹配84字节原oracle；不得混用原class/JAR、改生成文本、删方法或改oracle。运行观察不直接证明待返回之后不可观察的局部清理次数，该结论还须独立结构和值流证明

#### Scenario: The broader finally parent retains unresolved cases

- **WHEN** 本片独立完整类通过验收，并重新观察原FY.noCall
- **THEN** 原FY/FX所有方法及整类重编结果 SHALL 继续完整记录，finReturn及其它未证形状保留真实缺口，不把局部成功当父计划全部完成；既有FO、LooplessFinally与其它finally控制保持原行为和计费契约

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

### Requirement: A proved loop transfer retains complete finally handler evidence

系统 SHALL 完整恢复有充分证据的int数组循环continue或break清理形：本轮正常转移与落穿均对同一int局部作同一更新，catch-all出口保存原异常、清理并重抛。输出 MUST 保持转移目标、每路径效果、真实保护范围及物理来源；不能仅因handler无正常前驱而省略未证明的异常语义。缺证保持原拒绝，实际停止保留原原因与用量，成功须经完整生成源码原样重编及隔离对照验收。

#### Scenario: Continue advances while break exits

- **WHEN** 固定两方法从c=0开始，遇x==3分别continue或break，其它轮次先c加x，离开try时均c加100
- **THEN** 输入[3,4] SHALL 分别返回204与100，[1,3,4]分别返回305与201，[3,3]分别返回200与100；MUST NOT 合并转移目标、遗漏清理或额外运行break后的轮次

#### Scenario: Ordinary iterations keep both local updates

- **WHEN** 固定方法输入为空、[1]或[1,2]且没有命中转移条件
- **THEN** 两方法 SHALL 分别返回0、101、203，并保持int溢出及原每轮本体更新与清理更新的顺序和次数；不得因去除fallback而丢失一次局部写回

#### Scenario: Protection starts after array reads

- **WHEN** 原数组长度和本轮元素读取位于try外，null在循环准备时抛出NullPointerException
- **THEN** 恢复 SHALL 保持该真实边界；不能把数组访问移入try、为try外异常执行清理，或把未发生的受保护异常声称为运行已覆盖

#### Scenario: The exceptional completion needs full evidence

- **WHEN** 系统认领catch-all保存/清理/重抛出口，或基于受保护操作不可抛异常而采用等价正常表示
- **THEN** 所有物理保护范围、入口、实际effects及异常值身份 SHALL 完整证明；有可达异常边时须保留原异常经过一次清理后重抛的语义。MUST NOT 仅凭没有正常前驱、没有运行触发或原handler只剩注释就宣称完整恢复

#### Scenario: Different effects or values remain unclaimed

- **WHEN** 副本局部/增量不同、保护范围或handler身份改变、异常保存/重载不是同值、存在额外消费者/正常handler入口/可能抛出的新操作
- **THEN** 本能力 MUST 不认领未证明部分并保留诊断、bytecode及物理来源；原named-catch与其它finally规则不得因此放宽，已有正确能力仍按其原契约处理

#### Scenario: Every physical operation keeps its origin

- **WHEN** 公共库或JSON CLI交付上述已证明方法
- **THEN** 方法 SHALL 为Java/Structured且无该handler的fallback，完整text及source map保留同一物理方法的try外读取、条件、两条正常清理、转移、handler保存/更新/重抛、循环更新与最终return的全部实际BCI；不能靠空语句或伪造来源覆盖未证明指令

#### Scenario: Real proof stops publish no ownership

- **WHEN** 候选已经开始真实证明，预算、取消或期限在证明或正文提交前被观察到
- **THEN** 系统 MUST 保留原原因、位置及已批准usage，不发布部分证书、块ownership或未提交正文/来源，不把停止降为普通缺证后继续；真实证明期预算/取消检查不能由入口预取消或伪造错误代替

#### Scenario: Complete source execution defines the bounded acceptance

- **WHEN** 两真实编译器原独立完整类经最终冻结CLI恢复，未改driver只对原样重编的完整生成类编译后在Java8/23运行
- **THEN** 固定多组continue/break/落穿/null/溢出观察 SHALL 逐字等原class oracle，rebuilt classpath不混原class/JAR，不改文本/driver/方法/oracle。原FX/FY/FO完整类与JADX对照须如实保留，运行不可观察的handler事实仍依赖独立静态证明；本片不代表父计划或任意JAR/WAR全部完成

### Requirement: Typed List foreach preserves the existing body binding

系统 SHALL 在同一物理方法的完整源码证明已确定 iterable 为精确 `List<E>`、逐元素转换与 E 完全匹配时，将受支持的 Object foreach 与正文首句元素 cast 呈现为 typed E foreach。系统 MUST 保持逐元素检查先于原目标写入和任何用户效果。默认保留已有元素合成名字、原目标声明作用域、正文绑定位置及其余语句；仅在唯一元素绑定、全部局部读写和词法可见性完整证明原目标只属于该循环时，系统 SHALL 将已有原目标名字提升为头变量，删除对应首句和无其它用途的外提空声明，不改变其余引用的变量含义。

#### Scenario: Nested declaration and assignment bindings

- **WHEN** 完整输入包含两层受证 foreach，外层正文首句给循环外空声明变量赋值，内层正文首句声明变量，二者均从唯一元素作相同精确 E 转换
- **THEN** 完整类源码 SHALL 同时呈现两个 E foreach；全部使用范围闭合时，两头分别使用已有外层与内层目标名字且不再保留中间复制或无用空声明。任一绑定缺证时仅保留该绑定的已可靠 typed 头和原声明/赋值，不为另一层的美化删掉它

#### Scenario: Empty iteration and externally observed local

- **WHEN** iterable 为空，或循环前/后可观察原赋值目标，或正文内有同名但不同作用域的变量
- **THEN** 系统 MUST 保持零次迭代、最后成功元素绑定及循环退出后的可观察值和变量解析关系；有初始值、循环外用途或无法区分的同名绑定时 MUST 保留原目标声明及正文写入，不把这些变量重新绑定为头变量。无外部用途的空声明仅能在完整作用域证明后删除

#### Scenario: Typed foreach is the only source-body projection

- **WHEN** 受支持方法的泛型参数与唯一逐元素转换已完整证明，但正文没有其它调用实参转换或包装需要改写
- **THEN** 系统 SHALL 仍完成 typed foreach，并在绑定用途也完整证明时提升已有元素名字；两者均不能依赖无关正文改写偶然触发

#### Scenario: Element conversion fails

- **WHEN** null iterable、null 元素、污染列表中的错误类型元素或 iterator/hasNext/next 抛异常
- **THEN** 完整生成 Java 的异常类型、已完成目标写入、列表状态和事件顺序 SHALL 同原 class；失败转换之前不得写原目标，正文效果不得提前执行，移除中间复制不得改变循环外可见的最后值

#### Scenario: Source or binding evidence is incomplete

- **WHEN** 泛型源码证明未完成、源码元素与物理 cast 不等、源不是受支持的直接参数、首句转换不唯一或位于其它异常范围、或原 next/cast 结果在受证绑定之外还有消费
- **THEN** 系统 MUST 保留已有可靠泛型/循环/正文表示，不猜测元素类型、不吞掉 cast、不发布部分 typed 投影。仅变量用途或可见性证明不足时 MUST 保留已证明的 typed 头和原正文绑定，不能因此降级可靠元素类型

#### Scenario: Evidence scope and transactional stopping

- **WHEN** 相同输入使用 default/all/no-rule-details，或新投影遇到预算、取消或期限停止
- **THEN** 完成产物的完整类/方法投影 SHALL 一致，原始方法恢复文本与其自身来源映射 SHALL 保留；停止 MUST 原样传播，当前事务不得发布半完成的声明删除、头变量替换或正文，方法 map 不得冒称属于投影后的类文本

#### Scenario: Visible declaration and all uses belong to the loop

- **WHEN** 元素来自唯一首句绑定，原目标只有该物理写入，全部读取都位于该循环正文，原声明在真实词法祖先中可见且没有其它同名绑定
- **THEN** 系统 SHALL 使用原目标已有名字呈现头变量，保留正文其它表达式、语句、求值次数及访问对象；有调试名时保留该名，没有调试名时保留已有确定性局部名，不猜原始源码名

#### Scenario: Sibling scopes and reused locals do not authorize a fold

- **WHEN** 相似声明位于另一个 if/else、catch/finally 或 switch 分支，局部槽位在别处复用，有额外写入、循环外读取、未闭合值合流，或存在无法完整区分的捕获/遮蔽
- **THEN** 系统 MUST 不借相同名字、槽号或指令来源把不同词法绑定合并；缺证的可选折叠保持原 typed 头与正文绑定，不删另一个分支的声明

#### Scenario: Removed bindings retain physical origins

- **WHEN** 唯一首句及其无用空声明被提升到已证明的 foreach 头
- **THEN** 投影 SHALL 保留这些被折叠节点的同一物理方法来源；原方法 text 及其 source map 仍逐字保持，只在其自身文本坐标中验证全部物理指令，不伪造投影全文映射

### Requirement: A committed iterator foreach removes only its wholly consumed ancestor declaration

系统 SHALL 在已成功恢复的 iterator foreach 完整消费某个局部变量、并且唯一无初值声明位于该循环可见的真实祖先作用域时，清除这条失用迭代器声明。系统 MUST 保持循环的全部效果、元素绑定、其他声明及后续使用关系；单个 SSA 值被消费不能代替整个局部变量失用的证据。缺证时 MUST 保留已有可靠循环和声明。

#### Scenario: Nested iterator has an unused ancestor declaration

- **WHEN** 完整方法中内层 iterator foreach 已证明，迭代器只在该循环的创建、条件与 next 访问使用，唯一祖先空声明确实只服务于该循环
- **THEN** 方法恢复文本及完整类源码 SHALL 不再包含该空声明，嵌套 foreach 及其他正文保持，零次迭代、异常、状态和事件顺序 SHALL 与原 class 一致

#### Scenario: Another value of the same local remains observable

- **WHEN** 同一个局部变量在循环外、另一个异常分支或循环前后还有读写，即使当前 iterator 值的 uses 已经闭合
- **THEN** 系统 MUST 保留该变量所需声明和所有其他读写，不把不同 SSA 值误当成不同声明，也不能为此撤回已经可靠的 foreach

#### Scenario: Slot reuse and sibling declarations remain distinct

- **WHEN** 相同槽号承载另一个已区分的局部变量，或存在同名兄弟分支声明、有初值声明、同来源锚点的其他节点或重复匹配
- **THEN** 系统 MUST 按实际变量、节点形态与词法范围区分；证据不唯一时保留相关声明，不删除另一个变量或分支的声明

#### Scenario: A speculative foreach is discarded

- **WHEN** 子循环候选成功后，其所在分支或整方法被既有恢复逻辑回滚、拒绝或替换为 bytecode quote
- **THEN** 该候选 MUST 不能授权删除最终输出中仍需保留的声明；只有最终实际存在的受证循环能够消费相应空声明

#### Scenario: Origins and output planes remain truthful

- **WHEN** 一条受证祖先空声明被清理，并以 default、all 或显式包含 SourceMap 的证据请求恢复同一输入
- **THEN** 各请求的代码决定 SHALL 一致，被消费指令来源仍可在对应循环找到；raw 方法 map SHALL 对应新 raw 方法文本并保持全部物理指令和合法 UTF8 区间，不能把旧坐标或方法 map 冒称为完整类投影 map

#### Scenario: Cleanup encounters a real execution stop

- **WHEN** 变量用途核验、最终作用域匹配或清理遇到预算、取消或期限停止
- **THEN** 系统 MUST 沿既有停止契约报告，不能转成普通缺证并继续发布半完成方法；成功发布的其他内容继续遵循既有操作停止和输出承诺

### Requirement: Proved List body calls omit redundant Object presentation wrappers

在已有可靠结构化 List 方法中，对精确 `String.equals(Object)` 和 `List.remove(Object)` 调用，若实参为物理元素转换、局部存取和来源均闭合的引用局部值，且去掉 Object 展示包装后源级绑定仍与原调用一致，系统 SHALL 在完整方法及类源码中省略该包装。实参求值次数、顺序、异常和方法选择 MUST 保持一致。remove 的实参类型 MUST NOT 用作 List 元素类型推断依据。

#### Scenario: Fixed nested String loops match their source calls

- **WHEN** 固定 JADX TestNestedLoops 的两层 String foreach、局部绑定和调用均已证明
- **THEN** 完整方法及类源码 SHALL 输出 `s1.equals(s2)` 和 `l1.remove(s2)`，继续保留 `l2.add(s1)`、两层 typed foreach 和原名；完整源码重编译后的运行结果 SHALL 与原始 class 一致

#### Scenario: Reference Integer removal keeps the Object overload

- **WHEN** 同范围内已证明的局部值类型为 Integer，物理调用为 List.remove(Object)，且已有其它事实独立支持泛型声明
- **THEN** 系统 SHALL 允许省略 Object 展示包装并保持 remove(Object) 选择；MUST NOT 将该引用实参误当 primitive int，也 MUST NOT 据此推断 List<Integer>

#### Scenario: Unknown optional proof preserves reliable recovery

- **WHEN** 可选清理缺少唯一声明、赋值、物理值链、精确调用或唯一 AST 包装证据
- **THEN** 系统 SHALL 保留该包装及已有可靠泛型、typed foreach 和原名；MUST NOT 因可选清理缺证让完整方法退回原始擦除形式

#### Scenario: Overloads and physical conversions remain observable

- **WHEN** 调用接收者具有 equals(String)/equals(Object) 重载，实参为需要保持选择的 primitive int 装箱表达式，或实参含真实 CHECKCAST
- **THEN** 系统 MUST 保留原重载和物理转换语义；真实 CHECKCAST 的错误类型异常和 null 行为 SHALL 与原 class 一致；MUST NOT 用通用 Object 包装删除规则处理这些表达式

#### Scenario: Evidence planes and stops remain intact

- **WHEN** 同一输入通过 default/all/essential evidence 请求输出，或证明及投影发生预算、期限或取消停止
- **THEN** 成功的完整源码 SHALL 一致，raw RecoveryReport 文本、原始 source map 及物理事实 SHALL 保持不变；Stop SHALL 沿已有契约传播，MUST NOT 发布半完成方法或部分投影

### Requirement: Proved indexed List bodies preserve generic parameter declarations

对已完整恢复、结果仍为原物理 void 或精确 primitive 的方法，若 List 参数的全部用途与其合法 Signature、元素转换及源级调用均已证明一致，系统 SHALL 在完整方法及类源码中恢复相应 `List<E>` 参数声明。系统 MUST 保持原方法选择、返回类型、读取次数、求值顺序和异常时序；MUST NOT 仅凭 Signature 或一个结果转换猜测安全的泛型正文。

#### Scenario: Fixed indexed String loop retains its generic signature

- **WHEN** 固定 TestNestedLoops2 的 List<String>、size/get 调用、String 元素转换和 boolean 方法体均已证明
- **THEN** 完整方法和类源码 SHALL 输出 `java.util.List<java.lang.String>` 参数，保留已恢复的外层索引循环、内层循环及返回表达式；完整源码重编译后的正常和异常结果 SHALL 与原始 class 一致

#### Scenario: Physical get conversion remains observable

- **WHEN** 已证明的 get(int) 结果通过真实元素 CHECKCAST 被使用，输入含 null、错误元素、越界或会抛错的 List 实现
- **THEN** 系统 SHALL 保留该真实转换及其原有执行位置，完整生成源码的 size/get 事件、返回值和异常 SHALL 与原始 class 一致；MUST NOT 把该转换当展示包装删除

#### Scenario: Primitive result remains exact

- **WHEN** 泛型参数声明被恢复且方法结果为原物理 boolean、int、long 或其它 primitive
- **THEN** 输出 SHALL 保留同一精确结果类型及正文；MUST NOT 因若干类型共享 JVM return opcode 而互换其源类型，也 MUST NOT 据此接纳未证明的引用、数组或类型变量结果

#### Scenario: Missing body or element proof keeps reliable erased output

- **WHEN** 缺少唯一的参数用途、get/转换关联或源节点证据，存在额外写入、别名逃逸、未支持的成员/签名、错元素转换或无法闭合的值合流
- **THEN** 系统 SHALL 保留原先可靠的循环、正文、物理转换和擦除声明，并准确报告泛型投影未证明；MUST NOT 发布部分改写或凭同名/相邻位置匹配其它值

#### Scenario: Evidence selection and execution stops preserve output contracts

- **WHEN** 同一输入以 default/all/essential 请求完整源码，或证明和提交遇到预算、取消、期限停止
- **THEN** 成功请求的代码决定 SHALL 一致，raw 方法文本及对应 source map SHALL 保持同一恢复平面的真实性；真实 Stop MUST 原样传播，不能转为普通缺证后发布半完成声明

### Requirement: Proved assignment conditions permit int widening from narrow numeric values

当条件内局部赋值的值、执行路径、目标变量及其 `int` 声明均已证明，且右值有确切的 `byte`、`short` 或 `char` Java 类型时，系统 SHALL 接纳合法扩大转换，恢复原条件位置的一次赋值。系统 MUST 保留右值的值、求值次数、异常时序及赋值后变量的读取；MUST NOT 仅因共享 JVM 栈类别而认定源类型可转换。

#### Scenario: Fixed character-producing loop is completely recovered

- **WHEN** 固定完整 `TestLoopConditionInvoke` 的字符调用、局部赋值和循环早返路径均已证明
- **THEN** 系统 SHALL 输出完整结构化的 `test(C)Z` 与可重编译的完整类，保留一次条件调用、终止字符判断、命中返回与退出后位置恢复；MUST NOT 因合法 `char` 到 `int` 赋值而撤回整个方法

#### Scenario: Dynamic input preserves values and effects

- **WHEN** 独立完整控制输入覆盖立即命中、先不匹配再命中、非零起始位置遇终止符、终止符等于查找值、数组越界及字符65535
- **THEN** 完整生成类重编译后的返回、异常类别、位置、调用次数及事件顺序 SHALL 与同一原始输入一致，右值 MUST 在原条件位置只求值一次，MUST NOT 插入冗余强制转换或提前求值

#### Scenario: Exact assignments retain their existing behavior

- **WHEN** 已证明的右值类型与目标声明完全相同
- **THEN** 系统 SHALL 保留既有赋值准入、源文本和物理来源；新增扩大转换能力 MUST NOT 改变原精确类型路径

#### Scenario: Missing type or incompatible conversion remains refused

- **WHEN** 右值类型未知、boolean 与不同类型混用、引用与基本类型混用、引用类型不匹配、发生窄化，或局部复制/使用/路径证据不完整
- **THEN** 系统 MUST 保留原拒绝与物理来源，MUST NOT 将缺证或 JVM int 栈形当成扩大转换证明，也 MUST NOT 发布部分条件赋值

#### Scenario: Evidence and stops preserve atomic output

- **WHEN** 同一输入请求 default/all/essential 证据，或赋值构建遇到预算、取消、期限停止
- **THEN** 成功请求的代码决定 SHALL 一致，raw方法与source map SHALL 对应真实物理方法和BCI；真实停止 MUST 继续经原事务传播，MUST NOT 变成缺证后发布半完成源码或映射

### Requirement: A proved entry-split integer prefix loop preserves initial and recurring updates

系统 SHALL 恢复有完整物理拓扑、SSA及精确局部类型证明的条件初始int前缀循环：入口分支选择先更新值或直接检查计数；计数非零时先更新计数、再执行同一值更新并重新检查；退出返回实际值。首片只覆盖三个不同局部绑定、无异常/调用/内存效果、单前缀更新/单计数更新/单条件/单返回闭合的形状。输出 MUST 保留初始路径、每轮次序、int溢出、退出值和物理来源，缺证保持原整方法拒绝。

#### Scenario: Skipping the first prefix does not skip recurring prefixes

- **WHEN** 值初始17、前缀加3、计数每轮减1，入口选择跳过或不跳过首次前缀，计数为0、1、2
- **THEN** 完整重建类 SHALL 分别得到跳过时17/20/23、不跳过时20/23/26，与原class相同；输出包含对应条件初始更新、循环及最终return，不能丢掉首次或重复某轮更新

#### Scenario: Integer wrapping and structural variants remain faithful

- **WHEN** 已证明相同图形的值靠近int上下界，或只改变有符号更新常量、合法局部槽/参数位置及入口分支极性
- **THEN** 恢复 SHALL 依据实际操作、槽绑定和分支sense呈现，与原class的32bit环绕结果及原始选择一致，不匹配固定类名、descriptor、BCI、槽号或+3/-1常量

#### Scenario: One physical prefix retains both displayed origins

- **WHEN** 受证前缀在条件初始位置和循环尾各展示一次
- **THEN** 两个源码span MUST 指向同一物理方法与真实前缀BCI，入口/条件/尾更新/goto/return的全部物理BCI可追；不得伪造第二物理节点或丢掉重复展示中的来源

#### Scenario: Additional edges effects or ambiguous locals preserve refusal

- **WHEN** 图存在额外入口/出口/live块、异常或调用/monitor/内存效果、别名更新、非Int或Unknown更新类型、SSA/绑定缺证、栈逃逸、jsr上下文或未accounted指令
- **THEN** 本片 SHALL 不发布该结构化候选，保留完整拒绝、原始物理事实与来源，不放开一般不可约图或输出只有一半效果的源码

#### Scenario: Budget and cancellation do not publish half a duplicated prefix

- **WHEN** 候选拓扑/SSA证明、复制前缀、任一AST输出或来源物化遭遇真实预算拒付或取消
- **THEN** 系统 MUST 原样保留停止原因和实际用量；正文构建或提交前的停止不发布正文/映射，不能回退成成功空代码、只留初始更新或仅留循环尾更新，重复展示的真实输出分别计费；正文完整提交后的可选SourceMap物化停止 SHALL 沿用既有EvidencePhase契约，保留完整正文并仅交付完整节点的可靠映射前缀，显式标记Partial/None及原Stop，不发布半个节点或伪称完整映射

#### Scenario: Complete comparison does not imply whole-family coverage

- **WHEN** 交付本片的公共库/CLI与原始/JADX/Jarde完整类对照
- **THEN** 成功源码 MUST 原样经两编译器与隔离JVM对照，保留全部失败与负向边界；原Smali/DEX、其它不可约图及整个CF08/71单元账本不得由该构造JVM正例自动标为完成

### Requirement: A proved if-arm entry transfer retains its nested-loop origin

已恢复if的非空臂若以前导唯一无条件跳转块进入紧邻的嵌套循环，且完整物理控制流和唯一归属证明该关系，系统 SHALL 在真实if源码span上保留该跳转的派生物理来源。变换 MUST 只增加真实来源，保持Java文本、方法/类身份、物理事实及既有拒绝不变，不把该要求推广为任意goto或所有结构的完整BCI映射保证。

#### Scenario: Original Raung entry edge is traceable

- **WHEN** 请求真实TestLoopRestore2原class或原JAR中 `test([I[I)V` 的来源映射，其十条物理指令包含从if臂进入循环的goto
- **THEN** 已恢复源码 SHALL 保留十条指令的可靠来源，入口goto作为if的派生origin；每个span均为有效UTF8边界并指向精确原方法/类，不制造独立Java跳转语句

#### Scenario: Incomplete or different entry proof adds no guessed origin

- **WHEN** 前导块含其它指令/效果、存在额外或异常出口、目标不是紧邻循环入口、物理身份或控制流证据不足
- **THEN** 本次规则 MUST 不附加猜测来源，保持既有源码与拒绝，不挪用其它块、循环出口或上下文clone的来源

#### Scenario: Evidence selection and real stops retain their contract

- **WHEN** 同一输入分别请求default/all证据，或证明、来源构建、后置映射物化遭遇真实预算/取消停止
- **THEN** 成功请求的Java文本与精确来源 SHALL 一致；停止 MUST 原样传播并保留实际用量，正文提交前不发布半成品，正文提交后映射停止沿用可靠完整节点前缀及显式Partial/None，不改变既有发布协议

#### Scenario: Comparison preserves the upstream evidence boundary

- **WHEN** 验收该原始Raung形态的完整原始/JADX/Jarde输出
- **THEN** 生成源码 SHALL 原样交两编译器，所有失败保留；不执行上游未提供oracle的目标方法，不以编译成功声称运行等价或JADX精确while文本通过，亦不关闭整个CF08或71/612账本

### Requirement: Proved literal boolean local flags preserve their consumers

系统 SHALL 在非参数局部标志的全部写入、合并和读取均被证明属于同一布尔用途，且存在独立布尔描述符消费时，将其 0/1 初始化与更新恢复为布尔声明和赋值，并保留相应消费语句；调试名称或整数形态本身 MUST NOT 构成布尔证明。

#### Scenario: Loop flag retains printing and labeled exit
- **WHEN** 完整输入含初始化 false、命中后置 true 并带标签跳出嵌套循环的局部标志，退出后参与布尔拼接与布尔返回，且其生产消费证明闭合
- **THEN** class/JAR 的 default/all 结果 SHALL 保留布尔赋值、带标签跳出、打印和返回；完整源码重编后，在有限原始用例上的返回、异常类别与 stdout SHALL 与原件相同

#### Scenario: Debug metadata does not supply missing proof
- **WHEN** 相同方法 Code 分别携带或不携带局部变量调试表
- **THEN** 两种输入 SHALL 获得相同的布尔类型结论；缺少代码证明时 MUST NOT 仅凭变量名称或调试描述符提升类型

#### Scenario: Mixed integer use or incomplete producer refuses promotion
- **WHEN** 存在非 0/1 或未证明写入、整数消费、歧义复用、未知合并输入，或只有整数分支测试而没有独立布尔消费
- **THEN** 系统 MUST NOT 通过本规则将该局部变量提升为布尔，也 MUST NOT 将消费语句伪报为已结构化恢复

#### Scenario: Proof stops preserve reporting and publication boundaries
- **WHEN** 布尔证明遇到真实预算耗尽或取消
- **THEN** 系统 SHALL 沿既有停止契约传播原因和实际用量，MUST NOT 发布未完成证明的声明、正文或来源映射，也 MUST NOT 把停止降为缺证成功

### Requirement: Proved loop-local joins preserve direct continue and conditional break

系统 SHALL 在循环更新与分支完成路径均被证明时，恢复普通循环内正常分支的局部汇合，并保留绕过该汇合的直接 continue 和后续条件 break；无法闭合的路径 MUST NOT 通过本规则伪造为可执行的结构化源码。

#### Scenario: Equality continues before the later break test
- **WHEN** 完整输入的循环在小于/大于比较后分别修改数组、相等时直接继续，只有前两种情况才执行后续条件 break，且所有路径证明闭合
- **THEN** 恢复源码 SHALL 保持相等路径绕过后续break测试、其余路径先修改再测试；每条继续路径 SHALL 执行一次循环更新，break路径 MUST NOT 执行该更新

#### Scenario: Post-loop effects and exceptional paths remain faithful
- **WHEN** 输入还含循环后的字段更新，并以有限用例触发正常遍历、continue后break、空数组、null数组和可达整数环绕
- **THEN** 完整源码重编后的数组、字段、异常类别及stdout SHALL 与原件相同，异常发生前后的副作用边界 MUST NOT 改变

#### Scenario: Metadata and evidence selection preserve the conclusion
- **WHEN** 相同方法分别以debug/no-debug以及class/plain JAR的default/all请求恢复
- **THEN** 目标方法 SHALL 获得相同的结构化恢复结论；证据选择 MUST NOT 改变同一输入的Java全文、方法身份或来源映射，来源anchor MUST 指向正确物理方法的有效指令

#### Scenario: Unproved routing preserves refusal
- **WHEN** 候选分支含无法证明的额外入口、旁路、更新跳过、重复所有权、未知克隆或异常转移
- **THEN** 系统 MUST NOT 依此规则把它伪造为局部汇合或continue，MUST NOT 静默丢弃任何路径或效果

#### Scenario: Proof stops retain atomic publication
- **WHEN** 新证明遇到真实预算耗尽或取消
- **THEN** 系统 SHALL 保留准确停止原因与实际用量，MUST NOT 发布未完成的声明、分支正文或来源映射，也 MUST NOT 将停止降为成功

### Requirement: Proved int array subtraction statements retain their exact operator

Java 8 recovery MUST present a non-returning int-array compound subtraction only when the existing same-run lvalue and operand-use proof closes, and MUST retain the bytecode operand order and exact subtraction operator.

#### Scenario: Exact non-returning subtraction updates one array element
- **WHEN** an int-array read and store share the proved array/index duplication and all unique consumers close on exact isub with old value on the left
- **THEN** recovery SHALL emit the equivalent subtraction assignment with each array/index/RHS evaluation once and in bytecode order

#### Scenario: Existing addition and returned-addition gates remain exact
- **WHEN** the existing addition or returned-addition form is analyzed beside the new statement form
- **THEN** recovery SHALL retain its existing operator and proof boundary and SHALL NOT admit a returned subtraction through that addition-only path

#### Scenario: An unapproved arithmetic or incomplete use proof refuses
- **WHEN** the opcode/operation pair is not approved or any lvalue, ordering or unique-use obligation is unproved
- **THEN** recovery MUST keep the explicit refusal rather than suppressing duplication or publishing a guessed assignment

#### Scenario: Proof interruption does not publish partial recovery
- **WHEN** the proof budget stops or the request is cancelled
- **THEN** recovery MUST preserve the actual stop outcome and MUST NOT publish a partial compound assignment

### Requirement: Proved post-test loop break prefixes preserve their statements

系统 SHALL 在普通后测循环的单块出口前缀被独占路径证明闭合时恢复可执行的结构化源码，保留break前语句与最终退出位置；未证明的出口 MUST NOT 通过本规则被伪造为安全break。

#### Scenario: Exit assignment executes before break

- **WHEN** 完整输入在一次迭代内先判断条件，满足时写局部值后跳出，否则继续体尾更新及循环测试，且出口前缀证明闭合
- **THEN** 恢复源码 SHALL 保持写入发生在break前且恰好一次，break路径 MUST NOT 执行体尾更新或后测条件，共享返回 SHALL 保留原值

#### Scenario: Complete source behavior agrees across metadata profiles

- **WHEN** 同一完整原件以debug/no-debug、class/plainJAR与default/all请求恢复，并用固定有限输入重编运行
- **THEN** 结构化结论、方法库存、身份和有效物理来源 SHALL 一致，证据选择 MUST NOT 改变同一输入全文或maps；运行结果、异常类别和stdout SHALL 与原件相同，不要求某种等价循环拼写

#### Scenario: Unproved prefix ownership refuses this rule

- **WHEN** 前缀共享入口、终点错误、跨越父scope、存在重复owner、未知克隆或未闭合的非正常转移
- **THEN** 系统 MUST NOT 通过此规则跳过或复制前缀效果，也 MUST NOT 静默将它当成无效果的跳转桥

#### Scenario: Proof interruption preserves atomic reporting

- **WHEN** 新证明遇到真实预算耗尽或取消
- **THEN** 系统 SHALL 保留准确停止原因与用量，MUST NOT 发布未完成的正文、声明或来源，也 MUST NOT 把停止降为成功或退款后继续

### Requirement: Preserve effectful body conditions after proved loop tests

对于已有纯循环测试之后、可由正常控制流独占的带效果条件主体，恢复器 SHALL 保留已证明的循环测试、主体效果的原执行位置、短路次序和break所属循环。系统 MUST 不因尝试把该主体继续合并为循环条件失败而丢失原本可完整表达的循环，也 MUST 不把效果搬入纯条件、移出循环或重复求值。未证明的结构仍遵循原拒绝和停止契约。

#### Scenario: Lookup and null guard remain inside each iteration

- **WHEN** 完整TestBreakInComplexIf原件在纯计数测试之后执行字符串构造、Map.get、null判断及受保护的字段判断
- **THEN** 输出 SHALL 是完整可编译的结构化目标方法，每次进入主体只执行一次lookup，null时不读字段，break时不执行后续length与计数更新，有限case的返回、异常类别、stdout和输入状态与原件相同

#### Scenario: Preserve a longer proved AND prefix

- **WHEN** 两个或更多已证明的AND循环测试后有带效果且可独占的主体条件
- **THEN** 输出 SHALL 保留整个已证明测试前缀和主体原执行位置，所有正常边和物理块有准确归属，不丢弃前缀测试或重复主体

#### Scenario: Preserve excluded shapes and operation stops

- **WHEN** 候选涉及初始表头效果、OR链、未证明目标、异常边、非独占入口，或恢复操作达到预算/取消
- **THEN** 系统 SHALL 保持相应既有证明或拒绝边界，停止仍为停止，不以成功主体替代结构失败，不发布半个正文或来源表

#### Scenario: Stable whole-class output and physical origins

- **WHEN** 同一完整debug或no-debug原件分别经class和plain JAR以及default和all evidence入口恢复
- **THEN** 系统 SHALL 保持目标身份、质量、完整源码及来源一致，来源均指向本方法物理指令；保留完整原件/JADX outer树及check/Point证据，并以候选API输出的完整TestCls/Point源码对重编和隔离运行（不注入原始Point binary），逐项报告来源缺口与工具链边界

### Requirement: Recover proved conditional rethrow and retry catches

Java 恢复 SHALL 支持一个普通物理保护块的具名 catch 重试循环：保护区正常完成后退出，handler 的一次条件分支分别到终止 throw 与效果语句后回到精确保护区入口。恢复 SHALL 保留条件求值、被抛值、效果顺序、异常作用范围和精确循环转移；每个真实块 SHALL 仅由一个结构位置拥有，物理转移的来源 SHALL 保留。该能力 MUST NOT 将结构证据升级为 JVM verification 或普遍语义等价声明。

#### Scenario: Complete original with conditional rethrow
- **WHEN** 对完整 `TestBreakInLoop2` 原件的 debug/no-debug class 请求 Java 恢复，且单保护块、唯一具名 handler、条件重抛分支及回跳分支均有闭合证据
- **THEN** 目标方法 SHALL 形成结构化的 try/catch 重试循环，正常完成退出、重抛终结、clear 与 sleep 仅在重试路径按原序出现；生成的完整类 SHALL 能重编，已声明可达输入的行为 SHALL 与原 class 对照一致

#### Scenario: Retry and terminal branch remain separate
- **WHEN** 独立可执行控制例实际触发一次失败后重试成功，或触发条件重抛，且两种条件极性分别有完整输入证据
- **THEN** 重编结果 SHALL 保留事件顺序、异常类型和值依赖、正常退出及输入变化，throw 后 SHALL 不发生重试效果，保护区外效果抛出的异常 SHALL 不被该 catch 接管

#### Scenario: Incomplete branch ownership is refused
- **WHEN** handler 或分支叶有未证明的外部入口、共享物理 handler、额外转移或异常边、错误保护范围、错误回跳目标或未闭合的终结
- **THEN** 该新增恢复能力 SHALL 拒绝该候选，保留既有有界降级、诊断及原始控制流来源，MUST NOT 因跳过、合并或复制未证明的执行路径或效果而发布完整结构

#### Scenario: Proof work stops without publishing a partial loop
- **WHEN** 候选证明或结构组装期间达到预算限制或取消
- **THEN** 恢复 SHALL 保留原停止原因、诊断、真实用量和已允许的可靠前缀，MUST NOT 发布未证明的循环、重复 owner 或在取消后重试收费

### Requirement: Proved conditional break bodies retain their complete loop effects

系统 SHALL 恢复头测循环中有完整证据、单入口无环且所有路径通往本循环同一出口的条件 break 分支体，保留各条件、赋值、循环更新和物理来源。系统 MUST NOT 因分支体不属于自然循环集合而将其写为空臂，也不能只写一条 break 丢弃分支内效果。

#### Scenario: Original Loop4 retains conditional multiplier assignment

- **WHEN** 对冻结的完整 TestBreakInLoop4 debug/no-debug 原件执行 class/JAR、default/all 反编译
- **THEN** 构造器、test、check SHALL 全部报告 structured；test SHALL 保留 for 初始化与更新、对 a/b 的条件赋值和本循环 break，且不留 17/23/29 的 uncovered 引文。完整生成源码在具备适配框架依赖的编译器下原样重编后，隔离 VM 对点号、a、b、c 分别返回 1、1024、1024、1；原 check 的实际结果及框架版本边界须单独如实记录

#### Scenario: Shared entries and nonclosing exit graphs remain refused

- **WHEN** 候选分支体出现外部额外入口、不同出口、循环回边、未证明的异常边、已占用块，或不能完整表达其控制流
- **THEN** 系统 MUST NOT 将该体发布为已完整恢复的循环；未被其他证明拥有的原始块、拒绝原因和物理事实 SHALL 保留，不得通过减少覆盖分母或静默去重隐藏缺口

#### Scenario: Break origins and bounded stopping stay faithful

- **WHEN** 恢复该分支体成功，或在证明、复制、遍历和发布途中遇到预算不足或取消
- **THEN** 成功输出的 break SHALL 指向本循环并保留实际条件/跳转指令来源；停止 SHALL 传播实际原因和用量，不发布部分 owner、不将停止伪装为普通形状拒绝。default/all 的正文、identity、quality 和源码映射 MUST 保持一致，映射引用须为有效 UTF-8 边界和物理方法范围

### Requirement: Proved named catch loop return tails preserve protected expression evaluation

系统 SHALL 在证据完整的普通命名 catch 中恢复初始化前缀、完整循环和单块返回表达式，保持表达式求值的原顺序及其异常处理。系统 MUST 保留原物理异常范围，不能因为范围右边界恰为不能抛异常的 return 指令，就丢弃整个返回表达式或把未受保护的效果移入 catch。

#### Scenario: Original Loop5 keeps parsing and early multiplier selection

- **WHEN** 对完整 TestBreakInLoop5 debug/no-debug 原件执行 class/JAR、default/all 反编译
- **THEN** 构造器、test、check SHALL 全部报告 structured；完整 test SHALL 保留数字缓冲追加、首个非数字非点字符处的 m/M、g/G 倍率选择和 break，以及随后转换、乘法、ceil、long 返回和 Exception 返回 -1。完整源码原样重编并隔离运行时，1.2、12am、13m、1G4、空串 SHALL 分别返回 2、12、13312、1048576、-1，与同 profile/runtime 原件逐项一致，check 结果与框架边界单独记录

#### Scenario: A sole terminal return can sit at the exclusive protected boundary

- **WHEN** 返回表达式所有可能抛异常和有副作用的指令都在同一已证明命名保护范围内，唯一范围外指令为恰位于右边界的末尾 return
- **THEN** 输出 SHALL 保持完整 try 中的 return 表达式与独立 catch body；原范围 [0,123)、handler124 和 return123 等物理事实 MUST 保持不变，不得宣称 return123 是受保护指令

#### Scenario: A proved catch binding does not retype the ordinary local sharing its slot

- **WHEN** 已恢复catch在处理器入口把该处理器收到的异常绑定到参数，而同一物理局部槽在正常body中存储double等普通局部值
- **THEN** catch头部绑定 SHALL 保持自己的词法声明，不得作为普通局部变量的跨类别赋值造成类型冲突；绑定来自错误处理器、错误路径或槽、非入口写入或不能证明为该处理器收到的异常时，MUST 保持原拒绝及逃逸检查，不得把无关值错误认作catch参数或用强制转换掩盖证据缺失

#### Scenario: Foreign exception scope and incomplete owners remain refused

- **WHEN** 出现额外入口/出口、未闭合循环、错误或额外异常行、handler 混入正常 body、越界非 return 指令、重复或遗失 owner，或返回尾不满足唯一末尾条件
- **THEN** 系统 MUST 拒绝发布该完整组合，保留全部未恢复事实和原原因；已被接受的旧 goto 路径及其它异常语义 SHALL 保持原契约

#### Scenario: Candidate interruption never publishes partial recovery

- **WHEN** 在前缀、循环、返回尾证明及发布期间遇到取消或预算不足
- **THEN** 系统 SHALL 传播真实停止原因与用量，不提交局部 owner 或泄漏试探状态；成功场景下 default/all 的正文、identity、quality、映射和有效物理引用 MUST 一致

### Requirement: Proved post-test loop return leaves preserve evaluation order

Java恢复 SHALL 支持普通后测循环中已证明独占的直接返回分支，保留每次体首取值、转换与赋值、返回分支及体尾测试的求值顺序；提前返回 MUST NOT 执行后续体尾条件或消耗额外输入。

#### Scenario: Original iterator return loop is executable

- **WHEN** 对完整迭代器原件的debug/no-debug class与完整JAR请求恢复，循环先读取并保存元素，空元素直接返回，否则测试是否继续，退出后返回最后元素，且所有路径获证
- **THEN** 目标方法 SHALL 输出结构化源码且完整生成类可重编；原件两组输入的返回、迭代调用次序、剩余状态、stdout与实际check结果 SHALL 按相同runtime一致，不要求等价循环采用同一种拼写

#### Scenario: Early return and throwing operations keep their boundaries

- **WHEN** 输入首元素为空且后方仍有元素、迭代器为空或缺失，或取值/后测操作实际抛出异常
- **THEN** 恢复源码 SHALL 保持原件的消费次数、短路顺序和异常类型，空值返回后 MUST NOT 调用后测条件，取值失败后 MUST NOT 继续消费或伪造返回值

#### Scenario: Unproved terminal ownership remains refused

- **WHEN** 返回路径有额外入口、跨越当前作用域、未闭合的非正常转移、非返回终结或与普通出口混淆
- **THEN** 本能力 MUST NOT 把该路径伪造为安全的提前返回或break，输出 SHALL 保留既有有界降级与可定位诊断

#### Scenario: Evidence and interrupted proof stay reliable

- **WHEN** 同一输入在default/all证据选择下恢复，或候选证明/组装期间发生预算停止或取消
- **THEN** 证据选择 MUST NOT 改变正文、身份、质量或有效物理来源；停止 SHALL 保留真实原因与用量，MUST NOT 发布半份循环、重复owner或通过退还用量掩盖停止

### Requirement: Proved prefixed named catch retries preserve normal completion

Java恢复 SHALL 支持已证明闭合的普通具名catch重试：每次尝试前有不受该catch保护的效果前缀，handler的一臂更新状态后回到精确尝试入口，另一臂经有限条件汇合正常退出。恢复 SHALL 保留每次效果、异常作用范围、重试及正常完成顺序，每个物理块 SHALL 仅有一个结构位置拥有。

#### Scenario: Complete original with a prefixed retry is recovered

- **WHEN** 完整原件每次先记录尝试，再执行受保护的流操作，首次失败更新标志并重试，后续失败执行条件分支后正常退出，且具名保护区与全部路径均获证
- **THEN** 目标方法 SHALL 形成可重编的结构化完整类；已声明空路径输入的builder、stdout、异常及实际check SHALL 与原件同runtime一致，不得递归重复发布同一个try正文

#### Scenario: Prefix and handler failures are outside the protected attempt

- **WHEN** 独立有限控制实际触发正常完成、一次失败后成功、再次失败后退出，以及前缀或catch内部效果抛出异常
- **THEN** 前缀 SHALL 每次尝试恰好执行一次，状态更新 SHALL 只出现在重试路径，正常退出后效果 SHALL 恰好一次；前缀和handler自身抛出的异常 MUST NOT 被扩大的catch再次接管

#### Scenario: A normal catch diamond remains complete

- **WHEN** 非重试分支包含有可观察效果的两臂条件，随后在正常出口前汇合
- **THEN** 两臂各自的效果、条件求值及汇合后效果 SHALL 保留；未选择臂和重试后的正常尾部 MUST NOT 被执行或复制

#### Scenario: Foreign ownership or exception rows refuse the candidate

- **WHEN** 保护区/handler/捕获类型发生漂移，存在共享handler、额外异常行、外来入口/出口、未解释转移、未闭合分支或未知克隆路径
- **THEN** 本能力 SHALL 拒绝该候选并保留可定位降级，MUST NOT 因跳过重复块或把异常边改写为普通边而声明完整恢复

#### Scenario: Evidence and stop reporting remain atomic

- **WHEN** 同一输入以default/all恢复，或候选证明与组装遭遇预算耗尽、预取消或晚期停止
- **THEN** 正文、质量、身份及物理来源 SHALL 不因证据选择改变；停止 SHALL 保留准确原因与已消耗用量，MUST NOT 留下半份循环、重复owner或在取消后继续试探发布

### Requirement: Missing terminal platform rows close only negative reference branches

引用关系证明在既有支持的 Java release 与完整封闭的 initiating-loader 搜索链下，若缺失的非目标节点具有既有平台契约中的空父节点集合，系统 SHALL 将该分支视为已穷尽；仅在全部分支已穷尽且无 Missing、Ambiguous 或 Unknown 时返回 Incompatible。该规则 MUST NOT 新增正向 widening、覆盖已选择的物理 Header、跨越既有层级深度界或吞掉预算与取消停止。

#### Scenario: A physical override ends at an absent terminal platform node
- **WHEN** 选定的物理 ArrayList Header 只继承缺失的 Object，目标为 List，且平台配置与完整 loader 搜索链符合既有闭合条件
- **THEN** 引用关系 SHALL 为 Incompatible，已选择 Header 的来源摘要保持不变，输出 MUST NOT 合成到 List 的不安全 cast

#### Scenario: Missing nonterminal nodes do not authorize a positive widening
- **WHEN** 同一命名空间中的物理用户类经缺失的非终端平台节点才可能到达目标，或缺失节点就是目标本身
- **THEN** 本终端分支规则 MUST NOT 授权 PlatformContract 或正向 widening；既有准入与拒绝继续适用

#### Scenario: Incomplete or bounded walks remain uncertain
- **WHEN** 其它分支仍缺失、歧义、未知，loader 搜索链不封闭，或终端节点到达既有固定深度边界
- **THEN** 系统 MUST 保留对应的不确定性，不得仅因一个终端分支穷尽就声称 Incompatible；执行预算与取消仍按原停止契约交付

### Requirement: CURRENT — TWR saved-null 声明遵循已证明的消费类型

本要求明确取代历史变更 `recover-saved-return-value-typing` 中“null 保持既有 Object 拼写”的约束；该变更的 proposal/design/spec/tasks 与日期化证据原样保留，只记录当时的实现及机械修补验证，不代表当前验收。系统 SHALL 在 null 保存值沿实际 SSA/local 来源传递、且返回 descriptor 给出已证明的引用消费类型时，使用与该消费兼容的局部声明类型。null 没有可凭空命名的生产者类；`String` 返回位可声明 `java.lang.String local = null`。系统 MUST NOT 为不兼容的非 null `Object` 或 `StringBuilder` 生产者凭空制造 `String` 类型，也 MUST NOT 删除实际 `checkcast`。

#### Scenario: 冻结六族整类无需修补即可执行

- **WHEN** 公共 Engine `class_source` 恢复冻结的 Wtyping 整类，覆盖 String/int/构造/调用/null/Class 保存值
- **THEN** 原样源文本在不含原 Wtyping 的独立 classpath 编译，正常输出依次为 in、42、built、7、null、java.lang.String.class；boom 路径逐方法保留 touch 主异常与且仅与一个 close 抑制异常。原始与恢复类均以 `-Xverify:all` 执行，stderr 为空；历史的返回位机械调整不再允许作为本契约证据。

#### Scenario: 独立关闭失败与结构变形

- **WHEN** 单一源码派生模板以真实 JDK 生产者覆盖上述六族，并独立切换 bodyBoom/closeBoom，进行基线、仅改名、仅改值、仅偏移及组合变形
- **THEN** 公共类源整类原样编译执行，正常、仅关闭失败、仅体失败、双失败的结果、事件顺序和抑制链逐项与显式预期及原类一致；偏移变形在保存计算前插入受支持调用，并以公共字节码检查证明计算 BCI 确实变化。该同源矩阵是结构不变量证据，不冒充独立保留集。

#### Scenario: 非 null 与显式转换边界

- **WHEN** 真实 Java 源码保存 new Object 或 StringBuilder 并返回 Object，或保存显式 String 转换结果
- **THEN** 恢复产物保留真实生产者与转换语义，正常值及异常顺序经独立编译和执行证明；显式转换的生产者还切换为真实 Object，逐项验证 ClassCastException 主异常、关闭事件及有/无 close 抑制异常（仅 JVM 版本相关的 ClassCastException 消息归一化）。无效 verifier mutant 不得作为 JVM 语义对照。更广的不兼容写入拒绝边界由现有 reference-constraint 与 incompatible-write 目标独立验证。

#### Scenario: Array conditional assignment and component field identity have separate proofs

- **WHEN** a two-arm array conditional feeds one physical store, its consumers determine the base-array target, and selected dependency Headers prove both arms assignable to that target
- **THEN** the assignment MAY be presented as a statement with its physical origins; a subsequent element field read lacking component receiver identity proof MUST keep its array, field and return refusal evidence and MUST NOT become a successful field read merely because the assignment type is proved
- **AND** identical root bytes with missing, unrelated or ambiguous hierarchy Headers MUST NOT publish an unsupported base-array conditional assignment; renamed families, shifted instructions and reversed arms MUST retain the same evidence boundary
- **AND** a fully recovered array choose/store/return control without the refused field access MUST compile as whole unedited Engine output and preserve each branch's reference identity and null selection compared with the original bytecode

### Requirement: CURRENT — Sequential local copies retain evaluation and exception order

For same-block category-1 copies whose existing proof closes every consumer, the system SHALL present the producer once and preserve the order of the physical local stores and later consumers. Two consecutive local stores may reuse the first stored local; a non-consecutive addition/store consumer closure may use one saved value at the producer. A local assignment such as `k = 2` MUST NOT be treated as an unproved external effect merely because it occurs inside the original expression.

#### Scenario: A shared protected read preserves old locals on failure

- **WHEN** a same-block array read feeds a consecutive pair of local stores inside a protected region, including a supported observable index call
- **THEN** the read and index call SHALL execute once; the second store SHALL use the first stored value; actual null and out-of-bounds failures SHALL preserve both nonzero preexisting locals. Complete unmodified Engine class source SHALL compile in an isolated classpath and match both the original class and explicit expected results under `-Xverify:all`, including debug/no-debug, renamed, revalued, shifted and combined source-built variants and a read-before-alias-mutation control.

#### Scenario: A proved embedded local store keeps its physical position

- **WHEN** an array-read expression contains an independently proved local assignment before the read
- **THEN** the assignment SHALL remain before that read, so a failing read retains the new assigned local and the old accumulator. An independently proved effectful call feeding that assignment SHALL occur once in its original order; if the call throws, neither dependent local assignment may execute. This permission does not authorize moving an arbitrary call or write across another producer or consumer.

#### Scenario: Additional loop consumers do not grant header ownership

- **WHEN** a supported addition feeds an induction assignment and a later accumulation in the same loop body
- **THEN** the result SHALL be evaluated once, assigned to the induction local before accumulation, and retained in a `while` body. The independent `for`-header proof remains required. Changed steps, shared tail effects and post-loop uses keep their separately tested boundaries; a throwing step keeps its actual supported-or-refused contract rather than receiving a blanket extra-consumer refusal.

#### Scenario: Unproved control flow and physical origins remain explicit

- **WHEN** consumer closure crosses an unproved block/phi, a genuinely nested or unresolved protected region, or an unproved intervening call/write boundary
- **THEN** the existing refusal and physical evidence SHALL remain explicit. Source evidence for each relevant read, store, copy and consumer SHALL name its real physical method and instruction, including refusal origins. These tests do not claim all-instruction source coverage: GOTO opcodes are excluded from their universal mapping assertion. The observed missing try-exit GOTO segments are a separately reported limitation, not a proof that every possible unmapped GOTO is harmless. Same-origin metamorphic variants are not an independent holdout corpus.

### Requirement: CURRENT — Shared initializer recovery and counted-header ownership remain separate proofs

A proved same-block category-1 shared initializer SHALL preserve one evaluation and the physical order of its stores and effects. `Structured` quality alone is not semantic evidence and MUST NOT authorize a `for` projection; the independent CFG/local-use header proof SHALL remain required.

#### Scenario: Shared result precedes a proved header assignment

- **WHEN** a once-evaluated call/subtraction result is copied to a static field and then the unique induction local, whose outside access is only the proved return leaf
- **THEN** recovery SHALL preserve the saved result, field store and local initialization order, including throwing-call and failing-array observations, and MAY place only the proved local assignment in the `for` header. It MUST NOT repeat the call, recompute the producer, reread the mutable field as the saved value, or duplicate the update.

#### Scenario: Shared call and outside uses retain a while loop

- **WHEN** a single call feeds one saved local and the induction calculation, an independent effect follows initialization, and both locals remain observed after the loop
- **THEN** recovery SHALL retain once-only call, both stores and the following effect in physical order and present the loop as `while`; post-loop uses, extra consumers, alias mutation and intervening effects MUST NOT acquire header ownership from shared-value support.

#### Scenario: Unchanged scope refusals remain independently visible

- **WHEN** the frozen computed-controls `find` or `scoped` method still crosses its unproved quoted region
- **THEN** each SHALL independently retain its explanation-only refusal and evidence parity. The complete frozen class is not required to compile while these refusals remain: its actual missing-return compiler failures SHALL be recorded, never repaired or hidden by extracted recovered bodies.

#### Scenario: Whole outputs and original physical methods bound validation claims

- **WHEN** these initializer contracts are validated
- **THEN** the frozen shared-store whole class and renamed, revalued, shifted and combined source-built controls SHALL compile as complete unmodified Engine output in classpaths isolated from their original classes; original and recovered executions under `-Xverify:all` SHALL match explicit expected values, effect counts/order and abrupt results. Physical source maps and default/all evidence parity SHALL remain intact.
- **AND** an additional computed-controls input derivative MAY remove only the unrelated refused original method records, with constant pool, fields, retained method records and class attributes verified unchanged and no retained dependency on the removed members. Its complete unmodified Engine output SHALL be compared with that exact-byte derivative, and results MUST be labeled derived-input evidence, never a full frozen-class JVM pass. Same-origin generated variants are not an independent holdout corpus.

### Requirement: Two-pointer compaction preserves the old destination index

A proved saved category-1 index consumed by an int-array store SHALL retain the pre-increment index, the increment and the subsequent read/write evaluation order. This supersedes only the stale `BS.twoPtr` quoted-fallback expectation in the early-return ladder regression. It does not expand the ladder join proof, exceptional-edge admission, ownership or cleanup scope.

#### Scenario: Frozen two-pointer class is verified without source repair

- **WHEN** the exact frozen `BS` bytes from both historical compiler legs are presented
- **THEN** the two-pointer method SHALL contain statements with Java/Structured quality and no fallback, saving the old destination index before increment and array write without depending on a particular generated temporary name
- **AND** the complete unmodified Engine class source SHALL compile and execute in a classpath isolated from the original class under JVM verification, matching the original main output, compacted result, mutated input, null exception and bsearch hit/miss/insertion behavior. Any unrelated whole-class compilation failure MUST remain an explicit limitation, not be repaired or hidden by method extraction.

#### Scenario: Effects and physical evidence remain in their original order

- **WHEN** complete source-built rename, value, offset and combined variants exercise the same proved index relation with destination/read effects and abrupt completion
- **THEN** original and recovered classes SHALL agree on saved index, updated index observations, destination contents, effect order and exceptions, including failed destination evaluation, failed RHS evaluation and array checks
- **AND** source origins SHALL refer to real instructions and exact physical methods with bounded text spans. Any unmapped structural GOTO instructions MUST be disclosed, never described as full instruction coverage. Same-origin variants are not an independent holdout corpus.

#### Scenario: Early-return ladder boundaries remain unchanged

- **WHEN** the adjacent BS/CB/CB2/LR2 anchors and LB controls are validated
- **THEN** both compiler legs SHALL be exposed independently, all existing ladder snapshots and LB refusal contracts SHALL remain unchanged, and a positive two-pointer result MUST NOT imply new exception, multi-level ladder or ownership admission.

### Requirement: A distinct catch slot can feed a method-visible Object local

When the catch entry owns a separate lexical slot and all actual reaching writes are
assignment-compatible with the proved method-visible `java.lang.Object` declaration,
the system SHALL preserve that local's initialization, handler assignment and joined
return. This requirement supersedes only the historical SHARED refusal in
`recover-loop-body-try-catch/design.md`; its dated evidence remains unchanged.
It MUST NOT allow a same-slot catch header to declare a method-visible local.

#### Scenario: A shared typed handler retains a separate lexical owner

- **WHEN** the two typed exception rows target one clause-local entry and that value is copied to a distinct Object local before the joined return
- **THEN** the public Engine report SHALL keep the Object declaration, both writes, multi-catch header, return and their actual source origins; whole untouched class-source compilation and isolated execution SHALL separately check normal object identity, caught and uncaught exception identity, cause, ordered existing suppressed exceptions, invocation count and effects

#### Scenario: A catch-header value escapes its own lexical slot

- **WHEN** the handler-entry value reaches a read of that same local outside the clause
- **THEN** the whole refusal sentence, region records, quoted block closure and source origins SHALL remain, with no partial executable body; running the original class MUST NOT be reported as recovered equivalence

#### Scenario: Plain finally and resource suppression remain distinct

- **WHEN** independent whole-class cleanup validation replaces a pending return or body failure with a thrown cleanup exception
- **THEN** plain finally SHALL preserve the cleanup exception identity and existing cause/suppressed values without adding the body failure; try-with-resources primary/suppressed behavior SHALL be checked separately, and an assembled-method harness MUST NOT be described as whole-class validation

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

### Requirement: Region 拒绝的物理指令来源

当 Java 8 恢复输出 Region 拒绝引用时，报告 SHALL 按物理方法和指令起点，列出已解码且可证明属于该引用的指令。报告 MUST NOT 为未解码、无归属证明或属于其他引用的字节虚构来源。

#### Scenario: 拒绝覆盖多个块或多个路径

- **WHEN** 异常表跨越候选表达式，或拒绝引用覆盖多个块或多条 `jsr` 路径
- **THEN** 引用 SHALL 按物理位置稳定排序及去重，同时保留所引用块内的已解码指令起点。物化的来源表 SHALL 对应该引用

#### Scenario: 只解码了可信前缀

- **WHEN** 解码提前停止，且恢复能对已解码前缀输出拒绝引用
- **THEN** 引用及物化的来源表 SHALL 仅列出该前缀内可证明属于引用的指令起点

#### Scenario: 来源预算或取消

- **WHEN** 来源采集或发布因预算、取消或输出限制而停止
- **THEN** 报告 MUST NOT 把未完成的来源标为完整。若正文已提交，证据选择 SHALL 只改变可选来源信息，正文和拒绝理由 SHALL 保持一致

### Requirement: 恢复带守卫关闭序列的单资源 try-with-resources

当字节码证明单个资源的初始化、使用、守卫关闭、异常重抛与抑制组成 try-with-resources 时，Java 8 源码恢复 SHALL 呈现为单资源 `try (R r = …)`，保持返回值、关闭顺序与异常抑制。编译器合成的守卫和抑制操作 MUST NOT 作为显式源码语句重复呈现。

#### Scenario: 旧单资源关闭序列

- **WHEN** 输入方法具有已证明的空异常槽、正常路径关闭守卫及重抛进入抑制处理器的异常路径
- **THEN** 方法 SHALL 完整呈现其资源声明和方法体，无需就该关闭序列输出字节码引用

#### Scenario: 单资源完整类恢复

- **WHEN** 类的各成员均可恢复，且其中一个方法具备受支持的单资源关闭序列
- **THEN** 完整类源码 SHALL 能按 Java 8 重编，并保留该方法的可观察行为

#### Scenario: 关闭或抑制的证据不完整

- **WHEN** 关闭守卫目标改变、必需异常行缺失，或中继及异常关闭处理器的类型范围可漏掉异常
- **THEN** 恢复 MUST 保留拒绝，避免输出会改变主异常或抑制行为的 try-with-resources 语句

#### Scenario: 已支持的无守卫关闭序列

- **WHEN** 输入采用已支持的正常路径无条件关闭的形式
- **THEN** 恢复 SHALL 保留先前的已证明资源声明与语句行为

### Requirement: Proved StringConcatFactory sites preserve concatenation behavior

系统 SHALL 将已证明等价的 `StringConcatFactory.makeConcat` 和 `makeConcatWithConstants` 站点呈现为 Java 字符串拼接。文本 SHALL 保留内容、引用身份、操作数和转换的求值顺序以及异常行为。无法证明等价或引导参数不受支持时，系统 SHALL 保留带物理来源的拒绝。

#### Scenario: Recipe literals and arguments retain their positions

- **WHEN** 配方只含字面量和按序对应动态参数的 U+0001，且站点的拼接语义已证明
- **THEN** 源码 SHALL 按配方出现顺序连接字面量与操作数，第一个部分需要转换时 SHALL 在字符串上下文中开始

#### Scenario: A single argument retains string conversion

- **WHEN** 已证明的一元站点读取运行时 `String` 或 `char`，且无配方字面量
- **THEN** 源码 SHALL 保留 `"" +` 转换和操作数来源，`null` 的 `String` 参数仍得到 `"null"`

#### Scenario: Text cannot preserve observable conversion timing or identity

- **WHEN** 文本可能把对象转换移到后续可观察求值之前，或因常量折叠、单参数转换缓存而改变字符串引用身份
- **THEN** 结果 SHALL 保留带物理来源的拒绝

#### Scenario: Unsupported bootstrap arguments or linkage constraints

- **WHEN** 配方含 U+0002，静态引导参数或动态占位符失配，或引导描述符超过 200 个 JVM 参数槽
- **THEN** 结果 SHALL 保留带物理来源的拒绝

### Requirement: A proved short-circuit field chain preserves every decision and its one write

Java 8 恢复结果遇到同极性、至少三次条件判断共用一个布尔值生产者，并将汇合值一次写入静态 `Z` 字段时，若每条路径、值来源、异常边界、字段身份与唯一消费均有证据，SHALL 输出可用 Java 8 模式重编且与原 class 的字段值、右侧调用次数及异常顺序相同的正文。未证明时 MUST 保留全部判断、两个值生产者、字段写入和同块后缀的来源缺口，MUST NOT 把缺少写入的可编译文本标为完整恢复。目标字段是 `Z` 本身不证明任意 JVM 整数等于布尔字面量。

#### Scenario: A three-condition OR chain skips later operands

- **WHEN** Java 8 编译的 `result = extra || left || rhs()` 以三个条件出口共享 true 生产者，`rhs()` 增加可观察调用计数并返回可切换的值
- **THEN** 重编的完整类在 `extra=true`、`extra=false,left=true`、前两项都 false 且 `rhs=true`、前两项都 false 且 `rhs=false` 四条路径上 SHALL 与原 class 的字段值和调用次数逐项一致；前两条路径 MUST 不调用 `rhs()`，字段赋值只出现一次

#### Scenario: A producer or consumer has an unproved extra use

- **WHEN** 同类短路链的共享生产者还有外部入口、Phi 还有第二消费者、某个判断带有无法原位呈现的额外效果，或目标字段身份无法确认
- **THEN** 报告 MUST 拒绝链的结构化字段赋值，同时在引用及 source map 中保留所有参与条件、生产者、`putstatic` 与后缀 BCI，不得把重访消费块称作真实循环而遗漏生产者

#### Scenario: Existing two-condition and exception boundaries survive

- **WHEN** 输入是已证明的两次判断 `&&`/`||` 字段写入，或在 `try` 保护区内带有实际异常边的短路写入
- **THEN** 前两种 SHALL 保持原有短路求值与唯一字段赋值；异常边未证明时 MUST 保持可见的整体拒绝及 catch 来源，不能因链识别扩大而发射没有异常路径证明的赋值

### Requirement: 精确 0/1 条件汇合的布尔返回应呈现为测试表达式

当 Java 8 方法的条件值已证明只有一个布尔返回消费者，测试表达式具有 Boolean 类型，两臂无额外效果且精确产生 0 与 1 时，恢复器 SHALL 按真实分支极性将该返回呈现为测试或其逻辑否定，而不添加整数取余。转换 SHALL 保持测试操作数只求值一次、两臂来源可追及完整类的返回行为。若常量、类型、消费者、控制流或来源任一条件无法证明，恢复器 MUST 保留现有低位适配或诚实引用，不得把任意整数当作源码 Boolean。

#### Scenario: 否定的 instanceof 测试
- **WHEN** 冻结的 `InstanceOfMerge.inverted(Object)` 在 Boolean `instanceof` 测试后，以 true 臂常量 0、false 臂常量 1 汇合并由唯一 `ireturn Z` 消费
- **THEN** 完整 Java 8 类 SHALL 包含等价的 `return !(value(arg0) instanceof java.lang.String);` 形态，不含此返回的 `% 2`，四种输入的布尔结果与 `value` 调用次数 SHALL 与原 class 相同；直接 `instanceof` 返回仍保持原行为

#### Scenario: 正极性的 1/0 测试
- **WHEN** 冻结的 `BooleanMergeControls.positive(Object)` 在 Boolean 测试的 true 臂产生 1、false 臂产生 0，且唯一消费者为 `ireturn Z`
- **THEN** 返回 SHALL 可写为测试表达式本身，源级文本不应增加取余或重复测试操作数的求值

#### Scenario: 非 0/1 整数或未证明的值图
- **WHEN** 任一臂产生 2、3、其它整数或非恒定值，存在其它消费者、外部入口或不完整的 SSA/来源证明
- **THEN** 本规则 MUST NOT 投影为测试或其否定；原有 `ireturn Z` 对整数最低位的行为及拒绝边界 SHALL 保持不变

### Requirement: Explicit primitive conversions preserve values and types

系统 SHALL 恢复已有可接受区域内、操作数证据足够的15种明确JVM基本数值转换，保留每步转换的数值语义、结果类型和后续调用目标。系统 MUST NOT 仅因转换链首尾类型相同而删除中间舍入或窄化。

#### Scenario: Numeric boundaries retain conversion results

- **WHEN** int/long/float/double 与 byte/char/short 间的明确转换接受负数、极值、NaN、无穷、负零及次正规值
- **THEN** 恢复完整类 SHALL 可以原样重编译，整数与浮点位观察结果和原class一致，包括浮点转整数的截断/饱和及窄化

#### Scenario: Floating conversion and arithmetic retain observed bits

- **WHEN** a recovered constant expression includes floating conversion and arithmetic, and Java constant folding would change the observed raw bits of a loaded or computed NaN
- **THEN** the complete class SHALL preserve the original JVM result when recompiled and run

#### Scenario: Round trips retain intermediate rounding

- **WHEN** int经float回到int，long经float/double回到long，或double经float回到double
- **THEN** 恢复结果 SHALL 保持原中间精度，2²⁴与2⁵³附近不可精确表示的整数不能被当作未转换的原值

#### Scenario: Converted arguments keep their original overload

- **WHEN** 转换结果用作重载调用的实参，目标存在byte/short/char/int/long/float/double等多个候选
- **THEN** 恢复文本 SHALL 调用原descriptor指定的目标并保留转换后的值，不能以允许的widening关系删掉必要静态类型

#### Scenario: Operand effects remain in place

- **WHEN** 转换操作数由调用、读取或其它受支持表达式产生，包括跨独立语句保存与任一侧抛错
- **THEN** 系统 SHALL 保留原求值次数、顺序及异常优先级，不重算旧局部或重复执行操作数

#### Scenario: Int-shaped boolean is not silently reinterpreted

- **WHEN** 合法JVM输入的转换读取已证明为boolean的源码值，或操作数类别不能证明与转换相容
- **THEN** 系统 SHALL 明确引用无法恢复的部分并保留必要生产者/消费者来源，不能生成非法boolean数值cast或猜测转换

### Requirement: Primitive conversion recovery remains bounded and traceable

数值转换 SHALL 遵循现有有界恢复及产物契约，不以新表达式绕过深度、预算、取消或证据选择。

#### Scenario: Evidence requests share one body

- **WHEN** 同一转换方法在充足预算下分别请求默认和完整证据
- **THEN** 正文 SHALL 逐字相同，完整来源保留真实转换、操作数、消费者及成员坐标，默认请求不生成来源表

#### Scenario: Deep or interrupted conversion stops preserve artifacts

- **WHEN** 转换嵌套超过深度或工作/IR预算，收到取消，或正文提交后来源预算耗尽
- **THEN** 系统 SHALL 有界停止并保持既有已提交产物，不发生栈溢出、半证明正常表达式、伪造来源或重复发射

### Requirement: A proved mixed short-circuit value may initialize one Boolean local

恢复 Java 8 方法时，若闭合的混合 `&&`/`||` 值只写入一次可命名的局部变量，且其后全部读取均可证明处在声明的词法范围内并用于布尔上下文，系统 SHALL 在该写入位置呈现一次惰性布尔表达式。后续读取 SHALL 使用同一局部名，保持原求值顺序和副作用。类型、局部身份、使用范围或候选完整性无法证明时，系统 MUST 整体引用受影响候选及其续体所拥有的已解码指令。

#### Scenario: A Boolean local feeds later field and return reads

- **WHEN** 一个可证明的混合短路值只写入一个布尔局部变量，随后由布尔字段写入和布尔返回读取
- **THEN** 恢复结果 SHALL 只在该局部写入处呈现短路求值，两处后续读取 SHALL 引用该变量，重编执行保持原来的返回值、字段值与调用顺序

#### Scenario: Local use extends outside the proved declaration range

- **WHEN** 候选局部存在非布尔读取、第二个写入、不可声明的槽身份或声明范围外的读取
- **THEN** 系统 MUST 保留候选及其续体的指令来源，且 SHALL 避免发布部分局部声明或使用未声明的名字

#### Scenario: The graph or the value has an extra consumer

- **WHEN** 待存的条件值另有直接消费者，或候选图含未经证明的额外入口、异常边或独立副作用
- **THEN** 系统 MUST 拒绝该候选的布尔局部恢复并保留其已解码来源

### Requirement: 限定外部实例构造识别两种 null 检查

外部实例的 null 检查由构造字节码证明且其余构造前置条件成立时，系统 SHALL 恢复限定的成员构造语法，保留限定表达式的求值、空值异常及其顺序。系统 SHALL 依据实际调用和构造的关系识别检查，同时接受 `Object.getClass()` 与 `Objects.requireNonNull(Object)` 的有效拼写。

#### Scenario: 参数限定符使用已证明的 null 检查

- **WHEN** 构造序列用 `invokevirtual Object.getClass()` 或 `invokestatic Objects.requireNonNull(Object)` 检查同一外部实例，丢弃返回值，并满足限定的构造顺序
- **THEN** 系统 SHALL 输出 `outer.new Inner(…)`，保留限定表达式求值和对空限定符的异常行为

#### Scenario: 独立用户语句与后续构造

- **WHEN** 构造序列之前有独立的用户 `outer.getClass()` 调用，随后另有已证明的限定构造
- **THEN** 系统 SHALL 保留独立调用及其效果顺序，并恢复后续限定构造

#### Scenario: 调用无法证明为限定符检查

- **WHEN** 调用种类与被调用成员不匹配，调用结果仍被后续读取，或调用与构造之间的必要关系无法证明
- **THEN** 系统 MUST 保留实际调用和来源，且 MUST NOT 通过折叠该调用恢复限定构造

### Requirement: 已证明的分配限定符恢复为成员构造

外部实例由新分配产生，内外构造的身份、用法与效果顺序均可证明时，系统 SHALL 恢复 `new Outer().new Inner(…)`。外部实例的有效 null 检查可作为成员构造的一部分表达，检查必须针对同一实例且只能丢弃其结果。

#### Scenario: 分配限定符可带有 null 检查

- **WHEN** 外部实例直接限定成员构造，且字节码省略检查或在成员构造序列内对该实例执行已证明的 null 检查
- **THEN** 系统 SHALL 恢复有参或无参的限定成员构造，并保持外部构造、实参求值和成员构造的原顺序

#### Scenario: 独立消费使成员构造不再可合并

- **WHEN** 外部实例存在其它真实消费者，检查结果被保留，或异常范围打断了合并所需的效果顺序
- **THEN** 系统 MUST 保留这些消费及其来源，并拒绝把外部实例分配合并为该成员构造的限定表达式

### Requirement: 已证明的结构化 finally 受保护正文

在正常与异常出口的清理等价、完成流和异常表范围均已证明时，若受保护正文含可完整恢复的 Java 分支与抛出，系统 SHALL 将其写入单个 `try/finally`。恢复后的完整类 MUST 保持每条路径的原返回值、原异常对象、清理次数、效果顺序和清理异常覆盖优先级。若正文或边界不能完整证明，系统 MUST 保留整段物理来源并拒绝该结构，不得仅因 catch-all 表项存在而推断 `finally`。

#### Scenario: Branch throws or returns before one cleanup

- **WHEN** 受保护正文的一臂先产生效果并抛出异常，另一臂求值并保存返回值，两个出口都流经已证明的清理
- **THEN** 完整 Java 类 SHALL 在异常路径重抛同一对象，在正常路径返回清理前求出的值；每条路径的清理恰执行一次

#### Scenario: Cleanup call overrides either pending completion

- **WHEN** 仅由清理正文中的调用抛出新异常，且先前待完成的是返回或受保护正文的异常
- **THEN** 完整 Java 类 SHALL 抛出该新异常并保留先前效果，清理调用不得因新异常重入而再执行一次

#### Scenario: Protected tail shares a physical block with cleanup

- **WHEN** 正常臂的值保存、正常清理与实际返回位于同一个物理基本块，而异常表仅保护值保存之前的半开区间
- **THEN** 源码 SHALL 把返回写在该正常臂的有效局部作用域内，清理只由 `finally` 写一次；不得漏掉分支、把清理放进 `try` 正文或在分支外读取不可见局部

#### Scenario: Unproved body and edge remain source bearing

- **WHEN** 正文含外部入口、额外异常处理器或未呈现的指令，清理副本不等价，保护范围包含清理自身，或返回值或原异常身份不唯一
- **THEN** 系统 MUST NOT 输出部分恢复的 `try/finally`；保守结果 SHALL 保留两份清理、分支、返回、重抛与异常表的可追溯来源

#### Scenario: Stopped recovery does not publish a partial finally

- **WHEN** 预算或取消在结构证明或发射完成前停止恢复
- **THEN** 系统 SHALL 返回既有停止状态，MUST NOT 发布部分恢复的 `try/finally`

#### Scenario: Evidence modes and neighboring shapes

- **WHEN** 对已证明正文请求默认或完整证据，或处理既有直线 `finally`、资源、monitor、命名 catch 与显式覆盖型清理反例
- **THEN** 两种证据模式 SHALL 有相同 Java 正文且来源涵盖实际指令；既有正例行为保持，未证明及显式覆盖型反例继续拒绝

### Requirement: Local naming preserves static type qualifier bindings

恢复普通静态方法调用及静态字段读写时，系统 SHALL 保证其类型限定符不因本方法分配的局部、参数或合成名称而绑定到另一变量或成员。修正名称 SHALL 保留原字段/方法目标、求值效果和已有名称证据，不能只以生成文本通过编译作为正确标准。

#### Scenario: A generated parameter would hide a default package owner

- **WHEN** 当前恢复规则产生的参数名与静态字段或外部静态调用的默认包 owner 同名，且参数类型也有可编译的同名成员
- **THEN** 完整恢复类 SHALL 可原样重编译且执行与原 class 相同，静态调用结果及实际被读写字段保持原目标，null 参数不改变这一结果

#### Scenario: A qualified static member is inherited

- **WHEN** 恢复源码以已证明的声明类型限定静态调用、读取或写入，且该类型与常量池 owner 不同
- **THEN** 局部、参数和合成名称 SHALL 保证该限定符仍绑定到已证明的声明类型

#### Scenario: A debug name would hide a package prefix

- **WHEN** 合法 debug 局部名与所需限定类型的包首段冲突，例如 java 与 java.lang.Math
- **THEN** 系统 SHALL 以现有可解释名称机制避免冲突并保留原 debug 名证据，完整恢复源码可以直接编译和执行

#### Scenario: Existing suffixes and synthetic names obey the same constraints

- **WHEN** 初始局部候选及其后缀已被本方法其它必要名称占用，或后续表达式需要分配合成名称
- **THEN** 所有新名称 SHALL 确定性地避开全部相关约束，变量引用与声明一致，不能重新遮住已有静态类型限定符

#### Scenario: Irrelevant class facts do not rename unaffected methods

- **WHEN** 冲突类型仅出现在本方法未使用的类事实中，或某方法没有实际名称冲突
- **THEN** 本项 SHALL 保持该方法已有名称决定，不为全类潜在名字进行无依据的重命名

### Requirement: Qualifier naming preserves bounded provenance

类型限定符所需的命名工作 SHALL 受现有预算与取消约束，且证据选择不改变名称或正文。

#### Scenario: Essential and full evidence use one naming decision

- **WHEN** 同一名称冲突方法在充足预算下分别请求默认和完整来源
- **THEN** 正文 SHALL 逐字相同，完整来源保留实际静态访问的指令、池项和成员身份，原名称证据仍可解释

#### Scenario: Limited naming work stops honestly

- **WHEN** 约束收集或名称碰撞处理耗尽预算或收到取消
- **THEN** 系统 SHALL 有界停止，不发布部分预占造成的错误正常绑定，不伪造未支付来源，也不在证据重放阶段另选名称

### Requirement: 异常 handler 中的重复迭代清理可恢复为唯一 finally

系统 SHALL 在 Java 8 方法中，只有当正常完成和异常完成的迭代清理具有相同的可观察操作、顺序与次数，且异常表、循环入口、原异常重抛和全部物理指令的归属均被证明时，把重复副本呈现为一个可重编的 `try/finally` 循环。仅由异常路径进入的单入口循环 MUST NOT 因方法入口不可达而误判为不可约；证明不足时 MUST 保留完整拒绝及来源，不能静默删去清理循环。

#### Scenario: 正常与原异常路径

- **WHEN** 两份清理循环已证明具有相同的列表来源、迭代顺序和逐项调用，且清理正常完成
- **THEN** 恢复源码 SHALL 用一份 `finally` 循环保留正常与异常路径的逐项调用顺序和最终结果

#### Scenario: 清理循环自身抛错

- **WHEN** 正常或异常路径的迭代器操作或逐项清理调用抛出异常
- **THEN** 恢复源码 SHALL 按原字节码的执行次序与异常覆盖关系传播该异常，不得重入同一份清理、吞掉异常或再次重抛已被覆盖的原异常

#### Scenario: 循环或异常所有权不完整

- **WHEN** 异常路径循环有第二个外部入口、两份循环的列表值/调用目标/操作序列不同、异常范围覆盖了清理自身、重抛值被改写或存在未声明的边/出口
- **THEN** 系统 MUST 拒绝唯一 finally 投影；真正多入口循环仍按不可约边界拒绝，保留对应字节码与异常行来源

#### Scenario: 来源与停止

- **WHEN** 证明成功、预算耗尽或请求取消
- **THEN** 成功产物中两份物理清理及目标方法的全部 BCI SHALL 可追溯；停止或证明失败时 MUST 原子保留安全拒绝，不得发布半个循环或半个 finally

### Requirement: A method with unresolved overlapping control flow is visibly refused

Java 8 源恢复若无法为同一可达字节码块在其执行上下文中确定唯一的源码归属，MUST 拒绝整段方法正文的 Java 呈现。解释 MUST 报告重叠归属，正文引用与源映射 MUST 保留所有可达指令的来源。已解码但未被控制流纳入的指令也 MUST 可查。独立的子程序调用上下文不因使用相同字节码地址而构成重叠。

#### Scenario: An unresolved overlap leaves the complete body quoted

- **WHEN** 两处拟呈现的结构重复认领同一个执行上下文中的可达字节码块，且无法证明其唯一归属
- **THEN** 恢复 SHALL 报告重叠并引用全部可达指令，保留独立未覆盖指令，不发布依赖该归属的 Java 语句

#### Scenario: Closed control flow is presented normally

- **WHEN** 分支汇合、展开子程序或转接路径的每个可达块在其执行上下文中的归属均可证明
- **THEN** 恢复 SHALL 按原有呈现规则处理该方法

#### Scenario: Ownership verification is interrupted

- **WHEN** 证明归属或采集来源时预算用尽，或调用方取消
- **THEN** 恢复 SHALL 报告停止，且不得发布部分正文或将部分来源标为完整

### Requirement: A closed mixed-polarity Boolean decision graph preserves its field value

Java 8 方法将闭合的混合 `&&`/`||` 条件值写入一个静态布尔字段时，若可证明局部条件图、值和唯一消费，恢复结果 SHALL 呈现一次字段赋值，保持字段值以及 RHS 的惰性求值顺序和次数。候选无法证明时 MUST 明确保留受影响指令的字节码来源，并拒绝呈现该赋值。

#### Scenario: AND followed by OR

- **WHEN** `(a && b()) || c()` 的闭合条件值写入静态布尔字段
- **THEN** 赋值 SHALL 保持原字段值，`a=false` 时跳过 `b()`，`a=true` 且 `b()` 为真时跳过 `c()`

#### Scenario: OR followed by AND

- **WHEN** `(a || b()) && c()` 的闭合条件值写入静态布尔字段
- **THEN** 赋值 SHALL 保持原字段值，`a=true` 时跳过 `b()`，`a=false` 且 `b()` 为假时跳过 `c()`

#### Scenario: An unproved entry, effect, or use breaks graph closure

- **WHEN** 候选含未证明的外部入口、异常边、独立效果或额外值消费
- **THEN** 报告 MUST 拒绝呈现该字段赋值，并保留受影响的条件、值、消费和同块后缀来源

### Requirement: A proved pure transfer inside a closed Boolean decision graph preserves its value

Java 8 闭合布尔条件图内的无效果前向转接可证明时，恢复 SHALL 呈现唯一的静态布尔字段赋值，保持字段值、求值顺序和 RHS 调用次数，并保留转接的指令来源。未证明的转接 MUST 显式引用其字节码来源且拒绝呈现字段赋值。

#### Scenario: Ternary arm transfers to a shared true producer

- **WHEN** 三元分支经已证明的纯前向转接进入共享真值生产者，合流值只用于写入同一静态布尔字段
- **THEN** 恢复源码 SHALL 保持赋值与短路行为，source map SHALL 包含参与的转接指令

#### Scenario: An unproved transfer breaks graph closure

- **WHEN** 转接含额外前驱、独立效果、异常边、回边，或条件值消费无法证明
- **THEN** 恢复 MUST 拒绝呈现该字段赋值，并保留受影响的已解码指令来源；恢复停止时 MUST 显式报告不完整

### Requirement: A short-circuit value consumed by one static field write keeps its effect

Java 8 恢复结果遇到短路条件经控制流汇合后供给一次 `putstatic` 时，MUST 保留原条件的短路求值、异常顺序、目标字段身份和恰好一次写入。若这些事实已证明，正文 SHALL 把该条件值写入原字段，且重编执行的字段值与原 class 相同。若无法证明等价 Java 表达式，MUST 保留该 `putstatic` 及必要值生产者的来源缺口，MUST NOT 把只有部分分支而没有字段写入的可编译正文标为完整恢复。此要求不凭目标字段的 `Z` 描述符把任意 JVM 整数归一为布尔值。

#### Scenario: A constructor writes a short-circuit result after virtual dispatch

- **WHEN** `Base()` 虚调用子类方法后，把 `inBaseConstructor && "captured-value".equals(observed)` 的结果通过汇合栈值写入静态布尔字段
- **THEN** 已证明的 Java 8 正文执行 SHALL 与原 class 一样输出 `visibleDuringSuper=true`；条件右侧只在左侧为真时执行，字段写入恰好一次

#### Scenario: An unproved join retains the write as a visible gap

- **WHEN** 两次短路测试的布尔值汇入以 `putstatic Z` 开始的直线消费块，外层条件的另一臂直接推入额外布尔值并到达同一消费块，或原两值候选的条件臂带有无法原位呈现的效果
- **THEN** 恢复 MUST 在同一可见缺口保留参与分支、值生产者、目标字段写入与其同块后缀的指令来源，报告 MUST NOT 把缺写入的正文标为完整结构化 Java

#### Scenario: A near-miss diamond is not split into incomplete nested ifs

- **WHEN** 两层条件经两个值生产者汇入静态字段写入，但值不是可证明的布尔值，或合流值还有另一个消费者
- **THEN** 恢复 MUST 在可见缺口保留分支、生产者、字段写入和同块后缀，并报告该局部不完整

#### Scenario: A protected short-circuit candidate has a throwing right operand

- **WHEN** `javac --release 8` 的 `result = left && mayThrow()` 位于带真实 `RuntimeException` 处理边的 `try` 内，且两次测试、两个生产者汇入一个 `putstatic`
- **THEN** 在无法证实正常路径与异常路径的等价语义时，恢复 MUST 一次引用局部的测试、生产者、字段写入和同块后缀，source map MUST 保留所引用指令及 `catch` 的来源。报告 MUST 将该局部标为不完整

#### Scenario: An integer phi is not inferred as a boolean literal

- **WHEN** 目标字段为 `Z`，但汇合两臂供给非规范的整数值而非可证明的布尔表达式
- **THEN** 恢复 MUST 保留原 JVM 字段存储语义或拒绝表达式，MUST NOT 仅凭 `Z` 把两臂改写成 `true`/`false`

### Requirement: A proved shared-true short-circuit value writes its static field exactly once

Java 8 源恢复遇到两次条件分支共用 true 值生产者、false 值另由一条分支产生，并在汇合后写入静态 `Z` 字段时，若所有路径、值来源、字段身份和唯一消费均可证明，SHALL 生成可重编且与原 class 字段值、短路求值次数及异常顺序相同的 Java 正文。右侧条件 MUST 只在左侧没有直接产生 true 时求值，`putstatic` MUST 恰好表现一次。证明不充分时 MUST 引用分支、生产者、字段写入及同块后续指令，MUST NOT 把缺写入的可编译文本标为完整等价恢复。

#### Scenario: A true left operand skips the right call

- **WHEN** Java 8 编译的 `result = left || rhs()` 以共享 true 生产者汇合，`rhs()` 递增可观察计数
- **THEN** 恢复源码 SHALL 保持原字段值，对每次执行只写一次字段，且只在 `left=false` 时调用一次 `rhs()`

#### Scenario: An unproved shared-true value remains a complete gap

- **WHEN** 两次测试共用 true 生产者，外层条件的另一臂直接推入额外布尔值并到达同一 `putstatic Z` 直线消费块，或原两值候选存在非唯一汇合值、第二消费者、无法原位呈现的效果或未证明的异常边
- **THEN** 恢复 MUST 在同一可见缺口保留参与分支、值生产者、原字段写入及同块后缀的指令来源。报告 MUST NOT 将该局部标为完整结构化 Java，异常处理器的来源仍须保留

#### Scenario: A static boolean field does not erase raw integer evidence

- **WHEN** 汇合两臂供给 JVM 可接受但不是精确 1/0 的整数，而目标字段描述符是 `Z`
- **THEN** 恢复 MUST 保留整数最低位存储语义或保守拒绝该折叠，MUST NOT 因字段类型把任意整数生产者改写成布尔字面量

### Requirement: A proved short-circuit Boolean graph may supply one static call argument

当 Java 8 方法的闭合无环短路测试图将两个精确 `1/0` 生产者汇入唯一栈 Phi，且真实 `invokestatic` 的 Methodref 描述符为 `(Z)V` 并且唯一读取该 Phi 作为唯一参数时，恢复结果 SHALL 发射 Java 8 可重编的惰性布尔表达式与恰好一次目标调用；每条路径的字段值、短路 RHS 次数及目标调用次数和顺序 SHALL 与原 class 一致。任一图入口、异常边、Phi use、参数绑定、目标或预算无法证明时 MUST 原子拒绝并保留全部已解码来源。

#### Scenario: Mixed expression passed to one Boolean sink

- **WHEN** 输入是 Java 8 编译的 `sink((a && b()) || c())`，且合并后的布尔值只由一次 `invokestatic sink:(Z)V` 消费
- **THEN** 完整恢复类在八组 `a/bValue/cValue` 下 SHALL 与原 class 有相同 `result`、`bCalls`、`cCalls` 和 `sinkCalls`，且每条路径 `sinkCalls=1`

#### Scenario: A call's signature or parameter binding is not proved

- **WHEN** 调用有接收者、更多或非 `Z` 参数、真实 Methodref 不明、Phi 有第二 use、测试/producer 有外部或异常边，或请求在证明/发射预算处停止
- **THEN** 恢复 MUST 不输出猜测的调用或部分短路表达式，拒绝结果 SHALL 保留测试、producer、消费和后缀的真实来源；已有字段/直接返回正例不受影响

### Requirement: Proven class type variables are presented with their method uses

当类自身的 `Signature` 给出可由物理父类与接口验证、且可写成 Java 8 的类型变量声明时，完整类源码 SHALL 在类头发布该变量及其已证边界；同类方法 `Signature` 中引用该变量的位置 SHALL 使用同一类型变量，而非独立回退为擦除类型。完整类重编后 MUST 保留类与已发布方法可观察的泛型反射签名、泛型调用方的编译结果和原 class 的执行行为。

#### Scenario: Direct identity through a class variable

- **WHEN** 合法 Java 8 类声明 `<U>`，方法的物理 descriptor 为 `(Object)Object`，类和方法 `Signature` 分别声明及引用 `U`，且正文直接返回输入参数
- **THEN** 类源码 SHALL 写出 `<U>` 与 `U identity(U)`；完整类、相同的泛型调用方均 SHALL 通过 `javac --release 8`，`java -Xverify:all` 的值和泛型反射 SHALL 与原 class 相同

#### Scenario: Bounded class variable and no-body member

- **WHEN** 类变量有可证明的 class/interface 边界，且一个无正文成员的方法 `Signature` 引用该变量，物理父类、无泛型实参的接口及方法 descriptor 与各自擦除一致
- **THEN** 类头与成员头 SHALL 在相同作用域中写出边界和变量；同一成员的物理身份与 `Signature` 来源 SHALL 保留，重编后的泛型反射 SHALL 与原 class 一致

### Requirement: Unproved class variable scope does not leak into source

类 `Signature` 的变量、父类或接口与物理 class 不符，或方法变量引用无法绑定到已发布的类作用域时，系统 MUST NOT 为了生成可编译文本而发明变量声明；相关类头或方法头 SHALL 保留物理 descriptor 可证明的形状与可查拒绝。请求在预算耗尽或取消时 MUST NOT 发布一半泛型类头或孤立的方法类型变量，essential/all 成功请求的 Java 正文 SHALL 相同。

#### Scenario: Conflicting class signature and orphaned method variable

- **WHEN** 类 `Signature` 的父类/接口擦除与物理 class 不一致，或类头无法发布而方法 `Signature` 仍引用该类变量
- **THEN** 类级泛型候选 SHALL 被拒绝，方法 MUST NOT 单独写出未声明的类型变量；报告 SHALL 指出拒绝来源，不能把原类不存在的变量补进头部

#### Scenario: Parameterized parent requires inherited-member proof

- **WHEN** 类 `Signature` 在父类或接口位置使用类变量作为泛型实参，而当前投影没有证明整组继承成员的 Java 声明兼容性
- **THEN** 类级泛型候选 SHALL 局部拒绝，成员不得单独写出该类变量；物理父类、接口和成员 descriptor 的来源仍 SHALL 可查

#### Scenario: Stop and evidence selection

- **WHEN** 类型变量证明中预算耗尽或请求取消，或者对同一个已证 class 分别请求 essential/all 证据
- **THEN** 停止请求 SHALL 遵守现有停止契约，成功请求的类/方法 Java 正文 SHALL 一致，物理属性和来源仍可查

### Requirement: 已证明的混合短路值可以赋给一个实例布尔字段

闭合的混合布尔决策图只有一个值消费者且准确绑定到普通实例布尔字段写入时，恢复 MAY 将其呈现为一次字段赋值。呈现 SHALL 保持原接收者的单次求值、短路条件的路径和效果、字段身份及异常顺序。任何未决的控制归属、值使用或接收者绑定 MUST 保留完整候选的字节码引用与真实拒绝原因。

#### Scenario: The receiver and right-hand side retain their evaluation order

- **WHEN** 字段赋值的接收者和短路右值均可能产生可见效果，且原接收者可能为空
- **THEN** 接收者 SHALL 先求值一次，右值 SHALL 按原分支求值；接收者为空时，字段写入抛错前 SHALL 保留原右值效果

#### Scenario: An unresolved overlap remains a physical gap

- **WHEN** 同一可达块在同一执行上下文中的归属存在未解决的重叠
- **THEN** 恢复 MUST 拒绝呈现该候选的赋值，并在引用和来源映射中保留参与指令

#### Scenario: An extra use or a different update refuses projection

- **WHEN** 短路值另有消费者，接收者无法按原字段身份仅求值一次，或指令序列执行复合更新
- **THEN** 恢复 MUST 保留原候选的效果及拒绝原因，MUST NOT 单独投影右值或重复接收者求值

### Requirement: 内联条件值作拼接链操作数

Java 8 恢复结果 SHALL 在同一字符串拼接表达式中呈现已证明唯一供给该链布尔操作数的引用等值或不等值比较。链必须从构建到产生字符串保持同一接收者，比较的两臂仅产生布尔值并汇合，且拼接与周围求值的顺序、次数和异常行为均可保留。系统 MUST 为无法证明等价的部分保留可定位的拒绝。

#### Scenario: 拼接中间内联引用比较

- **WHEN** Java 8 拼接链在两个无额外效果的分支臂产生引用比较结果，同一条链在汇合位置将该结果作为布尔操作数消费，且完整表达式的求值行为已证明
- **THEN** 源码 SHALL 在对应操作数位置呈现比较，保持两侧操作数各求值一次，并保留该结果与前后拼接片段的顺序和转换语义

#### Scenario: 分支或异常边界无法证明

- **WHEN** 分支内含独立调用或赋值、多个嵌套比较无法作为一个条件证明，或链跨未经证明的异常边界
- **THEN** 系统 MUST 保留不能呈现的跨块拼接及其物理来源，并说明链无法证明为一个表达式

### Requirement: 条件物化 RHS 的字段复合呈现

Java 8 恢复结果 SHALL 呈现右操作数为闭合布尔比较的已证实例字段读改写，包括位于循环体内的形态。源码 MUST 保留同一接收者与字段、读取和比较的原有求值顺序、位运算及恰好一次写入。系统 MUST 为缺乏等价证明的部分保留物理来源和可定位的拒绝。

#### Scenario: 循环内的字段读改写

- **WHEN** 实例字段的读值与两条无独立效果分支汇合得到的布尔值参与同一运算，结果唯一写回同一接收者上的同一字段，且整条求值路径已证明
- **THEN** 源码 SHALL 在该写入处呈现条件右操作数，并保持循环内的原字段读取、比较和写入行为

#### Scenario: 条件右操作数无法证明

- **WHEN** 条件臂有独立效果、含不能证明的嵌套分支，或跨未经证明的异常边界
- **THEN** 系统 MUST 保留受影响的字段读改写的来源和拒绝，且不得将遗漏该写入的正文标为完整

### Requirement: 对象构造结果丢弃时的语句呈现

当一次已证对象构造的结果被立即丢弃，且各实参为常量、直接读取局部值或已证构造值时，Java 8 恢复 SHALL 把构造呈现为独立的 `new X(args);` 表达式语句，保持实参求值、构造器副作用及异常与周围语句的顺序。效果归属或求值顺序无法证明时，系统 MUST 保留相应的物理来源及可定位的拒绝。

#### Scenario: 丢弃已构造实例

- **WHEN** 一次已证构造的结果被立即丢弃，实参符合上述条件，且构造前后存在可观察的操作
- **THEN** 恢复源码 SHALL 在对应位置呈现一次构造，其可观察效果发生在原有顺序中

#### Scenario: 构造跨度夹有独立调用

- **WHEN** 分配至构造完成的跨度内出现一项无法归属于构造器实参的独立调用，且不能证明可等价呈现
- **THEN** 系统 MUST 保留受影响指令的物理来源与拒绝，且不得把省略该调用的正文标为完整

### Requirement: 异型引用值的终止分支返回

当一个源码返回类型明确为 `Object` 的 Java 8 方法有两条终止分支，且各臂表达式生成不同引用类型并共同供给唯一的物理返回时，系统 SHALL 在每臂呈现各自的返回，前提是两值及其求值路径均已证明且缺少可证明的条件表达式类型。测试和选中臂 MUST 各求值一次，保持原值、效果、异常和物理来源。

#### Scenario: 引用值汇入同一终止返回

- **WHEN** 两个不同引用类型的表达式分别在已证分支中执行且汇入唯一的终止 `areturn`
- **THEN** 源码 SHALL 在各分支独立返回对应值，保持分支测试和返回值的求值顺序

#### Scenario: 汇合值另有消费者或返回目标未证明

- **WHEN** 汇合值被用于调用实参或其它表达式位置，或者源码返回类型与所需转换无法证明
- **THEN** 系统 MUST 保留不能证明的部分及其物理来源，不得用终止分支返回省略后续求值

### Requirement: 两层前向语句绕过的嵌套呈现

当方法正文包含两层已证明的条件前向绕过，且两处各向自己的汇合跳过语句、无需跨汇合传递操作数栈值时，Java 源码呈现 SHALL 用普通嵌套 `if` 保留条件求值、跳过范围和共享后继的执行顺序。

#### Scenario: 内外两层各自绕过剩余语句

- **WHEN** 内层条件可绕过内层尾部，外层条件可绕过整个内层与外层尾部，两个前向汇合均可证明
- **THEN** 每条路径只执行其经过的语句，整个分支的共享后继只执行一次

#### Scenario: 栈值或控制边界无法表达为语句绕过

- **WHEN** 候选的汇合携带尚未证明的栈值或绕过路径的归属不足
- **THEN** 呈现 SHALL 保留相应的低级证据及拒绝说明

### Requirement: void 正文循环的 finally 保持资源清理与异常完成

对于正常可达的三处循环、双行 catch-all 及等价的正常和异常资源清理，系统 SHALL 将已完整证明的 void 正文恢复为可重编的 `try/finally`。每条受保护路径清理同一资源一次，清理失败覆盖待传播的异常，清理成功后重抛原异常对象。输出 MUST 保持迭代、写入和清理的先后顺序，并可追溯到物理字节码。

#### Scenario: 空输入和多层循环正常完成

- **WHEN** 受保护正文的三处循环处理空集合或包含多个元素和子元素的集合
- **THEN** 恢复源码 SHALL 保留原字节码的遍历和写入顺序，正常完成时关闭同一资源一次

#### Scenario: 正文写入与清理失败

- **WHEN** 受保护的写入或清理抛错，包括两者都抛错
- **THEN** 恢复源码 SHALL 清理一次。若清理成功，传播原异常对象。若清理抛错，传播该清理异常

#### Scenario: 未证清理或恢复停止

- **WHEN** 循环和清理行为无法完整恢复，或恢复因预算或取消停止
- **THEN** 系统 MUST NOT 发布部分 `try/finally`。保守结果 SHALL 保留未恢复字节码和异常表的来源，停止 SHALL 返回相应的停止状态

### Requirement: 循环正文的双返回 finally 保持完成值与异常身份

对于三行 catch-all、两段受保护正文及已证明等价的三个清理出口，系统 SHALL 将含提前返回和 do-while 后返回的正文恢复为可重编的 `try/finally`。输出 MUST 保持返回值在清理前求值、循环内操作顺序、每条受保护路径的一次清理、异常身份及清理失败的覆盖优先级，并可追溯到物理字节码。

#### Scenario: 保护范围前与范围内的返回

- **WHEN** 方法在进入受保护范围前返回，或者进入范围后通过提前返回结束
- **THEN** 恢复源码 SHALL 分别执行零次及一次清理，保留两条路径各自求出的返回值

#### Scenario: 正文循环与结果返回

- **WHEN** 正常可达的受保护循环执行一次或多次，随后返回循环结果
- **THEN** 恢复源码 SHALL 保持循环内操作的顺序，保存结果后执行一次清理，再返回同一结果

#### Scenario: 正文或清理抛错

- **WHEN** 受保护正文抛错，或清理在正常或异常完成期间抛错
- **THEN** 恢复源码 SHALL 执行一次清理。清理成功时继续传播原异常对象，清理抛错时传播该异常并覆盖待返回值或先前异常

#### Scenario: 未证清理或恢复停止

- **WHEN** 循环、返回值和清理行为无法完整恢复，或恢复因预算或取消停止
- **THEN** 系统 MUST NOT 发布部分 `try/finally`。保守结果 SHALL 保留未恢复字节码和异常表的来源，停止 SHALL 返回相应的停止状态

### Requirement: A proved prefix survives a local gap

能够独立呈现且具备唯一归属的前缀 SHALL 保留为语句。局部拒绝 MUST 引用自身及尚未认领的可达指令，不重复已呈现的指令。存在已证明的独立延续时 SHALL 继续呈现；无已证明延续时 SHALL 保留可定位的其余缺口。不能确定指令覆盖或全方法归属时 MUST 保留相应的整体拒绝。

#### Scenario: An independent effect precedes an unsupported loop

- **WHEN** 方法先执行可独立证明的调用，再进入无法证明的循环，且该调用与被引用的值、控制流和作用域没有冲突
- **THEN** 恢复 SHALL 呈现调用一次，保留循环和未证明后继的字节码引用，并报告同时含语句和缺口的结果

#### Scenario: An unsupported arm is not an empty arm

- **WHEN** 一个臂无法呈现，且不能证明它没有可观察行为
- **THEN** 恢复 MUST 保留可定位的引用，不得以空结构代表该臂

### Requirement: A proved one-armed branch keeps its continuation

已证明的单臂语句分支 SHALL 用 `if` 呈现。只前向的共同延续 SHALL 在分支之后呈现一次，保留各臂及其异常保护。该语句形状 MUST 保留分支结构，不将汇合误判为循环重入或将分支收成短路值表达式。无法证明臂的完成方式时 SHALL 保留缺口。

#### Scenario: One successor is the immediate post-dominator

- **WHEN** 一个分支后继就是其立即后支配点，另一臂可呈现且条件可按正确极性使用
- **THEN** 恢复 SHALL 以单臂 `if` 呈现该语句，并在 `if` 后继续呈现后支配点

#### Scenario: Both arms reach a unique forward tail

- **WHEN** 两个受该语句分支支配的前向路径到达同一个独立归属的延续，且另一路径可能提前退出
- **THEN** 恢复 SHALL 在分支之后呈现这个延续一次，并保持提前退出与各路径的效果

#### Scenario: Both independent arms terminate the method

- **WHEN** 两臂的语句均已证明且它们的全部路径分别返回或抛出，无后续汇合
- **THEN** 恢复 SHALL 保留两臂的 `if` 与 `else` 及各自的终止语句，不得发明后续汇合

### Requirement: A branch that exits a loop is represented before the loop is published

循环体到已证明循环出口的边 MUST 由循环条件、对应 `break` 或可定位的拒绝表示。呈现 SHALL 保留实际退出目标和经过的效果。无法证明等价结构时 MUST 保留缺口，不能交付会遗漏退出的完整循环。

#### Scenario: A switch arm exits the surrounding loop

- **WHEN** 已证明的 `switch` 臂直接离开包围的循环，而其它正常完成路径到达循环内不同的 `switch` 汇合点
- **THEN** 离开循环的路径 SHALL 使用指向该循环的标签，正常完成路径 SHALL 在局部汇合处续接；终止路径 MUST NOT 追加不可达的 `break`

### Requirement: A homogeneous loop test chain keeps its execution order

已证明的头测或闩锁测试链若具有同一短路逻辑、唯一有效的求值顺序及确定的继续和退出目标，恢复 SHALL 用对应的 `&&` 或 `||` 保留条件。体内效果、测试效果、退出及再次进入的顺序 MUST 保持。归属、极性或入口未决时 SHALL 保留已证明的独立退出或引用。

#### Scenario: A body prefix precedes a post-test condition in the same block

- **WHEN** `do-while` 的第一测试和体末语句同处一个块，且体末效果与测试值有已证明的边界
- **THEN** 体末效果 SHALL 写在体内并于条件前执行一次；复合测试 SHALL 保留原求值顺序和回边目的地

#### Scenario: Tests have separate paths back to the body

- **WHEN** `do-while` 的多个有序测试各自可按短路规则回到体入口，且最后的失败边才到循环出口
- **THEN** 恢复 SHALL 用保持至少一次体执行的后测 `||` 条件呈现

### Requirement: A counted loop preserves its initialization and latch update

当无额外效果的归纳局部初值、头测、同一局部的一次更新及各路径的作用域均获证明时，恢复 SHALL 写成 `for`。更新可以是局部自增或无额外效果的加法写回。共享的初值求值只发生一次。若移动会改变入边、退出后使用或 `continue` 的更新行为，MUST 保留已可呈现的循环原形。

#### Scenario: A continue reaches a proved update rather than earlier body effects

- **WHEN** 内层 `continue` 到达外层循环的已证明更新位置，且跳过之前的体尾语句
- **THEN** 呈现 SHALL 在该路径执行外层更新一次，跳过原来未执行的体尾语句

#### Scenario: An update is shared with additional work

- **WHEN** 闩锁更新还有其它使用、附带可观察效果，或影响退出后的局部作用域
- **THEN** 恢复 MUST NOT 单独将该更新搬入 `for` 头部

### Requirement: An ordinary array access is an index expression

已证明的普通数组读写、`length` 和受支持的数组创建 SHALL 保留实际数组、下标、元素类型、维度及求值顺序。`baload` 只有在数组类型已证明为 `boolean[]` 时才提供布尔证据。已证明属于枚举分派的读取保留其分派关系。若一个仍被读取的局部定义只能引用，读取 MUST 保留低级证据，不能省略或使用未声明的名字。

#### Scenario: A proven array read is part of the loop test

- **WHEN** 已证明的头测或闩锁条件读取数组元素或长度，且条件前的体效果可独立归属
- **THEN** 数组读取 SHALL 在条件的原求值位置，每次经过该测试时按原次数执行；后测 SHALL 保留体至少执行一次的 `do-while` 顺序

### Requirement: Ordinary named handlers retain their declared clauses

已证明的普通具名处理器 SHALL 按异常表保护范围、类型与顺序呈现。保护范围相同且共用入口的不同类型在合法时 SHALL 使用一个多重 `catch`。闭合的嵌套范围 SHALL 各自保留其内部处理器、尾部和延续。无法证明的保护路径 MUST 保留可定位的缺口；已被资源、监视器或 `finally` 证明认领的合成处理器随所属结构呈现。

#### Scenario: A proved ordinary handler protects a call

- **WHEN** 调用在已证明的普通具名 `try` 内，且它的全部异常边都由这个组合处理
- **THEN** 恢复 SHALL 在原保护范围内呈现该调用，保留其处理器类型及范围，不能沿异常边把 handler 当成正常后继

#### Scenario: The body alone has no throwing instruction

- **WHEN** 普通具名处理器由物理异常表声明，其范围没有可抛指令
- **THEN** 恢复 SHALL 按已证明的结构呈现该子句，或说明缺口。只有另一项清理或等价消除证明完整解释该行时，才 MAY 省略其显式源码表示

#### Scenario: An independently complete field write precedes the protected range

- **WHEN** 一次可呈现的字段赋值及其全部操作数在具名 `try` 的保护范围之前完成
- **THEN** 赋值 SHALL 在 `try` 前呈现一次，原具名处理器与其保护体 SHALL 保持

#### Scenario: A saved value precedes the protected range

- **WHEN** 值的求值和绑定在具名 `try` 的保护范围之前完成，其所在块同时包含该保护范围的入口
- **THEN** 恢复 SHALL 在 `try` 前保留一次求值和其可定位来源，保持该绑定的词法作用域。该求值抛出的异常 SHALL 按原异常表传播。未证的前缀操作 SHALL 在原保护边界外保留可定位的缺口

### Requirement: A split named handler can surround one proved resource statement

单个具名 `catch` 的分段记录同类型、同处理器、位于合成清理之后，且覆盖初始化至清理重抛的全部相关抛点时，已证明的直线子句 SHALL 属于同一条 `try`-with-resources。该子集包含直线语句、直接返回或丢弃调用结果；关闭、异常抑制和用户处理器的次序 SHALL 保持。

#### Scenario: A nonthrowing return transfer separates the protected ranges

- **WHEN** 已证明的用户 `catch` 在正常关闭前后分段，未被保护的间隔由不会改变处理器选择的返回传递组成
- **THEN** 恢复 SHALL 在资源体内保留原返回值，在资源体外保留该子句，并保持初始化、正文与关闭抛错的捕获范围

#### Scenario: The split rows do not form a closed surrounding handler

- **WHEN** 分段形状有多个子句、多重 `catch`、附加 `finally` 或分支子句体，或者合成清理、处理器顺序和分段覆盖不能闭合
- **THEN** 本形状的恢复 MUST 保留整个候选的引用，不能仅发布用户 `catch` 或资源清理

### Requirement: An existing local can be the resource

受支持的普通局部复制若证明保存在资源槽中的同一值按原空值与关闭次序释放，恢复 SHALL 用该值作为 `try`-with-resources 头的初始化值。作用域、槽位写入或关闭顺序未决时 MUST 保留缺口。

#### Scenario: A copied resource closes before the next return

- **WHEN** 资源值来自已存在的局部，正常路径的空值检查与关闭拥有同一后继，并在随后返回
- **THEN** 已证明的资源语句 SHALL 只捕获一次原局部值，保留在关闭完成后执行的返回；合成清理 SHALL 不被呈现为用户子句

### Requirement: A Java 7 or 8 switch can return from proved arms

Java 7 或 8 目标下，若 `switch` 的各臂给唯一汇合 `return` 恰好一个已证明的值且没有其它汇合效果，恢复 SHALL 将相应返回写入各臂。各臂已有的赋值和求值顺序 MUST 保留。不能证明时 SHALL 保留缺口。

#### Scenario: An arm stores its result before returning

- **WHEN** 一个已证明的 `switch` 臂先将值存入局部，再把该值交给只含返回的汇合
- **THEN** 呈现 SHALL 保留存储并从该臂返回相应值，汇合处不另写一次返回

### Requirement: A switch retains case entry ownership and selector type

已证明的 case 穿透 SHALL 保留其目的地，目的臂的语句 SHALL 只呈现一次。不能归属的真实重叠 MUST 引用。已证明的 `char` 选择器的可表示键 SHALL 使用相应字符字面量，`int` 选择器的键 SHALL 维持整数值。

#### Scenario: One case falls through to the next case

- **WHEN** 一个臂的唯一正常延续为另一个物理 case 入口，且其归属和顺序均已证明
- **THEN** 第一个臂 SHALL 通过穿透保持该延续，第二个臂的语句只出现一次

### Requirement: A local post-update preserves the original value

已证明的局部后置更新 SHALL 保留每次原值读取和更新的时序。消费点读取更新前的值时，恢复 MUST 交付旧值和更新效果，或保留可定位的低级事实。在精确的单加一或减一且求值可闭合时 MAY 使用后缀表达式。

#### Scenario: A return reads the value saved before the local update

- **WHEN** 局部读取所得值跨过对同一局部的更新后被返回
- **THEN** 恢复 SHALL 返回该次读取所得的值，且保留更新一次；不能完整呈现时 MUST 保留对应指令的引用

### Requirement: A field write of a constructed value is one assignment

当完整构造表达式的唯一值消费者是已证明的普通字段写入，方法恢复 SHALL 将构造后的值写入该字段，并保留目标接收者或属主、求值顺序与异常。单方法恢复 MUST 保持静态初始化的原有效果及来源；类级枚举等投影另须完整证明。

#### Scenario: The constructed instance is the value assigned

- **WHEN** 可呈现的构造链产生一个值，且普通静态或实例字段写入是其唯一消费者
- **THEN** 恢复 SHALL 在对应字段赋值中呈现该构造一次

### Requirement: A static call keeps its physical declaration binding

已证明的静态调用 SHALL 保留指令选中的方法绑定及实际操作数效果。若跨类调用需要类型限定，则限定类型 SHALL 指向已证明的绑定。当输入还求值一个限定表达式时，该效果 MUST 有等价的呈现或可定位的缺口。

#### Scenario: A library call shares its name with a local callable

- **WHEN** 调用解析到另一个可拼写属主，而无限定写法可能选中其它目标
- **THEN** 恢复 SHALL 使用能保持原绑定的调用表示

### Requirement: A proved accessor call site spells the field

同一物理类内已证明的纯字段转发 SHALL 在调用点呈现为字段读写。证明缺失时 SHALL 保留原调用和原因。只有类级使用范围扫描完整、全部影响已闭合且没有剩余直接调用、方法句柄或常量消费者时，才 MAY 省略源码成员。原物理声明、调用及字段关系 MUST 保留为可查询事实。

#### Scenario: A same-class accessor is a pure forward

- **WHEN** 调用与纯字段读写目标的方法体属于同一物理类，且证明实际字段身份、求值和接收者语义
- **THEN** 调用点 SHALL 直接呈现对应字段读写，继续保留原访问器的物理关系

#### Scenario: An accessor target is unproved in the selected domain

- **WHEN** 无法读取目标正文、不能证明纯转发，或目标在未闭合的跨类范围内
- **THEN** 恢复 SHALL 保留原调用及拒绝原因；MUST NOT 用猜测的字段访问代替它

### Requirement: A proved lambda block can be projected with its companion method

适配和使用范围闭合的多语句 lambda 体 SHALL 呈现在箭头块，保持捕获求值、调用期语句、异常顺序及物理来源。伴生声明 MUST 保留，并与受影响的普通调用一起采用同一个无冲突源码名。体无法移入而转发可证时 SHALL 保留有效转发。不能闭合影响范围时 MUST 保留物理声明及原调用的呈现或引用，可附编译限制。

#### Scenario: Statements remain deferred until the SAM call

- **WHEN** 已证明的实现含有序语句，同一 SAM 返回约定可保留，且捕获实参在 lambda 创建时求值
- **THEN** 源码 SHALL 在创建时保留捕获的原求值，并在调用时于箭头块内执行原语句一次

#### Scenario: The implementation returns a value discarded by the SAM

- **WHEN** 一个已证明的转发目标返回值，且 SAM 为 `void`
- **THEN** 若无法在箭头块内保留该适配，源码 SHALL 保留能丢弃返回值的转发

#### Scenario: A companion method has an uncovered invocation

- **WHEN** 某个影响伴生方法声明的使用点未扫描、目标未决或无法同步改写
- **THEN** 源码 MUST NOT 发布互不一致的声明和调用，也不能声称该方法的体已在所有使用点呈现

#### Scenario: One lambda companion body calls another companion

- **WHEN** 外层 lambda 的伴生体使用另一个伴生方法，而内层声明或其任一调用不能同步采用同一别名
- **THEN** 源码 MUST 保留内层的相容声明和调用或交付可定位的拒绝。已证明且不依赖该别名的组 SHALL 独立发布

### Requirement: Class source spells package, throws, and varargs from the class file

类源码 SHALL 按所选类的物理声明呈现包名和可表达的源码类名。普通 `throws` SHALL 保留 `Exceptions` 属性中的项和顺序；已证明的泛型声明可使用相应类型变量。构造器或方法具备 varargs 标志且描述符末参为数组时，声明 SHALL 将末参写成相同元素类型的 `...`。

#### Scenario: A top-level class is in a named package

- **WHEN** 选中的物理类可表达为具名包中的顶层类
- **THEN** 源码 SHALL 使用 `package` 和相应简单名；默认包的类 SHALL 不产生 `package` 声明

#### Scenario: Method effects do not create declared exceptions

- **WHEN** 方法的正文产生的异常类型与其已解析声明不同
- **THEN** 源码声明 SHALL 保留已有的声明类型，不能从方法体新增 `throws` 类型

#### Scenario: The flagged final argument is a multidimensional array

- **WHEN** 方法声明 varargs 且最后参数是多维数组
- **THEN** `...` SHALL 对应最外层维度，其余数组维度保留；普通未标记数组参数 SHALL 使用数组声明

### Requirement: A constant field retains its declared initializer

字段带可呈现的 `ConstantValue` 时，其值 SHALL 成为字段声明的初值。未证明的赋值或指令中的同值字面量不能作为 `ConstantValue` 的证据。方法中的实际字面量 SHALL 保持其值及来源。

#### Scenario: A physical literal has the same value as a constant field

- **WHEN** 字段有声明常量且方法实际加载的是同值常量，没有读取该字段
- **THEN** 字段 SHALL 保留声明初值，方法中的常量 SHALL 继续表达物理指令加载的值

### Requirement: A string literal preserves the original UTF-16 sequence

方法与类源码字符串字面量 SHALL 保留原 JVM UTF-16 码元。普通 Unicode 标量可直接书写，控制字符、引号、反斜杠、行终止符和孤立代理项按 Java 字面量语法转义。读取器拒绝无效输入时 SHALL 报告失败；可读类中无法证明的值 MUST 保留缺口。转义不得改变字面量来源或用替换字符代替原值。

#### Scenario: A literal mixes scalars, controls and unpaired surrogates

- **WHEN** 字符串常量包含普通与补充标量、NUL 或未配对的 UTF-16 代理项
- **THEN** 源码 SHALL 保留完整码元序列，使用合法转义，并保留到原字面量指令或声明的映射

### Requirement: SAM adaptation proves wrapper-primitive slot pairs

系统 SHALL 逐槽验证擦除 SAM、instantiated 与实现方法的参数和返回转换。允许恒等、已证明的引用检查或上溯，以及基本类型与其唯一包装类之间的装箱或拆箱。捕获值保持精确类型。若零捕获站点的实现仅用唯一 SAM 参数分配并返回一个目标数组，已证明的独立方法站点 SHALL 呈现为 `T[]::new`。类源码仅在目标类型允许 Java 8 重编且选定范围内全部使用均可投影时 SHALL 省略合成声明，并保留物理方法报告。未证明的类级投影 MUST 保留对应的物理依赖和独立已证的普通 lambda 表达。

#### Scenario: Primitive implementation behind a boxed SAM

- **WHEN** `Supplier<Integer>` 绑定 `this::supply`（impl `()I`），另一站点以 `Function<String, Integer>` 使用方法引用，方法体串联多个此类站点
- **THEN** 该方法 SHALL 恢复为含这些箭头调用点的语句，MUST NOT 因包装类/基本类型槽位配对整方法引用

#### Scenario: Array constructor reference

- **WHEN** `Function<Integer, int[]>` 绑定 `int[]::new`，实现为编译器生成的合成分配方法
- **THEN** 独立方法使用点 SHALL 呈现 `int[]::new` 箭头，合成分配方法的物理报告 SHALL 保留；类源码仅在其函数式目标声明已证可写且 helper 所有用途均已投影时 SHALL 原子省略物理声明，并通过 Java 8 重编译，不得与重新生成的合成方法冲突；raw `Function` 声明不能承载引用时 SHALL 保留普通 helper 调用和声明

#### Scenario: Two branch returns share a physical array allocation helper

- **WHEN** 一个方法的两条条件分支各直接返回同一确切合成数组分配方法创建的函数式值，两个站点及其返回目标均已证明，且该合成方法在选定范围内的用途已全部证明可投影
- **THEN** 类源码 SHALL 在各自分支中呈现数组构造器引用、原子省略物理合成方法声明，并保留其物理报告；任一用途无法投影时 MUST 保留整组物理依赖

#### Scenario: Whole local initializer is an array constructor reference

- **WHEN** 一个已证站点是顶层局部声明的整个初始器，声明的函数式类型已证可写且同一物理合成方法的用途均已投影
- **THEN** 类源码 SHALL 在初始器原位置呈现数组构造器引用，保留声明类型和周围语句，原子省略合成方法声明并保留其物理报告

#### Scenario: A later write to a declared local is an array constructor reference

- **WHEN** 一个已证站点是顶层局部写入的整个右值，前面的实际声明含初始器且声明的函数式类型已证可写，两个写入属于同一个已证局部，合成方法的用途均可投影
- **THEN** 类源码 SHALL 保留声明、初始器、局部身份和周围语句，只在该赋值右值呈现数组构造器引用，原子省略合成声明并保留其物理报告

#### Scenario: Exact functional cast in a direct static argument

- **WHEN** 末尾顶层 `return` 直接调用普通同类静态方法，已证数组站点是直接实参转换的整个操作数，且保持该转换可保留实际重载选择
- **THEN** 类源码 SHALL 在转换内呈现数组构造器引用，保持实际转换、实参求值顺序和被调用重载，并以整组为单位处理同一合成方法的声明与站点

#### Scenario: Captured allocation length is a lambda

- **WHEN** `Supplier<int[]>` 的站点捕获一个 `int` 长度，实现 helper 同样恰为 `load; newarray; areturn`
- **THEN** 站点 MUST 保留零参数 lambda 调用形状，MUST NOT 呈现需要一个 SAM 参数的 `int[]::new`

#### Scenario: Unprovable pairs keep the refusal

- **WHEN** 擦除 SAM→instantiated→impl 的任一槽位对不是上述任一类（arity 不同、`String`↔`int`、包装类不对应、静态性不匹配），数组 impl 的候选/Code 读不到或含额外效果，或类级用途证明发现其它引用或停止
- **THEN** 未证明的配对 SHALL 保持原有引用；仅数组投影未证明时 MAY 使用独立已证的普通 lambda 调用并保留物理成员，MUST NOT 发明适配、丢掉 impl 的效果或发表会发生 helper 名称冲突的类源码

#### Scenario: Execution through the adapted SAM

- **WHEN** 重编译后的恢复文本经 SAM 调用传入边界值（含 Integer.MIN_VALUE、null 接收者路径）与原 class 同输入运行
- **THEN** 返回值与异常 SHALL 一致

### Requirement: Recovered local declarations remain within lexical scope

恢复源码 SHALL 使各局部读取处于对应声明的 Java 词法范围内，并在所有到达读取的可执行路径上保证已赋值。相关路径无法呈现时，输出 MUST 拒绝能覆盖该依赖的最小完整结构，保留其 bytecode、来源及拒绝位置。

#### Scenario: A handler-only local stays inside its catch clause

- **WHEN** 局部的定义和使用只属于一个 catch
- **THEN** 声明和使用 SHALL 留在该 catch 内

#### Scenario: A local written in try and catch is read after their join

- **WHEN** try 和 catch 都向一个局部赋值，汇合后读取它，各路径的赋值都可呈现
- **THEN** 源码 SHALL 在共同可见范围声明该局部，并保持各写入位置和异常行为

#### Scenario: A preinitialized local has a computed update inside a loop's try

- **WHEN** 已初始化局部在循环的 try 内由一次可能抛错的调用参与计算，catch 另行赋值，循环后读取
- **THEN** 在各路径可呈现时，源码 SHALL 在原保护区内执行一次该调用并保留计算和 catch 写入
- **AND** 必需写入无法呈现时，输出 MUST 拒绝覆盖该局部依赖的结构

#### Scenario: A fallback region prevents a sound cross-region declaration

- **WHEN** 后续局部读取依赖一个无法呈现的写入或必需异常路径
- **THEN** 拒绝范围 SHALL 覆盖相关定义和读取，并保留相应 bytecode 与来源

#### Scenario: Nested or overlapping handlers do not leak sibling locals

- **WHEN** 嵌套或交叉 handler 中的局部无法合法放在共同可见范围
- **THEN** 输出 SHALL 保留不依赖该局部的已证结构，并拒绝覆盖该依赖的结构

#### Scenario: Independent catch parameters reuse one JVM slot

- **WHEN** 两个独立的 catch 参数复用了同一个 JVM slot，各自只在本子句内消费
- **THEN** 源码 SHALL 按原异常表次序恢复各子句及其独立的参数绑定

#### Scenario: Missing debug tables do not weaken scope checks

- **WHEN** 输入缺失局部变量表或源码行号
- **THEN** 恢复的局部声明、确定赋值和拒绝范围 MUST 遵守同一词法契约

### Requirement: Proved private instance lambda helpers yield recompilable class source

当同类私有实例伴生的 LambdaMetafactory 调用与其用途已证明，类源码 SHALL 保留接收者、捕获与调用行为，并处理伴生声明的源码重编冲突。只有表达式体已完整呈现且声明无其他用途时，才能省略伴生。物理成员证据 MUST 仍可查询。

#### Scenario: A virtual handle targets a private companion on the current receiver

- **WHEN** 已恢复的 lambda 通过虚调用句柄在当前 `this` 上调用同类私有合成实例伴生，且完整用途可呈现
- **THEN** 类源码 SHALL 可重编，保留捕获值、SAM 参数绑定和行为；即使源码省略伴生声明，物理报告和相关来源 MUST 保留

#### Scenario: The receiver or companion's uses cannot be proved

- **WHEN** 接收者、私有目标或其完整用途未获证明，包括仍需核对其他 nestmate 的使用，或事务无法提交
- **THEN** 类源码 MUST 保留既有保守呈现或停止语义，不得只省略声明或只改写相关站点

### Requirement: A named try exposes its proved normal continuation origin

已恢复的平坦普通具名 `try` 与其 handler 共享已证明的正常续接时，来源映射 SHALL 把承载该续接的正文转移指令关联到 `try` 语句及实际物理方法。

#### Scenario: A range-end transfer skips its normally completing handler

- **WHEN** 单块保护体在物理保护范围末端跳过其具名 handler，正文和 handler 沿各自普通边进入同一续接
- **THEN** `try` 语句的来源 SHALL 涵盖该转移，保留保护区、handler 和后续效果的控制流

#### Scenario: A straight lead precedes the protected range in the same basic block

- **WHEN** `try` 前的指令在同一物理基本块内顺序进入保护范围，正文末端跳转和具名 handler 正常完成至同一续接
- **THEN** `try` 的来源 SHALL 涵盖该跳转，并保留前缀语句的独立来源及其在当前保护范围外的执行位置

#### Scenario: The two paths have different control destinations

- **WHEN** 正文与 handler 的续接尚未证明相同，或正文转移另有已证明的控制流含义
- **THEN** 这一来源选择 MUST 保留现有控制归属及其可定位事实，并避免将该指令归给未证明的 `try` 正常续接

### Requirement: A proved terminal value join stays in its named catch

普通具名 `catch` 的两条分支若在子句私有的尾块中汇合并返回值，且控制流与值已获证明，恢复 SHALL 在原 handler 内呈现结果，保留条件求值、仅选中分支的效果、返回及对应物理来源。

#### Scenario: Both handler arms feed one private return

- **WHEN** handler 进入一条有两个值分支的条件，且这两臂独占消费该值的终结返回
- **THEN** 恢复 SHALL 将该返回呈现在 `catch` 内，并在请求来源映射时保留其条件、分支与返回指令的来源

#### Scenario: The continuation belongs to another path

- **WHEN** 续接可从子句外进入、属于其他结构，或归属与值流无法证明
- **THEN** 恢复 MUST 保留原执行边界或给出可定位的拒绝

### Requirement: Proven declaration-only interface and abstract member pair

当一个 Java 8 普通根类在同一选定环境中恰好有一个直接静态接口成员和一个直接静态抽象类成员，并且两个 child 与根的 `InnerClasses` 关系、物理定义、合法声明及无构造使用全部获证时，系统 SHALL 在一次根源码投影中同时输出两份嵌套声明。接口抽象方法 SHALL 保持无 Code 的分号声明；抽象类构造器 SHALL 使用成员简单名。根/child 物理报告及两个声明的派生来源 SHALL 保留。任何 child、预算或停止证明不完整时，系统 SHALL 不发布半组源码。

#### Scenario: Two direct declaration-only members

- **WHEN** 根类仅有无成员使用的默认构造器及准确双向关系的 `public interface I` 与 `public static abstract class A`，`I` 只有两个无 Code 的 public abstract 方法，`A` 只有默认构造器和一个无 Code 抽象方法，二者没有字段或 Signature
- **THEN** 根源码同时包含合法的 `I` 与 `A`，和同一外部 Runner 一起 Java 8 重编、验证运行及反射结果与原 class 一致

#### Scenario: One member is not proved

- **WHEN** 任一 child 缺失或定义歧义、双方关系冲突、接口方法不合法、第三直接 child 出现、额外字段/Signature/使用点出现，或恢复因预算/取消停止
- **THEN** 系统 SHALL 保留可查询的物理事实及明确拒绝/停止结果，且根源码不出现仅一个被投影的成员

#### Scenario: Existing family slices remain separate

- **WHEN** 输入属于既有唯一静态抽象成员、构造型静态成员或泛型 `Generic.A` 形态
- **THEN** 本双成员证书 SHALL 不改变前两者的已证源码和来源，也不放行 `Generic.A` 的未证 Signature/bridge

### Requirement: 已证明的命名成员类家族源码

对选定 Java 8 根定义，系统 SHALL 仅在非静态命名成员关系、物理定义、构造捕获和所有被投影使用均有完整证据时，将该成员写为根类内部的 Java 声明，并保留原始根/成员定义及方法报告。恢复文本 MUST 区分捕获的词法外层实例和同类型的显式参数；MUST NOT 根据二进制名中的 `$`、合成字段名、类型相等或单侧 `InnerClasses` 推断关系。任何证明缺失、解析歧义、预算停止或取消 MUST 保留已取得的物理事实和明确的部分/拒绝状态，不得省略仍可观察的字段、参数、调用或方法体，也不得宣称完整 Java 家族。

#### Scenario: 非 public 成员声明与捕获接收者

- **WHEN** 选定根类和唯一成员定义的双方嵌套属性一致，成员的唯一构造器把首个隐式 Outer 参数捕获到唯一字段，成员方法同时读取该捕获值及同类型的显式 `other`
- **THEN** 根类文本 SHALL 内嵌成员声明，按真实成员可见性拼写源码，在成员体区分 `Outer.this` 与 `other`；完整输出连同已提供的顶层依赖 SHALL 经 Java 8 重编并与原 class 的值、副作用及异常行为一致

#### Scenario: 已证明的隐式构造参数

- **WHEN** 同一家族内的构造调用、捕获参数、唯一字段写入、空值检查及普通实参次序可完整证明
- **THEN** 源码 SHALL 在合法词法位置呈现成员构造调用，隐藏仅属编译器捕获的字段、参数和写入；原物理 descriptor、构造器 BCI、字段 BCI 和调用点 SHALL 继续在报告中可追溯

#### Scenario: 同类型显式参数不得冒充词法实例

- **WHEN** 成员方法既接收一个与 Outer 同类型的普通参数又读取捕获字段
- **THEN** 普通参数的字段/方法访问 MUST 保持原接收者，只有经捕获值流证明的访问可呈现为 `Outer.this`；测试结果 MUST 能区分两者

#### Scenario: 关系或捕获不闭合

- **WHEN** 根与 child 嵌套记录冲突、定义缺失或含糊、存在 local/anonymous 身份、捕获字段有额外写入/未知使用、构造器首参和字段值不一致，或调用/读取不能归入唯一捕获
- **THEN** 系统 MUST NOT 发布省略这些物理构件的可编译家族文本；受影响区域 SHALL 有拒绝原因和原始身份/来源，未受影响的同类成员不被伪造或静默丢弃

#### Scenario: 非本阶段的 super 方法桥

- **WHEN** 成员方法调用的静态合成桥在 Outer 内执行对其父类的 `invokespecial`，而当前没有完整的桥定义及调用点闭包证明
- **THEN** 本要求 MUST NOT 把该桥猜为 `Outer.super` 或从家族文本中静默删除；报告 SHALL 保留物理桥和调用点，并明确完整家族投影未闭合

#### Scenario: 有界请求与独立方法入口

- **WHEN** 家族发现或成员恢复触发预算停止/取消，或者调用者只请求一个物理方法的恢复
- **THEN** 已取得的来源、覆盖和执行状态 SHALL 如实返回；方法请求 MUST NOT 为了词法源码自动恢复整个家族

### Requirement: Proven declaration-only static abstract member

当 Java 8 根类与唯一直接静态抽象成员类在选定制品内具有完整、准确的双向成员关系和可呈现的物理声明/方法事实时，系统 SHALL 即使根类没有构造该成员的字节码站点，也在同一根源码中输出该嵌套类声明。无 Code 的抽象方法 SHALL 保持分号声明，构造器 SHALL 使用成员简单名；原 root/child 物理事实和派生来源 SHALL 保留。关系、正文或预算证明不完整时，系统 SHALL 不发布半份嵌套源码。

#### Scenario: Single abstract static member without allocation

- **WHEN** Java 8 根类仅声明一个直接 `public static abstract class A`，成员无字段，有准确默认构造器及一个无 Code 的抽象方法，根类没有对 `A` 的构造调用
- **THEN** 根类源码包含 `A` 及其抽象方法，和同一 Runner 一起 Java 8 重编、验证运行得到与原 class 相同结果

#### Scenario: Existing construction-bearing static member

- **WHEN** 根类的唯一静态成员原已通过构造使用点证明并恢复
- **THEN** 该源码和已有来源保持原行为，不因声明型路径丢失构造表达式或重复成员声明

#### Scenario: Unsupported family or interrupted proof

- **WHEN** 根类有第二成员、双方嵌套属性冲突、选定定义缺失/歧义、child 有字段或泛型 Signature、成员恢复不完整、预算耗尽或请求取消
- **THEN** 系统 SHALL 保留可查询的物理报告与既有拒绝/停止结果，且不把未经闭合的成员声明投影为完整根源码

### Requirement: fresh 引用数组 SHALL 组合完整内联构造元素

当一个 fresh 引用数组的闭合存储顺序与完整构造元素的实例身份、参数求值、唯一消费点及异常覆盖均能由本次事实证明，且元素到分量赋值兼容已证明时，系统 SHALL 将构造元素呈现于该数组初始化器中。每个构造器、参数及元素效果 SHALL 按原物理次序恰好执行一次，系统 SHALL 保留数组实际分量及完整字节码来源。

证明不完整、别名/额外消费、效果或handler边界不能闭合时，系统 SHALL 保留拒绝与所有相关来源，不发布半份初始化器或悬空构造表达式。此规则 SHALL NOT 无条件允许既有数组的普通存储。

#### Scenario: 同快照直接或间接子类和接口实现

- **WHEN** 同一fresh父类/接口数组按物理索引顺序接收两个已完整证明的子类构造元素，且赋值兼容可证
- **THEN** 完整生成源码中的初始化器保留两个构造表达式，所有辅助类自行生成后隔离编译，验证运行双流和效果次序与原程序一致

#### Scenario: 参数效果只执行一次

- **WHEN** 两个构造元素的参数各包含可观察调用且所有调用均属于对应构造参数的闭合依赖
- **THEN** 恢复后参数和构造器各按原次序执行一次，来源记录完整且无重复呈现站点

#### Scenario: 额外消费或非fresh存储拒绝组合

- **WHEN** 构造实例存在第二reader、alias或pop，或实际store不属于被证明的fresh初始化器
- **THEN** 系统不得借构造器记录折叠该存储，维持明确未覆盖状态

#### Scenario: 后续元素失败时没有半证明

- **WHEN** 前一个构造元素可证明，但后续元素、数组闭包、赋值兼容或handler边界失败
- **THEN** 系统不得发布半初始化器或丢失前一生产者的字节码来源

结构计划 SHALL 只在candidate及父子链结构闭合后共同提交构造和数组ownership。若结构已闭合但Builder的赋值兼容或呈现失败，系统 SHALL 保留真实结构来源并拒绝完整正文；不得把结构证据误称为Java恢复成功。准确consumer证明 SHALL 匹配store BCI及实际stored ValueId，而不只是构造BCI集合成员。

#### Scenario: 既有数组构造参数保持恢复

- **WHEN** 构造参数自身含已证明的varargs、char[]或嵌套数组初始化器
- **THEN** 本项不破坏其既有呈现、效果次序、来源及预算停止行为

### Requirement: 有身份保证的直接返回字面量装箱简写

对于完整 Java 8 方法中准确的标准包装类静态 `valueOf` 调用，当其唯一实参和唯一直接返回消费者证明 primitive 字面量的类型、值及返回转换，且语言规范与标准类库共同保证改写前后的包装对象身份时，Java 源码视图 SHALL 把显式调用呈现为 primitive 字面量。完整类源码 MUST 通过 Java 8 重编，并保持原 class 的包装类型、值、可观察引用身份及物理调用/返回来源。不满足任一证明时 MUST 保留显式调用或既有保守回退，不得仅凭固定编译器的一次运行结果扩大规则。

#### Scenario: 有保证的布尔、整数与字符装箱

- **WHEN** 准确 `Boolean.valueOf(Z)` 的布尔字面量、`Integer.valueOf(I)` 的 `-128..127` int 字面量或 `Character.valueOf(C)` 的 ASCII 字符字面量直接成为对应包装类或 `Object` 方法返回值，全部物理证据闭合
- **THEN** 源码可直接输出 `return true;`、`return 1;` 或 `return 'c';` 一类 primitive 形式；原 class 与重编后的类对类型、值和重复调用身份的观察一致

#### Scenario: 身份保证之外的 valueOf

- **WHEN** 调用是 `Byte`、`Short`、`Long` 的 `valueOf`，或 int/char 值超过上述保证范围，或 owner、descriptor、字面量类型、消费者/返回目标不完整
- **THEN** 保留原有显式 `valueOf` 或保守拒绝，不以源码简短为由制造跨编译器未证明的引用身份

#### Scenario: 预算或取消中断

- **WHEN** 证据读取、证明或输出在预算耗尽或取消时停止
- **THEN** 不发布半个装箱改写，报告保留停止原因及调用/返回的物理来源

### Requirement: Proved single-site anonymous interface body

类源码视图 SHALL 在匿名实现的物理类、唯一的直接 `return new` 创建位置、无捕获且无可观察初始化效果的构造过程、单一接口和全部待呈现方法正文均得到完整证明时，把使用点写成 `new Interface() { ... }`。每个方法的修饰符、返回类型、参数和有序语句 MUST 与该物理实现一致；使用点原有的求值、异常与运行时类身份 MUST 不变。物理类及其方法的独立报告 MUST 仍可查询。任一证明缺失、扫描不完整或预算/取消停止时 MUST 保留未内联的物理类使用点，不得发布半个匿名体。

#### Scenario: One uncaptured interface implementation

- **WHEN** 一个匿名物理类只实现一个接口，其无参构造器仅调用 `Object()`，全部实现方法完整恢复，所选输入中仅有一处准确创建和构造调用，并且创建表达式被直接返回
- **THEN** 使用点包含 `new I() { ... }` 及全部实现方法，不再包含对该匿名物理类构造器的源码调用；原 class 与呈现出的入口类源码均可按 Java 8 重编运行且输出一致

#### Scenario: Two allocations in the same method

- **WHEN** 同一方法的两个不同字节码位置均创建同一匿名物理类
- **THEN** 两个使用点均保持物理类构造形式，不得生成两个运行时身份不同的源码匿名类

#### Scenario: Another selected class uses the identity

- **WHEN** 所选输入范围内另一类构造该匿名物理类、引用其类身份，或无法完整排除这些使用
- **THEN** 不得内联；调用者和物理类的独立呈现继续保留

#### Scenario: Constructor or body proof is incomplete

- **WHEN** 构造器有合成捕获参数、字段写入或实例初始化效果，匿名体任何方法存在引用缺口，或候选/所选范围扫描在预算或取消处停止
- **THEN** 使用点保持物理类构造形式，不得输出缺方法、空方法或已部分替换的匿名体

### Requirement: Proved anonymous superclass constructor arguments

类源码视图 SHALL 在无捕获匿名子类的准确物理身份、唯一直接返回分配点、完整构造过程、父类构造器目标以及全部待呈现方法正文均得到证明时，把使用点写成带完整匿名体的 `new Base(args...) { ... }`。源级实参 MUST 与物理调用点一一对应，并保持原有类型、从左到右求值、副作用、异常顺序和选中的父类构造器重载。物理子类及其方法的独立报告 MUST 仍可查询。证明不完整、身份有第二用途或预算/取消停止时 MUST 保留物理构造形式，不得发布半个匿名体或提前改变父类/实参拼写。

#### Scenario: Ordered effects and selected overload

- **WHEN** 一个直接返回的匿名类只在一个字节码位置创建，调用点依次求值两个有副作用的 `int` 实参，唯一无字段写入的子类构造器按同序把它们转发给准确的父类 `(II)V` 构造器，父类另有 `(IJ)V` 重载，匿名体方法均完整
- **THEN** 使用点呈现 `new Base(next(), next()) { ... }`，不再调用物理 `$1` 构造器；Java 8 重编后使用 `(II)V` 对应行为并与原 class、JADX 的执行输出同为 `13:2`

#### Scenario: Capture or constructor effect is not a source argument

- **WHEN** 匿名构造器的任一参数用于捕获字段写入、外层实例保存或其他效果，或者不能证明每个调用点参数准确且按序进入所选父类构造器
- **THEN** 使用点保持物理构造形式，不得把捕获值误写成父类构造实参，也不得移动构造器效果

#### Scenario: Physical identity has another use

- **WHEN** 同一物理匿名子类在另一 BCI 再次分配、被所选输入的另一类引用，或这些使用无法完整排除
- **THEN** 全部相关使用点保持物理构造形式，不得用多个源码匿名表达式改变运行时类身份

#### Scenario: Body, target, or resource proof stops

- **WHEN** 父类构造目标/访问性不明、匿名体任一方法回退或不完整、所选范围扫描不完整，或者恢复与输出预算/取消停止
- **THEN** 根类源码保持原物理构造文本，物理子类报告继续独立可查，且不发布部分匿名体

### Requirement: Proved two-level nested anonymous interface chain

类源码视图 SHALL 仅在同一次恢复证据证明一个精确两节点匿名接口链时，才将根的直接返回匿名接口实例及其一个实现方法中直接返回的匿名接口实例组合成嵌套 `new Interface() { ... }` 表达式。两节点的分配、构造、接口合同、物理 enclosing 关系、完整方法正文及所选输入范围内的身份引用 MUST 闭合；内层 child 的唯一合成 immediate-parent 捕获字段 MUST 只由对应构造器写入且不得被正文读取。呈现 MUST 保持 Java 8 可编译性和原有行为，物理类与方法仍可独立查询。任一额外分配/身份使用、其他捕获或初始化效果、证据不完整、并存源码投影冲突、预算停止或取消 MUST 保留完整物理表示，不得发布半份匿名树。

#### Scenario: One nested direct-return interface allocation

- **WHEN** 静态根方法直接返回唯一匿名 `Factory`，其完整 `make()` 实现直接返回唯一匿名 `Action`，两接口是顶级可访问类型，`run()` 只更新根类静态计数器，物理分配与 enclosing 关系精确匹配，内层 immediate-parent 合成字段只在构造器写入，且所选范围没有其他身份引用
- **THEN** 根源码呈现 `new Factory() { ... return new Action() { ... } }`，不引用物理匿名类二进制名；原源码、固定 JADX 与 Jarde 完整源码均可由 Java 8 编译并在 `-Xverify:all` 下执行出相同结果

#### Scenario: A duplicate site or external identity reference exists

- **WHEN** 任一匿名物理节点存在第二个分配 BCI、额外外部构造/身份引用，或完整 XRef 范围不能排除这些使用
- **THEN** 根类不得投影任一节点；物理类使用点、成员与诊断作为一个完整结果保留

#### Scenario: The lexical capture is read or exceeds the one-edge relation

- **WHEN** 内层 child 读取 immediate-parent 捕获字段、捕获另一个值、含额外实例字段/构造效果，或 nesting/enclosing method/接口签名不一致
- **THEN** 双层内联被拒绝，完整物理源码保持不变；不得仅因 `$` 类名形状或相似构造器字节码接受关系

#### Scenario: A family member or output step is incomplete

- **WHEN** 任一方法 AST/Code、类级引用扫描、接口声明、所需源码族闭合不完整，或共享预算/取消在关系证明及输出期间停止
- **THEN** 结果不含部分内联文本，执行平面保留实际停止原因，物理方法和类报告继续按既有契约呈现

### Requirement: Proven current-instance aliases may be presented directly

当 Java 8 实例方法中的非参数局部只有一次从当前实例接收者写入，且同次局部身份、SSA 来源、区域与全部读取均证明该局部始终是准确的 `this` 时，恢复 SHALL 能省略该局部声明及赋值，并在对应读取处直接呈现 `this`。输出 MUST 保留原有调用、字段写入、分支及异常行为；不得凭一个局部的名称或某一次赋值就消除其它来源。

#### Scenario: A single current-instance alias has closed uses

- **WHEN** 单一局部从 `this` 得到唯一值，并只作为已证明的调用接收者、字段接收者或 `Objects.isNull` 实参被读取
- **THEN** 恢复 SHALL 在全部这些读取处写当前实例且不写冗余局部，完整类 SHALL 以 Java 8 重编并在验证运行中与原 class 的字段状态和输出一致

#### Scenario: A local can hold a different object

- **WHEN** 同一变量还有新对象或其它来源写入、复赋值、合流值或身份不完整的读取
- **THEN** 恢复 MUST 保留原局部的源级值流或按原有规则拒绝，MUST NOT 把它的调用接收者或返回值无条件改成 `this`

#### Scenario: Proof or publication stops

- **WHEN** 用途普查、区域/绑定检查、预算或取消导致同次证明不完整
- **THEN** 恢复 MUST NOT 发布只省略部分声明/读取的源码，且 SHALL 保留可定位的物理事实和现有停止/拒绝状态

### Requirement: 已证循环内提前返回具有唯一源级归属

当循环体内的条件分支到达一个唯一归属于该循环、立即终止方法的返回叶时，系统 SHALL 将该返回表达式保留在循环体的对应分支，MUST 保留循环条件、更新、正常退出和返回值的执行顺序与来源。系统 MUST NOT 因终止叶不带回边就遗漏它，也 MUST NOT 把共享或无法证明归属的出口误收入循环。

#### Scenario: 倒序查找从循环体提前返回

- **WHEN** `LoopCases.lastIndexOf` 的循环体在命中数组元素时返回当前下标，未命中时递减继续，循环自然退出后返回 -1
- **THEN** Jarde SHALL 输出无 bytecode quote 且可 Java 8 重编的完整类源码；原 class、固定 JADX 和 Jarde 经 `java -Xverify:all` 运行的八行结果 SHALL 一致，返回值、循环更新和数组读取各只执行在原路径

#### Scenario: 已支持的普通循环保持语义

- **WHEN** 同一固定类含 `enabled && i < 10` 的循环头以及含 if/else 更新的计数循环
- **THEN** 系统 MUST 保持两者完整源码可重编和运行结果，允许用语义等价的 `while` 表达原 `for`，不得重复或遗漏更新

#### Scenario: 终止叶归属证据不完整

- **WHEN** 候选返回叶有循环外额外入口、多个不属于同一已证分支的入口、异常/子例程边、不是终止返回、无法追溯返回值，或请求预算/取消停止
- **THEN** 系统 MUST 原子拒绝受影响的方法并保留物理位置与原因，MUST NOT 发布漏掉返回叶或跨未呈现区域使用局部变量的完整源码

### Requirement: 已证早退分支的共享前向尾部只恢复一次

当条件分支的两条路径可以提前返回，也可以汇入同一段有可观察效果的正常前向尾部时，系统 SHALL 仅在尾部的入口、正常前驱、分支覆盖、物理来源及求值顺序均已证明后，把该尾部恢复为一次 Java 语句序列。完整类源码 MUST 能以 Java 8 重编；原 class 与恢复源码的返回值和可观察效果 MUST 一致。证据不足时 MUST 按既有拒绝契约保留受影响方法的 bytecode 与 origin，MUST NOT 复制尾部、副作用或虚构返回。

#### Scenario: 两侧均可早退或抵达一次共享尾部

- **WHEN** `nested(boolean,int,int)` 的两侧分别可在 BCI 12、22 返回 `false`，或经 BCI 8、18 汇入 BCI 24 的一次 `hits++` 和 `return true`，且所有边界和来源证明闭合
- **THEN** Jarde SHALL 恢复单一尾部；原 class、固定 JADX、Jarde 的完整 Java 8 类源码 SHALL 重编并以 `java -Xverify:all` 运行相同的 15 行输出，包括各次 `hits` 值

#### Scenario: 共享尾部证据不完整

- **WHEN** 候选尾部有额外入口、回边、异常边、交叉所有权、无法证明的效果顺序或预算/停止条件未闭合
- **THEN** 系统 MUST 原子拒绝受影响的方法并保留可定位的物理 BCI 与来源；MUST NOT 将同一尾部放入多个分支，也不得发布看似完整却缺少返回的恢复声明

#### Scenario: 独立早退与普通 else-if 不回退

- **WHEN** 方法没有共享尾部，只含独立早退守卫或已有可拼写的 else-if 链
- **THEN** 系统 MUST 保留已有返回与条件求值行为，以及已恢复的 else-if 结构，不得为了共享尾部候选而新增重复归属或拒绝

### Requirement: Proved single static member class source unit

当选定根类与唯一直接、无字段且非泛型的静态成员类的物理定义及双向成员关系准确一致，平凡无参构造器和其他方法正文均可完整呈现，根类从方法直接返回它的无参创建表达式时，根类源码 SHALL 写出嵌套的 `static class` 声明，根类中该方法的返回类型及构造表达式 MUST 使用可解析的成员源名。物理身份、构造次数、成员行为与原有求值顺序 MUST 保持一致；子类独立报告及原物理来源 MUST 继续可查询。关系、正文或预算证据不全时 MUST 保留完整物理 root 文本及其中的二进制类型拼写，不得在最终家族输出通过前提前改写方法声明或创建表达式，也不得只改名而遗漏声明。

#### Scenario: A directly nested static member

- **WHEN** 一个 Java 8 类有唯一已证的直接静态成员 `Leaf`，该成员无字段且非泛型，平凡无参构造器和方法均完整恢复，根类直接返回 `new Leaf()`
- **THEN** 根类源码含 `static class Leaf`、返回类型 `Leaf` 和 `new Leaf()`，使用该源码单元及其他独立依赖重编运行的值和效果与原 class 一致

#### Scenario: A dollar sign is part of a top-level name

- **WHEN** 同一输入还有独立顶级类 `Named$Top`，它没有指向该根类的准确成员关系
- **THEN** 它的独立声明及根类中对它的调用仍使用 `Named$Top`，不得将其放入根类或改成 `Named.Top`

#### Scenario: Relation or member body is unproved

- **WHEN** 子类缺失、有多个同名物理定义、双方成员行冲突、出现第二个直接成员候选、子类方法正文含引用缺口，或预算/取消使类级证明停止
- **THEN** 根类不发布半个嵌套声明或只修改的类型/创建表达式，保留可追溯的物理类源码和原停止状态

#### Scenario: Another root method still uses the physical child type

- **WHEN** 根类除已证的直接无参创建外，还有参数、返回类型、强转或其他源码位置引用该静态成员的物理二进制类型，而本切片未证明其源级改写
- **THEN** 整个静态家族投影拒绝，根类保留完整物理拼写，不得发布会使同一源码单元无法重编的嵌套声明

### Requirement: Invocation arguments preserve proved array widening

当实参的已呈现数组类型与被调用方法参数 descriptor 共同证明一个无需运行时检查的数组上溯时，系统 SHALL 恢复该调用并保留被调用 Methodref 的静态参数类型。

#### Scenario: Array components widen to Object components

- **WHEN** `int[][]` 传给 `Object[]`、`String[]` 传给 `Object[]`，或 `String[][]` 传给 `Object[][]`
- **THEN** 完整恢复源码 SHALL 可重编译，实际调用目标与原 class 相同，参数仍为同一数组对象

#### Scenario: Array marker-interface supertypes

- **WHEN** `int[][]` 传给 `Cloneable[]`、`String[][]` 传给 `Serializable[]`，或 `int[]` 传给 `Cloneable`
- **THEN** 完整恢复源码 SHALL 可重编译并与原 class 执行一致，证明只来自 Java 内置数组超型，参数仍为同一数组对象

#### Scenario: A more specific overload is present

- **WHEN** 同类同时提供 `overload(Object[])` 和 `overload(String[])`，字节码通过无需 `checkcast` 的 `String[]` 值调用前者
- **THEN** 恢复文本 SHALL 明确保留 `Object[]` 参数的静态类型，运行结果 SHALL 仍由前者产生，不得只靠文本实参的更具体类型重新决议

#### Scenario: Primitive array element is not a reference element

- **WHEN** 数组上溯判据检查 `int[]` 与 `Object[]`/`Cloneable[]`，或调用关系需要未知外部继承证据
- **THEN** 判据 SHALL 不把原始元素当作引用元素；合法 class 中若缺少可证关系，系统 SHALL 保留包含实参生产者与调用指令真实 BCI 的拒绝，不从目标 descriptor 发明一个可能失败的引用 cast；现有 `Object`、同型、null 路径 SHALL 保持原合同

### Requirement: Array argument typing preserves effects and bounds

对已证明数组上溯的调用恢复 SHALL 沿现有一次求值、来源与受限执行机制。

#### Scenario: Argument expression is evaluated once

- **WHEN** 协变实参由一个可能抛错或有副作用的表达式产生
- **THEN** 恢复的目标类型表达式 SHALL 不复制、提前或跳过它，也不改变其异常和运行时数组类型

#### Scenario: Evidence and stop behavior remain stable

- **WHEN** 默认/完整证据或重放呈现同一调用，或数组证明过程遇到预算/取消限制
- **THEN** 成功时正文 SHALL 相同，原实参与调用 BCI SHALL 可追溯；无法完成时 SHALL 沿既有停止通道结束，不提交未经证明的调用

### Requirement: 绑定方法引用的创建时机

系统 SHALL 仅在同轮事实证明绑定 receiver 的引用语法不会新增或移动创建时 null 失败时输出 bound method reference。该条件 SHALL 同样约束无参数适配的直接引用；bootstrap/SAM/handle 类型匹配不等于非null证明。证明不足时 MUST 保留完整字节码、capture/consumer来源与明确拒绝，不得新增创建时异常或擅自延后capture。

#### Scenario: 无check工厂可捕获null
- **WHEN** 合法 major52 的虚拟handle工厂捕获Thread参数且没有创建时null-check，原类对null创建成功并在run时NPE，无论函数值直接返回或作为构造实参
- **THEN** 系统 SHALL 拒绝无证明的arg0::start输出；若输出可执行函数语法，其创建/调用输出 MUST 与原类逐字一致；不得以可编译替代时机证明

#### Scenario: 已证明的非null接收者
- **WHEN** receiver是同轮确认的真实实例方法entry this，或完成分配/稳定move chain、受既有receiver-tail证明约束的值，或frame未知时直接读取的 `CONSTANT_String`，并且其余函数证明成立
- **THEN** 既有可恢复方法引用 SHALL 保持合法恢复及行为；静态方法/构造器引用、不依赖绑定receiver的lambda SHALL 不退化

#### Scenario: Class literal duplicate remains conservative
- **WHEN** javac将Class bound receiver写为 `ldc; dup; invokevirtual Object.getClass; pop; invokedynamic`
- **THEN** 系统 SHALL 保守拒绝该绑定方法引用并保留原字节码来源；本需求不扩展duplicate-expression所有权

#### Scenario: 静态local0和不完整证明
- **WHEN** 静态方法的第一个参数占local0，或receiver来自不完整/未证明值链
- **THEN** 系统 MUST NOT 将该值当作entry this非null；整个相关表达式 SHALL 可靠拒绝并保留origin

#### Scenario: 原有显式check边界
- **WHEN** javac在工厂前写入Objects.requireNonNull或getClass等显式check，而构造/捕获仍不满足已有闭合与effect证明
- **THEN** 系统 SHALL 保持可靠拒绝与该check的effect；不得删除未证明check来获得方法引用

### Requirement: 跨后续条件图保留调用实参的条件值

当 Java 8 class 的调用先在一个可证明的双臂条件图计算较早实参，保留该值经过后续可证明的条件实参图，再在同一调用消费时，系统 SHALL 以原栈身份和参数顺序输出等价 Java 条件实参。仅准入有界的普通 CFG/SSA 传递，所有折叠的真实 BCI SHALL 保持来源映射，完整类 SHALL 可用 Java 8 重编且可观察行为与原 class 一致。

#### Scenario: 两个连续条件实参传给委托构造器
- **WHEN** `this(String,String)` 的第一个实参先在条件分支汇合，随后第二个条件分支计算第二个实参，同时第一个值保持在栈上直到调用
- **THEN** 系统 SHALL 以真实顺序输出两个条件实参，保留委托调用、字段初始化语义与两个分支的来源；null/非 null 的六条验证路径 SHALL 与原 class 一致

#### Scenario: 直接汇合的单条件实参
- **WHEN** `this(int)` 的唯一条件实参在调用所在 join 块被直接消费
- **THEN** 系统 SHALL 保持现有结构化 Java 输出、来源和四条验证路径一致

#### Scenario: 值身份或效果次序无法证明
- **WHEN** 携带值的某个栈槽在路径上被替换、Phi 输入并非同一个已证明值、有额外入口/循环/异常边，或中途有不能按原顺序呈现的独立可观察操作
- **THEN** 系统 SHALL 拒绝折叠该调用及相关条件图，不得移动或重复效果，不得输出遗漏 `this/super` 调用的貌似完整 Java

#### Scenario: 调用约束或任务停止
- **WHEN** 调用参数描述符/类型、构造器前导身份、唯一最终消费不能证明，或证明中预算耗尽/取消
- **THEN** 系统 SHALL 保守引用或报告停止，不得发布部分条件实参、部分来源映射或未经证明的构造器委托

### Requirement: Deferred values retain their original evaluation order

系统 SHALL 在呈现可恢复值时保持原生产者、独立语句和消费者的执行顺序、一次求值和异常优先级。存在消费者本身 MUST NOT 被视为允许跨越独立语句重算该值的证明。

#### Scenario: A construction retains its place before an independent call

- **WHEN** 已支持的直线字节码先构造对象，再执行独立调用，最后消费该对象
- **THEN** 实际恢复的完整正文 SHALL 可重编译并保留一次构造、对象身份及原执行轨迹；构造器先抛错时后续调用不发生，后续调用抛错时构造已发生

#### Scenario: Calls and mutable reads preserve already computed values

- **WHEN** 调用结果、字段读取或数组读取在独立调用/写入之前已经求得，之后才返回或传递，类型和作用域均可表达
- **THEN** 系统 SHALL 保存原求得值而不是在独立语句之后重新调用或重新读取；完整类执行的值、计数与顺序和原class一致

#### Scenario: Checks keep their original exception priority

- **WHEN** cast、数组读取/长度/分配、实例字段访问、整数除法/取余或构造可能在中间独立语句前抛出异常
- **THEN** 恢复代码 SHALL 在相同顺序执行该检查或构造，不先执行原本未发生的后续效果，也不以该效果的异常替代原异常

#### Scenario: Nested expression evaluation remains readable and ordered

- **WHEN** 多个生产者都属于同一个已有支持的表达式，Java操作数顺序与原字节码相同，没有需要跨过的独立语句
- **THEN** 系统 SHALL 保留现有内联表达式和一次求值，不无条件给每个操作数增加局部声明

#### Scenario: Saved values respect lexical scopes and execution counts

- **WHEN** 需要保存的值出现在分支内直线区域或已有支持的测试前缀
- **THEN** 保存及消费 SHALL 留在原执行路径，局部名字在消费处可见且不与已有名字冲突；不能把循环内每轮求值移到外部

#### Scenario: Unproved regions do not publish reordered normal statements

- **WHEN** 类型、词法可见性、循环/异常范围或值合并不能按当前规则证明
- **THEN** 系统 SHALL 明确引用必要生产者与失败消费者，保持已呈现独立语句可见，不发布错序或引用未声明名字的正常表达式

### Requirement: Saved value presentation remains bounded and source faithful

保存值的决策、声明、引用和证据 SHALL 遵循既有预算、取消和产物提交契约，不伪造原始局部槽或物理指令。

#### Scenario: Source evidence identifies both producer and consumer

- **WHEN** 同一方法以默认及完整证据请求恢复
- **THEN** 正文 SHALL 逐字相同，默认不构建来源表，完整来源关联真实生产者/消费者BCI与成员；合成名字不冒称debug名称

#### Scenario: An incomplete binding does not escape publication

- **WHEN** 初始化表达式、类型证明、声明计费或产物提交失败
- **THEN** 系统 MUST NOT 发布引用未声明名字的语句、重复生产者效果或未支付的文本/来源；停止状态与已提交正文遵循原契约

#### Scenario: Long dependency chains remain bounded

- **WHEN** 值依赖链、候选绑定或名称冲突数量达到预算/深度限制，或收到取消
- **THEN** 系统 SHALL 有界停止，不无限重扫、递归溢出或把未完成顺序证明当作安全内联

### Requirement: Proven member construction survives a sole-discard statement position

The system SHALL retain a completed member-construction proof when the finished instance has one immediate category-1 pop consumer and all physical arguments satisfy the existing statement-position safe-argument gate. It SHALL present the already-proved qualified or implicit member expression as one expression statement, without degrading it solely because a member target is present.

#### Scenario: Selected member target and safe discarded instance

- **WHEN** class-level identity/capture selection and call-site member proof are complete, the instance has exactly one immediate discard, and argument/effect/handler checks pass
- **THEN** the complete generated class SHALL preserve constructor effects, order and exceptions under JVM replay, including qualified nested-allocation and implicit-this cases

#### Scenario: Membership or argument proof is insufficient

- **WHEN** the selected member proof is absent, a check result is retained, the sole-discard proof fails, or a physical argument is a checked copy, invocation, field read or computed value outside the existing safe-argument gate
- **THEN** the system SHALL retain the existing physical spelling or source-complete refusal and SHALL NOT infer member statement eligibility from a null-check tail alone

### Requirement: Proven synchronized returns preserve their direct expression

当原 class 的返回值在已证明的 `synchronized` 正常退出前求值，且生成的 Java 把 `return` 写在同一同步块内时，系统 SHALL 在该返回位置呈现原表达式，不得只因同步退出指令存在而发明局部变量。返回表达式的求值次数、与释放监视器的先后、异常及来源 SHALL 与原 class 一致；缺少完整证明时 MUST 保持安全的现有呈现或明确拒绝。

#### Scenario: Field value is returned inside the proved monitor

- **WHEN** 同步块内的 `getfield` 产生返回值，正常路径先 `monitorexit` 再 `ireturn`，且退出处理器已完整证明
- **THEN** 源码 SHALL 在同步块内写 `return this.n;`，不得写块外第二次字段读取，也不得仅因退出指令而写 `saved` 局部；Java 8 重编后的值和异常 SHALL 与原 class 一致

#### Scenario: An independent effect separates the producer from the return

- **WHEN** 返回值生产后、同步退出前有不属于该返回表达式或同步语句自身清理的可观察指令
- **THEN** 系统 MUST 保留该效果与返回值原求值顺序；不能证明安全内联或保存时 MUST 引用相关字节码，MUST NOT 把生产者移到效果之后再计算

#### Scenario: Exit ownership is not proved

- **WHEN** 监视器退出、异常处理器或返回值来源缺少同一同步语句的完整证明
- **THEN** 系统 MUST NOT 将退出指令当成可忽略边界来发出直接返回表达式；现有 fallback、来源与预算停止 SHALL 保持完整

### Requirement: Presented invocation arguments retain the symbolic parameter types safely

对于参数可通过已知同型、数值加宽、范围内窄常量、null、Object 上溯或已证明函数式目标呈现的调用，恢复文本 SHALL 保留池目标所要求的参数静态类型，使重编译仍选择对应参数签名。系统 MUST NOT 仅因赋值/返回可隐式转换而丢掉调用约束，也 MUST NOT 为匹配参数描述符合成无证据的可失败引用检查。无足够证据时 SHALL 明示该调用的缺口并保留参数生产者来源。

#### Scenario: Object arguments retain the Object overload

- **WHEN** Object/String 或 Object/String[] 重载并存，而池目标的参数是 Object，实际值为字符串、null、引用数组或装箱结果
- **THEN** 恢复正文重编译执行 SHALL 与原 class 选择同一 Object 目标，装箱或其它参数生产者 SHALL 只执行一次

#### Scenario: A poly invocation is constrained even when its erased type matches

- **WHEN** 外部泛型方法擦除后返回 Object，其结果传给池目标 Object 参数，同时存在 String 重载
- **THEN** 恢复文本 SHALL 固定实参的 Object 类型，MUST NOT 因擦除类型已相等而让重新推断改选 String

#### Scenario: Primitive invocation conversions retain narrow and wide targets

- **WHEN** char/byte/short 值供给 int 目标，或范围内常量供给 byte/short/char 目标，且存在其它数值重载或只有窄参数声明
- **THEN** 恢复文本 SHALL 可编译并选择原参数类型；赋值和返回的隐式加宽规则 SHALL 不因此改变

#### Scenario: A byte-valued conditional retains its byte invocation target

- **WHEN** 调用描述符的对应参数为 `byte`，实参是条件表达式，且两个分支各有证据可无损地按 `byte` 呈现（例如值在 `byte` 范围内的整数常量）
- **THEN** 恢复文本 SHALL 可由 Java 8 重编译并以同一条件选择相同分支值；条件表达式 SHALL 只求值一次，MUST NOT 将无证据的 `int` 窄化推广到其它 primitive 参数或未证明的分支

#### Scenario: Functional arguments keep the factory target

- **WHEN** Runnable 与 Supplier 重载并存，原工厂目标为 Runnable，实参是兼容两者的方法引用或 lambda
- **THEN** 外层调用 SHALL 保留 Runnable 选择；若该函数式对象又作为 Object 参数传入，文本 SHALL 同时保留可编译的函数式目标和 Object 参数类型

#### Scenario: Constructors and multiple arguments preserve selection and evaluation

- **WHEN** new、this/super 构造器调用或普通多参数调用的静态参数类型会影响重载选择
- **THEN** 可恢复文本 SHALL 保持原目标、从左到右的求值顺序、次数及异常，不得只修普通单参数调用

#### Scenario: Unknown reference relations do not invent runtime checks

- **WHEN** 参数值仅声明为 Object，调用需要 Runnable，原字节码没有对应检查也没有足够安全转换证据
- **THEN** 恢复 SHALL 拒绝该调用并保留来源，MUST NOT 合成 Runnable cast 将可执行原 class 的返回值改成 ClassCastException

#### Scenario: Contextual type spelling retains provenance and bounded work

- **WHEN** 调用点补充静态类型呈现或因转换证据不足拒绝，且请求来源证据或触发预算终止
- **THEN** 参数和调用的原始来源 SHALL 保留，补充类型 MUST NOT 冒充不存在的原 cast 指令；工作 SHALL 沿用现有预算与取消传播，MUST NOT 增加外部方法体读取

### Requirement: Functional invocation preserves dynamic parameter constraints

系统 SHALL 在恢复已验证函数式工厂时，保留擦除接口参数、动态参数限制和实现成员参数之间的区别。对于已支持的 Object 到引用/数组的动态限制及同型或 Object 上溯的实现参数，输出 SHALL 可在其实际呈现的接口目标下编译，调用结果、异常和实现目标 MUST 与原 class 一致。MUST NOT 仅因参数同为引用类型就丢掉检查。

#### Scenario: Erased function still selects the String overload
- **WHEN** 原 class 的函数式接口参数擦除为 Object，动态参数为 String，实现指向 String 重载，完整类输出使用擦除接口类型
- **THEN** 字符串与 null 的调用 SHALL 选择 String 重载，非 String 对象 SHALL 在实现执行前抛 ClassCastException，MUST NOT 改选 Object 重载

#### Scenario: Wider implementation does not erase the dynamic check
- **WHEN** 同一函数式工厂的动态参数为 String，而实现参数为 Object
- **THEN** 正常调用 SHALL 选择 Object 实现，错误类型仍 SHALL 按动态 String 限制失败，MUST NOT 因实现可接收 Object 而放过该输入

#### Scenario: Reference arrays preserve their component restriction
- **WHEN** 动态参数为 String[] 而接口参数擦除为 Object
- **THEN** String[] 和 null SHALL 保持原行为，Object[] 与其它类型 SHALL 保持原 ClassCastException；MUST NOT 把数组检查改成元素检查或扩大为任意数组

#### Scenario: Unbound receiver and constructor use the stated target
- **WHEN** 无捕获实例方法或构造器的接口参数需要本项支持的动态检查
- **THEN** 完整恢复类 SHALL 编译并调用原实现，接收者与参数检查 SHALL 按原顺序发生，创建/方法调用的次数及异常优先级 SHALL 不变

### Requirement: Functional adaptation stays within proven conversion and evaluation boundaries

系统 MUST 明确区分函数对象创建时的捕获行为与函数调用时的参数检查。缺少受支持的参数/返回转换或创建阶段证明时 SHALL 明确说明拒绝原因并保留该站点与捕获生产者来源，MUST NOT 默默加入或删除可失败检查。

#### Scenario: Bound receiver failure is not postponed
- **WHEN** bound 方法引用在创建时对 null 接收者失败，而候选 lambda 写法只会在调用时失败
- **THEN** 系统 SHALL 保留已证明的创建阶段检查，或明确拒绝该转换；MUST NOT 发布推迟异常的正常 Java

#### Scenario: Unsupported adaptation remains explicit
- **WHEN** implementation 参数适配需要尚未证明的引用类型关系，或 implementation→擦除 SAM 的真实转换需要本项未覆盖的 primitive 适配、boxing/unboxing、返回窄化或附加 bootstrap 协议
- **THEN** 系统 SHALL 明确拒绝不受支持部分，MUST NOT 以同为引用、同为槽形状或输出能编译代替等价证明

#### Scenario: Identity adaptation retains successful recovery
- **WHEN** 已有合法工厂的 SAM、动态和实现参数无需转换，返回类型同型或仅确定上溯到 Object
- **THEN** 恢复 SHALL 保持可读 Java，MUST NOT 为修复 String 输入案例而把全部 lambda/method reference 改成引用

#### Scenario: Generic return does not invent a function-body check
- **WHEN** instantiated SAM 返回为 String，但原函数的 implementation 与擦除 SAM descriptor 均返回 Object；raw Supplier 调用可返回 Integer，而 typed String 调用仅在调用者自身 checkcast 时失败
- **THEN** 恢复后的 raw 与 typed 调用 SHALL 分别保持这些行为，MUST NOT 把 instantiated 返回类型误作 implementation→擦除 SAM 的新转换或在函数体额外检查该值

### Requirement: Functional adaptation retains provenance and bounded execution

新增适配的 descriptor 解析、参数计划和表达式构造 SHALL 在共享方法预算与取消契约下进行；预算或取消拒绝 SHALL 保留为停止结果，MUST NOT 经普通形状拒绝变成 fallback。已发布正文与其来源 SHALL 对应真实 invokedynamic/捕获输入，证据选择 MUST NOT 改变恢复正文。

#### Scenario: Same body under evidence selection

- **WHEN** 同一输入分别请求 essential 和完整证据
- **THEN** 输出正文 SHALL 相同；完整证据 SHALL 保留真实 invokedynamic、bootstrap/CP 与捕获来源，MUST NOT 为源码 cast 虚构 bytecode 检查位置

#### Scenario: Planning stops before publishing an incomplete adaptation

- **WHEN** 新适配计划或表达式构造触发工作/IR 预算或取消
- **THEN** 系统 SHALL 按既有停止契约返回，MUST NOT 将只完成部分检查的 lambda 标记为正常恢复

#### Scenario: Planning budget stops at the adapter

- **WHEN** 真实函数式 site 的适配计划在新增 descriptor 或参数工作收费时触及工作上界
- **THEN** 方法 SHALL 报告相应预算维度和 site，MUST NOT 发布半适配或把停止记成 `jre_lambda_*` 形状拒绝

#### Scenario: Nested value construction propagates a stop

- **WHEN** 已选方法的值表达式递归到 lambda，新增 Local/Cast 节点的 IR 收费或取消轮询被拒绝
- **THEN** 停止 SHALL 经值渲染链到构建报告，MUST NOT 被降为局部 bytecode fallback 或普通 Java 成功

#### Scenario: Accepted adaptation keeps provenance

- **WHEN** 站点带有已证明的捕获输入并完成适配，分别请求 essential 与完整来源
- **THEN** 两者正文 SHALL 相同；完整来源 SHALL 保留 site/CP 与真实捕获 producer BCI，不能给源码 Cast 虚构 checkcast BCI

#### Scenario: Unsupported conversion remains a refusal

- **WHEN** 工厂要求当前证明边界外的参数/返回转换，且预算可用
- **THEN** 原 `jre_lambda_*` 拒绝 SHALL 保持可见，不得被错误标为资源停止或输出未经证明的 Java

### Requirement: Java 8 List arguments preserve Iterable calls

当选定 Java 8 运行配置中，调用实参的已呈现源类型精确为 `java.util.List`，而被调用方法的 descriptor 要求 `java.lang.Iterable` 时，系统 SHALL 将该标准平台上溯作为安全引用转换证据，保留原调用并生成可由 Java 8 重编译的参数表达式。该转换 MUST 只求值实参一次并保留参数与调用来源；MUST NOT 因该单一关系引入任意类/接口层级推断或泛型兼容性推断。其它引用关系仍按既有证据门槛处理。

#### Scenario: List result reaches an Iterable parameter
- **WHEN** `Arrays.asList(...)` 的结果作为唯一参数传给 `consume(Iterable)`，且无关 foreach 或重载不参与该方法调用
- **THEN** 原/JADX/Jarde 完整类源码 SHALL 均可按 Java 8 重编译；以 `-Xverify:all` 运行时 SHALL 保留一次 `consume` 调用及其输出，且三者逐行一致

#### Scenario: Unproved reference relations remain refused
- **WHEN** 调用实参与目标形参是 `List`/`Iterable` 之外的不同引用类型，且既有证据未证明其安全上溯
- **THEN** 系统 MUST 保留原调用实参生产者、调用 BCI 与拒绝原因，MUST NOT 只凭目标 descriptor 合成可能失败的引用 cast

### Requirement: 嵌套 synchronized 的 return 求值不得越过内层 monitorexit

当方法在嵌套 synchronized 的内层块内 `return expr;` 且字节码在配对内层 `monitorexit` 之前完成 `expr` 求值时，系统 SHALL 以保持求值发生在该 `monitorexit` 之前的方式呈现（return 保留在内层体内，或内层体内 temp 赋值 + 体外 return），SHALL NOT 呈现为内层空体 + 求值外移。

#### Scenario: Thread.holdsLock 判别锚（sync-return-timing 巡查）
- **WHEN** 输入为固定 `NL`（外层 `synchronized(LOCK)`、内层 `synchronized(NL.class)`、`return "n"+o`，`Box.toString` 返回 `Thread.holdsLock(NL.class)?"Y":"N"`，`javac --release 8`）的 class 并恢复
- **THEN** 去注释呈现文本经 `javac --release 8` 编译若成功，运行输出 SHALL 为 `nY`（与原 class 一致）；呈现 SHALL NOT 是内层空 synchronized 体 + return 在内层体外的求值外移形

#### Scenario: 单层同步零回退
- **WHEN** 输入为固定 `SR`（单层 return-in-monitor/跨锁局部）或既有 monitor 巡查 corpus
- **THEN** 渲染与本变更前逐字节一致（`retInside`/`localAcross` 原样恢复；`voidBody` 保持安全拒）

### Requirement: Runtime initialization phase for nonfinal static fields

系统 SHALL 在普通类静态初始化整组的所有成员、类型、有序读写与来源证明通过时，将非final字段的常量RHS保留为运行时声明初始化器，不得仅因RHS为常量表达式而拒绝整组。系统 MUST 保持原字段flags、初始化次序、可见副作用和数组对象身份，并保留物理初始化方法及指令来源。

#### Scenario: Nonfinal constant RHS beside an ordered array initializer
- **WHEN** 非final静态字段以常量初始化，邻近数组字段的元素包含有序调用，完整静态组通过其他证明条件
- **THEN** 系统 SHALL 按原写入顺序呈现完整字段声明初值，重编运行与原程序一致，并不得使非final字段成为ConstantValue常量变量

#### Scenario: Final constant RHS changes runtime initialization phase
- **WHEN** 原字节码的final静态字段没有ConstantValue、在运行时以常量表达式赋值，而声明提升会使其成为常量变量
- **THEN** 系统 MUST 拒绝整组提升并保留原物理初始化方法，不得提前初始化该字段或删除其来源

#### Scenario: Existing whole-group refusal and stop contracts
- **WHEN** 初始化组存在漏写、重复写、未认领效果、前向读、ConstantValue混合、异常边或预算/取消停止
- **THEN** 系统 MUST 沿现有整组拒绝或受限输出契约处理，不得因非final准入改变而提交字段前缀

### Requirement: Single evaluation of a proved popped static-call qualifier

当一段 Java 8 字节码把某个表达式结果丢弃后立即执行静态调用，且恢复层能证明后者的 Java 调用文本可承载该表达式时，生成正文 SHALL 只执行该表达式一次，MUST 保持它在静态调用和后续写入之前的顺序。若不能证明可承载，恢复层 MUST 保留原生产者的独立效果或在拒绝范围及来源中点名它，MUST NOT 同时独立发射又嵌入另一表达式。

#### Scenario: Static field write with a popped expression
- **WHEN** 普通 Java 8 方法先调用有副作用的引用值生产者、丢弃结果，再调用静态 RHS 并写入静态字段
- **THEN** 完整生成类的字段值、生产者及 RHS 调用次数、顺序和异常与原 class SHALL 一致；生产者 MUST 只执行一次

#### Scenario: Source-qualified static call
- **WHEN** 源码通过有副作用的表达式限定静态方法调用，字节码为生产者、丢弃和静态调用
- **THEN** 完整生成类 SHALL 与原 class 同次数执行生产者与目标静态调用，并保留其求值顺序

#### Scenario: Qualifier throws before static call
- **WHEN** 被丢弃表达式在求值时抛异常
- **THEN** 生成代码 SHALL 在静态调用及后续写入之前抛同类异常；目标调用及写入 MUST NOT 已发生

#### Scenario: A qualifier cannot be rendered or attached
- **WHEN** 生产者、其引用类型、静态调用目标或消费关系不足以证明一个可编译且单次求值的限定调用
- **THEN** 恢复层 MUST 保留生产者、丢弃、调用及最终消费者的物理来源与可观察效果，MUST NOT 输出重复调用或不合法的限定调用

#### Scenario: Constant-pool target differs from the qualifier's selectable member
- **WHEN** 合法 JVM 输入中的 `invokestatic` 常量池目标与限定表达式的 Java 类型所选到的方法不同，即使两者同名且签名相同
- **THEN** 恢复层 MUST NOT 以 `qualifier().method()` 改绑到另一个目标；若生产者可独立作为语句，SHALL 先发射该语句并按常量池目标调用，无法证明等价时 SHALL 拒绝并保留目标及限定生产者来源

#### Scenario: Interface static method after a discarded invocation result
- **WHEN** 已验证的 JVM 字节码先丢弃方法调用返回的接口引用，再以 `InterfaceMethodref` 调用接口静态方法
- **THEN** 生成代码 SHALL 先且仅先执行一次生产者，再以接口类型名调用静态方法；MUST NOT 输出 Java 禁止的实例表达式限定接口静态调用

#### Scenario: Ordinary discard remains separate
- **WHEN** 一个返回值调用被丢弃，后面不存在已证明以它为限定符的静态调用
- **THEN** 调用 SHALL 作为一次独立求值或完整拒绝呈现，不得因相邻 `pop` 被漏掉或附到无关调用

#### Scenario: Evidence and bounded refusal
- **WHEN** 调用方请求默认/完整来源，或在限定符生产者与消费链中耗尽正文/来源预算或取消
- **THEN** 两种来源模式 SHALL 有相同正文；成功时保留生产者、丢弃、静态调用及其消费者的真实 BCI，拒绝时来源仍包含延期生产者；停止遵守既有不发布部分结果的契约

### Requirement: 值来源、依赖链、多消费者或绑定接收者证明失败（旧值 store / copy / 依赖链 / 多消费者 / 绑定接收者适配五诊断族）时呈现文本不得可编译出不同行为

当 Java 8 方法的后缀自增/自减旧值 store、copy、依赖链、多消费者或绑定接收者适配的值来源证明失败时，系统 SHALL 将与该未证明值语义绑定的整条语句并入引注区，使呈现文本（去注释后）不可编译、或行为与原 class 一致、或整方法响亮拒绝。

#### Scenario: 自赋陷阱三锚

- **WHEN** 输入为固定 `SA.postSelf`（`i = i++`）、`SD.postSelfDec`（`i = i--`）、`SD.arrSelf`（`a[i] = i++`）与 `FS.compoundSelf`（`i += i++ + 1`）的 Java 8 class 并恢复
- **THEN** 去注释呈现文本经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（5/5/102/11）；否则编译失败或整方法拒绝——不得出现可编译且输出不同（6/4/2/6）的文本

#### Scenario: 现有拒绝与健康形零回退

- **WHEN** 输入为 `SA.postOther`（不可编译 fallback）与语句位 `i++;`/前缀 `++i` 健康形
- **THEN** 现有不可编译 fallback 与健康恢复 SHALL 保持（诊断文本逐字不变）

#### Scenario: 实例字段复合赋值锚点（copy 族触发）

- **WHEN** 输入为固定 `BF`（`this.flags |= 1 << bit` void 与 `BG.ienable2` 值消费形——receiver dup 跨 getfield+putfield，诊断 "the copy at BCI 1 has no proved local assignment"）的 Java 8 class 并恢复
- **THEN** 去注释呈现文本经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（true/false/true/false/3 与 false/2）；否则编译失败或整方法拒绝——不得出现可编译且位操作被静默丢弃的文本

#### Scenario: 字段数组副作用存储锚点（依赖链族触发）

- **WHEN** 输入为固定 `AD`（`this.elems[this.size++] = arg1`——字段数组 dup_x1 副作用下标舞蹈，诊断 "the dependency chain from BCI N to final consumer M is not bounded"）的 Java 8 class 并恢复
- **THEN** 去注释呈现文本经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（`x/y`）；否则编译失败或整方法拒绝——不得出现可编译且存储静默丢弃的文本（`null/null`）

#### Scenario: 实参消费位锚点（链实参与方法实参）

- **WHEN** 输入为固定 `PC`（`sb.append("n").append(t++)` 链实参位与 `list.set(idx++, "X")` 方法实参位）的 Java 8 class 并恢复
- **THEN** 去注释呈现文本（单方法隔离）经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（`n5:6` 与 `1`）；否则编译失败或整方法拒绝——不得出现旧值被吞的可编译文本（`n:6`、`0`）；`return x++` 返回位的整方法响亮拒绝 SHALL 保持

#### Scenario: 多消费者局部锚点（第 4 族触发）

- **WHEN** 输入为固定 `NI`（main 中局部被单表达式消费 4 次，诊断 "the saved producer at BCI N has M consumers, so one local binding cannot prove its execution count"）的 Java 8 class 并恢复
- **THEN** 去注释呈现文本经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（`3/10/5/true`）；否则编译失败或整方法拒绝——不得出现可编译且整条表达式静默丢失的文本（无输出）；2 次消费单调用形（`NJ`）的完整恢复 SHALL 保持

#### Scenario: 匿名类实参引用转换锚点（第 6 族触发）

- **WHEN** 输入为固定 `CP.byAnon`（`Collections.sort(c, new Comparator<User>(){...})`——匿名类作实参，诊断 "the parameter 1 of the invocation at BCI N is declared `T` presents `CP$1` but the invocation requires `T` and this layer has no safe reference conversion evidence"）的 Java 8 class 并恢复
- **THEN** 去注释呈现文本（单方法隔离）经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（`[10, 20, 30]`）；否则编译失败或整方法拒绝——不得出现 sort 调用被静默吞掉的可编译文本（`[30, 10, 20]`）；同类的 `Comparator.comparing(User::getName).thenComparing(User::getAge).reversed()` 全链、`Arrays.sort` lambda 形与 same-run 接口参数位 cast 呈现的完整恢复 SHALL 保持；同族 JDK 构造实参形与平台类型间转换形在拒绝时 MUST 保持不可编译的安全拒形

#### Scenario: 绑定接收者适配锚点（第 5 族触发）

- **WHEN** 输入为固定 `OP.sideEffect`（`o.ifPresent(sb::append)`——绑定接收者为捕获局部，诊断 "adapting this bound receiver would move its null failure from functional-value creation to invocation"）的 Java 8 class 并恢复
- **THEN** 去注释呈现文本（单方法隔离）经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（`[S]/[]`）；否则编译失败或整方法拒绝——不得出现 ifPresent 调用被静默吞掉的可编译文本（`[]/[]`）；绑定到参数的方法引用（`OP.name` 的 `String::trim`）与普通 lambda 的完整恢复 SHALL 保持

#### Scenario: lambda 体二维复合赋值锚点（依赖链族）

- **WHEN** 输入为 `int[][] t` 在 lambda companion 体内执行 `t[0][0] += i` 二维下标复合赋值的 Java 8 class 并恢复
- **THEN** 去注释呈现文本（单方法隔离）经 `javac --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（`6`）；否则编译失败或整方法拒绝——不得出现复合赋值被静默吞掉的可编译文本（`0`）

#### Scenario: 诊断不改

- **WHEN** 值来源证明失败（任一诊断族）
- **THEN** 既有五主族诊断文本（"the value at BCI N is the value local X held at BCI M…"、"the copy at BCI N has no proved local assignment…"、"the dependency chain from BCI N to final consumer M is not bounded…"、"the saved producer at BCI N has M consumers, so one local binding cannot prove its execution count…"、"adapting this bound receiver would move its null failure from functional-value creation to invocation…"）及其既有级联伴随行 SHALL 保持，不发明新拒绝码

### Requirement: Proved discarded call results keep physical sources

系统 SHALL 在普通调用语句已由同次真实字节码证明为返回值丢弃时，将对应pop保留为完整调用语句跨度的derived物理来源。系统 MUST 保持原调用primary、正文、求值次序与准确方法身份，MUST 不为未证对应关系制造来源。

#### Scenario: A successful call is immediately discarded

- **WHEN** 同block中非void调用的准确结果只被紧邻pop消费且不写局部，普通调用语句成功恢复
- **THEN** pop查询返回该调用语句的完整跨度，原调用primary与所有既有来源不变，default/all正文与来源一致

#### Scenario: A discard pairing is not proved

- **WHEN** pop来自另一值、存在额外reader或中间操作，或指令为pop2，未形成上述对应
- **THEN** 系统保持既有恢复或明确拒绝及物理来源，MUST 不把未证指令附到无关调用语句

#### Scenario: A refused call already quotes the discard

- **WHEN** 准确调用呈现被拒绝且既有quote包含对应pop
- **THEN** 系统保持原quote和来源，不另造成功调用或重复求值

#### Scenario: Origin publication stops

- **WHEN** 追加来源或发布正文遇到预算不足或取消
- **THEN** 系统传播既有Stop，MUST 不发布部分正文或来源映射

### Requirement: A proved for latch retains its physical source

恢复 SHALL 为已证明更新和唯一回跳的 for 循环保留隐式末尾 transfer 的准确物理 BCI 与方法身份，并将它作为整个循环语句的派生来源。投影为 for 或把循环组合到单臂分支 MUST NOT 丢失该来源、改变已有正文或放宽结构证明。来源 MUST 由物理控制流与更新证据决定，MUST NOT 通过文本、指令范围填充或猜测缺失 BCI 生成。

#### Scenario: A for projected inside one branch retains its latch

- **WHEN** 已证明单臂分支内的计数循环具有独占更新块，末尾 goto 回到同一自然循环 header，且生成 for 语句
- **THEN** goto 的物理 BCI SHALL 映射到完整 for 语句范围及正确物理方法；PlainOneArmLoops 的 prefixWhile、takenArm、loopAndTail 在 Java 8/23 的 default/all 输出均 MUST 包含 BCI 20，已有所有来源保持有效

#### Scenario: Source retention does not change the executable class

- **WHEN** 双 JDK 的原形与普通单臂对照分别以 default/all 生成完整类
- **THEN** 八份 Jarde 完整源码 SHALL 原样重编且 exit/stdout/stderr 与原 class 逐字一致；正文与 source map 的 profile 恒同性、每个物理成员身份及全部 BCI SHALL 独立验证，运行成功 MUST NOT 代替来源完整性

#### Scenario: A transfer without the exact proof is not invented

- **WHEN** 回跳不是唯一 latch、更新块或更新 BCI 不匹配、terminal 并非准确回到该 header 的 goto/goto_w，或存在不被证明允许的其它边
- **THEN** 恢复 MUST NOT 为其补造循环来源或放宽既有结构接受条件；原有可靠表示、拒绝范围和物理来源 SHALL 保留

#### Scenario: Existing loop controls retain their own origins

- **WHEN** 普通 while、iterator 原形与相邻 CF07 对照被重新恢复
- **THEN** 已有准确来源 SHALL 保持有效，iterator goto@42 SHALL 保持完整；本修复 MUST NOT 用 for 来源规则填补独立 if 汇合或嵌套 else 缺口

#### Scenario: A stopped source proof publishes no partial artifact

- **WHEN** 来源证明达到本 run 的预算、取消或递归停止条件
- **THEN** 恢复 SHALL 传播既有停止，MUST NOT 继续生成或发表部分正文、部分来源，MUST NOT 新增不计费扫描

### Requirement: A proved nonempty if arm retains its join transfer source

系统 SHALL 在已恢复 If 的非空分支末尾存在准确、唯一指向该 If 汇合点的无条件跳转时，将该物理跳转作为完整 If 语句的派生来源保留。来源 MUST 绑定原class字节、物理方法name/descriptor与准确BCI，保持已有正文及来源，不得归到外层循环或分支中普通赋值。

#### Scenario: A nonempty conditional arm closes at its proved join
- **WHEN** counted(II)I 在已恢复循环内的非空then arm通过物理goto@20→27到该If准确汇合点，完整边与唯一arm所有权均已证明
- **THEN** @20以derived来源覆盖完整If语句，condition@14与外层while@30及所有旧来源保留，全部物理BCI可准确查询

#### Scenario: A source addition does not change complete executable source
- **WHEN** 双JDK原class分别以default与all证据profile恢复完整类
- **THEN** 两profile正文与map恒同，完整生成类原样重编运行的exit/stdout/stderr与同JDK原class逐字一致

#### Scenario: An unproved terminal edge gains no invented origin
- **WHEN** 缺少准确汇合点，transfer并非该arm的最后已持有goto，或者出边有错误target、多边、异常或所有权冲突
- **THEN** 系统不得为该transfer添加此If的derived来源，既有结构恢复与保守拒绝按原规则处理

#### Scenario: Other source owners remain independent
- **WHEN** 已有空arm来源、for/while latch来源和嵌套else回跳与本If汇合来源同时存在或缺失
- **THEN** 既有来源保持原归属，本片不凭运行成功宣称未证明的嵌套else回跳已覆盖

#### Scenario: A stopped origin proof publishes no partial artifact
- **WHEN** 新汇合来源证明遇到预算不足或取消
- **THEN** 系统传播既有Stop，MUST 不发布部分正文或部分source map

### Requirement: Implicit straight-tail loop transfers retain physical provenance

当普通 header-tested loop 已满足既有结构恢复与所有权证明，其 body 末尾直线区域的终端正常 goto/goto_w 唯一转至该循环 header，且该 transfer 由循环结构隐式承载时，系统 SHALL 将该物理指令的来源保留在实际循环源码的非空 span 上。该来源 MUST 指向原物理方法及准确 BCI；MUST NOT 改变正文或制造显式控制流，也不能以 structured 标志代替来源覆盖。

#### Scenario: Simple while latch absorbed by loop structure

- **WHEN** `noPrefix(boolean,int)` 的原始 BCI14 为 `goto 6`，已证明的 while body 末尾隐式回至 header6
- **THEN** 生成正文 SHALL 保持现有 while 及条件外 return，BCI14 SHALL 映射到该 while 的实际非空 span；所有已有来源和物理方法身份 SHALL 保留

#### Scenario: Different loop target or explicit transfer

- **WHEN** transfer 指向另一循环、已由显式 break/continue 呈现、处于内层循环，或未满足末尾直线 latch 的准确正常边/所有权条件
- **THEN** 系统 MUST NOT 将其错误地登记为当前循环的隐式回边；已有显式语句来源及准确拒绝 SHALL 保留

#### Scenario: Evidence requests preserve presentation

- **WHEN** 同一物理方法按默认与完整 evidence 请求恢复
- **THEN** 正文与 source map SHALL 一致；新隐式回边来源 MUST 不依赖可选 region/rule/name/read evidence 是否请求

#### Scenario: Source proof interrupted

- **WHEN** 回边来源核验或发射遇预算、取消或既有停止条件
- **THEN** 系统 MUST 遵循既有 Stop 契约，保持停止 outcome 和空正文/source map，不将停止降为普通 shape refusal 或完整成功

### Requirement: Proved reference invocation keeps overload binding

Java 8 调用的实参呈现引用类型与目标参数类型不同、但已证明安全上溯时，系统 SHALL 生成可重编译的实参表达式，并 SHALL 使 Java 源级重载选择与原 Methodref 指向的声明一致。转换 SHALL 只求值实参一次，保留实参与调用的来源。仅有目标 descriptor 而无类型关系证据时，系统 MUST 保留可定位的拒绝，MUST NOT 发明可能引入运行时检查的 cast。

#### Scenario: Known collection upcast selects List overload

- **WHEN** Java 8 类同时有 `call(List<String>)` 与 `call(ArrayList<String>)`，字节码将呈现为 `ArrayList` 的新对象传给前者，且所选运行环境证明 `ArrayList` 是 `List` 的子类型
- **THEN** 完整类源码 SHALL 在 Java 8 下重编译；运行 SHALL 选择 `List` 方法并输出其标记，而非更具体的 `ArrayList` 方法；原实参只构造一次

#### Scenario: Inherited overloads keep their selected declaration

- **WHEN** 同名重载分布在已证明的父类和子类，`ArrayList` 实参的物理调用指向父类的 `List` 声明
- **THEN** 完整源码 SHALL 保留父类声明的源级绑定；重编后的调用与原 class 验证运行结果 SHALL 一致

#### Scenario: Unknown hierarchy does not authorize a cast

- **WHEN** 实参类型和目标引用类型的继承关系在选定输入及受约束的平台事实中均不可证明，或当前可见的同名候选无法确定唯一源级目标
- **THEN** 系统 MUST 拒绝该调用并保留实参生产者、调用 BCI 与拒绝原因；MUST NOT 仅凭 Methodref 的目标参数类型断言安全转换

#### Scenario: Existing null and array choices remain stable

- **WHEN** 同类含 `String`、`List`、`ArrayList` 的 `null` 重载调用，以及 `int[][][]` 到 `Object[][]` 与 `int[][]` 的数组重载调用
- **THEN** 完整源码 SHALL 可重编译，所有输出 SHALL 与原 class 及固定 JADX 的验证运行一致；已证明的 cast SHALL 继续固定各自目标

### Requirement: A proved return-arm loop retains its hidden latch source

系统 SHALL 为已经恢复且循环体末尾由一个条件分支分别返回和回到准确循环头的已证明唯一物理回边保留完整循环语句的派生来源。来源 MUST 绑定原 class 字节、物理方法 name/descriptor 和准确 BCI，保持已有正文与来源。

#### Scenario: The terminal conditional returns or iterates

- **WHEN** lastIndexOf([IIII)I 的循环末尾条件一侧返回，另一侧减小索引并由物理 goto@25→5 回到该循环头，返回边界、唯一自然回边及完整出边均已证明
- **THEN** @25 的 derived 来源覆盖完整 while 语句，既有 condition、If、更新和返回来源保持，全方法物理 BCI 可准确查询

#### Scenario: A transfer belongs to another destination or loop

- **WHEN** 候选不在该末尾分支持有范围、指向其他目标或内层循环、不是末尾无条件跳转、含额外或异常出边、自然环非唯一或不可归约，或者另一侧不能证明为返回
- **THEN** 系统不得增加该循环的回边来源，既有可靠来源与拒绝边界保持

#### Scenario: Complete source remains executable and stable

- **WHEN** 双 JDK 原 class 以 default 和 all 证据配置生成完整 CF07 类，并使用新候选工具重放已接受循环控制
- **THEN** 配置间正文与映射一致，所有旧正文和来源保持；完整生成源码原样重编运行的 exit/stdout/stderr 与同 JDK 原 class 完全一致

#### Scenario: Source coverage does not imply a different loop spelling

- **WHEN** 唯一隐藏回边来源已补齐，生成循环仍以 while 表达原 for
- **THEN** 报告 SHALL 保持准确当前呈现，不因物理 BCI 全覆盖宣称原 for 写法或整个语法单元已追平

#### Scenario: A stopped proof publishes no partial output

- **WHEN** 新回边来源证明遇到预算不足或取消
- **THEN** 系统传播既有 Stop，MUST 不发布部分正文或部分 source map

### Requirement: Special invocations preserve their declared selection

非构造器 `invokespecial` 的恢复 SHALL 保留其非虚调用选择，不得默认为 `this.name` 或普通实例虚调用。当指令引用的类型是当前声明的直接父类，且接收者已证明是方法入口的实例 `this` 时，文本 SHALL 写成 `super.name(...)`。当指令引用的是当前声明的直接父接口，且接收者同样为该 `this` 时，文本 SHALL 写成 `接口类型.super.name(...)`。当前类声明的 private 方法 SHALL 使用实际接收者，不能改成 super。超出这些证据的特殊调用 MUST 保留有来源的缺口。

构造器调用 SHALL 继续使用已证明的 `super(...)`、`this(...)` 或创建表达式，不受本要求的非构造器选择影响。普通 virtual/interface/static 调用 SHALL 保持原调用类别。恢复 MUST NOT 为证明这项选择隐式展开类型闭包或读取其它方法体。

#### Scenario: A superclass override keeps its base implementation

- **WHEN** 父类 `value` 返回 7，子类 `value` 的字节码特殊调用该直接父类实现再加 1
- **THEN** 恢复文本 SHALL 含 `return super.value() + 1`；重编译执行 SHALL 返回 8，不得自递归

#### Scenario: An explicit interface default call keeps its interface

- **WHEN** 同一子类直接实现接口，接口默认 `value` 返回 11，而父类 `value` 返回 7，某方法特殊调用接口实现
- **THEN** 文本 SHALL 含 `接口类型.super.value()`；重编译执行 SHALL 返回 11，不能调用父类或当前类的覆写

#### Scenario: A private call can use another instance

- **WHEN** 当前类的 private 方法分别通过 `this` 和另一个同类参数接收者被特殊调用
- **THEN** 文本 SHALL 保留各自接收者，执行结果及空参数导致的异常与原 class 一致，MUST NOT 把参数接收者改成 super

#### Scenario: Missing target or receiver proof remains visible

- **WHEN** 特殊调用的目标不是当前类已声明的 private 方法、不是有同源声明证明的直接父类/接口，或者 super 调用的接收者不是已证明的入口 this
- **THEN** 文本 SHALL 保留指名调用及所需生产者的缺口，而不是制造一次可能改变调度的 Java 调用

#### Scenario: Argument evaluation and source mapping are retained

- **WHEN** 已证明的 super 调用参数包含一次可计数或抛异常的调用
- **THEN** 恢复文本 SHALL 保持参数求值顺序、次数与异常结果，并保留特殊调用和接收者的物理方法/BCI 来源

#### Scenario: Refused nested calls retain argument producers

- **WHEN** 可被 JVM 接受的特殊调用因缺少目标选择证据被拒绝，而它的实参或接收者含已延期的调用生产者
- **THEN** 无论外层调用作为语句还是返回表达式被拒绝，缺口 SHALL 保留这些生产者的来源，不能只引用外层调用和返回而隐藏实参效果

### Requirement: 无 child report 的成员 family refusal 不阻止同类整数常量名称

当完整 Java 8 类源码请求的 root report 执行为 Complete、成员 family 为 `Absent` 或 `Refused { child: None }`，且 nested enum、nested annotation、anonymous-interface 三个 sibling family 均为 `Absent` 时，系统 SHALL 继续执行已有同类整数常量名称投影。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统处理同类整数常量名称投影及其成员 family 准入
- **THEN** 系统 MUST 满足以下全部约束：

当完整 Java 8 类源码请求的 root report 执行为 Complete、成员 family 为 `Absent` 或 `Refused { child: None }`，且 nested enum、nested annotation、anonymous-interface 三个 sibling family 均为 `Absent` 时，系统 SHALL 继续执行已有同类整数常量名称投影。该例外 MUST NOT 依赖或解析 `Refused.reason`。投影 MUST 继续使用当前 root 的完整物理字段候选与同轮 root method AST，并保持唯一值/名称、词法遮蔽、current-text/full-writer equality、物理 anchors、精确范围、预算和原子发布契约。

#### Scenario: 完整契约 2

- **WHEN** 系统处理同类整数常量名称投影及其成员 family 准入
- **THEN** 系统 MUST 满足以下全部约束：

该规则 MUST 保持 `Refused { child: Some(..) }`、`RefusedPair`、所有 Prepared member-family variants 及任何非 Absent sibling family 对该投影的阻止作用。它 MUST NOT 增加 child/nested source text，亦 MUST NOT 将引用解析到 enclosing/outer/inherited class。


#### Scenario: root self row 与 direct child 同时存在

- **WHEN** frozen `TestSwitchLabels$TestCls.class` 的 `InnerClasses` 同时包含 `TestCls` 相对于 `TestSwitchLabels` 的 self row 和 direct-child `Inner` 相对于 `TestCls` 的 row，root execution Complete，member family 为无 child report 的 Refused，三个 sibling family 均 Absent，root 自身 `CONST_ABC=2748` 与 `CONST_CDE=3294` 为唯一可引用字段
- **THEN** Jarde root 完整源码 SHALL 在 `f1(int)` 中输出 `case CONST_ABC:` 与 `return CONST_CDE;`；member family仍保持 Refused且不因此声称 `Inner` 已装配。`integer_constant_projections` SHALL 对两个名称各给一个精确范围，并分别锚到对应 root 物理字段 identity/index 与 `f1(I)I` 的 switch BCI 1 / return BCI 20；物理 method recovery text仍保留数字 `case 2748` / `return 3294`

#### Scenario: 独立选中的 Inner 仅恢复本类私有常量

- **WHEN** 单 class 输入选择冻结 `TestSwitchLabels$TestCls$Inner.class`，执行完整、成员 family 无 child report 而 Refused、三个 sibling family 均 Absent，唯一可验证的本类整数常量为 `CONST_CDE_PRIVATE=3294`，外层 class 字节不在请求内容中
- **THEN** 组装源码 SHALL 输出 `case CONST_CDE_PRIVATE:` 并继续输出 `return 2748;`；派生名称 SHALL 锚到 Inner 自己的字段 identity/index 与 `f1(I)I` 的 BCI 1，物理方法正文 SHALL 仍保留数字 case/return；系统 MUST NOT 仅凭数值和 InnerClasses 信息输出外层 `CONST_ABC`

#### Scenario: 有 child report 或另一 family claim

- **WHEN** member family为 `Refused { child: Some(..) }`、`RefusedPair` 或任何 Prepared variant，或 nested enum/nested annotation/anonymous-interface任一状态不是 Absent
- **THEN** 本规则 MUST NOT 触发整数名称投影；既有类文本、child report、family状态和所有物理来源继续依照原有对应通道发布

#### Scenario: name/value与完整 writer条件仍适用

- **WHEN** 候选字段有重复名称/重复值、名称被当前方法参数或局部变量遮蔽、方法 AST不完整/非Structured Java/有fallback，或 ordinary writer无法逐字重建当前完整 root text
- **THEN** 对受影响位置 MUST 保留数字或维持既有拒绝/停止；MUST NOT 仅因 member family 是 RefusedNone而越过原有安全检查或输出无效 derived span

#### Scenario: 仅有 outer 同值字段

- **WHEN** root 没有本类唯一的完整 `static final int ConstantValue` 候选，唯一同值字段只在 enclosing/outer/inherited class 中
- **THEN** 系统 MUST NOT 使用 outer/inherited字段名，继续保留数字；本规则不改变独立的 `Inner → outer` 绑定债务

### Requirement: Complete class source projects multiple proved enum switches in one method

当完整 class-source 恢复在同一方法中找到多个 Java 8 enum remap-array switch 站点，且同一 helper 中候选所选的全部不同 table 恰好封闭覆盖其 `<clinit>` 表初始化时，系统 SHALL 对 helper `<clinit>` 进行一次完整联合证明，并继续逐表验证物理 enum 定义及常量映射。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试在完整 class source 的同一方法中投影多个 enum switch 站点
- **THEN** 系统 MUST 满足以下全部约束：

当完整 class-source 恢复在同一方法中找到多个 Java 8 enum remap-array switch 站点，且同一 helper 中候选所选的全部不同 table 恰好封闭覆盖其 `<clinit>` 表初始化时，系统 SHALL 对 helper `<clinit>` 进行一次完整联合证明，并继续逐表验证物理 enum 定义及常量映射。联合证明 MUST 将每条物理指令及 handler 恰好归属一个表初始化组或唯一最终 return；每组 MUST 具有实际 BCI 顺序上的 values/arraylength/int[]/putstatic 结构、逐常量 enum-field/ordinal/int-store 和独立 `NoSuchFieldError` handler。候选之外的额外表、未知操作、额外副作用、缺失或重复映射、或无法精确归属的 CFG/SSA 路径 SHALL 拒绝。联合证明不扩展候选发现或依赖读取。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试在完整 class source 的同一方法中投影多个 enum switch 站点
- **THEN** 系统 MUST 满足以下全部约束：

当所有站点和选中表均证明成功时，系统 SHALL 将所有站点应用于同一份已恢复方法 AST，并作为一个原子结果投影。如果任一站点的证明、grouped AST 发射或预算执行失败/停止，完整方法 SHALL 保留原整数 table switch；输出 MUST NOT 只投影该方法内的部分站点。系统 MUST 保持每个站点的 selector、case 映射、求值顺序、null 行为和命中分支副作用。


#### Scenario: Two independently mapped enum selectors

- **WHEN** 一个完整 Java 8 方法先对 `Count` enum switch、再对 `Animal` enum switch，且两张 helper table 的映射都分别得到证明
- **THEN** 完整 class source SHALL 输出两个 enum selector 及其映射标签，完整源码族 SHALL 可由 `javac --release 8` 编译，并在 `java -Xverify:all` 下对所有测试值和 null selector 与原 class 行为一致

#### Scenario: Closed shared helper initialization

- **WHEN** 一个 helper `<clinit>` 连续初始化同一方法候选引用的多张 enum 表，每个初始化组均符合已证明的 javac remap-array 形状
- **THEN** 一次完整联合扫描 SHALL 为每张表分别生成映射，且所有物理指令、独立 handler 与唯一 return 均恰好归属一个组

#### Scenario: One site in the method cannot be proved

- **WHEN** 一个方法有多个 enum switch 站点，但其中一张 table 或 enum 映射缺失、歧义或未获证明
- **THEN** 整个方法 SHALL 保留整数 table selector 和整数 case 标签，且证明报告 SHALL 保留该站点的拒绝原因

#### Scenario: Shared helper has an unselected table or unknown operation

- **WHEN** 同一 helper `<clinit>` 还初始化候选未选的表，或包含不能归属任一选中表的操作
- **THEN** 联合证明 SHALL 拒绝整个同方法投影，且不得根据字段名、声明顺序或遗漏操作推断映射

#### Scenario: Grouped emission stops

- **WHEN** grouped AST 匹配、输出预算或取消在检查部分站点后停止
- **THEN** 方法 MUST NOT 发布任何 enum 标签编辑，且每个候选的证明或停止结果 SHALL 可审计

### Requirement: 完整类中经证明的断言应写成 Java 8 assert

当一个类的断言状态开关、初始化和所有使用均有完整且一致的物理证据，并且每个被投影的条件与消息的求值路径等价时，完整类源码 SHALL 将整组条件抛错写成 Java 8 `assert` 语句。源码 SHALL 只保留一次条件求值、仅在启用断言且条件为假时求值消息并抛出等价的 `AssertionError`；由 Java 编译器重建的合成开关不得同时作为显式源码字段或赋值输出。

#### Scenario: 一条带消息的断言
- **WHEN** 原类的唯一开关来自当前类的断言状态，唯一使用保护 `assert guard(ok) : detail()` 的两个调用，且证据完整
- **THEN** 完整类源码含该 `assert` 语句，不含显式合成开关声明或赋值；原类与重编源码在 `-ea`、`-da` 下的返回、调用次数、消息和异常行为一致

#### Scenario: 多条断言共用开关
- **WHEN** 同一个已证开关被两个以上已证断言使用
- **THEN** 完整类源码 SHALL 整组投影且只让编译器重建一个开关；任一使用未证明时 SHALL 不发布部分投影

#### Scenario: 无消息断言
- **WHEN** 已证失败分支构造的是没有消息的断言错误
- **THEN** 源码 SHALL 写 `assert condition;`，并在启用与禁用模式下保留失败、跳过与求值次数

### Requirement: 未证明的断言形状不得按源级断言改写

系统 MUST 以实际类字节、成员身份、数据流及控制流作决定；字段名、合成标志或 `AssertionError` 出现本身均不得视为断言证明。初始化状态来源、值、额外读写、条件或消息的求值路径、异常边或重编生成的开关身份不能证明等价时，系统 MUST 保留已有忠实的显式输出或明确拒绝，不得写源级 `assert`。

#### Scenario: 状态来源改为其他类
- **WHEN** 唯一初始化读取其他类的 `desiredAssertionStatus()`，而当前类与该类在选择性启停下的状态不同
- **THEN** 不输出源级 `assert`，重编输出 SHALL 维持原类选择性启停的行为

#### Scenario: 开关写入值并非标准布尔取反
- **WHEN** 验证器接受的类在初始化分支中写入非 0/1 整数，并依 JVM 布尔字段窄化产生与标准断言开关不同的值
- **THEN** 不输出源级 `assert`，保留原开关语义或明确拒绝

#### Scenario: 开关有额外读取或写入
- **WHEN** 已识别开关还有未证明的使用，或另一路可达写入
- **THEN** 完整类源码不得只投影已识别的一部分，也不得删除该物理字段或赋值

### Requirement: 断言投影保留物理证据并原子发布

投影只作用于完整类源码；独立方法恢复、物理字段与方法身份、原属性和原恢复报告 MUST 保持可查询。输入读取、跨成员证明、来源及输出 MUST 遵守已有预算和取消合同；停止或任何证明失败 MUST NOT 发布半个断言组、孤立字段引用或半个类初始化器。必要与详细证据请求的正文 MUST 相同。

#### Scenario: 物理报告与来源
- **WHEN** 完整类源码成功写出 `assert`
- **THEN** 原字段、`<clinit>`、方法与相关 BCI 仍可通过物理报告追溯，独立方法报告仍呈现其原始分派

#### Scenario: 预算或取消打断投影
- **WHEN** 类级证明或二次发射在预算耗尽或取消时停止
- **THEN** 请求报告既有停止原因，不发布缺字段、缺方法或部分替换后的类源码

### Requirement: Complete class source projects only reconstructible bridge forwards

系统 SHALL 仅在桥接方法被完整证明为保留的源级覆写之纯转发，且当前类的已解析继承契约要求该擦除签名、Java 8 编译会重新生成等价桥接调用时，将该方法从完整类的 Java 声明中投影掉。物理方法表、桥接 flags、原方法恢复结果、转发目标与投影归属 MUST 保留供审计；完整类源码 MUST NOT 同时声明仅返回类型不同的同名同参方法。

#### Scenario: Generic interface override has a compiler bridge
- **WHEN** Java 8 类实现已解析的泛型接口，以 `String get()` 覆写接口的擦除签名 `Object get()`，其原 class 还声明一个只调用该覆写的 `ACC_BRIDGE|ACC_SYNTHETIC Object get()`
- **THEN** 恢复的完整 Java 类 SHALL 编译并由 javac 重新生成可调用的 `get()Object`；对直接调用、接口擦除调用及零引用执行路径的结果 SHALL 与原 class 一致，桥接方法的物理报告仍可定位

#### Scenario: Bridge carries an independent effect
- **WHEN** 标记为桥接的方法在转发前写字段、执行额外调用或含未证明的转换
- **THEN** 系统 MUST 拒绝把它当作可重建桥接声明投影，MUST 保留效果、原方法身份与拒绝原因，MUST NOT 仅改 Java 方法名并声称保留原擦除签名的调用

#### Scenario: No inherited erased method requires regeneration
- **WHEN** 方法即使带桥接标志且与另一个方法同名同参，已解析的父类或接口中仍没有需要 javac 重新生成的擦除签名
- **THEN** 系统 MUST 拒绝投影该方法；以原签名调用它的能力 MUST NOT 被静默删除

### Requirement: Bridge projection remains proof-bound and atomic

桥接投影 SHALL 由同一次成员恢复的结构化桥接结论和按预算取得的类级继承事实决定，MUST NOT 反解析已发射的 Java 文本、凭 `ACC_BRIDGE` 单独判断或二次恢复方法体。缺失目标、歧义身份、未知继承关系、不可证明的返回类型关系或未呈现效果时 MUST 保守拒绝。正文、物理成员与证据状态 SHALL 遵守既有预算、取消和选择契约。

#### Scenario: Evidence selection does not alter class source
- **WHEN** 相同 class 分别请求 essential 与完整证据，且纯转发和继承需求均可证明
- **THEN** 两次完整类正文 SHALL 相同；完整证据 SHALL 指出原桥接成员、源级覆写和真实调用 BCI，MUST NOT 伪造源代码中不存在的显式桥接方法

#### Scenario: Projection cannot be committed
- **WHEN** 继承读取、证明遍历、来源或输出预算耗尽，或请求被取消
- **THEN** 系统 SHALL 按既有停止契约响应，MUST NOT 发布已删桥接声明却缺少相应覆写或投影证据的半成品完整类

### Requirement: Direct same-package override annotation projection

对 Java 8 类源码请求，系统 SHALL 仅在准确选定的同一制品直接普通父类及完整成员事实证明子类非合成实例方法确实覆写一个同包可见、非 private/static/final、同名同描述符的父类实例方法时，在子类方法声明前写 `@Override`。该提示 SHALL 作为推导的源码投影，不得冒充 class 文件原有注解或改变物理方法身份；证明不完整时 SHALL 保留原方法声明而不写该提示。

#### Scenario: Same-package direct override

- **WHEN** 同包子类直接继承同一 jar 内选定的普通父类，完整方法表中唯一父方法和子方法同名同描述符，且父方法可覆写
- **THEN** 子类完整类源码在该方法前包含一次 `@Override`，Java 8 重编及运行与原 class 一致

#### Scenario: Private parent name collision

- **WHEN** 直接父类的同名同描述符方法为 private
- **THEN** 子类方法不带 `@Override`，其方法体和物理声明保持原样

#### Scenario: Package-private parent in another package

- **WHEN** 子类位于不同包，而直接父类同名同描述符方法仅为包私有
- **THEN** 子类方法不带 `@Override`，完整源码仍可在 Java 8 下重编

#### Scenario: Incomplete or unsupported relationship

- **WHEN** 父类缺失、定义歧义、成员表不完整、方法为 static/bridge/synthetic、签名关系不在首片证明范围内，或请求预算/取消终止
- **THEN** 系统 SHALL 不凭方法名称写 `@Override`；请求停止时 SHALL 遵循既有停止与输出原子性规则

### Requirement: Proven array traversal is presented as Java 8 enhanced for

当已恢复循环的数组遍历、元素绑定和所有可观察转移均被完整证明与 Java 8 增强 `for` 等价时，系统 SHALL 呈现 `for (元素类型 元素名 : 数组表达式)`。呈现 SHALL 保持数组表达式求值次数、元素访问顺序与类型、循环体、异常和 `break`／`continue` 的效果；系统 MUST NOT 因源码形态投影删除另有用途的索引或数组操作。等价性不成立或证据不足时，系统 SHALL 保留已可用的普通循环或既有保守引用，MUST NOT 生成看似合法但语义改变的增强 `for`。

#### Scenario: Primitive and reference arrays

- **WHEN** `int[]` 或 `Object[]` 的循环从索引零开始，逐次加一，以同一数组的长度为上界，并在每轮绑定同一数组的当前元素，索引及长度缓存没有其它可观察用途
- **THEN** 完整类 SHALL 输出 Java 8 增强 `for`；重编译后的空数组、多元素数组和数组元素相关调用与原 class 的值、副作用及异常顺序一致

#### Scenario: Container expression runs once

- **WHEN** 数组由有副作用、返回 null 或抛异常的表达式取得，原循环只求值该表达式一次
- **THEN** 增强 `for` 的数组表达式 SHALL 只求值一次；null 与抛错路径 SHALL 保留已发生的调用及其异常类型

#### Scenario: Index remains observable

- **WHEN** 索引在元素读取、循环测试和单次递增以外仍有消费，包括退出后使用或循环体内使用
- **THEN** 系统 MUST NOT 输出会移除该消费的增强 `for`；若该循环已恢复为普通 Java，其重编译执行 SHALL 保持原 class 的结果，否则 SHALL 保留可定位的保守引用与未恢复状态

#### Scenario: Length and element refer to different arrays

- **WHEN** 循环以数组 A 的长度作界，但读取数组 B 的元素
- **THEN** 系统 MUST NOT 将循环折叠为遍历 A 或 B 的增强 `for`；若输出普通 Java，B 较短时 SHALL 在原位置抛数组越界异常，否则 SHALL 保留可定位的保守引用与未恢复状态

#### Scenario: Transfer or element conversion cannot be proved

- **WHEN** `continue`、标签、异常处理边界、元素赋值转换或额外作用使增强 `for` 的执行路径不能被完整证明
- **THEN** 系统 SHALL 保持原有普通循环或保守引用，且输出的来源和拒绝原因 SHALL 可定位相关字节码

### Requirement: Iterable enhanced for requires source-valid type and iterator semantics

系统 SHALL 只在容器表达式可被 Java 8 编译为 `Iterable` 增强 `for`，且 `iterator()`、`hasNext()`、`next()`、元素转换与所有退出边被证明等价时呈现该语法；系统 MUST NOT 仅因方法名相同或推断类型可改写就把手写迭代循环当成增强 `for`。证据不足时 SHALL 保留可执行的迭代循环。

#### Scenario: Iterable with a proved element binding

- **WHEN** 容器的源类型和元素绑定／必要的循环体内显式 cast 可完整证明为合法 Java 8 增强 `for`，其迭代器没有额外消费者、更新或副作用
- **THEN** 呈现的完整类 SHALL 重编译，且原 class 与呈现类在空序列、多元素、null 容器及 `iterator()`／`hasNext()`／`next()` 抛错路径上的值、调用次数和异常顺序一致

#### Scenario: Raw Iterable keeps the element cast

- **WHEN** 容器只能以原始 `Iterable` 源类型呈现，但原循环的 `next()` 结果随后有可证明的元素强制转换
- **THEN** 系统 SHALL 仅在可保留该转换的位置与异常效果时，使用合法的 `Object` 增强 `for` 元素绑定并在循环体保留该转换；MUST NOT 把原始 `Iterable` 的元素直接声明成较窄类型

#### Scenario: Method named iterator without Iterable

- **WHEN** 容器只提供名为 `iterator()` 的方法但其源类型不实现 `Iterable`
- **THEN** 系统 MUST NOT 输出该容器的增强 `for`；保留普通迭代循环或保守引用

#### Scenario: Next is protected by a different handler

- **WHEN** 原循环的 `next()` 位于 `try` 保护范围，而 `hasNext()`／循环测试不在同一保护范围
- **THEN** 系统 MUST NOT 把 `next()` 移到增强 `for` 的隐式取值位置；只有能保持原异常处理效果的普通循环才可作为可执行源码，否则 SHALL 保留可定位的保守引用

#### Scenario: Body effect occurs before next

- **WHEN** 每轮循环在调用 `next()` 之前还执行可观察的调用、写入或可能抛错的操作
- **THEN** 系统 MUST NOT 以增强 `for` 提前调用 `next()`，并 SHALL 保留该操作与取值、转换的原有顺序

#### Scenario: Cast and body effect have distinct failure order

- **WHEN** `next()` 的结果先经过显式元素 cast，随后才有体内副作用，且 cast 可能抛 `ClassCastException`
- **THEN** 任何增强 `for` 投影 SHALL 保持 cast 先于副作用；错误元素路径的调用次数和异常类型 SHALL 与原 class 相同

### Requirement: Enhanced for projection preserves bounded evidence

增强 `for` 投影 SHALL 遵守既有预算、取消、来源与报告契约，且默认／完整来源请求的正文 SHALL 一致。不能完成证明时 MUST NOT 部分隐藏原循环指令或伪造已认领的来源。

#### Scenario: Projection is refused within a budget

- **WHEN** 候选循环的证明超出工作、深度或取消界限
- **THEN** 系统 SHALL 按既有停止或保守输出契约返回，保留必要的原始指令来源，不发布半折叠的增强 `for`

#### Scenario: Source selection changes metadata only

- **WHEN** 同一已证明循环分别请求默认与完整来源，且预算足够
- **THEN** Java 正文 SHALL 相同；完整来源 SHALL 包含被投影的数组捕获、长度、索引、元素读取和更新的真实位置，默认请求无需发布来源表

### Requirement: Complete class source projects proved enum switch labels

当 Java 8 完整类源码请求的同一运行环境证明枚举分派表的真实定义、初始化写入、枚举常量对象的唯一身份、连续 ordinal、`values()` 数组来源与使用点一致时，系统 SHALL 将对应整数分派呈现为枚举 selector 与常量 `case`。投影 MUST 依据真实表写入而非合成字段名、枚举声明顺序或整数 case 顺序；物理类、方法、表字段和原恢复报告 MUST 保持可审计。

#### Scenario: Ordinary compiler map

- **WHEN** 分派方法读取已解析的表，表初始化把 `RED.ordinal()` 写为 1、把 `BLUE.ordinal()` 写为 2，且两项正是该 switch 使用的 case 键
- **THEN** 完整类源码 SHALL 写出 `switch` 的 `RED` 和 `BLUE` 标签，重新编译的返回值、调用次数与 trace SHALL 与原 class 相同

#### Scenario: Valid map values are swapped

- **WHEN** 同一合法 class 仅把表的两条整数写入交换，原 switch 方法及字段名不变，JVM 验证执行将 RED/BLUE 的结果交换
- **THEN** 输出标签 SHALL 随真实写入交换，重新编译后也 SHALL 交换结果；MUST NOT 保持原常量名顺序而产生错误程序

#### Scenario: Aliased enum fields

- **WHEN** 一个 JVM verifier-valid enum 的两个 `ACC_ENUM` 字段指向同一对象，导致 helper 对同一 runtime ordinal 的先后写入相互覆盖
- **THEN** 系统 MUST 拒绝标签投影并保留整数分派；常量字段名、flags、`values()` 签名或 helper 映射本身都不能替代对 enum `<clinit>` 对象身份与 `(String,int)` 构造器 ordinal 转发的证明

#### Scenario: Irregular enum values array

- **WHEN** 一个 verifier-valid enum 保留正常常量字段与构造器，但其数组工厂返回 null、长度不足的数组、元素顺序改变，或公开 `values()` 有额外调用/返回另一数组
- **THEN** 系统 MUST 拒绝标签投影并保留整数分派；必须证明 `<clinit>` 实际调用的数组工厂、所发布数组与公开 `values()` 的完整路径，不能仅凭其签名、字段名或传入但未使用的方法 IR 放行

#### Scenario: Null selector and selected-arm effects

- **WHEN** selector 为 null，或各 case 调用有不同的副作用
- **THEN** 投影源码 SHALL 保持 null 路径的异常类别和发生前的副作用，并只执行命中 case 的调用一次

### Requirement: Enum label projection is bounded and refuses unknown maps

跨类映射和 enum 常量身份的查找、证明和源码发布 SHALL 遵守现有环境选择、预算、取消与证据契约。无法证明的映射或对象身份 MUST NOT 被猜成枚举标签；已有整数分派可独立证明时 SHALL 保留它和真实来源，不能因标签投影失败而丢失已恢复的 switch。

#### Scenario: Missing or ambiguous dependencies

- **WHEN** 表定义、枚举类或任一已用 case 对应的常量在所选环境中缺失、歧义或无法证明唯一
- **THEN** 系统 MUST 拒绝枚举标签投影，并报告缺少哪一项证据；MUST NOT 依据 `$SwitchMap` 名称或未选定的外部类猜测

#### Scenario: Mutable or irregular table

- **WHEN** 表的初始化包含额外效果、重复/遗漏写入、非唯一键、未覆盖的控制路径，或该表还被当前可见代码改写
- **THEN** 系统 MUST 拒绝将该表当作固定 enum-to-int 映射；未证明的处理器边也 MUST 保留在拒绝范围内

#### Scenario: Budget or cancellation during cross-class proof

- **WHEN** 依赖读取、证明、来源记录或输出在预算耗尽或取消时停止
- **THEN** 系统 SHALL 按现有停止契约响应，MUST NOT 发布一部分已换成枚举标签、另一部分仍依赖未证明表的半成品完整类；essential 与 all 的成功正文 SHALL 相同

#### Scenario: Independent method recovery

- **WHEN** 调用方只请求单方法恢复，而不经过本项完整类的跨类投影阶段
- **THEN** 该方法 SHALL 继续呈现原有已证明的整数表读及整数 case，MUST NOT 声称已经恢复常量标签

### Requirement: 已证明的词法外层 super 方法调用

在已完整装配的命名非静态成员家族中，系统 SHALL 仅当静态合成桥的完整方法体、桥内准确分派目标、每个调用点的捕获接收者和可见使用闭包均可证明时，把该桥调用呈现为 Java 8 合法的 `Outer.super.method(args)`。投影 MUST 保持执行次数、参数与接收者求值顺序、异常覆盖以及与成员自身 `this.method()` 不同的目标分派。证明不全时 MUST 保留物理桥与调用来源并拒绝完整家族投影，不能以同名普通虚调用替代。

桥内 `MethodRef` 的 descriptor 只证明字节码目标，不证明重新编译的 Java 8 调用仍绑定该目标。投影前系统 MUST 核对选定父类及相关继承声明中的同名候选、泛型签名和调用所需的 checked exceptions；无法证明生成源码的绑定和编译合法性时 MUST 拒绝，而不能仅凭原 class 可执行就删除桥。

#### Scenario: 与成员自身调用目标不同

- **WHEN** Outer 直接继承的 Base、Outer 覆写和 Member 继承的 MemberBase 分别提供可辨返回值，而桥内 `invokespecial` 精确调用 Base 方法，成员调用点实参是被捕获的 Outer
- **THEN** 家族源码 SHALL 写 `Outer.super.value()`，成员自己的调用 SHALL 保持 `this.value()` 或等价动态分派；Java 8 重编和执行结果 SHALL 与原 class 一致

#### Scenario: 同类型普通参数不能投影

- **WHEN** 桥调用接收者来自与 Outer 同类型的显式 `other` 或另一个实例，而非经捕获字段证明的词法外层实例
- **THEN** 系统 MUST NOT 写 `Outer.super`，也 MUST NOT 省略仍被该调用使用的 helper；输出 SHALL 明确拒绝该桥投影并保留调用点

#### Scenario: 桥体目标或完成关系不同

- **WHEN** 桥内存在额外效果、另一个返回/异常出口、不同父类或接口目标、参数重排，或处理器覆盖与投影语句不等价
- **THEN** 系统 MUST NOT 把桥视为本要求的词法 super；必须保留可定位的物理方法/调用来源和拒绝原因

#### Scenario: 使用闭包不完整

- **WHEN** 桥在已选输入中还有未被改写的调用者、method handle/bootstrap 引用、未解析的使用位置，或读取预算/取消令检查未完成
- **THEN** 系统 MUST NOT 从家族文本删除桥，完整家族投影 SHALL 保守拒绝；不得因已见的一个成功调用点宣称所有使用都已处理

#### Scenario: 源级重载或泛型绑定不明

- **WHEN** 桥的准确字节码目标已证明，但所选父类/继承链中还有同名候选、相关 `Signature` 改变源级参数化，或生成实参的转换可能改变重载选择
- **THEN** 系统 MUST 先证明 `Outer.super.method(args)` 在 Java 8 下仍选中桥内准确目标及参数求值；证明不了时 SHALL 保留物理家族文本并说明拒绝，不能把桥体证明等同于源级绑定证明

#### Scenario: checked exception 表面不明

- **WHEN** 目标方法声明的异常可能要求调用处有 Java 源码 `catch` 或 `throws`，而已发射的成员方法无法证明满足该要求
- **THEN** 系统 MUST NOT 发布省略桥的家族源码；即使原字节码能通过 verifier，也不能宣称生成源码可重编

### Requirement: Proven Java 8 platform collection loops use enhanced for

对源类型可确定为 Java 8 平台 `java.util.List` 或 `java.util.Collection`、且迭代行为与 Java 8 增强 `for` 完全等价的循环，系统 SHALL 呈现增强 `for`；系统 MUST 保持容器求值次数、元素转换、循环转移、异常处理及来源。仅有同名 `iterator()` 或缺少源类型/执行证明时，系统 MUST NOT 输出增强 `for`，而 SHALL 保留已可用的普通循环或可定位的保守引用。

#### Scenario: List and Collection with and without debug information

- **WHEN** Java 8 class 的 `List` 或 `Collection` 参数产生自身接口 owner 的 `iterator()` 调用，iterator 仅由匹配的 `hasNext()`/`next()` 消费，取值是每轮首个可观察动作，而且相关调用的异常处理范围一致
- **THEN** 无论 class 有无调试局部变量表，完整类 SHALL 输出可用 `javac --release 8` 重编的增强 `for`，并在空、多元素、null 与异常路径上保持原 class 的值、调用次数和异常顺序

#### Scenario: Raw type keeps explicit element cast

- **WHEN** `List` 或 `Collection` 只能以原始源码类型呈现，原循环在 `next()` 后以显式 cast 取得较窄元素类型
- **THEN** 增强 `for` SHALL 使用可编译的 `Object` 元素绑定，且 SHALL 在循环体原位置保留 cast；坏元素的 `ClassCastException` 与其前后副作用次序 SHALL 与原 class 相同

#### Scenario: Other owners and extra consumers

- **WHEN** `iterator()` 的 owner 是用户自定义子接口、仅有同名方法的非 `Iterable` 类型，或 iterator/元素另有消费者、逃逸、前置效果或不一致的异常处理范围
- **THEN** 系统 MUST NOT 据本平台规则把循环输出为增强 `for`；已恢复的普通循环或保守引用 SHALL 保留，且停止、来源及默认/完整证据正文契约 SHALL 不变

### Requirement: Wrapped array element binding preserves evaluation order

当数组计数循环已被证明与 Java 8 增强 `for` 等价，且当前元素读取位于循环体表达式的子树时，系统 SHALL 仅在把该读取移至每轮隐式元素绑定不会跨越任何可观察操作、异常处理边界或另一次元素读取时输出增强 `for`。系统 MUST 保持元素值、数组更新、调用及异常的原有顺序；证据不足时 SHALL 保留原有可执行计数循环或可定位的保守引用。

#### Scenario: Array element precedes a call

- **WHEN** 每轮首条体语句中唯一的 `array[i]` 读取先于同一表达式中的调用，索引仅用于循环测试、递增和该读取，数组和长度身份已证明
- **THEN** 系统 SHALL 将该元素绑定为增强 `for` 的变量，并在循环体保留读取之后的调用；完整类 Java 8 重编执行 SHALL 与原 class 的结果和调用轨迹相同

#### Scenario: Call or array mutation precedes element read

- **WHEN** 每轮在 `array[i]` 读取之前执行调用、写入或其它可观察操作，包括调用实参从左到右求值和前置循环体语句
- **THEN** 系统 MUST NOT 将该读取提前至增强 `for` 的隐式元素绑定；在调用修改该数组时，输出 SHALL 保留原 class 所读到的更新后元素

#### Scenario: Two reads of one element around mutation

- **WHEN** 同一轮对 `array[i]` 有两次读取且两次之间可能修改数组
- **THEN** 系统 MUST NOT 将两次读取合并为一个增强 `for` 绑定；输出 SHALL 保留两次各自的读取时点

#### Scenario: Null and throwing paths

- **WHEN** 容器为 null，或元素读取之后的调用抛出异常
- **THEN** 任何增强 `for` 投影 SHALL 保持此前已发生的副作用、异常类型和传播路径；不能证明时 SHALL 保留原普通循环

#### Scenario: Source and bounded refusal

- **WHEN** 表达式子树的来源、处理器边界、唯一消费或预算不能被完整确认
- **THEN** 系统 MUST NOT 部分隐藏旧读取或发布无来源的增强 `for`，且 SHALL 按既有停止／保守输出契约保留真实字节码位置

### Requirement: Proved ordered static field initializer projection for ordinary classes

对 Java 8 普通类源码请求，系统 SHALL 仅在同轮完整 `<clinit>()V` 候选证明全部运行时静态字段各有唯一、有序且可呈现的赋值，RHS 字段读取与副作用次序在声明处保持原样时，将整组赋值投影为对应字段声明初值并省去该 `<clinit>` 的源码正文。实例字段和构造器 SHALL 保持原有位置与语义；任何证明失败或停止 SHALL 不发布部分字段初值投影。

#### Scenario: Ordered dependency chain

- **WHEN** 普通类的唯一完整 `<clinit>` 依次写入 `trace`、`a`、`b`、`c`、`result`，每次 RHS 只读取已按原顺序初始化的同类字段，且没有额外顶层效果
- **THEN** 完整类源码以相同顺序在这五个静态字段声明处写初值，Java 8 重编及验证运行同原 class 一致

#### Scenario: Instance initialization must remain in constructor

- **WHEN** 普通类构造器先调用方法写实例状态，再以读取该状态的方法结果赋给实例字段
- **THEN** 该赋值 SHALL 仍在构造器内，不得被本静态组投影移动到实例字段声明

#### Scenario: Incomplete or reorder-unsafe group

- **WHEN** 静态字段写入缺失或重复、存在额外顶层效果、ConstantValue 阶段冲突、前向读取、异常边、缺失或歧义 `<clinit>`、成员事实不完整，或 RHS 字段身份不可证明
- **THEN** 系统 SHALL 保留原字段声明和静态块，不发布该组的任何前缀投影

#### Scenario: Budget stop

- **WHEN** 整组证明或表达式发射被预算或取消停止
- **THEN** 系统 SHALL 依既有停止规则报告，并保持最终源码中这组静态字段未被部分改写

### Requirement: Proved enum constants preserve bounded integer constructor arguments

完整 Java 8 enum 类源码投影 SHALL 保留每个 enum 常量的已证明 int 构造实参，包括整数 literal、一次 `int` 静态字段读取，以及该读取与一个整数 literal 的直接加法表达式。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试恢复 enum 常量的整数构造实参
- **THEN** 系统 MUST 满足以下全部约束：

完整 Java 8 enum 类源码投影 SHALL 保留每个 enum 常量的已证明 int 构造实参，包括整数 literal、一次 `int` 静态字段读取，以及该读取与一个整数 literal 的直接加法表达式。静态字段的属主、字段名、类型、实参顺序及求值位置 SHALL 与同次类源码运行读取的物理引用和指令证据一致；系统 MUST NOT 把静态字段读折叠成常量或改变其求值次数。该实参 grammar MUST 拒绝方法调用、存储、分支、额外或重复字段读取及未声明支持的算术。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试恢复 enum 常量的整数构造实参
- **THEN** 系统 MUST 满足以下全部约束：

静态字段叶 SHALL 仅在选定环境中唯一解析到完整 Java 8 顶层、同包可访问的 class facts，并在唯一匹配的字段表项上证明 descriptor 为 `I`、`static`、非 `final` 且非 synthetic 时进入投影。系统 MUST 拒绝同枚举 owner、跨包 owner、含 `$` 的二进制 owner、private/protected、synthetic 或 interface/annotation owner、带 `EnclosingMethod` 或声明自身为 member 的 owner class attributes、字段缺失或歧义，以及依赖读取不完整的情况。source spelling SHALL 使用同包短类型名；若 enum 的完整 `InnerClasses` facts 存在遮蔽该短名的 member type，则 MUST 拒绝。预算或取消停止必须保持为 stopped，不得转为正常 refusal 或部分投影。


#### Scenario: One integer static field and field-plus-literal arguments
- **WHEN** 一个 Java 8 enum 的完整常量初始化前缀在 constructor call 处依次传递 `Ints.THREE` 与 `Ints.THREE + 1`，且所有表达式都由该次 class-source 读取中的精确字段引用、int literal 和加法指令证明
- **THEN** 完整 enum 声明 SHALL 输出 `FIELD(Ints.THREE)` 和 `EXPR(Ints.THREE + 1)`，并且重编译后的常量值、顺序和可观察初始化行为 SHALL 与原 class 一致

#### Scenario: Existing literal arguments remain supported
- **WHEN** 所有 enum 常量都以现有已证明的 int literal grammar 调用唯一受支持的 enum constructor，且其余整组证明完整
- **THEN** class-source SHALL 继续将完整有序常量组投影为 enum constants，输出的 literal 值和构造器字段行为 SHALL 与原 class 一致

#### Scenario: Unsupported integer argument rejects the whole group
- **WHEN** 任一常量参数包含方法调用、存储、分支、多次静态读取、未支持算术，或不能绑定到唯一 constructor call 和字段写
- **THEN** 系统 MUST NOT 投影该 enum 的部分常量组；它 SHALL 保留现有 fallback/markers 和可审计的物理成员事实

### Requirement: Enum constant projection remains atomic across the full proof

受限 int 实参 SHALL 仅在完整常量组证书成立时进入 Java enum 声明。该证书 MUST 覆盖物理常量字段和 field-table 次序、每次初始化构造调用与目标字段写入、初始化序列剩余部分、值数组工厂、`values()`、`valueOf()`、constructor 行为以及隐藏成员 use census。预算、取消或任一不完整/歧义证据 MUST NOT 发布部分 enum projection；未证明的 initializer suffix 和其他成员效果 MUST 保留或拒绝。

#### Scenario: One constant argument cannot be proved
- **WHEN** 一个多常量 enum 只有部分实参符合受限 grammar，或一个 constructor call、目标字段写、数组发布/use census 证据不完整
- **THEN** 系统 MUST 拒绝整组 enum constant projection，MUST NOT 把已通过的常量从普通字段中单独挑出

#### Scenario: Static field class initialization remains observable
- **WHEN** 一个已证明的实参通过静态字段读取触发其属主类的初始化，且读取前后存在可观察的初始化效果
- **THEN** 输出 SHALL 在对应常量构造实参位置保留该静态字段读取一次，不得预先求值、搬动求值位置或将其替换成缓存 literal

#### Scenario: Static field source metadata is not safe to emit
- **WHEN** 字段为 `final`、不可访问、字段目标缺失或重复、owner 位于其他 package/自身 enum/未证明的 binary member name，或所选环境不能唯一解析 owner
- **THEN** 完整 enum 常量组 MUST 整体拒绝；系统 MUST 保留普通物理字段及 initializer fallback，不得猜测 owner 或字段值

#### Scenario: Dependency read stops
- **WHEN** 选定环境对外部字段 owner 的解析或完整字段表读取因预算或取消停止
- **THEN** enum proof SHALL 保持 stopped，且 MUST NOT 发射任何该组常量

#### Scenario: Out-of-grammar varargs and general constructor expressions remain excluded
- **WHEN** enum 常量实参涉及 `String...`/数组参数、其他算术或方法调用
- **THEN** 本要求 SHALL NOT 证明或发射该组常量；initializer prefix MUST 继续由同次完整、无 exception handler 的 raw Code/BCI 证书逐指令证明，物理 initializer fallback、markers 和诊断 MUST 保留

### Requirement: 泛型字段写入值的源码适配

系统 SHALL 仅在同类使用清单完整且每一个已呈现写位的实际 RHS 源类型可赋给投影字段类型时发布字段 Signature。物理擦除相同 MUST NOT 替代此证明；拒绝或未完成发布的成员 Signature MUST NOT 被当作参数源类型。不能证明时 SHALL 原子保留物理字段声明与明确拒绝原因，不得发布不可赋值的泛型字段或通过添加未证明的 cast 掩盖缺口。

#### Scenario: 已发布参数与同一类型变量
- **WHEN** TypedSetter<T> 的 put(T) 头与完整正文获证明，字段与参数引用同一 class-scope T，或写入值为 null
- **THEN** T 字段 SHALL 保持投影；双编译腿整类重编译、字段值行为和泛型反射 SHALL 与原类一致

#### Scenario: 擦除形构造器和Object写者
- **WHEN** ObjectSetter/ObjectHold 或 Hold 的实际源参数仍是 Object，且字段 Signature 是 T
- **THEN** T 字段投影 SHALL 拒绝，字段保持 Object、origin和字段身份不变；冻结族整类文本 SHALL 编译，并保持对应已恢复方法的值与调用行为，不宣称保守字段的泛型反射已恢复

#### Scenario: 不同类型变量不能因擦除合并
- **WHEN** CrossSetter<T,U> 将实际发布的 U 参数写到 T 字段，或者同名变量属于不同 binder
- **THEN** 字段 SHALL 保持可靠拒绝，不能因它们都擦除为Object判定源码可赋值

#### Scenario: 所有写位与源码类型必须齐备
- **WHEN** 同一字段同时有安全与未证明写位，或RHS来自改写参数、未证明phi/cast/调用，或成员类型发布未完成
- **THEN** 该字段 SHALL 拒绝整体投影；一个安全写者不得覆盖其他写者的证明缺口

#### Scenario: 既有可赋值参数化字段
- **WHEN** 已冻结的参数化字段读写在其实际源类型下合法，包括已证明的raw到参数化赋值
- **THEN** 已有合法投影 SHALL 不退化；不得把全部字段写位一律拒绝代替源码类型判定

#### Scenario: 停止状态保留
- **WHEN** 扫描、类型证明或候选发布遇到预算或取消
- **THEN** 系统 SHALL 传播既有停止状态并保持成员级原子发布，不将未扫描写位视为不存在

### Requirement: Interface-qualified super calls require a legal source qualifier

当非构造 `invokespecial` 已证明以入口 `this` 为接收者时，恢复只有同时满足以下两项源码条件才 SHALL 写出 `I.super.m(...)`：调用 owner 在当前类的直接父接口名单中恰好出现一次且并不冗余；在请求选定环境的完整接口声明链中，该限定调用能唯一绑定到与原调用相符的可访问 default 方法。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统判断接口限定 super 调用的源级 qualifier 合法性
- **THEN** 系统 MUST 满足以下全部约束：

当非构造 `invokespecial` 已证明以入口 `this` 为接收者时，恢复只有同时满足以下两项源码条件才 SHALL 写出 `I.super.m(...)`：调用 owner 在当前类的直接父接口名单中恰好出现一次且并不冗余；在请求选定环境的完整接口声明链中，该限定调用能唯一绑定到与原调用相符的可访问 default 方法。非冗余要求当前类的任何其它直接父接口均不等于、也不继承该 owner，且从当前类的直接父类沿完整父类链所实现或继承的任一接口也不等于、继承该 owner。父类链只在 JVM 固定根 `java/lang/Object` 终止；其它父类缺定义不得冒充该根或视为空接口。目标接口自己或其中途父接口的更近抽象声明 SHALL 遮蔽祖先 default，不能因更远祖先存在同名实现就放行。证据缺失、选择歧义、重载绑定未证、已证冗余或目标抽象时，恢复 MUST 保留包含原调用方法和 BCI 的缺口，不得改写为类 `super`、普通虚调用或其它接口调用。预算/取消停止 MUST 如实报告停止，且不得发布未完成的源码结论。拒绝 MUST 保留已延期接收者和实参生产者的来源及效果。

#### Scenario: 完整契约 2

- **WHEN** 系统判断接口限定 super 调用的源级 qualifier 合法性
- **THEN** 系统 MUST 满足以下全部约束：

不涉及接口调用的 class-super、本类 private、构造器和普通调用 SHALL 保持其既有选择。报告的恢复质量、覆盖和执行状态 SHALL 如实反映缺口；JVM 可执行性本身不构成 Java 源码合法性证明。


#### Scenario: One direct interface declares its own default

- **WHEN** 当前类只有一个直接父接口 `I`，它声明唯一的目标 default，已证明的特殊调用引用它并以入口 `this` 为接收者
- **THEN** 恢复文本 SHALL 保留 `I.super.m(...)` 和原调用来源

#### Scenario: One direct interface inherits a default

- **WHEN** `Child` 是唯一直接接口、不声明目标方法而从选定的 `Parent` 唯一继承 default，原调用引用 `Child`
- **THEN** Java 8 恢复文本 SHALL 保留 `Child.super.m(...)`；完整源码重编执行 SHALL 与原 class 的 Parent default 结果一致

#### Scenario: An interface default delegates to a direct parent

- **WHEN** 当前声明本身是接口 `Child extends Parent`，其 default 方法用 `Parent.super.m()` 调用直接父接口唯一的 default
- **THEN** 恢复文本 SHALL 保留 `Parent.super.m()`；接口没有类父链这一事实不得使合法调用被拒绝，Java 8 重编执行 SHALL 与原 class 一致

#### Scenario: Unrelated direct interfaces preserve distinct dispatch

- **WHEN** 父类 `value` 返回 7，两个无关直接接口 `Left` 与 `Right` 的默认 `value` 分别返回 11、22，正文显式特殊调用两者
- **THEN** Java 8 恢复文本 SHALL 分别写出 `Left.super.value()` 和 `Right.super.value()`；重编后两个结果及组合结果 SHALL 与原 class 的 11、22、33 一致

#### Scenario: Redundant direct interface is refused

- **WHEN** 当前类同时直接实现 `Parent` 和 `Child extends Parent`，一条 verifier-valid 特殊调用的池项 owner 是 `Parent`
- **THEN** 恢复 MUST 拒绝写出 Java 8 不合法的 `Parent.super.m()`，并在相应方法/BCI 留下可追溯缺口；MUST NOT 改写成 `Child.super.m()` 或父类 `super.m()`

#### Scenario: Superclass makes a direct interface redundant

- **WHEN** 当前类直接实现 `I`，但选定的父类或其祖先已经实现 `I` 或其子接口；一条 verifier-valid 特殊调用仍引用 `I`
- **THEN** 恢复 MUST 拒绝写出 Java 8 不合法的 `I.super.m()` 并保留原方法/BCI；若父类或相关接口定义缺失、歧义或读取停止，MUST NOT 将未知当作非冗余

#### Scenario: Abstract declaration shadows an inherited default

- **WHEN** `Child` 是唯一直接接口、物理调用引用 `Child.value()`，其选定定义抽象声明 `value()` 而祖先 `Parent` 有 default
- **THEN** 恢复 MUST 拒绝写出不合法的 `Child.super.value()`，并保留原调用方法/BCI；MUST NOT 绕过抽象声明改写成 `Parent.super.value()`

#### Scenario: Intermediate abstract declaration shadows a more distant default

- **WHEN** 唯一直接接口 `Leaf` 不声明目标方法，它的父接口 `Mid` 抽象重声明目标，而更远祖先 `Parent` 有 default
- **THEN** 恢复 MUST 拒绝 `Leaf.super.m()`，不能绕过较近的抽象声明认定 `Parent` 的 default 可调用

#### Scenario: Missing or ambiguous hierarchy or method is not guessed

- **WHEN** 当前选定环境无法唯一、完整地证明其它直接接口、父类链及它们的接口闭包与调用 owner 的继承关系，或无法证明目标 default 的唯一可访问声明/源码绑定，或读取因预算/取消停止
- **THEN** 恢复 MUST 不发布该 `I.super` 源码结论，并如实保留来源与执行停止

#### Scenario: Refusal retains argument effects

- **WHEN** 冗余接口特殊调用的接收者或实参包含已延期且可能产生效果的调用
- **THEN** 缺口 SHALL 保留这些生产者的方法/BCI 来源，不能因拒绝外层调用而隐藏其求值

### Requirement: 已证窄数值条件值保留被选中的调用重载

当一个 Java 8 条件值作为 `byte` 或 `short` 方法形参使用，且条件两臂分别可由物理类型来源或范围内整数常量证明为该窄类型时，系统 SHALL 恢复可以 Java 8 重编的条件表达式，MUST 保留原 class 选择的调用目标、条件求值顺序与字段/常量值。证明不能闭合时 MUST 保留 bytecode、origin 和拒绝原因，MUST NOT 仅凭 JVM 的 int 栈表示将任意值强转成窄类型。

#### Scenario: byte 和 short 条件实参的两种来源

- **WHEN** `ConversionCases` 中 `byteField`/`shortField` 的一臂为准确类型字段、另一臂为范围内 int 常量，且 `castShort`/`shortConstant` 的两臂为范围内常量，消费者准确为 `write(B)` 或 `write(S)`
- **THEN** Jarde SHALL 恢复一次条件求值和原调用重载；原 class、固定 JADX、Jarde 的完整 Java 8 类源码 SHALL 重编并以 `java -Xverify:all` 运行 20 行一致

#### Scenario: 无需窄化的数值条件返回保持原行为

- **WHEN** 原方法是已恢复的 int、long、byte、float 或 double 简单条件返回
- **THEN** 系统 MUST 保留完整 Java 8 源码的类型、值和分支行为，不得把 1/0 的数值返回误写成 boolean

#### Scenario: 不能证明的窄化不得伪装为源码

- **WHEN** 条件臂中的 int 值超出目标 byte/short 范围、字段 descriptor 不匹配、目标调用签名或唯一消费者不明，或存在额外使用、异常边、预算/取消停止
- **THEN** 系统 MUST 原子拒绝受影响的方法并保留可定位来源；MUST NOT 插入可能改变值或重载选择的 cast，也不得发布缺少返回却声称完整的源码

### Requirement: 已证不适用重载下的词法外层 super 源码绑定

当一个命名成员类的 `Outer.super.m(args)` 桥、词法接收者和全部可见使用已按现有契约证明，且同名重载存在时，系统 SHALL 仅在生成源码的每个实参静态类型可证、所选目标可适用、所有竞争重载均可证不适用的情况下投影该调用。目标必须与桥内的物理调用定义一致，重编后的调用 MUST 保留原 class 的结果、求值次数和异常行为。无法完成任何一项证明时 MUST 原子拒绝家族投影并保留桥及物理来源。

#### Scenario: 严格子类参数重载不适用

- **WHEN** 直接父类同时声明 `pick(Arg)` 与 `pick(NarrowArg)`，且完整所选类层级证明 `NarrowArg extends Arg`；成员调用的生成源码实参静态类型准确为 `Arg`，桥的目标是 `pick(Arg)`
- **THEN** 系统 SHALL 输出 `Outer.super.pick(arg)` 并省略已闭合的 synthetic 桥；完整 Java 8 源码 SHALL 可重编，验证运行 MUST 与原 class 一致

#### Scenario: 实参源码类型不确定

- **WHEN** 字节码的桥参数为 `Arg`，但生成源码的实参可能被推断为 `NarrowArg`、`null`、原始类型装箱结果，或不能证明其静态类型与所需参数一致
- **THEN** 系统 MUST NOT 用桥 descriptor 猜测源码重载选择；家族投影 SHALL 拒绝并保留桥及调用点

#### Scenario: 竞争重载可能被选中

- **WHEN** 一个同名重载对生成源码实参可适用，或缺少可证明其不适用的类声明/层级事实
- **THEN** 系统 MUST NOT 把目标不明的调用写成 `Outer.super`；拒绝信息 SHALL 可定位到源码绑定证明

#### Scenario: 泛型与异常边界保持拒绝

- **WHEN** 目标或竞争者的泛型签名、varargs、桥方法、参数转换或 checked exception 使 Java 8 源码绑定无法在已证明子集内确定
- **THEN** 系统 MUST 保留当前原子拒绝，不得仅因同名方法的描述符不同就声称可重编

### Requirement: Proved array enhanced for omits consumed cache declarations

当完整类源码把已证明的计数数组循环投影为 Java 8 增强 `for`，且原长度缓存和归纳下标的所有用途都已由该投影认领时，源码 SHALL 不再保留这两个变量的独立无初值声明。投影 MUST 保持原有执行行为、成员身份与被折叠指令的来源 BCI。

#### Scenario: Direct and safely wrapped element read

- **WHEN** 数组循环已满足现有直接绑定或安全包装读取增强 `for` 的全部证明，长度缓存和归纳下标仅服务于该循环
- **THEN** 完整类源码 SHALL 写增强 `for`，且不含仅属于这两个缓存的前置空声明；原 class 与重编后的类在值、调用次数、副作用和异常类别上 SHALL 相同，来源仍能定位原长度计算、初值与更新 BCI

#### Scenario: Later use shares a JVM slot

- **WHEN** 增强 `for` 之后另一词法变量复用原缓存或下标的 JVM slot，并在后继代码中被读取
- **THEN** 清理 SHALL 仅在同次局部身份计划能区分前后变量时删除缓存声明；后继声明及用途 MUST 保留；若身份无法区分，SHALL 保持现有投影结果，不得按 slot/name 删除。这一场景不要求本 change 修复基线已有的同槽异类型源码错误

### Requirement: Cache declaration cleanup refuses unproved deletion

声明清理 SHALL 仅随相同的增强 `for` 成功证明原子发生；仅有同名文本、同一 slot 或看似未使用不足以删除。投影未成立、用途逃逸、来源不能合并或预算/取消停止时 MUST 保留原声明与既有循环/拒绝结果，MUST NOT 发布半个清理后的正文。

#### Scenario: Counted loop is not eligible

- **WHEN** 下标在循环体或循环后逃逸、数组身份不一致、元素读取顺序不安全，或任何已有增强 `for` 证明失败
- **THEN** 类源码 SHALL 保留原计数循环与其仍需的声明，不得仅因相似变量名删除

#### Scenario: Evidence and stop behavior

- **WHEN** 对同一已证明循环分别请求 essential/all 证据，或在清理证明/输出期间耗尽预算或取消
- **THEN** 两个成功请求的 Java 正文 SHALL 相同且来源覆盖被折叠 BCI；停止请求 SHALL 沿用现有停止契约，不得发布只删一项缓存声明的部分结果

### Requirement: 混合参数匿名类在局部声明初始化位置可内联

系统 SHALL 在混合参数匿名类的分配点位于局部声明初始化位置（分配表达式为唯一初始化值的局部声明）且该声明的左端类型名可被证明重拼时，把它投影为源级 `new Base(args…) { … }`，并把赋值左端的匿名子类类型名重拼为父类源码名；站点扫描、根方法门或左端重拼任一不可证明时 SHALL 保持物理类文本。

#### Scenario: 赋值初始化形完整源集可编译且行为一致

- **WHEN** 冻结 fixture `anonymous-super-args/AnonymousSuperArgs$1`（`main` 内 `AnonymousSuperArgs$1 local2 = new …`，两父类实参与一个捕获局部并存）所属完整源集经 `javac --release 8` 与 `java -Xverify:all`
- **THEN** 编译通过（基线退出 1）、事件日志与原 class 逐行一致，呈现为 `Base local2 = new Base(text(…), number(…)) { … }`，左端类型名为父类源码名

#### Scenario: 左端重拼不可证明时保持物理文本

- **WHEN** 赋值左端类型名不可拼写（池形含 `$` 且被结构反射消费、数组形、或声明形态不完整）
- **THEN** 保持物理类源码文本并记录拒绝原因

### Requirement: 混合参数匿名类可内联为源级匿名表达式

系统 SHALL 在匿名类的每个物理构造器参数角色被唯一证明时，把**直返位置的**分配点投影为源级 `new Base(args…) { … }`：流入直接父类构造器实参位的参数保持左到右序发射为 `args`，流入 synthetic 捕获字段 `putfield` 值位的参数按既有词法替换通道隐藏为其分配点根方法局部（或参数）引用。捕获字段声明、物理构造器与字段写入 SHALL 被隐藏（由 javac 从匿名类语法重建），pre-super 写入序不再需要呈现层重排。任一参数无消费、被两类角色消费、被同一角色消费两次、super 实参序与物理参数序不一致、捕获字段二次写入、分配点不唯一或正文非 `structured` 时 SHALL 保持物理类文本。

#### Scenario: 混合形完整源集可编译且行为一致

- **WHEN** 直返方法中的 `Base` 匿名子类（两个真实父类构造实参 `text(…)`、`number(…)` 与一个捕获局部 `captured` 并存，物理构造器 `(Ljava/lang/String;ILjava/lang/String;)V`，无 `this$0`；冻结 fixture `anonymous-super-mixed-direct/`）所属完整源集（根类 + `Base`，`$1` 保持可查询但不入源集）经 `javac --release 8` 与 `java -Xverify:all`
- **THEN** 编译通过（该形verbatim呈现退出 1）、`event()` 事件日志与原 class 逐行一致（末行含捕获值本身而非 `null`），且呈现为 `new Base(text(…), number(…)) { … }` 而无物理构造器与捕获字段，捕获读取以根方法局部名重拼

#### Scenario: 既有匿名片逐字不变

- **WHEN** 输入为无捕获的父类实参形（`inline-proved-anonymous-super-arguments`）、词法 `Inner.this` 形（`recover-proved-anonymous-inner-this`）或接口形单捕获（`recover-proved-anonymous-local-capture`）
- **THEN** 输出与本变更前逐字一致

#### Scenario: 角色划分失败时保持物理文本

- **WHEN** 任一物理参数无消费、被 super 与 capture 两类角色同时消费、super 实参序与物理序不一致、捕获字段二次写入、存在第二分配点或第二个 `val$` 捕获字段
- **THEN** 保持物理类源码文本并记录拒绝原因，不产出半投影

#### Scenario: 赋值初始化形保持物理文本（5.3 后续切片）

- **WHEN** 混合形分配点位于局部声明初始化位置（如冻结 fixture `anonymous-super-args/AnonymousSuperArgs$1` 在 `main` 中的 `AnonymousSuperArgs$1 local2 = new …`）而非直返位置
- **THEN** 保持物理类文本：站点扫描不接受该形态、根方法返回门不放宽、赋值左端的匿名类型名不重拼；该形态（站点扫描扩展 + 局部声明初始化形 + LHS 声明类型重拼）由后续切片 `recover-anonymous-local-decl-site` 承接，不属本片

### Requirement: 根方法带捕获参数的匿名类可内联

系统 SHALL 在匿名类分配点位于根方法的**直接返回位置**、捕获值经由**根方法的一个参数**传入、且该参数的角色与 child 构造器的捕获写入一一对应时，把该匿名类投影为源级 `new Base(…) { … }`，并把捕获读取重拼为**根方法的参数名**。根方法描述符的**返回部分仍须恰为父类类型**（`()…Lparent;` 的参数表放宽，返回部分不放宽）；参数多于一个、返回类型非父类本身、分配点非直返位、参数名不可从 AST 取得、或分配点唯一性不成立时 SHALL 保持物理类文本并记录拒绝原因。

#### Scenario: 直返位带捕获参数的纯捕获形可编译且行为一致

- **WHEN** 冻结 fixture `anonymous-super-dispatch`（根方法 `private static Base create(java.lang.String)`，descriptor `(Ljava/lang/String;)LBase;`；分配点在 BCI 0；child `AnonymousSuperDispatch$1` 的 ctor 为 `putfield val$captured` 先于 `invokespecial Base."<init>":()V`，即 super 实参集为空）所属完整源集经 `javac --release 8` 与 `java -Xverify:all`
- **THEN** 呈现为 `return new Base() { … }` 而无物理构造器与 `val$captured` 字段，捕获读取重拼为根方法参数名（`captured`），完整源集编译通过、运行输出与原 class 逐行一致（含"虚调用发生在 `Base` 构造器返回之前且捕获值已可见"这一该 fixture 的既有观察点）

#### Scenario: 无调试信息时同样可恢复

- **WHEN** 同形的 `-g:none` 冻结对照（class 内**无** `LocalVariableTable`）经同一投影
- **THEN** 呈现与 `-g` 腿一致，参数名来自 AST 而非调试信息；两腿的捕获读取重拼结果相同

#### Scenario: 根方法参数表不可证明时保持物理文本

- **WHEN** 根方法带**多个**参数、或分配实参不是单一参数槽、或该参数在根方法内除分配实参外另有消费而消费点不可证、或根方法为实例方法且该形未被证明安全
- **THEN** 保持物理类源码文本并记录拒绝原因，不产出半投影

#### Scenario: 返回类型非父类本身时不因本片放宽

- **WHEN** 根方法返回父类的**超类型**（例如父类 `Base` 实现接口 `Renderer`，而根方法声明返回 `Renderer`）
- **THEN** 仍按既有 `anonymous_super_return_type_unproved` 拒绝——该形属独立的后续切片，本片不得顺带放宽

### Requirement: 根方法返回父类直接超类型的匿名类可内联

系统 SHALL 在匿名类分配点位于根方法的直接返回位置、且根方法的声明返回类型 `T` 是该匿名类直接父类 `P` 的**已证一层直接超类型**（`T == P` ∨ `T == P` 的 `super_class` ∨ `T ∈ P` 的 `interfaces`，均按 internal name 全等从 `P` 的 class file 事实读取）时，把该匿名类投影为源级 `new P(…) { … }`，并把根方法的返回位置按 `T` 拼写。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统处理根方法返回父类直接超类型的匿名类内联
- **THEN** 系统 MUST 满足以下全部约束：

系统 SHALL 在匿名类分配点位于根方法的直接返回位置、且根方法的声明返回类型 `T` 是该匿名类直接父类 `P` 的**已证一层直接超类型**（`T == P` ∨ `T == P` 的 `super_class` ∨ `T ∈ P` 的 `interfaces`，均按 internal name 全等从 `P` 的 class file 事实读取）时，把该匿名类投影为源级 `new P(…) { … }`，并把根方法的返回位置按 `T` 拼写。`T` 与 `P` **两者**都 SHALL 通过既有的可拼写检查（不含 `$`、每段合法 Java 标识符、与根类同包）。匿名类自身方法体内以匿名类为符号 owner 的 `InvokeVirtual` 自调用（javac 对匿名体内 `this` 上继承/自有方法的常量池拼写）SHALL 由共享 owner 普查在**且仅在**父类路径的直返站点形下放行；接口路径与局部声明初始化位形 SHALL 保持共享普查的既有拒绝（该普查为多路径共享件，放宽须按判别类型显式遏制）。`T` 是 `P` 的间接超类型（祖父类或间接接口）、`T` 非引用类型（数组或基本类型）、`T` 与 `P` 无层级关系、或任一名字不可拼写时，系统 SHALL 保持物理类文本并记录拒绝原因，不得发射不可编译或改变构造器绑定的文本。

#### Scenario: 返回父类直接实现的接口时可内联

- **WHEN** 冻结 fixture `anonymous-top-level`（根方法 `static Renderer create()`，descriptor `()LRenderer;`；child `AnonymousTopLevel$1` 的 `super_class` 为顶层 `Base`；`Base implements Renderer`；分配点直返、super 实参 `choose()` 与捕获局部并存）所属**渲染源集**经 `javac --release 8` 与 `java -Xverify:all`
- **THEN** 呈现为 `static Renderer create() { … return new Base(choose()) { … }; }`——**声明返回位置按接口 `Renderer` 拼写、分配点按父类 `Base` 拼写**；渲染源集编译通过、事件日志与原 class 逐行一致

#### Scenario: 返回类型与父类无层级关系时拒绝

- **WHEN** 根方法的声明返回类型既不是父类本身、也不是父类的 `super_class`、也不在父类的 `interfaces` 中
- **THEN** 保持物理类源码文本并记录拒绝原因，不产出半投影

#### Scenario: 返回类型为间接超类型时拒绝

- **WHEN** 声明返回类型是父类的**祖父类**，或是父类所实现接口**再继承**的接口（即需两层以上层级遍历才能证明）
- **THEN** 保持物理类源码文本并记录拒绝原因——只接受一层直接关系

#### Scenario: 返回类型非引用类型时拒绝

- **WHEN** 根方法返回描述符的返回段以 `[` 开头（数组）或为基本类型描述符（非 `L…;` 形）
- **THEN** 拒绝，不得误纳为非引用返回类型的形

#### Scenario: 超类型名不可拼写时拒绝

- **WHEN** 声明返回类型 `T` 或父类 `P` 的 binary 名含 `$`（嵌套类型）
- **THEN** 仍按既有 `anonymous_super_source_type_unproved` 拒绝，不得放宽该判据

#### Scenario: 既有三环的锚与遏制负例零回退

- **WHEN** 既有匿名父类直接返回正例与接口路径遏制负例经同一投影
- **THEN** 各自渲染保持逐字节不变，接口路径仍仅认 `DirectReturn` 站点形而不被父类路径返回段判据放宽

### Requirement: 数组元素接收者的字段读取按组件类型证明

当 `aaload` 的数组操作数具有可证引用数组类型时，系统 SHALL 让元素值携带该数组的组件类型，并以此证明元素接收者上的字段访问身份，使 `xs[i].field` 与 `for(T x : xs) x.field` 与同类型直接参数的字段读取同判。

#### Scenario: 静态查找表主锚（array-element-field-receiver 巡查）
- **WHEN** 输入为固定 `RG`（`static{ Item[] all={A,B,C}; for(Item c:all) BY_LABEL.put(c.label,c); }`，`javac --release 8`）的 class 并恢复
- **THEN** 循环体 SHALL 完整呈现 `BY_LABEL.put(c.label, c)`（无 "not one this run proved names the member" 引注）；去注释呈现（伴生 Item 并入）编译若成功，运行 `of("beta")`/`of("alpha")` SHALL 非 null 且 `of("?")` SHALL 为 null（与原一致）

#### Scenario: 直接元素与 for-each 双形
- **WHEN** 输入为固定 `RK`（`xs[0].label` 与 `Item y=xs[0]; y.label`）或 `RH`（for-each 字段累积）
- **THEN** 方法体 SHALL 完整恢复且行为与原一致（`q/q`、`5`）

#### Scenario: 不可证数组类型仍拒
- **WHEN** 数组操作数的组件类型无可证来源
- **THEN** 系统 SHALL 保持现行字段身份拒绝（不得猜测组件类型）

#### Scenario: 直接参数对照零回退
- **WHEN** 输入为固定 `RJ`（`direct(Item)`/`viaLocal`）或既有字段读取 corpus
- **THEN** 渲染与本变更前逐字节一致

### Requirement: 数组初始化 dance 值 SHALL 呈现于任意单一消费方位

当 `new T[]{…}` 的初始化 dance（`newarray` + `dup` + 内层存储序列）是该数组的唯一写者、且其 dup 引用**恰好有一个**后续消费方（包括但不限于：预存数组元素存储的值位、新鲜数组的立即下标/长度接收者）时，系统 SHALL 在该消费位呈现 `new T[]{…}` 显式形——与既有的四个合格位（局部赋值、字段赋值、方法实参、外层初始化器元素）同形。

dance 值存在**多个**消费方时 SHALL 保持既有拒绝；既有四位合格位、裸数组立即消费、锯齿初始化器族的呈现 SHALL 逐字不变。

#### Scenario: 元素存储 RHS 恢复

- **WHEN** `partial[0] = new int[]{7};`（预存数组的 aastore 值位；dance 单写者、dup 单读者）经 `class-source` 呈现
- **THEN** 语句恢复呈现（0 引注）；整类渲染源集 `javac --release 8` exit 0、`main` 输出与原 class 逐行一致

#### Scenario: 立即下标恢复

- **WHEN** `return new int[]{9}[0];`（新鲜 dance 数组的立即 arrayload）经呈现
- **THEN** 恢复为 `return new int[]{9}[0];` 显式形、行为一致

#### Scenario: 多消费方仍拒绝

- **WHEN** 同一 dance 值被两处消费（负例探针）
- **THEN** 保持既有拒绝——判据是单读者语义，不是无条件接受

#### Scenario: 既有位零回退

- **WHEN** 四位合格位、裸数组立即消费（`new int[2].length`）、锯齿初始化器（字段与方法返回位）经呈现
- **THEN** 既有呈现逐字不变

### Requirement: Proven array initialization chains recover as one Java expression

当单一数组分配和后续存储能被现有字节码、SSA 身份与类型事实完整证明为 Java 一维数组初始化器时，系统 SHALL 用一个数组创建表达式呈现该链，并保持真实的元素值与结果数组身份。

#### Scenario: Primitive and reference literals

- **WHEN** 常量长度为 N，N 条存储按 `0..N-1` 恰好写入同一新分配的 `int[]` 或已证明组件赋值合法的引用数组，且数组在此期间不逃逸
- **THEN** 系统 SHALL 写出 `new T[]{e0, …, eN-1}`，完整类可编译，返回或消费的数组长度、顺序和值与原 class 一致

#### Scenario: Empty allocation remains stable

- **WHEN** 长度为零且没有初始化 store
- **THEN** 已有 `new T[0]` 恢复 SHALL 保持可编译与行为一致，不要求改变源码风格

### Requirement: Array initialization preserves effects, boundaries and evidence

已证明的初始化表达式 SHALL 沿既有受限执行、求值位置与来源合同提交；证明不足 SHALL 保守拒绝，不产生可编译但执行不同的正文。

#### Scenario: Effectful elements evaluate once and in order

- **WHEN** 每个元素来自会记录调用或抛出可识别异常的表达式
- **THEN** 分配 SHALL 在元素之前，元素 SHALL 从左到右各求值一次；原 class 与重编译 jarde 的 trace、返回值、异常类别和身份 SHALL 逐项一致

#### Scenario: Non-initializer stores are not folded

- **WHEN** 长度是动态值、索引重复/跳跃/倒序、数组逃逸或别名可见、链跨块/异常边界，或引用组件赋值不能证明等价
- **THEN** 系统 SHALL 保留现有普通数组语句或来源完整的拒绝，不把写入猜成 `new T[]{…}`

#### Scenario: All owned bytecode remains traceable

- **WHEN** 初始化链成功提交或预算/取消/证明使其拒绝
- **THEN** 分配、copy、索引、元素生产者及各 store 的真实 BCI SHALL 分别可追踪且不重复执行；默认与完整证据 SHALL 使用同一正文

### Requirement: 不同元素类型的数组槽复用按定义分段声明

系统 SHALL 在同一局部槽被多个不同元素类型的数组定义先后写入、且各定义的读取集合互不相交（无跨段 phi）时，按定义分段呈现：每段以自身元素类型声明，恢复文本可 `javac` 重编且行为与原 class 一致。同类型多定义、单定义与交叠真别名 SHALL 保持现有输出；不可分段形状 SHALL 保持既有拒绝或呈现。

#### Scenario: 两类型复用可重编

- **WHEN** `int[] a = {…}; …; boolean[] f = new boolean[3]; …` 复用同一槽且读取不交叠，三方 Java 8 重编运行
- **THEN** 每段声明类型正确，`java -Xverify:all` 下副作用次序与输出与原 class 逐字一致

#### Scenario: 边界不变

- **WHEN** 同类型多定义、单定义、或跨段交叠读取（真别名/段内 phi）
- **THEN** 输出与本变更前逐字一致

#### Scenario: 数组证书零回退

- **WHEN** 输入覆盖嵌套初始化器、布尔数组、窄存、部分分配等已验收数组形态
- **THEN** 输出逐字不变

### Requirement: Array length consumed by a loop condition remains in that condition

当 Java 8 方法的数组长度读取能够被证明只在循环测试中作为该测试的值使用，系统 SHALL 将其按原执行次序呈现在条件表达式中，并保留原索引更新和循环后的控制流。长度读取可能抛出异常，因此系统 MUST NOT 将它移出测试、重复求值、删除或把不符合增强 for 条件的循环改写为 foreach。缺少完整值来源、消费、控制流或正文证据时，系统 MUST 保留带来源的保守回退。

#### Scenario: Step-two indexed loop
- **WHEN** `for (int i = 0; i < values.length; i += 2)` 在循环体读取 `values[i]` 并在循环后返回累计值
- **THEN** 原 class、固定 JADX 与 Jarde 的完整 Java 8 源码 SHALL 可重编，`-Xverify:all` 运行 SHALL 逐行一致，且 Jarde SHALL 保留非 foreach 的步长与返回值

#### Scenario: Length read is not exclusively the condition value
- **WHEN** 数组长度读取在测试块中未被终端分支消费、被复用，或测试块还含无法按原位置呈现的效果
- **THEN** 系统 MUST 拒绝该循环的结构化投影，并保留相应物理来源与拒绝原因

### Requirement: assert 降低按 assert 语句呈现并消隐合成守卫物

系统 SHALL 在识别 javac 断言合成模式（`$assertionsDisabled` 字段 + `<clinit>` desiredAssertionStatus 初始化 + 使用点守卫形）且回写为 `assert cond [: msg];` 后，消隐该合成字段与初始化行。无 assert 类、守卫含额外语句或识别失败的形态 SHALL 与本变更前逐字一致；`-ea` 与无 `-ea` 两态运行行为 SHALL 与原 class 一致。

#### Scenario: assert 语句回写

- **WHEN** A1 形（两形 assert + 嵌套类独立字段）家族三方 Java 8 重编并以两断言态运行
- **THEN** `assert cond : msg;` 语句呈现、合成物消隐，两态输出与原 class 一致

#### Scenario: 既有与负例不变

- **WHEN** 输入为无 assert 类或守卫含额外语句
- **THEN** 输出与本变更前逐字一致

### Requirement: Release-8 BigDecimal Number widening

系统 SHALL 在现有 Java release-8 平台契约适用时，将实际呈现为 `java.math.BigDecimal` 的值赋给 `java.lang.Number` 调用形参或引用数组 initializer component；不得借此放行未证明的其他类型对或改变真实值身份。没有其他准确事实时，不同 release、反向赋值或不同目标 MUST 保留拒绝。

#### Scenario: Main-only BigDecimal array
- **WHEN** release-8 Main-only 输入创建 `Number[]{new BigDecimal("1.25")}`，随后读取数组长度及首元素输出
- **THEN** 系统 SHALL 完整呈现数组声明与输出语句，保留一次构造、实际数组写入及各表达式来源，独立重编后的 stdout/stderr/exit 与原程序一致

#### Scenario: BigDecimal invocation argument
- **WHEN** release-8 方法以实际 BigDecimal 值调用 descriptor 明确要求 Number 的已支持调用
- **THEN** 系统 SHALL 复用该准确平台关系呈现实参，保持原 descriptor 所需类型和单次求值

#### Scenario: Unproved platform pair
- **WHEN** 除本闭集事实外没有其他证明，输入要求 BigDecimal→不兼容类、Number→BigDecimal、表外类型→Number 或不同 release 的该事实
- **THEN** 系统 MUST 保持原拒绝，不以名称相似、已验证字节码或本正例推断任意 subtype

### Requirement: Preserve complete ordinary builder semantics

系统 SHALL 区分字符串拼接优化拒绝与完整正文拒绝；普通调用链能够正确呈现时，保留原 StringBuilder new/append/toString 求值顺序和次数 MUST 视为有效恢复。预算不足或取消仍 MUST 保留准确停止状态，不发布半个数组 initializer 或省略原始必要效果。

#### Scenario: Array length inside the ordinary append chain
- **WHEN** 上述 BigDecimal 正例的 concat 优化仍拒绝 arraylength，而普通调用路径可呈现完整链
- **THEN** 系统 SHALL 保留显式调用链，数组长度、常量、数组元素按原 append 次序求值，无 bytecode fallback 片段且完整程序行为匹配

#### Scenario: Stop during recovery
- **WHEN** 现有 initializer 或正文恢复路径实际触发预算停止或取消
- **THEN** 系统 MUST 沿用准确停止报告与原子提交边界，不把本平台关系当作忽略停止的许可

### Requirement: Bitwise expressions preserve integral and boolean meanings

系统 SHALL 恢复已有可接受区域内、操作数证据足够的int/long位运算及非短路boolean逻辑表达式，保持结果类型、数值宽度、每侧一次求值及分组。系统 MUST NOT 把boolean与整数混合操作数伪装成合法Java表达式，或把`&`/`|`改成会跳过右侧求值的短路运算。

#### Scenario: Integral operators retain boundaries and grouping

- **WHEN** 方法以int/long或受整数提升的byte/short/char操作数计算`& ^ |`，包括负值、极值、与-1异或及嵌套算术
- **THEN** 恢复正文 SHALL 保持原操作数宽度和分组；实际重编译执行的结果与原class一致

#### Scenario: Boolean expressions survive nested and local consumption

- **WHEN** 已证明boolean的参数、字段、调用、数组元素或局部组成嵌套`& ^ |`，结果经过局部复制、受支持分支内赋值、返回、实参或条件消费
- **THEN** 已恢复表达式与局部声明 SHALL 使用一致的boolean类型，0/1仅在被证明要求boolean的表达式位置呈现为false/true，实际完整类重编译执行与原class一致

#### Scenario: Calls retain eager evaluation and abrupt completion

- **WHEN** 左右操作数是有副作用或可能抛错的调用，且左值已足以确定boolean结果
- **THEN** 正常完成的左侧之后仍 SHALL 求值右侧一次；左侧抛错时不执行右侧，右侧抛错时保留已经发生的左侧效果

#### Scenario: Mixed primitive operands remain an explicit boundary

- **WHEN** 合法JVM字节码对已证明boolean及非boolean整数值执行相同int位运算，且没有合法直接Java表达式
- **THEN** 系统 SHALL 明示引用而非输出类型错误或转换语义后的表达式，并保留被拒绝消费者及未呈现生产者来源

#### Scenario: Changed locals and rejected consumers preserve evidence

- **WHEN** 操作数保存了后来已覆盖的局部旧值，或位运算消费/生产链不能被当前恢复规则表达
- **THEN** 系统 MUST NOT 用新局部值重算或丢失调用效果；已经呈现的语句保留，其余必要生产者与消费者通过真实物理来源引用

### Requirement: Bitwise recovery retains bounded work and artifact accounting

位运算类型判断、值恢复和来源生成 SHALL 遵循既有有界工作、停止及产物提交契约，不以新增表达式绕过预算、递归限制或证据选择。

#### Scenario: Evidence selection changes metadata only

- **WHEN** 同一位运算方法分别以默认及完整来源请求恢复，预算足够
- **THEN** 正文 SHALL 逐字相同，默认请求不发布来源表；完整请求的操作数、运算和消费者保留非空BCI及真实成员来源

#### Scenario: A source budget stop preserves committed text

- **WHEN** 正文已提交而来源预算耗尽
- **THEN** 系统 SHALL 保留已提交正文并报告不完整来源，不伪造未支付来源或重复计费/发射表达式

#### Scenario: Deep type propagation stops without process failure

- **WHEN** 位运算嵌套或局部传播超过可用深度、工作预算或收到取消
- **THEN** 系统 SHALL 返回可解释的停止或保守引用结果，不发生栈溢出、无界传播或将未完成证明误称为boolean

### Requirement: Proven boolean array initializers preserve integer low bits

对已证明可折叠的新建 `boolean[]` 初始化器，系统 SHALL 将真实 `bastore` 所消费的可呈现整数元素表达为可重编译 Java，并保持原 JVM 逐元素最低位结果、初始化次序及返回数组内容。该要求 MUST NOT 授权尚未证明闭合的数组写入链。

#### Scenario: Multiple raw integer elements

- **WHEN** 合法 Java 8 class 用实际 `newarray boolean` 与逐元素 `bastore` 构成已证明初始化器，元素为 0、1、2、3、-1 等整数
- **THEN** 完整恢复类 SHALL 用 Java 8 编译并严格验证执行，按原 JVM 顺序返回 false、true、false、true、true，不把非零偶数当 true

#### Scenario: Existing proven boolean elements

- **WHEN** 每个写入元素已有 boolean 证明或可直接拼写的 0/1 常量
- **THEN** 恢复 SHALL 保留合法且等价的 boolean 初始化器，不加入多余整数转换

#### Scenario: Effectful elements and exceptions

- **WHEN** 闭合初始化器中的元素生产者有可观察副作用或抛错
- **THEN** 恢复 SHALL 每个生产者至多执行一次并保持原数组分配后、逐元素写入的先后、异常及已发生的可观察副作用；不能因折叠而提前、复制或漏掉生产者

### Requirement: Initializer conversion is bound to each proven store

系统 SHALL 仅在数组组件、元素值和其对应真实写入指令均有证明时作最低位转换，且每个转换的来源 SHALL 指向对应的 store，而非仅指向整体数组使用位置。

#### Scenario: Distinct element and store origins

- **WHEN** 一个初始化器含多个元素和不同真实 `bastore` BCI
- **THEN** 完整来源 SHALL 分别保留每个元素生产者、对应 store BCI 与整体数组/消费 BCI；任何两个元素不得误共用同一 store 来源

#### Scenario: Unproved or mismatched chain

- **WHEN** 数组组件未知/非 boolean、对应 opcode 非 `bastore`、元素不能呈现为 B/C/S/I 或已有 boolean 证据，或闭包/异常处理器/顺序证明不足
- **THEN** 本项 MUST NOT 投影低位 boolean 初始化器；系统 SHALL 沿现有安全路径保留原写入或可定位拒绝，不把普通 `bastore` 的准入推给未证明折叠

#### Scenario: Replay and bounded stop

- **WHEN** 对同一初始化器请求默认证据、完整证据、重放，或预算不足/请求取消
- **THEN** 成功正文 SHALL 相同；停止 SHALL 沿现有契约不发布部分初始化器、半张来源表或重复生产者

### Requirement: Proven boolean array stores preserve the JVM low bit

对已证明元素为 boolean 的数组，系统 SHALL 在真实 `bastore` 消费可呈现整数值时生成可重编译 Java，并逐项保持原 JVM 写入后读回的最低位结果。该转换 MUST 只属于该数组元素写入位置，不改变整数值在其他消费位置的类型。

#### Scenario: Odd, even, negative and extreme values

- **WHEN** 合法 Java 8 class 把 0、1、2、3、-1、-2、`Integer.MIN_VALUE` 和 `Integer.MAX_VALUE` 经真实 `bastore` 写入已证明的 `boolean[]` 并读回
- **THEN** 完整恢复类 SHALL 通过 Java 8 编译和严格 JVM 验证，逐项与原 class 相同；2 MUST 读回 false，3 MUST 读回 true

#### Scenario: Array, index and value are effectful

- **WHEN** 数组表达式、下标表达式和值表达式各有可观察副作用，写入成功或随后发生 null、越界、值生产者异常
- **THEN** 恢复类 SHALL 各执行三者一次并保持原数组→下标→值的顺序、实际异常类型和写入状态；值生产者先抛错时不得提前执行数组存储检查

#### Scenario: Existing boolean evidence

- **WHEN** 写入值已由方法、字段、局部、数组读取或 0/1 常量证明为 boolean
- **THEN** 系统 SHALL 保留等价 boolean 写入，不加入不必要的整数转换，也不改变数组读取返回

### Requirement: Boolean array store conversion is proof-bound and source-bound

系统 SHALL 只以数组组件事实、实际写入指令和值的呈现类型决定转换，并沿现有来源、证据模式和停止契约发布结果。不能因缺少任一证明而猜测 boolean 数组。

#### Scenario: Ambiguous or incompatible store

- **WHEN** 数组组件未知或并非 boolean、opcode 与已证明组件不匹配，或值不能呈现为 B/C/S/I 与既有 boolean 证据之一
- **THEN** 本项 MUST NOT 生成整数到 boolean 的数组写入；未知或不相容情况 SHALL 保持可定位拒绝，已证明 `byte[]` 的 `bastore` SHALL 继续按 byte 语义处理

#### Scenario: Store and operand origins

- **WHEN** 同一已恢复的写入请求默认证据、完整证据和重放
- **THEN** 正文 SHALL 相同，完整来源 SHALL 同时保留数组、下标、值生产者和真实 `bastore` 的 BCI；合成转换不得冒充 class 中存在额外字节码

#### Scenario: Bounded stop

- **WHEN** 输出、分析或来源预算不足，或请求被取消
- **THEN** 操作 SHALL 按既有停止契约终止，不发布部分 Java 表达式、半张来源表或重复的生产者

### Requirement: Proven boolean field stores preserve integer low-bit semantics

对于已验证的 `Z` 字段写入，系统 SHALL 在消费位置把已呈现的整数值转换为其最低位所代表的 Java boolean，保持实际字段值、生产者次数和异常顺序；此授权 MUST NOT 扩展到普通 boolean 赋值、参数、返回或数组元素写入。

#### Scenario: Odd, even and extreme integer inputs

- **WHEN** 合法 class 以 `putfield` 或 `putstatic` 把正负奇偶数、`Integer.MIN_VALUE` 和 `Integer.MAX_VALUE` 写入 Z 字段
- **THEN** 完整恢复源码 SHALL 可编译执行，并逐项产生与 JVM 原 class 相同的 boolean 字段值，不把非零偶数写成 true

#### Scenario: Value producer and null receiver

- **WHEN** receiver 为 null 且值生产者正常返回或先抛错
- **THEN** 恢复源码 SHALL 恰调用生产者一次；producer 抛错优先于 put 的 NPE，producer 正常后发生 NPE，字段旧值不被修改

#### Scenario: Existing proven boolean stores

- **WHEN** 字段写入值来自 boolean 参数/调用/字段、已证明的局部或 0/1 字面值
- **THEN** 恢复 SHALL 保留合法 boolean 拼写与相同运行值，不加入无必要的整数余数或猜测式转换

### Requirement: Boolean field narrowing is source-bound and conservative

系统 SHALL 只依据真实 Z 字段写入及已呈现整数值构造布尔结果，沿已有来源、重放与预算合同呈现；任何缺失字段或值证据 SHALL 来源完整地拒绝。

#### Scenario: Wrong value type or unproved accessor

- **WHEN** 字段描述符非 Z、值不能呈现为整数，或目标 accessor 未经现有规则验证
- **THEN** 本要求 MUST NOT 把该值放入 boolean 字段写入，也不得放宽一般 `meeting_position`

#### Scenario: Exact origins and output modes

- **WHEN** 同一真实 Z 写入分别请求默认与完整来源
- **THEN** 正文 SHALL 相同，直接写入的真实 put BCI 与值生产者 BCI SHALL 可追溯；已验证 accessor SHALL 保留调用处及被调用方法内 put 的来源；预算/取消不足时 SHALL 沿既有停止合同返回，不重复或丢弃生产者

### Requirement: 位运算的 int 化布尔操作数 SHALL 按数据流充分性回投

当位运算（`&`、`|`、`^`）的一侧操作数呈现为 `int` 而该值的**每一条生产链**都源于布尔（boolean 经 `!`/条件产生的 0/1、或 boolean 累积计数器）**且其全部消费**都在位运算内或既有 boolean-from-int 出口时，系统 SHALL 把该操作数回投为 boolean 呈现——`a & !b`、`r ^= x`（布尔累积循环）恢复为直接布尔形（与源写法同构）。

int 值存在**任何非布尔消费**（算术、比较、int 存储、方法实参）时 SHALL 保持既有拒绝——回投是数据流充分性判据，不是语法猜测量。同型位运算（boolean 与 boolean、int 与 int、移位族、位技巧循环）的既有呈现 SHALL 逐字不变。

#### Scenario: andNot 恢复

- **WHEN** `static boolean andNot(boolean a, boolean b){ return a & !b; }`（`!b` 编为 int 0/1）经 `class-source` 呈现
- **THEN** 恢复为布尔形（如 `arg0 & !arg1`）、0 引注；整类渲染源集 `javac --release 8` exit 0、`main` 输出与原 class 逐行一致

#### Scenario: 布尔累积循环恢复

- **WHEN** `r ^= x` 的 boolean 累积（javac 编为 int 计数器 + `% 2 != 0` 出口）经呈现
- **THEN** 循环变量回投为 boolean（`z ^= z2` 形）或既有出口如实保留（实现择一并测试钉死）；行为一致

#### Scenario: 真混合算术仍拒绝

- **WHEN** int 值（布尔来源）存在非布尔消费（如存入 int 局部后参与算术）
- **THEN** 保持既有拒绝——回投不外推到数据流不充分的形

#### Scenario: 同型零回退

- **WHEN** 同型位运算（boolean^boolean、int^int、移位、Kernighan 循环）经呈现
- **THEN** 既有呈现逐字不变

### Requirement: java.lang 装箱家族的调用实参上转型可呈现

系统 SHALL 在调用实参的呈现类型为 JDK 8 java.lang 装箱类或 String、且要求类型为其固定层级（六数值装箱→Number；装箱与 String→Comparable；String→CharSequence）可达祖先时，按既有平台回答呈现。既有闭集、`List→Iterable` 与用户类 SHALL 零变化。

#### Scenario: 泛型数值方法调用恢复

- **WHEN** `larger(3, 7)`（`<T extends Number>` 擦除形参）三方 Java 8 重编
- **THEN** 调用完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有与负例不变

- **WHEN** 输入走既有闭集、Boolean→Number 或用户类
- **THEN** 前者与本变更前逐字一致；后两者保持拒绝

### Requirement: 分支抛异常与保存返回值穿落穿 finally

系统 SHALL 对已证明的单catch-all Java8方法恢复try内的分支抛异常/单值return及落穿副作用finally，保持原返回快照、原异常及清理行为。清理只执行一次，清理抛错 MUST 替代待完成的返回或原异常；未知拓扑或不能闭合的值/范围/所有权 MUST 保留可定位拒绝与全部物理来源。

#### Scenario: 正常返回与负分支抛异常
- **WHEN** 固定finThrow形分别执行返回分支与创建并抛出异常的分支，finally正常完成
- **THEN** 原样重编完整生成类 SHALL 返回与原class相同的String或抛出同一逻辑来源异常，type/message与清理顺序/次数一致，原物理throw和保存返回值的身份来源保留

#### Scenario: 清理异常覆盖待完成结果
- **WHEN** 相同方法的finally调用抛出已知RuntimeException、Error或空receiver异常
- **THEN** 输出 SHALL 与原class保持异常选择和执行次数，已知清理异常对象须原样逃逸，不得再次执行清理或恢复被覆盖的返回值/异常

#### Scenario: 证明边界与原子停止
- **WHEN** 真输入的清理副本、异常范围、保存/重抛链或区域所有权不匹配，或证明/发射中实际预算耗尽、取消或期限停止
- **THEN** 系统 MUST 拒绝不闭合形或原样返回停止原因，不交付部分声明/正文/来源，不丢弃可靠的原始证据

#### Scenario: 完整来源与证据模式一致
- **WHEN** 对双真实编译器的完整独立类以default/all及CLI恢复
- **THEN** 声明、正文与物理方法身份 SHALL 一致，所有语义指令来源完整，生成源码必须原样通过双编译器重编及隔离rebuilt运行；原EX其它未证明方法与JADX实际编译失败必须保留，不视为本片或父家族完成

### Requirement: 分支体锁卫的呈现

当锁卫的保护体含分支（顺序/嵌套分支与体内循环经区域 walk 呈现）、其 void 完成形的 transfer 终块被融合进释放副本所在块、且该块的尾 span 恰为方法自身的无值 `Return`（布局中立判据——不采用会使 throw 尾随布局改变准入的通用尾读法）时，系统 SHALL 按源码形态呈现整个卫，方法行为完整。

#### Scenario: 分支体主锚

- **WHEN** 输入为固定 branching 形（guard 体内 if/else，`javac --release 8`）的 class 并恢复
- **THEN** 方法 SHALL 完整呈现且剥离编译后 `-Xverify:all` 双驱动（normal/异常）与原类一致

#### Scenario: 五族零回退

- **WHEN** 输入为 LK/IO/nested-lock/loop-test-copy 各族锚
- **THEN** 渲染 SHALL 逐字节不变

#### Scenario: 非直线尾仍拒

- **WHEN** 融合块的尾 span 含 control flow（非直线 Return/Throw）或多重分支
- **THEN** 拒绝 SHALL 逐字保持

### Requirement: 接口擦除返回与参数 cast 形的编译器桥可投影隐藏

系统 SHALL 在编译器桥满足既有全部准入条件（ACC_BRIDGE 声明事实、同次 `bridge@1` 纯转发证明、同类唯一源级目标、继承需求、效果不纯即拒）且额外满足以下之一时将其投影隐藏：源返回类型是桥擦除返回类型的已证快照层级子类型；或桥体为"参数按位 cast 到源级参数类型 + 转发"的规范擦除形。真实源级覆写成员 SHALL 保留呈现。源返回与桥返回无层级关系、cast 目标不等于源级参数类型、效果不纯或既有负例形状 SHALL 保持既有拒绝。

#### Scenario: 协变接口覆写类可重编

- **WHEN** `class Base implements Node { public Base next() { … } }`（桥擦除返回为接口类型）三方 Java 8 重编
- **THEN** 桥被隐藏、仅源级 `Base next()` 呈现，`javac --release 8` 通过且 `java -Xverify:all` 运行与原 class 一致

#### Scenario: 泛型特化类可重编

- **WHEN** `StrBox extends Box<String>` 与 `Impl implements Comparable<Impl>`（桥体含参数 cast）三方重编
- **THEN** 两桥均被隐藏、源级成员保留，运行与原 class 一致（`s`/`0`）

#### Scenario: 既有边界与负例不变

- **WHEN** 输入为既有桥投影正例、`negative/`/`orphan/` 负例、无层级关系的源返回或 cast 目标不匹配
- **THEN** 输出与本变更前逐字一致（保持拒绝）

### Requirement: 参数收窄桥的消隐以契约属主的类型实参在类头可见为前置

系统 SHALL 仅在参数收窄桥（`parameter_cast_form`，桥参数与源级参数不同）的契约属主类型在**投影后的类头文本中带类型实参**时隐藏该桥。契约属主为父类边（`InvokeVirtual`）而类 `Signature` 陈述父类为泛型、但投影类头因父名含 `$` 退回裸形（`extends Outer$Box`）时，SHALL 保持桥可见，不得隐藏。契约属主为接口边时沿用既有前置（`recover-bridge-admission-gates`）。协变返回桥（`parameter_cast_form == false`）SHALL 不受此前置影响——裸头下它仍是同擦除签名覆写、javac 仍再生桥，隐藏安全。系统 SHALL NOT 产出"桥已隐藏 ∧ 类头裸类型 ∧ 擦除派发路由到父类体"的可编译且行为不同文本。

#### Scenario: 嵌套泛型父类的参数收窄桥保持可见

- **WHEN** `class Spec extends Outer.Box<String> { void set(String v) {…} String get() {…} }`（`Outer.Box` 的 binary 名含 `$`、`set` 体可观察）经 jarde 渲染并家族重编
- **THEN** 类头为裸 `extends Outer$Box`、`set(Object)` 桥**可见**（转发 `set((String)arg)`）、协变 `get` 桥仍隐藏；`javac --release 8` 通过，经 `Outer.Box` 擦除引用 `set("x")` 运行输出 `SPEC.set(String) ran`（与原 class 一致），不得为 `BOX.set(Object) ran`

#### Scenario: 顶层泛型父类零回退

- **WHEN** `class Specialized extends Box<String>`（父类 binary 名无 `$`、类头投影为参数化 `extends Box<java.lang.String>`）经 jarde 渲染并重编
- **THEN** 两桥仍隐藏（javac 从参数化头再生两桥），擦除派发 `SPEC.set(String) ran`/`SPEC.get ran` 与本变更前逐字一致

#### Scenario: 协变返回桥不受前置影响

- **WHEN** 契约属主为父类边或接口边的**协变返回**桥（`String get()` 覆写 `Object get()`，`parameter_cast_form == false`），无论类头参数化与否
- **THEN** 桥仍按既有判据隐藏，擦除派发路由到子类覆写（`SPEC.get ran`），与本变更前一致

### Requirement: 捕获形伴生构造器的 super 次序 SHALL 可编译

当匿名/内部类伴生的构造器在字节码中把捕获字段赋值（`this.val$x = argN`）发射在 `super()` 调用**之前**、且满足（1）super 前语句**全部**是捕获字段赋值、（2）super() 实参不读取任何被赋值的 val$x（按实参值的 SSA 依赖闭包判定——实参只依赖参数/常量/this 外的值时成立）、（3）该调用无法观察到这些字段时，系统 SHALL 把渲染次序重排为 `super(); this.val$x = argN; …实例块语句…`——使渲染源在标准 Java（含 8）下合法。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试恢复捕获形伴生构造器的 super 调用次序
- **THEN** 系统 MUST 满足以下全部约束：

当匿名/内部类伴生的构造器在字节码中把捕获字段赋值（`this.val$x = argN`）发射在 `super()` 调用**之前**、且满足（1）super 前语句**全部**是捕获字段赋值、（2）super() 实参不读取任何被赋值的 val$x（按实参值的 SSA 依赖闭包判定——实参只依赖参数/常量/this 外的值时成立）、（3）该调用无法观察到这些字段时，系统 SHALL 把渲染次序重排为 `super(); this.val$x = argN; …实例块语句…`——使渲染源在标准 Java（含 8）下合法。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试恢复捕获形伴生构造器的 super 调用次序
- **THEN** 系统 MUST 满足以下全部约束：

（3）有两档证明，都取自本运行自身的事实：`java/lang/Object.<init>()V`（owner/name/descriptor 三重匹配——final 且空的构造器，构造期不可能运行任何用户代码）；或该类的**方法表除构造器与类初始化器外不声明任何成员**（合成捕获字段只有本类自己的代码能读到——没有父类是针对它编译的——故调用期能读到它的代码只能是本类自己的，经父类构造器的虚分派抵达；本类不声明这样的代码即不可观察。另一构造器不是正在运行的那个，类初始化器在任何实例存在之前已运行，JLS 12.4.2）。第二档同时要求（2）成立，因为实参在调用**之前**求值而赋值组移到调用**之后**。

#### Scenario: 完整契约 3

- **WHEN** 系统尝试恢复捕获形伴生构造器的 super 调用次序
- **THEN** 系统 MUST 满足以下全部约束：

任一条件不满足（super 前有非捕获语句、super 实参读取捕获字段或运行本运行不持有其方法体的代码、或调用可观察到捕获字段）时 SHALL 保持既有字节码次序呈现（渲染头声明 not claimed to compile——响亮）。无捕获形伴生的既有呈现 SHALL 逐字不变。


#### Scenario: 捕获形双括号恢复

- **WHEN** `new ArrayList<String>() {{ add(s); }}`（捕获 `s`）的伴生 `DB$2` 与宿主 `DB` 渲染拼接后经 `javac --release 8` 编译
- **THEN** 编译 exit 0（修复前因 super 前赋值 exit 1）；`main` 输出与原 class 逐行一致（`2/z`）

#### Scenario: 无捕获形零回退

- **WHEN** `new ArrayList<String>() {{ add("a"); }}`（无捕获）的伴生经呈现
- **THEN** 既有呈现（super 后内联）逐字不变

#### Scenario: 本类代码可在调用期读取捕获时不重排

- **WHEN** 伴生类的 super 目标为非 `java/lang/Object` 的类，且该类在构造器之外声明了成员（`AnonymousSuperDispatch$1` 的 `observe()`、`AnonymousSuperArgs$1` / `AnonymousCaptureCases$1` / `AnonymousTopLevel$1` 的 `render()`）
- **THEN** 呈现保持捕获写入早于 `super()` 的字节序（不可编译是响亮失败），重编要么被 javac 拒绝、要么与原 class 行为逐行一致——不得出现"可编译且行为不同"

#### Scenario: 依赖形保持现状

- **WHEN** super() 实参读取捕获值（合成负例：`ReadArg$1` 的 `getfield` 实参；该类只声明构造器）
- **THEN** 保持字节码次序呈现或整方法拒绝（不重排）——重排需数据流证明，非语法猜测；该形实测不可验证（JVMS 4.10.1.9 禁止 `uninitializedThis` 上的 `getfield`），本运行的分析在其帧阶段即拒绝

#### Scenario: 实参运行本运行不持有的代码时保持现状

- **WHEN** super() 实参是调用（合成负例：`CallArg$1` 的 `invokestatic` 实参；该类只声明构造器）
- **THEN** 保持字节码次序呈现（不重排）——被调方法体不在本运行的事实内，故不构成证明

### Requirement: 具名 catch 与循环正文的共享清理仅恢复为一次 finally

系统 SHALL 仅在 Java 8 方法的具名 catch、正文循环、正常与 catch 完成的清理副本、异常清理副本、handler 自保护范围以及原异常身份都有完整物理证据时，把同一可观察清理恢复为一份可重编的方法级 `try/catch/finally`。输出 MUST 保持各路径的调用顺序、执行次数、异常覆盖和全部字节码来源；证据不足时 MUST 安全拒绝，不能仅因副本调用名称相同而删去任何一份。

#### Scenario: 正文正常和具名 catch 完成

- **WHEN** 固定 Test3 同布局方法的加载与迭代均正常，或正文中的加载/逐项访问抛出可被具名 catch 接收的异常
- **THEN** 恢复方法 SHALL 在正常路径不记录错误、在 catch 路径按原次序记录一次错误，并在两条路径各执行一次 `unload()`；原方法、固定 JADX 与恢复方法的最终结果和可观察操作 SHALL 一致

#### Scenario: catch 或清理自身抛错

- **WHEN** catch 内的记录调用或任一路径的 `unload()` 抛出异常
- **THEN** 恢复方法 MUST 保持原字节码规定的异常覆盖与传播；清理调用不得被吞掉、重复执行或在 handler 自保护行上递归进入自身

#### Scenario: 物理形状或操作身份不成立

- **WHEN** 清理副本的接收者或目标不同、循环/具名 catch 有额外入口或出口、异常行缺失/扩大、自保护范围覆盖清理调用，或 handler 重抛的值不再是进入的 Throwable
- **THEN** 系统 MUST 拒绝唯一 finally 投影，保留未证明字节码和对应物理异常行的来源

#### Scenario: 方法来源、停止与整类质量

- **WHEN** 方法恢复成功、证明预算耗尽、请求取消，或同一类的独立静态初始化仍未恢复
- **THEN** 成功的方法 SHALL 使固定目标的全部 BCI 可追溯；停止或证明失败 MUST 原子保留安全拒绝；独立成员的失败 MUST 保留其质量标记，不能把方法级恢复宣称为整类可重编

### Requirement: 具名 catch 的共享字段清理与返回值保持一致

系统 SHALL 仅在具名 catch、两条正常完成、三份相同的可观察字段增量、catch-all 重抛及 handler 自保护范围均有完整物理证明时，将固定四行布局恢复为一份 `try/catch/finally`。输出 MUST 保持返回值在清理前求值、字段增量恰好一次、异常覆盖、原 Throwable 身份及全部字节码来源；证据不足时 MUST 安全拒绝。

#### Scenario: 正常返回

- **WHEN** 固定 Test7 同布局方法的 `exc(obj)` 正常返回布尔值
- **THEN** 恢复源码 SHALL 先保存该值、把 `f` 加一，再返回相同值；原 class、原源码、固定 JADX 和恢复源码的可观察行为 SHALL 一致

#### Scenario: 具名 catch 与未捕获错误

- **WHEN** 保持目标 `test` 方法物理字节码不变的探针让 `exc(obj)` 抛出 `Exception`，或固定源中让其抛出 `AssertionError`
- **THEN** 前一路径 SHALL 由具名 catch 保存 false、仅增量一次后返回 false；后一路径 MUST 穿过 catch-all、仅增量一次并传播同一 `AssertionError`，不得误吞或重复清理

#### Scenario: 完成值、清理或异常边不再同形

- **WHEN** 一份 `f++` 的接收者、字段、读写链或增量不同，返回局部的保存/重载不同，具名 catch 多入口/出口，异常表扩大到清理，或 handler 重抛不再是进入的 Throwable
- **THEN** 系统 MUST 拒绝唯一 finally 投影，保留未证字节码与异常行的物理来源

#### Scenario: 来源、预算和取消

- **WHEN** 固定方法恢复成功、证明预算耗尽或请求取消
- **THEN** 成功输出 SHALL 为每个目标 BCI 提供来源且完整类可按 Java 8 重编；停止 MUST 原子地不交付半成品源码和来源映射

### Requirement: catch 参数槽复用的消费按行类型呈现

系统 SHALL 在 catch 绑定 store 复用前序局部槽且 handler 体内的读取值定义为该绑定时，以行类型（子句头同一拼写）呈现该消费，使传参调用完整恢复。无槽复用场景、非 handler 读取与既有 rethrow 呈现 SHALL 输出零变化；不可呈现形状 SHALL 保持既有拒绝。

#### Scenario: 槽复用传参恢复

- **WHEN** `try (T r = …) { … } catch (E e) { return tag(e); }`（参数复用资源槽）三方 Java 8 重编运行
- **THEN** handler 体完整呈现，`java -Xverify:all` 正常与注入异常路径与原 class 一致

#### Scenario: 对照与边界不变

- **WHEN** 输入为无槽复用的普通 catch、非 handler 的槽复用读取或 rethrow 形态
- **THEN** 输出与本变更前逐字一致

### Requirement: 链式字段赋值 SHALL 呈现为按求值序的独立赋值组

当一次求值的 dup 值跨**恰好 n 个 putfield** 存活、且其全部消费都是这些 putfield 时，系统 SHALL 把该链呈现为 n 个独立字段赋值，序与字节码序一致（源从右到左求值序）——右值求值**一次**的语义由呈现保持：常量/纯表达式直书各赋值，**含副作用的表达式**呈现为 temp 变量形（`T tmp = <expr>; f1 = tmp; …`）。

局部链（dup 跨 istore）的既有呈现 SHALL 逐字不变。dup 值存在**非 putfield 消费**（表达式内使用如 `a = (b = 5) + 1`、混合消费）时 SHALL 保持既有拒绝。

#### Scenario: 常量链恢复

- **WHEN** `static void chain(){ CH.a = CH.b = CH.c = 5; }` 经 `class-source` 呈现
- **THEN** 恢复为按序独立赋值（`CH.c = 5; CH.b = 5; CH.a = 5;`）、0 引注；整类渲染源集 `javac --release 8` exit 0、`main` 输出与原 class 逐行一致（a/b/c 均 5）

#### Scenario: 副作用右值求值一次

- **WHEN** 链右值含方法调用（合成探针 `a = b = gen();`）
- **THEN** 呈现为 temp 形（gen() 调用恰好一次）、行为与原 class 一致

#### Scenario: 局部链与表达式内消费

- **WHEN** 局部链（`x = y = 7`）或表达式内消费（`a = (b = 5) + 1`）经呈现
- **THEN** 局部链既有拆分逐字不变，表达式内消费保持既有拒绝

#### Scenario: 零回退

- **WHEN** 单字段赋值与局部链既有测试族经运行
- **THEN** 全部逐字通过

### Requirement: 字段读改写的 receiver 副本 SHALL 呈现为读与写的复合赋值形

当一次 `dup`/`dup_x1` 的两个副本分别是一成员**读**（getfield）与**写**（putfield）的 receiver、读的值是写值的计算依赖（同一基本块、读紧接副本之后）、且 receiver 源可被文本重写（常量、局部读、及其上的纯运算）时，系统 SHALL 把该读改写呈现为一条赋值语句 `receiver.field = receiver.field <op> value;`——`+=`/`-=` 的既有 int 形仍由既有更新规则呈现，`String` 字段的 SB 链形（`field += "…" + x`，javac 发 `dup_x1`）SHALL 把该链折回 `+` 呈现。receiver 源不可重写（调用结果等）、读与写不是同一成员、或副本存在其它消费时 SHALL 保持既有拒绝。

#### Scenario: String 累积字段形恢复

- **WHEN** `String field; SC add(String x){ field += "[" + x + "]"; return this; }` 经 `class-source` 呈现
- **THEN** 恢复为 `this.field = this.field + "[" + x + "]";`、整方法 0 引注；`new SC("f").add("x").add("y").field` 的可编译错面（`f` vs `f[x][y]`）关闭，整类编译运行输出与原 class 一致

#### Scenario: 位运算复合恢复

- **WHEN** `int flags; void enable(int b){ flags |= 1 << b; }` / `void disable(int b){ flags &= ~(1 << b); }` 经呈现
- **THEN** 恢复为 `this.flags = this.flags | 1 << b;` / `this.flags = this.flags & (1 << b ^ -1);`、0 引注，行为与原 class 一致

#### Scenario: 不可重写 receiver 与异成员保持拒绝

- **WHEN** receiver 副本的源是调用（`holder().ia |= 1`）或读/写成员不同经呈现
- **THEN** 保持既有拒绝（整方法引注），不呈现任何赋值

### Requirement: CharSequence 实参 SHALL 按封闭实现者表扩宽

当调用的参数声明为 `java.lang.CharSequence` 且实参呈现类型是 release 8 javadoc 声明的 CharSequence 实现者（`java.lang.String`、`java.lang.StringBuffer`、`java.lang.StringBuilder`、`java.nio.CharBuffer`——封闭四行，Segment 为 9+ 不入表）时，系统 SHALL 接受该实参并按既有 `cast_argument` 形呈现——与 java.util 集合表和 Throwable 通道**逐字同构**的第三张平台小表。

实参类型**不在**实现者封闭表（如 `Integer`→`CharSequence`）或目标是其它接口（如 `String`→`Runnable`）时 SHALL 保持既有拒绝。既有 `DIRECT_EDGES` 集合表与 `java_lang_throwable_widens` 通道 SHALL 逐字不变。表内容 SHALL 以 javadoc 为准逐一核对，SHALL NOT 凭记忆外推或加入 9+ 实现者。

#### Scenario: String.join 恢复

- **WHEN** `static String join(String[] xs){ return String.join("-", xs); }`（首参 String→CharSequence）经 `class-source` 呈现
- **THEN** 方法恢复 0 引注（修复前整方法拒绝）；整类渲染源集 `javac --release 8` exit 0、`main` 输出与原 class 逐行一致

#### Scenario: 非实现者与其它接口仍拒绝

- **WHEN** 实参 `Integer` 传 CharSequence 参数位，或 `String` 传 `Runnable` 参数位
- **THEN** 保持既有拒绝——表是封闭的 javadoc 事实，不是通用接口扩宽

#### Scenario: 姊妹通道零回退

- **WHEN** java.util 集合扩宽与 Throwable 扩宽的既有测试经运行
- **THEN** 全部通过——两条既有通道逐字不变

### Requirement: Class source preserves proved declaration annotation uses

类源码 SHALL 仅依据该类自身的 `RuntimeVisibleAnnotations` 和 `RuntimeInvisibleAnnotations` 属性呈现其类声明上的注解使用，MUST 保留每个属性内部的条目与具名值顺序、注解类型、元素名和值；无属性时 MUST NOT 根据类名、`Deprecated` 标记属性、注解类型声明或其它位置推断注解。可拼写值 MUST 在类声明前构成完整、合法的 Java 8 注解使用；某条注解的类型、元素名或任一值无法忠实拼写时 MUST NOT 输出该注解的部分源码，并 MUST 在类源码与结构化结果中明确记录这一拒绝。原始类声明事实及属性来源 MUST 保持可核对；类级处理 MUST NOT 改写字段、方法、参数或类型使用位置的注解。

#### Scenario: Runtime-visible marker annotation

- **WHEN** Java 8 类声明具有 `@Deprecated` 对应的运行时可见注解属性，且完整类源码可重新编译
- **THEN** 类源码写出 `@java.lang.Deprecated` 或等价拼写，重新编译后 `isAnnotationPresent(Deprecated.class)` 与原 class 同为 `true`

#### Scenario: Runtime-visible annotation with an enum element

- **WHEN** 注解类型声明的类自身带有 `@Retention(RUNTIME)`，属性写出 `value` 枚举元素
- **THEN** 类源码写出完整注解使用，重新编译后的 `getAnnotation(Retention.class).value()` 与原 class 同为 `RUNTIME`

#### Scenario: Runtime-invisible declaration annotation

- **WHEN** 类自身的 `RuntimeInvisibleAnnotations` 声明一条可拼写的类级注解
- **THEN** 类源码保留这条注解，且不把它声称为运行时可见；重新编译后的对应 class 属性保留注解类型与值

#### Scenario: Unspellable value remains one refusal

- **WHEN** 某条类级注解的一项值有合法原始属性事实，但无忠实的 Java 8 常量表达式，或同一类型重复出现而无法证明 Java 声明合法
- **THEN** 该注解整体省略并出现明确拒绝记录，其他独立且可拼写的类级注解仍按自身属性呈现；MUST NOT 输出部分元素或猜测归一化值

#### Scenario: Damaged or refused attribute read

- **WHEN** 类级注解属性内容损坏、深度超过受支持界限、预算拒绝或请求取消
- **THEN** 结果报告真实解析/执行停止及来源，MUST NOT 把未完成的属性读当成无注解的完整成功，也 MUST NOT 从其它属性补造注解使用

### Requirement: A proved Class constant is a Java class literal

合法 `ldc`/`ldc_w` 指向真实 Class 常量池项且类或数组类型可无歧义写出时，系统 SHALL 将该值恢复为 Java 8 的 `T.class`，保留它在返回、局部或调用参数位置的类型和值身份。其它常量种类不得因本要求被猜成类字面量。

#### Scenario: Reference, self and array classes

- **WHEN** 同一合法 class 的方法分别返回 `String.class`、本类 `.class`、`String[][].class` 与 `int[][].class`
- **THEN** 完整恢复源码 SHALL 可编译执行；每个返回值与原 class 为同一 `Class` 对象，数组层数和基本元素类型相同

#### Scenario: A class literal is a call argument

- **WHEN** 方法将一个由 `ldc Class` 产生的值传给可呈现调用，调用可观察地计数
- **THEN** 恢复源码 SHALL 把字面量放在原参数位置，调用执行一次，返回对象与原 class 相同

#### Scenario: Existing primitive and void class paths remain stable

- **WHEN** 普通 Java 8 编译的 `int.class` 和 `void.class` 通过既有静态 `TYPE` 字段产生
- **THEN** 恢复源码 SHALL 保留其可编译且值相同的既有结果，本要求 MUST NOT 伪造一条不存在的 `ldc Class`

### Requirement: Class literal recovery preserves evidence and refusal boundaries

Class 字面量 SHALL 由真实指令/池项来源锚定；无法验证池名、类型写法或类型限定符绑定时 SHALL 来源完整地拒绝，不产生歧义的 Java 文本。默认与完整来源请求 SHALL 给出相同正文，预算与取消 SHALL 沿既有停止合同生效。

#### Scenario: The type cannot be spelled or resolved without ambiguity

- **WHEN** Class 池名无法按合法 Java 类型呈现，或者当前 class 已读声明证明同名类型会把必要的限定符绑定到另一类且当前恢复无法安全避让
- **THEN** 系统 SHALL 保留实际 `ldc` 和消费位置的引用，MUST NOT 写出可能指向另一值的 `X.class`；同名局部变量在类型上下文中不应单独触发拒绝

#### Scenario: A non-Class constant is not admitted

- **WHEN** `ldc` 指向 MethodType、MethodHandle 或不可解析池项而非 Class 项
- **THEN** 系统 SHALL 保持现有来源完整的拒绝，MUST NOT 写成类字面量

#### Scenario: Source mapping and output mode

- **WHEN** 同一合法类字面量分别请求默认与完整来源证据
- **THEN** 正文 SHALL 一致，字面量的指令 BCI 与池项 SHALL 可追溯；较低预算或取消 SHALL 按已有停止结果返回

### Requirement: 类作用域构造参数的忠实泛型恢复

系统 SHALL 对已发布类泛型作用域、物理擦除一致且完整正文已证明的构造器参数恢复其 Signature。引用类变量的参数 MUST 保留原类 binder，MUST NOT 为同名类变量新增构造器形式类型参数。完整文本、物理成员身份、初始化与字段写顺序 SHALL 保持。

#### Scenario: 初始化后直接保存类变量参数
- **WHEN** Hold<T> 在 Object() 初始化后仅按原序执行 this 字段的原参数赋值，参数声明、字段身份及所有参数使用均获证明
- **THEN** 输出 SHALL 恢复 Hold(T) 与可安全发布的 T 字段；完整类 SHALL 在真实 javac8/javac23 的 debug/no-debug 四条腿重编、验证执行和泛型反射一致

#### Scenario: 数组、上界、多变量与宽槽
- **WHEN** 相同闭合正文使用 T[]、T extends Number、多类变量或 long/double 前缀参数，参数槽和类型擦除与原类一致
- **THEN** 输出 SHALL 恢复对应构造参数类型与 binder；long/double 不得使随后参数错位，字段值行为和声明泛型反射 SHALL 保持

#### Scenario: 类变量的未使用构造参数
- **WHEN** 已证明的 Object() 空体构造器声明类作用域 T 参数但不使用该参数
- **THEN** 输出 SHALL 恢复 T 参数，构造器形式类型参数数量 SHALL 保持为零

### Requirement: 构造参数与字段投影的单向源码证明

系统 SHALL 独立证明构造参数发布，再依据实际发布的参数类型决定字段投影。未发布的构造器 Signature MUST NOT 冒充实际源码参数；构造器发布 MUST NOT 依赖字段先投影，也 MUST NOT 因字段与参数擦除相同而合并不同 binder。

#### Scenario: 不同类变量写入字段
- **WHEN** CrossHold<T,U> 的 U 参数通过字节码中没有保留检查的源级 cast 写入 T 字段，且构造器的直接参数正文可独立证明
- **THEN** 系统 SHALL 允许恢复 U 构造参数并可靠拒绝不兼容的 T 字段投影；完整文本 SHALL 可编译且行为一致，不虚称该字段泛型反射一致

#### Scenario: 方法级同名类型变量
- **WHEN** 构造器声明自己的 T，与类 T 同名但 binder 不同
- **THEN** 系统 MUST NOT 把构造器 T 当成类 T；已有可证明的方法级构造器 SHALL 保持正确归属，其字段投影 SHALL 遵循真实赋值类型

### Requirement: 构造器证明不完整时保守且原子拒绝

系统 SHALL 只在完整正文证明覆盖全部构造器参数使用时改变声明。未知调用、改写参数、控制流汇合、异常处理、非 Object 前导、this 委派、字段身份不闭合或源码作用域不可用 SHALL 保持明确拒绝。预算和取消 SHALL 传播既有停止状态，MUST NOT 发布半个声明或丢失字段写。

#### Scenario: 未证明正文和继承前导
- **WHEN** 构造器含参数改写、phi/call RHS、异常处理、非 Object 父类或 this 委派
- **THEN** 本片新增路径 SHALL 不发布泛型参数，原正文、物理参数与拒绝来源 SHALL 保留；不能把响亮拒绝计为完整恢复

#### Scenario: 停止不冒充完成
- **WHEN** 候选提取、作用域/字段证明或源码发布遇到预算或取消
- **THEN** 系统 SHALL 保持停止状态和成员级原子性，未完成构造器 Signature MUST NOT 参与后续字段赋值证明

#### Scenario: 未证明的 this 委派调用目标
- **WHEN** 原 Object 参数的 this 委派调用者指向可独立恢复 T 的构造器，但调用实参源码类型尚未证明，或实际构造接收者身份未知
- **THEN** 新增 class-scope 目标投影 SHALL 保持物理参数与明确拒绝，完整类 SHALL 保持基线可编译和行为；系统 MUST NOT 仅凭物理 descriptor/arity 发布目标泛型参数

#### Scenario: 独立 raw new 调用不冒充 this 委派
- **WHEN** 同类构造调用的唯一 SSA 接收者是独立 new-site，实际源码以 raw 类分配且既有完整绑定证明成立
- **THEN** 系统 SHALL 保持该构造器类作用域参数恢复，不得仅依据 caller 为构造器或常量池引用把它当作 this 委派

#### Scenario: 既有候选消费者
- **WHEN** 同次输出还进行匿名类构造前导隐藏或静态成员空构造器证明
- **THEN** 直接字段赋值候选 MUST NOT 被当作可隐藏的空体或完整 super 转发；已有冻结成员类、匿名类与方法级泛型构造器行为 SHALL 保持

### Requirement: Common instance array initializer projection

系统 SHALL 在普通类全部构造器与字段信息完整、且每个构造器直接调用super后拥有相同连续实例数组初始化前缀时，把已证明的一维primitive数组初值呈现为字段声明初值，并仅从各派生构造器正文移除对应赋值。系统 MUST 保持原字段类型/flags、每实例新数组、元素及构造器主体的求值和异常次序，保留原物理方法与指令来源。

#### Scenario: Identical effectful array prefix in every direct-super constructor
- **WHEN** 两个或更多已完整恢复的direct-super构造器立即赋值相同数组初值，元素包含同目标且同实参的static调用，其后构造器主体不同
- **THEN** 系统 SHALL 将共同数组初值写入一个字段声明，保留各super及其后不同主体，完整重编运行的每次调用数、数组值/身份和raw输出与原程序一致

#### Scenario: Literal and final arrays retain per-instance allocation
- **WHEN** 一个或多个direct-super构造器有可证明共同primitive数组字面量前缀，字段可为final，且字段顺序与写入顺序一致
- **THEN** 系统 SHALL 呈现数组初值并保持final属性，各次构造分别分配原程序对应的新数组，不得共享数组或产生标量常量变量阶段变化

#### Scenario: Equal call shape with different arguments
- **WHEN** 不同构造器的数组元素调用同一方法但实际参数不同，或数组类型/值/顺序不同
- **THEN** 系统 MUST 保留各构造器原赋值，不得仅凭opcode、目标名字或调用形状合并初值

#### Scenario: Constructor group is incomplete or unsafe
- **WHEN** 任一构造器this委托、信息不完整、漏写/重复写、依赖参数或this/field读取、存在handler、初值不紧邻super、不同前缀或声明顺序无法保留
- **THEN** 系统 MUST 不提交共同数组初值和相应构造器删除，沿既有呈现保留物理输入及明确的执行状态

#### Scenario: Stop and evidence selection preserve atomic presentation
- **WHEN** 共同初值分析/发射遇预算限制或取消，或同一输入分别选择默认与完整证据输出
- **THEN** 系统 MUST 不发布部分字段或仅部分构造器编辑，保持准确Stop；证据选择不得改变准入结果或完整恢复正文

### Requirement: Comparable 实参 SHALL 按封闭实现者表扩宽

当调用的参数声明为 `java.lang.Comparable` 且实参呈现类型是 release 8 javadoc 声明的 java.lang 内 Comparable 实现者（`String`、`Byte`、`Short`、`Integer`、`Long`、`Float`、`Double`、`Character`、`Boolean`——封闭 9 行）时，系统 SHALL 接受该实参并按既有 `cast_argument` 形呈现——与 java.util 集合表、Throwable 通道、CharSequence 表**逐字同构**的第四张平台小表（含装箱参与的调用点：`int` 实参经既有装箱呈现后入表判定）。

实参类型**不在**封闭表（如 `Object`→`Comparable`）时 SHALL 保持既有拒绝。java.lang 之外的 JDK Comparable 实现者（`java.math` 等）SHALL NOT 入表（未实测）。用户类的 Comparable 实现走既有 snapshot 通道 SHALL 不变。

#### Scenario: 泛型方法调用点恢复

- **WHEN** `static <T extends Comparable<T>> T max(T a, T b)` 的调用点 `max("a","b")` 与 `max(1,2)`（擦除参数 Comparable；String 直传/int 装箱 Integer）经 `class-source` 呈现
- **THEN** 两调用点恢复（0 引注，cast 形呈现）；整类渲染源集 `javac --release 8` exit 0、`main` 输出与原 class 逐行一致

#### Scenario: 非实现者仍拒绝

- **WHEN** 实参 `Object` 传 Comparable 参数位
- **THEN** 保持既有拒绝——表是封闭的 javadoc 事实

#### Scenario: 姊妹通道零回退

- **WHEN** java.util 集合、Throwable、CharSequence 三条通道的既有测试经运行
- **THEN** 全部通过——既有通道逐字不变

### Requirement: Proven compound additions to field and array lvalues

当 Java 8 方法中实例 `int` 字段或 `int[]` 元素的复合加法写入可由输入指令、成员/数组类型和数据流完整证明时，恢复层 SHALL 生成语义等价的 `+=` 语句。该语句 MUST 对接收者、数组和索引各求值一次，MUST 在右侧表达式之前取得左值旧值，并在右侧之后写回运算结果。证据不足时 MUST 保留被拒绝的读取、复制、右侧效果、运算和写入及其物理来源，MUST NOT 用丢失写入或重复求值的简单赋值冒充恢复。

#### Scenario: Instance field receiver and right side have effects
- **WHEN** 一次实例 `int` 字段复合加法的接收者与右侧各调用一个可观察方法，且两个字段访问指向同一已证明成员
- **THEN** 生成的完整类编译运行后 SHALL 与原 class 具有相同字段值、调用次数和调用顺序；接收者与右侧均各执行一次

#### Scenario: Array index and right side have effects
- **WHEN** 一次 `int[]` 元素复合加法的索引与右侧各调用一个可观察方法，且读取与写入消费同一数组/索引身份
- **THEN** 生成的完整类编译运行后 SHALL 与原 class 具有相同元素值和调用次数，数组及索引只求值一次

#### Scenario: Right side mutates the same lvalue
- **WHEN** 字段或数组元素的右侧方法在返回操作数前改写该左值
- **THEN** 生成代码 SHALL 使用右侧调用之前取得的旧值进行加法，并在右侧结束后写回结果

#### Scenario: Compound update fails before the right side
- **WHEN** 字段接收者为 null，或数组接收者为 null、索引越界
- **THEN** 生成代码 SHALL 在与原 class 相同的阶段抛出相同类别的异常，MUST NOT 执行尚未到达的右侧方法

#### Scenario: Unproved update chain
- **WHEN** 字段身份、数组/索引身份、复制值、类型或消费链任一条件不能证明，或者复制值另有消费者
- **THEN** 恢复层 MUST 保守引用整条受影响链及可观察生产者，MUST NOT 输出声称单次求值的 `+=` 或造成重复求值的 `=` 正文

#### Scenario: Origins and bounded output
- **WHEN** 调用方请求默认或完整来源，或在复合更新中耗尽正文/来源预算或取消任务
- **THEN** 两种来源模式 SHALL 保持同一正文，并为实际接收者、索引、读取、运算、写入和右侧消费者保留原始 BCI/成员来源；停止 MUST 遵守既有停止契约，不交付部分声称完整的更新

### Requirement: 已证明的字符串拼接作为对象构造实参

当已证明的字符串拼接链是对象构造器的真实实参，且其求值范围、唯一消费和异常范围可完整证明时，系统 SHALL 将该链呈现在对象构造表达式的实参位置。恢复结果 MUST 保持外层分配、内层拼接、构造器调用及最终消费的原有顺序和次数；证明不完整时 MUST 保留相关物理来源，不得将独立效果折入实参。

#### Scenario: 拼接实参的对象被抛出

- **WHEN** Java 8 字节码先分配异常对象，再计算字符串拼接实参并调用其构造器，最后抛出该对象
- **THEN** 完整类源码 SHALL 可用 Java 8 编译，执行时抛出原消息对应的异常，且拼接及构造均只发生一次

#### Scenario: 拼接实参的对象被返回

- **WHEN** 相同的构造形态以返回新对象作为最终消费
- **THEN** 完整类源码 SHALL 可用 Java 8 编译，返回对象的消息与原 class 一致，且不得丢失返回或重复分配

#### Scenario: 相邻已支持构造与拼接保持原行为

- **WHEN** 构造器接收常量或直接参数，或者已证明的字符串拼接直接被返回
- **THEN** 系统 SHALL 继续呈现原有完整语句，默认与完整证据模式的正文一致，并保留真实指令来源

#### Scenario: 不能证明的嵌套效果被拒绝

- **WHEN** 内层分配未被证明为该构造器的实际实参链、链的结果有多个消费者、链跨越构造范围或异常处理边界，或其中含独立 void 效果
- **THEN** 系统 MUST NOT 将其当作构造实参；保守结果 SHALL 保留涉及的分配、效果、调用及消费者的来源和拒绝原因

### Requirement: 共享 finally 中的拼接返回值在清理前求值

系统 SHALL 在三行共享异常处理与三份相同清理均已证明时，允许具名 catch 的保存返回值来自完整受证的 Java 8 字符串拼接，并输出可重编的 `try`/具名 `catch`/唯一 `finally`。拼接及其可能抛出的操作 SHALL 在该 catch 的保护范围内、在清理前且仅执行一次；正常返回、具名 catch 返回、清理异常覆盖与原异常重抛 MUST 与原 class 一致。系统 SHALL 为拼接、两份保存返回、三份清理及异常行保留物理来源。

#### Scenario: 固定拼接返回和三份字段清理
- **WHEN** 原 class 的正常路径保存字面量返回，具名 catch 路径先计算 `"caught:" + error.getMessage()` 再保存返回，两条路径及共用异常 handler 各有一份相同字段清理
- **THEN** 输出可重编的唯一 `finally`；正常路径与具名 catch 路径均只清理一次，返回值、计数及异常路径与原 class 一致

#### Scenario: 拼接生产者不完整或不唯一
- **WHEN** 返回值的生产者并非完整受证的字符串拼接、保存值被另一消费者使用、拼接的任一指令不在该具名 catch 的保护范围，或者求值被移到清理后
- **THEN** 系统 MUST 拒绝将该路径折叠为共享 `finally`，保留可定位的字节码拒绝证据

#### Scenario: 三行及异常优先级改变
- **WHEN** 异常行顺序、范围或目标变化，三份清理效果不同，或拼接抛错不再由原共用 handler 清理
- **THEN** 系统 MUST 拒绝输出这一共享 `finally`，不得吞掉、重复或提前执行清理

#### Scenario: 停止与输出原子性
- **WHEN** 证明、构建或输出过程中被取消或耗尽适用预算
- **THEN** 系统 MUST 返回停止状态，不得发布半个结构化方法或无来源的语句

### Requirement: 两份条件清理恢复为唯一 finally

系统 SHALL 在单一 catch-all 行、正常与异常完成路径的有界条件清理副本、原异常重抛及所有边均被证明时，输出一个可重编的 `try/finally`。每次进入 finally SHALL 重新读取用于判空的字段，再在非空臂独立读取调用接收者；系统 MUST 保留每份副本的读取次数、条件、调用次数、异常覆盖和物理来源。不能证明时 MUST 保守拒绝。

#### Scenario: 正常与异常路径各执行一次条件清理
- **WHEN** 受保护正文正常完成或抛错，两份清理均执行 `if (t != null) t.doFinally()`，且清理在 catch-all 保护范围外
- **THEN** 输出唯一 `finally`；无字段、普通正文、正文把字段置空、正文抛错等路径的调用次数和结果与原 class 一致

#### Scenario: 清理异常覆盖正文异常
- **WHEN** 正文先抛一个异常而异常路径的 `doFinally()` 又抛另一个异常
- **THEN** 生成源码 MUST 传播清理异常；清理正常完成时 MUST 重抛最初正文异常，不得更换对象或消息

#### Scenario: 两次字段读取不能合并
- **WHEN** 每份清理先读取字段用于判空，然后再次读取字段作为调用接收者
- **THEN** 输出 MUST 保持这两个读取及其顺序，不能把第一次读取缓存为第二次调用的接收者

#### Scenario: 清理副本或保护范围不一致
- **WHEN** 两份清理使用不同字段、判空方向、调用目标或分支出口，存在外部入口/额外退出，或者 catch-all 覆盖任一清理指令
- **THEN** 系统 MUST 拒绝折叠这两份清理，保留可定位的字节码与异常行证据

#### Scenario: 停止与原子性
- **WHEN** 证明、区域构造或输出期间被取消或耗尽适用预算
- **THEN** 系统 MUST 返回停止状态，不得发布半个 finally、丢弃清理效果或伪造来源

### Requirement: Proven two-arm stack values recover as one conditional expression

当现有 `if` 区域与 SSA 共同证明一个栈汇合值仅来自 true/false 两臂、没有额外入口，并在一个已支持位置被消费时，系统 SHALL 将测试与两臂值恢复为 Java 条件表达式。

#### Scenario: Return, local, arithmetic and argument consumers

- **WHEN** 两臂分别产生同型且可呈现的值，汇合值随后被 return、局部写入、算术或调用参数消费
- **THEN** 系统 SHALL 在该消费位置输出可编译的条件值，并让两臂中只有实际选中者求值一次

#### Scenario: Reference, null and overload target

- **WHEN** `null` 与已证明的引用类型构成条件值，或条件值成为有重载的调用参数
- **THEN** 条件值及必要的现有目标 cast SHALL 保持字节码 Methodref 的静态选择，不允许重编译后选到另一重载

#### Scenario: A proved boolean branch value initializes a field

- **WHEN** 两臂各自产生可按目标 `Z` 字段上下文证明的布尔值（如 `0`/`1`），汇合值由同一方法的真实 `putstatic`/`putfield` 唯一消费
- **THEN** 系统 SHALL 在该字段写入位置表达条件值，并保持声明类型、final 赋值规则、测试与选中臂的求值顺序；MUST NOT 将任意整数 Phi 当成布尔值

#### Scenario: Non-0/1 Phi inputs stored to a boolean field

- **WHEN** 验证器接受的 class 在同一双臂汇合后向 `Z` 字段写入整数 `2` 或 `3`，原类的 `-ea`/`-da` 输出与使用 `0`/`1` 的 class 相反
- **THEN** 系统 MUST NOT 仅因目标 descriptor 是 `Z` 就将两臂拼写为布尔字面量；若无法证明精确等价的 Java 表达式，SHALL 保留原写入与汇合的拒绝及来源

#### Scenario: Assertion-status field keeps its actual class literal

- **WHEN** Java 8 类的合成 `Z` 字段在 `<clinit>` 中由 `desiredAssertionStatus()` 的分支汇合值写入，且输入 class 可能把调用接收者写成当前类或另一个类的 class literal
- **THEN** 条件值与字段赋值 SHALL 保留输入 class 实际引用的类、真实 `putstatic` 目标及 `-ea`/`-da` 下的求值门控；系统 MUST NOT 仅凭 `$assertionsDisabled` 名字或断言形状改写为源级 `assert` 并改变选择性启停时的行为

### Requirement: Conditional values preserve effects, refusal and evidence

条件值恢复 SHALL 保持测试、臂与消费者的执行/来源顺序，并受既有预算及取消约束。

#### Scenario: Selected arm alone controls effects and exceptions

- **WHEN** 两臂的 helper 分别记录调用或抛出不同异常
- **THEN** 重编译后的完整类 SHALL 与原 class 的返回值、trace、调用次数、异常类别及消息逐项一致；未选臂 SHALL 不执行

#### Scenario: Unproved joins remain refused

- **WHEN** Phi 有外部或多于两个前驱、属于循环/switch/异常边界，臂内有不可折叠独立语句，或类型与最终消费位置不能证明
- **THEN** 本项条件值规则 SHALL 拒绝将该汇合认作双臂 `?:`；若没有另一条已证明的恢复路径，系统 SHALL 保留真实测试、生产者、跳转与消费者 BCI 的完整拒绝，不输出语义不明的条件值或半成品 Java 正文

#### Scenario: Bounded all-or-nothing publication

- **WHEN** 证明、构建或发射途中触发预算/取消，或某臂生产者无法安全表达
- **THEN** 系统 SHALL 沿现有停止/拒绝通道结束；成功时默认及完整证据的正文一致，源映射可查每个真实 BCI，生产者只出现一次

### Requirement: 构造对象与谓词分支的二层双出口循环恢复

对于 Java 8 的受证二层条件分支，若内层一臂为空值赋值，另一臂含双出口无限循环，其中一个出口完整构造并保存对象、另一个出口在循环体中保存数组元素后经有序虚调用谓词决定，系统 SHALL 在两出口和空臂的局部值、内外汇合、每次调用与物理来源均闭合时输出可重编的结构化源码。构造、谓词和后继调用 MUST 只在原物理路径按原次数执行；任何必要证据不闭合时 MUST 保留整个相关区域的可定位物理引用。

#### Scenario: 固定 TestNotIndexedLoop 完整类
- **WHEN** 输入为固定 JADX `TestNotIndexedLoop` 对应的 `NotIndexedLoop` Java 8 class，分别以 null、空数组、含 `f` 数组及含 `h` 数组运行完整重编类
- **THEN** Jarde 完整源码 SHALL 在 Java 8 下重编并经 `java -Xverify:all` 输出与原 class、固定 JADX 相同的 `null / null / f / h`；目标方法没有 `@bytecode`，含唯一 `while (true)` 而不伪造索引 `for`，全部已消费物理 BCI 的来源和结构所有权可追溯

#### Scenario: 构造身份或效果顺序不闭合
- **WHEN** 分配、复制、构造与保存不是同一受证对象，构造参数增加未证明的效果，或构造值在保存之外另被消费
- **THEN** 系统 MUST 拒绝该循环折叠，不得丢弃或重复构造效果，也不得把未初始化对象呈现为源码值

#### Scenario: 谓词调用链或出口边界不闭合
- **WHEN** 数组元素、局部保存、接收者、`getName`/`equals` 调用结果与分支之间出现额外消费者、效果或不同目标，或循环增添入口、出口及异常边
- **THEN** 系统 MUST 拒绝该循环折叠，保持原求值顺序、可定位来源与安全引用

#### Scenario: 两层值汇合缺少唯一链路
- **WHEN** 内层三来源值经中间块转送到外层汇合，但转送、外层空值输入、判空或返回读取不能证明为同一值链，或任一汇合出现额外入边
- **THEN** 系统 MUST 拒绝相关二层结构，不得扩大局部词法范围或推测缺失值

#### Scenario: 已验收切片及停止状态
- **WHEN** 输入为既有双出口循环、二层空臂三来源汇合或其负例，或证明在预算耗尽、取消时停止
- **THEN** 既有可编译结果及拒绝边界 SHALL 保持；停止 MUST 不发布半份循环、局部值或来源图

### Requirement: 普通构造参数 SHALL 保留已证明的数值转换

对普通构造表达式中属于实际参数求值的显式JVM数值转换，若构造身份、求值位置、一元输入及Java源类型均可证明，系统 SHALL 在对应参数中保留该转换及准确constructor实参类型。转换链 SHALL 保持逐层语义，不因首尾类型相同或widening删除中间转换。系统 SHALL 保留每条转换、参数生产者和构造器的完整物理来源。

#### Scenario: 五种wrapper数组元素

- **WHEN** 完整fresh数组家族中Byte、Short、Long、Float、Double构造参数各含可观察参数调用和明确数值转换，且数组/构造闭合与赋值兼容均有证据
- **THEN** 全部生成源码隔离重编、验证运行，实际对象、值和原始stdout/stderr与原程序一致，参数调用与构造器各按原次序执行一次

#### Scenario: 普通返回构造和舍入转换链

- **WHEN** 普通new的构造参数中包含已证明的转换链及可观察生产者
- **THEN** 完整源码保留中间cast和真实求值位置，输出值和效果次数、顺序与原始程序一致

#### Scenario: 不属于实参的转换保持拒绝

- **WHEN** 构造区间内存在不属于实际参数依赖的转换、独立语句或不可证明的共享消费
- **THEN** 系统不借数值转换的分类授权效果移动或重复计算，保留原始生产者及明确拒绝，不发布半份Java正文

#### Scenario: Boolean与矛盾源类别

- **WHEN** JVM栈类别允许某转换但其输入无法证明为对应Java数值类别，或被呈现为boolean
- **THEN** 完整Java正文保持拒绝，真实结构与字节码来源仍可查询，不把栈Int当作Java数值类型证明

#### Scenario: 停止不产生半正文

- **WHEN** 转换依赖读取、构造验证或呈现受到取消、工作或深度预算停止
- **THEN** 生产普通构造入口 SHALL 使用本次共享Budget在已有验证器的实际读取处计费，并准确传播停止结果及位置；停止后不发布局部Sites或进入正文构建，不把未完成的构造参数或空体计作恢复成功

### Requirement: 协变数组异型存入的宽化呈现

当数组元素存入的接收者是引用数组、其呈现组件型与存入值类型不兼容（协变存入形）时，系统 SHALL 将该存入点的访问接收者宽化为 `Object[]` 呈现（`((Object[]) local)[idx] = value`），保持编译性与运行时数组存入检查语义。

#### Scenario: 协变存入主锚
- **WHEN** 输入为固定 `AS`（`Object[] a = new String[2]; a[0] = Integer.valueOf(1)` 形，`javac --release 8`）的 class 并恢复
- **THEN** 存入 SHALL 可编译（剥离编译 exit 0）且 `-Xverify:all` 运行时 ASE 触发与原类一致

#### Scenario: 同型与兼容存入零回退
- **WHEN** 接收者组件型与值类型兼容
- **THEN** 渲染 SHALL 逐字节不变

#### Scenario: 非引用数组不适用
- **WHEN** 接收者是基本型数组或非数组
- **THEN** 现有呈现/拒绝 SHALL 保持

### Requirement: 子数组初始化器 SHALL 使用已证明的赋值兼容关系

当子数组值是父数组对应元素写入的唯一完整表达式，且真实类型可证明赋值给父组件时，系统 SHALL 恢复完整嵌套Java数组初始化器。系统 MUST 保留每层实际数组类型、每次构造/调用/写入的求值顺序、次数、异常与物理来源；父组件与子数组实际类型不相同 SHALL NOT 单独构成拒绝理由。

#### Scenario: 平台数值和接口子数组

- **WHEN** 完整Java家族把Integer[]/Long[]写入Number[][]，或把ArrayList[]/HashSet[]写入Collection[][]，且唯一消费、效果和实际赋值关系均有证明
- **THEN** 生成完整嵌套initializer，全部生成源隔离重编与验证运行的实际exit/stdout/stderr与原程序一致，子数组和元素保持原顺序且每个生产者只执行原次数

#### Scenario: 选中家族的间接继承关系

- **WHEN** DerivedA经Mid继承Base，DerivedB直接继承Base，完整选中家族把两种子数组写入Base[][]，并在各确切store位置证明对应类型关系
- **THEN** 恢复完整Java正文，保留两条继承链所依赖的事实与各allocation/constructor/store来源，完整家族重编和运行一致

#### Scenario: 缺少继承中间类或错误证明

- **WHEN** 某个store的source/target关系未知、证明锚定其他BCI或类型pair，或选中家族缺少所需Mid头部
- **THEN** 不从类名或另一个元素的成功猜测关系，完整方法保持拒绝并保留真实来源，不把局部initializer或结构记录计为Java成功

#### Scenario: primitive数组关系与运行时类型检查

- **WHEN** 子数组涉及primitive leaf、rank不同或实际不兼容的verifier-valid引用store
- **THEN** 仅接受Java已有数组赋值关系；不把int[]协变成long[]，不删除实际ArrayStoreException检查，不因结构可组合而生成语义不同的成功initializer

#### Scenario: 额外读取或不闭合效果

- **WHEN** child retained value有额外reader、store顺序被改动，或child到parent消费区间含不属于表达式的效果
- **THEN** 保留既有拒绝，不复制child表达式、不重排元素、不发布一半父子组合，不丢失失败区域的生产者与来源

#### Scenario: 预算或取消中止组合

- **WHEN** 嵌套组合的结构证明或正文构建受本次共享预算/取消停止
- **THEN** 准确报告停止原因与位置，不发布未闭合组合或半份Java正文，不绕过深度上限，不把空体或结构记录计为恢复成功

### Requirement: 跨保护区域局部的数组元素写值可呈现

系统 SHALL 在跨保护区域局部的内联写值树含同块数组元素读（数组操作数与下标树均在既有白名单内、值单用途、求值区间封闭）时，将该写值判为可呈现，使循环累计数组元素且体内含 try/catch 的方法完整恢复。共享元素值、跨块读或区间插副作用指令的写值 SHALL 保持既有拒绝；无保护区域的对照 SHALL 逐字不变。

#### Scenario: 循环累计 + try/catch 恢复

- **WHEN** `for (int i = 0; i < a.length; i += 2) { sum += a[i]; try { sum += risky(a[i]); } catch (E e) { sum -= 1; } }` 三方 Java 8 重编运行
- **THEN** 方法完整恢复，正常与注入异常路径 `java -Xverify:all` 与原 class 一致

#### Scenario: 对照与负例不变

- **WHEN** 输入为无保护区域的同表达式对照，或共享/跨块/插副作用的写值形态
- **THEN** 前者与本变更前逐字一致；后者保持既有拒绝与诊断

### Requirement: 构造器合成存重排仅在 super 不可能虚分派时进行

系统 SHALL 仅在构造器的 super 调用目标恰为 `java/lang/Object.<init>()V`（owner 与 descriptor 双匹配）时，把 pre-super 的合成字段直传存组移至 super 之后呈现；super 目标为任何其它类时 SHALL 保持既有逐字呈现与诊断，不得重排、不得改为整方法拒绝、不得丢弃该构造器。已重排的正例呈现 SHALL 逐字不变；系统 SHALL NOT 产出"可编译且行为不同"的构造器文本。

#### Scenario: 构造期虚分派反例不重排

- **WHEN** `AnonymousSuperDispatch$1`（`putfield val$captured` → `invokespecial Base.<init>`，Base ctor 内 `invokevirtual observe()` on `this`）经三方 Java 8 重编运行
- **THEN** 呈现保持捕获写入早于 `super()` 的原顺序，且该文本要么不可编译、要么运行保持 `visibleDuringSuper=true`——不得出现可编译且 `visibleDuringSuper=false`

#### Scenario: 任意非 Object super 不重排

- **WHEN** 输入为 super 目标非 `java/lang/Object.<init>()V` 的捕获型构造器（`anonymous-super-args/AnonymousSuperArgs$1`、`anonymous-capture/AnonymousCaptureCases$1`，及生成器构造的用户类 super 负例）
- **THEN** 呈现为捕获写入早于 `super()` 的逐字节序，带既有诊断（不可编译是如实登记状态，见 design 决策 2），且行为与原 class 一致

#### Scenario: Object super 正例仍重排

- **WHEN** 输入为 super 目标 `java/lang/Object.<init>()V` 的捕获型构造器（C1/C2 家族与 `capture_ctor_class` 生成的全部正例）
- **THEN** 输出与本变更前逐字一致（`super();` 首句、合成字段写入其后）

### Requirement: Debug names preserve proven distinct reference lifetimes

当一个非参数、非资源局部槽有不同确切引用类型的多段生命周期，定义、现有读取、引用别名存活和正常控制流均已证明彼此独立，而且调试局部记录与这些身份一一对应时，恢复 MUST 保留不同变量身份及各自引用类型。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统判断引用局部生命周期的 debug names
- **THEN** 系统 MUST 满足以下全部约束：

当一个非参数、非资源局部槽有不同确切引用类型的多段生命周期，定义、现有读取、引用别名存活和正常控制流均已证明彼此独立，而且调试局部记录与这些身份一一对应时，恢复 MUST 保留不同变量身份及各自引用类型。同名调试记录 MUST NOT 把身份合并成导致 Java 类型冲突的一个变量；名称冲突允许使用现有确定性后缀。初始化写入可位于调试范围开始之前，其归属 MUST 来自值所有权，MUST NOT 按最近偏移猜测。 对没有局部读取的身份，MUST 另以唯一已证明的真实Store、下一decoded instruction与row.start严格相等、row包含于该身份范围证明初始化邻接；MUST NOT 要求编译器生成多余aload，也MUST NOT 仅按row排序为无读取身份附名。

#### Scenario: 完整契约 2

- **WHEN** 系统判断引用局部生命周期的 debug names
- **THEN** 系统 MUST 满足以下全部约束：

记录空缺、重叠、额外或不能一一匹配、读取所有权不明、旧引用跨越下一次定义、未支持控制流或类型证据不足时，恢复 MUST 沿既有保守路径处理，MUST NOT 仅凭名称或调试表宣称拆分成功。原始检查转换、raw 别名、调用目标、异常、集合状态和副作用位置 MUST 保留。没有调试信息时 MUST 保持已有身份证明和确定性名称行为。


#### Scenario: Equal debug names belong to different loop scopes

- **WHEN** 两个顺序循环复用同一个局部槽与调试名称，分别承载 Integer 和 String，所有读取及定义满足独立生命周期证明
- **THEN** 恢复 MUST 为两段生命周期发射类型正确的独立变量，MUST NOT 把 String 赋给 Integer；两个名称允许确定性后缀，完整输入中的其他方法必须保留

#### Scenario: Raw alias heap pollution retains its observable exception

- **WHEN** 通过 raw List 别名向 List<String> 写入 Integer，随后 String 检查转换抛出 ClassCastException
- **THEN** 恢复 MUST 保留 raw 别名和真实转换，MUST NOT 为泛型语法删除别名或转换；完整生成类能编译后，其异常、集合内容和副作用计数 MUST 同原类

#### Scenario: Ambiguous debug evidence cannot override value ownership

- **WHEN** 调试记录与定义身份无法一一匹配，或者旧引用经过 load/store/dup/checkcast/phi 跨越下一次定义边界
- **THEN** 恢复 MUST 拒绝该新拆分决定，保留既有可靠处理与物理来源；MUST NOT 用调试偏移覆盖实际值流

#### Scenario: Evidence selection and interruption preserve one decision

- **WHEN** default、all 或不选择调试证据的请求恢复相同方法，或者新增记录匹配工作遇到预算耗尽或取消
- **THEN** 完整请求 MUST 得到相同正文和物理身份；中止 MUST 发布既有停止，无部分变量身份、名称或来源

#### Scenario: Independent outer try refusal remains visible

- **WHEN** 同一完整类中的外层 try/foreach 方法仍未被结构化恢复
- **THEN** 对局部生命周期的改善 MUST NOT 删除或修补该方法，完整类编译失败和未运行状态必须如实记录；MUST NOT 因一个方法的类型错误消失宣称整个语法单元完成

#### Scenario: An unused loop binding still has a distinct reference identity

- **WHEN** 第二个顺序foreach的String变量只有初始化astore而没有aload读取，其SSA身份、alias存活和CFG均已证明，且唯一Store的下一decoded instruction恰为对应LVT row起点、row在身份范围内
- **THEN** 恢复 MUST 保留该身份及String初始化/checkcast效果，允许现有确定性名称后缀；非邻接row、跨身份范围或多个初始化owner MUST 拒绝新增附名，不改变无LVT行为

### Requirement: 普通构造参数 SHALL 组合已证明的直接数组表达式

当数组完整表达式的最终值正是普通构造调用的物理实参、只有该调用消费且求值区间、效果、异常归属和所有权均可证明时，系统 SHALL 将它呈现在相应构造参数中，保留每个长度、元素、分配和调用的单次执行、原始顺序、值及完整物理来源。支持范围 SHALL 由现有数组表达式证明决定，不得因长度非零、长度动态、元素为引用或维度较多而额外拒绝已有完整证明。

#### Scenario: 原始 TestFinally3 debug 与 noDebug

- **WHEN** 输入来自未改写的原始 TestFinally3 源码的两个 Java8 target profile，构造参数为新建空 byte 数组
- **THEN** 完整独立 TestCls 和包含该成员类的 owner 均保留所有方法并原样重编成功，隔离运行与原始类的固定行为一致，原有 finally 正文和其他方法保持正确

#### Scenario: 裸数组与动态多维分配

- **WHEN** primitive 或 reference 数组的动态长度、正长度或多维长度和直接构造消费满足完整表达式证明
- **THEN** 构造参数保留所有长度及求值次序，负长度和长度生产者异常在原位置发生，后续参数或构造器不得提前执行

#### Scenario: 已证明的初始化数组组合

- **WHEN** 初始化数组、子数组或包含已证明构造元素的引用数组具备闭合事实且其最终值唯一供给外层构造实参
- **THEN** 完整数组表达式与外层构造正确组合，各元素、嵌套构造和外层构造各执行一次，顺序、对象身份和来源不丢失

#### Scenario: 精确消费与异常边界

- **WHEN** 同一调用读取的值并非候选数组最终值，或存在额外消费、未闭合 store、无关效果、跨块、异常覆盖变化或所有权冲突
- **THEN** 系统不得仅凭调用 BCI 或数组分类接受该组合；无法证明时保留明确拒绝及实际来源，不发布改变语义的 Java 正文

#### Scenario: String 与其他普通构造使用相同完整证明

- **WHEN** String(char[]) 或其他普通构造的直接数组实参满足完整证明，包括有副作用的已证明元素以及构造结果存储后再返回
- **THEN** 系统 SHALL 按相同的值身份、求值和异常边界准入，不以历史常量元素或直接 return 特判额外拒绝

#### Scenario: 共享预算与原子停止

- **WHEN** 数组事实查找、实参身份扫描、依赖闭合、异常覆盖或呈现过程中发生预算、取消或期限停止
- **THEN** 系统按实际工作计费并保留真实停止原因与位置，不发布部分构造正文或映射，不把停止转成成功或普通不支持

### Requirement: A proved do-while body branch keeps its iteration semantics

唯一闩锁测试及循环体内分支的归属、汇合与跳转目标均已证明时，系统 SHALL 恢复可编译的 `do-while`，保持每轮体语句、条件求值及循环后的语句各自原有执行次数和顺序。内部分支的字节码形状不得仅因它位于循环头块就被当成第二个循环测试。

#### Scenario: A body branch skips to the latch

- **WHEN** 循环体内一条已证明的条件路径直接到达该循环唯一闩锁，另一条路径执行剩余体语句再到同一闩锁
- **THEN** 完整源码 SHALL 可编译，跳过路径不得执行被跳过的语句；允许写成等价的单臂 `if` 或 `continue`，每轮闩锁条件只求值一次

#### Scenario: A body branch exits this loop

- **WHEN** 循环体内一条已证明的条件路径经普通转移到达此层循环唯一出口，另一条路径执行剩余体语句及闩锁测试
- **THEN** 完整源码 SHALL 在该路径写出作用于此层循环的 `break`，不得在提前退出时执行剩余体语句或闩锁条件，出口之后的返回或语句只呈现一次

#### Scenario: A side-effecting latch stays at the latch

- **WHEN** 唯一闩锁条件读取一个每次调用都有可观察副作用的值生产者
- **THEN** 完整源码 SHALL 保留原 class 每次条件求值的调用次数、返回值及异常顺序，不得把条件移到体前或复制到提前退出路径

### Requirement: Unproved loop transfers remain explicit gaps

只有本层循环的唯一闩锁或出口可由同一正常流证明时，系统 SHALL 认领相应转移；不能证明的跳转、跨层退出或被其它结构截获的 `break` SHALL 留下包含真实分支、转移和必要生产者位置的拒绝证据，不得产生看似完整但执行路径不同的源码。

#### Scenario: A target is not the proved latch or exit

- **WHEN** 循环体一条转移的目标既不是该循环已证明的唯一闩锁，也不是已证明的此层唯一出口
- **THEN** 系统 SHALL 保留来源完整的拒绝，MUST NOT 把它猜成 `break`、`continue` 或 `return`

#### Scenario: Sources and bounded output agree

- **WHEN** 同一已证明的 `do-while` 分别请求默认与完整来源证据
- **THEN** 两种正文 SHALL 一致，分支、体语句、显式转移、闩锁及出口的真实 BCI SHALL 可追溯；预算或取消不足时 SHALL 经既有停止合同结束

### Requirement: 分配点双括号初始化呈现

当一个匿名子类（池名 `X$N`）的体是纯实例初始化块（无方法/字段声明）、其分配点是该值的唯一使用、且超类可拼时，系统 SHALL 在使用点呈现双括号源级形（`new Super(args…){ { body… } }`）并从文本消隐伴生类。

#### Scenario: 集合构建主锚
- **WHEN** 输入为固定 `DB`（无捕获与捕获双形，`javac --release 8`）的 class 并恢复
- **THEN** 分配点 SHALL 呈现双括号形且整类剥离编译后 `-Xverify:all` 输出与原一致（`2/z`）

#### Scenario: A 路径负例文本不变
- **WHEN** 伴生声明方法、分配多点使用或超类不可拼
- **THEN** 渲染 SHALL 保持 A 路径（重排 ctor）文本逐字不变

#### Scenario: 顺序敏感零回退
- **WHEN** 输入为构造期虚分派与 CST 序控制件
- **THEN** 既有行为 SHALL 逐字不变

### Requirement: 已证明的跨接收者父字段与方法转换保持物理绑定

系统 SHALL 仅在选中类层级、目标声明、物理引用、实际接收者或实参及逐点来源唯一吻合时，为 `B` 值生成访问 `A` 字段或调用接收 `A` 的方法所需的 Java 8 引用转换。生成源码 MUST 写入物理目标字段、调用物理目标方法且每个效果执行一次。证明缺失时 MUST 保留带来源的拒绝，不得靠同名字段、重载或文本 cast 猜测绑定。

#### Scenario: C 与 D 的四字段 setter 和根类调用
- **WHEN** 固定 `FieldCast` 类族中的 `C.set`、`D.set` 通过 `B`/`T extends B` 接收者写入 `A` 声明的 public、protected、包可见和 private 字段，并由根类三次以 `B` 调用私有 `bits(A)`
- **THEN** Jarde 的完整源码 SHALL 保持四个 `A` 字段和私有目标调用的物理绑定；即使隔离负例另有 `B` 同名隐藏字段也不得误绑，相关方法没有 `@bytecode`，且字段写入、调用的物理 BCI 均可追溯

#### Scenario: 不唯一或不合法的转换
- **WHEN** 所选父类、目标字段/方法的 owner、name、descriptor 或 flags、SSA 接收者/实参与物理指令不符，跨包源码访问不合法，或另一个重载会改变源码目标
- **THEN** 系统 MUST 不发布相应转换及依赖它的完整方法；原始 BCI 与拒绝原因仍可查询

### Requirement: 受证有正文的泛型 void 方法保留声明元数据

当方法 `Signature` 的参数化声明与物理 descriptor 的擦除一致，且完整正文的同 run AST/SSA 证明参数槽不被写入、所有参数使用均能以相同物理擦除类型安全呈现时，系统 SHALL 在 Java 8 源码中恢复该泛型方法声明。系统 MUST 不因泛型外观重写物理 SSA 类型或丢失源级反射元数据。若 class bound 含 `$`，系统仅可复用已选物理 descriptor 提供的相同参数源码拼写；当前选中 class 自己的唯一 `InnerClasses` 记录须证明当前类与 bound 名称具有相同 outer 和合法的直系 inner 名，且相关源码名均为合法 Java 标识符。该属性给出 nesting 声明事实，不代替 bound 定义的独立读取；不得仅凭字符串替换推导 nested source name。预算或取消停止 MUST 原子地保留物理声明，不得发布半截泛型头。

#### Scenario: D 的有副作用泛型 setter
- **WHEN** `D.set` 具有 `<T extends B> void set(T, boolean)` 签名，擦除为 `(B,Z)V`，且同 run 正文证书覆盖四次已证明的父类字段写入和 accessor 调用
- **THEN** 完整源码 SHALL 可重编、运行，反射所得类型参数、上界、泛型参数及物理参数类型与原 class 一致

#### Scenario: 签名或使用不闭合
- **WHEN** 类型变量未绑定、上界与擦除不符、正文把参数用在不兼容位置、重载目标无法唯一确定，或预算/取消中断证明
- **THEN** 系统 MUST 不发布看似完整但元数据或绑定错误的泛型声明，并保留可检查的拒绝或停止状态

### Requirement: 跨块条件拼接保持每次求值和结果顺序

当四段条件字符串沿唯一、无别名的构造链按次序追加时，系统 SHALL 将各条件、字段读取和最终字符串作为一个语义完整的 Java 8 方法恢复。每个条件及其值 MUST 在原有执行位置求值一次，不能吞掉调用、异常或其它可观察效果。

#### Scenario: bits 的四位字符串
- **WHEN** 固定 `bits(A)` 从 `A` 的四个 boolean 字段得到四个条件值并按顺序拼接
- **THEN** Jarde 完整源码 SHALL 可重编，原 class、固定 JADX、Jarde 对 `1111`、`0000`、混合位型产生相同字符串，四次读取和最终返回均有来源

#### Scenario: 构造链或条件值不唯一
- **WHEN** 构造器结果有别名、条件汇合值复用/交换、追加重载变化、独立效果或异常边进入链，或证明所需预算耗尽
- **THEN** 系统 MUST 保持拒绝或停止，不得输出改变求值次数或顺序的拼接

### Requirement: 固定 FieldCast 完整类族经整体语义验收

系统 SHALL 以固定 `TestFieldCast` 导出的全部物理类及所需接口为单一恢复对象验收，不以单个方法能打印代替类族可编译与运行。

#### Scenario: 原始、JADX、Jarde 的 Java 8 对照
- **WHEN** 固定源码以 `javac --release 8 -g:none` 编译，并分别从原 class、固定 JADX 和 Jarde 的完整源码重编后运行相同 Runner
- **THEN** 三方 `java -Xverify:all` 的标准输出 MUST 精确为 `runnable:1111:0000:1111:ClassCastException`，Jarde 对本类族相关方法无 `@bytecode` 或缺失返回，`D.set` 泛型反射信息与原 class 一致

### Requirement: dup-store 舞蹈 SHALL 按读者数双分支呈现

当一次求值后跟 `dup; istore x` 且 dup 值的另一份被恰一个消费方（条件/返回等）读取时，系统 SHALL 按 store 目标的后续读者数呈现：**零后续读者**（不可观察赋值）消除 store、表达式直接进消费位（与 jadx 同构）；**有后续读者**拆为 `x = <expr>;` 语句在前、消费位读 `x`。

dup 值存在**多于两个**消费方（store + 条件之外仍有栈残留读者）时 SHALL 保持既有拒绝。copy 值家族其它三形状（数组 dance、后缀旧值、putfield 链）的既有行为 SHALL 不变。

#### Scenario: 不可观察赋值消除

- **WHEN** `static boolean condAssign(int x){ return (x = x + 1) > 0; }`（参数槽赋值无后续读者）经 `class-source` 呈现
- **THEN** 恢复（如 `return arg0 + 1 > 0;` 同构形）、0 引注；整类渲染源集 `javac --release 8` exit 0、行为与原 class 逐行一致

#### Scenario: 有读者拆语句

- **WHEN** 赋值目标在条件之后仍被读取（局部变量形）经呈现
- **THEN** 拆为先赋值语句再条件（`local0 = …; return local0 > 0;` 同构）、行为一致

#### Scenario: 家族零回退

- **WHEN** 移位复合、NaN/Inf 除法编码、家族前三员既有测试经运行
- **THEN** 逐字通过

#### Scenario: 多读者仍拒绝

- **WHEN** dup 值在 store+条件外另有读者（负例）
- **THEN** 保持既有拒绝

### Requirement: 已证明的带效果双出口循环保持每条退出路径的效果

当 Java 8 方法含一个单入口、单回边循环，其头比较失败臂执行独占效果后退出，另一个体内比较臂不执行该效果而直达相同唯一后继时，系统 SHALL 仅在完整控制流、SSA 局部值和区域所有权证明闭合后输出 `while (true)`、体内条件和对应的 `break`。生成源码 MUST 保留头比较次数、每条路径的效果调用次数、局部结果和共同后继只执行一次。无法证明时 MUST 保留物理拒绝，不得把体内退出改走效果臂。

#### Scenario: 越界退出执行效果、命中退出跳过效果
- **WHEN** `EffectfulExits.pick` 的头部越界臂执行 `cost(7)` 并保存结果后退出，而体内命中 `3` 时直接退出，两臂只有 BCI 35 作为共同后继
- **THEN** 原 class、固定 JADX 和 Jarde 的完整 Java 8 源码重编并以 `java -Xverify:all` 运行，空数组、命中 3、未命中直至越界三组结果依次为 `8:1`、`3:0`、`8:1`，Jarde 方法无 `@bytecode`

#### Scenario: 额外边或值来源不闭合
- **WHEN** 效果块或直达出口多一个入边、两出口目标不同、存在异常 handler/额外回边或调用、SSA 在共同后继有未证定义/消费者，或预算/取消中断证明
- **THEN** 系统 MUST 不发布这个完整循环，保留拒绝与物理 BCI/停止状态，不静默省略效果或重复执行

#### Scenario: 已支持的纯双网关与普通循环不回归
- **WHEN** 输入是已证明的双纯 `goto` 出口或单出口 while/do-while 循环
- **THEN** 既有区域所有权、来源及 Java 8 运行行为 SHALL 保持；本项 Endless 准入不替代它们的证书

### Requirement: 空具名 catch 的三份调用清理恢复为唯一 finally

系统 SHALL 在 Java 8 方法的两条已验证异常行分别指向一个空具名 catch 和一个 catch-all、正常路径/具名 catch 路径/异常路径各有一份相同调用型清理、所有入口出口及原异常重抛均被证明时，输出可重编的一个 `try/catch/finally`。输出 SHALL 保持三条路径各自恰好一次清理、具名异常的吞掉行为、非具名异常的原值重抛、清理自身异常的覆盖优先级及所有物理来源。证明不足时 MUST 保守拒绝折叠。

#### Scenario: 正常完成与具名异常
- **WHEN** 受保护正文正常完成，或抛出被空 `catch (Exception e)` 捕获的异常
- **THEN** 清理各执行一次，正常路径正常返回，具名异常被捕获后正常返回，源码只含一个 `finally`

#### Scenario: 非具名异常与清理异常
- **WHEN** 正文抛出不被具名 catch 捕获的异常，或任一路径的清理调用抛出新异常
- **THEN** 清理正常完成时原异常对象被重抛；清理抛错时新异常覆盖先前异常，且清理不被该方法的空 catch 再捕获或重复执行

#### Scenario: 三份副本或异常边界不一致
- **WHEN** 任一清理副本的调用目标、参数、接收者、副作用顺序或返回形态不同，异常行范围/顺序/目标改变，清理进入自身保护区，或存在外部入口及额外出口
- **THEN** 系统 MUST 拒绝生成唯一 `finally`，保留定位到字节码及异常行的拒绝证据

#### Scenario: 停止与原子输出
- **WHEN** 证明、区域构造或源码输出期间取消或耗尽适用预算
- **THEN** 系统 MUST 返回停止状态，不得发布半个 `try/catch/finally`、丢失清理效果或伪造来源

### Requirement: TWR 包围 catch 子句体可含调用语句

系统 SHALL 在 TWR 的包围 catch 子句体语句为"非 void 调用后紧随丢弃其结果"（既有丢弃调用判据）时接受该子句。return 形与 void 调用形既有行为 SHALL 逐字不变；结果被消费或体含分支的形状 SHALL 保持既有拒绝。

#### Scenario: 调用语句 catch 体恢复

- **WHEN** `try (r) { … } catch (E e) { log.append("E"); }` 三方 Java 8 重编运行（含注入异常路径）
- **THEN** 子句体完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有与负例不变

- **WHEN** 输入为 return 形 catch 体、void 调用形，或结果被消费/体含分支
- **THEN** 前两者与本变更前逐字一致；后者保持既有拒绝

### Requirement: TWR 的包围具名 catch 恢复

系统 SHALL 在具名类型异常行完整覆盖 try-with-resources 降低的 claim 跨度（含资源初始化到清理链尾）、且其 handler 块在 claim 之外时，将资源声明与 `catch (E e) { handler 体 }` 一起呈现：try 头携带资源语义，catch 子句呈现 handler 体，全部行与块（含 handler）进入覆盖账本。catch-all 包围行、部分覆盖行、交叠 handler 或不可呈现 handler 体 SHALL 保持既有拒绝语义。

#### Scenario: 包围 catch 完整恢复

- **WHEN** 固定形态类（`try (T r = …) { … } catch (E e) { return "caught"; }`，含正文调用语句形态）三方 Java 8 重编运行
- **THEN** `try (…)` 与 catch 子句都完整呈现，正常路径续行、注入具名异常走 catch、清理异常传播、suppression 语义保留，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 非包围形状保持拒绝

- **WHEN** 包围行为 catch-all、只覆盖部分跨度、handler 与 claim 交叠，或 handler 体含分支/循环与双 catch
- **THEN** 维持 `jre_guard_unexplained_row` 或正文拒绝的既有诊断，不得呈现半个结构

#### Scenario: 无 catch 的 TWR 不变

- **WHEN** 输入为既有 TWR 家族（单/多资源、可空资源）
- **THEN** 输出与本变更前逐字一致

### Requirement: 枚举实参到 Enum 形参位的平台扩宽调用点恢复

jarde 对 `java.lang.Enum` 形参位上的枚举常量/枚举型实参调用点（擦除后 javac 发射 `checkcast java/lang/Enum`），SHALL 呈现无冗余 cast 的调用（如 `java.util.EnumSet.of(OB.Flag.A, OB.Flag.C)`），其三面判据（源形/池形/调用点描述符）一致。

#### Scenario: EnumSet.of 枚举常量形恢复
- **WHEN** 输入为固定 `OB` 的 `flags`（`EnumSet.of(Flag.A, Flag.C)` + retainAll + contains）的 Java 8 class 并恢复
- **THEN** 该方法 SHALL 恢复为 `EnumSet.of(...)` 调用无 `(java.lang.Enum)` cast 呈现；行为输出 `hasA/no` 与原 class 一致；诊断文本族不变

#### Scenario: 非枚举实参调用点零漂移
- **WHEN** 输入不含枚举实参的类（Objects.equals/hashCode/toString/deepEquals/requireNonNull+supplier 全形）
- **THEN** 渲染 SHALL 与修订前逐字节一致（扩宽表新增行不触碰无枚举路径）

#### Scenario: 真 Enum 型实参（枚举变量直传）恢复
- **WHEN** 实参本身已是 `java.lang.Enum` 声明类型（无 checkcast 发射）
- **THEN** 调用点呈现 SHALL 不引入新 cast（现状保持）

### Requirement: 构造实参与常量专属体的组合折叠

系统 SHALL 在枚举常量同时带构造实参与专属匿名体（`NAME(<args>) { <body> }`）时，按参数化后的常量体义务（子类/桥 ctor 接受既有实参 grammar、委托链逐参转发证明）折叠该常量：实参与体各自复用既有拼写。纯带体、纯带参能力 SHALL 逐字不变；义务不满足（转发链断、实参种类不符、体方法非 structured）SHALL 保持整组逐字段呈现。

#### Scenario: 混合常量折叠

- **WHEN** `ADD(1) { @Override … }, MUL(2) { … }, ID(0);` 家族三方 Java 8 重编运行
- **THEN** 三常量按源形态折叠，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 纯能力与负例不变

- **WHEN** 输入为纯带体、纯带参枚举，或义务不满足的混合形状
- **THEN** 前者与本变更前逐字一致；后者保持逐字段呈现与既有诊断

### Requirement: String 实参枚举常量体投影不得依赖字段名

系统 SHALL 在证明带一个 String 源实参的枚举常量体时，以**构造器字节码中 `putfield` 目标的已证字段名**为唯一权威来源，不得要求该名字等于任何固定字面量；发射的构造器文本 SHALL 用该已证字段名拼写赋值目标。已证字段名不可从证明结果取得、被该构造器写入的 String 字段不唯一、或该字段的既有属性检查（描述符 `Ljava/lang/String;`、owner 为本枚举定义、非 static/synthetic/隐式枚举成员、`ACC_PRIVATE`、有 `declaration`、无 markers）任一不成立时，系统 SHALL 保持物理类文本并记录拒绝原因，不得发射引用未经证明字段名的文本。

#### Scenario: 字段名非 `op` 的 String 实参枚举常量体可恢复

- **WHEN** 一个 Java 8 枚举有两个常量、各带一个可无损拼写的 ASCII String 源实参与常量专属体，其承载该实参的私有字段名为 `op` 以外的名字（如 `t`、`value`、`label`），完整源集经 `javac --release 8` 与 `java -Xverify:all`
- **THEN** 常量以源级常量列表形式呈现（`TIMES("*") { … }, DIVIDE("/") { … };`），构造器文本以已证字段名拼写赋值目标（如 `this.t = arg0;`），完整源集编译通过且运行结果与原 class 一致

#### Scenario: 字段名为 `op` 的既有锚呈现逐字节不变

- **WHEN** 冻结锚 `TestEnums2a/DoubleOperations`（字段名恰为 `op`）经同一投影
- **THEN** 其呈现与 `recover-proved-string-arg-enum-constant-bodies` 验收时的转录**逐字节相同**——该锚同时是"名字恰为 `op`"与"名字由字节码证明"两种实现的共同正例，故本片不得改变其输出

#### Scenario: 被写入的 String 字段不唯一时拒绝

- **WHEN** 枚举有两个私有 String 字段且构造器 `putfield` 写入的目标无法唯一确定（或该构造器写入多个 String 字段）
- **THEN** 保持物理类源码文本并记录拒绝原因，不产出半投影

#### Scenario: 已证字段名无法取得时拒绝

- **WHEN** 构造器 BCI 序列中 `putfield` 的目标字段名不在证明结果内可得（例如构造器 Code 不完整或该指令非 `putfield`）
- **THEN** 保持物理类源码文本并记录拒绝原因，**不得**回退到任何固定字面量字段名

### Requirement: Proved user static suffix of an enum initializer

当 Java 8 enum 的完整常量构造与 `$VALUES` 前缀后带有用户 `<clinit>` 后缀时，系统 SHALL 只在常量组、静态字段初始化及全部后缀语句的顺序和来源都被同次证据完整证明后，输出可编译的 enum 常量声明及等价静态初始化代码。首个有界切片覆盖：一个已准确声明的 Map 字段由无参构造建立，随后对 `values()` 的增强 for-each 按顺序把每个常量的 `name()` 和该常量实例写入 Map。源恢复 MUST 保持 enum 实例初始化、Map 创建、遍历和每次写入的顺序与次数；未解释指令、未知副作用、控制流/表不完整或预算停止时 MUST 原子拒绝整个 enum 组投影，并保留物理字段与 `<clinit>` 来源。

#### Scenario: A proved map suffix follows the enum constant prefix
- **WHEN** 完整 enum 前缀后出现本要求规定的 Map 创建和 `values()` 增强 for-each 写入，且原 class 每项常量恰写一次
- **THEN** 完整输出 SHALL 以正常 enum 常量语法声明常量，在正确初始化位置建立 Map 并执行循环；Java 8 consumer 编译、`-Xverify:all` 运行后 Map 大小及每个键到原 enum singleton 的引用都与原 class 相同

#### Scenario: An unknown or incomplete suffix refuses the whole enum projection
- **WHEN** suffix 含本切片以外的调用/写入、不同 loop 形状、额外入口/汇合、不能追溯的数组值或不完整 Code/AST/预算
- **THEN** 系统 MUST NOT 去掉后缀或仅隐藏 enum 字段来伪造 enum 常量；整个 enum 投影保持拒绝，物理常量字段、原始 `<clinit>` 和拒绝/停止事实 SHALL 可查

#### Scenario: A standard enum prefix remains projected
- **WHEN** enum 完整 initializer 仅有标准常量与 `$VALUES` 设置并正常结束
- **THEN** 输出 SHALL 保留常量顺序且不制造用户 static block；现有无参数和已支持构造参数 enum 的行为保持不变

### Requirement: Exception-only catch-all recovery

系统 SHALL 仅在单一 catch-all 异常行完整保护仅以抛出结束的正文、handler 对原异常执行可呈现的清理并重抛同一对象、且所有入口出口及异常优先级均可证明时，把它恢复成行为等价的 Java `try`/`catch (Throwable)`。没有上述闭合证据时 MUST 保守拒绝，不得把清理误写为可能漏执行或重复执行的 `finally`/catch。

#### Scenario: 固定仅异常完成的清理
- **WHEN** 原 class 的受保护体只能抛出 `IllegalStateException`，单一 catch-all handler 增加计数并重抛同一 Throwable
- **THEN** 输出一个可重编的 `catch (Throwable)`，完整类 `java -Xverify:all` 的异常类型、消息、计数与原 class 一致，所有物理指令及异常行保有来源

#### Scenario: 出现正常完成路径
- **WHEN** 相同外形的受保护体另有 `return`、可达正常出口或跳过 handler 的路径
- **THEN** 系统 MUST 拒绝 exception-only 证书，不能输出仅在异常时执行的清理来代替正常路径的清理

#### Scenario: 处理器及范围不闭合
- **WHEN** catch-all 行未覆盖应受保护的抛出、扩围到自己的清理、与其它异常行竞争，或有正常边从外部进入 handler
- **THEN** 系统 MUST 拒绝该证书，并保留可定位的字节码/异常行证据

#### Scenario: 原异常未被原值重抛
- **WHEN** handler 分支到不同清理、抛出新异常，或重抛值不能证明是入口捕获对象
- **THEN** 系统 MUST 拒绝将其作为该单一 `catch (Throwable)` 形态发布

#### Scenario: 停止与预算
- **WHEN** 构建、区域遍历或输出期间被取消或耗尽适用预算
- **THEN** 系统 MUST 返回停止状态，不得发布半个 catch、丢失清理效果或伪造来源

### Requirement: Recover proved exception-only finally completion

对于经完整证明的有界直线方法，如果 try 无法正常完成、以抛异常结束，且 finally 只含正常落穿的副作用，系统 SHALL 恢复完整 try/finally 源码，保留所有可抛操作、原始异常对象、cleanup 恰好一次与覆盖顺序。生成源码在支持的 Java 8 目标编译及重建运行中 MUST 与原 class 一致。

#### Scenario: Cleanup completes and preserves pending primary

- **WHEN** try 的副作用完成后抛出原始异常对象，finally 的副作用正常完成
- **THEN** 恢复源码 SHALL 先执行 try 副作用再执行一次 cleanup，并抛出同一个原始异常对象，不伪造 return 或正常完成路径

#### Scenario: A protected invocation throws before explicit throw

- **WHEN** try 内受保护的普通调用抛出已知 RuntimeException 或 Error，尚未执行后续显式 throw
- **THEN** cleanup SHALL 仍执行恰好一次；cleanup 正常完成时传播该调用抛出的同一对象，后续 try 操作不得执行

#### Scenario: Cleanup exception overrides the pending primary

- **WHEN** cleanup 的普通调用在原显式异常或 try 调用异常待传播时抛出已知 RuntimeException 或 Error
- **THEN** 最终传播的对象 SHALL 是该 cleanup 异常，cleanup 不得重入或重复执行

#### Scenario: Complete source and physical origins remain available

- **WHEN** 两真实编译器产生的支持输入通过公共分析与整类源码入口恢复
- **THEN** default/all evidence 下正文 SHALL 一致，所有原物理方法、指令来源与方法身份 MUST 保留；独立完整类的原样源码 SHALL 编译并在隔离重建 classpath 上与固定原始 oracle 一致

#### Scenario: Unproved completion retains an honest refusal

- **WHEN** 原始异常重抛身份、实际异常覆盖、完整出口或所有权无法证明，或 finally 自身包含显式非局部 return/throw
- **THEN** 系统 MUST 保留现有可定位拒绝及原始事实，不以普通 catch、虚构正常清理副本或删除原方法冒充该 finally 已恢复

#### Scenario: Analysis stops without publishing partial recovery

- **WHEN** 证明或呈现过程中触发 budget、cancellation 或 deadline stop
- **THEN** 系统 SHALL 保留真实停止原因和计量，且 MUST 不发布部分正文、来源映射或已提交的部分 ownership

### Requirement: 显式引用转换保留运行时检查与来源

对于目标引用类型和操作数可呈现的普通引用转换，系统 SHALL 呈现显式转换，并在现有可恢复的返回、局部、调用和数组表达式中保留其类型、求值次序及来源。系统 MUST 不因结果被丢弃或消费位置无法呈现而隐藏原有检查。

#### Scenario: 对象与数组转换在消费位置呈现
- **WHEN** 自写 Java 样例将 Object 转为 String、int[]、String[] 或多维引用数组，并由返回、局部、调用参数、成员访问或数组读取消费
- **THEN** 恢复文本保留目标类型和正确括号，转换及操作数的来源可追溯；同一样例的恢复正文可重新编译

#### Scenario: 单次求值与嵌套检查次序
- **WHEN** 转换操作数是带计数的调用，或样例有两层不同目标的检查
- **THEN** 恢复程序只调用一次并按原顺序执行两层检查，受控输入的返回值和异常类别与原程序相同；不得只保留最终目标

#### Scenario: null 与错误引用类型
- **WHEN** 同一 fixture 分别输入 null、正确类型和错误类型，并且部分方法在转换后立即解引用
- **THEN** 原程序与恢复程序在 null 结果、正常值、ClassCastException 和 NullPointerException 上一致，系统不将成功转换或可读文本报告为已执行通用验证

#### Scenario: 丢弃与拒绝保留检查效果
- **WHEN** 转换结果无可呈现消费位置，或后续表达式无法恢复
- **THEN** 结果保留被延期检查及其必要生产者的字节码来源引用，不输出非法裸转换语句，不重复或丢失调用效果；bridge 既有已证明呈现不受普通转换规则破坏

#### Scenario: 来源预算保持真实
- **WHEN** 嵌套转换能呈现，或输出预算在呈现中耗尽
- **THEN** 完整结果保留各层转换和操作数来源；预算耗尽继续按既有停止契约报告，不伪造完整文本、来源或方法质量

### Requirement: A proved instance int field assignment test compares its original value

系统 SHALL 恢复已完整证明的this实例int字段赋值后直接整数比较：右值只求值一次，字段写入发生在右值正常完成后，比较读取复制的原值。输出 MUST 保留正常与异常路径的可观察效果顺序及全部物理来源，不以字段重新读取替代原值。

#### Scenario: A stateful call feeds the field write and test once
- **WHEN** 同块复制的int右值分别且唯一到达实例字段写入与直接比较，右值调用记录ledger或按调用序号抛出异常
- **THEN** 完整生成源码原样重编后调用次数、顺序、字段、比较结果与异常身份同原class，抛出时未完成的字段赋值不生效

#### Scenario: A volatile field write does not introduce another read
- **WHEN** 相同已证形态写入volatile int字段并比较复制的值
- **THEN** 生成比较读取该次保存的原值，不增加读取该字段的操作

#### Scenario: Unproved copies keep their refusal
- **WHEN** 存在额外或错误消费者、跨块值、缺失身份、不同接收者、非int字段或受保护异常范围
- **THEN** 恢复保留拒绝与来源，不把部分证明发布为完整源码

#### Scenario: Stopped recovery publishes no partial result
- **WHEN** 候选证明或输出遇到预算、取消或期限停止
- **THEN** 系统保留真实停止原因且不发布部分源码或map

### Requirement: Blank static final writes preserve field binding

系统 SHALL 在已可恢复的普通类静态初始化区域内，将同源声明证明的当前类 blank static final 字段写入呈现为合法的简单字段赋值；MUST 保持字段身份、指令处的求值次序、异常和写入次数。恢复局部名与合成名 MUST NOT 遮蔽这些字段。系统 MUST NOT 为此搬移初始化效果、伪造局部赋值、删除其它限定符或推断缺失字段声明；此规则不承诺恢复接口声明初始化或非法 final 写入。

#### Scenario: Initializers preserve order and both branches

- **WHEN** 普通类依次用两个有可观察计数的调用写入 blank static final 字段，或在既有可恢复的两个条件分支中分别给同一字段赋值
- **THEN** 恢复完整类 SHALL 能以目标 Java 8 配置重编译，受控执行的字段值、调用次序和计数与原 class 相同；不能限定赋值左侧、删掉分支或把调用移到字段声明

#### Scenario: A generated local would shadow a field

- **WHEN** 当前类有名为 `local0` 与 `local0_2` 的 blank static final 字段，初始化字节码同时需要一个无 debug 名称的局部变量
- **THEN** 局部变量 SHALL 获得未占用的稳定名称，每个简单字段写仍绑定原字段；完整类的编译与执行 MUST 通过，不能因简单去限定而写回局部

#### Scenario: Other field contexts retain their identity

- **WHEN** 写入不具备本项前提，包括其它类字段、非 final 字段、实例字段、ConstantValue 字段、缺失声明或同名歧义
- **THEN** 系统 MUST NOT 以本项规则去掉限定符或伪造字段事实；既有可恢复形式或明确拒绝与生产者来源 SHALL 保留，接口字段初始化缺口不得被掩盖

#### Scenario: Physical sources and bounded publication remain consistent

- **WHEN** 调用者选择默认证据、全部来源、正文预算不足或来源预算不足来恢复简单字段写
- **THEN** 默认请求 SHALL 保持相同正文并省去未请求来源；完整来源 SHALL 映射实际字段写与必要生产者 BCI/物理成员，正文停止不得发布半条语句，来源停止不得改变已提交正文或发布未支付的来源

### Requirement: 正文置真局部标志门控的字段更新清理恢复为唯一 finally

系统 SHALL 在两行 any 异常表（正文行 + 自保护绑定行）、两指令 `false` 初始化 lead、受保护正文恰一次置真同一局部布尔 slot、保存返回与原 Throwable 身份、两份逐参数同形的"`iload` 条件 + 同字段读改写"副本均被证明时，输出唯一 `try/finally`：lead 呈现为布尔声明与 `false` 初始化，清理折叠为一份 `if (!flag) { field 复合更新; }`，两份副本的全部物理 BCI 均有来源映射。证明不完整时 MUST 保守拒绝，不得发布部分结构或改判为无条件清理。

#### Scenario: 正常与异常路径行为

- **WHEN** 固定形态类以原 class、固定 JADX Java-input、Jarde 三方 `javac --release 8` 重编并运行
- **THEN** 正常路径 `result` 净变化为 +1 且返回 `call()` 值；正文抛错路径执行一次 `result -= 2` 并原值重抛；清理抛错时新异常覆盖原异常，`java -Xverify:all` 全通过且逐路径一致

#### Scenario: 证明失败的安全拒绝

- **WHEN** 无置真写、两次置真或写后含其它语句、条件反转、两副本常量/字段/操作不一致、lead 非 `false` 常量初始化，或副本文法增删指令
- **THEN** 系统 MUST 拒绝唯一 finally 投影，保留可定位的物理与 SSA 证据，不得把条件清理改判为无条件清理或用户 catch

#### Scenario: 停止与来源

- **WHEN** 证明、区域构造或输出被取消或耗尽预算
- **THEN** 原子停止，无半成品；成功时 lead、正文、两份副本与保存/重抛的全部目标 BCI SHALL 在 source map 中可查

### Requirement: 忠实拼写注解成员的浮点默认值

当成员的 `AnnotationDefault` 属性声明 F/D 值且其常量池项保存可由 Java 8 注解常量表达式忠实表示的 raw bits 时，类源码 SHALL 写出相应的 `default`，重编译后的反射 raw bits MUST 与原 class 相同。此规则 MUST 不从字段 `ConstantValue` 或方法体浮点指令推断注解默认值；不能证明的 NaN sign/payload MUST 保守拒绝，而不是归一化输出。reader 的原始属性事实、class-source 的物理成员身份及预算/取消结果 SHALL 保持可追溯，不新增 class-source JSON 值树。

#### Scenario: 有限值、负零和次正规值
- **WHEN** F/D 的真实池项为有限位模式，包括负零与次正规值
- **THEN** 默认值 SHALL 用保留类型的精确 Java 8 表达式拼写，完整生成类经 javac 和反射 SHALL 逐项得到原始 raw bits

#### Scenario: 标准无穷与 canonical NaN
- **WHEN** F/D 为正负无穷或标准正 quiet NaN 的确切位模式
- **THEN** 默认值 SHALL 是 Java 8 注解默认值允许的常量表达式，重编译反射结果 SHALL 保持原始 raw bits

#### Scenario: 无法证明的 NaN 或数组后代
- **WHEN** F/D 带其他 NaN sign/payload/signaling 位模式，或数组任一后代没有忠实拼写
- **THEN** 该成员的整个 `default` MUST 不被部分输出，reader 的原始属性事实及 class-source JSON 的物理成员 SHALL 仍在，不得声称已恢复该默认值

#### Scenario: 来源请求及相邻声明
- **WHEN** 同一类请求默认/完整 evidence、输出预算或取消，或含普通整数/字符串/类/枚举/嵌套注解默认值及字段 ConstantValue
- **THEN** 成功恢复时正文 SHALL 不因 evidence 选择改变，停止仍按既有契约呈现；相邻默认值与字段声明 SHALL 保持原有语义，不增公开报告字段

### Requirement: Floating constants retain their type and observable bit pattern

系统 SHALL 在已有可恢复区域内呈现有限float/double常量、正负无穷以及标准正quiet NaN，保留数值类型、有符号零、分组及可观察值。系统 MUST NOT 把float常量无声地加宽为double，或以NaN比较结果相同为理由删除其符号及payload差异。

#### Scenario: Finite boundaries and ordinary values retain exact bits

- **WHEN** 方法返回或消费正负零、次正规值、最小正规值、最大有限值及普通float/double常量
- **THEN** 实际恢复正文 SHALL 可按目标Java语法重编译；在记录的JDK对照环境中，返回值的raw bits与原class一致

#### Scenario: Overloads and nested expressions retain meaning

- **WHEN** 浮点常量经过局部、算术、取负、比较或有float/double重载的调用实参
- **THEN** 恢复结果 SHALL 保留原操作数静态类型、分组、比较极性及每个调用的求值次数与顺序，不生成词法自减或错误重载

#### Scenario: Representable special values preserve the tested values

- **WHEN** 原class包含正负无穷或标准正quiet NaN常量
- **THEN** 系统 SHALL 用无额外运行时调用的常量表达式呈现，并在记录的JDK对照环境中保留raw bits及其参与运算的行为

#### Scenario: Other NaN bit patterns remain explicit boundaries

- **WHEN** 常量具有本项不能精确呈现的NaN符号、payload或signaling位模式
- **THEN** 系统 SHALL 明确引用该常量及其失败消费，不归一为默认NaN，不伪造正确恢复状态；其它已经呈现的语句及必要生产者效果保持可见

#### Scenario: Compiler folding must not silently change a runtime operation

- **WHEN** 合法字节码实际执行闭合浮点常量运算，而直接恢复为Java常量表达式不能证明保留原位模式，包括标准NaN后的fneg/dneg
- **THEN** 在已有位置与作用域证明覆盖的形状中，系统 SHALL 复用非final局部保存必要操作数，使真实操作留在运行时，并通过实际完整正文重编译保留记录环境中的原始raw bits；无法证明位置时保留明确引用及必要常量、操作、消费者来源，不发布被javac折叠后改变NaN符号的表达式

### Requirement: Floating constant recovery preserves evidence and bounded publication

浮点常量的构造、文本和来源 SHALL 遵循既有预算与产物提交契约，合成呈现不伪造独立原指令。

#### Scenario: Evidence selection retains the same source text

- **WHEN** 同一方法以默认及完整来源请求恢复，预算足够
- **THEN** 正文 SHALL 逐字相同，默认请求不发布来源表，完整来源关联常量及消费者的真实BCI和成员身份

#### Scenario: Output and source bounds preserve committed artifacts

- **WHEN** 正文或来源计费达到边界
- **THEN** 系统 SHALL 保持原停止语义，不提交未支付文本；来源不足时已提交正文保持不变，未完成来源如实报告

### Requirement: 带伴生投影的根类可折叠且保留首轮投影呈现

系统 SHALL 在根类文本含 lambda 伴生投影（或数组/枚举/初始化器投影）时仍可执行成员折叠，且折叠产物保留与首轮一致的投影呈现（不退回物理文本）；折叠产物二次运行 SHALL 不出现劣于首轮的呈现。无投影根的家族折叠 SHALL 与本变更前逐字一致。

#### Scenario: lambda 根折叠

- **WHEN** Y1 形（lambda 内联根 + 单成员子）家族三方 Java 8 重编
- **THEN** `interface StrFn` 嵌套声明与 lambda 内联同时呈现，`java -Xverify:all` 逐路径与原 class 一致（`hi!`/`45`/`[b, aa]`/`8`）

#### Scenario: 既有家族与重跑不变

- **WHEN** 输入为无投影根家族，或折叠产物再次运行
- **THEN** 前者与本变更前逐字一致；后者不劣于首轮

### Requirement: 有限前向同值栈 phi 只按唯一真实 reader 恢复

系统 SHALL 仅对物理 SSA 类型为 `Value::Int` 的整数携带值，在既有 Folded 条件值证明已建立一个有限的单前向 diamond 时，允许该 diamond 汇合处、同一 `Stack(slot)` 上的已退休同值 phi 不再重复计入其 producer 的真实 reader 数。候选 phi SHALL 恰有两个 Value 输入且两者身份完全相同；移除该两条已认证的 phi 输入记录后，producer SHALL 只存在一个由物理指令及 Value/Slot 身份确认的真实 reader。系统 SHALL 继续通过既有呈现路径输出，并保留源码求值次序、方法行为和物理来源映射。

系统 SHALL 将任何结构不完整或未认证的候选保守拒绝。此要求不改变普通 consumer census、通用 SSA use 列表、循环/增强 for、跨块表达式拼接或非本候选值的拒绝规则。

#### Scenario: 同值双输入退休栈 phi 有唯一 reader

- **GIVEN** root 已在完整 Java 8 classfile 上确认一个由既有 Folded 条件证明的单前向 diamond
- **AND** 汇合处的目标 phi 定义于同一 `Stack(slot)`、恰有两个相同 ValueId 输入，并由既有 SSA 事实证明已退休
- **AND** producer 在排除这两条经证明的 phi 输入后只有一个真实物理 reader，相关区间无 handler、回边、其他 reader 或未证明副作用
- **WHEN** 恢复该方法
- **THEN** 系统 SHALL 经既有 Folded 条件呈现路径恢复完整表达式
- **AND** 输出 SHALL 可编译并保持原运行结果、条件求值次序与唯一 reader 的执行顺序
- **AND** source map SHALL 保留 producer、条件两腿语义操作与真实 reader 的物理来源（既有纯 goto 映射缺口独立记录）

#### Scenario: 等价-looking 但未经精确证明的 phi 保持拒绝

- **GIVEN** phi 输入不是恰好两个相同 ValueId，或 phi 仍 live/mixed，或定义 slot 不同，或存在额外 reader/alias/另一 join
- **WHEN** 系统尝试候选证明
- **THEN** 系统 SHALL 拒绝新候选并保留原拒绝/Raw fallback
- **AND** SHALL NOT 通过忽略任意 phi operand、按类型/常量相等合并输入或扩展 reader allowlist 放宽规则

#### Scenario: 异常覆盖、循环或回边不会进入前向候选

- **GIVEN** 候选区间有覆盖 handler、回边、循环携带值或不能证明的控制流边
- **WHEN** 系统分析 producer 到 reader 的可达路径
- **THEN** 系统 SHALL 在产生条件表达式或方法投影前拒绝该候选
- **AND** BI/boolean-loop 的既有恢复或拒绝身份、正文与来源 SHALL 保持逐字不变；新证书 SHALL 拒绝其循环携带形

#### Scenario: 证明预算停止或取消不发布部分投影

- **GIVEN** 预算或 cancellation 在真实候选证明开始后、证明提交前触发
- **WHEN** 报告恢复结束
- **THEN** 系统 SHALL 保留已经完成的 Header/Code/IR 物理事实与此前已提交的 artifact；尚未提交的本次正文 SHALL 遵循既有 NotProduced 合同，不产出 text/map/declaration
- **AND** SHALL NOT 发布部分条件表达式、局部声明、method projection、source map 或候选缓存，也不得在停止后额外执行 raw recovery

#### Scenario: 完整冻结矩阵按各自真值验收

- **GIVEN** 未修改的完整 13 方法 admission class、原 Runner、基线钉定输入和冻结 manifest
- **WHEN** 在双 JDK、debug/none、default/all 的完整 16 个 Jarde cells 与既有 oracle/JADX cells 上执行验收
- **THEN** 所有 Jarde 输出/编译运行与其冻结期望一致
- **AND** 原 baseline 的 45 行、admission 的 33 行 oracle 行数和来源保持一致
- **AND** 编译器/JADX 的成功或失败 SHALL 按各自真实预期记录，不得通过裁剪方法、修改 Runner/helper 或重分类失败来满足矩阵


#### Scenario: 对象 receiver 继续受既有完整链证明约束

- **GIVEN** carried value 的物理 SSA 类型不是 `Value::Int`，包括跨条件的 StringBuilder receiver
- **WHEN** 新的前向整数 carry 证明尝试认证
- **THEN** 系统 SHALL 拒绝本候选并保持既有 construction/concat 的完整链证明和 whole-refusal
- **AND** `ICN.armCall` 的原双编译器负例 SHALL 保持既有正文与拒绝契约

#### Scenario: 整数carry的前置对象依赖在保存位置求值

- **GIVEN** 已认证整数carry的producer具有工厂调用、this或参数receiver依赖
- **WHEN** 该producer的保存绑定规划被接受
- **THEN** 上游依赖的terminal位置 SHALL 为该保存initializer的物理producer，不得沿保存值继续移动到条件join
- **AND** 完整恢复类 SHALL 在双编译器下保持原结果与receiver、取值、条件和选中分支的调用顺序及次数

#### Scenario: 保存声明失败恢复原整方法拒绝

- **GIVEN** 整数carry规划已认证，但其实际保存声明因render拒绝、无Java类型或声明未被接受而失败
- **WHEN** 恢复结束
- **THEN** 系统 SHALL 撤销该carry并恢复原多消费者primary拒绝及既有整方法物理闭合
- **AND** SHALL NOT 仅输出cascade注释和return形成可编译但丢失行为的正文
- **AND** Budget/Cancelled SHALL 继续遵循既有NotProduced合同，不被改成语义拒绝

### Requirement: 循环内分段异常范围的嵌套具名 catch 准确恢复

当 Java 8 方法在同一循环内包含内层具名 catch、其 handler 的续边回到循环更新，以及由多条不相交异常表行共享的外层具名 catch 时，系统 SHALL 只在全部异常派发顺序、每条可抛指令的保护关系、handler 和续接的唯一所有权、局部值及物理来源闭合后输出结构化源码。系统 MUST 以原 class 的正常及异常路径效果和返回值为语义基准；证据不足时 MUST 保留可定位的整方法物理引用，不得把外层 catch 缩入某个条件分支或把内部 handler 当作普通循环入口。

#### Scenario: 固定完整 CF-18 类
- **WHEN** 输入为固定 `ExceptionRegionsAudit` Java 8 class，并恢复、重编和运行其完整源码
- **THEN** Jarde 完整类 SHALL 通过 `javac --release 8` 与 `java -Xverify:all`，输出与原 class 相同的 `124:115`，目标方法无 `@bytecode`，外层 `IllegalStateException` catch 包含负值分支后可能抛出异常的 `work(value)` 路径；固定 JADX 完整类的外抛/非零退出 MUST 作为对照记录而非期望值

#### Scenario: 缩小的同构入口
- **WHEN** 输入为固定 `HandlerLoopProbe` 的两级具名 catch 和分段外层 handler
- **THEN** 原/JADX/Jarde 完整类 SHALL 在 Java 8 重编、JVM 验证运行后都输出 `4:110`，且每条异常表行、两个 handler、循环更新及普通/异常续接只有一个来源归属

#### Scenario: 异常行和词法范围不能等价
- **WHEN** 共享 handler 的分段行在类型、派发优先级、可抛指令覆盖、异常进入边或同一词法 catch 的唯一性上不闭合
- **THEN** 系统 MUST 拒绝折叠，不得提前、遗漏或重复任一 handler 的效果，也不得伪造 Java `try` 保护范围

#### Scenario: 循环回接或局部值不能等价
- **WHEN** 某 handler 有额外普通入口、流向不同循环内部点或无法证明与普通路径在受证更新点唯一汇合，或 handler 参数/局部定义与后继读取不能闭合
- **THEN** 系统 MUST 保留安全引用，不得因放宽不可约诊断而发布不完整或错误的 try/loop

#### Scenario: 停止与既有异常形态
- **WHEN** 证明或输出遇到预算耗尽、取消，或输入是已验收的非分段 catch、finally、TWR 与真正交叉的异常范围
- **THEN** 停止 MUST 原子传播且不发布半份结构/来源；已验收结果及拒绝边界 SHALL 保持

### Requirement: 函数表达式作为构造实参

对于参数在 allocation 与构造调用之间产生、构造实例有唯一可呈现消费者、函数表达式的 bootstrap/SAM/handle/capture/类型适配均获证明且整个表达式处于相同异常处理范围的输入，系统 SHALL 呈现完整构造表达式和完整方法。函数值的创建、捕获、构造器其他参数及函数体调用的次数与次序 MUST 保持；任意 bootstrap 不得仅因 opcode 为 invokedynamic 获得函数语法。

#### Scenario: 双编译腿的构造函数表达式族
- **WHEN** 输入为冻结的 Runnable 无捕获/捕获、Comparator boxed 参数、Callable boxed 返回、IntUnaryOperator 原始参数/返回、静态方法引用以及带 String 第二参数的 Thread 构造族，分别由真实 javac8 与 javac23 --release8 产生
- **THEN** 各方法 SHALL 完整呈现为含函数表达式的构造；全类文本剥离注释后 SHALL 在两条编译腿上编译，外部驱动的返回值及副作用 SHALL 与原 class 相同；不得用空方法或局部文本替代验收

#### Scenario: 捕获与其他构造参数的求值次序
- **WHEN** 第二参数的 name() 在构造时记录 trace=1，函数体在以后 run() 时记录 trace=13
- **THEN** 恢复后的创建阶段 SHALL 只记录 1，调用阶段 SHALL 记录 13，构造器名和 Runnable 重载 SHALL 与物理 descriptor 相符

#### Scenario: 跨异常处理边界的构造实参
- **WHEN** allocation、动态参数、构造调用或唯一消费者的异常处理范围不一致
- **THEN** 构造 SHALL 拒绝并保留相关 bytecode 与 origin；不得将动态参数或捕获移动到另一 handler 的覆盖范围

#### Scenario: 未证明与无关动态调用
- **WHEN** 动态调用不在构造参数的物理值依赖链中，或其 bootstrap/适配/capture 未获既有函数恢复证明
- **THEN** 相关区间 SHALL 可靠拒绝，完整保留 effect 与来源；不得输出猜测的 lambda 或有缺失参数的构造表达式

#### Scenario: 既有保守边界
- **WHEN** 输入为既有 unconsumed-construction-invokes 反例、弃置含动态参数的构造、或可空绑定方法引用
- **THEN** 未证明部分 SHALL 保持拒绝；普通调用、nested-new、array/concat 构造族与 legacy LG 的其他方法 SHALL 不退化

### Requirement: Proven generic enclosing member construction produces independently recompilable Java 8 callers

当选定环境唯一确定泛型外层类及其公开非静态成员类，外层泛型声明和成员关系与物理 class 一致，且调用点的封闭实例、构造器目标、源级参数及异常/效果顺序均获证明时，调用方源码 SHALL 将封闭实例写为限定创建表达式 `outer.new Member(args)` 或 `outer.new Member<>(args)`。调用方方法签名中所需的嵌套类型及每层类型实参、同一已选嵌套类上的静态调用限定符 SHALL 以 Java 源级名称呈现；物理合成外层参数 MUST NOT 作为源级构造实参出现。结果 MUST 能在原始目标 class 的 classpath 上由 Java 8 独立重编，不据此声称目标类族也已恢复。

#### Scenario: Raw generic outer and ordinary member

- **WHEN** 一个调用方参数为原始 `Outer.A`，返回 `Object`，创建 `A` 的公开非泛型非静态成员 `Plain`，所需类关系、构造调用与封闭实例证据完整
- **THEN** 调用方 SHALL 使用可解析的嵌套类型名和 `outer.new Plain(...)`；以原始类族作依赖独立重编及运行的返回类型、效果和异常次序 MUST 与原 class 一致

#### Scenario: Parameterized generic outer and ordinary member

- **WHEN** 调用方参数签名为 `Outer.A<String>`，返回 `Object`，创建公开非泛型非静态成员 `Plain`，签名的每层类型与其物理擦除一致
- **THEN** 调用方 SHALL 保留可编译的 `Outer.A<String>` 参数声明并使用已证外层实例创建；普通实参及物理来源 MUST 保持一致

#### Scenario: Parameterized generic outer and generic member

- **WHEN** 调用方参数签名为 `Outer.A<String>`，创建公开泛型非静态成员 `Generic<V>`，其构造器源级泛型参数与已证物理外层首参后的 descriptor 尾部一致，且返回类型为 `Object` 或 `Outer.A<String>.Generic<Integer>`
- **THEN** 两种调用方 SHALL 各自独立重编并保持其 Java 泛型声明；成员创建 SHALL 绑定原外层实例，且正常与 null 路径的返回值、参数效果次数和异常先后 MUST 与原 class 一致

#### Scenario: Ambiguous or contradictory nested evidence

- **WHEN** 外层或成员定义缺失/歧义、双向成员关系或静态性冲突、泛型实参数量与已选声明不符、签名擦除不符、构造器物理首参或源级尾部不符、封闭实例 SSA 身份不符，或空值检查晚于普通实参效果
- **THEN** 相应签名投影或创建站点 SHALL 保留可追源拒绝及物理 BCI，不得发布已证明的可重编限定创建，也不得猜测 `$` 名称的成员层级

#### Scenario: Evidence and stop integrity

- **WHEN** 同一已证调用点分别请求该完整类入口支持的必要/全部证据，或请求该入口不支持的 BCI 范围，或在目标/外层解析时发生预算耗尽或取消
- **THEN** 完整请求的源码决定 SHALL 一致，物理目标与实参来源 MUST 保留；不支持的范围请求及未完成解析 MUST 如实报告停止，不得把未证明调用作为成功输出

### Requirement: Complete class source preserves proved method-local generic signatures

对于可完整解释且与真实方法 descriptor 擦除一致的 Java 8 方法泛型 `Signature`，若已恢复方法体、声明参数与受影响调用在该泛型声明下均证明合法且保持原绑定，完整类源码 SHALL 保留方法自有类型参数、上界、参数化返回及受支持的 `java.util.List` 通配符参数（含精确无效果直接 `return null;` 与未用参数的空 `void` 方法）。证据不足、预算耗尽或取消 MUST 保留物理声明与报告，不得猜测泛型或发布半个泛型头。

#### Scenario: Bounded type variable in parameter and result

- **WHEN** `choose` 的 descriptor 是 `(Number, Number, boolean)Number`，同一物理成员的签名为 `<T extends Number> T choose(T,T,boolean)`，方法体由两个 `T` 参数选择并返回，且该类型关系和调用绑定均已证明
- **THEN** 完整类源码 SHALL 写出方法局部的 `<T extends java.lang.Number>`、两个 `T` 参数及 `T` 返回；Java 8 重编后普通调用结果和反射可见的类型变量名称、界及参数/返回类型 SHALL 与原 class 一致

#### Scenario: Evidence selection leaves the Java declaration unchanged

- **WHEN** 同一合法 class 分别请求 essential 与 all 证据
- **THEN** 两次成功的完整 Java 正文 SHALL 相同；详细来源可随证据选择改变，但泛型准入、物理方法与独立方法体结论 MUST 相同

#### Scenario: Ordinary checked exception is absent from the generic Signature throws suffix

- **WHEN** 同一方法的 `Signature` 为 `<T extends Number> T choose(T)` 且未带 `^` throws 后缀，物理 `Exceptions` 属性另列 `java.io.IOException`，正文及调用已证明兼容
- **THEN** 泛型投影 SHALL 保留 `<T extends Number>` 与从 `Exceptions` 得到的 `throws java.io.IOException`；MUST NOT 因 `Signature` 的可选 throws 列表为空而拒绝或丢失异常声明

#### Scenario: No-argument generic instance method returns null

- **WHEN** 顶级普通 `Object` 子类的公有实例方法具有精确签名 `<T extends Number> T value()`、擦除 descriptor `()Number`、无参数及无异常，完整正文精确为无效果的 `aconst_null; areturn`，且同类调用/重载绑定无未证明冲突
- **THEN** 完整类源码 SHALL 写 `public <T extends java.lang.Number> T value()` 与 `return null;`；外部 `result.<Integer>value()` 消费者 SHALL 与原/JADX 源码一起通过 Java 8 重编，`-Xverify:all` 运行值及反射类型变量名称、界和返回类型 SHALL 相同

#### Scenario: Similar-looking return has unproved effects or incompatible type

- **WHEN** 真实 Code 在 null 返回前有额外效果、异常 handler、非 null 生成、错误的 `Signature` 擦除、primitive 返回或未证的本类同名调用绑定
- **THEN** 系统 MUST 拒绝这个泛型声明投影，保留按物理 descriptor 拼写的声明和拒绝来源；MUST NOT 仅凭最终 `return null;` 文本或泛型 Signature 省略真实指令

#### Scenario: Proof stops before declaration publication

- **WHEN** 候选提取、Signature 读取/解析、来源或输出计费遇到预算耗尽或取消
- **THEN** 系统 SHALL 传播现有停止状态，MUST NOT 写出部分 `<T>` 声明；独立方法恢复及可取得的物理身份 SHALL 继续可查询

#### Scenario: Parameterized List method returns direct null

- **WHEN** 顶级普通 `Object` 子类的公有无参实例方法具有唯一 `Signature` `()Ljava/util/List<Ljava/lang/String;>;`、物理 descriptor `()Ljava/util/List;`，完整 Code/AST/SSA 候选证明准确无效果 `aconst_null; areturn`，且同名调用绑定无冲突
- **THEN** 完整类源码 SHALL 写 `java.util.List<java.lang.String> empty()` 和 `return null;`；原、JADX、Jarde 完整类型与同一消费者 SHALL 通过 Java 8 重编及 `-Xverify:all`，返回泛型反射结果 SHALL 一致

#### Scenario: Raw control and existing parameter return

- **WHEN** 同类还含无 `Signature` 的 raw `List` 字段/方法及已证的 `List<String> id(List<String>)` 参数直接返回
- **THEN** raw 类型 SHALL 保持 raw，既有泛型字段与 `id` SHALL 保持原有投影；null 返回的准入不得改变邻近成员

#### Scenario: Return signature or body proof is incomplete

- **WHEN** `Signature` 擦除不符、不属于该固定参数化返回形态、正文存在额外效果或 handler、同名本类调用绑定未证，或候选/输出遇到预算耗尽、取消
- **THEN** 系统 MUST 拒绝泛型声明投影或传播停止，不得发布半个方法头；物理 descriptor 声明、拒绝来源和独立方法报告仍 SHALL 可查

#### Scenario: Wildcard parameter is preserved on an empty static method

- **WHEN** 完整 Java 8 类的静态 `void` 方法只有一个 `List` 参数，Signature 的唯一实参是 `?`、`? extends Number`、`? super String`、`? extends byte[]` 或 `? super int[]`，其擦除为真实 `(Ljava/util/List;)V`，同轮正文精确为无效果 `return;` 且参数槽未被使用
- **THEN** 完整源码 SHALL 写出对应的 `java.util.List<...>` 参数；与原始/JADX 完整源码一起 Java 8 重编后，`-Xverify:all` 的反射参数类型 SHALL 逐方法相同

#### Scenario: Raw List control remains raw

- **WHEN** 邻接静态空方法的 `List` 参数没有泛型 `Signature`
- **THEN** 输出 SHALL 保持原始 `List`，MUST NOT 从其它方法的通配符类型推测泛型实参

#### Scenario: Parameter use, effect or ambiguous source refuses projection

- **WHEN** 该参数在正文中被读取/写入、Code 有额外指令/调用/异常路径、Signature 擦除不匹配、界无法拼写、成员来源歧义或同名调用目标未被证明
- **THEN** 系统 MUST 拒绝相应方法的通配符投影并保留按 descriptor 拼写的物理声明，不得仅因最终文本看似 `return;` 而丢失效果

#### Scenario: Proof stops before method header commit

- **WHEN** 参数/Code/SSA/Signature 证明或声明输出遇到预算耗尽或取消
- **THEN** 系统 SHALL 传播停止状态并保留可取得的物理成员事实，MUST NOT 发布部分 `List<...>` 声明

### Requirement: Generic projection refuses unproved or unrepresentable signatures

泛型方法的声明投影 SHALL 对完整语法、类型变量作用域、擦除结果、已恢复方法体的源级类型关系、源码名称绑定、调用目标和目标版本进行证明。无法证明时 MUST 保留按真实 descriptor 拼写的声明并记录拒绝原因；MUST NOT 发布会编译失败、改变 JVM 方法 descriptor/调用目标或遗漏已知元数据的泛型源码。

#### Scenario: Erasure disagrees with physical descriptor

- **WHEN** 方法签名的类型变量第一界或任何参数/返回擦除与物理 descriptor 不一致
- **THEN** 系统 MUST 拒绝泛型投影，保留物理 descriptor 的类源码声明，并报告不一致的成员及位置

#### Scenario: Unknown type variable or unsupported syntax

- **WHEN** 签名引用未在方法或已呈现的类声明中定义的类型变量，或签名含当前投影无法完整拼写的嵌套类型、通配符、数组、throws、type-use 注解等结构
- **THEN** 系统 MUST 拒绝整项泛型投影，保留原 descriptor 声明；MUST NOT 只写出可识别的一半泛型语法

#### Scenario: Bound method call cannot be preserved

- **WHEN** 当前完整类中其他方法对这个物理方法的调用，可能因泛型声明改变 Java 重载/类型推断绑定，而该调用位置没有得到保持原 Methodref 的证明
- **THEN** 系统 MUST 拒绝会改变该绑定的类级泛型投影，保留原调用和物理来源

#### Scenario: Erasure matches but the method body is not valid under the type variable

- **WHEN** 同一物理方法的签名擦除与 `()Number` descriptor 一致，字节码正文返回一个新建 `Integer`，但签名要求 `<T extends Number> T`，或正文中的赋值、表达式合流、方法调用无法证明在 `T` 下保留源级类型与目标绑定
- **THEN** 系统 MUST 拒绝整项泛型声明投影并记录正文不兼容位置；MUST NOT 仅凭 descriptor 擦除一致输出无法重编或调用目标变化的泛型源码

#### Scenario: Budget or cancellation during signature proof or publication

- **WHEN** 属性读取、签名解析、擦除核对、来源记录或新声明输出遇到预算耗尽或取消
- **THEN** 系统 SHALL 按现有停止契约结束，MUST NOT 发布半个泛型头或失去物理成员记录；成功时 essential/all 正文仍相同

#### Scenario: Independent method recovery

- **WHEN** 调用方只请求单方法恢复
- **THEN** 方法体 SHALL 继续以物理 descriptor 和现有 SSA 事实恢复，不因完整类的泛型声明投影改变既有方法结果

### Requirement: 数组初始化器元素 SHALL 按本次可证明的赋值兼容关系恢复

当本次分析已经证明 fresh reference-array 分配、准确的分量类型、闭合且按物理求值次序的元素存储，并能由现有平台、数组形状或本次运行环境选中的 class-file header 证明元素呈现类型到分量类型的单向赋值兼容关系时，系统 SHALL 接受初始化器。系统 SHALL 保留分量类型、各元素表达式和求值次序，不插入改变数组兼容或异常语义的强制转换。

兼容范围 SHALL 包括已知平台类/接口、自有快照子类/接口及由这些已知引用关系证明的等秩数组提升；同型、null、Object 与 primitive 的已有处理 SHALL 保持原有行为。系统 SHALL NOT 引入 LUB 推断或通过其他位置的证据猜测当前元素的关系。

缺少兼容证明的合法输入 SHALL 明确保留未覆盖/拒绝状态。降向、无关类型、primitive 或数组秩不匹配且不能证明兼容的输入 SHALL NOT 因此项被无条件接受。

#### Scenario: 异构装箱与平台接口初始化器

- **WHEN** fresh Number[] 的元素为 Integer 和 Long，或 fresh 接口/父类数组的元素关系由本次可用平台事实证明
- **THEN** 系统接受相应元素，完整生成源码能够隔离编译，验证运行的退出码、stdout 和 stderr 与原程序一致

#### Scenario: 自有类和接口的准确存储位置证明

- **WHEN** 同一分析环境选中的源 class-file header 的有界继承/接口链证明 source 可赋值给 fresh 数组分量，且该证明对应实际元素存储位置及完整 source/component 类型
- **THEN** 系统接受该元素；直接被可信 header 声明的目标不必有物理目标 class，但缺失的中间 header 不得被外部猜测补齐

#### Scenario: 等秩引用数组元素提升

- **WHEN** fresh 数组分量与元素都是等秩引用数组且最深引用分量关系由本次平台或快照事实证明
- **THEN** 系统保留真实数组类型与元素次序恢复；primitive 不变性和不能证明的 rank 关系继续拒绝

#### Scenario: 缺失事实和错位证据保持拒绝

- **WHEN** 当前 source/component 关系无证明、层级读取不完整或预算耗尽，或只有其他调用/存储位置的证明
- **THEN** 系统不借用错位证据恢复该初始化器，并保留明确拒绝；不得将合法但未证明的 BigDecimal 到 Number 关系声称为非法 Java

#### Scenario: 效果次序及非 fresh 数组边界

- **WHEN** store 乱序、重复、数组逃逸或更新的是既有可能更窄的数组，未满足既有初始化器证明
- **THEN** 本项不得绕过该证明折叠初始化器或重排副作用

#### Scenario: 完整语义验收

- **WHEN** CT.cov 或家族 fixture 的生成源码能编译且 JVM 退出码为零，但方法被拒绝或 main 输出与原程序不同
- **THEN** 该案例 SHALL 被记为未恢复；系统验收不得删除成员、借用原 class 或只比较退出码

### Requirement: 初始化块呈现不含 return 语句

系统 SHALL 在静态初始化块（`<clinit>`）与实例初始化块的语句呈现中抑制 return 语句（尾随与块内形）。方法与构造器中的 return SHALL 逐字不变；初始化块呈现的其余语句 SHALL 与本变更前逐字一致。

#### Scenario: 静态块可重编

- **WHEN** 含 `static { …; return; }` 降低的类（F2 形）三方 Java 8 重编
- **THEN** 初始化块呈现无 return、`javac --release 8` 通过，运行与原 class 一致

#### Scenario: 方法呈现不变

- **WHEN** 输入为普通方法或构造器的 return
- **THEN** 输出与本变更前逐字一致

### Requirement: 非静态成员类按嵌套声明折叠并消隐合成物

系统 SHALL 将非静态直接成员类按 `class Inner { … }` 嵌套声明折叠，并在折叠作用域内消隐 javac 合成物：`this$0` 构造首参与字段声明、`access$NNN` 直通访问桥（其调用位重写为限定字段访问）；构造调用按限定语法呈现（外围语境 `new Inner(args)`、显式限定 `qualifier.new Inner(args)`）。分离家族呈现、纯静态族与既有折叠通道 SHALL 逐字不变；非直通桥体与不可证的限定形 SHALL 保守呈现或登记。

#### Scenario: 非静态内部类折叠

- **WHEN** N1 形（Inner 捕获 base + access 桥 + this/限定两种构造语境）家族集三方 Java 8 重编
- **THEN** `class Inner` 嵌套呈现、合成物消隐、构造限定语法正确，`java -Xverify:all` 逐路径与原 class 一致（`10/7/13`）

#### Scenario: 分离与既有不变

- **WHEN** 输入为逐类分离输出、capture-ctor 家族或纯静态折叠族
- **THEN** 输出与本变更前逐字一致

### Requirement: 混合族中的直接静态成员类按嵌套声明折叠呈现

系统 SHALL 在外围类的直接成员家族同时含非静态成员时，仍将其中满足静态成员判据的子集按嵌套声明折叠呈现（域内引用源码拼写）；非静态成员保持既有分离路径。纯静态族输出与非静态成员分离呈现 SHALL 逐字不变。

#### Scenario: 混合族静态子折叠

- **WHEN** N1 形（静态 Stat + 非静态 Inner 混合）家族三方 Java 8 重编
- **THEN** `static class Stat` 嵌套声明呈现、`new Stat()` 源码拼写，运行与原 class 一致（Inner 分离路径不受影响）

#### Scenario: 既有族不变

- **WHEN** 输入为纯静态族（M1/M2）或纯非静态族
- **THEN** 前者与本变更前逐字一致；后者保持分离（不折叠）

### Requirement: 实例字段链式赋值的呈现

当 `dup_x1` 的值跨 n 个实例 putfield 存活、每一 putfield 的 receiver 是同一 `this` 的 SSA 值、且值的全部消费是这些 putfield 时，系统 SHALL 按字节码序呈现 n 个独立实例赋值（源求值序从右到左），方法行为完整。

#### Scenario: this 链主锚
- **WHEN** 输入为固定 `CP`（`this.a = this.b = this.c = 5`，`javac --release 8`）的 class 并恢复
- **THEN** 方法 SHALL 完整呈现且整类剥离编译后 `-Xverify:all` 行为一致

#### Scenario: 静态与复合零回退
- **WHEN** 输入为 CH 静态链或 SC/BF 复合锚
- **THEN** 渲染 SHALL 逐字节不变

#### Scenario: 跨对象链仍拒
- **WHEN** 链中 putfield 的 receiver 非同一 SSA 值（如 `o1.a = o2.b = 5`）
- **THEN** 拒绝 SHALL 逐字保持

### Requirement: Instanceof preserves boolean results and operand evaluation

系统 SHALL 在已有可恢复区域内呈现真实类型测试，正确处理null、类、接口和数组目标及其boolean用途，保留操作数的单次求值、旧值、原有检查与异常。恢复的Java静态类型上下文 MUST 允许该类型测试，不能因源码加宽在字节码中消失而生成不相容的类型比较；MUST NOT 为此引入目标类型的收窄检查、折叠测试为常量或丢失生产者。无法可靠呈现的消费者 SHALL 保留类型测试与必要生产者来源。

#### Scenario: Object inputs flow through existing boolean contexts

- **WHEN** Object参数或调用结果被测试为普通类、接口、原始数组、引用数组或多维数组，并直接返回、写入boolean局部或由已有分支使用
- **THEN** 恢复完整正面类 SHALL 能按Java8重编译，null和各兼容/不兼容输入的值及调用次数与原class一致，不把boolean写成int或错误的零比较

#### Scenario: Widening disappeared from bytecode

- **WHEN** 合法原源码先把String、String数组或返回String的调用安全上溯Object，再测试为不相容的Integer、int数组或Runnable，而字节码没有记录该加宽
- **THEN** 恢复 SHALL 保留可编译的引用静态上下文，实际行为与原class一致；不能输出String instanceof Integer等被javac拒绝的文本，也不能改为会抛CCE的目标类型cast

#### Scenario: Original checks and abrupt completion are retained

- **WHEN** 操作数包括显式checkcast、一次性调用、null或生产者自身抛错
- **THEN** 原检查与调用 SHALL 按原顺序只求值一次；null测试为false，生产者错误或原checkcast的CCE保持其位置，不因输出已知boolean值而省掉效果

#### Scenario: A recovered functional value retains its target type

- **WHEN** 已由现有规则恢复的lambda或命名方法引用直接供给类型测试，字节码中的函数式工厂类型可证明
- **THEN** 输出 SHALL 保留可编译的函数式目标及必要安全加宽，不能把Object作为lambda的函数式目标；原工厂及类型测试不能被常量结果替换

#### Scenario: Unsupported consumers remain explicit

- **WHEN** 类型测试结果被丢弃、重复消费、用于不合法的Java整数上下文，或经过本项未覆盖的0/1汇合
- **THEN** 未证明部分 SHALL 明确引用相关bytecode、测试与必要生产者BCI/物理成员，不能生成非法表达式语句、boolean算术或漏掉延期调用

#### Scenario: Evidence and budget follow committed output

- **WHEN** 请求默认或全部来源，或正文/来源预算在新表达式处耗尽
- **THEN** 默认请求 SHALL 不构造未请求来源，完整映射 SHALL 覆盖真实测试及操作数；正文停止不发布半个表达式，来源停止不改变已提交正文或发布未支付映射

### Requirement: Same-class integer names in direct array returns

系统 SHALL 在完整普通方法直接返回已恢复的一维int数组初始化器、且直接int字面量对应唯一同类static final int常量字段时，以不被该方法词法绑定遮蔽的字段名呈现该元素。系统 MUST 保持完整类的数组值、每次调用分配、求值顺序和运行输出，并保留全部物理成员及指令来源；相等数值不得被描述为原源码确实使用该符号的证明。

#### Scenario: Unique constant in a direct int array initializer
- **WHEN** 完整方法返回 `new int[] { 127, 129, 65535 }`，当前类唯一常量字段CONST_INT的值为65535且名称未遮蔽
- **THEN** 系统 SHALL 将对应元素呈现为CONST_INT，保持其它元素和成员，完整重编执行与原类逐字输出相同

#### Scenario: Exact token origins include repeated names
- **WHEN** 一个或多个直接数组元素被呈现为同类常量名，其物理指令位置与输出范围可以逐个唯一确定
- **THEN** 系统 MUST 为每个名称的确切token记录对应Field和该方法的指令来源，不得把整个return或数组范围冒充名称范围；无法唯一对应时保留原呈现

#### Scenario: Candidate ambiguity or lexical shadowing
- **WHEN** 候选字段表不完整、同值字段有歧义、名称被parameter/local/resource/catch等绑定遮蔽，或方法名称事实不完整
- **THEN** 系统 MUST 不提交受影响的数组名称替换及其来源记录，并保持数值与原运行语义

#### Scenario: Unsupported expression or competing body projection
- **WHEN** 返回形状为嵌套/非int数组、未完成store链、cast/算术元素，或当前正文已由其它呈现修改且不能证明仍是原恢复正文
- **THEN** 系统 MUST 保留不在本片准入范围内的元素及当前有效正文，不得扩大整数替换或覆盖已有派生呈现

#### Scenario: Stop and evidence independence
- **WHEN** 名称证明、范围恢复、输出或最终发布前遇预算停止/取消，或相同输入选择默认与完整证据
- **THEN** 系统 MUST 不发布半完成的方法或来源记录，准确传播停止；证据选择不得改变完整正文或常量准入，原switch名称恢复仍保持既有行为

### Requirement: Proved single-receiver int field multiplication is recoverable

当同次字段与值流证据证明非静态 `int` 字段在同一基本块内读取一次、执行准确整数乘法、写回同一位置，且读写 receiver 是一次求值产生的准确复制、旧值和乘积均没有额外消费者时，Java 8 恢复 SHALL 能输出一次 `*=` 语句。输出 MUST 保持 receiver 与 RHS 的求值次数、读写和异常顺序、整数溢出语义，以及全部物理字段与指令来源。字段同名或接收者呈现相同文本 MUST NOT 代替位置身份与效果证据。

#### Scenario: Nested int field multiplication

- **WHEN** 完整类族中的实例方法只执行 `this.a.f *= n` 后无值返回，`f` 是准确 int 字段，receiver、复制、读、乘、写及 RHS 依赖满足同次完整证明
- **THEN** 输出 SHALL 保留嵌套 receiver 并写出 `*=`，完整生成类族 SHALL 能原样 Java 8 重编并在验证运行中得到与原程序相同的字段结果

#### Scenario: Distinct explicit receiver reads remain distinct

- **WHEN** 显式字段赋值的读 receiver 和写 receiver 来自两个不同字段读取，而本次证据没有证明它们是同一次求值的复制
- **THEN** 本片 MUST NOT 将其合并为复合赋值，已有普通赋值恢复和每次读取的来源 SHALL 保留

#### Scenario: Update proof does not close

- **WHEN** 读写成员或 receiver 身份不一致、目标不是 int 实例字段、复制/旧值/乘积有额外消费者，或者依赖区间/指令顺序不满足证明
- **THEN** 本片 MUST NOT 发布乘法复合赋值，原投影或可定位拒绝 SHALL 保留所需生产者、效果和物理来源

#### Scenario: Evidence requests do not alter semantics

- **WHEN** 同一原始类族分别以默认与完整 evidence 请求恢复
- **THEN** 生成正文及每个物理方法的正文与来源 SHALL 恒同，额外证据记录与预算使用量可按请求不同

#### Scenario: Proof or emission stops

- **WHEN** 证明或发射遇到预算/取消停止
- **THEN** 系统 MUST 遵循现有 Stop 契约，不发布半条更新或半份来源，不将停止解释为成功的乘法恢复

### Requirement: Integer operands returned as boolean preserve the JVM low bit

对已可完整呈现的整数操作数，系统 SHALL 在实际 `ireturn` 与方法 `Z` 返回描述符共同证明转换时，生成可重编译且与原 JVM 的最低位结果一致的 Java。该规则 SHALL 只作用于返回消费位置，不改变操作数在普通赋值、调用、字段或数组位置的类型。

#### Scenario: Direct integer return

- **WHEN** 合法 Java 8 class 的 `(I)Z` 方法以 `ireturn` 返回已呈现的 int 参数，输入包含 0、1、2、3、-1、-2 和整数极值
- **THEN** 生成的完整类 SHALL 编译、验证执行并逐项返回与原 class 相同的 boolean；输入 2 MUST 为 false，3 MUST 为 true

#### Scenario: A single effectful operand

- **WHEN** 返回值由一次可呈现的调用或字段更新产生，且最终由实际 `ireturn Z` 消费
- **THEN** 输出 SHALL 保留该操作数一次求值、写后字段完整整数值及其异常/同步顺序，仅将返回结果转换为 boolean

#### Scenario: Structured return destinations

- **WHEN** 已恢复的同步返回或 switch 臂下推把一个已呈现整数值交给共同的 `ireturn Z`
- **THEN** 每条可证明的返回路径 SHALL 应用同一最低位语义，保留原分支、监视器和表达式求值位置，不把臂值的来源冒充共同返回指令

#### Scenario: Proven boolean and raw numeric boundary remain distinct

- **WHEN** 返回值已由签名或局部事实证明为 boolean，或为可直接拼写的 0/1 常量
- **THEN** 系统 SHALL 保留等价的 boolean 返回；它 MUST NOT 因整数返回规则而把 `(Z)B/C/S` 非规范原始载荷改写成 0/1

#### Scenario: Missing integer evidence is refused

- **WHEN** 返回操作数不能完整呈现为 B/C/S/I，或实际返回指令与本项准入不符
- **THEN** 系统 MUST 保留可定位拒绝及相关生产者/返回来源，不得凭 `Z` 描述符推断任意值是 boolean

### Requirement: Boolean return adaptation keeps bounded and repeatable evidence

整数到 boolean 的返回转换 SHALL 沿用现有有界 AST、来源、停止及证据选择契约；不能因证据详略改变正文或在预算不足时发布半个转换。

#### Scenario: Operand and return have separate origins

- **WHEN** 对同一已恢复返回请求默认、完整证据和 replay
- **THEN** 正文 SHALL 相同，完整来源 SHALL 同时指出原值生产位置与实际 `ireturn`，包括共享返回与字段更新形态

#### Scenario: Budget or cancellation interrupts conversion

- **WHEN** 输出、分析或来源物化预算不足，或请求在转换期间取消
- **THEN** 操作 SHALL 按现有停止契约终止，不发布部分 Java 表达式、丢失可观察生产者或改变再次请求的转换结果

### Requirement: Class source projects proved interface field initialization

对于 Java 8 普通接口，类源码 SHALL 仅在接口自身所有字段的初始化来源、赋值目标、求值顺序、一次执行与重编译后初始化阶段均可证明时，将 `<clinit>` 中的运行时赋值恢复为字段声明初始化式。原字段只有 `<clinit>` 写入时，投影 MUST NOT 使生成源码把它变成编译期常量；不能证明 RHS 在 Java 源码中仍是非常量表达式则 SHALL 拒绝整组。生成文本 MUST 是该范围内合法的接口源码；重编译后的初始化结果、调用次数、顺序与异常观察 MUST 和原 class 一致。投影 MUST 保留物理字段及 `<clinit>` 的身份、原始恢复报告与被搬移效果的来源；字段表顺序、字段名或恢复后的 Java 文本本身 MUST NOT 被当作执行顺序证明。若整组无法忠实投影，系统 SHALL 明确保留未恢复工作或停止原因，MUST NOT 把部分初值写成貌似完整的接口源码，也 MUST NOT 声称已编译或验证。

#### Scenario: Several effectful field initializers

- **WHEN** 普通接口有一项 `ConstantValue` 字段及三项无 `ConstantValue` 字段，后者各由 `<clinit>` 按顺序唯一赋值且值的计算有可观察调用
- **THEN** 类源码 SHALL 给三项各写一个初始化式，不写接口 `static {}`，并保留常量字段原初值；完整 Java 8 重编译、`-Xverify:all` 及初始化轨迹 SHALL 与原 class 相同

#### Scenario: Physical field table differs from execution order

- **WHEN** 两个无 `ConstantValue` 字段的物理字段表顺序与 `<clinit>` 的赋值顺序不同，但完整轨迹仍满足安全投影条件
- **THEN** 源字段声明的求值顺序 SHALL 服从已证 `<clinit>` 顺序；报告中的原始字段表索引与声明归属 MUST 仍可对照，生成源码执行结果 MUST 与原 class 相同

#### Scenario: Qualified forward field read observes a default value

- **WHEN** 较早初始化式以限定名读取同接口较晚才写入、且不是编译期常量的字段，即使物理字段表把被读字段排在前面
- **THEN** 投影后的执行 SHALL 保留该读取在较晚写入之前的事实及其默认值；若无法证明源声明顺序与名称绑定会保留此观察，SHALL 拒绝整组，MUST NOT 输出可编译但错值的字段初值

#### Scenario: Constant fields and initialization source remain distinct

- **WHEN** 一些字段有真实 `ConstantValue` 属性，另一些只有 `<clinit>` 赋值
- **THEN** 同一字段 MUST NOT 获得两个初始化式或把运行时赋值伪称为 `ConstantValue`；原 `<clinit>` 的物理身份、报告与投影来源 SHALL 保留

#### Scenario: Runtime constant write must not become a compile-time constant

- **WHEN** 合法接口 class 的 `EARLY` 在 `<clinit>` 先读取尚无 `ConstantValue` 的 `LATE` 默认值，之后 `LATE` 才由常数指令写入 9，原 JVM 观察为 `0|9`
- **THEN** 投影 SHALL 保留 `0|9` 的初始化阶段观察，或拒绝整组；MUST NOT 输出会使 javac 生成 `ConstantValue`、将较早读取内联为 9 并运行成 `9|9` 的貌似完整源码

#### Scenario: Unproved or additional initialization effects

- **WHEN** 接口初始化含额外副作用、重复/遗漏字段赋值、跨块或异常处理流、数组或值的来源无法呈现、字段身份或求值位置无法证明
- **THEN** 系统 SHALL 拒绝整组投影并保留相关来源与明确原因；MUST NOT 删除效果、重排异常或只将部分赋值搬到字段

#### Scenario: Stop and unaffected class kinds

- **WHEN** 初始化的读取、分析或输出遇到预算拒绝/取消，或输入不是本要求支持的普通接口
- **THEN** 执行状态 SHALL 如实记录停止或沿用该类种原有行为；MUST NOT 把停止当成空初始化，也 MUST NOT 将普通类、枚举或注解类型的 `<clinit>` 套用本接口投影

### Requirement: 不同汇合点之间的条件值组合

当一个 Java 条件值先在内层分支汇合，经过可完整证明的直线值运算，再作为外层分支的一臂进入另一个汇合点时，系统 SHALL 恢复完整的 Java 条件表达式或等价控制流。输出 MUST 保持每个测试、被选中的调用、运算和最终消费的原有求值顺序与次数；所有可达的汇合后指令 MUST 有唯一的源码归属。只有整个控制流和值依赖均已证明时才能呈现，任何局部成功不得留下空臂、未定义值或缺失返回。

#### Scenario: 内层值经运算进入外层返回

- **WHEN** 外层真臂的内层两臂先汇合为一个整数，再加常量并与外层假臂的整数汇合，最后返回
- **THEN** 完整类 SHALL 可用 Java 8 重编，三个正常输入各只执行所选调用，返回值和可观察效果顺序与原 class 一致

#### Scenario: 被选调用抛出异常

- **WHEN** 内层任一被选调用或外层假臂调用在产生值前抛出不同异常
- **THEN** 恢复后的完整类 SHALL 只保留该路径已经发生的效果并传播相同的异常；未被选调用不得执行，后续加法与返回不得发生

#### Scenario: 内层汇合后的物理来源

- **WHEN** 两个条件分支的汇合点不同且内层汇合后仍有可达指令
- **THEN** 默认与完整证据模式的 Java 正文 SHALL 一致，映射 SHALL 覆盖内层汇合、桥接运算、外层汇合和分支转移的实际物理指令，各指令只能由一个呈现位置或保守引用归属

#### Scenario: 组合证明不完整

- **WHEN** 中间结果有额外消费者、桥接段含独立效果或未知指令、存在异常或子程序边、外部入口或重叠归属，或者预算/取消在证明或呈现时停止处理
- **THEN** 系统 MUST NOT 发布部分折叠的条件表达式；保守结果 SHALL 保留整个候选范围的物理来源、拒绝原因或既有停止状态

#### Scenario: 相邻条件形状不退化

- **WHEN** 普通两臂条件值、所有叶子共用一个汇合点的嵌套条件值或无法证明的循环、switch、异常处理形状被处理
- **THEN** 已支持形状 SHALL 保持原有可执行行为和来源，无法证明的形状 SHALL 保持保守引用，不得被误识别为跨汇合点条件值

### Requirement: 资源句柄跨 finally 的 IO 读取呈现

当方法的形状是资源卫（资源局部在保护体内被循环读取、在 finally 中被 close、行集覆盖同一 finally、
close 接收者 SSA 同一、body 含循环与会抛调用、完成形为保存返回值）时，系统 SHALL 按
`try { … } finally { r.close(); }` 源码形态呈现，方法行为完整。

#### Scenario: 三层包装链主锚
- **WHEN** 输入为固定 `IO`（BufferedReader/InputStreamReader/FileInputStream 链 + readLine 循环 + finally close，`javac --release 8`）的 class 并恢复
- **THEN** `countLines` SHALL 完整呈现（0 族拒绝、一个 `finally`、一次 `close()`），三腿（巡查 jar + 双腿）文本逐字节相同；同一证书形在 caller-owned 流上（`IOMidRead.countRemaining`）剥离重编译后 SHALL 在双腿 `javac` 下编译、`-Xverify:all` 下由同一驱动跑出与原生 class 逐字相同的输出（正常完成 + 中途读异常时 finally 的 close 均被观测）

#### Scenario: 平台 ctor 实参宽化
- **WHEN** `FileInputStream` 作 `InputStreamReader` ctor 实参或 `InputStreamReader` 作 `BufferedReader` ctor 实参
- **THEN** 按 `platform_reference_argument_widens` 既有渲染呈现（表行封闭，javap 转录）

#### Scenario: 三层构造链的深度边界
- **WHEN** 一条三层构造链（如三层包装链自身）或四层链
- **THEN** 三层 SHALL 呈现为单个 `new` 表达式；四层 SHALL 保持 `new@1` 最外层拒绝

#### Scenario: 单行锁卫、固定 void-loop 与多资源仍拒/不变
- **WHEN** 输入为 LK 三法（渲染逐字节不变）、固定 CF-16 void-loop 形（渲染逐字节不变）或多资源嵌套 try/close 带返回值形
- **THEN** 渲染/拒绝 SHALL 逐字保持

#### Scenario: 登记的 copy 族边界
- **WHEN** 输入为 `IO.readAll`（`FileReader` 手动 char 循环：其 loop test 的 copy-and-store dance 目标可观察）
- **THEN** SHALL 保持 copy 族循环测试纯度判据的拒绝逐字（登记边界；其后续片自带负例设计）

### Requirement: 标注循环尾段完整覆盖与源码式标签

系统 SHALL 在标注循环（含 `continue label`）的尾随语句段接受"非 void 调用后紧随丢弃其结果"的语句，使尾段全部物理 BCI 进入覆盖、输出无 `@bytecode` 引用残留；标签 SHALL 以源码式简名拼写（无内部合成痕迹）。17a 的负例与 TWR 路径 SHALL 零变化；行为 SHALL 与原 class 逐字一致。

#### Scenario: 尾段残留消除

- **WHEN** `outer: for (…) { inner; …; chainAppend(); tail(); }` 含 `continue outer`，三方 Java 8 重编运行
- **THEN** 输出零引用残留，标签为源码式拼写，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 对照与既有路径不变

- **WHEN** 输入为无标注循环、直线体调用语句或 17a 的 TWR 形态与负例
- **THEN** 输出（除标签拼写本片有意变化外）与本变更前逐字一致

### Requirement: lambda 呈现可重编（体内联或非冲突伴生名）

系统 SHALL 对直线体的伴生 `lambda$…` 方法（单 return 表达式或直线序列、形参按位只读、单用途）将其体内联进 lambda 表达式并隐藏伴生方法；复杂体伴生 SHALL 重命名为非冲突名（`$jarde` 后缀）并同步调用位。伴生多用途形状 SHALL 保持既有呈现；无 lambda 类输出 SHALL 逐字不变。

#### Scenario: 含 lambda 类可重编

- **WHEN** Y1 形（四 lambda 位点 + 伴生）三方 Java 8 重编
- **THEN** lambda 表达式呈现伴生体（或非冲突伴生名），`javac --release 8` 通过，运行与原 class 逐字一致（`hi!`/`45`/`[b, aa]`/`8`）

#### Scenario: 无 lambda 与负例不变

- **WHEN** 输入为无 lambda 类或伴生多用途形状
- **THEN** 前者与本变更前逐字一致；后者保持既有呈现

### Requirement: lambda 对原生数组捕获的 SHALL 以有据类型参与一致性判据

当 lambda 站点（`invokedynamic`）捕获一个**原生数组**局部（`newarray` 产物，如 `int[] t`；描述符 `[I`..`[J` 十种之一）且站点描述符与实现描述符对该捕获**一致**陈述为数组类型时，系统 SHALL 以**有据可查的该数组类型**参与捕获三方一致性判据（帧/站点/实现），而不得以帧层对 `newarray` 的保守 `Unknown` 引用（呈现为 `Object`）将其判为不一致——从而该形恢复为源级 lambda 捕获（与引用类型捕获同构的内联呈现）。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试恢复 invokedynamic lambda 站点的原生数组局部捕获
- **THEN** 系统 MUST 满足以下全部约束：

当 lambda 站点（`invokedynamic`）捕获一个**原生数组**局部（`newarray` 产物，如 `int[] t`；描述符 `[I`..`[J` 十种之一）且站点描述符与实现描述符对该捕获**一致**陈述为数组类型时，系统 SHALL 以**有据可查的该数组类型**参与捕获三方一致性判据（帧/站点/实现），而不得以帧层对 `newarray` 的保守 `Unknown` 引用（呈现为 `Object`）将其判为不一致——从而该形恢复为源级 lambda 捕获（与引用类型捕获同构的内联呈现）。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试恢复 invokedynamic lambda 站点的原生数组局部捕获
- **THEN** 系统 MUST 满足以下全部约束：

三方一致性判据本身（`frame_type != site_type || site_type != implementation_type` 则拒，`jre_lambda_sam_types`）SHALL **逐字保留**：站点与实现真不一致、或捕获值类型无可据陈述时仍 SHALL 拒绝。若实现走帧层给名（方向 A），`RefType::Unknown` 的既有消费面 SHALL 逐一核对无行为依赖（记录存证据）；若走陈述类型（方向 B），类型陈述 SHALL 来自字节码陈述的事实（LVT 或 `newarray` 的 `atype` 码），不得发明。

#### Scenario: 完整契约 3

- **WHEN** 系统尝试恢复 invokedynamic lambda 站点的原生数组局部捕获
- **THEN** 系统 MUST 满足以下全部约束：

`multianewarray` 产物的捕获（`int[][]` 等）与 `anewarray` 路径（已恢复）不在本能力范围内。


#### Scenario: 原生数组捕获恢复

- **WHEN** 真 javac 8 与 javac 23 `--release 8` 双腿编译的 `P02_lambda`（`static int sum(List<Integer> l){ int[] t={0}; l.forEach(i -> t[0]+=i); return t[0]; }` 及 `map` 方法）经 `class-source` 呈现
- **THEN** `sum` 的 lambda 站点恢复为源级捕获内联（与 `map` 的 `StringBuilder` 捕获同构），源码区 0 引注（修复前 3 条：BCIs 15/8/9）；渲染源集 `javac --release 8` exit 0，运行输出 `6` 与原 class 一致

#### Scenario: 引用捕获与既有验收零回退

- **WHEN** `P02_lambda.map`（StringBuilder 捕获）与 DT-26 既有验收 fixture（`dt26-lambda-capture`）经呈现
- **THEN** 渲染文本与修改前逐字节相同

#### Scenario: 真不一致仍拒绝

- **WHEN** 合成探针使站点描述符与实现描述符对同一捕获操作数陈述不同类型（无据可查为一致）
- **THEN** 保持 `jre_lambda_sam_types` 拒绝——判据逐字未放宽，改变的只是原生数组的类型取值来源不再天然 `Object`

#### Scenario: 无版本判据

- **WHEN** 审查本片生产 diff
- **THEN** 无 `java_release`/`major_version` 分支；双腿（真 javac 8 / javac 23 `--release 8`）行为相同（本形本就双腿一致拒绝）

### Requirement: Recompilable projection of compiler-generated lambda helpers

当类源码投影能从当前物理类的完整事实证明一个 LambdaMetafactory 站点准确指向该类的私有静态 synthetic lambda helper，且 helper 的完整方法体在支持范围内可被源码投影时，系统 SHALL 将 helper 的已证明计算写入 lambda 体。系统 SHALL 仅在同一完整类范围证明该 helper 的每个引用都由已识别并成功投影的 LambdaMetafactory 实现句柄持有、且省略不会移除任何普通调用或其它成员可观察引用时，才省略 helper 声明。整组 helper 的投影与省略 MUST 原子提交；预算、取消、缺失成员/方法体、未支持指令或不完整引用清点 MUST 阻止不完整 helper 集合被省略。无法证明时 MUST 保留未投影的成员及可定位的拒绝信息。

#### Scenario: 0/1/2 参数无捕获 helper 可安全投影

- **WHEN** 无捕获 Java 8 LambdaMetafactory 站点唯一指向同类的私有静态 synthetic lambda helper，SAM 参数为 0、1 或 2 个原始 `int`，helper 完整方法体是本规则支持的直线表达式，且全类引用清点证明只由已投影站点引用
- **THEN** lambda 体直接包含 helper 的计算，类源码省略该 synthetic helper；原始、JADX 与 Jarde 完整源码均可由 `javac --release 8` 编译，且运行结果经 `java -Xverify:all` 与原 class 一致

#### Scenario: Helper has another or unknown use

- **WHEN** helper 被普通 invoke、其它未支持的动态站点、无法解析的成员引用使用，或全类引用清点未完整结束
- **THEN** 系统 MUST NOT 省略该 helper；不得根据 `lambda$` 名称或单个 bootstrap 站点推断它没有其它使用

#### Scenario: Incomplete or unsupported helper body

- **WHEN** helper 声明缺少精确私有/静态/synthetic 标志、方法体缺失或部分读取，或其控制流、异常、effect、调用、类型适配超出本片可证明的直线表达式范围
- **THEN** 系统 MUST NOT 把部分方法体内联成 lambda，也 MUST NOT 省略相关 helper；输出保留成员和拒绝来源

#### Scenario: Class-wide projection stops before commit

- **WHEN** helper 用途清点、方法读取或投影因预算/取消而未完成
- **THEN** 系统 MUST NOT 发布只省略部分 helper 的完整类投影，且报告保留实际停止原因与已读取的物理来源

### Requirement: 局部可空引用门控的调用清理恢复为唯一 finally

系统 SHALL 在两行 any 异常表（正文行 + 自保护绑定行）、`[aconst_null, astore s]` lead、受保护正文内同一槽的赋值全集均有出处、两份"`aload s; ifnull exit; aload s; invoke ()V`"副本逐参数同形、保存返回与原 Throwable 身份均被证明时，输出唯一 `try/finally`：lead 呈现为局部声明与 `= null` 初始化，清理折叠为一份 `if (local != null) { local.close(); }`，两份副本的全部物理 BCI 均有来源映射。证明不完整时 MUST 保守拒绝，不得发布部分结构或改判为无条件清理。

#### Scenario: 正常与异常路径行为

- **WHEN** 固定形态类以原 class、固定 JADX Java-input、Jarde 三方 `javac --release 8` 重编并运行
- **THEN** 正常路径清理恰执行一次并返回正文值；正文抛错路径清理恰执行一次且原值重抛；正文赋值为 null 时跳过清理；清理自身抛错时新异常覆盖原异常；`java -Xverify:all` 全通过且逐路径一致

#### Scenario: 证明失败的安全拒绝

- **WHEN** 无 lead null 初始化、判空方向反转、两副本槽或调用目标不一致、正文区间外同槽赋值、副本文法增删，或保存/重抛身份改写
- **THEN** 系统 MUST 拒绝唯一 finally 投影，保留可定位的物理与 SSA 证据，不得把条件清理改判为无条件清理或用户 catch

#### Scenario: 与相邻证书互不误触

- **WHEN** 输入是 Test14 字段判空、Tf4 布尔标志或本形态的近邻变体
- **THEN** 各证书只命中自己的文法；其它形状保持既有恢复或拒绝行为不变

#### Scenario: 停止与来源

- **WHEN** 证明、区域构造或输出被取消或耗尽预算
- **THEN** 原子停止，无半成品；成功时 lead、正文、两份副本与保存/重抛的全部目标 BCI SHALL 在 source map 中可查

### Requirement: A proved local postfix value can appear in an array initializer

当数组元素的旧局部值读取与立即发生的同槽加一更新完整构成 Java 后置自增值时，系统 SHALL 在该元素位置呈现 `local++`，并保持后续元素读取更新后的局部值。输出 SHALL 可用 Java 8 编译，原 class 与生成类的数组值及局部整数溢出行为 MUST 相同。

#### Scenario: Old value and later updated value

- **WHEN** 原 class 的元素字节码来自 `new int[]{1, a++, a * 2}`，且后一个元素读取自增后的 `a`
- **THEN** 输出 SHALL 在第二元素写出一次 `a++`（实际标识符可由命名策略决定），第三元素 SHALL 使用更新后的局部值；`-2`、`0`、`1`、`7` 和 `Integer.MAX_VALUE` 的数组结果 MUST 与原 class 一致

#### Scenario: Exact physical provenance and one evaluation

- **WHEN** 后置自增元素被提交为数组创建表达式
- **THEN** 旧值读取、局部更新、数组分配、索引、所有元素生产者与写入的真实 BCI SHALL 可追踪；更新只执行一次且发生在下一元素求值之前

### Requirement: Similar local updates do not become postfix increments without proof

系统 MUST 仅对同槽、增量一且求值/消费位置闭合的形状写 `local++`；证明不足时 SHALL 保留原普通语句或完整来源拒绝，不发布有错误副作用的数组初始化表达式。

#### Scenario: Increment amount is two

- **WHEN** verifier-valid class 的旧值读取后是 `iinc slot,2` 而非 `iinc slot,1`，其输入 0 的真实数组为 `[1, 0, 4]`
- **THEN** 输出 MUST NOT 把该元素写作会产生 `[1, 0, 2]` 的 `local++`；任何可编译输出的结果 SHALL 为 `[1, 0, 4]`

#### Scenario: Different slot or extra consumer

- **WHEN** 更新的槽与旧值读取不同，或旧值/更新后的局部另有不能归属的读取、入口、异常区边界
- **THEN** 系统 MUST 拒绝该后置自增投影，且不发布只恢复部分数组链的正文

#### Scenario: Bounded or cancelled analysis

- **WHEN** 证明期间预算耗尽或任务取消
- **THEN** 执行状态 SHALL 按现有停止合同返回，MUST NOT 留下只抑制局部更新或只抑制数组写入的部分文本

### Requirement: 锁卫循环 finally 的呈现

当方法的形状是锁卫（`lock()` 为行前唯一会抛调用、保护体含循环、正常路径保存返回值后 `unlock()`、异常路径 handler 仅 `unlock()` 与重抛、两份 unlock 的接收者 SSA 同一）时，系统 SHALL 按 `lock(); try { … } finally { unlock(); }` 源码形态呈现，方法行为完整。

#### Scenario: 有界缓冲主锚
- **WHEN** 输入为固定 `LK`（take/put/tryLockQuick，`javac --release 8`）的 class 并恢复
- **THEN** 三法 SHALL 完整呈现且整类剥离编译后 `-Xverify:all` 输出与原一致

#### Scenario: TWR 与真两份副本零回退
- **WHEN** 输入为 TWR 系列锚或非锁形的真两份清理副本形
- **THEN** 渲染/拒绝 SHALL 逐字不变

#### Scenario: 非同一锁与自保护行仍拒
- **WHEN** 两份 unlock 接收者不同一，或 handler 含自保护行
- **THEN** 拒绝 SHALL 逐字保持

### Requirement: 已证单出口循环臂可以在内层 if 的局部 join 续接

当内层 `if` 的一个臂是完整且只有一个正常出口的循环、另一臂是直线区域，且两个臂的实际出口和 canonical 入边都唯一汇于同一局部 join 时，系统 SHALL 在外层 arm 内继续走访该 join 到父边界的已证直线尾部；MUST 保持各 canonical block 唯一归属、来源完整及执行顺序。

#### Scenario: 内层循环后仍有外层 arm 语句

- **WHEN** `LoopIfJoin.run(ZZ)I` 的 BCI 6 内层 `if` 一臂在 BCI 10–12 跳到 26，另一臂是 BCI 15–23 的单出口循环，BCI 26 执行 `value += 10` 后再到外层 BCI 34
- **THEN** Jarde SHALL 恢复完整的嵌套 `if`、循环和仅执行一次的后续加法，且原/JADX/Jarde 完整 Java 8 类的 `-Xverify:all` 输出 MUST 均为 `4 / 13 / 11`

#### Scenario: 不能证明唯一循环出口或 join

- **WHEN** 循环臂有额外 break/return、异常或子程序边，join 有第三个入口，循环出口与直线臂目标不同，或尾部已被另一 Region 认领
- **THEN** 系统 MUST 保留保守引用/解释，不能丢弃尾部、重复拥有 block 或把局部 slot 拒绝直接当作放宽结构的理由

#### Scenario: 有界分析中断

- **WHEN** 出口、入边或尾部所有权证明受预算或取消中断
- **THEN** 系统 MUST 返回不完整/中止状态，不得发表只含内层循环而缺少外层后续语句的完整方法

### Requirement: 循环体内两条循环跳转边可证明并呈现

系统 SHALL 在循环体内存在恰两条循环跳转边（break/continue 的任意标签与目标组合）时，按各边目标语义（离开循环 vs 回 header）归类证明并正确呈现 `break`/`continue` 语句。单跳转全矩阵、break 与非循环控制组合及既有循环通道 SHALL 逐字不变；三条及以上跳转或与守护边交叠的形状 SHALL 保持既有拒绝或登记。

#### Scenario: 双守卫循环恢复

- **WHEN** `for (…) { if (k == 1) break; if (k == 0) continue; … }` 三方 Java 8 重编运行
- **THEN** 两条跳转语句完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有形态不变

- **WHEN** 输入为单跳转（任意目标深度/标签）、break+return 或三跳转
- **THEN** 前两者与本变更前逐字一致；后者保持既有拒绝

### Requirement: 循环体内单行具名 catch 的异常范围准确恢复

当 Java 8 方法的循环体内包含单行具名 catch、其保护区不跨该循环的测试或递增块、handler 无普通前驱且其唯一续接点汇合回循环内部时，系统 SHALL 只在异常派发顺序、效果顺序与保护区结构全部闭合时恢复该 try/catch，且恢复输出重编运行后与原 class 行为一致。

#### Scenario: 固定三循环形锚点
- **WHEN** 输入为固定 `DV`（plainFor/whileLoop/forEach）与 `DF`（loopCatch/loopFinally）Java 8 class 并恢复、重编、运行
- **THEN** 三循环形的循环内 try/catch SHALL 全部恢复，完整类通过 `javac --release 8` 与 `java -Xverify:all`，`loopCatch({1,-2,3})` 输出 `3`，与原 class 一致

#### Scenario: 对照组零回退
- **WHEN** 输入为无 try 的同构循环、循环内 try-finally（continue 交互）与已验收 fragmented-loop-catches 既有 fixture
- **THEN** 既有恢复 SHALL 逐字节不变，循环内 try-finally 的等价分布输出与原 class 行为一致；固定 DF.loopFinally 的 handler51 质量差距 MUST 独立记录并以实际完整类编译/运行判断验收，不得从诊断推断编译失败、删除该方法或修补生成源码

#### Scenario: 结构判据不满足时维持拒绝
- **WHEN** 保护区跨循环测试/递增块、handler 有普通前驱、异常表行交叉或共享、或 SSA 局部读写不能在同一词法 catch 内闭合
- **THEN** 系统 MUST 保持整方法响亮拒绝并给出可定位诊断，不得因放宽不可归约检查而发布行为不同的输出（jadx 在本形状把 throw 提出 try 外的行为错码是反例）

#### Scenario: for-each 形与插桩结论
- **WHEN** 输入为 for-each + try/catch 简化形（无 throw-if）
- **THEN** 恢复 SHALL 与 Q-iii 同次事实对应；独立 SSA/作用域门 MUST 拆分具体验证及实现任务，未证明时保持准确拒绝，不得以普通 for/while 通过关闭三形验收

#### Scenario: 无限异常重试与正常 break
- **WHEN** 输入为本地 JADX TestTryCatchInLoop 的单行具名 catch 代表，try 正常完成唯一 break，handler 唯一普通回跳 try 起点，普通 CFG 本身没有自然环
- **THEN** 系统 SHALL 在保留原异常派发的局部所有权证明后，用既有 Endless/Try/LoopBreak/LoopContinue 完整恢复；完整类双 JDK、debug/none 重编运行与原计数/事件顺序一致，未匹配的 AssertionError 仍逃逸

#### Scenario: 重试所有权与停止边界
- **WHEN** retry 候选存在 handler 普通入口、另一回跳/出口、共享 protected owner、无法证明的 normal continuation，或新增证明中预算耗尽/取消
- **THEN** 系统 MUST 保持定位明确的拒绝或原 StopReason，不能重入并重复认领 try、吞掉方法尾部、停止后发布部分正文或禁用 overlap 检查

### Requirement: 循环内 else-if 阶梯的早退呈现

当循环体的 else-if 阶梯（≥2 条件臂）含早退 return 臂，且该形状满足 MVP 判据（单层阶梯、无异常表交叉、无 switch 混合）时，系统 SHALL 将阶梯呈现为单一 if-else 树（早退臂为终止叶），方法行为完整。

#### Scenario: 二分查找主锚
- **WHEN** 输入为固定 `BS` 全类（bsearch 形）或 `CB.loopElseIfRet` 的 class 并恢复
- **THEN** 该方法 SHALL 完整呈现（0 canonical-overlap、0 引注）且剥离编译后 `-Xverify:all` 行为与原 class 一致

#### Scenario: 对照三形零回退
- **WHEN** 输入为 `CB` 的无早退/单 if-else/无循环三形
- **THEN** 渲染 SHALL 逐字节不变（既有恢复能力零回退）

#### Scenario: MVP 外形仍拒
- **WHEN** 阶梯与异常表交叉、双层阶梯或 switch 混合
- **THEN** 拒绝 SHALL 保持（如实记录拒绝态，不产出行为不同文本）

### Requirement: 循环测试位 copy-and-store 的呈现

当 dup 值的存储满足双消费舞蹈身份（store 与测试各一消费）、其槽由方法体声明、且呈现位置是该循环测试的原位（其余位置保持既有移动规则）时，系统 SHALL 将测试表达式按源码复合赋值-比较形呈现（`while ((c = read()) != -1)`），方法行为完整。

#### Scenario: FileReader char 循环主锚

- **WHEN** 输入为固定 `IO`（readAll 形，`javac --release 8`）的 class 并恢复
- **THEN** readAll SHALL 完整呈现（IO 类 0 引注）且剥离编译后双腿文件读取驱动（含 EOF）输出与原类一致

#### Scenario: 五族零回退

- **WHEN** 输入为 copy/快照/dup-store/guard 各族锚
- **THEN** 渲染 SHALL 逐字节不变

#### Scenario: 多读者与违反形仍拒

- **WHEN** store 后读者不止测试，或不可观察性违反
- **THEN** 拒绝 SHALL 逐字保持

### Requirement: Class source preserves proved field, method, and parameter declaration annotations

类源码 SHALL 仅依据每个字段、方法和方法参数**自身**的运行时可见/不可见声明注解属性，分别在字段声明前、方法声明前及对应参数类型前写出完整 Java 8 注解使用；MUST 保留注解类型、具名元素和值及属性内顺序，MUST NOT 从 `Deprecated` 标记属性、类级属性、成员名字或其它成员复制注解。参数注解 SHALL 按方法 descriptor 中的参数**位置**对应，long/double 占用的额外 JVM slot MUST NOT 改变其位置。类源码与结构化结果 SHALL 并列保留原属性归属和无法忠实拼写的明确拒绝；一条注解的任一元素失败时 MUST NOT 输出该条的部分源码。此恢复 MUST NOT 改变成员的方法体、字段初始化、`throws`、默认值或无注解成员的签名。

#### Scenario: Field and method runtime-visible annotations

- **WHEN** Java 8 类的一个字段及一个方法各有真实 `@Deprecated` 运行时可见属性
- **THEN** 重新编译的完整类中 `Field.isAnnotationPresent` 和 `Method.isAnnotationPresent` 均与原 class 同为 `true`，普通方法执行值保持相同

#### Scenario: Parameter annotation is attached to its descriptor position

- **WHEN** 方法 descriptor 有多个参数，其中 long/double 占两个 slot，而参数注解属性在某个参数**位置**声明 `@Deprecated`
- **THEN** 源码只在该位置的参数类型前写出注解，重编译后反射的该位置注解类型与原 class 相同；不得偏移到相邻参数

#### Scenario: Runtime-invisible member annotation

- **WHEN** 字段、方法或参数有可拼写的运行时不可见声明注解
- **THEN** 源码保留该位置的注解，重新编译 class 的相应属性保留类型和值；MUST NOT 把它声称为运行时可见

#### Scenario: Ambiguous parameter count refuses parameter annotations

- **WHEN** 参数注解属性计数与方法 descriptor 的参数个数不一致，且没有足够事实证明位置映射
- **THEN** 所有受影响的参数注解保持明确拒绝，不把 annotation index 当成 slot 或擅自左/右对齐；同一方法自身的独立、可拼写注解仍呈现

#### Scenario: One unspellable or repeated annotation does not forge a partial declaration

- **WHEN** 一条成员或参数注解含不可忠实拼写的值、非法 Java 名字，或同一位置同类型重复且无可重复性证明
- **THEN** 该条或重复类型的所有实例不输出部分源码，源码和结构化结果说明拒绝；其它位置或不同类型的已证注解仍可写出

#### Scenario: Damaged attribute or refused read

- **WHEN** 声明/参数注解属性长度或内容损坏、预算拒绝或请求取消
- **THEN** 结果保留真实属性来源及解析/执行停止，MUST NOT 将未完成读取伪装为无注解的完整成功

### Requirement: 直接静态成员类按嵌套声明折叠呈现

系统 SHALL 在外围类的 InnerClasses 直接行存在任意数量的源码可写静态成员类/接口时，将各子类完整恢复文本按行序嵌入外围文本（`static class/interface X …`），并在折叠作用域内把对这些成员的引用按源码拼写重写。分离家族呈现、匿名与枚举投影通道 SHALL 逐字不变；孙代嵌套、非静态成员类与单类输入 SHALL 保持既有行为。

#### Scenario: 多子静态家族折叠

- **WHEN** M1 形（五个直接静态成员：类/接口混合、兄弟继承）家族三方 Java 8 重编
- **THEN** 外围文本含各 `static` 嵌套声明、作用域内引用为源码拼写，`javac --release 8` 通过，运行与原 class 一致

#### Scenario: 既有通道与负例不变

- **WHEN** 输入为逐类分离输出、匿名/枚举投影、孙代嵌套或非静态成员类
- **THEN** 输出与本变更前逐字一致

### Requirement: Proved mixed short-circuit values may feed one Boolean array element store

当 Java 8 方法的有界无环短路测试图以真实 1/0 producer 汇入唯一栈 Phi，该 Phi 的唯一直接 use 是真实 `bastore` 的值操作数，且数组值可证明为 `[Z`，系统 SHALL 在 store 位置使用现有数组元素赋值语法恢复一次惰性 Boolean RHS。系统 SHALL 独立证明数组、下标和值三个操作数的 SSA 身份、一次性和实际求值顺序，并保留所有被认领指令的来源。不能仅凭 `bastore`、1/0 常量、可编译源码或 JADX 输出推断 Boolean 类型。任一物理 owner、正常/异常边、类型、操作数或预算证明不完整时 MUST 原子拒绝相关候选，不得发表部分赋值。

#### Scenario: One Boolean array store preserves three operands
- **WHEN** `array(nullArray)[index(pos)] = (a && b()) || c()` 编译为数组和下标先求值、短路 Phi 作为 BCI 29 `bastore` 的第三操作数
- **THEN** 完整 Java 8 类 SHALL 编译，并在八组布尔输入乘以正常/null/越界三种目标的 24 路径上，数组值、数组/下标/b/c 调用次数及异常类别 SHALL 与原 class 逐行相同

#### Scenario: Null or bounds failure follows RHS evaluation
- **WHEN** `array(nullArray)` 返回 null 或 `index(pos)` 给出越界位置，而 RHS 的 b/c 调用可观察
- **THEN** 恢复源码 SHALL 在适用 RHS 求值后才出现 `NullPointerException` 或 `ArrayIndexOutOfBoundsException`，数组和下标各求值一次，不得提前检查目标或重复 RHS

#### Scenario: Byte array shares the store opcode
- **WHEN** 目标只证明为 `[B` 或组件类型未知，即使真实指令为 `bastore` 且 producer 为 1/0
- **THEN** 系统 MUST 拒绝将其恢复为 `boolean[]` 赋值，并保留候选来源

#### Scenario: Ownership or operand evidence is incomplete
- **WHEN** 物理块有第二 owner、Phi 有第二直接 consumer、数组/下标值有无法证明的用途，或图有额外正常/异常边
- **THEN** 系统 MUST 保留原子 fallback，不得因已识别数组赋值语法而绕过 Region、SSA 或预算合同

### Requirement: Multi-resource try-with-resources proves its nested levels

两个及以上资源的 try-with-resources，在每层行的几何与每层的 close/`addSuppressed` 链都可证明时，SHALL 呈现为一条带多个资源的 `try` 头语句，资源顺序 = 初始化顺序。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试恢复两个及以上资源的 try-with-resources
- **THEN** 系统 MUST 满足以下全部约束：

两个及以上资源的 try-with-resources，在每层行的几何与每层的 close/`addSuppressed` 链都可证明时，SHALL 呈现为一条带多个资源的 `try` 头语句，资源顺序 = 初始化顺序。层级几何 MUST 从字节码证明：每层主异常表行从其资源初始化之后的受保护指令开始，止于该层正常 close 组的精确起点；内层 handler 的异常清理 MUST 由外层主行完整覆盖，或由范围恰好等于该清理段、且 catch 类型与目标 handler 均和外层主行相同的另一行覆盖。该证明 MUST NOT 单凭外层行是否止于内层 handler 的 span 末判定成功，也 MUST NOT 忽略任何额外保护行。任一层几何、close 顺序或抑制链不可证明时 MUST 保持整方法引用，不得部分呈现。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试恢复两个及以上资源的 try-with-resources
- **THEN** 系统 MUST 满足以下全部约束：

资源头中的 `new`、`dup`、构造器及实参效果 MUST 由对应的已证 `new@1` 站点和资源 Store 的 SSA 值流共同归属给该资源初始化，按资源逐一验证。任一站点缺失、构造结果不是该 Store 所读值、站点指令不在完整头部范围，或范围中夹有其它效果时 MUST 保持引用；不得无条件略过这些指令。成功呈现的头部及其来源映射 MUST 保留每项资源的 allocation、dup、constructor、Store 和 close/suppression 锚点。


#### Scenario: Two resources present as one header

- **WHEN** 方法以两个资源打开、读取后返回，javac --release 8 编译（无 ifnull 资源头）
- **THEN** 恢复文本 SHALL 呈现 `try (<T> r1 = …; <T> r2 = …)` 一条语句；体内原先在 close 前求值、close 后纯读取并返回的值 SHALL 在该语句体内返回，重编译的 Java 8 源码 SHALL 不因局部作用域或返回位置而失败

#### Scenario: A missing construction site cannot be hidden in the header

- **WHEN** 两资源头的一个 `new@1` 站点无法验证，或其已证 allocation/dup/constructor 不再完整对应到该资源 Store
- **THEN** 方法 MUST 保持引用，MUST NOT 写出省略该生产者的资源头；既有单行布局的两、三资源正例仍可呈现

#### Scenario: Both protection layouts remain provable

- **WHEN** 外层主行自身覆盖内层 handler 的完整清理段，或该段由一条同类型、同目标、范围精确相等的伴随行保护
- **THEN** 两种布局 SHALL 在其余证明相同的前提下呈现同一多资源语句；原有单行布局的两、三资源正例 MUST 保持可呈现

#### Scenario: Suppression order and exception types are preserved

- **WHEN** 受控执行对照在内层读取抛出异常、外层 close 抛出异常、双资源正常关闭三种输入下运行原 class 与重编译恢复文本
- **THEN** 返回值、主异常类型与 suppressed 异常的顺序 SHALL 一致

#### Scenario: Unprovable geometry keeps the quote

- **WHEN** 某层的行范围与正常 close 起点不能对上，内层异常清理缺少完整外层保护，或伴随行的类型、目标、范围任一不符（也包括资源初始化效果不在单一语句内、close 链缺失一级及返回尾部带独立效果）
- **THEN** 该方法 SHALL 保持引用并保留既有拒绝码，MUST NOT 输出丢掉一级 close 的 TWR 文本

### Requirement: 具名行前的完成 store 交回普通 catch 呈现

系统 SHALL 在具名类型异常行（`catch_type_index` 非空）的保护范围起点位于语句边界、且紧邻前置指令是完成一条语句的 `Store` 时，将该行交由普通 `catch` 呈现而不做资源头检查；该 store 呈现为它自己的语句，受保护正文与 handler 体完整恢复。catch-all 行、行起点不在语句边界、或范围劈开/吞掉语句的形状 SHALL 保持既有资源检查与拒绝语义不变。

#### Scenario: 构造或调用 store 后接具名 catch

- **WHEN** 方法形如 `Acceptor a = new Acceptor(); try { a.foo(); } catch (NamedE e) { … }` 或 `r = open(); try { … } catch (NamedE e) { … }` 且以 Java 8 重编三方对照
- **THEN** 全部语句与唯一 `try/catch` 恢复，跨该 region 的局部以声明-初始化器呈现，正常与异常路径 `java -Xverify:all` 运行与原 class 一致

#### Scenario: catch-all 与非边界保持拒绝

- **WHEN** 行为 catch-all 且前置完成 store，或行起点落在构造表达式/旧值更新中间、吞掉初始化
- **THEN** 维持既有降级拒绝码与语义，不得改判为用户 catch

#### Scenario: 真 TWR 的具名包装行不受影响

- **WHEN** 输入是 `try (R r = …) { … } catch (NamedE e) { … }` 的 TWR 降低（具名行覆盖资源初始化）
- **THEN** 该行不被此判别放行，TWR 家族既有恢复与拒绝行为不变

#### Scenario: 停止与来源

- **WHEN** 证明、区域构造或输出被取消或耗尽预算
- **THEN** 原子停止；成功时 lead store、正文、handler 与跨 region 局部读写的全部 BCI SHALL 在 source map 中可查

### Requirement: Narrow integer array stores preserve instruction conversion

对于数组元素类型和整数操作数均有充分证据、其余结构已可呈现的 byte/char/short 数组写入，系统 SHALL 保留实际数组写入指令的窄化，不因源码表达式类型为 int 而拒绝这一已知转换。

#### Scenario: Arbitrary int values are stored in narrow integer arrays

- **WHEN** 合法 class 将负值、极值或边界外 int 值写入已证明的 byte[]、char[] 或 short[]
- **THEN** 恢复的完整正文 SHALL 原样重编译并产生与原 class 相同的数组元素值

#### Scenario: A narrow source local is presented as int

- **WHEN** 普通 javac 窄类型局部回读在恢复中呈现为 int，并被写入对应窄整数数组
- **THEN** 系统 SHALL 在写入位置保留窄化，无需假称恢复了原局部声明类型；现有合法常量写入也 SHALL 保持语义

#### Scenario: A producer fails before a null or out of bounds store

- **WHEN** 写入值的生产者可能抛错，且数组为null或下标越界
- **THEN** 正文 SHALL 保留实际操作数求值顺序、调用次数、异常身份和未完成写入时的原数组值，不能将数组检查移到生产者之前

#### Scenario: Integer storage does not infer boolean meaning

- **WHEN** bastore的数组类型或操作数类型不足以支持本项窄整数转换，或输入需要尚未支持的一般整数到boolean最低位转换
- **THEN** 系统 SHALL 明确保留拒绝与真实来源，不能将其猜成byte数组、非零判断或未经授权的普通赋值

### Requirement: Narrow array stores retain bounded and stable evidence

窄数组写入恢复 SHALL 遵守既有预算、取消和证据稳定性契约。

#### Scenario: Evidence requests share one write expression

- **WHEN** 同一窄数组写入请求默认与完整证据或重放呈现
- **THEN** 正文 SHALL 一致，完整来源同时标识实际写入指令以及数组、下标、值的实际来源，不伪造额外字节码位置

#### Scenario: Insufficient budget stops conversion work

- **WHEN** 转换、节点或来源构造时预算不足或收到取消
- **THEN** 系统 SHALL 沿既有停止通道终止，不提交未支付或丢失操作数来源的正常恢复正文

### Requirement: Narrow field stores preserve JVM instruction conversion

对于字段描述符、已呈现整数值与实际字段写入事实均已证明的 byte/char/short 存储，系统 SHALL 在该写入位置表达 JVM 截断并恢复字段变化，而不改变一般 Java 赋值/调用转换规则。

#### Scenario: Instance and static narrow field writes

- **WHEN** 合法 class 以 `putfield` 或 `putstatic` 将边界外或负的 int 写入 B/C/S 字段
- **THEN** 完整恢复源码 SHALL 可重编译，并与原 class 的字段值逐项相同

#### Scenario: Ordinary typed writes remain stable

- **WHEN** 普通 javac 用已证明的同型局部、合法零/一常量写入 B/C/S 字段
- **THEN** 系统 SHALL 保持每笔写入的原字段值，不凭局部 frame 的 int 外观引入多余或非法转换

#### Scenario: Producer precedes null receiver failure

- **WHEN** 实例字段值生产者可能抛错且 receiver 可能为 null
- **THEN** 恢复正文 SHALL 保留生产者调用次数、异常类别/身份及字段未被写入的状态；producer 抛错优先于该写入的 NPE，producer 正常后仍按原指令触发 NPE

#### Scenario: Boolean storage is not guessed from integer values

- **WHEN** Z 字段写入值没有现有 boolean 证明而要求 JVM 低位转换
- **THEN** 在本次 B/C/S 变更的验收范围内系统 SHALL 保持来源完整的原拒绝，不能改作非零判断、B/C/S 数值 cast 或无证据的合法 Java 赋值；后续独立 `recover-boolean-field-stores` 以最低位语义处理该边界

### Requirement: Field write recovery keeps bounded evidence

窄字段写入 SHALL 沿现有来源、重放与停止合同产生 AST 和拒绝证据。

#### Scenario: Successful store retains actual origins

- **WHEN** 默认与完整证据模式呈现同一 B/C/S 写入
- **THEN** 正文 SHALL 相同，字段写入、接收者和值生产者的实际 BCI SHALL 可追溯，且不得重复生产者

#### Scenario: Refused store retains producer origins

- **WHEN** 其他必要类型或表达式仍无法呈现
- **THEN** 拒绝来源 SHALL 含真实 put 指令及必要生产者，不以单个 put BCI 遮掉已观察的调用；预算或取消不足时 SHALL 沿既有停止通道结束

### Requirement: Integer returns preserve descriptor narrowing

对已有证据可完整呈现的整数值，系统 SHALL 保留 ireturn 按本方法 byte、char 或 short 返回类型执行的窄化。不能仅因源码局部或表达式类型为 int 就拒绝这一已知转换，也不能输出与返回签名不相容的正常 Java 正文。

#### Scenario: A narrow local is presented as int

- **WHEN** byte、char 或 short 参数经过局部存取，再由同种窄整数方法返回，且其它结构已经可恢复
- **THEN** 完整输出 SHALL 能原样重编译并保持原 class 的返回值，无需假称已恢复原局部声明类型

#### Scenario: Out of range integers are narrowed by the return instruction

- **WHEN** 合法 class 的 ireturn 向 B、C 或 S 返回任意 int 值，包括负数、边界外值及极值
- **THEN** 返回值 SHALL 与原 JVM 的截断和符号/零扩展结果一致，不能把超范围值直接作为未转换的源码返回值

#### Scenario: A field update is followed by a narrow return

- **WHEN** 已识别的前置或后置字段自增值经 ireturn 窄化返回
- **THEN** 输出 SHALL 保持一次字段更新、更新后字段值与实际返回的窄值，不在字段写入前提前窄化原 int 字段

#### Scenario: Existing structured returns keep the same conversion

- **WHEN** 可呈现的窄整数返回位于现有同步结构中，或由已证明的 switch 返回下推生成
- **THEN** 输出 SHALL 保留原返回窄化、同步效果及分支选择，不能因返回呈现路径不同而省略转换或改变表达式求值位置

#### Scenario: An unsupported operand remains a stated boundary

- **WHEN** 返回操作数本身不能可靠呈现，或其呈现为 boolean 等不满足本项整数转换前提的类型
- **THEN** 系统 SHALL 保留拒绝原因、实际生产者和返回来源，不能凭窄返回签名猜测值或扩大其它位置的转换规则

### Requirement: Narrow return adaptation preserves bounded evidence

窄返回恢复 SHALL 使用有界来源与既有停止契约，证据选择不能改变正文或另行决定转换。

#### Scenario: Complete sources identify the return and its operand

- **WHEN** 同一窄返回请求默认与完整证据
- **THEN** 正文 SHALL 相同，完整来源同时保留实际 ireturn 与值生产位置，特殊返回的重定位不能伪造新的字节码位置

#### Scenario: Insufficient work or output budget stops without fabricated recovery

- **WHEN** 返回转换、节点构造或来源物化期间预算不足或收到取消
- **THEN** 系统 SHALL 沿既有通道停止，不留下未支付的正常转换、丢失操作数引用或在 replay 时改变文本

### Requirement: 嵌套注解默认值忠实呈现

当成员的 `AnnotationDefault` 属性含 `@` 或含 `@` 的数组且每个 descriptor、成员名及递归子值均可写成 Java 8 注解值时，class-source SHALL 在该成员声明上输出完整 `default` 表达式。属性中值的顺序和原始事实 MUST 保留；任何子值无法忠实呈现时 MUST 不输出部分数组或凭空补默认值。

#### Scenario: Scalar nested annotation
- **WHEN** 注解成员的默认值是带显式成员对的嵌套注解
- **THEN** 完整生成类 SHALL 编译，反射取得的嵌套注解类型与每个元素值等于原 class；不会把整个 `default` 静默省略

#### Scenario: Array of nested annotations
- **WHEN** 注解成员的默认值是按顺序包含多个嵌套注解的数组
- **THEN** 生成的数组默认值 SHALL 按原顺序递归拼写，完整类反射的数组长度、元素类型和值等于原 class

#### Scenario: Unspellable descendant
- **WHEN** 嵌套注解的 descriptor、成员名或任一子值无法在当前 Java 子集忠实拼写
- **THEN** 本层 MUST 不输出失真的部分 `default`，原始 class 身份/字节及 reader 已解析的属性事实不得因呈现失败而改变，预算/取消沿既有有界读取契约；此项不要求 class-source JSON 新增属性值字段

#### Scenario: Adjacent supported defaults
- **WHEN** 同一注解类型还声明普通整数、字符串、class 或原已支持数组默认值
- **THEN** 这些已支持值的声明和正文 SHALL 不变，默认/完整来源请求的正文一致

### Requirement: Proven nested array initialization preserves the original execution

当多维数组的每一层分配、元素写入及最终消费均可由字节码事实完整证明时，系统 SHALL 将嵌套数组链呈现为可编译的 Java 8 数组表达式。恢复后的分配次数、数组形状、元素值、求值顺序、副作用和异常行为 MUST 与原 class 一致。

#### Scenario: Nested primitive arrays with observable elements

- **WHEN** 原 class 为 `int[][]` 顺序分配外层与两个内层数组，内层元素按 1、2、3 调用可观察的 `element`，再按 0、1 写入外层
- **THEN** 生成的完整类 SHALL 以 Java 8 编译；在 `java -Xverify:all` 下，数组形状和值、三次调用的 1→2→3 顺序及计数 MUST 与原 class 相同

#### Scenario: Nested reference arrays

- **WHEN** 原 class 顺序构造 `String[][]`，各层引用组件与写入类型可直接证明兼容
- **THEN** 生成的 Java 8 完整类 SHALL 可编译，数组层级及各元素值 MUST 与原 class 相同

#### Scenario: Ownership and evidence for every nested level

- **WHEN** 系统将内层初始化值作为外层数组元素提交
- **THEN** 每次分配、复制、索引、元素生产者和写入的真实 BCI SHALL 可追踪且只执行一次；任一层证据不足或预算/取消停止时 MUST 不发布部分嵌套表达式

### Requirement: Array initializer folding never reorders observable stores

系统 MUST 保留 JVM 的物理元素求值及存储顺序；不能只因最终数组值相同就按索引排序后写成字面量。

#### Scenario: Effectful stores arrive in reverse index order

- **WHEN** 原 class 先执行 `result[1] = mark(1)`，再执行 `result[0] = mark(2)`，原验证运行结果的 trace 是 `12`
- **THEN** 输出 SHALL 保留 `mark(1)` 先于 `mark(2)`，或完整拒绝；若输出可编译 Java，其 trace MUST 是 `12`，MUST NOT 将两项改写成会产生 `21` 的数组字面量

#### Scenario: Nested proof has an unclosed boundary

- **WHEN** 任一层出现不连续/重复/乱序索引、额外引用使用、跨块入口、不同异常处理集合或无法证明等价的引用组件赋值
- **THEN** 系统 MUST 保留普通写入或带完整来源的拒绝，不得把其余层发布为声称完整恢复的嵌套表达式

### Requirement: 嵌套类的类字面量值可证明并呈现

系统 SHALL 在 `ldc` 的 CONSTANT_Class 名为源码可拼的嵌套类型名（各段为合法标识符、尾段非纯数字、非本地类形）时准入该类字面量值，并按既有类字面量呈现通道与 nested-spelling 拼写规则输出。顶层类字面量的全部既有形态 SHALL 逐字不变；本地类、匿名类与不可拼名的字面量 SHALL 保持既有拒绝。

#### Scenario: 嵌套类字面量恢复

- **WHEN** `Nested.class.getSimpleName()` 与反射形 `Marked.class.getAnnotation(Tag.class)` 家族三方 Java 8 重编
- **THEN** 方法完整呈现（无引注），`javac --release 8` 通过，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 顶层与负例不变

- **WHEN** 输入为顶层类字面量五形（实参/receiver/拼接/链式/存局部）或本地类、匿名类字面量
- **THEN** 前者与本变更前逐字一致；后者保持既有拒绝

### Requirement: 受证 finally 内层 IOException catch 的重复清理恢复

系统 SHALL 仅在异常表、两份清理、接收者/调用目标、handler 完成路径和全部物理指令归属均已证明时，把重复的清理副本恢复为唯一 `finally { try { ... } catch (IOException ...) { ... } }`。系统 MUST 保持清理受检异常被吞掉、未检异常覆盖先前异常的行为；证明不足时 MUST 保留安全拒绝，不得发布一半结构。

#### Scenario: 固定四行目标正常完成

- **WHEN** Test4 同 BCI/opcode/四行异常表的 Java 8 方法正常执行 `write(1)` 与清理
- **THEN** 原始、固定 JADX 和 Jarde 完整源码 SHALL 重编并通过 JVM 验证运行，Jarde 源码只写一份 finally 内层 `try/catch`，正常行为一致且全部物理 BCI 可追溯

#### Scenario: 正文或清理异常

- **WHEN** 同源级嵌套结构的可注入 control 遇到正文 `IOException`、清理 `IOException` 或清理 `RuntimeException`
- **THEN** 原始 control 与固定 JADX 的重编源码 SHALL 保持相同事件顺序和终局异常：正文异常在清理成功或受检异常被吞掉后继续传播，清理未检异常覆盖先前异常；control MUST 明示其三行字节码不同，Jarde 可安全拒绝它，不得据此宣称固定四行目标的异常路径已动态触发

#### Scenario: 异常表或副本不等价

- **WHEN** 任一 named/catch-all 行的范围或目标改变、清理调用目标/接收者/次序/次数改变、catch 参数被读取、原 Throwable 被替换，或有额外 CFG 边/未归属 BCI
- **THEN** 系统 MUST 拒绝唯一 finally 投影，并保留原物理事实和拒绝位置

#### Scenario: 预算与取消

- **WHEN** 证明、Region 或 Build 在预算耗尽、取消或不可呈现的 catch/局部上停止
- **THEN** 系统 MUST 原子回退，不得输出半份外层 finally、半份内层 catch 或丢失物理来源

### Requirement: Proven nested conditional stack values recover as one expression

当一个有界的嵌套条件树的所有可达叶子各自产生一个值，且这些值恰好流向同一栈汇合值及一个已支持的消费者时，系统 SHALL 将整棵树恢复为 Java 嵌套条件表达式。恢复 SHALL 依据真实控制流、值来源、静态类型和消费位置；不能证明整棵树时 MUST 保留完整来源并走保守回退。

#### Scenario: Three leaves and a final return

- **WHEN** 外层条件的一个分支继续测试内层条件，三个叶子分别产生同型值，最终由同一个 return 消费
- **THEN** 系统 SHALL 输出可重编译的嵌套条件值；外层测试先于内层测试，且内层测试只在对应外层分支执行，三个叶子中恰有选中的一个求值一次

#### Scenario: Deeper tree and other supported consumers

- **WHEN** 多层嵌套条件区域在既有深度与预算内获得完整值流证明，最终汇合值由已支持的局部赋值、算术、调用实参或字段写入消费
- **THEN** 系统 SHALL 在消费位置保持原有求值顺序、目标类型与调用目标，不重复执行叶子生产者；不能证明类型或目标时 MUST 拒绝该恢复

#### Scenario: Effects, exceptions and origin

- **WHEN** 外层/内层测试及叶子分别记录效果或抛出可区分异常
- **THEN** 重编译输出的返回值、效果顺序、调用次数及异常类别和消息 SHALL 与原 class 一致；完整证据 SHALL 能定位测试、叶子、跳转与消费者的真实字节码来源

#### Scenario: Unproved tree remains conservative

- **WHEN** 条件树存在外部跳入、循环或异常处理器边、叶子之外的不可折叠语句、不能唯一映射的汇合输入、多个独立消费者，或预算/取消阻止完整证明
- **THEN** 系统 MUST NOT 发布部分恢复的嵌套条件值，也 MUST NOT 把任何未证明的多前驱汇合猜成 `?:`；若无另一条已证明的恢复路径，SHALL 保留相关测试、生产者、跳转与消费者的来源及既有拒绝/停止状态

### Requirement: 构造实参位的完整嵌套构造可呈现

系统 SHALL 在外层构造的实参位出现完整内嵌构造站点（同块 `new; dup; …; invokespecial`、ctor 与内嵌分配匹配、值单用途、区间连续）时，递归证明该内嵌站点并将其呈现为外层实参位的构造表达式。既有构造呈现与内嵌非完整站点（缺 ctor、双用途、跨块、超两层）SHALL 逐字不变或保持拒绝。

#### Scenario: 嵌套构造链恢复

- **WHEN** `readCause(new Exception("top", new Exception("inner")))` 三方 Java 8 重编运行
- **THEN** 内外构造完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有与负例不变

- **WHEN** 输入为单参构造作方法实参、throw 位构造，或内嵌双用途/缺 ctor/三层形状
- **THEN** 前两者与本变更前逐字一致；后者保持既有拒绝

### Requirement: 受证外层分支中的带效果双出口循环

当一个外层条件分支的一臂含有完整的带效果双出口无限循环，两个出口只在该臂内的同一后继汇合、执行一次直线尾段，再与另一臂汇合时，恢复器 SHALL 保留原 class 的执行路径、调用次数、局部值与每条物理指令的来源。若入口、出口、异常边、局部值或区域所有权不能完整证明，恢复器 MUST 保留明确的引用输出而不发布部分结构化循环。

#### Scenario: 外层空值分支与内层双出口循环

- **WHEN** 输入是冻结的 `NestedEffectful.pick(int[])`，外层空值臂返回 `-1`，非空臂的循环在越界时执行一次 `cost(7)`，在命中时直接退出，并只在循环后执行一次 `result + calls`
- **THEN** 原始、固定 JADX 和 Jarde 的完整 Java 8 类源码均可重编，`java -Xverify:all` 对空引用、空数组、命中、未命中依次输出 `-1:0`、`8:1`、`3:0`、`8:1`，Jarde 方法无 `@bytecode`，且循环、两个出口、内外汇合的物理来源均可查询

#### Scenario: 未证明的嵌套入口或汇合

- **WHEN** 同形输入加入额外循环入口、让两出口到不同后继、绕过循环后尾段、给内部汇合增加第三条入边或加入异常边
- **THEN** 恢复器 MUST 拒绝该循环的结构化投影并保留对应物理位置的来源，不得输出会改变执行次数的源码

#### Scenario: 预算或取消中止

- **WHEN** 证明或发布嵌套循环期间预算耗尽或请求被取消
- **THEN** 恢复器 MUST 原子停止，不得发布半个外层分支、半个循环或失去物理来源的尾段

### Requirement: 嵌套枚举的常量专属匿名体折叠

系统 SHALL 在枚举二进制名含 `$`（嵌套枚举，如 `Holder$Operation`）时，其常量专属匿名体折叠与顶层名枚举同语义：子类经结构事实（InnerClasses 关系/构造链）而非字符串切分匹配，常量体含覆盖方法恢复文本。顶层名行为、人为 `$` 命名的用户类与既有义务证明 SHALL 逐字不变；义务不满足的嵌套形状 SHALL 保持逐字段呈现。

#### Scenario: 嵌套常量体折叠

- **WHEN** `class Holder { enum Operation implements I { PLUS { … } } }` 以含全部兄弟类的 JAR 三方 Java 8 重编运行
- **THEN** 常量体完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 顶层与负例不变

- **WHEN** 输入为顶层名枚举（`Op`/`OpIface`）、人为 `$` 命名顶层类、或义务不满足的嵌套形状
- **THEN** 输出与本变更前逐字一致

### Requirement: 嵌套 catch 与追加清理的 finally 恢复

系统 SHALL 对 Java 8 方法中已证明的嵌套具名 catch 和外层异常清理，以及具名 catch 与共用异常清理，恢复执行一次追加效果的 `try`/`catch`/`finally`。系统 MUST 保持正常、具名 catch 和外抛路径上被调用成员、参数、效果次数与异常完成顺序。

#### Scenario: 内层 catch 后执行普通语句再清理
- **WHEN** 内层 catch 的正常路径与 try 正常路径汇合、执行受外层异常范围保护的普通语句，然后两者执行同一追加清理；外层异常 handler 执行等价清理后重抛原异常
- **THEN** 系统输出内层 `try`/`catch`、汇合后的普通语句与外层唯一 `finally`，其 Java 8 完整类在正常、具名 catch 和外抛路径与原 class 的副作用顺序一致

#### Scenario: 内层 catch 后直接清理
- **WHEN** 内层 catch 两条正常路径直接汇入同一清理，异常 handler 执行等价清理并重抛原异常
- **THEN** 系统输出一次外层 `finally`，并保持具名 catch 与异常路径的清理次数和顺序

#### Scenario: try 和 catch 各有清理副本
- **WHEN** try 正常完成、具名 catch 正常完成各执行一份相同追加清理并汇入同一后续块，共用异常 handler 执行第三份后重抛原异常
- **THEN** 系统输出一个 `try`/`catch`/`finally` 和独立后续块，三条路径的清理各执行一次

### Requirement: 不等价副本与未闭合区域的原子拒绝

系统 MUST 在任一副本的接收者、字段、调用目标、常量参数、结果消费、异常表覆盖、正常出口或重抛值无法证明一致时，拒绝归并 `finally`，不得丢失物理行为或发布部分结构化正文。

#### Scenario: 改变任一追加副本
- **WHEN** 任一正常或异常清理副本写入不同目标、传入不同字符串，或者其调用结果另有可观察用途
- **THEN** 系统保留带物理位置的拒绝诊断，不输出声称三条路径共享的一份 `finally`

#### Scenario: 清理重新进入保护范围
- **WHEN** 异常范围扩到正常清理或 handler 清理，或者有额外入口/出口使清理次数不再为每条完成路径一次
- **THEN** 系统 MUST 拒绝归并，不把可能重复执行的清理改写为一个 `finally`

#### Scenario: 预算或取消中止
- **WHEN** 证明、区域恢复或源码构建耗尽预算，或者任务取消
- **THEN** 系统 MUST 停止且不发布半个 `finally`、不完整来源图或重复拥有的物理块

### Requirement: 来源完整性

系统 SHALL 对恢复的语句保留每个被消费的物理指令和异常行的可追溯来源，并确保每个物理控制流块只有一个结构所有者。

#### Scenario: 多份物理清理折叠为一份源码
- **WHEN** 两份或三份受证追加清理折叠为一个 `finally` 正文
- **THEN** 源码来源包含全部副本、正常跳转、handler 存储和重抛的物理位置，且后续块没有被提前吞入 `finally`

### Requirement: 嵌套泛型类的类型参数头可投影

系统 SHALL 在嵌套类的 InnerClasses 行满足源名/kind/名字判据（与折叠片同一判据源）时，按其 Signature 呈现类型参数头（如 `Box<U>`），并向该类成员投影注入自身类型变量域。顶层泛型头、既有泛型切片与折叠防线 SHALL 零回退；行不可拼或名字不一致的形状 SHALL 保持既有阻断链。

#### Scenario: 嵌套泛型头呈现

- **WHEN** `static class Box<U> { U value; }` 家族三方 Java 8 重编
- **THEN** 分离与折叠两口径呈现 `Box<U>` 头与 `U value` 字段，运行与原 class 一致

#### Scenario: 既有与负例不变

- **WHEN** 输入为顶层泛型类、行不可拼嵌套类或既有泛型投影场景
- **THEN** 输出与本变更前逐字一致

### Requirement: Evidence-gated nested int array compound update

系统 SHALL 在嵌套 int 数组元素的原始行数组来源、左值复制身份、旧值读取、int 加法、写入及依赖顺序完整闭合时恢复元素 compound 更新。输出 MUST 保留每个下标/行/RHS的求值次数与顺序、异常次序和原始行对象身份，并保留相关物理指令来源；来源或消费关系不足时 MUST 沿既有拒绝契约保留原始范围，不呈现猜测更新。停止或取消 MUST 不发表局部结构或消费未闭合依赖。

#### Scenario: Captured two-dimensional int array element

- **WHEN** 已证明捕获的二维int数组在lambda helper内按准确复制后的同一行/下标读取旧值并加上Integer解箱值后写回
- **THEN** 完整helper与完整类恢复为可编译Java，原P02两真实编译器输入的输出均为 `6\n`，已有capture/SAM与其它成员保持

#### Scenario: Rank descent and scalar control

- **WHEN** 支持域内一维、二维和三维int数组元素使用同一左值身份进行加法更新
- **THEN** 输出保持各自真实数组rank、下标及最终值，一维现有更新不退化

#### Scenario: Lvalue effects and failure precede RHS

- **WHEN** 行下标、元素下标和RHS均有可观察调用，或外层/行数组为null、下标越界
- **THEN** 成功时每个调用一次且按左至右顺序；外层读取失败先于元素下标/RHS，元素读取失败先于RHS，输出异常类别、调用轨迹和原程序一致

#### Scenario: RHS replaces the outer row

- **WHEN** 旧元素读取后RHS把外层数组的对应行换成新行
- **THEN** 更新仍写入原先保存的行对象，新行值保持RHS所写内容，不重新读取外层行来选择写入目标

#### Scenario: Different lvalues or unproved source

- **WHEN** 读取与写入使用不同row/index、副本有额外消费者或原始行类型不能证明为int数组
- **THEN** 不把它们误fold成同一compound；只呈现独立证明的普通赋值或保留完整拒绝与物理来源

#### Scenario: Atomic stop and physical origins

- **WHEN** 在嵌套compound分析/构造时预算耗尽、取消或依赖闭包失败
- **THEN** 返回既有停止或拒绝状态，不发表局部结构；成功输出的复制/读取/加法/写入与行/index/RHS来源可追溯到该实际物理方法

### Requirement: 嵌套锁 finally 体与行外可抛获取的呈现

当锁卫的 finally 体是语句序列（其每一 unlock 的接收者与某一行前 lock 调用 SSA 同一、释放序为获取逆序），或行前获取调用可抛但位于全部异常行范围之外时，系统 SHALL 按源码形态呈现（含如实 throws 子句），方法行为完整。

#### Scenario: 嵌套双锁主锚
- **WHEN** 输入为固定 `ML`（`a.lock(); b.lock(); try { … } finally { b.unlock(); a.unlock(); }`，`javac --release 8`）的 class 并恢复
- **THEN** 方法 SHALL 完整呈现且整类剥离编译后 `-Xverify:all` 输出与原一致（`2`）

#### Scenario: 可中断获取
- **WHEN** 行前调用是 `lockInterruptibly()` 且位于全部异常行范围之外
- **THEN** 方法 SHALL 按源码形态呈现（throws 子句如实）

#### Scenario: 既有证书与负序形零回退
- **WHEN** 输入为 LK/IO 锚，或释放序非获取逆序/unlock 无对应 lock/行内可抛调用形
- **THEN** 渲染/拒绝 SHALL 逐字不变

### Requirement: 体内配对的第二对 monitor 按嵌套 synchronized 呈现

系统 SHALL 在外层 monitor 体内存在恰好一对配对的内层 monitorenter/monitorexit（对象值 SSA 同一、均在体内路径）时，将内层对按嵌套 `synchronized` 块呈现，外层配对证明不变。单层 monitor、monitor 与 try 复合等既有形态 SHALL 逐字不变；不配对、跨出外层或三层以上 SHALL 保持既有拒绝。

#### Scenario: 嵌套双锁恢复

- **WHEN** `synchronized (A.class) { int s = 0; synchronized (log) { for (…) … } return s; }` 三方 Java 8 重编运行
- **THEN** 嵌套块完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 单层与负例不变

- **WHEN** 输入为单层 synchronized 或内层不配对/跨出
- **THEN** 输出与本变更前逐字一致

### Requirement: 已证 switch case 内的子 switch 续接不得丢失

当一个 switch case 内的子 switch 返回唯一、仍受该 case 支配且无外部入口的后继时，系统 SHALL 在该 case 的 Region 内继续走访到后继及其可证明的终点；MUST 保持每个 canonical block 唯一归属，并且只有完整 String-switch lowering 证书才能把两级分派呈现为字符串标签。

#### Scenario: 外层 default 内的 String switch

- **WHEN** 外层 default 在 BCI 62 包含内层 hash switch BCI 71，两个标签写 slot 4 后与 hash default 在 BCI 123 汇合，BCI 125 的最终 switch 到 BCI 152/154/156 返回
- **THEN** Jarde SHALL 在同一 outer arm 内拥有这些 block，完整源码 SHALL 含嵌套 String switch、无 `@bytecode` 并通过 Java 8 重编；原/JADX/Jarde `-Xverify:all` 的 a/b/c/d/null 五行 MUST 一致

#### Scenario: 普通碰撞与独立 hash 消费

- **WHEN** hash 仅供受证分派使用，或 hash 值另有独立消费者
- **THEN** 前者的普通碰撞/分组样本 SHALL 保持三方八行一致；后者 MUST 保留该消费者及物理分派，不得误折叠，原/Jarde 六行结果 SHALL 一致

#### Scenario: 续接边界不能证明

- **WHEN** 子 switch 后继有 case 外入口、穿过其它 case、回到循环、经过异常/子程序边或有多个不可比较续接
- **THEN** 系统 MUST 保留现有引用/解释或安全的原结构，不能丢失后继、越过父 arm 边界或双重认领 block

#### Scenario: 预算或取消中断

- **WHEN** case 后继/字符串分派证书的有界走访被预算或取消中断
- **THEN** 系统 MUST 返回不完整/中止结果，不得发表只包含第一级 switch 的完整源码

### Requirement: 嵌套类型引用按源码语法拼写

系统 SHALL 在源码语法位的类型引用（声明/参数/局部/调用限定/new/instanceof/cast）中，将常量池嵌套名 `Outer$Inner` 呈现为自嵌套简单名（`Outer` = 当前类时 `Inner`）或点分限定（`Outer.Inner`）；尾段为数字的合成名（`X$1`）与匿名/局部类命名约定 SHALL 逐字不变；方法注与描述符注释位 SHALL 不变。

#### Scenario: 嵌套枚举引用可重编

- **WHEN** 外围类参数类型 `V1$Op` 与常量限定 `V1$Op.MUL` 形态（单类与 jar 输入）三方 Java 8 重编
- **THEN** 呈现 `Op`/`Op.MUL`，`javac --release 8` 通过，运行与原 class 一致

#### Scenario: 既有拼写不变

- **WHEN** 输入为包级类简单名、平台限定名、`X$1` 合成名或 enum 折叠家族文本
- **THEN** 输出与本变更前逐字一致

### Requirement: Proven no-body method-local Signature preserves its source declaration

对没有 `Code` 的顶层类或接口抽象方法，当方法自有类型参数、参数、返回与异常位置可以从该方法的 `Signature` 完整拼写，所有位置与物理 descriptor 和 `Exceptions` 的擦除一致，且类型层次与本类型调用不会改变源级绑定时，完整类源码 SHALL 写出该泛型方法声明。方法的类型参数、泛型参数/返回/异常反射信息、强类型调用方及覆写关系 MUST 与原 class 一致。

#### Scenario: Exception variable belongs to the method

- **WHEN** 方法声明 `<X extends Exception> void raise() throws X`，物理异常为 `Exception`，调用方以 `<RuntimeException>` 显式实参调用并有一个泛型覆写实现
- **THEN** 完整类源码 SHALL 同时保留 `<X>` 和 `throws X`；类、覆写实现及调用方 SHALL 通过 Java 8 重编，异常泛型反射与原 class 一致

#### Scenario: Type variable appears in parameter and return

- **WHEN** 无正文方法的自有类型参数同时出现在可拼写参数和返回位置，且擦除与物理 descriptor 一致
- **THEN** 输出 SHALL 在同一个方法声明中保留类型参数及对应参数/返回；强类型调用方与方法反射 SHALL 和原 class 一致

#### Scenario: Root interface method

- **WHEN** 顶层接口不继承其它接口，抽象方法的自有类型参数与参数、返回或异常位置均有完整签名和擦除证明
- **THEN** 接口源码 SHALL 保留同一泛型方法声明；实现类和调用方 SHALL 可重编，方法反射 SHALL 与原 class 一致

#### Scenario: Debug tables are absent

- **WHEN** 相同源码分别以 `-g` 和 `-g:none` 编译
- **THEN** 两份完整类源码 SHALL 恢复相同泛型声明；重编、反射和运行 SHALL 相同

### Requirement: Unproved no-body Signature remains a physical method

如果方法签名语法或变量作用域不闭合、任一擦除或异常上界不符、类层次/本类调用绑定未证明、注解位置不能保留，系统 MUST 保持物理方法声明和可查的局部拒绝。缺少泛型 `throws` 后缀时物理 `Exceptions` SHALL 继续呈现。预算耗尽或取消 MUST 停止候选发布，成功请求的 essential/all Java 正文 SHALL 相同。

#### Scenario: Verifier-valid scope or erasure contradiction

- **WHEN** 不改变方法 descriptor 和物理异常、仍通过 JVM 验证的 classfile 带有未绑定变量或不一致的泛型异常上界
- **THEN** 输出 SHALL 保留物理方法声明并报告局部拒绝，不得发布不可重编的半个泛型方法头

#### Scenario: Inherited contract is unknown

- **WHEN** 类继承一个尚未证明的父类/接口方法契约，而重写泛型方法头可能改变源级覆写关系
- **THEN** 方法泛型投影 SHALL 被局部拒绝，保持物理声明和原属性来源

#### Scenario: Generic Signature has no throws suffix

- **WHEN** 方法 Signature 描述类型参数但没有泛型异常后缀，物理 `Exceptions` 列有异常
- **THEN** 泛型方法头若能独立证明 SHALL 保留物理异常声明，不得误清空

### Requirement: null 局部 lead 的直体 finally 恢复

系统 SHALL 在单行 catch-all 异常表、lead 恰为 `[aconst_null, astore s]` 且在语句边界完整结束、直体正文内同槽赋值、两份无条件同目标调用清理副本的实参均读 lead 槽 s 的合并值流、保存返回为区间内构造、原 Throwable 身份均被证明时，输出唯一 `try/finally`：lead 呈现为局部声明与 `= null` 初始化，清理折叠为一份调用，返回值在正文末呈现为原构造表达式。证明不完整时 MUST 保守拒绝，不得发布部分结构。

#### Scenario: 正常与异常路径行为

- **WHEN** 固定形态类以原 class、固定 JADX Java-input、Jarde 三方 `javac --release 8` 重编并运行
- **THEN** 正常路径清理恰执行一次并返回构造值；正文抛错路径清理恰执行一次且原值重抛；正文赋值为 null 时清理调用仍执行一次且不因 null 抛错；清理自身抛错时新异常覆盖原异常；`java -Xverify:all` 全通过且逐路径一致

#### Scenario: 证明失败的安全拒绝

- **WHEN** lead 非 null 常量初始化或多于两指令、两副本调用目标或实参槽不一致、实参不读 lead 槽、保存返回身份断裂，或副本文法增删
- **THEN** 系统 MUST 拒绝唯一 finally 投影，保留可定位的物理与 SSA 证据；字段赋值 lead 与条件清理家族（Tf1/Tf4）的既有行为不变

#### Scenario: 停止与来源

- **WHEN** 证明、区域构造或输出被取消或耗尽预算
- **THEN** 原子停止，无半成品；成功时 lead、正文、两份副本与保存/重抛的全部目标 BCI SHALL 在 source map 中可查

### Requirement: A provable null resource is presented as a typed Java 8 header

当 Java 8 字节码以常量 `null` 初始化资源局部，且现有类事实足以唯一确定一个可在本类源码中声明的 `AutoCloseable` 资源类型时，恢复 SHALL 在完整证明正常关闭、异常关闭、抑制与重抛协议后把它写成 `try (T resource = null)`。正文、后续语句、调用次数和异常身份 MUST 与原 class 一致；合成清理 MUST NOT 写成用户 `catch`。

#### Scenario: Current-class null resource

- **WHEN** 当前类显式实现 `AutoCloseable`，资源是 `aconst_null` 初始化，正常与异常路径只在非 null 时调用当前类的 `close()V`，且其余资源协议可证明
- **THEN** 整类恢复源码 SHALL 可编译；该方法 SHALL 含当前类类型的 `try (… = null)`，正文执行一次、`close()` 不执行，运行结果与原 class 逐项相同，且不含合成 `Throwable` 的用户 `catch` 或未认领字节码引用

#### Scenario: The null resource's body throws

- **WHEN** 同一可证明的 null 资源头的正文抛出一个调用者持有的异常对象
- **THEN** 整类恢复源码 SHALL 抛出同一对象且不附加 suppressed 异常，`close()` 仍不执行；合成重抛不得写成额外的用户 `throw` 或 `catch`

#### Scenario: Adjacent non-null resources retain their semantics

- **WHEN** 相同恢复环境还含 nullable factory 结果、初始化抛异常及三个资源按 3→2→1 关闭并抑制异常的已证明 TWR
- **THEN** 这些方法 SHALL 保留可编译的 TWR 与原 class 相同的正文和初始化调用次数、关闭顺序、primary/suppressed 对象身份

### Requirement: A null header requires proof, not a guessed catch or type

常量 `null` 与局部存储本身不足以证明资源声明。候选区域的关闭协议或可声明类型不能证明时，系统 MUST 保留实际 BCI 的保守引用，不得猜测资源类型或把疑似 TWR 合成清理写成用户 `catch`。明确只是普通赋值后的用户 `try/catch` 时仍 SHALL 按异常表呈现其真实 `catch`。

#### Scenario: Ordinary catch after a null assignment

- **WHEN** `T x = null` 后的保护范围是现有命名 catch 规则已能呈现的普通用户 `catch`，不具备资源正常关闭与异常抑制协议
- **THEN** 系统 SHALL 保留该用户 `catch`，MUST NOT 发明 `try (… = null)`

#### Scenario: Resource shape has no provable declaration type

- **WHEN** 资源协议指向常量 null 头，但 close 属主或类声明不足以证明本次可声明的资源类型
- **THEN** 该区域 SHALL 保守引用并带真实来源，MUST NOT 写 `Object.close()`、虚构类型或用户 `catch (Throwable)`

#### Scenario: A near-resource has a broken cleanup protocol

- **WHEN** 候选 null 资源具有关闭链但异常抑制、重抛或范围中的任一必要证据不成立
- **THEN** 系统 SHALL 保留指名 BCI 的拒绝，MUST NOT 输出看似成功的 TWR 或把其合成处理器写成用户 `catch`

#### Scenario: Evidence and bounded requests

- **WHEN** 对相同合法 null 资源分别请求默认及完整来源，并施加预算或取消
- **THEN** 两种证据请求的正文 SHALL 一致；头、正常 close、异常 close 与抑制的真实 BCI SHALL 可追溯，预算或取消 MUST 按现有停止合同终止

### Requirement: 可空资源 finally 保持非空关闭与保存返回值

系统 SHALL 仅在受保护的资源赋值、正常与异常两份非空清理、保存的字符串返回值、原 Throwable 重抛及全部异常覆盖可完整证明时，将固定双行布局恢复为可重编的 `try/finally`。输出 MUST 保持同一资源值的词法绑定、Scanner 求值顺序、非空关闭次数、异常身份和每个物理字节码的来源；证据不足时 MUST 安全拒绝。

#### Scenario: 资源存在

- **WHEN** 固定 Test9 同布局方法找到资源并正常读取文本
- **THEN** 恢复源码 SHALL 返回同一文本并关闭该输入流恰好一次；固定原 class、原 Java 8 源码与恢复源码的行为 SHALL 一致

#### Scenario: 资源缺失或正文抛错

- **WHEN** 资源查找返回 `null`，或取得非空资源后正文构造/读取抛错
- **THEN** 恢复源码 MUST 保持原异常；资源为 null 时不调用 `close()`，资源非空时调用一次，且不得把初始化用的 null 与后续赋值拆成两个不相关的源码变量

#### Scenario: 清理抛错

- **WHEN** 正常返回或异常传播期间的 `close()` 抛出异常
- **THEN** 恢复源码 MUST 让清理异常覆盖原返回值或先前异常，不得吞掉、重复执行或借 handler 自保护行重新进入清理

#### Scenario: 反例、来源和停止

- **WHEN** 清理副本的目标/接收者或 null 判断对象不同、保存返回值或重抛 Throwable 被改写、异常范围/入口变化、物理来源缺失，或预算耗尽/请求取消
- **THEN** 系统 MUST 不发布部分 `try/finally`，保留未证字节码和异常行来源；停止 MUST 不交付半成品源码与来源映射

### Requirement: Direct numeric comparison conditions preserve unordered values

对于 long/float/double 的 JVM 比较结果只由同块紧邻零条件分支消费、且操作数和外围结构可呈现的形状，恢复文本 SHALL 表达与该比较及分支组合一致的 Java 条件。浮点无序结果、正负零及分支方向 MUST 保留；每个操作数 SHALL 按原顺序求值一次。缺少该组合证据时，结果 MUST 保留有来源的缺口，MUST NOT 静默丢掉比较或其调用生产者。

#### Scenario: Long conditions do not use overflowing subtraction

- **WHEN** 自写方法分别通过比较结果的六种零测试判断两个 long，输入包含最小值和最大值
- **THEN** 恢复文本 SHALL 重编译并与原 class 的分支结果一致，MUST NOT 用相减是否小于零替代关系

#### Scenario: NaN true polarity remains a negated relation

- **WHEN** 浮点比较和分支组合在任一操作数为 NaN 时选择真路径，例如 `!(a < b)`
- **THEN** 文本 SHALL 保留无序情况下的真结果，MUST NOT 简化成 NaN 时为假的相反关系 `a >= b`

#### Scenario: Ordered floating comparisons and both branch directions agree

- **WHEN** float/double 条件覆盖六种关系、taken/fall-through 方向、正负零、无穷、有限值与两侧 NaN
- **THEN** 重编译文本的条件结果 SHALL 与原 class 一致，正负零的相等关系 MUST NOT 被排序辅助函数改变

#### Scenario: Calls retain their order count and exceptions

- **WHEN** 可恢复 if 的左右比较操作数分别由有计数或抛异常的调用生成
- **THEN** 恢复正文 SHALL 保持左右顺序、每侧一次求值以及原有异常结果，不得为判定 NaN 重复调用

#### Scenario: Unsupported consumers and operands keep evidence

- **WHEN** 比较结果有多个消费者、存入局部、跨块传递或被其它计算消费，或者操作数在最终消费点无法恢复
- **THEN** 结果 SHALL 明示相应缺口，保留比较、分支及未写成语句的调用生产者来源，MUST NOT 发布未经证明的完整条件

#### Scenario: Accepted conditions retain their sources and budgets

- **WHEN** 恢复成功并请求来源证据，或通过低预算/取消路径终止请求
- **THEN** 成功文本 SHALL 保留两个操作数、比较指令和分支的来源；终止 SHALL 沿用任务状态传播，MUST NOT 另读外部方法体或静默扩大预算

### Requirement: Ordered instance field reads compose with concatenation arguments

系统 SHALL 恢复同块已证明拼接中直接供下一片段转换消费的实例字段读值，只要该字段成员可精确呈现、receiver 是链内原位的实际局部读取、读值仅被该片段消费一次且完整拼接至其唯一消费者的求值顺序与异常保护范围一致。系统 MUST 保持读取、receiver 求值、片段转换、可能抛出的异常与 volatile 访问次数及顺序；MUST NOT 把字段视为常量或纯值进行移动、复制或删除。该拼接作为构造实参时，系统 SHALL 组合真正的字符串结果，保持物理构造器 overload、异常类型与消息，而非把中间 Builder 当作实参。

#### Scenario: A dynamic Error message remains observable

- **WHEN** 完整 retry-v2 类以 `new AssertionError("uncaught-error:" + c)` 在第二次调用逃逸，且已有拼接与构造形状符合上述条件
- **THEN** 未改写的恢复整类 SHALL 能编译，调用、catch、break、事件顺序、Error 类型及消息 MUST 与原 class 相同；debug/none × Java8/23 四组 SHALL 全部通过，不能用简化消息的 retry-v3 代替

#### Scenario: An instance read keeps its original position and conversion

- **WHEN** 合法链直接拼接实际局部 receiver 的普通或 volatile 实例字段，含原 receiver 为 null、Object 片段转换会改变后续字段值的输入
- **THEN** 恢复 SHALL 保持一次字段读取与 receiver 求值、原转换时机及异常顺序；null 输入的异常 MUST 留在原保护范围，不能为读取增加 pure/nonvolatile 假设

#### Scenario: Evidence cannot preserve one field operand

- **WHEN** 字段成员呈现未证明、读值有额外消费者、不是原位直接片段、链跨块、字段/拼接/消费者跨异常范围、或夹有无归属写入及 void 调用
- **THEN** 系统 MUST 保留原拒绝与物理来源，不能发布部分拼接所有权或吞掉被拒表达式的可观察生产者；本许可 MUST NOT 扩展到未证明的 static 类初始化/常量折叠或任意 receiver 计算

#### Scenario: New operand verification stops

- **WHEN** 新增字段值流、消费者、区间或异常行核验在预算耗尽或取消时停止
- **THEN** 系统 MUST 返回真实停止原因与 BCI，MUST NOT 把停止转为不匹配、普通拒绝或成功，MUST NOT 发布部分 owner、正文或来源结果

### Requirement: Complete Java 8 class source preserves proved ordinary parameterized method types

对同一物理方法声明的普通参数化 `Signature`，若其语法完整、每个参数与返回的擦除和真实 descriptor 一致，且类源码能完整表达这些类型并保持正文及调用绑定，完整类源码 SHALL 在对应方法声明中写出参数化类型。投影 MUST 保留物理成员身份、descriptor、异常及注解事实、原独立方法恢复结果；重编后的泛型反射类型 SHALL 与原 class 一致。

#### Scenario: Concrete type argument and raw control

- **WHEN** 一个 Java 8 类分别声明 `Iterable<String> strings(Iterable<String>)` 和没有 `Signature` 的 raw `List raw(List)`，两者正文直接返回参数
- **THEN** 完整类源码 SHALL 仅对前者保留 `String` 类型实参；两者重编后的泛型参数/返回反射类型、调用结果及真实 JVM descriptor SHALL 各自与原 class 一致

#### Scenario: Wildcard, nested arguments and parameterized array

- **WHEN** 同一类有可完整拼写并已证明绑定的 `List<? extends Number>`、`Map<String,List<Integer>>` 与 `List<String>[]` 参数和返回位置
- **THEN** 完整类源码 SHALL 保留通配方向、嵌套层级与数组维度；原类和恢复类经 Java 8 重编、`-Xverify:all` 执行及泛型反射对照 SHALL 一致

#### Scenario: Bodyless declaration

- **WHEN** abstract、interface 或 native 方法没有 `Code`，但其普通参数化 `Signature` 与物理 descriptor 一致且其 Java 8 声明可完整表达
- **THEN** 完整类源码 SHALL 在该无正文成员的方法头保留参数化类型，并维持原有 abstract/interface/native 成员形态与反射签名

#### Scenario: Independent method output and enhanced for remain separate

- **WHEN** 同一方法另外请求独立方法恢复，或其正文含已经恢复的 raw 元素增强 `for`
- **THEN** 类级泛型声明投影 MUST NOT 改变独立方法的物理 descriptor/报告，也 MUST NOT 在没有单独元素和异常边界证明时删除正文原有 cast、合成 unchecked 参数化转换或改写增强 `for` 元素类型

### Requirement: Ordinary parameterized projection refuses unsupported or unsound source declarations

参数化声明投影 SHALL 原子核对来源、Java 8 类型拼写、上下文类型变量、参数槽和注解/varargs/异常位置、已恢复正文的源级类型关系及受影响调用的目标绑定。任何这些前提不能证明时 MUST 保留按真实 descriptor 拼写的声明及可查拒绝原因；MUST NOT 发布部分泛型头或改变物理调用目标。单类请求未提供 Java 8 平台和外部 classpath 的完整类型存在性证明时，语法合法的嵌套引用是否可在另一环境重编不属于本条的保证；该已知边界必须在验收中陈述。

#### Scenario: Verifier-accepted Signature disagrees with descriptor

- **WHEN** 一份 JVM 可验证的 class 在方法 `Signature` 中把真实 `List` 参数/返回写成另一个原始类型，而物理 descriptor 仍是 `List`
- **THEN** 完整类源码 MUST 拒绝该泛型投影、维持 `List` descriptor 声明并报告冲突位置，不得照搬元数据中的不匹配类型

#### Scenario: Unpresented class variable or ambiguous source name

- **WHEN** 参数化 `Signature` 引用类头未呈现的类型变量、不能唯一拼成 Java 源的内部类名，或含当前声明不能完整定位的 type-use 注解
- **THEN** 系统 MUST 拒绝整项投影，不得写出游离类型变量、误指另一类或遗失注解

#### Scenario: Changed source overload binding

- **WHEN** 参数化参数或返回会改变已恢复正文或同类调用位置的源码重载选择，而系统无法证明该位置仍绑定原 JVM 方法引用
- **THEN** 系统 MUST 保留 descriptor 声明与原调用来源；单凭 `Signature` 擦除相同或简单返回值相同不足以准入

#### Scenario: Budget or cancellation before publication

- **WHEN** 属性读取、语法/擦除证明、声明构造、来源记录或输出计费期间预算耗尽或任务被取消
- **THEN** 请求 SHALL 按现有停止契约结束，MUST NOT 发布半个参数化头或丢失物理方法；成功时 essential 与 all 的 Java 正文 SHALL 相同

### Requirement: Exact List parameters retain their types in certified ordinary try bodies

系统 SHALL 在普通单range named catch 的前缀与foreach结构、整个void方法及全部参数用途均已证明时，恢复方法Signature中的精确 `List<E>` 参数，并生成在这些类型下可编译的完整Java正文。支持范围 SHALL 包含已认证foreach内的分支、null写入、`remove(Object)`前缀与嵌套foreach，统一适用于已有有限List赋值证明支持的精确引用元素类型，至少验证 `String` 和 `Integer`。MUST NOT 按fixture、成员名称、变量名称或debug元数据判断准入，也不得把已读取参数称为未读参数。

#### Scenario: String and Integer branches inside an ordinary catch

- **WHEN** 方法分别以精确 `List<String>` 或 `List<Integer>` 参数执行已认证普通try前缀+foreach，循环含已证明分支、元素写入与null写入
- **THEN** 两种方法均SHALL恢复参数泛型并保持完整正文；成功、空输入、null元素和两个分支的值、集合、异常及副作用与原class相同，缺少debug信息时准入结果不变

#### Scenario: Object removal and nested foreach keep their types

- **WHEN** 同一已认证范围在foreach前调用 `remove(Object)`，或foreach正文包含已支持嵌套foreach和条件，且所有List参数用途闭合
- **THEN** 系统SHALL恢复每个已证明精确参数，保留实际调用重载、嵌套结构和求值顺序；不得为通过验收删除前缀、内层循环或完整类的其他方法

### Requirement: Try generic projection preserves complete physical and source use closure

普通try泛型准入 SHALL 同时绑定真实异常表行的ordinal、catch type、handler和protected范围，以及同次恢复的body、handler与continuation唯一归属。MUST 核验整个物理方法的Code、操作数、SSA、effects和操作库存的一一对应，包含handler-owned指令；每个参数读写与每个受保护effect都须有闭合解释。仅有非空或Structured正文、相同handler地址、相同数量、文本try或Signature与descriptor擦除一致，MUST NOT 代替这些证明。

#### Scenario: A handler reads or overwrites a List parameter

- **WHEN** catch内存在List参数读取、写入或别名赋值
- **THEN** 这些用途SHALL进入整个方法的同次证明；已支持直接用途可以按同一契约验收，未知用途或任何参数重赋值必须保留raw声明与明确拒绝，不能只扫描protected body而漏掉catch

#### Scenario: Physical range or ownership evidence is changed

- **WHEN** 异常行缺失、重复、range不同、catch-all，或body/handler/continuation有缺失、重复、跨范围或竞争owner，或Code/SSA/effect库存不完整
- **THEN** 普通try泛型投影MUST拒绝，保留已有可靠正文和物理身份；不得借用同handler地址或canonical start匹配错误的行，也不得新认领未证明区域

#### Scenario: Unsupported exception topology stays outside this admission

- **WHEN** 泛型候选具有本项未证明的多range、多catch、nested try、finally、TWR或monitor拓扑
- **THEN** 本项SHALL继续拒绝该投影，不因其文本包含foreach或已有其他结构规则成功就扩大此普通try准入范围

### Requirement: List projection retains alias cast and overload semantics

泛型List声明与调用投影 SHALL 继续以实际物理receiver、参数读取及源级消费者闭合为前提。只在精确 `add(E)` 的实际赋值类型得到证明后，SHALL移除其合成Object呈现包装。系统 MUST 保留真实 `Iterator.next()` 后的checkcast、raw alias/heap pollution的异常时序，以及 `remove(Object)` 与 `remove(int)` 的重载区别；未知调用、wildcard写入、raw别名逃逸和不闭合实参必须拒绝相关泛型投影。

#### Scenario: An unknown call consumes a List parameter

- **WHEN** try循环将List参数作为未知调用实参，或参数经raw局部别名写入不兼容元素
- **THEN** 系统MUST保持raw声明与拒绝说明，保留别名、调用、真实cast和行为；不得因为foreach的元素cast与Signature相同就假定所有用途安全

#### Scenario: Object and index overloads coexist

- **WHEN** 方法含 `List<Integer>.remove(Object)`、`remove(int)`或明确的Object实参cast
- **THEN** 输出MUST保持每次调用的descriptor与实际重载；未经本项有限用途证明的候选继续拒绝，不能全局删除Objectcast或把索引操作改成值操作

### Requirement: Ordinary try generic projection publishes atomically and is compared as a whole class

泛型声明、调用改写与来源映射 SHALL 在全部证明及重发射成功后一次发布。预算耗尽或取消 MUST 返回原停止状态且不发布部分候选、部分声明、部分正文或部分来源；证明拒绝须保留可靠raw输出与拒绝原因。完整类验收 SHALL 比较未手修的原class/JADX/Jarde产物，包含双JDK、debug/none与default/all；Jarde与原类的值、异常类型/消息、集合、调用事件及副作用必须相同。

#### Scenario: Stop after ordinary try admission

- **WHEN** 扫描已进入普通try证明或调用overlay阶段后预算耗尽或取消
- **THEN** 系统MUST原样传播Stop，不提交半个投影；相邻no-handler方法的既有准入与停止契约保持

#### Scenario: Iterator and output calls throw inside the catch range

- **WHEN** 受控完整类分别在 `iterator()`、`hasNext()`、`next()`、输出 `add()` 注入RuntimeException或Error，包含String与Integer路径
- **THEN** Jarde输出SHALL与原类保持相同catch/escape行为、消息、调用顺序和effects；异常不能因header或前缀移动到try外而改变

#### Scenario: A comparison provider fails to compile

- **WHEN** JADX完整生成类在真实编译中失败
- **THEN** 验收SHALL保存其原始源码和失败raw并记为no-runtime；不得修补、删除方法、改写harness或把未执行结果视为行为等价，也不得由局部通过宣称整个CF11或71单元账本完成

#### Scenario: Evidence selection and origins agree

- **WHEN** 同一物理方法在default与all证据选择下恢复并投影
- **THEN** 输出声明与正文SHALL一致，实际来源映射绑定该物理方法和真实指令边界，语义操作来源不得因wrapper移除丢失；已有纯transfer映射缺口须如实单列，不能由非空映射或coverage分类宣称全指令覆盖

### Requirement: 类头接口子句按 Signature 投影类型实参

系统 SHALL 在类 `Signature` 属性可解析、接口定义在选定环境中可解析（或为 Java 8 class-path 形态下已转录的
`java.lang.Comparable` 平台事实：一个类型参数，本机 rt.jar 转录见证据目录）、擦除与物理 `interfaces`
一致且唯一选定时，把类头 `implements` 子句投影为带类型实参的形（`implements Comparable<Impl>`），复用既有
类头投影通道（与 `extends Parent<T>` 同一环境、同一擦除核对、同一原子性）。任一接口不满足判据时 SHALL 保留
该接口的裸类型与物理来源，不得从调用或局部变量猜类型。类自身的头位置不可忠实发布时（类种类、名字、类型注解
等既有自有头门），SHALL 保留物理类头，不得新增拒绝。既有父类参数化投影与成员声明参数化 SHALL 逐字不变。

#### Scenario: 泛型接口在类头带类型实参

- **WHEN** `class Impl implements Comparable<Impl>`（类 `Signature` 记有该实参、擦除与物理 `interfaces` 一致）三方 Java 8 重编
- **THEN** 类头呈现 `implements java.lang.Comparable<BR$Impl>`，`javac --release 8` 通过且 `java -Xverify:all` 逐路径与原 class 一致（含经接口引用调用 `compareTo`）

#### Scenario: 接口不可解析时保留裸类型

- **WHEN** 接口定义不在选定环境（无 JRE image 或非快照内）
- **THEN** 类头保留该接口的裸类型、物理来源可查，且既有父类参数化投影与成员声明参数化输出逐字不变

#### Scenario: 接口定义与 Signature 自相矛盾时拒绝类头投影

- **WHEN** 接口定义在选定环境中可解析，但其类型参数个数与类 `Signature` 声明的实参个数不符，或类 `Signature`
  的擦除与物理 `interfaces` 不一致
- **THEN** 类头投影拒绝并如实诊断，不得以自相矛盾的声明拼写类头；物理类头文本保持不变

### Requirement: 擦除桥的隐藏以类头类型实参为前置

系统 SHALL 仅在桥的擦除契约所属父类型在类头文本中已带类型实参时隐藏该桥成员；类头为裸类型时 SHALL 保持桥可见并如实诊断，不得产出"桥已隐藏且类头裸类型"的文本（该形 javac 报未覆盖抽象方法）。

#### Scenario: 类头参数化后桥可安全隐藏

- **WHEN** `class ParamI implements Comparable<ParamI> { public int compareTo(ParamI o) { … } }`（类头已带类型实参）三方重编
- **THEN** 擦除桥被隐藏、源级覆写保留，`javac --release 8` 通过（javac 自行重建桥）且运行与原 class 一致

#### Scenario: 类头裸类型时桥保持可见

- **WHEN** 同一擦除契约所属接口在类头只能保留裸类型（`implements java.lang.Comparable`）
- **THEN** 桥成员保持可见（不出现"契约丢失 + 桥隐藏"的双重损失），输出带诊断说明；该文本的编译状态如实记录，不声称可编译

### Requirement: Partial-dimensional array creation preserves total and allocated ranks

当合法数组创建指令及常量池描述符证明结果数组的基本元素、总维数与已分配前缀维数时，系统 SHALL 将二者分别保留并呈现为可编译的 Java 数组创建表达式。

#### Scenario: `anewarray` allocates one dimension of an array component

- **WHEN** `anewarray` 的组件类是 `[I` 或 `[Ljava/lang/String;` 等合法数组 descriptor
- **THEN** 系统 SHALL 输出对应的 `new int[n][]` 或 `new java.lang.String[n][]` 形式，并将结果证明为比组件多一维的数组

#### Scenario: `multianewarray` allocates a prefix

- **WHEN** 常量池数组 descriptor 的总维数大于指令的 `dimensions` 立即数
- **THEN** 系统 SHALL 为每个已分配维度写出一个带表达式的括号，按差值追加空括号，并保留完整结果数组类型

#### Scenario: Fully allocated arrays remain stable

- **WHEN** `newarray`、普通类组件 `anewarray` 或总维数与分配维数相等的 `multianewarray` 已可恢复
- **THEN** 系统 SHALL 维持原表达式、类型及执行结果，不加入多余空括号

### Requirement: Array dimensions preserve evaluation and evidence

部分维度分配 SHALL 沿既有一次求值、异常、来源和受限执行契约恢复。

#### Scenario: Dimension expressions evaluate left to right

- **WHEN** 两个已分配维度调用可计数或可能抛错的函数，尺寸可能为负或零
- **THEN** 恢复结果 SHALL 与原 class 的调用次数、顺序、异常类别和身份及数组形状一致；未分配维度 SHALL 不被求值或实例化

#### Scenario: Consumers read the complete result type

- **WHEN** 部分维度创建值流向局部、字段、`.length` 或后续数组访问
- **THEN** 已证明的总维数 SHALL 用于类型与源码呈现，不因只分配前缀而降低结果类型 rank

#### Scenario: Invalid or unprovable rank is refused

- **WHEN** descriptor/立即数不足以证明 `1 ≤ allocated ≤ total ≤ 255`，或基本元素无法合法呈现，或尺寸生产者不能按既有机制安全呈现
- **THEN** 系统 SHALL 保留来源完整的拒绝；预算或取消耗尽时 SHALL 沿既有停止通道结束，不输出正常但语义改变的正文

### Requirement: java.util 集合层级的调用实参上转型可呈现

系统 SHALL 在调用实参的被呈现类型为 JDK 8 `java.util` 集合类或接口、且要求类型为其经固定层级（实现→接口、接口→超接口，至 `Collection`/`Iterable` 根）可达的祖先时，按既有平台回答呈现该实参并保留要求类型拼写。`List → Iterable` 既有行为、非 java.util 类型与用户自定义集合 SHALL 不变（后者保持拒绝直至 resolution 层证明启用）。

#### Scenario: 集合传参恢复

- **WHEN** `max(new ArrayList<String>(...))` 形态以原 class/固定 JADX/Jarde 三方 Java 8 重编运行
- **THEN** 调用与结果局部完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有与负例不变

- **WHEN** 输入为既有 `List→Iterable` 场景、用户类实现集合接口、或表外类型
- **THEN** 输出与本变更前逐字一致

### Requirement: 快照内类到平台接口的实参单边扩宽

当调用实参的呈现类型是快照内类，且该类（或其快照内父链）的 class-file header 逐字列出目标接口/父类名时，系统 SHALL 以该 header 链为证明接受实参扩宽并呈现调用，即使目标自身不在快照中。

#### Scenario: 匿名 Comparator 主锚（comparator-anon 巡查）
- **WHEN** 输入为固定 `CP`（`Collections.sort(list, new Comparator<User>(){...})`，`javac --release 8`）的 class 并恢复
- **THEN** sort 调用 SHALL 完整呈现（无 "no safe reference conversion evidence" 引注）；去注释呈现编译若成功，运行输出 SHALL 与原 class 一致（`[10,20,30]`）

#### Scenario: 顶层具名实现类对照
- **WHEN** 输入为固定 `AH/AC`（`AC implements Comparator<String>`，同调用形）
- **THEN** 调用 SHALL 完整呈现且行为一致（`[a, bb, ccc]`）

#### Scenario: 无 header 关系仍拒
- **WHEN** 实参类型与目标接口无快照 header 链关系
- **THEN** 系统 SHALL 保持现行引用转换拒绝

#### Scenario: 两-sided 快照零回退
- **WHEN** 输入为既有 `recover-snapshot-hierarchy-widening` 的正/负 fixtures
- **THEN** 渲染与本变更前逐字节一致

### Requirement: 后缀自增旧值的条件位呈现

当 `iinc` 的旧值 load 跨 `iinc` 被循环或分支测试读取（单变量、单条件位）时，系统 SHALL 将测试表达式按源码形态呈现（如 `while (arg0[arg1++] != 0)`），方法行为完整。

#### Scenario: do-while 扫描主锚
- **WHEN** 输入为固定巡查 fixture 的 do-while 扫描形（`javac --release 8`）的 class 并恢复
- **THEN** 方法 SHALL 完整呈现且剥离编译后 `-Xverify:all` 输出与原一致（迭代次数精确）

#### Scenario: A 相锚零回退
- **WHEN** 输入为 `recover_postfix_old_value_snapshot` 的 A 相锚
- **THEN** 渲染 SHALL 逐字节不变

#### Scenario: 复合与陷阱形仍拒
- **WHEN** 多变量复合条件、短路链中段或 `i = i++` 陷阱
- **THEN** 拒绝 SHALL 逐字保持

### Requirement: 已证明左值的后置递增旧值恢复

当 Java 8 方法中实例 `int` 字段或 `int[]` 元素的后置递增，及其返回旧值的数据流均可完整证明时，恢复层 SHALL 生成含该左值后置 `++` 的 Java 表达式。生成的完整类 MUST 返回写入前的值、写入递增后的值，并保持接收者、数组及下标的单次求值、异常与副作用顺序。任一条件不成立时 MUST 保守拒绝整条受影响链及其可观察生产者，不得输出丢失写入、重复求值或把新值当旧值的正文。

#### Scenario: Effectful field receiver returns the old value
- **WHEN** 一个返回 `int` 的方法把可观察调用所得对象的同一 `int` 字段后置递增，并立即返回复制出的旧值
- **THEN** 完整生成类 SHALL 可编译执行，接收者调用恰好一次，返回旧字段值，字段写入新值；溢出时仍遵守 `int` 回绕

#### Scenario: Effectful array and index return the old value
- **WHEN** 一个返回 `int` 的方法对有可观察求值的 `int[]` 数组和下标指向的同一元素后置递增，并立即返回复制出的旧值
- **THEN** 完整生成类 SHALL 可编译执行，数组和下标各求值一次，返回旧元素值，写入新值

#### Scenario: Exception before the update
- **WHEN** 字段接收者为 null，或数组接收者为 null、下标越界
- **THEN** 生成类 SHALL 在与原 class 相同的求值阶段抛出相同类别的异常，已经发生的可观察调用次数与顺序相同，写入不得发生

#### Scenario: Exception handler boundary inside the candidate chain
- **WHEN** 合法 class 的异常表只保护后置更新链的一部分，例如数组和下标调用在保护区外、元素读取和写入在保护区内
- **THEN** 恢复层 MUST NOT 把整链投影为处于单一 `try` 范围的后置表达式；若较早的 Region 阶段已拒绝该方法，报告 SHALL 保留实际拒绝区域的物理来源，且不得声称已恢复其异常边界。Region 拒绝时逐指令来源缺口另案处理

#### Scenario: Unproved identity or extra consumer
- **WHEN** 读取与写入不是同一字段/数组元素，返回值并非后置复制出的旧值，或任一复制值另有消费者
- **THEN** 恢复层 MUST 保留有关读取、复制、算术、写入、返回及可观察生产者的拒绝范围和物理来源，MUST NOT 将该链误报为一个后置递增表达式

#### Scenario: Sources and bounded output
- **WHEN** 调用方请求默认或完整来源，或递增恢复在正文/来源预算与取消处停止
- **THEN** 两种来源模式 SHALL 呈现相同正文，并保留实际接收者、数组、下标、读取、复制、加法、写入及返回的 BCI/成员来源；停止 MUST 遵守既有受限输出契约，不交付不完整但声称成功的更新

### Requirement: 后缀自增的旧值快照 SHALL 呈现为后缀表达式

当局部变量的自增序列为 `iload x`（旧值）先于 `iinc x` 入栈、且该旧值**恰好有一个**消费方（赋值捕获或表达式内消费）时，系统 SHALL 在消费位呈现 `x++` 后缀表达式形——消费方收到旧值语义（`int j = x++;` 使 j 为自增前的值）。

前缀（`++x`，无快照）、拆两语句（`x++; j = x;`）、复合赋值表达式（捕获新值）的既有呈现 SHALL 逐字不变。旧值存在**多个**消费方、或消费目标与自增 slot 同体（`x = x++` 自赋值形）时 SHALL 保持既有拒绝。

#### Scenario: 赋值捕获旧值

- **WHEN** `static int immUse(){ int i = 5; int j = i++; return j; }` 经 `class-source` 呈现
- **THEN** 恢复为后缀形（`int local1 = local0++;` 或同构呈现）、0 引注；整类渲染源集 `javac --release 8` exit 0、`main` 输出与原 class 逐行一致（j 收到旧值 5）

#### Scenario: 表达式内消费旧值

- **WHEN** `return i++ + 10;`（旧值参与算术）经呈现
- **THEN** 恢复（`return local0++ + 10;` 或同构）、行为一致

#### Scenario: 健康形零回退

- **WHEN** 前缀 `++x`、拆语句 `x++; j = x;`、复合赋值捕获（`y = (x += 5)` 捕获新值）经呈现
- **THEN** 既有呈现逐字不变

#### Scenario: 自赋值与多消费方仍拒绝

- **WHEN** `x = x++;`（旧值存储回同 slot）或旧值被两处消费
- **THEN** 保持既有拒绝

### Requirement: 非 store 语句前置的具名 catch 按普通 try/catch 恢复

系统 SHALL 在具名异常行的保护范围之前、同一块内的最后一条指令不是 `Store`（如 void 调用）时，将该行交由普通 `catch` 呈现而不是资源头检查；`try` 前的全部语句、受保护正文与 handler 体 SHALL 完整恢复。前置指令是 `Store` 的行为 SHALL 保持不变：可证明的 try-with-resources 仍恢复为 `try (…)`，证明不了的继续以资源规则的理由拒绝，永不伪装成用户 `catch`。

#### Scenario: void 调用后接具名 catch

- **WHEN** 方法形如 `helper(); try { … } catch (E e) { … }` 且三方（原 class、固定 JADX Java-input、Jarde）源码以 Java 8 重编
- **THEN** 全部语句与唯一 `try/catch` 恢复，正常与异常路径 `java -Xverify:all` 运行结果与原 class 一致

#### Scenario: store 前置的降级拒绝保持

- **WHEN** 具名行之前是 `r = open();` 一类的 `Store`
- **THEN** 该行仍按资源规则检查，证明失败时维持既有拒绝码与语义，不得改判为用户 `catch`

### Requirement: 拼接链 split 拒绝归属链自身的值流消费点

`jre_concat_split` SHALL 仅在候选链自己的 builder 值（allocation/dup 起、经 append 返回值）被另一块中的同 owner `toString` 消费时出现，并 SHALL 命名该消费点 BCI。方法内存在更早的同 owner `toString` SHALL 不影响归属；链的准入门保持由同块 walk 决定。

#### Scenario: handler 块内的链不误配早期 toString

- **WHEN** 方法含多段拼接链且某链与其自身 `toString` 同处一个晚迭代块（如 `FinallyOnce.main` 第三条链）
- **THEN** 该链按普通拼接呈现，不产生 `jre_concat_split`

#### Scenario: 真分支切断的链仍拒绝且归属正确

- **WHEN** builder 跨块使用、其 `toString` 位于另一块（如手写跨块 `StringBuilder`）
- **THEN** 维持 `jre_concat_split` 拒绝并指向该 `toString` 的真实 BCI，链不呈现为单一表达式

### Requirement: A named catch row whose clause rethrows its parameter is a user catch

异常表唯一具名类型行（`catch_type != 0`）到达某 handler，且该 handler 体以重抛入口存储的同一局部结尾时，恢复结果 SHALL 把该行呈现为普通用户 `catch` 子句，子句体末尾是重抛该子句参数的 `throw` 语句，且该子句之前的语句（如调用）按既有规则呈现。finally 拷贝候选检测 MUST 仅考虑 `catch_type == 0` 的行；任何具名类型行 MUST NOT 因 finally 拷贝候选被拒绝。呈现 MUST 保留 handler 入口存储与重抛 `athrow` 的物理来源。

#### Scenario: Precise rethrow with a logging call

- **WHEN** 方法在 try 内按条件抛出两类已检查异常，`catch (Exception e)` 记录后 `throw e;`，`throws` 声明两类窄类型
- **THEN** 恢复文本 SHALL 呈现 `try`/`catch (java.lang.Exception <参数名>)`，子句体含记录调用与 `throw <参数名>;`，不再整方法字节码引用；`throws` 拼写保持 `Exceptions` 属性的两类窄类型

#### Scenario: The synthetic finally copy is untouched

- **WHEN** 某行 `catch_type == 0` 且 handler 形如参数存储、体、参数读取、`athrow`
- **THEN** 该行 MUST 按既有 finally/TWR 规则处理，MUST NOT 被改写成用户 `catch`

#### Scenario: A handler reached by more than one named row uses existing catch recovery

- **WHEN** 同一 handler 入口被多条异常表行到达（多捕获编码），其中含具名行
- **THEN** 这些具名行 MUST NOT 被误判为 finally 拷贝；恢复 SHALL 沿既有多捕获路径逐项证明或引用，不新增并集类型推断，也不得将部分可呈现的语句虚报为整个子句已完整恢复

#### Scenario: Runtime comparison of the two throw modes and normal completion

- **WHEN** 受控执行对照分别触发两类异常与正常完成路径，原 class 与重编译后的恢复文本同输入运行
- **THEN** 异常类型、异常消息、正常路径返回值 SHALL 一致；该证据 SHALL 只陈述受控样例，不泛化为全面语义等价

### Requirement: Prefixed exceptional retry loop recovery

系统 SHALL 在可完整证明的单具名 catch 重试嵌套循环中恢复语义等价的结构化 Java，区分外层循环入口、带前缀的内层重试入口、保护区起点及外层退出。恢复 SHALL 保持前缀执行次数、正常与异常续接、局部值与效果顺序，不依赖源码命名或固定字节码位置。

#### Scenario: Original nested loop with catch retry
- **WHEN** 输入为具名 catch 回到内层前缀、try 正常完成回到外层入口、条件分支退出外层的完整合法类，且所有路径与归属可证明
- **THEN** 目标方法 SHALL 结构化恢复，保持类的全部方法，完整源码原样重编后的返回、异常和效果 SHALL 与原类一致。

#### Scenario: Renamed and effectful prefix equivalent
- **WHEN** 同构合法类改变名称、常量或前缀效果，且仍满足相同边界与完整证明
- **THEN** 恢复 SHALL 保留每次重试及外层迭代的真实效果次数与顺序，不因命名或位置变化误拒或错码。

#### Scenario: Normal completion through a pure outer latch bridge
- **WHEN** try正常汇合点经一个闭合、无效果和额外入口的纯转移块返回外层入口，且其完整路径可证明
- **THEN** 恢复 SHALL 保持相同正常与异常续接，分别保留保护块出口及桥块回跳的物理来源，不把二者误认成同一块。

### Requirement: Exceptional retry ownership and source integrity

系统 SHALL 仅在具名异常表、实际可抛点、参数绑定、正常与异常入口、退出及物理身份均闭合时恢复此形；每个物理块 SHALL 只归属一次，所有已恢复指令 SHALL 有合法同方法来源，非局部转移 SHALL 保持真实目标和来源。

#### Scenario: Unsupported competing entry or handler row
- **WHEN** 候选存在无法证明的额外入口、共享或交叉行、错误 handler 回跳、错误正常续接、带效果退出 gateway 或 clone 身份错配
- **THEN** 系统 SHALL 保留明确的未恢复结果，不发布推测的结构化正文或借用其他路径的来源。

#### Scenario: Hidden transfer sources remain attributable
- **WHEN** 已恢复嵌套循环以标签 break、continue 或隐式循环尾呈现字节码转移
- **THEN** 来源 SHALL 覆盖真实物理转移指令及全部恢复指令，不重复归属 handler 或方法尾部。

### Requirement: Exceptional retry proof stop preservation

新增证明和构建 SHALL 受现有预算、取消及期限限制；停止 SHALL 保持原停止原因并且不发布部分候选正文、块归属或映射。

#### Scenario: Stop inside candidate after partial construction
- **WHEN** 新候选已开始证明或构建后实际触发预算、取消或期限停止
- **THEN** 系统 SHALL 返回对应停止状态并保持未发布的候选状态完整回滚，不把停止降为形状不匹配。

### Requirement: Proved one-armed loop sequences are recoverable

当一个单臂条件区域的同次控制流与效果证据证明：非空直线前缀只进入该臂独占的普通自然循环，循环唯一正常出口直接到外层条件汇合点、或经该臂独占的直线尾部到汇合点，且循环主体已满足既有恢复前提时，系统 SHALL 恢复完整条件区域内的前缀、循环与尾部。恢复 MUST 保持条件极性、语句位置、各正常与异常路径上的求值次数、物理 block 唯一归属及可追踪来源；MUST NOT 因 walker 分段产生 continuation 而丢弃整个已证结构。

#### Scenario: Conditional iterator setup and loop

- **WHEN** `countEmpty(List<String>)` 先将计数置零，在非 null 条件内建立 iterator 并循环处理元素，循环后在条件外返回计数，所有控制流和主体前提均闭合
- **THEN** 输出 SHALL 保留条件内的 setup 与完整循环，完整生成类 SHALL 能原样重编并验证运行，null、空集合、混合元素、重复调用及 null 元素行为 MUST 与原 class 相同

#### Scenario: Plain while prefix and reversed predicate

- **WHEN** `prefixWhile` 或 `takenArm` 在单臂条件内先初始化循环局部变量，再执行普通 while，循环唯一出口到条件后的返回
- **THEN** 两种条件极性的输出 SHALL 保持初始化与循环都在原臂内，e=true/false、n=0/1/4 的完整类行为 MUST 与原 class 相同

#### Scenario: Straight tail after the loop

- **WHEN** `loopAndTail` 在同臂循环后还执行一次 `sum += 100`，该尾部无其他入口且只到外层 join
- **THEN** 输出 SHALL 将尾部保留在原条件内并置于循环之后，零轮和多轮情况下各执行一次，跳过条件时不执行

#### Scenario: Ownership or exit is not proved

- **WHEN** prefix/header/body/tail 存在外部入口、循环出口不一致、已被其他区域持有、越过父 scope/共享边界，或 continuation 实为外层循环的回边/continue 目标
- **THEN** 系统 MUST 保留准确拒绝与完整引用来源，MUST NOT 重新进入该循环、丢弃同臂尾部或发表重复拥有物理 block 的结构

#### Scenario: Existing statements and origins remain observable

- **WHEN** 同一完整类以默认与完整 evidence 请求恢复
- **THEN** 输出正文及每个物理方法的正文与来源 SHALL 一致；已有成功的无前缀循环 SHALL 保持其语义，任何已知来源缺口 MUST 作为缺口记录，不得以 structured 标志代替来源验收

#### Scenario: Budget or cancellation interrupts continuation

- **WHEN** 分支续接、边/所有权证明或发射受预算、取消或递归停止约束中断
- **THEN** 系统 MUST 遵守既有 Stop 契约，不发表部分正文或来源，也不将停止改为普通结构失败或完整成功

### Requirement: 已证明的 Java 8 父类字段写入保留效果

当输入明确证明 receiver 的父类关系与字段 symbolic owner，系统 SHALL 保留对该父类字段的赋值效果；即使子类声明同名字段，生成源码也 MUST 精确写入原 symbolic owner 的字段。对唯一、精确且只更新同一 private 字段的 Java 8 accessor，系统 MUST 保留调用处的父类实参转换、写入效果和返回值消费；证据不完整时不得静默省略字段更新或宣称源码可编译。

#### Scenario: 子类 receiver 写入已证明的父类字段
- **WHEN** `B extends A`，`B.set` 的 field reference 精确指向 `A` 的 `visible` 字段，且字段描述符与写入值一致
- **THEN** 恢复源码保留该 field owner 和单次写入；重编后反射读取 `visible` 得到输入值

#### Scenario: private 字段经唯一 javac accessor 更新
- **WHEN** Java 8 类族中 `B.set` 唯一调用 `A.access$002(A, boolean)boolean`，该 helper 只更新 `A.hidden` 并返回写入值，且调用方丢弃该结果
- **THEN** 恢复源码保留一次 private 字段更新、已证明的 `B` 到 `A` 实参转换和结果消费；完整类族重编并验证后反射读取 `hidden` 得到输入值

#### Scenario: 子类隐藏同名字段
- **WHEN** `B extends A` 且 `B` 另行声明与 `A.visible` 同名的字段，而原 field reference 仍精确指向 `A.visible`
- **THEN** Jarde 重编后的写入 MUST 更新 `A.visible` 而非 `B.visible`；不得仅凭子类 receiver 的裸字段选择改变原 field owner

#### Scenario: owner、继承关系或 accessor 不能证明
- **WHEN** 字段 owner/descriptor 与声明不符、`B extends A` 关系缺失、accessor 多目标，或 accessor 更新了其他字段/含额外效果
- **THEN** 系统拒绝该窄恢复，不重绑定字段 owner，不静默删除更新，并保留拒绝位置的来源引用

### Requirement: A protected prefix and loop retain one exception scope

普通单range named catch保护的前置语句和已证明循环，当完整body都位于该保护范围内、内部continuation及唯一正常出口均已证明时，恢复 MUST 把它们完整置于同一try body。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试恢复 named catch 保护的前置语句与循环序列
- **THEN** 系统 MUST 满足以下全部约束：

普通单range named catch保护的前置语句和已证明循环，当完整body都位于该保护范围内、内部continuation及唯一正常出口均已证明时，恢复 MUST 把它们完整置于同一try body。前置iterator构造、循环条件、元素读取/检查转换和循环body的异常覆盖 MUST 与物理异常表一致；MUST NOT 只恢复前缀、把循环移到try外或以未owned块代替已证明的body。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试恢复 named catch 保护的前置语句与循环序列
- **THEN** 系统 MUST 满足以下全部约束：

范围末尾的跳转只有在它是无效果、无异常保护/handler入口、无竞争进入、仅通向try join的已证明纯transfer时，恢复 MUST 允许用try后的词法continuation呈现并保留来源。未证明出口、重复所有权、跨范围效果、fallback或未支持组合 MUST 沿既有保守路径处理，MUST NOT 通过正常流投影隐藏异常/调用边或猜测闭合。

#### Scenario: 完整契约 3

- **WHEN** 系统尝试恢复 named catch 保护的前置语句与循环序列
- **THEN** 系统 MUST 满足以下全部约束：

新增续接的header、body和前缀的每条可触发异常边 MUST 精确属于当前Catches的range/types/handler及实际ordinal；MUST NOT 仅凭own_try起点节点或另一named row覆盖该块放行。此归属仅在已证明的ordinary候选传播，MUST NOT 全局扩大loop frame或替代finally等已有证书。nested Try/Guard、额外活动row及未支持scope组合 MUST 保持拒绝。


#### Scenario: Iterator initialization and loop stay protected

- **WHEN** 一个try中先初始化iterator、再执行已识别循环，整个前缀和循环受同一个RuntimeException handler保护
- **THEN** 恢复 MUST 把初始化和循环都写入try中；完整生成类运行时iterator构造、hasNext、next及body抛出的RuntimeException按原handler处理，Error仍按原行为逃逸

#### Scenario: The certified range end has one lexical continuation

- **WHEN** 循环唯一正常出口是保护范围独占末端的单一纯跳转，所有物理进入都来自已owned body且唯一后继为try join
- **THEN** 恢复 MUST 把transfer作为try后的continuation，并保留其物理来源；循环body、catch和末尾块各自只owned一次

#### Scenario: A physical named row cannot borrow another try scope

- **WHEN** loop header/body的可触发边指向不属于当前sites的named row、同handler不同range、catch-all，或普通loop没有该候选的scope事实
- **THEN** 恢复 MUST 保留原拒绝；MUST NOT 因真实存在一个handler就声称当前Try已覆盖该异常

#### Scenario: A competing bridge cannot borrow the certificate

- **WHEN** 范围末尾块有外部或异常进入、handler角色、效果指令、多后继、非join后继、额外保护范围或loop/control target角色
- **THEN** 恢复 MUST 拒绝新的闭合决定并保留可靠refusal/bytecode/source-map，MUST NOT 把这个块的效果移入try或删去竞争边

#### Scenario: Incomplete child recovery cannot become a complete try

- **WHEN** 内部continuation返回fallback、重复已owned块、跨出保护范围或无法证明完整循环和正常出口
- **THEN** 恢复 MUST 保持既有保守分类，MUST NOT 用一个Sequence包装把不完整恢复标成完整

#### Scenario: Stops and request selection preserve atomic ownership

- **WHEN** 新的续接/所有权/出口验证发生预算耗尽或取消，或同一输入由default/all请求恢复
- **THEN** 中止 MUST 发布既有Stopped，无部分try、来源或owned状态；完整请求 MUST 得到相同正文和真实来源，邻近已有switch/fragmented/retry/finally行为不回退

### Requirement: 已证明的匿名实例初始化块恢复

当完整 Java 8 类源码中有一个唯一的直接返回匿名父类实例，且其物理构造器可完整证明为先调用准确父类构造器、再执行一个静态 `int` 字段赋值、最后返回时，系统 SHALL 在源级匿名体中按原顺序恢复该赋值的实例初始化块及其覆盖方法。该投影 MUST 保持构造时与调用覆盖方法时的效果次数和先后顺序；物理匿名 child 仍 MUST 可独立查询。

#### Scenario: 构造器中单个字段赋值

- **WHEN** 同包可拼写的 `Base` 被唯一的 `return new Base() { ... }` 分配，匿名 child 无捕获及自有字段，其构造器在 `super()` 后一次写入可拼写的根类静态 `int` 字段
- **THEN** 完整根类源码 SHALL 包含匿名体初始化块与覆盖方法，不再从根类引用物理 `Subject$1`，且原始、JADX、Jarde 完整源码 SHALL 在 Java 8 重编和 `-Xverify:all` 运行中呈现相同结果与效果顺序

#### Scenario: 初始化效果证据不完整

- **WHEN** 构造器多出第二个效果、额外字段或捕获、异常处理、非准确父类调用，或任一物理指令无法对应已恢复的初始化语句
- **THEN** 系统 MUST 保留物理匿名 child 路径，并 MUST 说明拒绝原因；不得发布仅部分内联的匿名体

#### Scenario: 受限运行停止

- **WHEN** 证明或呈现过程中预算不足或取消
- **THEN** 根类 MUST 保持未投影的完整源码，停止原因 MUST 可见，且不得残留已提交一半的初始化块或覆盖方法

### Requirement: Proved anonymous enclosing-instance receiver

当所选 Java 8 class-source 单元包含一个已证明的匿名类分配点，匿名类的 `EnclosingMethod` 与词法外围类及该物理方法一致，唯一的合成外围实例字段和匿名构造器参数可精确对应，且所有该字段读取都位于已闭合的匿名类方法体内时，系统 SHALL 在该分配点以匿名类源码呈现该类，并将已证明的外围实例读取写为合格的 `Inner.this`。输出 SHALL 保留外围实例身份、读取/写入顺序及方法行为；经证明的 `this$0` 字段和赋值 SHALL 只在完整源码投影中省略，不得通过把物理字段写入移到 `super()` 后来伪造 Java 构造器。构造器身份、分配点闭包、源码正文或预算证据不完整时，系统 MUST 保留物理类表示，不得发布部分匿名类投影。

#### Scenario: One anonymous class reads its lexical enclosing instance

- **WHEN** `Inner.make()` 唯一创建一个匿名 `Runnable`，其方法读取 `Inner.this` 并更新 `Inner.this.f`，匿名类只捕获外围 `Inner` 实例且完整源码关系可证明
- **THEN** 根源码在该分配点包含匿名 `Runnable` 类体和 `Inner.this` 访问；完整源码以 Java 8 重编并在验证模式运行，输出与冻结原 class 一致，且匿名 synthetic 字段和构造器脚手架不出现在源码中

#### Scenario: Anonymous enclosing relation is absent or ambiguous

- **WHEN** `EnclosingMethod` 不匹配、外围字段/构造器映射不唯一、存在第二个分配点、额外捕获字段或范围外物理使用，或所需扫描因预算/取消未完成
- **THEN** 系统不内联匿名类、不输出未经证明的 `Inner.this`，保留可查询的物理类报告及原停止/降级事实，且不提交部分根源码投影

#### Scenario: A local variable is also captured

- **WHEN** 匿名类除外围实例以外还捕获局部变量，且这些物理参数/字段不属于本要求所证明的唯一外围实例字段
- **THEN** 系统 MUST 保留物理类表示；不得把局部捕获误分类为外围接收者或删除其值

#### Scenario: The physical capture write precedes the superclass call

- **WHEN** 匿名构造器先写入 `this$0` 再调用 `Object.<init>`，且该构件已由成功的匿名类源码投影完整隐藏
- **THEN** 完整源码 MUST 编译为 Java 8；实现 MUST NOT 将该物理写入重排到 `super()` 之后，也不得在投影不完整时只隐藏该写入

### Requirement: 已证明的匿名接口参数捕获

当一个完整 Java 8 根方法直接返回唯一匿名接口实例，且其物理 child 的唯一 synthetic-final `double` 字段已被证明只保存创建时的根方法参数值，系统 SHALL 将匿名体中的所有该字段读取恢复为同一根参数引用，并原子地发布完整匿名体源码。投影 MUST 保持捕获值的求值次数和创建时刻、覆盖方法的效果以及数值位模式；物理 child 仍 MUST 可独立查询。

#### Scenario: 单个 double 参数值捕获

- **WHEN** 唯一 `Runnable` 匿名体的构造器只把根方法 `double` 参数写入 synthetic-final 字段，覆盖方法读取该字段，所有 owner 使用和方法恢复均完整
- **THEN** 根类 SHALL 输出直接返回的 `new Runnable() { ... }` 与参数引用，不再引用源级物理 `Capture$1`；原始、固定 JADX 与 Jarde 的完整源码 SHALL 在 Java 8 重编、`-Xverify:all` 下对普通值和负零值一致

#### Scenario: 捕获链不能闭合

- **WHEN** 创建点不再传入该根参数、构造器参数槽或字段 descriptor 不匹配，字段还有额外写入/跨类使用，或覆盖方法存在未证明的读取
- **THEN** 系统 MUST 拒绝源级匿名内联并保留可审计的物理 child 和拒绝原因，不得凭 synthetic 字段名推测参数身份

#### Scenario: 恢复停止

- **WHEN** 依赖读取、证明、源码呈现或整类提交因预算或取消停止
- **THEN** 系统 MUST 不发布局部匿名体、删除局部物理声明或改写其中部分字段读取；停止状态 MUST 可见

### Requirement: 有正文方法的已证类级泛型异常保留

当类源码投影具有完整且无效果的 `void` 方法正文、已发布的类类型变量作用域，以及与物理异常列表逐位置擦除一致的方法泛型异常签名时，系统 SHALL 在该方法声明中保留类级异常变量，并 SHALL 保持方法的物理身份、正文和异常顺序。无法证明正文、泛型异常合法性或源码调用/继承绑定时，系统 MUST 保留物理异常声明或给出局部拒绝，不得发布部分泛型声明。预算停止或取消 MUST 遵守现有操作状态与原子输出契约。

#### Scenario: 空正文类级异常变量
- **WHEN** 顶层 Java 8 类直接继承 `Object`，其无参 `void run() throws E {}` 的 `E` 第一界为 `Exception`，正文在同轮被证明只有一条无效果的 `return`，且没有未证明的继承或本类调用绑定
- **THEN** 系统输出 `throws E`，重编类的异常反射结果仍为 `E`，原 class 合法的强类型调用方可在目标 Java 8 下重编并运行

#### Scenario: 调试信息不参与异常来源
- **WHEN** 上述 class 分别以 `-g` 与 `-g:none` 编译
- **THEN** 两种 class-source 结果均保留同一个泛型异常变量，结果不依赖局部变量调试表

#### Scenario: 证据不充分时局部回退
- **WHEN** 方法 Signature 的异常变量未绑定或与物理异常列表擦除不符，或正文含未证明的指令、异常处理器、继承契约或本类同名调用
- **THEN** 系统 SHALL 拒绝该方法的泛型异常投影并保留可核对的物理成员，不得只替换 `throws` 文本而留下不一致的声明

#### Scenario: 预算与取消
- **WHEN** 同轮正文证明或声明输出在预算耗尽或取消前无法完整完成
- **THEN** 系统 SHALL 报告对应停止状态，且已交付的 class-source 中不得出现部分泛型异常声明

### Requirement: 空正文方法的局部泛型异常来源保留

对于有正文且完全证明无副作用的无参 `void` 方法，若其方法 `Signature` 声明一个合法的局部类型变量并在异常后缀引用同一变量，系统 SHALL 在类源码中同时保留方法类型参数和 `throws` 变量；重编后的泛型方法和异常反射结果 MUST 与已证原 class 一致。若方法体、变量作用域、物理异常擦除或 Java 源绑定证据不足，系统 MUST 局部拒绝整份泛型声明并保留物理成员，不得只发布 `<X>` 或只替换 `throws` 子串。预算与取消 MUST 保持现有操作停止及原子输出契约。

#### Scenario: 方法自有异常变量的空正文
- **WHEN** Java 8 顶层非泛型类的 `public <X extends Exception> void run() throws X {}` 具有同轮完整空正文证明，且无未证明的覆写与本类调用绑定
- **THEN** 输出同时含 `<X extends Exception>` 与 `throws X`，完整类的反射保留一个方法类型参数和异常变量 `X`，显式 `<RuntimeException>` 的强类型调用方在目标 Java 8 下重编并运行

#### Scenario: 不依赖调试信息
- **WHEN** 同一个正例分别以 `-g` 与 `-g:none` 编译
- **THEN** 两种 class-source 输出都保留相同的方法类型参数和泛型异常来源

#### Scenario: 不完整来源局部回退
- **WHEN** 异常变量未绑定、第一界与物理异常擦除矛盾，或正文/继承/调用绑定不能完整证明
- **THEN** 输出 MUST 保留方法的物理身份和物理异常声明，并可核对地说明拒绝，不得产生部分泛型方法头

#### Scenario: 类泛型头不进入首片
- **WHEN** 类本身声明 `Signature` 属性，即使其类头投影失败而交给方法的已发布类型变量作用域为空
- **THEN** 本切片 MUST 保留方法的物理声明，不得把空作用域误认作已证明的非泛型类

#### Scenario: 操作停止
- **WHEN** 正文候选或完整声明在预算耗尽或取消前无法交付
- **THEN** 操作 SHALL 报告对应停止状态，任何已交付源码不得含有部分 `<X>` 或 `throws X` 投影

### Requirement: Recompilable captured lambda source with preserved capture timing

当 Java 8 动态调用站点准确表示一个同类编译器生成的 lambda 体，且系统能证明其创建时捕获值、调用时参数与完整方法体之间的映射时，类级源码 SHALL 在 lambda 体中呈现该计算。只有完整类证据证明该合成方法的全部引用都属于已成功投影的站点时，系统 SHALL 原子省略其源码声明。源码 SHALL 保持捕获表达式在函数对象创建时求值、lambda 体在调用时求值的语义；不能证明时 MUST 保留物理成员及可定位的拒绝信息，不得发布部分内联或部分省略。

#### Scenario: One stable primitive parameter is captured

- **WHEN** 一个无额外效果的 Java 8 站点在创建时捕获一个未被重新赋值的 `int` 参数，lambda 调用时接收一个 `int` 参数，且同类私有 synthetic helper 的完整直线算术体与二者顺序精确对应、全部引用均已核对
- **THEN** 类级源码把原计算写在 lambda 体内并省略 helper 声明；原始、固定 JADX 和 Jarde 的完整源码与同一消费端均能以 `javac --release 8` 重编，并在 `java -Xverify:all` 下产生相同结果

#### Scenario: Receiver and primitive parameter are captured

- **WHEN** 站点在创建时准确捕获当前 `this` 与一个未被重新赋值的 `int` 参数，同类私有 synthetic 实例 helper 的 receiver/参数、完整直线体和所有引用均可证明
- **THEN** 类级源码保留对同一 receiver 的实例调用及捕获值，lambda 体只在调用时执行该计算；完整源码重编和验证运行结果与原始类一致，物理 helper 仍可独立查询

#### Scenario: Capture value or use is not stable

- **WHEN** 捕获值来自可能产生效果或会在 lambda 调用时重新求取的表达式，参数存在不满足源级有效 final 的写入，捕获顺序/receiver 不匹配，或 helper 还有普通调用或未知句柄引用
- **THEN** 系统 MUST NOT 为该候选省略 helper，MUST NOT 将创建时表达式移入 lambda 体重复求值，并保留拒绝来源

#### Scenario: Proof stops before class-level commit

- **WHEN** 站点、捕获来源、helper 方法体或全类引用清点因预算、取消、不完整读取或不支持的指令而未完成
- **THEN** 系统 MUST NOT 发布只完成部分捕获映射、内联或 helper 省略的类级投影；报告 MUST 保留实际停止原因和已经读取的物理来源

### Requirement: Bounded compound statement conditions

系统 SHALL 在单入口有限条件图可被证明为保序短路条件且每个物理测试只出现一次时，恢复一个复合条件及其普通语句分支。所有路径 MUST 被已证明的两个出口覆盖，真实边方向、条件读取及副作用的执行次数与顺序 MUST 保留。输出 MUST NOT 通过复制测试、payload、return 或后续语句来消除共享节点；无法满足这些条件时 SHALL 有界拒绝。

#### Scenario: Shared condition suffix before a statement

- **WHEN** 两个条件路径共享后续测试，整体可保序归约为 `(a && b) || (c && d)`，成功路径进入一个共同 payload，失败路径进入共同续接
- **THEN** 输出一个复合条件，四个物理测试各一次，payload 与续接各一次，并且完整生成类编译和执行结果与原 class 一致

#### Scenario: One shared void return after a nested compound statement

- **WHEN** 已证明普通If包围受支持CompoundIf，二者的共同续接是同一路径/frame内fresh单一void return，所有入边准确来自该arm的唯一物理owner，且没有异常、重复、外部入口或跨case边
- **THEN** 将该return消费一次并保留在包围arm内，条件和payload不拥有它，不穿过外层frame边界；无法完整证明或发生Stop时不遗留新增owner或部分产物

#### Scenario: Conditional effects and floating comparison

- **WHEN** 支持范围内的测试含可观察调用、字段读取、可能抛异常的操作或浮点比较
- **THEN** 每条路径上的调用与读取序列、异常发生位置及 NaN 分支行为与原 class 相同，不因条件反转或合并而提前、重复或省略求值

#### Scenario: Scope or physical edge cannot be proved

- **WHEN** 候选包含未证明的外部入口、重复或非普通控制流边、循环、clone-path 变化、跨 case/frame/scope 边界、独立中间语句或不可安全归约的共享条件
- **THEN** 保留可靠拒绝及完整物理来源，不输出宣称结构化的部分复合条件，也不遗留已消费却未呈现的 block

### Requirement: Compound condition origins and atomic stops

复合条件及其分支 SHALL 绑定准确的物理方法、成员序号与原始指令来源，条件测试、payload 与续接的归属 MUST 可独立核验。新增分析与构造 SHALL 使用请求现有预算和取消 token，Stop MUST 保留真实原因、维度、位置及实际 usage，并保持部分源码和 map 原子缺失。

#### Scenario: Actual origins after nested switch recovery

- **WHEN** 已证明的 switch 续接包含受支持复合条件，生成完整方法及类
- **THEN** 所有真实测试与 transfer/terminal 指令均有准确物理来源，条件、case body、共享续接没有重复 block owner，default/all 配置的正文与 map 一致

#### Scenario: Stop during a new proof or emission

- **WHEN** 新增条件扫描、归约、arm 恢复或表达式构造实际触发预算或取消 Stop
- **THEN** 返回原始 Stop 及准确位置和 usage，不提高预算、不将其改成一般拒绝，且没有部分 binding、正文或 source map

### Requirement: A proved computed initializer retains a counted for presentation

系统 SHALL 将已经安全恢复的一次性计算初始化纳入具有唯一计数更新的 `for` 呈现，保持初始化、每轮条件、正文、返回与更新的执行位置、次数和异常次序，以及完整物理来源。无法证明时 MUST 保留可靠的既有呈现或解释，不能为了出现 `for` 重复表达式或丢失控制流。

#### Scenario: Reverse search starts with a computed index

- **WHEN** 冻结 `lastIndexOf([IIII)I` 将 `end - 1` 写入唯一循环变量，循环内比较与递减已证明，命中时只在唯一返回叶读取该变量
- **THEN** 完整源码包含一个 `for`，初始化为原来的减法，命中返回索引、未命中返回 `-1`；原完整类与重编源码在相同输入的结果一致，方法所有物理 BCI 包括回跳 `25→5` 均有准确来源

#### Scenario: An initializer has observable effects

- **WHEN** 初始化依赖调用、可能抛异常的读取、共享值或生产者与存储之间的独立副作用
- **THEN** 系统 SHALL 复用已证明的一次求值和原语句位置；独立调用、异常及共享值的观察结果与原 class 相同，证明不足时不发布会重排或重复求值的 for 呈现

#### Scenario: A local is also accessed outside the proved loop

- **WHEN** 循环变量在精确证明的命中返回叶中仅被读取
- **THEN** 该读取不会单独阻止 for 呈现，且返回叶依然只属于一个正文位置

#### Scenario: A loop or outside access is ambiguous

- **WHEN** 循环变量在其他循环外位置被读取或写入，返回叶存在额外前驱，更新或回边不唯一，边界值在循环内改变，或者初始化不能保持作用域和异常上下文
- **THEN** 系统 MUST 拒绝新的 for 投影，保留完整可靠的控制流、物理报告与拒绝边界

#### Scenario: Evidence modes and the complete source agree

- **WHEN** 同一冻结输入以 default/all 证据配置恢复，并使用固定原/JADX/Jarde 完整类及同一 runner 双 JDK 对照
- **THEN** 两个 Jarde 配置的正文、身份与来源一致，完整源码原样重编运行与原 class 的 exit/stdout/stderr 一致；JADX 仅提供独立对照，不替代原 class 的行为真值

#### Scenario: The counted-loop proof is stopped

- **WHEN** 证明、初始化消费或来源发布触发预算不足或取消
- **THEN** 系统 SHALL 传播准确既有 Stop 状态，MUST 不发布部分正文、部分 source map 或未完成循环产物

### Requirement: Proved conditional switch fallthrough

系统 MUST 对有限无环条件 case 恢复准确 fallthrough，只有所有路径到已证公共出口、唯一相邻 case 或准确物理 return/throw 终点才准入。完整控制流的边、上下文身份和入边所有权 MUST 支持该证明；异常、子程序调用/返回、外来入口、循环、多个或非相邻目标及未知出口 MUST 保持已有拒绝。证明 MUST NOT 通过提前消费 case 正文改变访问状态。

#### Scenario: 部分路径进入下一 case
- **WHEN** 当前 case 一些路径进入唯一相邻标签、其他路径到已证公共出口
- **THEN** 生成条件结构和准确 break/fallthrough，后续 case 的代码只归属后续标签一次
- **AND** 公共出口留在 switch 之后，不能将重复访问当成成功恢复的循环

#### Scenario: 条件路径都结束在公共出口
- **WHEN** case 内存在分支且所有继续路径到公共出口
- **THEN** 恢复无 fallthrough 的 case，不因分支数大于一拒绝

#### Scenario: 无法闭合证明
- **WHEN** case 图包含循环、不同 clone context、外部入边、异常或子程序边、多个 case 目标、非相邻目标或未知出口
- **THEN** 不发布未证 case 结构，不把投影隐藏的边当成正常闭合路径

#### Scenario: 准确物理终止路径
- **WHEN** 部分路径结束于准确解码的 return 或 throw 且完整图中该块无 outgoing edge
- **THEN** 保留该独立终止路径，不把它当作 case transfer 或公共出口
- **AND** 子程序 canonical return 边不充当这种物理终止证据

### Requirement: Conditional fallthrough source integrity

系统 MUST 保留共享标签分组、既有直线 fallthrough、准确源码来源与原子 Stop 行为；default/all 配置恢复正文和 map MUST 一致。完整原始 class 恢复后 MUST 可原样重编并保持原运行行为，不能用移除 check 方法、Inner 或替身 SDK 换取通过。

#### Scenario: 原上游完整条件 fallthrough class
- **WHEN** 恢复 CF12 原始 TestSwitchWithFallThroughCase 完整类
- **THEN** 原/JADX/Jarde 全类使用相同合法 SDK 重编运行结果相同，所有实际物理 BCI 有准确来源
- **AND** 117 只归属 case2，171 留在公共出口，无该 switch 的假循环

#### Scenario: 既有控制保持
- **WHEN** 输入直线 fallthrough 或多个标签共用一个 target
- **THEN** 保持准确标签顺序、分组、来源和运行行为

#### Scenario: 证明被预算或取消停止
- **WHEN** 检查实际节点或边时预算耗尽或收到取消
- **THEN** 返回准确 Stop，不发布部分正文或 map

#### Scenario: Break 目标属于准确当前 switch
- **WHEN** 条件路径跳出 switch 且能证明它是当前最近的可 break 作用域
- **THEN** 在准确条件分支呈现 break，来源属于该真实 transfer 或 branch
- **AND** 若退出需要跨更内层 loop/switch 的 label 而当前呈现未证明它，保持明确拒绝，不把无label break绑定到错误作用域

### Requirement: Proved conditional expressions retain branch-local constructions

系统 SHALL 在构造身份、唯一消费者、完整条件分支及实参求值关系均获证时，恢复条件表达式中的分支局部对象构造；构造仅在对应分支被选择时执行，原对象身份、实参次序、异常路径和物理来源 MUST 保持。无法证明时 MUST 保留原字节码效果及拒绝原因，不以复制构造或强制类型转换掩盖缺口。

#### Scenario: Fixed sequential loops return a constructed conditional value

- **WHEN** 固定TestSequentialLoops2在两循环之后，通过条件值选择原字符串或按已生成字符数组构造新字符串
- **THEN** 完整生成类 SHALL 可重编译并与原双JDK案例的返回值、对象是否重用及异常相同，尾部构造和条件分支的全部物理来源完整

#### Scenario: Two conditional arms create distinct objects

- **WHEN** 两个独立构造分别位于条件两臂，且各构造结果只作为该条件值的一次输入并由唯一消费者读取
- **THEN** 恢复 SHALL 保持两臂各自构造身份，并仅执行被选择一臂的构造和实参效果一次

#### Scenario: Ownership or full conditional proof is incomplete

- **WHEN** 构造或合并结果共享、多次读取，合并由循环携带或串联，分支存在未纳入表达式的独立效果，或者异常边无法获证
- **THEN** 恢复 MUST 拒绝无法证明的条件表达式呈现，保留完整效果和物理来源，不额外复制对象或移动求值

### Requirement: Conditional construction presentation agrees across reports

系统 SHALL 仅将实际提交源码中唯一匹配当前物理方法及构造位置的对象构造报告为已呈现。构造 Site 候选已识别但后续源码证明失败时，摘要、拒绝诊断及被选择的NewRecord MUST 一致报告未呈现，并保留已知构造位置；其他方法的同BCI节点、方法引用和重复节点 MUST NOT 充当成功构造的证据。

#### Scenario: Exactly one committed construction

- **WHEN** 最终源码含当前构造身份对应的唯一真实new表达式
- **THEN** 摘要 SHALL 计为presented，诊断不生成该构造的拒绝，被选择的NewRecord呈现状态为true

#### Scenario: Candidate does not become a unique source construction

- **WHEN** 构造候选后续被回退，匹配源码构造不存在、重复，或仅有其他物理方法同BCI的节点
- **THEN** 摘要 SHALL 计为未呈现，诊断说明未提交唯一构造，被选择的NewRecord呈现状态为false

#### Scenario: Evidence selection and driver ranges

- **WHEN** 同一方法使用default、all、无RuleDetails选择或带BCI范围的选择
- **THEN** 正文、来源及构造呈现判定 SHALL 相同；选择仅决定可选记录交付，范围仅过滤记录，不改变全方法摘要及拒绝诊断

### Requirement: Conditional construction recovery obeys existing stops

系统 SHALL 将条件构造所有权及最终呈现判断纳入既有预算与取消约束；停止 MUST 沿既有公开报告传播，不返回当前方法的部分正文、来源或半完成规则记录。

#### Scenario: Late budget stop during conditional construction work

- **WHEN** 所有权、表达式构建或最终呈现判断达到实际预算限制
- **THEN** 公开报告 SHALL 保留停止维度、实际usage及物理位置，无当前方法部分产物，原先完成的其他成员按既有契约保留

#### Scenario: Cancellation before recovery

- **WHEN** 请求在恢复前已取消
- **THEN** 该工作 SHALL 不开始，并使用既有NotPerformed/取消报告，而非构造成功或普通refusal

### Requirement: Debug generic locals use same-run type metadata only when identity is proved

Java 8 的局部变量泛型投影 SHALL 只消费该方法同次 `Code` 读取的完整 `LocalVariableTypeTable` 事实，按 slot、名称、BCI 范围与 `LocalVariableTable`、真实局部身份及物理擦除相符后，在语句构建前一次决定类型。只有赋值来源与 Java 泛型构造合法性也获证，完整方法源码才可输出参数化局部与菱形构造。无 debug、事实冲突或证明停止时 MUST 保留现有擦除/强转或既有拒绝，不得凭 `new` 指令猜类型参数。

#### Scenario: Exact Map and HashMap local with debug generic signature
- **WHEN** 唯一 LVTT 与 LVT 均指向 slot 1、名称 `map`、读取范围 `[8,20)`，LVTT 精确为 `Map<String,String>` 且擦除为 `Map`；同轮完整 Code/SSA 证明唯一 `astore_1@7` 紧邻范围起点、其 SSA 输入来自唯一无参 `HashMap` 分配并写入该局部，范围内恰有一次读取，Java 8 平台关系证明 `HashMap<K,V>` 可赋给 `Map<K,V>`
- **THEN** 完整源码 SHALL 在该局部写出 `Map<String,String>` 和 `new HashMap<>()`；原、JADX、Jarde 完整类型与同一 consumer SHALL Java 8 重编并经 `-Xverify:all` 运行一致

#### Scenario: No debug metadata states no type arguments
- **WHEN** 对应 `-g:none` class 没有 LVTT 泛型事实，物理指令与 `-g` 的执行语义相同
- **THEN** 系统 MUST NOT 补写 `String,String` 或菱形类型实参；现有 raw 构造与显式 cast SHALL 保持可编译、可验证和执行等价

#### Scenario: Debug identity, body, or budget proof fails
- **WHEN** LVTT 缺失、重复、损坏、与 LVT 的 slot/范围/名称或擦除不符，局部有第二写入/复用、构造来源无法唯一对应，或同轮读取/规划遇到预算耗尽、取消
- **THEN** 泛型局部与菱形投影 MUST 整体拒绝或传播停止，MUST NOT 发布半个声明或修改不相关 `new`；物理方法、原始 Code 与可得的来源信息 SHALL 保留

### Requirement: Complete class source preserves proved generic class headers

当普通 Java 8 类的完整 `Signature` 明示直接参数化 superclass，系统 SHALL 仅在物理父名、签名擦除以及选定父定义的形参数量与作用域全部一致时，写出准确的 `extends` 实参。证据不足、来源歧义或停止时 MUST 保留物理 raw 类头、拒绝及物理报告，不得从方法体或最终文本猜泛型父类。

#### Scenario: One direct Parent<String>
- **WHEN** 无自有形参的普通 `Child` 的唯一 class `Signature` 是 `Ldt21parent/Parent<Ljava/lang/String;>;`，物理父类指向选定的 `Parent`，其真实签名证明唯一 `<T extends Object>`
- **THEN** 完整源码 SHALL 写 `Child extends Parent<String>`；原始、JADX 与 Jarde 完整源码连同同一 Runner SHALL 通过 Java 8 重编和 `-Xverify:all`，`getGenericSuperclass()` SHALL 逐字一致

#### Scenario: Parent relation or signature is unproved
- **WHEN** 父定义缺失/歧义、无泛型形参或 arity 不符，child 签名/擦除错误，或出现本片不支持的接口、type-use 注解、嵌套/多段路径
- **THEN** 系统 MUST 拒绝参数化父类投影并保留原 raw 头，不得仅因 child 签名包含 `<String>` 就改变源码

#### Scenario: Proof stops before class header commit
- **WHEN** class Signature、选定父定义或输出遇到预算耗尽/取消
- **THEN** 系统 MUST 传播停止并保留已取得的物理事实，MUST NOT 发布半个参数化 `extends` 头

### Requirement: 提前返回谓词的正常路径闭合

对于 Java 8 方法中先由判空或类型 guard 提前返回、再于剩余路径计算布尔值并返回的形状，系统 SHALL 在输出可执行源码前证明每条正常可达路径及其返回值都属于同一完整区域闭包。恢复后的完整类源码 MUST 能以 Java 8 重编，且与原 class 保持返回值、效果次数和异常顺序一致。不能证明闭包时，系统 MUST 原子拒绝受影响的恢复候选、保留物理来源及未证报告；MUST NOT 生成一条无条件返回语句掩盖仍可达的尾路径。

#### Scenario: 判空与类型 guard 后的布尔尾返回

- **WHEN** 一个方法先对 `null` 或非目标类型返回 `false`，真臂安全强转后调用目标方法并将比较结果作为唯一尾返回，所有正常前驱、SSA 值和返回消费者均可证闭合
- **THEN** 系统 SHALL 恢复早退加尾返回或等价短路源码；原 class、JADX、Jarde 的完整 Java 8 类源码与共同 Runner 验证运行 MUST 对 `null`、错误类型、空串和 `"x"` 输出相同结果

#### Scenario: 内层分支后继不同于外层早退 join

- **WHEN** one-armed `if` 的内层区域返回一个可达 `arm_next`，且它不同于外层 join
- **THEN** 系统 MUST 在发表该 `if` 前证明并消费该后继，或拒绝整个受影响候选；MUST NOT 丢弃 `arm_next` 后仍输出把真路径截断的 `return false`

#### Scenario: 路径或效果不完整

- **WHEN** 尾返回的前驱、布尔生产者、cast/调用效果、异常边或区域来源有一项不能证明，或恢复因预算/停止而中断
- **THEN** 系统 MUST 保留可定位的物理 BCI 和 `unproven` 诊断，且 MUST NOT 声称该方法的可执行源码语义已恢复

#### Scenario: 既有比较条件不回退

- **WHEN** 浮点 NaN、无穷、负零比较以及数组上下界判断的现有完整路径无需早退尾合流
- **THEN** 系统 SHALL 保持这些路径的 Java 8 可重编性和与原 class 相同的运行结果

### Requirement: 自定义参数枚举构造的常量折叠

系统 SHALL 在枚举构造 descriptor 形如 `(Ljava/lang/String;I` 前缀 + 至多三个用户参数（int 族 / String / 对象引用）时，按既有 ctor 体与常量步骤纪律折叠常量列表：每实参为 int 族字面量（按参数类型拼写窄化）、String 字面量、静态字段引用（限定名）或 null 之一。四固定形与既有 enum 证书 SHALL 逐字不变；实参种类不符、ctor 体含额外语句或超上限 SHALL 保持逐字段呈现。

#### Scenario: 任意实参折叠

- **WHEN** `ONE((byte) 1, NumString.ONE)`、`A(Simple.A)`、`B((byte) 2, "y")` 形态的枚举以三方 Java 8 重编运行
- **THEN** 常量列表按源形态折叠（含窄化与限定名拼写），整类可编译，`java -Xverify:all` 运行与原 class 一致

#### Scenario: 基线与负例不变

- **WHEN** 输入为 N0 基线、四固定形态，或实参不符/额外语句/超限形状
- **THEN** 前两者与本变更前逐字一致；后者保持逐字段呈现与既有诊断

### Requirement: 已证明的枚举常量专属类体

在枚举常量列表及其初始化效果已完整证明的类中，若某常量由只属于该常量的匿名子类构造，且子类声明与每个需呈现的方法体均可完整恢复，类源码 SHALL 将这些方法写入该常量的 `{ ... }`，并保留常量顺序、构造参数和运行行为。对于零源参数的两个常量，证明 SHALL 覆盖物理 `<clinit>` 的匿名子类构造 owner、子类到主枚举隐式构造器的委托，以及隐式 name/ordinal、数组和辅助方法；先前只支持主枚举 owner 加一个源整数参数的普通常量计划 MUST NOT 被当作此形状的成功证明。单纯的类名形状、`synthetic` 标志或 JVM 可执行性 MUST NOT 代替该证明。任何物理子类身份、独占使用、构造效果、声明或正文缺失/歧义时，系统 MUST 不发布该常量类体投影，也 MUST 不吞掉有疑义的物理成员或可观察效果。

#### Scenario: 两个独占匿名子类的常量

- **WHEN** 已证明的两常量 Java 8 enum 中，两条常量构造分别唯一指向自己的匿名子类，各子类覆写的 `apply(int,int)` 正文完整恢复
- **THEN** 类源码 SHALL 按原顺序写出两个带 `{ ... }` 的常量；Java 8 重编后 `values()`、`ordinal()`、`name()`、`apply`、`getClass() == Op.class` 的真假值和异常行为 SHALL 与原 class 一致，不要求编译器生成的匿名子类二进制名相同

#### Scenario: 抽象主枚举与 synthetic 访问构造器

- **WHEN** 主枚举的抽象方法没有 Code，匿名常量子类经带纯 `null` 哨兵的 synthetic 访问构造器委托到主枚举的私有构造器
- **THEN** 系统 SHALL 逐条确认子类与访问构造器原样转发隐式 name/ordinal、哨兵不被读取、每个常量体完整实现抽象方法，才可将无 Code 抽象声明与访问桥纳入整组投影；任一调用边、参数或实现未获证明时 MUST 拒绝整组投影

#### Scenario: 常量体与普通常量混用

- **WHEN** 两个已证明常量中只有一个由独占匿名子类构造，另一个构造主枚举且不带专属类体
- **THEN** 类源码 SHALL 只给前者写 `{ ... }`，后者 SHALL 保持普通常量声明，两者的构造顺序和运行结果 SHALL 不变

#### Scenario: 普通常量不凭名字获得类体

- **WHEN** 两个常量均直接构造枚举主类，或输入中仅存在同名 `$1` 类而常量构造并不指向它
- **THEN** 类源码 MUST 不写出无依据的专属类体，也 MUST 不隐藏那个无关类的物理事实

#### Scenario: 子类被额外使用或关系无法证明

- **WHEN** 候选子类还在其它常量、方法或字段中被构造/使用，或其父类、匿名关系、选定定义、构造调用任一不能唯一证明
- **THEN** 系统 MUST 拒绝内联该子类，MUST 保留常量和子类各自的物理事实与准确缺口；MUST 不把一份类体复制到两个常量

#### Scenario: 子类正文或效果不完整

- **WHEN** 候选子类存在不能完整恢复的方法、额外初始化效果、不可安全呈现的字段或声明，或主枚举常量前缀本身未获证明
- **THEN** 系统 MUST 不发布看似完整的常量类体，MUST 保留可追溯的原始正文、效果与恢复质量，不得按名称丢弃子类构造器或其它成员

#### Scenario: 来源、选择与停止一致

- **WHEN** 同一受支持输入请求默认/完整证据或 JSON 报告，或者依赖读取、方法恢复及发射遇到预算/取消停止
- **THEN** 成功请求的类源码正文 SHALL 与证据选择无关；主枚举原有物理成员报告 SHALL 保留，子类经其独立类/方法请求仍 SHALL 可取得原物理身份、成员结果和真实 Code 来源，投影 SHALL 标明所消费的子类身份；停止 MUST 如实呈现且不能发布部分已内联类体

### Requirement: 已证明的枚举常量与用户初始化

当完整类事实证明有序 `ACC_ENUM` 常量、其对应构造调用、枚举隐式成员与初始化前缀时，类源码 SHALL 把常量写成 Java enum 常量列表，构造器 SHALL 只声明源码参数，并保留其余用户字段、方法和静态初始化的原有执行顺序。类源码 MUST NOT 把同一次常量构造再写为普通字段赋值，MUST NOT 发射 JVM 注入的 name/ordinal 参数或已证明的编译器辅助成员。无法完整证明时 MUST 保留可追溯的原始成员和拒绝来源，不得只凭 `$` 名称或 `ACC_ENUM` 位删除效果。

#### Scenario: 两个带整数参数的常量
- **WHEN** 两个常量字段与 `<clinit>` 中的两条有序、无额外效果的构造和写入一一对应，且构造器只在隐式 `Enum` 调用后保存一个源码整数参数
- **THEN** 完整类 SHALL 含有相应顺序及整数参数的常量列表，Java 8 编译后的 `values()`、`valueOf()`、实例字段和方法结果 SHALL 与原 class 相同

#### Scenario: 编译器前缀后仍有用户静态初始化
- **WHEN** 两个常量与隐式数组构造完成后，`<clinit>` 还调用用户方法并写入用户静态字段
- **THEN** 常量 SHALL 先初始化，用户静态写入 SHALL 仍执行一次、异常时机不变；该用户字段、方法和静态语句 MUST 留在生成类中

#### Scenario: 不能证明的常量或辅助成员
- **WHEN** 名称、序号、构造器身份、常量字段、隐式数组、`values`/`valueOf` 方法体任一不匹配，或初始化前缀夹入额外可观察效果
- **THEN** 本规则 MUST 不宣称已恢复常量列表，MUST 不按成员名吞掉该效果或有疑义的成员，现有保守引用与真实来源 SHALL 保留

#### Scenario: 用户方法读取将被隐藏的隐式数组
- **WHEN** 除已证明的编译器路径之外，另一物理方法读取 `$VALUES`，且该读取可能观察或暴露原数组身份
- **THEN** 类级常量投影 MUST 拒绝，MUST NOT 把该读取替换成返回数组克隆的 `values()`；原始方法和字段来源 SHALL 保留

#### Scenario: 完整类与原始成员事实
- **WHEN** 请求类源码的默认或完整来源、JSON 报告，或在证明/发射中触发预算或取消
- **THEN** 同一次成功恢复的两种来源正文 SHALL 相同；JSON SHALL 保留原始类、字段、方法身份及每个成员的恢复结果，常量与用户语句的来源 SHALL 可追溯至真实字段和 Code；停止 SHALL 依既有有界结果呈现

### Requirement: 已证明的枚举构造器委托

当一个 Java 8 枚举的两个常量及隐式成员均可完整证明，且零源参数常量选择无源参数构造器、该构造器只委托到同类唯一的整数参数构造器时，类源码 SHALL 保留常量的不同调用形状和两条源码构造器声明；JVM 注入的 name/ordinal 参数与 `Enum` super 调用 MUST NOT 出现在源码声明或正文。委托值、用户调用、字段写入的顺序与次数 SHALL 与原 class 相同；重编后的构造器反射参数数目集合 SHALL 与原 class 相同。证明不完整时 MUST 不把零参数常量改写成直接带整数参数的常量，也 MUST 不删除无参构造器或其它可观察效果。

#### Scenario: 零参数常量委托，另一常量直接传参

- **WHEN** 两个常量按物理顺序为 `ZERO` 与 `ONE`，前者调用无源参数构造器，该构造器以整数 `0` 委托到整数构造器，后者以整数 `1` 直接调用整数构造器，且两条路径的其余效果都已证明
- **THEN** 完整类 SHALL 写出 `ZERO, ONE(1)`、无源参数构造器中的 `this(0)` 和整数构造器；Java 8 重编后的 `values`、name、ordinal、实例值、用户调用次数/顺序及反射构造器参数数目集合 SHALL 与原 class 相同

#### Scenario: 错误委托边或实参不能被猜测

- **WHEN** 无源参数构造器未委托到已选整数构造器，未原样传递隐式 name/ordinal，委托实参不是已证明的 `0`，或存在额外调用/异常路径
- **THEN** 类源码 MUST 不宣称已恢复此委托形状，MUST 保留原始构造器及常量的可追溯来源，不得把 `ZERO` 猜成 `ZERO(0)` 或移除其构造器

#### Scenario: 终端构造器和枚举辅助成员不完整

- **WHEN** 整数构造器的用户调用/字段写入次序未被完整恢复，或两个常量、隐式数组、`values`/`valueOf` 任一无法证明
- **THEN** 本规则 MUST 拒绝整组源级投影，不得只隐藏看似编译器生成的成员或吞掉用户效果

#### Scenario: 首片终端用户效果的边界

- **WHEN** 终端构造器只含一条对枚举类以外合法 Java owner 的静态 `(I)V` 调用、一次对精确 `private final int` 字段的实例写入和终结 `return`，且两次参数读取都由 Code slot 3 与同 BCI AST 证明
- **THEN** 这些效果只有在 Methodref/Fieldref、同轮 AST 次序、物理 Signature 与完整 Code 消费全部一致时才可成为私有证明事实；其它 helper 调用分派或字段形状 MUST 拒绝，且本阶段仍 MUST NOT 投影整组源码

#### Scenario: 原始成员与停止仍可检查

- **WHEN** 对同一输入请求默认/完整来源或 JSON 报告，或者证明与发射触发预算/取消
- **THEN** 成功请求的类源码正文 SHALL 不受来源选择影响，报告 SHALL 保留每条物理构造器、常量字段、方法的身份及原始运行结果与真实 Code 来源；停止 SHALL 如实呈现，MUST 不发布半个构造器委托投影

### Requirement: Proved enum constants recover literal String varargs

对于完整的 Java 8 普通 enum group，class-source 只有在同次选中 run 证明唯一物理构造器 `(Ljava/lang/String;I[Ljava/lang/String;)V`、`ACC_VARARGS`、源 Signature `([Ljava/lang/String;)V`、隐式 `Enum(String,int)` 调用，以及第三参数只写入唯一实例 `String[]` 字段时，才 SHALL 恢复 `String...` 构造器和有序常量实参。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试恢复 Java 8 普通 enum group 的 String varargs 构造器与常量实参
- **THEN** 系统 MUST 满足以下全部约束：

对于完整的 Java 8 普通 enum group，class-source 只有在同次选中 run 证明唯一物理构造器 `(Ljava/lang/String;I[Ljava/lang/String;)V`、`ACC_VARARGS`、源 Signature `([Ljava/lang/String;)V`、隐式 `Enum(String,int)` 调用，以及第三参数只写入唯一实例 `String[]` 字段时，才 SHALL 恢复 `String...` 构造器和有序常量实参。证明 SHALL 将每个常量绑定到其物理 enum 字段、ordinal、数组分配、构造调用、字段写入，以及已有的完整 `$VALUES`、`values()`、`valueOf()`、构造器调用 census 和初始化 suffix census。生成源码 SHALL 保留每个数组的有序字符串值和新数组构造语义。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试恢复 Java 8 普通 enum group 的 String varargs 构造器与常量实参
- **THEN** 系统 MUST 满足以下全部约束：

本切片只接受最多 64 个元素且每个 classfile modified UTF-8 字符串字节均为 ASCII 的 literal。非 ASCII 字节、modified UTF-8 NUL 编码和无效 UTF-8 SHALL 整组拒绝；不得使用 lossy 解码。字符串使用既有 Java literal 转义函数输出。


#### Scenario: Literal arrays and empty varargs
- **WHEN** 完整普通 enum group 的常量实参是新分配的 `String[]`，长度不超过 64，元素在 `0..n-1` 按序写入 ASCII 字符串 literal，且包含实际分配的零长度数组
- **THEN** class-source SHALL 输出合法 `String...` 构造器和对应有序 literal 实参；Java 8 重编译和运行 SHALL 保留原数组长度、值、构造顺序和不同常量的数组身份

#### Scenario: Unsupported array shape refuses the whole group
- **WHEN** 任一常量数组被别名、读取、逸出、重复或乱序写入、由非 literal 填充、传给额外 consumer、替换为其他数组类型或 null，或任一字符串超过 ASCII 子集
- **THEN** 整个 enum 投影 MUST 原子拒绝，保留普通物理字段、初始化器和构造器 fallback、markers 与证据；MAY NOT 选择性投影个别常量

### Requirement: String varargs proof consumes exact same-run Code and source metadata

数组证明 MUST 消耗完整、连续且无 handler 的同次 raw Code/BCI 初始化前缀，检查 opcode operand、constant-pool reference、指令 width 与 BCI、栈使用形式、完整类和 member 表、唯一构造器和字段目标及既有 group gates；AST 文本和 JADX 输出 MUST NOT 替代缺失证据。零长度数组 MUST 证明真实分配；物理构造器的源 Signature、descriptor 与 varargs flag MUST 一致，且唯一用户可见效果为将该数组存入自身唯一实例字段。

#### Scenario: Incomplete metadata or interrupted proof
- **WHEN** Code、Signature、flag、字段/构造器 identity、symbolic reference、指令覆盖或 group use census 缺失/歧义，或预算/取消停止依赖读取
- **THEN** SHALL NOT 发布 String-varargs enum 投影；停止状态 MUST 保持 stopped，物理成员仍可独立查询

#### Scenario: Extra initializer work or out-of-scope varargs shapes remain unsupported
- **WHEN** 前缀包含未证明指令或副作用、suffix 不符合已有 terminal-return 或完整 static-assignment 规则，或涉及非 literal/非 ASCII/超 64 元素/重载构造器/匿名常量体
- **THEN** 整组 MUST 拒绝，而不是丢弃或移动额外行为，且 MUST NOT 改变公开 report 格式或单方法恢复

### Requirement: Proven field Signature is presented as a Java field type

对 Java 8 顶层类中的字段，当自身 `Signature` 的变量引用能绑定到已发布的类作用域、擦除与物理 descriptor 完全相同、类型可拼写且字段未参与本类尚未证明兼容的正文使用时，完整类源码 SHALL 发布该泛型字段类型。发布后的源码和同一泛型调用方 MUST 通过 Java 8 重编；字段的 `getGenericType()`、物理 descriptor 和可执行行为 SHALL 与原 class 一致。

#### Scenario: Parameterized and wildcard field without body use

- **WHEN** 字段 `Signature` 分别给出可拼写的参数化类型和通配符类型，擦除与各自 descriptor 一致，且本类方法不引用这些字段
- **THEN** 类源码 SHALL 保留泛型实参与通配符；重编后的字段泛型反射、调用方编译和原 class 可执行行为 SHALL 一致

#### Scenario: Class variable field and array

- **WHEN** 类头已发布类型变量 `T`，字段 `Signature` 以 `T` 或 `T[]` 引用它，字段 descriptor 与类变量第一边界擦除一致且正文无未证明的字段使用
- **THEN** 字段声明 SHALL 使用同一个 `T` 作用域；完整类与泛型调用方 SHALL 可重编，类/字段泛型反射 SHALL 与原 class 一致

### Requirement: Unproved field Signature keeps the physical declaration

字段 `Signature` 的擦除不符、类型变量未绑定、类型注解路径不可保留或字段在本类正文中的泛型静态类型兼容性未获证明时，系统 MUST NOT 仅因该属性可解析就替换物理字段类型；字段声明 SHALL 保留 descriptor 拼写及可查拒绝。预算耗尽或取消 MUST NOT 发布部分字段候选；成功请求的 essential/all Java 正文 SHALL 相同。

#### Scenario: Verifier-valid erasure mismatch

- **WHEN** classfile 保持可验证且字段 descriptor 不变，但字段 `Signature` 被改为擦除不同的类型
- **THEN** 该字段 SHALL 保留物理类型并报告签名拒绝，不得从签名生成与 descriptor 矛盾的声明

#### Scenario: Generic field conflicts with method body

- **WHEN** 字段 descriptor 仍是原始 `List`，其 `Signature` 声称 `List<String>`，而本类正文通过该字段执行需要另一元素类型的操作，字节码仍通过 JVM 验证
- **THEN** 在缺少完整正文兼容证明时该字段 SHALL 保留物理类型及局部拒绝，不能发布使同一完整类无法通过 Java 8 编译的泛型声明

#### Scenario: Signature projection stops

- **WHEN** 字段属性读取或候选证明遇到预算耗尽/取消，或者同一输入分别选择 essential/all 证据
- **THEN** 停止请求 SHALL 遵守既有停止契约且无半个泛型字段；成功请求的正文 SHALL 相同，物理字段身份、属性和来源仍 SHALL 可查

### Requirement: 已证明的非覆盖型 finally 清理

当 Java 8 方法的保护区间在正常返回与异常完成时均执行同一可证明等价的清理，且清理正文自身没有显式替代返回或抛错时，恢复层 SHALL 可生成 `try/finally` Java 结构。输出 MUST 保持每条可达路径上清理恰好一次、try 返回值的保存、原异常对象的重抛以及清理执行期间的异常优先级。仅有 catch-all 异常表项或相似指令序列不足以声称此结构；证明不足时 MUST 保守引用所有受影响指令和物理来源。

#### Scenario: Normal return keeps its saved value
- **WHEN** try 的返回值先求出，随后执行已证明的清理且清理正常完成
- **THEN** 生成的完整类 SHALL 在相同效果顺序下只执行一次清理，并返回清理前已求出的值；清理对局部或字段的写入不得使返回值被重新求出

#### Scenario: Try exception runs cleanup and keeps the same primary
- **WHEN** try 内的值计算或语句抛出异常，清理正常完成，异常路径原本重抛捕获的同一对象
- **THEN** 生成的完整类 SHALL 保留 try 中已发生的效果、执行清理一次并抛出同一异常对象

#### Scenario: Cleanup itself fails
- **WHEN** 清理调用在正常返回或 try 异常路径上抛出新异常
- **THEN** 生成的完整类 SHALL 让清理异常覆盖原返回或原异常，并且清理不得再执行第二次

#### Scenario: Catch-all without complete proof
- **WHEN** 清理副本不等价，保护区间遗漏或重复覆盖退出路径，异常路径未重抛同一异常，或清理含显式替代 return/throw
- **THEN** 恢复层 MUST 不将该区域输出为已证明的 `finally`，MUST 保留正常路径、异常处理器、可观察生产者及具体缺失证据的来源

#### Scenario: A catch-all range catches its own normal cleanup
- **WHEN** 合法 Java 8 class 的 catch-all 半开范围由 `[0,20)` 扩到 `[0,23)`，正常清理调用在 BCI 20 抛错后进入 BCI 25 的处理器并再次清理
- **THEN** 恢复层 MUST NOT 折叠为只执行一次清理的 `finally`；未能完整呈现等价 Java 结构时 MUST 保留指名 BCI 的拒绝与两份清理的物理来源

#### Scenario: Sources and bounded recovery
- **WHEN** 请求默认或完整来源，或清理证明/发射中遇到预算耗尽或取消
- **THEN** 两种来源模式 SHALL 有相同正文，并保留保护区间、正常与异常清理副本、保存的返回值和重抛指令的物理 BCI/成员来源；停止 MUST 遵循既有受限输出契约

#### Scenario: Stop before committing the structured body
- **WHEN** 非覆盖型 finally 的正文尚未提交，恢复预算耗尽或取消被观察到
- **THEN** 报告 MUST 为未产生正文的停止结果，正文和来源表均为空，不得发布部分 try/finally 或已呈现声明

#### Scenario: Evidence collection stops after committing the body
- **WHEN** 完整 finally 正文已提交，随后请求的来源证据收集因预算停止
- **THEN** 报告 SHALL 保留与成功运行相同的完整正文，并按现有证据状态和 execution 契约说明受限证据；不得把这一结果称为正文构建阶段的停止或内部回滚证据

### Requirement: A proved counted loop retains its supported condition expressions

系统 SHALL 将满足既有初始化、计数更新、作用域与单次求值证明的循环呈现为for，包括条件含已支持的调用、字段读取、数组读取、取负与数值比较的值表达式。条件 SHALL 留在每轮循环头部，保持原字节码的求值次数、操作数顺序、异常位置和完整物理来源；不能缓存到初始化、移至正文或重复展开可观察生产者。

#### Scenario: A nested loop tests a list on every outer iteration

- **WHEN** 固定TestNestedLoops2外层具有唯一索引初始化与更新，条件调用List.size，内层循环变量不具有对应初始化证明
- **THEN** 完整源码恢复外层for与内层while，空/边界长度/null控制在重编执行后同原class；泛型签名投影的独立拒绝不改变本循环呈现与行为验收

#### Scenario: Condition producers have observable order and exceptions

- **WHEN** 同一已证明循环的条件含多个调用或可能抛异常的读取，原程序可观察每次头部检查的次数与次序
- **THEN** 重编源码保持正常、零次迭代以及初次/后续检查抛出时的结果、调用记录和异常类型，不先执行正文或省略最终条件检查

#### Scenario: The body changes a field or the condition reads an array

- **WHEN** 已证明条件读取正文可能改变的字段，或在原位置读取数组长度/元素
- **THEN** for逐次读取当前值，null与越界异常的位置和可观察行为同原class，读取及条件的所有物理来源保持完整

#### Scenario: Local roles or evaluation ownership are not proved

- **WHEN** 正文写入作为条件不变量的局部、初始化/更新/phi/回边不明确、独立statement或共享effect不能保留原求值与作用域
- **THEN** 系统 MUST 拒绝新的for投影并保留可靠既有表示与来源，不能为出现for丢语句、改变continue目标或提高恢复质量声明

#### Scenario: Evidence modes and stopping agree

- **WHEN** 同一输入以default/all恢复，或在证明/消费/来源发布期间触发预算或取消
- **THEN** 已完成两模式的正文/身份/来源一致；停止传播准确既有状态且不发布部分正文、source map或未完成循环产物

### Requirement: Proven simple generic constructor preserves its source signature

对顶层、直接继承 `java.lang.Object` 的类，当构造器自己的 `Signature` 类型变量、界和参数与物理 descriptor 完整一致，构造器正文经证明只调用 `Object()` 并返回，且本类没有未证明的构造器调用绑定时，完整类源码 SHALL 写出构造器类型参数及其泛型参数。该声明重编后的构造器泛型反射、合法显式类型实参调用和错误实参的编译拒绝 MUST 与原 class 一致。

#### Scenario: Bound constructor parameter

- **WHEN** 构造器为 `<T extends Number> C(T value)`，物理参数为 `Number`，正文仅有无参 `Object` 构造器调用和返回
- **THEN** 完整类源码 SHALL 写出 `<T extends java.lang.Number> C(T value)` 的等价声明；Java 8 重编后的构造器类型参数与泛型参数反射 SHALL 与原 class 一致

#### Scenario: Explicit caller type arguments

- **WHEN** 调用方以 `<Integer>` 显式实参和 `Integer` 参数调用该构造器，同时另一个调用方以 `<Integer>` 搭配 `Double` 参数
- **THEN** 前者 SHALL 重编并运行，后者 SHALL 被 `javac --release 8` 拒绝，与原 class 作为依赖时相同

#### Scenario: Debug tables are absent

- **WHEN** 相同构造器分别以 `-g` 和 `-g:none` 编译
- **THEN** 两份完整类源码 SHALL 恢复相同泛型约束，重编、反射与调用方编译结果 SHALL 一致

### Requirement: Unproved generic constructor keeps its physical declaration

如果 `Signature` 语法、作用域或擦除不成立，正文使用参数、包含 `this(...)` 链或其它未证明效果，或者本类构造器调用/源级层次关系无法证明，系统 MUST 保持物理构造器声明及其属性来源，并给出局部拒绝；不得只投影类型参数或部分参数位置。预算耗尽或取消 MUST 停止候选发布，成功请求的 essential/all Java 正文 SHALL 相同。

#### Scenario: Verifier-valid signature contradiction

- **WHEN** 仍可通过 JVM 验证的 classfile 保持物理参数 `Number`，但构造器 `Signature` 使用未绑定变量或与 `Number` 不同的第一界擦除
- **THEN** 完整类源码 SHALL 保持物理构造器参数并报告局部拒绝，不得写出不可验证的半个泛型声明

#### Scenario: Constructor body consumes the parameter

- **WHEN** 构造器将参数写入字段、传给另一构造器或执行其它未纳入简单正文证明的动作
- **THEN** 系统 SHALL 保留物理声明并报告未证明的泛型投影，不得根据 `Signature` 单独改写参数类型

#### Scenario: Same-class constructor binding is unproved

- **WHEN** 本类另一个正文调用该构造器，且改变源级泛型声明可能改变重载或类型检查
- **THEN** 系统 SHALL 拒绝泛型构造器投影；方法正文和物理成员身份 SHALL 保留

### Requirement: Proven generic member construction preserves its enclosing instance and source argument binding

当非泛型外层类与其公开的泛型非静态成员类在选定环境中唯一确定，成员关系、合成外层首参、成员类型变量作用域以及构造器源级参数对物理参数尾部的对应关系均获证明时，Java 8 恢复结果 SHALL 把调用写为 `outer.new Inner<>(args)` 或等价的已证明泛型限定构造。源码括号中的实参 MUST 不含物理外层首参；完整二进制目标、来源与可观察的外层空值检查、普通实参、构造调用顺序 MUST 保持一致。缺少任何证明时 SHALL 保留可追源拒绝，不得仅凭 `$` 名称、泛型签名或首参类型推断绑定。

#### Scenario: Generic member call site can be recompiled against its original dependency

- **WHEN** Java 8 调用方以 `Object` 返回类型创建非泛型 `Outer` 的 `Inner<V>`，选定输入包含唯一一致的外层及成员 class，构造器泛型签名仅描述已证明的源级普通参数
- **THEN** 只重编该调用方、以原始外层及成员 class 为依赖时 SHALL 成功；其验证运行的返回值、副作用及异常次序 MUST 与原调用方 class 相同

#### Scenario: Missing or incompatible generic evidence is refused

- **WHEN** 成员类的变量声明、构造器签名与物理参数尾部擦除、成员关系、构造器重载绑定或调用点接收者身份中的任一项无法证明
- **THEN** 构造站点 SHALL 报告拒绝并保留物理 BCI 来源，且 MUST NOT 发布泛型限定构造或已证明完整源码的结论

#### Scenario: Null receiver precedes ordinary argument effects

- **WHEN** 外层限定值为空，普通构造实参包含可观察效果
- **THEN** 重编调用方 MUST 在这些效果之前抛出同类空值异常；非空路径 MUST 使每个普通实参效果恰好发生一次且次序与原 class 相同

#### Scenario: Evidence selection and request stops remain honest

- **WHEN** 同一调用点分别请求必要、全部或 BCI 范围证据，或目标读取及证明期间发生预算耗尽或取消
- **THEN** 完整请求的源码决定 SHALL 一致，报告 MUST 同时保留泛型调用的源码位置与物理构造来源；停止请求 MUST 表明未完成且不得发布无证明的成功结果

### Requirement: Complete class source preserves proved named member class families

对完整选定的 Java 8 命名非静态成员类家族，系统 SHALL 在双向成员身份、外层泛型词法作用域、捕获、构造调用、方法 Signature 擦除和完整正文均可证明时，按已证 Java 类型路径一次输出嵌套声明。物理根与 child 的成员、来源和执行状态 MUST 保持可查；证据不足或停止时 MUST 保留物理表达，不得把另一个物理类的同名类型变量当作当前作用域。

#### Scenario: Outer type variable flows into one direct member
- **WHEN** `Outer<T>` 有唯一直接非静态 `Inner`，child 的 `(TT;)TT;` 方法用同一外层 T 直接返回参数，根 `make()` 的 `()LOuter<TT;>.Inner;` 与准确构造调用、捕获和双向成员关系闭合
- **THEN** 完整类源码 SHALL 写出 `Outer<T>` 内的 `Inner` 与 `T id(T)` 以及可编译的成员返回/构造表达；原始、JADX、Jarde 源码与 `Outer<String>.Inner` consumer SHALL 通过 Java 8 重编并在 `-Xverify:all` 下输出相同结果

#### Scenario: Scope or family identity is not proved
- **WHEN** 根/child 的选定物理关系缺失或冲突，根 T 作用域不完整、重复或与物理 descriptor 擦除不符，构造/捕获或正文有额外未解释使用，或另一个 child 使家族超出首片边界
- **THEN** 系统 MUST 拒绝泛型嵌套家族投影，保留两个物理 class 及其拒绝来源，不得只补成员名、泛型头或删除捕获字段

#### Scenario: Family proof stops
- **WHEN** 家族发现、Signature/Code/SSA 证明、source-map 或输出遇到预算耗尽或取消
- **THEN** 系统 MUST 传播停止并保留已读物理前缀，不得发布部分 `Outer<T>.Inner` 声明或混合 root/child 的方法身份

### Requirement: 受证静态泛型成员声明保持嵌套作用域与桥语义

系统 SHALL 在根类与唯一静态抽象成员的物理关系、完整 Signature 作用域、成员表和编译器桥再生均被证明时，于根源码原子输出嵌套 `A<T> implements Comparable<A<T>>`、`T` 字段及 typed `compareTo(A<T>)`。输出的完整 Java 8 源码 SHALL 保持原 class 的泛型反射、合法调用及错误 Object 实参导致的桥参数 cast 异常；物理 child 报告仍可独立查询。任一事实不明时 MUST 不发布半份泛型声明。

#### Scenario: 无构造使用点的合法成员

- **WHEN** root 与唯一 child 的双向 `InnerClasses` 关系准确，child 完整，且 root 没有需要改写的 child 使用点
- **THEN** 声明关系可独立获证；不要求凭空存在构造调用或 `StaticNoCapture` 使用目标

#### Scenario: 签名与桥一致

- **WHEN** class/field/method Signature 的类型变量、擦除及物理父接口一致，物理 bridge 精确实现由该泛型声明生成的参数 cast、一次 typed 调用与同值返回
- **THEN** 根源码只写 typed 方法，重编后具有一个正确的合成 bridge，泛型反射与异常行为同原类

#### Scenario: 关系、签名或桥不一致

- **WHEN** child self row、接口表、类型变量、擦除、bridge flags/Code/目标/参数 cast 或根使用闭包不完整或冲突
- **THEN** 系统 MUST 拒绝泛型成员投影，并保留物理子类及具体拒绝证据

#### Scenario: 停止与来源

- **WHEN** 关系/Signature/bridge 证明或源单元写入被取消或耗尽预算
- **THEN** 系统 MUST 原子停止，不得发布只含部分成员或 raw 父接口的根源码；成功时派生类头、字段、方法和桥省略决定均可追溯到物理来源

### Requirement: Proven class-variable throws preserves generic checked-exception semantics

对 Java 8 顶层普通类的无正文方法，若其 `Signature` 中的 `throws` 类型变量属于已发布类头、泛型签名与物理方法及 `Exceptions` 属性逐位置擦除一致，而且该变量的异常类型约束可证明，完整类源码 SHALL 在该位置写出同一个类型变量。输出类与同一泛型调用方 MUST 通过 Java 8 重编；方法的 `getGenericExceptionTypes()`、物理异常和可执行行为 SHALL 与原 class 一致。

#### Scenario: Class-bound unchecked specialization

- **WHEN** 类声明 `E extends Exception`，无正文方法签名声明 `throws E`，物理 `Exceptions` 为 `Exception`，调用方把接收者静态限定为该类的 `RuntimeException` 实例
- **THEN** 完整类源码 SHALL 写出 `throws E`，无需检查异常处理的强类型调用方 SHALL 可重编，反射中的泛型异常变量 SHALL 与原 class 一致

#### Scenario: Debug information is immaterial

- **WHEN** 相同源码分别以 `-g` 和 `-g:none` 编成 Java 8 class
- **THEN** 两份完整类源码 SHALL 恢复相同的泛型异常声明，重编及运行结果 SHALL 相同

### Requirement: Unproved throws does not overwrite a physical declaration

异常变量未绑定、与 `Exceptions` 的擦除不一致、不能证明为异常类型、有不可保留的源码位置，或泛型候选未完整构造时，系统 MUST 保留该方法的物理异常声明与局部拒绝。若方法 `Signature` 没有泛型 `throws` 后缀，已有的物理 `Exceptions` 声明 SHALL 保留。预算耗尽或取消 MUST 遵守请求停止契约，不得发布半个候选；成功请求的 essential/all Java 正文 SHALL 一致。

#### Scenario: Verifier-valid contradictory signature

- **WHEN** classfile 的方法 descriptor 和 `Exceptions` 不变，但泛型异常变量的类级擦除与物理异常不符，classfile 仍通过 JVM 验证
- **THEN** 该方法 SHALL 保留物理 `throws` 并报告局部拒绝，不得据不一致的签名改写异常声明

#### Scenario: Signature omits generic throws suffix

- **WHEN** 方法存在物理 `Exceptions` 属性，而 `Signature` 仅含泛型参数或返回类型、没有 `throws` 后缀
- **THEN** 方法源码 SHALL 继续写出物理异常声明，不得将其清空

#### Scenario: Request stops during projection

- **WHEN** 泛型异常属性读取或投影期间触发预算耗尽或取消，或同一 class 分别请求 essential/all
- **THEN** 停止请求 SHALL 不发布部分声明；成功请求的两种证据选择 SHALL 产生同一 Java 正文

### Requirement: Proved iterable loop with a visible elevated declaration

系统 SHALL 在iterator初始化、循环测试、next取值与元素绑定的完整证据成立，且其局部声明有已证明可见的祖先词法归属时恢复增强for；声明与初始化处于不同语句列表本身不得成为拒绝理由。系统 MUST 保持每次初始化、hasNext、next和cast的求值次数、顺序与异常路径，并保留物理来源。没有完整变量身份、声明可见性或消费/effect证据时 SHALL 保留原可靠表示和具体拒绝原因。

#### Scenario: Inner iterator declaration belongs to an ancestor

- **WHEN** 嵌套循环的内层iterator声明已提升到可见祖先且不在当前初始化语句列表，初始化在每次进入内层循环的位置，完整循环和唯一消费证据成立
- **THEN** 系统 SHALL 呈现内层增强for，初始化仍每次进入执行，原元素cast和绑定语义保持；祖先空声明可以保留，外层语句和循环行为不变

#### Scenario: A visible owner declaration remains in the current statement list

- **WHEN** 准确同一iterator的空声明实际在当前self.stmts，且变量身份/owner证据完整，即使owner是loop path的严格前缀
- **THEN** 系统 SHALL 保持既有同列表路径，删除只使用该当前列表的准确索引，不把owner前缀单独当作新祖先列表；其它列表的声明 MUST 保留

#### Scenario: Slot identity or declaration visibility is incomplete

- **WHEN** 初始化/测试/next对应不同局部身份、缺可见owner、或声明归属不完整
- **THEN** 系统 MUST 拒绝该增强for投影，保留可靠原形和相关物理位置，不以同名或同slot推定一致

#### Scenario: Replaced Phi operands retain exact use ownership

- **WHEN** iterator除已证明的test/next load外，仅有已替换Phi保留的None-BCI输入记录
- **THEN** 系统 SHALL 按block核精确ValueId operand次数与use occurrence multiset相等，且每个匹配Phi输出和Value arm沿有界replacement链解析到同一iterator；未替换/仍有reader/mixed arm/计数不符 MUST 拒绝，不忽略所有None-use，不约束完全不含该值的其它Phi

#### Scenario: Executable statements separate the hoisted initialization and loop

- **WHEN** 新祖先声明路径的iterator初始化与循环之间有局部赋值或其它执行语句，即使RHS为literal
- **THEN** 系统 MUST 拒绝该路径的foreach投影；仅空声明可以留在间隔，不能使初始化异常观察到重排后的局部状态

#### Scenario: Observable iteration and cast failures

- **WHEN** iterator初始化、hasNext、next或元素cast可观察或抛异常，控制输入覆盖空列表、null及错误元素类型
- **THEN** 生成完整类的调用序列、次数、异常及先前副作用 SHALL 与原class一致；额外消费、读写或不同异常边未证实时 MUST 保留可靠原形

#### Scenario: Outer assignment and generic projection remain separate

- **WHEN** 外层元素取值仅为赋值而未满足本片元素绑定前提，或普通泛型源码证明不足
- **THEN** 系统 SHALL 保留其已有拒绝边界，不因内层声明证明成功而发布外层增强for或未证明的参数化类型

#### Scenario: Selection and stopping preserve the same decision

- **WHEN** default/all选择、可选规则详情或真实预算停止处理该输入
- **THEN** 已完成正文和物理来源 SHALL 在相同输入上保持一致；停止 MUST 记录真实dimension/usage/location且不发布当前方法的部分改写，不能因可选说明改变投影判定

### Requirement: 保留身份的内嵌字符数组 String 构造

对于 Java 8 类中直接返回的 `new java.lang.String(char[])`，当唯一字符数组实参的完整初始化、外层对象构造与最终返回均由同次物理证据证明且求值顺序闭合时，类源码视图 SHALL 输出保留显式 `new String(...)` 的完整 Java 表达式。输出的完整类源码 MUST 可由 Java 8 重编，并在验证运行中保留原 class 的字符内容与新对象身份；不得用同内容字符串字面量替换显式构造。任何关系、效果、异常范围、来源或预算证据不完整时，视图 MUST 保留可定位的物理回退，不得发布只含部分数组或构造的表达式。

#### Scenario: 直接初始化字符数组并构造 String

- **WHEN** 唯一 `char[]` 按顺序初始化为 `'a'`、`'b'`、`'c'`，仅作为准确 `java/lang/String.<init>([C)V` 的实参，并直接返回该新对象，全部证据完整
- **THEN** 完整 Jarde 源码包含内嵌字符数组和显式 `new String`，Java 8 重编及 `-Xverify:all` 输出 `abc`，且与同内容字面量的 `==` 为 `false`

#### Scenario: 初始化数组先存入局部

- **WHEN** 已证明的 `char[]` 初始化先存入一个局部变量，再传给 `String([C)V`
- **THEN** 原有局部数组及显式构造源码保持可编译，结果身份仍不同于字面量

#### Scenario: 实参或构造关系未闭合

- **WHEN** 数组被额外读取或写入、存在未知元素效果、构造器 owner/描述符不匹配、数组与构造使用不在同一可证明顺序或异常处理范围不一致
- **THEN** 不得把该数组内联进外层 `new String`，也不得把对象折叠为字符串字面量；拒绝原因与物理来源保持可见

#### Scenario: 预算或取消中断

- **WHEN** 共享预算或取消在数组、构造或输出证明期间停止
- **THEN** 不发布半份内嵌表达式，报告执行状态保留实际停止原因与已知物理指令

### Requirement: 唯一同类整数常量可作为 switch 标签及直接返回的源级别名

完整 Java 8 类源码恢复中，若一个 switch 整数 key 或该 case 的直接整数返回与本类唯一、可在该源码位置安全引用的 `static final int` 常量字段值相同，系统 SHALL 使用该字段名呈现该位置；MUST 保留字节码 key、实际返回值和物理来源，不得把推测的原始源码拼写当作字节码事实。

#### Scenario: 固定整数 switch 的两个常量名

- **WHEN** 完整类中 `LOW` 与 `HIGH` 是值分别为 2748 与 3294 的唯一可引用整数常量字段，`labelConstant(int)` 的 switch key 为 2748，命中 case 直接返回 3294
- **THEN** 恢复源码 SHALL 含 `case LOW:` 和 `return HIGH;`，且原 class、固定 JADX 和 Jarde 完整源码 MUST 均通过 Java 8 重编与 `-Xverify:all`，固定 runner 的 11 行输出 MUST 逐行相同

#### Scenario: 值或名字无法唯一绑定

- **WHEN** 同值字段有两个以上、字段不是可用的 `static final int` 常量、字段声明无法完整写出，或源级名字在使用位置发生冲突
- **THEN** 该位置 MUST 保留原有整数写法，不得选一个字段名猜测，也不得输出不能重编的 case 标签或返回表达式

#### Scenario: 只有方法体证据

- **WHEN** 请求只恢复一个方法，未提供同一物理类的完整字段声明与常量属性
- **THEN** 整数 switch key 与直接返回 MUST 保留原数值写法，不能搜索其它类的同值字段

#### Scenario: 投影被预算或取消中断

- **WHEN** 字段候选核对、源码位置检查或最终输出期间预算用尽或请求取消
- **THEN** 系统 MUST 停止或保持未投影的完整源码，不得发表只替换部分常量名的误导性类源码，已知物理字段与方法事实 MUST 继续可追溯

### Requirement: Proved iterable loop preserves an existing element assignment

系统 SHALL 在完整 iterator 循环与唯一元素消费证据成立时，支持循环首句对已有局部变量的 inline 强转赋值并呈现增强 for。系统 MUST 保留原赋值的目标、声明作用域、强转、求值次数与顺序、异常路径和物理来源；不得把该变量改为增强 for 的局部绑定。

#### Scenario: Element variable is declared outside the loop

- **WHEN** 可靠循环体的首句是对已有局部的 `target = (T) iterator.next()`，完整 iterator 和 next→cast→store 证据成立
- **THEN** 系统 SHALL 生成 Object 增强 for 元素并在原首句执行相同 cast 和赋值，空循环时变量原值不变，最后一次赋值在循环外仍可观察

#### Scenario: Binding shape or consumption is not proved

- **WHEN** 首句不是所支持的 inline 强转局部赋值，或 next/cast 存在额外消费者，或 iterator 身份、初始化位置、间隔或异常范围证据不足
- **THEN** 系统 MUST 保留可靠原表示，不删除初始化或局部声明、不发布部分投影

#### Scenario: Iterator and cast failures preserve state

- **WHEN** 空列表、null iterable、错误元素类型或 iterator/hasNext/next 抛异常
- **THEN** 完整生成类的返回值、既有局部状态、副作用、调用序列及异常 SHALL 与原 class 一致，cast 成功前不得提前写入目标

#### Scenario: Evidence selection and stopping preserve the decision

- **WHEN** 相同输入通过 default/all/no-rule-details 请求，或处理遭遇真实预算停止或预取消
- **THEN** 完成结果的正文与物理来源 SHALL 一致；停止 MUST 报告真实计费维度、用量和位置且不发布当前方法的部分正文、来源或投影

### Requirement: 条件中的已证局部赋值保留执行位置和值

当一个局部变量赋值的结果继续参加同一路条件测试，且物理定义使用、目标类型、作用域与短路路径均已证明时，系统 SHALL 在条件原执行位置恢复可编译的局部赋值表达式，MUST 对右值只求值一次，并保留该局部变量在后续路径的读取。证明不完整时系统 MUST 保留物理引用和拒绝理由，MUST NOT 将赋值无条件提前或把右值重复求值。

#### Scenario: 调用结果赋给局部再比较长度

- **WHEN** `InnerAssignCases.lengthBranch` 仅在第一个短路条件为假时执行 `text.length()`，把其值赋给 `length` 再与 5 比较，并在未早退时返回 `length`
- **THEN** Jarde SHALL 恢复一次条件内赋值和可编译的完整 Java 8 源码；原 class、固定 JADX 与 Jarde 的完整类 SHALL 在 `java -Xverify:all` 下保持七行输出一致

#### Scenario: 字段读取赋给局部再判空和调用

- **WHEN** `InnerAssignCases.assignedAndChecked` 先执行可能写字段的 `call`，只有其返回 false 才读取当前 `field`、赋给局部并对该局部判空与调用 `isEmpty`
- **THEN** Jarde SHALL 保留调用/字段读取/局部赋值的原短路次序，字段值不重复读取，完整类 SHALL 通过 Java 8 重编且三方七行运行结果一致

#### Scenario: 值、作用域或路径证据不闭合

- **WHEN** 复制值的两个用途不分别是一次局部写入及同路径测试、存在额外读取或写入、目标类型/局部作用域不明、赋值跨异常边或请求预算/取消停止
- **THEN** 系统 MUST 原子拒绝受影响的方法并保留 BCI 来源和原因，MUST NOT 发布看似完整但改变副作用、短路次序或局部值的源码

### Requirement: Proven local source types survive frame erasure

系统 SHALL 在局部变量的全部写入能够证明同一个准确源类型时保留该类型，避免 JVM 的 int 形状或首个 null 初始化抹去 char 与引用类型事实。系统 MUST 保持原调用绑定、求值顺序、物理来源和未证转换的拒绝边界。

#### Scenario: A char result is stored then consumed by char append and switch

- **WHEN** TestSwitch.TestCls 中局部 c 的写入来自准确 charAt 返回类型，后续以 char 参数调用 append 并参与 switch
- **THEN** 系统恢复完整有效调用及 char 选择值；完整生成 class 原样重编运行保留所有字符、分组标签、空 case 与 default 效果，全部物理指令来源可查询

#### Scenario: A null initialized local is assigned only exact String values

- **WHEN** TestSwitchNoDefault.TestCls 中局部 s 初始为 null，所有其余写入均为准确 String，随后作为 String 参数传递
- **THEN** 系统恢复 String 声明、完整 switch 和调用；未匹配 case 保留 null，完整 class 原样重编运行与原 class 相同

#### Scenario: Writes do not prove a common narrow or reference type

- **WHEN** 局部写入包含未证 int→char、互不相同或未知引用、仅 null，或类型事实不能覆盖整个源变量生命周期
- **THEN** 系统保持准确较宽类型或现有明确拒绝，不以调用所需类型、debug 名称或局部类型注记单独伪造类型证据

#### Scenario: A type proof stops before publication

- **WHEN** 局部类型证明遇到预算不足或取消
- **THEN** 系统 SHALL 传播既有 Stop，MUST 不发布部分正文或部分来源映射

### Requirement: Proven instance long field assignment result is recoverable

当完整方法证据证明一次对本实例 `long` 字段的赋值和紧随其后的返回使用同一个方法参数值时，Java 8 恢复 SHALL 输出可编译源码，使字段只写一次且返回该次写入的值。输出 MUST 保留物理字段目标、值宽度、求值顺序和来源位置，不得把未经证明的栈复制当作第二次求值。

#### Scenario: Direct parameter assigned and returned

- **WHEN** Java 8 方法只把一个 `long` 参数写入本类实例的准确 `long` 字段，并返回同一值，且其代码、字段目标、值流与异常范围均完整可证
- **THEN** 恢复结果 SHALL 写出一次字段赋值和一次同值返回，完整类源码 SHALL 能以 Java 8 重编，并在正数、跨 32 位边界和负数输入下与原 class 的返回值及字段状态一致

#### Scenario: Copy or field identity is unproved

- **WHEN** 字段 owner/描述符、参数来源、复制值的两个消费者、返回目标、附加操作或异常范围有任一项与已证明形态不符
- **THEN** 恢复 MUST 不发布该赋值结果的源码投影，并 MUST 保留可定位的拒绝证据，不得输出声称完整却重复写入或返回另一值的方法

#### Scenario: Budget or cancellation stops proof

- **WHEN** 同次证明或发射在输出预算、分析预算或取消处停止
- **THEN** 恢复 MUST 不发布半个赋值/返回组合，且 SHALL 按现有执行状态报告停止

### Requirement: A proved conditional loop arm preserves its terminal returns

系统 SHALL 将条件臂中已证明闭合的普通循环及其终止return叶恢复为结构化Java，保留条件前缀、正常汇合、循环更新及方法返回各自的执行位置。恢复 MUST 保持完整物理方法和来源，不得把终止return当作普通循环出口、遗漏语句，或仅因固定输入未走到返回分支而删除它。

#### Scenario: The unchanged nested-loop source keeps both returns
- **WHEN** 完整原始TestNestedLoops5的debug/no-debug输入经standalone或archive-child、default或all配置恢复
- **THEN** 目标方法结构化，内层早返回与正常尾部返回均保留，不凭空增加continue，完整三个方法均可观察且所有物理BCI有同方法来源

#### Scenario: An early return skips only the remaining effects
- **WHEN** 参数化有限嵌套循环在内层第一次或先完成外层尾部后执行早返回，或正常完成多次迭代
- **THEN** 返回值、返回前效果、被跳过的尾部效果及同实例累计状态逐字等于对应原class的独立JVM观察

#### Scenario: A method exit remains distinct from the ordinary join
- **WHEN** 循环臂只有一个真实普通汇合出口并含已证明的终止return叶
- **THEN** 返回路径终止当前方法，普通完成路径准确回到条件汇合块，循环更新转移仍指向原循环并保留其物理来源

#### Scenario: Unproved ownership cannot authorize the arm
- **WHEN** 返回叶共享入口、缺失或错误的返回证据、额外普通出口、异常边、clone身份、重复所有者或latch来源使该循环臂不能完整证明
- **THEN** 该候选保持拒绝，不将不闭合结构作为完整Java或完整覆盖发布；已由其他独立证明正确恢复的输入不被强制全局降级

#### Scenario: Real proof stops are retained
- **WHEN** 新增证明工作中预算耗尽、取消或期限到达
- **THEN** 消耗与原停止原因如实保留，停止不被当作无模式继续尝试，不发布部分正文或来源映射

#### Scenario: Full source and physical identity define acceptance
- **WHEN** 对目标和补充完整源码进行原/JADX/Jarde比较
- **THEN** 原样保留全部方法和生成源码，以真实编译产物、隔离CodeSource及可用的双JVM运行证明语义，逐一核验default/all、物理方法身份和UTF8来源范围；依赖版本造成的工具边界、编译失败与未执行运行分别记录

### Requirement: 同目标的循环退出网关不得丢失可达出口

当循环条件的正常失败路径和循环体内的另一条条件分支分别经过纯转接到达同一个循环后继，系统 SHALL 保留两条路径在各自原条件下离开循环的行为，MUST 保留各物理出口的来源，MUST NOT 发布遗漏任一可达出口的完整 Java 方法。

#### Scenario: 纯整数循环有两个 break 出口

- **WHEN** Java 8 `EndlessInts.find(int)` 的 `i >= limit` 与 `i == 3` 分别从同一个 `while (true)` 离开，并在循环后返回 `i`
- **THEN** Jarde SHALL 输出无 `@bytecode` 的完整可重编类；原 class、固定 JADX、Jarde 的完整源码在 `java -Xverify:all` 下对 `limit=0,1,2,3,4,8` MUST 逐行同为 `0,1,2,3,3,3`，第二条出口与正常出口的指令来源 MUST 均可追溯

#### Scenario: 网关归属无法证明

- **WHEN** 任一候选转接块有额外正常入口、异常或子例程边、除纯直接转移外的指令，或两个出口实际指向不同后继
- **THEN** 系统 MUST 保持覆盖该路径的物理引用和诊断，MUST NOT 将未证明的转接隐藏为已恢复的循环出口，也 MUST NOT 发布会改变终止条件的完整方法

#### Scenario: 请求在证明期间停止

- **WHEN** 扫描转接、核对入边或恢复区域期间达到预算或收到取消
- **THEN** 系统 MUST 原子停止或拒绝该候选，保留已知物理来源，MUST NOT 发布只包含其中一个出口的结构化循环

#### Scenario: 已证明的单出口循环保持行为

- **WHEN** 输入属于原有已恢复的单 `break`、计数 `for`、或 CF-07 的循环内唯一返回叶形态
- **THEN** 系统 MUST 保持它们原有的出口目标、更新次数和完整来源，不得因本次网关证明产生重复或遗漏转移

### Requirement: Proven non-generic member construction retains its enclosing instance and evaluation order

在公开可访问、非泛型的目标成员类可从请求的选定环境唯一确认、目标与外层定义各自的 `InnerClasses` 关系一致、其非静态成员关系与隐式外层实例绑定均有证据时，恢复结果 SHALL 将 Java 8 的成员类创建写为限定构造 `outer.new Inner(args)`，并 SHALL 只把源级普通参数写入括号。可观察的外层求值、空值异常、普通参数及构造调用顺序 MUST 与输入字节码一致。无法证明任何必要关系或时序时，恢复 SHALL 保留保守拒绝及字节码来源，不得根据二进制名中的 `$` 或构造器首参类型猜测。

#### Scenario: A simple member construction is recovered

- **WHEN** 已选环境含唯一的 `SimpleOuter.Inner` 成员类定义，调用点以该外层实例构造 `Inner`，且其物理首参、捕获字段和调用点检查都得到证明
- **THEN** `UseInner.make` 的源码 SHALL 含 `outer.new Inner(SimpleOuter.mark("A", value))` 或同义的已绑定限定表达式，普通参数列表 SHALL 不含隐式外层实例；用原依赖类进行 Java 8 重编和验证运行所得结果 MUST 与原 class 相同

#### Scenario: Null receiver precedes nested argument effects

- **WHEN** 限定构造的普通实参包含有序的嵌套效果，或构造表达式之前另有已完成的效果
- **THEN** null 限定接收者 MUST 在普通实参效果之前抛出，先前效果 MUST 保留；非 null 路径的实参效果 MUST 仍按字节码顺序出现一次

#### Scenario: Target relation or binding is unproved

- **WHEN** 目标定义缺失、在选定环境中不唯一，或成员关系、隐式首参/捕获字段、接收者身份、空值检查位置或效果顺序任一项未获证明
- **THEN** 该构造站点 MUST 保留拒绝理由和原始来源，且不得发射一个可能绑定到错误对象或改变异常次序的限定构造表达式

#### Scenario: Evidence selection and stops do not alter the decision

- **WHEN** 相同方法分别请求必要证据、全部规则详情和 BCI 范围，或者目标读取与构造证明期间预算耗尽或被取消
- **THEN** 完整运行的 Java 正文和构造判定 SHALL 不依赖证据选择；停止的运行 MUST 报告未完成且不得发布无证明的完整构造结论

### Requirement: 以成员参数属性保留可观测的 Java 方法参数声明

当 Java 8 方法的成员级参数属性完整声明与方法 descriptor 一一对应的合法源名及 `final` flags，且本次源码恢复可将该命名用于方法声明与所有正文引用时，类源码视图 SHALL 使用这些名字和 `final` 修饰。输出的完整类源码 MUST 可由 Java 8 重编，并在 `-parameters` 重编及反射中保持参数名称和 `isFinal` 的原有观察。方法自身的 `throws`、descriptor、物理成员身份及正文求值语义 MUST 不变。不得只替换声明文本而让正文保留另一套槽位名。

#### Scenario: 无 LVT 的完整参数属性

- **WHEN** Java 8 方法由 `-g:none -parameters` 编译，`MethodParameters` 准确列出 `paramStr` 和 `final number`，正文直接读取 `paramStr`
- **THEN** 完整源码的方法声明与正文都使用 `paramStr`，第二参数写 `final int number`；重编及 `-Xverify:all` 运行的反射结果为 `paramStr:false:number:true`

#### Scenario: 没有参数属性和 debug 名称

- **WHEN** 方法没有 `MethodParameters` 且没有可用的本地变量调试名
- **THEN** 继续使用确定性槽位名，不声称存在原始参数名或 `final` 修饰

#### Scenario: 参数属性不能闭合

- **WHEN** 成员参数属性不完整、重复、计数或参数位置与 descriptor 不一致，名字不可作为安全 Java 源名，或与当前方法的已证命名冲突
- **THEN** 不得从该属性发布局部参数名或 `final` 的半份投影；拒绝或保守回退可定位到物理成员，正文与声明的名称仍须一致

#### Scenario: 中途停止

- **WHEN** 属性读取、命名交接或源码输出遇到预算耗尽或取消
- **THEN** 现有执行状态和物理来源保持可见，不发布只有声明或只有正文使用新参数名的部分源码

### Requirement: Proved direct member annotation source declaration

系统 SHALL 在完整的 Java 8 类家族中，只有当直接成员注解的词法 owner、唯一物理定义、注解种类与完整元素声明均有证据时，才将 `@interface` 声明放在 owner 的成员位置。成员名中的 `$` 自身 MUST NOT 成为词法关系证据；无法证明或请求停止时 MUST 保留可读取的物理类结果而不发布部分根级成员声明。

#### Scenario: Direct annotation member restores the original API
- **WHEN** `Holder` 与 `Holder$A` 的成员关系双方一致，`A` 是完整的直接成员注解，且元素 `float value()` 有完整默认值
- **THEN** 根级源码 SHALL 声明 `Holder.A`，独立 child 查询 SHALL 仍可见原物理 `Holder$A`；根级完整源码与原 API consumer SHALL 在 Java 8 重编并通过 `-Xverify:all`，反射默认值 SHALL 与原 class 一致

#### Scenario: Top-level defaults and dollar name remain independent
- **WHEN** 一个顶级注解带 float/int 默认值，另一个顶级注解的源码名包含 `$` 但没有成员关系行
- **THEN** 默认值 SHALL 保持可重编且反射一致；`$` 类型 MUST 仍作为顶级类型输出，不得嵌入其他 owner

#### Scenario: Unproved member annotation does not create partial source
- **WHEN** 任一 owner/child 关系行缺失、重复或冲突，child 定义有歧义，注解标志或声明/默认值属性不完整，或预算及取消使证明停止
- **THEN** 根级结果 MUST 不包含该成员注解的局部声明或已改写的类型引用；可读的物理 child 报告和拒绝/停止事实 SHALL 保留

### Requirement: 已证嵌套条件链的整数尾返回

当一个 Java 8 `int` 方法的条件链在两个直接整数常量生产块合流，并由唯一 stack phi 交给唯一 `ireturn` 时，系统 SHALL 在完整 CFG 正常前驱、SSA 使用、区域所有权和来源均已证明的情况下恢复按原测试边求值的整数条件表达式。生成的完整类源码 MUST 能以 Java 8 重编，且 `java -Xverify:all` 运行返回值及条件求值次数 MUST 与原 class 一致。证明不完整时 MUST 原子拒绝受影响的方法，不得输出会改变值或缺少返回的可编译宣称。

#### Scenario: 嵌套布尔选择返回整数 1 或 2

- **WHEN** `nested(boolean,boolean,boolean)` 的 BCI 1/5/12 测试汇到 BCI 15/19 的两个 int 常量，再由 BCI 20 唯一返回，所有证明门闭合
- **THEN** Jarde SHALL 生成保留原物理分支次序的 `return` 条件值；原 class、固定 JADX、Jarde 的完整 Java 8 类源码 SHALL 重编并以 `java -Xverify:all` 运行 13 行一致

#### Scenario: 布尔 1/0 消费保持原门

- **WHEN** 既有短路值由 1/0 生产并用于布尔返回、字段、数组、调用或局部消费者
- **THEN** 系统 MUST 保持其已有布尔类型检查、短路简化和拒绝门，不得将整数返回路径的放宽套用到这些消费者

#### Scenario: 整数尾路径不完整

- **WHEN** 任一 producer 非直接 int 常量、phi 有额外输入或使用、consumer 不是唯一 `int ireturn`，或存在未闭合的正常/异常边、来源与预算停止
- **THEN** 系统 MUST 保留可定位物理 BCI 和未证报告，MUST NOT 发表不完整的嵌套条件值

### Requirement: Proved nested loop exit paths remain in their Java body

系统 SHALL 恢复能够完整证明归属的嵌套循环退出路径，使其前缀、内层循环、早返回与准确break保持原class的执行位置、次数和目标。退出路径即使不走本循环回边，也 MUST 不被截成空分支后作为完整结构发布；无法证明时 MUST 保留准确拒绝和完整物理来源。

#### Scenario: A nested loop ends by breaking its containing loop

- **WHEN** 一个循环正文分支通过独占前缀进入内层循环，内层正常结束后通过独占跳转退出本循环，且该路径的全部入口、出口和所有者均可证明
- **THEN** 系统 SHALL 输出完整内层循环及指向正确包含循环的break；原固定TestNestedLoops4对应完整源码重编运行同原返回12，外层条件后的语句只执行其原有次数，不丢弃退出分支或重复正文

#### Scenario: The nested body returns before reaching its break

- **WHEN** 内层循环的一条独占比较分支终止方法，而其他路径保持循环或到达准确break
- **THEN** 输出 SHALL 保留该return及其准确求值点；可到达该分支的受控真实输入重编执行与原class一致，不能以固定方法中未运行到该分支的正常结果替代验收

#### Scenario: A prefixed loop arm meets an enclosing condition

- **WHEN** 外层条件的一臂直接到达join，另一臂含独占前缀和上述完整循环，所有正常出口都到达同一join，其他已证明路径终止方法
- **THEN** 系统 SHALL 完整呈现该条件臂，并将join及其后续语句放在条件之外一次；循环或return路径不得被当作空臂，也不得在两个位置认领同一物理块

#### Scenario: Evidence and complete source describe every physical instruction

- **WHEN** 同一冻结输入以default/all恢复并输出完整类源码
- **THEN** 两配置 SHALL 保持正文与源码映射一致，每条物理指令含正确owner/name/descriptor与合法UTF8来源范围，循环gateway/回边/return均可追溯；完整类原样双JDK重编运行同原，不以局部片段或原class运行代替生成源码验收

#### Scenario: A side path has an unproved entry or exit

- **WHEN** 退出路径有额外正常或异常入口、额外未知出口、不可约或跨路径嵌套、共享return/gateway、错误break目标或重复所有者
- **THEN** 系统 MUST 拒绝新增结构准入，保留完整相关物理范围与准确原因；不能仅扩大可达scope、改变自然环集合或忽略额外边获得Structured结果

#### Scenario: The nested exit proof is stopped

- **WHEN** 退出路径证明或其正文/外层接续消费触发预算或取消
- **THEN** 系统 SHALL 返回准确Stop及其位置与用量，MUST 不发布半个正文、来源映射或未完成循环所有权；失败候选不得改变同请求后续拒绝结果

### Requirement: 可证非空绑定接收者的 lambda 适配

当方法引用站点的绑定接收者捕获值满足：其 SSA 定义是分配指令（可证非空），且捕获点之后该局部槽无进一步 store（值捕获与槽捕获等价）时，系统 SHALL 按 lambda 适配呈现该站点并保持方法行为完整。

#### Scenario: ifPresent 绑定接收者主锚
- **WHEN** 输入为固定锚（`StringBuilder sb = new StringBuilder(); o.ifPresent(sb::append)` 形，`javac --release 8`）的 class 并恢复
- **THEN** 调用语句 SHALL 完整呈现且剥离编译后 `-Xverify:all` 输出与原 class 一致（`[S]` 形）

#### Scenario: 可空接收者仍拒
- **WHEN** 绑定接收者是参数读或字段读（定义非分配）
- **THEN** 拒绝文本 SHALL 逐字保持（"adapting this bound receiver would move its null failure from functional-value creation to invocation"）

#### Scenario: 捕获后重写仍拒
- **WHEN** 捕获点之后该局部槽被重写
- **THEN** 拒绝 SHALL 保持，不得产出与源捕获值语义不同的文本

#### Scenario: 既有绑定拒绝形零回退
- **WHEN** 输入为 `recover-typed-functional-method-references` 冻结的绑定实例拒绝锚
- **THEN** 渲染 SHALL 逐字节不变

### Requirement: 准确证明的 Java 8 包注解源文件

系统 SHALL 将完整证明为 Java 8 标准 `package-info` 物理类的源级结果写成包注解与包声明，且 SHALL 保留原物理类的身份、事实和来源。系统 MUST NOT 为该源文件写出 `interface package-info` 或其他虚构类型声明。

#### Scenario: 运行时可见包注解
- **WHEN** `p/package-info.class` 的 Java 8.0 类名、合法非空包名、标准标志、无接口/字段/方法、唯一 `RuntimeVisibleAnnotations` 中的空 `java.lang.Deprecated` 注解及其来源均获准确证明
- **THEN** 完整源码中的 `p/package-info.java` 在 `package p;` 之前写出原包注解，不含类型声明，并与同组源码一起通过 Java 8 重编；运行时读取包注解所得值与原 class 一致

#### Scenario: 证据不完整或非标准形状
- **WHEN** 类名、包名、类头、成员表、包注解、来源或执行预算中的任一必需证据不完整，或物理类有不支持的成员、接口、标志或类版本
- **THEN** 系统 SHALL 拒绝包声明投影，不得以简单名或空成员猜测，并 SHALL 在物理结果中保留可见事实及拒绝原因

首切片仅支持唯一空 `java.lang.Deprecated` 运行时可见注解；`RuntimeInvisibleAnnotations`、其他注解、多个注解和包括 `SourceFile` 在内的其他类属性均 SHALL 拒绝。该边界避免把未知 `@Target` 或 retention 信息猜作合法包注解，也避免把不可见注解改成运行时可见。

#### Scenario: 整体输出与来源
- **WHEN** 同一容器中同时包含包信息类和使用包注解的普通类
- **THEN** 系统 SHALL 对包信息类原子发布完整源文件，包注解与包声明的来源 SHALL 可追溯至原类及其注解，且同组普通类不因包信息投影改变语义

### Requirement: Proven ordinary Java 8 enum constants across arities

系统 SHALL 在所选 Java 8 物理枚举类的常量、隐式构造、值数组、标准辅助方法和其余成员使用关系均完整且一致时，将零个或多个普通常量呈现为合法 Java 枚举源码；该源码与必要的独立依赖在 `javac --release 8` 下 MUST 能重编，执行效果 MUST 与原 class 一致。系统 MUST 保留各物理字段、方法及其原始恢复结果和来源；只有整组证明通过才能在类源码中省去编译器脚手架。证据不全、预算停止或额外使用未证明时 MUST 保留物理呈现，不得只隐藏其中一部分。

#### Scenario: Empty enum with no user members

- **WHEN** 一个 Java 8 枚举声明零个常量，且隐式构造、零长值数组与标准辅助方法得到完整证明
- **THEN** 类源码 MUST 写成可编译的空枚举，不得把 `$VALUES`、隐式构造器或 `$values()` 当作用户声明；`values().length` MUST 与原 class 同为零

#### Scenario: Empty enum with a user method

- **WHEN** 上述零常量证明成立，类另有完整可呈现的用户方法
- **THEN** 类源码 MUST 在用户方法之前保留 Java 语法所需的空常量列表分隔，并保留该方法行为

#### Scenario: One or four plain constants

- **WHEN** 所选物理枚举分别有一个或四个普通常量，每个 name、ordinal、构造与字段写入一一对应，隐式无源参数构造器无用户效果
- **THEN** 类源码 MUST 按物理常量顺序写出恰好相同数量的常量；`values()` 顺序、`valueOf()`、身份及可观察结果 MUST 与原 class 一致

#### Scenario: Existing two-constant projection remains valid

- **WHEN** 输入满足已证明的两常量带源整数参数枚举或两常量匿名常量体模式
- **THEN** 本要求 MUST NOT 改变其已验收的常量参数、正文、用户初始化、物理报告和拒绝边界

#### Scenario: Hidden member has another physical use

- **WHEN** 某个未被本次投影消隐的物理方法额外读取拟隐藏的值数组、常量字段、构造器或标准辅助方法，或相关 Code/引用无法完整核对
- **THEN** 类源码 MUST NOT 发布部分枚举投影；公开物理成员结果和拒绝事实 MUST 仍可查询

#### Scenario: Stopped or ambiguous proof

- **WHEN** 类表、方法体、唯一引用关系或源码发射因预算、取消或歧义不能完成
- **THEN** 本次请求 MUST NOT 把未证的编译器成员隐藏成可编译枚举假象，也 MUST NOT 发布半个常量列表

### Requirement: 已证静态直接返回方法保留局部泛型异常

对于 Java 8 类中已完整证明为静态参数直接返回的泛型方法，若异常后缀引用其方法自身声明、可完整拼写并与物理异常逐位置擦除一致的类型变量，系统 SHALL 在完整类源码中同时保留方法类型参数、参数/返回类型变量及 `throws` 类型变量。若上述任一来源、正文类型关系或 Java 源调用绑定未被证明，系统 MUST 局部保留物理成员及可核对的拒绝理由，不得只发布部分泛型方法头。预算耗尽或取消 MUST 继续按操作停止契约处理。

#### Scenario: 直接返回与局部异常变量
- **WHEN** 顶层非泛型 Object 直接子类的 `public static <T, X extends Exception> T echo(T value) throws X { return value; }` 有完整的签名、擦除、正文与调用绑定证明
- **THEN** 完整类源码同时包含 `T` 参数/返回和 `throws X`，重编后的反射仍显示两个方法类型参数、返回 `T`、异常 `X`，显式指定 `String, RuntimeException` 的调用方能在 Java 8 下编译并运行

#### Scenario: 无调试表
- **WHEN** 上述方法分别以 `-g` 和 `-g:none` 编译
- **THEN** 两份完整类源码都保留方法局部泛型异常和等价反射/调用语义，不依赖参数名调试表

#### Scenario: 返回变量也用于异常
- **WHEN** 已证方法为 `<T extends Exception> T echo(T value) throws T { return value; }`，同一个局部类型变量同时占据参数、返回及异常位置
- **THEN** 系统 SHALL 完整保留这三个 `T` 位置及其方法类型参数，重编后的泛型反射与 Java 8 显式类型调用仍与原类一致

#### Scenario: 签名异常证据不足
- **WHEN** 方法异常变量未绑定、异常类型界无法证明为可用异常、签名异常擦除与物理 `Exceptions` 不同，或异常后缀超出已支持的源级形状
- **THEN** 系统 MUST 保留该方法物理声明并给出局部拒绝，不得输出错误的 `throws X` 或一半泛型头

#### Scenario: 正文或绑定证据不足
- **WHEN** 返回值不是已证参数直接来源，正文有未覆盖的副作用，或类层级/本类调用令源级绑定无法证明
- **THEN** 系统 MUST 局部回退物理声明并说明拒绝；本项不宣称整个回退类在存在泛型调用时一定可重编

#### Scenario: 原子停止
- **WHEN** 完整方法头在预算或取消前无法构造并交付
- **THEN** 操作 MUST 返回对应停止状态，已交付文本不得出现部分类型参数、参数/返回或异常变量投影

### Requirement: Bounded enum constant bodies with one String argument

在 Java 8 RuntimeProfile 下，系统 SHALL 仅在完整证据证明一个枚举恰有两个有序匿名常量体、每个常量只带一个可无损拼写的 ASCII 字符串字面量源实参、且两体与枚举共享构造关系等前提时；若枚举的 `ACC_ABSTRACT` 需要由接口方法实现解释，则仅当恰有一个直接接口、该接口恰有一个 `public abstract` 方法且两个常量体都精确实现该方法时，输出可用 `javac --release 8` 重编的常量体声明。呈现后的完整源码 SHALL 保持常量顺序、`name()`、`ordinal()`、常量实参、覆写分派和可观察构造副作用；不得把物理子类或访问桥当成源级构造参数。证据、依赖执行或预算不完整时 MUST 拒绝该联合投影、保留原始物理事实与来源，并且不得将结果标为已结构化恢复。

#### Scenario: Two String-argument constant bodies are recovered

- **WHEN** Java 8 enum 输入满足本切片的完整双常量、可无损拼写的 ASCII 字面量、构造转发、匿名体和预算前提
- **THEN** 完整呈现源码 MUST 能在 `javac --release 8` 下编译并通过 `java -Xverify:all`，且原版与重编运行在常量名、序号、字符串值和覆写行为上相同

#### Scenario: An uncertain constant bridge or argument is rejected

- **WHEN** 任一常量实参不是已知 ASCII 字符串字面量，构造桥未精确转发原 name/ordinal，常量/匿名体关系不唯一，抽象接口契约超出唯一直接接口/唯一抽象方法形态，或类事实、执行范围、预算不完整
- **THEN** 系统 MUST 拒绝双常量体投影并保留相关物理成员、字节码与 origin；MUST NOT 隐去 bridge 或猜测实参以输出看似完整的 Java enum

#### Scenario: Adjacent enum shapes remain outside this slice

- **WHEN** 输入没有匿名常量体、常量数量不同、使用多个/非 String 源参数、使用非 ASCII 字面量、构造实参为非字面量表达式，或包含捕获/未证明的构造链
- **THEN** 本要求 MUST NOT 授权该输入进入此证明切片；其它已有或后续要求分别决定是否可恢复

### Requirement: 经证明的 switch 续接

Java 8 反编译恢复 MUST 仅在控制流边和物理 block 归属足以证明续接及其结果路径时输出 switch 续接。证明无法闭合时 MUST 保守拒绝。输出 MUST 保留 block 的唯一归属、终端行为、源码来源位置，以及请求实际产生的预算/Stop 结果。

#### Scenario: 已证明的 switch 后接外层直线路径

- **WHEN** 一个外层控制结构 arm 中的 switch 已完整证明，其内部汇合点之后有一段非空直线路径，并到达外层 arm 的边界
- **AND** 完整控制流边及 block 归属证明汇合点和后续路径没有外部入口、非普通控制流边、重叠或未归属 block
- **THEN** recovery 在外层 arm 中先输出 switch 再输出后续路径，该路径只出现一次，内部汇合点不属于任何 case body，且每条 statement 保留物理源码来源位置
- **AND** switch break、fallthrough 和外层 branch 保留已有的准确 target 与最近作用域约束

#### Scenario: 外层直线续接候选不属于有界直线路径

- **WHEN** 本片外层直线续接候选在 switch 汇合点之后发生分支、循环、进入另一 switch、越过外层边界、存在外部 predecessor、包含非普通控制流边，或 walk 新访问的 block 集合与物理 region 不相符
- **THEN** recovery 拒绝外层结构，且不重复、丢弃或部分消费 blocks

#### Scenario: 直接 case target 是有限无环路径的唯一共享续接

- **WHEN** 多条 switch arm 路径汇合到同一个直接 case target，且该 target 是唯一满足续接与归属条件的直接 case target；每条路径均有限且无环，最终到达该 block 或物理 Return/Throw terminal
- **AND** 至少一条 arm 路径到达该共享 block；其完整控制流入边均为互异的普通边，来源恰为 switch dispatch 和已证明的 arm 路径；并且至少一条 arm 路径以物理 Return/Throw terminal 结束
- **AND** 内部 branch 均为已证明的比较分支，arm 路径各自闭合且彼此不重叠，共享 block 的入边只来自 dispatch 和已证明的 arm 路径
- **THEN** recovery 可以将该 block 作为 switch 的汇合点，terminal return/throw 保留在原 arm 路径中，共享续接在所有 arms 外只输出一次

#### Scenario: 共享续接的归属存在歧义或不完整

- **WHEN** 不存在满足完整路径条件的唯一共享续接 block，或 arm 包含 cycle、nested switch、unknown terminal、非普通控制流边、未证明的 case-entry crossing、外部 incoming edge，或非汇合点 block 的归属重叠
- **THEN** switch 按既有拒绝/coverage 契约保守拒绝；recovery MUST NOT 输出归属不确定的共享续接

#### Scenario: 预算或取消导致续接处理停止

- **WHEN** 现有请求预算或 cancellation 在 node、edge、predecessor、candidate 或后续路径处理时停止工作
- **THEN** recovery 在该工作实际停止的位置返回既有 Stop outcome（汇合点发现使用 dispatch 位置，后续路径处理使用实际 `next`/continuation 位置），保留真实 usage、Stop reason 和 dimension，并且不发布部分 text 或 source map

### Requirement: Proved source-level varargs invocation

系统 SHALL 仅在物理调用目标、其可变参数声明、末参数组的完整内联初始化以及展开后的 Java 重载绑定均已证明时，把该数组写作展开的调用实参。输出 MUST 保留原有求值顺序、次数、异常行为及每个原始指令的来源。证据不完整时 MUST 保留显式数组实参，不得凭方法名或数组形状推断可变参数。

#### Scenario: Inline array to a unique varargs target

- **WHEN** 调用目标唯一且声明带 `ACC_VARARGS`，末参为数组，调用末参是完整闭合的直接数组初始化，并且展开形式仍选中准确的目标签名
- **THEN** 源码将末参元素按顺序写成独立调用实参，Java 8 重编运行与原 class 的值、效果和异常顺序一致，物理数组及元素写入的来源仍可追踪

#### Scenario: Ordinary array target or explicit array value

- **WHEN** 目标不带 `ACC_VARARGS`、末参并非数组，或调用传入的是局部/参数持有的数组
- **THEN** 源码 MUST 保留一个数组实参及目标的物理声明语义

#### Scenario: Binding or element ambiguity

- **WHEN** 目标解析不唯一、可见的同名重载可能截获展开形式，或单元素 `null`/数组可能被 Java 当作整个可变参数数组
- **THEN** 源码 MUST 保留显式数组调用；预算/取消使所需事实未完成时 MUST 不发布部分展开

#### Scenario: Cross-check against JADX

- **WHEN** 使用与 JADX `TestVarArg` 相同的简单正例和普通 `int[]` 负例构造 Java 8 class
- **THEN** 原源码、JADX、Jarde 的正例调用均可重编，Jarde 负例保留 `new int[]{...}`，运行行为与原 class 一致

### Requirement: 限定 super 默认方法调用可呈现

系统 SHALL 在 invokespecial InterfaceMethod 的限定符接口为调用类快照 header 的直接超接口、且目标方法在该接口成员表为非 abstract 非 static 实例方法时，按 `X.super.m(args)` 呈现该调用；菱形多限定各自独立证明。普通 super/this 调用、静态接口方法与抽象限定 SHALL 保持既有行为；限定符非直接接口、目标 abstract 或接口不在快照内 SHALL 保持既有拒绝。

#### Scenario: 菱形调解恢复

- **WHEN** `A.super.name() + B.super.name()`（Diamond implements A, B）家族三方 Java 8 重编运行
- **THEN** 限定调用完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 直接性与负例不变

- **WHEN** 限定符经 extends 间接继承、目标为 abstract，或普通 super/this 调用
- **THEN** 前两者保持既有拒绝；后者与本变更前逐字一致

### Requirement: Class source preserves provable qualified type-use annotations

类源码 SHALL 将字段类型、方法返回类型与形参类型的运行时可见及不可见类型注解，和相同位置的声明注解分开呈现。只有目标、类型路径、形参位置、注解类型和值及 Java 源放置位置均有完整证据时，才 SHALL 写出该类型使用；写出的源码 MUST 保持原有类型注解的可见性、目标、形参位置与值，MUST NOT 因类型注解新增声明注解。无法忠实拼写的类型使用 SHALL 保留原属性归属并给出明确拒绝，不得静默省略或输出半条注解；受损读取、预算拒绝或取消 MUST 保留真实执行停止。

#### Scenario: Field type annotation has a distinct source position

- **WHEN** 字段的简单限定引用类型有路径为空、目标为 `FIELD` 的可拼写运行时类型注解，且与声明注解无冲突
- **THEN** 字段的完整类源码 SHALL 在类型名内部的位置拼写该注解；重编译后字段 `AnnotatedType` 的注解类型和值与原 class 相同，而字段声明注解集合不增加

#### Scenario: Return and parameter types retain separate targets

- **WHEN** 方法返回类型和一个形参类型各有路径为空、分别为 `METHOD_RETURN` 和 `METHOD_FORMAL_PARAMETER` 的可拼写注解
- **THEN** 源码 SHALL 在各自的类型内部拼写，重编译后的返回类型及该 descriptor 参数位置的 `AnnotatedType` 注解与原 class 相同；`long`/`double` 的 JVM slot 宽度 MUST NOT 改变形参目标位置

#### Scenario: Runtime-invisible type annotation

- **WHEN** 上述可拼写位置的原属性为 `RuntimeInvisibleTypeAnnotations`
- **THEN** 重编译 class 的同一类型目标保留注解类型和值及运行时不可见性，结果 MUST NOT 声称它可由运行时反射读取

#### Scenario: Source position cannot prove type-only meaning

- **WHEN** 注解位于基本类型、无可用限定内部位置的单段引用名、数组层级或非空类型路径，或者同位置声明与类型注解的拼写可能制造重复或改变归属
- **THEN** 该类型使用 SHALL 明确拒绝并保留原目标、路径和值；MUST NOT 把类型注解写成普通声明前缀，也 MUST NOT 猜测外部注解类型的 `@Target`

#### Scenario: Invalid or unsupported type-annotation content

- **WHEN** 类型注解属性的结构或长度损坏、目标与承载位置矛盾、形参目标越过 descriptor 参数个数，或者注解的一项无法作为 Java 8 源码忠实拼写
- **THEN** 结构/读取失败 SHALL 给出相应停止，语义不可拼写 SHALL 逐条拒绝；已读取的原始属性壳和其它独立、可证明的注解仍可对照，MUST NOT 用空列表伪装完整成功

### Requirement: raw receiver 的字段选择类型

系统 SHALL 在同类实例字段泛型声明投影时，按实际发射 receiver 的源类型验证每个写入访问点：已证明 raw receiver 的非继承实例字段选择字段声明的擦除类型，this 或参数化 receiver 保持其泛型写入规则。系统 MUST NOT 以值的 SSA 起源、物理描述符相同、被拒绝的 Signature 或另一个方法的泛型头替代实际 receiver 源类型证明。无法证明新路径时 SHALL 保留既有可靠结果与明确拒绝，而非添加推测 cast 或改写方法泛型 API。

#### Scenario: raw formal 的实例字段写入
- **WHEN** 泛型类字段声明为 T、T[] 或带上界 T，同类完整方法通过实际发布为 raw 类类型的参数写入该字段，且每个写入值可赋给该访问点的字段擦除类型
- **THEN** 字段 Signature SHALL 发布，完整类 SHALL 重编并保持 JVM 写读行为与字段泛型反射；static 方法 slot 0 SHALL 按参数处理，宽参数槽位 SHALL 按物理参数顺序处理

#### Scenario: 输出中保留的 raw local
- **WHEN** 完整正文实际声明 raw local 并通过该 local 写入同类实例字段，局部声明与使用点源类型可唯一证明且所有写入值合法
- **THEN** 字段 Signature SHALL 发布；SHALL 覆盖从 raw formal 保留的 local，不因仅支持直接参数而丢弃此闭合场景

#### Scenario: 被折成 this 的别名
- **WHEN** 原始 raw local 别名被实际输出折叠成 this，且 Object 写入值不能赋给字段泛型 T
- **THEN** 字段 SHALL 保持擦除与拒绝；SHALL 保持整类可编译及行为，不得使用原始 raw local 或 SSA 值起源放行

#### Scenario: 实际拒绝的方法 Signature
- **WHEN** 写者物理 Signature 声明参数化 receiver 或 method T，但该方法头未发布该 Signature，实际输出 raw receiver，或者另一个 native 方法发布了相似参数类型
- **THEN** 写者 SHALL 仅按自己实际发布的参数类型判断 raw 选择；合法 raw 写入 SHALL 可保留字段 Signature，但 SHALL 不宣称该写者泛型 API 已恢复或借用 sibling 的泛型事实

#### Scenario: this 与不同 binder 保留原有边界
- **WHEN** receiver 是 this，或实际发布的参数化 receiver，而 RHS 是 Object、不同 class/method binder 或未证明值
- **THEN** 系统 SHALL 继续使用原有泛型写证明，不能因字段擦除相同而放行；已有合法 T 写入及已验收构造初始化 SHALL 保持恢复

#### Scenario: 所有访问点与字段身份
- **WHEN** 使用清单不完整、存在未证明写者、字段 owner/name/descriptor 不一致、同名物理字段歧义、继承字段或读消费者不能表达投影类型
- **THEN** 新 raw 路径 SHALL 不绕过既有字段整体拒绝；一个 raw 安全写位不能覆盖另一不安全写位，static 字段 SHALL 不被 raw 实例字段规则擦除

#### Scenario: 预算取消与原子发布
- **WHEN** receiver 事实扫描、源类型适配或字段提交遇到预算/取消
- **THEN** 系统 SHALL 传播既有停止状态并保持成员原子发布，不能以事实缺失或预算拒绝冒充安全成功

#### Scenario: 四腿独立对照
- **WHEN** 对冻结族在真实 JDK8/23 与 debug/no-debug 下验收
- **THEN** 原类、JADX、基线与候选 SHALL 分别完整重编与执行，失败全文 SHALL 保留；候选 classpath SHALL 不包含原 class/jar，泛型反射 SHALL 区分 GenericDeclaration 身份，CLI 返回码或非空文本 SHALL 不替代正确性验收

### Requirement: 相等比较结果直接作 boolean 调用实参可呈现

系统 SHALL 在调用实参的值由 `if_acmpXX`/`if_icmpXX` 比较双臂（iconst_1/iconst_0 汇合）产生且形参为 boolean 时，以 `a == b` / `a != b` 比较表达式呈现该实参。既有布尔位（赋值/return/条件）证明与非比较来源的 0/1 int SHALL 零变化或保持拒绝。

#### Scenario: 引用相等实参恢复

- **WHEN** `b.append(t == t.intern())` 形态三方 Java 8 重编运行
- **THEN** 语句完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 边界不变

- **WHEN** 输入为既有布尔位形态或非比较来源的 0/1
- **THEN** 输出与本变更前逐字一致

### Requirement: 无界wildcard数组返回声明 SHALL 使用同次完整正文证明

对无形式参数、完整单return数组创建正文，系统 SHALL 在原始Signature具有可具体化的全无界wildcard叶类型且数组rank/擦除与实际创建完全一致时保留参数化返回声明。系统 MUST 保留原始数组创建、initializer、调用/构造/写入次序和次数、物理来源；声明投影 SHALL NOT 改写正文以制造兼容。

#### Scenario: 完整集合二维数组

- **WHEN** 原始方法返回`Collection<?>[][]`，正文完整创建实际`Collection[][]`，元素是已证明兼容的`ArrayList[]`与`HashSet[]`，无形式参数
- **THEN** 输出完整泛型返回声明，无该Signature拒绝标记；所有原始成员的全部生成源码在两真实JDK隔离重编并验证运行，exit/stdout/stderr与原始家族一致

#### Scenario: 非可具体化或类型不符

- **WHEN** 原始Signature含具体类型实参、有界wildcard、类型变量、不同rank/叶擦除，或存在本片未证明的泛型形式参数/throws
- **THEN** 不凭数组擦除兼容猜测泛型声明，保留明确拒绝；正文、物理Signature和原始成员不被删除

#### Scenario: 缺失完整返回证明

- **WHEN** 数组创建并非完整单return正文，SSA/物理return或来源不同，initializer拒绝、额外效果未闭合或计划停止
- **THEN** 不生成成功参数化声明，不借相同文本、别的方法或局部结构记录代替同次完整证明

#### Scenario: 预算和取消

- **WHEN** 本次返回候选证明或声明投影受共享预算/取消中止
- **THEN** 保留实际停止原因/位置，不发布半份泛型声明；不把擦除声明或完整运行结果计为泛型恢复成功

### Requirement: do-while(false) 体内的 return 可恢复且引注失败闭合

系统 SHALL 在 do-while(false) 降低体的语句集（含条件 return 与 break 出边）自洽时，将该区域按 `do { … } while (false);` 呈现。当区域证明失败且引注区包含控制流改变出边（return/throw/break/continue 的目标不在已证呈现内）时，系统 SHALL 整方法拒绝——不得产出剥离引注后仍可编译的部分体。既有 do-while、双跳转与普通 return 形态 SHALL 逐字不变。

#### Scenario: 静默错编消除

- **WHEN** `while (…) { i++; do { if (i%3==0) break; if (i>7) return "early"; } while(false); }` 三方 Java 8 重编运行
- **THEN** do-while 与 return 完整呈现且运行输出 `early` 与原类一致；或证明失败时整方法拒绝——任何情况下不得出现"可编译且行为不同"

#### Scenario: 既有形态不变

- **WHEN** 输入为普通 do-while、双跳转循环或 for/if 内 return
- **THEN** 输出与本变更前逐字一致

### Requirement: return 穿副作用 finally 的等价恢复

当 Java 8 方法的 try 块经 return 出口且其 finally 落穿并携带副作用时，系统 SHALL 只在 return 表达式求值次序（恰一次、先于 finally 副作用）与副作用次序全部可证时，以 temp 绑定或路径复制等价形式恢复，重编运行后与原 class 行为一致。

#### Scenario: 求值序判别锚
- **WHEN** 输入为固定 `FO`（`try{return bump();}finally{i=100;}`）Java 8 class 并恢复、重编、运行
- **THEN** 输出 SHALL 为 `1/100`（return 表达式先求值一次，finally 副作用后执行），完整类通过 `javac --release 8` 与 `java -Xverify:all`

#### Scenario: 位置锚点
- **WHEN** 输入为固定 `FY`（noCall/loopless）与 `FX.finReturn` Java 8 class 并恢复、重编、运行
- **THEN** 三锚 SHALL 恢复且行为与原一致（`3000/107/3000` 形）

#### Scenario: 对照零回退
- **WHEN** 输入为空 finally return（emptyFin）、continue/break 穿副作用 finally（finContinue/finBreak）与 finally 返回值形
- **THEN** 已证明的行为、求值与副作用顺序、物理来源及拒绝边界 SHALL 保持；continue/break本次授权恢复可删除旧fallback，前一CallReturn版本至当前产品的28个非目标方法记录文本 SHALL 逐字不变；后续变更 SHALL 以当前产品30afa的完整输出为对照基线，未证明的finally返回值形 MUST 保留可定位拒绝，不得把相同fallback称为成功恢复

#### Scenario: 不可证明时维持拒绝
- **WHEN** 多 return 出口竞争同一 finally、finally 自含非局部出口、或求值序不可证（副作用与 return 表达式交织）
- **THEN** 系统 MUST 保持整方法响亮拒绝与可定位诊断

#### Scenario: 相邻的 try 分支抛错与嵌套落穿清理
- **WHEN** 恢复固定EX.finThrow的分支try抛错/返回形，或EX.nestedFin的算术返回/嵌套落穿finally形，使用各自冻结的独立完整Java 8输入类进行源码重编和运行
- **THEN** 完整生成源码 SHALL 原样通过真实javac8及javac23的Java8目标编译，正常返回、try抛错、内外清理抛错的有界对照 SHALL 保持返回快照、异常对象身份、清理次数与副作用顺序，所有物理方法/指令来源 MUST 保留；原完整EX含其它未证明形时 MUST 保留其实际红项与所有方法，不得删方法或修文本制造整类成功

### Requirement: Recover a proved return through nested finally cleanup

引擎 SHALL 仅在 Facts/SSA/effects 证明返回值在 cleanup 前已计算并保存、所有 cleanup 操作与出口恰好归属一次、每条物理异常清理路径都保留异常身份与 Java finally 覆盖顺序时，呈现有界的嵌套 `try/finally` 清理。

#### Scenario: 正常嵌套清理后保留返回值

- **WHEN** 支持的方法计算 `10 / n`，且两个嵌套清理调用都正常完成
- **THEN** 恢复的方法 SHALL 只求值一次返回表达式，按顺序各执行一次 `in`、`out`，并返回先前保存的整数

#### Scenario: 成功清理后保留除法异常

- **WHEN** 整数除零抛错且两个嵌套清理调用都正常完成
- **THEN** 两个调用 SHALL 各执行一次，并重新抛出同一个原始算术异常值

#### Scenario: 内层清理异常仍执行外层清理

- **WHEN** `in` 在 pending return 或算术异常期间抛出已知 RuntimeException 或 Error
- **THEN** `out` SHALL 仍执行一次；若 `out` 正常完成，则逃逸的是 `in` 异常

#### Scenario: 外层清理异常覆盖待完成操作

- **WHEN** `out` 在待返回、算术异常或 `in` 异常期间抛错
- **THEN** 逃逸的 SHALL 是确切的 `out` 异常对象

#### Scenario: 完整完成矩阵一致

- **WHEN** 独立目标以 `n=非零/零` 调用，且 `in`、`out` 分别配置为无异常、RuntimeException 或 Error
- **THEN** 每个 `n` 的九种组合 SHALL 均保留正确返回或逃逸完成，注入异常的对象 identity 正确，且恰好按顺序执行一次 `in` 和 `out`

#### Scenario: 缺少证明或超出有界形状时保留拒绝

- **WHEN** 无法证明 handler edge、throw effect、值身份、cleanup 顺序、block ownership 或嵌套 Region，分析因 budget/cancellation/deadline 停止，或输入包含 finally 内显式 return/throw、helper-based primary-exception、无 return 路径的纯异常完成
- **THEN** 引擎 SHALL 保留现有 fallback/refusal，MUST NOT 声称恢复了 nested-finally 或推广为任意 catch-all 表

### Requirement: Proved returned int array compound assignment

系统 SHALL 在原始int行数组/下标与RHS、dup2和后续dup_x2的准确身份、旧值读取/int加法、写回及紧邻int返回消费全部闭合时恢复返回更新后值的数组复合赋值。输出 MUST 保留一次求值、异常顺序、原行对象和新值语义及全部相关物理来源。未闭合、停止或取消 MUST 不发布局部表达式或认领部分写入范围。

#### Scenario: Scalar and rank-descended return values

- **WHEN** 一维/二维/三维int数组元素按同一已证明左值读加写回，新值经准确dup_x2仅供store和紧邻ireturn
- **THEN** 完整成员和类恢复成可编译Java，写回及返回值都与原程序一致，既有语句更新和postfix旧值结果不回退

#### Scenario: Effectful lvalue and RHS

- **WHEN** 行/index/RHS调用可观察，或外层/行数组为null、下标越界
- **THEN** 成功调用各一次且trace123，外层失败trace1、元素失败trace12，异常类别与次序及成功返回的新值保持

#### Scenario: RHS replaces the row

- **WHEN** 旧元素读后RHS把外层行替换为新行
- **THEN** 写回和返回依据原行的更新值，基线旧行17、新行100、返回17，不能再次读取外层行来选择store对象

#### Scenario: Unproved consumers and operand copies

- **WHEN** sum/row/index副本有额外用途，dup_x2类别/次序/身份或store/return消费不符，或者行/type与紧邻返回不能证明
- **THEN** 不发布该returned compound表达式，只保留其它独立已证明形式或完整拒绝及真实来源；row-Phi不因本片扩大支持

#### Scenario: Atomic publication and instruction origins

- **WHEN** 返回更新的证明/构建预算耗尽或取消，或依赖闭包失败
- **THEN** 既有停止/拒绝状态保持，不留下部分store/return认领；成功时复制、旧值读、add、写回、return与左值/RHS来源均可查询到同一真实物理方法

### Requirement: 同类泛型声明的源码绑定须由实际使用点证明

系统 SHALL 仅在已选类的泛型方法或字段 `Signature`、物理 descriptor、源码声明位置、相关正文和同类使用点均可证明时发布泛型声明。每个受影响的调用或字段访问 MUST 保持原物理成员目标、求值顺序及可观察行为；单纯存在同名常量池条目 MUST NOT 被当成实际使用证据，擦除相同也 MUST NOT 被当成 Java 源码重载绑定证明。证明不足时 SHALL 保留原物理身份与可追溯的保守输出，并说明拒绝原因。

#### Scenario: 未使用的同类常量池候选

- **WHEN** 一个类的常量池含有指向泛型声明候选的同类成员引用，但已检查的完整方法体及其它受支持使用来源均没有消费它，且声明的其余证明条件成立
- **THEN** 该条目本身不得阻止泛型声明发布；输出的泛型反射结果 SHALL 与输入类的有效 `Signature` 一致

#### Scenario: 已证明的同类方法调用

- **WHEN** 泛型方法有同类调用，且每个实际使用点的源码接收者、实参静态类型、可见候选和调用种类均证明重编后仍选择原物理目标
- **THEN** 完整类源码 SHALL 能发布该泛型方法头；Java 8 重编后的调用目标、值和泛型反射 SHALL 与原类一致，调用位置仍可追溯到原 BCI

#### Scenario: 相邻重载不能消歧

- **WHEN** 泛型声明将改变某个同类调用的源码适用性或最具体方法选择，且现有证据不能排除另一个同名重载
- **THEN** 系统 MUST 拒绝相关声明投影，保留原目标与使用点来源；不得仅凭原 `Methodref` 的 descriptor 或生成文本可编译而宣称绑定不变

#### Scenario: 已证明的同类字段读写

- **WHEN** 字段的泛型 `Signature` 与 descriptor 一致，且同类字段读取、写入及其源码值类型均证明指向同一物理字段并保持赋值合法
- **THEN** 完整类源码 SHALL 能发布该泛型字段声明，重编后的字段读写行为及字段泛型反射 SHALL 与原类一致

#### Scenario: 使用关系不完整或源码字段绑定不明

- **WHEN** 相关方法体、引用来源、源码类型或字段遮蔽关系不能完整证明
- **THEN** 系统 MUST 保留该成员的保守声明及明确诊断，不得把未检查的使用点当成不存在，也不得发布只证明了部分使用点的泛型声明

#### Scenario: 预算或取消发生在候选提交前

- **WHEN** 使用点检查或声明投影因预算、取消而停止
- **THEN** 系统 MUST 返回现有停止状态，不发布部分泛型头、部分字段声明或伪完整的绑定结论；物理成员和已取得的可靠来源事实仍按现有契约保留

### Requirement: 同类泛型调用消费位的完整源码证明

系统 SHALL 对已完成正文、声明作用域与物理擦除一致的同类普通调用，联合证明实际源码 receiver、逐个实参及结果消费，恢复可闭合的 caller 泛型声明。声明中的类型变量 MUST 保持其类或物理方法 binder 身份；仅相同名称或擦除类型 MUST NOT 作为赋值与推断依据。支持范围 SHALL 包含直接类型变量、变量数组、已验证上界、多参数及宽槽、直接方法变量代换和有限无环 relay 链。

#### Scenario: 直接参数与调用返回
- **WHEN** CallRelay<T> 的 identity(T) 返回原参数，而 relay(T) 返回该调用结果，参数未改写且所有调用及结果使用均获证明
- **THEN** 两个方法 SHALL 保留 T 参数与 T 返回类型；完整类 SHALL 重编并返回同一 marker，反射中的变量 SHALL 指向原类声明

#### Scenario: 空体与 void 转发
- **WHEN** EmptySink<T> 的 sink(T) 不使用参数，或 VoidDirect<T> 将原 T 参数转发给同类 void sink(T)，其余消费位完整可证明
- **THEN** 系统 SHALL 恢复两种 T 参数声明并保持调用次数和效果；不能以空体或 void 为由省略使用证明

#### Scenario: 数组与多参数槽
- **WHEN** 合法 relay 将 T[]、T extends Number 或多个类变量按对应位置传给同类方法，且 long/double 参数使后续槽位跨越两个物理槽
- **THEN** 系统 SHALL 保持数组维数、组件 binder、边界和每个真实参数位置，整类重编、marker/数组身份及泛型反射 SHALL 与原类一致

#### Scenario: 直接方法 binder 替换与遮蔽
- **WHEN** 已获证的 <U> U identity(U) 或 <U extends Number> U identity(U) 接收 caller 的已获证直接变量，全部相关实参与返回约束有唯一一致替换，包括 caller 的方法 T 遮蔽类 T
- **THEN** 调用 SHALL 保持推断或有证据的显式类型形态，caller 声明 SHALL 恢复；类 T、caller 方法 T 与 callee U MUST 保留独立 GenericDeclaration 身份

#### Scenario: 有限链不依赖物理声明顺序
- **WHEN** 同类多个无环 relay 依赖同一个已证明 identity，classfile 声明顺序与调用依赖顺序不同
- **THEN** 系统 SHALL 恢复完整有限调用链，并保持所有结果身份；MUST NOT 仅恢复扫描顺序碰巧先见的第一层

### Requirement: 调用与泛型声明的关联原子发布

系统 SHALL 在最终实际声明和正文上验证所有相关同类入边、实参和结果消费后，一起发布有关联的源码改变。未知、被拒绝或未完成证明的 Signature MUST NOT 冒充实际类型；不能通过一律擦除独立已证 callee 或给 Object 强转到未知 T 来掩盖恢复缺口。不能闭合的关联集合 SHALL 保留可靠的擦除表示与具体拒绝证据，不留下部分声明造成的新编译错误。

#### Scenario: 不兼容或未知 incoming caller
- **WHEN** 一个候选 relay(T) 同时有安全 caller 和无法适配的 Object caller，或者字段/独立方法变量与结果约束不相容
- **THEN** 未证明入边 MUST NOT 被忽略；相关声明和正文 SHALL 一起拒绝或获得完整类型证明，保留真实物理调用与效果，不按相同擦除合并 binder

#### Scenario: 非调用关联的既有泛型头
- **WHEN** 同一类中有与失败调用集合互不依赖且已独立获证的泛型成员
- **THEN** 该成员的合法投影 SHALL 保留；MUST NOT 一律擦除整类所有方法作为失败调用的处理方式

#### Scenario: Raw receiver 与未知代换
- **WHEN** 实际 emitted receiver 是 raw 类、保留 raw local 或发生重绑定，或者调用需要未知嵌套/wildcard/跨类泛型代换
- **THEN** 系统 SHALL 使用可证明的真实选择类型或可靠拒绝；raw receiver MUST NOT 自动视作 this/参数化 receiver，参数化 receiver MUST NOT 自动视作 raw；未知 Object 返回 MUST NOT 冒充 T

#### Scenario: 停止与不完整清单
- **WHEN** 采集、作用域代换、依赖遍历、入边验证、AST 投影或文本发布遇到预算、取消或不完整清单
- **THEN** 停止状态 SHALL 传播，相关源码提交 SHALL 原子中止，未完成 callee 类型 MUST NOT 进入后续字段证明

#### Scenario: 物理调用存在而候选清单遗漏
- **WHEN** 关联 caller 的完整物理调用事实含两个同类 invoke，而候选清单遗漏其中一个或全部，或者已提交物理调用在最终 AST 无唯一匹配节点
- **THEN** 系统 SHALL 以现有 Code/CP 清单和同次 retained AST 调用目标精确交叉核对，拒绝受影响的关联投影；无关已证成员 SHALL 保留，缺项 MUST NOT 因剩余 site 都匹配而被视作完整

### Requirement: 已恢复构造正文中的泛型调用适配

系统 SHALL 对 Object() 初始化后已完整恢复的调用结果赋值构造器，在独立证明全部参数使用、调用类型和初始化次序后恢复类变量参数。普通已结构化 catch SHALL 按真实异常边保留，不能仅因存在 EH 而丢弃可闭合的调用适配，也不能把现有直接字段构造器证据冒充调用/EH 证据。字段投影 SHALL 继续在方法声明最终发布之后独立获证。

#### Scenario: CallHold 与 ExceptionHold
- **WHEN** CallHold<T> 或 ExceptionHold<T> 在 Object() 后把 identity(v) 存到字段，前者为直线正文，后者为已结构化普通 catch，所有涉及 T 的调用与使用可闭合
- **THEN** constructor 参数 SHALL 恢复为原类 T，整类 SHALL 在四条冻结腿重编并保持 marker 和异常行为；字段仍 SHALL 依据其全部真实写入消费独立决定投影，不能把字段反射缺口误报为方法失败

#### Scenario: 初始化和异常语义不因适配改写
- **WHEN** 相同 constructor 存在调用可抛异常、catch 中字段写入或非调用副作用
- **THEN** 初始化、调用次数、写入顺序、handler 和抛出行为 SHALL 保持；this/super 委派或未证明异常区域 SHALL 保留本片之外的可靠拒绝

### Requirement: 泛型头恢复后的源码重载目标保持

系统 SHALL 依据实际源码实参类型、封闭可见重载集合和原物理 invoke 目标验证 Java 源选择。必要的转换 SHALL 仅在已证明安全、不会增加运行时类型检查且能够排除竞争目标时发射；MUST NOT 以物理 descriptor 正确替代源重载证明，MUST NOT 引入未证明的向下转型、装箱、varargs 或副作用。

#### Scenario: Intersection bound 的丢失上转型
- **WHEN** BoundOverload<T extends Number & Comparable<T>> 的 relay(T) 原物理调用为 pick(Number)，直接 pick(v) 在实际源重载集合中有歧义，而 (Number)v 是可证明的无运行时检查上转型并唯一选择原目标
- **THEN** 输出 SHALL 保留 Number 目标选择，完整类 SHALL 重编并打印 number；JADX 同例失败 SHALL 作为对照事实保留而不能作为 Jarde 的通过替代

#### Scenario: 不需要转换的唯一调用
- **WHEN** 已获证的泛型调用在实际源类型下唯一绑定到原目标
- **THEN** 系统 SHALL 保持直接调用，不添加无用 cast，也不以该成功推定其它重载集合已被证明

#### Scenario: 相关重载的未读参数声明
- **WHEN** 同一封闭 overload 集中一个成员的 Signature 明确包含 Comparable<T> 参数，完整同次 Code/SSA/effects 证明该 physical formal 未被正文读取，正文其余效果已完整恢复
- **THEN** 系统 SHALL 按该成员自身 Signature、擦除和已发布 binder scope 恢复参数声明，再独立验证调用方的完整 overload 选择；MUST NOT 把参数未写或不完整清单中的零读数当作未读证明

#### Scenario: 无法封闭的重载与来源
- **WHEN** overload 集、目标身份、AST 实参来源或实际类型不完整，或所需 cast 会增加运行时检查/改变选定目标
- **THEN** 相应投影 SHALL 可靠拒绝并指出调用位置；MUST NOT 用猜 cast 生成表面可编译但行为不同的源代码

### Requirement: 同包直接父类的非公开实例字段写入保留物理 owner

系统 SHALL 在已选中的 `B extends A`、二者同包、物理 `putfield` 精确指向 `A` 中唯一同名同描述符的 `protected` 或包可见实例字段、SSA 接收者确为 `B` 时，恢复一次写入 `A` 所拥有字段的 Java 8 源语句。子类隐藏同名字段时，源码 MUST 使用能选中 `A` 字段的接收者表达式；证据缺失时 MUST 保留原拒绝和 BCI 来源，不得把写入改绑到 `B`。

#### Scenario: 同包 protected 和包可见字段被子类隐藏
- **WHEN** `B extends A` 且两类同包，`B.set` 的两条 `putfield` 分别精确写 `A.protectedField` 与 `A.packagePrivateField`，`B` 也声明两个同名字段
- **THEN** Jarde 完整源码经 Java 8 重编和验证运行后，反射读取 `A` 的两个字段均为 true、`B` 的两个字段均为 false，且与原 class 和固定 JADX 的运行结果一致

#### Scenario: 字段身份或可访问性不成立
- **WHEN** 目标 `protected`/包可见字段的 CP owner 不是选中直接父类、name/descriptor 不匹配或声明不唯一，字段还带 static/final 标志，父子类不同包，或实际 SSA 接收者不是当前子类类型；private 字段亦不属于本项证书
- **THEN** 系统 MUST 不发出本项父字段写入证书，保留该字段指令的拒绝与 BCI 来源

#### Scenario: 既有公开字段和 private accessor 路径不回归
- **WHEN** 输入分别为已证明的直接父类 public 实例字段和唯一 Java 8 private setter accessor
- **THEN** 既有 owner cast、物理 helper 调用和完整源码的编译运行行为 SHALL 保持不变

### Requirement: TWR saved-return 声明按保存值类型拼写

系统 SHALL 在 try-with-resources 的保存返回局部声明类型可由保存值的生产者（字面量、调用结果、构造点、数组）经既有值-类型通道细化时，以细化类型拼写该声明，使 try 内 return 形态的完整类可重编。null 保存值 SHALL 保持既有拼写；细化不可得时 SHALL 回退既有拼写而不拒绝。

#### Scenario: 非 null 保存值可重编

- **WHEN** `try (T r = …) { …; return "in"; }` 的完整类以三方 Java 8 重编运行
- **THEN** 声明拼为保存值类型（如 `String local1 = "in";`），`javac --release 8` 通过，正常与异常路径 `java -Xverify:all` 与原 class 一致

#### Scenario: null 与既有输出不变

- **WHEN** 保存值为 null 或细化不可得（跨块/phi）
- **THEN** 声明拼写与本变更前逐字一致，既有钉死期望全绿

#### Scenario: saved-return 家族零回退

- **WHEN** 输入覆盖 TWR 家族与 finally 各证书的 saved-return 形态
- **THEN** 除本切片目标外输出逐字不变

### Requirement: 存局部的短路布尔值可作拼接实参呈现

系统 SHALL 在短路链的结果存入布尔局部、且该局部的消费方为拼接链的布尔（或其装箱）append 实参位时，按既有布尔呈现交付该值，方法完整恢复且可重编。直接 return 与存后 return 的既有输出 SHALL 逐字不变；值流断裂或共享消费者未证的形状 SHALL 保持既有退化与诊断。

#### Scenario: 拼接消费恢复

- **WHEN** `boolean hasA = (v & 1) != 0 && (v & 2) != 0; return hasA + ":" + f(v);` 三方 Java 8 重编运行
- **THEN** 短路赋值与拼接完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 判别链前档不变

- **WHEN** 输入为直接 return 短路链或存后 return 局部
- **THEN** 输出与本变更前逐字一致

### Requirement: 两段保护区的四出口 finally 恢复

系统 SHALL 在 Java 8 方法的两段不连续异常保护区、一个具名 catch 及其共用异常清理都得到完整证明时，输出语义等价的单个 `try`/`catch`/`finally`。系统 MUST 保持早退、正常汇合、catch 汇合和异常重抛路径的清理次数、调用目标、效果顺序、返回或异常结果。

#### Scenario: 早退和两处汇合
- **WHEN** 两段受保护正文分别可提前返回或到达正常汇合，具名 catch 到达另一汇合，四条完成路径各执行一次等价清理，异常 handler 清理后重抛原异常
- **THEN** 系统输出唯一 `finally`，在 Java 8 完整类重编并验证运行后，各路径的可观察结果与原 class 一致

#### Scenario: 命名异常和外抛异常
- **WHEN** 两段正文中的异常进入同一具名 catch 或共用异常 handler，catch 正文中的异常也进入该共用 handler
- **THEN** 系统保持具名 catch 的类型、处理顺序，以及未处理异常的原始身份和仅一次清理效果

### Requirement: 多段 finally 的完整证明和原子拒绝

系统 MUST 在异常行范围或顺序、保护段入口/出口、任一清理副本的成员/接收者/参数、清理必经性，或保存异常的重抛身份无法证明时，拒绝把物理副本折叠为一个 `finally`。系统 MUST 在预算耗尽或取消时停止且不发布部分恢复的结构。

#### Scenario: 副本目标或路径改变
- **WHEN** 早退路径调用不同清理目标，或一条分支绕过应执行的清理
- **THEN** 系统拒绝归并，且不输出声称所有完成路径共用的 `finally`

#### Scenario: 清理落入自身保护范围
- **WHEN** 异常保护范围扩到一份正常清理，使该清理抛错时再次进入共用 handler
- **THEN** 系统拒绝归并，不把可能执行两次的效果改写为一次

#### Scenario: 重抛值改变
- **WHEN** 异常 handler 重抛的值不是它保存的原异常
- **THEN** 系统拒绝把该 handler 作为原异常重抛的 `finally` 证据

#### Scenario: 预算或取消
- **WHEN** 证明、区域恢复或输出构建被预算或取消中断
- **THEN** 系统保留停止结果，不发布半份 `try`、重复认领的块或不完整来源

### Requirement: 多段 finally 的物理来源

系统 SHALL 保留恢复后的每条物理指令和异常表行的可追溯来源，并确保每个可达物理块只被一个结构拥有；折叠的清理副本 MUST 作为唯一源级 `finally` 的来源可查询。

#### Scenario: 四份副本折叠
- **WHEN** 两段保护区、具名 catch 和共用异常 handler 的四份清理获证并折叠
- **THEN** 来源图覆盖四份清理、早退返回、两处转移、handler 存储与重抛、五条异常行，而后续汇合块只被后续源码认领一次

### Requirement: 分段两行表与早返回副本的 null-lead finally 恢复

系统 SHALL 在两行同 handler 的 any 异常表（无自保护行）、`[aconst_null, astore s]` lead、受保护正文含条件流与同槽赋值、段间隙恰为"值保存 + 副本 + areturn"的早返回块、三份"`aload s` + 同目标调用"副本逐参数同形且实参槽即 s、两个保存返回（null 字面量与正文生产值）身份均被证明时，输出唯一 `try/finally`：条件正文与早返回完整呈现（`return null;` 保留为正文内语句），清理折叠为一份调用，三份副本的全部物理 BCI 均有来源映射。证明不完整时 MUST 保守拒绝，不得发布部分结构或合并两个返回。

#### Scenario: 五路径行为

- **WHEN** 固定形态类以原 class、固定 JADX Java-input、Jarde 三方 `javac --release 8` 重编并运行
- **THEN** 已缓存路径跳过读入仍清理一次并返回转换值；未缓存路径读入、写字段、清理一次；`validate()==false` 路径提前返回 null 且清理恰一次；正文抛错路径清理一次并原值重抛；清理抛错时新异常覆盖；`java -Xverify:all` 全通过且逐路径一致

#### Scenario: 证明失败的安全拒绝

- **WHEN** 间隙含额外语句、三副本不同形或实参不读 lead 槽、保存返回身份改写、lead 非 null 初始化、行表出现自保护行，或条件跳转被改写
- **THEN** 系统 MUST 拒绝唯一 finally 投影，保留可定位的物理与 SSA 证据；Test13 分段、Test5 多返回与条件/直体家族（Tf1/Tf2/Tf4）的既有行为不变

#### Scenario: 停止与来源

- **WHEN** 证明、区域构造或输出被取消或耗尽预算
- **THEN** 原子停止，无半成品；成功时 lead、条件正文、早返回块、三份副本与两个返回的全部目标 BCI SHALL 在 source map 中可查

### Requirement: A method type variable shadows the same-named class variable in a proven generic declaration

Java 8 类声明与方法声明各自拥有同名类型变量时，方法的 `Signature` 中对该名称的使用 SHALL 按最近的方法作用域解析，并以方法自己的界验证物理参数、返回及异常擦除。已支持的静态直接参数返回方法 SHALL 保留该方法变量和其界，且类声明的变量及反射签名 MUST 保持独立。缺少完整证明时 SHALL 保留物理声明与可追源拒绝，不得把方法变量解释成类变量或从调用点推断泛型。

#### Scenario: Same name with Object bounds

- **WHEN** Java 8 类 `ShadowPlain<T>` 定义静态 `<T> T echo(T value)`，方法正文已证明直接返回参数
- **THEN** Jarde 完整类源码 SHALL 同时包含类级与方法级 `T`，原始强类型调用方对其重编、执行 MUST 与原 class 相同；类/方法泛型反射声明 MUST 分别存在

#### Scenario: Method bound differs from class bound

- **WHEN** 类变量 `T` 的第一界为 `Number`，同名静态方法变量 `T` 的第一界为 `CharSequence`，物理方法参数与返回都是 `CharSequence`
- **THEN** 方法 `T` SHALL 按 `CharSequence` 擦除并呈现为 `<T extends CharSequence> T echo(T)`；强类型调用方的 Java 8 重编及运行 MUST 成功，不得因同名误用 `Number` 或退化为非泛型 `CharSequence` 方法

#### Scenario: Invalid local scope or erasure remains refused

- **WHEN** 方法作用域内部重复声明变量、引用未绑定变量、界循环，或方法变量按自身界擦除后与物理 descriptor/Exceptions 不一致
- **THEN** 该方法的泛型声明 SHALL 被拒绝并保留物理事实和诊断；不得借同名类变量掩盖错误，也不得发布未证明的强类型方法头

#### Scenario: Other scopes and stops retain their contracts

- **WHEN** 类变量与方法变量名称不同、请求只选必要或全部证据、证明期间预算耗尽或取消
- **THEN** 不同名路径 SHALL 保持现有正确结果，完整请求的源码决定 SHALL 一致，停止请求 MUST 明确未完成且不得发布半个泛型声明

### Requirement: 共享 catch-all 的具名 catch/finally 恰执行一次清理

当一个 Java 8 方法的具名 catch 行优先于 try 范围的 catch-all，具名 catch 正文另有 catch-all 行指向同一异常 handler，且两个正常出口与异常 handler 各持一份相同的无参静态 `cleanup()V` 调用时，系统 SHALL 仅在所有异常边、半开范围、返回值快照、原异常重抛和物理来源闭合后投影一份源级 `finally`。每条完成路径 MUST 与原 class 一样清理恰一次；证据不完整时 MUST 保留原物理引用和停止/拒绝状态。

#### Scenario: 正常返回与具名 catch 返回共享一次清理
- **WHEN** 最小 `handled(false)` 走正常返回，`handled(true)` 经 `IllegalArgumentException` catch 返回，二者及共用异常 handler 的副本均满足完整证书
- **THEN** Jarde 的完整 Java 8 类源码重编、`java -Xverify:all` 后，两条路径的返回文本与清理次数均与原 class 一致且清理次数各为 1；固定 JADX 正常路径的重复清理单独记录，不改变 Jarde 语义

#### Scenario: 扩围异常行或竞争副本不得折叠
- **WHEN** 任一 catch-all 覆盖自己的正常清理、异常行次序或 handler 不匹配、清理副本有额外入口或目标不等、saved return/原异常关系不闭合，或预算/取消中断
- **THEN** 系统 MUST 不发布单份 `finally`，不得省略或重复执行清理，并保留对应物理 BCI/异常行的拒绝或停止来源

#### Scenario: 既有单出口 finally 与命名 catch 不回归
- **WHEN** 输入是已受证的单正常出口 finally、普通具名 catch 或覆盖型 finally 负例
- **THEN** 既有成功或拒绝边界 SHALL 保持，不因本多出口证书扩大其声明范围

### Requirement: 共享 catch-all 的静态整数字段清理只呈现一次

系统 SHALL 在 Java 8 字节码明确证明一个具名 catch、两处正常返回和共用 catch-all 的每条完成路径都执行同一静态 `int` 字段加常量清理时，恢复可编译的 `try`/`catch`/`finally`，并使正常返回、具名 catch 返回及异常重抛的字段效果与原 class 一致。系统 MUST 为所有被折叠的物理清理副本及异常行保留可追溯来源。

#### Scenario: 三份字段增量副本完全一致
- **WHEN** 一个 Java 8 类的 try 正常返回、具名 catch 返回和共用异常 handler 各有一份相同字段、相同 `int` 常量、相同加法的清理，且每份值只供该副本的字段写回使用
- **THEN** 系统输出唯一 `finally` 字段更新、保留两个返回和具名 catch；完整类源码可重编并在正常与 catch 路径各只更新字段一次

#### Scenario: 任一副本的字段或增量不同
- **WHEN** 三份清理中的任何一份读取或写入另一字段、使用另一常量或另一算术效果
- **THEN** 系统 MUST 拒绝把三份副本合并为一个 `finally`，并保留可定位到物理字节码的诊断

#### Scenario: 异常范围或值的归属不闭合
- **WHEN** 一份清理落在会再次捕获它的保护范围内，异常行顺序或边界变化，或者清理值有额外消费者/路径入口
- **THEN** 系统 MUST 不发布部分结构化 `finally`，并保留受影响的物理来源

#### Scenario: 资源限制和取消
- **WHEN** 该候选在证明或构建期间耗尽声明的预算，或者任务被取消
- **THEN** 系统 MUST 停止且不输出部分源码或部分来源图

### Requirement: 共用正常汇合点的共享 finally 清理

系统 SHALL 在 Java 8 class 的一个具名 catch 和共用 catch-all 完整证明三份相同的当前实例布尔字段赋值，并证明 try/catch 的正常完成均在清理后进入同一个后续块时，输出唯一的 `finally` 赋值并继续恢复后续块。系统 MUST 保持原 class 在正常完成、具名 catch 和异常重抛路径上的清理效果、异常顺序和可追溯物理来源。

#### Scenario: 三份清理相同且两条正常路径汇合
- **WHEN** try 正常完成、具名 catch 正常完成和共用 catch-all 各执行一次相同的 `this.f = true`，前两条路径各经唯一 goto 汇入同一个 `return this.f`，异常 handler 保留原 throwable 重抛
- **THEN** 系统输出一个 `try`/`catch`/`finally` 和其后的 `return this.f`；完整类源码可按 Java 8 重编、通过验证，并在正常和具名 catch 路径与原 class 的返回值及字段值一致

#### Scenario: 任一清理副本的接收者、字段或值不同
- **WHEN** 三份副本中任一份改变 receiver、字段身份或写入布尔值，或清理值有额外消费者
- **THEN** 系统 MUST 拒绝把它们合并为一个 `finally`，保留带物理 BCI 的拒绝诊断，不发布部分结构化语句

#### Scenario: 异常范围或正常续接不闭合
- **WHEN** 具名或 catch-all 行的保护范围、优先顺序、handler、清理后的正常跳转或共用汇合点不能完整证明
- **THEN** 系统 MUST 保守拒绝整个共享 finally 候选，不能丢失异常路径或把后续返回吞进 `finally`

#### Scenario: 资源限制与取消
- **WHEN** 候选证明或源码构建耗尽预算，或者任务被取消
- **THEN** 系统 MUST 停止且不发布部分 `try`/`catch`/`finally` 源码或不完整来源图

### Requirement: 外层 continue 与内层循环退出共享 latch 时可证明

系统 SHALL 在满足三条 CFG 结构事实时接受循环 latch 共享：内层循环块集完全包含于外层循环体、内层循环的**每个退出都路由到**外层 latch 块（直接落在 latch 上，**或经其自身的一次 transfer（`goto`）落到 latch**）、外层 continue 边目标等于同一 latch 块；归属按边语义分派（continue 与内层退出均回外层 header）。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统判断外层 continue 与内层循环退出共享 latch 的 CFG 证明
- **THEN** 系统 MUST 满足以下全部约束：

系统 SHALL 在满足三条 CFG 结构事实时接受循环 latch 共享：内层循环块集完全包含于外层循环体、内层循环的**每个退出都路由到**外层 latch 块（直接落在 latch 上，**或经其自身的一次 transfer（`goto`）落到 latch**）、外层 continue 边目标等于同一 latch 块；归属按边语义分派（continue 与内层退出均回外层 header）。此外循环的后边 SHALL **恰好**是本形状所解释的路由（不多不少），且被重选举的 continue 臂 SHALL 是**恰一块**的 `Straight`。单层 continue、无跳转嵌套、同一循环体内双跳转与全部既有循环形态 SHALL 保持不变；内层退出**逃逸过** back edge（如带标签 `break outer`）或**分歧**（落在不经单一 transfer 到 latch 的块上）SHALL 保持既有拒绝。多层（含三层）共享 latch 若**逐层满足**上述三事实与后边闭合，SHALL 由同一机制组合恢复（不另立泛化判据）；不满足者保持既有拒绝。

#### Scenario: 双层过滤循环恢复

- **WHEN** `for (i…) { if (cond) continue; for (j…) { s += j; } }`（纯 int，无标签与带标签两形）三方 Java 8 重编
- **THEN** 双层循环与 `continue` 完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 真实业务形体恢复

- **WHEN** Map 缓存双层 for-each + 前缀过滤 `continue` + 内层 `break`（`Svc.lookup` 形）三方重编
- **THEN** 方法体完整呈现（泛型投影按既有通道如实处理），运行逐路径与原 class 一致

#### Scenario: 既有与负例不变

- **WHEN** 输入为单层 continue、无跳转嵌套循环、同体双跳转，或内层退出**不路由到**外层 latch（**逃逸**过 back edge，如带标签 `break outer`；或**分歧**——落在不经单一 transfer 到 latch 的块上）
- **THEN** 前三者保持既有呈现不变；后两者保持既有拒绝（`jre_region_loop_shape` + `jre_region_uncovered_blocks`）

### Requirement: 共享双终结返回的布尔条件

对于 Java 8 布尔返回方法中可证明的有界无环条件图，若全部正常路径只到达各自返回 `true` 或 `false` 的两个终结块，系统 SHALL 生成可重编译且与原字节码等价的 Java 返回语句。生成结果 SHALL 按真实分支极性惰性执行每项条件，保留可观察操作、异常及求值次序；每个被折叠的真实指令位置 SHALL 可在来源映射中追溯。

#### Scenario: 两组可空字段比较共享布尔返回
- **WHEN** Java 8 class 的布尔方法沿多个 `ifnonnull`、`ifeq` 和纯转接块完成两个可空字段比较，所有正常路径汇入共享的 `iconst_1; ireturn` 或 `iconst_0; ireturn` 终结块
- **THEN** 系统输出无重复物理块认领的 Java 方法，完整类以 Java 8 重编成功，null/非 null 的各路径值和调用次数与原 class 一致，所有真实 BCI 有来源

#### Scenario: 出口或类型证明不闭合
- **WHEN** 候选条件图存在第三个可达返回目标、返回值并非可证明的布尔 1/0，或方法声明并非布尔返回
- **THEN** 系统 SHALL 拒绝把该图写成布尔返回表达式，且 SHALL NOT 只提交其中一部分条件或丢弃原指令来源

#### Scenario: 图外入口或效果顺序不闭合
- **WHEN** 某个内部条件/终结块有额外入口，存在回边、不可表示的异常边、条件之间独立的可观察语句，或无法证明 taken/fallthrough 与惰性求值顺序
- **THEN** 系统 SHALL 保守拒绝折叠该图，保留字节码引用及停止/覆盖信息，而不以共享可达性猜测条件极性

#### Scenario: 预算或取消停止
- **WHEN** 图发现、证明或发射时预算耗尽或任务被取消
- **THEN** 系统 SHALL 报告相应停止状态，SHALL NOT 发布只包含部分图的 Java 返回语句或部分来源映射

### Requirement: Shift expressions preserve integral width and evaluation

系统 SHALL 恢复已有可接受区域内且操作数证据足够的 int/long 左移、带符号右移和无符号右移表达式，保持左值决定的结果宽度、距离语义、表达式分组以及左右各一次求值。系统 MUST NOT 将移位等同普通二元数值提升，或对不能表达的操作数输出貌似完整的 Java 正文。

#### Scenario: Signed values and extreme distances retain their results

- **WHEN** int/long 移位的左值含负数、零、极值，距离含负数、31、32、63、64 和超宽值
- **THEN** 完整恢复类 SHALL 可原样重编译，三种移位的实际执行结果与原 class 相同

#### Scenario: Narrow operands and nesting retain source types

- **WHEN** byte/short/char 左值参与已支持的移位，结果经过嵌套移位、算术、局部保存、实参或条件消费
- **THEN** 恢复正文 SHALL 使用左值独立提升得到的类型并保留原分组，不因右侧类型改变结果宽度或选错调用目标

#### Scenario: Operand effects occur once and in order

- **WHEN** 左右值由调用或其它已接受的效果表达式产生，包括任一侧抛错或生产值跨过独立语句的已支持形状
- **THEN** 恢复正文 SHALL 保持左右求值顺序、次数与异常优先级，左侧抛错后不执行右侧，不能在消费者处重新计算已产生的值

#### Scenario: Unspellable operands remain an explicit boundary

- **WHEN** JVM 合法输入将 descriptor 已证明的 boolean 用作移位操作数，或消费链含未支持转换、失效旧局部或无法证明的区域关系
- **THEN** 系统 SHALL 明确引用不能恢复的部分并保留必要生产者和消费者来源，不能输出 boolean 移位、读取覆盖后的新值或丢失调用效果

### Requirement: Shift recovery retains bounded artifact production

移位恢复 SHALL 沿用有界工作、递归限制、取消和来源提交契约，证据选择不能改变已恢复正文。

#### Scenario: Evidence changes metadata without changing text

- **WHEN** 同一移位方法分别请求默认与完整来源且预算充足
- **THEN** 正文 SHALL 逐字一致，完整来源含实际运算、操作数、消费者及成员坐标，默认请求不发布来源表

#### Scenario: Resource stops never publish an unproved normal expression

- **WHEN** 移位嵌套超过深度、工作或 IR 预算，发生取消，或正文提交后来源预算耗尽
- **THEN** 系统 SHALL 有界返回并保留已有产物契约，不发生进程崩溃、重复发射、伪造来源或将未完成证明当作正常表达式

### Requirement: 短路布尔局部的分支条件读取

当一个已证明的短路布尔局部（单写、声明区、同词法 region）被 `ifeq`/`ifne` 分支测试读取——三元条件位（`b ? x : y`）、语句条件位（`if (b)`）或链中段测试位（`a && b && c` 的 `b`）——系统 SHALL 按源码形态呈现该读取，方法行为完整。加载位置不动（分支即其消费者），故求值序不变；分支两臂由既有条件值/语句呈现承接。

该准入是消费者白名单的**分支臂**：消费者 opcode 为 `0x99`/`0x9a` 且解码语义为 `JumpIfZero`/`JumpIfNotZero`。数值分支（`iflt`/`ifgt` 等）读取同一加载值不构成布尔位，保持拒绝。

#### Scenario: 三元读主锚
- **WHEN** 输入为固定 `OP2`（`boolean b = …; return b ? x : -1;`，`javac --release 8`）的 class 并恢复
- **THEN** 方法 SHALL 完整呈现且整类剥离编译后 `-Xverify:all` 输出与原一致

#### Scenario: 语句条件位与反向零测试
- **WHEN** 已存布尔局部作 `if` 语句的条件，或以 `ifne` 读取（源码 `if (!b)` 形）
- **THEN** 两者 SHALL 按源码形态呈现（同一分支臂准入；`ifne` 形按实际分支语义拼写，两臂互换）

#### Scenario: 链中段测试位
- **WHEN** 已存布尔局部是另一条短路链的中段测试（`(x > 0) && b && (x < 100)`）
- **THEN** 该读取 SHALL 被同一分支臂准入并按源码形态呈现（链的区域合成可拼写为嵌套形，求值序不变）

#### Scenario: 循环条件位保持拒绝（跨词法 region）
- **WHEN** 已存布尔局部作 `while (b)` 循环的条件
- **THEN** 该读取 SHALL 保持拒绝（gate 的跨词法 region 判据先于消费者白名单生效：循环头是其自身的 canonical block，读取路径与声明路径不同）；循环本身仍按既有 Loop 条件呈现，局部类型保持 `int`，链区域整体引用

#### Scenario: 既有消费位与跨 region 零回退
- **WHEN** 输入为 putstatic-Z / ireturn-Z / append-Z 既有锚，或跨词法 region 读形（catch 内写 try 外读、循环头读）
- **THEN** 渲染/拒绝 SHALL 逐字不变

### Requirement: A proved short-circuit Boolean value can be returned directly

当 Java 8 方法的闭合、无环短路测试图将两个精确的 `1/0` 生产者汇入唯一栈 Phi，并由返回类型为 `Z` 的方法中的唯一 `ireturn` 消费时，恢复结果 SHALL 用 Java 8 的惰性条件表达式输出一个返回语句，且每条路径的返回值、RHS 调用次数及顺序与原 class 相同。若测试边、入口、生产者、Phi、返回描述符、效果或预算中的任一证明不足，恢复 MUST 整体引用该图并保留全部已解码指令来源。

#### Scenario: Mixed AND then OR returns a Boolean

- **WHEN** `return (a && rhsB()) || rhsC()` 编译出 BCI 1/7/13 三测试、BCI 16/20 的 `1/0` 生产者和 BCI 21 的唯一 `ireturn`
- **THEN** 完整恢复类 SHALL 用 Java 8 重编，八组 `a`、`bValue`、`cValue` 的返回值及 `bCalls`/`cCalls` SHALL 与原 class 相同；`a=false` 不调用 `rhsB()`，`a=true,bValue=true` 不调用 `rhsC()`

#### Scenario: Consumer type or graph closure is not proved

- **WHEN** `ireturn` 所在方法不声明 `Z`、Phi 有第二消费者、测试/producer 有候选外前驱或异常边、测试携带不能折入表达式的独立效果、或来源/预算停止
- **THEN** 恢复 MUST 不输出猜测的布尔 `return`，且 SHALL 以现有整体回退保留测试、两个 producer、消费与后缀的真实来源；已证明的字段写入短路正例不受影响

### Requirement: 接口方法引用的 owner 参与折叠成员名锚定

系统 SHALL 在 token 锚定匹配器中接受 `InterfaceMethodRef` 条目的 owner 类名作为折叠成员名的匹配源（健全性校验不变）。既有 Fieldref/Methodref owner 命中、覆盖段不含 CP 索引的形状 SHALL 与本变更前逐字一致。

#### Scenario: 接口调用形折叠

- **WHEN** 家族成员经接口方法引用被外围调用（WCallI 形）三方 Java 8 重编
- **THEN** 家族折叠呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有锚定不变

- **WHEN** 输入为既有 owner 命中形或覆盖段不含 CP 索引
- **THEN** 输出与本变更前逐字一致

### Requirement: 同快照用户类层级的实参上转型可呈现

系统 SHALL 在调用实参的呈现类型 T 与要求类型 U 均为本快照物理类定义、且 T 沿其类文件 header 的 extends 链与 interfaces（传递、有界）可达 U 时，按既有 widening 模式呈现该实参并保留要求类型拼写。平台闭集、数组、同名与 Object 回答 SHALL 先行且零变化；链不可达、超界或缺乏受支持 header 链证明的形状 SHALL 保持既有拒绝。

#### Scenario: 用户实现传接口形参恢复

- **WHEN** `viaInterface(new En(), "v")`（En implements Greet）家族三方 Java 8 重编运行
- **THEN** 调用完整呈现，`java -Xverify:all` 逐路径与原 class 一致（含全部输出行）

#### Scenario: 既有回答与负例不变

- **WHEN** 输入走平台闭集/数组/同名/Object 分支，或快照内无关联两类
- **THEN** 输出保持既有呈现与拒绝行为不变

### Requirement: A closed single-exit loop keeps statements before its test

系统 SHALL 恢复有完整结构证据的单入口、单出口自然循环：每轮在循环头执行语句、随后判断是否退出，其余循环体为返回该头部的直线链。输出 MUST 保持头部语句在首次、每次回边及最终退出判断中的执行次数和顺序，正常退出后继续原后继，不把语句移至循环外或仅在条件成立后执行。

#### Scenario: Two unchanged sequential loops retain their continuation
- **WHEN** 完整原始TestSequentialLoops经debug/no-debug、standalone/archive-child及default/all配置恢复
- **THEN** 两个循环及其间物理转移、最终return均保留，完整方法可原样重编，有限正常和整数溢出输入与原class返回相同结果

#### Scenario: Header calls preserve effects and exceptions
- **WHEN** 头部调用记录次数与顺序，在首次、回边后或第二循环最终判断时正常返回或抛出原异常
- **THEN** 生成源码的返回值、调用ledger、异常身份、异常前可观察字段及同实例后续累计状态与原class相同；抛出时未完成的赋值不得提前生效

#### Scenario: State-dependent tests can exit without entering the body
- **WHEN** 已证明的头部调用根据状态使退出条件在首次判断或某次回边后成立
- **THEN** 头部效果仍执行一次，跳过的循环体无效果，循环后的后继按原路径执行；原始纯算术路径不可达的边界不得冒称被原输入覆盖

#### Scenario: Unclosed owners cannot justify a loop
- **WHEN** 存在额外入口/出口、非普通canonical边、错误clone身份、未闭合回边、重复owner、缺失物理分支或SSA证据，或候选依赖未证明的异常/嵌套归属
- **THEN** 本候选拒绝并保留可靠降级表示，已由原有独立证明支持的结构继续遵循其原契约，不把未知边丢弃以取得覆盖

#### Scenario: Pure test loops retain their established contract
- **WHEN** 原有条件表达式证明足以恢复while、for或do-while
- **THEN** 头部语句消费者不得放宽纯条件约束或改变已有正确投影，不能通过把条件中未证明的效果当作纯值隐藏

#### Scenario: Unproved header copies keep their existing refusal boundary
- **WHEN** 新头部消费者遇到 `dup`，既有局部赋值形状无法证明同块源值、store副本及test副本各有其唯一消费者，或既有表达式准入拒绝目标参数槽
- **THEN** 本候选在claim前拒绝并保留原reason及可靠降级；两个编译器腿的parameterTarget和MultiCopy完整拒绝文本保持，不能更新快照接受缺少有效条件的部分while；已证明local copy、普通头部赋值/调用和独立字段dup_x1证明保持原契约

#### Scenario: Proof work retains real execution stops
- **WHEN** 新增闭合扫描或输出过程中预算耗尽、取消或期限到达
- **THEN** 原停止原因及真实用量保持，不被当作无模式继续尝试，不发布部分正文、证书或source map

#### Scenario: Whole-source comparison defines acceptance
- **WHEN** 比较原始、JADX与Jarde生成的完整类
- **THEN** 保留全部方法、字段、物理身份、同方法全BCI与UTF8来源，生成Java原样双编译器重编；成功才用隔离classpath/CodeSource双VM对真实原oracle验收，失败与工具边界如实单列，不删除失败成员或修补生成源码

### Requirement: 静态泛型字段初始化 SHALL 呈现为合法文本

当静态字段的泛型 Signature 投影被拒（`field_generic_body_unproved`）且其初始化表达式含泛型类构造调用时，系统 SHALL 把该初始化呈现为**合法 Java 文本**：或为裸类型正确形（构造器按擦除描述符呈现实参 cast，与既有实例字段退化路径同构，如 `new Hold((java.lang.Object) "a")`），或为响亮引注（拒绝 + bytecode 标记）。系统 SHALL **不得**输出丢失括号/类型实参或类名与类型文本纠缠的损坏中间态。

泛型 Signature 投影本身的拒绝注释 SHALL 保留（投影能力是后续独立域）；实例字段的既有退化路径 SHALL 逐字不变。

#### Scenario: 修复后可编译且行为一致

- **WHEN** `MN`（`static Hold<String> f1 = new Hold<>("a")` 与显式实参 `f2`）经 `class-source` 呈现（javac23 `--release 8` 与真 javac 8 双腿产物）
- **THEN** 渲染不含损坏文本（无 `Holdava` 类拼接残片）、渲染源集 `javac --release 8` exit 0、`main` 输出 `a b 5` 与原 class 一致；泛型投影拒绝注释仍在（本能力不修投影）

#### Scenario: 实例字段零回退

- **WHEN** 同类中实例泛型字段（`Hold<Integer> f3 = new Hold<>(5)`）经呈现
- **THEN** 其既有构造器赋值退化路径逐字不变

#### Scenario: 无损坏中间态

- **WHEN** 审查任何含静态泛型字段初始化的渲染输出
- **THEN** 每个字段声明的初始化文本要么可编译、要么带引注——不存在第三态

### Requirement: 静态初始化块的末尾正常完成可合法呈现

对于已知静态初始化块且恢复结构最外层以无值返回结束的输入，系统 SHALL 用块的正常结束表达该尾部终止，不在块内写非法return语句。系统 MUST 保留终止BCI的可追溯来源，且不把其它位置的提前退出等同于正常闭合。

#### Scenario: 字段初始化和调用按原次序完成
- **WHEN** 自写Java8样例的静态初始化按顺序写字段或调用helper，当前恢复支持其全部正文，末尾为最外层无值返回
- **THEN** 完整恢复类可以重新编译，初始化值、调用次序和初始化失败行为与原class一致，块内不多出尾部return

#### Scenario: 条件或循环已有恢复结构
- **WHEN** 初始化中包含当前已可呈现的条件、循环或异常处理，且最外层末尾无值返回可单独识别
- **THEN** 尾部按正常结束呈现，内部结构和效果顺序保持；已有拒绝区域不因省去尾部return被宣称完整恢复

#### Scenario: 终止来源落在真实闭合文本
- **WHEN** 调用者请求初始化块的来源映射
- **THEN** 原末尾返回BCI可以定位到实际闭合字符，并保留成员身份；未请求的来源证据不被强制构造

#### Scenario: 普通方法和提前退出不被误删
- **WHEN** 输入是普通void方法、构造器、缺少声明事实的正文，或静态初始化块包含分支内部及非尾部的返回
- **THEN** 系统不对这些返回应用初始化尾部省略规则，不因删掉提前退出而执行它原先跳过的效果；不支持的控制流仍保留其终止或拒绝来源

#### Scenario: 空初始化和预算停止保持真实分类
- **WHEN** 已知初始化块只有尾部无值返回，或发射/来源证据在预算边界停止
- **THEN** 完整空块仍可交付并保留终止来源，content按实际发射语句计数，不伪造语句；停止时沿用无部分文本或部分来源证据的既有契约，不升级编译或语义验证状态

### Requirement: Proven Java 8 string switches recover their source selector and labels

当完整的 class 事实证明一个字符串分派与 Java 8 `switch (String)` 等价时，系统 SHALL 输出单个字符串 `switch`，并保留全部分支与可观察行为；缺少证明时 MUST 保留行为忠实的已有呈现或明确拒绝，不得猜测标签。

#### Scenario: Colliding string constants select different arms

- **WHEN** 两个 `case` 字符串具有相同 `hashCode`，但匹配不同的分支
- **THEN** 生成源码 SHALL 以两个不同的字符串标签表示它们，Java 8 重编译后各自返回与原 class 相同的结果

#### Scenario: Selector is evaluated once and null still fails

- **WHEN** selector 的计算有副作用，或其值为 `null`
- **THEN** 生成源码 SHALL 只计算一次 selector，且 `null` 的异常类别与发生顺序 SHALL 与原 class 一致

#### Scenario: Default, grouped labels and fallthrough keep their targets

- **WHEN** 原分派包含 default、多个标签共享目标或合法 fallthrough
- **THEN** 恢复源码 SHALL 保留每个输入进入的目标、执行顺序与退出行为

#### Scenario: Shape is incomplete or ambiguous

- **WHEN** 字符串比较、分派索引或任一标签到分支的映射无法完整证明
- **THEN** 系统 MUST NOT 输出推测的字符串 `switch`，并 SHALL 保留完整来源与已有安全呈现；预算或取消耗尽时 SHALL 沿既有停止通道结束

#### Scenario: Source origins identify both dispatches

- **WHEN** 一个被证明的字符串 `switch` 被呈现且请求来源证据
- **THEN** 选择器、比较、分派、标签与分支的实际字节码 SHALL 在来源映射中有对应锚点，默认与完整证据选择 SHALL 生成相同正文

### Requirement: Proved scalar String enum constructor arguments

对 Java 8 普通 enum 的单个 String 构造实参，系统 SHALL 仅在完整类和初始化器证据证明常量字段、构造器、参数值及唯一拥有的 String 字段写入相互一致时输出源级 enum 常量。实参可为可准确呈现的 ASCII String 字面量，或一个布尔条件在两个此类字面量之间作选择的条件表达式。条件 MUST 在对应构造器调用前求值恰一次；分支极性、两个 arm、常量顺序和可观察副作用 MUST 与原 class 一致。此证书不将 String 数组或 varargs 值当作标量 String。

#### Scenario: A literal scalar String argument is proved
- **WHEN** 每个常量的一个 String 字面量是其构造器 String 参数的唯一来源，构造器仅将该参数写入准确的本类 String 字段，且完整 enum 组闭合
- **THEN** 系统 SHALL 输出带该字面量实参的完整 enum 源码；原 class、JADX 与 Jarde 完整源码按 Java 8 编译和验证运行结果一致

#### Scenario: A conditional scalar String argument is proved
- **WHEN** 同类静态布尔条件调用后，两个 String 字面量 arm 各沿唯一分支汇合到该常量的构造器 String 参数，且所有常量均满足完整证据
- **THEN** 系统 SHALL 输出按真实极性排列的 `condition ? trueArm : falseArm`；原 class、JADX 与 Jarde 完整源码以 `java -Xverify:all` 运行时，两种 arm 的选择、条件调用次数和顺序一致

#### Scenario: An ambiguous or effectful argument is refused atomically
- **WHEN** 任一 arm 另有调用或字段写入、存在额外前驱/消费者或嵌套分支、分支目标/汇合/构造器或字段身份不唯一、异常路径覆盖该组、值无法准确呈现或完整事实读取停止
- **THEN** 系统 MUST 不投影该组任何源级 enum 常量，并 MUST 保留物理字段、构造器、初始化器及其来源或停止状态

#### Scenario: Existing enum argument forms keep their own proofs
- **WHEN** 输入为已支持的 int literal/int 条件实参、`String...` 字面量数组或普通无实参 enum
- **THEN** 既有完整投影与原子拒绝边界 SHALL 保持，不因单 String 证书改变参数类型或执行次数

### Requirement: Structured parameterized List bodies are projected as one source decision

对于完整、无异常处理器、参数局部未重赋值的结构化void方法，若方法Signature给出确切 `java.util.List<S>`，且所有这些参数的真实源级用途均被有限平台契约证明，系统 MUST 同时恢复参数化声明和合法调用实参。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试投影结构化参数化 List 方法的声明与正文调用
- **THEN** 系统 MUST 满足以下全部约束：

对于完整、无异常处理器、参数局部未重赋值的结构化void方法，若方法Signature给出确切 `java.util.List<S>`，且所有这些参数的真实源级用途均被有限平台契约证明，系统 MUST 同时恢复参数化声明和合法调用实参。系统 MUST 支持固定CF11的嵌套迭代、条件、元素add、对象remove、size及clear，以及至少一种不同元素类型的同类正文。不能仅因正文含多个块、循环Phi而退化为raw参数，也 MUST NOT 单凭Signature擦除相同或参数未重赋值发布未证明的泛型声明。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试投影结构化参数化 List 方法的声明与正文调用
- **THEN** 系统 MUST 满足以下全部约束：

投影 MUST 保持物理检查转换、对象/索引重载选择、循环条件和副作用执行位置、值/异常及可观察集合状态。仅已核准的源级擦除参数包装可去除，未证明来源、参数重赋值、raw别名escape、wildcard capture、不完整结构、handler或未支持平台调用 MUST 沿既有泛型refusal保持可靠原正文，不能全局删cast或猜测未知层级。声明和正文 MUST 在同次有界投影中原子发布；中止不发布部分泛型源码或来源。optional evidence选择 MUST 不影响正文决定。


#### Scenario: Nested String lists retain their generic declaration and behavior

- **WHEN** 固定CF11方法迭代两个List<String>并有String检查转换、add、remove、size和clear，正文及所有参数用途证明完整
- **THEN** 未手修完整生成类 MUST 保留List<String>参数、add实参可赋值，双JDK编译运行的8条值/异常/集合状态同原类，真实String检查转换和remove(Object)绑定不改变

#### Scenario: The rule follows element types instead of fixture names

- **WHEN** 不同类名、参数名、至少一种非String元素的同类合法嵌套迭代/添加正文满足相同证明
- **THEN** 系统 MUST 恢复它自己的确切List<S>声明及合法调用，不能固定成String或依据名称匹配

#### Scenario: Real casts and overloads cannot borrow presentation elision

- **WHEN** 字节码含真实checkcast或对象remove与索引remove近邻调用
- **THEN** 系统 MUST 保留物理检查转换及准确调用目标；当前投影未证明的cast MUST 不被删去，完整控制行为同原

#### Scenario: Unsupported uses refuse generic projection precisely

- **WHEN** List<S>参数重赋值、逃逸至raw别名、wildcard写、元素实参不兼容、未知接收者层级、handler或结构/访问证据不完整
- **THEN** 系统 MUST 记录准确泛型投影拒绝并保持原可靠正文；MUST NOT 错称泛型已恢复，也不能借拒绝一个控制关闭整个语法单元

#### Scenario: Request selection and stop preserve atomicity

- **WHEN** default、all或不含RuleDetails的请求运行，或者候选/用途/AST编辑/重发射中预算耗尽或取消
- **THEN** 完整请求 MUST 得到同正文及物理来源；中止 MUST 发布既有Stopped，无部分声明、正文或来源，新增工作受原预算维度限制

### Requirement: switch arm 到外层 loop 的出边恢复为 continue

系统 SHALL 在整数 switch 的某 arm 终边恰好落在外层 loop 的 latch 或 test 出口块时，将该 arm 以 arm 内 `continue;` 呈现，并从 switch join 候选中排除该 arm；其余 arm 的公共汇合为 join，全部 arm 均 continue 或自然落出时 join 即 latch。switch 的 selector 块 SHALL 唯一属于 Switch region。落点非 latch/test 的 arm 出边 SHALL 保持既有拒绝。

#### Scenario: continue 与 join 共存

- **WHEN** `while (…) { switch (…) { case …: …; default: if (…) continue; … } [join 语句] }` 三方 Java 8 重编运行
- **THEN** switch 与 join 语句、arm 内 `continue;` 全部呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: join 即 latch

- **WHEN** 全部 arm 出口即 loop latch（无 join 后语句的 continue 形态）
- **THEN** 恢复为 arm 内 continue/自然落出，行为一致

#### Scenario: 边界与对照不变

- **WHEN** arm 出边到任意非 latch/test 块、或输入为无 continue 的 switch-in-loop 对照
- **THEN** 前者保持既有拒绝；后者与本变更前逐字一致

#### Scenario: 退化诊断真实

- **WHEN** 某形状仍不可构造而退化 quote
- **THEN** 最终诊断指向该 walk 的真实首个构造失败，Fallback 块集互斥无重叠

### Requirement: 循环内 switch case 非局部出口的准确恢复

当 Java 8 方法的循环内 switch 在 case 体内包含 `return` 或带标签 `break` 到外层循环时，系统 SHALL 只在出口归属、局部值 def-use 与效果顺序全部可证时恢复相应出口结构，重编运行后与原 class 行为一致。

#### Scenario: case 内 return 锚点
- **WHEN** 输入为固定 `SN`（retInSwitchNoTail/retInSwitchTail）Java 8 class 并恢复、重编、运行
- **THEN** 两形 SHALL 恢复为 case 内 return，完整类通过 `javac --release 8` 与 `java -Xverify:all`，`{1,3}` 输出 `101`/`111` 与原一致

#### Scenario: case 内带标签 break 锚点
- **WHEN** 输入为固定 `SN.labBreak` 与判别驱动 `{9,1,5}`
- **THEN** 恢复 SHALL 保留（或等价重建）外层出口，重编运行输出 `10`；jadx 的单迭代重构（输出 9）是行为错码反例

#### Scenario: 局部出口对照零回退
- **WHEN** 输入为 `SM` 五对照形（break/continue/混用/空尾/if 版）
- **THEN** 既有恢复 SHALL 逐字节不变

#### Scenario: 混合出口共享循环尾
- **WHEN** 完整SL的mixed方法包含switch break、loop continue、method return与default累积，独立driver传入`{1,2,4,3}`
- **THEN** 输出 SHALL 为124，continue路径不得执行循环尾，break/default路径各执行一次循环尾，return后不再执行尾；局部join与continue目标保持不同身份，物理块不得重复认领

#### Scenario: 不可证明时维持拒绝
- **WHEN** 出口归属或局部 def-use 无法在同一词法结构内闭合
- **THEN** 系统 MUST 保持整方法响亮拒绝与可定位诊断；晚预算、取消或期限停止不得发布部分正文或source map，保持原停止原因与已发生usage

#### Scenario: 无局部join的循环回跳来源
- **WHEN** SN的case-return形已证明一个arm返回、另一arm回到当前循环，局部join与postdom均为空
- **THEN** 系统 SHALL 保留该arm的精确continue目标，goto57/60等物理回跳BCI须有可定位source map，不能仅因输出行为正确而省略来源；沿用既有loop transfer表示

### Requirement: 已证明的 switch 外层具名 catch 恢复

系统 SHALL 在 Java 8 方法的具名异常行完整保护整数 switch 的 dispatch 和各 case 正文、且正常出口经唯一无效果 transfer 到后续语句时，输出语义等价的 `try { switch (...) { ... } } catch (T e) { ... }`。系统 MUST 保留字段前缀、每个 case 的调用次数、handler 派发顺序和后续返回。

#### Scenario: 完整保护的三臂 switch
- **WHEN** 一个已证明的字段赋值位于具名保护范围前，同一范围完整覆盖 switch 的三个 case，所有正常出口汇到范围外唯一 transfer，catch handler 也流向同一后续返回
- **THEN** 系统输出字段赋值、外层 try/switch/catch 与后续 return，完整 Java 8 类在正常 case、default 和异常路径与原 class 的结果及效果顺序一致

### Requirement: 资源候选与异常范围的保守边界

系统 MUST 仅在前缀确为完整且栈闭合的字段赋值时，将该前缀排除为 TWR 资源头；真实或未证明的资源头不得被降格成具名 catch。异常范围未覆盖整个 switch 时，系统 MUST 保留原物理边界而不得输出声称覆盖所有 case 的外层 catch。

#### Scenario: 真正的资源头或不完整字段赋值
- **WHEN** 保护范围前有 local resource `Store`、Java 9 resource copy，或者字段赋值的语句/栈消费无法证明闭合
- **THEN** 系统沿用现有 TWR 证明/拒绝或保守回退，不因本变更跳过 guarded rule 而输出普通 catch

#### Scenario: 仅部分 case 受保护
- **WHEN** 具名异常行只覆盖一个或部分 case 调用，而不完整覆盖 dispatch 与全部 case 正文
- **THEN** 系统不把该行提升为覆盖整个 switch 的 catch，保留可追溯的拒绝或低级结构

### Requirement: 出口 transfer 的唯一归属与来源

系统 SHALL 仅在 transfer 是异常范围 exclusive end 的完整单指令块、唯一后继为已证明的 try 后续位置、所有普通前驱由该 try 正文拥有且无 handler 竞争入口时认领它。每个物理块和指令 MUST 只有一个结构所有者或带位置的安全拒绝，预算/取消或 Builder 失败不得发布半份恢复结果。

#### Scenario: 唯一普通出口
- **WHEN** 所有 switch arm 经唯一纯 goto 块到达 try 后 return
- **THEN** 系统在源码词法顺序中省略该 goto 文本，同时将其物理 BCI 记入来源，且 switch arm、catch handler、goto、return 均只归属一次

#### Scenario: 出口图不闭合
- **WHEN** 该块有额外前驱、非唯一后继、异常 handler 入口、额外效果或跳向不同 continuation
- **THEN** 系统不吸收它，不把未覆盖块静默省略，并保持原子 fallback/stop

### Requirement: 已证循环内 switch 的局部汇合与 continue 各有唯一归属

对于外层循环中的 Java 8 整数 switch，若至少两个 case 的正常路径在唯一 switch-local join 汇合，另一个 case 从自身路径精确到达该循环已证 `continue_target`，系统 SHALL 分别恢复 switch-local 完成和 loop continue；MUST 保证共享语句、循环更新及每个物理 block 的唯一归属，不得在终止的 continue 后输出 switch break。

#### Scenario: CF-13 的共享语句与循环更新

- **WHEN** case 0/default 到 BCI 55 的共享语句，case 1 经 BCI 49 直接到外层循环更新 BCI 58，且更新回到 loop header BCI 4
- **THEN** 完整 Jarde Java 8 类 SHALL 重编，`java -Xverify:all` runner SHALL 输出 `38`，共享语句只在未 continue 路径执行，更新每次迭代只执行一次；BCI 9/12、49、55、58 的来源和 Region owner MUST 唯一且对应正确语句

#### Scenario: continue 后不得追加 switch break

- **WHEN** 一个 switch arm 已被证明终止于当前循环的 `continue_target`
- **THEN** 该 arm SHALL 输出 loop `continue`，后续不得有不可达的 `break;`；其他到局部 join 的 case 可以正常结束 switch，并由 switch 后 continuation 执行共享语句

#### Scenario: 局部汇合或出口不唯一

- **WHEN** 存在嵌套 switch、额外入口、多个不可比较的汇合点、不能证明的跨 case/循环出口，或一个普通 loop 尾部路径只是在更新块自然汇合
- **THEN** 系统 MUST 保留现有引用/解释或既有安全恢复结果，不得把更新块猜成 case 的 continue，不得重复认领或丢弃物理 block

#### Scenario: 有界证明被中断

- **WHEN** 局部 join 或 case transfer 证明中耗尽预算或收到取消信号
- **THEN** 结果 MUST 是现有中止/不完整状态，不能发表只恢复部分 case 的完整源码

### Requirement: 已证明的同步块双返回出口

当 Java 8 同步块的一个受保护条件分支有两条正常返回路径，且每条路径在返回前退出同一监视器、所有可达抛错路径由同一个正确退出监视器并重抛原异常的 handler 处理时，恢复层 SHALL 可把分支与各自的返回写在同一个 `synchronized` 块内。一个 `monitorexit` 数量或相似 opcode 片段不足以认领；证明不完整时 MUST 保守引用所有相关块及来源。

#### Scenario: Either arm returns its own value
- **WHEN** 条件分别进入两个求值与 `monitorexit; ireturn` 路径
- **THEN** 输出完整类 SHALL 在相同效果顺序下只求值被选臂一次，返回该臂的值，并在返回前释放原监视器

#### Scenario: Value producer throws inside one arm
- **WHEN** 被选臂的返回值生产者抛出异常
- **THEN** 输出完整类 SHALL 保留该生产者已发生的效果、只释放原监视器一次，并抛出相同异常对象

#### Scenario: Incomplete or mismatched protection
- **WHEN** 任一臂缺少退出、退出不同锁、保护区间没有覆盖可抛错指令、handler 不重抛原对象或存在额外可达出口
- **THEN** 本层 MUST 不输出已证明同步块，MUST 在拒绝来源中保留分支、各臂值生产者、所有监视器操作和 handler

#### Scenario: Sources and stopping
- **WHEN** 请求默认或完整来源，或证明/发射达到正文、来源预算或取消
- **THEN** 两种来源模式 SHALL 有相同正文，真实 BCI/成员来源涵盖进入、分支、两臂值/退出/返回、异常退出与重抛；停止遵循既有有界结果

### Requirement: javac 合成构造器的 pre-super 字段存以 super 先行序呈现

系统 SHALL 在构造器的 super 调用之前存在连续的合成字段直传存组（字段具 ACC_SYNTHETIC 或名字为 `this$N`/`val$` 合成模式，存值为参数直传）时，将该组移至 super 调用之后按原序呈现，使 super() 成为源码首句、输出合法 Java。用户命名字段（无合成标志）、非直传值或交错形态 SHALL 保持现有逐字呈现；既有构造器呈现 SHALL 逐字不变。

#### Scenario: 捕获型构造器合法化

- **WHEN** 匿名/局部捕获类（`val$x`）或非静态成员内部类（`this$0`）的构造器以 family 三方 Java 8 重编
- **THEN** super() 首句、合成字段存其后，`javac --release 8` 通过，`java -Xverify:all` 运行与原 class 一致

#### Scenario: 非合成与交错形态不变

- **WHEN** pre-super 存的目标为无合成标志的用户字段、值非直传、或与其它指令交错
- **THEN** 输出与本变更前逐字一致

### Requirement: java.time 类型到 Temporal 族的实参扩宽

当调用实参的呈现类型是 java.time 具名类型（以 release-8 header 实测行集为封闭），且目标是 `java.time.temporal.Temporal`/`TemporalAccessor`（或行集声明的其它接口）时，系统 SHALL 按既有扩宽表机制呈现该调用。

#### Scenario: DateTimeFormatter 双向主锚
- **WHEN** 输入为固定 `JT`（`f.format(dt)` 与 `LocalDateTime.parse(f.format(dt), f)`，`javac --release 8`）的 class 并恢复
- **THEN** `fmt()` SHALL 完整呈现且行为与原一致（`2026/01/02 03:04 -> 3:4`）

#### Scenario: Duration/Period/ChronoUnit 锚
- **WHEN** 输入为固定 `JT.spans`
- **THEN** SHALL 完整呈现且行为一致（`287`）

#### Scenario: 直接参数与 parse 位
- **WHEN** 输入为固定 `DT`
- **THEN** SHALL 完整呈现且行为一致（`03:04/03:04`）

#### Scenario: 非行集成员仍拒与零回退
- **WHEN** 实参类型不在行集，或输入为既有四表/单边机制的 fixtures
- **THEN** 保持现行拒绝/渲染逐字节不变

### Requirement: Proved int ternary enum constructor arguments

对 Java 8 enum 常量实参中的 int 条件表达式，系统 SHALL 仅在完整 `<clinit>` Code 证明一个布尔条件、两个 descriptor-compatible int literal arm 和唯一汇合点，且汇合值唯一消费于对应 enum constructor call 时输出 `condition ? trueArm : falseArm`。条件及其可观察效果 MUST 与原 class 求值一次并保持在原 constructor call 前；左右 arm 与 source literal MUST 按原分支语义匹配。该证明 MUST 与同一完整常量组、常量字段写入顺序和 `$VALUES` 前缀绑定。多消费者、额外前驱/后继、未解释指令、异常/预算/取消停止 MUST 原子拒绝整个组，保留物理 enum 字段和 initializer 来源。String 与 varargs 构造实参不属于本要求。

#### Scenario: A conditional int value reaches one enum constructor argument
- **WHEN** enum initializer 对每个常量都执行一个完整、唯一的条件 branch diamond，其两个 int literal arm 汇合后作为该常量唯一 constructor int 参数，且 predicate 的每次 invocation 顺序与次数可证明
- **THEN** 源 enum SHALL 以等价 `condition ? trueArm : falseArm` 拼写每项构造实参；原始 class、JADX 与 Jarde 完整源码均按 Java 8 编译并以 `-Xverify:all` 运行相同，含能分别选择 true/false arm 的测试输入

#### Scenario: A ternary with ambiguous or effectful arms is refused
- **WHEN** branch arm 有额外字段写/调用，条件或 arm 发生多次消费、control-flow join 不唯一、BCI/constructor 对应不一致、handler 覆盖该区域或完整事实读取停止
- **THEN** 系统 MUST 不生成该 ternary，也 MUST 不只投影部分 enum 常量；完整 enum group 保持物理表示并报告拒绝/停止来源

#### Scenario: Literal integer constructor arguments remain supported
- **WHEN** enum 实参是已有证书支持的整数 literal，没有条件分支
- **THEN** 现有 literal 投影行为 SHALL 保持，且不制造条件或额外求值

### Requirement: Ordinary throw statements preserve exception evaluation and identity

对于已接受区域中可忠实呈现的异常表达式，恢复结果 SHALL 包含相应 throw 语句，保持原对象身份、null 异常语义和表达式的单次求值。恢复器 MUST NOT 用返回、独立调用或新异常对象替代原来的 throw。

#### Scenario: Direct exceptions and null

- **WHEN** 原方法直接抛出参数异常或 null
- **THEN** 恢复正文分别抛出同一参数对象或 null，实际执行的异常类型和身份与原 class 一致

#### Scenario: Constructed and returned exceptions

- **WHEN** 异常来自可呈现的构造表达式或调用结果
- **THEN** 异常生产者只在原位置执行一次，其自身抛错仍先于外层 throw，调用计数与原 class 一致

#### Scenario: A cast precedes the throw

- **WHEN** 原方法显式检查异常对象的引用类型后抛出
- **THEN** 恢复正文保留该检查，兼容对象保持身份，不兼容对象先产生 ClassCastException，null 仍产生 NullPointerException

#### Scenario: Existing branches and catches contain a throw

- **WHEN** throw 位于已经可恢复的条件分支或命名 catch 保护区域中
- **THEN** 恢复正文保持原来的路径选择与捕获行为，不因省略 throw 而使原来的终止路径正常完成

#### Scenario: Checked exception declarations are already available

- **WHEN** 原方法抛出 checked exception 且自身声明已有对应 throws 事实
- **THEN** 恢复的 throw 与原有 throws 声明共同保留，不伪造新的异常类型或丢掉该声明

### Requirement: Throw recovery retains producer ownership and bounded evidence

throw 呈现 SHALL 沿用现有求值、效果、来源与预算契约。无法忠实呈现的消费 MUST 保留其异常生产者和 throw 来源，不得因延期而丢失原程序效果；恢复器 MUST NOT 将已有形状持有的合成重抛重复输出，也不得把源码恢复结果标记为已完成 JVM 验证。

#### Scenario: Unsupported or stale exception expression

- **WHEN** 异常表达式无法呈现、经过不支持的重复消费或在呈现位置已不再指向原值
- **THEN** 相应结果明确拒绝并引用相关生产者与 throw，不搬移写入、不重复求值，也不凭空插入 Throwable 强转

#### Scenario: Lower stack values are discarded

- **WHEN** 合法 class 在 throw 执行时还持有更低的栈值且其生产过程有副作用
- **THEN** 恢复结果继续保留已经执行的副作用，不把该栈值误作异常表达式，也不因终止清栈而删除它

#### Scenario: Guarded synthetic rethrow ownership

- **WHEN** 原有异常或同步形状已持有某个合成重抛指令
- **THEN** 普通 throw 恢复不再次输出该指令；不在本项中放宽原本被拒绝的 finally 或 synchronized 区域

#### Scenario: Source selection and budget stop

- **WHEN** 请求 throw 正文的来源证据或预算在正文及证据阶段停止
- **THEN** 已交付来源关联真实 throw 及其表达式的 BCI 和成员，默认未请求的来源不构造，停止契约及已提交正文保持一致

### Requirement: java.lang 异常子类的调用实参上转型可呈现

系统 SHALL 在调用实参的被呈现类型为 java.lang 核心 Throwable 子类（固定闭集）且要求类型为其 java.lang 祖先（Throwable/Exception/RuntimeException）时呈现该实参并保留要求类型拼写，使异常包装重抛（`new RuntimeException(msg, e)` 等）与转发调用（用户方法收 `Throwable` 形参）完整恢复、整类可重编。闭集之外的引用上转型 SHALL 继续拒绝并保留既有诊断，直到以 resolution 环境证据建立的一般证明通道启用。

#### Scenario: 包装重抛完整恢复

- **WHEN** catch 体构造带 cause 的包装异常并重抛，以原 class/固定 JADX/Jarde 三方 Java 8 重编运行
- **THEN** catch 体三语句（消息拼接、构造、throw）全部呈现，`java -Xverify:all` 下包装消息、cause 身份与异常传播逐路径与原 class 一致

#### Scenario: 闭集外保持拒绝

- **WHEN** 呈现类型为用户自定义异常类或非祖先 java.lang 类型
- **THEN** 维持 `no safe reference conversion evidence` 拒绝与级联行为，不得隐式放行

#### Scenario: 既有转换回答不变

- **WHEN** 实参走 Object 目标、同名、数组闭集、overload 证明或 List→Iterable 平台回答
- **THEN** 各自呈现与拒绝行为与本变更前逐字一致

### Requirement: 透明 catch-all 的空 finally 降为具名 catch

系统 SHALL 仅在 Java 8 方法的 catch-all handler 对所有进入的 Throwable 不产生可观察效果并原样重抛、且其异常行与具名 catch 的保护范围和出口均有完整物理证据时，省去空 `finally` 并输出可重编的普通 `try/catch`。恢复 MUST 保留受保护调用、具名 catch 的吞吐行为、其他异常的身份与传播，以及每个物理 BCI 的来源；证据不足、停止或取消时 MUST 安全拒绝，不能把 handler 消失解释成异常边也消失。

#### Scenario: 正常关闭与受检异常

- **WHEN** 固定 TestEmptyFinally 两行 Java 8 方法的 `close()` 正常完成或抛出 `IOException`
- **THEN** 恢复的完整类 SHALL 在两条路径上各调用一次 `close()`，分别正常返回或吞掉该受检异常；原 class、固定 JADX 和恢复类在 `java -Xverify:all` 下 SHALL 行为一致，输出只有具名 `catch(IOException)` 而无空 `finally`

#### Scenario: 其他异常传播

- **WHEN** 同一 `close()` 抛出非 `IOException` 的运行时异常
- **THEN** 恢复类 MUST 传播同一个异常对象，不增加清理调用、不更换异常、不吞掉异常

#### Scenario: 非透明或不闭合的异常形态

- **WHEN** catch-all handler 新增副作用、改写重抛对象，异常表范围/优先级改变，或者存在额外进入 handler 的正常边、异常边或未归属块
- **THEN** 系统 MUST 拒绝省略该 handler 的源码投影，保留物理指令与异常边的可追溯拒绝信息，不输出伪等价的 `try/catch`

#### Scenario: 来源与停止

- **WHEN** 固定目标证明成功、证明预算耗尽或请求取消
- **THEN** 成功产物 SHALL 覆盖目标全部 BCI，包括被证明透明的 handler；预算耗尽或取消 MUST 不交付半个 `try/catch` 或遗漏 `close()` 的源码

### Requirement: 双具名 catch 与提前返回的四份清理恢复为唯一 finally

系统 SHALL 在 Java 8 方法的四条真实异常行、两个具名 catch、一个 catch 内保存后提前返回、四份相同调用型清理、所有正常与异常完成及来源均被证明时，输出可重编的唯一 `try/catch/finally`。正常及第一 catch SHALL 返回 `0`，第二 catch SHALL 返回 `1`，非具名异常 SHALL 在清理成功后原值重抛。清理自身抛错 SHALL 只执行该路径一次并覆盖先前返回或异常。证明不完整时 MUST 保守拒绝，不得删去或重复物理副作用。

#### Scenario: 三种正常完成

- **WHEN** 正文正常完成，抛出第一个具名异常，或抛出第二个具名异常
- **THEN** 清理各执行一次，结果依次为 `0`、`0`、`1`，源码仅含一个 finally 和两个具名 catch

#### Scenario: 未捕获异常与清理异常

- **WHEN** 正文抛出不匹配两个具名 catch 的异常，或任一路径的清理调用抛出异常
- **THEN** 清理成功时重抛原 Throwable；清理抛错时新异常覆盖此前结果，且不被同一个方法再次清理

#### Scenario: 四份副本或返回/异常身份不明

- **WHEN** 副本调用目标、参数或范围不一致，提前返回的保存值与加载值不一致，原 Throwable 被改写，异常行顺序/范围改变，或存在外部入口及额外出口
- **THEN** 系统 MUST 拒绝唯一 finally 投影，保留可定位的字节码/异常行证据

#### Scenario: 停止与来源

- **WHEN** 证明、区域构造或源码输出被取消或耗尽预算
- **THEN** 系统 MUST 原子停止，不得发布半个结构；成功时四份清理及全部目标 BCI SHALL 在 source map 中可查

### Requirement: 二层条件分支内的带效果双出口循环准确汇合

当一个 Java 8 方法的外层分支含有内层条件分支，内层一臂给局部结果赋值，另一臂执行已受证的带效果双出口无限循环，且循环两出口与兄弟臂只在同一内层 join 汇合时，系统 SHALL 仅在控制流、三份局部值、效果次数、内外边界和物理来源闭合后输出结构化 Java 源码。源代码运行 MUST 与原 class 在每条完成路径上一致；证据不足时 MUST 保留物理引用，不得把效果调用移动到未执行路径。

#### Scenario: 空臂与两个循环出口汇成一个值
- **WHEN** 输入是冻结的 `TwoLevelIf.pick`，分别传入 null、空数组、含 3 数组和不含 3 数组
- **THEN** Jarde 完整 Java 8 类源码 SHALL 重编，并在 `java -Xverify:all` 下与原 class、固定 JADX 逐项输出 `-1:0 / -1:0 / 3:0 / 8:1`；`pick` 无 `@bytecode`，循环和两个 join 的物理指令各有唯一可解释归属

#### Scenario: 额外入口或不同出口拒绝折叠
- **WHEN** 循环有额外入口、两个出口不再到同一内层 join、空臂绕过该 join、join 有第四条正常入边、效果调用次数变化、异常边进入候选，或三来源值关系不闭合
- **THEN** 系统 MUST 不发布该二层循环结构，保留对应 BCI 的拒绝来源，不得省略、提前或重复效果

#### Scenario: 预算与取消不发表半份结构
- **WHEN** 证明或输出在预算耗尽、取消时中断
- **THEN** 系统 MUST 返回停止状态且不发布部分源码或部分来源图

#### Scenario: 已受证单层形态不回归
- **WHEN** 输入是已受证的顶层带效果双出口、单层外部 `if` 及单出口循环臂
- **THEN** 既有可编译源码、运行语义和安全拒绝边界 SHALL 保持

### Requirement: TWR 直接携带的 finally 子句可呈现

系统 SHALL 在 try-with-resources 降低表之后紧跟自洽的 finally 降低表（两副本中段逐指令同形、区间连续、不与资源 suppression 行交叠、正常副本入口为 TWR 正常出口的 goto 目标）时，将该子句按 `try (…) { … } finally { … }` 呈现。纯 TWR、纯 finally 与体内嵌套 finally（inner 形）SHALL 逐字不变；副本断链、交叠或三子句共存 SHALL 保持整方法拒绝。

#### Scenario: direct finally 恢复

- **WHEN** `try (r) { touch(r); } finally { log("f"); }` 三方 Java 8 重编运行
- **THEN** TWR 头与 finally 体完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有形态与负例不变

- **WHEN** 输入为纯 TWR、纯 finally、体内嵌套 finally，或副本断链/交叠/三子句
- **THEN** 前三者与本变更前逐字一致；后者保持既有拒绝

### Requirement: TWR 正文内的显式 finally 按嵌套 try/finally 呈现

系统 SHALL 在 try-with-resources 的受保护正文内存在自洽的内层显式 finally 降低（两行 catch-all 表与中段清理均在正文区间内、不与资源 suppression 行交叠）时，将该正文形态按嵌套 `try { … } finally { … }` 呈现于 TWR 块内。纯 TWR 与纯 finally 家族 SHALL 逐字不变；内层不自洽或交叠形状 SHALL 保持整方法拒绝。

#### Scenario: TWR×finally 复合恢复

- **WHEN** `try (a) { try (b) { body } finally { mid } }` 三方 Java 8 重编运行
- **THEN** 嵌套结构完整呈现且清理序忠实，`java -Xverify:all` 逐路径与原 class 一致（`body[b]mid[a]`）

#### Scenario: 纯域与负例不变

- **WHEN** 输入为纯 TWR、纯 finally，或内层行与 suppression 交叠
- **THEN** 前者与本变更前逐字一致；后者保持既有拒绝

### Requirement: TWR 正文的调用语句恢复

系统 SHALL 在 try-with-resources 受保护正文中的语句为"非 void 调用后紧随丢弃其结果"（字节码为 `invoke` + `pop`，pop 唯一读值为该调用结果）时，将该语句随资源证书一起呈现为调用语句。void 调用与 return 的既有呈现 SHALL 逐字不变；调用结果被消费（接收、嵌套或续读）的正文 SHALL 保持既有拒绝。

#### Scenario: 调用语句体恢复

- **WHEN** 固定形态类（如 `try (T r = new T()) { r.toString(); }`）以原 class、固定 JADX、Jarde 三方 Java 8 重编运行
- **THEN** 正文调用语句完整呈现，正常与异常路径 `java -Xverify:all` 行为与原 class 一致

#### Scenario: 结果被消费保持拒绝

- **WHEN** 调用结果被局部接收、pop 读值非该调用结果、或调用与 pop 间有其它指令
- **THEN** 维持既有正文拒绝与诊断，不得呈现部分语句

#### Scenario: 对照组不变

- **WHEN** 正文为 void 调用或含 try 内 return
- **THEN** 与本变更前输出逐字一致

### Requirement: 命名捕获保护区间末端的正常返回可在证明后呈现

当 Java 8 方法的一个规范块同时含有受命名 `catch` 保护的返回值生产者和紧随保护区间末端的无效果终止返回，恢复器 SHALL 在确认处理器、返回值来源和异常覆盖范围均不改变后，呈现完整 `try/catch` 正常返回。多条同范围、同处理器的命名记录 SHALL 保持为一个多重 `catch`，其正文只发射一次。若无法证明范围末端后的指令不会产生可观察行为或抛错，或者返回值表达式被移出其原来的保护范围，恢复器 MUST 原子拒绝候选，并保留真实字节码来源与拒绝原因。

#### Scenario: 多重捕获后正常返回
- **WHEN** 冻结的 `PlainMultiCatch.choose(int)` 具有两条 `[0,32)`、同 BCI 33 处理器的命名记录，BCI 30 产生 `"ok"`，BCI 32 无效果返回该值
- **THEN** 完整类 SHALL 可用 Java 8 编译，四条 `-Xverify:all` 路径的返回文本与原 class 一致；正文 SHALL 包含一个 `catch (IllegalArgumentException | IllegalStateException)`，正常分支 SHALL 返回 `"ok"`，该方法不得再含 BCI 30/32 的引用

#### Scenario: 保护区间外有其它效果或可能抛错的指令
- **WHEN** 命名捕获行结束后，同一规范块还有调用、字段操作、monitor 操作、显式抛错或其它无法证明无效果的指令，之后才返回
- **THEN** 恢复器 MUST 保持该候选为引用，不得将范围外指令写入 `try` 而使其异常误入命名 `catch`

#### Scenario: catch-all 或未证明的异常边
- **WHEN** 块另有 catch-all、外部异常入口或不匹配的处理器记录，且没有独立证明完整的资源或 finally 结构
- **THEN** 本规则 MUST NOT 放宽异常边或把它当成命名 `catch`；现有拒绝和来源 SHALL 保留

#### Scenario: 完成语义不同的 finally 副本
- **WHEN** `MultiCatchProbe.chooseFinally(int)` 另含正常、命名捕获和异常出口的三份 cleanup 及两条 catch-all 记录
- **THEN** 本规则 MUST NOT 将三份副本单独当作普通返回恢复，也不得输出一个使正常路径 cleanup 执行两次的 Java `finally`

### Requirement: Proven parameterized functional return and method reference

系统 SHALL 在 Java 8 目标下，仅当完整方法正文直接返回受支持的 LambdaMetafactory 函数值、方法 `Signature` 的参数化函数目标与该站点的实例化调用类型相容，且方法引用写法能保持实现成员及转换语义时，输出可重编的参数化返回声明和方法引用。声明、正文与物理来源 MUST 作为同一次证明的结果发布；任一条件无法证明时 MUST 保留拒绝或不完整标记，不得发布可编译但改变行为的 raw 类型替代品。

#### Scenario: 泛型 Function 的静态引用
- **WHEN** 完整 Java 8 方法声明返回 `Function<String,Integer>`，正文仅直接返回一个以 `Integer.parseInt(String)` 为实现目标且结果装箱相容的已验证函数站点
- **THEN** 输出保留 `Function<String,Integer>`、`Integer::parseInt` 及对应物理来源，完整类以 Java 8 重编，调用、结果和反射泛型返回类型与原 class 一致

#### Scenario: 泛型 Function 的绑定实例引用
- **WHEN** 完整方法声明返回 `Function<String,Integer>`，正文仅捕获当前实例并直接返回其 `length(String)` 方法引用，目标、参数及结果相容
- **THEN** 输出保留参数化声明和绑定的 `this::length`，创建时捕获当前实例且调用时使用同一实例，完整类重编及运行与原 class 一致

#### Scenario: 零参泛型 Supplier 引用
- **WHEN** 完整方法声明返回 `Supplier<String>`，正文仅捕获当前实例并直接返回相容的零参成员引用
- **THEN** 输出保留 `Supplier<String>` 与该成员引用，反射返回类型、调用结果和来源与原 class 一致

#### Scenario: 泛型声明与站点证据不相容
- **WHEN** 方法 `Signature` 的参数化函数目标与函数站点的实例化参数或结果不相容，或正文有未证明的额外语句、异常处理或非直接返回路径
- **THEN** 系统 MUST 拒绝参数化声明与方法引用的组合，并给出不完整/拒绝证据；不得仅凭 `Signature` 或 bootstrap handle 猜测可编译源码

#### Scenario: 接收者在创建时可观察
- **WHEN** 绑定引用的接收者可能为空，或其求值有副作用、可在引用创建后被重新赋值，而当前证书无法证明创建时空值失败、恰好一次求值与对象别名
- **THEN** 系统 MUST 安全拒绝该方法引用恢复，不得把空值失败或副作用移至函数调用时，也不得引用后来替换的对象

#### Scenario: 中止与预算
- **WHEN** 证据构建或源码投影被取消，或任一适用预算耗尽
- **THEN** 系统 MUST 返回停止状态，不得发布半个参数化声明、半个函数正文或伪造来源

### Requirement: Numeric negation preserves its operand and Java grouping

对于操作数及外围消费位置可恢复的 `ineg/lneg/fneg/dneg`，恢复结果 SHALL 用 Java 一元 `-` 呈现该值。文本 MUST 保持字节码的操作数求值次数与位置，并保留来源映射。数值窄类型的取负遵循 Java 一元数值提升。取负 MUST NOT 改写成零减操作数或递减。操作数不能恢复时，结果 MUST 明示缺口，且 MUST NOT 静默丢失该操作数的调用生产者。

#### Scenario: Four numeric kinds can be negated

- **WHEN** 方法分别返回参数的 int、long、float、double 取负
- **THEN** 四个方法 SHALL 输出可编译的 `return -参数;`，不因取负指令留下字节码缺口

#### Scenario: Nested negation does not become decrement

- **WHEN** 两条取负指令相继作用于同一个数值，或取负作用于求和结果
- **THEN** 文本 SHALL 保持两次取负和求和分组，如 `-(-x)`、`-(x + y)`，且 MUST NOT 产生 `--x` 或 `-x + y`

#### Scenario: Runtime boundaries and evaluation count remain equivalent

- **WHEN** 自写样例输入包含整数最小值、浮点正负零、无穷、NaN，以及一次有可观测计数或抛异常的调用
- **THEN** 恢复文本重编译执行 SHALL 与原 class 的整数结果、非 NaN 浮点位、NaN 分类、调用次数与异常结果一致；该证据 SHALL 只陈述这些受控样例，不泛化为全面语义等价

#### Scenario: An unrecovered operand keeps the gap and its producer

- **WHEN** 取负的操作数来自当前不能呈现的指令，且其输入由调用产生
- **THEN** 结果 SHALL 保留有来源的字节码缺口或生产者语句，MUST NOT 因把取负认作已消费的值而丢掉该调用

### Requirement: 非 ASCII（JLS 合法）标识符在声明层如实呈现

当类/字段/方法/参数名为 JLS Character.isJavaIdentifierStart/Part 合法的非 ASCII 标识符（如 CJK）时，系统 SHALL 在声明层呈现该名字本身，不得替换为 `__` 或其他占位符。

#### Scenario: CJK 字段与方法（unicode-identifier 巡查锚）
- **WHEN** 输入为固定 `UT`（UTF-8 源：中文字段 `变量`/`描述`、方法 `方法`、嵌套类 `内部类`，`javac -encoding UTF-8 --release 8`）的 class 并恢复
- **THEN** 声明层 SHALL 呈现 `变量`/`描述`/`方法`（无 `__` 替换与 "not a Java identifier" 注释）；去注释呈现文本经 `javac -encoding UTF-8 --release 8` 编译若成功，运行输出 SHALL 与原 class 一致（`变量=1/42/中文`）；方法体引用（现状已正确）SHALL 保持

#### Scenario: ASCII 路径零回退
- **WHEN** 任一现有 corpus class（ASCII 标识符）
- **THEN** 渲染与 corpus fingerprint 逐字节一致

### Requirement: 构造实参位的 varargs 内联数组可呈现

系统 SHALL 在外层构造的实参位出现完整内联匿名数组存储链（`anewarray` 起始、元素生产与既有 varargs 内联数组判据同源、区间连续、值单用途为该实参）时，证明该链并将其呈现为外层实参位的 `new T[]{…}` 数组初始器。裸调用位、嵌套构造实参位与普通调用实参位 SHALL 逐字不变；链不完整、双用途或跨块 SHALL 保持既有拒绝。

#### Scenario: 集合拷贝构造接 varargs 工厂恢复

- **WHEN** `new ArrayList<Integer>(Arrays.asList(1, 2, 3))` 及其下游消费链三方 Java 8 重编运行
- **THEN** 构造与数组初始器实参完整呈现，`java -Xverify:all` 逐路径与原 class 一致

#### Scenario: 既有位与负例不变

- **WHEN** 输入为裸 varargs 调用、嵌套构造实参、普通调用实参，或链中插语句/数组双用途
- **THEN** 前三者与本变更前逐字一致；后者保持既有拒绝

### Requirement: 返回值形写访问器 SHALL 按字段描述符恢复（封闭类型集）

当合成写访问器（`access$NNN`）的方法体为 `aload_0; <load_1>; <dup 复制>; putfield; <return>`——即"内部类写外部私有字段"的真 javac 产物形——系统 SHALL 在字段描述符属于**封闭类型集**（`Z`/`I`/`B`/`S`/`C`/`F`/`J`/`D`/引用型）时把它恢复为 `arg0.<field> = arg1; return arg1;`，与 boolean 现状同形。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统尝试恢复返回值形合成字段写访问器
- **THEN** 系统 MUST 满足以下全部约束：

当合成写访问器（`access$NNN`）的方法体为 `aload_0; <load_1>; <dup 复制>; putfield; <return>`——即"内部类写外部私有字段"的真 javac 产物形——系统 SHALL 在字段描述符属于**封闭类型集**（`Z`/`I`/`B`/`S`/`C`/`F`/`J`/`D`/引用型）时把它恢复为 `arg0.<field> = arg1; return arg1;`，与 boolean 现状同形。每型的装载/复制/返回 opcode 与槽宽 SHALL 以该封闭表为准（单槽：`dup_x1`；`J`/`D` 双槽：`dup2_x1`；下限 stack/locals 相应为 3/2 与 5/3），**不得**外推表外类型。

#### Scenario: 完整契约 2

- **WHEN** 系统尝试恢复返回值形合成字段写访问器
- **THEN** 系统 MUST 满足以下全部约束：

处理器的**结构判据**（单 SSA 块、无异常表、无 clone 块、BCI 布局 `[0,1,2,3,6]`、`Operation` 序列含 `Load{slot:0}`/`Load{slot:1}`/`Other`/`Field{Write,!static}`/`Return`、字段属于本类、预算语义）SHALL **逐字保留**——本能力只把"类型事实"从 boolean 常量改为查表，不放宽任何结构证明。

#### Scenario: 完整契约 3

- **WHEN** 系统尝试恢复返回值形合成字段写访问器
- **THEN** 系统 MUST 满足以下全部约束：

static 字段的写访问器与无复制形的返回值写访问器 SHALL 维持既有拒绝（后者属 `accessor@1` 折叠路径的既有语义）。


#### Scenario: 9 类型全部恢复且整类可编译

- **WHEN** 真 javac 8 编译的 `WA` 族（内部类 9 个 setter 各写外部一个不同类型私有字段：boolean/int/long/double/String/byte/short/char/float）经 `class-source` 呈现
- **THEN** 9 个 `access$NNN` 全部恢复为 `arg0.<field> = arg1; return arg1;`；渲染源集 `javac --release 8` exit 0（修复前为 exit 1 + 8 个"缺少返回语句"）；`java` 运行输出与原 class 逐行一致

#### Scenario: boolean 先例零回退

- **WHEN** `PrivateFieldFamily`（`d09f5dea` 的 boolean fixture）与既有行使 `BooleanAccessorAssignment` 的测试经呈现
- **THEN** 渲染文本与修改前逐字节相同；`p3_accessor_edges` 家族断言全部通过

#### Scenario: static 与无复制形仍拒绝

- **WHEN** 写访问器作用于 static 字段，或方法体为无复制形的返回值写（不经 `dup`）
- **THEN** 保持既有拒绝——本能力不放宽字段归属与折叠路径的结构证明

#### Scenario: 结构判据零放宽

- **WHEN** 方法体破坏任一结构判据（多 SSA 块、带异常表、BCI 偏移不同、`putfield` 写他类字段）
- **THEN** 仍拒绝——泛化只覆盖类型事实，结构证明与修改前逐字一致

#### Scenario: 封闭类型集不外推

- **WHEN** 字段描述符不在封闭表内（合成探针）
- **THEN** 维持现状拒绝；新类型入表须先有 javap 实测取证，不允许实现期外推

### Requirement: Construction expressions keep interleaved call effects in order

普通 Java 8 构造站点 SHALL 仅在 `new` 与对应 `<init>` 之间的每个调用都属于构造器实参的实际求值链时呈现为一个 `new Type(args)` 表达式。独立调用无论是否返回栈值，都 MUST NOT 因其位于同一基本块就被移动到该表达式之前；缺少消费证明时 MUST 拒绝该构造站点、保留相关字节码来源并给出可定位的拒绝理由。呈现判定 SHALL 与证据详情选择无关。

#### Scenario: Independent void call follows allocation

- **WHEN** 一份 JVM 可验证的 class 在 `new Target; dup` 后、`Target.<init>` 前调用不返回值的 `Side.effect()`，且 `Target.<clinit>` 与该调用各有可观察效果
- **THEN** 构造站点 MUST 报告 `presented=false` 与该调用的 BCI/未满足前提，恢复文本 MUST NOT 把调用移到 `new Target(1)` 之前并宣称 Structured；拒绝产物 MUST 可追溯原 `new`、调用与 `<init>`。原 class 的运行次序 `CST` 不得被声称等价于重排后的 `SCT`

#### Scenario: Called value is a real constructor argument

- **WHEN** 构造区间中的调用结果确实沿值依赖链进入 `<init>` 的普通实参，且原有构造站点其余条件均满足
- **THEN** 该调用 SHALL 继续作为 `new Type(call())` 中的实参呈现一次，不能仅因它位于区间中就拒绝，并 SHALL 保持类初始化、调用和构造器效果顺序

#### Scenario: Evidence selection does not turn refusal into acceptance

- **WHEN** 相同独立调用站点请求必要证据、全部规则详情或 BCI 范围详情
- **THEN** 完整运行的正文与站点接受/拒绝结论 MUST 相同；详情选择只影响记录物化，不得把未证明站点报告为已呈现

### Requirement: Field presentation evidence reflects committed Java operations

恢复报告 SHALL 区分一条字段指令通过 `field@1` 身份/形状证明与它确实作为最终 Java 字段操作发射。只有最终提交的 Java AST 含与该方法真实字段指令同一 BCI、同一访问方向的字段操作时，`FieldRecord.presented` 才能为 true；摘要中的 presented 数 MUST 使用同一判定。引用注释或 source map 的 BCI 命中 SHALL 仅说明来源可追，不得充当呈现证明。`field@1` 自身拒绝与后续 Region/Builder 压掉的已证明字段 MUST 给可区分的理由。

#### Scenario: An enclosing refusal suppresses a proved field write

- **WHEN** verifier-valid 的额外入口或真实异常边控制中，`ChainExtraBoundary.assign` 的 BCI 30 `putstatic result:Z` 通过字段身份计划，但最终仅提交包含 BCI 30 的 `@bytecode` 引用
- **THEN** 字段记录 SHALL 为 `presented=false`，摘要 SHALL 不计它为已呈现；BCI 30 的 source map 仍须可追；不能为掩盖报告错误而改变原子 Region 拒绝

#### Scenario: Real field operations remain presented

- **WHEN** 最终 Java AST 提交普通字段读取/写入、嵌套表达式中的读取、或由已证明 field++/++field 形状写出的字段更新
- **THEN** 对应本方法真实字段指令的记录 SHALL 为 `presented=true`，读写各按原操作计数；合成 accessor 的成员文字不得被误算作本方法的真实字段指令

#### Scenario: Evidence selection cannot change the verdict

- **WHEN** 同一方法分别请求 essential、all、BCI 范围 RuleDetails，或在回执/证据物化期间触及预算和取消
- **THEN** 完整运行的字段摘要 SHALL 相同，只有选中的记录进入详细表；不完整运行 MUST 保持 partial/stop 且不得发布自相矛盾的完整字段呈现结论

### Requirement: Proven disjoint lifetimes of one JVM local slot remain distinct in Java source

当同一 JVM 局部槽先后存放类型不兼容的两个值，而完整的定义与用途证明表明它们属于不相交的源码生命周期时，Java 8 恢复结果 SHALL 为两段分别写出类型正确的局部变量、名称和声明。恢复 MUST 保留每条原指令的来源、原 class 的值/副作用/异常行为及已证明的循环形态。

#### Scenario: Array loop temporary followed by integer local with debug information

- **WHEN** javac 将数组增强 `for` 的合成 `int[]` 别名放在槽 2，循环后又将有 LVT 名称的 `int first` 放在同槽，且两段没有相交的定义/用途
- **THEN** 完整类源码 SHALL 把数组别名与 `first` 写为不同类型的局部，后者保持可证明的原名；`javac --release 8` 重编后的 runner 在正常、空数组和 null 输入上 SHALL 与原 class 的值及异常相同

#### Scenario: Same class without debug information

- **WHEN** 同一字节码的 LVT 被移除，但类型不兼容、用途不相交和控制流次序仍由 class 自身证明
- **THEN** 完整类源码 SHALL 使用稳定且互不冲突的合成名称区分两段，并经 Java 8 重编及执行对照；不得仅因缺失 LVT 就把数组与整数写成同一变量

### Requirement: Unproved slot separation cannot publish a contradictory declaration

一个槽的定义/用途若通过非平凡跨段 phi、从后段返回前段的回边、异常区域或未识别的访问相连，系统 MUST NOT 把它们仅凭 BCI 大小或不同帧类型拆为两个可执行局部；若保留一个变量又会把已证明不兼容的引用与原始类型写入同一 Java 声明，完整源码 SHALL 报告无法证明的区域，不得声称该区域已恢复为可编译方法。前段内部的平凡自 phi 与互斥分支各自完整的值链可以通过独立证明。相同类型的普通连续赋值仍 SHALL 维持既有语义及稳定输出。

#### Scenario: Connected or ambiguous writes

- **WHEN** 同槽两个写入跨越一个可能读取两者的 phi、从后段回到前段访问点的循环回边或异常后继，或者某次访问无法归入唯一生命周期
- **THEN** 恢复 SHALL 拒绝该分段并保留可查来源/未恢复标记，不得发布一个把 `int` 赋给 `int[]` 的已恢复正文，也不得借调试表名字猜测执行路径

#### Scenario: Budget and evidence selection

- **WHEN** 生命周期证明期间预算耗尽或请求被取消，或对相同已证明输入分别请求 essential/all 证据
- **THEN** 停止请求 SHALL 沿用现有停止契约而不发布半份分段；两个成功请求的 Java 正文 SHALL 相同，每个变量的写入、读取与被投影循环的原 BCI SHALL 可追溯

### Requirement: Proven boolean XOR with a literal is presented without redundant XOR

当完整方法证据证明 JVM `ixor` 左值是 boolean 且右值为准确布尔常量 `1` 或 `0` 时，Java 8 恢复 SHALL 分别投影为左值的逻辑否定或左值本身。投影 MUST 恰好求值左表达式一次，保持原有调用、副作用与来源事实；不得把仅在结果上下文要求 boolean 的整数位运算误作布尔运算。

#### Scenario: Boolean parameter or call XOR true

- **WHEN** 左值有独立 `Z` 描述符/已决局部证据，右值是准确常量 `1`，且两个操作数的 SSA 读取、`ixor` 与结果用途完整
- **THEN** 恢复 SHALL 输出 `!` 作用于原左表达式，完整 Java 8 类 SHALL 可重编，并在左侧为有副作用调用时只调用一次

#### Scenario: Boolean call XOR false

- **WHEN** 同等完整证据下右值是准确常量 `0`
- **THEN** 恢复 SHALL 输出原左表达式一次，不得删除它的调用或改变返回值

#### Scenario: Numeric or unproved XOR

- **WHEN** 左值为整数/长整型或布尔类型不明、右侧不是准确 0/1 字面量、或者操作数/来源证明不完整
- **THEN** 恢复 MUST NOT 应用布尔否定/恒等简化，并 MUST 保留原有可编译投影或原有拒绝

#### Scenario: Budget or cancellation stops proof

- **WHEN** 完整证明或表达式写入因预算或取消停止
- **THEN** 恢复 MUST NOT 发布半个简化表达式，并 SHALL 按现有状态报告停止

### Requirement: 注解类型声明使用 Java 可编译头部

当 class 文件的 `ACC_ANNOTATION | ACC_INTERFACE` 声明及接口表确认为 Java 注解类型的 canonical 形状时，class-source SHALL 输出 `@interface Name` 而不输出显式 `extends java.lang.annotation.Annotation`。报告 MUST 继续保留该 class 的原始接口表、flags 和物理身份；此源代码拼写不得修改普通接口与普通类的父类型语义。

#### Scenario: Canonical annotation type with ordinary defaults
- **WHEN** Java 8 注解类型只声明可呈现的整数、字符串和数组默认值
- **THEN** 输出完整注解类 SHALL 通过 `javac --release 8`，反射取得的所有默认值与原 class/JADX 完整类相同，源码头没有显式 `extends`

#### Scenario: Ordinary interface and class inheritance
- **WHEN** class 文件声明一个普通接口继承父接口或一个普通类实现接口
- **THEN** 原有 `extends` 或 `implements` 发射 SHALL 不变，不把普通接口误写成注解，也不丢弃其父类型

#### Scenario: Physical declaration and adjacent unsupported defaults
- **WHEN** 请求声明事实或完整来源，或同一个注解类型包含当前尚不支持的嵌套默认值
- **THEN** 原始 interface 列表 SHALL 仍见于结构化报告；头部修复 MUST 不伪称已恢复嵌套默认值，也不得从 class 文件中删除该事实

### Requirement: 已证 else-if 链的源码拼写

当一个已恢复的 `If` 语句的 else 正文恰为一个直接子 `If` 时，系统 SHALL 将两层语句写成 Java 8 `else if` 链，且 MUST 保留各条件的原求值次序、每个子语句的物理来源、source-map 覆盖、预算和停止语义。该呈现 MUST NOT 改动 CFG、SSA 或 AST。无法满足单子 `If` 形状时，系统 SHALL 保持现有 else 块拼写。

#### Scenario: 连续三个 else-if 条件

- **WHEN** `ChainOnly.chain` 的四次依序 `matches` 形成单子 `If` 链，默认分支另有一次 `hits += 10`
- **THEN** Jarde 完整类源码 SHALL 含三个 `else if`；原 class、固定 JADX、Jarde 的完整 Java 8 源码重编和验证运行 MUST 逐字同为五行 `10:1`、`20:2`、`30:3`、`40:4`、`10:14`

#### Scenario: else 块不只是一个直接 If

- **WHEN** else 正文有两个以上语句，或唯一语句是 fallback、guard、循环、赋值或其它非 `If` 节点
- **THEN** 系统 MUST NOT 将其压成 `else if`；原来源和语句顺序 MUST 保持

#### Scenario: 子条件的来源与停止

- **WHEN** 一条 `else if` 链包含多个各自有物理锚点的子 `If`，或 emitter/source-map replay 遇到预算停止或取消
- **THEN** 每个子条件 SHALL 保留自己的来源 span 与计费；停止时 MUST NOT 发布截断的完整源码或伪造缺失 span

### Requirement: Proven statement-only unit field updates use Java update operators

当同次字段与 SSA 证据证明本类 `int` 字段只被读取一次、与常量 1 作准确加法或减法并写回同一字段，且更新结果没有返回或其它消费者时，Java 8 恢复 SHALL 能分别写成后缀 `++`/`--`。输出 MUST 保留字段身份、接收者求值次数、读写顺序与来源；不得把未证的重复字段访问或有结果消费者的表达式视为单位更新。

#### Scenario: Current-instance increment

- **WHEN** 无 handler 的完整单块只执行当前实例准确 `int` 字段的单次加一和写回，随后无值返回
- **THEN** 恢复 SHALL 输出该字段的一次 `++` 语句，完整类 SHALL 以 Java 8 重编并在验证运行中得到与原 class 相同的字段状态

#### Scenario: Same-class static decrement

- **WHEN** 同等完整证据只执行本类非 volatile 静态 `int` 字段的单次减一和写回，随后无值返回
- **THEN** 恢复 SHALL 输出该静态字段的一次 `--` 语句，且不得多执行字段读写

#### Scenario: Member, value flow, or effect is unproved

- **WHEN** 读写字段身份/宽度不同、接收者不是已证明的当前实例/本类静态 owner、字段为 volatile、旧值或更新值还有消费者、链中插入效果或异常范围不完整
- **THEN** 恢复 MUST NOT 输出此首片的后缀语句，并 MUST 保留现有投影或可定位拒绝

#### Scenario: Budget or cancellation stops proof

- **WHEN** 同次证明或原子发射因预算/取消停止
- **THEN** 恢复 MUST NOT 发布半条更新或丢失字段效果，且 SHALL 按现有执行状态报告停止

### Requirement: Proved member type names in local declarations

系统 SHALL 在选定物理类的成员关系、类型身份及其 Java 源路径唯一且完整时，为局部声明使用可解析的 `Outer.Member` 类型名。该源级拼写 MUST 不改变局部值的原始 JVM 类型、写入/读取关系、声明位置、物理来源或其他类型出现位置的语义；不得仅凭 `$` 字符或目标类简单名推断成员关系。

#### Scenario: Local declaration beside qualified member construction

- **WHEN** 根类与非静态成员类已证明可组成同一源码家族，局部槽的准确成员类型与已证源路径一致，右侧是已证 `outer.new Member()`
- **THEN** 完整类源码的局部声明使用与嵌套声明一致的 `Outer.Member` 类型名，原/JADX/Jarde Java 8 重编后的值、分派和效果顺序一致

#### Scenario: Declaration in a for header or hoisted region

- **WHEN** 同一准确成员类型的局部声明位于循环头或提升后的区域
- **THEN** 该声明与普通语句使用同一已证源名且来源范围仍落在正确的物理方法和 BCI

#### Scenario: Unproved or conflicting source name

- **WHEN** 源路径缺失或不唯一、选定定义有歧义、成员类型的泛型源实参未证明，或类型不是该准确物理成员
- **THEN** 系统 MUST 不发布猜测的成员类型名；已有物理文本和拒绝/降级状态保持可追踪，预算/取消不得留下部分改写

#### Scenario: Other binary dollar names

- **WHEN** 一个独立顶级类的合法名称含 `$`，或成员类的二进制名与另一个选定类型相似
- **THEN** 没有对应成员关系证明的类型声明 MUST 保持原来的准确类型，不被批量改成点分层级

### Requirement: The instance receiver is spelled by its identity

呈现层 SHALL 把非 `static` 方法（构造器包含在内）的槽位 0 按 JVMS 定义的接收者呈现，而不是按槽位序数或调试名呈现：该槽位的读取、实例字段访问与实例方法调用 MUST 写成 `this`（`this.f`、`this.m()`、作为实参时写 `this`）。接收者身份 SHALL 由该成员自己的 `ACC_STATIC` 事实单独判定，MUST NOT 依赖 `LocalVariableTable` 的存在、缺失或其内容；调试表把槽位 0 命名成什么（包含 `this` 这一关键字）MUST NOT 导致别名为 `this_` 一类拼写。

其它槽位的命名规则 MUST 保持不变：参数槽位使用调试名，缺少证据时写 `arg<slot>`；局部槽位使用调试名，缺少证据时写 `local<slot>`；不可拼写的名字仍按既有确定性别名规则处理。MUST NOT 为旧拼写保留兼容开关，MUST NOT 在同一产物里对同一接收者混用两种拼写。

#### Scenario: An instance method with debug information names its receiver

- **WHEN** 一个非 `static` 方法带有声明槽位 0 的 `LocalVariableTable`（例如名字为 `this`），且其字节码读取该槽位上的字段
- **THEN** 文本 MUST 写成 `return this.field;` 形态，MUST NOT 写成 `this_.field` 或 `arg0.field`；该成员其余槽位的命名与改动前一致（C01；A10）

#### Scenario: An instance method without debug information still names its receiver

- **WHEN** 同一个实例方法没有 `LocalVariableTable`
- **THEN** 接收者 MUST 仍写成 `this`，而参数按既有规则写成 `arg<slot>`（槽位序数不含接收者以外的含义）；MUST NOT 出现把接收者写成 `arg0` 的文本（C01；A10）

#### Scenario: A static method is untouched

- **WHEN** 一个 `static` 方法的槽位 0 是普通参数
- **THEN** 命名 MUST 保持既有规则（调试名或 `arg0`），MUST NOT 写成 `this`（C01）

#### Scenario: Receiver expressions keep their grouping and evaluation

- **WHEN** 呈现把子表达式写在调用或字段读取的接收者位置，或以接收者自身作为实参
- **THEN** 既有 receiver 分组与求值位置要求 MUST 继续成立：文本 MUST 解析回同一棵树，MUST NOT 因本要求改变括号、操作数顺序或求值点（C03；A13）

#### Scenario: A receiver that was never read is not invented

- **WHEN** 某方法的字节码从未读取槽位 0
- **THEN** 呈现 MUST NOT 为写 `this` 而新增任何读取或语句；本要求只改变该槽位被写出时的拼写（C03）

### Requirement: 同步区域后已证明的局部槽位复用

当 Java 8 class 的一个局部槽位先保存已恢复同步区域的监视器或清理临时引用，随后保存循环整数，且完整控制流与值来源证明两个生命周期不重叠时，源码恢复 SHALL 把它们当作不同局部变量。后续整数声明、读写及返回 SHALL 可编译且与原 class 的值和异常行为一致。证据不足时 MUST 保留可定位的保守拒绝，不得把引用与整数伪装成同一 Java 变量。

#### Scenario: 同步区域后循环复用监视器槽位

- **WHEN** Java 8 `-g:none` class 在 `synchronized` 中赋值一个随后用于循环上界的局部值，监视器及清理临时引用的槽位在同步区域结束后被复用为循环整数，且所有正常和异常路径均证明此前引用已结束
- **THEN** 完整类源码 SHALL 通过 `javac --release 8` 重编及 `java -Xverify:all`，循环零次和多次时的输出与原 class 一致；同步区域的监视器清理仍只执行原有次数

#### Scenario: 引用可能跨边界存活

- **WHEN** 同槽位的先前引用仍可能被后续路径读取、加载值仍留在操作数栈、异常处理器可从后续生命周期进入，或控制流可回到先前访问
- **THEN** 恢复 MUST NOT 将该槽位分割为两个可发布的 Java 局部；拒绝范围、相关 BCI 与物理来源 SHALL 可定位

#### Scenario: 预算或取消中断证明

- **WHEN** 生命周期和区域证明在预算耗尽或取消时停止
- **THEN** 恢复 MUST 保留既有停止状态与物理来源，MUST NOT 发布只完成一侧声明的源码

### Requirement: Disjoint ordinary reference lifetimes retain separate source variables

无调试局部表的普通方法中，同一非参数、非守卫头部槽先后持有至少两种有明确来源、可拼写的引用类型，且每个读取能唯一归属一个写入段、旧值没有跨段消费者、正常流不能从后段返回前段时，恢复 SHALL 分别呈现这些生命周期的声明、类型和名称。完整源集 SHALL 可以独立 Java 8 重编，验证运行的输出、返回值和副作用顺序 SHALL 与原类一致。引用类型之间的继承关系 SHALL NOT 被当作生命周期证明。

#### Scenario: Array followed by collection without debug information
- **WHEN** 完整类的方法先遍历存于局部槽的 `int[]`，该值已死后同槽存入 `ArrayList` 并调用其方法，且满足上述正常流证明
- **THEN** 输出 SHALL 分别声明数组与集合，后段 SHALL NOT 沿用数组名称或类型，完整类 SHALL 独立重编并以 `-Xverify:all` 运行一致

#### Scenario: Ordinary objects and arrays have the same lifetime rule
- **WHEN** 无调试信息完整类包含可证明的 String→StringBuilder、String→数组、Deque→StringBuilder、List→Map、Map→StringBuilder、StringBuilder→数组或 String→Queue 两段槽复用
- **THEN** 各输入 SHALL 分段并独立重编运行一致，真 javac 8 与 javac 23 的 Java 8 产物 SHALL 按相同证据规则处理

#### Scenario: Unsupported evidence cannot create a new lifetime
- **WHEN** 读取无唯一写入归属、旧值跨段存活、跨段 phi、后段能返回前段、存在异常/call-context 边，或类型仅为未知/null 时
- **THEN** 新规则 SHALL 不发布分段，既有可恢复结果或拒绝及来源 SHALL 保持；SHALL NOT 以 BCI 顺序、局部名或扩大为 Object 来替代证明

#### Scenario: Established naming and allocation paths retain their behavior
- **WHEN** 输入已由不同名 LVT、数组间分段、Ref/Int 或证过的 monitor 分段呈现，或只是同类型重复赋值、参数/receiver、资源头部、同名 LVT
- **THEN** 本次普通引用规则 SHALL 不改变已有源文本及拒绝边界，SHALL NOT 以此宣称同名 LVT 已恢复

#### Scenario: Stop before publication has no partial identity change
- **WHEN** 分段证明遇到预算耗尽或取消
- **THEN** 操作 SHALL 沿既有停止路径报告，SHALL NOT 发布身份已拆分但名称或声明未完成的成功正文；essential 与 all 证据 SHALL 得到同一源文本

### Requirement: Immediate functional receivers have a Java target type

系统 SHALL 在已验证的 Java 8 lambda 或方法引用所生成的函数对象立即接收接口调用时，输出具有该函数式目标类型且可由 Java 8 编译的表达式。调用的目标方法、参数求值次数与顺序、返回值和异常 MUST 与原 class 一致；MUST NOT 仅以“正文零引用”证明源码可编译。

#### Scenario: Array constructor reference is immediately applied
- **WHEN** `int[]::new` 产生的 `IntFunction` 立即调用 `apply`，并由调用者检查返回数组的类型
- **THEN** 完整恢复类 SHALL 编译，零长度、正长度及负长度输入 SHALL 与原 class 分别得到同样长度或 `NegativeArraySizeException`

#### Scenario: Ordinary method reference is immediately invoked
- **WHEN** `Math::abs` 产生的 `IntUnaryOperator` 立即调用 `applyAsInt`
- **THEN** 完整恢复类 SHALL 编译，正数、零及负数的结果 SHALL 与原 class 相同；方法引用 MUST NOT 裸露为不能接后缀调用的 Java 文本

#### Scenario: Bound local control remains unchanged
- **WHEN** 相同数组构造器引用或方法引用先存入有类型的局部，再调用其接口方法
- **THEN** 完整恢复类 SHALL 继续编译执行，并保留局部求值、异常及调用顺序；MUST NOT 因修复即时接收者而增加无依据的检查或重复调用

### Requirement: Immediate functional typing remains proven and attributable

目标类型缺失、不是可拼写的函数式引用类型、或无法证明即时接收者满足被调用成员的类型要求时，系统 MUST 明确拒绝该结构，保留真实函数对象创建与调用的来源，MUST NOT 猜测强制转换。可恢复情形的正文和来源 SHALL 遵守既有预算、取消和证据选择契约。

#### Scenario: Functional target is not proved
- **WHEN** 恢复只知某值来自函数式工厂，却无法证明其 Java 目标类型与当前接口调用相容
- **THEN** 系统 SHALL 拒绝发布正常的即时调用正文，并在 fallback 中保留工厂与调用的物理来源

#### Scenario: Complete evidence traces creation and consumption
- **WHEN** 同一个已证明的即时调用分别请求 essential 与完整证据
- **THEN** 两次正文 SHALL 相同，完整证据 SHALL 保留真实工厂和调用的 BCI/成员来源，MUST NOT 虚构运行时 `checkcast` 指令

#### Scenario: Budget or cancellation stops atomically
- **WHEN** 接收者类型补足、表达式发射或来源构造触发预算耗尽或取消
- **THEN** 系统 SHALL 按现有停止契约响应，MUST NOT 发布一半已加目标类型、一半仍为非法裸露 lambda/方法引用的正常正文

### Requirement: Proved synthetic bridges hide alongside metadata-bearing targets and visibility forwards

当闭合归档中的 `ACC_SYNTHETIC | ACC_BRIDGE`（`public`、`protected` 或包级）方法经证明严格转发至携带标准源码元数据（签名、异常、注解、参数名、`Deprecated`）的同类型协变/擦除目标（桥异常声明属于已解析父契约或目标异常），或转发至同包非 `public` 直接父类的 `public` 非静态非终态方法，且该桥自身引用的类型与父契约闭合时，恢复流程 SHALL 隐藏该桥方法；缺失桥自身依赖、桥独有异常、未知属性或跨越中间父类的转发 MUST 被拒绝。

#### Scenario: Generic covariant bridge with narrowed throws or unrelated missing dependency hides cleanly

- **WHEN** 类在闭合归档中实现泛型父类或接口并声明带 `Signature`、`Exceptions`、注解或 `MethodParameters` 的重写方法（即使类内其他无关成员引用缺失外部类型）
- **THEN** 恢复产物 SHALL 仅输出真实源码方法而不产生重复签名声明，经重编译执行后行为与原始类一致

#### Scenario: Package-private superclass visibility bridge hides without breaking callers

- **WHEN** `public` 类继承同包非 `public` 直接父类并通过 `invokespecial` 生成不变签名可见性桥转发至父类的 `public` 实例方法
- **THEN** 恢复产物 SHALL 隐藏该可见性桥，且跨包调用方与同类调用方经重编译执行后均与原始类一致

#### Scenario: Bridge with bridge-only exception or grandparent skip stays declared

- **WHEN** 合成桥方法携带父契约与目标均未声明的异常或未知属性，或通过 `invokespecial` 越过直接父类转发
- **THEN** 恢复流程 MUST 拒绝隐藏该桥方法

### Requirement: Modern nestmate and inherited-helper enum constant subclasses fold cleanly

当枚举常量匿名子类经构造器、静态初始化及引用普查证明无外部逃逸引用时，恢复流程 SHALL 同时支持 Java 8 合成桥构造器、JDK 11+ Nestmate 私有直调构造器（含顶层枚举与共享外层 `NestHost` 的嵌套枚举）、JDK 17+ 隐式 `PermittedSubclasses` 以及常量体自身经子类名调用继承自父枚举的静态辅助方法，并将常量体折叠进父枚举；破损的 Nestmate 互证、未证额外 `PermittedSubclasses`、外部调用或 `getstatic` 子类名泄漏 MUST 被拒绝。

#### Scenario: Enum constant bodies calling parent static helpers or compiled with JEP 181 fold and recompile

- **WHEN** 顶层或嵌套枚举包含带方法体的常量子类（调用父枚举静态辅助方法，或由 JDK 11+ / JDK 17+ 以 Nestmate 与隐式 `PermittedSubclasses` 编译）
- **THEN** 恢复产物 SHALL 将全部已证常量体折叠进父枚举声明，经重编译执行及反射校验后与原始类一致

#### Scenario: Broken nest reciprocity or unproved external use refuses enum folding

- **WHEN** 枚举常量子类缺失互证 `NestHost`/`NestMembers`、版本低于 Nestmate 却省略桥构造器、存在外部引用或 `PermittedSubclasses` 含未证子类
- **THEN** 恢复流程 MUST 拒绝折叠该枚举常量体并保持保守输出

### Requirement: Parameterized super and this constructor calls type arguments against substituted formals

当已证参数化子类或泛型类在构造器中调用 `super(...)` 或 `this(...)` 且目标构造器签名可按替换后形参唯一证明时，恢复流程 SHALL 按替换后形参类型降低实参，消除破坏编译的擦除父类强转，同时保留必要的多态 `null` 消歧强转与物理下转；若因缺失基类/JDK 依赖而无法证明 `super(...)` 兼容，MUST 回滚已发布的参数化父类头以维持类头与构造调用一致可编译。

#### Scenario: Parameterized subclass super constructor compiles without erased superclass cast

- **WHEN** `final` 子类继承参数化父类（如 `extends NumberRange<Double>`）且在具备所需父类与标准库头信息时调用 `super(a, b, null)`
- **THEN** 恢复产物 SHALL 生成合法的 `super(a, b, null)` 而不插入非法 `(Number)` 强转，经重编译执行后与原始类一致

#### Scenario: Unproved super constructor rolls back published parameterized superclass header

- **WHEN** 在缺失标准库头的独立归档模式下无法证明参数化父类的 `super(...)` 实参兼容性
- **THEN** 恢复流程 MUST 回滚父类泛型实参为原始父类声明，不得同时输出参数化父类头与擦除强转 `super(...)`

#### Scenario: Overloaded constructor null disambiguation and raw superclass casts stay preserved

- **WHEN** 父类或同类存在接收不同引用类型的重载构造器并以 `null` 调用，或子类以原始类型继承泛型父类
- **THEN** 恢复产物 SHALL 保留精确的消歧强转（如 `(Comparator<Double>) null`）或原始擦除语义，重编译不得产生重载歧义

### Requirement: External static calls do not spuriously reject same-named generic array method declarations

当类内静态泛型数组方法（如 `<T> T[] fill(T[], T)`）的字节码调用其他类的同名 `invokestatic`，且通过 `final`/接口类语义、物理定义解析或非本类 `java/*` 命名空间证明该调用不可能解析回本类时，恢复流程 SHALL 解除伪重载耦合并恢复完整泛型方法声明；同时 SHALL 支持具象异常与经 `Throwable` 子类型证明的 `throws` 类型变量，拒绝非 `final` 类未解析外部子类调用或伪造非 `Throwable` 异常变量。

#### Scenario: Generic array static helper calling Arrays.fill preserves caller compatibility

- **WHEN** `final` 工具类声明 `public static <T> T[] fill(T[] a, T val)` 且内部调用 `java.util.Arrays.fill` 并与原生类型 `fill` 重载共存
- **THEN** 恢复产物 SHALL 还原 `<T> T[] fill(T[], T)`，且独立调用方 `String[] s = Fill.fill(new String[2], "a")` 针对重编译类库能够通过 `javac` 编译并运行一致

#### Scenario: Non-final class unresolved external static call and forged non-Throwable throws are refused

- **WHEN** 非 `final` 非接口类内存在指向未解析外部非 `java/*` 类的同名 `invokestatic`，或字节码声明 `throws T` 但类型变量 `T` 未证明为 `Throwable` 子类型
- **THEN** 恢复流程 MUST 保持保守拒绝，不得跳过潜在子类静态解析或生成非法 `throws` 声明

### Requirement: Multi-catch and structured TWR with enclosing catches preserve exception semantics

当字节码表达多异常捕获（含搭配 `finally`）且各异常类型经继承层次证明两两不存在父子关系、异常表顺序一致且捕获参数在处理器内未被重新赋值时，恢复流程 SHALL 还原合法的多异常捕获并拒绝含父子关系、未证层次或重赋值参数的合并。对含分支/抛出主体与结构化外层 `catch` 的 `try-with-resources`（兼容 JDK 8 与 JDK 9+ 形态），恢复流程 SHALL 保留关闭顺序、主异常与压制异常语义及资源作用域边界。

#### Scenario: Multi-catch with finally and local cleanup compiles and matches original execution

- **WHEN** 方法在 `try` 内抛出多种互无父子关系的受检或非受检异常、由同一多异常处理器捕获并在 `finally` 中操作外层局部变量后返回最终结果
- **THEN** 恢复产物 SHALL 保留完整多异常捕获、`finally` 清理与返回路径，经重编译执行后各异常分支返回值与原始类一致

#### Scenario: Subtype pair or reassigned catch parameter refuses union multi-catch

- **WHEN** 共享同一异常处理器入口的异常列表包含存在父子关系的异常类型，或在处理器体内对捕获参数槽再次赋值
- **THEN** 恢复流程 MUST 拒绝将其合并为单个 `|` 多异常捕获子句，且 MUST NOT 生成因异常已被捕获而编译失败的顺序重复捕获

#### Scenario: Branching TWR with structured enclosing catch preserves suppressed exceptions across compilers

- **WHEN** `try-with-resources` 主体包含条件抛出且外层带有含分支逻辑的 `catch`（无论由 JDK 8 还是 JDK 9+ 编译器生成）
- **THEN** 恢复产物 SHALL 正确还原资源关闭与主/压制异常关系，且资源与外层捕获复用同一本地槽时仍可重编译并与原类输出一致

### Requirement: Conditional and unconditional abrupt finally blocks preserve override semantics

当 `finally` 的正常副本与异常副本在控制流结构、副作用和提前退出上同构（含条件分支提前 `return`/`throw`、无条件提前终止、仅抛异常 `try` 以及嵌套在外层 `try/catch` 内）且未读取被捕获异常时，恢复流程 SHALL 还原该 `finally`；对无条件终止 `finally` 还 MUST 确认不会导致后续语句或循环更新不可达。非同构副本、读取捕获异常或静默吞掉异常的处理器 MUST 被拒绝。

#### Scenario: Conditional abrupt finally overriding return or throw inside outer catch matches execution

- **WHEN** `try` 内的 `return` 或 `throw` 经过条件分支可提前 `return`/`throw` 的 `finally`（包括嵌套于外层 `try/catch` 内）
- **THEN** 恢复产物 SHALL 保留 `try` 副作用与条件覆盖行为，重编译执行在覆盖与不覆盖两种分支下的返回值和副作用顺序均与原始类一致

#### Scenario: Non-isomorphic finally or unreachable trailing statement is refused

- **WHEN** 异常路径 `finally` 副本读取捕获异常对象或与正常路径副作用/返回值不同构，或无条件终止 `finally` 后存在可达后续语句或循环更新
- **THEN** 恢复流程 MUST 拒绝将其折叠为该 `finally` 结构，不得产出改义或因不可达语句而编译失败的源码

### Requirement: Nested loop transfers across fragmented exception guards preserve cleanup and target ownership

当嵌套循环内包含分段 `try/catch/finally`，且离开 `try` 或 `catch` 的每条正常跳转边均完整执行同构的 `finally` 清理副本后再转向目标外层循环的 `continue`、`break` 或正常合流点时，恢复流程 SHALL 消除多跳捕获合流引起的误报不可归约，并准确还原带标签或不带标签的 `break`/`continue`；绕过 `finally` 清理或跳入保护区中段的边 MUST 被拒绝。

#### Scenario: Labeled break and continue from inner loop through try-catch-finally execute identically

- **WHEN** 嵌套循环的内层循环位于 `try/catch/finally` 保护区内，并经各自的 `finally` 清理副本执行指向外层循环的 `continue` 与 `break`
- **THEN** 恢复产物 SHALL 还原正确的内外层标签跳转与清理执行次数，经重编译执行后在所有分支输入下与原始类行为一致

#### Scenario: Jump bypassing finally cleanup or targeting protected interior is refused

- **WHEN** 循环内的跳转边直接离开 `try` 或 `catch` 保护区而未执行同构 `finally` 清理，或从外部跳入保护区内部基本块
- **THEN** 恢复流程 MUST 拒绝将其归约为结构化 `break`/`continue`，不得在重编译产物中凭空注入额外清理或破坏控制流等价性

### Requirement: Slot overwrites with live pre-update values preserve Java left-to-right evaluation order

当同一基本块内对局部或参数槽的覆写发生在该槽旧值仍被间接表达式消费之前（含 `dup`、`long`/`double` 宽槽与 `byte`/`short`/`char` 窄转型自增）且终端消费者表达式树闭合可恢复时，恢复流程 SHALL 按字节码顺序以写前快照局部保存旧值并保持从左到右求值与副作用顺序；跨短路门（`&&`/`||`/`?:`）提升或兄弟操作数不可证时 MUST 拒绝提前产出悬挂快照。

#### Scenario: Complex chained postfix and inline assignment match original evaluation order

- **WHEN** 方法执行 `int y = x + (x = 10) + x`、带副作用调用的 `x + (x = bump(10)) + x`、`x++ + ++x + x`、`long`/`double` 或 `byte` 写前存活读取
- **THEN** 恢复产物 SHALL 严格保持左到右求值顺序与副作用日志，重编译执行后结果与原始类一致

#### Scenario: Short-circuit arm and unprovable sibling do not hoist or leak snapshot declarations

- **WHEN** 写前存活局部读取位于 `&&`/`||`/`?:` 短路右臂内，或其终端消费表达式包含不可证兄弟操作数
- **THEN** 恢复流程 MUST NOT 将快照提升至短路门前执行，亦不得在拒绝分支旁残留未消费的孤立声明

### Requirement: Array compound and postfix updates evaluate base and index exactly once

当字节码通过 `dup2`、`dup_x2` 或 `dup2_x2` 实现数组复合赋值（全部 11 种复合运算符，含带 `i++` 后缀下标及 `byte`/`short`/`char`/`long`/`double` 元素类型）或表达式位前/后缀自增自减时，恢复流程 SHALL 保证数组引用与下标仅求值一次并保持 JLS 异常触发顺序；非单次求值双加载、操作数颠倒、缺失窄转型或跨写入重排的反例 MUST 被拒绝或安全回退。

#### Scenario: Array compound and expression-position postfix preserve single evaluation and side effects

- **WHEN** 方法执行 `a[i++] += bump(5)`、`a[i++] += a[i++]`、窄整型或 `long[]`/`double[]` 的 `a[i]++` / `++a[i]` / `(a[i] += v)`
- **THEN** 恢复产物 SHALL 保证数组与下标表达式仅求值一次且空指针/越界异常与副作用顺序与原始类完全一致

#### Scenario: Forged dup2 wiring or missing narrow cast refuses compound folding

- **WHEN** 字节码对数组和下标做两次独立求值、破坏 `dup2`/`dup2_x2` 同一性、颠倒非交换运算符或缺失窄数组截断指令
- **THEN** 恢复流程 MUST 拒绝将其错误折叠为单次求值数组复合或自增表达式

### Requirement: Disjoint catch-slot reuse and native Java 8 enum switch maps compile and fold cleanly

当多个互不嵌套且各自不逃逸的顺序 `try/catch` 处理器复用同一局部槽时，恢复流程 SHALL 在各 `catch` 头独立声明而不提升遮蔽（嵌套复用与逃逸读取仍 MUST 拒绝）。当原生 Java 8 枚举内联初始化 `$VALUES`（含自定义构造器与常量子类转发）并配合合法 `NoSuchFieldError` `$SwitchMap` 映射时，恢复流程 SHALL 折叠为枚举 `switch`，且独立辅助类在未证零外部引用时保持合法可编译输出。

#### Scenario: Sequential try-catch clauses and Corretto 8 enum switch maps compile and match execution

- **WHEN** 类包含多个顺序 `try/catch` 复用捕获槽（包括原生 Java 8 编译器生成的 `$SwitchMap` 初始化器与带常量体枚举的 `switch`）
- **THEN** 恢复产物 SHALL 合法还原各顺序 `catch` 头与已证枚举 `switch`，经双编译器重编译执行后与原始类输出完全一致

#### Scenario: Nested catch slot reuse or corrupted switch-map initializer is refused

- **WHEN** 嵌套 `catch` 子句复用同一局部槽、捕获参数逃逸出 `catch` 作用域，或 `$SwitchMap` 捕获非 `NoSuchFieldError`、含非空捕获体或破坏序数转发
- **THEN** 恢复流程 MUST 拒绝该捕获槽复用或枚举 `switch` 折叠并保持保守输出

### Requirement: Verified core JDK direct-parent tables resolve common standard subtypes under clean absence

当运行环境证明目标与源类型在当前加载域内均干净缺失且搜索边界闭合时，平台直接父类型表 SHALL 覆盖经对应发行版 JDK 类文件核验的核心标准包（`java/io` 流与读写器、`java/lang`、`java/math`、`java/nio`、`java/util` 集合、`java/util/concurrent`、`java/net`、`java/time` 及其闭合的公共标准父接口）直接父类与接口关系。各发行版表 MUST 保持严格字典序、全表闭合与逐版本独立核验，MUST NOT 覆写环境实际已提供的物理类头或放宽静态底线版本门控。

#### Scenario: StringReader to Reader resolves under PlainJar without external JDK headers

- **WHEN** `PlainJar` 模式下的方法在 Java 8 或 Java 23 `RuntimeProfile` 中将 `new java.io.StringReader(...)` 传入形参为 `java.io.Reader` 的方法
- **THEN** 平台直接父类型表在确认环境干净缺失后证明 `java/io/StringReader <: java/io/Reader` 关系，方法成功恢复为 `Structured` Java 源码而非降级 `@bytecode`

#### Scenario: Release-specific hierarchy differences stay isolated per JDK version

- **WHEN** 某标准类型在 Java 8 与 Java 23 具有不同的直接父接口（如 Java 21+ 新增 `SequencedCollection` 或 Java 12+ 新增 `ConstantDesc`/`Constable`）
- **THEN** Java 8 表仅声明 Java 8 实际类头父接口，Java 23 表仅声明 Java 23 实际类头父接口，绝不跨版本混用
