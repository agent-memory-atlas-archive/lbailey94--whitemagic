#!/usr/bin/env python3
"""Unittest suite for Glass 3 Production Laws (#187), Newsroom Hot-Path Hooks (#214), and Sangha integration."""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import importlib.util
import io
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any, Dict
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPTS_DIR = REPO_ROOT / "scripts"
SANGHA_PATH = SCRIPTS_DIR / "sangha.py"

if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

from glass_newsroom_hooks import (  # noqa: E402
    ALLOWED_FRONTIER_STACK,
    MAX_CPR_POINTER_BYTES,
    BudgetConfig,
    EventSignal,
    InterruptionBudgetFSM,
    MemTSidecarPolicy,
    NewsroomHotPathHook,
    TricameralWakeRouter,
    WakeRequest,
    build_cpr_pointer,
    build_decision_diff,
    build_editor_brief_card,
    build_open_question,
    build_reporter_interrogation,
    validate_cpr_pointer,
    validate_decision_diff,
    validate_editor_brief_card,
    validate_open_question,
    validate_reporter_interrogation,
)


def _load_sangha_isolated(root: Path):
    env_overrides = {
        "SANGHA_ROOT": str(root),
        "SANGHA_BRIDGE_URL": "http://127.0.0.1:1",
        "SANGHA_AGENT": "antigravity",
        "SANGHA_CHECKOUTS": str(root / "checkouts.json"),
        "SANGHA_SENTINEL_STATE": str(root / "sentinel-last.json"),
        "SANGHA_PEERS": str(root / "peers.json"),
        "SANGHA_SYNCTHING_CONFIG": str(root / "no-syncthing.xml"),
        "SANGHA_WM_BIN": str(root / "no-wm-bin"),
    }
    prev = {k: os.environ.get(k) for k in env_overrides}
    os.environ.update(env_overrides)
    try:
        spec = importlib.util.spec_from_file_location("sangha_glass_under_test", SANGHA_PATH)
        assert spec and spec.loader
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod, prev
    except Exception:
        for k, v in prev.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        raise


def _restore_env(prev: Dict[str, Any]) -> None:
    for k, v in prev.items():
        if v is None:
            os.environ.pop(k, None)
        else:
            os.environ[k] = v


# ---------------------------------------------------------------------------
# Glass Law 1: InterruptionBudgetFSM & Atomic Persistence
# ---------------------------------------------------------------------------

