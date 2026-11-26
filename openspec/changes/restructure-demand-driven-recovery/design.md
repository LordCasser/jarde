# Design

## Context

动机与范围见 [proposal.md](proposal.md)，阶段收口交接见 [handoff.md](../../../handoff.md)。截至 `0a0be584`，`S0`、`S1`、`S2a`、`S2b-3.8`（[verification-s38.md](verification-s38.md)）、`S3a`、`S3b`（[verification-s3b.md](verification-s3b.md)）、`S4`（[verification-s4.md](verification-s4.md)）与 `S5-6.1` 已完成验收。本文的 `D1–D14` 是架构设计决策编号，早期审计编号一律加“审计”前缀，避免混淆。

可复用的底层基础包括：不可变 `ContentSnapshot`、`PhysicalDefinitionId`/`PhysicalMethodId`、显式 runtime/loader 环境、`HeaderClosure`、`PreparedClass`、`CanonicalCfg`、Frame/SSA/effects、`Region`、Java AST、预算总账及独立结果平面。核心架构演进围绕消除跨层重复解释与所有权分裂展开：

| 架构切面 | 初始问题形态 | 确立落点 |
| --- | --- | --- |
| `src/facade.rs` 与类级语义所有权 | 门面混杂源码证明、23 通道暂存与字符串替换拼装 | S1 + D14/S5：根包仅做请求路由与 `RecoveryFactPort` 事实供给，`jarde-java` 唯一拥有方法级与类级源码语义 |
| `crates/jarde-java/src/report.rs` | 候选输出与认证输入在底层请求结构混排 | S1 + D14：`ClassSourceCollector` 隔离候选收集，分离底层预览 `CallerPreviewRequest` 与环境验证入口 |
| `generic_types.rs` / `assignability.rs` | 局部变量、继承泛型实参与重载消歧约束分散 | S2a/S2b：统一变量生命周期合法化、沿已校验继承链代换泛型实参并消费最终声明 |
| `region/` 与 `guard/` | 区域组合依赖局部特判，`guard` 残留 7 处定长偏移指纹 | S4 + D14：`RegionSummary` 闭合对账 + 清零全部定长 `BCIS`/`OPCODES` 样本表 |
| `build.rs` 表达式与方法下降 | 3.9 万行单文件混杂局部合法化、条件值折叠、基线下降与糖化 | S3 + D14：先交付有效顺序语句基线，再按四阶段只读中间结构单向解耦 |
| `jarde-query` 与跨阶段组合 | 独立 query 的两类语义关系保持 `UnsupportedAnalysis` | S6：显式 typed 组合管线连接结构筛选、声明/有界派发与按需源码交付 |
| `fuzz/` 覆盖深度 | 初始 fuzz 仅到达方法 IR | S3/S5：有界扩展至方法级 Java 恢复与类级投影阶段 |

主规格中 `Independent analysis planes`、`Bounded Header closure`、`BCI-to-source evidence` 和独立验证状态继续适用。`EnvironmentIdentity` 已保存全部参与 domain 与 provider 的完整有序声明；产物 `ArtifactBinding` 区分包版本、schema、解析合同与恢复合同实现身份。

## Goals / Non-Goals

**Goals:**

- 一个共同机制覆盖一组输入形态；每个阶段同时给出适用域、拒绝边界、真实包影响和未解决范围。
- 物理事实、运行时解释、源码表示分别保有单一所有者与明确身份。查询和源码消费同一事实，源码改写不反向覆盖原始物理引用。
- 保守顺序 Java 与高级语法糖共享正确性约束；局部糖化失败保留已证明的顺序表达，全局取消与预算停止立即传播。
- 通过结构化类单元模型与单遍发射器生成完整类源码及 `ClassSourceMap`，避免多轮字符串切片替换导致坐标漂移。

**Non-Goals:**

- 不构建新的通用跨语言 IR，复用 CFG/SSA/Region/AST。
- 本轮类型域不含完整 JLS 泛型方法推断、任意 wildcard capture 或 intersection 求解；区域域不含任意不可约图与任意交叠异常范围；类族域不保证外部未知动态调用者闭合。
- 源码目标聚焦已注册的 Java 7/8；未注册源码目标明确拒绝。
- 补全事实缺失只读取调用方提供的输入；目标字节码执行仅出现在明确隔离的受控测试对照中。

