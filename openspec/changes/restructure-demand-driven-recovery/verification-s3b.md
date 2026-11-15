# S3b 验证记录（4.3–4.4 / A3.2 收口对照）

## 记录身份

- 记录日期：**2026-11-15**。
- 机制基线：4.3/4.4 所验收的糖化机制全部已在已提交链上的正确所有者 `crates/jarde-java/src/build.rs`（本轮实测核对：`PostfixUpdates` :13841、`prove_snapshots` :15418 调用点、`prove_postfix_field` :18602、`prove_local_postfix_element` :17478、`index_postfix_effects` :16477、`postfix_handlers_match` :16546（含 :16543–16545 的同 handler 序列证明约束）、`increment_expression` :38230、`Operation::Increment` 语句渲染 :29003 一带；语句单元片的 volatile/final 排除与空 handler 门在 :16198/:16236 一带）。**root crate 无糖化机制残留**（`src/` 门面仅请求编排与结果适配；s42 门已按参数求值格消费该边界）。
- 实测在 `e85d9286`（"Record the 4.8 closure and the S3b next steps"）之上的隔离 worktree 完成；本轮改动为 `tests/s43_s3b_sugar_gate.rs`（新增，两测试）与本文件。**本轮零生产代码改动**；未合并，tasks.md 的 4.3/4.4 勾选状态不动，留主 agent r16 后裁决。
- 下列判定只覆盖本轮实测能支持的结论；未运行项与不可得项在「未满足/不可得项」如实分列。

## 「迁移」语义澄清（本轮声明的盘点结论）

tasks.md 4.3（「迁移前后缀/赋值值糖化与消费者失败回退」）与 4.4（「在已验收顺序基线上糖化字段/数组左值与普通调用参数组合」）中的**迁移**一词，按已提交事实解读：两任务所指向的前后缀/赋值值糖化机制、消费者失败回退（拒绝糖化时整链保留）、以及字段/数组左值与普通调用参数求值顺序组合的顺序糖化，均已实现于 jarde-java 并由既有 13+ 套件与 s42 顺序门回归覆盖（4.8 收口记录在案：「S3b（4.3/4.4 糖化）未实现，无糖化完整顺序表示即当前基线形态」——该句指 s42 探针记录的**负向格**「糖化未混入 s42 顺序基线」，不是糖化机制缺席）。本轮验收收口的交付物因此是：A3.2 各格钉证 + verification 文档 + 如实声明，**不含机制变更**。

## 实测环境

- OS：macOS 27.0.1，arm64。
- Rust：`rustc 1.99.1`、`cargo 1.99.1`。
- OpenSpec：`1.11.0`（`openspec validate restructure-demand-driven-recovery --strict`：valid）。
- JDK oracle：OpenJDK `23.0.1`（`javac`/`java` 在 PATH；s43 monitor 探针与 p3_postfix_lvalue_values 深度界探针依赖）。
- 固定真实包：bcprov-jdk15on-152.jar（外部只读文件，SHA-256 `5329ddef…`，2,903,072 bytes，路径同 s38–s42，`JARDE_S38_*`…`JARDE_S42_*` 覆盖；本轮 s43 探针不依赖 jar，使用冻结 fixture 与字节级补丁）。

## A3.2 逐格对照（4.3 — 前后缀/赋值值糖化与消费者失败回退）

