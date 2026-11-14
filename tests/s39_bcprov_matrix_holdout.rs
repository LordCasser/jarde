//! S3a-4.8 acceptance gate, third step: the structural-diversity matrix and the
//! independent holdout, both carried through the public [`Engine::class_source`] entry and the
//! installed JDK (`design.md` D9 "验收分成三层" item 2 and D12 "恢复主线分成可交付的两个早期
//! 里程碑"). The s38 probe (`tests/s38_bcprov_family_probe.rs`) froze the quality distribution
//! over 59 classes / 610 methods under the family-level environment; this probe turns that
//! quality data into a **recompile-and-run comparison**:
//!
//! * every candidate's recovered text is compiled **as-is** (`javac --release 8 -g:none
//!   -Xlint:-options`) — a member that is quoted bytecode (`// @bytecode ...`) or spells the
//!   refused-body statement (`jarde_refused_body();`) makes the text uncompilable, and the cell
//!   is recorded as `compile-failed-honest-degraded`, never as a pass (D9: methods without an
//!   oracle may only count as recovered/compiled, never as behaviorally equal);
//! * a compiled implementation class is run next to the **original class**: the recompiled class
//!   is placed first on the classpath so it shadows the jar entry, a driver in the class's own
//!   package prints deterministic values, and the two outputs must be equal with the class's
//!   code source proving which copy ran (D12: the complete generated class is recompiled as-is
//!   and run isolated — dependencies stay original, that scope is recorded, and the code-source
//!   line prevents a silent fall-back to the original class).
//!
//! # The matrix and the holdout
//!
//! Three structural-diversity families from the s38 denominator are compiled two ways each —
//! **per-class** (one javac transaction per class) and **family-set** (all family sources in one
//! javac transaction):
//!
//! * family A — the generic-container interface family (`util/Store`, `util/Selector`,
//!   `util/Iterable`, `util/StringList`, `jcajce/PKIXCertStore`, `jcajce/PKIXCRLStore`):
//!   signature-projected headers and no-body abstract members, the cells expected to compile;
//! * family B — the numeric/array implementation family (`math/ec/LongArray`, `util/Pack`,
//!   `util/Arrays`; bcprov 1.52 has no `math/ec/IntArray`, which the jar-entry check pins):
//!   method-dense bodies where the honest degradation cells are expected;
//! * family C — the reference-merge family (`asn1/ASN1Boolean`, `asn1/ASN1Integer`,
//!   `math/ec/ECPoint`), the S2/A2.3 reference-merge axis (`design.md` 引用合流): the classes
//!   whose structured members carry reference-type ternary merges (`? TRUE : FALSE`,
//!   `? Arrays.clone(arg1) : arg1`, `? this : …createRawPoint`). The merges themselves are
//!   structured Java and pinned below; each class also carries members no rule proved, so every
//!   whole-class compile cell is an honest degradation, never counted as a pass — the
//!   compile-and-behave positive for this family is the S2a fixture suite
//!   (`tests/s2a_reference_constraints.rs`, the null-phi / differing-references merge
//!   declarations) under the accepted A2.5 scope.
//!
//! The **independent holdout** is chosen from the whole 59-class s38 denominator — the set this
//! probe's development families were picked from and that no tuning of this probe used — by the
//! deterministic rule: sort all 59 internal names ascending byte-lexicographically and take the
//! last 8. The rule is computed in-test and pinned, and the holdout rows are reported only in
//! their own partition (compile comparison per class, behavior comparison where an executable
//! entry exists) — never merged into the development-family numbers.
//!
//! # Classpath choice
//!
//! The compile cells use the **bcprov original jar as classpath** (not an empty classpath): the
//! recovered texts reference sibling bcprov classes (`PKIXCertStore` extends
//! `org.bouncycastle.util.Store`, `Strings.newList()` constructs `Strings$StringListImpl`), so an
//! empty classpath would measure missing dependencies rather than the recovered text. The jar is
//! read-only; dependencies stay original for both the compile and the run cells.
//!
//! # Source and portability of the jar
//!
//! The bcprov jar is an **external, read-only** file of the local workspace, not a repository
//! fixture (2.9 MB — deliberately not vendored here). The location is the same constant the s38
//! probe pins and can be overridden with `JARDE_S39_BCPROV_JAR`.
//!
//! Run with:
//!
//! ```text
//! cargo test -p jarde --test s39_bcprov_matrix_holdout -- --ignored
//! ```
//!
//! Setting `JARDE_S39_MATRIX_OUTPUT=<file>` additionally writes the whole matrix — selection,
//! compile cells (exit code, first error line, status), and behavior rows — as one JSON
//! document (the s38 `JARDE_S38_PROBE_OUTPUT` convention). Determinism is not asserted in-test;
//! it is the convention of running the probe twice and comparing the two JSON documents byte
//! for byte (the javac diagnostics are pinned to English via `-J-Duser.language=en`, and the
//! code-source paths are replaced by provenance booleans, so nothing machine-specific enters
//! the document).

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the external read-only bcprov jar lives on the probe machine (source of the candidate
/// classes; see the module header). Overridable with `JARDE_S39_BCPROV_JAR`.
const BCPROV_JAR: &str = "/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar";

/// The s38 candidate table, verbatim (family order fixed): the denominator universe the holdout
/// is drawn from. Names were verified against the jar's entries in s38 and are re-verified here
/// before the holdout rule is applied to them.
const CONTINUITY_FAMILY: &[&str] = &[
    "org/bouncycastle/jcajce/PKIXCertStore",
    "org/bouncycastle/jcajce/PKIXCertStoreSelector",
    "org/bouncycastle/jcajce/PKIXCertStoreSelector$1",
    "org/bouncycastle/jcajce/PKIXCertStoreSelector$Builder",
    "org/bouncycastle/jcajce/PKIXCRLStore",
    "org/bouncycastle/jcajce/PKIXCRLStoreSelector",
    "org/bouncycastle/jcajce/PKIXCRLStoreSelector$1",
    "org/bouncycastle/jcajce/PKIXCRLStoreSelector$Builder",
    "org/bouncycastle/jce/provider/PKIXNameConstraintValidator",
    "org/bouncycastle/jce/provider/PKIXNameConstraintValidatorException",
    "org/bouncycastle/math/ec/LongArray",
];

const GENERIC_CONTAINER_FAMILY: &[&str] = &[
    "org/bouncycastle/util/Store",
    "org/bouncycastle/util/Selector",
    "org/bouncycastle/util/Iterable",
    "org/bouncycastle/util/CollectionStore",
    "org/bouncycastle/util/StringList",
    "org/bouncycastle/util/StreamParser",
    "org/bouncycastle/util/Memoable",
    "org/bouncycastle/util/Encodable",
];

const UTIL_STATIC_FAMILY: &[&str] = &[
    "org/bouncycastle/util/Arrays",
    "org/bouncycastle/util/Arrays$Iterator",
    "org/bouncycastle/util/Strings",
    "org/bouncycastle/util/Strings$StringListImpl",
    "org/bouncycastle/util/Pack",
    "org/bouncycastle/util/BigIntegers",
    "org/bouncycastle/util/IPAddress",
];

const MATH_REGION_FAMILY: &[&str] = &[
    "org/bouncycastle/math/ec/SimpleBigDecimal",
    "org/bouncycastle/math/ec/Tnaf",
    "org/bouncycastle/math/ec/WNafUtil",
    "org/bouncycastle/math/ec/ECPoint",
    "org/bouncycastle/math/ec/ECCurve",
    "org/bouncycastle/math/ec/ECFieldElement",
    "org/bouncycastle/math/ec/AbstractECMultiplier",
    "org/bouncycastle/math/ec/ECMultiplier",
    "org/bouncycastle/math/ec/ECConstants",
    "org/bouncycastle/math/ec/PreCompInfo",
];

const ASN1_BASE_FAMILY: &[&str] = &[
    "org/bouncycastle/asn1/ASN1Object",
    "org/bouncycastle/asn1/ASN1EncodableVector",
    "org/bouncycastle/asn1/ASN1Integer",
    "org/bouncycastle/asn1/ASN1Boolean",
    "org/bouncycastle/asn1/ASN1Null",
    "org/bouncycastle/asn1/ASN1Sequence",
    "org/bouncycastle/asn1/ASN1ObjectIdentifier",
    "org/bouncycastle/asn1/OIDTokenizer",
    "org/bouncycastle/asn1/ASN1TaggedObject",
    "org/bouncycastle/asn1/ASN1InputStream",
    "org/bouncycastle/asn1/DERIA5String",
    "org/bouncycastle/asn1/DERBoolean",
    "org/bouncycastle/asn1/DERInteger",
    "org/bouncycastle/asn1/DERSequence",
];

const EXCEPTION_FAMILY: &[&str] = &[
    "org/bouncycastle/util/MemoableResetException",
    "org/bouncycastle/util/StoreException",
    "org/bouncycastle/util/StreamParsingException",
    "org/bouncycastle/util/io/StreamOverflowException",
    "org/bouncycastle/util/encoders/DecoderException",
    "org/bouncycastle/util/encoders/EncoderException",
    "org/bouncycastle/asn1/ASN1Exception",
    "org/bouncycastle/asn1/ASN1ParsingException",
    "org/bouncycastle/util/test/TestFailedException",
];

/// The whole s38 denominator universe the holdout rule sorts (11 + 8 + 7 + 10 + 14 + 9 = 59).
fn denominator_universe() -> Vec<&'static str> {
    [
        CONTINUITY_FAMILY,
        GENERIC_CONTAINER_FAMILY,
        UTIL_STATIC_FAMILY,
        MATH_REGION_FAMILY,
        ASN1_BASE_FAMILY,
        EXCEPTION_FAMILY,
    ]
    .iter()
    .flat_map(|family| family.iter().copied())
    .collect()
}

