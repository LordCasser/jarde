# recovery-validation Specification

## Purpose
建立以语料、重编译和受控行为对照为基础的 Java 8 recovery 质量门槛，明确语法、验证、可读性和语义等不同承诺。

## Requirements

### Requirement: Separate representation and validation statuses

每个 source result SHALL 独立返回 representation（Java/Bytecode/Mixed）、quality（Structured/Conservative/Fallback）、syntax_status（Checked/Unchecked/NotJava）、compile_status（NotAttempted/Compiles/Failed）、semantic_validation（LocalInvariants/FixtureDifferential/Unproven）、verification（Performed/NotPerformed/Failed）、recovery profile、coverage 和 diagnostics；`Mixed` 只表示 representation，禁止把它当作 quality。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统发布 source result 或验收返回值、可观察行为与 fallback 来源
- **THEN** 系统 MUST 满足以下全部约束：

每个 source result SHALL 独立返回 representation（Java/Bytecode/Mixed）、quality（Structured/Conservative/Fallback）、syntax_status（Checked/Unchecked/NotJava）、compile_status（NotAttempted/Compiles/Failed）、semantic_validation（LocalInvariants/FixtureDifferential/Unproven）、verification（Performed/NotPerformed/Failed）、recovery profile、coverage 和 diagnostics；`Mixed` 只表示 representation，禁止把它当作 quality。未实际编译时 compile_status MUST 为 NotAttempted；只通过局部不变量可记录 LocalInvariants，受控语料对照通过才记录 FixtureDifferential，无相应证据时记录 Unproven。生成 Java 文本不得自动意味着可重编译或语义等价。验收 SHALL 独立核对已知反例的返回值/可观察行为与 fallback 的生产者来源完整性；语义已知错误的输出不得因 Unproven 或既有门禁绿色被计为完成。

#### Scenario: 完整契约 2

- **WHEN** 系统发布 source result 或验收返回值、可观察行为与 fallback 来源
- **THEN** 系统 MUST 满足以下全部约束：

每个平面 SHALL 只被读作它自己的结构性问题：representation 说明表示形态，quality 说明区域结构的强度，syntax/compile/semantic/verification 各自说明对应证据是否存在，coverage 与 execution 说明工作范围与完成度，content 说明交付物是否含发射语句。任意组合——包括 quality=Structured、content=contains_statements、execution=complete、coverage=CompleteWithinSchema 且无诊断同时成立——MUST NOT 构成语义等价或值正确的声明；已知反例中存在这样同时成立、却计算了与字节码不同值的产物。需要语义证据的调用方 MUST 执行受控编译/执行对照，或把产物当作假设并保留其未证明状态；MUST NOT 用任一平面组合代替该动作。


#### Scenario: Structured output cannot compile

- **WHEN** 恢复结果可读但包含 Java 无法表达的名称或控制结构
- **THEN** 结果保留 representation=Java 或 Mixed、按结构化程度设置 quality=Structured/Conservative/Fallback，并设置 syntax_status=NotJava、compile_status=NotAttempted、semantic_validation=Unproven、verification=NotPerformed；只有实际执行编译且失败时才使用 compile_status=Failed，不宣称 Java 8 可重编译

#### Scenario: Complete scan with fallback quality

- **WHEN** 完整扫描成功但某些区域只能保留低级结构
- **THEN** 结果可为 representation=Mixed、quality=Fallback，同时 coverage=CompleteWithinSchema；quality 不得改写为 Partial

#### Scenario: Controlled fixture equivalence

- **WHEN** 受支持 fixture 在隔离环境通过重编译和输入输出/异常对照
- **THEN** 仅该 fixture/profile 记入已验证覆盖，不能把单个样本推广成所有合法 JVM 方法

#### Scenario: Determinism excludes only observed elapsed time

- **WHEN** 同一输入、profile 和 limits 的受控恢复重复完成，且未触发 elapsed 截止或外部取消
- **THEN** 确定性比较 SHALL 仅剔除观测的 elapsed_millis，保留其余结果、origin、diagnostics、rules、顺序和预算计数字段；0/1 ms 时钟抖动不能成为测试假红，也不能通过缩减比较字段掩盖真实差异

#### Scenario: Existing corpus passes but an independent counterexample fails

- **WHEN** 原有测试与 CI 全部通过，而独立编译输入证明生成结果值或可观察行为不同
- **THEN** 当前正确性验收 MUST 保持未完成，将反例纳入可重放回归；修正前不得把归档、Structured 或旧样本通过推广为该反例通过

#### Scenario: Fallback coverage names the observable producer

- **WHEN** 生成结果降级且原方法包含未呈现的可观察生产者
- **THEN** 验收 SHALL 核对该生产者确实出现在产物的可靠语句或低级引用中，并有对应物理 origin；仅证明原指令属于 CFG block，或字段识别记录中存在该 BCI，不能替代此项检查

#### Scenario: Structured is a structural claim

- **WHEN** 一份产物同时报告 quality=Structured、content=contains_statements、execution=complete 且没有诊断
- **THEN** 该组合 MUST NOT 被当作值正确或语义等价的证据；验收只能依赖受控执行对照或对相关操作数值/求值点的证明，已知反例表明这样的产物可以计算与字节码不同的值

#### Scenario: The caller's action instead of a plane combination

- **WHEN** 调用方需要语义等价或值正确的证据
- **THEN** MUST 执行受控编译/执行对照（仓库既有 P3 3.3 流程），或把产物记录为假设（semantic_validation=Unproven、verification=NotPerformed，并保留其结构化平面）；MUST NOT 以任一平面组合、诊断为空或样本曾经通过代替该动作

### Requirement: Published Java 8 support matrix

项目 SHALL 按 parse、X1、resolution、decompile-quality、output-level 发布 Java 8/历史 45–52 的支持矩阵，并明确代表性 javac/ECJ 与缺失依赖、混淆、无 debug、不可约 CFG 的降级。

#### Scenario: Unsupported compiler dialect

- **WHEN** 输入来自未验证的 Kotlin、Scala、Groovy、AspectJ、JSP 或字节码生成器模式
- **THEN** 使用 generic JVM/fallback 状态并注明 rule/profile，不根据 major 猜测唯一源码语言

### Requirement: Coverage metrics distinguish artifact content and validation

