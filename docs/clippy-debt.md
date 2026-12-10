# Clippy 历史基线债务（已清零）

`.github/workflows/ci.yml` 的 Clippy 门禁现已执行无任何全局 `-A` 豁免的裸严格模式：

```sh
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
```

本文件保留历史清债轨迹（`.github/workflows/ci.yml` 注释指向此处）。

## 清零历程

| 阶段 | 日期 | CI 全局 `-A` 豁免数 | 摘要 |
| --- | --- | :---: | --- |
| 初始基线建档 | 2026-09-28 | 29 | 首次全工作区 Clippy 统计 322 条历史告警，按精确 lint 名称设临时豁免桥 |
| 严格门增量修复 | 2026-11-10 | 29 | 修复 33 项未被例外表覆盖的新告警（19 生产 + 14 测试） |
| 机械项两波清零 | 2026-11-30 | 29 → 6 | 永久移除 23 项机械 lint 豁免，仅留 6 项高密度/结构性 lint |
| Track 3A（C1–C3） | 2026-12-09 | 6 → 1 | 随 `migrate-facade-proofs-and-hygiene-debt` 清零 `cloned_ref_to_slice_refs`（124）、`needless_borrow`（79）、`collapsible_if`（75）、`large_enum_variant`（18）与 `type_complexity`（107），零新增 `#[allow]` |
| Track 3B（C4） | 2026-12-09 | **1 → 0** | 重构 151 个 `>7` 参数函数为内聚上下文结构/所有者方法，永久移除最后 1 项全局豁免 `too_many_arguments`，裸 `-D warnings` 生效 |

> 历史基线遗留的零星局部 `#[allow(clippy::...)]` 属性归各所属模块按需演进，新变更不得引入全局 CI 豁免。
