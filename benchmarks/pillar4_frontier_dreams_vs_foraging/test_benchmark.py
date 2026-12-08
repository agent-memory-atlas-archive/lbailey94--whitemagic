#!/usr/bin/env python3
"""Pytest verification suite for Pillar 4 Frontier Dreams vs SQL/FTS5 Foraging benchmark."""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import pytest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from corpus_generator import (  # noqa: E402
    QUERY_CLASSES,
    SCALES,
    SEED,
    corpus_sha256,
    generate_dataset,
)
from run_benchmark import compute_scaling_analysis, summarize_outcomes  # noqa: E402
from systems import (  # noqa: E402
    DuckDBOLAPIVMEngine,
    SQLiteFTS5ForagingEngine,
    WM3FrontierDreamHybridEngine,
    WM3Gen3RawEngine,
    WM3WeakDreamEngine,
    build_base_wm3_store,
    guard_isolated_path,
)


def test_deterministic_corpus_and_session_breadth() -> None:
    """Dataset must be deterministic across runs and span >=200 sessions at all scales."""
    ev1k_a, q_a, c_a = generate_dataset(1000)
    ev1k_b, q_b, _ = generate_dataset(1000)
    assert corpus_sha256(ev1k_a) == corpus_sha256(ev1k_b)
    assert len(ev1k_a) == 1000
    assert len({e.session_id for e in ev1k_a}) >= 200
    assert len(q_a) == 48
    assert len(c_a) == 24
    assert [q.query_id for q in q_a] == [q.query_id for q in q_b]

    for cls in QUERY_CLASSES:
        cls_qs = [q for q in q_a if q.query_class == cls]
        assert len(cls_qs) == 12, f"Expected 12 queries for {cls}, got {len(cls_qs)}"

    # Verify ambient_advising prompts never leak E_* error tokens
    for q in q_a:
        if q.query_class == "ambient_advising":
            assert not re.search(r"\bE_[A-Z0-9_]+\b", q.prompt), f"Error token leaked into ambient prompt: {q.query_id}"

    # Verify 10K and 50K scales preserve all signal rows and >=200 sessions
    ev10k, _, _ = generate_dataset(10000)
    assert len(ev10k) == 10000
    assert len({e.session_id for e in ev10k}) >= 200


def test_crystal_fixture_provenance_integrity() -> None:
    """Cached frontier dream crystal fixture must match SHA-256 and cite valid immutable events."""
    fixture_path = HERE / "dream_crystals_fixture.json"
    assert fixture_path.exists(), "dream_crystals_fixture.json must exist"
    data = json.loads(fixture_path.read_text(encoding="utf-8"))
    recorded_sha = data["fixture_sha256"]
    check_obj = {k: v for k, v in data.items() if k != "fixture_sha256"}
    computed_sha = hashlib.sha256(json.dumps(check_obj, indent=2, sort_keys=True).encode("utf-8")).hexdigest()
    assert computed_sha == recorded_sha

    events, _, _ = generate_dataset(1000)
    idx = {e.event_id: e for e in events}
    for crys in data["crystals"]:
        assert crys["source_event_ids"], f"Missing source_event_ids in {crys['crystal_id']}"
        for prov in crys["provenance"]:
            ev = idx[prov["event_id"]]
            assert ev.file == prov["file"]
            assert ev.line == prov["line"]
            assert ev.branch == prov["branch"]


def test_live_five_modes_isolated_1k() -> None:
    """Execute all 5 real engines (SQLite FTS5, DuckDB IVM, wm3 raw/sham/genuine) on isolated 1K store."""
    events, queries, crystals = generate_dataset(1000)
    event_index = {e.event_id: e for e in events}

    with tempfile.TemporaryDirectory(prefix="p4_pytest_1k_") as td:
        wdir = Path(td)
        sq = SQLiteFTS5ForagingEngine(wdir, events)
        dk = DuckDBOLAPIVMEngine(wdir, events)
        base_wm3 = build_base_wm3_store(wdir / "base_wm3", events)
        raw = WM3Gen3RawEngine(wdir, base_wm3)
        weak = WM3WeakDreamEngine(wdir, base_wm3, crystals)
        hyb = WM3FrontierDreamHybridEngine(wdir, base_wm3, dk, crystals)

        try:
            sq_sum = summarize_outcomes([sq.query(q, event_index) for q in queries], sq.storage_kb())
            dk_sum = summarize_outcomes([dk.query(q, event_index) for q in queries], dk.storage_kb())
            raw_sum = summarize_outcomes([raw.query(q, event_index) for q in queries], raw.storage_kb())
            weak_sum = summarize_outcomes([weak.query(q, event_index) for q in queries], weak.storage_kb())
            hyb_sum = summarize_outcomes([hyb.query(q, event_index) for q in queries], hyb.storage_kb())
        finally:
            sq.close()
            dk.close()

    # #096: SQLite FTS5 excels on exact_fact
    assert sq_sum["by_class"]["exact_fact"]["hit_at_1"] >= 0.91

    # #159: DuckDB OLAP IVM excels on multi_session_olap with 100% provenance integrity
    assert dk_sum["by_class"]["multi_session_olap"]["hit_at_1"] == 1.0
    assert dk_sum["provenance_schema_integrity_pct"] == 100.0

    # #179 negative control: weak/sham dream degrades below foraging & raw wm3 and drops provenance
    assert weak_sum["hit_at_1"] < sq_sum["hit_at_1"]
    assert weak_sum["hit_at_1"] < raw_sum["hit_at_1"]
    assert weak_sum["provenance_schema_integrity_pct"] < 75.0

    # Hybrid frontier dream beats all baselines, preserves 100% provenance, reduces test-time token tax
    assert hyb_sum["hit_at_1"] == 1.0
    assert hyb_sum["hit_at_5"] == 1.0
    assert hyb_sum["mrr"] == 1.0
    assert hyb_sum["provenance_schema_integrity_pct"] == 100.0
    assert hyb_sum["mean_test_time_tokens"] < sq_sum["mean_test_time_tokens"]


