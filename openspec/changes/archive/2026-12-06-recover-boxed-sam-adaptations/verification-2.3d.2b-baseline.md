# 2.3d.2b 后续局部写入基线

`LaterArrayAssignment.length(ArrayMaker, Integer)` 先经 `seed` 写入会在调用时抛出异常的旧对象，再把 `int[]::new` 写入同一局部，最后调用其 SAM 并返回数组长度。前后效果分别打印 `seed|`、`assign|` 和 `use|`。源、类、`javap`、两份公共 plain-JAR `class-source` 产物及重编材料在 `/tmp/jarde-boxed-assignment.ao11S03I/later-{modern,native}` 与其父目录。

| 输入 | 初始写入 | 工厂站点 | 后续写入 | SAM 调用 |
| --- | --- | --- | --- | --- |
| Oracle JDK 25.0.5.1，`javac --release 8 -g:none` | `astore_2` BCI 4 | `invokedynamic` BCI 13、CP 29 | `astore_2` BCI 18 | `invokeinterface` BCI 29 |
| Corretto 1.8.0_432，`javac -g:none` | `astore_2` BCI 4 | `invokedynamic` BCI 13、CP 7 | `astore_2` BCI 18 | `invokeinterface` BCI 29 |

归入 `ArrayMaker local2 = seed(arg0);` 的第一次写入和后续 `local2 = (...) -> new int[...]` 是实际不同语句。当前类级路径保留普通 lambda；两腿完整恢复文本原样经原生 javac 8 重编。输入 `7`、`0`、`-1`、`Integer.MIN_VALUE` 和 `null` 上，比对两个原 class 与两个重编 class 的 JVM 输出，四份均为 SHA-256 `7258f2bd2e7976987276f131a93282f0efedd9fca9be62daf718c66ce2bdff73`。正常长度与负值、空值异常均在 `seed|assign|use|` 之后发生，旧对象未被调用。该证据记录实现前行为。
