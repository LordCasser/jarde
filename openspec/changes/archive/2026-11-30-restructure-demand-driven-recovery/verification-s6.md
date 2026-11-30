# S6、D.1（E5）、E.0（E2）与全阶段（A0–A6）总验收索引

## 1. D.1（E5）：`guard.rs` 与 `build.rs` 纯结构拆分闭环

- **拆分落地**：
  - `crates/jarde-java/src/guard.rs`（已删）→ `crates/jarde-java/src/region/guard/{mod,monitor,twr,finally,loop_transfer}.rs`（通过 `crates/jarde-java/src/region.rs` 导出并在 `lib.rs` `pub use region::guard;` 保持调用面）。
  - `crates/jarde-java/src/build.rs`（已删）→ `crates/jarde-java/src/types/{mod,locals}.rs` + `crates/jarde-java/src/method_build/{mod,cond_expr,lower,loop_transfer,nested_parameter_snapshot,source_local_snapshot,sugar/{mod,postfix,compound,array_init},sites/{mod,init,concat,lambda,switch_map,bridges},tests/*}.rs`。
  - `tests/p2_contracts.rs`：`e7_deleted_legacy_files_stay_absent` 锁死 `guard.rs` 与 `build.rs` 永久删除；`recovery_guards_hold_no_fixed_sample_fingerprints` 扫描 `region/guard/*`、`method_build/loop_transfer.rs` 与 `method_build/lower.rs`。
- **验收收据（2 MiB 默认栈门 + 逻辑计费逐字节零漂移）**：
  - `cargo test -p jarde-java --lib --offline -- --test-threads=1`：**822 passed, 0 failed, 2 ignored**（零警告）。
  - `cargo test -p jarde --test p2_contracts --test s46_default_stack_stop --offline -- --test-threads=1`：`p2_contracts` **34/34**；`s46_default_stack_stop` **4/4**（18.86s，2 MiB 默认栈全绿）。
  - `cargo test -p jarde --test s38_bcprov_family_probe --test s40_bcprov_resource_gate --offline -- --ignored --test-threads=1`：`s38` **1/1**，`s40` **1/1**（`DEVELOPMENT_TOTAL_ANALYSIS_STEPS = 5_900_888`、`DEVELOPMENT_TOTAL_IR_ITEMS = 5_185_767`、`HOLDOUT_TOTAL_ANALYSIS_STEPS = 385_539`、`HOLDOUT_TOTAL_IR_ITEMS = 66_220`，零漂移）。

## 2. E.0（E2）：`src/bulk` 拆分与 `ClassDeliveryPhase` 帧协议

- **拆分与状态机落地**：
  - `src/bulk.rs`（已删，由 `p2_contracts` 锁死缺失）→ `src/bulk/{mod,coordinator,worker,observation}.rs`（保留 `src/bulk/tests.rs`）。
  - 在 `src/bulk/coordinator.rs` 引入单一所有者、不可分裂状态机 `enum ClassDeliveryPhase { NotPrepared, PreparedDelivered { expected_methods, delivered_methods }, RefusedAtPrepare }`，归 `Delivery` 独占并移除 `ClassEnding::Closed` 上冗余的 worker 侧 `methods` 字段：
    1. 非 `Refused` 正常 `ClassEnd` 必有 sink 已确认的 `Prepared` 且 `delivered_methods == methods <= expected_methods`；
    2. 已投递 `Prepared` 后中途停止/部分排空保留前置 `Prepared` 与精确已确认前缀计数 `Stopped { methods: delivered_methods, .. }`；
    3. 准备前失败/取消/panic 统一进入 `RefusedAtPrepare`（`Diagnostic` + `ClassCompletion::Refused`），绝不冒充已准备的 `Stopped`；
    4. `RecoverySink` 返回 `SinkControl::Stop` 或 `Err` 后立即置位 `delivery.closed = true`，零后续强发事件。
  - `tests/p5_benchmark.rs` 调度白名单同步收窄为 `src/bulk/worker.rs`（比原整文件 `src/bulk.rs` 更严格）。
- **验收收据**：
  - `cargo test -p jarde --features test-support --lib bulk:: --offline -- --test-threads=1`：**15/15 passed**（含新增 `class_delivery_phase_enforces_e2_frame_invariants`）。
  - `cargo test -p jarde --features test-support --test bulk_recovery_serial --test bulk_recovery_workers --test bulk_recovery_backpressure --test bulk_recovery_cancel --test bulk_recovery_delivery --test bulk_recovery_handover --test bulk_recovery_lifecycle --test bulk_recovery_retention --test bulk_class_fact_port --test p5_bulk_corpus --test s0_observation --test p2_contracts --offline -- --test-threads=1`：**全部通过**（`p5_bulk_corpus` 5/5 同步更新自 S4 后累积的 S5 `FactPortImpl` 逻辑计费基线，`SHARED_ARM` 全部读取/交付/输出字节维度零增加）。

