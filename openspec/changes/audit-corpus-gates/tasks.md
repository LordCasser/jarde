# Tasks

> 收口说明（2026-11-26）：已由 2026-11-10 全仓语料审查、指纹再生（3,680 项，校验 5/5 通过）与 `jarde-reader` 原始 Code 人口核验（184/184 通过）完整闭环。

- [x] 1.1 清点全部未登记 `tests/fixtures` 与 `fuzz/corpus` 项，核实来源、消费者与保留结论。
- [x] 1.2 核验 `jarde-reader` 扫描的全部 `.class` 夹具及源码对照边界。
- [x] 2.1 按最终受控语料集更新 `jarde-reader` class/body/handler/branch-target/subroutine 断言并通过 `cargo test -p jarde-reader --lib`。
- [x] 3.1 更新 `tests/p5_corpus_fingerprint.rs` 分类表以覆盖全部受控输入。
- [x] 3.2 重生成并审阅 `tests/fixtures/corpus-fingerprint.json`，通过 `p5_corpus_fingerprint` 一致性校验。
- [x] 4.1 复跑全仓回归门确认 `jarde-reader --lib` 与 `p5_corpus_fingerprint` 持续通过。
