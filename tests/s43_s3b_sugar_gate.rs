//! S3b (tasks 4.3 + 4.4) acceptance probe for the two **A3.2** cells the committed sugar suites
//! leave unpinned: the **volatile** flag meeting the value sugar, and sugar windows meeting
//! **monitor** machinery. The probe is presentation-only: every input is a committed fixture, a
//! byte-patch of one committed fixture's field flag word, or a `javac`-compiled probe subject.
//! The monitor cell's observed shape: a sugar window that *contains* monitor machinery is refused
//! (`p3_postfix_handler_boundary`), a statement-unit window inside a region is refused by its own
//! empty-handler admission rule, and the compound receiver-copy window keeps the field's update
//! **inside** the spelled region with the monitor statements standing — nothing relocates across
//! the boundary and the replay answers what the original answers.
//!
//! The remaining A3.2 cells are pinned by committed suites and the s42 order gate; the
//! acceptance record cites them cell by cell (`verification-s3b.md` beside this file):
//!
//! | cell | pinned by |
//! | --- | --- |
//! | 4.3 多个使用点保留旧/新值 | `p3_local_postfix_array_elements`（旧值/新值同语句各用一次）、`recover_postfix_old_value_snapshot`（双编译腿 CM.incDec/AD/GA/PT/SR/IX）、`p3_field_increment`（post 保留旧值、pre 保留和）、`p3_source_local_compound_snapshots`（saved0/saved1 双消费）；多消费旧值由单消费证明拒绝并整链保留（见下一行） |
//! | 4.3 消费失败不丢更新 | `p3_compound_lvalue_updates` 两拒绝格（`field-multi-consumer` 等）、`p3_postfix_lvalue_values` 边界格、`p3_field_increment` 消费者格、`p3_nested_int_array_compound_updates` 消费控制格 |
//! | 4.3 未提交内容不外泄 | `p3_source_local_compound_snapshots` 资源界（三维度 N-1 与迟取消无产物）、`p3_nested_int_array_compound_updates` 非法复制止于 frames、`p3_local_postfix_array_elements` 低预算、`p3_postfix_lvalue_values` 深度界 |
//! | 4.3 全局停止不再发射基线 | 上列格的预算/取消停止（方法级与类级）+ s42 ⑥ 零预算/取消对含糖成员真实包类走查 |
//! | 4.4 地址不重复求值 | `p3_compound_lvalue_updates`（`receiver()`/`index()` 各一次）、s42 `intToBigEndian`/`bigEndianToLong`/`Arrays.append` |
//! | 4.4 短路操作不提前执行 | `recover_postfix_condition_positions`（链端位置；中链/第二变量拒绝）、`recover_conditional_rhs_field_compound`（`armCall` 拒绝）、`p3_mixed_short_circuit_*` 重放 |
//! | 4.4 不移入另一 handler | `p3_postfix_handler_boundary`、`recover_conditional_rhs_field_compound`（`inTry` 拒绝） |
//! | 4.4 普通规则不放宽 volatile/monitor/未初始化 | volatile：`em23_field_unit_updates`（语句单元片拒绝）+ 本文件复合差分探针（复合值糖不改）与后缀值链拒绝探针（旗标门）；monitor：本文件 monitor 探针；未初始化/异构接收者：`em23_field_unit_updates`（foreign/参数/调用接收者拒绝糖化）与 `p3_field_increment` 两读边界 |
//!
//! The volatile probes are differential: the same committed fixture is presented twice, once with
//! its field's own flag word patched (`ACC_VOLATILE` or `ACC_FINAL`, byte-walked, low byte of the
//! u2 word) and once as committed. The compound value sugar is faithful under either flag (one
//! read, one write, the bytecode's own counts), so that probe pins the presentation unmoved while
//! the engine's field facts carry the flag. The postfix old-value chains are the flag gate's own
//! cell: the return-position chain spelled the field twice against the bytecode's one read, so
//! under `volatile`/`final` the chain refuses its sugar — the return-position window quotes as
//! one physical interval, the pre-increment and consumer-position windows present the honest
//! saved-value chains the ordinary statements spell — and the committed presentations stand as
//! the same-run controls. The monitor probe compiles one small subject with `javac`, pins the
//! spelled monitor statements and the honest update chains inside them, and replays the
//! presentation against the original class under `-Xverify:all`.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const STORE: u16 = 0;

