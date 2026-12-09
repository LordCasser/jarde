# Java 17 record canonical-constructor evidence

`Counter.class` and `Tick.class` are the JV-C取证 samples, copied byte-for-byte from
`/tmp/jarde-jv-c-records/classes/probe6` (javac 23.0.1 `--release 17 -g`); the `.java` files are their
exact sources.

| Class | sha256 | Canonical constructor |
|---|---|---|
| `Counter.class` | `d629d92d139b9924d5b6a562e4c75ef1035c8cf9577f8669f79873552ce429dc` | javac default: `aload_0; invokespecial Record.<init>()V;` then `aload_0; iload_1; putfield count`, `aload_0; lload_2; putfield elapsed`, `return` |
| `Tick.class` | `432c707ba1d4cf130d241f4b492c11a805c63bbea7dcf605dbdc5662cf68af44` | compact constructor: `getstatic constructions; iconst_1; iadd; putstatic constructions` between the super call and the field writes |
| `Tock.class` | `4abcc148361b1c67b2c05fa22ec40288528edbe4e71492d3b516867ab9df7143` | default canonical constructor, but `count()` has a side effect: `getstatic reads; iconst_1; iadd; putstatic reads` before `aload_0; getfield count; ireturn` |

`Tock.class` was compiled here with the same `javac 23.0.1 --release 17 -g` from `Tock.java`.

`crates/jarde-java/tests/java17_records.rs` reads them through the ordinary reader path
(`class_facts` → `modern_facts` → `method_code_facts`) and derives the mutated counterexamples in
memory from the decoded instruction spans, so no patched class file is stored here.

`Hum.class` (`7e39df57715f0e41f703fdf38dbd8618b3892b0a01ba8888bfc39230c8a2a6ca`, same javac, `Hum.java`) overrides
`toString` with a constant body; the three `ObjectMethods` indy proofs refuse it.
