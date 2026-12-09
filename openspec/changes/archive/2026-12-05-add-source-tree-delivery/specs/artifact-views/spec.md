## ADDED Requirements

### Requirement: An exported source tree accounts for every physical definition

导出源码树时，请求物理范围内的每个类定义 SHALL 在交付 manifest 中各有一条记录，并 MUST 带明确结果：已写出、折叠进其所属 owner、因路径或冲突被拒、类读取失败、I/O 失败、因停止未处理。多个物理定义映射到同一相对路径时 MUST NOT 覆盖先写出的文件：消歧策略 MUST 给后到者分配不同路径并标记该事实，拒绝策略 MUST 保留先到者并把后到者记为被拒。相对路径 MUST 由声明类名与物理来源（嵌套层级、版本变体）派生，MUST NOT 依运行时选择合并。

#### Scenario: Duplicate definitions follow the declared path policy

- **WHEN** 同一归档含两个声明同名的类定义，分别以消歧与拒绝策略导出
- **THEN** 消歧策略下两条记录都是已写出、路径不同、后到者被标记为已消歧并伴随重复路径诊断；拒绝策略下先到者已写出、后到者记为被拒，且整体执行为非完成

#### Scenario: A proved nested class folds into its owner unit

- **WHEN** 一个已被证明与外层同一源码单元的嵌套类在范围内
- **THEN** 外层文件写出后，该定义记成折叠并指向外层路径，外层单元列出该定义，磁盘上没有它的独立文件；后续交付停止时保留这条折叠记录

#### Scenario: Nested containers and multi-release variants keep distinct paths

- **WHEN** 请求范围含嵌套 JAR 中的类与同一类名的 MR 版本变体
- **THEN** 每个物理定义得到不同的相对路径，嵌套条目的路径含其容器层级，版本变体路径含版本段；未请求资源时每个资源记录为省略且不创建资源目录

### Requirement: Source tree delivery reports completion only when nothing was refused

交付结果 SHALL 只在范围内没有任何条目被拒、未确认或失败时报告完成；路径穿越或非 UTF-8 路径、写文件失败、预取消与预算耗尽 MUST 使结果保持非完成并附诊断。输出文件 MUST 以不覆盖既有文件的方式创建；已存在的目标文件 MUST 保持原样并记为该单元 I/O 失败。资源复制 MUST 只在显式请求时发生，逐字节按输出字节预算计费，MUST NOT 执行任何条目或生成构建脚本。交付完成 MUST NOT 被读成可重构建项目或与原字节码运行等价。

#### Scenario: A traversing entry is refused without escaping

- **WHEN** 归档内含 `../` 形式的资源条目并请求复制资源
- **THEN** 该条目记为被拒、输出目录之外不产生任何文件、其余条目仍然交付，整体执行为非完成

#### Scenario: Pre-cancelled delivery writes nothing

- **WHEN** 请求在开始前已被取消
- **THEN** 不写出任何文件、单元记录为空、执行为取消

#### Scenario: Output budget stops before the first write

- **WHEN** 输出字节预算不足以写出第一个类文本
- **THEN** 目标文件不存在，整体执行为非完成并如实报告停止

#### Scenario: An existing target file is never overwritten

- **WHEN** 输出目录中已存在与目标同名的文件
- **THEN** 该文件内容保持原样，对应单元记为 I/O 失败，整体执行为失败

#### Scenario: Named source tree reports preserve existing files

- **WHEN** 源码树命令的主报告或辅助 manifest 指向已有文件，包括本次已写出的源码单元
- **THEN** 命令报告该输出无法交付，保留已有文件及已交付的源码单元。辅助 manifest 失败时，标准输出或可用的主报告文件仍交付同一份库结果

#### Scenario: A stopped delivery keeps its status when the report is unfunded

- **WHEN** 库交付因预算中断，命令的主报告也无法获得输出额度
- **THEN** 命令以未完成状态退出并报告额度不足，保留已交付的源码单元，主报告目的地不因这次拒绝而写入

### Requirement: Repeated delivery of the same input is identical

同一输入与同一配置的两次导出 SHALL 产生除耗时字段外完全相同的 manifest，包括条目顺序、相对路径、每个单元的结果与计数；排序 MUST NOT 依赖哈希遍历顺序。

#### Scenario: Two deliveries produce one manifest

- **WHEN** 同一归档以同一请求导出到两个不同输出目录
- **THEN** 两份 manifest 除耗时字段外完全相同