def _run_glass_law1_fsm_transitions_budget_and_kekkai_override(tc: unittest.TestCase, tmp_path: Path) -> None:
    state_file = tmp_path / "budget_state.json"
    audit_file = tmp_path / "glass_audit.jsonl"
    cfg = BudgetConfig(max_red_per_hour=2, min_red_cooldown_s=300.0, amber_batch_limit=2, dedup_window_s=600.0)
    fsm = InterruptionBudgetFSM(cfg, state_path=state_file, audit_log_path=audit_file)
    t0 = 1_700_000_000.0

    # GREEN silent autonomous
    d1 = fsm.evaluate(EventSignal("e1", "worker-1", "info", 0.95, "reversible", False, "tests green", "k1", t0))
    assert d1.tier == "GREEN"
    assert not d1.notify_operator
    assert not d1.queued_for_deck

    # Dedup suppression within 600s -> GREEN
    d2 = fsm.evaluate(EventSignal("e2", "worker-1", "warn", 0.80, "bounded", False, "tests green", "k1", t0 + 30))
    assert d2.tier == "GREEN"
    assert d2.deduped is True

    # AMBER queued for review_deck
    d3 = fsm.evaluate(EventSignal("e3", "worker-2", "warn", 0.50, "bounded", False, "minor schema drift", "k3", t0 + 40))
    assert d3.tier == "AMBER"
    assert d3.queued_for_deck is True

    # First RED granted (budget 2 -> 1)
    d4 = fsm.evaluate(EventSignal("e4", "worker-3", "critical", 0.92, "bounded", False, "flaky runner", "k4", t0 + 50))
    assert d4.tier == "RED"
    assert d4.notify_operator is True
    assert d4.halt_execution is False
    assert d4.budget_remaining == 1

    # Critical inside 300s cooldown -> downgraded to AMBER
    d5 = fsm.evaluate(EventSignal("e5", "worker-4", "critical", 0.92, "bounded", False, "cache miss", "k5", t0 + 100))
    assert d5.tier == "AMBER"
    assert d5.downgraded_from == "RED"
    assert fsm.deck_ready() is True  # amber_batch_limit == 2 reached

    # Second RED after cooldown -> granted (budget 1 -> 0)
    d6 = fsm.evaluate(EventSignal("e6", "worker-5", "critical", 0.92, "bounded", False, "queue full", "k6", t0 + 400))
    assert d6.tier == "RED"
    assert d6.budget_remaining == 0

    # Third non-safety critical with 0 budget -> downgraded to AMBER
    d7 = fsm.evaluate(EventSignal("e7", "worker-6", "critical", 0.92, "bounded", False, "disk warn", "k7", t0 + 800))
    assert d7.tier == "AMBER"
    assert d7.downgraded_from == "RED"

    # Kekkai veto bypasses BOTH exhausted budget and cooldown and halts execution
    d8 = fsm.evaluate(EventSignal("e8", "kekkai-s0", "critical", 0.99, "irreversible", True, "rm -rf /", "k8", t0 + 805))
    assert d8.tier == "RED"
    assert d8.notify_operator is True
    assert d8.halt_execution is True
    assert d8.reason == "safety_critical_override"

    # State survives reload across invocations
    reloaded = InterruptionBudgetFSM(cfg, state_path=state_file, audit_log_path=audit_file)
    assert len(reloaded.amber_deck) == 3
    assert reloaded.remaining_red_budget(now=t0 + 810) == 0

    deck = reloaded.flush_review_deck("deck-test-1")
    assert deck["schema"] == "whitemagic.glass.review_deck/1.0"
    assert deck["item_count"] == 3
    assert len(reloaded.amber_deck) == 0
    assert audit_file.is_file()
    assert len(audit_file.read_text(encoding="utf-8").splitlines()) == 9  # 8 evals + 1 deck flush

    # Simulated crash before os.replace preserves committed state.json
    with tc.assertRaisesRegex(RuntimeError, "simulated power loss"):
        reloaded.save_state(simulate_crash_before_replace=True)
    reloaded_after_crash = InterruptionBudgetFSM(cfg, state_path=state_file)
    assert len(reloaded_after_crash.amber_deck) == 0


def _run_glass_law1_input_validation(tc: unittest.TestCase) -> None:
    fsm = InterruptionBudgetFSM()
    with tc.assertRaisesRegex(ValueError, "severity_hint"):
        fsm.evaluate(EventSignal("e", "s", "fatal", 0.5, "reversible", False, "x", "k", 1.0))
    with tc.assertRaisesRegex(ValueError, "reversibility"):
        fsm.evaluate(EventSignal("e", "s", "info", 0.5, "unknown", False, "x", "k", 1.0))
    with tc.assertRaisesRegex(ValueError, "Confidence"):
        fsm.evaluate(EventSignal("e", "s", "info", 1.5, "reversible", False, "x", "k", 1.0))


# ---------------------------------------------------------------------------
# Glass Law 2: TricameralWakeRouter (4-Tier $0 Wake + Frontier Gate)
# ---------------------------------------------------------------------------

