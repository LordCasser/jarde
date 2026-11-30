//! One static member class, compiled once by Corretto 8 and once by JDK 23 `--release 8`.
//! The public class source either folds on both compilers or on neither. A fold is the
//! source spelling `static class Solo` with no leftover `M2$Solo` in non-comment text, and
//! that text recompiles and runs as `M2` under the compiler that produced the class files.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const SOURCE: &str = "\
public class M2 {
    static class Solo { int v() { return 7; } }
    public static void main(String[] a) { System.out.println(new Solo().v()); }
}
";

struct Compiler {
    label: &'static str,
    javac: PathBuf,
    java: PathBuf,
    release_8: bool,
}

fn home_from_java_home(version: &str) -> Option<PathBuf> {
    let output = Command::new("/usr/libexec/java_home")
        .args(["-v", version])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let home = PathBuf::from(text.trim());
    if home.as_os_str().is_empty() {
        None
    } else {
        Some(home)
    }
}

fn jvm_homes() -> Vec<PathBuf> {
    let mut homes = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/Library/Java/JavaVirtualMachines") {
        for entry in entries.flatten() {
            let home = entry.path().join("Contents").join("Home");
            if home.join("bin").join("javac").is_file() {
                homes.push(home);
            }
        }
    }
    homes
}

fn reject_unwanted(home: &Path) -> bool {
    let text = home.to_string_lossy();
    text.contains("homebrew")
        || text.contains("Homebrew")
        || text.contains("openjdk-17")
        || text.contains("jdk-17")
}

fn compiler(label: &'static str, env_var: &str, version: &str, release_8: bool) -> Compiler {
    let mut homes = Vec::new();
    if let Some(home) = std::env::var_os(env_var) {
        homes.push(PathBuf::from(home));
    }
    if let Some(home) = home_from_java_home(version) {
        homes.push(home);
    }
    homes.extend(jvm_homes());
    let mut seen = Vec::new();
    for home in homes {
        let javac = home.join("bin").join("javac");
        let java = home.join("bin").join("java");
        seen.push(format!(
            "{} javac={} java={}",
            home.display(),
            javac.is_file(),
            java.is_file()
        ));
        if reject_unwanted(&home) || !javac.is_file() || !java.is_file() {
            continue;
        }
        let version_text = Command::new(&java)
            .arg("-version")
            .output()
            .map(|output| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            })
            .unwrap_or_default();
        let matches = if release_8 {
            version_text.contains("23")
        } else {
            version_text.contains("1.8.0") && version_text.contains("Corretto")
        };
        if matches {
            return Compiler {
                label,
                javac,
                java,
                release_8,
            };
        }
    }
    panic!(
        "no {label} javac under /usr/libexec/java_home -v {version} or /Library/Java/JavaVirtualMachines:\n{}",
        seen.join("\n")
    );
}

fn store_jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut zip = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = zip
                .new_file(EntryPath::verbatim(name.as_bytes().to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        zip.finish().unwrap();
    }
    output.into_inner()
}

fn compile_family(compiler: &Compiler) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!(
        "jarde-m2-{}-{}",
        compiler.label,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("compilation directory");
    std::fs::write(dir.join("M2.java"), SOURCE).expect("source is written");
    let mut command = Command::new(&compiler.javac);
    if compiler.release_8 {
        command.args(["--release", "8"]);
    }
    let compiled = command
        .arg("M2.java")
        .current_dir(&dir)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "{} javac failed:\n{}",
        compiler.label,
        String::from_utf8_lossy(&compiled.stderr)
    );
    let mut entries = Vec::new();
    for name in ["M2.class", "M2$Solo.class"] {
        let path = dir.join(name);
        let bytes = std::fs::read(&path).unwrap_or_else(|_| {
            panic!(
                "{} did not emit {name} under {}",
                compiler.label,
                dir.display()
            )
        });
        entries.push((name, bytes));
    }
    let jar = store_jar(&[
        ("M2.class", &entries[0].1),
        ("M2$Solo.class", &entries[1].1),
    ]);
    let _ = std::fs::remove_dir_all(&dir);
    jar
}