## 3. S6（7.1–7.7）：显式三阶段组合查询管线、游标绑定、CLI 与缓存四态

- **实现位置**：
  - 库侧：`src/query_pipeline.rs`（`COMPOSITE_QUERY_SCHEMA = 1`、`CompositeQueryRequest`、`CompositeResolutionStage`、`CompositeRecoveryStage`、`CompositeQueryCursor`、`CompositeQueryReport` 与 `Engine::composite_query`，在 `src/lib.rs` 公开重导出；独立 `Engine::query` 边界零改动，六包单向 DAG 不变，零新增生产依赖，仅在 `jarde-reader::model::Digest` 增加 `Digest::of_bytes` 复用既有 `blake3`）。
  - CLI 薄适配：`crates/jarde-cli/src/main.rs`（JSON `Operation::CompositeQuery`）与 `crates/jarde-cli/src/task.rs`（`jarde-cli composite` 子命令），无独立语义分叉，未请求 Stage 3 时拒绝 `--source-target`。
- **验收收据**：
  - `cargo test -p jarde --test s60_composite_query_pipeline --offline -- --test-threads=1`：**6/6 passed**（1.78s）：
    - `s61_stage_separation_and_standalone_query_unchanged`（`7.1`）
    - `s62_stage2_resolution_dispatch_and_unknown_preservation`（`7.2`：与分立 `resolve_symbol` 逐项一致，保留 `UnresolvedDependency` 与 `open_world = true`）
    - `s63_demand_probe_reuse_and_hidden_synthetic_retention`（`7.3`：Stage 1 `headers=0, bodies=0, ir=0`；Stage 1+2 `bodies=0, ir=0`；Stage 3 仅解码命中方法，零解码无关 `Decoy`，`ClassSource` 隐藏 `lambda$apply$0` 后仍保留原始物理 `XrefItem`、`ClassSourceReport::methods` 与 `ClassSourceMap`）
    - `s64_cursor_binding_pagination_and_global_stop`（`7.4`：全维度篡改零读取拒绝 `query_cursor_mismatch`，可变 `max_items` 跨页拼接与无分页 100% 一致，紧预算全局停止后 Stage 1 保留 `CompleteWithinSchema`、顶层非 `Complete`、未处理项标 `Skipped` 且零后续 `Body` 解码）
    - `s66_four_fault_gates_token_budget_sink_panic`（`7.6`：`token`/`budget`/`sink`/`panic` 四类故障独立报告，E2 四不变量全部成立）
    - `s67_facts_cache_four_state_parity_and_backpressure`（`7.7`：`FactsCache` 禁用/冷/热/容量驱逐四态在 Method 与 ClassSource 模式下结果与映射 100% 一致；慢 sink 背压有序等价且遵守共享池上限）
  - `cargo test -p jarde-cli --test composite_cli --offline -- --test-threads=1`：**1/1 passed**（1.66s；库与 CLI JSON 报告逐字段一致，游标续页/篡改拒绝 exit 2、预算停止 exit 4 与未处理 `skipped_count` 一致）；其余既有 `jarde-cli` 套件 **97/97 passed**。
  - `cargo test -p jarde --test p1_query_api --test p2_contracts --test p5_benchmark --test p5_facts_cache --offline -- --test-threads=1`：`p1_query_api` **23/23**、`p2_contracts` **34/34**、`p5_benchmark` **20/20**、`p5_facts_cache` **15/15**。
  - **10 轮 `--release` 基准**（`target/release/deps/s60_composite_query_pipeline-*`，1 轮预热 + 10 轮 `/usr/bin/time -l`）：
    - Wall-clock：`med=1664.46 ms`，`MAD=24.62 ms`，`min=1610.32 ms`，`max=1721.48 ms`
    - Peak RSS：`med=96.51 MiB`，`MAD=0.09 MiB`，`min=95.81 MiB`，`max=96.88 MiB`（含子进程 `javac`）

## 4. 8.1 全阶段（A0.*–A6.*）验收与证据总索引