## Decisions

### D1. 保留固定分析层次，以请求内事实连接各层

```text
Explicit operation + Snapshot + RuntimeView + Budget
    + SourceTarget only when source delivery is requested
    |
    +--> Physical query / selection (jarde-query)
    +--> Header / declaration resolution (jarde-jvm HeaderDemandScope)
    +--> Selected body -> CFG / Frame / SSA / effects (jarde-jvm MethodIr)
                            |
                            v
                    Java source decisions (jarde-java)
                    types / regions / expressions / class_unit
                            |
                            v
                    single-pass Emitter -> source + origins + gaps
```

上述分支由请求的阶段集合决定：纯物理查询不进入 resolver 或恢复；纯方法恢复不建立全包 XRef。核心 crate 保持 host-agnostic，不依赖 CLI 或外部协议。

| 所有者 | 输入与输出 | 允许做的决定 |
| --- | --- | --- |
| `jarde-reader` | bytes → 不可变物理事实与 `PreparedClass` | 解码、边界、MUTF-8/Signature 解析、物理身份、全局预算账本 |
| `jarde-query` | physical scope → 引用候选与 `QueryCursor` | 已声明关系的结构匹配（零 JVM/Java 依赖） |
| `jarde-jvm` | 环境、定义、方法 → `HeaderDemandScope` / `MethodIr` | 类选择、声明解析、有界派发与确定性单方法 IR |
| `jarde-java` | 事实端口、`SourceTarget` → 源码决定、`ClassUnit`、AST、映射 | 方法级与类级全部 Java 类型、结构、转换、单遍发射与 `SourceMap` |
| `jarde` (root) | 公开请求、预算 → 阶段路由与 `bulk` 流控 | 实现 `RecoveryFactPort`、请求内复用、停止归并与并发交付 |

跨入口一致性比较相同物理事实、完整环境、`SourceTarget` 和等价词法/投影配置下的语义决定。可选 `evidence` 不改变已决定源码；低预算下证据物化和主体产物各自如实报告停止。恢复边界保留 MUTF-8 原始名称/descriptor 到精确匹配；`from_utf8_lossy` 仅用于明确标识的诊断展示，绝不参与成员或类型身份判定。

### D2. 按需上下文记录“需要什么、为什么、得到了什么”

Java 层通过窄端口提出有限需求（依赖 Header、特定 helper/成员 `MethodIr`、类族使用闭包扫描），门面经 `HeaderDemandScope`、`PreparedClass` 与 `jarde-query` 按需供给。Body 需求必须绑定具体物理成员及 `ReadReason`，禁止因类型关系查询遍历无关 Body。

需求结果严格区分：`Found`（携带 `defining_loader` 与 `Arc<ClassFacts>`）、完整搜索后 `Missing`、`Ambiguous`、关系未决 `Unknown` 以及执行停止 `Stop`。同次请求中的相同 `(initiating_loader, raw_internal_name)` 复用已完成正结果，不依赖跨请求 `FactsCache` 开启；`Missing` 与 `Stop` 不写入跨步负缓存，全局停止后不再启动新 Body。平台知识不得覆盖实际选中的输入定义。

### D3. 分开输入版本、运行时环境、输出源码与验证

`SourceTarget` 独立于 `RuntimeProfile`，输出报告同时回显二者。`SourceTarget` 仅进入恢复请求、恢复/类报告、产物绑定及明确请求源码的组合计划，只限制输出 Java 语法而不改变 MR entry、类搜索顺序或平台 API 身份。

| 维度 | 负责的问题 |
| --- | --- |
| classfile major/minor 与 feature registry | 可否解析相应物理格式 |
| dialect / 指令校验 | 所读字节是否满足对应版本规则 |
| runtime view 与 loader | 选哪个物理定义、如何解析依赖 |
| source target | 此次允许输出哪些 Java 语法（7 / 8） |
| verifier / compiler / differential evidence | 实际执行了什么外部对照验证 |

### D4. 在现有声明规划中统一源码类型约束

