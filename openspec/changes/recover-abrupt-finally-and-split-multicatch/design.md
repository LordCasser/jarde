## Context

经逐条反汇编核对双编译器（Corretto 8 与 JDK 23 `--release 8`）产物及 `crates/jarde-java/src/` 源码，确认三类控制流缺口的真实阻断点如下：
1. **`A2::multiCatch` 与 JLS §14.20**：`multiCatch` 为单段连续 `try/catch/finally`（4 条异常表记录，零分段），当前被 `prove_shared_join_finally` / `Shape::SharedFinally`（硬编码单 `catch_type`、`handlers.len() == 3`、4 种硬编码清理形态、仅允许单条/三条 `join`）拦截；且 `multi-catch` 发射缺失 JLS §14.20 互斥检查（`JAVA8_DIRECT_PARENTS` 缺少 `java.io.*` `Throwable` 边）及参数隐式 `final` 不可重赋值检查；注意对存在父子关系的 `(Super, Sub)` 拆为顺序 `catch` 在 Java 中会触发 `already been caught` 编译错误，不能作为回退手段。
2. **`A2::twrSuppressed`**：无 `twr_return_tail`；在 JDK 8 与 JDK 9+ 下卡在四处：① `twr.rs:1326, 2462` 的直线体白名单拒绝分支/抛出 TWR 体；② JDK 8 `twr_lead`（`twr.rs:2407-2615`）硬编码 `enclosing: None`；③ `enclosing_clause`（`region/guard/mod.rs:2345-2376`）仅接纳单基本块直线捕获且缺 `Operation::ArrayLength`；④ `slot 3` 同时复用给资源 `r` 与捕获 `e`，`types/locals.rs:5742` 漏记 `Region::Guard` 外层捕获参数且 `lower.rs:7605` 未在 TWR 体结束时恢复 `self.declared`。
3. **`C3`（`retOverride` / `throwOverride` + 无条件终止 `finally`）**：`C3` 两个真实方法都是**条件式**非正常终止 `finally`（3 基本块分支 DAG，同时含提前 `return`/`throw` 出口与正常完成尾部），其中 `throwOverride` 为仅抛异常 `try/finally` 嵌套于同起始 BCI 外层 `try/catch` 内，触发 `guard::catches`（`region/guard/mod.rs:1954-1959`）误拒外层捕获；无条件终止 `finally` 还须校验 JLS §14.21（后续语句、`for` 更新、`do-while` 条件不可达）。
4. **`D2::tangle`**：首先在预遍历 `NormalFlowView::irreducible_blocks`（`region.rs:3286`）因 `proved_loop_catch_joins` 仅允许单跳直接合流且拒绝含 `break outer` 路径而被拒；其次 `shared_finally_candidate` 硬限制 `handlers.len() <= 5` 且缺分段清理校验跳转支持；最后 `types/locals.rs:5557` 见到 `Region::Guard` 直接返回 `Ok(false)` 阻断内层 `int j` 与捕获 `e` 的 `slot 3` 复用。

## Goals / Non-Goals

**Goals:**
- 基于 CFG 支配/后支配、异常表区间代数、SSA 来源与有界同构证明补齐 `A2`、`C3`、`D2` 及对应通用结构，绝不堆砌单样本 `Shape::*Finally` 变体或 BCI 指纹表；
- 全量满足 JLS §14.20（多异常互斥与隐式 `final`）与 JLS §14.21（不可达语句/循环更新）编译合法性，拒绝一切破坏清理或语义等价的反例。

**Non-Goals:**
- 不修改 `region/guard/loop_transfer.rs`（仅管单循环死 `catch-all` 消除，与 `D2` 无关）；
- 不弱化普通控制流的 `NormalFlowView::irreducible_blocks` 检查；
- 不将 `RecoveryHeaders` 下沉进 `NormalFlowView` 或在 `region/guard/` 重复维护平台类层次表。

## Decisions

### 1. JLS §14.20 互斥与隐式 `final` 证明 + `SharedFinally` 泛化（Task T1）
- 在 `assignability.rs` 补齐 JDK 8/23 平台常见 `Throwable` 直接父链（如 `java/io/IOException -> java/lang/Exception`、`java/io/FileNotFoundException -> java/io/IOException` 等）；由 `report.rs` / `source_proof.rs` 统一产出 `MultiCatchDisjointness` 证明：任一类型对存在父子关系或任一父链未闭合时**拒绝** `|` 合并（且绝不改写为非法顺序重复 `catch`）；同时经 SSA 验证捕获参数槽在处理器内无第二次写入。
- 将 `Shape::SharedFinally` 的单 `catch_type: u16` 与固定 `[u32; 3]` 泛化为 `CatchTypes` + `Vec<u32>`，移除 `handlers.len() == 3` 硬编码门限；以有界直线清理同构检查替代 4 分支硬编码清理（允许读取跨 `try/catch/handler` SSA 不变的预定义局部变量），并放开非 `JoinedValue` 场景的通用 `join` 延续交回 `Walker`。

