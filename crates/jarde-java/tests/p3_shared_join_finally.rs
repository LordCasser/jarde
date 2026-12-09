//! The fixed JADX shared-join finally class has one owner for every physical block.

use std::collections::BTreeSet;

use jarde_java::{
    DeclaringClass, MethodFacts, RecoveryEvidenceRequest, RecoveryFacts, RecoveryRequest,
    StopReason, pass::JAVA_8, recover,
};
use jarde_jvm::engine::analyze_method_ir;
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest, Quality};
use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
use jarde_reader::budget::{Budget, CancellationToken, Limits};
use jarde_reader::model::{
    ClassBytesId, Digest, ExecutionReport, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
    PhysicalMethodId, PhysicalVariant,
};
use jarde_reader::view::{
    DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode, MultiReleasePolicy,
    PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
};

const FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoin.class");
const CATCH_LOOP_TEST3: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/TestTryCatchFinally3$TestCls.class"
);
const MULTI_RETURN_LOOP_TEST5: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test5-multi-return/TestTryCatchFinally5$TestCls.class"
);
const MULTI_RETURN_LOOP_TEST5_NEIGHBORS: [(&str, &[u8]); 6] = [
    (
        "different-receiver",
        include_bytes!("fixtures/multi-return-loop-finally/different-receiver.class"),
    ),
    (
        "different-target",
        include_bytes!("fixtures/multi-return-loop-finally/different-target.class"),
    ),
    (
        "saved-value-rewritten",
        include_bytes!("fixtures/multi-return-loop-finally/saved-value-rewritten.class"),
    ),
    (
        "self-row-expanded",
        include_bytes!("fixtures/multi-return-loop-finally/self-row-expanded.class"),
    ),
    (
        "throwable-rewritten",
        include_bytes!("fixtures/multi-return-loop-finally/throwable-rewritten.class"),
    ),
    (
        "loop-extra-exit",
        include_bytes!("fixtures/multi-return-loop-finally/loop-extra-exit.class"),
    ),
];

fn recover_multi_return_test5(class: &[u8], budget: Option<Budget>) -> jarde_java::RecoveryReport {
    recover_method(
        class,
        "test",
        "(Ljadx/tests/integration/trycatch/TestTryCatchFinally5$TestCls$A;Ljadx/tests/integration/trycatch/TestTryCatchFinally5$TestCls$B;)Ljava/util/List;",
        "jadx/tests/integration/trycatch/TestTryCatchFinally5$TestCls",
        0x0001,
        budget,
    )
}

#[test]
fn multi_return_loop_test5_has_one_finally_and_all_bci_origins() {
    let report = recover_multi_return_test5(MULTI_RETURN_LOOP_TEST5, None);
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(
        report.regions.iter().all(|region| region.structured),
        "{}",
        report.text
    );
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
    for bci in [
        0, 1, 2, 5, 6, 7, 10, 11, 12, 13, 14, 19, 21, 23, 28, 31, 32, 34, 36, 41, 43, 44, 47, 48,
        51, 53, 55, 56, 58, 63, 68, 69, 71, 76, 79, 81, 83, 85, 90, 92, 93, 95, 97, 102, 104,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci}: {}",
            report.text
        );
    }
}

#[test]
fn multi_return_loop_test5_valid_neighbors_refuse_and_stops_discard_partial_output() {
    for (name, class) in MULTI_RETURN_LOOP_TEST5_NEIGHBORS {
        let report = recover_multi_return_test5(class, None);
        assert!(
            !report.text.contains("finally {"),
            "{name}: {}",
            report.text
        );
        assert_eq!(report.quality, Quality::Fallback, "{name}: {}", report.text);
        assert!(report.text.contains("@bytecode"), "{name}: {}", report.text);
    }
    let mut tiny = limits();
    tiny.analysis_steps = 1;
    let stopped = recover_multi_return_test5(MULTI_RETURN_LOOP_TEST5, Some(Budget::new(tiny)));
    assert!(matches!(stopped.stop(), Some(StopReason::Budget { .. })));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover_multi_return_test5(
        MULTI_RETURN_LOOP_TEST5,
        Some(Budget::with_cancellation_token(limits(), token)),
    );
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
}
const CATCH_VALUE_TEST7: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/baseline/debug/physical-class/TestTryCatchFinally7$TestCls.class"
);
const CATCH_VALUE_TEST7_NODEBUG: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/baseline/nodebug/physical-class/TestTryCatchFinally7$TestCls.class"
);
const CATCH_VALUE_TEST7_NEIGHBORS: [(&str, &[u8]); 7] = [
    (
        "wrong-field",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/neighbors/wrong-field.class"
        ),
    ),
    (
        "wrong-receiver",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/neighbors/wrong-receiver.class"
        ),
    ),
    (
        "wrong-increment",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/neighbors/wrong-increment.class"
        ),
    ),
    (
        "rewritten-return",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/neighbors/rewritten-return.class"
        ),
    ),
    (
        "rewritten-throwable",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/neighbors/rewritten-throwable.class"
        ),
    ),
    (
        "self-row-covers-cleanup",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/neighbors/self-row-covers-cleanup.class"
        ),
    ),
    (
        "extra-protected-entry",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test7-audit/neighbors/extra-protected-entry.class"
        ),
    ),
];

/// The joined value's deformations are compiled at test time so their sources stay auditable: the
/// arm call renamed and one statement ahead of the try, and the catch arm writing the other
/// boolean constant. The certificate reads each arm's own last store and the join's phi over the
/// two stored values, not the sample's call name, its constant or its coordinates.
const CATCH_VALUE_TEST7_MORPH_RENAMED_OFFSET_SOURCE: &str = r#"
public class TestTryCatchFinally7MorphDrift {

    public int f = 0;

    private boolean open(Object obj) {
        return obj != null;
    }

    public boolean test(Object obj) {
        this.f = 0;
        boolean res;
        try {
            res = open(obj);
        } catch (Throwable e) {
            res = false;
        } finally {
            this.f += 1;
        }
        return res;
    }
}
"#;

const CATCH_VALUE_TEST7_MORPH_CATCH_TRUE_SOURCE: &str = r#"
public class TestTryCatchFinally7MorphTrue {

    public int f = 0;

    private boolean exc(Object obj) {
        return obj != null;
    }

    public boolean test(Object obj) {
        boolean res;
        try {
            res = exc(obj);
        } catch (Throwable e) {
            res = true;
        } finally {
            this.f += 1;
        }
        return res;
    }
}
"#;

/// The join returns the decoy's slot, not the one the arms write: the merge block is not the
/// arms' variable's own read, so the statement is no joined-value finally.
const CATCH_VALUE_TEST7_DECOY_RETURN_SOURCE: &str = r#"
public class TestTryCatchFinally7DecoyReturn {

    public int f = 0;

    private boolean exc(Object obj) {
        return obj != null;
    }

    public boolean test(Object obj) {
        boolean res = false;
        boolean decoy = true;
        try {
            res = exc(obj);
        } catch (Throwable e) {
            res = false;
        } finally {
            this.f += 1;
        }
        return decoy;
    }
}
"#;

/// A third write of the joined slot stands in the lead, before the try: the two arms' stores are
/// then not the variable's only writes, and the statement is no joined-value finally.
const CATCH_VALUE_TEST7_LEAD_STORE_SOURCE: &str = r#"
public class TestTryCatchFinally7LeadStore {

    public int f = 0;

    private boolean exc(Object obj) {
        return obj != null;
    }

    public boolean test(Object obj) {
        boolean res = false;
        try {
            res = exc(obj);
        } catch (Throwable e) {
            res = false;
        } finally {
            this.f += 1;
        }
        return res;
    }
}
"#;

/// The cleanup's shared increment is a shared constant, not a fixed one: `+= 2` pushes
/// `iconst_2` and `+= 200` pushes `sipush 200`, both decoding to the one `Push(Int(n))` the
/// three copies must agree on.
const CATCH_VALUE_TEST7_MORPH_INCREMENT_TWO_SOURCE: &str = r#"
public class TestTryCatchFinally7MorphIncTwo {

    public int f = 0;

    private boolean exc(Object obj) {
        return obj != null;
    }

    public boolean test(Object obj) {
        boolean res;
        try {
            res = exc(obj);
        } catch (Throwable e) {
            res = false;
        } finally {
            this.f += 2;
        }
        return res;
    }
}
"#;

const CATCH_VALUE_TEST7_MORPH_INCREMENT_WIDE_SOURCE: &str = r#"
public class TestTryCatchFinally7MorphIncWide {

    public int f = 0;

    private boolean exc(Object obj) {
        return obj != null;
    }

