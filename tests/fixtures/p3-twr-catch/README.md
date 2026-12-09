# P3 fixture: a resource header with a user `catch` beside it

`v8/Combo.class` is a real compiled sample: the sibling `Combo.java` compiled by **javac 23.0.1**
(OpenJDK 23.0.1, `/usr/bin/javac`; also at `/Users/lordcasser/Library/Java/JavaVirtualMachines/openjdk-23.0.1/Contents/Home/bin`) with

```text
javac --release 8 -g:none -d v8 Combo.java
```

The compiler prints its usual `警告: [options] 源值 8 已过时…` / `目标值 8 已过时` /
`要隐藏有关已过时选项的警告…` warnings (3 of them) and writes the class anyway, exit code 0. The
compiler is a generation-only input: it is not needed at run time, so the sample is committed as
bytes.

| property | value |
| --- | --- |
| class | `Combo` |
| class-file version | 52.0 (Java 8) |
| bytes | 550 |
| SHA-256 | `c047a6ce98b5e224419210223b08c3a373f3aaa9aaf290a7b7bfe6ff6ade459f` |
| debug attributes | none (`-g:none`), so every slot is named by its ordinal (`arg0`, `local1`) |
| read by | `tests/p3_twr_catch.rs` (the acceptance: the statement and its clause presented together) |

## What the member states

`read([B)I` is the commonest resource idiom there is:

```java
static int read(byte[] data) throws IOException {
    try (InputStream in = new ByteArrayInputStream(data)) {
        return in.read();
    } catch (IOException e) {
        return -1;
    }
}
```

and javac writes **four** exception-table rows for it (`javap -c -p`):

```text
 0: new           java/io/ByteArrayInputStream
 3: dup
 4: aload_0
 5: invokespecial ByteArrayInputStream."<init>":([B)V
 8: astore_1                              <- the header's resource, in slot 1
 9: aload_1
10: invokevirtual InputStream.read:()I
13: istore_2                              <- the source's `return in.read()`, value kept in local2
14: aload_1
15: invokevirtual InputStream.close:()V   <- the normal path's close — **no** `ifnull` before it
18: iload_2
19: ireturn                               <- the return the value was kept for
20: astore_2
21: aload_1
22: invokevirtual InputStream.close:()V   <- the compiler's cleanup — no `ifnull` here either
25: goto          34
28: astore_3
29: aload_2
30: aload_3
31: invokevirtual Throwable.addSuppressed:(Ljava/lang/Throwable;)V
34: aload_2
35: athrow
36: astore_1
37: iconst_m1
38: ireturn                               <- the source's `catch`, parameter in slot 1 again
Exception table:
   from    to  target type
      9    14      20   Class java/lang/Throwable   <- the header's own cleanup
     21    25      28   Class java/lang/Throwable   <- ... and the close's own self-protection
      0    18      36   Class java/io/IOException   <- the source's `catch` ...
     20    36      36   Class java/io/IOException   <- ... split in two, for the cleanup's code
```

## What the defect was

Two things, and the first is not the row union:

* the resource's own initialisation is a `new`, so javac **knows** it cannot be null and writes no
  null test at all — neither on the normal path (`14: aload_1; 15: close`) nor in the handler
  (`20: astore_2; 21: aload_1; 22: close; 25: goto`). `guard.rs`'s `close_handler` read the checked
  shape only (`astore p; aload r; ifnull L`), so the `twr@1` rule refused the member at BCI 20 with
  `jre_guard_handler` — *"the handler's own instruction sequence is not the one this rule proves"* —
  before any row question was asked;
* the statement's rows in that one block are the **union** of two: the compiler's cleanup row begins
  at BCI 9, the source's clause row at BCI 0, and `catches()` asked for one start. So neither the
  guarded rule nor the typed `catch` read the shape either, and the member was quoted whole.

## What the tree reads now

`Combo.read` is the acceptance of P3 2.11: the four rows above are **one** statement, presented as

