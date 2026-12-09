## Why

当两个拟呈现的 Java 结构重复认领同一执行上下文中的字节码块，方法正文可能遗漏写入或将普通汇合误报为循环。源恢复需要指出真实冲突，并保留该方法全部指令的来源。

## What Changes

- 在呈现方法前检查完整 Region 树的 canonical 身份。确认重叠后，用现有整方法引用报告冲突及指令来源。
- 保留未进入 canonical 图的已解码指令，以及现有预算和取消语义。已证明的分支、转接和子程序上下文继续按已有规则呈现。

## Capabilities

### Modified Capabilities

- `java8-recovery`: 未解决的归属重叠必须成为显式整方法拒绝，保留正文引用和来源映射。

## Impact

所有权校验由 `jarde-java::region` 负责，复用[逐指令来源契约](../2026-12-03-preserve-region-fallback-instruction-origins/verification.md)。