先确定源码变量的生命周期分组，再为每个变量决定一次类型：物理槽、SSA 值和源码变量严格区分，仅当 SSA 使用与作用域证明生命周期互不重叠且无跨界使用时才拆分槽位。

闭合域覆盖：
- `null` 与具体引用合流、引用数组、显式声明的父类/接口可赋值关系；
- 参数化类/接口的已声明类型实参沿已校验继承路径代换（覆盖平台集合与用户自定义泛型容器，遵守 JLS §4.8 中间 raw supertype 擦除屏障，严禁按类名白名单放行）；
- 字段、局部、参数、返回与调用重载（JLS §15.12.2 最具体方法检查及最小必要 cast）共同消费最终声明；
- 保持 `0/1` 字面量不独立发起 `boolean` 推断；
- 声明支配全部使用、每条到达边满足 definite assignment、循环回边 phi 保持同时复制语义（必要时引入临时变量）、catch 参数与捕获各守自身作用域。

### D5. 先有顺序表达，再原子提交表达式转换

先交付可原样编译执行的顺序语句与临时变量基线（S3a），再在有效基线上做局部原子糖化（S3b）。一次糖化转换共同核对消费位置、吸收效果、求值次数、控制/异常 handler 归属及来源映射；拒绝则无损退回该候选前的顺序基线，全局预算或取消停止则立即终止且不再补发基线。`volatile`/`final`、monitor、类初始化与未初始化对象保持强约束不放宽。

### D6. 让 Region 组合围绕归属和出口成立

以 `RegionSummary` 汇总每个结构候选的拥有块集合、唯一入口、正常出口、带目的地的 `break`/`continue`、`return`/`throw`、有序异常表行及跨边界 SSA 值，在生产 `recover()` 出口与 CFG/SSA/`throw_sites` 闭合对账（`CanonicalEdgeIndex` 按度查询）。试探失败通过单一 `restore_*` 原子还原 `visited` 与延续状态。深嵌套与大平图在默认 2 MiB 线程栈下保证有界可报告停止。

### D7. 类级转换共同提交声明与已覆盖使用

在类级按候选构建有限修改计划 `ClassModificationPlan`，在提交前检测 16 类槽位冲突、共享隐藏成员冲突、子定义作用域冲突与使用闭包完整性：
- 隐藏 synthetic/bridge/helper 成员须证明闭合可观察域内的全部使用点均已被对应投影消费且扫描 `Complete`；开放世界外部可见、存在残余调用、缺依赖或扫描停止时保留成员；
- 多创建点匿名/成员类共同核对全部创建点的捕获分区与构造求值顺序，任一点失败整组回滚；
- 字段初始化提取严格遵循 JLS §12.4.2 / §12.5 声明顺序，不跨越外部调用、可抛错操作或后声明字段前向读取；
- 单候选失败原子回滚，互不依赖的已提交成员在后续局部拒绝时保留成果并标 `Partial`；物理查询平面始终保留原始 synthetic 成员与引用边。

### D8. 显式组合查询通过统一入口调度

组合请求由 typed 阶段选项表达：结构谓词筛选（Stage 1）→ 可选声明解析或有界派发（Stage 2，保留 `Unknown`/`OpenWorld`）→ 可选按需源码交付（Stage 3）。纯结构查询零 resolver/IR/AST，声明查询零 Region/AST。分页游标 `QueryCursor` 绑定完整阶段计划、`EnvironmentIdentity`、`SourceTarget`、词法/投影配置及解析/恢复语义版本，仅允许跨页改变 `page_size`。

### D9. 验收按机制和完成层次计数

- **永久机制矩阵**：正例完整生成类在隔离原始目标类的 classpath 下原样重编并受控执行对照（核对返回值、可见副作用序列、异常类型及 `cause`/`suppressed`），同时通过标识符改名、常量/槽位改值与指令偏移扰动组合变形；负例验证精确拒绝，JADX 分歧单列。
- **固定真实包**：分别报告物理、含 Code、可绑定、已尝试方法与完整类分母；已知错误修正、移除样本专用放行与真实退化严格分列。
- **资源与故障路径**：逻辑计费（`AnalysisSteps`/`IrItems`/`OutputBytes`）与实际墙钟耗时、峰值 RSS、实际读取/解码次数、`token`/`budget`/`sink`/`panic` 四类停止路径分别核验，10 轮交错采样对齐 S0 资源门。
- **规格卫生铁律**：所有运行收据、测试计数与性能采样仅存于 `verification-*.md` 摘要，严禁写入 `spec.md` 或随归档并入主规格。

