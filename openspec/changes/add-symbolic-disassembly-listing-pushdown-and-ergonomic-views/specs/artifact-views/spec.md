## ADDED Requirements

### Requirement: Class navigation listing supports pushdown filtering and bounded pagination

系统 SHALL 为类候选列举与类声明列举提供显式过滤条件（前缀、包名、子串）与基于 `(offset, limit)` 的分页下推入口，并在物理枚举顺序内返回当前页、范围内候选总数、`has_more` 与下一页偏移。采用候选路径前置过滤的声明列举 MUST 仅读取命中过滤且位于分页窗口内的类头（至多额外探测一条以判定 `has_more`），MUST NOT 为被过滤掉或超出页尾的候选支付无谓类头读取预算；相同物理定义在不同 origin 下仍保持独立。

#### Scenario: Prefix-filtered paginated declaration listing only reads matching page headers

- **WHEN** 调用方对含数百个类的归档指定包前缀过滤与 `limit = 10` 调用分页类声明列举
- **THEN** 响应以 `Complete` 返回至多 10 条匹配声明、`has_more` 与下一页偏移，且实际读取并计费的 `class_headers` 仅覆盖命中页所需候选而非全包所有类

#### Scenario: Subsequent page advances deterministically without duplicates or gaps

- **WHEN** 调用方按上一页返回的 `next_offset` 连续拉取直至 `has_more == false`
- **THEN** 各页拼接结果与无分页全量过滤结果在物理顺序、身份与数量上完全一致
