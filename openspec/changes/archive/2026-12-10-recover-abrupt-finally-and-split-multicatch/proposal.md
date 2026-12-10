## Why

28 组双编译器对照矩阵与源码实测定位出 3 类相互关联的 Java 8 控制流与异常结构化阻断点（`A2`、`C3`、`D2`）：
1. **`A2::multiCatch` 与 `A2::twrSuppressed`**：`multiCatch` 在 `try/catch/finally` 中具有连续单段多异常捕获、局部变量清理与通用 `join` 延续，且既有 `multi-catch` 发射缺少 JLS §14.20 子类型互斥与参数不可二次赋值校验（平台 `java.io.*` 异常父链亦缺失）；`twrSuppressed` 在 JDK 8 与 JDK 9+ 下均因分支/抛出 TWR 主体、结构化外层 `catch`（JDK 8 `twr_lead` 未接入外层捕获）及资源/捕获共享本地槽作用域泄漏而回退。
2. **`C3::retOverride` 与 `C3::throwOverride`**：除无条件非正常终止 `finally` 外，真实样本同时包含**条件式**非正常终止 `finally`（`if (override) return/throw` 兼有正常完成尾部）以及仅抛异常 `try` 嵌套于外层 `try/catch` 的组合场景（`guard::catches` 会在同起始 BCI 上误拒外层捕获），且无条件终止 `finally` 需要完整 JLS §14.21 可达性门禁。
3. **`D2::tangle`**：含分段 `try/catch/finally` 的嵌套循环首先在预遍历不可归约检查中因多跳 `catch` 重合流被误判为不可归约，进而缺少带清理副本校验的跨保护区非局部 `break`/`continue` 恢复与守卫包裹 `try` 内的捕获槽声明复用支持。

## What Changes

- **JLS §14.20 多异常捕获证明与通用 `try/catch/finally` 恢复**：补齐标准平台 `Throwable` 父链以支持离线互斥证明，对所有 `catch (T1 | ... | Tk e)` 强制子类型互斥与参数隐式 `final` 校验（拒绝非法顺序拆分与未证父子对）；泛化 `SharedFinally` 支持多异常捕获、预定义局部变量清理与任意正常 `join` 延续。
- **双编译器结构化 TWR 与外层 `catch` 恢复**：支持含分支与抛出的 TWR 主体以及结构化外层 `catch`（同时覆盖 JDK 9+ 与 JDK 8 `twr_lead`），并闭合 TWR 外层捕获槽注册与声明作用域快照/恢复（同步补齐 `twr_return_tail` 对方法参数返回的支持）。
- **条件式与无条件式非正常终止 `finally` 及嵌套 `try/catch` 组合**：引入有界多基本块 `finally` 副本同构证明（同时覆盖条件式分支 `return`/`throw`、无条件终止及仅抛异常 `try`），修复同起始 BCI 的外层 `try/catch` 组合拦截，并对无条件终止 `finally` 施加完整 JLS §14.21 不可达门禁。
- **嵌套循环内分段 `try/catch/finally` 与清理校验跳转恢复**：泛化预遍历多跳循环-捕获合流豁免以消除误报不可归约；支持分段 `try/catch/finally` 经已证 `finally` 清理副本执行的跨边界 `break`/`continue`（严禁绕过清理的跳转并区分外层 `continue` 与内层 `break`），并允许守卫包裹 `try` 主体安全复用不逃逸捕获槽。

## Non-Goals

- 不放宽真正不可归约普通控制流图（双入口常规循环、跨循环交错、跳入保护区中段）的保守回退策略。
- 不为单个基准用例硬编码方法名、BCI 偏移或操作码指纹表。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java8-recovery`: 扩展多异常捕获与结构化 TWR（含外层捕获与 JLS §14.20 互斥约束）、条件式/无条件式非正常终止 `finally`（含 JLS §14.21 门禁）以及嵌套循环内分段 `try/catch/finally` 清理校验跳转的恢复与保守拒绝契约。

## Impact

涉及 `crates/jarde-java/src/{assignability.rs, source_proof.rs, report.rs, region.rs}`、`crates/jarde-java/src/region/{composition.rs, summary.rs}`、`crates/jarde-java/src/region/guard/{mod.rs, twr.rs, finally.rs}`、`crates/jarde-java/src/types/locals.rs`、`crates/jarde-java/src/method_build/lower.rs` 及配套变形与重编译执行测试。不触碰 `region/guard/loop_transfer.rs` 或公开 API 签名。