/// The committed p3 compound positive: `field()`/`fieldSnapshot()` sugar over the
/// `CompoundBox.value` field, with the `array()`/`arraySnapshot()` members as the same-run
/// non-volatile control. The pair travels in one jar under the suite's `PlainJar` policy.
const PROBE: &[u8] = include_bytes!("fixtures/p3-compound-lvalue-updates/v8/CompoundProbe.class");
const BOX: &[u8] = include_bytes!("fixtures/p3-compound-lvalue-updates/v8/CompoundBox.class");

/// The committed p3 field-increment sample: `post()`/`pre()` return the postfix expression over
/// `n`, the old-value snapshot chain `int saved0 = this.n; return this.n++;`.
const BUMP: &[u8] = include_bytes!("fixtures/p3-field-increment/v8/Bump.class");

/// The committed `recover-postfix-old-value-snapshot` consumer-position fixtures: `AD.add` is the
/// flagship instance-field snapshot (`elems[size++] = t`), `IX.fieldWrite`/`IX.fieldRead` the
/// same shape over the **static** `idx` (`IX.arr[IX.idx++] = 20` / `IX.arr[IX.idx--]`).
const AD: &[u8] = include_bytes!("fixtures/recover-postfix-old-value-snapshot/v8/AD.class");
const IX: &[u8] = include_bytes!("fixtures/recover-postfix-old-value-snapshot/v8/IX.class");

const MONITOR_SOURCE: &str = r#"
public final class MonitorSugarBoundary {
    int plain;
    static final Object LOCK = new Object();

    static void reset(MonitorSugarBoundary subject) { subject.plain = 0; }

    static int read(MonitorSugarBoundary subject) { return subject.plain; }

    void incrementOutside() { plain++; }

    void incrementInside() { synchronized (LOCK) { plain++; } }

    int incrementInsideAndRead() { synchronized (LOCK) { plain++; } return plain; }

    void compoundInside() { synchronized (LOCK) { plain += 2; } }
}
"#;

const MONITOR_RUNNER: &str = r#"
public final class MonitorSugarRunner {
    public static void main(String[] args) {
        MonitorSugarBoundary subject = new MonitorSugarBoundary();
        MonitorSugarBoundary.reset(subject);
        subject.incrementOutside();
        System.out.println("outside=" + MonitorSugarBoundary.read(subject));
        MonitorSugarBoundary.reset(subject);
        subject.incrementInside();
        System.out.println("inside=" + MonitorSugarBoundary.read(subject));
        MonitorSugarBoundary.reset(subject);
        System.out.println("insideRead=" + subject.incrementInsideAndRead());
        MonitorSugarBoundary.reset(subject);
        subject.compoundInside();
        System.out.println("compound=" + MonitorSugarBoundary.read(subject));
    }
}
"#;

// ---------------------------------------------------------------------------------------------
// The environment helpers (the committed p3 suite's own request shapes).
// ---------------------------------------------------------------------------------------------

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("a fixture opens as one standalone artifact")
}

fn request_for(
    snapshot: &ArtifactSnapshot,
    class: &str,
    policy: EnvironmentPolicy,
) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    }
}

fn present_with(snapshot: &ArtifactSnapshot, request: &ClassSourceRequest) -> ClassSourceReport {
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            request,
            &RecoveryEvidenceRequest::all(),
            &mut budget(),
        )
        .expect("a fixture request is valid")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("one fixture class answers one presentation: {other:?}"),
    }
}

/// The `PlainJar` presentation the committed p3 compound suite uses for the probe pair.
fn present_jar(snapshot: &ArtifactSnapshot, class: &str) -> ClassSourceReport {
    present_with(
        snapshot,
        &request_for(snapshot, class, EnvironmentPolicy::PlainJar),
    )
}

/// The `SingleClass` presentation one standalone committed class uses.
fn present_class(snapshot: &ArtifactSnapshot, class: &str) -> ClassSourceReport {
    present_with(
        snapshot,
        &request_for(snapshot, class, EnvironmentPolicy::SingleClass),
    )
}

fn member<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
}

/// The recovered body text of one member, or a panic that names the member and its outcome.
fn body_of(report: &ClassSourceReport, name: &str) -> String {
    match &member(report, name).outcome {
        ClassSourceOutcome::Recovered { report, .. } => report.text.clone(),
        other => panic!("`{name}` has a recovery record: {other:?}"),
    }
}

