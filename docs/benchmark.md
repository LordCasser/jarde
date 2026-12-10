# jarde Benchmark 报告（2026-12-10）

> 候选版本：`jarde 78cf992e`（`--release --locked`，`jarde-cli` SHA-256 `9a446cf04449428c…`）  
> 对照工具：`jadx 1.5.7`（`/opt/homebrew/bin/jadx --no-res`）· OpenJDK `23.0.1`  
> 测量环境：macOS arm64（Darwin 27.2.0，12 cores；load 3.32 → 4.82）· 同机顺序交错预热  
> 复现脚本：[`benchmarks/run_benchmark.py`](../benchmarks/run_benchmark.py) · [`benchmarks/oracle_suite.py`](../benchmarks/oracle_suite.py) · [`benchmarks/render_charts.py`](../benchmarks/render_charts.py) · 协议见 [`openspec/benchmark-protocol.md`](../openspec/benchmark-protocol.md)

![jarde vs jadx benchmark](./benchmark_all.png)

## 核心结论（严格区分四个维度）

1. **按需单点冷启动（核心 "Artifact as Database" / Agent 后端场景）**：在同交付单位（单类 `.java`）对照下，`jarde-cli class-source --style ergonomic` 冷启动仅 **12.4–34.1 ms / 17–30 MiB RSS**，相比 `jadx 1.5.7 --single-class`（654–1,008 ms / 234–401 MiB RSS）**快 30–57×、内存低 13–17×**；单方法恢复、202 操作码符号反汇编、下推分页列类与 Focus 热区闭包均在 **6–14 ms / 6–19 MiB** 完成；即便显式挂载 19.7 MiB JDK 23 `java.base.jmod`，单类冷启动也仅 **55.5 ms / 64 MiB**。
2. **整包峰值内存（RSS）**：在全部 6 个真实 JAR/WAR 上，`jarde source-tree` 峰值 RSS 仅 **63–1,126 MiB**，较 `jadx 1.5.7`（383–3,835 MiB）**低 2.6–6.7×**。
3. **语义正确性与零静默失真**：22 组 Java 8/11/17/21 受控预言机（独立目录 `javac` 重编译 + `java -Xverify:all` 运行比对 stdout/反射）中，`jarde source-tree` 达成 **19/22 `EQUIV`、0 值/控制流静默错误**（唯一 `WRONG_OUT` 为 `A5` 未折叠泛型嵌套类的反射 `getSimpleName()` 差异，返回值完全一致），2 项无法证明场景显式带 `@bytecode` 拒绝；`jadx 1.5.7` 为 **12/22 `EQUIV`、4 项静默错误**（数组副作用重排、继承类 `Thread.State` 误绑定、不可规约循环算错值、丢弃 Java 17 `sealed`/`permits`）与 6 项无法编译（全部 Java 17 record 与 Java 21 pattern switch）。
4. **整包吞吐边界（如实记录优化空间）**：中小库（如 `gson-2.13.2`）上 `jarde source-tree` 已快于 `jadx 1.5.7`（**0.66 s** vs 0.98 s）；但在数千类大包（`bcprov` 2,430 类、`guava` 1,968 类、`S2-009.war` 7,200 类）整包导出场景下，当前 `jarde source-tree` 慢于 `jadx`（20.75 s / 7.99 s / 43.71 s vs 3.46 s / 2.40 s / 5.10 s），且 `bcprov` 多 worker 扩展性受共享锁竞争与类级证明重复遍历制约（`j1 = 16.12 s` vs `j6 = 20.75 s`），列为后续专项性能债务。

---

## 1. 整包 `.java` 源码树对照（`source-tree` vs `jadx 1.5.7`）

同交付形态（落盘 `.java` 文件树），同并发度 `-j 6`，交错预热后 `n=3` 独立重复中位数；`S2-009.war` 使用通过 `enumerate_artifact_tree` 导出的 53 个显式 `LoadRoot`（`WEB-INF/classes/` + 52 个 `WEB-INF/lib/*.jar`，roots SHA-256 `8a44e50f18206335…`）。

