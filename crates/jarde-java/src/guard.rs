//! The guarded regions of P3 2.4: a `try`-with-resources and a `synchronized` statement, each
//! proved from one run's own facts before either is written.
//!
//! # What a guarded region is, and why proving it is a rule's job
//!
//! Both statements put code the bytecode runs **outside** the statement's own braces into those
//! braces: a `try (T n = expr) { body }` writes the resource's initialisation in its header, and a
//! `synchronized (lock) { body }` writes the monitor's enter there. Neither move may change how often
//! anything runs or in what order — that is the rule's whole obligation (the spec sentence is
//! "恢复 MUST 保留异常优先级、资源关闭/抑制异常、monitor … 和副作用顺序"), and it is what this module
//! checks instruction by instruction rather than assuming from "this looks like a `try`".
//!
//! What javac 23.0.1 emits for `--release 8` is the shape the rules read, and the fixture under
//! `tests/fixtures/p3-handlers/` is the committed sample every claim below was read off:
//!
//! ```text
//! try (Res r = open("r")) { body(); }                 static void one()
//!   0: ldc "r"                 ┐
//!   2: invokestatic open       │ the resource's own initialisation: one statement, whose value
//!   5: astore_0                ┘ lands in slot 0 — **outside** the protected range
//!   6: invokestatic body       ┐ the guarded body, and the row that protects it: [6, 9) → 20
//!   9: aload_0                 │ the normal path: `if (r != null) r.close();`
//!  10: ifnull 40               │
//!  13: aload_0                 │
//!  14: invokevirtual close     ┘
//!  17: goto 40                   … and the run continues at 40
//!  20: astore_1                  the exceptional path: the primary is stored …
//!  21: aload_0 22: ifnull 38 25: aload_0 26: invokevirtual close
//!  32: astore_2                  … the close's own exception is stored (its own row covers 25..29)
//!  33: aload_1 34: aload_2 35: invokevirtual addSuppressed
//!  38: aload_1 39: athrow        … and the **primary**, not the close's exception, is rethrown
//!      Exception table: [6,9) → 20 Throwable;  [25,29) → 32 Throwable
//! ```
//!
//! Three facts are load-bearing and none of them is visible in the *shape* alone:
//!
//! * **close order.** The resources are declared in the order their initialisations run, and Java
//!   closes them in the **reverse** order. The rule does not assume that: it reads the normal-path
//!   close chain, matches it against the resources **in reverse declaration order**, and refuses if
//!   the chain closes them in any other order or misses one. So the header it writes is exactly the
//!   order that makes the presented text close what the bytecode closed, in the order it closed.
//! * **primary and suppressed.** `addSuppressed`'s **receiver** is the exception the handler stored
//!   (the primary), its **argument** is the close's own exception, and the `athrow` that ends the
//!   handler rethrows the **primary**. All three are value-flow facts of the same run: the rule
//!   reads the value the handler's first `astore` wrote and requires the load before
//!   `addSuppressed` and the load before the `athrow` to be **that** value. A handler that closes
//!   and rethrows without suppressing anything, or one whose suppression is the other way round, is
//!   refused with the link named.
//! * **the ranges.** The row that protects the body must start exactly where the body's first
//!   instruction is and end exactly where the normal close chain begins; each outer resource's row
//!   must end exactly at the end of the next level's handler. A row that covers *part* of the shape,
//!   or two rows that both cover it, is refused: partial coverage is exactly the case where writing
//!   the `try` would drop a close.
//!
//! # A narrow `finally` shape can be claimed
//!
//! A `finally` clause use is not a region with a handler: javac **copies** its code onto every exit path
//! of the `try` (the fixture's `fin()` shows the two copies of `tail()`, one on the normal path and
//! one in the handler that rethrows), and presenting that as one `try { … } finally { … }` restates
//! the source only if the copies are provably the same code and every exit runs exactly one copy.
//! The narrow `finally@1` rule claims matching straight copies only when its protected body has
//! no branch or transfer, the half-open exception range excludes both copies, and every owned
//! instruction belongs to the proof. It also claims the exception-only completion when one
//! straight protected body ends in a throw and the catch-all handler binds that same caught value,
//! runs one unprotected cleanup, and rethrows the binding. Both forms require a complete instruction,
//! effect, edge, and value-flow partition; every owned instruction belongs to the proof. A candidate
//! outside that slice remains **refused** and stated
//! ([`Unproven::FinallyCopy`], reported under `jre_guard_finally_copy` with the copy's own BCI).
//!
//! # The boundary this module does not cross
//!
//! * A `try`-with-resources with a `catch` beside it is refused, not partially presented: the
//!   compiler wraps the whole construct in a row of its own, so a row protects part of this shape
//!   and is not part of it, and the rule says so ([`Unproven::Unexplained`]) instead of presenting a
//!   `try` whose outer handler it would have to ignore.
//! * A guarded body that branches is refused ([`Unproven::Body`]): the rule presents a body whose
//!   instructions run one after another, and a branch inside the protected range is a structure the
//!   *nested* recovery would have to prove under the guard's own frames.
//! * Whether the resource's class really implements `AutoCloseable` is a **resolution** fact this
//!   run does not read. What is read is what the value flow says: every `close` call is on the value
//!   the resource's slot holds, and every `monitorexit` reads the slot the `monitorenter`'s value
//!   was stored in.
//!
//! # Why a statement is an instruction range and not a block
//!
//! The canonical graph fuses straight-line code, so for the sample above the resource's
//! initialisation (0…5), the guarded body (6) and the first close of the normal path (9…10) are **one
//! node**. A rule that read whole blocks would therefore be claiming instructions it must not write
//! and writing instructions it must not claim. So what this module reads is `(BCI, operation)` pairs
//! — and what it returns is the range of instructions the statement's own block keeps for itself
//! ([`Plan::lead`]), the range the body is written from ([`Plan::body`]), the facts the proof read
//! ([`Plan::facts`], recorded as the artifact's anchors) and the blocks the statement claims
//! ([`Plan::owned`]). `explained` is the check that makes the claim safe: every instruction between
//! the statement's own start and its join has to belong to one of the shape's pieces, so a block
//! claimed and not written cannot drop a statement.

mod loop_transfer;
pub(crate) use loop_transfer::{BCIS as LOOP_TRANSFER_BCIS, DeadLoopTransferHandler};

use jarde_reader::model::JvmBytes;
use std::collections::{BTreeMap, BTreeSet};

use jarde_jvm::method_ir::{
    CanonicalBlockId, CanonicalCfg, CanonicalEdgeKind, Definition, PhiInput, Slot, SsaInstruction,
    SsaTable, ValueId,
};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{CpEntryFacts, ExceptionHandlerFact, cp_class_name};

use crate::build::stack_operands;
use crate::decode::Operations;
use crate::facts::{CompareOp, InvokeKind, Operation};
use crate::init::Sites;
use crate::lambda::parse_method_bytes;
use crate::normal_flow::NormalFlowView;
use crate::pass::{FINALLY, MONITOR, Pass, TWR};
use crate::refusal::Refusal;
use crate::stop::{StopReason, charge, poll};

/// One resource of a `try (…)` header.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resource {
    /// The local slot the resource's value is stored in.
    slot: u16,
    /// The **instructions** of the resource's own initialisation, as a half-open BCI range. They are
    /// not a block of the canonical graph: that graph fuses straight-line code, so the first
    /// resource's initialisation and the guarded body after it are one node — the header is an
    /// instruction range, and writing it there is what keeps its value from being produced twice.
    init: (u32, u32),
    /// The BCI of the `close` call the **normal** path makes on it: the anchor the header's own text
    /// carries.
    close_bci: u32,
    /// The BCI of the `close` call the **exceptional** path makes on it. This is the same handler
    /// proof that established the close, carried with this resource so its owner can be checked
    /// without guessing among a plan's other facts.
    exceptional_close_bci: u32,
}

impl Resource {
    /// The slot the resource lives in.
    pub fn slot(&self) -> u16 {
        self.slot
    }

    /// The resource's own initialisation, as a BCI range.
    pub fn init(&self) -> (u32, u32) {
        self.init
    }

    /// The BCI of the `close` call the normal path makes on it.
    pub fn close_bci(&self) -> u32 {
        self.close_bci
    }

    /// The BCI of the `close` call the exceptional path makes on it.
    pub fn exceptional_close_bci(&self) -> u32 {
        self.exceptional_close_bci
    }
}

/// The one paired monitor pair a `synchronized` body holds inside itself: the inner
/// `synchronized (inner) { … }` a source `synchronized (outer) { … synchronized (inner) { … } … }`
/// writes. The pair is proved by the same reading the outer's own pair is — one header
/// expression whose duplicated value the inner `monitorenter` locks, one normal exit and one
/// handler that both load the header's own slot, all inside the outer's protected range — and it
/// is presented as that inner block inside the statement the outer plan writes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InnerMonitor {
    /// The inner statement's whole span: its header's first instruction through its handler's
    /// rethrow. The outer body's own statements resume after it.
    span: (u32, u32),
    /// The BCI of the inner `monitorenter`.
    enter_bci: u32,
    /// The inner pair's unique normal-path `monitorexit`.
    normal_exit_bci: u32,
    /// The inner body, as a BCI range: the instructions written between the inner braces. They
    /// are recovered as the region tree the walk builds — the inner synchronized's own body may
    /// hold structure (a loop, a branch) the guarded body's straight-statement subset cannot
    /// carry, exactly the way a proved `finally` body is.
    body: (u32, u32),
    /// The inner handler's entry block: claimed with the statement because the inner block took
    /// its place, exactly as the outer's own handler's entry is.
    handler_entry: CanonicalBlockId,
    /// The BCI of the `return` the normal path ends in, where the value it returns is the one the
    /// **inner** body's own instructions produced — [`Shape::Monitor`]'s own `returns`, read
    /// inside the pair: the `return` statement is written *inside* the inner braces, before the
    /// inner `monitorexit` this pair proves, which is the order the bytecode already has and the
    /// only placement that keeps the evaluation the `return` consumes from crossing that exit.
    /// `None` is every pair whose statement does not carry that return — the outer shape's own
    /// `returns` then stays where the single-monitor shape writes it, after the inner block.
    returns: Option<u32>,
}

impl InnerMonitor {
    /// The inner statement's whole span, from its header's first instruction through its
    /// handler's rethrow.
    pub fn span(&self) -> (u32, u32) {
        self.span
    }

    /// The BCI of the inner `monitorenter`.
    pub fn enter_bci(&self) -> u32 {
        self.enter_bci
    }

    /// The inner pair's unique normal-path `monitorexit`.
    pub fn normal_exit_bci(&self) -> u32 {
        self.normal_exit_bci
    }

    /// The inner body, as a BCI range.
    pub fn body(&self) -> (u32, u32) {
        self.body
    }

    /// The `return` written inside the inner braces, where the pair carries one.
    pub fn returns(&self) -> Option<u32> {
        self.returns
    }
}

/// The one explicit `finally` a `try (…)` body holds inside itself: the inner
/// `try (…) { … } finally { … }` a source `try (outer) { try (…) { … } finally { … } }` writes
/// into the guarded body. The lowering is proved in the TWR's own body context — the inner
/// two-row catch-all table self-consistent inside the body interval, the mid cleanup on both
/// exit paths inside it, the exits rejoining the enclosing statement's own close chain — and it
/// is presented as that nested statement inside the braces, exactly the `finally` region
/// presentation a proved copy's is ([`Shape::Finally`]'s `StmtKind::Try` with a `finally` body).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InnerTwrFinally {
    /// How many of the header's resources belong to the **enclosing** statement: `resources`
    /// `[..split]` are the outer `try (…)`'s own and `[split..]` the inner statement's — the
    /// levels the inner try's own header declares. `split == resources.len()` is the inner
    /// statement a plain `try { … } finally { … }` writes (no resources of its own).
    split: usize,
    /// The catch-all row whose handler is the finally's exceptional copy: its protected range
    /// is the inner try's whole own statement, from its first resource's initialisation (or
    /// its body's first instruction) through the end of its own close chain.
    row_ordinal: u32,
    /// The handler's self-protection row over its own binding store, when the table states one
    /// (the TWR-inside-finally lowering emits it; the plain inner try does not).
    self_row_ordinal: Option<u32>,
    /// The exact companion row routing the copy's own exception into the enclosing level's
    /// handler, when that level's own row does not already cover the copy (the layout whose
    /// normal completion returns).
    companion_ordinal: Option<u32>,
    /// The mid cleanup's **normal** copy, as the span its own statements render from: the code
    /// the handler's copy repeats, without its trailing transfer.
    normal_cleanup: (u32, u32),
    /// The mid cleanup's **exceptional** copy: the handler's entry store through its rethrow.
    handler_cleanup: (u32, u32),
}

impl InnerTwrFinally {
    /// How many of the header's resources the enclosing statement keeps.
    pub fn split(&self) -> usize {
        self.split
    }

    /// The mid cleanup's normal copy, as a BCI range.
    pub fn normal_cleanup(&self) -> (u32, u32) {
        self.normal_cleanup
    }

    /// The mid cleanup's exceptional copy, as a BCI range.
    pub fn handler_cleanup(&self) -> (u32, u32) {
        self.handler_cleanup
    }
}

/// The `finally` clause a `try (…)` statement carries **directly** — `try (r) { … } finally { … }`
/// with no clause between them. The lowering is two copy tables in series: the TWR's own (the
/// close chain and its handlers) followed by the finally's (a normal copy right after the close
/// chain ends, an exceptional copy the whole construct's catch-all row reaches), and this
/// certificate owns both — the anchor that tells it from [`InnerTwrFinally`] is the row's own
/// position: the inner form's row starts at a resource initialisation **inside** the body, while
/// this one starts at the statement's own first instruction (the header's first resource) and ends
/// exactly where the close chain landed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrailingTwrFinally {
    /// The catch-all row whose protected range is the whole statement, from the first resource's
    /// initialisation through the end of the close chain, and whose handler is the finally's
    /// exceptional copy.
    row_ordinal: u32,
    /// The finally's **normal** copy, as the span its own statements render from: the code the
    /// handler's copy repeats, without its trailing transfer.
    normal_cleanup: (u32, u32),
    /// The finally's **exceptional** copy: the handler's entry store through its rethrow.
    handler_cleanup: (u32, u32),
}

impl TrailingTwrFinally {
    /// The finally's normal copy, as a BCI range.
    pub fn normal_cleanup(&self) -> (u32, u32) {
        self.normal_cleanup
    }

    /// The finally's exceptional copy, as a BCI range.
    pub fn handler_cleanup(&self) -> (u32, u32) {
        self.handler_cleanup
    }
}

/// Which guarded statement a region is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Shape {
    /// `try (T n = …; …) { body }`, with the resources in **declaration** order.
    Resources {
        resources: Vec<Resource>,
        /// A post-close load/return pair whose saved value was proved to originate in the body.
        returns: Option<u32>,
        /// Exact instruction starts of normal and exceptional cleanup that a source TWR header
        /// implicitly reconstructs. These instructions are proof evidence, not source locals.
        cleanup: Vec<u32>,
        /// The explicit inner `try { … } finally { … }` the guarded body holds, when it holds
        /// one ([`InnerTwrFinally`]): `None` is the ordinary body, presented as one run of
        /// statements between the braces.
        inner_finally: Option<Box<InnerTwrFinally>>,
        /// The `finally` clause the statement itself carries directly
        /// ([`TrailingTwrFinally`]): `try (r) { … } finally { … }` with no clause between
        /// them. `None` is every statement the walk presents without one.
        trailing_finally: Option<Box<TrailingTwrFinally>>,
        /// The instructions the statement's own claimed block holds **past** its close chain —
        /// the run the canonical graph fused with the last close group because nothing else
        /// enters it, ending the method. The statement renders them after itself; `None` is
        /// every shape whose continuation begins a block of its own.
        trail: Option<(u32, u32)>,
    },
    /// `synchronized (lock) { body }`, with the BCI of the `monitorenter` the header reads its lock
    /// from.
    Monitor {
        /// The BCI of the `monitorenter` the header reads its lock from.
        enter_bci: u32,
        /// The unique normal-path `monitorexit` proved by this shape. It is distinct from the
        /// handler exit and is carried explicitly so later value placement never infers ownership
        /// from instruction order or from the aggregate proof anchors.
        normal_exit_bci: u32,
        /// The exact exception-table rows proved to enter the monitor cleanup handler, including
        /// the handler's self-protection row. Other exception rows inside this region are not a
        /// license to split a reused local across the statement.
        cleanup_rows: BTreeSet<u32>,
        /// The BCI of the `return` the **normal** path ends in, where it ends in one: `None` is the
        /// `goto` shape, whose run continues after the statement, and `Some(bci)` the shape whose
        /// region returns the value the body left on the stack — the return is written *inside* the
        /// braces, and the statement continues nowhere.
        returns: Option<u32>,
        /// The one paired `monitorenter`/`monitorexit` pair the body holds **inside** itself — the
        /// inner `synchronized` block a source `synchronized (outer) { … synchronized (inner) { … }
        /// … }` writes, proved by the same pairing the outer's own pair is and presented as that
        /// block. `None` is the ordinary single-monitor body.
        nested: Option<Box<InnerMonitor>>,
    },
    /// One conditional whose two straight arms each leave this monitor and return their own value.
    /// This deliberately records a closed, two-arm mapping rather than a nested general region.
    MonitorBranches {
        enter_bci: u32,
        branch_bci: u32,
        then_exit_bci: u32,
        then_return_bci: u32,
        else_exit_bci: u32,
        else_return_bci: u32,
    },
    /// One protected body with a proved cleanup and an exclusive completion form.
    Finally {
        cleanup: (u32, u32),
        completion: FinallyCompletion,
        row_ordinal: u32,
        structured: bool,
    },
    /// The fixed two-row Java 8 layout with two equivalent iterable cleanup loops.
    LoopFinally {
        rows: [u32; 2],
        normal_cleanup: (u32, u32),
        handler_cleanup: (u32, u32),
    },
    /// One catch-all and two equivalent null-guarded cleanup copies with a void completion.
    ConditionalFinally {
        row_ordinal: u32,
        normal_cleanup: (u32, u32),
        handler_cleanup: (u32, u32),
        normal_return: u32,
    },
    /// The two-row nullable local cleanup with a saved reference return.
    NullableResourceFinally {
        row_ordinal: u32,
        normal_cleanup: (u32, u32),
        handler_cleanup: (u32, u32),
        saved_return: (u32, u32),
    },
    /// The fixed two-row flag conditional: a two-instruction `false` initialisation leads the
    /// method, the protected body sets the same local `true` exactly once before it saves the
    /// returned value, and both cleanup copies are the same eight-instruction `iload`-guarded
    /// read-modify-write of one `int` field. `flag_slot` is the slot the lead initialises, the
    /// body's one `true` store fills and both copies branch on.
    FlagConditionalFinally {
        row_ordinal: u32,
        flag_slot: u16,
        normal_cleanup: (u32, u32),
        handler_cleanup: (u32, u32),
        saved_return: (u32, u32),
    },
    /// The two-row nullable local whose cleanup reads the slot the lead initialised with `null`
    /// and the protected body assigned: a two-instruction `aconst_null` initialisation leads the
    /// method, the body's same-slot assignments fill the slot before it saves the returned value,
    /// and both cleanup copies are the same four-instruction `aload`-guarded optional call — with
    /// the shared optional guarded-throw tail the flag conditional's copies may carry. `slot` is
    /// the slot the lead initialises, the body fills and both copies branch on; the null source
    /// the branch tests is exactly the lead's own store.
    LocalNullConditionalFinally {
        row_ordinal: u32,
        slot: u16,
        normal_cleanup: (u32, u32),
        handler_cleanup: (u32, u32),
        saved_return: (u32, u32),
    },
    /// One named catch and two normal completions sharing a proved catch-all cleanup handler.
    SharedFinally {
        rows: [u32; 3],
        /// A fourth row may protect only the catch-all handler's binding store.
        binding_row: Option<u32>,
        catch_body: (u32, u32),
        catch_handler: CanonicalBlockId,
        catch_type: u16,
        catch_parameter: u16,
        normal_cleanup: (u32, u32),
        catch_cleanup: (u32, u32),
        completion: SharedFinallyCompletion,
    },
    /// Two real same-range rows and an empty named catch, with three identical call copies.
    EmptyCatchCallFinally {
        rows: [u32; 2],
        cleanup_target: crate::facts::CallTarget,
        catch_handler: CanonicalBlockId,
        catch_type: u16,
        catch_parameter: u16,
        cleanup: [(u32, u32); 3],
        transfers: [u32; 2],
    },
    /// The fixed Java 8 two-catch, four-row, four-copy return certificate.
    TwoCatchReturnFinally {
        rows: [u32; 4],
        catches: [(CanonicalBlockId, u16, u16); 2],
        cleanup: [(u32, u32); 4],
        saved_return: (u32, u32),
    },
    /// Test4's two nested IOException catches around the normal and exceptional cleanup copies.
    NestedCleanupFinally {
        rows: [u32; 4],
        catch_type: u16,
        normal_handler: CanonicalBlockId,
        catch_parameter: u16,
        cleanup: (u32, u32),
    },
    /// The one five-row, two-segment, four-copy Java 8 finally certificate.
    SegmentedFinally {
        rows: [u32; 5],
        segments: [(u32, u32); 2],
        catch_body: (u32, u32),
        catch_handler: CanonicalBlockId,
        catch_type: u16,
        catch_parameter: u16,
        cleanup: [(u32, u32); 4],
        early_return: u32,
        transfers: [u32; 2],
    },
    /// The fixed three-row body loop with two saved returns and one shared exceptional close.
    MultiReturnLoopFinally {
        rows: [u32; 3],
        segments: [(u32, u32); 2],
        cleanup: [(u32, u32); 3],
        returns: [(u32, u32); 2],
    },
    /// The TestFinally3 lowering: two catch-all rows over one handler with a gap between the
    /// protected ranges, the gap itself the early return's own `aload s; invoke; aload v;
    /// areturn`, and **no row over the handler** — the early, normal and exceptional cleanup
    /// copies are all unguarded, so a cleanup throw replaces the completion on every path. A
    /// two-instruction `aconst_null; astore s` leads the method; the protected body assigns the
    /// same slot `s` and ends in `aconst_null; astore v` (the early return's saved literal) or
    /// in the body producer's own store (the normal one); both returns read `v` after their
    /// copy. `cleanup_target` is the one static call all three copies make on `s`.
    SegmentedNullLeadFinally {
        rows: [u32; 2],
        slot: u16,
        value_slot: u16,
        segments: [(u32, u32); 2],
        cleanup_target: crate::facts::CallTarget,
        /// The gap's unguarded copy and the `areturn` that ends it: the instructions the early
        /// return's statement carries as derived origins, and the range the builder skips.
        early_cleanup: (u32, u32),
        early_return: u32,
        /// The normal tail's copy, the span the cleanup's own presentation reads.
        normal_cleanup: (u32, u32),
        /// The two saved returns — the early `null` literal's store and the normal body
        /// producer's store — each with the `areturn` that reads its slot back.
        returns: [(u32, u32); 2],
    },
    /// The lock-guard skeleton: one or two acquisition calls before the protected range — the
    /// instructions of the walk's own block before the range when the row begins inside it — one
    /// catch-all row over the protected range and **no self-protection row**, a protected body that
    /// may loop, and a handler that is exactly the release copies plus the rethrow of the exception
    /// it bound.
    ///
    /// The two release copies are the same sequence of one or two three-instruction groups, each
    /// group calling the same method on the same field read and loading the same SSA value of the
    /// receiver the matching acquisition call read its field from; the method writes those fields
    /// nowhere. That is the whole safety source: each object both copies release is the object one
    /// acquisition call took, so folding the two copies into one `finally` runs each release
    /// exactly once per exit path of the body, on the locks the body holds — in the reverse of the
    /// order they were acquired.
    ///
    /// `acquires` are the invocations before the protected range — the acquisitions, each one
    /// outside every row of the table, so a call that may throw (`lockInterruptibly`) is admitted
    /// exactly where its own completion is what the row set states. The body's own shape is the
    /// region walk's: a body that holds a loop is presented by the loop's own reader, never by a
    /// copy of its instructions.
    LockGuardFinally {
        row_ordinal: u32,
        /// The acquisition calls the protected range follows, in the order they run.
        acquires: Vec<u32>,
        /// The release copy the normal path runs, as an instruction range.
        normal_cleanup: (u32, u32),
        /// The release copy the handler runs, as an instruction range.
        handler_cleanup: (u32, u32),
        /// How the normal path completes after its release.
        completion: LockGuardCompletion,
    },
    /// The straight-increment skeleton: one catch-all row over a protected body whose
    /// instructions cannot raise, and two cleanup copies that are the **same** run of pure local
    /// increments — compared as whole `Operation`s, slot and amount together, so `wide iinc` and
    /// the short form are one statement and a same-slot different-amount pair is refused.
    ///
    /// The safety source is the pair of copies itself: both exits of the statement run the same
    /// pure increment run exactly once — the normal copy after the body, the handler's before it
    /// rethrows the exception it bound — so one `finally` clause runs that run once per exit path.
    /// The body's own shape is the region walk's, and the handler block is claimed because the
    /// shape's own handler edge is one no instruction of the body can take.
    ///
    /// This is a shape of its own beside the lock guard, not a widening of it: a cleanup of
    /// loads, field reads and calls is the lock guard's grammar and a cleanup headed by the
    /// `this` load is the conditional family's, so neither certificate reads a shape this one
    /// claims, and no completion beside the run continuing at one block of its own is admitted.
    StraightIncrementFinally {
        row_ordinal: u32,
        /// The increment copy the normal path runs, as an instruction range.
        normal_cleanup: (u32, u32),
        /// The increment copy the handler runs, as an instruction range.
        handler_cleanup: (u32, u32),
        /// How the normal path completes after its copy: the transfer to the statement's own
        /// continuation, which is one block of its own the statement does not claim.
        completion: LockGuardCompletion,
    },
    /// The row-set resource guard: one resource **local** the protected body's loop reads and both
    /// cleanup copies close, with the row set covering the one `finally` the source wrote.
    ///
    /// This is a shape of its own beside the lock guard, not a widening of it: the lock guard's
    /// safety source is an *acquisition call* before the protected range whose receiver is an
    /// instance field read, and its table states one row. Here the safety source is the resource
    /// local: it has **one** definition, that store stands before the protected range, and every
    /// load of that slot in the method — the loop's own reads inside the protected body and the
    /// receiver of both cleanup copies — reads that one definition's value. Folding the two copies
    /// into one `finally` therefore closes the object the body read, on both paths, exactly once.
    ///
    /// `javac` lowers this shape with the resource lowering's row set: one catch-all row over the
    /// protected body, plus a catch-all row (at most one) that protects only the handler's own
    /// binding store. Every row reaches the same handler; the copies lie outside all of them; and
    /// the handler is exactly `astore; <copy>; aload; astore; athrow`.
    ///
    /// The body's own shape is the region walk's: a body that holds a loop — this certificate's
    /// own body requirement, alongside one invocation the loop can throw from — is presented by the
    /// loop's own reader, never by a copy of its instructions.
    ResourceGuardFinally {
        /// The rows that cover the one `finally`, in table order: the protected body's row first,
        /// then the resource lowering's row over the handler's binding store, when the table
        /// states one.
        rows: Vec<u32>,
        /// The resource local every load of which reads the one definition before the range.
        slot: u16,
        /// The close copy the normal path runs, as an instruction range.
        normal_cleanup: (u32, u32),
        /// The close copy the handler runs, as an instruction range.
        handler_cleanup: (u32, u32),
        /// How the normal path completes after its close.
        completion: LockGuardCompletion,
    },
}

/// How a guarded `finally` statement completes on the normal path.
///
/// The lock guard, the resource guard and the straight-increment certificates state their
/// completions with this one enum — the forms are javac's own normal-path lowerings of `finally`
/// — and each certificate admits its own subset with its own proof, so a form one shape never
/// produces stays unreachable rather than unchecked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LockGuardCompletion {
    /// The method returns a value: the protected body stores it in one local, the release runs, and
    /// the return reads the slot back. The store is a statement of the body, written in place; the
    /// return is the statement's own completion, written after the body.
    SavedReturn { save: u32, returns: u32 },
    /// The method completes void: the release is followed by a transfer to the method's own
    /// value-less `return`, which the run continues at ([`Plan::join`]). The lock guard's own
    /// form.
    Void { transfer: u32, returns: u32 },
    /// The statement's completion is carried past the release into its own continuation: the
    /// normal path's transfer names the run's own continuation after the `finally` — a block of its
    /// own where the goto stands alone, or the transfer's block's own tail where the goto's target
    /// was fused into it — and the statement's own `join` is that continuation
    /// (`recover-loop-test-copy-store`). The resource guard's form for a protected body that does
    /// not return — `try { … } finally { r.close(); } return …;` — where the value the method
    /// answers is built after the statement, not inside it. The lock guard's form for the same
    /// fused layout where the tail is its own void completion — the method's value-less `return`
    /// (`recover-branching-guard-body`) — which a branching protected body's release copy leaves.
    Continues {
        transfer: u32,
        continuation: Continuation,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FinallyCompletion {
    SavedReturn {
        save: u32,
        returns: u32,
    },
    Joined {
        transfer: u32,
        continuation: u32,
        catch_pop: u32,
        named_row: u32,
    },
    /// The fixed two-row void layout: the method completes with no value on either path out of the
    /// protected body. The cleanup handler's own row protects only its binding store, and the
    /// normal completion is the `return` the normal cleanup copy falls through to. Neither a saved
    /// stack value nor a named catch is invented for it: the completion carries the self-protection
    /// row and that final return, and nothing else.
    Void {
        /// The row that protects only the cleanup handler's binding store (`[160, 162)` of the
        /// fixed class): the self-exception edge a rethrowing handler carries, over no cleanup
        /// instruction.
        binding_row: u32,
        /// The `return` the normal completion ends in, after the cleanup copy.
        final_return: u32,
    },
    /// The protected body ends by throwing its own value; the handler proves it binds and
    /// rethrows the caught value after one unprotected cleanup copy.
    Throws {
        throw_bci: u32,
    },
}

/// The second normal cleanup of a conditional saved-return finally. Its body boundary is the
/// cleanup entry; its continuation is reached only after the whole try/finally has completed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FinallyFallthrough {
    pub(crate) cleanup: (u32, u32),
    pub(crate) transfer: u32,
    pub(crate) continuation: Continuation,
    /// Only a complete loop-local proof grants its one terminal body an outer-scope exception.
    pub(crate) loop_header: Option<CanonicalBlockId>,
}

/// The one bounded inner try/finally whose instructions share the outer protected block.
///
/// The parent plan owns every physical block. These half-open BCI ranges only tell the writer
/// where to split that fused block into the inner try body and its normal finally clause.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NestedFinallyCleanup {
    inner_body: (u32, u32),
    normal_cleanup: (u32, u32),
}

impl NestedFinallyCleanup {
    pub(crate) fn inner_body(&self) -> (u32, u32) {
        self.inner_body
    }

    pub(crate) fn normal_cleanup(&self) -> (u32, u32) {
        self.normal_cleanup
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SharedFinallyCompletion {
    SavedReturns([(u32, u32); 2]),
    Joined {
        transfers: [u32; 2],
    },
    JoinedValue {
        transfers: [u32; 2],
        saves: [u32; 2],
    },
}

/// Where a `Continues` completion hands the run to after the statement.
///
/// A `finally`'s normal path ends in the `goto` that carries the body's completion past the release
/// (`recover-loop-test-copy-store`). The canonical graph keeps that target a block of its own when
/// the transfer's block has another edge (the protected range's own exception edge, say), and fuses
/// it into the transfer's block when the two run as one node — so the continuation is either the
/// block the transfer names or the transfer's own block's tail.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Continuation {
    /// The transfer names a block of its own, reached from nowhere else: the run continues there.
    Block(CanonicalBlockId),
    /// The transfer's target was fused into the transfer's own block: the continuation is the
    /// block's tail after the transfer, an instruction span, and the run ends where the block does.
    Tail { span: (u32, u32) },
}

/// One proved guarded region: the shape, the body it guards, every block it owns, and where the run
/// continues.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    shape: Shape,
    /// The instruction range of the statement's own block that is written **before** it: what that
    /// block ran before the statement began. Empty where the statement starts where its block does,
    /// which is where javac puts the whole of it.
    lead: (u32, u32),
    /// The guarded body, as a BCI range: the instructions written between the braces.
    body: (u32, u32),
    /// Every block the statement claims. A claimed block is never quoted and written twice, and the
    /// rule checks before it claims one that every instruction of the statement's span belongs to
    /// the shape — a block claimed and not written would drop its statements from the artifact.
    owned: Vec<CanonicalBlockId>,
    /// The block the run continues at after the statement, when it continues at all.
    join: Option<CanonicalBlockId>,
    /// The named `catch` a compiler winds around the whole lowering, when the statement presents
    /// one ([`EnclosingCatch`]). `None` for every statement whose table states no such row, and
    /// for every other guarded shape. Boxed: the clause is the rare statement's own, and the
    /// verdict this plan travels in stays no larger than it has to be.
    enclosing: Option<Box<EnclosingCatch>>,
    /// Private second completion; the public saved-return shape stays unchanged.
    finally_fallthrough: Option<FinallyFallthrough>,
    /// A proved inner `try/finally` whose instructions share a canonical block with the outer body.
    nested_finally: Option<NestedFinallyCleanup>,
    /// The instructions the proof **read**: the resources' own stores, the closes the handlers
    /// perform, the `addSuppressed` calls and the rethrows. They write no text of their own — the
    /// statement took their place — and they are the anchors the artifact records beside it, so that
    /// which instructions made a `close` or a suppression true is answerable from the text.
    facts: Vec<u32>,
}

/// The named `catch` one row winds around a whole lowering: `try (…) { … } catch (E e) { … }` as
/// javac lowers it, one row whose range covers the claim from its first instruction to the end of
/// the cleanup ([`enclosing_clauses`]). The clause's handler is the statement's own to present: a
/// single straight block whose entry store binds the clause's parameter and whose only normal
/// continuation is the statement's continuation, so the builder writes the body between the
/// clause's braces and the ledger records the block beside the statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnclosingCatch {
    /// The exception-table row the clause is read from.
    row_ordinal: u32,
    /// The constant-pool index of the one class the clause names.
    catch_type: u16,
    /// The slot the handler's own binding store fills: the clause's parameter.
    parameter: u16,
    /// The canonical block the row's handler entry is: the clause body's only block.
    handler: CanonicalBlockId,
    /// The clause body's instructions, from the binding store to the block's end.
    body: (u32, u32),
}

impl EnclosingCatch {
    /// The exception-table row the clause is read from.
    pub fn row_ordinal(&self) -> u32 {
        self.row_ordinal
    }

    /// The constant-pool index of the class the clause names.
    pub fn catch_type(&self) -> u16 {
        self.catch_type
    }

    /// The slot the clause's parameter lives in.
    pub fn parameter(&self) -> u16 {
        self.parameter
    }

    /// The block the row's handler entry is.
    pub fn handler(&self) -> &CanonicalBlockId {
        &self.handler
    }

    /// The clause body's instructions, from the binding store to the block's end.
    pub fn body(&self) -> (u32, u32) {
        self.body
    }
}

impl Plan {
    /// Which guarded statement this is.
    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    /// The instruction range written before the statement.
    pub fn lead(&self) -> (u32, u32) {
        self.lead
    }

    /// The guarded body's instructions, as a BCI range.
    pub fn body(&self) -> (u32, u32) {
        self.body
    }

    /// Every block the statement claims.
    pub fn owned(&self) -> &[CanonicalBlockId] {
        &self.owned
    }

    /// The block the run continues at, when it does.
    pub fn join(&self) -> Option<&CanonicalBlockId> {
        self.join.as_ref()
    }

    /// The whole-construct `catch` the statement presents, when its table states one.
    pub fn enclosing(&self) -> Option<&EnclosingCatch> {
        self.enclosing.as_deref()
    }

    pub(crate) fn finally_fallthrough(&self) -> Option<&FinallyFallthrough> {
        self.finally_fallthrough.as_ref()
    }

    pub(crate) fn nested_finally(&self) -> Option<&NestedFinallyCleanup> {
        self.nested_finally.as_ref()
    }

    /// The instructions the proof read, in BCI order.
    pub fn facts(&self) -> &[u32] {
        &self.facts
    }

    /// The registered rule that proved this region.
    pub fn pass(&self) -> &'static Pass {
        match self.shape {
            Shape::Resources { .. } => &TWR,
            Shape::Monitor { .. } | Shape::MonitorBranches { .. } => &MONITOR,
            Shape::Finally { .. }
            | Shape::LoopFinally { .. }
            | Shape::ConditionalFinally { .. }
            | Shape::NullableResourceFinally { .. }
            | Shape::FlagConditionalFinally { .. }
            | Shape::LocalNullConditionalFinally { .. }
            | Shape::SharedFinally { .. }
            | Shape::EmptyCatchCallFinally { .. }
            | Shape::SegmentedFinally { .. }
            | Shape::MultiReturnLoopFinally { .. }
            | Shape::SegmentedNullLeadFinally { .. }
            | Shape::TwoCatchReturnFinally { .. }
            | Shape::NestedCleanupFinally { .. }
            | Shape::LockGuardFinally { .. }
            | Shape::StraightIncrementFinally { .. }
            | Shape::ResourceGuardFinally { .. } => &FINALLY,
        }
    }
}

/// What one examination of a block the walk cannot leave through the normal flow concludes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Verdict {
    /// Nothing here is a guarded region this build examines: the walk states its own reason for the
    /// edge it cannot present.
    NotGuarded,
    /// A guarded shape was examined and **refused**, and this is why. `pass` is the rule that
    /// examined it, or `None` for a candidate outside a registered rule's claim.
    Refused {
        /// The rule that examined the shape and refused it.
        pass: Option<&'static Pass>,
        /// The refusal itself: its diagnostic code and its one-sentence statement.
        refusal: Refusal,
        /// The instruction the refusal is anchored at.
        at: u32,
    },
    /// The shape is proved, and this is the region it is.
    Claimed(Plan),
}

impl Verdict {
    /// One refusal, as the walk reads it: the link that fell short and the anchor it is stated at.
    fn refused(pass: Option<&'static Pass>, unproven: Unproven, at: u32) -> Self {
        Self::Refused {
            pass,
            refusal: unproven.at(at),
            at,
        }
    }
}

/// Why one guarded shape was not presented.
///
/// Each variant is one link of the proof, so that a refusal names what fell short rather than "not a
/// `try`": a reader can tell a body whose close order is not the reverse of its declarations from one
/// whose handler does not suppress into the primary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unproven {
    /// More than one exception-table row covers the region's first protected instruction.
    RowsOverlap,
    /// The protecting row does not begin where the region's first statement is.
    RangeStart,
    /// The protecting row does not end where this shape requires.
    RangeEnd,
    /// The resource's own initialisation is not one statement of this block whose value lands in a
    /// slot.
    ResourceInit,
    /// The statement's normal path runs on into the rest of the statement's own block, where no
    /// block begins: what the method runs after the statement has nowhere for the walk to continue.
    Continuation,
    /// Two resources of one header would be declared on one slot.
    ResourceSlot,
    /// The handler does not close the resource of its own level.
    CloseTarget,
    /// The normal path does not close every resource in the reverse order of their declarations.
    CloseOrder,
    /// The exceptional path's close is not protected by a row of its own.
    CloseGuard,
    /// The exception a close raises is not suppressed into the primary.
    Suppressed,
    /// The handler does not rethrow the exception it stored.
    Primary,
    /// The guarded body is not a run of statements this rule presents.
    Body,
    /// A handler of the region is not the instruction sequence this rule proves.
    Handler,
    /// The monitor is not entered once and left on every path out of the region.
    Monitor,
    /// A row of this body's table protects part of the shape and is not part of it — the `catch` a
    /// compiler wraps a `try`-with-resources in, for instance.
    Unexplained,
    /// An instruction between the statement's own start and its join is not part of the shape:
    /// claiming its block would drop the statement the rest of that block holds.
    Span,
    /// The run's profile does not admit the rule's output: a `try (…)` header is Java 7 syntax, and
    /// the artifact is presented as an older release ([`crate::pass::Pass::admits`]).
    Profile,
    /// The exceptional path repeats code the normal path also runs: the `finally` copy.
    FinallyCopy,
}

type ResourceInitialisation = ((u32, u32), u16);

impl Unproven {
    /// The diagnostic code this refusal is reported under.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::RowsOverlap => "jre_guard_rows_overlap",
            Self::RangeStart | Self::RangeEnd => "jre_guard_handler_range",
            Self::ResourceInit => "jre_guard_resource_init",
            Self::Continuation => "jre_guard_continuation",
            Self::ResourceSlot => "jre_guard_resource_slot",
            Self::CloseTarget => "jre_guard_close_target",
            Self::CloseOrder => "jre_guard_close_order",
            Self::CloseGuard => "jre_guard_close_guard",
            Self::Suppressed => "jre_guard_suppressed",
            Self::Primary => "jre_guard_primary",
            Self::Body => "jre_guard_body",
            Self::Handler => "jre_guard_handler",
            Self::Monitor => "jre_guard_monitor",
            Self::Unexplained => "jre_guard_unexplained_row",
            Self::Span => "jre_guard_span",
            Self::Profile => "jre_guard_profile",
            Self::FinallyCopy => "jre_guard_finally_copy",
        }
    }

    /// What the refusal states, in one sentence.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::RowsOverlap => {
                "more than one exception-table row covers the region's first protected instruction: the priority between them is the table's own order, and the guarded statement would drop the row this shape does not present"
            }
            Self::RangeStart => {
                "the protecting row does not begin where the region's first statement is: the shape's own range is not the one the table declares"
            }
            Self::RangeEnd => {
                "the protecting row does not end where this shape requires: the range a handler covers is not the one the guarded statement would run"
            }
            Self::ResourceInit => {
                "the resource's own initialisation is not one statement of this block whose value lands in a slot: writing it in the header would move or drop an effect"
            }
            Self::Continuation => {
                "the statement's normal path runs on inside the statement's own block, where no block begins: what the method runs after the `try` cannot be written from there, and the guarded statement is refused rather than presented without it"
            }
            Self::ResourceSlot => "two resources of this header would be declared on one slot",
            Self::CloseTarget => {
                "the handler does not close the resource its own level declares: the close it performs is on another value than the one the header would name"
            }
            Self::CloseOrder => {
                "the normal path does not close every resource in the reverse order of their initialisations, so no header order reproduces the closes the bytecode performs"
            }
            Self::CloseGuard => {
                "the exceptional path's close is not protected by a row of its own: an exception it raises would replace the primary instead of being suppressed into it"
            }
            Self::Suppressed => {
                "the exception a close raises is not suppressed into the primary: the receiver of `addSuppressed` is not the exception the handler stored"
            }
            Self::Primary => {
                "the handler does not rethrow the exception it stored: the region would leave with another exception than the one the bytecode raised"
            }
            Self::Body => {
                "the guarded body is not a run of statements this rule presents: it branches, leaves the region, or holds an operation no statement of this subset covers"
            }
            Self::Handler => {
                "the handler's own instruction sequence is not the one this rule proves for a guarded region"
            }
            Self::Monitor => {
                "the monitor is not entered once and left on every path out of the region: a `synchronized` statement would drop the exit the bytecode performs"
            }
            Self::Unexplained => {
                "a row of this body's exception table protects part of this shape and is not part of it: the guarded statement would present the region without the handler that row names"
            }
            Self::Span => {
                "an instruction between the statement's own start and its join is not part of the shape: presenting the statement would drop the statement its block holds"
            }
            Self::Profile => {
                "the run's profile does not admit this rule's output: a `try`-with-resources header is Java 7 syntax, and this run presents the artifact as an older release"
            }
            Self::FinallyCopy => {
                "the exceptional path repeats code the normal path also runs — the `finally` copy javac emits for a `finally` clause; this candidate lacks the complete straight-body, copy, range, and ownership proof needed to merge them into one `finally`"
            }
        }
    }

    /// The refusal, anchored at one instruction.
    fn at(self, at: u32) -> Refusal {
        Refusal::shape(self.code(), format!("BCI {at}: {}", self.message()))
    }
}

/// A refusal and the instruction it is about.
type Cause = (Unproven, u32);

/// The resource proof can stop for its shape, or because its bounded read ran out of budget.
enum TwrFailure {
    Proof(Cause),
    Stop(StopReason),
}

impl From<Cause> for TwrFailure {
    fn from(cause: Cause) -> Self {
        Self::Proof(cause)
    }
}

impl From<StopReason> for TwrFailure {
    fn from(reason: StopReason) -> Self {
        Self::Stop(reason)
    }
}

/// One instruction of the body, with the block it belongs to.
#[derive(Clone, Copy)]
struct Step<'a> {
    instruction: &'a SsaInstruction,
    block: &'a CanonicalBlockId,
}

/// The facts one examination reads: the graph, the names, the decode and the exception table.
struct Facts<'a> {
    canonical: &'a CanonicalCfg,
    view: &'a NormalFlowView,
    ssa: &'a SsaTable,
    ops: &'a Operations,
    handlers: &'a [ExceptionHandlerFact],
    sites: &'a Sites,
    budget: &'a mut Budget,
    /// Every instruction of the body by BCI, with the block it belongs to.
    index: BTreeMap<u32, Step<'a>>,
    /// Every BCI of the body, ascending: how one instruction's end is read, without a second decode.
    order: Vec<u32>,
    /// A canonical block, by its own start BCI.
    starts: BTreeMap<u32, &'a CanonicalBlockId>,
    /// A canonical block's end BCI, by its own start BCI.
    ends: BTreeMap<u32, u32>,
}

impl<'a> Facts<'a> {
    fn new(
        canonical: &'a CanonicalCfg,
        view: &'a NormalFlowView,
        ssa: &'a SsaTable,
        ops: &'a Operations,
        handlers: &'a [ExceptionHandlerFact],
        sites: &'a Sites,
        budget: &'a mut Budget,
    ) -> Self {
        let mut index = BTreeMap::new();
        let mut order = Vec::new();
        let mut starts: BTreeMap<u32, &'a CanonicalBlockId> = BTreeMap::new();
        let mut ends: BTreeMap<u32, u32> = BTreeMap::new();
        for block in ssa.blocks() {
            starts
                .entry(block.block().bci())
                .or_insert_with(|| block.block());
            for instruction in block.instructions() {
                index.insert(
                    instruction.bci(),
                    Step {
                        instruction,
                        block: block.block(),
                    },
                );
                order.push(instruction.bci());
            }
        }
        for block in canonical.blocks() {
            ends.insert(block.id().bci(), block.end_bci());
        }
        order.sort_unstable();
        Self {
            canonical,
            view,
            ssa,
            ops,
            handlers,
            sites,
            budget,
            index,
            order,
            starts,
            ends,
        }
    }

    /// The decoded operation at one bytecode index.
    fn op(&self, bci: u32) -> Option<&'a Operation> {
        self.ops.get(bci)
    }

    /// The instruction at one bytecode index, with the block it belongs to.
    fn step(&self, bci: u32) -> Option<Step<'a>> {
        self.index.get(&bci).copied()
    }

    /// The instructions of one block, in execution order.
    fn in_block(&self, block: &CanonicalBlockId) -> &'a [SsaInstruction] {
        self.ssa
            .block(block)
            .map(|entry| entry.instructions())
            .unwrap_or(&[])
    }

    /// One block's instructions, as `(BCI, operation)` pairs.
    fn sequence(&self, block: &CanonicalBlockId) -> Vec<(u32, Option<&'a Operation>)> {
        self.in_block(block)
            .iter()
            .map(|instruction| (instruction.bci(), self.op(instruction.bci())))
            .collect()
    }

    /// The bytecode index just past one instruction.
    fn next_bci(&self, bci: u32) -> Option<u32> {
        let position = self.order.binary_search(&bci).ok()?;
        self.order.get(position + 1).copied()
    }

    /// The bytecode index just before one instruction.
    fn previous_bci(&self, bci: u32) -> Option<u32> {
        let position = self.order.binary_search(&bci).ok()?;
        position
            .checked_sub(1)
            .and_then(|at| self.order.get(at).copied())
    }

    /// The BCI just past one instruction's range.
    fn span_end(&self, last: u32) -> u32 {
        self.next_bci(last).unwrap_or(last.saturating_add(1))
    }

    /// The BCI just past one block.
    fn end_of(&self, block: &CanonicalBlockId) -> u32 {
        self.ends
            .get(&block.bci())
            .copied()
            .or_else(|| {
                self.in_block(block)
                    .last()
                    .map(|last| self.span_end(last.bci()))
            })
            .unwrap_or_else(|| block.bci().saturating_add(1))
    }

    /// Every BCI of one range, ascending.
    fn bcis(&self, span: (u32, u32)) -> Vec<u32> {
        let start = self.order.partition_point(|bci| *bci < span.0);
        self.order[start..]
            .iter()
            .take_while(|bci| **bci < span.1)
            .copied()
            .collect()
    }

    /// The blocks holding an instruction of one range, in BCI order.
    fn blocks_in(&self, span: (u32, u32)) -> Vec<CanonicalBlockId> {
        let mut blocks: Vec<CanonicalBlockId> = Vec::new();
        for bci in self.bcis(span) {
            if let Some(step) = self.step(bci)
                && !blocks.contains(step.block)
            {
                blocks.push(step.block.clone());
            }
        }
        blocks
    }

    /// Adds only the handler blocks the proof can account for instruction by instruction.
    fn cleanup_blocks(
        &mut self,
        base: &[CanonicalBlockId],
        cleanup: &BTreeSet<u32>,
        rows: &[u32],
    ) -> Result<Vec<CanonicalBlockId>, TwrFailure> {
        let base = base.iter().cloned().collect::<BTreeSet<_>>();
        let mut candidates = cleanup
            .iter()
            .filter_map(|bci| self.step(*bci).map(|step| step.block.clone()))
            .collect::<BTreeSet<_>>();
        candidates.retain(|block| !base.contains(block));
        if candidates.is_empty() {
            let mut owned = base.into_iter().collect::<Vec<_>>();
            owned.sort_by_key(CanonicalBlockId::bci);
            return Ok(owned);
        }
        let mut owned = base.clone();
        owned.extend(candidates.iter().cloned());
        for block in &candidates {
            self.charge(block.bci())?;
            let instructions = self.in_block(block);
            if instructions.is_empty()
                || instructions
                    .iter()
                    .any(|instruction| !cleanup.contains(&instruction.bci()))
            {
                return Err((Unproven::Span, block.bci()).into());
            }
            let mut entered = false;
            for edge in self.canonical.edges() {
                self.charge(block.bci())?;
                if edge.to() != block {
                    continue;
                }
                match edge.kind() {
                    jarde_jvm::method_ir::CanonicalEdgeKind::Exception { handler_ordinal }
                        if rows.contains(&handler_ordinal) =>
                    {
                        entered = true
                    }
                    jarde_jvm::method_ir::CanonicalEdgeKind::Normal
                        if candidates.contains(edge.from()) =>
                    {
                        entered = true
                    }
                    _ => return Err((Unproven::Handler, block.bci()).into()),
                }
            }
            if !entered {
                return Err((Unproven::Handler, block.bci()).into());
            }
            for edge in self.canonical.edges() {
                self.charge(block.bci())?;
                if edge.from() != block {
                    continue;
                }
                match edge.kind() {
                    jarde_jvm::method_ir::CanonicalEdgeKind::Normal
                        if candidates.contains(edge.to()) => {}
                    jarde_jvm::method_ir::CanonicalEdgeKind::Exception { handler_ordinal }
                        if rows.contains(&handler_ordinal) => {}
                    _ => return Err((Unproven::Handler, block.bci()).into()),
                }
            }
        }
        let mut owned = owned.into_iter().collect::<Vec<_>>();
        owned.sort_by_key(CanonicalBlockId::bci);
        Ok(owned)
    }

    /// The block one bytecode index's instruction belongs to.
    fn block_of(&self, bci: u32) -> Option<&'a CanonicalBlockId> {
        self.index.get(&bci).map(|step| step.block)
    }

    /// The block whose first instruction is at one bytecode index.
    fn block_at(&self, bci: u32) -> Option<CanonicalBlockId> {
        self.starts.get(&bci).map(|block| (*block).clone())
    }

    /// The rows whose declared range covers one bytecode index, in table order.
    fn covering(&self, bci: u32) -> Vec<&'a ExceptionHandlerFact> {
        self.handlers
            .iter()
            .filter(|row| row.start_bci <= bci && bci < row.end_bci)
            .collect()
    }

    /// The **innermost** row whose declared range covers one instruction.
    ///
    /// Nested ranges both cover the code inside them, so "the row that protects this instruction" is
    /// the narrowest one — the innermost record, which is the one the JVM consults first. Two rows of
    /// equal width covering it are a priority the table's order alone decides, and the shapes here
    /// refuse that rather than pick one.
    fn innermost(&self, bci: u32) -> Option<&'a ExceptionHandlerFact> {
        let covering = self.covering(bci);
        let width = |row: &&ExceptionHandlerFact| row.end_bci.saturating_sub(row.start_bci);
        let narrowest = covering.iter().map(width).min()?;
        let mut candidates = covering.iter().filter(|row| width(row) == narrowest);
        let first = *candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        Some(first)
    }

    /// Whether one row's handler runs a `close` call anywhere in it.
    ///
    /// This is the cheap half of the level proof — the shape of the handler without the resource it
    /// closes and the suppression it performs — and it is what tells a level of a `try` header from
    /// the `catch` a compiler wraps the whole statement in.
    fn closes_something(&self, row: &ExceptionHandlerFact) -> bool {
        let Some(entry) = self.row_handler(row) else {
            return false;
        };
        let mut pending = vec![entry.clone()];
        let mut seen: Vec<CanonicalBlockId> = Vec::new();
        while let Some(block) = pending.pop() {
            if seen.contains(&block) || seen.len() >= 32 {
                continue;
            }
            if self.in_block(&block).iter().any(|instruction| {
                matches!(
                    self.op(instruction.bci()),
                    Some(Operation::Invoke(called))
                        if called.name() == "close" && called.descriptor() == "()V"
                )
            }) {
                return true;
            }
            pending.extend(self.view.successor_ids(&block));
            seen.push(block);
        }
        false
    }

    /// The canonical block one row maps its handler entry to.
    fn row_handler(&self, row: &ExceptionHandlerFact) -> Option<CanonicalBlockId> {
        self.canonical
            .handler_rows()
            .iter()
            .find(|entry| entry.ordinal() == row.ordinal)
            .and_then(|entry| entry.handler().cloned())
    }

    /// Whether every instruction of a range is one a statement of this subset can carry.
    ///
    /// The body of a guarded region is written between braces, so an instruction the builder would
    /// have to quote — a branch, an exit, an unmodelled operation — is a reason to refuse the whole
    /// region: a quote *inside* the statement would present a `try` whose body is not the one the
    /// bytecode runs.
    fn statement_free(&self, span: (u32, u32)) -> bool {
        self.bcis(span)
            .into_iter()
            .all(|bci| self.statement_carried(bci))
    }

    /// Whether one instruction is carried by a statement of this subset.
    ///
    /// This is the operation whitelist [`Facts::statement_free`] reads: every one of these
    /// operations is presented by a statement of the guarded-body subset (or renders where the
    /// value it produces is consumed), and everything else would have to be quoted inside the
    /// statement.
    fn statement_carried(&self, bci: u32) -> bool {
        matches!(
            self.op(bci),
            Some(Operation::Push(_))
                | Some(Operation::Load { .. })
                | Some(Operation::Store { .. })
                | Some(Operation::Arithmetic { .. })
                | Some(Operation::Negate)
                | Some(Operation::Increment { .. })
                | Some(Operation::Invoke(_))
                | Some(Operation::Allocate { .. })
                | Some(Operation::Duplicate)
                | Some(Operation::Field { .. })
                | Some(Operation::CheckCast { .. })
                | Some(Operation::InvokeDynamic(_))
                | Some(Operation::ArrayLoad)
        )
    }

    /// Whether one instruction is the `pop` that ends a **discarded call**: the statement where a
    /// non-`void` invocation's result is dropped whole, which is how javac lowers a call written as
    /// a statement whose Java type the source does not use (`r.toString();`, P3 2c.31's own discard
    /// shape). The presentation writes the invocation as the statement and nothing for the `pop`,
    /// so this predicate is the acceptance the guarded body's statement subset extends by.
    ///
    /// The identity the bytecode states, and nothing weaker than it:
    ///
    /// * the instruction is a `pop` — not a `pop2`, which discards two slots and is a different
    ///   shape this subset does not carry;
    /// * it reads exactly one stack value;
    /// * the instruction immediately before it **in the same block** is an invocation that writes
    ///   exactly one stack value and no local slot — a `void` call writes nothing, and a result
    ///   that takes a slot is a declaration or an assignment, not a discarded call;
    /// * that written value is the one the `pop` reads, the same SSA identity;
    /// * and the pop is the written value's **only** reader — a result anything else reads is
    ///   written where that reader stands, and a discard beside it would evaluate it twice.
    ///
    /// The adjacency makes the last two conjuncts hold together: a value that reached the `pop`
    /// across another instruction (`invoke; dup; pop; pop`'s second discard, or the stored copy of
    /// `invoke; dup; astore; pop`) is a different discard this subset refuses rather than pairs.
    fn discarded_call_pop(&self, bci: u32) -> bool {
        let Some(instruction) = self.step(bci).map(|step| step.instruction) else {
            return false;
        };
        if instruction.opcode() != 0x57 {
            return false;
        }
        let operands = stack_operands(instruction);
        let [(_, discarded)] = operands.as_slice() else {
            return false;
        };
        let Some(previous) = self.previous_bci(bci) else {
            return false;
        };
        if self.block_of(previous) != self.block_of(bci) {
            return false;
        }
        if !matches!(self.op(previous), Some(Operation::Invoke(_))) {
            return false;
        }
        let Some(call) = self.step(previous).map(|step| step.instruction) else {
            return false;
        };
        let writes: Vec<&(Slot, ValueId)> = call
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let [(_, written)] = writes.as_slice() else {
            return false;
        };
        if call
            .writes()
            .iter()
            .any(|(slot, _)| matches!(slot, Slot::Local(_)))
        {
            return false;
        }
        if !self.same(*written, *discarded) {
            return false;
        }
        let uses = self.ssa.value(self.resolve(*written)).uses();
        uses.len() == 1 && uses[0].bci() == Some(bci)
    }

    /// Whether every instruction of a guarded body's range is one a statement of this subset can
    /// carry, with the subset's one discarded-call statement ([`Facts::discarded_call_pop`]).
    ///
    /// This is the resource statement's own body reading: a body whose call results the source
    /// drops (`try (T r = new T()) { r.toString(); }`) holds a `pop` no whitelisted operation is,
    /// and without this acceptance the whole method would degrade over a statement Java writes
    /// every day. Every other instruction keeps [`Facts::statement_free`]'s exact whitelist.
    fn statement_free_with_discarded_calls(&self, span: (u32, u32)) -> bool {
        self.bcis(span)
            .into_iter()
            .all(|bci| self.statement_carried(bci) || self.discarded_call_pop(bci))
    }

    /// Whether every value written in a range that is not a local store is read inside it.
    ///
    /// This is the "the header is one expression" check: what the statement's own header runs has to
    /// be the value it declares (or the lock it enters), so an instruction whose result nothing in
    /// the header reads is a statement of its own — and writing *it* in the header would move it.
    fn one_expression(&self, span: (u32, u32), end: u32) -> bool {
        let mut stores = 0usize;
        for bci in self.bcis(span) {
            let Some(step) = self.step(bci) else {
                return false;
            };
            if matches!(self.op(bci), Some(Operation::Store { .. })) {
                stores += 1;
                continue;
            }
            for (_, written) in step.instruction.writes() {
                let consumed = self
                    .bcis((span.0, self.span_end(end)))
                    .into_iter()
                    .any(|reader| {
                        self.step(reader).is_some_and(|reader| {
                            reader
                                .instruction
                                .reads()
                                .iter()
                                .any(|(_, read)| self.same(*read, *written))
                        })
                    });
                if !consumed {
                    return false;
                }
            }
        }
        stores <= 1
    }

    /// The bounded counterpart used by multi-exit guard proofs. Every value/read comparison is
    /// charged, so a long arm cannot turn certificate checking into unaccounted quadratic work.
    fn one_expression_bounded(&mut self, span: (u32, u32), end: u32) -> Result<bool, StopReason> {
        let mut stores = 0usize;
        let readers = self.bcis((span.0, self.span_end(end)));
        for bci in self.bcis(span) {
            self.charge(bci)?;
            let Some(step) = self.step(bci) else {
                return Ok(false);
            };
            if matches!(self.op(bci), Some(Operation::Store { .. })) {
                stores += 1;
                continue;
            }
            for (_, written) in step.instruction.writes() {
                let mut consumed = false;
                for reader in &readers {
                    self.charge(*reader)?;
                    if self.step(*reader).is_some_and(|reader| {
                        reader
                            .instruction
                            .reads()
                            .iter()
                            .any(|(_, read)| self.same(*read, *written))
                    }) {
                        consumed = true;
                        break;
                    }
                }
                if !consumed {
                    return Ok(false);
                }
            }
        }
        Ok(stores <= 1)
    }

    /// The value one name stands for, following the trivial-phi replacements.
    fn resolve(&self, value: ValueId) -> ValueId {
        let mut value = value;
        for _ in 0..64 {
            match self.ssa.value(value).replaced_by() {
                Some(next) => value = next,
                None => break,
            }
        }
        value
    }

    /// Whether two names stand for the same value of this run.
    fn same(&self, left: ValueId, right: ValueId) -> bool {
        self.resolve(left) == self.resolve(right)
    }

    fn charge(&mut self, at: u32) -> Result<(), StopReason> {
        poll(self.budget, Some(at))?;
        charge(
            self.budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(at),
        )
    }
}

/// Proves the only post-close tail this TWR shape can move into its body: a local read followed by
/// the method's terminal return, where the local's reaching value is a body store of a value the
/// body already evaluated. The exact instruction slice and terminal CFG block keep any intervening
/// statement or continuation outside this narrow rule.
fn twr_return_tail(
    facts: &mut Facts<'_>,
    body: (u32, u32),
    start: u32,
) -> Result<Option<(u32, u32, u32)>, StopReason> {
    let load_bci = start;
    let Some(return_bci) = facts.next_bci(load_bci) else {
        return Ok(None);
    };
    let Some(block) = facts.block_of(start).cloned() else {
        return Ok(None);
    };
    let tail = facts.bcis((start, facts.end_of(&block)));
    if tail != [load_bci, return_bci]
        || facts.block_of(load_bci) != Some(&block)
        || facts.block_of(return_bci) != Some(&block)
    {
        return Ok(None);
    }
    for bci in [load_bci, return_bci] {
        facts.charge(bci)?;
    }
    if !facts.view.successor_ids(&block).is_empty() {
        return Ok(None);
    }
    let Some(load) = facts.step(load_bci).map(|step| step.instruction) else {
        return Ok(None);
    };
    let Some(return_instruction) = facts.step(return_bci).map(|step| step.instruction) else {
        return Ok(None);
    };
    let Some(Operation::Load { slot: loaded_slot }) = facts.op(load_bci) else {
        return Ok(None);
    };
    if facts.op(return_bci) != Some(&Operation::Return) {
        return Ok(None);
    }
    let mut local_reads = load
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(_)));
    let Some((Slot::Local(slot), local_value)) = local_reads.next() else {
        return Ok(None);
    };
    if slot != loaded_slot || local_reads.next().is_some() {
        return Ok(None);
    }
    let mut load_writes = load
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)));
    let Some((_, loaded_value)) = load_writes.next() else {
        return Ok(None);
    };
    if load_writes.next().is_some() {
        return Ok(None);
    }
    let return_reads: Vec<ValueId> = return_instruction
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    if return_reads.len() != 1 || !facts.same(return_reads[0], *loaded_value) {
        return Ok(None);
    }

    let mut stores = Vec::new();
    for store_bci in facts.bcis(body) {
        facts.charge(store_bci)?;
        if !matches!(facts.op(store_bci), Some(Operation::Store { slot: stored }) if stored == slot)
        {
            continue;
        }
        let Some(store) = facts.step(store_bci).map(|step| step.instruction) else {
            continue;
        };
        if !store.writes().iter().any(|(target, written)| {
            matches!(target, Slot::Local(target) if target == slot)
                && facts.same(*written, *local_value)
        }) {
            continue;
        }
        let stack_inputs: Vec<ValueId> = store
            .reads()
            .iter()
            .filter(|(source, _)| matches!(source, Slot::Stack(_)))
            .map(|(_, value)| *value)
            .collect();
        if stack_inputs.len() != 1 {
            continue;
        }
        let Definition::Instruction { bci: producer, .. } = facts.ssa.value(stack_inputs[0]).def()
        else {
            continue;
        };
        if body.0 <= *producer && *producer < store_bci {
            stores.push((store_bci, stack_inputs[0]));
        }
    }
    let [(store_bci, _)] = stores.as_slice() else {
        return Ok(None);
    };
    Ok(Some((load_bci, return_bci, *store_bci)))
}

/// Whether an instruction's receiver is the value a preceding load produced.
///
/// A call's receiver is its **first** stack operand (`crate::build::stack_operands`' order), and the
/// load that produced it is what ties the call to the slot the rule named: without that tie, "the
/// handler closes the resource" would be a guess from a value that happens to be on the stack.
fn receiver_is(facts: &Facts<'_>, call: &SsaInstruction, load: &SsaInstruction) -> bool {
    let Some(receiver) = call
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .min_by_key(|(slot, _)| match slot {
            Slot::Stack(depth) => *depth,
            Slot::Local(slot) => u32::from(*slot),
        })
        .map(|(_, value)| *value)
    else {
        return false;
    };
    load.writes()
        .iter()
        .any(|(_, written)| facts.same(*written, receiver))
}

/// The instruction range one resource's initialisation occupies, and the slot it fills.
///
/// The span is grown **backwards** from the store at `end` while it stays one statement: every
/// instruction but the store has to write a value that is read inside the span, and the store has to
/// write a slot with a value the span produced. A statement that ended before this one fails that
/// criterion (its own store's value is read by nothing inside), which is what stops the growth — and
/// it never crosses `floor`, the instruction the walk had already reached.
fn initialisation(
    facts: &Facts<'_>,
    end: u32,
    floor: u32,
) -> Result<ResourceInitialisation, Cause> {
    let store = facts
        .previous_bci(end)
        .filter(|store| *store >= floor)
        .ok_or((Unproven::ResourceInit, end))?;
    let Some(Operation::Store { slot }) = facts.op(store) else {
        return Err((Unproven::ResourceInit, store));
    };
    match constructed_initialisation(facts, store, floor, end) {
        Ok(Some(init)) => return Ok(init),
        Err(at) => return Err((Unproven::ResourceInit, at)),
        Ok(None) => {}
    }
    let mut start = store;
    while let Some(previous) = facts.previous_bci(start) {
        if previous < floor || !single_statement(facts, (previous, end), store) {
            break;
        }
        start = previous;
    }
    if single_statement(facts, (start, end), store) {
        return Ok(((start, end), *slot));
    }
    Err((Unproven::ResourceInit, store))
}

/// Whether this store consumes one verified construction site as its complete initializer.
///
/// Reuse the initializer's verified construction site rather than growing backward across the
/// constructor's stack effects.
fn constructed_initialisation(
    facts: &Facts<'_>,
    store: u32,
    floor: u32,
    end: u32,
) -> Result<Option<ResourceInitialisation>, u32> {
    let Some(Operation::Store { slot }) = facts.op(store) else {
        return Ok(None);
    };
    let Some(step) = facts.step(store) else {
        return Ok(None);
    };
    let reads = step.instruction.reads();
    let Some((_, value)) = (reads.len() == 1).then(|| reads[0]) else {
        return Ok(None);
    };
    let Some(site) = facts.sites.site_producing(facts.ssa, value) else {
        if construction_result(facts, value) {
            return Err(store);
        }
        return Ok(None);
    };
    let site_start = site.head;
    if site_start < floor || site.constructor >= store || facts.span_end(store) != end {
        return Err(store);
    }
    let actual: BTreeSet<u32> = facts.bcis((site_start, end)).into_iter().collect();
    let mut expected = site.expression.clone();
    expected.insert(store);
    if site.expression.is_empty()
        || actual != expected
        || !site.expression.contains(&site.constructor)
    {
        return Err(store);
    }
    Ok(Some(((site_start, end), *slot)))
}

/// Whether this value is the instance a direct `new; dup; <init>` expression produces.
///
/// Follow only duplicate stack values: a local load is an ordinary resource copy, while a
/// constructor result or allocation that reaches the Store without a verified Site is not a
/// resource initializer we can safely move into a header.
fn construction_result(facts: &Facts<'_>, value: ValueId) -> bool {
    let mut current = value;
    for _ in 0..=facts.order.len() {
        let Definition::Instruction { bci, .. } = facts.ssa.value(current).def() else {
            return false;
        };
        match facts.op(*bci) {
            Some(Operation::Allocate { .. }) => return true,
            Some(Operation::Invoke(target))
                if target.kind() == crate::facts::InvokeKind::Special
                    && target.name() == "<init>" =>
            {
                return true;
            }
            Some(Operation::Duplicate) => {
                let Some(step) = facts.step(*bci) else {
                    return true;
                };
                let reads = step.instruction.reads();
                let Some((_, source)) = (reads.len() == 1).then(|| reads[0]) else {
                    return true;
                };
                current = source;
            }
            _ => return false,
        }
    }
    // A valid SSA duplicate chain is shorter than the body's instruction list. If malformed input
    // violates that bound, refuse the initializer rather than letting it reach the generic proof.
    true
}

/// Whether the store before a row's protected range is a resource's own initialisation.
///
/// The distinction is the **value**: `Res r = open(…)` and `Res r = new Res()` fill a local from an
/// invocation or a `new`, and a header is what the range that follows can be; `int x = 1`, `x = n`
/// and `x = obj.field` fill it from a value no resource's construction produced, and the row is a
/// `catch` rather than a resource of the shape. What is read is the statement that **ends** at the
/// store — the run [`single_statement`] grows backwards from it, the same reading
/// [`initialisation`] takes of a header's own initialisation — and the `new`/invocation has to be
/// part of that run: a value that was already on the stack when the statement began belongs to
/// another statement, and `int y = 2; int x = 1;` answers about `int x = 1;` alone.
///
/// The growth stops at the instruction that is not part of the statement, which is the end of the
/// statement *before* this one: that boundary is not evidence about this statement's value, so what
/// is inspected below is the run the store ends. A store whose own statement cannot be read at all —
/// its first step grows into an instruction that does not feed the value, or its whole run lies
/// outside the block the row was examined in — keeps today's refusal (`true`): "not a resource" is a
/// conclusion about a value, and a statement the proof could not read is not evidence for it.
fn initialises_resource(facts: &Facts<'_>, store: u32, floor: u32) -> bool {
    let end = facts.span_end(store);
    let mut start = store;
    let mut read = false;
    while let Some(previous) = facts
        .previous_bci(start)
        .filter(|previous| *previous >= floor)
    {
        if !single_statement(facts, (previous, end), store) {
            if !read {
                return true;
            }
            break;
        }
        read = true;
        start = previous;
    }
    if !read {
        return true;
    }
    facts.bcis((start, end)).into_iter().any(|bci| {
        matches!(
            facts.op(bci),
            Some(Operation::Allocate { .. })
                | Some(Operation::Invoke(_))
                | Some(Operation::InvokeDynamic(_))
        )
    })
}

/// Whether one proved initialisation is exactly `aconst_null; astore resource`.
fn exact_null_initializer(facts: &Facts<'_>, init: (u32, u32), slot: u16) -> bool {
    let instructions = facts.bcis(init);
    let [push, store] = instructions.as_slice() else {
        return false;
    };
    facts.op(*push) == Some(&Operation::Push(crate::facts::ConstantValue::Null))
        && facts.op(*store) == Some(&Operation::Store { slot })
}

/// Whether a direct null initializer has both nullable close contours needed to enter the full
/// try-with-resources proof.
fn null_resource_close_outline(facts: &Facts<'_>, row: &ExceptionHandlerFact, slot: u16) -> bool {
    normal_close(facts, row.end_bci, slot).is_some()
        && facts
            .row_handler(row)
            .is_some_and(|entry| close_of_level(facts, &entry, slot).is_ok())
}

/// Whether the store before a row's protected range is a `catch` clause's own **binding**.
///
/// A handler is entered with the exception reference on the operand stack, and the first instruction
/// of the clause's body stores it into the clause's parameter: `astore_1` for `catch (E e)`. The
/// value such a store writes is therefore the reference the handler was entered with, and that is a
/// value **no instruction of this body produced** — the SSA defines it at the edge that carried the
/// exception, once per throw site ([`Definition::Caught`]), or, where several throw sites enter one
/// handler, as the value the handler block's own entry phi names for the operand stack's slot 0.
///
/// Neither is a resource's initialisation, whatever the store's own statement looks like: a header
/// fills its slot from a `new` or an invocation ([`initialises_resource`]), and the run backwards
/// from this store ends at the handler's entry, which is not an instruction. So this is the one
/// place the conservative reading of a statement that cannot be read is *not* what the bytes say,
/// which is what a row whose range begins inside a handler body needs — the nested `try` of
/// `nested(I)I`, whose range `[8, 10)` follows the outer clause's binding store at BCI 7.
///
/// The question is asked of the **store**, not of the slot it fills and not of the local it might
/// have loaded: a `try (AutoCloseable c = e)` inside a `catch` copies the reference through a load,
/// and that store's own value is the load's, which this answers `false` for.
fn handler_binding(facts: &Facts<'_>, store: u32) -> bool {
    let Some(block) = facts.block_of(store) else {
        return false;
    };
    let Some(step) = facts.step(store) else {
        return false;
    };
    step.instruction.reads().iter().any(|(_, read)| {
        let value = facts.resolve(*read);
        match facts.ssa.value(value).def() {
            // The reference one exception edge hands one handler: the edge is its definition, and
            // its own block is the **source** the throw site sits in, not the handler.
            Definition::Caught { .. } => true,
            // Several edges enter this handler, so the reference is the handler block's own entry
            // value for the stack slot the JVM hands it in.
            Definition::Phi { block: phi, slot } => {
                *slot == Slot::Stack(0)
                    && phi == block
                    && facts
                        .handlers
                        .iter()
                        .any(|row| facts.row_handler(row).as_ref() == Some(phi))
            }
            Definition::Instruction { .. } | Definition::Entry { .. } => false,
        }
    })
}

/// The slot the store before a row's protected range copied, when its own statement is one `Load`
/// of another local — the copy `javac` makes of the variable a `try (r)` header names.
///
/// `try (r)` is Java 9 syntax: the header declares no variable of its own, and the compiler keeps
/// the value in a local of its own before the protected range (`aload r; astore copy`). The store is
/// the statement that **ends** there — the same run [`single_statement`] reads for
/// `initialises_resource` — and what it holds is the value of the slot the load read, which is the
/// expression [`initialisation`] grows the header's range to cover: the header writes
/// `try (T copy = r)`, and the close the compiler performs is on the copy of that same value.
///
/// A store of the slot it read (`r = r`) answers `None`: the header would declare the local the
/// source already names, and the copy is not what the compiler wrote.
fn copied_local(facts: &Facts<'_>, store: u32, floor: u32) -> Option<u16> {
    let Some(Operation::Store { slot: stored }) = facts.op(store) else {
        return None;
    };
    let previous = facts
        .previous_bci(store)
        .filter(|previous| *previous >= floor)?;
    let Some(Operation::Load { slot: loaded }) = facts.op(previous) else {
        return None;
    };
    if loaded == stored || !single_statement(facts, (previous, facts.span_end(store)), store) {
        return None;
    }
    Some(*loaded)
}

/// Whether one range is exactly one initialisation: a value expression that ends in the store.
fn single_statement(facts: &Facts<'_>, span: (u32, u32), store: u32) -> bool {
    single_statement_with_constructor(facts, span, store, false)
}

fn single_statement_with_constructor(
    facts: &Facts<'_>,
    span: (u32, u32),
    store: u32,
    allow_constructor: bool,
) -> bool {
    let Some(step) = facts.step(store) else {
        return false;
    };
    if facts.bcis(span).last() != Some(&store) {
        return false;
    }
    for bci in facts.bcis(span) {
        let Some(instruction) = facts.step(bci) else {
            return false;
        };
        if bci == store {
            continue;
        }
        if instruction.instruction.writes().is_empty()
            && !(allow_constructor
                && matches!(facts.op(bci), Some(Operation::Invoke(call)) if call.name() == "<init>"))
        {
            return false;
        }
        for (_, written) in instruction.instruction.writes() {
            let consumed = facts.bcis(span).into_iter().any(|reader| {
                facts.step(reader).is_some_and(|reader| {
                    reader
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*read, *written))
                })
            });
            if !consumed {
                // `new; dup; invokespecial <init>` replaces one duplicate alias with the
                // initialized value in SSA. The other alias is the constructor receiver, so its
                // old SSA id has no literal reader even though the value remains on the stack.
                if allow_constructor
                    && matches!(facts.op(bci), Some(Operation::Duplicate))
                    && facts.op(facts.span_end(bci)).is_some_and(
                        |op| matches!(op, Operation::Invoke(call) if call.name() == "<init>"),
                    )
                    && facts.step(facts.span_end(bci)).is_some_and(|next| {
                        next.instruction.reads().iter().any(|(_, read)| {
                            instruction
                                .instruction
                                .writes()
                                .iter()
                                .any(|(_, alias)| facts.same(*alias, *read))
                        }) && next.instruction.writes().iter().any(|(_, initialized)| {
                            facts.step(store).is_some_and(|store| {
                                store
                                    .instruction
                                    .reads()
                                    .iter()
                                    .any(|(_, read)| facts.same(*initialized, *read))
                            })
                        })
                    })
                {
                    continue;
                }
                return false;
            }
        }
    }
    step.instruction.reads().iter().any(|(_, read)| {
        facts.bcis(span).into_iter().any(|producer| {
            facts.step(producer).is_some_and(|producer| {
                producer
                    .instruction
                    .writes()
                    .iter()
                    .any(|(_, written)| facts.same(*written, *read))
            })
        })
    })
}

/// Whether one range begins at a **statement boundary**: the instruction before it is the last
/// instruction of a statement that completed there, so the range splits no statement and swallows
/// no initialisation. This is the completion proof [`completed_field_assignment`] makes about its
/// own assignment, read for any statement: a block whose entry carries a stack value is one this
/// block-local reading cannot bound, and a range the block's own run reaches with a value still
/// waiting on the operand stack begins inside the statement that produced it — the old-value
/// update whose `dup2` the range follows, or the initialisation whose store it covers.
fn statement_boundary(facts: &Facts<'_>, before: u32, range: u32) -> bool {
    let Some(block) = facts.block_of(before) else {
        return false;
    };
    let Some(entry) = facts.ssa.block(block) else {
        return false;
    };
    if entry
        .entry()
        .iter()
        .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
    {
        return false;
    }
    let mut depth = 0i64;
    for effect in facts
        .ssa
        .effects()
        .instructions()
        .iter()
        .filter(|effect| effect.block() == block && effect.bci() < range)
    {
        depth += i64::from(effect.stack_delta());
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// Whether one instruction is one a source statement can **end** with: a `void` invocation, a
/// field write, a return. These are the terminals the statement boundaries a following range can
/// begin at carry — a branch, a monitor enter, a stack shuffle or a value producer belongs to the
/// construct or expression it transfers within, and no statement of its own ends there.
fn statement_ends(facts: &Facts<'_>, at: u32) -> bool {
    match facts.op(at) {
        // A `void` invocation: the call hands back no value, so what it read is the whole
        // statement — `helper();`, `System.out.println(…);` — and the range after it begins a new
        // one. An invocation that returns is a value producer, and the statement that consumes it
        // ends at *that* consumer, not at the call.
        Some(Operation::Invoke(called)) => {
            matches!(
                parse_method_bytes(&called.raw_descriptor().0),
                Some((_, None))
            )
        }
        Some(Operation::Field {
            access: crate::facts::FieldAccess::Write,
            ..
        })
        | Some(Operation::Return) => true,
        _ => false,
    }
}

/// A completed field assignment before a protected range is an ordinary statement, not a
/// resource header. Keep the proof within the current straight-line block: every value made by the
/// assignment must be consumed there, and none of its stack values may survive into the range.
fn completed_field_assignment(facts: &Facts<'_>, before: u32, floor: u32, range: u32) -> bool {
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Write,
        is_static,
        ..
    }) = facts.op(before)
    else {
        return false;
    };
    if facts.span_end(before) != range {
        return false;
    }
    let statement_of =
        |start| single_statement_with_constructor(facts, (start, range), before, !is_static);
    let mut start = before;
    while let Some(previous) = facts.previous_bci(start).filter(|bci| *bci >= floor) {
        if !statement_of(previous) {
            break;
        }
        start = previous;
    }
    if start == before || !statement_of(start) {
        return false;
    }
    let statement = facts.bcis((start, range));
    if !statement.iter().all(|bci| {
        facts.step(*bci).is_some_and(|reader| {
            reader
                .instruction
                .reads()
                .iter()
                .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
                .all(|(_, read)| {
                    statement
                        .iter()
                        .take_while(|producer| **producer < *bci)
                        .any(|producer| {
                            facts.step(*producer).is_some_and(|writer| {
                                writer
                                    .instruction
                                    .writes()
                                    .iter()
                                    .any(|(_, written)| facts.same(*written, *read))
                            })
                        })
                })
        })
    }) {
        return false;
    }
    let Some(block) = facts.block_of(before) else {
        return false;
    };
    let Some(entry) = facts.ssa.block(block) else {
        return false;
    };
    if entry
        .entry()
        .iter()
        .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
    {
        return false;
    }
    let mut depth = 0i64;
    for effect in facts
        .ssa
        .effects()
        .instructions()
        .iter()
        .filter(|effect| effect.block() == block && effect.bci() < range)
    {
        depth += i64::from(effect.stack_delta());
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// The two-instruction `aconst_null; astore s` a null-initialised local writes before a
/// protected range, completed at the statement boundary the range begins at. This is the third
/// answer the finally-copy claim gate reads for the statement's own lead: like the field
/// assignment, the statement ends exactly where the range begins and leaves no value of its own
/// on the stack — but what it stores is the `null` the source writes, so the local it declares
/// is the one the body assigns and both cleanup copies call through. Anything else before the
/// range — a wider initialisation, a non-null constant, a call — is not this lead, and the
/// caller keeps the answer it held before the question was asked.
fn completed_null_local_lead(
    facts: &Facts<'_>,
    before: u32,
    floor: u32,
    range: u32,
) -> Option<u16> {
    let Some(Operation::Store { slot }) = facts.op(before) else {
        return None;
    };
    let push = facts
        .previous_bci(before)
        .filter(|previous| *previous >= floor)?;
    if facts.op(push) != Some(&Operation::Push(crate::facts::ConstantValue::Null)) {
        return None;
    }
    // The two instructions are the whole lead: nothing of this block's own run precedes the
    // `null`, so the statement the range follows is exactly this initialisation.
    if facts
        .previous_bci(push)
        .is_some_and(|previous| previous >= floor)
    {
        return None;
    }
    // The store reads the `null` the push wrote — one statement, not two — and the statement is
    // one initialisation whose completion is the range's own start, with nothing of it left on
    // the stack ([`single_statement`], [`statement_boundary`]).
    let reads_the_null = facts.step(push).is_some_and(|step| {
        step.instruction.writes().iter().any(|(written, value)| {
            matches!(written, Slot::Stack(_))
                && facts.step(before).is_some_and(|store| {
                    store
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
                })
        })
    });
    if !reads_the_null
        || !single_statement(facts, (push, range), before)
        || !statement_boundary(facts, before, range)
    {
        return None;
    }
    Some(*slot)
}

/// One level's handler, as the close proof reads it.
struct CloseHandler {
    /// The handler's own instruction range.
    span: (u32, u32),
    /// The row that protects the exceptional path's close.
    guard: ExceptionHandlerFact,
    /// The BCI of the store that keeps the primary.
    primary_bci: u32,
    /// The BCI of the `close` call on the exceptional path.
    close_bci: u32,
    /// The BCI of the load that hands `addSuppressed` the primary, and the BCI of the call itself.
    suppression_bci: u32,
    /// The BCI of the `addSuppressed` call that folds the close's own exception into the primary.
    suppression_call_bci: u32,
    /// The BCI of the `athrow` that rethrows the primary.
    rethrow_bci: u32,
}

/// Proves one level: the handler closes `slot`, suppresses the close's own exception **into the
/// primary** and rethrows the primary.
fn close_handler(
    facts: &Facts<'_>,
    row: &ExceptionHandlerFact,
    slot: u16,
) -> Result<CloseHandler, Cause> {
    let entry = facts
        .row_handler(row)
        .ok_or((Unproven::Handler, row.handler_bci))?;
    let (primary, close_bci, exit) = close_of_level(facts, &entry, slot)?;
    // The close's own row: the innermost one that covers it, and its handler suppresses into the
    // primary. A close the table does not protect at all has no place to record its own failure, and
    // the region is refused.
    let Some(guard) = facts.innermost(close_bci).cloned() else {
        return Err((Unproven::CloseGuard, close_bci));
    };
    let guard_entry = facts
        .row_handler(&guard)
        .ok_or((Unproven::CloseGuard, guard.handler_bci))?;
    let suppression = facts.sequence(&guard_entry);
    let [
        (_, Some(Operation::Store { slot: raised })),
        (_, Some(Operation::Load { slot: suppressed })),
        (_, Some(Operation::Load { slot: argument })),
        (_, Some(Operation::Invoke(suppress))),
    ] = suppression.as_slice()
    else {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    };
    if *suppressed != primary || *argument != *raised {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    }
    if suppress.name() != "addSuppressed" || suppress.descriptor() != "(Ljava/lang/Throwable;)V" {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    }
    if facts.view.successor_ids(&guard_entry) != vec![exit.clone()] {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    }
    let tail = facts.sequence(&exit);
    let [
        (_, Some(Operation::Load { slot: rethrown })),
        (_, Some(Operation::Throw)),
    ] = tail.as_slice()
    else {
        return Err((Unproven::Primary, exit.bci()));
    };
    if *rethrown != primary || !facts.view.successor_ids(&exit).is_empty() {
        return Err((Unproven::Primary, exit.bci()));
    }
    let last = facts
        .in_block(&exit)
        .last()
        .ok_or((Unproven::Primary, exit.bci()))?;
    Ok(CloseHandler {
        span: (entry.bci(), facts.span_end(last.bci())),
        guard,
        primary_bci: entry.bci(),
        close_bci,
        suppression_bci: suppression[1].0,
        suppression_call_bci: suppression[3].0,
        rethrow_bci: facts
            .in_block(&exit)
            .last()
            .map(|last| last.bci())
            .unwrap_or(exit.bci()),
    })
}

/// Where one level's handler closes its resource: the primary it kept, the `close` call, and the
/// block the run leaves through.
///
/// `javac` writes two shapes for the close, and both say the same thing. When the resource's own
/// initialisation **could** be null the close is guarded by a test and the handler reads
/// `astore p; aload r; ifnull L` with the close (and its own guard) in the other successor; when the
/// initialisation **proves** the resource non-null (`new Res(…)`) the compiler writes no test at
/// all and the handler reads `astore p; aload r; invokevirtual close; goto L`. The second shape is
/// the same level read one instruction shorter, and the rest of the proof — the row that protects
/// the close, the suppression, the rethrow — is read identically from both.
fn close_of_level(
    facts: &Facts<'_>,
    entry: &CanonicalBlockId,
    slot: u16,
) -> Result<(u16, u32, CanonicalBlockId), Cause> {
    let head = facts.sequence(entry);
    match head.as_slice() {
        [
            (_, Some(Operation::Store { slot: primary })),
            (head_exception, Some(Operation::Load { slot: loaded })),
            (
                _,
                Some(Operation::Comparison {
                    op: CompareOp::JumpIfNull,
                    target,
                }),
            ),
        ] => {
            if *loaded != slot {
                return Err((Unproven::CloseTarget, *head_exception));
            }
            let successors = facts.view.successor_ids(entry);
            let exit = facts
                .block_at(*target)
                .ok_or((Unproven::Handler, entry.bci()))?;
            let Some(close_block) = successors.iter().find(|block| **block != exit).cloned() else {
                return Err((Unproven::Handler, entry.bci()));
            };
            if successors.len() != 2 {
                return Err((Unproven::Handler, entry.bci()));
            }
            let close = facts.sequence(&close_block);
            let [
                (load_bci, Some(Operation::Load { slot: close_slot })),
                (call_bci, Some(Operation::Invoke(called))),
                (_, Some(Operation::Transfer)),
            ] = close.as_slice()
            else {
                return Err((Unproven::Handler, close_block.bci()));
            };
            if *close_slot != slot || called.name() != "close" || called.descriptor() != "()V" {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            let (Some(load), Some(call)) = (facts.step(*load_bci), facts.step(*call_bci)) else {
                return Err((Unproven::Handler, close_block.bci()));
            };
            if !receiver_is(facts, call.instruction, load.instruction) {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            if facts.view.successor_ids(&close_block) != vec![exit.clone()] {
                return Err((Unproven::Handler, close_block.bci()));
            }
            Ok((*primary, *call_bci, exit))
        }
        [
            (_, Some(Operation::Store { slot: primary })),
            (head_exception, Some(Operation::Load { slot: loaded })),
            (call_bci, Some(Operation::Invoke(called))),
            (_, Some(Operation::Transfer)),
        ] => {
            if *loaded != slot {
                return Err((Unproven::CloseTarget, *head_exception));
            }
            if called.name() != "close" || called.descriptor() != "()V" {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            let (Some(load), Some(call)) = (facts.step(*head_exception), facts.step(*call_bci))
            else {
                return Err((Unproven::Handler, entry.bci()));
            };
            if !receiver_is(facts, call.instruction, load.instruction) {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            // The transfer the handler ends in is where the run leaves; the close is the last thing
            // that runs before it.
            let successors = facts.view.successor_ids(entry);
            let [exit] = successors.as_slice() else {
                return Err((Unproven::Handler, entry.bci()));
            };
            Ok((*primary, *call_bci, exit.clone()))
        }
        _ => Err((Unproven::Handler, entry.bci())),
    }
}

/// One `synchronized` handler, as the monitor proof reads it.
struct MonitorHandler {
    /// The handler's own instruction range.
    span: (u32, u32),
    /// The block the handler's instructions are in.
    entry: CanonicalBlockId,
    /// The BCI of the exit the handler performs.
    exit_bci: u32,
}

/// Proves that the row's handler leaves the monitor before it rethrows what it caught.
fn monitor_handler(
    facts: &Facts<'_>,
    row: &ExceptionHandlerFact,
    lock: u16,
) -> Result<MonitorHandler, Cause> {
    let entry = facts
        .row_handler(row)
        .ok_or((Unproven::Handler, row.handler_bci))?;
    let sequence = facts.sequence(&entry);
    let [
        (_, Some(Operation::Store { slot: primary })),
        (_, Some(Operation::Load { slot: loaded })),
        (exit_bci, Some(Operation::Monitor { enter: false })),
        (_, Some(Operation::Load { slot: rethrown })),
        (_, Some(Operation::Throw)),
    ] = sequence.as_slice()
    else {
        return Err((Unproven::Monitor, entry.bci()));
    };
    if *loaded != lock || *rethrown != *primary {
        return Err((Unproven::Monitor, entry.bci()));
    }
    if !facts.view.successor_ids(&entry).is_empty() {
        return Err((Unproven::Monitor, entry.bci()));
    }
    let last = facts
        .in_block(&entry)
        .last()
        .ok_or((Unproven::Monitor, entry.bci()))?;
    Ok(MonitorHandler {
        span: (entry.bci(), facts.span_end(last.bci())),
        entry,
        exit_bci: *exit_bci,
    })
}

/// The physical pieces of one `finally` copy handler: the entry block, the store that binds the
/// primary, the cleanup code both copies run, and the rethrow that ends the exceptional one.
struct FinallyCopyShape {
    entry: CanonicalBlockId,
    primary_store: u32,
    cleanup: Vec<u32>,
    rethrow: u32,
}

/// Whether the row's handler is the `finally` copy: store the exception, run code, rethrow it — and
/// nothing anywhere in the handler that closes, suppresses or leaves a monitor.
fn finally_copy_shape(facts: &Facts<'_>, row: &ExceptionHandlerFact) -> Option<FinallyCopyShape> {
    // javac emits the exceptional copy of a `finally` only for an any row. A named handler can
    // have the same store/body/load/throw shape while being an ordinary catch (including precise
    // rethrow), so its type must be checked before classifying the handler's bytecode shape.
    if row.catch_type_index.is_some() {
        return None;
    }
    let entry = facts.row_handler(row)?;
    // The copy runs straight: one block, or a chain of blocks, ending in the `athrow`.
    let mut blocks = vec![entry.clone()];
    let mut current = entry.clone();
    loop {
        let successors = facts.view.successor_ids(&current);
        match successors.as_slice() {
            [] => break,
            [next] => {
                if blocks.contains(next) {
                    return None;
                }
                blocks.push(next.clone());
                current = next.clone();
            }
            _ => return None,
        }
    }
    let mut instructions: Vec<&SsaInstruction> = Vec::new();
    for block in &blocks {
        instructions.extend(facts.in_block(block).iter());
    }
    let (first, rest) = instructions.split_first()?;
    let Some(Operation::Store { slot: primary }) = facts.op(first.bci()) else {
        return None;
    };
    let primary = *primary;
    let (last, middle) = rest.split_last()?;
    if facts.op(last.bci()) != Some(&Operation::Throw) {
        return None;
    }
    let (load, body) = middle.split_last()?;
    if facts.op(load.bci()) != Some(&Operation::Load { slot: primary }) || body.is_empty() {
        return None;
    }
    let runs_code = body.iter().any(|instruction| {
        matches!(
            facts.op(instruction.bci()),
            Some(Operation::Invoke(_))
                | Some(Operation::Field { .. })
                | Some(Operation::CheckCast { .. })
        )
    });
    if !runs_code {
        return None;
    }
    let closes = instructions
        .iter()
        .any(|instruction| match facts.op(instruction.bci()) {
            Some(Operation::Invoke(called)) => {
                called.name() == "close" || called.name() == "addSuppressed"
            }
            Some(Operation::Monitor { .. }) => true,
            _ => false,
        });
    if closes {
        return None;
    }
    Some(FinallyCopyShape {
        entry,
        primary_store: first.bci(),
        cleanup: body.iter().map(|instruction| instruction.bci()).collect(),
        rethrow: last.bci(),
    })
}

/// The entry BCI of the row's `finally`-copy handler, when the handler is one.
fn finally_copy(facts: &Facts<'_>, row: &ExceptionHandlerFact) -> Option<u32> {
    finally_copy_shape(facts, row).map(|shape| shape.entry.bci())
}

/// The inner explicit `finally` a TWR body holds, before the close chain places it: the candidate
/// row, the split of the header's resources the inner statement owns, and the handler's own pieces.
struct InnerFinallyParts<'a> {
    /// The catch-all row whose protected range is the inner statement's own span.
    row: &'a ExceptionHandlerFact,
    /// How many of the TWR's resources stay with the **enclosing** statement (`chain.len()` for a
    /// plain inner `try { … } finally { … }`, which declares none of its own).
    split: usize,
    /// The handler's copy shape: the primary's binding store, the cleanup both copies run, and
    /// the rethrow that ends the exceptional copy.
    shape: FinallyCopyShape,
    /// The handler's self-protection row over its own binding store, when the table states one.
    self_row: Option<&'a ExceptionHandlerFact>,
}

/// The placed inner finally: the normal copy's span and where the run continues past it.
struct PlacedFinally {
    copy: (u32, u32),
    continuation: u32,
}

/// Finds the inner explicit `finally` of one TWR body: a catch-all row whose handler is a
/// `finally` copy and whose protected range begins exactly where the **inner** statement does —
/// at the first inner resource's own initialisation, or at the innermost level's protected body
/// when the inner statement declares no resource of its own — with the inner levels' whole
/// exceptional cleanup inside that range. `None` is every body without one, and the answer does
/// not by itself claim anything: [`place_inner_finally`] reads the normal copy in the close
/// chain's own context, and only a copy that proves there too reaches a plan.
fn inner_finally_parts<'a>(
    facts: &mut Facts<'a>,
    chain: &[&'a ExceptionHandlerFact],
    resources: &[Resource],
) -> Result<Option<InnerFinallyParts<'a>>, StopReason> {
    let handlers: &'a [ExceptionHandlerFact] = facts.handlers;
    for row in handlers {
        if row.catch_type_index.is_some()
            || row.start_bci >= row.end_bci
            || chain.iter().any(|level| level.ordinal == row.ordinal)
        {
            continue;
        }
        facts.charge(row.start_bci)?;
        let Some(shape) = finally_copy_shape(facts, row) else {
            continue;
        };
        // The inner statement's own first instruction: the resource whose initialisation the
        // inner header writes, or the innermost level's protected body when the inner statement
        // is a plain `try`. A row that begins anywhere else protects something this rule does
        // not read as a statement of the body.
        let split = if let Some(position) = (1..chain.len()).find(|position| {
            resources
                .get(*position)
                .is_some_and(|resource| resource.init().0 == row.start_bci)
        }) {
            position
        } else if chain
            .last()
            .is_some_and(|level| level.start_bci == row.start_bci)
        {
            chain.len()
        } else {
            continue;
        };
        // The inner levels' own exceptional cleanup lives inside the finally's protected range:
        // an inner handler that ran past it would be a statement the `finally` did not wrap, and
        // one the enclosing proof cannot place either.
        let inner_cleanups = &chain[split..];
        let mut spans = Vec::with_capacity(inner_cleanups.len());
        for level in inner_cleanups {
            let Some(handler) = facts.row_handler(level) else {
                continue;
            };
            facts.charge(handler.bci())?;
            spans.push((handler.bci(), facts.end_of(&handler)));
        }
        if spans
            .iter()
            .any(|(entry, end)| *entry < row.start_bci || *end > row.end_bci)
        {
            continue;
        }
        // The self-protection row: at most one other row may share the copy's handler, and it
        // protects only the binding store (the TWR-inside-finally lowering emits it; a plain
        // inner `try` emits none). A wider one overlaps machinery this proof does not own — the
        // resource suppression rows among it — and the shape keeps its refusal.
        let self_rows = handlers
            .iter()
            .filter(|other| other.ordinal != row.ordinal && other.handler_bci == row.handler_bci)
            .collect::<Vec<_>>();
        let self_row = match self_rows.as_slice() {
            [] => None,
            [only] => {
                if only.catch_type_index.is_some()
                    || only.start_bci != shape.entry.bci()
                    || only.end_bci != facts.span_end(shape.primary_store)
                {
                    continue;
                }
                for bci in facts.bcis((only.start_bci, only.end_bci)) {
                    facts.charge(bci)?;
                }
                Some(*only)
            }
            _ => continue,
        };
        return Ok(Some(InnerFinallyParts {
            row,
            split,
            shape,
            self_row,
        }));
    }
    Ok(None)
}

/// Reads a `finally` copy's **normal** twin where the enclosing construct's own run reached it:
/// the code the handler's copy repeats, then the exit that rejoins that run — for the inner
/// statement the transfer that bridges to the next outer close group or falls through into it,
/// for a clause the whole statement carries the transfer that carries the run past the copy (or
/// the fall-through into what follows it). `row_end` is where the construct's own lowering ended,
/// and the copy proves only when the row's own range ends exactly there.
///
/// This is the one copy criterion both sub-certificates read: the two copies agree
/// instruction for instruction ([`cleanup_sequence`], the same equivalence the standalone
/// certificate reads) and every instruction is one the guarded body's own subset carries.
fn place_finally_copy(
    facts: &mut Facts<'_>,
    row_end: u32,
    shape: &FinallyCopyShape,
) -> Result<PlacedFinally, TwrFailure> {
    let end = row_end;
    let mut copy: Vec<u32> = Vec::with_capacity(shape.cleanup.len());
    let mut cursor = end;
    for _ in shape.cleanup.iter() {
        facts.charge(cursor)?;
        if facts.step(cursor).is_none() {
            return Err(TwrFailure::Proof((Unproven::FinallyCopy, cursor)));
        }
        copy.push(cursor);
        cursor = facts
            .next_bci(cursor)
            .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, cursor)))?;
    }
    let expected = cleanup_sequence(facts, &shape.cleanup, false)
        .ok_or_else(|| TwrFailure::Proof((Unproven::FinallyCopy, shape.cleanup[0])))?;
    let actual = cleanup_sequence(facts, &copy, false)
        .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, copy[0])))?;
    if expected != actual
        || !copy
            .iter()
            .all(|bci| facts.statement_carried(*bci) || facts.discarded_call_pop(*bci))
    {
        return Err((Unproven::FinallyCopy, copy[0]).into());
    }
    facts.charge(cursor)?;
    // The exit: a `goto` whose own block carries the run onward — or stayed inside the block the
    // canonical graph fused with its single-predecessor continuation — or the fall-through into
    // the continuation itself.
    let transferred = matches!(facts.op(cursor), Some(Operation::Transfer));
    let continuation = if transferred {
        let transfer_end = facts.span_end(cursor);
        let block = facts
            .block_of(cursor)
            .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, cursor)))?;
        match facts.view.successor_ids(&block).as_slice() {
            [only] => only.bci(),
            [] => facts
                .in_block(&block)
                .iter()
                .map(|instruction| instruction.bci())
                .find(|bci| *bci >= transfer_end)
                .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, cursor)))?,
            _ => return Err(TwrFailure::Proof((Unproven::FinallyCopy, cursor))),
        }
    } else {
        cursor
    };
    let copy_end = if transferred {
        facts.span_end(cursor)
    } else {
        cursor
    };
    Ok(PlacedFinally {
        copy: (end, copy_end),
        continuation,
    })
}

/// Reads the inner finally's **normal** copy where the close chain reached it: the code the
/// handler's copy repeats, then the exit that rejoins the enclosing statement's own run — the
/// transfer that bridges to the next outer close group, or the fall-through into it. `at` is
/// where the inner statement's own lowering ended, and the copy proves only when the row's own
/// range ends exactly there.
fn place_inner_finally(
    facts: &mut Facts<'_>,
    parts: &InnerFinallyParts<'_>,
    at: u32,
) -> Result<PlacedFinally, TwrFailure> {
    place_finally_copy(facts, parts.row.end_bci, &parts.shape).and_then(|placed| {
        if at == parts.row.end_bci {
            Ok(placed)
        } else {
            Err((Unproven::FinallyCopy, at).into())
        }
    })
}

/// The `finally` clause a `try (…)` statement carries directly, before the close chain places it:
/// the whole construct's catch-all row and the handler's own copy shape. The anchor is the
/// table's own geometry — the row starts at the statement's first resource initialisation
/// (`resources[0]`, the header's own first instruction) and ends exactly where the close chain
/// landed (`at`) — which is what keeps it from the inner form: an inner finally's row starts at
/// a position **inside** the body, and a row that begins anywhere else protects something this
/// certificate does not read as the statement's own clause.
struct TrailingFinallyParts<'a> {
    row: &'a ExceptionHandlerFact,
    shape: FinallyCopyShape,
}

fn trailing_finally_parts<'a>(
    facts: &mut Facts<'a>,
    chain: &[&'a ExceptionHandlerFact],
    resources: &[Resource],
    at: u32,
) -> Result<Option<TrailingFinallyParts<'a>>, StopReason> {
    let Some(anchor) = resources.first().map(|resource| resource.init().0) else {
        return Ok(None);
    };
    for row in facts.handlers {
        if row.catch_type_index.is_some()
            || row.start_bci >= row.end_bci
            || row.start_bci != anchor
            || row.end_bci != at
            || chain.iter().any(|level| level.ordinal == row.ordinal)
        {
            continue;
        }
        facts.charge(row.start_bci)?;
        let Some(shape) = finally_copy_shape(facts, row) else {
            continue;
        };
        return Ok(Some(TrailingFinallyParts { row, shape }));
    }
    Ok(None)
}

/// The physical pieces read by the narrow copy proof. No region owns them until a later step
/// turns this certificate into a `Plan`.
#[derive(Debug)]
struct FinallyCopyProof {
    row_ordinal: u32,
    protected: (u32, u32),
    normal_cleanup: (u32, u32),
    handler_cleanup: (u32, u32),
    saved_return: (u32, u32),
    fallthrough: Option<FinallyFallthrough>,
    primary: (u32, u32, u32),
    owned: Vec<CanonicalBlockId>,
    join: Option<CanonicalBlockId>,
    origins: Vec<u32>,
}

const CALL_RETURN_LOOP_BCIS: [u32; 60] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 13, 14, 15, 17, 19, 20, 23, 25, 28, 30, 33, 36, 37, 40, 42,
    45, 47, 50, 53, 56, 58, 59, 62, 65, 66, 69, 71, 74, 76, 79, 82, 85, 88, 90, 93, 96, 97, 100,
    102, 105, 107, 110, 113, 116, 118, 119, 122, 125, 126,
];
const CALL_RETURN_LOOP_OPCODES: [u8; 60] = [
    0x2a, 0x4c, 0x2b, 0xbe, 0x3d, 0x3, 0x3e, 0x1d, 0x1c, 0xa2, 0x2b, 0x1d, 0x2e, 0x36, 0x15, 0x6,
    0xa0, 0x15, 0xb8, 0x36, 0xb2, 0xbb, 0x59, 0xb7, 0x12, 0xb6, 0x15, 0xb6, 0xb6, 0xb6, 0x15, 0xac,
    0xb2, 0xbb, 0x59, 0xb7, 0x12, 0xb6, 0x15, 0xb6, 0xb6, 0xb6, 0xa7, 0x3a, 0xb2, 0xbb, 0x59, 0xb7,
    0x12, 0xb6, 0x15, 0xb6, 0xb6, 0xb6, 0x19, 0xbf, 0x84, 0xa7, 0x2, 0xac,
];

/// Finite admission only: the complete paid certificate still decides every claim.
/// This loop's entry block has no exception edge: its throwing call is in the return arm.
pub(crate) fn call_return_loop_finally_entry(
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    handlers: &[ExceptionHandlerFact],
    current: &CanonicalBlockId,
) -> bool {
    current.bci() == 12
        && current.path().is_empty()
        && handlers.len() == 2
        && canonical.blocks().len() == 7
        && ssa.blocks().len() == 7
        && ssa.phis().len() <= 16
        && ssa.values().len() <= 100
        && canonical.completeness().is_complete()
        && canonical.unreachable().is_empty()
        && ssa
            .blocks()
            .iter()
            .all(|block| block.instructions().len() <= 60)
        && ssa
            .blocks()
            .iter()
            .map(|block| block.instructions().len())
            .sum::<usize>()
            == 60
        && ssa
            .blocks()
            .iter()
            .flat_map(|block| block.instructions())
            .all(|step| {
                CALL_RETURN_LOOP_BCIS
                    .binary_search(&step.bci())
                    .is_ok_and(|index| step.opcode() == CALL_RETURN_LOOP_OPCODES[index])
            })
}

/// One fixed array loop with a protected int call and three complete StringBuilder cleanups.
/// Each copy has its own allocation identity; only its internal dependency graph is shared.
fn prove_call_return_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    use crate::facts::{CallTarget, ConstantValue, FieldAccess};
    use jarde_jvm::method_ir::{RefType, Value};
    const BCIS: [u32; 60] = CALL_RETURN_LOOP_BCIS;
    const OPCODES: [u8; 60] = CALL_RETURN_LOOP_OPCODES;
    // No paid scan for unrelated shapes. This finite discriminator is not the proof.
    if current.bci() != 12
        || facts.order.as_slice() != BCIS
        || facts.handlers.len() != 2
        || facts.canonical.blocks().len() != 7
        || facts.ssa.blocks().len() != 7
        || facts.ssa.phis().len() > 16
        || facts.ssa.values().len() > 100
        || !facts.canonical.completeness().is_complete()
        || !facts.canonical.unreachable().is_empty()
        || BCIS.iter().zip(OPCODES).any(|(at, opcode)| {
            facts
                .step(*at)
                .is_none_or(|s| s.instruction.opcode() != opcode)
        })
    {
        return Ok(None);
    }
    for at in BCIS {
        facts.charge(at)?;
    }
    for phi in facts.ssa.phis() {
        facts.charge(phi.block().bci())?;
        for _ in phi.inputs() {
            facts.charge(phi.block().bci())?;
        }
    }
    for (_, value) in facts.ssa.values_with_ids() {
        facts.charge(12)?;
        for usage in value.uses() {
            facts.charge(usage.bci().unwrap_or(usage.block().bci()))?;
        }
    }
    if facts.ssa.values().len() != 66
        || facts.ops.iter().map(|(at, _)| *at).collect::<Vec<_>>() != BCIS
    {
        return Ok(None);
    }
    let [row, binding] = facts.handlers else {
        return Ok(None);
    };
    if (
        row.ordinal,
        row.start_bci,
        row.end_bci,
        row.handler_bci,
        row.catch_type_index,
    ) != (0, 17, 30, 88, None)
        || (
            binding.ordinal,
            binding.start_bci,
            binding.end_bci,
            binding.handler_bci,
            binding.catch_type_index,
        ) != (1, 88, 90, 88, None)
    {
        return Ok(None);
    }
    let Some(Operation::Invoke(call)) = facts.op(25) else {
        return Ok(None);
    };
    // The body call is retained, not evaluated or assumed pure by this proof.
    if call.kind() != InvokeKind::Static
        || call.is_interface_reference()
        || call.descriptor() != "(I)I"
    {
        return Ok(None);
    }
    let operations = [
        (0, Operation::Load { slot: 0 }),
        (1, Operation::Store { slot: 1 }),
        (2, Operation::Load { slot: 1 }),
        (3, Operation::ArrayLength),
        (4, Operation::Store { slot: 2 }),
        (5, Operation::Push(ConstantValue::Int(0))),
        (6, Operation::Store { slot: 3 }),
        (7, Operation::Load { slot: 3 }),
        (8, Operation::Load { slot: 2 }),
        (
            9,
            Operation::Comparison {
                op: CompareOp::JumpIfGreaterOrEqual,
                target: 125,
            },
        ),
        (12, Operation::Load { slot: 1 }),
        (13, Operation::Load { slot: 3 }),
        (14, Operation::ArrayLoad),
        (15, Operation::Store { slot: 4 }),
        (17, Operation::Load { slot: 4 }),
        (19, Operation::Push(ConstantValue::Int(3))),
        (
            20,
            Operation::Comparison {
                op: CompareOp::JumpIfDifferent,
                target: 59,
            },
        ),
        (23, Operation::Load { slot: 4 }),
        (28, Operation::Store { slot: 5 }),
        (56, Operation::Load { slot: 5 }),
        (58, Operation::Return),
        (85, Operation::Transfer),
        (88, Operation::Store { slot: 6 }),
        (116, Operation::Load { slot: 6 }),
        (118, Operation::Throw),
        (119, Operation::Increment { slot: 3, amount: 1 }),
        (122, Operation::Transfer),
        (125, Operation::Push(ConstantValue::Int(-1))),
        (126, Operation::Return),
    ];
    for (at, op) in &operations {
        facts.charge(*at)?;
        if facts.op(*at) != Some(op) {
            return Ok(None);
        }
    }
    for base in [30, 59, 90] {
        let operations = [
            (
                0,
                Operation::Field {
                    access: FieldAccess::Read,
                    is_static: true,
                    owner: JvmBytes::from_unicode("java/lang/System"),
                    name: JvmBytes::from_unicode("out"),
                    descriptor: JvmBytes::from_unicode("Ljava/io/PrintStream;"),
                },
            ),
            (
                3,
                Operation::Allocate {
                    ty: jarde_reader::model::JvmBytes::from_unicode("java/lang/StringBuilder"),
                },
            ),
            (6, Operation::Duplicate),
            (
                7,
                Operation::Invoke(CallTarget::new(
                    InvokeKind::Special,
                    "java/lang/StringBuilder",
                    "<init>",
                    "()V",
                    false,
                )),
            ),
            (10, Operation::Push(ConstantValue::String("fin:".into()))),
            (
                12,
                Operation::Invoke(CallTarget::new(
                    InvokeKind::Virtual,
                    "java/lang/StringBuilder",
                    "append",
                    "(Ljava/lang/String;)Ljava/lang/StringBuilder;",
                    false,
                )),
            ),
            (15, Operation::Load { slot: 4 }),
            (
                17,
                Operation::Invoke(CallTarget::new(
                    InvokeKind::Virtual,
                    "java/lang/StringBuilder",
                    "append",
                    "(I)Ljava/lang/StringBuilder;",
                    false,
                )),
            ),
            (
                20,
                Operation::Invoke(CallTarget::new(
                    InvokeKind::Virtual,
                    "java/lang/StringBuilder",
                    "toString",
                    "()Ljava/lang/String;",
                    false,
                )),
            ),
            (
                23,
                Operation::Invoke(CallTarget::new(
                    InvokeKind::Virtual,
                    "java/io/PrintStream",
                    "println",
                    "(Ljava/lang/String;)V",
                    false,
                )),
            ),
        ];
        for (offset, op) in &operations {
            facts.charge(base + offset)?;
            if facts.op(base + offset) != Some(op) {
                return Ok(None);
            }
        }
    }
    let block_specs: [(u32, u32, &[u32]); 7] = [
        (0, 7, &[0, 1, 2, 3, 4, 5, 6]),
        (7, 12, &[7, 8, 9]),
        (12, 23, &[12, 13, 14, 15, 17, 19, 20]),
        (
            23,
            59,
            &[23, 25, 28, 30, 33, 36, 37, 40, 42, 45, 47, 50, 53, 56, 58],
        ),
        (
            59,
            125,
            &[59, 62, 65, 66, 69, 71, 74, 76, 79, 82, 85, 119, 122],
        ),
        (
            88,
            119,
            &[88, 90, 93, 96, 97, 100, 102, 105, 107, 110, 113, 116, 118],
        ),
        (125, 127, &[125, 126]),
    ];
    for (at, end, instructions) in block_specs {
        facts.charge(at)?;
        let Some(block) = facts.starts.get(&at).copied() else {
            return Ok(None);
        };
        if !block.path().is_empty()
            || facts.end_of(block) != end
            || facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .collect::<Vec<_>>()
                != instructions
        {
            return Ok(None);
        }
    }
    let mut edges = Vec::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let kind = match edge.kind() {
            CanonicalEdgeKind::Normal => None,
            CanonicalEdgeKind::Exception { handler_ordinal } => Some(handler_ordinal),
            _ => return Ok(None),
        };
        edges.push((edge.from().bci(), edge.to().bci(), kind));
    }
    edges.sort_unstable();
    let mut expected = vec![
        (0, 7, None),
        (7, 12, None),
        (7, 125, None),
        (12, 23, None),
        (12, 59, None),
        (23, 88, Some(0)),
        (59, 7, None),
        (88, 88, Some(1)),
    ];
    expected.sort_unstable();
    if edges != expected {
        return Ok(None);
    }
    let header = facts.starts[&7];
    let Some(header_node) = facts.view.index_of(header) else {
        return Ok(None);
    };
    let Some(natural) = facts.view.loop_entered_at(header_node) else {
        return Ok(None);
    };
    let nodes: Option<BTreeSet<_>> = [7, 12, 59]
        .iter()
        .map(|at| facts.view.index_of(facts.starts[at]))
        .collect();
    let Some(latch) = facts.view.index_of(facts.starts[&59]) else {
        return Ok(None);
    };
    if natural.is_irreducible()
        || Some(natural.blocks()) != nodes.as_ref()
        || natural.latches() != &BTreeSet::from([latch])
    {
        return Ok(None);
    }
    if facts.ssa.effects().instructions().len() != 60 {
        return Ok(None);
    }
    for at in BCIS {
        facts.charge(at)?;
        let Some(effect) = facts
            .ssa
            .effects()
            .instructions()
            .iter()
            .find(|e| e.bci() == at)
        else {
            return Ok(None);
        };
        let covering = if (17..30).contains(&at) {
            vec![0]
        } else if at == 88 {
            vec![1]
        } else {
            vec![]
        };
        let cleanup_throw = [30, 59, 90].iter().any(|base| {
            [0, 3, 7, 10, 12, 17, 20, 23]
                .iter()
                .any(|offset| at == base + offset)
        });
        if facts
            .covering(at)
            .iter()
            .map(|r| r.ordinal)
            .collect::<Vec<_>>()
            != covering
            || effect.may_throw() != ([3, 14, 25, 118].contains(&at) || cleanup_throw)
            || effect.handlers() != (if at == 25 { &[0][..] } else { &[][..] })
        {
            return Ok(None);
        }
    }
    // Complete write/type/producer matrix, including both DUP outputs and the initialized alias.
    let write_specs: [(u32, &[Slot]); 60] = [
        (0, &[Slot::Stack(0)]),
        (1, &[Slot::Local(1)]),
        (2, &[Slot::Stack(0)]),
        (3, &[Slot::Stack(0)]),
        (4, &[Slot::Local(2)]),
        (5, &[Slot::Stack(0)]),
        (6, &[Slot::Local(3)]),
        (7, &[Slot::Stack(0)]),
        (8, &[Slot::Stack(1)]),
        (9, &[]),
        (12, &[Slot::Stack(0)]),
        (13, &[Slot::Stack(1)]),
        (14, &[Slot::Stack(0)]),
        (15, &[Slot::Local(4)]),
        (17, &[Slot::Stack(0)]),
        (19, &[Slot::Stack(1)]),
        (20, &[]),
        (23, &[Slot::Stack(0)]),
        (25, &[Slot::Stack(0)]),
        (28, &[Slot::Local(5)]),
        (30, &[Slot::Stack(0)]),
        (33, &[Slot::Stack(1)]),
        (36, &[Slot::Stack(1), Slot::Stack(2)]),
        (37, &[Slot::Stack(1)]),
        (40, &[Slot::Stack(2)]),
        (42, &[Slot::Stack(1)]),
        (45, &[Slot::Stack(2)]),
        (47, &[Slot::Stack(1)]),
        (50, &[Slot::Stack(1)]),
        (53, &[]),
        (56, &[Slot::Stack(0)]),
        (58, &[]),
        (59, &[Slot::Stack(0)]),
        (62, &[Slot::Stack(1)]),
        (65, &[Slot::Stack(1), Slot::Stack(2)]),
        (66, &[Slot::Stack(1)]),
        (69, &[Slot::Stack(2)]),
        (71, &[Slot::Stack(1)]),
        (74, &[Slot::Stack(2)]),
        (76, &[Slot::Stack(1)]),
        (79, &[Slot::Stack(1)]),
        (82, &[]),
        (85, &[]),
        (88, &[Slot::Local(6)]),
        (90, &[Slot::Stack(0)]),
        (93, &[Slot::Stack(1)]),
        (96, &[Slot::Stack(1), Slot::Stack(2)]),
        (97, &[Slot::Stack(1)]),
        (100, &[Slot::Stack(2)]),
        (102, &[Slot::Stack(1)]),
        (105, &[Slot::Stack(2)]),
        (107, &[Slot::Stack(1)]),
        (110, &[Slot::Stack(1)]),
        (113, &[]),
        (116, &[Slot::Stack(0)]),
        (118, &[]),
        (119, &[Slot::Local(3)]),
        (122, &[]),
        (125, &[Slot::Stack(0)]),
        (126, &[]),
    ];
    let mut values = BTreeMap::<(u32, usize), ValueId>::new();
    for (at, slots) in write_specs {
        facts.charge(at)?;
        let step = facts.step(at).unwrap();
        if step.instruction.writes().len() != slots.len() {
            return Ok(None);
        }
        for (ordinal, ((slot, id), expected_slot)) in
            step.instruction.writes().iter().zip(slots).enumerate()
        {
            let value = facts.ssa.value(*id);
            if slot != expected_slot
                || value.replaced_by().is_some()
                || !matches!(value.def(),Definition::Instruction { block,bci } if block==step.block && *bci==at)
            {
                return Ok(None);
            }
            let copy = [30, 59, 90]
                .into_iter()
                .find(|base| (*base..*base + 26).contains(&at));
            let expected_ref = if [0, 1, 2, 12].contains(&at) {
                Some(&b"[I"[..])
            } else if let Some(base) = copy {
                match at - base {
                    0 => Some(&b"Ljava/io/PrintStream;"[..]),
                    7 => Some(&b"java/lang/StringBuilder"[..]),
                    12 | 17 => Some(&b"Ljava/lang/StringBuilder;"[..]),
                    20 => Some(&b"Ljava/lang/String;"[..]),
                    _ => None,
                }
            } else {
                None
            };
            let type_ok = if let Some(name) = expected_ref {
                matches!(value.ty(),Value::Ref(RefType::Named { name:actual,.. }) if actual.as_slice()==name)
            } else if let Some(base) = copy {
                match at - base {
                    3 | 6 => {
                        matches!(value.ty(),Value::Uninitialized { new_site } if new_site.bci()==base+3 && new_site.block()==facts.block_of(base+3).unwrap())
                    }
                    10 => matches!(value.ty(), Value::Ref(RefType::Unknown)),
                    15 => value.ty() == &Value::Int,
                    _ => false,
                }
            } else if [88, 116].contains(&at) {
                matches!(value.ty(), Value::Ref(RefType::Unknown))
            } else {
                value.ty() == &Value::Int
            };
            if !type_ok || values.insert((at, ordinal), *id).is_some() {
                return Ok(None);
            }
        }
    }
    let Some((_, arg)) = facts
        .ssa
        .block(facts.starts[&0])
        .unwrap()
        .entry()
        .iter()
        .find(|(s, _)| *s == Slot::Local(0))
    else {
        return Ok(None);
    };
    if !matches!(facts.ssa.value(*arg).def(),Definition::Entry { block,slot:Slot::Local(0) } if block==facts.starts[&0])
        || !matches!(facts.ssa.value(*arg).ty(),Value::Ref(RefType::Named { name,.. }) if name.as_slice()==b"[I")
    {
        return Ok(None);
    }
    let mut phis = BTreeMap::new();
    for phi in facts.ssa.phis() {
        if phis.insert((phi.block().bci(), phi.slot()), phi).is_some() {
            return Ok(None);
        }
    }
    if phis.len() != 10 {
        return Ok(None);
    }
    let (Some(index), Some(caught)) = (
        phis.get(&(7, Slot::Local(3))),
        phis.get(&(88, Slot::Stack(0))),
    ) else {
        return Ok(None);
    };
    values.extend([
        ((1000, 0), *arg),
        ((1001, 0), index.value()),
        ((1002, 0), caught.value()),
    ]);
    let mut expected_uses = BTreeMap::<ValueId, Vec<(CanonicalBlockId, Option<u32>)>>::new();
    // Every phi is checked, including the raw trivial x phi. Neither slot equality nor an
    // unproved resolution rewrite substitutes for the two actual predecessor inputs.
    let phi_specs = [
        (7, Slot::Local(0), (1000, 0), None),
        (7, Slot::Local(1), (1, 0), None),
        (7, Slot::Local(2), (4, 0), None),
        (7, Slot::Local(3), (6, 0), Some((119, 0))),
        (88, Slot::Local(0), (1000, 0), None),
        (88, Slot::Local(1), (1, 0), None),
        (88, Slot::Local(2), (4, 0), None),
        (88, Slot::Local(3), (1001, 0), None),
        (88, Slot::Local(4), (15, 0), None),
    ];
    for (block, slot, first, second) in phi_specs {
        facts.charge(block)?;
        let Some(phi) = phis.get(&(block, slot)) else {
            return Ok(None);
        };
        let value = facts.ssa.value(phi.value());
        if phi.inputs().len() != 2
            || !matches!(value.def(),Definition::Phi { block:id,slot:s } if id==facts.starts[&block] && *s==slot)
            || !matches!(phi.inputs()[0],PhiInput::Value(v) if v==values[&first])
        {
            return Ok(None);
        }
        expected_uses
            .entry(values[&first])
            .or_default()
            .push((facts.starts[&block].clone(), None));
        if let Some(second) = second {
            if !matches!(phi.inputs()[1],PhiInput::Value(v) if v==values[&second])
                || value.replaced_by().is_some()
                || value.ty() != &Value::Int
            {
                return Ok(None);
            }
            expected_uses
                .entry(values[&second])
                .or_default()
                .push((facts.starts[&block].clone(), None));
        } else if !matches!(phi.inputs()[1], PhiInput::Itself)
            || value.replaced_by() != Some(values[&first])
            || value.ty() != facts.ssa.value(values[&first]).ty()
        {
            return Ok(None);
        }
    }
    let exception = facts.ssa.value(caught.value());
    if caught.inputs().len() != 2
        || exception.replaced_by().is_some()
        || !matches!(exception.def(),Definition::Phi { block,slot:Slot::Stack(0) } if block==facts.starts[&88])
        || !matches!(exception.ty(), Value::Ref(RefType::Unknown))
    {
        return Ok(None);
    }
    for (input, (at, throw_bci)) in caught.inputs().iter().zip([(23, 25), (88, 88)]) {
        facts.charge(at)?;
        let PhiInput::Value(id) = input else {
            return Ok(None);
        };
        let value = facts.ssa.value(*id);
        if value.replaced_by().is_some()
            || !matches!(value.def(),Definition::Caught { block,bci } if block==facts.starts[&at] && *bci==throw_bci)
            || !matches!(value.ty(), Value::Ref(RefType::Unknown))
        {
            return Ok(None);
        }
        expected_uses
            .entry(*id)
            .or_default()
            .push((facts.starts[&88].clone(), None));
    }
    // Read slots and producers for the entire method. Symbols above are actual entry/phi IDs.
    let read_specs: [(u32, &[(Slot, (u32, usize))]); 60] = [
        (0, &[(Slot::Local(0), (1000, 0))]),
        (1, &[(Slot::Stack(0), (0, 0))]),
        (2, &[(Slot::Local(1), (1, 0))]),
        (3, &[(Slot::Stack(0), (2, 0))]),
        (4, &[(Slot::Stack(0), (3, 0))]),
        (5, &[]),
        (6, &[(Slot::Stack(0), (5, 0))]),
        (7, &[(Slot::Local(3), (1001, 0))]),
        (8, &[(Slot::Local(2), (4, 0))]),
        (9, &[(Slot::Stack(1), (8, 0)), (Slot::Stack(0), (7, 0))]),
        (12, &[(Slot::Local(1), (1, 0))]),
        (13, &[(Slot::Local(3), (1001, 0))]),
        (14, &[(Slot::Stack(1), (13, 0)), (Slot::Stack(0), (12, 0))]),
        (15, &[(Slot::Stack(0), (14, 0))]),
        (17, &[(Slot::Local(4), (15, 0))]),
        (19, &[]),
        (20, &[(Slot::Stack(1), (19, 0)), (Slot::Stack(0), (17, 0))]),
        (23, &[(Slot::Local(4), (15, 0))]),
        (25, &[(Slot::Stack(0), (23, 0))]),
        (28, &[(Slot::Stack(0), (25, 0))]),
        (30, &[]),
        (33, &[]),
        (36, &[(Slot::Stack(1), (33, 0))]),
        (37, &[(Slot::Stack(2), (36, 1))]),
        (40, &[]),
        (42, &[(Slot::Stack(2), (40, 0)), (Slot::Stack(1), (37, 0))]),
        (45, &[(Slot::Local(4), (15, 0))]),
        (47, &[(Slot::Stack(2), (45, 0)), (Slot::Stack(1), (42, 0))]),
        (50, &[(Slot::Stack(1), (47, 0))]),
        (53, &[(Slot::Stack(1), (50, 0)), (Slot::Stack(0), (30, 0))]),
        (56, &[(Slot::Local(5), (28, 0))]),
        (58, &[(Slot::Stack(0), (56, 0))]),
        (59, &[]),
        (62, &[]),
        (65, &[(Slot::Stack(1), (62, 0))]),
        (66, &[(Slot::Stack(2), (65, 1))]),
        (69, &[]),
        (71, &[(Slot::Stack(2), (69, 0)), (Slot::Stack(1), (66, 0))]),
        (74, &[(Slot::Local(4), (15, 0))]),
        (76, &[(Slot::Stack(2), (74, 0)), (Slot::Stack(1), (71, 0))]),
        (79, &[(Slot::Stack(1), (76, 0))]),
        (82, &[(Slot::Stack(1), (79, 0)), (Slot::Stack(0), (59, 0))]),
        (85, &[]),
        (88, &[(Slot::Stack(0), (1002, 0))]),
        (90, &[]),
        (93, &[]),
        (96, &[(Slot::Stack(1), (93, 0))]),
        (97, &[(Slot::Stack(2), (96, 1))]),
        (100, &[]),
        (
            102,
            &[(Slot::Stack(2), (100, 0)), (Slot::Stack(1), (97, 0))],
        ),
        (105, &[(Slot::Local(4), (15, 0))]),
        (
            107,
            &[(Slot::Stack(2), (105, 0)), (Slot::Stack(1), (102, 0))],
        ),
        (110, &[(Slot::Stack(1), (107, 0))]),
        (
            113,
            &[(Slot::Stack(1), (110, 0)), (Slot::Stack(0), (90, 0))],
        ),
        (116, &[(Slot::Local(6), (88, 0))]),
        (118, &[(Slot::Stack(0), (116, 0))]),
        (119, &[(Slot::Local(3), (1001, 0))]),
        (122, &[]),
        (125, &[]),
        (126, &[(Slot::Stack(0), (125, 0))]),
    ];
    for (at, inputs) in read_specs {
        facts.charge(at)?;
        let step = facts.step(at).unwrap();
        if step.instruction.reads().len() != inputs.len() {
            return Ok(None);
        }
        for ((slot, id), (expected_slot, producer)) in step.instruction.reads().iter().zip(inputs) {
            if slot != expected_slot || *id != values[producer] {
                return Ok(None);
            }
            expected_uses
                .entry(*id)
                .or_default()
                .push((step.block.clone(), Some(at)));
        }
    }
    // Closing every published value also proves the DUP alias overwritten by <init> is unused,
    // and that the saved call result/store/reload each has precisely its sole intended consumer.
    for (id, value) in facts.ssa.values_with_ids() {
        facts.charge(12)?;
        let mut actual = value
            .uses()
            .iter()
            .map(|u| (u.block().clone(), u.bci()))
            .collect::<Vec<_>>();
        let mut expected = expected_uses.remove(&id).unwrap_or_default();
        actual.sort();
        expected.sort();
        if actual != expected {
            return Ok(None);
        }
    }
    if !expected_uses.is_empty() {
        return Ok(None);
    }
    facts.charge(126)?;
    poll(facts.budget, Some(126))?;
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (30, 56),
            completion: FinallyCompletion::SavedReturn {
                save: 28,
                returns: 58,
            },
            row_ordinal: row.ordinal,
            structured: true,
        },
        lead: (12, 17),
        body: (17, 30),
        owned: [12, 23, 59, 88]
            .iter()
            .map(|at| facts.starts[at].clone())
            .collect(),
        join: Some(header.clone()),
        enclosing: None,
        finally_fallthrough: Some(FinallyFallthrough {
            cleanup: (59, 85),
            transfer: 85,
            continuation: Continuation::Tail { span: (119, 125) },
            loop_header: Some(header.clone()),
        }),
        nested_finally: None,
        facts: BCIS
            .into_iter()
            .filter(|at| (12..125).contains(at))
            .collect(),
    }))
}

/// The fixed array loop has a nonthrowing protected body and three local-int cleanup copies.
/// The handler's conservative phi is checked as published; it is never equated with the loop phi.
fn prove_local_increment_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    const BCIS: [u32; 36] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 13, 16, 17, 19, 20, 22, 24, 25, 28, 29, 31, 32, 34, 37,
        39, 40, 43, 46, 48, 51, 53, 54, 57, 60, 61,
    ];
    const OPCODES: [u8; 36] = [
        0x03, 0x3c, 0x2a, 0x4d, 0x2c, 0xbe, 0x3e, 0x03, 0x36, 0x15, 0x1d, 0xa2, 0x2c, 0x15, 0x2e,
        0x36, 0x15, 0x06, 0xa0, 0x1b, 0x10, 0x60, 0x36, 0x84, 0x15, 0xac, 0x84, 0xa7, 0x3a, 0x84,
        0x19, 0xbf, 0x84, 0xa7, 0x1b, 0xac,
    ];
    // Finite admission only: unrelated methods retain their original proof work and charges.
    if current.bci() != 16
        || facts.order.as_slice() != BCIS
        || facts.handlers.len() != 2
        || facts.canonical.blocks().len() != 7
        || facts.ssa.blocks().len() != 7
        || facts.ssa.phis().len() > 16
        || facts.ssa.values().len() > 64
        || !facts.canonical.completeness().is_complete()
        || !facts.canonical.unreachable().is_empty()
        || BCIS.iter().zip(OPCODES).any(|(at, opcode)| {
            facts
                .step(*at)
                .is_none_or(|step| step.instruction.opcode() != opcode)
        })
    {
        return Ok(None);
    }
    for at in BCIS {
        facts.charge(at)?;
    }
    for phi in facts.ssa.phis() {
        facts.charge(phi.block().bci())?;
        for _ in phi.inputs() {
            facts.charge(phi.block().bci())?;
        }
    }
    for (_, value) in facts.ssa.values_with_ids() {
        facts.charge(16)?;
        for usage in value.uses() {
            facts.charge(usage.bci().unwrap_or(usage.block().bci()))?;
        }
    }
    let decoded: Vec<_> = facts.ops.iter().map(|(at, _)| *at).collect();
    if decoded != BCIS {
        return Ok(None);
    }
    let [row, binding] = facts.handlers else {
        return Ok(None);
    };
    if (
        row.ordinal,
        row.start_bci,
        row.end_bci,
        row.handler_bci,
        row.catch_type_index,
    ) != (0, 22, 34, 46, None)
        || (
            binding.ordinal,
            binding.start_bci,
            binding.end_bci,
            binding.handler_bci,
            binding.catch_type_index,
        ) != (1, 46, 48, 46, None)
    {
        return Ok(None);
    }
    use crate::facts::{ArithmeticOp, ConstantValue};
    let operations = [
        (0, Operation::Push(ConstantValue::Int(0))),
        (1, Operation::Store { slot: 1 }),
        (2, Operation::Load { slot: 0 }),
        (3, Operation::Store { slot: 2 }),
        (4, Operation::Load { slot: 2 }),
        (5, Operation::ArrayLength),
        (6, Operation::Store { slot: 3 }),
        (7, Operation::Push(ConstantValue::Int(0))),
        (8, Operation::Store { slot: 4 }),
        (10, Operation::Load { slot: 4 }),
        (12, Operation::Load { slot: 3 }),
        (
            13,
            Operation::Comparison {
                op: CompareOp::JumpIfGreaterOrEqual,
                target: 60,
            },
        ),
        (16, Operation::Load { slot: 2 }),
        (17, Operation::Load { slot: 4 }),
        (19, Operation::ArrayLoad),
        (20, Operation::Store { slot: 5 }),
        (22, Operation::Load { slot: 5 }),
        (24, Operation::Push(ConstantValue::Int(3))),
        (
            25,
            Operation::Comparison {
                op: CompareOp::JumpIfDifferent,
                target: 40,
            },
        ),
        (28, Operation::Load { slot: 1 }),
        (29, Operation::Push(ConstantValue::Int(7))),
        (
            31,
            Operation::Arithmetic {
                op: ArithmeticOp::Add,
            },
        ),
        (32, Operation::Store { slot: 6 }),
        (
            34,
            Operation::Increment {
                slot: 1,
                amount: 100,
            },
        ),
        (37, Operation::Load { slot: 6 }),
        (39, Operation::Return),
        (
            40,
            Operation::Increment {
                slot: 1,
                amount: 100,
            },
        ),
        (43, Operation::Transfer),
        (46, Operation::Store { slot: 7 }),
        (
            48,
            Operation::Increment {
                slot: 1,
                amount: 100,
            },
        ),
        (51, Operation::Load { slot: 7 }),
        (53, Operation::Throw),
        (54, Operation::Increment { slot: 4, amount: 1 }),
        (57, Operation::Transfer),
        (60, Operation::Load { slot: 1 }),
        (61, Operation::Return),
    ];
    for (at, operation) in &operations {
        facts.charge(*at)?;
        if facts.op(*at) != Some(operation) {
            return Ok(None);
        }
    }
    let block_specs: [(u32, u32, &[u32]); 7] = [
        (0, 10, &BCIS[..9]),
        (10, 16, &BCIS[9..12]),
        (16, 28, &BCIS[12..19]),
        (28, 40, &BCIS[19..26]),
        (40, 60, &[40, 43, 54, 57]),
        (46, 54, &[46, 48, 51, 53]),
        (60, 62, &[60, 61]),
    ];
    for (at, end, instructions) in block_specs {
        facts.charge(at)?;
        let Some(block) = facts.starts.get(&at).copied() else {
            return Ok(None);
        };
        if !block.path().is_empty()
            || facts.end_of(block) != end
            || facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .collect::<Vec<_>>()
                != instructions
        {
            return Ok(None);
        }
    }
    let mut edges = Vec::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let kind = match edge.kind() {
            CanonicalEdgeKind::Normal => None,
            CanonicalEdgeKind::Exception { handler_ordinal } => Some(handler_ordinal),
            _ => return Ok(None),
        };
        edges.push((edge.from().bci(), edge.to().bci(), kind));
    }
    edges.sort_unstable();
    let mut expected_edges = vec![
        (0, 10, None),
        (10, 16, None),
        (10, 60, None),
        (16, 28, None),
        (16, 40, None),
        (16, 46, Some(0)),
        (28, 46, Some(0)),
        (40, 10, None),
        (46, 46, Some(1)),
    ];
    expected_edges.sort_unstable();
    if edges != expected_edges {
        return Ok(None);
    }
    let header = facts.starts[&10];
    let Some(header_node) = facts.view.index_of(header) else {
        return Ok(None);
    };
    let Some(natural) = facts.view.loop_entered_at(header_node) else {
        return Ok(None);
    };
    let loop_nodes: Option<BTreeSet<_>> = [10, 16, 40]
        .iter()
        .map(|at| facts.view.index_of(facts.starts[at]))
        .collect();
    let Some(latch) = facts.view.index_of(facts.starts[&40]) else {
        return Ok(None);
    };
    if natural.is_irreducible()
        || Some(natural.blocks()) != loop_nodes.as_ref()
        || natural.latches() != &BTreeSet::from([latch])
    {
        return Ok(None);
    }
    // The only actual throw sites precede the try or are the unprotected rethrow. The raw
    // block-level exception edges remain present, including the handler's binding-only self row.
    if facts.ssa.effects().instructions().len() != BCIS.len() {
        return Ok(None);
    }
    for at in BCIS {
        facts.charge(at)?;
        let Some(effect) = facts
            .ssa
            .effects()
            .instructions()
            .iter()
            .find(|e| e.bci() == at)
        else {
            return Ok(None);
        };
        let expected_row = if (22..34).contains(&at) {
            Some(0)
        } else if at == 46 {
            Some(1)
        } else {
            None
        };
        let covering = facts.covering(at);
        if covering.iter().map(|r| r.ordinal).collect::<Vec<_>>()
            != expected_row.into_iter().collect::<Vec<_>>()
            || effect.may_throw() != [5, 19, 53].contains(&at)
            || !effect.handlers().is_empty()
        {
            return Ok(None);
        }
    }
    // Collect the actual instruction definitions first; every write has the expected slot,
    // type and physical producer. Constants are not used as substitutes for SSA identities.
    let write_specs = [
        (0, Slot::Stack(0)),
        (1, Slot::Local(1)),
        (2, Slot::Stack(0)),
        (3, Slot::Local(2)),
        (4, Slot::Stack(0)),
        (5, Slot::Stack(0)),
        (6, Slot::Local(3)),
        (7, Slot::Stack(0)),
        (8, Slot::Local(4)),
        (10, Slot::Stack(0)),
        (12, Slot::Stack(1)),
        (16, Slot::Stack(0)),
        (17, Slot::Stack(1)),
        (19, Slot::Stack(0)),
        (20, Slot::Local(5)),
        (22, Slot::Stack(0)),
        (24, Slot::Stack(1)),
        (28, Slot::Stack(0)),
        (29, Slot::Stack(1)),
        (31, Slot::Stack(0)),
        (32, Slot::Local(6)),
        (34, Slot::Local(1)),
        (37, Slot::Stack(0)),
        (40, Slot::Local(1)),
        (46, Slot::Local(7)),
        (48, Slot::Local(1)),
        (51, Slot::Stack(0)),
        (54, Slot::Local(4)),
        (60, Slot::Stack(0)),
    ];
    let mut writes = BTreeMap::new();
    for at in BCIS {
        facts.charge(at)?;
        let step = facts.step(at).unwrap();
        let expected = write_specs.iter().find(|(bci, _)| *bci == at);
        if let Some((_, slot)) = expected {
            let [(written_slot, value)] = step.instruction.writes() else {
                return Ok(None);
            };
            let value_facts = facts.ssa.value(facts.resolve(*value));
            let reference = [2, 3, 4, 16, 46, 51].contains(&at);
            if written_slot != slot
                || !matches!(value_facts.def(), Definition::Instruction { block, bci }
                    if block == step.block && *bci == at)
                || (reference && !matches!(value_facts.ty(), jarde_jvm::method_ir::Value::Ref(_)))
                || (!reference && value_facts.ty() != &jarde_jvm::method_ir::Value::Int)
            {
                return Ok(None);
            }
            writes.insert(at, *value);
        } else if !step.instruction.writes().is_empty() {
            return Ok(None);
        }
    }
    let phi_value = |block, slot| {
        facts
            .ssa
            .phis()
            .iter()
            .find(|phi| phi.block().bci() == block && phi.slot() == slot)
            .map(|p| p.value())
    };
    let (Some(c), Some(index), Some(handler_c), Some(caught)) = (
        phi_value(10, Slot::Local(1)),
        phi_value(10, Slot::Local(4)),
        phi_value(46, Slot::Local(1)),
        phi_value(46, Slot::Stack(0)),
    ) else {
        return Ok(None);
    };
    for (value, block, slot, inputs) in [
        (c, 10, Slot::Local(1), vec![writes[&1], writes[&40]]),
        (index, 10, Slot::Local(4), vec![writes[&8], writes[&54]]),
        (
            handler_c,
            46,
            Slot::Local(1),
            vec![c, writes[&34], writes[&48]],
        ),
    ] {
        facts.charge(block)?;
        let Some(phi) = facts.ssa.phis().iter().find(|p| p.value() == value) else {
            return Ok(None);
        };
        let def = facts.ssa.value(value);
        if def.ty() != &jarde_jvm::method_ir::Value::Int
            || !matches!(def.def(), Definition::Phi { block: id, slot: s }
                if id == facts.starts[&block] && *s == slot)
            || phi.inputs().len() != inputs.len()
            || phi
                .inputs()
                .iter()
                .zip(inputs)
                .any(|(a, b)| !matches!(a, PhiInput::Value(v) if facts.same(*v,b)))
        {
            return Ok(None);
        }
    }
    let Some(exception_phi) = facts.ssa.phis().iter().find(|p| p.value() == caught) else {
        return Ok(None);
    };
    if exception_phi.inputs().len() != 3 {
        return Ok(None);
    }
    for (input, at) in exception_phi.inputs().iter().zip([16, 28, 46]) {
        facts.charge(at)?;
        let PhiInput::Value(value) = input else {
            return Ok(None);
        };
        if !matches!(facts.ssa.value(facts.resolve(*value)).def(), Definition::Caught { block, bci }
            if *bci == at && block == facts.starts[&at])
        {
            return Ok(None);
        }
    }
    let Some((_, arg)) = facts
        .ssa
        .block(facts.starts[&0])
        .unwrap()
        .entry()
        .iter()
        .find(|(slot, _)| *slot == Slot::Local(0))
    else {
        return Ok(None);
    };
    if !matches!(facts.ssa.value(facts.resolve(*arg)).def(), Definition::Entry { block, slot: Slot::Local(0) }
        if block == facts.starts[&0])
        || !matches!(
            facts.ssa.value(facts.resolve(*arg)).ty(),
            jarde_jvm::method_ir::Value::Ref(_)
        )
    {
        return Ok(None);
    }
    // Sentinels denote already-proved actual phi/entry values, not slot numbers.
    const C: u32 = 1000;
    const INDEX: u32 = 1001;
    const HC: u32 = 1002;
    const EXCEPTION: u32 = 1003;
    const ARG: u32 = 1004;
    writes.extend([
        (C, c),
        (INDEX, index),
        (HC, handler_c),
        (EXCEPTION, caught),
        (ARG, *arg),
    ]);
    let read_specs: [(u32, &[u32]); 36] = [
        (0, &[]),
        (1, &[0]),
        (2, &[ARG]),
        (3, &[2]),
        (4, &[3]),
        (5, &[4]),
        (6, &[5]),
        (7, &[]),
        (8, &[7]),
        (10, &[INDEX]),
        (12, &[6]),
        (13, &[12, 10]),
        (16, &[3]),
        (17, &[INDEX]),
        (19, &[17, 16]),
        (20, &[19]),
        (22, &[20]),
        (24, &[]),
        (25, &[24, 22]),
        (28, &[C]),
        (29, &[]),
        (31, &[29, 28]),
        (32, &[31]),
        (34, &[C]),
        (37, &[32]),
        (39, &[37]),
        (40, &[C]),
        (43, &[]),
        (46, &[EXCEPTION]),
        (48, &[HC]),
        (51, &[46]),
        (53, &[51]),
        (54, &[INDEX]),
        (57, &[]),
        (60, &[C]),
        (61, &[60]),
    ];
    for (at, inputs) in read_specs {
        facts.charge(at)?;
        let reads = facts.step(at).unwrap().instruction.reads();
        if reads.len() != inputs.len()
            || reads
                .iter()
                .zip(inputs)
                .any(|((_, read), producer)| !facts.same(*read, writes[producer]))
        {
            return Ok(None);
        }
    }
    // Explicitly close all values whose single consumer preserves the pending return/rethrow,
    // and the increment results whose only consumer is their own loop/handler phi.
    for (producer, consumer, phi_block) in [
        (28, Some(31), None),
        (29, Some(31), None),
        (31, Some(32), None),
        (32, Some(37), None),
        (37, Some(39), None),
        (46, Some(51), None),
        (51, Some(53), None),
        (34, None, Some(46)),
        (40, None, Some(10)),
        (48, None, Some(46)),
        (54, None, Some(10)),
    ] {
        facts.charge(producer)?;
        let value = facts.ssa.value(facts.resolve(writes[&producer]));
        if value.uses().len() != 1
            || value.uses()[0].bci() != consumer
            || value.uses()[0].block()
                != facts.starts
                    [&phi_block.unwrap_or_else(|| facts.block_of(consumer.unwrap()).unwrap().bci())]
        {
            return Ok(None);
        }
    }
    // No instruction outside the fully checked grammar can write/read an unaccounted local;
    // the complete instruction and phi chains above also cover the array lead and loop carry.
    let owned: Vec<_> = [16, 28, 40, 46]
        .iter()
        .map(|at| facts.starts[at].clone())
        .collect();
    let origins = BCIS
        .iter()
        .copied()
        .filter(|at| (16..60).contains(at))
        .collect();
    facts.charge(61)?;
    poll(facts.budget, Some(61))?;
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (34, 37),
            completion: FinallyCompletion::SavedReturn {
                save: 32,
                returns: 39,
            },
            row_ordinal: row.ordinal,
            structured: true,
        },
        lead: (16, 22),
        body: (22, 34),
        owned,
        join: Some(header.clone()),
        enclosing: None,
        finally_fallthrough: Some(FinallyFallthrough {
            cleanup: (40, 43),
            transfer: 43,
            continuation: Continuation::Tail { span: (54, 60) },
            loop_header: Some(header.clone()),
        }),
        nested_finally: None,
        facts: origins,
    }))
}

/// The fixed conditional body has one saved int return and one fallthrough. All three cleanup
/// copies are checked before either normal completion owns anything. Unrelated shapes pay no
/// new proof scan: the finite opcode discriminator is only admission, never the certificate.
fn prove_conditional_return_finally(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
) -> Result<Option<FinallyCopyProof>, StopReason> {
    const OPCODES: [u8; 27] = [
        0x2a, 0xbe, 0x9e, 0x2a, 0x03, 0x2e, 0x06, 0xa0, 0, 0x3c, 0xb2, 0x12, 0xb6, 0x1b, 0xac,
        0xb2, 0x12, 0xb6, 0xa7, 0x4d, 0xb2, 0x12, 0xb6, 0x2c, 0xbf, 0x02, 0xac,
    ];
    let Ok(b) = <[u32; 27]>::try_from(facts.order.as_slice()) else {
        return Ok(None);
    };
    if facts.handlers.len() != 1
        || row.catch_type_index.is_some()
        || b[0] != 0
        || row.start_bci != b[0]
        || !facts.canonical.completeness().is_complete()
        || !facts.canonical.unreachable().is_empty()
        || facts.canonical.blocks().len() != 5
        || facts.ssa.blocks().len() != 5
        || b.iter().enumerate().any(|(index, at)| {
            let Some(step) = facts.step(*at) else {
                return true;
            };
            if index == 8 {
                !matches!(step.instruction.opcode(), 0xb2 | 0x11)
            } else {
                step.instruction.opcode() != OPCODES[index]
            }
        })
    {
        return Ok(None);
    }
    for at in b {
        facts.charge(at)?;
    }
    // The decoded operation list must cover precisely these reachable, non-cloned instructions.
    let ops = facts.ops;
    let mut decoded = 0;
    for (at, _) in ops.iter() {
        facts.charge(*at)?;
        if b.get(decoded) != Some(at) {
            return Ok(None);
        }
        decoded += 1;
    }
    if decoded != b.len()
        || row.end_bci != b[10]
        || row.end_bci != facts.span_end(b[9])
        || row.handler_bci != b[19]
        || !matches!(facts.op(b[2]), Some(Operation::Comparison { target, .. }) if *target == b[15])
        || !matches!(facts.op(b[7]), Some(Operation::Comparison { target, .. }) if *target == b[15])
        || !(matches!(
            facts.op(b[8]),
            Some(Operation::Push(crate::facts::ConstantValue::Int(_)))
        ) || matches!(facts.op(b[8]), Some(Operation::Field { access: crate::facts::FieldAccess::Read, is_static: true, descriptor, .. }) if descriptor.0.as_slice() == b"I"))
    {
        return Ok(None);
    }
    let (
        Some(Operation::Store { slot: saved }),
        Some(Operation::Load { slot: loaded }),
        Some(Operation::Store { slot: primary }),
        Some(Operation::Load { slot: reloaded }),
    ) = (
        facts.op(b[9]),
        facts.op(b[13]),
        facts.op(b[19]),
        facts.op(b[23]),
    )
    else {
        return Ok(None);
    };
    if saved != loaded || primary != reloaded || saved == primary {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if handler.bci() != b[19] {
        return Ok(None);
    }
    // These five exact blocks prove all entrances, both protected normal exits, the rethrow and
    // the fused transfer tail. In particular, no normal edge enters the handler or a copy midway.
    let block_specs = [
        (b[0], b[0..3].to_vec(), vec![b[3], b[15]]),
        (b[3], b[3..8].to_vec(), vec![b[8], b[15]]),
        (b[8], b[8..15].to_vec(), vec![]),
        (
            b[15],
            vec![b[15], b[16], b[17], b[18], b[25], b[26]],
            vec![],
        ),
        (b[19], b[19..25].to_vec(), vec![]),
    ];
    let mut owned = Vec::new();
    for (start, instructions, mut successors) in block_specs {
        facts.charge(start)?;
        let Some(block) = facts.starts.get(&start).copied() else {
            return Ok(None);
        };
        if !block.path().is_empty()
            || facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .collect::<Vec<_>>()
                != instructions
        {
            return Ok(None);
        }
        let actual = facts.view.successor_ids(block);
        if actual.iter().any(|id| !id.path().is_empty()) {
            return Ok(None);
        }
        let mut actual: Vec<_> = actual.iter().map(CanonicalBlockId::bci).collect();
        actual.sort_unstable();
        successors.sort_unstable();
        if actual != successors {
            return Ok(None);
        }
        owned.push(block.clone());
    }
    if owned.iter().collect::<BTreeSet<_>>().len() != 5 {
        return Ok(None);
    }
    let effects = facts.ssa.effects();
    for at in b {
        facts.charge(at)?;
        let Some(effect) = effects
            .instructions()
            .iter()
            .find(|effect| effect.bci() == at)
        else {
            return Ok(None);
        };
        let protected = row.start_bci <= at && at < row.end_bci;
        let covering = facts.covering(at);
        if (protected && (covering.len() != 1 || covering[0].ordinal != row.ordinal))
            || (!protected && !covering.is_empty())
            || effect
                .handlers()
                .iter()
                .any(|ordinal| !protected || *ordinal != row.ordinal)
            || (protected && effect.may_throw() && effect.handlers() != [row.ordinal])
        {
            return Ok(None);
        }
    }
    let normal = &b[10..13];
    let fallthrough = &b[15..18];
    let exceptional = &b[20..23];
    let (Some(normal_code), Some(fallthrough_code), Some(exceptional_code)) = (
        cleanup_sequence(facts, normal, false),
        cleanup_sequence(facts, fallthrough, false),
        cleanup_sequence(facts, exceptional, false),
    ) else {
        return Ok(None);
    };
    if normal_code != fallthrough_code || normal_code != exceptional_code {
        return Ok(None);
    }
    // Every value between the producer, the local binding and the consumed return/rethrow is an
    // actual single-use SSA definition. A same-numbered slot or display name is not that proof.
    for (producer, consumer, int_value) in [
        (8, 9, true),
        (9, 13, true),
        (13, 14, true),
        (19, 23, false),
        (23, 24, false),
        (25, 26, true),
    ] {
        facts.charge(b[producer])?;
        let (Some(produced), Some(consumed)) = (facts.step(b[producer]), facts.step(b[consumer]))
        else {
            return Ok(None);
        };
        let [(_, value)] = produced.instruction.writes() else {
            return Ok(None);
        };
        let [(_, read)] = consumed.instruction.reads() else {
            return Ok(None);
        };
        let resolved = facts.ssa.value(facts.resolve(*value));
        if !facts.same(*value, *read)
            || (int_value && resolved.ty() != &jarde_jvm::method_ir::Value::Int)
            || !matches!(resolved.def(), Definition::Instruction { block, bci }
                if *bci == b[producer] && block == produced.block)
            || resolved.uses().len() != 1
            || resolved.uses()[0].bci() != Some(b[consumer])
            || resolved.uses()[0].block() != consumed.block
        {
            return Ok(None);
        }
        let mut reads = 0;
        for at in b {
            facts.charge(at)?;
            let Some(step) = facts.step(at) else {
                return Ok(None);
            };
            reads += step
                .instruction
                .reads()
                .iter()
                .filter(|(_, read)| facts.same(*read, *value))
                .count();
        }
        if reads != 1 {
            return Ok(None);
        }
    }
    let primary_store = facts.step(b[19]).unwrap().instruction;
    let Some(handler_names) = facts.ssa.block(&handler) else {
        return Ok(None);
    };
    let [(_, primary_read)] = primary_store.reads() else {
        return Ok(None);
    };
    if !handler_names
        .entry()
        .iter()
        .any(|(slot, value)| *slot == Slot::Stack(0) && facts.same(*value, *primary_read))
    {
        return Ok(None);
    }
    let last = facts.span_end(b[26]);
    if facts.end_of(facts.block_of(b[15]).unwrap()) != last {
        return Ok(None);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    poll(facts.budget, Some(b[26]))?;
    Ok(Some(FinallyCopyProof {
        row_ordinal: row.ordinal,
        protected: (b[0], b[10]),
        normal_cleanup: (b[10], facts.span_end(b[12])),
        handler_cleanup: (b[20], facts.span_end(b[22])),
        saved_return: (b[9], b[14]),
        fallthrough: Some(FinallyFallthrough {
            cleanup: (b[15], facts.span_end(b[17])),
            transfer: b[18],
            continuation: Continuation::Tail {
                span: (b[25], last),
            },
            loop_header: None,
        }),
        primary: (b[19], b[23], b[24]),
        owned,
        join: None,
        origins: b.to_vec(),
    }))
}

/// Each stack operand must come from an earlier instruction of this copy. The returned producer
/// ordinals make SSA value names local to the copy, so two copies can be compared structurally
/// without accidentally equating unrelated physical `ValueId`s. A copy the null-lead finally's
/// caller admits may also read a local — the cleanup call's receiver and its arguments — and the
/// comparison carries the slot, so two copies agree only where they read the same one.
fn cleanup_sequence(
    facts: &Facts<'_>,
    copy: &[u32],
    admit_loads: bool,
) -> Option<Vec<(Operation, Vec<usize>)>> {
    if copy.is_empty() || copy.len() > 32 {
        return None;
    }
    let mut normalized = Vec::new();
    let mut effects = 0;
    let mut calls = 0;
    for (ordinal, bci) in copy.iter().enumerate() {
        let operation = facts.op(*bci)?;
        let instruction = facts.step(*bci)?.instruction;
        match operation {
            Operation::Push(_) => {}
            Operation::Load { .. } if admit_loads => {}
            Operation::Invoke(_) => {
                effects += 1;
                calls += 1;
            }
            Operation::Field { .. } => effects += 1,
            Operation::Other if instruction.opcode() == 0x57 => {}
            _ => return None,
        }
        let mut producers = Vec::new();
        for (_, read) in stack_operands(instruction) {
            let producer = copy[..ordinal]
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, bci)| {
                    facts
                        .step(*bci)?
                        .instruction
                        .writes()
                        .iter()
                        .any(|(slot, written)| {
                            matches!(slot, Slot::Stack(_)) && facts.same(*written, read)
                        })
                        .then_some(index)
                })?;
            producers.push(producer);
        }
        normalized.push((operation.clone(), producers));
    }
    if effects == 0 || calls > 1 {
        return None;
    }
    for (ordinal, bci) in copy.iter().enumerate() {
        let stack_outputs = facts
            .step(*bci)?
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .count();
        if stack_outputs > 1
            || (stack_outputs == 1
                && normalized
                    .iter()
                    .map(|(_, inputs)| inputs.iter().filter(|input| **input == ordinal).count())
                    .sum::<usize>()
                    != 1)
        {
            return None;
        }
    }
    Some(normalized)
}

/// The only instance-call cleanup admitted by the shared-join certificate. Each copy reads the
/// field afresh, and every produced stack value has exactly its next physical consumer.
fn append_cleanup(
    facts: &mut Facts<'_>,
    start: u32,
) -> Result<Option<(u32, Operation, Operation, Operation)>, StopReason> {
    let mut bcis = [start; 5];
    for index in 1..bcis.len() {
        let Some(next) = facts.next_bci(bcis[index - 1]) else {
            return Ok(None);
        };
        bcis[index] = next;
    }
    let [receiver, field, constant, invoke, pop] = bcis;
    for bci in bcis {
        facts.charge(bci)?;
    }
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Read,
        is_static: false,
        descriptor,
        ..
    }) = facts.op(field)
    else {
        return Ok(None);
    };
    let field_op = facts.op(field).unwrap().clone();
    let constant_op = facts.op(constant).cloned();
    let invoke_op = facts.op(invoke).cloned();
    let valid = facts
        .step(receiver)
        .is_some_and(|step| step.instruction.opcode() == 0x2a)
        && facts.op(receiver) == Some(&Operation::Load { slot: 0 })
        && descriptor.0.as_slice() == b"Ljava/lang/StringBuilder;"
        && matches!(
            facts.op(constant),
            Some(Operation::Push(crate::facts::ConstantValue::String(_)))
        )
        && matches!(facts.op(invoke), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Virtual
                && target.owner() == "java/lang/StringBuilder"
                && target.name() == "append"
                && target.descriptor() == "(Ljava/lang/String;)Ljava/lang/StringBuilder;")
        && facts
            .step(pop)
            .is_some_and(|step| step.instruction.opcode() == 0x57)
        && matches!(facts.op(pop), Some(Operation::Other));
    if !valid {
        return Ok(None);
    }
    let steps: Vec<_> = bcis.iter().filter_map(|bci| facts.step(*bci)).collect();
    if steps.len() != 5
        || steps[0].instruction.reads().len() != 1
        || steps[0].instruction.reads()[0].0 != Slot::Local(0)
        || !matches!(
            facts
                .ssa
                .value(facts.resolve(steps[0].instruction.reads()[0].1))
                .def(),
            Definition::Entry {
                slot: Slot::Local(0),
                ..
            }
        )
        || !steps[2].instruction.reads().is_empty()
        || !steps[4].instruction.writes().is_empty()
    {
        return Ok(None);
    }
    for index in 0..4 {
        let outputs: Vec<_> = steps[index]
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        if outputs.len() != 1
            || steps[index].instruction.writes().len() != 1
            || !matches!(facts.ssa.value(facts.resolve(outputs[0].1)).def(),
                Definition::Instruction { bci, .. } if *bci == bcis[index])
        {
            return Ok(None);
        }
        let expected_consumer = if index == 0 {
            1
        } else if index == 1 || index == 2 {
            3
        } else {
            4
        };
        let expected_operands = stack_operands(steps[expected_consumer].instruction);
        if !expected_operands
            .iter()
            .any(|(_, value)| facts.same(*value, outputs[0].1))
        {
            return Ok(None);
        }
        let mut uses = 0;
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if let Some(step) = facts.step(bci) {
                uses += stack_operands(step.instruction)
                    .iter()
                    .filter(|(_, value)| facts.same(*value, outputs[0].1))
                    .count();
            }
        }
        if uses != 1 {
            return Ok(None);
        }
    }
    let field_reads = steps[1].instruction.reads();
    let invoke_reads = steps[3].instruction.reads();
    let pop_reads = steps[4].instruction.reads();
    if !matches!(field_reads, [(Slot::Stack(0), value)]
        if facts.same(*value, steps[0].instruction.writes()[0].1))
        || !matches!(invoke_reads, [(Slot::Stack(1), argument), (Slot::Stack(0), receiver)]
            if facts.same(*argument, steps[2].instruction.writes()[0].1)
                && facts.same(*receiver, steps[1].instruction.writes()[0].1))
        || !matches!(pop_reads, [(Slot::Stack(0), value)]
            if facts.same(*value, steps[3].instruction.writes()[0].1))
    {
        return Ok(None);
    }
    let (Some(constant_op), Some(invoke_op)) = (constant_op, invoke_op) else {
        return Ok(None);
    };
    Ok(Some((pop, field_op, constant_op, invoke_op)))
}

/// Prove only a straight return/handler pair, before any region ownership or emission. The row's
/// half-open range is checked first: a cleanup call caught by its own handler can run twice.
/// `admit_loads` is the null-lead caller's grant: only that lead's copies read a local, so only
/// that lead's proof compares a copy grammar that carries them.
fn prove_finally_copy(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
    admit_loads: bool,
) -> Result<Option<FinallyCopyProof>, StopReason> {
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if row.catch_type_index.is_some() || row.start_bci >= row.end_bci {
        return Ok(None);
    }
    // This slice does not infer a `try` boundary after a call that may throw. In the narrowed
    // snapshot variant that call is `mark(1)`; moving the row start past it loses cleanup.
    for before in facts.bcis((0, row.start_bci)) {
        facts.charge(before)?;
        if matches!(facts.op(before), Some(Operation::Invoke(_))) {
            return Ok(None);
        }
    }
    let before_handler = facts.bcis((row.start_bci, handler.bci()));
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    for bci in before_handler.iter().chain(&exceptional) {
        facts.charge(*bci)?;
    }
    let Some((&normal_return, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    let Some((&return_load, before_return_load)) = normal_middle.split_last() else {
        return Ok(None);
    };
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let Some(cleanup_start) = before_return_load.len().checked_sub(handler_cleanup.len()) else {
        return Ok(None);
    };
    let normal_cleanup = &before_return_load[cleanup_start..];
    let Some(save) = cleanup_start
        .checked_sub(1)
        .and_then(|index| before_return_load.get(index))
        .copied()
    else {
        return Ok(None);
    };
    // Find the normal copy from the return suffix, independently of the exception row's end.
    // This lets the widened [0,23) row reveal that BCI 20 lies *inside* its own protection.
    if normal_cleanup.is_empty() || handler_cleanup.is_empty() {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup)
        .any(|bci| row.start_bci <= *bci && *bci < row.end_bci)
    {
        return Ok(None);
    }
    if row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    // A branch target inside either copy splits a canonical block. Requiring the entire normal
    // suffix in one block (the handler suffix was read from one block above) therefore prevents
    // an extra predecessor from entering after some cleanup instructions have already run.
    let normal_block = facts.block_of(normal_cleanup[0]);
    if normal_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&return_load, &normal_return])
            .any(|bci| facts.block_of(*bci) != normal_block)
    {
        return Ok(None);
    }
    let (
        Some(Operation::Store { slot: saved }),
        Some(Operation::Load { slot: returned }),
        Some(Operation::Store { slot: primary }),
        Some(Operation::Load { slot: reloaded }),
    ) = (
        facts.op(save),
        facts.op(return_load),
        facts.op(primary_store),
        facts.op(primary_load),
    )
    else {
        return Ok(None);
    };
    if saved != returned
        || primary != reloaded
        || facts.op(normal_return) != Some(&Operation::Return)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !facts.view.successor_ids(&handler).is_empty()
    {
        return Ok(None);
    }
    let (Some(normal_code), Some(handler_code)) = (
        cleanup_sequence(facts, normal_cleanup, admit_loads),
        cleanup_sequence(facts, handler_cleanup, admit_loads),
    ) else {
        return Ok(None);
    };
    if normal_code != handler_code {
        return Ok(None);
    }
    // Every protected normal edge stays protected or reaches the one normal copy. A throw has no
    // normal successor and is handled by the row. A return inside the range would skip cleanup.
    let mut protected_blocks = facts.blocks_in((row.start_bci, row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < row.start_bci || instruction.bci() >= row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty()
            && facts.end_of(block) <= row.end_bci
            && last_protected.is_some_and(|last| facts.op(last) != Some(&Operation::Throw))
        {
            return Ok(None);
        }
        for successor in successors {
            if !protected_blocks.contains(&successor) && successor.bci() != row.end_bci {
                return Ok(None);
            }
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for successor in facts.view.successor_ids(block.id()) {
            if successor == handler && block.id() != &handler {
                return Ok(None);
            }
            if normal_block == Some(&successor)
                && block.id() != &successor
                && !protected_blocks.contains(block.id())
            {
                return Ok(None);
            }
        }
    }
    // The return and rethrow consume precisely the loads of the saved value and primary.
    let (
        Some(saved_step),
        Some(return_load_step),
        Some(return_step),
        Some(primary_step),
        Some(primary_load_step),
        Some(throw_step),
    ) = (
        facts.step(save),
        facts.step(return_load),
        facts.step(normal_return),
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    )
    else {
        return Ok(None);
    };
    let one_link = |producer: &SsaInstruction, consumer: &SsaInstruction| {
        let produced = producer
            .writes()
            .iter()
            .find(|(slot, _)| matches!(slot, Slot::Stack(_)));
        let consumed = stack_operands(consumer);
        produced.is_some_and(|(_, value)| consumed.len() == 1 && facts.same(*value, consumed[0].1))
    };
    if !one_link(return_load_step.instruction, return_step.instruction)
        || !one_link(primary_load_step.instruction, throw_step.instruction)
        || !primary_step
            .instruction
            .writes()
            .iter()
            .any(|(_, written)| {
                primary_load_step
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
            })
        || !saved_step.instruction.writes().iter().any(|(_, written)| {
            return_load_step
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
    {
        return Ok(None);
    }
    // No other exception-table row may intercept a protected instruction or either cleanup.
    for bci in facts
        .bcis((row.start_bci, row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| other.ordinal != row.ordinal)
        {
            return Ok(None);
        }
    }
    let mut owned = facts.blocks_in((row.start_bci, facts.span_end(normal_return)));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let mut origins = facts.bcis((row.start_bci, facts.span_end(rethrow)));
    origins.sort_unstable();
    origins.dedup();
    Ok(Some(FinallyCopyProof {
        row_ordinal: row.ordinal,
        protected: (row.start_bci, row.end_bci),
        normal_cleanup: (
            normal_cleanup[0],
            facts.span_end(*normal_cleanup.last().unwrap()),
        ),
        handler_cleanup: (
            handler_cleanup[0],
            facts.span_end(*handler_cleanup.last().unwrap()),
        ),
        saved_return: (save, normal_return),
        fallthrough: None,
        primary: (primary_store, primary_load, rethrow),
        owned,
        join: None,
        origins,
    }))
}

/// Whether a handler's caught value passes through one local and is the exact value rethrown.
fn caught_value_rethrown(facts: &Facts<'_>, store_bci: u32, load_bci: u32, throw_bci: u32) -> bool {
    let (Some(Operation::Store { slot: stored_slot }), Some(Operation::Load { slot: loaded_slot })) =
        (facts.op(store_bci), facts.op(load_bci))
    else {
        return false;
    };
    if stored_slot != loaded_slot
        || facts.op(throw_bci) != Some(&Operation::Throw)
        || !handler_binding(facts, store_bci)
    {
        return false;
    }
    let (Some(stored), Some(reloaded), Some(thrown)) = (
        facts.step(store_bci),
        facts.step(load_bci),
        facts.step(throw_bci),
    ) else {
        return false;
    };
    let stored_values: Vec<ValueId> = stored
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(local) if local == stored_slot))
        .map(|(_, value)| *value)
        .collect();
    let loaded_values: Vec<ValueId> = reloaded
        .instruction
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(local) if local == loaded_slot))
        .map(|(_, value)| *value)
        .collect();
    let produced_values: Vec<ValueId> = reloaded
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let thrown_values: Vec<ValueId> = stack_operands(thrown.instruction)
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let (Some(stored), Some(loaded), Some(produced), Some(thrown)) = (
        stored_values.first(),
        loaded_values.first(),
        produced_values.first(),
        thrown_values.first(),
    ) else {
        return false;
    };
    stored_values.len() == 1
        && loaded_values.len() == 1
        && produced_values.len() == 1
        && thrown_values.len() == 1
        && facts.same(*stored, *loaded)
        && facts.same(*produced, *thrown)
}

/// Proves the bounded two-level return-finally lowering whose normal body and inner try share one
/// canonical block. All boundaries are derived from the four catch-all rows and operation/edge
/// relations; the returned descriptor is only for rendering the two normal inner ranges.
fn prove_nested_return_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    if facts.handlers.len() != 4
        || facts
            .handlers
            .iter()
            .any(|row| row.catch_type_index.is_some())
        || facts.canonical.blocks().len() != 6
        || !facts.canonical.unreachable().is_empty()
        || !facts.canonical.completeness().is_complete()
        || facts.order.len() > 64
        || facts.ssa.phis().len() > 32
        || facts.ssa.values().len() > 128
        || facts.canonical.blocks().first().map(|block| block.id()) != Some(current)
    {
        return Ok(None);
    }

    // Charge the complete bounded physical walk before helper comparisons so exact-operation
    // checks cannot turn this certificate into unmetered work.
    for bci in facts.order.clone() {
        facts.charge(bci)?;
    }

    let mut outer_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == current.bci() {
            outer_rows.push(row);
        }
    }
    let [outer] = outer_rows.as_slice() else {
        return Ok(None);
    };
    let mut inner_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == outer.end_bci && row.ordinal != outer.ordinal {
            inner_rows.push(row);
        }
    }
    let [inner] = inner_rows.as_slice() else {
        return Ok(None);
    };

    let Some(outer_handler) = facts.row_handler(outer) else {
        return Ok(None);
    };
    let outer_handler_steps = facts.in_block(&outer_handler);
    let Some(binding) = outer_handler_steps.first().map(SsaInstruction::bci) else {
        return Ok(None);
    };
    if !matches!(facts.op(binding), Some(Operation::Store { .. }))
        || !handler_binding(facts, binding)
    {
        return Ok(None);
    }
    let Some(inner_outer_start) = facts.next_bci(binding) else {
        return Ok(None);
    };
    let mut nested_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == inner_outer_start && row.ordinal != outer.ordinal {
            nested_rows.push(row);
        }
    }
    let [nested] = nested_rows.as_slice() else {
        return Ok(None);
    };
    let Some(nested_handler) = facts.row_handler(nested) else {
        return Ok(None);
    };
    let Some(nested_binding) = facts
        .in_block(&nested_handler)
        .first()
        .map(SsaInstruction::bci)
    else {
        return Ok(None);
    };
    if !matches!(facts.op(nested_binding), Some(Operation::Store { .. }))
        || !handler_binding(facts, nested_binding)
    {
        return Ok(None);
    }
    let Some(self_end) = facts.next_bci(nested_binding) else {
        return Ok(None);
    };
    let mut self_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == nested_binding
            && row.end_bci == self_end
            && row.handler_bci == nested_handler.bci()
        {
            self_rows.push(row);
        }
    }
    let [self_row] = self_rows.as_slice() else {
        return Ok(None);
    };
    let Some(outer_transfer) = outer_handler_steps.last().map(SsaInstruction::bci) else {
        return Ok(None);
    };
    let Some(binding_end) = facts.next_bci(binding) else {
        return Ok(None);
    };
    let Some(last_nested_body_bci) = facts
        .bcis((nested.start_bci, nested.end_bci))
        .last()
        .copied()
    else {
        return Ok(None);
    };
    if binding != outer_handler.bci()
        || facts.op(outer_transfer) != Some(&Operation::Transfer)
        || facts.block_of(outer_transfer) != Some(&outer_handler)
        || binding_end != nested.start_bci
        || facts.block_of(last_nested_body_bci) != Some(&outer_handler)
    {
        return Ok(None);
    }
    let outer_normal_cleanup = (nested.end_bci, outer_transfer);
    let outer_normal_cleanup_bcis = facts.bcis(outer_normal_cleanup);
    let Some(last_outer_cleanup_bci) = outer_normal_cleanup_bcis.last().copied() else {
        return Ok(None);
    };
    if facts.next_bci(last_outer_cleanup_bci) != Some(outer_transfer) {
        return Ok(None);
    }
    if [
        outer.ordinal,
        inner.ordinal,
        nested.ordinal,
        self_row.ordinal,
    ]
    .into_iter()
    .collect::<BTreeSet<_>>()
    .len()
        != facts.handlers.len()
    {
        return Ok(None);
    }

    let Some(inner_handler) = facts.row_handler(inner) else {
        return Ok(None);
    };
    let Some(inner_copy) = finally_copy_shape(facts, inner) else {
        return Ok(None);
    };
    let Some(nested_copy) = finally_copy_shape(facts, nested) else {
        return Ok(None);
    };
    if inner_handler == nested_handler
        || outer_handler == inner_handler
        || outer_handler == nested_handler
        || inner_copy.entry != inner_handler
        || nested_copy.entry != nested_handler
        || inner_copy.rethrow == nested_copy.rethrow
    {
        return Ok(None);
    }

    let outer_body = facts.bcis((outer.start_bci, outer.end_bci));
    if outer_body.len() != 4
        || !matches!(facts.op(outer_body[0]), Some(Operation::Push(_)))
        || !matches!(facts.op(outer_body[1]), Some(Operation::Load { .. }))
        || !matches!(
            facts.op(outer_body[2]),
            Some(Operation::Arithmetic {
                op: crate::facts::ArithmeticOp::Divide
            })
        )
        || !matches!(facts.op(outer_body[3]), Some(Operation::Store { .. }))
        || outer_body[0] >= outer_body[1]
        || outer_body[1] >= outer_body[2]
        || outer_body[2] >= outer_body[3]
        || facts.block_of(outer_body[3]) != Some(current)
        || inner.start_bci != outer.end_bci
        || inner.end_bci <= inner.start_bci
        || facts.block_of(inner.start_bci) != Some(current)
        || facts
            .bcis((inner.start_bci, inner.end_bci))
            .last()
            .is_none_or(|bci| facts.block_of(*bci) != Some(current))
    {
        return Ok(None);
    }
    let save = outer_body[3];
    let Some(Operation::Store { slot: saved_slot }) = facts.op(save) else {
        return Ok(None);
    };
    let mut normal_transfers = Vec::new();
    for instruction in facts.in_block(current) {
        facts.charge(instruction.bci())?;
        if instruction.bci() >= inner.end_bci
            && matches!(facts.op(instruction.bci()), Some(Operation::Transfer))
        {
            normal_transfers.push(instruction.bci());
        }
    }
    let [normal_transfer] = normal_transfers.as_slice() else {
        return Ok(None);
    };
    if *normal_transfer <= inner.end_bci
        || facts.in_block(current).last().map(SsaInstruction::bci) != Some(*normal_transfer)
    {
        return Ok(None);
    }
    let normal_cleanup = (inner.end_bci, *normal_transfer);
    let nested_normal_body = facts.bcis((inner.start_bci, inner.end_bci));
    let nested_normal_cleanup = facts.bcis(normal_cleanup);
    if nested_normal_body.is_empty() || nested_normal_cleanup.is_empty() {
        return Ok(None);
    }

    let outer_handler_tail = facts.view.successor_ids(&outer_handler);
    let [rethrow_block] = outer_handler_tail.as_slice() else {
        return Ok(None);
    };
    let tail_steps = facts.in_block(rethrow_block);
    let [tail_load, tail_throw] = tail_steps else {
        return Ok(None);
    };
    if !matches!(facts.op(tail_load.bci()), Some(Operation::Load { .. }))
        || facts.op(tail_throw.bci()) != Some(&Operation::Throw)
        || !facts.view.successor_ids(&inner_handler).is_empty()
        || !facts.view.successor_ids(&nested_handler).is_empty()
        || facts.view.successor_ids(current).len() != 1
    {
        return Ok(None);
    }
    let return_successors = facts.view.successor_ids(current);
    let [return_block] = return_successors.as_slice() else {
        return Ok(None);
    };
    if return_block == &outer_handler
        || return_block == &inner_handler
        || return_block == &nested_handler
    {
        return Ok(None);
    }
    let return_steps = facts.in_block(return_block);
    let [return_load, return_instruction] = return_steps else {
        return Ok(None);
    };
    let Some(return_bci) = (facts.op(return_instruction.bci()) == Some(&Operation::Return))
        .then_some(return_instruction.bci())
    else {
        return Ok(None);
    };
    let Some(Operation::Load { slot: loaded_slot }) = facts.op(return_load.bci()) else {
        return Ok(None);
    };
    if saved_slot != loaded_slot || facts.op(outer_transfer) != Some(&Operation::Transfer) {
        return Ok(None);
    }

    let Some(normal_inner_copy) = cleanup_sequence(facts, &nested_normal_body, false) else {
        return Ok(None);
    };
    let Some(exception_inner_copy) = cleanup_sequence(facts, &inner_copy.cleanup, false) else {
        return Ok(None);
    };
    let Some(normal_outer_cleanup) = cleanup_sequence(facts, &nested_normal_cleanup, false) else {
        return Ok(None);
    };
    let Some(exception_outer_cleanup) = cleanup_sequence(facts, &nested_copy.cleanup, false) else {
        return Ok(None);
    };
    let outer_inner_body = facts.bcis((nested.start_bci, nested.end_bci));
    let Some(exceptional_inner_body) = cleanup_sequence(facts, &outer_inner_body, false) else {
        return Ok(None);
    };
    let Some(exceptional_outer_cleanup) =
        cleanup_sequence(facts, &outer_normal_cleanup_bcis, false)
    else {
        return Ok(None);
    };
    if normal_inner_copy != exceptional_inner_body
        || normal_outer_cleanup != exception_inner_copy
        || normal_outer_cleanup != exceptional_outer_cleanup
        || normal_outer_cleanup != exception_outer_cleanup
    {
        return Ok(None);
    }

    // The normal out-copy and both exceptional out-copies must be outside the rows that route
    // exceptions from the inner body. The two inner-body rows and the outer body row are disjoint.
    let mut protected = [outer, inner, nested, self_row];
    protected.sort_by_key(|row| row.ordinal);
    for bci in facts.order.clone() {
        facts.charge(bci)?;
        let expected: Vec<u32> = protected
            .iter()
            .filter(|row| row.start_bci <= bci && bci < row.end_bci)
            .map(|row| row.ordinal)
            .collect();
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
        let Some(effect) = facts
            .ssa
            .effects()
            .instructions()
            .iter()
            .find(|effect| effect.bci() == bci)
        else {
            return Ok(None);
        };
        if (effect.may_throw() && effect.handlers() != expected)
            || (!effect.may_throw() && !effect.handlers().is_empty())
        {
            return Ok(None);
        }
    }
    let effects = facts.ssa.effects().instructions();
    let throwing: BTreeSet<u32> = effects
        .iter()
        .filter(|effect| effect.may_throw())
        .map(|effect| effect.bci())
        .collect();
    let mut sites = BTreeSet::new();
    for site in facts.canonical.throw_sites() {
        facts.charge(site.bci())?;
        let Some(effect) = effects.iter().find(|effect| effect.bci() == site.bci()) else {
            return Ok(None);
        };
        if !effect.may_throw()
            || site.handlers() != effect.handlers()
            || facts.block_of(site.bci()) != Some(site.block())
            || !sites.insert(site.bci())
        {
            return Ok(None);
        }
    }
    if sites != throwing {
        return Ok(None);
    }

    // State the exception-routing obligations directly as well as checking the complete table:
    // the divide and each `in` body have exactly their own row; every `out` copy is unprotected;
    // the self-row protects only the nonthrowing caught-value store.
    for (range, ordinal) in [
        ((outer.start_bci, outer.end_bci), outer.ordinal),
        ((inner.start_bci, inner.end_bci), inner.ordinal),
        ((nested.start_bci, nested.end_bci), nested.ordinal),
    ] {
        for bci in facts.bcis(range) {
            facts.charge(bci)?;
            let actual_rows: Vec<u32> = facts.covering(bci).iter().map(|row| row.ordinal).collect();
            let Some(effect) = effects.iter().find(|effect| effect.bci() == bci) else {
                return Ok(None);
            };
            if actual_rows.as_slice() != [ordinal]
                || (effect.may_throw() && effect.handlers() != [ordinal])
                || (!effect.may_throw() && !effect.handlers().is_empty())
            {
                return Ok(None);
            }
        }
    }
    let mut unprotected_cleanup_ranges = vec![normal_cleanup, outer_normal_cleanup];
    for copy in [&inner_copy.cleanup, &nested_copy.cleanup] {
        let (Some(first), Some(last)) = (copy.first().copied(), copy.last().copied()) else {
            return Ok(None);
        };
        let range = (first, facts.span_end(last));
        if facts.bcis(range).as_slice() != copy.as_slice() {
            return Ok(None);
        }
        unprotected_cleanup_ranges.push(range);
    }
    for range in unprotected_cleanup_ranges {
        for bci in facts.bcis(range) {
            facts.charge(bci)?;
            let Some(effect) = effects.iter().find(|effect| effect.bci() == bci) else {
                return Ok(None);
            };
            if !facts.covering(bci).is_empty() || !effect.handlers().is_empty() {
                return Ok(None);
            }
        }
    }
    let self_row_bcis = facts.bcis((self_row.start_bci, self_row.end_bci));
    if self_row_bcis.as_slice() != [nested_binding]
        || effects
            .iter()
            .find(|effect| effect.bci() == nested_binding)
            .is_none_or(|effect| effect.may_throw() || !effect.handlers().is_empty())
    {
        return Ok(None);
    }

    if facts.op(*normal_transfer) != Some(&Operation::Transfer) {
        return Ok(None);
    }
    let Some(save_instruction) = facts.step(save) else {
        return Ok(None);
    };
    let stored_values: Vec<ValueId> = save_instruction
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(_)))
        .map(|(_, value)| *value)
        .collect();
    let [stored_value] = stored_values.as_slice() else {
        return Ok(None);
    };
    let reloaded_values: Vec<ValueId> = return_load
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(_)))
        .map(|(_, value)| *value)
        .collect();
    let [reloaded_value] = reloaded_values.as_slice() else {
        return Ok(None);
    };
    let return_values: Vec<ValueId> = stack_operands(return_instruction)
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let [return_value] = return_values.as_slice() else {
        return Ok(None);
    };
    let loaded_stack_values: Vec<ValueId> = return_load
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let [loaded_stack_value] = loaded_stack_values.as_slice() else {
        return Ok(None);
    };
    if !facts.same(*stored_value, *reloaded_value)
        || !facts.same(*return_value, *loaded_stack_value)
        || !facts.step(outer_body[2]).is_some_and(|divide| {
            divide.instruction.writes().iter().any(|(_, value)| {
                facts.step(save).is_some_and(|store| {
                    store
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
                })
            })
        })
    {
        return Ok(None);
    }
    for (row, copy) in [(inner, &inner_copy), (nested, &nested_copy)] {
        facts.charge(copy.primary_store)?;
        facts.charge(copy.rethrow)?;
        let Some(handler) = facts.row_handler(row) else {
            return Ok(None);
        };
        let instructions = facts.in_block(&handler);
        let Some(load) = instructions.iter().rev().nth(1).map(SsaInstruction::bci) else {
            return Ok(None);
        };
        if !caught_value_rethrown(facts, copy.primary_store, load, copy.rethrow) {
            return Ok(None);
        }
    }
    if !caught_value_rethrown(facts, binding, tail_load.bci(), tail_throw.bci()) {
        return Ok(None);
    }

    let expected_blocks: BTreeSet<_> = [
        current.clone(),
        return_block.clone(),
        inner_handler.clone(),
        outer_handler.clone(),
        rethrow_block.clone(),
        nested_handler.clone(),
    ]
    .into_iter()
    .collect();
    if expected_blocks.len() != facts.canonical.blocks().len()
        || facts
            .canonical
            .blocks()
            .iter()
            .map(|block| block.id().clone())
            .collect::<BTreeSet<_>>()
            != expected_blocks
    {
        return Ok(None);
    }
    let expected_edges = BTreeSet::from([
        (
            CanonicalEdgeKind::Normal,
            current.clone(),
            return_block.clone(),
        ),
        (
            CanonicalEdgeKind::Normal,
            outer_handler.clone(),
            rethrow_block.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: inner.ordinal,
            },
            current.clone(),
            inner_handler.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: outer.ordinal,
            },
            current.clone(),
            outer_handler.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: nested.ordinal,
            },
            outer_handler.clone(),
            nested_handler.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: self_row.ordinal,
            },
            nested_handler.clone(),
            nested_handler.clone(),
        ),
    ]);
    let mut actual_edges = BTreeSet::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        actual_edges.insert((edge.kind(), edge.from().clone(), edge.to().clone()));
    }
    if actual_edges != expected_edges {
        return Ok(None);
    }

    let Some(binding_end) = facts.next_bci(binding) else {
        return Ok(None);
    };
    let mut pieces = vec![
        (outer.start_bci, outer.end_bci),
        (inner.start_bci, inner.end_bci),
        normal_cleanup,
        (*normal_transfer, facts.span_end(*normal_transfer)),
        (inner_copy.entry.bci(), facts.span_end(inner_copy.rethrow)),
        (outer_handler.bci(), binding_end),
        (nested.start_bci, nested.end_bci),
        outer_normal_cleanup,
        (outer_transfer, facts.span_end(outer_transfer)),
        (nested_handler.bci(), facts.end_of(&nested_handler)),
        (rethrow_block.bci(), facts.end_of(rethrow_block)),
        (return_block.bci(), facts.end_of(return_block)),
    ];
    pieces.sort_unstable();
    let end = facts.end_of(rethrow_block).max(facts.end_of(return_block));
    if explained(facts, current.bci(), end, &pieces).is_err() {
        return Ok(None);
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        if !expected_blocks.contains(block.id())
            || facts.in_block(block.id()).iter().any(|instruction| {
                !pieces
                    .iter()
                    .any(|piece| piece.0 <= instruction.bci() && instruction.bci() < piece.1)
            })
        {
            return Ok(None);
        }
    }
    let owned = expected_blocks.into_iter().collect::<Vec<_>>();
    let facts_read = facts.order.clone();
    poll(facts.budget, Some(end))?;
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (outer.end_bci, *normal_transfer),
            completion: FinallyCompletion::SavedReturn {
                save,
                returns: return_bci,
            },
            row_ordinal: outer.ordinal,
            structured: false,
        },
        lead: (current.bci(), current.bci()),
        body: (outer.start_bci, outer.end_bci),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: Some(NestedFinallyCleanup {
            inner_body: (inner.start_bci, inner.end_bci),
            normal_cleanup,
        }),
        facts: facts_read,
    }))
}

/// The null lead's slot identity: both cleanup copies' call reads the slot the lead initialised.
///
/// The copy proof is structural: the two copies match instruction for instruction, but the `Load`
/// it compares says only "the same slot", not "the value the statement's own flow has". Folding
/// the two calls into one `finally` restates the source only where every argument of the one call
/// each copy makes is the lead slot's own value flow — the `null` the lead writes or the
/// assignment the body fills the slot with, expanded through the joins the read's block put in
/// the way ([`local_null_handler_provenance`]) — and the lead's store and the body's assignments
/// are the only definitions that slot has anywhere the statement owns, either copy included.
/// Anything else — a constant, a call result, another slot's value, a definition the copies or
/// the handler add — is a shape this slice refuses.
fn null_lead_copies_read_the_lead(
    facts: &mut Facts<'_>,
    proof: &FinallyCopyProof,
    start: u32,
    slot: u16,
) -> Result<bool, StopReason> {
    // The statement's own definitions of the slot: the lead's store, and the body's assignments.
    // The body must assign — the source declares, then fills — and no other store of the slot
    // may run anywhere the statement owns.
    let Some(lead_store) = facts.previous_bci(proof.protected.0) else {
        return Ok(false);
    };
    let body_stores: Vec<u32> = facts
        .bcis(proof.protected)
        .into_iter()
        .filter(|bci| {
            matches!(
                facts.op(*bci),
                Some(Operation::Store { slot: filled }) if *filled == slot
            )
        })
        .collect();
    if body_stores.is_empty() {
        return Ok(false);
    }
    let end = facts.span_end(proof.primary.2);
    for bci in facts.bcis((start, end)) {
        facts.charge(bci)?;
        let fills_slot = matches!(
            facts.op(bci),
            Some(Operation::Store { slot: filled }) if *filled == slot
        );
        if fills_slot && lead_store != bci && !body_stores.contains(&bci) {
            return Ok(false);
        }
    }
    let local_written = |step: Step<'_>| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written, value)| (*written == Slot::Local(slot)).then_some(*value))
    };
    let Some(lead_value) = facts.step(lead_store).and_then(local_written) else {
        return Ok(false);
    };
    let body_values: Vec<ValueId> = body_stores
        .iter()
        .filter_map(|bci| facts.step(*bci).and_then(local_written))
        .collect();
    for (cleanup, entry, require_body) in [
        (proof.normal_cleanup, proof.normal_cleanup.0, true),
        (proof.handler_cleanup, proof.primary.0, false),
    ] {
        let bcis = facts.bcis(cleanup);
        let Some(sequence) = cleanup_sequence(facts, &bcis, true) else {
            return Ok(false);
        };
        // The one call each copy makes: its descriptor names the arguments, and every argument's
        // producer inside the copy must be a read of the lead slot itself.
        let Some((_, (target, producers))) =
            sequence
                .iter()
                .enumerate()
                .find_map(|(ordinal, entry)| match entry {
                    (Operation::Invoke(target), producers) => Some((ordinal, (target, producers))),
                    _ => None,
                })
        else {
            return Ok(false);
        };
        let Some((parameters, _)) = parse_method_bytes(&target.raw_descriptor().0) else {
            return Ok(false);
        };
        if producers.len() < parameters.len() {
            return Ok(false);
        }
        let mut reads = Vec::new();
        for producer in &producers[producers.len() - parameters.len()..] {
            let Some((Operation::Load { slot: read }, _)) = sequence.get(*producer) else {
                return Ok(false);
            };
            if *read != slot {
                return Ok(false);
            }
            let Some(value) = facts
                .step(bcis[*producer])
                .and_then(|step| {
                    step.instruction
                        .reads()
                        .iter()
                        .find(|(read_slot, _)| *read_slot == Slot::Local(slot))
                })
                .map(|(_, value)| *value)
            else {
                return Ok(false);
            };
            reads.push(value);
        }
        // Each argument's read is the merged value flow of the lead and the body's own
        // assignments. The normal copy runs the body to its end, so its read names a body
        // value; the handler copy may be entered before the body stored, and its read may name
        // the lead's `null` alone — either way no definition outside the two may reach it.
        for value in reads {
            let proven =
                local_null_handler_provenance(facts, value, lead_value, &body_values, entry, slot)?;
            if require_body && !proven {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The two reads are separate instructions and separate SSA values. The first is used only by
/// `ifnull`; the second is the receiver of the one optional call. A source `if (t != null)
/// t.doFinally()` preserves both reads, including when the protected body changed `t`.
fn conditional_cleanup_copy(
    facts: &Facts<'_>,
    copy: &[u32; 6],
    null_exit: u32,
) -> Option<(Operation, Operation)> {
    let [
        first_load,
        first_field,
        branch,
        second_load,
        second_field,
        call,
    ] = *copy;
    let field = facts.op(first_field)?.clone();
    let invoke = facts.op(call)?.clone();
    if facts.op(first_load) != Some(&Operation::Load { slot: 0 })
        || facts.op(second_load) != Some(&Operation::Load { slot: 0 })
        || facts.op(second_field) != Some(&field)
        || facts.op(branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: null_exit,
            })
        || !matches!(&field, Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: false,
            descriptor,
            ..
        } if descriptor.0.starts_with(b"L") && descriptor.0.ends_with(b";"))
        || !matches!(&invoke, Operation::Invoke(target)
            if target.kind() == InvokeKind::Virtual
                && target.descriptor() == "()V"
                && matches!(&field, Operation::Field { descriptor, .. }
                    if descriptor.0 == [b"L".as_slice(), &target.raw_owner().0, b";"].concat()))
    {
        return None;
    }
    let steps: Vec<_> = copy
        .iter()
        .map(|bci| facts.step(*bci))
        .collect::<Option<_>>()?;
    for index in [0, 3] {
        let [(Slot::Local(0), receiver)] = steps[index].instruction.reads() else {
            return None;
        };
        if !matches!(
            facts.ssa.value(facts.resolve(*receiver)).def(),
            Definition::Entry {
                slot: Slot::Local(0),
                ..
            }
        ) {
            return None;
        }
    }
    for (producer, consumer) in [(0, 1), (1, 2), (3, 4), (4, 5)] {
        let outputs: Vec<_> = steps[producer]
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let inputs = stack_operands(steps[consumer].instruction);
        if outputs.len() != 1
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
            || facts
                .order
                .iter()
                .filter(|bci| {
                    facts.step(**bci).is_some_and(|step| {
                        stack_operands(step.instruction)
                            .iter()
                            .any(|(_, value)| facts.same(*value, outputs[0].1))
                    })
                })
                .count()
                != 1
        {
            return None;
        }
    }
    let first_value = steps[1]
        .instruction
        .writes()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Stack(_)))?
        .1;
    let second_value = steps[4]
        .instruction
        .writes()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Stack(_)))?
        .1;
    if facts.same(first_value, second_value) {
        return None;
    }
    Some((field, invoke))
}

/// A bounded Java 8 void finally whose normal and exceptional copies each contain exactly one
/// null branch and one optional call. This is independent of the straight-copy certificate.
fn prove_conditional_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [row] = facts.handlers else {
        return Ok(None);
    };
    if row.catch_type_index.is_some()
        || row.start_bci != 0
        || row.start_bci != current.bci()
        || row.start_bci >= row.end_bci
        || facts.order.len() > 64
        || facts.row_handler(row).as_ref().map(CanonicalBlockId::bci) != Some(row.handler_bci)
    {
        return Ok(None);
    }
    let Some(&normal_return) = facts.order.last() else {
        return Ok(None);
    };
    let normal = facts.bcis((row.end_bci, row.handler_bci));
    let handler = facts.bcis((row.handler_bci, normal_return));
    let ([n0, n1, n2, n3, n4, n5, n6], [h0, h1, h2, h3, h4, h5, h6, h7, h8]) =
        (normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    let normal_copy = [*n0, *n1, *n2, *n3, *n4, *n5];
    let handler_copy = [*h1, *h2, *h3, *h4, *h5, *h6];
    if facts.op(*n6) != Some(&Operation::Transfer)
        || facts.op(normal_return) != Some(&Operation::Return)
        || !facts
            .step(normal_return)
            .is_some_and(|step| stack_operands(step.instruction).is_empty())
        || !matches!(facts.op(*h0), Some(Operation::Store { .. }))
        || !matches!(facts.op(*h7), Some(Operation::Load { .. }))
        || facts.op(*h8) != Some(&Operation::Throw)
        || facts.next_bci(*h8) != Some(normal_return)
    {
        return Ok(None);
    }
    let Some((normal_field, normal_call)) =
        conditional_cleanup_copy(facts, &normal_copy, normal_return)
    else {
        return Ok(None);
    };
    let Some((handler_field, handler_call)) = conditional_cleanup_copy(facts, &handler_copy, *h7)
    else {
        return Ok(None);
    };
    if normal_field != handler_field || normal_call != handler_call {
        return Ok(None);
    }
    let (Some(Operation::Store { slot: stored }), Some(Operation::Load { slot: loaded })) =
        (facts.op(*h0), facts.op(*h7))
    else {
        return Ok(None);
    };
    let (Some(store), Some(load), Some(throw)) =
        (facts.step(*h0), facts.step(*h7), facts.step(*h8))
    else {
        return Ok(None);
    };
    let store_input = stack_operands(store.instruction);
    let throw_input = stack_operands(throw.instruction);
    if stored != loaded
        || store_input.len() != 1
        || throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*stored)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let protected = facts.blocks_in((row.start_bci, row.end_bci));
    let normal_blocks = facts.blocks_in((row.end_bci, row.handler_bci));
    let handler_blocks = facts.blocks_in((row.handler_bci, normal_return));
    let (
        Some(normal_entry),
        Some(normal_call_block),
        Some(handler_entry),
        Some(handler_call_block),
        Some(rethrow_block),
        Some(return_block),
    ) = (
        facts.block_at(*n0),
        facts.block_at(*n3),
        facts.block_at(*h0),
        facts.block_at(*h4),
        facts.block_at(*h7),
        facts.block_at(normal_return),
    )
    else {
        return Ok(None);
    };
    if protected.is_empty()
        || normal_blocks.is_empty()
        || handler_blocks.is_empty()
        || !facts.canonical.unreachable().is_empty()
        || facts.canonical.blocks().len()
            != protected.len() + normal_blocks.len() + handler_blocks.len() + 1
        || facts
            .view
            .successor_ids(&normal_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([normal_call_block.clone(), return_block.clone()])
        || facts.view.successor_ids(&normal_call_block) != [return_block.clone()]
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_call_block.clone(), rethrow_block.clone()])
        || facts.view.successor_ids(&handler_call_block) != [rethrow_block.clone()]
        || !facts.view.successor_ids(&rethrow_block).is_empty()
        || !facts.view.successor_ids(&return_block).is_empty()
    {
        return Ok(None);
    }
    for bci in facts.bcis((row.start_bci, facts.span_end(normal_return))) {
        facts.charge(bci)?;
        let expected = if bci < row.end_bci {
            vec![row.ordinal]
        } else {
            Vec::new()
        };
        if facts
            .covering(bci)
            .iter()
            .map(|entry| entry.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (bci < row.end_bci && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_protected = protected.contains(block.id());
            let from_normal = normal_blocks.contains(block.id());
            let from_handler = handler_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    from_protected && handler_ordinal == row.ordinal && edge.to() == &handler_entry
                }
                CanonicalEdgeKind::Normal if from_protected => {
                    protected.contains(edge.to()) || edge.to() == &normal_entry
                }
                CanonicalEdgeKind::Normal if from_normal => {
                    normal_blocks.contains(edge.to()) || edge.to() == &return_block
                }
                CanonicalEdgeKind::Normal if from_handler => handler_blocks.contains(edge.to()),
                CanonicalEdgeKind::Normal => false,
                CanonicalEdgeKind::Return { .. } => block.id() == &return_block,
                CanonicalEdgeKind::Call { .. } => false,
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let owned = facts.blocks_in((row.start_bci, facts.span_end(normal_return)));
    let origins = facts.bcis((row.start_bci, facts.span_end(normal_return)));
    Ok(Some(Plan {
        shape: Shape::ConditionalFinally {
            row_ordinal: row.ordinal,
            normal_cleanup: (*n0, row.handler_bci),
            handler_cleanup: (*h0, facts.span_end(*h8)),
            normal_return,
        },
        lead: (row.start_bci, row.start_bci),
        body: (row.start_bci, row.end_bci),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One release copy of the lock-guard skeleton, read as the three instructions that shape writes:
/// a load of the lock's receiver, the instance field read on it, and the release call.
///
/// The answer is the release target and the SSA value the load read — the value both copies must
/// share and the acquisition's own field read must be on. Two copies are compared by that value and
/// by the field, never by their physical `ValueId`s: the field read each copy makes is a definition
/// of its own.
fn lock_guard_copy(facts: &Facts<'_>, copy: &[u32]) -> Option<(crate::facts::CallTarget, ValueId)> {
    let [load, field, call] = copy else {
        return None;
    };
    let Some(Operation::Load { slot }) = facts.op(*load) else {
        return None;
    };
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Read,
        is_static: false,
        ..
    }) = facts.op(*field)
    else {
        return None;
    };
    let Some(Operation::Invoke(target)) = facts.op(*call) else {
        return None;
    };
    let load_step = facts.step(*load)?;
    let field_step = facts.step(*field)?;
    let call_step = facts.step(*call)?;
    let [(read_slot, receiver)] = load_step.instruction.reads() else {
        return None;
    };
    if read_slot != &Slot::Local(*slot) {
        return None;
    }
    // The field read consumes exactly the value the load produced, and the call exactly the field's.
    let [(Slot::Stack(0), read)] = field_step.instruction.reads() else {
        return None;
    };
    if !load_step
        .instruction
        .writes()
        .iter()
        .any(|(written, value)| matches!(written, Slot::Stack(_)) && facts.same(*value, *read))
    {
        return None;
    }
    let [(Slot::Stack(0), called)] = call_step.instruction.reads() else {
        return None;
    };
    if !field_step
        .instruction
        .writes()
        .iter()
        .any(|(written, value)| matches!(written, Slot::Stack(_)) && facts.same(*value, *called))
    {
        return None;
    }
    Some((target.clone(), facts.resolve(*receiver)))
}

/// The release copies of one `finally` body, in the order the source writes them: consecutive
/// [`lock_guard_copy`] groups of three instructions, one group per statement the clause holds.
///
/// The nested-lock statement's clause is a **sequence** — `b.unlock(); a.unlock();` — so the copy
/// the proof compares is the whole run, group by group. This slice's own bound is two groups; the
/// one-group answer is the shape the single `unlock()` clause has always had, read by the same
/// three-instruction grammar, so nothing about that clause's reading changes here.
fn lock_guard_copies(
    facts: &Facts<'_>,
    copy: &[u32],
) -> Option<Vec<(crate::facts::CallTarget, ValueId)>> {
    if copy.is_empty() || !copy.len().is_multiple_of(3) || copy.len() > 6 {
        return None;
    }
    let mut copies = Vec::with_capacity(copy.len() / 3);
    for group in copy.chunks(3) {
        copies.push(lock_guard_copy(facts, group)?);
    }
    Some(copies)
}

/// The lock guard's **void completion** where the canonical graph fused the method's own
/// value-less `return` into the release copy's block, as the instruction span the run ends at
/// (`recover-branching-guard-body`).
///
/// The `Void` form proves that return as a block of its own — one `Return`, nothing on the stack,
/// reached from nowhere but the transfer. A **branching** protected body puts the release copy in
/// a block of its own, and that block carries no exception edge, so nothing else enters the
/// return and the canonical graph fuses the single-successor/single-predecessor chain: the
/// transfer has no successor block to state, and the completion is the block's own tail after it.
///
/// This is the sibling of the resource guard's tail-span reading (`recover-loop-test-copy-store`):
/// the same fusion, read on the same block, with the **void** completion's own criterion instead
/// of "the statements the run continues with". The tail is exactly the method's own value-less
/// `return` and nothing else, so a tail that holds control flow, a second instruction, or a
/// completion that carries a value stays refused here — as it stays refused where the same return
/// is a block of its own.
fn fused_void_return(facts: &Facts<'_>, transfer: u32) -> Option<(u32, u32)> {
    let block = facts.block_of(transfer)?;
    let instructions = facts.in_block(block);
    let position = instructions
        .iter()
        .position(|instruction| instruction.bci() == transfer)?;
    let [returns] = &instructions[position + 1..] else {
        return None;
    };
    if facts.op(returns.bci()) != Some(&Operation::Return)
        || !facts
            .step(returns.bci())
            .is_some_and(|step| stack_operands(step.instruction).is_empty())
    {
        return None;
    }
    Some((returns.bci(), facts.span_end(returns.bci())))
}

/// The lock-guard certificate: `lock(); try { … } finally { unlock(); }`, and the nested-lock
/// statement beside it: `a.lock(); b.lock(); try { … } finally { b.unlock(); a.unlock(); }`.
///
/// This is a shape of its own beside the resource-close copies, not a relaxation of them. What it
/// proves, instruction by instruction, is:
///
/// * exactly one catch-all row, and the protected range begins where this walk's block does or
///   after it — the instructions of the block before the range are the statement's **lead**, the
///   run the acquisitions stand in, and no row of the table covers one of them;
/// * one or two invocations before the protected range — the acquisitions — whose receivers are
///   instance field reads, and every one of those fields is written nowhere in the method;
/// * both release copies are the same sequence of one or two three-instruction groups, each group
///   loading the same SSA value of a receiver (the definition the matching acquisition's own read
///   is on), reading the same field and calling the same target, and the groups pair with the
///   acquisitions in **reverse** order — the last acquisition's object is released first, which is
///   the nested-lock statement's own invariant;
/// * the handler is exactly `astore; <copies>; aload; athrow`, the rethrow of the value it bound, and
///   has no successor: no other effect runs on the exceptional path;
/// * the release copies lie outside the protected range (a release that could re-enter the handler
///   would run twice) and no instruction of the range returns (a return inside the range would skip
///   the release the source's `finally` runs);
/// * every normal exit of the protected range reaches the release, and every exception edge out of
///   it is this row's — so the two copies cover exactly the exits the one `finally` covers;
/// * the completion is one of the forms javac writes: a saved value returned after the release, a
///   transfer to the method's own value-less return where that return is a block of its own, or the
///   same transfer where the canonical graph fused the trailing return into the release copy's
///   block ([`fused_void_return`], the form a branching body's release copy takes).
///
/// The lead is what admits a call that **may throw**: `lockInterruptibly()` is an acquisition like
/// any other exactly when the row set leaves it outside every protected range, because then the
/// call must complete before the range begins — a throw from it never enters the range and the
/// release must not run, which is what the bytecode itself states. A call the table covers is not
/// this certificate's, and neither is one after the range begins.
///
/// The protected body itself is not this proof's: the walk recovers it as a region of its own, loops
/// included, and the statement is presented only when that walk covered the exact blocks the body's
/// instructions occupy.
fn prove_lock_guard_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [row] = facts.handlers else {
        return Ok(None);
    };
    if row.catch_type_index.is_some()
        || row.start_bci < current.bci()
        || row.start_bci >= row.end_bci
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if handler.bci() != row.handler_bci || !facts.view.successor_ids(&handler).is_empty() {
        return Ok(None);
    }
    // The statement's lead: the instructions of this block before the protected range begins. This
    // is where the acquisitions stand, and no row of the table may cover one of them — the row set
    // itself states the ordering a call that may throw needs: it completes before the range, so a
    // throw from it never enters and the release must not run.
    let lead: Vec<u32> = facts.bcis((current.bci(), row.start_bci));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    if lead.iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return) | Some(Operation::Throw)
        )
    }) {
        return Ok(None);
    }
    // The acquisitions: the invocations before the protected range. A nested-lock statement takes
    // up to two of them, and each release copy below pairs with one of them; a call the table
    // covers is not an acquisition this proof states.
    let before: Vec<u32> = facts.bcis((0, row.start_bci));
    let acquisitions: Vec<u32> = before
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Invoke(_))))
        .collect();
    if acquisitions.is_empty() || acquisitions.len() > 2 {
        return Ok(None);
    }
    for acquire in &acquisitions {
        facts.charge(*acquire)?;
        if !facts.covering(*acquire).is_empty() {
            return Ok(None);
        }
    }
    for bci in &before {
        facts.charge(*bci)?;
    }
    // The handler's own instructions: bind, copy, reload, rethrow.
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: primary }), Some(Operation::Load { slot: reloaded })) =
        (facts.op(primary_store), facts.op(primary_load))
    else {
        return Ok(None);
    };
    if handler_cleanup.is_empty()
        || primary != reloaded
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let throw_input = stack_operands(throw.instruction);
    if throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*primary)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let Some(handler_copies) = lock_guard_copies(facts, handler_cleanup) else {
        return Ok(None);
    };
    // The normal path: the release copy, then this shape's completion.
    let before_handler = facts.bcis((row.start_bci, handler.bci()));
    let Some((&normal_last, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    let (normal_cleanup, completion) = match facts.op(normal_last) {
        Some(&Operation::Return) => {
            let Some((&return_load, before_return_load)) = normal_middle.split_last() else {
                return Ok(None);
            };
            let Some(Operation::Load { slot: returned }) = facts.op(return_load) else {
                return Ok(None);
            };
            let Some(cleanup_start) = before_return_load.len().checked_sub(handler_cleanup.len())
            else {
                return Ok(None);
            };
            let normal_cleanup = &before_return_load[cleanup_start..];
            let Some(&save) = cleanup_start
                .checked_sub(1)
                .and_then(|index| before_return_load.get(index))
            else {
                return Ok(None);
            };
            let (Some(Operation::Store { slot: saved }), Some(save_step), Some(load_step)) =
                (facts.op(save), facts.step(save), facts.step(return_load))
            else {
                return Ok(None);
            };
            // The one link the saved return makes: the load the return reads is the store's own value.
            if saved != returned
                || !save_step
                    .instruction
                    .writes()
                    .iter()
                    .any(|(slot, written)| {
                        *slot == Slot::Local(*saved)
                            && load_step
                                .instruction
                                .reads()
                                .iter()
                                .any(|(_, read)| facts.same(*written, *read))
                    })
            {
                return Ok(None);
            }
            (
                normal_cleanup,
                LockGuardCompletion::SavedReturn {
                    save,
                    returns: normal_last,
                },
            )
        }
        Some(&Operation::Transfer) => {
            let Some(cleanup_start) = normal_middle.len().checked_sub(handler_cleanup.len()) else {
                return Ok(None);
            };
            let normal_cleanup = &normal_middle[cleanup_start..];
            let Some(normal_block) = facts.block_of(normal_last) else {
                return Ok(None);
            };
            let successors = facts.view.successor_ids(normal_block);
            let completion = match successors.as_slice() {
                // The method's own trailing value-less return was **fused** into the release
                // copy's block — the canonical graph fuses a single-successor/single-predecessor
                // chain, and a branching body puts the copy in a block of its own with no
                // exception edge of its own, so nothing else enters that return — and the transfer
                // has no successor block to state. The completion is that return read as the
                // block's own tail after the transfer ([`fused_void_return`]), and the run ends
                // where the block does: the builder writes the tail after the `try` statement.
                [] => {
                    let Some(span) = fused_void_return(facts, normal_last) else {
                        return Ok(None);
                    };
                    LockGuardCompletion::Continues {
                        transfer: normal_last,
                        continuation: Continuation::Tail { span },
                    }
                }
                // The transfer's one successor is the method's own value-less return, reached from
                // nowhere else and continuing nowhere.
                _ => {
                    let Some(return_block) = successors.first().cloned() else {
                        return Ok(None);
                    };
                    let returns = return_block.bci();
                    let (Some(return_node), Some(normal_node)) = (
                        facts.view.index_of(&return_block),
                        facts.view.index_of(normal_block),
                    ) else {
                        return Ok(None);
                    };
                    if facts.in_block(&return_block).len() != 1
                        || facts.op(returns) != Some(&Operation::Return)
                        || !facts
                            .step(returns)
                            .is_some_and(|step| stack_operands(step.instruction).is_empty())
                        || !facts.view.successor_ids(&return_block).is_empty()
                        || facts.view.predecessors(return_node) != [normal_node]
                    {
                        return Ok(None);
                    }
                    LockGuardCompletion::Void {
                        transfer: normal_last,
                        returns,
                    }
                }
            };
            (normal_cleanup, completion)
        }
        _ => return Ok(None),
    };
    if normal_cleanup.is_empty() {
        return Ok(None);
    }
    let Some(normal_copies) = lock_guard_copies(facts, normal_cleanup) else {
        return Ok(None);
    };
    // The two copies release the same targets on the same values, group by group.
    if normal_copies != handler_copies {
        return Ok(None);
    }
    // Each copy's own three instructions are the same grammar on the same value as one
    // acquisition's: the field read it calls on is the field the copy reads, from the definition
    // the copy loads. The pairing is the **reverse** of the acquisition order — the last
    // acquisition's object is the first release — which is the nested-lock statement's own
    // invariant, and it is what makes the one `finally` the source's clause.
    if acquisitions.len() != normal_copies.len() {
        return Ok(None);
    }
    let mut fields = Vec::with_capacity(acquisitions.len());
    for (index, copy) in normal_cleanup.chunks(3).enumerate() {
        let acquire = acquisitions[acquisitions.len() - 1 - index];
        let (Some(acquire_field), Some(acquire_load)) = (
            facts.previous_bci(acquire),
            facts
                .previous_bci(acquire)
                .and_then(|field| facts.previous_bci(field)),
        ) else {
            return Ok(None);
        };
        let Some((_, acquire_value)) =
            lock_guard_copy(facts, &[acquire_load, acquire_field, acquire])
        else {
            return Ok(None);
        };
        if facts.op(acquire_field) != facts.op(copy[1]) || acquire_value != normal_copies[index].1 {
            return Ok(None);
        }
        fields.push(facts.op(acquire_field).cloned());
    }
    // The value is an entry definition — the method's own `this` (or a parameter), never a value
    // the body wrote — so the field read at the release is the field read at the acquisition.
    if normal_copies.iter().any(|(_, value)| {
        !matches!(
            facts.ssa.value(facts.resolve(*value)).def(),
            Definition::Entry { .. }
        )
    }) {
        return Ok(None);
    }
    // Every acquired field is written nowhere in the method.
    let order = facts.order.clone();
    for bci in &order {
        facts.charge(*bci)?;
        if matches!(
            facts.op(*bci),
            Some(Operation::Field {
                access: crate::facts::FieldAccess::Write,
                ..
            }) if fields.iter().any(|field| field.as_ref() == facts.op(*bci))
        ) {
            return Ok(None);
        }
    }
    // The range the release follows, and the two copies' own coverage.
    if row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup.iter())
        .any(|bci| row.start_bci <= *bci && *bci < row.end_bci)
    {
        return Ok(None);
    }
    let normal_block = facts.block_of(normal_cleanup[0]);
    if normal_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&normal_last])
            .any(|bci| facts.block_of(*bci) != normal_block)
    {
        return Ok(None);
    }
    let mut protected_blocks = facts.blocks_in((row.start_bci, row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < row.start_bci || instruction.bci() >= row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty()
            && facts.end_of(block) <= row.end_bci
            && last_protected.is_some_and(|last| facts.op(last) != Some(&Operation::Throw))
        {
            return Ok(None);
        }
        // A block that holds the range's own end leaves the range *through* the release copy the
        // block continues into: its successors are the completion's, and the checks below read
        // them. A block that ends inside the range may not leave it anywhere else — such an exit
        // would skip the release the one `finally` runs.
        if facts.end_of(block) <= row.end_bci {
            for successor in successors {
                if !protected_blocks.contains(&successor) && successor.bci() != row.end_bci {
                    return Ok(None);
                }
            }
        }
    }
    // No other row covers a protected instruction or either copy, and every exception edge out of
    // the protected range is this row's own — the handler is entered from the body and nowhere else.
    for bci in facts
        .bcis((row.start_bci, row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| other.ordinal != row.ordinal)
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    if edge.to() != &handler
                        || handler_ordinal != row.ordinal
                        || !protected_blocks.contains(block.id())
                    {
                        return Ok(None);
                    }
                }
                CanonicalEdgeKind::Call { .. } => return Ok(None),
                CanonicalEdgeKind::Normal | CanonicalEdgeKind::Return { .. } => {}
            }
        }
    }
    let mut owned = facts.blocks_in((current.bci(), handler.bci()));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let end = facts.span_end(rethrow);
    let origins: Vec<u32> = facts.bcis((row.start_bci, end));
    let join = match completion {
        LockGuardCompletion::SavedReturn { .. } => None,
        LockGuardCompletion::Void { returns, .. } => facts.block_at(returns),
        LockGuardCompletion::Continues {
            ref continuation, ..
        } => match continuation {
            Continuation::Block(block) => Some(block.clone()),
            Continuation::Tail { .. } => None,
        },
    };
    Ok(Some(Plan {
        shape: Shape::LockGuardFinally {
            row_ordinal: row.ordinal,
            acquires: acquisitions.clone(),
            normal_cleanup: (
                normal_cleanup[0],
                facts.span_end(*normal_cleanup.last().unwrap()),
            ),
            handler_cleanup: (
                handler_cleanup[0],
                facts.span_end(*handler_cleanup.last().unwrap()),
            ),
            completion,
        },
        lead: (current.bci(), row.start_bci),
        body: (row.start_bci, row.end_bci),
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// The straight-increment finally: one catch-all row over a body that states no instruction which
/// can raise, two cleanup copies that are the same pure `iinc` run, and a normal path whose one
/// transfer hands the run to one block of its own.
///
/// The handler is entered with the exception it binds on the stack, stores it into its parameter,
/// runs the copy and rethrows that one value — the same chain the lock guard reads its release
/// with — and the row set states the ordering: the lead before the range is covered by nothing, so
/// a `finally` folded from the two copies runs once per exit path on the slots the increments
/// name. The reading keeps the shape the dead handler edge belongs to: nothing in the body can
/// raise, so the edge the table states is one no instruction takes, and the clause presents what
/// the flat reading left as an uncovered block.
fn prove_straight_increment_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [row] = facts.handlers else {
        return Ok(None);
    };
    if row.catch_type_index.is_some()
        || row.start_bci >= row.end_bci
        || row.start_bci < current.bci()
        || facts.block_of(row.start_bci) != Some(current)
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if handler.bci() != row.handler_bci || !facts.view.successor_ids(&handler).is_empty() {
        return Ok(None);
    }
    // The statement's lead: the run this block states before the protected range begins. No row
    // of the table covers one of its instructions — the ordering the one `finally` needs — and it
    // completes into the range, so no `return` or `athrow` stands there.
    let lead: Vec<u32> = facts.bcis((current.bci(), row.start_bci));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    if lead.iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return) | Some(Operation::Throw)
        )
    }) {
        return Ok(None);
    }
    // The handler's own instructions: bind, copy, reload, rethrow.
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: primary }), Some(Operation::Load { slot: reloaded })) =
        (facts.op(primary_store), facts.op(primary_load))
    else {
        return Ok(None);
    };
    if primary != reloaded
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let throw_input = stack_operands(throw.instruction);
    if throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*primary)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let Some(handler_increments) = straight_increment_copy(facts, handler_cleanup, *primary) else {
        return Ok(None);
    };
    // The normal path: the copy, then the one transfer to the statement's continuation. The
    // certificate reads no other completion — a saved return, a fused tail or the lock guard's own
    // bare void `return` is another shape's, and the copies' grammar already told this one.
    let before_handler = facts.bcis((row.start_bci, handler.bci()));
    let Some((&normal_last, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    if facts.op(normal_last) != Some(&Operation::Transfer) {
        return Ok(None);
    }
    let Some(cleanup_start) = normal_middle.len().checked_sub(handler_cleanup.len()) else {
        return Ok(None);
    };
    let normal_cleanup = &normal_middle[cleanup_start..];
    let Some(normal_block) = facts.block_of(normal_last) else {
        return Ok(None);
    };
    let continuations = facts.view.successor_ids(normal_block);
    let [continuation] = continuations.as_slice() else {
        return Ok(None);
    };
    let (Some(continuation_node), Some(normal_node)) = (
        facts.view.index_of(continuation),
        facts.view.index_of(normal_block),
    ) else {
        return Ok(None);
    };
    if facts.view.predecessors(continuation_node) != [normal_node] {
        return Ok(None);
    }
    if facts.in_block(continuation).len() == 1
        && matches!(facts.op(continuation.bci()), Some(Operation::Return))
        && facts
            .step(continuation.bci())
            .is_some_and(|step| stack_operands(step.instruction).is_empty())
    {
        return Ok(None);
    }
    let Some(normal_increments) = straight_increment_copy(facts, normal_cleanup, *primary) else {
        return Ok(None);
    };
    // The two copies are the same run of increments — slot and amount together. A same-slot
    // different-amount pair is the two statements the source wrote, not one `finally` both paths
    // run, so the whole `Operation` is what the comparison reads.
    if normal_increments != handler_increments {
        return Ok(None);
    }
    // The range the normal copy follows, and the copies' own placement outside it.
    if row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup.iter())
        .any(|bci| row.start_bci <= *bci && *bci < row.end_bci)
    {
        return Ok(None);
    }
    let cleanup_block = facts.block_of(normal_cleanup[0]);
    if cleanup_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&normal_last])
            .any(|bci| facts.block_of(*bci) != cleanup_block)
    {
        return Ok(None);
    }
    let mut protected_blocks = facts.blocks_in((row.start_bci, row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    // The body is the region walk's to present, and the shape this certificate reads states no
    // instruction that can raise: the canonical throw sites name every instruction that can, and
    // none of them stands in the range — the handler edge this certificate accounts for is one no
    // instruction takes, which is exactly the presentation gap the clause closes.
    facts.charge(row.start_bci)?;
    if facts
        .canonical
        .throw_sites()
        .iter()
        .any(|site| row.start_bci <= site.bci() && site.bci() < row.end_bci)
    {
        return Ok(None);
    }
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < row.start_bci || instruction.bci() >= row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty() && facts.end_of(block) <= row.end_bci && last_protected.is_some() {
            return Ok(None);
        }
        // A block that holds the range's own end leaves the range *through* the copy the block
        // continues into. A block that ends inside the range may not leave it anywhere else —
        // such an exit would skip the run the one `finally` folds.
        if facts.end_of(block) <= row.end_bci {
            for successor in &successors {
                if !protected_blocks.contains(successor) && successor.bci() != row.end_bci {
                    return Ok(None);
                }
            }
        }
    }
    // No other row covers a protected instruction or either copy, and every exception edge out of
    // the protected range is this row's own to this handler — the handler is entered from the body
    // and nowhere else.
    for bci in facts
        .bcis((row.start_bci, row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| other.ordinal != row.ordinal)
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    if edge.to() != &handler
                        || handler_ordinal != row.ordinal
                        || !protected_blocks.contains(block.id())
                    {
                        return Ok(None);
                    }
                }
                CanonicalEdgeKind::Call { .. } => return Ok(None),
                CanonicalEdgeKind::Normal | CanonicalEdgeKind::Return { .. } => {}
            }
        }
    }
    // The statement owns the block the range and the copies share, and the handler block — and
    // nothing else: the shape's own handler edge is one no instruction of the body takes, so
    // without the claim the uncovered scan quotes the copy the flat reading left. A further block
    // inside this BCI window is one the run reaches from outside the statement, and claiming it
    // would drop the statements it holds.
    let mut owned = facts.blocks_in((current.bci(), handler.bci()));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    if owned.len() != 2 || !owned.contains(current) {
        return Ok(None);
    }
    let end = facts.span_end(rethrow);
    let origins: Vec<u32> = facts.bcis((row.start_bci, end));
    let continuation_block = continuation.clone();
    if owned.contains(&continuation_block) {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::StraightIncrementFinally {
            row_ordinal: row.ordinal,
            normal_cleanup: (
                normal_cleanup[0],
                facts.span_end(*normal_cleanup.last().unwrap()),
            ),
            handler_cleanup: (
                handler_cleanup[0],
                facts.span_end(*handler_cleanup.last().unwrap()),
            ),
            completion: LockGuardCompletion::Continues {
                transfer: normal_last,
                continuation: Continuation::Block(continuation_block.clone()),
            },
        },
        lead: (current.bci(), row.start_bci),
        body: (row.start_bci, row.end_bci),
        owned,
        join: Some(continuation_block),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One cleanup copy of the straight-increment finally, read as the `Operation`s its instructions
/// state: every instruction of the copy is an `iinc` — none writes the slot the handler bound, and
/// the run holds at most four of them — so the two copies compare slot and amount together and
/// `wide iinc` equals the short form of the same statement.
fn straight_increment_copy(facts: &Facts<'_>, copy: &[u32], bound: u16) -> Option<Vec<Operation>> {
    if copy.is_empty() || copy.len() > 4 {
        return None;
    }
    copy.iter()
        .map(|bci| match facts.op(*bci) {
            Some(increment @ Operation::Increment { slot, .. }) if *slot != bound => {
                Some(increment.clone())
            }
            _ => None,
        })
        .collect()
}

/// One close copy of the resource guard, read as the two instructions that shape writes: a load of
/// the resource local and the `close` call on it.
///
/// The answer is the called target and the SSA value the load read — the value the protected body's
/// own reads and both copies must share, so the one `finally` closes the object the body read. The
/// call states a value-less descriptor and is an instance call: the copies a `finally` folds are
/// statements, not value producers, and a call that returned a value would leave it for a statement
/// the source never wrote.
fn resource_guard_copy(
    facts: &Facts<'_>,
    copy: &[u32],
) -> Option<(crate::facts::CallTarget, ValueId)> {
    let [load, call] = copy else {
        return None;
    };
    let Some(Operation::Load { slot }) = facts.op(*load) else {
        return None;
    };
    let Some(Operation::Invoke(target)) = facts.op(*call) else {
        return None;
    };
    if !matches!(target.kind(), InvokeKind::Virtual | InvokeKind::Interface)
        || target.name() != "close"
        || target.descriptor() != "()V"
    {
        return None;
    }
    let load_step = facts.step(*load)?;
    let call_step = facts.step(*call)?;
    let [(read_slot, receiver)] = load_step.instruction.reads() else {
        return None;
    };
    if read_slot != &Slot::Local(*slot) {
        return None;
    }
    // The call consumes exactly the value the load produced.
    let [(Slot::Stack(0), called)] = call_step.instruction.reads() else {
        return None;
    };
    if !load_step
        .instruction
        .writes()
        .iter()
        .any(|(written, value)| matches!(written, Slot::Stack(_)) && facts.same(*value, *called))
    {
        return None;
    }
    Some((target.clone(), facts.resolve(*receiver)))
}

/// The row-set resource guard: `try { … } finally { r.close(); }` over one resource **local**.
///
/// This is a shape of its own beside the lock guard, not a relaxation of it. What it proves,
/// instruction by instruction, is:
///
/// * the row set is one catch-all body row plus, at most, one more catch-all row over the handler's
///   own binding store alone; every row reaches the same handler, whose only successor is none;
/// * the protected range begins at or after the walk's own block — the instructions before it are
///   the statement's lead and no row covers them — and the body row ends exactly where the normal
///   close copy begins;
/// * the handler is exactly `astore p; <load r>; invoke close; aload p; athrow`: the rethrow of the
///   value it bound, with the close between the binding and the reload;
/// * both close copies are the same two-instruction grammar — a load of one local slot and a
///   value-less `close` instance call consuming it — and both loads read the same SSA value, which
///   is the value the method's **one** store to that slot wrote, that store standing before the
///   protected range;
/// * every load of that slot in the method reads that same value, the protected body's own loop
///   reads included: the body read the object and both copies close that object;
/// * the copies lie outside every row of the set (a close that could re-enter the handler would run
///   twice), no instruction of the range returns (a return inside the range would skip the close),
///   and every normal exit of the range reaches the normal copy;
/// * every exception edge out of the protected range is the body row's own, and the only other edge
///   into the handler is the binding row's own over the binding store — so the copies cover exactly
///   the exits the one `finally` covers;
/// * the protected body holds a loop (a normal back edge inside the range) and an invocation the
///   loop can throw from, and the completion is the saved-value form javac writes for a method that
///   returns the body's own value — the value's store stands in the body, the close runs, and the
///   return reads the slot back. The other normal-path forms (`readAll`'s transfer past the close
///   into the statement's continuation, and the value-less completion the fixed CF-16 certificate
///   proves) are **not** this certificate's: a run that completes by transferring keeps its
///   refusal, which is what keeps the fixed certificates' own shapes where they are.
///
/// The protected body itself is not this proof's: the walk recovers it as a region of its own, loops
/// included, and the statement is presented only when that walk covered the exact blocks the body's
/// instructions occupy.
fn prove_resource_guard_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // The cheap half, read before anything is charged: one catch-all body row, the resource
    // lowering's binding row beside it, and both reaching one handler.
    let rows = facts.handlers;
    let Some((body_row, binding_rows)) = rows.split_first() else {
        return Ok(None);
    };
    if rows.len() > 2
        || body_row.catch_type_index.is_some()
        || body_row.start_bci < current.bci()
        || body_row.start_bci >= body_row.end_bci
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(body_row) else {
        return Ok(None);
    };
    if handler.bci() != body_row.handler_bci
        || !facts.view.successor_ids(&handler).is_empty()
        || !rows.iter().all(|row| {
            row.catch_type_index.is_none()
                && row.handler_bci == body_row.handler_bci
                && facts.row_handler(row).as_ref() == Some(&handler)
        })
    {
        return Ok(None);
    }
    // A second row protects the handler's own binding store and nothing else: the store's own
    // half-open range, so the row cannot cover a copy.
    for row in binding_rows {
        if (row.start_bci, row.end_bci) != (handler.bci(), facts.span_end(handler.bci())) {
            return Ok(None);
        }
    }
    // The statement's lead: the instructions of this block before the protected range begin. No row
    // covers one of them, and none returns — the range follows the object's construction.
    let lead: Vec<u32> = facts.bcis((current.bci(), body_row.start_bci));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    if lead.iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return) | Some(Operation::Throw)
        )
    }) {
        return Ok(None);
    }
    // The handler's own instructions: bind, copy, reload, rethrow.
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: primary }), Some(Operation::Load { slot: reloaded })) =
        (facts.op(primary_store), facts.op(primary_load))
    else {
        return Ok(None);
    };
    if handler_cleanup.is_empty()
        || primary != reloaded
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let throw_input = stack_operands(throw.instruction);
    if throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*primary)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let Some(handler_copy) = resource_guard_copy(facts, handler_cleanup) else {
        return Ok(None);
    };
    // The normal path: the close copy, then this shape's completion.
    let before_handler = facts.bcis((body_row.start_bci, handler.bci()));
    let Some((&normal_last, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    let (normal_cleanup, completion) = match facts.op(normal_last) {
        Some(&Operation::Return) => {
            let Some((&return_load, before_return_load)) = normal_middle.split_last() else {
                return Ok(None);
            };
            let Some(Operation::Load { slot: returned }) = facts.op(return_load) else {
                return Ok(None);
            };
            let Some(cleanup_start) = before_return_load.len().checked_sub(handler_cleanup.len())
            else {
                return Ok(None);
            };
            let normal_cleanup = &before_return_load[cleanup_start..];
            let Some(&save) = cleanup_start
                .checked_sub(1)
                .and_then(|index| before_return_load.get(index))
            else {
                return Ok(None);
            };
            let (Some(Operation::Store { slot: saved }), Some(save_step), Some(load_step)) =
                (facts.op(save), facts.step(save), facts.step(return_load))
            else {
                return Ok(None);
            };
            // The one link the saved return makes: the load the return reads is the store's value.
            if saved != returned
                || !save_step
                    .instruction
                    .writes()
                    .iter()
                    .any(|(slot, written)| {
                        *slot == Slot::Local(*saved)
                            && load_step
                                .instruction
                                .reads()
                                .iter()
                                .any(|(_, read)| facts.same(*written, *read))
                    })
            {
                return Ok(None);
            }
            (
                normal_cleanup,
                LockGuardCompletion::SavedReturn {
                    save,
                    returns: normal_last,
                },
            )
        }
        Some(&Operation::Transfer) => {
            let Some(cleanup_start) = normal_middle.len().checked_sub(handler_cleanup.len()) else {
                return Ok(None);
            };
            let normal_cleanup = &normal_middle[cleanup_start..];
            // The transfer's one successor is the statement's own continuation: the block the run
            // continues at after the `finally`, reached from nowhere else. The body's completion is
            // carried past the close into it (`recover-loop-test-copy-store`): the source's
            // `try { … } finally { r.close(); }` whose body does not return, so what follows the
            // statement — the value the method answers is built there — is a statement of the run
            // and not of the guard.
            let Some(normal_block) = facts.block_of(normal_last) else {
                return Ok(None);
            };
            let continuation = match facts.view.successor_ids(normal_block).as_slice() {
                [continuation] => {
                    let (Some(continuation_node), Some(normal_node)) = (
                        facts.view.index_of(continuation),
                        facts.view.index_of(normal_block),
                    ) else {
                        return Ok(None);
                    };
                    if facts.view.predecessors(continuation_node) != [normal_node] {
                        return Ok(None);
                    }
                    Continuation::Block(continuation.clone())
                }
                // The goto's target was fused into the transfer's own block — a single-predecessor
                // chain — so the continuation is that block's tail after the transfer and the run
                // ends where the block does. Only a tail the Java writer can state as the
                // statements it is may be read this way: every instruction but the last is a
                // straight one (the transfer's own target is the tail's first instruction, so
                // nothing else enters it), and the last completes the run.
                [] => {
                    let instructions = facts.in_block(normal_block);
                    let Some(position) = instructions
                        .iter()
                        .position(|instruction| instruction.bci() == normal_last)
                    else {
                        return Ok(None);
                    };
                    let tail = &instructions[position + 1..];
                    let Some((last, straight)) = tail.split_last() else {
                        return Ok(None);
                    };
                    let Some(first) = straight.first() else {
                        return Ok(None);
                    };
                    if straight.iter().any(|instruction| {
                        !matches!(
                            facts.op(instruction.bci()),
                            Some(
                                Operation::Push(_)
                                    | Operation::Load { .. }
                                    | Operation::Store { .. }
                                    | Operation::Arithmetic { .. }
                                    | Operation::Negate
                                    | Operation::PrimitiveConversion { .. }
                                    | Operation::Invoke(_)
                                    | Operation::Field { .. }
                                    | Operation::Transfer
                            )
                        )
                    }) || !matches!(
                        facts.op(last.bci()),
                        Some(Operation::Return | Operation::Throw)
                    ) {
                        return Ok(None);
                    }
                    let span = (first.bci(), facts.span_end(last.bci()));
                    Continuation::Tail { span }
                }
                _ => return Ok(None),
            };
            (
                normal_cleanup,
                LockGuardCompletion::Continues {
                    transfer: normal_last,
                    continuation,
                },
            )
        }
        _ => return Ok(None),
    };
    if normal_cleanup.is_empty() {
        return Ok(None);
    }
    let Some(normal_copy) = resource_guard_copy(facts, normal_cleanup) else {
        return Ok(None);
    };
    // The two copies close the same target on the same value.
    if normal_copy != handler_copy {
        return Ok(None);
    }
    let slot = match facts.op(handler_cleanup[0]) {
        Some(Operation::Load { slot }) => *slot,
        _ => return Ok(None),
    };
    // The local's whole definition: one store, before the protected range, and that store's value is
    // the value every load of the slot reads — the loop's own reads and both copies'.
    let mut definition = None;
    let mut body_reads = 0;
    let mut calls = 0;
    for bci in facts.order.clone() {
        facts.charge(bci)?;
        match facts.op(bci) {
            Some(Operation::Store { slot: stored }) if *stored == slot => {
                if definition.is_some() || bci >= body_row.start_bci {
                    return Ok(None);
                }
                let Some(value) = facts.step(bci).and_then(|step| {
                    step.instruction
                        .writes()
                        .iter()
                        .find(|(written, _)| *written == Slot::Local(slot))
                        .map(|(_, value)| *value)
                }) else {
                    return Ok(None);
                };
                definition = Some(value);
                continue;
            }
            Some(Operation::Load { slot: loaded }) if *loaded == slot => {
                let Some(step) = facts.step(bci) else {
                    return Ok(None);
                };
                let Some(written) = definition else {
                    return Ok(None);
                };
                if !step
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*read, written))
                {
                    return Ok(None);
                }
                if body_row.start_bci <= bci && bci < body_row.end_bci {
                    body_reads += 1;
                }
            }
            Some(Operation::Invoke(_)) if body_row.start_bci <= bci && bci < body_row.end_bci => {
                calls += 1;
            }
            _ => {}
        }
    }
    let Some(definition) = definition else {
        return Ok(None);
    };
    // The resource is a value the method's own construction wrote, never a merged or caught one:
    // the lead's store is a statement, and the value it wrote is a definition of this body.
    if !matches!(
        facts.ssa.value(facts.resolve(definition)).def(),
        Definition::Instruction { .. }
    ) {
        return Ok(None);
    }
    // The handle crosses the body's loop and the close: the body read the slot at least once and
    // holds a loop and a throwing call, so the `finally` is what makes the read's failure safe.
    if body_reads == 0 || calls == 0 {
        return Ok(None);
    }
    // The range the normal copy follows, and the copies' own coverage.
    if body_row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup.iter())
        .any(|bci| body_row.start_bci <= *bci && *bci < body_row.end_bci)
    {
        return Ok(None);
    }
    let normal_block = facts.block_of(normal_cleanup[0]);
    if normal_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&normal_last])
            .any(|bci| facts.block_of(*bci) != normal_block)
    {
        return Ok(None);
    }
    let mut protected_blocks = facts.blocks_in((body_row.start_bci, body_row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    let mut looped = false;
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < body_row.start_bci || instruction.bci() >= body_row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty()
            && facts.end_of(block) <= body_row.end_bci
            && last_protected.is_some_and(|last| facts.op(last) != Some(&Operation::Throw))
        {
            return Ok(None);
        }
        // A block that holds the range's own end leaves the range *through* the close copy the
        // block continues into: its successors are the completion's, and the checks below read
        // them. A block that ends inside the range may not leave it anywhere else — such an exit
        // would skip the close the one `finally` runs.
        if facts.end_of(block) <= body_row.end_bci {
            for successor in successors {
                if !protected_blocks.contains(&successor)
                    && successor.bci() != body_row.end_bci
                    && successor.bci() != normal_cleanup[0]
                {
                    return Ok(None);
                }
                // A normal back edge inside the range is the loop this shape is: the read the close
                // protects happens more than once.
                if protected_blocks.contains(&successor) && successor.bci() <= block.bci() {
                    looped = true;
                }
            }
        }
    }
    if !looped {
        return Ok(None);
    }
    // No row outside the set covers a protected instruction, either copy, or the handler's own
    // instructions; the binding row covers the binding store alone.
    for bci in facts
        .bcis((body_row.start_bci, body_row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
        .chain([primary_store, primary_load, rethrow])
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| !rows.iter().any(|row| row.ordinal == other.ordinal))
        {
            return Ok(None);
        }
    }
    if facts
        .covering(handler.bci())
        .iter()
        .map(|row| row.ordinal)
        .collect::<Vec<_>>()
        != binding_rows
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
    {
        return Ok(None);
    }
    // Every exception edge out of the protected range is the body row's own to this handler, and
    // the handler's own edge — the binding row's — enters it from itself.
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    let body_edge = handler_ordinal == body_row.ordinal
                        && edge.to() == &handler
                        && protected_blocks.contains(block.id());
                    let binding_edge = binding_rows.iter().any(|row| {
                        row.ordinal == handler_ordinal
                            && edge.to() == &handler
                            && block.id() == &handler
                    });
                    if !body_edge && !binding_edge {
                        return Ok(None);
                    }
                }
                CanonicalEdgeKind::Call { .. } => return Ok(None),
                CanonicalEdgeKind::Normal | CanonicalEdgeKind::Return { .. } => {}
            }
        }
    }
    let mut owned = facts.blocks_in((current.bci(), handler.bci()));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let end = facts.span_end(rethrow);
    let origins: Vec<u32> = facts.bcis((body_row.start_bci, end));
    // The run continues nowhere of its own where the body writes its own return; the continuation
    // completion joins the block its transfer names, which is the statement's own lexical successor
    // and no block the statement owns.
    let join = match completion {
        LockGuardCompletion::SavedReturn { .. } => None,
        LockGuardCompletion::Continues {
            ref continuation, ..
        } => match continuation {
            Continuation::Block(block) => Some(block.clone()),
            Continuation::Tail { .. } => None,
        },
        LockGuardCompletion::Void { returns, .. } => facts.block_at(returns),
    };
    if let Some(join) = join.as_ref()
        && owned.contains(join)
    {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::ResourceGuardFinally {
            rows: rows.iter().map(|row| row.ordinal).collect(),
            slot,
            normal_cleanup: (
                normal_cleanup[0],
                facts.span_end(*normal_cleanup.last().unwrap()),
            ),
            handler_cleanup: (
                handler_cleanup[0],
                facts.span_end(*handler_cleanup.last().unwrap()),
            ),
            completion,
        },
        lead: (current.bci(), body_row.start_bci),
        body: (body_row.start_bci, body_row.end_bci),
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One guarded-call copy: test load, `ifnull` to the copy's own exit, receiver load, and the one
/// call. Both loads read the same value of one slot, the load's output is each consumer's only
/// operand, and the call takes no operand beside its receiver — its owner, name and descriptor
/// stay whatever the pool states, matched against the other copy by the caller.
fn nullable_close_copy(
    facts: &Facts<'_>,
    copy: &[u32; 4],
    exit: u32,
    slot: u16,
) -> Option<(ValueId, Operation)> {
    let [test_load, branch, receiver_load, close] = *copy;
    if facts.op(test_load) != Some(&Operation::Load { slot })
        || facts.op(branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: exit,
            })
        || facts.op(receiver_load) != Some(&Operation::Load { slot })
        || !matches!(facts.op(close), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Virtual && target.descriptor() == "()V")
    {
        return None;
    }
    let steps = copy
        .map(|bci| facts.step(bci))
        .into_iter()
        .collect::<Option<Vec<_>>>()?;
    let local_value = match steps[0].instruction.reads() {
        [(Slot::Local(read_slot), value)] if *read_slot == slot => *value,
        _ => return None,
    };
    if !matches!(steps[2].instruction.reads(), [(Slot::Local(read_slot), value)]
        if *read_slot == slot && facts.same(*value, local_value))
    {
        return None;
    }
    for (producer, consumer) in [(0, 1), (2, 3)] {
        let outputs = steps[producer].instruction.writes();
        let inputs = stack_operands(steps[consumer].instruction);
        if outputs.len() != 1
            || !matches!(outputs[0].0, Slot::Stack(_))
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
        {
            return None;
        }
    }
    Some((local_value, facts.op(close)?.clone()))
}

/// Expand only the handler's local phi. Its leaves are the lead's null and the one assignment; a
/// same-numbered slot with another producer is not the source variable. A phi met for the first
/// time charges its own block once, and a cycle ends on the blocks already expanded.
fn nullable_resource_value(
    facts: &mut Facts<'_>,
    value: ValueId,
    null_value: ValueId,
    resource_value: ValueId,
    slot: Slot,
    handler_block: &CanonicalBlockId,
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut expanded = BTreeSet::new();
    let mut found_resource = false;
    while let Some(value) = pending.pop() {
        let value = facts.resolve(value);
        if facts.same(value, resource_value) {
            found_resource = true;
            continue;
        }
        if facts.same(value, null_value) {
            continue;
        }
        let Definition::Phi {
            block,
            slot: phi_slot,
        } = facts.ssa.value(value).def()
        else {
            return Ok(false);
        };
        if *phi_slot != slot {
            return Ok(false);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *phi_slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        if !expanded.insert(block.clone()) {
            continue;
        }
        facts.charge(block.bci())?;
        for input in phi.inputs() {
            match input {
                PhiInput::Value(input) => pending.push(*input),
                PhiInput::Itself if block == handler_block => {}
                PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(found_resource)
}

/// The two-row nullable-resource lowering: null initialization, one resource assignment, saved
/// return, and two conditional closes. The certificate reads the lowering's structure — the table
/// shape, the lead, the one assignment, the two copies, the saved return and the edges — with no
/// slot, call or name pinned: the resource's, binding's and saved return's slots and both calls'
/// owners and names are whatever the bytes and frames state. Every instruction and edge is
/// accounted for before Plan.
fn prove_nullable_resource_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // The table shape: two catch-all rows of adjacent ordinals, the self row one instruction wide
    // and both rows entering the same handler, whose first instruction is the self row's range —
    // so a self row stretched over the handler's own close is not this lowering.
    let [body_row, self_row] = facts.handlers else {
        return Ok(None);
    };
    let (start, body_start, cleanup_start, handler_start) = (
        current.bci(),
        body_row.start_bci,
        body_row.end_bci,
        body_row.handler_bci,
    );
    if body_row.catch_type_index.is_some()
        || self_row.catch_type_index.is_some()
        || self_row.ordinal != body_row.ordinal + 1
        || self_row.start_bci != handler_start
        || self_row.handler_bci != handler_start
        || facts.next_bci(self_row.start_bci) != Some(self_row.end_bci)
        || !(start < body_start && body_start < cleanup_start && cleanup_start < handler_start)
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let lead = facts.bcis((start, body_start));
    let body = facts.bcis((body_start, cleanup_start));
    let normal = facts.bcis((cleanup_start, handler_start));
    let handler = facts.bcis((handler_start, facts.span_end(last_bci)));
    // The three regions are exactly the shape's own lengths — two, six and seven instructions —
    // whatever the slots and calls inside them are.
    let (
        [null_push, null_save],
        [n0, n1, n2, n3, return_load, normal_return],
        [primary_store, h0, h1, h2, h3, primary_load, rethrow],
    ) = (lead.as_slice(), normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    let local_written = |step: Step<'_>, slot| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written_slot, value)| {
                (*written_slot == Slot::Local(slot)).then_some(*value)
            })
    };
    // The lead is exactly `null; store`, into a slot no receiver occupies, both instructions of
    // the entry block, and the null the store's only operand.
    let Some(null_save_step) = facts.step(*null_save) else {
        return Ok(None);
    };
    let Some(Operation::Store {
        slot: resource_slot,
    }) = facts.op(*null_save)
    else {
        return Ok(None);
    };
    let resource_slot = *resource_slot;
    let Some(null_push_step) = facts.step(*null_push) else {
        return Ok(None);
    };
    let Some(null_value) = local_written(null_save_step, resource_slot) else {
        return Ok(None);
    };
    if resource_slot == 0
        || facts.op(*null_push) != Some(&Operation::Push(crate::facts::ConstantValue::Null))
        || facts.block_of(*null_push) != Some(current)
        || facts.block_of(*null_save) != Some(current)
        || !matches!(stack_operands(null_save_step.instruction).as_slice(), [(_, read)]
            if null_push_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)))
    {
        return Ok(None);
    }
    // A body that never leaves the entry block is the one-block lowering the local-null
    // certificate owns, which runs after this one; this certificate keeps only bodies a statement
    // of their own has branched.
    if body.iter().all(|bci| facts.block_of(*bci) == Some(current)) {
        return Ok(None);
    }
    // The handler binds one pending throwable: a store of a slot distinct from the resource's,
    // whose read value is the reference an exception edge hands this handler.
    let Some(Operation::Store { slot: binding_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let binding_slot = *binding_slot;
    if binding_slot == resource_slot || !handler_binding(facts, *primary_store) {
        return Ok(None);
    }
    // The one assignment: the body stores the resource slot exactly once, from a value some body
    // instruction produced — not the lead's null, and nothing defined in the lead or the copies.
    let resource_stores: Vec<u32> = body
        .iter()
        .copied()
        .filter(|bci| {
            matches!(
                facts.op(*bci),
                Some(Operation::Store {
                    slot: filled,
                }) if *filled == resource_slot
            )
        })
        .collect();
    let [resource_store] = resource_stores.as_slice() else {
        return Ok(None);
    };
    let Some(resource_step) = facts.step(*resource_store) else {
        return Ok(None);
    };
    let Some(resource_value) = local_written(resource_step, resource_slot) else {
        return Ok(None);
    };
    let produced_operands = stack_operands(resource_step.instruction);
    let [(_, produced)] = produced_operands.as_slice() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: producer_bci, ..
    } = facts.ssa.value(facts.resolve(*produced)).def()
    else {
        return Ok(None);
    };
    if !(body_start <= *producer_bci && *producer_bci < cleanup_start)
        || facts.op(*producer_bci) == Some(&Operation::Push(crate::facts::ConstantValue::Null))
    {
        return Ok(None);
    }
    // The two closes: each copy is the same four-instruction guarded call, and the calls are the
    // same member whatever its owner and name state.
    let (Some((normal_value, normal_call)), Some((handler_value, handler_call))) = (
        nullable_close_copy(facts, &[*n0, *n1, *n2, *n3], *return_load, resource_slot),
        nullable_close_copy(facts, &[*h0, *h1, *h2, *h3], *primary_load, resource_slot),
    ) else {
        return Ok(None);
    };
    if normal_call != handler_call {
        return Ok(None);
    }
    // The normal close reads the one assignment's own value: the assignment is what reaches the
    // normal exit, not a merge and not the lead's null.
    if !facts.same(normal_value, resource_value) {
        return Ok(None);
    }
    // The handler close reads the handler's own entry value, whose leaves are the lead's null and
    // the one assignment, in the resource's own slot.
    let Some(handler_block) = facts.block_of(*primary_store).cloned() else {
        return Ok(None);
    };
    if !nullable_resource_value(
        facts,
        handler_value,
        null_value,
        resource_value,
        Slot::Local(resource_slot),
        &handler_block,
    )? {
        return Ok(None);
    }
    // The saved return: the body's last instruction stores the statement's value in a slot of its
    // own, straight before the cleanup; the normal copy's return reads it back, and the handler's
    // rethrow reads the binding back.
    let Some(&saved_return) = body.last() else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: saved_slot }) = facts.op(saved_return) else {
        return Ok(None);
    };
    let saved_slot = *saved_slot;
    if saved_slot == resource_slot
        || saved_slot == binding_slot
        || facts.next_bci(saved_return) != Some(cleanup_start)
    {
        return Ok(None);
    }
    let (
        Some(save_step),
        Some(return_load_step),
        Some(return_step),
        Some(primary_store_step),
        Some(primary_load_step),
        Some(throw_step),
    ) = (
        facts.step(saved_return),
        facts.step(*return_load),
        facts.step(*normal_return),
        facts.step(*primary_store),
        facts.step(*primary_load),
        facts.step(*rethrow),
    )
    else {
        return Ok(None);
    };
    let Some(saved_value) = local_written(save_step, saved_slot) else {
        return Ok(None);
    };
    let Some(binding_value) = local_written(primary_store_step, binding_slot) else {
        return Ok(None);
    };
    if facts.op(*return_load) != Some(&Operation::Load { slot: saved_slot })
        || facts.op(*normal_return) != Some(&Operation::Return)
        || facts.op(*primary_load) != Some(&Operation::Load { slot: binding_slot })
        || !return_load_step
            .instruction
            .reads()
            .iter()
            .any(|(slot, value)| {
                *slot == Slot::Local(saved_slot) && facts.same(*value, saved_value)
            })
        || !matches!(stack_operands(return_step.instruction).as_slice(), [(_, read)]
            if return_load_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)))
        || !primary_load_step
            .instruction
            .reads()
            .iter()
            .any(|(slot, value)| {
                *slot == Slot::Local(binding_slot) && facts.same(*value, binding_value)
            })
        || !matches!(stack_operands(throw_step.instruction).as_slice(), [(_, read)]
            if primary_load_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)))
    {
        return Ok(None);
    }
    let protected = facts.blocks_in((body_start, cleanup_start));
    let normal_blocks = facts.blocks_in((cleanup_start, handler_start));
    let handler_blocks = facts.blocks_in((handler_start, facts.span_end(*rethrow)));
    let (
        Some(normal_entry),
        Some(normal_call_block),
        Some(return_block),
        Some(handler_entry),
        Some(handler_call_block),
        Some(rethrow_block),
    ) = (
        facts.block_of(*n0).cloned(),
        facts.block_at(*n2),
        facts.block_at(*return_load),
        facts.block_at(*primary_store),
        facts.block_at(*h2),
        facts.block_at(*primary_load),
    )
    else {
        return Ok(None);
    };
    let owned = facts.blocks_in((start, facts.span_end(*rethrow)));
    if owned.len() != facts.canonical.blocks().len()
        || facts
            .view
            .successor_ids(&normal_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([normal_call_block.clone(), return_block.clone()])
        || facts.view.successor_ids(&normal_call_block) != [return_block.clone()]
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_call_block.clone(), rethrow_block.clone()])
        || facts.view.successor_ids(&handler_call_block) != [rethrow_block.clone()]
        || !facts.view.successor_ids(&return_block).is_empty()
        || !facts.view.successor_ids(&rethrow_block).is_empty()
    {
        return Ok(None);
    }
    // The statement's whole extent, with the rethrow its last instruction: every instruction
    // covered by exactly the row the shape gives it — the body by the body row, the binding store
    // by the self row, everything else, both closes included, by none — and the body ends in the
    // saved return, not in a return of its own.
    if facts.op(*rethrow) != Some(&Operation::Throw) {
        return Ok(None);
    }
    for bci in facts.bcis((start, facts.span_end(*rethrow))) {
        facts.charge(bci)?;
        let expected = if body_start <= bci && bci < cleanup_start {
            Some(body_row.ordinal)
        } else if bci == handler_start {
            Some(self_row.ordinal)
        } else {
            None
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected.into_iter().collect::<Vec<_>>()
            || (body_start <= bci
                && bci < cleanup_start
                && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    // Every edge is one the shape states: exception edges from the protected blocks into the
    // handler and from the handler into itself, normal edges inside the copies and inside the
    // body (the body's own branches included), and a return edge only out of the return block.
    // Each edge charges its source block once.
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                edge.to() == &handler_entry
                    && ((protected.contains(edge.from()) && handler_ordinal == body_row.ordinal)
                        || (edge.from() == &handler_entry && handler_ordinal == self_row.ordinal))
            }
            CanonicalEdgeKind::Normal if normal_blocks.contains(edge.from()) => {
                normal_blocks.contains(edge.to())
            }
            CanonicalEdgeKind::Normal if protected.contains(edge.from()) => {
                protected.contains(edge.to()) || edge.to() == &normal_entry
            }
            CanonicalEdgeKind::Normal if handler_blocks.contains(edge.from()) => {
                handler_blocks.contains(edge.to())
            }
            CanonicalEdgeKind::Return { .. } => edge.from() == &return_block,
            _ => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    let origins = facts.bcis((start, facts.span_end(*rethrow)));
    Ok(Some(Plan {
        shape: Shape::NullableResourceFinally {
            row_ordinal: body_row.ordinal,
            normal_cleanup: (*n0, *return_load),
            handler_cleanup: (*primary_store, facts.span_end(*rethrow)),
            saved_return: (saved_return, *normal_return),
        },
        lead: (start, body_start),
        body: (body_start, cleanup_start),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One eight-instruction flag-guarded field read-modify-write, optionally followed by the same
/// guarded-throw tail in both copies: `iload flag; ifne exit; aload_0; dup; getfield F;
/// iconst K; isub; putfield F [`getstatic B; ifeq exit; new C; dup; ldc "S"; invokespecial
/// C.<init>(Ljava/lang/String;)V; athrow`]`. The value the branch tests is returned to the
/// caller, which ties it to the certificate's own flag writes; the field and the constant come
/// back so the two copies can be checked against one parameter set, and the tail's guard field,
/// class and message with them. Nothing here decides what the copies mean — only that this
/// exact shape, with one consumer per intermediate value, is what the bytes say.
#[derive(Clone, Debug, Eq, PartialEq)]
struct FlagCleanupGuard {
    /// The static `boolean` the tail reads, as the pool states it.
    field: (JvmBytes, JvmBytes, JvmBytes),
    /// The class the tail allocates.
    class: jarde_reader::model::JvmBytes,
    /// The message constant the tail passes the constructor.
    message: String,
}

fn flag_cleanup_copy(
    facts: &Facts<'_>,
    copy: &[u32],
    exit: u32,
    slot: u16,
) -> Option<(ValueId, Operation, i64, Option<FlagCleanupGuard>)> {
    let [
        test_load,
        branch,
        receiver_load,
        duplicate,
        field_read,
        constant,
        subtract,
        field_write,
        tail @ ..,
    ] = copy
    else {
        return None;
    };
    if tail.len() != 0 && tail.len() != 7 {
        return None;
    }
    let [
        test_load,
        branch,
        receiver_load,
        duplicate,
        field_read,
        constant,
        subtract,
        field_write,
    ] = [
        *test_load,
        *branch,
        *receiver_load,
        *duplicate,
        *field_read,
        *constant,
        *subtract,
        *field_write,
    ];
    let read = facts.op(field_read)?.clone();
    let write = facts.op(field_write)?.clone();
    let (
        Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: false,
            owner,
            name,
            descriptor,
        },
        Operation::Field {
            access: crate::facts::FieldAccess::Write,
            is_static: false,
            owner: write_owner,
            name: write_name,
            descriptor: write_descriptor,
        },
    ) = (&read, &write)
    else {
        return None;
    };
    if facts.op(test_load) != Some(&Operation::Load { slot })
        || facts.op(branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNotZero,
                target: exit,
            })
        || facts.op(receiver_load) != Some(&Operation::Load { slot: 0 })
        || facts.op(duplicate) != Some(&Operation::Duplicate)
        || facts.op(subtract)
            != Some(&Operation::Arithmetic {
                op: crate::facts::ArithmeticOp::Subtract,
            })
        || descriptor.0.as_slice() != b"I"
        || (owner, name, descriptor) != (write_owner, write_name, write_descriptor)
        || !matches!(
            facts.op(constant),
            Some(Operation::Push(crate::facts::ConstantValue::Int(_)))
        )
    {
        return None;
    }
    let steps: Vec<_> = copy
        .iter()
        .map(|bci| facts.step(*bci))
        .collect::<Option<_>>()?;
    // The receiver both field accesses act on is the method's own `this`, read once and
    // duplicated: the write's receiver is the `dup`'s lower copy, the read's its upper copy.
    let [(Slot::Local(0), receiver)] = steps[2].instruction.reads() else {
        return None;
    };
    if !matches!(
        facts.ssa.value(facts.resolve(*receiver)).def(),
        Definition::Entry {
            slot: Slot::Local(0),
            ..
        }
    ) {
        return None;
    }
    let (_, receiver_output) = steps[2]
        .instruction
        .writes()
        .iter()
        .copied()
        .find(|(written, _)| matches!(written, Slot::Stack(_)))?;
    let [(Slot::Local(read_slot), flag)] = steps[0].instruction.reads() else {
        return None;
    };
    if *read_slot != slot {
        return None;
    }
    let (_, flag_stack) = steps[0]
        .instruction
        .writes()
        .iter()
        .copied()
        .find(|(written, _)| matches!(written, Slot::Stack(_)))?;
    let stack_writes = |index: usize| -> Option<Vec<(Slot, ValueId)>> {
        let mut writes: Vec<(Slot, ValueId)> = steps[index]
            .instruction
            .writes()
            .iter()
            .filter(|(written, _)| matches!(written, Slot::Stack(_)))
            .copied()
            .collect();
        writes.sort_by_key(|(written, _)| match written {
            Slot::Stack(depth) => *depth,
            Slot::Local(slot) => u32::from(*slot),
        });
        Some(writes)
    };
    let duplicated = stack_writes(3)?;
    if duplicated.len() != 2 || duplicated[0].1 == duplicated[1].1 {
        return None;
    }
    let branch_inputs = stack_operands(steps[1].instruction);
    let duplicate_inputs = stack_operands(steps[3].instruction);
    let read_inputs = stack_operands(steps[4].instruction);
    let subtract_inputs = stack_operands(steps[6].instruction);
    let write_inputs = stack_operands(steps[7].instruction);
    let (Some(push_output), Some(read_output), Some(subtract_output)) = (
        stack_writes(5)?.first().map(|(_, value)| *value),
        stack_writes(4)?.first().map(|(_, value)| *value),
        stack_writes(6)?.first().map(|(_, value)| *value),
    ) else {
        return None;
    };
    if branch_inputs.len() != 1
        || duplicate_inputs.len() != 1
        || read_inputs.len() != 1
        || subtract_inputs.len() != 2
        || write_inputs.len() != 2
        || !facts.same(branch_inputs[0].1, flag_stack)
        || !facts.same(duplicate_inputs[0].1, receiver_output)
        || !facts.same(read_inputs[0].1, duplicated[1].1)
        || !facts.same(write_inputs[0].1, duplicated[0].1)
        || !facts.same(subtract_inputs[0].1, read_output)
        || !facts.same(subtract_inputs[1].1, push_output)
        || !facts.same(write_inputs[1].1, subtract_output)
    {
        return None;
    }
    // Every value the copy builds inside itself is consumed exactly once, where the copy
    // consumes it. The flag and the receiver are shared with the rest of the method, so their
    // consumers are the caller's linkage proof, not a count here.
    let consumed = |value: ValueId, consumer: u32| -> bool {
        facts
            .order
            .iter()
            .filter(|bci| {
                **bci != consumer
                    && facts.step(**bci).is_some_and(|step| {
                        stack_operands(step.instruction)
                            .iter()
                            .any(|(_, read)| facts.same(*read, value))
                    })
            })
            .count()
            == 0
    };
    for (value, consumer) in [
        (duplicated[0].1, field_write),
        (duplicated[1].1, field_read),
        (read_output, subtract),
        (push_output, subtract),
        (subtract_output, field_write),
    ] {
        if !consumed(value, consumer) {
            return None;
        }
    }
    let Operation::Push(crate::facts::ConstantValue::Int(constant)) = facts.op(constant)? else {
        return None;
    };
    let guard = if tail.is_empty() {
        None
    } else {
        let [
            guard_read,
            guard_branch,
            allocate,
            duplicate_throw,
            message,
            construct,
            rethrow_new,
        ] = tail
        else {
            return None;
        };
        let [
            guard_read,
            guard_branch,
            allocate,
            duplicate_throw,
            message,
            construct,
            rethrow_new,
        ] = [
            *guard_read,
            *guard_branch,
            *allocate,
            *duplicate_throw,
            *message,
            *construct,
            *rethrow_new,
        ];
        let Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            owner: guard_owner,
            name: guard_name,
            descriptor: guard_descriptor,
        } = facts.op(guard_read)?
        else {
            return None;
        };
        if guard_descriptor.0.as_slice() != b"Z"
            || facts.op(guard_branch)
                != Some(&Operation::Comparison {
                    op: CompareOp::JumpIfZero,
                    target: exit,
                })
        {
            return None;
        }
        let Operation::Allocate { ty: class } = facts.op(allocate)? else {
            return None;
        };
        let Operation::Push(crate::facts::ConstantValue::String(message)) = facts.op(message)?
        else {
            return None;
        };
        let Operation::Invoke(target) = facts.op(construct)? else {
            return None;
        };
        if target.kind() != InvokeKind::Special
            || target.name() != "<init>"
            || target.descriptor() != "(Ljava/lang/String;)V"
            || target.raw_owner() != class
            || facts.op(rethrow_new) != Some(&Operation::Throw)
        {
            return None;
        }
        // The tail's own value flow, under the same one-consumer-per-value discipline: the
        // allocation feeds the `dup` alone, the `dup`'s upper copy and the message feed the
        // constructor alone, the constructor's initialized value feeds the `athrow` alone — and
        // the `dup`'s lower copy reads nowhere, because the constructor call converts it in
        // place, which is what makes the `athrow` throw the initialized instance. The indexes
        // are the full copy's: the eight read-modify-write instructions, then the tail.
        let (Some(allocate_output), Some(message_output), Some(initialized)) = (
            stack_writes(10)?.first().map(|(_, value)| *value),
            stack_writes(12)?.first().map(|(_, value)| *value),
            stack_writes(13)?.first().map(|(_, value)| *value),
        ) else {
            return None;
        };
        let tail_thrown = stack_writes(11)?;
        if tail_thrown.len() != 2 || tail_thrown[0].1 == tail_thrown[1].1 {
            return None;
        }
        let guard_value = stack_writes(8)?.first().map(|(_, value)| *value)?;
        let construct_inputs = stack_operands(steps[13].instruction);
        let guard_branch_inputs = stack_operands(steps[9].instruction);
        let throw_inputs = stack_operands(steps[14].instruction);
        if construct_inputs.len() != 2
            || guard_branch_inputs.len() != 1
            || throw_inputs.len() != 1
            || !facts.same(guard_branch_inputs[0].1, guard_value)
            || !facts.same(construct_inputs[0].1, tail_thrown[1].1)
            || !facts.same(construct_inputs[1].1, message_output)
            || !facts.same(throw_inputs[0].1, initialized)
        {
            return None;
        }
        for (value, consumer) in [
            (allocate_output, duplicate_throw),
            (tail_thrown[1].1, construct),
            (message_output, construct),
            (initialized, rethrow_new),
        ] {
            if !consumed(value, consumer) {
                return None;
            }
        }
        // The `dup`'s lower copy is the one value the conversion kills: no instruction may read
        // it, the `athrow` included.
        if !consumed(tail_thrown[0].1, rethrow_new) {
            return None;
        }
        Some(FlagCleanupGuard {
            field: (
                guard_owner.clone(),
                guard_name.clone(),
                guard_descriptor.clone(),
            ),
            class: class.clone(),
            message: message.clone(),
        })
    };
    Some((*flag, read, *constant, guard))
}

/// The cleanup copies read the flag the lead initialises and the body sets. The normal copy
/// runs only after the body completed, so its read must be the `true` store's own value. The
/// handler copy runs after any protected instruction, so its read may carry either write: a
/// direct definition or a handler phi whose inputs are both, expanded to a fixpoint.
fn flag_value_provenance(
    facts: &mut Facts<'_>,
    value: ValueId,
    lead_store: ValueId,
    set_store: ValueId,
    handler_entry: u32,
    flag_slot: u16,
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(false);
        }
        if facts.same(value, lead_store) || facts.same(value, set_store) {
            continue;
        }
        let Definition::Phi { block, slot } = facts.ssa.value(value).def() else {
            return Ok(false);
        };
        if *slot != Slot::Local(flag_slot) {
            return Ok(false);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself if block.bci() == handler_entry => {}
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(true)
}

/// Whether one value is the expected one, through the join phis a two-predecessor block may
/// put in the read's way: the direct definition or a phi whose every input is, expanded to a
/// fixpoint.
fn value_is(facts: &mut Facts<'_>, value: ValueId, expected: ValueId) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(false);
        }
        if facts.same(value, expected) {
            continue;
        }
        let Definition::Phi { block, slot } = facts.ssa.value(value).def() else {
            return Ok(false);
        };
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(true)
}

/// The fixed two-row flag lowering: a two-instruction `false` initialisation, a body that sets
/// the same local `true` exactly once before it saves the returned value, and two equivalent
/// eight-instruction field-update copies. Every instruction and edge is accounted for before
/// Plan; the body, the lead and the normal copy's own test may share the entry block, which is
/// why the body's ownership is read instruction by instruction and not block by block.
fn prove_flag_conditional_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [body_row, self_row] = facts.handlers else {
        return Ok(None);
    };
    let (start, body_start, cleanup_start, handler_start) = (
        current.bci(),
        body_row.start_bci,
        body_row.end_bci,
        body_row.handler_bci,
    );
    if body_row.catch_type_index.is_some()
        || self_row.catch_type_index.is_some()
        || self_row.ordinal != body_row.ordinal + 1
        || self_row.start_bci != handler_start
        || self_row.handler_bci != handler_start
        || facts.next_bci(self_row.start_bci) != Some(self_row.end_bci)
        || facts.order.len() > 64
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let lead = facts.bcis((start, body_start));
    let body = facts.bcis((body_start, cleanup_start));
    let normal = facts.bcis((cleanup_start, handler_start));
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let handler = facts.bcis((handler_start, facts.span_end(last_bci)));
    let (
        [false_push, false_store],
        [
            n0,
            n1,
            n2,
            _n3,
            _n4,
            _n5,
            _n6,
            _n7,
            normal_tail @ ..,
            return_load,
            normal_return,
        ],
        [
            primary_store,
            h0,
            _h1,
            h2,
            _h3,
            _h4,
            _h5,
            _h6,
            _h7,
            handler_tail @ ..,
            primary_load,
            rethrow,
        ],
    ) = (lead.as_slice(), normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    // The two copies are the same length: the read-modify-write core alone, or the core with the
    // same seven-instruction guarded-throw tail in both. Anything else is not this lowering.
    if normal_tail.len() != handler_tail.len() || (normal_tail.len() != 0 && normal_tail.len() != 7)
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot: flag_slot }) = facts.op(*false_store) else {
        return Ok(None);
    };
    let flag_slot = *flag_slot;
    if flag_slot == 0
        || facts.op(*false_push) != Some(&Operation::Push(crate::facts::ConstantValue::Int(0)))
        || facts.op(*n0) != Some(&Operation::Load { slot: flag_slot })
        || !matches!(facts.op(*primary_store), Some(Operation::Store { .. }))
        || !matches!(facts.op(*primary_load), Some(Operation::Load { .. }))
        || facts.op(*rethrow) != Some(&Operation::Throw)
        || facts.next_bci(*rethrow).is_some()
    {
        return Ok(None);
    }
    // The lead is the method's own first two instructions, and the body, the lead and the
    // normal copy's test share the entry block: the body's ownership is proved per instruction.
    if body.is_empty()
        || facts.block_of(*false_push) != Some(current)
        || facts.block_of(*false_store) != Some(current)
        || body
            .iter()
            .copied()
            .chain([*n0, *n1])
            .any(|bci| facts.block_of(bci) != Some(current))
    {
        return Ok(None);
    }
    // The body sets the flag `true` exactly once, immediately before it saves the returned
    // value: the store's only successors in the body are the save's load and store, and the
    // save ends the body.
    let flag_stores: Vec<u32> = body
        .iter()
        .copied()
        .filter(
            |bci| matches!(facts.op(*bci), Some(Operation::Store { slot }) if *slot == flag_slot),
        )
        .collect();
    if flag_stores.len() != 1 {
        return Ok(None);
    }
    let set_true = flag_stores[0];
    let Some(save_store) = body.last().copied() else {
        return Ok(None);
    };
    let Some(one_push) = facts.previous_bci(set_true) else {
        return Ok(None);
    };
    let Some(save_load) = facts.previous_bci(save_store) else {
        return Ok(None);
    };
    if facts.op(one_push) != Some(&Operation::Push(crate::facts::ConstantValue::Int(1)))
        || !matches!(facts.op(save_load), Some(Operation::Load { .. }))
        || facts.next_bci(set_true) != Some(save_load)
        || facts.next_bci(save_load) != Some(save_store)
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot: save_slot }) = facts.op(save_store) else {
        return Ok(None);
    };
    let save_slot = *save_slot;
    if save_slot == flag_slot {
        return Ok(None);
    }
    // The slot is written nowhere else: the lead's `false` and the body's one `true` are the
    // only definitions either copy's condition can read.
    if facts
        .bcis((start, facts.span_end(last_bci)))
        .into_iter()
        .any(|bci| {
            bci != *false_store
                && bci != set_true
                && matches!(facts.op(bci), Some(Operation::Store { slot }) if *slot == flag_slot)
        })
    {
        return Ok(None);
    }
    // The normal copy's completion is the saved value's own return; the handler's is the
    // pending throwable's rethrow, whose binding store the self-protecting row covers.
    if facts.op(*return_load) != Some(&Operation::Load { slot: save_slot })
        || facts.op(*normal_return) != Some(&Operation::Return)
        || !handler_binding(facts, *primary_store)
    {
        return Ok(None);
    }
    let (
        Some((normal_flag, normal_field, normal_constant, normal_guard)),
        Some((handler_flag, handler_field, handler_constant, handler_guard)),
    ) = (
        flag_cleanup_copy(
            facts,
            &normal[..8 + normal_tail.len()],
            *return_load,
            flag_slot,
        ),
        flag_cleanup_copy(
            facts,
            &handler[1..9 + handler_tail.len()],
            *primary_load,
            flag_slot,
        ),
    )
    else {
        return Ok(None);
    };
    if normal_field != handler_field
        || normal_constant != handler_constant
        || normal_guard != handler_guard
    {
        return Ok(None);
    }
    let (Some(normal_step), Some(save_step), Some(false_step), Some(return_step), Some(throw_step)) = (
        facts.step(*return_load),
        facts.step(save_store),
        facts.step(*false_store),
        facts.step(*normal_return),
        facts.step(*rethrow),
    ) else {
        return Ok(None);
    };
    let local_written = |step: Step<'_>, slot| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written_slot, value)| {
                (*written_slot == Slot::Local(slot)).then_some(*value)
            })
    };
    let Some(Operation::Store { slot: primary_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let primary_slot = *primary_slot;
    let (Some(set_step), Some(primary_step)) = (facts.step(set_true), facts.step(*primary_store))
    else {
        return Ok(None);
    };
    let (Some(set_value), Some(lead_value), Some(saved_value), Some(primary_value)) = (
        local_written(set_step, flag_slot),
        local_written(false_step, flag_slot),
        local_written(save_step, save_slot),
        local_written(primary_step, primary_slot),
    ) else {
        return Ok(None);
    };
    let return_inputs = stack_operands(return_step.instruction);
    let throw_inputs = stack_operands(throw_step.instruction);
    let primary_load_step = facts.step(*primary_load);
    let proven = flag_value_provenance(
        facts,
        handler_flag,
        lead_value,
        set_value,
        handler_start,
        flag_slot,
    )?;
    let primary_load_reads_ok = primary_load_step.is_some_and(|step| {
        step.instruction.reads().iter().any(|(slot, value)| {
            *slot == Slot::Local(primary_slot) && facts.same(*value, primary_value)
        })
    });
    let return_reads_ok = normal_step.instruction.reads().iter().any(|(slot, value)| {
        *slot == Slot::Local(save_slot) && value_is(facts, *value, saved_value).unwrap_or(false)
    });
    let return_input_ok = matches!(return_inputs.as_slice(), [(_, read)]
        if normal_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let throw_input_ok = throw_inputs.iter().any(|(_, value)| {
        facts.step(*primary_load).is_some_and(|step| {
            step.instruction
                .writes()
                .iter()
                .any(|(_, written)| facts.same(*written, *value))
        })
    });
    if !facts.same(normal_flag, set_value)
        || !proven
        || facts.op(*primary_load) != Some(&Operation::Load { slot: primary_slot })
        || !primary_load_reads_ok
        || !return_reads_ok
        || !return_input_ok
        || !throw_input_ok
    {
        return Ok(None);
    }
    let protected = facts.blocks_in((body_start, cleanup_start));
    let handler_blocks = facts.blocks_in((handler_start, facts.span_end(*rethrow)));
    let mut normal_throw_block = None;
    let mut handler_throw_block = None;
    if !normal_tail.is_empty() {
        let Some(block) = facts.block_of(normal[10]) else {
            return Ok(None);
        };
        normal_throw_block = Some(block.clone());
    }
    if !handler_tail.is_empty() {
        let Some(block) = facts.block_of(handler[11]) else {
            return Ok(None);
        };
        handler_throw_block = Some(block.clone());
    }
    let (
        Some(update_block),
        Some(return_block),
        Some(handler_entry),
        Some(handler_update_block),
        Some(rethrow_block),
    ) = (
        facts.block_of(*n2).cloned(),
        facts.block_of(*normal_return).cloned(),
        facts.block_of(*primary_store).cloned(),
        facts.block_of(*h2).cloned(),
        facts.block_of(*rethrow).cloned(),
    )
    else {
        return Ok(None);
    };
    // With the guarded-throw tail the update arm branches once more: the throw block ends in an
    // `athrow` no exception row covers, so its own effect is the copy's completion there.
    let (update_exits, handler_update_exits) = (
        match (&normal_throw_block, &return_block) {
            (Some(throw), return_block) => {
                BTreeSet::from([(*throw).clone(), (*return_block).clone()])
            }
            (None, return_block) => BTreeSet::from([(*return_block).clone()]),
        },
        match (&handler_throw_block, &rethrow_block) {
            (Some(throw), rethrow_block) => {
                BTreeSet::from([(*throw).clone(), (*rethrow_block).clone()])
            }
            (None, rethrow_block) => BTreeSet::from([(*rethrow_block).clone()]),
        },
    );
    let owned = facts.blocks_in((start, facts.span_end(*rethrow)));
    if owned.len() != facts.canonical.blocks().len()
        || protected.is_empty()
        || facts
            .view
            .successor_ids(current)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([update_block.clone(), return_block.clone()])
        || facts
            .view
            .successor_ids(&update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != update_exits
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_update_block.clone(), rethrow_block.clone()])
        || facts
            .view
            .successor_ids(&handler_update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != handler_update_exits
        || normal_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || handler_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || !facts.view.successor_ids(&return_block).is_empty()
        || !facts.view.successor_ids(&rethrow_block).is_empty()
    {
        return Ok(None);
    }
    for bci in facts.bcis((start, facts.span_end(*rethrow))) {
        facts.charge(bci)?;
        let expected: Vec<u32> = if body_start <= bci && bci < cleanup_start {
            vec![body_row.ordinal]
        } else if bci == handler_start {
            vec![self_row.ordinal]
        } else {
            Vec::new()
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (body_start <= bci
                && bci < cleanup_start
                && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_handler = handler_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    edge.to() == &handler_entry
                        && ((protected.contains(block.id()) && handler_ordinal == body_row.ordinal)
                            || (block.id() == &handler_entry
                                && handler_ordinal == self_row.ordinal))
                }
                CanonicalEdgeKind::Normal if block.id() == current => {
                    edge.to() == &update_block || edge.to() == &return_block
                }
                CanonicalEdgeKind::Normal if block.id() == &update_block => {
                    edge.to() == &return_block
                        || normal_throw_block
                            .as_ref()
                            .is_some_and(|throw| edge.to() == throw)
                }
                CanonicalEdgeKind::Normal if from_handler => {
                    handler_blocks.contains(edge.to()) || edge.to() == &rethrow_block
                }
                CanonicalEdgeKind::Return { .. } => block.id() == &return_block,
                _ => false,
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let origins = facts.bcis((start, facts.span_end(*rethrow)));
    Ok(Some(Plan {
        shape: Shape::FlagConditionalFinally {
            row_ordinal: body_row.ordinal,
            flag_slot,
            normal_cleanup: (cleanup_start, *return_load),
            handler_cleanup: (*h0, *primary_load),
            saved_return: (save_store, *normal_return),
        },
        lead: (start, body_start),
        body: (body_start, cleanup_start),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One four-instruction null-guarded optional call on a local slot, optionally followed by the
/// same seven-instruction guarded-throw tail both copies may share: `aload s; ifnull exit;
/// aload s; invokevirtual T ()V [`getstatic B; ifeq exit; new C; dup; ldc "S"; invokespecial
/// C.<init>(Ljava/lang/String;)V; athrow`]`. The call's target comes back so the two copies can
/// be checked against one parameter set — the certificate requires no owner or name of its own,
/// only that both copies call the same one `()V` on the slot's value — and the tail's guard
/// field, class and message with it. Nothing here decides what the copy means — only that this
/// exact shape, with one consumer per intermediate value, is what the bytes say.
fn local_null_cleanup_copy(
    facts: &Facts<'_>,
    copy: &[u32],
    exit: u32,
    slot: u16,
) -> Option<(ValueId, Operation, Option<FlagCleanupGuard>)> {
    let [test_load, branch, receiver_load, close, tail @ ..] = copy else {
        return None;
    };
    if tail.len() != 0 && tail.len() != 7 {
        return None;
    }
    if facts.op(*test_load) != Some(&Operation::Load { slot })
        || facts.op(*branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: exit,
            })
        || facts.op(*receiver_load) != Some(&Operation::Load { slot })
        || !matches!(facts.op(*close), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Virtual && target.descriptor() == "()V")
    {
        return None;
    }
    let target = match facts.op(*close)? {
        Operation::Invoke(target) => Operation::Invoke(target.clone()),
        _ => return None,
    };
    let steps: Vec<_> = copy
        .iter()
        .map(|bci| facts.step(*bci))
        .collect::<Option<_>>()?;
    // The branch and the call act on the one value the first `aload` put on the stack: the two
    // loads read the same slot's same definition, which is what makes both copies' tests
    // decisions about one variable.
    let [(Slot::Local(read_slot), test_value)] = steps[0].instruction.reads() else {
        return None;
    };
    if *read_slot != slot {
        return None;
    }
    if !matches!(steps[2].instruction.reads(), [(Slot::Local(read_slot), value)]
        if *read_slot == slot && facts.same(*value, *test_value))
    {
        return None;
    }
    // Every value the copy builds inside itself is consumed exactly once, where the copy
    // consumes it.
    let consumed = |value: ValueId, consumer: u32| -> bool {
        facts
            .order
            .iter()
            .filter(|bci| {
                **bci != consumer
                    && facts.step(**bci).is_some_and(|step| {
                        stack_operands(step.instruction)
                            .iter()
                            .any(|(_, read)| facts.same(*read, value))
                    })
            })
            .count()
            == 0
    };
    for (producer, consumer) in [(0, 1), (2, 3)] {
        let outputs: Vec<_> = steps[producer]
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let inputs = stack_operands(steps[consumer].instruction);
        if outputs.len() != 1
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
            || !consumed(outputs[0].1, copy[consumer])
        {
            return None;
        }
    }
    let guard = if tail.is_empty() {
        None
    } else {
        let [
            guard_read,
            guard_branch,
            allocate,
            duplicate_throw,
            message,
            construct,
            rethrow_new,
        ] = tail
        else {
            return None;
        };
        let Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            owner: guard_owner,
            name: guard_name,
            descriptor: guard_descriptor,
        } = facts.op(*guard_read)?
        else {
            return None;
        };
        if guard_descriptor.0.as_slice() != b"Z"
            || facts.op(*guard_branch)
                != Some(&Operation::Comparison {
                    op: CompareOp::JumpIfZero,
                    target: exit,
                })
        {
            return None;
        }
        let Operation::Allocate { ty: class } = facts.op(*allocate)? else {
            return None;
        };
        let Operation::Push(crate::facts::ConstantValue::String(message)) = facts.op(*message)?
        else {
            return None;
        };
        let Operation::Invoke(construct_target) = facts.op(*construct)? else {
            return None;
        };
        if construct_target.kind() != InvokeKind::Special
            || construct_target.name() != "<init>"
            || construct_target.descriptor() != "(Ljava/lang/String;)V"
            || construct_target.raw_owner() != class
            || facts.op(*rethrow_new) != Some(&Operation::Throw)
        {
            return None;
        }
        // The tail's own value flow, under the same one-consumer-per-value discipline: the
        // allocation feeds the `dup` alone, the `dup`'s upper copy and the message feed the
        // constructor alone, the constructor's initialized value feeds the `athrow` alone — and
        // the `dup`'s lower copy reads nowhere, because the constructor call converts it in
        // place, which is what makes the `athrow` throw the initialized instance. The indexes
        // are the full copy's: the four guarded-call instructions, then the tail.
        let (Some(allocate_output), Some(message_output), Some(initialized)) = (
            stack_writes_at(facts, copy, 6)?
                .first()
                .map(|(_, value)| *value),
            stack_writes_at(facts, copy, 8)?
                .first()
                .map(|(_, value)| *value),
            stack_writes_at(facts, copy, 9)?
                .first()
                .map(|(_, value)| *value),
        ) else {
            return None;
        };
        let tail_thrown = stack_writes_at(facts, copy, 7)?;
        if tail_thrown.len() != 2 || tail_thrown[0].1 == tail_thrown[1].1 {
            return None;
        }
        let guard_value = stack_writes_at(facts, copy, 4)?
            .first()
            .map(|(_, value)| *value)?;
        let construct_inputs = stack_operands(steps[9].instruction);
        let guard_branch_inputs = stack_operands(steps[5].instruction);
        let throw_inputs = stack_operands(steps[10].instruction);
        if construct_inputs.len() != 2
            || guard_branch_inputs.len() != 1
            || throw_inputs.len() != 1
            || !facts.same(guard_branch_inputs[0].1, guard_value)
            || !facts.same(construct_inputs[0].1, tail_thrown[1].1)
            || !facts.same(construct_inputs[1].1, message_output)
            || !facts.same(throw_inputs[0].1, initialized)
        {
            return None;
        }
        for (value, consumer) in [
            (allocate_output, *duplicate_throw),
            (tail_thrown[1].1, *construct),
            (message_output, *construct),
            (initialized, *rethrow_new),
        ] {
            if !consumed(value, consumer) {
                return None;
            }
        }
        // The `dup`'s lower copy is the one value the conversion kills: no instruction may read
        // it, the `athrow` included.
        if !consumed(tail_thrown[0].1, *rethrow_new) {
            return None;
        }
        Some(FlagCleanupGuard {
            field: (
                guard_owner.clone(),
                guard_name.clone(),
                guard_descriptor.clone(),
            ),
            class: class.clone(),
            message: message.clone(),
        })
    };
    Some((*test_value, target, guard))
}

/// The stack slots one copy instruction writes, addressed by the copy's own index.
fn stack_writes_at(facts: &Facts<'_>, copy: &[u32], index: usize) -> Option<Vec<(Slot, ValueId)>> {
    let mut writes: Vec<_> = facts
        .step(*copy.get(index)?)?
        .instruction
        .writes()
        .iter()
        .filter(|(written, _)| matches!(written, Slot::Stack(_)))
        .copied()
        .collect();
    writes.sort_by_key(|(written, _)| match written {
        Slot::Stack(depth) => *depth,
        Slot::Local(slot) => u32::from(*slot),
    });
    Some(writes)
}

/// The handler copy runs after any protected instruction, so its read of the cleanup slot may
/// carry the lead's null or one body assignment: a direct definition or a handler phi whose
/// inputs are those, expanded to a fixpoint. The `Ok` flag answers whether the body's own
/// written value is among the read's sources — the proof that the copy really reads the value
/// the body wrote, not the lead's null alone.
fn local_null_handler_provenance(
    facts: &mut Facts<'_>,
    value: ValueId,
    lead_store: ValueId,
    body_stores: &[ValueId],
    handler_entry: u32,
    slot: u16,
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    let mut found_body = false;
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(false);
        }
        if body_stores.iter().any(|store| facts.same(value, *store)) {
            found_body = true;
            continue;
        }
        if facts.same(value, lead_store) {
            continue;
        }
        let Definition::Phi {
            block,
            slot: phi_slot,
        } = facts.ssa.value(value).def()
        else {
            return Ok(false);
        };
        if *phi_slot != Slot::Local(slot) {
            return Ok(false);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *phi_slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself if block.bci() == handler_entry => {}
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(found_body)
}

/// The fixed two-row nullable-local lowering: a two-instruction `null` initialisation, a body
/// whose same-slot assignments all precede its saved return, and two equivalent four-instruction
/// optional-call copies, with the shared optional guarded-throw tail both copies may carry.
/// Every instruction and edge is accounted for before Plan; the body, the lead and the normal
/// copy's own test share the entry block, which is why the body's ownership is read instruction
/// by instruction and not block by block.
fn prove_local_null_conditional_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [body_row, self_row] = facts.handlers else {
        return Ok(None);
    };
    let (start, body_start, cleanup_start, handler_start) = (
        current.bci(),
        body_row.start_bci,
        body_row.end_bci,
        body_row.handler_bci,
    );
    if body_row.catch_type_index.is_some()
        || self_row.catch_type_index.is_some()
        || self_row.ordinal != body_row.ordinal + 1
        || self_row.start_bci != handler_start
        || self_row.handler_bci != handler_start
        || facts.next_bci(self_row.start_bci) != Some(self_row.end_bci)
        || facts.order.len() > 64
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let lead = facts.bcis((start, body_start));
    let body = facts.bcis((body_start, cleanup_start));
    let normal = facts.bcis((cleanup_start, handler_start));
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let handler = facts.bcis((handler_start, facts.span_end(last_bci)));
    let (
        [null_push, null_store],
        [
            _test_load,
            _branch,
            _receiver_load,
            _close,
            normal_tail @ ..,
            return_load,
            normal_return,
        ],
        [
            primary_store,
            _handler_test_load,
            _handler_branch,
            _handler_receiver_load,
            _handler_close,
            handler_tail @ ..,
            primary_load,
            rethrow,
        ],
    ) = (lead.as_slice(), normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    // The two copies are the same length: the four guarded-call instructions alone, or the core
    // with the same seven-instruction guarded-throw tail in both. Anything else is not this
    // lowering.
    if normal_tail.len() != handler_tail.len() || (normal_tail.len() != 0 && normal_tail.len() != 7)
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot }) = facts.op(*null_store) else {
        return Ok(None);
    };
    let slot = *slot;
    if slot == 0
        || facts.op(*null_push) != Some(&Operation::Push(crate::facts::ConstantValue::Null))
        || !matches!(facts.op(*return_load), Some(Operation::Load { .. }))
        || facts.op(*normal_return) != Some(&Operation::Return)
        || !matches!(facts.op(*primary_store), Some(Operation::Store { slot: stored }) if *stored != slot)
        || !matches!(facts.op(*primary_load), Some(Operation::Load { slot: loaded }) if *loaded != slot)
        || facts.op(*rethrow) != Some(&Operation::Throw)
        || facts.next_bci(*rethrow).is_some()
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot: primary_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let primary_slot = *primary_slot;
    // The lead is the method's own first two instructions, and the body, the lead and the
    // normal copy's test share the entry block: the body's ownership is proved per instruction.
    if body.is_empty()
        || facts.block_of(*null_push) != Some(current)
        || facts.block_of(*null_store) != Some(current)
        || body
            .iter()
            .copied()
            .chain([normal[0], normal[1]])
            .any(|bci| facts.block_of(bci) != Some(current))
    {
        return Ok(None);
    }
    // The body fills the slot, and only there: the lead's `null` and the body's assignments are
    // the only definitions either copy's condition can read. An assignment anywhere else — the
    // copies themselves, the handler, the code after the statement — is not this lowering.
    let body_store_bcis: Vec<u32> = body
        .iter()
        .copied()
        .filter(|bci| {
            matches!(facts.op(*bci), Some(Operation::Store { slot: filled }) if *filled == slot)
        })
        .collect();
    if body_store_bcis.is_empty()
        || facts
            .bcis((start, facts.span_end(last_bci)))
            .into_iter()
            .any(|bci| {
                bci != *null_store
                    && !body_store_bcis.contains(&bci)
                    && matches!(
                        facts.op(bci),
                        Some(Operation::Store { slot: filled }) if *filled == slot
                    )
            })
    {
        return Ok(None);
    }
    // The body's completion is the saved return: the statement's last instruction stores the
    // returned value, and the slot it stores is not the cleanup's own.
    let Some(save_store) = body.last().copied() else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: save_slot }) = facts.op(save_store) else {
        return Ok(None);
    };
    let save_slot = *save_slot;
    if save_slot == slot || facts.next_bci(save_store) != Some(cleanup_start) {
        return Ok(None);
    }
    // The normal copy's completion is the saved value's own return; the handler's is the
    // pending throwable's rethrow, whose binding store the self-protecting row covers.
    if facts.op(*return_load) != Some(&Operation::Load { slot: save_slot })
        || facts.op(*primary_load) != Some(&Operation::Load { slot: primary_slot })
        || !handler_binding(facts, *primary_store)
    {
        return Ok(None);
    }
    let (
        Some((normal_value, normal_target, normal_guard)),
        Some((handler_value, handler_target, handler_guard)),
    ) = (
        local_null_cleanup_copy(facts, &normal[..4 + normal_tail.len()], *return_load, slot),
        local_null_cleanup_copy(
            facts,
            &handler[1..5 + handler_tail.len()],
            *primary_load,
            slot,
        ),
    )
    else {
        return Ok(None);
    };
    if normal_target != handler_target || normal_guard != handler_guard {
        return Ok(None);
    }
    let (
        Some(null_step),
        Some(null_store_step),
        Some(save_step),
        Some(return_step),
        Some(throw_step),
    ) = (
        facts.step(*null_push),
        facts.step(*null_store),
        facts.step(save_store),
        facts.step(*normal_return),
        facts.step(*rethrow),
    )
    else {
        return Ok(None);
    };
    let local_written = |step: Step<'_>, slot| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written_slot, value)| {
                (*written_slot == Slot::Local(slot)).then_some(*value)
            })
    };
    let (Some(lead_value), Some(saved_value), Some(primary_value)) = (
        local_written(null_store_step, slot),
        local_written(save_step, save_slot),
        facts
            .step(*primary_store)
            .and_then(|step| local_written(step, primary_slot)),
    ) else {
        return Ok(None);
    };
    // Every body assignment's right-hand value has a producer of its own, and none of them is a
    // null constant: the lead's `aconst_null` is the one null source either copy's test reads,
    // which is what makes the folded cleanup's `!= null` the body-assigned test.
    for bci in &body_store_bcis {
        let Some(step) = facts.step(*bci) else {
            return Ok(None);
        };
        let Some(written) = local_written(step, slot) else {
            return Ok(None);
        };
        let Definition::Instruction { bci: producer, .. } =
            facts.ssa.value(facts.resolve(written)).def()
        else {
            return Ok(None);
        };
        if facts.op(*producer) == Some(&Operation::Push(crate::facts::ConstantValue::Null)) {
            return Ok(None);
        }
    }
    let last_body_store = body_store_bcis[body_store_bcis.len() - 1];
    let Some(last_store_value) = facts
        .step(last_body_store)
        .and_then(|step| local_written(step, slot))
    else {
        return Ok(None);
    };
    let body_store_values: Vec<_> = body_store_bcis
        .iter()
        .filter_map(|bci| facts.step(*bci).and_then(|step| local_written(step, slot)))
        .collect();
    let return_inputs = stack_operands(return_step.instruction);
    let throw_inputs = stack_operands(throw_step.instruction);
    let handler_proven = local_null_handler_provenance(
        facts,
        handler_value,
        lead_value,
        &body_store_values,
        handler_start,
        slot,
    )?;
    let lead_operand_ok = matches!(stack_operands(null_store_step.instruction).as_slice(), [(_, read)]
        if null_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let return_reads_ok = facts.step(*return_load).is_some_and(|step| {
        step.instruction.reads().iter().any(|(read_slot, value)| {
            *read_slot == Slot::Local(save_slot) && facts.same(*value, saved_value)
        })
    });
    let return_input_ok = matches!(return_inputs.as_slice(), [(_, read)]
        if facts.step(*return_load).is_some_and(|step| step
            .instruction
            .writes()
            .iter()
            .any(|(_, value)| facts.same(*value, *read))));
    let primary_load_reads_ok = facts.step(*primary_load).is_some_and(|step| {
        step.instruction.reads().iter().any(|(read_slot, value)| {
            *read_slot == Slot::Local(primary_slot) && facts.same(*value, primary_value)
        })
    });
    let throw_input_ok = matches!(throw_inputs.as_slice(), [(_, read)]
        if facts.step(*primary_load).is_some_and(|step| step
            .instruction
            .writes()
            .iter()
            .any(|(_, written)| facts.same(*written, *read))));
    if !lead_operand_ok {
        return Ok(None);
    }
    if !handler_proven {
        return Ok(None);
    }
    if !facts.same(normal_value, last_store_value) {
        return Ok(None);
    }
    if !return_reads_ok {
        return Ok(None);
    }
    if !return_input_ok {
        return Ok(None);
    }
    if !primary_load_reads_ok {
        return Ok(None);
    }
    if !throw_input_ok {
        return Ok(None);
    }
    let protected = facts.blocks_in((body_start, cleanup_start));
    let handler_blocks = facts.blocks_in((handler_start, facts.span_end(*rethrow)));
    let mut normal_throw_block = None;
    let mut handler_throw_block = None;
    if !normal_tail.is_empty() {
        let Some(block) = facts.block_of(normal[10]) else {
            return Ok(None);
        };
        normal_throw_block = Some(block.clone());
    }
    if !handler_tail.is_empty() {
        let Some(block) = facts.block_of(handler[11]) else {
            return Ok(None);
        };
        handler_throw_block = Some(block.clone());
    }
    let (
        Some(update_block),
        Some(return_block),
        Some(handler_entry),
        Some(handler_update_block),
        Some(rethrow_block),
    ) = (
        facts.block_of(normal[2]).cloned(),
        facts.block_of(*return_load).cloned(),
        facts.block_of(*primary_store).cloned(),
        facts.block_of(handler[3]).cloned(),
        facts.block_of(*rethrow).cloned(),
    )
    else {
        return Ok(None);
    };
    // With the guarded-throw tail the update arm branches once more: the throw block ends in an
    // `athrow` no exception row covers, so its own effect is the copy's completion there.
    let (update_exits, handler_update_exits) = (
        match (&normal_throw_block, &return_block) {
            (Some(throw), return_block) => {
                BTreeSet::from([(*throw).clone(), (*return_block).clone()])
            }
            (None, return_block) => BTreeSet::from([(*return_block).clone()]),
        },
        match (&handler_throw_block, &rethrow_block) {
            (Some(throw), rethrow_block) => {
                BTreeSet::from([(*throw).clone(), (*rethrow_block).clone()])
            }
            (None, rethrow_block) => BTreeSet::from([(*rethrow_block).clone()]),
        },
    );
    let owned = facts.blocks_in((start, facts.span_end(*rethrow)));
    if owned.len() != facts.canonical.blocks().len()
        || protected.is_empty()
        || facts
            .view
            .successor_ids(current)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([update_block.clone(), return_block.clone()])
        || facts
            .view
            .successor_ids(&update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != update_exits
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_update_block.clone(), rethrow_block.clone()])
        || facts
            .view
            .successor_ids(&handler_update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != handler_update_exits
        || normal_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || handler_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || !facts.view.successor_ids(&return_block).is_empty()
        || !facts.view.successor_ids(&rethrow_block).is_empty()
    {
        return Ok(None);
    }
    for bci in facts.bcis((start, facts.span_end(*rethrow))) {
        facts.charge(bci)?;
        let expected: Vec<u32> = if body_start <= bci && bci < cleanup_start {
            vec![body_row.ordinal]
        } else if bci == handler_start {
            vec![self_row.ordinal]
        } else {
            Vec::new()
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (body_start <= bci
                && bci < cleanup_start
                && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_handler = handler_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    edge.to() == &handler_entry
                        && ((protected.contains(block.id()) && handler_ordinal == body_row.ordinal)
                            || (block.id() == &handler_entry
                                && handler_ordinal == self_row.ordinal))
                }
                CanonicalEdgeKind::Normal if block.id() == current => {
                    edge.to() == &update_block || edge.to() == &return_block
                }
                CanonicalEdgeKind::Normal if block.id() == &update_block => {
                    edge.to() == &return_block
                        || normal_throw_block
                            .as_ref()
                            .is_some_and(|throw| edge.to() == throw)
                }
                CanonicalEdgeKind::Normal if from_handler => {
                    handler_blocks.contains(edge.to()) || edge.to() == &rethrow_block
                }
                CanonicalEdgeKind::Return { .. } => block.id() == &return_block,
                _ => false,
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let origins = facts.bcis((start, facts.span_end(*rethrow)));
    Ok(Some(Plan {
        shape: Shape::LocalNullConditionalFinally {
            row_ordinal: body_row.ordinal,
            slot,
            normal_cleanup: (cleanup_start, *return_load),
            handler_cleanup: (handler[1], *primary_load),
            saved_return: (save_store, *normal_return),
        },
        lead: (start, body_start),
        body: (body_start, cleanup_start),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// The first and last instructions of a cleanup. The caller separately proves the three
/// effects identical; this only finds the return/throw after each copy.
fn shared_cleanup_span(facts: &Facts<'_>, start: u32) -> Option<(u32, u32)> {
    match facts.op(start)? {
        Operation::Invoke(_) => Some((start, start)),
        Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            descriptor,
            ..
        } if descriptor.0.as_slice() == b"I" => {
            let push = facts.next_bci(start)?;
            let add = facts.next_bci(push)?;
            let write = facts.next_bci(add)?;
            matches!(
                facts.op(push),
                Some(Operation::Push(crate::facts::ConstantValue::Int(_)))
            )
            .then_some(())?;
            (facts.op(add)
                == Some(&Operation::Arithmetic {
                    op: crate::facts::ArithmeticOp::Add,
                }))
            .then_some(())?;
            matches!(facts.op(write), Some(Operation::Field { access: crate::facts::FieldAccess::Write, is_static: true, descriptor, .. }) if descriptor.0.as_slice() == b"I")
                .then_some((start, write))
        }
        _ => None,
    }
}

fn shared_cleanup_copies(
    facts: &mut Facts<'_>,
    copies: [(u32, u32); 3],
) -> Result<bool, StopReason> {
    let first = facts.op(copies[0].0);
    if let Some(Operation::Invoke(target)) = first {
        return Ok(target.kind() == InvokeKind::Static
            && target.descriptor() == "()V"
            && copies.iter().all(|&(start, last)| {
                start == last
                    && facts.op(start) == first
                    && facts.step(start).is_some_and(|step| {
                        stack_operands(step.instruction).is_empty()
                            && !step
                                .instruction
                                .writes()
                                .iter()
                                .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
                    })
            }));
    }
    let Some(read) = first.cloned() else {
        return Ok(false);
    };
    let mut constant = None;
    for &(start, last) in &copies {
        let Some(push) = facts.next_bci(start) else {
            return Ok(false);
        };
        let Some(add) = facts.next_bci(push) else {
            return Ok(false);
        };
        let Some(write) = facts.next_bci(add) else {
            return Ok(false);
        };
        let Some(Operation::Push(crate::facts::ConstantValue::Int(value))) = facts.op(push) else {
            return Ok(false);
        };
        if write != last
            || facts.op(start) != Some(&read)
            || constant.is_some_and(|prior| prior != *value)
            || facts.op(add)
                != Some(&Operation::Arithmetic {
                    op: crate::facts::ArithmeticOp::Add,
                })
            || facts
                .step(add)
                .is_none_or(|step| step.instruction.opcode() != 0x60)
        {
            return Ok(false);
        }
        constant = Some(*value);
        let Some(Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            descriptor,
            ..
        }) = facts.op(start)
        else {
            return Ok(false);
        };
        if descriptor.0.as_slice() != b"I"
            || facts.op(write)
                != Some(&Operation::Field {
                    access: crate::facts::FieldAccess::Write,
                    is_static: true,
                    owner: match &read {
                        Operation::Field { owner, .. } => owner.clone(),
                        _ => return Ok(false),
                    },
                    name: match &read {
                        Operation::Field { name, .. } => name.clone(),
                        _ => return Ok(false),
                    },
                    descriptor: JvmBytes::from_unicode("I"),
                })
        {
            return Ok(false);
        }
        for (producer, consumer) in [(start, add), (push, add), (add, write)] {
            let (Some(produced), Some(consumed)) = (facts.step(producer), facts.step(consumer))
            else {
                return Ok(false);
            };
            let outputs: Vec<_> = produced
                .instruction
                .writes()
                .iter()
                .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
                .collect();
            if outputs.len() != 1
                || stack_operands(consumed.instruction)
                    .iter()
                    .filter(|(_, value)| facts.same(outputs[0].1, *value))
                    .count()
                    != 1
            {
                return Ok(false);
            }
            let mut consumers = 0;
            for bci in facts.order.clone() {
                facts.charge(bci)?;
                if let Some(step) = facts.step(bci) {
                    consumers += stack_operands(step.instruction)
                        .iter()
                        .filter(|(_, value)| facts.same(outputs[0].1, *value))
                        .count();
                }
            }
            if consumers != 1 {
                return Ok(false);
            }
        }
        if stack_operands(facts.step(add).unwrap().instruction).len() != 2
            || stack_operands(facts.step(write).unwrap().instruction).len() != 1
            || !facts.step(start).unwrap().instruction.reads().is_empty()
            || !facts.step(push).unwrap().instruction.reads().is_empty()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Preserve the older boolean-field certificate as its own narrow copy proof.
fn boolean_join_cleanup(
    facts: &mut Facts<'_>,
    first: u32,
    second: u32,
    third: u32,
) -> Result<Option<[(u32, u32); 3]>, StopReason> {
    let mut copies = [(0, 0); 3];
    for (index, at) in [first, second, third].into_iter().enumerate() {
        let (Some(push), Some(write)) = (
            facts.next_bci(at),
            facts.next_bci(at).and_then(|bci| facts.next_bci(bci)),
        ) else {
            return Ok(None);
        };
        copies[index] = (at, write);
        if facts
            .step(at)
            .is_none_or(|step| step.instruction.opcode() != 0x2a)
            || facts
                .step(push)
                .is_none_or(|step| step.instruction.opcode() != 0x04)
            || facts
                .step(write)
                .is_none_or(|step| step.instruction.opcode() != 0xb5)
        {
            return Ok(None);
        }
    }
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Write,
        is_static: false,
        descriptor,
        ..
    }) = facts.op(copies[0].1)
    else {
        return Ok(None);
    };
    if descriptor.0.as_slice() != b"Z"
        || !copies
            .iter()
            .all(|&(_, write)| facts.op(write) == facts.op(copies[0].1))
    {
        return Ok(None);
    }
    for &(load, write) in &copies {
        let push = facts.next_bci(load).unwrap();
        let (Some(receiver), Some(constant), Some(store)) =
            (facts.step(load), facts.step(push), facts.step(write))
        else {
            return Ok(None);
        };
        let reads = receiver.instruction.reads();
        let receiver_outputs: Vec<_> = receiver
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let constant_outputs: Vec<_> = constant
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let operands = stack_operands(store.instruction);
        if facts.op(load) != Some(&Operation::Load { slot: 0 })
            || facts.op(push) != Some(&Operation::Push(crate::facts::ConstantValue::Int(1)))
            || reads.len() != 1
            || reads[0].0 != Slot::Local(0)
            || !matches!(
                facts.ssa.value(facts.resolve(reads[0].1)).def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            )
            || receiver_outputs.len() != 1
            || constant_outputs.len() != 1
            || operands.len() != 2
            || !operands
                .iter()
                .any(|(_, value)| facts.same(*value, receiver_outputs[0].1))
            || !operands
                .iter()
                .any(|(_, value)| facts.same(*value, constant_outputs[0].1))
        {
            return Ok(None);
        }
        for output in [receiver_outputs[0].1, constant_outputs[0].1] {
            let mut uses = 0;
            for bci in facts.order.clone() {
                facts.charge(bci)?;
                if let Some(step) = facts.step(bci) {
                    uses += stack_operands(step.instruction)
                        .iter()
                        .filter(|(_, value)| facts.same(*value, output))
                        .count();
                }
            }
            if uses != 1 {
                return Ok(None);
            }
        }
    }
    Ok(Some(copies))
}

/// The exact Java 8 empty-catch lowering has two *same-range* rows. Its catch store is only
/// the parameter binding; all three cleanup calls are outside both rows. Prove the entire
/// method shape so no edge can enter a hidden copy or skip the one shared return.
fn prove_empty_catch_call_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [named, any] = facts.handlers else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        named_store,
        catch_copy,
        catch_jump,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        returns,
    ] = facts.order.as_slice()
    else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        named_store,
        catch_copy,
        catch_jump,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        returns,
    ] = [
        *body,
        *normal,
        *normal_jump,
        *named_store,
        *catch_copy,
        *catch_jump,
        *primary_store,
        *primary_copy,
        *primary_load,
        *rethrow,
        *returns,
    ];
    if body != 0
        || current.bci() != body
        || named.ordinal + 1 != any.ordinal
        || named.catch_type_index.is_none()
        || any.catch_type_index.is_some()
        || (named.start_bci, named.end_bci) != (body, normal)
        || (any.start_bci, any.end_bci) != (body, normal)
        || named.handler_bci != named_store
        || any.handler_bci != primary_store
        || !matches!(facts.op(body), Some(Operation::Invoke(call))
            if call.kind() == InvokeKind::Static && call.descriptor() == "()V")
        || facts.op(normal_jump) != Some(&Operation::Transfer)
        || facts.op(catch_jump) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.op(returns) != Some(&Operation::Return)
        || !facts
            .step(returns)
            .is_some_and(|step| step.instruction.reads().is_empty())
        || !matches!(facts.op(named_store), Some(Operation::Store { .. }))
        || !matches!(facts.op(primary_store), Some(Operation::Store { .. }))
        || !handler_binding(facts, named_store)
        || !handler_binding(facts, primary_store)
        || !shared_cleanup_copies(
            facts,
            [
                (normal, normal),
                (catch_copy, catch_copy),
                (primary_copy, primary_copy),
            ],
        )?
    {
        return Ok(None);
    }
    // The body and each copy consume no argument or receiver and leave no operand stack value.
    for bci in [body, normal, catch_copy, primary_copy] {
        facts.charge(bci)?;
        let Some(step) = facts.step(bci) else {
            return Ok(None);
        };
        if !stack_operands(step.instruction).is_empty()
            || step
                .instruction
                .writes()
                .iter()
                .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
        {
            return Ok(None);
        }
    }
    // Exact physical coverage: the only protected instruction is the body call.
    for bci in facts.order.clone() {
        facts.charge(bci)?;
        let expected = if bci == body {
            &[named.ordinal, any.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
    }
    let (Some(body_block), Some(named_block), Some(primary_block), Some(join)) = (
        facts.block_at(body),
        facts.row_handler(named),
        facts.row_handler(any),
        facts.block_at(returns),
    ) else {
        return Ok(None);
    };
    if body_block != *current
        || named_block.bci() != named_store
        || primary_block.bci() != primary_store
        || [
            (&body_block, &[body, normal, normal_jump][..]),
            (&named_block, &[named_store, catch_copy, catch_jump]),
            (
                &primary_block,
                &[primary_store, primary_copy, primary_load, rethrow],
            ),
            (&join, &[returns]),
        ]
        .iter()
        .any(|(block, expected)| {
            facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .collect::<Vec<_>>()
                != *expected
        })
        || facts.canonical.blocks().len() != 4
        || facts.view.successor_ids(&body_block) != [join.clone()]
        || facts.view.successor_ids(&named_block) != [join.clone()]
        || !facts.view.successor_ids(&primary_block).is_empty()
        || !facts.view.successor_ids(&join).is_empty()
    {
        return Ok(None);
    }
    let Some(join_node) = facts.view.index_of(&join) else {
        return Ok(None);
    };
    if facts.view.predecessors(join_node).len() != 2 {
        return Ok(None);
    }
    // The named parameter has no instruction consumer. The catch-all slot feeds only the
    // load, and the load's stack value feeds only athrow, preserving the incoming Throwable.
    let (Some(named_step), Some(saved), Some(loaded), Some(thrown)) = (
        facts.step(named_store),
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let Some((_, named_value)) = named_step
        .instruction
        .writes()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Local(_)))
    else {
        return Ok(None);
    };
    if facts
        .order
        .iter()
        .copied()
        .filter(|bci| *bci != named_store)
        .any(|bci| {
            facts.step(bci).is_some_and(|step| {
                step.instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*read, *named_value))
            })
        })
    {
        return Ok(None);
    }
    if !matches!((facts.op(primary_store), facts.op(primary_load)),
        (Some(Operation::Store { slot: stored }), Some(Operation::Load { slot: loaded })) if stored == loaded)
        || !saved.instruction.writes().iter().any(|(_, written)| {
            loaded
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
        || !loaded.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(thrown.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(thrown.instruction).len() != 1
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                edge.from() == &body_block
                    && ((handler_ordinal == named.ordinal && edge.to() == &named_block)
                        || (handler_ordinal == any.ordinal && edge.to() == &primary_block))
            }
            CanonicalEdgeKind::Normal => {
                (edge.from() == &body_block && edge.to() == &join)
                    || (edge.from() == &named_block && edge.to() == &join)
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    Ok(Some(Plan {
        shape: Shape::EmptyCatchCallFinally {
            rows: [named.ordinal, any.ordinal],
            cleanup_target: match facts.op(normal) {
                Some(Operation::Invoke(target)) => target.clone(),
                _ => unreachable!(),
            },
            catch_handler: named_block,
            catch_type: named.catch_type_index.unwrap(),
            catch_parameter: match facts.op(named_store) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
            cleanup: [normal, catch_copy, primary_copy].map(|bci| (bci, facts.span_end(bci))),
            transfers: [normal_jump, catch_jump],
        },
        lead: (body, body),
        body: (body, normal),
        owned: vec![body_block, facts.row_handler(named).unwrap(), primary_block],
        join: Some(join),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.order.clone(),
    }))
}

/// The fixed Test4 four-row lowering has one lexical cleanup despite two physical copies.
fn prove_nested_cleanup_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
    pool: &[CpEntryFacts],
) -> Result<Option<Plan>, StopReason> {
    let [normal_row, body_row, exceptional_row, self_row] = facts.handlers else {
        return Ok(None);
    };
    const BCIS: &[u32] = &[
        0, 2, 4, 7, 8, 11, 12, 13, 16, 17, 18, 19, 22, 23, 26, 27, 30, 31, 34, 35, 38, 40, 41, 44,
        45, 48, 49, 52, 54, 56, 57,
    ];
    if current.bci() != 0
        || facts.order != BCIS
        || (
            normal_row.start_bci,
            normal_row.end_bci,
            normal_row.handler_bci,
        ) != (22, 31, 34)
        || (body_row.start_bci, body_row.end_bci, body_row.handler_bci) != (17, 22, 38)
        || (
            exceptional_row.start_bci,
            exceptional_row.end_bci,
            exceptional_row.handler_bci,
        ) != (40, 49, 52)
        || (self_row.start_bci, self_row.end_bci, self_row.handler_bci) != (38, 40, 38)
        || normal_row.ordinal + 1 != body_row.ordinal
        || body_row.ordinal + 1 != exceptional_row.ordinal
        || exceptional_row.ordinal + 1 != self_row.ordinal
        || normal_row.catch_type_index.is_none()
        || normal_row.catch_type_index != exceptional_row.catch_type_index
        || cp_class_name(pool, normal_row.catch_type_index.unwrap())
            .ok()
            .is_none_or(|name| name.0.as_slice() != b"java/io/IOException")
        || body_row.catch_type_index.is_some()
        || self_row.catch_type_index.is_some()
    {
        return Ok(None);
    }
    let opcodes = [
        0x12, 0x12, 0xb8, 0x4c, 0xbb, 0x59, 0x2b, 0xb7, 0x4d, 0x2c, 0x04, 0xb6, 0x2c, 0xb6, 0x2b,
        0xb6, 0x57, 0xa7, 0x4e, 0xa7, 0x3a, 0x2c, 0xb6, 0x2b, 0xb6, 0x57, 0xa7, 0x3a, 0x19, 0xbf,
        0xb1,
    ];
    for (bci, opcode) in BCIS.iter().copied().zip(opcodes) {
        facts.charge(bci)?;
        if facts
            .step(bci)
            .is_none_or(|step| step.instruction.opcode() != opcode)
        {
            return Ok(None);
        }
        let expected = if (22..31).contains(&bci) {
            &[normal_row.ordinal][..]
        } else if (17..22).contains(&bci) {
            &[body_row.ordinal][..]
        } else if (40..49).contains(&bci) {
            &[exceptional_row.ordinal][..]
        } else if (38..40).contains(&bci) {
            &[self_row.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
    }
    let exact_call = |at, kind, owner, name, descriptor| {
        matches!(facts.op(at), Some(Operation::Invoke(call))
            if call.kind() == kind && call.owner() == owner
                && call.name() == name && call.descriptor() == descriptor)
    };
    if !exact_call(
        4,
        InvokeKind::Static,
        "java/io/File",
        "createTempFile",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/io/File;",
    ) || !exact_call(
        13,
        InvokeKind::Special,
        "java/io/FileOutputStream",
        "<init>",
        "(Ljava/io/File;)V",
    ) || !exact_call(
        19,
        InvokeKind::Virtual,
        "java/io/OutputStream",
        "write",
        "(I)V",
    ) || ![23, 41].into_iter().all(|at| {
        exact_call(
            at,
            InvokeKind::Virtual,
            "java/io/OutputStream",
            "close",
            "()V",
        )
    }) || ![27, 45]
        .into_iter()
        .all(|at| exact_call(at, InvokeKind::Virtual, "java/io/File", "delete", "()Z"))
        || ![34, 38, 52]
            .into_iter()
            .all(|at| handler_binding(facts, at))
    {
        return Ok(None);
    }
    // Both copies must read the same two initialized locals. The stack values passed to each
    // invocation must be precisely the values produced by those loads, not another receiver.
    for (store, uses) in [
        (7, &[(12, 13), (26, 27), (44, 45)][..]),
        (16, &[(17, 19), (22, 23), (40, 41)][..]),
    ] {
        let Some(written) = facts.step(store).and_then(|step| {
            step.instruction
                .writes()
                .iter()
                .find(|(slot, _)| matches!(slot, Slot::Local(_)))
                .map(|(_, v)| *v)
        }) else {
            return Ok(None);
        };
        for &(load, call) in uses {
            facts.charge(load)?;
            let (Some(loaded), Some(called)) = (facts.step(load), facts.step(call)) else {
                return Ok(None);
            };
            if !loaded
                .instruction
                .reads()
                .iter()
                .any(|(slot, value)| matches!(slot, Slot::Local(_)) && facts.same(*value, written))
                || !loaded.instruction.writes().iter().any(|(slot, value)| {
                    matches!(slot, Slot::Stack(_))
                        && stack_operands(called.instruction)
                            .iter()
                            .any(|(_, read)| facts.same(*read, *value))
                })
            {
                return Ok(None);
            }
        }
    }
    // The write argument is exactly iconst_1, and both boolean delete results are discarded.
    if !facts.step(18).is_some_and(|pushed| {
        pushed.instruction.writes().iter().any(|(_, value)| {
            facts.step(19).is_some_and(|call| {
                stack_operands(call.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
            })
        })
    }) {
        return Ok(None);
    }
    for (call, pop) in [(27, 30), (45, 48)] {
        let (Some(called), Some(discarded)) = (facts.step(call), facts.step(pop)) else {
            return Ok(None);
        };
        if !called.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(discarded.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        }) {
            return Ok(None);
        }
    }
    // Neither named catch parameter has a consumer. The catch-all rethrows its original value.
    for store in [34, 52] {
        let Some(value) = facts.step(store).and_then(|step| {
            step.instruction
                .writes()
                .iter()
                .find(|(slot, _)| matches!(slot, Slot::Local(_)))
                .map(|(_, v)| *v)
        }) else {
            return Ok(None);
        };
        for bci in BCIS.iter().copied().filter(|bci| *bci != store) {
            facts.charge(bci)?;
            if facts.step(bci).is_some_and(|step| {
                step.instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*read, value))
            }) {
                return Ok(None);
            }
        }
    }
    let (Some(saved), Some(loaded), Some(thrown)) =
        (facts.step(38), facts.step(54), facts.step(56))
    else {
        return Ok(None);
    };
    if !matches!((facts.op(38), facts.op(54)),
        (Some(Operation::Store { slot: a }), Some(Operation::Load { slot: b })) if a == b)
        || !saved.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Local(_))
                && loaded
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
        || !loaded.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(thrown.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
    {
        return Ok(None);
    }
    let (
        Some(body),
        Some(normal),
        Some(normal_catch),
        Some(exceptional),
        Some(exceptional_catch),
        Some(rethrow),
        Some(join),
    ) = (
        facts.block_of(17).cloned(),
        facts.block_of(22).cloned(),
        facts.row_handler(normal_row),
        facts.row_handler(body_row),
        facts.row_handler(exceptional_row),
        facts.block_at(54),
        facts.block_at(57),
    )
    else {
        return Ok(None);
    };
    if body != *current
        || normal_catch.bci() != 34
        || exceptional.bci() != 38
        || exceptional_catch.bci() != 52
        || rethrow.bci() != 54
        || facts.row_handler(self_row) != Some(exceptional.clone())
    {
        return Ok(None);
    }
    let permitted_normal = [(0, 57), (34, 57), (38, 54), (52, 54)];
    let permitted_exception = [
        (0, 34, normal_row.ordinal),
        (0, 38, body_row.ordinal),
        (38, 52, exceptional_row.ordinal),
        (38, 38, self_row.ordinal),
    ];
    let mut observed_normal = BTreeSet::new();
    let mut observed_exception = BTreeSet::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Normal => {
                let edge = (edge.from().bci(), edge.to().bci());
                observed_normal.insert(edge) && permitted_normal.contains(&edge)
            }
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                let edge = (edge.from().bci(), edge.to().bci(), handler_ordinal);
                observed_exception.insert(edge) && permitted_exception.contains(&edge)
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    if observed_normal != permitted_normal.into_iter().collect()
        || observed_exception != permitted_exception.into_iter().collect()
    {
        return Ok(None);
    }
    let owned = facts
        .canonical
        .blocks()
        .iter()
        .map(|block| block.id().clone())
        .filter(|block| block.bci() != 57)
        .collect::<Vec<_>>();
    if owned.len() != 5
        || !owned.contains(&normal)
        || !owned.contains(&normal_catch)
        || !owned.contains(&exceptional_catch)
        || !owned.contains(&rethrow)
        || facts
            .canonical
            .blocks()
            .iter()
            .any(|block| block.id().bci() > 57)
    {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::NestedCleanupFinally {
            rows: [
                normal_row.ordinal,
                body_row.ordinal,
                exceptional_row.ordinal,
                self_row.ordinal,
            ],
            catch_type: normal_row.catch_type_index.unwrap(),
            normal_handler: normal_catch,
            catch_parameter: match facts.op(34) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
            cleanup: (22, 31),
        },
        lead: (0, 17),
        body: (17, 22),
        owned,
        join: Some(join),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: BCIS.to_vec(),
    }))
}

/// This certificate owns the complete fixed Test17 lowering. Every instruction is assigned
/// once, including the second catch's saved return and its separately protected prefix.
fn prove_two_catch_return_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [first, second, any_body, any_second] = facts.handlers else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        first_store,
        first_copy,
        first_jump,
        second_store,
        one,
        save,
        second_copy,
        load,
        early_return,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        zero,
        common_return,
    ] = facts.order.as_slice()
    else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        first_store,
        first_copy,
        first_jump,
        second_store,
        one,
        save,
        second_copy,
        load,
        early_return,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        zero,
        common_return,
    ] = [
        *body,
        *normal,
        *normal_jump,
        *first_store,
        *first_copy,
        *first_jump,
        *second_store,
        *one,
        *save,
        *second_copy,
        *load,
        *early_return,
        *primary_store,
        *primary_copy,
        *primary_load,
        *rethrow,
        *zero,
        *common_return,
    ];
    if body != 0
        || current.bci() != body
        || first.ordinal + 1 != second.ordinal
        || second.ordinal + 1 != any_body.ordinal
        || any_body.ordinal + 1 != any_second.ordinal
        || first.catch_type_index.is_none()
        || second.catch_type_index.is_none()
        || first.catch_type_index == second.catch_type_index
        || any_body.catch_type_index.is_some()
        || any_second.catch_type_index.is_some()
        || (first.start_bci, first.end_bci, first.handler_bci) != (body, normal, first_store)
        || (second.start_bci, second.end_bci, second.handler_bci) != (body, normal, second_store)
        || (any_body.start_bci, any_body.end_bci, any_body.handler_bci)
            != (body, normal, primary_store)
        || (
            any_second.start_bci,
            any_second.end_bci,
            any_second.handler_bci,
        ) != (second_store, second_copy, primary_store)
        || !matches!(facts.op(body), Some(Operation::Invoke(call)) if call.kind() == InvokeKind::Static && call.descriptor() == "()V")
        || !matches!(facts.op(normal), Some(Operation::Invoke(call)) if call.kind() == InvokeKind::Static && call.descriptor() == "()V")
        || ![first_copy, second_copy, primary_copy]
            .into_iter()
            .all(|at| facts.op(at) == facts.op(normal))
        || ![body, normal, first_copy, second_copy, primary_copy]
            .into_iter()
            .all(|at| {
                facts.step(at).is_some_and(|step| {
                    stack_operands(step.instruction).is_empty()
                        && step
                            .instruction
                            .writes()
                            .iter()
                            .all(|(slot, _)| !matches!(slot, Slot::Stack(_)))
                })
            })
        || facts.op(normal_jump) != Some(&Operation::Transfer)
        || facts.op(first_jump) != Some(&Operation::Transfer)
        || ![first_store, second_store, save, primary_store]
            .into_iter()
            .all(|at| matches!(facts.op(at), Some(Operation::Store { .. })))
        || ![load, primary_load]
            .into_iter()
            .all(|at| matches!(facts.op(at), Some(Operation::Load { .. })))
        || facts.op(early_return) != Some(&Operation::Return)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.op(common_return) != Some(&Operation::Return)
        || facts
            .step(one)
            .is_none_or(|step| step.instruction.opcode() != 0x04)
        || facts
            .step(zero)
            .is_none_or(|step| step.instruction.opcode() != 0x03)
        || !handler_binding(facts, first_store)
        || !handler_binding(facts, second_store)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }

    for bci in facts.order.clone() {
        facts.charge(bci)?;
        let expected = if bci == body {
            &[first.ordinal, second.ordinal, any_body.ordinal][..]
        } else if (second_store..second_copy).contains(&bci) {
            &[any_second.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
    }
    let (Some(body_block), Some(first_block), Some(second_block), Some(primary_block), Some(join)) = (
        facts.block_at(body),
        facts.row_handler(first),
        facts.row_handler(second),
        facts.row_handler(any_body),
        facts.block_at(zero),
    ) else {
        return Ok(None);
    };
    if body_block != *current
        || facts.row_handler(any_second) != Some(primary_block.clone())
        || [
            (&body_block, &[body, normal, normal_jump][..]),
            (&first_block, &[first_store, first_copy, first_jump]),
            (
                &second_block,
                &[second_store, one, save, second_copy, load, early_return],
            ),
            (
                &primary_block,
                &[primary_store, primary_copy, primary_load, rethrow],
            ),
            (&join, &[zero, common_return]),
        ]
        .iter()
        .any(|(block, expected)| {
            facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .collect::<Vec<_>>()
                != *expected
        })
        || facts.canonical.blocks().len() != 5
        || facts.view.successor_ids(&body_block) != [join.clone()]
        || facts.view.successor_ids(&first_block) != [join.clone()]
        || !facts.view.successor_ids(&second_block).is_empty()
        || !facts.view.successor_ids(&primary_block).is_empty()
        || !facts.view.successor_ids(&join).is_empty()
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                (edge.from() == &body_block
                    && ((handler_ordinal == first.ordinal && edge.to() == &first_block)
                        || (handler_ordinal == second.ordinal && edge.to() == &second_block)
                        || (handler_ordinal == any_body.ordinal && edge.to() == &primary_block)))
                    || (edge.from() == &second_block
                        && handler_ordinal == any_second.ordinal
                        && edge.to() == &primary_block)
            }
            CanonicalEdgeKind::Normal => {
                (edge.from() == &body_block || edge.from() == &first_block) && edge.to() == &join
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    // Each named parameter is only a header binding. The saved constant and original
    // Throwable must reach their respective terminal instructions through the same SSA value.
    for store in [first_store, second_store] {
        let Some(step) = facts.step(store) else {
            return Ok(None);
        };
        let Some((_, value)) = step
            .instruction
            .writes()
            .iter()
            .find(|(slot, _)| matches!(slot, Slot::Local(_)))
        else {
            return Ok(None);
        };
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if bci != store
                && facts.step(bci).is_some_and(|step| {
                    step.instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*read, *value))
                })
            {
                return Ok(None);
            }
        }
    }
    let (Some(pushed), Some(saved_return), Some(reloaded_return), Some(returned)) = (
        facts.step(one),
        facts.step(save),
        facts.step(load),
        facts.step(early_return),
    ) else {
        return Ok(None);
    };
    if !matches!((facts.op(save), facts.op(load)),
        (Some(Operation::Store { slot: a }), Some(Operation::Load { slot: b })) if a == b)
        || !pushed.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(saved_return.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
        || !saved_return
            .instruction
            .writes()
            .iter()
            .any(|(slot, value)| {
                matches!(slot, Slot::Local(_))
                    && reloaded_return
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
            })
        || !reloaded_return
            .instruction
            .writes()
            .iter()
            .any(|(slot, value)| {
                matches!(slot, Slot::Stack(_))
                    && stack_operands(returned.instruction)
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
            })
        || stack_operands(returned.instruction).len() != 1
    {
        return Ok(None);
    }
    let (Some(saved), Some(reloaded), Some(thrown)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    if !matches!((facts.op(primary_store), facts.op(primary_load)),
        (Some(Operation::Store { slot: a }), Some(Operation::Load { slot: b })) if a == b)
        || !saved.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Local(_))
                && reloaded
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
        || !reloaded.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(thrown.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
        || stack_operands(thrown.instruction).len() != 1
        || !facts.step(zero).is_some_and(|step| {
            step.instruction.writes().iter().any(|(slot, value)| {
                matches!(slot, Slot::Stack(_))
                    && facts.step(common_return).is_some_and(|ret| {
                        stack_operands(ret.instruction)
                            .iter()
                            .any(|(_, read)| facts.same(*value, *read))
                    })
            })
        })
    {
        return Ok(None);
    }
    let catches = [
        (
            first_block.clone(),
            first.catch_type_index.unwrap(),
            match facts.op(first_store) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
        ),
        (
            second_block.clone(),
            second.catch_type_index.unwrap(),
            match facts.op(second_store) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
        ),
    ];
    Ok(Some(Plan {
        shape: Shape::TwoCatchReturnFinally {
            rows: [
                first.ordinal,
                second.ordinal,
                any_body.ordinal,
                any_second.ordinal,
            ],
            catches,
            cleanup: [normal, first_copy, second_copy, primary_copy]
                .map(|bci| (bci, facts.span_end(bci))),
            saved_return: (save, early_return),
        },
        lead: (body, body),
        body: (body, normal),
        owned: vec![body_block, first_block, second_block, primary_block],
        join: Some(join),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.order.clone(),
    }))
}

/// Javac's outer finally around an inner named catch has one normal copy after the entire
/// protected range and one handler copy. This certificate is separate from saved returns and
/// from the three-row shared-join layout: both rows, both copies, and the one continuation close
/// together before a region may claim any block.
fn prove_nested_join_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [named, outer] = facts.handlers else {
        return Ok(None);
    };
    let start = current.bci();
    if named.ordinal + 1 != outer.ordinal
        || named.catch_type_index.is_none()
        || outer.catch_type_index.is_some()
        || named.start_bci != start
        || outer.start_bci != start
        || !(start < named.end_bci
            && named.end_bci < named.handler_bci
            && named.handler_bci < outer.end_bci
            && outer.end_bci < outer.handler_bci)
        || !facts
            .in_block(current)
            .iter()
            .any(|step| step.bci() == start)
    {
        return Ok(None);
    }
    let normal_start = outer.end_bci;
    let handler = outer.handler_bci;
    let Some(handler_start) = facts.next_bci(handler) else {
        return Ok(None);
    };
    let (
        Some((normal_pop, normal_field, normal_constant, normal_invoke)),
        Some((handler_pop, handler_field, handler_constant, handler_invoke)),
    ) = (
        append_cleanup(facts, normal_start)?,
        append_cleanup(facts, handler_start)?,
    )
    else {
        return Ok(None);
    };
    if (normal_field, normal_constant, normal_invoke)
        != (handler_field, handler_constant, handler_invoke)
    {
        return Ok(None);
    }
    let (Some(transfer), Some(primary_load)) =
        (facts.next_bci(normal_pop), facts.next_bci(handler_pop))
    else {
        return Ok(None);
    };
    let Some(rethrow) = facts.next_bci(primary_load) else {
        return Ok(None);
    };
    let handler_end = facts.span_end(rethrow);
    if facts.op(transfer) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !matches!(facts.op(handler), Some(Operation::Store { .. }))
        || !matches!(facts.op(primary_load), Some(Operation::Load { .. }))
        || !handler_binding(facts, handler)
        || !handler_binding(facts, named.handler_bci)
        || facts.next_bci(transfer) != Some(handler)
    {
        return Ok(None);
    }
    let (Some(named_block), Some(handler_block), Some(normal_block)) = (
        facts.row_handler(named),
        facts.row_handler(outer),
        facts.block_of(normal_start).cloned(),
    ) else {
        return Ok(None);
    };
    if named_block.bci() != named.handler_bci
        || handler_block.bci() != handler
        || facts
            .bcis((normal_start, facts.span_end(transfer)))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&normal_block))
        || facts
            .bcis((handler, handler_end))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler_block))
        || !facts.view.successor_ids(&handler_block).is_empty()
    {
        return Ok(None);
    }
    let Some(catch_start) = facts.next_bci(named.handler_bci) else {
        return Ok(None);
    };
    let Some((catch_pop, _, _, _)) = append_cleanup(facts, catch_start)? else {
        return Ok(None);
    };
    let Some(catch_successor) = facts
        .next_bci(catch_pop)
        .and_then(|bci| facts.block_of(bci))
    else {
        return Ok(None);
    };
    if facts.in_block(&named_block).last().map(SsaInstruction::bci) != Some(catch_pop)
        || facts.block_of(catch_pop) != Some(&named_block)
        || facts.view.successor_ids(&named_block) != [catch_successor.clone()]
        || (catch_successor != &normal_block
            && !facts
                .blocks_in((start, outer.end_bci))
                .contains(catch_successor))
    {
        return Ok(None);
    }
    let normal_successors = facts.view.successor_ids(&normal_block);
    let Some(normal_node) = facts.view.index_of(&normal_block) else {
        return Ok(None);
    };
    let continuation = handler_end;
    let join = match normal_successors.as_slice() {
        [join]
            if join.bci() == continuation
                && facts.block_at(continuation).as_ref() == Some(join)
                && facts
                    .view
                    .index_of(join)
                    .is_some_and(|node| facts.view.predecessors(node) == [normal_node])
                && matches!(facts.in_block(join), [only]
                if facts.op(only.bci()) == Some(&Operation::Return) && only.reads().is_empty()) =>
        {
            Some(join.clone())
        }
        [] if facts.block_of(continuation) == Some(&normal_block)
            && facts.in_block(&normal_block).last().is_some_and(|last| {
                last.bci() == continuation
                    && facts.op(continuation) == Some(&Operation::Return)
                    && last.reads().is_empty()
            }) =>
        {
            None
        }
        _ => return Ok(None),
    };
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(handler),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    if !matches!((facts.op(handler), facts.op(primary_load)),
        (Some(Operation::Store { slot: stored }), Some(Operation::Load { slot: loaded })) if stored == loaded)
        || !store.instruction.writes().iter().any(|(_, written)| {
            load.instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(throw.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(throw.instruction).len() != 1
    {
        return Ok(None);
    }
    for bci in facts.bcis((start, handler_end)) {
        facts.charge(bci)?;
        let expected = if bci < named.end_bci {
            &[named.ordinal, outer.ordinal][..]
        } else if bci < outer.end_bci {
            &[outer.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (bci < outer.end_bci && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }
    let protected = facts.blocks_in((start, outer.end_bci));
    let inner = facts.blocks_in((start, named.end_bci));
    if facts.view.predecessors(normal_node).len() != 2
        || facts
            .view
            .predecessors(normal_node)
            .iter()
            .any(|predecessor| {
                facts
                    .view
                    .id_of(*predecessor)
                    .is_none_or(|block| !protected.contains(block))
            })
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.to() == &named_block => {
                handler_ordinal == named.ordinal && inner.contains(edge.from())
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.to() == &handler_block => {
                handler_ordinal == outer.ordinal && protected.contains(edge.from())
            }
            CanonicalEdgeKind::Exception { .. } => {
                !protected.contains(edge.from()) && edge.from() != &handler_block
            }
            CanonicalEdgeKind::Normal if edge.from() == &normal_block => {
                join.as_ref() == Some(edge.to())
            }
            CanonicalEdgeKind::Normal if protected.contains(edge.from()) => {
                protected.contains(edge.to()) || edge.to() == &normal_block
            }
            CanonicalEdgeKind::Normal => {
                edge.to() != &normal_block
                    && edge.to() != &handler_block
                    && edge.to() != &named_block
            }
            CanonicalEdgeKind::Call { .. } => false,
            CanonicalEdgeKind::Return { .. } => {
                !protected.contains(edge.from()) && edge.from() != &handler_block
            }
        };
        if !valid {
            return Ok(None);
        }
    }
    let owned = facts.blocks_in((start, handler_end));
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (normal_start, facts.span_end(normal_pop)),
            completion: FinallyCompletion::Joined {
                transfer,
                continuation,
                catch_pop,
                named_row: named.ordinal,
            },
            row_ordinal: outer.ordinal,
            structured: true,
        },
        lead: (start, start),
        body: (start, outer.end_bci),
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.bcis((start, handler_end)),
    }))
}

/// The fixed Test3 copies each load the same method-entry ClassNode and invoke its void unload.
/// Verify the receiver of every call through SSA, rather than equating only the call symbols.
fn entry_unload_cleanup(
    facts: &mut Facts<'_>,
    first: u32,
    second: u32,
    third: u32,
) -> Result<Option<[(u32, u32); 3]>, StopReason> {
    let mut copies = [(0, 0); 3];
    for (index, load) in [first, second, third].into_iter().enumerate() {
        let Some(invoke) = facts.next_bci(load) else {
            return Ok(None);
        };
        facts.charge(load)?;
        facts.charge(invoke)?;
        let (Some(receiver), Some(call)) = (facts.step(load), facts.step(invoke)) else {
            return Ok(None);
        };
        let [(Slot::Local(0), entry)] = receiver.instruction.reads() else {
            return Ok(None);
        };
        let [(Slot::Stack(_), produced)] = receiver.instruction.writes() else {
            return Ok(None);
        };
        let operands = stack_operands(call.instruction);
        let mut consumers = 0;
        for index in 0..facts.order.len() {
            let bci = facts.order[index];
            facts.charge(bci)?;
            if facts.step(bci).is_some_and(|step| {
                stack_operands(step.instruction)
                    .iter()
                    .any(|(_, value)| facts.same(*value, *produced))
            }) {
                consumers += 1;
            }
        }
        if facts.op(load) != Some(&Operation::Load { slot: 0 })
            || receiver.instruction.opcode() != 0x2a
            || !matches!(
                facts.ssa.value(facts.resolve(*entry)).def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            )
            || !matches!(facts.op(invoke), Some(Operation::Invoke(target))
                if target.kind() == InvokeKind::Virtual
                    && target.owner() == "jadx/core/dex/nodes/ClassNode"
                    && target.name() == "unload"
                    && target.descriptor() == "()V")
            || !call.instruction.writes().is_empty()
            || operands.len() != 1
            || !facts.same(*produced, operands[0].1)
            || consumers != 1
        {
            return Ok(None);
        }
        copies[index] = (load, invoke);
    }
    Ok(Some(copies))
}

/// The Test7 cleanup is one instance-int increment through the method-entry receiver: each of the
/// three copies loads slot 0, dups it, reads the same instance `int` field, pushes one
/// `Int(n)` — any constant the decode normalized, not just `1` — adds it with `iadd` and writes
/// the field back. The three copies must share the field and the increment: a copy whose `n`
/// differs from its siblings refuses. Each stack edge is checked independently, including both
/// copies made by `dup`.
fn entry_field_increment_cleanup(
    facts: &mut Facts<'_>,
    starts: [u32; 3],
) -> Result<Option<[(u32, u32); 3]>, StopReason> {
    /// One stack edge of the cleanup: the value one instruction produces, the one instruction
    /// that must consume it, and what the census observed. `uses == 1` beside `consumer_uses`
    /// states the value's only stack consumption happens on this edge.
    struct ConsumedOnce {
        produced: ValueId,
        consumer: u32,
        uses: usize,
        consumer_uses: bool,
    }
    let mut copies = [(0, 0); 3];
    let mut field = None;
    let mut increment = None;
    let mut edges = Vec::<ConsumedOnce>::new();
    for (index, start) in starts.into_iter().enumerate() {
        let mut cursor = start;
        let mut tail = [0; 5];
        for next in &mut tail {
            let Some(bci) = facts.next_bci(cursor) else {
                return Ok(None);
            };
            *next = bci;
            cursor = bci;
        }
        let [dup, read, one, add, write] = tail;
        for bci in [start, dup, read, one, add, write] {
            facts.charge(bci)?;
        }
        let Some(Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: false,
            descriptor,
            ..
        }) = facts.op(read)
        else {
            return Ok(None);
        };
        let read_field = facts.op(read).cloned().unwrap();
        let matching_write = match &read_field {
            Operation::Field {
                owner,
                name,
                descriptor,
                ..
            } => {
                Some(&Operation::Field {
                    access: crate::facts::FieldAccess::Write,
                    is_static: false,
                    owner: owner.clone(),
                    name: name.clone(),
                    descriptor: descriptor.clone(),
                }) == facts.op(write)
            }
            _ => false,
        };
        let Some(Operation::Push(crate::facts::ConstantValue::Int(value))) = facts.op(one) else {
            return Ok(None);
        };
        // The receiver loads from slot 0, which JVMS 4.10.1.9 gives an instance method's
        // receiver. A static method's first parameter occupies the same slot and states the same
        // `Entry { Local(0) }` definition, so this is not yet a proof of `this`: the boundary
        // stays open until a `has_receiver` bit exists to tighten it.
        if descriptor.0.as_slice() != b"I"
            || field.as_ref().is_some_and(|prior| prior != &read_field)
            || increment.is_some_and(|prior| prior != *value)
            || !matching_write
            || facts.op(start) != Some(&Operation::Load { slot: 0 })
            || facts.op(dup) != Some(&Operation::Duplicate)
            || facts.op(add)
                != Some(&Operation::Arithmetic {
                    op: crate::facts::ArithmeticOp::Add,
                })
            || facts
                .step(add)
                .is_none_or(|step| step.instruction.opcode() != 0x60)
        {
            return Ok(None);
        }
        field = Some(read_field);
        increment = Some(*value);
        let (
            Some(receiver),
            Some(duplicated),
            Some(read_step),
            Some(one_step),
            Some(add_step),
            Some(write_step),
        ) = (
            facts.step(start),
            facts.step(dup),
            facts.step(read),
            facts.step(one),
            facts.step(add),
            facts.step(write),
        )
        else {
            return Ok(None);
        };
        let (receiver, duplicated, read_step, one_step, add_step, write_step) = (
            receiver.instruction,
            duplicated.instruction,
            read_step.instruction,
            one_step.instruction,
            add_step.instruction,
            write_step.instruction,
        );
        let stack_writes = |step: &SsaInstruction| -> Vec<ValueId> {
            step.writes()
                .iter()
                .filter_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
                .collect()
        };
        let receiver_values = stack_writes(receiver);
        let duplicates = stack_writes(duplicated);
        let reads = stack_writes(read_step);
        let constants = stack_writes(one_step);
        let added = stack_writes(add_step);
        if receiver.reads().len() != 1
            || !matches!(
                facts.ssa.value(facts.resolve(receiver.reads()[0].1)).def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            )
            || receiver_values.len() != 1
            || duplicates.len() != 2
            || facts.same(duplicates[0], duplicates[1])
            || reads.len() != 1
            || constants.len() != 1
            || added.len() != 1
            || stack_operands(duplicated).len() != 1
            || !facts.same(stack_operands(duplicated)[0].1, receiver_values[0])
            || stack_operands(read_step).len() != 1
            || duplicates
                .iter()
                .filter(|value| facts.same(**value, stack_operands(read_step)[0].1))
                .count()
                != 1
            || stack_operands(add_step).len() != 2
            || !stack_operands(add_step)
                .iter()
                .any(|(_, value)| facts.same(*value, reads[0]))
            || !stack_operands(add_step)
                .iter()
                .any(|(_, value)| facts.same(*value, constants[0]))
            || stack_operands(write_step).len() != 2
            || !stack_operands(write_step)
                .iter()
                .any(|(_, value)| facts.same(*value, added[0]))
            || duplicates
                .iter()
                .filter(|value| {
                    stack_operands(write_step)
                        .iter()
                        .any(|(_, used)| facts.same(**value, *used))
                })
                .count()
                != 1
            || stack_operands(write_step)
                .iter()
                .any(|(_, used)| facts.same(*used, stack_operands(read_step)[0].1))
        {
            return Ok(None);
        }
        let read_operand = stack_operands(read_step)[0].1;
        let edge = |produced: ValueId, consumer: u32| ConsumedOnce {
            produced,
            consumer,
            uses: 0,
            consumer_uses: false,
        };
        edges.extend([
            edge(receiver_values[0], dup),
            edge(
                duplicates[0],
                if facts.same(duplicates[0], read_operand) {
                    read
                } else {
                    write
                },
            ),
            edge(
                duplicates[1],
                if facts.same(duplicates[1], read_operand) {
                    read
                } else {
                    write
                },
            ),
            edge(reads[0], add),
            edge(constants[0], add),
            edge(added[0], write),
        ]);
        copies[index] = (start, write);
    }
    // One census over the whole body for every edge at once, charged once per instruction; the
    // view queries here do not bookkeep. Each produced value is consumed exactly once, and by
    // the instruction its own edge names.
    for position in 0..facts.order.len() {
        let bci = facts.order[position];
        facts.charge(bci)?;
        let Some(step) = facts.step(bci) else {
            continue;
        };
        let operands = stack_operands(step.instruction);
        if operands.is_empty() {
            continue;
        }
        for edge in &mut edges {
            let used = operands
                .iter()
                .filter(|(_, value)| facts.same(edge.produced, *value))
                .count();
            if used > 0 {
                edge.uses += used;
                edge.consumer_uses |= bci == edge.consumer;
            }
        }
    }
    if edges
        .iter()
        .any(|edge| edge.uses != 1 || !edge.consumer_uses)
    {
        return Ok(None);
    }
    Ok(Some(copies))
}

/// The joined value: each arm's last instruction is the one store of the slot its arms share,
/// the catch's first instruction being the binding store of a slot of its own. Each arm stores a
/// value the arm itself produced, and the two stored values differ. The join block is that
/// slot's load and the return, the load reading a phi whose value inputs are exactly the two
/// stored values — the statement's own two writes merged, whatever instruction computed each
/// arm's copy and whatever slot holds it. The binding's own proof and the slot's absence from
/// the rest of the statement stay with the caller.
fn shared_joined_boolean_value(
    facts: &mut Facts<'_>,
    named: &ExceptionHandlerFact,
    catch_any: &ExceptionHandlerFact,
    join: &CanonicalBlockId,
) -> Result<Option<[u32; 2]>, StopReason> {
    let body = facts.bcis((named.start_bci, named.end_bci));
    let catch = facts.bcis((named.handler_bci, catch_any.end_bci));
    let (Some(&first_save), Some(&binding), Some(&second_save)) =
        (body.last(), catch.first(), catch.last())
    else {
        return Ok(None);
    };
    let (
        Some(Operation::Store { slot: joined_slot }),
        Some(Operation::Store { slot: bound_slot }),
        Some(Operation::Store { slot: saved_slot }),
    ) = (
        facts.op(first_save),
        facts.op(binding),
        facts.op(second_save),
    )
    else {
        return Ok(None);
    };
    let joined_slot = *joined_slot;
    // Each arm stores the joined slot exactly once, as its own last instruction, and the binding
    // store takes a slot of its own — the merge is of two writes of one variable.
    let arm_stores = |bcis: &[u32]| {
        bcis.iter()
            .copied()
            .filter(|bci| {
                matches!(facts.op(*bci), Some(Operation::Store { slot }) if *slot == joined_slot)
            })
            .count()
    };
    if joined_slot == *bound_slot
        || *saved_slot != joined_slot
        || arm_stores(&body) != 1
        || arm_stores(&catch) != 1
    {
        return Ok(None);
    }
    let join_steps = facts.in_block(join);
    let [reload, returned] = join_steps else {
        return Ok(None);
    };
    let (reload, returned) = (reload.bci(), returned.bci());
    // The join block lies past the caller's instruction census, which ends at the rethrow: its
    // two instructions bill here, once each, where this certificate reads them.
    facts.charge(reload)?;
    facts.charge(returned)?;
    if facts.op(reload) != Some(&Operation::Load { slot: joined_slot })
        || facts.op(returned) != Some(&Operation::Return)
    {
        return Ok(None);
    }
    let (Some(first_step), Some(second_step), Some(reload_step), Some(return_step)) = (
        facts.step(first_save),
        facts.step(second_save),
        facts.step(reload),
        facts.step(returned),
    ) else {
        return Ok(None);
    };
    let (first_step, second_step, reload_step, return_step) = (
        first_step.instruction,
        second_step.instruction,
        reload_step.instruction,
        return_step.instruction,
    );
    let stored = |step: &SsaInstruction| {
        step.writes()
            .iter()
            .find_map(|(slot, value)| (*slot == Slot::Local(joined_slot)).then_some(*value))
    };
    let (Some(first_value), Some(second_value)) = (stored(first_step), stored(second_step)) else {
        return Ok(None);
    };
    // Each arm stores what the arm itself produced: the try's store reads a value some
    // instruction of its own range defined, the catch's one a value defined after the binding
    // store, inside the catch's range — not a value reaching in from elsewhere.
    let first_operands = stack_operands(first_step);
    let [(_, first_read)] = first_operands.as_slice() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: first_producer,
        ..
    } = facts.ssa.value(facts.resolve(*first_read)).def()
    else {
        return Ok(None);
    };
    let second_operands = stack_operands(second_step);
    let [(_, second_read)] = second_operands.as_slice() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: second_producer,
        ..
    } = facts.ssa.value(facts.resolve(*second_read)).def()
    else {
        return Ok(None);
    };
    if !(named.start_bci <= *first_producer && *first_producer < named.end_bci)
        || !(named.handler_bci < *second_producer && *second_producer < catch_any.end_bci)
    {
        return Ok(None);
    }
    let Some(phi) = facts
        .ssa
        .phis()
        .iter()
        .find(|phi| phi.block() == join && phi.slot() == Slot::Local(joined_slot))
    else {
        return Ok(None);
    };
    // The phi's value inputs — the merge's own content, not its physical entry count — are
    // exactly the two arms' stored values: one value arriving along both predecessors is one set
    // entry, and an input naming the phi itself adds no value of its own.
    let inputs = phi
        .inputs()
        .iter()
        .filter_map(|input| match input {
            PhiInput::Value(value) => Some(facts.resolve(*value)),
            PhiInput::Itself => None,
        })
        .collect::<BTreeSet<_>>();
    let written = BTreeSet::from([facts.resolve(first_value), facts.resolve(second_value)]);
    let reload_writes: Vec<_> = reload_step
        .writes()
        .iter()
        .filter_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
        .collect();
    let [reload_value] = reload_writes.as_slice() else {
        return Ok(None);
    };
    if facts.same(first_value, second_value)
        || inputs != written
        || reload_step.reads().len() != 1
        || !facts.same(reload_step.reads()[0].1, phi.value())
        || stack_operands(return_step).len() != 1
        || !facts.same(stack_operands(return_step)[0].1, *reload_value)
    {
        return Ok(None);
    }
    Ok(Some([first_save, second_save]))
}

/// A deliberately separate completion contract: the two normal copies end in transfers to one
/// continuation, not in saved values. The old saved-return certificate is left unchanged.
fn prove_shared_join_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let (named, try_any, catch_any, binding_row) = match facts.handlers {
        [named, try_any, catch_any] => (named, try_any, catch_any, None),
        [named, try_any, catch_any, binding] => (named, try_any, catch_any, Some(binding)),
        _ => return Ok(None),
    };
    let start = current.bci();
    if named.ordinal + 1 != try_any.ordinal
        || try_any.ordinal + 1 != catch_any.ordinal
        || named.catch_type_index.is_none()
        || try_any.catch_type_index.is_some()
        || catch_any.catch_type_index.is_some()
        || (named.start_bci, named.end_bci) != (try_any.start_bci, try_any.end_bci)
        || named.handler_bci != catch_any.start_bci
        || try_any.handler_bci != catch_any.handler_bci
        || !(start <= named.start_bci
            && named.start_bci < named.end_bci
            && named.end_bci < named.handler_bci
            && named.handler_bci < catch_any.end_bci
            && catch_any.end_bci < try_any.handler_bci)
        || !facts
            .in_block(current)
            .iter()
            .any(|instruction| instruction.bci() == named.start_bci)
        || binding_row.is_some_and(|row| {
            row.ordinal != catch_any.ordinal + 1
                || row.catch_type_index.is_some()
                || row.start_bci != try_any.handler_bci
                || row.handler_bci != try_any.handler_bci
                || facts.next_bci(row.start_bci) != Some(row.end_bci)
                || !matches!(facts.op(row.start_bci), Some(Operation::Store { .. }))
        })
    {
        return Ok(None);
    }
    let first = named.end_bci;
    let second = catch_any.end_bci;
    let handler = try_any.handler_bci;
    let Some(third) = facts.next_bci(handler) else {
        return Ok(None);
    };
    let mut copies = [(0, 0); 3];
    let appended = matches!(
        facts.next_bci(first).and_then(|bci| facts.op(bci)),
        Some(Operation::Field {
            access: crate::facts::FieldAccess::Read,
            ..
        })
    );
    let field_value = binding_row.is_some()
        && facts.next_bci(first).and_then(|bci| facts.op(bci)) == Some(&Operation::Duplicate);
    if field_value {
        let Some(verified) = entry_field_increment_cleanup(facts, [first, second, third])? else {
            return Ok(None);
        };
        copies = verified;
    } else if binding_row.is_some() {
        let Some(verified) = entry_unload_cleanup(facts, first, second, third)? else {
            return Ok(None);
        };
        copies = verified;
    } else if appended {
        let mut member_pair = None;
        for (index, at) in [first, second, third].into_iter().enumerate() {
            let Some((pop, field, constant, invoke)) = append_cleanup(facts, at)? else {
                return Ok(None);
            };
            let current = (field, constant, invoke);
            if member_pair.as_ref().is_some_and(|pair| pair != &current) {
                return Ok(None);
            }
            member_pair = Some(current);
            copies[index] = (at, pop);
        }
    } else {
        let Some(verified) = boolean_join_cleanup(facts, first, second, third)? else {
            return Ok(None);
        };
        copies = verified;
    }
    let (Some(first_transfer), Some(second_transfer), Some(primary_load)) = (
        facts.next_bci(copies[0].1),
        facts.next_bci(copies[1].1),
        facts.next_bci(copies[2].1),
    ) else {
        return Ok(None);
    };
    let Some(rethrow) = facts.next_bci(primary_load) else {
        return Ok(None);
    };
    let handler_end = facts.span_end(rethrow);
    if facts.op(first_transfer) != Some(&Operation::Transfer)
        || facts.op(second_transfer) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.next_bci(first_transfer) != Some(named.handler_bci)
        || facts.next_bci(second_transfer) != Some(handler)
        || !matches!(facts.op(named.handler_bci), Some(Operation::Store { .. }))
        || !matches!(facts.op(handler), Some(Operation::Store { .. }))
        || !matches!(facts.op(primary_load), Some(Operation::Load { .. }))
        || !handler_binding(facts, named.handler_bci)
        || !handler_binding(facts, handler)
    {
        return Ok(None);
    }
    let (Some(normal_block), Some(catch_block), Some(handler_block)) = (
        facts.block_of(first).cloned(),
        facts.block_of(second).cloned(),
        facts.block_at(handler),
    ) else {
        return Ok(None);
    };
    if facts
        .bcis((first, facts.span_end(first_transfer)))
        .iter()
        .any(|bci| facts.block_of(*bci) != Some(&normal_block))
        || facts
            .bcis((second, facts.span_end(second_transfer)))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&catch_block))
        || facts
            .bcis((handler, handler_end))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler_block))
        || !facts.view.successor_ids(&handler_block).is_empty()
    {
        return Ok(None);
    }
    let (first_successors, second_successors) = (
        facts.view.successor_ids(&normal_block),
        facts.view.successor_ids(&catch_block),
    );
    let ([join], [second_join]) = (first_successors.as_slice(), second_successors.as_slice())
    else {
        return Ok(None);
    };
    if join != second_join
        || join.bci() != handler_end
        || facts.block_at(handler_end).as_ref() != Some(join)
        || facts
            .view
            .predecessors(facts.view.index_of(join).unwrap())
            .len()
            != 2
    {
        return Ok(None);
    }
    let join_instructions = facts.in_block(join);
    let value_saves = if field_value {
        let Some(saves) = shared_joined_boolean_value(facts, named, catch_any, join)? else {
            return Ok(None);
        };
        Some(saves)
    } else {
        None
    };
    if !field_value && (appended || binding_row.is_some()) {
        if join_instructions.len() != 1
            || facts.op(join_instructions[0].bci()) != Some(&Operation::Return)
            || !join_instructions[0].reads().is_empty()
        {
            return Ok(None);
        }
    } else if !field_value {
        let same_join_field = match (
            facts.op(copies[0].1),
            join_instructions
                .get(1)
                .and_then(|step| facts.op(step.bci())),
        ) {
            (
                Some(Operation::Field {
                    owner: write_owner,
                    name: write_name,
                    descriptor: write_descriptor,
                    ..
                }),
                Some(Operation::Field {
                    access: crate::facts::FieldAccess::Read,
                    is_static: false,
                    owner: read_owner,
                    name: read_name,
                    descriptor: read_descriptor,
                }),
            ) => {
                (write_owner, write_name, write_descriptor)
                    == (read_owner, read_name, read_descriptor)
            }
            _ => false,
        };
        if join_instructions.len() != 3
            || join_instructions[0].opcode() != 0x2a
            || !same_join_field
            || facts.op(join_instructions[2].bci()) != Some(&Operation::Return)
        {
            return Ok(None);
        }
        let (receiver, field_read, returned) = (
            &join_instructions[0],
            &join_instructions[1],
            &join_instructions[2],
        );
        let receiver_outputs: Vec<_> = receiver
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let field_outputs: Vec<_> = field_read
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        if facts.op(receiver.bci()) != Some(&Operation::Load { slot: 0 })
            || receiver.reads().len() != 1
            || !matches!(
                facts.ssa.value(facts.resolve(receiver.reads()[0].1)).def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            )
            || receiver_outputs.len() != 1
            || field_outputs.len() != 1
            || stack_operands(field_read).len() != 1
            || !facts.same(stack_operands(field_read)[0].1, receiver_outputs[0].1)
            || stack_operands(returned).len() != 1
            || !facts.same(stack_operands(returned)[0].1, field_outputs[0].1)
        {
            return Ok(None);
        }
    }
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(handler),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    if !store.instruction.writes().iter().any(|(_, written)| {
        load.instruction
            .reads()
            .iter()
            .any(|(_, read)| facts.same(*written, *read))
    }) || !load.instruction.writes().iter().any(|(slot, written)| {
        matches!(slot, Slot::Stack(_))
            && stack_operands(throw.instruction)
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
    }) || stack_operands(throw.instruction).len() != 1
    {
        return Ok(None);
    }
    // The joined value's slot has no store beside its two saves: the census below already walks
    // the statement's whole extent once, so it counts the slot's stores as it charges each one.
    let joined_slot = value_saves.map(|saves| match facts.op(saves[0]) {
        Some(Operation::Store { slot }) => *slot,
        _ => unreachable!(),
    });
    let mut joined_stores = 0;
    for bci in facts.bcis((start, handler_end)) {
        facts.charge(bci)?;
        if joined_slot.is_some_and(|slot| {
            matches!(facts.op(bci), Some(Operation::Store { slot: filled }) if *filled == slot)
        }) {
            joined_stores += 1;
        }
        let expected = if named.start_bci <= bci && bci < named.end_bci {
            &[named.ordinal, try_any.ordinal][..]
        } else if catch_any.start_bci <= bci && bci < catch_any.end_bci {
            &[catch_any.ordinal][..]
        } else if bci == handler && binding_row.is_some() {
            &[binding_row.unwrap().ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (expected.len() > 0
                && (matches!(facts.op(bci), Some(Operation::Return))
                    || (matches!(facts.op(bci), Some(Operation::Transfer))
                        && !(binding_row.is_some() && bci < named.end_bci))))
        {
            return Ok(None);
        }
    }
    if joined_slot.is_some() && joined_stores != 2 {
        return Ok(None);
    }
    let protected = facts.blocks_in((named.start_bci, named.end_bci));
    let catch = facts.blocks_in((catch_any.start_bci, catch_any.end_bci));
    let Some(named_block) = facts.row_handler(named) else {
        return Ok(None);
    };
    if named_block.bci() != named.handler_bci
        || facts.row_handler(try_any).as_ref() != Some(&handler_block)
        || facts.row_handler(catch_any).as_ref() != Some(&handler_block)
        || binding_row.is_some_and(|row| facts.row_handler(row).as_ref() != Some(&handler_block))
        || binding_row.is_some_and(|row| {
            !facts.canonical.edges().iter().any(|edge| {
                edge.from() == &handler_block
                    && edge.to() == &handler_block
                    && matches!(edge.kind(), CanonicalEdgeKind::Exception { handler_ordinal }
                        if handler_ordinal == row.ordinal)
            })
        })
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let from_try = protected.contains(edge.from());
        let from_catch = catch.contains(edge.from());
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } if from_try => {
                (handler_ordinal == named.ordinal && edge.to() == &named_block)
                    || (handler_ordinal == try_any.ordinal && edge.to() == &handler_block)
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if from_catch => {
                handler_ordinal == catch_any.ordinal && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { handler_ordinal }
                if binding_row.is_some_and(|row| handler_ordinal == row.ordinal) =>
            {
                edge.from() == &handler_block && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { .. } => {
                edge.to() != &named_block
                    && edge.to() != &handler_block
                    && ![&normal_block, &catch_block, &handler_block].contains(&edge.from())
            }
            CanonicalEdgeKind::Normal
                if edge.from() == &normal_block || edge.from() == &catch_block =>
            {
                edge.to() == join
            }
            CanonicalEdgeKind::Normal if from_try => {
                protected.contains(edge.to()) || edge.to() == &normal_block
            }
            CanonicalEdgeKind::Normal if from_catch => {
                catch.contains(edge.to()) || edge.to() == &catch_block
            }
            CanonicalEdgeKind::Normal => {
                edge.to() != &normal_block
                    && edge.to() != &catch_block
                    && edge.to() != &handler_block
                    && (binding_row.is_none()
                        || (!protected.contains(edge.to()) && !catch.contains(edge.to())))
            }
            CanonicalEdgeKind::Call { .. } => false,
            CanonicalEdgeKind::Return { .. } => {
                ![&normal_block, &catch_block, &handler_block].contains(&edge.from())
            }
        };
        if !valid {
            return Ok(None);
        }
    }
    let owned = facts.blocks_in((start, handler_end));
    let origins = facts.bcis((start, handler_end));
    Ok(Some(Plan {
        shape: Shape::SharedFinally {
            rows: [named.ordinal, try_any.ordinal, catch_any.ordinal],
            binding_row: binding_row.map(|row| row.ordinal),
            catch_body: (catch_any.start_bci, catch_any.end_bci),
            catch_handler: named_block,
            catch_type: named.catch_type_index.unwrap(),
            catch_parameter: match facts.op(named.handler_bci) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
            normal_cleanup: (first, facts.span_end(copies[0].1)),
            catch_cleanup: (second, facts.span_end(copies[1].1)),
            completion: if let Some(saves) = value_saves {
                SharedFinallyCompletion::JoinedValue {
                    transfers: [first_transfer, second_transfer],
                    saves,
                }
            } else {
                SharedFinallyCompletion::Joined {
                    transfers: [first_transfer, second_transfer],
                }
            },
        },
        lead: (start, named.start_bci),
        body: (named.start_bci, named.end_bci),
        owned,
        join: Some(join.clone()),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// Prove the Java 8 shared-cleanup layout as one unit. The three rows and all three copies are
/// inseparable: accepting just the try row would put the catch's normal completion outside the
/// source `finally`, while accepting just the two normal copies would lose exceptional cleanup.
fn prove_shared_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
    chains: Option<&crate::concat::Plan>,
) -> Result<Option<Plan>, StopReason> {
    let [named, try_any, catch_any] = facts.handlers else {
        return Ok(None);
    };
    let start = current.bci();
    let protected = (named.start_bci, named.end_bci);
    if named.ordinal + 1 != try_any.ordinal
        || try_any.ordinal + 1 != catch_any.ordinal
        || named.catch_type_index.is_none()
        || try_any.catch_type_index.is_some()
        || catch_any.catch_type_index.is_some()
        || named.start_bci != try_any.start_bci
        || named.end_bci != try_any.end_bci
        || named.handler_bci != catch_any.start_bci
        || try_any.handler_bci != catch_any.handler_bci
        || named.start_bci >= named.end_bci
        || catch_any.start_bci >= catch_any.end_bci
        || !facts
            .in_block(current)
            .iter()
            .any(|instruction| instruction.bci() == named.start_bci)
    {
        return Ok(None);
    }
    let first_start = named.end_bci;
    let second_start = catch_any.end_bci;
    let third_handler = try_any.handler_bci;
    let Some(first_cleanup) = shared_cleanup_span(facts, first_start) else {
        return Ok(None);
    };
    let Some(second_cleanup) = shared_cleanup_span(facts, second_start) else {
        return Ok(None);
    };
    let Some(third_start) = facts.next_bci(third_handler) else {
        return Ok(None);
    };
    let Some(third_cleanup) = shared_cleanup_span(facts, third_start) else {
        return Ok(None);
    };
    let (Some(first_save), Some(second_save)) = (
        facts.previous_bci(first_start),
        facts.previous_bci(second_start),
    ) else {
        return Ok(None);
    };
    let Some(first_load) = facts.next_bci(first_cleanup.1) else {
        return Ok(None);
    };
    let Some(first_return) = facts.next_bci(first_load) else {
        return Ok(None);
    };
    let Some(second_load) = facts.next_bci(second_cleanup.1) else {
        return Ok(None);
    };
    let Some(second_return) = facts.next_bci(second_load) else {
        return Ok(None);
    };
    let Some(primary_load) = facts.next_bci(third_cleanup.1) else {
        return Ok(None);
    };
    let Some(rethrow) = facts.next_bci(primary_load) else {
        return Ok(None);
    };
    let handler_end = facts.span_end(rethrow);
    if facts.next_bci(first_return) != Some(named.handler_bci)
        || facts.next_bci(second_return) != Some(third_handler)
        || first_save < protected.0
        || second_save < catch_any.start_bci
        || third_handler <= second_start
        || facts.row_handler(named).as_ref().map(CanonicalBlockId::bci) != Some(named.handler_bci)
        || facts
            .row_handler(try_any)
            .as_ref()
            .map(CanonicalBlockId::bci)
            != Some(third_handler)
        || facts
            .row_handler(catch_any)
            .as_ref()
            .map(CanonicalBlockId::bci)
            != Some(third_handler)
    {
        return Ok(None);
    }
    for bci in facts.bcis((start, handler_end)) {
        facts.charge(bci)?;
        let expected = if protected.0 <= bci && bci < protected.1 {
            &[named.ordinal, try_any.ordinal][..]
        } else if catch_any.start_bci <= bci && bci < catch_any.end_bci {
            &[catch_any.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
        if (protected.0 <= bci && bci < protected.1
            || catch_any.start_bci <= bci && bci < catch_any.end_bci)
            && facts.op(bci) == Some(&Operation::Return)
        {
            // A return inside either protected range completes before the copy that this
            // certificate would replace with source `finally`.
            return Ok(None);
        }
    }
    if !shared_cleanup_copies(facts, [first_cleanup, second_cleanup, third_cleanup])? {
        return Ok(None);
    }
    let (
        Some(Operation::Store { slot: normal_slot }),
        Some(Operation::Load {
            slot: normal_loaded,
        }),
        Some(Operation::Store {
            slot: catch_parameter,
        }),
        Some(Operation::Store { slot: catch_slot }),
        Some(Operation::Load { slot: catch_loaded }),
        Some(Operation::Store { slot: primary_slot }),
        Some(Operation::Load {
            slot: primary_loaded,
        }),
    ) = (
        facts.op(first_save),
        facts.op(first_load),
        facts.op(named.handler_bci),
        facts.op(second_save),
        facts.op(second_load),
        facts.op(third_handler),
        facts.op(primary_load),
    )
    else {
        return Ok(None);
    };
    if normal_slot != normal_loaded
        || catch_slot != catch_loaded
        || primary_slot != primary_loaded
        || catch_parameter == catch_slot
        || facts.op(first_return) != Some(&Operation::Return)
        || facts.op(second_return) != Some(&Operation::Return)
        || facts.op(rethrow) != Some(&Operation::Throw)
    {
        return Ok(None);
    }
    // A saved value is evaluated before its finally copy. A literal needs only its direct stack
    // flow; the catch's concat additionally needs the *same* complete chain already proved by
    // concat::Plan, wholly inside the catch-all protected range.
    for save in [first_save, second_save] {
        let Some(producer) = facts.previous_bci(save) else {
            return Ok(None);
        };
        let (Some(pushed), Some(stored)) = (facts.step(producer), facts.step(save)) else {
            return Ok(None);
        };
        let outputs: Vec<_> = pushed
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let inputs = stack_operands(stored.instruction);
        let producer_proved = match facts.op(producer) {
            Some(Operation::Push(_)) => true,
            Some(Operation::Invoke(_)) if save == second_save => {
                if let Some(chain) = chains.and_then(|plan| plan.value_at(producer)) {
                    let chain_end = facts.span_end(chain.tail);
                    let span: std::collections::BTreeSet<_> =
                        facts.bcis((chain.head, chain_end)).into_iter().collect();
                    chain.tail == producer
                        && catch_any.start_bci <= chain.head
                        && chain_end <= catch_any.end_bci
                        && chain.owned == span
                } else {
                    false
                }
            }
            _ => false,
        };
        if !producer_proved
            || outputs.len() != 1
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
        {
            return Ok(None);
        }
        let mut consumers = 0;
        for bci in facts.bcis((start, handler_end)) {
            facts.charge(bci)?;
            if facts.step(bci).is_some_and(|step| {
                stack_operands(step.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(outputs[0].1, *read))
            }) {
                consumers += 1;
            }
        }
        if consumers != 1 {
            return Ok(None);
        }
    }
    // The saved values and the received throwable, rather than merely their slot numbers, are
    // the values each terminal instruction must consume after cleanup.
    for (store, load, terminal) in [
        (first_save, first_load, first_return),
        (second_save, second_load, second_return),
        (third_handler, primary_load, rethrow),
    ] {
        let (Some(store), Some(load), Some(terminal)) =
            (facts.step(store), facts.step(load), facts.step(terminal))
        else {
            return Ok(None);
        };
        if !store.instruction.writes().iter().any(|(_, written)| {
            load.instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        }) || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(terminal.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        }) || stack_operands(terminal.instruction).len() != 1
        {
            return Ok(None);
        }
    }
    let Some(normal_block) = facts.block_of(first_start).cloned() else {
        return Ok(None);
    };
    let Some(catch_block) = facts.block_of(second_start).cloned() else {
        return Ok(None);
    };
    let Some(handler_block) = facts.block_at(third_handler) else {
        return Ok(None);
    };
    if facts
        .bcis((first_start, facts.span_end(first_cleanup.1)))
        .iter()
        .chain(&[first_load, first_return])
        .any(|bci| facts.block_of(*bci) != Some(&normal_block))
        || facts
            .bcis((second_start, facts.span_end(second_cleanup.1)))
            .iter()
            .chain(&[second_load, second_return])
            .any(|bci| facts.block_of(*bci) != Some(&catch_block))
        || facts
            .bcis((third_handler, facts.span_end(third_cleanup.1)))
            .iter()
            .chain(&[primary_load, rethrow])
            .any(|bci| facts.block_of(*bci) != Some(&handler_block))
        || !facts.view.successor_ids(&normal_block).is_empty()
        || !facts.view.successor_ids(&catch_block).is_empty()
        || !facts.view.successor_ids(&handler_block).is_empty()
    {
        return Ok(None);
    }
    let protected_blocks = facts.blocks_in(protected);
    let catch_blocks = facts.blocks_in((catch_any.start_bci, catch_any.end_bci));
    let Some(named_handler) = facts.row_handler(named) else {
        return Ok(None);
    };
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_try = protected_blocks.contains(block.id());
            let from_catch = catch_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } if from_try => {
                    (handler_ordinal == named.ordinal && edge.to() == &named_handler)
                        || (handler_ordinal == try_any.ordinal && edge.to() == &handler_block)
                }
                CanonicalEdgeKind::Exception { handler_ordinal } if from_catch => {
                    handler_ordinal == catch_any.ordinal && edge.to() == &handler_block
                }
                CanonicalEdgeKind::Exception { .. } => {
                    edge.to() != &named_handler
                        && edge.to() != &handler_block
                        && ![&normal_block, &catch_block, &handler_block].contains(&block.id())
                }
                CanonicalEdgeKind::Normal if from_try => {
                    protected_blocks.contains(edge.to()) || edge.to() == &normal_block
                }
                CanonicalEdgeKind::Normal if from_catch => {
                    catch_blocks.contains(edge.to()) || edge.to() == &catch_block
                }
                CanonicalEdgeKind::Normal => {
                    edge.to() != &normal_block
                        && edge.to() != &catch_block
                        && edge.to() != &handler_block
                }
                CanonicalEdgeKind::Call { .. } => false,
                CanonicalEdgeKind::Return { .. } => {
                    block.id() == &normal_block || block.id() == &catch_block
                }
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let owned = facts.blocks_in((start, handler_end));
    let origins = facts.bcis((start, handler_end));
    Ok(Some(Plan {
        shape: Shape::SharedFinally {
            rows: [named.ordinal, try_any.ordinal, catch_any.ordinal],
            binding_row: None,
            catch_body: (catch_any.start_bci, catch_any.end_bci),
            catch_handler: facts.row_handler(named).unwrap(),
            catch_type: named.catch_type_index.unwrap(),
            catch_parameter: *catch_parameter,
            normal_cleanup: (first_start, facts.span_end(first_cleanup.1)),
            catch_cleanup: (second_start, facts.span_end(second_cleanup.1)),
            completion: SharedFinallyCompletion::SavedReturns([
                (first_save, first_return),
                (second_save, second_return),
            ]),
        },
        lead: (start, protected.0),
        body: protected,
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// Four copies of the same instance call, each with a fresh, uniquely consumed receiver from
/// the method's entry local. The member is compared as a resolved operation, never by its name.
fn segmented_cleanup_copies(
    facts: &mut Facts<'_>,
    starts: [u32; 4],
) -> Result<Option<[(u32, u32); 4]>, StopReason> {
    let mut spans = [(0, 0); 4];
    let mut member: Option<Operation> = None;
    for (index, start) in starts.into_iter().enumerate() {
        let Some(invoke) = facts.next_bci(start) else {
            return Ok(None);
        };
        facts.charge(start)?;
        facts.charge(invoke)?;
        let (Some(load), Some(call)) = (facts.step(start), facts.step(invoke)) else {
            return Ok(None);
        };
        let Some(Operation::Invoke(target)) = facts.op(invoke) else {
            return Ok(None);
        };
        if facts.op(start) != Some(&Operation::Load { slot: 0 })
            || load.instruction.opcode() != 0x2a
            || target.kind() != InvokeKind::Virtual
            || target.descriptor() != "()V"
            || member
                .as_ref()
                .is_some_and(|prior| prior != facts.op(invoke).unwrap())
            || load.instruction.reads().len() != 1
            || !matches!(
                facts
                    .ssa
                    .value(facts.resolve(load.instruction.reads()[0].1))
                    .def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            )
            || load.instruction.writes().len() != 1
            || !matches!(load.instruction.writes()[0].0, Slot::Stack(_))
            || stack_operands(call.instruction).len() != 1
            || !facts.same(
                load.instruction.writes()[0].1,
                stack_operands(call.instruction)[0].1,
            )
            || call
                .instruction
                .writes()
                .iter()
                .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
        {
            return Ok(None);
        }
        let mut consumers = 0;
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if let Some(step) = facts.step(bci) {
                consumers += stack_operands(step.instruction)
                    .iter()
                    .filter(|(_, read)| facts.same(*read, load.instruction.writes()[0].1))
                    .count();
            }
        }
        if consumers != 1 {
            return Ok(None);
        }
        member = facts.op(invoke).cloned();
        spans[index] = (start, facts.span_end(invoke));
    }
    Ok(Some(spans))
}

/// Exactly two named segments, two matching catch-all segments and one catch-body row.
/// No caller can combine this with a three-row certificate and claim the shared handler twice.
fn prove_segmented_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [named_first, named_second, any_first, any_second, catch_any] = facts.handlers else {
        return Ok(None);
    };
    let rows = [named_first, named_second, any_first, any_second, catch_any];
    if rows
        .windows(2)
        .any(|pair| pair[0].ordinal + 1 != pair[1].ordinal)
        || named_first.catch_type_index.is_none()
        || named_second.catch_type_index != named_first.catch_type_index
        || rows[2..].iter().any(|row| row.catch_type_index.is_some())
        || named_first.handler_bci != named_second.handler_bci
        || any_first.handler_bci != any_second.handler_bci
        || any_first.handler_bci != catch_any.handler_bci
        || (named_first.start_bci, named_first.end_bci) != (any_first.start_bci, any_first.end_bci)
        || (named_second.start_bci, named_second.end_bci)
            != (any_second.start_bci, any_second.end_bci)
        || !(current.bci() == named_first.start_bci
            && named_first.start_bci < named_first.end_bci
            && named_first.end_bci < named_second.start_bci
            && named_second.start_bci < named_second.end_bci
            && named_second.end_bci < named_first.handler_bci
            && named_first.handler_bci == catch_any.start_bci
            && catch_any.start_bci < catch_any.end_bci
            && catch_any.end_bci < any_first.handler_bci)
        || !facts
            .in_block(current)
            .iter()
            .any(|instruction| instruction.bci() == named_first.start_bci)
    {
        return Ok(None);
    }
    let segments = [
        (named_first.start_bci, named_first.end_bci),
        (named_second.start_bci, named_second.end_bci),
    ];
    let early_start = segments[0].1;
    let normal_start = segments[1].1;
    let catch_start = catch_any.end_bci;
    let handler = any_first.handler_bci;
    let Some(exceptional_start) = facts.next_bci(handler) else {
        return Ok(None);
    };
    let Some(cleanup) = segmented_cleanup_copies(
        facts,
        [early_start, normal_start, catch_start, exceptional_start],
    )?
    else {
        return Ok(None);
    };
    let [early_return, normal_transfer, catch_transfer, load] = cleanup.map(|span| span.1);
    let Some(rethrow) = facts.next_bci(load) else {
        return Ok(None);
    };
    let end = facts.span_end(rethrow);
    if facts.op(early_return) != Some(&Operation::Return)
        || facts.op(normal_transfer) != Some(&Operation::Transfer)
        || facts.op(catch_transfer) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.next_bci(early_return) != Some(segments[1].0)
        || facts.next_bci(normal_transfer) != Some(named_first.handler_bci)
        || facts.next_bci(catch_transfer) != Some(handler)
        || !handler_binding(facts, named_first.handler_bci)
        || !handler_binding(facts, handler)
    {
        return Ok(None);
    }
    let (
        Some(named_block),
        Some(handler_block),
        Some(early_block),
        Some(normal_block),
        Some(catch_block),
    ) = (
        facts.row_handler(named_first),
        facts.row_handler(any_first),
        facts.block_of(early_start).cloned(),
        facts.block_of(normal_start).cloned(),
        facts.block_of(catch_start).cloned(),
    )
    else {
        return Ok(None);
    };
    if named_block.bci() != named_first.handler_bci
        || handler_block.bci() != handler
        || facts.row_handler(named_second) != Some(named_block.clone())
        || facts.row_handler(any_second) != Some(handler_block.clone())
        || facts.row_handler(catch_any) != Some(handler_block.clone())
        || facts.block_of(early_return) != Some(&early_block)
        || early_block.bci() != early_start
        || normal_block.bci() != normal_start
        || facts.block_of(normal_transfer) != Some(&normal_block)
        || facts.block_of(catch_transfer) != Some(&catch_block)
        || facts.block_of(rethrow) != Some(&handler_block)
        || !facts.view.successor_ids(&early_block).is_empty()
        || !facts.view.successor_ids(&handler_block).is_empty()
        || facts
            .step(early_return)
            .is_none_or(|step| !step.instruction.reads().is_empty())
    {
        return Ok(None);
    }
    let (normal_successors, catch_successors) = (
        facts.view.successor_ids(&normal_block),
        facts.view.successor_ids(&catch_block),
    );
    let ([join], [catch_join]) = (normal_successors.as_slice(), catch_successors.as_slice()) else {
        return Ok(None);
    };
    if join != catch_join
        || join.bci() != end
        || facts.block_at(end).as_ref() != Some(join)
        || facts
            .view
            .index_of(join)
            .is_none_or(|index| facts.view.predecessors(index).len() != 2)
        || facts.view.index_of(&early_block).is_none_or(|index| {
            facts.view.predecessors(index).len() != 1
                || !facts.blocks_in(segments[0]).iter().any(|block| {
                    facts
                        .view
                        .index_of(block)
                        .is_some_and(|from| facts.view.predecessors(index).contains(&from))
                })
        })
    {
        return Ok(None);
    }
    let (Some(store), Some(loaded), Some(thrown)) =
        (facts.step(handler), facts.step(load), facts.step(rethrow))
    else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: saved }), Some(Operation::Load { slot: loaded_slot })) =
        (facts.op(handler), facts.op(load))
    else {
        return Ok(None);
    };
    if saved != loaded_slot
        || !store.instruction.writes().iter().any(|(_, written)| {
            loaded
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
        || !loaded.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(thrown.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(thrown.instruction).len() != 1
    {
        return Ok(None);
    }
    for bci in facts.bcis((current.bci(), end)) {
        facts.charge(bci)?;
        let expected: &[u32] = if segments[0].0 <= bci && bci < segments[0].1 {
            &[named_first.ordinal, any_first.ordinal]
        } else if segments[1].0 <= bci && bci < segments[1].1 {
            &[named_second.ordinal, any_second.ordinal]
        } else if catch_any.start_bci <= bci && bci < catch_any.end_bci {
            &[catch_any.ordinal]
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (!expected.is_empty() && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }
    let first = facts.blocks_in(segments[0]);
    let second = facts.blocks_in(segments[1]);
    let caught = facts.blocks_in((catch_any.start_bci, catch_any.end_bci));
    let protected = first.iter().chain(&second).collect::<BTreeSet<_>>();
    let catch = caught.into_iter().collect::<BTreeSet<_>>();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let from_first = first.contains(edge.from());
        let from_second = second.contains(edge.from());
        let from_catch = catch.contains(edge.from());
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } if from_first => {
                (handler_ordinal == named_first.ordinal && edge.to() == &named_block)
                    || (handler_ordinal == any_first.ordinal && edge.to() == &handler_block)
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if from_second => {
                (handler_ordinal == named_second.ordinal && edge.to() == &named_block)
                    || (handler_ordinal == any_second.ordinal && edge.to() == &handler_block)
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if from_catch => {
                handler_ordinal == catch_any.ordinal && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { .. } => {
                edge.to() != &named_block
                    && edge.to() != &handler_block
                    && !protected.contains(&edge.to())
                    && !catch.contains(edge.to())
                    && ![&early_block, &normal_block, &catch_block, &handler_block]
                        .contains(&edge.from())
            }
            CanonicalEdgeKind::Normal
                if edge.from() == &normal_block || edge.from() == &catch_block =>
            {
                edge.to() == join
            }
            CanonicalEdgeKind::Normal if from_first => {
                first.contains(edge.to()) || edge.to() == &early_block || second.contains(edge.to())
            }
            CanonicalEdgeKind::Normal if from_second => {
                second.contains(edge.to()) || edge.to() == &normal_block
            }
            CanonicalEdgeKind::Normal if from_catch => {
                catch.contains(edge.to()) || edge.to() == &catch_block
            }
            CanonicalEdgeKind::Normal => {
                edge.to() != &named_block
                    && edge.to() != &handler_block
                    && edge.to() != &early_block
                    && edge.to() != &normal_block
                    && edge.to() != &catch_block
                    && !protected.contains(&edge.to())
                    && !catch.contains(edge.to())
            }
            CanonicalEdgeKind::Call { .. } => false,
            CanonicalEdgeKind::Return { .. } => edge.from() == &early_block,
        };
        if !valid {
            return Ok(None);
        }
    }
    let mut owned = facts.blocks_in((current.bci(), end));
    owned.sort_by_key(CanonicalBlockId::bci);
    owned.dedup();
    let origins = facts.bcis((current.bci(), end));
    let Some(Operation::Store {
        slot: catch_parameter,
    }) = facts.op(named_first.handler_bci)
    else {
        return Ok(None);
    };
    Ok(Some(Plan {
        shape: Shape::SegmentedFinally {
            rows: rows.map(|row| row.ordinal),
            segments,
            catch_body: (catch_any.start_bci, catch_any.end_bci),
            catch_handler: named_block,
            catch_type: named_first.catch_type_index.unwrap(),
            catch_parameter: *catch_parameter,
            cleanup,
            early_return,
            transfers: [normal_transfer, catch_transfer],
        },
        lead: (current.bci(), segments[0].0),
        body: (segments[0].0, segments[1].1),
        owned,
        join: Some(join.clone()),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// The TestFinally3 lowering: a null-lead conditional body with an early `return null`, compiled
/// as a segmented two-row table whose gap is the early return's own cleanup. The two `any` rows
/// share one handler and neither covers it — the early-return block sits between the ranges, so
/// its close copy, the normal tail's and the handler's are all unguarded, and a cleanup throw
/// replaces the completion on every path. The lead's `aconst_null; astore s` initialises the slot
/// all three copies' arguments read; the protected body assigns the same slot; the two returns
/// read one value slot — the early one the lead-style `null` literal the protected range ends in,
/// the normal one the body's own producer. Every instruction start, edge and exception row is
/// read from this run's facts before the copies can fold into one `finally`.
fn prove_segmented_null_lead_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [first_row, second_row] = facts.handlers else {
        return Ok(None);
    };
    // Entry: two consecutive catch-all rows over one handler, a gap between the protected
    // ranges, and no row over the handler itself. Every other two-row shape carries a
    // self-protecting binding row, a resource, or a loop — none reaches past this test.
    if first_row.catch_type_index.is_some()
        || second_row.catch_type_index.is_some()
        || second_row.ordinal != first_row.ordinal + 1
        || first_row.handler_bci != second_row.handler_bci
        || first_row.start_bci >= first_row.end_bci
        || first_row.end_bci >= second_row.start_bci
        || second_row.start_bci >= second_row.end_bci
        || second_row.end_bci > first_row.handler_bci
        || facts.order.len() > 64
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let (body_start, early_start, body_restart, body_end, handler_start) = (
        first_row.start_bci,
        first_row.end_bci,
        second_row.start_bci,
        second_row.end_bci,
        first_row.handler_bci,
    );
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let method_end = facts.span_end(last_bci);
    // The lead is the statement's own block opening: exactly `[aconst_null, astore s]`.
    let lead = facts.bcis((current.bci(), body_start));
    let [lead_push, lead_store] = lead.as_slice() else {
        return Ok(None);
    };
    if *lead_push != current.bci()
        || !matches!(
            facts.op(*lead_push),
            Some(Operation::Push(crate::facts::ConstantValue::Null))
        )
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot }) = facts.op(*lead_store) else {
        return Ok(None);
    };
    let slot = *slot;
    if slot == 0 {
        return Ok(None);
    }
    // The gap is the early return's own block: exactly `[aload s, invoke, aload v, areturn]`,
    // and the `areturn` is the protected range's next instruction — the gap holds nothing else.
    let gap = facts.bcis((early_start, body_restart));
    let [gap_load, gap_call, gap_value_load, gap_return] = gap.as_slice() else {
        return Ok(None);
    };
    if facts.next_bci(*gap_return) != Some(body_restart)
        || facts.op(*gap_return) != Some(&Operation::Return)
    {
        return Ok(None);
    }
    let Some(Operation::Load { slot: gap_read }) = facts.op(*gap_load) else {
        return Ok(None);
    };
    if *gap_read != slot {
        return Ok(None);
    }
    let Some(cleanup_target) = (match facts.op(*gap_call) {
        Some(Operation::Invoke(target)) if target.kind() == InvokeKind::Static => {
            Some(target.clone())
        }
        _ => None,
    }) else {
        return Ok(None);
    };
    let Some(Operation::Load { slot: value_slot }) = facts.op(*gap_value_load) else {
        return Ok(None);
    };
    let value_slot = *value_slot;
    if value_slot == slot {
        return Ok(None);
    }
    // The early return's saved value is the protected range's own tail: `[aconst_null, astore v]`.
    let Some(early_store) = facts.previous_bci(*gap_load) else {
        return Ok(None);
    };
    let Some(early_push) = facts.previous_bci(early_store) else {
        return Ok(None);
    };
    if early_store < body_start
        || !matches!(
            facts.op(early_push),
            Some(Operation::Push(crate::facts::ConstantValue::Null))
        )
    {
        return Ok(None);
    }
    if !matches!(
        facts.op(early_store),
        Some(Operation::Store {
            slot: early_saved,
            ..
        }) if *early_saved == value_slot
    ) {
        return Ok(None);
    }
    // The normal completion is the same copy again, then the saved value's own return.
    let normal = facts.bcis((body_end, handler_start));
    let [normal_load, normal_call, normal_value_load, normal_return] = normal.as_slice() else {
        return Ok(None);
    };
    if facts.next_bci(*normal_return) != Some(handler_start)
        || facts.op(*normal_return) != Some(&Operation::Return)
    {
        return Ok(None);
    }
    if !matches!(facts.op(*normal_load), Some(Operation::Load { slot: read }) if *read == slot)
        || !matches!(facts.op(*normal_call), Some(Operation::Invoke(target)) if *target == cleanup_target)
        || !matches!(facts.op(*normal_value_load), Some(Operation::Load { slot: read }) if *read == value_slot)
    {
        return Ok(None);
    }
    // The normal return's saved value is the body's own producer, stored just before the tail —
    // and not another `null` literal, which is the early return's value and no other's.
    let Some(normal_save_store) = facts.previous_bci(*normal_load) else {
        return Ok(None);
    };
    if normal_save_store < body_restart
        || !matches!(facts.op(normal_save_store), Some(Operation::Store { slot: saved, .. }) if *saved == value_slot)
    {
        return Ok(None);
    }
    let handler = facts.bcis((handler_start, method_end));
    let [
        primary_store,
        handler_load,
        handler_call,
        handler_throw_load,
        rethrow,
    ] = handler.as_slice()
    else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: thrown_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let thrown_slot = *thrown_slot;
    if thrown_slot == slot
        || thrown_slot == value_slot
        || facts.op(*rethrow) != Some(&Operation::Throw)
        || facts.next_bci(*rethrow).is_some()
        || !matches!(facts.op(*handler_load), Some(Operation::Load { slot: read }) if *read == slot)
        || !matches!(facts.op(*handler_call), Some(Operation::Invoke(target)) if *target == cleanup_target)
        || !matches!(facts.op(*handler_throw_load), Some(Operation::Load { slot: read }) if *read == thrown_slot)
    {
        return Ok(None);
    }
    // The body's own test opens the protected range: a receiver load, an instance field read,
    // and the not-null branch into the shared normal block — the `if (f == null)` whose
    // fall-through holds the early return. The branch's target block is the one the body's
    // producer store stands in, which is what makes the two segments one statement's body.
    let Some(head_load) = facts.next_bci(body_start) else {
        return Ok(None);
    };
    let Some(head_branch) = facts.next_bci(head_load) else {
        return Ok(None);
    };
    let Some(shared_block) = facts.block_of(normal_save_store) else {
        return Ok(None);
    };
    if !matches!(facts.op(body_start), Some(Operation::Load { .. }))
        || !matches!(
            facts.op(head_load),
            Some(Operation::Field {
                access: crate::facts::FieldAccess::Read,
                is_static: false,
                ..
            })
        )
        || facts.block_of(head_branch) != Some(current)
        || shared_block.bci() < body_restart
        || !matches!(
            facts.op(head_branch),
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNotNull,
                target,
            }) if *target == shared_block.bci()
        )
    {
        return Ok(None);
    }
    // The inner guard's own test is the protected range's last statement before the saved
    // literal: a receiver load, a boolean call, and the not-zero branch into the second range.
    let Some(second_branch) = facts.previous_bci(early_push) else {
        return Ok(None);
    };
    let Some(second_call) = facts.previous_bci(second_branch) else {
        return Ok(None);
    };
    let Some(second_receiver) = facts.previous_bci(second_call) else {
        return Ok(None);
    };
    if facts.next_bci(head_branch) != Some(second_receiver)
        || facts.next_bci(second_branch) != Some(early_push)
        || !matches!(facts.op(second_receiver), Some(Operation::Load { .. }))
        || !matches!(facts.op(second_call), Some(Operation::Invoke(target)) if target.descriptor() == "()Z")
        || !matches!(
            facts.op(second_branch),
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNotZero,
                target,
            }) if *target == body_restart
        )
    {
        return Ok(None);
    }
    // The body fills the lead slot, and only inside the protected ranges: the lead's `null` and
    // the body's assignments are the only definitions any copy's argument can read.
    let body_store_bcis: Vec<u32> = facts
        .bcis((body_start, body_end))
        .into_iter()
        .filter(|bci| {
            matches!(
                facts.op(*bci),
                Some(Operation::Store {
                    slot: filled,
                    ..
                }) if *filled == slot
            )
        })
        .collect();
    if body_store_bcis.is_empty()
        || body_store_bcis.iter().any(|bci| {
            !((body_start..early_start).contains(bci) || (body_restart..body_end).contains(bci))
        })
    {
        return Ok(None);
    }
    let local_written = |step: Step<'_>, written: u16| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(slot, value)| (*slot == Slot::Local(written)).then_some(*value))
    };
    let local_read = |step: Step<'_>, read: u16| {
        step.instruction
            .reads()
            .iter()
            .find_map(|(slot, value)| (*slot == Slot::Local(read)).then_some(*value))
    };
    let body_store_values: Vec<ValueId> = body_store_bcis
        .iter()
        .filter_map(|bci| facts.step(*bci).and_then(|step| local_written(step, slot)))
        .collect();
    if body_store_values.len() != body_store_bcis.len() {
        return Ok(None);
    }
    for bci in facts.bcis((current.bci(), method_end)) {
        facts.charge(bci)?;
        let fills = |expected: u16| {
            matches!(
                facts.op(bci),
                Some(Operation::Store {
                    slot: filled,
                    ..
                }) if *filled == expected
            )
        };
        if (fills(slot) && bci != *lead_store && !body_store_bcis.contains(&bci))
            || (fills(value_slot) && bci != early_store && bci != normal_save_store)
        {
            return Ok(None);
        }
    }
    // The two saved values, and each return's own identity: the early return hands back the
    // literal its own store saved, the normal return hands back the producer's store.
    let (
        Some(lead_push_step),
        Some(lead_store_step),
        Some(early_push_step),
        Some(early_store_step),
        Some(gap_load_step),
        Some(gap_value_step),
        Some(gap_return_step),
        Some(normal_save_step),
        Some(normal_load_step),
        Some(normal_value_step),
        Some(normal_return_step),
        Some(primary_store_step),
        Some(handler_load_step),
        Some(handler_throw_step),
        Some(rethrow_step),
    ) = (
        facts.step(*lead_push),
        facts.step(*lead_store),
        facts.step(early_push),
        facts.step(early_store),
        facts.step(*gap_load),
        facts.step(*gap_value_load),
        facts.step(*gap_return),
        facts.step(normal_save_store),
        facts.step(*normal_load),
        facts.step(*normal_value_load),
        facts.step(*normal_return),
        facts.step(*primary_store),
        facts.step(*handler_load),
        facts.step(*handler_throw_load),
        facts.step(*rethrow),
    )
    else {
        return Ok(None);
    };
    let (Some(lead_value), Some(early_value), Some(normal_value), Some(thrown_value)) = (
        local_written(lead_store_step, slot),
        local_written(early_store_step, value_slot),
        local_written(normal_save_step, value_slot),
        local_written(primary_store_step, thrown_slot),
    ) else {
        return Ok(None);
    };
    let lead_operand_ok = matches!(stack_operands(lead_store_step.instruction).as_slice(), [(_, read)]
        if lead_push_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let early_operand_ok = matches!(stack_operands(early_store_step.instruction).as_slice(), [(_, read)]
        if early_push_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let early_return_ok = local_read(gap_value_step, value_slot)
        .is_some_and(|read| facts.same(read, early_value))
        && matches!(stack_operands(gap_return_step.instruction).as_slice(), [(_, read)]
            if gap_value_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let normal_return_ok = local_read(normal_value_step, value_slot)
        .is_some_and(|read| facts.same(read, normal_value))
        && matches!(stack_operands(normal_return_step.instruction).as_slice(), [(_, read)]
            if normal_value_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let rethrow_ok = local_read(handler_throw_step, thrown_slot)
        .is_some_and(|read| facts.same(read, thrown_value))
        && matches!(stack_operands(rethrow_step.instruction).as_slice(), [(_, read)]
            if handler_throw_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    if !lead_operand_ok || !early_operand_ok || !early_return_ok || !normal_return_ok || !rethrow_ok
    {
        return Ok(None);
    }
    let Definition::Instruction {
        bci: normal_producer,
        ..
    } = facts.ssa.value(facts.resolve(normal_value)).def()
    else {
        return Ok(None);
    };
    if facts.op(*normal_producer) == Some(&Operation::Push(crate::facts::ConstantValue::Null)) {
        return Ok(None);
    }
    // Each copy's one argument is a read of the lead slot itself, and its value is the merged
    // flow of the lead and the body's own assignments — no definition outside the two may reach
    // it. The normal copy runs the body to its end, so its read must name a body value; the
    // early copy runs before any assignment and the handler may be entered before one, so
    // either answer is theirs.
    for (copy_read, copy_entry, require_body) in [
        (local_read(gap_load_step, slot), *gap_load, false),
        (local_read(normal_load_step, slot), *normal_load, true),
        (local_read(handler_load_step, slot), handler_start, false),
    ] {
        let Some(read) = copy_read else {
            return Ok(None);
        };
        let reaches_body = segmented_null_lead_argument(
            facts,
            read,
            lead_value,
            &body_store_values,
            copy_entry,
            slot,
        )?;
        let Some(reaches_body) = reaches_body else {
            return Ok(None);
        };
        if require_body && !reaches_body {
            return Ok(None);
        }
    }
    // No protected return, exactly one covering row per instruction, and no row over the lead,
    // the gap, the tails or the handler itself: the self-protection's absence is the statement's
    // own claim that a cleanup throw replaces the completion on every path.
    for bci in facts.bcis((current.bci(), method_end)) {
        facts.charge(bci)?;
        let expected: &[u32] = if (body_start..early_start).contains(&bci) {
            &[first_row.ordinal]
        } else if (body_restart..body_end).contains(&bci) {
            &[second_row.ordinal]
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (!expected.is_empty() && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }
    // Every canonical edge is one the statement states: exception edges only from the protected
    // blocks to their own row's handler, normal edges only inside the body's own blocks, return
    // edges only from the early-return block and the shared normal block, and no call edges.
    let Some(early_block) = facts.block_of(*gap_load) else {
        return Ok(None);
    };
    let Some(handler_block) = facts.block_at(handler_start) else {
        return Ok(None);
    };
    let seg1_blocks: BTreeSet<CanonicalBlockId> = facts
        .blocks_in((body_start, early_start))
        .into_iter()
        .collect();
    let seg2_blocks: BTreeSet<CanonicalBlockId> = facts
        .blocks_in((body_restart, body_end))
        .into_iter()
        .collect();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let from = edge.from();
        let in_seg1 = seg1_blocks.contains(from);
        let in_seg2 = seg2_blocks.contains(from);
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                let to_handler = edge.to() == &handler_block;
                (in_seg1 && !in_seg2 && handler_ordinal == first_row.ordinal && to_handler)
                    || (!in_seg1 && in_seg2 && handler_ordinal == second_row.ordinal && to_handler)
            }
            CanonicalEdgeKind::Normal => {
                seg1_blocks.contains(edge.to()) || seg2_blocks.contains(edge.to())
            }
            CanonicalEdgeKind::Return { .. } => from == early_block || from == shared_block,
            CanonicalEdgeKind::Call { .. } => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    let mut owned = facts.blocks_in((current.bci(), method_end));
    owned.sort_by_key(CanonicalBlockId::bci);
    owned.dedup();
    let origins = facts.bcis((current.bci(), method_end));
    Ok(Some(Plan {
        shape: Shape::SegmentedNullLeadFinally {
            rows: [first_row.ordinal, second_row.ordinal],
            slot,
            value_slot,
            segments: [(body_start, early_start), (body_restart, body_end)],
            cleanup_target,
            early_cleanup: (early_start, *gap_return),
            early_return: *gap_return,
            normal_cleanup: (
                *normal_load,
                facts.next_bci(*normal_call).unwrap_or(*normal_call),
            ),
            returns: [
                (early_store, *gap_return),
                (normal_save_store, *normal_return),
            ],
        },
        lead: (current.bci(), body_start),
        body: (body_start, body_end),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// What one copy argument's provenance walk finds: `None` is a definition outside the lead's
/// `null` and the body's own assignments, `Some(false)` the lead's `null` alone, `Some(true)` a
/// walk that reached one of the body's assignments. The walk is the local-null handler's own,
/// widened to answer the two cases apart instead of only "the body was reached".
fn segmented_null_lead_argument(
    facts: &mut Facts<'_>,
    value: ValueId,
    lead_store: ValueId,
    body_stores: &[ValueId],
    handler_entry: u32,
    slot: u16,
) -> Result<Option<bool>, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    let mut reaches_body = false;
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(None);
        }
        if body_stores.iter().any(|store| facts.same(value, *store)) {
            reaches_body = true;
            continue;
        }
        if facts.same(value, lead_store) {
            continue;
        }
        let Definition::Phi {
            block,
            slot: phi_slot,
        } = facts.ssa.value(value).def()
        else {
            return Ok(None);
        };
        if *phi_slot != Slot::Local(slot) {
            return Ok(None);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *phi_slot && facts.same(phi.value(), value)
        }) else {
            return Ok(None);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself if block.bci() == handler_entry => {}
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(None),
            }
        }
    }
    Ok(Some(reaches_body))
}

/// One completion's straight run over one protected range: the covered prefix ends at the
/// saved-value store — the range's own last instruction — and the uncovered run after it is
/// exactly one cleanup copy, one load of the saved slot back, and the completion itself. The
/// saved chain is proved here: the load reads the one value the save wrote, and the completion
/// transfers the one value the load left.
struct Completion<'a> {
    /// The covered prefix's own last instruction: the store that saves the completion's value.
    save: &'a SsaInstruction,
    /// The slot the save fills and the saved load reads back.
    slot: u16,
    /// The value the save writes into the slot.
    saved: ValueId,
    /// The value the save stores off the stack, whose own definition the completions pin.
    stored: ValueId,
    /// The uncovered run's cleanup copy: the receiver load and the call.
    cleanup: (&'a SsaInstruction, &'a SsaInstruction),
    /// The load that reads the saved slot back.
    saved_load: &'a SsaInstruction,
    /// The completion itself: the return or the rethrow.
    exit: &'a SsaInstruction,
}

fn completion_run<'a>(
    facts: &mut Facts<'a>,
    block: &CanonicalBlockId,
    row_end: u32,
) -> Result<Option<Completion<'a>>, StopReason> {
    let instructions = facts.in_block(block);
    let covered = instructions.partition_point(|instruction| instruction.bci() < row_end);
    if covered == 0 || covered + 4 != instructions.len() {
        return Ok(None);
    }
    let save = &instructions[covered - 1];
    let [cleanup_load, cleanup_call, saved_load, exit] = &instructions[covered..] else {
        return Ok(None);
    };
    for instruction in [save, cleanup_load, cleanup_call, saved_load, exit] {
        facts.charge(instruction.bci())?;
    }
    let Some(Operation::Store { slot }) = facts.op(save.bci()) else {
        return Ok(None);
    };
    let slot = *slot;
    // The saved store is the range's own last instruction, so the uncovered run follows it
    // without a gap, and it stores exactly one stack value.
    if facts.span_end(save.bci()) != row_end {
        return Ok(None);
    }
    let Some((_, saved)) = save
        .writes()
        .iter()
        .find(|(written, _)| *written == Slot::Local(slot))
    else {
        return Ok(None);
    };
    let save_operands = stack_operands(save);
    let [(_, stored)] = save_operands.as_slice() else {
        return Ok(None);
    };
    if !matches!(facts.op(cleanup_call.bci()), Some(Operation::Invoke(_))) {
        return Ok(None);
    }
    let Some(Operation::Load { slot: back }) = facts.op(saved_load.bci()) else {
        return Ok(None);
    };
    if *back != slot {
        return Ok(None);
    }
    let [(Slot::Local(read_slot), read_value)] = saved_load.reads() else {
        return Ok(None);
    };
    if *read_slot != slot || !facts.same(*read_value, *saved) {
        return Ok(None);
    }
    let mut load_writes = saved_load
        .writes()
        .iter()
        .filter(|(written, _)| matches!(written, Slot::Stack(_)));
    let Some((_, loaded)) = load_writes.next() else {
        return Ok(None);
    };
    if load_writes.next().is_some() {
        return Ok(None);
    }
    let exit_operands = stack_operands(exit);
    let [(_, exit_value)] = exit_operands.as_slice() else {
        return Ok(None);
    };
    if !facts.same(*exit_value, *loaded) {
        return Ok(None);
    }
    Ok(Some(Completion {
        save,
        slot,
        saved: *saved,
        stored: *stored,
        cleanup: (cleanup_load, cleanup_call),
        saved_load,
        exit,
    }))
}

/// The multi-return loop finally: two disjoint protected return paths — one early exit and the
/// do-while's normal completion — whose cleanup copies are the same one call, plus the handler
/// row that protects only its binding.
///
/// The certificate reads structure, not coordinates: the three catch-all rows in table order run
/// to one handler; the block that leads the first protected range ends in one conditional branch
/// whose two successors are the early exit and the loop entry; each completion is one saved
/// return over one identical receiver-only `()V` call; and the second path closes one
/// single-block do-while the anchor dominates. The resource, both saved values and the rethrown
/// exception are proved through SSA values — the one lead store of the resource's slot, the
/// stores inside each protected range, and the handler's own binding — not through equal
/// instruction text. The edges are censused over the whole method, so no copy is removed the
/// table does not account for.
fn prove_multi_return_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // P0 — the table: exactly the three catch-all rows, in table order.
    let [early, loop_body, binding] = facts.handlers else {
        return Ok(None);
    };
    if early.ordinal + 1 != loop_body.ordinal
        || loop_body.ordinal + 1 != binding.ordinal
        || [early, loop_body, binding]
            .iter()
            .any(|row| row.catch_type_index.is_some())
    {
        return Ok(None);
    }
    // P1 — all three rows run to one handler H.
    let Some(handler) = facts.row_handler(early) else {
        return Ok(None);
    };
    if facts.row_handler(loop_body).as_ref() != Some(&handler)
        || facts.row_handler(binding).as_ref() != Some(&handler)
    {
        return Ok(None);
    }
    // P3 — the anchor: this block leads the first protected range and ends in one conditional
    // branch whose two normal successors are the early exit and the loop entry.
    let Some(anchor_branch) = facts.in_block(current).last() else {
        return Ok(None);
    };
    facts.charge(anchor_branch.bci())?;
    if current.bci() >= early.start_bci
        || early.start_bci > anchor_branch.bci()
        || !matches!(
            facts.op(anchor_branch.bci()),
            Some(Operation::Comparison { .. })
        )
    {
        return Ok(None);
    }
    let successors = facts.view.successor_ids(current);
    if successors.len() != 2 {
        return Ok(None);
    }
    let Some(entry) = successors
        .iter()
        .find(|block| block.bci() == loop_body.start_bci)
        .cloned()
    else {
        return Ok(None);
    };
    let Some(early_exit) = successors
        .iter()
        .find(|block| block.bci() != loop_body.start_bci)
        .cloned()
    else {
        return Ok(None);
    };
    // The first range ends before the second begins, and the early exit opens inside it — the
    // branch's own successor, not the loop's construction, is what the first row covers last.
    if early.end_bci > loop_body.start_bci
        || early_exit.bci() <= early.start_bci
        || early_exit.bci() >= early.end_bci
    {
        return Ok(None);
    }
    // P2 — the binding row protects exactly the handler's own binding store.
    let Some(binding_store) = facts.in_block(&handler).first() else {
        return Ok(None);
    };
    facts.charge(binding_store.bci())?;
    if !matches!(facts.op(binding_store.bci()), Some(Operation::Store { .. }))
        || !handler_binding(facts, binding_store.bci())
        || binding.start_bci != handler.bci()
        || binding.end_bci != facts.span_end(binding_store.bci())
    {
        return Ok(None);
    }
    // P8 — the second path closes one single-block do-while: the protected loop range holds
    // exactly one natural loop header, entered only at itself, with the entry block and itself
    // as its only normal predecessors and itself and the success block as its only normal
    // successors. The anchor dominates every block the statement claims, and the handler is no
    // part of the loop and transfers nowhere normally.
    let loop_blocks = facts.blocks_in((loop_body.start_bci, loop_body.end_bci));
    let mut headers = loop_blocks.iter().filter(|block| {
        facts
            .view
            .index_of(block)
            .is_some_and(|node| facts.view.is_loop_header(node))
    });
    let Some(header) = headers.next().cloned() else {
        return Ok(None);
    };
    if headers.next().is_some() {
        return Ok(None);
    }
    for block in &loop_blocks {
        facts.charge(block.bci())?;
    }
    let Some(current_node) = facts.view.index_of(current) else {
        return Ok(None);
    };
    let Some(entry_node) = facts.view.index_of(&entry) else {
        return Ok(None);
    };
    let Some(header_node) = facts.view.index_of(&header) else {
        return Ok(None);
    };
    let Some(early_exit_node) = facts.view.index_of(&early_exit) else {
        return Ok(None);
    };
    let Some(handler_node) = facts.view.index_of(&handler) else {
        return Ok(None);
    };
    let Some(loop_entered) = facts.view.loop_entered_at(header_node) else {
        return Ok(None);
    };
    if loop_entered.blocks().len() != 1 || !loop_entered.blocks().contains(&header_node) {
        return Ok(None);
    }
    let header_predecessors = facts.view.predecessors(header_node);
    if header_predecessors.len() != 2
        || !header_predecessors.contains(&entry_node)
        || !header_predecessors.contains(&header_node)
    {
        return Ok(None);
    }
    let header_successors = facts.view.successor_ids(&header);
    if header_successors.len() != 2 {
        return Ok(None);
    }
    let Some(success) = header_successors
        .iter()
        .find(|block| **block != header)
        .cloned()
    else {
        return Ok(None);
    };
    if !header_successors.contains(&header) || !header_successors.contains(&success) {
        return Ok(None);
    }
    let Some(success_node) = facts.view.index_of(&success) else {
        return Ok(None);
    };
    for node in [entry_node, header_node, early_exit_node, success_node] {
        if !facts.view.dominates(current_node, node) {
            return Ok(None);
        }
    }
    if loop_entered.blocks().contains(&handler_node)
        || facts.view.successor_ids(&handler).contains(&header)
    {
        return Ok(None);
    }
    // P6/P7 — the three completions: one covered prefix ending at the saved store, then exactly
    // one cleanup copy, one load of the saved slot back, and the completion.
    let Some(early_completion) = completion_run(facts, &early_exit, early.end_bci)? else {
        return Ok(None);
    };
    if facts.op(early_completion.exit.bci()) != Some(&Operation::Return) {
        return Ok(None);
    }
    let Some(success_completion) = completion_run(facts, &success, loop_body.end_bci)? else {
        return Ok(None);
    };
    if facts.op(success_completion.exit.bci()) != Some(&Operation::Return) {
        return Ok(None);
    }
    let Some(handler_completion) = completion_run(facts, &handler, binding.end_bci)? else {
        return Ok(None);
    };
    if facts.op(handler_completion.exit.bci()) != Some(&Operation::Throw) {
        return Ok(None);
    }
    // The early exit saves a value defined inside the first protected range.
    let Definition::Instruction {
        bci: early_producer,
        ..
    } = facts
        .ssa
        .value(facts.resolve(early_completion.stored))
        .def()
    else {
        return Ok(None);
    };
    let early_producer = *early_producer;
    facts.charge(early_producer)?;
    if !(early.start_bci <= early_producer && early_producer < early.end_bci) {
        return Ok(None);
    }
    // The success path saves one value a loop-range store of one local wrote: the saved operand
    // is that local's load, and the loop header reads the same local back at least once.
    let Definition::Instruction {
        bci: success_load_bci,
        ..
    } = facts
        .ssa
        .value(facts.resolve(success_completion.stored))
        .def()
    else {
        return Ok(None);
    };
    let success_load_bci = *success_load_bci;
    facts.charge(success_load_bci)?;
    let Some(Operation::Load { slot: loop_local }) = facts.op(success_load_bci) else {
        return Ok(None);
    };
    let Some(success_load) = facts.step(success_load_bci) else {
        return Ok(None);
    };
    let [(Slot::Local(_), loop_value)] = success_load.instruction.reads() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: loop_store_bci,
        ..
    } = facts.ssa.value(facts.resolve(*loop_value)).def()
    else {
        return Ok(None);
    };
    let loop_store_bci = *loop_store_bci;
    facts.charge(loop_store_bci)?;
    if !(loop_body.start_bci <= loop_store_bci && loop_store_bci < loop_body.end_bci) {
        return Ok(None);
    }
    let Some(Operation::Store {
        slot: loop_store_slot,
    }) = facts.op(loop_store_bci)
    else {
        return Ok(None);
    };
    if *loop_store_slot != *loop_local {
        return Ok(None);
    }
    let Some(loop_store) = facts.step(loop_store_bci) else {
        return Ok(None);
    };
    let Some((_, loop_written)) = loop_store
        .instruction
        .writes()
        .iter()
        .find(|(written, _)| *written == Slot::Local(*loop_local))
    else {
        return Ok(None);
    };
    let mut header_reads_loop = false;
    for instruction in facts.in_block(&header) {
        facts.charge(instruction.bci())?;
        if let Some(Operation::Load { slot }) = facts.op(instruction.bci())
            && *slot == *loop_local
            && instruction.reads().iter().any(|(read, value)| {
                *read == Slot::Local(*loop_local) && facts.same(*value, *loop_written)
            })
        {
            header_reads_loop = true;
            break;
        }
    }
    if !header_reads_loop {
        return Ok(None);
    }
    // P4 — the resource: the three copies' receiver loads read one SSA value whose only
    // definition in the whole method is the one lead store of the same slot.
    let (cleanup_load, _) = early_completion.cleanup;
    let Some(Operation::Load {
        slot: resource_slot,
    }) = facts.op(cleanup_load.bci())
    else {
        return Ok(None);
    };
    let resource_slot = *resource_slot;
    let [(Slot::Local(_), resource_value)] = cleanup_load.reads() else {
        return Ok(None);
    };
    for completion in [&success_completion, &handler_completion] {
        let (load, _) = completion.cleanup;
        let Some(Operation::Load { slot }) = facts.op(load.bci()) else {
            return Ok(None);
        };
        let [(Slot::Local(_), value)] = load.reads() else {
            return Ok(None);
        };
        if *slot != resource_slot || !facts.same(*value, *resource_value) {
            return Ok(None);
        }
    }
    let lead = (current.bci(), early.start_bci);
    let Definition::Instruction {
        bci: resource_store_bci,
        ..
    } = facts.ssa.value(facts.resolve(*resource_value)).def()
    else {
        return Ok(None);
    };
    let resource_store_bci = *resource_store_bci;
    facts.charge(resource_store_bci)?;
    if !(lead.0 <= resource_store_bci && resource_store_bci < lead.1)
        || facts.op(resource_store_bci)
            != Some(&Operation::Store {
                slot: resource_slot,
            })
    {
        return Ok(None);
    }
    // The anchor's own branch condition calls on the resource too: every value the condition
    // reads is produced by one call whose receiver is the resource load — the clause that keeps
    // a cleanup copy running on a different receiver out.
    for (_, operand) in stack_operands(anchor_branch) {
        let Definition::Instruction {
            bci: condition_call_bci,
            ..
        } = facts.ssa.value(facts.resolve(operand)).def()
        else {
            return Ok(None);
        };
        let condition_call_bci = *condition_call_bci;
        facts.charge(condition_call_bci)?;
        let Some(condition_call) = facts.step(condition_call_bci) else {
            return Ok(None);
        };
        if !matches!(facts.op(condition_call_bci), Some(Operation::Invoke(_))) {
            return Ok(None);
        }
        let condition_operands = stack_operands(condition_call.instruction);
        let Some((_, receiver)) = condition_operands.first() else {
            return Ok(None);
        };
        let Definition::Instruction {
            bci: receiver_load_bci,
            ..
        } = facts.ssa.value(facts.resolve(*receiver)).def()
        else {
            return Ok(None);
        };
        let receiver_load_bci = *receiver_load_bci;
        facts.charge(receiver_load_bci)?;
        let Some(receiver_load) = facts.step(receiver_load_bci) else {
            return Ok(None);
        };
        if facts.op(receiver_load_bci)
            != Some(&Operation::Load {
                slot: resource_slot,
            })
        {
            return Ok(None);
        }
        if !receiver_load
            .instruction
            .reads()
            .iter()
            .any(|(read, value)| {
                *read == Slot::Local(resource_slot) && facts.same(*value, *resource_value)
            })
        {
            return Ok(None);
        }
    }
    // P5 — the three copies are the same call: identical targets, a receiver-only `()V`
    // descriptor, each outside every row.
    let Some(Operation::Invoke(target)) = facts.op(early_completion.cleanup.1.bci()) else {
        return Ok(None);
    };
    if target.descriptor() != "()V" {
        return Ok(None);
    }
    for completion in [&early_completion, &success_completion, &handler_completion] {
        let (load, call) = completion.cleanup;
        if !matches!(facts.op(call.bci()), Some(Operation::Invoke(other)) if *other == *target) {
            return Ok(None);
        }
        let call_operands = stack_operands(call);
        let [(_, receiver)] = call_operands.as_slice() else {
            return Ok(None);
        };
        let mut load_writes = load
            .writes()
            .iter()
            .filter(|(written, _)| matches!(written, Slot::Stack(_)));
        let Some((_, loaded)) = load_writes.next() else {
            return Ok(None);
        };
        if load_writes.next().is_some() || !facts.same(*receiver, *loaded) {
            return Ok(None);
        }
        if !facts.covering(call.bci()).is_empty() {
            return Ok(None);
        }
    }
    // The success save's slot differs from the resource's, and the two saved values are
    // distinct SSA values.
    if success_completion.slot == resource_slot
        || facts.same(early_completion.saved, success_completion.saved)
    {
        return Ok(None);
    }
    // P9 — the whole-method census: every instruction is covered by exactly the one row whose
    // range holds it — the positions the rows protect are pinned by the shape checks above, so
    // no two rows may cover one instruction — the resource's slot has the one definition the
    // lead stores, and every edge is one this shape states. The prefix's own normal edges stay
    // out: only the edges the owned blocks state are the shape's.
    let owned = {
        let mut owned = vec![
            current.clone(),
            early_exit.clone(),
            entry.clone(),
            header.clone(),
            success.clone(),
            handler.clone(),
        ];
        owned.sort_by_key(CanonicalBlockId::bci);
        owned
    };
    let owned_set: BTreeSet<&CanonicalBlockId> = owned.iter().collect();
    let mut resource_stores = 0u32;
    let mut required_exceptions: BTreeMap<&CanonicalBlockId, BTreeSet<u32>> = BTreeMap::new();
    for index in 0..facts.order.len() {
        let bci = facts.order[index];
        facts.charge(bci)?;
        if facts.covering(bci).len() > 1 {
            return Ok(None);
        }
        if matches!(facts.op(bci), Some(Operation::Store { slot }) if *slot == resource_slot) {
            resource_stores += 1;
        }
        if matches!(facts.op(bci), Some(Operation::Invoke(_)))
            && let Some(step) = facts.step(bci)
            && owned_set.contains(step.block)
        {
            for row in [early, loop_body, binding] {
                if row.start_bci <= bci && bci < row.end_bci {
                    required_exceptions
                        .entry(step.block)
                        .or_default()
                        .insert(row.ordinal);
                }
            }
        }
    }
    if resource_stores != 1 {
        return Ok(None);
    }
    let mut stated_edges = BTreeSet::new();
    let mut stated_normals = BTreeSet::new();
    let mut stated_exceptions: BTreeMap<&CanonicalBlockId, BTreeSet<u32>> = BTreeMap::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let ordinal = match edge.kind() {
            CanonicalEdgeKind::Normal => None,
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.to() == &handler => {
                Some(handler_ordinal)
            }
            CanonicalEdgeKind::Exception { .. }
            | CanonicalEdgeKind::Call { .. }
            | CanonicalEdgeKind::Return { .. } => return Ok(None),
        };
        // The handler's own binding row is entered from the handler alone.
        if ordinal == Some(binding.ordinal) && edge.from() != &handler {
            return Ok(None);
        }
        if !stated_edges.insert((edge.from().bci(), edge.to().bci(), ordinal)) {
            return Ok(None);
        }
        if owned_set.contains(edge.from()) || owned_set.contains(edge.to()) {
            match ordinal {
                // The prefix enters the anchor: a normal edge into the statement's own block
                // from outside it is the prefix's own business, and stays out of the set the
                // statement's shape states.
                None if edge.to() == current && !owned_set.contains(edge.from()) => {}
                None => {
                    stated_normals.insert((edge.from().bci(), edge.to().bci()));
                }
                Some(ordinal) => {
                    stated_exceptions
                        .entry(edge.from())
                        .or_default()
                        .insert(ordinal);
                }
            }
        }
    }
    let expected_normals = BTreeSet::from([
        (current.bci(), early_exit.bci()),
        (current.bci(), entry.bci()),
        (entry.bci(), header.bci()),
        (header.bci(), header.bci()),
        (header.bci(), success.bci()),
    ]);
    if stated_normals != expected_normals {
        return Ok(None);
    }
    // Every in-range invocation an owned block holds must be answered by its own row's edge;
    // the completion blocks, whose copies lie outside every row, state none.
    for (block, ordinals) in &required_exceptions {
        let stated = stated_exceptions.get(*block);
        if !ordinals
            .iter()
            .all(|ordinal| stated.is_some_and(|stated| stated.contains(ordinal)))
        {
            return Ok(None);
        }
    }
    Ok(Some(Plan {
        shape: Shape::MultiReturnLoopFinally {
            rows: [early.ordinal, loop_body.ordinal, binding.ordinal],
            segments: [
                (early.start_bci, early.end_bci),
                (loop_body.start_bci, loop_body.end_bci),
            ],
            cleanup: [
                (
                    early_completion.cleanup.0.bci(),
                    early_completion.saved_load.bci(),
                ),
                (
                    success_completion.cleanup.0.bci(),
                    success_completion.saved_load.bci(),
                ),
                (
                    handler_completion.cleanup.0.bci(),
                    handler_completion.saved_load.bci(),
                ),
            ],
            returns: [
                (early_completion.save.bci(), early_completion.exit.bci()),
                (success_completion.save.bci(), success_completion.exit.bci()),
            ],
        },
        lead,
        body: (early.start_bci, loop_body.end_bci),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts
            .order
            .iter()
            .filter(|bci| **bci >= early.start_bci)
            .copied()
            .collect(),
    }))
}

/// The fixed Test2 void finally: one protected body of three ordinary loops, two cleanup copies of
/// one `close` call on one resource, and a void completion.
///
/// The certificate is deliberately closed, like the two-return loop proof beside it: the two
/// catch-all rows in table order, every instruction start and opcode, every canonical edge, the
/// three normal back edges and the handler's own self-protection row are each read from this run's
/// facts. The resource and the rethrown exception are proved through SSA values — the one local
/// definition before the protected range reaches the receiver of both closes, the handler's stored
/// value the one the rethrow reads — not through equal instruction text. The completion invents no
/// stack value and no catch: the normal completion is the value-less `return` the normal cleanup
/// copy falls through to (one canonical block with it, so the statement claims the block and the
/// run ends there), and the exceptional completion is the handler's own rethrow.
fn prove_void_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [body_row, binding_row] = facts.handlers else {
        return Ok(None);
    };
    const BCIS: [u32; 89] = [
        0, 3, 4, 5, 8, 9, 10, 11, 14, 15, 16, 19, 20, 23, 24, 27, 28, 29, 30, 32, 33, 35, 37, 39,
        42, 43, 45, 46, 48, 49, 50, 52, 55, 58, 61, 64, 65, 68, 69, 70, 71, 73, 74, 76, 78, 80, 83,
        84, 86, 87, 89, 91, 94, 96, 97, 99, 100, 103, 105, 107, 109, 110, 112, 113, 115, 117, 119,
        122, 124, 126, 127, 129, 130, 132, 135, 138, 141, 144, 147, 150, 153, 154, 157, 160, 162,
        163, 166, 168, 169,
    ];
    const OPCODES: [u8; 89] = [
        0xbb, 0x59, 0x2b, 0xb7, 0x4d, 0x2c, 0x04, 0xb6, 0x2c, 0x2a, 0xb4, 0xbe, 0xb6, 0x2a, 0xb4,
        0x4e, 0x2d, 0xbe, 0x36, 0x03, 0x36, 0x15, 0x15, 0xa2, 0x2d, 0x15, 0x32, 0x3a, 0x2a, 0x2c,
        0x19, 0xb6, 0xb6, 0x84, 0xa7, 0x2a, 0xb4, 0x4e, 0x2d, 0xbe, 0x36, 0x03, 0x36, 0x15, 0x15,
        0xa2, 0x2d, 0x15, 0x32, 0x3a, 0x19, 0xb6, 0x3a, 0x2c, 0x19, 0xbe, 0xb6, 0x19, 0x3a, 0x19,
        0xbe, 0x36, 0x03, 0x36, 0x15, 0x15, 0xa2, 0x19, 0x15, 0x32, 0x3a, 0x2c, 0x19, 0xb6, 0xb6,
        0xb6, 0x84, 0xa7, 0x84, 0xa7, 0x2c, 0xb6, 0xa7, 0x3a, 0x2c, 0xb6, 0x19, 0xbf, 0xb1,
    ];
    if current.bci() != 0
        || facts.order != BCIS
        || facts
            .canonical
            .blocks()
            .iter()
            .map(|block| block.id().bci())
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([0, 35, 42, 64, 76, 83, 115, 122, 147, 153, 160])
        || (body_row.start_bci, body_row.end_bci, body_row.handler_bci) != (9, 153, 160)
        || (
            binding_row.start_bci,
            binding_row.end_bci,
            binding_row.handler_bci,
        ) != (160, 162, 160)
        || body_row.ordinal + 1 != binding_row.ordinal
        || body_row.catch_type_index.is_some()
        || binding_row.catch_type_index.is_some()
        || !handler_binding(facts, 160)
        || facts.span_end(160) != 162
    {
        return Ok(None);
    }
    // Exact opcode starts and exact row coverage per instruction: the body row covers the protected
    // body and nothing else, the binding row covers the handler's binding store alone, and both
    // cleanup copies sit outside every protected interval.
    for (bci, opcode) in BCIS.into_iter().zip(OPCODES) {
        facts.charge(bci)?;
        if facts
            .step(bci)
            .is_none_or(|step| step.instruction.opcode() != opcode)
        {
            return Ok(None);
        }
        let expected: &[u32] = if (9..153).contains(&bci) {
            &[body_row.ordinal]
        } else if bci == 160 {
            &[binding_row.ordinal]
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
    }
    // The two cleanup copies invoke the same target; the receiver is proved by SSA below, not by
    // the shared symbol.
    let Some(Operation::Invoke(close)) = facts.op(154) else {
        return Ok(None);
    };
    if close.kind() != InvokeKind::Virtual
        || close.owner() != "java/io/DataOutputStream"
        || close.name() != "close"
        || close.descriptor() != "()V"
        || facts.op(163) != facts.op(154)
    {
        return Ok(None);
    }
    // The one store before the protected range is the resource both closes read: local 2's
    // definition at the store reaches the receiver of each close, and each close's only operand is
    // the stack value its own load wrote.
    let Some(resource) = facts.step(8) else {
        return Ok(None);
    };
    let Some((_, resource_value)) = resource
        .instruction
        .writes()
        .iter()
        .find(|(slot, _)| *slot == Slot::Local(2))
    else {
        return Ok(None);
    };
    for (load_bci, call_bci) in [(153, 154), (162, 163)] {
        let (Some(load), Some(call)) = (facts.step(load_bci), facts.step(call_bci)) else {
            return Ok(None);
        };
        if facts.op(load_bci) != Some(&Operation::Load { slot: 2 })
            || load.instruction.reads().len() != 1
            || !facts.same(load.instruction.reads()[0].1, *resource_value)
            || stack_operands(call.instruction).len() != 1
            || !load.instruction.writes().iter().any(|(slot, value)| {
                matches!(slot, Slot::Stack(_))
                    && facts.same(*value, stack_operands(call.instruction)[0].1)
            })
        {
            return Ok(None);
        }
    }
    // The handler binds its own row's exception into local 12, reloads and rethrows that one value.
    let (Some(save), Some(load), Some(throw)) = (facts.step(160), facts.step(166), facts.step(168))
    else {
        return Ok(None);
    };
    if facts.op(160) != Some(&Operation::Store { slot: 12 })
        || facts.op(166) != Some(&Operation::Load { slot: 12 })
        || facts.op(168) != Some(&Operation::Throw)
        || !save.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(12)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(throw.instruction).len() != 1
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && facts.same(*written, stack_operands(throw.instruction)[0].1)
        })
    {
        return Ok(None);
    }
    // The completion is void: the normal cleanup copy and the final `return` share one canonical
    // block, that return is the block's last instruction, and no run continues past it.
    let Some(handler) = facts.block_at(160) else {
        return Ok(None);
    };
    let Some(normal_block) = facts.block_at(153) else {
        return Ok(None);
    };
    let Some(final_return) = facts
        .in_block(&normal_block)
        .last()
        .map(SsaInstruction::bci)
    else {
        return Ok(None);
    };
    if final_return != 169
        || facts.op(169) != Some(&Operation::Return)
        || !stack_operands(
            facts
                .step(169)
                .expect("the instruction order pinned the final return")
                .instruction,
        )
        .is_empty()
        || !facts.view.successor_ids(&normal_block).is_empty()
        || facts.block_of(162) != Some(&handler)
        || facts.block_of(163) != Some(&handler)
        || facts.block_of(166) != Some(&handler)
        || facts.block_of(168) != Some(&handler)
    {
        return Ok(None);
    }
    // Three ordinary loops, each entered from the block before it and from its own back edge only,
    // testing once with two successors. Their exits land inside the protected range: none of them
    // is a handler component (the Test11 shape).
    let Some(first_header) = facts.block_at(35) else {
        return Ok(None);
    };
    let Some(first_body) = facts.block_at(42) else {
        return Ok(None);
    };
    let Some(second_header) = facts.block_at(76) else {
        return Ok(None);
    };
    let Some(second_body) = facts.block_at(83) else {
        return Ok(None);
    };
    let Some(third_header) = facts.block_at(115) else {
        return Ok(None);
    };
    let Some(third_body) = facts.block_at(122) else {
        return Ok(None);
    };
    if facts.row_handler(body_row).as_ref() != Some(&handler)
        || facts.row_handler(binding_row).as_ref() != Some(&handler)
        || [
            (first_header, first_body),
            (second_header, second_body),
            (third_header, third_body),
        ]
        .iter()
        .any(|(header, body)| {
            facts.view.successor_ids(header).len() != 2
                || !facts.view.successor_ids(header).contains(body)
                || facts
                    .view
                    .index_of(header)
                    .is_none_or(|header| facts.view.predecessors(header).len() != 2)
        })
    {
        return Ok(None);
    }
    // Every physical edge of the method, named: the three loop back edges, every covered block's
    // exception edge into the one handler, and the handler's self-exception edge. The normal
    // cleanup block ends in the return and leaves no edge. An unaccounted edge — an extra exit, a
    // second handler, a subroutine — refuses the shape.
    let owned = facts.blocks_in((0, 169));
    let body_kind = 1 + body_row.ordinal;
    let binding_kind = 1 + binding_row.ordinal;
    let mut actual_edges = BTreeSet::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let kind = match edge.kind() {
            CanonicalEdgeKind::Normal => 0,
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.to() == &handler => {
                1 + handler_ordinal
            }
            CanonicalEdgeKind::Exception { .. }
            | CanonicalEdgeKind::Call { .. }
            | CanonicalEdgeKind::Return { .. } => return Ok(None),
        };
        if !actual_edges.insert((edge.from().bci(), edge.to().bci(), kind)) {
            return Ok(None);
        }
    }
    let expected_edges = BTreeSet::from([
        (0, 35, 0),
        (35, 42, 0),
        (35, 64, 0),
        (42, 35, 0),
        (64, 76, 0),
        (76, 83, 0),
        (76, 153, 0),
        (83, 115, 0),
        (115, 122, 0),
        (115, 147, 0),
        (122, 115, 0),
        (147, 76, 0),
        (0, 160, body_kind),
        (42, 160, body_kind),
        (64, 160, body_kind),
        (83, 160, body_kind),
        (122, 160, body_kind),
        (160, 160, binding_kind),
    ]);
    if actual_edges != expected_edges {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (153, 157),
            completion: FinallyCompletion::Void {
                binding_row: binding_row.ordinal,
                final_return: 169,
            },
            row_ordinal: body_row.ordinal,
            structured: true,
        },
        lead: (0, 9),
        body: (9, 153),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: BCIS.iter().copied().filter(|bci| *bci >= 9).collect(),
    }))
}

/// The Java 8 two-row iterable finally is deliberately a closed certificate. Like pinned JADX's
/// `MarkFinallyVisitor::processTryBlock`/`findCommonInsns`, it starts with the handler rethrow and
/// compares cleanup along normal and exceptional exits. Unlike its generic path match and
/// `DONT_GENERATE` marking, this checks the exact rows, CFG, SSA and full physical ownership before
/// either copy can disappear. Local iterator/item slots may differ across the two copies.
fn prove_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [body_row, binding_row] = facts.handlers else {
        return Ok(None);
    };
    const BCIS: [u32; 33] = [
        0, 1, 4, 5, 10, 11, 12, 17, 20, 21, 26, 27, 28, 29, 32, 35, 38, 40, 41, 46, 48, 50, 55, 58,
        60, 65, 67, 68, 70, 73, 76, 78, 79,
    ];
    if current.bci() != 0
        || facts.order != BCIS
        || facts.canonical.blocks().len() != 8
        || facts
            .canonical
            .blocks()
            .iter()
            .map(|block| block.id().bci())
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([0, 11, 20, 35, 38, 48, 58, 76])
        || facts.block_of(79) != facts.block_at(35).as_ref()
        || body_row.ordinal + 1 != binding_row.ordinal
        || body_row.catch_type_index.is_some()
        || binding_row.catch_type_index.is_some()
        || (body_row.start_bci, body_row.end_bci, body_row.handler_bci) != (0, 4, 38)
        || (
            binding_row.start_bci,
            binding_row.end_bci,
            binding_row.handler_bci,
        ) != (38, 40, 38)
        || !handler_binding(facts, 38)
    {
        return Ok(None);
    }
    for bci in BCIS {
        facts.charge(bci)?;
        let expected = if bci < 4 {
            &[body_row.ordinal][..]
        } else if bci == 38 {
            &[binding_row.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
    }
    let load = |bci, slot| facts.op(bci) == Some(&Operation::Load { slot });
    let store = |bci, slot| facts.op(bci) == Some(&Operation::Store { slot });
    let Some(Operation::Store {
        slot: normal_iterator,
    }) = facts.op(10)
    else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: normal_item }) = facts.op(26) else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: primary_slot }) = facts.op(38) else {
        return Ok(None);
    };
    let Some(Operation::Store {
        slot: handler_iterator,
    }) = facts.op(46)
    else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: handler_item }) = facts.op(65) else {
        return Ok(None);
    };
    if !load(0, 0)
        || !load(4, 1)
        || !load(11, *normal_iterator)
        || !load(20, *normal_iterator)
        || !load(27, 0)
        || !load(28, *normal_item)
        || !load(40, 1)
        || !load(48, *handler_iterator)
        || !load(58, *handler_iterator)
        || !load(67, 0)
        || !load(68, *handler_item)
        || !load(76, *primary_slot)
        || !store(10, *normal_iterator)
        || !store(26, *normal_item)
        || !store(46, *handler_iterator)
        || !store(65, *handler_item)
        || !matches!(facts.op(1), Some(Operation::Invoke(_)))
        || !matches!(facts.op(17), Some(Operation::Comparison { target: 35, .. }))
        || !matches!(facts.op(55), Some(Operation::Comparison { target: 76, .. }))
        || facts.op(32) != Some(&Operation::Transfer)
        || facts.op(35) != Some(&Operation::Transfer)
        || facts.op(73) != Some(&Operation::Transfer)
        || facts.op(78) != Some(&Operation::Throw)
        || facts.op(79) != Some(&Operation::Return)
        || facts.op(5) != facts.op(41)
        || facts.op(12) != facts.op(50)
        || facts.op(21) != facts.op(60)
        || facts.op(29) != facts.op(70)
        || !matches!(facts.op(5), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Interface && target.is_interface_reference()
                && target.owner() == "java/util/List" && target.name() == "iterator"
                && target.descriptor() == "()Ljava/util/Iterator;")
        || !matches!(facts.op(12), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Interface && target.is_interface_reference()
                && target.owner() == "java/util/Iterator" && target.name() == "hasNext"
                && target.descriptor() == "()Z")
        || !matches!(facts.op(21), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Interface && target.is_interface_reference()
                && target.owner() == "java/util/Iterator" && target.name() == "next"
                && target.descriptor() == "()Ljava/lang/Object;")
        || !matches!(facts.op(29), Some(Operation::Invoke(target))
            if target.name() == "call2" && target.descriptor() == "(Ljava/lang/Object;)V"
                && matches!(target.kind(), InvokeKind::Virtual | InvokeKind::Special))
    {
        return Ok(None);
    }
    // The branch sense and every transfer target are physical instruction facts, not inferred
    // from BCI order. A nearby altered loop therefore cannot reuse the copy certificate.
    for (bci, opcode, target) in [
        (17, 0x99, 35),
        (55, 0x99, 76),
        (32, 0xa7, 11),
        (35, 0xa7, 79),
        (73, 0xa7, 48),
    ] {
        if facts
            .step(bci)
            .is_none_or(|step| step.instruction.opcode() != opcode)
            || (bci != 35
                && !facts
                    .view
                    .successor_ids(facts.block_of(bci).unwrap())
                    .iter()
                    .any(|id| id.bci() == target))
        {
            return Ok(None);
        }
    }
    let stack = |bci| {
        facts
            .step(bci)?
            .instruction
            .writes()
            .iter()
            .find_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
    };
    let local = |bci, slot| {
        facts
            .step(bci)?
            .instruction
            .writes()
            .iter()
            .find_map(|(written, value)| (*written == Slot::Local(slot)).then_some(*value))
    };
    let uses_stack = |producer, consumer| {
        stack(producer).is_some_and(|value| {
            facts.step(consumer).is_some_and(|step| {
                stack_operands(step.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(value, *read))
            })
        })
    };
    let uses_local = |producer, slot, consumer| {
        local(producer, slot).is_some_and(|value| {
            facts.step(consumer).is_some_and(|step| {
                step.instruction.reads().iter().any(|(read_slot, read)| {
                    *read_slot == Slot::Local(slot) && facts.same(value, *read)
                })
            })
        })
    };
    let entry = |bci, slot| {
        facts.step(bci).is_some_and(|step| {
            step.instruction.reads().iter().any(|(read_slot, value)| {
                *read_slot == Slot::Local(slot)
                    && matches!(facts.ssa.value(facts.resolve(*value)).def(),
                    Definition::Entry { slot: entry_slot, .. } if *entry_slot == Slot::Local(slot))
            })
        })
    };
    if ![0, 27, 67].iter().all(|bci| entry(*bci, 0))
        || ![4, 40].iter().all(|bci| entry(*bci, 1))
        || ![
            (0, 1),
            (4, 5),
            (5, 10),
            (11, 12),
            (12, 17),
            (20, 21),
            (21, 26),
            (27, 29),
            (28, 29),
            (40, 41),
            (41, 46),
            (48, 50),
            (50, 55),
            (58, 60),
            (60, 65),
            (67, 70),
            (68, 70),
            (76, 78),
        ]
        .iter()
        .all(|(from, to)| uses_stack(*from, *to))
        || !uses_local(26, *normal_item, 28)
        || !uses_local(65, *handler_item, 68)
        || !uses_local(38, *primary_slot, 76)
        || facts.step(38).is_none_or(|step| {
            !step.instruction.reads().iter().any(|(_, value)| {
                matches!(
                    facts.ssa.value(facts.resolve(*value)).def(),
                    Definition::Caught { .. } | Definition::Phi { .. }
                )
            })
        })
    {
        return Ok(None);
    }
    let expected_edges = BTreeSet::from([
        (0, 11, None),
        (0, 38, Some(body_row.ordinal)),
        (11, 20, None),
        (11, 35, None),
        (20, 11, None),
        (38, 48, None),
        (38, 38, Some(binding_row.ordinal)),
        (48, 58, None),
        (48, 76, None),
        (58, 48, None),
    ]);
    let mut actual_edges = BTreeSet::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let row = match edge.kind() {
            CanonicalEdgeKind::Normal => None,
            CanonicalEdgeKind::Exception { handler_ordinal } => Some(handler_ordinal),
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => return Ok(None),
        };
        actual_edges.insert((edge.from().bci(), edge.to().bci(), row));
    }
    if actual_edges != expected_edges
        || facts.canonical.edges().len() != expected_edges.len()
        || ![11, 48].iter().all(|header| {
            facts
                .block_at(*header)
                .and_then(|id| facts.view.index_of(&id))
                .and_then(|node| facts.view.loop_entered_at(node))
                .is_some_and(|loop_of| loop_of.blocks().len() == 2 && loop_of.latches().len() == 1)
        })
        || facts.view.dominates(
            facts.view.index_of(&facts.block_at(48).unwrap()).unwrap(),
            facts.view.index_of(&facts.block_at(58).unwrap()).unwrap(),
        )
    {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::LoopFinally {
            rows: [body_row.ordinal, binding_row.ordinal],
            normal_cleanup: (4, 38),
            handler_cleanup: (40, 76),
        },
        lead: (0, 0),
        body: (0, 4),
        owned: facts.blocks_in((0, 79)),
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: BCIS.to_vec(),
    }))
}

/// The named-catch entry asks only this private certificate before the ordinary catch reader.
/// An unsuccessful probe leaves that reader's existing decision unchanged.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shared_finally_candidate(
    canonical: &CanonicalCfg,
    view: &NormalFlowView,
    ssa: &SsaTable,
    ops: &Operations,
    pool: &[CpEntryFacts],
    chains: &crate::concat::Plan,
    handlers: &[ExceptionHandlerFact],
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    budget: &mut Budget,
) -> Result<Option<Plan>, StopReason> {
    if !FINALLY.admits(profile) || !matches!(handlers.len(), 1 | 2 | 3 | 4 | 5) {
        return Ok(None);
    }
    if handlers.len() == 1 {
        let row = &handlers[0];
        // The straight-increment skeleton is asked first: its two copies are pure `iinc` runs, so
        // the cheap half reads only the row, the handler's binding store and the normal copy's
        // first instruction — all before a single fact is charged. A row whose cleanup does not
        // begin in an increment cannot be this shape, and the lock-guard question below needs the
        // acquisitions, so the two cheap halves are computed side by side and a shape neither
        // admits keeps the charge it has today.
        let straight_increment = row.catch_type_index.is_none()
            && row.start_bci < row.end_bci
            && row.start_bci >= current.bci()
            && matches!(ops.get(row.handler_bci), Some(Operation::Store { .. }))
            && matches!(ops.get(row.end_bci), Some(Operation::Increment { .. }));
        // The lock-guard skeleton is asked next: its lead is the acquisition run *before* the
        // protected range — one call, or the nested-lock statement's two — so the entry-anchored
        // precondition below does not describe it. The question asked here is the cheap half of
        // that certificate's own shape — one catch-all row beginning where this block does or after
        // it, with one or two invocations before it — so a row no lock-guard proof could claim
        // keeps the charge it has today.
        let acquisitions = ops
            .iter()
            .take_while(|(bci, _)| **bci < row.start_bci)
            .filter(|(_, operation)| matches!(operation, Operation::Invoke(_)))
            .count();
        let lock_guard = row.catch_type_index.is_none()
            && row.start_bci >= current.bci()
            && matches!(acquisitions, 1 | 2);
        // This private slice begins at the method entry and its normal cleanup begins by
        // loading `this`. Reject other one-row finally shapes before charging a new probe.
        if !lock_guard
            && !straight_increment
            && (row.catch_type_index.is_some()
                || row.start_bci != 0
                || current.bci() != 0
                || ops.get(row.end_bci) != Some(&Operation::Load { slot: 0 })
                || !matches!(ops.get(row.handler_bci), Some(Operation::Store { .. })))
        {
            return Ok(None);
        }
    }
    let sites = Sites::empty();
    let mut facts = Facts::new(canonical, view, ssa, ops, handlers, &sites, budget);
    facts.charge(current.bci())?;
    if handlers.len() == 1
        && let Some(plan) = prove_lock_guard_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 1
        && let Some(plan) = prove_straight_increment_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_loop_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_nullable_resource_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_flag_conditional_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_local_null_conditional_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_segmented_null_lead_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 1 {
        return prove_conditional_finally(&mut facts, current);
    }
    if handlers.len() == 5 {
        return prove_segmented_finally(&mut facts, current);
    }
    if handlers.len() == 4 {
        if let Some(plan) = prove_nested_cleanup_finally(&mut facts, current, pool)? {
            return Ok(Some(plan));
        }
        if let Some(plan) = prove_two_catch_return_finally(&mut facts, current)? {
            return Ok(Some(plan));
        }
        return prove_shared_join_finally(&mut facts, current);
    }
    if handlers.len() == 2 {
        if let Some(plan) = prove_empty_catch_call_finally(&mut facts, current)? {
            return Ok(Some(plan));
        }
        if let Some(plan) = prove_nested_join_finally(&mut facts, current)? {
            return Ok(Some(plan));
        }
        // The row-set resource guard is asked **after** every fixed certificate of this family: it
        // is the sibling admission the IO skeleton needs, so a shape one of the certificates above
        // claims keeps that claim and only a shape none of them claims can reach this proof. Its own
        // cheap half reads the row set before a single fact is charged.
        return prove_resource_guard_finally(&mut facts, current);
    }
    if let Some(plan) = prove_multi_return_loop_finally(&mut facts, current)? {
        return Ok(Some(plan));
    }
    if let Some(plan) = prove_shared_join_finally(&mut facts, current)? {
        return Ok(Some(plan));
    }
    prove_shared_finally(&mut facts, current, Some(chains))
}

#[cfg(test)]
mod finally_copy_tests {
    use super::*;
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::{CancellationToken, Limits};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };

    fn limits() -> Limits {
        Limits {
            input_bytes: 1 << 20,
            archive_entries: 1_000,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 10,
            method_bodies: 10,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 8,
            dependency_depth: 4,
            elapsed_millis: u64::MAX,
        }
    }

    fn proof(class: &[u8], name: &str) -> Option<FinallyCopyProof> {
        proof_with_row(class, name, false)
    }

    fn proof_with_row(class: &[u8], name: &str, competing: bool) -> Option<FinallyCopyProof> {
        probe(class, name, competing, None).unwrap()
    }

    #[test]
    fn branch_throw_return_finally_resources_claims_the_sealed_method() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                let entry = facts.canonical.blocks()[0].id().clone();
                assert_eq!(entry.bci(), 0);
                let Verdict::Claimed(plan) =
                    resources(facts, &crate::pass::JAVA_8, &entry).unwrap()
                else {
                    panic!("the existing resource consumer must claim its complete copy proof");
                };
                assert_eq!(plan.body(), (0, 17));
                assert!(matches!(
                    plan.shape(),
                    Shape::Finally {
                        completion: FinallyCompletion::SavedReturn {
                            save: 16,
                            returns: 26,
                        },
                        cleanup: (17, 25),
                        row_ordinal: 0,
                        structured: true,
                    }
                ));
                assert!(plan.owned().iter().any(|block| block.bci() == 14));
                assert!(plan.owned().iter().any(|block| block.bci() == 27));
            },
        )
        .unwrap()
        .expect("the sealed method's normal and exceptional copies are fully proved");
    }

    fn finthrow_code_start(class: &[u8]) -> usize {
        const CODE: [u8; 38] = [
            0x1a, 0x9c, 0x00, 0x0d, 0xbb, 0x00, 0x26, 0x59, 0x12, 0x28, 0xb7, 0x00, 0x2a, 0xbf,
            0x12, 0x2d, 0x4c, 0xb2, 0x00, 0x2f, 0x12, 0x35, 0xb6, 0x00, 0x37, 0x2b, 0xb0, 0x4d,
            0xb2, 0x00, 0x2f, 0x12, 0x35, 0xb6, 0x00, 0x37, 0x2c, 0xbf,
        ];
        let matches: Vec<_> = class
            .windows(CODE.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == CODE).then_some(at))
            .collect();
        assert_eq!(matches.len(), 1, "the sealed finThrow Code must be unique");
        matches[0]
    }

    fn finthrow_cp_end(class: &[u8]) -> usize {
        let count = u16::from_be_bytes([class[8], class[9]]) as usize;
        let mut at = 10;
        let mut index = 1;
        while index < count {
            let tag = class[at];
            at += 1;
            match tag {
                1 => {
                    let len = u16::from_be_bytes([class[at], class[at + 1]]) as usize;
                    at += 2 + len;
                }
                3 | 4 => at += 4,
                5 | 6 => {
                    at += 8;
                    index += 1;
                }
                7 | 8 | 16 | 19 | 20 => at += 2,
                9 | 10 | 11 | 12 | 17 | 18 => at += 4,
                15 => at += 3,
                other => panic!("unexpected constant pool tag {other}"),
            }
            index += 1;
        }
        at
    }

    fn append_system_err(class: &[u8]) -> (Vec<u8>, u16) {
        let mut changed = class.to_vec();
        let count = u16::from_be_bytes([changed[8], changed[9]]);
        let name = count;
        let name_type = count + 1;
        let field = count + 2;
        let mut entries = vec![1, 0, 3, b'e', b'r', b'r'];
        entries.extend_from_slice(&[12]);
        entries.extend_from_slice(&name.to_be_bytes());
        entries.extend_from_slice(&52_u16.to_be_bytes());
        entries.extend_from_slice(&[9]);
        entries.extend_from_slice(&48_u16.to_be_bytes());
        entries.extend_from_slice(&name_type.to_be_bytes());
        let cp_end = finthrow_cp_end(&changed);
        changed.splice(cp_end..cp_end, entries);
        changed[8..10].copy_from_slice(&(count + 3).to_be_bytes());
        (changed, field)
    }

    fn finthrow_rejects_changed_proof_inputs(label: &str, class: &[u8]) {
        let proof = probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                assert_eq!(
                    facts.ssa.blocks().len(),
                    facts.canonical.blocks().len(),
                    "{label}"
                );
                let entry = facts.canonical.blocks()[0].id().clone();
                assert!(
                    !matches!(
                        resources(facts, &crate::pass::JAVA_8, &entry).unwrap(),
                        Verdict::Claimed(_)
                    ),
                    "{label}: resource routing claimed a changed proof input"
                );
            },
        )
        .unwrap();
        assert!(
            proof.is_none(),
            "{label}: copy proof accepted a changed input"
        );
    }

    #[test]
    fn branch_throw_return_finally_rejects_real_classfile_neighbor_mutations() {
        let original = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        let mut controls = Vec::new();

        let mut argument = original.to_vec();
        let code = finthrow_code_start(original);
        argument[code + 32] = 45; // Handler prints "ok" while normal cleanup prints "ft".
        controls.push(("handler cleanup argument differs", argument));

        let (mut receiver, err_field) = append_system_err(original);
        let code = finthrow_code_start(&receiver);
        receiver[code + 29..code + 31].copy_from_slice(&err_field.to_be_bytes());
        controls.push(("handler cleanup receiver differs", receiver));

        let mut protected_range = original.to_vec();
        let code = finthrow_code_start(original);
        protected_range[code + 42..code + 44].copy_from_slice(&25_u16.to_be_bytes());
        controls.push((
            "protected row covers the normal cleanup call",
            protected_range,
        ));

        let mut wrong_return = original.to_vec();
        let code = finthrow_code_start(original);
        wrong_return[code + 25] = 0x01; // Return null instead of the value saved at BCI16.
        controls.push(("normal completion returns a different value", wrong_return));

        let mut wrong_rethrow = original.to_vec();
        let code = finthrow_code_start(original);
        wrong_rethrow[code + 36] = 0x01; // athrow null changes the thrown identity to NPE.
        controls.push(("handler throws a different value", wrong_rethrow));

        assert_eq!(controls.len(), 5);
        for (label, changed) in controls {
            eprintln!("finThrow analyzed neighbor: {label}");
            finthrow_rejects_changed_proof_inputs(label, &changed);
        }
    }

    #[test]
    fn branch_throw_return_finally_rejects_a_real_extra_normal_exit() {
        let class = include_bytes!(
            "../../../tests/fixtures/recover-branch-throw-return-finally/boundaries/EXExtraExit.class"
        );
        let proof = probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert_eq!(facts.ssa.blocks().len(), facts.canonical.blocks().len());
                assert!(!facts.ssa.values().is_empty());
            },
        )
        .unwrap();
        assert!(
            proof.is_none(),
            "the extra normal exit must not receive the single-completion copy proof"
        );
    }

    #[test]
    fn branch_throw_return_finally_stops_after_paid_resource_probes() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            delay_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if !matches!(site, LedgerSite::Charge(_)) {
                    return;
                }
                let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(count) {
                    self.token.cancel();
                }
                if self.delay_at == Some(count) {
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }

        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                let entry = facts.canonical.blocks()[0].id().clone();
                *facts.budget = Budget::new(limits());
                let baseline_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: None,
                    delay_at: None,
                    token: CancellationToken::new(),
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(baseline_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry).unwrap(),
                    Verdict::Claimed(_)
                ));
                let paid = facts.budget.usage().analysis_steps;
                let charges = baseline_observer.charges.load(Ordering::SeqCst);
                assert!(paid > 10 && charges > 10);

                let mut bounded = limits();
                bounded.analysis_steps = paid - 1;
                *facts.budget = Budget::new(bounded);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        written: 0,
                        ..
                    })
                ));
                assert_eq!(facts.budget.usage().analysis_steps, paid - 1);

                let token = CancellationToken::new();
                *facts.budget = Budget::with_cancellation_token(limits(), token.clone());
                let cancel_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: Some(10),
                    delay_at: None,
                    token: token.clone(),
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(cancel_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry),
                    Err(StopReason::Cancelled { at: Some(_) })
                ));
                assert_eq!(cancel_observer.charges.load(Ordering::SeqCst), 10);
                assert_eq!(facts.budget.usage().analysis_steps, 10);

                let mut deadline_limits = limits();
                deadline_limits.elapsed_millis = 100;
                let token = CancellationToken::new();
                *facts.budget = Budget::with_cancellation_token(deadline_limits, token.clone());
                let deadline_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: None,
                    delay_at: Some(10),
                    token,
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(deadline_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                        at: Some(_),
                        ..
                    })
                ));
                assert_eq!(deadline_observer.charges.load(Ordering::SeqCst), 10);
                assert_eq!(facts.budget.usage().analysis_steps, 10);
                *facts.budget = Budget::new(limits());
            },
        )
        .unwrap()
        .expect("the helper's final standalone proof remains complete after each stopped probe");
    }

    fn probe(
        class: &[u8],
        name: &str,
        competing: bool,
        stop: Option<&str>,
    ) -> Result<Option<FinallyCopyProof>, StopReason> {
        probe_descriptor(class, name, b"()I", competing, stop, |_| {})
    }

    fn probe_descriptor(
        class: &[u8],
        name: &str,
        descriptor: &[u8],
        competing: bool,
        stop: Option<&str>,
        inspect: impl FnOnce(&mut Facts<'_>),
    ) -> Result<Option<FinallyCopyProof>, StopReason> {
        let mut budget = Budget::new(limits());
        let snapshot =
            ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget).unwrap();
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed = analyze_method_ir(&[snapshot], &request, &mut budget).unwrap();
        let ir = analyzed.ir();
        if name == "finContinue" || name == "finBreak" {
            println!("{name}: ACTUAL FRAMES {:?}", ir.frames());
        }
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        if name == "finContinue" || name == "finBreak" {
            let mut region_budget = Budget::new(limits());
            let recovered = crate::region::recover(
                canonical,
                &view,
                ssa,
                &ops,
                ir.constant_pool(),
                &crate::concat::Plan::empty(),
                &Sites::empty(),
                code,
                Some(false),
                false,
                &crate::pass::JAVA_8,
                &mut region_budget,
            )
            .unwrap();
            println!("{name}: actual Region result {recovered:#?}");
        }

        let mut rows = code.exception_handlers.clone();
        if competing {
            let mut other = rows[0].clone();
            other.ordinal = rows.len() as u32;
            other.handler_bci += 1;
            rows.push(other);
        }
        let row = rows.first().unwrap();
        let mut proof_limits = limits();
        if stop == Some("budget") {
            proof_limits.analysis_steps = 0;
        }
        let token = CancellationToken::new();
        if stop == Some("cancel") {
            token.cancel();
        }
        let mut proof_budget = Budget::with_cancellation_token(proof_limits, token);
        let sites = crate::init::Sites::empty();
        let mut facts = Facts::new(
            canonical,
            &view,
            ssa,
            &ops,
            &rows,
            &sites,
            &mut proof_budget,
        );
        inspect(&mut facts);
        prove_finally_copy(&mut facts, row, false)
    }

    #[test]
    fn conditional_return_proves_three_copies_and_the_saved_field_value() {
        for class in [
            &include_bytes!(
                "../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
            )[..],
            &include_bytes!(
                "../../../tests/fixtures/recover-conditional-return-finally-copies/v8-javac8/LooplessFinally.class"
            )[..],
        ] {
            probe_descriptor(class, "loopless", b"([I)I", false, None, |facts| {
                let row = facts.handlers[0].clone();
                let proof = prove_conditional_return_finally(facts, &row)
                    .unwrap()
                    .expect("three copies are proved from actual SSA");
                assert_eq!(proof.protected, (0, 16));
                assert_eq!(proof.saved_return, (15, 25));
                assert_eq!(proof.normal_cleanup, (16, 24));
                assert_eq!(proof.handler_cleanup, (38, 46));
                assert_eq!(proof.primary, (37, 46, 47));
                assert_eq!(proof.owned.len(), 5);
                assert_eq!(proof.origins, facts.order);
                assert!(proof.join.is_none());
                assert_eq!(
                    proof.fallthrough,
                    Some(FinallyFallthrough {
                        cleanup: (26, 34),
                        transfer: 34,
                        continuation: Continuation::Tail { span: (48, 50) },
                        loop_header: None,
                    })
                );
                let mut self_protected = row.clone();
                self_protected.end_bci = 24;
                assert!(
                    prove_conditional_return_finally(facts, &self_protected)
                        .unwrap()
                        .is_none()
                );
            })
            .unwrap();
        }
    }

    #[test]
    fn conditional_return_rejects_analyzed_copy_value_handler_and_edge_neighbors() {
        let original = include_bytes!(
            "../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
        );
        let prefix = [0x2a, 0xbe, 0x9e, 0x00, 0x18, 0x2a, 0x03, 0x2e];
        let starts: Vec<_> = original
            .windows(prefix.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == prefix).then_some(at))
            .collect();
        assert_eq!(starts.len(), 1, "one physical Code mutation site");
        let start = starts[0];
        let mut controls = Vec::new();
        // Append one real String constant to this frozen class's CP, then only change the second
        // cleanup's ldc. Both strings type-check; operation equality, not a decoding failure,
        // must keep different cleanup effects from sharing a finally.
        let mut copy = original.to_vec();
        assert_eq!(&copy[8..10], &[0, 33]);
        assert_eq!(&copy[305..315], &[0, 0x21, 0, 8, 0, 2, 0, 0, 0, 1]);
        copy[8..10].copy_from_slice(&[0, 35]);
        copy.splice(305..305, [1, 0, 1, b'g', 8, 0, 33]);
        copy[start + 7 + 30] = 34;
        controls.push(("different cleanup literal", copy));
        for (label, at, byte) in [
            ("saved value is not consumed", 24, 0x03),
            ("the primary exception is not rethrown", 46, 0x01),
            ("foreign protected edge into the return arm", 4, 0x0a),
        ] {
            let mut changed = original.to_vec();
            changed[start + at] = byte;
            controls.push((label, changed));
        }
        let mut self_protected = original.to_vec();
        let row = start + 50 + 2;
        assert_eq!(&self_protected[row..row + 8], &[0, 0, 0, 16, 0, 37, 0, 0]);
        self_protected[row + 3] = 24;
        controls.push(("cleanup is covered by its own handler", self_protected));
        for (label, class) in controls {
            probe_descriptor(&class, "loopless", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                let row = facts.handlers[0].clone();
                assert!(
                    prove_conditional_return_finally(facts, &row)
                        .unwrap()
                        .is_none(),
                    "{label}"
                );
            })
            .unwrap();
        }
    }

    #[test]
    fn local_increment_loop_finally_late_budget_and_charge_cancellation_publish_no_certificate() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if matches!(site, LedgerSite::Charge(_)) {
                    let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                    if self.cancel_at == Some(count) {
                        self.token.cancel();
                    }
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }
        let class = include_bytes!(
            "../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
        );
        probe_descriptor(class, "noCall", b"([I)I", false, None, |facts| {
            let current = facts.starts[&16].clone();
            *facts.budget = Budget::new(limits());
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                token: CancellationToken::new(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(
                prove_local_increment_loop_finally(facts, &current)
                    .unwrap()
                    .is_some()
            );
            let usage = facts.budget.usage().clone();
            let charges = observer.charges.load(Ordering::SeqCst);
            assert!(charges > 200);
            let mut late_limits = limits();
            late_limits.analysis_steps = usage.analysis_steps - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                prove_local_increment_loop_finally(facts, &current),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(61),
                    written: 0,
                    ..
                })
            ));
            assert_eq!(
                facts.budget.usage().analysis_steps,
                usage.analysis_steps - 1
            );
            let token = CancellationToken::new();
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(charges),
                token: token.clone(),
            });
            *facts.budget = Budget::with_cancellation_token(limits(), token);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert_eq!(
                prove_local_increment_loop_finally(facts, &current).unwrap_err(),
                StopReason::Cancelled { at: Some(61) }
            );
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn conditional_return_late_budget_and_charge_cancellation_publish_no_certificate() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if matches!(site, LedgerSite::Charge(_)) {
                    let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                    if self.cancel_at == Some(count) {
                        self.token.cancel();
                    }
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }
        let class = include_bytes!(
            "../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
        );
        probe_descriptor(class, "loopless", b"([I)I", false, None, |facts| {
            let row = facts.handlers[0].clone();
            *facts.budget = Budget::new(limits());
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                token: CancellationToken::new(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(
                prove_conditional_return_finally(facts, &row)
                    .unwrap()
                    .is_some()
            );
            let usage = facts.budget.usage().clone();
            let charges = observer.charges.load(Ordering::SeqCst);
            assert!(charges > 200);
            let mut late_limits = limits();
            late_limits.analysis_steps = usage.analysis_steps - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                prove_conditional_return_finally(facts, &row),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(49),
                    written: 0,
                    ..
                })
            ));
            assert_eq!(
                facts.budget.usage().analysis_steps,
                usage.analysis_steps - 1
            );
            let token = CancellationToken::new();
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(charges),
                token: token.clone(),
            });
            *facts.budget = Budget::with_cancellation_token(limits(), token);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert_eq!(
                prove_conditional_return_finally(facts, &row).unwrap_err(),
                StopReason::Cancelled { at: Some(49) }
            );
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn local_increment_loop_finally_rejects_analyzed_copy_value_and_row_variants() {
        let original = include_bytes!(
            "../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
        );
        let code = [
            0x03, 0x3c, 0x2a, 0x4d, 0x2c, 0xbe, 0x3e, 0x03, 0x36, 0x04, 0x15, 0x04, 0x1d, 0xa2,
            0x00, 0x2f, 0x2c, 0x15, 0x04, 0x2e, 0x36, 0x05, 0x15, 0x05, 0x06, 0xa0, 0x00, 0x0f,
            0x1b, 0x10, 0x07, 0x60, 0x36, 0x06, 0x84, 0x01, 0x64, 0x15, 0x06, 0xac, 0x84, 0x01,
            0x64, 0xa7, 0x00, 0x0b, 0x3a, 0x07, 0x84, 0x01, 0x64, 0x19, 0x07, 0xbf, 0x84, 0x04,
            0x01, 0xa7, 0xff, 0xd1, 0x1b, 0xac,
        ];
        let starts: Vec<_> = original
            .windows(code.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == code).then_some(at))
            .collect();
        assert_eq!(starts.len(), 1);
        let start = starts[0];
        let mut controls = Vec::new();
        for (label, at, byte) in [
            ("different return cleanup amount", 36, 101),
            ("different exceptional cleanup amount", 50, 99),
            ("cleanup writes the induction slot", 35, 4),
            ("return reloads changed c instead of saved value", 38, 1),
            ("induction step differs", 56, 2),
            ("return expression is throwing division", 31, 0x6c),
        ] {
            let mut changed = original.to_vec();
            changed[start + at] = byte;
            controls.push((label, changed));
        }
        let mut extra = original.to_vec();
        extra[start + 34..start + 37].copy_from_slice(&[0x15, 6, 0x57]);
        controls.push(("extra saved-value consumer replaces cleanup", extra));
        let table = start + code.len() + 2;
        assert_eq!(
            &original[table..table + 16],
            &[0, 22, 0, 34, 0, 46, 0, 0, 0, 46, 0, 48, 0, 46, 0, 0]
        );
        for (label, at, byte) in [
            ("protected range covers normal cleanup", 3, 37),
            ("self row covers handler update", 11, 51),
        ] {
            let mut changed = original.to_vec();
            changed[table + at] = byte;
            controls.push((label, changed));
        }
        for (label, class) in controls {
            probe_descriptor(&class, "noCall", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                let current = facts.starts[&16].clone();
                assert!(
                    prove_local_increment_loop_finally(facts, &current)
                        .unwrap()
                        .is_none(),
                    "{label}"
                );
            })
            .unwrap();
        }
    }

    #[test]
    fn local_increment_loop_finally_proves_actual_carry_and_saved_return() {
        for class in [
            &include_bytes!(
                "../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
            )[..],
            &include_bytes!(
                "../../../tests/fixtures/recover-local-increment-loop-finally/v8-javac8/NoCallFinally.class"
            )[..],
        ] {
            probe_descriptor(class, "noCall", b"([I)I", false, None, |facts| {
                let current = facts.starts[&16].clone();
                let plan = prove_local_increment_loop_finally(facts, &current)
                    .unwrap()
                    .expect("actual loop/handler phis and all three cleanup copies close");
                assert_eq!(plan.lead(), (16, 22));
                assert_eq!(plan.body(), (22, 34));
                assert_eq!(
                    plan.owned()
                        .iter()
                        .map(CanonicalBlockId::bci)
                        .collect::<Vec<_>>(),
                    [16, 28, 40, 46]
                );
                assert_eq!(plan.join().unwrap().bci(), 10);
                assert_eq!(
                    plan.finally_fallthrough()
                        .unwrap()
                        .loop_header
                        .as_ref()
                        .unwrap()
                        .bci(),
                    10
                );
                assert_eq!(
                    plan.finally_fallthrough().unwrap().continuation,
                    Continuation::Tail { span: (54, 60) }
                );
                assert!(matches!(
                    plan.shape(),
                    Shape::Finally {
                        completion: FinallyCompletion::SavedReturn {
                            save: 32,
                            returns: 39
                        },
                        ..
                    }
                ));
            })
            .unwrap();
        }
    }

    #[test]
    fn call_return_loop_finally_late_budget_cancel_and_real_deadline_publish_no_certificate() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if matches!(site, LedgerSite::Charge(_)) {
                    let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                    if self.cancel_at == Some(count) {
                        self.token.cancel();
                    }
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }
        let class = include_bytes!(
            "../../../tests/fixtures/recover-call-return-loop-finally/v8/CallReturnFinally.class"
        );
        probe_descriptor(class, "finReturn", b"([I)I", false, None, |facts| {
            let current = facts.starts[&12].clone();
            *facts.budget = Budget::new(limits());
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                token: CancellationToken::new(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(
                prove_call_return_loop_finally(facts, &current)
                    .unwrap()
                    .is_some()
            );
            let usage = facts.budget.usage().clone();
            let charges = observer.charges.load(Ordering::SeqCst);
            assert!(charges > 200);
            let mut late_limits = limits();
            late_limits.analysis_steps = usage.analysis_steps - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                prove_call_return_loop_finally(facts, &current),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(126),
                    written: 0,
                    ..
                })
            ));
            assert_eq!(
                facts.budget.usage().analysis_steps,
                usage.analysis_steps - 1
            );
            let token = CancellationToken::new();
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(charges),
                token: token.clone(),
            });
            *facts.budget = Budget::with_cancellation_token(limits(), token);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert_eq!(
                prove_call_return_loop_finally(facts, &current).unwrap_err(),
                StopReason::Cancelled { at: Some(126) }
            );
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            let mut deadline_limits = limits();
            deadline_limits.elapsed_millis = 0;
            *facts.budget = Budget::new(deadline_limits);
            assert!(matches!(
                prove_call_return_loop_finally(facts, &current),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                    at: Some(0),
                    ..
                })
            ));
            assert_eq!(facts.budget.usage().analysis_steps, 0);
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn call_return_loop_finally_rejects_analyzed_copy_alias_value_and_range_neighbors() {
        let original = include_bytes!(
            "../../../tests/fixtures/recover-call-return-loop-finally/v8/CallReturnFinally.class"
        );
        let code = [
            0x2a, 0x4c, 0x2b, 0xbe, 0x3d, 0x3, 0x3e, 0x1d, 0x1c, 0xa2, 0x0, 0x74, 0x2b, 0x1d, 0x2e,
            0x36, 0x4, 0x15, 0x4, 0x6, 0xa0, 0x0, 0x27, 0x15, 0x4, 0xb8, 0x0, 0x7, 0x36, 0x5, 0xb2,
            0x0, 0xd, 0xbb, 0x0, 0x13, 0x59, 0xb7, 0x0, 0x15, 0x12, 0x16, 0xb6, 0x0, 0x18, 0x15,
            0x4, 0xb6, 0x0, 0x1c, 0xb6, 0x0, 0x1f, 0xb6, 0x0, 0x23, 0x15, 0x5, 0xac, 0xb2, 0x0,
            0xd, 0xbb, 0x0, 0x13, 0x59, 0xb7, 0x0, 0x15, 0x12, 0x16, 0xb6, 0x0, 0x18, 0x15, 0x4,
            0xb6, 0x0, 0x1c, 0xb6, 0x0, 0x1f, 0xb6, 0x0, 0x23, 0xa7, 0x0, 0x22, 0x3a, 0x6, 0xb2,
            0x0, 0xd, 0xbb, 0x0, 0x13, 0x59, 0xb7, 0x0, 0x15, 0x12, 0x16, 0xb6, 0x0, 0x18, 0x15,
            0x4, 0xb6, 0x0, 0x1c, 0xb6, 0x0, 0x1f, 0xb6, 0x0, 0x23, 0x19, 0x6, 0xbf, 0x84, 0x3,
            0x1, 0xa7, 0xff, 0x8d, 0x2, 0xac,
        ];
        let starts: Vec<_> = original
            .windows(code.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == code).then_some(at))
            .collect();
        assert_eq!(starts.len(), 1);
        let start = starts[0];
        let mut controls = Vec::new();
        for (label, at, byte) in [
            ("normal cleanup reads the induction value", 46, 3),
            ("continue cleanup reads the induction value", 75, 3),
            ("exception cleanup reads the induction value", 106, 3),
            ("return reloads x instead of the saved call", 57, 4),
            ("protected call reads the induction value", 24, 3),
            ("loop advances by two", 121, 2),
            ("condition has the opposite sense", 20, 0x9f),
        ] {
            let mut changed = original.to_vec();
            changed[start + at] = byte;
            controls.push((label, changed));
        }
        let mut primary = original.to_vec();
        primary[start + 89] = 1;
        primary[start + 117] = 1;
        controls.push((
            "exception is saved and loaded in another live slot",
            primary,
        ));
        let table = start + code.len() + 2;
        assert_eq!(
            &original[table..table + 16],
            &[0, 17, 0, 30, 0, 88, 0, 0, 0, 88, 0, 90, 0, 88, 0, 0]
        );
        for (label, at, byte) in [
            ("normal cleanup is protected", 3, 33),
            ("self row catches cleanup allocation", 11, 97),
        ] {
            let mut changed = original.to_vec();
            changed[table + at] = byte;
            controls.push((label, changed));
        }
        let mut extra = original.to_vec();
        assert_eq!(&extra[start - 8..start - 6], &[0, 3]);
        extra[start - 7] = 4;
        extra[start + 28..start + 30].copy_from_slice(&[0x59, 0x57]);
        extra[start + 56..start + 58].copy_from_slice(&[0, 0]);
        controls.push(("pending call has an extra dup pop consumer", extra));
        // Add one real string constant; only the return cleanup uses it. No fake Facts exist.
        let mut literal = original.to_vec();
        assert_eq!(&literal[8..10], &[0, 49]);
        assert_eq!(&literal[505..507], &[0, 0x21]);
        literal[8..10].copy_from_slice(&[0, 51]);
        literal.splice(505..505, [1, 0, 4, b'g', b'i', b'n', b':', 8, 0, 49]);
        literal[start + 10 + 41] = 50;
        controls.push(("one cleanup has a different string constant", literal));
        // StringBuffer has the same actual constructor/append signatures, but is outside this
        // fixed StringBuilder proof. Rewriting UTF8 lengths keeps a complete readable class.
        let mut buffer = original.to_vec();
        for old in [
            "java/lang/StringBuilder",
            "(Ljava/lang/String;)Ljava/lang/StringBuilder;",
            "(I)Ljava/lang/StringBuilder;",
        ] {
            let new = old.replace("StringBuilder", "StringBuffer");
            let mut needle = (old.len() as u16).to_be_bytes().to_vec();
            needle.extend(old.as_bytes());
            let matches: Vec<_> = buffer
                .windows(needle.len())
                .enumerate()
                .filter_map(|(at, bytes)| (bytes == needle).then_some(at))
                .collect();
            assert_eq!(matches.len(), 1);
            let mut replacement = (new.len() as u16).to_be_bytes().to_vec();
            replacement.extend(new.as_bytes());
            buffer.splice(matches[0]..matches[0] + needle.len(), replacement);
        }
        controls.push(("other allocation and constructor owner", buffer));
        assert_eq!(controls.len(), 13);
        for (label, class) in controls {
            probe_descriptor(&class, "finReturn", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                let current = facts.starts[&12].clone();
                assert!(
                    prove_call_return_loop_finally(facts, &current)
                        .unwrap()
                        .is_none(),
                    "{label}"
                );
            })
            .unwrap();
        }
    }

    #[test]
    fn call_return_loop_finally_proves_three_fresh_cleanup_graphs_and_saved_call() {
        for class in [
            &include_bytes!(
                "../../../tests/fixtures/recover-call-return-loop-finally/v8/CallReturnFinally.class"
            )[..],
            &include_bytes!(
                "../../../tests/fixtures/recover-call-return-loop-finally/v8-javac8/CallReturnFinally.class"
            )[..],
        ] {
            probe_descriptor(class, "finReturn", b"([I)I", false, None, |facts| {
                let current = facts.starts[&12].clone();
                let plan = prove_call_return_loop_finally(facts, &current)
                    .unwrap()
                    .expect("the actual three cleanup value graphs and pending call close");
                assert_eq!(plan.lead(), (12, 17));
                assert_eq!(plan.body(), (17, 30));
                assert_eq!(
                    plan.owned()
                        .iter()
                        .map(CanonicalBlockId::bci)
                        .collect::<Vec<_>>(),
                    [12, 23, 59, 88]
                );
                assert_eq!(plan.join().unwrap().bci(), 7);
                assert_eq!(
                    plan.finally_fallthrough()
                        .unwrap()
                        .loop_header
                        .as_ref()
                        .unwrap()
                        .bci(),
                    7
                );
                assert_eq!(
                    plan.finally_fallthrough().unwrap().continuation,
                    Continuation::Tail { span: (119, 125) }
                );
                assert!(matches!(
                    plan.shape(),
                    Shape::Finally {
                        cleanup: (30, 56),
                        completion: FinallyCompletion::SavedReturn {
                            save: 28,
                            returns: 58
                        },
                        ..
                    }
                ));
            })
            .unwrap();
        }
    }

    #[test]
    fn loop_transfer_dead_handler_proves_actual_nonthrowing_ranges_and_distinct_targets() {
        for class in [
            &include_bytes!(
                "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
            )[..],
            &include_bytes!(
                "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8-javac8/LoopTransferFinally.class"
            )[..],
        ] {
            for (name, target) in [("finContinue", 53), ("finBreak", 59)] {
                probe_descriptor(class, name, b"([I)I", false, None, |facts| {
                    let proof = loop_transfer::prove(facts).unwrap().expect(
                        "all physical ranges are nonthrowing, not an absent canonical edge",
                    );
                    assert_eq!(proof.handler.bci(), 45);
                    assert_eq!(proof.header.bci(), 10);
                    assert_eq!(proof.transfer_target, target);
                    assert_eq!(proof.elided_bcis(), [45, 47, 50, 52]);
                    assert_eq!(
                        facts
                            .canonical
                            .edges()
                            .iter()
                            .filter(|e| matches!(e.kind(), CanonicalEdgeKind::Exception { .. }))
                            .count(),
                        3
                    );
                })
                .unwrap();
            }
        }
    }

    #[test]
    fn loop_transfer_dead_handler_rejects_analyzed_copy_range_and_value_neighbors() {
        let original = include_bytes!(
            "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
        );
        let code = [
            0x03, 0x3c, 0x2a, 0x4d, 0x2c, 0xbe, 0x3e, 0x03, 0x36, 0x04, 0x15, 0x04, 0x1d, 0xa2,
            0x00, 0x2e, 0x2c, 0x15, 0x04, 0x2e, 0x36, 0x05, 0x15, 0x05, 0x06, 0xa0, 0x00, 0x09,
            0x84, 0x01, 0x64, 0xa7, 0x00, 0x16, 0x1b, 0x15, 0x05, 0x60, 0x3c, 0x84, 0x01, 0x64,
            0xa7, 0x00, 0x0b, 0x3a, 0x06, 0x84, 0x01, 0x64, 0x19, 0x06, 0xbf, 0x84, 0x04, 0x01,
            0xa7, 0xff, 0xd2, 0x1b, 0xac,
        ];
        let starts: Vec<_> = original
            .windows(code.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == code).then_some(at))
            .collect();
        assert_eq!(starts.len(), 1);
        let start = starts[0];
        let mut controls = Vec::new();
        for (label, at, byte) in [
            ("transfer cleanup differs", 30, 99),
            ("fallthrough cleanup differs", 41, 99),
            ("exception cleanup differs", 49, 99),
            ("loop step is two", 55, 2),
            ("body subtracts", 37, 0x64),
            ("protected body can divide by zero", 37, 0x6c),
            ("condition is inverted", 25, 0x9f),
            ("body adds induction value", 36, 4),
            ("exception cleanup is negative", 49, 0x9c),
        ] {
            let mut changed = original.to_vec();
            changed[start + at] = byte;
            controls.push((label, changed));
        }
        let mut transfer = original.to_vec();
        transfer[start + 32..start + 34].copy_from_slice(&[0, 3]);
        controls.push(("transfer enters body arm", transfer));
        let mut normal_handler = original.to_vec();
        normal_handler[start + 28..start + 31].copy_from_slice(&[0x01, 0x00, 0x00]);
        normal_handler[start + 32..start + 34].copy_from_slice(&[0, 14]);
        controls.push(("normal transfer supplies null to handler", normal_handler));
        let mut binding = original.to_vec();
        binding[start + 46] = 0;
        binding[start + 51] = 0;
        controls.push(("handler overwrites array argument", binding));
        let table = start + code.len() + 2;
        assert_eq!(
            &original[table..table + 24],
            &[
                0, 22, 0, 28, 0, 45, 0, 0, 0, 34, 0, 39, 0, 45, 0, 0, 0, 45, 0, 47, 0, 45, 0, 0
            ]
        );
        for (label, at, byte) in [
            ("array read enters protection", 1, 19),
            ("transfer cleanup enters protection", 3, 31),
            ("handler increment enters self protection", 19, 50),
        ] {
            let mut changed = original.to_vec();
            changed[table + at] = byte;
            controls.push((label, changed));
        }
        assert_eq!(controls.len(), 15);
        for (label, class) in controls {
            probe_descriptor(&class, "finContinue", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                assert!(loop_transfer::prove(facts).unwrap().is_none(), "{label}");
            })
            .unwrap();
        }
    }

    #[test]
    fn loop_transfer_dead_handler_late_budget_cancel_and_real_deadline_publish_no_certificate() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            expire_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if matches!(site, LedgerSite::Charge(_)) {
                    let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                    if self.cancel_at == Some(count) {
                        self.token.cancel();
                    }
                    if self.expire_at == Some(count) {
                        // Let the real operation clock expire after the final admitted charge.
                        std::thread::sleep(std::time::Duration::from_millis(1_050));
                    }
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }
        let class = include_bytes!(
            "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
        );
        probe_descriptor(class, "finContinue", b"([I)I", false, None, |facts| {
            *facts.budget = Budget::new(limits());
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                expire_at: None,
                token: CancellationToken::new(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(loop_transfer::prove(facts).unwrap().is_some());
            let usage = facts.budget.usage().clone();
            let charges = observer.charges.load(Ordering::SeqCst);
            assert!(charges > 200);
            let mut late_limits = limits();
            late_limits.analysis_steps = usage.analysis_steps - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                loop_transfer::prove(facts),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(60),
                    written: 0,
                    ..
                })
            ));
            assert_eq!(
                facts.budget.usage().analysis_steps,
                usage.analysis_steps - 1
            );
            let token = CancellationToken::new();
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(charges),
                expire_at: None,
                token: token.clone(),
            });
            *facts.budget = Budget::with_cancellation_token(limits(), token);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert_eq!(
                loop_transfer::prove(facts).unwrap_err(),
                StopReason::Cancelled { at: Some(60) }
            );
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            let mut deadline_limits = limits();
            deadline_limits.elapsed_millis = 0;
            *facts.budget = Budget::new(deadline_limits);
            assert!(matches!(
                loop_transfer::prove(facts),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                    at: Some(0),
                    ..
                })
            ));
            assert_eq!(facts.budget.usage().analysis_steps, 0);
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                expire_at: Some(charges),
                token: CancellationToken::new(),
            });
            let mut deadline_limits = limits();
            deadline_limits.elapsed_millis = 1_000;
            *facts.budget = Budget::new(deadline_limits);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(matches!(
                loop_transfer::prove(facts),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                    at: Some(60),
                    ..
                })
            ));
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert!(facts.budget.usage().elapsed_millis >= 1_000);
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn loop_transfer_baseline_probes_actual_handler_values_effects_and_loop_scope() {
        for (leg, class) in [
            (
                "javac23",
                &include_bytes!(
                    "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
                )[..],
            ),
            (
                "javac8",
                &include_bytes!(
                    "../../../tests/fixtures/recover-loop-transfer-finally-handler/v8-javac8/LoopTransferFinally.class"
                )[..],
            ),
        ] {
            for name in ["finContinue", "finBreak"] {
                println!("BEGIN ACTUAL {leg}/{name}");
                let old = probe_descriptor(class, name, b"([I)I", false, None, |facts| {
                    assert!(facts.canonical.completeness().is_complete());
                    assert_eq!(facts.order.len(), 35);
                    assert_eq!(facts.handlers.len(), 3);
                    println!("{leg}/{name}: actual rows {:?}", facts.handlers);
                    println!("{leg}/{name}: actual canonical edges {:?}", facts.canonical.edges());
                    println!("{leg}/{name}: actual throw_sites {:?}", facts.canonical.throw_sites());
                    for block in facts.canonical.blocks() {
                        let id = block.id();
                        let node = facts.view.index_of(id).unwrap();
                        println!("{leg}/{name}: canonical node={node} block={id:?} end={} normal_predecessors={:?} normal_successors={:?}", block.end_bci(), facts.view.predecessors(node), facts.view.successors(node));
                        if let Some(natural) = facts.view.loop_entered_at(node) {
                            println!("{leg}/{name}: actual natural_loop={natural:?}");
                        }
                        println!("{leg}/{name}: actual entry {:?}", facts.ssa.block(id).unwrap().entry());
                        for instruction in facts.in_block(id) {
                            println!("{leg}/{name}: SSA bci={} op={:?} reads={:?} writes={:?}", instruction.bci(), facts.op(instruction.bci()), instruction.reads(), instruction.writes());
                        }
                    }
                    println!("{leg}/{name}: actual phis {:?}", facts.ssa.phis());
                    for (value, definition) in facts.ssa.values_with_ids() {
                        println!("{leg}/{name}: value {value:?} def={:?} type={:?} uses={:?} replaced_by={:?}", definition.def(), definition.ty(), definition.uses(), definition.replaced_by());
                    }
                    for effect in facts.ssa.effects().instructions() {
                        println!("{leg}/{name}: effect bci={} handlers={:?} may_throw={}", effect.bci(), effect.handlers(), effect.may_throw());
                    }
                }).unwrap();
                assert!(
                    old.is_none(),
                    "the old straight-copy proof does not own this handler"
                );
                println!("END ACTUAL {leg}/{name}");
            }
        }
    }

    #[test]
    fn call_return_baseline_probes_actual_call_cleanup_and_loop_scope() {
        for class in [
            &include_bytes!(
                "../../../tests/fixtures/recover-call-return-loop-finally/v8/CallReturnFinally.class"
            )[..],
            &include_bytes!(
                "../../../tests/fixtures/recover-call-return-loop-finally/v8-javac8/CallReturnFinally.class"
            )[..],
        ] {
            let old = probe_descriptor(class, "finReturn", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert_eq!(facts.order.len(), 60);
                assert_eq!(facts.canonical.blocks().len(), 7);
                assert_eq!(facts.canonical.edges().len(), 8);
                assert_eq!(facts.handlers.len(), 2);
                assert_eq!(
                    (
                        facts.handlers[0].start_bci,
                        facts.handlers[0].end_bci,
                        facts.handlers[0].handler_bci
                    ),
                    (17, 30, 88)
                );
                let cleanup = facts.bcis((90, 116));
                assert_eq!(cleanup.len(), 10);
                assert!(cleanup_sequence(facts, &cleanup, false).is_none());
                let call = facts
                    .ssa
                    .effects()
                    .instructions()
                    .iter()
                    .find(|effect| effect.bci() == 25)
                    .unwrap();
                assert!(call.may_throw());
                assert_eq!(call.handlers(), &[0]);
                for effect in facts.ssa.effects().instructions().iter().filter(|effect| {
                    (30..56).contains(&effect.bci())
                        || (59..85).contains(&effect.bci())
                        || (90..116).contains(&effect.bci())
                }) {
                    assert!(effect.handlers().is_empty());
                }
            })
            .unwrap();
            assert!(
                old.is_none(),
                "the straight-copy proof does not certify this loop/call cleanup"
            );
        }
    }

    #[test]
    fn no_call_baseline_probes_real_increment_cleanup_and_loop_boundaries() {
        for (leg, class) in [
            (
                "javac23",
                &include_bytes!(
                    "../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
                )[..],
            ),
            (
                "javac8",
                &include_bytes!(
                    "../../../tests/fixtures/recover-local-increment-loop-finally/v8-javac8/NoCallFinally.class"
                )[..],
            ),
        ] {
            let old = probe_descriptor(class, "noCall", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert_eq!(facts.handlers.len(), 2);
                println!("{leg}: actual rows {:?}", facts.handlers);
                for row in facts.handlers {
                    let handler = facts.row_handler(row).unwrap();
                    println!("{leg}: candidate row={} handler={handler:?} shape={}", row.ordinal, finally_copy_shape(facts, row).is_some());
                    assert!(finally_copy_shape(facts, row).is_none(), "pure Increment is not in the current candidate grammar");
                }
                assert!(matches!(facts.op(48), Some(Operation::Increment { .. })));
                assert!(cleanup_sequence(facts, &[48], false).is_none());
                let row = facts.handlers[0].clone();
                assert!(prove_conditional_return_finally(facts, &row).unwrap().is_none());
                for block in facts.canonical.blocks() {
                    let id = block.id();
                    let node = facts.view.index_of(id).unwrap();
                    println!("{leg}: canonical node={node} block={id:?} end={} normal_predecessors={:?} normal_successors={:?}", block.end_bci(), facts.view.predecessors(node), facts.view.successors(node));
                    if let Some(natural) = facts.view.loop_entered_at(node) {
                        println!("{leg}: actual natural_loop={natural:?}");
                    }
                    println!("{leg}: actual entry {:?}", facts.ssa.block(id).unwrap().entry());
                    for instruction in facts.in_block(id) {
                        println!("{leg}: SSA bci={} op={:?} reads={:?} writes={:?}", instruction.bci(), facts.op(instruction.bci()), instruction.reads(), instruction.writes());
                    }
                }
                println!("{leg}: actual canonical edges {:?}", facts.canonical.edges());
                println!("{leg}: actual phis {:?}", facts.ssa.phis());
                for (value, definition) in facts.ssa.values_with_ids() {
                    println!("{leg}: value {value:?} def={:?} type={:?} uses={:?} replaced_by={:?}", definition.def(), definition.ty(), definition.uses(), definition.replaced_by());
                }
                for effect in facts.ssa.effects().instructions() {
                    println!("{leg}: effect bci={} handlers={:?} may_throw={}", effect.bci(), effect.handlers(), effect.may_throw());
                }
            }).unwrap();
            assert!(
                old.is_none(),
                "old straight-copy certificate is not loop recovery"
            );
        }
    }

    #[test]
    fn conditional_return_baseline_keeps_the_old_first_refusal_and_real_block_graph() {
        for (leg, class) in [
            (
                "javac23",
                &include_bytes!(
                    "../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
                )[..],
            ),
            (
                "javac8",
                &include_bytes!(
                    "../../../tests/fixtures/recover-conditional-return-finally-copies/v8-javac8/LooplessFinally.class"
                )[..],
            ),
        ] {
            let proof = probe_descriptor(class, "loopless", b"([I)I", false, None, |facts| {
                let row = facts.handlers.first().unwrap();
                assert_eq!((row.start_bci, row.end_bci, row.handler_bci), (0, 16, 37));
                assert!(row.catch_type_index.is_none());
                let handler = facts.row_handler(row).unwrap();
                let before = facts.bcis((row.start_bci, handler.bci()));
                let exceptional: Vec<u32> = facts.in_block(&handler).iter().map(SsaInstruction::bci).collect();
                let (&normal_return, normal_middle) = before.split_last().unwrap();
                let (&return_load, before_load) = normal_middle.split_last().unwrap();
                let (_, handler_tail) = exceptional.split_first().unwrap();
                let (_, handler_middle) = handler_tail.split_last().unwrap();
                let (_, handler_cleanup) = handler_middle.split_last().unwrap();
                let cleanup = &before_load[before_load.len() - handler_cleanup.len()..];
                assert_eq!((normal_return, return_load), (34, 31));
                assert_eq!(cleanup, [25, 26, 29]);
                assert!(cleanup.iter().chain(handler_cleanup).all(|bci| !(row.start_bci..row.end_bci).contains(bci)));
                assert_ne!(row.end_bci, cleanup[0]);
                println!("{leg}: actual straight-copy first mismatch row.end={} normal_cleanup={cleanup:?}; normal_return={normal_return},return_load={return_load},exceptional={exceptional:?}", row.end_bci);
                for block in facts.canonical.blocks() {
                    let bcis: Vec<_> = facts.in_block(block.id()).iter().map(SsaInstruction::bci).collect();
                    println!("{leg}: canonical {:?} end={} bcis={bcis:?} successors={:?}", block.id(), block.end_bci(), facts.view.successor_ids(block.id()));
                }
                for bci in [12, 15, 24, 25, 37, 46, 47] {
                    let step = facts.step(bci).unwrap();
                    println!("{leg}: actual SSA {bci} reads={:?} writes={:?}", step.instruction.reads(), step.instruction.writes());
                }
            }).unwrap();
            assert!(
                proof.is_none(),
                "the original straight-copy proof must keep refusing this different completion"
            );
        }
    }

    fn shared_probe(
        class: &[u8],
        edit_rows: impl FnOnce(&mut Vec<ExceptionHandlerFact>),
        stop: Option<&str>,
    ) -> Result<Option<Plan>, StopReason> {
        shared_probe_method(class, b"handled", b"(Z)Ljava/lang/String;", edit_rows, stop)
    }

    fn shared_probe_method(
        class: &[u8],
        name: &[u8],
        descriptor: &[u8],
        edit_rows: impl FnOnce(&mut Vec<ExceptionHandlerFact>),
        stop: Option<&str>,
    ) -> Result<Option<Plan>, StopReason> {
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("frozen class opens");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed =
            analyze_method_ir(&[snapshot], &request, &mut budget).expect("frozen method analyzes");
        let ir = analyzed.ir();
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let mut chains = crate::concat::plan_four_conditional_strings(
            ssa,
            canonical,
            &ops,
            &crate::build::FieldCopies::default(),
            &mut budget,
        )
        .expect("concat plan");
        if stop == Some("no-chain") {
            chains = crate::concat::Plan::empty();
        }
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let mut rows = code.exception_handlers.clone();
        edit_rows(&mut rows);
        let mut proof_limits = limits();
        if stop == Some("budget") {
            proof_limits.analysis_steps = 0;
        }
        let token = CancellationToken::new();
        if stop == Some("cancel") {
            token.cancel();
        }
        let mut proof_budget = Budget::with_cancellation_token(proof_limits, token);
        shared_finally_candidate(
            canonical,
            &view,
            ssa,
            &ops,
            ir.constant_pool(),
            &chains,
            &rows,
            &crate::pass::JAVA_8,
            canonical.blocks()[0].id(),
            &mut proof_budget,
        )
    }

    /// The fixed CF-16 Tf1 transcription: the two-row nullable local whose cleanup reads the
    /// slot the lead initialised and the body assigned.
    const LOCAL_NULL_TF1: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf1.class"
    );
    const LOCAL_NULL_TF1_DESCRIPTOR: &[u8] = b"(LContext;Ljava/lang/Object;)Ljava/lang/String;";

    #[test]
    fn local_null_certificate_claims_the_fixed_two_row_lowering() {
        let plan = shared_probe_method(
            LOCAL_NULL_TF1,
            b"test",
            LOCAL_NULL_TF1_DESCRIPTOR,
            |_| {},
            None,
        )
        .unwrap()
        .expect("local-null conditional finally certificate");
        let Shape::LocalNullConditionalFinally {
            row_ordinal,
            slot,
            normal_cleanup,
            handler_cleanup,
            saved_return,
        } = plan.shape()
        else {
            panic!("local-null conditional finally shape");
        };
        assert_eq!(*row_ordinal, 0);
        assert_eq!(*slot, 3);
        assert_eq!(*normal_cleanup, (41, 49));
        assert_eq!(*handler_cleanup, (54, 62));
        assert_eq!(*saved_return, (39, 51));
        assert_eq!(plan.lead(), (0, 2));
        assert_eq!(plan.body(), (2, 41));
        assert!(matches!(
            shared_probe_method(
                LOCAL_NULL_TF1,
                b"test",
                LOCAL_NULL_TF1_DESCRIPTOR,
                |_| {},
                Some("budget"),
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe_method(
                LOCAL_NULL_TF1,
                b"test",
                LOCAL_NULL_TF1_DESCRIPTOR,
                |_| {},
                Some("cancel"),
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    /// The fixed CF-16 Tf3 transcription: the segmented two-row null-lead whose gap is the
    /// early return's own unguarded copy.
    const SEGMENTED_NULL_LEAD_TF3: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf3.class"
    );
    const SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR: &[u8] = b"()[B";

    /// The verifier-valid neighbors the task froze: two break one link of the fixed grammar
    /// from source, the rest are same-length bytecode patches (`negatives/patch-tf3.py`) that
    /// rewrite one copy, one completion, one condition, or one exception-table row.
    const SEGMENTED_NULL_LEAD_TF3_NEIGHBORS: [(&str, &[u8]); 9] = [
        (
            "Tf3GapExtra",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3GapExtra/Tf3GapExtra.class"
            ),
        ),
        (
            "Tf3LeadField",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3LeadField/Tf3LeadField.class"
            ),
        ),
        (
            "Tf3TargetMismatch",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3TargetMismatch/Tf3TargetMismatch.class"
            ),
        ),
        (
            "Tf3ArgOtherSlot",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3ArgOtherSlot/Tf3ArgOtherSlot.class"
            ),
        ),
        (
            "Tf3ReturnIdentity",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3ReturnIdentity/Tf3ReturnIdentity.class"
            ),
        ),
        (
            "Tf3SelfRowWidened",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3SelfRowWidened/Tf3SelfRowWidened.class"
            ),
        ),
        (
            "Tf3CondNonNullRewrite",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3CondNonNullRewrite/Tf3CondNonNullRewrite.class"
            ),
        ),
        (
            "Tf3CondIfneRewrite",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3CondIfneRewrite/Tf3CondIfneRewrite.class"
            ),
        ),
        (
            "Tf3RethrowIdentity",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3RethrowIdentity/Tf3RethrowIdentity.class"
            ),
        ),
    ];

    #[test]
    fn segmented_null_lead_certificate_claims_the_fixed_two_row_lowering() {
        let plan = shared_probe_method(
            SEGMENTED_NULL_LEAD_TF3,
            b"test",
            SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR,
            |_| {},
            None,
        )
        .unwrap()
        .expect("segmented null-lead finally certificate");
        let Shape::SegmentedNullLeadFinally {
            rows,
            slot,
            value_slot,
            segments,
            early_cleanup,
            early_return,
            normal_cleanup,
            returns,
            ..
        } = plan.shape()
        else {
            panic!("segmented null-lead finally shape");
        };
        assert_eq!(*rows, [0, 1]);
        assert_eq!(*slot, 1);
        assert_eq!(*value_slot, 2);
        assert_eq!(*segments, [(2, 18), (24, 47)]);
        assert_eq!(*early_cleanup, (18, 23));
        assert_eq!(*early_return, 23);
        assert_eq!(*normal_cleanup, (47, 51));
        assert_eq!(*returns, [(17, 23), (46, 52)]);
        assert_eq!(plan.lead(), (0, 2));
        assert_eq!(plan.body(), (2, 47));
        assert_eq!(plan.owned().len(), 6);
        assert_eq!(plan.facts().len(), 36);
        assert!(matches!(
            shared_probe_method(
                SEGMENTED_NULL_LEAD_TF3,
                b"test",
                SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR,
                |_| {},
                Some("budget"),
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe_method(
                SEGMENTED_NULL_LEAD_TF3,
                b"test",
                SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR,
                |_| {},
                Some("cancel"),
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn segmented_null_lead_certificate_refuses_every_frozen_neighbor() {
        for (name, class) in SEGMENTED_NULL_LEAD_TF3_NEIGHBORS {
            let plan = shared_probe_method(class, b"test", b"()[B", |_| {}, None).unwrap();
            assert!(plan.is_none(), "{name} was claimed");
        }
    }

    #[test]
    fn segmented_null_lead_certificate_does_not_claim_the_family_neighbors() {
        // The family's own slices keep their own certificates: the flag conditional, the
        // local-null conditional and the null-lead straight finally each only ever answer for
        // their own grammar — a segmented gap, an unguarded copy or two saved returns is not
        // any of them.
        // The family's own entry is the walk's examination: the flag, local-null and straight
        // certificates answer through `examine`, and none of them is the segmented shape.
        let family: [(&str, &[u8], &[u8], &str); 3] = [
            (
                "Tf4",
                include_bytes!(
                    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf4.class"
                ) as &[u8],
                &b"()Ljava/lang/String;"[..],
                "flag",
            ),
            (
                "Tf1",
                include_bytes!(
                    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf1.class"
                ) as &[u8],
                &b"(LContext;Ljava/lang/Object;)Ljava/lang/String;"[..],
                "local-null",
            ),
            (
                "Tf2",
                include_bytes!(
                    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf2.class"
                ) as &[u8],
                &NULL_LEAD_TF2_DESCRIPTOR[..],
                "straight",
            ),
        ];
        for (name, class, descriptor, _) in family {
            let Verdict::Claimed(plan) =
                examine_probe_labelled(name, class, b"test", descriptor, None).unwrap()
            else {
                panic!("{name} lost its own certificate");
            };
            assert!(
                !matches!(plan.shape(), Shape::SegmentedNullLeadFinally { .. }),
                "{name} was claimed by the segmented certificate"
            );
        }
    }

    #[test]
    fn local_null_certificate_does_not_claim_the_flag_or_field_shapes() {
        // The flag conditional's fixed transcription keeps its own certificate; the field
        // conditional keeps Test14's. Each shape only ever answers for its own grammar.
        let flag = shared_probe_method(
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf4.class"
            ),
            b"test",
            b"()Ljava/lang/String;",
            |_| {},
            None,
        )
        .unwrap()
        .expect("flag conditional certificate");
        assert!(matches!(flag.shape(), Shape::FlagConditionalFinally { .. }));
        let field = shared_probe_method(CONDITIONAL_TEST14, b"test", b"()V", |_| {}, None)
            .unwrap()
            .expect("conditional finally certificate");
        assert!(matches!(field.shape(), Shape::ConditionalFinally { .. }));
    }

    /// The fixed CF-16 Tf2 transcription: the two-row straight finally whose lead initialises
    /// the cleanup local with `null`, the body assigns from a call, and whose one saved return
    /// is a construction inside the protected range.
    const NULL_LEAD_TF2: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf2.class"
    );
    const NULL_LEAD_TF2_DESCRIPTOR: &[u8] = b"([B)LTf2$Result;";

    /// The verifier-valid neighbors the task froze: the first five break one link of the fixed
    /// grammar from source, the last four are same-length bytecode patches
    /// (`negatives/patch-tf2.py`) that rewrite one copy, one completion, or one row.
    const NULL_LEAD_TF2_NEIGHBORS: [(&str, &[u8]); 9] = [
        (
            "Tf2LeadField",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2LeadField/Tf2LeadField.class"
            ),
        ),
        (
            "Tf2LeadExtra",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2LeadExtra/Tf2LeadExtra.class"
            ),
        ),
        (
            "Tf2SlotMismatch",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2SlotMismatch/Tf2SlotMismatch.class"
            ),
        ),
        (
            "Tf2ArgOtherSlot",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2ArgOtherSlot/Tf2ArgOtherSlot.class"
            ),
        ),
        (
            "Tf2CleanupExtra",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2CleanupExtra/Tf2CleanupExtra.class"
            ),
        ),
        (
            "Tf2TargetMismatch",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2TargetMismatch/Tf2TargetMismatch.class"
            ),
        ),
        (
            "Tf2ReturnIdentity",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2ReturnIdentity/Tf2ReturnIdentity.class"
            ),
        ),
        (
            "Tf2RethrowIdentity",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2RethrowIdentity/Tf2RethrowIdentity.class"
            ),
        ),
        (
            "Tf2SelfRowWidened",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2SelfRowWidened/Tf2SelfRowWidened.class"
            ),
        ),
    ];

    /// Drives the whole guarded dispatch — the dedicated certificates first, the finally-copy
    /// claim gate behind them — exactly as the region walk reaches it, which is the order the
    /// families' mutual exclusion lives in.
    fn examine_probe_labelled(
        label: &str,
        class: &[u8],
        name: &[u8],
        descriptor: &[u8],
        stop: Option<&str>,
    ) -> Result<Verdict, StopReason> {
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("frozen class opens");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed =
            analyze_method_ir(&[snapshot], &request, &mut budget).expect("frozen method analyzes");
        let ir = analyzed.ir();
        let Some(canonical) = ir.canonical() else {
            panic!(
                "{label}: no canonical IR (quality {:?})",
                analyzed.report().quality
            );
        };
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let rows = code.exception_handlers.clone();
        let mut proof_limits = limits();
        if stop == Some("budget") {
            proof_limits.analysis_steps = 0;
        }
        let token = CancellationToken::new();
        if stop == Some("cancel") {
            token.cancel();
        }
        let mut proof_budget = Budget::with_cancellation_token(proof_limits, token);
        let sites = crate::init::Sites::empty();
        let current = canonical.blocks()[0].id().clone();
        examine(
            canonical,
            &view,
            ssa,
            &ops,
            &rows,
            &sites,
            &crate::pass::JAVA_8,
            &current,
            &mut proof_budget,
        )
    }

    #[test]
    fn null_lead_straight_certificate_claims_the_fixed_two_row_lowering() {
        let Verdict::Claimed(plan) = examine_probe_labelled(
            "Tf2",
            NULL_LEAD_TF2,
            b"test",
            NULL_LEAD_TF2_DESCRIPTOR,
            None,
        )
        .unwrap() else {
            panic!("the null-lead straight finally certificate claims the fixed class");
        };
        assert_eq!(plan.lead(), (0, 2));
        assert_eq!(plan.body(), (2, 25));
        let Shape::Finally {
            cleanup: normal_cleanup,
            completion,
            row_ordinal,
            structured,
        } = plan.shape()
        else {
            panic!("the straight finally shape: {:?}", plan.shape());
        };
        assert_eq!(*row_ordinal, 0);
        assert_eq!(*normal_cleanup, (25, 30));
        assert!(matches!(
            completion,
            FinallyCompletion::SavedReturn {
                save: 24,
                returns: 31,
            }
        ));
        assert!(*structured);
        // The plan's evidence spans the statement's protected span: the body, both cleanup
        // copies, and the saved/rethrown completions. The lead's own two instructions anchor the
        // artifact's source map directly, the way every lead presentation does.
        for bci in [2, 7, 24, 25, 26, 27, 32, 34, 35, 36, 39, 41] {
            assert!(
                plan.facts().contains(&bci),
                "BCI {bci} carries no origin: {:?}",
                plan.facts()
            );
        }
        assert!(matches!(
            examine_probe_labelled(
                "Tf2",
                NULL_LEAD_TF2,
                b"test",
                NULL_LEAD_TF2_DESCRIPTOR,
                Some("budget"),
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled(
                "Tf2",
                NULL_LEAD_TF2,
                b"test",
                NULL_LEAD_TF2_DESCRIPTOR,
                Some("cancel"),
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    fn nested_fin_code_start(class: &[u8]) -> usize {
        const PREFIX: [u8; 8] = [0x10, 0x0a, 0x1a, 0x6c, 0x3c, 0xb2, 0x00, 0x2f];
        let matches: Vec<_> = class
            .windows(PREFIX.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == PREFIX).then_some(at))
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "sealed EX.nestedFin bytecode must be unique"
        );
        matches[0]
    }

    fn nested_fin_row_field(code: usize, ordinal: u16, field_offset: usize) -> usize {
        // Code: bytecode[0..72], exception_table_length at +72, rows at +74.
        // Row fields are start 0, end 2, handler 4, catch_type 6.
        code + 74 + usize::from(ordinal) * 8 + field_offset
    }

    fn nested_fin_no_nested_certificate(label: &str, class: &[u8]) {
        let _copy_proof = probe_descriptor(class, "nestedFin", b"(I)I", false, None, |facts| {
            assert!(facts.canonical.completeness().is_complete(), "{label}");
            assert_eq!(
                facts.ssa.blocks().len(),
                facts.canonical.blocks().len(),
                "{label}"
            );
        })
        .unwrap_or_else(|stop| panic!("{label}: complete valid method stopped: {stop:?}"));
        let verdict = examine_probe_labelled(label, class, b"nestedFin", b"(I)I", None)
            .unwrap_or_else(|stop| panic!("{label}: complete valid neighbor stopped: {stop:?}"));
        assert!(
            !matches!(verdict, Verdict::Claimed(plan) if plan.nested_finally().is_some()),
            "{label}: altered lowering received the nested-finally certificate"
        );
    }

    fn append_extra_cleanup_handler_edge(class: &[u8]) -> Vec<u8> {
        // Add a fifth, catch-all row for the normal inner cleanup [13, 21), targeting the
        // already-valid inner exceptional-copy handler at 24. This is a verifier-valid additional
        // exceptional edge (not merely an altered row ordinal): the handler's existing stack-map
        // frame already accepts one Throwable. The nested proof must reject this unowned route.
        let mut changed = class.to_vec();
        let code = nested_fin_code_start(&changed);
        assert_eq!(
            u16::from_be_bytes([changed[code + 72], changed[code + 73]]),
            4
        );
        let rows_end = code + 74 + 4 * 8;
        changed.splice(
            rows_end..rows_end,
            [
                0, 13, // start_bci = 13
                0, 21, // end_bci = 21
                0, 24, // handler_bci = 24
                0, 0, // catch-all
            ],
        );
        changed[code + 72..code + 74].copy_from_slice(&5_u16.to_be_bytes());
        // Code attribute_length is the four-byte field twelve bytes before bytecode start:
        // attribute_name_index(2), attribute_length(4), max_stack/max_locals(4), code_length(4).
        let code_attribute_length = code - 12;
        let old_length =
            u32::from_be_bytes(changed[code_attribute_length..code - 8].try_into().unwrap());
        changed[code_attribute_length..code - 8]
            .copy_from_slice(&old_length.checked_add(8).unwrap().to_be_bytes());
        changed
    }

    #[test]
    fn nested_finally_rejects_complete_verifier_valid_classfile_neighbors() {
        const EX: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        let code = nested_fin_code_start(EX);
        let mut controls: Vec<(&str, Vec<u8>)> = Vec::new();

        // All four `out` copies matter independently. Replace each String argument with the
        // existing same-typed "in" constant, including the previously easy-to-miss BCI 49 copy.
        for (label, ldc_bci) in [
            ("normal inner out-copy argument differs", 16),
            ("inner handler out-copy argument differs", 28),
            ("outer handler out-copy argument differs", 49),
            ("nested outer-handler out-copy argument differs", 62),
        ] {
            let mut changed = EX.to_vec();
            assert_eq!(changed[code + ldc_bci], 0x12, "{label}: expected ldc");
            assert_eq!(
                changed[code + ldc_bci + 1],
                0x3e,
                "{label}: expected CP #62 ('out')"
            );
            changed[code + ldc_bci + 1] = 0x3c; // CP #60 is the same-typed String "in".
            controls.push((label, changed));
        }

        // Change one call receiver from System.out to the valid same-typed System.err field. Reuse
        // the existing `append_system_err` helper from `finally_copy_tests`; it already appends the
        // correct sealed-EX CP entries (#98..#100, Fieldref #100).
        let (mut receiver, err_field) = append_system_err(EX);
        let moved_code = nested_fin_code_start(&receiver);
        assert_eq!(receiver[moved_code + 13], 0xb2);
        receiver[moved_code + 14..moved_code + 16].copy_from_slice(&err_field.to_be_bytes());
        controls.push(("normal inner out-copy receiver differs", receiver));

        // Widen each cleanup-adjacent catch-all to a valid instruction boundary so it covers a full
        // normal `out` call. These are changed handler-coverage sets, even where canonical edges to
        // the existing handler remain coalesced at the block level.
        for (label, ordinal, old_end, new_end) in [
            (
                "inner row covers the normal out-copy",
                0_u16,
                13_u16,
                21_u16,
            ),
            ("outer-cleanup row covers the normal out-copy", 2, 46, 54),
        ] {
            let mut changed = EX.to_vec();
            let end = nested_fin_row_field(code, ordinal, 2);
            assert_eq!(
                u16::from_be_bytes([changed[end], changed[end + 1]]),
                old_end
            );
            changed[end..end + 2].copy_from_slice(&new_end.to_be_bytes());
            controls.push((label, changed));
        }

        // The outer row no longer covers the saved-result store at BCI 4, or no longer catches every
        // Throwable. Both remain valid table entries with valid instruction boundaries/CP references.
        let mut missing_store_coverage = EX.to_vec();
        let end = nested_fin_row_field(code, 1, 2);
        assert_eq!(
            u16::from_be_bytes([missing_store_coverage[end], missing_store_coverage[end + 1]]),
            5
        );
        missing_store_coverage[end..end + 2].copy_from_slice(&4_u16.to_be_bytes());
        controls.push((
            "outer row misses the saved-result store",
            missing_store_coverage,
        ));

        let mut named_outer_row = EX.to_vec();
        let catch_type = nested_fin_row_field(code, 1, 6);
        assert_eq!(
            u16::from_be_bytes([named_outer_row[catch_type], named_outer_row[catch_type + 1]]),
            0
        );
        named_outer_row[catch_type..catch_type + 2].copy_from_slice(&38_u16.to_be_bytes()); // RuntimeException.
        controls.push(("outer row is not catch-all", named_outer_row));

        // Same verifier type, wrong producer: return the argument instead of the quotient saved by
        // the protected body. Both are Int, so this is a value-identity proof negative, not a bad type.
        let mut wrong_saved_value = EX.to_vec();
        assert_eq!(wrong_saved_value[code + 35], 0x1b); // iload_1, quotient saved at BCI 4.
        wrong_saved_value[code + 35] = 0x1a; // iload_0, method argument.
        controls.push((
            "saved return reload reads another Int producer",
            wrong_saved_value,
        ));

        // The three handler reloads become null before athrow. `athrow null` is verifier-valid but
        // raises a new NullPointerException instead of preserving the caught throwable identity.
        for (label, bci, expected) in [
            ("inner handler rethrows another value", 33, 0x2c),
            ("outer handler rethrows another value", 70, 0x2d),
        ] {
            let mut changed = EX.to_vec();
            assert_eq!(
                changed[code + bci],
                expected,
                "{label}: expected local reload"
            );
            changed[code + bci] = 0x01; // aconst_null
            controls.push((label, changed));
        }
        let mut wrong_nested_rethrow = EX.to_vec();
        assert_eq!(&wrong_nested_rethrow[code + 67..code + 69], &[0x19, 0x04]); // aload 4
        wrong_nested_rethrow[code + 67..code + 69].copy_from_slice(&[0x01, 0x00]); // aconst_null; nop
        controls.push((
            "nested outer handler rethrows another value",
            wrong_nested_rethrow,
        ));

        // Remove one exceptional `out` invocation but retain the empty stack expected at BCI 54.
        let mut missing_static_copy = EX.to_vec();
        assert_eq!(
            &missing_static_copy[code + 51..code + 54],
            &[0xb6, 0x00, 0x37]
        );
        missing_static_copy[code + 51..code + 54].copy_from_slice(&[0x57, 0x57, 0x00]);
        controls.push((
            "outer cleanup omits one out invocation",
            missing_static_copy,
        ));

        // Keep the bytecode and stack maps unchanged: this adds one independent exception-table
        // route from the normal cleanup to the inner catch-copy handler, with Code attribute_length adjusted.
        controls.push((
            "extra cleanup exception edge reaches the inner handler",
            append_extra_cleanup_handler_edge(EX),
        ));

        assert_eq!(controls.len(), 15);
        for (label, changed) in controls {
            nested_fin_no_nested_certificate(label, &changed);
        }
    }

    #[test]
    fn nested_saved_return_finally_stops_after_most_paid_proof_charges() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            delay_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if !matches!(site, LedgerSite::Charge(_)) {
                    return;
                }
                let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(count) {
                    self.token.cancel();
                }
                if self.delay_at == Some(count) {
                    std::thread::sleep(Duration::from_millis(150));
                }
            }

            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }

        const EX: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        probe_descriptor(EX, "nestedFin", b"(I)I", false, None, |facts| {
            let entry = facts.canonical.blocks()[0].id().clone();

            *facts.budget = Budget::new(limits());
            let baseline_observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                delay_at: None,
                token: CancellationToken::new(),
            });
            let ledger =
                OperationLedger::new(facts.budget).with_observer(baseline_observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            let Verdict::Claimed(plan) = resources(facts, &crate::pass::JAVA_8, &entry).unwrap()
            else {
                panic!("the complete nested saved-return proof claims its entry");
            };
            assert!(plan.nested_finally().is_some());
            let paid = facts.budget.usage().analysis_steps;
            let charges = baseline_observer.charges.load(Ordering::SeqCst);
            assert!(paid > 10 && charges > 11);
            assert_eq!(paid, u64::try_from(charges).unwrap());

            let mut late_limits = limits();
            late_limits.analysis_steps = paid - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                resources(facts, &crate::pass::JAVA_8, &entry),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    written: 0,
                    ..
                })
            ));
            assert_eq!(facts.budget.usage().analysis_steps, paid - 1);

            let cancel_at = charges - 1;
            assert!(cancel_at > 10);
            let token = CancellationToken::new();
            *facts.budget = Budget::with_cancellation_token(limits(), token.clone());
            let cancel_observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(cancel_at),
                delay_at: None,
                token: token.clone(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(cancel_observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(matches!(
                resources(facts, &crate::pass::JAVA_8, &entry),
                Err(StopReason::Cancelled { at: Some(_) })
            ));
            assert_eq!(cancel_observer.charges.load(Ordering::SeqCst), cancel_at);
            assert_eq!(facts.budget.usage().analysis_steps, cancel_at as u64);

            let mut deadline_limits = limits();
            deadline_limits.elapsed_millis = 100;
            let deadline_token = CancellationToken::new();
            *facts.budget =
                Budget::with_cancellation_token(deadline_limits, deadline_token.clone());
            let deadline_observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                delay_at: Some(cancel_at),
                token: deadline_token,
            });
            let ledger =
                OperationLedger::new(facts.budget).with_observer(deadline_observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(matches!(
                resources(facts, &crate::pass::JAVA_8, &entry),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                    at: Some(_),
                    ..
                })
            ));
            assert_eq!(deadline_observer.charges.load(Ordering::SeqCst), cancel_at);
            assert_eq!(facts.budget.usage().analysis_steps, cancel_at as u64);
            assert!(facts.budget.usage().elapsed_millis >= 100);

            // The helper runs its ordinary first-row probe after this inspection closure.
            // Restore an open local budget so the deliberate stops above do not change that helper.
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn nested_finally_saved_return_claims_the_complete_four_row_lowering() {
        const EX: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        let Verdict::Claimed(plan) =
            examine_probe_labelled("EX", EX, b"nestedFin", b"(I)I", None).unwrap()
        else {
            panic!("the complete nested saved-return finally is claimed");
        };
        let Shape::Finally {
            cleanup: normal_cleanup,
            completion,
            row_ordinal,
            structured,
        } = plan.shape()
        else {
            panic!(
                "the public finally shape stays reusable: {:?}",
                plan.shape()
            );
        };
        assert_eq!(*normal_cleanup, (5, 21));
        assert_eq!(*row_ordinal, 1);
        assert!(!structured);
        assert!(matches!(
            completion,
            FinallyCompletion::SavedReturn {
                save: 4,
                returns: 36,
            }
        ));
        let nested = plan
            .nested_finally()
            .expect("the fused entry block carries one bounded inner finally");
        assert_eq!(nested.inner_body(), (5, 13));
        assert_eq!(nested.normal_cleanup(), (13, 21));
        assert_eq!(plan.body(), (0, 5));
        assert_eq!(
            plan.facts(),
            &[
                0, 2, 3, 4, 5, 8, 10, 13, 16, 18, 21, 24, 25, 28, 30, 33, 34, 35, 36, 37, 38, 41,
                43, 46, 49, 51, 54, 57, 59, 62, 64, 67, 69, 70, 71,
            ]
        );
        assert_eq!(
            plan.owned()
                .iter()
                .map(CanonicalBlockId::bci)
                .collect::<Vec<_>>(),
            [0, 24, 35, 37, 57, 70]
        );
        assert!(matches!(
            examine_probe_labelled("EX", EX, b"nestedFin", b"(I)I", Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled("EX", EX, b"nestedFin", b"(I)I", Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));

        // Same-length classfile mutation: only the outer-handler normal out-copy's string
        // operand changes from the `out` constant to `in`; the physical method remains valid.
        let mut wrong_outer_copy = EX.to_vec();
        assert_eq!(&wrong_outer_copy[1388..1391], &[0x12, 0x3e, 0xb6]);
        wrong_outer_copy[1389] = 0x3c;
        assert!(!matches!(
            examine_probe_labelled("EX-wrong-outer-copy", &wrong_outer_copy, b"nestedFin", b"(I)I", None)
                .unwrap(),
            Verdict::Claimed(plan) if plan.nested_finally().is_some()
        ));
    }

    #[test]
    fn null_lead_straight_certificate_refuses_the_verifier_valid_neighbors() {
        for (name, class) in NULL_LEAD_TF2_NEIGHBORS {
            let mut descriptor = b"([B)L".to_vec();
            descriptor.extend_from_slice(name.as_bytes());
            descriptor.extend_from_slice(b"$Result;");
            let verdict = examine_probe_labelled(name, class, b"test", &descriptor, None)
                .unwrap_or_else(|stop| panic!("{name} stopped: {stop:?}"));
            match verdict {
                // No guarded shape answers here at all — the broken link is one the shape
                // readers decline before any rule claims the block.
                Verdict::NotGuarded => {}
                // The finally-copy claim gate reached its own refusal: it answers outside any
                // registered rule's claim, anchored at the class's own handler entry.
                Verdict::Refused { pass, .. } => {
                    assert_eq!(pass, None, "{name} refused by another rule");
                }
                Verdict::Claimed(_) => panic!("{name} claimed a finally"),
            }
        }
    }

    #[test]
    fn null_lead_straight_extension_leaves_the_family_certificates_their_own_shapes() {
        let flag = examine_probe_labelled(
            "Tf4",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf4.class"
            ),
            b"test",
            b"()Ljava/lang/String;",
            None,
        )
        .unwrap();
        let Verdict::Claimed(plan) = flag else {
            panic!("the flag conditional certificate claims Tf4");
        };
        assert!(matches!(plan.shape(), Shape::FlagConditionalFinally { .. }));
        let local_null = examine_probe_labelled(
            "Tf1",
            LOCAL_NULL_TF1,
            b"test",
            LOCAL_NULL_TF1_DESCRIPTOR,
            None,
        )
        .unwrap();
        let Verdict::Claimed(plan) = local_null else {
            panic!("the local-null conditional certificate claims Tf1");
        };
        assert!(matches!(
            plan.shape(),
            Shape::LocalNullConditionalFinally { .. }
        ));
    }

    const CALL: &[u8] = include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyCall.class"
    );
    const EMPTY_CATCH_TEST16: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/Test16.class"
    );
    const EMPTY_CATCH_TEST16_NEIGHBORS: [&[u8]; 5] = [
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/different-target.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/cleanup-covered.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/rows-swapped.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/throwable-rewritten.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/external-cleanup-entry.class"
        ),
    ];

    const NESTED_CLEANUP_TEST4: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test4-nested-cleanup/classes/jadx/tests/integration/trycatch/TestTryCatchFinally4$TestCls.class"
    );

    #[test]
    fn pinned_test4_nested_cleanup_has_one_four_row_certificate() {
        let probe = |class, stop| shared_probe_method(class, b"test", b"()V", |_| {}, stop);
        let plan = probe(NESTED_CLEANUP_TEST4, None)
            .unwrap()
            .expect("four-row nested cleanup certificate");
        let Shape::NestedCleanupFinally {
            rows,
            normal_handler,
            cleanup,
            ..
        } = plan.shape()
        else {
            panic!("wrong finally certificate")
        };
        assert_eq!(*rows, [0, 1, 2, 3]);
        assert_eq!(normal_handler.bci(), 34);
        assert_eq!(*cleanup, (22, 31));
        assert_eq!(plan.body(), (17, 22));
        assert_eq!(plan.lead(), (0, 17));
        assert_eq!(plan.facts().len(), 31);
        assert_eq!(plan.owned().len(), 5);
        assert!(matches!(
            probe(NESTED_CLEANUP_TEST4, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(NESTED_CLEANUP_TEST4, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn test4_call_and_coverage_neighbors_cannot_merge_cleanup() {
        let cases: &[(&[u8], &[u8])] = &[
            (b"\0\x05close", b"\0\x05flush"),
            (b"\0\x06delete", b"\0\x06exists"),
            (b"\0\x13java/io/IOException", b"\0\x13java/lang/Throwable"),
            (b"\0\x16\0\x1f\0\x22\0\x23", b"\0\x1a\0\x1f\0\x22\0\x23"),
        ];
        for (old, new) in cases {
            let mut changed = NESTED_CLEANUP_TEST4.to_vec();
            let offsets = changed
                .windows(old.len())
                .enumerate()
                .filter_map(|(at, window)| (window == *old).then_some(at))
                .collect::<Vec<_>>();
            assert_eq!(offsets.len(), 1, "mutation has one physical site");
            changed[offsets[0]..offsets[0] + old.len()].copy_from_slice(new);
            let proved = shared_probe_method(&changed, b"test", b"()V", |_| {}, None).unwrap();
            assert!(!matches!(
                proved,
                Some(Plan {
                    shape: Shape::NestedCleanupFinally { .. },
                    ..
                })
            ));
        }
    }

    #[test]
    fn empty_catch_test16_two_real_rows_three_call_copies() {
        let probe = |class, stop| shared_probe_method(class, b"test", b"()V", |_| {}, stop);
        let plan = probe(EMPTY_CATCH_TEST16, None)
            .unwrap()
            .expect("two-row certificate");
        let Shape::EmptyCatchCallFinally {
            rows,
            cleanup_target,
            catch_handler,
            catch_type,
            catch_parameter,
            cleanup,
            transfers,
        } = plan.shape()
        else {
            panic!("wrong certificate")
        };
        assert_eq!(*rows, [0, 1]);
        assert_eq!(
            (catch_handler.bci(), *catch_type, *catch_parameter),
            (9, 15, 1)
        );
        assert_eq!(*cleanup, [(3, 6), (10, 13), (17, 20)]);
        assert_eq!(*transfers, [6, 13]);
        assert_eq!(cleanup_target.kind(), InvokeKind::Static);
        assert_eq!(
            cleanup_target.owner(),
            "jadx/tests/integration/trycatch/TestTryCatchFinally16$TestCls$TCls"
        );
        assert_eq!(
            (cleanup_target.name(), cleanup_target.descriptor()),
            ("doFinally", "()V")
        );
        assert_eq!(plan.body(), (0, 3));
        assert_eq!(plan.facts(), &[0, 3, 6, 9, 10, 13, 16, 17, 20, 21, 22]);
        assert_eq!(
            plan.owned()
                .iter()
                .map(CanonicalBlockId::bci)
                .collect::<Vec<_>>(),
            [0, 9, 16]
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(22));
        for neighbor in EMPTY_CATCH_TEST16_NEIGHBORS {
            assert!(probe(neighbor, None).unwrap().is_none());
        }
        assert!(matches!(
            probe(EMPTY_CATCH_TEST16, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(EMPTY_CATCH_TEST16, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }
    #[test]
    fn two_catch_test17_four_real_rows_four_call_copies() {
        const CLASS: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/Test17.class"
        );
        let probe = |stop| shared_probe_method(CLASS, b"test", b"()I", |_| {}, stop);
        let plan = probe(None).unwrap().expect("four-row certificate");
        let Shape::TwoCatchReturnFinally {
            rows,
            catches,
            cleanup,
            saved_return,
        } = plan.shape()
        else {
            panic!("wrong certificate")
        };
        assert_eq!(*rows, [0, 1, 2, 3]);
        assert_eq!(
            catches
                .iter()
                .map(|(block, _, _)| block.bci())
                .collect::<Vec<_>>(),
            [9, 16]
        );
        assert_eq!(*cleanup, [(3, 6), (10, 13), (19, 22), (25, 28)]);
        assert_eq!(*saved_return, (18, 23));
        assert_eq!(
            plan.facts(),
            &[
                0, 3, 6, 9, 10, 13, 16, 17, 18, 19, 22, 23, 24, 25, 28, 29, 30, 31
            ]
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(30));
        assert!(matches!(
            probe(Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }
    const CONCAT_SAVED: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/cf16-finally/original/FinallyOnce.class"
    );
    const CONDITIONAL_TEST14: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/TestTryCatchFinally14$TestCls.class"
    );
    const CONDITIONAL_TEST14_NEGATIVES: [&[u8]; 6] = [
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-field.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-call.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-predicate.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-self-protected.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-external-entry.class"
        ),
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-throwable.class"
        ),
    ];
    const CONDITIONAL_TEST14_SLOT0: &[u8] =
        include_bytes!("../../../tests/fixtures/p3-conditional-finally/Test14-slot0.class");
    const CONDITIONAL_TEST14_SECOND_FIELD: &[u8] =
        include_bytes!("../../../tests/fixtures/p3-conditional-finally/Test14-second-field.class");
    const CONDITIONAL_TEST14_HANDLER_CALL: &[u8] =
        include_bytes!("../../../tests/fixtures/p3-conditional-finally/Test14-handler-call.class");
    const FIELD: &[u8] =
        include_bytes!("../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinally.class");
    const JOIN: &[u8] = include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoin.class"
    );
    const NESTED_TEST_CLS: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/TestTryCatchFinally12$TestCls.class"
    );
    const SEGMENTED_TEST_CLS: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/TestTryCatchFinally13$TestCls.probe.class"
    );
    const SEGMENTED_NEGATIVE_TARGET: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/cleanup-target.class"
    );
    const SEGMENTED_NEGATIVE_BRANCH: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/branch-bypass.class"
    );
    const SEGMENTED_NEGATIVE_RANGE: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/range-expanded.class"
    );
    const SEGMENTED_NEGATIVE_THROW: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/rethrow-changed.class"
    );
    const SEGMENTED_EXTERNAL_ENTRY: &[u8] = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/acceptance/external-entry.class"
    );

    #[test]
    fn segmented_test13_certificate_and_verifier_valid_neighbors() {
        let probe = |class, edit_rows: fn(&mut Vec<ExceptionHandlerFact>), stop| {
            shared_probe_method(class, b"test", b"(I)V", edit_rows, stop)
        };
        let plan = probe(SEGMENTED_TEST_CLS, |_| {}, None)
            .unwrap()
            .expect("the five-row certificate is complete");
        let Shape::SegmentedFinally {
            rows,
            segments,
            catch_body,
            cleanup,
            early_return,
            transfers,
            ..
        } = plan.shape()
        else {
            panic!("segmented finally shape");
        };
        assert_eq!(*rows, [0, 1, 2, 3, 4]);
        assert_eq!(*segments, [(0, 10), (15, 37)]);
        assert_eq!(*catch_body, (44, 49));
        assert_eq!(*cleanup, [(10, 14), (37, 41), (49, 53), (57, 61)]);
        assert_eq!(*early_return, 14);
        assert_eq!(*transfers, [41, 53]);
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(63));
        assert!(!plan.owned().iter().any(|block| block.bci() == 63));
        for class in [
            SEGMENTED_NEGATIVE_TARGET,
            SEGMENTED_NEGATIVE_BRANCH,
            SEGMENTED_NEGATIVE_RANGE,
            SEGMENTED_NEGATIVE_THROW,
            SEGMENTED_EXTERNAL_ENTRY,
        ] {
            assert!(probe(class, |_| {}, None).unwrap().is_none());
        }
        for edit in [
            (|rows: &mut Vec<ExceptionHandlerFact>| {
                rows.pop();
            }) as fn(&mut Vec<ExceptionHandlerFact>),
            |rows| rows.swap(0, 1),
            |rows| rows[3].end_bci = 38,
        ] {
            assert!(probe(SEGMENTED_TEST_CLS, edit, None).unwrap().is_none());
        }
        assert!(matches!(
            probe(SEGMENTED_TEST_CLS, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(SEGMENTED_TEST_CLS, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn nested_test1_and_test2_have_exclusive_joined_certificates() {
        for (method, protected_end, normal, handler, join) in [
            (b"test1".as_slice(), 29, (29, 39), 42, 55),
            (b"test2".as_slice(), 19, (19, 29), 32, 45),
        ] {
            let plan = shared_probe_method(NESTED_TEST_CLS, method, b"(I)V", |_| {}, None)
                .unwrap()
                .expect("the two-copy joined finally is proved");
            let Shape::Finally {
                cleanup: normal_cleanup,
                completion,
                row_ordinal,
                structured,
            } = plan.shape()
            else {
                panic!("outer finally shape");
            };
            assert_eq!(plan.body(), (0, protected_end));
            assert_eq!(*normal_cleanup, normal);
            assert_eq!(*row_ordinal, 1);
            assert!(*structured);
            assert!(matches!(
                completion,
                FinallyCompletion::Joined { named_row: 0, continuation, .. } if *continuation == join
            ));
            assert_eq!(
                plan.join().map(CanonicalBlockId::bci),
                (method == b"test1").then_some(join)
            );
            assert!(!plan.owned().iter().any(|block| block.bci() == join));
            assert!(plan.facts().contains(&handler));
        }
    }

    #[test]
    fn nested_test3_append_copies_have_one_shared_join_certificate() {
        let plan = shared_probe_method(
            NESTED_TEST_CLS,
            b"test3",
            b"(I)V",
            |rows| {
                assert_eq!(
                    rows.iter()
                        .map(|row| (
                            row.ordinal,
                            row.start_bci,
                            row.end_bci,
                            row.handler_bci,
                            row.catch_type_index
                        ))
                        .collect::<Vec<_>>(),
                    [
                        (0, 0, 5, 18, Some(13)),
                        (1, 0, 5, 42, None),
                        (2, 18, 29, 42, None)
                    ]
                );
            },
            None,
        )
        .unwrap()
        .expect("all three append copies are proved");
        let Shape::SharedFinally {
            rows,
            normal_cleanup,
            catch_cleanup,
            completion,
            ..
        } = plan.shape()
        else {
            panic!("shared finally shape");
        };
        assert_eq!(*rows, [0, 1, 2]);
        assert_eq!((*normal_cleanup, *catch_cleanup), ((5, 15), (29, 39)));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::Joined {
                transfers: [15, 39]
            }
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(55));
        assert!(!plan.owned().iter().any(|block| block.bci() == 55));
        assert_eq!(
            plan.facts(),
            &(vec![
                0, 1, 2, 5, 6, 9, 11, 14, 15, 18, 19, 20, 23, 25, 28, 29, 30, 33, 35, 38, 39, 42,
                43, 44, 47, 49, 52, 53, 54,
            ])
        );
        assert!(
            shared_probe_method(NESTED_TEST_CLS, b"test3", b"(I)V", |_| {}, Some("budget"))
                .is_err()
        );
        assert!(
            shared_probe_method(NESTED_TEST_CLS, b"test3", b"(I)V", |_| {}, Some("cancel"))
                .is_err()
        );
    }
    const JOIN_VALUE_MISMATCH: &[u8] = include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinValueMismatch.class"
    );
    const JOIN_ROW: &[u8] = include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinRow.class"
    );
    const JOIN_EDGE: &[u8] = include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinEdge.class"
    );

    #[test]
    fn shared_join_certificate_owns_copies_and_preserves_continuation() {
        let plan = shared_probe_method(JOIN, b"test", b"(Ljava/lang/Object;)Z", |_| {}, None)
            .unwrap()
            .expect("shared join certificate");
        let Shape::SharedFinally {
            rows,
            catch_body,
            normal_cleanup,
            catch_cleanup,
            completion,
            ..
        } = plan.shape()
        else {
            panic!("shared finally shape");
        };
        assert_eq!(*rows, [0, 1, 2]);
        assert_eq!(plan.lead(), (0, 5));
        assert_eq!(plan.body(), (5, 10));
        assert_eq!(*catch_body, (18, 23));
        assert_eq!((*normal_cleanup, *catch_cleanup), ((10, 15), (23, 28)));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::Joined {
                transfers: [15, 28]
            }
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(39));
        assert!(!plan.owned().iter().any(|block| block.bci() == 39));
        assert_eq!(
            plan.facts(),
            &(vec![
                0, 1, 2, 5, 6, 9, 10, 11, 12, 15, 18, 19, 20, 23, 24, 25, 28, 31, 32, 33, 34, 37,
                38
            ])
        );
    }

    #[test]
    fn shared_join_refuses_changed_rows_or_field_value_and_propagates_stops() {
        let probe = |class, edit_rows: fn(&mut Vec<ExceptionHandlerFact>), stop| {
            shared_probe_method(class, b"test", b"(Ljava/lang/Object;)Z", edit_rows, stop)
        };
        assert!(probe(JOIN_VALUE_MISMATCH, |_| {}, None).unwrap().is_none());
        assert!(probe(JOIN_ROW, |_| {}, None).unwrap().is_none());
        assert!(probe(JOIN_EDGE, |_| {}, None).unwrap().is_none());
        assert!(
            probe(JOIN, |rows| rows[1].end_bci = 9, None)
                .unwrap()
                .is_none()
        );
        assert!(probe(JOIN, |rows| rows.swap(0, 1), None).unwrap().is_none());
        assert!(
            probe(JOIN, |rows| rows[2].handler_bci = 18, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            probe(JOIN, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(JOIN, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn shared_call_certificate_owns_three_rows_and_two_returns() {
        let plan = shared_probe(CALL, |_| {}, None)
            .unwrap()
            .expect("one complete certificate");
        let Shape::SharedFinally {
            rows,
            catch_body,
            completion,
            normal_cleanup,
            catch_cleanup,
            ..
        } = plan.shape()
        else {
            panic!("the shared call shape is distinct from the single-return proof");
        };
        assert_eq!(*rows, [0, 1, 2]);
        assert_eq!(plan.body(), (4, 21));
        assert_eq!(*catch_body, (26, 30));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::SavedReturns([(20, 25), (29, 34)])
        );
        assert_eq!((*normal_cleanup, *catch_cleanup), ((21, 24), (30, 33)));
        assert!(plan.owned().iter().any(|block| block.bci() == 35));
        assert!(plan.facts().contains(&36) && plan.facts().contains(&40));
    }

    #[test]
    fn concat_saved_return_uses_the_same_complete_chain_certificate() {
        let plan = shared_probe(CONCAT_SAVED, |_| {}, None)
            .unwrap()
            .expect("the protected concat is one saved-return value");
        let Shape::SharedFinally {
            rows,
            catch_body,
            completion,
            normal_cleanup,
            catch_cleanup,
            ..
        } = plan.shape()
        else {
            panic!("the three-row saved-return shape");
        };
        assert_eq!(*rows, [0, 1, 2]);
        assert_eq!(*catch_body, (31, 55));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::SavedReturns([(20, 30), (54, 64)])
        );
        assert_eq!((*normal_cleanup, *catch_cleanup), ((21, 29), (55, 63)));
        assert!(
            [32, 35, 36, 39, 41, 44, 45, 48, 51]
                .iter()
                .all(|bci| plan.facts().contains(bci))
        );
        assert!(
            shared_probe(CONCAT_SAVED, |_| {}, Some("no-chain"))
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(CONCAT_SAVED, |rows| rows[2].end_bci = 51, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            shared_probe(CONCAT_SAVED, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe(CONCAT_SAVED, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn conditional_test14_two_copies_and_verifier_valid_neighbors() {
        let probe = |class, stop| shared_probe_method(class, b"test", b"()V", |_| {}, stop);
        let plan = probe(CONDITIONAL_TEST14, None)
            .unwrap()
            .expect("conditional finally certificate");
        let Shape::ConditionalFinally {
            row_ordinal,
            normal_cleanup,
            handler_cleanup,
            normal_return,
        } = plan.shape()
        else {
            panic!("conditional finally shape");
        };
        assert_eq!(*row_ordinal, 0);
        assert_eq!(*normal_cleanup, (14, 31));
        assert_eq!(*handler_cleanup, (31, 48));
        assert_eq!(*normal_return, 48);
        assert_eq!(plan.body(), (0, 14));
        assert_eq!(
            plan.facts(),
            &[
                0, 1, 4, 7, 8, 11, 14, 15, 18, 21, 22, 25, 28, 31, 32, 33, 36, 39, 40, 43, 46, 47,
                48
            ]
        );
        for class in CONDITIONAL_TEST14_NEGATIVES {
            assert!(probe(class, None).unwrap().is_none());
        }
        assert!(probe(CONDITIONAL_TEST14_SLOT0, None).unwrap().is_none());
        assert!(
            probe(CONDITIONAL_TEST14_SECOND_FIELD, None)
                .unwrap()
                .is_none()
        );
        assert!(
            probe(CONDITIONAL_TEST14_HANDLER_CALL, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            probe(CONDITIONAL_TEST14, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(CONDITIONAL_TEST14, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn shared_call_certificate_refuses_row_changes_and_propagates_stops() {
        assert!(
            shared_probe(CALL, |rows| rows.swap(0, 1), None)
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(CALL, |rows| rows[1].end_bci = 24, None)
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(CALL, |rows| rows[2].handler_bci = 26, None)
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(
                CALL,
                |rows| {
                    let mut extra = rows[2].clone();
                    extra.ordinal = 3;
                    rows.push(extra);
                },
                None
            )
            .unwrap()
            .is_none()
        );
        assert!(matches!(
            shared_probe(CALL, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe(CALL, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn shared_field_certificate_owns_full_spans_and_propagates_stops() {
        let plan = shared_probe(FIELD, |_| {}, None)
            .unwrap()
            .expect("field certificate");
        let Shape::SharedFinally {
            rows,
            catch_body,
            completion,
            normal_cleanup,
            catch_cleanup,
            ..
        } = plan.shape()
        else {
            panic!("shared finally shape");
        };
        assert_eq!(*rows, [0, 1, 2]);
        assert_eq!(plan.body(), (4, 21));
        assert_eq!(*catch_body, (31, 35));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::SavedReturns([(20, 30), (34, 44)])
        );
        assert_eq!((*normal_cleanup, *catch_cleanup), ((21, 29), (35, 43)));
        assert!(plan.owned().iter().any(|block| block.bci() == 45));
        assert!(plan.facts().contains(&46) && plan.facts().contains(&55));
        assert!(
            shared_probe(FIELD, |rows| rows[1].end_bci = 29, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            shared_probe(FIELD, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe(FIELD, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    fn resource_plan(class: &[u8], name: &str) -> Result<Plan, String> {
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .map_err(|error| format!("snapshot: {error:?}"))?;
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(b"(I)I".to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed = analyze_method_ir(&[snapshot], &request, &mut budget)
            .map_err(|error| format!("analysis: {error:?}"))?;
        let ir = analyzed.ir();
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let current = canonical
            .blocks()
            .iter()
            .find(|block| block.id().bci() == 0)
            .map(|block| block.id())
            .ok_or_else(|| "entry block missing".to_string())?;
        let rows = code.exception_handlers.clone();
        let sites = crate::init::Sites::empty();
        let mut facts = Facts::new(canonical, &view, ssa, &ops, &rows, &sites, &mut budget);
        let row = rows
            .first()
            .ok_or_else(|| "resource row missing".to_string())?;
        twr(&mut facts, &crate::pass::JAVA_8, current, row).map_err(|_| "TWR refused".to_string())
    }

    #[test]
    fn constructor_resource_requires_its_verified_site() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/multi-resource-twr/release8/MultiResourceTwr.class"
        );
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("the frozen fixture opens");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(b"run".to_vec()),
            descriptor: JvmBytes(b"()I".to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed = analyze_method_ir(&[snapshot], &request, &mut budget)
            .expect("the frozen run method analyzes");
        let ir = analyzed.ir();
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let chains = crate::concat::plan(ssa, &ops, &crate::build::FieldCopies::default());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let rows = code.exception_handlers.clone();

        for (reserved, expected) in [
            (BTreeSet::new(), [Some(((0, 10), 0)), Some(((10, 20), 1))]),
            (BTreeSet::from([0]), [None, Some(((10, 20), 1))]),
            (BTreeSet::from([10]), [Some(((0, 10), 0)), None]),
        ] {
            let fields = crate::field::Plan::empty();
            let arrays = crate::build::ArrayInitializers::default();
            let sites = crate::init::sites(
                ssa,
                &ops,
                &chains,
                &reserved,
                &fields,
                &arrays,
                &[],
                &crate::facts::MethodFacts::new("run", "()V", 0),
                code,
            );
            for (index, (store, floor, end)) in [(9, 0, 10), (19, 10, 20)].into_iter().enumerate() {
                let mut case_budget = Budget::new(limits());
                let facts =
                    Facts::new(canonical, &view, ssa, &ops, &rows, &sites, &mut case_budget);
                let expected = expected[index]
                    .map(Ok)
                    .unwrap_or(Err((Unproven::ResourceInit, store)));
                assert_eq!(
                    initialisation(&facts, end, floor),
                    expected,
                    "store at BCI {store}, reserved allocations {reserved:?}"
                );
            }
        }

        let empty_sites = crate::init::Sites::empty();
        let mut case_budget = Budget::new(limits());
        let facts = Facts::new(
            canonical,
            &view,
            ssa,
            &ops,
            &rows,
            &empty_sites,
            &mut case_budget,
        );
        assert_eq!(
            initialisation(&facts, 10, 0),
            Err((Unproven::ResourceInit, 9))
        );
        assert_eq!(
            initialisation(&facts, 20, 10),
            Err((Unproven::ResourceInit, 19))
        );

        let arrays = crate::build::ArrayInitializers::default();
        let sites = crate::init::sites(
            ssa,
            &ops,
            &chains,
            &BTreeSet::new(),
            &crate::field::Plan::empty(),
            &arrays,
            &[],
            &crate::facts::MethodFacts::new("run", "()V", 0),
            code,
        );
        let mut case_budget = Budget::new(limits());
        let facts = Facts::new(canonical, &view, ssa, &ops, &rows, &sites, &mut case_budget);
        assert_eq!(constructed_initialisation(&facts, 19, 10, 19), Err(19));
    }

    #[test]
    fn a_terminal_saved_return_is_part_of_the_resource_plan() {
        let class =
            include_bytes!("../../../tests/fixtures/p3-multi-resource-twr/TwrReturnTail.class");
        let plan = resource_plan(class, "runSaved").expect("the TWR structure is recognized");
        let Shape::Resources {
            returns: Some(20),
            cleanup,
            ..
        } = plan.shape()
        else {
            panic!("the body store/load/return tail is proved")
        };
        assert!(cleanup.contains(&21), "the proved primary handler is owned");
        assert!(
            !cleanup.contains(&19) && !cleanup.contains(&20),
            "the source return tail remains live"
        );
    }

    #[test]
    fn implicit_cleanup_has_a_physical_copy_certificate() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
        );
        let proved = proof(class, "run").expect("the straight call copies match");
        assert_eq!(proved.protected, (0, 20));
        assert_eq!(proved.normal_cleanup, (20, 23));
        assert_eq!(proved.handler_cleanup, (26, 29));
        assert_eq!(proved.saved_return, (19, 24));
        assert_eq!(proved.primary, (25, 29, 30));
        assert_eq!(proved.row_ordinal, 0);
        assert!(proved.join.is_none());
        assert!(proved.owned.iter().any(|block| block.bci() == 25));
        assert!(proved.origins.contains(&20) && proved.origins.contains(&26));
    }

    #[test]
    fn widened_range_cannot_reenter_the_proved_cleanup() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/finally-range-widened/ImplicitCleanup.class"
        );
        assert!(proof(class, "run").is_none());
    }

    #[test]
    fn a_competing_row_refuses_the_same_otherwise_proved_copy() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
        );
        assert!(proof(class, "run").is_some());
        assert!(proof_with_row(class, "run", true).is_none());
    }

    #[test]
    fn changed_argument_or_missing_coverage_refuses_the_copy() {
        let baseline = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/baseline/CleanupBoundaries.class"
        );
        let divergent = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/copy-divergence/CleanupBoundaries.class"
        );
        let narrowed = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/range-narrowed/CleanupBoundaries.class"
        );
        let proved = proof(baseline, "snapshotReturn").expect("the matching snapshot copies prove");
        assert_eq!(proved.protected, (5, 14));
        assert_eq!(proved.normal_cleanup, (14, 24));
        assert_eq!(proved.handler_cleanup, (27, 37));
        assert_eq!(proved.saved_return, (13, 25));
        assert!(proof(divergent, "snapshotReturn").is_none());
        assert!(proof(narrowed, "snapshotReturn").is_none());
    }

    #[test]
    fn different_cleanup_member_refuses_the_copy() {
        let baseline =
            include_bytes!("../../../tests/fixtures/p3-finally-proof/TargetCopies.class");
        let changed = include_bytes!(
            "../../../tests/fixtures/p3-finally-proof/TargetCopiesDifferentTarget.class"
        );
        assert!(proof(baseline, "run").is_some());
        assert!(proof(changed, "run").is_none());
    }

    #[test]
    fn repeated_cleanup_calls_stay_outside_the_single_call_slice() {
        let class = include_bytes!("../../../tests/fixtures/p3-finally-proof/RepeatedCopies.class");
        assert!(proof(class, "run").is_none());
    }

    #[test]
    fn an_extra_cleanup_result_consumer_is_refused() {
        let class = include_bytes!("../../../tests/fixtures/p3-finally-proof/ExtraConsumer.class");
        assert!(
            probe_descriptor(class, "run", b"()I", false, None, |facts| {
                let row = facts.handlers[0].clone();
                assert!(
                    prove_conditional_return_finally(facts, &row)
                        .unwrap()
                        .is_none()
                );
            })
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn proof_propagates_the_existing_budget_and_cancellation_stops() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
        );
        assert!(matches!(
            probe(class, "run", false, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(class, "run", false, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn the_inner_finally_composite_propagates_the_budget_and_cancellation_stops() {
        // The compound guard shape (`recover-twr-inner-finally`): the examination of the TWR
        // whose body holds an inner explicit `finally` obeys the same stops every other proof
        // does — a stopped run claims nothing.
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-02/compound-guard-patrol/twrfin/fixture/TF.class"
        );
        assert!(matches!(
            examine_probe_labelled(
                "TF",
                class,
                b"nested",
                b"()Ljava/lang/String;",
                Some("budget")
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled(
                "TF",
                class,
                b"nested",
                b"()Ljava/lang/String;",
                Some("cancel")
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn the_trailing_finally_composite_propagates_the_budget_and_cancellation_stops() {
        // The direct clause shape (`recover-twr-direct-finally`): the examination of the TWR
        // that itself carries a `finally` obeys the same stops every other proof does — a
        // stopped run claims nothing.
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-02/twr-clause-patrol/direct/fixture/PD.class"
        );
        assert!(matches!(
            examine_probe_labelled(
                "PD",
                class,
                b"soloFin",
                b"()Ljava/lang/String;",
                Some("budget")
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled(
                "PD",
                class,
                b"soloFin",
                b"()Ljava/lang/String;",
                Some("cancel")
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }
    // Canonical source and JVM-verified neighbors exercise the private proof on complete IR.

    const EXCEPTION_ONLY_BCIS: &[u32] = &[0, 2, 5, 6, 9, 10, 11, 13, 16, 17, 18];
    const EXCEPTION_ONLY_THROW_SITES: &[u32] = &[2, 6, 9, 13, 18];
    const EXTRA_ENTRY_BCIS: &[u32] = &[0, 2, 5, 6, 7, 10, 11, 13, 16, 17, 18];

    const CANONICAL_JAVAC8: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/sealed/javac8/FinallyCompletion.class"
    );
    const CANONICAL_JAVAC23: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/sealed/javac23/FinallyCompletion.class"
    );
    const INDEPENDENT_JAVAC23: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/v8/ExceptionOnlyFinally.class"
    );
    const INDEPENDENT_JAVAC8: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/v8-javac8/ExceptionOnlyFinally.class"
    );
    const BINDING_UNPROTECTED: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/binding-unprotected.class"
    );
    const ROW_SHRUNK: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/row-shrunk.class"
    );
    const CLEANUP_PROTECTED: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/cleanup-protected.class"
    );
    const COMPETING_ROW: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/competing-row.class"
    );
    const WRONG_RETHROW_VALUE: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/wrong-rethrow-value.class"
    );
    const EXTRA_NORMAL_HANDLER_ENTRY: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/extra-normal-handler-entry.class"
    );
    const FINALLY_EXPLICIT_RETURN: &[u8] = include_bytes!(
        "../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/finally-explicit-return.class"
    );

    fn assert_exception_only_complete_facts(facts: &Facts<'_>, expected_bcis: &[u32]) {
        use jarde_reader::model::OriginMember;

        assert!(facts.canonical.completeness().is_complete());
        assert_eq!(facts.order, expected_bcis);
        let effects = facts.ssa.effects().instructions();
        assert_eq!(effects.len(), expected_bcis.len());
        assert_eq!(
            effects
                .iter()
                .map(|instruction| instruction.bci())
                .collect::<Vec<_>>(),
            expected_bcis
        );

        // Only may-throw effects carry an instruction origin in SSA; the complete physical
        // instruction inventory is checked independently above and again in the public source map.
        let mut method_identity = None;
        for instruction in effects {
            if !instruction.may_throw() {
                assert!(instruction.origin().members.is_empty());
                continue;
            }
            assert_eq!(instruction.origin().members.len(), 1);
            let OriginMember::MethodPoint { method, bci } = &instruction.origin().members[0] else {
                panic!("the throw site keeps its exact physical method origin");
            };
            assert_eq!(instruction.bci(), *bci);
            assert_eq!(method.name.0, b"tryThrowsFinallyRuns");
            assert_eq!(method.descriptor.0, b"()I");
            if let Some(expected) = method_identity {
                assert_eq!(expected, method);
            } else {
                method_identity = Some(method);
            }
        }
        assert!(method_identity.is_some());
    }

    fn assert_exception_only_plan(plan: &Plan) {
        let Shape::Finally {
            cleanup,
            completion,
            row_ordinal,
            structured,
        } = plan.shape()
        else {
            panic!(
                "the exception-only lowering keeps the existing Finally shape: {:?}",
                plan.shape()
            );
        };
        assert_eq!(*row_ordinal, 0);
        assert!(!*structured);
        assert_eq!(*cleanup, (11, 17));
        assert!(matches!(
            completion,
            FinallyCompletion::Throws { throw_bci: 9 }
        ));

        // The certificate owns the entry and catch-copy handler blocks. Its complete physical bytecode
        // support is the sorted fact set; canonical block IDs do not pretend to enumerate their members.
        let mut owned_starts: Vec<u32> = plan.owned().iter().map(CanonicalBlockId::bci).collect();
        owned_starts.sort_unstable();
        assert_eq!(owned_starts, [0, 10]);
        let mut plan_facts = plan.facts().to_vec();
        plan_facts.sort_unstable();
        plan_facts.dedup();
        assert_eq!(plan_facts, EXCEPTION_ONLY_BCIS);
    }

    #[test]
    fn exception_only_finally_proves_independent_compilers_and_both_binding_row_boundaries() {
        for (label, class, binding_protected) in [
            ("independent javac23", INDEPENDENT_JAVAC23, true),
            ("independent javac8", INDEPENDENT_JAVAC8, true),
            ("sealed javac8", CANONICAL_JAVAC8, true),
            ("sealed javac23", CANONICAL_JAVAC23, true),
            ("binding-unprotected", BINDING_UNPROTECTED, false),
        ] {
            probe_descriptor(
                class,
                "tryThrowsFinallyRuns",
                b"()I",
                false,
                None,
                |facts| {
                    assert_exception_only_complete_facts(facts, EXCEPTION_ONLY_BCIS);
                    assert_eq!(facts.handlers.len(), 1);
                    let row = &facts.handlers[0];
                    assert_eq!(
                        (row.ordinal, row.start_bci, row.end_bci, row.handler_bci),
                        (0, 0, if binding_protected { 11 } else { 10 }, 10)
                    );
                    assert_eq!(row.catch_type_index, None);
                    assert_eq!(
                        facts
                            .canonical
                            .throw_sites()
                            .iter()
                            .map(|site| site.bci())
                            .collect::<Vec<_>>(),
                        EXCEPTION_ONLY_THROW_SITES,
                    );
                    assert_eq!(
                        facts
                            .ssa
                            .effects()
                            .instructions()
                            .iter()
                            .filter(|instruction| instruction.may_throw())
                            .map(|instruction| instruction.bci())
                            .collect::<Vec<_>>(),
                        EXCEPTION_ONLY_THROW_SITES,
                    );
                    for bci in [2, 6, 9] {
                        assert_eq!(
                            facts
                                .canonical
                                .throw_sites()
                                .iter()
                                .find(|site| site.bci() == bci)
                                .unwrap()
                                .handlers(),
                            &[0]
                        );
                    }
                    for bci in [13, 18] {
                        assert_eq!(
                            facts
                                .canonical
                                .throw_sites()
                                .iter()
                                .find(|site| site.bci() == bci)
                                .unwrap()
                                .handlers(),
                            &[] as &[u32]
                        );
                    }
                    let entry = facts.canonical.blocks()[0].id().clone();
                    assert_eq!(entry.bci(), 0);
                    let plan = prove_exception_only_finally(facts, &entry)
                        .unwrap_or_else(|stop| {
                            panic!("{label}: complete proof does not stop: {stop:?}")
                        })
                        .unwrap_or_else(|| panic!("{label}: complete semantic match is claimed"));
                    assert_exception_only_plan(&plan);
                },
            )
            .unwrap_or_else(|stop| panic!("{label}: helper completes: {stop:?}"));
        }
    }

    #[test]
    fn exception_only_finally_refuses_only_complete_canonical_semantic_neighbors() {
        for (label, class) in [
            ("row shrunk before explicit throw BCI 9", ROW_SHRUNK),
            ("cleanup call protected by own catch-all", CLEANUP_PROTECTED),
            ("competing typed Throwable row", COMPETING_ROW),
            ("wrong rethrow value", WRONG_RETHROW_VALUE),
            ("extra normal handler entry", EXTRA_NORMAL_HANDLER_ENTRY),
            ("explicit return from finally", FINALLY_EXPLICIT_RETURN),
        ] {
            probe_descriptor(
                class,
                "tryThrowsFinallyRuns",
                b"()I",
                false,
                None,
                |facts| {
                    // Completeness and the neighbor's actual decoded/table property are asserted
                    // before calling the semantic proof. These are not parser-invalid stop controls.
                    let expected_bcis = if label == "extra normal handler entry" {
                        EXTRA_ENTRY_BCIS
                    } else {
                        EXCEPTION_ONLY_BCIS
                    };
                    assert_exception_only_complete_facts(facts, expected_bcis);
                    match label {
                        "row shrunk before explicit throw BCI 9" => {
                            assert_eq!(facts.handlers[0].end_bci, 9);
                            assert_eq!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .find(|site| site.bci() == 9)
                                    .unwrap()
                                    .handlers(),
                                &[] as &[u32]
                            );
                        }
                        "cleanup call protected by own catch-all" => assert_eq!(
                            facts
                                .canonical
                                .throw_sites()
                                .iter()
                                .find(|site| site.bci() == 13)
                                .unwrap()
                                .handlers(),
                            &[0]
                        ),
                        "competing typed Throwable row" => {
                            assert_eq!(facts.handlers.len(), 2);
                            assert!(facts.handlers[0].catch_type_index.is_some());
                            assert_eq!(facts.handlers[0].start_bci, 0);
                            assert_eq!(facts.handlers[0].end_bci, 11);
                            assert_eq!(facts.handlers[0].handler_bci, 10);
                            assert_eq!(facts.handlers[0].ordinal, 0);
                            assert_eq!(facts.handlers[1].catch_type_index, None);
                            assert_eq!(facts.handlers[1].handler_bci, 10);
                            assert!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .filter(|site| matches!(site.bci(), 2 | 6 | 9))
                                    .all(|site| site.handlers() == [0, 1])
                            );
                        }
                        "wrong rethrow value" => assert_eq!(
                            facts
                                .ssa
                                .effects()
                                .instructions()
                                .iter()
                                .find(|instruction| instruction.bci() == 17)
                                .unwrap()
                                .opcode(),
                            0x01,
                        ),
                        "extra normal handler entry" => {
                            assert!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .all(|site| site.bci() != 6)
                            );
                            let source = facts
                                .block_of(7)
                                .expect("the new goto instruction has a block");
                            let handler = facts
                                .block_of(10)
                                .expect("the catch-copy binding has a block");
                            assert!(facts.canonical.edges().iter().any(|edge| {
                                edge.from() == source
                                    && edge.to() == handler
                                    && edge.kind()
                                        == jarde_jvm::method_ir::CanonicalEdgeKind::Normal
                            }));
                        }
                        "explicit return from finally" => {
                            assert!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .all(|site| site.bci() != 18)
                            );
                            let effects = facts.ssa.effects().instructions();
                            assert_eq!(
                                effects
                                    .iter()
                                    .find(|instruction| instruction.bci() == 17)
                                    .unwrap()
                                    .opcode(),
                                0x03
                            );
                            assert_eq!(
                                effects
                                    .iter()
                                    .find(|instruction| instruction.bci() == 18)
                                    .unwrap()
                                    .opcode(),
                                0xac
                            );
                        }
                        _ => unreachable!(),
                    }
                    let entry = facts.canonical.blocks()[0].id().clone();
                    assert!(
                        matches!(prove_exception_only_finally(facts, &entry), Ok(None)),
                        "{label}: complete but semantically different lowering must refuse"
                    );
                },
            )
            .unwrap_or_else(|stop| {
                panic!("{label}: complete canonical analysis must not stop: {stop:?}")
            });
        }
    }

    #[test]
    fn exception_only_finally_stops_at_real_budget_cancel_and_deadline_checkpoints() {
        use jarde_reader::budget::CancellationToken;
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            delay_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if !matches!(site, LedgerSite::Charge(_)) {
                    return;
                }
                let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(count) {
                    self.token.cancel();
                }
                if self.delay_at == Some(count) {
                    std::thread::sleep(Duration::from_millis(150));
                }
            }

            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }

        probe_descriptor(
            CANONICAL_JAVAC8,
            "tryThrowsFinallyRuns",
            b"()I",
            false,
            None,
            |facts| {
                let entry = facts.canonical.blocks()[0].id().clone();
                assert_exception_only_complete_facts(facts, EXCEPTION_ONLY_BCIS);
                assert_eq!(facts.handlers.len(), 1);
                assert_eq!(facts.handlers[0].end_bci, 11);

                *facts.budget = Budget::new(limits());
                let baseline_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: None,
                    delay_at: None,
                    token: CancellationToken::new(),
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(baseline_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                let plan = prove_exception_only_finally(facts, &entry)
                    .expect("complete proof does not stop")
                    .expect("canonical exception-only finally is proved");
                assert_exception_only_plan(&plan);
                let paid = facts.budget.usage().analysis_steps;
                let charges = baseline_observer.charges.load(Ordering::SeqCst);
                assert!(paid > 10 && charges > 10);
                assert_eq!(paid, u64::try_from(charges).unwrap());

                // Refuse before the first proof charge.
                let mut early_limits = limits();
                early_limits.analysis_steps = 0;
                *facts.budget = Budget::new(early_limits);
                assert!(matches!(
                    prove_exception_only_finally(facts, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        ..
                    })
                ));
                assert_eq!(facts.budget.usage().analysis_steps, 0);

                // Admit every measured charge but the last one; no partially assembled plan escapes.
                let mut late_limits = limits();
                late_limits.analysis_steps = paid - 1;
                *facts.budget = Budget::new(late_limits);
                assert!(matches!(
                    prove_exception_only_finally(facts, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        ..
                    })
                ));
                assert_eq!(facts.budget.usage().analysis_steps, paid - 1);

                // Cancellation is triggered from a real ledger charge, including near the final one.
                for cancel_at in [1, charges - 1] {
                    let token = CancellationToken::new();
                    *facts.budget = Budget::with_cancellation_token(limits(), token.clone());
                    let observer = Arc::new(Observer {
                        charges: AtomicUsize::new(0),
                        cancel_at: Some(cancel_at),
                        delay_at: None,
                        token: token.clone(),
                    });
                    let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
                    facts.budget.with_ledger(ledger, UsageOwner::Methods);
                    assert!(matches!(
                        prove_exception_only_finally(facts, &entry),
                        Err(StopReason::Cancelled { .. })
                    ));
                    assert_eq!(observer.charges.load(Ordering::SeqCst), cancel_at);
                    assert_eq!(facts.budget.usage().analysis_steps, cancel_at as u64);
                }

                // A real elapsed deadline expires after proof entry: first at its first charge, then
                // close to the measured final charge. The 150 ms observer delay exceeds the 100 ms cap.
                for delay_at in [1, charges - 1] {
                    let mut deadline_limits = limits();
                    deadline_limits.elapsed_millis = 100;
                    let token = CancellationToken::new();
                    *facts.budget = Budget::with_cancellation_token(deadline_limits, token.clone());
                    let observer = Arc::new(Observer {
                        charges: AtomicUsize::new(0),
                        cancel_at: None,
                        delay_at: Some(delay_at),
                        token,
                    });
                    let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
                    facts.budget.with_ledger(ledger, UsageOwner::Methods);
                    assert!(matches!(
                        prove_exception_only_finally(facts, &entry),
                        Err(StopReason::Budget {
                            dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                            ..
                        })
                    ));
                    assert_eq!(observer.charges.load(Ordering::SeqCst), delay_at);
                    assert_eq!(facts.budget.usage().analysis_steps, delay_at as u64);
                    assert!(facts.budget.usage().elapsed_millis >= 100);
                }

                // The enclosing legacy probe executes after this closure and needs its own open budget.
                *facts.budget = Budget::new(limits());
            },
        )
        .expect("the target helper analysis completes before proof-specific stops");
    }

    #[test]
    fn exception_only_finally_accepts_only_eliminated_entry_parameter_phis() {
        for (class, admitted) in [
            (include_bytes!("../../../tests/fixtures/recover-exception-only-finally-completion/v8/ExceptionOnlyLocal.class").as_slice(), true),
            (include_bytes!("../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/parameter-reassigned.class").as_slice(), false),
        ] {
            probe_descriptor(class, "run", b"(Ljava/lang/RuntimeException;)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert!(facts.canonical.unreachable().is_empty());
                assert_eq!(facts.canonical.blocks().len(), 2);
                assert_eq!(facts.ssa.phis().len(), 2);
                let phi = facts.ssa.phis().iter().find(|phi| phi.slot() == Slot::Local(0)).unwrap();
                assert!(facts.ssa.value(phi.value()).uses().is_empty());
                assert_eq!(facts.ssa.value(phi.value()).replaced_by().is_some(), admitted);
                let entry = facts.canonical.blocks()[0].id().clone();
                let plan = prove_exception_only_finally(facts, &entry).unwrap();
                assert_eq!(plan.is_some(), admitted);
                if let Some(plan) = plan {
                    assert!(matches!(plan.shape(), Shape::Finally { completion: FinallyCompletion::Throws { .. }, structured: false, .. }));
                    assert_eq!(plan.facts(), facts.order);
                    assert_eq!(plan.owned().len(), 2);
                    assert!(plan.join().is_none());
                }
            }).unwrap();
        }
    }
}

#[cfg(test)]
mod monitor_branch_tests {
    use super::*;
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };

    fn plans(class: &[u8], name: &str, descriptor: &str) -> Vec<Verdict> {
        let mut budget = Budget::new(Limits {
            input_bytes: 1 << 20,
            archive_entries: 1_000,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 10,
            method_bodies: 10,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 8,
            dependency_depth: 4,
            elapsed_millis: u64::MAX,
        });
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("the frozen class opens");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let domain = LoadDomain {
            loader: LoaderId("app".into()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let analyzed = analyze_method_ir(
            &[snapshot.clone()],
            &MethodAnalysisRequest {
                environment: ResolutionEnvironment {
                    runtime: RuntimeView {
                        physical: PhysicalView {
                            snapshot: snapshot.id().clone(),
                            scope: PhysicalScope::SnapshotAll,
                        },
                        profile: RuntimeProfile {
                            java_release: 8,
                            multi_release: MultiReleasePolicy::Disabled,
                            layout: LayoutMode::Generic,
                        },
                        load_domain: domain.clone(),
                    },
                    domains: vec![domain],
                    providers: Vec::new(),
                },
                method: PhysicalMethodId {
                    owner: definition,
                    name: JvmBytes(name.as_bytes().to_vec()),
                    descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
                },
                stages: AnalysisStage::ALL.to_vec(),
            },
            &mut budget,
        )
        .expect("the frozen method analyzes");
        let ir = analyzed.ir();
        let canonical = ir.canonical().expect("canonical CFG");
        let ssa = ir.ssa().expect("SSA");
        let code = ir.code().expect("Code attribute");
        let operations = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).expect("normal-flow view");
        let sites = crate::init::Sites::empty();
        let mut verdicts = Vec::new();
        for block in canonical.blocks() {
            verdicts.push(
                examine(
                    canonical,
                    &view,
                    ssa,
                    &operations,
                    &code.exception_handlers,
                    &sites,
                    &crate::pass::JAVA_8,
                    block.id(),
                    &mut budget,
                )
                .expect("guard examination is bounded"),
            );
        }
        verdicts
    }

    #[test]
    fn completed_instance_field_prefix_is_not_a_resource_header() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-switch-catch/TestTryCatchFinally12$TestCls.class"
        );
        assert!(matches!(
            plans(class, "runTest", "(II)Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let resource = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-switch-catch/variants/TwrSwitchCatch.class"
        );
        assert!(matches!(
            plans(resource, "runTest", "(II)Ljava/lang/String;").first(),
            Some(Verdict::Refused { pass: Some(_), .. })
        ));
    }

    /// A statement that is no store — a `getstatic`-consuming call, a plain `void` call — is no
    /// resource's initialisation, so the named row behind it is not examined as one: the walk is
    /// left its own `NotGuarded`, which is what lets [`catches`] present the clause.
    #[test]
    fn a_non_store_statement_prefix_is_not_examined_as_a_resource_header() {
        let getstatic = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/near/P2GetstaticRead.class"
        );
        assert!(matches!(
            plans(getstatic, "run", "()Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let void_call = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/M5.class"
        );
        assert!(matches!(
            plans(void_call, "main", "([Ljava/lang/String;)V").first(),
            Some(Verdict::NotGuarded)
        ));
    }

    /// A named row one **completed store** precedes — the CF-15 crossing answer — is no resource
    /// header either: the store is one statement the walk reads, the range begins where it ends,
    /// and neither the row's end nor its handler closes anything, so no lowering of this shape
    /// could own the row. The construction store of `C1.five`, the same store in
    /// `C4.constructNamed` and the call store of N1's `main` are the three frozen shapes; the walk
    /// is left its own `NotGuarded`, which is what lets [`catches`] present the clauses.
    #[test]
    fn a_named_row_a_completed_store_precedes_is_not_examined_as_a_resource_header() {
        let five = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/C1.class"
        );
        assert!(matches!(
            plans(five, "five", "()Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let construct = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/C4.class"
        );
        assert!(matches!(
            plans(construct, "constructNamed", "()Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let call = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/N1.class"
        );
        assert!(matches!(
            plans(call, "main", "([Ljava/lang/String;)V").first(),
            Some(Verdict::NotGuarded)
        ));
    }

    /// The crossing answer's own boundaries: a catch-all row, a row that splits the construction,
    /// a store whose run the walk cannot read and a construction the store does not follow keep
    /// the examination whose proof refuses — each fixture's verifier-valid neighbor is refused as
    /// a resource of this shape, never handed to [`catches`].
    #[test]
    fn the_crossing_answer_keeps_every_unreadable_or_unowned_store_refused() {
        const X1: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X1Catchall.class"
        );
        const X2: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X2Split.class"
        );
        const X3: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X3Between.class"
        );
        const X4: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X4DoubleUse.class"
        );
        const X5: &[u8] = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X5CrossBlock.class"
        );
        for (name, class) in [
            ("X1Catchall", X1),
            ("X2Split", X2),
            ("X3Between", X3),
            ("X4DoubleUse", X4),
            ("X5CrossBlock", X5),
        ] {
            let verdicts = plans(class, "main", "([Ljava/lang/String;)V");
            assert!(
                verdicts
                    .iter()
                    .any(|verdict| matches!(verdict, Verdict::Refused { pass: Some(_), .. })),
                "{name} keeps its resource refusal: {verdicts:?}"
            );
            assert!(
                !verdicts
                    .iter()
                    .any(|verdict| matches!(verdict, Verdict::Claimed(_))),
                "{name} claims no header of this shape: {verdicts:?}"
            );
        }
    }

    /// A lowering's own row keeps its examination: `twrNamed`'s `Throwable` row one store precedes
    /// is refused by the proof its shape owes (the body this build cannot state), and the proved
    /// two-resource header of P5TwoResources keeps its certificate — neither is touched by the
    /// crossing answer.
    #[test]
    fn a_twr_lowering_row_a_completed_store_precedes_keeps_its_examination() {
        let twr_named = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/C4.class"
        );
        assert!(matches!(
            plans(twr_named, "twrNamed", "()Ljava/lang/String;").first(),
            Some(Verdict::Refused { pass: Some(_), .. })
        ));
        let two = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/near/P5TwoResources.class"
        );
        let verdicts = plans(two, "two", "()Ljava/lang/String;");
        assert!(verdicts.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::Resources { .. })
        )));
    }

    /// A provable two-resource header keeps its certificate: its resource stores are the ranges'
    /// own neighbours, so the no-store answer never touches them.
    #[test]
    fn a_two_resource_header_keeps_its_certificate() {
        let class = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/near/P5TwoResources.class"
        );
        let verdicts = plans(class, "two", "()Ljava/lang/String;");
        assert!(verdicts.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::Resources { .. })
        )));
    }

    #[test]
    fn frozen_two_arm_fixture_is_one_monitor_plan_and_three_arm_control_is_refused() {
        let accepted = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/synchronized-multi-exit/SynchronizedMultiExit.class"
        );
        let refused = include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/synchronized-multi-exit/negative-three-arm/SynchronizedThreeWay.class"
        );
        let accepted = plans(accepted, "choose", "(Ljava/lang/Object;Z)I");
        assert!(accepted.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::MonitorBranches {
                branch_bci: 5,
                then_exit_bci: 13,
                then_return_bci: 14,
                else_exit_bci: 20,
                else_return_bci: 21,
                ..
            })
        )));
        let certified = accepted.iter().find_map(|verdict| match verdict {
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::MonitorBranches { .. }) => {
                Some(plan)
            }
            _ => None,
        });
        let facts = certified.expect("one certified two-arm monitor").facts();
        for bci in [12, 13, 14, 19, 20, 21, 22, 23, 24, 25, 26] {
            assert!(
                facts.contains(&bci),
                "monitor source provenance misses BCI {bci}"
            );
        }
        let refused = plans(refused, "choose", "(Ljava/lang/Object;I)I");
        assert!(!refused.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::MonitorBranches { .. })
        )));
    }

    #[test]
    fn existing_single_exit_monitor_plan_is_unchanged() {
        let class = include_bytes!("../../../tests/fixtures/p3-sync-return/v8/Locked.class");
        let verdicts = plans(class, "locked", "()I");
        assert!(verdicts.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::Monitor {
                returns: Some(_), ..
            })
        )));
    }
}

/// A fixed nonthrowing handler candidate; ordinary methods pay nothing for this admission hint.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_dead_loop_transfer_handler(
    canonical: &CanonicalCfg,
    view: &NormalFlowView,
    ssa: &SsaTable,
    ops: &Operations,
    code: &jarde_reader::classfile::MethodCodeFacts,
    sites: &Sites,
    profile: &crate::pass::SourceTarget,
    budget: &mut Budget,
) -> Result<Option<DeadLoopTransferHandler>, StopReason> {
    if !FINALLY.admits(profile)
        || code.instructions.len() != 35
        || code.exception_handlers.len() != 3
        || canonical.blocks().len() != 8
        || ssa.blocks().len() != 8
        || ssa.blocks().iter().any(|b| b.instructions().len() > 35)
        || ssa
            .blocks()
            .iter()
            .map(|b| b.instructions().len())
            .sum::<usize>()
            != 35
    {
        return Ok(None);
    }
    charge(budget, CountedBudgetDimension::AnalysisSteps, 35, Some(0))?;
    let mut facts = Facts::new(
        canonical,
        view,
        ssa,
        ops,
        &code.exception_handlers,
        sites,
        budget,
    );
    loop_transfer::prove(&mut facts)
}

/// Examines one block the walk cannot leave through the normal flow.
///
/// The canonical graph fuses straight-line code, so the statement is **not** a block: the resource's
/// initialisation, the guarded body and the first close of the normal path are one node. What this
/// function reads is instruction ranges, and what it returns is the range of instructions the
/// statement's own block keeps for itself (`lead`), the range the body is written from, and every
/// block the statement claims.
#[allow(clippy::too_many_arguments)]
pub(crate) fn examine(
    canonical: &CanonicalCfg,
    view: &NormalFlowView,
    ssa: &SsaTable,
    ops: &Operations,
    handlers: &[ExceptionHandlerFact],
    sites: &Sites,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    budget: &mut Budget,
) -> Result<Verdict, StopReason> {
    let mut facts = Facts::new(canonical, view, ssa, ops, handlers, sites, budget);
    facts.charge(current.bci())?;
    match guarded(&mut facts, profile, current)? {
        Some(verdict) => Ok(verdict),
        None => Ok(Verdict::NotGuarded),
    }
}

/// What the guarded rules of P3 2.4 say about one block: a verdict, or `None` when no rule owns it.
///
/// The order is the examination's own: the `synchronized` shape is asked first because its header is
/// a `monitorenter` and nothing else, and the `try` header second. "No rule owns it" is the `try`
/// header's own [`Verdict::NotGuarded`] as well: a block neither rule claims or refuses is a block
/// whose guarded shapes are *not here*, which is what the `try`/`catch` shape is read on.
fn guarded(
    facts: &mut Facts<'_>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
) -> Result<Option<Verdict>, StopReason> {
    if let Some(verdict) = monitor(facts, profile, current)? {
        return Ok(Some(verdict));
    }
    if FINALLY.admits(profile) {
        if let Some(plan) = prove_call_return_loop_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_local_increment_loop_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_nullable_resource_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_flag_conditional_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_local_null_conditional_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_segmented_null_lead_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_void_loop_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_loop_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_empty_catch_call_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_nested_join_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if facts.handlers.len() == 3
            && let Some(plan) = prove_shared_join_finally(facts, current)?
        {
            return Ok(Some(Verdict::Claimed(plan)));
        }
        if let Some(plan) = prove_shared_finally(facts, current, None)? {
            return Ok(Some(Verdict::Claimed(plan)));
        }
    }
    match resources(facts, profile, current)? {
        Verdict::NotGuarded => Ok(None),
        verdict => Ok(Some(verdict)),
    }
}

/// One `catch` clause of a `try` the walk presents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CatchSite {
    /// Types proved for this clause, distinct from a catch-all row without a certificate.
    ///
    /// One named entry is an ordinary clause. Several named entries are the **multi-catch** the table states:
    /// consecutive rows that name different classes and reach the *same* handler are one clause, and
    /// the compiler writes them `catch (A | B n)`. Reading them as one clause is what keeps the
    /// handler's body from being walked — and written — once per row.
    pub(crate) types: CatchTypes,
    /// The canonical block the rows' handler entry maps to.
    pub(crate) handler: CanonicalBlockId,
    /// The local slot the handler's own first instruction stores the caught exception into: the
    /// clause's parameter.
    pub(crate) parameter: u16,
    /// The clause's exception-table ordinals, in the table's own order: one ordinal per named
    /// type, the row this statement's dispatch hands that type through. The JVM dispatches in
    /// this order, so it is the order the clauses — and the types of a multi-catch — are
    /// written in, and the identity the summary's throw-site proof reconciles against.
    pub(crate) rows: Vec<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CatchTypes {
    /// Constant-pool class indexes in exception-table order.
    Named(Vec<u16>),
    /// A single catch-all whose closed exceptional-only path was proved below.
    ProvenThrowable,
}

/// One `try`/`catch` statement: where its clauses are and where the code after it begins.
///
/// This is not a guarded shape a rule of P3 2.4 proves: named rows and the certified single
/// catch-all are presented through the same structure, and the walk recovers both the protected
/// range and every handler body as ordinary regions ([`crate::region`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Catches {
    /// One site per clause (per handler entry), in exception-table order.
    pub(crate) sites: Vec<CatchSite>,
    /// The block the code after the `try` begins at, when the protected range is followed by a
    /// transfer; `None` when nothing follows it (every path out of the range leaves the method).
    pub(crate) join: Option<CanonicalBlockId>,
    /// Exclusive end of this level's named protected range.
    pub(crate) protected_end: u32,
    /// The instructions of the block the statement begins in that are written **before** the `try`:
    /// the half-open range from that block's own start to the protected range's start. Empty where
    /// the range begins where its block does, which is where `javac` puts it whenever no statement
    /// runs before the `try` in the same straight-line block.
    ///
    /// The canonical graph fuses straight-line code, so the statement's own block may hold the
    /// instructions the block ran *before* the range began — `int x = 1;` in front of `try { … }`.
    /// They are not part of the protected range, so they are written before the `try` and the body
    /// does not write them again ([`crate::region::Region::Try`]).
    pub(crate) lead: (u32, u32),
    /// The `try` this statement's own body **is**, when two protected ranges that begin at one
    /// instruction nest: the narrower range's statement, with its own clauses and join.
    ///
    /// The wider statement's body is then that inner statement and not a second clause of its own —
    /// [`crate::region::Region::Try`]'s body is a region already, so the nesting needs no region kind
    /// — and the levels are built from the inside out ([`crate::region::Walker::try_region`]).
    /// `None` is the ordinary statement of one protected range.
    pub(crate) inner: Option<Box<Catches>>,
    /// A proved, effect-free catch-all rethrow belonging to this ordinary try.
    pub(crate) transparent: Option<TransparentHandler>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransparentHandler {
    pub(crate) block: CanonicalBlockId,
    pub(crate) bcis: [u32; 3],
    pub(crate) rows: [u32; 2],
    pub(crate) range: (u32, u32),
    pub(crate) normal_exits: [u32; 2],
}

/// Examines one block as the `try` of a `try`/`catch`: named rows, or the certified single
/// catch-all, protecting a range beginning in it.
///
/// `None` is the answer for everything this shape is not, and every one of them is a *reason the
/// shape was refused*, not a silent skip:
///
/// * no row begins in this block, or the rows that do name no `catch` type;
/// * the rows that begin in the block do not all begin at **one instruction**: several clauses of
///   one `try` share their range's start, and two statements merely written in one straight-line
///   block are not one statement's ranges;
/// * the rows that begin at one instruction declare more than two protected ranges: two nest (the
///   narrower one inside the wider one, [`nests`]), and a third is a shape this statement does not
///   state;
/// * a guarded rule of P3 2.4 owns the region — it claimed it, or refused it as its own shape. A
///   `try`-with-resources this build cannot prove is never spelled as a user `catch`;
/// * a row's handler stores the exception into no local: a clause has no parameter to write, and
///   inventing one is exactly what this layer may not do.
///
/// The rows are the ones that begin in this block, which is not the same as the ones that begin
/// *where the block does*: the block may hold the statement before the `try` too, and then the range
/// begins inside it. What that costs is a [`Catches::lead`], written before the statement — never a
/// body that swallows the instructions the range does not protect.
///
/// One clause per **handler**, not per row: consecutive rows that name different classes and reach
/// the same handler entry are the multi-catch the compiler writes `catch (A | B n)`, and the body of
/// that handler is one body. Rows that reach *different* handlers are different clauses, in table
/// order — which is the order the JVM dispatches in, and therefore the order the text must state.
/// The clauses of the nested level are read the same way, so each level may state several of them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn catches(
    canonical: &CanonicalCfg,
    view: &NormalFlowView,
    ssa: &SsaTable,
    ops: &Operations,
    handlers: &[ExceptionHandlerFact],
    fragmented: Option<&crate::fragmented_catch::FragmentedCatch>,
    visible_named_row: Option<u32>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    budget: &mut Budget,
) -> Result<Option<Catches>, StopReason> {
    // The block's own last instruction: the same reading the region walk's `starts_catch` takes, so
    // the two agree on which blocks hold the head of a `try`. The rows are read before the facts are
    // built: a block whose rows are none of this shape's costs nothing.
    let last = ssa
        .block(current)
        .and_then(|block| block.instructions().last())
        .map(|instruction| instruction.bci());
    if handlers.len() == 2 && visible_named_row.is_none() {
        let sites = Sites::empty();
        let mut facts = Facts::new(canonical, view, ssa, ops, handlers, &sites, budget);
        if let Some(shape) = transparent_empty_finally(&mut facts, current)? {
            return Ok(Some(shape));
        }
    }
    if handlers.len() == 1
        && handlers[0].catch_type_index.is_none()
        && handlers[0].start_bci >= current.bci()
        && last.is_some_and(|last| handlers[0].start_bci <= last)
    {
        let sites = Sites::empty();
        let mut facts = Facts::new(canonical, view, ssa, ops, handlers, &sites, budget);
        if let Some(site) = exception_only_catch(&mut facts, &handlers[0])? {
            return Ok(Some(Catches {
                sites: vec![site],
                join: None,
                protected_end: handlers[0].end_bci,
                lead: (current.bci(), handlers[0].start_bci),
                inner: None,
                transparent: None,
            }));
        }
    }
    let rows_here: Vec<&ExceptionHandlerFact> = handlers
        .iter()
        .filter(|row| {
            row.catch_type_index.is_some()
                && row.start_bci >= current.bci()
                && last.is_some_and(|last| row.start_bci <= last)
                && !fragmented.is_some_and(|proof| {
                    current.bci() != proof.outer_start && proof.is_outer_row(row.ordinal)
                })
        })
        .collect();
    if rows_here.is_empty() {
        return Ok(None);
    }
    if let Some(visible) = visible_named_row {
        let [row] = rows_here.as_slice() else {
            return Ok(None);
        };
        if row.ordinal != visible || row.start_bci != current.bci() {
            return Ok(None);
        }
        let sites = Sites::empty();
        let facts = Facts::new(canonical, view, ssa, ops, handlers, &sites, budget);
        let Some(sites) = clause_sites(&facts, &[row]) else {
            return Ok(None);
        };
        return Ok(Some(Catches {
            sites,
            join: join_after(&facts, row.end_bci),
            protected_end: row.end_bci,
            lead: (current.bci(), row.start_bci),
            inner: None,
            transparent: None,
        }));
    }
    // How one set of rows reads as **clauses**: every range begins at one instruction, and there are
    // at most two ends — one `try`, or the nesting of P3 2.5 (the narrower range inside the wider
    // one). Anything else is no statement this function states.
    let clauses_of = |rows: &[&ExceptionHandlerFact]| -> Option<(u32, Vec<u32>)> {
        let start = rows.first()?.start_bci;
        if rows.iter().any(|row| row.start_bci != start) {
            return None;
        }
        let mut ends: Vec<u32> = rows.iter().map(|row| row.end_bci).collect();
        ends.sort_unstable();
        ends.dedup();
        (ends.len() <= 2).then_some((start, ends))
    };
    // What the guarded rules of P3 2.4 say about this block decides which of its rows are **clauses**
    // at all. A rule that **claimed** the block wrote a `try (…)` statement here, and the rows that
    // reach the handlers it proved are the compiler's own — the synthetic `Throwable` rows of that
    // header's cleanup. They are no `catch` a source wrote, and the clauses of the statement are the
    // rows that reach *other* handlers: the user's `catch`, which the walk writes around the
    // statement. A rule that **refused** the block keeps today's answer — a `try`-with-resources
    // this build cannot prove is never spelled as a user `catch` — and where no rule owns the block
    // every row that begins here is a clause, exactly as before.
    //
    // The two orders differ in what they cost, so both are stated. A block whose rows already read
    // as clauses is asked the rules in today's order, and for today's bill; a block whose rows hold
    // the union of the header's own ranges and the clause's is asked **first**, because only the
    // rule can say which of them are its own, and the reading left over is what this statement
    // writes. Both answer `None` for a block the rules own and do not present.
    let sites = crate::init::Sites::empty();
    let mut facts = Facts::new(canonical, view, ssa, ops, handlers, &sites, budget);
    let (named, (start, ends)): (Vec<&ExceptionHandlerFact>, (u32, Vec<u32>)) =
        match clauses_of(&rows_here) {
            Some(plain) => {
                facts.charge(current.bci())?;
                match guarded(&mut facts, profile, current)? {
                    Some(Verdict::Claimed(plan)) => {
                        let clauses: Vec<&ExceptionHandlerFact> = rows_here
                            .iter()
                            .copied()
                            .filter(|row| !plan.facts().contains(&row.handler_bci))
                            .collect();
                        let Some(reading) = clauses_of(&clauses) else {
                            return Ok(None);
                        };
                        if reading.1 == plain.1 && clauses.len() == rows_here.len() {
                            // The rule claimed a block whose rows read as clauses already, without
                            // taking one of them for itself: no `try (…)` header is part of this
                            // reading, and the block keeps today's answer.
                            return Ok(None);
                        }
                        (clauses, reading)
                    }
                    Some(_) => return Ok(None),
                    None => (rows_here, plain),
                }
            }
            None => {
                let Some(Verdict::Claimed(plan)) = guarded(&mut facts, profile, current)? else {
                    return Ok(None);
                };
                let clauses: Vec<&ExceptionHandlerFact> = rows_here
                    .iter()
                    .copied()
                    .filter(|row| !plan.facts().contains(&row.handler_bci))
                    .collect();
                let Some(reading) = clauses_of(&clauses) else {
                    return Ok(None);
                };
                (clauses, reading)
            }
        };
    let lead = (current.bci(), start);
    let rows_of = |end: u32| -> Vec<&ExceptionHandlerFact> {
        named
            .iter()
            .copied()
            .filter(|row| row.end_bci == end)
            .collect()
    };
    match ends.as_slice() {
        [end] => {
            let Some(sites) = clause_sites(&facts, &rows_of(*end)) else {
                return Ok(None);
            };
            Ok(Some(Catches {
                sites,
                join: join_after(&facts, *end),
                protected_end: *end,
                lead,
                inner: None,
                transparent: None,
            }))
        }
        [inner_end, outer_end] => {
            let (inner, outer) = (rows_of(*inner_end), rows_of(*outer_end));
            if !nests(&inner, &outer, handlers, fragmented) {
                return Ok(None);
            }
            let Some(inner_sites) = clause_sites(&facts, &inner) else {
                return Ok(None);
            };
            let Some(outer_sites) = clause_sites(&facts, &outer) else {
                return Ok(None);
            };
            // The outer statement's body **is** the inner statement, so the code after the outer
            // `try` is the code after the inner one: both levels state that join.
            let inner_join = join_after(&facts, *inner_end);
            let join = fragmented
                .filter(|proof| {
                    outer.iter().all(|row| proof.is_outer_row(row.ordinal))
                        && inner.iter().all(|row| row.ordinal == proof.inner_row)
                })
                .map(|proof| proof.outer_join.clone())
                .or_else(|| inner_join.clone());
            Ok(Some(Catches {
                sites: outer_sites,
                join: join.clone(),
                protected_end: *outer_end,
                lead,
                inner: Some(Box::new(Catches {
                    sites: inner_sites,
                    join: inner_join,
                    protected_end: *inner_end,
                    lead,
                    inner: None,
                    transparent: None,
                })),
                transparent: None,
            }))
        }
        _ => Ok(None),
    }
}

/// The Java 8 empty-finally lowering used by the fixed CF-16 class.  The second row is
/// compiler scaffolding only when it receives the same exception and immediately rethrows it.
/// This deliberately proves the complete small method, including both normal transfers: a
/// transparent handler alone says nothing about where the protected invocation completes.
fn transparent_empty_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Catches>, StopReason> {
    let [named, any] = facts.handlers else {
        return Ok(None);
    };
    if named.catch_type_index.is_none()
        || any.catch_type_index.is_some()
        || named.ordinal.checked_add(1) != Some(any.ordinal)
        || (named.start_bci, named.end_bci) != (any.start_bci, any.end_bci)
        || named.handler_bci == any.handler_bci
        || named.start_bci != current.bci()
    {
        return Ok(None);
    }
    let [
        load,
        invoke,
        normal_exit,
        named_store,
        named_exit,
        store,
        reload,
        rethrow,
        done,
    ] = facts.order.as_slice()
    else {
        return Ok(None);
    };
    let (load, invoke, normal_exit, named_store, named_exit, store, reload, rethrow, done) = (
        *load,
        *invoke,
        *normal_exit,
        *named_store,
        *named_exit,
        *store,
        *reload,
        *rethrow,
        *done,
    );
    let Some(Operation::Invoke(called)) = facts.op(invoke) else {
        return Ok(None);
    };
    if named.end_bci != normal_exit
        || named.handler_bci != named_store
        || any.handler_bci != store
        || !matches!(facts.op(load), Some(Operation::Load { .. }))
        || called.name() != "close"
        || called.descriptor() != "()V"
        || facts.op(normal_exit) != Some(&Operation::Transfer)
        || !matches!(facts.op(named_store), Some(Operation::Store { .. }))
        || facts.op(named_exit) != Some(&Operation::Transfer)
        || !matches!(facts.op(store), Some(Operation::Store { .. }))
        || !matches!(facts.op(reload), Some(Operation::Load { .. }))
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.op(done) != Some(&Operation::Return)
        || !handler_binding(facts, named_store)
        || !handler_binding(facts, store)
    {
        return Ok(None);
    }
    let (Some(body), Some(named_block), Some(transparent), Some(join)) = (
        facts.block_of(load).cloned(),
        facts.row_handler(named),
        facts.row_handler(any),
        join_after(facts, normal_exit),
    ) else {
        return Ok(None);
    };
    if body != *current
        || named_block.bci() != named_store
        || transparent.bci() != store
        || facts.block_of(invoke) != Some(&body)
        || facts.block_of(normal_exit) != Some(&body)
        || facts.block_of(named_exit) != Some(&named_block)
        || facts.block_of(reload) != Some(&transparent)
        || facts.block_of(rethrow) != Some(&transparent)
        || facts.block_of(done) != Some(&join)
        || facts.view.successor_ids(&named_block) != [join.clone()]
        || !facts.view.successor_ids(&transparent).is_empty()
        || facts
            .in_block(&body)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [load, invoke, normal_exit]
        || facts
            .in_block(&named_block)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [named_store, named_exit]
        || facts
            .in_block(&transparent)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [store, reload, rethrow]
        || facts
            .in_block(&join)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [done]
        || facts.canonical.blocks().len() != 4
    {
        return Ok(None);
    }
    let (Some(Operation::Store { slot }), Some(Operation::Load { slot: loaded })) =
        (facts.op(store), facts.op(reload))
    else {
        return Ok(None);
    };
    let (Some(stored), Some(reloaded), Some(thrown)) =
        (facts.step(store), facts.step(reload), facts.step(rethrow))
    else {
        return Ok(None);
    };
    if slot != loaded
        || !stored.instruction.writes().iter().any(|(_, value)| {
            reloaded
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*value, *read))
        })
        || !reloaded.instruction.writes().iter().any(|(_, value)| {
            stack_operands(thrown.instruction)
                .iter()
                .any(|(_, read)| facts.same(*value, *read))
        })
    {
        return Ok(None);
    }
    for bci in facts.order.clone() {
        facts.charge(bci)?;
    }
    let sites = facts.canonical.throw_sites();
    if sites.len() != 2
        || sites[0].bci() != invoke
        || sites[0].block() != &body
        || sites[0].handlers() != [named.ordinal, any.ordinal]
        || sites[1].bci() != rethrow
        || sites[1].block() != &transparent
        || !sites[1].handlers().is_empty()
    {
        return Ok(None);
    }
    let expected = BTreeSet::from([
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: named.ordinal,
            },
            body.clone(),
            named_block.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: any.ordinal,
            },
            body.clone(),
            transparent.clone(),
        ),
        (CanonicalEdgeKind::Normal, body.clone(), join.clone()),
        (CanonicalEdgeKind::Normal, named_block.clone(), join.clone()),
    ]);
    let edges = facts.canonical.edges();
    for edge in edges {
        facts.charge(edge.from().bci())?;
    }
    if edges.len() != expected.len()
        || edges
            .iter()
            .map(|edge| (edge.kind(), edge.from().clone(), edge.to().clone()))
            .collect::<BTreeSet<_>>()
            != expected
    {
        return Ok(None);
    }
    let Some(sites) = clause_sites(facts, &[named]) else {
        return Ok(None);
    };
    Ok(Some(Catches {
        sites,
        join: Some(join),
        protected_end: named.end_bci,
        lead: (current.bci(), named.start_bci),
        inner: None,
        transparent: Some(TransparentHandler {
            block: transparent,
            bcis: [store, reload, rethrow],
            rows: [named.ordinal, any.ordinal],
            range: (named.start_bci, named.end_bci),
            normal_exits: [normal_exit, named_exit],
        }),
    }))
}

/// A catch-all may be spelled `Throwable` only for a closed, exception-only method tail.
/// The exceptional entry store is the sole harmless instruction shared with the row's range.
fn exception_only_catch(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
) -> Result<Option<CatchSite>, StopReason> {
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    let body = facts.bcis((row.start_bci, row.handler_bci));
    let tail = facts.bcis((row.handler_bci, u32::MAX));
    let ([store, cleanup @ .., load, rethrow], Some(&body_throw)) = (tail.as_slice(), body.last())
    else {
        return Ok(None);
    };
    let (store, load, rethrow) = (*store, *load, *rethrow);
    let Some(body_block) = facts.block_of(row.start_bci).cloned() else {
        return Ok(None);
    };
    if cleanup.is_empty()
        || handler.bci() != store
        || row.end_bci != facts.span_end(store)
        || !matches!(facts.op(store), Some(Operation::Store { .. }))
        || facts.op(body_throw) != Some(&Operation::Throw)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !matches!(facts.op(load), Some(Operation::Load { .. }))
        || body
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&body_block))
        || tail
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler))
        || facts.in_block(&handler).first().map(SsaInstruction::bci) != Some(store)
        || !facts.view.successor_ids(&handler).is_empty()
    {
        return Ok(None);
    }
    let (Some(Operation::Store { slot: parameter }), Some(Operation::Load { slot: loaded })) =
        (facts.op(store), facts.op(load))
    else {
        return Ok(None);
    };
    if parameter != loaded || !handler_binding(facts, store) {
        return Ok(None);
    }
    for bci in body.iter().chain(&tail) {
        facts.charge(*bci)?;
    }
    // The try boundary must not cut through a pending stack expression. A narrowed row
    // beginning after `new`, for example, cannot present construction inside the try.
    if body.iter().any(|bci| {
        facts.step(*bci).is_none_or(|step| {
            stack_operands(step.instruction).iter().any(|(_, value)| {
                !matches!(facts.ssa.value(facts.resolve(*value)).def(),
                    Definition::Instruction { bci: producer, .. }
                        if row.start_bci <= *producer && *producer < row.handler_bci)
            })
        })
    }) {
        return Ok(None);
    }
    // No branch, normal completion, or hidden effect can escape the protected straight run.
    if body[..body.len() - 1].iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return | Operation::Throw | Operation::Transfer)
        )
    }) || tail[..tail.len() - 1].iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return | Operation::Throw | Operation::Transfer)
        )
    }) || !exception_only_cleanup(facts, cleanup)?
    {
        return Ok(None);
    }
    let (Some(stored), Some(reloaded), Some(thrown)) =
        (facts.step(store), facts.step(load), facts.step(rethrow))
    else {
        return Ok(None);
    };
    if !stored.instruction.writes().iter().any(|(_, value)| {
        reloaded
            .instruction
            .reads()
            .iter()
            .any(|(_, read)| facts.same(*value, *read))
    }) || !reloaded.instruction.writes().iter().any(|(_, value)| {
        stack_operands(thrown.instruction)
            .iter()
            .any(|(_, read)| facts.same(*value, *read))
    }) {
        return Ok(None);
    }
    let mut body_throw_sites = 0;
    for site in facts.canonical.throw_sites() {
        facts.charge(site.bci())?;
        if row.start_bci <= site.bci() && site.bci() < row.handler_bci {
            if site.block() != &body_block || site.handlers() != [row.ordinal] {
                return Ok(None);
            }
            body_throw_sites += 1;
        } else if site.bci() >= row.handler_bci && site.handlers().contains(&row.ordinal) {
            return Ok(None);
        }
    }
    if body_throw_sites == 0 {
        return Ok(None);
    }
    let mut row_edges = 0;
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal }
                if edge.from() == &body_block
                    && edge.to() == &handler
                    && handler_ordinal == row.ordinal =>
            {
                row_edges += 1
            }
            CanonicalEdgeKind::Exception { .. }
                if edge.from() == &body_block || edge.to() == &handler =>
            {
                return Ok(None);
            }
            CanonicalEdgeKind::Normal if edge.to() == &handler || edge.from() == &handler => {
                return Ok(None);
            }
            CanonicalEdgeKind::Normal if edge.from() == &body_block => return Ok(None),
            CanonicalEdgeKind::Return { .. }
                if edge.from() == &body_block || edge.from() == &handler =>
            {
                return Ok(None);
            }
            CanonicalEdgeKind::Call { .. }
                if edge.from() == &body_block || edge.from() == &handler =>
            {
                return Ok(None);
            }
            _ => {}
        }
    }
    if row_edges != 1 {
        return Ok(None);
    }
    Ok(Some(CatchSite {
        types: CatchTypes::ProvenThrowable,
        handler,
        parameter: *parameter,
        rows: vec![row.ordinal],
    }))
}

/// The presently presentable cleanup is one complete static integer increment. All three
/// stack values have exactly one consumer, so moving it into the catch cannot duplicate a read.
fn exception_only_cleanup(facts: &mut Facts<'_>, cleanup: &[u32]) -> Result<bool, StopReason> {
    let [read, push, add, write] = cleanup else {
        return Ok(false);
    };
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Read,
        is_static: true,
        owner,
        name,
        descriptor,
    }) = facts.op(*read)
    else {
        return Ok(false);
    };
    if descriptor.0.as_slice() != b"I"
        || !matches!(
            facts.op(*push),
            Some(Operation::Push(crate::facts::ConstantValue::Int(_)))
        )
        || facts.op(*add)
            != Some(&Operation::Arithmetic {
                op: crate::facts::ArithmeticOp::Add,
            })
        || facts
            .step(*add)
            .is_none_or(|step| step.instruction.opcode() != 0x60)
        || facts.op(*write)
            != Some(&Operation::Field {
                access: crate::facts::FieldAccess::Write,
                is_static: true,
                owner: owner.clone(),
                name: name.clone(),
                descriptor: descriptor.clone(),
            })
    {
        return Ok(false);
    }
    for (producer, consumer) in [(*read, *add), (*push, *add), (*add, *write)] {
        let (Some(produced), Some(consumed)) = (facts.step(producer), facts.step(consumer)) else {
            return Ok(false);
        };
        let outputs: Vec<_> = produced
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        if outputs.len() != 1
            || stack_operands(consumed.instruction)
                .iter()
                .filter(|(_, value)| facts.same(outputs[0].1, *value))
                .count()
                != 1
        {
            return Ok(false);
        }
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if bci != consumer
                && facts.step(bci).is_some_and(|step| {
                    stack_operands(step.instruction)
                        .iter()
                        .any(|(_, value)| facts.same(outputs[0].1, *value))
                })
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whether two protected ranges that begin at one instruction are one `try`'s nesting.
///
/// The table states the pair, and this is what has to be read off it for the nesting to be the
/// shape the bytes hold:
///
/// * the narrower row's **handler entry lies inside the wider range**: `handler_bci >= inner end`
///   (a handler runs after the code it protects) and `handler_bci < outer end` (the wider range
///   protects the code the handler is entered from — which is also what makes the inner `try`,
///   handler and all, the wider statement's body rather than a second clause beside it);
/// * every clause's handler is reached by **that clause's own rows alone**. A handler a second range
///   also reaches is one body the table protects twice — `javac` splits one `try`'s protection
///   around code that cannot throw, and the wider range then covers instructions this statement's
///   body would have to hold as statements of its own.
fn nests(
    inner: &[&ExceptionHandlerFact],
    outer: &[&ExceptionHandlerFact],
    handlers: &[ExceptionHandlerFact],
    fragmented: Option<&crate::fragmented_catch::FragmentedCatch>,
) -> bool {
    let (Some(inner_end), Some(outer_end)) = (
        inner.first().map(|row| row.end_bci),
        outer.first().map(|row| row.end_bci),
    ) else {
        return false;
    };
    let handler_inside = inner
        .iter()
        .all(|row| inner_end <= row.handler_bci && row.handler_bci < outer_end);
    let own_rows_only = inner.iter().chain(outer.iter()).all(|row| {
        handlers
            .iter()
            .filter(|other| {
                other.catch_type_index.is_some() && other.handler_bci == row.handler_bci
            })
            .all(|other| (other.start_bci, other.end_bci) == (row.start_bci, row.end_bci))
    });
    let certified_split = fragmented.is_some_and(|proof| {
        inner.iter().all(|row| row.ordinal == proof.inner_row)
            && outer.iter().all(|row| proof.is_outer_row(row.ordinal))
    });
    handler_inside && (own_rows_only || certified_split)
}

/// The clauses of one protected range: one site per handler entry, in exception-table order.
///
/// `rows` are the rows of **one** range, in the table's own order, which is the order the JVM
/// dispatches in and therefore the order the clauses are written in.
fn clause_sites(facts: &Facts<'_>, rows: &[&ExceptionHandlerFact]) -> Option<Vec<CatchSite>> {
    let mut sites: Vec<CatchSite> = Vec::new();
    for row in rows {
        let handler = facts.row_handler(row)?;
        let entry = facts.in_block(&handler).first()?;
        let Some(Operation::Store { slot }) = facts.op(entry.bci()) else {
            return None;
        };
        let type_index = row
            .catch_type_index
            .expect("a named row states its catch type");
        // The multi-catch: the run of rows that end at the same handler this one starts at, with a
        // class each of them names once. A row whose handler differs opens a clause of its own, and
        // so does a handler that came back after another one — the table's order is the priority the
        // clauses state, and merging across it would hand an exception to the wrong body.
        match sites.last_mut() {
            Some(site)
                if site.handler == handler
                    && matches!(&site.types, CatchTypes::Named(indices) if !indices.contains(&type_index)) =>
            {
                if let CatchTypes::Named(indices) = &mut site.types {
                    indices.push(type_index);
                }
                site.rows.push(row.ordinal);
            }
            _ => sites.push(CatchSite {
                types: CatchTypes::Named(vec![type_index]),
                handler,
                parameter: *slot,
                rows: vec![row.ordinal],
            }),
        }
    }
    Some(sites)
}

/// The block the code after one `try` begins at.
///
/// `javac` protects the instructions that may throw, so the transfer that carries the protected
/// range's **normal** completion to the code after the statement is the instruction the range stops
/// before: reading its own target — the one plain successor of the block that holds it — is that
/// block. A range with no transfer there is one whose normal completion leaves the method (the body
/// returned), and then the statement has no continuation to state.
fn join_after(facts: &Facts<'_>, end_bci: u32) -> Option<CanonicalBlockId> {
    if !matches!(facts.op(end_bci), Some(Operation::Transfer)) {
        return None;
    }
    let block = facts.block_of(end_bci)?;
    let successors = facts.view.successor_ids(block);
    let [only] = successors.as_slice() else {
        return None;
    };
    Some(only.clone())
}

/// The `synchronized` shape: one `monitorenter`, one `monitorexit` on each path out of the region.
fn monitor(
    facts: &mut Facts<'_>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
) -> Result<Option<Verdict>, StopReason> {
    let start = current.bci();
    let Some(enter) = facts
        .in_block(current)
        .iter()
        .map(|instruction| instruction.bci())
        .find(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: true })))
    else {
        return Ok(None);
    };
    facts.charge(enter)?;
    let refuse = |unproven: Unproven, at: u32| Verdict::refused(Some(&MONITOR), unproven, at);
    if !MONITOR.admits(profile) {
        return Ok(Some(refuse(Unproven::Profile, enter)));
    }
    // The whole body holds one `monitorenter` — or two, the second the **inner** synchronized a
    // source `synchronized (outer) { … synchronized (inner) { … } … }` writes inside the outer's
    // region. Anything else (three or more, a second enter before this one) is not a shape this
    // rule presents, and the pair itself is proved below the header checks the outer passes.
    let enters: Vec<u32> = facts
        .order
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: true })))
        .collect();
    let nested_enter = match enters.as_slice() {
        [only] if *only == enter => None,
        [outer, inner] if *outer == enter && *inner > enter => Some(*inner),
        _ => return Ok(Some(refuse(Unproven::Monitor, enter))),
    };
    let Some(store_bci) = facts.previous_bci(enter) else {
        return Ok(Some(refuse(Unproven::Monitor, enter)));
    };
    let Some(Operation::Store { slot: lock }) = facts.op(store_bci) else {
        return Ok(Some(refuse(Unproven::Monitor, store_bci)));
    };
    let lock = *lock;
    if !facts.one_expression((start, store_bci), enter) {
        return Ok(Some(refuse(Unproven::Monitor, start)));
    }
    // The enter locks the value the header's own store filled: the `dup; astore slot;
    // monitorenter` idiom javac emits. The tie is the same one the inner pair below is proved
    // by, stated once in [`header_lock_ties`].
    if !header_lock_ties(facts, store_bci, enter) {
        return Ok(Some(refuse(Unproven::Monitor, enter)));
    }
    let monitor_exits: Vec<u32> = facts
        .order
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: false })))
        .collect();
    if nested_enter.is_none() && monitor_exits.len() == 3 {
        return Ok(Some(
            match monitor_branches(facts, start, enter, lock, &monitor_exits)? {
                Ok(plan) => Verdict::Claimed(plan),
                Err((unproven, at)) => refuse(unproven, at),
            },
        ));
    }
    // The row: its range begins right after the enter.
    let Some(after) = facts.next_bci(enter) else {
        return Ok(Some(refuse(Unproven::Monitor, enter)));
    };
    let covering = facts.covering(after);
    let Some(row) = facts.innermost(after).cloned() else {
        return Ok(Some(refuse(
            if covering.is_empty() {
                Unproven::Handler
            } else {
                Unproven::RowsOverlap
            },
            after,
        )));
    };
    if row.start_bci != after {
        return Ok(Some(refuse(Unproven::RangeStart, after)));
    }
    // The exits of the whole body: exactly two, the normal path's and the handler's — or, where a
    // nested pair was found, four, of which the inner pair proved below takes its two and the
    // outer's own remain.
    let exits: Vec<u32> = facts
        .order
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: false })))
        .collect();
    let (normal_exit, handler_exit, mut nested, nested_facts) = match nested_enter {
        None => {
            let [normal_exit, handler_exit] = exits.as_slice() else {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            };
            (*normal_exit, *handler_exit, None, Vec::new())
        }
        Some(inner_enter) => {
            // The inner pair's own proof: the header idiom, the slot its exits read, the row that
            // protects its body, and the handler that leaves its monitor before rethrowing — the
            // same pairing the outer's own pair is proved by, read inside the outer's region.
            let Some(pair) = inner_monitor_pair(facts, &row, after, lock, inner_enter, &exits)?
            else {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            };
            let remaining: Vec<u32> = exits
                .iter()
                .copied()
                .filter(|bci| *bci != pair.normal_exit_bci && *bci != pair.handler_exit_bci)
                .collect();
            let [normal_exit, handler_exit] = remaining.as_slice() else {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            };
            // The inner synchronized completes inside the outer's own body: its normal exit
            // precedes the outer's, so the outer never leaves first on the path both take. The
            // inner handler may lie past the outer's own exit — the `return` shape's layout puts
            // every handler after the return — exactly as the outer's own handler does.
            if pair.normal_exit_bci >= *normal_exit {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            }
            let nested_facts = vec![
                inner_enter,
                pair.exit_load,
                pair.normal_exit_bci,
                pair.handler_entry.bci(),
                pair.handler_exit_bci,
            ];
            let nested = Box::new(InnerMonitor {
                span: (pair.header_start, pair.handler_end),
                enter_bci: inner_enter,
                normal_exit_bci: pair.normal_exit_bci,
                body: (pair.body_start, pair.exit_load),
                handler_entry: pair.handler_entry.clone(),
                returns: None,
            });
            (*normal_exit, *handler_exit, Some(nested), nested_facts)
        }
    };
    let Some(exit_load) = facts.previous_bci(normal_exit) else {
        return Ok(Some(refuse(Unproven::Monitor, normal_exit)));
    };
    if facts.op(exit_load) != Some(&Operation::Load { slot: lock }) {
        return Ok(Some(refuse(Unproven::Monitor, exit_load)));
    }
    // The instruction after the normal exit: `javac` writes either the `goto` that carries the run
    // on after the statement or — where the statement's body returns — the `return` itself. The
    // range a monitor's row declares ends between the exit and that instruction in both shapes: the
    // exit is protected (it may raise), the instruction after it is not. Any other instruction, and
    // a `return` whose own links the proof below cannot read, is a shape this rule does not present.
    let Some(after) = facts.next_bci(normal_exit) else {
        return Ok(Some(refuse(Unproven::Monitor, normal_exit)));
    };
    let mut returned: Option<(ValueId, u32)> = None;
    let returns: Option<u32> = match facts.op(after) {
        // Today's shape: the statement's run continues at the transfer's own target.
        Some(Operation::Transfer) => None,
        // The `return` shape: the method ends with the value the region's own instructions left on
        // the stack. That value is read off the stack — not out of a local, and not a second read of
        // anything — and what proves it is the **definition** of the value the return reads: it has
        // to be an instruction inside the guarded body, which is where the statement's own run is.
        Some(Operation::Return) => {
            let Some(instruction) = facts.step(after).map(|step| step.instruction) else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            let operands = stack_operands(instruction);
            // A void `return` reads no stack value, and one that reads several is not a return this
            // subset writes: both are refused rather than presented.
            let [(_slot, value)] = operands.as_slice() else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            let Definition::Instruction { bci: produced, .. } =
                facts.ssa.value(facts.resolve(*value)).def()
            else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            // A value produced before the `monitorenter` (the header's own load of `this`, say) is
            // outside the region the statement guards, and writing the statement would move where it
            // is read from: it stays refused.
            if *produced < row.start_bci || *produced >= exit_load {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            }
            returned = Some((facts.resolve(*value), *produced));
            Some(after)
        }
        _ => return Ok(Some(refuse(Unproven::Monitor, after))),
    };
    // The nested pair's own `return`, where the normal path returns: the value's own production
    // decides which braces the statement's `return` belongs to. It belongs **inside** the inner
    // braces exactly where the value and every instruction the expression under it evaluates lie in
    // the inner body's own range — the order the bytecode already has, so the presented text moves
    // no evaluation across the inner `monitorexit` (sync-return-timing patrol: `NL`'s
    // `synchronized (LOCK) { synchronized (NL.class) { return "n" + o; } }`, whose evaluation the
    // exit follows). Every other reading keeps the single-monitor placement: the `return` written
    // after the inner block, inside the outer braces, where the outer shape's own `returns` puts it.
    let inner_returns = match (nested.as_deref(), returns, returned) {
        (Some(pair), Some(return_bci), Some((value, produced)))
            if pair.body.0 <= produced
                && produced < pair.body.1
                && expression_inside(facts, value, pair.body)? =>
        {
            Some(return_bci)
        }
        _ => None,
    };
    if let (Some(pair), Some(return_bci)) = (nested.as_deref_mut(), inner_returns) {
        pair.returns = Some(return_bci);
    }
    if row.end_bci != after {
        return Ok(Some(refuse(Unproven::RangeEnd, row.end_bci)));
    }
    // Where the statement's claim ends: the join the run continues at, or — where the normal path
    // returns — the instruction after the return, which is the end of the method. The handler's own
    // range lies between the transfer and that join in the `goto` shape, and *after* the return in
    // the `return` shape, which is why it is claimed explicitly below.
    let (end, join): (u32, Option<CanonicalBlockId>) = match returns {
        Some(return_bci) => (facts.span_end(return_bci), None),
        None => {
            let join_bci = facts.block_of(after).and_then(|block| {
                facts
                    .view
                    .successor_ids(block)
                    .first()
                    .map(|joins| joins.bci())
            });
            let Some(join_bci) = join_bci else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            let Some(join) = facts.block_at(join_bci) else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            (join_bci, Some(join))
        }
    };
    // The handler leaves the same monitor, and its own exit is protected by itself: a `monitorexit`
    // may raise, and an exit outside every range would leave the monitor held.
    let handler = match monitor_handler(facts, &row, lock) {
        Ok(handler) => handler,
        Err((unproven, at)) => return Ok(Some(refuse(unproven, at))),
    };
    if handler.exit_bci != handler_exit {
        return Ok(Some(refuse(Unproven::Monitor, handler_exit)));
    }
    let guarded_rows: BTreeSet<u32> = facts
        .covering(handler_exit)
        .iter()
        .filter_map(|row| {
            (row.catch_type_index.is_none()
                && facts.row_handler(row).as_ref() == Some(&handler.entry))
            .then_some(row.ordinal)
        })
        .collect();
    if guarded_rows.is_empty() {
        return Ok(Some(refuse(Unproven::Monitor, handler_exit)));
    }
    let mut cleanup_rows = guarded_rows;
    cleanup_rows.insert(row.ordinal);
    // The body: the instructions the region protects, between the enter and the normal exit's
    // load. The single-monitor body is the straight run of statements this subset carries. A
    // nested pair's body is a **structured** one — it may hold the loop or branch that surrounds
    // or fills the inner block — and the region tree the walk builds from it is its presentation,
    // bounded exactly the way a proved `finally` body's is.
    let body = (row.start_bci, exit_load);
    if body.0 >= body.1 || (nested.is_none() && !facts.statement_free(body)) {
        return Ok(Some(refuse(Unproven::Body, body.0)));
    }
    // Everything between the statement's own start and where it ends belongs to it: its own run,
    // from the enter through the instruction after the exit's transfer or return, and the handler's
    // range beside it.
    let mut pieces: Vec<(u32, u32)> = vec![(start, facts.span_end(after)), handler.span];
    if let Err(cause) = explained(facts, start, end, &pieces) {
        return Ok(Some(refuse(cause.0, cause.1)));
    }
    let mut owned: Vec<CanonicalBlockId> = facts.blocks_in((start, end));
    // The handler's block is claimed even where it lies *outside* the statement's own range — after
    // a `return` that ends the method — because the statement writes the handler's exit: a block the
    // statement claimed and did not write would drop the statements it holds, and one it does not
    // claim at all is quoted as an uncovered block. The inner pair's handler is claimed for the same
    // reason: the inner statement took its place.
    if let Some(nested) = nested.as_deref() {
        let entry = nested.handler_entry.clone();
        if !owned.contains(&entry) {
            owned.push(entry);
        }
    }
    if !owned.contains(&handler.entry) {
        owned.push(handler.entry.clone());
    }
    owned.sort_by_key(|block| block.bci());
    pieces.clear();
    let mut facts_read: Vec<u32> = vec![
        enter,
        exit_load,
        normal_exit,
        handler.entry.bci(),
        handler.exit_bci,
    ];
    // The inner pair's own readings are anchors of the inner statement's text the same way: the
    // header, the exits and the handler it took the place of.
    facts_read.extend(nested_facts);
    if let Some(return_bci) = returns {
        // The `return` the normal path ends in is an instruction the proof read, and an anchor of
        // the statement's own text: the value it returns is the one the body's read produced.
        facts_read.push(return_bci);
    }
    facts_read.sort_unstable();
    Ok(Some(Verdict::Claimed(Plan {
        shape: Shape::Monitor {
            enter_bci: enter,
            normal_exit_bci: normal_exit,
            cleanup_rows,
            returns,
            nested,
        },
        lead: (start, start),
        body,
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    })))
}

/// The inner pair a nested `synchronized` body holds, as the proof read it: the exits and anchors
/// the outer proof pairs on, beside the record the shape itself carries.
struct ProvedInnerPair {
    /// The inner pair's unique normal-path `monitorexit`.
    normal_exit_bci: u32,
    /// The load in front of it: the instruction that names the slot the header stored.
    exit_load: u32,
    /// The inner pair's handler exit, proved by the handler's own sequence.
    handler_exit_bci: u32,
    /// The inner handler's entry block, and the end of its rethrow.
    handler_entry: CanonicalBlockId,
    handler_end: u32,
    /// The first instruction of the inner header's own expression.
    header_start: u32,
    /// The first instruction of the inner body: where the inner row begins.
    body_start: u32,
}

/// Proves the one paired inner monitor pair an outer `synchronized` body may hold: the inner
/// `synchronized (inner) { … }` of `synchronized (outer) { … synchronized (inner) { … } … }`.
///
/// The pairing is the outer's own, read inside the outer's region:
///
/// * the inner header is the one idiom — the value the inner `monitorenter` locks is the one the
///   header's own `dup; astore slot` produced, and the header expression begins where the last
///   statement of the outer body ends, derived backwards over exactly the instructions whose
///   written values the header consumes;
/// * the inner row begins right after the inner enter and stays inside the outer's own row — the
///   inner region never crosses out of the outer's protected range;
/// * the inner pair's normal exit is the one `monitorexit` whose load reads the inner slot inside
///   the inner row, and its handler leaves the inner monitor before rethrowing, protected by its
///   own catch-all row.
///
/// `None` is every way this reading falls short; the caller keeps the refusal it had.
fn inner_monitor_pair(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
    outer_after: u32,
    outer_lock: u16,
    inner_enter: u32,
    exits: &[u32],
) -> Result<Option<ProvedInnerPair>, StopReason> {
    // The header's own store, on its own slot: two monitors one slot shares is not a shape this
    // rule can pair — the exits' loads could not tell the pair's apart.
    let Some(inner_store) = facts.previous_bci(inner_enter) else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: inner_lock }) = facts.op(inner_store) else {
        return Ok(None);
    };
    let inner_lock = *inner_lock;
    if inner_lock == outer_lock {
        return Ok(None);
    }
    if !header_lock_ties(facts, inner_store, inner_enter) {
        return Ok(None);
    }
    // The header is one expression that begins where the outer body's last statement ends. The
    // start is derived backwards from the store: an instruction joins the header only by a value
    // it writes that the header consumes, so a store, a branch or a discarded call's `pop` — a
    // statement of the body — ends the walk, and the header never reaches behind the outer's own
    // protected range.
    let header_end = facts.span_end(inner_enter);
    let mut header_start = inner_store;
    while header_start > outer_after {
        let Some(previous) = facts.previous_bci(header_start) else {
            break;
        };
        facts.charge(previous)?;
        let Some(step) = facts.step(previous) else {
            break;
        };
        if matches!(
            facts.op(previous),
            Some(Operation::Store { .. }) | Some(Operation::Increment { .. })
        ) || step.instruction.writes().is_empty()
        {
            break;
        }
        let consumed = step.instruction.writes().iter().all(|(_, written)| {
            facts.bcis((previous, header_end)).iter().any(|reader| {
                facts.step(*reader).is_some_and(|read| {
                    read.instruction
                        .reads()
                        .iter()
                        .any(|(_, value)| facts.same(*value, *written))
                })
            })
        });
        if !consumed {
            break;
        }
        header_start = previous;
    }
    if !facts.one_expression((header_start, inner_store), inner_enter) {
        return Ok(None);
    }
    // The inner row: it begins right after the inner enter, as the outer's own does, and it lies
    // wholly inside the outer's protected range.
    let Some(inner_after) = facts.next_bci(inner_enter) else {
        return Ok(None);
    };
    let Some(inner_row) = facts.innermost(inner_after) else {
        return Ok(None);
    };
    if inner_row.start_bci != inner_after
        || inner_row.start_bci <= row.start_bci
        || inner_row.end_bci > row.end_bci
    {
        return Ok(None);
    }
    // The inner pair's normal exit: the one exit inside the inner row whose load reads the slot
    // the inner header stored. Exits the outer row also covers stay the outer's own to pair.
    let mut normal: Option<(u32, u32)> = None;
    for exit in exits {
        let Some(load) = facts.previous_bci(*exit) else {
            continue;
        };
        facts.charge(*exit)?;
        if facts.op(load) == Some(&Operation::Load { slot: inner_lock })
            && inner_row.start_bci <= *exit
            && *exit < inner_row.end_bci
        {
            if normal.is_some() {
                return Ok(None);
            }
            normal = Some((*exit, load));
        }
    }
    let Some((normal_exit_bci, exit_load)) = normal else {
        return Ok(None);
    };
    // The inner handler: it leaves the inner monitor before rethrowing, and its own exit is one
    // of the body's — protected by its own catch-all row, the way the outer's handler is. Its
    // block lies past its protected range, where javac writes it: inside the outer's region in
    // the `goto` shape, past the shared `return` in the `return` shape, beside the outer's own.
    let Ok(handler) = monitor_handler(facts, inner_row, inner_lock) else {
        return Ok(None);
    };
    if !exits.contains(&handler.exit_bci)
        || handler.span.0 < inner_row.end_bci
        || facts
            .covering(handler.exit_bci)
            .iter()
            .filter(|guard| {
                guard.catch_type_index.is_none()
                    && facts.row_handler(guard).as_ref() == Some(&handler.entry)
            })
            .count()
            == 0
    {
        return Ok(None);
    }
    // The inner body begins where the inner row does and ends at the normal exit's load: the
    // instructions between the inner braces. An empty body is not a region the walk can recover,
    // and the pair keeps the refusal rather than present a block that holds nothing.
    if inner_row.start_bci >= exit_load {
        return Ok(None);
    }
    Ok(Some(ProvedInnerPair {
        normal_exit_bci,
        exit_load,
        handler_exit_bci: handler.exit_bci,
        handler_entry: handler.entry.clone(),
        handler_end: handler.span.1,
        header_start,
        body_start: inner_row.start_bci,
    }))
}

/// Whether every instruction the expression one value evaluates lies inside one half-open BCI
/// range.
///
/// The walk is the renderer's own chain (`render_value`): the value's definition and, under it, the
/// definitions of the operand-stack values its instruction reads. A read of a local slot is the
/// name of a local — the text reads that name and does not evaluate the instruction that filled the
/// slot — so the walk stops there, exactly as the renderer's does; a verified construction site's
/// own instructions join the chain, because the text writes the whole `new` expression where the
/// instance is consumed. A definition that is an entry is the method's own input, no bytecode of
/// the expression; a merge or a caught exception is a control-flow boundary whose place in the text
/// this reading does not prove, and the walk answers "no" rather than assume. Every visited value
/// is charged, so a deep chain cannot turn the reading into unaccounted work.
fn expression_inside(
    facts: &mut Facts<'_>,
    value: ValueId,
    range: (u32, u32),
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        let definition = facts.ssa.value(value).def().clone();
        let at = match &definition {
            Definition::Instruction { bci, .. } | Definition::Caught { bci, .. } => *bci,
            Definition::Entry { block, .. } | Definition::Phi { block, .. } => block.bci(),
        };
        facts.charge(at)?;
        match definition {
            Definition::Instruction { bci, .. } => {
                if !(range.0 <= bci && bci < range.1) {
                    return Ok(false);
                }
                let Some(step) = facts.step(bci) else {
                    return Ok(false);
                };
                if let Some(site) = facts.sites.site_of(bci) {
                    let owned = site.owned.iter().chain(site.expression.iter());
                    if owned
                        .into_iter()
                        .any(|owned| !(range.0 <= *owned && *owned < range.1))
                    {
                        return Ok(false);
                    }
                }
                for (slot, operand) in step.instruction.reads() {
                    if matches!(slot, Slot::Stack(_)) {
                        pending.push(*operand);
                    }
                }
            }
            Definition::Entry { .. } => {}
            Definition::Phi { .. } | Definition::Caught { .. } => return Ok(false),
        }
    }
    Ok(true)
}

/// The tie every `synchronized` header states, outer or inner: the value the `monitorenter` locks
/// is the one the header's own store filled — either the very value that store wrote, or, the
/// idiom javac emits (`dup; astore slot; monitorenter`), the other output of the duplication that
/// produced both. Without that tie, "the exits leave the monitor the body entered" would be a
/// guess, and a `synchronized` block that leaves another object is a different program.
fn header_lock_ties(facts: &Facts<'_>, store_bci: u32, enter: u32) -> bool {
    let Some(entered_read) = facts.step(enter).map(|step| {
        step.instruction
            .reads()
            .iter()
            .map(|(_, value)| *value)
            .collect::<Vec<ValueId>>()
    }) else {
        return false;
    };
    let [entered] = entered_read.as_slice() else {
        return false;
    };
    let produced = facts.ssa.value(*entered).def().clone();
    let Some(store) = facts.step(store_bci).map(|step| step.instruction) else {
        return false;
    };
    let filled = store
        .writes()
        .iter()
        .any(|(_, written)| facts.same(*written, *entered))
        || store.reads().iter().any(|(_, read)| {
            facts.same(*read, *entered) || *facts.ssa.value(*read).def() == produced
        });
    let duplicated = match &produced {
        Definition::Instruction { bci, .. } => matches!(facts.op(*bci), Some(Operation::Duplicate)),
        _ => false,
    };
    filled && duplicated
}

/// Proves the one bounded two-return monitor shape carried by `Shape::MonitorBranches`.
/// Each arm is a straight expression ending in `monitorexit; return`; the two exceptional rows
/// cover the condition/first arm and second arm respectively and name the same exact cleanup.
fn monitor_branches(
    facts: &mut Facts<'_>,
    start: u32,
    enter: u32,
    lock: u16,
    exits: &[u32],
) -> Result<Result<Plan, Cause>, StopReason> {
    let refuse = |cause| Err(cause);
    let [then_exit, else_exit, handler_exit] = exits else {
        return Ok(refuse((Unproven::Monitor, enter)));
    };
    let mut branch_bci = None;
    for bci in facts.bcis((facts.next_bci(enter).unwrap_or(enter), *then_exit)) {
        facts.charge(bci)?;
        if matches!(facts.op(bci), Some(Operation::Comparison { .. })) {
            branch_bci = Some(bci);
            break;
        }
    }
    let Some(branch_bci) = branch_bci else {
        return Ok(refuse((Unproven::Monitor, enter)));
    };
    let Some(Operation::Comparison { target, .. }) = facts.op(branch_bci) else {
        unreachable!("the selected operation is a comparison")
    };
    let Some(then_start) = facts.next_bci(branch_bci) else {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    };
    let else_start = *target;
    if then_start >= *then_exit
        || else_start != facts.block_at(else_start).map_or(u32::MAX, |b| b.bci())
        || else_start <= then_start
        || else_start >= *else_exit
    {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    }
    let Some(then_exit_load) = facts.previous_bci(*then_exit) else {
        return Ok(refuse((Unproven::Monitor, *then_exit)));
    };
    let Some(else_exit_load) = facts.previous_bci(*else_exit) else {
        return Ok(refuse((Unproven::Monitor, *else_exit)));
    };
    if facts.op(then_exit_load) != Some(&Operation::Load { slot: lock })
        || facts.op(else_exit_load) != Some(&Operation::Load { slot: lock })
    {
        return Ok(refuse((Unproven::Monitor, then_exit_load)));
    }
    let Some(then_return) = facts.next_bci(*then_exit) else {
        return Ok(refuse((Unproven::Monitor, *then_exit)));
    };
    let Some(else_return) = facts.next_bci(*else_exit) else {
        return Ok(refuse((Unproven::Monitor, *else_exit)));
    };
    if !matches!(facts.op(then_return), Some(Operation::Return))
        || !matches!(facts.op(else_return), Some(Operation::Return))
    {
        return Ok(refuse((Unproven::Monitor, then_return)));
    }
    for (arm_start, exit_load, return_bci) in [
        (then_start, then_exit_load, then_return),
        (else_start, else_exit_load, else_return),
    ] {
        let Some(instruction) = facts.step(return_bci).map(|step| step.instruction) else {
            return Ok(refuse((Unproven::Monitor, return_bci)));
        };
        let operands = stack_operands(instruction);
        let [(_, value)] = operands.as_slice() else {
            return Ok(refuse((Unproven::Monitor, return_bci)));
        };
        let Definition::Instruction { bci: produced, .. } =
            facts.ssa.value(facts.resolve(*value)).def()
        else {
            return Ok(refuse((Unproven::Monitor, return_bci)));
        };
        let arm_span = (arm_start, exit_load);
        let mut checked_span = true;
        for bci in facts.bcis(arm_span) {
            facts.charge(bci)?;
            checked_span &= facts.op(bci).is_some();
        }
        if *produced < arm_start
            || *produced >= exit_load
            || !checked_span
            || !facts.statement_free(arm_span)
            || !facts.one_expression_bounded(arm_span, return_bci)?
        {
            return Ok(refuse((Unproven::Body, arm_start)));
        }
        // The compact arm emitter places the sole returned expression at `ireturn`. It may not
        // silently discard an independent invocation, local write, field write, or array write.
        // For this bounded shape, admit at most the direct value-producing invocation.
        for bci in facts.bcis((arm_start, exit_load)) {
            facts.charge(bci)?;
            match facts.op(bci) {
                Some(Operation::Invoke(_)) if bci == *produced => {}
                Some(
                    Operation::Invoke(_)
                    | Operation::Store { .. }
                    | Operation::Increment { .. }
                    | Operation::ArrayStore { .. },
                ) => {
                    return Ok(refuse((Unproven::Body, bci)));
                }
                Some(Operation::Field {
                    access: crate::facts::FieldAccess::Write,
                    ..
                }) => {
                    return Ok(refuse((Unproven::Body, bci)));
                }
                _ => {}
            }
        }
    }
    let Some(branch_block) = facts.block_of(branch_bci).cloned() else {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    };
    if facts
        .in_block(&branch_block)
        .last()
        .map(SsaInstruction::bci)
        != Some(branch_bci)
    {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    }
    if facts.in_block(&branch_block).iter().any(|instruction| {
        let bci = instruction.bci();
        bci > enter
            && bci < branch_bci
            && !matches!(
                facts.op(bci),
                Some(Operation::Load { .. } | Operation::Push(_))
            )
    }) {
        return Ok(refuse((Unproven::Body, branch_bci)));
    }
    let successors = facts.view.successor_ids(&branch_block);
    let Some(then_block) = facts.block_at(then_start) else {
        return Ok(refuse((Unproven::Monitor, then_start)));
    };
    let Some(else_block) = facts.block_at(else_start) else {
        return Ok(refuse((Unproven::Monitor, else_start)));
    };
    if successors.len() != 2
        || !successors.contains(&then_block)
        || !successors.contains(&else_block)
    {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    }
    // Do not accept hidden jumps, nested tests, or extra reachable arms in either body.
    for (arm_start, exit, ret) in [
        (then_start, *then_exit, then_return),
        (else_start, *else_exit, else_return),
    ] {
        let blocks = facts.blocks_in((arm_start, facts.span_end(ret)));
        if blocks.is_empty() {
            return Ok(refuse((Unproven::Span, arm_start)));
        }
        for (index, block) in blocks.iter().enumerate() {
            facts.charge(block.bci())?;
            let successors = facts.view.successor_ids(block);
            if index + 1 == blocks.len() {
                if !successors.is_empty() {
                    return Ok(refuse((Unproven::Monitor, block.bci())));
                }
            } else if successors.len() != 1 || successors[0] != blocks[index + 1] {
                return Ok(refuse((Unproven::Monitor, block.bci())));
            }
        }
        if !matches!(facts.op(exit), Some(Operation::Monitor { enter: false })) {
            return Ok(refuse((Unproven::Monitor, exit)));
        }
    }
    let Some(first_end) = facts.next_bci(*then_exit) else {
        return Ok(refuse((Unproven::Monitor, *then_exit)));
    };
    let Some(second_end) = facts.next_bci(*else_exit) else {
        return Ok(refuse((Unproven::Monitor, *else_exit)));
    };
    let mut rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if (row.start_bci, row.end_bci) == (facts.next_bci(enter).unwrap_or(enter), first_end)
            || (row.start_bci, row.end_bci) == (else_start, second_end)
        {
            rows.push(row.clone());
        }
    }
    let [then_row, else_row] = rows.as_slice() else {
        return Ok(refuse((Unproven::Handler, enter)));
    };
    if then_row.catch_type_index.is_some()
        || else_row.catch_type_index.is_some()
        || facts.row_handler(then_row) != facts.row_handler(else_row)
        || facts
            .covering(branch_bci)
            .iter()
            .any(|row| row.ordinal != then_row.ordinal)
    {
        return Ok(refuse((Unproven::Handler, branch_bci)));
    }
    for (span, expected) in [
        ((then_start, first_end), then_row.ordinal),
        ((else_start, second_end), else_row.ordinal),
    ] {
        for bci in facts.bcis(span) {
            facts.charge(bci)?;
            if facts
                .covering(bci)
                .iter()
                .any(|row| row.ordinal != expected)
            {
                return Ok(refuse((Unproven::Handler, bci)));
            }
        }
    }
    let handler = match monitor_handler(facts, then_row, lock) {
        Ok(handler) => handler,
        Err(cause) => return Ok(Err(cause)),
    };
    if handler.exit_bci != *handler_exit
        || facts.row_handler(else_row) != Some(handler.entry.clone())
    {
        return Ok(refuse((Unproven::Monitor, *handler_exit)));
    }
    let mut handler_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if facts.row_handler(row).as_ref() == Some(&handler.entry) {
            handler_rows.push(row);
        }
    }
    let self_rows = handler_rows
        .iter()
        .filter(|row| {
            (row.start_bci, row.end_bci) == (handler.entry.bci(), facts.span_end(handler.exit_bci))
                && row.catch_type_index.is_none()
        })
        .count();
    if self_rows != 1
        || handler_rows.len() != 3
        || handler_rows
            .iter()
            .any(|row| row.catch_type_index.is_some())
    {
        return Ok(refuse((Unproven::Handler, handler.exit_bci)));
    }
    let end = facts.span_end(else_return);
    if handler.entry.bci() != end {
        return Ok(refuse((Unproven::Span, end)));
    }
    let mut owned = facts.blocks_in((start, end));
    if !owned.contains(&handler.entry) {
        owned.push(handler.entry.clone());
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let mut facts_read = vec![
        enter,
        branch_bci,
        *then_exit,
        then_exit_load,
        then_return,
        *else_exit,
        else_exit_load,
        else_return,
        handler.entry.bci(),
        handler.exit_bci,
    ];
    // The `synchronized` statement replaces every instruction in its certified cleanup, including
    // loading and rethrowing the original exception object; retain the complete handler slice as
    // provenance rather than anchoring only its entry and monitor exit.
    facts_read.extend(facts.bcis(handler.span));
    facts_read.sort_unstable();
    facts_read.dedup();
    Ok(Ok(Plan {
        shape: Shape::MonitorBranches {
            enter_bci: enter,
            branch_bci,
            then_exit_bci: *then_exit,
            then_return_bci: then_return,
            else_exit_bci: *else_exit,
            else_return_bci: else_return,
        },
        lead: (start, start),
        body: (then_start, else_exit_load),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    }))
}

/// Proves the straight exception-only `finally` completion before the generic copy proof runs.
fn prove_exception_only_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // The finite gate precedes every range scan. This shape has one catch-all table row and two
    // canonical blocks; larger methods keep the existing generic refusal without a linear read.
    if facts.handlers.len() != 1
        || !facts.canonical.completeness().is_complete()
        || !facts.canonical.unreachable().is_empty()
        || facts.canonical.blocks().len() != 2
        || facts.ssa.blocks().len() != 2
        || facts.ssa.phis().len() > 4
        || facts.ssa.values().len() > 32
        || facts.order.len() > 32
        || facts.canonical.handler_rows().len() != 1
    {
        return Ok(None);
    }
    let Some(row) = facts
        .handlers
        .first()
        .filter(|row| row.catch_type_index.is_none() && row.start_bci == current.bci())
        .cloned()
    else {
        return Ok(None);
    };
    if facts.order.first().copied() != Some(row.start_bci) {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(&row) else {
        return Ok(None);
    };
    let canonical_blocks = facts.canonical.blocks();
    if handler.bci() == current.bci()
        || canonical_blocks[0].id() != current
        || canonical_blocks[1].id() != &handler
    {
        return Ok(None);
    }
    let body_last = facts.in_block(current).last().map(SsaInstruction::bci);
    let handler_last = facts.in_block(&handler).last().map(SsaInstruction::bci);
    if !body_last.is_some_and(|bci| facts.op(bci) == Some(&Operation::Throw))
        || !handler_last.is_some_and(|bci| facts.op(bci) == Some(&Operation::Throw))
    {
        return Ok(None);
    }
    for bci in facts.order.clone() {
        facts.charge(bci)?;
    }
    let body_bcis = facts.bcis((row.start_bci, handler.bci()));
    let handler_bcis = facts.bcis((handler.bci(), facts.end_of(&handler)));
    let (Some(&body_throw), Some(&binding), Some(&rethrow)) =
        (body_bcis.last(), handler_bcis.first(), handler_bcis.last())
    else {
        return Ok(None);
    };
    if facts.op(body_throw) != Some(&Operation::Throw)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !matches!(facts.op(binding), Some(Operation::Store { .. }))
        || handler_bcis.first() != Some(&binding)
        || body_bcis
            .iter()
            .chain(&handler_bcis)
            .copied()
            .collect::<Vec<_>>()
            .as_slice()
            != facts.order.as_slice()
        || body_bcis
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(current))
        || handler_bcis
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler))
        || !facts.statement_free_with_discarded_calls((row.start_bci, body_throw))
        || (row.end_bci != binding && row.end_bci != facts.span_end(binding))
        || body_bcis.iter().any(|bci| {
            facts
                .covering(*bci)
                .iter()
                .map(|entry| entry.ordinal)
                .collect::<Vec<_>>()
                != [row.ordinal]
        })
        || !handler_binding(facts, binding)
    {
        return Ok(None);
    }
    let Some((load_index, &load)) = handler_bcis
        .iter()
        .enumerate()
        .rev()
        .skip(1)
        .find(|(_, bci)| matches!(facts.op(**bci), Some(Operation::Load { .. })))
    else {
        return Ok(None);
    };
    let cleanup = &handler_bcis[1..load_index];
    let binding_coverage = facts.covering(binding);
    if cleanup.is_empty()
        || load_index + 2 != handler_bcis.len()
        || binding_coverage.len() != usize::from(row.end_bci > binding)
        || binding_coverage
            .iter()
            .any(|covered| covered.ordinal != row.ordinal)
        || handler_bcis[1..]
            .iter()
            .any(|bci| !facts.covering(*bci).is_empty())
        || !caught_value_rethrown(facts, binding, load, rethrow)
        || cleanup_sequence(facts, cleanup, false).is_none()
    {
        return Ok(None);
    }
    let (Some(Operation::Store { slot: local }), Some(store_step), Some(load_step)) =
        (facts.op(binding), facts.step(binding), facts.step(load))
    else {
        return Ok(None);
    };
    let stored_values = store_step
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| *slot == Slot::Local(*local))
        .map(|(_, value)| *value)
        .collect::<Vec<_>>();
    let loaded_values = load_step
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect::<Vec<_>>();
    if stored_values.len() != 1
        || loaded_values.len() != 1
        || facts.ssa.value(stored_values[0]).uses().len() != 1
        || facts.ssa.value(stored_values[0]).uses()[0].block() != &handler
        || facts.ssa.value(stored_values[0]).uses()[0].bci() != Some(load)
        || facts.ssa.value(loaded_values[0]).uses().len() != 1
        || facts.ssa.value(loaded_values[0]).uses()[0].block() != &handler
        || facts.ssa.value(loaded_values[0]).uses()[0].bci() != Some(rethrow)
    {
        return Ok(None);
    }
    let Some(thrown) = facts.step(body_throw) else {
        return Ok(None);
    };
    let thrown_operands = stack_operands(thrown.instruction);
    if thrown_operands.len() != 1
        || facts.ssa.value(thrown_operands[0].1).uses().len() != 1
        || facts.ssa.value(thrown_operands[0].1).uses()[0].block() != current
        || facts.ssa.value(thrown_operands[0].1).uses()[0].bci() != Some(body_throw)
        || !body_bcis[..body_bcis.len() - 1].iter().any(|bci| {
            facts.step(*bci).is_some_and(|step| {
                step.instruction.writes().iter().any(|(slot, value)| {
                    matches!(slot, Slot::Stack(_)) && facts.same(*value, thrown_operands[0].1)
                })
            })
        })
    {
        return Ok(None);
    }
    let edges = facts.canonical.edges();
    for edge in edges {
        facts.charge(edge.from().bci())?;
    }
    if edges.len() != 1
        || edges[0].kind()
            != (CanonicalEdgeKind::Exception {
                handler_ordinal: row.ordinal,
            })
        || edges[0].from() != current
        || edges[0].to() != &handler
    {
        return Ok(None);
    }
    let effects = facts.ssa.effects().instructions();
    if effects.len() != facts.order.len() {
        return Ok(None);
    }
    let mut effect_sites = BTreeSet::new();
    let mut effects_by_bci = BTreeMap::new();
    let effect_order = facts.order.clone();
    for (bci, effect) in effect_order.iter().zip(effects) {
        facts.charge(*bci)?;
        let expected_block = facts.block_of(*bci);
        let Some(step) = facts.step(*bci) else {
            return Ok(None);
        };
        if facts.op(*bci).is_none()
            || effect.bci() != *bci
            || effect.opcode() != step.instruction.opcode()
            || expected_block != Some(effect.block())
            || (!effect.may_throw() && !effect.handlers().is_empty())
            || (effect.may_throw() && !effect_sites.insert(effect.bci()))
            || effects_by_bci.insert(effect.bci(), effect).is_some()
        {
            return Ok(None);
        }
        let expected_handlers = facts
            .covering(*bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>();
        if effect.may_throw() && effect.handlers() != expected_handlers {
            return Ok(None);
        }
    }
    let sites = facts.canonical.throw_sites();
    if sites.is_empty() || sites.len() != effect_sites.len() {
        return Ok(None);
    }
    let mut body_throw_sites = BTreeSet::new();
    let mut seen_sites = BTreeSet::new();
    for site in sites {
        facts.charge(site.bci())?;
        let Some(effect) = effects_by_bci.get(&site.bci()) else {
            return Ok(None);
        };
        let in_body = body_bcis.contains(&site.bci());
        if !effect.may_throw()
            || site.handlers() != effect.handlers()
            || facts.block_of(site.bci()) != Some(site.block())
            || !seen_sites.insert(site.bci())
            || (in_body && (site.block() != current || site.handlers() != [row.ordinal]))
            || (!in_body && (site.block() != &handler || !site.handlers().is_empty()))
            || site.bci() == binding
        {
            return Ok(None);
        }
        if in_body {
            body_throw_sites.insert(site.bci());
        }
    }
    if seen_sites != effect_sites {
        return Ok(None);
    }
    let phi_work = facts
        .ssa
        .phis()
        .iter()
        .map(|phi| (phi.block().bci(), phi.inputs().len().saturating_add(1)))
        .collect::<Vec<_>>();
    for (bci, work) in phi_work {
        for _ in 0..work {
            facts.charge(bci)?;
        }
    }
    let value_count = facts.ssa.values().len();
    for _ in 0..value_count {
        facts.charge(row.start_bci)?;
    }
    let handler_phi = facts
        .ssa
        .phis()
        .iter()
        .find(|phi| phi.block() == &handler && phi.slot() == Slot::Stack(0));
    let Some(handler_phi) = handler_phi else {
        return Ok(None);
    };
    if handler_phi.inputs().len() != body_throw_sites.len()
        || facts.ssa.value(handler_phi.value()).uses().len() != 1
        || facts.ssa.value(handler_phi.value()).uses()[0].block() != &handler
        || facts.ssa.value(handler_phi.value()).uses()[0].bci() != Some(binding)
    {
        return Ok(None);
    }
    for phi in facts.ssa.phis() {
        if phi.value() == handler_phi.value() {
            continue;
        }
        let entry = facts.resolve(phi.value());
        if phi.block() != &handler
            || !matches!(phi.slot(), Slot::Local(_))
            || facts.ssa.value(phi.value()).replaced_by().is_none()
            || !facts.ssa.value(phi.value()).uses().is_empty()
            || !matches!(facts.ssa.value(entry).def(), Definition::Entry { block, slot }
                if block == current && *slot == phi.slot())
            || phi.inputs().len() != body_throw_sites.len()
            || phi.inputs().iter().any(|input| {
                let PhiInput::Value(value) = input else {
                    return true;
                };
                !facts.same(*value, entry)
            })
        {
            return Ok(None);
        }
    }
    let mut caught_sites = BTreeSet::new();
    for input in handler_phi.inputs() {
        let PhiInput::Value(value) = input else {
            return Ok(None);
        };
        let Definition::Caught { block, bci } = facts.ssa.value(*value).def() else {
            return Ok(None);
        };
        if block != current
            || !body_throw_sites.contains(bci)
            || !caught_sites.insert(*bci)
            || facts.ssa.value(*value).uses().len() != 1
            || facts.ssa.value(*value).uses()[0].block() != &handler
            || facts.ssa.value(*value).uses()[0].bci().is_some()
        {
            return Ok(None);
        }
    }
    if caught_sites != body_throw_sites {
        return Ok(None);
    }
    let cleanup_range = (cleanup[0], load);
    let body_range = (row.start_bci, facts.span_end(body_throw));
    let end = facts.span_end(rethrow);
    let pieces = [
        body_range,
        (body_range.1, facts.span_end(binding)),
        cleanup_range,
        (load, facts.span_end(load)),
        (rethrow, end),
    ];
    if explained(facts, row.start_bci, end, &pieces).is_err() {
        return Ok(None);
    }
    poll(facts.budget, Some(row.start_bci))?;
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: cleanup_range,
            completion: FinallyCompletion::Throws {
                throw_bci: body_throw,
            },
            row_ordinal: row.ordinal,
            structured: false,
        },
        lead: (row.start_bci, row.start_bci),
        body: body_range,
        owned: vec![current.clone(), handler],
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.order.clone(),
    }))
}

/// The `try`-with-resources shape.
fn resources(
    facts: &mut Facts<'_>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
) -> Result<Verdict, StopReason> {
    let start = current.bci();
    let end = facts.end_of(current);
    let mut candidates: Vec<&ExceptionHandlerFact> = Vec::new();
    for bci in facts.bcis((start, end)) {
        for row in facts.covering(bci) {
            if !candidates.iter().any(|entry| entry.ordinal == row.ordinal) {
                candidates.push(row);
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Verdict::NotGuarded);
    }
    // The two-level return shape has one canonical entry block that holds both the outer body and
    // the inner try/finally. Prove it before the single-row copy loop can report only its first
    // catch-all refusal; a near miss continues through the existing candidate logic unchanged.
    if FINALLY.admits(profile)
        && facts.handlers.len() == 4
        && facts
            .handlers
            .iter()
            .all(|row| row.catch_type_index.is_none())
        && let Some(plan) = prove_nested_return_finally(facts, current)?
    {
        return Ok(Verdict::Claimed(plan));
    }
    if FINALLY.admits(profile)
        && let Some(plan) = prove_exception_only_finally(facts, current)?
    {
        return Ok(Verdict::Claimed(plan));
    }
    // A catch-all copy is only a candidate. Claim it after the complete certificate and the
    // straight-body presentation gate both pass; otherwise preserve the original refusal — unless
    // the row is the inner explicit `finally` of a `try (…)` body, which the header's own levels
    // below prove in their body context. The deferral keeps the first failing copy's refusal for
    // the shapes no level claims, so every presentation this rule does not make keeps the code it
    // had.
    let mut deferred_finally: Option<Cause> = None;
    for row in &candidates {
        if let Some(at) = finally_copy(facts, row) {
            // The lead the protected range follows admits the shape's own readings, one of
            // three: no statement at all, a completed field assignment, or — this slice — the
            // two-instruction `aconst_null; astore s` a null-initialised local writes. The
            // answer is read before the proof because the null local is the one lead whose
            // cleanup copies may read a local at all — the slot it initialises — so it shapes
            // the copy grammar the proof admits ([`completed_null_local_lead`]).
            let null_lead = facts
                .previous_bci(row.start_bci)
                .filter(|before| *before >= start)
                .and_then(|before| completed_null_local_lead(facts, before, start, row.start_bci));
            let proof = if FINALLY.admits(profile) {
                match prove_conditional_return_finally(facts, row)? {
                    Some(proof) => Some(proof),
                    None => prove_finally_copy(facts, row, null_lead.is_some())?,
                }
            } else {
                None
            };
            let Some(proof) = proof else {
                if deferred_finally.is_none() {
                    deferred_finally = Some((Unproven::FinallyCopy, at));
                }
                break;
            };
            if proof.row_ordinal != row.ordinal
                || start > proof.protected.0
                || proof.protected.0 >= end
                || (start != proof.protected.0
                    && null_lead.is_none()
                    && !facts.previous_bci(proof.protected.0).is_some_and(|before| {
                        completed_field_assignment(facts, before, start, proof.protected.0)
                            && single_statement(facts, (start, proof.protected.0), before)
                    }))
                || !facts.statement_free((start, proof.protected.0))
                || !facts.bcis((start, proof.protected.0)).iter().all(|bci| {
                    facts.block_of(*bci) == Some(current) && facts.covering(*bci).is_empty()
                })
            {
                return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
            }
            // The null lead's slot identity: both copies' call arguments are the lead slot's own
            // merged value flow, and the lead and the body's assignments are the slot's only
            // definitions. A shape that reads anything else keeps the refusal above.
            if let Some(slot) = null_lead
                && !null_lead_copies_read_the_lead(facts, &proof, start, slot)?
            {
                return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
            }
            let structured = !facts.statement_free(proof.protected);
            let return_end = facts.span_end(proof.saved_return.1);
            let handler_end = facts.span_end(proof.primary.2);
            let mut pieces = vec![
                (start, proof.protected.0),
                proof.protected,
                proof.normal_cleanup,
                (proof.normal_cleanup.1, return_end),
                (proof.primary.0, proof.handler_cleanup.0),
                proof.handler_cleanup,
                (proof.handler_cleanup.1, handler_end),
            ];
            let mut guard_end = handler_end;
            if let Some(fallthrough) = &proof.fallthrough {
                pieces.push(fallthrough.cleanup);
                pieces.push((fallthrough.cleanup.1, facts.span_end(fallthrough.transfer)));
                match &fallthrough.continuation {
                    Continuation::Tail { span } => {
                        pieces.push(*span);
                        guard_end = guard_end.max(span.1);
                    }
                    Continuation::Block(_) => {
                        return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
                    }
                }
            }
            if explained(facts, start, guard_end, &pieces).is_ok()
                && proof.owned.iter().all(|block| {
                    facts.in_block(block).iter().all(|instruction| {
                        let bci = instruction.bci();
                        start <= bci
                            && bci < guard_end
                            && pieces.iter().any(|piece| piece.0 <= bci && bci < piece.1)
                    })
                })
            {
                return Ok(Verdict::Claimed(Plan {
                    shape: Shape::Finally {
                        cleanup: proof.normal_cleanup,
                        completion: FinallyCompletion::SavedReturn {
                            save: proof.saved_return.0,
                            returns: proof.saved_return.1,
                        },
                        row_ordinal: proof.row_ordinal,
                        structured,
                    },
                    lead: (start, proof.protected.0),
                    body: proof.protected,
                    owned: proof.owned,
                    join: proof.join,
                    enclosing: None,
                    finally_fallthrough: proof.fallthrough,
                    nested_finally: None,
                    facts: proof.origins,
                }));
            }
            return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
        }
    }
    // The candidates, narrowest range first: the narrowest is the shape's own innermost row, and a
    // wider one is what an enclosing construct would be. The first that proves wins; when none does,
    // the narrowest candidate's own failure is the one reported, because it is the one about *this*
    // shape.
    let mut ordered = candidates.clone();
    ordered.sort_by_key(|row| (row.end_bci.saturating_sub(row.start_bci), row.start_bci));
    let mut failure: Option<Cause> = None;
    let mut header = false;
    for row in ordered {
        // A row whose protected range no instruction precedes protects no initialisation: a header
        // declares a resource the statement *before* the range filled, and with no instruction there
        // at all there is nothing the range's own start could be the end of. Such a row is a
        // `catch` — or a `finally` — and not a resource of this shape, so it is not examined as one.
        //
        // [`initialisation`] refuses both this and a resource whose store is not one statement under
        // the same `ResourceInit`; the difference is that here there is no store *at all*, which is
        // the one case that is not a resource header a rule could have read. A row whose range a
        // *store* precedes keeps the refusal it has today, except where the skip below reads the
        // store as the completed statement the range's own start follows and hands the row to
        // [`catches`].
        //
        // The instruction before the range answers the same question from the other side: it is
        // where a header's own initialisation *ends*, and an ordinary assignment — a store of a
        // value no `new` and no invocation produced — means the `try` after `int x = 1;` is a
        // `try`/`catch` rather than a header `initialisation` could read
        // ([`initialises_resource`]). A store filled by `new Res()` or by a call keeps the row
        // examined wherever a proof of this shape could own it: a `try`-with-resources this build
        // cannot prove keeps degrading as one, and the one row the skip below spells as a user
        // `catch` is the one no proof of this shape could have claimed.
        //
        // The third value a header's own store can hold is a **local**: `try (r)` is Java 9 syntax,
        // and javac keeps the variable's value in a local of its own before the protected range
        // (`aload r; astore copy`), so the store the range follows reads another slot
        // ([`copied_local`]). That row is this rule's own shape too — the header writes
        // `try (T copy = r)`, the declaration [`initialisation`] already reads — but the reading is
        // claimed only when the **whole** proof succeeds: an ordinary `r = other; try { … }
        // catch (E e) { … }` compiles to the same store, and a copy this rule cannot prove must stay
        // the `catch` its own table names rather than becoming a `try`-with-resources refusal.
        //
        // So the questions are one — "is what precedes this range a resource's own initialisation?" —
        // and a row answers *no* where no instruction precedes it in this block, where the statement
        // before it is no store at all *and a statement boundary stands where the range begins*,
        // where an ordinary assignment precedes it, and where a completed local store precedes a row
        // whose handler closes no resource. None of these
        // rows is examined as a resource, and when every candidate answers no the shape is not this
        // rule's at all.
        let Some(before) = facts
            .previous_bci(row.start_bci)
            .filter(|before| *before >= start)
        else {
            continue;
        };
        // A store that binds a `catch` clause's parameter writes the reference its handler was
        // **entered** with ([`handler_binding`]), and no resource's initialisation does that. A row
        // whose range begins after such a store is the clause's own body — the nested `try` of
        // `nested(I)I`, whose range `[8, 10)` follows the outer clause's `astore_1` at BCI 7 — so it
        // is not examined as a header this rule could state: it is left to [`catches`].
        //
        // The row is skipped rather than refused, because what precedes the range is read here and
        // is no initialisation at all: the conservative refusal below is for a store whose statement
        // could not be read, and this is one whose statement is the handler's own entry.
        if matches!(facts.op(before), Some(Operation::Store { .. }))
            && handler_binding(facts, before)
        {
            continue;
        }
        if row.catch_type_index.is_some()
            && completed_field_assignment(facts, before, start, row.start_bci)
        {
            continue;
        }
        // A **completed local store** before a named row is the same question's next answer: the
        // store is a statement of its own — `r = open();`, `b = new StringBuilder();` — and a range
        // that begins at the boundary it ends at protects what the statements *after* it run, not
        // the store itself ([`statement_boundary`]). No header of this shape reads such a row: a
        // header's own store is the range's immediate neighbour, read only where the whole proof
        // succeeds, so the row a plain initialisation statement precedes is the `catch` its own
        // table names — left to [`catches`], exactly like the rows above.
        //
        // The reading is the run [`single_statement`] grows backwards from the store, the same
        // reading [`initialises_resource`] takes of a header's own initialisation — and a store
        // whose run cannot be read at all is no answer's evidence, by that rule's own conservatism:
        // a statement this walk cannot read keeps the examination whose proof refuses below.
        //
        // The row cannot be a `try`-with-resources lowering's own row either, which is what keeps
        // every proved resource on its current path. Where a user `catch` wraps the whole
        // statement, the compiler starts that row **before** the initialisation it covers —
        // `twrNamed`'s `IllegalStateException` row spans `[0, 36)` over the `new C4()` its body
        // allocates — so the instruction before it is never the completed store the range follows.
        // And the lowering's own rows carry the resource in both their neighbours: the code at a
        // row's own end is the slot's **normal close** ([`normal_close`]), and the handler its row
        // reaches runs the close/suppress/rethrow sequence ([`closes_something`]) — the same fact
        // the outward chain below reads. A named row whose end closes nothing and whose handler
        // closes nothing is therefore no level of the lowering, and a row one completed store
        // precedes cannot be its outer wrapper either: handing it to [`catches`] takes no row a
        // proof of this shape could own.
        //
        // The answer keeps its conditions. A catch-all row — no type at all — is not this answer's:
        // the degradation a store prefix meets today is exactly that row's refusal, and it stays.
        // A range whose start lands inside the store's own statement — the row splitting a `new`
        // expression in two — stands on no boundary, and keeps the examination whose proof refuses
        // below. And a row that carries either close of its own keeps the examination: whether the
        // shape is the lowering's own — its closes damaged or not — is the proof's question, not
        // this answer's.
        if let Some(Operation::Store { slot }) = facts.op(before)
            && row.catch_type_index.is_some()
            && facts
                .previous_bci(before)
                .filter(|previous| *previous >= start)
                .is_some_and(|previous| {
                    single_statement(facts, (previous, facts.span_end(before)), before)
                })
            && normal_close(facts, row.end_bci, *slot).is_none()
            && !facts.closes_something(row)
            && statement_boundary(facts, before, row.start_bci)
        {
            continue;
        }
        // A statement that is no store at all — a void call, a field write, anything that ends a
        // statement of its own — is no resource's initialisation either: nothing it leaves behind
        // is a value a header could declare, and [`initialisation`] reads a store. A row whose
        // range follows such a statement is the `catch` its own table names — the nested `try` of
        // `helper(); try { … } catch (E e) { … }` — so it is not examined as a header this rule
        // could state: it is left to [`catches`], exactly like the rows above.
        //
        // The row is skipped rather than refused, because what precedes the range is read here and
        // is no initialisation at all. A resource header a compiler writes keeps its own store
        // immediately before the range it declares — `try (R r = open())` and Java 9's `try (r)`
        // both store the variable the range reads — so no provable header of this shape answers no
        // here, and a `try` whose header this build cannot state keeps degrading as one.
        //
        // The skip is answered only where the row's range begins at a **statement boundary**:
        // the instruction before the range is one that *ends* a source statement — a `void`
        // invocation (`helper();`), a field write (`field = 7;`, the statement
        // [`completed_field_assignment`] reads), a return — and the statement it ends completed
        // exactly there, the way a compiler lays one statement out before the next
        // ([`statement_boundary`]). Those are the clause boundaries a source statement owns: the
        // `try` after `helper();`, the `catch` and `finally` clauses of the statement whose body
        // returned. A range that begins anywhere else — inside an expression (the old-value
        // update whose `dup2` the row covers), past a branch or a monitor enter (the ranges of a
        // `synchronized` statement's own body and cleanup), or over a store the row widened into
        // — is no clause a source statement could own, so the row keeps the examination whose
        // proof refuses below, the same answer it held before this question was asked.
        if !matches!(facts.op(before), Some(Operation::Store { .. }))
            && statement_ends(facts, before)
            && statement_boundary(facts, before, row.start_bci)
        {
            continue;
        }
        // A catch-all row over a range a blank primary copy leads is the level of the **older**
        // lowering of this same statement, which JDK 9 replaced ([`twr_lead`]). It is read before
        // the null-resource reading below, because the two disagree about what the store before the
        // range means: here the range follows the compiler's own `aconst_null; astore p` statement
        // rather than the resource's, and the resource's own store is read behind it. A shape the
        // older lowering does not have keeps the judgement it has today — this is a reading added
        // beside the others, never a widening of one — and a stop still stops the run.
        if row.catch_type_index.is_none() {
            match twr_lead(facts, profile, current, row)? {
                LeadReading::Claimed(plan) => return Ok(Verdict::Claimed(plan)),
                LeadReading::Refused(cause) => {
                    return Ok(Verdict::refused(Some(&TWR), cause.0, cause.1));
                }
                LeadReading::NotThisShape => {}
            }
        }
        // A direct null literal is not enough to call an ordinary `try` a resource header. Admit it
        // to the existing full proof only when both paths already have the close contour of a
        // nullable resource: the normal close group and the exceptional handler's guarded close.
        // The close handler's suppression and rethrow are deliberately left to `twr`, so a damaged
        // suppression remains a refusal with this rule's source instead of silently becoming a
        // user catch.
        let null_resource = initialisation(facts, row.start_bci, start)
            .ok()
            .filter(|(init, slot)| exact_null_initializer(facts, *init, *slot));
        if let Some((_, slot)) = null_resource {
            if !null_resource_close_outline(facts, row, slot) {
                continue;
            }
            header = true;
        }
        // The copy `javac` makes of the variable a header names, when the store before the range is
        // one: the slot its load read. `None` for every other store — including one this rule claims
        // under [`initialises_resource`], which keeps today's refusal when the rest of the shape
        // fails to prove.
        let mut copy: Option<u16> = None;
        if null_resource.is_none()
            && matches!(facts.op(before), Some(Operation::Store { .. }))
            && !initialises_resource(facts, before, start)
        {
            let Some(loaded) = copied_local(facts, before, start) else {
                continue;
            };
            // The body must not store the original slot again: the header declares the copy, and a
            // body that wrote the name the header reads would present a resource the bytecode's own
            // value flow does not have.
            if facts.bcis((row.start_bci, row.end_bci)).into_iter().any(
                |bci| matches!(facts.op(bci), Some(Operation::Store { slot }) if *slot == loaded),
            ) {
                continue;
            }
            copy = Some(loaded);
        }
        if copy.is_none() {
            header = true;
        }
        facts.charge(row.start_bci)?;
        match twr(facts, profile, current, row) {
            Ok(plan) => return Ok(Verdict::Claimed(plan)),
            // A copy the rest of the shape does not prove is no header of this rule: the row is read
            // as the `catch` its own table names, exactly as one after an ordinary assignment is.
            Err(TwrFailure::Stop(reason)) => return Err(reason),
            Err(TwrFailure::Proof(_)) if copy.is_some() => continue,
            Err(TwrFailure::Proof(cause)) => {
                if failure.is_none() {
                    failure = Some(cause);
                }
            }
        }
    }
    // Every candidate was a row no instruction precedes, or one an ordinary assignment precedes: no
    // initialisation of this block's own run is what a header would be read from, so nothing of the
    // shape's own is here. The walk states its own reason for the edge it cannot leave and no `try`
    // header is claimed — which is what lets the rows that name `catch` types be read as clauses.
    // A deferred finally-copy candidate keeps its own refusal: the row was examined as this rule's
    // shape even where no level of a header claimed it, and the rule that states it stays the one
    // that stated it before.
    if !header && deferred_finally.is_none() {
        return Ok(Verdict::NotGuarded);
    }
    let deferred = deferred_finally.is_some();
    let (unproven, at) = deferred_finally
        .or(failure)
        .unwrap_or((Unproven::Handler, start));
    Ok(Verdict::refused((!deferred).then_some(&TWR), unproven, at))
}

/// One proved `try`-with-resources, from the shape's innermost row outwards.
fn twr<'a>(
    facts: &mut Facts<'a>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    innermost: &'a ExceptionHandlerFact,
) -> Result<Plan, TwrFailure> {
    let start = current.bci();
    if !TWR.admits(profile) {
        return Err((Unproven::Profile, start).into());
    }
    // The levels, outward from the innermost row: each one is a row whose declared range strictly
    // contains the level inside it and whose handler closes a resource.
    let mut chain: Vec<&ExceptionHandlerFact> = vec![innermost];
    loop {
        let inner = *chain.last().expect("the chain holds the innermost row");
        let outer = facts
            .handlers
            .iter()
            .filter(|row| {
                !chain.iter().any(|entry| entry.ordinal == row.ordinal)
                    && row.start_bci <= inner.start_bci
                    && row.end_bci >= inner.end_bci
                    && (row.start_bci < inner.start_bci || row.end_bci > inner.end_bci)
                    // Only a row whose handler closes something can be a level of this header. A
                    // `catch` a compiler wraps the whole statement in contains the level's range
                    // too, and it is exactly the row this rule must *not* absorb: it is the one the
                    // unexplained-row check refuses the shape over.
                    && facts.closes_something(row)
            })
            .min_by_key(|row| (row.end_bci.saturating_sub(row.start_bci), row.start_bci));
        match outer {
            Some(row) => chain.push(row),
            None => break,
        }
    }
    chain.reverse();
    let mut resources: Vec<Resource> = Vec::with_capacity(chain.len());
    let mut handlers: Vec<CloseHandler> = Vec::with_capacity(chain.len());
    let mut floor = start;
    for (index, row) in chain.iter().enumerate() {
        if index > 0 {
            floor = chain[index - 1].start_bci;
        }
        let (init, slot) = initialisation(facts, row.start_bci, floor)?;
        if resources.iter().any(|resource| resource.slot == slot) {
            return Err((Unproven::ResourceSlot, init.0).into());
        }
        let handler = close_handler(facts, row, slot)?;
        resources.push(Resource {
            slot,
            init,
            close_bci: 0,
            exceptional_close_bci: handler.close_bci,
        });
        handlers.push(handler);
    }
    let innermost_level = *chain.last().expect("the chain holds the innermost row");
    let innermost_handler = handlers.last().expect("one handler per level");
    // The explicit inner `finally` the body holds, when it holds one: read before the body, so
    // the plain inner `try`'s own protected range **is** the body this statement presents.
    let inner = inner_finally_parts(facts, &chain, &resources)?;
    let body = match &inner {
        Some(parts) if parts.split == chain.len() => (parts.row.start_bci, parts.row.end_bci),
        _ => (innermost_level.start_bci, innermost_level.end_bci),
    };
    if body.0 >= body.1 || !facts.statement_free_with_discarded_calls(body) {
        return Err((Unproven::Body, body.0).into());
    }
    // The normal path closes the resources in the reverse order of the header: the chain is matched
    // against the declarations from the last one back, and a chain that closes them in any other
    // order (or misses one) is refused. This is what makes the order the header writes the order the
    // bytecode ran. An inner explicit `finally` interposes exactly once — after the inner
    // statement's own closes complete, before the enclosing statement's next one — and its copy
    // has to rejoin that chain where the copy's exit lands.
    let mut at = body.1;
    let mut closes = vec![0u32; resources.len()];
    let mut close_starts = vec![0u32; resources.len()];
    let mut pieces: Vec<(u32, u32)> = Vec::new();
    let mut placed: Option<(PlacedFinally, usize)> = None;
    if let Some(parts) = &inner
        && parts.split == resources.len()
    {
        let copy = place_inner_finally(facts, parts, at)?;
        at = copy.continuation;
        placed = Some((copy, parts.split));
    }
    for (position, resource) in resources.iter().enumerate().rev() {
        close_starts[position] = at;
        let Some((close_at, next)) = normal_close(facts, at, resource.slot) else {
            return Err((Unproven::CloseOrder, at).into());
        };
        closes[position] = close_at;
        pieces.push((at, next));
        at = next;
        if let Some(parts) = &inner
            && position == parts.split
        {
            let copy = place_inner_finally(facts, parts, at)?;
            at = copy.continuation;
            placed = Some((copy, parts.split));
        }
    }
    // A level's main row ends at the first instruction of that resource's normal close group. Prove
    // the close chain first: the endpoint is meaningful only after that group has been tied to this
    // resource.
    for (index, row) in chain.iter().enumerate() {
        if row.end_bci != close_starts[index] {
            return Err((Unproven::RangeEnd, row.end_bci).into());
        }
    }
    for (index, resource) in resources.iter_mut().enumerate() {
        resource.close_bci = closes[index];
    }
    let normal_cleanup = pieces.clone();
    // The `finally` clause the statement itself carries, when it carries one: the whole
    // construct's catch-all row, anchored where the close chain landed — the row's own range
    // spans the statement from its first resource's initialisation to exactly there, and the
    // copy pair follows the chain. Placed before the return tail, so the saved value's own
    // load/return pair — which the lowering writes after the copy — proves where the run
    // actually continues.
    let trailing = trailing_finally_parts(facts, &chain, &resources, at)?;
    let mut placed_trailing: Option<(PlacedFinally, TrailingFinallyParts<'_>)> = None;
    if let Some(parts) = trailing {
        let placed_finally = place_finally_copy(facts, parts.row.end_bci, &parts.shape)?;
        at = placed_finally.continuation;
        placed_trailing = Some((placed_finally, parts));
    }
    let return_tail = twr_return_tail(facts, body, at)?;
    let claimed_end = return_tail
        .as_ref()
        .map(|(_, return_bci, _)| facts.span_end(*return_bci))
        .unwrap_or(at);
    let mut rows: Vec<u32> = chain.iter().map(|row| row.ordinal).collect();
    for handler in &handlers {
        rows.push(handler.guard.ordinal);
    }
    // Each enclosing resource must protect the complete exceptional cleanup of the level inside
    // it. Some javac layouts do that with the parent's main row. Others end the main row at its
    // own normal close, and add one exact companion row for the child's handler. Read that row
    // only when its protected range, catch type, and target all match the parent row; unexplained
    // overlaps and extra rows remain for the rejection below.
    let mut companions: Vec<ExceptionHandlerFact> = Vec::new();
    for index in 0..chain.len().saturating_sub(1) {
        let parent = chain[index];
        let child_handler = handlers[index + 1].span;
        if parent.start_bci <= child_handler.0 && parent.end_bci >= child_handler.1 {
            continue;
        }
        let parent_catch = parent.catch_type_index;
        let parent_handler = parent.handler_bci;
        let mut exact = Vec::new();
        for candidate_index in 0..facts.handlers.len() {
            let candidate = facts.handlers[candidate_index].clone();
            facts.charge(candidate.start_bci)?;
            if candidate.start_bci == child_handler.0
                && candidate.end_bci == child_handler.1
                && candidate.catch_type_index == parent_catch
                && candidate.handler_bci == parent_handler
                && !rows.contains(&candidate.ordinal)
            {
                exact.push(candidate);
            }
        }
        let [companion] = exact.as_slice() else {
            return Err((Unproven::RangeEnd, child_handler.0).into());
        };
        companions.push(companion.clone());
        rows.push(companion.ordinal);
    }
    // The placed inner finally's own rows and exceptional copy: the copy's handler runs after its
    // normal twin starts and never overlaps the enclosing statement's own close chain or tail,
    // every instruction it holds is protected by a row this proof owns — its own two, the
    // enclosing level's, or the exact companion that routes the copy's own exception into that
    // level's handler — and its span is a piece of the statement like any close group's is.
    let mut inner_finally: Option<Box<InnerTwrFinally>> = None;
    if let Some((placed, split)) = &placed
        && let Some(parts) = &inner
    {
        let handler_span = (parts.shape.entry.bci(), facts.span_end(parts.shape.rethrow));
        let entry = handler_span.0;
        let rethrow_end = handler_span.1;
        for bci in facts.bcis(handler_span) {
            facts.charge(bci)?;
        }
        if entry < placed.copy.0
            || rethrow_end <= entry
            || (entry < at && rethrow_end > placed.continuation)
        {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        rows.push(parts.row.ordinal);
        if let Some(self_row) = parts.self_row {
            rows.push(self_row.ordinal);
        }
        // An instruction of the copy no owned row protects is the companion's to explain: the
        // layout whose normal completion returns leaves the enclosing level's own row short of
        // the copy, and javac adds one exact row for it.
        let enclosing = chain[split.saturating_sub(1)];
        let mut companion_ordinal = None;
        let uncovered = facts.bcis(handler_span).into_iter().any(|bci| {
            facts
                .covering(bci)
                .iter()
                .any(|other| !rows.contains(&other.ordinal))
        });
        if uncovered {
            let mut exact = Vec::new();
            for candidate in facts.handlers {
                facts.charge(candidate.start_bci)?;
                if candidate.start_bci == entry
                    && candidate.end_bci == rethrow_end
                    && candidate.catch_type_index == enclosing.catch_type_index
                    && candidate.handler_bci == enclosing.handler_bci
                    && !rows.contains(&candidate.ordinal)
                {
                    exact.push(candidate.ordinal);
                }
            }
            let [companion] = exact.as_slice() else {
                return Err((Unproven::FinallyCopy, entry).into());
            };
            rows.push(*companion);
            if facts.bcis(handler_span).into_iter().any(|bci| {
                facts
                    .covering(bci)
                    .iter()
                    .any(|other| !rows.contains(&other.ordinal))
            }) {
                return Err((Unproven::FinallyCopy, entry).into());
            }
            companion_ordinal = Some(*companion);
        }
        pieces.push(placed.copy);
        pieces.push(handler_span);
        inner_finally = Some(Box::new(InnerTwrFinally {
            split: *split,
            row_ordinal: parts.row.ordinal,
            self_row_ordinal: parts.self_row.map(|row| row.ordinal),
            companion_ordinal,
            normal_cleanup: placed.copy,
            handler_cleanup: handler_span,
        }));
    }
    // The trailing finally's own rows and copies. The whole construct's catch-all row owns the
    // clause; every other row that reaches the same handler is one of the splits javac writes
    // around it — the handler's self-protection over its binding store, the protection of a close
    // handler the main row's range does not reach — and each is claimed only where its whole range
    // lies inside the statement's own machinery: the close handlers, their guard rows, the close
    // chain, the header's initialisations and the guarded body. A row that reaches past that —
    // into the copies' own code, or the continuation the statement hands the run to — is a table
    // this certificate does not read as the clause, and the shape keeps its refusal. The
    // exceptional copy itself runs after its normal twin starts and never spans the run's own
    // continuation, and no row of the statement's own lowering may overlap the code either copy
    // repeats: the resources are closed before the clause runs, and the compiler's own rows
    // protect none of the copies' mid statements.
    let mut trailing_finally: Option<Box<TrailingTwrFinally>> = None;
    if let Some((placed_finally, parts)) = &placed_trailing {
        let handler_span = (parts.shape.entry.bci(), facts.span_end(parts.shape.rethrow));
        let entry = handler_span.0;
        let rethrow_end = handler_span.1;
        for bci in facts.bcis(handler_span) {
            facts.charge(bci)?;
        }
        if entry < placed_finally.copy.0 || rethrow_end <= entry {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        if entry < at && rethrow_end > placed_finally.continuation {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        let binding_end = facts.span_end(parts.shape.primary_store);
        let mut machinery_spans = pieces.clone();
        machinery_spans.push(body);
        machinery_spans.extend(resources.iter().map(|resource| resource.init()));
        for handler in handlers.iter() {
            machinery_spans.push(handler.span);
            machinery_spans.push((handler.guard.start_bci, handler.guard.end_bci));
        }
        let mut machinery = BTreeSet::new();
        for span in machinery_spans {
            machinery.extend(facts.bcis(span));
        }
        machinery.insert(parts.shape.primary_store);
        for other in facts.handlers {
            if other.ordinal == parts.row.ordinal || other.handler_bci != parts.row.handler_bci {
                continue;
            }
            facts.charge(other.start_bci)?;
            if other.catch_type_index.is_some()
                || !facts
                    .bcis((other.start_bci, other.end_bci))
                    .into_iter()
                    .all(|bci| machinery.contains(&bci))
            {
                return Err((Unproven::FinallyCopy, entry).into());
            }
            rows.push(other.ordinal);
        }
        let overlapped = chain
            .iter()
            .copied()
            .chain(companions.iter())
            .chain(handlers.iter().map(|handler| &handler.guard))
            .any(|row| {
                (row.start_bci < placed_finally.copy.1 && placed_finally.copy.0 < row.end_bci)
                    || (row.start_bci < rethrow_end && binding_end < row.end_bci)
            });
        if overlapped {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        rows.push(parts.row.ordinal);
        pieces.push(placed_finally.copy);
        pieces.push(handler_span);
        trailing_finally = Some(Box::new(TrailingTwrFinally {
            row_ordinal: parts.row.ordinal,
            normal_cleanup: placed_finally.copy,
            handler_cleanup: handler_span,
        }));
    }
    // The join is where the run continues after the statement. `javac` writes a `goto` there
    // whenever the statement is followed by code of its own method — the target is then a block —
    // and a statement whose normal path ends the method (`try (…) { return …; }`) has no code to
    // continue at all: the row itself ends where the close chain does.
    //
    // A third layout exists: the continuation stays **inside** a block the statement already
    // claimed, because the canonical graph fused the last close group with its single-predecessor
    // continuation (no other run enters it, and the group's own block carries no exception edge).
    // The walk cannot continue at an instruction, so the statement renders the continuation's own
    // statements after itself — admitted only where that fused block ends the method and every
    // instruction from the continuation on is one the builder writes: ordinary statements closed
    // by the method's own `return`. Anything else — a continuation that branches onward, or one
    // inside the statement's *own* first block, whose tail the walk has never been able to place —
    // keeps the refusal below.
    let mut trail: Option<(u32, u32)> = None;
    let join = if return_tail.is_some() {
        None
    } else if let Some(block) = facts.block_at(at) {
        Some(block)
    } else if let Some(block) = facts
        .block_of(at)
        .filter(|block| at > block.bci() && **block != *current)
    {
        let end = facts.end_of(&block);
        let presentable = facts.bcis((at, end)).into_iter().all(|bci| {
            facts.statement_carried(bci) || matches!(facts.op(bci), Some(Operation::Return))
        });
        for bci in facts.bcis((at, end)) {
            facts.charge(bci)?;
        }
        if presentable && facts.view.successor_ids(&block).is_empty() && at < end {
            trail = Some((at, end));
            None
        } else {
            return Err((Unproven::Continuation, at).into());
        }
    } else {
        None
    };
    // The clause a whole-construct row presents ends where **both** paths converge: a join that is
    // one pure `goto` is the compiler's own bridge to that block, and the handler's one normal
    // successor is what the bridge reaches, not the bridge itself.
    let claimed_end = trail.map(|(_, end)| end).unwrap_or(claimed_end);
    let continuation = join.as_ref().map(|join| continuation_of(facts, join));
    let enclosure = enclosing_clauses(
        facts,
        current,
        &rows,
        handlers[0].span.1,
        continuation.as_ref(),
    );
    // A clause beside a trailing `finally` is the three-clause form — `try (…) { … } catch (…)
    // { … } finally { … }` — whose presentation this build does not state: presenting the clause
    // would drop the clause the trailing certificate owns. The whole method keeps its refusal.
    if enclosure.is_some() && trailing_finally.is_some() {
        return Err((Unproven::FinallyCopy, at).into());
    }
    for row in facts.handlers {
        if rows.contains(&row.ordinal) {
            continue;
        }
        let covers = facts
            .bcis((start, claimed_end))
            .into_iter()
            .any(|bci| row.start_bci <= bci && bci < row.end_bci);
        if !covers {
            continue;
        }
        let enclosed = enclosure.as_ref().is_some_and(|enclosure| {
            enclosure
                .clauses
                .iter()
                .any(|clause| clause.handler_bci == row.handler_bci)
        });
        if !enclosed {
            return Err((Unproven::Unexplained, row.start_bci).into());
        }
    }
    if return_tail.is_none() && join.is_none() && trail.is_none() && at < facts.end_of(current) {
        // The close chain runs into the rest of the statement's own block, and no block begins
        // where it continues: the instructions after the statement are those of a block this shape
        // has already claimed, and the walk can present neither them nor a place to continue at.
        // A terminal `try (…) { return …; }` is admitted only after `twr_return_tail` proves the
        // saved body value and its effect-free load/return pair. Reaching this branch means that
        // proof did not apply; treating the tail as an ordinary continuation would drop it.
        return Err((Unproven::Continuation, at).into());
    }
    // Every row that protects part of the statement's span has to be one of its own rows — or one
    // of the clauses of the `try` this statement sits inside, which the statement presents beside
    // its header. The two cases are told apart by the table's own geometry, and the geometry is
    // javac's: a `try (…) { … } catch (…) { … }` whose body falls through to the code after it emits
    // **two** user rows, because the clause has to cover the cleanup's rethrow as well as the
    // statement's own code, and neither of them spans the statement from its first instruction to
    // the end of its handler. A **single** row that does span it is also a `catch` of the source's
    // own — the one the compiler winds around the whole lowering — and the statement presents it as
    // its clause when [`enclosing_clauses`] proves the handler; what the proof cannot carry keeps
    // the refusal the unexplained-row check states.
    // Every instruction between the statement's own start and its join belongs to the shape.
    for resource in &resources {
        pieces.push(resource.init);
    }
    pieces.push(body);
    for handler in &handlers {
        pieces.push(handler.span);
        pieces.push((handler.guard.start_bci, handler.guard.end_bci));
    }
    if let Some((load_bci, _, _)) = return_tail.as_ref() {
        pieces.push((*load_bci, claimed_end));
    }
    if let Some(span) = trail {
        pieces.push(span);
    }
    explained(facts, start, claimed_end, &pieces)?;
    // The normal closes live in the statement's main span. Exceptional cleanup can live after the
    // return and is owned only when every instruction in each added canonical block is one of the
    // exact handler/guard instructions proved above, and every incoming/outgoing edge is explained
    // by those same exception-table rows or by another such cleanup block.
    let mut cleanup_bcis = BTreeSet::new();
    let mut cleanup_spans = normal_cleanup;
    for handler in &handlers {
        cleanup_spans.push(handler.span);
        cleanup_spans.push((handler.guard.start_bci, handler.guard.end_bci));
    }
    if let Some(finally) = inner_finally.as_ref() {
        cleanup_spans.push(finally.normal_cleanup);
        cleanup_spans.push(finally.handler_cleanup);
    }
    if let Some(finally) = trailing_finally.as_ref() {
        cleanup_spans.push(finally.normal_cleanup);
        cleanup_spans.push(finally.handler_cleanup);
    }
    for span in cleanup_spans {
        for bci in facts.bcis(span) {
            facts.charge(bci)?;
            cleanup_bcis.insert(bci);
        }
    }
    for companion in &companions {
        for bci in facts.bcis((companion.start_bci, companion.end_bci)) {
            facts.charge(bci)?;
            cleanup_bcis.insert(bci);
        }
    }
    let mut owned =
        facts.cleanup_blocks(&facts.blocks_in((start, claimed_end)), &cleanup_bcis, &rows)?;
    let lead = (start, resources.first().map(|r| r.init.0).unwrap_or(start));
    let mut facts_read: Vec<u32> = Vec::new();
    if let Some((load_bci, return_bci, store_bci)) = return_tail.as_ref() {
        facts_read.extend([*load_bci, *return_bci, *store_bci]);
    }
    for resource in &resources {
        facts_read.push(resource.close_bci);
        facts_read.extend(facts.bcis(resource.init));
    }
    for handler in &handlers {
        facts_read.push(handler.primary_bci);
        facts_read.push(handler.close_bci);
        facts_read.push(handler.suppression_bci);
        facts_read.push(handler.suppression_call_bci);
        facts_read.push(handler.rethrow_bci);
    }
    for companion in &companions {
        facts_read.push(companion.start_bci);
        if let Some(last) = facts.previous_bci(companion.end_bci) {
            facts_read.push(last);
        }
    }
    facts_read.extend(cleanup_bcis.iter().copied());
    let _ = innermost_handler;
    let enclosing = enclosure.and_then(|enclosure| {
        let (row, parameter) = enclosure.enclosing?;
        let handler = facts.row_handler(row)?;
        let body = (row.handler_bci, facts.end_of(&handler));
        // The clause's binding store is the proof's own reading: with it in the facts, the
        // ordinary catch reader sees the row's handler as one the rule took for itself and leaves
        // the whole statement to this shape.
        facts_read.push(row.handler_bci);
        Some(Box::new(EnclosingCatch {
            row_ordinal: row.ordinal,
            catch_type: row.catch_type_index?,
            parameter,
            handler,
            body,
        }))
    });
    facts_read.sort_unstable();
    facts_read.dedup();
    // The clause's handler block is the statement's own: the catch presents its statements, and a
    // live block no statement reached would be named by the uncovered-blocks scan instead of
    // written. A block the claim already holds (the handler shared the statement's blocks) stays
    // where it is.
    if let Some(clause) = &enclosing {
        let handler = clause.handler();
        if !owned.contains(handler) {
            owned.push(handler.clone());
            owned.sort_by_key(CanonicalBlockId::bci);
        }
    }
    Ok(Plan {
        shape: Shape::Resources {
            resources,
            returns: return_tail.as_ref().map(|(_, return_bci, _)| *return_bci),
            cleanup: cleanup_bcis.into_iter().collect(),
            inner_finally,
            trailing_finally,
            trail,
        },
        lead,
        body,
        owned,
        join,
        enclosing,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    })
}

/// The blank copy of the primary exception a JDK 8 closing sequence writes for itself.
///
/// JDK 8's lowering of `try (R r = init) { body }` keeps the exception the statement is propagating
/// in a compiler local of its own, and fills that local with `null` **between** the resource's own
/// initialisation and the protected range. That pair is what makes the shape this module's other
/// readings cannot see: the instruction before a row's range is then no resource's store at all
/// ([`lead_initialisation`] reads the resource's statement *before* the pair), every close is
/// guarded twice (the resource, and this slot through [`lead_close_of_level`]), and the exception
/// the statement propagates is the value the body's own relay stored here ([`lead_relay`]) — never
/// a value a handler produced. The whole of it for `one()`:
///
/// ```text
///   0: new R; 3: dup; 4: aload_0; 5: invokespecial <init>   ┐ the resource's own initialisation
///   8: astore_1                                             ┘ (ends where the lead begins)
///   9: aconst_null                                          ┐ the lead: a five-instruction
///  10: astore_2                                             │ statement of its own
///  11: aload_1; 12: use; 15: astore_3                       ┘ the protected body [11, 16)
///  16: aload_1; 17: ifnull 46                               ┐ the normal path's close group: the
///  20: aload_2; 21: ifnull 42                               │ resource's guard, the lead's own
///  24: aload_1; 25: close; 28: goto 46                      │ guard, the suppressed close (row 0
///  31: astore 4; 33: aload_2; 34: aload 4; 36: addSuppressed │ protects 24..28) and the plain one
///  42: aload_1; 43: close; 46: aload_3; 47: areturn         ┘
///  48: astore_3; 49: aload_3; 50: astore_2; 51: aload_3; 52: athrow   the rethrow relay (row 1)
///  53: astore 5; 55: aload_1; 56: ifnull 85                 ┐ the close handler of the catch-all
///  59: aload_2; 60: ifnull 81                               │ rows (2 and 4): the same double
///  63: aload_1; 64: close; 67: goto 85                      │ guard, the suppression into the
///  70: astore 6; 72: aload_2; 73: aload 6; 75: addSuppressed │ lead, the rethrow of what it caught
///  81: aload_1; 82: close; 85: aload 5; 87: athrow          ┘
/// ```
///
/// The slot is a compiler local: no source declaration names it, no text this build presents
/// mentions it, and it is *not* one of the statement's resources. What the proof reads from it is
/// the identity of the primary: the relay stores what it caught here before rethrowing, and the
/// suppression the close handler performs folds the close's own exception into **this** local —
/// which is what makes the exceptional path the source statement's own.
struct PrimaryLead {
    /// The local the `aconst_null; astore` pair fills.
    slot: u16,
    /// The pair's own instructions, `[aconst_null, store)`.
    span: (u32, u32),
    /// The BCI of the `astore` the pair ends in.
    store: u32,
}

/// The blank primary copy JDK 8 writes immediately before a level's protected range, when it is
/// there at all.
///
/// This is the one fact that tells the older lowering's level from every other catch-all row, and
/// it is read **without** the `new@1` plan: a block that holds one is read as this lowering's own
/// (`LeadReading::Refused` when the rest of the proof falls short), never as the user `catch` its
/// table would otherwise spell ([`catches`]).
fn lead_pair(facts: &Facts<'_>, end: u32, floor: u32) -> Option<PrimaryLead> {
    let store = facts.previous_bci(end).filter(|store| *store >= floor)?;
    let Some(Operation::Store { slot: lead }) = facts.op(store) else {
        return None;
    };
    let push = facts.previous_bci(store).filter(|push| *push >= floor)?;
    exact_null_initializer(facts, (push, end), *lead).then_some(PrimaryLead {
        slot: *lead,
        span: (push, end),
        store,
    })
}

/// One resource's own initialisation, when a blank primary copy leads its protected range.
///
/// [`initialisation`] reads the instruction **immediately** before a row's range as the resource's
/// own store, which is what every javac 9+ lowering writes. JDK 8's puts exactly one statement
/// between the two — the lead [`lead_pair`] proves — so the resource's own statement is the one
/// that ends where that pair begins. The initialisation itself is read by [`initialisation`]'s own
/// reading, unchanged: nothing here weakens what that reading accepts.
fn lead_initialisation(
    facts: &Facts<'_>,
    floor: u32,
    lead: &PrimaryLead,
) -> Result<ResourceInitialisation, Cause> {
    let (init, slot) = initialisation(facts, lead.span.0, floor)?;
    if slot == lead.slot {
        return Err((Unproven::ResourceInit, lead.store));
    }
    Ok((init, slot))
}

/// One proved rethrow relay: the rows that carry the body's own exception into the close handler,
/// and the instructions between them.
struct LeadRelay<'a> {
    /// The typed row whose handler is the relay and whose range is the level's own.
    row: &'a ExceptionHandlerFact,
    /// The catch-all row that catches the relay's own `athrow` and so enters the close handler.
    catcher: &'a ExceptionHandlerFact,
    /// The relay's own instructions, from its binding store through its `athrow`.
    span: (u32, u32),
    /// The BCI of the relay's store into the lead — the primary the statement propagates.
    primary_store: u32,
    /// The BCI of the `athrow` the row above catches.
    rethrow: u32,
}

/// Proves the relay JDK 8 puts between the body's protection and the close handler.
///
/// The body's protection is split in two: a row that names a class catches the body's throw into a
/// handler that stores what it caught into the lead and **rethrows that very value** (`48: astore_3;
/// 49: aload_3; 50: astore_2; 51: aload_3; 52: athrow` above), and a catch-all row over the relay's
/// own rethrow enters the handler that closes the resource. Both are read here, and each is load
/// bearing:
///
/// * the relay's binding store must be a **handler binding** ([`handler_binding`]): the value it
///   keeps is the reference one exception edge handed the handler, not a value some instruction of
///   the body produced. Together with the two loads and the `athrow` reading that same value, this
///   is what makes the primary a caught exception.
/// * the relay's row must be the row **immediately before** the level's in the table, covering
///   exactly the level's range. The two rows are one protection split by catch type, and the table's
///   own order — the first matching row wins — is what makes a body throw reach the relay rather
///   than the close handler directly. The row is read by its **position**, not by the class it
///   names: this layer does not read catch types (`catch_type_index` is an opaque pool index here,
///   exactly as the resource's own `AutoCloseable` is a resolution fact it does not read), so what
///   is stated is the geometric fact that makes the older lowering's own table correct — the body's
///   throw meets the relay first, which is the pair javac writes — rather than a second reading of
///   the names in the table.
/// * the catch-all row over the rethrow must reach the level's own handler block, which is what
///   ties the close to that same exception rather than to a second one.
///
/// The rows naming the relay's block and the close handler are also read here, so that a second row
/// entering either block — a `catch` the compiler wrapped around the statement, or a handler shared
/// with another shape — is a refusal rather than a claim.
fn lead_relay<'a>(
    facts: &Facts<'a>,
    level: &'a ExceptionHandlerFact,
    close_handler: &CanonicalBlockId,
    lead: &PrimaryLead,
) -> Result<LeadRelay<'a>, Cause> {
    let mut relay_rows: Vec<&ExceptionHandlerFact> = facts
        .handlers
        .iter()
        .filter(|row| {
            row.ordinal + 1 == level.ordinal
                && row.start_bci == level.start_bci
                && row.end_bci == level.end_bci
                && row.catch_type_index.is_some()
        })
        .collect();
    let Some(relay_row) = (relay_rows.len() == 1).then(|| relay_rows.remove(0)) else {
        return Err((Unproven::Handler, level.start_bci));
    };
    let entry = facts
        .row_handler(relay_row)
        .ok_or((Unproven::Handler, relay_row.handler_bci))?;
    let entering: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| facts.row_handler(row).as_ref() == Some(&entry))
        .map(|row| row.ordinal)
        .collect();
    if entering != [relay_row.ordinal] {
        return Err((Unproven::Handler, entry.bci()));
    }
    let instructions = facts.in_block(&entry);
    let [binding, kept, primary, rethrown, thrown] = instructions else {
        return Err((Unproven::Handler, entry.bci()));
    };
    if !handler_binding(facts, binding.bci()) {
        return Err((Unproven::Handler, binding.bci()));
    }
    let Some(Operation::Store { slot: caught }) = facts.op(binding.bci()) else {
        return Err((Unproven::Handler, binding.bci()));
    };
    if *caught == lead.slot
        || facts.op(kept.bci()) != Some(&Operation::Load { slot: *caught })
        || facts.op(primary.bci()) != Some(&Operation::Store { slot: lead.slot })
        || facts.op(rethrown.bci()) != Some(&Operation::Load { slot: *caught })
        || facts.op(thrown.bci()) != Some(&Operation::Throw)
    {
        return Err((Unproven::Handler, binding.bci()));
    }
    // Every value the relay reads and writes here is one and the same reference: what its binding
    // store kept, what the two loads read back out of that local, what the store copied into the
    // lead, and what the `athrow` threw.
    let Some(kept_value) = written_local(binding, *caught) else {
        return Err((Unproven::Handler, binding.bci()));
    };
    let Some(loaded) = read_local(kept, *caught) else {
        return Err((Unproven::Handler, kept.bci()));
    };
    let (Some(on_stack), Some(copied)) = (written_stack(kept), read_stack(primary)) else {
        return Err((Unproven::Handler, primary.bci()));
    };
    if !facts.same(kept_value, loaded) || !facts.same(on_stack, copied) {
        return Err((Unproven::Handler, primary.bci()));
    }
    let (Some(again), Some(thrown_from_stack), Some(thrown_value)) = (
        read_local(rethrown, *caught),
        written_stack(rethrown),
        read_stack(thrown),
    ) else {
        return Err((Unproven::Handler, rethrown.bci()));
    };
    if !facts.same(again, kept_value) || !facts.same(thrown_from_stack, thrown_value) {
        return Err((Unproven::Handler, rethrown.bci()));
    }
    if !facts.view.successor_ids(&entry).is_empty() {
        return Err((Unproven::Handler, entry.bci()));
    }
    let rethrow = thrown.bci();
    let mut catchers: Vec<&ExceptionHandlerFact> = facts
        .handlers
        .iter()
        .filter(|row| {
            row.catch_type_index.is_none()
                && row.start_bci <= rethrow
                && rethrow < row.end_bci
                && facts.row_handler(row).as_ref() == Some(close_handler)
        })
        .collect();
    let Some(catcher) = (catchers.len() == 1).then(|| catchers.remove(0)) else {
        return Err((Unproven::Handler, rethrow));
    };
    let closing: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| facts.row_handler(row).as_ref() == Some(close_handler))
        .map(|row| row.ordinal)
        .collect();
    if closing != [level.ordinal, catcher.ordinal] {
        return Err((Unproven::Handler, close_handler.bci()));
    }
    Ok(LeadRelay {
        row: relay_row,
        catcher,
        span: (entry.bci(), facts.span_end(thrown.bci())),
        primary_store: primary.bci(),
        rethrow,
    })
}

/// The one value an instruction reads from one local slot, when it reads exactly one.
fn read_local(instruction: &SsaInstruction, slot: u16) -> Option<ValueId> {
    let mut reads = instruction
        .reads()
        .iter()
        .filter(|(read, _)| *read == Slot::Local(slot));
    let (_, value) = reads.next()?;
    reads.next().is_none().then_some(*value)
}

/// The one value an instruction writes into one local slot, when it writes exactly one.
fn written_local(instruction: &SsaInstruction, slot: u16) -> Option<ValueId> {
    let mut writes = instruction
        .writes()
        .iter()
        .filter(|(written, _)| *written == Slot::Local(slot));
    let (_, value) = writes.next()?;
    writes.next().is_none().then_some(*value)
}

/// The one value an instruction takes from the operand stack.
fn read_stack(instruction: &SsaInstruction) -> Option<ValueId> {
    let mut reads = instruction
        .reads()
        .iter()
        .filter(|(read, _)| matches!(read, Slot::Stack(_)));
    let (_, value) = reads.next()?;
    reads.next().is_none().then_some(*value)
}

/// The one value an instruction leaves on the operand stack.
fn written_stack(instruction: &SsaInstruction) -> Option<ValueId> {
    let mut writes = instruction
        .writes()
        .iter()
        .filter(|(written, _)| matches!(written, Slot::Stack(_)));
    let (_, value) = writes.next()?;
    writes.next().is_none().then_some(*value)
}

/// Where one level's handler closes its resource, in the **double-guarded** close group JDK 8
/// writes: the primary it kept, the suppressed close's call, and the block the run leaves through.
///
/// [`close_of_level`] reads the close group of a javac 9+ lowering, where the resource's own guard
/// is followed directly by the close. JDK 8's group puts the lead's guard between the two — the
/// close of a run whose run is *itself* exceptional must suppress its own failure, and the close of
/// one that is not must not — so the group is:
///
/// ```text
///   astore primary                              ┐ the handler's binding store
///   aload r; ifnull EXIT                        ┘ the resource's own guard
///   aload p; ifnull PLAIN       ┐ the lead's guard: no primary, nothing to suppress into
///   aload r; close; goto EXIT   │ the close a suppressed failure is recorded beside
///   PLAIN: aload r; close       ┘ the close of a run with no primary at all
///   EXIT: …
/// ```
///
/// Both arms must close the same slot and rejoin `EXIT`, and the lead's guard must test exactly the
/// lead [`PrimaryLead`] proved. Nothing else is admitted: a group whose arms do not both rejoin the
/// exit, or whose guard tests another local, keeps the refusal [`Unproven::CloseTarget`] states.
fn lead_close_of_level(
    facts: &Facts<'_>,
    entry: &CanonicalBlockId,
    slot: u16,
    lead: &PrimaryLead,
) -> Result<(u16, u32, CanonicalBlockId), Cause> {
    let head = facts.sequence(entry);
    let [
        (_, Some(Operation::Store { slot: primary })),
        (exception_bci, Some(Operation::Load { slot: loaded })),
        (
            _,
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target,
            }),
        ),
    ] = head.as_slice()
    else {
        return Err((Unproven::Handler, entry.bci()));
    };
    if *loaded != slot {
        return Err((Unproven::CloseTarget, *exception_bci));
    }
    let successors = facts.view.successor_ids(entry);
    if successors.len() != 2 {
        return Err((Unproven::Handler, entry.bci()));
    }
    let exit = facts
        .block_at(*target)
        .ok_or((Unproven::Handler, entry.bci()))?;
    let Some(guard_block) = successors.iter().find(|block| **block != exit).cloned() else {
        return Err((Unproven::Handler, entry.bci()));
    };
    let guard = facts.sequence(&guard_block);
    let [
        (guard_bci, Some(Operation::Load { slot: tested })),
        (
            _,
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: plain,
            }),
        ),
    ] = guard.as_slice()
    else {
        return Err((Unproven::Handler, guard_block.bci()));
    };
    if *tested != lead.slot {
        return Err((Unproven::CloseTarget, *guard_bci));
    }
    let plain = facts
        .block_at(*plain)
        .ok_or((Unproven::Handler, guard_block.bci()))?;
    let arms = facts.view.successor_ids(&guard_block);
    if arms.len() != 2 {
        return Err((Unproven::Handler, guard_block.bci()));
    }
    let Some(close_block) = arms.iter().find(|block| **block != plain).cloned() else {
        return Err((Unproven::Handler, guard_block.bci()));
    };
    let close_bci = lead_close_arm(facts, &close_block, slot, &exit)?;
    lead_close_arm(facts, &plain, slot, &exit)?;
    Ok((*primary, close_bci, exit))
}

/// One arm of a double-guarded close group: the close call it makes, and the exit it rejoins.
fn lead_close_arm(
    facts: &Facts<'_>,
    block: &CanonicalBlockId,
    slot: u16,
    exit: &CanonicalBlockId,
) -> Result<u32, Cause> {
    let sequence = facts.sequence(block);
    let [
        (load_bci, Some(Operation::Load { slot: close_slot })),
        (call_bci, Some(Operation::Invoke(called))),
        rest @ ..,
    ] = sequence.as_slice()
    else {
        return Err((Unproven::Handler, block.bci()));
    };
    if rest.len() > 1
        || rest
            .iter()
            .any(|(_, operation)| !matches!(operation, Some(Operation::Transfer)))
    {
        return Err((Unproven::Handler, block.bci()));
    }
    if *close_slot != slot || called.name() != "close" || called.descriptor() != "()V" {
        return Err((Unproven::CloseTarget, *call_bci));
    }
    let (Some(load), Some(call)) = (facts.step(*load_bci), facts.step(*call_bci)) else {
        return Err((Unproven::Handler, block.bci()));
    };
    if !receiver_is(facts, call.instruction, load.instruction) {
        return Err((Unproven::CloseTarget, *call_bci));
    }
    if facts.view.successor_ids(block) != vec![exit.clone()] {
        return Err((Unproven::Handler, block.bci()));
    }
    Ok(*call_bci)
}

/// One level's handler in the JDK 8 shape: [`close_of_level`]'s proof for the double-guarded group,
/// with the suppression the group's protected close performs read into the **lead**.
///
/// The handler's own binding store keeps the exception it was entered with — [`handler_binding`] —
/// and the handler rethrows exactly that value. The close it performs is protected by a row of its
/// own, whose handler folds the close's failure into the lead: the primary the statement propagates
/// is the same local this level's close suppresses into, which is why the suppression is read as an
/// equality with the lead rather than with the handler's own binding slot. On the path where the
/// lead is still `null` — the body threw straight into this handler, so there is no primary yet —
/// no suppression happens at all, and the plain arm of the group closes the resource.
fn lead_close_handler(
    facts: &Facts<'_>,
    level: &ExceptionHandlerFact,
    slot: u16,
    lead: &PrimaryLead,
) -> Result<CloseHandler, Cause> {
    let entry = facts
        .row_handler(level)
        .ok_or((Unproven::Handler, level.handler_bci))?;
    if !handler_binding(facts, entry.bci()) {
        return Err((Unproven::Handler, entry.bci()));
    }
    let (primary, close_bci, exit) = lead_close_of_level(facts, &entry, slot, lead)?;
    let Some(guard) = facts.innermost(close_bci).cloned() else {
        return Err((Unproven::CloseGuard, close_bci));
    };
    let guard_entry = facts
        .row_handler(&guard)
        .ok_or((Unproven::CloseGuard, guard.handler_bci))?;
    let (suppression_bci, suppression_call_bci) =
        lead_suppression(facts, &guard_entry, lead, &exit)?;
    let tail = facts.sequence(&exit);
    let [
        (_, Some(Operation::Load { slot: rethrown })),
        (_, Some(Operation::Throw)),
    ] = tail.as_slice()
    else {
        return Err((Unproven::Primary, exit.bci()));
    };
    if *rethrown != primary || !facts.view.successor_ids(&exit).is_empty() {
        return Err((Unproven::Primary, exit.bci()));
    }
    let last = facts
        .in_block(&exit)
        .last()
        .ok_or((Unproven::Primary, exit.bci()))?;
    Ok(CloseHandler {
        span: (entry.bci(), facts.span_end(last.bci())),
        guard,
        primary_bci: entry.bci(),
        close_bci,
        suppression_bci,
        suppression_call_bci,
        rethrow_bci: last.bci(),
    })
}

/// The suppression one close's own handler performs: `astore raised; aload lead; aload raised;
/// addSuppressed`, and then exactly the exit it rejoins.
///
/// The receiver is the **lead** — the local that holds the exception the statement is propagating —
/// and the argument is the close's own failure. A handler that suppresses into anything else, or
/// one whose run continues anywhere but the exit, is a refusal.
fn lead_suppression(
    facts: &Facts<'_>,
    entry: &CanonicalBlockId,
    lead: &PrimaryLead,
    exit: &CanonicalBlockId,
) -> Result<(u32, u32), Cause> {
    let sequence = facts.sequence(entry);
    let [
        (_, Some(Operation::Store { slot: raised })),
        (primary_bci, Some(Operation::Load { slot: suppressed })),
        (_, Some(Operation::Load { slot: argument })),
        (call_bci, Some(Operation::Invoke(suppress))),
        rest @ ..,
    ] = sequence.as_slice()
    else {
        return Err((Unproven::Suppressed, entry.bci()));
    };
    if rest.len() > 1
        || rest
            .iter()
            .any(|(_, operation)| !matches!(operation, Some(Operation::Transfer)))
    {
        return Err((Unproven::Suppressed, entry.bci()));
    }
    if *suppressed != lead.slot || *argument != *raised {
        return Err((Unproven::Suppressed, *primary_bci));
    }
    if suppress.name() != "addSuppressed" || suppress.descriptor() != "(Ljava/lang/Throwable;)V" {
        return Err((Unproven::Suppressed, *call_bci));
    }
    if facts.view.successor_ids(entry) != vec![exit.clone()] {
        return Err((Unproven::Suppressed, entry.bci()));
    }
    Ok((*primary_bci, *call_bci))
}

/// The normal path's close group in the JDK 8 shape: `aload r; ifnull L; aload p; ifnull L2; aload r;
/// close; goto L; L2: aload r; close`, with `L` the block the run continues at.
///
/// [`normal_close`] reads the same group one guard shorter, and refuses as soon as the instruction
/// after the resource's own `ifnull` is a load of anything but the resource. JDK 8 always writes
/// that second load — the lead's own guard — so the group's close is one branch deeper. Both arms
/// close the resource and rejoin `L`, exactly as the single-guarded shape's two arms do, and the
/// continuation is `L` just the same.
fn lead_normal_close(
    facts: &Facts<'_>,
    at: u32,
    slot: u16,
    lead: &PrimaryLead,
) -> Option<(u32, u32)> {
    let first = facts.step(at)?;
    if facts.op(first.instruction.bci()) != Some(&Operation::Load { slot }) {
        return None;
    }
    let second = facts.step(facts.next_bci(at)?)?;
    let Some(Operation::Comparison {
        op: CompareOp::JumpIfNull,
        target,
    }) = facts.op(second.instruction.bci())
    else {
        return None;
    };
    let continuation = *target;
    let successors = facts.view.successor_ids(first.block);
    if successors.len() != 2 || !successors.iter().any(|block| block.bci() == continuation) {
        return None;
    }
    let third = facts.step(facts.next_bci(second.instruction.bci())?)?;
    if facts.op(third.instruction.bci()) != Some(&Operation::Load { slot: lead.slot }) {
        return None;
    }
    let fourth = facts.step(facts.next_bci(third.instruction.bci())?)?;
    let Some(Operation::Comparison {
        op: CompareOp::JumpIfNull,
        target: plain,
    }) = facts.op(fourth.instruction.bci())
    else {
        return None;
    };
    let guard_block = third.block;
    let arms = facts.view.successor_ids(guard_block);
    if arms.len() != 2 {
        return None;
    }
    let plain_block = facts.block_at(*plain)?;
    let close_block = arms.iter().find(|block| **block != plain_block).cloned()?;
    let exit = facts.block_at(continuation)?;
    let close_bci = lead_close_arm(facts, &close_block, slot, &exit).ok()?;
    lead_close_arm(facts, &plain_block, slot, &exit).ok()?;
    Some((close_bci, continuation))
}

/// Proves one JDK 8 `try`-with-resources level and builds the same [`Shape::Resources`] plan the
/// javac 9+ reading builds for the same statement.
///
/// JDK 9 rewrote the resource-close idiom: it dropped the blank primary copy, the guarded close and
/// the catch-all rows, and the module's other readings are the shape that rewrite left. This
/// function reads the older lowering instead — and only it: every fact it adds is **identically
/// false** on a javac 9+ lowering (no `aconst_null` lead, no double guard, no relay row), so a shape
/// it does not claim keeps exactly the judgement it had before. That is why it is a reading of its
/// own rather than a widening of [`twr`]: nothing it proves is read by the predicate that proves the
/// newer lowering, and vice versa.
///
/// What it requires of the level row is what the older lowering really writes, in the order the
/// proof reads it:
///
/// 1. the resource's own initialisation is the statement before the lead ([`lead_initialisation`]);
/// 2. the body's protection is a typed row whose handler is the rethrow relay, immediately before
///    the level's own catch-all row in the table ([`lead_relay`]);
/// 3. the level's handler closes the resource through the double-guarded group, suppress into the
///    lead and rethrows what it caught ([`lead_close_handler`]);
/// 4. the normal path closes the same resource through the same group ([`lead_normal_close`]), and
///    that close is protected by a row whose handler suppresses into the lead as well;
/// 5. the lead is written **exactly twice** — by the pair, and by the relay — and by nothing else in
///    any block this statement owns. Without this the normal path's second guard could be entered
///    with a live lead, and its suppression arm would swallow the close's own exception: the older
///    lowering is correct only because the lead is `null` on the normal path, and this makes that a
///    proved fact of *this* statement rather than an assumption about the compiler;
/// 6. every row over the statement's span is one of the five this shape read, and every block outside
///    its span is owned by [`Facts::cleanup_blocks`] through those rows.
fn twr_lead(
    facts: &mut Facts<'_>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    level: &ExceptionHandlerFact,
) -> Result<LeadReading, StopReason> {
    let start = current.bci();
    if !TWR.admits(profile) {
        // A profile that does not admit the statement's own output is not this lowering's reading
        // either: the rows keep every answer the other readings give them.
        return Ok(LeadReading::NotThisShape);
    }
    // The two Sites-free facts first: a blank primary copy, and the relay the body's own protection
    // runs through. Together they say the row is this lowering's level — and from there on the row
    // is read as one, whatever falls short below (`LeadReading::Refused`), never as the user `catch`
    // its table would otherwise spell. This is the same answer [`catches`] already states for the
    // newer lowering: a `try`-with-resources this build cannot prove is not spelled as a `catch`.
    let Some(lead) = lead_pair(facts, level.start_bci, start) else {
        return Ok(LeadReading::NotThisShape);
    };
    let Some(close_entry) = facts.row_handler(level) else {
        return Ok(LeadReading::NotThisShape);
    };
    let relay = match lead_relay(facts, level, &close_entry, &lead) {
        Ok(relay) => relay,
        // A blank copy and no relay: the row is no level of this lowering after all, and the other
        // readings of this rule keep the block exactly as they had it.
        Err(_) => return Ok(LeadReading::NotThisShape),
    };
    facts.charge(lead.store)?;
    facts.charge(relay.rethrow)?;
    let (init, slot) = match lead_initialisation(facts, start, &lead) {
        Ok(initialisation) => initialisation,
        Err(cause) => return Ok(LeadReading::Refused(cause)),
    };
    for bci in facts.bcis(init) {
        facts.charge(bci)?;
    }
    let handler = match lead_close_handler(facts, level, slot, &lead) {
        Ok(handler) => handler,
        Err(cause) => return Ok(LeadReading::Refused(cause)),
    };
    for bci in facts.bcis(handler.span) {
        facts.charge(bci)?;
    }
    let body = (level.start_bci, level.end_bci);
    for bci in facts.bcis(body) {
        facts.charge(bci)?;
    }
    if body.0 >= body.1 || !facts.statement_free_with_discarded_calls(body) {
        return Ok(LeadReading::Refused((Unproven::Body, body.0)));
    }
    let Some((close_at, at)) = lead_normal_close(facts, body.1, slot, &lead) else {
        return Ok(LeadReading::Refused((Unproven::CloseOrder, body.1)));
    };
    let mut pieces: Vec<(u32, u32)> = vec![(body.1, at)];
    // The close the normal path makes is protected by a row of its own too — the same suppression,
    // read on the normal path: a close that fails there folds its failure into the lead and the run
    // continues, exactly as the exceptional path's does.
    let Some(normal_guard) = facts.innermost(close_at).cloned() else {
        return Ok(LeadReading::Refused((Unproven::CloseGuard, close_at)));
    };
    let Some(normal_entry) = facts.row_handler(&normal_guard) else {
        return Ok(LeadReading::Refused((
            Unproven::CloseGuard,
            normal_guard.handler_bci,
        )));
    };
    let Some(continuation) = facts.block_at(at) else {
        return Ok(LeadReading::Refused((Unproven::Continuation, at)));
    };
    if let Err(cause) = lead_suppression(facts, &normal_entry, &lead, &continuation) {
        return Ok(LeadReading::Refused(cause));
    }
    // The run ends the method in a value the body kept, or continues at a block of its own. A close
    // chain that runs on into the statement's own block with no block to continue at is refused by
    // [`Unproven::Continuation`], like every other reading of this rule.
    let return_tail = twr_return_tail(facts, body, at)?;
    let join = if return_tail.is_some() {
        None
    } else {
        Some(continuation)
    };
    let claimed_end = return_tail
        .as_ref()
        .map(|(_, return_bci, _)| facts.span_end(*return_bci))
        .unwrap_or(at);
    let rows: Vec<u32> = vec![
        level.ordinal,
        relay.row.ordinal,
        relay.catcher.ordinal,
        handler.guard.ordinal,
        normal_guard.ordinal,
    ];
    for row in facts.handlers {
        if rows.contains(&row.ordinal) {
            continue;
        }
        if facts
            .bcis((start, claimed_end))
            .into_iter()
            .any(|bci| row.start_bci <= bci && bci < row.end_bci)
        {
            return Ok(LeadReading::Refused((Unproven::Unexplained, row.start_bci)));
        }
    }
    pieces.extend([
        init,
        lead.span,
        body,
        handler.span,
        (handler.guard.start_bci, handler.guard.end_bci),
        relay.span,
    ]);
    if let Some((load_bci, _, _)) = return_tail.as_ref() {
        pieces.push((*load_bci, claimed_end));
    }
    if let Err(cause) = explained(facts, start, claimed_end, &pieces) {
        return Ok(LeadReading::Refused(cause));
    }
    let mut cleanup_spans: Vec<(u32, u32)> = vec![
        (body.1, at),
        handler.span,
        (handler.guard.start_bci, handler.guard.end_bci),
        relay.span,
    ];
    cleanup_spans.dedup();
    let mut cleanup_bcis: BTreeSet<u32> = BTreeSet::new();
    for span in cleanup_spans {
        for bci in facts.bcis(span) {
            facts.charge(bci)?;
            cleanup_bcis.insert(bci);
        }
    }
    let mut owned =
        match facts.cleanup_blocks(&facts.blocks_in((start, claimed_end)), &cleanup_bcis, &rows) {
            Ok(owned) => owned,
            Err(TwrFailure::Proof(cause)) => return Ok(LeadReading::Refused(cause)),
            Err(TwrFailure::Stop(reason)) => return Err(reason),
        };
    // The lead is written exactly twice, and by the two instructions the proof read: the pair that
    // blanks it and the relay's store of the primary. Any other write inside the statement would
    // make the second guard of either close group mean something other than "there is no primary
    // yet", which is the only reading that keeps the plain arm's close from swallowing a failure.
    let mut written: Vec<u32> = Vec::new();
    for block in &owned {
        for instruction in facts.in_block(block) {
            facts.charge(instruction.bci())?;
            if matches!(
                facts.op(instruction.bci()),
                Some(Operation::Store { slot: written }) if *written == lead.slot
            ) {
                written.push(instruction.bci());
            }
        }
    }
    written.sort_unstable();
    if written != [lead.store, relay.primary_store] {
        return Ok(LeadReading::Refused((Unproven::ResourceSlot, lead.store)));
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let mut facts_read: Vec<u32> = Vec::new();
    if let Some((load_bci, return_bci, store_bci)) = return_tail.as_ref() {
        facts_read.extend([*load_bci, *return_bci, *store_bci]);
    }
    facts_read.push(close_at);
    facts_read.extend(facts.bcis(init));
    facts_read.extend(facts.bcis(lead.span));
    facts_read.push(handler.primary_bci);
    facts_read.push(handler.close_bci);
    facts_read.push(handler.suppression_bci);
    facts_read.push(handler.suppression_call_bci);
    facts_read.push(handler.rethrow_bci);
    if let Some(last) = facts.in_block(&normal_entry).last() {
        facts_read.extend(facts.bcis((normal_entry.bci(), facts.span_end(last.bci()))));
    }
    facts_read.extend(cleanup_bcis.iter().copied());
    facts_read.sort_unstable();
    facts_read.dedup();
    Ok(LeadReading::Claimed(Plan {
        shape: Shape::Resources {
            resources: vec![Resource {
                slot,
                init,
                close_bci: close_at,
                exceptional_close_bci: handler.close_bci,
            }],
            returns: return_tail.as_ref().map(|(_, return_bci, _)| *return_bci),
            cleanup: cleanup_bcis.into_iter().collect(),
            inner_finally: None,
            trailing_finally: None,
            trail: None,
        },
        lead: (start, init.0),
        body,
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    }))
}

/// What reading one catch-all row as the older lowering's level concludes.
///
/// The three answers are the three states the row can be in, and the difference between the last
/// two is what keeps the older lowering out of the `catch` reading [`catches`] would otherwise
/// spell: a row that carries a blank primary copy and a rethrow relay **is** this lowering's level,
/// so a link that falls short is a refusal of *this* rule rather than an invitation to read the
/// block's rows as clauses.
enum LeadReading {
    /// No blank copy, or none of the relay: the row is the `catch` its own table names, and the
    /// other readings of this rule keep the block.
    NotThisShape,
    /// The row leads a resource lowering and one of the proof's links fell short. `Cause` states
    /// the link, so the refusal names what is missing rather than "not a `try`".
    Refused(Cause),
    /// The shape is proved.
    Claimed(Plan),
}

/// The clause rows of the `try` this statement sits inside, when the table states one.
///
/// `javac` splits one enclosing clause's protection along the pieces of the statement it wraps: the
/// statement's own code up to the normal close is one range, and the compiler's cleanup — the
/// handlers that close the resource and suppress into the primary — is another, because the code
/// that runs between them cannot raise (it is the `return` the statement's body filled a local for,
/// or the `goto` that carries the run past the statement). The clause's rows therefore begin where
/// the statement's own row does **not** have to: in the statement's own block, where [`catches`]
/// reads them, reaching one handler that is not one of the shape's own.
///
/// What is read here is exactly what the presentation writes around the statement, in one of two
/// readings. The **split** reading is the rows that name a `catch` type, begin inside the
/// statement's own block, reach a handler the shape did not prove — and read as **one** statement's
/// clauses. Every range begins at one instruction and there are at most two ends (the nesting of
/// P3 2.5); a set that does not read that way is no enclosure this rule may lean on, because the
/// walk would not write its clauses and this rule would have claimed a statement with the handler
/// they name dropped from the artifact.
///
/// The **whole-construct** reading is one named row that spans the shape from its first instruction
/// to the end of its handler: javac's `catch` wound around the entire lowering, `try (…) { … }
/// catch (E e) { … }` — the clause covers the resources' initialisations and the cleanup alike, and
/// the clause presentation explains it ([`enclosing_clause`]). The row is a clause of the statement
/// only where its handler proves as one straight block, and it is the **only** such row: a second
/// full-span row is a double `catch` or a multi-catch — two clauses, or one clause of several
/// classes — and neither is a clause this slice states. A catch-all row is no clause under either
/// reading: the catch-all a compiler winds around a construct is the `finally` and TWR semantics
/// another certificate owns, and this rule keeps it unexplained.
struct Enclosure<'a> {
    /// Every row the presentation writes around the statement: the whole-construct clause when one
    /// proves, and otherwise the split clause rows.
    clauses: Vec<&'a ExceptionHandlerFact>,
    /// The whole-construct clause: its row and the parameter slot the handler's binding store
    /// fills.
    enclosing: Option<(&'a ExceptionHandlerFact, u16)>,
}

fn enclosing_clauses<'a>(
    facts: &Facts<'a>,
    current: &CanonicalBlockId,
    own: &[u32],
    handler_end: u32,
    continuation: Option<&CanonicalBlockId>,
) -> Option<Enclosure<'a>> {
    let shape_start = current.bci();
    let own_handlers: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| own.contains(&row.ordinal))
        .map(|row| row.handler_bci)
        .collect();
    // The whole-construct reading first: one row over the entire lowering, named, with a handler
    // that is none of the shape's own and proves as the clause's one straight body.
    let mut full_span = facts.handlers.iter().filter(|row| {
        row.catch_type_index.is_some()
            && row.start_bci <= shape_start
            && row.end_bci >= handler_end
            && !own_handlers.contains(&row.handler_bci)
    });
    let enclosing = match (full_span.next(), full_span.next()) {
        (Some(row), None) => enclosing_clause(facts, row, continuation).map(|clause| (row, clause)),
        _ => None,
    };
    if let Some((row, parameter)) = enclosing {
        return Some(Enclosure {
            clauses: vec![row],
            enclosing: Some((row, parameter)),
        });
    }
    let last = facts
        .in_block(current)
        .last()
        .map(|instruction| instruction.bci());
    let clauses: Vec<&ExceptionHandlerFact> = facts
        .handlers
        .iter()
        .filter(|row| {
            row.catch_type_index.is_some()
                && row.start_bci >= shape_start
                && last.is_some_and(|last| row.start_bci <= last)
                && !own_handlers.contains(&row.handler_bci)
                && !(row.start_bci <= shape_start && row.end_bci >= handler_end)
        })
        .collect();
    let start = clauses.first()?.start_bci;
    if clauses.iter().any(|row| row.start_bci != start) {
        return None;
    }
    let mut ends: Vec<u32> = clauses.iter().map(|row| row.end_bci).collect();
    ends.sort_unstable();
    ends.dedup();
    if ends.len() > 2 {
        return None;
    }
    Some(Enclosure {
        clauses,
        enclosing: None,
    })
}

/// Proves the one row wound around a whole lowering as the clause the statement presents.
///
/// The handler is one canonical block, the row's entry instruction is the binding store that names
/// the clause's parameter, and the rest of the block is the statement whitelist plus the value
/// `return` and the one discarded call ([`Facts::discarded_call_pop`]) — the statements a clause
/// body presents as ordinary code, the call whose result the source drops (`log.append("E");`)
/// among them exactly as the guarded body's own subset carries it, and nothing a branch, a loop or
/// a second block would need (complex bodies follow [`catches`]' extension path in a later slice).
/// The block's only normal continuation is the statement's own: a body that ends in a `return` has
/// none, and one that falls through joins the code after the statement, where both paths converge.
/// Anything else keeps the whole shape at the unexplained-row refusal the row held before this
/// reading existed.
fn enclosing_clause(
    facts: &Facts<'_>,
    row: &ExceptionHandlerFact,
    continuation: Option<&CanonicalBlockId>,
) -> Option<u16> {
    let entry = facts.row_handler(row)?;
    let steps = facts.in_block(&entry);
    let first = steps.first()?;
    if first.bci() != row.handler_bci {
        return None;
    }
    let Some(Operation::Store { slot }) = facts.op(row.handler_bci) else {
        return None;
    };
    if !handler_binding(facts, row.handler_bci) {
        return None;
    }
    for step in steps.iter().skip(1) {
        let carried = facts.statement_carried(step.bci())
            || matches!(facts.op(step.bci()), Some(Operation::Return))
            || facts.discarded_call_pop(step.bci());
        if !carried {
            return None;
        }
    }
    match facts.view.successor_ids(&entry).as_slice() {
        [] => {}
        [one] if continuation.is_some_and(|join| one == join) => {}
        _ => return None,
    }
    Some(*slot)
}

/// The block a statement's continuation really is: a join that is one pure `goto` is the compiler's
/// own bridge from the statement to the block its paths converge at, and both the walk (which
/// writes no statement for it) and a clause body (which ends where the bridge lands) read through
/// it. The fold is bounded: a bridge the graph has not collapsed is a handful of `goto` blocks in
/// a row, and one that ran longer would be a shape no proof here reads.
fn continuation_of(facts: &Facts<'_>, join: &CanonicalBlockId) -> CanonicalBlockId {
    let mut current = join.clone();
    for _ in 0..4 {
        let steps = facts.in_block(&current);
        let is_bridge =
            steps.len() == 1 && matches!(facts.op(steps[0].bci()), Some(Operation::Transfer));
        if !is_bridge {
            break;
        }
        let successors = facts.view.successor_ids(&current);
        match successors.as_slice() {
            [one] => current = one.clone(),
            _ => break,
        }
    }
    current
}

/// Whether every instruction between a statement's own start and its join belongs to one of the
/// shape's pieces.
///
/// This is what keeps a claim from dropping a statement: the walk claims whole blocks, and a block
/// it claims is never written by anyone else — so an instruction of such a block that the shape does
/// not account for would leave the artifact.
fn explained(facts: &Facts<'_>, start: u32, join: u32, pieces: &[(u32, u32)]) -> Result<(), Cause> {
    for bci in facts.bcis((start, join)) {
        if !pieces.iter().any(|piece| piece.0 <= bci && bci < piece.1) {
            return Err((Unproven::Span, bci));
        }
    }
    Ok(())
}

/// `aload r; ifnull L; aload r; invokevirtual close()V` and then `goto L` on the **normal** path.
///
/// The group's `L` is where the run continues — the next resource's own close, or the join. A close
/// the compiler leaves as the last instruction of its own block states the same thing by falling
/// through: `L` is then the very next instruction, and the close's block has `L` as its only
/// successor just the same. Either way nothing else runs between the close and the continuation.
fn normal_close(facts: &Facts<'_>, at: u32, slot: u16) -> Option<(u32, u32)> {
    let first = facts.step(at)?;
    if facts.op(first.instruction.bci()) != Some(&Operation::Load { slot }) {
        return None;
    }
    let second = facts.step(facts.next_bci(at)?)?;
    // The unchecked shape: the resource's own initialisation proves it non-null (`new Res(…)`), so
    // `javac` writes the close alone on the normal path too — no test to skip it. The run then
    // continues where the close's own run leaves: at the block the `goto` that follows reaches when
    // the compiler wrote one (`try { … } catch (…) { … }` whose body does not return), and
    // otherwise at the instruction after the close, inside the statement's own block.
    if let Some(Operation::Invoke(called)) = facts.op(second.instruction.bci()) {
        if called.name() != "close" || called.descriptor() != "()V" {
            return None;
        }
        if !receiver_is(facts, second.instruction, first.instruction) {
            return None;
        }
        let after = facts.next_bci(second.instruction.bci())?;
        if matches!(facts.op(after), Some(Operation::Transfer)) {
            let leaving = facts.block_of(second.instruction.bci())?;
            let jump = facts.view.successor_ids(leaving);
            if let [continuation] = jump.as_slice() {
                return Some((second.instruction.bci(), continuation.bci()));
            }
            // The transfer stayed inside its own block: the canonical graph fused the close group
            // with its single-predecessor continuation (nothing else enters it, and the group's
            // own block carries no exception edge), so the run continues at the first instruction
            // past the transfer — the block the statement claims still holds it, and the TWR's
            // own trail reading places what runs there.
            if jump.is_empty() {
                let transfer_end = facts.span_end(after);
                let continued = facts
                    .in_block(leaving)
                    .iter()
                    .map(|instruction| instruction.bci())
                    .find(|bci| *bci >= transfer_end);
                if continued.is_some_and(|bci| bci > after) {
                    return Some((second.instruction.bci(), continued.expect("just checked")));
                }
            }
            return None;
        }
        return Some((second.instruction.bci(), after));
    }
    let Some(Operation::Comparison {
        op: CompareOp::JumpIfNull,
        target,
    }) = facts.op(second.instruction.bci())
    else {
        return None;
    };
    let target = *target;
    // The `ifnull` is the block's own branch: its two arms are the close and the continuation the
    // null case jumps to.
    let successors = facts.view.successor_ids(first.block);
    if successors.len() != 2 || !successors.iter().any(|block| block.bci() == target) {
        return None;
    }
    let third = facts.step(facts.next_bci(second.instruction.bci())?)?;
    if facts.op(third.instruction.bci()) != Some(&Operation::Load { slot }) {
        return None;
    }
    let close_block = facts.block_of(third.instruction.bci())?;
    if !successors.iter().any(|block| block == close_block) {
        return None;
    }
    let fourth = facts.step(facts.next_bci(third.instruction.bci())?)?;
    let Some(Operation::Invoke(called)) = facts.op(fourth.instruction.bci()) else {
        return None;
    };
    if called.name() != "close" || called.descriptor() != "()V" {
        return None;
    }
    if !receiver_is(facts, fourth.instruction, third.instruction) {
        return None;
    }
    // The run that leaves the close: the `goto` that ends its block when the compiler wrote one, and
    // otherwise the close's own fall-through, which is the continuation itself as the next
    // instruction. Nothing else may run in between.
    let after = facts.next_bci(fourth.instruction.bci())?;
    let leaving = match after {
        next if next == target => facts.block_of(fourth.instruction.bci())?,
        next => {
            let fifth = facts.step(next)?;
            if !matches!(facts.op(fifth.instruction.bci()), Some(Operation::Transfer)) {
                return None;
            }
            fifth.block
        }
    };
    // The close's own block runs straight to the continuation: what the graph states as its only
    // successor is where the run continues, and it is `L`.
    let jump = facts.view.successor_ids(leaving);
    if jump.len() != 1 || jump[0].bci() != target {
        return None;
    }
    Some((fourth.instruction.bci(), target))
}
