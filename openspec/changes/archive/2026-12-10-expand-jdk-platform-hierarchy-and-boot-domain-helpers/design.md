## Context

在真实 JAR 端到端评估与面向 `reverse-engine` 的接入准备中，发现两项与 JDK 平台类层次及显式 boot domain 相关的实用缺口：

1. **核心 JDK 直接父类型表覆盖不足（`crates/jarde-java/src/assignability.rs`）**：
   - `platform_parents(java_release, name)`（`L3315`）在 `source_proof.rs:6108, 7383` 仅在环境证明类型干净缺失（`DependencyResult::Missing`）且 `platform_search_is_closed` 后被查询；
   - 当前 `JAVA8_DIRECT_PARENTS`（`L1671`，199 项，来自 Corretto 1.8.0_432 `rt.jar`）与 `JAVA23_DIRECT_PARENTS`（`L2460`，204 项，来自 OpenJDK 23.0.1 `jmods`）缺少 `java/io/StringReader -> java/io/Reader`、`java/io/Writer`/`OutputStream` 家族、`java/util` 集合实现、`java/nio`、`java/util/concurrent`、`java/net` 与 `java/time` 常见核心类，导致诸如 `gson-2.13.2.jar` 中仅 6 条指令的 `JsonParser.parseString(String)` 在默认 `PlainJar` 下因 `StringReader <: Reader` 判定 `Missing` 而降级 `@bytecode`。
2. **显式 JDK boot-domain 构造、CLI 预算保留与 `Ergonomic` 闭合守卫一致性**：
   - `jarde-reader` 的 `ArtifactSnapshot::open` 已原生支持非 ZIP64 的 `.jmod` 归档（`rawzip 0.5.1` 自动将 4 字节 `JM\x01\x00` 前导头作为 `base_offset = 4` 叠加到目录与局部头偏移），已实证可直接打开 OpenJDK 23 `java.base.jmod`（19.66 MiB / 7,645 条目）并读取 `classes/java/io/StringReader.class`；
   - 在 `ParentFirst` 委派下，每次不同类名解析都会先查 `boot` 域；若无有界 `FactsCache` 保留，每次查询都会重解析全部 7,645 条（`java.base.jmod`）或 20,402 条（Corretto 8 `rt.jar`，实测 63.16 MiB）中央目录，只需数次查找即击穿默认 `archive_entries = 65,536` 上限；同时 `tests/p5_benchmark.rs:3550-3649` 严格要求 `facts_cache` 仅出现在 7 个白名单文件且生产构造 `FactsCache::current` 唯一归属 `crates/jarde-cli/src/export.rs`（`BULK_ADAPTER`）；
   - 此外，Change B Code Review 指出：`src/facade.rs:2694-2698`、`src/source_tree.rs:340-355, 1141-1146` 与 `src/focus/session.rs:2472-2530` 三处 `Ergonomic` 入口的闭合同包作用域守卫需统一收紧为仅 `EnvironmentPolicy::PlainJar`，且 `src/facade.rs:5845` 的 `strip_meta_inf_versions_prefix` 需修复空后缀退回原路径的 1 行边界。

## Goals / Non-Goals

**Goals:**
- 基于本机真实 Corretto 1.8.0_432 `rt.jar`（SHA-256 `b27515a6...`）与 OpenJDK 23.0.1 `jmods/*.jmod` 离线提取并核验，扩充 `JAVA8_DIRECT_PARENTS` 与 `JAVA23_DIRECT_PARENTS`（全表闭合到 `java/lang/Object`、严格字典序、无环、零 `sun/`/`com/sun/`/`jdk/` 私有包），强制递增 `RECOVERY_SEMANTICS`（`101 -> 102`）并同步演进 3 处既有负例测试。
- 提供纯声明式、零隐式宿主探测的 `LoadRoot::{jar_root, jmod_classes}`、`EnvironmentRequest::with_boot_domain` 与覆盖全部 6 个拥有 `EnvironmentArgs` 的 CLI 子命令（`recover`、`class-source`、`composite`、`source-tree`、`focus`、`export`）的 `--boot-jar` / `--boot-jmod` 参数，并在显式使用 `--boot-*` 时经 `export.rs` 唯一构造点挂载有界保留存储（默认无参数路径保持 100% 零缓存）。
- 统一对齐 `class_source_with_style`、`source_tree` 与 `focus` 三处 `Ergonomic` 闭合同包作用域守卫为仅 `PlainJar`，并修复 `strip_meta_inf_versions_prefix` 边界。