### D10. 复用与依赖选择

沿用 [dependencies.md](../../dependencies.md) 已准入依赖（`noak`、`rawzip`、`flate2` `rust_backend`、`blake3` `pure`、`petgraph` `std`-only、`serde`、`thiserror`、`clap`），零新增生产依赖，JADX `2fb1b163`（Apache-2.0）仅作离线算法与测试参照。

### D11. 环境身份与产物绑定覆盖真正改变结论的输入

- **环境身份**：`EnvironmentIdentity` 直接保存调用方 runtime、全部参与 `LoadDomain`（loader/parent/delegation/有序 roots/raw prefix/container origin/module/uncertainty）与 `HeaderProvider` 内容及 snapshot 身份。
- **产物身份与版本域**：方法与整类产物分别绑定物理主体（含被折叠子类及其 `defining_loader`）、完整环境、`SourceTarget`、词法/投影配置、确切文本摘要以及独立的解析语义版本与恢复语义版本。可选 `evidence` 选择不改变核心产物身份。

### D12. S1 有限退出与阶段演进基线

S1 按有限退出清单（2.9–2.14 / A1.7）已完成验收，支撑 S2a、S3a/S3b、S4 与 S5-6.1 落地；原 S0 资源矩阵中 30 行方法/类/查询门已在 S1 通过，仅由 `bulk` 协调、慢 sink 与 worker panic 引出的 17 行关联独立债务 E2 并在 S6 / 7.6–7.7 闭合验收。

### D13. 语法恢复问题先记录，架构变更后复核

具体语法长尾缺口在架构收敛期间只登记证据与边界，待本变更 D14 分层接口稳定后再复现并独立处理，避免在旧 `facade.rs`/`build.rs` 上反复打补丁：

| 编号 | 待复核问题 | 现有证据边界 | 架构完成后的处理位置与验证 |
| --- | --- | --- | --- |
| SYN01 | 源码不可表达字段的声明别名与方法体引用可能不一致 | 物理子类 `N1_Inner` 中捕获字段声明别名与方法体引用文本曾不一致；根类折叠消除该字段不能替代物理子类独立验证 | 在 `jarde-java` 统一成员命名与引用出口复现，核对 raw 身份、声明及全部使用点 |
| SYN02 | 跨复杂异常/未闭合区域的局部作用域长尾（如保护体内新局部跨 catch 参数作用域） | S2a 已闭合承诺域，`p3_named_catch_loop_morphs` 记录的跨 catch 参数局部逃逸属保守拒绝边界 | 在 `types/locals.rs` 稳定接口上独立评估作用域扩展与完整类重编对照 |
| SYN03 | 多消费者局部重读（≥3 消费者）、丢弃分配语句、异构 return 三元拆分等独立语法微变更 | 见 `openspec/changes/` 中标注 D13 延后的各专项微变更 | 在 `method_build/{cond_expr,lower,sugar,sites}` 稳定后逐项独立实施验收 |

### D14. 逐级分层抽象、按职责目录拆分与结构化单遍发射契约

针对进入 `S5` 后暴露的门面膨胀、双重解码、字符串切片拼装、三入口证明供给分叉及 `guard` 残留定长偏移表五项根因，确立以下强制架构契约：

1. **六包单向依赖与单一所有者（零新增 Crate，零跨请求公共 Session）**：
   - `jarde-reader` → `jarde-query` → `jarde-jvm` → `jarde-java`（**方法级与类级全部 Java 源码语义、有限修改计划、单遍发射器与源码映射的唯一所有者**）→ 根包 `jarde`（纯请求编排、`RecoveryFactPort` 实现、`OperationStore`、`bulk` 并发流控）→ `jarde-cli`（薄参数与流式导出适配）。
