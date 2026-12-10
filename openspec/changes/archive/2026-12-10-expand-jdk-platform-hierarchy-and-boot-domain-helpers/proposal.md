## Why

在真实 JAR 端到端分析中（例如将 `new java.io.StringReader(s)` 传入 `java.io.Reader` 参数的常见方法），存在两类制约 `jarde` 在 `plain-jar` 与 `reverse-engine` worker 场景下实用性的核心缺口：

1. **常见标准 JDK 核心类直接父类型表覆盖不足**：`crates/jarde-java/src/assignability.rs` 中的 `JAVA8_DIRECT_PARENTS` 与 `JAVA23_DIRECT_PARENTS` 目前仅收录了以 `Throwable` 为主的部分类型，缺少 `java/io/StringReader -> java/io/Reader` 等标准 `java/io`、`java/lang`、`java/math`、`java/nio`、`java/util`、`java/util/concurrent`、`java/net`、`java/time` 及闭合公共父接口层次，导致在无外部 JDK 头的 `plain-jar` 模式下，极简单的方法也会因标准 JDK 子类型判定 `Missing` 而降级 `@bytecode`。
2. **显式挂载 JDK boot domain 门槛过高且与 `Ergonomic` 闭合同包守卫待对齐**：当 `reverse-engine` worker 或 CLI 调用方希望显式传入本机 JDK `rt.jar` 或 `jmods/*.jmod` 以获得完整平台类头解析时，必须手拼冗长的 `EnvironmentPolicy::ExplicitDomains` 与 `LoadRoot::Container` 结构；同时，在引入显式 `boot` 父域后，`class_source_with_style`、`source-tree` 与 `focus` 三处 `Ergonomic` 入口的闭合同包作用域守卫需统一收紧为仅 `PlainJar`，并顺手修复 `strip_meta_inf_versions_prefix` 对无类名 `META-INF/versions/17/.class` 退回原路径的 1 行边界。

## What Changes

- **基于实机 JDK 类文件核验扩充 `platform_parents` 直接父类型表（`jarde-java`）**：
  - 逐条核对本机已固定 JDK（Corretto 1.8.0_432 `rt.jar` 对应 `JAVA8_DIRECT_PARENTS`，OpenJDK 23.0.1 `jmods/*.jmod` 对应 `JAVA23_DIRECT_PARENTS`），在 `crates/jarde-java/src/assignability.rs` 中补充上述标准核心包及其闭合公共父接口（含 `java/lang/reflect/{AnnotatedElement,GenericDeclaration,Type}`、`java/time/chrono/ChronoPeriod` 与 JDK 23 `java/lang/invoke/{TypeDescriptor,TypeDescriptor$OfField}`）的精确直接父类与直接接口行；
  - 强制递增 `RECOVERY_SEMANTICS`（`crates/jarde-java/src/artifact.rs`，`101 -> 102`），按既有演进先例同步更新 3 处原以表外标准 JDK 子类型（`ConcurrentHashMap`/`IdentityHashMap`、`BigInteger`、`AtomicInteger`）作负例的测试并保留真正表外负例对照；
  - 严格保持既有版本门控（`8` / `23` 分表独立核验），不触动 `intrinsic_reference_assignable` 的 release-8 静态底线，且仅在环境证明干净缺失与闭合搜索后生效。
- **显式声明式 JDK Boot-Domain 构造辅助、CLI 全覆盖与闭合守卫（`jarde-reader`、`jarde`、`jarde-cli`）**：
  - 在 `crates/jarde-reader/src/view.rs` 统一 `ROOT_CONTAINER` 常量并为 `LoadRoot` 增加纯声明式构造器 `LoadRoot::jar_root(snapshot)`（空前缀）与 `LoadRoot::jmod_classes(snapshot)`（`"classes/"` 前缀）；
  - 在 `src/facade.rs` 的 `EnvironmentRequest` 增加 `BOOT_LOADER_ID` 与纯声明式转换方法 `with_boot_domain(self, boot_roots: Vec<LoadRoot>) -> Result<Self>`，将 `SingleClass` / `PlainJar` / `ExplicitClasspath` 转换为带 `boot` 父域（`parent_loader: Some(LoaderId("boot"))`、`DelegationPolicy::ParentFirst`、`RuntimeUncertainty::None`）的 `EnvironmentPolicy::ExplicitDomains`，绝不探测文件系统或 `JAVA_HOME`；
  - 在 `crates/jarde-cli/src/task.rs` 的 `EnvironmentArgs` 增加互斥可重复显式参数 `--boot-jar <PATH>` 与 `--boot-jmod <PATH>`，统一接入全部 6 个拥有 `EnvironmentArgs` 的子命令（`recover`、`class-source`、`composite`、`source-tree`、`focus`、`export`；`composite` 在 `!needs_env` 时显式拒绝；仅在显式指定 `--boot-*` 时通过 `crates/jarde-cli/src/export.rs` 复用唯一有界保留存储避免无缓存重扫引导归档中央目录，默认无参数路径保持零缓存、100% 遵守 `tests/p5_benchmark.rs` 守卫）；
  - 统一收紧 `class_source_with_style(Ergonomic)`、`source_tree` 与 `focus` 三处入口的闭合同包导入作用域守卫为仅 `EnvironmentPolicy::PlainJar`（单快照 `SnapshotAll` 且目录完整），并修复 `strip_meta_inf_versions_prefix` 对无类名 `META-INF/versions/17/.class` 返回 `None` 的边界。

## Non-Goals

- 不自动探测 `JAVA_HOME`、不自动读取宿主机文件系统、不自动下载 JDK 或依赖包。
- 不修改 `intrinsic_reference_assignable` 的 release-8 静态底线门控，也不向未固定类文件的中间 JDK 版本（如 11/17/21）臆测合成平台表。
- 不改变 `jarde-jvm` 中 `validate_domain_roots` 的现有契约（kind 校验由显式构造调用方与 CLI 在构建前执行）。
- 不在本次变更中处理多局部跨循环 fallback 恢复或参数化父类继承成员证明（归属后续独立反编译演进）。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java8-recovery`: 在既有 `PlatformContract` 缺失后门控下，扩充经实机 JDK 类文件核验的标准核心平台直接父类型表，覆盖常见标准核心包及其闭合公共父接口。
- `demand-resolver`: 新增显式、纯声明式的 JDK boot-domain 与 `LoadRoot`（JAR / JMOD）构造辅助及 CLI 显式参数，严守零隐式宿主探测，并统一收紧非 `PlainJar` 下的 `Ergonomic` 闭合同包作用域守卫。

## Impact

- `crates/jarde-java/src/assignability.rs`、`crates/jarde-java/src/artifact.rs`（`RECOVERY_SEMANTICS` `101 -> 102`）
- `crates/jarde-reader/src/view.rs`、`crates/jarde-reader/src/artifact.rs`、`crates/jarde-reader/src/lib.rs`
- `src/facade.rs`、`src/source_tree.rs`、`src/focus/session.rs`
- `crates/jarde-cli/src/task.rs`、`crates/jarde-cli/src/export.rs`
- 既有负例测试显式演进更新：`tests/p3_platform_collection_widening.rs`（`L319-365`）、`tests/recover_platform_implementer_argument_widening.rs`（`L356, 539-553`）、`tests/recover_boxed_number_widening.rs`（`L282-291, 360-383`），以及新增单测、合成 JAR/JMOD 与实机 JDK 端到端回归测试。