    public boolean test(Object obj) {
        boolean res;
        try {
            res = exc(obj);
        } catch (Throwable e) {
            res = false;
        } finally {
            this.f += 200;
        }
        return res;
    }
}
"#;

/// The mixed increment's base: one copy of this class's cleanup is rewritten to `iconst_2` after
/// the compile, so the certificate's copies face one `n` that is no longer shared.
const CATCH_VALUE_TEST7_MORPH_INCREMENT_MIXED_SOURCE: &str = r#"
public class TestTryCatchFinally7MorphIncMixed {

    public int f = 0;

    private boolean exc(Object obj) {
        return obj != null;
    }

    public boolean test(Object obj) {
        boolean res;
        try {
            res = exc(obj);
        } catch (Throwable e) {
            res = false;
        } finally {
            this.f += 1;
        }
        return res;
    }
}
"#;

const NULLABLE_RESOURCE_TEST9: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/TestTryCatchFinally9$TestCls.class"
);

/// The two admission deformations are compiled at test time so the morphs' sources stay
/// auditable; the fixed fixture and its neighbors remain the frozen historical inputs.
const NULLABLE_RESOURCE_TEST9_MORPH_OFFSET_DRIFT_SOURCE: &str = r#"
import java.io.IOException;
import java.io.InputStream;
import java.util.Scanner;

public class TestTryCatchFinally9Morph {

    public String test() throws IOException {
        InputStream in = null;
        try {
            in = getClass().getResourceAsStream("resource");
            Scanner s = new Scanner(in).useDelimiter("\\A");
            s.toString();
            return s.hasNext() ? s.next() : "";
        } finally {
            if (in != null) {
                in.close();
            }
        }
    }
}
"#;

const NULLABLE_RESOURCE_TEST9_MORPH_BRANCH_NULL_SOURCE: &str = r#"
import java.io.IOException;
import java.io.InputStream;
import java.util.Scanner;

public class TestTryCatchFinally9NullBranch {

    public CharSequence test() throws IOException {
        InputStream in = null;
        try {
            in = getClass().getResourceAsStream("resource");
            Scanner s = new Scanner(in).useDelimiter("\\A");
            return s.hasNext() ? null : null;
        } finally {
            if (in != null) {
                in.close();
            }
        }
    }
}
"#;

/// The `long` parameter holds two slots ahead of the resource, so the resource, the saved return
/// and the binding all land two slots further back than the fixed sample's — the certificate
/// reads the slots the bytes state, not the sample's own numbering.
const NULLABLE_RESOURCE_TEST9_MORPH_WIDE_SLOTS_SOURCE: &str = r#"
import java.io.IOException;
import java.io.InputStream;
import java.util.Scanner;

public class TestTryCatchFinally9WideSlots {

    public String test(long pad) throws IOException {
        InputStream in = null;
        try {
            in = getClass().getResourceAsStream("resource");
            Scanner s = new Scanner(in).useDelimiter("\\A");
            s.toString();
            return s.hasNext() ? s.next() : "";
        } finally {
            if (in != null) {
                in.close();
            }
        }
    }
}
"#;

/// The resource is acquired through `open` and released through `release`, a type of this file's
/// own: neither call is the sample's `getResourceAsStream`/`close` pair, and the certificate must
/// match the two copies against each other, not against one member's name.
const NULLABLE_RESOURCE_TEST9_MORPH_RENAMED_CALLS_SOURCE: &str = r#"
import java.util.Scanner;

public class TestTryCatchFinally9Rename {

    static class Connection {

        Connection open(String name) {
            return this;
        }

        void release() {
        }
    }

    public String test() {
        Connection in = null;
        try {
            in = new Connection().open("resource");
            Scanner s = new Scanner(in.toString()).useDelimiter("\\A");
            s.toString();
            return s.hasNext() ? s.next() : "";
        } finally {
            if (in != null) {
                in.release();
            }
        }
    }
}
"#;

/// The assignment sits in one arm only, so the value the normal close reads is the merge of the
/// lead's null and the assignment — no single body store reaches the normal exit.
const NULLABLE_RESOURCE_TEST9_ONE_ARM_ASSIGN_SOURCE: &str = r#"
import java.io.IOException;
import java.io.InputStream;

public class TestTryCatchFinally9OneArm {

    public String test(boolean flag) throws IOException {
        InputStream in = null;
        try {
            if (flag) {
                in = getClass().getResourceAsStream("resource");
            }
            return in == null ? null : in.toString();
        } finally {
            if (in != null) {
                in.close();
            }
        }
    }
}
"#;

fn compile_morph(source: &str, class: &str) -> Vec<u8> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("jarde-test9-morph-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("the morph build directory is created");
    let source_path = directory.join(format!("{class}.java"));
    std::fs::write(&source_path, source).expect("the morph source is written");
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(&source_path)
        .current_dir(&directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let bytes = std::fs::read(directory.join(format!("{class}.class"))).expect("the morph is read");
    std::fs::remove_dir_all(&directory).expect("the morph build directory is removed");
    bytes
}

/// The cleanup copies are `aload_0; dup; getfield; <constant>; iadd; putfield`: the rewrite finds
/// all three by that shape and changes the exception-path copy's constant, so the mixed increment
/// is built from the source's own bytes rather than a sample's offsets.
fn rewrite_one_increment_constant(class: &[u8], from: u8, to: u8) -> Vec<u8> {
    let mut copies = Vec::new();
    for position in 0..class.len().saturating_sub(9) {
        let window = &class[position..position + 10];
        if window[0] == 0x2a
            && window[1] == 0x59
            && window[2] == 0xb4
            && window[5] == from
            && window[6] == 0x60
            && window[7] == 0xb5
        {
            copies.push(position + 5);
        }
    }
    assert_eq!(copies.len(), 3, "the three cleanup copies are found");
    let mut rewritten = class.to_vec();
    rewritten[copies[2]] = to;
    rewritten
}
const NULLABLE_RESOURCE_TEST9_NEIGHBORS: [(&str, &[u8]); 7] = [
    (
        "different-null-test",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/neighbors/different-null-test.class"
        ),
    ),
    (
        "different-receiver",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/neighbors/different-receiver.class"
        ),
    ),
    (
        "different-target",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/neighbors/different-target.class"
        ),
    ),
    (
        "saved-return-rewritten",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/neighbors/saved-return-rewritten.class"
        ),
    ),
    (
        "throwable-rewritten",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/neighbors/throwable-rewritten.class"
        ),
    ),
    (
        "self-row-covers-close",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/neighbors/self-row-covers-close.class"
        ),
    ),
    (
        "extra-normal-exit",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test9-catch-finally/neighbors/extra-normal-exit.class"
        ),
    ),
];
const CATCH_LOOP_TEST3_NEIGHBORS: [(&str, &[u8]); 7] = [
    (
        "wrong-receiver",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/neighbors/wrong-receiver.class"
        ),
    ),
    (
        "wrong-target",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/neighbors/wrong-target.class"
        ),
    ),
    (
        "self-row-covers-cleanup",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/neighbors/self-row-covers-cleanup.class"
        ),
    ),
    (
        "throwable-rewritten",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/neighbors/throwable-rewritten.class"
        ),
    ),
    (
        "extra-protected-entry",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/neighbors/extra-protected-entry.class"
        ),
    ),
    (
        "extra-catch-coverage",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/neighbors/extra-catch-coverage.class"
        ),
    ),
    (
        "unknown-body-invoke",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test3-catch-finally/neighbors/unknown-body-invoke.class"
        ),
    ),
];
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
const TWO_CATCH_TEST17: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/Test17.class"
);
const HANDLER_LOOP_TEST11: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/TestTryCatchFinally11$TestCls.class"
);
const HANDLER_LOOP_TEST11_NEIGHBORS: [(&str, &[u8], &str); 7] = [
    (
        "handler-second-entry",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/handler-second-entry.class"
        ),
        "FinallyLoop",
    ),
    (
        "different-list",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/different-list.class"
        ),
        "FinallyLoopList",
    ),
    (
        "different-target",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/different-target.class"
        ),
        "FinallyLoop",
    ),
    (
        "different-loop-test",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/different-loop-test.class"
        ),
        "FinallyLoop",
    ),
    (
        "cleanup-self-protected",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/cleanup-self-protected.class"
        ),
        "FinallyLoop",
    ),
    (
        "throwable-rewritten",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/throwable-rewritten.class"
        ),
        "FinallyLoop",
    ),
    (
        "extra-normal-exit",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/extra-normal-exit.class"
        ),
        "FinallyLoop",
    ),
];
const TWO_CATCH_TEST17_NEIGHBORS: [&[u8]; 7] = [
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/near/different-target.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/near/cleanup-covered.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/near/cleanup-self-protected.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/near/rows-swapped.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/near/saved-return-rewritten.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/near/throwable-rewritten.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/near/external-cleanup-entry.class"
    ),
];
const NESTED_TEST_CLS: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/TestTryCatchFinally12$TestCls.class"
);
const SEGMENTED_TEST13_FIXED: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/TestTryCatchFinally13$TestCls.fixed.class"
);
const SEGMENTED_TEST13_ACCEPTANCE: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/acceptance/TestTryCatchFinally13$TestCls.class"
);
const CONCAT_SAVED: &[u8] =
    include_bytes!("../../../tests/fixtures/p3-concat-saved-finally/v8/FinallyOnce.class");
