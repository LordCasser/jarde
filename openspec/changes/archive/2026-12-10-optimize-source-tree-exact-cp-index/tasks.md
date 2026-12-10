## 1. 零假阴性常量池枚举器与精简双表 CSR 倒排索引（ExactCensusIndex）

- [x] 1.1 在 `crates/jarde-reader/src/cp_bloom.rs` 提取共享的常量池引用符号枚举器（修复 `DescriptorCursor::object_name` 对 `.`、`:`、`<`、`>`、`[` 的兼容并保持 `CpBloom` 256B 格式不变），在 `src/facade.rs` 构建只读双表 CSR `ExactCensusIndex`（`classes` + `member_shapes` 扁平 postings 与 `StringArena`，无单 `Utf8` 回退，空 owner `b""` 与未入表位置保守返回 `true`，严禁出现 `mod index`）。验证：在 `cp_bloom.rs` 新增非标准描述符、空 owner `Dynamic`/`InvokeDynamic`、`EnclosingMethod` 与全 17 种 CP tag 单测，并做无过滤 `jarde-query` 全量零假阴性 / 零大常量池误报差分测试。
- [x] 1.2 在 `Engine::collect_source_tree_inventory` 与 `src/facade.rs` 全部 6 处折叠普查点以 `ExactCensusIndex` 替换 `CensusBloomIndex`，保持公开 `Engine::class_source` 为 `ClassSourceContext::DIRECT`。验证：`cargo test --offline --test jvb_source_tree_delivery` 全绿，且足额预算下源码树输出与无索引路径逐文件字节一致。

## 2. `RetainedRoot` 单单元物化共享与双游标 WAR 嵌套子容器复用

- [x] 2.1 在 `crates/jarde-query/src/xref/{mod.rs, code.rs, metadata.rs, bootstrap.rs}` 中，仅当 `EntryReadMode::RetainedRoot` 时在单次单元迭代内共享 `OnceCell<UnitContent>` 与 `OnceCell<Arc<ClassFacts>>`（每次命中均执行 `ctx.budget().poll()?`），保留 `EntryReadMode::Direct` 既有独立读取与计费。验证：`p1_xref_golden`、`p5_corpus_fingerprint`、`p5_facts_cache`、`p5_benchmark` 全绿，且在 `crates/jarde-query/tests/retained_root_read_mode.rs` 新增多消费步 1× 计费与单元内中途取消测试。
- [x] 2.2 在 `crates/jarde-reader/src/entry_cursor.rs`（`retained_root == true`）及新增 `ArtifactSnapshot::scope_cursor_retained_root`（`crates/jarde-reader/src/scope_cursor.rs`，并在 `xref/mod.rs` `UnitStream::open` 的 `RetainedRoot` 分支调用）中优先复用 `retained_container_facts(&origin, budget)`（严禁裸 `?`，确保 `NestedDepth` 沿 `walk_stops` 降级，不查 `held_facts`，保留 `note_container` 覆盖与诊断）。验证：在 `crates/jarde-reader/tests/retained_root_entry_reads.rs` 与 `crates/jarde-query/tests/retained_root_read_mode.rs` 新增嵌套 WAR `ArtifactTree` 热命中零重读、`NestedDepth` 容错与无缓存等价测试。

## 3. 类任务级 `HeaderDemandScope` 复用与 `FactPortImpl` / 13 处 `analyze_method_ir` 闭环

- [x] 3.1 为 `HeaderDemandScope` 与 `FactPortImpl` 增加 `open_with_read_mode`，在 `class_source_inner`（仅 `RetainedRoot`）栈帧上为 `resolve_class_source_dependency_binding` 与 `prove_sealed_base_and_children` 共享独立的无 hint `RefCell<HeaderDemandScope>`（按 `reads_before..` 切片并补记 memo 命中依赖，严禁与 `FactPortImpl` 无字节 hint 作用域混用），并将 `FactPortImpl`（`7840`/`25422`/`31347`）及全部 13 处内部 `jarde_jvm::analyze_method_ir` 统一切换为透传 `ctx.read_mode`。验证：`rg -n "jarde_jvm::analyze_method_ir\(" src/facade.rs` 无剩余内部 `class_source` 调用点，`jarde-jvm`、`class_source` 单测、`p5_definition_read_reuse` 与 `p5_benchmark` 全绿。

## 4. 全门禁与大样本实测验收

- [x] 4.1 运行 `cargo fmt --all -- --check`、CI `clippy -D warnings`、全部 P5 与 xref/source-tree 门禁套件、`openspec validate --all --strict --no-interactive`，校验足额预算下 `Direct` 与 `RetainedRoot` 及 `--jobs 1` 与 `--jobs N` 输出逐字节一致，并在大样本（`byte-buddy-1.18.17.jar` / `groovy-6.0.1.jar` 若本机存在，否则仓库真实语料）实测核验 `entry_bytes` 显著下降且无新增超限。