2. **`jarde-jvm` 请求内只读解析范围 `HeaderDemandScope<'a>`**：
   - 在 `jarde_jvm::engine` 导出借用 `&'a ContentSnapshot` 与 `&'a ResolutionEnvironment` 的请求内句柄 `HeaderDemandScope<'a>`（`providers::HeaderClosure` 保持 `pub(crate)`）。
   - 核心接口形态：
     ```rust
     pub struct SelectedHeader {
         pub definition: PhysicalDefinitionId,
         pub defining_loader: LoaderId,
         pub facts: Arc<ClassFacts>,
     }
     pub enum HeaderDemandOutcome {
         Found(SelectedHeader),
         Missing { uncertain: bool },
         Ambiguous { candidates: Vec<PhysicalDefinitionId> },
         Unknown { gap: ResolutionGap },
     }
     pub struct HeaderDemandReport {
         pub outcome: HeaderDemandOutcome,
         pub execution: ExecutionReport,
         pub diagnostics: Vec<Diagnostic>,
     }
     // HeaderDemandScope<'a> 提供:
     // open(content, environment, enclosing) -> Result<Self, EnvironmentDiagnostic>
     // with_known_header(self, loader, definition, facts) -> Self
     // with_method_ir(self, ir: &'a MethodIr) -> Self  (零成本复用 MethodIr::class_read())
     // demand_from_caller(&mut self, internal_name, reason, budget) -> Result<HeaderDemandReport>
     // demand_from_loader(&mut self, initiating_loader, internal_name, reason, budget) -> Result<HeaderDemandReport>
     // confirmed_reads(&self) -> &[ConfirmedRead]
     ```
   - 禁用 `FactsCache` 时同一请求内同一 `(initiating_loader, raw_internal_name)` 物理字节物化与结构解码最多执行一次；热命中前必调 `budget.poll()`，`Missing`/`Stop` 不做跨步负缓存；删除门面环境克隆与两套平行 Header 缓存（`RecoveryHeaderReads.cache`、`InterfaceSuperReads.nodes`）。
3. **`jarde-java` 窄事实端口 `RecoveryFactPort` 与三入口等价认证模型**：
   - `jarde-java::port` 定义 `RecoveryFactPort`（`caller_loader`、`environment`、`demand_header`、`demand_member_ir`、`scan_member_uses`），由根包 `src/fact_port.rs` 唯一实现。
   - 编译期分离底层未认证预览 `CallerPreviewRequest<'a>`（固定返回 `Origin::CallerSupplied` 且无 `ArtifactBinding`）与环境验证入口 `recover_method_verified` / `recover_class`：使 `Engine::recover_method`、`Engine::recover_all` 与 `Engine::class_source` 在相同 `ResolutionEnvironment` 下共享同一套父类字段写、引用重载、接口 `super` 与已声明泛型证明供给。
4. **结构化 `ClassUnit` / `SlotDisposition` 与单遍 `Emitter`（废除字符串切片拼装）**：
   - 将公开 `ClassSourceReport` 的全部 `#[serde(skip)]` 暂存字段剥离至 `jarde-java` 内部的 `ClassRecoveryWorkspace`：工作台分槽持有各通道可同时并存的独立候选集（不强压为互斥大枚举），每个物理槽的最终落位由不可分裂 `enum SlotDisposition { PhysicalBaseline, ProjectedDeclaration, InlineNestedUnit, HiddenByProof }` 表达。
   - 字段与方法声明注解改为结构化 `FieldDecl` / `MethodDecl` / `AnnotatedType` 组合，删除 `replace_first`；**严格保留 JLS §9.7.4 对无包名单段引用类型（如 `Lt;` → `t`）拒绝放置未解析 `@Target` 的 `TYPE_USE` 注解不变量**。
   - `ClassModificationPlan<SlotNode>` 完成冲突检测后，由 `emit::writer` 单遍深度优先写出 UTF-8 源码，在推进写游标的同时扣减 `OutputBytes` 并直接生成 `ClassSourceMap` 半开字节区间 `[start, end)`，彻底废除 `Placement::Splices`、`Placement::Assembly` 与 `paired_spans_for_assembly`。