const CONDITIONAL_TEST14: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/TestTryCatchFinally14$TestCls.class"
);
const CONDITIONAL_TEST14_MINIMAL: &[u8] =
    include_bytes!("../../../tests/fixtures/p3-conditional-finally/Test14-minimal.class");
const CONDITIONAL_TEST14_NEGATIVES: [&[u8]; 9] = [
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
    include_bytes!("../../../tests/fixtures/p3-conditional-finally/Test14-slot0.class"),
    include_bytes!("../../../tests/fixtures/p3-conditional-finally/Test14-second-field.class"),
    include_bytes!("../../../tests/fixtures/p3-conditional-finally/Test14-handler-call.class"),
];
const CONCAT_SAVED_NEGATIVES: [&[u8]; 3] = [
    include_bytes!("../../../tests/fixtures/p3-concat-saved-finally/negatives/non-concat.class"),
    include_bytes!(
        "../../../tests/fixtures/p3-concat-saved-finally/negatives/extra-consumer.class"
    ),
    include_bytes!("../../../tests/fixtures/p3-concat-saved-finally/negatives/range-shrunk.class"),
];
const SEGMENTED_TEST13_NEGATIVES: [&[u8]; 5] = [
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/cleanup-target.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/branch-bypass.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/range-expanded.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/rethrow-changed.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/acceptance/external-entry.class"
    ),
];
const NESTED_OTHER_CONSTANT: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test3MatchingOtherConstant.class"
);
const NESTED_TEST3_NEGATIVES: [&[u8]; 5] = [
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test3DifferentConstant.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test3DifferentField.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test3DifferentTarget.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test3StoredResult.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test3WidenedRow.class"
    ),
];
const NESTED_TEST12_NEGATIVES: [(&str, &[u8]); 8] = [
    (
        "test1",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test1DifferentConstant.class"
        ),
    ),
    (
        "test1",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test1WidenedRow.class"
        ),
    ),
    (
        "test1",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test1BypassCleanup.class"
        ),
    ),
    (
        "test1",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test1ChangedRethrow.class"
        ),
    ),
    (
        "test2",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test2DifferentConstant.class"
        ),
    ),
    (
        "test2",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test2WidenedRow.class"
        ),
    ),
    (
        "test2",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test2BypassCleanup.class"
        ),
    ),
    (
        "test2",
        include_bytes!(
            "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/Test2ChangedRethrow.class"
        ),
    ),
];
const NEGATIVES: [&[u8]; 3] = [
    include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinValueMismatch.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinRow.class"
    ),
    include_bytes!(
        "../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinEdge.class"
    ),
];

fn limits() -> Limits {
    Limits {
        input_bytes: 1 << 20,
        archive_entries: 100,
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
        nested_depth: 16,
        dependency_depth: 8,
        elapsed_millis: u64::MAX,
    }
}

fn recover_test(class: &[u8], recovery_budget: Option<Budget>) -> jarde_java::RecoveryReport {
    recover_method(
        class,
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally$TestCls",
        0x0002,
        recovery_budget,
    )
}

#[test]
fn catch_value_test7_has_one_field_finally_and_joined_return() {
    for class in [CATCH_VALUE_TEST7, CATCH_VALUE_TEST7_NODEBUG] {
        let report = recover_method(
            class,
            "test",
            "(Ljava/lang/Object;)Z",
            "jadx/tests/integration/trycatch/TestTryCatchFinally7$TestCls",
            0x0002,
            None,
        );
        assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
        assert!(!report.text.contains("@bytecode"), "{}", report.text);
        assert_eq!(
            report.text.matches("finally {").count(),
            1,
            "{}",
            report.text
        );
        assert_eq!(
            report.text.matches("this.f += 1;").count(),
            1,
            "{}",
            report.text
        );
        assert_eq!(
            report.text.matches("return res;").count()
                + report.text.matches("return local2;").count(),
            1,
            "{}",
            report.text
        );
        for bci in [
            0, 1, 2, 5, 6, 7, 8, 11, 12, 13, 16, 19, 20, 21, 22, 23, 24, 27, 28, 29, 32, 35, 37,
            38, 39, 42, 43, 44, 47, 49, 50, 51,
        ] {
            assert!(
                !report.source_map.of_bci(bci).is_empty(),
                "BCI {bci}: {}",
                report.text
            );
        }
    }
}

#[test]
fn catch_value_test7_verifier_valid_neighbors_refuse_finally() {
    for (name, class) in CATCH_VALUE_TEST7_NEIGHBORS {
        let report = recover_method(
            class,
            "test",
            "(Ljava/lang/Object;)Z",
            "jadx/tests/integration/trycatch/TestTryCatchFinally7$TestCls",
            0x0002,
            None,
        );
        assert!(
            !report.text.contains("finally {"),
            "{name}: {}",
            report.text
        );
        assert!(report.text.contains("@bytecode"), "{name}: {}", report.text);
        for bci in [0, 19, 35, 50] {
            assert!(
                !report.source_map.of_bci(bci).is_empty(),
                "{name}: BCI {bci} missing: {}",
                report.text
            );
        }
    }
}

#[test]
fn catch_value_test7_budget_and_cancellation_discard_partial_output() {
    let recover = |budget| {
        recover_method(
            CATCH_VALUE_TEST7,
            "test",
            "(Ljava/lang/Object;)Z",
            "jadx/tests/integration/trycatch/TestTryCatchFinally7$TestCls",
            0x0002,
            Some(budget),
        )
    };
    let mut tiny = limits();
    tiny.analysis_steps = 1;
    let stopped = recover(Budget::new(tiny));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    assert!(matches!(stopped.stop(), Some(StopReason::Budget { .. })));
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover(Budget::with_cancellation_token(limits(), token));
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
}

#[test]
fn catch_value_test7_morph_survives_renamed_call_and_offset_drift() {
    // `open` computes the arm's value and one statement precedes the try: every coordinate after
    // the lead moved and the call is not the sample's own name, so the certificate must read each
    // arm's own last store and the join's phi over the two stored values.
    let report = recover_method(
        &compile_morph(
            CATCH_VALUE_TEST7_MORPH_RENAMED_OFFSET_SOURCE,
            "TestTryCatchFinally7MorphDrift",
        ),
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7MorphDrift",
        0x0001,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("this.f += 1;").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("return res;").count() + report.text.matches("return local2;").count(),
        1,
        "{}",
        report.text
    );
}

#[test]
fn catch_value_test7_morph_survives_catch_true_arm() {
    // The catch arm writes `true`, not the sample's `iconst_0`: the merge is of the two arms' own
    // stored values, whatever constants they are, so the one finally with the joined return
    // recovers as before.
    let report = recover_method(
        &compile_morph(
            CATCH_VALUE_TEST7_MORPH_CATCH_TRUE_SOURCE,
            "TestTryCatchFinally7MorphTrue",
        ),
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7MorphTrue",
        0x0001,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("this.f += 1;").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("return res;").count() + report.text.matches("return local2;").count(),
        1,
        "{}",
        report.text
    );
}

#[test]
fn catch_value_test7_morph_survives_increment_two() {
    // The three copies share `iconst_2`: the certificate reads the copies' shared constant, not
    // the sample's own `1`, so the same lowering recovers with the doubled increment.
    let report = recover_method(
        &compile_morph(
            CATCH_VALUE_TEST7_MORPH_INCREMENT_TWO_SOURCE,
            "TestTryCatchFinally7MorphIncTwo",
        ),
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7MorphIncTwo",
        0x0001,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("this.f += 2;").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("return res;").count() + report.text.matches("return local2;").count(),
        1,
        "{}",
        report.text
    );
}

#[test]
fn catch_value_test7_morph_survives_wide_increment() {
    // `+= 200` pushes `sipush 200`, the widened encoding of the same `Push(Int(n))`: the shared
    // increment is read from the copies, not from the one-byte `iconst` forms.
    let report = recover_method(
        &compile_morph(
            CATCH_VALUE_TEST7_MORPH_INCREMENT_WIDE_SOURCE,
            "TestTryCatchFinally7MorphIncWide",
        ),
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7MorphIncWide",
        0x0001,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("this.f += 200;").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("return res;").count() + report.text.matches("return local2;").count(),
        1,
        "{}",
        report.text
    );
}

