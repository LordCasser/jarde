## 1. 不相交顺序 `try/catch` 捕获槽复用（Task 1，`A3` 编译根因）

- [x] 1.1 在 `crates/jarde-java/src/types/locals.rs:589-632`（不改 `reuse.rs` 与 `names.rs`）允许全量访问均落在互不嵌套且各自不逃逸的多个捕获子句内的未拆分局部槽跳过前置声明（由各 `catch` 头独立作用域声明）。验证：新增 2/3 个顺序空/有读 `catch` 复用槽单测，以及逃逸读取、嵌套 `catch` 遮蔽、跨子句 Phi 串值与混合外层使用 4 类拒绝反例；验证 `A3_EnumAndSwitch_corretto8` `EnumAndSwitch$1.java` 可编译执行。

## 2. 统一间接写前存活局部快照证明（Task 2，`C5::evalOrder`）

- [x] 2.1 在 `crates/jarde-java/src/method_build/{lower.rs, source_local_snapshot.rs, nested_parameter_snapshot.rs, cond_expr.rs}` 先走 `slot_name_denotes_the_same_value` O(1) 零分配快路径，再以统一有界同块闭合树证明接入 `binding_plans`/`bind_value`（支持任意块、`dup` / Cat-2 `dup2` Form 2、`long`/`double`/`float`/窄整型 `b++`/已证引用类型），并在 `prepare_conditional_regions` 禁止将含快照局部的短路右臂或三元臂折叠越过短路门。验证：既有 `source_local_snapshot_tests` / `nested_parameter_snapshot_tests`（含 O(1) 平衡树预算门禁）全绿；新增 `evalOrder`、`x + (x = bump(10)) + x`、`x++ + ++x + x`、`long`/`double`/`byte`、短路门与兄弟 `Operation::Other` 不留死声明反例的重编译执行测试。

## 3. `dup2` 数组复合更新与表达式位 `dup_x2`/`dup2_x2`（Tasks 3–4，`C5::compoundIdx`）

- [x] 3.1 在 `crates/jarde-java/src/method_build/sugar/compound.rs` 与 `lower.rs` 中放开数组/下标前缀与 RHS 区间内的相邻 `(iload s, iinc s, ±1)` 后缀对，禁止 `prove_local_snapshots` 抢占未认领栈复制消费者以释放既有 `sequential_copy` 单次求值回退，并补齐全部 11 种复合运算符（严格左旧右新）、`int`/`long`/`float`/`double` 与窄类型 `baload+i2b+bastore`/`saload+i2s+sastore`/`caload+i2c+castore`。验证：`C5::compoundIdx`、`a[i++] += a[i++]`、全 11 运算符、窄/Cat-2 数组、非复合 `dup2` 回退及 5 类反例（双求值、伪造 `dup2`、操作数颠倒、错配窄转型、RHS 写下标槽）重编译执行与异常顺序全一致。
- [x] 3.2 在 `crates/jarde-java/src/method_build/sugar/{compound.rs, postfix.rs}` 与 `lower.rs` 将表达式位数组前/后缀及返回复合更新泛化至同块任意单次消费位置，支持 Cat-1 `dup_x2`（含 `i2b`/`i2s`/`i2c` 精确前后位）与 Cat-2 `dup2_x2`（0x5e Form 2），并强制无跨写入/副作用重排门禁。验证：`int`/`long`/`double`/`byte`/`short`/`char` 在 return/store/call/binary 位置的 `a[i]++`/`++a[i]`/`(a[i] += v)` 及伪造缺窄转型/跨 `i = 5` 重排反例测试。

## 4. 原生 Java 8 枚举序数与 `$SwitchMap` 折叠（Task 5，`A3` 折叠）

- [x] 4.1 在 `crates/jarde-java/src/enumswitch.rs` 与 `crates/jarde-java/src/source_proof.rs` 同时支持 JDK 8 内联 `$VALUES` 数组初始化与自定义构造器/直接常量子类无条件透传 `(0, 1, 2)` 至 `java/lang/Enum.<init>(String,I)V` 的序数证明，保持 `prove_enum_switch_map_initializer_group` 严格约束。验证：新增 JDK 8 简单/自定义构造/常量子类枚举正例与 5 类反例（非空 `catch`、捕获非 `NoSuchFieldError`、篡改序数、重写 `ordinal()`、外部引用 `$SwitchMap`），并在 `A3_EnumAndSwitch_corretto8` 确认折叠为 `switch (arg0) { case ADD: ... }` 且双编译器重编译执行一致。

## 5. 里程碑全门禁与双编译器矩阵回归

- [x] 5.1 运行 `cargo fmt --all -- --check`、CI `clippy -D warnings`、`source_local_snapshot_tests`/`nested_parameter_snapshot_tests`/`enumswitch_tests`/`enum_switch_group_source_policy_tests`/`p3_patterns`、28 组双编译器矩阵（确认 `C5` 与 `A3` 在 Corretto 8 与 JDK 23 `--release 8` 均为 `EQUIV` 且 `quote_count == 0`）及 `openspec validate --all --strict --no-interactive`。
