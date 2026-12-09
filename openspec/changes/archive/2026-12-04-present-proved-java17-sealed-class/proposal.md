## Why

JV-C 已将简单 `record` 推进到可重编源码。reader 也能读取 `PermittedSubclasses`，目前类源码仍缺少 `sealed` 和 `permits`，重编普通类头会失去子类约束。

## What Changes

- 在 Java 17 类源码中呈现已证的顶层公开 sealed 类，并显式列出允许子类。
- 首片覆盖同一普通 JAR、同包、无名模块语义下的 `final` 直接子类。要求每个名字在所选环境绑定到唯一物理类。
- 当子类缺失、歧义、未证直接关系或目标版本不能表达该声明时，保留物理报告并说明拒绝。

## Capabilities

### New Capabilities

- `java17-sealed-source`：已证 Java 17 sealed 类的源码声明。

## Impact

复用现有 reader 的现代属性事实、运行时绑定、Java 类计划和源码 writer。首片不扩展 sealed interface、抽象基类、嵌套类、具名模块关系、开放子类或模式匹配。