#[test]
fn catch_value_test7_morph_mixed_increment_refuses_finally() {
    // One copy's `iconst_1` is rewritten to `iconst_2`: each copy alone stays a well-formed
    // increment, but the three copies must share one `n`, so the mixed constant keeps the
    // whole-method quote. The unrewritten twin recovers, so the refusal below is the mixed `n`
    // alone.
    let compiled = compile_morph(
        CATCH_VALUE_TEST7_MORPH_INCREMENT_MIXED_SOURCE,
        "TestTryCatchFinally7MorphIncMixed",
    );
    let twin = recover_method(
        &compiled,
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7MorphIncMixed",
        0x0001,
        None,
    );
    assert!(twin.produced(), "{:?}\n{}", twin.outcome, twin.text);
    assert!(twin.text.contains("finally {"), "{}", twin.text);
    let mixed = rewrite_one_increment_constant(&compiled, 0x04, 0x05);
    let report = recover_method(
        &mixed,
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7MorphIncMixed",
        0x0001,
        None,
    );
    assert!(!report.text.contains("finally {"), "{}", report.text);
    assert!(report.text.contains("@bytecode"), "{}", report.text);
}

#[test]
fn catch_value_test7_decoy_join_return_refuses_finally() {
    // The join returns the decoy's slot: the merge block does not read the slot the arms write,
    // so the joined-value certificate refuses and the method keeps its whole-method quote.
    let report = recover_method(
        &compile_morph(
            CATCH_VALUE_TEST7_DECOY_RETURN_SOURCE,
            "TestTryCatchFinally7DecoyReturn",
        ),
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7DecoyReturn",
        0x0001,
        None,
    );
    assert!(!report.text.contains("finally {"), "{}", report.text);
    assert!(report.text.contains("@bytecode"), "{}", report.text);
}

#[test]
fn catch_value_test7_lead_store_refuses_finally() {
    // The lead stores the arms' slot before the try: with a third write of the joined slot, the
    // two arms' stores are not the variable's only writes, so the certificate refuses.
    let report = recover_method(
        &compile_morph(
            CATCH_VALUE_TEST7_LEAD_STORE_SOURCE,
            "TestTryCatchFinally7LeadStore",
        ),
        "test",
        "(Ljava/lang/Object;)Z",
        "TestTryCatchFinally7LeadStore",
        0x0001,
        None,
    );
    assert!(!report.text.contains("finally {"), "{}", report.text);
    assert!(report.text.contains("@bytecode"), "{}", report.text);
}

#[test]
fn nullable_resource_test9_has_one_finally_and_complete_origins() {
    let report = recover_method_with_parameters(
        NULLABLE_RESOURCE_TEST9,
        "test",
        "()Ljava/lang/String;",
        "jadx/tests/integration/trycatch/TestTryCatchFinally9$TestCls",
        0x0001,
        1,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
    for bci in [
        0, 1, 2, 3, 6, 8, 11, 12, 15, 16, 17, 20, 22, 25, 26, 27, 30, 33, 34, 37, 40, 42, 43, 44,
        47, 48, 51, 52, 53, 55, 56, 59, 60, 63, 65,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci}: {}",
            report.text
        );
    }
}

#[test]
fn nullable_resource_test9_neighbors_refuse_and_stops_are_atomic() {
    let recover_test9 = |class, recovery_budget| {
        recover_method_with_parameters(
            class,
            "test",
            "()Ljava/lang/String;",
            "jadx/tests/integration/trycatch/TestTryCatchFinally9$TestCls",
            0x0001,
            1,
            recovery_budget,
        )
    };
    for (name, class) in NULLABLE_RESOURCE_TEST9_NEIGHBORS {
        let report = recover_test9(class, None);
        assert!(
            !report.text.contains("finally {"),
            "{name}: {}",
            report.text
        );
        assert!(report.text.contains("@bytecode"), "{name}: {}", report.text);
        assert!(
            !report.source_map.is_empty(),
            "{name}: missing fallback origins"
        );
    }
    let mut tiny = limits();
    tiny.analysis_steps = 1;
    let stopped = recover_test9(NULLABLE_RESOURCE_TEST9, Some(Budget::new(tiny)));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    assert!(matches!(stopped.stop(), Some(StopReason::Budget { .. })));
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover_test9(
        NULLABLE_RESOURCE_TEST9,
        Some(Budget::with_cancellation_token(limits(), token)),
    );
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
}

#[test]
fn nullable_resource_test9_morph_survives_body_offset_drift() {
    // The same source shape with one extra body statement: the certificate reads the lowering's
    // structure, not instruction coordinates, so the drifted saved-return store (BCI 47), the
    // cleanup head (48) and the handler still recover as the one finally with the hoisted
    // resource declaration.
    let report = recover_method_with_parameters(
        &compile_morph(
            NULLABLE_RESOURCE_TEST9_MORPH_OFFSET_DRIFT_SOURCE,
            "TestTryCatchFinally9Morph",
        ),
        "test",
        "()Ljava/lang/String;",
        "jadx/tests/integration/trycatch/TestTryCatchFinally9Morph",
        0x0001,
        1,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
    let declaration = report.text.find("java.io.InputStream local1;");
    let opening_try = report.text.find("try {");
    assert!(
        declaration.is_some() && opening_try.is_some() && declaration < opening_try,
        "the resource's declaration must hoist before the try: {}",
        report.text
    );
    for bci in [0, 1, 2, 11, 25, 30, 32, 35, 42, 47, 48, 52, 56, 58, 64, 70] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci}: {}",
            report.text
        );
    }
}

