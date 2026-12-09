## 1. MUTF-8 ASCII 直通与标识符/数组后缀常数时间化

- [x] 1.1 在 `crates/jarde-reader/src/model.rs` 新增零 `unsafe` 的 `pub fn decode_mutf8_cow(raw: &[u8]) -> Option<Cow<'_, str>>`（纯 `0x01..=0x7f` ASCII 返回 `Cow::Borrowed`，绝不用 `is_ascii()`；非 ASCII 慢路径预分配上限 `raw.len().min(1024)`），重构 `JvmBytes::to_unicode` 并消除 `crates/jarde-java/src/{names.rs, report.rs, source_proof.rs, emit/writer.rs}` 中的临时 `to_vec().to_unicode()` 与双次分配（`source_class_name` 全程零 `unsafe`）。验证：新增 ASCII、空串、裸 `0x00`、`0xC0 0x80`、多字节、6 字节代理对、孤立代理对差分单测，且 `jarde-reader` `model` 与 `s1_source_name_boundary` 100% 通过。
- [x] 1.2 在 `crates/jarde-java/src/names.rs` 保留 `pub const JAVA_KEYWORDS` 并将线性扫描改为编译期 `matches!`（精确 54 项，复用至 `alias_for`），将 `is_java_identifier` 改为单遍 256B ASCII LUT + 非 ASCII 回退，并以零搜索器的 `peel_array_brackets` 替换 `assignability.rs`、`source_proof.rs`、`method_build/lower.rs:24803` 热路径中的 `"[]"` 搜索（显式排除 `declaration.rs`）。验证：新增全 ASCII `0x00..=0x7f` 单/双字符穷举、全部 54 关键字及上下文关键字、控制字符与混合 Unicode 边界差分单测。

## 2. `Emitter::put` 快速剪枝与 `ergonomic.rs` 零拷贝分词

- [x] 2.1 在 `crates/jarde-java/src/emit/mod.rs` 引入私有 `ProjectionNeedles<'a>`（含 `total_needle_bytes`、`min_needle_len`、`lead_mask: [u64; 4]`），严格保持空 `text` 零扣费、空 `needles` 跳过 `charge`、非空 `text` O(1) `AnalysisSteps` 与原 `fold` 逐比特恒等、空 needle `""` 命中及前窗首字节快跳。验证：新增差分单测覆盖空 `text`、空 `needles`、空 needle `""`、1 字节、多 needle、非 ASCII UTF-8 needle、尾部窗口与近 `u64::MAX` 饱和边界。
- [x] 2.2 在 `crates/jarde-java/src/emit/ergonomic.rs` 将 `Token` 改为 `Cow<'a, str>` 借用切片、标识符集合改为 `&'a str`、`open_brace_scope` 改为扁平下标数组、`approved` 改为有序 `Vec<(usize, usize)>` 并严守 `prev_code` 与无 `.to_mut()` 约束；优化 `crates/jarde-java/src/source_proof.rs` 的 `indent` 为 64 空格分块循环与饱和容量预分配。验证：`p3_ergonomic_emission`、`ergonomic` 单测及 `indent` 含 `depth = 0/1/16/17/200` 与空行边界差分单测 100% 逐字节一致。

## 3. 门禁与热点复验

- [x] 3.1 运行 `cargo fmt --all -- --check`、CI `clippy -D warnings`、全套 `p1_xref_golden`/`p5_corpus_fingerprint`/`p5_benchmark`/`p3_ergonomic_emission`/`s1_source_name_boundary`/`recover_unicode_identifiers` 与 `openspec validate --all --strict --no-interactive`，验证输出与计费零漂移。