**Non-Goals:**
- 不自动发现 `JAVA_HOME` 或隐式加载任何未由调用方显式传入的宿主机文件。
- 不更改 `intrinsic_reference_assignable` 的 `java_release != 8` 静态底线门控（保持 `the_canonical_floor_answers_release_8_only` 不变），也不为未固定类文件的中间 JDK 版本（11/17/21）合成猜测表。
- 不修改 `jarde-jvm` 中 `validate_domain_roots` 的现有契约（kind 校验由调用方与 CLI 显式前置把关）。
- 不修改 `jarde-reader` 的 ZIP 解码逻辑。

## Decisions

### Decision 1: 实机类文件核验扩充 `JAVA8_DIRECT_PARENTS` 与 `JAVA23_DIRECT_PARENTS`（C1）

1. **提取、闭合与深度边界**：
   - 使用一次性离线脚本（置于 scratch 目录，不提交仓库）从本机 Corretto 1.8.0_432 `jre/lib/rt.jar` 与 OpenJDK 23.0.1 `jmods/*.jmod` 精确提取每个目标类文件的 `super_class` 与 `interfaces`（零手抄）；
   - 目标标准核心包清单（允许公共标准类的标准包私有直接父类如 `java/lang/AbstractStringBuilder`，严禁任何 `sun/`、`com/sun/`、`jdk/` 私有包类）：
     - `java/io`：`Reader` 家族（`Reader`, `BufferedReader`, `LineNumberReader`, `InputStreamReader`, `FileReader`, `FilterReader`, `PushbackReader`, `CharArrayReader`, `PipedReader`, `StringReader`）、`Writer` 家族（`Writer`, `BufferedWriter`, `OutputStreamWriter`, `FileWriter`, `FilterWriter`, `PrintWriter`, `CharArrayWriter`, `PipedWriter`, `StringWriter`）、`InputStream` 家族（`InputStream`, `ByteArrayInputStream`, `FileInputStream`, `FilterInputStream`, `BufferedInputStream`, `DataInputStream`, `PushbackInputStream`, `SequenceInputStream`, `ObjectInputStream`, `PipedInputStream`）、`OutputStream` 家族（`OutputStream`, `ByteArrayOutputStream`, `FileOutputStream`, `FilterOutputStream`, `BufferedOutputStream`, `DataOutputStream`, `PrintStream`, `ObjectOutputStream`, `PipedOutputStream`）、核心接口与文件类（`Closeable`, `Flushable`, `DataInput`, `DataOutput`, `ObjectInput`, `ObjectOutput`, `ObjectStreamConstants`, `Externalizable`, `Serializable`, `File`, `RandomAccessFile`）；
     - `java/lang`：`Object` (`&[]`), `Appendable`, `AutoCloseable`, `CharSequence`, `Cloneable`, `Comparable`, `Iterable`, `Readable`, `Runnable`, `AbstractStringBuilder`, `String`, `StringBuffer`, `StringBuilder`, `Number`, `Boolean`, `Byte`, `Character`, `Short`, `Integer`, `Long`, `Float`, `Double`, `Enum`, `Thread`, `Class`；
     - `java/math`：`BigDecimal`, `BigInteger`；
     - `java/nio`：`Buffer`, `ByteBuffer`, `CharBuffer`, `ShortBuffer`, `IntBuffer`, `LongBuffer`, `FloatBuffer`, `DoubleBuffer`, `MappedByteBuffer`, `channels/{Channel,InterruptibleChannel,ReadableByteChannel,WritableByteChannel,ByteChannel,SeekableByteChannel,GatheringByteChannel,ScatteringByteChannel,FileChannel,spi/AbstractInterruptibleChannel}`, `file/{Path,Watchable}`；
     - `java/util`：`Collection`, `List`, `AbstractCollection`, `AbstractList`, `AbstractSequentialList`, `ArrayList`, `LinkedList`, `Vector`, `Stack`, `Set`, `AbstractSet`, `HashSet`, `LinkedHashSet`, `TreeSet`, `EnumSet`, `SortedSet`, `NavigableSet`, `Map`, `AbstractMap`, `HashMap`, `LinkedHashMap`, `TreeMap`, `IdentityHashMap`, `WeakHashMap`, `EnumMap`, `SortedMap`, `NavigableMap`, `Dictionary`, `Hashtable`, `Properties`, `Queue`, `AbstractQueue`, `Deque`, `ArrayDeque`, `PriorityQueue`, `Iterator`, `ListIterator`, `Enumeration`, `Comparator`, `RandomAccess`, `EventListener`, `Optional`（JDK 23 精确包含 `SequencedCollection`/`SequencedSet`/`SequencedMap` 及其真实父接口链）；
     - `java/util/concurrent`：`Callable`, `Future`, `RunnableFuture`, `RunnableScheduledFuture`, `ScheduledFuture`, `CompletableFuture`, `CompletionStage`, `FutureTask`, `Delayed`, `ConcurrentMap`, `ConcurrentNavigableMap`, `ConcurrentHashMap`, `ConcurrentSkipListMap`, `ConcurrentSkipListSet`, `CopyOnWriteArrayList`, `CopyOnWriteArraySet`, `BlockingQueue`, `BlockingDeque`, `LinkedBlockingQueue`, `ArrayBlockingQueue`, `ConcurrentLinkedQueue`, `ConcurrentLinkedDeque`, `Executor`, `ExecutorService`, `AbstractExecutorService`, `ThreadPoolExecutor`, `ScheduledExecutorService`, `ScheduledThreadPoolExecutor`, `ForkJoinPool`, `locks/{Lock,ReentrantLock,ReadWriteLock,ReentrantReadWriteLock}`, `atomic/{AtomicInteger,AtomicLong,AtomicBoolean,AtomicReference}`；
     - `java/net` & `java/time`：`URI`, `URL`, `InetAddress`, `Inet4Address`, `Inet6Address`, `Socket`, `ServerSocket`, `URLConnection`, `HttpURLConnection`, `time/{Instant,LocalDate,LocalTime,LocalDateTime,ZonedDateTime,OffsetDateTime,OffsetTime,Duration,Period,ZoneId,ZoneOffset}`, `time/temporal/{Temporal,TemporalAccessor,TemporalAdjuster,TemporalAmount}`, `time/chrono/{ChronoLocalDate,ChronoLocalDateTime,ChronoZonedDateTime}`；
     - **传递闭包必需的 4（JDK 8）/ 6（JDK 23）个公共标准父接口**：
       - JDK 8 & JDK 23：`java/lang/reflect/AnnotatedElement`、`java/lang/reflect/GenericDeclaration`、`java/lang/reflect/Type`、`java/time/chrono/ChronoPeriod`；
       - JDK 23 另增：`java/lang/invoke/TypeDescriptor`、`java/lang/invoke/TypeDescriptor$OfField`（与既有 `java/lang/constant/{Constable,ConstantDesc}` 一起闭合 `java/lang/Class`）。
   - **最大图深度实测边界**：扩充后两表最长路径深度均为 **`7`**（`FileChannel -> ... -> Object`；JDK 23 含 `ConcurrentSkipListSet`/`TreeSet`/`Stack`/`LinkedList`），严格小于 `SNAPSHOT_HIERARCHY_WALK_DEPTH = 8`（`crates/jarde-java/src/source_proof.rs:5967`），全表所有多跳查询均可在不触顶的前提下无损到达 `java/lang/Object`（已紧贴上限 `7/8`，后续再扩深层次链前需先审视该常量）。
