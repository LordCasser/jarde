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
- **测试并发注意事项**：涉及进程级 `test-support` 计数器的测试须加 `-- --test-threads=1`。
- **OpenSpec 校验**：`openspec validate --all --strict --no-interactive` 当前 **391/391** 全绿；`spec.md` 只写外部行为契约（单条 `Requirement <= 500` 字符，零计数/耗时/收据）。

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
2. **`E7.2a` / `E7.2b` / `E7.2c`（可见面收口与测试拆出）**：
   - 关闭 `jarde-java` 全部 5 个内部证明模块为 `pub(crate) mod`（`generic_source_proof`、`generic_types`、`member_capture`、`metadata_literal`、`source_proof`），由 `tests/p2_contracts.rs` 永久锁定；`crates/jarde-java/src/` 下 `#[doc(hidden)]` 棘轮收紧至 **`<= 113`**。
   - 拆出 `src/class_source.rs`（3 个测试模块，-38.6%）与 `src/facade.rs`（29 个测试模块，-34.4%）全部内嵌测试至 `src/{class_source,facade}/tests/`。
3. **`E6`（`goto` 溯源缺口闭合）**：
   - `crates/jarde-java/src/region.rs`（`implicit_tail_latch_origin`）：按 JVMS §6.5 允许 `try` 包裹循环尾跳转块上已由 `frame.named_catch_rows` 认领的异常边，闭合 Loop5 BCI `103` 缺口；
   - `crates/jarde-java/src/method_build/lower.rs`（`Builder::block`）：保留合并基本块内非终结直落 `goto`/`goto_w` 派生来源，闭合 Loop3 BCI `88` 缺口；
   - 两项均经冻结回归与改名/改值/位移变形重编译运行验证通过。
4. **Clippy 机械清债（CI 例外表 `29 → 11`）**：
   - 清零并从 `.github/workflows/ci.yml` 永久移除 18 项 Clippy 例外，更新 `docs/clippy-debt.md`。
5. **`JV-B`（Artifact 级 `.java` 源码树与机器可读 Manifest 交付）**：
   - 新增库侧薄交付适配 `src/source_tree.rs`（`Engine::export_source_tree`、`SourceTreeRequest`、`SourceTreeManifest`、`SourceTreePathPolicy`），复用于现有 `list_class_declarations`、`list_class_candidates`、`class_source` 与 `ArtifactSnapshot::read_entry`，不新建调度器或恢复器；
   - 支持 CLASS/JAR/WAR、嵌套容器、MR-JAR、重复类（默认物理消歧不静默覆盖，亦支持严格拒冲突）、已证嵌套类折叠映射、非 BMP MUTF-8 类名、显式可选预算计费资源复制、严格路径穿越拒绝与诚实停止/I/O 失败传播；
   - 新增薄 CLI 命令 `jarde-cli source-tree` 与 JSON `Operation::SourceTree`，由 `tests/jvb_source_tree_delivery.rs` 与 `crates/jarde-cli/tests/source_tree_cli.rs` 验证通过。

---

## 3. 剩余待推进路线（按优先级拆独立闭环）

1. **`JV-A`（Compiler Profile 语义回归扩展）**：将 native javac8 与现代 javac `--release 8` 隔离重编对照系统化纳入现有回归，覆盖同 helper 多使用点、捕获顺序与反射签名。
2. **`JV-C`（现代 Java 源码恢复子集）**：
   - 先做 `StringConcatFactory.makeConcatWithConstants` / `makeConcat`（对应 `present-proved-java-structure` 2c.22，不依赖 record/sealed）；
   - 随后依次推进 `record` / `sealed` 声明、switch expression、Java 21 pattern 子集（须真实 Java 17/21 产物与版本门验收）。
3. **`JV-D`（Proof-Obligation 观察）**：在现有 `RecoveryEvidence` / `RuleDetails` 预算合同上补充只读证明观察，不重跑证明、不改变核心计费与正文。
4. **剩余技术债增量收敛**：
   - `.github/workflows/ci.yml` 剩余 11 项 Clippy 例外（高密度/结构项：`too_many_arguments`、`needless_borrow`、`type_complexity`、`collapsible_if`、`cloned_ref_to_slice_refs`、`len_zero`、`useless_conversion`、`large_enum_variant`、`question_mark`、`needless_lifetimes`、`manual_range_patterns`）；
   - `crates/jarde-java/src/report.rs` 剩余 102 处 `#[doc(hidden)]` 收窄与 `src/facade.rs` 生产逻辑按职责拆分；
   - `openspec/changes/present-proved-java-structure/tasks.md` 剩余 9 项 Java 8 边角语法（`2b.6`、`2c.22`、`2.13`、`2.11`、`2.16b`、`2c.30`、`3.1`、`3.2`、`5.2`）。