| 对照项 | 判定 | 证据（格 → 测试） |
| --- | --- | --- |
| 多个使用点保留旧/新值 | **满足** | ① 同语句旧值/新值各消费一次：`tests/p3_local_postfix_array_elements.rs` 正格（`return new int[]{1, arg0++, arg0 * 2};` 单一 `++`、全指令映射）。② 旧值与新值跨语句各自保留：`tests/recover_postfix_old_value_snapshot.rs::the_phase_a_positions_write_the_postfix_expression_on_both_legs`（双编译腿；CM.incDec 两后缀更新各留旧值、返回求和链消费新值；AD/GA `this.elems[this.size++] = arg1;` 旧值为索引、新值为写入；PT/SR/IX 的值位置——索引/右值/返回——旧值单次消费）。③ post 旧值与 pre 和的区分：`tests/p3_field_increment.rs::a_post_increment_returns_the_old_value_and_a_pre_increment_the_sum`。④ 赋值旧值双消费：`tests/p3_source_local_compound_snapshots.rs::original_typed_sequence_remains_exact`（`saved0`/`saved1` 同读旧值、新值链回写）。**边界如实**：「旧值多个消费点」的正格按单消费证明**设计上不存在**——多消费 → 拒糖化、更新整链保留（下一行的拒绝格即该边界的证据面） |
| 消费失败不丢更新 | **满足** | 复合左值边界：`tests/p3_compound_lvalue_updates.rs::lvalue_prefix_gaps_refuse_compound_claims_and_keep_the_complete_chain`（六 gap 形拒绝 `+=`、BCI 全保留）与 `::mismatched_and_shared_lvalue_copies_are_refused_with_their_source_anchors`（`field-multi-consumer` 等五格：拒绝糖化、诚实语句链保留）。后缀边界：`tests/p3_postfix_lvalue_values.rs::verifier_valid_unproved_postfix_boundaries_are_refused_with_physical_sources`（八边界拒绝 `++`、`@bytecode` 引用保留）。字段乘法：`tests/p3_compound_lvalue_updates.rs::multiply_does_not_merge_two_reads_or_cross_field_width_or_consumer_boundaries`（双读/异字段/多消费者/宽字段拒绝 `*=`、更新保留为显式语句）。嵌套数组：`tests/p3_nested_int_array_compound_updates.rs::returned_int_array_updates_keep_extra_consumer_and_non_int_return_boundaries`（extra-consumer 引用保留；long-return 显式类型化序列、原数组写入保留为 `arg0[arg1] = saved0;`）。条件右值：`tests/recover_conditional_rhs_field_compound.rs::the_negatives_keep_their_refusals_on_both_legs`（拒绝体不外泄字段赋值）。源本地：`tests/p3_source_local_compound_snapshots.rs::unsupported_siblings_initializers_and_writes_do_not_publish_dead_snapshots` |
| 未提交内容不外泄 | **满足** | 方法级资源界：`tests/p3_source_local_compound_snapshots.rs::public_source_local_snapshot_source_commit_has_exact_resource_boundaries`（AnalysisSteps/IrItems/OutputBytes 三维度 N-1 → 无文本、无 source map；ledger 迟取消 → 无产物）；`::public_source_local_snapshot_all_evidence_stop_keeps_the_committed_text`（可选证据停止不回收已提交文本——提交与可选证据的分界格）。非法复制：`tests/p3_nested_int_array_compound_updates.rs::returned_int_array_updates_invalid_copy_category_stops_before_java_publication`（dup2_x2 → 止于 frames、零发布、零 map）。低预算：`tests/p3_local_postfix_array_elements.rs::low_budget_and_pre_cancellation_do_not_commit_a_partial_postfix`（预算下无 `arg0++` 部分 shape）。深度界：`tests/p3_postfix_lvalue_values.rs::a_receiver_beyond_the_value_depth_bound_is_not_partially_postfixed`（超深度 postfix 节点不发布、拒绝保 map；javac 依赖，ignored） |
| 全局停止不再发射基线 | **满足** | 方法级停止：`tests/p3_compound_lvalue_updates.rs::compound_recovery_keeps_output_evidence_and_cancellation_stops` 与 `::multiply_public_recovery_keeps_output_budget_and_cancellation_atomic`（输出预算切于映射段 → 空文本/空 map + `Budget{OutputBytes}`、无退款；取消 → 空）；`tests/p3_postfix_lvalue_values.rs::postfix_return_keeps_evidence_and_stops_without_partial_output`（同一 sugar 形）。类级停止：`tests/em23_field_unit_updates.rs::a_returned_old_value_stays_an_expression_and_budget_or_cancellation_stops_atomically`（预算停止的类文本无部分更新）；`tests/p3_nested_int_array_compound_updates.rs::nested_int_array_class_source_stops_do_not_claim_complete_members` 与 `::returned_int_array_updates_public_budget_and_cancellation_do_not_publish_partial_claims`（停止类不声称完成、停止成员不发布部分 `+=`/`return … +=`、预取消无产物）。真实包全局停止：s42 门 ⑥（`tests/s42_s3a_order_gate.rs`：零体预算下 Pack 全类声明保留、全部体成员整成员拒绝或停止无文本、类文本无语句泄漏；预取消 → `Incomplete`/`Cancelled`；Pack 为含糖成员的真实包类，即糖化路径的全局停止格） |

