## MODIFIED Requirements

### Requirement: Ordinary named handlers retain their declared clauses

已证明的普通具名处理器 SHALL 按异常表保护范围、类型与顺序呈现。保护范围相同且共用入口的不同类型在合法时 SHALL 使用一个多重 `catch`。闭合的嵌套范围 SHALL 各自保留其内部处理器、尾部和延续。无法证明的保护路径 MUST 保留可定位的缺口；已被资源、监视器或 `finally` 证明认领的合成处理器随所属结构呈现。

#### Scenario: A proved ordinary handler protects a call

- **WHEN** 调用在已证明的普通具名 `try` 内，且它的全部异常边都由这个组合处理
- **THEN** 恢复 SHALL 在原保护范围内呈现该调用，保留其处理器类型及范围，不能沿异常边把 handler 当成正常后继

#### Scenario: The body alone has no throwing instruction

- **WHEN** 普通具名处理器由物理异常表声明，其范围没有可抛指令
- **THEN** 恢复 SHALL 按已证明的结构呈现该子句，或说明缺口。只有另一项清理或等价消除证明完整解释该行时，才 MAY 省略其显式源码表示

#### Scenario: An independently complete field write precedes the protected range

- **WHEN** 一次可呈现的字段赋值及其全部操作数在具名 `try` 的保护范围之前完成
- **THEN** 赋值 SHALL 在 `try` 前呈现一次，原具名处理器与其保护体 SHALL 保持

#### Scenario: A saved value precedes the protected range

- **WHEN** 值的求值和绑定在具名 `try` 的保护范围之前完成，其所在块同时包含该保护范围的入口
- **THEN** 恢复 SHALL 在 `try` 前保留一次求值和其可定位来源，保持该绑定的词法作用域。该求值抛出的异常 SHALL 按原异常表传播。未证的前缀操作 SHALL 在原保护边界外保留可定位的缺口
