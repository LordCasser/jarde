# S3b 验证记录（4.3–4.4 / A3.2 收口对照；4.7 / A3.1–A3.4 阶段门对照）

## 记录身份

- 记录日期：**2026-11-15**。
- 机制基线：4.3/4.4 所验收的糖化机制全部已在已提交链上的正确所有者 `crates/jarde-java/src/build.rs`（本轮实测核对：`PostfixUpdates` :13841、`prove_snapshots` :15418 调用点、`prove_postfix_field` :18602、`prove_local_postfix_element` :17478、`index_postfix_effects` :16477、`postfix_handlers_match` :16546（含 :16543–16545 的同 handler 序列证明约束）、`increment_expression` :38230、`Operation::Increment` 语句渲染 :29003 一带；语句单元片的 volatile/final 排除与空 handler 门在 :16198/:16236 一带）。**root crate 无糖化机制残留**（`src/` 门面仅请求编排与结果适配；s42 门已按参数求值格消费该边界）。
- 实测在 `e85d9286`（"Record the 4.8 closure and the S3b next steps"）之上的隔离 worktree 完成；本轮改动为 `tests/s43_s3b_sugar_gate.rs`（新增，两测试）与本文件。**本轮零生产代码改动**；未合并，tasks.md 的 4.3/4.4 勾选状态不动，留主 agent r16 后裁决。
- 下列判定只覆盖本轮实测能支持的结论；未运行项与不可得项在「未满足/不可得项」如实分列。
- **4.7 收口扩展（同日）**：本文件新增「4.7 阶段门对照」节，实测在 `e602f0d3`（4.4 收口态 `cffd011b` 之上）的隔离 worktree 完成；该节为纯文档收口（零测试/生产代码改动，未改本文件以上各节的记录），tasks.md 的 4.7 勾选状态不动，留主 agent r18 后裁决。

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

## 4.7 阶段门对照（A3.1–A3.4）

### 记录身份（4.7 节）

- 实测在 `e602f0d3` 之上的隔离 worktree 完成。4.7 依赖窗口（4.8 收口 `e85d9286` → `e602f0d3`）的全部改动为：`crates/jarde-java/src/build.rs`（唯一生产增量 = `0839e5f1` 的 volatile/final 后缀值链旗标门，guard 层：糖化 → 诚实链/整窗 quote，拒绝方向）、`tests/s43_s3b_sugar_gate.rs` 与文档。**无 S3a/S3b 机制新增**。
- 本节为纯文档收口，未新增探针测试文件：A3.1 的前后对照跨两个构建（不能落于单测试文件），可复验程序 = 双 worktree 构建 + `JARDE_S38_PROBE_OUTPUT=<file>` 两次收集 + 字节级 diff（下文原样记录）；代表类恢复形态钉已由 s42 在两提交各自通过承载。复用既有钉，不另增实体。
- tasks.md 的 4.7 勾选状态不动，留主 agent r18 后裁决。

### A3.1 判定：合法顺序基线可用覆盖 = **覆盖保持**（无伪造增加）

**口径**：A3.1 的「合法顺序基线可用覆盖增加」其交付主体是 4.1–4.8 已验收的顺序基线机制本身（含 r12 straight-increment `e3a18ca1`，已冻结于 s38 分母记录与 s42 ⑧ 网格）；4.7 是验收收口任务（「执行双问题族、holdout、真实包与停止对照，清理重复效果判据」），窗口内机制增量为零，唯一 guard 层变更（volatile/final 门）按构造是拒绝方向、不新增可用覆盖。因此 4.7 的 A3.1 如实判定为**覆盖保持**：以 s38 分母（59 类/610 方法 quality 分布）+ s42 代表类直查（双提交重跑对比 git 记录形态）证明近期批次前后零呈现漂移；不把已冻结的覆盖数据改述为本轮新增。