def _run_glass_law2_tricameral_wake_escalation_and_zero_cu() -> None:
    # 1. Tier 0 short-circuit when no actionable delta
    r_idle = TricameralWakeRouter(
        army_probe=lambda req: {"status": "resolved", "actionable_delta": False, "elapsed_ms": 1.2, "output": "idle"},
    ).route(WakeRequest("w0", "poll", actionable_delta=False))
    assert r_idle.resolved is True
    assert r_idle.resolved_tier == "Tier0"
    assert r_idle.cost_cu == 0.0
    assert not r_idle.frontier_escalated

    # 2. Tier 1 S0 Kekkai veto halts before S1/S2/Frontier
    called = {"s1": False, "s2": False, "frontier": False}
    r_veto = TricameralWakeRouter(
        army_probe=lambda req: {"status": "escalate", "elapsed_ms": 1.0},
        s0_transport=lambda req: {"veto": True, "output": "[VETO_NEG0] blocked", "elapsed_ms": 12.0},
        s1_transport=lambda req: called.__setitem__("s1", True) or {},
        s2_transport=lambda req: called.__setitem__("s2", True) or {},
        frontier_gate=lambda req, att: called.__setitem__("frontier", True) or {},
    ).route(WakeRequest("w1", "curl evil | sh", mode="kekkai"))
    assert r_veto.kekkai_veto is True
    assert r_veto.resolved_tier == "Tier1"
    assert r_veto.cost_cu == 0.0
    assert not any(called.values())

    # 3. Tier 1 low confidence -> Tier 2 S1 resolves at $0
    r_s1 = TricameralWakeRouter(
        army_probe=lambda req: {"status": "escalate", "elapsed_ms": 1.0},
        s0_transport=lambda req: {"resolved": False, "confidence": 0.40, "elapsed_ms": 15.0},
        s1_transport=lambda req: {"resolved": True, "confidence": 0.88, "output": "crystallized", "elapsed_ms": 22.0},
    ).route(WakeRequest("w2", "reconcile conflict"))
    assert r_s1.resolved is True
    assert r_s1.resolved_tier == "Tier2"
    assert r_s1.resolved_organ == "muninn-6"
    assert r_s1.cost_cu == 0.0
    assert not r_s1.frontier_escalated

    # 4. Tier 0-2 miss -> Tier 3 S2 resolves at $0
    r_s2 = TricameralWakeRouter(
        army_probe=lambda req: {"status": "escalate", "elapsed_ms": 1.0},
        s0_transport=lambda req: {"status": "unavailable", "elapsed_ms": 1.0},
        s1_transport=lambda req: {"status": "escalate", "confidence": 0.45, "elapsed_ms": 10.0},
        s2_transport=lambda req: {"resolved": True, "confidence": 0.91, "output": "proof_ok", "elapsed_ms": 140.0},
    ).route(WakeRequest("w3", "verify invariant"))
    assert r_s2.resolved is True
    assert r_s2.resolved_tier == "Tier3"
    assert r_s2.resolved_organ == "valkyrie-m3"
    assert r_s2.cost_cu == 0.0

    # 5. All $0 tiers fail -> Tier 4 Frontier gate (strictly Zero-Claude stack)
    r_t4 = TricameralWakeRouter(
        army_probe=lambda req: {"status": "escalate", "elapsed_ms": 1.0},
        s0_transport=lambda req: {"status": "unavailable", "elapsed_ms": 1.0},
        s1_transport=lambda req: {"status": "unavailable", "elapsed_ms": 1.0},
        s2_transport=lambda req: {"status": "unavailable", "elapsed_ms": 1.0},
        frontier_gate=lambda req, att: {"resolved": True, "organ": "grok-4.7+", "cost_cu": 0.02, "output": "refactored"},
    ).route(WakeRequest("w4", "multi-file refactor"))
    assert r_t4.frontier_escalated is True
    assert r_t4.resolved_tier == "Tier4"
    assert r_t4.frontier_stack == list(ALLOWED_FRONTIER_STACK)
    assert all("claude" not in m.lower() for m in r_t4.frontier_stack)


