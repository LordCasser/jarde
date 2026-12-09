# Java 21 单类型臂 switch 验收

使用 OpenJDK 23.0.1 的 `javac --release 21` 生成原始 65.0 class。公开 Engine 发射的完整类源码在独立输出目录重编，并与原 class 分别在 `java -Xverify:all` 下运行同一个驱动程序。基础样本、同时改变包名、类名、方法名、绑定、类型标签、常量宽度和真实 BCI 的变体，以及带泛型方法签名的擦除输入均通过。已验证类型命中、默认分支及 null 抛出 `NullPointerException`。泛型样本继续采用现有签名投影的擦除回退，方法内保留使选择器静态类型为 `Object` 的转换。

- `cargo test --offline --locked -p jarde-java --lib typeswitch -- --test-threads=1` 通过 7 项，覆盖真实引导与完整方法证明、错误引导、非零 restart、错误 cast 或选择器、合并默认目标、`case null`、guard、预算和取消。
- `cargo test --offline --locked -p jarde-java --lib single_type_switch -- --test-threads=1` 通过 2 项，覆盖结构化发射、来源和输出停止的原子性。
- `cargo test --offline --locked -p jarde --features test-support --test java21_single_type_switch_source -- --test-threads=1` 通过 5 项，覆盖整类重编和 JVM 行为、正例全部物理 BCI、同一运行时下的 Java 17 目标回退，以及 `case null`、guard 和独立 `.class` 的同族成员标签拒绝。
- 重建 `jarde-cli` 后，单独恢复 `probe12.Singles.select` 的 `essential` 和 `all` 正文逐字节一致。`all` 覆盖 18 个原始指令起点、indy 与 cast 的常量池来源和一个已证 switch 记录。`output_bytes` 为 30 或 180 的 CLI 请求均停止，未发布半个 switch。
- `s1_source_target`、`java17_integer_switch_source`、`java17_instanceof_binding_source`、`p3_string_switch_projection`、CLI `source_target` 及启用 `test-support` 的 `d3_artifact_binding` 共通过 38 项。恢复语义版本为 85。
- jarde-java 库的严格 Clippy 在工作区已有的 lambda helper 和整数 switch 改动中分别报告 `unnecessary_lazy_evaluations` 和 `useless_conversion`。仅在命令行临时排除这两项时检查通过。仓库门禁配置未修改。没有运行全量 Cargo 测试。

同族成员标签若依赖类族源码装配则保持回退。完整类族模式、guard 重启、`case null` 与泛型签名扩展各自需要独立的证明与验收。
