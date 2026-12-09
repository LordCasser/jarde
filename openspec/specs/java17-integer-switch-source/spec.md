# java17-integer-switch-source Specification

## Purpose
为支持 `switch` 表达式的 Java 源码目标呈现已证明的整数常量臂，并在无法呈现共用返回时保留可追溯的字节码引用。

## Requirements

### Requirement: A proved integer switch result is written as a Java 17 expression

在支持 `switch` 表达式的 Java 17 或更高源码目标下，若 `int` 选择器的各臂均证明只产生一个 `int` 常量，并汇合为该方法的 `int` 返回值，系统 SHALL 呈现 `return switch`。系统 SHALL 保持选择器的单次求值、键组、默认行为和物理来源。

#### Scenario: Every arm supplies a proved result

- **WHEN** 整数 `switch` 的正常臂与独立默认臂各有一个常量值并到同一个返回，且不存在穿透或额外效果
- **THEN** 结果 SHALL 呈现带箭头的 `return switch` 并保持每个选择的返回值

#### Scenario: The source target or a branch cannot express this form

- **WHEN** 普通整数 `switch` 的源码目标低于 Java 17，或其分支有穿透、额外语句、外部入边或不完整值证明
- **THEN** 结果 MUST 沿用适用的原有语句或明确拒绝呈现

#### Scenario: An outside path supplies another constant to the same return

- **WHEN** `switch` 各臂与外部路径都只推入一个 `int` 常量，再跳转或顺序进入同一个 `ireturn`，且该汇合无法呈现
- **THEN** 结果 MUST 保留拒绝，并让调用方追溯共用返回、实际常量生产指令及通往汇合的跳转
