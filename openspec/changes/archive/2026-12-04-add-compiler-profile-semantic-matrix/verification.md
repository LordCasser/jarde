# JV-A 阶段验收摘要与对照索引

本文件记录 `add-compiler-profile-semantic-matrix` 的验收结论摘要，仅供审计与追溯；可观察行为契约不在本 change 内（无行为规格变更），证据不写入任何 `spec.md`。

## 1. 验收口径

本 change 的验收对象是**测试侧交付**：矩阵必须能在真实编译器上分离三个 profile，并把「通过」限定为四条事实同时成立——恢复文本无 `@bytecode` 且执行完成、隔离目录整类重编成功、`-Xverify:all` 执行成功、运行输出与反射元数据都与原始一致。任何一条不成立都不计为通过。

## 2. 结论摘要

| 维度 | 结论 |
| --- | --- |
| 编译器来源分离 | `native-javac8` / `modern-javac-release8` / `modern-javac-native` 三个 profile 各自独立执行与记账 |
| 对照强度 | 隔离目录重编（不含原始 class）后以 `-Xverify:all` 执行，运行期输出与反射元数据分两路比较 |
| 缺工具 | 缺 JDK 8 时该 profile 逐用例计入 `skipped_missing_tool`，不计入 `passed` |
| 不可比边界 | 现代原生 Java 11+ JEP 181 私有实例 lambda helper 相关用例计入 `incomparable`，数量须等于未声明用例数 |
| 已知负例 | 拼接配方含 U+0002 的用例必须仍被拒绝，恰有一个成员未达结构化质量，计入 `refused` |
| 取消 | 预先取消的预算下 `class_source` 干净停止，不产出正文 |
| 生产影响 | 零代码改动、零新增依赖、零公开模型变化 |

## 3. 对照索引

下列实现与测试均在 `tests/jva_compiler_profile_matrix.rs`。

| 验收点 | 证据位置 |
| --- | --- |
| 三 profile 定义与版本采集 | `CompilerProfile`、`replay_identity`、`discover_profiles` |
| 原始产物、不可比证据、隔离重编与双路对照 | `execute_case` |
| 五个源用例与声明范围 | `cases` |
| 真实超时与工具失败对照 | `blocking_replay_and_invalid_compile_have_distinct_ledger_rows` |
| 缺工具、已知拒绝、预取消与总账校验 | `compiler_profile_semantic_matrix_verifies_profiles_and_separates_accounting` |

## 4. 覆盖限制

- 矩阵不覆盖全部 Java 8 语法，只固定当前已证明可整类重编的用例集；其他语法覆盖仍以 71 单元账本与各语法 change 为准。
- `native-javac8` 是否执行取决于本机工具安装；可重复性由「跳过必须显式计数且账本守恒」保证，不由固定工具路径保证。
## 5. JDK 身份复核

| 配置 | javac | class major | Engine 平台 release | 回放 JVM |
| --- | --- | ---: | ---: | --- |
| `native-javac8` | Corretto 1.8.0_432 | 52 | 8 | 1.8.0_432-b06 |
| `modern-javac-release8` | OpenJDK 23.0.1 | 52 | 8 | 23.0.1+11-39 |
| `modern-javac-native` | OpenJDK 23.0.1 | 67 | 23 | 23.0.1+11-39 |

GLM-5.4 在公开 CLI 使用同一原生 Java 23 字节码复现 `Widening`。它调用 `take(Collection<?>)`，实参静态类型为 `ArrayList<String>`。旧平台 21 缺少拓宽证据，产出带 BCI 的拒绝。平台 23 恢复该调用。父会话用平台 23 的完整恢复源码在隔离目录重编并独立执行 `java -Xverify:all`，得到与原始类一致的三行：`n=2`、`java.util.ArrayList`、`calls=1`。

Astra 跑通实际 profile 选择，两个 JVM 分别通过 `java.specification.version` 和 `java.runtime.version` 报出 feature 与版本。矩阵源码目标仍为 Java 8。独立混装对照将 `javac 17.0.21.0.3` 与 `java 23.0.1` 放入同一工具路径。现代原生行记录 major 61、Engine 平台 23 与回放 feature 23，矩阵通过。

## 6. 不可比输入复核

GLM-5.4 让不可比行也走原始输入编译，然后在 JVM 基准执行和恢复前结束。JDK 23.0.1 产出两份原生 major 67 的类。`capture_order_and_context` 的 BLAKE3 为 `7d0691cce1b6dfa2c3da52a55bbdbc656aad873f43247b5ae88d4567781b6446`，`multi_site_factory_and_method_ref_identity` 为 `357fc54779a46b4e6ce1e4dce1c98ef09e727fd30aed5b1405f9ddc0f4e71f38`。两条各计一次 `incomparable`，完整矩阵仍有 13 条行为通过和 1 条预期拒绝。

## 7. 工具故障与停止复核

正常编译和执行的单步时限为 30 秒。矩阵集成回归使用较短的回放时限，让真实 Java 进程写出 256 KiB 后挂起。结果在 `original replay` 计入一次 `timed_out`，保留输出及已经取得的 class 摘要。另以非法 Java 源码触发 javac 退出失败，在 `original compile` 计入一次 `failed`，保留诊断。两种故障行的通过和不可比计数均为零。正常双 JDK 运行两项集成测试通过，16 条用例账本为 13 passed、2 incomparable、1 refused，超时、失败和缺工具均为 0。

后续独立验收确认 `MultiSiteFactory` 的三个实现句柄均为静态调用。JDK 25.0.5.1 生成的 major 69 类经公共 CLI 恢复，原样重编并以 `-Xverify:all` 复跑，运行与反射输出逐字一致，SHA-256 `0f7615c19c1e5727a657e07cb7d5f91420122ef1a7b7e7241f4b47d2eea1ad2b`。GPT-6 Luna 将该行纳入同一 Engine 矩阵。现代 JDK 25 和 Corretto 8 在场，矩阵两项测试通过，16 行中 14 通过、1 不可比、1 预期拒绝，失败和超时均为 0。`CaptureOrderAndContext` 的私有虚调用随后通过独立变更验收。JDK 25 与 Corretto 8 的矩阵现为 15 通过、1 预期拒绝，失败、不可比和超时均为 0。[私有实例伴生验收](../2026-12-06-recover-modern-private-lambda-helpers/verification.md)

父会话用同一个最终测试二进制重复双 JDK 与混装工具对照，还用一个只阻塞单次原始编译的临时 `javac` 替身验证默认 30 秒截止。从进程状态确认子进程已被回收。测试报告该行 `original compile` 超时，总账 `timed_out=1`、`failed=0` 并退出失败。路径外的实际编译使用原 `javac 23.0.1`。缺 JDK 8 分支本轮核对了源码和计数断言，测试主机保留已安装的 Corretto 8。
