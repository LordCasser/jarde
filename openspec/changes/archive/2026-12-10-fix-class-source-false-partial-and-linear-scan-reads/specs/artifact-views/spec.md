## ADDED Requirements

### Requirement: Header-confirmed class listing reads entries linearly without quadratic directory rescans

`Engine::list_class_declarations` 在单次调用内完成目标物理范围枚举后，读取各 `.class` 候选字节的 `archive_entries` 消耗 MUST 与范围内已打开容器的总条目数呈线性关系，MUST NOT 随条目序号平方增长。对合法单 JAR 根容器，目录仅按线性条目数计费一次；对 `ArtifactTree` 中嵌套容器，无缓存时至多常数次线性打开，不触发根容器重复全表重扫，且完整保留既有位置/CRC 校验、覆盖率、损坏前缀、重复诊断与其余预算维度计费。

#### Scenario: Large single-JAR declaration listing stays within linear archive_entries budget

- **WHEN** 调用方在默认单请求预算（无 `FactsCache`）下对包含超过 400 个 `.class` 条目的合法 JAR 调用 `Engine::list_class_declarations`
- **THEN** 调用以 `Complete` 返回全部类声明，`archive_entries` 消耗等于该容器条目数，且不触发 `budget_exceeded_archive_entries`

#### Scenario: ArtifactTree declaration listing avoids quadratic rescans across nested archives

- **WHEN** 调用方在无 `FactsCache` 的 `ArtifactTree` 范围内对包含多个或大体积嵌套 JAR 的归档调用 `Engine::list_class_declarations`
- **THEN** 上层与嵌套容器条目均保留各自物理 origin、覆盖率与声明顺序，且 `archive_entries` 消耗随总条目数呈线性关系而非平方增长
