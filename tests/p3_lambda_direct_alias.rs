//! A plain direct call of the synthetic lambda donor keeps pointing at that donor after the
//! class assembly aliases the donor's declaration (`present-proved-java-structure` 5.2, P06).
//! Fixture `tests/fixtures/p3-lambda-direct-alias/`: `Owner.direct` `invokestatic`s the same
//! `lambda$build$0(II)I` the indy in `Owner.build` uses, while `callOverload` calls the
//! non-synthetic `lambda$build$0(JJ)J` and `callOther` calls `Other.lambda$build$0(II)I`.
//!
//! All three classes are presented by the public `Engine` from the frozen plain JAR. The emitted
//! declarations and calls are read from the assembled class text (`ClassSourceReport::text`);
//! `methods[]` is used only for the physical identities and flags. The donor's declared name must
//! be a javac-never-synthesized alias that `direct` and the arrow in `build` agree on (a proved
//! block body may replace the forwarding arrow; the aliased declaration stays); the two controls
//! keep their own targets. The frozen classes with the original driver and the full Jarde source
//! with the same driver must run identically under `-Xverify:all`.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/p3-lambda-direct-alias"
);
const OWNER: &[u8] = include_bytes!("fixtures/p3-lambda-direct-alias/v8/probe3/Owner.class");
const OTHER: &[u8] = include_bytes!("fixtures/p3-lambda-direct-alias/v8/probe3/Other.class");
const OP: &[u8] = include_bytes!("fixtures/p3-lambda-direct-alias/v8/probe3/Op.class");
const DRIVER: &str = include_str!("fixtures/p3-lambda-direct-alias/Driver.java");

const DONOR: &str = "lambda$build$0";
/// Literal fragments that only the named member's body contains, in the assembled text.
const DONOR_BODY: &str = "\"start:\"";
const OVERLOAD_BODY: &str = "\"overload\"";
const OTHER_BODY: &str = "1000 +";

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are bounded")
}

fn spelling(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

// ---- assembled class text ---------------------------------------------------------------

/// The member block of the assembled class text whose declaration line contains `declared`
/// (e.g. ` direct(`): from that line to the matching one-level closing brace.
fn block_declared(class_text: &str, declared: &str, what: &str) -> String {
    let lines: Vec<&str> = class_text.lines().collect();
    let start = lines
        .iter()
        .position(|line| {
            line.ends_with('{') && line.contains(declared) && !line.trim_start().starts_with("//")
        })
        .unwrap_or_else(|| {
            panic!("alias: no declaration line containing `{declared}` ({what})\n{class_text}")
        });
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| **line == "    }")
        .map(|(index, _)| index)
        .unwrap_or_else(|| {
            panic!("alias: the block of `{declared}` does not close at member depth\n{class_text}")
        });
    lines[start..=end].join("\n")
}

/// The member block whose body contains `token`: the declaration above the **last** line holding
/// it (a body inlined into `build` may repeat the donor's statements earlier in the class).
fn block_with_body(class_text: &str, token: &str, what: &str) -> String {
    let position = class_text.rfind(token).unwrap_or_else(|| {
        panic!("alias: no assembled member body contains `{token}` ({what})\n{class_text}")
    });
    let before = &class_text[..position];
    let start = before
        .lines()
        .rev()
        .position(|line| {
            line.starts_with("    ") && !line.starts_with("     ") && line.ends_with('{')
        })
        .map(|from_end| before.lines().count() - from_end - 1)
        .unwrap_or_else(|| {
            panic!("alias: no member declaration above the body of {what}\n{class_text}")
        });
    let lines: Vec<&str> = class_text.lines().collect();
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| **line == "    }")
        .map(|(index, _)| index)
        .unwrap_or_else(|| {
            panic!(
                "alias: the block containing `{token}` does not close at member depth\n{class_text}"
            )
        });
    lines[start..=end].join("\n")
}

