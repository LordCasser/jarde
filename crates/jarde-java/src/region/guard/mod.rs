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

mod finally;
mod loop_transfer;
mod monitor;
mod twr;

pub(crate) use finally::shared_finally_candidate;
use finally::*;
pub(crate) use loop_transfer::DeadLoopTransferHandler;
use monitor::*;
use twr::*;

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
        /// Whether the guarded body contains internal control flow that the region walker recovers
        /// into [`Region::Guard`]'s `body` tree instead of emitting straight from `plan.body()`.
        structured_body: bool,
        /// The proved exception-table row ordinals whose ranges may cover instructions in the
        /// guarded body (and its entry block), authorizing those exception edges during structured
        /// body recovery.
        body_rows: Vec<u32>,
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
    /// One named catch (single or multi-catch) and two normal completions sharing a proved
    /// catch-all cleanup handler.
    SharedFinally {
        /// Exception-table ordinals of the `k >= 1` consecutive named catch rows in table order.
        named_rows: Vec<u32>,
        /// Exception-table ordinals of `[try_any, catch_any]`.
        any_rows: [u32; 2],
        /// A final row may protect only the catch-all handler's binding store.
        binding_row: Option<u32>,
        catch_body: (u32, u32),
        catch_handler: CanonicalBlockId,
        /// Constant-pool class indexes of the `k >= 1` named catch rows in exception-table order.
        catch_types: Vec<u16>,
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
    /// Two matching nested catches around the normal and exceptional cleanup copies.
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
    /// Two catch-all rows and two equivalent iterable cleanups. The first row covers only the
    /// throwing body call. The second covers only the handler's binding store. Each exit then runs
    /// one iterator loop — the same list value, the same `iterator` / `hasNext` / `next` targets
    /// and the same per-item call — and the exceptional copy rethrows the bound throwable.
    ///
    /// The normal cleanup is a region of its own, not a straight `body_range`: the loop is what
    /// the existing walker structures inside `finally`.
    HandlerLoopFinally {
        /// Body row, then the binding-store row, in table order.
        rows: [u32; 2],
        /// The normal iterator cleanup, excluding the transfer to the method's normal completion.
        normal_cleanup: (u32, u32),
        /// The handler's iterator cleanup, excluding the binding store and the rethrow.
        handler_cleanup: (u32, u32),
        /// The `athrow` of the handler's original throwable.
        rethrow: u32,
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
    /// Every path through `finally` terminates abruptly (`return` or `throw`); no normal-completion
    /// tail exists and `plan.join` is always `None`.
    AbruptTerminal {
        dead_save: Option<u32>,
        drops_caught_with_pop: bool,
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
pub(crate) struct NestedInnerFinally {
    pub(crate) inner_body: (u32, u32),
    pub(crate) normal_cleanup: (u32, u32),
}

impl NestedInnerFinally {
    pub(crate) fn inner_body(&self) -> (u32, u32) {
        self.inner_body
    }

    pub(crate) fn normal_cleanup(&self) -> (u32, u32) {
        self.normal_cleanup
    }
}

/// Bounded CFG metadata for a `Shape::Finally` whose `finally` clause is walked as a structured
/// `Region` (for conditional or unconditional abrupt `finally` blocks).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StructuredFinally {
    /// Entry block of the canonical `finally` copy to walk with `Walker`.
    pub(crate) entry: CanonicalBlockId,
    /// Exact canonical blocks belonging to the canonical `finally` copy (excluding any
    /// separate pure normal-completion leaf block such as `iload saved; ireturn` or
    /// `aload primary; athrow`).
    pub(crate) blocks: Vec<CanonicalBlockId>,
    /// Normal-completion leaf block(s) where the canonical `finally` copy exits normally.
    /// Empty for [`FinallyCompletion::AbruptTerminal`].
    pub(crate) normal_exit_boundaries: Vec<CanonicalBlockId>,
    /// Physical BCIs elided by folding this `finally` (the unrendered exceptional copy BCIs for
    /// dual-copy `finally`, primary binding/load/athrow BCIs for exception-only `finally`,
    /// elided `SavedReturn` save/load BCIs, or an elided `dead_save` store).
    pub(crate) elided_bcis: Vec<u32>,
    /// Physical BCIs inside `blocks` that belong to a normal-completion tail (e.g. trailing
    /// `iload saved; ireturn`, `aload primary; athrow`, or `goto join`) and must be skipped when
    /// lowering `finally_body`.
    pub(crate) skipped_finally_bcis: Vec<u32>,
    /// Optional self-covering catch-all binding row ordinal owned by this `finally`.
    pub(crate) binding_row: Option<u32>,
}

/// One verified unprotected exit stub leaving `try` or `catch` through an isomorphic `finally`
/// cleanup copy before jumping to an enclosing loop target or the construct's normal join (or
/// executing a proved return).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SharedFinallyExitStub {
    /// Canonical block holding this exit copy and its terminal transfer/return.
    pub(crate) block: CanonicalBlockId,
    /// Half-open BCI span `[cleanup_start, cleanup_end)` of this unprotected cleanup copy.
    pub(crate) cleanup_span: (u32, u32),
    /// Terminal `goto`/`goto_w` (or `return`) instruction BCI of this exit stub.
    pub(crate) transfer_bci: u32,
    /// Ultimate normal target block for an unconditional `goto`, or `None` for a proved return.
    pub(crate) target: Option<CanonicalBlockId>,
    /// True when the entire canonical block is this unprotected exit stub (`block.bci() == cleanup_span.0`).
    pub(crate) standalone: bool,
    /// Optional `(save_store_bci, return_bci)` pair for a proved saved-value return stub.
    pub(crate) saved_return: Option<(u32, u32)>,
}

/// Crate-internal certificate for a fragmented `Shape::SharedFinally` with `m >= 1` disjoint
/// protected `try` segments and `p >= 1` disjoint protected `catch` segments, where every normal
/// exit leaving `try` or `catch` executes a proved isomorphic copy of the `finally` cleanup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FragmentedSharedFinally {
    /// Every `(handler_ordinal, (start_bci, end_bci))` row protecting the `try` body.
    pub(crate) try_rows: Vec<(u32, (u32, u32))>,
    /// Every `(handler_ordinal, (start_bci, end_bci))` row protecting the `catch` body.
    pub(crate) catch_rows: Vec<(u32, (u32, u32))>,
    /// Disjoint sorted protected `try` segments `(start_bci, end_bci)`.
    pub(crate) try_segments: Vec<(u32, u32)>,
    /// Disjoint sorted protected `catch` segments `(start_bci, end_bci)`.
    pub(crate) catch_segments: Vec<(u32, u32)>,
    /// Verified exit stubs leaving `try`.
    pub(crate) try_stubs: Vec<SharedFinallyExitStub>,
    /// Verified exit stubs leaving `catch`.
    pub(crate) catch_stubs: Vec<SharedFinallyExitStub>,
    /// Physical BCIs elided by folding this fragmented `finally` (unrendered exit cleanup copies,
    /// saved-return temp loads/stores, and the exceptional `finally` handler).
    pub(crate) elided_bcis: Vec<u32>,
    /// Physical BCIs of exit-stub cleanup/transfer instructions that must be skipped when lowering
    /// the `try` and `catch` bodies (cleared before lowering the single rendered `finally` body).
    pub(crate) skipped_body_bcis: Vec<u32>,
}

