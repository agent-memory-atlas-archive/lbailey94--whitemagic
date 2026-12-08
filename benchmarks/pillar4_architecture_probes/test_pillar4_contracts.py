#!/usr/bin/env python3
"""Pytest contract suite for Pillar 4 Architecture Probes & Reference Validators."""

from __future__ import annotations

import hashlib
import json
from dataclasses import replace
from pathlib import Path

import pytest

from glass_wake_probe import (
    DEFAULT_PROBE_OUT,
    BudgetConfig,
    EventSignal,
    InterruptionBudgetFSM,
    KekkaiStructGuard,
    MemTSidecarHarness,
    NetHackWorldStruct,
    rewind_beam_search,
    validate_decision_diff,
    validate_editor_brief_card,
    validate_open_question,
    validate_reporter_interrogation,
)


def test_probe_results_json_exists_and_has_real_zero_cu_latencies() -> None:
    assert DEFAULT_PROBE_OUT.is_file(), f"Missing {DEFAULT_PROBE_OUT}; run python3 glass_wake_probe.py"
    data = json.loads(DEFAULT_PROBE_OUT.read_text(encoding="utf-8"))
    assert data["schema"] == "whitemagic.pillar4.wake_probe/1.0"
    assert data["cost_cu"] == 0.0

    cli = data["cli_probes"]
    for key in ("huginn_route", "huginn_kekkai", "huginn_sutra", "muninn_crystallize"):
        assert key in cli
        assert cli[key]["cost_cu"] == 0.0
        assert cli[key]["cli_wall_ms"]["mean_ms"] > 0.0
        assert cli[key]["engine_elapsed_ms"]["mean_ms"] > 0.0
    assert cli["huginn_kekkai"]["veto"] is True

    sock = data["unix_socket_probes"]
    assert len(sock) >= 3
    for entry in sock.values():
        assert entry["cost_cu"] == 0.0
        assert entry["wall_ms"]["mean_ms"] > 0.0

    models = {m["id"]: m for m in data["installed_models"]}
    assert models["huginn-3"]["installed"] is True
    assert models["muninn-6"]["installed"] is True
    assert models["valkyrie-m3"]["installed"] is True

    rss_organs = {r["organ"]: r for r in data["live_process_rss"]}
    assert "huginn-s0" in rss_organs
    assert rss_organs["huginn-s0"]["rss_mb"] > 0.0


def test_glass_law1_interruption_budget_state_machine() -> None:
    fsm = InterruptionBudgetFSM(
        BudgetConfig(max_red_per_hour=2, min_red_cooldown_s=300.0, amber_batch_limit=4, dedup_window_s=600.0)
    )
    t0 = 1_700_000_000.0

    # 1. Normal info signal -> GREEN silent execution
    d1 = fsm.evaluate(EventSignal("e1", "worker-1", "info", 0.95, "reversible", False, "unit tests passed", "k1", t0))
    assert d1.tier == "GREEN"
    assert not d1.notify_operator
    assert not d1.queued_for_deck

    # 2. Duplicate warning or info within dedup window -> GREEN suppressed
    d2 = fsm.evaluate(EventSignal("e2", "worker-1", "info", 0.90, "reversible", False, "unit tests passed", "k1", t0 + 10))
    assert d2.tier == "GREEN"
    assert d2.deduped is True

    # 3. Warning / low-confidence bounded action -> AMBER batched into REVIEW_DECK
    d3 = fsm.evaluate(EventSignal("e3", "worker-2", "warn", 0.55, "bounded", False, "schema drift candidate", "k3", t0 + 20))
    assert d3.tier == "AMBER"
    assert not d3.notify_operator
    assert d3.queued_for_deck

    # 4. First non-safety critical -> RED granted (budget 2 -> 1)
    d4 = fsm.evaluate(EventSignal("e4", "worker-3", "critical", 0.90, "bounded", False, "flaky integration suite", "k4", t0 + 30))
    assert d4.tier == "RED"
    assert d4.notify_operator
    assert d4.budget_remaining == 1

    # 5. Another critical inside 300s cooldown -> downgraded to AMBER
    d5 = fsm.evaluate(EventSignal("e5", "worker-4", "critical", 0.90, "bounded", False, "build cache miss", "k5", t0 + 60))
    assert d5.tier == "AMBER"
    assert d5.downgraded_from == "RED"
    assert d5.queued_for_deck

    # 6. Second RED after cooldown -> granted (budget 1 -> 0)
    d6 = fsm.evaluate(EventSignal("e6", "worker-5", "critical", 0.90, "bounded", False, "queue saturation", "k6", t0 + 400))
    assert d6.tier == "RED"
    assert d6.budget_remaining == 0

    # 7. Third non-safety RED after budget exhausted -> downgraded to AMBER
    d7 = fsm.evaluate(EventSignal("e7", "worker-6", "critical", 0.90, "bounded", False, "disk alert", "k7", t0 + 800))
    assert d7.tier == "AMBER"
    assert d7.downgraded_from == "RED"

    # 8. Constitutional Kekkai veto -> ALWAYS RED + halt_execution even with 0 budget
    d8 = fsm.evaluate(EventSignal("e8", "kekkai-s0", "critical", 0.99, "irreversible", True, "rm -rf blocked", "k8", t0 + 810))
    assert d8.tier == "RED"
    assert d8.notify_operator
    assert d8.halt_execution

    deck = fsm.flush_review_deck("deck-001")
    assert deck["item_count"] == 3
    assert len(fsm.amber_deck) == 0


