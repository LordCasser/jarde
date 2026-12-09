# 终止引用返回验收

`jarde-java` 在普通条件表达式缺少可证明的类型时，才对倒数第二个顶层 `If` 和其后只包含唯一物理 `areturn` 的汇合尝试拆分。两条闭合臂各自返回一个已证明的引用表达式。实际源码返回由同次物理方法头证明为 `java.lang.Object`。带 `Signature` 的成员、保护区、clone、活跃额外栈槽与后继留给现有拒绝处理。拆分完整发布后，才结算原物理返回。条件和前缀沿 `If` 原顺序发射。[实现](/Users/lordcasser/workspace/projects/jarde/crates/jarde-java/src/method_build/lower.rs:4922)

- `recover_divergent_ternary_statement_split` 修前 `value` 在 BCI 13 为 `Mixed`。修后父级在联合源码独立复跑 4 项全过。用现代 javac 23.0.1 的 Java 8 目标、原生 Corretto 8 两腿的 class 走公共 Engine，完整文本以 Java 8 目标原样重编。普通版和改名、改值、位移组合版在 `-Xverify:all` 下与原 class 的实际类型、值、打印顺序和异常一致。两个源码返回共同绑定物理 `areturn`，分支和 arm 指令及常量池来源可查。[公共回归](/Users/lordcasser/workspace/projects/jarde/tests/recover_divergent_ternary_statement_split.rs)
- 同型继续呈现条件表达式，物理分开返回继续可呈现。实参、泛型返回、多态表达式和保护区负例继续保留引注。分析预算中止未发布正文或来源，预取消未发布成员。clone 拒绝经代码复核，专属样本未覆盖 clone。[终止汇合证明](/Users/lordcasser/workspace/projects/jarde/crates/jarde-java/src/method_build/cond_expr.rs:681)
- Sol 的交付回放通过相邻条件、汇合、构造、预算与取消测试 56 项及方法降级单测 152 项。联合复验先发现三处旧内部测试调用缺少新增的可选物理成员参数，随后修正。父级独立重跑六项中间汇合单测和三项类级投影来源测试通过。语料门禁五项通过，3,770 条原记录保持，新增 10 条冻结源与 class。
