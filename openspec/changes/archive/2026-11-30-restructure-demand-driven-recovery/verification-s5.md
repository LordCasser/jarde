# S5 验证记录（6.1–6.9 / A5.1–A5.4 与 E7 收口）

## 记录身份

- 记录日期：**2026-11-30**。
- 语义版本：`RECOVERY_SEMANTICS = 83`（`crates/jarde-java/src/artifact.rs`）。
- 实测环境：macOS arm64，离线 workspace 构建（`CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 --offline --test-threads=1`）；JDK 双轨：`Corretto 8`（`1.8.0_432`）与 `OpenJDK 23.0.1`（`--release 8`）；外部只读真实包 `bcprov-jdk15on-152.jar`（SHA-256 `5329ddefb3c92927eef5d5e28f955a961cd9b776d0d69c0c93138c728fc17060`，目标代码从未执行）。
- 前置分项验证索引：[A.0 泛型声明分量](verification-s52.md)、[A.1 三入口事实供给](verification-a1.md)、[A.2 生产指纹清理](verification-a2.md)、[C.0 与 6.3–6.5 通道](verification-c0.md)。

## A5.1–A5.4 逐项验收对照

| 验收 ID | 判定 | 权威证据 |
| --- | --- | --- |
| **A5.1**（泛型声明连通分量原子提交、单候选事务、独立前缀保留） | **满足** | `tests/s51_class_modification_plan.rs` **4/4**；`tests/s52_generic_declaration_closure.rs` **3/3**；`tests/s56_transaction_and_stop_atomicity.rs` **4/4**；`crates/jarde-java/src/class_unit/plan.rs` 单测 **45/45**；`facade::class_source_plan_tests` **9/9**。`ClassModificationPlan::commit_with_budget` 先校验冲突并扣减 `OutputBytes` 再修改账本，任一失败零半提交；独立已提交前缀在后续局部拒绝/冲突时保留并如实标 `Partial { Unsupported { code: "independent_commit_kept" } }`。 |
| **A5.2**（synthetic 隐藏闭包、多创建点嵌套类族、枚举与初始化顺序屏障、双编译器重编一致） | **满足** | `tests/s53_synthetic_hide_closure.rs` **6/6**（开放世界/缺失第三方依赖/残余调用/紧预算取消阻断隐藏，`Engine::query` 保留原物理成员）；`tests/s54_nested_family_closure.rs` **4/4**（`Corretto 8` 与 `JDK 23 --release 8` 双编译器、多创建点回滚与改名变形）；`tests/s55_enum_and_initializer_barriers.rs` **4/4**（JDK 8 内联 `$VALUES` 与 JDK 23 `$values()`、JLS §12.4.2 / §12.5 外部调用/异常/前向读取与构造委托屏障）；`tests/s59_s5_combination_matrix.rs` **4/4**（两问题族组合完整类隔离重编运行对照与净恢复收益）。 |
| **A5.3**（全局停止立即截断零新 Body/IR 解码、有界类级投影 fuzz 探针） | **满足** | `tests/s56_transaction_and_stop_atomicity.rs` **4/4**（`BudgetExceeded`/`Cancelled`/`ElapsedMillis` 后零新 Body 解码且不重建整类）；`tests/s58_class_projection_fuzz_probe.rs` **1/1**（512 轮有界探测：`opened_inputs=128`、`performed_reports=309`、**`entered_projection_inputs=103`**、**`entered_projection_mutated=95`**、`stop_probed=255`，零 panic、零半提交、零越界 UTF-8 区间、零越预算、零假 `Complete`、零变异目标执行）；`fuzz` 工作区 `cargo test --locked --offline` **24/24** 与 `--bin class_source_projection` 检查通过（`tests/p5_corpus_fingerprint.rs` **5/5** 无漂移）。 |
| **A5.4**（单遍结构化 `Emitter` 写游标直出 `ClassSourceMap`、多物理来源、非 BMP 4 字节 UTF-8、开关 `SourceMap` 零字节漂移） | **满足** | `crates/jarde-java/src/emit/{mod,writer,source_map}.rs` 单测 **69/69**；`tests/s57_emitter_source_map.rs` **4/4**（`ClassEmitter` 同步推进游标与单遍 `OutputBytes` 扣费、`ClassSourceMetadataOrigin` 不伪造 BCI、多物理主体 `DerivedOrigin` 不折叠、4 字节增补字符/重复片段/嵌套折叠精确坐标、`MappingBudgetTruncated` 保留原正文逐字节一致）；`tests/class_source_map_contracts.rs` **7/7**；`ProjectedBodySpanIndex` 将大方法来源映射索引从 $O(S \cdot L)$ 降至 $O(L + S \log L)$，使 `s46_default_stack_stop` 严格 2 MiB 栈 2048 菱形保持 18.54 s 通过。 |

