# S2b 泛型继承与调用目标验证

Phase B 以 [A.2 验收](verification-a2.md) 后的工作区为基线，沿用公开 `Engine` 和同一 `RecoveryFactPort`。`s34`、`s35`、`s2b_engine_declared_methods`、`s2a_reference_relations`、`s52`、`s53` 在基线共通过 29 项。两项既有 Corretto 固定工具链重放按原标记忽略。

## 3.4 继承边界

`walk_hierarchy` 以显式栈记录当前继承路径。`Root` 同时直达 `A` 和 `B` 且 `A`、`B` 互引时，旧遍历把两条回边都当成已访问节点。新增测试在旧遍历复现误判，修正后完整闭包返回 `Unknown`，不为该起点发布类型关系。普通菱形仍能闭合，定向查询仍可在到达目标后停止。`jarde-java` 套件通过。

`s34_custom_container_acceptance` 通过公开 `Engine::class_source` 恢复 `Note → Flip<Alpha, Beta> → Store<Beta, Alpha>`。组合变形改了类名、成员名、数值和读取相对写入的位置，得到 `Card → Turn<Left, Right> → Bin<Right, Left>`。两组均原样编译整份父类、中间类和叶类的恢复文本，分别复现 `3 / 7 / 3 / 7` 与 `0 / 11 / 4 / 11` 的驱动输出，并保留实际 `checkcast` 来源。

JLS §4.8 对原始类型的父类和父接口应用擦除。本地 Corretto 8 和 OpenJDK 23 `--release 8` 的受控对照均编译了 `Child extends Mid`、`Mid<T> extends Fixed`、`Fixed extends Root<String>`。从 `Child` 隐式访问 `Root.get()` 时，源码赋值给 `String` 需要显式转换。以 `Fixed` 显式限定接收者时，`Root<String>` 再次可用。由 `Fixed` 自己声明的参数化字段和方法仍保留各自签名。把 `Child` 直接赋给 `Root<String>` 会产生 unchecked 警告。旧 Engine 曾从隐式 raw 接收者重新发出 `((Holder<String>) this).get()`。显式栈现在沿继承路径保留擦除状态。新回归对原始与重命名、改值、偏移变体检查隐式调用、原物理转换和擦除局部，再将完整叶类原样重编运行。独立恢复非泛型父类时，其 `List<String>` 字段与方法声明仍然有参。

`jarde` 和 `jarde-java` 库测试分别通过 333 和 696 项。公开入口和静态回归通过，包括 `s34`、`s35`、`s46`、`s52`、`s53`、`p2_contracts`、原始类型和跨 loader 测试。raw 回归以原始支持类源文件编译独立 classpath。该夹具的非泛型父类在恢复后仍有参数化 `super(...)` 的实参呈现缺口，因此这里只核对父类声明，不把父类完整源码计入运行通过。

`s38`、`s39` 的 JSON 与 A.2 逐项相同，`s41` 两项通过。相对 A.2，`s40` 开发集 `AnalysisSteps` / `IrItems` 从 `5,938,083 / 5,199,434` 变为 `5,937,296 / 5,196,396`，保留集从 `386,681 / 68,349` 变为 `385,241 / 65,640`。保留集最大依赖深度从 4 到 6，来自 `Strings` 和 `Strings$StringListImpl` 的深优先首访。同一只读语料的中间对照表明，分析步数变化在切换遍历顺序后即出现。存储计费变化还包括共享祖先栈取代逐边复制，以及实际闭包结果的计费。59 类的 Header、Body、边和输出字节计数保持一致。

同名父接口的公开反例由 `s2b_generic_loader_hierarchy` 覆盖。`app` 的 ChildFirst 域放入 `Child` 和同名诱饵 `Gate<K,V>`，`parent` 放入 `Mid` 和实际的 `Gate<T>`。`taken()` 的产物绑定包含 `parent` 的 `Mid` 和 `Gate`，逐项核对 loader、快照、条目与字节摘要。移除实际 `Gate` 后，诱饵仍在 `app`，同一方法保持擦除呈现。正向环境的完整 `Child` 原样重编并在无原 `Child` 和诱饵的 classpath 上通过 `-Xverify:all`，与原始输出一致。

## 3.5 调用目标

