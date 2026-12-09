# 实施验收（2026-09-25）

`ShortCircuitValue` 现在以私有测试边表记录每个比较的 fallthrough/taken，并按前向拓扑和精确前驱集合收集闭合无环图。生产者极性取自解码的整数常量，不能由末次跳转的位置推断。SSA、唯一 Phi、唯一静态 `Z` 字段写入和测试值树仍逐项证明；超出展开上限或请求预算时不发布部分赋值。

- `cargo test -p jarde-java --lib --test p3_short_circuit_chain_controls`：164 个库测试、1 个三测试双消费控制通过。库测试包含已有两测试 `&&`/`||`、纯三测试 OR、非布尔生产者与独立效果拒绝。
- `cargo test -p jarde --test p3_region_owner_overlap --test p3_region_fallback_origins --test p3_short_circuit_exception_chain --test p3_short_circuit_exception_edge`：5 个额外入口、低来源预算和真实异常边控制通过；三元 OR 额外入口保持一个完整拒绝 owner。
- `cargo test -p jarde --test p3_mixed_short_circuit_field -- --include-ignored`：默认结构/来源测试及需 JDK 的完整类测试均通过。原源码以 `javac --release 8 -g:none` 重编的 class 与冻结 class 逐字节相等；恢复完整类经 `javac --release 8`、`java -Xverify:all` 后，两方法的 16 行字段值及 `b()`/`c()` 次数与冻结轨迹逐字一致。
- `rustfmt --check`（三个相关 Rust 文件）和 `openspec validate recover-mixed-short-circuit-field-values --strict` 通过。`cargo clippy -p jarde-java --lib` 与 `cargo clippy -p jarde --test p3_mixed_short_circuit_field` 退出 0，仍报告仓库其他位置的既有告警。全包 `--tests` Clippy 被并行变更的 `class_initializer_candidates.rs` 调用参数缺失阻断；本变更没有改动该文件。

## 2026-12-05 合同 95 独立复验

完整类回归 2/2，两种混合分支的 Java 8 重编和 verifier 对照合计 16 路。`andOr` 和 `orAnd` 各呈现一次静态字段写入并保留全部指令来源。冻结输入、预期轨迹和基线见 [混合短路字段证据](../../../evidence/java-syntax-2026-09-25/mixed-short-circuit-field/analysis.md)。

转接回归 6/6，闭合纯转接通过 32 路对照，双入口、独立效果及异常边仍拒绝。真实三测试异常链和第二消费控制各 1/1。方法级实际重叠对照为 `Cf03Ambiguous.f`，见 [所有权独立验收](../2026-12-05-refuse-overlapping-region-ownership/verification.md)。`ChainExtraBoundary.assign` 作为已证明纯转接正例。
