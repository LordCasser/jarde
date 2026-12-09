# Jarde 工作交接单（Handoff）

## 1. 2026-11-30 当前基线与安全红线

### 1.1 必读入口
1. **最高工程约束**：`AGENTS.md`（第一性原理、单一所有者、禁止定长 BCI/fixture 指纹、结构化类模型、验证后清理编译残留、OpenSpec 净契约归档纪律）。
2. **已归档主线重构**：`openspec/changes/archive/2026-11-30-restructure-demand-driven-recovery/`
   - 全量 65/65 任务（`A.0`–`F.1` / `S0`–`S6` / `D.1`/`E5` / `E.0`/`E2`）已验收并同步净行为契约至 `openspec/specs/{demand-resolver,query-api,recovery-validation,java8-recovery}/spec.md`。
   - 总验收索引见 `openspec/changes/archive/2026-11-30-restructure-demand-driven-recovery/verification-s6.md`。
3. **长期路线图**：`openspec/roadmap.md`（`JV-A`–`JV-D` 与 `D13` 长尾语法项）。

### 1.2 本地环境与工具链注意事项
- **磁盘保护硬约束**：任何 `cargo check` / `cargo test` 完成后，收尾必须执行 `cargo clean --offline`，严禁遗留 `target/` 或 `fuzz/target/`。建议构建时使用 `CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`。
- **JDK 对照环境**：完整类重编与受控 JVM 对照使用 OpenJDK 23（`--release 8`）与 Corretto 1.8.0_432；注意避开 `brew openjdk@17` 的上游 `javac --release 8` flow NPE。
- **冻结行为夹具**：将每个新夹具与使用它的默认 CI 测试一同登记。有可运行基线时保留原 class 与可重编源的执行对照，当前不可编译时核对失败诊断。`run.sh` 用于手动复现。
- **测试并发注意事项**：涉及进程级 `test-support` 计数器的测试须加 `-- --test-threads=1`。
- **OpenSpec 校验**：`openspec validate --all --strict --no-interactive` 全部 **397 项**通过（Java 17 record 和动态拼接归档后）。`spec.md` 只写外部行为契约，每条 `Requirement` 正文最多 500 字符，运行证据单独归档。

---

## 2. 已完成闭环总览（截至 2026-11-30）

1. **`restructure-demand-driven-recovery`（已归档，65/65）**：
   - `A.0`–`A.2`（`S5-6.2` 泛型分量、`HeaderDemandScope` + `RecoveryFactPort` 统一事实供给、7 处 `guard` 样本指纹清零）；
   - `B.1`–`B.2`（`S2b` 泛型继承传播与 JLS §4.8 raw 屏障、最具体重载消费）；
   - `C.0`–`C.5`（`ClassUnit` 结构化单遍发射器与 `ClassEmitter` `OutputBytes` 计费、`ClassSourceMap`、4 类 synthetic 隐藏、成员类族/枚举/初始化屏障、类级 fuzz）；
   - `D.1`（`E5`：`guard.rs` → `region/guard/*`、`build.rs` → `types/*` + `method_build/*`，2 MiB 默认栈门 `s46_default_stack_stop` 通过）；
   - `E.0`（`E2`：`src/bulk.rs` → `src/bulk/{mod,coordinator,worker,observation}.rs`，`ClassDeliveryPhase` 帧协议状态机，`p5_benchmark` 调度白名单收窄至 `src/bulk/worker.rs`）；
   - `S6`（`7.1`–`7.7`：`src/query_pipeline.rs` 显式三阶段组合查询管线、`CompositeQueryCursor` 全维度绑定、`jarde-cli composite` 薄适配、`FactsCache` 四态等价与慢 sink 背压）；
   - `8.1`–`8.3`（净行为规格同步与归档）。
