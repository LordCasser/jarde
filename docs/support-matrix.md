# jarde 能力与边界支持矩阵（2026-12-10）

本页陈述 `jarde` 当前主线的真实实现边界，不构成未来承诺。各项外部可观察契约以 [28 份 OpenSpec 主规格](../openspec/specs/) 为准；性能与受控重编译实测见 [Benchmark 报告](benchmark.md)。

## 状态词汇

| 状态 | 含义 |
| --- | --- |
| **Supported** | 公共 API 与回归测试已覆盖，仍受显式 `Limits` 与表中声明边界约束 |
| **SubsetProved** | 仅对满足明确结构与数据流前置证明的子集启用，未满足时显式以 `@bytecode` 或诊断保守降级 |
| **StructuralProbeOnly** | 只读取边界可靠的物理结构与注册元数据，不声称完整 dialect 合法性或可执行性 |
| **MetadataOnly** | 仅识别并保留物理元数据/位置，不执行对应安全校验、签名验证或自动加载 |
| **Unsupported / NotImplemented** | 明确拒绝，或显式报告未实现 |

> **全局硬边界**：所有读取与分析结果的 `verification` 恒为 **`NotPerformed`**；生产库永不启动 JVM、不执行被分析字节码、不联网下载依赖、不自动探测 `JAVA_HOME` 或推断隐式 classpath。预算计费代理（`archive_entries`、`read_bytes`、`analysis_steps`、`retained_bytes`）用于工作量治理，**不是**进程真实峰值 RSS。

---

## 1. 输入容器与字节码版本

| 输入维度 | 支持状态 | 契约与边界说明 |
| --- | --- | --- |
| Standalone `.class` | Supported | 单类快照；`ClassTarget::Root` 直接检查，`EnvironmentPolicy::SingleClass` |
| Standard JAR / ZIP / ZIP64 | Supported | 保留重复 raw name、ordinal、布局偏移与 CRC/size 校验；`STORED`/`DEFLATED` 分别按压缩读与展开字节计费 |
| Nested JAR / WAR (`WEB-INF` / `BOOT-INF`) | Supported（显式树与显式前缀） | 普通 `enumerate` 仅标记候选（`MetadataOnly`）；`enumerate_artifact_tree` 按深度与字节预算递归枚举；`LoadRoot::Container { origin, prefix }` 支持显式 raw 前缀（如 `WEB-INF/classes/`），绝不猜测 Servlet/Boot 启动器加载顺序 |
| Multi-Release JAR | Supported | 物理枚举保留全部变体；`select_multi_release` 按 Manifest 规则给出合规选择；非 `PlainJar` 环境关闭 `Ergonomic` 闭合同包假设 |
| JDK `.jmod` 归档 | Supported（声明式挂载） | 通过 `LoadRoot::jmod_classes`（raw 前缀 `classes/`）与 CLI `--boot-jmod` 显式挂载，兼容 `JM\x01\x00` 前导头，绝不自动扫描宿主 JDK |
| JAR 签名元数据 | MetadataOnly | 保留元数据位置与 `verification = not_verified`，不验签、不推断信任 |
| Classfile 45.x–52.0（Java 1.1–8） | Supported（Strict） | 支持历史 minor 规则与 `jsr`/`ret` 规范化；52 非零 minor 在 Strict 下拒绝 |
| Classfile 53–71（Java 9–27） | StructuralProbeOnly（Forensic）+ 注册事实 | `feature_registry` 逐 release 登记 CP tag/attribute/flag/opcode；现代 Java 11/17/21 源码恢复仅在已证子集开放，不等于任意 major 53–71 全语法恢复 |
| Preview（modern minor 65535）与 Future（>71） | StructuralProbeOnly + 显式诊断 | 保留可靠结构并附带版本诊断，不宣称 dialect 支持 |
| 截断/非法字节码与损坏归档 | PartialOnError | 首错即停、不猜测重同步，发布可靠前缀与定位诊断，顶层 `execution` 必为非 `Complete` |

---

## 2. 导航、查询、聚焦与解析