**证据一（分母整表，字节级一致）**：`tests/s38_bcprov_family_probe.rs` 在 `e85d9286`（before）与 `e602f0d3`（after）两 worktree 各自 `-- --ignored` + `JARDE_S38_PROBE_OUTPUT` 收集，两份 JSON **`diff` 逐字节一致**（`diff` 无输出）。聚合（两侧同值）：59 类 / 610 方法；planes `Structured 411 / Conservative 0 / Fallback 152` × `Java 411 / Mixed 148 / Bytecode 4`；outcomes `recovered 563 / no_body 46 / unspelled 1 / refused 0`；`@bytecode` 引用 148、refused body 30。volatile/final 门对 59 类分母的呈现**零漂移**（bcprov 1.52 该 59 类内不存在「本类唯一 int 字段 + volatile/final 旗标」的后缀值链形状可被门改变）。

**证据二（代表类直查，双提交一致）**：`tests/s42_s3a_order_gate.rs -- --ignored` 在 `e85d9286` 与 `e602f0d3` 各自 **1 passed / 0 failed**（1.14s / 1.16s）。六个开发格成员的整段语句序列（`Pack.bigEndianToInt` 读改写链、`Tnaf.approximateDivisionByN` 临时链、`Arrays.append` 单值三消费、`Pack.intToBigEndian` 地址间 iinc、`SimpleBigDecimal.<init>` 字段左值、`Pack.bigEndianToLong` 参数单次求值）与三个 holdout 成员（`Strings.toLowerCase`/`toByteArray`/`StringListImpl.toStringArray`）在两提交逐行钉同一文本；⑦ 的逐类 `analysis_steps` pin（37,102 / 322,029 / 83,003 / 86,853 / 134,691 / 237,431 / 265,684，a41c30c3 基线值）在门后 HEAD 复跑不变。

**证据三（⑧ 网格，HEAD 新采与 4.8 门记录同数）**：`JARDE_S42_GATE_OUTPUT` 本轮新采：154 员中 **107 Structured+Java、115 含语句、45 诚实降级**；开发格 6/6、holdout 格 3/3 完整顺序表示、负例格 2/2 拒糖化保链——与 4.8 收口记录（tasks.md 4.8 行）逐数一致。

**判定结论**：**(b) 覆盖保持**——近期批次前后无任何覆盖变化可列，也无任何回退；「增加」本体由 4.1–4.8 已验收批次交付并冻结，不冒称本轮新增。

### 双问题族 / holdout / 真实包 / 停止对照（4.7 口径汇总，引用 s42/s43 格）

| 对照 | 格与判定 | 本轮复跑 |
| --- | --- | --- |
| 双问题族正例 | s42 ①：族一 `Pack.bigEndianToInt`/`Tnaf.approximateDivisionByN`/`Arrays.append`，族二 `Pack.intToBigEndian`/`SimpleBigDecimal.<init>`/`Pack.bigEndianToLong`，语句序列整段逐行钉 | **6/6 完整顺序表示**（HEAD 新采网格 `development_cells_complete_ordered: 6`） |
| 双问题族负例（=「拒绝糖化不丢有效表示」格） | s42 ③：多消费字段更新诚实语句链、交叉效果恰位于地址与索引语句之间，两形状拒糖化、BCI 全保留 | `negative_cells_sugar_refused: 2`；糖化侧拒绝格套件全绿（下节复跑数） |
| holdout | s42 ④：s39 同规则尾 8 类中顺序成员 3 个（`Strings` ×2、`Strings$StringListImpl` ×1） | **3/3 完整顺序表示**（`holdout_cells_complete_ordered: 3`） |
| 真实包 | s42 ⑧ 网格（154/107/115/45，上节证据三）+ s38 分母（上节证据一）+ s43 monitor 探针（javac 真实编译目标，`-Xverify:all` 重放） | s42 1/1、s43 ignored 1/1 |
| 停止对照 | s42 ⑥ 三态：真实包预算停止（`Tnaf.tauAdicNaf` → `Partial{BudgetExceeded{ArchiveEntries}}`、文本空）；零体预算（Pack 声明保留、体成员零语句泄漏、类文本无 ` = `）；预取消（`Incomplete`/`Cancelled`、无文本）。方法级/类级停止格沿用上文 A3.2 表 | s42 ⑥ 三断言随 1/1 通过复跑绿 |
| 首异常/资源门 | s42 ⑤（`SimpleBigDecimal.<init>`/`Arrays.append` 三方钉）与 ⑦（上节证据二 pin 数） | 随 1/1 通过复跑绿 |

