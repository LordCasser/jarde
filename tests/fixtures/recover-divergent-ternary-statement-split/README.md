# 终止引用返回的 Java 8 夹具

`DivergentReturn` 的 `value` 共享一个 `areturn`，`same` 和 `separate` 分别对照同型三元与两条实际返回。`ShiftedReturn.selected` 改名、改值并增加前缀及测试调用，把共享返回移到另一 BCI，同时让选中臂分支覆盖可见效果和异常。`RefusedReturn` 提供实参消费、带 `Signature` 的返回、多态表达式和保护区对照。`Drive` 仅为 JVM 行为对照驱动。

从本目录分别以 javac 23.0.1 和 Corretto 8 生成冻结文件。

```sh
javac --release 8 -g:none -encoding UTF-8 -d modern DivergentReturn.java ShiftedReturn.java RefusedReturn.java
/path/to/corretto8/bin/javac -g:none -encoding UTF-8 -d native DivergentReturn.java ShiftedReturn.java RefusedReturn.java
```

公共回归检查原 class 和完整恢复源重编后的输出。所有冻结源文件和 class 的 BLAKE3 与大小由 [语料清单](../corpus-fingerprint.json) 固定。
