# Jarde 工作交接单（Handoff）

## 1. 2026-11-26 接手总览：当前基线、在途改动与安全红线

### 1.1 必读入口（按顺序阅读即可完整掌握上下文）
1. **最高工程约束**：`AGENTS.md`（第一性原理、单一所有者、禁止定长 BCI/fixture 指纹、结构化类模型、验证后清理编译残留、OpenSpec 净契约归档纪律）。
2. **主线变更与架构契约**：`openspec/changes/restructure-demand-driven-recovery/`
   - `proposal.md`：主线阶段总览（当前 **45/65 已完成**，剩余 **20** 项）；
   - `design.md`（重点读 **`D14. 逐级分层抽象、按职责目录拆分与结构化单遍发射契约`**）：六包单向边界、`HeaderDemandScope<'a>`、`RecoveryFactPort`、`ClassUnit`/`SlotDisposition` 与目标目录树；
   - `tasks.md`：所有已完成 `[x]` 与未完成 `[ ]` 任务的精确落点、禁止简化红线与可证伪验收门；
   - `specs/{demand-resolver,java8-recovery,query-api,recovery-validation}/spec.md`：纯行为契约。

### 1.2 当前 Git 工作区未提交状态（严禁误回退！）
当前分支 `main` 位于 `HEAD = 0a0be584`（`target/` 已清理不存在）。工作区存在两组**尚未 commit** 的改动，接手时可先将第 ② 组文档改动独立提交，再继续第 ① 组代码收口：

1. **在途 `S5-6.2` 源码改动（共 6 个 `.rs` 文件，`+2,060 / -180` 行 —— 严禁 `git checkout` 丢弃！）**：
   - `crates/jarde-java/src/generic_source_proof.rs`：已新增 `GenericDeclarationNode`、`GenericDeclarationEdgeKind`、`GenericDeclarationEdge`、`generic_declaration_components` 及 `generic_declaration_component_tests`（5 项单测：覆盖独立静态方法隔离、直接调用边、重载兄弟边、字段读写耦合、共享调用方合并连通分量）；
   - `crates/jarde-java/src/class_source_plan.rs`：已扩展 `composes_over`、`closed_generic_plan` 及闭合使用集/重放单测（`generic_channels_commit_only_on_a_required_closed_use_set`、`declared_bodies_replay_only_over_generic_declaration_only_results`）；
   - `crates/jarde-java/src/generic_types.rs`：已补齐同类私有方法与父类私有/bridge 拒绝绑定及 `declared_call_binding_private_tests`；
   - `crates/jarde-java/src/report.rs`：已新增 `class_source_declared_header_field_consumers` 及 `declared_header_field_consumers_tests`（3 项单测）；
   - `src/class_source.rs` 与 `src/facade.rs`：已接入 `commit_generic_component` 及 3 项收据/注入冲突回滚单测（`generic_call_receipt_*`、`injected_conflict_refuses_one_generic_component_and_keeps_the_disjoint_one`）。
2. **本轮完成的架构路线修订与全仓 OpenSpec 文档清理（纯 `.md` / `.yaml`，零 `.rs` 改动）**：
   - 更新 `AGENTS.md`、`openspec/config.yaml`、`openspec/README.md`、`openspec/roadmap.md`、`JVM_Rust_Engine_Final_Architecture.md`、`.agents/skills/openspec-{archive-change,sync-specs}/SKILL.md`；
   - 修订并彻底去噪 `openspec/changes/restructure-demand-driven-recovery/{proposal.md, design.md, tasks.md, specs/*}`（清零 957 处已删 `results/` 断链与 ~2,800 行重复日志墙）；
   - 归整其余 41 个遗留未完变更与长正文/非标标题规格（全仓 `18` 份主规格 + `374` 个变更现为 `0` 格式违规）。

