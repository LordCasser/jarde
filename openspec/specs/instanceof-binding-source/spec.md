# instanceof-binding-source Specification

## Purpose

约定公开恢复在正向 `if` 的成功臂中呈现 `instanceof` 类型绑定的条件，以及不适用时的普通输出或拒绝。

## Requirements

### Requirement: A proved successful instanceof binding is written as a type pattern

当 Java 17 或更高源码目标支持类型模式时，系统 SHALL 在已证明的正向 `if` 中，将针对同一 `Object` 参数入口值、同一可表达的 `Object` 严格子类型的类型测试和强转呈现为 `instanceof T name`。求值次数、异常顺序、局部作用域及物理来源 SHALL 保持。

#### Scenario: A binding has a proved successful scope

- **WHEN** 正向 `if` 测试 `Object` 参数的入口值，成功臂直接强转同一值到同一可表达的类型并写入该臂内使用的局部绑定
- **THEN** 源码 SHALL 用类型模式表达该绑定并保留成功臂的原行为

#### Scenario: A binding or target cannot use this form

- **WHEN** 源码目标低于 Java 17，或所测值、类型、分支归属或绑定作用域缺少以上证明
- **THEN** 结果 MUST 使用已有适用呈现或明确拒绝
