## ADDED Requirements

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
