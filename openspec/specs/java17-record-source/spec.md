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
