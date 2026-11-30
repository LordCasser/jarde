# 3.8 验证记录（A2.3–A2.4 收口对照）

## 记录身份

- 记录日期：**2026-11-15**。
- 机制基线：本记录引用的全部机制以已提交链为准（`bc30106b`…`c231f4ab`）；实测在 `c231f4ab`（"Record the Selector shape closure and the r13 milestone"）之上的隔离 worktree 中完成，本轮改动为 `tests/s39_bcprov_matrix_holdout.rs`（补族C）、`tests/s41_bcprov_net_benefit.rs`（新增）、`tests/s40_bcprov_resource_gate.rs`（pin 刷新，含归因）与本文件。改动未合并，勾选裁决留待里程碑门，**本轮不改 tasks.md 的 3.8 勾选状态**。
- 下列判定只覆盖本轮实测能支持的结论；未运行项与不可得项在「未满足/不可得项」如实分列。

## 实测环境

- OS：macOS 27.0.1，arm64。
- Rust：`rustc 1.99.1`、`cargo 1.99.1`。
- OpenSpec：`1.11.0`。
- JDK oracle：OpenJDK `23.0.1`（`javac`/`java` 均在 PATH）。
- 固定真实包：bcprov-jdk15on-152.jar（外部只读文件，SHA-256 `5329ddef…fc17060`，2,903,072 bytes，路径 `/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar`，可经 `JARDE_S38_BCPROV_JAR`/`JARDE_S39_BCPROV_JAR`/`JARDE_S40_BCPROV_JAR`/`JARDE_S41_BCPROV_JAR` 覆盖）。
- 分母：s38 冻结的 59 类 / 610 方法（六族表，`fd5a597b` 重建；本轮未改分母）。

## 两族等价性判定（A2.3「两族」覆盖核对）

3.8 的「两族」按 [design.md](design.md) 阶段表 S2 / A2.1–A2.3 行指「引用合流」与「已声明泛型传递」。对 s39 矩阵开发族与全 59 类 Structured 体普查（本轮实测，逐类恢复+文本检查）：

- **已声明泛型传递族**：s39 族A（`util/Store`、`util/Selector`、`util/Iterable`、`util/StringList`、`jcajce/PKIXCertStore`、`jcajce/PKIXCRLStore`）直接承载——声明泛型实参经类签名投影传递，solo+族集事务全部可编译。用户容器侧由 `tests/s34_custom_container_acceptance.rs`（Holder<T>/StringHolder extends Holder<String>，运行时 javac、公共 Engine 端到端）承载。**等价覆盖成立**。
- **族B（数值/数组实现族）≠ 引用合流族**：`Pack` 全原语位操作（phi 为原语合并），`LongArray`/`Arrays` 为诚实降级格。族B 是结构多样性轴（方法稠密体，属 4.8 的验收域），不承载引用合并。**原两族不等价覆盖引用合流**。
- **引用合流族在 bcprov 分母上的代表（本轮普查结论）**：59 类的 Structured Java 体中，三元引用合并只出现在三类——`asn1/ASN1Boolean`（`? TRUE : FALSE`、`? TRUE_VALUE : FALSE_VALUE`、`? "TRUE" : "FALSE"`）、`asn1/ASN1Integer`（`? Arrays.clone(arg1) : arg1` 复制或别名合并）、`math/ec/ECPoint`（两处 `? this : …createRawPoint`）。三类同时各带未恢复成员（refused/引用块），整类文本诚实降级——固定包上没有「整类可编译+行为一致」的引用合流正格。
- **已补族C（本轮 s39 改动）**：三类入选族C；merge 形状逐条 pin（Structured Java 呈现）、solo+族集编译格诚实降级、行为行 `blocked:compile-failed`。该族在固定包上的证据边界如实记录：**整类重编/行为一致的正证据由 S2a fixture 套件承载**（`tests/s2a_reference_constraints.rs::null_and_differing_reference_phis_recover_as_typed_declarations`：null 合并与异引用合并恢复为类型化三元声明，A2.5 已验收域），族C 不把降级格计为通过。
- **判定结论**：族A（声明泛型传递）+ 族C（引用合流）合并等价覆盖 S2 两族；族B 保留为结构多样性轴。fixture 侧引用合流代表（s2a 套件）与固定包代表（族C 形状格）分列，不互相冒充。

