# 非循环标签块基线

历史巡查只保留说明，原 `LB.java` 及 JADX 文本缺失。以同等的两层控制形状新建 `LabeledWitness`，增加打印路径与循环标签对照。原字节码分别由现代 `javac --release 8 -g:none` 和 Corretto 8 `javac -g:none` 编译，两腿 JVM 输出一致，SHA-256 为 `601515a732401e650fe899eb0d6a6c320d19f221895545122d9cf322ea588260`。本轮实物在 `/tmp/jarde-labeled-proof.R8eLTLuc`，正式夹具随实现交付。[历史巡查](../../../evidence/java-syntax-2026-10-05/labeled-block-patrol/README.md)

| 方法 | 实际绕过 | 公共 `class-source` 基线 |
| --- | --- | --- |
| `twoLabels` | `goto` 8→25 跳过内层与外层的剩余语句，16→22 跳过内层剩余语句 | `if` 区域包含 0、8、11、16、19、22，独立续体为 25；正文引注，原 JVM 按路径返回 111、100、110 |
| `effects` | `goto` 21→56 和 37→48 分别跳过外层与内层剩余打印 | `if` 区域包含 0、21、24、37、40、48，独立续体为 56；正文引注后保留 `after-outer` |
| `loopLabel` | 内层条件走到外层循环退出 | 仍恢复 `break loop`，原 JVM 返回 6 |

前两行的正文诊断均为 `the intermediate join, bridge and outer conditional do not form a closed value`。Grok 4.7 Fast 静态定位到 `method_build::cond_expr::prove_intermediate_join_value` 按树形先行分类，`prepare_conditional_region` 随后整体引注。公共 Region 与字节码的独立实证与此一致。两腿没有声称拒绝正文可重编。后续正反控制及完整重编另行验收。
