## Why

Java 21 的单标签类型模式可以用 `when` 区分匹配对象，再把守卫失败送往独立默认结果。真实 javac 通过 restart 回边表达这条路径，当前恢复将其作为未证循环引用字节码。

## What changes

- 恢复 `Object` 选择器、单个 `String` 模式、该绑定上的 `isEmpty()` 守卫及独立默认分支构成的直接整数返回。
- 保留匹配时的守卫求值、失败后的派发、null 异常和物理来源。

## Capabilities

### Modified capabilities

- `java21-single-type-switch-source` 增加受限的单标签 `when` 恢复。

## Impact

`jarde-java` 共用已有 bootstrap、CFG、frame 和 SSA，增加这一已证派发的物理所有权和源码呈现。改动覆盖独立方法恢复与整类恢复，沿用现有恢复语义版本绑定。