/// The name the assembled text declares for the block starting at `block`'s first line.
fn name_of(block: &str) -> String {
    let open = block
        .find('(')
        .expect("a member block starts with its declaration");
    let name: String = block[..open]
        .chars()
        .rev()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '$')
        .collect();
    name.chars().rev().collect()
}

// ---- physical reports --------------------------------------------------------------------

fn physical(method: &ClassSourceMethod) -> String {
    format!(
        "{}{}",
        spelling(method.item.name.raw().0.as_slice()),
        spelling(method.item.descriptor.raw().0.as_slice())
    )
}

fn method<'a>(
    report: &'a ClassSourceReport,
    name: &str,
    descriptor: &str,
) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0.as_slice() == name.as_bytes()
                && method.item.descriptor.raw().0.as_slice() == descriptor.as_bytes()
        })
        .unwrap_or_else(|| {
            let present: Vec<String> = report.methods.iter().map(physical).collect();
            panic!(
                "scope: no method {name}{descriptor}; present: {present:?}\n{}",
                report.text
            )
        })
}

fn present(snapshot: &ArtifactSnapshot, internal: &str) -> ClassSourceReport {
    let request = class_source_request(snapshot, internal, EnvironmentPolicy::PlainJar);
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            &RecoveryEvidenceRequest::essential(),
            &mut budget(),
        )
        .unwrap_or_else(|error| panic!("scope: {internal} request fails: {error:?}"))
    {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => {
            panic!("scope: {internal} is ambiguous: {candidates:?}")
        }
        OperationOutcome::Incomplete(reason) => {
            panic!("scope: {internal} is incomplete: {reason:?}")
        }
    }
}

// ---- JDK ---------------------------------------------------------------------------------

