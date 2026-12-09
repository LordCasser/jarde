## Why

普通具名 `try` 的起始块可以包含先于异常表保护范围完成的语句。组合恢复会把该前缀中已经呈现的合成局部绑定再次写入 `try`，造成重复声明。自写 `TryPrefixLocal` 在 Java 8 目标下用 varargs 调用触发此问题。公开恢复交付 `Structured`，而完整产物被 `javac` 拒绝。

## What Changes

- 保留先于保护范围完成的求值、一次局部声明和后续读取。
- 受保护体、异常身份和具名处理器保持原物理边界。
- 已在前缀说明的缺口在原位置保留。预算和取消沿现有停止状态报告。

## Capabilities

### Modified Capabilities

- `java8-recovery` 补充普通具名处理器对前缀值的外部行为。

## Impact

改动位于 `jarde-java` 的语句 Builder。以公共方法恢复、整类原样重编和 JVM 对照验收。