/// Family A — the generic-container interface family: signature-projected headers and no-body
/// abstract members, the structural cells expected to compile.
const FAMILY_A: &[&str] = &[
    "org/bouncycastle/util/Store",
    "org/bouncycastle/util/Selector",
    "org/bouncycastle/util/Iterable",
    "org/bouncycastle/util/StringList",
    "org/bouncycastle/jcajce/PKIXCertStore",
    "org/bouncycastle/jcajce/PKIXCRLStore",
];

/// Family B — the numeric/array implementation family: method-dense bodies, where the honest
/// degradation cells are expected. bcprov 1.52 has no `math/ec/IntArray`; `Pack`'s static
/// int/long bit ops carry that dimension beside `LongArray` (the s38 recording, re-pinned by the
/// jar-entry check below).
const FAMILY_B: &[&str] = &[
    "org/bouncycastle/math/ec/LongArray",
    "org/bouncycastle/util/Pack",
    "org/bouncycastle/util/Arrays",
];

/// Family C — the reference-merge family: the classes whose structured members carry
/// reference-type ternary merges, the S2/A2.3 引用合流 axis (see the module header). The merge
/// presentations are pinned exactly below; the whole-class compile cells stay honest degradations
/// because each class also carries members no rule proved.
const FAMILY_C: &[&str] = &[
    "org/bouncycastle/asn1/ASN1Boolean",
    "org/bouncycastle/asn1/ASN1Integer",
    "org/bouncycastle/math/ec/ECPoint",
];

/// The platform headers the probe provides, exactly the frozen Java 8 headers the engine suites
/// pin (`tests/s38_bcprov_family_probe.rs` uses the same table).
const PLATFORM_CLASSES: &[(&[u8], &[u8])] = &[
    (
        b"java/io/Serializable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/io/Serializable.class"
        ),
    ),
    (
        b"java/lang/CharSequence.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/CharSequence.class"
        ),
    ),
    (
        b"java/lang/Cloneable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Cloneable.class"
        ),
    ),
    (
        b"java/lang/Comparable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Comparable.class"
        ),
    ),
    (
        b"java/lang/Iterable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Iterable.class"
        ),
    ),
    (
        b"java/lang/Object.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Object.class"
        ),
    ),
    (
        b"java/lang/String.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/String.class"
        ),
    ),
    (
        b"java/util/AbstractCollection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractCollection.class"
        ),
    ),
    (
        b"java/util/AbstractList.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractList.class"
        ),
    ),
    (
        b"java/util/ArrayList.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/ArrayList.class"
        ),
    ),
    (
        b"java/util/Collection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/Collection.class"
        ),
    ),
    (
        b"java/util/List.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/List.class"
        ),
    ),
    (
        b"java/util/RandomAccess.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/RandomAccess.class"
        ),
    ),
];

