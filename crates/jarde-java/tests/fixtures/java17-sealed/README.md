# Java 17 sealed-base evidence

`Base.class` (`60d8877c…fcf3e3`) and `Open.class` (`3e0da724…3afb`) are the JV-C `sealed` oracle
samples (javac 23.0.1 `--release 17 -g`, sources beside them): `public sealed class Base permits Alpha, Beta`
and `public sealed class Open permits Leaf`. `Nest$Inner.class` (`41e61502…36874`) is a `static sealed`
member class compiled the same way (`Nest.java`), the nested counterexample. There is no `ACC_SEALED`
flag: the attribute alone states `sealed`.

`crates/jarde-java/tests/java17_sealed_base.rs` proves the base side through the ordinary reader path
(`PreparedClass` → `modern_facts` → `attribute_facts`); subclass binding and `final`/`non-sealed` are
later proofs.

`Alpha`/`Beta` (`public final` direct children of `Base`), `Leaf` (`public non-sealed`, child of `Open`)
and `Deep` (`public final`, child of `Leaf`, not of a sealed base) are the same oracle's child samples,
used by `prove_sealed_child`.