### A3.3：4.6 fuzz 证据引用

- **4.6 收据本体**：`results/s3a-ordered-baseline-v1/component-receipt-r4.json`（tasks.md 既有引用口径）——`results/` 未被 git 跟踪，本 worktree 不可读；按本文件既有口径**不引用其内容、不冒称重跑**。
- **仓库内 fuzz 面**：`fuzz/` 独立 workspace（钉 `nightly-2026-07-20` + cargo-fuzz 0.13.2）。目标 `method_analysis` 经 `jarde_fuzz::exercise_method_analysis` 驱动九个请求形状（阶段前缀全序 + 乱序/重复归一 + 饿预算 + clone 饿预算），其契约断言即 A3.3 词汇的机制实现（`fuzz/src/lib.rs::assert_analysis_contract`）：**实际进入阶段数单列**（scheduled 前缀 = 请求前缀、逐阶段状态、停止后阶段恒 `NotPerformed`）、**无 panic**（断言全绿）、**无假 Complete**（全阶段 `Completed` ⇔ `ExecutionReport::Complete`；任何停相 ⇒ 非 Complete 且具名诊断）、**越预算具名**（失败码 → 同码诊断）、**不执行变异目标**（fuzz 内零编译/执行）。corpus 回放测试同 driver 同断言（`fuzz/src/lib.rs` `mod corpus`）。
- **本轮聚焦子集实测**：`cd fuzz && cargo test --locked` → **21 passed / 0 failed / 0 ignored**（对当前 HEAD 代码，path 依赖 `jarde = { path = ".." }`；与 handoff 2026-11-11 CI 记录同数）。关键格：`the_method_analysis_driver_reaches_every_shape_for_every_seed`（种子回放非空转）、`damaged_seeds_are_reported_instead_of_claiming_completeness`（无假 Complete）、`the_analysis_check_rejects_a_phase_after_a_stop` / `the_analysis_check_rejects_a_schedule_that_stops_before_a_requested_phase` / `the_analysis_check_rejects_a_stop_without_a_diagnostic`（阶段数单列与停止契约）、`the_clone_starved_shape_stops_the_canonicalization_at_its_bound`（越预算）、`the_committed_method_analysis_seeds_keep_their_recorded_sizes`（种子内容钉）。
- **如实边界**：该面按 design 证据表既有行「fuzz 只到方法 IR」——Java/类级呈现的 fuzz 延伸是 design 既有调整落点（S0/S3/S5 行），**不是本轮新发现的缺口**；「实际进入 Java 阶段的有效输入数」的本体证据在上述 untracked 收据。S3b 轮次的 Java 阶段到达证据由恢复套件的完整类 javac/java 重放承载（s43 monitor 重放、下节 A3.4 套件），非 fuzz 形态，不互相冒充。

### A3.4：4.5 异常/数值边界套件引用（原样数字，本轮实测）

`cargo test -p jarde --test <suite>`（默认）与 `-- --ignored`（javac/java 受控 oracle 重放，JDK 23.0.1），全部通过：

