//! Public Engine end-to-end verification for Part B of `recover-live-postfix-and-array-compounds`:
//! - Task 3.1: `dup2` array compound updates with postfix index/RHS (`C5::compoundIdx`,
//!   `a[i++] += a[i++]`), all 11 compound operators, all 7 primitive numeric element types
//!   (`int`/`long`/`float`/`double`/`byte`/`short`/`char`), non-compound `dup2` fallback
//!   (`ia[i++] += 1.5`, `sa[i++] += "x"`, `a[i++] = a[i++] * 2 + 3`), NPE/AIOOBE exception order,
//!   and all 5 Task 3.1 negative counterexamples.
//! - Task 3.2: Expression-position array prefix/postfix & compound updates (`a[i]++`, `a[i]--`,
//!   `++a[i]`, `--a[i]`, `(a[i] op= v)`) across Cat-1 `dup_x2` (including narrow `byte`/`short`/
//!   `char` with exact `i2b`/`i2s`/`i2c` placement) and Cat-2 `dup2_x2` Form 2 (`long`/`double`),
//!   in return, local store, call argument, and binary operand positions, plus strict
//!   evaluation-order side-effect tests (`a[i]++ + (i = 5)`, `a[i]++ + bump()`, `l[i]++ + (i = 5)`),
//!   forged missing-narrowing `++ba[i]` refusal, and metamorphic variants on BOTH Corretto 8 and
//!   JDK `--release 8` under `java -Xverify:all`.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

struct JavaToolchain {
    label: &'static str,
    javac: PathBuf,
    java: PathBuf,
    release_8_flag: bool,
}

fn available_java8_toolchains() -> Vec<JavaToolchain> {
    let mut toolchains = Vec::new();
    let corretto_home =
        Path::new("/Library/Java/JavaVirtualMachines/corretto-1.8.0_432/Contents/Home");
    if corretto_home.join("bin/javac").is_file() && corretto_home.join("bin/java").is_file() {
        toolchains.push(JavaToolchain {
            label: "corretto8",
            javac: corretto_home.join("bin/javac"),
            java: corretto_home.join("bin/java"),
            release_8_flag: false,
        });
    }
    toolchains.push(JavaToolchain {
        label: "jdk_release8",
        javac: java_tool("javac"),
        java: java_tool("java"),
        release_8_flag: true,
    });
    toolchains
}

fn compile_java_files(tc: &JavaToolchain, out_dir: &Path, sources: &[PathBuf]) {
    fs::create_dir_all(out_dir).expect("create classes dir");
    let mut cmd = Command::new(&tc.javac);
    cmd.arg("-g:none");
    if tc.release_8_flag {
        cmd.args(["--release", "8"]);
    }
    let output = cmd
        .arg("-d")
        .arg(out_dir)
        .args(sources)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", tc.javac.display()));
    assert!(
        output.status.success(),
        "{} javac failed:\nstdout:\n{}\nstderr:\n{}",
        tc.label,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_java(tc: &JavaToolchain, classpath: &Path, main_class: &str) -> String {
    let output = Command::new(&tc.java)
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(classpath)
        .arg(main_class)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", tc.java.display()));
    assert!(
        output.status.success(),
        "{} java -Xverify:all {} failed:\nstdout:\n{}\nstderr:\n{}",
        tc.label,
        main_class,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

fn collect_class_entries(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in fs::read_dir(dir).expect("read class dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_class_entries(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, fs::read(&path).expect("read class bytes")));
        }
    }
}

fn collect_java_files(dir: &Path, out: &mut Vec<(String, PathBuf, String)>) {
    for entry in fs::read_dir(dir).expect("read source dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_java_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("java") {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let text = fs::read_to_string(&path).expect("read recovered java");
            out.push((name, path, text));
        }
    }
}

fn export_jar_java8(
    jar: &[u8],
    anchor_class: &str,
    out_dir: &Path,
) -> Vec<(String, PathBuf, String)> {
    let snapshot = open_snapshot(jar.to_vec());
    let mut env =
        class_source_request(&snapshot, anchor_class, EnvironmentPolicy::PlainJar).environment;
    env.profile.java_release = 8;
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: env,
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: Some(task_limits(&[]).unwrap()),
        style: EmissionStyle::Ergonomic,
    };
    let mut budget = bulk_budget(&[]).unwrap();
    let report = Engine::new()
        .export_source_tree(slice::from_ref(&snapshot), &req, out_dir, &mut budget)
        .expect("export_source_tree succeeds");
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "export_source_tree did not complete: {:?}",
        report.execution
    );
    let mut files = Vec::new();
    collect_java_files(&out_dir.join("sources"), &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn single_class_source(class_bytes: &[u8], class_name: &str) -> ClassSourceReport {
    let snapshot = open_snapshot(class_bytes.to_vec());
    let mut req = class_source_request(&snapshot, class_name, EnvironmentPolicy::SingleClass);
    req.environment.profile.java_release = 8;
    let mut budget = task_budget(&[]).unwrap();
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &req,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .expect("class_source_with_evidence succeeds")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected outcome: {other:?}"),
    }
}

fn method_text<'a>(report: &'a ClassSourceReport, name: &str) -> &'a str {
    let m = report
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("missing method {name}"));
    &m.text
}

