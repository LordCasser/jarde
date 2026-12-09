## 1. 冻结形状与三方基线

- [x] 1.1 自写 Java 8 fixture：`Supplier<Integer>`/`Function<String,Integer>`/`Function<Integer,int[]>` 站点各一、串联两站点的方法、`int[]::new` 使用点；javac --release 8 编译冻结 SHA；记录擦除 SAM/instantiated/impl 三段类型、合成分配方法的完整 Code、原 class 执行输出、jadx 1.5.6 的数组 lambda 展开与 jarde 修前整方法引用。[三方证据与 Root 重放](../../../evidence/java-syntax-2026-09-26/boxed-sam-adaptations/README.md)

## 2. 配对证明与呈现

- [x] 2.1 将提前的栈形状门限于精确捕获，`lambda.rs` 逐槽证明 SAM→instantiated→impl 的参数与反向返回转换（含装箱/拆箱）；arity/错误类型对/静态性负例保持拒绝，现有 Object 与捕获路径不退化。[Root 验收与既存预算测试债务](verification-2.1.md)
- [x] 2.2 从现有同类 `ClassMembers` 精确选定合成 impl，证明完整无 handler 的参数 load→目标数组分配→return、数组类型与长度参数；名称/flag-only、额外效果、错误类型、缺成员事实控制拒绝。[Root 验收](verification-2.2.md)
- [x] 2.3a 从同次 IR 的 LambdaMetafactory BSM 精确提取同类合成 impl MethodHandle 候选，追加到既有按需 callee 读取并复用已准备的类、预算和物理身份；实际 class-source/method-only 站点能把 helper Code 交给 2.2 证明，名称/flag-only 与缺失事实仍不能触发数组投影。[Root 集成验收](verification-2.3ab.md)
- [x] 2.3b Builder 仅对已证数组 impl 且零捕获、唯一 SAM 长度参数的站点发 `T[]::new`；捕获长度的 `Supplier<int[]>` 不得误投影，其它装箱 SAM 使用点恢复含箭头调用的语句，来源 BCI 锚点与合成方法物理报告保留。真实 fixture 的方法级文本与类级保守回退均验证，不以单元构造的 ClassMembers 代替集成证明。[Root 集成验收](verification-2.3ab.md)
- [x] 2.3c 对同名 helper 做首个类级原子投影：从同次 IR/BSM/方法表普查全部同物理用途，限于单方法、单站点、直接 `return` 唯一 Lambda 的 typed AST 形状，重发为 `T[]::new`；预算预付成功后才同步省略 helper。JSON/方法级报告保留物理成员与普通 lambda 文本。直接调用/LDC 句柄、raw `Function`、捕获长度、未分析方法、缺覆盖与预算停止不得误投影；与其它类级投影相撞时整组撤销。真正同名的 `arrayCtor`/`lambda$arrayCtor$0`、非泛型 `ArrayMaker.make(Integer)` 正例通过整类 Java 8 重编及原/恢复执行对照；冻结 BoxedSamProbe 的 raw 目标保留 helper。JADX 的精确句柄解析可借，立即 `DONT_GENERATE` 的无全用途省略不能照搬。[Root 集成验收](verification-2.3c.md)
- [x] 2.3d.1 证明同一方法两条分支直接返回共享数组 helper 的引用。以各自物理站点绑定的两个 typed AST 节点进行一次重发；验证同方法、跨方法及同组保留路径。[Root 集成验收](verification-2.3d.1.md)
- [x] 2.3d.2a 证明一个物理站点作为顶层局部声明的整个初始器，目标来自该声明，保留周围效果与闭域整组提交。[验收](verification-2.3d.2a-3.md)
- [x] 2.3d.2b 证明一个物理站点作为后续顶层局部写入的整个右值，由同次物理槽位及变量身份绑定到前面的实际声明。用双编译器验收覆盖写入、原有绑定与前后效果，使用槽位复用对照验收拒绝边界。[验收](verification-2.3d.2b.md)
- [x] 2.3d.3 证明顶层 `return` 中同类静态调用的一个直接实参。保留已证函数式类型转换和左右实参的求值次序，通过重载对照验收。任一站点失证或预算停止时保留整组物理 helper。[验收](verification-2.3d.2a-3.md)

## 3. 对照与门禁

- [x] 3.1 完整恢复源码重编，比较正常值、空值拆箱、负长度及最小整数。比较同一输入的 JADX 数组 lambda 展开与重载消歧。[执行对照](verification-2.3d.2a-3.md)
- [x] 3.2 在最终冻结复跑双种子函数式、类源码、来源与语料回归，执行 CI Clippy、严格 OpenSpec 及变更范围格式检查。[联合门禁](verification-2.3d.2b.md)