恢复评测 SHALL 分别报告请求适用范围、有产物、含语句、只有说明和停止数量，并注明分母与分类版本；MUST NOT 把 Produced 比例称为语句恢复率或行为正确率。文本、调用序列、字符串相似度 SHALL 各自报告有效 pair 数和排除原因。行为对照只为实际执行的受控 fixture 提供证据，不能由相似度或多数投票推导语义等价。

#### Scenario: Produced includes explanation-only outputs

- **WHEN** 一组请求产生含语句、仅解释及停止三种结果
- **THEN** 报告可对账的三类数量与 Produced 的合计；没有 Code 的方法单列适用状态，不用纯解释结果抬高语句覆盖

#### Scenario: Reference decompiler folds initializers

- **WHEN** 对照工具折叠 `<clinit>` 或省略隐式 `<init>`，且无法建立方法级 pair
- **THEN** 报告表示差异/未匹配范围，不自动计为任一引擎失败或正确，并从相应 pair 指标分母中明确排除

#### Scenario: Historical heuristic differs from structural classification

- **WHEN** 旧报告用去注释 token 判内容，新报告使用引擎 content
- **THEN** 保留旧分类定义并标明新版本，记录差异样例，不静默重写旧覆盖数字或把两者视为同口径

### Requirement: A signal is not an acceptable answer

恢复验收 SHALL 把「修正前以进程 signal 结束」的输入纳入永久回归，并在公开入口核对修正后得到的是报告。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统验收曾以进程 signal 结束的恢复输入
- **THEN** 系统 MUST 满足以下全部约束：

恢复验收 SHALL 把「修正前以进程 signal 结束」的输入纳入永久回归，并在公开入口核对修正后得到的是报告。该回归 MUST 在独立进程内运行这个输入，因为 signal 是进程级事实，进程内的断言捕获不到它。验收证据 MUST 是报告的 `outcome`、`execution`、诊断与 CLI 退出状态；MUST NOT 以「stderr 没有 stack overflow」「进程存活」或「日志里没有 abort」单独算作通过，也 MUST NOT 通过扩大预算、在测试外重跑或降低输入来绕过。修正前该回归 MUST 失败，且失败现象是 signal/无报告，而不是断言缺失或编译错误。

#### Scenario: 完整契约 2

- **WHEN** 系统验收曾以进程 signal 结束的恢复输入
- **THEN** 系统 MUST 满足以下全部约束：

对**深拼接链**这一族，输入 MUST 由受控、确定性的构造给出并直接产出字节：链长是本检查的参数（复核区间 N = 1536/2048 与更大规模都要跑），生成器能确定地给出它，而 `javac -J-Xss64m` 一类「放大编译器栈」的产出手段 MUST NOT 进入回归。生成器 MUST 点名它镜像的复现（同一 `StringBuilder` 链、同一 overload、同一直线、同一区间），库入口与进程入口 MUST 使用同一份字节。检查 MUST 在**子进程级**运行，并 MUST 覆盖 debug 与 release 两个构建：两个构建都 MUST 返回报告，正常完成与预算停止后的清理都 MUST 被覆盖，MUST NOT 出现 signal、空 stdout 或 abort。界与完成性 MUST NOT 依赖线程栈：检查 MUST 在默认栈上运行，MUST NOT 通过 `RUST_MIN_STACK`、大栈线程或等价手段取得结论——放大线程栈不是界的替代。修正前的 signal MUST 在 verification 里记录一次（命令、exit 状态、stderr 的栈溢出行与空 stdout 的事实），MUST NOT 变成常备断言——常备断言的对象是「返回报告」，不是崩溃。debug 与 release 两个构建边界的原始测量 MUST 分开记录：MUST NOT 用 release 对更深输入完成替代 debug 的 signal 证据，也 MUST NOT 用任一构建的完成深度代替界的依据。


#### Scenario: Counterexample fails on the pre-fix behaviour

- **WHEN** 在修正前的行为基线上运行该永久回归
- **THEN** 用例失败，失败现象是进程以栈溢出 signal 结束或没有可读报告；不得把「测试当时没跑」或「断言未写」当作这条证据（验收 A13、A14）

#### Scenario: Mutation restores the unbounded recursion

- **WHEN** 移除显式界（恢复无界递归）后重跑回归
- **THEN** 回归变红并复现 signal 现象；红必须来自该受控输入的进程层断言，不得用其他用例的红代替

#### Scenario: The post-fix stop is deterministic

- **WHEN** 同一受控 fixture 与默认预算重复运行修正后的实现
- **THEN** 停止的分类、位置与原因稳定可复核，不因线程栈大小、机器负载或进程内先后顺序改变；要求稳定的是界决定的停止，而不是修正前的 signal 时机

#### Scenario: Both entries answer

- **WHEN** 同一受控输入分别经库入口与 CLI 运行
- **THEN** 两侧都得到同源的非 Complete 报告与一致的停止分类；只检验库或只检验进程都不满足本要求（验收 A13、A14）

#### Scenario: The deep chain runs as a subprocess in both builds

- **WHEN** 深链输入经 CLI 在子进程内分别以 debug 与 release 构建运行
- **THEN** 两个构建 MUST 都返回报告：能呈现时是产物（CLI 的成功状态），不能呈现时是既有停止（CLI 的「执行未完整」状态）；MUST NOT 出现 signal 终止、exit 134、空 stdout 或 `fatal runtime error: stack overflow, aborting`。只检验其中一个构建 MUST NOT 被认为满足本要求（验收 A13、A14）

#### Scenario: Normal completion and a budget stop are both covered

- **WHEN** 同一深链输入在默认预算下运行一次，并在一个会让构建/发射中途停止的预算下再运行一次
- **THEN** 前者的报告 MUST 是产物或既有停止，后者的报告 MUST 是既有停止形态（`content = not_produced`、text 与段表为空）；两次运行都 MUST 正常退出、MUST NOT abort，后者的清理不遗留崩溃（验收 A13、A14）

#### Scenario: Mutation restores the chain's depth in the layer's representation

- **WHEN** 变异把片段表示退回左深 `Binary` 折叠（或任一使链长重新加深构造/发射/释放嵌套的实现）后重跑深链检查
- **THEN** debug 构建的子进程检查 MUST 变红，失败现象是 signal/abort 或 `stack overflow`（该变异恢复的就是修正前的形态）；MUST NOT 用其它用例的红代替；变异恢复后不遗留调试改动（验收 A13、A14）

