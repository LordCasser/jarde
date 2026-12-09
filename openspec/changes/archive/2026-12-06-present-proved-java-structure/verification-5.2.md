# 5.2 Lambda 块体和伴生方法别名验收

## 公开入口

- `p3_lambda_block_body` 的原样与联动变体从公共 `Engine::class_source_with_evidence` 取得完整源码。两种证据选择输出一致并保留物理方法记录。原 class、JADX 1.5.6 重编和 Jarde 重编均以 `java -Xverify:all` 验证。两条输入各自的输出逐字节一致，覆盖创建期单次捕获、正常返回、两次调用、抛出顺序和异常之后的副作用短路。变体同时改变标识符、字面量和 indy 位置，属于同源变形。
- `p3_lambda_direct_alias` 的 Java 8 冻结类含一个普通 `invokestatic` 和一个 LambdaMetafactory 句柄，二者指向同一物理伴生方法。完整重编运行与原 class 逐字节一致。同名重载和另一 owner 的同名同描述符调用仍走原目标。冻结字节、物理指令与复跑方法见 [fixture](../../../../tests/fixtures/p3-lambda-direct-alias/README.md)。
- `IntConsumer` 对照用真 javac 8 编译同类私有有值方法引用，再仅调整目标名称与 synthetic 标记。公开 CLI 保留别名转发，完整源码重编后，创建、两次调用及副作用输出与原 class 逐字节一致。该形状不能逐字移动带返回值的语句到 void SAM 的箭头块。
- 另用正常 javac 生成 Code 和帧的三组 helper 验证冲突。A 的一个直接调用方是 B 的 helper，第二个直接调用方是 C 的工厂。仅调整两个目标的名称和 synthetic 标记。原 class 通过 JVM verifier。公开 CLI 对 A 保留原声明和调用，发出编译限制，生成文本没有 A 的未声明别名。独立 B、C 的别名正常提交。该样本用来验证已在暂存前拒绝的候选。
- 组合反例用 `javac --release 8 -g` 生成 `Probe` 和 `Factory`，仅给 `(I)I` 的 `lambda$b` 增加 synthetic 标志。`make` 既创建外层 lambda 又直接调用 B，外层伴生方法持有 B 的 indy。旧版拒绝 B 的直接调用重写后仍在外层伴生体留下 `Probe.lambda$b$jarde(p0)`，`javac` 报 `cannot find symbol lambda$b$jarde(int)`。修复后拒绝在暂存前发生，两处保持调用物理 `lambda$b`，外层别名独立发布。公共 CLI 的完整源码未经改写即可重编，原类与重编产物都通过 `-Xverify:all`，输出一致为 `2:4`、`0:0`。永久 Engine 回归同时改变名称、数值与两处调用 BCI，结果保持一致。
- 两个不同伴生候选争用同一个普通调用方时，两个声明和相关正文保持物理呈现，独立伴生别名及其 marker 仍已发布。两个完整类执行输出均为 `23`、`23`、`4`。23 项定向验收通过，包括两项新回归、三方块体对照、E7、事务停止与 lambda 停止。

## 定向回归

| 命令所选范围 | 实际结果 |
| --- | --- |
| `cargo test --offline --locked --test p3_lambda_direct_alias --test p3_lambda_block_body --test lambda_companion_bodies --test fixture_behavior_guards -- --test-threads=1` | 1、2、7、8 项通过，冻结 guard 中 6 项可选 JVM 对照未在此命令运行 |
| `cargo test --offline --locked --test p3_lambda_block_body -- --ignored --test-threads=1` | JADX 1.5.6 三方对照通过 |
| `cargo test --offline --locked --lib census -- --test-threads=1` | 10 项通过，含未扫描及共享使用点、额外 handle、取消与别名冲突 |
| `cargo test --offline --locked -p jarde-java --lib lambda_inline_plan_tests -- --test-threads=1` | 14 项通过，含捕获和 SAM 适配反例、返回值丢弃、覆盖缺口、同值 BCI 物理归属及预算停止 |

`p3_immediate_functional_receivers` 把七条闭域内联正例切换到真实单容器普通 JAR，17 项串行通过。公开 Engine 对同一份最小 JAR 的类映射由 `Complete`、9 条记录、无缺口改为 `Partial`、同样 9 条记录、2 条 `ProjectedMethodBodyUnmapped`。缺口分别绑定物理工厂方法和保留别名的伴生方法。原方法的 8 条和 5 条来源记录仍在各自报告中。永久回归另含一个独立 lambda 组，逐一核对四个已投影成员的物理签名、原样正文、映射摘要、保留 donor 与构造器来源，以及证据关闭时无缺口。类映射与公开 Engine 的定向套件共 16 项通过。
