## ADDED Requirements

### Requirement: Proved private instance lambda helpers yield recompilable class source

当同类私有实例伴生的 LambdaMetafactory 调用与其用途已证明，类源码 SHALL 保留接收者、捕获与调用行为，并处理伴生声明的源码重编冲突。只有表达式体已完整呈现且声明无其他用途时，才能省略伴生。物理成员证据 MUST 仍可查询。

#### Scenario: A virtual handle targets a private companion on the current receiver

- **WHEN** 已恢复的 lambda 通过虚调用句柄在当前 `this` 上调用同类私有合成实例伴生，且完整用途可呈现
- **THEN** 类源码 SHALL 可重编，保留捕获值、SAM 参数绑定和行为；即使源码省略伴生声明，物理报告和相关来源 MUST 保留

#### Scenario: The receiver or companion's uses cannot be proved

- **WHEN** 接收者、私有目标或其完整用途未获证明，包括仍需核对其他 nestmate 的使用，或事务无法提交
- **THEN** 类源码 MUST 保留既有保守呈现或停止语义，不得只省略声明或只改写相关站点