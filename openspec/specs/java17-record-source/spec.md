# java17-record-source Specification

## Purpose

定义 Java 17 源码目标与运行时定义选择的关系，以及已证明可由编译器重现默认成员的 record 源码呈现。

## Requirements

### Requirement: Java 17 source target preserves definition selection

公开恢复 SHALL 接受 Java 17 源码目标。源码目标 SHALL 只约束输出语言，保持给定运行时环境下的物理定义与依赖身份。未登记的目标 MUST 被明确拒绝。

#### Scenario: Independent source target

- **WHEN** 在相同运行时环境请求同一物理类的 Java 8 和 Java 17 源码
- **THEN** 结果 SHALL 绑定同一物理类及共同依赖，并分别回显源码目标

### Requirement: Proved default Java 17 records are presented as records

对 Java 17 目标，系统 SHALL 在顶层公开 record 的 `int`、`long` 组件和默认成员等价性得到证明时呈现 `record` 声明。源码 SHALL 保持组件声明顺序及成员行为，报告 SHALL 保留原物理字段、方法和来源。

#### Scenario: Default members can be regenerated

- **WHEN** Java 17 类的组件、构造器、访问器和对象方法满足默认 record 契约
- **THEN** 类源码 SHALL 以具备原组件顺序的 `record` 声明交付，且重编后保持反射组件和成员行为

#### Scenario: A default record has no components

- **WHEN** 顶层公开 record 没有组件，其无参构造器和对象方法符合默认行为
- **THEN** 源码 SHALL 呈现空组件列表，重编后保留无参构造以及默认 `equals`、`hashCode` 和 `toString` 的行为

#### Scenario: An unsupported record case remains explicit

- **WHEN** 记录的构造器存在额外副作用，或任一必要的成员等价性、版本或目标语法缺少证明
- **THEN** 结果 MUST 说明该 `record` 呈现的限制并保留可追溯物理呈现

### Requirement: Proved nested Java 17 records fold into their enclosing type

当 `class` 或 `interface`（含 `sealed interface`）的静态嵌套 `record` 在 `InnerClasses`（含 `ACC_STATIC | ACC_FINAL`）及 `NestHost`/`NestMembers` 上与外层类型双向互证、满足四级可见性（`public`/`protected`/包级/`private`）与 JLS 规范构造器可见性格时，恢复流程 SHALL 将其内联折叠为外层类型体内的 `record` 声明（省略冗余 `static` 并保留显式/紧凑构造器可见性）；方法内局部 `record`、破损嵌套互证或标记错配 MUST 拒绝折叠。

#### Scenario: Static nested records across visibilities fold and preserve constructor visibility

- **WHEN** `class` 或 `sealed interface` 包含 `public`、`protected`、包级或 `private` 静态嵌套 `record`（含 0 组件、紧凑构造器或显式 `public` 规范构造器）
- **THEN** 恢复产物 SHALL 在外层类型体内直接输出对应可见性的 `record` 声明并保留构造器可见性，经 `javac --release 17/21` 重编译执行及反射校验与原始类一致

#### Scenario: Local record or broken nest reciprocity refuses nested record folding

- **WHEN** 嵌套 `record` 携带 `EnclosingMethod` 或空 `outer_class`（局部记录），或缺失互证 `InnerClasses`/`NestHost`/`NestMembers`、缺少 `ACC_STATIC` 或类访问标志与自记录可见性冲突
- **THEN** 恢复流程 MUST 拒绝将其折叠为成员 `record` 声明，且不得污染同级其他合法静态嵌套成员的折叠
