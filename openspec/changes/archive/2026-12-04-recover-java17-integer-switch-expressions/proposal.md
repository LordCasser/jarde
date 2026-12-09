## Why

JV-C 已提供 Java 17 源码目标。现有整数 `switch` 恢复可证明各臂到同一返回指令的值流，并为旧源码目标呈现逐臂 `return`。Java 17 首片可以把同一已证行为呈现为直接返回的 `switch` 表达式。

## What Changes

- 为 Java 17 和 Java 21 源码目标的 `int` 选择器呈现 `return switch`，条件是各臂仅产生已证 `int` 常量并汇合至同一返回。
- 保持合法的有序键分组、默认臂和来源，旧源码目标继续使用已验收的逐臂 `return`。

## Capabilities

### New Capabilities

- `java17-integer-switch-source`：可证明的整数直接返回 `switch` 表达式。

## Impact

复用已工作的区域和栈值汇合，仅扩展 Java 源码 AST 和 emitter。首片不处理 `yield` 块、调用或异常臂、字符串、枚举、模式、嵌套控制流，以及其他表达式消费位置。