# Java 21 独立 null 分支验收

## 现有公开行为与 JVM 输入

Grok 4.7 Fast 核对了现有证明的非空检查、普通区域的块所有权及真实 javac 形状。父级用 JDK 25.0.5.1 `--release 21 -g:none` 生成 `ExplicitNull.class`，class major 65，SHA-256 `6ece810d5653052f53ac0efce9baabd6086f844fc1c470984c4eeac30284bb6b`。普通 Switch 区域在两个入口均覆盖全部分支。Java 21 公开恢复对两种布局均使用 fallback，和双数组改动前的文本、映射及拒绝一致。

| 方法 | `lookupswitch` | `-1` 目标 | `0` 目标 | 默认目标 | `ireturn` |
| --- | --- | --- | --- | --- | --- | --- |
| `rank` | 11 | 36 | 41 | 52 | 54 |
| `reordered` | 11 | 47 | 36 | 52 | 54 |

两方法的引导调用均在 BCI 6，只含 `[[C` 标签。`-Xverify:all` 原类输出为两个 `-87`、两个 `217`、四个 `1572875`。输出 SHA-256 为 `411590d6220fdcda8419fbe5a7f1d786f8e9c1877853082f289c89cbf3352c32`。

独立变体 `NullDispatchVariant.classify` 同时改名、改值并改用 `CharSequence`。JDK 23.0.1 与 25.0.5.1 的 `--release 21 -g:none` 产物逐字一致。null、字符串、两种可变字符串和三个不匹配输入的顺序结果为 `-120039`、三个 `32752`、三个 `776`。默认分支使用 `sipush`，`ireturn` 在 BCI 55。class SHA-256 为 `e627e04899f6eb2e8d7f297321274a7ff088f937b0f8cbe72cbdbcdb36eddaf0`，原 JVM 输出摘要为 `a782b57557af6d279ed5a9b3a79fe7da96aaad94d2a583d622c05dd5fda300be`。

JDK 25 Class-File API 只将 `rank` 的 `-1` 键改为 `-2`，重生成合法 class。原 JVM 运行中只有 `rank(null)` 从 `-87` 变为默认值 `1572875`。反例 class SHA-256 为 `c47882c19aa39ca0b56aff008b0e437e7a54cd3499fe1f4b8195a025e832a5fb`，输出 SHA-256 为 `fa9a3c4d7ecb453fb6b41970aa5cef9a33cc6d2e015c3428b0e7ea421abaf8de`。

GPT-6.2 Astra 的公开 Engine 回归在 JDK 23.0.1 与 25.0.5.1 上对冻结实现各得到六项通过、三项预期失败。两个新数组用例在 JVM 中先通过原结果和合法改键对照，再在源码模式缺失处失败。原含调试表的 `NullArm.select` 经独立反汇编确认符合支持形状，测试改为核对 `String` 绑定 `text` 及三条结果，冻结实现同样在缺少 `case null` 处失败。原 guard 断言通过。

GPT-6 Luna 将标签和值纳入现有有序臂，发射器读取标签并逐个访问结果。隔离快照中两项发射器用例通过，其中显式 null 字面结果由自己的直接来源保留。现有六项 Java 21 公共回归保持。父级复核了三个文件的最小差异和合入摘要。一次隔离测试误从主工作树启动，主工作树已有的构建缓存予以保留，验收证据取自私有目标。

GLM 5.4 的证明候选用已解码目标位置辨别两个臂布局，逐一核对真实引导参数、绑定与各汇合前驱的送值。隔离库套件通过 886 项、忽略 2 项，另有专用变形检查覆盖零 restart、null 与其他臂共享目标、改键、取消及预算。只接证明的负向集成确实会漏掉 `case null`，因此共享合入以证明与构造同时就绪为准。

父级还用 Class-File API 把 `rank` 的派发从 `lookupswitch` 改成等价 `tableswitch`。调整目标偏移后，原类 JVM 输出逐字一致。该 class SHA-256 为 `004d851e687f4e4e322871fb814607947a2cfc108d92e5f80440748dc8e484e9`。独立编译的 `SharedNullDefault.class` 将 `-1` 和 default 都派发到 BCI 47，JVM 对 null 和其他引用均返回 `-772`，匹配数组返回 `427`。该 class SHA-256 为 `552131668f21e770e120b11a136bf37279bd529c8ca0e766593b1a1e41642bb2`。

## 公开集成与行为验收

GPT-6 Luna 将 null 证书接入既有 Java 21 源码构造，按物理位置排列两臂。新增臂单独计费，常量保留直接来源。证书与消费者同时合入，恢复语义版本从 97 升至 98。

在 JDK 23.0.1 与 25.0.5.1 上，集成 CLI 恢复了两个原数组布局、等价 `tableswitch` 布局和 `CharSequence` 变体。分别重编三份完整类文本并使用 `-Xverify:all`，每套 JDK 的 8、8、7 条输出与相应原类逐字一致。每个目标方法的 17 个指令起点均指向同一物理方法，三个结果常量和返回各有直接来源，cast、绑定与转移有对应位置，唯一一条已证 switch 记录覆盖全部指令起点。Java 17 目标保留相同物理成员且未呈现该模式。

合法改键和共享默认目标均保持回退，无已证 switch。两者的 `fallbacks` 列表为空，由既有动态调用诊断表明拒绝。首次手工回放将非空列表加入了必要条件，修正观察口径后重跑通过。前一里程碑的四个双数组整类 JVM 对照也通过，既有单臂、guard、双类型加 null 和错误标签控制的文本、质量与来源同基线。

`ExplicitNull` 类恢复在 `method_bodies` 上限 1、2、3 时分别返回 `partial`、`partial`、`complete`，正文分别包含零个、一个、两个已完成的显式 null switch。部分结果均报告同一预算维度。单方法请求在 `output_bytes` 上限 30、180 和 1000 时均返回该维度的超额错误，没有交付不完整的正文。工作区全目标 Clippy 首次报告定向停止测试的单元素循环。GLM 5.4 将同一断言扩展到既有的显式 null fixture，父级复核差异仅限这一测试。

最终版本在 CI 种子 `5350648285461741569`、`5350648285461741570` 下分别通过 58 项公共集成测试、887 项 `jarde-java` 库测试，库目标各有 2 项既有忽略。公共测试含 9 项 Java 21 switch 回归、16 项产物绑定和 6 项组合查询。两个种子均覆盖两种入口形状的 proof 取消与预算停止。最终字节用 CI 的六项已有例外通过全工作区、全目标、全 feature 的 Clippy `-D warnings`。重跑前后的七个受影响或依赖文件摘要一致。