2. **强制语义版本递增与 3 处既有负例测试演进**：
   - 强制递增 `RECOVERY_SEMANTICS`（`crates/jarde-java/src/artifact.rs:162`，`101 -> 102`）并补充对应版本注释（确保旧 `ArtifactBinding` 与 `CompositeQueryCursor` 不会错误复用旧恢复结果）。
   - 按仓库既有先例（`p3_platform_collection_widening.rs:322-326` 的 `EnumSet` 与 `recover_boxed_number_widening.rs:357-382` 的 `BigDecimal` 迁移模式），显式更新 3 处以新纳入标准 JDK 子类型充当旧表外负例的既有测试，同时保持真正表外负例覆盖不弱化：
     1. `tests/p3_platform_collection_widening.rs:319-365`：`ConcurrentHashMap -> Map` 与 `IdentityHashMap -> Map` 迁出拒绝集合转为正常恢复断言（`CWN` 中仍有 `java.util.Date` 与用户子类等表外负例保持拒绝，计数相应由 `6` 调为 `4`）；
     2. `tests/recover_platform_implementer_argument_widening.rs:356, 539-553`：`COX.big`（`BigInteger -> Comparable`）转为正常证明恢复，并同步断言一个真正表外标准 JDK 类（如 `java/util/UUID -> Comparable`）仍保持 `Missing` 拒绝；
     3. `tests/recover_boxed_number_widening.rs:282-291, 360-383`：`BNX.main`（`AtomicInteger -> Number`）转为正常证明恢复，并同步断言一个真正表外 `Number` 子类（如 `java/util/concurrent/atomic/DoubleAdder -> Number`）仍保持 `Missing` 拒绝。
