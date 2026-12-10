## ADDED Requirements

### Requirement: Top-level enum constant-body subclasses fold in source-tree delivery

在导出源码树时，当顶层枚举已证明并内联折叠了其匿名常量体子类定义，交付器 SHALL 将所有被折叠的常量子类定义标记为折叠进所属父枚举路径，且 MUST NOT 在输出目录中再为这些常量子类写出独立的 `.java` 文件。

#### Scenario: Top-level enum with constant bodies writes only the parent enum file

- **WHEN** 归档内含顶层枚举及其已证内联折叠的多个匿名常量体子类并执行源码树导出
- **THEN** 输出目录仅写出父枚举源码文件，各匿名常量子类在交付清单中均记为折叠进该父枚举且无独立子类文件落盘
