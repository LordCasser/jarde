## Why

Java 21 的类型模式 switch 使用 `SwitchBootstraps.typeSwitch`。当前 reader 可提供物理引导表，源码恢复仍不能区分数字派发和原类型模式。首片从一个类型臂和独立默认臂开始，验证实际空检查、绑定与返回。

## What Changes

- 登记 Java 21 源码目标并保持运行时与物理身份选择独立。
- 对真实 Java 21 `Object` 选择器呈现已证的直接返回类型模式 switch，限一个引用类型臂、独立 default、每臂整数常量。
- 在目标不支持、引导、null、控制流或绑定未证明时保持现有适用呈现及来源。

## Capabilities

### New Capabilities

- `java21-single-type-switch-source`：已证单类型臂 Java 21 switch 表达式。

## Impact

复用 BootstrapMethods、Code 与 SSA，不改变解码或运行时查找。不扩展多类型臂、`case null`、guard、重启回边、枚举、record pattern 或其它消费位置。