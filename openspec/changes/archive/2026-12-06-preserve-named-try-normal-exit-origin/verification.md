# 具名 try 正常续接来源验收

## 冻结回归与模型交付

GPT-6.2 Astra 通过现有 `Region::Try.normal_exit_bci` 交付。移除来源豁免后，旧实现退出 101，冻结 `caught(I)I` 缺 BCI 15。新实现在 `caught` 和改名、改值、移位的 `handled` 上动态找到异常行尾 `goto`，检查该指令以实际物理方法身份出现在 `try` 语句的派生来源中。具名提前返回对照检查行尾不归该 `try`。两份文件的 rustfmt 通过，七个公共目标启用显式运行对照后 44 项通过，`finite_loop_catch_tests` 另有 18 项通过。

审查后用有序 SSA block 的首末指令限定保护范围，消掉初稿对保护指令的逐项扫描，并使用物理 branch offset 核对 join 和拒绝 clone 身份。冻结 `region.rs` SHA-256 `a263c95501d0304cd04ba4ad47575181bf97663cb54d4f796d9c7ece9a11e15e`，`p3_loop_transfer_forms.rs` SHA-256 `68280dabf52aa3c3be7b2300296f38ba49b3db532416bf9af87f4d937fc696e1`。父级在该版本的两个种子 `5350648285461741569`、`5350648285461741570` 各通过 53 项（九个关联目标，含显式 `--include-ignored`），全工作区、全目标、全功能 CI Clippy 退出 0。

## 独立公共入口与 JVM

使用 JDK 25.0.5.1 `--release 8` 和 Corretto 8 的真实独立 class 文件，从 `recover` 动态定位异常行尾与 `try` 文本段，通过 `class-source` 的完整文本原样重编，在隔离 classpath 上以 `-Xverify:all` 执行。

| 输入 | 两种编译一致的物理指令 | 来源 | 各复跑输出 |
| --- | --- | --- | --- |
| `AlignedLedger.reachUpdate` | 行尾 BCI 20 跳向 29，handler 23 落到 29 | `try` 包含一条对应派生来源 | 5 行逐字匹配，SHA-256 `c650f3c9ce683dd962a614fdff952fdcf14e84d76787ff95ce0497d3546a51e0` |
| `EarlyBranch.run` | 行尾 BCI 13 跳向 22，handler 16 内提前返回 | `try` 无该派生来源 | 5 行逐字匹配，SHA-256 `487a2ae13cb8243e626282a8ef6f93007a87496aad17e20d306f9c7ccc63ceb1` |

`RelayLedger.earlyHandler` 和 `exitsFromBody` 的两种编译输入均保留原拒绝，恢复文本、fallback、质量及来源一致。原 class 各以 JVM 验证并执行，拒绝文本未用于重编。第一轮独立 `AlignedLedger` 良性样本的循环内局部前缀与保护体融合同块，行尾 BCI 21 仍无派生来源，符合本轮完整受保护前缀的证明边界。改用循环前的偏移后，保留改名、改值和真实指令位移，正例及三个控制均通过。融合前缀形状仍有覆盖缺口。