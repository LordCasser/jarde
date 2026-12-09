# 已证 instanceof 类型绑定验收

- `javac 23.0.1 --release 21` 有无调试信息的真实 65.0 输入均含正向测试、同一入口对象的 reload、`checkcast`、`astore` 及后续 `aload`。`-g:none` 的模式名称沿用既有合法局部名称分配。确认两次加载的栈值可不同，其实际入口 SSA 局部值相同。
- 公共 `Engine::class_source` 用 Java 17 和 Java 8 源码目标恢复正例的完整类。生成源码按对应 `javac --release` 重编，并使用相同 Driver 经 `java -Xverify:all` 与原 class 对照。两套真实输入和联动变体均输出一致，覆盖 null、不命中、简单成功臂和绑定在多个成功路径中消费。Java 17 的已证模式在同一物理方法 SourceMap 中保留测试、加载、强转、存储及返回来源，Java 8 仍保留已有类型测试和强转。
- 不同原值、不同强转类型、未存储、实际否定延伸、短路均不误发类型绑定。短路负例保留可定位的字节码回退。Driver 执行覆盖已有负控的原始字节码。回退源码的完整重编未纳入验收。
- `sameType(String)` 的指令偏移和操作码与 `length(Object)` 正例相同，包括实际 `checkcast` 和局部存储。`-g` 和 `-g:none` 的公开回归确认 Java 17 与 Java 8 均仍呈现普通类型测试和强转。独立的同形完整类在 Java 17 重编，以 `-Xverify:all` 执行时与原 class 一致，null 返回 `-1`，`"jarde"` 返回 `5`。
- 独立类的同名局部和提前返回对照也完成恢复、Java 17 重编与 JVM 验证，null、不匹配及匹配的输出分别为 `-1`、`-1`、`4`。一个受支持的 `Object` 参数输入分别恢复到 Java 8、17 和 21，三个目标的输出均成功重编。17 和 21 呈现模式，8 呈现普通测试。

## 实际命令

`cargo test --offline --locked -p jarde-java --lib instanceof -- --test-threads=1` 独立通过 3 项。覆盖普通与有绑定的发射、同一次回放来源及输出预算停止。

`cargo test --offline --locked -p jarde --test java17_instanceof_binding_source --test p3_instanceof --test java17_integer_switch_source -- --include-ignored --test-threads=1` 复跑通过 14 项，含普通 instanceof 的完整类 JVM 对照。