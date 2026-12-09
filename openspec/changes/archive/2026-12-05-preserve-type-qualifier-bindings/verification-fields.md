# 静态限定符验收

## 字段

命名准备从同一静态字段 claim 的 owner 拼写出发，复用发射器使用的成员类引用规则，并保留实际发射路径的第一个标识符。未获字段 claim 的操作和尚未赋值的同类 `static final` 字段的简单赋值不增加 owner 约束。简单赋值仍使用既有字段名约束。

Java 8 动态夹具将三个等长名字写入已有局部变量调试表，保留 Code、池项链接和字段身份。三个参数分别与顶级 `arg0$Owner`、含 `$` 的包首段及成员类型 `Top.Inner` 的外层名冲突。公开 Engine 为各绑定保留原始名与 Collision 证据，访问仍映射到相应的静态读写指令和成员。原 class 和未经编辑的恢复完整类经 `javac --release 8` 和 `java -Xverify:all` 分别运行，结果均为 `23:7:2:3:5:11:4`。该结果给出返回值及三个 owner 的实际读、写字段值。

根代理执行含忽略的 JVM 测试在内的六个定向套件，共 29 项通过。其中 `p3_type_qualifier` 6 项、`p3_final_static` 5 项、`p3_popped_static_qualifier` 4 项、`p3_static_call` 1 项、局部短路与纯跳转套件 13 项。`git diff --check` 通过。泛型投影和同类成员家族折叠需要各自的绑定对照。

## 普通外部静态调用

普通外部 `invokestatic` 和命名准备共享已证明的成员类路径与常量池 owner 的拼写规则，随后使用发射器的嵌套名称规则确定首段。`Method$Host` 的调试参数冲突在修复前使完整恢复类加入对 `Integer.pick` 的无效引用。修复后改用仍带 raw 与 Collision 证据的局部别名，原 class 与恢复类均输出 `9`。第二个近例将顶级 `$` 类、含 `$` 的包与实际成员类三种路径放在同一 `run` 中，恢复类经原样重编译后与原 class 均输出 `32`。两个用例均覆盖真正的 `invokestatic` 指令起点和对应的输出来源。

根代理执行 `p3_type_qualifier`、`p3_static_call`、`p3_popped_static_qualifier`、`p3_final_static`，含需 JDK 的执行测试共 18/18。另用普通 javac 输入重放两份默认包审计与 debug 包前缀审计。每份 Essential 和 All 完整类正文逐字相同，两个版本分别运行原 class 和未编辑的重编源码，12 个正常调用、读写与 null/non-null 结果以及 3 个 `Math.abs` 输入结果均一致。

## 同类静态调用

公开 Engine 在包含冻结 JDK 类头的同一 JAR 内恢复 `arg0`。普通 `plain(int)` 保留参数 `arg0` 并发射 `ownCall(arg0)`；已证明的泛型 `probe(List<String>)` 使用 `arg0.pick(arg0_2)`。后者根据方法应用、参数或返回类型的源类型参数和 canonical 块与 BCI 的调用证明确定已绑定 owner。原 class 与未经编辑的恢复完整类在 JVM 下均输出 `10`、`true`、`true`，覆盖调用返回值、参数对象身份和 null。根代理独立复跑该回归 1 项及 `p3_type_qualifier` 全部 9 项，均通过。

## 同槽分段局部

`SlotProbe.run` 的两个兄弟块实际复用 slot 2，调试表区间为 `[7,15)` 和 `[17,25)`。只将第二段的 `seconB` 等长改名为 `local4`。第一段继续使用 `firstA` 和 `local4.value`，第二段仅将局部改为 `local4_2`，保留 `local4.pick()` 与同一局部声明和引用。All 显示第二段的原始名称 `local4` 与 `Collision`，并保留字段、调用的物理来源。原 class 与未编辑恢复整类经 Java 8 重编和验证后均输出 `30:7`。根复跑含此项和冻结 JVM 回归的 `p3_type_qualifier` 10/10。共享测试目录加入进程内序号，解决并行用例同一时钟 tick 建目录的已观察冲突。

## 命名预算