2. **`E7.2a` / `E7.2b` / `E7.2c` 与 `migrate-facade-proofs-and-hygiene-debt`（可见面收口、类级证明下沉与测试拆出）**：
   - 关闭 `jarde-java` 全部 5 个内部证明模块为 `pub(crate) mod`（`generic_source_proof`、`generic_types`、`member_capture`、`metadata_literal`、`source_proof`），由 `tests/p2_contracts.rs` 永久锁定；经 M0–M5 将类级源码模型、普查端口与四批证明通道/提交器/驱动迁入 `crates/jarde-java/src/class_unit/{driver,commit,channels,source_model}.rs` 后，`crates/jarde-java/src/` 下 `#[doc(hidden)]` 棘轮已由 `<= 113` 收紧至 **`<= 15`**（当前实测 **12 处**：`lib.rs` 1、`class_unit/source_model.rs` 2、`report.rs` 9），`src/facade.rs` 同步收薄至 ~7.8k 行（7,782 行）。
   - 拆出 `src/class_source.rs`（3 个测试模块，-38.6%）与 `src/facade.rs`（29 个测试模块，-34.4%）全部内嵌测试至 `src/{class_source,facade}/tests/`。
3. **`E6`（`goto` 溯源缺口闭合）**：
   - `crates/jarde-java/src/region.rs`（`implicit_tail_latch_origin`）：按 JVMS §6.5 允许 `try` 包裹循环尾跳转块上已由 `frame.named_catch_rows` 认领的异常边，闭合 Loop5 BCI `103` 缺口；
   - `crates/jarde-java/src/method_build/lower.rs`（`Builder::block`）：保留合并基本块内非终结直落 `goto`/`goto_w` 派生来源，闭合 Loop3 BCI `88` 缺口；
   - 两项均经冻结回归与改名/改值/位移变形重编译运行验证通过。
4. **Clippy 机械清债（CI 例外表 `29 → 6`）**：
   - 两波累计清零并从 `.github/workflows/ci.yml` 永久移除 23 项 Clippy 例外（第一波 18 项 + 第二波 `len_zero`/`manual_range_patterns`/`needless_lifetimes`/`question_mark`/`useless_conversion` 5 项），更新 `docs/clippy-debt.md`。
5. **`JV-B`（Artifact 级 `.java` 源码树与机器可读 Manifest 交付）**：
   - 新增库侧薄交付适配 `src/source_tree.rs`（`Engine::export_source_tree`、`SourceTreeRequest`、`SourceTreeManifest`、`SourceTreePathPolicy`），复用于现有 `list_class_declarations`、`list_class_candidates`、`class_source` 与 `ArtifactSnapshot::read_entry`，不新建调度器或恢复器；
   - 支持 CLASS/JAR/WAR、嵌套容器、MR-JAR、重复类（默认物理消歧不静默覆盖，亦支持严格拒冲突）、已证嵌套类折叠映射、非 BMP MUTF-8 类名、显式可选预算计费资源复制、严格路径穿越拒绝与诚实停止/I/O 失败传播；
   - `add-source-tree-delivery` 已归档（22/22），行为契约同步到 `artifact-views`。`source-tree` 的两个命名报告均独占创建，保留已有文件和已交付源码。库预算中断且主报告欠额时，命令仍退出 4。公共 Engine、CLI 和共享报告行为均经定向验证。[源码树验收](openspec/changes/archive/2026-12-05-add-source-tree-delivery/verification.md)。
6. **`2c.22` / `JV-C.2`（现代 `StringConcatFactory` 恢复）**：
   - 在 `crates/jarde-java/src/{concat.rs,report.rs,method_build/lower.rs,types/locals.rs}` 实现 `StringConcatFactory.makeConcatWithConstants` 与 `makeConcat` 到既有 `ExprKind::Concat`（`+`）的结构化证明与降低，零新增区域/表达式；严格保持 `\u{0002}`、多余引导参数、占位失配的既有 A04（`jre_lambda_bootstrap`）拒绝，不误判 lambda，不改动 `--release 8` `StringBuilder` 链，`RECOVERY_SEMANTICS` 升至 `84`；
   - 由 `tests/recover_indy_string_concat.rs`（6/6）以未改 major 的真实 `javac 23` / `--release 17` / `--release 8` 与合法 Java 11 `makeConcat` 类完成整类重编、`java -Xverify:all` 运行等价、完整 `SourceMap` BCI 覆盖、同源变形及负例/取消验证。
