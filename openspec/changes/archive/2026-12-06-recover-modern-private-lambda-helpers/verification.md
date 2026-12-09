# 私有实例 lambda 伴生验收

## 独立公共入口复验

以 JDK 25.0.5.1 分别编译现代 native 和 `--release 8`。父级从闭合 JAR 分别通过 CLI `class-source` 和 `recover` 获取整类及物理站点。对四个正例，实际报告保留物理 companion 的 private、synthetic、非静态和 Code，类文本省略该声明，投影来源覆盖该站点。原样整类源码与配套源在隔离目录重编，`java -Xverify:all` 的输出与输入 JVM 逐字节一致。

| 输入 | 原句柄 | 站点 BCI/CP | 行数 | JVM 输出 SHA-256 |
| --- | --- | --- | ---: | --- |
| `CaptureOrderAndContext` native | `REF_invokeVirtual` | 5/13 | 5 | `f23494a6e422d8657b2255c21e7e06c187f8b4991cc7a043c856ef8c7858ea2a` |
| `CaptureOrderAndContext` `--release 8` | `REF_invokeSpecial` | 5/13 | 5 | `f23494a6e422d8657b2255c21e7e06c187f8b4991cc7a043c856ef8c7858ea2a` |
| `BindInstance` native | `REF_invokeVirtual` | 15/29 | 5 | `0851534ca5c4e1639a97a87a14caa3c7c3985bfa53a40a12ff661e1e40c3867e` |
| `BindInstance` `--release 8` | `REF_invokeSpecial` | 28/41 | 5 | `0851534ca5c4e1639a97a87a14caa3c7c3985bfa53a40a12ff661e1e40c3867e` |

组合变体改了类和方法名、捕获值与类型，并加入创建时的输出效果。其两种编译结果还改变了物理 BCI 与 CP。两次创建分别绑定不同实例，创建后修改字段，两支 SAM 调用读取各自当前实例字段，保留 int、long 捕获及实参约束。

同源负控用真实 javac 分别生成有 `NestHost` 的 `Family$Child` 及有 `NestMembers` 的 `Family`。两个原 class 均过 JVM 验证。公共类报告均保留原虚调用伴生、转发调用和拒绝诊断，无重命名或省略。两个负控用于验证拒绝，未对其恢复文本主张可重编。另一实例接收者、声明标志错误与站点错配由 Java 层定向单测覆盖。

## 交付记录

GLM 5.4 实施 Java 层，首次交付 881 个单测通过。父级审查指出逐候选重扫方法和重复计费后，修订为同一方法按实际 `(BCI, CP)` 一次遍历，无有效虚调用候选时不遍历，修订后 883 个单测通过（两项默认跳过）。公开闭域及物理报告的独立复验使用 `lambda.rs` `a1b1d8761b5e23378ff878e7575fa1762eac414fc99d99b99402ea352ec8835f`、`report.rs` `fdcd71f8420a1090754ef888ac1f385b376b9c4c9c754b55bd7fd7c768681afe` 和 `facade.rs` `1e14fe19edc526d7eae35ec1cfe8a67b06384cf425a5a20d7823ed4aba76986d`。

Grok 4.7 Fast 将声明匹配接入既有类级事务，根门面以同一结果编排归属和缺项诊断。矩阵初稿固定 major 69，审查时移除该限制并复用已有报告。定稿 SHA-256 `4f72b8fb23b80b6ea5e351311415ad22c456d33b20b720d80acaed8c3e9ab91e`。委派验证在 JDK 25.0.5.1 与 Corretto 8 上通过矩阵、块体及直接调用别名三套共七项，另有一个 JADX 对照默认跳过。矩阵账本为 15 通过、1 预期拒绝，失败、不可比和超时均为 0。

在同一冻结版本上，父级用 JDK 25.0.5.1 与 Corretto 8 运行七个关联目标。两种子 `5350648285461741569`、`5350648285461741570` 各 47 项通过、4 项默认跳过，覆盖矩阵、块体、别名、伴生、类源码停止、句柄和适配；Java 恢复库另有 883 项通过、2 项默认跳过。同一矩阵二进制改用 JDK 23.0.1 与 Corretto 8 后两项通过，现代 native 捕获行实际输入为 major 67。同版本按 CI 参数执行全工作区、全目标、全功能 Clippy，退出 0。
