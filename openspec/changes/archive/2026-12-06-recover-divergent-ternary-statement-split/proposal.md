## Why

Java 8 编译器可让两条互斥分支共用一次引用返回。`Integer` 与 `String` 两臂可分别返回为 `Object`，共享返回形目前会因条件值类型无法证明而留下整方法引用。[历史巡查](../../evidence/java-syntax-2026-10-05/ternary-merge-type-patrol/README.md)

## What Changes

把已证的终止引用返回呈现为 `if/else`，每条分支在原求值路径上各自返回。保留条件及返回值的来源，遇到无法证明的其它消费位置或返回声明时保留拒绝。

## Capabilities

### Modified Capabilities

- `java8-recovery` 支持返回 `Object` 的方法中已证异型引用值的终止分支返回。

## Impact

`jarde-java` 的方法降级拥有呈现决策，复用现有分支、值汇合和依赖证明。验证使用公共 Engine 输出重编执行，覆盖共享 `areturn` 和实参消费对照。
