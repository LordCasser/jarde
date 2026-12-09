## Why

具名 `catch` 的分支能进入恢复树，但其私有终结返回块有时留在子句之外。公开整类源码会引用 handler 指令，遗漏可执行的返回。由真实 javac 生成的普通具名行已经复现。

## What Changes

- 在普通具名子句内呈现两条分支独占的终结值返回，保持条件、分支求值和返回的物理来源。
- 子句之外的共享后续和未获证明的分支继续走已有呈现路径。

## Capabilities

### Modified Capabilities

- `java8-recovery`：覆盖具名 handler 私有的终结值返回。

### New Capabilities

## Impact

`jarde-java` 的 Region 走访负责归属，Builder 消费现有分支与尾块形态。整类源码、方法恢复和来源映射提供验收证据。