| 语料 | 规模（物理类） | `jarde` `-j 6` 中位（min–max） | `jarde` 峰值 RSS | `jadx 1.5.7` `-j 6` 中位（min–max） | `jadx` 峰值 RSS | `jarde` 交付（写出 / 折叠 / 失败） | `jarde` 结构化方法（占带体方法） | `jadx` 交付与错误 |
| --- | ---: | ---: | ---: | ---: | ---: | --- | ---: | --- |
| `commons-codec-1.15.jar` | 346 KB / 106 类 | 1.32 s (1.28–1.34) | **149.8 MiB** | **0.96 s** (0.95–0.98) | 383.3 MiB | 103 / 3 / 0（59 文件零引用） | 802 / 943 (85.0%) | 72 文件，exit 0 |
| `gson-2.13.2.jar` | 283 KB / 204 类 | **0.66 s** (0.66–0.67) | **63.0 MiB** | 0.98 s (0.97–0.98) | 387.9 MiB | 192 / 12 / 0（126 文件零引用） | 957 / 1,139 (84.0%) | 84 文件，exit 0 |
| `commons-lang3-3.14.0.jar` | 643 KB / 404 类 | 2.50 s (2.46–2.51) | **142.8 MiB** | **1.60 s** (1.58–1.60) | 756.5 MiB | 378 / 26 / 0（277 文件零引用） | 3,686 / 4,272 (86.3%) | 246 文件，exit 0 |
| `bcprov-jdk15on-152.jar` | 2.8 MB / 2,430 类 | 20.75 s (20.64–20.90) | **375.0 MiB** | **3.46 s** (2.33–3.46) | 1,572.0 MiB | 2,201 / 229 / 0（1,348 文件零引用） | 11,836 / 13,952 (84.8%) | 1,655 文件，exit 3（2 ERR / 2 未反编译） |
| `guava-33.4.8-jre.jar` | 2.9 MB / 1,968 类 | 7.99 s (7.97–8.05) | **226.1 MiB** | **2.40 s** (2.38–2.41) | 1,513.4 MiB | 1,914 / 54 / 0（1,232 文件零引用） | 13,451 / 15,257 (88.2%) | 614 文件，exit 3（1 ERR / 4 未反编译） |
| `S2-009.war`（53 roots） | 12.3 MB / 7,200 类 | 43.71 s (43.27–45.01) | **1,126.2 MiB** | **5.10 s** (5.10–5.11) | 3,835.4 MiB | 6,757 / 439 / 4（3,881 文件零引用） | 41,882 / 51,017 (82.1%) | 5,582 文件，exit 3（8 ERR / 25 未反编译） |

> - **`jarde` 退出码说明**：`source-tree` 对任一存在保守 `@bytecode` 引用、未证投影或重复类遮蔽（如 `S2-009.war` 的同名双容器类）的整包均如实返回 `exit 4`（`partial`），绝不将部分覆盖伪装为 `exit 0`；6 个语料的物理类盘点均为 **100% 交代**（`stopped = 0, unprocessed = 0`）。
> - **结构化比例不是语义等价证明**：表中 `structured` 表示该方法体无区域级 fallback；重编译与运行等价见第 4 节受控预言机。

---

## 2. 按需单点冷启动（`n=10` 独立冷进程）

所有行均包含完整进程启动、打开归档、按需读取与最终输出；全部 `jarde` 行均 `exit 0`（10/10）。

