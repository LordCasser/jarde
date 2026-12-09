# 结构总案验收

## 循环结构与执行对照（2026-12-05）

以下测试在当前工作树运行。命令使用 `--include-ignored`，实际纳入要求 JDK 的整类重编、变形和执行对照。

```sh
cargo test --locked -p jarde \
  --test p3_execution_comparison \
  --test p3_loop_transfer_forms --test p3_loop_transfers \
  --test p3_switch_loop_exits --test p3_shared_latch_nested_loops \
  --test p3_for_latch --test p3_for_add_store \
  --test p3_loop_boolean_exit --test p3_loop_boolean_do \
  -- --include-ignored
```

| 条目 | 本次通过 | 证据范围 |
| --- | ---: | --- |
| 3.1 循环转移与子区域续接 | 27 | `p3_loop_transfer_forms`（9）、`p3_loop_transfers`（5）、`p3_switch_loop_exits`（5）、`p3_shared_latch_nested_loops`（8）。冻结 `inside`、`caught`、`out`、`stop`、`skip`、`nestedBreak` 与改名、改值、位移变体经 Java 8 重编并与原 class 执行对照。无唯一局部汇合及两个越界退出形状保持引用。 |
| 3.2 `for` 的更新与作用域 | 31 | `p3_for_latch`（17）、`p3_for_add_store`（14）。覆盖 `iinc` 与加后存储闩锁、外层 `continue`、两次更新、退出后读取及附加效果。可呈现的整类子集重编执行，边界用例分别验证保留的体和拒绝的头部。 |
| 3.3/3.3a/3.3b 循环短路与退出 | 11 | `p3_loop_boolean_exit`（3）、`p3_loop_boolean_do`（8）。覆盖终止输入、路径效果、`&&`/`||`、多回边和额外入边拒绝。 |
| 7.2 受控重编对照 | 5 | `p3_execution_comparison` 五项全部执行，覆盖可重编的 P3 正文、完整类/类型快照、证据参数独立性和 bulk 入口。 |

3.1 的 `caught` 仍有一条没有文本范围的 `goto`。现有测试仅豁免离开已保护范围的那条边，使用 `handler.end_bci` 定位。上述执行结果证实正常续接和捕获路径，来源覆盖结论限于当时实际断言的指令。该豁免随后移除，现已验证 `caught` 行尾直接归到 `try` 的派生来源。[具名 try 正常续接来源验收](../2026-12-06-preserve-named-try-normal-exit-origin/verification.md) [实现前自写场景对照](evidence/baseline-three-way.md)

## 自写场景三方复核

同一份 class 交给 Jarde `class-source --policy single-class` 和 JADX 1.5.6（`--no-res --no-imports`）。默认使用 `javac 23.0.1 --release 8 -g:none`；P05 另使用原生 JDK 8。可独立呈现的类以 Java 8 目标重编，执行使用 `-Xverify:all`。必要时由外部 runner 按各产物的实际包名加载类，避免编辑三方的语句。摘录省略不影响判据的语句与注释。原 class 是执行基线。

