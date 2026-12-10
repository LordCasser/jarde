## ADDED Requirements

### Requirement: Proved nested Java 17 records fold into their enclosing type

当 `class` 或 `interface`（含 `sealed interface`）的静态嵌套 `record` 在 `InnerClasses`（含 `ACC_STATIC | ACC_FINAL`）及 `NestHost`/`NestMembers` 上与外层类型双向互证、满足四级可见性（`public`/`protected`/包级/`private`）与 JLS 规范构造器可见性格时，恢复流程 SHALL 将其内联折叠为外层类型体内的 `record` 声明（省略冗余 `static` 并保留显式/紧凑构造器可见性）；方法内局部 `record`、破损嵌套互证或标记错配 MUST 拒绝折叠。

#### Scenario: Static nested records across visibilities fold and preserve constructor visibility

- **WHEN** `class` 或 `sealed interface` 包含 `public`、`protected`、包级或 `private` 静态嵌套 `record`（含 0 组件、紧凑构造器或显式 `public` 规范构造器）
- **THEN** 恢复产物 SHALL 在外层类型体内直接输出对应可见性的 `record` 声明并保留构造器可见性，经 `javac --release 17/21` 重编译执行及反射校验与原始类一致

#### Scenario: Local record or broken nest reciprocity refuses nested record folding

- **WHEN** 嵌套 `record` 携带 `EnclosingMethod` 或空 `outer_class`（局部记录），或缺失互证 `InnerClasses`/`NestHost`/`NestMembers`、缺少 `ACC_STATIC` 或类访问标志与自记录可见性冲突
- **THEN** 恢复流程 MUST 拒绝将其折叠为成员 `record` 声明，且不得污染同级其他合法静态嵌套成员的折叠
