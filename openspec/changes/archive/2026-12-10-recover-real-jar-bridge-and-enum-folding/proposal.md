## Why

真实 JAR 批量重编（Commons Codec 1.15、Gson 2.13.2、Commons Lang3 3.14.0）定位出两类直接导致单文件与整树 `javac` 编译失败的类级语义恢复缺口：
1. **合成桥方法与目标方法并存重复声明**：`prove_bridge_source_target` 拒绝携带任意非 `Code` 属性（如 `Signature`/`Exceptions`/注解/`MethodParameters`/`Deprecated`）的目标方法、未允许 `ACC_PROTECTED` 桥与来自父契约的更宽 `Exceptions`、未支持包级父类 `invokespecial` 可见性桥；同时根门面整类常量池闭包检查会因类内无关成员缺失外部依赖（如 `@CanIgnoreReturnValue`）而整类阻断桥方法隐藏（导致 Codec `Rule$PhonemeList` 输出重复 `getPhonemes()`、Gson `JsonArray` 等大量类重复声明）。
2. **顶层与现代枚举常量体子类未折叠**：`source_tree::collect_folded_definitions` 未登记顶层枚举常量体折叠子类；Gson 2.13.2 `FieldNamingPolicy$2..$7` 因常量体经子类 owner 调用继承自父枚举的 `invokestatic` 辅助方法被普查拦截；JDK 11+ JEP 181 Nestmate 枚举（无合成桥构造器、子构造器为 `ACC_PRIVATE`、嵌套枚举共享顶层 `NestHost`）与 JDK 17+ 隐式 `PermittedSubclasses` 均被既有枚举常量体证明与密封类门禁误拒。

## What Changes

- **桥方法元数据、可见性、局部层次闭包与可见性桥**：放宽目标方法与桥方法的标准源码可重建元数据准入（桥 `Exceptions` 校验针对已解析父契约或目标 `Exceptions`，并支持 `ACC_PROTECTED` 桥与 `-parameters` 合成 `MethodParameters`）；将桥隐藏的外部依赖检查收窄至单个桥自身引用类型集合（维持闭合 JAR 与已解析父契约要求，不放宽至 `SingleClass`）；完整支持 `public` 类继承同包非 `public` 直接父类的 `invokespecial` 可见性桥证明与隐藏。
- **顶层枚举折叠交付、自调用继承静态辅助方法与 JEP 181 / JDK 17+ 枚举支持**：在 `ClassSourceEnumProjectionTexts` 记录提交成功的 `folded_subclasses` 并接入 `source_tree::collect_folded_definitions` 标为 `FoldedIntoOwner`；在枚举子类普查中放行子类自身调用继承自父枚举的唯一非隐式 `static` 辅助方法（同时防子类名泄漏）；以显式 `EnumConstantCtorAccess` 支持 JEP 181 Nestmate 直调 `private <init>`（涵盖顶层与共享外层 `NestHost` 的嵌套枚举）及 JDK 17+ 枚举隐式 `PermittedSubclasses`。

## Non-Goals

- 不在本变更中扩展除 `java.lang.Comparable` 外的 JDK 平台接口桥契约表（如 `Object.clone`、`Iterator.next`、`Comparator.compare`）。
- 不在本变更中为常量体经 `getstatic Subclass$N.FIELD` 读取静态字段做 AST owner 改写，也不处理常量体内部再含协变桥的子类折叠。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java8-recovery`: 扩展合成桥方法（含标准元数据、`protected`、父契约 `Exceptions`、局部依赖闭包与 `invokespecial` 可见性桥）及枚举常量体子类（含自调用继承静态方法、JEP 181 Nestmate 与隐式 `PermittedSubclasses`）的证明与隐藏契约。
- `artifact-views`: 明确 `source-tree` 交付中顶层与独立产出枚举的已证常量体匿名子类标记为 `FoldedIntoOwner` 而不再写出独立 `.java` 文件。

## Impact

涉及 `crates/jarde-java/src/{source_proof.rs, bridge.rs}`、`crates/jarde-java/src/class_unit/{model.rs, channels/synthetic_hide.rs}`、`src/{facade.rs, source_tree.rs}` 及配套桥方法与枚举折叠回归测试。