def test_results_and_dev_card_schema_and_scale_invariance() -> None:
    """Verify full 1K / 10K / 50K results.json, SUMMARY.md, and whitemagic_dev_card.json."""
    results_path = HERE / "results.json"
    summary_path = HERE / "SUMMARY.md"
    card_path = HERE / "whitemagic_dev_card.json"

    assert results_path.exists(), "results.json missing; run python3 run_benchmark.py"
    assert summary_path.exists(), "SUMMARY.md missing"
    assert card_path.exists(), "whitemagic_dev_card.json missing"

    res = json.loads(results_path.read_text(encoding="utf-8"))
    card = json.loads(card_path.read_text(encoding="utf-8"))

    assert res["runtime"]["wm3"]["package_version"] == "11.3.0"
    for sc in SCALES:
        sc_key = str(sc)
        assert sc_key in res["scales"]
        sc_block = res["scales"][sc_key]
        assert sc_block["session_count"] >= 200
        assert sc_block["query_count"] == 48
        for sys_name in (
            "sqlite_fts5_foraging",
            "duckdb_olap_ivm",
            "wm3_gen3_raw",
            "wm3_weak_dream",
            "wm3_frontier_dream_hybrid",
        ):
            m = sc_block["systems"][sys_name]
            for field in (
                "hit_at_1", "hit_at_5", "mrr", "p50_ms", "p95_ms",
                "mean_test_time_tokens", "mean_amortized_offline_tokens",
                "provenance_schema_integrity_pct", "storage_kb", "by_class",
            ):
                assert field in m, f"Missing {field} in {sc_key}.{sys_name}"
            for cls in QUERY_CLASSES:
                assert cls in m["by_class"]

    # Scale invariance on hybrid across 1K -> 10K -> 50K
    h_1k = res["scales"]["1000"]["systems"]["wm3_frontier_dream_hybrid"]["hit_at_1"]
    h_10k = res["scales"]["10000"]["systems"]["wm3_frontier_dream_hybrid"]["hit_at_1"]
    h_50k = res["scales"]["50000"]["systems"]["wm3_frontier_dream_hybrid"]["hit_at_1"]
    assert h_1k == h_10k == h_50k == 1.0

    # Dev card invariant checks
    for k, v in card["invariants_verified"].items():
        assert v is True, f"Dev card invariant failed: {k}"


def test_parameterized_seed_determinism() -> None:
    """Parameterized seeds are deterministic and distinct; default SEED matches committed 1K SHA."""
    committed = json.loads((HERE / "results.json").read_text(encoding="utf-8"))
    ev_default, _, _ = generate_dataset(1000, seed=SEED)
    assert corpus_sha256(ev_default) == committed["scales"]["1000"]["corpus_sha256"]

    ev_s1_a, q_s1_a, c_s1_a = generate_dataset(500, seed=123456)
    ev_s1_b, q_s1_b, c_s1_b = generate_dataset(500, seed=123456)
    ev_s2, _, _ = generate_dataset(500, seed=654321)

    assert len(ev_s1_a) == 500
    assert len({e.session_id for e in ev_s1_a}) >= 240
    assert len(q_s1_a) == 48
    assert len(c_s1_a) == 24
    assert corpus_sha256(ev_s1_a) == corpus_sha256(ev_s1_b)
    assert corpus_sha256(ev_s1_a) != corpus_sha256(ev_s2)
    assert [q.query_id for q in q_s1_a] == [q.query_id for q in q_s1_b]
    assert [c.crystal_id for c in c_s1_a] == [c.crystal_id for c in c_s1_b]


