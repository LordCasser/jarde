## 1. JLS §14.20 多异常捕获证明与 `SharedFinally` 泛化（`A2::multiCatch`）

- [x] 1.1 在 `assignability.rs` 补齐标准 JDK 平台 `Throwable` 直接父链，在 `report.rs`/`source_proof.rs` 为所有 `CatchTypes::Named(types.len() >= 2)` 强制 JLS §14.20 子类型互斥与捕获参数不可二次赋值证明（拒绝父子对、未解析父链及顺序非法拆分）；在 `region/guard/{mod.rs, finally.rs}`、`region.rs`、`method_build/lower.rs`、`types/locals.rs` 将 `Shape::SharedFinally` 泛化为多异常捕获、预定义局部变量同构清理与通用 `join` 延续。验证：`A2::multiCatch`（Corretto 8 与 JDK 23 `--release 8`）及变形样本经公开 `Engine` 重编译执行一致；`IOException | FileNotFoundException`、自定义 `SubEx | BaseEx`、重赋值捕获参数、插队异常行与非同构清理反例均被拒绝。

## 2. 双编译器结构化 TWR 主体与外层 `catch`（`A2::twrSuppressed`）

- [x] 2.1 在 `region/guard/{mod.rs, twr.rs}`、`region.rs`、`region/{composition.rs, summary.rs}`、`types/locals.rs`、`method_build/lower.rs` 中将 JDK 9+ `twr` 与 JDK 8 `twr_lead` 的主体升级为结构化 `Walker` 子体（同步放开 `twr_return_tail` 对 `Definition::Entry` 参数返回的支持），为 `twr_lead` 接入有序 `enclosing_clauses` 并将外层 `catch` 升级为结构化 `CatchClause` 子区域，登记 `Region::Guard` 外层捕获参数槽并在 TWR 主体结束后恢复 `self.declared`。验证：`A2::twrSuppressed`（双编译器四组布尔输入验证主/压制异常与关闭顺序）及多资源/参数返回变形样本重编译执行一致；顺序颠倒外层行、反转 `addSuppressed`、绕过 `close()` 与三次写 lead 槽反例均被拒绝。

## 3. 条件式与无条件式非正常终止 `finally` 及 JLS §14.21 门禁（`C3`）

- [x] 3.1 在 `region/guard/{mod.rs, finally.rs}`、`region.rs`、`types/locals.rs`、`method_build/lower.rs` 中扩展 `FinallyCompletion`（新增 `AbruptTerminal`，不新增 `Shape::*` 变体），实现正常/异常双副本与仅抛异常 `try` 的有界无环子图同构证明（同时支持条件式与无条件式提前 `return`/`throw`、`dead_save`、`pop` 丢弃及 `elided_cleanup_bcis`），修复 `guard::catches` 同起始 BCI 外层 `try/catch` 组合拦截，并对 `AbruptTerminal` 施加完整 JLS §14.21（后续语句、`for` 更新、`do-while` 条件）门禁。验证：`C3::retOverride`/`throwOverride` 与 `FINALLY_EXPLICIT_RETURN` 及变形样本双编译器重编译执行返回值与副作用顺序全一致；非同构副本、读取 `primary`、吞异常合流及 JLS §14.21 反例均被拒绝。

## 4. 预遍历多跳循环-捕获不可归约豁免（`D2` Gate 1）

- [x] 4.1 在 `region.rs` 泛化 `proved_loop_catch_joins`，对无正常前驱、内部全支配、`loop` 内受保护且汇聚于唯一非循环头重合点（其余出口离开循环或终止）的多跳 `catch` 子图豁免不可归约误报，严守普通不可归约循环不变。验证：`D2::tangle` 通过 `irreducible_blocks(&catch_joins)`，而外部正常边入处理器、跳入内层循环体及真正双入口循环反例仍返回 `Irreducible`。

## 5. 嵌套循环内分段 `try/catch/finally` 清理校验跳转与槽复用（`D2` Gates 2–3）

- [x] 5.1 在 `region/guard/{mod.rs, finally.rs}`、`region.rs`、`region/summary.rs`、`types/locals.rs`、`method_build/lower.rs` 移除 `handlers.len() <= 5` 硬上限，实现分段 `try/catch/finally` 逐出口边同构 `finally` 清理证明与 `finally`-mediated `LoopContinue`/`LoopBreak` 目标精确映射（区分外层 `continue` 与内层 `break`），并修复 `types/locals.rs:5557` 穿透 `Region::Guard` 唯一 `Region::Try` 子体的槽复用判定。验证：`D2::tangle`（全 3 组输入）及变形样本（含内层循环后追加语句、3 层嵌套循环与共享槽）双编译器重编译执行一致；绕过 `finally` 跳转、含额外副作用间隙、跳入保护区中段与异构清理反例均被拒绝。

## 6. 里程碑全门禁与双编译器矩阵回归

- [x] 6.1 运行 `cargo fmt --all -- --check`、CI `clippy -D warnings`、全部 `jarde-java` 守卫/区域/局部变量测试、28 组双编译器对照矩阵（确认 `A2`、`C3`、`D2` 全部转为 `EQUIV` 且既有 21 组零回退）与 `openspec validate --all --strict --no-interactive`。