### 2. 双编译器结构化 TWR 主体与外层 `catch` + 槽作用域隔离（Task T2）
- `twr.rs` 的 `twr`（JDK 9+）与 `twr_lead`（JDK 8）均放开单入口、全正常出口落于 `body.1`（或已证 `twr_return_tail`，同时放开 `Definition::Entry` 参数返回）且全异常出口受 TWR 行覆盖的结构化主体，交由 `Walker` 构造 `Region::Guard { body: Some(Box<Region>), .. }`。
- 为 JDK 8 `twr_lead` 接入 `enclosing_clauses`（按 `clause.ordinal > last_own` 校序），并将 `enclosing_clause` 从单块直线白名单升级为有界处理器子图准入（单入口绑定、无外部正常前驱、正常出口合流或终止、无未解释重叠异常行），复用结构化 `CatchClause` 供 `Walker`、`region/summary.rs` 与 `lower.rs` 统一处理。
- 在 `types/locals.rs::collect_paths` 登记 `Region::Guard` 外层捕获参数以识别多边 `Stack(0)` entry phi；在 `method_build/lower.rs` 对 TWR 头与主体做 `self.declared` 快照并在降低外层 `catch` 前恢复，隔离资源本地槽生命周期。

### 3. 条件式与无条件式非正常终止 `finally`、外层 `try/catch` 组合与 JLS §14.21 门禁（Task T3）
- 不新增 `Shape::*` 变体，在 `FinallyCompletion` 上保留可正常完成形态（含 `finally_body: Some(Box<Region>)` 携带条件 `if (...) return/throw` 的条件式非正常终止）并新增 `AbruptTerminal { dead_save: Option<u32>, drops_caught_with_pop: bool }` 表达无条件终止。
- 在 `finally.rs` 实现有界无环子图同构证明（同时覆盖正常+异常双副本与仅抛异常 `try` 的单异常副本）：所有内部块操作/分支极性/SSA 来源同构；所有提前退出叶同构且不读 `saved`/`primary`；所有正常完成叶（条件式存在、无条件式为 0）分别以 `load saved; return`（或 `goto join`）与 `aload primary; athrow` 结束且 `primary` 仅在该叶读取；识别无条件终止前的死保存槽与 `pop` 丢弃异常形态，并将被消除的 `primary` 绑定/抛出 BCI 记入 `elided_cleanup_bcis`。
- 修复 `region/guard/mod.rs:1954-1959`（`guard::catches`）：当同起始 BCI 的内部 `guarded` 计划所拥有的异常行严格位于外层命名捕获区间之内且外层行 `ordinal > inner_max_ordinal` 时，由外层 `try/catch` 先声明，再让 `Walker` 在外层 `try` 主体内归约内部 `try/finally`。
- 对 `AbruptTerminal` 施加完整 JLS §14.21 门禁：要求 `plan.join == None`，且在区域装配/降低期验证不存在同 `Sequence` 后续兄弟、不充当无 `continue` 的带更新 `for` 完整主体、不充当无 `continue` 的 `do-while` 完整主体。

### 4. 预遍历多跳循环-捕获合流豁免 + 分段 `try/catch/finally` 清理校验跳转与槽复用（Tasks T4–T5）
- **Task T4（`region.rs` `proved_loop_catch_joins`）**：当 `handler` 无正常前驱、处理器可达子图 `C` 全部被 `handler` 支配、全部关联异常行保护块均在 `loop` 内（且 `!= header`）、所有从 `C` 回到 `loop` 的边汇聚于唯一 `j != header`（其余出口离开 `loop` 或终止）且保护块正常路径不构成普通不可归约环时，豁免 `(u, j)` 进 `catch_joins`。
- **Task T5（`finally.rs` / `region.rs` / `types/locals.rs`）**：
  - 取消 `shared_finally_candidate` 的 `handlers.len() <= 5` 硬上限（改受 `Budget` 约束），证明任意 `m >= 1` 排序不相交保护段共享相同顺序捕获元组与 `finally` 处理器、段间无可能抛异常指令，且离开 `try` 与 `catch` 的**每一条**正常出口边都完整执行同构 `finally` 清理副本后无条件跳转至 `join`、外层循环 `continue` 目标、外层循环 `break` 出口或已证 `return`（严禁任何绕过清理的边）；
  - 在 `bounded_shared_finally_body` 保留 `frame.loop_targets` 并把每个已证清理出口桩 `b -> T` 映射至对应循环转移（精确区分内层 `break` 与外层 `continue`）；
  - 在 `types/locals.rs:5557`（`named_catch_slot_for_protected_path`）允许穿透 `Region::Guard` 唯一的 `Region::Try` 子体（同时支持已证不逃逸的多异常捕获槽），解锁内层循环局部变量与捕获参数的槽复用。

## Risks / Trade-offs

- **清理副本绕过与误折叠风险**：若手工篡改字节码使某条分支跳过 `finally` 清理直跳外层循环或副本副作用不一致，误判会造成静默改义。对策：逐出口边强制同构证明并用对抗反例单测验证拒绝。
- **平台异常层次缺失风险**：在 `--policy plain-jar` 无完整 JDK classpath 时，依赖 `assignability.rs` 内置标准 JDK `Throwable` 父链保证标准库异常对可证明互斥，非标准且未解析类仍保守拒绝。

## Migration Plan

按 5 个单关注点任务顺序落地与逐项审查：`T1`（JLS §14.20 + `SharedFinally`）→ `T2`（双编译器结构化 TWR + 外层捕获）→ `T3`（条件/无条件非正常 `finally` + 外层组合 + §14.21）→ `T4`（多跳循环捕获不可归约豁免）→ `T5`（分段 `try/catch/finally` 清理校验跳转 + `types/locals.rs` 槽复用），每步走独立变形与反例验证。

## Open Questions

无。
