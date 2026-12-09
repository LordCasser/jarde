# 同一基本块内前缀的具名 try 来源

## 公开行为与 JVM 对照

父级使用 JDK 25.0.5.1 `--release 8` 和 Corretto `1.8.0_432` 编译真实 Java 8 class，用公开 CLI 恢复单个方法来源和完整类源码。整类文本原样重编，在隔离路径用 `java -Xverify:all` 对照。两种编译输入分别通过以下检查。

| 输入 | 物理行、handler 和正常续接 | JVM 对照 |
| --- | --- | --- |
| `AlignedLedger.reachUpdate(I)I` | `[11,21)`，handler 24，边界 `goto` 21 → 30；前缀写入在 10 | 5 行逐字相同，SHA-256 `7a0db8586e8a9f1c138dc28aed4e9813ac5c4f213a09d3b78cbc4d2b4b97a73d` |
| `SkewedCount.accumulate(I)I` | `[17,25)`，handler 28，边界 `goto` 25 → 34；前缀 `idiv` 在 15，保护体 `idiv` 在 22 | 7 行逐字相同，含两次向调用方传播的 `ArithmeticException`、一个由 `catch` 处理的除零路径，SHA-256 `3eafab9f4e6ec0fa574360acb265d730dbe9f4dbb5060769f64f3c8f0b42f332` |

两例的旧方法来源均缺少范围末端转移。新结果中该指令在 `try` 语句内得到唯一 `Derived` 锚点，物理方法的 class 身份、原始名与描述符和旧结果一致。前缀来源仍位于语句前。移除单个新增锚点后，整张来源图与旧版相同，恢复文本、质量和 fallback 也相同。两种编译产物的提前返回 handler 控制，以及两份 verifier-valid 显式前跳控制，均保持原文本、质量、fallback 和来源。显式前跳在区域选择时已经拒绝。

## 实现与冻结回归

GPT-6 Luna 在 `Walker::flat_named_try_exit` 中增补同一原始块的局部证明。审查将精确物理异常行与原始成员检查限定在此前拒绝的前缀路径。另一个独立 Luna 任务推进 `RECOVERY_SEMANTICS` 至 96，使组合查询游标在已有语义版本检查处失配。Builder、区域认领与源码结构沿用原有路径。

冻结公开 Engine 用例按物理异常行动态定位范围起点及行尾转移，检查来源完整、前缀语句跨度结束在 `try` 前且新锚点绑定真实方法。实现者两个种子单独通过，并用记录的编译命令逐字重建了冻结 `AlignedLedger.class`。

| 已复跑文件 | SHA-256 |
| --- | --- |
| `crates/jarde-java/src/region.rs` | `1717ee90187a3aec1bf33ca9c5ff6a825fad368397e85715502c241aea87961a` |
| `crates/jarde-java/src/artifact.rs` | `0f50df07c4116f4acdc89705889fbc1c49468ab52ad9d0f9b2a2e74ffa5231fe` |
| `tests/p3_loop_transfer_forms.rs` | `7dcd8da3d0504e7df3d99104fc391b9bc84da8b4b9e31bc928497fe083a9e95a` |
| `tests/fixtures/p3-loop-transfer-forms/AlignedLedger.class` | `8384741a0387ed78197a07f0e34617fe711382cce6f9055b4fc6b9d84f968ef8` |

## 融合前跳的直接拒绝

在只含临时探针的副本里，将 verifier-valid 的前跳 `AlignedLedger` 输入直接传给 `flat_named_try_exit`。Canonical 正文起于 7、原始成员为 `[7, 14]`，保护行 `[14,24)`，正文和 handler 均正常续接至 33。完整证明返回 `None`；仅删除单原始成员检查后，同一输入返回 `Some(24)`。两个运行各通过一个断言，输入 class 摘要为 `f4cf6c01244efd4838c1f37eafe0f7273e8390973d4c2f4061a9dd493e587442`。这补充了公开入口提前拒绝的对照。

## 集成验收

- `PROPTEST_RNG_SEED=5350648285461741569` 与 `5350648285461741570` 各通过 10 个公开集成目标共 72 项，包括显式运行的边界控制。Java 库各通过 883 项，保留 2 个既有忽略项。公开目标涵盖具名 catch、临近循环、来源、产物绑定和组合查询游标。
- CI 同参数工作区全目标、全特性 Clippy 通过。定向 `rustfmt --check` 通过。修正上一增量 `handler_terminal_return` 的四处纯格式差异后，`region.rs` 摘要为 `611cec52424a08cccfa3471af02ee239e56861907e6780f18971c7519d4f939b`，本变更的证明函数逐字一致。全工作区格式检查另有既存差异，超出该变更范围。