| 域 | 套件 → 默认 / 重放 |
| --- | --- |
| 异常位置（throw/call 抛错点） | `p3_short_circuit_exception_chain` 1/—、`p3_short_circuit_exception_edge` 1/—、`p3_exception_scope` 1/—、`p3_throw` 7/1、`p3_mixed_short_circuit_argument` 3/—、`_array` 4/—、`_field` 2/—、`_instance_field` 4/—、`_local` 5/—、`_return` 4/—、`p3_boolean_short_circuit_return` 2/—（mixed 六套件的 javac/java 完整类重放为默认内嵌测试，含抛错实参居中格） |
| cast | `p3_reference_cast` 5/1（整类编译执行） |
| 窄化/溢出 | `p3_narrow_integer_returns` 2/1、`p3_narrow_return_boundaries` 3/—、`p3_narrow_integer_return_contract` 3/—、`p3_narrow_field_stores` 2/1、`p3_narrow_array_stores` 3/1、`p3_narrow_array_store_order` 0/1（全重放）、`p3_shift_negative_boundaries` 2/—、`p3_shift_expressions` 5/—、`p3_unary_negation` 7/1 |
| 装箱/浮点 | `p3_floating_constants` 3/1、`p3_numeric_comparison` 7/1、`recover_boxed_number_widening` 3/1、`p3_bitwise` 3/2、`p3_primitive_conversions` 3/1、`p3_integer_boolean_return_boundaries` 1/— |

合计默认 **86** + 重放 **12**，0 失败。类初始化/特殊状态保留边界由既有格承载（`p3_final_static`、`p2_frame` 等，4.5 已勾域，本轮未改其证据）。糖化侧六套件此前的 ignored 重放缺口（上文「未满足/不可得项」3，属 4.3/4.4 轮记录）本轮补齐：`p3_postfix_lvalue_values` 2、`recover_postfix_old_value_snapshot` 1、`recover_postfix_condition_positions` 1、`recover_conditional_rhs_field_compound` 1、`p3_nested_int_array_compound_updates` 3、`p3_local_postfix_array_elements` 2，共 **11 格重放全绿**。

### 重复效果判据判定（4.7「清理重复效果判据」）

**结论：糖化侧存在两处可记录的机制内重复判据；postfix 与 compound 之间无重复的效果判据。** 七批守卫证书去指纹化（`68e33e09`…`1f89cf49`）清理的是样本专属指纹；下述两项是机制内同一判据的多份拼写，**只记录清单，本轮不改**（清理属实现片，交后续实现任务）：

1. **字段旗标匹配规则两份**：`declared_field_is_updateable_int`（`crates/jarde-java/src/build.rs` :16248，语句单元片准入，accept-bool 含旗标折叠）与 `declared_field_flags`（:16276，后缀值链门，flags-out + owner==declaring-class）各自实现「本类唯一同名 `int` 字段 + static 位一致」的匹配核心；两 helper 契约有意不同（单元片需要声明证明才拼写更新，值链门只在读到旗标词时拒绝——:16270 起文档注释在案），合并候选 = 共享匹配核心返回旗标、单元片自行折叠 `== 0`。
2. **`volatile|final` 拒绝谓词字面量五处**：:14149（内部静态 root 字段糖）、:16265（语句单元片准入）、:15970 / :18723 / :30232（后缀值链三认领点）——同一「volatile/final 字段不糖化」决定跨三机制五处拼写；清理候选 = 共享 `flags` 判定谓词。

**非重复的依据（查证过，不列清单）**：postfix（`prove_postfix_field` :18662 / `prove_local_postfix_element` :17537）与 compound（`prove_field_snapshots` :15783 / `prove_local_snapshots` :15600）对同一 `dup`/`dup_x1`/iinc 窗口各自认领**不同产物**（值糖 vs 旧值快照/元素语句），所有权经 `snapshot_forbidden`/`already_owned`（:15446）单点仲裁，无同一语义判定两处拼写；handler 边界三份谓词语义不同（单元片全空 `unit_handlers_are_empty` :16298、后缀值链同序列 `postfix_handlers_match` :16605、数组初始化同序列 :17113/:17511），compound 窗口无自有 handler 门（由语句块归属 + 区域行走承载）——均为各片自有契约，非重复判据。