### 1.3 本地环境与工具链注意事项
- **磁盘保护硬约束**：任何 `cargo check` / `cargo test` 完成后，收尾必须执行 `cargo clean --offline`，严禁遗留数十 GB 的 `target/`。建议构建时加 `CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0`（与 `.github/workflows/ci.yml` 一致）。
- **JDK 对照环境**：完整类重编与受控 JVM 对照使用 **OpenJDK 23（`--release 8`）与 Corretto 1.8.0_432**；注意若 `PATH` 命中 `brew openjdk@17`（17.0.21），其 `javac --release 8` 存在上游 flow NPE，切勿误判为产品回归。
- **测试并发注意事项**：`s1_shared_prepared_callee_decode`、`task_operations` 等使用进程级 `test-support` 原子观测计数器的测试，验证精确计数 pin 时须加 `-- --test-threads=1`（或 `RUST_TEST_THREADS=1`），避免并行互染。
- **OpenSpec 校验**：本机未全局安装 `openspec` CLI（CI 安装 `@fission-ai/openspec@1.11.0` 运行 `openspec validate --all --strict --no-interactive`）。编辑任何 `spec.md` 必须保证：仅用合法 H2/H3 标题、单条 `Requirement` 正文 `<= 500` 字符、每个 `Scenario` 含 `- **WHEN**` 与 `- **THEN**` 且带 `SHALL`/`MUST`、**零测试计数/耗时/收据混入 `spec.md`**。

---

## 2. 接手后的逐步执行路线图（Phase `A.0` → `F.1`）

严格遵循 `openspec/changes/restructure-demand-driven-recovery/design.md`（`D14`）与 `tasks.md` 的闭合切片顺序推进，每完成并验证一个任务再勾选对应 `- [ ]`：

### Phase A — 收口在途 `S5-6.2`、立跨包事实底座与清零 `guard` 样本指纹

1. **切片 `A.0`（第一优先级，立即可做）：验证并收口工作区在途 `S5-6.2`（对应 `tasks.md` `6.2`）**
   - **目标**：在当前 6 个未提交 `.rs` 文件基础上，跑通单元与集成测试，补齐端到端完整类重编运行验证（如 `tests/s52_generic_declaration_closure.rs`）：验证同类泛型头/字段/方法与调用/赋值按连通分量原子提交、单点不兼容或紧预算整分量零半提交、独立泛型成员互不误伤、三档 `evidence`（`essential`/`SourceMap`/`all`）正文逐字节一致。
   - **必跑门禁**：
     - `cargo fmt --all -- --check`
     - `cargo test -p jarde-java --lib --offline && cargo test -p jarde --lib --offline`
     - 新增 `s52` 端到端重编运行测试 + `s38`、`s39`、`s40`、`s41`、`s46`、`s51` 回归（核对 `s40` 逻辑计费归因）
     - 通过后勾选 `tasks.md` 的 `6.2`（注：`6.2` 下方列出的 `A.1`/`A.2`/`C.0` 是进入 `6.3` 前的前置底座，可独立分提交落地），最后 `cargo clean --offline`。

2. **切片 `A.1`：落地 `jarde-jvm::HeaderDemandScope<'a>` + `jarde-java::RecoveryFactPort` + 三入口同环境供给统一**
   - **目标**：消除 `src/facade.rs` 克隆 `ResolutionEnvironment`、`resolve_symbol` 丢弃 `Arc<ClassFacts>` 后再调 `read_definition` 二次物化解码、以及 `RecoveryHeaderReads.cache` / `InterfaceSuperReads.nodes` 两套平行缓存；在 `jarde-java` 分离未认证预览 `CallerPreviewRequest` 与认证入口 `recover_method_verified` / `recover_class`，使 `Engine::recover_method`、`Engine::recover_all`、`Engine::class_source` 在同一 `ResolutionEnvironment` 下共享父类字段写、引用重载、接口 `super` 与已声明泛型证明供给。
   - **关键防坑细节**：
     - `MethodIr::class_read()` 在 `jarde-jvm` 内为 `pub(crate)`，因此 `HeaderDemandScope<'a>` 必须同时暴露 `with_known_header` 与 **`with_method_ir(self, ir: &'a MethodIr) -> Self`**，让持有 `&MethodIr` 的调用点零成本注入当前类头；
     - 每次 `demand_from_caller` / `demand_from_loader` 必须返回 `HeaderDemandReport { outcome, execution, diagnostics }`（保留 `resolver::terminal(&error, usage)` 等价的 `ExecutionReport` 与 `RESOLUTION_NOT_IMPLEMENTED` 环境诊断），确保 `facade` 的 `merge_execution` 与 `stop_priority` 行为零漂移；
     - 热命中前必须调 `budget.poll()`（守 `A1.4` 11 项门），`Missing`/`Stop` 绝不跨步负缓存。

