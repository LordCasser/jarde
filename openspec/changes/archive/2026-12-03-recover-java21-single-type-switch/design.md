## Context

真实 javac 21 的单 `case String text` 与 default 可编译为同一对象的 `Objects.requireNonNull`、选择器存储、restart 槽 0、`invokedynamic typeSwitch:(Ljava/lang/Object;I)I`、整数派发及各臂唯一返回栈值。类型标签来自引导表中的 `CONSTANT_Class`，绑定未读时 javac 仍写 `checkcast` 和 `astore`。`case null` 使用键 -1，guard 可更新 restart 并回跳，这两种是另案。

## Decisions

1. `SourceTarget` 所有者登记 21，沿既有数值、JSON 和 CLI 解析。已选 runtime、加载域、物理类和依赖身份不受源码目标影响。Java 17 目标沿用现有非预览输出。
2. jarde-java 拥有同一物理方法的证明。复用 reader BootstrapMethods 与确切 `DynamicSite`。核对真实 `REF_invokeStatic java/lang/runtime/SwitchBootstraps.typeSwitch` 的方法描述符（`Lookup, String, MethodType, Object[] -> CallSite`）及仅一个 `CONSTANT_Class` 参数。不得用引导名称或 opcode 独立准入。
3. 对原 `Object` 选择器确认同一个值流的真 `Objects.requireNonNull` 检查及随后传给 indy 的对象。查明 restart 原值为 0 且无其它写入和回边，派发的键 0 是已证类型臂，独立 default 保留未命中。禁止 `-1` null 臂。核对该臂的强转与绑定存储，并确认绑定的合法局部范围。不接受可支配 default 的无条件类型标签。
4. 首片由同一完整静态方法证明。选择器是唯一的 `Object` 参数，除已证的类型派发、绑定与返回流程外不消费其它用户语句或异常表。证实每臂只产生一个 `int` 常量并汇合到唯一 `ireturn`，再以结构化模式 switch AST 发射。沿用原物理来源、预算和显式拒绝。移除的 null 检查、restart、绑定及路由指令留可追溯来源。多标签的类型支配和 guard 重启各自证明。
5. 源码降低保留同次区域的物理分支和归属，负责选择器的 `Object` 静态类型及标签拼写。如果同族成员标签的源码可见性依赖于下游类族装配，首片沿用已有回退。独立 `.class` 下发射 `Outer.Inner` 可能得到无法解析的类型，完整类族是否能折叠由类级装配所有者决定。

## Risks / Trade-Offs

把无 `case null` 的目标误作普通 default 会改变 NPE。任何一项证明不足都保留原可用呈现。同一类型和默认臂的最小合同使值流、异常行为和源代码可以一起验证。