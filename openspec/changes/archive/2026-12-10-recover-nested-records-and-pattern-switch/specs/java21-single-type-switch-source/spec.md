## ADDED Requirements

### Requirement: Proved Java 21 record pattern switches preserve component deconstruction and MatchException semantics

当 Java 21 `SwitchBootstraps.typeSwitch` 表达式（支持 `Object` 与非 `Object` 密封选择器）匹配已证 `record` 组件清单，且各组件访问器被单指令 `catch (Throwable t) { throw new MatchException(t.toString(), t); }` 合成处理器保护（含提取公因子嵌套分支、原始类型动态引导参数、广度优先嵌套记录解构与 `when` 守卫）时，恢复流程 SHALL 还原记录模式表达式并仅在密封穷尽证明成立时省略合成 `MatchException(null, null)` 默认分支；用户自定义 `catch`、非访问器调用或未证密封默认分支 MUST 拒绝。

#### Scenario: Record pattern switch with guards, nested deconstruction, or sealed exhaustiveness executes identically

- **WHEN** 方法使用 Java 21 `switch` 表达式进行带 `when` 守卫的公因子记录模式、无环引用组件记录模式、广度优先嵌套记录解构或密封接口穷尽匹配（含自定义抛异常访问器触发 `MatchException`）
- **THEN** 恢复产物 SHALL 还原合法 Java 21 记录模式表达式，经 `javac --release 21` 重编译执行后各分支输出与异常类型/cause 均与原始类一致

#### Scenario: Custom catch body, non-accessor call, or unproved sealed default is refused

- **WHEN** `typeSwitch` 分支在访问器 `try` 内混入非访问器调用、`catch (Throwable)` 包含自定义副作用或自定义 `MatchException` 消息字面量，或非密封选择器的默认分支抛出 `MatchException(null, null)`
- **THEN** 恢复流程 MUST 拒绝将其归约为记录模式或省略 `default` 分支，不得丢失异常逻辑或改变可编译性
