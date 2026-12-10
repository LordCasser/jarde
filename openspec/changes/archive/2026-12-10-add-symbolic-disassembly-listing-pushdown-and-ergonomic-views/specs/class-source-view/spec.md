## ADDED Requirements

### Requirement: Single-class and single-method views support explicit ergonomic style and clean block formatting

系统 SHALL 为单类源码视图与单方法恢复提供显式风格选择（`Canonical` 默认不变，`Ergonomic` 按需启用）。单类 `Ergonomic` 仅在同包作用域完整闭合时执行安全导入缩写，否则退化为仅执行作用域无关简化；单方法 `Ergonomic` MUST 仅应用方法局部简化且不得插 `import`；同时请求 `Ergonomic` 与 `SourceMap` 证据 MUST 显式拒绝而非返回失配偏移。此外，`else if` 链闭合括号缩进 MUST 与所属块对齐，连续相同非基本类型 `checkcast` MUST 不重复写出。

#### Scenario: Single-class ergonomic view shortens safe imports and keeps report bindings consistent

- **WHEN** 调用方对单类请求 `EmissionStyle::Ergonomic` 源码视图（未请求 `SourceMap`）
- **THEN** 输出应用安全导入与可读简化，不改变类语义；若无法证明完整同包作用域则保守保留全限定名，且报告不发布与重写后文本字节偏移失配的映射或派生偏移

#### Scenario: Requesting SourceMap evidence together with Ergonomic style is rejected

- **WHEN** 调用方同时请求 `EmissionStyle::Ergonomic` 与 `RecoveryEvidenceKind::SourceMap`
- **THEN** 操作返回明确输入错误，绝不发布指向错位字节的 canonical 源码映射

#### Scenario: Single-method ergonomic view never emits unit-level imports and elides trailing void return

- **WHEN** 调用方对单个 `void` 方法请求 `EmissionStyle::Ergonomic` 恢复
- **THEN** 输出剥离样板注释、省略末尾冗余 `return;` 且不包含 `import ` 语句，产出摘要与长度与最终文本一致

#### Scenario: Else-if closing braces align and adjacent identical checkcasts collapse

- **WHEN** 方法包含多层 `else if` 链或连续相邻的同类型引用/数组 `checkcast`
- **THEN** 每个 `else if` 分支的闭合括号与外层 `if` 同级对齐，输出仅保留单层 `(T)` 强转并保持重编译行为等价