def test_newsroom_schemas_and_cpr_validation() -> None:
    digest64 = hashlib.sha256(b"artifact-snapshot").hexdigest()
    interrogation = {
        "schema": "whitemagic.newsroom.reporter_interrogation/1.0",
        "interrogation_id": "intr-001",
        "worker_agent": "arch-worker-1",
        "reporter_organ": "huginn-3",
        "tier": "S0",
        "cost_cu": 0.0,
        "elapsed_ms": 118.4,
        "artifact_paths": ["WMv10/docs/architecture/pillar4/GLASS_3_PRODUCTION_LAWS.md"],
        "question": "Why did you route Kekkai vetoes around the RED cooldown?",
        "worker_rationale": "Safety-critical Kekkai vetoes must never be silenced by operator budget depletion.",
        "findings_summary": "Verified safety override path in InterruptionBudgetFSM.",
        "cpr_pointer_sha256": digest64,
        "created_at_utc": "2026-12-08T17:50:00Z",
    }
    validate_reporter_interrogation(interrogation)

    diff = {
        "diff_id": "diff-01",
        "target_path": "WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py",
        "symbol_or_scope": "InterruptionBudgetFSM.evaluate",
        "before_summary": "Unbounded alerts",
        "after_summary": "3-tier GREEN/AMBER/RED budget gate",
        "branch": "main",
        "commit_sha": "abc1234",
        "reversible": True,
        "cpr_receipt_sha256": digest64[:12],
    }
    validate_decision_diff(diff)

    oq = {
        "question_id": "oq-01",
        "prompt": "Keep max_red_per_hour=3 for overnight soak?",
        "blocking": False,
        "recommended_option": "Keep 3/hr with Kekkai override",
        "options": ["Keep 3/hr with Kekkai override", "Raise to 6/hr"],
        "owner_agent": "coordinator",
        "escalation_tier": "AMBER",
    }
    validate_open_question(oq)

    card = {
        "schema": "whitemagic.newsroom.editor_brief_card/1.0",
        "card_id": "card-001",
        "swarm_id": "pillar4-swarm",
        "editor_surface": "sangha_whiteboard:8787",
        "headline": "Glass Law 1 Budget FSM Verified",
        "escalation_tier": "AMBER",
        "key_decisions": ["Offloaded mid-run artifact reading to Huginn-3 S0 at 0.00 CU"],
        "decision_diffs": [diff],
        "open_questions": [oq],
        "interrogation_ids": ["intr-001"],
        "cpr_receipt_schema": "wm-receipt/1.2",
        "cpr_digest": digest64[:12],
        "created_at_utc": "2026-12-08T17:51:00Z",
    }
    validate_editor_brief_card(card)

    # Reject non-zero CU reporter interrogation (offload violation)
    bad_intr = dict(interrogation, cost_cu=0.5)
    with pytest.raises(ValueError, match="cost_cu"):
        validate_reporter_interrogation(bad_intr)

    # Reject invalid tier on brief card
    bad_card = dict(card, escalation_tier="PURPLE")
    with pytest.raises(ValueError, match="escalation_tier"):
        validate_editor_brief_card(bad_card)


