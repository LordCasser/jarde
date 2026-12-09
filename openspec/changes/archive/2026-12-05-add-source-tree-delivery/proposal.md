## Why

现有库能按请求恢复单个类的 Java 源码，但没有「把整个归档交付成一棵可浏览、可审计的 `.java` 树」的入口。调用方只能自己枚举物理定义、逐个恢复、自己决定路径与冲突，于是每个调用方都会重新发明一套路径规则，并且很容易在同一路径上静默覆盖另一个物理定义——这正好抹掉本仓库最看重的东西：每个物理 entry 都要有独立身份。

## What Changes

- 新增库侧薄交付操作 `Engine::export_source_tree`：按请求的物理视图范围导出 `.java` 树，并返回机器可读 manifest（`SourceTreeRequest`、`SourceTreeManifest`、`SourceTreePathPolicy`）。
- 交付复用既有 on-demand 操作（类声明枚举、类候选枚举、类源码恢复、entry 读取），不新建调度器、不新建恢复器、不引入隐式缓存。
- 冲突处理成为显式策略：默认按物理身份消歧（每个碰撞者得到不同路径并标记），或严格拒绝第二个占用者且保留先到者。
- 可选资源复制是显式 opt-in，逐字节按输出字节预算计费，不执行、不生成构建脚本。
- 新增薄 CLI 命令 `source-tree` 与 JSON 操作结果，字段与库 manifest 一致。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `artifact-views`：新增三条 Requirement——导出的源码树为请求范围内每个物理定义给出唯一记录且不静默覆盖；交付结果只在没有任何条目被拒/未确认/失败时报告完成；同一输入与配置的重复交付产生相同 manifest。该 capability 已拥有物理/运行时视图分离与嵌套归档布局，路径规则正是物理身份的投影，故契约落在此处而不新建 capability。

## Impact

- 生产改动：新增根 crate 模块 `src/source_tree.rs`，并在 `jarde-cli` 增加 `source-tree` 命令与 `Operation::SourceTree` JSON 结果。根 crate 的 Java 门面只做请求编排与结果适配，不承担证明、准入或源码语义决策，符合既有分层。
- 不新增依赖、不改既有公开模型、不改恢复算法或 `RECOVERY_SEMANTICS` 账本。
- 交付完成（`ExecutionReport::Complete`）只表示范围内每个物理 entry 都已被记账并在预算内干净写出；它 MUST NOT 被读成「可重构建项目」「无外部依赖即可编译」或「与原字节码运行等价」。

## 未成文/假设

- 「manifest 的具体字段布局、schema 版本号与文件命名约定」是实现细节，不写成 Requirement；只要求可观察的记账与诚实性事实。
- 「CLI 与库 manifest 逐字段相同、退出码区分用法错误与预算停止」由 `analysis-contracts` 既有的「任务型 CLI 是库操作的薄适配」契约负责，本 change 只把它作为回归证据。
- 「哪些非 class entry 属于资源」沿用既有物理候选枚举的定义，本 change 不重新定义资源类别。
