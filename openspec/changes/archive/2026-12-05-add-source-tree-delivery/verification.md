# JV-B 阶段验收摘要与对照索引

本文件记录 `add-source-tree-delivery` 的验收结论摘要，仅供审计与追溯；可观察契约写在 `specs/artifact-views/spec.md`。

## 1. 验收口径

源码树交付的验收不看「生成了多少 `.java`」，而看三件事：**记账完整**（范围内每个物理定义都有明确去向，没有任何静默覆盖）、**诚实停止**（被拒、失败、取消、预算耗尽都不得报告完成）、**可重复**（同输入同配置两次交付产生相同 manifest）。另外必须明确：交付完成不等于可重构建项目、可无依赖编译或运行等价。

## 2. 结论摘要

| 维度 | 结论 |
| --- | --- |
| 记账 | 每个物理类定义各一条记录，去向为写出/折叠/被拒/恢复失败/I-O 失败/停止/未处理 |
| 不覆盖 | 写出以不覆盖方式创建；重复定义的两种策略都有确定行为与诊断 |
| 折叠 | 已证明的嵌套类记成折叠并指向外层路径，不产生重复文件，外层单元列出被折叠定义 |
| 路径 | 由声明类名与物理来源派生；嵌套层级、MR 版本、其他变体各有稳定段；危险段在磁盘操作前拒绝 |
| 资源 | 显式 opt-in；逐字节按输出字节预算计费；未请求时零读取、不创建资源目录；不执行、不生成构建脚本 |
| 完成度 | 任一被拒/未确认/失败条目都使执行非完成，并带固定原因 |
| 取消与预算 | 预取消不写文件；输出字节预算紧时在写出前停止 |
| 既有文件 | 目标文件已存在时内容保持原样，单元记为 I/O 失败，执行为失败 |
| 确定性 | 同输入同配置两次交付的 manifest 除耗时外完全相同 |
| CLI | `source-tree` 的 stdout 与 `--manifest` 文件一致，且与库 manifest 逐字段相同；拒绝与预算停止有不同退出码 |

## 3. 对照索引（验收点 → 证据位置）

| 验收点 | 证据位置 |
| --- | --- |
| 请求/manifest 模型 | `src/source_tree.rs:39-202` |
| 复用既有枚举与读取 | `src/source_tree.rs:294-330` |
| 未知 snapshot 拒绝 | `src/source_tree.rs:220-228` |
| 类/资源路径派生 | `src/source_tree.rs:985-1032` |
| 路径段校验 | `src/source_tree.rs:1065-1076`、`:1141-1148` |
| 冲突消歧/拒绝 | `src/source_tree.rs:1078-1135`、`tests/jvb_source_tree_delivery.rs:316-393` |
| 不覆盖式写出与半成品清理 | `src/source_tree.rs:1137-1162`、`tests/jvb_source_tree_delivery.rs:479-495` |
| 单元去向枚举与记录 | `src/source_tree.rs:107-149`、`:360-378` |
| 折叠进 owner | `tests/jvb_source_tree_delivery.rs` 的 `proved_nested_class_folding_and_non_bmp_names_deliver_without_duplicate_files`，含外层文件已写出、后续条目触发 `MethodBodies` 预算停止的对照 |
| 交付顺序 | `src/source_tree.rs:831-859`、`tests/jvb_source_tree_delivery.rs:520-545` |
| 非完成汇总 | `src/source_tree.rs:800-808` |
| 预取消 / 输出目录失败 | `src/source_tree.rs:240-292`、`tests/jvb_source_tree_delivery.rs:446-461` |
| 路径穿越拒绝 | `src/source_tree.rs:388-418`、`:647-661`、`tests/jvb_source_tree_delivery.rs:411-445` |
| 输出字节预算 | `src/source_tree.rs:516-538`、`:1164-1172`、`tests/jvb_source_tree_delivery.rs:462-478` |
| 资源省略/复制 | `tests/jvb_source_tree_delivery.rs:260-312` |
| 确定性 | `tests/jvb_source_tree_delivery.rs:282-315` |
| 非 BMP 类名路径 | `tests/jvb_source_tree_delivery.rs:582-603` |
| CLI 与库一致 | `crates/jarde-cli/tests/source_tree_cli.rs:57-127`、`crates/jarde-cli/src/task.rs:1223-1278` |
| CLI 退出码与 manifest 不覆盖 | `crates/jarde-cli/tests/source_tree_cli.rs:128-166` |

## 4. 覆盖限制

- 交付完成只声明范围内每个物理 entry 已被记账并干净写出；不声明产物可重构建、可编译或运行等价。
- 资源类别沿用既有物理候选枚举，不由本 change 定义。
- CLI 的薄适配性由 `analysis-contracts` 既有契约负责，本 change 只提供回归证据。
- 主报告和辅助 manifest 的测试均使用真实命令。写入或 flush 后的故障清理经代码检查，未做磁盘故障注入。

## 5. 交付反例验收

- `cargo test --locked --test jvb_source_tree_delivery` 通过 4 项。外层 class 写出后，后续 `MethodBodies` 停止仍保留已折叠的嵌套定义、owner 路径及外层磁盘文件。
- `cargo test --locked -p jarde-cli --test source_tree_cli --test task_cli` 通过源码树 CLI 的 3 项及通用 CLI 的 15 项。后者另有 2 项显式 release 专用用例未运行。
- 辅助文件已存在时，原字节和已交付树保留，独立的主报告仍可交付。树内由库创建父目录的合法辅助路径可写。主报告和辅助文件目标相同或互为路径别名时，现有内容保持原样。命名主报告指向本次已写出的 `.java` 时，文件字节及摘要与库交付一致，命令报告主输出 I/O 失败。
- 预算回归用同一输入对照两阶段。库的输出字节预算中断且主报告欠额时，修前退出 2，修后退出 4。仍保留已写出的树及标准错误的额度拒绝详情。库全部交付、只有主报告欠额时退出 2。两种拒绝均不创建命名主报告。