`report.rs` 把约束交给同一 NameTable，槽名首个候选与各次数字后缀在生成前分别计费。预算和取消沿公开恢复停止状态返回。槽名阶段没有单一所属 BCI；lambda 参数的候选工作归实际 `invokedynamic` BCI。报告调用点以真实 `IrItems=5` 验证第六个候选停止、从未取得部分表。公开类入口预取消不发布部分正文。

公开 Engine 的两个 lambda 变体仅改变相关限定符和调试局部名，得到 `p0_` 与 `p0___`。多碰撞变体在同一个 `invokedynamic` BCI 多出两个单项预算停止点。实际取消令牌由既有账本观察器在该次计费边界触发。两种停止均无正文或 source map；正常请求的 Essential 和 All 正文相同，All 带真实 BCI、CP 和 member。原类与完整恢复类的 JVM 输出均为 `7`、`touch`、`5`。

泛型方法发射谓词继续对声明应用、全部参数和返回值逐节点计费。首节点已经具有类型参数时，两步预算仍必须访问第二节点，一步预算应在第二节点停止。GLM 5.4 的定向用例在提前退出的实现失败，根代理在修复后独立复跑通过。

根代理独立复跑名称决定和 report 预算单测共 19 项。八个公开目标共 39 项通过，涵盖 `p3_type_qualifier`、`p3_alias_field`、`p3_final_static`、`p3_static_call`、`p3_popped_static_qualifier` 和三个 lambda 套件，包含 JVM 与 JADX 对照。`p3_field_presentations`、`p3_invocation_arguments`、`p3_deferred_value_order`、`p3_alias_field` 及 `s1_invocation_names` 共 15 项通过，其中 alias 的 3 项与此前重叠。`p3_scope` 与 `p3_reference_slot_lifetimes` 的常规回归共 27 项通过。后者独立的 opt-in JVM 反例使用新临时证据目录及英语诊断，既有编译拒绝断言通过。

## 外部继承的泛型静态调用

普通 `javac --release 8 -g:none` 输入中，`Alias extends arg0`，`Caller.probe(List<String>)` 在 BCI 1 的 `invokestatic` 引用 CP #7 `Alias.pick:(Ljava/util/List;)Ljava/util/List;`。加载同一 JAR 内三个业务类和冻结的 JDK 类头时，公开类源码的原始方法报告为 `Alias.pick(arg0)`，类级泛型投影采用实际声明类型并发射 `arg0.pick(arg0)`。完整恢复类原样重编时，`javac` 报告 `List<String>` 参数 `arg0` 上找不到 `pick`。当前泛型完整类发射 `arg0.pick(arg0_2)`，原始方法报告仍发射 `Alias.pick(arg0_2)`。无泛型证明的继承 `plain(int)` 保留 `Alias.plain(arg0)`。Essential 和 All 输出相同，原 class 与完整恢复类经原样 Java 8 重编和 JVM 验证后均输出 `true`、`retained`、`true`、`10`。来源回归先在 `Alias` 与 `Alias.pick(arg0_2)` 两个 BCI 1 源段复现 CP 为空。修复后，All 的源段同时匹配真实字节码读取的 BCI、动态 CP 索引和 `probe` 的完整物理方法身份。根代理再次执行该 Java 8 回归，以及普通静态调用、求值后丢弃的限定符、调用参数、延后求值和伴生方法别名等公开对照，共 28 项通过。

## 外部继承的泛型静态字段

原 `FieldCaller` 的 `getstatic` BCI 0 和 `putstatic` BCI 1 均引用 CP #7 `FieldAlias.items:Ljava/util/List;`，`FieldAlias` 继承 `FieldParent`。给出完整类头后，缺陷版本的泛型投影改用 `FieldParent.items`，却保留同名的 `List<String>` 参数。原样 Java 8 重编在读和写各报一次参数上无 `items`。

