## ADDED Requirements

### Requirement: Bounded symbolic method bytecode disassembly

系统 SHALL 提供受 `Budget` 计费的符号化方法字节码反汇编能力，复用现有 classfile 与方法体解码产出助记符、已解析常量池符号或字面量、分支/switch 目标 BCI、局部槽位及 `LocalVariableTable` 名称、异常处理器表与确定性可读文本。对 `abstract`/`native` 等无 `Code` 方法 MUST 明确返回无代码拒绝状态；遇非法指令、预算耗尽或取消时 MUST 返回可靠已解码前缀、停止位置与非 `Complete` 状态。

#### Scenario: Disassemble a concrete method with resolved symbols and branch targets

- **WHEN** 调用方对含常量池调用、条件跳转、switch 与异常表的方法请求符号化反汇编
- **THEN** 响应以 `Complete` 返回每条指令的 BCI、助记符、解析后的目标类/方法/字段或字面量、绝对跳转目标 BCI、异常表及可读文本，且不触发 IR 或 Java 反编译

#### Scenario: Disassemble a method without Code attribute

- **WHEN** 调用方对 `abstract` 或 `native` 方法请求符号化反汇编
- **THEN** 操作返回明确的无 `Code` 拒绝错误码，不伪造空指令流

#### Scenario: Truncated or unknown opcode preserves prefix and stops honestly

- **WHEN** 方法字节码含未知操作码或解码中途触及预算/取消边界
- **THEN** 响应保留已解码的可靠符号指令前缀、停止位置与非 `Complete` 执行状态，不猜测后续指令边界