| 场景 | 工具与命令 | 语料 / 目标 | 延迟中位数（min–max） | 峰值 RSS | 关键工作量观察 |
| --- | --- | --- | ---: | ---: | --- |
| 单类 `.java` | `jarde class-source --style ergonomic` | `gson` / `JsonParser` | **12.43 ms** (11.9–15.2) | **17.3 MiB** | 同单位比 `jadx` **快 52.6×** |
| 单类 `.java`（对照） | `jadx 1.5.7 --single-class` | `gson` / `JsonParser` | 653.90 ms (643.2–672.3) | 233.6 MiB | JVM 冷启动 + 全加载 |
| 单类 `.java` | `jarde class-source --style ergonomic` | `bcprov` / `ASN1Object` | **16.00 ms** (15.3–17.4) | **23.8 MiB** | 同单位比 `jadx` **快 57.4×** |
| 单类 `.java`（对照） | `jadx 1.5.7 --single-class` | `bcprov` / `ASN1Object` | 918.95 ms (903.0–1,068.9) | 401.2 MiB | RSS 高 16.8× |
| 单类 `.java` | `jarde class-source --style ergonomic` | `guava` / `Joiner` | **34.12 ms** (33.0–36.0) | **29.5 MiB** | 同单位比 `jadx` **快 29.6×** |
| 单类 `.java`（对照） | `jadx 1.5.7 --single-class` | `guava` / `Joiner` | 1,008.34 ms (986.5–1,016.2) | 400.0 MiB | RSS 高 13.6× |
| 单类 + Boot JMOD | `jarde class-source --boot-jmod java.base.jmod --release 23` | `gson` / `JsonParser` | **55.50 ms** (54.3–56.8) | **63.7 MiB** | 挂载 19.7 MiB / 7,645 条目 JDK 23 模块 |
| 单方法恢复 | `jarde recover --style ergonomic` | `gson` / `JsonParser.parseString` | **7.07 ms** (6.6–7.5) | **12.3 MiB** | `StringReader → Reader` 完整 `Structured` |
| 单方法恢复 | `jarde recover --style ergonomic` | `bcprov` / `ASN1Object.<init>` | **12.96 ms** (12.0–13.6) | **19.2 MiB** | 延续历史单方法锚点 |
| 符号反汇编 | `jarde disassemble` | `commons-codec` / `BinaryCodec.fromAscii` | **6.44 ms** (6.0–7.1) | **6.3 MiB** | 零 IR/反编译，完整 CP + LVT |
| 符号反汇编 | `jarde disassemble` | `bcprov` / `ASN1Object.getEncoded` | **10.55 ms** (10.2–11.2) | **13.3 MiB** | 2,430 类 JAR 定向反汇编 |
| 下推过滤分页 | `jarde list-classes --prefix … --limit 10` | `commons-lang3` (404 类) | **6.78 ms** (6.3–7.3) | **6.9 MiB** | 仅读 **`class_headers = 10`**（跳过 394 类） |
| 下推过滤分页 | `jarde list-classes --prefix … --limit 10` | `guava` (1,968 类) | **10.82 ms** (10.4–11.8) | **13.6 MiB** | 仅读 **`class_headers = 10`**（跳过 1,958 类） |
| 热区聚焦闭包 | `jarde focus --include-same-class --include-external` | `commons-codec` / `BinaryCodec` | **6.83 ms** (6.1–7.5) | **7.5 MiB** | 5 核心 / 2 边界 / 22 边 / 17 外部符号 |
| 热区聚焦闭包 | `jarde focus --include-same-class --include-external` | `guava` / `Joiner` | **14.36 ms** (13.9–15.0) | **17.6 MiB** | 6 核心 / 2 边界 / 79 边 / 91 外部符号 |

---

## 3. 流式批量导出扩展性（`jarde-cli export --jobs 1/2/4/8`）

延续历史 `bcprov-jdk15on-152.jar` 与 `S2-009.war` 锚点，写入完整带四平面、source map 与全量证据的 JSONL 流（`n=3` 交错重复中位数）：

| 语料 | 流体积 / 记录数 | `w=1` | `w=2` | `w=4` | `w=8` | 峰值 RSS（w1 / w8） |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `bcprov-jdk15on-152.jar` | 676.1 MiB / 19,865 条 | 13.77 s | **10.24 s** | 10.37 s | 12.23 s | 132.8 / 214.8 MiB |
| `S2-009.war`（53 roots） | 6,562.8 MiB / 71,582 条 | 59.86 s | 45.04 s | 41.45 s | **40.87 s** | 683.3 / 677.5 MiB |

> 与 2026-09 历史版本（`d16419c`：bcprov 390.8 MiB、S2-009 3,609.6 MiB）相比，当前 `export` 固定启用 `RecoveryEvidenceRequest::all()` 并携带更完整的类级/证明义务/来源映射字段，输出 JSONL 体积扩大 ~1.8×；同时 `bcprov` 在 `w=4/8` 出现锁竞争与单消费者 JSON 序列化瓶颈，已在 [handoff.md](../handoff.md) 登记为后续性能优化项。

---

## 4. 受控语义等价预言机（22 组 Java 8 / 11 / 17 / 21 用例）

每组用例使用 `javac 23.0.1 --release <8|11|17|21> -g:none` 编译并打成独立 JAR，分别交由 `jarde-cli source-tree --style ergonomic` 与 `jadx 1.5.7 --no-res` 反编译；随后**在不包含原 `.class` 的隔离目录**独立 `javac` 重编译并执行 `java -Xverify:all`，与原类 stdout/反射结果逐字节比对：

