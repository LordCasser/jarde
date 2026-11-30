# S4 验证记录（5.1–5.6 / A4.1–A4.3 阶段门对照）

## 记录身份

- 记录日期：**2026-11-23**。
- 对照基线（pre-S4）：`b7154ca4`（`Record the 4.7 check and the S4 next step`，S3b 全部验收完成态）。
- S4 已提交机制链：
  - **5.1**（`cd27c85d`、`77866ba5`、`f65ced93`）：`RegionSummary` / `reconcile_account` A4.1 发布前与 CFG/SSA 对账门（`jre_region_summary_account_mismatch`）。
  - **5.2**（`2c29160e`）：可约循环 `loop_break_body` 经 `summaries_of` + `composed_account` 接入共同合同，`tests/p3_loop_break_body_morphs.rs` 4 变形全绿。
  - **5.3**（`14063050`…`3a52951c`）：前缀可选 `try_composed_protected_loop`、同范围多行命名 `catch`、`named_dispatch` 有序异常表行号与 `reconcile_named_try_dispatch` A4.2 throw-site 保护归属对账。
  - **5.4**（`20ae9897`）：统一 `Walker` 试探回退（`with_monitor`/`with_continuation_trial`/`restore_try_trial`）、共享 `CanonicalEdgeIndex`、按共同接受域替换五项固定形状/手写归属判据。
  - **5.5**（`f78e03a4`）：A4.3 `finally`/TWR/monitor/legacy JSR/旧 `goto` 缺口与 BCI 来源回归收口（66 方法 pre-S4 对账零差异）。
  - **5.6**（本轮）：默认 2 MiB 线程栈可报告停止修复（`crates/jarde-java/src/region.rs` `#[inline(never)]` 栈帧拆分 + `crates/jarde-java/src/normal_flow.rs` 按 `openspec/dependencies.md` 将递归 `tarjan_scc` 改为迭代 `kosaraju_scc`）、`tests/s46_default_stack_stop.rs` 新增、`tests/s40_bcprov_resource_gate.rs` E1 归因刷新，以及本阶段门实测记录。
- 实测环境：macOS 27.0.0（arm64），`rustc`/`cargo` 同 workspace 离线构建；JDK oracle 双轨：`corretto-1.8.0_432` 与 `openjdk-23.0.1`（`--release 8`）；外部只读真实包 `bcprov-jdk15on-152.jar`（2,903,072 bytes，路径同 s38–s41，目标代码从未执行）。

## A4.1–A4.3 逐项对照

| 验收 ID | 判定 | 权威证据 |
| --- | --- | --- |
| **A4.1**（CFG/SSA 区域账本对账；循环/分支组合不依赖固定布局） | **满足** | `crates/jarde-java/src/region/summary_tests.rs` 23/23；`tests/p3_loop_break_body_morphs.rs` 4/4（基线/改名/前导语句/额外局部，重编译运行逐字节一致）；fixture 语料库对账 2,671 方法零失配；`bcprov-jdk15on-152.jar` 全包 debug 默认 2 MiB 栈对账 **2,569 类 / 14,492 方法 / 3 skipped（既有递归门）/ 0 failures**。 |
| **A4.2**（闭合普通 named catch × 循环、throw-site 保护归属、试探零污染、接受域替代与边索引复用） | **满足** | `tests/p3_named_catch_loop_morphs.rs` 6/6；`tests/p3_inner_join_arm_morphs.rs` 2/2；`protected_prefix_loop_tests`、`inner_join_arm_tests`、`prefixed_catch_retry_tests` 覆盖多行命名 catch、外来入口/交叠保护/未决出口/重复归属拒绝及失败零污染；`canonical_edge_index_*` 验证按度访问与全表扫描等价。 |
| **A4.3**（`finally`/TWR/monitor/legacy JSR/旧 `goto` 缺口与 BCI 来源回归） | **满足** | S4-5.5（`f78e03a4`）23 个 `jarde` 集成目标 + 6 项 ignored JDK 运行时 oracle + `LoopTransferFinally`（`v8` / `v8-javac8`）× 双 JDK 4/4 腿逐字节一致；pre-S4 `b7154ca4` 13 类 / 66 方法 `--evidence all --format json` 对比（质量/文本/诊断码/映射 BCI 集）13/13 零差异。 |