fn javac(dir: &Path, classpath: Option<&Path>, sources: &[PathBuf], stage: &str) {
    let mut command = Command::new(java_tool("javac"));
    command.args(["--release", "8", "-g"]);
    if let Some(classpath) = classpath {
        command.arg("-cp").arg(classpath);
    }
    let output = command
        .arg("-d")
        .arg(dir)
        .args(sources)
        .output()
        .unwrap_or_else(|error| panic!("{stage}: JDK javac starts: {error}"));
    assert!(
        output.status.success(),
        "{stage}: javac --release 8 rejected the sources\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_driver(classpath: impl AsRef<OsStr>, main: &str, stage: &str) -> String {
    let run = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg(main)
        .output()
        .unwrap_or_else(|error| panic!("{stage}: JDK java starts: {error}"));
    let stdout = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(
        run.status.success(),
        "{stage}: the program failed verification or execution\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    stdout
}

fn join_classpath(parts: &[PathBuf]) -> OsString {
    std::env::join_paths(parts).expect("the classpath joins")
}

#[test]
fn direct_call_of_the_donor_follows_its_aliased_declaration() {
    let frozen = PathBuf::from(FIXTURE).join("v8");

    // The frozen classes with the original driver: the behaviour the Jarde source must reproduce.
    let original = ScratchDir::new("p3-lambda-direct-alias-original");
    let driver = original.path().join("probe3/Driver.java");
    fs::create_dir_all(driver.parent().expect("driver parent"))
        .expect("the original directory is created");
    fs::write(&driver, DRIVER).expect("the driver source is written");
    javac(
        original.path(),
        Some(&frozen),
        std::slice::from_ref(&driver),
        "compile (original driver)",
    );
    let expected = run_driver(
        join_classpath(&[frozen, original.path().to_path_buf()]),
        "probe3.Driver",
        "original",
    );

    let jar = store_jar(&[
        (b"probe3/Owner.class".as_slice(), OWNER),
        (b"probe3/Other.class".as_slice(), OTHER),
        (b"probe3/Op.class".as_slice(), OP),
    ]);
    let snapshot = open_snapshot(jar);
    let owner = present(&snapshot, "probe3/Owner");
    let other = present(&snapshot, "probe3/Other");
    let op = present(&snapshot, "probe3/Op");

    // Physical identities and flags survive the presentation whatever names the source uses.
    let donor = method(&owner, DONOR, "(II)I");
    assert_eq!(
        (
            donor.item.identity.name.0.as_slice(),
            donor.item.identity.descriptor.0.as_slice()
        ),
        (DONOR.as_bytes(), &b"(II)I"[..]),
        "scope: the donor's physical identity"
    );
    assert_ne!(
        donor.item.access_flags & 0x1000,
        0,
        "scope: the donor is reported synthetic"
    );
    let overload = method(&owner, DONOR, "(JJ)J");
    assert_eq!(
        overload.item.access_flags & 0x1000,
        0,
        "scope: the overload is reported non-synthetic"
    );
    let other_method = method(&other, DONOR, "(II)I");
    assert_eq!(
        other_method.item.access_flags & 0x1000,
        0,
        "scope: Other's method is reported non-synthetic"
    );
    assert_ne!(
        other.class, owner.class,
        "scope: the other owner is a different physical class"
    );
    let _ = op.declaration.as_ref().expect("scope: Op declares itself");

    // Emitted declarations, read from the assembled class text.
    let donor_block = block_with_body(&owner.text, DONOR_BODY, "the donor");
    let donor_alias = name_of(&donor_block);
    let overload_block = block_with_body(&owner.text, OVERLOAD_BODY, "the overload");
    let overload_name = name_of(&overload_block);
    let other_block = block_with_body(&other.text, OTHER_BODY, "Other's method");
    let other_name = name_of(&other_block);

    // The alias condition: `build` holds a lambda, so the donor's raw `lambda$…` name cannot be
    // compiled beside it; the donor's declaration must use another name (the established
    // `<raw>$jarde` alias still starts with `lambda$`, so the check is inequality with the raw
    // name `DONOR`, which `methods[]` already established), and `direct` must call that alias.
    assert_ne!(
        donor_alias, DONOR,
        "alias: the donor `{DONOR}(II)I` is declared under its raw name beside the lambda in `build`:\n{}",
        donor_block
    );
    let direct_block = block_declared(&owner.text, " direct(", "`direct`");
    assert!(
        direct_block.contains(&format!("{donor_alias}(")),
        "alias: `direct` must call the donor's alias `{donor_alias}`:\n{direct_block}"
    );
    assert!(
        !direct_block.contains(&format!("{DONOR}(")),
        "alias: `direct` still calls the physical name `{DONOR}`:\n{direct_block}"
    );
    let build_block = block_declared(&owner.text, " build(", "`build`");
    assert!(
        build_block.contains(&format!("{donor_alias}(")) || build_block.contains("-> {"),
        "alias: `build` must forward to `{donor_alias}` or present the proved body as a block:\n{build_block}"
    );
    assert!(
        !build_block.contains(&format!("{DONOR}(")),
        "alias: `build` still forwards to the physical name `{DONOR}`:\n{build_block}"
    );

    // Controls keep their own targets: the overload's declaration and the other owner's method.
    let call_overload_block = block_declared(&owner.text, " callOverload(", "`callOverload`");
    assert!(
        call_overload_block.contains(&format!("{overload_name}(")),
        "control: `callOverload` must call the overload as declared (`{overload_name}`):\n{call_overload_block}\noverload:\n{overload_block}"
    );
    let call_other_block = block_declared(&owner.text, " callOther(", "`callOther`");
    assert!(
        call_other_block.contains(&format!("Other.{other_name}(")),
        "control: `callOther` must call `probe3.Other.{other_name}`:\n{call_other_block}\nother:\n{other_block}"
    );

    // The whole presented family compiles with the same driver and runs identically.
    let emitted = ScratchDir::new("p3-lambda-direct-alias-jarde");
    let mut sources = Vec::new();
    for (path, report) in [
        ("probe3/Owner.java", &owner),
        ("probe3/Other.java", &other),
        ("probe3/Op.java", &op),
    ] {
        let file = emitted.path().join(path);
        fs::create_dir_all(file.parent().expect("the emitted source has a parent"))
            .expect("the emitted directory is created");
        fs::write(&file, &report.text).expect("the recovered source is written");
        sources.push(file);
    }
    let driver = emitted.path().join("probe3/Driver.java");
    fs::write(&driver, DRIVER).expect("the driver source is written");
    sources.push(driver);
    javac(emitted.path(), None, &sources, "compile (jarde source)");
    let actual = run_driver(emitted.path(), "probe3.Driver", "same output (jarde)");
    assert_eq!(
        actual, expected,
        "same output (jarde): the recompiled family must behave exactly as the frozen classes"
    );
}

/// For this javac input, Code is the method's sole attribute and follows its
/// four u2 header fields. Locate the record by raw identity before setting its flag.
fn mark_synthetic(bytes: &mut [u8], name: &str, descriptor: &str) {
    let facts = class_facts(bytes, &mut budget()).expect("original class facts");
    let donor = facts
        .methods
        .iter()
        .find(|m| {
            m.name.raw().0 == name.as_bytes() && m.descriptor.raw().0 == descriptor.as_bytes()
        })
        .expect("physical donor");
    let [code] = donor.attributes.as_slice() else {
        panic!("expected exactly one method attribute");
    };
    assert_eq!(code.name.raw().0, b"Code");
    let flags_offset = usize::try_from(code.span.start).unwrap() - 8;
    let original = &mut bytes[flags_offset..flags_offset + 2];
    assert_eq!(original, donor.access_flags.to_be_bytes());
    assert_eq!(donor.access_flags & 0x1000, 0);
    original.copy_from_slice(&(donor.access_flags | 0x1000).to_be_bytes());
}

fn instructions(bytes: &[u8], name: &str, descriptor: &str) -> Vec<InstructionFact> {
    inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes::from_unicode(name),
            descriptor: JvmBytes::from_unicode(descriptor),
        },
        &mut budget(),
    )
    .expect("method bytecode")
    .instructions
}