const ARRAY_COMPOUND_SUITE: &str = r#"package p3arr;

import java.util.Arrays;

public class ArrayCompoundSuite {
    static StringBuilder log = new StringBuilder();
    static int[] sharedInt;
    static long[] sharedLong;
    static int idxCursor;

    static void reset(int[] a, long[] l) {
        log = new StringBuilder();
        sharedInt = a;
        sharedLong = l;
        idxCursor = 0;
    }

    static int bump(int v) {
        log.append("b").append(v).append(";");
        return v;
    }

    static int[] arrInt() {
        log.append("A;");
        return sharedInt;
    }

    static long[] arrLong() {
        log.append("AL;");
        return sharedLong;
    }

    static int idx() {
        int r = idxCursor;
        log.append("I").append(r).append(";");
        return r;
    }

    static int idxInc() {
        int r = idxCursor++;
        log.append("II").append(r).append(";");
        return r;
    }

    static int rhs(int v) {
        log.append("R").append(v).append(";");
        return v;
    }

    static long rhsLong(long v) {
        log.append("RL").append(v).append(";");
        return v;
    }

    static int boom() {
        log.append("BOOM;");
        throw new IllegalStateException("rhs-boom");
    }

    // C5::compoundIdx exact pattern
    public static int[] compoundIdx(int[] a) {
        int i = 0;
        a[i++] += bump(5);
        a[i] += bump(7);
        return a;
    }

    // Postfix in BOTH prefix and RHS
    public static int bothPostfix(int[] a) {
        int i = 0;
        a[i++] += a[i++];
        return i * 100 + a[0] * 10 + a[1];
    }

    // All 11 compound operators with side-effecting arr()/idx()/rhs()
    public static void allElevenIntOps() {
        arrInt()[idx()] += rhs(10);
        arrInt()[idx()] -= rhs(3);
        arrInt()[idx()] *= rhs(4);
        arrInt()[idx()] /= rhs(2);
        arrInt()[idx()] %= rhs(17);
        arrInt()[idx()] &= rhs(0x1f);
        arrInt()[idx()] |= rhs(0x40);
        arrInt()[idx()] ^= rhs(0x05);
        arrInt()[idx()] <<= rhs(2);
        arrInt()[idx()] >>= rhs(1);
        arrInt()[idx()] >>>= rhs(1);
    }

    // All 11 long[] ops including int shift RHS for <<= / >>= / >>>=
    public static void allElevenLongOps() {
        arrLong()[idx()] += rhsLong(100L);
        arrLong()[idx()] -= rhsLong(25L);
        arrLong()[idx()] *= rhsLong(3L);
        arrLong()[idx()] /= rhsLong(2L);
        arrLong()[idx()] %= rhsLong(97L);
        arrLong()[idx()] &= rhsLong(0xffL);
        arrLong()[idx()] |= rhsLong(0x100L);
        arrLong()[idx()] ^= rhsLong(0x0fL);
        arrLong()[idx()] <<= rhs(3);
        arrLong()[idx()] >>= rhs(1);
        arrLong()[idx()] >>>= rhs(2);
    }

    // Float, double, byte, short, char compound updates (with narrow overflow truncation!)
    public static String allElementTypes(byte[] b, short[] s, char[] c, float[] f, double[] d) {
        int i = 0;
        b[i] += 10;
        b[i] -= 3;
        b[i] *= 2;
        b[i] ^= 0x55;
        b[i] <<= 1;
        b[i] >>>= 1;
        s[i] += 200;
        s[i] *= 3;
        s[i] >>= 1;
        c[i] += 5;
        c[i] ^= 1;
        f[i] += 1.5f;
        f[i] *= 2.0f;
        f[i] /= 3.0f;
        f[i] %= 2.0f;
        d[i] += 2.25;
        d[i] -= 0.5;
        d[i] *= 4.0;
        d[i] /= 3.0;
        d[i] %= 1.75;
        return b[0] + "|" + s[0] + "|" + (int) c[0] + "|" + Float.floatToRawIntBits(f[0]) + "|" + Double.doubleToRawLongBits(d[0]);
    }