## 净收益清单（逐条：机制 → 改进 → 证据 → 测试钉）

1. **族级环境接口投影**（`eaa01847`）
   - 机制：恢复请求可携带整 jar 为一个应用域（parent-first 委托冻结平台 header boot 域），头证明跨类解析兄弟定义。
   - 改进：`PKIXCertStore`/`PKIXCRLStore`/`Iterable` 的参数化父接口头从拒（`class_generic_source_unproved`，single-class 下父定义不可达）变为签名逐字节投影。
   - 证据：同一类字节、仅环境不同的双恢复实测（前/后格均为执行所得，非转述）；s38 全 59 类 performed、关键对照格逐字节 pin。
   - 测试钉：`tests/s41_bcprov_net_benefit.rs::family_environment_projects_the_store_headers_the_single_class_policy_refuses`（`-- --ignored`）。
2. **Selector/CollectionStore 类签名从拒到投影**（`516ad360`）
   - 机制：`own_variable_interface_arguments` 删除 ACC_INTERFACE 排除，「父接口实参全为自有类型变量」的普通类与接口走同一投影通道（分支仍居 raw-superclass 门后，未扩维）。
   - 改进：`PKIXCertStoreSelector`/`PKIXCRLStoreSelector`/`CollectionStore` 类签名投影（raw 属性逐字节、无 refusal、头拼写参数化契约、envelope 声明 projected；前两类含 `match(Object)` 桥准入/拼写）。
   - 证据：前置状态为**已提交翻转记录**（`516ad360` 提交信息翻转描述 + s38 断言翻转三格 + handoff r13 里程碑记录）；本轮另做基线 worktree（`516ad360~1`）受控对照：资源计费漂移恰好独占这三类格（见下条），其余 56 类逐类逐字段一致——翻转影响面与提交描述吻合。
   - 测试钉：`tests/s41_bcprov_net_benefit.rs::selector_shape_classes_project_their_own_variable_interface_arguments`（HEAD 后态）；桥行为对照 `tests/own_variable_class_headers.rs`（5 测试，含 JDK Predicate 形态 morph 与三轮等价桥重编译执行）；s38 断言翻转三格。
3. **重载准入**（`d863ffb9`）
   - 机制：`declared_call_binding` 同 arity 擦除先行拒绝删除；准入改为实参已证源码类型严格转换 + 唯一严格更具体胜者 + 胜者 classfile descriptor 与 invoke descriptor 同一 + 物理身份一致（JLS 15.12.2.2 phase-1 / 15.12.2.5）。
   - 改进：`put(T)` 与 `put(java.util.List)` 共存族整族提交（字段/get 级联恢复）；隐藏更具体兄弟与互不可比对保持拒绝。
   - 证据：该形状为自定义容器 fixture（非 bcprov 类），本轮不改其证据路径；s35 断言翻转三处（拒绝探针→准入）为已提交记录。
   - 测试钉：**复用既有默认套件钉** `tests/s35_call_target_correspondence.rs::engine_admits_the_overloaded_generic_target_through_the_strict_winner`（本轮实测 9/9 通过，含受控重编译执行逐字节一致）。s41 不复制该 fixture（如非必要勿增实体）；此项在本文件的映射即其钉位声明。