受控 `javac --release 8` 对照中，`Base<T>` 声明 `pick(T)` 和 `pick(String)`，子类以 `Object` 实例化 `T`。子类调用 `pick(null)` 与 `pick((Object) null)` 都只发出 `aconst_null`，实际 `invokevirtual` 描述符分别是 `(Ljava/lang/String;)Ljava/lang/String;` 和 `(Ljava/lang/Object;)Ljava/lang/String;`。公开 `Engine` 发布 `Base<T>` 和 `Probe extends Base<Object>` 后，窄重载仍写成 `pick(null)`，宽重载只在实参加 `(Object)`。双实参的 `pair(null, (Object) null)` 只在第二项保留转换。整份恢复文本原样编译，三个调用的 `Methodref` 描述符及驱动输出 `narrow / wide / pair-wide` 与原类一致。

`Producer<String>.read()` 的物理返回为 `Object`。以该表达式调用 `Chooser<String>.choose` 时，目标为 `choose(String)` 的原始方法带 `checkcast String`。目标为 `choose(Object)` 的原始方法不带该指令。完整恢复文本保留了调用方的两个参数化形参、原 `checkcast String` 和宽重载所需的 `(Object)`。隔离重编后，两条路径的逐调用 `InterfaceMethodref` 描述符与原类一致。原始和重编驱动均输出 `2 / 1 / 1 / narrow-cce`，其中原始类型的生产者返回 `Integer`，只有窄路径抛出 `ClassCastException`。

相同的 `List<String>.add(source.get(i))` 经 Corretto 8 编译后，`get` 与 `add` 之间没有类型检查。OpenJDK 23 `--release 8` 保留这两个物理调用描述符，但在中间插入 `checkcast String`。发射时同时核对原描述符和最终形参的运行时约束。若原值只有擦除保证，就保留调用处的字节码与拒绝原因。`s2b_declared_value_types_r1` 用固定的 Corretto 输入检查此反例，也核对原来确有 `checkcast` 和原始 `List` 写入的两个对照。

`jarde-java` 先用最终实参类型核对严格调用阶段及最具体重载。原目标可直接选中时保留实参写法。否则按实参转换数量递增，验证只转换到该物理声明对应的最终形参能否选回原目标。缺失依赖保留未决结论。发射端将计划与最终表达式类型和原运行时约束逐项核对。基本类型扩大参与候选比较，原始类型数组的元素保持不变。数组到三个固有引用超类型的定义身份尚无充分事实时保持 `Unknown`。

复核补入原始类型实参反例。`Target<Object>` 的候选包含 `pick(T, Object)` 和 `pick(List<String>, String)`。原始 `List` 可通过 unchecked conversion 匹配后一项。修正前恢复文本丢掉 `(Object)`，原样重编后改选 `(List, String)`。参数化目标只拿到同一选定定义的原始应用时，可适用性现在保留未决。回退文本恢复宽重载，隔离重编保留原描述符，驱动输出 `wide`。修正后 `s35` 增至 12 项并通过。`s38`、`s39` 收据与修正前逐字节一致，`s40` 的 59 行逻辑计费逐项一致，`s41` 两项通过。

`s2b_declared_value_types_r1` 通过 26 项。`jarde` 库通过 333 项，`jarde-java` 库通过 703 项。`s2b_engine_declared_methods` 和 `s46_default_stack_stop` 分别通过 7 项和 4 项。固定 Corretto 工具链要求的两项整类回放及 `jarde-java` 库原有的两项忽略测试保留各自的运行条件。

## 独立审查复核

`magpie/gemini-4-carbon` 独立审查确认泛型继承、调用证明与源码发射仍归 `jarde-java`，并通过既有事实端口消费选定定义。复查公开入口时，`Impl<String>` 调用继承的接口默认方法 `count()`，原字节码为 `invokevirtual Impl.count:()I`。恢复文本把接收者强转成 `SuperI<String>`，原样重编变为 `invokeinterface SuperI.count:()I`。修复后，调用证明从调用方加载域绑定原常量池 owner，再从该类型清点重载。成员声明应用继续提供替换后的形参与结果。发射端消费同一查找类型，`arg1.count()` 原样重编保持 `invokevirtual Impl.count:()I`，原类与重编类均输出 `41`。

复核后的集成门通过 58 项，其中 `s35` 通过 13 项。继承调用按原字节码 owner 核对，三层泛型实参重排继续重编运行并验证原 `checkcast` 来源。缺失父头时，方法的擦除呈现与无声明型输入的结果相同。