## A3.2 逐格对照（4.4 — 字段/数组左值与普通调用参数组合）

| 对照项 | 判定 | 证据（格 → 测试） |
| --- | --- | --- |
| 地址不重复求值 | **满足** | `tests/p3_compound_lvalue_updates.rs::same_block_field_and_int_array_updates_are_single_evaluation_source_mapped_statements`：四成员 `receiver()`/`index()` 各恰一次（文本计数）且全 BCI 映射。s42 门：`Pack.intToBigEndian` 地址更新居两 store 之间（各一次）；`Pack.bigEndianToLong` 两个调用参数各求值一次（`arg1 + 4` 文本恰一次）；`Arrays.append` 的 length 值一次声明、三次按名消费不重算。嵌套数组：`tests/p3_nested_int_array_compound_updates.rs::nested_int_array_updates_are_structured_and_preserve_lvalue_boundaries`（traced 成员 `row(`/`index(`/`rhs(` 各一次）。后缀值位置：`tests/p3_local_postfix_array_elements.rs` 正格（单一 `++`、无独立更新语句） |
| 短路操作不提前执行 | **满足** | `tests/recover_postfix_condition_positions.rs::the_condition_positions_write_the_postfix_expression_on_both_legs`（双编译腿：后缀写在短路链末端自己的测试位 `while (local2 < arg0.length && arg0[local2++] != arg1)`；do-while 扫描与 if 短路同钉）与 `::the_negatives_keep_their_refusals_on_both_legs`（链中部 `midChain` 与第二变量 `twoVariables` 拒绝、`jre_region_chain_position_bound` 如实陈述——不会把链中操作提前到糖化表达式里）与 `::the_control_chain_stays_byte_identical_on_both_legs`（既有链保持逐字节）。条件右值物化：`tests/recover_conditional_rhs_field_compound.rs::the_conditional_rhs_anchors_write_their_presentations_on_both_legs`（`this.ok = this.ok & (x > 0)` 只读臂物化）与 `::the_negatives_keep_their_refusals_on_both_legs`（`armCall` 拒绝——带调用的臂不提前执行）。短路臂次序与副作用的端到端重放：`tests/p3_mixed_short_circuit_field.rs`、`_array`、`_local`、`_instance_field`、`_return`、`p3_boolean_short_circuit_return.rs`（完整类 javac/java 重放） |
| 不移入另一 handler | **满足** | `tests/p3_postfix_handler_boundary.rs::exception_handler_boundary_inside_postfix_chain_is_refused_with_real_bcis`：handler 起点居于候选链内 → 候选拒绝、不折叠进 handler 体（`return a()[i()]++` 不出现）、`ExplanationOnly` + 两个 fallback 如实、BCI 全保留。条件物化旁证：`recover_conditional_rhs_field_compound` 的 `inTry` 拒绝（异常表覆盖的物化不发布）。机制事实：`postfix_handlers_match` 要求被吸收窗口与词法位置同 handler 目标序列（build.rs :16543–16546）。本轮新增 monitor 形态钉：见下格 |
| 普通规则不放宽 volatile/monitor/未初始化对象 | **部分（三子格分列）** | **volatile = 满足/一项诚实边界**：语句单元片拒绝（既有）：`tests/em23_field_unit_updates.rs::owner_descriptor_volatile_receiver_and_effect_boundaries_do_not_use_this_slice`（volatile 字段拒 `volatileField++` 语句单元糖）。复合值糖准入且忠实（新钉）：`tests/s43_s3b_sugar_gate.rs::volatile_value_fields_present_the_compound_and_postfix_sugar_unmoved`——ACC_VOLATILE 位级补丁后 `receiver().value += rhs(2);` 呈现与未补丁逐字相同（差分格），左值接收者单求值、字节码一次读一次写 = 文本一次读一次写，不构成放宽；同一格钉引擎字段事实确实携带旗标（声明文本 `volatile`）。**后缀旧值快照链 = 未满足子格（诚实记录）**：同一探针显示 volatile `n` 的 `post` 呈现 `int saved0 = this.n; return this.n++;`，与未补丁一致；该文本朴素编译对字段做**两次**读（快照初始化 + `++` 自身读）而字节码只读一次——两个文本位同锚于同一 `getfield`（`p3_field_increment::the_update_is_the_text_the_instructions_that_perform_it_are_anchored_at` 钉锚），单线程重放不可分辨，volatile 并发写可见；机制层仅语句单元片有 volatile/final 门（build.rs :16236），后缀值链无门。修补属机制变更，超出本轮纯探针边界，按 AGENTS.md「受控重编译执行与原行为比较」口径如实记为未满足。**monitor = 满足（新钉）**：`tests/s43_s3b_sugar_gate.rs::monitor_regions_keep_sugar_windows_honest_and_replay_identically`——区域外 `this.plain++;` 语句单元糖照常；区域内语句单元窗被空 handler 准入门拒绝；复合窗 `this.plain += 1;`/`+= 2;` 保持于拼出的 `synchronized (LOCK) { … }` **之内**（窗内无 monitor 机制、不跨区域边界、不移 handler），重放输出与原类一致（`outside=1 inside=1 insideRead=1 compound=2`）。既有旁证：`p3_postfix_handler_boundary`、`p3_guard`/`p3_sync_return`/`p3_scope` 的区域规则格。**未初始化/异构接收者 = 满足（既有钉）**：`tests/em23_field_unit_updates.rs::owner_descriptor_volatile_receiver_and_effect_boundaries_do_not_use_this_slice`（foreign 实例/参数/调用接收者拒绝后缀糖）、`tests/p3_compound_lvalue_updates.rs::multiply_does_not_merge_two_reads_or_cross_field_width_or_consumer_boundaries`（双读/异字段边界）；真正的 uninitializedThis 形状 javac 不可产出、无既有 fixture，本轮不补格（见未满足项 2） |

