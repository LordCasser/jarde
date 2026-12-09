## Context

reader 测试直接遍历 `tests/fixtures` 的 `.class`，验证 Code 解码和控制流目标。P5 从 `tests/fixtures` 与 `fuzz/corpus` 按现有排除规则读取文件，核对路径、长度、内容指纹和已有分类。

## Decisions

1. 先用真实测试枚举差异，再逐项核实消费者和出处。源文件、冻结输入、构建脚本和运行对照可属同一个可复现夹具。存在证据缺口的路径留待裁决。明确记录待判定项。
2. reader 固定值由已认定的 `.class` 计算。独立核对每批 Code、异常表、分支/跳转表目标及 jsr 增量，再与真实 reader 的完整结果比较。
3. 清单只登记已审查的路径和实际字节。既有文件、维度、验收索引与清单格式按当前契约校验。再生结果须与预期增量比较，避免吸收其他会话的临时输出。

## Verification

独立运行 `cargo test --locked -p jarde-reader --lib` 和 `cargo test --locked -p jarde --test p5_corpus_fingerprint`。详细输入清单、历史基线和验收结果写入 `verification.md`。
