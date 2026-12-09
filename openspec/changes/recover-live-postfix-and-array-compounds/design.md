## Context

逐条反汇编核对 `C5_PostfixAndEvalOrderTrap` 与 `A3_EnumAndSwitch_corretto8` 真实字节码及 `crates/jarde-java/src/` 源码后，确认三处实际阻断点：
1. **`C5::evalOrder`（间接写前存活局部快照）**：`selfPostfix` 已通过 `chain_alive == true` 恢复；`evalOrder`（`int y = x + (x = 10) + x;`）实际卡在 `crates/jarde-java/src/method_build/lower.rs:12480-12508`——终端消费者为 `8: istore_1` 而非直接消费，`nested_parameter_snapshot.rs` 与 `source_local_snapshot.rs` 过度限制 `reader` 类型、拒绝 `3: dup`、限定 `block.bci == 0` 且缺少宽槽/窄整型/引用类型支持（与 `reuse.rs` 无关）。同时必须守住两项既有硬不变量：平衡无覆写树的 O(1) 零分配快路径（`source_local_snapshot_tests:259`、`nested_parameter_snapshot_tests:225`），以及兄弟操作数拒绝时不遗留死 `savedN` 声明（`lower.rs:12487-12489`）。
2. **`C5::compoundIdx`（`dup2` 数组复合与表达式位自增）**：`a[i] += bump(7)` 已通过 `prove_array_update`；`a[i++] += bump(5)` 卡在 `sugar/compound.rs:700-708`（`dependencies_fill_prefix` 未认下标前缀中的 `4: iinc 1, 1`），导致 `7: dup2` 未被 `compounds` 认领，继而被 `prove_local_snapshots`（`lower.rs:2837-3007`）抢占为 `consumer`，进而阻断了既有 `sequential_copy`（`lower.rs:12762-12880`）的单次求值回退！此外 `compound.rs` 尚缺全部 11 种复合运算符、窄类型 `i2b`/`i2s`/`i2c` 精确位置校验，以及 Cat-2 `long[]`/`double[]` 表达式位 `dup2_x2`（0x5e Form 2）。
3. **`A3_EnumAndSwitch_corretto8`（两个独立缺陷）**：
   - **Bug A3-1（直接导致 `NO_COMPILE`）**：`types/locals.rs:589-632, 4931-5048` 拒收两个及以上不相交顺序 `try/catch` 复用捕获槽 `local 0`（注意不可简单返回 `Ok(true)` 否则会提升至方法根违反 JLS §6.4 遮蔽，亦不可在 `reuse.rs` 拆分槽以免破坏 `NameTable::whole`）；
   - **Bug A3-2（未折叠 `switch (arg0)`）**：`enumswitch.rs:579-1294` 的 `$SwitchMap` 初始化器证明本身已支持 Corretto 8，实际拦截点在 `source_proof.rs:17370-17449` 与 `enumswitch.rs:133-544`——硬要求 JDK 15+ `$values()` 工厂与 `(String, int)V` 6 指令常量初始化，拒绝原生 JDK 8 内联 `$VALUES` 数组及自定义构造器/带常量体子类枚举。

## Goals / Non-Goals

**Goals:**
- 通过通用结构化证明彻底打通顺序 `try/catch` 捕获槽复用、同块间接写前存活局部快照、全类型 `dup2`/`dup_x2`/`dup2_x2` 数组复合/自增更新，以及原生 JDK 8 枚举序数与 `$SwitchMap` 折叠；
- 100% 复用既有 `binding_plans`/`bind_value` 与 `sequential_copy` 基础设施，不堆砌平行声明语法或冗余回退层。

**Non-Goals:**
- 不修改 `reuse.rs` 或 `names.rs`（维护 `NameTable::whole` 捕获参数契约）；
- 不把 `String[] +=` 耦合进 `compound.rs`（由 `sequential_copy` 保持单次求值语义）；
- 不在无闭合 JAR 零外部引用证明时改动 `src/source_tree.rs` 强行隐藏独立辅助类文件。

## Decisions

### 1. 不相交顺序 `try/catch` 局部槽复用（Task 1，`types/locals.rs`）
- 在 `plan_declarations`（`types/locals.rs:589-632`）中，当未拆分局部槽（`slot >= parameters`）的所有 `SlotUse` 均落入其关联捕获子句集合 `paths.catch_parameters` 内，且：
  1. 任意两个命中的捕获子句路径互不嵌套（`!p1.starts_with(p2) && !p2.starts_with(p1)`，严守 JLS §6.4 无嵌套遮蔽）；
  2. 经有界预算计费的 SSA 检验，每个子句内的所有写入均不流向子句外部（含 Phi 与其他捕获子句），且子句内所有读取仅来自本子句内写入；
- 则直接 `continue` 跳过方法级/区域级前置声明（与 `resources` 一致），由各 `catch` 头（`lower.rs:9306-9377`）各自声明作用域局部参数。