/// Optional nested or structured `finally` metadata carried by [`Plan`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum NestedFinallyCleanup {
    InnerTry(NestedInnerFinally),
    Structured(StructuredFinally),
    FragmentedShared(FragmentedSharedFinally),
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
/// the cleanup ([`enclosing_clauses`]). The clause's handler is either one straight block (written
/// directly from `body`) or a bounded single-entry handler region recovered into
/// [`Region::Guard`]'s `enclosing_catch` clause.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnclosingCatch {
    /// The first exception-table row the clause is read from. A clause javac splits across
    /// several rows records only that first row: the others are the clause's own pieces, taken
    /// into the shape's rows by the proof and written by nothing else.
    row_ordinal: u32,
    /// The constant-pool index of the one class the clause names.
    catch_type: u16,
    /// The slot the handler's own binding store fills: the clause's parameter.
    parameter: u16,
    /// The canonical block the row's handler entry is.
    handler: CanonicalBlockId,
    /// The clause body's instructions, from the binding store to the entry block's end.
    body: (u32, u32),
    /// Every canonical block owned by this enclosing catch clause.
    blocks: Vec<CanonicalBlockId>,
    /// The post-try continuation block that normal exits of this clause converge to, if any.
    continuation: Option<CanonicalBlockId>,
    /// Whether the handler requires structured region recovery into a `CatchClause`.
    structured: bool,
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

    pub(crate) fn blocks(&self) -> &[CanonicalBlockId] {
        &self.blocks
    }

    pub(crate) fn continuation(&self) -> Option<&CanonicalBlockId> {
        self.continuation.as_ref()
    }

    pub(crate) fn is_structured(&self) -> bool {
        self.structured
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

    pub(crate) fn needs_structured_twr_walk(&self) -> bool {
        matches!(
            self.shape,
            Shape::Resources {
                structured_body: true,
                ..
            }
        ) || (matches!(self.shape, Shape::Resources { .. })
            && self
                .enclosing
                .as_deref()
                .is_some_and(EnclosingCatch::is_structured))
    }

    pub(crate) fn finally_fallthrough(&self) -> Option<&FinallyFallthrough> {
        self.finally_fallthrough.as_ref()
    }

    pub(crate) fn nested_finally(&self) -> Option<&NestedInnerFinally> {
        match self.nested_finally.as_ref() {
            Some(NestedFinallyCleanup::InnerTry(inner)) => Some(inner),
            _ => None,
        }
    }

    pub(crate) fn structured_finally(&self) -> Option<&StructuredFinally> {
        match self.nested_finally.as_ref() {
            Some(NestedFinallyCleanup::Structured(structured)) => Some(structured),
            _ => None,
        }
    }

    pub(crate) fn fragmented_shared_finally(&self) -> Option<&FragmentedSharedFinally> {
        match self.nested_finally.as_ref() {
            Some(NestedFinallyCleanup::FragmentedShared(fragmented)) => Some(fragmented),
            _ => None,
        }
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
            | Shape::ResourceGuardFinally { .. }
            | Shape::HandlerLoopFinally { .. } => &FINALLY,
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
    Claimed(Box<Plan>),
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
    pool: &'a [CpEntryFacts],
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
    #[allow(clippy::too_many_arguments)]
    fn new(
        canonical: &'a CanonicalCfg,
        view: &'a NormalFlowView,
        ssa: &'a SsaTable,
        ops: &'a Operations,
        pool: &'a [CpEntryFacts],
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
            pool,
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
                | Some(Operation::ArrayLength)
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

/// A dead catch-all candidate. Ordinary methods stop on the counts and the normal view, before
/// [`Facts`] is built.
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
    if !FINALLY.admits(profile) || view.loops() != 1 {
        return Ok(None);
    }
    let Some(row) = code.exception_handlers.first() else {
        return Ok(None);
    };
    if row.catch_type_index.is_some() {
        return Ok(None);
    }
    let Some(handler) = canonical
        .blocks()
        .iter()
        .find(|block| block.id().bci() == row.handler_bci && block.id().path().is_empty())
    else {
        return Ok(None);
    };
    let Some(node) = view.index_of(handler.id()) else {
        return Ok(None);
    };
    if !view.predecessors(node).is_empty()
        || !view.successors(node).is_empty()
        || view.loop_entered_at(node).is_some()
    {
        return Ok(None);
    }
    let mut facts = Facts::new(
        canonical,
        view,
        ssa,
        ops,
        &[],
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
    pool: &[CpEntryFacts],
    handlers: &[ExceptionHandlerFact],
    sites: &Sites,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    budget: &mut Budget,
) -> Result<Verdict, StopReason> {
    let mut facts = Facts::new(canonical, view, ssa, ops, pool, handlers, sites, budget);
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
        if let Some(plan) = prove_local_increment_loop_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_nullable_resource_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_flag_conditional_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_local_null_conditional_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_segmented_null_lead_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_void_loop_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_empty_catch_call_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_nested_join_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_shared_join_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_shared_finally(facts, current, None)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_fragmented_shared_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
        }
        if let Some(plan) = prove_abrupt_finally(facts, current)? {
            return Ok(Some(Verdict::Claimed(Box::new(plan))));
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
    /// True when `javac` split this `try/catch` (without `finally`) across multiple disjoint
    /// segments separated strictly by pure unconditional `goto` gaps leaving the protected body.
    pub(crate) segmented: bool,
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
    pool: &[CpEntryFacts],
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
        let mut facts = Facts::new(canonical, view, ssa, ops, pool, handlers, &sites, budget);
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
        let mut facts = Facts::new(canonical, view, ssa, ops, pool, handlers, &sites, budget);
        if let Some(site) = exception_only_catch(&mut facts, &handlers[0])? {
            return Ok(Some(Catches {
                sites: vec![site],
                join: None,
                protected_end: handlers[0].end_bci,
                lead: (current.bci(), handlers[0].start_bci),
                inner: None,
                transparent: None,
                segmented: false,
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
        let facts = Facts::new(canonical, view, ssa, ops, pool, handlers, &sites, budget);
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
            segmented: false,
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
    let mut facts = Facts::new(canonical, view, ssa, ops, pool, handlers, &sites, budget);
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
                            // If `plan` is a strictly contained inner guarded construct (such as
                            // an inner `try/finally` inside an outer `try/catch` sharing the same
                            // entry BCI) and every outer named row has a strictly higher ordinal
                            // than every inner row owned by `plan`, let `catches` claim the outer
                            // `try/catch` first so `Walker` recovers the inner guard inside the
                            // outer `try` body.
                            let outer_start = reading.0;
                            let outer_innermost_end = reading.1[0];
                            let owned_strictly_inside = plan.enclosing().is_none()
                                && !plan.owned().is_empty()
                                && plan.owned().iter().all(|block| {
                                    outer_start <= block.bci()
                                        && facts.end_of(block) <= outer_innermost_end
                                });
                            let inner_max_ordinal = facts
                                .handlers
                                .iter()
                                .filter(|row| {
                                    !clauses.iter().any(|outer| outer.ordinal == row.ordinal)
                                        && plan
                                            .owned()
                                            .iter()
                                            .any(|block| block.bci() == row.handler_bci)
                                        && outer_start <= row.start_bci
                                        && row.end_bci <= outer_innermost_end
                                })
                                .map(|row| row.ordinal)
                                .max();
                            let outer_dominates_order =
                                inner_max_ordinal.is_some_and(|inner_max| {
                                    clauses.iter().all(|outer| outer.ordinal > inner_max)
                                });
                            if !(owned_strictly_inside && outer_dominates_order) {
                                // The rule claimed a block whose rows read as clauses already,
                                // without taking one of them for itself: no `try (…)` header is
                                // part of this reading, and the block keeps today's answer.
                                return Ok(None);
                            }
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
            let first_rows = rows_of(*end);
            let Some(mut sites) = clause_sites(&facts, &first_rows) else {
                return Ok(None);
            };
            if fragmented.is_none()
                && let Some((last_end, segmented_sites)) =
                    segmented_named_catch(&mut facts, start, *end, &sites)?
            {
                return Ok(Some(Catches {
                    sites: segmented_sites,
                    join: join_after(&facts, last_end),
                    protected_end: last_end,
                    lead,
                    inner: None,
                    transparent: None,
                    segmented: true,
                }));
            }
            sites.shrink_to_fit();
            Ok(Some(Catches {
                sites,
                join: join_after(&facts, *end),
                protected_end: *end,
                lead,
                inner: None,
                transparent: None,
                segmented: false,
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
            // The outer statement's body is the inner statement **and the code after it, up to the
            // outer range's end**: the outer join is read off that end's own transfer. When that
            // end is no transfer, the body has no normal exit of its own — unless the inner join
            // lies past the outer range, which is `javac`'s glue `goto` for an outer body that *is*
            // the inner statement (the glue sits after the outer handler): then both levels state
            // the inner join, and the walk reads through it.
            let inner_join = join_after(&facts, *inner_end);
            let join = fragmented
                .filter(|proof| {
                    outer.iter().all(|row| proof.is_outer_row(row.ordinal))
                        && inner.iter().all(|row| row.ordinal == proof.inner_row)
                })
                .map(|proof| proof.outer_join.clone())
                .or_else(|| join_after(&facts, *outer_end))
                .or_else(|| {
                    inner_join
                        .as_ref()
                        .filter(|join| join.bci() >= *outer_end)
                        .cloned()
                });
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
                    segmented: false,
                })),
                transparent: None,
                segmented: false,
            }))
        }
        _ => Ok(None),
    }
}

/// Coalesces a `try/catch` (without `finally`) whose protected range `javac` split into `m >= 2`
/// disjoint sorted segments separated strictly by pure unprotected `goto`/`goto_w` transfer gaps
/// (e.g., labeled `break`/`continue` leaving an inner loop inside `try/catch`).
fn segmented_named_catch(
    facts: &mut Facts<'_>,
    start: u32,
    first_end: u32,
    base_sites: &[CatchSite],
) -> Result<Option<(u32, Vec<CatchSite>)>, StopReason> {
    if base_sites.is_empty() {
        return Ok(None);
    }
    let Some(min_handler_bci) = base_sites.iter().map(|site| site.handler.bci()).min() else {
        return Ok(None);
    };
    if first_end >= min_handler_bci {
        return Ok(None);
    }
    let expected_signature: Vec<(u32, Vec<u16>)> = base_sites
        .iter()
        .map(|site| {
            let CatchTypes::Named(types) = &site.types else {
                return (u32::MAX, Vec::new());
            };
            (site.handler.bci(), types.clone())
        })
        .collect();
    if expected_signature
        .iter()
        .any(|(handler, types)| *handler == u32::MAX || types.is_empty())
    {
        return Ok(None);
    }
    let handler_bcis: BTreeSet<u32> = expected_signature.iter().map(|(h, _)| *h).collect();
    // Collect all named rows targeting any of our clause handlers inside `[start, min_handler_bci)`.
    let mut by_segment: BTreeMap<(u32, u32), Vec<&ExceptionHandlerFact>> = BTreeMap::new();
    for row in facts.handlers {
        if row.catch_type_index.is_some()
            && handler_bcis.contains(&row.handler_bci)
            && row.start_bci >= start
            && row.end_bci <= min_handler_bci
        {
            by_segment
                .entry((row.start_bci, row.end_bci))
                .or_default()
                .push(row);
        }
    }
    if by_segment.len() < 2 {
        return Ok(None);
    }
    let segments: Vec<(u32, u32)> = by_segment.keys().copied().collect();
    if segments[0] != (start, first_end) {
        return Ok(None);
    }
    if segments.iter().any(|(s, e)| s >= e)
        || segments.windows(2).any(|pair| pair[0].1 >= pair[1].0)
    {
        return Ok(None);
    }
    let last_end = segments.last().unwrap().1;
    // Reject if ANY other row (such as a catch-all `finally` or unrelated catch) overlaps
    // `[start, last_end)`.
    let all_segment_ordinals: BTreeSet<u32> = by_segment
        .values()
        .flat_map(|rows| rows.iter().map(|row| row.ordinal))
        .collect();
    for row in facts.handlers {
        if !all_segment_ordinals.contains(&row.ordinal)
            && row.start_bci < last_end
            && row.end_bci > start
        {
            return Ok(None);
        }
    }
    // Every segment must produce the exact same ordered `(handler, catch_types)` clauses.
    let mut merged = base_sites.to_vec();
    for (seg_idx, seg) in segments.iter().enumerate() {
        let rows = &by_segment[seg];
        let Some(seg_sites) = clause_sites(facts, rows) else {
            return Ok(None);
        };
        if seg_sites.len() != base_sites.len() {
            return Ok(None);
        }
        for (idx, (seg_site, base_site)) in seg_sites.iter().zip(base_sites.iter()).enumerate() {
            if seg_site.handler != base_site.handler
                || seg_site.types != base_site.types
                || seg_site.parameter != base_site.parameter
            {
                return Ok(None);
            }
            if seg_idx > 0 {
                merged[idx].rows.extend(seg_site.rows.iter().copied());
            }
        }
    }
    // Every gap `(S_i.1, S_{i+1}.0)` must consist strictly of pure unprotected `goto`/`goto_w`
    // instructions targeting outside `[start, last_end)` (zero side effects, zero may-throw).
    for pair in segments.windows(2) {
        let gap = (pair[0].1, pair[1].0);
        let gap_bcis = facts.bcis(gap);
        if gap_bcis.is_empty() {
            return Ok(None);
        }
        for bci in gap_bcis {
            facts.charge(bci)?;
            if !facts.covering(bci).is_empty()
                || facts.op(bci) != Some(&Operation::Transfer)
                || !facts
                    .step(bci)
                    .is_some_and(|step| matches!(step.instruction.opcode(), 0xa7 | 0xc8))
            {
                return Ok(None);
            }
            let Some(block) = facts.block_of(bci) else {
                return Ok(None);
            };
            let succs = facts.view.successor_ids(block);
            let [target] = succs.as_slice() else {
                return Ok(None);
            };
            if start <= target.bci() && target.bci() < last_end {
                return Ok(None);
            }
        }
    }
    Ok(Some((last_end, merged)))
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
            Some(site) if site.handler == handler => {
                let CatchTypes::Named(indices) = &mut site.types else {
                    return None;
                };
                if indices.contains(&type_index) {
                    return None;
                }
                indices.push(type_index);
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
struct ProvedEnclosingClause {
    parameter: u16,
    blocks: Vec<CanonicalBlockId>,
    structured: bool,
}

struct Enclosure<'a> {
    /// Every row the presentation writes around the statement: the whole-construct clause when one
    /// proves, and otherwise the split clause rows.
    clauses: Vec<&'a ExceptionHandlerFact>,
    /// The whole-construct clause: its row and proved handler parameter/blocks.
    enclosing: Option<(&'a ExceptionHandlerFact, ProvedEnclosingClause)>,
}

fn enclosing_clauses<'a>(
    facts: &mut Facts<'a>,
    current: &CanonicalBlockId,
    // The statement's own first instruction: the first resource's initialisation. The block may
    // hold statements written before it (the lead), which the clause does not cover — JLS
    // 14.20.3 puts the initialisation inside the `try`, and nothing before it.
    shape_start: u32,
    own: &[u32],
    handler_end: u32,
    continuation: Option<&CanonicalBlockId>,
) -> Option<Enclosure<'a>> {
    let own_handlers: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| own.contains(&row.ordinal))
        .map(|row| row.handler_bci)
        .collect();
    // The whole-construct reading first: one row over the entire lowering, named, with a handler
    // that is none of the shape's own and proves as either one straight block or a bounded
    // single-entry handler region.
    let mut full_span = facts.handlers.iter().filter(|row| {
        row.catch_type_index.is_some()
            && row.start_bci <= shape_start
            && row.end_bci >= handler_end
            && !own_handlers.contains(&row.handler_bci)
    });
    let single_full_row = match (full_span.next(), full_span.next()) {
        (Some(row), None) => Some(row),
        _ => None,
    };
    let enclosing = single_full_row.and_then(|row| {
        enclosing_clause(
            facts,
            row,
            &[row.ordinal],
            (shape_start, handler_end),
            continuation,
        )
        .map(|clause| (row, clause))
    });
    if let Some((row, proved)) = enclosing {
        return Some(Enclosure {
            clauses: vec![row],
            enclosing: Some((row, proved)),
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
    let start = clauses.first().map(|row| row.start_bci);
    let mut ends: Vec<u32> = clauses.iter().map(|row| row.end_bci).collect();
    ends.sort_unstable();
    ends.dedup();
    let split = (start.is_some()
        && clauses.iter().all(|row| Some(row.start_bci) == start)
        && ends.len() <= 2)
        .then_some(clauses.clone());
    // The split reading is complete when no other named row of a foreign handler touches the
    // lowering: a row it leaves out is the clause's own second piece, read by the split
    // whole-construct reading below.
    let complete = split.as_ref().is_some_and(|clauses| {
        facts.handlers.iter().all(|row| {
            row.catch_type_index.is_none()
                || own_handlers.contains(&row.handler_bci)
                || clauses.iter().any(|clause| clause.ordinal == row.ordinal)
                || !(row.start_bci < handler_end && row.end_bci > shape_start)
        })
    });
    if !complete
        && let Some((rows, proved)) =
            split_whole_construct(facts, shape_start, handler_end, &own_handlers, continuation)
    {
        return Some(Enclosure {
            clauses: rows.clone(),
            enclosing: Some((rows[0], proved)),
        });
    }
    split.map(|clauses| Enclosure {
        clauses,
        enclosing: None,
    })
}

/// The **split whole-construct** reading: one clause whose protection javac wrote as several rows
/// because the code between them cannot raise — `try (…) { return …; } catch (E e) { … }` protects
/// the statement's own code up to the normal close as one range and the cleanup as another, the
/// `iload; ireturn` between them being unprotected. The rows are one clause when they name one
/// class and reach one handler, none of them is a full span of its own (that is the whole-construct
/// reading above), the first begins no later than the resources' initialisation (JLS 14.20.3:
/// the initialisation is inside the `try`), the last ends no earlier than the cleanup's rethrow
/// and none ends past it, and every instruction between that may throw lies in one of them. The
/// handler proves via [`enclosing_clause`].
fn split_whole_construct<'a>(
    facts: &mut Facts<'a>,
    shape_start: u32,
    handler_end: u32,
    own_handlers: &[u32],
    continuation: Option<&CanonicalBlockId>,
) -> Option<(Vec<&'a ExceptionHandlerFact>, ProvedEnclosingClause)> {
    let mut rows: Vec<&ExceptionHandlerFact> = facts
        .handlers
        .iter()
        .filter(|row| {
            row.catch_type_index.is_some()
                && row.start_bci < handler_end
                && row.end_bci > shape_start
                && !own_handlers.contains(&row.handler_bci)
        })
        .collect();
    let (handler, catch_type) = (rows.first()?.handler_bci, rows.first()?.catch_type_index);
    if rows
        .iter()
        .any(|row| row.handler_bci != handler || row.catch_type_index != catch_type)
    {
        return None;
    }
    rows.sort_by_key(|row| row.start_bci);
    if rows[0].start_bci > shape_start
        || rows.iter().any(|row| row.end_bci > handler_end)
        || rows.last()?.end_bci < handler_end
    {
        return None;
    }
    for effect in facts.ssa.effects().instructions() {
        facts.charge(effect.bci()).ok()?;
        let bci = effect.bci();
        if shape_start <= bci
            && bci < handler_end
            && effect.may_throw()
            && !rows
                .iter()
                .any(|row| row.start_bci <= bci && bci < row.end_bci)
        {
            return None;
        }
    }
    let allowed: Vec<u32> = rows.iter().map(|row| row.ordinal).collect();
    let proved = enclosing_clause(
        facts,
        rows[0],
        &allowed,
        (shape_start, handler_end),
        continuation,
    )?;
    Some((rows, proved))
}

/// Proves the one clause wound around a whole lowering as either a straight single block or a
/// bounded single-entry handler region.
///
/// The fast path admits one canonical block whose entry instruction is a handler binding store,
/// whose remaining instructions stay in the straight-line statement subset (plus `return` and
/// [`Facts::discarded_call_pop`]), and whose only normal exit (if any) is `continuation`.
///
/// When the handler contains control flow (such as an `if` branch or multiple blocks), the general
/// path admits a bounded single-entry subgraph rooted at `entry`:
/// * `entry` starts at `row.handler_bci` with a verified [`handler_binding`] store and has no
///   normal predecessors;
/// * no foreign exception-table row targets `entry` or any interior block of the handler;
/// * every interior block has all normal predecessors strictly inside the handler subgraph;
/// * every normal edge leaving the handler subgraph lands at `continuation` (when present), and
///   when `continuation` is `None`, all exits terminate inside the subgraph (`return`/`throw`);
/// * no exception-table row overlaps any instruction in the handler subgraph, no monitor
///   instruction or subroutine `Call` edge occurs inside it, and no handler block overlaps the
///   guarded construct's `[shape_start, handler_end)` span.
fn enclosing_clause(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
    allowed_rows: &[u32],
    forbidden_span: (u32, u32),
    continuation: Option<&CanonicalBlockId>,
) -> Option<ProvedEnclosingClause> {
    let entry = facts.row_handler(row)?;
    let steps = facts.in_block(&entry);
    let first = steps.first()?;
    if first.bci() != row.handler_bci {
        return None;
    }
    let Some(Operation::Store { slot }) = facts.op(row.handler_bci) else {
        return None;
    };
    let parameter = *slot;
    if !handler_binding(facts, row.handler_bci) {
        return None;
    }
    if facts
        .handlers
        .iter()
        .any(|other| other.handler_bci == row.handler_bci && !allowed_rows.contains(&other.ordinal))
    {
        return None;
    }
    let straight_body = steps.iter().skip(1).all(|step| {
        facts.statement_carried(step.bci())
            || matches!(facts.op(step.bci()), Some(Operation::Return))
            || facts.discarded_call_pop(step.bci())
    });
    let straight_exit = match facts.view.successor_ids(&entry).as_slice() {
        [] => true,
        [one] => continuation.is_some_and(|join| one == join),
        _ => false,
    };
    if straight_body && straight_exit {
        return Some(ProvedEnclosingClause {
            parameter,
            blocks: vec![entry],
            structured: false,
        });
    }
    let entry_node = facts.view.index_of(&entry)?;
    if !facts.view.predecessors(entry_node).is_empty() {
        return None;
    }
    const MAX_HANDLER_BLOCKS: usize = 64;
    let mut visited: BTreeSet<CanonicalBlockId> = BTreeSet::from([entry.clone()]);
    let mut queue: std::collections::VecDeque<CanonicalBlockId> =
        std::collections::VecDeque::from([entry.clone()]);
    while let Some(block) = queue.pop_front() {
        facts.charge(block.bci()).ok()?;
        let block_end = facts.end_of(&block);
        if block.bci() < forbidden_span.1 && block_end > forbidden_span.0 {
            return None;
        }
        if block != entry
            && facts
                .handlers
                .iter()
                .any(|other| other.handler_bci == block.bci())
        {
            return None;
        }
        let bcis: Vec<u32> = facts
            .in_block(&block)
            .iter()
            .map(|instruction| instruction.bci())
            .collect();
        for bci in bcis {
            facts.charge(bci).ok()?;
            if !facts.covering(bci).is_empty() {
                return None;
            }
            match facts.op(bci) {
                Some(Operation::Monitor { .. }) | None => return None,
                Some(Operation::Other) if !facts.discarded_call_pop(bci) => return None,
                _ => {}
            }
        }
        for succ in facts.view.successor_ids(&block) {
            if continuation.is_some_and(|join| succ == *join) {
                continue;
            }
            if visited.insert(succ.clone()) {
                if visited.len() > MAX_HANDLER_BLOCKS {
                    return None;
                }
                queue.push_back(succ);
            }
        }
    }
    for edge in facts.canonical.edges() {
        if visited.contains(edge.from()) {
            facts.charge(edge.from().bci()).ok()?;
            if matches!(edge.kind(), CanonicalEdgeKind::Call { .. }) {
                return None;
            }
        }
    }
    let mut visited_nodes = BTreeSet::new();
    for block in &visited {
        visited_nodes.insert(facts.view.index_of(block)?);
    }
    for block in &visited {
        if block == &entry {
            continue;
        }
        let node = facts.view.index_of(block)?;
        if facts
            .view
            .predecessors(node)
            .iter()
            .any(|pred| !visited_nodes.contains(pred))
        {
            return None;
        }
    }
    let mut blocks: Vec<CanonicalBlockId> = visited.into_iter().collect();
    blocks.sort_by_key(CanonicalBlockId::bci);
    Some(ProvedEnclosingClause {
        parameter,
        blocks,
        structured: true,
    })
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