| 场景 | 原源码 | JADX 同一 class | Jarde 同一 class | 判据与结果 |
| --- | --- | --- | --- | --- |
| P01 独立调用与局部缺口 | `first(); while ((a > 0 && b > 0) \|\| count < 2) { … } return count;` | `first(); while (true) { … }` | `first();`，循环引用从 BCI 3 开始，另有 BCI 35、38 的延续引用 | 对 BCI 0 的真实调用保留一次，形状拒绝可定位。Jarde 本腿按带缺口产物验收。原先的 `Before.guarded` 目前可完整呈现，不再用作局部拒绝正例。 |
| P02 单臂与延续 | `if (n > 0) x = n; return x;` | `if (i > 0) { i2 = i; } return i2;` | `if (arg0 > 0) { local1 = arg0; } return local1;` | `oneArmed`、`elseOnly`、`bothArms` 各三组输入，三方均通过，涵盖空臂的真分支及只呈现一次的续接。 |
| P03 命名 `catch` | `catch (IllegalArgumentException e) { return -1; }` | `catch (java.lang.IllegalArgumentException e) { return -1; }` | `catch (java.lang.IllegalArgumentException local1) { return -1; }` | `namedCatch`、`initialisedBeforeTry`、`twoCatches`、`multiCatch` 各四组输入，三方均通过。核对 `try` 前赋值、两个处理器的顺序和共享入口。拆分资源与嵌套范围另由 `p3_twr_catch`、`p3_nested_try`、`p3_twr_enclosing_catch` 覆盖。 |
| P04 后测短路及循环转移 | `do { … } while (a > 0 && b > 0);`，另一方法用 `\|\|` | `andDo` 为带 `break` 的 `do`；`orDo` 为带退出的 `while (true)` | 有序后测 `&&` 和 `\|\|` 各一；混合头测另保留缺口 | 后测两方法各三组输入，三方均通过，覆盖首条件短路和体最少执行一次。计数 `for`、跨层转移及语义反例另见本页循环套件和加法闩锁对照。 |
| P05 同类 accessor | `access$100(Same x) { return x.f; }`，另有无返回值字段写、额外效果和值返回写 | `return this.f;`，并按自身规则省略若干 helper | `return this.f;`，直接写 `this.g = …`，仍保留已折叠的物理方法。额外效果和值返回写的该测试形状保留原调用 | 用 javac 生成真实 Code，只给同类对照补 synthetic 声明标志。三方五个运行结果依次为 `5 1 9 40 13`。真实 JDK 8 `Outer$Inner` 的跨类调用在 jar 和单 class 模式均保持 `Outer.access$…`，并有 `jre_accessor_not_a_member`。该跨类整源码因名称装配无法重编，Jarde 的部分重编仅覆盖独立可执行部分。 |
| P06 lambda 块体 | 捕获后对多个实参调用，伴生正文包含多个语句和异常路径 | 将已识别的语句复制进箭头体 | 在已证明时呈现 `… -> { … }`，并发布相容的伴生声明和普通调用 | 正样与联动变体三方执行逐字节一致。另核对普通调用、同名重载、不同 owner 和冲突保留。见 [5.2 独立验收](verification-5.2.md)。 |
| P07 包、`throws`、varargs | `package p07; … inspect(String tag, int... values) throws IOException`；`plain(int[] values)` | `package p07; … inspect(String str, int... iArr) throws IOException`；`plain(int[] iArr)` | `package p07; … inspect(java.lang.String arg0, int... arg1) throws java.io.IOException`；`plain(int[] arg0)` | 独立 `DeclOnly` 完整重编。三方反射、调用和异常的六行输出一致，包括 `inspect.varargs=true`、`plain.varargs=false`、`reflect=reflect:2:7:9` 和 `thrown=java.io.IOException:null-tag`。组合 `Probe.main` 的恢复文本在 `try` 中重复声明 `saved0` 到 `saved5`，javac 拒绝；此处六项数值只来自 `DeclOnly`。`Probe.main` 的前缀绑定缺口随后由独立变更修复并复验。[整类重放](../2026-12-06-preserve-try-prefix-value-bindings/verification.md) |
| P08 UTF-16 | `"正在😀"`、`"a\u0000b\n\"\\"`、`"x\ud800y"` | 保留普通标量、转义及孤立代理项 | 修复后使用 `"x\ud800y"`，并保留前两项的原值 | 同一 class 的三方重编执行输出逐字节一致。第三项由修复前 Jarde 的 `0078 FFFD 0079` 改为 `0078 D800 0079`，前两项仍为 `6B63 5728 D83D DE00` 和 `0061 0000 0062 000A 0022 005C`。 |

P08 的公共 Engine 回归（`p3_mutf8`，2 项）验证前置独立语句后的 `ldc` 与 `ldc_w`，两处物理 BCI 不同。重编并执行原类及恢复源码，逐码元核对 NUL、真实 U+FFFD、补充标量和两类孤立代理项，转义字面量映射到相应指令。修补常量池中的一个 MUTF-8 延续字节后，公共 CLI 返回 `invalid_input/classfile_decode`，未交付方法源码。

P01 的公共 Engine 套件（`p3_prefix_survival`，4 项）以真实指令核对 `first`/`seed` 的调用 BCI 从 0 移至 3，指令只出现在正文或引用之一。原 class 已执行会进入短路右侧的路径，原样本的三个结果是 `4, 2, 2`，改名、改值和位移变体是 `5, 4, 4`。恢复产物含局部缺口，因此未做重编执行。

P01 的全方法拒绝对照使用版本 45.3 的历史 ECJ 类 `HistoricalControlFlow`。公共 CLI 恢复 `finallyPath(I)I` 交付 `ExplanationOnly`，回退诊断包含 `jre_region_exception_edge`、`jre_region_uncovered_blocks`。唯一正文项是 `@bytecode 0 8 11 15 17` 的引用；没有可执行语句。

P10–P11 的代表性定向证据来自 `p3_array_access`、`p3_latch_test_array_reads`、`p3_switch_value`、`p3_switch_fallthrough`、`p3_char_switch`、`p3_new_value` 与局部、字段、元素后置更新的独立 JVM 对照。[穿透执行反例](../../../evidence/java-syntax-2026-09-22/switch-fallthrough-order/analysis.md) [数组后置最小三方对照](../../../evidence/java-syntax-2026-09-26/array-postfix-simple/analysis.md)

