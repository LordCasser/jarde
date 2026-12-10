#!/usr/bin/env python3
"""Self-contained, reproducible semantic-equivalence oracle benchmark for jarde vs jadx.

Compiles controlled Java 8 / 11 / 17 / 21 source fixtures with `javac`, packages each case into
an isolated JAR, decompiles with `jarde-cli source-tree --style ergonomic` and (if present) `jadx`,
then independently recompiles each tool's output in an isolated directory (original `.class` NOT on
classpath!) and executes under `java -Xverify:all`, comparing stdout + reflection byte-for-byte.

Outcomes:
  - EQUIV      : independent javac compile + `-Xverify:all` pass + exact stdout/reflection match
  - WRONG_OUT  : compiled and ran cleanly, but produced DIFFERENT behavior/reflection (silent bug!)
  - NO_COMPILE : refused / `@bytecode` quoted / failed javac or JVM verification
"""

from __future__ import annotations

import argparse
import hashlib
import json
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parent.parent


ORACLE_CASES: list[dict[str, Any]] = [
    # --- Java 8 core control flow, lambdas, enums, generics, and semantic traps ---
    {
        "id": "A1_ControlFlowLoops",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.ControlFlowLoops",
        "files": {
            "bench/ControlFlowLoops.java": """package bench;
public class ControlFlowLoops {
    static String nestedLabeled(int n) {
        StringBuilder sb = new StringBuilder();
        outer: for (int i = 0; i < n; i++) {
            for (int j = 0; j < n; j++) {
                if (i == 1 && j == 1) continue outer;
                if (i == 2 && j == 2) break outer;
                sb.append(i).append(j).append(',');
            }
        }
        return sb.toString();
    }
    static int switchFallthrough(int x) {
        int acc = 0;
        switch (x) {
            case 1: acc += 10;
            case 2: acc += 20; break;
            case 3: acc += 30; break;
            default: acc = -1;
        }
        return acc;
    }
    public static void main(String[] args) {
        System.out.println(nestedLabeled(4));
        System.out.println(switchFallthrough(1) + ":" + switchFallthrough(2) + ":" + switchFallthrough(9));
    }
}
""",
        },
    },
    {
        "id": "A2_ExceptionsAndTwr",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.ExceptionsAndTwr",
        "files": {
            "bench/ExceptionsAndTwr.java": """package bench;
public class ExceptionsAndTwr {
    static class Res implements AutoCloseable {
        final String name;
        final boolean failClose;
        Res(String name, boolean failClose) { this.name = name; this.failClose = failClose; }
        public void close() {
            if (failClose) throw new IllegalStateException("close:" + name);
        }
    }
    static String multiCatch(int mode) {
        try {
            if (mode == 0) throw new IllegalArgumentException("ia");
            if (mode == 1) throw new IllegalStateException("is");
            return "ok";
        } catch (IllegalArgumentException | IllegalStateException e) {
            return e.getClass().getSimpleName() + ":" + e.getMessage();
        }
    }
    static String twrSuppressed() {
        try (Res r = new Res("r1", true)) {
            throw new RuntimeException("body");
        } catch (RuntimeException e) {
            return e.getMessage() + "|sup=" + e.getSuppressed().length;
        }
    }
    public static void main(String[] args) {
        System.out.println(multiCatch(0) + ";" + multiCatch(1) + ";" + multiCatch(2));
        System.out.println(twrSuppressed());
    }
}
""",
        },
    },
    {
        "id": "A3_EnumAndSwitch",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.EnumAndSwitch",
        "files": {
            "bench/EnumAndSwitch.java": """package bench;
public class EnumAndSwitch {
    enum Op {
        ADD { int apply(int a, int b) { return a + b; } },
        SUB { int apply(int a, int b) { return a - b; } },
        MUL { int apply(int a, int b) { return a * b; } };
        abstract int apply(int a, int b);
    }
    static int tag(Op op) {
        switch (op) {
            case ADD: return 1;
            case SUB: return 2;
            case MUL: return 3;
            default: return 0;
        }
    }
    public static void main(String[] args) {
        for (Op op : Op.values()) {
            System.out.println(op.name() + "=" + op.apply(7, 3) + ":" + tag(op));
        }
    }
}
""",
        },
    },
    {
        "id": "A4_LambdasAndRefs",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.LambdasAndRefs",
        "files": {
            "bench/LambdasAndRefs.java": """package bench;
import java.util.function.Function;
import java.util.function.IntUnaryOperator;
public class LambdasAndRefs {
    static int run(int base, String text) {
        IntUnaryOperator add = x -> x + base;
        Function<String, Integer> len = String::length;
        return add.applyAsInt(len.apply(text));
    }
    public static void main(String[] args) {
        System.out.println(run(10, "jarde") + ":" + run(-3, "ok"));
    }
}
""",
        },
    },
    {
        "id": "A5_GenericsAndBridge",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.GenericsAndBridge",
        "files": {
            "bench/GenericsAndBridge.java": """package bench;
public class GenericsAndBridge {
    static class Box<T> {
        final T value;
        Box(T value) { this.value = value; }
        T get() { return value; }
    }
    static class StrBox extends Box<String> {
        StrBox(String s) { super(s); }
        @Override String get() { return value.toUpperCase(); }
    }
    public static void main(String[] args) {
        Box<String> b = new StrBox("hello");
        System.out.println(b.get() + ":" + StrBox.class.getSuperclass().getSimpleName());
    }
}
""",
        },
    },
    {
        "id": "A6_ArraysAndBitwise",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.ArraysAndBitwise",
        "files": {
            "bench/ArraysAndBitwise.java": """package bench;
public class ArraysAndBitwise {
    static int checksum(int[] xs) {
        int h = 0x55aa;
        for (int i = 0; i < xs.length; i++) {
            h = ((h << 3) ^ (h >>> 5)) + (xs[i] & 0xff);
        }
        return h;
    }
    public static void main(String[] args) {
        System.out.println(checksum(new int[] { 1, 255, -7, 42, 0 }));
    }
}
""",
        },
    },
    {
        "id": "C1_EagerBitwiseTrap",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.EagerBitwiseTrap",
        "files": {
            "bench/EagerBitwiseTrap.java": """package bench;
public class EagerBitwiseTrap {
    static StringBuilder log = new StringBuilder();
    static boolean side(String tag, boolean val) {
        log.append(tag);
        return val;
    }
    public static void main(String[] args) {
        boolean r1 = side("A", false) & side("B", true);
        boolean r2 = side("C", true) | side("D", false);
        System.out.println(r1 + ":" + r2 + ":" + log.toString());
    }
}
""",
        },
    },
    {
        "id": "C2_ArrayInitOrderTrap",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.ArrayInitOrderTrap",
        "files": {
            "bench/ArrayInitOrderTrap.java": """package bench;
public class ArrayInitOrderTrap {
    static StringBuilder log = new StringBuilder();
    static int mark(int n) {
        log.append(n).append(',');
        return n * 10;
    }
    public static void main(String[] args) {
        int[] a = new int[3];
        a[2] = mark(1);
        a[0] = mark(2);
        a[1] = mark(3);
        System.out.println(a[0] + ":" + a[1] + ":" + a[2] + "|log=" + log.toString());
    }
}
""",
        },
    },
    {
        "id": "C3_FinallyOverrideTrap",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.FinallyOverrideTrap",
        "files": {
            "bench/FinallyOverrideTrap.java": """package bench;
public class FinallyOverrideTrap {
    static int overrideReturn(boolean flag) {
        try {
            if (flag) return 1;
            return 2;
        } finally {
            if (flag) return 99;
        }
    }
    public static void main(String[] args) {
        System.out.println(overrideReturn(true) + ":" + overrideReturn(false));
    }
}
""",
        },
    },
    {
        "id": "C4_OverloadAndIdentityTrap",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.OverloadAndIdentityTrap",
        "files": {
            "bench/OverloadAndIdentityTrap.java": """package bench;
public class OverloadAndIdentityTrap {
    static String pick(Object o) { return "obj"; }
    static String pick(String s) { return "str"; }
    static String charIntConcat(char c) {
        return "" + (int) c + "!";
    }
    public static void main(String[] args) {
        String fresh = new String(new char[] { 'a', 'b' });
        System.out.println((fresh == "ab") + ":" + pick((Object) "x") + ":" + pick("x") + ":" + charIntConcat('A'));
    }
}
""",
        },
    },
    {
        "id": "C5_PostfixAndEvalOrderTrap",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.PostfixAndEvalOrderTrap",
        "files": {
            "bench/PostfixAndEvalOrderTrap.java": """package bench;
public class PostfixAndEvalOrderTrap {
    static int selfPostfix(int x) {
        return x++ + x * 10;
    }
    static int compoundIdx(int[] a, int[] idx) {
        a[idx[0]++] += 5;
        return a[0] * 100 + a[1] * 10 + idx[0];
    }
    public static void main(String[] args) {
        System.out.println(selfPostfix(3) + ":" + compoundIdx(new int[] { 1, 2 }, new int[] { 0 }));
    }
}
""",
        },
    },
    {
        "id": "C6_InheritedMemberShadowTrap",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.InheritedMemberShadowTrap",
        "files": {
            "bench/InheritedMemberShadowTrap.java": """package bench;
public class InheritedMemberShadowTrap extends Thread {
    static String externalStateName() {
        return javax.swing.plaf.nimbus.State.class.getName();
    }
    public static void main(String[] args) {
        System.out.println(externalStateName() + "|" + State.NEW.name());
    }
}
""",
        },
    },
    {
        "id": "D2_IrreducibleControlFlow",
        "release": 8,
        "source_target": 8,
        "main_class": "bench.IrreducibleControlFlow",
        "files": {
            "bench/IrreducibleControlFlow.java": """package bench;
public class IrreducibleControlFlow {
    static int compute(int x) {
        int acc = 0;
        outer: for (int i = 0; i < 4; i++) {
            try {
                for (int j = 0; j < 4; j++) {
                    acc += i * 10 + j;
                    if (i + j == x) break outer;
                    if ((i + j) == 3) throw new IllegalArgumentException();
                }
            } catch (IllegalArgumentException e) {
                acc -= 100;
            }
        }
        return acc;
    }
    public static void main(String[] args) {
        System.out.println(compute(10) + "," + compute(4) + "," + compute(2));
    }
}
""",
        },
    },
    # --- Java 11 ---
    {
        "id": "B1_IndyConcat11",
        "release": 11,
        "source_target": 8,
        "main_class": "bench.IndyConcat11",
        "files": {
            "bench/IndyConcat11.java": """package bench;
public class IndyConcat11 {
    static String fmt(String tag, int n, boolean ok) {
        return "[" + tag + "=" + n + ":" + ok + "]";
    }
    public static void main(String[] args) {
        System.out.println(fmt("k", 42, true) + fmt(null, -1, false));
    }
}
""",
        },
    },
    # --- Java 17 ---
    {
        "id": "B2_RecordAndVisibility17",
        "release": 17,
        "source_target": 17,
        "main_class": "bench.RecordAndVisibility17",
        "files": {
            "bench/RecordAndVisibility17.java": """package bench;
public class RecordAndVisibility17 {
    public record IntPair(int x, long y) {}
    public static void main(String[] args) {
        IntPair p = new IntPair(7, 99L);
        System.out.println(IntPair.class.isRecord() + ":" + p.x() + ":" + p.y() + ":" + p.equals(new IntPair(7, 99L)));
    }
}
""",
        },
    },
    {
        "id": "B2b_PackagePrivateRecordPublicCtor17",
        "release": 17,
        "source_target": 17,
        "main_class": "bench.RecordCtorVisMain",
        "files": {
            "bench/PkgEntry.java": """package bench;
record PkgEntry(int id) {
    public PkgEntry(int id) {
        this.id = id;
    }
}
""",
            "bench/RecordCtorVisMain.java": """package bench;
public class RecordCtorVisMain {
    public static void main(String[] args) {
        PkgEntry e = new PkgEntry(5);
        System.out.println(PkgEntry.class.isRecord() + ":" + PkgEntry.class.getConstructors().length + ":" + e.id());
    }
}
""",
        },
    },
    {
        "id": "B3_SealedClass17",
        "release": 17,
        "source_target": 17,
        "main_class": "bench.SealedMain",
        "files": {
            "bench/ShapeBase.java": """package bench;
public sealed class ShapeBase permits LeafA, LeafB {
    public int tag() { return 0; }
}
""",
            "bench/LeafA.java": """package bench;
public final class LeafA extends ShapeBase {
    @Override public int tag() { return 1; }
}
""",
            "bench/LeafB.java": """package bench;
public final class LeafB extends ShapeBase {
    @Override public int tag() { return 2; }
}
""",
            "bench/SealedMain.java": """package bench;
public class SealedMain {
    public static void main(String[] args) {
        Class<?>[] p = ShapeBase.class.getPermittedSubclasses();
        System.out.println(ShapeBase.class.isSealed() + ":" + (p == null ? -1 : p.length)
            + ":" + new LeafA().tag() + ":" + new LeafB().tag());
    }
}
""",
        },
    },
    {
        "id": "B4_SwitchExpr17",
        "release": 17,
        "source_target": 17,
        "main_class": "bench.SwitchExpr17",
        "files": {
            "bench/SwitchExpr17.java": """package bench;
public class SwitchExpr17 {
    static int score(int x) {
        return switch (x) {
            case 1 -> 10;
            case 2, 3 -> 25;
            default -> -1;
        };
    }
    public static void main(String[] args) {
        System.out.println(score(1) + ":" + score(2) + ":" + score(3) + ":" + score(9));
    }
}
""",
        },
    },
    {
        "id": "B5_InstanceofBinding17",
        "release": 17,
        "source_target": 17,
        "main_class": "bench.InstanceofBinding17",
        "files": {
            "bench/InstanceofBinding17.java": """package bench;
public class InstanceofBinding17 {
    static int measure(Object o) {
        if (o instanceof String s) {
            return s.length();
        }
        return -1;
    }
    public static void main(String[] args) {
        System.out.println(measure("abcde") + ":" + measure(123) + ":" + measure(null));
    }
}
""",
        },
    },
    # --- Java 21 ---
    {
        "id": "B6_TypeSwitch21",
        "release": 21,
        "source_target": 21,
        "main_class": "bench.TypeSwitch21",
        "files": {
            "bench/TypeSwitch21.java": """package bench;
public class TypeSwitch21 {
    static int classify(Object x) {
        return switch (x) {
            case String s -> s.length();
            default -> -1;
        };
    }
    public static void main(String[] args) {
        String nullRes;
        try {
            nullRes = String.valueOf(classify(null));
        } catch (NullPointerException e) {
            nullRes = "NPE";
        }
        System.out.println(classify("hello") + ":" + classify(42) + ":" + nullRes);
    }
}
""",
        },
    },
    {
        "id": "B7_ExplicitNullAndGuardSwitch21",
        "release": 21,
        "source_target": 21,
        "main_class": "bench.NullGuardSwitch21",
        "files": {
            "bench/NullGuardSwitch21.java": """package bench;
public class NullGuardSwitch21 {
    static int classifyNull(Object x) {
        return switch (x) {
            case null -> 0;
            case String s -> s.length();
            default -> -1;
        };
    }
    static int classifyGuard(Object x) {
        return switch (x) {
            case String s when !s.isEmpty() -> s.length();
            default -> -1;
        };
    }
    public static void main(String[] args) {
        System.out.println(classifyNull(null) + ":" + classifyNull("hi") + ":" + classifyNull(9));
        System.out.println(classifyGuard("") + ":" + classifyGuard("abc") + ":" + classifyGuard(9));
    }
}
""",
        },
    },
    {
        "id": "B8_RecordPatternSwitch21",
        "release": 21,
        "source_target": 21,
        "main_class": "bench.RecordPatternSwitch21",
        "files": {
            "bench/RecordPatternSwitch21.java": """package bench;
public class RecordPatternSwitch21 {
    public record Pair(int a, int b) {}
    static int describe(Object o) {
        return switch (o) {
            case Pair(int x, int y) -> x * 10 + y;
            default -> -1;
        };
    }
    public static void main(String[] args) {
        System.out.println(describe(new Pair(3, 4)) + ":" + describe("other"));
    }
}
""",
        },
    },
]