## 已知错误修正清单

**空。** 本轮无机制变更，无错误修正。

## 有效成功退化清单

**空。** 聚焦回归（下节）与 s38–s42 探针复跑全部绿，无既有格回退。

## 重复判据移除清单

**空。** 本轮无判据变更。

## E1/E6 门

- **E1（计费/成本模型）**：本轮无机制变更，无新增计费路径；s40 资源门 pin 复跑未漂移（下节）。E1 既有债务（维度单位完整审计）保持独立项，与本轮无关。
- **E6（无关文档/历史账本）**：本文件引用的测试与行号均为本轮实测可复核对象；对 s42 收口记录的引用按 tasks.md 既有口径（「S3b 未实现」一句指 s42 顺序门负向格，见上文澄清），未沿用错误映射。

## 本轮改动清单

1. `tests/s43_s3b_sugar_gate.rs`（新增）：volatile 差分探针（复合值糖 + 后缀旧值链，冻结 fixture 字节级 ACC_VOLATILE 补丁，声明文本证旗标可见性）与 monitor 区域探针（javac 编译小类，钉区域内外糖化形态与诚实链，`-Xverify:all` 重放对照原类输出）。
2. `openspec/changes/restructure-demand-driven-recovery/verification-s3b.md`（本文件）。

无生产代码改动；不改 tasks.md 勾选。

## 聚焦回归数字（原样）

本轮 worktree、改动后最终文件状态实测（cargo 串行执行，同机）：

