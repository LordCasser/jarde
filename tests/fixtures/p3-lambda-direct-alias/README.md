# P3 fixture: plain direct call to the synthetic lambda donor

`v8/probe3/Owner.class` is a patched real javac sample in which one ordinary method
`invokestatic`s the **same** `private static synthetic int lambda$build$0(II)I` that the class's
`invokedynamic` site uses as its LambdaMetafactory implementation handle. The class also keeps a
really-called non-synthetic overload of that name with another descriptor, and calls a same-name
same-descriptor method of another owner. It is the positive/control input for the "alias the helper
declaration and every proved direct call of the same physical target" rule (P06 of
`present-proved-java-structure` 5.2); read by `tests/p3_lambda_direct_alias.rs`.

| file | role |
| --- | --- |
| `Owner.java` `Other.java` `Op.java` | sources; `Owner.java` still names the placeholder `directTarget` that the patch retargets |
| `Driver.java` | observer only; **not** part of `v8/` and not needed by any test |
| `tools/patch_class.py` | dependency-free constant-pool / method-table patcher |
| `run.sh` | rebuild in a `mktemp` dir, patch, prove attribution from `javap`, compare with `v8/`, run |
| `v8/probe3/*.class` | frozen patched classes, the only bytes a test should `include_bytes!` |

## Build

Compiler: javac 23.0.1 (`/usr/bin/javac`), `--release 8 -g` (so the donor's slots are named
`captured` / `value`). javac prints its three `源值 8 已过时` option warnings and exits 0. Steps
(exactly what `run.sh` does):

1. `javac --release 8 -g` the three sources, then `Driver.java` against them.
2. javac itself emits `private static synthetic int lambda$build$0(II)I` (flags `0x100a`) for the
   lambda in `build`, and accepts the hand-written non-synthetic `static long lambda$build$0(JJ)J`
   without renaming the donor (probed before freezing). `Other.lambda$build$0(II)I` is an ordinary
   `public static` method of a different owner.
3. `Owner.direct` is written as `return directTarget(captured, value);` against a private static
   placeholder of the same descriptor. The patcher then
   - finds the **unique** Methodref `probe3/Owner.directTarget(II)I` (#17) by parsed owner+name+descriptor,
     appends UTF8 `lambda$build$0` (#111) and points that Methodref's NameAndType name index at it;
   - drops the placeholder's `method_info` (`methods_count` 8 -> 7). No instruction, `Code`,
     `StackMapTable` or line-number byte is touched; the orphaned UTF8 `directTarget` stays as an
     unreferenced constant-pool entry.
4. `expect-use-in-method` is only a candidate locator: it lists every Methodref that resolves to
   the target (#17 and the bootstrap handle's #97) and requires the `b8 <idx>` byte pattern to
   occur once. `run.sh` then proves instruction attribution from `javap -c` output instead of a
   byte scan.

Rebuild output is byte-identical to `v8/` (`run.sh` fails otherwise).

## Physical targets (javap, class-file 52.0)

| item | value |
| --- | --- |
| donor | `probe3.Owner.private static synthetic int lambda$build$0(II)I`, flags `0x100a` |
| indy site | `static probe3.Op build(int)` BCI 1: `invokedynamic #7, 0 // InvokeDynamic #0:apply:(I)Lprobe3/Op;` |
| indy impl handle | `BootstrapMethods[0]` argument `#96 REF_invokeStatic probe3/Owner.lambda$build$0:(II)I` (Methodref #97) |
| **verifier-valid direct call** | `static int direct(int, int)` BCI 10: `invokestatic #17 // Method lambda$build$0:(II)I` |
| negative control A: same name, other descriptor, non-synthetic | `static long lambda$build$0(JJ)J` flags `0x8`; called by `callOverload()` BCI 6 `invokestatic #39` |
| negative control B: other owner, same name+descriptor | `probe3/Other.public static int lambda$build$0(II)I` flags `0x9`; called by `callOther()` BCI 13 `invokestatic #45` |

The direct call (#17) and the bootstrap handle (#97) are two distinct `CONSTANT_Methodref` entries
with distinct `NameAndType`s (#18 / #47) that resolve to the same owner+name+descriptor. A rename of
the donor declaration must rewrite both and must leave #39 and #45 alone.

| frozen class | bytes | SHA-256 |
| --- | --- | --- |
| `v8/probe3/Owner.class` | 1999 | `d3a73ec50ae48dc6c17f5a5d1b3ec190bf761484f2f8f77823a7d6fc7669d565` |
| `v8/probe3/Other.class` | 380 | `418f1d77172846a87c53e9fe3590b576feb77b709a66088121cb16ee48d14ce7` |
| `v8/probe3/Op.class` | 115 | `289a2088ef021219b03c40f602236fbc5539627e088678594618b67de4daa10c` |

## Behaviour baseline (`java -Xverify:all -cp classes probe3.Driver`, JDK 23.0.1)

```text
created bodyCalls=0 events=[capture]
direct result=14 bodyCalls=1 events=[capture, start:10:4]
overload result=7 bodyCalls=1 events=[capture, start:10:4, overload]
other result=1003 bodyCalls=1 events=[capture, start:10:4, overload, other]
sam result=14 bodyCalls=2 events=[capture, start:10:4, overload, other, start:10:4]
OK
```

`direct(10,4)` executes the donor (counter 0 -> 1, event `start:10:4`, result 14) exactly as the
SAM call does later; the overload (7) and the other owner (1003) are distinguishable and do not
touch the donor. If the patch ever failed to take effect the placeholder returns -1 and logs
`placeholder-must-not-run`; the Driver aborts on the first line (observed while developing).
