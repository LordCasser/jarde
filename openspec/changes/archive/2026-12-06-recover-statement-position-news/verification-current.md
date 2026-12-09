# 当前复验

- `recover_statement_position_news` 以 `--include-ignored --test-threads=1` 运行，9 项通过。重编对照用原生 Corretto javac 8 和现代 javac `--release 8`，固定 B5、SP、SB 的 JVM 行为。SPC、VoidBetween 继续在独立调用 BCI 报告已知拒绝，SPN 的无法证明形状保持拒绝。既有 replay 通过剥离呈现注释产生重编文本。
- `recover_javac8_allocation_qualifier_null_check` 同命令选项，10 项通过。覆盖丢弃成员构造的原生 Java 8 和现代 javac 输入、构造效果与异常顺序，以及无法折入一个表达式语句的保护范围。
- 原 DN、CD、DN8 的输入当前未见于工作树。留存的 [历史语料对照](results/05-corpus-delta.md) 记录 CD 重编和原始行为一致，DN 的方法获得分配语句，整类仍存在独立的嵌套类型拼写限制。上述结果以现存 B5、SP、SB 和 D3 为可重放证据。
