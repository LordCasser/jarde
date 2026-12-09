# 数组构造引用的局部声明和调用实参验收

闭域类源码的两种站点均在同次 typed AST 重发。声明初始器使用实际局部类型和源码拼写。调用实参使用末尾顶层 `return` 的真实同类 `invokestatic` 及实参在描述符中的类型，保留由原恢复路径放入的明确转换。根门面继续按物理 helper 用途整组提交。独立的方法和物理成员报告不受类源码省略影响。

## 局部声明初始器

OpenJDK 25.0.5.1 `--release 8` 和原生 Corretto 8 两腿各重放 `DirectAssignment.length`、不同元素类型和拼写的 `LocalInit.count`、增加前置效果并移位的 `ShiftedInit.size`。公共普通 JAR 类源码准确替换局部声明的整个初始器，保留声明、方法的 `int` 返回和打印次序。完整类原样重编，正常值、负长度和空包装值的行为逐腿与原 class 相同。开放单 class 保持物理声明和普通 lambda。共用 helper 有未证明站点及投影预算停止时均保留整组。测试从真实方法表取 helper 描述符，能区分编译器选用的 `int` 与 `Integer` 槽。

## 静态调用直接实参

`NestedArrayArgument.run` 恢复完整的 `return choose(before(), (ArrayMaker) int[]::new, after(), arg0);`。`OverloadedArrayArgument.run` 保持同一转换以选择 `ArrayMaker` 重载。CLI 的四份恢复源用原编译腿重编，在 Corretto 8 `-Xverify:all` 下比对正常结果 `35`、`before`、`after`、`choose` 的顺序和 null、负数组长度、最小整数异常。四份原类与恢复类输出按腿一致，SHA-256 为 `ee0424e0807d76c1fdcc68aeee16f0c0a4948beb2acbe8c40c688d2deb0e3916`。删除 `ArrayMaker` 转换的独立对照在两编译器均因重载歧义编译失败。实例调用、不同物理 owner、错误参数类型、更深嵌套均保持拒绝。预算停止及共享 helper 的一个站点失证时不会发布半组。

## JADX 对照

JADX 1.5.6 对同一双编译腿的 JAR 均将数组构造展开为 `i -> { return new int[i]; }`。单个 `NestedArrayArgument` 恢复类原样重编，使用与原 class 相同的输入顺序，16 行打印、返回和异常输出相同，两腿 SHA-256 均为 `e19cb47f726200606b514b723070853b65267cdc27f913674daf2f4ccda1af63`。`OverloadedArrayArgument` 的恢复类缺少消歧转换，两腿均在 `choose` 调用处出现 javac 重载歧义。Jarde 保留的转换通过该类的完整重编对照。JADX 重放产物位于 `/tmp/jarde-boxed-jadx-comparison.hufpojwa`。

## 共同门禁

同一最终源码快照以 Oracle JDK 25.0.5.1 和显式 `JAVA8_HOME` 的 Corretto 1.8.0_432 运行两 CI 种子。每腿通过函数式恢复 25 项、类源码 114 项（其另有一项原有 ignored）、类来源映射 7 项。CI 工作区全目标、全功能 Clippy 按六项既有例外通过。局部声明由 GLM-5.4 实施，GPT-6 Luna 修复双编译器测试适配，GPT-6.2 Astra 实施直接实参并统一两处测试的实际描述符读取。父级要求实参证明扫描遵守计费，核对物理调用锚与最终联合验收。该快照的 Java 报告源 SHA-256 为 `f1675ae592090d5174735d12d0a6a89ca7e3d739cae2984d90f60abfe6172305`。
