## 1. 冻结行为与有效拒绝边界

- [x] 1.1 在 `recover-conditional-values` 的 `<clinit>` 显式赋值验收后，用当前 CLI 原样重放 `assert-core/replay.py`：记录 subject/runner/CLI/JADX 哈希、`javap` 和原/JADX/Jarde 的完整源码、javac 与 `-Xverify:all` `-ea`/`-da`/选择性启停输出；证明当前差异只是源级形态，历史 BCI 13 RED 不冒充现状。
  验收：[2026-09-26 当前三方重放](../../evidence/java-syntax-2026-09-24/assert-core/replay-2026-09-26.md)保存输入/工具哈希、完整源码、javap、javac 与三种启停模式；原/JADX/Jarde 正例和错误 owner 控制均能重编或通过验证器，执行相同。旧 BCI 13 RED 已标为历史结果，现仅剩 `assert` 语法与合成标志的类级投影。

- [x] 1.2 冻结无消息、两条以上断言及类静态初始化有其他效果的 Java 8 正例，和 wrong-owner、非 0/1、额外读取/写入、改变异常处理器或构造器的 JVM 可验证反例；逐例保存物理 class SHA、关键 BCI/descriptor/flags、原/JADX/Jarde 重编与运行状态。无效 classfile 不计作拒绝证据。
  验收：[当前 CLI 三方边界重放](../../evidence/java-syntax-2026-09-24/assert-core/extensions/replay-current-2026-09-26.md)包含完整源码、哈希、BCI/descriptor/flags、Java 8 编译及 `-Xverify:all` 运行结果。异常处理器类合法验证；Jarde 对 `check(Z)V` 明确输出 explanation-only 拒绝标记与 BCI/原因，其类文本碰巧可编译但不作为该方法的行为等价输出。同字段第二次 `putstatic` 使用仅 flags 补丁的 verifier-valid class，Jarde 保留两次赋值，Java 8 编译器因 final 字段重复赋值而拒绝。非 0/1 类复用 SHA `b52d39dd…` 的既有 fixture，未重复造例。

## 2. 证明类级开关和每条断言


## 3. 类源码原子投影


## 4. 架构师独立验收


> **2026-10-04 root 账本核对（重复立项记录）**：本片（2026-09-26 立）的 2.1–3.1 功能实质已由后立的 `recover-assert-statement-sugar`（root 验收 30e54613，证据 `evidence/java-syntax-2026-10-03/assert-stmt-patrol/asg/`）实现并验收：合成开关判据（字段名+ACC_SYNTHETIC+`<clinit>` 标准取反形+最外层外围类校验）、每条断言的条件/消息/抛出与求值序、类级 all-or-nothing census（每成员 Fieldref 物理操作闭合全字段）、原子投影（隐藏字段与 clinit 行、剩余为空则整 `<clinit>` 省略）、两断言态三方对照与 corpus 双腿。**本片 tasks 不因此代勾**：其要求更细的定向测试粒度（2.1 的"真实 BCI/flags/按需读取数"、2.2 的"认领 BCI 与来源"比较）与 **3.2 预算计费/取消（asg 无对应测试）** 仍未满足，4.1/4.2 的 root 复核亦按本片口径未做。**残留范围收窄为**：(a) 3.2 预算/取消的半投影禁止测试；(b) 2.1/2.2 的定向测试粒度补齐；(c) 4.1/4.2 验收。立项失误记入 handoff（新立 assert 片前未先查既有 change，与 bridge 域的成功规避相反）。

## 已由主线重构取代说明（2026-11-26 归整）

后续全类 `assert` 开关证明、`<clinit>` 剥离、外层有界链及 `ClassModificationPlan` 原子提交已由 `restructure-demand-driven-recovery`（S1 BV/BW 与 S5-6.1 `s51_class_modification_plan.rs`）完整实现接管，不再在此旧草稿重复保留未勾选任务。
- （已移交主线）2.1 从同一次类读取的物理 Fieldref/`<clinit>` CFG/SSA 证明开关字段唯一、flags/descriptor 可由 Java 8 `assert` 重建、初始化来自当前类 `desiredAssertionStatus()` 的标准布尔取反且相对其他静态效果顺序等价；wrong-owner、非 0/1、重复写入和不匹配字段名均拒绝。定向测试核对真实 BCI、flags、拒绝原因和按需读取数。
- （已移交主线）2.2 用已有区域/AST/SSA 证明每条开关读取及其条件、可选消息、`AssertionError` 构造/抛出、直通/汇合与异常边完整闭合，表达式只在原路径求值一次；无消息/带消息和副作用计数正例准入，旁路入口、未知 overload 或处理器跨越反例拒绝。定向测试比较认领 BCI 与来源。
- （已移交主线）2.3 扫描本类所有可达开关读取与写入，只在它们被 2.1/2.2 整组覆盖时发布类级证明；另一方法额外读、第二次写或单条未证明时全部拒绝，定向测试确认不出现部分准入。
- （已移交主线）3.1 在既有类级投影接缝加最小 `assert` 语句形状：成功时整组替换守卫并省去由编译器重新生成的字段及赋值，保留其余 `<clinit>` 语句、物理成员和独立 `RecoveryReport`；原类与输出类的字段反射、断言开关和异常行为定向测试逐项相同。
- （已移交主线）3.2 对候选、类内闭包、来源和二次发射按现有预算计费并轮询取消；低读取/IR/输出预算或取消时不发布半投影，essential/all 正文相同，库与 CLI 测试核对停止原因、物理记录和源码哈希。
- （已移交主线）4.1 root 在独立目录从冻结 Java 8 源重编，对原/JADX/Jarde 完整类分别运行 `javac --release 8` 和 `java -Xverify:all` 三种断言模式；逐项比较 guard/detail 次数、消息/异常身份和合成字段反射，并复跑 1.2 每条有效反例，确认未错误写 `assert`。
- （已移交主线）4.2 root 审读全类闭包、来源、预算及物理/投影分离；运行相邻条件值、字段初始化、类源码、reader census/fingerprint 定向回归、`cargo fmt --all -- --check`、适用严格 Clippy 与 `openspec validate project-proved-assert-statements --strict`，只在证据满足后勾选任务。
