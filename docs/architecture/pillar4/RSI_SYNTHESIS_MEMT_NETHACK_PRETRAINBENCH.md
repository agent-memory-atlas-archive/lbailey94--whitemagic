# Pillar 4 RSI Synthesis: MemT-Harness (#181), NetHack+ (#186), and PreTrainBench (#195)

**Status:** Architecture Specification & Contract Reference (WMv10 Pillar 4)  
**Primary Sources:** X Queue `#181` (`@kabeaiillust`, `MemT-Harness`), `#186` (`@liujonathan24`, NetHack+ `arXiv:2612.06161`), `#195` (`@fanofaliens`, `PreTrainBench` / ApexLM 5.38B MoE)  
**Verification Harness:** [glass_wake_probe.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py), [test_pillar4_contracts.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/test_pillar4_contracts.py)

---

## 1. Executive Synthesis

Three Pillar 4 engineering artifacts converge on a single operational thesis for **WhiteMagic v10 + Gen3/Gen4 + Valkyrie-M3** Recursive Self-Improvement (RSI):

1. **Zero-Interference Sidecar Memory (`#181` MemT-Harness):** Persistent memory attached to unmodified local weights must guarantee **bit-identical bypass** when gated OFF (`sha256(out) == sha256(base)`) and **crash-safe persistence** via `state.json.tmp + fsync + os.replace`.
2. **Single-Struct Deterministic Rewind & Offline Trace Distillation (`#186` NetHack+):** Consolidating mutable world state into a single serializable struct unlocks deterministic snapshot/restore and rewind search (`2.8x` over best-of-k), hard anti-tampering via kernel confinement, and offline PAE search-trace distillation (`2.5x` without test-time search, reinforcing `#179` FrontierMemory offline dream cycles).
3. **24-Hour Autonomous Closed-Loop R&D (`#195` PreTrainBench):** Autonomous experiment execution (curate data -> build tokenizer/harness -> run ablation ladder -> train `5.38B` MoE -> author paper/artifacts) maps directly onto WhiteMagic's closed-loop RSI stack (`wm-sim` + `wm-dream` + `DuoDiscover` proxy yardsticks) strictly on the approved compute ladder (`$0 Tricameral -> Grok 4.7+ -> Gemini 4 Hydrogen (High) -> Gemini 4 Neon (High)`).

---

## 2. `#181` MemT-Harness: Portable Sidecar Memory & Bit-Identical Topic Gating

### 2.1 Architectural Contract
`MemT-Harness` demonstrates that persistent sidecar state + rolling turn auto-summarization can augment unmodified local models (`Qwen4-35B-A3B` Q5_K_M spot-20 `12/20`, `Δswap +10.61`) without fine-tuning or corrupting off-topic inference:

| Invariant | Mechanism | WhiteMagic Alignment |
|---|---|---|
| **Bit-Identical Bypass** | Topic gate checks lexical/semantic relevance against active ledger topics; when `enabled=False` or overlap `< threshold`, **0 prefix tokens** are injected (`sha256(model_input) == sha256(base_prompt)`). | Prevents memory-injection regression on clean reasoning/coding tasks (`MemTSidecarHarness.prepare_model_input`). |
| **Crash-Safe Atomic Persistence** | Every turn update serializes to `<state>.json.tmp`, calls `flush()` + `os.fsync()`, and commits via `os.replace(tmp, state_path)`. | Eliminates partial-write JSON corruption across process restarts or power loss; complements `wm3` LMDB (`data.mdb` + `journal.jsonl`) sidecars ([STORE_LAYOUT.md](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/docs/STORE_LAYOUT.md)). |
| **Portable Dual-Layer Sidecar** | Human-inspectable JSON ledger (`state.json`) travels alongside binary neural state. | Pairs with Gen3 `wm3` LMDB (`records`/`relations` DBIs) and `muninn-engine` `.hms` rolling estate holograms (`huginn1_estate.hms`, `muninn4_hippocampus.hms`) / Gen4 `VALK4` spores. |

### 2.2 Integration Flow
1. **Turn Start:** `wm-huginn` (`S0`) or lexical `topic_gate(query)` evaluates overlap against the sidecar topic index.
2. **Bypass Path (`OFF` / Unrelated):** Returns exact `base_prompt_bytes` unmodified; zero context-window tax and zero KV-cache invalidation.
3. **Inject Path (`ON` / Related):** Prepends bounded `[MEMT_SIDECAR]...[/MEMT_SIDECAR]` digest lines, linking pointers back to immutable `wm3` event IDs.
4. **Turn End:** `wm-muninn` (`S1`) crystallizes state delta and persists via `atomic_save()` (`state.json.tmp` -> `fsync` -> `os.replace`).

---

## 3. `#186` NetHack+ (`arXiv:2612.06161`): Single-Struct Snapshot, Rewind Search & PAE Distillation

