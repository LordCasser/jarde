## ADDED Requirements

### Requirement: Scope-walking queries materialize entries linearly without quadratic central-directory rescans

`Engine::query`、`Engine::declaration_references` 与 `Engine::plugins` 在单次全范围扫描中读取候选条目字节时，`archive_entries` 消耗 MUST 与本次请求实际打开容器的总条目数呈线性关系，MUST NOT 按条目序号重复全表扫描中央目录。该线性读取 MUST NOT 绕过单次请求自身对所达容器的目录验证，MUST NOT 改变结果项、分页游标、覆盖率、取消停止边界或缓存计费一致性；显式 `EntryReadMode::Direct` 路径保持既有独立定位记账契约。

#### Scenario: Multi-consumer reference query on a medium JAR completes under default task budget

- **WHEN** 调用方在默认单请求预算（无 `FactsCache`）下对包含数百个类的合法 JAR 执行启用多个 consumer 的 `Engine::query` 或 `Engine::declaration_references`
- **THEN** 扫描以 `Complete` 完成，`archive_entries` 消耗与容器条目数呈线性关系而非平方增长，且匹配项与覆盖率与直接读取模式一致

#### Scenario: Explicit Direct read mode retains its standalone accounting contract

- **WHEN** 调用方显式通过 `EntryReadMode::Direct` 接口执行查询或单独调用 `ArtifactSnapshot::read_entry_for_analysis`
- **THEN** 该显式直读路径仍保持既有逐条定位记账语义，不受默认线性扫描路径影响
