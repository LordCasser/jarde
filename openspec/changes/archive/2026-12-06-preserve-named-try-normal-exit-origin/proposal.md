## Why

循环内的普通具名 `try` 能正确跳过 handler 并续接，但 `LoopTransfers.caught` 的公共来源没有覆盖正文结束处的控制指令。恢复文本已能重编运行，缺口只在从字节码定位这条正常续接。

## What Changes

- 将独立证明的正文与 handler 公共续接指令关联到已有 `try` 语句来源。
- 保护范围、控制流和未证明路径的呈现按现有恢复契约执行。

## Capabilities

### Modified Capabilities

- `java8-recovery`：为已恢复的普通具名 `try` 补齐有证明的正常续接来源。

## Impact

`jarde-java` Region 记录同一控制流证明的物理身份。公开 Engine 回归更新现有循环转移覆盖检查；Builder、emitter 和根门面继续使用现有报告契约。
