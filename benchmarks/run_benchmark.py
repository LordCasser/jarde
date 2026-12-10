#!/usr/bin/env python3
"""Reproducible performance, memory (RSS), and delivery benchmark harness for jarde vs jadx.

Zero external Python dependencies (stdlib only). Records full provenance (Git SHA, binary
SHA-256, tool versions, CPU/OS/load, corpus SHA-256, explicit environment declarations) and
measures process wall time + peak RSS (`/usr/bin/time -l` on macOS, `/usr/bin/time -v` on Linux).

Suites:
  1. source_tree  — Whole-artifact `.java` source tree (`jarde-cli source-tree` vs `jadx`)
  2. bulk_export  — Streaming JSONL bulk export scaling (`jarde-cli export --jobs 1/2/4/8`)
  3. on_demand    — Cold single-target operations (`class-source`, `recover`, `disassemble`,
                    `list-classes` pushdown filter/paging, `focus`, and `jadx --single-class`)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parent.parent


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def run_cmd(cmd: list[str], stdin_bytes: bytes | None = None, timeout: int = 600) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        cmd,
        input=stdin_bytes,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
    )


def parse_rss_bytes(stderr_text: str) -> int | None:
    if platform.system() == "Darwin":
        m = re.search(r"^\s*(\d+)\s+maximum resident set size\b", stderr_text, re.M)
        if m:
            return int(m.group(1))
    else:
        m = re.search(r"Maximum resident set size \(kbytes\):\s*(\d+)", stderr_text)
        if m:
            return int(m.group(1)) * 1024
    return None


def measure_process(
    cmd: list[str],
    *,
    capture_stdout: bool = False,
    timeout: int = 600,
) -> dict[str, Any]:
    """Run one cold process wrapped with `/usr/bin/time` and return wall_s, rss_bytes, exit_code."""
    time_bin = "/usr/bin/time"
    if platform.system() == "Darwin":
        wrapped = [time_bin, "-l", *cmd]
    else:
        wrapped = [time_bin, "-v", *cmd]

    t0 = time.perf_counter()
    proc = subprocess.run(
        wrapped,
        stdout=subprocess.PIPE if capture_stdout else subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        timeout=timeout,
    )
    elapsed = time.perf_counter() - t0
    stderr_text = proc.stderr.decode("utf-8", errors="replace")
    rss_bytes = parse_rss_bytes(stderr_text)
    out = {
        "wall_s": round(elapsed, 6),
        "wall_ms": round(elapsed * 1000.0, 3),
        "rss_bytes": rss_bytes,
        "rss_mib": round(rss_bytes / (1024.0 * 1024.0), 2) if rss_bytes is not None else None,
        "exit_code": proc.returncode,
    }
    if capture_stdout:
        out["stdout"] = proc.stdout.decode("utf-8", errors="replace")
    return out


def summarize_samples(samples: list[dict[str, Any]]) -> dict[str, Any]:
    walls_s = [s["wall_s"] for s in samples]
    walls_ms = [s["wall_ms"] for s in samples]
    rss_vals = [s["rss_mib"] for s in samples if s["rss_mib"] is not None]
    exits = [s["exit_code"] for s in samples]
    return {
        "n": len(samples),
        "wall_s_median": round(statistics.median(walls_s), 4),
        "wall_s_min": round(min(walls_s), 4),
        "wall_s_max": round(max(walls_s), 4),
        "wall_ms_median": round(statistics.median(walls_ms), 2),
        "wall_ms_min": round(min(walls_ms), 2),
        "wall_ms_max": round(max(walls_ms), 2),
        "rss_mib_median": round(statistics.median(rss_vals), 2) if rss_vals else None,
        "rss_mib_min": round(min(rss_vals), 2) if rss_vals else None,
        "rss_mib_max": round(max(rss_vals), 2) if rss_vals else None,
        "exit_codes": exits,
        "samples": [
            {k: v for k, v in s.items() if k != "stdout"}
            for s in samples
        ],
    }


def detect_tool_version(cmd: list[str]) -> str | None:
    try:
        p = run_cmd(cmd, timeout=15)
        text = (p.stdout + p.stderr).decode("utf-8", errors="replace").strip()
        return text.splitlines()[0] if text else None
    except Exception:
        return None


def git_info() -> dict[str, Any]:
    sha = detect_tool_version(["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"])
    dirty_p = run_cmd(["git", "-C", str(REPO_ROOT), "status", "--porcelain"])
    return {
        "head": sha,
        "short_head": sha[:8] if sha else None,
        "dirty": bool(dirty_p.stdout.strip()),
    }


def find_java_base_jmod() -> Path | None:
    candidates = [
        Path("/opt/homebrew/opt/openjdk@23/libexec/openjdk.jdk/Contents/Home/jmods/java.base.jmod"),
        Path("/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home/jmods/java.base.jmod"),
    ]
    java_home = os.environ.get("JAVA_HOME")
    if java_home:
        candidates.insert(0, Path(java_home) / "jmods" / "java.base.jmod")
    for p in candidates:
        if p.is_file():
            return p
    return None


def default_corpus_specs() -> list[dict[str, Any]]:
    home = Path.home()
    m2 = home / ".m2" / "repository"
    vulhub = home / "workspace" / "vulnerability" / "vulhub"
    return [
        {
            "id": "commons-codec-1.15",
            "kind": "jar",
            "path": m2 / "commons-codec/commons-codec/1.15/commons-codec-1.15.jar",
            "note": "Java 7 compact utility library",
            "focus_class": "org/apache/commons/codec/binary/BinaryCodec",
            "disasm_class": "org/apache/commons/codec/binary/BinaryCodec",
            "disasm_method": "fromAscii",
            "disasm_desc": "([B)[B",
        },
        {
            "id": "gson-2.13.2",
            "kind": "jar",
            "path": m2 / "com/google/code/gson/gson/2.13.2/gson-2.13.2.jar",
            "note": "Java 8 + module-info JSON library",
            "single_class": "com/google/gson/JsonParser",
            "single_method": ("com/google/gson/JsonParser", "parseString", "(Ljava/lang/String;)Lcom/google/gson/JsonElement;"),
            "focus_class": "com/google/gson/JsonParser",
        },
        {
            "id": "commons-lang3-3.14.0",
            "kind": "jar",
            "path": m2 / "org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar",
            "note": "Java 8 + module-info general library",
            "list_prefix": "org/apache/commons/lang3/time",
        },
        {
            "id": "bcprov-jdk15on-152",
            "kind": "jar",
            "path": vulhub / "weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar",
            "note": "Large Java crypto provider (historical anchor)",
            "bulk_export": True,
            "single_class": "org/bouncycastle/asn1/ASN1Object",
            "single_method": ("org/bouncycastle/asn1/ASN1Object", "<init>", "()V"),
            "disasm_class": "org/bouncycastle/asn1/ASN1Object",
            "disasm_method": "getEncoded",
            "disasm_desc": "()[B",
        },
        {
            "id": "guava-33.4.8-jre",
            "kind": "jar",
            "path": m2 / "com/google/guava/guava/33.4.8-jre/guava-33.4.8-jre.jar",
            "note": "Large modern generic/concurrent library",
            "single_class": "com/google/common/base/Joiner",
            "list_prefix": "com/google/common/hash",
            "focus_class": "com/google/common/base/Joiner",
        },
        {
            "id": "S2-009.war",
            "kind": "war",
            "path": vulhub / "struts2/s2-009/S2-009.war",
            "note": "Large nested WAR with WEB-INF/classes + WEB-INF/lib/*.jar (historical anchor)",
            "bulk_export": True,
        },
    ]


def build_war_environment(jarde_bin: Path, war_path: Path, work_dir: Path) -> dict[str, Any]:
    """Derive explicit LoadRoot list for a WAR via `jarde-cli` `enumerate_artifact_tree`."""
    req = {
        "input_path": str(war_path),
        "limits": {
            "input_bytes": 1 << 30,
            "archive_entries": 1 << 20,
            "entry_bytes": 1 << 30,
            "read_bytes": 1 << 30,
            "class_bytes": 1 << 30,
            "attribute_bytes": 1 << 30,
            "code_bytes": 1 << 30,
            "result_items": 1 << 20,
            "output_bytes": 1 << 28,
            "class_headers": 1 << 20,
            "method_bodies": 1 << 20,
            "ir_items": 1 << 24,
            "ir_edges": 1 << 24,
            "analysis_steps": 1 << 26,
            "normalization_clones": 1 << 20,
            "nested_depth": 8,
            "dependency_depth": 64,
            "elapsed_millis": 120000,
        },
        "operation": {"kind": "enumerate_artifact_tree"},
    }
    proc = run_cmd([str(jarde_bin)], stdin_bytes=json.dumps(req).encode("utf-8"))
    if proc.returncode != 0:
        raise RuntimeError(f"enumerate_artifact_tree failed for {war_path}: {proc.stderr.decode()}")
    resp = json.loads(proc.stdout.decode("utf-8"))
    assert resp["status"] == "ok", f"enumerate_artifact_tree error: {resp}"
    report = resp["result"]["report"]
    snapshot_id = report["view"]["snapshot"]
    roots: list[dict[str, Any]] = []
    # 1. Explicit WEB-INF/classes/ prefix on root container
    roots.append({
        "kind": "container",
        "origin": {
            "snapshot": snapshot_id,
            "root_container": "root",
            "steps": [],
        },
        "prefix": list(b"WEB-INF/classes/"),
    })
    # 2. Nested containers under WEB-INF/lib/ in enumeration order
    for container in report["containers"]:
        origin = container["origin"]
        steps = origin.get("steps", [])
        if not steps:
            continue
        raw_name = bytes(steps[0].get("via_raw_name", []))
        if raw_name.startswith(b"WEB-INF/lib/") and raw_name.endswith(b".jar"):
            roots.append({
                "kind": "container",
                "origin": origin,
                "prefix": [],
            })
    roots_file = work_dir / f"{war_path.stem}.roots.json"
    roots_json = json.dumps(roots, separators=(",", ":"))
    roots_file.write_text(roots_json, encoding="utf-8")
    scope_json = json.dumps({"kind": "artifact_tree", "root_container": "root"}, separators=(",", ":"))
    return {
        "scope_json": scope_json,
        "roots_file": roots_file,
        "root_count": len(roots),
        "roots_sha256": hashlib.sha256(roots_json.encode("utf-8")).hexdigest(),
        "cli_args": [
            "--scope", scope_json,
            "--policy", "explicit-classpath",
            "--roots", f"@{roots_file}",
        ],
    }


def count_java_files(root: Path) -> int:
    if not root.exists():
        return 0
    return sum(1 for _ in root.rglob("*.java"))


def inspect_jadx_output(root: Path) -> dict[str, Any]:
    java_files = list(root.rglob("*.java"))
    warn_files = 0
    err_files = 0
    not_decomp = 0
    total_bytes = 0
    for jf in java_files:
        data = jf.read_bytes()
        total_bytes += len(data)
        text = data.decode("utf-8", errors="replace")
        if "JADX WARNING:" in text:
            warn_files += 1
        if "JADX ERROR:" in text:
            err_files += 1
        if "Method not decompiled:" in text:
            not_decomp += 1
    return {
        "java_files": len(java_files),
        "total_java_bytes": total_bytes,
        "files_with_jadx_warn": warn_files,
        "files_with_jadx_error": err_files,
        "files_with_not_decompiled": not_decomp,
    }


def parse_source_tree_manifest(manifest_path: Path, out_dir: Path) -> dict[str, Any]:
    m = json.loads(manifest_path.read_text(encoding="utf-8"))
    units = m.get("units", [])
    written = 0
    folded = 0
    failed = 0
    stopped = 0
    unprocessed = 0
    zero_quote_files = 0
    with_bytecode_quote = 0
    total_java_bytes = 0
    methods_total = 0
    methods_structured = 0
    methods_conservative = 0
    methods_fallback = 0
    methods_no_body = 0
    methods_refused = 0
    for u in units:
        kind = (u.get("outcome") or {}).get("kind")
        if kind == "written":
            written += 1
            rel = u.get("relative_path")
            if rel:
                p = out_dir / rel
                if p.is_file():
                    data = p.read_bytes()
                    total_java_bytes += len(data)
                    if b"@bytecode" in data or b"jarde_refused_body" in data:
                        with_bytecode_quote += 1
                    else:
                        zero_quote_files += 1
            ms = u.get("method_summary") or {}
            methods_total += ms.get("total", 0)
            methods_structured += ms.get("structured", 0)
            methods_conservative += ms.get("conservative", 0)
            methods_fallback += ms.get("fallback", 0)
            methods_no_body += ms.get("no_body", 0)
            methods_refused += ms.get("refused", 0)
        elif kind == "folded_into_owner":
            folded += 1
        elif kind in ("failed_class_source", "failed_io", "refused_path", "skipped_collision"):
            failed += 1
        elif kind == "stopped":
            stopped += 1
        elif kind == "unprocessed":
            unprocessed += 1
    return {
        "execution_status": m.get("execution", {}).get("status"),
        "execution_reason": (m.get("execution", {}).get("reason") or {}).get("code"),
        "total_classes": len(units),
        "written_units": written,
        "folded_units": folded,
        "failed_units": failed,
        "stopped_units": stopped,
        "unprocessed_units": unprocessed,
        "zero_quote_files": zero_quote_files,
        "quoted_files": with_bytecode_quote,
        "total_java_bytes": total_java_bytes,
        "methods": {
            "total": methods_total,
            "structured": methods_structured,
            "conservative": methods_conservative,
            "fallback": methods_fallback,
            "no_body": methods_no_body,
            "refused": methods_refused,
        },
        "usage": m.get("usage", {}),
    }


def parse_export_jsonl_summary(jsonl_path: Path) -> dict[str, Any]:
    records = 0
    final_rec: dict[str, Any] | None = None
    stream_bytes = jsonl_path.stat().st_size if jsonl_path.is_file() else 0
    with jsonl_path.open("rb") as f:
        for line in f:
            if not line.strip():
                continue
            records += 1
            if b'"record":"final"' in line or b'"kind":"final"' in line:
                final_rec = json.loads(line.decode("utf-8"))
    out: dict[str, Any] = {
        "stream_bytes": stream_bytes,
        "stream_mib": round(stream_bytes / (1024.0 * 1024.0), 2),
        "records": records,
    }
    if final_rec:
        summary = final_rec.get("summary") or final_rec.get("report") or final_rec
        out["classes_seen"] = summary.get("classes_seen")
        out["classes_prepared"] = summary.get("classes_prepared")
        out["classes_refused"] = summary.get("classes_refused")
        out["methods_declared"] = summary.get("methods_declared")
        out["methods_delivered"] = summary.get("methods_delivered")
        out["outcomes"] = summary.get("outcomes")
        out["traversal_complete"] = summary.get("traversal_complete")
        out["execution"] = summary.get("execution")
    return out


def run_source_tree_suite(
    jarde_bin: Path,
    jadx_bin: str | None,
    artifacts: list[dict[str, Any]],
    war_envs: dict[str, dict[str, Any]],
    *,
    repeats: int,
    jobs: int,
    work_dir: Path,
) -> list[dict[str, Any]]:
    results = []
    for art in artifacts:
        art_id = art["id"]
        art_path = Path(art["path"])
        env_args = war_envs[art_id]["cli_args"] if art["kind"] == "war" else ["--policy", "plain-jar"]

        print(f"  [source-tree] {art_id} (n={repeats}, jobs={jobs}) ...", flush=True)
        jarde_parallel_samples = []
        jarde_serial_samples = []
        jadx_parallel_samples = []
        jarde_delivery: dict[str, Any] | None = None
        jadx_delivery: dict[str, Any] | None = None

        run_serial = art["kind"] != "war"
        # Warmup once per tool/config
        warm_configs = [("jarde_p", jobs)] + ([("jarde_1", 1)] if run_serial else [])
        for label, j in warm_configs:
            tmp = work_dir / f"warm_{art_id}_{label}"
            shutil.rmtree(tmp, ignore_errors=True)
            manifest = work_dir / f"warm_{art_id}_{label}.manifest.json"
            manifest.unlink(missing_ok=True)
            cmd = [
                str(jarde_bin), "source-tree",
                "--input", str(art_path),
                *env_args,
                "--style", "ergonomic",
                "--jobs", str(j),
                "--output-dir", str(tmp),
                "--manifest", str(manifest),
                "--format", "json",
            ]
            measure_process(cmd)
            if label == "jarde_p" and manifest.is_file():
                jarde_delivery = parse_source_tree_manifest(manifest, tmp)
            shutil.rmtree(tmp, ignore_errors=True)
            manifest.unlink(missing_ok=True)

        if jadx_bin:
            tmp = work_dir / f"warm_{art_id}_jadx"
            shutil.rmtree(tmp, ignore_errors=True)
            measure_process([jadx_bin, "--no-res", "-j", str(jobs), "-d", str(tmp), str(art_path)])
            jadx_delivery = inspect_jadx_output(tmp)
            shutil.rmtree(tmp, ignore_errors=True)

        # Interleaved timed repeats
        for i in range(repeats):
            # jarde parallel
            tmp = work_dir / f"run_{art_id}_jp_{i}"
            manifest = work_dir / f"run_{art_id}_jp_{i}.manifest.json"
            shutil.rmtree(tmp, ignore_errors=True)
            manifest.unlink(missing_ok=True)
            jarde_parallel_samples.append(measure_process([
                str(jarde_bin), "source-tree",
                "--input", str(art_path),
                *env_args,
                "--style", "ergonomic",
                "--jobs", str(jobs),
                "--output-dir", str(tmp),
                "--manifest", str(manifest),
                "--format", "json",
            ]))
            shutil.rmtree(tmp, ignore_errors=True)
            manifest.unlink(missing_ok=True)

            # jarde serial (JARs only; WAR worker scaling is measured in bulk_export)
            if run_serial:
                tmp = work_dir / f"run_{art_id}_j1_{i}"
                manifest = work_dir / f"run_{art_id}_j1_{i}.manifest.json"
                shutil.rmtree(tmp, ignore_errors=True)
                manifest.unlink(missing_ok=True)
                jarde_serial_samples.append(measure_process([
                    str(jarde_bin), "source-tree",
                    "--input", str(art_path),
                    *env_args,
                    "--style", "ergonomic",
                    "--jobs", "1",
                    "--output-dir", str(tmp),
                    "--manifest", str(manifest),
                    "--format", "json",
                ]))
                shutil.rmtree(tmp, ignore_errors=True)
                manifest.unlink(missing_ok=True)

            # jadx parallel (never concurrent with another jadx process)
            if jadx_bin:
                tmp = work_dir / f"run_{art_id}_jadx_{i}"
                shutil.rmtree(tmp, ignore_errors=True)
                jadx_parallel_samples.append(measure_process([
                    jadx_bin, "--no-res", "-j", str(jobs), "-d", str(tmp), str(art_path),
                ]))
                shutil.rmtree(tmp, ignore_errors=True)

        jarde_p_sum = summarize_samples(jarde_parallel_samples)
        row: dict[str, Any] = {
            "artifact_id": art_id,
            "kind": art["kind"],
            "jobs": jobs,
            "jarde_source_tree_parallel": jarde_p_sum,
            "jarde_delivery": jarde_delivery,
        }
        if jarde_serial_samples:
            jarde_1_sum = summarize_samples(jarde_serial_samples)
            row["jarde_source_tree_serial"] = jarde_1_sum
            row["jarde_scaling_ratio"] = round(
                jarde_1_sum["wall_s_median"] / max(jarde_p_sum["wall_s_median"], 1e-6), 2
            )
        if jadx_parallel_samples:
            row["jadx_parallel"] = summarize_samples(jadx_parallel_samples)
            row["jadx_delivery"] = jadx_delivery
        results.append(row)
    return results


def run_bulk_export_suite(
    jarde_bin: Path,
    artifacts: list[dict[str, Any]],
    war_envs: dict[str, dict[str, Any]],
    *,
    repeats: int,
    worker_grid: list[int],
    work_dir: Path,
) -> list[dict[str, Any]]:
    results = []
    for art in artifacts:
        if not art.get("bulk_export"):
            continue
        art_id = art["id"]
        art_path = Path(art["path"])
        env_args = war_envs[art_id]["cli_args"] if art["kind"] == "war" else ["--policy", "plain-jar"]
        print(f"  [bulk-export] {art_id} workers={worker_grid} (n={repeats}) ...", flush=True)

        by_workers: dict[str, Any] = {}
        delivery: dict[str, Any] | None = None

        # Warmup once per worker count
        for w in worker_grid:
            out_jsonl = work_dir / f"warm_export_{art_id}_w{w}.jsonl"
            out_jsonl.unlink(missing_ok=True)
            measure_process([
                str(jarde_bin), "export",
                "--input", str(art_path),
                *env_args,
                "--jobs", str(w),
                "--output", str(out_jsonl),
            ])
            if delivery is None and out_jsonl.is_file():
                delivery = parse_export_jsonl_summary(out_jsonl)
            out_jsonl.unlink(missing_ok=True)

        samples_map: dict[int, list[dict[str, Any]]] = {w: [] for w in worker_grid}
        for i in range(repeats):
            for w in worker_grid:
                out_jsonl = work_dir / f"run_export_{art_id}_w{w}_{i}.jsonl"
                out_jsonl.unlink(missing_ok=True)
                samples_map[w].append(measure_process([
                    str(jarde_bin), "export",
                    "--input", str(art_path),
                    *env_args,
                    "--jobs", str(w),
                    "--output", str(out_jsonl),
                ]))
                out_jsonl.unlink(missing_ok=True)

        for w in worker_grid:
            by_workers[str(w)] = summarize_samples(samples_map[w])

        scaling = None
        if "1" in by_workers and str(max(worker_grid)) in by_workers:
            w1 = by_workers["1"]["wall_s_median"]
            wn = by_workers[str(max(worker_grid))]["wall_s_median"]
            scaling = round(w1 / max(wn, 1e-6), 2)

        results.append({
            "artifact_id": art_id,
            "worker_grid": worker_grid,
            "by_workers": by_workers,
            "max_scaling_ratio": scaling,
            "delivery": delivery,
        })
    return results


def run_on_demand_suite(
    jarde_bin: Path,
    jadx_bin: str | None,
    artifacts: list[dict[str, Any]],
    java_base_jmod: Path | None,
    *,
    repeats: int,
    work_dir: Path,
) -> list[dict[str, Any]]:
    by_id = {a["id"]: a for a in artifacts}
    tasks: list[dict[str, Any]] = []

    def add_task(
        task_id: str,
        category: str,
        tool: str,
        artifact_id: str,
        target: str,
        cmd_builder,
    ) -> None:
        if artifact_id not in by_id:
            return
        tasks.append({
            "id": task_id,
            "category": category,
            "tool": tool,
            "artifact_id": artifact_id,
            "target": target,
            "cmd_builder": cmd_builder,
        })

    # 1. Single-class decompilation: same delivery unit (one class .java)
    for art_id, cls_internal in [
        ("bcprov-jdk15on-152", "org/bouncycastle/asn1/ASN1Object"),
        ("guava-33.4.8-jre", "com/google/common/base/Joiner"),
        ("gson-2.13.2", "com/google/gson/JsonParser"),
    ]:
        if art_id not in by_id:
            continue
        art_path = by_id[art_id]["path"]
        cls_dotted = cls_internal.replace("/", ".")
        add_task(
            f"class_source_{art_id}",
            "single_class",
            "jarde",
            art_id,
            cls_internal,
            lambda _i, p=art_path, c=cls_internal: (
                [str(jarde_bin), "class-source", "--input", str(p), "--policy", "plain-jar",
                 "--class", c, "--style", "ergonomic", "--format", "text"],
                None,
            ),
        )
        if jadx_bin:
            add_task(
                f"jadx_single_class_{art_id}",
                "single_class",
                "jadx",
                art_id,
                cls_dotted,
                lambda i, p=art_path, c=cls_dotted, aid=art_id: (
                    [jadx_bin, "--no-res", "--single-class", c,
                     "-d", str(work_dir / f"jadx_sc_{aid}_{i}"), str(p)],
                    work_dir / f"jadx_sc_{aid}_{i}",
                ),
            )

    # 2. Single-class with explicit `--boot-jmod java.base.jmod --release 23`
    if "gson-2.13.2" in by_id and java_base_jmod is not None:
        p = by_id["gson-2.13.2"]["path"]
        add_task(
            "class_source_gson_boot_jmod",
            "single_class_boot_jmod",
            "jarde",
            "gson-2.13.2",
            "com/google/gson/JsonParser (+ java.base.jmod)",
            lambda _i, path=p, jmod=java_base_jmod: (
                [str(jarde_bin), "class-source", "--input", str(path), "--policy", "plain-jar",
                 "--boot-jmod", str(jmod), "--release", "23",
                 "--class", "com/google/gson/JsonParser", "--style", "ergonomic", "--format", "text"],
                None,
            ),
        )

    # 3. Single-method recovery
    for art_id, cls_name, m_name, m_desc in [
        ("bcprov-jdk15on-152", "org/bouncycastle/asn1/ASN1Object", "<init>", "()V"),
        ("gson-2.13.2", "com/google/gson/JsonParser", "parseString", "(Ljava/lang/String;)Lcom/google/gson/JsonElement;"),
    ]:
        if art_id not in by_id:
            continue
        p = by_id[art_id]["path"]
        add_task(
            f"recover_{art_id}",
            "single_method",
            "jarde",
            art_id,
            f"{cls_name}.{m_name}{m_desc}",
            lambda _i, path=p, c=cls_name, mn=m_name, md=m_desc: (
                [str(jarde_bin), "recover", "--input", str(path), "--policy", "plain-jar",
                 "--class-name", c, "--method-name", mn, "--descriptor", md,
                 "--style", "ergonomic", "--format", "text"],
                None,
            ),
        )

    # 4. Symbolic bytecode disassembly
    for art_id, cls_name, m_name, m_desc in [
        ("commons-codec-1.15", "org/apache/commons/codec/binary/BinaryCodec", "fromAscii", "([B)[B"),
        ("bcprov-jdk15on-152", "org/bouncycastle/asn1/ASN1Object", "getEncoded", "()[B"),
    ]:
        if art_id not in by_id:
            continue
        p = by_id[art_id]["path"]
        add_task(
            f"disassemble_{art_id}",
            "disassemble",
            "jarde",
            art_id,
            f"{cls_name}.{m_name}{m_desc}",
            lambda _i, path=p, c=cls_name, mn=m_name, md=m_desc: (
                [str(jarde_bin), "disassemble", "--input", str(path),
                 "--class", c, "--method", mn, "--descriptor", md, "--format", "text"],
                None,
            ),
        )

    # 5. Pushdown filtered & paged class listing (`--prefix ... --limit 10`)
    for art_id, prefix in [
        ("commons-lang3-3.14.0", "org/apache/commons/lang3/time"),
        ("guava-33.4.8-jre", "com/google/common/hash"),
    ]:
        if art_id not in by_id:
            continue
        p = by_id[art_id]["path"]
        add_task(
            f"list_pushdown_{art_id}",
            "list_pushdown",
            "jarde",
            art_id,
            f"prefix={prefix} limit=10",
            lambda _i, path=p, pref=prefix: (
                [str(jarde_bin), "list-classes", "--input", str(path),
                 "--evidence", "declarations", "--prefix", pref, "--limit", "10", "--format", "json"],
                None,
            ),
        )

    # 6. Focus hot-region closure (foreground + same-class + external)
    for art_id, cls_name in [
        ("commons-codec-1.15", "org/apache/commons/codec/binary/BinaryCodec"),
        ("guava-33.4.8-jre", "com/google/common/base/Joiner"),
    ]:
        if art_id not in by_id:
            continue
        p = by_id[art_id]["path"]
        add_task(
            f"focus_{art_id}",
            "focus",
            "jarde",
            art_id,
            cls_name,
            lambda _i, path=p, c=cls_name: (
                [str(jarde_bin), "focus", "--input", str(path), "--policy", "plain-jar",
                 "--class-name", c, "--direction", "foreground",
                 "--include-same-class", "--include-external",
                 "--recover", "none", "--format", "json"],
                None,
            ),
        )

    results = []
    for t in tasks:
        print(f"  [on-demand] {t['id']} (n={repeats}) ...", flush=True)
        # Warmup once
        w_cmd, w_dir = t["cmd_builder"](-1)
        if w_dir:
            shutil.rmtree(w_dir, ignore_errors=True)
        warm = measure_process(w_cmd, capture_stdout=True)
        if w_dir:
            shutil.rmtree(w_dir, ignore_errors=True)

        extra: dict[str, Any] = {}
        if t["category"] == "list_pushdown" and warm["exit_code"] == 0:
            try:
                doc = json.loads(warm["stdout"])
                extra["class_headers_read"] = (doc.get("execution") or {}).get("usage", {}).get("class_headers")
                extra["returned_items"] = len(doc.get("items", []))
                extra["total_candidates"] = doc.get("total_candidates")
                extra["matched_candidates"] = doc.get("matched_candidates")
                extra["has_more"] = doc.get("has_more")
            except Exception:
                pass
        elif t["category"] == "focus" and warm["exit_code"] == 0:
            try:
                doc = json.loads(warm["stdout"])
                closure = doc.get("closure", {})
                extra["core_classes"] = len(closure.get("core_classes", []))
                extra["boundary_classes"] = len(closure.get("boundary_classes", []))
                extra["edges"] = len(closure.get("edges", []))
                extra["external_symbols"] = len(closure.get("external_symbols", []))
            except Exception:
                pass

        samples = []
        for i in range(repeats):
            cmd, tmp_dir = t["cmd_builder"](i)
            if tmp_dir:
                shutil.rmtree(tmp_dir, ignore_errors=True)
            samples.append(measure_process(cmd))
            if tmp_dir:
                shutil.rmtree(tmp_dir, ignore_errors=True)

        results.append({
            "id": t["id"],
            "category": t["category"],
            "tool": t["tool"],
            "artifact_id": t["artifact_id"],
            "target": t["target"],
            "metrics": summarize_samples(samples),
            "details": extra,
        })
    return results


def main() -> int:
    ap = argparse.ArgumentParser(description="Run reproducible jarde vs jadx benchmarks.")
    ap.add_argument("--jarde-bin", type=Path, default=REPO_ROOT / "target/release/jarde-cli")
    ap.add_argument("--jadx-bin", type=str, default=shutil.which("jadx"))
    ap.add_argument("--output", type=Path, required=True, help="Output JSON receipt path")
    ap.add_argument("--repeats", type=int, default=5, help="Interleaved repeats for whole-artifact suites")
    ap.add_argument("--ondemand-repeats", type=int, default=10, help="Repeats for cold on-demand suite")
    ap.add_argument("--jobs", type=int, default=min(6, os.cpu_count() or 4), help="Parallel worker count")
    ap.add_argument("--export-workers", type=str, default="1,2,4,8", help="Comma-separated export worker grid")
    ap.add_argument("--skip-jadx", action="store_true")
    args = ap.parse_args()

    jarde_bin = args.jarde_bin.resolve()
    if not jarde_bin.is_file():
        print(f"ERROR: jarde-cli binary not found at {jarde_bin}; build with `cargo build --release -p jarde-cli --locked`.", file=sys.stderr)
        return 2

    jadx_bin = None if args.skip_jadx else args.jadx_bin
    worker_grid = [int(x.strip()) for x in args.export_workers.split(",") if x.strip()]

    corpus = []
    for spec in default_corpus_specs():
        p = Path(spec["path"])
        if not p.is_file():
            print(f"WARNING: skipping missing corpus artifact {spec['id']} ({p})", file=sys.stderr)
            continue
        corpus.append({
            **spec,
            "path": str(p.resolve()),
            "bytes": p.stat().st_size,
            "sha256": sha256_file(p),
        })

    if not corpus:
        print("ERROR: no corpus artifacts found on disk.", file=sys.stderr)
        return 2

    java_base_jmod = find_java_base_jmod()
    load_before = os.getloadavg() if hasattr(os, "getloadavg") else None

    with tempfile.TemporaryDirectory(prefix="jarde-bench-") as tmp_root:
        work_dir = Path(tmp_root)
        war_envs: dict[str, dict[str, Any]] = {}
        for art in corpus:
            if art["kind"] == "war":
                war_envs[art["id"]] = build_war_environment(jarde_bin, Path(art["path"]), work_dir)

        print(f"Running benchmarks on {len(corpus)} real artifacts (jobs={args.jobs}, repeats={args.repeats}) ...", flush=True)
        source_tree_res = run_source_tree_suite(
            jarde_bin, jadx_bin, corpus, war_envs,
            repeats=args.repeats, jobs=args.jobs, work_dir=work_dir,
        )
        bulk_export_res = run_bulk_export_suite(
            jarde_bin, corpus, war_envs,
            repeats=args.repeats, worker_grid=worker_grid, work_dir=work_dir,
        )
        on_demand_res = run_on_demand_suite(
            jarde_bin, jadx_bin, corpus, java_base_jmod,
            repeats=args.ondemand_repeats, work_dir=work_dir,
        )

    load_after = os.getloadavg() if hasattr(os, "getloadavg") else None
    receipt = {
        "schema_version": 2,
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "git": git_info(),
        "machine": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "cpu_count": os.cpu_count(),
            "load_before": load_before,
            "load_after": load_after,
        },
        "tools": {
            "jarde_cli": str(jarde_bin),
            "jarde_cli_sha256": sha256_file(jarde_bin),
            "jarde_cli_version": detect_tool_version([str(jarde_bin), "--version"]),
            "jadx_bin": jadx_bin,
            "jadx_version": detect_tool_version([jadx_bin, "--version"]) if jadx_bin else None,
            "java_version": detect_tool_version(["java", "-version"]),
            "javac_version": detect_tool_version(["javac", "-version"]),
            "java_base_jmod": str(java_base_jmod) if java_base_jmod else None,
        },
        "config": {
            "repeats": args.repeats,
            "ondemand_repeats": args.ondemand_repeats,
            "jobs": args.jobs,
            "export_workers": worker_grid,
        },
        "corpus": [
            {
                "id": a["id"],
                "kind": a["kind"],
                "bytes": a["bytes"],
                "sha256": a["sha256"],
                "note": a["note"],
                **(
                    {
                        "environment": {
                            "scope": json.loads(war_envs[a["id"]]["scope_json"]),
                            "policy": "explicit-classpath",
                            "root_count": war_envs[a["id"]]["root_count"],
                            "roots_sha256": war_envs[a["id"]]["roots_sha256"],
                        }
                    }
                    if a["kind"] == "war"
                    else {
                        "environment": {
                            "scope": {"kind": "snapshot_all"},
                            "policy": "plain-jar",
                        }
                    }
                ),
            }
            for a in corpus
        ],
        "source_tree": source_tree_res,
        "bulk_export": bulk_export_res,
        "on_demand": on_demand_res,
    }

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Saved benchmark receipt to {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
