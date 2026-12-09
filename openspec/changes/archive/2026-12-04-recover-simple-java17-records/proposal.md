## Why

JV-C 将现代源码恢复从 reader 已提供的结构事实推进到可重编的类声明。当前 `Record` 属性可以读取，但类源码没有经过证明的 `record` 表达，已有 Java 7/8 目标也无法表示这种声明。

## What Changes

- 对请求 Java 17 源码目标的顶层公开 record，首片覆盖由 `int`、`long` 组件组成且只含 Java 17 默认成员的类。
- 保持组件顺序、反射形状、构造器和默认访问器与对象方法的行为。保留原物理字段和方法记录。
- 显式拒绝本片无法证明的 record 声明，避免把含自定义行为的物理类呈现成无该行为的 record。

## Capabilities

### New Capabilities

- `java17-record-source`：通过公开类源码入口呈现已证 Java 17 record。

## Impact

首次将 Java 17 接入源码目标登记和现有类装配。复用中央 reader、同次 Code 及 class-file 来源，保留 Java 7/8 输出和运行时选择契约。本片不扩展其他 record 组件类型、泛型、注解、嵌套 record、自定义成员、sealed 或模式匹配。