4. **资源对照（净收益的可计费侧，`516ad360` 后 pin 刷新）**
   - 改进：s40 逻辑成本 pin 由 4,970,744 / 4,965,500 刷新为 **4,972,071 / 4,965,539**（开发分区）。
   - 证据：`516ad360~1` 基线 worktree 受控实测——漂移全部来自翻转三类自身：`PKIXCertStoreSelector` +11 AnalysisSteps、`PKIXCRLStoreSelector` +11、`CollectionStore` +1305 steps +39 IrItems；其余 56 类计费逐字节一致；保留集分区 387,690 / 68,942 不变。新投影路径的计费随实际工作进入同一计费维度（E1 相关观察，见下文）。
   - 测试钉：`tests/s40_bcprov_resource_gate.rs`（`-- --ignored`，双跑剥离 elapsed 后逐字节一致，本轮实测成立）。

## A2.3 逐条对照（S2 / A2.1–A2.3 退出标准）

| 对照项 | 判定 | 证据 |
| --- | --- | --- |
| 类型矩阵与 holdout 完整类重编/行为一致 | **满足（按 D9 口径）** | s39：族A 6 类 solo+族集全部 compilable；族B `Pack` compilable 且 14 项端序/往返断言与原类 output-match（code-source 双侧证明无静默回落）；保留集 6 类 compilable、5 类 output-match。所有不可编译格一律 `compile-failed-honest-degraded` / `blocked:compile-failed`，从未计为通过；降级边界（`LongArray`/`Arrays`/`Strings`/`Strings$StringListImpl`，及族C 三类的非恢复成员）逐格如实分列 |
| 两族覆盖（引用合流、已声明泛型传递） | **满足** | 见上文「两族等价性判定」：族A+族C 等价覆盖，fixture 侧 s2a 套件为引用合流正证据 |
| 平台与用户容器走共同机制 | **满足** | 平台容器：`Store`/`Selector`/`Iterable` 头证明同走声明 arena 与投影通道（s38/s39/s41 格）；用户容器：s34 Holder<T>/StringHolder 经同一 `bind_declared_type`/`declared_supertype` 路径端到端；无按类名放行旁路（`bc30106b` 已移除，见重复判据清单） |
| 缺依赖、冲突、重载负例有效 | **满足** | 缺依赖：s35 `missing_parent_header_degrades_to_the_marked_erasure_form`、`missing_platform_header_degrades_the_call_targets_honestly`、s38 `Arrays$Iterator`（父定义不在库→整头拒绝）；冲突：s34 三负例（wildcard/缺父/方法类型变量擦除+精确拒绝）；重载：s35 `hidden_more_specific_overload_refuses_the_declared_consumer`、`incomparable_hidden_overload_refuses_the_ambiguous_target` |
| 真实包净收益与退化清单通过 | **满足** | 净收益清单 1–4（上文）；退化清单为空（下文）；s40 资源门通过 |

## A2.4 逐条对照（源码变量合法化成立）

| 对照项 | 判定 | 证据 |
| --- | --- | --- |
| 声明支配全部使用、到达边 definite assignment、循环 phi 同时复制、catch/捕获范围与槽复用 | **满足（依 3.1–3.7 已验收 + 本轮复跑）** | 3.1–3.7 已勾（tasks.md，收据在 `results/s2a-variable-legalization-v1/`——主工作区路径，本 worktree 未含 results/ 目录，引用按 tasks.md 既有口径）；本轮默认套件复跑：`s2a_variable_lifetimes` 5/5（顺序槽复用四类、同型分支臂内局部与提升合并目标、handler 保护值）、`s2a_reference_constraints` 5/5（null/异引用 phi 类型化声明、refined locals、捕获终写）、`s2a_reference_relations` 2/2 |
| debug 变形不改变值流 | **满足（依已验收记录）** | s2a 套件四配置 jar（Corretto 8 / OpenJDK 23 × 带/不带 debug）同断言通过；3.1 收据「debug 只附命名线索」 |
| 不能填默认值过编译 | **满足（依已验收记录）** | 3.1–3.7 收据链；s39 矩阵中不可恢复成员以 `jarde_refused_body()`/引用块呈现，不伪造可编译形态（族C 三类与 `LongArray`/`Strings` 首诊断逐格 pin） |
| 保留集收益成立 | **满足** | s39 独立保留集（59 名字节字典序尾 8，确定性规则测试内 pin）：5 异常类 output-match（同包 Driver 触达包私有构造器）、`StringList` compilable、接口豁免、2 降级如实；保留集与开发集分列不混计；s40 保留集分区 387,690 / 68,942 pin 保持 |

