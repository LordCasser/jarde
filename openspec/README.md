# OpenSpec 入口

本仓库使用 OpenSpec 1.11.0 的 `spec-driven` schema，工件以中文编写，结构标题与 `SHALL`/`MUST` 保留英文。当前共有 **[28 份主规格](specs/)**（活跃变更均已完成净契约同步并归档至 [archive](changes/archive/)）。

| 内容 | 入口 |
| --- | --- |
| 当前状态与工作交接 | [handoff](../handoff.md) |
| 能力与边界矩阵 | [支持矩阵](../docs/support-matrix.md) |
| 性能与语义基准报告 | [benchmark](../docs/benchmark.md) · [基准协议](benchmark-protocol.md) |
| 现行外部行为契约 | [主规格（28 份）](specs/) |
| 历史变更归档 | [archive](changes/archive/) |
| 总体架构与不变量 | [架构基线](../JVM_Rust_Engine_Final_Architecture.md) |
| Java 语法对标账本 | [JADX 71 单元账本](evidence/jadx-feature-inventory-2026-09-27/summary.md) |
| 依赖选型与验收映射 | [dependencies](dependencies.md) · [acceptance](acceptance.md) |
| 历史阶段与复核记录 | [roadmap](roadmap.md) · [completion-review](completion-review.md) · [benchmark-review](benchmark-review.md) |

## 校验命令

```sh
openspec list
openspec validate --all --strict --no-interactive
```

## 文档职责与归档净契约纪律

- **`specs/`（主规格与变更内 delta `spec.md`）**：仅承载可观察的外部行为契约（`## Purpose`、`## Requirements` 或 delta 标题、`### Requirement:`、`#### Scenario:`，单条 `Requirement` 正文 `<= 500` 字符）。严禁将测试通过数、运行原流、耗时/内存峰值、内部调用计数、日期流水账或 `results/` 链接写入 `spec.md`。
- **`proposal.md` / `design.md` / `tasks.md`**：只保留当前有效目标、架构契约与精炼验收门，及时清理过时项。
- **`verification*.md`**：独立记录阶段验收摘要与证据索引，不反向复制进 `spec.md`。
- **夹具引用保护**：被 Rust 测试（如 `include_bytes!`）引用的验证夹具须保留原路径或先迁移引用后再归档。
