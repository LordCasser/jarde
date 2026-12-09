> 复用已归档的 [D14 A.2 结构证明](../2026-11-30-restructure-demand-driven-recovery/verification-a2.md)。`region/guard/finally.rs` 持有物理证书，Region walker 负责受限子树，Builder 负责发射及回滚。

## 1. 冻结边界与证书

- [x] 1.1 重新核对 `ImplicitCleanup.run()` 的 Java 8 class、异常表、SSA/CFG、原/JADX/Jarde 完整类与四行 runner；冻结哈希和执行差异，并用 `java -Xverify:all` 复现 JADX 的 `299` 与原类的 `29`。
- [x] 1.2 复用既有 `FinallyCopyProof` 核对 `[0,20)`、两份清理、保存返回、原异常身份及唯一正常出口；已对扩围、不同副本、竞争 handler 与外部入口运行定向拒绝测试。[验收记录](verification.md)

## 2. 有界结构化正文及所有权

- [x] 2.1 受限 Frame 使用外层证书所授权的异常行及半开范围。真实分支/抛出正例恢复，三行竞争异常边及旧式 `jsr` 的 `Call` 边在 Frame 核对中拒绝。[验收记录](verification.md)
- [x] 2.2 核对受保护子树、物理块和 BCI 闭包后原子提交 Guard。公开 Engine 外部入口反例保留物理引用，Region 定向核对预占块、递归预算停止和 ledger 取消均恢复完整 checkpoint。[验收记录](verification.md)

## 3. 融合块的正确发射

- [x] 3.1 在 Guard 子正文中只发射受保护半开 BCI 区间，将已证明的保存值 return 插在唯一正常臂内，清理仅作为一个 `finally` 正文；用完整 Java 8 重编、作用域检查及四种完成路径的值/异常对象/trace 测试验证。
- [x] 3.2 声明规划、条件值预备和来源遍历复用内部正文，物理 owner 归外层 Guard。子树、保存返回和清理的定向预算停止均恢复 Builder 状态。[验收记录](verification.md)

## 4. 独立验收与回归

- [x] 4.1 Root 从重建 CLI 对冻结完整类输出直接以 `javac --release 8` 和 `java -Xverify:all` 运行，逐行比对原/JADX/Jarde；核对默认/all 正文一致、真实 BCI/成员来源完整，明确记录 JADX 的错误路径。
- [x] 4.2 运行 finally、guard、Region 来源、资源、monitor、命名 catch、覆盖型拒绝及预算/取消回归，执行 `cargo fmt --all -- --check`、相关 Rust tests 和 `openspec validate recover-structured-finally-bodies --strict`；记录磁盘占用并清理隔离 Cargo target。
