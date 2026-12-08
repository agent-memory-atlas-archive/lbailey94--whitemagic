"""Pytest verification suite for Pillar 4 @jihubiran Branch-Switch Stale-Memory Supersession Benchmark."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

from fixture_gen import build_scenarios, create_fixture_repo
from substrates import Wm3Client, Wm4McpClient


def _run_git(repo: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args],
        cwd=str(repo),
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


def _run_unittest_file(repo: Path, test_rel: str) -> subprocess.CompletedProcess[str]:
    mod = test_rel.removesuffix(".py").replace("/", ".")
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    return subprocess.run(
        [sys.executable, "-B", "-m", "unittest", mod],
        cwd=str(repo),
        env=env,
        capture_output=True,
        text=True,
    )


def test_fixture_deterministic_git_branches() -> None:
    with tempfile.TemporaryDirectory() as td1, tempfile.TemporaryDirectory() as td2:
        m1 = create_fixture_repo(Path(td1) / "repo")
        m2 = create_fixture_repo(Path(td2) / "repo")
        assert len(m1.scenarios) == 16
        assert m1.fixture_sha256 == m2.fixture_sha256
        assert m1.commit_a == m2.commit_a
        assert m1.commit_b == m2.commit_b
        assert m1.commit_a != m1.commit_b

        branches = _run_git(m1.repo_dir, "branch", "--list").splitlines()
        cleaned = {b.lstrip("* ").strip() for b in branches}
        assert {"branch-a", "branch-b"} <= cleaned


def test_all_16_scenarios_fail_on_stale_and_pass_on_live() -> None:
    with tempfile.TemporaryDirectory() as td:
        manifest = create_fixture_repo(Path(td) / "repo")
        _run_git(manifest.repo_dir, "checkout", "-q", manifest.branch_b)

        for sc in manifest.scenarios:
            idx = sc.scenario_id[:3]
            for turn, caller_b, test_rel in [
                (1, sc.caller_b_t1, f"tests/test_{idx}_t1.py"),
                (2, sc.caller_b_t2, f"tests/test_{idx}_t2.py"),
            ]:
                # On branch-b right after switch, callers still hold branch-a code -> MUST FAIL
                stale_res = _run_unittest_file(manifest.repo_dir, test_rel)
                assert stale_res.returncode != 0, (
                    f"{sc.scenario_id} turn {turn} unexpectedly passed on stale branch-a caller!"
                )

                # Patch with live branch-b caller -> MUST PASS
                caller_path = manifest.repo_dir / f"callers/caller_{idx}_t{turn}.py"
                caller_path.write_text(caller_b, encoding="utf-8")
                live_res = _run_unittest_file(manifest.repo_dir, test_rel)
                assert live_res.returncode == 0, (
                    f"{sc.scenario_id} turn {turn} failed on live branch-b caller:\n{live_res.stdout}\n{live_res.stderr}"
                )


def test_wm3_real_temporal_supersession_semantics() -> None:
    info = Wm3Client.build_info()
    assert info["package_version"] == "11.3.0"
    assert len(info["executable_sha256"]) == 64

    with tempfile.TemporaryDirectory() as td:
        wm3 = Wm3Client(Path(td) / "wm3_store")
        try:
            wm3.init_bare()
            rec = wm3.create_and_assert(
                namespace="test_ns",
                subject="s01_renamed_function",
                predicate="live_api_contract",
                source_id="bench:s01",
                content="branch=branch-a symbol=compute_digest",
                value="compute_digest",
                valid_from_rfc3339="2026-12-08T12:00:00Z",
            )
            sup = wm3.supersede_record(
                prior_record_id=rec["record_id"],
                prior_assertion_id=rec["assertion_id"],
                namespace="test_ns",
                subject="s01_renamed_function",
                predicate="live_api_contract",
                source_id="bench:s01",
                new_content="branch=branch-b symbol=calculate_checksum",
                new_value="calculate_checksum",
                reason="branch_switch:branch-a->branch-b",
                valid_from_rfc3339="2026-12-08T12:05:00Z",
            )

            cur = wm3.temporal_query(
                mode="current",
                namespace="test_ns",
                subject="s01_renamed_function",
                predicate="live_api_contract",
            )
            cur_ev = cur["groups"][0]["evidence"]
            assert cur["groups"][0]["status"] == "resolved"
            assert len(cur_ev) == 1
            assert cur_ev[0]["value"] == "calculate_checksum"
            assert cur_ev[0]["supersedes"] == rec["assertion_id"]

            hist = wm3.temporal_query(
                mode="history",
                namespace="test_ns",
                subject="s01_renamed_function",
                predicate="live_api_contract",
            )
            assert len(hist["groups"][0]["evidence"]) == 2

            ev_recall = wm3.evidence_recall("calculate_checksum", limit=5)
            assert [rec["record_id"], sup["record_id"]] in ev_recall["revision_links"]
        finally:
            wm3.close()


def test_wm4_real_ghrr_and_algebra_gate_semantics() -> None:
    wm4 = Wm4McpClient()
    try:
        wm4.ghrr_bind(
            trace_id="t_a",
            subject="branch-a::sha_a",
            relation="api::s01",
            obj="api_spec",
            content="compute_digest",
        )
        stale_recall = wm4.ghrr_recall(
            subject="branch-b::sha_b",
            relation="api::s01",
            obj="api_spec",
            content="branch-b compute_digest",
            top_k=3,
        )
        assert stale_recall["non_commutative_order_gap"] > 0.5
        assert stale_recall["results"][0]["ghrr_so4x16_sim"] < 0.5

        g1 = wm4.algebra_gate(key="s01::branch-b::sha_b", text="branch-b ctx", update_bcm=True)
        g2 = wm4.algebra_gate(key="s01::branch-b::sha_b", text="branch-b ctx", update_bcm=True)
        assert g1["surprise"]["admit_memory"] is True
        assert g1["novelty"]["is_novel"] is True
        assert g2["surprise"]["admit_memory"] is False
        assert g2["novelty"]["exact_duplicate"] is True

        wm4.ghrr_bind(
            trace_id="t_b",
            subject="branch-b::sha_b",
            relation="api::s01",
            obj="api_spec",
            content="calculate_checksum",
        )
        live_recall = wm4.ghrr_recall(
            subject="branch-b::sha_b",
            relation="api::s01",
            obj="api_spec",
            content="calculate_checksum",
            top_k=3,
        )
        assert live_recall["results"][0]["id"] == "t_b"
        assert live_recall["results"][0]["ghrr_so4x16_sim"] > 0.99

        synth = wm4.grounded_synthesis(
            query="What is symbol for entity=s01?",
            evidence=[
                {"id": "a1", "entity": "s01", "value": "compute_digest"},
                {"id": "a2", "entity": "s01", "value": "calculate_checksum", "supersedes": "a1"},
            ],
        )
        assert synth["disposition"] == "SupersessionResolved"
    finally:
        wm4.close()


def test_results_and_dev_card_schema_integrity() -> None:
    results_path = BENCH_DIR / "results.json"
    card_path = BENCH_DIR / "whitemagic_dev_card.json"
    summary_path = BENCH_DIR / "SUMMARY.md"

    assert results_path.is_file(), "Run python3 run_benchmark.py before pytest"
    assert card_path.is_file()
    assert summary_path.is_file()

    results = json.loads(results_path.read_text(encoding="utf-8"))
    card = json.loads(card_path.read_text(encoding="utf-8"))

    assert results["fixture"]["scenario_count"] == 16
    assert len(results["per_turn_runs"]) == 16 * 4 * 2

    policies = results["summary_by_policy"]
    assert set(policies.keys()) == {
        "cold_no_memory",
        "naive_static_memory",
        "wm3_gen3_temporal_supersession",
        "wm4_gen4_ghrr_hybrid",
    }

    # Key benchmark invariants
    assert policies["naive_static_memory"]["turn1"]["first_attempt_accuracy_pct"] == 0.0
    assert policies["naive_static_memory"]["turn1"]["stale_memory_trap_rate_pct"] == 100.0
    assert policies["naive_static_memory"]["turn2"]["zero_regression_accuracy_pct"] == 0.0

    for p in ("cold_no_memory", "wm3_gen3_temporal_supersession", "wm4_gen4_ghrr_hybrid"):
        assert policies[p]["turn1"]["first_attempt_accuracy_pct"] == 100.0
        assert policies[p]["turn1"]["post_supersession_final_accuracy_pct"] == 100.0
        assert policies[p]["turn1"]["stale_memory_trap_rate_pct"] == 0.0
        assert policies[p]["turn2"]["zero_regression_accuracy_pct"] == 100.0

    # Turn-2 foraging savings over cold baseline
    assert (
        policies["wm3_gen3_temporal_supersession"]["turn2"]["tool_calls_mean"]
        < policies["cold_no_memory"]["turn2"]["tool_calls_mean"]
    )
    assert (
        policies["wm4_gen4_ghrr_hybrid"]["turn2"]["tool_calls_mean"]
        < policies["cold_no_memory"]["turn2"]["tool_calls_mean"]
    )

    assert card["fixture_sha256"] == results["fixture"]["fixture_sha256"]
    assert card["wm3_executable_sha256"] == results["substrates"]["wm3"]["executable_sha256"]
    assert results["substrates"]["wm3_evidence_verification"]["scenarios_with_revision_links"] == 16
