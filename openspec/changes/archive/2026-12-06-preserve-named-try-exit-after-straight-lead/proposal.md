## Why

循环内已有结构化具名 `try` 时，保护范围之前的直线语句可能与保护体共享原始基本块。源码已经保留前缀、`try` 和循环更新的顺序，但共同正常续接的范围末端跳转仍缺少来源。

## What changes

- 为这一正常续接补上实际方法中的派生来源。
- 保留前缀的独立来源与异常边界，以及现有具名 handler 和循环控制归属。

## Capabilities

### Modified capabilities

- `java8-recovery`：扩展具名 `try` 的正常续接来源到同一原始基本块中有顺序前缀的情形。

## Impact

`jarde-java` 的区域归属证明和公开 Engine 来源验证，沿用已有的输出和预算接口。
