# classfile-inspection Specification

## Purpose
提供可独立使用的 classfile Header 和字节码检查能力，为后续查询与反编译共享原始结构、方法身份和字节位置，同时明确区分结构读取、合法性检查和源码恢复。

## Requirements

### Requirement: Lossless bounded headers
系统 SHALL 返回类/成员完整名称、descriptor、flags、继承信息和 attribute spans，保留 MUTF-8 原始字节及 UTF-16 code units。Header 请求 MUST 不解码方法指令或建立 IR。

#### Scenario: Unknown attribute and malformed method body
- **WHEN** 类含长度合法的未知 attribute，且某方法 Code 指令非法
- **THEN** Header 可以读取外壳并保留未知 attribute 位置，不能据此声称方法合法

#### Scenario: Isolated surrogate
- **WHEN** 常量池字符串含 NUL 或孤立 surrogate
- **THEN** 返回精确的原始字节、UTF-16 和转义显示，不使用 lossy 值作为身份

### Requirement: Shared bounded instruction inspection
系统 SHALL 按请求方法解码指令，返回 BCI、opcode、width、原始字节 span、适用的 CP index 及异常表顺序；switch/wide MUST 按 Code 起点确定边界。未知/截断指令 MUST 停止当前方法并返回部分状态。

#### Scenario: Wide and switch instructions
- **WHEN** 方法包含 wide、tableswitch 或 lookupswitch
- **THEN** 指令边界与真实 bytecode 偏移一致，不把 operand 当作新 opcode

#### Scenario: Unknown opcode
- **WHEN** 方法中出现未知 opcode
- **THEN** 返回可靠前缀、错误位置及 Partial，且不继续猜测后续边界

### Requirement: Capability based versions
系统 SHALL 分别报告结构读取、已执行 dialect 检查与未执行 verification；45–52 的版本/minor 检查 SHALL 有逐项测试，53–71/preview/未来 major SHALL 明确为结构探测或未支持。

#### Scenario: Future or preview dialect
- **WHEN** 输入 major 超出基线或使用未实现的 preview dialect
- **THEN** 不宣称完整支持；Strict 和 Forensic 的拒绝/探测行为可区分

#### Scenario: Historical minor version
- **WHEN** 输入为 45.3、45.65535、51.1 或 52.1
- **THEN** 结构版本规则不能一律按 minor=0 拒绝，45.65535 不视为 preview；Java 8 版本范围检查单独标记 52.1 超出 52.0 上界

#### Scenario: Invalid modern minor
- **WHEN** major≥56 的输入使用非 0/65535 的 minor
- **THEN** Strict 拒绝版本违规；Forensic 仅在边界可读时提供带版本诊断的结构探测结果

### Requirement: Member listing binds physical method identity

类成员列举 SHALL 在一次有界 Header 读取内返回类声明事实（`this_class`、class access flags、super/interface）与成员项；每个方法项 MUST 包含 raw name、descriptor、access flags 和可直接用于方法请求的 `PhysicalMethodId`，其 owner 是该次读取的物理定义（location、class bytes、variant），MUST NOT 要求调用方另行拼装身份。字段项、类级事实与普通 resource 命中 SHALL 保留各自的 kind 与物理位置，MUST NOT 被呈现为方法。列举 MUST NOT 读取任何方法 Body，也 MUST NOT 构建 CFG、SSA、Region 或 Java AST。abstract/native 方法 SHALL 作为声明返回并标明没有 Code，MUST NOT 伪造 Body。Header 读取在成员表处停止或某成员结构损坏时 SHALL 返回可靠前缀与带物理 origin 的诊断，其他成员继续可用。

#### Scenario: A listed method is directly usable as a request target

- **WHEN** 调用方列举某类成员，并选择其中一个方法项作为后续方法请求的目标
- **THEN** 该 `PhysicalMethodId` 直接可用，请求读取的物理定义与列举读取的定义一致，且列举本身没有读取任何 Body（验收 A16）

#### Scenario: Fields, class facts and resources keep their own kind

- **WHEN** 列举范围内包含类级命中、字段命中与普通 resource
- **THEN** 每一项保留自己的种类与物理位置，不被包装成方法项，方法集合只包含真实成员表中的方法（验收 A13）

#### Scenario: Declaration without a body

- **WHEN** 类成员表中的方法为 abstract 或 native
- **THEN** 列举返回其声明、descriptor 与 flags 并标明没有 Code，不伪造空 Body（验收 A13）

#### Scenario: Damaged member does not erase a class

- **WHEN** 类可读取但某个方法的结构损坏，或 Header 读取在成员表处停止
- **THEN** 返回可靠前缀、该成员或该位置的诊断与物理 origin，其他成员继续可用；不返回完整空列表，也不把损坏成员标为正常（验收 A13、A14）

#### Scenario: Listing does not start analysis

