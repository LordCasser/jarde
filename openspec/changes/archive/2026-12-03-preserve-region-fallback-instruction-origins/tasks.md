## 1. 确认可靠的指令归属

- [x] 1.1 用永久 `PostfixHandlerBoundary` 样本追踪 Region fallback、canonical 块、SSA、原始 CFG 和 Code 的 BCI 集合，明确 BCI 3–12 在哪一层丢失；核对 `covered_bcis` 的唯一/其他调用者。
- [x] 1.2 固定普通、融合、`jsr` 克隆、不可达与部分解码样本。记录每条引用的物理指令起点，另用 `ChainExtraBoundary` 复核相邻结构化路径的 BCI 8、26、29。

## 2. 最小修复

- [x] 2.1 仅在 Region fallback 来源采集路径上，以已证明同一 canonical 块的已解码指令替代块起点列表；保留 `unaccounted()`，稳定去重和路径归属，不改变拒绝理由或结构选择。
- [x] 2.2 计入已有预算并轮询取消；对无完整指令证据的块保守报告已知起点，不虚构字节码。

## 3. 独立验收

- [x] 3.1 核对完整来源表和各条拒绝引用的物理指令集合，验证默认与完整正文一致、来源采集和证据发布停点，以及公开预取消。复跑原 class 与 JADX 的 handler-boundary 行为对照和相邻 Region 回归。见 [验收记录](verification.md)。
