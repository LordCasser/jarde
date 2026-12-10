## Why

在完成 `O-M1~O-M3` 消除内核时钟与 `noak` 重解析瓶颈后，`byte-buddy-1.18.17.jar` 的 CPU 采样显示 `jarde-java` 与 `jarde-reader` 的源码发射和名称校验层浮现出四大纯算法与内存分配热点：① `Emitter::put` 对每个微小语法片段（括号、缩进、分号、标识符）在每个 `projection_needles` 上重复构造 Two-Way `StrSearcher::new`（294 samples）；② `is_java_identifier` 每次执行 54 项关键字切片线性扫描加双遍 ASCII 遍历（140 samples），且 SSA 类型传播循环反复调用 `matches("[]")`；③ `JvmBytes::to_unicode` 对 99.9% 的纯 ASCII 符号无条件分配 `Vec<u16>` 并经 `String::from_utf16` 二次转码（64 samples）；④ 默认开启的 `format_ergonomic_source` 为每个 token 堆分配独立 `String` 并在 4 趟改写中整表深拷贝 `Vec<Token>`（单 5,000-token 类产生约 2.5 万次堆分配/释放，推高 `malloc`/`free` 至 >1,000 samples）。

## What Changes

- **`Emitter::put` `ProjectionNeedles<'a>` O(1) 计费与 256 位首字节剪枝**：将 `projection_needles` 与预计算元数据 `(total_needle_bytes, min_needle_len, lead_mask: [u64; 4])` 封装为单一私有类型 `ProjectionNeedles<'a>`，保持空 `text` 零扣费、非空 `text` `AnalysisSteps` 逐比特恒等及空 needle `""` 命中语义，并在长度不足或有效前缀不含任何首字节时跳过子串搜索。
- **Java 标识符与数组阶判定常数时间化**：将 `JAVA_KEYWORDS.contains` 替换为编译期 `matches!` 跳转表（严格保持 54 个关键字，保留 `pub const JAVA_KEYWORDS`），将 `is_ascii` + `ascii_identifier` 合并为单遍 256 字节位掩码查表（仅遇到 `>= 0x80` 字节时进入 Unicode 范围判定），并将 `assignability.rs`、`source_proof.rs`、`method_build/lower.rs` 热路径中的末尾 `"[]"` 模式搜索替换为零搜索器的 `peel_array_brackets`（显式排除 `declaration.rs` 的单层/内部 `[]` 检查）。
- **`JvmBytes` 纯 ASCII 零 UTF-16 直通与 `decode_mutf8_cow`**：在 `crates/jarde-reader/src/model.rs` 新增零 `unsafe` 的 `pub fn decode_mutf8_cow(raw: &[u8]) -> Option<Cow<'_, str>>`（纯 `0x01..=0x7f` ASCII 返回 `Cow::Borrowed`，非 ASCII 慢路径按 `raw.len().min(1024)` 预分配容量），重构 `JvmBytes::to_unicode` 并消除 `names.rs`、`emit/writer.rs`、`report.rs`、`source_proof.rs` 中的临时 `Vec<u8>` 克隆与二次替换分配（全程零 `unsafe`）。
- **`ergonomic.rs` 借用分词（`Cow<'a, str>`）与静态分块缩进**：将 `ergonomic::Token` 改为 `Cow<'a, str>` 借用原切片，标识符集合改存 `&'a str`，`open_brace_scope` 改为扁平 token 下标数组、`approved` 改为有序 `Vec<(usize, usize)>`，并为 `source_proof::indent` 引入 64 空格静态常量分块循环（支持任意深度无越界）与饱和预分配容量。

## Non-Goals

- 不改变 `canonical` 或 `ergonomic` 任何一字节的生成 Java 文本、诊断、`ClassSourceMap` 偏移或任何 `CountedBudgetDimension`（含 `AnalysisSteps` 与 `OutputBytes`）扣费数值（故 `skip_specs: true`）。
- 不新增第三方 crate（如 `aho-corasick` 或 `memchr`），完全使用 Rust 标准库实现且零 `unsafe`。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

无（100% 字节级输出与预算计费等价的内部算法/分配优化）。

## Impact

涉及 `crates/jarde-reader/src/model.rs`、`crates/jarde-java/src/{names.rs, assignability.rs, source_proof.rs, report.rs, method_build/lower.rs}`、`crates/jarde-java/src/emit/{mod.rs, writer.rs, ergonomic.rs}`。零外部 API 破坏、零 `unsafe`、零新增依赖。