    // Non-compound dup2 fallbacks with postfix index (widening int+=double, short+=double, and non-dup2)
    public static String nonCompoundFallbacks(int[] a, short[] sa) {
        int i = 0;
        a[i++] += 2.75;
        int j = 0;
        sa[j++] += 2.75;
        int k = 0;
        a[k++] = a[k++] * 2 + 3;
        return i + "," + j + "," + k + "," + Arrays.toString(a) + "," + Arrays.toString(sa);
    }

    // Negative counterexample (a): two separate evaluations WITHOUT dup2 MUST call idxInc() twice!
    public static void doubleEvalNotCompound() {
        sharedInt[idxInc()] = sharedInt[idxInc()] + 1;
    }

    // Negative counterexample (c): swapped non-commutative operand `rhs - a[i]` MUST NOT fold to `-=`!
    public static int swappedSubNotCompound(int[] a, int i, int rhs) {
        a[i] = rhs - a[i];
        return a[i];
    }

    // Negative counterexample (e): `a[i] += (i = 2)` MUST NOT collapse into `i = 2; a[i] += 2;`!
    public static String rhsLocalOverwrite(int[] a, int i) {
        a[i] += (i = 2);
        return i + ":" + Arrays.toString(a);
    }

    // Exception-order checks: NPE before RHS, AIOOBE before RHS, RHS boom after single arr/idx eval
    public static String exceptionOrders() {
        StringBuilder out = new StringBuilder();
        reset(null, null);
        try {
            arrInt()[idx()] += boom();
        } catch (Throwable t) {
            out.append("npe:").append(t.getClass().getSimpleName()).append(":").append(log).append("|");
        }
        reset(new int[] { 10 }, null);
        idxCursor = 5;
        try {
            arrInt()[idx()] += boom();
        } catch (Throwable t) {
            out.append("oob:").append(t.getClass().getSimpleName()).append(":").append(log).append("|");
        }
        reset(new int[] { 10 }, null);
        idxCursor = 0;
        try {
            arrInt()[idx()] += boom();
        } catch (Throwable t) {
            out.append("rhs:").append(t.getClass().getSimpleName()).append(":").append(log);
        }
        return out.toString();
    }

    public static void main(String[] args) {
        log = new StringBuilder();
        int[] c5 = compoundIdx(new int[] { 1, 2 });
        System.out.println("c5=" + Arrays.toString(c5) + ",log=" + log);
        System.out.println("bothPostfix=" + bothPostfix(new int[] { 3, 4 }));

        reset(new int[] { 20 }, new long[] { 50L });
        allElevenIntOps();
        System.out.println("int11=" + sharedInt[0] + ",log=" + log);

        reset(new int[] { 0 }, new long[] { 50L });
        allElevenLongOps();
        System.out.println("long11=" + sharedLong[0] + ",log=" + log);

        System.out.println("elems=" + allElementTypes(
            new byte[] { 120 },
            new short[] { 32700 },
            new char[] { 65532 },
            new float[] { 2.5f },
            new double[] { 3.5 }
        ));
        System.out.println("fallbacks=" + nonCompoundFallbacks(
            new int[] { 10, 20, 30 },
            new short[] { 4, 8 }
        ));

        reset(new int[] { 10, 20, 30 }, null);
        doubleEvalNotCompound();
        System.out.println("doubleEval=" + Arrays.toString(sharedInt) + ",log=" + log);

        System.out.println("swappedSub=" + swappedSubNotCompound(new int[] { 7 }, 0, 100));
        System.out.println("rhsOverwrite=" + rhsLocalOverwrite(new int[] { 10, 20, 30 }, 0));
        System.out.println("exc=" + exceptionOrders());
    }
}
"#;

const ARRAY_EXPR_SUITE: &str = r#"package p3expr;

import java.util.Arrays;

public class ArrayExprSuite {
    static StringBuilder log = new StringBuilder();
    static int[] sharedArr;
    static int sharedIdx;

    static int idI(int v) { log.append("i").append(v).append(";"); return v; }
    static long idL(long v) { log.append("l").append(v).append(";"); return v; }
    static double idD(double v) { log.append("d").append((int) v).append(";"); return v; }
    static float idF(float v) { log.append("f").append((int) v).append(";"); return v; }
    static byte idB(byte v) { log.append("b").append(v).append(";"); return v; }
    static short idS(short v) { log.append("s").append(v).append(";"); return v; }
    static char idC(char v) { log.append("c").append((int) v).append(";"); return v; }

    static int[] arr() { log.append("A;"); return sharedArr; }
    static int idx() { log.append("I;"); return sharedIdx; }

    static int bumpAndRead(int[] a, int i) {
        log.append("B").append(a[i]).append(";");
        a[i] += 100;
        return a[i];
    }

