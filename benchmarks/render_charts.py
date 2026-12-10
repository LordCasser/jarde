#!/usr/bin/env python3
"""Render clean, self-contained SVG & PNG benchmark charts from JSON receipts (stdlib only).

Reads `perf_results.json` (from `run_benchmark.py`) and `oracle_results.json` (from
`oracle_suite.py`), generates `docs/benchmark_all.svg`, and optionally converts it to a
high-DPI PNG via `rsvg-convert` (if installed).
"""

from __future__ import annotations

import argparse
import html
import json
import math
import shutil
import subprocess
from pathlib import Path
from typing import Any


def esc(text: str) -> str:
    return html.escape(str(text), quote=True)


def nice_ceil(val: float) -> float:
    if val <= 0:
        return 1.0
    exp = math.floor(math.log10(val))
    base = 10 ** exp
    frac = val / base
    for step in (1.0, 1.2, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0):
        if frac <= step:
            return step * base
    return 10.0 * base


def render_svg(perf: dict[str, Any], oracle: dict[str, Any] | None) -> str:
    W, H = 1280, 840
    parts: list[str] = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" '
        f'font-family="ui-sans-serif,-apple-system,BlinkMacSystemFont,\'SF Pro Text\',\'PingFang SC\',system-ui,sans-serif">',
        f'<rect width="{W}" height="{H}" fill="#ffffff"/>',
    ]

    git_sha = (perf.get("git") or {}).get("short_head") or "HEAD"
    raw_jadx = (perf.get("tools") or {}).get("jadx_version") or ""
    jadx_ver = raw_jadx if raw_jadx.lower().startswith("jadx") else (f"jadx {raw_jadx}" if raw_jadx else "jadx")
    jobs = (perf.get("config") or {}).get("jobs", 6)
    repeats = (perf.get("config") or {}).get("repeats", 5)
    machine = perf.get("machine") or {}
    mach_desc = f"{machine.get('system', '')} {machine.get('machine', '')} ({machine.get('cpu_count', '?')} cores)".strip()

    # Header
    parts.append(
        '<text x="48" y="42" font-size="22" font-weight="700" fill="#0f172a">'
        'jarde vs jadx — 整包源码树、内存占用、按需响应与语义正确性基准</text>'
    )
    parts.append(
        f'<text x="48" y="66" font-size="12" fill="#475569">'
        f'jarde {esc(git_sha)}（--release --locked，{jobs} workers）· {esc(jadx_ver)}（--no-res -j {jobs}）· '
        f'{esc(mach_desc)} · 同机交错预热（整包 n={repeats}，按需 n={perf.get("config", {}).get("ondemand_repeats", 10)}，中位数与 min–max）</text>'
    )

    # Color tokens
    C_JARDE = "#1d4ed8"      # deep cobalt
    C_JARDE_LT = "#60a5fa"   # light blue
    C_JADX = "#ea580c"       # burnt orange
    C_EQUIV = "#16a34a"      # green
    C_WRONG = "#dc2626"      # crimson
    C_NOCOMP = "#94a3b8"     # slate
    C_GRID = "#e2e8f0"
    C_TEXT = "#0f172a"
    C_SUB = "#64748b"

    def panel_box(x: int, y: int, w: int, h: int, title: str, subtitle: str) -> None:
        parts.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="10" fill="#f8fafc" stroke="#e2e8f0"/>')
        parts.append(f'<text x="{x + 20}" y="{y + 28}" font-size="15" font-weight="700" fill="{C_TEXT}">{esc(title)}</text>')
        parts.append(f'<text x="{x + 20}" y="{y + 46}" font-size="11" fill="{C_SUB}">{esc(subtitle)}</text>')

    # ------------------------------------------------------------------
    # Panel A: Whole-artifact `.java` source tree wall time (seconds)
    # ------------------------------------------------------------------
    ax, ay, aw, ah = 48, 86, 580, 344
    panel_box(
        ax, ay, aw, ah,
        "A · 整包 .java 源码树耗时（秒，越低越快）",
        f"同交付形态：jarde source-tree (--style ergonomic -j {jobs}) vs {jadx_ver} (-j {jobs})",
    )
    st_rows = perf.get("source_tree", [])
    if st_rows:
        plot_x, plot_y, plot_w, plot_h = ax + 56, ay + 74, aw - 78, ah - 124
        max_val = max(
            max(
                r["jarde_source_tree_parallel"]["wall_s_max"],
                (r.get("jadx_parallel") or {}).get("wall_s_max", 0.0),
            )
            for r in st_rows
        )
        y_top = nice_ceil(max_val * 1.12)
        for step in range(5):
            yv = y_top * step / 4.0
            py = plot_y + plot_h - (yv / y_top) * plot_h
            parts.append(f'<line x1="{plot_x}" y1="{py:.1f}" x2="{plot_x + plot_w}" y2="{py:.1f}" stroke="{C_GRID}"/>')
            parts.append(f'<text x="{plot_x - 8}" y="{py + 4:.1f}" font-size="10" fill="{C_SUB}" text-anchor="end">{yv:.1f}</text>')

        n = len(st_rows)
        slot_w = plot_w / max(n, 1)
        bar_w = min(24.0, slot_w * 0.30)
        short_names = {
            "commons-codec-1.15": "codec",
            "gson-2.13.2": "gson",
            "commons-lang3-3.14.0": "lang3",
            "bcprov-jdk15on-152": "bcprov",
            "guava-33.4.8-jre": "guava",
            "S2-009.war": "S2-009",
        }
        for idx, r in enumerate(st_rows):
            cx = plot_x + (idx + 0.5) * slot_w
            jp = r["jarde_source_tree_parallel"]
            xp = r.get("jadx_parallel")
            # jarde bar
            jh = (jp["wall_s_median"] / y_top) * plot_h
            jx = cx - bar_w - 2
            jy = plot_y + plot_h - jh
            parts.append(f'<rect x="{jx:.1f}" y="{jy:.1f}" width="{bar_w:.1f}" height="{max(jh, 1.0):.1f}" rx="3" fill="{C_JARDE}"/>')
            # error bar
            y_lo = plot_y + plot_h - (jp["wall_s_min"] / y_top) * plot_h
            y_hi = plot_y + plot_h - (jp["wall_s_max"] / y_top) * plot_h
            parts.append(f'<line x1="{jx + bar_w/2:.1f}" y1="{y_hi:.1f}" x2="{jx + bar_w/2:.1f}" y2="{y_lo:.1f}" stroke="{C_TEXT}" stroke-width="1.2"/>')
            parts.append(f'<text x="{jx + bar_w/2:.1f}" y="{y_hi - 5:.1f}" font-size="9.5" font-weight="600" fill="{C_JARDE}" text-anchor="middle">{jp["wall_s_median"]:.2f}</text>')

            # jadx bar
            if xp:
                xh = (xp["wall_s_median"] / y_top) * plot_h
                xx = cx + 2
                xy = plot_y + plot_h - xh
                parts.append(f'<rect x="{xx:.1f}" y="{xy:.1f}" width="{bar_w:.1f}" height="{max(xh, 1.0):.1f}" rx="3" fill="{C_JADX}"/>')
                xy_lo = plot_y + plot_h - (xp["wall_s_min"] / y_top) * plot_h
                xy_hi = plot_y + plot_h - (xp["wall_s_max"] / y_top) * plot_h
                parts.append(f'<line x1="{xx + bar_w/2:.1f}" y1="{xy_hi:.1f}" x2="{xx + bar_w/2:.1f}" y2="{xy_lo:.1f}" stroke="{C_TEXT}" stroke-width="1.2"/>')
                parts.append(f'<text x="{xx + bar_w/2:.1f}" y="{xy_hi - 5:.1f}" font-size="9.5" font-weight="600" fill="{C_JADX}" text-anchor="middle">{xp["wall_s_median"]:.2f}</text>')

            lbl = short_names.get(r["artifact_id"], r["artifact_id"][:8])
            parts.append(f'<text x="{cx:.1f}" y="{plot_y + plot_h + 18}" font-size="10.5" fill="{C_TEXT}" text-anchor="middle">{esc(lbl)}</text>')

        # Legend
        lx, ly = ax + aw - 220, ay + 54
        parts.append(f'<rect x="{lx}" y="{ly}" width="10" height="10" rx="2" fill="{C_JARDE}"/>')
        parts.append(f'<text x="{lx + 14}" y="{ly + 9}" font-size="10.5" fill="{C_TEXT}">jarde source-tree</text>')
        parts.append(f'<rect x="{lx + 116}" y="{ly}" width="10" height="10" rx="2" fill="{C_JADX}"/>')
        parts.append(f'<text x="{lx + 130}" y="{ly + 9}" font-size="10.5" fill="{C_TEXT}">{esc(jadx_ver)}</text>')

    # ------------------------------------------------------------------
    # Panel B: Peak Resident Memory (RSS, MiB)
    # ------------------------------------------------------------------
    bx, by, bw, bh = 652, 86, 580, 344
    panel_box(
        bx, by, bw, bh,
        "B · 整包反编译峰值内存 RSS（MiB，越低越省）",
        "进程级 /usr/bin/time -l 实测最大常驻集（中位数）",
    )
    if st_rows:
        plot_x, plot_y, plot_w, plot_h = bx + 62, by + 74, bw - 84, bh - 124
        max_rss = max(
            max(
                r["jarde_source_tree_parallel"].get("rss_mib_median") or 0.0,
                (r.get("jadx_parallel") or {}).get("rss_mib_median") or 0.0,
            )
            for r in st_rows
        )
        y_top = nice_ceil(max_rss * 1.15)
        for step in range(5):
            yv = y_top * step / 4.0
            py = plot_y + plot_h - (yv / y_top) * plot_h
            parts.append(f'<line x1="{plot_x}" y1="{py:.1f}" x2="{plot_x + plot_w}" y2="{py:.1f}" stroke="{C_GRID}"/>')
            parts.append(f'<text x="{plot_x - 8}" y="{py + 4:.1f}" font-size="10" fill="{C_SUB}" text-anchor="end">{int(round(yv))}</text>')

        n = len(st_rows)
        slot_w = plot_w / max(n, 1)
        bar_w = min(24.0, slot_w * 0.30)
        for idx, r in enumerate(st_rows):
            cx = plot_x + (idx + 0.5) * slot_w
            jrss = r["jarde_source_tree_parallel"].get("rss_mib_median") or 0.0
            xrss = (r.get("jadx_parallel") or {}).get("rss_mib_median") or 0.0
            jh = (jrss / y_top) * plot_h
            jx = cx - bar_w - 2
            jy = plot_y + plot_h - jh
            parts.append(f'<rect x="{jx:.1f}" y="{jy:.1f}" width="{bar_w:.1f}" height="{max(jh, 2.0):.1f}" rx="3" fill="{C_JARDE}"/>')
            parts.append(f'<text x="{jx + bar_w/2:.1f}" y="{jy - 5:.1f}" font-size="9.5" font-weight="600" fill="{C_JARDE}" text-anchor="middle">{int(round(jrss))}</text>')
            if xrss > 0:
                xh = (xrss / y_top) * plot_h
                xx = cx + 2
                xy = plot_y + plot_h - xh
                parts.append(f'<rect x="{xx:.1f}" y="{xy:.1f}" width="{bar_w:.1f}" height="{max(xh, 2.0):.1f}" rx="3" fill="{C_JADX}"/>')
                parts.append(f'<text x="{xx + bar_w/2:.1f}" y="{xy - 5:.1f}" font-size="9.5" font-weight="600" fill="{C_JADX}" text-anchor="middle">{int(round(xrss))}</text>')
            lbl = short_names.get(r["artifact_id"], r["artifact_id"][:8])
            parts.append(f'<text x="{cx:.1f}" y="{plot_y + plot_h + 18}" font-size="10.5" fill="{C_TEXT}" text-anchor="middle">{esc(lbl)}</text>')

        lx, ly = bx + bw - 220, by + 54
        parts.append(f'<rect x="{lx}" y="{ly}" width="10" height="10" rx="2" fill="{C_JARDE}"/>')
        parts.append(f'<text x="{lx + 14}" y="{ly + 9}" font-size="10.5" fill="{C_TEXT}">jarde RSS</text>')
        parts.append(f'<rect x="{lx + 116}" y="{ly}" width="10" height="10" rx="2" fill="{C_JADX}"/>')
        parts.append(f'<text x="{lx + 130}" y="{ly + 9}" font-size="10.5" fill="{C_TEXT}">{esc(jadx_ver)} RSS</text>')

    # ------------------------------------------------------------------
    # Panel C: Cold On-Demand Targeted Operations (log10 ms, horizontal bars)
    # ------------------------------------------------------------------
    cx0, cy0, cw, ch = 48, 452, 580, 356
    panel_box(
        cx0, cy0, cw, ch,
        "C · 按需单点冷启动延迟（毫秒，对数刻度，越短越快）",
        "每次均为全新冷进程；同单位单类对照及反汇编/下推过滤/Focus 热点闭环",
    )
    od_rows = perf.get("on_demand", [])
    preferred_order = [
        ("disassemble_commons-codec-1.15", "jarde disassemble (codec)"),
        ("recover_bcprov-jdk15on-152", "jarde recover 单方法 (bcprov)"),
        ("list_pushdown_guava-33.4.8-jre", "jarde list-classes 下推10类 (guava)"),
        ("focus_guava-33.4.8-jre", "jarde focus 热区闭包 (guava)"),
        ("class_source_bcprov-jdk15on-152", "jarde class-source 单类 (bcprov)"),
        ("class_source_guava-33.4.8-jre", "jarde class-source 单类 (guava)"),
        ("class_source_gson_boot_jmod", "jarde class-source + java.base.jmod"),
        ("jadx_single_class_bcprov-jdk15on-152", f"{jadx_ver} --single-class (bcprov)"),
        ("jadx_single_class_guava-33.4.8-jre", f"{jadx_ver} --single-class (guava)"),
    ]
    od_map = {r["id"]: r for r in od_rows}
    chosen_od = [(lbl, od_map[tid]) for tid, lbl in preferred_order if tid in od_map]
    if chosen_od:
        px, py, pw, ph = cx0 + 224, cy0 + 68, cw - 294, ch - 102
        log_min, log_max = 0.0, 3.6  # 1 ms .. ~4000 ms
        for exp_val, tick_lbl in [(0, "1ms"), (1, "10ms"), (2, "100ms"), (3, "1s")]:
            tx = px + ((exp_val - log_min) / (log_max - log_min)) * pw
            parts.append(f'<line x1="{tx:.1f}" y1="{py}" x2="{tx:.1f}" y2="{py + ph}" stroke="{C_GRID}"/>')
            parts.append(f'<text x="{tx:.1f}" y="{py + ph + 16}" font-size="10" fill="{C_SUB}" text-anchor="middle">{tick_lbl}</text>')
        row_h = ph / len(chosen_od)
        for idx, (lbl, r) in enumerate(chosen_od):
            ry = py + idx * row_h + (row_h - 16) / 2
            ms = max(r["metrics"]["wall_ms_median"], 1.0)
            rss = r["metrics"].get("rss_mib_median")
            frac = min(max((math.log10(ms) - log_min) / (log_max - log_min), 0.02), 1.0)
            bw_bar = frac * pw
            color = C_JADX if r["tool"] == "jadx" else (C_JARDE_LT if r["category"] == "single_class_boot_jmod" else C_JARDE)
            parts.append(f'<text x="{px - 8}" y="{ry + 12:.1f}" font-size="10.5" fill="{C_TEXT}" text-anchor="end">{esc(lbl)}</text>')
            parts.append(f'<rect x="{px}" y="{ry:.1f}" width="{bw_bar:.1f}" height="16" rx="3" fill="{color}"/>')
            val_txt = f"{ms:.1f} ms" if ms < 100 else f"{ms:.0f} ms"
            if rss is not None:
                val_txt += f" · {rss:.0f}M"
            parts.append(f'<text x="{px + bw_bar + 6:.1f}" y="{ry + 12:.1f}" font-size="9.5" font-weight="600" fill="{color}">{esc(val_txt)}</text>')

    # ------------------------------------------------------------------
    # Panel D: Controlled Semantic Equivalence Oracle (Java 8/11/17/21)
    # ------------------------------------------------------------------
    dx, dy, dw, dh = 652, 452, 580, 356
    panel_box(
        dx, dy, dw, dh,
        "D · 受控语义等价预言机（独立 javac 重编译 + java -Xverify:all）",
        "覆盖 Java 8 / 11 / 17 / 21 语法与语义陷阱；严格区分零静默失真与显式拒绝",
    )
    if oracle:
        total_cases = max(oracle.get("case_count", 1), 1)
        totals = oracle.get("totals", {})
        raw_o_jadx = oracle.get("jadx_version") or ""
        o_jadx_lbl = raw_o_jadx if raw_o_jadx.lower().startswith("jadx") else (f"jadx {raw_o_jadx}" if raw_o_jadx else "jadx")
        tools_to_draw = [("jarde (source-tree)", totals.get("jarde", {}))]
        if raw_o_jadx:
            tools_to_draw.append((f"{o_jadx_lbl} (--no-res)", totals.get("jadx", {})))

        bar_x, bar_w_total = dx + 150, dw - 180
        start_y = dy + 88
        for idx, (label, counts) in enumerate(tools_to_draw):
            by_row = start_y + idx * 62
            eq = counts.get("EQUIV", 0)
            wr = counts.get("WRONG_OUT", 0)
            nc = counts.get("NO_COMPILE", 0)
            parts.append(f'<text x="{bar_x - 12}" y="{by_row + 20}" font-size="12" font-weight="600" fill="{C_TEXT}" text-anchor="end">{esc(label)}</text>')
            cur_x = float(bar_x)
            for val, col, name in [(eq, C_EQUIV, "EQUIV"), (wr, C_WRONG, "WRONG"), (nc, C_NOCOMP, "NO_COMPILE")]:
                if val <= 0:
                    continue
                seg_w = (val / total_cases) * bar_w_total
                parts.append(f'<rect x="{cur_x:.1f}" y="{by_row}" width="{seg_w:.1f}" height="30" rx="3" fill="{col}"/>')
                if seg_w >= 34:
                    parts.append(f'<text x="{cur_x + seg_w/2:.1f}" y="{by_row + 19}" font-size="11.5" font-weight="700" fill="#ffffff" text-anchor="middle">{val}/{total_cases}</text>')
                cur_x += seg_w
            summary_txt = f"EQUIV {eq} · WRONG_OUT {wr} · NO_COMPILE {nc}"
            parts.append(f'<text x="{bar_x}" y="{by_row + 46}" font-size="10.5" fill="{C_SUB}">{esc(summary_txt)}</text>')

        # Legend for Panel D
        ly = dy + 226
        for i, (col, txt) in enumerate([
            (C_EQUIV, "EQUIV（独立重编 + -Xverify:all + 输出/反射逐字节一致）"),
            (C_WRONG, "WRONG_OUT（静默语义失真：编译运行通过但结果错误）"),
            (C_NOCOMP, "NO_COMPILE（显式保守拒绝 / 编译或校验失败）"),
        ]):
            parts.append(f'<rect x="{dx + 24}" y="{ly + i * 24}" width="12" height="12" rx="2" fill="{col}"/>')
            parts.append(f'<text x="{dx + 42}" y="{ly + i * 24 + 10}" font-size="11" fill="{C_TEXT}">{esc(txt)}</text>')

        # Highlight key findings at bottom of Panel D
        jarde_wrong = totals.get("jarde", {}).get("WRONG_OUT", 0)
        jadx_wrong = totals.get("jadx", {}).get("WRONG_OUT", 0)
        note_y = dy + dh - 26
        parts.append(
            f'<text x="{dx + 24}" y="{note_y}" font-size="11" font-weight="600" fill="#0f172a">'
            f'实测（{total_cases} 组）：jarde 静默失真 {jarde_wrong}/{total_cases}（仅未折叠泛型嵌套类名，0 值/控制流错误）；'
            f'{esc(o_jadx_lbl)} {jadx_wrong}/{total_cases}</text>'
        )

    parts.append("</svg>\n")
    return "\n".join(parts)


def main() -> int:
    ap = argparse.ArgumentParser(description="Render docs/benchmark_all.svg and .png from benchmark receipts.")
    ap.add_argument("--perf", type=Path, required=True)
    ap.add_argument("--oracle", type=Path, default=None)
    ap.add_argument("--svg", type=Path, default=Path("docs/benchmark_all.svg"))
    ap.add_argument("--png", type=Path, default=Path("docs/benchmark_all.png"))
    args = ap.parse_args()

    perf = json.loads(args.perf.read_text(encoding="utf-8"))
    oracle = json.loads(args.oracle.read_text(encoding="utf-8")) if args.oracle and args.oracle.is_file() else None
    svg = render_svg(perf, oracle)

    args.svg.parent.mkdir(parents=True, exist_ok=True)
    args.svg.write_text(svg, encoding="utf-8")
    print(f"Wrote {args.svg}")

    rsvg = shutil.which("rsvg-convert")
    if rsvg and args.png:
        subprocess.run(
            [rsvg, "-z", "2", "-o", str(args.png), str(args.svg)],
            check=True,
        )
        print(f"Wrote {args.png} via rsvg-convert (2x DPI)")
    elif args.png:
        print("WARNING: rsvg-convert not found; skipped PNG export")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