// ---------------------------------------------------------------------------------------------
// The recorded matrix data
// ---------------------------------------------------------------------------------------------

/// The javac command every compile cell runs (English diagnostics so the recorded first error
/// line is machine-independent; the recovered text is compiled as-is, no extra switches).
const JAVAC_FLAGS: &[&str] = &[
    "-J-Duser.language=en",
    "-J-Duser.country=US",
    "--release",
    "8",
    "-g:none",
    "-Xlint:-options",
];

#[derive(Debug, serde::Serialize)]
struct CompileCell {
    /// The class the cell compiles, as its internal binary name — or `<family A set>` /
    /// `<family B set>` for the one-transaction family cells.
    cell: String,
    /// `solo` (one javac transaction per class) or `family-set` (all family sources in one
    /// transaction).
    mode: &'static str,
    javac_exit: i32,
    /// The first `error:` line of javac's diagnostics, when the compile failed, with the
    /// offending source line beside it — for the refused-body cells that line is the engine's
    /// own `jarde_refused_body();` statement.
    first_error: Option<String>,
    first_error_code_line: Option<String>,
    /// `compilable` or `compile-failed-honest-degraded` — there is no third state, and a
    /// degraded cell never counts as a pass.
    status: &'static str,
}

#[derive(Debug, serde::Serialize)]
struct FamilyMatrix {
    family: &'static str,
    classes: Vec<&'static str>,
    solo: Vec<CompileCell>,
    family_set: CompileCell,
}

#[derive(Debug, serde::Serialize)]
struct BehaviorRow {
    class: &'static str,
    /// `development` (the three matrix families) or `holdout` — the partitions are never merged.
    partition: &'static str,
    /// The driver that exercised the class, as its binary name; `None` for a blocked row.
    driver: Option<&'static str>,
    /// `output-match`, or `blocked:<reason>` — an interface has no behavior to compare, and a
    /// class whose recovered text does not compile cannot run at all.
    status: &'static str,
    /// The driver's output lines after the code-source line, original run vs recompiled run.
    original_output: Option<String>,
    recovered_output: Option<String>,
    /// Provenance: the original run's class loaded from the bcprov jar, the recompiled run's
    /// class loaded from the probe's own output directory (no silent fall-back).
    original_loaded_from_jar: Option<bool>,
    recovered_loaded_from_recompile: Option<bool>,
}

#[derive(Debug, serde::Serialize)]
struct RecoveryRow {
    class: &'static str,
    /// `performed`, `ambiguous`, `incomplete` or `error` — the public entry's own outcome.
    request: &'static str,
    detail: Option<String>,
}

#[derive(Debug, serde::Serialize)]
struct S39Output {
    javac_flags: &'static [&'static str],
    classpath: ClasspathChoice,
    selection: Selection,
    recovery: Vec<RecoveryRow>,
    families: Vec<FamilyMatrix>,
    holdout_solo: Vec<CompileCell>,
    behavior: Vec<BehaviorRow>,
}

#[derive(Debug, serde::Serialize)]
struct ClasspathChoice {
    choice: &'static str,
    reason: &'static str,
}

#[derive(Debug, serde::Serialize)]
struct Selection {
    /// The deterministic holdout rule, stated as recorded data.
    rule: &'static str,
    universe_size: usize,
    holdout: Vec<&'static str>,
}

