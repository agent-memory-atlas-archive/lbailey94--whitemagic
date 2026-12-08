# Glass 3 Production Laws Mapped onto WhiteMagic Gen3/WMv10 & `$0` Tricameral Wake Organs

**Status:** Architecture Specification (WMv10 Pillar 4)  
**Primary Source:** X Queue `#187` (`@rampglass` / `@seboliver16`, *"Table Stakes for Proactive Agents"*)  
**Measured Evidence:** [probe_results.json](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/probe_results.json)  
**Reference Implementation & Tests:** [glass_wake_probe.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py), [test_pillar4_contracts.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/test_pillar4_contracts.py)

---

## 1. Overview: The Three Glass Production Laws

Building an always-on proactive agent requires solving three structural failure modes—notification fatigue, runaway frontier inference burn, and brittle model-entangled state. WhiteMagic maps Ramp Glass's three production laws directly onto our deterministic storage + `$0` Safe-Rust Tricameral wake hierarchy:

1. **Law 1:** Proactive in execution, conservative in interruption (`GREEN` silent -> `AMBER` batched `REVIEW_DECK` -> `RED` hard interrupt).
2. **Law 2:** Always-on availability without always-on frontier inference (4-tier `$0` event-driven wake stack before frontier escalation).
3. **Law 3:** Memory policy belongs in the model; memory storage belongs outside the model.

---

## 2. Law 1: Proactive Execution & Conservative Interruption

### 2.1 Quiet-by-Default Sangha & Gan Ying Bus
Proactive background agents fail when every intermediate observation pings the human operator. Under Law 1, **execution is continuous and autonomous, while operator interruption is a scarce, budgeted resource**:

- **Quiet-by-Default Bus:** Routine completions, telemetry heartbeats, and reversible checks emit silent structured events to Gan Ying (`wm-ganying-emit`) and the Sangha ledger without ringing `@lucas` or IDE popups.
- **Deduplication Window (`dedup_window_s = 600s`):** Repeated identical signals within the window collapse into `GREEN` silent audit entries (`deduped=True`), preventing alert storms.
- **Constitutional Safety Override:** Only a `wm-huginn kekkai` constitutional veto (`[VETO_NEG0]`) or an irreversible critical gate bypasses the hourly interrupt cap (`halt_execution=True`) so boundary violations are never silenced.

### 2.2 Formal Interruption-Budget & Escalation State Machine (`InterruptionBudgetFSM`)

```text
                       +-----------------------------+
  Inbound EventSignal  |  1. Dedup key seen < 600s   |---> GREEN (silent audit log)
  (severity, conf,     |     and not kekkai_veto?    |
   reversibility,      +-----------------------------+
   kekkai_veto)                      | no
                                     v
                       +-----------------------------+
                       |  2. kekkai_veto OR          |---> RED (hard interrupt + halt_execution)
                       |    (irreversible & critical)|     [Safety override: bypasses budget cap]
                       +-----------------------------+
                                     | no
                                     v
                       +-----------------------------+
                       |  3. Non-safety critical OR  |
                       |    (irreversible & conf<0.85)|
                       +-----------------------------+
                          | yes                 | no
                          v                     v
             +-------------------------+   +-----------------------------+
             | Budget < max_red_per_hr |   | severity==warn OR conf<0.65 |
             | AND cooldown >= 300s?   |   +-----------------------------+
             +-------------------------+      | yes               | no
               | yes             | no         v                   v
               v                 +--------> AMBER               GREEN
              RED                  (batched into REVIEW_DECK)  (silent autonomous)
```

| Tier | Operator Impact | Execution Behavior | Persistence Target |
|---|---|---|---|
| **GREEN** | Silent (`notify_operator=False`) | Autonomous execution continues | Gan Ying bus + `silent_log` + `wm3` event log |
| **AMBER** | Deferred (`queued_for_deck=True`) | Non-blocking work continues; item queued | `whitemagic.glass.review_deck/1.0` flushed at operator review window |
| **RED** | Hard Interrupt (`notify_operator=True`) | Consumes 1 hourly budget token (`max_red_per_hour=3`, `min_red_cooldown_s=300s`); safety vetoes set `halt_execution=True` | Sangha Whiteboard `:8787` `@lucas` + signed CPR pointer |

Reference implementation: `InterruptionBudgetFSM`, `EventSignal`, `BudgetConfig`, `EscalationDecision` in [glass_wake_probe.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py).

---

## 3. Law 2: Always-On Availability Without Always-On Frontier Inference

### 3.1 Concrete 4-Tier Event-Driven `$0` Wake Architecture
Instead of keeping a frontier model polling in a loop, WhiteMagic gates every wake event through four progressively capable `$0` local tiers inside `#![forbid(unsafe_code)]` Safe-Rust (`wm-fleet` + `muninn-engine`) before escalating to paid frontier inference (`Grok 4.7+ -> Gemini 4 Hydrogen (High) -> Gemini 4 Neon (High)`):