### 3.1 Single-Struct Consolidation -> `2.8x` Rewind Search
Legacy C/Python simulators scatter RNG seeds, entity tables, timers, and flags across module globals, making deterministic branching impossible. NetHack+ consolidates all mutable state into **one self-contained struct**:
- **Contract (`NetHackWorldStruct`):** Every field — including `rng_state`, coordinates, inventory/resources, `step_count`, and terminal flags — lives inside one immutable/copyable struct with canonical SHA-256 `snapshot()` and verified `restore()`.
- **Payoff:** Zero hidden globals enable parallel worker rollouts, exact counterfactual replay (`snapshot -> step -> restore -> step` yields identical SHA-256 digests), and **trajectory rewind/beam search** (`2.8x` over best-of-k). Integrating scoped skills lifted `BALROGmin` by `+25%` while cutting per-game cost by `94%`.

### 3.2 Verifiers Anti-Tampering (Landlock + Kekkai Synergy)
In agentic benchmarks and autonomous sandboxes, agents must not mutate simulator/harness memory or grading state directly:
- **NetHack+ Verifiers:** Sandboxing blocks live memory tampering so scores can only advance through legal environment transitions.
- **WhiteMagic Synergy:**
  1. **Kernel Boundary (`Landlock LSM` / Firecracker KVM):** `wm-fleet army daemon --untrusted-isolation kvm` confines untrusted execution away from host files and harness directories.
  2. **Runtime Integrity (`KekkaiStructGuard` + `wm-huginn kekkai`):** Every authorized transition passes through `authorized_step()`, verifying the pre-step SHA-256 digest of the world struct before advancing and rejecting any out-of-band state mutation.

### 3.3 Offline PAE Search-Trace Distillation (`2.5x` Without Test-Time Search)
NetHack+ proves that RL finetuning / distillation on **Plan-Act-Evaluate (PAE) rewind search traces** outperforms raw bot trajectories by **2.5x** at inference time **without paying test-time search latency**:
- **Dream-Cycle Convergence (`#179` + `#186`):** Expensive rewind search runs **offline** during `wm-dream` / Valkyrie training cycles (`S2` / GPU), generating verified high-reward PAE trajectories.
- **Fast Policy Execution:** Local `S0/S1/S2` organs (`Huginn-3`, `Muninn-6`, `Valkyrie-M3`) distill those rewind traces into compressed weights and skills, achieving strong single-pass test-time execution at `$0` marginal inference cost.

---

## 4. `#195` PreTrainBench: 24-Hour Autonomous R&D Loop on WhiteMagic RSI

`PreTrainBench` demonstrated an end-to-end 24-hour autonomous ML research loop (using Gemini 4 Neon on 16 H100 GPUs): data curation, custom tokenizer construction, 25 controlled experiments, architecture design and pretraining of **ApexLM (5.38B-parameter MoE on 37B tokens)**, and automated paper/trace publication.

### 4.1 Mapping PreTrainBench onto WhiteMagic RSI & Approved Model Stack
To run autonomous R&D loops safely without burning frontier quota on routine bookkeeping, WhiteMagic assigns each loop phase to the **strictly approved model stack**:

| R&D Phase | Approved Tier / Organ | WhiteMagic Substrate & Guardrail |
|---|---|---|
| **0. Telemetry & Failure Audit** | `$0` Local (`Huginn-3 S0`, `Muninn-6 S1`) + `wm-sim` | `wm-sim query "<topic>" --include-failures` checks prior failed recipes before launching a run; `wm-dream` summarizes rolling telemetry into `<480 B` `dream_digest.md` ([wm-dream](file:///home/lucas/.local/bin/wm-dream)). |
| **1. Hypothesis & Ablation Codegen** | `Grok 4.7+` / `Gemini 4 Hydrogen (High)` | Scoped parallel workers generate tokenizer/dataloader/ablation diffs in isolated workspaces (`share`/`branch`). |
| **2. Proxy Yardstick Screening (`DuoDiscover`)** | `$0` Local (`Valkyrie-M3 S2` + deterministic probes) | Fast proxy yardsticks + `KekkaiStructGuard` filter regressions before expensive GPU pretraining epochs launch. |
| **3. Autonomous 24h Loop Coordination & Synthesis** | `Gemini 4 Neon (High)` | Reviews experiment scoreboard across `wm3` + DuckDB telemetry, selects winning MoE hyperparameters, and synthesizes reproducible CPR-backed report + artifacts. |
| **4. Safety & Budget Gate** | `wm-huginn kekkai` + Glass Law 1 FSM | Blocks destructive workspace/data operations (`[VETO_NEG0]`) and batches non-blocking ablation status into `AMBER` `REVIEW_DECK`. |

### 4.2 Verifiable Execution Contract
All Pillar 4 contracts above (`MemTSidecarHarness`, `NetHackWorldStruct`, `KekkaiStructGuard`, `rewind_beam_search`) are implemented and verified in [glass_wake_probe.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/glass_wake_probe.py) and tested by [test_pillar4_contracts.py](file:///home/lucas/Desktop/front%20burner/repos/WHITEMAGIC/WMv10/benchmarks/pillar4_architecture_probes/test_pillar4_contracts.py).