fn non_comment(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn folded_source(compiler: &Compiler, jar: &[u8]) -> String {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("the normal task budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget)
        .expect("the jar opens");
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("M2"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let outcome = engine
        .class_source_with_evidence(
            std::slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        )
        .unwrap_or_else(|error| panic!("{} class source failed: {error}", compiler.label));
    let OperationOutcome::Performed(report) = outcome else {
        panic!("{} is not Performed: {outcome:?}", compiler.label);
    };
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "{} is not Complete: {:?}",
        compiler.label,
        report.execution
    );
    report.text
}

fn recompile_and_run(compiler: &Compiler, text: &str) -> String {
    let dir = std::env::temp_dir().join(format!(
        "jarde-m2-rerun-{}-{}",
        compiler.label,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("rerun directory");
    std::fs::write(dir.join("M2.java"), text).expect("folded source is written");
    let mut command = Command::new(&compiler.javac);
    if compiler.release_8 {
        command.args(["--release", "8"]);
    }
    let compiled = command
        .arg("M2.java")
        .current_dir(&dir)
        .output()
        .expect("javac recompiles");
    assert!(
        compiled.status.success(),
        "{} recompile failed:\n{}\n{text}",
        compiler.label,
        String::from_utf8_lossy(&compiled.stderr)
    );
    let run = Command::new(&compiler.java)
        .args(["-Xverify:all", "-cp", ".", "M2"])
        .current_dir(&dir)
        .output()
        .expect("java runs");
    assert!(
        run.status.success(),
        "{} run failed:\n{}",
        compiler.label,
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8(run.stdout).expect("stdout is text");
    let _ = std::fs::remove_dir_all(&dir);
    stdout
}

#[test]
#[ignore = "requires both a local JDK 8 (Corretto 8) and JDK 23 toolchain"]
fn static_member_fold_agrees_across_corretto_8_and_jdk_23() {
    let corretto = compiler("corretto8", "JARDE_JDK8_HOME", "1.8", false);
    let jdk23 = compiler("jdk23", "JARDE_JDK23_HOME", "23", true);
    let corretto_text = folded_source(&corretto, &compile_family(&corretto));
    let jdk23_text = folded_source(&jdk23, &compile_family(&jdk23));
    let corretto_body = non_comment(&corretto_text);
    let jdk23_body = non_comment(&jdk23_text);
    let corretto_folded = corretto_body.contains("static class Solo");
    let jdk23_folded = jdk23_body.contains("static class Solo");
    assert_eq!(
        corretto_folded, jdk23_folded,
        "fold presence diverges\n--- corretto8 ---\n{corretto_text}\n--- jdk23 ---\n{jdk23_text}"
    );
    if corretto_folded {
        assert!(
            !corretto_body.contains("M2$Solo"),
            "corretto8 still names M2$Solo\n{corretto_text}"
        );
        assert!(
            !jdk23_body.contains("M2$Solo"),
            "jdk23 still names M2$Solo\n{jdk23_text}"
        );
        assert_eq!(
            recompile_and_run(&corretto, &corretto_body),
            "7\n",
            "{corretto_body}"
        );
        assert_eq!(
            recompile_and_run(&jdk23, &jdk23_body),
            "7\n",
            "{jdk23_body}"
        );
    } else {
        assert!(
            corretto_body.contains("M2$Solo") && jdk23_body.contains("M2$Solo"),
            "an unfolded body dropped M2$Solo\n--- corretto8 ---\n{corretto_text}\n--- jdk23 ---\n{jdk23_text}"
        );
        let call_only = |body: &str| body.contains("new Solo(") && !body.contains("class Solo");
        assert!(
            !call_only(&corretto_body) && !call_only(&jdk23_body),
            "a call site says Solo while the declaration stays hidden\n--- corretto8 ---\n{corretto_text}\n--- jdk23 ---\n{jdk23_text}"
        );
    }
}