5. **`guard` 定长样本指纹清零与 `method_build` 四阶段单向契约**：
   - 清零全部 7 处定长 `BCIS`/`OPCODES` 数组（`guard/loop_transfer.rs:7` + `build/loop_transfer.rs:64`，以及 `guard.rs` 的 `:2876` `prove_call_return_loop_finally`、`:3569` `prove_local_increment_loop_finally`、`:4091` `prove_conditional_return_finally`、`:9943` `prove_nested_cleanup_finally`、`:13655` `prove_void_loop_finally`、`:13939` `prove_loop_finally`）：可由异常表保护区间、`NormalFlowView` 循环结构与 SSA 值/副作用同构在有界步数内证明的替换为结构证明并通过三轴变形重编执行门；暂不可证的删除指纹并诚实退回 `Fallback`。
   - 方法构建拆分为单向只读交接的四阶段：`types::locals::LegalizedLocals` → `method_build::cond_expr::CondExprPlan` → `method_build::lower::BaselineStmts` → `method_build::sugar::SugaredProgram`。
6. **按状态与职责聚类的目标目录结构与旧文件映射**：
   - **根包 `src/`（目标 `<6K` 生产行纯编排）**：
     - `src/facade.rs` 顶层入口 → `src/engine.rs`、`src/fact_port.rs`、`src/query_pipeline.rs`、`src/stop.rs`（原内嵌 26 个 `mod *_tests` 迁为独立测试目标）；
     - `src/bulk.rs` → `src/bulk/{mod, coordinator, worker, observation}.rs`（用不可分裂 `enum ClassDeliveryPhase { NotPrepared, PreparedDelivered { expected_methods, delivered_methods }, RefusedAtPrepare }` 闭合 `E2`）；
     - `src/class_source.rs` → 仅保留 `jarde_java::class_unit::report` 公开重导出；`src/member_inner.rs` 与 `src/enum_constants.rs` 迁入 `jarde-java` 后删除。
   - **`crates/jarde-java/src/` 六子域拆分映射**：
     - `ir_facts/{normal_flow, decode, names}.rs` ← 原 `normal_flow.rs`、`decode.rs` + `facts.rs`、`names.rs` + `metadata_literal.rs`；
     - `region/{mod, composition, summary, guard/{mod, monitor, twr, finally}}.rs` ← 原 `region.rs`、`region/{composition,summary}.rs`、`guard.rs`（删除 `guard/loop_transfer.rs` 指纹表）；
     - `types/{assignability, generic, locals}.rs` ← 原 `assignability.rs`、`generic_types.rs`、以及 `build.rs:473–6428` + `reuse.rs`；
     - `method_build/{mod, cond_expr, lower, sugar/{postfix, compound, array_init}, sites/{init, concat, lambda, switch_map, bridges}}.rs` ← 原 `build.rs:6429–39102` 及 `init.rs`/`ctor_order.rs`/`concat.rs`/`lambda.rs`/`enumswitch.rs`/`stringswitch.rs`/`accessor.rs`/`bridge.rs`/`field.rs`/`asserts.rs`；
     - `class_unit/{mod, model, plan, report, channels/{generic_decl, synthetic_hide, nested_family, enum_unit, initializers, metadata_unit}}.rs` ← 原 `class_source_plan.rs`、`generic_source_proof.rs`、`member_capture.rs`、`declaration.rs`、`source_proof.rs` 类级段，以及根包 `src/{facade,class_source,member_inner,enum_constants}.rs` 全部 23 通道编排；
     - `emit/{ast, writer, source_map, artifact}.rs` ← 原 `ast.rs`、`emit.rs`、`source_map.rs`、`artifact.rs` + `artifact_inputs.rs` + `evidence.rs` + `report.rs`。
   - `S5` 收口时将 `jarde-java` 现存 5 个 `#[doc(hidden)] pub mod` 与约 195 个跨包隐藏 `pub` 项全部收窄为 `pub(crate)`，并在 `tests/p2_contracts.rs` 增加根包零源码拼接/零内部证明直连与 `guard` 零定长偏移表静态守卫。

## Risks / Trade-offs