#[test]
fn nullable_resource_test9_morph_types_saved_return_from_frames() {
    // A branched `null` return: the saved-return store saves a merged `null` value, and the
    // frames name the merge's own type — no certificate slot or return-type name of its own is
    // consulted, so a non-String reference return declares from the frames like any other local.
    let report = recover_method_with_parameters(
        &compile_morph(
            NULLABLE_RESOURCE_TEST9_MORPH_BRANCH_NULL_SOURCE,
            "TestTryCatchFinally9NullBranch",
        ),
        "test",
        "()Ljava/lang/CharSequence;",
        "jadx/tests/integration/trycatch/TestTryCatchFinally9NullBranch",
        0x0001,
        1,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("java.lang.CharSequence local3 = local2.hasNext() ? null : null;"),
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
}

#[test]
fn nullable_resource_test9_morph_survives_slot_widening() {
    // A `long` parameter moves the resource, the saved return and the binding two slots back:
    // the certificate reads each slot from the store that fills it, so the same lowering over a
    // wider frame still recovers as the one finally with the hoisted declaration.
    let report = recover_method_with_parameters(
        &compile_morph(
            NULLABLE_RESOURCE_TEST9_MORPH_WIDE_SLOTS_SOURCE,
            "TestTryCatchFinally9WideSlots",
        ),
        "test",
        "(J)Ljava/lang/String;",
        "TestTryCatchFinally9WideSlots",
        0x0001,
        3,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
    let declaration = report.text.find("InputStream local3;");
    let opening_try = report.text.find("try {");
    assert!(
        declaration.is_some() && opening_try.is_some() && declaration < opening_try,
        "the resource's declaration must hoist before the try: {}",
        report.text
    );
}

/// The fused saved-return layout is compiled at test time so its source stays auditable: javac
/// lands the body's ternary join on the saved-return store, so one canonical block holds the
/// saved store and the cleanup head together, while the statement's entry block holds the lead
/// ahead of the protected body. Both are fusions the expected filter must carry through the
/// plan's own proved segments, not blocks it may drop.
const NULLABLE_RESOURCE_TEST9_MORPH_FUSED_SAVED_RETURN_SOURCE: &str = r#"
import java.io.IOException;
import java.io.InputStream;
import java.util.Scanner;

public class TestTryCatchFinally9FusedSavedReturn {

    public String test() throws IOException {
        InputStream in = null;
        try {
            in = getClass().getResourceAsStream("config");
            Scanner scan = new Scanner(in).useDelimiter("\\R");
            scan.toString();
            return scan.hasNext() ? scan.next() : "empty";
        } finally {
            if (in != null) {
                in.close();
            }
        }
    }
}
"#;

/// The fused body-tail layout: the body's own `if` joins ahead of the saved-return store, so one
/// canonical block holds the joined value, the saved store and the cleanup head together, and no
/// canonical block starts at the saved store anymore. The body walk resolves its exit at the
/// block that *contains* the saved store, and the cleanup walk carries its own start block's
/// body-tail instructions through the plan's body segment — both readings are the plan's own
/// proved spans, so the statement recovers as the one finally.
const NULLABLE_RESOURCE_TEST9_MORPH_FUSED_BODY_TAIL_SOURCE: &str = r#"
import java.io.IOException;
import java.io.InputStream;
import java.util.Scanner;

public class TestTryCatchFinally9FusedBodyTail {

    public String test() throws IOException {
        InputStream in = null;
        try {
            in = getClass().getResourceAsStream("config");
            Scanner scan = new Scanner(in).useDelimiter("\\R");
            if (scan.hasNext()) {
                scan.next();
            }
            return "done";
        } finally {
            if (in != null) {
                in.close();
            }
        }
    }
}
"#;

#[test]
fn nullable_resource_test9_morph_survives_renamed_resource_calls() {
    // `open` acquires the resource and `release` closes it: the two copies are matched against
    // each other — same member, same receiver value, same shape — and no certificate name of the
    // sample's own pair is consulted.
    let report = recover_method_with_parameters(
        &compile_morph(
            NULLABLE_RESOURCE_TEST9_MORPH_RENAMED_CALLS_SOURCE,
            "TestTryCatchFinally9Rename",
        ),
        "test",
        "()Ljava/lang/String;",
        "TestTryCatchFinally9Rename",
        0x0001,
        1,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".release();").count(),
        1,
        "{}",
        report.text
    );
    let declaration = report.text.find("Connection local1;");
    let opening_try = report.text.find("try {");
    assert!(
        declaration.is_some() && opening_try.is_some() && declaration < opening_try,
        "the resource's declaration must hoist before the try: {}",
        report.text
    );
}

#[test]
fn nullable_resource_morph_fused_saved_return_cleanup_head_recovers() {
    // The ternary join fuses the saved-return store with the cleanup head into one canonical
    // block (47 holds 47, 48 and 49 — 48 starts no block), and the entry block holds the lead
    // ahead of the body. Both bounded walks must carry their shared blocks through the plan's own
    // proved segments — the walk's span, the lead, the saved return — and the statement still
    // recovers as the one finally with the hoisted declaration and every physical origin.
    let report = recover_method_with_parameters(
        &compile_morph(
            NULLABLE_RESOURCE_TEST9_MORPH_FUSED_SAVED_RETURN_SOURCE,
            "TestTryCatchFinally9FusedSavedReturn",
        ),
        "test",
        "()Ljava/lang/String;",
        "TestTryCatchFinally9FusedSavedReturn",
        0x0001,
        1,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
    let declaration = report.text.find("java.io.InputStream local1;");
    let opening_try = report.text.find("try {");
    assert!(
        declaration.is_some() && opening_try.is_some() && declaration < opening_try,
        "the resource's declaration must hoist before the try: {}",
        report.text
    );
    let blocks: BTreeSet<_> = report
        .regions
        .iter()
        .flat_map(|region| &region.blocks)
        .copied()
        .collect();
    // The fused cleanup block is the saved-return store's own block; the cleanup head does not
    // start one of its own.
    assert!(
        blocks.contains(&47) && !blocks.contains(&48),
        "{blocks:?}: {}",
        report.text
    );
    assert_eq!(report.regions.len(), 1);
    for bci in [
        0, 1, 2, 8, 11, 12, 17, 20, 22, 25, 27, 30, 31, 32, 35, 38, 39, 42, 45, 47, 48, 49, 52, 53,
        56, 57, 58, 60, 61, 64, 65, 68, 70,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci}: {}",
            report.text
        );
    }
}

#[test]
fn nullable_resource_morph_fused_body_tail_cleanup_head_recovers_and_matches_original_run() {
    // The recorded exit-resolution gap, flipped to recovery: the fused block is neither walk's
    // start block, so each walk leans only on the plan's own proved segments — the body walk's
    // span plus the saved return, and the cleanup walk's start block additionally through the
    // plan's body segment — while the body walk's exit resolves at the block containing the
    // saved store, not at the vanished block start. The statement recovers as the one finally,
    // and the recovered body is rebuilt and executed against the original's own run.
    let report = recover_method_with_parameters(
        &compile_morph(
            NULLABLE_RESOURCE_TEST9_MORPH_FUSED_BODY_TAIL_SOURCE,
            "TestTryCatchFinally9FusedBodyTail",
        ),
        "test",
        "()Ljava/lang/String;",
        "TestTryCatchFinally9FusedBodyTail",
        0x0001,
        1,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
    let declaration = report.text.find("java.io.InputStream local1;");
    let opening_try = report.text.find("try {");
    assert!(
        declaration.is_some() && opening_try.is_some() && declaration < opening_try,
        "the resource's declaration must hoist before the try: {}",
        report.text
    );
    assert_eq!(report.regions.len(), 1);
    assert!(
        report.regions.iter().all(|region| region.structured),
        "{}",
        report.text
    );
    // Controlled rebuild: the recovered body compiles inside a wrapper of its own and runs to
    // the same observable the original class does over the same resource.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "jarde-fused-body-tail-rerun-{}-{nonce}",
        std::process::id()
    ));
    let original = directory.join("original");
    let rebuilt = directory.join("rebuilt");
    std::fs::create_dir_all(&original).expect("the original run directory is created");
    std::fs::create_dir_all(&rebuilt).expect("the rebuilt run directory is created");
    std::fs::write(
        original.join("TestTryCatchFinally9FusedBodyTail.java"),
        NULLABLE_RESOURCE_TEST9_MORPH_FUSED_BODY_TAIL_SOURCE,
    )
    .expect("the original source is written");
    std::fs::write(
        rebuilt.join("Rerun.java"),
        format!(
            "import java.io.IOException;\nimport java.io.InputStream;\nimport java.util.Scanner;\n\npublic class Rerun {{\n    public String test() throws IOException {{\n{}\n    }}\n}}\n",
            report.text
        ),
    )
    .expect("the recovered body is wrapped");
    for directory in [&original, &rebuilt] {
        std::fs::write(directory.join("config"), "first\nsecond\n")
            .expect("the classpath resource is written");
        std::fs::write(
            directory.join("MorphRunner.java"),
            "public class MorphRunner {\n    public static void main(String[] args) throws Exception {\n        System.out.println(new Rerun().test());\n    }\n}\n",
        )
        .expect("the runner is written");
    }
    std::fs::write(
        original.join("MorphRunner.java"),
        "public class MorphRunner {\n    public static void main(String[] args) throws Exception {\n        System.out.println(new TestTryCatchFinally9FusedBodyTail().test());\n    }\n}\n",
    )
    .expect("the original runner is written");
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(original.join("TestTryCatchFinally9FusedBodyTail.java"))
        .current_dir(&original)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(rebuilt.join("Rerun.java"))
        .current_dir(&rebuilt)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    for directory in [&original, &rebuilt] {
        let compiled = std::process::Command::new("javac")
            .args(["--release", "8", "-g:none", "-Xlint:-options", "-cp"])
            .arg(directory)
            .arg(directory.join("MorphRunner.java"))
            .current_dir(directory)
            .output()
            .expect("javac runs");
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
    }
    let run = |directory: &std::path::Path| {
        let output = std::process::Command::new("java")
            .env_remove("JAVA_TOOL_OPTIONS")
            .env_remove("_JAVA_OPTIONS")
            .env_remove("JDK_JAVA_OPTIONS")
            .env_remove("CLASSPATH")
            .arg("-cp")
            .arg(directory)
            .arg("MorphRunner")
            .output()
            .expect("java runs the rebuilt body");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("runner stdout is utf-8")
    };
    let original_run = run(&original);
    let rebuilt_run = run(&rebuilt);
    assert_eq!(original_run, "done\n");
    assert_eq!(rebuilt_run, original_run);
    std::fs::remove_dir_all(&directory).expect("the rerun directory is removed");
}

#[test]
fn nullable_resource_test9_one_arm_assignment_refuses_finally() {
    // The assignment sits in one arm only: the value the normal close reads is the arm merge, not
    // the one store's own — the normal path's reaching value is a fact the certificate reads, and
    // this shape states none.
    let report = recover_method_with_parameters(
        &compile_morph(
            NULLABLE_RESOURCE_TEST9_ONE_ARM_ASSIGN_SOURCE,
            "TestTryCatchFinally9OneArm",
        ),
        "test",
        "(Z)Ljava/lang/String;",
        "TestTryCatchFinally9OneArm",
        0x0001,
        2,
        None,
    );
    assert!(!report.text.contains("finally {"), "{}", report.text);
    assert!(report.text.contains("@bytecode"), "{}", report.text);
    assert!(!report.source_map.is_empty(), "missing fallback origins");
}