def test_memt_topic_gate_bit_identical_bypass_and_atomic_save(tmp_path: Path) -> None:
    state_file = tmp_path / "state.json"
    harness = MemTSidecarHarness(state_file, threshold=0.25)
    initial_state = {
        "schema": "whitemagic.memt.sidecar/1.0",
        "turn": 1,
        "topics": ["landlock", "kekkai", "tricameral", "lmdb"],
        "ledger": [{"turn": 1, "summary": "Kekkai pre-tool checks run on Huginn-3 S0."}],
    }
    harness.atomic_save(initial_state)
    assert state_file.is_file()

    base_prompt = b"[USR] Compute factorial of 7 in Python.\n[AST]"
    base_sha = hashlib.sha256(base_prompt).hexdigest()

    # Gate OFF -> bit-identical to base prompt
    out_off, meta_off = harness.prepare_model_input(base_prompt, "kekkai landlock policy", enabled=False)
    assert meta_off["bit_identical"] is True
    assert meta_off["prefix_bytes"] == 0
    assert hashlib.sha256(out_off).hexdigest() == base_sha
    assert out_off == base_prompt

    # Unrelated query with Gate ON -> bit-identical bypass
    out_unrel, meta_unrel = harness.prepare_model_input(base_prompt, "bake sourdough bread recipe", enabled=True)
    assert meta_unrel["inject"] is False
    assert meta_unrel["bit_identical"] is True
    assert out_unrel == base_prompt

    # Related query with Gate ON -> injects compact sidecar ledger prefix
    out_rel, meta_rel = harness.prepare_model_input(base_prompt, "summarize kekkai landlock state", enabled=True)
    assert meta_rel["inject"] is True
    assert meta_rel["bit_identical"] is False
    assert b"[MEMT_SIDECAR]" in out_rel
    assert out_rel.endswith(base_prompt)

    # Crash before os.replace leaves previous committed state.json intact
    corrupt_candidate = dict(initial_state, turn=999, ledger=[{"turn": 999, "summary": "half-written"}])
    with pytest.raises(RuntimeError, match="simulated power loss"):
        harness.atomic_save(corrupt_candidate, simulate_crash_before_replace=True)

    persisted = json.loads(state_file.read_text(encoding="utf-8"))
    assert persisted["turn"] == 1
    assert persisted == initial_state


def test_nethack_plus_single_struct_snapshot_rewind_and_guard() -> None:
    hazards = ((1, 0), (1, 1), (2, 1), (3, 0), (3, 1), (3, 2))
    world = NetHackWorldStruct(
        width=5,
        height=4,
        player_xy=(0, 0),
        goal_xy=(4, 0),
        hazards=hazards,
        hp=5,
        gold=0,
        step_count=0,
        rng_state=42,
    )

    # 1. Bit-exact determinism across snapshot -> step -> restore -> step
    snap0 = world.snapshot()
    w_a = world.step("S").step("S").step("E")
    restored0 = NetHackWorldStruct.restore(snap0)
    w_b = restored0.step("S").step("S").step("E")
    assert w_a == w_b
    assert w_a.digest() == w_b.digest()

    # 2. Tampered snapshot rejected
    parsed = json.loads(snap0.decode("utf-8"))
    parsed["state"]["hp"] = 9999
    with pytest.raises(ValueError, match="SHA-256"):
        NetHackWorldStruct.restore(json.dumps(parsed).encode("utf-8"))

    # 3. Naive greedy straight-line rollout hits hazard (1,0) and dies; rewind search succeeds
    naive = world
    for _ in range(4):
        naive = naive.step("E")
    assert naive.hp == 0 and not naive.won

    won, path, final_world = rewind_beam_search(world, max_steps=16, beam_width=4)
    assert won is True
    assert final_world.won is True
    assert final_world.hp > 0
    assert final_world.player_xy == (4, 0)
    assert len(path) <= 12

    # 4. KekkaiStructGuard blocks out-of-band struct mutation
    guard = KekkaiStructGuard(world)
    w1 = guard.authorized_step(world, "S")
    assert guard.verify_unmodified(w1) is True
    tampered = replace(w1, gold=999)
    with pytest.raises(PermissionError, match="KekkaiStructGuard"):
        guard.authorized_step(tampered, "E")
