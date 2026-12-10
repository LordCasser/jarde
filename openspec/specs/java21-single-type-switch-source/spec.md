# java21-single-type-switch-source Specification

## Purpose

约定独立的 Java 21 源码目标，以及单类型臂、单 String 守卫、双基本类型数组臂和独立 null 分支的 switch 表达式恢复条件、可观察行为和回退。

## Requirements

### Requirement: Java 21 source target preserves the selected definition

公开恢复 SHALL 接受 Java 21 源码目标。独立声明的运行时环境 SHALL 继续决定物理类、成员与共同依赖的选择。

#### Scenario: Selecting Java 21 source does not change physical identity

- **WHEN** 同一运行时环境分别请求 Java 17 和 Java 21 源码
- **THEN** 结果 SHALL 保留相同的物理绑定并分别回显源码目标

### Requirement: A proved single type switch preserves dispatch and null behaviour

Java 21 源码目标的 `Object` 选择器、一个已证类型臂与独立默认臂均证明产生整数常量并返回时，系统 SHALL 呈现直接返回的类型模式 switch。匹配、未匹配、null 的现有行为、局部绑定及来源 SHALL 保留。

#### Scenario: The type case and default are proved

- **WHEN** 类型派发、选择器空检查及成功臂绑定已由真实字节码证明
- **THEN** 结果 SHALL 发射类型模式，匹配与默认返回保持原值，null 保持原异常

#### Scenario: This source form is unsupported or unproved

- **WHEN** 源码目标无法表达该模式，或遇到任一未证关系
- **THEN** 结果 MUST 保持现有适用呈现或明确拒绝

### Requirement: A proved pair of primitive-array patterns preserves the type switch result

针对 Java 21 源码目标，`Object` 选择器的两个不同基本类型数组模式和独立默认分支均证明直接返回整数常量时，恢复 SHALL 呈现两条数组模式及默认分支，保留匹配顺序、数组类型、局部绑定、物理来源和 null 行为。

#### Scenario: Each array label reaches its own constant result

- **WHEN** 两个不同基本类型数组标签各有确定的类型检查、绑定和整数结果，并且默认分支独立
- **THEN** 呈现 SHALL 保留两种匹配及未匹配的值，null SHALL 保留原异常

#### Scenario: The pattern or dispatch cannot be proved

- **WHEN** 标签、绑定与其派发关系无法证明，或当前源码目标无法表达类型模式
- **THEN** 恢复 MUST 保持已有适用呈现或可定位的拒绝

### Requirement: A proved independent null case preserves its own result

针对 Java 21 源码目标，`Object` 选择器的一个类型模式、独立 null 分支和独立默认分支均证明直接返回整数常量时，系统 SHALL 呈现三条分支，保留选择器求值、各自结果、类型绑定和物理来源。

#### Scenario: Null and unmatched references have distinct paths

- **WHEN** null 与类型标签各自派发到已证分支，其他引用独立派发到默认分支
- **THEN** null、匹配和未匹配输入 SHALL 分别得到原结果

#### Scenario: The null dispatch or source form is unproved

- **WHEN** null 的实际派发无法证明，或源码目标无法表达该模式
- **THEN** 结果 MUST 保持现有适用呈现或可定位的拒绝

### Requirement: A proved single String guard preserves the restart result

针对 Java 21 源码目标，`Object` 选择器的单个 `String` 模式、绑定上的 `isEmpty()` 守卫及独立默认分支证明返回整数常量时，系统 SHALL 呈现类型模式和 `when`，保留选择器求值、守卫、结果、null 异常及物理来源。

#### Scenario: The guard and default are proved

- **WHEN** 匹配类型且守卫为真时走类型结果，守卫失败和未匹配时均走独立默认结果
- **THEN** 源码 SHALL 保留上述结果，守卫只在类型匹配后执行，null 保持原异常

#### Scenario: The guard or its restart is unproved

- **WHEN** 守卫的绑定、调用、条件或失败后的派发无法证明，或无法证明当前源码作用域能准确引用类型
- **THEN** 恢复 MUST 保持已有适用呈现或可定位的拒绝

### Requirement: Proved Java 21 record pattern switches preserve component deconstruction and MatchException semantics

当 Java 21 `SwitchBootstraps.typeSwitch` 表达式（支持 `Object` 与非 `Object` 密封选择器）匹配已证 `record` 组件清单，且各组件访问器被单指令 `catch (Throwable t) { throw new MatchException(t.toString(), t); }` 合成处理器保护（含提取公因子嵌套分支、原始类型动态引导参数、广度优先嵌套记录解构与 `when` 守卫）时，恢复流程 SHALL 还原记录模式表达式并仅在密封穷尽证明成立时省略合成 `MatchException(null, null)` 默认分支；用户自定义 `catch`、非访问器调用或未证密封默认分支 MUST 拒绝。

#### Scenario: Record pattern switch with guards, nested deconstruction, or sealed exhaustiveness executes identically

- **WHEN** 方法使用 Java 21 `switch` 表达式进行带 `when` 守卫的公因子记录模式、无环引用组件记录模式、广度优先嵌套记录解构或密封接口穷尽匹配（含自定义抛异常访问器触发 `MatchException`）
- **THEN** 恢复产物 SHALL 还原合法 Java 21 记录模式表达式，经 `javac --release 21` 重编译执行后各分支输出与异常类型/cause 均与原始类一致

#### Scenario: Custom catch body, non-accessor call, or unproved sealed default is refused

- **WHEN** `typeSwitch` 分支在访问器 `try` 内混入非访问器调用、`catch (Throwable)` 包含自定义副作用或自定义 `MatchException` 消息字面量，或非密封选择器的默认分支抛出 `MatchException(null, null)`
- **THEN** 恢复流程 MUST 拒绝将其归约为记录模式或省略 `default` 分支，不得丢失异常逻辑或改变可编译性