    // Return position: all types, post/pre/compound
    public static int retPostI(int[] a, int i) { return a[i]++; }
    public static int retDecI(int[] a, int i) { return a[i]--; }
    public static int retPreI(int[] a, int i) { return ++a[i]; }
    public static int retPreDecI(int[] a, int i) { return --a[i]; }
    public static int retCompI(int[] a, int i, int v) { return a[i] *= v; }
    public static int retDivI(int[] a, int i, int v) { return a[i] /= v; }

    public static long retPostL(long[] a, int i) { return a[i]++; }
    public static long retDecL(long[] a, int i) { return a[i]--; }
    public static long retPreL(long[] a, int i) { return ++a[i]; }
    public static long retPreDecL(long[] a, int i) { return --a[i]; }
    public static long retCompL(long[] a, int i, int s) { return a[i] <<= s; }

    public static double retPostD(double[] a, int i) { return a[i]++; }
    public static double retDecD(double[] a, int i) { return a[i]--; }
    public static double retPreD(double[] a, int i) { return ++a[i]; }
    public static double retPreDecD(double[] a, int i) { return --a[i]; }
    public static double retCompD(double[] a, int i, double v) { return a[i] += v; }

    public static float retPostF(float[] a, int i) { return a[i]++; }
    public static float retPreF(float[] a, int i) { return ++a[i]; }
    public static float retCompF(float[] a, int i, float v) { return a[i] -= v; }

    public static byte retPostB(byte[] a, int i) { return a[i]++; }
    public static byte retPreB(byte[] a, int i) { return ++a[i]; }
    public static byte retCompB(byte[] a, int i, int v) { return a[i] += v; }

    public static short retPostS(short[] a, int i) { return a[i]++; }
    public static short retPreS(short[] a, int i) { return ++a[i]; }
    public static short retCompS(short[] a, int i, int v) { return a[i] -= v; }

    public static char retPostC(char[] a, int i) { return a[i]++; }
    public static char retPreC(char[] a, int i) { return ++a[i]; }
    public static char retCompC(char[] a, int i, int v) { return a[i] ^= v; }

    // Local store, call argument, and binary operand positions across int/long/double/byte/short/char
    public static String allExprPositions(int[] ia, long[] la, double[] da, byte[] ba, short[] sa, char[] ca) {
        int i = 0;
        int s1 = ia[i]++;
        int s2 = ++ia[i];
        int s3 = (ia[i] += 5);
        int c1 = idI(ia[i]++) + (++ia[i]) + (ia[i] -= 2);

        long l1 = la[i]++;
        long l2 = ++la[i];
        long l3 = idL(la[i]--) + (--la[i]) + (la[i] += 10L);

        double d1 = da[i]++;
        double d2 = ++da[i];
        double d3 = idD(da[i]--) + (--da[i]) + (da[i] += 2.5);

        byte b1 = ba[i]++;
        byte b2 = ++ba[i];
        byte b3 = idB(ba[i]++);
        int b4 = (++ba[i]) + (ba[i] += 4);

        short sh1 = sa[i]++;
        short sh2 = idS(++sa[i]);

        char ch1 = ca[i]++;
        char ch2 = idC(++ca[i]);

        // Expression-position updates with postfix index `i++`
        int pIdx = 0;
        int pi1 = ia[pIdx++]++;
        long pl1 = ++la[pIdx++];
        int q1 = ia[0]++ / 2;
        return s1 + "," + s2 + "," + s3 + "," + c1 + "|" + l1 + "," + l2 + "," + l3 + "|"
            + d1 + "," + d2 + "," + d3 + "|" + b1 + "," + b2 + "," + b3 + "," + b4 + "|"
            + sh1 + "," + sh2 + "|" + (int) ch1 + "," + (int) ch2 + "|" + pi1 + "," + pl1 + "," + pIdx + "," + q1
            + "|" + Arrays.toString(ia) + "|" + Arrays.toString(la) + "|" + Arrays.toString(ba);
    }

    // Strict evaluation-order gates: MUST NOT reorder across local overwrite or side-effecting call!
    public static String evalOrderTraps(int[] ia, long[] la, byte[] ba) {
        int i = 1;
        int t1 = ia[i]++ + (i = 3);
        int j = 1;
        int t2 = (ia[j]++ + 1) + (j = 3);
        int k = 1;
        int t3 = ia[k]++ + bumpAndRead(ia, k);
        int m = 1;
        long t4 = la[m]++ + (m = 3);
        int n = 1;
        int t5 = ba[n]++ + (n = 3);
        return t1 + "," + i + "|" + t2 + "," + j + "|" + t3 + "|" + t4 + "," + m + "|" + t5 + "," + n
            + "|" + Arrays.toString(ia) + "|" + Arrays.toString(la) + "|" + Arrays.toString(ba);
    }

