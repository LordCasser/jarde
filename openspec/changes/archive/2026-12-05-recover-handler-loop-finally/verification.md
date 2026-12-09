# 异常路径迭代清理归档复验

`cargo test --locked -p jarde --features test-support --test a2_loop_finally_fallback -- --test-threads=1` 在归档前通过 11 项。公共 Engine 恢复的 Test11 形状与改名、换槽、偏移移动和 `checkcast` 的组合变体均保留一个 `try/finally`、一个循环和一次逐项调用。七个有效近邻保留实际异常行和物理回退。复验还覆盖保护区外的可抛操作、前置 `goto` 与独立 handler 绑定块。

`recovered_loop_finally_matches_original_execution` 使用隔离 classpath，在 `java -Xverify:all` 下直接执行原始 class 与原样 Java 8 重编的完整 Engine 源码。正常清理、迭代器创建、`hasNext`、`next` 和逐项清理各有正文正常完成、正文先抛异常两个入口，共十项逐项一致。历史固定 Test11 的 33 个指令位置、原/JADX/Jarde 对照及七个近邻的 SHA 见 [实施验收](../../../evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/implementation-evidence.md)。本次复验使用现存的 Rust 测试入口，历史 README 所指的外部 `replay.sh` 当前未找到。归档同步一条行为要求，OpenSpec 严格验证 385/385，`git diff --check` 通过。
