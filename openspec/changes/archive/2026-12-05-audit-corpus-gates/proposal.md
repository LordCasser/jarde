## Why

新回归加入永久语料后，reader 的类结构固定值与 P5 内容指纹需要同步。两道门禁的扫描范围和证据不同。先核实输入用途和来源，再登记实际保留的内容。

## What Changes

- 审查 reader census 与 P5 清单发现的每项差异，记录输入来源、消费者和保留结论。
- 按同一份已审查语料更新 reader census 和 P5 指纹，复跑定向门禁并保留可复验命令。

## Capabilities

### New Capabilities

- `corpus-gates`: 从测试入口可以查到仓库语料变更，以及 reader 夹具加载和字节码指令目标验证的结果。

### Modified Capabilities

无。

## Impact

reader 测试负责其 `.class` 夹具及 Code 结构固定值。P5 测试负责两个输入目录的内容指纹和语料维度。已有文件来源和审查结果保存在独立验证记录。
