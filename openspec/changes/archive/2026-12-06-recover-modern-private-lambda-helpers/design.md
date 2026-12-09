## 当前边界

`jarde-java::lambda` 的方法恢复已为虚调用实现句柄生成箭头调用。类级候选发现只收静态和特殊调用，类门面的物理声明筛选和 Java AST 内联也各自只识别这两类。真实 JDK 25 major 69 的 `CaptureOrderAndContext` 没有 nest 属性，其捕获实例实现的 handle 是 kind 5，其他两个伴生为 kind 6。类门面缺少实例候选时不能提交该组。相同源的 `--release 8` 版本是 kind 7，现有提交路径可重编运行。`MultiSiteFactory` 是已有静态能力的独立测试补位，不依赖此变更。

## 决策和契约

`jarde-java` 负责把 kind 5 原始 handle 与同次已呈现的精确 `invokedynamic` 站点配对。当且仅当转发调用以当前 `this` 为接收者，才能将这一个虚调用实例候选交给类装配。候选仍保留真实 kind、owner、name、descriptor、BCI、CP 与 bootstrap 行。内联也须检验同一 `this` 并用它绑定伴生体中的接收者，保留现有捕获顺序、SAM 参数映射、转换和 donor 证明。绑定到别的实例的箭头不经此通道。

`ClassSourceLambdaHelperCandidate::owns_declaration(&self, owner: &JvmBytes, header: &MemberHeader, declaring_class_attributes: &[AttributeShell]) -> bool` 由 `jarde-java` 的类源码候选提供。它匹配 owner/name/descriptor、物理 Code 和 private + synthetic，以及静态 kind 6 对静态声明、实例 kind 7/5 对非静态声明的对应关系。kind 5 在生成候选时要求当前 `this`，并在声明端排除有 `NestHost` 或 `NestMembers` 物理属性的类。JVM 允许真实 nestmate 访问私有目标，当前清点只覆盖声明类的 Code，也无法通过闭合 JAR 的引用存在检查证明没有入站用途。既有 kind 6/7 准入保持。根门面将当前类的物理头和属性交给同一匹配方法，用其结果完成候选归属和缺项诊断，并继续编排扫描、停止和事务提交。

同一类的普通调用、未归属引用、共享 bootstrap、别名冲突、闭合 JAR 和整组原子性仍由已有投影判据处理。没有新分派解析，也没有通过输入名称或 classfile 版本白名单推断私有目标。把 kind 5 直接当成 kind 7 会丢失物理句柄信息，也会让非 `this` 接收者走到错误的内联或别名路径。此处保留两个实际 handle kind 并复用同一套已证接收者、声明及事务规则。

## 验收

分别走现代 native 真输入和 Java 8 目标输入。对不同方法名、捕获值和 BCI 的等价形状，公开类报告应能按原样重编，在 `-Xverify:all` 下演示创建时捕获、实例读取和 SAM 参数顺序，映射仍指向原站点与物理伴生。构造另一实例接收者或不再满足 private/synthetic 的反例，确认不会绕过候选归属。复跑已有伴生多用途、别名与停止用例。矩阵只有在原样重编和 JVM 对照都成功时才将该 native 行计入通过。