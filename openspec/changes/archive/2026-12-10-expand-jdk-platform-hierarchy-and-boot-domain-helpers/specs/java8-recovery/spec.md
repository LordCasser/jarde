## ADDED Requirements

### Requirement: Verified core JDK direct-parent tables resolve common standard subtypes under clean absence

当运行环境证明目标与源类型在当前加载域内均干净缺失且搜索边界闭合时，平台直接父类型表 SHALL 覆盖经对应发行版 JDK 类文件核验的核心标准包（`java/io` 流与读写器、`java/lang`、`java/math`、`java/nio`、`java/util` 集合、`java/util/concurrent`、`java/net`、`java/time` 及其闭合的公共标准父接口）直接父类与接口关系。各发行版表 MUST 保持严格字典序、全表闭合与逐版本独立核验，MUST NOT 覆写环境实际已提供的物理类头或放宽静态底线版本门控。

#### Scenario: StringReader to Reader resolves under PlainJar without external JDK headers

- **WHEN** `PlainJar` 模式下的方法在 Java 8 或 Java 23 `RuntimeProfile` 中将 `new java.io.StringReader(...)` 传入形参为 `java.io.Reader` 的方法
- **THEN** 平台直接父类型表在确认环境干净缺失后证明 `java/io/StringReader <: java/io/Reader` 关系，方法成功恢复为 `Structured` Java 源码而非降级 `@bytecode`

#### Scenario: Release-specific hierarchy differences stay isolated per JDK version

- **WHEN** 某标准类型在 Java 8 与 Java 23 具有不同的直接父接口（如 Java 21+ 新增 `SequencedCollection` 或 Java 12+ 新增 `ConstantDesc`/`Constable`）
- **THEN** Java 8 表仅声明 Java 8 实际类头父接口，Java 23 表仅声明 Java 23 实际类头父接口，绝不跨版本混用
