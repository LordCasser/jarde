# source-maps Specification

## Purpose
让 Java 输出中的每个声明、表达式和诊断都能回到原始 class、method、BCI 或 metadata 证据，并在无 debug 信息时保持稳定可复核的命名。

## Requirements

### Requirement: Deterministic names and scopes

变量和成员显示名 SHALL 优先采用可信 MethodParameters/LVT/Signature 证据，并结合 descriptor、SSA usage 和作用域校验；缺失证据时 MUST 使用稳定的 `argN`/`localN` 等名称，避免关键字和冲突。

#### Scenario: Slot reuse across ranges

- **WHEN** 同一个 local slot 在不同 BCI 区间承载不同变量
- **THEN** source map 和 Java AST 建立不同作用域/名称，不把整个 slot 合并成一个变量

#### Scenario: Invalid source identifier

- **WHEN** 原始名称是 Java 关键字、非法标识符或与同作用域名称冲突
- **THEN** formatter 产生确定性安全别名，并保留原始名称 evidence

#### Scenario: A local is defined in both arms and used after the join

- **WHEN** then/else 对同一可恢复变量赋值，合流之后使用该值
- **THEN** 声明 SHALL 位于对所有使用可见的合法作用域，不能只在 then 中声明却在 else 或合流后引用；无 debug 信息不豁免该规则，证据不足时应明确降级

### Requirement: BCI-to-source evidence

系统 SHALL 为恢复片段提供绑定实际物理定义与完整方法身份的 origin 集合；内部始终保留核心判断所需 origin，默认必要结果 MUST NOT 物化完整映射段表，仅在显式请求时按所选范围交付并绑定确切产物身份。

#### Scenario: 按需物化与跨方法来源绑定完整契约

- **WHEN** 恢复过程维护内部 origin 并按请求的可选映射范围物化公开映射
- **THEN** 系统 MUST 满足以下完整契约：

系统 SHALL 为恢复的声明、表达式、语句、异常路径和降级片段提供 origin set，能够映射到原始 BCI/attribute/CP 位置；每个位置 MUST 绑定实际物理定义及适用的完整方法身份，复用既有身份词汇，不能把 BCI 当作跨方法全局键。派生 accessor/lambda 映射 MUST 标注派生关系和覆盖范围。

恢复内部 SHALL 始终保留构造正文、降级和证据判断所需的 origin；默认必要结果 MUST 不构造完整映射段表，并明确区分 `NotRequested`、已请求的 Complete 空映射、Partial、NotPerformed 和不支持。仅在序列化时删掉完整表不满足要求。选择交付映射时，只能物化所选范围及解释它所需的 origin 闭包，并将每个位置绑定到确切 artifact、物理方法、分析配置和当前文本产物；局部范围涉及 accessor/lambda/callee 时，跨方法来源也必须保留各自完整身份。

本 requirement 中公开映射的交付场景以已选择相应映射为条件；未选择时内部 origin 与核心拒绝位置仍保留，完整选择继续交付原有全部映射。

#### Scenario: Accessor-derived field expression

- **WHEN** Java 输出把 accessor 调用呈现为外层字段访问
- **THEN** 映射同时包含 caller 的物理方法/调用 BCI 与 callee 的物理方法/字段 BCI，并标记派生关系；两者 BCI 相等时仍为不同位置，CP index 也按所属定义解释

#### Scenario: Partial method output

- **WHEN** 一个方法只有部分 region 成功恢复
- **THEN** 成功区域和 fallback 区域各自有映射与诊断；representation 可为 Mixed，quality 按区域独立为 Structured、Conservative 或 Fallback；只有扫描未完成时整体 coverage 才为 Partial（验收 A13）

#### Scenario: Default recovery keeps internal origins without a full map

- **WHEN** 调用方请求源码和必要拒绝缺口但未选择完整 source map
- **THEN** 内部判断仍保留所有正文和拒绝所需的 origin，返回结果明确 source-map 为 NotRequested；不得为了证明内部事实而构造完整映射段表，也不得把省略映射误报为空 Complete

