## Context

结合真实语料（Commons Codec `Rule$PhonemeList`、Gson `JsonArray` / `FieldNamingPolicy$1..$7`、Commons Lang3 `AtomicInitializer` / `ToStringBuilder`）与 JDK 8 / JDK 23 `javap -v` 实测，核实以下精确阻断点：
1. **桥方法元数据、可见性与闭包**：
   - `source_proof.rs:8445-8459` 拒绝任何含非 `Code` 属性的目标方法；`8182` 仅允许 `ACC_PUBLIC` 桥而拒绝 8 处真实 JAR `ACC_PROTECTED` 桥；`8268-8286` 未允许 `javac` 复制自父契约的更宽 `Exceptions`（JLS §8.4.8.3 窄化/省略 `throws` 时桥保留父契约 `Exceptions`）、目标一致注解或 `-parameters` `ACC_SYNTHETIC` `MethodParameters`；
   - `src/facade.rs:12200-12241` 的 `closed_jar_reference_check` 扫描整类常量池而非单个桥涉及的类型（注意绝不能放宽至 `SingleClass`，否则会误删孤立类公有桥并破坏锁定测试 `tests/class_source.rs:6728`）；
   - 可见性桥（`invokespecial` 到同包非 `public` 直接父类）同时受阻于 `source_proof.rs:8302`、`bridge.rs:136-142`（要求 `proof.target` 属于 `this_class`）及 `facade.rs:12304-12336`（同类/JAR 正常调用 `PubSub.pub()` 与桥同描述符，不可走协变零调用者普查）。
2. **顶层枚举交付、继承静态调用与 JEP 181 / JDK 17+**：
   - `ClassSourceReport` 并无 `enum_constant_proof` 字段，提交成功的枚举投影存放在 `report.projection_inputs.enum_projection`（提交失败时 `facade.rs:13090` 会清零）；`source_tree.rs:1329` 未从此记录登记顶层折叠子类；
   - Gson `FieldNamingPolicy$2..$7`（Java 8 字节码）并非缺桥构造器，而是因 `translateName` 发出 `invokestatic FieldNamingPolicy$N.separateCamelCase`（继承自父枚举的静态辅助方法）被 `census_enum_constant_body_uses`（`facade.rs:23039-23131`）拒绝；
   - JDK 11+ JEP 181 枚举省去合成桥构造器、子构造器为 `ACC_PRIVATE`（被 `facade.rs:22712` 的 `access_flags != 0` 硬拒），且嵌套枚举 `Outer$Op` 与 `Outer$Op$1` 共享顶层 `NestHost: Outer`；JDK 17+ 还会生成隐式 `PermittedSubclasses`，同时被 `census_enum_constant_body_uses` 与 `facade.rs:13431` 密封类检查拒绝。

## Goals / Non-Goals

**Goals:**
- 消除真实 JAR 中因桥方法元数据/局部闭包/可见性桥导致的重复方法声明，以及顶层/继承静态方法/JEP 181/JDK 17+ 枚举常量体未折叠问题；
- 遵循 `AGENTS.md` 边界：`jarde-java` 拥有桥准入与枚举构造访问模型，根 crate 只做依赖/普查编排与交付。

**Non-Goals:**
- 不在 `SingleClass` 孤立范围下隐藏桥方法；
- 不在本变更中扩展除 `Comparable` 外的 JDK 平台桥契约表；
- 不对枚举常量体 `getstatic Subclass$N.FIELD` 做 AST owner 改写或放行（防止子类名泄漏导致编译失败）。

## Decisions

### 1. 协变/擦除桥元数据、`ACC_PROTECTED` 与父契约 `Exceptions`（Task 1）
- 在 `crates/jarde-java/src/source_proof.rs` 允许目标方法携带标准源码可重建属性（`Signature`、`Exceptions`、可见/不可见方法/参数/类型注解、`MethodParameters`、`Deprecated`；继续拒绝 `ACC_SYNTHETIC` 目标、`AnnotationDefault` 与未知属性）；
- 扩展桥标志支持 `ACC_PROTECTED`（与 `ACC_PUBLIC` 互斥，且桥可见性不宽于目标；继续拒绝 `ACC_FINAL`）；
- 在 `prove_class_source_bridges` 校验桥属性：桥 `Exceptions` 的每一项必须属于**已解析父契约方法的 `Exceptions`** 或**目标方法的 `Exceptions`**；允许桥携带与目标完全一致的注解，以及 `flags == 0x1000`（`ACC_SYNTHETIC`）且名称为空或与目标第 `i` 项一致的 `MethodParameters`；拒绝桥独有异常、`Signature`、`AnnotationDefault` 与未知属性。

### 2. 逐桥局部类型闭包（Task 2）
- 在 `crates/jarde-java/src/class_unit/channels/synthetic_hide.rs` 新增桥作用域引用类型收集器（仅收集桥描述符、目标描述符、参数强转类型、桥 `Exceptions` 及已解析父契约 owner）；
- 在 `src/facade.rs:12200-12345` 对每个暂存桥执行逐桥闭合检查，保留 `selected_scope_is_closed_jar`、`SingleClass` 拒绝、协变零调用者普查以及 `access$`/`lambda$`/`array_helper` 的整类闭合检查不变。

