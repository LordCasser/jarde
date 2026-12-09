## 1. 请求与范围

- [x] 1.1 新增 `SourceTreeRequest`（源码级别、显式环境、`copy_resources`、`path_policy`）与 `SourceTreeManifest`（schema、交付种类、请求回显、物理视图、units、未确认类、resources、limits、usage、execution、diagnostics）。证据：`src/source_tree.rs:39-202`。
- [x] 1.2 交付只枚举请求的物理视图范围并复用它既有的类声明枚举、类候选枚举与 entry 读取，不新建调度器或缓存。证据：`src/source_tree.rs:294-330`。
- [x] 1.3 请求引用未提供的 snapshot 时以输入错误拒绝，不伪造空结果。证据：`src/source_tree.rs:220-228`。

## 2. 路径派生与冲突策略

- [x] 2.1 类路径由声明类名与物理来源派生（嵌套层级、MR 版本、其他变体标签），资源路径同样带来源层级；非 BMP 类名解码为合法 Unicode 路径。证据：`src/source_tree.rs:985-1032`、`tests/jvb_source_tree_delivery.rs:582-603`。
- [x] 2.2 每个路径段在磁盘操作前校验：空段、`.`、`..`、控制字符、`/`、`\`、`:` 一律拒绝。证据：`src/source_tree.rs:1065-1076`、`:1141-1148`。
- [x] 2.3 消歧策略为后到者分配不同路径并标记，产生重复路径警告；拒绝策略保留先到者、把后到者记为被拒并让执行保持非完成。证据：`src/source_tree.rs:1078-1135`、`tests/jvb_source_tree_delivery.rs:316-393`。
- [x] 2.4 写出使用不覆盖既有文件的创建方式，失败时删除半成品。证据：`src/source_tree.rs:1137-1162`、`tests/jvb_source_tree_delivery.rs:479-495`。

## 3. 单元结果与折叠

- [x] 3.1 每个物理定义在 manifest 中恰有一条记录，结果为写出/折叠进 owner/被拒/恢复失败/I/O 失败/停止/未处理之一，并带字节数与文本摘要、成员统计与类执行报告。证据：`src/source_tree.rs:107-149`、`:360-378`、`:496-560`。
- [x] 3.2 已被证明折叠的嵌套类记成 `FoldedIntoOwner` 并指向外层路径，磁盘上不产生独立文件，外层单元列出被折叠定义。证据：`src/source_tree.rs:540-556`、`tests/jvb_source_tree_delivery.rs:498-580`。
- [x] 3.3 交付顺序由物理来源派生，外层类先于其 `$` 嵌套类，MR 与基础变体有稳定位置。证据：`src/source_tree.rs:831-859`、`tests/jvb_source_tree_delivery.rs:520-545`。

## 4. 诚实停止与资源

- [x] 4.1 任何被拒、未确认或失败的条目都使整体执行不得为完成，并带 `source_tree_incomplete_delivery` 原因。证据：`src/source_tree.rs:800-808`。
- [x] 4.2 预取消在任何磁盘操作前返回取消且 units 为空；输出目录创建失败返回失败；路径穿越与非 UTF-8 资源路径被拒且不写出目录外文件。证据：`src/source_tree.rs:240-292`、`:388-418`、`:647-661`、`tests/jvb_source_tree_delivery.rs:394-445`。
- [x] 4.3 输出字节预算按每个类文本与每个资源字节计费；紧预算在写出前停止且目标文件不存在。证据：`src/source_tree.rs:516-538`、`:1164-1172`、`tests/jvb_source_tree_delivery.rs:462-478`。
- [x] 4.4 资源复制只在显式请求时进行：未请求时每条资源记为省略、零字节、不创建资源目录；请求时逐字节读取并按输出字节预算计费。证据：`src/source_tree.rs:152-184`、`:306-330`、`:600-798`、`tests/jvb_source_tree_delivery.rs:260-312`。

## 5. 确定性与 CLI 适配

- [x] 5.1 同一输入与配置导出两次得到除耗时外完全相同的 manifest（条目顺序、路径、结果、计数一致）。证据：`tests/jvb_source_tree_delivery.rs:282-315`。
- [x] 5.2 新增薄 CLI 命令 `source-tree`：`--input/--output-dir/--manifest/--format/--budget` 映射到同一库请求，stdout 与 `--manifest` 文件内容一致，且与库 `export_source_tree` 序列化结果逐字段相同。证据：`crates/jarde-cli/tests/source_tree_cli.rs:57-127`、`crates/jarde-cli/src/main.rs:587-610`、`crates/jarde-cli/src/task.rs:1223-1278`。
- [x] 5.3 CLI 退出码区分用法/已有 manifest 拒绝（2）与预算停止（4），且拒绝时不覆盖已有 manifest。证据：`crates/jarde-cli/tests/source_tree_cli.rs:128-166`。

## 6. 交付收尾

- [x] 6.1 生产改动只新增根 crate 的交付适配与 CLI 薄命令，未改既有公开模型、恢复算法或账本计数。
- [x] 6.2 阶段验收摘要与对照索引写入 `verification.md`。

## 7. 已有交付契约的反例

- [x] 7.1 后续交付停止时，仍记录已随落盘 owner 交付的嵌套类及其 owner 路径。
- [x] 7.2 辅助 manifest 文件写失败时，保留已交付树的主报告和原有文件，树内的合法 manifest 路径可成功发布。命名报告与已有文件冲突时保留原文件，涵盖两种报告共用路径及已交付的 `.java`。
- [x] 7.3 库交付被预算中断时，即使主报告未获输出字节预算，命令仍报告未完成状态。