## 两问题族组合矩阵与三入口一致性（`tests/s59_s5_combination_matrix.rs`、`tests/s53_recovery_fact_entry_parity.rs`）

1. **两问题族组合与完整类重编运行对照（`s59_s5_combination_matrix` 4/4）**：
   - `combo_generic_declaration_and_synthetic_hide_closes_recompiles_and_matches_oracle`：泛型接口实现 + 协变 bridge 隐藏 + lambda helper 隐藏，隔离重编与原类运行 `stdout` 逐字一致，`ClassSourceMap` BLAKE3 与区间精确匹配。
   - `combo_nested_family_and_initializer_barriers_preserve_init_and_exception_order`：静态初始化器副作用/异常顺序 + `this(...)` 委托构造器抛错顺序 + 成员内部类嵌套族，正常与异常两条执行路径与原类逐字一致。
   - `combo_enum_family_and_generic_helper_recompile_and_match_oracle`：带字段与构造器的枚举常量族 + 泛型静态辅助方法，完整类隔离重编运行一致。
   - `full_class_net_benefit_family_env_beats_single_class_without_unsafe_hiding`：`SingleClass` 诚实拒绝未证泛型接口与协变 bridge 隐藏，`PlainJar` 族环境完成 `Transform<java.lang.String>` 声明投影与 bridge 隐藏并隔离重编运行一致。
2. **三入口一致决定（`recover_method` / `recover_all` / `class_source`）**：
   - `tests/s53_recovery_fact_entry_parity.rs` **4/4**（父类字段写、引用重载、接口 `super`、已声明泛型正文）+ `s59` 对全部组合类逐方法核对三入口结果与恢复正文一致。

## 固定真实包（`bcprov-jdk15on-152.jar`）质量、保留集与 10 轮 `--release` 资源对照

1. **质量与编译运行矩阵**：
   - `tests/s38_bcprov_family_probe.rs`（59 类 / 610 方法族级环境）：**1 passed / 0 failed**。
   - `tests/s39_bcprov_matrix_holdout.rs`（两开发族 + 尾 8 独立保留集隔离重编与执行对照）：**1 passed / 0 failed**（19.38 s）。
   - `tests/s41_bcprov_net_benefit.rs`（参数化接口净收益与缺依赖拒绝边界）：**2 passed / 0 failed**（0.38 s）。
2. **逻辑计费面（`tests/s40_bcprov_resource_gate.rs`，双跑剥离 elapsed 后全部逻辑字段逐字节一致）**：

| 分区 | `AnalysisSteps`（S2b / S5） | `IrItems`（S2b → S5） | `IrItems` 增量归因 | `OutputBytes` | `ClassHeaders` / `MethodBodies` |
| --- | ---: | ---: | --- | ---: | ---: |
| 开发集（51 类） | `5,900,888`（**0 变化**） | `5,178,332` → **`5,185,767`** | `+7,435`（`6.7` 可选 `ClassSourceMap` 元数据与方法体映射按每条 1 `IrItems` 计费） | `485,570` | `498` / `640` |
| 保留集（8 类） | `385,539`（**0 变化**） | `65,458` → **`66,220`** | `+762`（同上，尾 8 保留类可选 `ClassSourceMap` 计费） | `25,204` | `63` / `33` |

3. **实际资源面（10 轮 `--release` 独立进程基准，`s38_bcprov_family_probe` 59 类 / 610 方法，1 轮预热 + 10 轮 `/usr/bin/time -l`）**：

| 指标 | 中位数（median） | MAD | 最小值 | 最大值 | 说明 |
| --- | ---: | ---: | ---: | ---: | --- |
| 实际墙钟时间（ms） | **`1206.99`** | `20.46` | `1175.31` | `1416.42` | 相对 pre-S4（`1042.21 ms`）含 A.1 新增 77 个已恢复方法体与 6.7 整类 `ClassSourceMap` 构造 |
| 进程峰值 RSS（MiB） | **`57.73`** | `0.27` | `56.66` | `59.28` | 低于 S0 阈值 `65.70 MiB`（`max <= 65.70`） |

## E7 可见面收口与静态分层守卫（`tests/p2_contracts.rs`）