## 已知错误修正清单（本轮机制圈已提交的修正，按类别）

**守卫证书去指纹化（被替代判据→替代结构事实见重复判据清单）**：

1. `68e33e09` 多返回循环 finally：45-BCI 顺序表/块起点集/handler 三元组/`close` 字面量/固定槽 → 结构谓词（变形矩阵改名/偏移/槽位四轴过+受控重编译执行对照）。
2. `2da8957c` 槽位/类型名常量四处清理（nullable lead/joined value/nullable_type 链）。
3. `c88a9984` nullable-resource：`getResourceAsStream`/`InputStream.close` 字面量与槽位钉 → 结构事实（槽位/改名变形过）。
4. `2267373a` joined-boolean：iconst_0/`exc (Ljava/lang/Object;)Z`/槽号钉 → phi 值集合比较。
5. `fea03751` 字段增量清理：`iconst_1` → 三副本共享同一 `Push(Int(n))`（`+= 2`/`+= 200` morph 过）。
6. `8e97be5e` constructor_predicate：`java.io.File` 返回类型门槛与 `File(String)` 构造器字面量 → 两次 null + 两个非 null 产生者证明同一具名引用。
7. `e961f9ad` 区域证书 File 家族字面量删除 + exit 解析缺口修复（`Temp(String)` 非 File 变形端到端恢复+四路重编译执行对照）。
8. `1f89cf49` `multi_return_list_type` BCI 指纹（slot 5 + {32,41,51,53,79}）整体删除 → 写产生者一般推导。

**类名准入**：

9. `bc30106b`（+`e753fcb9` 清尾）：六处按 `java/util/List` 类名放行的泛型投影准入移除，失败形状降级为擦除+既有 `ordinary_generic_source_unproved` marker，body 恢复不变。

**重载拒绝**：

10. `d863ffb9` 同 arity 擦除先行拒绝 → phase-1 严格胜者准入（净收益清单第 3 条；`put(T)`+`put(List)` 族由拒变提交）。

**类签名形状门**：

11. `516ad360` own-variable 接口实参通道对普通类开放（净收益清单第 2 条；`PKIXCertStoreSelector` 等三格由拒变投影）。

**拒绝原因不可分**：

12. `d5ca636f`+`a0df6236`+`e5cf799a`：facade 把 Missing/Ambiguous/Unknown 收成 `None` → `DeclaredTypesCause` envelope 单一发射点，声明驱动才陈述（r4 误发射事故 73 项已由修复链闭环，r5 里程碑门 4351/0）。

## 有效成功退化清单

**空。** 如实记录两点边界澄清：

- r4 的 73 项红灯是本轮修正自身的事故（cause 首版误发射），已由 `a0df6236`/`e5cf799a` 闭环并经 r5 里程碑门（4351 passed / 0 failed）确认，不构成现存退化。
- `LongArray`/`Arrays`/`Strings`/`Strings$StringListImpl` 与族C 三类的不可编译格是**既有能力边界**（成员级单属性门、父定义缺席、自身头部门），非本轮成功面回退：`516ad360~1` 受控对照显示 56 类行为与计费逐字段/逐字节一致，无任何此前可恢复格变差。
- s40 pin 刷新（+1,327 / +39）是恢复增益的计费移动，已归因到三类格，不列为退化。

