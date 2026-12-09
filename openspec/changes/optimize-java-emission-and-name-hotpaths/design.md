## Context

`O-M1~O-M3` 之后的 `sample` 剖析暴露出 `jarde-java` 发射与命名路径中的高频微分配与重复字符串搜索器初始化开销：
1. `crates/jarde-java/src/emit/mod.rs:1702-1773`：`Emitter::put` 在含嵌套类或合成字段的每个类上，对数百至数千次微小非空 `put` 逐一遍历 `projection_needles` 计算 `AnalysisSteps` 并对每个 needle 调 `text.contains(needle)`（每次触发 Two-Way `StrSearcher::new` 临界分解）。
2. `crates/jarde-java/src/names.rs:58-148, 404-411, 457`：`JAVA_KEYWORDS` 54 元素切片线性比较 + 双遍 ASCII 检查；`assignability.rs:342, 414, 2986`、`source_proof.rs:7232, 7419-7421` 与 `method_build/lower.rs:24803` 在类型域循环中反复调用 `.matches("[]")` / `.trim_end_matches("[]")`。
3. `crates/jarde-reader/src/model.rs:135-172`：`JvmBytes::to_unicode` 对纯 ASCII 符号也无条件走 `Vec<u16>` + `String::from_utf16` 两段堆分配；`names.rs`、`emit/writer.rs`、`report.rs`、`source_proof.rs` 多处为调用 `to_unicode` 先执行 `JvmBytes(slice.to_vec())`。
4. `crates/jarde-java/src/emit/ergonomic.rs:51-230, 416-609, 1116-1543`：每个词法 token 均堆分配 `String`，并在四趟变换中整表克隆 `Vec<Token>`，且 `open_brace_scope`/`approved` 使用 `BTreeMap`。

## Goals / Non-Goals

**Goals:**
- 保持所有生成 `.java` 源码、`SourceMap`、错误拒绝及全部预算维度（特别是 `Emitter::put` 的 `AnalysisSteps` 与 `OutputBytes`）**100% 逐比特恒等**；
- 消除 >95% 的 `StrSearcher::new` 调用、纯 ASCII 符号上的 `String::from_utf16` 分配以及 `ergonomic` 分词流水线中 >95% 的中间 `String` 克隆。

**Non-Goals:**
- 不改变 `ergonomic` 导入缩写准入规则（保留 M0 继承作用域守卫与 `by_simple` 全量冲突收集顺序）；
- 不触碰 `declaration.rs`（`L702` 单次 `strip_suffix("[]")` 与 `L1179` 内部 `contains("[]")`）；
- 不引入外部字符串匹配库或任何 `unsafe` 代码。

## Decisions

### 1. `Emitter::put` 私有 `ProjectionNeedles<'a>` 封装、O(1) 计费与 `[u64; 4]` 首字节剪枝
- 封装单一结构体 `ProjectionNeedles<'a> { needles: &'a [String], total_needle_bytes: u64, min_needle_len: usize, lead_mask: [u64; 4] }` 替代裸切片字段，确保预计算元数据与切片永不漂移。
- 严格保留 `if text.is_empty() { return Ok(()); }` 在函数最前端（空 `text` 零 `AnalysisSteps`、零 `OutputBytes`、零 poll、零命中）；当 `needles.is_empty()` 时完全跳过 `charge`（保留原 cancel-poll 计数）。
- 对非空 `text` 与非空 `needles`：`AnalysisSteps` 一次性计费 `bytes.saturating_mul(needles.len() as u64).saturating_add(total_needle_bytes)`（利用无符号饱和加法的结合/交换律，与原 `fold` 全域含 `u64::MAX` 逐比特恒等）。
- 匹配判定：
  - 若 `min_needle_len == 0`（含空 needle `""`），任意非空 `text` 直接命中；
  - 否则若 `text.len() >= min_needle_len`，仅扫描可能起始窗口 `text.as_bytes()[..=text.len() - min_needle_len]` 中是否含任意置位字节 `(lead_mask[(b >> 6) as usize] & (1u64 << (b & 63))) != 0`（统一覆盖 ASCII 与 UTF-8 非 ASCII 首字节，单个 Unicode needle 不会使纯 ASCII token 失去剪枝）；命中时再检查 `needle.len() <= text.len() && text.contains(needle)`。

