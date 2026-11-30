# A.1 请求内事实供给验证

`HeaderDemandScope` 借用原解析环境。选举记录以发起 loader 和内部类名查询，选中的物理事实由定义 loader 和物理定义标识。缓存命中前检查预算与取消。干净缺失和停止允许后续重新发起，成员解析分别记录实际新读与本次消费的物理依赖。

`s53_recovery_fact_entry_parity` 经 `Engine::recover_method`、`Engine::recover_all` 和 `Engine::class_source` 分别核对父类字段写、引用重载、接口 `super` 和已声明泛型正文。三入口在同环境下对这些样本产生一致的语句与来源。DT29 的三个字段写和 `flow/Child.knownFlow` 的 `List<Foo>` 局部声明在旧单方法及批量入口缺失，接入共同供给后四项通过。已声明泛型正文只有在不依赖类级事务时才可单独发布。

`class_source` 的 bridge 回归在最终接线后通过原类头计数断言。依赖预算不足时，DT29、EM11 与接口 `super` 的公共入口回归核对原始停止原因、可靠前缀和后续工作停止。未认证预览与产物绑定边界由 `s1_recovery_input_origin` 和 `d3_artifact_binding` 验证。环境身份变更由 `s1_environment_identity` 对照。

用 `--features test-support` 单线程连续验证，根包库通过 333 项，Java 库通过 691 项并有 2 项原有忽略，JVM 库通过 278 项。`d3_artifact_binding`、`s38`–`s41`、`s46`、`s51`–`s53` 的最终批次共通过 36 项。批量复用、串行、并行、取消和交付门共通过 27 项。两方法同类样本中，重复依赖只计费一次，首方法局部停止后第二方法仍能完成证明。格式检查通过。每项 Cargo 验证后完成 `cargo clean --offline`。

## 固定语料计费

使用和 [A.0](verification-s52.md) 相同的 bcprov JAR、OpenJDK 23.0.1 与默认任务预算。逐类记录来自 `s40` 的同一 59 类请求表。

| 分区与指标 | A.0 | A.1 |
| --- | ---: | ---: |
| 开发集 `AnalysisSteps` | 5,000,858 | 5,938,083 |
| 开发集 `IrItems` | 4,966,490 | 5,199,434 |
| 开发集 `ArchiveEntries` | 1,055,612 | 764,843 |
| 开发集 `ReadBytes` | 4,159,035 | 945,941 |
| 开发集 `ClassHeaders` | 887 | 498 |
| 开发集 `MethodBodies` | 563 | 640 |
| 保留集 `AnalysisSteps` | 391,190 | 386,681 |
| 保留集 `IrItems` | 69,047 | 68,349 |
| 保留集 `ArchiveEntries` | 127,396 | 98,224 |
| 保留集 `ReadBytes` | 758,092 | 220,195 |
| 保留集 `ClassHeaders` | 110 | 63 |
| 保留集 `MethodBodies` | 33 | 33 |

开发集多处理的 77 个方法体全部来自 `ECCurve`、`Tnaf`、`ECPoint`、`ECFieldElement` 和 `WNafUtil`。另用两版定向探针记录这五类的外层 `execution`、覆盖范围和方法身份。A.0 下五类均因 65,536 个 `ArchiveEntries` 上限报告 `Partial`。A.1 下 `Tnaf` 与 `WNafUtil` 分别在 33,932 和 26,061 个归档条目完成全部方法。另三类完成主类方法体分析并进入或推进嵌套成员恢复，仍在归档条目上限报告 `Partial`。

`s38` 的 59 行中有 3 行发生变化。`Tnaf`、`WNafUtil` 和 `ECCurve` 的恢复报告新增了方法，并保留其中的回退记录。`s39` 的重编和执行矩阵逐项一致。`s40` 保留两分区精确断言，`s41` 保留参数化接口的正例及依赖不足的拒绝边界。