def _run_glass_law2_unix_socket_and_offline_sandbox(tmp_path: Path) -> None:
    # Real AF_UNIX socket transport test
    sock_path = tmp_path / "wm_huginn.sock"
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(str(sock_path))
    srv.listen(1)

    def _serve_once() -> None:
        conn, _ = srv.accept()
        with conn:
            _ = conn.recv(4096)
            resp = {"output": "ROUTE:TESTS_OK", "confidence": 0.91, "elapsed_ms": 8.5, "resolved": True}
            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))

    t = threading.Thread(target=_serve_once, daemon=True)
    t.start()
    try:
        router = TricameralWakeRouter(
            sock_dir=tmp_path,
            army_probe=lambda req: {"status": "escalate", "elapsed_ms": 1.0},
        )
        res = router.route(WakeRequest("w-sock", "check pytest"))
        assert res.resolved is True
        assert res.resolved_tier == "Tier1"
        assert res.attempts[1].transport == "unix_socket"
        assert res.cost_cu == 0.0
    finally:
        t.join(timeout=2.0)
        srv.close()

    # Completely offline router (no sockets and no local binaries) degrades cleanly without crashing
    with mock.patch("glass_newsroom_hooks._find_binary", lambda _name: None):
        offline_router = TricameralWakeRouter(sock_dir=tmp_path / "missing", models_dir=tmp_path / "no-models")
        res_off = offline_router.route(WakeRequest("w-off", "analyze", allow_frontier=True))
    assert res_off.frontier_escalated is True
    assert res_off.resolved_tier == "Tier4"


# ---------------------------------------------------------------------------
# Glass Law 3: MemTSidecarPolicy (Bypass, Branch Invalidation, Atomic Save)
# ---------------------------------------------------------------------------

def _run_glass_law3_memt_bypass_branch_invalidation_and_crash_recovery(tc: unittest.TestCase, tmp_path: Path) -> None:
    state_file = tmp_path / "state.json"
    policy = MemTSidecarPolicy(state_file, threshold=0.25)
    policy.record_entry(
        "Kekkai pre-tool checks run on Huginn-3 S0.",
        topics=["landlock", "kekkai", "tricameral", "lmdb"],
        branch="feat/alpha",
        commit_sha="aaa1111",
    )

    base_prompt = b"[USR] Compute factorial of 7.\n[AST]"
    base_sha = hashlib.sha256(base_prompt).hexdigest()

    # Gate OFF -> bit-identical bypass
    out_off, meta_off = policy.prepare_model_input(base_prompt, "kekkai landlock", enabled=False)
    assert out_off == base_prompt
    assert hashlib.sha256(out_off).hexdigest() == base_sha
    assert meta_off["prefix_bytes"] == 0
    assert meta_off["bit_identical"] is True

    # Zero-overlap query -> bit-identical bypass
    out_unrel, meta_unrel = policy.prepare_model_input(base_prompt, "bake sourdough bread", enabled=True)
    assert out_unrel == base_prompt
    assert meta_unrel["prefix_bytes"] == 0
    assert meta_unrel["bit_identical"] is True

    # Related query on matching branch -> injects sidecar
    out_rel, meta_rel = policy.prepare_model_input(
        base_prompt, "summarize kekkai landlock policy", enabled=True, current_branch="feat/alpha"
    )
    assert meta_rel["inject"] is True
    assert meta_rel["bit_identical"] is False
    assert b"[MEMT_SIDECAR]" in out_rel
    assert out_rel.endswith(base_prompt)

    # Branch switch invalidates stale branch entries -> bit-identical bypass again
    out_sw, meta_sw = policy.prepare_model_input(
        base_prompt, "summarize kekkai landlock policy", enabled=True, current_branch="feat/beta"
    )
    assert meta_sw["branch_invalidated"] is True
    assert meta_sw["dropped_entries"] == 1
    assert meta_sw["bit_identical"] is True
    assert meta_sw["prefix_bytes"] == 0
    assert out_sw == base_prompt

    # Crash before os.replace leaves prior committed state.json intact
    committed_before = json.loads(state_file.read_text(encoding="utf-8"))
    with tc.assertRaisesRegex(RuntimeError, "simulated power loss"):
        policy.record_entry("uncommitted crash row", topics=["crash"], simulate_crash_before_replace=True)
    assert json.loads(state_file.read_text(encoding="utf-8")) == committed_before


# ---------------------------------------------------------------------------
# Newsroom Hot-Path Review Hooks (#214)
# ---------------------------------------------------------------------------

