# Latch-test array reads

`LatchTestArrayReads.java` and `LatchTestArrayReadRefusals.java` are a small Java 8 source
fixture for P3 2b.6.

`LatchTestArrayReads` holds the four accepted shapes: `sumChars` writes the body and the test in
one block, so the block is its own latch; `lengthBound` and `elementTest` split the body's last
statement from a latch whose test reads `values.length` and `chars[i]`; `ranOnceThenLength` writes
a statement into the body before the test's length read, so a run that hoisted the read would lose
that statement's output.

`LatchTestArrayReadRefusals` holds the shapes the same rule still refuses: a latch test that
stores into a parameter, and one that stores into a field. Both stores come from an array read the
test itself consumes, so the read is admitted while the store has no place inside the condition
expression.

Compiled with `javac 23.0.1`:

```sh
javac --release 8 -g:none -d tests/fixtures/p3-latch-test-array-reads/v8 \
    tests/fixtures/p3-latch-test-array-reads/LatchTestArrayReads.java \
    tests/fixtures/p3-latch-test-array-reads/LatchTestArrayReadRefusals.java
```

The committed class digests and sizes are

```
998d61f3991ba6f1ebcb5f469232648a06366df3a604fbd14449157c3a26f03d  LatchTestArrayReads.class (623 bytes)
81dc569c79a59771d1282f4f418289d8db83273f958a449249fea73bf408b07a  LatchTestArrayReadRefusals.class (379 bytes)
```

The test's JDK leg recompiles the recovered whole-class text with `javac --release 8` and runs it
beside the committed class through one probe (`java -Xverify:all`), as the recompile-and-run
helpers of `tests/recover_indy_string_concat.rs` and `tests/assert_statement_sugar.rs` do.