#[test]
fn catch_loop_test3_has_one_finally_and_all_bci_origins() {
    let report = recover_method(
        CATCH_LOOP_TEST3,
        "test",
        "(Ljadx/core/dex/nodes/ClassNode;Ljava/util/List;)V",
        "jadx/tests/integration/trycatch/TestTryCatchFinally3$TestCls",
        0x0009,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(report.regions.iter().all(|region| region.structured));
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("arg0.unload();").count(),
        1,
        "{}",
        report.text
    );
    assert!(
        report.text.contains("catch (java.lang.Exception"),
        "{}",
        report.text
    );
    for bci in [
        0, 1, 4, 5, 10, 11, 12, 17, 20, 21, 26, 29, 30, 31, 32, 35, 38, 39, 42, 45, 46, 49, 51, 52,
        53, 58, 59, 62, 65, 67, 68, 71, 73, 74,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} has no source origin: {}",
            report.text
        );
    }
}

#[test]
fn catch_loop_test3_verifier_valid_neighbors_refuse_finally() {
    for (name, class) in CATCH_LOOP_TEST3_NEIGHBORS {
        let report = recover_method(
            class,
            "test",
            "(Ljadx/core/dex/nodes/ClassNode;Ljava/util/List;)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally3$TestCls",
            0x0009,
            None,
        );
        if name == "unknown-body-invoke" {
            // General SSA catch-escape analysis proves `arg1.listIter()` in the try body cannot
            // receive the catch parameter, so this valid sibling-scoped try/catch/finally recovers
            // cleanly without a method-name whitelist.
            assert!(
                report.produced(),
                "{name}: {:?}\n{}",
                report.outcome,
                report.text
            );
            assert!(
                report.regions.iter().all(|region| region.structured),
                "{name}"
            );
            assert!(
                !report.text.contains("@bytecode"),
                "{name}: {}",
                report.text
            );
            assert!(
                report.text.contains("arg1.listIter()"),
                "{name}: {}",
                report.text
            );
            assert_eq!(
                report.text.matches("finally {").count(),
                1,
                "{name}: {}",
                report.text
            );
            assert_eq!(
                report.text.matches("arg0.unload();").count(),
                1,
                "{name}: {}",
                report.text
            );
        } else {
            assert!(
                !report.text.contains("finally {"),
                "{name}: {}",
                report.text
            );
            assert!(report.text.contains("@bytecode"), "{name}: {}", report.text);
            assert!(
                report.regions.iter().any(|region| !region.structured),
                "{name}"
            );
            for bci in [38, 45, 65] {
                assert!(
                    !report.source_map.of_bci(bci).is_empty(),
                    "{name}: physical block BCI {bci} vanished"
                );
            }
        }
    }
}

#[test]
fn catch_loop_test3_stop_discards_text_and_source_map() {
    let recover = |budget| {
        recover_method(
            CATCH_LOOP_TEST3,
            "test",
            "(Ljadx/core/dex/nodes/ClassNode;Ljava/util/List;)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally3$TestCls",
            0x0009,
            Some(budget),
        )
    };
    let mut tiny = limits();
    tiny.analysis_steps = 1;
    let stopped = recover(Budget::new(tiny));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    assert!(matches!(stopped.stop(), Some(StopReason::Budget { .. })));
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover(Budget::with_cancellation_token(limits(), token));
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
}

fn recover_method(
    class: &[u8],
    name: &str,
    descriptor: &str,
    owner: &str,
    flags: u16,
    recovery_budget: Option<Budget>,
) -> jarde_java::RecoveryReport {
    recover_method_with_parameters(class, name, descriptor, owner, flags, 2, recovery_budget)
}

fn recover_method_with_parameters(
    class: &[u8],
    name: &str,
    descriptor: &str,
    owner: &str,
    flags: u16,
    parameters: u16,
    recovery_budget: Option<Budget>,
) -> jarde_java::RecoveryReport {
    let mut budget = Budget::new(limits());
    let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("fixture opens");
    let method = PhysicalMethodId {
        owner: PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        },
        name: JvmBytes(name.as_bytes().to_vec()),
        descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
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
    let analysis = analyze_method_ir(
        std::slice::from_ref(&snapshot),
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
            method,
            stages: AnalysisStage::ALL.to_vec(),
        },
        &mut budget,
    )
    .expect("fixed class analyzes");
    let facts = RecoveryFacts::new(
        MethodFacts::new(name, descriptor, parameters)
            .with_access_flags(flags)
            .with_declaring_class(DeclaringClass::new(owner, 0x0021)),
    );
    let mut budget = recovery_budget.unwrap_or(budget);
    recover(
        &RecoveryRequest::new(
            analysis.ir(),
            &facts,
            JAVA_8,
            jarde_reader::view::RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: jarde_reader::view::LayoutMode::Generic,
            },
        )
        .with_evidence(RecoveryEvidenceRequest::all()),
        &mut budget,
    )
}

#[test]
fn fixed_shared_join_has_one_finally_and_complete_physical_ownership() {
    let report = recover_test(FIXTURE, None);
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert_eq!(report.text.matches("this.f = true;").count(), 1);
    assert!(report.text.contains("finally {"), "{}", report.text);
    assert!(
        report.text.contains("}\n    return this.f;"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    let blocks: Vec<_> = report
        .regions
        .iter()
        .flat_map(|region| &region.blocks)
        .copied()
        .collect();
    assert_eq!(
        blocks.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([0, 18, 31, 39])
    );
    assert_eq!(blocks.len(), 4, "each physical block has one region owner");
    for bci in [
        0, 1, 2, 5, 6, 9, 10, 11, 12, 15, 18, 19, 20, 23, 24, 25, 28, 31, 32, 33, 34, 37, 38, 39,
        40, 43,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} has no source origin"
        );
    }
}

/// The Test11 `test(List)` layout — `try { call1(); } finally { for (item : list) call2(item); }`
/// — recovers as one `try/finally`. Both physical cleanups stay in the source map, and the
/// rendered finally contains the per-item call once.
#[test]
fn fixed_test11_recovers_one_finally_with_every_origin() {
    let recover_test11 = |budget| {
        recover_method(
            HANDLER_LOOP_TEST11,
            "test",
            "(Ljava/util/List;)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally11$TestCls",
            0x0001,
            budget,
        )
    };
    let report = recover_test11(None);
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert_ne!(report.quality, Quality::Fallback, "{}", report.text);
    assert!(report.text.contains("finally {"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("call1(").count(), 1, "{}", report.text);
    assert_eq!(report.text.matches("call2(").count(), 1, "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    let loops = report.text.matches("for (").count() + report.text.matches("while (").count();
    assert_eq!(loops, 1, "{}", report.text);
    for bci in [
        0, 1, 4, 5, 10, 11, 12, 17, 20, 21, 26, 27, 28, 29, 32, 35, 38, 40, 41, 46, 48, 50, 55, 58,
        60, 65, 67, 68, 70, 73, 76, 78, 79,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} has no source origin\n{}",
            report.text
        );
    }
    let mut tiny = limits();
    tiny.analysis_steps = 1;
    let stopped = recover_test11(Some(Budget::new(tiny)));
    assert!(stopped.stop().is_some());
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover_test11(Some(Budget::with_cancellation_token(limits(), token)));
    assert!(cancelled.stop().is_some());
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
}

#[test]
fn verifier_valid_test11_neighbors_never_gain_a_finally_certificate() {
    for (name, class, owner) in HANDLER_LOOP_TEST11_NEIGHBORS {
        let report = recover_method(class, "test", "(Ljava/util/List;)V", owner, 0x0001, None);
        assert!(
            !report.text.contains("finally {"),
            "{name}: {}",
            report.text
        );
        assert!(report.text.contains("@bytecode"), "{name}: {}", report.text);
        if name == "handler-second-entry" {
            assert!(report.fallbacks.contains(&"jre_region_irreducible"));
        }
    }
}

#[test]
fn empty_catch_test16_has_one_finally_and_two_real_rows() {
    let recover = |class, budget| {
        recover_method(
            class,
            "test",
            "()V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally16$TestCls",
            0x0001,
            budget,
        )
    };
    let report = recover(EMPTY_CATCH_TEST16, None);
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("doFinally();").count(),
        1,
        "{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("catch (java.lang.Exception arg1) {\n    }"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    let blocks: Vec<_> = report
        .regions
        .iter()
        .flat_map(|region| &region.blocks)
        .copied()
        .collect();
    assert_eq!(
        blocks.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([0, 9, 16, 22])
    );
    assert_eq!(blocks.len(), 4);
    for bci in [0, 3, 6, 9, 10, 13, 16, 17, 20, 21, 22] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "missing BCI {bci}"
        );
    }
    for neighbor in EMPTY_CATCH_TEST16_NEIGHBORS {
        let refused = recover(neighbor, None);
        assert!(!refused.text.contains("finally {"), "{}", refused.text);
        assert!(refused.text.contains("@bytecode"), "{}", refused.text);
    }
    let mut tiny = limits();
    tiny.ir_items = 1;
    let stopped = recover(EMPTY_CATCH_TEST16, Some(Budget::new(tiny)));
    assert!(stopped.stop().is_some());
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    let full = recover(EMPTY_CATCH_TEST16, Some(Budget::new(limits())));
    let ExecutionReport::Complete { usage } = full.execution else {
        panic!("complete run")
    };
    let mut late = limits();
    late.analysis_steps = usage.analysis_steps - 1;
    let stopped = recover(EMPTY_CATCH_TEST16, Some(Budget::new(late)));
    assert!(matches!(
        stopped.stop(),
        Some(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
            ..
        })
    ));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    let mut output = limits();
    output.output_bytes = 1;
    let stopped = recover(EMPTY_CATCH_TEST16, Some(Budget::new(output)));
    assert!(matches!(
        stopped.stop(),
        Some(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::OutputBytes,
            ..
        })
    ));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover(
        EMPTY_CATCH_TEST16,
        Some(Budget::with_cancellation_token(limits(), token)),
    );
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
}

