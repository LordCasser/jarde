# Java 17 sealed 类验收

## 完整源码及执行

- 使用 `javac 23.0.1 --release 17 -g` 的真实 61.0 类文件。`Base` 及 `Alpha`、`Beta` 同包且在同一普通 JAR。`Base` 的物理名单为 `Alpha`、`Beta`，类标志不包含 sealed 位。两子类为 public final 且直接扩展 `Base`。
- 公共 `Engine::class_source` 生成 `Base` 的有序 `permits` 及三份完整源码，原字段、方法及类头来源可追溯。原样和改名改常量的同源变体均以 `javac --release 17` 完整重编并执行 `java -Xverify:all`。原 class 与重编结果分别逐字节一致，覆盖 `isSealed()`、有序反射名单、final、直接父类和用户方法行为。对两套重编产物单独编译一个合法书写但不在名单中的子类，javac 均拒绝，错误为 `compiler.err.cant.inherit.from.sealed`。
- 缺少允许子类、出现同名原始条目歧义、允许类为 `non-sealed`、Java 8 目标均产生带物理来源的拒绝。无完整子类绑定就不发 `sealed` 头。真实缺类 JAR 的 JVM 反射会跳过无法加载的成员，准入以原始属性和逐名物理绑定为依据。
- 将成功请求的输出预算缩减一个字节，公开报告为 OutputBytes 停止，保留完整物理呈现，无部分 `permits`。Java 头只在名单完整后写成，门面与普通成员共用单次源码写入。

## 定向回归

`cargo test --offline --locked -p jarde-java --test java17_sealed_base -- --test-threads=1` 在包名修复后通过 10 项 sealed 证明测试。早期验收也通过 25 项相邻 record 证明与 2 项 `sealed_unit` writer 测试。

`cargo test --offline --locked -p jarde --test java17_sealed_source --test s1_source_target --test s60_composite_query_pipeline --test class_source_map_contracts --test p4_modern_facts -- --test-threads=1` 在包名修复后的源码上通过 45 项，其中 sealed 公共测试 5 项。复合查询游标测试核对语义版本不匹配的拒绝。重新编译的类族变形用来确认结构准入。

## 包名与物理绑定边界

- 原实编的 `record.permits` 类族在 Java 17 通过 javac 和 JVM 验证，旧实现却把两段当作受限类型名，发射普通类头。公开变形回归先失败，修复后继续通过完整类族重编、JVM 反射名单、方法行为及名单外子类的 javac 拒绝。基类复用包段与类型位置各自的已有拼写规则。复合类源码恢复采用新的语义版本 88。
- 另用单子类 `record.permits.Base` 独立走公开 CLI。Java 17 和 21 的完整输出重编后，JVM 均逐字节输出 `true / record.permits.Child / 29 / -61`，名单外子类均被 javac 拒绝。Java 8 给出目标拒绝并保留声明和成员。另将真实 class 的包段改为 Java 关键字 `default`。JVM 可加载且继承关系成立，公开入口拒绝不具备源码拼写的类名。
- GLM-5.4 通过真实 JAR 核对普通 classpath、含 `module-info` 但按 classpath 加载、同名重复物理子类、顺序根和多版本的绑定。classpath 下的 `module-info` 保持无名模块行为，完整源码重编后执行一致。两个根、前缀根、多版本已启用、重复允许子类均拒绝；以已选物理身份请求禁用多版本下的覆盖类，在基类回绑处拒绝。多 provider 和具名模块策略的拒绝依据现行环境与 HeaderDemandScope 代码，未以 CLI 运行。
- 独立的未命名包类族 `Plain permits Zed, Able` 保留声明顺序，不发射包声明。公开恢复后重编完整类族，`java -Xverify:all` 的反射结果及方法返回值均与原 class 相同，依次为 `true / Zed / Able / 108 / -71`。
- Grok 4.7 Fast 实编并重编顶层 `Z$Right` 正例，同包 `Z` 的存在未改变绑定。`PermittedSubclasses` 的顺序 `Z$Right, Apple` 与 JAR 条目顺序不同，重编后反射名单、简单名、外层类、方法值及名单外子类的拒绝均与预期一致。用真实的 `Nest.Z` 替代顶层 `$` 类时，整个 `permits` 投影被拒绝，另一个已符合形状的 `Apple` 不会单独发布。`javap` 确认 `Nest.Z` 为 public final 直接子类，Luna 修正了拒绝理由，公开报告说明它未满足支持的顶层子类形状并保留物理来源。
- 普通类族投影范围之外的真实嵌套子类、非 final 子类和需恢复其他类级结构的基类仍保留解释。带引导属性、嵌套关系或泛型类签名的类族属于后续证明。