- `cargo test -p jarde --lib`：**295 passed / 0 failed / 0 ignored**。
- `cargo test -p jarde-java --lib`：**626 passed / 0 failed / 0 ignored**。
- `cargo test -p jarde --test s38_bcprov_family_probe -- --ignored`：**1 passed / 0 failed**（6.3s）。
- `cargo test -p jarde --test s39_bcprov_matrix_holdout -- --ignored`：**1 passed / 0 failed**（11.8s）。
- `cargo test -p jarde --test s40_bcprov_resource_gate -- --ignored`：**1 passed / 0 failed**（6.3s）。
- `cargo test -p jarde --test s41_bcprov_net_benefit -- --ignored`：**2 passed / 0 failed**（0.4s）。
- `cargo test -p jarde --test s42_s3a_order_gate -- --ignored`：**1 passed / 0 failed**（1.5s）。
- `cargo test -p jarde --test s43_s3b_sugar_gate`：**1 passed / 0 failed / 1 ignored**（volatile 探针，0.1s）。
- `cargo test -p jarde --test s43_s3b_sugar_gate -- --ignored`：**1 passed / 0 failed**（monitor 探针 + javac/java 重放，1.3s）。
- `cargo fmt --all -- --check`：通过。
- `cargo clippy -p jarde --tests`：`tests/s43_s3b_sugar_gate.rs` 无告警；存量告警为 jarde-java 既有基线（未触碰）。
- `openspec validate restructure-demand-driven-recovery --strict`：**valid**。
- 未跑全 workspace（按任务边界）；里程碑门（单线程全量回归）不属本轮。

## 已知输入假设

- s43 探针引用的 fixture 全部为已提交冻结文件（`p3-compound-lvalue-updates`、`p3-field-increment`）；volatile 探针对冻结类做**单旗标字节补丁**（`ACC_VOLATILE` 0x0040，字段 access_flags 低字节），代码长度、异常表、stack map 不动，类验证器不受 flags 影响；断言以恢复呈现的字段声明文本（`volatile int n`）证明引擎侧旗标可见性。
- monitor 探针与 p3 深度界探针依赖 PATH 上的 javac/java（JDK 23.0.1）；本环境实测绿。monitor 探针的补丁源以 `-g:none --release 8` 编译，重放走「去注释整类编译 + `-Xverify:all` 执行」公共路径。
- `results/` 目录未被 git 跟踪：本文件不引用其内容，验收依据全部为仓库内测试与本轮实测。

## 未满足/不可得项（如实）

1. **volatile × 后缀旧值快照链的编译忠实性**：见 A3.2 4.4 表第四行——文本朴素编译两次读、字节码一次读、单线程重放不可分辨、机制无 volatile 门。属 4.4 「普通规则不放宽 volatile」下的**未满足子格**；修补（后缀值链补 volatile 门或改单读呈现）是机制变更，交回需求责任方裁决，本轮不硬凑。
2. **uninitializedThis 形状无探针格**：javac 不可产出「super() 前写字段糖」形状，无既有 fixture；糖层无对应格可钉。未初始化值的验证器边界由帧层既有格（`p2_frame`）承载；该子格在糖层记为口径边界而非未满足格。
3. **ignored 重放类测试未在本轮重跑**：`p3_postfix_lvalue_values`/`recover_postfix_old_value_snapshot`/`recover_postfix_condition_positions`/`recover_conditional_rhs_field_compound`/`p3_nested_int_array_compound_updates`/`p3_local_postfix_array_elements` 的完整类重放测试（需 javac/JDK）默认套件绿，其 `-- --ignored` 重放本轮未逐个执行（本轮聚焦 s43 新增探针与其重放）；其文本格与拒绝格全部在本轮默认套件内复跑绿。
4. **机制层 volatile 门的位置核对依赖静态读**：build.rs 仅两处 ACC_VOLATILE 判定（:14143 内部静态 root 字段糖、:16236 语句单元片），后缀值链/复合接收者复制窗无门——该结论来自本轮源码检索 + 行为差分探针双向印证；未逐字节重读全文件。

## 勾选决定

tasks.md 的 4.3 与 4.4 **保持未勾**。本文件提供逐格判定与证据；4.3 四格满足、4.4 三格满足一格部分（volatile 后缀旧值链为未满足子格），是否存在由主 agent 在 r16 里程碑门后裁决。