7. **`JV-D`（`RecoveryEvidence` 只读 Proof-Obligation 观察）**：
   - 新增 `crates/jarde-java/src/proof_obligation.rs`（`ProofObligationOutcome::{Proved, Unproved}`、`ProofObligationRecord`），在 `RecoveryEvidenceKind` 扩展第 6 类 `ProofObligations`（`"proof_obligations"`），在 commit 后 `EvidencePhase` 从既有规则计划与区域 fallback 派生只读观察，不新建 shadow SSA、不重跑证明、不改变核心正文/诊断/计费，严格遵守 D3 预算计费与截断/停止及 `BytecodeRange`/`expected_artifact` 合同；
   - `add-proof-obligation-evidence` 已归档（18/18），同步 `analysis-contracts` 主规格。选中观察时原有证据先获预算，区域观察取实际拒绝规则与 BCI。最终公开 Engine 56 项通过，另有真实 JAR 身份、精确额度及 JVM 回放对照。[证明义务验证](openspec/changes/archive/2026-12-04-add-proof-obligation-evidence/verification.md)。
8. **`JV-A`（三编译器 Profile 语义回归矩阵）**：
   - 新增 `tests/jva_compiler_profile_matrix.rs`，显式分离 `native-javac8`（Corretto `1.8.0_432`，缺工具计入 `skipped_missing_tool` 而非通过）、`modern-javac-release8`（`javac --release 8`）与 `modern-javac-native`（未改 major 的现代原生 `javac`），固定输入 digest 与编译器版本，隔离 classpath 原样重编并执行 `-Xverify:all` 运行值/异常/副作用与反射元数据对照；
   - 覆盖多参数捕获顺序与词法上下文、`<clinit>`/字段/构造委托初始化序、泛型接口/合成桥与反射签名、异常/短路/拼接副作用序、多使用点方法引用与同类多 lambda 工厂，以及显式单列的 A04 负例、JEP 181 边界与取消/证据选择门禁。
   - `add-compiler-profile-semantic-matrix` 已归档（16/16）。实际编译器、class major、Engine 平台与 JVM 分别记录，两个不可比用例保留真实输入摘要，超时和工具失败分别计数。双 JDK 正常矩阵为 13 通过、2 不可比、1 预期拒绝。[编译器矩阵验证](openspec/changes/archive/2026-12-04-add-compiler-profile-semantic-matrix/verification.md)。
