# 直接局部初始器基线

首个正例 `DirectAssignment.length(Integer)` 返回基本类型 `int`，方法内以 `ArrayMaker local1 = …` 接收 `int[]::new`，随后在 `local1.make` 执行数组分配。现代 `javac --release 8 -g:none` 和原生 Corretto 8 `-g:none` 的 `invokedynamic` 均在 BCI 8，`astore_1` 在 BCI 13，CP 分别为 21 和 5。`class-source --policy plain-jar` 当前按既有 lambda 路径内联合成方法源码，局部初始器呈现 `(java.lang.Integer p0) -> new int[p0]`。两腿完整正文原样 Java 8 重编并执行，效果顺序、长度 `5`、负长度和空拆箱行为与原 class 相同。输出 SHA-256 为 `ed0ad860ac88a85bb343e02740d8fa2a754d2a6e2e13fa00beeb0c60908cd891`。实现应将该精确消费位呈现为 `int[]::new`，前后打印与执行结果须保留。

同批 `AssignProbe` 的现代腿三个站点共享同一物理 helper。`length` 是候选初始器，`object` 的混合路径写入经确认声明为 `java.lang.Object` 的局部，`nested` 把站点作为实参。当前保留三处普通 lambda 调用和一个物理 helper。因此它可验证整组拒绝。原生腿 JDK 为三个方法生成不同 helper，可用于检验按物理组独立处理。`object` 的当前组合源码缺少局部赋值所需的转换，独立保留为低级对照。输入、报告和原运行证据位于 `/tmp/jarde-boxed-assignment.ao11S03I`。