- **类型约束扩大接受域** → 有界域显式列出，遵守 JLS §4.8 raw supertype 擦除屏障，所有写入和使用共同检查，保留 boolean 字面量边界与缺依赖负例。
- **显式临时变量改变抛错或初始化时机** → 效果记账同时包含异常/控制归属，字段初始化提取严禁跨越可观察效果或前向读取。
- **类族查询范围不足却隐藏可见成员** → 使用闭包扫描结果与可观察域绑定；开放世界、缺依赖或扫描停止时保留成员。
- **同一事实由不同 loader 解释** → 解析键绑定完整环境与 `defining_loader`，原始内容缓存只共享与环境无关的不变物理事实。
- **大模块拆分引入隐性行为或栈帧回归** → `D.1` 在 S5 验收基线锁定后纯结构执行，保持 `#[inline(never)]` 2 MiB 默认栈门，要求既有矩阵输出与逻辑计费逐字节零漂移。

## Migration Plan

### 审计结论与设计承接

| 审计项 | 处理决定 | 阶段 / 验收 |
| --- | --- | --- |
| A1/A2/B3 | 归并证明与消费所有权，三入口同环境证明供给一致，底层预览输入隔离 | S1 / A1.1、A1.6；D14 / S5 |
| B1 | `SourceTarget` 只进入源码请求/产物，不污染纯 IR | S1 / A1.2 |
| 审计 D1/D2 | 完整环境身份、独立语义版本、错误 evidence 反例 | S1 / A1.4、A1.5；S6 / A6.2 |
| 审计 D3 | `HeaderDemandScope` 与 `PreparedClass` 请求内复用、循环与去重、cache 分层 | S1 / A1.1、A1.3；D14；S6 / A6.1、A6.3 |
| 审计 D4 | 类型、作用域、definite assignment、phi 边赋值与泛型继承传播共同验收 | S2 / A2.1–A2.5 |
| 审计 D5 | 效果/数值/异常时机与区域 handler 闭合对账合同 | S3 / A3.1–A3.5；S4 / A4.1–A4.3 |
| B2/审计 D6 | 结构化 `ClassUnit` 单候选事务、开放世界可观察域、单遍 `ClassSourceMap` | S5 / A5.1–A5.4 |
| A3/C3/审计 D7 | 清零定长样本指纹、独立 holdout、真实分母、原 class oracle、恢复层 fuzz | S0 / A0.1–A0.2；D14 `A.2`；S2–S5 |
| C7/审计 D8 | 实际资源与逻辑计费分列，取消/sink/预算/panic 各自独立验收 | S0 / A0.3；各阶段资源门 |
| C2 | 精确恢复事实保留 raw MUTF-8；合法名严格解码、不可写一致别名或拒绝、损坏报错 | S1 / A1.6 |
| B4/B5/C1/C4/C5/C6/C8 | 按下表 E1–E7 管理 | 明确触发门禁与收口切片 |

### 阶段门与交付物

| 阶段 / 验收 ID | 必须交付的机制与恢复收益 | 退出标准 |
| --- | --- | --- |
| S0 / A0.1–A0.3 | 冻结分母、机制矩阵、独立 holdout/oracle 与 10 次交错资源/停止基线 | 已验收；17 行 bulk/WAR 留归 E2/S6 |
| S1 / A1.1–A1.7 | `SourceTarget` 分离、完整 `EnvironmentIdentity`、语义绑定、raw 消费者与 typed stop 有限闭包 | 已验收（30/30 适用资源门通过） |
| S2a / A2.5 | SSA 到源码变量分组、使用约束、声明支配、definite assignment 与 phi 同时复制 | 已验收 |
| S3a–S3b / A3.1–A3.5 | 顺序语句基线、异常/数值边界、恢复层 fuzz 与原子表达式糖化 | 已验收（[verification-s3b.md](verification-s3b.md)） |
| S2 / A2.1–A2.4 | 已声明泛型沿继承链代换（`3.4`）与调用实参/cast/最具体重载消费最终声明（`3.5`） | `3.8` 基线已建（[verification-s38.md](verification-s38.md)），待 `3.4–3.5` 闭合核销 |
| S4 / A4.1–A4.3 | 循环/分支/闭合普通 catch/非局部出口 `RegionSummary` 对账与 2 MiB 默认栈门 | 已验收（[verification-s4.md](verification-s4.md)） |
| S5 / A5.1–A5.4 | 泛型声明连通分量、synthetic 隐藏闭包、多创建点类族、初始化顺序与单遍整类 `ClassSourceMap` | `6.1` 已验收，待 `6.2–6.9` 及 E7 可见面收口 |
| S6 / A6.1–A6.3 | 结构筛选、声明/有界派发与源码交付显式组合、`QueryCursor` 完整绑定与全负载资源门 | 前置 E2 闭合后验收 `7.1–7.7` |