#### Scenario: The check does not enlarge a thread stack

- **WHEN** 深链检查在门禁中运行
- **THEN** MUST 在默认线程栈上取得结论，MUST NOT 设置 `RUST_MIN_STACK`、把工作放到大栈线程或使用等价手段；「在放大栈下不 abort」MUST NOT 被当作本要求的证据（验收 A14）

#### Scenario: The pre-fix abort and the two build boundaries are one-time records

- **WHEN** change 的 verification 记录该输入修正前的失败
- **THEN** 记录 MUST 是命令、exit 状态、stderr 的 `has overflowed its stack`／`stack overflow, aborting` 行与空 stdout 的一次性事实，并分别记录 debug 的 signal 区间（1536/2048，1024 完成）与 release 的完成范围（2048–15000）；MUST NOT 把它写成常备断言，也 MUST NOT 用「进程仍然存活」或「stderr 没有溢出字样」代替修正后的报告断言（验收 A13、A14）

### Requirement: Presented arithmetic is accepted by an executed comparison

算术呈现的验收 SHALL 以受控执行对照为准：同一输入集合分别运行原 class 与呈现文本（或核对拒绝边界），并把原 class 自己的答案作为基准。对照 MUST 在隔离环境中运行受控 fixture，MUST NOT 执行未受控输入；MUST NOT 用单一样本、单一输入、quality/content/execution 平面或两侧共享同一错误的比较代替。任一分歧 MUST 使验收失败并指名输入、本方法与其对应 BCI；被拒绝而不是呈现的路径 MUST 以拒绝范围、被引用 BCI 与物理方法映射作为其边界证据。分组的验收同属本要求：写出子表达式的位置（调用/字段读取的 receiver、方法引用限定符、一元操作数与数组位置）MUST 由受控样本的编译/执行对照与精确文本断言覆盖，MUST NOT 以「所有表达式都经同一个打印臂写出」或归档 verification 的调用路径清单代替。

#### Scenario: A set of inputs, both sides

- **WHEN** 对照运行受控 fixture 的输入集合（含 `d = -1` 与至少一个正向输入）
- **THEN** 每个输入的返回值/可观察行为在两侧逐项比较并记录；`d = -1` 时原 class 的 `-1` 与呈现文本的 `-81` 是不可接受的分歧，必须被该对账捕获（验收 A13）

#### Scenario: The baseline driver states the original's answers

- **WHEN** 对照的基准侧运行原 class 自带的 driver
- **THEN** 基准输出被记录并与呈现侧逐项比较；基准 MUST NOT 来自呈现侧、恢复中间事实或人工复算的表达式

#### Scenario: A refused presentation passes only with its boundary

- **WHEN** 修正后该形状不再生成可执行文本，而是 Mixed/Fallback 的拒绝
- **THEN** 验收核对拒绝范围、被引用 BCI 与物理方法映射；仅「没有可执行文本」不构成通过，也没有产物可以在无证明的情况下声称结构化（验收 A13）

#### Scenario: Mutation restores the wrong presentation

- **WHEN** 变异恢复错误呈现（例如去掉外层运算的呈现）后重跑对照
- **THEN** 对照在至少一个输入上以值不同变红；变异恢复后树中不遗留调试改动

#### Scenario: Correct arithmetic stays accepted

- **WHEN** 无跨写入的嵌套算术、`p3-local-rewrite` 语料与既有 controls 在修正后运行
- **THEN** 它们保持原有的 Structured 呈现并通过既有执行对照；本修正 MUST NOT 用普遍拒绝换取反例通过（验收 A13）

#### Scenario: A grouped receiver is compared, not inferred

- **WHEN** receiver 分组的受控样本以同一输入集合（含 `("a", "bc")`）分别执行原 class 与呈现文本
- **THEN** 每个输入的返回值 MUST 相同；原 class 返回 `"bc"` 而呈现文本返回 `"ac"` 是不可接受的分歧，MUST 被对账捕获并指名输入、本方法与对应 BCI（验收 A13）

#### Scenario: Exact text states the received grouping

- **WHEN** 验收对 receiver 样本断言精确文本
- **THEN** 文本 MUST 含分组形态的接收者并 MUST NOT 含未分组的拼接形态（`arg0 + arg1.substring(1)`）；正向对照（本地/参数 receiver、嵌套调用 receiver、同一优先级内部子式）MUST 逐字保持原文本，只保留必要的一层括号（验收 A13）

#### Scenario: Mutation restores the receiver defect

- **WHEN** 变异恢复「打印 receiver 后直接追加 `.`」的行为后重跑精确文本回归与执行对照
- **THEN** 精确文本断言失败，且执行对照在 `("a", "bc")` 上以值不同（`"ac"` 对 `"bc"`）变红；红必须来自该受控输入，不得用其它用例的红代替；变异恢复后不遗留调试改动（验收 A13）

#### Scenario: One print arm is not position coverage

- **WHEN** 某个位置的覆盖声明只依据「所有表达式都经同一个打印臂到达文本」、打印臂的调用路径清单，或归档 verification 的覆盖面段落
- **THEN** 该声明 MUST NOT 被当作该位置已验收；该位置 MUST 有受控样本的编译/执行对照，或一条点名当前代码位置、说明该形态不可达的论证。归档 `fix-nested-arithmetic-value` 对「字段 receiver 等」的覆盖面声明即属此类不可用证据（验收 A13）

### Requirement: A boolean context's artifact compiles and agrees when executed

boolean 上下文的验收 SHALL 以「用本次运行自己的事实派生成员声明、把产物交给 javac 编译、并以同一输入集合执行两侧」为准（沿用既有 `tests/p3_execution_comparison.rs` 的包装器路径）。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统验收 boolean 上下文的恢复产物与拒绝区域
- **THEN** 系统 MUST 满足以下全部约束：

