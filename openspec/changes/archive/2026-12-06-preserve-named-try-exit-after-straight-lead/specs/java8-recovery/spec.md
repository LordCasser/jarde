## MODIFIED Requirements

### Requirement: A named try exposes its proved normal continuation origin

已恢复的平坦普通具名 `try` 与其 handler 共享已证明的正常续接时，来源映射 SHALL 把承载该续接的正文转移指令关联到 `try` 语句及实际物理方法。

#### Scenario: A range-end transfer skips its normally completing handler

- **WHEN** 单块保护体在物理保护范围末端跳过其具名 handler，正文和 handler 沿各自普通边进入同一续接
- **THEN** `try` 语句的来源 SHALL 涵盖该转移，保留保护区、handler 和后续效果的控制流

#### Scenario: A straight lead precedes the protected range in the same basic block

- **WHEN** `try` 前的指令在同一物理基本块内顺序进入保护范围，正文末端跳转和具名 handler 正常完成至同一续接
- **THEN** `try` 的来源 SHALL 涵盖该跳转，并保留前缀语句的独立来源及其在当前保护范围外的执行位置

#### Scenario: The two paths have different control destinations

- **WHEN** 正文与 handler 的续接尚未证明相同，或正文转移另有已证明的控制流含义
- **THEN** 这一来源选择 MUST 保留现有控制归属及其可定位事实，并避免将该指令归给未证明的 `try` 正常续接
