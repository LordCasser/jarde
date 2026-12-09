## Why

真实 Java 21 `case null` 类型模式 switch 将 null 派发到独立整数结果。现有恢复只识别先检查选择器非空的类型模式 switch，因此这类方法仍以字节码兜底呈现。

## What changes

- 针对 Java 21 源码目标，恢复 `Object` 选择器、一个已证类型模式、独立 null 分支和独立默认分支构成的直接整数返回。
- 保留选择器求值、三条结果路径、绑定及物理来源。按实际派发关系识别 null，支持 null 分支位于类型分支前后生成的两种已证布局。

## Capabilities

### Modified capabilities

- `java21-single-type-switch-source` 增加独立 null 结果的可观察契约。

## Impact

影响 `jarde-java` 的类型模式表达式、现有 `typeSwitch` 证明、公开构造及来源记录。源码目标和物理选择环境继续分别决定表达能力和输入定义。