boolean 上下文的验收 SHALL 以「用本次运行自己的事实派生成员声明、把产物交给 javac 编译、并以同一输入集合执行两侧」为准（沿用既有 `tests/p3_execution_comparison.rs` 的包装器路径）。`Z` 返回与 boolean 条件样本的呈现文本 MUST 能在方法自己的 descriptor 下编译；两侧返回值 MUST 逐项相同。修正前的 `return 1;`/`return 0;` 与 `if (flag() != 0)` MUST 被记录为 javac 的拒绝，MUST NOT 因为该成员没有执行而被算作边界通过。MUST NOT 用 representation/quality/content/execution 任一平面或「文本看起来像 Java」代替编译与执行。选择拒绝的区域 MUST 以拒绝范围、被引用 BCI 与物理方法映射作为其边界证据。

#### Scenario: 完整契约 2

- **WHEN** 系统验收 boolean 上下文的恢复产物与拒绝区域
- **THEN** 系统 MUST 满足以下全部约束：

本要求同样覆盖**整数二元比较**这一族：验收 MUST 把 `if (1 == n)`、`if (0 < n)`、`if (1 < n)` 一类形状的呈现文本包进由本次运行事实派生的成员声明，交给 javac 编译，并以同一输入集合执行两侧。覆盖 MUST 包含常量在左与常量在右、相等与大小两个比较方向；MUST NOT 只以左操作数或单一比较方向作为本族的证据。修正前的 `if (true == arg0)`、`if (false < arg0)`、`if (true < arg0)`（`incomparable types`／`bad operand types` 一类 javac 拒绝）MUST 在 verification 里作为实测边界记录，不得作为通过；这是本项目上一轮 boolean 修正（`5a8c36a`）引入的回归，MUST NOT 被写成新发现。变异把字面量映射放回「先按值转换左操作数、再按测试形态取舍」的顺序 MUST 让本要求的至少一个已提交检查变红，失败现象是该形状的精确文本不符或 javac 拒绝；MUST NOT 用其它用例的红代替，变异恢复后不遗留调试改动。


#### Scenario: The artifact compiles under the member's own descriptor

- **WHEN** 两个缺陷形状的呈现文本包进由本次事实派生的成员声明（返回 `Z` 的 `isZero`、条件在 `parity`）
- **THEN** javac MUST 接受；修正前的 `return 1;`/`return 0;`（`int cannot be converted to boolean`）与 `if (flag() != 0)`（`incomparable types: boolean and int`）MUST 在 verification 里作为实测边界记录，不得作为通过

#### Scenario: Both sides return the same values

- **WHEN** 两侧以同一输入集合执行（至少含 `isZero(0)`/`isZero(1)` 与 `parity` 的正、负输入）
- **THEN** 每个输入的返回值 MUST 逐项相同；差异 MUST 使验收失败并指名输入、成员与对应 BCI（验收 A13）

#### Scenario: Mutation restores the untyped presentation

- **WHEN** 变异恢复「按值渲染、不按返回 descriptor 定型」或「条件只识别 boolean 参数」的行为后重跑已提交检查
- **THEN** 至少一个检查 MUST 变红，且失败现象是该形态在 javac 下的拒绝或精确文本不符；MUST NOT 用其它用例的红代替；变异恢复后不遗留调试改动

#### Scenario: Int-shaped controls stay int-shaped

- **WHEN** 真正 `int` 返回的方法、int 比较以及既有 boolean 参数路径在修正后运行
- **THEN** 它们 MUST 保持 `1`/`0`、`!= 0` 与 `if (arg0)` 的既有呈现并继续通过编译执行对照；本修正 MUST NOT 用普遍改写成 boolean 换取反例通过（验收 A13）

#### Scenario: A boolean context's refusal passes only with its boundary

- **WHEN** 某个 boolean 上下文区域按证据不足选择了拒绝
- **THEN** 验收核对拒绝范围、被引用 BCI 与物理方法映射；仅「没有生成可执行文本」不构成通过，也没有产物可以在无证明的情况下声称结构化（验收 A13）

#### Scenario: The integer comparison's text is accepted by javac

- **WHEN** `if (1 == n)`、`if (0 < n)`、`if (1 < n)` 一类形状的呈现文本包进由本次事实派生的成员声明
- **THEN** javac MUST 接受每个成员；修正前的 `if (true == arg0)`、`if (false < arg0)`、`if (true < arg0)`（`incomparable types`／`int cannot be converted to boolean` 一类拒绝）MUST 在 verification 里作为实测拒绝记录（拒绝信息原样保存），不得作为通过（验收 A13）

#### Scenario: Constants on either side and both directions execute alike

- **WHEN** 对照以同一输入集合运行常量在左、常量在右、相等与大小比较的成员（至少覆盖 `1 == n`、`n == 1`、`0 < n`、`n > 0` 的输入集合）
- **THEN** 每个输入的返回值 MUST 在两侧逐项相同；差异 MUST 使验收失败并指名输入、成员与对应 BCI；只覆盖常量在左或只覆盖一个比较方向的对照 MUST NOT 被认为满足本要求（验收 A13）

#### Scenario: Mutation restores the conversion before the test shape

- **WHEN** 变异恢复「先用 `boolean_value`（含字面量）转换左操作数、再按 `Test` 形态取舍」的顺序后重跑已提交检查
- **THEN** 至少一个检查 MUST 变红，失败现象是该形状的精确文本不符（`if (true == arg0)` 一类）或 javac 拒绝；MUST NOT 用其它用例的红代替；变异恢复后不遗留调试改动（验收 A13）

#### Scenario: The predecessor's boolean shapes stay the control

- **WHEN** 修正后运行上一轮已经落地的 boolean 形状（`return true;`、`if (flag())`、`if (arg0)`、`boolean local1 = …`）与变量操作数的 int 比较（`if (arg0 != 0)`、`if (arg0 == 1)`）
- **THEN** 它们 MUST 逐字保持原文本并继续通过编译执行对照；本修正 MUST NOT 用普遍改写成整数或普遍拒绝换取反例通过，也 MUST NOT 只以 `n != 0` 一个形状证明「int 对照不变」（验收 A13）

### Requirement: A type-position artifact compiles or states its refusal

类型位置拼写的验收 SHALL 以「用本次运行自己的事实派生成员声明、把产物交给 javac 编译」为准（沿用既有 `tests/p3_execution_comparison.rs` 的包装器路径）。产物声称 Java（representation=Java）时其文本 MUST 被 javac 接受；修正前 `[B`、`[[I`、`[Ljava.lang.String;` 在类型位置被 javac 拒绝的事实 MUST 作为实测边界记录，MUST NOT 因为该成员没有执行而被算作通过。选择拒绝的区域 MUST 以拒绝范围、被引用 BCI 与物理方法映射作为其边界证据。MUST NOT 用 representation/quality/content/coverage 任一平面代替编译结果。验收 MUST 覆盖原始数组、引用数组、多维数组（含二维引用数组）以及一个非数组类型的逐字对照。