3. **切片 `A.2`：清零 `guard` 全部 7 处定长 `BCIS`/`OPCODES` 样本指纹表**
   - **精确待清理位置（共 7 处）**：
     1. `crates/jarde-java/src/guard/loop_transfer.rs:7–225`（35 项 `BCIS`/`OPCODES`、硬编码常量 `3`/`100`）及配套的 `crates/jarde-java/src/build/loop_transfer.rs:64–140`（硬编码 BCI 分支）；
     2. `crates/jarde-java/src/guard.rs:2876` `prove_call_return_loop_finally`（`[u32; 60]`、`ssa.values().len() == 66`、固定异常行）；
     3. `crates/jarde-java/src/guard.rs:3569` `prove_local_increment_loop_finally`（`[u32; 36]`）；
     4. `crates/jarde-java/src/guard.rs:4091` `prove_conditional_return_finally`（`OPCODES: [u8; 27]`）；
     5. `crates/jarde-java/src/guard.rs:9943` `prove_nested_cleanup_finally`（`BCIS: &[u32]`）；
     6. `crates/jarde-java/src/guard.rs:13655` `prove_void_loop_finally`（`[u32; 89]`）；
     7. `crates/jarde-java/src/guard.rs:13939` `prove_loop_finally`（`[u32; 33]`）。
   - **处置铁律**：凡可用异常表保护范围 + `NormalFlowView` 自然循环/出口 + cleanup 块序列结构同构 + SSA 值/副作用等价在有界步数内证明的，替换为结构证明并通过**三轴组合变形（改名 + 改常量/槽位 + 前置语句偏移平移）+ 公开 `Engine` 重编执行对照**；暂不可证的直接删除样本指纹函数，诚实退回保守 `Fallback`（在收据中单列“移除未泛化样本放行”），并在 `tests/p2_contracts.rs` 增加静态源码扫描守卫锁死零定长偏移表。

### Phase B — 闭合 `S2b` 泛型继承传播与最具体重载消费（Tasks `3.4` → `3.5`）

4. **切片 `B.1`（Task `3.4`）**：在 `crates/jarde-java/src/types/generic.rs` 基于 `RecoveryFactPort::demand_header` 沿 `(defining_loader, superclass/superinterfaces)` 传播已声明泛型实参。**核心不变量**：平台集合与自定义泛型容器共用同一机制；严格执行 **JLS §4.8 中间 raw supertype 擦除屏障**（一旦继承链某跳为原始类型，其超类型签名必须擦除，严禁越过 raw 跳继续代换实参！）。
5. **切片 `B.2`（Task `3.5`）**：调用实参适配、最小必要 cast 与 JLS §15.12.2 最具体重载选择消费最终声明；验收不仅看 `javac` 编译通过，**必须核对重编后 `.class` 常量池 `Methodref`/`InterfaceMethodref` 描述符与原始 `.class` 100% 一致**，并复跑 `s38`–`s41` 核销 `verification-s38.md` 中记录的遗留未满足项。

### Phase C — 结构化 `ClassUnit` 单遍发射器与 `S5` 类级通道收口（Tasks `6.3`–`6.9` + 闭合 `E7`）

6. **切片 `C.0`（结构化类单元底座）**：
   - 建立 `crates/jarde-java/src/class_unit/{mod,model,plan,report}.rs` 与 `emit/{writer,source_map}.rs`；
   - 将公开 `ClassSourceReport` 的全部 `#[serde(skip)]` 可变暂存字段剥离至 `ClassRecoveryWorkspace`（独立可并存候选分槽持有；单物理槽最终落位用互斥 `enum SlotDisposition`）；
   - 将 `declaration.rs` 字段/方法类型注解改为结构化 `AnnotatedType` 节点，删除 `place_field_annotations` 的 `replace_first`——**严禁破坏 JLS §9.7.4 单段无包名类型（如 `Lt;` → `t`）拒绝发射歧义 `TYPE_USE` 注解的不变量**（见 `tests/class_source.rs:5589–5607`）；
   - 由 `emit::writer` 单遍深度优先写出整类 UTF-8 源码并同步扣减 `OutputBytes`、生成区间，废除 `Placement::Splices`、`Placement::Assembly` 与 `paired_spans_for_assembly`，同时解决根包 8 项既有 `E7.1` 单测簇。