| Wake Tier | Component / Spore | Disk Spore Size | Measured Live RSS | Measured Wake Latency (Warm UNIX Socket / CLI) | Cost | Role & Escalation Trigger |
|---|---|---|---|---|---|---|
| **Tier 0** | `wm-army-daemon` (`wm-fleet army daemon --poll-ms 2000 --untrusted-isolation kvm`) | Native Rust binary | **3.29 MB** live RSS (1.23 MB baseline footprint) | **5.18 ms** (`wm-fleet army status` CLI) | **$0.00** | Always-on event loop, Sangha/inbox polling, KVM dispatch; wakes Tier 1 only on actionable delta. |
| **Tier 1 (S0)** | `Huginn-3 School-v4` (`huginn3_school_v4.tm7b`) | **162.0 MB** | **132.51 MB** | Socket: `route` **170.60 ms** (p95 `188.00 ms`), `kekkai` **281.74 ms** (p95 `303.25 ms`), `sutra` **230.64 ms** (p95 `242.41 ms`)<br>CLI (`wm-huginn`): `route` **819.53 ms**, `kekkai` **771.43 ms**, `sutra` **758.83 ms** | **$0.00** | Active-inference EFE router, `PreToolUse` Kekkai firewall (`[VETO_NEG0]`), Sutra glyph compiler, 6D recall rerank. |
| **Tier 2 (S1)** | `Muninn-6 School-v4` (`muninn6_school_v4.tm7b`) | **339.4 MB** | **224.36 MB** | Socket (`crystallize`, `urc_hit_tokens=16`): **102.34 ms** (p95 `115.08 ms`)<br>CLI (`wm-muninn`): **969.96 ms** (engine **414.32 ms**) | **$0.00** | Hippocampal crystallization, conflict reconciliation, Newsroom Reporter artifact interrogation. |
| **Tier 3 (S2)** | `Valkyrie-M3 1.028B` (`valkyrie_m3_1B_school_v40_s3.tm7b`) | **842.0 MB** | On-demand (`~842 MB` mapped) | One-shot cold load: **9,944.50 ms** wall / **640.15 ms** engine inference | **$0.00** | Deep local formal proof, offline PAE synthesis, multi-step code audit when S0/S1 conformal margin is low. |
| **Tier 4 (Frontier)** | `Grok 4.7+` -> `Gemini 4 Hydrogen (High)` -> `Gemini 4 Neon (High)` | Cloud / API | `0 MB` local | Seconds (network) | Metered | Invoked **only** when S0–S2 cannot resolve ambiguity or require multi-file refactoring / apex coordination. |

### 3.2 Key Measured Design Insights from [probe_results.json](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/probe_results.json)
1. **Resident UNIX Sockets Eliminate Subprocess Tax:** Calling `Huginn-3` and `Muninn-6` over `/tmp/wm_huginn.sock` and `/tmp/wm_muninn.sock` (as used by `wm-tricameral-mcp` / daemon mode) cuts round-trip latency from `759–970 ms` (Python CLI spawn) down to **`102.34–281.74 ms`** with URC prefix caching (`urc_hit_tokens=16` on Muninn).
2. **Resident S0+S1 Costs Only `356.87 MB` Combined RAM:** Keeping `wm-army-daemon` (`3.29 MB`) + `Huginn-3 S0` (`132.51 MB`) + `Muninn-6 S1` (`224.36 MB`) warm totals **`360.16 MB` RSS** (`0.00 CU`), whereas `Valkyrie-M3 S2` (`842.0 MB`, `9.94 s` cold disk load, `640.15 ms` inference) stays lazy/on-demand unless a sustained S2 batch is active.

---

## 4. Law 3: Memory Policy in the Model; Memory Storage Outside the Model

### 4.1 Explicit Separation Contract
Conflating policy with storage forces agents either to bloat model weights/KV-cache or to rely on uncontrolled unstructured text dumps. WhiteMagic enforces a strict boundary:

| Layer | Responsibility | Concrete Substrate / Mechanism |
|---|---|---|
| **External Memory Storage (Outside Model)** | Durable, versioned, ACL-scoped, queryable truth with provenance | - **Gen3 LMDB (`wm3`):** `data.mdb` (`records`, `relations`, `postings`, `embeddings`, `nullifiers`, `receipts` DBIs) + append-only `journal.jsonl` ([STORE_LAYOUT.md](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/docs/STORE_LAYOUT.md)).<br>- **SQLite + FTS5 / DuckDB:** Field-weighted full-text + columnar OLAP materialized views linked by `(event_id, session_id, branch, file, line)`.<br>- **Git + CPRs:** `wm-receipt/1.2` / `mandala-cpr-pointer/0.5` verified by [wm-cpr-bridge](file:///home/lucas/.local/bin/wm-cpr-bridge).<br>- **Sidecar Ledgers:** `state.json` (atomic `state.json.tmp + os.replace`) and `.hms` holograms. |
| **Model-Side Memory Policy (Inside Model / Harness)** | **When** to read, **what** to retain/compress/forget, and **when** to bypass | - **NOOA-style Context Policy:** `Huginn-3` (`squeeze`, `recall-rank`) and `Muninn-6` (`crystallize`, `reconcile`) decide what fits in active context vs evicted.<br>- **MemT Topic-Gating (`MemTSidecarHarness`):** Skips memory injection on unrelated queries so base inference remains **bit-identical** (`OFF == exact base model`).<br>- **Branch Supersession:** Active context policy invalidates recalled assertions when live git branch/commit SHA diverges. |

### 4.2 Contract Invariants
1. **No Unbacked Model Recall:** Any factual claim surfaced to an operator `EditorBriefCard` must carry a pointer to external storage (`cpr_digest` / `wm3` record ID / git `(file, line, branch)`).
2. **External Storage Is Model-Agnostic:** Swapping `Huginn-3` or `Gemini 4 Neon (High)` never orphans memory; external `wm3` LMDB, SQLite/DuckDB views, and `state.json` survive across model upgrades.
3. **Zero-Mutation Bypass:** When model-side policy gates memory OFF (`topic_gate` miss), external storage performs zero prompt injection (`prefix_bytes == 0`).