#### Scenario: The artifact is accepted by javac

- **WHEN** 原始数组、引用数组与多维数组成员的呈现文本包进由本次事实派生的声明（参数与返回类型来自运行自己的 descriptor）
- **THEN** javac MUST 接受每个 wrapper；修正前的 `[B`/`[[I`/`[Ljava.lang.String;` MUST 在 verification 里作为实测拒绝记录（其拒绝信息原样保存），不得作为通过

#### Scenario: Mutation restores the descriptor text

- **WHEN** 变异恢复「数组 descriptor 原样通过」的行为后重跑已提交检查
- **THEN** 精确文本断言 MUST 失败，且编译对照 MUST 在该形态（`[B` 等）的 javac 拒绝上变红；MUST NOT 用其它用例的红代替；变异恢复后不遗留调试改动

#### Scenario: Non-array types stay as they were

- **WHEN** 对象类型与基本类型的样本在修正后运行
- **THEN** 文本 MUST 逐字不变并继续通过编译对照；本修正 MUST NOT 用普遍改写拼写换取反例通过（验收 A13）

#### Scenario: A refused type position passes only with its boundary

- **WHEN** 某个类型位置按「不能拼成合法 Java 类型」选择了拒绝
- **THEN** 验收核对拒绝范围、被引用 BCI 与物理方法映射；仅「没有可执行文本」不构成通过，也没有产物可以在无证明的情况下声称结构化（验收 A13）

### Requirement: A local's decided type compiles and agrees when executed

局部类型决定的验收 SHALL 以「用本次运行自己的事实派生成员声明、把呈现文本交给 `javac --release 8` 编译、并以同一输入集合分别运行原 class 与呈现文本、逐项比较返回值/可观察行为」为准（沿用既有 `tests/p3_execution_comparison.rs` 的包装器路径）。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统验收局部类型决定的恢复产物与拒绝区域
- **THEN** 系统 MUST 满足以下全部约束：

局部类型决定的验收 SHALL 以「用本次运行自己的事实派生成员声明、把呈现文本交给 `javac --release 8` 编译、并以同一输入集合分别运行原 class 与呈现文本、逐项比较返回值/可观察行为」为准（沿用既有 `tests/p3_execution_comparison.rs` 的包装器路径）。提升声明与就地声明对同一个值的决定 MUST 被同一份样本覆盖；MUST NOT 用 representation/quality/content/execution 任一平面、「文本看起来像 Java」、或某条文本断言代替编译与执行。修正前的 `int local3; … local3 = <boolean 值>; … if (local3 != 0)` 一类正文（`boolean cannot be converted to int` 一类拒绝）MUST 在 verification 里作为实测边界记录，不得作为通过。验收 MUST 覆盖：交换分支顺序后仍得同一结论、经另一个 boolean 局部的复制链、纯 `int` 对照与既有的 descriptor 证据局部；选择拒绝的区域 MUST 以拒绝范围、被引用 BCI 与物理方法映射作为其边界证据。变异让提升路径退回 descriptor-only 证据、或让一致性检查只读第一次写入时，至少一个已提交检查 MUST 变红；MUST NOT 用其它用例的红代替。


#### Scenario: The hoisted shape compiles under the member's own descriptor

- **WHEN** 提升形状（`boolean a = b; boolean c; if (n == 0) c = a; else c = b; if (c) …`）的呈现文本包进由本次事实派生的成员声明
- **THEN** javac MUST 接受；修正前的 `int local3; … local3 = local2; …`（`boolean cannot be converted to int` 一类）MUST 在 verification 里作为实测拒绝记录（拒绝信息原样保存），不得作为通过（验收 A13）

#### Scenario: Both sides return the same values

- **WHEN** 两侧以同一输入集合执行（覆盖 `n == 0` 与 `n != 0`、`b` 的两个取值，以及跨分支复制链的输入）
- **THEN** 每个输入的返回值 MUST 逐项相同；差异 MUST 使验收失败并指名输入、成员与对应 BCI（验收 A13）

#### Scenario: Swapping the branches keeps one conclusion

- **WHEN** 同一形状以交换后的分支顺序再次恢复并对照
- **THEN** 该变量的类型与它在使用处的拼写 MUST 与未交换的样本一致（只有分支文本本身按源码位置不同），两侧执行仍逐项相同；两个顺序得出不同类型即验收失败（验收 A13）

#### Scenario: Mutation restores the descriptor-only hoisting path

- **WHEN** 变异把提升路径退回「只读 descriptor 证据（`boolean_proof`）」后重跑已提交检查
- **THEN** 至少一个检查 MUST 变红，失败现象是该形状的精确文本不符（`int local3` 一类）或 javac 拒绝；MUST NOT 用其它用例的红代替；变异恢复后不遗留调试改动（验收 A13）

#### Scenario: Mutation checks only the first write

- **WHEN** 变异让一致性检查退回「只看第一次写入」后重跑已提交检查
- **THEN** 至少一个检查 MUST 变红，失败现象是某个分支的写入按决定拼不出文本（或该冲突未被拒绝）；MUST NOT 用其它用例的红代替；变异恢复后不遗留调试改动（验收 A13）

#### Scenario: A refused structure passes only with its boundary

- **WHEN** 某个局部因未知或冲突按既有 refusal 契约被拒绝
- **THEN** 验收核对拒绝范围、被引用 BCI 与物理方法映射；仅「没有生成可执行文本」不构成通过，也没有产物可以在无证明的情况下声称结构化（验收 A13）

#### Scenario: The controls keep their text and their execution

- **WHEN** 修正后运行由 boolean 参数或返回 `Z` 的调用提升的局部、只被 `0`/`1` 填充的 `int` 局部、以及 `p3-boolean-contexts` 的既有样本
- **THEN** 它们的文本 MUST 逐字不变并继续通过编译执行对照；literal-armed 形状按记录的边界验收（自洽文本 + 两侧执行一致），MUST NOT 被写成类型已与源码一致；本修正 MUST NOT 用普遍改写成 boolean 或普遍拒绝换取反例通过（验收 A13）

