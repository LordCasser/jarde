# 当前主线 root 复核（2026-10-09）

root 用 CLI9（`/private/tmp/jarde-generic-calls-candidate-v9-cli`，SHA256 `5bb2fcfdcf958839f0b1e060a2e55114510c6115cb225ec3279d7d7adf95e006`）实际重放两条冻结 TR 输入。`class-source --class TR --policy single-class --format json` 的完整 argv、exit、输入及双流 hash 在 [cli-run.json](results/current-main-2026-10-09/cli-run.json)，两条原始报告均 exit0。真 javac8 输入 SHA为 `7e4831366bb775adf65924b597ffbc1ba0bd136a6bd8e0d0a2baf8eb899fcda1`，javac23 Java8目标输入为 `1401152b546f9dd1528fc9683882ac9334b04944dba01a79ffb6892c6025660d`，与永久 fixture 一致。

真 javac8 的 `one()` 已恢复为单资源 TWR，`two()` 仍有拒绝标记。root 保留全部成员，使用 javac23 `--release 8`、空classpath/sourcepath和各腿新建classes目录编译完整生成源码；编译及运行不借用原输入。完整源码、命令、双流和hash见 [fullclass-run.json](results/current-main-2026-10-09/fullclass-run.json) 及相邻文件。

真 javac8腿完整重编 exit1：拒绝的 `two()` 缺少返回语句。因此该腿的完整类编译/验证运行验收未满足。javac23腿完整重编exit0，`java -Xverify:all` exit0，输出依次为 `closed:p`、`used:p`、`closed:qb`、`closed:qa`、`used:qaused:qb`。

旧 `roundtrip-single-resource/compile-and-run.txt` 删除拒绝成员后验证了 `one()` 路径，仍是有效的局部证据，但不满足任务3.1的完整类要求。主线 `82090226` 的实际 [CI 37892494665](https://github.com/LordCasser/jarde/actions/runs/37892494665) 四项通过，为既有负控制与常规门禁提供证据，不能替代失败的完整类腿。

真 javac 8 多资源形和 CF-17/P08 账本仍需要独立处理。

## 2026-12-03 复跑

两份冻结输入的 `TR.one(String)` 都恢复为单资源 try-with-resources，方法无引用或拒绝代码。OpenJDK 23 编译输入的完整渲染能原样重编并验证运行，五行 stdout 和原 class 相同。冻结真 javac 8 类含双资源 `two()`，该方法保持拒绝，完整渲染在此因缺少返回语句编译失败。3.1 使用下段的单资源完整类作为行为验收。

为按既有单资源范围验收完整类，使用输入侧仅定义单资源 `one(String)` 的同源 [TR.java](../../../../tests/fixtures/p3-twr-lead-sequence/single-resource/TR.java)。分别用 Corretto 8 和 OpenJDK 23 `--release 8` 编译，两个 `one` 的反汇编指令和异常表分别与对应冻结方法一致。`single_resource_class_round_trips_with_both_jdks` 通过公开 Engine 恢复完整类正文并原样在隔离目录重编，经 `java -Xverify:all` 验证，原始输入与恢复源码均输出 `closed:p` 和 `used:p`。冻结真 javac 8 原整类的结果仍如上段。以配置 `JAVA8_HOME` 和 `JARDE_TEST_JAVA_HOME` 的 `cargo test --offline --locked -p jarde --features test-support --test p3_twr_lead_sequence -- --include-ignored --test-threads=1` 复跑，6 项通过。

三条削弱几何的变体分别将 catch-all 改为具名类型、切断抑制处理入口或交换双守卫目标。公开 Engine 均保留拒绝。现代腿的资源正文快照回归通过。

## 异常捕获范围反例

同形真 javac 8 单资源方法中，分别把中继行从 `Throwable` 收窄为 `Exception`，或把异常关闭保护行从 `Throwable` 收窄为 `Error`。两种变体都通过 Corretto 8 `java -Xverify:all`，并在体内抛出 `AssertionError`、关闭抛出 `RuntimeException` 时，以关闭失败替换原主异常且无抑制异常。原样本仍以 `AssertionError` 为主且附带关闭失败。修前公共恢复错误地把两种变体呈现为标准 TWR，其重编行为和原样本一致。把正常路径仅在 primary 槽非空时才进入的保护行单独收窄，实测未触发此差异。

修后公开 CLI 对两条变体分别给出 `jre_guard_handler` 与 `jre_guard_close_guard`，正文仅保留解释。原 `Throwable` 输入与仅将异常关闭行换为 `catch_type=0` 的合法输入都输出标准资源语句。两份完整源码由 Corretto 8 原样重编，经 `-Xverify:all` 得到与各自原 class 一致的 `AssertionError:body-error`、一条 `RuntimeException:close` 抑制异常与一次关闭；收窄变体的原 class 均以 `RuntimeException:close` 为主且无抑制异常。

## 语料隔离差分

使用 `class-source --policy single-class --format json`，以每个文件的 `this_class` 实际内部名请求并校验返回的物理类。扫描 `tests/fixtures` 与 `openspec/evidence` 的全部 1,913 个 `.class`，其中 193 个文件名与实际简单类名不同。1,912 个类在各快照均成功绑定。`module-info.class` 在各侧返回相同的绑定错误，未计入已渲染数量。比较进程与恢复状态、完整类和方法正文、内容等级和拒绝代码。用量、诊断详情、来源表及证据记录不属于该比较面。

修前和修后两个 CLI 的 1,912 个绑定类在比较面全部相同。用同一份源只令旧关闭读法直接返回 `NotThisShape` 得到隔离对照。候选版与隔离版之间有 1,911 个绑定类完全相同，唯一差异是真 javac 8 的冻结 `TR`。`one()` 从解释恢复为完整资源语句，`two()` 的正文在两侧均为同一份解释，拒绝码由异常边更具体为未解释的处理行。javac 23 编译的冻结 `TR` 在两组比较均相同。历史 `TwrAudit` 的原始输入在当前可用语料中缺失；3.2 使用冻结的现代 `TR`、现有 TWR/finally 测试与当前语料，无法复验该历史类。

候选 CLI SHA-256 `fb027ba751dc63604b7725d5b7dea3c96a01b0188107d683c3bed8741d15b775`，捕获范围修复前 `f66e38dbd9c14f601ed47677b5d2256c3a77156e705681b1d4154a44acdeeeec`，关闭旧读法的对照 `2dd3fafaaf649a75d107b62fe63c852d3af96349cbaa106edb5941534537afc1`。

## 门禁范围

11 个公共集成套件共 76 项通过，含实际双 JDK 重编、现代双资源的五种行为路径和证据版本绑定。加入合法 catch-all 的公开正例后再跑 `p3_twr_lead_sequence`，7 项全过。`jarde-java` 的 Guard 单元测试 69 项通过。改动涉及的 Rust 文件通过定向格式检查。全工作区格式检查在 `jarde-java/src/lib.rs` 和 `method_build/lower.rs` 仍有既有差异。`jarde-java` 使用 CI 参数执行 Clippy，在 `report.rs` 和 `method_build/lower.rs` 遇到既有 `unnecessary_lazy_evaluations`、`useless_conversion` 和 `single_match`，仅在本地命令额外放行这三类后通过。未运行完整 workspace 测试。