### 4.7 节聚焦回归数字（原样）

本轮 worktree、最终文件状态实测（cargo 串行执行，同机）：

- `cargo test -p jarde --lib`：**295 passed / 0 failed / 0 ignored**。
- `cargo test -p jarde-java --lib`：**626 passed / 0 failed / 0 ignored**。
- `cargo test -p jarde --test s38_bcprov_family_probe -- --ignored`：**1 passed / 0 failed**（6.30s；`JARDE_S38_PROBE_OUTPUT` 双提交收集字节级一致）。
- `cargo test -p jarde --test s39_bcprov_matrix_holdout -- --ignored`：**1 passed / 0 failed**（11.87s）。
- `cargo test -p jarde --test s40_bcprov_resource_gate -- --ignored`：**1 passed / 0 failed**（6.54s）。
- `cargo test -p jarde --test s41_bcprov_net_benefit -- --ignored`：**2 passed / 0 failed**（0.38s）。
- `cargo test -p jarde --test s42_s3a_order_gate -- --ignored`：**1 passed / 0 failed**（1.16s；双提交各 1/1）。
- `cargo test -p jarde --test s43_s3b_sugar_gate`：**2 passed / 0 failed / 1 ignored**（0.13s）；`-- --ignored`：**1 passed / 0 failed**（0.81s）。
- fuzz corpus（`cd fuzz && cargo test --locked`，钉 `nightly-2026-07-20`）：**21 passed / 0 failed / 0 ignored**。
- A3.4 套件默认 **86** + JDK 重放 **12** 全绿（逐套件数见上表）；糖化侧重放补齐 **11** 格全绿（逐套件数见上节）。
- `cargo fmt --all -- --check`：通过。
- `cargo clippy -p jarde --tests`：本轮零代码改动，告警全为存量基线（jarde-java lib 300、jarde lib 79、既有测试散点，未触碰）。
- `openspec validate restructure-demand-driven-recovery --strict`：**valid**。
- 未跑全 workspace（按任务边界）；里程碑门（r18 单线程全量回归）不属本轮。

### 4.7 节未满足/不可得项（如实）

1. **A3.3 的 Java 阶段 fuzz 收据不可重跑**：4.6 收据在 untracked 原型归档（上文）；仓库内 fuzz 面到方法 IR（design 既有行），Java/类级呈现 fuzz 延伸保持 design 既有的 S0/S3/S5 调整落点。本轮以仓库内 corpus 回放（21/0）+ 恢复套件端到端重放承载可得的证据面。
2. **A3.1 判定为「覆盖保持」，无可归因增加**：窗口内机制增量为零（唯一 guard 层变更按构造是拒绝方向）；三组证据（分母字节级 diff、代表类双提交直查、网格同数）支持「零漂移」。若里程碑门要求「增加」的机制性证据，须由后续机制任务交付，本收口不伪造。
3. **零体预算停止的体成员计数**（s42 ⑥ `zero-body Pack: 1 body members end without published statements`）来自零预算下成员行走提前停止的形状，其计数非 pin 对象（s42 只钉「全部体成员整成员拒绝或停止无文本」谓词），本轮按 s42 原样通过，未另行解读。
4. **机制层重复判据清单的行号**（上节 :14149/:15970/:16248/:16265/:16276/:18723/:30232）为本轮静态读 `build.rs` 所记；未逐字节重读全文件，行号漂移以符号名（`declared_field_is_updateable_int`/`declared_field_flags`/`ACC_VOLATILE_FIELD | ACC_FINAL_FIELD`）为准。

### 勾选决定（4.7）

tasks.md 的 4.7 **保持未勾**。本节提供 A3.1–A3.4 逐条判定（A3.1 覆盖保持、A3.2 引用汇总 + 重放补齐、A3.3 仓库内证据面 + untracked 边界、A3.4 原样数字）与重复判据清单（只记录）；是否存在由主 agent 在 r18 里程碑门后裁决。