7. **切片 `C.1`–`C.5`（依次闭合 `6.3` → `6.9` 及 `E7`）**：
   - `6.3`（`class_unit/channels/synthetic_hide.rs`）：`access$NNN` / `bridge` / helper 接入 `scan_member_uses` 与开放世界可观察域判定，保留物理查询引用；
   - `6.4`（`class_unit/channels/nested_family.rs`）：多创建点匿名/成员/双括号/嵌套枚举/注解共同核对捕获与构造顺序，第 2 创建点失败整组回滚，**迁空并删除 `src/member_inner.rs`**；
   - `6.5`（`class_unit/channels/{enum_unit,initializers}.rs`）：枚举族（**迁空并删除 `src/enum_constants.rs`**）与 `<clinit>`/`<init>` 字段初值提取，按 JLS §12.4.2 / §12.5 严禁跨越可观察效果或后声明字段前向读取；
   - `6.6` & `6.7`：验证单候选原子事务、独立成员 `Partial` 前缀、全局停止零新 Body，以及单遍 `Emitter` 直接产出的整类 `ClassSourceMap`（覆盖重复片段、多层缩进、4 字节非 BMP 字符，开关 `SourceMap` 不改正文）；
   - `6.8` & `6.9`：扩展 `fuzz/` 到类级投影阶段；执行 S5 两族矩阵、holdout、`bcprov` 完整类/10 轮 `--release` 资源门并落盘 `verification-s5.md`；将 `jarde-java` 现存 5 个 `#[doc(hidden)] pub mod` 与约 195 个隐藏 `pub` 收窄为 `pub(crate)`，在 `tests/p2_contracts.rs` 增加根包零源码拼接/零内部证明直连静态守卫。

### Phase D — 方法恢复内部四阶段目录解耦（闭合 `E5`）

8. **切片 `D.1`**：按 `design.md` `D14.6` 将 `build.rs`（39.1K 生产行）拆分为 `types/locals.rs` + `method_build/{mod, cond_expr, lower, sugar/{postfix,compound,array_init}, sites/{init,concat,lambda,switch_map,bridges}}.rs`，将 `guard.rs` 拆分为 `region/guard/{mod, monitor, twr, finally}.rs`。**硬门禁**：保留递归入口 `#[inline(never)]`（必过 `s46_default_stack_stop` 2 MiB 默认栈门），且既有验收矩阵文本、JSON 与逻辑计费**逐字节零漂移**。

### Phase E — 独立修复 `bulk` 关闭协议（`E2`）与完成 `S6`（Tasks `7.1`–`7.7`）

9. **切片 `E.0`（独立闭合 `E2`，`7.6` 强制前置）**：拆分 `src/bulk/{mod, coordinator, worker, observation}.rs`，以 `ClassDeliveryPhase` 状态机重写 `drain_ended_classes` 与 `finish_panicked_task`（区分已发 `Prepared` 后中途停止 vs 准备前 `Refused`/取消/`panic`；`BulkSink` 拒绝后零强发；确保已交付类立即释放 AST/IR 以通过 S0 预留的 17 行 bulk/WAR RSS 资源门）。
10. **切片 `E.1`–`E.3`（Tasks `7.1`–`7.7`）**：落地 `src/query_pipeline.rs` 分阶段组合请求（纯结构查询零 resolver/IR/AST、声明查询零 Region/AST）、完整环境与语义版本绑定的 `QueryCursor`、薄 CLI 对齐（闭合 `E3`）、四故障注入门与 `FactsCache` 四态（禁用/冷/热/驱逐）对照，落盘 `verification-s6.md`。

### Phase F — 跨阶段总对账与主规格净契约同步（Tasks `8.1`–`8.3`）

11. **切片 `F.1`（Tasks `8.1`–`8.3`）**：汇总 `A0.*–A6.*` 证据索引，重读 `openspec/specs/` 18 份主规格后仅合入净行为契约（**严禁将测试计数、耗时/内存收据或检查点日志带入 `spec.md`**），跑通全仓 CI 门禁并执行 `cargo clean --offline`。

---

## 3. 近期已验收关键里程碑记录（备查）