3. **结构不变量单测**：断言两表严格字典序、零重复键、全部引用父节点表内闭合到 `java/lang/Object` (`&[]`)、全图无环（DAG）、零 `sun/`/`com/sun/`/`jdk/` 前缀、以及 Java 8 vs Java 23 版本差异隔离（如 `SequencedCollection`、`TypeDescriptor$OfField`）。

### Decision 2: 声明式 `LoadRoot`、`EnvironmentRequest::with_boot_domain` 与 CLI 完整接线（C2）

1. **`ROOT_CONTAINER` 单一权威与 `LoadRoot` 构造器（`crates/jarde-reader/src/view.rs`）**：
   - 在 `crates/jarde-reader/src/view.rs` 公开 `pub const ROOT_CONTAINER: &str = "root";`（由 `jarde-reader/src/lib.rs` 再导出，`src/facade.rs` 统一复用此常量，消除多处散落 `"root"` 字面量）；
   - 新增 `LoadRoot::jar_root(snapshot: SnapshotId) -> Self`（根容器空前缀 `ArchiveNameBytes(Vec::new())`）与 `LoadRoot::jmod_classes(snapshot: SnapshotId) -> Self`（根容器 `"classes/"` 前缀 `ArchiveNameBytes(b"classes/".to_vec())`）；`src/facade.rs:7311-7318` 的 `PlainJar` 同步复用 `LoadRoot::jar_root`。