## 32 组合矩阵与 16 独立保留集对照（`b7154ca4` vs S4 候选）

在隔离 detached worktree 上分别构建 `b7154ca4` 与 S4 候选 `jarde-cli`，对每个输入程序以 **4 组编译器配置**（`corretto8 -g`、`corretto8 -g:none`、`openjdk23 --release 8 -g`、`openjdk23 --release 8 -g:none`）编译，通过公开 `class-source --policy single-class` 恢复，要求零 `@bytecode`/零 `jarde_refused_body`、同 JDK 重编译并通过与原类 `stdout` 逐字节一致方计 `pass_exact`。

### 组合矩阵（8 程序 × 4 配置 = 32 输入）

| 程序 | 覆盖域 | `corretto8 -g` | `corretto8 -g:none` | `jdk23r8 -g` | `jdk23r8 -g:none` | 变化 |
| --- | --- | --- | --- | --- | --- | --- |
| `M1LoopBreakPrefix` | 5.2 break-body + 前导语句 | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | **+4** |
| `M2LoopBreakExtraLocal` | 5.2 break-body + 额外局部 | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | 保持 |
| `M3CatchLoopBody` | 5.3 族一循环体内 catch | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | 保持 |
| `M4CatchProtectedLoop` | 5.3 族二受保护循环 + `break` | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | **+4** |
| `M5CatchProtectedPrefixLoop` | 5.3 前导语句 + 多行命名 catch | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | 保持 |
| `M6InnerJoinArmPair` | 5.4 非矩阵内合流臂 + `break` | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | **+4** |
| `M7R1LoopCatchDev` | S0 R1 开发集 | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | 保持 |
| `M8R2LabeledExitDev` | S0 R2（未迁移带标签多出口） | `quoted→quoted` | `quoted→quoted` | `quoted→quoted` | `quoted→quoted` | 诚实边界 |

- **矩阵汇总**：`b7154ca4` **16/32** → S4 候选 **28/32**，**净收益 +12/32，零回归（0/32）**。

### 独立保留集（8 新封存 + 8 S0 预注册 = 16 输入）

| 分组 | 程序 | `corretto8 -g` | `corretto8 -g:none` | `jdk23r8 -g` | `jdk23r8 -g:none` | 变化 |
| --- | --- | --- | --- | --- | --- | --- |
| S4 新封存独立保留集（未调参） | `S46QuotaRows`（配额记账：内合流臂 + 条件 `break` 额外局部） | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | `quoted→pass_exact` | **+4** |
| S4 新封存独立保留集（未调参） | `S46PrefixQuota`（前导语句受保护循环 + `break`/异常） | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | `pass_exact→pass_exact` | 保持 |
| S0 预注册保留集 | `R1CatchLoopHoldout`（双层嵌套 try + 循环后抛错，未迁移边界） | `quoted→quoted` | `quoted→quoted` | `quoted→quoted` | `quoted→quoted` | 诚实边界 |
| S0 预注册保留集 | `R2NestedExitHoldout`（嵌套 foreach/for 多出口 + catch，未迁移边界） | `quoted→quoted` | `quoted→quoted` | `quoted→quoted` | `quoted→quoted` | 诚实边界 |

- **新封存保留集汇总**：`b7154ca4` **4/8** → S4 候选 **8/8（100%）**，**净收益 +4/8，零回归**。
- **S0 R1/R2 保留集汇总**：`0/8 → 0/8`（零静默误呈现、零回归，未迁移域边界如实保持）。

## 固定真实包对照（`bcprov-jdk15on-152.jar`）