9. **2026-12-02 增量（OpenSpec 补齐与 `2b.6` 收口）**：
   - 为上述 `JV-A`/`JV-B`/`JV-C.2`/`JV-D` 补建 OpenSpec change：`add-compiler-profile-semantic-matrix`（`skip_specs`，无行为规格）、`add-source-tree-delivery`（`artifact-views`）、`recover-indy-string-concat`（`java8-recovery`，单引用操作数保持 `"" + arg0`）、`add-proof-obligation-evidence`（`analysis-contracts`）；其中 `recover-indy-string-concat`、`add-proof-obligation-evidence` 与 `add-compiler-profile-semantic-matrix` 已于 2026-12-04 归档。
   - `2b.6` 完成：实际缺口是拆分闩锁 `do-while`（体含 `if`，末条语句与测试共块）的测试读取 `arraylength`/数组元素；`crates/jarde-java/src/region.rs` 单闩锁路径改用与头测、闩锁链相同的逐指令规则并删除手抄白名单，`tests/p3_latch_test_array_reads.rs` 6/6（含整类重编 + `-Xverify:all` 运行对照与变形）。
   - `2.13` 核实已由 `recover-nested-monitor-regions` 交付，移交记账。
   - `2.11`（TWR + 用户 `catch`）完成：缺口在 guard 的行所有权（`cleanup_blocks` 出边审计把清理块到用户处理器的异常边当作未解释边）；`region/guard/{mod,twr}.rs` 新增「拆分整构」读法、表序不变量并并入子句行，复用既有 `EnclosingCatch`；`tests/p3_twr_catch.rs` 4/4（含整类重编运行对照：初始化 NPE 不被捕获、close 抛被捕获、抑制异常保留）。既有拒绝未动：TWR 前有语句融合同块（`jre_guard_span`）、TWR 在循环体内（`jre_guard_resource_init`）。
   - **2026-12-08 工作区基线重测（Track 1 H1–H3）**：
     - H1 已永久删除未跟踪孤立目录 `crates/class_unit/`；H2 已在 `crates/jarde-reader/src/budget.rs` 根治有限超时 `clock_stride_remaining` 跳过漏洞（保留 `Deadline::Unlimited` 零系统调用快路径与 `OperationLedger::is_stopped()` 原子缓存，补齐 1s 有限超时休眠单测，`bulk::tests::infrastructure_drain_checks_the_original_elapsed_deadline_before_callbacks` 恢复通过）。
     - H3 全工作区基线（`--offline --workspace --all-features --locked --no-fail-fast`，501 套件 / 5,151 个运行项，160 忽略）初测 5,132 通过、19 失败（分布于 14 个目标；6 个 crate 的 `--lib`/`--bins`/`--examples` 全部 0 失败：1,773/1,773）。
     - 已清零 12 个目标（17 项失败）：修复 4 项有界回归（`src/facade.rs` 接回 `owns_declaration` 现代 `REF_invokeVirtual` 伴生匹配、阻断共享直接调用方与已丢弃伴生别名泄漏、接回 `ClassSourceMap::projected_method_body_gap`；`crates/jarde-java/src/method_build/source_local_snapshot.rs` 拒绝 `SlotEvidence::Split` 防止未声明变量），并更新 8 个已由后续恢复能力取代的测试断言及 `cf12`/`p5_bulk_corpus` 观测计费基线。
     - **2026-12-09 剩余 2 项独立子系统失败已全部清零（基线 0 失败）**：
       1. `tests/s2b_raw_generic_inheritance.rs::raw_middle_erases_the_generic_ancestry_behind_it`：`crates/jarde-java/src/generic_types.rs`（`declared_method_declaration`）与 `crates/jarde-java/src/generic_source_proof.rs`（`format_generic_constructor_header`）支持对带 `Signature` 的顶层普通类构造器拼写声明头，并在 `src/facade.rs`（`project_declared_method_bodies`）解除 `<init> && signature` 一刀切跳过（仅排除接口/注解/枚举），使 `Anchor(String, List<String>)` / `Pivot(String, List<String>)` 在头体一致下消费 `super(arg1)` 并通过 `javac --release 8` 整类重编与 `-Xverify:all` 运行等价验证。
       2. `crates/jarde-java/tests/p3_prefixed_exceptional_retry_loops.rs::supplemental_pure_latch_bridges_keep_every_physical_source_origin`：`crates/jarde-java/src/region.rs`（`continue_inner_join_arm` + `region_transfers_out`）对目标为外层/内层 `loop_targets.break_target` 且末区域所有路径已显式终止（`break`/`continue`/`return`/`throw`）的臂放行，不再误拒纯闩锁桥接型前缀异常重试循环中的 `Try` 臂（`PrefixRetryAlpha`/`RetryPrefixBeta` 8 个变体全过，未回退非终止区域反例）。

---

## 3. 剩余待推进路线（按优先级拆独立闭环）