2. **`EnvironmentRequest::with_boot_domain`（`src/facade.rs`）**：
   - 公开 `pub const BOOT_LOADER_ID: &str = "boot";`；
   - `pub fn with_boot_domain(self, boot_roots: Vec<LoadRoot>) -> Result<Self>`：
     - 校验 1：`boot_roots.is_empty()` → `Error::invalid_input("boot_domain_empty_roots", ...)`；
     - 校验 2：`self.loader.0 == BOOT_LOADER_ID` → `Error::invalid_input("boot_domain_loader_collision", ...)`；
     - 校验 3：按 `self.policy` 推导 `app_roots`：`SingleClass` → `[LoadRoot::StandaloneClass { snapshot }]`、`PlainJar` → `[LoadRoot::jar_root(snapshot)]`、`ExplicitClasspath { roots }` → `roots`（若 `roots` 为空则合法保留空 `app_domain.roots`，与现有 `ExplicitClasspath` 一致）；`ExplicitDomains` / `Layout` → `Error::invalid_input("boot_domain_policy_unsupported", ...)`；
     - 构造精确匹配的 `LoadDomain` 字段（对齐 `crates/jarde-reader/src/view.rs:119-127` 与 `source_proof.rs:5984-5985`）：
       ```rust
       LoadDomain {
           loader: LoaderId(BOOT_LOADER_ID.to_owned()),
           parent_loader: None,
           delegation: DelegationPolicy::ParentFirst,
           module_mode: ModuleMode::ClassPath,
           external_override: RuntimeUncertainty::None,
           runtime_transformation: RuntimeUncertainty::None,
           roots: boot_roots,
       }
       ```
       及对应 `app_domain`（`parent_loader: Some(LoaderId(BOOT_LOADER_ID.to_owned()))`、`delegation: DelegationPolicy::ParentFirst`、`module_mode: ModuleMode::ClassPath`、`external_override: RuntimeUncertainty::None`、`runtime_transformation: RuntimeUncertainty::None`、`roots: app_roots`）；
     - **文档清晰说明两项契约边界**：
       1. `validate_domain_roots` 不检查 `snapshot.kind()`，调用方应确保 `jar_root`/`jmod_classes` 指向 `ArtifactKind::Zip` 快照、主快照与原策略匹配；
       2. 挂载真实 JDK 引导归档（如 19.66 MiB / 7,645 条目的 `java.base.jmod`，容器权重 ~23 MiB；或 63.16 MiB / 20,402 条目的 `rt.jar`，容器权重 ~72 MiB）时，库调用方（如 `reverse-engine`）应为 `Budget` 挂载容量充足的 `FactsCache`（如 `BULK_FACTS_CAPACITY` = 128 MiB）及足够 `input_bytes`（`rt.jar` + 目标 JAR 需 >64 MiB），以避免每次 `ParentFirst` 查找重复解析引导目录。
3. **CLI 全 6 个子命令统一接线与显式引导保留存储（`crates/jarde-cli/src/task.rs`、`crates/jarde-cli/src/export.rs`）**：
   - 在 `EnvironmentArgs` 增加互斥可重复参数：
     - `#[arg(long = "boot-jar", value_name = "PATH", action = ArgAction::Append, conflicts_with = "boot_jmods")] boot_jars: Vec<PathBuf>`
     - `#[arg(long = "boot-jmod", value_name = "PATH", action = ArgAction::Append, conflicts_with = "boot_jars")] boot_jmods: Vec<PathBuf>`
   - **唯一 `FactsCache::current` 守卫兼容（满足 `tests/p5_benchmark.rs:3550-3649`）**：
     - 在 `crates/jarde-cli/src/export.rs` 内抽取私有 helper `attach_bounded_retention(budget: Budget) -> Budget`（全仓库唯一 1 处 `FactsCache::current(BULK_FACTS_CAPACITY)`），供既有 `bulk_cli_budget` 与新增 `pub(crate) fn task_cli_boot_budget(overrides: &[BudgetOverride]) -> jarde::Result<Budget>` 共用；
     - `task.rs` 中不出现 `facts_cache` / `FactsCache` 标识符；仅当用户显式传入 `--boot-jar` 或 `--boot-jmod` 时，三个走 `Session::open` 的非 bulk 命令（`recover`、`class-source`、`composite`）通过 `Session::open_with_boot` 使用 `export::task_cli_boot_budget`（bulk 命令 `source-tree`、`focus` 与 `export` 本身已使用 `open_bulk` / `bulk_cli_budget`，继续保持不降级）；无 `--boot-*` 时 100% 走原无缓存 `task_budget`。
   - **覆盖全部 6 个嵌入 `EnvironmentArgs` 的子命令（共享 helper，零遗漏）**：
     1. `recover`（`task.rs:651`）
     2. `class-source`（`task.rs:619`）
     3. `composite`（`task.rs:515`）：当 `!needs_env` 且传了 `--boot-jar`/`--boot-jmod` 时，前置返回 `Error::invalid_input("cli_boot_without_environment", ...)`（对齐 `--source-target` 校验，不静默忽略、不白耗 `InputBytes`）
     4. `source-tree`（`task.rs:372`）
     5. `focus`（`task.rs:426`）：`FocusSession::new(env_req, config)` 仅接收 `EnvironmentRequest`，向 `focus_session.focus(&content, ...)`（`L1674`）与 `focus_session.export_hot_region(&content, ...)`（`L1650`）透传完整 `&content`
     6. `export`（`crates/jarde-cli/src/export.rs:122, 172, 191, 200-205`）：通过共享 helper 打开引导归档并向 `engine.recover_all(&content, ...)` 透传完整 `&content`
   - **CLI 前置 kind 校验（闭合 M1）**：在 CLI 打开引导归档及调用 `with_boot_domain` 前，显式校验每个引导快照必为 `ArtifactKind::Zip`（否则 `cli_boot_archive_not_zip`），且主快照 kind 与 `Policy::SingleClass` / `Policy::PlainJar` 一致（否则前置返回清晰的 `InvalidInput`，不推迟到分析中途报 `not_zip`）。
