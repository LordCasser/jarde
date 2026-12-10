# jarde Benchmark Harness

本目录提供零第三方 Python 依赖（仅用 Python 3 标准库）的可复现基准测试套件，覆盖**吞吐/内存**、**按需冷启动延迟**与**受控语义等价预言机**三个维度。

## 前置构建

```sh
cargo build --release -p jarde-cli --locked
```

## 1. 性能、内存与交付基准（`run_benchmark.py`）

自动校验真实语料 SHA-256、采集机器与工具元数据，并依次执行：

1. **`source_tree`**：整包 `.java` 源码树导出（`jarde-cli source-tree --style ergonomic` vs `jadx --no-res`，同交付形态、同并发数 + 串行对照），记录墙钟中位数/min–max、峰值 RSS（`/usr/bin/time -l` / `-v`）与交付明细；
2. **`bulk_export`**：流式 JSONL 全量导出扩展性（`jarde-cli export --jobs 1/2/4/8`）；
3. **`on_demand`**：冷进程单点请求（`class-source` vs `jadx --single-class`、带 `--boot-jmod java.base.jmod`、`recover`、`disassemble`、`list-classes --prefix --limit` 下推分页、`focus` 热区闭包）。

```sh
python3 benchmarks/run_benchmark.py \
  --jarde-bin target/release/jarde-cli \
  --repeats 5 \
  --ondemand-repeats 10 \
  --output /tmp/jarde-bench/perf_results.json
```

> 本地未安装 `jadx` 时可追加 `--skip-jadx`。本地缺少部分真实语料 JAR/WAR 时脚本会自动跳过缺失项并保留已存在项的完整 SHA-256 收据。

## 2. 受控语义等价预言机（`oracle_suite.py`）

完全自包含（不依赖任何外部 JAR），内置 Java 8 / 11 / 17 / 21 代表性语法与语义陷阱用例：编译打包 → 分别用 `jarde-cli source-tree --style ergonomic` 与 `jadx --no-res` 反编译 → **隔离目录独立 `javac` 重编译 + `java -Xverify:all` 运行** → 逐字节核对 stdout 与反射元数据，严格分为 `EQUIV` / `WRONG_OUT`（静默语义失真）/ `NO_COMPILE`。

```sh
python3 benchmarks/oracle_suite.py \
  --jarde-bin target/release/jarde-cli \
  --output /tmp/jarde-bench/oracle_results.json
```

## 3. 重新生成图表（`render_charts.py`）

```sh
python3 benchmarks/render_charts.py \
  --perf /tmp/jarde-bench/perf_results.json \
  --oracle /tmp/jarde-bench/oracle_results.json \
  --svg docs/benchmark_all.svg \
  --png docs/benchmark_all.png
```

## 4. 内置 CI 小语料计费回归

不依赖外部语料或 JDK 的固定形状计费回归与旧 A/B 臂锚点见 [`tests/p5_bulk_corpus.rs`](../tests/p5_bulk_corpus.rs)：

```sh
cargo test --offline --test p5_bulk_corpus --locked -- --nocapture
```
