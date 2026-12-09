## 1. 按方向层不可分裂的容量与分页截断模型

- [x] 1.1 在 `src/focus/hot_region.rs` 引入 `RegionCapState`（`Exhausted { peak }` / `CappedAt(usize)`）、`RegionCapBounds`、`LayerCoverageState` 与 `ClosureCoverage`，取代松散并行的全局 `depth`/`coverage` 字段，实现子集感知的逐层 `observe_closure` 归并规则与 `HotRegion::satisfies_window`（含 `.max(1)` 归一化、扩容/缩容/正交方向/晋升种子/深度逐层校验，绝不对 `BTreeSet` 切片）。验证：在 `src/focus/hot_region.rs` 新增 M1–M5 归并状态机单测。
- [x] 1.2 在 `src/focus/session.rs` 的全部 6 处容量截断路径（种子溢出、`record_resolved_neighbor` 与 `record_neighbors` 4 处 `!has_capacity` 早停，保持未确认位置不额外读类头）精确追踪 `core_capped` / `boundary_capped` / `peak_core` / `peak_boundary`，并在 `collect_incoming_neighbors` 及多跳 `'expand` 循环中单调累积 `incoming_truncated`（`report.page.has_more || scan.has_more`）。验证：在 `tests/focus_hot_regions.rs` 新增扩容、缩容、无截断小图温命中、正交方向归并、晋升种子归并及高扇入 `> 256` 反向引用截断回归测试，并保持 `cold_focus_with_zero_boundary_parses_at_most_two_class_headers` 通过。

## 2. 完整恢复缓存、执行态合并与 `DECOMPILED` 门禁加固

- [x] 2.1 在 `src/focus/session.rs` 加固 `recover_focused_methods`（捕获 `load_header_and_bloom` 停止错误、合并 `rec.analysis().execution` 与 `rec.recovery().execution`、仅双完整时写入 `recovered_methods` 并在未完成时早停）、`recover_core_classes`（仅完整且满足 `Ergonomic` 完整盘点时写入 `recovered_classes` 并在未完成时早停）、`matching_method_ids_for_window`（缺失类头返回 `None`）及 `focus()` 的 `decompiled` 盖章门禁。验证：在 `tests/focus_hot_regions.rs` 新增紧预算中断 `CoreClasses` 与 `CoreMethodsOnly` 恢复及放宽预算重试的端到端回归测试。

## 3. 回归与结构门禁校验

- [x] 3.1 运行 `cargo fmt --all -- --check`、CI `clippy -D warnings`、`cargo test --offline --lib focus::`、`cargo test --offline --test focus_hot_regions`、`cargo test --offline --test p5_benchmark` 与 `openspec validate --all --strict --no-interactive`，全部通过后勾选任务项。
