## Why

28 组双编译器对照矩阵定位出 `C5`（求值顺序与数组复合更新）与 `A3`（Corretto 8 合成 `$SwitchMap`）两类核心恢复缺口，源码与字节码核验揭示其真实阻断点如下：
1. **间接读取的写前存活局部快照过严（`C5::evalOrder`）**：`selfPostfix` 已可恢复，而 `int y = x + (x = 10) + x;` 在 `lower.rs:12480-12508` 因 `nested_parameter_snapshot` / `source_local_snapshot` 硬性限制 `reader` 形态、禁止 `dup`、限定 `bci == 0` 且缺失浮点/窄整型/引用类型支持而被拒绝。
2. **`dup2` 数组复合/自增更新与后缀下标脱节（`C5::compoundIdx`）**：`a[i++] += bump(5)` 在 `compound.rs:700-708`（`dependencies_fill_prefix`）因下标前缀含 `iload; iinc` 被拒，随后 `prove_local_snapshots` 抢占未认领的 `dup2` 导致 `sequential_copy` 单次求值回退也被阻断；同时 `compound.rs` 尚缺全部 11 种复合运算符、窄类型 `i2b`/`i2s`/`i2c` 精确位置证明以及 `long[]`/`double[]` 表达式位 `dup2_x2`（0x5e Form 2）支持。
3. **Corretto 8 `$SwitchMap` 的双独立缺陷（`A3`）**：① **直接致编失败根因**：`types/locals.rs:589-632, 4931-5048` 拒收两个及以上不相交顺序 `try/catch` 子句复用同一局部捕获槽（同时影响所有带顺序 `try/catch` 的普通 Java 方法）；② **未折叠根因**：`enumswitch.rs:133-544` 与 `source_proof.rs:17370` 仅支持 JDK 15+ `$values()` 工厂与无额外参数 `(String, int)V` 构造器，不识别 JDK 8 内联 `$VALUES` 数组及自定义构造器/带常量体子类枚举。

## What Changes

- **不相交顺序 `try/catch` 捕获槽复用（`types/locals.rs`）**：允许多个互不嵌套、各自不逃逸的捕获子句合法复用同一局部槽（不提升至方法级以避免违反 JLS §6.4，同时继续拒绝嵌套遮蔽与跨子句逃逸）。
- **统一间接写前存活局部快照证明（`method_build/{lower,source_local_snapshot,nested_parameter_snapshot,cond_expr}.rs`）**：先走 O(1) 无覆写快路径保预算不变量，再在同块闭合表达式树证明通过时复用既有 `binding_plans`/`bind_value` 产出 `savedN`（覆盖 `dup`/Cat-2 `long`/`double`/窄整型 `b++`/引用类型，并禁止跨 `&&`/`||`/`?:` 短路门提升）。
- **`dup2`/`dup_x2`/`dup2_x2` 数组复合与表达式位自增证明（`sugar/compound.rs` + `lower.rs`）**：在数组/下标前缀与 RHS 区间识别 `iload; iinc` 后缀、禁止 `prove_local_snapshots` 抢占未认领栈复制消费者以释放既有 `sequential_copy` 单次求值回退，并补齐全部 11 种复合运算、窄类型 `i2b`/`i2s`/`i2c` 及表达式位 Cat-1 `dup_x2` / Cat-2 `dup2_x2`。
- **原生 JDK 8 枚举序数与 `$SwitchMap` 折叠（`enumswitch.rs` + `source_proof.rs`）**：同时支持 JDK 8 内联 `$VALUES` 数组初始化与自定义构造器/常量子类转发 `(this, name, ordinal)` 证明，使原生 Java 8 枚举 `switch` 可折叠为 `switch (e) { case C: ... }`。

## Non-Goals

- 不在无闭合 JAR 零外部引用证明时从 `source-tree` 强行隐藏独立合成辅助类文件（如 `EnumAndSwitch$1.java`）；该类通过捕获槽修复保证干净可编译。
- 不将 `String[] +=` 强行耦合进 `compound.rs`（由既有 `sequential_copy` 保证单次求值语义等价）。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `java8-recovery`: 补充不相交顺序 `try/catch` 捕获槽复用、间接写前存活局部快照（含 Cat-2 与窄整型及短路门禁）、`dup2`/`dup_x2`/`dup2_x2` 数组单次求值更新及原生 Java 8 `$SwitchMap` 折叠与编译兼容契约。

## Impact

涉及 `crates/jarde-java/src/types/locals.rs`、`crates/jarde-java/src/method_build/{lower.rs, source_local_snapshot.rs, nested_parameter_snapshot.rs, cond_expr.rs, sugar/compound.rs, sugar/postfix.rs}`、`crates/jarde-java/src/{ast.rs, enumswitch.rs, source_proof.rs}` 及配套双编译器重编译执行回归测试。不修改 `reuse.rs`、`names.rs` 或 `src/source_tree.rs`。
