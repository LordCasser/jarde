## ADDED Requirements

### Requirement: Multi-catch and structured TWR with enclosing catches preserve exception semantics

当字节码表达多异常捕获（含搭配 `finally`）且各异常类型经继承层次证明两两不存在父子关系、异常表顺序一致且捕获参数在处理器内未被重新赋值时，恢复流程 SHALL 还原合法的多异常捕获并拒绝含父子关系、未证层次或重赋值参数的合并。对含分支/抛出主体与结构化外层 `catch` 的 `try-with-resources`（兼容 JDK 8 与 JDK 9+ 形态），恢复流程 SHALL 保留关闭顺序、主异常与压制异常语义及资源作用域边界。

#### Scenario: Multi-catch with finally and local cleanup compiles and matches original execution

- **WHEN** 方法在 `try` 内抛出多种互无父子关系的受检或非受检异常、由同一多异常处理器捕获并在 `finally` 中操作外层局部变量后返回最终结果
- **THEN** 恢复产物 SHALL 保留完整多异常捕获、`finally` 清理与返回路径，经重编译执行后各异常分支返回值与原始类一致

#### Scenario: Subtype pair or reassigned catch parameter refuses union multi-catch

- **WHEN** 共享同一异常处理器入口的异常列表包含存在父子关系的异常类型，或在处理器体内对捕获参数槽再次赋值
- **THEN** 恢复流程 MUST 拒绝将其合并为单个 `|` 多异常捕获子句，且 MUST NOT 生成因异常已被捕获而编译失败的顺序重复捕获

#### Scenario: Branching TWR with structured enclosing catch preserves suppressed exceptions across compilers

- **WHEN** `try-with-resources` 主体包含条件抛出且外层带有含分支逻辑的 `catch`（无论由 JDK 8 还是 JDK 9+ 编译器生成）
- **THEN** 恢复产物 SHALL 正确还原资源关闭与主/压制异常关系，且资源与外层捕获复用同一本地槽时仍可重编译并与原类输出一致

### Requirement: Conditional and unconditional abrupt finally blocks preserve override semantics

当 `finally` 的正常副本与异常副本在控制流结构、副作用和提前退出上同构（含条件分支提前 `return`/`throw`、无条件提前终止、仅抛异常 `try` 以及嵌套在外层 `try/catch` 内）且未读取被捕获异常时，恢复流程 SHALL 还原该 `finally`；对无条件终止 `finally` 还 MUST 确认不会导致后续语句或循环更新不可达。非同构副本、读取捕获异常或静默吞掉异常的处理器 MUST 被拒绝。

#### Scenario: Conditional abrupt finally overriding return or throw inside outer catch matches execution

- **WHEN** `try` 内的 `return` 或 `throw` 经过条件分支可提前 `return`/`throw` 的 `finally`（包括嵌套于外层 `try/catch` 内）
- **THEN** 恢复产物 SHALL 保留 `try` 副作用与条件覆盖行为，重编译执行在覆盖与不覆盖两种分支下的返回值和副作用顺序均与原始类一致

#### Scenario: Non-isomorphic finally or unreachable trailing statement is refused

- **WHEN** 异常路径 `finally` 副本读取捕获异常对象或与正常路径副作用/返回值不同构，或无条件终止 `finally` 后存在可达后续语句或循环更新
- **THEN** 恢复流程 MUST 拒绝将其折叠为该 `finally` 结构，不得产出改义或因不可达语句而编译失败的源码

### Requirement: Nested loop transfers across fragmented exception guards preserve cleanup and target ownership

当嵌套循环内包含分段 `try/catch/finally`，且离开 `try` 或 `catch` 的每条正常跳转边均完整执行同构的 `finally` 清理副本后再转向目标外层循环的 `continue`、`break` 或正常合流点时，恢复流程 SHALL 消除多跳捕获合流引起的误报不可归约，并准确还原带标签或不带标签的 `break`/`continue`；绕过 `finally` 清理或跳入保护区中段的边 MUST 被拒绝。

#### Scenario: Labeled break and continue from inner loop through try-catch-finally execute identically

- **WHEN** 嵌套循环的内层循环位于 `try/catch/finally` 保护区内，并经各自的 `finally` 清理副本执行指向外层循环的 `continue` 与 `break`
- **THEN** 恢复产物 SHALL 还原正确的内外层标签跳转与清理执行次数，经重编译执行后在所有分支输入下与原始类行为一致

#### Scenario: Jump bypassing finally cleanup or targeting protected interior is refused

- **WHEN** 循环内的跳转边直接离开 `try` 或 `catch` 保护区而未执行同构 `finally` 清理，或从外部跳入保护区内部基本块
- **THEN** 恢复流程 MUST 拒绝将其归约为结构化 `break`/`continue`，不得在重编译产物中凭空注入额外清理或破坏控制流等价性