### 2. 编译期 54 关键字匹配 + 单遍 256B ASCII LUT + 末尾字节 `peel_array_brackets`
- 保留 `pub const JAVA_KEYWORDS: &[&str]` 公开常量；在 `names.rs` 提供 `is_java_keyword(text: &str) -> bool`（编译期 `matches!` 精确匹配原 54 项，含 `"_"`、不含上下文关键字，且不与 `ergonomic.rs` 的 53/59 关键字函数混用），供 `is_java_identifier` 与 `alias_for` 共用。
- 使用 `const ASCII_IDENT_TABLE: [u8; 256]` 单遍扫描 `text.as_bytes()`：若 `bytes[0] >= 0x80` 直接走 `identifier_ranges`；若 `bytes[0] < 0x80` 校验 `START` 后扫描 `1..bytes.len()`，首次遇到 `bytes[i] >= 0x80` 时保证 `i` 为合法 UTF-8 边界且非关键字，立即切换 `text[i..].chars().all(PART)`；全 ASCII 尾部再查 `!is_java_keyword(text)`。
- 新增 `pub(crate) fn peel_array_brackets(s: &str) -> (&str, usize)` 替换 `assignability.rs:342, 414, 2986`、`source_proof.rs:7232, 7419-7421`（合并一次剥离）、`method_build/lower.rs:24803`；显式排除 `declaration.rs`（以及对畸形内部 `[]` 有语义差异的公开 `split_once("[]")` 路径）。

### 3. `JvmBytes` 零 `unsafe` ASCII 快路径与 `decode_mutf8_cow`
- 在 `crates/jarde-reader/src/model.rs` 新增 `pub fn decode_mutf8_cow(raw: &[u8]) -> Option<Cow<'_, str>>`：
  - 当 `raw.iter().all(|&b| matches!(b, 0x01..=0x7f))`（**绝不使用 `is_ascii()`**，保证裸 `0x00` 仍返回 `None`，空切片返回 `Some(Cow::Borrowed(""))`）时，经安全 `std::str::from_utf8(raw).ok().map(Cow::Borrowed)` 零分配返回；
  - 非 ASCII 慢路径走既有 `decode_valid_mutf8`，将初始 `Vec<u16>` 预分配上限限制为 `raw.len().min(1024)`（避免恶意大畸形数组首字节失败前过量分配）；
  - 保留 `pub fn JvmBytes::to_unicode(&self) -> Option<String>` 签名不变。
- `names.rs` 的 `source_class_name` 全程零 `unsafe`（不使用 `as_mut_vec`）：先 `decode_mutf8_cow(&raw.0)?` 零分配校验 `split('/').all(is_source_identifier)`，无 `'/'` 直接 `into_owned()`，有 `'/'` 仅预分配单次 `String::with_capacity(name.len())` 按段写入 `'.'`；同步消除 `names.rs`、`emit/writer.rs`、`report.rs`、`source_proof.rs` 的临时 `to_vec().to_unicode()` 分配。

### 4. `ergonomic.rs` 借用 `Token<'a>` 流水线与 `source_proof::indent` 静态分块
- `Token<'a> { kind: TokenKind, text: Cow<'a, str> }`，`tokenize` 所有原始词素均 `Cow::Borrowed(&stripped[..])`（含单字符 `Cow::Borrowed(&src[i..i + ch.len_utf8()])` 与 `"..."`）。
- 四趟改写严守原语义不变量：
  - `simplify_null_negations`：先只读扫描收集非重叠编辑点（下标代替 `std::ptr::eq`，不提前覆盖 `tokens[..i]` 以保 `prev_code` 正确），空编辑直接返回，非空单遍 `into_iter` 移动构造；
  - `omit_trailing_void_returns`：无删除直接返回；对 `Cow::Borrowed` 截断/去前导 `\n` 采用子切片不调用 `.to_mut()`，且保证未匹配 `\n` 的后继 token 仍被保留；
  - `compute_inherited_scopes`：用 `vec![false; tokens.len()]`（或单 `Vec<u8>` 位掩码）替代 `open_brace_scope: BTreeMap`；
  - `plan_and_apply_imports`：标识符集合借用 `&str`，`by_simple` 在 `token_scope` 门控前对全量 `occurrences` 聚合，用有序 `approved: Vec<(usize, usize)>` 替代 `BTreeMap`，释放 `&str` 借用后按游标 `into_iter` 搬移 `tokens[end_idx]`。
- `source_proof::indent`：对 `depth == 0 || text.is_empty()` 直接 `text.to_owned()`；对任意 `depth`（含 `depth > 16`）循环追加 64 空格静态常量（零中间 `pad` 分配、绝不越界），以饱和算术预分配容量并严格保持原空行条件 `line.trim_end_matches('\n').is_empty()`。

## Risks / Trade-offs

- **MUTF-8 `0x00` 与 Unicode 标识符边缘字符**：通过穷举单字节/双字节 ASCII、裸 `0x00`、`0xC0 0x80`、非 BMP、孤立代理对与混合 ASCII+Unicode 差分单测锁定 100% 等价。

## Migration Plan

按 4 个独立任务顺序落地（Task 1 `model.rs` + 零克隆调用方 → Task 2 `names.rs` + `peel_array_brackets` → Task 3 `Emitter::put` `ProjectionNeedles<'a>` → Task 4 `ergonomic.rs` + `source_proof::indent`），每步执行对应差分单测，最终走全套门禁验收。

## Open Questions

无。
