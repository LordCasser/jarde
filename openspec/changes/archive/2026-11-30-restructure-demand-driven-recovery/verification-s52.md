# S5-6.2 泛型声明与使用的类级事务验证

## 初始工作区对照

源码基线为 `0a0be584`。文档提交 `e79876a1` 之前和之后，六个在途 Rust 文件的 Git 补丁摘要均为 `9056157c98835d6c9c07cc27e6aa1e1b31075914`。以下初始结果用于区分原有补丁的影响，最终验收以收口后的复跑结果为准。

用 OpenJDK 23.0.1、`CARGO_BUILD_JOBS=1`、`CARGO_INCREMENTAL=0` 和 `--test-threads=1` 验证。每项 Cargo 验证结束后执行 `cargo clean --offline`。

- `cargo test -p jarde-java --lib --offline` 通过 686 项，忽略 2 项。`cargo test -p jarde --lib --offline` 通过 303 项。
- 固定 bcprov 语料上的 `s38`、`s39`、`s41` 通过。`s46` 默认栈与 `s51` 类级计划各通过 4 项。
- `s40` 的 59 类逐类对照中，开发集 `AnalysisSteps` 从 4,981,431 增至 5,000,656，`IrItems` 从 4,965,645 增至 4,966,461，`IrEdges` 从 95,595 增至 96,404。保留集与其余计费维度一致。原精确账本断言因此失败。
- 9 个开发集类有计费差异。`LongArray` 增加 16,687 个 `AnalysisSteps` 和 764 个 `IrEdges`。在隔离树中分别去掉各处改动并测量，确认同类私有调用进入 `declared_call_binding` 贡献了 19,203 个 `AnalysisSteps` 以及全部 `IrItems`、`IrEdges` 增量。继承字段写证明贡献 6 步，声明分量分组贡献 16 步。接入继承字段消费者检查的前后两版逐类账本一致。
- 固定样本 `bcprov-jdk15on-152.jar` 的 SHA-256 为 `5329ddefb3c92927eef5d5e28f955a961cd9b776d0d69c0c93138c728fc17060`。

## 公共入口验证

`s52_generic_declaration_closure` 经 `Engine::class_source_with_evidence` 验证三个场景。两组组合变形分别更改类名、成员名、字面量和赋值前的指令位置。生成类在隔离原始目标类的 classpath 下原样重编并执行，返回值及字段状态经 driver 核对，stdout 一致。同类字段引用保持物理 owner，继承调用的有序名称和描述符一致。原类常量池从子类开始解析继承调用，重编类直接从同一父类开始解析。两者的声明目标相同。

`Split` 对照在初始补丁下失去独立 getter 的泛型签名，新事务保留 `List<String>` 字段及其读取方法，并让依赖类头的分量整体保留擦除。三档 evidence 的正文按字节比较。输出预算给足时整类一致，少一字节时带原始 `OutputBytes` 停止原因，类头、字段、方法声明及投影正文均未半提交。账本冲突测试另行验证同一物理槽冲突不会影响独立分量，保留使用收据与 BCI 映射。

旧普通签名路径的公开反例也已覆盖。若 `H` 的泛型类头被拒绝，原来的 `H<Value> identity(H<Value>)` 会引用未发布的类形参。现在保留擦除声明及恢复后的 `return` 正文。在最终作用域修复后，根包库测试通过 304 项，Java 库通过 686 项并保留 2 项原有忽略。格式检查通过。`s38`、`s39`、`s40`、`s41`、`s46`、`s51`、`s52` 最终批次共通过 16 项。每个 Cargo 验证后均完成 `cargo clean --offline`。

## 分量接线后的语料对照

旧参数化父类的擦除回退仅在父类消费证明失败时触发。`s38` 的 59 类质量收据与接线前逐项一致，`s39` 重编与行为矩阵逐项一致，`s41` 同时保住了参数化接口的正例和依赖不足的拒绝边界。

| 分区 | `AnalysisSteps` | `IrItems` | `IrEdges` | `OutputBytes` |
| --- | ---: | ---: | ---: | ---: |
| 开发集 | 5,000,858 | 4,966,490 | 96,407 | 408,495 |
| 保留集 | 391,190 | 69,047 | 7,427 | 26,524 |

相对初始在途补丁，分量收口使开发集增加 152 步、29 个 `IrItems`、3 个 `IrEdges` 和 572 个 `OutputBytes`。额外步数分布在 `CollectionStore`、`Arrays`、`Arrays$Iterator`、`PKIXCRLStoreSelector` 及其 `Builder`。普通方法 `Signature` 新增本类泛型元数检查后，再增加 50 步，涉及 9 个开发集类，其他维度及保留集保持一致。保留集的增量集中在 `Strings$StringListImpl`，为拒绝依赖泛型类头的暂存候选增加 2,922 步和 105 个 `IrItems`，该类的 `OutputBytes` 不变。两分区的 Header、Body 和读取字节数均一致。`OutputBytes` 记录经过预算的发射工作，也包含暂存期间的发射。

独立继承字段检查接入后，6 个既有泛型测试目标的 60 个用例通过。`s2b_engine_declared_methods` 的两个可选完整类对照要求固定的 Linux x64 Corretto 8 构建。本机 arm64 Corretto 8 的 `bin/javac` 指纹不匹配，未取得这两个用例的行为证据。
