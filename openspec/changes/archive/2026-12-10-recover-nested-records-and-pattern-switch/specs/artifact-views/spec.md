## ADDED Requirements

### Requirement: Folded nested records are marked as folded into owner in source-tree delivery

在 Java 17 及更高源码目标下执行源码树导出时，已证明并内联折叠进外层类型的嵌套 `record` 定义 SHALL 在交付清单中记为折叠进该外层类路径，且 MUST NOT 在磁盘上另行写出独立的嵌套 `record` 文件。

#### Scenario: Source-tree delivery folds nested record into enclosing class file

- **WHEN** 归档内含外层类与已证折叠的嵌套 `record` 并以 Java 17 或 Java 21 源码目标导出源码树
- **THEN** 仅写出包含该嵌套 `record` 的外层源码文件，嵌套 `record` 条目记为折叠进外层且无独立文件写出
