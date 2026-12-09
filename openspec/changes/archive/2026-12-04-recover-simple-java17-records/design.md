## Context

`jarde-reader::modern_facts` 已读取 `Record` 组件顺序、描述符和属性来源。现行类源码由根门面编排，并由 `jarde-java` 的类装配和结构化 writer 发射。当前内建源码目标为 Java 7 和 8。JV-C 首片使用实际 `javac --release 17` 的 61.0 产物，Java 16 reader fixture 继续负责结构事实验证。

## Goals / Non-Goals

先交付顶层 `public record`，组件限 `int`、`long`，构造器、访问器及对象方法须等价于默认生成的成员。不扩展嵌套类型、附加成员、元数据传播或其它现代语法。

## Decisions

1. `SourceTarget` 所有者登记 Java 17，现有请求字段及 CLI 解析复用该入口。语言目标只约束源码，选定 runtime、物理定义及解析身份不变。先核对 Java 17 受限名称在实际发射位置的准入，禁止把源码目标登记误作通用语法支持。reader 的物理版本与属性合法性检查继续独立。
2. `jarde-java` 接收同一已选物理定义的 Header、`Record` 组件与预算下取得的完整 Code 和常量池。类候选要求 61.0、公开 final、直接父类 `java/lang/Record`、合法 `Record` 属性及本片支持的元数据。有意义的 extra field、method、interface、`Signature`、注解或不能忠实发射的名称使候选拒绝。真实类文件没有 `ACC_RECORD` 标志，身份来自合法属性和物理类结构。组件语法沿用 Java 标识符规则，并拒绝 JLS §8.10.1 保留给对象方法的组件名。
3. 按原始名称和描述符一一证明组件、`private final` 字段与访问器。构造器必须调用 `java/lang/Record.<init>()V`，按真实参数槽位把每个原值写到对应 `this` 字段并结束。`long` 占两槽。源码发布前还须核对可观察元数据，包括规范构造器的参数名、顺序和标志。零组件意味着规范构造器无参，因而允许没有 `MethodParameters`。无法复现的元数据、额外校验、转换、异常或副作用均使该候选拒绝。
4. `equals`、`hashCode` 和 `toString` 均须完整证明。解析各 indy 的名字、含本类接收者的描述符和调用结果。引导 `ObjectMethods.bootstrap` 的类型和静态句柄须匹配。静态参数按顺序是本类、组件名串和逐组件 `REF_getField`，每个句柄绑定该类的物理同名同描述符字段。来源或成员有歧义即拒绝。BCI 从实际指令推得。
5. Java 装配从同一个 `PreparedClass` 聚合各项证明，沿用共享 `Code` 解码和 reader 的属性解析。对有记录表示意图的类，证明不足产生明确拒绝。完整证明交接按声明顺序的组件、其 Java 类型和已证成员的物理表位置。根门面按物理请求绑定将其交给现有类源码计划与 writer，原子发布记录头及可由 javac 再生成的源码成员处置。原物理字段、方法和来源仍供查询。外部调用依赖的名称、描述符及行为由重编保留。预算停止与取消沿用原执行语义。

## Risks / Trade-offs

同名的自定义对象方法或规范构造器可能有可观察行为。整组证明允许发布一个完整源码类，并让任何局部失败退回物理呈现。首片的窄组件集合使描述符、参数槽和源码拼写均可验收，后续组件类型及注解各自扩展。