1. **已收窄并锁死的可见面**：
   - 关闭 3 个原 `#[doc(hidden)] pub mod` 为 `pub(crate) mod`：`generic_types`（由 `class_unit/channels/generic_decl.rs` 封装，`crates/jarde-java/tests/s2b_*.rs` 4 套内部测试迁为 `crates/jarde-java/src/generic_types_tests/` 保持全量运行）、`member_capture`（入口归并至 `class_unit/channels/nested_family.rs`，6 项内部辅助单测迁入 `member_capture.rs`）、`metadata_literal`（入口归并至 `class_unit/channels/metadata_unit.rs`）。
   - `jarde_java::port` 统一导出 `RecoveryHeaders`、`DependencyResult`、`ReferenceClassHeader`、`MemberUseScan`、`scan_member_uses`，`src/fact_port.rs` 零直连 `source_proof`/`generic_source_proof`。
   - 收窄 69 项无外部调用的 `#[doc(hidden)] pub` 为 `pub(crate)`（全 crate `#[doc(hidden)]` 从 `227` 降至 `158`），删除 1 项死代码 `emit_class_source_enum_switch` 并将 2 项测试包装收敛为 `#[cfg(test)] fn`，`generic_source_proof.rs` 3 项未外调函数收窄为 `pub(crate)`。
   - `tests/p2_contracts.rs` 新增 `e7_deleted_legacy_files_stay_absent` 与 `e7_no_legacy_string_splicing_and_closed_jarde_java_modules`（**34/34 通过**）：锁死 `src/member_inner.rs`、`src/enum_constants.rs`、`crates/jarde-java/src/class_source_plan.rs`、`crates/jarde-java/src/emit.rs` 删除态；锁死生产代码零 `Placement::Assembly`/`Placement::Splices`/`replace_first(`；锁死 `src/` 零导入 3 个已关闭模块、`src/fact_port.rs` 零直连内部证明模块，以及 `#[doc(hidden)] <= 158` 防回退棘轮。
2. **诚实记录的独立剩余债务（不冒称已关闭）**：
   - **E7.2 剩余类级门面跨包迁移边界**：`crates/jarde-java/src/lib.rs` 仍保留 `class_unit`、`generic_source_proof`、`source_proof` 3 个 `#[doc(hidden)] pub mod` 与 158 项 `#[doc(hidden)]`（主要为 `report.rs` 102 项、`source_proof.rs` 32 项、`generic_source_proof.rs` 11 项），因根包 `src/facade.rs` 与 `src/class_source.rs` 仍持有约 34K 行类级 23 通道编排与 28 组内嵌单测模块；待后续按独立闭合单元将类级编排整体迁入 `jarde-java::class_unit` 后可彻底归零，本轮不做无实质所有权迁移的假包装。
   - **E6 既有 `goto` 来源缺口**：方法级 `goto` 转移指令的独立来源映射缺口属独立债务（与 `preserve-region-fallback-instruction-origins` 同类），本阶段未修改，不冒称已修。

## 最终回归收据

- `cargo test -p jarde-java --lib --offline -- --test-threads=1`：**822 passed / 0 failed / 2 ignored**（含迁入的 `generic_types_tests`、`enumswitch_tests` 与 `member_capture` 内部单测）。
- `cargo test -p jarde --test p2_contracts --test nested_family_proofs --test s53_recovery_fact_entry_parity --test class_source --test class_source_map_contracts --test s46_default_stack_stop --test s51_class_modification_plan --test s52_generic_declaration_closure --test s53_synthetic_hide_closure --test s54_nested_family_closure --test s55_enum_and_initializer_barriers --test s56_transaction_and_stop_atomicity --test s57_emitter_source_map --test s58_class_projection_fuzz_probe --test s59_s5_combination_matrix --offline -- --test-threads=1`：**206 passed / 0 failed / 1 ignored**。
- `cargo test -p jarde --test s38_bcprov_family_probe --test s39_bcprov_matrix_holdout --test s40_bcprov_resource_gate --test s41_bcprov_net_benefit --offline -- --ignored --test-threads=1`：**5 passed / 0 failed**。
- `cd fuzz && cargo test --locked --offline -- --test-threads=1`：**24 passed / 0 failed**；`cargo check --bin class_source_projection --locked --offline` 通过；`tests/p5_corpus_fingerprint.rs`：**5 passed / 0 failed / 1 ignored**。
- `openspec validate restructure-demand-driven-recovery --strict --no-interactive`：**valid**。
