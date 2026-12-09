# 共用数组分配方法的直接双返回验收

现代 `javac --release 8 -g:none` 编译自写 `BoxedMulti.choose(boolean)`，两个 `invokedynamic` 位于 BCI 4、10，共用 CP 7、BSM 0 和同一 `lambda$choose$0:(I)[I`。修前公共 `class-source` 普通 JAR 路径保留一条物理 helper 和两个普通 lambda。修后两个独立 `return` 都在原分支位置呈现 `int[]::new`，类源码原子省略 helper，物理方法及两个站点保留在结构化报告。原生 Corretto 8 编译同一 Java 8 源码，BCI 仍为 4、10，但 CP 2、3 分别指向不同 BSM 及物理 helper。该腿保留两条普通数组 lambda。用原生 javac 8 原样重编两份完整恢复源码，再以 `java -Xverify:all` 对比各自原 class，两条分支正常长度、`NullPointerException` 与 `NegativeArraySizeException` 逐行一致。四路输出 SHA-256 均为 `cbd27f9afc50edc2ebd1fc05e987b47576dc518b7b57b0209e5f7690c3f56cd4`。编译、公共报告及执行证据位于 `/tmp/jarde-array-dual-java8.xz14gL9U`。

`p3_immediate_functional_receivers` 20 项通过。共享 helper 的三个正例覆盖改名、BCI 位移以及 `String[]` 与分支方向变化，均经公共 Engine 重编执行。仅当同一物理 helper 的两个候选分别绑定两个直接返回值时才重发正文，测试核对 CP、BSM、BCI 与物理方法报告。开放输入、第三站点、赋值和嵌套实参的同组拒绝，以及共同预算停止均留有对照。`array_helper_census_tests` 4 项通过，其中直接调用和 `ldc` 句柄按实际身份阻止省略。相关普通 lambda 别名、隐藏闭域和 raw helper 对照随联合套件通过。