/// The holdout: all 59 s38 candidate internal names sorted ascending byte-lexicographically,
/// tail 8. Computed here so the rule stays executable, and pinned against the expected names so
/// a table drift cannot move the holdout silently.
fn holdout_tail8(universe: &[&'static str]) -> Vec<&'static str> {
    let mut sorted: Vec<&'static str> = universe.to_vec();
    sorted.sort_unstable();
    assert_eq!(
        sorted.len(),
        59,
        "the denominator universe is the s38 table"
    );
    sorted[sorted.len() - 8..].to_vec()
}

fn simple_name(internal: &str) -> String {
    internal
        .rsplit('/')
        .next()
        .expect("a non-empty name")
        .to_owned()
}

// ---------------------------------------------------------------------------------------------
// The JDK protocol: compile cells and the isolated behavior comparison
// ---------------------------------------------------------------------------------------------

/// One scratch directory tree, removed when the probe ends (the
/// `tests/parameterized_interface_headers.rs` convention).
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("jarde-s39-matrix-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create the probe scratch directory");
        Self(path)
    }

    fn child(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(&path).expect("create a probe case directory");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compiles the given sources in **one javac transaction** into `out_dir`, with the bcprov jar
/// as classpath (the module header records the choice). The javac working directory is the
/// sources' own directory and the sources are named relative to it, so the recorded diagnostics
/// name the source files without machine-specific paths. Returns the cell: exit code, the
/// first `error:` line of the diagnostics with the offending source line beside it, and the
/// honest status.
fn compile_cell(
    cell: &str,
    mode: &'static str,
    sources: &[PathBuf],
    out_dir: &Path,
    jar: &Path,
) -> CompileCell {
    let source_dir = sources
        .first()
        .and_then(|source| source.parent())
        .expect("the cell's sources live in a directory")
        .to_path_buf();
    let mut command = Command::new("javac");
    command
        .args(JAVAC_FLAGS)
        .current_dir(&source_dir)
        .arg("-classpath")
        .arg(jar)
        .arg("-d")
        .arg(out_dir);
    for source in sources {
        command.arg(source.file_name().expect("a plain source file name"));
    }
    let compiled = command
        .output()
        .expect("JDK javac is available (see the module header)");
    let exit = compiled.status.code().unwrap_or(-1);
    let diagnostics = String::from_utf8_lossy(&compiled.stderr).into_owned();
    let stderr: Vec<&str> = diagnostics.lines().collect();
    let first_error = stderr.iter().position(|line| line.contains("error: "));
    let (first_error, first_error_code_line) = match first_error {
        Some(at) => (
            Some(stderr[at].to_owned()),
            stderr.get(at + 1).map(|line| line.trim().to_owned()),
        ),
        None => (None, None),
    };
    let status = if exit == 0 {
        "compilable"
    } else {
        "compile-failed-honest-degraded"
    };
    CompileCell {
        cell: cell.to_owned(),
        mode,
        javac_exit: exit,
        first_error,
        first_error_code_line,
        status,
    }
}

/// Compiles `driver_source` (a `package`-qualified public class with a `main`) against the
/// bcprov jar — the original class is the API contract both runs link against.
fn compile_driver(driver_dir: &Path, driver_source: &str, jar: &Path) {
    let source_path = driver_dir.join(driver_source_name(driver_source));
    std::fs::write(&source_path, driver_source).expect("write the driver source");
    let mut command = Command::new("javac");
    command
        .args(JAVAC_FLAGS)
        .arg("-classpath")
        .arg(jar)
        .arg("-d")
        .arg(driver_dir)
        .arg(&source_path);
    let compiled = command
        .output()
        .expect("JDK javac is available (see the module header)");
    assert!(
        compiled.status.success(),
        "the probe driver must compile against the original API:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
}

fn driver_source_name(driver_source: &str) -> String {
    let class = driver_source
        .lines()
        .find_map(|line| line.strip_prefix("public class "))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the driver declares one public class");
    format!("{class}.java")
}

fn driver_main_name(driver_source: &str) -> String {
    let package = driver_source
        .lines()
        .find_map(|line| line.strip_prefix("package "))
        .and_then(|rest| rest.strip_suffix(';'))
        .expect("the driver declares its package");
    let class = driver_source
        .lines()
        .find_map(|line| line.strip_prefix("public class "))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the driver declares one public class");
    format!("{package}.{class}")
}

/// The code-source location the JVM reports for a classpath entry, canonically — the `file:`
/// URL form `java` prints, whose path component is the canonicalized path (with any trailing
/// `/` for a directory entry, which the comparisons trim).
fn code_source(path: &Path) -> String {
    let canonical = path.canonicalize().expect("the entry path canonicalizes");
    format!("file:{}", canonical.display())
}

/// The isolated behavior comparison for one compiled class: the driver runs twice — once with
/// only the original jar on the classpath, once with the recompiled class shadowing it — and
/// the outputs (everything after the code-source line) must be equal. Each run's code-source
/// line is checked against the expected location so a silent fall-back to the jar (or a wrong
/// shadow) cannot pass as a match.
fn behavior_comparison(
    scratch: &Scratch,
    class: &'static str,
    partition: &'static str,
    driver_source: &'static str,
    recovered_dir: &Path,
    jar: &Path,
) -> BehaviorRow {
    let driver_dir = scratch.child("drivers").join(simple_name(class));
    std::fs::create_dir_all(&driver_dir).expect("create the driver directory");
    compile_driver(&driver_dir, driver_source, jar);
    let main = driver_main_name(driver_source);

    let run = |classpath: String| {
        Command::new("java")
            .args(["-Xverify:all", "-classpath", &classpath, &main])
            .output()
            .expect("JDK java is available")
    };
    let separator = if cfg!(windows) { ";" } else { ":" };
    let original = run(format!(
        "{}{}{}",
        driver_dir.display(),
        separator,
        jar.display()
    ));
    let recompiled = run(format!(
        "{}{separator}{}{separator}{}",
        driver_dir.display(),
        recovered_dir.display(),
        jar.display()
    ));
    assert!(
        original.status.success() && recompiled.status.success(),
        "{class}: both controlled runs must execute cleanly\noriginal:\n{}\nrecompiled:\n{}",
        String::from_utf8_lossy(&original.stderr),
        String::from_utf8_lossy(&recompiled.stderr),
    );

    let original_lines = String::from_utf8(original.stdout).expect("the driver output is UTF-8");
    let recompiled_lines =
        String::from_utf8(recompiled.stdout).expect("the driver output is UTF-8");
    let strip_code_source = |output: &str| {
        let (code_source, rest) = output
            .split_once('\n')
            .expect("the driver prints the code-source line first");
        (
            code_source
                .strip_prefix("codesource=")
                .expect("the code-source line")
                .to_owned(),
            rest.to_owned(),
        )
    };
    let (original_source, original_body) = strip_code_source(&original_lines);
    let (recompiled_source, recompiled_body) = strip_code_source(&recompiled_lines);

    let original_from_jar = original_source.trim_end_matches('/') == code_source(jar);
    let recompiled_from_recompile =
        recompiled_source.trim_end_matches('/') == code_source(recovered_dir);
    let matched =
        original_from_jar && recompiled_from_recompile && original_body == recompiled_body;

    BehaviorRow {
        class,
        partition,
        driver: Some(driver_main_name(driver_source).leak()),
        status: if matched {
            "output-match"
        } else {
            "output-mismatch"
        },
        original_output: Some(original_body),
        recovered_output: Some(recompiled_body),
        original_loaded_from_jar: Some(original_from_jar),
        recovered_loaded_from_recompile: Some(recompiled_from_recompile),
    }
}

fn blocked_row(class: &'static str, partition: &'static str, reason: &'static str) -> BehaviorRow {
    BehaviorRow {
        class,
        partition,
        driver: None,
        status: reason,
        original_output: None,
        recovered_output: None,
        original_loaded_from_jar: None,
        recovered_loaded_from_recompile: None,
    }
}

// ---------------------------------------------------------------------------------------------
// The drivers: one per class with an executable entry, printing deterministic values and the
// code-source line first. Each driver declares the class's own package, so package-private
// constructors (`DecoderException`, `EncoderException`, `LongArray` itself) stay reachable.
// ---------------------------------------------------------------------------------------------

const PACK_DRIVER: &str = r#"
package org.bouncycastle.util;

public class S39PackProbe {
    public static void main(String[] args) {
        System.out.println("codesource=" + Pack.class.getProtectionDomain().getCodeSource().getLocation());
        byte[] be = Pack.intToBigEndian(0x01020304);
        System.out.println(java.util.Arrays.toString(be));
        System.out.println(Pack.bigEndianToInt(be, 0));
        byte[] le = Pack.intToLittleEndian(-202116108);
        System.out.println(java.util.Arrays.toString(le));
        System.out.println(Pack.littleEndianToInt(le, 0));
        long v = 0x0102030405060708L;
        System.out.println(java.util.Arrays.toString(Pack.longToBigEndian(v)));
        System.out.println(Pack.bigEndianToLong(Pack.longToBigEndian(v), 0));
        System.out.println(Pack.littleEndianToLong(Pack.longToLittleEndian(v), 0));
        int[] ints = {1, -1, Integer.MIN_VALUE, Integer.MAX_VALUE};
        System.out.println(java.util.Arrays.toString(Pack.intToBigEndian(ints)));
        System.out.println(java.util.Arrays.toString(Pack.intToLittleEndian(ints)));
        long[] longs = {Long.MIN_VALUE, Long.MAX_VALUE, 123456789L};
        System.out.println(java.util.Arrays.toString(Pack.longToLittleEndian(longs)));
        byte[] buf = new byte[16];
        Pack.intToBigEndian(0x0A0B0C0D, buf, 4);
        Pack.longToLittleEndian(0x1122334455667788L, buf, 8);
        System.out.println(java.util.Arrays.toString(buf));
        int[] out = new int[1];
        Pack.bigEndianToInt(be, 0, out);
        System.out.println(java.util.Arrays.toString(out));
    }
}
"#;

const STREAM_PARSING_DRIVER: &str = r#"
package org.bouncycastle.util;

public class S39StreamParsingProbe {
    public static void main(String[] args) {
        System.out.println("codesource=" + StreamParsingException.class.getProtectionDomain().getCodeSource().getLocation());
        StreamParsingException e = new StreamParsingException("parse fail", new java.io.InterruptedIOException("stop"));
        System.out.println(e.getMessage());
        System.out.println(e.getCause().getMessage());
        System.out.println(e.toString());
    }
}
"#;

const STREAM_OVERFLOW_DRIVER: &str = r#"
package org.bouncycastle.util.io;

public class S39StreamOverflowProbe {
    public static void main(String[] args) {
        System.out.println("codesource=" + StreamOverflowException.class.getProtectionDomain().getCodeSource().getLocation());
        StreamOverflowException e = new StreamOverflowException("overflow");
        System.out.println(e.getMessage());
        System.out.println(e.toString());
    }
}
"#;

const DECODER_DRIVER: &str = r#"
package org.bouncycastle.util.encoders;

public class S39DecoderProbe {
    public static void main(String[] args) {
        System.out.println("codesource=" + DecoderException.class.getProtectionDomain().getCodeSource().getLocation());
        DecoderException e = new DecoderException("bad input", new java.io.IOException("root"));
        System.out.println(e.getMessage());
        System.out.println(e.getCause().getMessage());
        System.out.println(e.toString());
    }
}
"#;

const ENCODER_DRIVER: &str = r#"
package org.bouncycastle.util.encoders;

public class S39EncoderProbe {
    public static void main(String[] args) {
        System.out.println("codesource=" + EncoderException.class.getProtectionDomain().getCodeSource().getLocation());
        EncoderException e = new EncoderException("bad output", new java.io.IOException("root"));
        System.out.println(e.getMessage());
        System.out.println(e.getCause().getMessage());
        System.out.println(e.toString());
    }
}
"#;

const TEST_FAILED_DRIVER: &str = r#"
package org.bouncycastle.util.test;

public class S39TestFailedProbe {
    public static void main(String[] args) {
        System.out.println("codesource=" + TestFailedException.class.getProtectionDomain().getCodeSource().getLocation());
        TestFailedException e = new TestFailedException(new TestResult() {
            public boolean isSuccessful() {
                return false;
            }

            public Throwable getException() {
                return new IllegalStateException("inner");
            }

            public String toString() {
                return "s39 synthetic result";
            }
        });
        System.out.println(e.getResult().toString());
        System.out.println(e.getResult().isSuccessful());
        System.out.println(e.getResult().getException().getMessage());
        System.out.println(e.getMessage());
    }
}
"#;

// ---------------------------------------------------------------------------------------------
// The environment: the s38 family-level assembly (the whole jar as the application domain's one
// root, the frozen platform headers as the parent boot domain), through the public entry.
// ---------------------------------------------------------------------------------------------

fn class_request(content: &[ArtifactSnapshot], class_name: &str) -> ClassSourceRequest {
    let container = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".to_owned()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    };
    let app = LoaderId("app".to_owned());
    let boot = LoaderId("boot".to_owned());
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: EnvironmentRequest {
            snapshot: content[0].id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::ExplicitDomains {
                domains: vec![
                    LoadDomain {
                        loader: app.clone(),
                        parent_loader: Some(boot.clone()),
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![container(&content[0])],
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                    LoadDomain {
                        loader: boot,
                        parent_loader: None,
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![container(&content[1])],
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                ],
                providers: Vec::new(),
            },
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: app,
        },
    }
}

fn jar_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("the platform entry starts");
            let mut writer = config.wrap(&mut entry);
            writer
                .write_all(bytes)
                .expect("the platform bytes are written");
            let (_, descriptor) = writer.finish().expect("the platform entry closes");
            entry
                .finish(descriptor)
                .expect("the platform entry finishes");
        }
        archive.finish().expect("the platform archive finishes");
    }
    output.into_inner()
}

#[test]
#[ignore = "needs the external read-only bcprov jar and a JDK (see the module header): `cargo test -p jarde --test s39_bcprov_matrix_holdout -- --ignored`; the jar location can be overridden with JARDE_S39_BCPROV_JAR"]
fn bcprov_matrix_compiles_and_compares_the_development_families_with_an_independent_holdout() {
    let jar_path = std::env::var("JARDE_S39_BCPROV_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR));
    let bcprov_bytes = std::fs::read(&jar_path)
        .expect("the external bcprov jar is readable (see the module header for the location)");
    // The denominator universe is probe input, so it is checked against the jar's own entries,
    // as in s38: a mistyped internal name must fail loudly instead of moving the holdout. The
    // recorded `IntArray` absence is pinned on the same enumeration.
    let jar_class_entries: std::collections::BTreeSet<String> =
        rawzip::ZipArchive::from_slice(&bcprov_bytes)
            .expect("the bcprov jar reads as a zip")
            .entries()
            .filter_map(|entry| {
                let path = entry
                    .expect("the bcprov entry header reads")
                    .file_path()
                    .try_normalize()
                    .expect("the bcprov entry path normalizes")
                    .as_ref()
                    .to_owned();
                path.ends_with(".class").then_some(path)
            })
            .collect();
    let universe = denominator_universe();
    for name in &universe {
        assert!(
            jar_class_entries.contains(&format!("{name}.class")),
            "{name} is not a class entry of the bcprov jar"
        );
    }
    assert!(
        !jar_class_entries.contains("org/bouncycastle/math/ec/IntArray.class"),
        "bcprov 1.52 has no math/ec/IntArray; family B records that fact, it must not drift"
    );
    for family in [FAMILY_A, FAMILY_B, FAMILY_C] {
        for name in family {
            assert!(
                universe.contains(name),
                "{name} must come from the s38 denominator universe"
            );
        }
    }

    // The holdout rule, computed and pinned: ascending byte-lexicographic sort of the 59
    // internal names, tail 8.
    let holdout: Vec<&'static str> = holdout_tail8(&universe);
    assert_eq!(
        holdout,
        vec![
            "org/bouncycastle/util/StreamParsingException",
            "org/bouncycastle/util/StringList",
            "org/bouncycastle/util/Strings",
            "org/bouncycastle/util/Strings$StringListImpl",
            "org/bouncycastle/util/encoders/DecoderException",
            "org/bouncycastle/util/encoders/EncoderException",
            "org/bouncycastle/util/io/StreamOverflowException",
            "org/bouncycastle/util/test/TestFailedException",
        ],
        "the holdout tail-8 of the sorted 59-class denominator is deterministic"
    );

    // The matrix classes: the three development families plus the holdout (StringList appears in
    // both partitions and is recovered once; every partition reports its own rows).
    let mut matrix_classes: std::collections::BTreeSet<&'static str> = FAMILY_A
        .iter()
        .copied()
        .chain(FAMILY_B.iter().copied())
        .chain(FAMILY_C.iter().copied())
        .collect();
    for name in &holdout {
        matrix_classes.insert(name);
    }
    let matrix_classes: Vec<&'static str> = matrix_classes.into_iter().collect();

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("the task defaults are a bounded budget");
    let bcprov = engine
        .open(ArtifactInput::bytes(bcprov_bytes), &mut open_budget)
        .expect("the bcprov jar opens as one snapshot");
    let platform = engine
        .open(
            ArtifactInput::bytes(jar_of(PLATFORM_CLASSES)),
            &mut open_budget,
        )
        .expect("the platform header jar opens as one snapshot");
    let content = vec![bcprov.clone(), platform.clone()];

    // Recover every matrix class through the public entry, under the s38 family-level
    // environment, and keep its assembled text exactly as published.
    let mut recovery: Vec<RecoveryRow> = Vec::new();
    let mut recovered_text: std::collections::BTreeMap<&'static str, String> =
        std::collections::BTreeMap::new();
    for name in &matrix_classes {
        let request = class_request(&content, name);
        let mut budget = task_budget(&[]).expect("the task defaults are a bounded budget");
        let answered = engine.class_source(&content, &request, &mut budget);
        match answered {
            Ok(OperationOutcome::Performed(report)) => {
                recovery.push(RecoveryRow {
                    class: name,
                    request: "performed",
                    detail: None,
                });
                recovered_text.insert(name, report.text);
            }
            Ok(OperationOutcome::Ambiguous(candidates)) => recovery.push(RecoveryRow {
                class: name,
                request: "ambiguous",
                detail: Some(format!(
                    "{} candidate(s) bound",
                    candidates.candidates.len()
                )),
            }),
            Ok(OperationOutcome::Incomplete(candidates)) => recovery.push(RecoveryRow {
                class: name,
                request: "incomplete",
                detail: Some(format!(
                    "{} candidate(s) confirmed; stop: {:?}",
                    candidates.candidates.len(),
                    candidates.execution
                )),
            }),
            Err(error) => recovery.push(RecoveryRow {
                class: name,
                request: "error",
                detail: Some(error.to_string()),
            }),
        }
    }
    for row in &recovery {
        assert_eq!(
            row.request, "performed",
            "{}: the matrix needs the class's recovered text, got {:?}",
            row.class, row.detail
        );
    }

    let scratch = Scratch::new("bcprov");
    let jar = jar_path.canonicalize().expect("the jar path canonicalizes");

    // ------------------------------------------------------------------
    // The compile matrix: per-class solo cells and one family-set cell per
    // development family; the holdout gets its own solo cells.
    // ------------------------------------------------------------------
    let solo_cell = |scratch: &Scratch, name: &'static str, text: &str, jar: &Path| {
        let dir = scratch.child("solo").join(simple_name(name));
        std::fs::create_dir_all(&dir).expect("create the solo cell directory");
        let source = dir.join(format!("{}.java", simple_name(name)));
        std::fs::write(&source, text).expect("write the recovered text as-is");
        compile_cell(name, "solo", &[source], &dir.join("out"), jar)
    };

    let family_cells = |scratch: &Scratch,
                        family: &'static str,
                        names: &[&'static str],
                        recovered: &std::collections::BTreeMap<&'static str, String>,
                        jar: &Path|
     -> FamilyMatrix {
        let solo: Vec<CompileCell> = names
            .iter()
            .map(|name| solo_cell(scratch, name, &recovered[name], jar))
            .collect();
        let dir = scratch.child("family-set").join(simple_name(family));
        std::fs::create_dir_all(&dir).expect("create the family-set source directory");
        let sources: Vec<PathBuf> = names
            .iter()
            .map(|name| {
                let source = dir.join(format!("{}.java", simple_name(name)));
                std::fs::write(&source, &recovered[name]).expect("write the recovered text as-is");
                source
            })
            .collect();
        let family_set = compile_cell(
            &format!("<{family} set>"),
            "family-set",
            &sources,
            &dir.join("out"),
            jar,
        );
        FamilyMatrix {
            family,
            classes: names.to_vec(),
            solo,
            family_set,
        }
    };

    let family_a = family_cells(
        &scratch,
        "A-generic-container-interfaces",
        FAMILY_A,
        &recovered_text,
        &jar,
    );
    let family_b = family_cells(
        &scratch,
        "B-numeric-array-implementations",
        FAMILY_B,
        &recovered_text,
        &jar,
    );
    let family_c = family_cells(
        &scratch,
        "C-reference-merge",
        FAMILY_C,
        &recovered_text,
        &jar,
    );
    let holdout_cells: Vec<CompileCell> = holdout
        .iter()
        .map(|name| solo_cell(&scratch, name, &recovered_text[name], &jar))
        .collect();

    // Family A pins: the signature-projected generic interfaces with no-body members compile
    // every way the matrix compiles them — the structural-diversity cells the gate expects to
    // hold.
    for cell in &family_a.solo {
        assert_eq!(
            cell.status, "compilable",
            "{}: the projected interface family compiles solo: {cell:?}",
            cell.cell
        );
    }
    assert_eq!(
        family_a.family_set.status, "compilable",
        "family A compiles as one javac transaction: {:?}",
        family_a.family_set
    );

    // Family B pins: `Pack` (26 structured members) compiles; `LongArray` keeps refused bodies
    // (`jarde_refused_body()` statements) and `Arrays` keeps quoted bytecode blocks that remove
    // return statements — both degrade honestly, solo and as the family transaction.
    let pack_cell = family_b
        .solo
        .iter()
        .find(|cell| cell.cell == "org/bouncycastle/util/Pack")
        .expect("the Pack cell is present");
    assert_eq!(
        pack_cell.status, "compilable",
        "Pack compiles solo: {pack_cell:?}"
    );
    for cell in &family_b.solo {
        if cell.cell != "org/bouncycastle/util/Pack" {
            assert_eq!(
                cell.status, "compile-failed-honest-degraded",
                "{}: the quoted/refused members keep the text from compiling, recorded honestly: {cell:?}",
                cell.cell
            );
        }
    }
    assert_eq!(
        family_b.family_set.status, "compile-failed-honest-degraded",
        "family B's transaction carries the honest degradation of its members: {:?}",
        family_b.family_set
    );
    let long_array_cell = family_b
        .solo
        .iter()
        .find(|cell| cell.cell == "org/bouncycastle/math/ec/LongArray")
        .expect("the LongArray cell is present");
    assert!(
        long_array_cell
            .first_error_code_line
            .as_deref()
            .is_some_and(|code| code.contains("jarde_refused_body")),
        "LongArray's first diagnostic quotes the engine's own refused-body statement: {long_array_cell:?}"
    );

    // Family C pins: the reference-merge axis. The merges present as structured Java — two
    // distinct same-typed references merging into one value, the engine's own presentation
    // pinned where it appears; the whole-class cells — solo and as the family transaction —
    // keep the honest degradation of their not-recovered members, and no behavior comparison
    // runs for a text that does not compile.
    let boolean_text = &recovered_text["org/bouncycastle/asn1/ASN1Boolean"];
    for merge in [
        "return arg0 ? org.bouncycastle.asn1.ASN1Boolean.TRUE : org.bouncycastle.asn1.ASN1Boolean.FALSE;",
        "this.value = arg1 ? org.bouncycastle.asn1.ASN1Boolean.TRUE_VALUE : org.bouncycastle.asn1.ASN1Boolean.FALSE_VALUE;",
        "return this.value[0] != 0 ? \"TRUE\" : \"FALSE\";",
    ] {
        assert!(
            boolean_text.contains(merge),
            "ASN1Boolean: the reference-merge ternary presents as structured Java: {merge:?}"
        );
    }
    let integer_text = &recovered_text["org/bouncycastle/asn1/ASN1Integer"];
    assert!(
        integer_text
            .contains("this.bytes = arg2 ? org.bouncycastle.util.Arrays.clone(arg1) : arg1;"),
        "ASN1Integer: the copy-or-alias reference merge presents as structured Java: {integer_text}"
    );
    let point_text = &recovered_text["org/bouncycastle/math/ec/ECPoint"];
    let identity_merges = point_text
        .matches("return this.isInfinity() ? this : this.getCurve().createRawPoint(")
        .count();
    assert_eq!(
        identity_merges, 2,
        "ECPoint: the identity-or-new reference merges present as structured Java: {point_text}"
    );
    for cell in &family_c.solo {
        assert_eq!(
            cell.status, "compile-failed-honest-degraded",
            "{}: the class carries members no rule proved, recorded honestly: {cell:?}",
            cell.cell
        );
    }
    assert_eq!(
        family_c.family_set.status, "compile-failed-honest-degraded",
        "family C's transaction carries the honest degradation of its members: {:?}",
        family_c.family_set
    );
    let boolean_cell = family_c
        .solo
        .iter()
        .find(|cell| cell.cell == "org/bouncycastle/asn1/ASN1Boolean")
        .expect("the ASN1Boolean cell is present");
    assert!(
        boolean_cell
            .first_error_code_line
            .as_deref()
            .is_some_and(|code| code.contains("jarde_refused_body")),
        "ASN1Boolean's first diagnostic quotes the engine's own refused-body statement: {boolean_cell:?}"
    );
    for name in [
        "org/bouncycastle/asn1/ASN1Integer",
        "org/bouncycastle/math/ec/ECPoint",
    ] {
        let cell = family_c
            .solo
            .iter()
            .find(|cell| cell.cell == name)
            .unwrap_or_else(|| panic!("the {name} cell is present"));
        assert!(
            cell.first_error
                .as_deref()
                .is_some_and(|error| error.contains("missing return statement")),
            "{name}: the quoted blocks remove returns, the first diagnostic says so: {cell:?}"
        );
    }

    // The holdout partition pins: six texts compile, the `Strings` outer (a refused body plus
    // the hidden companion classes javac will not link from the classpath beside their source
    // outer) and the `Strings$StringListImpl` raw header (the unprojected generic signature
    // makes the raw `ArrayList` parent clash with `Iterable<String>`) degrade honestly.
    let compilable: Vec<&CompileCell> = holdout_cells
        .iter()
        .filter(|cell| cell.status == "compilable")
        .collect();
    let degraded: Vec<&CompileCell> = holdout_cells
        .iter()
        .filter(|cell| cell.status == "compile-failed-honest-degraded")
        .collect();
    assert_eq!(
        compilable
            .iter()
            .map(|cell| cell.cell.as_str())
            .collect::<Vec<&str>>(),
        vec![
            "org/bouncycastle/util/StreamParsingException",
            "org/bouncycastle/util/StringList",
            "org/bouncycastle/util/encoders/DecoderException",
            "org/bouncycastle/util/encoders/EncoderException",
            "org/bouncycastle/util/io/StreamOverflowException",
            "org/bouncycastle/util/test/TestFailedException",
        ],
        "the holdout's compilable set"
    );
    assert_eq!(
        degraded
            .iter()
            .map(|cell| cell.cell.as_str())
            .collect::<Vec<&str>>(),
        vec![
            "org/bouncycastle/util/Strings",
            "org/bouncycastle/util/Strings$StringListImpl",
        ],
        "the holdout's honest-degradation set"
    );
    let strings_cell = degraded
        .iter()
        .find(|cell| cell.cell == "org/bouncycastle/util/Strings")
        .expect("the Strings cell is present");
    assert!(
        strings_cell
            .first_error_code_line
            .as_deref()
            .is_some_and(|code| code.contains("jarde_refused_body")),
        "Strings's first diagnostic quotes the engine's own refused-body statement: {strings_cell:?}"
    );

    // ------------------------------------------------------------------
    // The behavior comparison: only for compilable classes with an
    // executable entry (a same-package driver). Interfaces are exempt; a
    // class whose text does not compile is recorded as blocked — an
    // uncompiled text cannot run, and it never counts as behaviorally
    // equal.
    // ------------------------------------------------------------------
    let mut behavior: Vec<BehaviorRow> = Vec::new();

    let solo_out_dir = |name: &str| scratch.child("solo").join(simple_name(name)).join("out");
    behavior.push(behavior_comparison(
        &scratch,
        "org/bouncycastle/util/Pack",
        "development",
        PACK_DRIVER,
        &solo_out_dir("org/bouncycastle/util/Pack"),
        &jar,
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/math/ec/LongArray",
        "development",
        "blocked:compile-failed",
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/util/Arrays",
        "development",
        "blocked:compile-failed",
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/asn1/ASN1Boolean",
        "development",
        "blocked:compile-failed",
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/asn1/ASN1Integer",
        "development",
        "blocked:compile-failed",
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/math/ec/ECPoint",
        "development",
        "blocked:compile-failed",
    ));

    behavior.push(behavior_comparison(
        &scratch,
        "org/bouncycastle/util/StreamParsingException",
        "holdout",
        STREAM_PARSING_DRIVER,
        &solo_out_dir("org/bouncycastle/util/StreamParsingException"),
        &jar,
    ));
    behavior.push(behavior_comparison(
        &scratch,
        "org/bouncycastle/util/io/StreamOverflowException",
        "holdout",
        STREAM_OVERFLOW_DRIVER,
        &solo_out_dir("org/bouncycastle/util/io/StreamOverflowException"),
        &jar,
    ));
    behavior.push(behavior_comparison(
        &scratch,
        "org/bouncycastle/util/encoders/DecoderException",
        "holdout",
        DECODER_DRIVER,
        &solo_out_dir("org/bouncycastle/util/encoders/DecoderException"),
        &jar,
    ));
    behavior.push(behavior_comparison(
        &scratch,
        "org/bouncycastle/util/encoders/EncoderException",
        "holdout",
        ENCODER_DRIVER,
        &solo_out_dir("org/bouncycastle/util/encoders/EncoderException"),
        &jar,
    ));
    behavior.push(behavior_comparison(
        &scratch,
        "org/bouncycastle/util/test/TestFailedException",
        "holdout",
        TEST_FAILED_DRIVER,
        &solo_out_dir("org/bouncycastle/util/test/TestFailedException"),
        &jar,
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/util/StringList",
        "holdout",
        "blocked:interface-no-behavior",
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/util/Strings",
        "holdout",
        "blocked:compile-failed",
    ));
    behavior.push(blocked_row(
        "org/bouncycastle/util/Strings$StringListImpl",
        "holdout",
        "blocked:compile-failed",
    ));

    // Every executed comparison must match: a mismatch is a recovery divergence the gate
    // reports loudly, not a cell to tolerate.
    for row in &behavior {
        if let Some(driver) = row.driver {
            assert_eq!(
                row.status, "output-match",
                "{driver}: the recompiled class must behave like the original: {row:?}"
            );
            assert!(
                row.original_loaded_from_jar == Some(true)
                    && row.recovered_loaded_from_recompile == Some(true),
                "{driver}: both runs must prove where their class loaded from: {row:?}"
            );
        }
    }

    let output = S39Output {
        javac_flags: JAVAC_FLAGS,
        classpath: ClasspathChoice {
            choice: "the bcprov original jar",
            reason: "the recovered texts reference sibling bcprov classes (PKIXCertStore extends util/Store, Strings.newList() constructs Strings$StringListImpl), so an empty classpath would measure missing dependencies instead of the recovered text; the jar stays read-only and the behavior runs keep every dependency original",
        },
        selection: Selection {
            rule: "all 59 s38 candidate internal names sorted ascending byte-lexicographically; the tail 8 are the holdout",
            universe_size: universe.len(),
            holdout: holdout.clone(),
        },
        recovery,
        families: vec![family_a, family_b, family_c],
        holdout_solo: holdout_cells,
        behavior,
    };
    if let Ok(path) = std::env::var("JARDE_S39_MATRIX_OUTPUT") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&output).expect("the matrix output serializes"),
        )
        .expect("the matrix output file is written");
    }
}
