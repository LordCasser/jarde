## Why

语句位的构造会丢弃结果，构造器的副作用与异常仍可观察。构造证明此前无法为编译器生成的丢弃指令找到 Java 语句位置。[巡查证据](../../../evidence/java-syntax-2026-10-03/statement-new-patrol/README.md)

## What changes

Java 8 恢复在构造、实参和唯一结果丢弃均已证明时，呈现一次独立的 `new X(args);`。无法证明与周围求值顺序等价的构造继续保留物理来源和拒绝。

## Capabilities

### Modified Capabilities

- `java8-recovery` 增加对象构造结果丢弃时的语句呈现契约。

## Impact

`jarde-java` 在已有构造证明内绑定丢弃，并在方法正文呈现表达式语句。公共 `class-source` 验证覆盖副作用和独立调用拒绝。