公开 Engine 的回归将声明类命名为 `arg0`，让无 debug 信息时的默认参数发生相同冲突。修复后，继承字段的两种原始方法报告仍使用 `Alias.items`，完整类使用 `arg0.items`，并在两种正文中以 `arg0_2` 命名参数。Essential 和 All 正文相同。根代理独立运行该回归，原 class 与原样恢复类经 Java 8 重编和 JVM 验证均输出 `true`、`true`、`changed`、`true`，分别对应 null 参数读取、写入对象身份、再次读取的值和写入 null。All 在实际字段 BCI 保留原方法身份，`FieldRecord` 的原始 owner、字段名和描述符与 `javac` 所产指令引用的 `Fieldref` 一致。最终字段实现由根代理复跑，`ordinary_generic_projection` 15 项、`p3_field_presentations` 1 项、`p3_final_static` 5 项、`p3_type_qualifier` 10 项通过。普通泛型套件过滤已复现的 HEAD 预算断言和同期跟进的调用 CP 断言。

字段直接来源的回归从 `Caller` 自身的解码指令取得 `getstatic`、`putstatic` 的真实 CP 索引，并核对该索引对应的 `Fieldref`。修复前，读方法在 BCI 0 的 `Alias` 和 `Alias.items` 源段均缺少 CP #7。修复后，读写各自的普通方法源段同时匹配动态 BCI、CP 和完整物理方法身份。Builder 用同一个物理来源给静态字段限定符与读写节点，普通与泛型的限定符拼写仍由原有发射规则决定。blank final 的简单赋值保持无接收者。根代理独立复跑了精确字段来源和 Java 8 重编执行测试。

## 恢复产物绑定

`RECOVERY_SEMANTICS` 从 93 调到 94，涵盖有界结构化 finally 和本项限定符绑定行为。现有 API 重放用例保留相同正文，旧合同只报告 `Configuration`，不授权任何证据。根代理独立运行 `d3_artifact_binding` 16/16 和公开 composite cursor 回归 1/1。

## 模型交付对照

| 模型 | 预期交付 | 独立验收结果 |
| --- | --- | --- |
| Grok 4.7 Fast | 继承静态调用保留实际限定符，静态字段直读直写保留物理 CP | 继承方法原 class 与恢复类四项行为一致。字段先用真实 `Fieldref` 固定缺失来源的失败，再复用物理指令查询，根代理独立核对动态索引、方法身份与 JVM 行为。 |
| GLM 5.4 | 静态字段读写共用同一泛型发射条件，保留原预算路径 | 字段回归及邻接组 31 项通过。审查后移除额外 SSA 扫描和重复字段查询。另一个逐节点计费回归在原缺陷实现失败，在修复实现通过。 |
| GPT-6 Luna | 版本与产物重放保持一致，静态调用直接源段保留物理 CP | 版本契约及 cursor 路径独立通过。来源补齐后，根代理复跑包含真实继承调用的 28 项公开回归。 |

任务与验收深度不同，表内只记录各任务实际产生的证据。

## 仓库门禁

最终复跑 `jarde-java` 库 870 项通过、2 项忽略。15 个公开定向套件累计 96 项通过，含 JDK/JADX opt-in。第一次并行执行复现普通泛型旧测试同一时钟 tick 创建目录冲突，随后串行通过。槽位保守拒绝测试依赖英语诊断，设置 `JAVA_TOOL_OPTIONS` 的 JVM locale 后单独通过。`ordinary_generic_projection` 的无方法体接口预算断言在共享树与隔离的 `087b2c63` HEAD 均报告 `IrItems=2`，现有断言期望 `0`，最终复跑仅过滤此一项。

严格 Clippy 在 `jarde-jvm` 的 `resolution_report_in_closure`、`search_class_header`、`decide` 遇到三个与 HEAD 相同的 `too_many_arguments`。全仓 fmt 检出并行改动的模块声明、两个 Builder 旧段落及证明义务报告/测试差异，限定符改动所在段落无格式差异。冻结限定符主类重编后的 479 字节和 SHA 保持一致，沿用已有文件及指纹记录。本项的动态测试不改变 Reader census。共享树 Reader census 实测 `(1916, 8419, 1715, 6839, 18)`，已有 pin 为 `(1903, 8368, 1665, 6747, 18)`，差值对应限定符目录之外的 13 个未登记 class。全仓 P5 文件比对报 42 个限定符目录之外的未登记文件，其它四个检查通过。归档同步两条外部行为契约后，OpenSpec 严格验证 386/386，归档相对链接和 `git diff --check` 通过。
