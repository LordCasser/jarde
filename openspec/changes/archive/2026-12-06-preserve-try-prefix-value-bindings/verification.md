# 具名 try 前缀绑定验收

原缺口在公开方法报告中标为 `Structured`，没有 fallback。前缀已呈现的合成值在同一物理块重走时被再次声明，造成 `savedN = savedN` 和 javac 重声明错误。修复以同次状态中已经发布的物理绑定或拒绝判断停止重放。计数 `for` 更新、短路和 `switch` 的预占仍走已有首次呈现路径。

## 独立整类重放

父级通过 CLI 分别执行 `recover --evidence source_map` 与 `class-source`。下表是绑定声明的直接物理来源。每一声明只出现一次，均在对应保护范围之前。三个公开方法恢复均无 fallback，完整类源码原样交给 Corretto 8 重编，在 `-Xverify:all` 下与同一原 class 的七行输出逐字节一致。

| 输入 | 保护范围 | 前缀声明直接 BCI | JVM 输出 SHA-256 |
| --- | --- | --- | --- |
| `TryPrefixLocal` 现代 javac `--release 8` | `[41,45)` | 0、12 | `800ae72d7b2c0a92ea48fba16b9eb4c166fdf09b6c66bcffd1b03a06d49cab58` |
| `TryPrefixLocal` 原生 Corretto 8 | `[41,45)` | 0、12 | `800ae72d7b2c0a92ea48fba16b9eb4c166fdf09b6c66bcffd1b03a06d49cab58` |
| `p07.Probe` | `[252,273)` | 115、127、158、170、198、210 | `1ba836b9936dec3a2ff7d0c5bd529c9a65962f303f1f1e0bdd56200e75814a46` |

## 公共回归与边界

`p3_typed_catch` 中的 `ShiftedPrefixGuard` 组合了改名、改值和前置位移。现代 javac 和 Corretto 8 分别生成输入，分别经 Engine 取得整类文本和方法映射，原样重编各自的类。正常、保护调用抛错、同型异常从前缀逃逸三条路径一致。前缀与体内各自读取 `System.out`，两者拥有不同物理来源，体内保存值保留在实际保护区。

Grok 4.7 Fast 实施 Builder 重放门和测试。父级复验三个原始输入，要求复用现有工具链选择并编译原样产出。拒绝分支采用同一个重放门。已复验既有拒绝和停止边界。未找到简单的真实 javac 形状能同时触发前缀绑定拒绝、保留具名 `try` 并观察到重放这条拒绝，因而此特定路径的依据是状态及调用链审查。尝试的赋值表达式实际成功物化一次，未把它当作拒绝测试。

实现 `lower.rs` 与公开回归 `p3_typed_catch.rs` 的 SHA-256 分别是 `947a517308ee71298e58c4c39acdfcb3b577630ce0ae02ee6d9b34cb8d2a1a6f` 和 `215529cda15e96a32b5bba81381602afd12b743946f3f510cd7518b2c14e48f3`。

独立冻结门在两个 CI 种子 `5350648285461741569` 和 `5350648285461741570` 下各通过 17 个测试目标、120 项（11 项默认跳过）。后续联合门初次发现测试 helper 的显式生命周期触发 Clippy，以及异常作用域测试对 javac 诊断语言的假设。Luna 分别修复测试签名和诊断键。修订后的四个目标双种子各通过 20 项，另行启用的三项 JVM 对照、CI Clippy 和两个修改测试文件的格式检查均通过。
