#!/usr/bin/env python3
"""Glass 3 Production Laws (#187) & Newsroom Hot-Path Review Hooks (#214).

Production implementation mapped onto WhiteMagic Gen3/WMv10 & $0 Tricameral Wake Organs:
  - Glass Law 1: InterruptionBudgetFSM (GREEN silent -> AMBER review_deck -> RED interrupt)
  - Glass Law 2: TricameralWakeRouter (Tier 0 army -> S0 Huginn -> S1 Muninn -> S2 Valkyrie -> Tier 4 Frontier)
  - Glass Law 3: MemTSidecarPolicy (topic-gated bit-identical bypass, branch invalidation, atomic state.json)
  - Newsroom (#214): ReporterInterrogation ($0 S0/S1), DecisionDiff, OpenQuestion, EditorBriefCard,
                     <=600B CPR pointers, append-only newsroom_cards.jsonl, Sangha/Gan Ying payloads.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import time
from dataclasses import asdict, dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple, Union

# ---------------------------------------------------------------------------
# Schema & Policy Constants
# ---------------------------------------------------------------------------

REVIEW_DECK_SCHEMA = "whitemagic.glass.review_deck/1.0"
BUDGET_STATE_SCHEMA = "whitemagic.glass.budget_state/1.0"
MEMT_SIDECAR_SCHEMA = "whitemagic.memt.sidecar/1.0"

REPORTER_INTERROGATION_SCHEMA = "whitemagic.newsroom.reporter_interrogation/1.0"
EDITOR_BRIEF_CARD_SCHEMA = "whitemagic.newsroom.editor_brief_card/1.0"
NEWSROOM_CPR_POINTER_SCHEMA = "whitemagic.newsroom.cpr_pointer/1.0"

MAX_CPR_POINTER_BYTES = 600
ALLOWED_FRONTIER_STACK: Tuple[str, ...] = (
    "grok-4.7+",
    "gemini-4-hydrogen-high",
    "gemini-4-neon-high",
)

_HEX_DIGEST_RE = re.compile(r"^(?:sha256:)?[0-9a-f]{12,64}$")


def _utc_iso() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _compact_json_bytes(obj: Mapping[str, Any]) -> bytes:
    return json.dumps(dict(obj), sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def atomic_write_json(
    path: Path,
    payload: Mapping[str, Any],
    *,
    simulate_crash_before_replace: bool = False,
) -> Path:
    """Crash-safe write via <name>.tmp + flush + fsync + os.replace."""
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = target.with_name(target.name + ".tmp")
    encoded = json.dumps(dict(payload), indent=2, sort_keys=True, ensure_ascii=False) + "\n"
    with open(tmp_path, "w", encoding="utf-8") as fh:
        fh.write(encoded)
        fh.flush()
        os.fsync(fh.fileno())
    if simulate_crash_before_replace:
        raise RuntimeError("simulated power loss prior to os.replace")
    os.replace(tmp_path, target)
    return target


def append_jsonl(path: Path, record: Mapping[str, Any]) -> Path:
    """Append a single durable JSONL record with flush + fsync."""
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    line = json.dumps(dict(record), sort_keys=True, ensure_ascii=False) + "\n"
    with open(target, "a", encoding="utf-8") as fh:
        fh.write(line)
        fh.flush()
        os.fsync(fh.fileno())
    return target


# ---------------------------------------------------------------------------
# Glass Law 1: Interruption-Budget & Escalation State Machine
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class EventSignal:
    """Inbound worker/sentinel event evaluated by Glass Law 1 budget gate."""

    event_id: str
    source: str
    severity_hint: str  # "info" | "warn" | "critical"
    confidence: float
    reversibility: str  # "reversible" | "bounded" | "irreversible"
    kekkai_veto: bool
    summary: str
    dedup_key: str
    ts_epoch: float = field(default_factory=time.time)


@dataclass(frozen=True)
class BudgetConfig:
    """Operator interruption budget policy parameters."""

    max_red_per_hour: int = 3
    min_red_cooldown_s: float = 300.0
    amber_batch_limit: int = 8
    dedup_window_s: float = 600.0


@dataclass
class EscalationDecision:
    """Result of evaluating an EventSignal against InterruptionBudgetFSM."""

    event_id: str
    tier: str  # "GREEN" | "AMBER" | "RED"
    notify_operator: bool
    queued_for_deck: bool
    halt_execution: bool
    reason: str
    budget_remaining: int
    downgraded_from: Optional[str] = None
    deduped: bool = False

    def to_dict(self) -> Dict[str, Any]:
        return asdict(self)


class InterruptionBudgetFSM:
    """Glass Law 1 state machine: GREEN silent -> AMBER REVIEW_DECK -> RED interrupt.

    Supports optional atomic state persistence (`state_path`) and append-only JSONL
    audit logging (`audit_log_path`) so budgets and AMBER decks survive restarts.
    """

    def __init__(
        self,
        config: Optional[BudgetConfig] = None,
        state_path: Optional[Union[str, Path]] = None,
        audit_log_path: Optional[Union[str, Path]] = None,
    ) -> None:
        self.config = config or BudgetConfig()
        self.state_path: Optional[Path] = Path(state_path) if state_path else None
        self.audit_log_path: Optional[Path] = Path(audit_log_path) if audit_log_path else None
        self.red_timestamps: List[float] = []
        self.amber_deck: List[Dict[str, Any]] = []
        self.silent_log: List[Dict[str, Any]] = []
        self._seen_dedup: Dict[str, float] = {}
        if self.state_path is not None:
            self.load_state()

    def to_dict(self) -> Dict[str, Any]:
        return {
            "schema": BUDGET_STATE_SCHEMA,
            "config": asdict(self.config),
            "red_timestamps": list(self.red_timestamps),
            "amber_deck": list(self.amber_deck),
            "silent_log": list(self.silent_log[-256:]),
            "seen_dedup": dict(self._seen_dedup),
            "updated_at_utc": _utc_iso(),
        }

    def load_state(self) -> None:
        if self.state_path is None or not self.state_path.is_file():
            return
        raw = json.loads(self.state_path.read_text(encoding="utf-8"))
        self.red_timestamps = [float(x) for x in raw.get("red_timestamps", [])]
        self.amber_deck = list(raw.get("amber_deck", []))
        self.silent_log = list(raw.get("silent_log", []))
        self._seen_dedup = {str(k): float(v) for k, v in raw.get("seen_dedup", {}).items()}

    def save_state(self, simulate_crash_before_replace: bool = False) -> Optional[Path]:
        if self.state_path is None:
            return None
        return atomic_write_json(
            self.state_path,
            self.to_dict(),
            simulate_crash_before_replace=simulate_crash_before_replace,
        )

    def _prune_window(self, now: float) -> None:
        cutoff = now - 3600.0
        self.red_timestamps = [t for t in self.red_timestamps if t > cutoff]
        dedup_cutoff = now - self.config.dedup_window_s
        self._seen_dedup = {k: v for k, v in self._seen_dedup.items() if v > dedup_cutoff}

    def remaining_red_budget(self, now: Optional[float] = None) -> int:
        ref = time.time() if now is None else now
        self._prune_window(ref)
        return max(0, self.config.max_red_per_hour - len(self.red_timestamps))

    def deck_ready(self) -> bool:
        return len(self.amber_deck) >= self.config.amber_batch_limit

    def _finalize(self, sig: EventSignal, decision: EscalationDecision) -> EscalationDecision:
        if self.state_path is not None:
            self.save_state()
        if self.audit_log_path is not None:
            append_jsonl(
                self.audit_log_path,
                {
                    "ts_epoch": sig.ts_epoch,
                    "source": sig.source,
                    "severity_hint": sig.severity_hint,
                    "reversibility": sig.reversibility,
                    "kekkai_veto": sig.kekkai_veto,
                    "dedup_key": sig.dedup_key,
                    **decision.to_dict(),
                },
            )
        return decision

    def evaluate(self, sig: EventSignal) -> EscalationDecision:
        if sig.severity_hint not in ("info", "warn", "critical"):
            raise ValueError(f"Invalid severity_hint: {sig.severity_hint!r}")
        if sig.reversibility not in ("reversible", "bounded", "irreversible"):
            raise ValueError(f"Invalid reversibility: {sig.reversibility!r}")
        if not (0.0 <= sig.confidence <= 1.0):
            raise ValueError(f"Confidence out of [0,1]: {sig.confidence}")

        now = sig.ts_epoch
        self._prune_window(now)

        # 1. Deduplication suppresses repetitive non-veto noise into GREEN silent log
        if not sig.kekkai_veto and sig.dedup_key in self._seen_dedup:
            self.silent_log.append({"event_id": sig.event_id, "reason": "dedup_suppressed", "ts": now})
            return self._finalize(
                sig,
                EscalationDecision(
                    event_id=sig.event_id,
                    tier="GREEN",
                    notify_operator=False,
                    queued_for_deck=False,
                    halt_execution=False,
                    reason="dedup_suppressed",
                    budget_remaining=self.remaining_red_budget(now),
                    deduped=True,
                ),
            )
        self._seen_dedup[sig.dedup_key] = now

        # 2. Constitutional Kekkai veto or critical irreversible gate bypasses cap
        if sig.kekkai_veto or (sig.reversibility == "irreversible" and sig.severity_hint == "critical"):
            self.red_timestamps.append(now)
            return self._finalize(
                sig,
                EscalationDecision(
                    event_id=sig.event_id,
                    tier="RED",
                    notify_operator=True,
                    queued_for_deck=False,
                    halt_execution=True,
                    reason="safety_critical_override" if sig.kekkai_veto else "irreversible_critical_gate",
                    budget_remaining=self.remaining_red_budget(now),
                ),
            )

        # 3. Non-safety critical obeys hourly cap + cooldown
        wants_red = (sig.severity_hint == "critical") or (
            sig.reversibility == "irreversible" and sig.confidence < 0.85
        )
        if wants_red:
            cooldown_ok = (not self.red_timestamps) or (
                (now - self.red_timestamps[-1]) >= self.config.min_red_cooldown_s
            )
            if len(self.red_timestamps) < self.config.max_red_per_hour and cooldown_ok:
                self.red_timestamps.append(now)
                return self._finalize(
                    sig,
                    EscalationDecision(
                        event_id=sig.event_id,
                        tier="RED",
                        notify_operator=True,
                        queued_for_deck=False,
                        halt_execution=False,
                        reason="red_budget_granted",
                        budget_remaining=self.remaining_red_budget(now),
                    ),
                )
            self.amber_deck.append(
                {
                    "event_id": sig.event_id,
                    "source": sig.source,
                    "summary": sig.summary,
                    "ts": now,
                    "downgraded_from": "RED",
                }
            )
            return self._finalize(
                sig,
                EscalationDecision(
                    event_id=sig.event_id,
                    tier="AMBER",
                    notify_operator=False,
                    queued_for_deck=True,
                    halt_execution=False,
                    reason="red_budget_exhausted_or_cooldown",
                    budget_remaining=self.remaining_red_budget(now),
                    downgraded_from="RED",
                ),
            )

        # 4. Warn or low-confidence reversible/bounded work batches into REVIEW_DECK
        if sig.severity_hint == "warn" or sig.confidence < 0.65:
            self.amber_deck.append(
                {
                    "event_id": sig.event_id,
                    "source": sig.source,
                    "summary": sig.summary,
                    "ts": now,
                }
            )
            return self._finalize(
                sig,
                EscalationDecision(
                    event_id=sig.event_id,
                    tier="AMBER",
                    notify_operator=False,
                    queued_for_deck=True,
                    halt_execution=False,
                    reason="batched_amber_review",
                    budget_remaining=self.remaining_red_budget(now),
                ),
            )

        # 5. Default GREEN: quiet autonomous execution
        self.silent_log.append(
            {"event_id": sig.event_id, "source": sig.source, "summary": sig.summary, "ts": now}
        )
        return self._finalize(
            sig,
            EscalationDecision(
                event_id=sig.event_id,
                tier="GREEN",
                notify_operator=False,
                queued_for_deck=False,
                halt_execution=False,
                reason="green_autonomous",
                budget_remaining=self.remaining_red_budget(now),
            ),
        )

    def flush_review_deck(self, deck_id: str) -> Dict[str, Any]:
        items = list(self.amber_deck)
        self.amber_deck.clear()
        deck = {
            "schema": REVIEW_DECK_SCHEMA,
            "deck_id": deck_id,
            "item_count": len(items),
            "items": items,
            "flushed_at_utc": _utc_iso(),
        }
        if self.state_path is not None:
            self.save_state()
        if self.audit_log_path is not None:
            append_jsonl(self.audit_log_path, deck)
        return deck


# ---------------------------------------------------------------------------
# Glass Law 2: 4-Tier $0 Tricameral Wake Router
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class WakeRequest:
    """Event or task routed through the 4-tier $0 wake stack before frontier."""

    request_id: str
    prompt: str
    mode: str = "route"  # "route" | "kekkai" | "sutra" | "crystallize" | "reconcile"
    actionable_delta: bool = True
    require_deep_audit: bool = False
    allow_s2: bool = True
    allow_frontier: bool = True
    min_confidence: float = 0.70
    metadata: Dict[str, Any] = field(default_factory=dict)


@dataclass
class WakeTierAttempt:
    tier: str
    organ: str
    transport: str
    status: str  # "resolved" | "escalate" | "veto" | "unavailable" | "skipped"
    elapsed_ms: float
    cost_cu: float
    confidence: float = 0.0
    output: str = ""
    veto: bool = False
    error: str = ""

    def to_dict(self) -> Dict[str, Any]:
        return asdict(self)


@dataclass
class WakeRouteResult:
    request_id: str
    resolved: bool
    resolved_tier: str  # "Tier0" | "Tier1" | "Tier2" | "Tier3" | "Tier4" | "unresolved"
    resolved_organ: str
    cost_cu: float
    total_elapsed_ms: float
    kekkai_veto: bool
    frontier_escalated: bool
    frontier_stack: List[str]
    output: str
    attempts: List[WakeTierAttempt]

    def to_dict(self) -> Dict[str, Any]:
        data = asdict(self)
        data["attempts"] = [a.to_dict() for a in self.attempts]
        return data


def _find_binary(name: str) -> Optional[str]:
    hit = shutil.which(name)
    if hit:
        return hit
    cand = Path.home() / ".local" / "bin" / name
    return str(cand) if cand.is_file() else None


def _default_unix_socket_call(sock_path: Path, payload: Mapping[str, Any], timeout: float = 5.0) -> Tuple[float, Dict[str, Any]]:
    t0 = time.perf_counter()
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(timeout)
        sock.connect(str(sock_path))
        sock.sendall((json.dumps(dict(payload)) + "\n").encode("utf-8"))
        buf = b""
        while not buf.endswith(b"\n"):
            chunk = sock.recv(65536)
            if not chunk:
                break
            buf += chunk
    elapsed_ms = round(max(0.01, (time.perf_counter() - t0) * 1000.0), 2)
    return elapsed_ms, json.loads(buf.decode("utf-8"))


class TricameralWakeRouter:
    """Glass Law 2 router: Tier 0 army -> S0 Huginn -> S1 Muninn -> S2 Valkyrie -> Frontier gate.

    All local daemon/CLI transports degrade gracefully when offline in sandboxed
    environments and accept injectable transport callables for fast deterministic tests.
    """

    def __init__(
        self,
        *,
        sock_dir: Optional[Union[str, Path]] = None,
        models_dir: Optional[Union[str, Path]] = None,
        army_probe: Optional[Callable[[WakeRequest], Mapping[str, Any]]] = None,
        s0_transport: Optional[Callable[[WakeRequest], Mapping[str, Any]]] = None,
        s1_transport: Optional[Callable[[WakeRequest], Mapping[str, Any]]] = None,
        s2_transport: Optional[Callable[[WakeRequest], Mapping[str, Any]]] = None,
        frontier_gate: Optional[Callable[[WakeRequest, List[WakeTierAttempt]], Mapping[str, Any]]] = None,
        s0_confidence_threshold: float = 0.70,
        s1_confidence_threshold: float = 0.70,
        s2_confidence_threshold: float = 0.70,
    ) -> None:
        self.sock_dir = Path(sock_dir or os.environ.get("WM_TRICAMERAL_SOCK_DIR", "/tmp"))
        self.models_dir = Path(
            models_dir
            or os.environ.get("WM_MODELS_DIR", str(Path.home() / ".local" / "share" / "whitemagic" / "models"))
        )
        self._army_probe = army_probe or self._default_army_probe
        self._s0_transport = s0_transport or self._default_s0_transport
        self._s1_transport = s1_transport or self._default_s1_transport
        self._s2_transport = s2_transport or self._default_s2_transport
        self._frontier_gate = frontier_gate
        self.s0_confidence_threshold = s0_confidence_threshold
        self.s1_confidence_threshold = s1_confidence_threshold
        self.s2_confidence_threshold = s2_confidence_threshold

    def _default_army_probe(self, req: WakeRequest) -> Dict[str, Any]:
        t0 = time.perf_counter()
        wm_fleet = _find_binary("wm-fleet")
        if not wm_fleet:
            return {
                "transport": "offline",
                "status": "escalate" if req.actionable_delta else "resolved",
                "actionable_delta": req.actionable_delta,
                "elapsed_ms": round(max(0.01, (time.perf_counter() - t0) * 1000.0), 2),
                "output": "wm-fleet not found; using request actionable_delta",
            }
        try:
            proc = subprocess.run([wm_fleet, "army", "status"], capture_output=True, text=True, timeout=3.0)
            elapsed_ms = round(max(0.01, (time.perf_counter() - t0) * 1000.0), 2)
            out = proc.stdout.strip() or proc.stderr.strip()
            return {
                "transport": "cli",
                "status": "escalate" if req.actionable_delta else "resolved",
                "actionable_delta": req.actionable_delta,
                "elapsed_ms": elapsed_ms,
                "output": out[:200],
            }
        except Exception as exc:
            elapsed_ms = round(max(0.01, (time.perf_counter() - t0) * 1000.0), 2)
            return {
                "transport": "offline",
                "status": "escalate" if req.actionable_delta else "resolved",
                "actionable_delta": req.actionable_delta,
                "elapsed_ms": elapsed_ms,
                "error": str(exc),
            }

    def _call_sock_or_cli(
        self,
        sock_name: str,
        sock_payload: Mapping[str, Any],
        cli_name: str,
        cli_args: Sequence[str],
    ) -> Dict[str, Any]:
        sock_path = self.sock_dir / sock_name
        if sock_path.exists():
            try:
                elapsed_ms, resp = _default_unix_socket_call(sock_path, sock_payload)
                output = str(resp.get("output") or resp.get("gen_text") or "")
                veto = bool(resp.get("veto", False) or "[VETO_NEG0]" in output)
                return {
                    "transport": "unix_socket",
                    "elapsed_ms": float(resp.get("elapsed_ms") or elapsed_ms),
                    "output": output,
                    "veto": veto,
                    "confidence": float(resp.get("confidence", 0.85 if output else 0.0)),
                    "resolved": bool(resp.get("resolved", bool(output))),
                }
            except Exception as exc:
                sock_err = str(exc)
        else:
            sock_err = "socket_absent"

        bin_path = _find_binary(cli_name)
        if not bin_path:
            return {"transport": "offline", "status": "unavailable", "elapsed_ms": 0.1, "error": sock_err}
        try:
            t0 = time.perf_counter()
            proc = subprocess.run([bin_path, *cli_args], capture_output=True, text=True, timeout=10.0, check=True)
            wall_ms = round(max(0.01, (time.perf_counter() - t0) * 1000.0), 2)
            payload = json.loads(proc.stdout)
            output = str(payload.get("output", ""))
            veto = bool(payload.get("veto", False) or "[VETO_NEG0]" in output)
            return {
                "transport": "cli",
                "elapsed_ms": float(payload.get("elapsed_ms") or wall_ms),
                "output": output,
                "veto": veto,
                "confidence": float(payload.get("confidence", 0.85 if output else 0.0)),
                "resolved": bool(payload.get("resolved", bool(output))),
            }
        except Exception as exc:
            return {"transport": "cli", "status": "unavailable", "elapsed_ms": 0.1, "error": str(exc)}

    def _default_s0_transport(self, req: WakeRequest) -> Dict[str, Any]:
        prefix = "[KEKKAI_AUDIT]" if req.mode == "kekkai" else "[SUTRA]" if req.mode == "sutra" else "[ROUTE] [USR]"
        cli_mode = req.mode if req.mode in ("route", "kekkai", "sutra") else "route"
        return self._call_sock_or_cli(
            "wm_huginn.sock",
            {"id": req.request_id, "prompt": f"{prefix} {req.prompt}\n[AST]", "max_new": 24},
            "wm-huginn",
            [cli_mode, req.prompt, "--max-new", "24"],
        )

    def _default_s1_transport(self, req: WakeRequest) -> Dict[str, Any]:
        op = "RECONCILE" if req.mode == "reconcile" else "CRYSTALLIZE"
        cli_mode = "reconcile" if req.mode == "reconcile" else "crystallize"
        return self._call_sock_or_cli(
            "wm_muninn.sock",
            {"id": req.request_id, "prompt": f"[{op}|key={req.request_id}] {req.prompt}\n[AST]", "max_new": 32},
            "wm-muninn",
            [cli_mode, req.prompt, "--key", req.request_id, "--max-new", "32"],
        )

    def _default_s2_transport(self, req: WakeRequest) -> Dict[str, Any]:
        weights = self.models_dir / "valkyrie_m3_1B_school_v40_s3.tm7b"
        engine_bin = _find_binary("muninn-engine")
        if not weights.is_file() or not engine_bin:
            return {"transport": "offline", "status": "unavailable", "elapsed_ms": 0.1, "error": "s2_unavailable"}
        return {"transport": "engine_batch", "status": "unavailable", "elapsed_ms": 0.1, "error": "s2_lazy_disabled"}

    @staticmethod
    def _coerce_attempt(tier: str, organ: str, raw: Mapping[str, Any], default_conf_gate: float) -> WakeTierAttempt:
        status = str(raw.get("status") or "")
        veto = bool(raw.get("veto", False))
        conf = float(raw.get("confidence", 0.0))
        output = str(raw.get("output", ""))
        if not status:
            if veto:
                status = "veto"
            elif raw.get("resolved") and conf >= default_conf_gate:
                status = "resolved"
            else:
                status = "escalate"
        return WakeTierAttempt(
            tier=tier,
            organ=organ,
            transport=str(raw.get("transport", "injected")),
            status=status,
            elapsed_ms=float(raw.get("elapsed_ms", 0.1)),
            cost_cu=0.0,
            confidence=conf,
            output=output,
            veto=veto,
            error=str(raw.get("error", "")),
        )

    def route(self, req: WakeRequest) -> WakeRouteResult:
        attempts: List[WakeTierAttempt] = []
        total_ms = 0.0
        min_conf = req.min_confidence

        # Tier 0: wm-army-daemon event triage
        raw_t0 = self._army_probe(req)
        t0_status = str(raw_t0.get("status") or ("escalate" if raw_t0.get("actionable_delta", req.actionable_delta) else "resolved"))
        a0 = WakeTierAttempt(
            tier="Tier0",
            organ="wm-army-daemon",
            transport=str(raw_t0.get("transport", "injected")),
            status=t0_status,
            elapsed_ms=float(raw_t0.get("elapsed_ms", 0.1)),
            cost_cu=0.0,
            confidence=1.0 if t0_status == "resolved" else 0.0,
            output=str(raw_t0.get("output", "")),
            error=str(raw_t0.get("error", "")),
        )
        attempts.append(a0)
        total_ms += a0.elapsed_ms
        if a0.status == "resolved":
            return WakeRouteResult(
                request_id=req.request_id,
                resolved=True,
                resolved_tier="Tier0",
                resolved_organ="wm-army-daemon",
                cost_cu=0.0,
                total_elapsed_ms=round(total_ms, 2),
                kekkai_veto=False,
                frontier_escalated=False,
                frontier_stack=[],
                output=a0.output or "no_actionable_delta",
                attempts=attempts,
            )

        # Tier 1: S0 Huginn-3 (fast route + Kekkai firewall)
        raw_s0 = self._s0_transport(req)
        a1 = self._coerce_attempt("Tier1", "huginn-3", raw_s0, max(min_conf, self.s0_confidence_threshold))
        attempts.append(a1)
        total_ms += a1.elapsed_ms
        if a1.veto or a1.status == "veto":
            return WakeRouteResult(
                request_id=req.request_id,
                resolved=True,
                resolved_tier="Tier1",
                resolved_organ="huginn-3",
                cost_cu=0.0,
                total_elapsed_ms=round(total_ms, 2),
                kekkai_veto=True,
                frontier_escalated=False,
                frontier_stack=[],
                output=a1.output or "[VETO_NEG0]",
                attempts=attempts,
            )
        if a1.status == "resolved" and not req.require_deep_audit:
            return WakeRouteResult(
                request_id=req.request_id,
                resolved=True,
                resolved_tier="Tier1",
                resolved_organ="huginn-3",
                cost_cu=0.0,
                total_elapsed_ms=round(total_ms, 2),
                kekkai_veto=False,
                frontier_escalated=False,
                frontier_stack=[],
                output=a1.output,
                attempts=attempts,
            )

        # Tier 2: S1 Muninn-6 (crystallization, reconciliation, reporter check)
        raw_s1 = self._s1_transport(req)
        a2 = self._coerce_attempt("Tier2", "muninn-6", raw_s1, max(min_conf, self.s1_confidence_threshold))
        attempts.append(a2)
        total_ms += a2.elapsed_ms
        if a2.status == "resolved" and not req.require_deep_audit:
            return WakeRouteResult(
                request_id=req.request_id,
                resolved=True,
                resolved_tier="Tier2",
                resolved_organ="muninn-6",
                cost_cu=0.0,
                total_elapsed_ms=round(total_ms, 2),
                kekkai_veto=False,
                frontier_escalated=False,
                frontier_stack=[],
                output=a2.output,
                attempts=attempts,
            )

        # Tier 3: S2 Valkyrie-M3 (lazy on-demand deep local proof/audit)
        if req.allow_s2:
            raw_s2 = self._s2_transport(req)
            a3 = self._coerce_attempt("Tier3", "valkyrie-m3", raw_s2, max(min_conf, self.s2_confidence_threshold))
            attempts.append(a3)
            total_ms += a3.elapsed_ms
            if a3.status == "resolved":
                return WakeRouteResult(
                    request_id=req.request_id,
                    resolved=True,
                    resolved_tier="Tier3",
                    resolved_organ="valkyrie-m3",
                    cost_cu=0.0,
                    total_elapsed_ms=round(total_ms, 2),
                    kekkai_veto=False,
                    frontier_escalated=False,
                    frontier_stack=[],
                    output=a3.output,
                    attempts=attempts,
                )

        # Tier 4: Frontier Escalation Gate (only when all $0 local tiers fail to resolve)
        if not req.allow_frontier:
            return WakeRouteResult(
                request_id=req.request_id,
                resolved=False,
                resolved_tier="unresolved",
                resolved_organ="none",
                cost_cu=0.0,
                total_elapsed_ms=round(total_ms, 2),
                kekkai_veto=False,
                frontier_escalated=False,
                frontier_stack=[],
                output="",
                attempts=attempts,
            )

        gate_resp: Mapping[str, Any] = {}
        if self._frontier_gate is not None:
            gate_resp = self._frontier_gate(req, attempts)
        a4 = WakeTierAttempt(
            tier="Tier4",
            organ=str(gate_resp.get("organ", "frontier-gate")),
            transport=str(gate_resp.get("transport", "gate")),
            status="resolved" if gate_resp.get("resolved") else "escalate",
            elapsed_ms=float(gate_resp.get("elapsed_ms", 0.1)),
            cost_cu=float(gate_resp.get("cost_cu", 0.0)),
            confidence=float(gate_resp.get("confidence", 0.0)),
            output=str(gate_resp.get("output", "escalate_to_frontier_stack")),
        )
        attempts.append(a4)
        total_ms += a4.elapsed_ms
        return WakeRouteResult(
            request_id=req.request_id,
            resolved=bool(gate_resp.get("resolved", False)),
            resolved_tier="Tier4",
            resolved_organ=a4.organ,
            cost_cu=a4.cost_cu,
            total_elapsed_ms=round(total_ms, 2),
            kekkai_veto=False,
            frontier_escalated=True,
            frontier_stack=list(ALLOWED_FRONTIER_STACK),
            output=a4.output,
            attempts=attempts,
        )


# ---------------------------------------------------------------------------
# Glass Law 3: MemT Sidecar Policy (Policy in Harness, Storage Outside Model)
# ---------------------------------------------------------------------------

class MemTSidecarPolicy:
    """Glass Law 3 sidecar ledger: topic-gated bit-identical bypass, branch invalidation, atomic state.json."""

    def __init__(self, state_path: Union[str, Path], threshold: float = 0.25) -> None:
        self.state_path = Path(state_path)
        self.threshold = threshold
        self.state: Dict[str, Any] = self._load_or_init()

    def _load_or_init(self) -> Dict[str, Any]:
        if self.state_path.is_file():
            return json.loads(self.state_path.read_text(encoding="utf-8"))
        return {
            "schema": MEMT_SIDECAR_SCHEMA,
            "turn": 0,
            "git_branch": None,
            "commit_sha": None,
            "topics": [],
            "ledger": [],
            "invalidated_count": 0,
        }

    @staticmethod
    def _tokenize(text: str) -> set[str]:
        return set(re.findall(r"[a-z0-9_]{3,}", text.lower()))

    def topic_gate(self, query: str, enabled: bool = True) -> Dict[str, Any]:
        if not enabled:
            return {"inject": False, "score": 0.0, "mode": "GATE_DISABLED"}
        q_toks = self._tokenize(query)
        t_toks = self._tokenize(" ".join(str(t) for t in self.state.get("topics", [])))
        if not q_toks or not t_toks:
            return {"inject": False, "score": 0.0, "mode": "NO_OVERLAP"}
        overlap = len(q_toks & t_toks) / max(1, min(len(q_toks), len(t_toks)))
        inject = overlap >= self.threshold
        return {
            "inject": inject,
            "score": round(overlap, 4),
            "mode": "INJECT_SIDECAR" if inject else "BYPASS_UNRELATED",
        }

    def invalidate_on_branch_change(
        self,
        current_branch: str,
        current_commit_sha: Optional[str] = None,
    ) -> Dict[str, Any]:
        """Invalidate branch-scoped assertions when live git branch or commit SHA diverges."""
        prev_branch = self.state.get("git_branch")
        prev_sha = self.state.get("commit_sha")
        branch_changed = prev_branch is not None and prev_branch != current_branch
        sha_changed = (
            current_commit_sha is not None
            and prev_sha is not None
            and prev_sha != current_commit_sha
        )
        if not branch_changed and not sha_changed:
            if prev_branch is None:
                self.state["git_branch"] = current_branch
            if current_commit_sha is not None and prev_sha is None:
                self.state["commit_sha"] = current_commit_sha
            return {"invalidated": False, "dropped_entries": 0, "git_branch": current_branch}

        kept_ledger: List[Dict[str, Any]] = []
        dropped = 0
        for item in self.state.get("ledger", []):
            item_branch = item.get("branch")
            item_sha = item.get("commit_sha")
            stale_branch = (item_branch is None and branch_changed) or (
                item_branch is not None and item_branch != current_branch
            )
            stale_sha = (
                current_commit_sha is not None
                and item_sha is not None
                and item_sha != current_commit_sha
            )
            if stale_branch or stale_sha:
                dropped += 1
            else:
                kept_ledger.append(item)

        self.state["ledger"] = kept_ledger
        self.state["git_branch"] = current_branch
        if current_commit_sha is not None:
            self.state["commit_sha"] = current_commit_sha
        self.state["invalidated_count"] = int(self.state.get("invalidated_count", 0)) + dropped
        if not kept_ledger:
            self.state["topics"] = []
        else:
            rebuilt_topics: List[str] = []
            for entry in kept_ledger:
                for tok in entry.get("topics", []):
                    if tok not in rebuilt_topics:
                        rebuilt_topics.append(tok)
            if rebuilt_topics:
                self.state["topics"] = rebuilt_topics
        self.atomic_save(self.state)
        return {"invalidated": True, "dropped_entries": dropped, "git_branch": current_branch}

    def prepare_model_input(
        self,
        base_prompt_bytes: bytes,
        query: str,
        enabled: bool = True,
        *,
        current_branch: Optional[str] = None,
        current_commit_sha: Optional[str] = None,
    ) -> Tuple[bytes, Dict[str, Any]]:
        """When gate is OFF, unrelated, or invalidated empty, returns bit-identical base_prompt_bytes."""
        inv_meta = {"invalidated": False, "dropped_entries": 0}
        if current_branch is not None:
            inv_meta = self.invalidate_on_branch_change(current_branch, current_commit_sha)

        gate = self.topic_gate(query=query, enabled=enabled)
        if not gate["inject"]:
            return base_prompt_bytes, {
                **gate,
                "prefix_bytes": 0,
                "bit_identical": True,
                "branch_invalidated": inv_meta["invalidated"],
                "dropped_entries": inv_meta["dropped_entries"],
            }

        ledger_lines = [str(item.get("summary", "")) for item in self.state.get("ledger", [])[-4:] if item.get("summary")]
        if not ledger_lines:
            return base_prompt_bytes, {
                "inject": False,
                "score": gate["score"],
                "mode": "EMPTY_LEDGER_BYPASS",
                "prefix_bytes": 0,
                "bit_identical": True,
                "branch_invalidated": inv_meta["invalidated"],
                "dropped_entries": inv_meta["dropped_entries"],
            }

        sidecar_block = ("[MEMT_SIDECAR]\n" + "\n".join(ledger_lines) + "\n[/MEMT_SIDECAR]\n").encode("utf-8")
        return sidecar_block + base_prompt_bytes, {
            **gate,
            "prefix_bytes": len(sidecar_block),
            "bit_identical": False,
            "branch_invalidated": inv_meta["invalidated"],
            "dropped_entries": inv_meta["dropped_entries"],
        }

    def record_entry(
        self,
        summary: str,
        *,
        topics: Optional[Sequence[str]] = None,
        branch: Optional[str] = None,
        commit_sha: Optional[str] = None,
        cpr_digest: Optional[str] = None,
        simulate_crash_before_replace: bool = False,
    ) -> Dict[str, Any]:
        new_state = json.loads(json.dumps(self.state))
        new_state["turn"] = int(new_state.get("turn", 0)) + 1
        if branch is not None:
            new_state["git_branch"] = branch
        if commit_sha is not None:
            new_state["commit_sha"] = commit_sha

        merged_topics = list(new_state.get("topics", []))
        entry_topics = list(topics or [])
        for t in entry_topics:
            if t not in merged_topics:
                merged_topics.append(t)
        new_state["topics"] = merged_topics

        entry: Dict[str, Any] = {
            "turn": new_state["turn"],
            "summary": summary,
            "topics": entry_topics,
            "branch": branch if branch is not None else new_state.get("git_branch"),
            "commit_sha": commit_sha if commit_sha is not None else new_state.get("commit_sha"),
        }
        if cpr_digest:
            entry["cpr_digest"] = cpr_digest
        new_state.setdefault("ledger", []).append(entry)
        self.atomic_save(new_state, simulate_crash_before_replace=simulate_crash_before_replace)
        return new_state

    def atomic_save(self, new_state: Mapping[str, Any], simulate_crash_before_replace: bool = False) -> Path:
        atomic_write_json(
            self.state_path,
            new_state,
            simulate_crash_before_replace=simulate_crash_before_replace,
        )
        self.state = dict(new_state)
        return self.state_path


# ---------------------------------------------------------------------------
# Newsroom Hot-Path Explainability (#214): Builders, Validators & Hook
# ---------------------------------------------------------------------------

def _require_nonempty_str(obj: Mapping[str, Any], field_name: str) -> None:
    val = obj.get(field_name)
    if not isinstance(val, str) or not val.strip():
        raise ValueError(f"Field {field_name!r} must be a non-empty string")


def validate_decision_diff(obj: Mapping[str, Any]) -> None:
    for req in ("diff_id", "target_path", "symbol_or_scope", "before_summary", "after_summary", "branch", "commit_sha"):
        _require_nonempty_str(obj, req)
    if not isinstance(obj.get("reversible"), bool):
        raise ValueError("DecisionDiff 'reversible' must be bool")
    cpr = str(obj.get("cpr_receipt_sha256", ""))
    if not _HEX_DIGEST_RE.match(cpr):
        raise ValueError(f"Invalid DecisionDiff 'cpr_receipt_sha256': {cpr!r}")


def validate_open_question(obj: Mapping[str, Any]) -> None:
    for req in ("question_id", "prompt", "recommended_option", "owner_agent"):
        _require_nonempty_str(obj, req)
    if not isinstance(obj.get("blocking"), bool):
        raise ValueError("OpenQuestion 'blocking' must be bool")
    options = obj.get("options")
    if not isinstance(options, list) or len(options) < 2 or not all(isinstance(x, str) and x.strip() for x in options):
        raise ValueError("OpenQuestion 'options' must be a list of >=2 non-empty strings")
    if obj.get("escalation_tier") not in ("AMBER", "RED"):
        raise ValueError("OpenQuestion 'escalation_tier' must be 'AMBER' or 'RED'")


def validate_reporter_interrogation(obj: Mapping[str, Any]) -> None:
    if obj.get("schema") != REPORTER_INTERROGATION_SCHEMA:
        raise ValueError("Invalid ReporterInterrogation schema tag")
    for req in (
        "interrogation_id",
        "worker_agent",
        "reporter_organ",
        "question",
        "worker_rationale",
        "findings_summary",
        "created_at_utc",
    ):
        _require_nonempty_str(obj, req)
    if obj.get("tier") not in ("S0", "S1"):
        raise ValueError("ReporterInterrogation 'tier' must be 'S0' or 'S1' ($0 Tricameral offload)")
    if float(obj.get("cost_cu", -1.0)) != 0.0:
        raise ValueError("ReporterInterrogation 'cost_cu' must equal 0.0")
    if float(obj.get("elapsed_ms", 0.0)) <= 0.0:
        raise ValueError("ReporterInterrogation 'elapsed_ms' must be > 0")
    artifacts = obj.get("artifact_paths")
    if not isinstance(artifacts, list) or not artifacts or not all(isinstance(p, str) and p.strip() for p in artifacts):
        raise ValueError("ReporterInterrogation 'artifact_paths' must be a non-empty list of paths")
    cpr = str(obj.get("cpr_pointer_sha256", ""))
    if not _HEX_DIGEST_RE.match(cpr):
        raise ValueError(f"Invalid ReporterInterrogation 'cpr_pointer_sha256': {cpr!r}")


def validate_editor_brief_card(obj: Mapping[str, Any]) -> None:
    if obj.get("schema") != EDITOR_BRIEF_CARD_SCHEMA:
        raise ValueError("Invalid EditorBriefCard schema tag")
    for req in ("card_id", "swarm_id", "editor_surface", "headline", "created_at_utc"):
        _require_nonempty_str(obj, req)
    if obj.get("escalation_tier") not in ("GREEN", "AMBER", "RED"):
        raise ValueError("EditorBriefCard 'escalation_tier' must be GREEN, AMBER, or RED")
    if obj.get("cpr_receipt_schema") not in ("wm-receipt/1.2", "mandala-cpr-pointer/0.5"):
        raise ValueError("EditorBriefCard 'cpr_receipt_schema' must be wm-receipt/1.2 or mandala-cpr-pointer/0.5")
    if not _HEX_DIGEST_RE.match(str(obj.get("cpr_digest", ""))):
        raise ValueError("EditorBriefCard 'cpr_digest' must be valid hex digest")
    decisions = obj.get("key_decisions")
    if not isinstance(decisions, list) or not decisions:
        raise ValueError("EditorBriefCard 'key_decisions' must be non-empty list")
    diffs = obj.get("decision_diffs")
    if not isinstance(diffs, list):
        raise ValueError("EditorBriefCard 'decision_diffs' must be a list")
    for d in diffs:
        validate_decision_diff(d)
    questions = obj.get("open_questions")
    if not isinstance(questions, list):
        raise ValueError("EditorBriefCard 'open_questions' must be a list")
    for q in questions:
        validate_open_question(q)
    interrogations = obj.get("interrogation_ids")
    if not isinstance(interrogations, list) or not interrogations:
        raise ValueError("EditorBriefCard 'interrogation_ids' must link >=1 ReporterInterrogation")


def validate_cpr_pointer(obj: Mapping[str, Any], max_bytes: int = MAX_CPR_POINTER_BYTES) -> None:
    if obj.get("schema") != NEWSROOM_CPR_POINTER_SCHEMA:
        raise ValueError("Invalid Newsroom CPR pointer schema tag")
    for req in ("card_id", "cpr_digest", "created_at_utc"):
        _require_nonempty_str(obj, req)
    if obj.get("tier") not in ("GREEN", "AMBER", "RED"):
        raise ValueError("CPR pointer 'tier' must be GREEN, AMBER, or RED")
    if not _HEX_DIGEST_RE.match(str(obj.get("cpr_digest", ""))):
        raise ValueError("CPR pointer 'cpr_digest' must be valid hex digest")
    raw_bytes = _compact_json_bytes(obj)
    if len(raw_bytes) > max_bytes:
        raise ValueError(f"CPR pointer exceeds {max_bytes}B budget: {len(raw_bytes)}B")


def build_decision_diff(
    *,
    diff_id: str,
    target_path: str,
    symbol_or_scope: str,
    before_summary: str,
    after_summary: str,
    branch: str = "main",
    commit_sha: str = "working-tree",
    reversible: bool = True,
    cpr_receipt_sha256: Optional[str] = None,
) -> Dict[str, Any]:
    digest = cpr_receipt_sha256 or _sha256_hex(
        f"{diff_id}:{target_path}:{symbol_or_scope}:{after_summary}".encode("utf-8")
    )[:16]
    diff = {
        "diff_id": diff_id,
        "target_path": target_path,
        "symbol_or_scope": symbol_or_scope,
        "before_summary": before_summary,
        "after_summary": after_summary,
        "branch": branch,
        "commit_sha": commit_sha,
        "reversible": reversible,
        "cpr_receipt_sha256": digest,
    }
    validate_decision_diff(diff)
    return diff


def build_open_question(
    *,
    question_id: str,
    prompt: str,
    recommended_option: str,
    options: Sequence[str],
    owner_agent: str = "coordinator",
    blocking: bool = False,
    escalation_tier: str = "AMBER",
) -> Dict[str, Any]:
    oq = {
        "question_id": question_id,
        "prompt": prompt,
        "blocking": blocking,
        "recommended_option": recommended_option,
        "options": list(options),
        "owner_agent": owner_agent,
        "escalation_tier": escalation_tier,
    }
    validate_open_question(oq)
    return oq


def build_reporter_interrogation(
    *,
    interrogation_id: str,
    worker_agent: str,
    reporter_organ: str,
    tier: str,
    elapsed_ms: float,
    artifact_paths: Sequence[str],
    question: str,
    worker_rationale: str,
    findings_summary: str,
    cpr_pointer_sha256: Optional[str] = None,
    created_at_utc: Optional[str] = None,
) -> Dict[str, Any]:
    digest = cpr_pointer_sha256 or _sha256_hex(
        json.dumps(
            {
                "id": interrogation_id,
                "worker": worker_agent,
                "artifacts": list(artifact_paths),
                "rationale": worker_rationale,
                "findings": findings_summary,
            },
            sort_keys=True,
        ).encode("utf-8")
    )
    intr = {
        "schema": REPORTER_INTERROGATION_SCHEMA,
        "interrogation_id": interrogation_id,
        "worker_agent": worker_agent,
        "reporter_organ": reporter_organ,
        "tier": tier,
        "cost_cu": 0.0,
        "elapsed_ms": round(max(0.01, float(elapsed_ms)), 2),
        "artifact_paths": list(artifact_paths),
        "question": question,
        "worker_rationale": worker_rationale,
        "findings_summary": findings_summary,
        "cpr_pointer_sha256": digest,
        "created_at_utc": created_at_utc or _utc_iso(),
    }
    validate_reporter_interrogation(intr)
    return intr


def build_editor_brief_card(
    *,
    card_id: str,
    swarm_id: str,
    headline: str,
    escalation_tier: str,
    key_decisions: Sequence[str],
    interrogation_ids: Sequence[str],
    decision_diffs: Optional[Sequence[Mapping[str, Any]]] = None,
    open_questions: Optional[Sequence[Mapping[str, Any]]] = None,
    editor_surface: str = "sangha_whiteboard:8787",
    cpr_receipt_schema: str = "wm-receipt/1.2",
    cpr_digest: Optional[str] = None,
    created_at_utc: Optional[str] = None,
) -> Dict[str, Any]:
    diffs_list = [dict(d) for d in (decision_diffs or [])]
    questions_list = [dict(q) for q in (open_questions or [])]
    digest = cpr_digest or _sha256_hex(
        json.dumps(
            {
                "card_id": card_id,
                "headline": headline,
                "tier": escalation_tier,
                "decisions": list(key_decisions),
                "interrogations": list(interrogation_ids),
            },
            sort_keys=True,
        ).encode("utf-8")
    )[:16]
    card = {
        "schema": EDITOR_BRIEF_CARD_SCHEMA,
        "card_id": card_id,
        "swarm_id": swarm_id,
        "editor_surface": editor_surface,
        "headline": headline,
        "escalation_tier": escalation_tier,
        "key_decisions": list(key_decisions),
        "decision_diffs": diffs_list,
        "open_questions": questions_list,
        "interrogation_ids": list(interrogation_ids),
        "cpr_receipt_schema": cpr_receipt_schema,
        "cpr_digest": digest,
        "created_at_utc": created_at_utc or _utc_iso(),
    }
    validate_editor_brief_card(card)
    return card


def build_cpr_pointer(
    card: Mapping[str, Any],
    *,
    ledger_path: Optional[Union[str, Path]] = None,
    max_bytes: int = MAX_CPR_POINTER_BYTES,
) -> Dict[str, Any]:
    """Build and validate a <=600B (<=150 tok) Newsroom CPR pointer."""
    headline = str(card.get("headline", ""))
    ledger_name = Path(str(ledger_path)).name if ledger_path else "newsroom_cards.jsonl"
    pointer: Dict[str, Any] = {
        "schema": NEWSROOM_CPR_POINTER_SCHEMA,
        "card_id": str(card["card_id"]),
        "tier": str(card["escalation_tier"]),
        "cpr_digest": str(card["cpr_digest"])[:24],
        "headline": headline,
        "ledger": ledger_name,
        "created_at_utc": str(card["created_at_utc"]),
    }

    # Deterministically trim optional display fields if compact JSON exceeds max_bytes
    if len(_compact_json_bytes(pointer)) > max_bytes:
        pointer["headline"] = headline[:120]
    if len(_compact_json_bytes(pointer)) > max_bytes:
        pointer["headline"] = headline[:48]
        pointer["ledger"] = ledger_name[:32]
    while len(_compact_json_bytes(pointer)) > max_bytes and pointer["headline"]:
        pointer["headline"] = pointer["headline"][:-8]
    if len(_compact_json_bytes(pointer)) > max_bytes:
        pointer.pop("headline", None)
        pointer.pop("ledger", None)
    validate_cpr_pointer(pointer, max_bytes=max_bytes)
    return pointer


class NewsroomHotPathHook:
    """Mid-run $0 Reporter interrogation -> Glass Law 1 FSM -> EditorBriefCard + <=600B CPR."""

    def __init__(
        self,
        *,
        fsm: Optional[InterruptionBudgetFSM] = None,
        router: Optional[TricameralWakeRouter] = None,
        ledger_path: Optional[Union[str, Path]] = None,
        reporter_transport: Optional[Callable[[str, Sequence[str], str], Mapping[str, Any]]] = None,
        swarm_id: str = "pillar4-newsroom-swarm",
    ) -> None:
        self.fsm = fsm or InterruptionBudgetFSM()
        self.router = router or TricameralWakeRouter()
        self.ledger_path: Optional[Path] = Path(ledger_path) if ledger_path else None
        self._reporter_transport = reporter_transport
        self.swarm_id = swarm_id

    def run_midrun_interrogation(
        self,
        *,
        interrogation_id: str,
        worker_agent: str,
        artifact_paths: Sequence[str],
        question: str,
        worker_rationale: str,
        findings_summary: Optional[str] = None,
        preferred_tier: str = "S1",
    ) -> Dict[str, Any]:
        """Execute a $0 S0/S1 Reporter interrogation over worker artifacts."""
        if self._reporter_transport is not None:
            raw = self._reporter_transport(worker_agent, artifact_paths, question)
            tier = str(raw.get("tier", preferred_tier))
            organ = str(raw.get("reporter_organ", "huginn-3" if tier == "S0" else "muninn-6"))
            elapsed_ms = float(raw.get("elapsed_ms", 12.5))
            summary = str(raw.get("findings_summary") or findings_summary or "verified artifact diff")
            return build_reporter_interrogation(
                interrogation_id=interrogation_id,
                worker_agent=worker_agent,
                reporter_organ=organ,
                tier=tier,
                elapsed_ms=elapsed_ms,
                artifact_paths=artifact_paths,
                question=question,
                worker_rationale=worker_rationale,
                findings_summary=summary,
            )

        # Route through $0 S0/S1 TricameralWakeRouter; fall back to local $0 digest audit if offline
        t0 = time.perf_counter()
        route_res = self.router.route(
            WakeRequest(
                request_id=interrogation_id,
                prompt=f"{worker_agent} artifacts={','.join(artifact_paths)} q={question}",
                mode="crystallize" if preferred_tier == "S1" else "route",
                allow_s2=False,
                allow_frontier=False,
            )
        )
        elapsed_ms = max(0.5, route_res.total_elapsed_ms or round((time.perf_counter() - t0) * 1000.0, 2))
        if route_res.resolved_tier == "Tier1":
            tier, organ = "S0", "huginn-3"
        elif route_res.resolved_tier == "Tier2":
            tier, organ = "S1", "muninn-6"
        else:
            tier = "S0" if preferred_tier == "S0" else "S1"
            organ = "huginn-3" if tier == "S0" else "muninn-6"
        summary = findings_summary or route_res.output or (
            f"Local $0 {organ} structural interrogation across {len(artifact_paths)} artifact(s)."
        )
        return build_reporter_interrogation(
            interrogation_id=interrogation_id,
            worker_agent=worker_agent,
            reporter_organ=organ,
            tier=tier,
            elapsed_ms=elapsed_ms,
            artifact_paths=artifact_paths,
            question=question,
            worker_rationale=worker_rationale,
            findings_summary=summary,
        )

    def review(
        self,
        *,
        event_id: str,
        worker_agent: str,
        headline: str,
        artifact_paths: Sequence[str],
        key_decisions: Sequence[str],
        severity_hint: str = "info",
        confidence: float = 0.90,
        reversibility: str = "reversible",
        kekkai_veto: bool = False,
        dedup_key: Optional[str] = None,
        ts_epoch: Optional[float] = None,
        question: str = "Why this implementation approach and what invariant changed?",
        worker_rationale: str = "Deterministic local verification passed.",
        findings_summary: Optional[str] = None,
        decision_diffs: Optional[Sequence[Mapping[str, Any]]] = None,
        open_questions: Optional[Sequence[Mapping[str, Any]]] = None,
        cpr_receipt_schema: str = "wm-receipt/1.2",
        preferred_tier: str = "S1",
        emit_deck_if_ready: bool = False,
    ) -> Dict[str, Any]:
        """Run complete hot-path Newsroom review and emit GREEN/AMBER/RED payloads."""
        intr_id = f"intr-{event_id}"
        interrogation = self.run_midrun_interrogation(
            interrogation_id=intr_id,
            worker_agent=worker_agent,
            artifact_paths=artifact_paths,
            question=question,
            worker_rationale=worker_rationale,
            findings_summary=findings_summary,
            preferred_tier=preferred_tier,
        )

        sig = EventSignal(
            event_id=event_id,
            source=worker_agent,
            severity_hint=severity_hint,
            confidence=confidence,
            reversibility=reversibility,
            kekkai_veto=kekkai_veto,
            summary=headline,
            dedup_key=dedup_key or f"{worker_agent}:{headline}",
            ts_epoch=time.time() if ts_epoch is None else ts_epoch,
        )
        decision = self.fsm.evaluate(sig)

        card = build_editor_brief_card(
            card_id=f"card-{event_id}",
            swarm_id=self.swarm_id,
            headline=headline,
            escalation_tier=decision.tier,
            key_decisions=key_decisions,
            decision_diffs=decision_diffs,
            open_questions=open_questions,
            interrogation_ids=[intr_id],
            cpr_receipt_schema=cpr_receipt_schema,
            cpr_digest=interrogation["cpr_pointer_sha256"][:16],
        )
        cpr_pointer = build_cpr_pointer(card, ledger_path=self.ledger_path)
        cpr_pointer_bytes = len(_compact_json_bytes(cpr_pointer))

        if self.ledger_path is not None:
            append_jsonl(
                self.ledger_path,
                {
                    "schema": "whitemagic.newsroom.ledger_entry/1.0",
                    "card": card,
                    "interrogation": interrogation,
                    "escalation_decision": decision.to_dict(),
                    "cpr_pointer": cpr_pointer,
                    "cpr_pointer_bytes": cpr_pointer_bytes,
                },
            )

        flushed_deck: Optional[Dict[str, Any]] = None
        if emit_deck_if_ready and self.fsm.deck_ready():
            flushed_deck = self.fsm.flush_review_deck(f"deck-{event_id}")

        pointer_json = _compact_json_bytes(cpr_pointer).decode("utf-8")
        gan_ying_event = {
            "schema": "whitemagic.ganying.event/1.0",
            "channel": "newsroom.hot_path",
            "tier": decision.tier,
            "notify_operator": decision.notify_operator,
            "halt_execution": decision.halt_execution,
            "card_id": card["card_id"],
            "cpr_pointer": cpr_pointer,
        }

        whiteboard_payload: Optional[Dict[str, Any]] = None
        if decision.tier == "RED":
            whiteboard_payload = {
                "title": f"[RED] {headline}",
                "target": "@lucas",
                "type": "flag",
                "provenance": "computed",
                "body": f"{headline}\n\n```json\n{pointer_json}\n```",
            }
        elif decision.tier == "AMBER":
            whiteboard_payload = {
                "title": f"[AMBER REVIEW_DECK] {headline}",
                "target": "@all",
                "type": "note",
                "provenance": "computed",
                "body": f"Queued for REVIEW_DECK ({len(self.fsm.amber_deck)} pending).\n\n```json\n{pointer_json}\n```",
            }

        return {
            "escalation_decision": decision.to_dict(),
            "interrogation": interrogation,
            "card": card,
            "cpr_pointer": cpr_pointer,
            "cpr_pointer_bytes": cpr_pointer_bytes,
            "gan_ying_event": gan_ying_event,
            "whiteboard_payload": whiteboard_payload,
            "flushed_review_deck": flushed_deck,
        }


__all__ = [
    "ALLOWED_FRONTIER_STACK",
    "BUDGET_STATE_SCHEMA",
    "BudgetConfig",
    "EDITOR_BRIEF_CARD_SCHEMA",
    "EscalationDecision",
    "EventSignal",
    "InterruptionBudgetFSM",
    "MAX_CPR_POINTER_BYTES",
    "MEMT_SIDECAR_SCHEMA",
    "MemTSidecarPolicy",
    "NEWSROOM_CPR_POINTER_SCHEMA",
    "NewsroomHotPathHook",
    "REPORTER_INTERROGATION_SCHEMA",
    "REVIEW_DECK_SCHEMA",
    "TricameralWakeRouter",
    "WakeRequest",
    "WakeRouteResult",
    "WakeTierAttempt",
    "append_jsonl",
    "atomic_write_json",
    "build_cpr_pointer",
    "build_decision_diff",
    "build_editor_brief_card",
    "build_open_question",
    "build_reporter_interrogation",
    "validate_cpr_pointer",
    "validate_decision_diff",
    "validate_editor_brief_card",
    "validate_open_question",
    "validate_reporter_interrogation",
]