### Requirement: A presented concatenation is compared by execution

拼接转换的验收 SHALL 以受控执行对照为准：用本次运行自己的事实派生成员声明，把呈现文本交给 `javac --release 8` 编译，并以同一输入集合分别运行原 class 与呈现文本、逐项比较返回值/可观察行为（沿用既有 `tests/p3_execution_comparison.rs` 的包装器路径）。
系统 MUST 遵守本 requirement 下所有“完整契约”场景中的全部约束。

#### Scenario: 完整契约 1

- **WHEN** 系统验收拼接链的恢复产物与拒绝区域
- **THEN** 系统 MUST 满足以下全部约束：

拼接转换的验收 SHALL 以受控执行对照为准：用本次运行自己的事实派生成员声明，把呈现文本交给 `javac --release 8` 编译，并以同一输入集合分别运行原 class 与呈现文本、逐项比较返回值/可观察行为（沿用既有 `tests/p3_execution_comparison.rs` 的包装器路径）。MUST NOT 用「两侧都能编译」、representation/quality/content/execution 任一平面、或「该链被记录为 presented」代替该对照——已知反例正是两侧都能编译而值不同。反例 MUST 在修正前记录：`append(a).append(b).append("!")` 的呈现是 `arg0 + arg1 + "!"`，输入 `(1, 2)` 时原 class 返回 `"12!"`、呈现文本返回 `"3!"`，两侧都编译通过；MUST NOT 以「文本看起来像 Java」或结构平面代替这条记录。对照 MUST 覆盖多个数值/字符串顺序（至少：两个数值在前、需要转换的片段在最后、全字符串），MUST 覆盖 boolean、`null` 与对象片段的转换，MUST 覆盖「片段本身是加法」与「两个独立片段」这一对分组形态（两者在同一输入上的值不同，任何合并或拆分都会让对照变红），并 MUST 包含一个可能抛异常/可观察的片段用于比较求值次数与顺序。变异恢复「从第一个原始值起左折叠、不建立字符串上下文」的行为后，对照 MUST 在至少一个输入上以值不同变红；MUST NOT 用其它用例的红代替，变异恢复后不遗留调试改动。选择拒绝的区域 MUST 以拒绝范围、被引用 BCI 与物理方法映射作为其边界证据。


#### Scenario: The counterexample's two values are recorded

- **WHEN** 修正前的基线上运行该反例（`append(int).append(int).append(String)`，输入 `(1, 2)`）
- **THEN** verification MUST 记录原 class 的 `"12!"`、呈现文本的 `"3!"` 与「两侧都编译」的事实，并指名该成员与对应 BCI；MUST NOT 以「文本看起来像 Java」或结构平面代替这条记录（验收 A13）

#### Scenario: Several orders are compared

- **WHEN** 对照运行受控样本的输入集合与全部顺序成员（两个数值在前、数值在最后、全字符串）
- **THEN** 每个输入的返回值/可观察行为 MUST 在两侧逐项相同；差异 MUST 使验收失败并指名输入、成员与对应 BCI（验收 A13）

#### Scenario: Merged and split parts are both caught

- **WHEN** 对照运行「一个片段本身是加法」（`append(a + b).append("!")`）与「两个独立片段」（`append(a).append(b).append("!")`）两个成员
- **THEN** 两者在 `(1, 2)` 上 MUST 分别得到 `"3!"` 与 `"12!"` 的同一值；把前者拆开或把后者合并的实现 MUST 被该对照以值不同捕获（验收 A13）

#### Scenario: Boolean, null and object fragments are compared

- **WHEN** 对照运行 `append(boolean)`、`append((Object) null)` 与 `append(object)` 形态的成员
- **THEN** 每个输入的返回值 MUST 在两侧逐项相同；`append(true)` 被写成 `1` 一类差异 MUST 被该对照捕获（`"true"` 对 `"1"`）（验收 A13）

#### Scenario: The evaluation order and count are compared

- **WHEN** 样本里有一个可能抛异常或可观察的片段夹在需要转换的片段之间
- **THEN** 两侧的调用次数、顺序与异常 MUST 逐项相同；把转换移到别处（例如对求和结果转换）而改变求值形态的文本 MUST 被该对照捕获（验收 A12、A13）

#### Scenario: Mutation restores the lost conversion

- **WHEN** 变异恢复「从第一个原始值起左折叠、不建立字符串上下文」的行为后重跑该对照
- **THEN** 对照 MUST 在至少一个输入上以值不同变红（`(1, 2)` 的 `"12!"` 对 `"3!"` 即该失败）；MUST NOT 用其它用例的红代替；变异恢复后不遗留调试改动（验收 A13）

#### Scenario: The unchanged chains stay unchanged

- **WHEN** 修正后运行全字符串链与「需要转换的片段在最后」的链
- **THEN** 两者的文本 MUST 逐字不变并继续通过编译执行对照；本修正 MUST NOT 用普遍插入空字符串或普遍改写转换换取反例通过（验收 A13）

#### Scenario: A refused chain passes only with its boundary

- **WHEN** 某条链因某个片段的转换无法表达而被拒绝
- **THEN** 验收核对拒绝范围、被引用 BCI 与物理方法映射；仅「没有生成可执行文本」不构成通过，也没有产物可以在无证明的情况下声称结构化（验收 A13）

### Requirement: Recovery stages are accepted by shared mechanism coverage

每个机制阶段的验收 SHALL 固定输入、范围、引擎/编译器版本、运行环境、源码目标、预算、基线和独立保留集。类型、表达式、区域、类级恢复阶段 SHALL 分别覆盖至少两个独立问题族，并以参数化组合与保留集证明共享机制的恢复收益。生产规则 MUST NOT 依赖 fixture 名称、固定 BCI 或输入摘要进行专用放行。

#### Scenario: A mechanism passes a development example only

- **WHEN** 某阶段只证明原始反例成功，没有其类型/消费者/结构变形、独立保留集或失败边界结果
- **THEN** 该阶段 MUST 保持未验收，不能按单个样例或已审阅测试文件数量报告机制完成

#### Scenario: Mechanism coverage is evaluated on complete classes

