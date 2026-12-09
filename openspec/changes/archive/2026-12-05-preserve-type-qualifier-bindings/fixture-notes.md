# Qualifier binding fixtures

`tests/fixtures/p3-type-qualifier/` carries one permanent Java 8 input, `v8/TypeQualifierProbe.class`. The two owner classes, `ShadowOther` and `TypeQualifierRunner` are source-only. The probe has six Code attributes, is 479 bytes and has SHA-256 `0b8257791ce1d3544a42e5df31cfe8b9eee9ea5804b59c678caffb41f416634a`. The root agent regenerated the frozen bytes with `javac --release 8 -g:none`. The permanent class is recorded in `tests/fixtures/corpus-fingerprint.json`.

The public Engine tests exercise two external default-package owners, `arg0` and `arg0_2`, a same-class call control and static reads and writes. The frozen constant pool has `Class` entries `#14` and `#19` for the two owners. The control method `ownPick(int)` has only `iload_0`, `bipush 50`, `iadd` and `ireturn`, and its parameter remains `arg0`. The JVM comparison recompiles the complete recovered text and exercises eight paths. The independent original run under `java -Xverify:all` produced these lines. [Public Engine tests](../../../../tests/p3_type_qualifier.rs)

```
null:own:51:3:7:null
null:invoke:32:3:7:null
null:read:10:3:7:null
null:write:done:9:10:null
object:own:51:3:7:70
object:invoke:32:3:7:70
object:read:10:3:7:70
object:write:done:9:10:70
```

The [historical defect analysis](../../../evidence/java-syntax-2026-09-22/type-name-shadowing/analysis.md) records default-package wrong targets and the `java` debug parameter that hid the `java.lang.Math` path. The [current execution record](verification-fields.md) covers those shapes and the three source spellings involving `$`. The dynamic Java inputs are generated in temporary directories. Class member shadowing and method-reference qualifiers have separate proof requirements.
