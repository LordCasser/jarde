## Why

Java 9+ 的 `javac` 把 `+` 编译成 `StringConcatFactory` 引导的 `invokedynamic`，而不是 Java 8 的 `StringBuilder` 链。既有恢复把这类站点当作无法呈现的 lambda 引导而拒绝（A04），于是同一份源码在现代编译产物上退化为字节码回退，即使语义完全相同。

本 change 承接 `present-proved-java-structure` 的 2c.22，在自己的 `java8-recovery` 行为规格中统一表达 `StringConcatFactory` 的已证呈现和带来源的拒绝。

## What Changes

- 把 `makeConcatWithConstants` 与无引导参数的 `makeConcat` 站点证明为既有 `+`（`ExprKind::Concat`），不新增区域、不新增表达式，不改 classfile major 版本。
- 严格保持既有拒绝：配方含 U+0002、引导参数超出配方、占位个数与操作数不一致、`makeConcat` 带引导参数时，仍按 A04 拒绝且不写成 lambda。
- `--release 8` 的 `StringBuilder`/`StringBuffer` 链文本与既有拼接契约不变。
- 一元运行时参数保留字符串转换。源码无法保留对象转换和后续求值的先后、结果引用身份或原始链接失败时，保留带物理来源的拒绝。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java8-recovery` 定义两种动态拼接引导的已证 Java 呈现、可观察转换语义及失败时的物理来源。

## Impact

- `jarde-java` 的拼接计划负责引导方法、槽数、配方与形状，表达式降低负责所选目标下的源码等价。已证站点复用现有拼接表示、发射器与来源模型。
- 组合查询按新的恢复语义版本区分结果。
- 输入格式前提：站点由真实 `javac`（现代原生、`--release 17`）或手工构造的 Java 11 类文件产生；不修改产物 major 版本。

## 未成文/假设

- 「同一个类里的真实 lambda 站点不因拼接恢复而改变」由既有 lambda 呈现契约负责，本 change 只把它作为回归证据，未另设 Requirement。
- 「恢复文本整类重编后与原产物运行输出逐行相同」是验收方法，不是本 change 新增的外部契约；它已成为 `add-compiler-profile-semantic-matrix` 的固定矩阵口径。
- 未覆盖 `StringConcatFactory` 之外的引导方法，也未覆盖 `--release 8` 之外的拼接形状；这些不在 `2c.22` 范围内。