同次复查中，`Leaf extends Mid` 的 `super.pick((Object) null)` 原样重编保持 `invokespecial Mid.pick:(Ljava/lang/Object;)Ljava/lang/Object;`。另以 `javac --release 8 -Xlint:unchecked` 证实 `List[]` 可通过 unchecked 调用转换匹配 `List<String>[]`。调用适用性保留该未决关系，最具体比较仍使用严格子类型。数组固有超类型和 varargs 的保守拒绝保留为当前能力边界。重复规划与深度计费建议单列成后续优化。

## Phase B 固定语料与计费

`s38` 和 `s39` 的收据与 B.1 逐字节一致，`s41` 两项通过。下表列出 `s40` 的 51 个开发类和 8 个保留类的精确逻辑计费。独立审查后的恢复语义标识从 78 升到 79，产物编码版本沿用 14。

| 分区 | B.1 分析步数 / IR 项数 | 复核前分析步数 / IR 项数 | 复核后分析步数 / IR 项数 |
| --- | ---: | ---: | ---: |
| 开发集 | 5,937,296 / 5,196,396 | 5,895,008 / 5,177,962 | 5,900,888 / 5,178,332 |
| 保留集 | 385,241 / 65,640 | 385,541 / 65,713 | 385,539 / 65,458 |

从原常量池 owner 查找的补丁改变了 21 个开发类与一个保留类的计费。隔离对照只回用成员声明类型作为查找起点时，开发集比修复后少 4,110 分析步、370 IR 项、58 IR 边和 26 个归档枚举项。保留集的差异集中在 `Strings$StringListImpl`，包括少计 1,320 输出字节。两份隔离报告的整类正文逐字节一致，恢复结果对比仅见使用量及执行记录差异。59 类的 Header、Body、读入字节和依赖深度在复核前后逐项一致。

在隔离副本中恢复实参证据缺失时的候选扫描，开发集增加 50,466 分析步、20,325 IR 项、1,696 IR 边和 39 个归档枚举项，保留集各维度一致。`LongArray` 单类多出 20,374 步和 865 条边。该对照解释了开发集的主要降幅。已进入规划的调用仍支付候选清单、实参证明和发射核验的实际工作。保留集的增加全部来自 `Strings$StringListImpl`。

## 3.8 历史对照

- 重放 `516ad360~1` 与 `516ad360` 两个提交的 `s38`，两个完整探针均通过。在隔离副本额外保存三个类的完整恢复文本。三个类头分别从 raw `Selector` 或 `Store`、`Iterable` 改为各自的 `<T>`。`PKIXCertStoreSelector` 的显式擦除桥体变为可由编译器重建的桥记录。`PKIXCRLStoreSelector` 在该历史提交边界只有类头变化。`CollectionStore` 的成员继续列出字段、构造器及方法证明缺口。该对照补上旧记录中缺失的恢复文本实测。
- 在 B.1 的隔离 `s38` 副本将 `ASN1InputStream` 的 `MethodBodies` 限为 1。同一公开入口返回 `Partial(BudgetExceeded(MethodBodies))`，计费 1，仅一个 Body 的分析为 `Complete`。默认 59 类探针仍未触发 Conservative，`p2_frame` 的 16 项对照通过，含 Conservative 的公开报告断言。
- E1 的适用切片是继承与调用规划的 `AnalysisSteps` 和 `IrItems`。逐类对账还核对 Header、Body、边、类字节和输出计量。跨 loader 回归把来源绑定到实际选中的定义，`s34` 与调用适配对照核对原物理 `checkcast` 的字节码来源。E6 的旧尾桥来源缺口由后续单遍发射阶段处理。
- 固定包的引用合流族仍保留降级格。对 S2a 的 `NullPhiChoices`，本轮从固定 Corretto 8 无调试信息 JAR 经公开 `class-source` 恢复整类。原样 Java 输出用 `--release 8` 在空类路径重编，原类与重编类均通过 `-Xverify:all`。同一驱动逐字节复现两个空值分支及 `String`、`StringBuilder` 的区别。
- 历史 `2.9`、`2.10` 和 S0/S1 的完整收据属于原门。本轮核对了同语料停止对照及相邻入口、坐标和来源测试。工作区没有原 `results/s0-observed-v3` 收据，旧的 30 行交错时间与 RSS 测量无法从当前文件复算。