def run_proc(cmd: list[str], timeout: int = 120) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=timeout)


def compile_java_files(java_files: list[Path], out_dir: Path, release: int) -> subprocess.CompletedProcess[str]:
    out_dir.mkdir(parents=True, exist_ok=True)
    cmd = ["javac", "--release", str(release), "-g:none", "-Xlint:-options", "-d", str(out_dir), *[str(p) for p in java_files]]
    return run_proc(cmd)


def run_java_main(classpath: Path, main_class: str) -> subprocess.CompletedProcess[str]:
    return run_proc(["java", "-Xverify:all", "-cp", str(classpath), main_class])


def package_jar(classes_dir: Path, jar_path: Path) -> None:
    with zipfile.ZipFile(jar_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for p in sorted(classes_dir.rglob("*.class")):
            zf.write(p, p.relative_to(classes_dir).as_posix())


def evaluate_tool_output(
    decompiled_root: Path,
    release: int,
    main_class: str,
    expected_stdout: str,
    recompile_dir: Path,
) -> dict[str, Any]:
    java_files = sorted(decompiled_root.rglob("*.java"))
    if not java_files:
        return {"status": "NO_COMPILE", "reason": "no_java_files_emitted"}

    has_bytecode_quote = False
    for jf in java_files:
        txt = jf.read_text(encoding="utf-8", errors="replace")
        if "@bytecode" in txt or "jarde_refused_body" in txt:
            has_bytecode_quote = True
            break

    comp = compile_java_files(java_files, recompile_dir, release)
    if comp.returncode != 0:
        first_err = next((l.strip() for l in comp.stderr.splitlines() if "error:" in l), comp.stderr.strip()[:200])
        return {
            "status": "NO_COMPILE",
            "reason": "javac_failed",
            "explicit_refusal_marker": has_bytecode_quote,
            "error_summary": first_err,
        }

    run = run_java_main(recompile_dir, main_class)
    if run.returncode != 0:
        return {
            "status": "NO_COMPILE",
            "reason": "jvm_verify_or_runtime_error",
            "error_summary": run.stderr.strip()[:200],
        }

    if run.stdout == expected_stdout:
        return {"status": "EQUIV", "stdout": run.stdout.strip()}

    return {
        "status": "WRONG_OUT",
        "expected": expected_stdout.strip(),
        "actual": run.stdout.strip(),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Run reproducible semantic-equivalence oracle suite.")
    ap.add_argument("--jarde-bin", type=Path, default=REPO_ROOT / "target/release/jarde-cli")
    ap.add_argument("--jadx-bin", type=str, default=shutil.which("jadx"))
    ap.add_argument("--output", type=Path, required=True)
    ap.add_argument("--skip-jadx", action="store_true")
    args = ap.parse_args()

    jarde_bin = args.jarde_bin.resolve()
    if not jarde_bin.is_file():
        print(f"ERROR: jarde-cli not found at {jarde_bin}", file=sys.stderr)
        return 2
    jadx_bin = None if args.skip_jadx else args.jadx_bin

    results = []
    totals = {
        "jarde": {"EQUIV": 0, "WRONG_OUT": 0, "NO_COMPILE": 0},
        "jadx": {"EQUIV": 0, "WRONG_OUT": 0, "NO_COMPILE": 0},
    }

    # Warm up fresh binary once so OS first-exec signature check does not skew case 1 timing.
    run_proc([str(jarde_bin), "--version"])
    if jadx_bin:
        run_proc([jadx_bin, "--version"])

    with tempfile.TemporaryDirectory(prefix="jarde-oracle-") as tmp_root:
        root = Path(tmp_root)
        for case in ORACLE_CASES:
            cid = case["id"]
            cdir = root / cid
            src_dir = cdir / "src"
            orig_classes = cdir / "orig_classes"
            jar_path = cdir / f"{cid}.jar"

            java_files = []
            for rel, content in case["files"].items():
                p = src_dir / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(content, encoding="utf-8")
                java_files.append(p)

            comp = compile_java_files(java_files, orig_classes, case["release"])
            if comp.returncode != 0:
                raise RuntimeError(f"Original fixture {cid} failed javac: {comp.stderr}")
            orig_run = run_java_main(orig_classes, case["main_class"])
            if orig_run.returncode != 0:
                raise RuntimeError(f"Original fixture {cid} failed java: {orig_run.stderr}")
            package_jar(orig_classes, jar_path)

            # 1. jarde source-tree (--style ergonomic)
            jarde_out = cdir / "jarde_src"
            jarde_manifest = cdir / "jarde_manifest.json"
            t0 = time.perf_counter()
            jp = run_proc([
                str(jarde_bin), "source-tree",
                "--input", str(jar_path),
                "--policy", "plain-jar",
                "--source-target", str(case["source_target"]),
                "--style", "ergonomic",
                "--output-dir", str(jarde_out),
                "--manifest", str(jarde_manifest),
                "--format", "json",
            ])
            jarde_ms = round((time.perf_counter() - t0) * 1000.0, 2)
            jarde_eval = evaluate_tool_output(
                jarde_out / "sources",
                case["release"],
                case["main_class"],
                orig_run.stdout,
                cdir / "jarde_recomp",
            )
            jarde_eval["wall_ms"] = jarde_ms
            jarde_eval["cli_exit"] = jp.returncode
            totals["jarde"][jarde_eval["status"]] += 1

            # 2. jadx (--no-res)
            jadx_eval = None
            if jadx_bin:
                jadx_out = cdir / "jadx_src"
                t0 = time.perf_counter()
                xp = run_proc([jadx_bin, "--no-res", "-j", "4", "-d", str(jadx_out), str(jar_path)])
                jadx_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                jadx_eval = evaluate_tool_output(
                    jadx_out / "sources",
                    case["release"],
                    case["main_class"],
                    orig_run.stdout,
                    cdir / "jadx_recomp",
                )
                jadx_eval["wall_ms"] = jadx_ms
                jadx_eval["cli_exit"] = xp.returncode
                totals["jadx"][jadx_eval["status"]] += 1

            print(
                f"  [oracle] {cid:36s} jarde={jarde_eval['status']:10s} ({jarde_ms:6.1f} ms)"
                + (f"  jadx={jadx_eval['status']:10s} ({jadx_eval['wall_ms']:6.1f} ms)" if jadx_eval else ""),
                flush=True,
            )
            results.append({
                "id": cid,
                "release": case["release"],
                "source_target": case["source_target"],
                "expected_stdout": orig_run.stdout.strip(),
                "jarde": jarde_eval,
                "jadx": jadx_eval,
            })

    receipt = {
        "schema_version": 2,
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "machine": f"{platform.system()} {platform.machine()}",
        "javac_version": run_proc(["javac", "-version"]).stdout.strip() or run_proc(["javac", "-version"]).stderr.strip(),
        "jadx_version": run_proc([jadx_bin, "--version"]).stdout.strip() if jadx_bin else None,
        "case_count": len(results),
        "totals": totals,
        "cases": results,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Oracle summary: jarde={totals['jarde']}  jadx={totals['jadx'] if jadx_bin else 'skipped'}")
    print(f"Saved oracle receipt to {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
