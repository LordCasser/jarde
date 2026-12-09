## Why

JV-C 的模式恢复从可独立证明的 `instanceof` 绑定开始。真实 Java 21 类文件在成功臂包含对同一值的 `checkcast` 和绑定槽存储，现有恢复可分别呈现测试、强转和局部声明。Java 17 源码目标可用类型模式表示已证的同一行为。

## What Changes

- 为已证的 `Object` 参数类型测试及其普通正向 `if` 成功臂呈现 `instanceof T name`，保留局部作用域、语句顺序及来源。
- 从真实 SSA 与局部活跃范围判断同一被测值、成功分支、实际存储以及声明归属。
- Java 7/8 或证明不足时保持现有测试和强转输出，照旧报告缺口。

## Capabilities

### New Capabilities

- `instanceof-binding-source`：公开恢复入口的已证 instanceof 类型绑定。

## Impact

复用既有类型测试、强转、区域和局部绑定证明。范围为当前成功臂内的类型模式，使用已经注册的源码目标。