| 工具 | `EQUIV`（重编译 + `-Xverify:all` + 行为一致） | `WRONG_OUT`（静默语义失真） | `NO_COMPILE`（显式拒绝或编译失败） | 单案中位耗时 |
| --- | :---: | :---: | :---: | ---: |
| **`jarde` (`source-tree --style ergonomic`)** | **19 / 22 (86.4%)** | **1 / 22**\*（0 值/控制流错误） | 2 / 22（均带显式 `@bytecode`） | **6.1 ms** |
| `jadx 1.5.7` (`--no-res`) | 12 / 22 (54.5%) | **4 / 22**（全部零报错静默出错） | 6 / 22 | 940 ms |

### 关键差异明细

| 用例（目标版本） | `jarde` | `jadx 1.5.7` | 事实说明 |
| --- | :---: | :---: | --- |
| `A2_ExceptionsAndTwr` (8) | `NO_COMPILE`（显式 `@bytecode`） | **EQUIV** | 无调试信息 TWR + 抑制异常组合，`jarde` 保守引用未伪装通过 |
| `A4_LambdasAndRefs` (8) | **EQUIV** | `NO_COMPILE` | `jadx` 丢失 lambda 参数强转致 `javac` 失败；`jarde` 完整等价 |
| `A5_GenericsAndBridge` (8) | `WRONG_OUT`\* | **EQUIV** | \*`jarde` 返回值 `"HELLO"` 与父类正确，但未折叠泛型静态嵌套类致 `getSimpleName()` 为 `"GenericsAndBridge$Box"` 而非 `"Box"` |
| `C2_ArrayInitOrderTrap` (8) | **EQUIV** | **`WRONG_OUT`** | `jadx` 将乱序数组赋值折叠成数组字面量，副作用顺序从 `1,2,3,` 静默颠倒为 `2,3,1,` |
| `C6_InheritedMemberShadowTrap` (8) | **EQUIV** | **`WRONG_OUT`** | `extends Thread` 子类引用 `javax.swing.plaf.nimbus.State`；`jadx` 错误缩写为 `State` 导致解析为 `java.lang.Thread$State`；`jarde` 继承成员遮蔽守卫保持全限定名 |
| `D2_IrreducibleControlFlow` (8) | `NO_COMPILE`（显式 `@bytecode`） | **`WRONG_OUT`** | 不可规约异常循环：`jarde` 诚实引用；`jadx` 强行结构化导致输出 `-136,-148,3`（正确为 `-290,-290,3`） |
| `B2` / `B2b` Java 17 `record`（含包级 record 公开构造器） | **EQUIV** | `NO_COMPILE` | `jarde` 精确还原 `record` 与公开构造器可见性（`getConstructors().length == 1`）；`jadx` 无法编译 |
| `B3_SealedClass17` (17) | **EQUIV** | **`WRONG_OUT`** | `jarde` 完整恢复 `sealed`/`permits`（`isSealed=true, permits=2`）；`jadx` 静默丢弃 `sealed`（`false:-1`） |
| `B6` / `B7` / `B8` Java 21 Pattern Switch（类型/`null`/守卫/record 解构） | **EQUIV** | `NO_COMPILE` | `jarde` 全部 3 项重编译运行字节级等价；`jadx` 输出原始 `SwitchBootstraps.typeSwitch` 无法编译 |

其余 10 组（`A1`/`A3`/`A6`/`C1`/`C3`/`C4`/`C5`/`B1`/`B4`/`B5`）两工具均为 `EQUIV`。

---

## 5. 复现方式

```sh
cargo build --release -p jarde-cli --locked
python3 benchmarks/oracle_suite.py --jarde-bin target/release/jarde-cli --output /tmp/jarde-bench/oracle_results.json
python3 benchmarks/run_benchmark.py --jarde-bin target/release/jarde-cli --repeats 3 --ondemand-repeats 10 --jobs 6 --output /tmp/jarde-bench/perf_results.json
python3 benchmarks/render_charts.py --perf /tmp/jarde-bench/perf_results.json --oracle /tmp/jarde-bench/oracle_results.json --svg docs/benchmark_all.svg --png docs/benchmark_all.png
```