#[test]
fn two_catch_test17_has_one_finally_and_all_physical_origins() {
    let recover = |class, budget| {
        recover_method(
            class,
            "test",
            "()I",
            "jadx/tests/integration/trycatch/TestTryCatchFinally17$TestCls",
            0x0001,
            budget,
        )
    };
    let report = recover(TWO_CATCH_TEST17, None);
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("doFinally();").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(report.text.matches("catch (").count(), 2, "{}", report.text);
    assert!(report.text.contains("return 1;"), "{}", report.text);
    assert!(report.text.contains("return 0;"), "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    let blocks: Vec<_> = report
        .regions
        .iter()
        .flat_map(|region| &region.blocks)
        .copied()
        .collect();
    assert_eq!(
        blocks.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([0, 9, 16, 24, 30])
    );
    assert_eq!(blocks.len(), 5);
    for bci in [
        0, 3, 6, 9, 10, 13, 16, 17, 18, 19, 22, 23, 24, 25, 28, 29, 30, 31,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "missing BCI {bci}"
        );
    }
    for neighbor in TWO_CATCH_TEST17_NEIGHBORS {
        let refused = recover(neighbor, None);
        assert!(!refused.text.contains("finally {"), "{}", refused.text);
        assert!(refused.text.contains("@bytecode"), "{}", refused.text);
    }
    let full = recover(TWO_CATCH_TEST17, Some(Budget::new(limits())));
    let ExecutionReport::Complete { usage } = full.execution else {
        panic!("complete run")
    };
    let mut late = limits();
    late.analysis_steps = usage.analysis_steps - 1;
    let stopped = recover(TWO_CATCH_TEST17, Some(Budget::new(late)));
    assert!(stopped.stop().is_some());
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    let mut output = limits();
    output.output_bytes = 1;
    let stopped = recover(TWO_CATCH_TEST17, Some(Budget::new(output)));
    assert!(stopped.stop().is_some());
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover(
        TWO_CATCH_TEST17,
        Some(Budget::with_cancellation_token(limits(), token)),
    );
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
}

#[test]
fn nested_test3_has_one_finally_and_complete_physical_ownership() {
    let report = recover_method(
        NESTED_TEST_CLS,
        "test3",
        "(I)V",
        "jadx/tests/integration/trycatch/TestTryCatchFinally12$TestCls",
        0x0001,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert_eq!(
        report.text.matches("this.sb.append(\"-finally\")").count(),
        1,
        "{}",
        report.text
    );
    assert!(report.text.contains("finally {"), "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    let blocks: Vec<_> = report
        .regions
        .iter()
        .flat_map(|region| &region.blocks)
        .copied()
        .collect();
    assert_eq!(
        blocks.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([0, 18, 42, 55])
    );
    assert_eq!(blocks.len(), 4);
    for bci in [
        0, 1, 2, 5, 6, 9, 11, 14, 15, 18, 19, 20, 23, 25, 28, 29, 30, 33, 35, 38, 39, 42, 43, 44,
        47, 49, 52, 53, 54, 55,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} has no origin"
        );
    }
}

#[test]
fn nested_test1_and_test2_have_one_outer_finally_and_complete_ownership() {
    for (name, expected_blocks, bcis) in [
        (
            "test1",
            &[0, 8, 19, 42, 55][..],
            &[
                0, 1, 2, 5, 8, 9, 10, 13, 15, 18, 19, 20, 23, 25, 28, 29, 30, 33, 35, 38, 39, 42,
                43, 44, 47, 49, 52, 53, 54, 55,
            ][..],
        ),
        (
            "test2",
            &[0, 8, 19, 32][..],
            &[
                0, 1, 2, 5, 8, 9, 10, 13, 15, 18, 19, 20, 23, 25, 28, 29, 32, 33, 34, 37, 39, 42,
                43, 44, 45,
            ][..],
        ),
    ] {
        let report = recover_method(
            NESTED_TEST_CLS,
            name,
            "(I)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally12$TestCls",
            0x0001,
            None,
        );
        assert!(
            report.produced(),
            "{name}: {:?}\n{}",
            report.outcome,
            report.text
        );
        assert_eq!(
            report.text.matches("finally {").count(),
            1,
            "{name}: {}",
            report.text
        );
        assert_eq!(
            report.text.matches("this.sb.append(\"-finally\")").count(),
            1,
            "{name}: {}",
            report.text
        );
        assert!(
            report.text.contains("NullPointerException"),
            "{name}: {}",
            report.text
        );
        assert!(
            !report.text.contains("@bytecode"),
            "{name}: {}",
            report.text
        );
        let blocks: Vec<_> = report
            .regions
            .iter()
            .flat_map(|region| &region.blocks)
            .copied()
            .collect();
        assert_eq!(blocks, expected_blocks, "{name}: {}", report.text);
        for &bci in bcis {
            assert!(
                !report.source_map.of_bci(bci).is_empty(),
                "{name}: BCI {bci} has no origin"
            );
        }
    }
}

#[test]
fn nested_test3_equal_other_string_is_still_one_finally() {
    let report = recover_method(
        NESTED_OTHER_CONSTANT,
        "test3",
        "(I)V",
        "jadx/tests/integration/trycatch/TestTryCatchFinally12$TestCls",
        0x0001,
        None,
    );
    assert!(report.text.contains("finally {"), "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(report.text.matches("this.sb.append(\"-catch\")").count(), 2);
}

#[test]
fn nested_test3_verifier_valid_near_misses_refuse_shared_finally() {
    for class in NESTED_TEST3_NEGATIVES {
        let report = recover_method(
            class,
            "test3",
            "(I)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally12$TestCls",
            0x0001,
            None,
        );
        assert!(!report.text.contains("finally {"), "{}", report.text);
        assert!(report.text.contains("@bytecode"), "{}", report.text);
    }
}

#[test]
fn nested_test1_and_test2_verifier_valid_near_misses_refuse_outer_finally() {
    for (method, class) in NESTED_TEST12_NEGATIVES {
        let report = recover_method(
            class,
            method,
            "(I)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally12$TestCls",
            0x0001,
            None,
        );
        assert!(
            !report.text.contains("finally {"),
            "{method}: {}",
            report.text
        );
        assert!(
            report.text.contains("@bytecode"),
            "{method}: {}",
            report.text
        );
    }
}

#[test]
fn nested_test1_and_test2_stop_discards_text_and_source_map() {
    for method in ["test1", "test2"] {
        let recover = |budget| {
            recover_method(
                NESTED_TEST_CLS,
                method,
                "(I)V",
                "jadx/tests/integration/trycatch/TestTryCatchFinally12$TestCls",
                0x0001,
                Some(budget),
            )
        };
        let mut tiny = limits();
        tiny.ir_items = 1;
        let stopped = recover(Budget::new(tiny));
        assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
        assert!(matches!(stopped.stop(), Some(StopReason::Budget { .. })));
        let token = CancellationToken::new();
        token.cancel();
        let cancelled = recover(Budget::with_cancellation_token(limits(), token));
        assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
        assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
    }
}