### 2026-11-23 S5-6.1 收口：类级有限修改计划与交叠/共享隐藏成员冲突检测（6.1 已勾选）
- 新增 `crates/jarde-java/src/class_source_plan.rs` 实现请求局部账本 `ClassModificationPlan`、`CandidatePlan`、完整物理身份键与 16 种冲突检测（`SameSlotWrite`、`WriteHiddenTarget`、`HideWrittenTarget`、`SharedHide`、`ChildScopeConflict`、双向 `BrokenDependency`、`IncompleteUseClosure`、窄 `CompositionContract` 等），贯通一阶段 11 通道与装配后 12 通道，修正枚举常量自冲突与 `DoubleBrace` 方法局部派生坐标平移。
- 新增 `tests/s51_class_modification_plan.rs`（4/4 通过），`s38`–`s41` 全绿且 `s40` 逻辑计费零变化（开发集 `4,981,431 / 4,965,645`，保留集 `388,268 / 68,942`）；全仓 `453 targets / 4,366 passed / 0 failed / 139 ignored`。

### 2026-11-23 S4（5.1–5.6）阶段门收口（详见 `openspec/changes/restructure-demand-driven-recovery/verification-s4.md`）
- 生产 `recover()` 接入 `RegionSummary` 闭合账户门（`crates/jarde-java/src/region/summary.rs`），完成 `reconcile_named_try_dispatch` 有序多 `catch` 行与 `throw_sites` 对账、单遍借用边索引 `CanonicalEdgeIndex`、`Walker` 原子回滚 `restore_*` 收拢及五项固定形状判据替换。
- `crates/jarde-java/src/normal_flow.rs` 将递归 `tarjan_scc` 改为迭代 `kosaraju_scc`，`region.rs` 压缩 ARM64 debug 递归栈帧，新增 `tests/s46_default_stack_stop.rs`（显式 2 MiB 线程栈 4/4 通过）。
- 32 组合矩阵 `16/32 → 28/32`（+12 净收益，0 回归），新独立保留集 `4/8 → 8/8`（+4 净收益），`bcprov-jdk15on-152.jar` 2,569 类 / 14,492 方法对账 0 失败，10 轮 `--release` 墙钟与峰值 RSS 通过 S0 门。

### 2026-11-15 S2b-3.8 / S3a-4.8 / S3b-4.7 阶段收口（详见 `verification-s38.md`、`verification-s3b.md`）
- 固定真实包 `bcprov-jdk15on-152` 探针与门禁落于 `tests/s38_bcprov_family_probe.rs`、`tests/s39_bcprov_matrix_holdout.rs`、`tests/s40_bcprov_resource_gate.rs`、`tests/s41_bcprov_net_benefit.rs`、`tests/s42_s3a_order_gate.rs`、`tests/s43_s3b_sugar_gate.rs`。
- 闭合顺序语句基线、前后缀旧值快照、复合左值单次求值及 `volatile`/`final` 全部四认领点拒糖门。

### 2026-11-10～11-14 语料门禁恢复、严格 Clippy 闭环与类名白名单移除
- 移除 `generic_source_proof.rs` 六处按 `java/util/List` 类名放行的旧准入及 `multi_return_list_type`、`prove_multi_return_loop_finally` 45-BCI 定长表，改为结构谓词（`05ab2c82`、`1f89cf49`、`68e33e09`）。
- 全仓严格 Clippy 门禁清零（`docs/clippy-debt.md`），`tests/p5_corpus_fingerprint.rs` 受控追踪 3,680 项，`jarde-reader` 人口核验 `1,898 classes / 8,352 bodies / 1,661 handlers / 6,725 branch targets / 18 jsr`；清理 `openspec/**/results/**` 历史大体积非 Markdown 运行产物（注意：`p3_shared_join_finally.rs`、`p3_void_loop_finally.rs` 等集成测试仍通过相对路径引用部分 `openspec/changes/*/verification/` 下的 `.class` 夹具，归档搬迁前须先核对引用）。

### 2026-10-26 S0 与 S1（2.1–2.14）有限退出完成并转入 S2a
- 完成 S0 测量端口与基线、S1 `SourceTarget`（7/8）与 `RuntimeProfile` 分离、完整有序 `EnvironmentIdentity`（A1.4 11 项门）、解析/恢复双语义版本绑定、公开预览输入与 Engine 可信绑定隔离、raw MUTF-8 严格命名边界、typed stop 首因保持及 30/30 适用 S0 资源门，随后完成 S2a（3.1–3.3、3.6–3.7、3.9）变量生命周期合法化。
