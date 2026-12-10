## ADDED Requirements

### Requirement: Proved synthetic bridges hide alongside metadata-bearing targets and visibility forwards

当闭合归档中的 `ACC_SYNTHETIC | ACC_BRIDGE`（`public`、`protected` 或包级）方法经证明严格转发至携带标准源码元数据（签名、异常、注解、参数名、`Deprecated`）的同类型协变/擦除目标（桥异常声明属于已解析父契约或目标异常），或转发至同包非 `public` 直接父类的 `public` 非静态非终态方法，且该桥自身引用的类型与父契约闭合时，恢复流程 SHALL 隐藏该桥方法；缺失桥自身依赖、桥独有异常、未知属性或跨越中间父类的转发 MUST 被拒绝。

#### Scenario: Generic covariant bridge with narrowed throws or unrelated missing dependency hides cleanly

- **WHEN** 类在闭合归档中实现泛型父类或接口并声明带 `Signature`、`Exceptions`、注解或 `MethodParameters` 的重写方法（即使类内其他无关成员引用缺失外部类型）
- **THEN** 恢复产物 SHALL 仅输出真实源码方法而不产生重复签名声明，经重编译执行后行为与原始类一致

#### Scenario: Package-private superclass visibility bridge hides without breaking callers

- **WHEN** `public` 类继承同包非 `public` 直接父类并通过 `invokespecial` 生成不变签名可见性桥转发至父类的 `public` 实例方法
- **THEN** 恢复产物 SHALL 隐藏该可见性桥，且跨包调用方与同类调用方经重编译执行后均与原始类一致

#### Scenario: Bridge with bridge-only exception or grandparent skip stays declared

- **WHEN** 合成桥方法携带父契约与目标均未声明的异常或未知属性，或通过 `invokespecial` 越过直接父类转发
- **THEN** 恢复流程 MUST 拒绝隐藏该桥方法

### Requirement: Modern nestmate and inherited-helper enum constant subclasses fold cleanly

当枚举常量匿名子类经构造器、静态初始化及引用普查证明无外部逃逸引用时，恢复流程 SHALL 同时支持 Java 8 合成桥构造器、JDK 11+ Nestmate 私有直调构造器（含顶层枚举与共享外层 `NestHost` 的嵌套枚举）、JDK 17+ 隐式 `PermittedSubclasses` 以及常量体自身经子类名调用继承自父枚举的静态辅助方法，并将常量体折叠进父枚举；破损的 Nestmate 互证、未证额外 `PermittedSubclasses`、外部调用或 `getstatic` 子类名泄漏 MUST 被拒绝。

#### Scenario: Enum constant bodies calling parent static helpers or compiled with JEP 181 fold and recompile

- **WHEN** 顶层或嵌套枚举包含带方法体的常量子类（调用父枚举静态辅助方法，或由 JDK 11+ / JDK 17+ 以 Nestmate 与隐式 `PermittedSubclasses` 编译）
- **THEN** 恢复产物 SHALL 将全部已证常量体折叠进父枚举声明，经重编译执行及反射校验后与原始类一致

#### Scenario: Broken nest reciprocity or unproved external use refuses enum folding

- **WHEN** 枚举常量子类缺失互证 `NestHost`/`NestMembers`、版本低于 Nestmate 却省略桥构造器、存在外部引用或 `PermittedSubclasses` 含未证子类
- **THEN** 恢复流程 MUST 拒绝折叠该枚举常量体并保持保守输出