### 实施与回退

剩余工作严格按 D14 闭合切片执行：`A.0（收口在途 S5-6.2） -> A.1（HeaderDemandScope + RecoveryFactPort + 三入口供给统一）/ A.2（清零 guard 7 处定长偏移表） -> B（闭合 S2b 3.4–3.5 并复核 s38–s41） & C.0（结构化 ClassUnit + 单遍 Emitter 底座） -> C.1–C.5（S5 6.3–6.9 闭合通道迁移与验证 + 收口 E7 可见面） -> D.1（method_build 与 guard 目录解耦，收口 E5） -> E.0（独立修复 bulk ClassDeliveryPhase 协议，收口 E2） -> E.1–E.3（S6 7.1–7.7 显式组合交付与资源总门） -> F.1（8.1–8.3 总对账与主规格同步）`。

若某切片出现正确性回归，只回退该未验收切片并保留反例，严禁放宽 fallback 守卫、保留定长 BCI 指纹或篡改测试断言换绿。无后向兼容要求，API 变更在所属切片一次同步库、CLI、示例与测试。最后同步主规格前重读 `openspec/specs/` 全部受影响文件，仅合入净行为契约，严禁带入过程收据。

### 独立债务与条件前置

| ID / 审计项 | 独立处理范围 | 何时阻塞本提案 | 所需退出证据 |
| --- | --- | --- | --- |
| E1 / B4、C7 | X1/读取/输出计费、D05 坐标与成本模型 | 阶段使用对应 usage 或坐标作为验收依据时 | 维度单位、实际工作与字节流坐标可核对，新增路径归因明确（`s40`） |
| E2 / B5 | `src/bulk/{mod,coordinator,worker,observation}.rs` 关闭、`ClassDeliveryPhase` 帧协议及慢 sink/背压/峰值保留 | 阻塞 S6 / 7.6–7.7 批量故障与资源验收；作为独立切片 `E.0` 先于 `7.6` 完成 | 非 Refused 正常结束有已交付 Prepared；已发 Prepared 后中途停止不抹除前置 Prepared；准备前失败/取消/panic 分列；sink 拒绝零补发；S0 预留 17 行 bulk 资源门通过 |
| E3 / C1 | 公共报告格式版本策略与 schema 说明同步 | 对应 JSON/cursor/binding 变更阶段 | S6 / 7.5 完成本次消费的格式与游标版本门 |
| E4 / C4、C5 | `noak` 升级/替换与无消费者扩展点 | 具体 parser 反例实际阻断某阶段时 | 无确认反例不引入第二 parser |
| E5 / C6 | 方法构建 `method_build` 四阶段单向解耦与 `region/guard` 目录拆分（D14） | 在 S5 验收基线锁定后作为独立纯结构重构切片 `D.1` 执行 | 阶段只读单向交接，2 MiB 默认栈门保持，既有验收报告与逻辑计费逐字节零漂移 |
| E6 / C8 | 既有 `goto` 尾桥等局部来源缺口（如 Loop3 `88`、Loop5 `103`） | 阶段使用对应映射证明新结论时 | 如实分列既有缺口，新单遍 `ClassSourceMap` 不沿用偏移猜测错误，不冒称旧缺口已修 |
| E7 / 剩余源码职责 | 类级通道所有权闭合（`class_unit/`）、迁空删除 `member_inner.rs`/`enum_constants.rs`、收窄 `jarde-java` 隐藏 `pub` 可见面 | 按 D14 随 S5（`C.0`–`C.5`）一并收口 | 各闭合单元同事实/输出/来源/停止一致，根包 8 项 E7.1 单测全绿，隐藏 `pub` 收窄为 `pub(crate)`，`p2_contracts` 门面静态守卫通过 |