## 重复判据移除清单（被替代判据 → 替代结构事实 → 提交号）

1. 语法侧继承替换家族（`declared_generic_supertype`/`declared_member_application`/`declared_generic_field_type`/`declared_generic_method_signature`，324 行纯删除）→ 声明 arena 主路径 `bind_declared_type`/`declared_supertype`/`declared_member_types`/`prove_declared_relations`/`spell_declared_type`（s2b_signature_paths_r1 四测试迁至恢复实际走的路径）→ `755dcb15`。
2. `java/util/List` 类名放行判据（六处：泛型参数声明、类型化 foreach、精确 `List<String>` 空返回、静态 `List<?>` 空体参数、包装移除等）→ 声明 arena 沿已验证继承路径传播，arena 覆盖不了的形状按擦除+marker 诚实拒绝 → `bc30106b`+`e753fcb9`。
3. `multi_return_list_type` BCI 指纹 → 既有写产生者一般推导 `constructor_predicate_local_type`（声明钉 writes 共同已证类型）→ `1f89cf49`。
4. 多返回 finally 守卫 45-BCI 顺序表/块起点集/handler 三元组/opcode 类/`close` 字面量/固定槽 → 三行 catch-all 同 handler、绑定行只盖 store、锚块劈 lead、三份 `CallTarget` 全等清理读同一 lead 定义、SSA 等值两侧保存返回、单块 do-while、裸重抛、全方法异常边普查 → `68e33e09`。
5. nullable-resource `getResourceAsStream`/`InputStream.close` 字面量 + Store/Load 槽位钉 → cleanup load 槽 + lead 区间 + 已证接收者/值流 → `c88a9984`（+`2da8957c` 常量清尾）。
6. joined-boolean iconst_0/`exc` 签名字面量/槽号钉 → phi 值集合比较（非物理条数/槽位）→ `2267373a`。
7. 字段增量 `iconst_1` 常量 → 三份副本共享同一 `Push(Int(n))` 同一性 → `fea03751`。
8. constructor_predicate `java.io.File`/`File(String)` 样本字面量 → 两次 null + 两个非 null 产生者证明同一具名引用 T + `return_type == T` + gateway 循环所有权 → `8e97be5e`。
9. 区域证书 File 家族字面量（File/File(String)/getName/equals/deleteOnExit/aload_1/aload_2）→ 类型取 new 自身字节声明、消费/谓词/清理改任意虚调用+已证接收者/值流（`<init>` 与 0x99 下落形态为规范要求的保留）→ `e961f9ad`。
10. 融合 conditional finally 的 expected 过滤按块 ID 集合 → 闭区间段落归属（body span ∪ lead ∪ cleanup ∪ saved_return）→ `23fb8e75`。
11. 重载同 arity 擦除拒绝判据 → phase-1 严格转换 + 唯一严格更具体 + 擦除同一性 + 物理身份一致 → `d863ffb9`。
12. own-variable 接口形状的 ACC_INTERFACE 排除判据 → raw-superclass 门后的形状无关投影通道（桥接入参改 `header_interface_arguments`）→ `516ad360`。

## E1/E6 门

- **E1（计费/成本模型，适用条件：阶段以 usage 为验收依据）**：本轮 s40 资源门即以 usage 为验收依据，E1 适用。本轮 E1 相关证据：计费维度（UsageLogical 镜像全维度、分列 elapsed）双跑一致；阶段新增路径（Selector 形状投影）的计费经基线 worktree 受控对照证明随实际工作进入既有维度且逐类可归因（三类 +11/+11/+1305/+39，其余逐字节一致）。**如实记录：本轮无独立的 E1 维度单位审计触发记录**——上述对照证明「新增路径正确计费」这一 E1 子句在适用切片上成立，E1 整体债务（维度单位/坐标所属字节流的完整审计）保持独立项，不冒称闭合。
- **E6（无关文档/历史账本）**：本轮无触发记录。本文件引用的提交号均为已提交链上的可复核对象；对既有收据（results/ 路径）按 tasks.md 既有口径引用，未沿用错误映射，未把旧债务冒称已修。

