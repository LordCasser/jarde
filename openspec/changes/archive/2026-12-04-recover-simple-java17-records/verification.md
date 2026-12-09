# Java 17 record 验收

- Java 17 已通过 `SourceTarget` 的数值和 JSON 入口登记。对同一多版本 JAR，Java 7、8、17 的公开方法恢复选择同一物理方法和共同依赖，报告分别回显目标。顶层类或包使用旧单下划线、以及 Java 17 受限顶层类型名时，Java 17 的类源码输出明确拒绝，报告仍可追溯到同一物理类。Java 8 输出保持原声明。
- 真 `javac 23.0.1 --release 17 -g` 的 61.0 `Counter` 为构造器、组件字段、默认访问器和三种 `ObjectMethods` 实现提供正例。规范构造器的父调用是 `java/lang/Record.<init>()V`，`long` 使用双槽。三种调用的引导参数按实际物理字段查证，验证样本说明见 [fixture](../../../crates/jarde-java/tests/fixtures/java17-records/README.md)。
- `cargo test --offline --locked -p jarde-java --test java17_records -- --test-threads=1` 独立复跑聚合时通过 24 项。新增非法版本的显式 `Record` 属性反例后，定向证明组通过 25 项。用例还覆盖错误槽位、其它字段、组件重复、访问器或构造器副作用、替换对象方法、交换引导句柄、构造器参数元数据和停止路径。
- Java 17 的名称检查经真实 Java 8 产物分别验证声明、普通调用及方法引用。Java 8 保留合法的 `_(...)` 与 `Owner::_`。Java 17 的整类源码说明不能发射该声明，普通调用与方法引用保留带 BCI 的拒绝。报告保留原物理方法及 bootstrap 绑定。`s1_underscore_invocation` 的 2 项通过。真实 javac 8 泛型类和泛型方法用 `<_>` 对照源码目标 8 与 17。目标 8 保留已证泛型声明，目标 17 保留物理签名或现有擦除表达，并报告不能发射的类型参数名。`s1_source_target` 的 9 项与相关泛型回归通过。

## 公开 record 源码

`cargo test --offline --locked -p jarde --test java17_record_source --test s1_source_target --test s1_underscore_invocation --test p4_modern_facts --test class_source_map_contracts --test s60_composite_query_pipeline -- --test-threads=1` 在零组件修复后通过 46 项。其中 4 项 record 公开回归包含真实非空和零组件的变体。另复跑 25 项 Java record 证明测试并全部通过。

- 冻结 `Counter` 与真实 javac 17 联动变体经公开 Engine 输出完整 `record`，之后通过 `javac --release 17` 重编及 `java -Xverify:all` 运行。与原 class 输出逐字节相同，覆盖组件顺序与类型、访问器、规范构造器、`equals`、`hashCode` 和 `toString`。
- 源码报告保留全部原物理方法和字段，源码类头锚定同一 class definition，已由编译器再生的成员没有虚构源码位置。Java 8 目标、额外构造器效果和额外访问器效果均有带物理来源的拒绝，物理呈现及其映射可继续读取。
- 成功请求的输出预算减去一个字节时，结果报告输出预算停止，仅保留完整物理呈现，不发布部分 `record`。writer 按实际 UTF-8 写入计费，类计划复用该结果。

## 规范构造器的实际元数据

- `javac 23.0.1 --release 17` 编译 `record Empty()` 时，无参规范构造器没有 `MethodParameters`。旧 CLI 仅因该属性缺失拒绝合法默认类。Astra 在公开 Engine 固定红测，仅允许零组件时缺失该属性。非空组件继续核对逐项名称、顺序和标志，复合查询恢复版本升至 89。
- 分别按 `-g` 和 `-g:none` 生成零组件 class。公开 CLI 的 Java 17 和 21 完整源码均重编成功，四组 `java -Xverify:all` 回放与原始类一致。输出确认 record 身份、零组件、无参构造、空实例相等、对 `null` 不等、默认哈希值 `0` 和 `Empty[]`。Java 8 保留物理方法并报告目标限制。另加 `-parameters` 的实编输入在三个默认对象方法中仅给 `equals` 添加可反射的参数名 `o`，仍按额外成员元数据明确拒绝。
- 非空 `int`、`long` 类的真实 javac 对照中，隐式构造器和仅逐槽赋值的显式规范构造器参数均没有标志，两者都投影。空 compact 构造器的参数被标为 `mandated`，公开入口保留拒绝。Luna 更新了对应注释。显式构造器的完整输出重编后，极端整数值、参数名和标志、默认对象方法均与原 class 一致。
- Grok 4.7 Fast 独立实编 `DefaultCtrl(long wide, int narrow)`，走公开 CLI 并原样重编整类。四组 JVM 对照覆盖双槽在前、构造器和参数反射标志，以及 `int` / `long` 的极值。

## 默认对象方法的独立审查

GLM-5.4 独立生成两个相同 `int` 组件的 `Pair` 和按 `int` / `long` 交替声明的 `Mix`。公开 CLI 恢复后，重编的 class 与原始 class 字节一致，JVM 行为一致。两类驳回了交换源字段句柄、反转组件名串、同时反转名串和句柄、仅把 `toString` 改绑到另一行等改动。JDK 23 的实际运行确认这些输入可改变 `toString` 或 `hashCode`。只交换物理字段表位置时，组件顺序和默认对象方法语义保持，公开入口仍能呈现。这里检查的是 JVM 对象方法行为和 record 组件元数据，`getDeclaredFields()` 的枚举顺序仅用于确认字段表确实移动。