1. **59 类 / 610 方法族级环境对照（`s38_bcprov_family_probe`）**：`b7154ca4` 与 S4 候选产出 JSON **逐字节完全一致**（零回归，6.44 s）。
2. **两族编译运行矩阵 + 尾 8 保留集（`s39_bcprov_matrix_holdout`）**：**1 passed / 0 failed**（12.17 s）。
3. **真实包净收益四格（`s41_bcprov_net_benefit`）**：**2 passed / 0 failed**（0.39 s）。
4. **全包 2,569 类 / 14,492 方法 A4.1 账本对账（debug 默认 2 MiB 线程栈，未设 `RUST_MIN_STACK`）**：
   - 命令：`cargo test --offline -p jarde-java --lib region::summary_corpus_tests::the_bcprov_package_reconciles_with_the_cfg_and_ssa_of_the_same_run -- --ignored --exact --nocapture`
   - 结果：**1 passed / 0 failed**（23.07 s），输出 `classes 2569 / recovered 14492 / skipped 3 / failures 0`（3 跳过均为既有递归门：`X509LDAPCertStoreParameters::equal` `jre_recursion_bound@471`、`Mod::random` `jre_recursion_reentry@70`、`GF2nPolynomialElement::solveQuadraticEquation` `jre_recursion_reentry@33`）。

## 默认 2 MiB 栈可报告停止、大图/深嵌套与确定性取消

### 栈溢出的两处根因与修复

1. **深嵌套路径（`crates/jarde-java/src/region.rs`）**：修复前 debug 模式下 `region_at -> region_at_inner -> two_way_region` 单层帧高达 **67.1 KiB**（`two_way_region` 43,120 B、`region_at_inner` 23,744 B、`region_at` 272 B），在深度 31 即耗尽 2 MiB 默认栈，比 `MAX_REGION_DEPTH = 32` 提前 1 层中止。经架构一致采用 `#[inline(never)]` 阶段/臂拆分（`MAX_REGION_DEPTH = 32` 保持不变，零语义与计费变更），ARM64 debug 实测栈帧降至：
   - `region_at_inner`：**23,744 B → 1,696 B**（-92.9%）；`two_way_region`：**43,120 B → 544 B**（-98.7%）；`two_way` 单层总计 **7.2–10.7 KiB**（深度 32 < 350 KiB）。
   - `try_region`：**13,344 B → 1,648 B**；`try_level`：**30,208 B → 8,704 B**；`switch` 单层 13.1 KiB；`loop` 单层 8.0 KiB。
2. **大平图路径（`crates/jarde-java/src/normal_flow.rs`）**：S4-5.6 测试 `WideDiamond2048`（6,144+ 基本块）在 2 MiB 栈上暴露 `petgraph::algo::tarjan_scc::TarjanScc::visit` 递归栈溢出（深度 3,543+），该处违反了 `openspec/dependencies.md` 第 46 行「SCC 只用迭代的 `kosaraju_scc`」硬约束。将 `irreducible_blocks` 与 `cyclic_nodes` 两处改为 `kosaraju_scc` 后（输出均收集为 `BTreeSet<usize>`，顺序与语义完全等价），2048 菱形在严格 2 MiB 栈上一次通过。

### 严格 2 MiB 线程栈与确定性取消实测（`tests/s46_default_stack_stop.rs`，4/4 通过，17.92 s）

全部恢复显式运行在 `std::thread::Builder::new().stack_size(2 * 1024 * 1024)` 线程上：

