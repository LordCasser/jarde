## Why

28 组双编译器对照矩阵中的 `D1`（`RecordPattern21`）在 `--source-target 21` 下仍编译失败，核验实际字节码（`D1_RecordPattern21.jar` 与 `javac --release 21` 实测）定位出两项相互衔接的现代 Java 17/21 源码恢复缺口：
1. **静态嵌套 `record`（如 `RecordPattern21$Pair`）无法投影为合法 `record` 声明**：`MemberFold` 与 `source-tree` 虽已折叠 `Pair`，但 `record_unit.rs` 拒绝 `NestHost`、`InnerClasses` 自记录及 `protected`/`private` 4 级嵌套构造器可见性格，且 `FoldedMemberUnit` / `render_folded_member_unit` / `src/facade.rs` 缺少嵌套 `record` 承载、0 组件路由与自定义/紧凑构造器持久化，导致退化输出非法 `public static final class Pair extends Record`。
2. **Java 21 `SwitchBootstraps.typeSwitch` 记录模式表达式未恢复（`D1::describe`）**：真实 `javac --release 21` 记录模式字节码包含提取公因子的嵌套 `typeSwitch` 循环、`CONSTANT_Dynamic`（`ConstantBootstraps.primitiveClass`）原始类型引导参数、`iconst_1; ifeq` 永真回环与临时槽复用、广度优先嵌套记录解构、`try { accessor } catch (Throwable t) { throw new MatchException(t.toString(), t); }` 合成处理器、非 `Object` 选择器与 `sealed` 穷尽 `MatchException(null, null)`；同时 `report.rs:15222` 跳过无环引用记录模式、`lower.rs:97-105` 无条件拒绝同族嵌套标签、`Builder` 仅持单一模式绑定且 `jarde-java` 需经 `RecoveryRequest` 接收来自 `src/facade.rs` 的外部记录/密封头信息。

## What Changes

- **静态嵌套 Java 17 `record` 证明、4 级可见性格与 `MemberFold` 内联折叠**：在 `record_unit.rs` 引入显式 `RecordNesting`（`TopLevel` | `StaticMember`）与完整 JLS §8.10.4.1 四级可见性（`public`/`protected`/包级/`private`）构造器证明，显式拒绝方法内局部记录（`EnclosingMethod`/`outer_class_index == 0`）；在 `ClassSourceAssemblyContext` 解析 `NestHost`/`NestMembers`，由 `src/facade.rs` 校验一级双向 `InnerClasses` + `NestHost`/`NestMembers` 闭合后经 `MemberFold` + `FoldedRecordUnit` 渲染进外层 `class`/`interface`（含 `sealed interface`）并在 `source-tree` 标记 `FoldedIntoOwner`。
- **Java 21 `SwitchBootstraps.typeSwitch` 记录模式表达式恢复与合成 `MatchException` 规约**：由 `src/facade.rs` 通过 `HeaderDemandScope` 收集目标 `record` 组件清单与 `sealed` 许可子类列表经 `RecoveryRequest`（`ArtifactConfiguration` v12）传入 `jarde-java`；扩展 `verify_type_switch` 解码 `ConstantBootstraps.primitiveClass` 动态常量，在 `typeswitch/` 实现线性与嵌套提取公因子决策树、广度优先嵌套记录解构、单指令访问器 `MatchException` 合成处理器规约、`when` 守卫与经 `sealed` 证明门控的 `MatchException(null, null)` 省略，并在 `report.rs`/`lower.rs`/`ast.rs`/`emit/mod.rs` 打通无环预区域入口、多绑定环境、非 `Object` 选择器与 `!pool_spelled_members` 同族嵌套标签。

## Non-Goals

- 不在本变更中支持方法内局部 `record`、深度 `>= 2` 嵌套记录、记录内嵌记录、重写访问器的自定义 `record` 声明或语句位置记录模式 `switch`。
- 不在 `jarde-java` 内直接依赖快照/加载器或 `HeaderDemandScope`（严格遵守 `AGENTS.md` 模块边界）。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java17-record-source`: 扩展静态嵌套 `record` 在外层 `class`/`interface`（含 `sealed interface`）内的 4 级可见性与规范构造器可见性折叠契约，明确局部记录与错配嵌套元数据的拒绝边界。
- `java21-single-type-switch-source`: 扩展 Java 21 `SwitchBootstraps.typeSwitch` 记录模式表达式（含提取公因子嵌套分支、广度优先嵌套解构、守卫、非 `Object` 密封选择器与合成 `MatchException` 规约）及其严格反例拒绝契约。
- `artifact-views`: 明确 `source-tree` 交付中已折叠静态嵌套 `record` 标记为 `FoldedIntoOwner` 且不产生独立 `.java` 文件。

## Impact

涉及 `crates/jarde-java/src/{ast.rs, artifact_inputs.rs, report.rs, region.rs, typeswitch.rs, typeswitch/*, source_proof.rs, field.rs, asserts.rs}`、`crates/jarde-java/src/class_unit/{mod.rs, model.rs, channels/record_unit.rs}`、`crates/jarde-java/src/emit/{mod.rs, writer.rs}`、`crates/jarde-java/src/method_build/lower.rs`、`src/{facade.rs, class_source.rs}` 及配套 JDK 17/21 端到端重编译执行测试。