### 3. 包级直接父类 `invokespecial` 可见性桥（Task 3）
- 在 `source_proof.rs` 区分 `SameClassForward` 与 `VisibilityForward`（`ClassSourceBridgeProof` 公开字段保持兼容）：`VisibilityForward` 严格要求 7 项前置条件：① `this_class` 为 `ACC_PUBLIC` 非接口；② 桥标志 `ACC_PUBLIC | ACC_BRIDGE | ACC_SYNTHETIC`；③ `InvokeKind::Special`、非接口引用且 `target.raw_owner() == direct_super_class`（杜绝跳过中间重写父类）；④ `direct_super_class` 为同包非 `public` 类；⑤ `(name, descriptor)` 完全一致、零强转；⑥ `this_class` 未声明同名同参方法；⑦ 已解析父类方法为 `ACC_PUBLIC` 且非 `static | final | abstract | bridge | synthetic`，且 `Exceptions`/注解匹配。
- 更新 `crates/jarde-java/src/bridge.rs:112-158` 允许 `VisibilityForward` 目标归属父类而不中止全类暂存；在 `src/facade.rs:12297-12389` 对已证 `VisibilityForward` 跳过协变零调用者普查（合法 Java 调用本身即指向 `PubSub.m()`），仍强制 `selected_scope_is_closed_jar` 与逐桥类型闭包。

### 4. 顶层枚举折叠交付与自调用继承静态辅助方法（Tasks 4–5）
- 在 `crates/jarde-java/src/class_unit/model.rs` 的 `ClassSourceEnumProjectionTexts` 增加 `#[serde(skip_serializing_if = "Vec::is_empty")] pub folded_subclasses: Vec<PhysicalDefinitionId>`，由 `prepare_enum_constant_body_source_projection` 填充并在 `src/source_tree.rs::collect_folded_definitions` 消费标记 `FoldedIntoOwner`（仅当 `commit_enum_constants` 成功保留 `enum_projection` 时生效）。
- 在 `src/facade.rs::census_enum_constant_body_uses` 中，对来源为 `relation.subclass` 内部代码且目标为 `(relation.subclass_owner, name, descriptor)` 的 `XrefOperation::InvokeStatic`，当且仅当该签名未在 `relation.subclass` 声明且唯一匹配父枚举的非隐式 `ACC_STATIC` 方法（排除 `values`/`valueOf`/`$values`）时放行，并在 `prove_enum_constant_child_body` 校验恢复出的重写文本不泄漏 `relation.subclass_owner`；`GetStatic` 继续拒绝。

### 5. JEP 181 Nestmate 与 JDK 17+ `PermittedSubclasses` 枚举支持（Task 6）
- 在 `source_proof.rs` 用不可分裂的两变体枚举 `EnumConstantCtorAccess::{ SyntheticBridge { .. }, NestmateDirectPrivate { .. } }` 取代 `needs_bridge: bool`（`NestmateDirectPrivate` 要求 `enum_major >= 55` 与 `child_major >= 55`）；
- 在 `resolve_enum_constant_body_relations` 按需读取 `NestHost`/`NestMembers`/`PermittedSubclasses`（不影响非枚举类预算），验证 JVMS §5.4.4 互证（同时覆盖顶层宿主 `enum_def` 与嵌套枚举共享外层宿主 `Outer`）；
- `prove_enum_constant_child_body`（`facade.rs:22712`）按 `EnumConstantCtorAccess` 门控子构造器标志（`SyntheticBridge` 仅 `0x0000`，`NestmateDirectPrivate` 允许 `0x0002` 或 `0x0000`）；
- `census_enum_constant_body_uses` 仅放行来自 `verified_nest_host_def` 的 `XrefOperation::NestMembers` 与来自 `enum_definition` 且已核对的 `XrefOperation::PermittedSubclasses`；`facade.rs:13431` 仅在 `ACC_ENUM != 0` 且已提交 `enum_projection.folded_subclasses` 覆盖全部 `PermittedSubclasses` 时抑制密封类拒绝。

## Risks / Trade-offs

- **既有负向测试更新**：`tests/class_source.rs:7105-7129` 原以目标方法上的 `Deprecated` 测试拒绝，需同步改为探测未知自定义属性；`tests/s53_synthetic_hide_closure.rs:530-534` 原断言无关缺失字段同时阻断桥隐藏，需拆分为无关字段放行桥（仍阻断 `access$`/`lambda$`）与桥自身引用缺失类型阻断桥隐藏两组断言。

## Migration Plan

按 6 个单关注点任务顺序落地与逐项验证（Task 1 协变桥元数据与 `protected` → Task 2 逐桥局部闭包 → Task 3 可见性桥；Task 4 顶层枚举折叠交付 → Task 5 自调用继承静态方法 → Task 6 JEP 181 Nestmate 与 `PermittedSubclasses`）。

## Open Questions

无。
