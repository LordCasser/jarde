> 命名由 `jarde-java` 负责。`report.rs` 使用本方法的发射事实收集限定符首段，`names.rs` 的 NameTable 分配槽名，Builder 使用同一约束分配合成名。

## 1. 固定名称改绑的实际反例

- [x] 1.1 将默认包 arg0 的 static field read/write 与外部 static call 对照整理为最小永久 Java8 主类，helper/runner source-only；保存完整原/JADX/jarde 基线、hash/Code，并保留 null/非 null 下成员目标和双方字段值的逐行结果。
- [x] 1.2 覆盖包首段 `java`、`arg0`/`arg0_2` 连续冲突与未引用的冲突 CP 项。冻结输入保持单 class，生成式 debug 和包首段场景使用临时 JDK 输入。[夹具说明](fixture-notes.md)

## 2. 扩充既有命名约束

- [x] 2.1 从本方法的普通静态调用与字段 claim 收集可发射类型路径的首段，合入现有简单 `static final` 写入约束。同类普通裸调用保留原名，同类显式泛型调用保护实际限定符。[验收记录](verification-fields.md)
- [x] 2.2 沿用 NameTable 和已统一非槽名称候选，覆盖默认/debug/分段局部/后缀冲突；保留 raw 与 Collision 证据，确认声明和引用一致、静态成员语义不变。[验收记录](verification-fields.md)
- [x] 2.3 限定符条目、槽名及合成名候选沿既有账本计费，定向验证低预算、取消和多碰撞停止。对照 Essential/All 正文及 All 的 BCI、CP、member 来源与重放名称。详见[验收记录](verification-fields.md)。
- [x] 2.4 当外部泛型静态调用的常量池 owner 和实际发射的声明类不同，保护实际限定符。保留基线正文需要的普通 owner；原样重编执行调用、参数对象身份和 null 对照。[验收记录](verification-fields.md)
- [x] 2.5 当外部泛型静态字段的声明类不同于常量池 owner，保护实际发射的字段读写限定符。保留简单 blank final 写入规则；原样重编核对被读写字段和原物理引用。[验收记录](verification-fields.md)
- [x] 2.6 让普通和泛型静态调用的 All 直接源段携带实际 `invokestatic` 的常量池索引及物理方法身份。复用现有已解码指令提供的索引。[验收记录](verification-fields.md)
- [x] 2.7 让静态字段读写的 All 直接源段携带实际字段指令的常量池索引及物理方法身份。用原 `Fieldref` owner 和声明 owner 不同的输入验证。[验收记录](verification-fields.md)

## 3. 完整执行与 root 验收

- [x] 3.1 原样重编译实际恢复完整类，执行冻结 fixture、两份默认包反例的 12 项与包前缀反例的 3 项，校验静态返回值、双方字段和 null 参数。[验收记录](verification-fields.md)
- [x] 3.2 root 独立审读名称约束来源及限定符选择，复跑 final-static、static-call、field、invocation、alias、lambda、deferred-order 和命名/预算相邻回归；新增方法引用或类级成员债务单列。[验收记录](verification-fields.md)

### 门禁与独立债务备注

- （原通用门禁/独立债务备忘 3.3）root 统一 Java 包、census/fingerprint、fmt、严格 clippy 和 OpenSpec strict；记录确切既存门禁债务，不把本次可编译范围扩大成项目级编译承诺。