    // Aliasing and chained-postfix evaluation-order combinations
    public static String exprEvalOrderCombinations(int[] ia) {
        int v = 4;
        int t6 = ((ia[0] += v) + 1) + v++;
        int p = 0;
        int t7 = (ia[p++]++ + 1) + p++;
        int t8 = ia[0] + (++ia[0]);
        int t9 = (++ia[0]) - ia[0];
        return t6 + "," + v + "|" + t7 + "," + p + "|" + t8 + "," + t9 + "|" + Arrays.toString(ia);
    }

    // Exception-order checks for expression-position array updates
    public static String exprExceptions() {
        StringBuilder out = new StringBuilder();
        int x = 0;
        log = new StringBuilder();
        sharedArr = null;
        sharedIdx = 0;
        try {
            x = arr()[idx()]++;
            out.append(x);
        } catch (Throwable t) {
            out.append("npe:").append(t.getClass().getSimpleName()).append(":").append(log).append("|");
        }
        log = new StringBuilder();
        sharedArr = new int[] { 9 };
        sharedIdx = 4;
        try {
            x = ++arr()[idx()];
            out.append(x);
        } catch (Throwable t) {
            out.append("oob:").append(t.getClass().getSimpleName()).append(":").append(log);
        }
        return out.toString();
    }

    public static void main(String[] args) {
        log = new StringBuilder();
        int[] ia = new int[] { 10, 20 };
        long[] la = new long[] { 100L, 200L };
        double[] da = new double[] { 1.5, 2.5 };
        float[] fa = new float[] { 3.5f };
        byte[] ba = new byte[] { 127 };
        short[] sa = new short[] { 32767 };
        char[] ca = new char[] { 65535 };

        System.out.println("retI=" + retPostI(ia, 0) + "," + retDecI(ia, 0) + "," + retPreI(ia, 0) + "," + retPreDecI(ia, 0) + "," + retCompI(ia, 0, 3) + "," + retDivI(ia, 0, 2) + "," + ia[0]);
        System.out.println("retL=" + retPostL(la, 0) + "," + retDecL(la, 0) + "," + retPreL(la, 0) + "," + retPreDecL(la, 0) + "," + retCompL(la, 0, 2) + "," + la[0]);
        System.out.println("retD=" + retPostD(da, 0) + "," + retDecD(da, 0) + "," + retPreD(da, 0) + "," + retPreDecD(da, 0) + "," + retCompD(da, 0, 2.25) + "," + da[0]);
        System.out.println("retF=" + retPostF(fa, 0) + "," + retPreF(fa, 0) + "," + retCompF(fa, 0, 1.25f) + "," + fa[0]);
        System.out.println("retB=" + retPostB(ba, 0) + "," + ba[0] + "," + retPreB(ba, 0) + "," + retCompB(ba, 0, 200) + "," + ba[0]);
        System.out.println("retS=" + retPostS(sa, 0) + "," + sa[0] + "," + retPreS(sa, 0) + "," + retCompS(sa, 0, 5) + "," + sa[0]);
        System.out.println("retC=" + (int) retPostC(ca, 0) + "," + (int) ca[0] + "," + (int) retPreC(ca, 0) + "," + (int) retCompC(ca, 0, 7) + "," + (int) ca[0]);

        log = new StringBuilder();
        System.out.println("expr=" + allExprPositions(
            new int[] { 5, 6, 7 },
            new long[] { 50L, 60L, 70L },
            new double[] { 4.5, 5.5 },
            new byte[] { 126, 10 },
            new short[] { 32766, 20 },
            new char[] { 65534, 30 }
        ) + ",log=" + log);

        log = new StringBuilder();
        System.out.println("traps=" + evalOrderTraps(
            new int[] { 10, 20, 30, 40 },
            new long[] { 100L, 200L, 300L, 400L },
            new byte[] { 1, 127, 3, 4 }
        ) + ",log=" + log);
        System.out.println("combos=" + exprEvalOrderCombinations(new int[] { 10, 20 }));

        System.out.println("exc=" + exprExceptions());
    }
}
"#;

const METAMORPHIC_ARRAY_SOURCE: &str = r#"package p3arrmeta;

import java.util.Arrays;

public class ShiftedArrayOps {
    static StringBuilder trace = new StringBuilder();

    static int step(int n) {
        trace.append("s").append(n).append(";");
        return n + 1;
    }

    static long tagLong(long v) {
        trace.append("L").append(v).append(";");
        return v;
    }

