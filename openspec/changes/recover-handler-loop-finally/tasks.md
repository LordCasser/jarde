## 1. 固定语义和负例

- [x] 1.1 以固定 class/probe 的 33 个 BCI、两条异常行与同布局 opcode 为基线，扩展可观察运行到 iterator/hasNext/next/逐项调用抛错，验证原类与固定 JADX 的 Java 8 全源码运行逐路径一致，并记录差异或限制。
- [x] 1.2 制作 verifier 有效的第二循环入口、不同列表/调用目标/循环操作、清理自保护、原 Throwable 改写与额外出口近邻；每个冻结 SHA、`java -Xverify:all` 路径及当前拒绝，验证负例不依赖畸形 class。

## 2. handler 组件的循环事实

- [x] 2.1 在 normal-flow 的现有图中有界证明方法入口不可达组件的唯一根与局部 dominance/自然循环，保留 `dominates` 原语义；固定 Test11 的 BCI 48 成为循环头且 `{48,58}` 不再误判不可约，并以单元测试验证真正多入口、零入口、异常边直入循环及预算/取消仍拒绝。
- [x] 2.2 仅将受证局部循环事实交给区域构造，验证普通方法入口循环、已有 catch-join 与 irreducible 控件的判定保持不变；单独通过预检不算本 change 完成。

## 3. 恢复两份等价迭代清理

D14 A.2 先移除依赖固定偏移的放行并保留可定位回退（见 [A.2 验证](../restructure-demand-driven-recovery/verification-a2.md)）；随后 3.1–3.3 在 `guard.rs` 补齐基于实际异常表、CFG 局部循环、SSA 值与无副作用边界的结构化证明（`RECOVERY_SEMANTICS = 82`）。

- [x] 3.1 用实际异常表、双循环的入口和出口、迭代 SSA 值、调用效果及原异常身份证明副本等价。与两份清理行为不一致、控制流未闭合的近邻区分。
- [x] 3.2 Region 与 Builder 一次取得实际正文及清理所有权，发布一个 `try/finally` 并保留物理来源。证明不成立或执行停止时保留既有回退语义。
- [x] 3.3 以公开 Engine 验证组合变形与反例。原样重编整类，在隔离 classpath 上对照正常完成、正文抛错和各阶段清理抛错。
