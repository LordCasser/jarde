## 实际输入和边界

真实 javac `--release 21` 的 null-first 和 type-first 入口均以 `Object` 选择器、保存的选择器局部、零 restart、单个 `SwitchBootstraps.typeSwitch` 和 `lookupswitch` 派发。唯一 `CONSTANT_Class` 标签对应键 `0`，null 对应键 `-1`。两者有不同物理目标，null 的块在两种输入中分别排在类型块前后。默认推值后直落唯一 `ireturn`。已有普通 Switch 区域覆盖两个布局。证明以解码后的整数键和目标为准，等价的 `tableswitch` 编码适用同样的物理检查。

本次接受一个已有源名规则能呈现的类型模式、独立 null 和默认分支。复用普通类型标签与源名准入，类型模式必须能与默认共存。共享 null/default 目标、多类型模式加 null、guard、绑定的进一步使用及其他返回控制流仍适用已有规则。

## 职责与契约

1. **AST 与遍历。** `ExprKind::TypeSwitch` 仍有一个 selector、有序 arms 和独立 default。`TypeSwitchArm` 持有 `label: TypeSwitchLabel` 与 `value: Expr`。`TypeSwitchLabel` 仅含 `Type { ty: String, binding: String }` 与 `Null`，使类型标签的两个字段一起存在，也使 null 没有绑定。发射器按臂顺序发射标签和每个臂的结果，遍历照旧访问所有结果。先机械迁移既有类型臂产生者及读写者，核对现有单臂和双数组的公开文本、来源及证明义务。
2. **物理证明。** `typeswitch::prove_type_switch_body` 负责完整 `MethodIr` 上的准入。证书用一个互斥 null 路径字段代替单独的非空检查 BCI。`NullPath::Throws { check_bci: u32 }` 保留已有检查。`NullPath::Returns(Arm)` 持有 null 常量和值身份、推值与转移位置。显式 null 须证明选择器原始 `Object` 参数经保存槽送达已验证的静态引导调用，入口无提前空检查或其他副作用，restart 仅写零一次。用派发键和实际目标定位 null 和类型块，以 CFG 的确切成员与边、真实 cast 和绑定、SSA 读写和入口 frame 中汇合前驱对应关系分别证明三条路径。物理块允许互换，独立默认和单一终结保持。复用此前的所有权与预算边界。错误键、同目标、错配标签、提前抛错或多余效果均走原保守路径，停止保持 `StopReason`。
3. **公开构造。** 原有 Java 21 `report` 准入和 `method_build` 使用同一 `BodyProof`。复核普通区域归属。根据已证物理块顺序将 null 臂插入类型臂前后。两臂都已有各自产值位置，且分属互不重叠的单块，因此比较两个产值 BCI 即可判断次序。类型臂仍复用原源名策略。null 推值在自己结果表达式上有直接来源，转移保留物理来源，公开证明义务反映已提交表达式并覆盖三个结果。对新增臂按现有预算维度计费，保留既有无显式 null 路径的计费。使用恢复语义版本绑定变化。

在各阶段间保留相同的公共入口。也可把 null 单列在表达式上，但发射器将独自决定其位置，所有 AST 消费者还须额外遍历一个分支。已有有序臂可以通用地承载该标签和独立结果。标准 Region 仍表达物理整数派发，源码构造是该区域的已证表示。

## 验收

公开 Engine 检查两种布局，受控整类源码原样重编并 `-Xverify:all` 对照 null、匹配类型、同元素不同秩、其他引用的结果。至少一个变体同时改变类/方法名、结果常量和物理偏移。用合法的 `-1` 改键控制证明 null 可实际落到默认，此时保留兜底。显式 null 推值、类型绑定、各结果和唯一返回均核对物理来源。Java 17、guard、旧单臂的 null 异常与两个数组类型的旧输出分别核对。采用定向预算、取消、公开测试、组合游标及产物绑定、CI Clippy 和严格 OpenSpec 验证。