#### Scenario: Selected mapping binds the exact artifact

- **WHEN** 调用方选择某一方法或 BCI 范围的 source map
- **THEN** 返回的每个映射绑定当前 snapshot、物理定义、完整方法身份、分析/输出配置和确切正文身份；相同 class 名、签名或 BCI 但不同 artifact 的映射不得复用

#### Scenario: Local range carries cross-method origins

- **WHEN** 所选 BCI 范围的表达式由 accessor、lambda 或 callee 的事实解释，且相关来源位于范围外或另一物理方法
- **THEN** 只交付与所选位置相关的来源闭包，但保留 caller 与 callee 各自的物理方法和 BCI/CP 身份，并标记派生关系；不得把相同 BCI 合并成一个位置

#### Scenario: Mapping stop is separate from body quality

- **WHEN** 正文已经提交而所选映射构造因预算或取消停止，或已请求映射尚未开始便停止
- **THEN** 正文的 representation/content/quality 保持原语义，映射按实际进度单独报告 Partial 或 NotPerformed 及原因，整体 execution 保留真实停止；不能因正文存在把映射说成 Complete，也不能把已请求但中止改成 NotRequested

### Requirement: 成员类家族投影的物理来源

家族源码 SHALL 把根及每个嵌套成员的声明、字段、方法、构造捕获和被投影调用映射到各自的完整物理定义/成员身份与位置。被源码省略的 synthetic 构件 MUST 保留为明确的派生投影事实；两个不同定义中相同的 BCI 或成员索引 MUST NOT 合并为一个来源。根类与 child 的覆盖、停止和方法 source map SHALL 分别可检查，合成的家族文本不得把 child BCI 记成根类 BCI。

#### Scenario: 根与成员 BCI 相同

- **WHEN** 根方法和成员方法都有 BCI 0，成员方法在嵌套源码中呈现
- **THEN** 两处映射 SHALL 保持不同 `PhysicalMethodId`、定义身份与源码作用域；按 BCI 单独查找不得混淆两者

#### Scenario: 捕获字段和隐式首参被投影

- **WHEN** 完整证明允许从家族文本隐藏 synthetic 捕获字段、构造器首参及其写入
- **THEN** 原始字段、物理构造器 descriptor、写入 BCI 与源级 `Outer.this`/成员构造位置 SHALL 能由派生关系交叉追溯，而不是从报告中消失

#### Scenario: child 停止或证明拒绝

- **WHEN** child 方法恢复或家族投影停止/拒绝
- **THEN** 根与 child 已完成的物理成员报告和各自覆盖 SHALL 保留，家族文本与执行状态 MUST NOT 将缺失的 child 来源报告为根类完整来源

### Requirement: 词法 super 桥投影的双端来源

每处由物理 `access$` 方法桥投影的 `Outer.super` 表达式 SHALL 同时保留成员调用点的完整物理方法/BCI、桥定义的完整物理方法及其 `invokespecial` BCI、目标 `MethodRef` 与解析后的目标物理方法身份，并标注派生关系。只有源码声明可按完整闭包省略该 helper；物理桥、参数和方法体 MUST 留在报告中。不同物理定义的相同 BCI MUST NOT 合并。

#### Scenario: 一个桥被两个成员调用点使用

- **WHEN** 两个已证明的成员调用点都投影为词法 super 调用
- **THEN** 两处源码表达式 SHALL 分别指回各自 caller BCI，同时都能追到同一个准确的桥定义与桥内 `invokespecial` BCI

#### Scenario: 桥投影拒绝

- **WHEN** 任何调用点或桥体无法证明而家族保持物理呈现
- **THEN** 原桥与调用点 SHALL 仍以各自完整方法身份和 BCI 留在 source map/拒绝报告，不能只有一个合成的 `Outer.super` 来源