/// The class's own declaration line, when the presentation spells one.
fn header_of(report: &ClassSourceReport) -> String {
    report
        .declaration
        .as_ref()
        .map(|declaration| declaration.declaration.clone())
        .expect("the fixture's presentation states its own declaration")
}

/// The declaration line of one named field, when the presentation spells one.
fn field_declaration(report: &ClassSourceReport, name: &str) -> String {
    report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("the fixture declares the field `{name}`"))
        .declaration
        .clone()
        .expect("the field's declaration is spelled")
}

// ---------------------------------------------------------------------------------------------
// The byte patch: one field's flag word, `ACC_VOLATILE` or `ACC_FINAL`.
// ---------------------------------------------------------------------------------------------

/// Walk the committed class bytes to the named `int` field's own `access_flags` u2 and set one
/// flag bit of the word's low byte. Code, exception tables, stack maps and every other byte are
/// untouched, which keeps the class verifier-valid.
fn with_patched_int_field_flag(class: &[u8], field_name: &str, flag: u8) -> Vec<u8> {
    fn word_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_be_bytes([bytes[at], bytes[at + 1]])
    }
    let mut offset = 4 + 2 + 2; // magic, minor, major
    let slots = word_at(class, offset) as usize;
    offset += 2;
    let mut utf8_by_slot = std::collections::HashMap::new();
    let mut slot = 1usize;
    while slot < slots {
        match class[offset] {
            1 => {
                let length = word_at(class, offset + 1) as usize;
                utf8_by_slot.insert(
                    slot,
                    String::from_utf8_lossy(&class[offset + 3..offset + 3 + length]).into_owned(),
                );
                offset += 3 + length;
                slot += 1;
            }
            3 | 4 => {
                offset += 5;
                slot += 1;
            }
            5 | 6 => {
                // Long and Double take two pool slots.
                offset += 9;
                slot += 2;
            }
            7 | 8 | 16 | 19 | 20 => {
                offset += 3;
                slot += 1;
            }
            9 | 10 | 11 | 12 | 17 | 18 => {
                offset += 5;
                slot += 1;
            }
            15 => {
                offset += 4;
                slot += 1;
            }
            tag => panic!("constant-pool tag {tag} is not one this walk knows"),
        }
    }
    offset += 2 + 2 + 2; // access_flags, this_class, super_class
    let interface_count = word_at(class, offset) as usize;
    offset += 2 + 2 * interface_count;

    let field_count = word_at(class, offset) as usize;
    offset += 2;
    let mut flag_word_at = None;
    for _ in 0..field_count {
        let name_slot = word_at(class, offset + 2) as usize;
        let descriptor_slot = word_at(class, offset + 4) as usize;
        let attribute_count = word_at(class, offset + 6) as usize;
        offset += 8;
        for _ in 0..attribute_count {
            let length = word_at(class, offset + 2 + 2) as usize * 0x1_0000
                + word_at(class, offset + 4) as usize;
            offset += 6 + length;
        }
        if utf8_by_slot[&name_slot] == field_name && utf8_by_slot[&descriptor_slot] == "I" {
            assert!(
                flag_word_at.is_none(),
                "the fixture declares `{field_name}:I` once"
            );
            flag_word_at = Some(offset - (8 + 6 * attribute_count));
        }
    }
    let flag_word_at = flag_word_at
        .unwrap_or_else(|| panic!("the fixture declares the `int` field `{field_name}`"));
    let mut patched = class.to_vec();
    let original = word_at(&patched, flag_word_at);
    assert_eq!(
        original & u16::from(flag),
        0,
        "the committed field lacks the flag"
    );
    patched[flag_word_at + 1] |= flag;
    assert_eq!(
        word_at(&patched, flag_word_at) & u16::from(flag),
        u16::from(flag)
    );
    patched
}

/// The `ACC_VOLATILE` patch (0x0040, the flag word's low byte).
fn with_volatile_int_field(class: &[u8], field_name: &str) -> Vec<u8> {
    with_patched_int_field_flag(class, field_name, 0x40)
}

/// The `ACC_FINAL` patch (0x0010, the flag word's low byte). No legal Java program assigns a
/// final field twice, so a postfix window over one is never a `javac` product — the gate owes it
/// the same refusal the verifier-valid bytes still carry.
fn with_final_int_field(class: &[u8], field_name: &str) -> Vec<u8> {
    with_patched_int_field_flag(class, field_name, 0x10)
}