| 能力 | 入口 | 支持状态 | 边界说明 |
| --- | --- | --- | --- |
| 候选/声明/成员列举与下推过滤 | `list_class_*` / `list_class_*_filtered` / `list_members` / `find_targets` | Supported | `ContainerFactsHandle` 线性读取无二次方目录重扫；`CandidatePath` 过滤跳过未命中与页外类的 Header 读取；同名多定义/重载全部返回，绝不 first-wins |
| 结构化 XRef（X0/X1） | `Engine::query` | Supported | 覆盖 `constant_pool_contains`、`mentions_symbol`、`literal_value` 与 11 类 consumer；**严格隔离零 CFG/SSA/AST**（CI 依赖闭包 + 源码守卫双锁）；`Verification`/`Debug` 类别显式记为未支持；`references_definition`/`may_dispatch_to` 在纯 X1 返回 `UnsupportedAnalysis` 并保留原始候选 |
| 符号声明解析与 CHA-lite 派发 | `Engine::resolve_symbol` / `declaration_references` | Supported | 按显式 `LoadDomain`（`ParentFirst`/`ChildFirst`）与有序 `LoadRoot` 执行 JVMS §5.4.3 解析与 §5.4.4 访问检查；`dispatch` 在显式物理范围内枚举已知实现并附 `open_world` 证据，永不伪称唯一运行目标 |
| 三阶段组合查询 | `Engine::composite_query` · `jarde-cli composite` | Supported | 显式串联结构过滤 → 声明/派发解析 → 按需方法/类源码交付，单游标 `CompositeQueryCursor` 全维度绑定 |
| 热点区域聚焦（Focus） | `FocusSession::{focus, export_hot_region}` · `jarde-cli focus` | Supported | 支持 `Hierarchy`/`OutgoingCalls`/`IncomingRefs`/`SamePackage`/`SameClassRefs`/`ExternalSymbols` 策略、配额截断感知的温命中复用与窗口化懒恢复；仅完整恢复产物进入会话缓存 |
| 声明式 Boot 域 | `EnvironmentRequest::with_boot_domain` · `--boot-jar`/`--boot-jmod` | Supported | 显式构造 `ParentFirst` `"boot"` 父域；拒绝空根、`"boot"` 冲突与 `ExplicitDomains`/`Layout` 策略；与 `PlainJar` 共用同一无宿主探测纪律 |
| JDK 平台核心直接父类型表 | `assignability`（Java 8 / Java 23） | Supported | 离线核验的 326 行（JDK 8）/ 333 行（JDK 23）标准核心类直接父类型 DAG（最大深度 7），仅在干净缺失（`DependencyResult::Missing`）且物理快照未提供定义时兜底；物理快照始终优先于平台表 |

---

## 3. 反汇编与 Java 源码恢复

| 能力 | 入口 | 支持状态 | 边界说明 |
| --- | --- | --- | --- |
| 符号化字节码反汇编 | `disassemble_method` / `disassemble_target_method` · `disassemble` | Supported | 全部 202 条 JVMS 操作码、无损 `JvmBytes` 常量池符号与 1-hop `MethodHandle`、`wide` 有效操作码、精确跳转目标与 `LocalVariableTable`（含 JVMS §4.7.13 `store` 下一指令定位），计 `Intermediate` 预算，零 IR/恢复开销 |
| 方法级分析（IR） | `Engine::analyze_method` / `analyze_target` | Supported | Raw CFG → `jsr`/`ret` 规范化 → Canonical CFG → Frame 推导 → SSA 与副作用，输出保持 `representation = Bytecode` |
| Java 7 / 8 源码恢复 | `recover_target` / `class_source` | SubsetProved | 覆盖直线/分支/标签循环/switch（含 String/Enum switch 与 `SwitchMap` 折叠）、lambda 与方法引用、泛型声明与直接超类 `super(...)`、合成桥隐藏、匿名/成员/枚举子类折叠、已证 `try/catch/finally`/TWR/monitor、数组初始化/复合赋值与保序求值；未证形状以 `@bytecode` 与诊断保留 |
| Java 11 / 17 / 21 源码恢复 | `SourceTarget::{JAVA_8, JAVA_17, JAVA_21}` | SubsetProved | `StringConcatFactory` 动态拼接；Java 17 `record`（顶层与已证嵌套，严格保留显式构造器可见性）、`sealed`/`permits`、常量臂 `switch` 表达式、`instanceof` 类型绑定；Java 21 单类型/双基本数组/显式 `null`/单守卫/record 解构 pattern switch |
| 双呈现风格（`Canonical` / `Ergonomic`） | `EmissionStyle::{Canonical, Ergonomic}` | Supported | `Canonical` 保留全限定名与精确 `SourceMap` 字节映射；`Ergonomic` 启用安全 import 与可读简化（带继承成员遮蔽守卫与仅单 `PlainJar` 闭合同包守卫），显式拒绝与 `SourceMap`/`expected_artifact` 混用 |
| 整包 `.java` 源码树与批量流导出 | `export_source_tree` / `recover_all` · `source-tree` / `export` | Supported | 独占创建（绝不静默覆盖既有文件）、物理冲突消歧或拒绝、严格路径穿越拦截、可选计费资源复制、诚实停止传播与机器可读 `manifest.json` / JSONL 流 |

---

## 4. 明确不在核心范围之内

- 自动推断运行时 classpath（如读 Manifest `Class-Path` 或执行 Spring Boot / Servlet launcher）
- 执行目标字节码、运行宿主 JVM verifier、远程拉取 Maven/JDK 依赖
- DEX / APK 解析（由上层多后端平台独立后端承接）或 Kotlin/Scala 原生源码还原
- 宿主协议（MCP / HTTP / LSP / GUI）——核心库保持纯 Rust 零协议耦合
