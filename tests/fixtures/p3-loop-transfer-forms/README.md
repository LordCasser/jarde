# Loop transfer forms

`LoopTransfers.java` is a small Java 8 source fixture for P3 3.1. It holds one method per loop
transfer whose control flow crosses the loop's own edge, so a presentation is judged on where each
transfer lands rather than on a single shape:

* `inside` — a `switch` in the loop body with the latch (`arg0 = arg0 - 1`) written after it, still
  inside the loop, and one `return` at the end.
* `caught` — a `try`/`catch` in the loop body with the latch after the handler. The divisor is
  `arg0 - 3`, not `arg0`: `arg0` is decremented towards zero only while it is positive, so
  `24 / arg0` can never divide by zero and the handler would be unreachable. `arg0 == 3` is where
  the division throws and the catch arm runs.
* `out` — `case 1` leaves the loop by its label (`break loop`), while the `default` arm carries the
  latch and rejoins the head (`continue`), so the `switch` is not where an iteration ends.
* `stop` — a plain `break` of this loop only, in the `then` arm of a test that stays a test; the
  latch is the `else` arm and is never folded into an `&&` condition.
* `skip` — `if (a[i] > 0) continue;` is compiled as a branch back to the loop head, which the
  presentation writes as an empty `then` and an `else` holding the accumulation and the increment.
  Because that `continue` is taken before the only `i++`, an array whose first element is positive
  never terminates; the run in `tests/p3_loop_transfer_forms.rs` therefore drives `skip` only on the
  inputs the source finishes (zero, negative, empty and `null`) and pins the positive arm as text.
* `nestedBreak` — the inner loop's own `break`; the outer counted `for` is untouched.

`main` prints the six methods' answers on `arg0 = 7, 5, 3, 1, 0` (`arg0 == 3` is `caught`'s
throwing input), `skip` on `{0}`, `{-1, -2}`, `{0, 0}` and an empty array, and `nestedBreak` on `3`
and `0`. One line per value, no string concatenation, so the presentation of `main` itself is
exercised instead of being hidden behind a probe. With an argument it calls `skip(null)` and
nothing else.

Compiled with `javac 23.0.1`:

```sh
javac --release 8 -g:none -d tests/fixtures/p3-loop-transfer-forms/v8 \
    tests/fixtures/p3-loop-transfer-forms/LoopTransfers.java
```

The committed class digest and size are

```
8f52a2e4d6b342ff4013bac8974deea720fa52423aa89162789851ea87c96b5c  LoopTransfers.class (1268 bytes)
```

The test's JDK leg recompiles the recovered whole-class text with `javac --release 8` and runs it
beside the committed class through the class's own `main` (`java -Xverify:all`), comparing the
output line by line — once without an argument, and once with one, where both sides must fail
inside `skip` at the first read of `a.length`.

A second JDK leg compiles the same six shapes under other names (`ShiftedForms` with `within`,
`handled`, `depart`, `halt`, `hop`, `innerExit`), other constants (`arg0 % 4`, `30 / (arg0 - 2)`,
`arg0 == 4`, `a[i] > 2`, `j >= i`) and a leading `pad` statement in every body that shifts every
offset, then runs that class's own `main` against its recovery. It exists so the assertions above
are shown to hold on the structure rather than on this fixture's names and numbers.

## Fused named-try lead

`AlignedLedger.java` is the frozen public Engine regression for source attribution of the range-end
`goto`. Its local `adjusted` assignment compiles before the protected expression but shares that
expression and the range-end `goto` in one original raw block. The test checks the lead's source
span ends before `try`, the goto is derived from the try statement, and all instructions are mapped.

Compile the fixture with:

```sh
javac --release 8 -g:none -d tests/fixtures/p3-loop-transfer-forms \\
    tests/fixtures/p3-loop-transfer-forms/AlignedLedger.java
```

The committed `AlignedLedger.class` is the resulting Java 8 class file.