| 用例 | 规模 / 形态 | 结果与实测指标（严格 2 MiB debug 栈） |
| --- | --- | --- |
| `deep_nested_if_else_40_64_128_reports_stop_on_2mib_stack` | 40 / 64 / 128 层嵌套 `if/else` | 零溢出；均返回 `Performed` + 成员 `Stopped(Interrupted { code: "jre_recursion_bound", at: Some(185) })`、`NotProduced`、`Partial`；`AnalysisSteps` `6,842 / 10,466 / 20,135` |
| `deep_nested_try_catch_40_stops_reportably_on_2mib_stack` | 40 层嵌套 `try/catch` | 零溢出；返回 `Performed` / `Complete` + 成员 `Produced` / `Quality::Fallback` / `jre_region_uncovered_blocks`；`66,228` steps / `58,436` IrItems / `85 ms` |
| `wide_shallow_diamonds_256_1024_2048_scale_on_2mib_stack` | 256 / 1024 / 2048 顺序浅菱形 | 全部 `Structured` / `Complete` 零溢出：256 → `4,281,168` steps (`295 ms`)；1024 → `67,453,781` steps (`3,457 ms`，**15.76×**)；2048 → `269,124,437` steps / `17,309,883` IrItems / `16,836,610` IrEdges (`13,041 ms`，**62.86×**，如实记录顺序宽度二次方增长) |
| `deterministic_mid_flight_cancellation_stops_promptly_and_accounts_cleanly` | 1-worker bulk 首个交付方法钩子取消 + 预取消 `class_source` | `8.46 ms` 停止，`status="cancelled"`、`BulkStopKind::Cancelled`、`methods_delivered=1`、`methods_executed=2`、`methods_not_executed=5`、`final_delivered=false`；预取消 `class_source` 返回 `Incomplete` / `Cancelled`、`analysis_steps=0` |

## 逻辑成本与实际成本分列（S0 资源门与 E1 归因）

### 1. 逻辑计费面（`tests/s40_bcprov_resource_gate.rs`，确定性，双跑剥离 elapsed 后 44,332 字符逐字节一致）

| 分区 | 维度 | S4-5.1 (`77866ba5`) | S4-5.2 (`2c29160e`) | S4-5.4..5.6 (`20ae9897` / 当前) | 相对 S4-5.1 变化 |
| --- | --- | ---: | ---: | ---: | ---: |
| 开发集（51 类） | `AnalysisSteps` | `4,980,175` | `4,980,241` | **`4,981,431`** | `+1,256` (`+0.0252%`) |
| 开发集（51 类） | `IrItems` | `4,965,539` | `4,965,539` | **`4,965,645`** | `+106` (`+0.0021%`) |
| 保留集（8 类） | `AnalysisSteps` | `388,268` | `388,268` | **`388,268`** | **`0`** |
| 保留集（8 类） | `IrItems` | `68,942` | `68,942` | **`68,942`** | **`0`** |

- **E1 逐提交、逐类、逐机制归因**：
  - `2c29160e`（5.2）：`org/bouncycastle/math/ec/WNafUtil` `+66 AnalysisSteps / +0 IrItems`（`loop_break_body` 候选经 `summaries_of`/`composed_account` 校验）。
  - `20ae9897`（5.4）：6 个开发类合计 `+1,190 AnalysisSteps / +106 IrItems` — `PKIXNameConstraintValidator`（`+630 / +88`）、`LongArray`（`+356 / +0`）、`ASN1ObjectIdentifier`（`+160 / +4`）、`ASN1TaggedObject`（`+20 / +2`）、`ASN1Sequence`（`+12 / +6`）、`ECFieldElement`（`+12 / +6`）— 源自接受域替换中 `contains_guard_or_nested_try`（按节点计 `IrItems`）与 `summaries_of` 计费，以及 `with_continuation_trial` 干净回滚原被 `visited` 污染的试探路径。
  - 其余 44 个开发类、全部 8 个保留类、以及其余 15 个计费维度（`output_bytes`、`ir_edges`、`method_bodies` 等）均为 **0 变化**。
  - 注：S4-5.1 相对 pre-S4 `b7154ca4` 曾增加 `+8,104 AnalysisSteps`（A4.1 发布前对账证明），故整个 S4（5.1–5.6）开发集 `AnalysisSteps` 累计 `+9,360`（`+0.188%`）。