1. **`JV-C`（现代 Java 源码恢复子集）**：
   - `2c.22` / `JV-C.2`（`StringConcatFactory`）已归档（18/18），`java8-recovery` 主规格已同步。公共验证覆盖对象转换与后续求值顺序、常量与一元缓存的引用身份、200 参数槽边界及 Java 8 旧链。[动态拼接验证](openspec/changes/archive/2026-12-04-recover-indy-string-concat/verification.md)。
   - Java 21 双基本类型数组模式已归档。两个不同数组描述符各保留独立类型绑定和结果，未匹配走默认，null 保留原异常。四个正例均经双 JDK 整类重编执行和物理来源核对。独立 `case null` 已归档，支持 null 分支位于类型分支之前或之后，三个结果、绑定和物理来源均经双 JDK 对照。共享目标和未证 restart 保持回退。[双数组验收](openspec/changes/archive/2026-12-06-recover-java21-primitive-array-switch-pair/verification.md) [显式 null 验收](openspec/changes/archive/2026-12-06-recover-java21-explicit-null-type-switch/verification.md)
   - Java 21 单 `String.isEmpty()` 守卫已归档。两个正例在 JDK 23、25、27 上整类重编执行，与原始结果及 null 异常一致。将 restart 改为 2 的合法反例保留拒绝，旧版本产物绑定无法附加新证明。源码作用域和同包跨单元遮蔽的边界见[单守卫验收](openspec/changes/archive/2026-12-07-recover-java21-single-guard-type-switch/verification.md)。
   - Java 17 [默认 record](openspec/changes/archive/2026-12-04-recover-simple-java17-records/verification.md) 已归档（11/11）。公开 Engine 和整类 JVM 对照覆盖零组件、双槽参数及默认对象方法的引导绑定，主契约已同步到 `java17-record-source`。[同包 final 直接子类的 sealed 声明](openspec/changes/archive/2026-12-04-present-proved-java17-sealed-class/verification.md) 已归档，包含合法包名、名单顺序、物理绑定拒绝及整类族 JVM 对照。[常量臂整数 switch 表达式](openspec/changes/archive/2026-12-04-recover-java17-integer-switch-expressions/verification.md)、[已证 instanceof 类型绑定](openspec/changes/archive/2026-12-03-recover-proved-instanceof-bindings/verification.md) 和 [Java 21 单类型臂 pattern switch](openspec/changes/archive/2026-12-03-recover-java21-single-type-switch/verification.md) 已验收并归档。[同类私有实例 lambda 伴生](openspec/changes/archive/2026-12-06-recover-modern-private-lambda-helpers/verification.md) 已归档，JDK 25 与原生 javac 8 的矩阵现为 15 通过、1 预期拒绝。需要跨 nestmate 证明的用法仍保守呈现。
2. **剩余技术债增量收敛**：
   - `.github/workflows/ci.yml` 全部 6 项全局 Clippy `-A` 豁免已随 `migrate-facade-proofs-and-hygiene-debt`（Track 3 C1–C4）清零（CI 全局例外表 **6 → 0**，裸 `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` 生效，详见 `docs/clippy-debt.md`）；历史基线遗留的局部 `#[allow(clippy::...)]` 属性后续按所属模块独立收敛；
   - `crates/jarde-java/src/` `#[doc(hidden)]` 已从历史 102+ 处收敛至 **12 处**（`tests/p2_contracts.rs` 棘轮 `<= 15`），`src/facade.rs` 已通过 `crates/jarde-java/src/class_unit/{driver,commit,channels}` 收薄至 ~7.8k 行（单一 `impl Engine` 门面 + 请求编排/适配器，剩余 `#[cfg(test)]` 辅助与端口胶水可后续按需继续清理）；
   - 平坦具名 `try/catch` 的已证正常完成 `goto` 有派生文本锚点，覆盖从同一原始块的直线前缀进入保护范围的形状。多原始块融合的前跳仍须遵守现有边界。[无前缀验收](openspec/changes/archive/2026-12-06-preserve-named-try-normal-exit-origin/verification.md) [同块前缀验收](openspec/changes/archive/2026-12-06-preserve-named-try-exit-after-straight-lead/verification.md)
   - 普通具名 handler 的两臂独占终结返回时，返回已在原 `catch` 内恢复并保留物理来源。一般多块续接及共享写回仍有覆盖缺口。[终结返回验收](openspec/changes/archive/2026-12-06-recover-named-handler-terminal-joins/verification.md)