#[test]
fn nested_test3_stop_discards_text_and_source_map() {
    let recover = |budget| {
        recover_method(
            NESTED_TEST_CLS,
            "test3",
            "(I)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally12$TestCls",
            0x0001,
            Some(budget),
        )
    };
    let mut tiny = limits();
    tiny.ir_items = 1;
    let stopped = recover(Budget::new(tiny));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    assert!(matches!(stopped.stop(), Some(StopReason::Budget { .. })));
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover(Budget::with_cancellation_token(limits(), token));
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
}

#[test]
fn verifier_valid_boundary_variants_do_not_publish_a_partial_finally() {
    for class in NEGATIVES {
        let report = recover_test(class, None);
        assert!(!report.text.contains("finally {"), "{}", report.text);
        assert!(
            report.text.contains("BCI 31") && report.text.contains("@bytecode"),
            "{}",
            report.text
        );
    }
}

#[test]
fn shared_join_stop_discards_text_and_source_map() {
    let mut tiny = limits();
    tiny.ir_items = 1;
    let stopped = recover_test(FIXTURE, Some(Budget::new(tiny)));
    assert!(stopped.text.is_empty() && stopped.source_map.is_empty());
    assert!(matches!(
        stopped.stop(),
        Some(StopReason::Budget {
            dimension: jarde_reader::budget::BudgetDimension::IrItems,
            ..
        })
    ));
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = recover_test(
        FIXTURE,
        Some(Budget::with_cancellation_token(limits(), token)),
    );
    assert!(cancelled.text.is_empty() && cancelled.source_map.is_empty());
    assert!(cancelled.stop().is_some_and(StopReason::is_cancelled));
}

#[test]
fn segmented_test13_has_one_owner_and_all_physical_origins() {
    for class in [SEGMENTED_TEST13_FIXED, SEGMENTED_TEST13_ACCEPTANCE] {
        let report = recover_method(
            class,
            "test",
            "(I)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally13$TestCls",
            0x0001,
            None,
        );
        assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
        assert_eq!(
            report.text.matches("finally {").count(),
            1,
            "{}",
            report.text
        );
        assert_eq!(
            report.text.matches("this.doSomething4();").count(),
            1,
            "{}",
            report.text
        );
        assert!(
            report.text.contains("== -12) {\n            return;"),
            "{}",
            report.text
        );
        assert!(
            report.text.contains("catch (java.lang.Exception"),
            "{}",
            report.text
        );
        assert!(!report.text.contains("@bytecode"), "{}", report.text);
        let blocks: Vec<_> = report
            .regions
            .iter()
            .flat_map(|region| &region.blocks)
            .copied()
            .collect();
        assert_eq!(
            blocks.len(),
            blocks.iter().copied().collect::<BTreeSet<_>>().len()
        );
        assert_eq!(
            blocks.iter().copied().collect::<BTreeSet<_>>(),
            BTreeSet::from([0, 10, 15, 21, 28, 33, 37, 44, 56, 63]),
            "{}",
            report.text,
        );
        for bci in [
            0, 1, 4, 5, 7, 10, 11, 14, 15, 16, 18, 21, 22, 25, 28, 29, 30, 33, 34, 37, 38, 41, 44,
            45, 46, 49, 50, 53, 56, 57, 58, 61, 62, 63,
        ] {
            assert!(
                !report.source_map.of_bci(bci).is_empty(),
                "BCI {bci}: {}",
                report.text
            );
        }
    }
}

#[test]
fn segmented_test13_neighbors_and_stops_publish_no_partial_finally() {
    for class in SEGMENTED_TEST13_NEGATIVES {
        let report = recover_method(
            class,
            "test",
            "(I)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally13$TestCls",
            0x0001,
            None,
        );
        assert!(!report.text.contains("finally {"), "{}", report.text);
    }
    for budget in [
        {
            let mut tiny = limits();
            tiny.ir_items = 1;
            Budget::new(tiny)
        },
        {
            let mut tiny = limits();
            tiny.output_bytes = 1;
            Budget::new(tiny)
        },
        {
            let token = CancellationToken::new();
            token.cancel();
            Budget::with_cancellation_token(limits(), token)
        },
    ] {
        let report = recover_method(
            SEGMENTED_TEST13_ACCEPTANCE,
            "test",
            "(I)V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally13$TestCls",
            0x0001,
            Some(budget),
        );
        assert!(report.text.is_empty() && report.source_map.is_empty());
        assert!(report.stop().is_some());
    }
}

#[test]
fn concat_saved_return_has_one_finally_and_complete_physical_origins() {
    let report = recover_method(
        CONCAT_SAVED,
        "handled",
        "(Z)Ljava/lang/String;",
        "FinallyOnce",
        0x0009,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("return \"caught:\"").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("cleanupCount =").count(),
        2,
        "{}",
        report.text
    );
    assert!(
        report.text.contains("return \"normal\";"),
        "{}",
        report.text
    );
    let blocks: Vec<_> = report
        .regions
        .iter()
        .flat_map(|region| &region.blocks)
        .copied()
        .collect();
    assert_eq!(blocks.len(), blocks.iter().collect::<BTreeSet<_>>().len());
    for bci in [
        0, 1, 4, 5, 8, 11, 12, 14, 17, 18, 20, 21, 24, 25, 26, 29, 30, 31, 32, 35, 36, 39, 41, 44,
        45, 48, 51, 54, 55, 58, 59, 60, 63, 64, 65, 66, 69, 70, 71, 74, 75,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} has no origin"
        );
    }
}

#[test]
fn concat_saved_return_neighbors_and_stops_refuse_atomically() {
    for class in CONCAT_SAVED_NEGATIVES {
        let report = recover_method(
            class,
            "handled",
            "(Z)Ljava/lang/String;",
            "FinallyOnce",
            0x0009,
            None,
        );
        assert!(!report.text.contains("finally {"), "{}", report.text);
        assert!(report.text.contains("@bytecode"), "{}", report.text);
    }
    for budget in [
        {
            let mut tiny = limits();
            tiny.ir_items = 1;
            Budget::new(tiny)
        },
        {
            let mut tiny = limits();
            tiny.output_bytes = 1;
            Budget::new(tiny)
        },
        {
            let token = CancellationToken::new();
            token.cancel();
            Budget::with_cancellation_token(limits(), token)
        },
    ] {
        let report = recover_method(
            CONCAT_SAVED,
            "handled",
            "(Z)Ljava/lang/String;",
            "FinallyOnce",
            0x0009,
            Some(budget),
        );
        assert!(report.text.is_empty() && report.source_map.is_empty());
        assert!(report.stop().is_some());
    }
}

#[test]
fn conditional_test14_has_two_bounded_if_regions_and_all_origins() {
    let report = recover_method(
        CONDITIONAL_TEST14,
        "test",
        "()V",
        "jadx/tests/integration/trycatch/TestTryCatchFinally14$TestCls",
        0x0001,
        None,
    );
    assert!(report.produced(), "{:?}\n{}", report.outcome, report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("this.t != null").count(),
        2,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("this.t.doSomething();").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches("this.t.doFinally();").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(report.regions.len(), 1);
    assert_eq!(report.regions[0].blocks, [0, 7, 14, 21, 31, 39, 46, 48]);
    for bci in [
        0, 1, 4, 7, 8, 11, 14, 15, 18, 21, 22, 25, 28, 31, 32, 33, 36, 39, 40, 43, 46, 47, 48,
    ] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} has no origin"
        );
    }
    let minimal = recover_method(
        CONDITIONAL_TEST14_MINIMAL,
        "test",
        "()V",
        "jadx/tests/integration/trycatch/TestTryCatchFinally14$TestCls",
        0x0001,
        None,
    );
    assert_eq!(minimal.text, report.text);
}

#[test]
fn conditional_test14_neighbors_and_stops_refuse_atomically() {
    for class in CONDITIONAL_TEST14_NEGATIVES {
        let report = recover_method(
            class,
            "test",
            "()V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally14$TestCls",
            0x0001,
            None,
        );
        assert!(!report.text.contains("finally {"), "{}", report.text);
        assert!(report.text.contains("@bytecode"), "{}", report.text);
    }
    for budget in [
        {
            let mut tiny = limits();
            tiny.ir_items = 1;
            Budget::new(tiny)
        },
        {
            let mut tiny = limits();
            tiny.output_bytes = 1;
            Budget::new(tiny)
        },
        {
            let token = CancellationToken::new();
            token.cancel();
            Budget::with_cancellation_token(limits(), token)
        },
    ] {
        let report = recover_method(
            CONDITIONAL_TEST14,
            "test",
            "()V",
            "jadx/tests/integration/trycatch/TestTryCatchFinally14$TestCls",
            0x0001,
            Some(budget),
        );
        assert!(report.text.is_empty() && report.source_map.is_empty());
        assert!(report.stop().is_some());
    }
}
