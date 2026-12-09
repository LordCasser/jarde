## Why

现有 Java 21 类型模式 `switch` 可呈现一个已证明的类型分支与默认分支。真实 javac 生成的两个基本类型数组分支在带默认整数结果的同类方法中仍以字节码兜底呈现。不同基本类型数组的类型关系可直接从数组描述符证明。

## What changes

- 呈现按实际派发顺序排列的两个基本类型数组模式、各自的整数结果，以及独立默认分支。
- 保留匹配、默认、null 和原始字节码来源。遇到无法证明的派发、绑定或续接时沿用既有保守呈现。

## Capabilities

### Modified capabilities

- `java21-single-type-switch-source`：在单臂契约外明确上述两臂子集。

## Impact

`jarde-java` 的类型模式表达式、现有 `typeSwitch` 证明与构造路径，以及面向 Java 21 的整类回归。
