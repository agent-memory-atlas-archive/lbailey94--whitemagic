# Newsroom Hot-Path Explainability: Workers -> `$0` Reporters -> Sangha Whiteboard Editors

**Status:** Architecture Specification (WMv10 Pillar 4)  
**Primary Source:** X Queue `#214` (`@Vtrivedy10`, *"The Newsroom"* pattern; counterpoint `@deeponailabs` latency overhead)  
**Integration Surfaces:** [wm-cpr-bridge](file:///home/lucas/.local/bin/wm-cpr-bridge), [sangha.py](file:///home/lucas/.local/share/sangha-core/sangha.py) (`http://127.0.0.1:8787`), [wm-tricameral-mcp](file:///home/lucas/.local/bin/wm-tricameral-mcp)  
**Validators & Tests:** [glass_wake_probe.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py), [test_pillar4_contracts.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/test_pillar4_contracts.py)

---

## 1. Architectural Thesis: Moving Explainability into the Hot Path

Offline log dumps fail human operators during fast multi-agent swarms: by the time a post-mortem trace is parsed, stale decisions have already cascaded. **The Newsroom** moves explainability into the **hot path** of execution via three distinct roles—while solving `@deeponailabs`'s per-call latency critique by offloading Reporter work to **resident `$0` S0/S1 Tricameral organs**:

1. **Workers (`Grok 4.7+` / `Gemini 4 Hydrogen (High)`):** Execute scoped implementation/research tasks in isolated workspaces (`share`/`branch`), emitting artifacts and diffs.
2. **Reporters (`Huginn-3 S0` + `Muninn-6 S1` at `$0.00 CU`):** Continuously read worker artifacts mid-run and interrogate workers (`"why this approach?"`, `"what invariant changed?"`) over resident UNIX sockets (`/tmp/wm_huginn.sock`, `/tmp/wm_muninn.sock`) in **`102.34–281.74 ms`** (`0.00 CU`), neutralizing frontier latency and token overhead.
3. **Editors (`Sangha Whiteboard :8787` + `Gemini 4 Neon (High)` coordinator):** Synthesize Reporter outputs + Glass Law 1 `AMBER`/`RED` escalations into a live human Review UI (`EditorBriefCard` with `DecisionDiff` and `OpenQuestion`), backed by Mandala OS Causal Provenance Receipts (`wm-receipt/1.2` / `mandala-cpr-pointer/0.5`).

---

## 2. Neutralizing the `@deeponailabs` Hot-Path Latency Tax

If frontier models served as Reporters on every worker step, explainability would double frontier token cost and add multi-second blocking stalls. WhiteMagic avoids this via asynchronous `$0` Tricameral offload:

```text
+--------------------+   artifact + diff    +-----------------------------------+
|  Swarm Worker      | -------------------> |  Reporter Organ ($0.00 CU)        |
|  (Hydrogen / Grok) |   (non-blocking)     |  S0 Huginn-3 (170.60 ms route)    |
+--------------------+                      |  S1 Muninn-6 (102.34 ms crystallize)|
         ^                                  +-----------------------------------+
         | mid-run interrogation                      |
         | (only on AMBER/RED or drift)               | ReporterInterrogation JSON
         +--------------------------------------------+
                                                      v
+--------------------+   <=600B CPR pointer +-----------------------------------+
|  Offline Trace ETL | <------------------- |  Editor Surface (:8787)           |
|  SQLite/DuckDB/wm3 |                      |  Sangha Whiteboard Review UI      |
+--------------------+                      |  EditorBriefCard + DecisionDiffs  |
                                            +-----------------------------------+
```

- **Zero Frontier Tax:** Mid-run artifact reading, Sutra compression, and rationale interrogation run on local Safe-Rust `muninn-engine` (`S0` 132.51 MB RSS, `S1` 224.36 MB RSS) at **`0.00 CU`**.
- **Bounded Interrogation:** Reporters run out-of-band on artifact writes and only interrupt a Worker if `Huginn-3` flags a Kekkai boundary violation or `Muninn-6` detects cross-worker contradiction.
- **Complementary Offline Trace ETL:** Every `ReporterInterrogation` and `EditorBriefCard` also streams into SQLite+FTS5 / DuckDB / `wm3` for offline trace-mining, `wm-dream` consolidation, and SQL analytics.

---

## 3. Concrete Newsroom JSON Schemas

All four Newsroom payloads are enforced by reference validators in [glass_wake_probe.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py) (`validate_reporter_interrogation`, `validate_editor_brief_card`, `validate_decision_diff`, `validate_open_question`).

### 3.1 `ReporterInterrogation` (`whitemagic.newsroom.reporter_interrogation/1.0`)
Captures mid-run `$0` S0/S1 interrogation of a worker's artifact and rationale:
```json
{
  "schema": "whitemagic.newsroom.reporter_interrogation/1.0",
  "interrogation_id": "intr-20261208-001",
  "worker_agent": "arch-glass-newsroom",
  "reporter_organ": "muninn-6",
  "tier": "S1",
  "cost_cu": 0.0,
  "elapsed_ms": 102.34,
  "artifact_paths": [
    "WMv10/docs/architecture/pillar4/GLASS_3_PRODUCTION_LAWS.md"
  ],
  "question": "Why does InterruptionBudgetFSM bypass cooldown for Kekkai vetoes?",
  "worker_rationale": "Safety-critical Kekkai vetoes must halt irreversible actions even when non-safety RED budget is 0.",
  "findings_summary": "Verified safety_critical_override branch; unit test covers budget=0 veto.",
  "cpr_pointer_sha256": "a3f1c9e8d204b771...",
  "created_at_utc": "2026-12-08T17:50:00Z"
}
```
**Enforced Invariants:** `tier in {"S0", "S1"}`, `cost_cu == 0.0`, `elapsed_ms > 0.0`, non-empty `artifact_paths`, valid hex `cpr_pointer_sha256`.

### 3.2 `DecisionDiff`
Structured semantic diff linking code/doc mutations to git coordinates and a CPR digest:
```json
{
  "diff_id": "diff-01",
  "target_path": "WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py",
  "symbol_or_scope": "InterruptionBudgetFSM.evaluate",
  "before_summary": "Unbounded operator alerts",
  "after_summary": "GREEN/AMBER/RED budget gate with 300s cooldown",
  "branch": "main",
  "commit_sha": "working-tree",
  "reversible": true,
  "cpr_receipt_sha256": "a3f1c9e8d204"
}
```

### 3.3 `OpenQuestion`
Actionable operator decision item surfaced in `REVIEW_DECK` or `RED` interrupt:
```json
{
  "question_id": "oq-01",
  "prompt": "Retain max_red_per_hour=3 for overnight autonomous soak?",
  "blocking": false,
  "recommended_option": "Keep 3/hr with Kekkai override",
  "options": ["Keep 3/hr with Kekkai override", "Raise to 6/hr"],
  "owner_agent": "coordinator",
  "escalation_tier": "AMBER"
}
```

### 3.4 `EditorBriefCard` (`whitemagic.newsroom.editor_brief_card/1.0`)
The live human Review UI card rendered on Sangha Whiteboard (`http://127.0.0.1:8787`):
```json
{
  "schema": "whitemagic.newsroom.editor_brief_card/1.0",
  "card_id": "card-20261208-001",
  "swarm_id": "pillar4-arch-swarm",
  "editor_surface": "sangha_whiteboard:8787",
  "headline": "Glass 3 Laws & Newsroom Contracts Verified",
  "escalation_tier": "AMBER",
  "key_decisions": [
    "Offloaded mid-run artifact reading to S0/S1 Tricameral organs (96-240 ms, 0.00 CU)",
    "Enforced GREEN/AMBER/RED interruption budget before Sangha @lucas alerts"
  ],
  "decision_diffs": [ "..." ],
  "open_questions": [ "..." ],
  "interrogation_ids": ["intr-20261208-001"],
  "cpr_receipt_schema": "wm-receipt/1.2",
  "cpr_digest": "a3f1c9e8d204",
  "created_at_utc": "2026-12-08T17:51:00Z"
}
```

---

## 4. Mandala OS CPR & Sangha Whiteboard `:8787` Integration

To guarantee every `EditorBriefCard` on `http://127.0.0.1:8787` is cryptographically grounded rather than unverified LLM prose:

1. **Receipt Verification & Translation:** [wm-cpr-bridge](file:///home/lucas/.local/bin/wm-cpr-bridge) (`verify_receipt`, `translate_to_wm_receipt`) verifies `wm-receipt/1.2` (`crystal_sha256`), `wm-confinement-receipt/1.1` (`hmac-sha256`), `mandala-cpr-pointer/0.5`, and `continuity-receipt/0.5` bundles before publishing.
2. **`<= 600 B` (`<= 150 tok`) Pointer Budget:** `wm-cpr-bridge publish` emits compact pointers (`MAX_POINTER_BYTES = 600`) to `cpr_bridge.jsonl` and Sangha (`sangha post --provenance computed`), keeping the live Editor board crisp while full raw traces reside in `receipts/` and SQLite/DuckDB ETL tables.
3. **Room & Provenance Hygiene:** Posts carry explicit Sangha metadata (`Type`, `Scope`, `Room`, and `provenance` in `{computed, fetched, recalled, testimony}` per [sangha.py](file:///home/lucas/.local/share/sangha-core/sangha.py)) so operators immediately distinguish verified computed diffs from recalled testimony.
