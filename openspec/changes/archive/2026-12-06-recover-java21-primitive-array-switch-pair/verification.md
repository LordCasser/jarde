# Java 21 两个基本类型数组模式

## 公开缺口与 JVM 样本

Grok 4.7 Fast 阅读现有单臂入口、单一 bootstrap 参数检查与 AST，给出了 guard restart、null 键和源码支配三个可核对的边界。父级用 JDK 25.0.5.1 `--release 21 -g:none` 生成真实样本。公开 CLI 在 `Object` 选择器的 `int[]`、`long[][]` 与默认分支上报告 `fallback`，`typeSwitch` 在 BCI 11 到达普通动态调用解释并产生 `A04`。其物理 `lookupswitch` 为 BCI 16，两个标签入口为 44 和 54，默认入口为 66，`ireturn` 为 69。

| `-Xverify:all` 输入 | 观测序列 | class SHA-256 |
| --- | --- | --- |
| `ArrayClassifier.classify(Object)` | `47`、`-130`、三个 `521`、`NullPointerException` | `b7e7cf367312307bc25cd8a1ded4b5cd714980029bb8d9e3d99c41e67e6ab731` |
| `RankSpectrum.sample(Object)` | `short[][]` 和 `short[][][]` 分别为 `32766`、`-120031`，五条不匹配路径均为 `913`，null 抛 `NullPointerException` | `6f024c07ccc4e2a46a4d105ee1ebc6ea93fc6d9c7a02207e47e68024a0171890` |
| 仅交换 `ArrayClassifier` 的两个 bootstrap 参数 | 两条原匹配均抛 `ClassCastException`，不匹配为 `521`，null 抛 `NullPointerException` | `3dfd7e8752fec3b73fa5a5db58ad2e043bc3a510a63c1e98aa00e730fbc2cfc4` |
| 将第二个类型标签和它的 `checkcast` 一并改为第一个类型 | 首臂返回 `47`，原 `long[][]` 输入走默认返回 `521`，null 抛 `NullPointerException` | `d473cb6d68585febb4916e0f54e3cf8969da9eb3764949a22c1b070b00864606` |
| `SameResults.measure(Object)` | `char[][]`、`boolean[]` 与默认的三条不同指令均给出 `193`，null 抛 `NullPointerException` | `6a3871f1324dc48f006b19ee14f8fbdd3db900201511b9237a5710f7cb8c30f0` |
| 将 `ArrayClassifier` 的选择器临时槽移到 260 | JDK Class-File API 重算 frame，出现 `aload_w` 与 `astore_w`，JVM 输出与原类逐字一致 | `b9570280c74b0459625eb66b627bd59c450d559ec59c6d1f999549b3fdf38f57` |

JDK 23.0.1 用同样的 `--release 21 -g:none` 分别生成两份逐字一致的基础与变形 class，两份原 JVM 输出也逐字一致。基础、改秩、交换标签等 JDK 25 JVM 输出的摘要为 `0460c638810b2f3ff060dd7a1933a9615feb74d7b81c4fe112222d944da8eb87`、`64455f5fadb0b0df45c5a147b9642d459ceb2226a7325a6ef7e990ef8acc03c4` 和 `d92fb8c21985b6087f4f2b88cfa223a2111c27a5e61a5b9cda50b38ed68601f3`。重复标签与等值返回分别为 `31705f918cbc4404203df374bf5ea6f72158f90db01ada718eecadd41c115b6c`、`20ded9451164256cbf9794ac3ef2fc70066b60d056531670c04c86d04a2f5c2d`。

宽槽变形的派发在 BCI 22，引导键的目标为 48 和 61，`checkcast` 在 52 和 65，默认在 76，`ireturn` 在 79。审查据此要求通过真实派发目标定位臂入口。

## 共享表达式验收

GPT-6 Luna 迁移了有序类型臂表达式及其既有读写者。两臂发射测试核对了次序及不同结果的独立来源，单臂公开目标 5 项和证明义务目标 6 项通过。父级在源码哈希一致的独立 CLI 构建上，逐字段比较了 `PreviousArm.read(Object)` 的文本、质量、回退、完整来源图及证明义务。它们与变更前一致。

GPT-6.2 Astra 增加公开 Engine 回归。更改准入前，5 项既有用例通过，新增用例在 `ArraysProbe.select(Object)` 的 `Fallback` 处如期失败。其原类 JVM 输出、Java 17 保守呈现与交换标签的拒绝已经验证。

## 物理证明与公开回放

GLM 5.4 将每个类型臂的标签、绑定与 SSA 返回值收拢到同一证书，从真实派发目标确认块归属，从 frame 逻辑前驱关联汇合输入。在隔离快照上，12 项定向检查通过，覆盖改秩、宽局部槽、标签错配、重复标签和预算停止。GPT-6 Luna 将该有序证书接入现有 Java 21 源码构建路径，审查后保留原单臂计费并在分配臂节点前完成 IR 扣减。

集成的公开 CLI 在 JDK 23.0.1 与 25.0.5.1 上分别对四个正例执行原样整类重编，再用 `-Xverify:all` 比较每组 6、8、5、6 条输出。每个方法的 23 个实际 BCI 均有同一物理成员的来源，三个常量位置分别有直接来源，证据指向实际派发并覆盖全部 BCI。所有正例在 Java 17 目标下均无该模式。旧单臂的文本、质量、完整来源图和证明义务逐字段保持。错配、重复、guard、显式 null 和混合引用／基本类型数组控制的公开文本与来源同冻结基线。

两个 CI 种子 `5350648285461741569` 和 `5350648285461741570` 分别通过 55 项公开集成测试与 885 项 `jarde-java` 库测试；库目标各有 2 项既有忽略。公开集成覆盖产物绑定、组合查询游标、源码目标、证明义务和相邻 switch 路径。工作区全部目标及 feature 用 CI 的六项现有例外运行 Clippy，`-D warnings` 通过。`report.rs` 曾受整文件格式化影响。GPT-6 Luna 找回前次构建记录中的精确原像，父级复核该文件最终只保留四处证书命名更新，再对最终字节完整复跑上述门禁。
