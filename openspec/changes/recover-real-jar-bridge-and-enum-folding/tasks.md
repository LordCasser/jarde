## 1. 合成桥方法元数据、局部闭包与可见性桥（Tasks 1–3）

- [x] 1.1 在 `crates/jarde-java/src/source_proof.rs`（及必要时 `src/facade.rs:12080-12155`）允许协变/擦除桥目标携带标准源码元数据（`Signature`/`Exceptions`/可见与不可见注解/`MethodParameters`/`Deprecated`，继续拒绝 `ACC_SYNTHETIC` 目标与未知属性），支持 `ACC_PROTECTED` 桥（不宽于目标），校验桥 `Exceptions` 属于已解析父契约或目标 `Exceptions`、桥注解一致及 `-parameters` `ACC_SYNTHETIC` `MethodParameters` 一致，并更新 `tests/class_source.rs:7105-7129` 探测未知自定义属性。验证：新增 `Rule$PhonemeList` 泛型协变、`throws` 窄化/省略、`@Deprecated` + 注解 + `-parameters`、`ACC_PROTECTED` 正例重编译执行测试，以及桥独有异常/桥独有注解/未知属性/`ACC_FINAL`/可见性拓宽反例。
- [x] 1.2 在 `crates/jarde-java/src/class_unit/channels/synthetic_hide.rs` 新增逐桥引用类型收集器并在 `src/facade.rs:12200-12345` 替换桥隐藏的整类常量池闭合检查（保持 `selected_scope_is_closed_jar`、`SingleClass` 拒绝、协变零调用者普查及 `access$`/`lambda$` 整类检查不变）。验证：更新 `tests/s53_synthetic_hide_closure.rs` 验证无关外部字段不阻断桥隐藏而桥自身缺失依赖仍阻断隐藏，并补充 `JsonArray` 形态重编译执行回归。
- [x] 1.3 在 `crates/jarde-java/src/source_proof.rs`、`crates/jarde-java/src/bridge.rs:112-158` 与 `src/facade.rs:12080-12390` 实现 `VisibilityForward`（严格校验 7 项前置条件，含 `direct_super_class` 同包非 `public` 与父类方法 `ACC_PUBLIC` 非静态非终态，允许父类目标暂存并仅对已证可见性桥跳过协变零调用者普查）。验证：新增 `PubSub extends PkgBase` 与 `PubGrandSub extends PkgMid extends PkgBase` 跨包及同类调用重编译执行测试，以及跳过中间父类、`protected`/包级/`final` 父类方法、跨包父类与带副作用/强转桥反例。

## 2. 顶层与现代枚举常量体折叠（Tasks 4–6）

- [x] 2.1 在 `crates/jarde-java/src/class_unit/model.rs` 为 `ClassSourceEnumProjectionTexts` 新增 `folded_subclasses: Vec<PhysicalDefinitionId>`（`skip_serializing_if`），由 `source_proof.rs` 填充并接入 `src/source_tree.rs::collect_folded_definitions` 标记 `FoldedIntoOwner`。验证：新增顶层 7 常量带体枚举 `export_source_tree` 端到端测试（零独立 `Enum$N.java`、整树 `javac` 重编执行一致）及单常量拒绝时不标记折叠的反例。
- [x] 2.2 在 `src/facade.rs` 的 `census_enum_constant_body_uses` 与 `prove_enum_constant_child_body` 放行枚举常量子类内部代码调用继承自父枚举的唯一非隐式 `ACC_STATIC` 辅助方法（校验恢复文本不泄漏子类名，继续拒绝外部调用、`$values` 与 `GetStatic`）。验证：新增 `FieldNamingPolicy` 形态 7 常量接口实现 + 静态辅助方法 + 变形重排重编译执行测试，及外部调用与 `GetStatic` 拒绝反例。
- [x] 2.3 在 `crates/jarde-java/src/source_proof.rs` 引入 `EnumConstantCtorAccess::{ SyntheticBridge, NestmateDirectPrivate }`，在 `src/facade.rs` 按需读取并验证 JVMS §5.4.4 互证（覆盖顶层与嵌套共享外层 `NestHost`、`major >= 55`）、按访问模式门控子构造器 `ACC_PRIVATE` 标志、放行已核对 `NestMembers` 与 `PermittedSubclasses` 普查，并在 `facade.rs:13431` 对全覆盖的常量体枚举抑制密封类拒绝。验证：双编译器（`--release 8` 与原生 JDK 17+/23）顶层与嵌套枚举重编译执行测试及完整反例矩阵（破损 `NestHost`/`NestMembers`、Java 8 伪造 `NestHost`、额外未证 `PermittedSubclasses`、篡改子构造器）。

## 3. 里程碑门禁与真实 JAR 验收

- [x] 3.1 运行 `cargo fmt --all -- --check`、CI `clippy -D warnings`、`class_source`/`s53_synthetic_hide_closure`/`s55_enum_and_initializer_barriers`/`java17_sealed_source`/`jvb_source_tree_delivery` 与 `jarde-java` 单测、`openspec validate --all --strict --no-interactive`，并在 `commons-codec` / `gson` / `commons-lang3` 代表类上验证零重复桥声明与顶层枚举折叠。