fn exercise_overlap(make: &str, donor: &str, dividend: u32, n: u32, prefix: &str) -> (u32, u32) {
    const A_DESCRIPTOR: &str = "()Ljava/util/function/IntUnaryOperator;";
    let original = ScratchDir::new("p3-lambda-overlap-original");
    let input = format!(
        r#"
import java.util.function.IntUnaryOperator;
interface Factory {{ IntUnaryOperator get(); }}
public class Probe {{
    static int seen;
    public static Factory {make}(int n) {{
        {prefix}
        seen = {donor}(n);
        return () -> Probe::{donor};
    }}
    private static int {donor}(int n) {{
        try {{ return {dividend} / n; }} catch (ArithmeticException ex) {{ return 0; }}
    }}
    public static IntUnaryOperator independent() {{
        return n -> {{ try {{ return 12 / n; }} catch (ArithmeticException ex) {{ return 0; }} }};
    }}
}}
"#
    );
    let driver = format!(
        r#"
class Runner {{
    public static void main(String[] args) {{
        System.out.println(Probe.{make}({n}).get().applyAsInt({dividend} / 2) + ":" + Probe.seen);
        System.out.println(Probe.{make}(0).get().applyAsInt(0) + ":" + Probe.seen);
        if (Probe.independent().applyAsInt(3) != 4) throw new AssertionError();
    }}
}}
"#
    );
    common::compile_java8(
        original.path(),
        &[("Probe.java", &input), ("Runner.java", &driver)],
        false,
    );
    let probe_class = original.path().join("Probe.class");
    let mut probe = fs::read(&probe_class).expect("compiled Probe");
    mark_synthetic(&mut probe, donor, "(I)I");
    fs::write(probe_class, &probe).expect("patched Probe");
    let expected = run_driver(original.path(), "Runner", "original overlapping companions");
    assert_eq!(expected, "2:4\n0:0\n");

    let facts = class_facts(&probe, &mut budget()).expect("patched class facts");
    let pool = &facts.constant_pool;
    let bootstrap = facts
        .attributes
        .iter()
        .find(|a| a.name.raw().0 == b"BootstrapMethods")
        .expect("class bootstrap attribute");
    let bootstrap =
        bootstrap_methods(&probe, bootstrap, pool, &mut budget()).expect("bootstrap rows");
    let cp = |index| &cp_entry(pool, index).expect("constant pool entry").kind;
    let target = |index| {
        let CpEntryKind::MethodRef {
            owner,
            name,
            descriptor,
            ..
        } = cp(index)
        else {
            panic!("expected a method reference");
        };
        assert_eq!(owner.0, b"Probe");
        (name.to_unicode().unwrap(), descriptor.to_unicode().unwrap())
    };
    let indy = |body: &[InstructionFact]| {
        let [site] = body.iter().filter(|i| i.opcode == 0xba).collect::<Vec<_>>()[..] else {
            panic!("expected one invokedynamic");
        };
        let CpEntryKind::InvokeDynamic {
            bootstrap_method_attr_index,
            ..
        } = cp(site.constant_pool_index.unwrap())
        else {
            panic!("expected invokedynamic constant");
        };
        let implementation = bootstrap[usize::from(*bootstrap_method_attr_index)].arguments[1];
        let CpEntryKind::MethodHandle {
            reference_kind: 6,
            reference_index,
        } = cp(implementation)
        else {
            panic!("expected a static implementation method handle");
        };
        (site.bci, target(*reference_index))
    };
    let make_body = instructions(&probe, make, "(I)LFactory;");
    let (make_site, (outer_helper, descriptor)) = indy(&make_body);
    assert_eq!(descriptor, A_DESCRIPTOR);
    let (inner_site, target_b) = indy(&instructions(&probe, &outer_helper, A_DESCRIPTOR));
    let donor_identity = (donor.to_owned(), "(I)I".to_owned());
    assert_eq!(target_b, donor_identity);
    let direct = make_body
        .iter()
        .find(|i| i.opcode == 0xb8 && target(i.constant_pool_index.unwrap()) == donor_identity)
        .expect("make also has an ordinary invokestatic to B");

    let factory = fs::read(original.path().join("Factory.class")).expect("compiled Factory");
    let snapshot = open_snapshot(store_jar(&[
        (b"Probe.class", &probe),
        (b"Factory.class", &factory),
    ]));
    let report = common::recover_class_source(
        &snapshot,
        "Probe",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut budget(),
    );
    let essential = present(&snapshot, "Probe");
    assert_eq!(essential.text, report.text);
    assert_eq!(
        essential.class_map.state(),
        &ClassSourceMapState::NotRequested
    );
    assert!(essential.class_map.gaps().is_empty());
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert_eq!(
        report.class_map.state(),
        &ClassSourceMapState::Partial {
            reason: "projected_method_body_unmapped".to_owned(),
            omitted_records: 0,
        }
    );
    let b_alias = format!("{donor}$jarde");
    assert!(
        !report.text.contains(&b_alias),
        "B's rejected alias leaked:\n{}",
        report.text
    );
    assert!(report.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == "lambda_helper_projection_refused"
            && diagnostic.message.contains(&format!("{donor:?}"))
            && diagnostic
                .message
                .contains("one re-emission cannot compose")
    }));
    let b = method(&report, donor, "(I)I");
    assert_ne!(b.item.access_flags & 0x1000, 0);
    assert!(report.text.contains(&b.text));
    assert!(
        !report
            .projection_inputs
            .omitted_methods
            .contains(&b.item.index)
    );
    assert!(
        !report
            .projection_inputs
            .member_texts
            .iter()
            .any(|entry| entry.member == b.item.index)
    );
    assert!(
        !report
            .projection_inputs
            .markers
            .iter()
            .any(|marker| marker.contains(&format!("{donor:?}")))
    );
    let a_alias = format!("{outer_helper}$jarde");
    assert_eq!(
        report.class_map.digest(),
        *blake3::hash(report.text.as_bytes()).as_bytes()
    );
    let (_, (independent_helper, independent_descriptor)) =
        indy(&instructions(&probe, "independent", A_DESCRIPTOR));
    let gaps = report.class_map.gaps();
    assert_eq!(gaps.len(), 4, "{gaps:?}");
    let has_body_origin = |physical: &ClassSourceMethod| {
        report.class_map.records().iter().any(|record| {
            record.kind == MemberFamilyDerivedKind::MethodBodyOrigin
                && record.anchors.iter().any(|anchor| {
                    matches!(anchor, MemberFamilyPhysicalAnchor::MethodPoint { method, .. }
                        if method == &physical.item.identity)
                })
        })
    };
    assert!(
        has_body_origin(b),
        "the untouched donor keeps its body origins"
    );
    assert!(has_body_origin(method(&report, "<init>", "()V")));
    for (name, descriptor) in [
        (make, "(I)LFactory;"),
        (outer_helper.as_str(), A_DESCRIPTOR),
        ("independent", A_DESCRIPTOR),
        (independent_helper.as_str(), independent_descriptor.as_str()),
    ] {
        let method = method(&report, name, descriptor);
        let anchor = MemberFamilyPhysicalAnchor::MethodSignature {
            method: method.item.identity.clone(),
        };
        assert!(
            gaps.iter().any(|gap| {
                gap.kind == ClassSourceMapGapKind::ProjectedMethodBodyUnmapped
                    && gap.range.is_none()
                    && gap.anchor.as_ref() == Some(&anchor)
            }),
            "missing projected body gap for {name}: {gaps:?}"
        );
        assert!(!has_body_origin(method));
    }
    for (name, descriptor, physical_target, site) in [
        (make, "(I)LFactory;", a_alias.as_str(), make_site),
        (outer_helper.as_str(), A_DESCRIPTOR, donor, inner_site),
    ] {
        let method = method(&report, name, descriptor);
        let staged = report
            .projection_inputs
            .member_texts
            .iter()
            .find(|entry| entry.member == method.item.index)
            .expect("admitted A text belongs to the physical member");
        assert!(
            staged.text.contains(&format!("{physical_target}(")),
            "{}",
            staged.text
        );
        assert!(report.text.contains(&staged.text));
        assert!(!staged.text.contains(&b_alias));
        let anchor = MemberFamilyPhysicalAnchor::MethodSignature {
            method: method.item.identity.clone(),
        };
        assert!(
            report.class_map.metadata().iter().any(|record| {
                record.kind == ClassSourceMetadataKind::MethodDeclaration
                    && record.anchor == anchor
                    && report.text.get(record.start..record.end) == Some(staged.text.as_str())
            }),
            "metadata for {name}: {:?}",
            report.class_map.metadata()
        );
        let ClassSourceOutcome::Recovered { report: raw, .. } = &method.outcome else {
            panic!("{name} retains its physical recovery");
        };
        assert!(!raw.source_map.segments().is_empty());
        if name == make {
            let emission = staged.emission.as_ref().expect("A's site body emission");
            assert!(
                emission
                    .segments
                    .iter()
                    .any(|segment| segment.bcis.contains(&site))
            );
            assert!(emission.body.contains(&a_alias));
        } else {
            assert!(staged.emission.is_none());
            let raw_site = raw.source_map.text_of_bci(&raw.text, site);
            assert!(
                raw_site.iter().any(|text| text.contains(donor)),
                "{raw_site:?}"
            );
            assert!(!raw_site.iter().any(|text| text.contains(&b_alias)));
        }
    }
    let outer = block_declared(
        &report.text,
        &format!(" {a_alias}("),
        "A's aliased declaration",
    );
    assert!(
        outer.contains(&format!("Probe.{donor}(")) || outer.contains(&format!("Probe::{donor}"))
    );
    assert!(!outer.contains("lambda companion call renamed at invokedynamic"));
    let make_block = block_declared(&report.text, &format!(" {make}("), "make");
    assert!(make_block.contains(&format!("{donor}(")));
    let independent = format!("{independent_helper}$jarde");
    let control = block_declared(&report.text, " independent(", "independent site");
    assert!(control.contains(&format!("{independent}(")));
    block_declared(
        &report.text,
        &format!(" {independent}("),
        "independent declaration",
    );

    let factory = present(&snapshot, "Factory");
    let emitted = ScratchDir::new("p3-lambda-overlap-jarde");
    common::compile_java8(
        emitted.path(),
        &[
            ("Probe.java", &report.text),
            ("Factory.java", &factory.text),
            ("Runner.java", &driver),
        ],
        false,
    );
    let actual = run_driver(
        emitted.path(),
        "Runner",
        "re-emitted overlapping companions",
    );
    assert_eq!(actual, expected);
    (direct.bci, make_site)
}