与基线相比，`oneArmed` 由全方法引用变为带后续 `return` 的单臂分支。P06 的嵌套伴生方法由无法重编的未声明别名变为指向物理 `lambda$b` 的调用。P08 的 U+FFFD 损失由 JVM 输出中的原 UTF-16 码元保留取代。以上三处均有公共入口断言和原 class 对照。P01 的部分结果、P05 的跨类访问器以及 P07 组合入口的临时局部冲突按表中的独立边界记录。

## 工作区门禁

工作区全功能测试的早期回合使用默认并行 lib harness。八条全局计数器断言使用同一二进制串行重放均通过。循环变形套件中一次临时输出缺失也在同一二进制串行重放时消失（4/4）。实例字段重叠测试在最终版本独立通过。CI 脚本固定 `RUST_TEST_THREADS=1` 并以两个 seed 运行有界批次。

在同一旧编译结果上，`s1_shared_prepared_callee_decode`（4/4）和 `task_operations`（34/34）串行通过；这两套先前的失败均为运行计数断言。随后定向重建，E7 接口约束通过。五项方法来源映射预算测试改用同一 `SourceMap` 请求测量与施加预算，命中映射只差末条的 `Partial`，保留已交付文本；包含三个 JVM 重编对照的四套测试共 39 项通过。静态初始化组的输出预算及取消分支仍核验提交前停止。整次 IR 账单减一时已提交五个初始化字段，只截断映射末条，因此验证整组、字段声明及源码和全量报告一致，映射有一条预算缺口。该套件定向 6 项通过。

Unicode 类映射现在逐一核对族派生来源的完整身份及整类构造器来源，并验证 UTF-8 边界，定向 5 项通过。P5 计时隔离的源码检查曾命中结构化查询文档的 `Stages` 一词；限定到实际账本类型声明后，常规 13 项通过。捕获互斥赋值在单 class 开放域保留别名伴生声明及 `Number` 参数，原 class 和 CLI 恢复产物重编后的两条分支均返回 `number`，`s2a_reference_constraints` 5 项通过。

隔离重建 HEAD `087b2c63` 已复现陈旧的布尔 IR 停止标定及两条 bulk 账单断言。定向复验分别通过 `p3_hoisted_boolean` 9 项和 `p5_bulk_corpus` 5 项。布尔停止命中局部传播队列首项 BCI 1，保留未提交的正文和映射断言；bulk 保留原 fixture、两路文本一致和精确收费断言。静态泛型初始化的两套编译器夹具按实际折叠状态选择恢复源文件，原生 javac 8 和现代 javac 生成的输入各四组 JVM 输出与原件一致，未编辑恢复源码。`p3_immediate_functional_receivers` 的七个闭域正例以相同 class 字节构造单一普通 JAR，开放域各例继续走单 class 输入，整套 17 项通过。CI 另列的 Java 8 重编对照全部通过，涵盖 P3 执行比较 5 项、BigDecimal 2 项、嵌套数组与数组返回各 1 项，及双编译器构造实参 1 项。按 CI 的六项已登记例外执行全功能、全目标 Clippy，退出 0。修正测试侧 lint 后，五个受影响目标重跑 27 项通过。工作区 rustfmt 仍报告 22 处差异，逐项与任务启动时的未提交工作树一致。独立读取提交 `087b2c63` 的原始快照执行 rustfmt，退出 0。该差异涉及既有未提交内容，独立保留。Oracle JDK 25.0.5.1+4 的指令边界对照通过，检查三方法的 12、10、4 条指令。两工作区 cargo-deny 均通过，保留既有重复依赖和未命中许可告警。两种子门禁在独立索引、复制 10,030 个文件的冻结工作树执行，原本已移走的 122 个索引路径未复写。脚本执行 488 个 selector 的 976 批，974 批通过，两次失败均为 `s58_class_projection_fuzz_probe` 在 `override-assert-v0-p1` 误把可选类级来源的 `Partial` 当作整体执行失败。峰值目标目录 617,051,588 字节。父级在工作树独立复现。映射未覆盖已交付正文应报告物理方法缺口，真实预算或取消才按其自身路径合并到执行状态。

最终冻结含 10,048 个索引文件，内容清单 SHA-256 为 `1a6119db03cd4aec4df2deebe5b830b4288e686ab53d8234973563d24993b7d2`。门禁脚本的 21 项自测通过。两种子共运行 489 个 selector 的 978 批，976 批通过。`s58_class_projection_fuzz_probe` 两个种子均通过，类整篇源码保留 `Complete`，可定位的方法来源单独报告缺口。最终冻结只在 `p5_corpus_fingerprint` 两个种子的三条陈旧 `RefusedReturn` 记录失败。修订精确三条记录后，两种子各通过 5 项，其他 3,777 条保持原值。包含更新指纹的 10,062 文件复验还通过 CI 同参数的全工作区 Clippy、以及显式启用的 5 项 Java 8 执行对照。两套结果合并覆盖每个门禁批次，冻结运行的原退出码为 1。冻结峰值目标目录 615,900,560 字节，临时构建已清理。