    public static String runShifted(int pad, int[] xs, long[] ys, byte[] bs) {
        int bias = pad * 2 + 3;
        int cursor = 0;
        xs[cursor++] += step(9);
        xs[cursor++] ^= step(3);
        xs[cursor] >>>= 1;

        int pos = 0;
        ys[pos] <<= 2;
        long r1 = tagLong(ys[pos]++) + (++ys[pos]) + (ys[pos] -= 7L);

        int bi = 0;
        bs[bi] += 11;
        byte r2 = bs[bi]++;
        byte r3 = ++bs[bi];

        int k = 1;
        int guarded = xs[k]++ + (k = 2);
        return bias + "|" + r1 + "|" + r2 + "," + r3 + "|" + guarded + "," + k
            + "|" + Arrays.toString(xs) + "|" + Arrays.toString(ys) + "|" + Arrays.toString(bs)
            + "|" + trace;
    }

    public static void main(String[] args) {
        trace = new StringBuilder();
        System.out.println(runShifted(
            4,
            new int[] { 12, 24, 36 },
            new long[] { 15L, 25L },
            new byte[] { 120, 5 }
        ));
    }
}
"#;

#[test]
fn task31_dup2_array_compounds_and_counterexamples_dual_compiler() {
    let toolchains = available_java8_toolchains();
    assert!(!toolchains.is_empty());

    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("t31_{}", tc.label));
        let src_dir = scratch.path().join("src/p3arr");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("ArrayCompoundSuite.java");
        fs::write(&src_file, ARRAY_COMPOUND_SUITE).unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[src_file]);
        let orig_stdout = run_java(tc, &orig_classes, "p3arr.ArrayCompoundSuite");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let files = export_jar_java8(&jar, "p3arr/ArrayCompoundSuite", &out_dir);
        let (_, main_path, main_text) = files
            .iter()
            .find(|(name, _, _)| name == "ArrayCompoundSuite.java")
            .expect("ArrayCompoundSuite.java exported");
        assert!(
            !main_text.contains("@bytecode"),
            "{}: ArrayCompoundSuite must recover with 0 @bytecode:\n{main_text}",
            tc.label
        );

        // Verify structural recovery properties via ClassSourceReport per method.
        let class_bytes = &class_entries
            .iter()
            .find(|(name, _)| name == "p3arr/ArrayCompoundSuite.class")
            .unwrap()
            .1;
        let report = single_class_source(class_bytes, "p3arr/ArrayCompoundSuite");

        let c5_text = method_text(&report, "compoundIdx");
        assert!(
            c5_text.contains("++] += ") && c5_text.contains("bump(5)"),
            "{}: compoundIdx must recover `a[i++] += bump(5)`:\n{c5_text}",
            tc.label
        );

        let both_text = method_text(&report, "bothPostfix");
        assert!(
            both_text.contains("++] += ") && both_text.matches("++").count() == 2,
            "{}: bothPostfix must recover `a[i++] += a[i++]`:\n{both_text}",
            tc.label
        );

        let ops11 = method_text(&report, "allElevenIntOps");
        for tok in [
            " += ", " -= ", " *= ", " /= ", " %= ", " &= ", " |= ", " ^= ", " <<= ", " >>= ",
            " >>>= ",
        ] {
            assert!(
                ops11.contains(tok),
                "{}: allElevenIntOps missing `{tok}`:\n{ops11}",
                tc.label
            );
        }
        assert_eq!(
            ops11.matches("arrInt()").count(),
            11,
            "{}: each of 11 int ops must evaluate arrInt() exactly once:\n{ops11}",
            tc.label
        );
        assert_eq!(
            ops11.matches("idx()").count(),
            11,
            "{}: each of 11 int ops must evaluate idx() exactly once:\n{ops11}",
            tc.label
        );

        let long11 = method_text(&report, "allElevenLongOps");
        for tok in [
            " += ", " -= ", " *= ", " /= ", " %= ", " &= ", " |= ", " ^= ", " <<= ", " >>= ",
            " >>>= ",
        ] {
            assert!(
                long11.contains(tok),
                "{}: allElevenLongOps missing `{tok}`:\n{long11}",
                tc.label
            );
        }

        // Negative counterexample (a): double eval MUST NOT fold to `+=` and MUST keep 2 idxInc calls.
        let double_eval = method_text(&report, "doubleEvalNotCompound");
        assert!(
            !double_eval.contains(" += ") && double_eval.matches("idxInc()").count() == 2,
            "{}: doubleEvalNotCompound must NOT fold to +=:\n{double_eval}",
            tc.label
        );

        // Negative counterexample (c): swapped non-commutative `rhs - a[i]` MUST NOT fold to `-=`.
        let swapped = method_text(&report, "swappedSubNotCompound");
        assert!(
            !swapped.contains(" -= "),
            "{}: swappedSubNotCompound must NOT fold to -=:\n{swapped}",
            tc.label
        );

        // Negative counterexample (e): `a[i] += (i = 2)` MUST NOT collapse into `i = 2; a[i] += 2;`.
        let overwrite = method_text(&report, "rhsLocalOverwrite");
        assert!(
            !overwrite.contains(" += "),
            "{}: rhsLocalOverwrite must NOT fold to compound += across local write:\n{overwrite}",
            tc.label
        );

        // Recompile and execute under `java -Xverify:all`, asserting byte-identical stdout + log + exceptions.
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, std::slice::from_ref(main_path));
        let recomp_stdout = run_java(tc, &recomp_classes, "p3arr.ArrayCompoundSuite");
        assert_eq!(
            recomp_stdout, orig_stdout,
            "{}: ArrayCompoundSuite runtime behavior diverged!\nrecovered:\n{main_text}",
            tc.label
        );
    }
}

