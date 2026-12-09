# Rewrites of `BooleanMergeControls.positive`

Each class is the frozen `../recovered-inputs/evidence/java-syntax-2026-09-25/instanceof-boolean-merge/BooleanMergeControls.class` (SHA-256 `f521c433…e5e682b`) with only the `Code` attribute of `positive(Ljava/lang/Object;)Z` replaced; the constant pool, the class name, `negative`, `value` and `calls` are byte for byte the frozen ones. Each file keeps the internal name `BooleanMergeControls`, so a test loads one per isolated classpath.

| File | `positive` body | Breaks |
| --- | --- | --- |
| `BooleanMergeControls-non01.class` | the frozen body with `iconst_1`/`iconst_0` changed to `iconst_2`/`iconst_3` | exact 0/1 arms (same bytes as the non-0/1 class recorded in the change's root verification, SHA-256 `ecde1367…59cdf`) |
| `BooleanMergeControls-extra-consumer.class` | the frozen body with `15: dup; 16: putstatic calls` inserted before `ireturn`, `max_stack` 2 | the merged value has a second consumer |
| `BooleanMergeControls-open-entry.class` | `0: getstatic calls; 3: ifne 20; 6..13: aload_0/invokestatic value/instanceof/ifeq 27; 16: iconst_1; 17: goto 28; 20: iconst_5; 21: putstatic calls; 24: goto 27; 27: iconst_0; 28: ireturn`; frames `same@20`, `same@27`, `int` on stack `@28` | the false arm at 27 has a predecessor (the `ifne` path, which also stores an independent value) outside the test diamond |

`expected-*.txt` is `java -Xverify:all` output of `../Runner.java` for `positive=0 positive=5` (the number is the initial `calls`); the fourth line of each group is the resulting `calls`.