| 验收 ID | 所属阶段 | 核心机制与验证覆盖 | 证据文档与测试入口 |
| --- | --- | --- | --- |
| `A0.1`–`A0.3` | S0 | 冻结分母、机制矩阵、独立 holdout/oracle 与资源/停止基线 | `tests/s0_observation.rs`、`tests/s38_bcprov_family_probe.rs`、`tests/s40_bcprov_resource_gate.rs`、`verification-s38.md` |
| `A1.1`–`A1.7` | S1 / D14 A.1–A.2 | `SourceTarget` 分离、完整 `EnvironmentIdentity`、`HeaderDemandScope`、定长指纹清零、raw 消费者与 typed stop | `tests/s1_*.rs`、`tests/p2_contracts.rs`、`verification-a1.md`、`verification-a2.md` |
| `A2.1`–`A2.5` | S2a / S2b | SSA 变量生命周期与引用约束、泛型沿继承链代换与重载消费 | `tests/s2a_*.rs`、`tests/s2b_*.rs`、`tests/s34_custom_container_acceptance.rs`、`tests/s35_call_target_correspondence.rs`、`tests/s36_declared_types_cause.rs`、`verification-s2b.md` |
| `A3.1`–`A3.5` | S3a / S3b | 顺序语句基线、异常/数值边界、恢复层 fuzz 与原子表达式糖化 | `tests/s42_s3a_order_gate.rs`、`tests/s43_s3b_sugar_gate.rs`、`fuzz/`、`verification-s3b.md` |
| `A4.1`–`A4.3` | S4 | 循环/分支/闭合普通 catch/非局部出口 `RegionSummary` 对账与 2 MiB 默认栈门 | `tests/s46_default_stack_stop.rs`、`verification-s4.md` |
| `A5.1`–`A5.4` | S5 / D14 C.0–C.5 / E7 | `ClassUnit` 结构化单遍发射、`ClassSourceMap`、泛型声明连通分量、synthetic 隐藏闭包、多创建点类族、初始化顺序屏障、类级 fuzz 探针、`E7` 可见面收窄与 `bcprov` 10 轮 `--release` 门 | `tests/s51_*`–`tests/s59_*`、`fuzz/`、`verification-c0.md`、`verification-s52.md`、`verification-s5.md` |
| `A6.1`–`A6.3` | S6 / D.1（E5） / E.0（E2） | 三阶段组合查询管线、`CompositeQueryCursor` 全绑定、CLI 薄适配、`ClassDeliveryPhase` 帧协议、`FactsCache` 四态等价与慢 sink 背压 | `tests/s60_composite_query_pipeline.rs`、`crates/jarde-cli/tests/composite_cli.rs`、`tests/bulk_recovery_*.rs`、`tests/p5_bulk_corpus.rs`、本文档 |

### 诚实边界、延后范围与剩余独立债务

1. **已验证诚实拒绝 / 降级边界**：
   - 移除 7 处 `guard` 定长样本指纹后，缺少等价清理或边界证明的复杂异常/循环形状保留带物理 BCI 的诚实 `Fallback`（`verification-a2.md`）。
   - 开放世界多态派发（`open_world = true`）与缺失父类/接口依赖（`UnresolvedDependency`）在 Stage 2 显式保留为 `Unknown`，绝不伪造 `NoMatch` 或唯一运行目标；开放世界/不完整扫描下禁止隐藏 synthetic 成员。
   - JLS §9.7.4 无包名单段引用类型在 `@Target` 未解析时拒绝放置 `TYPE_USE` 注解；初始化提取严禁跨越外部调用、可抛错操作或后声明字段前向读取。
2. **明确延后范围**：
   - 现代 Java 17/21 源码恢复（records、sealed、pattern matching switch 等）归 `roadmap.md` JV-C，不属于本 Java 8 恢复主线验收范围。
   - D13 登记的局部语法长尾（SYN01–SYN03）待架构稳定后在拆分后的 `types/locals.rs` 与 `method_build/{cond_expr,lower,sugar,sites}` 上按独立微变更逐项推进。
3. **如实分列的独立技术债务**：
   - **E6（既有 `goto` 尾桥来源缺口）**：Loop3 BCI `88`、Loop5 BCI `103` 等既有方法级来源缺口仍如实分列，未冒称已修复；新建单遍 `ClassSourceMap` 不沿用旧偏移猜测错误。
   - **E7.2（根包门面剩余编排收口）**：`jarde-java` 已关闭 `generic_types`、`member_capture`、`metadata_literal` 三个隐藏模块并收窄 69 项隐藏 `pub`（`#[doc(hidden)] <= 158` 由 `p2_contracts` 棘轮锁死）；`src/facade.rs` 与 `src/class_source.rs` 剩余的跨包 `class_unit`/`source_proof`/`generic_source_proof` 通道编排与内嵌单测迁出记录为独立后续收口任务，不越权塞入本次变更。
