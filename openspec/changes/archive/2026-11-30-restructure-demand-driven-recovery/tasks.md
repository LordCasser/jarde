# Tasks

> **当前进度（2026-11-30）**：已完成 **51/65** 项编号任务。D14 的 `A.0`（`S5-6.2`）、`A.1`、`A.2`、`B.1`/`B.2`（`S2b-3.4/3.5`）与 `S5-6.3–6.5`（`synthetic_hide`、`nested_family`、`enum_unit`/`initializers`）已验收，当前推进 `S5-6.6–6.9`。剩余 **14** 项按 [design D14](design.md#d14-逐级分层抽象按职责目录拆分与结构化单遍发射契约) 推进。近期验收见 [S5-6.2](verification-s52.md)、[A.1](verification-a1.md)、[A.2](verification-a2.md)、[S2b](verification-s2b.md) 与 [C.0/6.3–6.5 进展摘要](verification-c0.md)。既有阶段见 [verification-s38.md](verification-s38.md)、[verification-s3b.md](verification-s3b.md) 和 [verification-s4.md](verification-s4.md)。

## 1. S0 — 机制基线与验收输入（已验收）

- [x] 1.1 冻结引擎 SHA/二进制、授权 JAR/WAR 原件、nested/MR/duplicate-origin、编译器/flags、完整 runtime/loader/provider 声明、有效源码配置与预算；验证 **A0.1**。
- [x] 1.2 依赖 1.1，建立物理 class/method、Code、runtime 可绑定、实际尝试与完整类编译的分母及失败分布；验证 **A0.1**。
- [x] 1.3 依赖 1.1–1.2，冻结 S2–S5 双问题族矩阵、拒绝负例、多机制组合与按来源/lineage 隔离的 holdout；验证 **A0.2**。
- [x] 1.4 依赖 1.3，复用完整类编译及隔离执行流程对照原 class、Jarde 和固定 JADX；验证 **A0.2**。
- [x] 1.8 依赖 1.1，补齐 reader/JVM/Java 的 `test-support` 观测端口（仅测试特性开启，normal build 零观测状态）；验证 **A0.3**。
- [x] 1.9 依赖 1.8，以聚焦生命周期测试及观测开/关的相同输入对照确认端口；验证 **A0.3**。
- [x] 1.5 依赖 1.1、1.8–1.9，完成单方法、类、重复查询、bulk 各 10 次交错资源基线并固定阈值公式；验证 **A0.3**。
- [x] 1.6 依赖 1.1 和 1.5，分别收集 token 取消、budget/elapsed stop、sink stop、慢 sink 和 worker panic 行为基线；验证 **A0.3**。
- [x] 1.7 依赖 1.1–1.6、1.8–1.9，汇总 S0 验收与审计/独立债务 E1–E7 条件前置；验证 **A0.1–A0.3**。

## 2. S1 — 恢复职责、按需事实、身份与源码目标（已验收）

收口摘要：2.1–2.14 已按 [design D12](design.md#d12-s1-有限退出与阶段演进基线) 全部验收通过（`SourceTarget` 7/8 分离、完整 `EnvironmentIdentity` 11 项门、解析/恢复语义版本绑定、底层预览输入隔离、raw MUTF-8 消费者闭包、typed stop 首因保持及 30/30 适用 S0 资源门；17 行 bulk/慢消费者资源门归 E2/S6）。

- [x] 2.1 梳理并迁移门面核心源码证明与拼写到 Java 层，保留门面事实供给和停止编排；验证 **A1.1**。
- [x] 2.2 依赖 2.1，收拢核心结果与按需候选（`ClassSourceCollector`），分开词法/投影配置和可选 `evidence`（`essential`/`SourceMap`/`all` 正文一致）；验证 **A1.1**。
- [x] 2.3 依赖 2.1–2.2，复用 `HeaderClosure`/`ReadReason`/`PreparedClass` 形成有界需求与请求内去重；验证 **A1.1**。
- [x] 2.4 依赖 2.3，统一需求结果（`Found`/`Missing`/`Ambiguous`/`Unknown`/`Stop`）和循环/停止传播；验证 **A1.3**。
- [x] 2.5 依赖 2.2，将 `SourceTarget` 与 `RuntimeProfile` 分离，同步恢复请求/报告、绑定及薄 CLI；验证 **A1.2**。
- [x] 2.6 依赖 2.4，补全全部参与 `domains`/`providers` 的 `EnvironmentIdentity` 与 `defining_loader` 父链后继；验证 **A1.4**。
- [x] 2.7 依赖 2.2、2.5、2.6，接入独立的解析语义版本、恢复语义版本与产物绑定；验证 **A1.5**。
- [x] 2.8 依赖 2.1、2.6、2.7，隔离公开底层 `*Input` 预览入口与 Engine 可信产物绑定；验证 **A1.6**。
- [x] 2.9 固定入口可达的 raw MUTF-8 名称/descriptor 消费者、method/loader/BCI/origin 清单并完成严格命名边界闭包；验证 **A1.6**。
- [x] 2.10 依赖 2.9，收口需求链的 read/IR/proof/emission/提交 typed stop 与首因保持，停止后零新 Body/IR 且无半提交；验证 **A1.3**。
- [x] 2.11 依赖 2.9–2.10，核对有效成功集及历史 native 失败归因分类；验证 **A1.1、A1.4–A1.6**。
- [x] 2.12 固定原 S0 47 行配置归属（30 行 S1 / 17 行 E2-S6），通过全部 30 行方法/类/查询 10 轮交错时间与 RSS 资源门；验证 **A0.3、A1.7**。
- [x] 2.13 依赖 2.9–2.11，同步库/CLI/示例/API 说明并清理分叉临时路径；验证 **A1.2、A1.5**。
- [x] 2.14 依赖 2.9–2.13，完成 D12 / **A1.7** 有限退出汇总验收。

## 3. S2 — 共享源码类型与变量合法化（S2a、S2b 已验收）

- [x] 3.1 在声明规划中分开物理槽、SSA 值与源码变量分组，互斥生命周期独立声明，跨界使用保持拒绝；验证 **A2.1**。
- [x] 3.2 依赖 3.1，汇总引用赋值、全部使用、`null`/引用 phi 和数组约束接入有界队列，消除分支遍历顺序依赖；验证 **A2.1**。
- [x] 3.3 依赖 3.1，统一完整环境绑定的 `assignability`、平台契约（含非 caller domain uncertainty 检查）及最终声明约束；验证 **A2.2**。
- [x] 3.6 依赖 3.1–3.2，统一声明支配、definite assignment、catch/循环/捕获作用域；验证 **A2.4**。
- [x] 3.7 依赖 3.3、3.6，核对 phi 所属边赋值、临界边与复制环临时值，保持同时复制及 throw 前 handler 可见局部；验证 **A2.4**。
- [x] 3.9 依赖 3.1–3.3、3.6–3.7，通过 **S2a / A2.5** 阶段门（两问题族、独立保留集、真实包净收益与资源门）。

### S2b — declared generic expansion

前置衔接（见 [design D14](design.md#d14-逐级分层抽象按职责目录拆分与结构化单遍发射契约)）：先收口在途 `S5-6.2` 及 `A.1`（`jarde-jvm::HeaderDemandScope` + `jarde-java::RecoveryFactPort`）底座，由 `jarde-java` 的 `generic_types.rs` 与 `assignability.rs` 沿现有类型证明路径闭合 `3.4` → `3.5`，并复核 [verification-s38.md](verification-s38.md) 原分列的 6 条未满足项。

- [x] 3.4 依赖 3.2–3.3、3.9 及 D14 底座 `A.1`（`HeaderDemandScope` + `RecoveryFactPort::demand_header`），沿已校验 `(defining_loader, superclass/superinterfaces)` 继承路径传播已声明泛型实参（类型语义由 `crates/jarde-java/src/generic_types.rs` 持有）；验证 **A2.1**：平台容器与自定义泛型类/接口走同一套 `Signature` 实参代换机制，覆盖字段/局部/参数/返回；严格遵守 JLS §4.8 中间原始类型（raw supertype）擦除屏障（不得越过 raw 跳错误传播实参），遇到未证明 wildcard capture、循环继承或缺失依赖 Header 时保留明确原因并回退擦除类型；严禁靠类名白名单放行，三层自定义泛型继承链（含 `<K,V> -> <V,K>` 重排、中间 raw 屏障反例、跨 loader 同名父接口反例）经公开 `Engine` 完整类重编运行通过。
- [x] 3.5 依赖 3.4，实参适配与 JLS §15.12.2 最具体重载检查共同消费最终声明。`null` 与擦除返回歧义只允许指向原选中形参的最小必要转换，依赖未决时保留拒绝。**A2.2** 在公开 Engine 的整类恢复文本上核对原样重编、逐调用 `Methodref`/`InterfaceMethodref` 描述符及运行对照。`s38`–`s41` 复跑和 `3.8` 历史证据逐项复核见 [verification-s2b.md](verification-s2b.md)。
- [x] 3.8 依赖 3.1–3.7、3.9，在 `bcprov-jdk15on-152` 上建立两族矩阵、holdout 与资源对照基线（`tests/s38..s41_*.rs`，见 [verification-s38.md](verification-s38.md)）；验证 **A2.3–A2.4**。

## 4. S3 — 表达式效果、顺序基线与原子转换（已验收）

验收对账见 [verification-s3b.md](verification-s3b.md) 及 `tests/s42_s3a_order_gate.rs`、`tests/s43_s3b_sugar_gate.rs`。

- [x] 4.1 依赖 3.9，建立有类型顺序语句与临时值基线，保持求值次数、左到右顺序、短路分支与 handler 归属；验证 **A3.1**。
- [x] 4.2 依赖 4.1，表达式候选共同核对全部消费点、吸收效果、控制/异常归属与 origins 后原子提交；验证 **A3.1**。
- [x] 4.5 依赖 4.1–4.2，核对顺序基线涉及的 null/越界/cast/调用抛错轨迹及窄化/溢出边界；验证 **A3.4**。
- [x] 4.6 依赖 4.2、4.5，接入到达方法 Java 恢复阶段的有界 fuzz；验证 **A3.3**。
- [x] 4.8 依赖 4.1–4.2、4.5–4.6，通过 **S3a / A3.5** 顺序基线阶段门（`tests/s42_s3a_order_gate.rs`）。
- [x] 4.3 依赖 4.8，收口前后缀/赋值值多消费糖化与消费者失败回退（`tests/s43_s3b_sugar_gate.rs`）；验证 **A3.2**。
- [x] 4.4 依赖 4.8，在已验收顺序基线上完成字段/数组左值糖化与 `volatile`/`final` 全部四认领点拒糖门；验证 **A3.2**。
- [x] 4.7 依赖 4.1–4.6、4.8，完成双问题族、holdout、真实包与停止对照（[verification-s3b.md](verification-s3b.md)）；验证 **A3.1–A3.4**。

## 5. S4 — 区域归属与出口组合（已验收）

验收对账见 [verification-s4.md](verification-s4.md) 及 `crates/jarde-java/src/region/summary.rs`、`tests/s46_default_stack_stop.rs`。

- [x] 5.1 建立 `RegionSummary` 生产闭合账户门，与 CFG/SSA 对账块归属、出口与异常集合；验证 **A4.1**。
- [x] 5.2 依赖 5.1，将可约循环/分支组合迁入共同账户合同并通过四轴变形重编运行验证；验证 **A4.1**。
- [x] 5.3 依赖 5.1–5.2，闭合普通多行 named catch 与循环组合，接入 `reconcile_named_try_dispatch` 对账有序异常行与 `throw_sites` 保护归属；验证 **A4.2**。
- [x] 5.4 依赖 5.2–5.3，收拢 `Walker` 原子回滚（`restore_*`）、接入单遍 `CanonicalEdgeIndex` 并替换五项固定形状判据；验证 **A4.2**。
- [x] 5.5 依赖 5.4，完成 finally/TWR/monitor、legacy JSR 与 pre-S4 基线逐字节无退化回归；验证 **A4.3**。
- [x] 5.6 依赖 5.1–5.5，完成组合矩阵（+12 净收益）、独立 holdout（+4 净收益）、`bcprov` 全包扫描、迭代 `kosaraju_scc` + 2 MiB 默认栈可报告停止门（`s46`）及 10 轮 `--release` 资源门；验证 **A4.1–A4.3**。

## 6. S5 — 类级声明、使用与来源共同提交（进行中）

前置：S1–S4 已验收。本阶段同步执行 [design D14](design.md#d14-逐级分层抽象按职责目录拆分与结构化单遍发射契约) 的结构化类单元改造与 E7 类级所有权收口。

- [x] 6.1 建立请求局部 `ClassModificationPlan` 与 16 类冲突检测核并贯通 23 个类级投影通道（`crates/jarde-java/src/class_source_plan.rs`、`tests/s51_class_modification_plan.rs`）；验证 **A5.1**。
- [x] 6.2 依赖 6.1（Phase `A.0`），让同类泛型头、字段、方法声明与受影响调用及赋值按闭合连通分量提交。**A5.1** 覆盖完整类重编与调用目标、分量零半提交、独立成员保留、三档 `evidence` 正文字节一致。[验收证据](verification-s52.md)

D14 `A.1` 已通过[三入口事实供给验收](verification-a1.md)，`A.2` 已通过[生产指纹清理验收](verification-a2.md)。进入 `6.3` 前完成 `C.0`：建立结构化类单元与单遍发射器，迁移暂存字段，移除字符串拼接布局，保留 JLS §9.7.4 单段类型 `TYPE_USE` 的拒绝边界并通过 `E7.1` 回归。
- [x] 6.3 依赖 6.1 与 D14 `A.1`/`C.0` 底座，在 `crates/jarde-java/src/class_unit/channels/synthetic_hide.rs` 将 `access$NNN`、泛型/协变 `bridge`、lambda companion 与数组构造 helper 隐藏接入 `RecoveryFactPort::scan_member_uses` 使用闭包与可观察域判定；验证 **A5.2**：外部可见/开放世界未知使用者、残余未投影调用、依赖缺失或扫描因预算/取消非 `Complete` 时严禁按“零使用”隐藏（须保留成员或明确受限输出，严禁仅凭 `ACC_SYNTHETIC | ACC_BRIDGE` 标志隐藏），`Engine::query` 物理成员与 `MentionsSymbol` 原始引用关系不消失。
- [x] 6.4 依赖 6.1 与 D14 `C.0` 底座，在 `crates/jarde-java/src/class_unit/channels/nested_family.rs` 统一多创建点匿名/成员/双括号/嵌套枚举/嵌套注解投影（迁空并删除 `src/member_inner.rs`，同步核对 `javac8` 6 组 `anonymous_super_child_shape_unproved` 形状并修复 JLS 8 §15.9.5 匿名子类 `ACC_FINAL` 标志拒收），共同核对全部创建点捕获分区与构造求值顺序；验证 **A5.2**：第 2 创建点失败或超预算必须整体回滚第 1 创建点与子定义隐藏计划，各点保留有效原表示或明确缺口（严禁只隐藏子声明留下悬空类名引用），双编译器（`Corretto 8` / `JDK 23 --release 8`）完整类族重编运行一致。
- [x] 6.5 依赖 6.2–6.4 及 S2b `3.4–3.5`，在 `crates/jarde-java/src/class_unit/channels/{enum_unit,initializers}.rs` 闭合枚举常量族（迁空并删除 `src/enum_constants.rs`，同时支持真实 JDK 8 `<clinit>` 内联 `$VALUES` 与 JDK 23 `$values()`）与静态/实例字段初始化提取，严格消费 S3 效果顺序与 S2 字段声明顺序合同；验证 **A5.2**：按 JLS §12.4.2 / §12.5 核对静态初始化、构造器 `this`/`super` 委托链、可见写入与首个异常顺序，严禁跨越外部调用、可抛错操作或后声明字段前向读取将 `<clinit>`/`<init>` 赋值提取到字段声明处。
- [x] 6.6 依赖 6.2–6.5，在 `crates/jarde-java/src/class_unit/{mod,plan}.rs` 验证单候选原子事务和独立已提交前缀保留；验证 **A5.1–A5.3**：同一 `CandidatePlan` 任一槽/使用点/输出预算失败零半提交，互不依赖的已提交成员在后续局部拒绝时保留成果并如实标 `Partial`，全局 `BudgetExceeded`/`Cancelled`/`ElapsedMillis` 停止后立即截断，零新 `Body`/`MethodIr` 解码且不重建整类。
- [x] 6.7 依赖 6.1–6.6，在 `crates/jarde-java/src/emit/{writer,source_map}.rs` 由单遍结构化 `Emitter` 写游标直接交付绑定完整类文本 BLAKE3 摘要的 `ClassSourceMap`；验证 **A5.4**：UTF-8 byte 半开区间 `[start, end)` 与单遍 `OutputBytes` 计费精确匹配，`MetadataOrigin`、`MethodBciOrigin` 与多物理主体 `DerivedOrigin` 可回溯，重复代码片段、多层缩进、非 ASCII 与 4 字节非 BMP 增补字符绝不串坐标（严禁在最终字符串上用子串搜索反推区间），缺口与映射预算截断显式，开关可选 `SourceMap` 不改变正文半个字节。
- [x] 6.8 依赖 6.6–6.7，在 `fuzz/` 增加到达 `recover_class` 类级投影通道的有界变异与随机停止探针；验证 **A5.3–A5.4**：单列实际进入类级投影阶段的输入数，零 panic、零冲突半提交、零越界 UTF-8 区间、零变异目标执行、零越预算、零假 `Complete`。
- [x] 6.9 依赖 6.1–6.8，执行 S5 两问题族组合矩阵、独立保留集（holdout）、固定真实包完整类重编/行为/10 轮 `--release` 资源对照并完成 D14 类级架构与 `E7` 收口（落盘 [verification-s5.md](verification-s5.md)）；验证 **A5.1–A5.4**：完整类净恢复收益、初始化/异常行为和整类来源成立，相同环境下 `recover_method`/`recover_all`/`class_source` 决定一致，`jarde-java` 关闭 `generic_types`/`member_capture`/`metadata_literal` 三个隐藏模块并收窄 69 项 `#[doc(hidden)] pub` 为 `pub(crate)`（剩余 `generic_source_proof`/`source_proof` 跨包边界如实登记为独立 `E7.2` 债务），`tests/p2_contracts.rs` 锁死根包 `src/` 零源码拼接/零已闭模块直连及 `#[doc(hidden)] <= 158` 防回退棘轮，独立 E6 `goto` 来源债务如实分列不冒称已修；本项通过后执行纯结构重构切片 `D.1`（将 `build.rs` 拆分为 `types/locals.rs` + `method_build/{mod,cond_expr,lower,sugar/*,sites/*}`，`guard.rs` 拆分为 `region/guard/{mod,monitor,twr,finally}.rs`，保持 2 MiB 默认栈门与全部已验收报告逐字节零漂移，闭合 `E5`）。

## 7. S6 — 显式查询、解析与源码交付组合

前置：S1、S5 全部验收通过（含 A1.4–A1.6、A5.4）及 D14 `E5`/`E7` 目录边界收敛完成。**进入 `7.6` 前必须先独立完成切片 `E.0`（拆分 `src/bulk/{mod,coordinator,worker,observation}.rs`，以不可分裂 `ClassDeliveryPhase` 状态机闭合 `E2`，通过 `token`/`budget`/`sink`/`panic` 四故障门与 S0 预留 17 行 bulk 资源门）**。

- [x] 7.1 在 `src/query_pipeline.rs`（绑定于 `Engine::composite_query` 并在 `src/lib.rs` 公开重导出）声明分阶段 typed 组合请求（Stage 1 结构谓词、Stage 2 可选声明/有界派发、Stage 3 可选按需源码交付）与逐阶段预算；验证 **A6.1**：六包单向依赖不变，独立 `Engine::query` 的 `UnsupportedAnalysis` 边界不暗改，未请求 Stage 3 源码交付时不要求且零触发 `SourceTarget` 工作。
- [x] 7.2 依赖 7.1，在 `src/query_pipeline.rs` 连接 `jarde-query` 安全结构筛选与 `jarde-jvm` 声明解析/有界派发，显式保留 `Unknown`/`OpenWorld`；验证 **A6.1**：与分立执行 `query` + `resolve` 的候选及物理身份逐项一致，缺依赖或开放世界多态边界严禁伪造 `NoMatch` 或猜测唯一运行目标。
- [x] 7.3 依赖 7.2，经统一 `FactPortImpl` 接入明确选择的源码交付并复用同请求 `PreparedClass` 与 `HeaderDemandScope`；验证 **A6.1**：六阶段探针实测纯结构查询（Stage 1）`resolver=0, MethodIr=0, AST=0`，声明查询（Stage 1+2）`Region=0, AST=0`，开启源码交付仅对命中成员及有 `ReadReason` 支撑的依赖解码分析，被类级投影隐藏的 synthetic 成员仍保留原始物理引用。
- [x] 7.4 依赖 7.3，扩展 `CompositeQueryCursor` 绑定完整阶段计划、`EnvironmentIdentity`（父 roots 顺序、prefix、delegation、依赖 snapshots）、词法/投影配置、`SourceTarget` 及解析/恢复语义版本，实现一致分页与全局停止；验证 **A6.2**：篡改上述任一维度立即拒绝旧游标（`query_cursor_mismatch`），仅修改 `page_size` 跨页拼接结果与来源映射同单次无分页完全一致，全局 stop 后零新 `Body` 解码。
- [x] 7.5 依赖 7.4，在 `crates/jarde-cli/src/{main,task,export}.rs` 薄适配组合请求与游标，同步相关配置与公共报告格式版本说明；验证 **A6.2**：同配置库/CLI 的逐阶段 `coverage`、顶层 `execution`、未处理范围 `skipped` 与可靠前缀完全一致，适用 `E3` 格式版本门通过，CLI 零独立语义分叉。
- [x] 7.6 依赖 7.3–7.5 及前置独立完成的 `E.0`（`E2`）收据，执行组合交付故障门；验证 **A6.2–A6.3**：非 `Refused` 正常结束必有已投递 `Prepared`，已投递 `Prepared` 后中途停止不抹除前置 `Prepared`，`Refused` 按自身协议直达，`BulkSink` 拒绝后零后续强发事件；`token`/`budget`/`sink`/`panic` 四类故障分别独立报告，前置 `E2` 未通过则阶段不得验收，严禁在此顺手混修 `E2`。
- [x] 7.7 依赖 7.1–7.6，执行重复查询、单方法、单类、bulk、慢 sink 背压及 `FactsCache`（禁用/冷/热/容量不足驱逐）四态对照，落盘 [verification-s6.md](verification-s6.md)；验证 **A6.3**：充分预算下四态 cache 与分立参照的语义结果、物理身份和来源映射 100% 一致，紧预算下完成范围及成本差异可解释，背压、峰值保留、时间/RSS/token 取消全部通过 S0 全配置 10 轮交错门，架构文档同步。

## 8. 跨阶段收尾

前置：S0–S6 全部验收通过（含 S2b `3.4–3.5` 补齐核销），适用独立债务门（`E1`/`E2`/`E3`/`E5`/`E6`/`E7`）按声明范围关闭。

- [x] 8.1 汇总 design 所有 A0.*–A6.* 验收 ID、审计项、D14 分层守卫、任务和 `verification-s*.md` 证据索引（落盘 [verification-s6.md](verification-s6.md) §4）；验证：输入/命令/产品/完整生成源码可追溯，已验证收益、诚实拒绝/降级边界（含移除样本指纹后的诚实 `Fallback`）、未覆盖项（如现代 Java 17/21 源码恢复归 `roadmap.md` JV-C）和独立债务（如 E6 既有 `goto` 来源缺口、E7.2 根包剩余编排收口）分别列出。
- [x] 8.2 依赖 8.1，重读当时 `openspec/specs/` 全部受影响主规格后仅同步已实际验收的净行为契约 delta；验证：`MODIFIED` 段完整保留期间其他变更已合入的场景、独立查询平面与原停止合同，**严禁将任何阶段测试计数、耗时/内存收据或过程日志写入 `openspec/specs/` 主规格**，规格通过 strict 校验（`openspec validate --all --strict --no-interactive` 392/392），未经确认不提前归档。
- [x] 8.3 依赖 8.2，完成适用工程门和最终交付；验证：全工作区回归/集成/静态分层契约门（`tests/p2_contracts.rs`、`tests/p5_benchmark.rs`、`cargo fmt --all -- --check`、完整 CI `cargo clippy --workspace --all-targets --all-features --locked --offline ... -D warnings`）通过，无未测新生产依赖，执行 `cargo clean --offline` 彻底清理 Rust 构建残留，明确区分规划、实现、验收与归档（未提前归档）。
