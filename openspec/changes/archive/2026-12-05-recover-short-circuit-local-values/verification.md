# 验证记录（2026-09-25）

冻结正例 `MixedBooleanLocal.class` 的 SHA-256 是 `8901ea8d51475567257d20b089c193fa4bd098fe70dc930755004cb72fca231b`。`one(Z)Z` 的栈 Phi 由原有闭合短路图证明，唯一直接读者是 BCI 21 `istore_1`；该 Store 的 SSA local 在 BCI 22 和 26 各被读取一次，分别流向 `putstatic result:Z` 和方法描述符 `Z` 的 `ireturn`。类型决策前仅为这一可命名、单写、同一区域且完整 Boolean use 链的 local 加入布尔证据。发射仍使用现有 `Declare` 和 `Local` AST，BCI 21 为声明来源，测试和 1/0 producer 为派生来源。完整 Java 8 类重编、`java -Xverify:all` 原类与恢复类的八组 `return/result/bCalls/cCalls` 对照全部相同。

定向执行结果：

- `CARGO_TARGET_DIR=/tmp/jarde-local-target cargo test --test p3_mixed_short_circuit_local`：5/5；包含 8 路径重编执行、source map、预算和取消。
- `CARGO_TARGET_DIR=/tmp/jarde-local-target cargo test -p jarde-java --lib`：169/169，含真实 Phi/Store 单测。
- 字段、返回、调用实参、网关、Region owner 和异常边的六个 root 定向套件：16/16 非忽略测试；字段 Java 8 完整类 16 路径的忽略测试单独执行通过。
- `cargo test -p jarde-java --test p3_conditional_values --test p3_short_circuit_chain_controls`：3/3。
- `cargo fmt --all --check`、`git diff --check` 和 `openspec validate recover-short-circuit-local-values --strict`：通过。
- `cargo clippy -p jarde-java --lib --no-default-features`：退出码 0；现有其它代码位置仍报 16 条建议/复杂度警告，本变更没有新增 `dead_code` 警告。
- `cargo clippy --workspace --all-targets --no-default-features`：被无关并发接口改动阻断。`recover_for_class_source` 现需第三个 `bool` 参数，而 `crates/jarde-java/tests/class_initializer_candidates.rs` 七处和 `p3_patterns.rs:389` 一处仍仅传两个参数，均为 E0061；本 change 未修改这些调用。

永久 Engine 测试固定了 `numeric`、`rewritten`、`duplicated`、`crossing` 与参数槽重写五种拒绝。原类均通过 JVM 验证。拒绝引用按指令起点逐条核对，各指令只引用一次并保留可见来源。前三种和参数槽重写得到未证明 SSA 值的通用拒绝，`crossing` 得到异常边诊断，且保留候选外 catch 局部绑定和汇合读取的文本映射。冻结正例没有调试变量表，由声明计划生成 `local1`；参数槽重写仍保留原类的八路径行为，并阻止将参数当作一次新局部声明。结果验证公共拒绝契约，各项局部门的内部触发依据由代码审查确认。

私有 Cargo target 在验证结束后以 `cargo clean --target-dir /tmp/jarde-local-target` 清理。

此前根代理重建 CLI 并核对完整类、编译和八条轨迹，见[当时的三方记录](../../../evidence/java-syntax-2026-09-25/mixed-short-circuit-local/analysis.md)。当前检出可从公开测试复现。方法实测 `structured/java/contains_statements`，一次 Boolean 声明、两次局部名读取、14/14 BCI 来源；Java 8 编译和 `-Xverify:all` 成功，八行与原 class 完全一致。根代理另重跑库内 169/169，以及局部/网关/字段/返回/实参/所有权/两类异常边八个定向套件；除字段套件一个既有 ignored，非忽略测试全通过。格式、diff-check、OpenSpec strict 亦通过。

独立跨词法路径探针在短路 Store 后按参数条件写 Boolean 字段，并在外层返回同一局部值。该方法只有一个局部写入，两个后续读取都流向 Boolean 描述符，其中一个读取在嵌套 `if` 内。修复前，Region 已拥有该续体，但拒绝报告遗漏续体的两次 load、字段写和返回。修复后，公开 Engine 拒绝完整候选并引用实际的 16 个指令起点，各出现一次并都有文本映射。同源改名和前置指令位移变体覆盖其实际 18 个指令起点。两个原 class 各 16 条路径通过 `-Xverify:all` 并匹配返回、字段和两次 RHS 计数的预期轨迹。已拒绝的方法没有生成部分 Boolean 声明或 `if`，Essential 和 All 正文相同。该回归验证带续体的公共拒绝，公开 reason 仍是通用 SSA 未证明。

续体按已拥有的块逐条计入现有分析预算，排除核心路径已枚举的消费者块。接受路径的表达式来源仍由原先的值证明提供。最终根代理重跑 `p3_mixed_short_circuit_local` 和 `p3_short_circuit_transfer_gateway` 含 JVM 用例共 13/13。旧核心块扫描的预算工作仍是独立边界。
