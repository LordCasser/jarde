# Proposal

> **当前主线状态（2026-11-26）**：截至 `0a0be584`，主线已完成 **45/65** 项任务并经实测收据验收（`S0`、`S1` 2.1–2.14、`S2a`、`S2b-3.8`、`S3a`、`S3b`、`S4` 5.1–5.6、`S5-6.1`）；工作区在途改动正推进 `S5-6.2`。后续按 [design D14](design.md#d14-逐级分层抽象按职责目录拆分与结构化单遍发射契约) 顺序收敛：`A.0 收口在途 6.2 → A.1 请求内只读解析范围与事实端口底座 + A.2 清零 guard 定长偏移表 → B 补齐 S2b (3.4–3.5) / C 结构化类单元与 S5 (6.3–6.9，同步收口 E7 类级所有权) → D 方法构建四阶段目录解耦 (E5) → E.0 修复 bulk 关闭协议 (E2) → E.1–E.3 完成 S6 (7.1–7.7) → F 跨阶段收尾 (8.1–8.3)`。具体语法长尾按 [design D13](design.md#d13-语法恢复问题先记录架构变更后复核) 在架构稳定后复核实施。

## Why

Jarde 已具备按需读取、物理身份、CFG/SSA、预算和保守降级基础，但恢复语义曾分散在门面、类型特例、区域 walker 和字符串替换式类级投影中；新增 lowering 或跨成员组合易产生跨层特判与门面膨胀。本变更以逐级分层的共享机制闭合变量合法化、求值顺序、区域组合、结构化类单元投影与按需查询组合，并以完整类重编执行和固定真实包验证净收益。

## What Changes

- **机制级基线与验收分母（S0，已验收）**：分开物理记录、含 Code、runtime 绑定、实际尝试恢复和完整类编译分母；隔离 holdout 与原 class 执行对照，分别测量取消 token、sink stop、预算停止及峰值保留成本。
- **恢复输入与执行边界（S1，已验收）**（**BREAKING**）：
  - 分离运行时选择配置 `RuntimeProfile` 与输出语言配置 `SourceTarget`，库与薄 CLI 同步；
  - 补全 `EnvironmentIdentity` 中全部参与 domain/root/provider 声明，恢复证据绑定区分格式、解析/恢复语义版本和构建来源；
  - 原始 MUTF-8 名称/descriptor 在恢复边界保持无损字节身份，底层预览输入与 Engine 可信绑定隔离。
- **共享源码类型与变量合法化（S2a 已验收，S2b 待收口 3.4–3.5）**：统一槽生命周期拆分、声明支配与 definite assignment、phi 同时复制、已声明泛型沿继承路径传播及最具体重载约束。
- **顺序恢复基线与原子表达式糖化（S3a / S3b，已验收）**：先保留求值次数、旧值、窄化与异常位置一致的顺序语句基线，再在有效基线上做局部原子糖化。
- **区域归属与出口组合（S4，已验收）**：以 `RegionSummary` 闭合账户核对块归属、正常/非局部出口与有序异常归属，并在 2 MiB 默认线程栈下保证深图可报告停止（[verification-s4.md](verification-s4.md)）。
- **结构化类级共同提交与整类来源（S5，6.1 已验收，6.2–6.9 进行中）**：由 `jarde-java` 唯一持有类级语义与结构化 `ClassUnit` / `CandidatePlan`，共同核对泛型连通分量、synthetic 可观察域隐藏、多创建点嵌套类与字段初始化效果顺序，经单遍 `Emitter` 同步写出源码与绑定整份类文本的 `ClassSourceMap`。
- **显式查询—解析—源码交付组合（S6，待进入）**：提供 typed 分阶段请求（结构筛选 → 声明解析或有界派发 → 按需源码交付）与完整环境/语义版本绑定的分页游标，保持独立物理 query 边界。

### Stages and prerequisites

| 阶段 | 共享机制 | 前置 | 当前状态 |
| --- | --- | --- | --- |
| S0 | 机制基线、端口观测与回归分类 | 固定输入与测量协议 | **已验收**（9/9） |
| S1 | 有限的恢复输入、raw 身份、typed stop 与环境绑定 | S0 / A0.1–A0.3 | **已验收**（14/14，A1.1–A1.7） |
| S2a | SSA 到源码变量合法化 | S1 / A1.7 | **已验收**（6/6，A2.5） |
| S3a / S3b | 保持求值顺序的恢复基线与原子表达式糖化 | S2a / A2.5 | **已验收**（8/8，[verification-s3b.md](verification-s3b.md)） |
| S2b | 已声明泛型继承传播与重载最终声明消费 | S2a + D14 请求内解析底座 | `3.8` 已对账（[verification-s38.md](verification-s38.md)），**待收口 `3.4–3.5`** |
| S4 | 区域归属、异常对账与出口组合合同 | S2a/S2b-3.8、S3 | **已验收**（6/6，[verification-s4.md](verification-s4.md)） |
| S5 | 结构化类单元共同提交、类级所有权收口与整类来源 | S1–S4 + D14 | `6.1` 已验收，**`6.2–6.9` 进行中**（同步收口 E7） |
| S6 | 显式查询—解析—源码交付组合与批量故障总门 | S1、S5、E2 | **待进入**（`7.1–7.7`） |

### Non-goals

- 不承诺全部 JVM 字节码可恢复为可重编译 Java，不把 JADX 输出或通过样例数当作语义等价证明。
- 本提案实施域保持 JVM CLASS/JAR/WAR；Dex、任意不可约 CFG、完整 Java 泛型类型推断求解器、反射/框架全程序推断和 Java 17/21+ 现代语法源码恢复单独规划。
- 不新增持久数据库、通用查询 DSL、动态 pass/plugin 框架、跨请求有状态公共 Session 或推测性第 7 个 crate（单次请求内借用输入与环境的只读解析范围句柄 `HeaderDemandScope<'a>` 属于内部按需复用，不属于跨请求公共 Session）；不自动执行目标代码或下载目标依赖。
- 不把 IR/AST 纳入跨请求缓存；优先复用请求内事实。
- 不将测试运行原流、构建日志或日常检查点流水账写入 `spec.md` 或随归档并入主规格。

## Capabilities

### New Capabilities

无新增顶层 capability；增量落入已有能力规格。

### Modified Capabilities

- `java8-recovery`：独立源码目标、三入口同环境证明一致性、证据绑定、变量/类型约束、效果与异常、区域组合、结构化类单元共同提交、单遍发射及整类来源。
- `demand-resolver`：完整环境身份、请求内只读 Header 载荷保留、显式 Header/Body 需求、循环/未决/停止语义、分层事实复用。
- `query-api`：显式阶段组合及绑定完整环境/语义配置的分页，保持独立物理 query 的现有边界。
- `recovery-validation`：机制收益、零样本定长偏移表放行、固定分母、独立 oracle/holdout、到达恢复层的 fuzz、资源/取消和失败路径验收。

## Impact

- 影响环境身份与恢复 binding、根包编排门面（`src/` 按 [design D14](design.md#d14-逐级分层抽象按职责目录拆分与结构化单遍发射契约) 收敛为 `engine`、`fact_port`、`query_pipeline`、`stop`、`bulk/`）、`crates/jarde-java/src/{ir_facts,region,types,method_build,class_unit,emit}/`、`jarde-jvm` 请求内 Header 解析范围及 `jarde-cli` 薄适配。
- 沿用现有六包单向依赖方向，核心保持纯 Rust、离线、host-agnostic；JADX 固定版本仅作算法与对照参考，不成为运行依赖。
- 无后向兼容包袱，API 与配置变更在对应阶段一次同步库、CLI、示例与测试；独立债务按 [design.md](design.md) 的 E1–E7 边界管理，主规格在全部验收完成后按净行为契约同步。