## 聚焦回归数字（原样）

本轮 worktree、改动后最终文件状态实测：

- `cargo test -p jarde --lib`：**295 passed / 0 failed / 0 ignored**（基线同为 295，无回退）。
- `cargo test -p jarde --test s38_bcprov_family_probe -- --ignored`：**1 passed / 0 failed**（~6.4s）。
- `cargo test -p jarde --test s39_bcprov_matrix_holdout -- --ignored`：**1 passed / 0 failed**（~11.8s；含本轮新增族C 格）。
- `cargo test -p jarde --test s40_bcprov_resource_gate -- --ignored`：**1 passed / 0 failed**（~6.3s；pin 刷新后；双跑剥离 elapsed 后逐字节一致）。
- `cargo test -p jarde --test s41_bcprov_net_benefit -- --ignored`：**2 passed / 0 failed**（新增）。
- `cargo test -p jarde --test s34_custom_container_acceptance`：**4 passed / 0 failed**。
- `cargo test -p jarde --test s35_call_target_correspondence`：**9 passed / 0 failed**。
- `cargo test -p jarde --test s2a_reference_constraints`：**5 passed**；`--test s2a_reference_relations`：**2 passed**；`--test s2a_variable_lifetimes`：**5 passed**；`--test s2b_engine_declared_methods`：**6 passed / 2 ignored（既有）**；`--test own_variable_class_headers`：**5 passed**。
- `cargo fmt --all -- --check`：通过。
- `cargo clippy -p jarde --tests`：改动文件（s39/s40/s41）无新增告警；存量告警为既有基线（未触碰）。
- `openspec validate restructure-demand-driven-recovery --strict`：**valid**。
- 未跑全 workspace（按任务边界）；里程碑门（单线程全量回归）不属本轮。

## 已知输入假设

- bcprov jar 为外部只读文件，其内容以 SHA-256 记录于实测环境；四个探针在每次运行前对分母表做 jar 条目存在性校验，表漂移会显式失败。
- `results/` 目录未被 git 跟踪（主工作区本地产物）：本文件对 S2a 收据的引用按 tasks.md 既有相对路径口径，本轮未重读其内容，3.1–3.7 的勾选状态以 tasks.md 为准。

## 未满足/不可得项（如实）

1. **E1/E6 无独立触发记录**（见上文；不伪造满足，验收文本该项按「适用切片证据 + 无独立审计记录」如实呈现）。
2. **固定包上引用合流族无整类编译/行为正格**：三类载体各带未恢复成员，族C 全部为诚实降级格；正证据在 fixture 侧（s2a）。这是能力边界的如实记录，不是未完成的验证步骤。
3. **S0 RSS 原始记录保持原状**：仓库无 RSS 采集设施，s40 输出 `rss.collected=false`，未自行发明采集机制。
4. **Selector 类形状的前置对照未在本轮重跑旧构建的恢复输出**：before 状态采用已提交翻转记录（提交信息 + s38 断言翻转 + handoff）；计费侧 before 状态为本轮基线 worktree 实测（`516ad360~1`）。恢复文本层面的逐字节 before/after 快照不存在于本轮。
5. **s40 的 s38 历史缺口未触碰**：Conservative 平面与预算停止格未被样本触发（条件式断言存在），属 s38 既有记录，不在本轮范围。
6. **2.9/2.10 及 S0 资源收据边界**：既有承接事项，本轮不改、不背书。

## 勾选决定

tasks.md 的 3.8 **保持未勾**。本文件提供逐条判定与证据供里程碑门裁决；是否存在未满足格（E1/E6 无独立触发记录、引用合流族无固定包正格）由主 agent 在 r14 里程碑门后决定。
