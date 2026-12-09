# 后续局部写入与专项集成验收

## 后续局部写入

类源码只把已证顶层覆盖写入的整个右值呈现为数组构造引用。该写入与前置的带初始化器声明分别映射至同次方法内的真实 store。复用计划证明两者绑定到同一 `LocalVariable`，实际声明提供 Java 目标类型。保留局部、前置求值与后续读取。遇到未证明的同组站点或预算停止时，保留普通 lambda 和物理 helper。

父级重放同一 [双编译器基线](verification-2.3d.2b-baseline.md)。在两份公开 plain-JAR `class-source` 输出中，先保留 `ArrayMaker local2 = seed(arg0);`，再呈现一次 `local2 = int[]::new;`，后续调用仍读 `local2`。物理 `lambda$length$0` 报告保留，较新 javac 的描述符为 `(Ljava/lang/Integer;)[I`，Corretto 8 为 `(I)[I`。两份整类源码均原样用 Corretto 8 重编，并在 `-Xverify:all` 下与各自原 class 比较。正常长度、零长度、两个负值及空值路径的五行输出逐字节一致，SHA-256 为 `7258f2bd2e7976987276f131a93282f0efedd9fca9be62daf718c66ce2bdff73`。

公共回归还覆盖换名、元素类型、位移、构造引用之后的同类静态返回调用。以参数写入、槽位复用及条件内赋值检查拒绝边界。预算测试核对 lambda 和物理方法是否合组保留。核对时采用真实 SAM 依赖和真实描述符，允许两种编译器选择不同的基本类型或包装类型槽位。

## 联合集成门禁

最终冻结在 Oracle JDK 25.0.5.1 与显式 Corretto 1.8.0_432 下，采用两个 CI 种子。每种子均通过函数式恢复 28 项、类源码 114 项、类来源映射 7 项和语料指纹 5 项。类源码和语料各有一个原有 ignored 用例。CI 全工作区、全目标、全功能 Clippy 按六项既有例外通过。测试文件通过 `rustfmt`，报告源内四处既有差异与改动前相同。`git diff --check` 通过。

集成冻结 SHA-256 为 `report.rs` 的 `ecc96c4f3bbf9b4d5c2d4fc7292e7b2a9fd3ae61805f08a98850343db283d9b9` 和 `p3_immediate_functional_receivers.rs` 的 `74e50483c2c63882c7143b0be2ccdd2fee4f655f87cf21015e031c721261f7d5`。独立 CLI 回放使用格式化前的同一实现。最终 `report.rs`（`f42541e956550bb2b84e7fc0b12b0aef9b801763aefd1545f0aa6b326f3fccc2`）仅重排格式，`rustfmt` 对长匹配臂加等价花括号。该冻结采用具名 `try` 修复之前的 Builder，隔离并发任务。

Magpie GLM 5.4 交付后续赋值。父级反例证明末尾存在同类静态调用并不决定数组站点的消费位置，增补真实顶层覆盖写入加末尾调用的回归后验收。两腿整类执行、物理身份与整组拒绝各有独立证据。[其他两种消费位及 JADX 对照](verification-2.3d.2a-3.md)
