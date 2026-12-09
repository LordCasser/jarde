## ADDED Requirements

### Requirement: Proved StringConcatFactory sites preserve concatenation behavior

系统 SHALL 将已证明等价的 `StringConcatFactory.makeConcat` 和 `makeConcatWithConstants` 站点呈现为 Java 字符串拼接。文本 SHALL 保留内容、引用身份、操作数和转换的求值顺序以及异常行为。无法证明等价或引导参数不受支持时，系统 SHALL 保留带物理来源的拒绝。

#### Scenario: Recipe literals and arguments retain their positions

- **WHEN** 配方只含字面量和按序对应动态参数的 U+0001，且站点的拼接语义已证明
- **THEN** 源码 SHALL 按配方出现顺序连接字面量与操作数，第一个部分需要转换时 SHALL 在字符串上下文中开始

#### Scenario: A single argument retains string conversion

- **WHEN** 已证明的一元站点读取运行时 `String` 或 `char`，且无配方字面量
- **THEN** 源码 SHALL 保留 `"" +` 转换和操作数来源，`null` 的 `String` 参数仍得到 `"null"`

#### Scenario: Text cannot preserve observable conversion timing or identity

- **WHEN** 文本可能把对象转换移到后续可观察求值之前，或因常量折叠、单参数转换缓存而改变字符串引用身份
- **THEN** 结果 SHALL 保留带物理来源的拒绝

#### Scenario: Unsupported bootstrap arguments or linkage constraints

- **WHEN** 配方含 U+0002，静态引导参数或动态占位符失配，或引导描述符超过 200 个 JVM 参数槽
- **THEN** 结果 SHALL 保留带物理来源的拒绝