#[test]
fn refused_direct_alias_does_not_leak_through_another_companion() {
    let base = exercise_overlap("make", "lambda$b", 8, 2, "");
    let variant = exercise_overlap("create", "lambda$ratio", 16, 4, "seen = n;");
    assert_ne!(base.0, variant.0);
    assert_ne!(base.1, variant.1);
}

#[test]
fn two_direct_aliases_that_share_a_caller_are_refused_together() {
    let original = ScratchDir::new("p3-lambda-shared-direct-caller");
    let source = r#"
import java.util.function.IntUnaryOperator;
public class Shared {
    public static IntUnaryOperator left() { return Shared::lambda$first; }
    public static IntUnaryOperator right() { return Shared::lambda$second; }
    public static int both(int n) { return lambda$first(n) + lambda$second(n); }
    private static int lambda$first(int n) { return 8 + n; }
    private static int lambda$second(int n) { return 4 * n; }
    public static IntUnaryOperator independent() {
        return n -> { try { return 12 / n; } catch (ArithmeticException ex) { return 0; } };
    }
}
"#;
    let driver = r#"
class Runner {
    public static void main(String[] args) {
        System.out.println(Shared.both(3));
        System.out.println(Shared.left().applyAsInt(3) + Shared.right().applyAsInt(3));
        System.out.println(Shared.independent().applyAsInt(3));
    }
}
"#;
    common::compile_java8(
        original.path(),
        &[("Shared.java", source), ("Runner.java", driver)],
        false,
    );
    let class = original.path().join("Shared.class");
    let mut bytes = fs::read(&class).expect("compiled Shared");
    for donor in ["lambda$first", "lambda$second"] {
        mark_synthetic(&mut bytes, donor, "(I)I");
    }
    fs::write(class, &bytes).expect("patched Shared");
    let expected = run_driver(original.path(), "Runner", "original shared direct caller");
    assert_eq!(expected, "23\n23\n4\n");

    let snapshot = open_snapshot(store_jar(&[(b"Shared.class", &bytes)]));
    let report = present(&snapshot, "Shared");
    let conflicts = report.diagnostics.iter().filter(|diagnostic| {
        diagnostic.code == "lambda_helper_projection_refused"
            && diagnostic
                .message
                .contains("the shared member component could not stage all of its edits")
    });
    assert_eq!(conflicts.count(), 2, "{:?}", report.diagnostics);
    for (name, descriptor) in [
        ("left", "()Ljava/util/function/IntUnaryOperator;"),
        ("right", "()Ljava/util/function/IntUnaryOperator;"),
        ("both", "(I)I"),
        ("lambda$first", "(I)I"),
        ("lambda$second", "(I)I"),
    ] {
        let physical = method(&report, name, descriptor);
        assert!(report.text.contains(&physical.text));
        assert!(
            !report
                .projection_inputs
                .member_texts
                .iter()
                .any(|entry| entry.member == physical.item.index)
        );
    }
    assert_eq!(report.projection_inputs.markers.len(), 1);
    assert!(report.projection_inputs.markers[0].contains("lambda$independent$"));
    assert!(
        !report
            .text
            .contains("direct call of physical lambda helper")
    );

    let emitted = ScratchDir::new("p3-lambda-shared-direct-jarde");
    common::compile_java8(
        emitted.path(),
        &[("Shared.java", &report.text), ("Runner.java", driver)],
        false,
    );
    assert_eq!(
        run_driver(emitted.path(), "Runner", "re-emitted shared direct caller"),
        expected
    );
}
