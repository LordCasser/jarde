# 公共入口基线

由 Sol 定位方法降级的拒绝和唯一物理消费者检查。独立以 javac 23 `--release 8 -g:none` 和 Corretto 8 `-g:none` 编译 `Object value(boolean)`、`Object nested(boolean)` 及各臂有物理 return 的 `separate(boolean)`。前两形的 BCI 13 分别为 `areturn` 和 `invokestatic`，公共 `class-source` 均留下条件类型拒绝，方法呈现 `mixed`。分支各自返回的对照呈现 `java`。两腿原 class 在 Java 8 `-Xverify:all` 输出逐字节相同，返回实际类型为 `java.lang.Integer` 和 `java.lang.String`，值为 `1` 和 `s`。历史报告见 [三元巡查](../../evidence/java-syntax-2026-10-05/ternary-merge-type-patrol/README.md)。