4. **全 3 处 `Ergonomic` 闭合同包守卫对齐与 `strip_meta_inf_versions_prefix` 修复**：
   - 统一收紧 `class_source_with_style`（`src/facade.rs:2585, 2694-2698`）、`source_tree`（`src/source_tree.rs:340-355, 1141-1146`）与 `focus`（`src/focus/session.rs:2472-2530`）：仅当 `matches!(environment.policy, EnvironmentPolicy::PlainJar)` 且 `scope == PhysicalScope::SnapshotAll` 且 `content.len() == 1`（及对应目录清单完整）时，才向 `format_ergonomic_source_with_import_scope` 传入 `Some(same_pkg)`；在 `with_boot_domain`（`ExplicitDomains`）、`ExplicitClasspath`、`SingleClass`、`ArtifactTree` 或多快照下均保守传 `None`（跳过导入缩写，仍保留安全的作用域无关简化）。
   - 修复 `src/facade.rs:5845` 的 `strip_meta_inf_versions_prefix` 直接返回 `after`，使无类名的 `META-INF/versions/17/.class` 返回 `None`。

## Risks / Trade-offs

- **风险 1：部分挂载 JMOD（如仅 `--boot-jmod java.base.jmod` 不挂 `java.sql.jmod`）对非 `java.base` 平台类的行为**
  - 说明：`crates/jarde-java/src/source_proof.rs:6048-6054` 在 `platform == true` 走到物理 `Found` 节点（如 `java/lang/Exception`）时保守返回 `unknown = true`。因此仅挂载 `java.base.jmod` 而不挂载 `java.sql.jmod` 时，`java/sql/SQLException <: java/lang/Exception` 会退化为 `Unknown`；需同时挂载 `--boot-jmod java.sql.jmod`。这是诚实开放世界边界，在文档与测试中明确说明。
- **风险 2：`rt.jar` 实测体积（63.16 MiB）接近默认 64 MiB `input_bytes` 上限**
  - 缓解：默认 `task_limits()` 的 `input_bytes = 64 MiB` 足以直接加载 `java.base.jmod`（19.66 MiB）+ 目标 JAR；挂载 Corretto 8 `rt.jar`（63.16 MiB）+ 大于 881 KiB 的目标 JAR 或多个 `.jmod` 时，调用方需显式传 `--budget input_bytes=...`（不暗自扩大默认预算）。
- **风险 3：`rawzip` 前导头偏移补偿仅适用于非 ZIP64 `.jmod`**
  - 缓解：标准 OpenJDK `.jmod` 模块均远小于 4 GiB（非 ZIP64），`rawzip 0.5.1` 已核实完全兼容 `ContainerFacts` 与 `Direct` 双路径；文档中诚实注明此前提。
- **风险 4：`source_tree` 与 `focus` 同步收紧 `Ergonomic` 同包守卫是否影响既有测试**
  - 缓解：核查既有 `tests/p3_ergonomic_emission.rs`、`crates/jarde-cli/tests/source_tree_cli.rs` 与 `tests/focus_hot_regions.rs`（默认均为单快照 `PlainJar` + `SnapshotAll`，行为零变化）；若存在使用 `ExplicitClasspath`/`SingleClass` 断言导入缩写的旧测试，在实现阶段核对并按闭合安全规则处理。
