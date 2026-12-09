# 直接调用实参基线

现代 `javac --release 8 -g:none` 和原生 Corretto 8 `javac -g:none` 均编译 `NestedArrayArgument.run(Integer)`，`invokedynamic` 在 BCI 3，调用 `choose:(ILArrayMaker;ILjava/lang/Integer;)I` 在 BCI 12。`before()` 和 `after()` 分别在站点前后。公共普通 JAR 恢复已使用 `(ArrayMaker) ((java.lang.Integer p0) -> new int[p0])` 作为第二个实参。两个原 class 和两份原样恢复源码在原生 Java 8 中均保留 `before`、`after`、`choose` 顺序、返回 `35`、null 拆箱与负长度异常，含 `Integer.MIN_VALUE`。

`OverloadedArrayArgument.run` 还定义了不同结果的 `choose(IntMaker,Integer)`，其中 `IntMaker` 的参数是 `int`。两条编译输入都在 BCI 0 创建 `ArrayMaker`，BCI 6 绑定 `choose:(LArrayMaker;Ljava/lang/Integer;)I`。将恢复源码中的 typed lambda **仅作实验**替换为 `(ArrayMaker) int[]::new` 后，两个完整恢复类在原生 Java 8 均可重编并逐行复现原行为。移走 `(ArrayMaker)` 的重载反例在两条腿上均报告 `reference to choose is ambiguous`。原始、原样恢复和保留转换实验的 JVM 输出 SHA-256 均为 `ee0424e0807d76c1fdcc68aeee16f0c0a4948beb2acbe8c40c688d2deb0e3916`。证据在 `/tmp/jarde-array-argument.H8YVcZ0v`；手工替换实验仅用于边界判断，功能验收须用公共 Engine 实际产生的完整源码。