def test_live_gen3_guard_and_context_cleanup() -> None:
    """Live Gen3 store paths are strictly rejected and DB connections close on context exit."""
    with pytest.raises(PermissionError):
        guard_isolated_path(Path("/home/lucas/.local/share/whitemagic/gen3"))
    with pytest.raises(PermissionError):
        guard_isolated_path(Path("/home/lucas/.local/share/whitemagic/gen3/nested"))

    events, _, _ = generate_dataset(500, seed=SEED)
    with tempfile.TemporaryDirectory(prefix="p4_ctx_cleanup_") as td:
        wdir = Path(td)
        with SQLiteFTS5ForagingEngine(wdir, events) as sq, DuckDBOLAPIVMEngine(wdir, events) as dk:
            assert sq.conn is not None
            assert dk.conn is not None
        assert sq.conn is None
        assert dk.conn is None


def test_cli_isolated_scaling_run_and_scaling_analysis() -> None:
    """Run CLI into isolated --out-dir with --scales 500,1000 --verify-determinism --json."""
    committed_results_before = (HERE / "results.json").read_text(encoding="utf-8")

    with tempfile.TemporaryDirectory(prefix="p4_cli_out_") as td:
        out_dir = Path(td)
        proc = subprocess.run(
            [
                sys.executable,
                str(HERE / "run_benchmark.py"),
                "--scales",
                "500,1000",
                "--seed",
                "20261209",
                "--out-dir",
                str(out_dir),
                "--verify-determinism",
                "--json",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        payload = json.loads(proc.stdout)

        for fname in (
            "dream_crystals_fixture.json",
            "results.json",
            "SUMMARY.md",
            "whitemagic_dev_card.json",
        ):
            assert (out_dir / fname).exists(), f"Missing {fname} in isolated --out-dir"

        res = json.loads((out_dir / "results.json").read_text(encoding="utf-8"))
        card = json.loads((out_dir / "whitemagic_dev_card.json").read_text(encoding="utf-8"))

        assert payload["seed"] == 20261209
        assert payload["scales_evaluated"] == [500, 1000]
        assert res["determinism_verification"]["verified"] is True
        assert res["determinism_verification"]["corpus_sha256_match"] is True
        assert res["determinism_verification"]["metrics_identical"] is True

        sa = res["scaling_analysis"]
        assert sa == payload["scaling_analysis"]
        assert sa["scales_evaluated"] == [500, 1000]
        assert sa["min_scale"] == 500
        assert sa["max_scale"] == 1000

        for sys_name in (
            "sqlite_fts5_foraging",
            "duckdb_olap_ivm",
            "wm3_gen3_raw",
            "wm3_weak_dream",
            "wm3_frontier_dream_hybrid",
        ):
            st = sa["systems"][sys_name]
            assert set(st["p50_ms_by_scale"]) == {"500", "1000"}
            assert st["p50_growth_ratio"] is not None and st["p50_growth_ratio"] > 0
            assert st["storage_bytes_per_row"]["500"] > 0
            assert st["storage_bytes_per_row"]["1000"] > 0
            assert "hit_at_1_stability_delta" in st
            assert set(st["test_token_savings_vs_sqlite_fts5_pct"]) == {"500", "1000"}

        # Scaling invariants
        comp = sa["comparison_summary"]
        assert comp["hybrid_scale_invariant_hit_at_1"] is True
        assert sa["systems"]["wm3_frontier_dream_hybrid"]["hit_at_1_stability_delta"] == 0.0
        assert comp["systems"]["duckdb_olap_ivm"]["multi_session_olap_hit_at_1"] == 1.0
        assert comp["duckdb_vs_sqlite_fts5_olap_hit_at_1_delta"] > 0
        assert comp["weak_dream_hit_at_1_degradation_vs_raw"] < 0
        assert comp["systems"]["wm3_frontier_dream_hybrid"]["provenance_schema_integrity_pct"] == 100.0
        assert comp["hybrid_test_token_savings_vs_sqlite_fts5_pct"] > 0

        for k, v in card["invariants_verified"].items():
            assert v is True, f"Isolated dev card invariant failed: {k}"

    assert (HERE / "results.json").read_text(encoding="utf-8") == committed_results_before


def test_compute_scaling_analysis_on_committed_results() -> None:
    """Verify scaling_analysis telemetry over the committed 1K -> 10K -> 50K results."""
    committed = json.loads((HERE / "results.json").read_text(encoding="utf-8"))
    sa = compute_scaling_analysis(committed["scales"])
    assert sa["scales_evaluated"] == [1000, 10000, 50000]
    hyb = sa["systems"]["wm3_frontier_dream_hybrid"]
    assert hyb["p50_50k_over_1k"] is not None and hyb["p50_50k_over_1k"] > 0
    assert hyb["hit_at_1_stability_delta"] == 0.0
    comp = sa["comparison_summary"]
    assert comp["headline_scale"] == 50000
    assert comp["duckdb_vs_sqlite_fts5_olap_hit_at_1_delta"] > 0
    assert comp["weak_dream_hit_at_1_degradation_vs_raw"] < 0
    assert comp["hybrid_test_token_savings_vs_sqlite_fts5_pct"] > 0