- **WHEN** 类型、表达式、区域或类级投影被计入受控机制矩阵的正向验收成功
- **THEN** 验收 SHALL 使用完整生成源码原样重编并对受控输入执行原 class 对照，检查返回、可见效果、异常和清理顺序；手工补桩或只编译摘录不能满足此项

#### Scenario: A known successful input regresses

- **WHEN** 冻结基线中的有效成功输入变为拒绝、编译失败、行为不同或来源丢失
- **THEN** 阶段 SHALL 记录并阻止无解释退化；若基线本身错误，必须提供原 class 证据和显式修订，不能直接改预期隐藏差异

#### Scenario: Compiler and debug variants exercise the same mechanism

- **WHEN** 承诺域内同一机制经已固定的不同编译来源、debug/no-debug、变量与结构组合产生不同 lowering
- **THEN** 适用输入 SHALL 通过同一机制合同验收，不按具体编译器版本猜测原始语言或跳过不利变体

#### Scenario: A holdout example is used to tune a production rule

- **WHEN** 一个保留样本或其同源改名/常量/flags 变体被用于调整准入条件
- **THEN** 验收 SHALL 标记来源关联与污染，不再以该样本声称独立泛化，并用未参与调参的独立评估集验证；生产规则仍不得按样例身份专用放行

#### Scenario: JADX disagrees with the original controlled class

- **WHEN** 固定 JADX 输出无法编译或在受控输入上与原 class 行为不同
- **THEN** 结果 SHALL 单独记录对照实现的失败，Jarde 的预期来自原 class 的受控 oracle，不能通过跟随 JADX 错误宣布正确

#### Scenario: Generated source execution could fall back to original classes

- **WHEN** 对恢复后的完整源码进行编译或受控执行验收
- **THEN** 生成源码 SHALL 原样编译，运行 classpath 隔离原始目标类并声明依赖范围；发现实际执行了原目标或手工补桩时，该次结果不能计为恢复成功

#### Scenario: A known wrong result still reports unproven validation

- **WHEN** 已有受控反例证明生成结果错误，而报告仍使用 Unproven 或 NotPerformed
- **THEN** 验收 MUST 将其计为已知失败；未证明标签不能豁免错误，修正错误与新增恢复覆盖分别统计

#### Scenario: Sample-specific instruction offset or opcode tables are absent from production admission

- **WHEN** 审查或验证控制流守卫、`finally`/循环转移及表达式恢复准入规则
- **THEN** 生产代码 MUST NOT 依赖样本专属的定长 `BCIS`/`OPCODES` 数组、固定 SSA 值总数、固定局部槽号或输入摘要放行；保留为 `Structured` 的规则 SHALL 在同时组合标识符改名、常量/槽位改值与前置指令偏移扰动的三轴变形测试下经公开 `Engine` 原样重编并与原 class 执行一致，同时拒绝破坏清理或异常语义的反例；暂无法以通用 CFG/异常表/SSA 结构事实证明的形状 SHALL 删除样本指纹并诚实输出保守 `Fallback`，在验收收据中将移除样本专用放行与真实回归明确分列

### Requirement: Real artifact gains and resource costs use frozen denominators

阶段报告 SHALL 同时给出固定真实 JAR/WAR 的方法与完整类分母、适用与排除范围、含语句/可编译/实际行为对照/停止分类，以及请求读取、Body/IR 工作、时间、内存和取消结果。阶段收益 MUST 由同输入同配置的新旧产品对照支持；诊断减少、Produced 比例或文本相似度不能替代恢复和行为证据。

#### Scenario: A repair reveals a second blocker

- **WHEN** 类型修复后同一方法显露原先未到达的区域或类级问题
- **THEN** 报告 SHALL 保留多重阻塞归因，直到相应交付层真正成功才计收益，不因首条诊断消失计为恢复完成

#### Scenario: An artifact or oracle is missing

- **WHEN** 冻结真实包无法获得，或某输出没有实际可用的执行 oracle
- **THEN** 报告 SHALL 分别记录未执行与未验证；不得换分母伪造阶段通过，不得将恢复或编译成功算成行为一致

#### Scenario: Shared mechanism changes the billed work

- **WHEN** 新机制改变计费量或请求内复用导致读取减少
- **THEN** 验收 SHALL 说明实际工作变化并对照预先冻结的资源门；不能仅更新精确计数预期，也不能把 AnalysisSteps 当作耗时或取消延迟测量

#### Scenario: Optional evidence and sufficient cache paths are compared

- **WHEN** 同一已完成恢复分别选择不同可选证据，或在足够预算下使用关闭、冷、热物理事实缓存
- **THEN** 源码语义决定、物理身份与核心缺口 SHALL 一致；可选证据和实际资源消耗按各自路径报告，证据选择不能改变恢复能力

#### Scenario: Physical records and attempted recoveries have different denominators

- **WHEN** 包中存在 NoBody、重复/被遮蔽定义、runtime 未绑定方法、输入拒绝或预算停止
- **THEN** 报告 SHALL 分别给出物理 class/method、具有 Code、可绑定、已尝试及交付层分母，固定排除原因；不能通过只统计已成功尝试项提高恢复率

#### Scenario: Diagnostic tags overlap or class compilation is sampled

- **WHEN** 同一方法具有多个诊断标签，或只编译了部分选中类
- **THEN** 报告 SHALL 说明标签重叠、首个阻塞与根因的证据等级，并公开类采样算法/样本量；诊断条数不得相加成互斥方法分布，样本类结果不外推为全包编译率

#### Scenario: A baseline measurement batch is interrupted

- **WHEN** 必需资源样本、取消测量或输入核验未完成
- **THEN** 基线 SHALL 保持未验收并保留已有原流，不能补写成功、混合配置凑次数或挪用历史 SHA 数字；后续按声明协议完成批次。已测得的产品失败单独记录为后续门的输入，不伪装成缺测或已修

#### Scenario: Cache capacity and tight budgets change completed scope

- **WHEN** 相同输入在 cache 禁用/冷/热/容量不足及不同紧预算下完成范围不同
- **THEN** 验收 SHALL 核对当前限额和真实执行范围；充分预算下语义/身份/来源一致，紧预算停止不变成完整否定，不把成本不同本身当作语义错误

### Requirement: Resource and failure-path gates distinguish retention cancellation and delivery