### 2. 实际资源面（10 轮交替 `--release` 独立进程基准，未设 `RUST_MIN_STACK`，`/usr/bin/time -l`）

基准对象：`s38_bcprov_family_probe`（59 类 / 610 方法全恢复，1 轮预热不计，10 轮按 `round % 2` 交替运行 `b7154ca4` 与含 `region.rs` 栈帧修复的 S4 候选，S0 阈值公式 `base_max + max(0.20*base_med, 3*base_MAD, floor)`）：

| 实际指标 | pre-S4 `b7154ca4`（中位 / MAD / 最大） | S0 阈值 | S4 候选（中位 / MAD / 最大） | 中位变化 | 判定 |
| --- | --- | --- | --- | --- | --- |
| 实际墙钟时间（ms） | `1042.21 / 2.32 / 1050.96` | `1259.41` | **`1041.09 / 1.91 / 1046.40`** | **`-0.11%`** | **PASS**（`max <= thresh`） |
| 进程峰值 RSS（MiB，`/usr/bin/time -l`） | `53.91 / 0.55 / 54.92` | `65.70` | **`54.12 / 0.09 / 54.23`** | `+0.41%`（最大 `-0.69 MiB`） | **PASS**（`max <= thresh`） |

可见逻辑 `AnalysisSteps` 因新增 A4.1/A4.2 证明与干净试探回滚上升 `+0.188%`，而 `CanonicalEdgeIndex` 消除重复全表扫描使实际墙钟时间反降 `-0.11%`、峰值 RSS 上限反降 `0.69 MiB`——两平面严格分列且均满足 S0。

## 适用 E1 / E6 门与未满足/留置边界

- **E1（计费与统计一致性）**：**满足**（`s40` 刷新与逐类/逐提交归因完整、双跑剥离 elapsed 后逐字节一致、保留集零变动）。
- **E6（来源/BCI 映射保真）**：S4 区域恢复消费面**满足**（5.5 对 13 类 / 66 方法 BCI 映射零回归，5.4/5.5 新钉全绿）；类级整文件来源交付属 S5（6.7/6.9）独立债务，本阶段不冒称关闭。
- **诚实记录的既有/未迁移边界**：
  - `M8R2LabeledExitDev`、`R1CatchLoopHoldout`、`R2NestedExitHoldout` 仍诚实 quote，不静默误呈现。
  - 顺序浅菱形宽度 `AnalysisSteps` 随宽度呈二次方增长（256→1024 为 15.76×、256→2048 为 62.86×），在严格 2 MiB 栈上可完整恢复且无栈溢出；进一步线性化计费不属本轮范围。

## 最终全工作区回归收据

- `cargo fmt --check`：clean。
- `cargo test --offline -p jarde --test s46_default_stack_stop`：**4 passed / 0 failed**（17.92 s）。
- `cargo test --offline -p jarde --test s38_bcprov_family_probe -- --ignored`：**1 passed / 0 failed**（6.44 s）。
- `cargo test --offline -p jarde --test s39_bcprov_matrix_holdout -- --ignored`：**1 passed / 0 failed**（12.17 s）。
- `cargo test --offline -p jarde --test s40_bcprov_resource_gate -- --ignored`：**1 passed / 0 failed**（6.47 s）。
- `cargo test --offline -p jarde --test s41_bcprov_net_benefit -- --ignored`：**2 passed / 0 failed**（0.39 s）。
- `cargo test --workspace --offline`：**452 targets，4,330 passed / 0 failed / 139 ignored**。
- `cargo test --offline -p jarde-java --lib region::summary_corpus_tests -- --ignored --nocapture`：**2 passed / 0 failed**（含 debug 默认 2 MiB 栈 `bcprov` 2,569 类 / 14,492 方法 / 3 skipped / 0 failures，23.27 s）。
- `openspec validate restructure-demand-driven-recovery --strict`：**valid**。
