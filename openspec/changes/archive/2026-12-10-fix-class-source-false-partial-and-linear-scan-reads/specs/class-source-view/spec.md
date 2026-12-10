## ADDED Requirements

### Requirement: Non-anonymous allocations do not degrade class source execution

单类源码视图的匿名类折叠通道 MUST 仅以根类 `InnerClasses` 属性中的匿名类结构证据（目标类匹配且无内部名）作为候选准入条件。普通类、具名内部类或局部类的构造返回 MUST 保持匿名投影 `Absent`，MUST NOT 产出 `anonymous_typed_nesting_unproved` 拒绝、不得将整类 `execution` 降级为 `Partial`，且不得阻塞后续 `@Override` 或常量名等类级投影通道。

#### Scenario: Ordinary factory return keeps execution Complete and preserves overrides

- **WHEN** 一个非匿名普通类含单处直接返回普通构造表达式（如工厂方法 `return new Self(...)`）且其全部方法体成功恢复
- **THEN** 匿名投影状态为 `Absent`，顶层 `execution` 为 `Complete`，类级 `@Override` 注解等后续投影正常执行，且 CLI 返回码为 `0`

#### Scenario: Coexisting ordinary factory return does not suppress a genuine anonymous child

- **WHEN** 同一类既包含一个普通类构造返回方法，又包含一个在 `InnerClasses` 中声明为匿名类的直接返回方法
- **THEN** 仅真实匿名类分配进入匿名投影候选并按既有证明规则处理，普通类构造返回不会造成候选数冲突

#### Scenario: Malformed anonymous InnerClasses row still enters refusal path

- **WHEN** 类中分配目标在根类 `InnerClasses` 中存在无内部名的匿名类记录但结构证明不满足（如重复行或非法外部类）
- **THEN** 该分配仍进入匿名投影证明并如实给出 `Refused` 状态与对应诊断，不发布半投影源码