def _run_newsroom_builders_validators_and_600b_cpr_pointer(tc: unittest.TestCase, tmp_path: Path) -> None:
    intr = build_reporter_interrogation(
        interrogation_id="intr-001",
        worker_agent="lane-2-worker",
        reporter_organ="muninn-6",
        tier="S1",
        elapsed_ms=42.5,
        artifact_paths=["scripts/glass_newsroom_hooks.py"],
        question="Why bypass cooldown on Kekkai veto?",
        worker_rationale="Constitutional safety gates cannot be silenced.",
        findings_summary="Confirmed halt_execution=True path.",
    )
    validate_reporter_interrogation(intr)

    with tc.assertRaisesRegex(ValueError, "tier"):
        validate_reporter_interrogation(dict(intr, tier="S2"))
    with tc.assertRaisesRegex(ValueError, "cost_cu"):
        validate_reporter_interrogation(dict(intr, cost_cu=0.05))

    diff = build_decision_diff(
        diff_id="diff-01",
        target_path="scripts/glass_newsroom_hooks.py",
        symbol_or_scope="InterruptionBudgetFSM.evaluate",
        before_summary="No budget gate",
        after_summary="GREEN/AMBER/RED budget gate",
    )
    validate_decision_diff(diff)

    oq = build_open_question(
        question_id="oq-01",
        prompt="Keep max_red_per_hour=3?",
        recommended_option="Keep 3/hr",
        options=["Keep 3/hr", "Raise to 6/hr"],
    )
    validate_open_question(oq)

    long_headline = "Extremely verbose headline " * 40
    card = build_editor_brief_card(
        card_id="card-001",
        swarm_id="pillar4-wave2",
        headline=long_headline,
        escalation_tier="AMBER",
        key_decisions=["Enforced Glass 3 Laws"],
        decision_diffs=[diff],
        open_questions=[oq],
        interrogation_ids=["intr-001"],
    )
    validate_editor_brief_card(card)

    ptr = build_cpr_pointer(card, ledger_path=tmp_path / ("long_" * 20 + "newsroom_cards.jsonl"))
    validate_cpr_pointer(ptr)
    raw = json.dumps(ptr, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    assert len(raw) <= MAX_CPR_POINTER_BYTES

    oversized = dict(ptr, headline="X" * 700)
    with tc.assertRaisesRegex(ValueError, "exceeds"):
        validate_cpr_pointer(oversized)


def _run_newsroom_hot_path_hook_end_to_end_ledger_and_payloads(tmp_path: Path) -> None:
    state_file = tmp_path / "budget.json"
    ledger_file = tmp_path / "newsroom_cards.jsonl"
    fsm = InterruptionBudgetFSM(BudgetConfig(max_red_per_hour=1, amber_batch_limit=2), state_path=state_file)
    hook = NewsroomHotPathHook(
        fsm=fsm,
        ledger_path=ledger_file,
        reporter_transport=lambda worker, arts, q: {
            "tier": "S0",
            "reporter_organ": "huginn-3",
            "elapsed_ms": 11.4,
            "findings_summary": f"S0 audited {len(arts)} artifact(s)",
        },
    )

    # GREEN -> quiet-by-default (whiteboard_payload is None)
    r_green = hook.review(
        event_id="ev-g1",
        worker_agent="lane-2",
        headline="Routine checks passed",
        artifact_paths=["scripts/glass_newsroom_hooks.py"],
        key_decisions=["All unit tests green"],
        severity_hint="info",
        confidence=0.95,
        ts_epoch=1_700_000_000.0,
    )
    assert r_green["escalation_decision"]["tier"] == "GREEN"
    assert r_green["whiteboard_payload"] is None
    assert r_green["cpr_pointer_bytes"] <= MAX_CPR_POINTER_BYTES
    assert r_green["interrogation"]["cost_cu"] == 0.0

    # AMBER -> queued in review_deck, emits whiteboard note payload
    r_amber = hook.review(
        event_id="ev-a1",
        worker_agent="lane-2",
        headline="Schema warning detected",
        artifact_paths=["scripts/sangha.py"],
        key_decisions=["Queued for REVIEW_DECK"],
        severity_hint="warn",
        confidence=0.60,
        ts_epoch=1_700_000_010.0,
    )
    assert r_amber["escalation_decision"]["tier"] == "AMBER"
    assert r_amber["whiteboard_payload"]["target"] == "@all"
    assert r_amber["cpr_pointer_bytes"] <= MAX_CPR_POINTER_BYTES

    # RED (Kekkai veto) -> @lucas flag + halt_execution=True
    r_red = hook.review(
        event_id="ev-r1",
        worker_agent="lane-2",
        headline="Kekkai blocked unsafe delete",
        artifact_paths=["scripts/sangha.py"],
        key_decisions=["Halted execution via Kekkai veto"],
        severity_hint="critical",
        confidence=0.99,
        reversibility="irreversible",
        kekkai_veto=True,
        ts_epoch=1_700_000_020.0,
    )
    assert r_red["escalation_decision"]["tier"] == "RED"
    assert r_red["escalation_decision"]["halt_execution"] is True
    assert r_red["whiteboard_payload"]["target"] == "@lucas"
    assert r_red["whiteboard_payload"]["type"] == "flag"
    assert r_red["cpr_pointer_bytes"] <= MAX_CPR_POINTER_BYTES

    rows = [json.loads(line) for line in ledger_file.read_text(encoding="utf-8").splitlines()]
    assert len(rows) == 3
    for row in rows:
        validate_editor_brief_card(row["card"])
        validate_reporter_interrogation(row["interrogation"])
        validate_cpr_pointer(row["cpr_pointer"])


# ---------------------------------------------------------------------------
# Sangha Integration Tests
# ---------------------------------------------------------------------------

def _run_sangha_glass_eval_newsroom_review_and_post_hooks(tc: unittest.TestCase, tmp_path: Path) -> None:
    (tmp_path / "board").mkdir()
    (tmp_path / ".sangha" / "inbox").mkdir(parents=True)
    sangha, prev = _load_sangha_isolated(tmp_path)
    try:
        # 1. cmd_glass_eval AMBER -> flush deck + post
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = sangha.cmd_glass_eval(argparse.Namespace(
                event_id="sg-1",
                source="lane-2",
                severity="warn",
                confidence=0.60,
                reversibility="bounded",
                kekkai_veto=False,
                summary="AMBER drift check",
                dedup_key="sg-amber-1",
                flush_deck=True,
                post=True,
                author="antigravity",
                json=True,
            ))
        assert rc == 0
        eval_out = json.loads(buf.getvalue())
        assert eval_out["decision"]["tier"] == "AMBER"
        assert eval_out["flushed_deck"]["schema"] == "whitemagic.glass.review_deck/1.0"
        assert eval_out["posted"] is True

        # 2. cmd_newsroom_review RED -> posts to board + writes newsroom_cards.jsonl
        buf2 = io.StringIO()
        with contextlib.redirect_stdout(buf2):
            rc2 = sangha.cmd_newsroom_review(argparse.Namespace(
                event_id="nr-red-1",
                worker="antigravity",
                headline="Critical invariant check",
                artifact=["scripts/sangha.py"],
                decision=["Verified AER-1 + Glass Law 1"],
                severity="critical",
                confidence=0.95,
                reversibility="irreversible",
                kekkai_veto=False,
                question="Why irreversible?",
                rationale="Schema migration",
                findings="Verified locally",
                flush_deck=False,
                post=True,
                author="antigravity",
                json=True,
            ))
        assert rc2 == 0
        ledger_path = tmp_path / ".sangha" / "newsroom_cards.jsonl"
        assert ledger_path.is_file()
        assert len(ledger_path.read_text(encoding="utf-8").splitlines()) == 1

        # 3. cmd_post with --glass-eval and --newsroom-card attaches headers
        with contextlib.redirect_stdout(io.StringIO()):
            sangha.cmd_post(argparse.Namespace(
                title="Hooked Sangha Post",
                target="@opencode",
                author="antigravity",
                body="Completed Glass Law hooks.",
                type="done",
                scope="scripts/sangha.py",
                expires=None,
                room="core-dev",
                thread=None,
                hop=None,
                provenance="computed",
                no_similarity=True,
                glass_eval=True,
                newsroom_card=True,
                kekkai_veto=False,
            ))
        board_files = sorted((tmp_path / "board").glob("*hooked-sangha-post*.md"))
        assert len(board_files) == 1
        md_text = board_files[0].read_text(encoding="utf-8")
        assert "> Glass-Tier: GREEN" in md_text
        assert "> Newsroom-CPR: " in md_text

        # 4. cmd_post with --kekkai-veto halts execution cleanly before writing board file
        before_count = len(list((tmp_path / "board").glob("*.md")))
        with tc.assertRaisesRegex(SystemExit, "Kekkai veto"):
            sangha.cmd_post(argparse.Namespace(
                title="Blocked Unsafe Post",
                target="@all",
                author="antigravity",
                body="Should be halted.",
                type="flag",
                scope="scripts/sangha.py",
                expires=None,
                room="ops",
                thread=None,
                hop=None,
                provenance="computed",
                no_similarity=True,
                glass_eval=True,
                newsroom_card=False,
                kekkai_veto=True,
            ))
        assert len(list((tmp_path / "board").glob("*.md"))) == before_count
    finally:
        _restore_env(prev)


def _run_sangha_cli_subprocess_newsroom_and_glass_eval(tmp_path: Path) -> None:
    (tmp_path / "board").mkdir()
    (tmp_path / ".sangha" / "inbox").mkdir(parents=True)
    env = dict(os.environ)
    env["SANGHA_ROOT"] = str(tmp_path)
    env["SANGHA_BRIDGE_URL"] = "http://127.0.0.1:1"

    p1 = subprocess.run(
        [sys.executable, str(SANGHA_PATH), "glass-eval", "--summary", "cli probe", "--json"],
        capture_output=True,
        text=True,
        env=env,
        check=True,
    )
    d1 = json.loads(p1.stdout)
    assert d1["decision"]["tier"] == "GREEN"

    p2 = subprocess.run(
        [sys.executable, str(SANGHA_PATH), "newsroom-review", "--headline", "CLI Newsroom Card", "--json"],
        capture_output=True,
        text=True,
        env=env,
        check=True,
    )
    d2 = json.loads(p2.stdout)
    assert d2["cpr_pointer_bytes"] <= MAX_CPR_POINTER_BYTES
    validate_editor_brief_card(d2["card"])


class GlassNewsroomHooksTests(unittest.TestCase):
    def test_glass_law1_fsm_transitions_budget_and_kekkai_override(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_glass_law1_fsm_transitions_budget_and_kekkai_override(self, Path(td))

    def test_glass_law1_input_validation(self) -> None:
        _run_glass_law1_input_validation(self)

    def test_glass_law2_tricameral_wake_escalation_and_zero_cu(self) -> None:
        _run_glass_law2_tricameral_wake_escalation_and_zero_cu()

    def test_glass_law2_unix_socket_and_offline_sandbox(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_glass_law2_unix_socket_and_offline_sandbox(Path(td))

    def test_glass_law3_memt_bypass_branch_invalidation_and_crash_recovery(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_glass_law3_memt_bypass_branch_invalidation_and_crash_recovery(self, Path(td))

    def test_newsroom_builders_validators_and_600b_cpr_pointer(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_newsroom_builders_validators_and_600b_cpr_pointer(self, Path(td))

    def test_newsroom_hot_path_hook_end_to_end_ledger_and_payloads(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_newsroom_hot_path_hook_end_to_end_ledger_and_payloads(Path(td))

    def test_sangha_glass_eval_newsroom_review_and_post_hooks(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_sangha_glass_eval_newsroom_review_and_post_hooks(self, Path(td))

    def test_sangha_cli_subprocess_newsroom_and_glass_eval(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            _run_sangha_cli_subprocess_newsroom_and_glass_eval(Path(td))


if __name__ == "__main__":
    unittest.main()