### 2. O(1) 快路径 + 统一闭合树间接写前快照证明（Task 2，`method_build/{lower,source_local_snapshot,nested_parameter_snapshot,cond_expr}.rs`）
- 在 `lower.rs:12480-12508`：
  1. 对 `Operation::Load { slot }`（`chain_alive == false`）**首先**执行 O(1) 零分配检查 `slot_name_denotes_the_same_value(slot, old, reader)`，为真直接 `continue`（守住平衡树 O(1) 预算测试）；
  2. 为假时执行统一有界同块闭合树证明（任意非克隆规范块，不再限于 `bci == 0`）：验证 `producer` 不在折叠条件/短路表达式内、局部可命名且类型可拼写（全原生类型含 Cat-2 `long`/`double`、`byte`/`short`/`char` 窄转型及已证引用类型），且终端消费树（支持沿 `unclaimed_stack_copy`/`sequential_copy` 的 `dup` 与 `dup2` Form 2、`PrimitiveConversion`、算术/位/调用/字段/数组等）深度受限且无不可证 `Operation::Other`，通过后复用 `binding_plans`/`bind_value` 在 BCI 序发射 `StmtKind::Declare`（`savedN`）；
  3. 在 `prepare_conditional_regions` / `cond_expr.rs` 中，若 `&&`/`||` 右臂或 `?:` 分支内存在需要语句级快照的覆写局部，保持语句级 `if` 不折叠，严禁跨短路门提升快照。

### 3. `dup2` 数组复合更新与既有 `sequential_copy` 协同（Task 3，`sugar/compound.rs` + `lower.rs`）
- 在 `prove_array_update`（`compound.rs:367-761`）中允许 `[array_start..dup2)` 前缀与 `[read+1..op)` RHS 区间包含相邻单次消费的 `(iload s, iinc s, ±1)` 后缀对（支持 `a[i++] += bump(5)` 与 `a[i++] += a[i++]`）；
- 在 `prove_local_snapshots`（`lower.rs:2837-3007`）中，仅当 `dup2` 已被 `self.compounds.owns_copy(consumer_bci)` 认领时允许以 `dup2` 为 `consumer`；对未认领的栈复制指令禁止抢占，使非复合 `a[i++] = a[i++] * 2 + 3` 自然经 `copy_inputs` + `sequential_copy` 生成单次求值临时变量；
- 扩展 `prove_array_update` 与 `array_write` 支持全 11 种 `AssignOp`（严格左旧右新，移位右操作数为 `Int`）、`int`/`long`/`float`/`double` 与窄类型 `baload+i2b+bastore` / `saload+i2s+sastore` / `caload+i2c+castore`（校验数组元素类型严格匹配，不误放 `boolean[]` 算术运算）。

### 4. 表达式位数组前/后缀与返回复合更新（Task 4，`sugar/compound.rs` + `sugar/postfix.rs` + `lower.rs`）
- 将 `ReturnedArrayUpdate` 与 `prove_postfix_array` 从仅限 `ireturn` 泛化至同块内任意有界单次消费表达式位置（局部赋值、方法实参、算术操作数、返回），同时支持 Cat-1 `dup_x2`（0x5b）与 Cat-2 `dup2_x2`（0x5e Form 2，`long[]`/`double[]`），严格校验窄转型前后位置（后缀 `dup_x2` 在 `i2b` 之前，前缀 `dup_x2` 在 `i2b` 之后）；
- 强制求值顺序门禁：仅当 `xastore` 与消费者 `C` 之间无独立副作用/局部或数组写入且数组与下标在 `C` 处满足 `slot_name_denotes_the_same_value` 时才允许内联为表达式（杜绝把 `a[i]++ + (i = 5)` 错排至 `i = 5` 之后）。

### 5. 原生 Java 8 枚举序数与 `$SwitchMap` 折叠（Task 5，`enumswitch.rs` + `source_proof.rs`）
- 在 `enumswitch.rs:133-544` 与 `source_proof.rs:17187-17558` 中：
  1. 同时支持 JDK 15+ `$values()` 工厂与 JDK 8 内联 `iconst_N; anewarray E; [dup; iconst_k; getstatic E.C_k; aastore]*; putstatic E.$VALUES; return`（严格校验长度、组件类型与 `0..N` 序数对应）；
  2. 泛化常量序数证明：允许 `E.<clinit>` 通过 `new T_k; dup; ldc "<C_k>"; iconst_k; ...args...; invokespecial T_k.<init>(String,I,...)V; putstatic E.C_k` 初始化常量（`T_k == E` 或直接子类 `T_k` 的构造器无条件透传 `(0, 1, 2)` 至 `E.<init>`，且 `E` 构造链无条件透传 `(0, 1, 2)` 至 `java/lang/Enum.<init>(String,I)V` 且未重写 `ordinal()I`）；
  3. 保持 `prove_enum_switch_map_initializer_group` 对 `NoSuchFieldError` 空捕获体、唯一键与零额外引用的严格证明不变。

## Risks / Trade-offs

- **快照与 `compound.rs` 在 `lower.rs` 交互**：Task 2 与 Task 3 均触及 `lower.rs`，按顺序串行执行（Wave 1: T1 ∥ T2 ∥ T5 → Wave 2: T3 → T4）以保证所有权清晰与零合并冲突。

## Migration Plan

按 5 个单关注点任务执行（T1 `types/locals.rs`、T2 间接写前快照、T3 `dup2` 数组复合、T4 表达式位 `dup_x2`/`dup2_x2`、T5 JDK 8 枚举序数与 `$SwitchMap`），完成后以双编译器矩阵回归验收 `C5` 与 `A3`。

## Open Questions

无。