- **WHEN** 调用方只请求类成员列举
- **THEN** 读取记录只有 Header 读取，resolver、CFG、SSA、Region 与 Java AST 的构造为零；列举不启动方法分析或恢复（验收 A16、A17）

### Requirement: Descriptor facts are parsed once, by the reader

读取层 SHALL 提供唯一的描述符解析：一次调用给出基本类型（含 `void` 的合法位置判定）、原始类名、数组维数、参数序号与按 JVMS 计算的槽占用。该事实 SHALL 供 JVM 层的槽位计算与 Java 层的源码拼写共同消费；MUST NOT 存在第二份按描述符自行推槽宽或维数的实现。畸形描述符 MUST 沿用既有拒绝路径与错误码，不因统一解析而放宽或改写。

#### Scenario: Every consumer reads the same facts

- **WHEN** frame 推导、lambda 槽位、方法声明与 source 拼写各自需要一个描述符的类型与宽度
- **THEN** 它们 MUST 从同一次解析的事实取值；替换其中任何一个消费者 MUST NOT 需要改动另一处的解析实现（F02）

#### Scenario: An array's width is its own

- **WHEN** 描述符是 `long[]`、`double[][]` 或任意维数的引用类型
- **THEN** 事实 MUST 报告它的槽占用为**一个**槽，并单独报告维数与元素类型身份；该报告 MUST NOT 依赖元素宽度（F01）

#### Scenario: A malformed descriptor is refused as before

- **WHEN** 描述符在读取层被判定为畸形（截断、非法字符、非法返回类型）
- **THEN** 请求 MUST 以既有错误码拒绝，MUST NOT 由统一解析引入新的宽松解释（F03）

### Requirement: Verified class preparation supports multiple method consumers

系统 SHALL 允许多个同类方法消费者复用同一次可信 class 准备：字节、内容身份、CP/结构、成员及其 Code 定位必须来自同一次读取。完整成员表已有定位时，逐方法消费 MUST NOT 重建类结构或重新全表搜索；方法处理的计数应随准备一次加实际方法需求增长，而非随方法数乘整个成员表增长。复用必须继续验证方法归属、重复候选、Code 外壳/边界及当前限制，不能信任调用方伪造的 offset。

#### Scenario: A large class has many methods

- **WHEN** 对同一类全部 M 个方法依次解码，完整结构一直持有
- **THEN** 类准备和成员定位构建各一次，后续不出现 M 次全表重扫；独立方法和复用路径的指令、CP 引用、debug、异常表及 spans 一致（B02）

#### Scenario: A locator has duplicate candidates or another owner

- **WHEN** raw name/descriptor 对应多个声明，或方法来自不同 class 字节/物理来源
- **THEN** 保留歧义或拒绝不匹配身份，不通过首个候选、显示名或外部 offset 绕过校验（B01/B02；A07/A18）

#### Scenario: A class is prepared without reading bodies

- **WHEN** 只准备 Header 与成员定位，某未需求方法含非法指令
- **THEN** 不解码该 Body；某方法被请求后才在自身边界报告损坏；准备不提高 dialect/verification/source 结论（B02；A16/A17）

#### Scenario: Preparation is incomplete

- **WHEN** 成员表结构读取没有完成
- **THEN** 不发布可证明任意名称不存在或唯一的完整定位结果；保留现有可靠前缀及诊断，不因新快速路径提升覆盖（B02；A14）

### Requirement: Bounded symbolic method bytecode disassembly

系统 SHALL 提供受 `Budget` 计费的符号化方法字节码反汇编能力，复用现有 classfile 与方法体解码产出助记符、已解析常量池符号或字面量、分支/switch 目标 BCI、局部槽位及 `LocalVariableTable` 名称、异常处理器表与确定性可读文本。对 `abstract`/`native` 等无 `Code` 方法 MUST 明确返回无代码拒绝状态；遇非法指令、预算耗尽或取消时 MUST 返回可靠已解码前缀、停止位置与非 `Complete` 状态。

#### Scenario: Disassemble a concrete method with resolved symbols and branch targets

- **WHEN** 调用方对含常量池调用、条件跳转、switch 与异常表的方法请求符号化反汇编
- **THEN** 响应以 `Complete` 返回每条指令的 BCI、助记符、解析后的目标类/方法/字段或字面量、绝对跳转目标 BCI、异常表及可读文本，且不触发 IR 或 Java 反编译

#### Scenario: Disassemble a method without Code attribute

- **WHEN** 调用方对 `abstract` 或 `native` 方法请求符号化反汇编
- **THEN** 操作返回明确的无 `Code` 拒绝错误码，不伪造空指令流

#### Scenario: Truncated or unknown opcode preserves prefix and stops honestly

- **WHEN** 方法字节码含未知操作码或解码中途触及预算/取消边界
- **THEN** 响应保留已解码的可靠符号指令前缀、停止位置与非 `Complete` 执行状态，不猜测后续指令边界
