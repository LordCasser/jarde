# class-source-view Specification

## Purpose

为显式绑定的单个物理类提供库级与薄 CLI 的可读源码装配视图，复用现有按需类读取与逐方法恢复结果，并如实区分已产出、仅解释、拒绝、无方法体与执行停止状态。

## Requirements

### Requirement: A single class has a readable source convenience view

系统 SHALL 提供一个库级单类源码视图操作，接收显式类身份（名字或物理定义）、环境策略与 `Budget`，交付一个类声明、其字段与每个成员方法结果的装配文本，以及逐成员的 typed 结果。CLI SHALL 通过薄适配器提供同名子命令并默认输出文本。该视图是既有按需恢复结果的装配，MUST NOT 引入第二套解码、恢复或成员扫描实现：同一请求内的类读取与成员列举复用现有类视图事实，每个方法体复用现有单方法恢复链路。视图 MUST NOT 声称交付可编译 Java 工程、已解析 imports 或 resources。

#### Scenario: Recover the readable source of one class

- **WHEN** 一个名字唯一绑定到一个物理类定义，且调用方请求其源码视图
- **THEN** 输出包含类修饰符、名字、super/接口与包内成员；有产出的方法给出签名与体文本，成员顺序取自声明序；每个方法保留自己的 content、quality、coverage、execution、diagnostics 与 source map（B11；A13/A16）

#### Scenario: Ambiguous name is not guessed

- **WHEN** 请求的名字绑定到多个物理类定义
- **THEN** 返回候选集合且不执行任何恢复，CLI 以既有的歧义退出状态结束（B11；A07）

### Requirement: The class source view states what it could not recover

装配文本 SHALL 用稳定、显式的标记区分：无 Body 的声明（abstract/native）、未产出或拒绝的方法、只解释（explanation_only）的方法，以及带停止的诊断。MUST NOT 用空方法体或省略成员来掩盖未产出；MUST NOT 因单个方法失败而把顶层 execution 发布为 Complete。汇总 SHALL 分别计数已产出、仅解释、未产出与失败成员。

#### Scenario: A refused method inside a readable class

- **WHEN** 类中某些方法被拒绝而其余方法正常产出
- **THEN** 文本保留全部成员的声明位置并在相应位置标记拒绝原因码；汇总把该成员计入拒绝而非已产出，顶层 execution 至少 Partial（B11；A13）

#### Scenario: A class whose header cannot be read

- **WHEN** 目标类的声明或成员表无法读取
- **THEN** 操作返回带物理位置的失败或非 Complete 结果并保留诊断，MUST NOT 返回空类或伪造完整输出（B11；A07/A16）

### Requirement: The class source view is deterministic and bounded

同一输入、同一配置与同一 `Budget` 形状下，装配文本 MUST 逐字节可重复（不得包含耗时或调度字段）。视图 SHALL 受既有维度、`Limits` 与取消约束；一次请求的读取次数 SHALL 与现有类视图加逐成员恢复的既有形状一致，MUST NOT 为每个成员重新读取同一个类 Header 或重新列举成员表。请求执行期间观察到的取消 MUST 停止后续成员处理并保留已确认的成员结果。

#### Scenario: The view repeats byte for byte

- **WHEN** 同一 fixture 与同一环境配置被请求两次
- **THEN** 两次装配文本逐字节相同，成员身份与顺序相同，usage 单独记录（B11；A18）

#### Scenario: Cancellation keeps the delivered members

- **WHEN** 视图请求在若干成员完成后被取消
- **THEN** 已完成成员仍出现在结果中，未处理成员不被标记为产出，顶层 execution 为 Cancelled 且 usage 不为零（B11；A14）

### Requirement: Non-anonymous allocations do not degrade class source execution

单类源码视图的匿名类折叠通道 MUST 仅以根类 `InnerClasses` 属性中的匿名类结构证据（目标类匹配且无内部名）作为候选准入条件。普通类、具名内部类或局部类的构造返回 MUST 保持匿名投影 `Absent`，MUST NOT 产出 `anonymous_typed_nesting_unproved` 拒绝、不得将整类 `execution` 降级为 `Partial`，且不得阻塞后续 `@Override` 或常量名等类级投影通道。

#### Scenario: Ordinary factory return keeps execution Complete and preserves overrides

- **WHEN** 一个非匿名普通类含单处直接返回普通构造表达式（如工厂方法 `return new Self(...)`）且其全部方法体成功恢复
- **THEN** 匿名投影状态为 `Absent`，顶层 `execution` 为 `Complete`，类级 `@Override` 注解等后续投影正常执行，且 CLI 返回码为 `0`

#### Scenario: Coexisting ordinary factory return does not suppress a genuine anonymous child

- **WHEN** 同一类既包含一个普通类构造返回方法，又包含一个在 `InnerClasses` 中声明为匿名类的直接返回方法
- **THEN** 仅真实匿名类分配进入匿名投影候选并按既有证明规则处理，普通类构造返回不会造成候选数冲突

#### Scenario: Malformed anonymous InnerClasses row still enters refusal path

- **WHEN** 类中分配目标在根类 `InnerClasses` 中存在无内部名的匿名类记录但结构证明不满足（如重复行或非法外部类）
- **THEN** 该分配仍进入匿名投影证明并如实给出 `Refused` 状态与对应诊断，不发布半投影源码

### Requirement: Single-class and single-method views support explicit ergonomic style and clean block formatting

系统 SHALL 为单类源码视图与单方法恢复提供显式风格选择（`Canonical` 默认不变，`Ergonomic` 按需启用）。单类 `Ergonomic` 仅在同包作用域完整闭合时执行安全导入缩写，否则退化为仅执行作用域无关简化；单方法 `Ergonomic` MUST 仅应用方法局部简化且不得插 `import`；同时请求 `Ergonomic` 与 `SourceMap` 证据 MUST 显式拒绝而非返回失配偏移。此外，`else if` 链闭合括号缩进 MUST 与所属块对齐，连续相同非基本类型 `checkcast` MUST 不重复写出。

#### Scenario: Single-class ergonomic view shortens safe imports and keeps report bindings consistent

- **WHEN** 调用方对单类请求 `EmissionStyle::Ergonomic` 源码视图（未请求 `SourceMap`）
- **THEN** 输出应用安全导入与可读简化，不改变类语义；若无法证明完整同包作用域则保守保留全限定名，且报告不发布与重写后文本字节偏移失配的映射或派生偏移

#### Scenario: Requesting SourceMap evidence together with Ergonomic style is rejected

- **WHEN** 调用方同时请求 `EmissionStyle::Ergonomic` 与 `RecoveryEvidenceKind::SourceMap`
- **THEN** 操作返回明确输入错误，绝不发布指向错位字节的 canonical 源码映射

#### Scenario: Single-method ergonomic view never emits unit-level imports and elides trailing void return

- **WHEN** 调用方对单个 `void` 方法请求 `EmissionStyle::Ergonomic` 恢复
- **THEN** 输出剥离样板注释、省略末尾冗余 `return;` 且不包含 `import ` 语句，产出摘要与长度与最终文本一致

#### Scenario: Else-if closing braces align and adjacent identical checkcasts collapse

- **WHEN** 方法包含多层 `else if` 链或连续相邻的同类型引用/数组 `checkcast`
- **THEN** 每个 `else if` 分支的闭合括号与外层 `if` 同级对齐，输出仅保留单层 `(T)` 强转并保持重编译行为等价