资源验收 SHALL 分别测量逻辑计费、实际读取/解码工作、时间、峰值内存、cache/live facts 与候选/输出保留以及消费者背压。token 取消、预算/elapsed 停止、sink 停止与 worker panic SHALL 独立记录触发点、合法交付前缀、未处理范围和返回行为；一种停止的结果不得替代另一种。

#### Scenario: Required work and retention ports are missing

- **WHEN** S0 所需的真实 read/IR 或 live facts/候选/AST 峰值没有现成端口
- **THEN** S0 SHALL 通过 test-support 在实际工作与对象生命周期位置补齐观测，并校验构造/共享/clone/drop 及观测开关不改变恢复语义；对象数、权重代理与实际字节 SHALL 明确区分，不用逻辑计费或 RSS 替代缺项，补齐后完整重跑已声明协议

#### Scenario: Consumer stop is faster than token cancellation

- **WHEN** 基线已有 sink stop 结果但没有在工作阶段置位取消 token 的测量
- **THEN** 取消延迟 SHALL 保持未验证，不能用 sink stop 时间填充；token 测量记录置位到返回及停止后的实际工作

#### Scenario: Slow delivery overlaps retained results and optional evidence

- **WHEN** 慢消费者使 bulk 窗口、候选文本及可选 evidence 同时存活
- **THEN** 验收 SHALL 记录有效并发/窗口配置和实际峰值，核对背压与预算；cache 容量通过不能替代总保留/RSS 检查，默认栈不可用扩大线程栈掩盖失败

#### Scenario: A bulk class is refused before preparation

- **WHEN** 准备前拒绝或关闭故障发生，流使用已声明的 Prepared 或 Refused 分支
- **THEN** 故障验收 SHALL 要求非 Refused 正常结束具有已交付 Prepared，Refused 按其独立协议判断；sink 拒绝后不得强制补发事件，合法前缀和协调器退出状态分别保存

#### Scenario: A known independent debt affects a stage gate

- **WHEN** 某阶段的资源、坐标、格式或批量故障结论依赖已登记但未解决的独立债务
- **THEN** 该项验收 SHALL 保持未通过并关联独立修复证据，不把失败从分母删除或以计划完成代替实现；基线可以如实冻结已测失败，不能宣称故障路径已合约通过

### Requirement: Recovery fuzzing reaches source and class projection stages

受控 fuzz SHALL 覆盖方法 Java 恢复与类级投影，核对终止、预算、来源、转换完整性和报告状态；必须记录有效进入目标阶段的输入数量。fuzz MUST NOT 编译或执行任意变异目标，行为差分使用另外声明的受控 fixture 流程。

#### Scenario: Most mutations fail before recovery

- **WHEN** 一轮 fuzz 主要在格式或 IR 阶段提前拒绝
- **THEN** 报告 SHALL 单列拒绝位置与实际到达 Java/类级阶段的输入数，不能把总迭代数称为恢复层覆盖

#### Scenario: Candidate failure or stop occurs during projection

- **WHEN** 有界有效输入在效果吸收、区域归属或类级修改期间产生拒绝或全局停止
- **THEN** 检查 SHALL 验证没有半项提交、丢失效果来源、越预算或伪造 Complete，并把真实违规保留为可重放反例

### Requirement: Recovery milestone acceptance has finite scope and explicit prerequisites

每个恢复里程碑的验收 SHALL 在实现和产品测量前固定入口范围、不变量、输入/配置与必需门，并列出不适用项的证据和独立归属。保持行为不变的职责整理 MUST NOT 成为无限增加的退出条件；实际破坏适用正确性、身份、停止或资源门的问题仍 SHALL 阻塞相应里程碑。局部里程碑通过 MUST NOT 被报告为更大阶段或独立债务已完成。

#### Scenario: Another ownership cleanup is discovered before a milestone exits

- **WHEN** 已声明退出清单之外发现一项仅改变源码政策所在模块的整理，没有证据表明它破坏适用不变量
- **THEN** 验收 SHALL 将其登记为独立整理，保留现有有效结果与历史证据，不以清空所有门面判据为退出前置；影响尚未核实的风险必须保留未决，不能伪称无影响

#### Scenario: Deferred cleanup contains a reachable correctness or stop defect

- **WHEN** 独立整理范围内的反例或可复核调用路径证明当前验收入口存在身份串用、错误源码、停止丢失、半提交或适用资源超门
- **THEN** 对应里程碑 SHALL 保持未通过并修复最小因果闭包；不能因“已知失败”或独立整理标签豁免，也不以修复该缺陷为由要求完成全部整理

#### Scenario: A resource row belongs to an independent delivery path

- **WHEN** 原冻结资源矩阵的一项只依赖未被本次修改或用作证据的 bulk 协调/慢消费者路径，且其独立归属已在产品运行前确定
- **THEN** 原输入、分母、失败和阈值 SHALL 完整保留，对应全负载门继续未验收；当前里程碑只能声明已通过的适用范围。若本次修改或依赖该路径，该项仍为阻塞门，不能按运行好坏排除配置或放宽阈值

#### Scenario: Source variable legalisation is ready before generic expansion

- **WHEN** 变量分组、全部写入/使用约束、声明/definite assignment、普通与异常边值关系的有限域已通过完整类、行为、两问题族、独立保留集、固定包净收益及适用资源门，而新增泛型传播尚未验收
- **THEN** 该域 SHALL 具备独立里程碑证据，允许其已证明类型/调用合同被顺序恢复消费；不能宣称完整类型阶段完成，不能对依赖未交付泛型能力的输入猜测 cast 或放宽调用绑定

#### Scenario: Sequential recovery succeeds while sugar remains unfinished

- **WHEN** 保持原求值次数、顺序、条件执行、异常与数值边界的完整顺序源码通过两问题族、独立保留集、固定包净收益、停止及适用资源门，而表达式压缩仍未完成
- **THEN** 该基线 SHALL 独立报告实际恢复收益，糖化留独立里程碑；不能只比较中间计划充当源码成功，也不能把局部通过当成整个表达式或区域阶段完成

#### Scenario: Planning changes split existing gates without executing the product

- **WHEN** 修订依赖和退出清单但没有新的实现或产品验收
- **THEN** 状态 SHALL 保留原已完成项、失败原流和阈值，新增或重述任务保持未完成；规划完整或复选分母变化不能增加产品通过数
