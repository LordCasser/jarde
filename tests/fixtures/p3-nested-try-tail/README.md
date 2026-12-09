# P3 fixture: a nested `try` whose outer body runs on past the inner statement

`v8/*.class` are real compiled samples: the sibling sources compiled by **javac 23.0.1**
(OpenJDK 23.0.1, `/usr/bin/javac`) with

```text
javac --release 8 -g:none -d v8 Tail.java TailMain.java Refused.java
```

The compiler prints its usual `源值 8 已过时` / `目标值 8 已过时` warnings and writes the classes
anyway, exit code 0. The compiler is a generation-only input: it is not needed at run time, so the
samples are committed as bytes.

| class | role | bytes | SHA-256 |
| --- | --- | --- | --- |
| `Tail` | the recovered class (three members, each with a tail after the inner `try`) | 513 | `d23e216e7df2c7963f3f90080d720a92bc6c1b3dbcd4a7929112871a8d2fcb2a` |
| `TailMain` | the driver: runs every member on the three inputs | 950 | `b1bd6841cb0e01a63aef91908472d69c7cbc42db9dc110741071984290145f23` |
| `Refused` | the shapes that stay quoted (no driver) | 483 | `bfa8baaf23072081e616983a2868221f39e7e233cd398c7998d00178c02037a7` |

Debug attributes: none (`-g:none`), so every slot is named by its ordinal (`arg0`, `local1`).
Read by `tests/p3_nested_try_tail.rs`.

## What the members state

`Tail.tail(I)I`:

```java
try {
    try {
        n = n + 1 / n;
    } catch (RuntimeException e) {
        n = -1;
    }
    n = 10 / (n - 3);
} catch (Exception e) {
    n = -9;
}
return n;
```

```text
 0: iload_0  1: iconst_1  2: iload_0  3: idiv  4: iadd  5: istore_0  6: goto 12
 9: astore_1 10: iconst_m1 11: istore_0
12: bipush 10 14: iload_0 15: iconst_3 16: isub 17: idiv 18: istore_0 19: goto 26
22: astore_1 23: bipush -9 25: istore_0
26: iload_0 27: ireturn
Exception table:
    0    6    9  Class java/lang/RuntimeException
    0   19   22  Class java/lang/Exception
```

The two rows begin at BCI 0. The inner statement closes at 6 (`goto 12`), the tail `n = 10 / (n - 3)`
is block 12, the outer body closes at 19 (`goto 26`), and 22 / 26 are the outer handler and the
outer join. Before P3 2.16b the outer `join` fell back to the inner one (12), the tail was written
outside the outer `try`, and the method was quoted whole (`the completed region tree's own account
disagrees with the graph of the same run at [17]`).

`tailReturn(I)I` is the same with `return 10 / (n - 3);` as the tail: the outer body ends with the
tail's `ireturn` (16), the instruction at the outer range's end (19) is the handler's own store, so
**the outer statement has no join**. The outer clause runs on to the `return` only it reaches.

`branchHandler(I)I` is `tail` with an `if`/`else` in the outer clause (`ifle 33`, both stores merging
at 36, the outer join).

`Refused.threeLevel(I)I` states three ranges from BCI 0 (`[0,6)`, `[0,14)`, `[0,25)`): no statement
this slice reads. `Refused.ternaryHandler(I)I` is `tail` with a ternary in the outer clause — the
clause body proves no statement, as the flat form of the same handler does not either.

## The three paths

Inputs `{4, 0, 3}`, one per path, hand-computed for every member:

| input | inner `try` | tail | `tail` | `tailReturn` | `branchHandler` |
| --- | --- | --- | --- | --- | --- |
| 4 | `4 + 1/4 = 4` | `10 / 1` | `10` | `10` | `10` |
| 0 | `ArithmeticException` → `n = -1` | `10 / -4` | `-2` | `-2` | `-2` |
| 3 | `3 + 1/3 = 3` | `10 / 0` → `ArithmeticException` | `-9` | `-9` | `n = 3 > 0` → `-9` |

The JDK leg (`#[ignore]`) recompiles the recovered `Tail` with the driver's own source under
`javac --release 8` and runs it under `java -Xverify:all`, comparing the output line for line with
the committed classes' run.
