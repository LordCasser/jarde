## Why

`JV-A` 要求用真实编译器产物确认恢复结果可原样重编并运行等价，但既有回归只覆盖单一 `javac` 来源，无法区分三类输入：JDK 8 原生 `javac`、现代 `javac --release 8`、未改 major 的现代原生 `javac`。没有这层分离，Java 8 语法恢复的通过可能来自编译器版本差异，而不是语义正确；同时缺少可供审计的口径把「工具缺失」「负例拒绝」「不可比边界」与真实通过分开。

## What Changes

- 新增测试侧回归 `tests/jva_compiler_profile_matrix.rs`：用三个显式编译器 profile 对同一组语义用例完成「编译原样 → 恢复 → 隔离目录整类重编 → `-Xverify:all` 执行对照」。
- 对照分两路：运行期输出（返回值、异常、可观察副作用顺序）与反射元数据行分别比较，任一路不同即该用例不通过。
- 账本口径显式分账：`passed` / `skipped_missing_tool` / `timed_out` / `incomparable` / `refused` / `failed` 互不折叠；缺 JDK 8 的 profile 逐用例计入跳过，已知负例计入拒绝，未纳入现代原生声明子集的用例计入不可比。
- 输入 digest 与编译器版本写入每条观测，保证观测可追溯到具体产物与工具。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

无。本 change 是测试侧语义回归交付：不改变 `Engine` 的可观察行为、输出模型或错误语义，因此**无行为规格变更**；验收证据见 `verification.md`。

## Impact

- 生产代码零改动，只新增一个集成测试文件，全部通过既有公共 API（`Engine::open`、`class_source_with_evidence`、`task_budget`、`RecoveryEvidenceRequest`、`SourceTarget`、`RuntimeProfile`）驱动。
- 不新增依赖、不改公开模型、不改恢复算法、不改 `RECOVERY_SEMANTICS` 账本计数、不改 CI 例外表。
- 前提：本机需有 JDK 8 才能执行 `native-javac8` profile；缺失时该 profile 显式跳过并计入 `skipped_missing_tool`，不降低其余两个 profile 的通过要求。

## 未成文/假设

- 矩阵不声称覆盖全部 Java 8 语法；它只固定当前已证明可整类重编的用例集，其余语法覆盖仍以 71 单元账本与各语法 change 为准。
- 现代原生 `javac`（Java 11+ JEP 181 私有实例 lambda helper）下的两个用例当前不可比，按 `incomparable` 单列；这记录的是已知边界，不是通过，也不是本 change 修复的对象。
- JDK 8 profile 是否执行取决于本机工具安装，跨机器可重复性由「跳过必须显式计数」保证，而不是由固定工具路径保证。
