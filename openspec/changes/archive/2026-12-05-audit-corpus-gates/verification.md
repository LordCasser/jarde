# 语料门禁核验

## 基线复现

2026-12-05 在共享工作树上执行以下命令。Rust 1.99.1，OpenJDK 23.0.1。

```sh
cargo test --locked -p jarde --test p5_corpus_fingerprint
cargo test --locked -p jarde-reader --lib classfile::tests::repository_class_fixtures_validate_without_false_target_rejections -- --exact
```

P5 报告 42 项 `unlisted`，已有记录的输入无 `changed` 或 `vanished`。另四项维度、行和分类检查通过，写入清单的测试默认忽略。reader 对夹具完成解码后，人口断言实际为 `(1916, 8419, 1715, 6839, 18)`，当前断言为 `(1903, 8368, 1665, 6747, 18)`。这些字段依次为 class、Code、异常表、跳转目标和 jsr。

历史全仓语料闭环保留在仓库交接记录。当前写前 P5 已有 3728 条记录，其中包括此前加入的 9 项布尔值合并夹具。真实门禁对全部既有条目校验路径、字节数及 BLAKE3，无缺失或变更。

## 输入归因

| 夹具目录 | 新指纹 | 来源与消费者 |
| --- | ---: | --- |
| `java17-instanceof-binding-source` | 4 | `Bindings`, `Labels`, `Patterns`, `Driver` 源码由同名测试读取，在临时目录编译并执行 |
| `java17-integer-switch-source` | 3 | `Consts`, `Switches`, `Driver` 源码由同名测试编译，覆盖 Java 版本、变体和来源 |
| `p3-lambda-block-body` | 6 | 两组 `Donor`/接口/`Driver` 源码由同名测试编译，经原始、Jarde 和 JADX 执行对照 |
| `p3-lambda-direct-alias` | 8 | `Owner`, `Other`, `Op` 的源码和冻结 class，加 `Driver.java` 和用于原指令归属及重建的 `run.sh` |
| `p3-latch-test-array-reads` | 4 | 两份源码和两个冻结 class，由同名测试覆盖恢复、异常次序及真实存储拒绝 |
| `p3-loop-transfer-forms` | 2 | `LoopTransfers.java` 及其冻结 class，由同名测试覆盖循环出口、嵌套和变形执行 |
| `p3-nested-try-tail` | 6 | `Tail`, `TailMain`, `Refused` 源码和冻结 class，由同名测试覆盖捕获、后续语句和拒绝 |
| `p3-twr-catch` | 8 | `Refused`, `Shapes`, `ShapesMain`, `Throwing` 的源码和冻结 class，由同名测试覆盖资源关闭及异常顺序 |
| `p3-twr-lead-sequence` | 1 | `single-resource/TR.java` 供同名测试用 JDK 8 和 23 重编、恢复并执行 |

复跑上述九个测试目标并传入 `--include-ignored`，43/43 通过。JDK 8 通过 `JAVA8_HOME` 指定，JDK 23 与 JADX 1.5.6 通过工具路径发现。`bash tests/fixtures/p3-lambda-direct-alias/run.sh` 重建三个 class 并核对反汇编和 verifier 路径。其余十个 class 以 OpenJDK 23 的 `javac --release 8 -g:none` 从仓库源码重建，逐字节一致。

## Reader 增量

对上述 13 个冻结 class 独立运行 `javap -p -c`。遍历每个 Code 体，逐条累计异常表、显式跳转、switch 默认及每个 case 记录和 jsr。表中的跳转目标不计异常处理器，重复指向同一 BCI 的 switch 记录分别计入。

| 夹具目录 | Class | Code | 异常表 | 跳转目标 | jsr |
| --- | ---: | ---: | ---: | ---: | ---: |
| `p3-lambda-direct-alias` | 3 | 10 | 0 | 0 | 0 |
| `p3-latch-test-array-reads` | 2 | 8 | 0 | 11 | 0 |
| `p3-loop-transfer-forms` | 1 | 8 | 1 | 31 | 0 |
| `p3-nested-try-tail` | 3 | 9 | 11 | 20 | 0 |
| `p3-twr-catch` | 4 | 16 | 38 | 30 | 0 |
| 合计 | 13 | 51 | 50 | 92 | 0 |

将该增量加到固定值，结果与实际 reader 扫描得出的五个维度均一致。

## 验收

- `cargo test --locked -p jarde --test p5_corpus_fingerprint -- --nocapture`，默认 5 项全部通过，写清单的再生测试按设计忽略。指纹覆盖 3770 个文件，其中 `tests/fixtures` 3754 个，`fuzz/corpus` 16 个。和写前 Git blob `368d0d08b927d1112d3b2bbbded0a977374a69d5` 比较，清单只增加上述 42 项，旧 3728 项、原相对顺序和所有非 `files` 字段一致。
- `cargo test --locked -p jarde-reader --lib`，184 项全部通过。对写前 Git blob `eb6dba4a39dee71f5ba4ba6946fa066bf2f5bc07` 的差异局限在一个测试的固定值和新增夹具说明。
- `git diff --check` 与 `openspec validate audit-corpus-gates --strict` 通过。