```java
try (java.io.ByteArrayInputStream local1 = new java.io.ByteArrayInputStream(arg0)) {
    int local2 = local1.read();
    return local2;
} catch (java.io.IOException local1) {
    return -1;
}
```

The two `IOException` rows are the clause javac **split** around the `iload_2; ireturn` that cannot
raise: the guard reads them as one clause ([`split_whole_construct`], `region/guard/mod.rs`) when
they name one class, reach one handler, the first begins no later than the resource's
initialisation, the last ends at the cleanup's rethrow and every instruction between that may
throw lies in one of them. The clause's rows join the statement's own before the cleanup blocks are
audited, so the cleanup's exception edges into the user's handler are explained; and every clause
row must come **after** the statement's own rows in the table (the JVM dispatches in table order —
a clause row ahead of the synthetic ones would hand the body's exception past the close).

## The shape family: `Shapes`, `Refused`, `Throwing`, `ShapesMain`

`Shapes.java`, `Refused.java`, `Throwing.java` and `ShapesMain.java` compile with the same compiler
and flags:

```text
javac --release 8 -g:none -d v8 Shapes.java Refused.java Throwing.java ShapesMain.java
```

| file | bytes | SHA-256 |
| --- | --- | --- |
| `v8/Shapes.class` | 1322 | `ff6ee1a498f630b8732cf21766d6e56acbe2725d0024c9260447e1d24b880a5d` |
| `v8/Refused.class` | 1262 | `b8744f34c700c8413048410323607d20568ae9dca229e1bee4693b0fcdfefc69` |
| `v8/Throwing.class` | 461 | `e816fa64a3e2de5e1542286b505da673115f1cbfee122ac34bfb67be9a992225` |
| `v8/ShapesMain.class` | 1331 | `4879945c799b1427b93c8e911a5f9f5f804081bf3a2fb92aeba829907b9bd520` |

`Throwing` is an `InputStream` whose `read` and `close` raise on demand; `ShapesMain` drives both
classes over every path the clause's dispatch states. `Shapes` holds the presented shapes and
`Refused` the refused ones, in a class of its own so the presented class recompiles whole: a refused
member is an explanation, not source.

| class.member | shape | recovery |
| --- | --- | --- |
| `Shapes.readReturning` | `return` body, split clause rows (Combo's shape, with `new`) | presented |
| `Shapes.readSuppressed` | `return` body, resource from a parameter (no null test), clause body `return suppressed(e)` | presented |
| `Shapes.voidBody` | `void` body, one whole-span clause row, void clause body | presented |
| `Shapes.fallThrough` | clause body of ordinary statements that returns; code after the statement | presented |
| `Refused.twoClauses` | two `catch` clauses (two handlers) | refused, explanation only |
| `Refused.multiCatch` | `catch (IOException \| RuntimeException e)` | refused, explanation only |
| `Refused.catchFinally` | a clause and a `finally` | refused, explanation only |
| `Refused.branchedClause` | a clause body with an `if` | refused, explanation only |

A resource statement that does **not** begin its block — a statement fused into the same block
before it — keeps its refusal with or without a clause (`jre_guard_span`); that lead is not this
slice's, and the shifted variant below ends its own block with an `if`.

Under `java -Xverify:all -cp v8 ShapesMain` the original prints

```text
65
npe
0
0
1
-1
42
42
-2
-1
-1
-1:-3
-1
-2
```

in order: the normal value; the resource's `new ByteArrayInputStream(null)` raising `NPE`, which the
`IOException` clause does **not** catch; the body's `IOException` caught with nothing suppressed;
the normal path's `close()` exception caught with nothing suppressed; body and `close()` both
raising — the primary is caught and the close's exception is its one suppressed exception; the void
body and the falling-through clause on the clean and the raising path; then the four refused shapes,
which run all the same (it is the recovery that refuses them). `tests/p3_twr_catch.rs` recompiles
the recovered `Shapes` and `Combo` under `javac --release 8` and requires the recovered `ShapesMain`
to print the same lines, for the committed bytes and for renamed, re-valued and shifted variants.
