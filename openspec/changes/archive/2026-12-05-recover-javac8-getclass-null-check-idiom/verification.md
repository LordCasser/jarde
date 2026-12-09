# `getClass` null-check 的双编译器验收

参数限定符由本变更交付。分配限定符由 [后续变更](../2026-12-05-recover-javac8-allocation-qualifier-null-check/) 接管。现行 `init` 证明把紧邻构造调用且由同一实例产生的丢弃式检查纳入该分配站点，实例读者约束和保留检查结果的拒绝均继续适用。

## `N1` 的完整类族对照

| 输入 | 原 class | JADX 1.5.6 重编 | Jarde 重编 |
| --- | --- | --- | --- |
| Corretto javac 1.8.0_432 冻结类 | `10 / 7 / 13` | `10 / 7 / 13` | `10 / 7 / 13` |
| OpenJDK javac 23.0.1 `--release 8 -g` | `10 / 7 / 13` | `10 / 7 / 13` | `10 / 7 / 13` |

同一 [N1.java](../../../../tests/fixtures/recover-javac8-allocation-qualifier-null-check/n1/N1.java) 产生两条输入。每条输入分别打包为普通 JAR。Jarde 通过 `jarde-cli class-source --input n1.jar --class N1 --format json` 取得根类的完整源码，JADX 反编译整个 JAR。两组生成源码均以 `javac --release 8` 完整重编。原 class、JADX 产物及 Jarde 产物分别用 `java -Xverify:all` 执行并比较 stdout，每条输入的三份输出逐字节相同。旧检查表所称 JADX dev 构建缺少可定位版本，本轮比较使用固定的 JADX 1.5.6 发布版。

`cargo test --offline --locked --test recover_javac8_allocation_qualifier_null_check --test recover_javac8_getclass_null_check_idiom -- --test-threads=1` 通过 10 项分配限定符测试和 3 项 `getClass` 测试。覆盖两版编译器、参数限定符、显式用户 `getClass()` 语句和保留检查结果的拒绝。
