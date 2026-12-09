# Java 21 单 String 守卫验收

## 公开恢复与整类执行

公开 Engine 从原始 class 恢复完整源码。每套 JDK 在隔离目录内用 `javac --release 21` 重编恢复类，再用 `java -Xverify:all` 对照原类。工具链为 OpenJDK 23.0.1、Oracle JDK 25.0.5.1 和 Homebrew OpenJDK 27.0.1.0.3。

| 输入 | 空字符串 | 非空字符串 | 非字符串 | null |
| --- | --- | --- | --- | --- |
| `OneGuard.select(Object)` | 317 | -1219 | -1219 | `NullPointerException` |
| `renamed.Wider.choose(int,int,int,int,Object)` | 4 | 100000 | 100000 | `NullPointerException` |

第二例同时改变包名、方法名、参数槽位及常量指令宽度。两例的区域记录均按物理字节码顺序列出全部七个块。switch 证明记录指向实际派发指令，所列位置与解码器的全部指令起点一致。守卫接收者和调用各有直接来源，条件和 restart 写值保留派生来源。

将两个正例的 restart 改为 2 后，非空字符串在所有重放中均改抛 `IndexOutOfBoundsException`，Engine 保留原循环拒绝。交换派发目标、反转条件、改用 `isBlank()`、引入第二次调用或第二个守卫、把显式 null 与守卫合并，也均未获得单守卫证明。Java 17 源码目标保留同一物理方法与原有回退。

## 源码作用域与证据边界

当类名或类型参数为 `java` 时，限定名 `java.lang.String` 可能无法绑定。公开反例也覆盖了父类、接口与外层类声明同名成员类型的情况。当前证明采用本次 class 的声明、属性和内部类表，遇到需要解析外部父类型或外层声明的情况就保留回退。

跨编译单元的包名遮蔽另行处理。同包顶层类型 `java` 会影响其他单元中限定类型名的解析，单方法 IR 不提供该包的完整类型清单。本次整类对照的结论限于上述隔离编译环境。

## 绑定与回归

恢复契约从 98 升到 99。独立方法和整类入口得到相同正文。以本次产物绑定按 restart 范围重取证据时，返回整个区域与对应 switch 证明。将同一产物的期望契约改回 98 后，Engine 报告配置不符并停止附加证明。输出预算差一字节时没有提交部分正文；预取消请求返回取消状态。组合查询同时验证了恢复契约不匹配时的游标拒绝。

两个 CI 种子分别通过 18 项 Java 21 switch、16 项产物绑定和 6 项组合查询测试。原始测试类分别由 JDK 25 和 JDK 23 编译。每个种子下 `jarde-java` 库均通过 888 项，保留 2 项既有忽略。全工作区、全目标、全 feature Clippy 在现行 CI 的 lint 配置下通过。归档后 OpenSpec 严格校验通过 364 项。

## 冻结基线

Grok 4.7 Fast 使用 Oracle JDK 25.0.5.1 `javac --release 21 -g:none` 编译 `OneGuard.select(Object)I`（class major 65，方法无异常表）。原 class SHA-256 为 `96add1d9129d2f07e8b1497db321672265f329dfd731175f01bf1323919e4995`。Class-File API 定位 guard 假边的 `iconst_1`，用同宽的 `iconst_2` 改码，所得 class 摘要为 `a1df229a720e3461a2ea80da0738265da3e4096eed2165ee5f096fb2c2bc4c93`，二进制及 `javap` 对照确认只改变这条指令。

| 物理证据 | 位置 |
| --- | --- |
| 非空检查、保存选择器与零 restart | BCI 2、6、7–8 |
| 循环头、引导、派发 | BCI 9、11、16 |
| 类型入口、`isEmpty()`、条件 | BCI 36、42、45 |
| restart 的推值、写入及回边 | BCI 48、49、50 |
| 类型结果、默认结果及汇合返回 | BCI 53、59、65 |

JDK 23.0.1 和 25.0.5.1 的 `-Xverify:all` 均运行成功。空字符串、非空字符串、非字符串及 null 的原类结果分别为 `317`、`-1219`、`-1219`、`NullPointerException`。改码仅将非空字符串结果改为 `IndexOutOfBoundsException`。[Java 21 SwitchBootstraps 契约](https://docs.oracle.com/en/java/javase/21/docs/api/java.base/java/lang/runtime/SwitchBootstraps.html#typeSwitch(java.lang.invoke.MethodHandles.Lookup,java.lang.String,java.lang.invoke.MethodType,java.lang.Object...))

两份类的公开恢复均在 canonical CFG、Frame 与 SSA 之后得到 `fallback`，区域报告保留 BCI 9 的 `jre_region_loop_shape` 与其余活块的 `jre_region_uncovered_blocks`。GPT-6.2 Astra 复核了 Region、lower 与报告的调用链。仅改 lower 输出会留下这些区域警告、错误的源码质量以及残缺的候选拥有关系。双 `String` 标签的既有 `Guard.select` 在其 guard 失败后仍能命中第二标签，应继续拒绝该形状。

Magpie GLM 5.4 使用同次 `MethodIr` 分析原类和改码。父级核对推进所需的物理输入。循环头的 restart `Local(2)` 从入口块获得零值写入，从假边块获得重启写入。两份类的 SSA 身份和边关系相同，操作解码分别为 `1` 和 `2`。保存选择器的 phi 在回边为 `PhiInput::Itself`，简化后与 `invokedynamic` 和 `checkcast` 读取相同身份。实际 `invokevirtual` 的结果直接供条件使用。汇合的 `Stack(0)` 分别从匹配结果块和默认块获得常量值。将 `FrameTable::entry(block).inputs()` 和同块同槽的 `SsaPhi::inputs()` 配对即可按逻辑前驱证明这些事实。

两套 JDK 均执行了反向条件 `!text.isEmpty()` 和复合条件 `text.isEmpty() || text.length() == 1`。空字符串和非空字符串的结果证实这些合法输入不能按本次 guard 规则替换。源码准入另核对了类名 `java`、类类型参数 `java` 和方法类型参数 `java` 三种遮蔽输入。原类均由 `javac --release 21` 生成。将类型参数和限定名称 `java.lang.String` 一并发射会被 `javac` 拒绝，类类型参数即使位于静态方法外层也能遮蔽包名。冻结版本整类路径确实投影了类类型参数，故此条件与实际生成的源码相关。