## 4. 近期归档与验证

- `present-proved-java-structure` 已归档，19 条外部契约同步进 `java8-recovery`。978 个双种子批次中仅两批旧语料指纹失败，修订三条记录后双种子通过。现有局部组合缺口见 [结构总案验收](openspec/changes/archive/2026-12-06-present-proved-java-structure/verification.md)。
- void 循环正文与双返回循环正文的 `finally` 已分别归档。当前两组定向套件在两个种子各通过 49 项，历史四方脚本缺失支持输入的状态记于 [void 验收](openspec/changes/archive/2026-12-06-recover-void-loop-finally/verification/README.md)和[双返回验收](openspec/changes/archive/2026-12-06-recover-multi-return-loop-finally/verification/root-acceptance.md)。
- 装箱 SAM 与数组构造引用已归档。闭域类源码可呈现直接返回、局部声明初始器、同一已证局部的后续赋值及保留重载转换的直接静态实参。整类双编译器 JVM 对照、两个 CI 种子的定向回归及物理 helper 保留边界已验收。[最终验收](openspec/changes/archive/2026-12-06-recover-boxed-sam-adaptations/verification-2.3d.2b.md)

- 异常局部作用域和具名 `try` 前缀绑定已归档。前者通过双编译器整类重放与三组显式 JVM 对照，后者通过原语料和双编译器变体的独立整类重放。局部声明与具名 handler 的契约已同步到 `java8-recovery`。[异常作用域验收](openspec/changes/archive/2026-12-06-preserve-local-scope-across-exception-regions/verification.md) [try 前缀验收](openspec/changes/archive/2026-12-06-preserve-try-prefix-value-bindings/verification.md)

### 2026-12-03 验收

- `present-proved-java-structure` 5.2 已验收（65/65）。结构化多语句 helper 可在类源码的 lambda 箭头块中呈现。保留的 helper 及其已证普通调用使用一致别名，开放域单 `.class` 可退回别名转发。正反例及行为对照见 [5.2 验证](openspec/changes/archive/2026-12-06-present-proved-java-structure/verification-5.2.md)。冻结 `lambda-body-inline` 的 `main` 仍有独立的恢复缺口。
- Java 8 的参数限定符与分配限定符 null 检查已分别归档并同步到 `java8-recovery`。两个定向套件复跑 13 项全过。真 javac 8 与 javac 23 `--release 8` 的 `N1` 双输入已有原 class、JADX 1.5.6 和 Jarde 运行对照。[getClass 验证](openspec/changes/archive/2026-12-05-recover-javac8-getclass-null-check-idiom/verification.md)
- `preserve-region-fallback-instruction-origins` 已验收并归档（5/5）。普通、融合、`jsr` 克隆、不可达、部分解码及两个来源预算阶段均有公开回归。见 [Region 来源验证](openspec/changes/archive/2026-12-03-preserve-region-fallback-instruction-origins/verification.md)。
- `recover-twr-javac8-close-sequence` 已验收并归档（6/6）。两份仅含单资源用法的完整类均通过公开恢复、双 JDK 重编和 JVM 行为对照；收窄异常行的两种输入均保留拒绝，合法 catch-all 仍恢复。1,912 个类完成语料差分；关闭旧读法的隔离对照仅在冻结真 javac 8 的 `TR` 上有差异。冻结混合类的 `two()` 仍保守拒绝。见 [TWR 验收](openspec/changes/archive/2026-12-03-recover-twr-javac8-close-sequence/verification-root-current.md)。
- `recover-proved-instanceof-bindings` 已验收并归档（3/3）。规格明确 `Object` 参数入口值及成功臂的证明范围。新增静态 `String` 参数回归，证实同形字节码仍保留普通 `instanceof`，并独立通过完整类 JVM 对照。见 [instanceof 验收](openspec/changes/archive/2026-12-03-recover-proved-instanceof-bindings/verification.md)。