fn jar_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(STORE))
                .start()
                .expect("the fixture entry starts");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).expect("the fixture entry writes");
            let (_, descriptor) = writer.finish().expect("the fixture entry closes");
            entry
                .finish(descriptor)
                .expect("the fixture entry finishes");
        }
        archive.finish().expect("the fixture archive finishes");
    }
    output.into_inner()
}

// ---------------------------------------------------------------------------------------------
// The javac replay scratch (the committed JDK fixture suites' own scratch shape).
// ---------------------------------------------------------------------------------------------

struct Scratch(PathBuf);

static SCRATCH: AtomicU64 = AtomicU64::new(0);

impl Scratch {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-s43-sugar-gate-{}-{label}-{}-{stamp}",
            std::process::id(),
            SCRATCH.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&path).expect("the scratch directory is created");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile(dir: &Path, files: &[&str]) {
    let output = Command::new("javac")
        .args(["-Xlint:-options", "--release", "8", "-g:none", "-d"])
        .arg(dir)
        .args(files.iter().map(|name| dir.join(name)))
        .output()
        .expect("javac is available");
    assert!(
        output.status.success(),
        "javac refused the probe subject:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn execute(dir: &Path, class: &str) -> String {
    let output = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(dir)
        .arg(class)
        .output()
        .expect("java is available");
    assert!(
        output.status.success(),
        "verified execution failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the runner output is UTF-8")
}

// ---------------------------------------------------------------------------------------------
// The probes.
// ---------------------------------------------------------------------------------------------

/// The volatile flag does not change the compound value presentation: the patched and committed
/// fixtures present the same bodies, the engine's field facts carry the flag, and the compound
/// sugar keeps the bytecode's own access counts (one receiver evaluation, one RHS evaluation, one
/// field read, one field write) — a `+=` over either flag is the same one-read, one-write program
/// the bytecode is, so the sugar is no relaxation here. The postfix old-value chains, whose
/// spelled text cannot keep the bytecode's own read count, are the next test's cell.
#[test]
fn volatile_value_fields_present_the_compound_sugar_unmoved() {
    // The compound pair: the same probe jar is presented twice, once with the committed
    // `CompoundBox` and once with the volatile-patched one.
    let committed = open(&jar_of(&[
        (b"CompoundProbe.class", PROBE),
        (b"CompoundBox.class", BOX),
    ]));
    let patched_box = with_volatile_int_field(BOX, "value");
    let patched = open(&jar_of(&[
        (b"CompoundProbe.class", PROBE),
        (b"CompoundBox.class", &patched_box),
    ]));

    let patched_box_report = present_jar(&patched, "CompoundBox");
    assert!(
        field_declaration(&patched_box_report, "value").contains("volatile"),
        "the patched presentation's own field facts carry the flag: {:?}",
        field_declaration(&patched_box_report, "value")
    );
    assert!(
        !field_declaration(&present_jar(&committed, "CompoundBox"), "value").contains("volatile"),
        "the committed fixture spells no volatile flag: {:?}",
        field_declaration(&present_jar(&committed, "CompoundBox"), "value")
    );

    for name in ["field", "fieldSnapshot", "array", "arraySnapshot"] {
        let committed_body = body_of(&present_jar(&committed, "CompoundProbe"), name);
        let patched_body = body_of(&present_jar(&patched, "CompoundProbe"), name);
        assert_eq!(
            committed_body, patched_body,
            "`{name}`: the volatile flag moved the presentation:\ncommitted:\n{committed_body}\n\
             patched:\n{patched_body}"
        );
    }

    // The compound sugar's own counts, on the volatile field: one receiver evaluation, one RHS
    // evaluation, one field read and one field write — the bytecode's own counts.
    for (name, receiver, rhs) in [
        ("field", "receiver()", "rhs(2)"),
        ("fieldSnapshot", "receiver()", "rhsFieldMutation()"),
    ] {
        let body = body_of(&present_jar(&patched, "CompoundProbe"), name);
        assert!(
            body.contains(&format!("{receiver}.value += {rhs};")),
            "`{name}` is not the compound sugar over the volatile field:\n{body}"
        );
        assert_eq!(
            body.matches(receiver).count(),
            1,
            "`{name}` evaluates the receiver twice:\n{body}"
        );
        assert_eq!(
            body.matches(rhs).count(),
            1,
            "`{name}` evaluates the right-hand side twice:\n{body}"
        );
    }
    // The same-run array members stay the sugar: the exclusion is no blanket refusal.
    for (name, index, rhs) in [
        ("array", "index()", "rhs(4)"),
        ("arraySnapshot", "index()", "rhsArrayMutation()"),
    ] {
        let body = body_of(&present_jar(&patched, "CompoundProbe"), name);
        assert!(
            body.contains(&format!("data[{index}] += {rhs};")),
            "`{name}` lost the compound sugar control:\n{body}"
        );
    }
}

/// The postfix old-value snapshot chains keep their sugar only where the class's own field table
/// states the target as neither `volatile` nor `final` (the suffix value chain's flag gate):
///
/// * the **return-position** chain (`Bump.post`/`Bump.pre`, the committed fixtures' `int saved0 =
///   this.n; return this.n++;`) spells the field twice against the bytecode's one `getfield` —
///   under `volatile` a concurrent write lands between the two reads, and a `final` field takes
///   no second assignment in any legal Java program. The gate refuses the sugar: `post` quotes
///   the whole window as one physical interval, `pre` presents the honest saved-value chain the
///   ordinary statements spell (one read, one write);
/// * the **consumer-position** chains (`AD.add`'s `elems[size++] = t` over the instance field,
///   `IX.fieldWrite`/`IX.fieldRead` over the static one) refuse the same way, presenting the
///   receiver, the old value and the update as their own statements;
/// * the committed presentations — the sugar with its saved local — stand unchanged as the
///   same-run controls, and the field facts carry the patched flag either way.
#[test]
fn volatile_and_final_postfix_value_chains_refuse_the_sugar() {
    // The controls: the committed `Bump` keeps the two-read chain the return-position proof
    // spells, `AD`/`IX` keep the consumer-position sugars.
    let committed_bump = open(BUMP);
    let committed_bump_report = present_class(&committed_bump, "Bump");
    let post = body_of(&committed_bump_report, "post");
    assert!(
        post.contains("int saved0 = this.n;") && post.contains("return this.n++;"),
        "`post` is not the old-value snapshot chain:\n{post}"
    );
    let pre = body_of(&committed_bump_report, "pre");
    assert!(
        pre.contains("int saved0 = this.n + 1;") && pre.contains("return ++this.n;"),
        "`pre` is not the pre-increment snapshot chain:\n{pre}"
    );
    let committed_ad = open(AD);
    assert!(
        body_of(&present_class(&committed_ad, "AD"), "add")
            .contains("this.elems[this.size++] = arg1;"),
        "`AD.add` lost the consumer-position snapshot sugar:\n{}",
        body_of(&present_class(&committed_ad, "AD"), "add")
    );
    let committed_ix = open(IX);
    let committed_ix_report = present_class(&committed_ix, "IX");
    assert!(
        body_of(&committed_ix_report, "fieldWrite").contains("IX.arr[IX.idx++] = 20;")
            && body_of(&committed_ix_report, "fieldRead").contains("return IX.arr[IX.idx--];"),
        "the static consumer-position snapshots moved:\n{}\n{}",
        body_of(&committed_ix_report, "fieldWrite"),
        body_of(&committed_ix_report, "fieldRead")
    );

    // The return-position flag gate, on the `volatile` patch: the field facts carry the flag,
    // `post` quotes the whole window (the sugar's own refusal record) and `pre` spells the
    // faithful chain — one read, one write, the bytecode's own counts.
    let volatile_bump = open(&with_volatile_int_field(BUMP, "n"));
    let volatile_bump_report = present_class(&volatile_bump, "Bump");
    assert_eq!(
        field_declaration(&volatile_bump_report, "n"),
        "volatile int n",
        "the patched presentation's own field facts carry the flag"
    );
    let volatile_post = body_of(&volatile_bump_report, "post");
    assert!(
        volatile_post.contains("// @bytecode 0 1 2 5 6 7 8 11")
            && volatile_post.contains(
                "the old-value update ending at BCI 11 has no complete same-target, \
                 single-consumer, same-handler and evaluation-order proof"
            ),
        "`post` did not quote the refused window:\n{volatile_post}"
    );
    assert!(
        !volatile_post.contains("this.n") && !volatile_post.contains("saved0"),
        "`post` still spells the volatile field's update as text:\n{volatile_post}"
    );
    let volatile_pre = body_of(&volatile_bump_report, "pre");
    let volatile_pre_statements = volatile_pre
        .lines()
        .map(str::trim)
        .filter(|line| line.ends_with(';'))
        .collect::<Vec<_>>();
    assert_eq!(
        volatile_pre_statements,
        [
            "int saved0 = this.n + 1;",
            "this.n = saved0;",
            "return saved0;"
        ],
        "`pre` is not the faithful saved-value chain:\n{volatile_pre}"
    );
    assert!(
        !volatile_pre.contains("++"),
        "`pre` kept an increment spelling over the volatile field:\n{volatile_pre}"
    );

    // The same gate on the `final` patch: no legal Java program performs the update at all, so
    // the refusals match the volatile ones statement for statement.
    let final_bump = open(&with_final_int_field(BUMP, "n"));
    let final_bump_report = present_class(&final_bump, "Bump");
    assert_eq!(
        field_declaration(&final_bump_report, "n"),
        "final int n",
        "the patched presentation's own field facts carry the flag"
    );
    assert_eq!(
        body_of(&final_bump_report, "post"),
        body_of(&volatile_bump_report, "post"),
        "`final` did not refuse the return-position window the way `volatile` did"
    );
    assert_eq!(
        body_of(&final_bump_report, "pre"),
        body_of(&volatile_bump_report, "pre"),
        "`final` did not refuse the pre-increment chain the way `volatile` did"
    );

    // The consumer-position flag gate, on the instance field: the receiver, the old value and
    // the update stand as their own statements — one read of `size`, one write.
    let volatile_ad = open(&with_volatile_int_field(AD, "size"));
    let volatile_ad_report = present_class(&volatile_ad, "AD");
    assert!(
        field_declaration(&volatile_ad_report, "size").contains("volatile"),
        "the patched presentation's own field facts carry the flag: {:?}",
        field_declaration(&volatile_ad_report, "size")
    );
    let volatile_add = body_of(&volatile_ad_report, "add");
    let volatile_add_statements = volatile_add
        .lines()
        .map(str::trim)
        .filter(|line| line.ends_with(';'))
        .collect::<Vec<_>>();
    assert_eq!(
        volatile_add_statements,
        [
            "java.lang.Object[] saved0 = this.elems;",
            "int saved1 = this.size;",
            "this.size = saved1 + 1;",
            "saved0[saved1] = arg1;",
            "return;",
        ],
        "`AD.add` is not the faithful saved-value chain over the volatile field:\n{volatile_add}"
    );
    assert!(
        !volatile_add.contains("++"),
        "`AD.add` kept an increment spelling over the volatile field:\n{volatile_add}"
    );

    // The consumer-position flag gate, on the static field: the same chain, spelled with the
    // class's own name — one read of `idx`, one write, on both the write and the read side.
    let volatile_ix = open(&with_volatile_int_field(IX, "idx"));
    let volatile_ix_report = present_class(&volatile_ix, "IX");
    assert!(
        field_declaration(&volatile_ix_report, "idx").contains("volatile"),
        "the patched presentation's own field facts carry the flag: {:?}",
        field_declaration(&volatile_ix_report, "idx")
    );
    let volatile_field_write = body_of(&volatile_ix_report, "fieldWrite");
    let volatile_field_write_statements = volatile_field_write
        .lines()
        .map(str::trim)
        .filter(|line| line.ends_with(';'))
        .collect::<Vec<_>>();
    assert_eq!(
        volatile_field_write_statements,
        [
            "int[] saved0 = IX.arr;",
            "int saved1 = IX.idx;",
            "IX.idx = saved1 + 1;",
            "saved0[saved1] = 20;",
            "return;",
        ],
        "`IX.fieldWrite` is not the faithful saved-value chain over the volatile field:\
         \n{volatile_field_write}"
    );
    let volatile_field_read = body_of(&volatile_ix_report, "fieldRead");
    let volatile_field_read_statements = volatile_field_read
        .lines()
        .map(str::trim)
        .filter(|line| line.ends_with(';'))
        .collect::<Vec<_>>();
    assert_eq!(
        volatile_field_read_statements,
        [
            "int[] saved0 = IX.arr;",
            "int saved1 = IX.idx;",
            "IX.idx = saved1 - 1;",
            "return saved0[saved1];",
        ],
        "`IX.fieldRead` is not the faithful saved-value chain over the volatile field:\
         \n{volatile_field_read}"
    );
    assert!(
        !volatile_field_write.contains("++") && !volatile_field_read.contains("--"),
        "the static chains kept increment spellings over the volatile field:\n\
         {volatile_field_write}\n{volatile_field_read}"
    );
}

/// The monitor machinery stays its own statements: a sugar window inside a `synchronized` block is
/// refused (the honest update chain stands inside the spelled monitor region) while the same shape
/// outside one sugars, and the presentation replays to the original's answers under
/// `-Xverify:all`.
#[test]
#[ignore = "needs javac and java on PATH to compile the probe subject and replay it; run with \
            `cargo test -p jarde --test s43_s3b_sugar_gate -- --ignored`"]
fn monitor_regions_keep_sugar_windows_honest_and_replay_identically() {
    let original = Scratch::new("original");
    fs::write(
        original.path().join("MonitorSugarBoundary.java"),
        MONITOR_SOURCE,
    )
    .expect("the probe subject is written");
    fs::write(
        original.path().join("MonitorSugarRunner.java"),
        MONITOR_RUNNER,
    )
    .expect("the probe runner is written");
    compile(
        original.path(),
        &["MonitorSugarBoundary.java", "MonitorSugarRunner.java"],
    );
    let want = execute(original.path(), "MonitorSugarRunner");

    let class = fs::read(original.path().join("MonitorSugarBoundary.class"))
        .expect("javac produced the subject class");
    let snapshot = open(&class);
    let report = present_class(&snapshot, "MonitorSugarBoundary");
    assert!(
        header_of(&report).starts_with("public final class MonitorSugarBoundary"),
        "the presentation states the subject's own header:\n{}",
        header_of(&report)
    );

    // The control: the same instance-field shape outside a monitor region is the unit sugar.
    let outside = body_of(&report, "incrementOutside");
    assert!(
        outside.contains("this.plain++;"),
        "`incrementOutside` lost the unit sugar control:\n{outside}"
    );

    // Inside a monitor region the two sugar slices split exactly as their own admission rules
    // say: the statement-unit slice refuses a window whose handler set is not empty, so `plain++`
    // is not spelled; the compound receiver-copy slice absorbs only the field's own window (no
    // monitor machinery inside it), so the update stands as `+=` **inside** the spelled region —
    // nothing crosses the monitor boundary, and the replay below pins the behavior.
    let inside = body_of(&report, "incrementInside");
    assert!(
        inside.contains("synchronized (MonitorSugarBoundary.LOCK) {")
            && inside.contains("this.plain += 1;"),
        "`incrementInside` did not keep the spelled monitor with the update inside it:\n{inside}"
    );
    assert!(
        !inside.contains("++"),
        "`incrementInside` claimed the unit-postfix form inside the monitor region:\n{inside}"
    );
    let inside_and_read = body_of(&report, "incrementInsideAndRead");
    assert!(
        inside_and_read.contains("synchronized (MonitorSugarBoundary.LOCK) {")
            && inside_and_read.contains("this.plain += 1;")
            && inside_and_read.contains("return this.plain;")
            && !inside_and_read.contains("++"),
        "`incrementInsideAndRead` did not keep the spelled monitor with the update and the read \
         in their places:\n{inside_and_read}"
    );
    let compound = body_of(&report, "compoundInside");
    assert!(
        compound.contains("synchronized (MonitorSugarBoundary.LOCK) {")
            && compound.contains("this.plain += 2;"),
        "`compoundInside` did not keep the spelled monitor with the compound update inside it:\n\
         {compound}"
    );

    // The replay: the stripped presentation answers exactly what the original class answers.
    let generated = Scratch::new("generated");
    let stripped: String = report
        .text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(generated.path().join("MonitorSugarBoundary.java"), stripped)
        .expect("the presentation is written");
    fs::write(
        generated.path().join("MonitorSugarRunner.java"),
        MONITOR_RUNNER,
    )
    .expect("the probe runner is written");
    compile(
        generated.path(),
        &["MonitorSugarBoundary.java", "MonitorSugarRunner.java"],
    );
    let got = execute(generated.path(), "MonitorSugarRunner");
    assert_eq!(
        got, want,
        "the monitor-region presentation changed behavior"
    );
    assert_eq!(
        want, "outside=1\ninside=1\ninsideRead=1\ncompound=2\n",
        "the frozen monitor answers drifted"
    );
}
