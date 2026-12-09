# 2026-09-25 独立验收记录

本 change 的正例已闭合：当前 CLI 从冻结 `Base.class` 重新生成 `Base.java`，`javac --release 8` 单类重编后仅替换原 jar 中的 Base，`java -Xverify:all` 与原 class 均输出 `observed=captured-value`、`visibleDuringSuper=true`。左假短路控制的原/Jarde 输出同为 `false-result=false,calls=0`、`true-result=true,calls=1`。普通 `?:`、断言开关与非规范 `Z` 2/3 的完整类重编/运行见 [控制复核](verification-controls.md)。这些事实证明限定两测试字段值的发射，不证明任意多前驱 Phi。

异常边负例从 [冻结 Java 8 class](../../../evidence/java-syntax-2026-09-25/short-circuit-exception-edge/analysis.md) 的两测试/两生产者/单一 `putstatic` 出发。架构师独立的全证据 CLI 报告将该局部一次标成非结构化 `jre_region_exception_edge`，引用 BCI 0/1/4/7/10/11/14/15/18，catch 与后续返回仍有来源。原 class 与 JADX 左真路径 `calls=1`，Jarde 引用文本 `calls=0`；方法质量为 fallback，未声称行为相同。共享 true、非 1/0、双写入、字段身份与独立效果的拒绝矩阵位于 `crates/jarde-java/src/method_build/tests/mod.rs`。

## 两测试候选的额外普通入口

以 `javac --release 8 -g:none` 编译 `result = extra ? true : first && second; tail++;`。`java -Xverify:all` 下八条路径的 `tail` 均为 1，`result` 在 `extra=true` 或 `first=second=true` 时为真。`javap -c -p` 显示两次内部测试在 BCI 9/13，对应两个生产者在 BCI 16/20。外分支另一臂在 BCI 4 推入第三个值，BCI 5 跳到同一消费块 BCI 21，形成真实的第三个正常前驱。`putstatic result:Z` 位于 BCI 21，同一块的后缀为 BCI 24/27/28/29/32。

修复前的 CLI（恢复合同 94）仅引用 BCI 21。All source map 丢失 BCI 4/5/13/16/17/20。报告保留 `quality=fallback` 和 BCI 21 的 `presented=false`，正文仍呈现了空分支。

合同 95 的 CLI 把该局部归为一次 `jre_region_short_circuit_value_unproved`，引用与 All source map 均覆盖 BCI 0/1/4/5/8/9/12/13/16/17/20/21/24/27/28/29/32。参与字段写入的 `presented` 为 false。同样的三输入汇合若在首条指令 `istore` 被局部变量消费，随后独立执行的静态字段写入仍在 Java 正文中呈现。此反例约束 Region 必须按实际消费点识别静态字段。

永久 Engine 回归 `p3_short_circuit_extra_entry` 从解码指令确认三个值生产者和同一个实际 `putstatic`。AND 的 17 个、改名并移位的 OR 的 19 个指令起点各出现在一条完整引用及 All source map，目标字段均未呈现。JDK 17、23 和 27 均编译为 Java 8 并以 `-Xverify:all` 验证两份原类各八条路径。

用合同 95 的 CLI 重新生成并单独重编 `Base.java` 与 `ShortCircuitFalse.java`。前者替换 Base 后仍输出 `observed=captured-value`、`visibleDuringSuper=true`，构造器为 `structured` 且无 fallback。后者输出 `false-result=false,calls=0`、`true-result=true,calls=1`，均与各自冻结原件逐行一致。

## 产物恢复合同

Grok 4.7 Fast 将恢复合同升至 95。合同 94 的同文本候选在 `expected_artifact` 中返回 `Configuration` mismatch，无法附着当前源证据。架构师独立运行开启 `test-support` 的 `d3_artifact_binding` 和 `s60_composite_query_pipeline`，分别通过 16 项和 6 项。后者包括更换恢复合同后的游标拒绝与分页。

## 既有验证

当前树上已实际执行并通过：

```text
CARGO_TARGET_DIR=/tmp/jarde-sept25-root-proof-target cargo test -p jarde-java --lib                 # 161/161
CARGO_TARGET_DIR=/tmp/jarde-sept25-root-proof-target cargo test -p jarde --test p3_short_circuit_exception_edge  # 1/1
CARGO_TARGET_DIR=/tmp/jarde-sept25-root-proof-target cargo test -p jarde-java --test p3_conditional_values       # 2/2
CARGO_TARGET_DIR=/tmp/jarde-sept25-root-proof-target cargo test -p jarde --test class_source --test p3_boolean_field_stores --test p3_exception_scope --test p3_guard --test p3_nested_try  # 47+3+1+13+2；JDK 项默认忽略
CARGO_TARGET_DIR=/tmp/jarde-sept25-root-proof-target cargo test -p jarde --test p3_boolean_field_stores recovered_z_field_stores_match_the_patched_jvm -- --ignored --exact --nocapture # 1/1，40 行 JVM 对照
CARGO_TARGET_DIR=/tmp/jarde-sept25-root-proof-target cargo test -p jarde-cli --test class_source_cli            # 16/16
cargo fmt --all -- --check
git diff --check
openspec validate recover-conditional-field-writes --strict --no-interactive
```

2026-09-25 验证中严格 Clippy 报 16 个已有 lint。`p3_typed_catch` 为 4/5，`finallyIncrements` 因 `local 1 crosses a quoted fallback region` 失败，属独立的[异常局部作用域任务 2.5](../2026-12-06-preserve-local-scope-across-exception-regions/tasks.md)。

## 2026-12-05 当前门禁

`cargo test --locked -p jarde-java --lib -- --test-threads=1` 通过 871 项、忽略 2 项。更新后的公开 `class_source` 与所有权、来源、转接、异常等相邻套件在启用 JDK 测试后合计 129 项通过。此前的 13 个短路消费者、来源和异常套件通过 51 项，包含实际 JVM 执行。

Rust 1.99.1 下按仓库 CI 的六条 lint 例外运行 Java 库 Clippy，唯一失败是本变更范围外的 `report.rs:2565`（`unnecessary_lazy_evaluations`）。额外放行该 lint 后剩余严格检查通过。涉及的生产 Rust 文件独立 `rustfmt --check` 通过。