#[test]
fn task32_expression_position_array_updates_and_eval_gates_dual_compiler() {
    let toolchains = available_java8_toolchains();
    assert!(!toolchains.is_empty());

    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("t32_{}", tc.label));
        let src_dir = scratch.path().join("src/p3expr");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("ArrayExprSuite.java");
        fs::write(&src_file, ARRAY_EXPR_SUITE).unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[src_file]);
        let orig_stdout = run_java(tc, &orig_classes, "p3expr.ArrayExprSuite");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let files = export_jar_java8(&jar, "p3expr/ArrayExprSuite", &out_dir);
        let (_, main_path, main_text) = files
            .iter()
            .find(|(name, _, _)| name == "ArrayExprSuite.java")
            .expect("ArrayExprSuite.java exported");
        assert!(
            !main_text.contains("@bytecode"),
            "{}: ArrayExprSuite must recover with 0 @bytecode:\n{main_text}",
            tc.label
        );

        let class_bytes = &class_entries
            .iter()
            .find(|(name, _)| name == "p3expr/ArrayExprSuite.class")
            .unwrap()
            .1;
        let report = single_class_source(class_bytes, "p3expr/ArrayExprSuite");

        // Verify Cat-1 & Cat-2 return-position postfix, prefix, and compound expressions.
        for (method_name, needle) in [
            ("retPostI", "++;"),
            ("retDecI", "--;"),
            ("retPreI", "++arg0["),
            ("retPreDecI", "--arg0["),
            ("retCompI", " *= "),
            ("retPostL", "++;"),
            ("retDecL", "--;"),
            ("retPreL", "++arg0["),
            ("retPreDecL", "--arg0["),
            ("retCompL", " <<= "),
            ("retPostD", "++;"),
            ("retDecD", "--;"),
            ("retPreD", "++arg0["),
            ("retPreDecD", "--arg0["),
            ("retCompD", " += "),
            ("retPostF", "++;"),
            ("retPreF", "++arg0["),
            ("retCompF", " -= "),
            ("retPostB", "++;"),
            ("retPreB", "++arg0["),
            ("retCompB", " += "),
            ("retPostS", "++;"),
            ("retPreS", "++arg0["),
            ("retCompS", " -= "),
            ("retPostC", "++;"),
            ("retPreC", "++arg0["),
            ("retCompC", " ^= "),
        ] {
            let text = method_text(&report, method_name);
            assert!(
                text.contains("return ") && text.contains(needle),
                "{}: {method_name} expected `{needle}`:\n{text}",
                tc.label
            );
        }

        // Verify expression positions (store, call arg, binary operand) recover inline updates.
        let expr_text = method_text(&report, "allExprPositions");
        assert!(
            expr_text.contains("idI(")
                && expr_text.contains("idL(")
                && expr_text.contains("idD(")
                && expr_text.contains("idB(")
                && expr_text.contains("++]++")
                && expr_text.contains("++arg1["),
            "{}: allExprPositions must recover inline array expr updates:\n{expr_text}",
            tc.label
        );

        // Verify strict evaluation-order traps do NOT reorder `a[i]++` across `(i = 3)` or `bumpAndRead`.
        let traps_text = method_text(&report, "evalOrderTraps");
        assert!(
            !traps_text.contains("++ +"),
            "{}: evalOrderTraps must NOT inline `a[i]++` across mutations/effects:\n{traps_text}",
            tc.label
        );

        // Recompile and execute under `java -Xverify:all`, asserting exact stdout + log + exceptions.
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, std::slice::from_ref(main_path));
        let recomp_stdout = run_java(tc, &recomp_classes, "p3expr.ArrayExprSuite");
        assert_eq!(
            recomp_stdout, orig_stdout,
            "{}: ArrayExprSuite runtime behavior diverged!\nrecovered:\n{main_text}",
            tc.label
        );
    }
}

#[test]
fn task3_metamorphic_and_forged_narrowing_engine_guards() {
    // 1. Metamorphic renamed/shifted/value-perturbed variant on both compilers.
    let toolchains = available_java8_toolchains();
    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("t3_meta_{}", tc.label));
        let src_dir = scratch.path().join("src/p3arrmeta");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("ShiftedArrayOps.java");
        fs::write(&src_file, METAMORPHIC_ARRAY_SOURCE).unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[src_file]);
        let orig_stdout = run_java(tc, &orig_classes, "p3arrmeta.ShiftedArrayOps");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let files = export_jar_java8(&jar, "p3arrmeta/ShiftedArrayOps", &out_dir);
        let (_, main_path, main_text) = files
            .iter()
            .find(|(name, _, _)| name == "ShiftedArrayOps.java")
            .unwrap();
        assert!(
            !main_text.contains("@bytecode"),
            "{}: metamorphic ShiftedArrayOps must have 0 @bytecode:\n{main_text}",
            tc.label
        );

        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, std::slice::from_ref(main_path));
        let recomp_stdout = run_java(tc, &recomp_classes, "p3arrmeta.ShiftedArrayOps");
        assert_eq!(recomp_stdout, orig_stdout);
    }

    // 2. Public Engine check for forged missing-narrowing / late-narrowing `++ba[i]` and
    //    wrong-narrowing `byte[]` (patching real javac-compiled Java 8 class bytes in-place):
    let tc = &toolchains[0];
    let scratch = ScratchDir::new("t3_forged_narrow");
    let src_dir = scratch.path().join("src/p3forge");
    fs::create_dir_all(&src_dir).unwrap();
    let src_file = src_dir.join("ForgedNarrowProbe.java");
    fs::write(
        &src_file,
        r#"package p3forge;
public class ForgedNarrowProbe {
    public static int preByte(byte[] a, int i) { return ++a[i]; }
    public static void stmtByte(byte[] a, int i) { a[i] += 1; }
}
"#,
    )
    .unwrap();
    let orig_classes = scratch.path().join("orig_classes");
    compile_java_files(tc, &orig_classes, &[src_file]);
    let orig_bytes = fs::read(orig_classes.join("p3forge/ForgedNarrowProbe.class")).unwrap();

    // 2a. Patch `i2b; dup_x2` (0x91, 0x5b) -> `nop; dup_x2` (0x00, 0x5b): missing `i2b` before `dup_x2`!
    let pre_seq = [0x5c, 0x33, 0x04, 0x60, 0x91, 0x5b, 0x54, 0xac];
    let pre_off = orig_bytes
        .windows(pre_seq.len())
        .position(|w| w == pre_seq)
        .expect("preByte bytecode sequence present");
    let mut forged_no_i2b = orig_bytes.clone();
    forged_no_i2b[pre_off + 4] = 0x00; // nop instead of i2b
    let report = single_class_source(&forged_no_i2b, "p3forge/ForgedNarrowProbe");
    let text = method_text(&report, "preByte");
    assert!(
        !text.contains("++") && !text.contains(" += "),
        "forged missing-i2b ++ba[i] must NOT fold to ++ or +=:\n{text}"
    );

    // 2b. Patch `i2b; dup_x2` (0x91, 0x5b) -> `dup_x2; i2b` (0x5b, 0x91): `i2b` AFTER `dup_x2`!
    let mut forged_late_i2b = orig_bytes.clone();
    forged_late_i2b[pre_off + 4] = 0x5b;
    forged_late_i2b[pre_off + 5] = 0x91;
    let report = single_class_source(&forged_late_i2b, "p3forge/ForgedNarrowProbe");
    let text = method_text(&report, "preByte");
    assert!(
        !text.contains("++") && !text.contains(" += "),
        "forged late-i2b ++ba[i] must NOT fold to ++ or +=:\n{text}"
    );

    // 2c. Patch `stmtByte` `i2b` (0x91) -> `i2s` (0x93): wrong narrowing conversion on `byte[]`!
    let stmt_seq = [0x5c, 0x33, 0x04, 0x60, 0x91, 0x54, 0xb1];
    let stmt_off = orig_bytes
        .windows(stmt_seq.len())
        .position(|w| w == stmt_seq)
        .expect("stmtByte bytecode sequence present");
    let mut forged_wrong_narrow = orig_bytes.clone();
    forged_wrong_narrow[stmt_off + 4] = 0x93; // i2s instead of i2b
    let report = single_class_source(&forged_wrong_narrow, "p3forge/ForgedNarrowProbe");
    let text = method_text(&report, "stmtByte");
    assert!(
        !text.contains(" += ") && !text.contains("++"),
        "forged byte[] with i2s must NOT fold to += or ++:\n{text}"
    );
}
