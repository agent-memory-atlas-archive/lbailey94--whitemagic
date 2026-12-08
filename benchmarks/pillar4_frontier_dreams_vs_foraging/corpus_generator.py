#!/usr/bin/env python3
"""Deterministic multi-session engineering event log & 48-query Pillar 4 benchmark suite.

Grounds the empirical comparison across posts:
  - #096 (@arjunkmrm): SQL/FTS5 foraging over immutable event log (exact_fact sweet spot)
  - #145 (@nicoloboschi / @coloradotravis): Ambient advising memory vs one-shot answering
  - #150 (@evisdrenova): Multi-session breadth, noisy typos/paraphrases, (file, line, branch) tags
  - #159 (@arjunkmrm): DuckDB columnar OLAP sink + incremental view materialization (IVM)
  - #179 (@sarahwooders): FrontierMemory offline frontier-model dreams vs weak-model sham dreams
"""

from __future__ import annotations

import hashlib
import json
import random
from dataclasses import asdict, dataclass
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

SEED = 20261208
SCALES = (1000, 10000, 50000)

QUERY_CLASSES = (
    "exact_fact",
    "noisy_typo_paraphrase",
    "multi_session_olap",
    "ambient_advising",
)

REPOS = ("whitemagic-gen3", "mandala-os", "valkyrie-core", "sangha-bus")
BRANCHES = (
    "main",
    "release/v11",
    "feat/duckdb-ivm",
    "feat/ghrr-binding",
    "security/hardening",
    "exp/zero-copy-wal",
)

NOISE_COMPONENTS = [
    ("webhook_ingest", "ingest/http_hook.py"),
    ("lmdb_reader", "kernel/lmdb_pool.rs"),
    ("duckdb_exporter", "olap/sink_export.py"),
    ("retry_scheduler", "worker/backoff_sched.py"),
    ("cache_layer", "cache/lru_store.py"),
    ("auth_middleware", "auth/jwt_guard.py"),
    ("stdio_bridge", "mcp/frame_io.py"),
    ("checkpoint_mgr", "state/snap_mgr.py"),
    ("git_watcher", "vcs/tree_poll.py"),
    ("dream_loop", "dream/scheduler.rs"),
    ("sqlite_fts", "store/fts_idx.py"),
    ("grpc_router", "net/mux_router.rs"),
]


@dataclass(frozen=True)
class EventRow:
    event_id: str
    session_id: str
    ts: str
    repo: str
    branch: str
    file: str
    line: int
    kind: str
    payload_json: str

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass(frozen=True)
class BenchmarkQuery:
    query_id: str
    query_class: str
    prompt: str
    target_event_ids: tuple[str, ...]
    expected_answer: str
    expected_branch: str
    expected_file: str
    expected_line: int
    olap_spec: dict[str, Any] | None = None
    post_refs: tuple[str, ...] = ()

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass(frozen=True)
class DreamCrystal:
    crystal_id: str
    cluster_kind: str
    title: str
    task_triggers: tuple[str, ...]
    causal_diagnosis: str
    actionable_rule: str
    synthetic_practice_task: str
    source_event_ids: tuple[str, ...]
    provenance: tuple[dict[str, Any], ...]
    weak_summary: str

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


def _ts_at(base: datetime, offset_minutes: int) -> str:
    return (base + timedelta(minutes=offset_minutes)).strftime("%Y-%m-%dT%H:%M:%SZ")


def _payload(
    *,
    error_code: str,
    component: str,
    summary: str,
    resolution: str,
    tags: list[str],
    metrics: dict[str, Any] | None = None,
) -> str:
    return json.dumps(
        {
            "error_code": error_code,
            "component": component,
            "summary": summary,
            "resolution": resolution,
            "tags": tags,
            "metrics": metrics or {},
        },
        separators=(",", ":"),
        sort_keys=True,
    )


def build_signal_spec() -> tuple[list[EventRow], list[BenchmarkQuery], list[DreamCrystal]]:
    """Build deterministic ground-truth target events, 48 queries, and frontier dream crystals."""
    base_ts = datetime(2026, 11, 1, 8, 0, 0, tzinfo=timezone.utc)
    events: list[EventRow] = []
    queries: list[BenchmarkQuery] = []
    crystals: list[DreamCrystal] = []

    # ------------------------------------------------------------------
    # CLASS 1: exact_fact (12 queries — #096 SQL/FTS5 sweet spot)
    # ------------------------------------------------------------------
    exact_specs = [
        (
            "Q01", "evt_sig_001", "sess_0012", 120, "whitemagic-gen3", "main",
            "storage/wal.rs", 142, "decision", "NONE", "wal_checkpointer",
            "Ratified wal_checkpoint_timeout_ms=2500 for group commit durability",
            "Keep wal_checkpoint_timeout_ms=2500 across WAL epochs",
            ["wal", "checkpoint", "ratified"],
            "What wal_checkpoint_timeout_ms was ratified in storage/wal.rs?",
            "2500",
        ),
        (
            "Q02", "evt_sig_002", "sess_0019", 240, "whitemagic-gen3", "main",
            "crypto/merkle.rs", 88, "error", "E_MERKLE_EPOCH_SKEW", "merkle_verifier",
            "verify_merkle_root emits E_MERKLE_EPOCH_SKEW when parent epoch lags child epoch",
            "Abort verification and re-sync journal before verifying root",
            ["merkle", "epoch", "error_code"],
            "Which exact error code is emitted by verify_merkle_root in crypto/merkle.rs?",
            "E_MERKLE_EPOCH_SKEW",
        ),
        (
            "Q03", "evt_sig_003", "sess_0027", 360, "mandala-os", "security/hardening",
            "sandbox/kekkai_lsm.c", 311, "decision", "NONE", "kekkai_landlock",
            "Set LANDLOCK_ABI_FLOOR=ABI_V4 for deterministic kernel path confinement",
            "Require kernel >= ABI_V4 or fail closed with E_LANDLOCK_UNSUPPORTED",
            ["landlock", "kekkai", "abi"],
            "What LANDLOCK_ABI_FLOOR constant is enforced in sandbox/kekkai_lsm.c?",
            "ABI_V4",
        ),
        (
            "Q04", "evt_sig_004", "sess_0034", 480, "whitemagic-gen3", "main",
            "kernel/lmdb_env.rs", 64, "decision", "NONE", "lmdb_env",
            "Configured LMDB_MAX_READERS=1024 with 16 GiB sparse map size",
            "Monitor reader slots via wm3 status; alert above 80% saturation",
            ["lmdb", "readers", "config"],
            "What LMDB_MAX_READERS limit is configured in kernel/lmdb_env.rs?",
            "1024",
        ),
        (
            "Q05", "evt_sig_005", "sess_0041", 600, "valkyrie-core", "feat/ghrr-binding",
            "gen4/ghrr_bind.rs", 195, "decision", "NONE", "ghrr_algebra",
            "Selected GHRR_SO4_DIMENSION=16 for non-commutative relational binding",
            "Use SO(4)^16 unitary blocks for order-sensitive role-filler binding",
            ["ghrr", "so4", "gen4"],
            "What GHRR_SO4_DIMENSION is specified in gen4/ghrr_bind.rs?",
            "16",
        ),
        (
            "Q06", "evt_sig_006", "sess_0055", 720, "sangha-bus", "main",
            "bus/sangha_sync.py", 77, "decision", "NONE", "sangha_heartbeat",
            "Pinned SANGHA_HEARTBEAT_INTERVAL_SEC=15 for quiet-by-default worker bus",
            "Never poll tighter than 15s unless wake hook fires",
            ["sangha", "heartbeat", "interval"],
            "What SANGHA_HEARTBEAT_INTERVAL_SEC is pinned in bus/sangha_sync.py?",
            "15",
        ),
        (
            "Q07", "evt_sig_007", "sess_0063", 840, "mandala-os", "feat/duckdb-ivm",
            "olap/duck_sink.py", 214, "decision", "NONE", "openivm_sink",
            "Set OPENIVM_DELTA_FLUSH_ROWS=4096 for incremental materialized view batching",
            "Flush delta batches every 4096 rows into DuckDB views",
            ["duckdb", "openivm", "flush"],
            "What OPENIVM_DELTA_FLUSH_ROWS threshold is set in olap/duck_sink.py?",
            "4096",
        ),
        (
            "Q08", "evt_sig_008", "sess_0072", 960, "mandala-os", "release/v11",
            "cpr/receipt_sign.rs", 109, "decision", "NONE", "cpr_signer",
            "Ratified CPR_ED25519_DOMAIN_TAG=WM_CPR_V3 for Causal Provenance Receipts",
            "Reject signatures lacking WM_CPR_V3 domain separation prefix",
            ["cpr", "ed25519", "domain_tag"],
            "What CPR_ED25519_DOMAIN_TAG is ratified in cpr/receipt_sign.rs?",
            "WM_CPR_V3",
        ),
        (
            "Q09", "evt_sig_009", "sess_0084", 1080, "whitemagic-gen3", "main",
            "dream/regime_vec.rs", 231, "decision", "NONE", "dream_gate",
            "Calibrated DREAM_ADAPTIVE_GATE_TAU=0.900 under quiescence q=1.0",
            "Dissolve dream proposals scoring below 0.900 utility threshold",
            ["dream", "tau", "gate"],
            "What DREAM_ADAPTIVE_GATE_TAU threshold is calibrated in dream/regime_vec.rs?",
            "0.900",
        ),
        (
            "Q10", "evt_sig_010", "sess_0095", 1200, "valkyrie-core", "main",
            "wake/tricameral_cfg.toml", 28, "decision", "NONE", "huginn_s0",
            "Enforced HUGINN_WAKE_VRAM_BUDGET_MB=256 for zero-cost S0 wake tier",
            "Keep S0 model resident within 256MB ceiling",
            ["huginn", "vram", "tricameral"],
            "What HUGINN_WAKE_VRAM_BUDGET_MB is enforced in wake/tricameral_cfg.toml?",
            "256",
        ),
        (
            "Q11", "evt_sig_011", "sess_0104", 1320, "whitemagic-gen3", "main",
            "search/fts_ranker.sql", 44, "decision", "NONE", "fts5_bm25",
            "Tuned FTS5_BM25_K1_CALIBRATION=1.2 with field weights (10.0, 4.0, 1.0)",
            "Preserve k1=1.2 in FTS5 BM25 auxiliary ranking function",
            ["fts5", "bm25", "k1"],
            "What FTS5_BM25_K1_CALIBRATION value is set in search/fts_ranker.sql?",
            "1.2",
        ),
        (
            "Q12", "evt_sig_012", "sess_0118", 1440, "mandala-os", "security/hardening",
            "security/quarantine.rs", 173, "decision", "NONE", "taint_quarantine",
            "Configured TAINT_RING_QUARANTINE_TTL_HR=72 before cold archive eviction",
            "Hold tainted artifacts for 72 hours for forensic audit",
            ["quarantine", "ttl", "security"],
            "What TAINT_RING_QUARANTINE_TTL_HR is configured in security/quarantine.rs?",
            "72",
        ),
    ]

    for (qid, eid, sid, mins, repo, branch, fpath, line, kind, err, comp, summ, res, tags, prompt, ans) in exact_specs:
        ev = EventRow(
            event_id=eid,
            session_id=sid,
            ts=_ts_at(base_ts, mins),
            repo=repo,
            branch=branch,
            file=fpath,
            line=line,
            kind=kind,
            payload_json=_payload(error_code=err, component=comp, summary=summ, resolution=res, tags=tags),
        )
        events.append(ev)
        queries.append(
            BenchmarkQuery(
                query_id=qid,
                query_class="exact_fact",
                prompt=prompt,
                target_event_ids=(eid,),
                expected_answer=ans,
                expected_branch=branch,
                expected_file=fpath,
                expected_line=line,
                post_refs=("#096",),
            )
        )

    # ------------------------------------------------------------------
    # CLASS 2: noisy_typo_paraphrase (12 queries — #150 critique)
    # Query uses typos, abbreviations, synonyms NOT literally present in event
    # ------------------------------------------------------------------
    noisy_specs = [
        (
            "Q13", "evt_sig_013", "sess_0125", 1600, "mandala-os", "main",
            "src/pg_bouncer.py", 88, "fix", "E_PG_POOL_EXHAUST", "pg_bouncer",
            "Mitigated connection pool exhaustion during burst traffic",
            "Set max_overflow=64 and pool_pre_ping=True on SQLAlchemy engine",
            ["postgres", "pool", "connections"],
            "fix db socket leak exhausion pgbouncer overflow",
            "max_overflow=64 and pool_pre_ping=True",
            ["socket leak", "exhausion", "pgbouncer", "db pool", "overflow"],
        ),
        (
            "Q14", "evt_sig_014", "sess_0132", 1720, "valkyrie-core", "main",
            "infer/kv_cache.cu", 412, "fix", "E_KV_OOM_FRAG", "kv_allocator",
            "Resolved CUDA out-of-memory slab fragmentation under mixed sequence lengths",
            "Enable paged_attention_block_size=16 with arena compaction",
            ["cuda", "attention", "allocator"],
            "gpu vram oom fragmantation paged attn blk size",
            "paged_attention_block_size=16",
            ["gpu vram", "oom", "fragmantation", "attn", "blk", "paged"],
        ),
        (
            "Q15", "evt_sig_015", "sess_0139", 1840, "mandala-os", "security/hardening",
            "auth/token_verifier.rs", 156, "fix", "E_SIG_MALLEABLE", "ed25519_auth",
            "Patched asymmetric Ed25519 signature malleability on non-canonical points",
            "Enforce strict canonical R encoding and cofactorless verification",
            ["crypto", "signature", "auth"],
            "eddsa sig verifyer mallebility canonical r check",
            "strict canonical R encoding",
            ["eddsa", "sig", "verifyer", "mallebility", "canonical r"],
        ),
        (
            "Q16", "evt_sig_016", "sess_0144", 1960, "mandala-os", "security/hardening",
            "fs/archive_unpack.go", 203, "fix", "E_SYMLINK_ESCAPE", "tar_unpacker",
            "Blocked recursive symlink traversal escape inside untrusted bundle extractor",
            "Open targets with O_NOFOLLOW and verify realpath prefix containment",
            ["filesystem", "symlink", "bundle"],
            "dir traversal symlink breakout tar extract nofollow",
            "O_NOFOLLOW and realpath containment",
            ["dir traversal", "breakout", "tar extract", "nofollow"],
        ),
        (
            "Q17", "evt_sig_017", "sess_0151", 2080, "sangha-bus", "main",
            "net/grpc_mux.rs", 94, "fix", "E_H2_RST_STREAM", "grpc_transport",
            "Eliminated HTTP/2 stream reset storm under bursty RPC multiplexing",
            "Cap max_concurrent_streams=256 and enable adaptive window scaling",
            ["grpc", "http2", "transport"],
            "http2 grpc rst_stream flood concurent streams cap",
            "max_concurrent_streams=256",
            ["http2", "rst_stream", "flood", "concurent", "streams"],
        ),
        (
            "Q18", "evt_sig_018", "sess_0158", 2200, "valkyrie-core", "feat/ghrr-binding",
            "sim/fp16_accum.rs", 131, "fix", "E_FP16_DRIFT", "tensor_accum",
            "Corrected half-width numerical precision drift over long rollouts",
            "Promote dot-product accumulator register from fp16 to fp32",
            ["numerics", "precision", "rollout"],
            "half precision quantisation drift accumulater float32",
            "promote accumulator to fp32",
            ["half precision", "quantisation", "accumulater", "float32"],
        ),
        (
            "Q19", "evt_sig_019", "sess_0164", 2320, "whitemagic-gen3", "main",
            "core/shard_mgr.rs", 287, "fix", "E_LOCK_INVERSION", "shard_manager",
            "Prevented circular mutex acquisition between shard_lock and index_lock",
            "Enforce global lock hierarchy: always acquire shard_lock before index_lock",
            ["concurrency", "mutex", "shards"],
            "deadlok lock order inversion shard idx mutex",
            "acquire shard_lock before index_lock",
            ["deadlok", "lock order", "idx", "mutex inversion"],
        ),
        (
            "Q20", "evt_sig_020", "sess_0171", 2440, "mandala-os", "main",
            "ui/markdown_clip.ts", 62, "fix", "E_UTF8_CHAR_BOUNDARY", "snippet_renderer",
            "Repaired multi-byte codepoint boundary panic while slicing long previews",
            "Use Intl.Segmenter / char-boundary walk before clamping byte length",
            ["markdown", "preview", "rendering"],
            "unicode multibyte char slice crash markdown truncat",
            "char-boundary walk before clamping",
            ["unicode", "multibyte", "slice crash", "truncat"],
        ),
        (
            "Q21", "evt_sig_021", "sess_0179", 2560, "whitemagic-gen3", "exp/zero-copy-wal",
            "storage/lsm_compactor.rs", 339, "fix", "E_COMPACT_STARVE", "lsm_engine",
            "Stopped background compaction starvation causing write stalls on NVMe",
            "Apply iops_throttle=8000 and separate L0 flush threadpool",
            ["storage", "lsm", "nvme"],
            "disk nvme compacion starvaton write stall throttle",
            "iops_throttle=8000",
            ["disk", "compacion", "starvaton", "write stall"],
        ),
        (
            "Q22", "evt_sig_022", "sess_0185", 2680, "sangha-bus", "release/v11",
            "mesh/peer_dialer.go", 118, "fix", "E_DNS_STALE_PIN", "peer_dialer",
            "Fixed stale hostname resolution pinning after container IP rotation",
            "Bypass static dial cache and honor DNS TTL<=30s",
            ["mesh", "dialer", "networking"],
            "stalled dns cache ttl refresh peer dialer",
            "honor DNS TTL<=30s",
            ["stalled", "dns", "ttl", "refresh"],
        ),
        (
            "Q23", "evt_sig_023", "sess_0192", 2800, "whitemagic-gen3", "security/hardening",
            "codec/varint_dec.c", 54, "fix", "E_VARINT_OVERFLOW", "wire_codec",
            "Addressed arithmetic wrap-around vulnerability in variable-length integer parser",
            "Replace raw shift-add with checked_mul_u64 and 10-byte limit",
            ["codec", "security", "parser"],
            "int overflow varint decoder unchecked multiply",
            "checked_mul_u64 and 10-byte limit",
            ["int overflow", "varint", "decoder", "unchecked multiply"],
        ),
        (
            "Q24", "evt_sig_024", "sess_0199", 2920, "sangha-bus", "main",
            "gw/ws_fanout.rs", 175, "fix", "E_WS_BACKPRESSURE", "ws_gateway",
            "Mitigated unbounded subscriber buffering bloat under stalled clients",
            "Switch to bounded mpsc=1024 channel with drop-oldest policy",
            ["gateway", "pubsub", "buffering"],
            "websoket slow consumer mem bloat bounded channel",
            "bounded mpsc=1024 with drop-oldest",
            ["websoket", "slow consumer", "mem bloat", "channel"],
        ),
    ]

    for (qid, eid, sid, mins, repo, branch, fpath, line, kind, err, comp, summ, res, tags, prompt, ans, synonyms) in noisy_specs:
        ev = EventRow(
            event_id=eid,
            session_id=sid,
            ts=_ts_at(base_ts, mins),
            repo=repo,
            branch=branch,
            file=fpath,
            line=line,
            kind=kind,
            payload_json=_payload(error_code=err, component=comp, summary=summ, resolution=res, tags=tags),
        )
        events.append(ev)
        queries.append(
            BenchmarkQuery(
                query_id=qid,
                query_class="noisy_typo_paraphrase",
                prompt=prompt,
                target_event_ids=(eid,),
                expected_answer=ans,
                expected_branch=branch,
                expected_file=fpath,
                expected_line=line,
                post_refs=("#150",),
            )
        )
        crystals.append(
            DreamCrystal(
                crystal_id=f"crys_syn_{qid.lower()}",
                cluster_kind="synonym_semantic_bridge",
                title=f"Semantic Bridge: {comp} ({err})",
                task_triggers=tuple(synonyms + [prompt]),
                causal_diagnosis=f"{summ} ({err}) in {fpath}:{line} on branch {branch}",
                actionable_rule=res,
                synthetic_practice_task=f"Reproduce {err} in {fpath} and assert {res}",
                source_event_ids=(eid,),
                provenance=({"event_id": eid, "file": fpath, "line": line, "branch": branch},),
                weak_summary=f"Handle issue in {comp} properly to avoid failures.",
            )
        )

    # ------------------------------------------------------------------
    # CLASS 3: multi_session_olap (12 queries — #150 / #159 DuckDB IVM)
    # Cross-session aggregations, branch-filtered histories, latest-fix provenance
    # ------------------------------------------------------------------
    # 4 hotspot aggregations (each has 4 events across 4 sessions on target branch + distractor spikes on exp/*)
    hotspot_specs = [
        ("Q25", "feat/duckdb-ivm", "E_OOM_KILLED", "olap/parquet_spill.py", 140, "mandala-os", "parquet_spiller"),
        ("Q26", "main", "E_LMDB_MAP_FULL", "kernel/lmdb_resize.rs", 218, "whitemagic-gen3", "lmdb_resizer"),
        ("Q27", "release/v11", "E_TEST_FLAKY_RACE", "tests/test_consensus_barrier.py", 79, "sangha-bus", "consensus_tests"),
        ("Q28", "feat/ghrr-binding", "E_NAN_GRADIENT", "gen4/so4_manifold.rs", 304, "valkyrie-core", "so4_projector"),
    ]
    for idx, (qid, branch, err, fpath, line, repo, comp) in enumerate(hotspot_specs):
        target_eids: list[str] = []
        for s_i in range(4):
            eid = f"evt_olap_h{idx}_{s_i}"
            sid = f"sess_{205 + idx * 5 + s_i:04d}"
            target_eids.append(eid)
            events.append(
                EventRow(
                    event_id=eid,
                    session_id=sid,
                    ts=_ts_at(base_ts, 3100 + idx * 100 + s_i * 15),
                    repo=repo,
                    branch=branch,
                    file=fpath,
                    line=line + s_i,
                    kind="error",
                    payload_json=_payload(
                        error_code=err,
                        component=comp,
                        summary=f"Recurring {err} observed during batch run #{s_i+1}",
                        resolution="Pending hotspot triage",
                        tags=["olap_hotspot", branch, err.lower()],
                    ),
                )
            )
        # Add distractor events on a DIFFERENT branch (exp/zero-copy-wal) with higher raw count (5) in a single session
        for d_i in range(5):
            events.append(
                EventRow(
                    event_id=f"evt_olap_h{idx}_dist_{d_i}",
                    session_id=f"sess_{205 + idx * 5 + 4:04d}",  # only 1 distinct session!
                    ts=_ts_at(base_ts, 3100 + idx * 100 + d_i),
                    repo=repo,
                    branch="exp/zero-copy-wal",
                    file=f"exp/scratch_{idx}.py",
                    line=10 + d_i,
                    kind="error",
                    payload_json=_payload(
                        error_code=err,
                        component=comp,
                        summary=f"Experimental {err} loop iteration {d_i}",
                        resolution="Experimental noise",
                        tags=["experimental", err.lower()],
                    ),
                )
            )
        queries.append(
            BenchmarkQuery(
                query_id=qid,
                query_class="multi_session_olap",
                prompt=f"Across >=3 distinct sessions on branch {branch}, which file accumulated the highest count of {err} events?",
                target_event_ids=tuple(target_eids),
                expected_answer=fpath,
                expected_branch=branch,
                expected_file=fpath,
                expected_line=line,
                olap_spec={
                    "op": "hotspot_by_branch_error",
                    "branch": branch,
                    "error_code": err,
                    "min_sessions": 3,
                },
                post_refs=("#150", "#159"),
            )
        )

    # 4 latest-branch-fix provenance queries (older stale fixes + newer ratified fix on target branch)
    latest_specs = [
        ("Q29", "release/v11", "wal_compactor", "storage/wal_compact.rs", 265, "whitemagic-gen3"),
        ("Q30", "main", "sangha_bridge", "bus/whiteboard_relay.py", 148, "sangha-bus"),
        ("Q31", "security/hardening", "kekkai_policy", "sandbox/policy_loader.rs", 92, "mandala-os"),
        ("Q32", "feat/duckdb-ivm", "delta_materializer", "olap/ivm_refresh.py", 184, "mandala-os"),
    ]
    for idx, (qid, branch, comp, fpath, line, repo) in enumerate(latest_specs):
        # Older obsolete attempt on same branch
        events.append(
            EventRow(
                event_id=f"evt_olap_old_{idx}",
                session_id=f"sess_{230 + idx * 3:04d}",
                ts=_ts_at(base_ts, 4000 + idx * 50),
                repo=repo,
                branch=branch,
                file=fpath.replace(".rs", "_legacy.rs").replace(".py", "_legacy.py"),
                line=50,
                kind="fix",
                payload_json=_payload(
                    error_code="E_LEGACY_FIX",
                    component=comp,
                    summary=f"Superseded initial fix for {comp}",
                    resolution="Temporary workaround later replaced",
                    tags=["superseded", comp],
                ),
            )
        )
        # Newer distractor fix on experimental branch
        events.append(
            EventRow(
                event_id=f"evt_olap_exp_{idx}",
                session_id=f"sess_{230 + idx * 3 + 1:04d}",
                ts=_ts_at(base_ts, 4040 + idx * 50),
                repo=repo,
                branch="exp/zero-copy-wal",
                file=f"exp/{comp}_proto.py",
                line=19,
                kind="fix",
                payload_json=_payload(
                    error_code="NONE",
                    component=comp,
                    summary=f"Unmerged prototype fix for {comp}",
                    resolution="Experimental branch only",
                    tags=["prototype", comp],
                ),
            )
        )
        # Authoritative latest fix on target branch
        eid_latest = f"evt_olap_lat_{idx}"
        events.append(
            EventRow(
                event_id=eid_latest,
                session_id=f"sess_{230 + idx * 3 + 2:04d}",
                ts=_ts_at(base_ts, 4030 + idx * 50),
                repo=repo,
                branch=branch,
                file=fpath,
                line=line,
                kind="fix",
                payload_json=_payload(
                    error_code="NONE",
                    component=comp,
                    summary=f"Ratified latest fix for {comp} on {branch}",
                    resolution=f"Canonical patch in {fpath} line {line}",
                    tags=["ratified_fix", comp, branch],
                ),
            )
        )
        queries.append(
            BenchmarkQuery(
                query_id=qid,
                query_class="multi_session_olap",
                prompt=f"On branch {branch} (excluding experimental branches), what is the latest ratified fix event_id, file, and line for component {comp}?",
                target_event_ids=(eid_latest,),
                expected_answer=f"{eid_latest}:{fpath}:{line}",
                expected_branch=branch,
                expected_file=fpath,
                expected_line=line,
                olap_spec={
                    "op": "latest_fix_by_branch_component",
                    "branch": branch,
                    "component": comp,
                },
                post_refs=("#150", "#159"),
            )
        )

    # 4 cross-session regression counts after a cutoff timestamp
    cutoff_ts = _ts_at(base_ts, 5000)
    reg_specs = [
        ("Q33", "whitemagic-gen3", "main", "perf_alert", "E_BM25_TAIL_P99", "search/bm25_shard.rs", 112, "bm25_shard"),
        ("Q34", "mandala-os", "release/v11", "test_failure", "E_CPR_CHAIN_GAP", "cpr/chain_audit.rs", 204, "chain_auditor"),
        ("Q35", "sangha-bus", "main", "perf_alert", "E_BUS_QUEUE_LAG", "bus/dispatch_q.py", 68, "dispatch_queue"),
        ("Q36", "valkyrie-core", "feat/ghrr-binding", "test_failure", "E_UNITARY_DRIFT", "gen4/so4_norm.rs", 147, "so4_normalizer"),
    ]
    for idx, (qid, repo, branch, kind, err, fpath, line, comp) in enumerate(reg_specs):
        # 2 pre-cutoff events (should NOT count)
        for p_i in range(2):
            events.append(
                EventRow(
                    event_id=f"evt_reg_pre_{idx}_{p_i}",
                    session_id=f"sess_{250 + idx * 6 + p_i:04d}",
                    ts=_ts_at(base_ts, 4800 + p_i * 20),
                    repo=repo,
                    branch=branch,
                    file=fpath,
                    line=line,
                    kind=kind,
                    payload_json=_payload(
                        error_code=err,
                        component=comp,
                        summary=f"Pre-cutoff {err} alert",
                        resolution="Pre-cutoff baseline",
                        tags=["pre_cutoff", comp],
                    ),
                )
            )
        # 4 post-cutoff events across 4 distinct sessions
        post_eids: list[str] = []
        for a_i in range(4):
            eid = f"evt_reg_post_{idx}_{a_i}"
            post_eids.append(eid)
            events.append(
                EventRow(
                    event_id=eid,
                    session_id=f"sess_{250 + idx * 6 + 2 + a_i:04d}",
                    ts=_ts_at(base_ts, 5050 + idx * 80 + a_i * 15),
                    repo=repo,
                    branch=branch,
                    file=fpath,
                    line=line + a_i,
                    kind=kind,
                    payload_json=_payload(
                        error_code=err,
                        component=comp,
                        summary=f"Post-cutoff regression {err} in {comp}",
                        resolution="Needs post-cutoff remediation",
                        tags=["regression", comp, repo],
                    ),
                )
            )
        queries.append(
            BenchmarkQuery(
                query_id=qid,
                query_class="multi_session_olap",
                prompt=f"Which {repo} file on branch {branch} experienced >=4 distinct sessions with {kind} ({err}) after {cutoff_ts}?",
                target_event_ids=tuple(post_eids),
                expected_answer=fpath,
                expected_branch=branch,
                expected_file=fpath,
                expected_line=line,
                olap_spec={
                    "op": "post_cutoff_sessions",
                    "repo": repo,
                    "branch": branch,
                    "kind": kind,
                    "error_code": err,
                    "cutoff_ts": cutoff_ts,
                    "min_sessions": 4,
                },
                post_refs=("#150", "#159"),
            )
        )

    # ------------------------------------------------------------------
    # CLASS 4: ambient_advising (12 queries — #145 / #179)
    # Prompt describes an upcoming engineering task WITHOUT naming the error token!
    # ------------------------------------------------------------------
    ambient_specs = [
        (
            "Q37", "whitemagic-gen3", "main", "ingest/lmdb_writer.py", 74,
            "E_SINGLE_WRITER_CONTENTION", "lmdb_batcher",
            "Per-request LMDB write transactions triggered serialized writer lock stalls and fsync latency spikes",
            "Batch mutations through a ring-buffer queue into 500-item MVCC transactions",
            "Write a Python webhook handler that opens a read-write LMDB transaction per incoming HTTP request",
            ["webhook", "HTTP", "LMDB", "read-write transaction", "batch writer", "python handler"],
        ),
        (
            "Q38", "mandala-os", "main", "billing/retry_loop.py", 118,
            "E_THUNDERING_HERD_STORM", "retry_worker",
            "Deterministic power-of-two sleeps synchronized downstream retries into cascading overload waves",
            "Apply full-jitter decorrelated backoff random.uniform(0, min(cap, base * 2**attempt))",
            "Add an exponential retry loop in the billing worker using deterministic 2^attempt second sleeps",
            ["exponential retry", "billing worker", "2^attempt", "sleep loop", "retry backoff"],
        ),
        (
            "Q39", "mandala-os", "release/v11", "olap/tenant_router.py", 52,
            "E_MISSING_TENANT_ISOLATION", "duck_tenant_gw",
            "DuckDB lacks native Postgres-style RLS so shared process queries risked cross-tenant row leakage",
            "Enforce per-tenant isolated database files and app-layer schema scoping",
            "Serve multi-tenant user analytics directly from a shared embedded DuckDB connection pool",
            ["multi-tenant", "user analytics", "shared DuckDB", "connection pool", "tenant isolation"],
        ),
        (
            "Q40", "whitemagic-gen3", "main", "agent/context_packer.py", 203,
            "E_KV_CACHE_BLOAT_THRASH", "prompt_packer",
            "Appending raw tool JSON dumps verbatim invalidated prefix KV-cache and doubled step latency",
            "Keep Turn-0 prefix immutable and attach bounded pointer summaries instead of raw JSON traces",
            "Build an agent tool loop that appends complete raw JSON tool outputs verbatim into the system prompt",
            ["agent tool loop", "raw JSON tool outputs", "system prompt", "KV-cache", "context packer"],
        ),
        (
            "Q41", "sangha-bus", "main", "api/health_hooks.py", 91,
            "E_EVENT_LOOP_STARVATION", "asgi_hooks",
            "Synchronous blocking calls inside async request handlers froze liveness probes and caused container restarts",
            "Offload subprocess work to asyncio.create_subprocess_exec or bounded ThreadPoolExecutor",
            "Run background cleanup inside an async FastAPI route handler via blocking subprocess.run",
            ["async FastAPI", "route handler", "blocking subprocess.run", "background cleanup", "ASGI"],
        ),
        (
            "Q42", "mandala-os", "security/hardening", "plugins/manifest_io.py", 39,
            "E_UNSAFE_YAML_DESER", "manifest_parser",
            "Default YAML object constructors enabled arbitrary code instantiation from untrusted plugin descriptors",
            "Enforce yaml.safe_load followed by strict JSON Schema validation",
            "Write a YAML config loader for external plugin manifests using yaml.load with default Loader",
            ["YAML config loader", "plugin manifests", "yaml.load", "default Loader", "untrusted config"],
        ),
        (
            "Q43", "whitemagic-gen3", "main", "state/checkpoint_io.py", 67,
            "E_PARTIAL_CHECKPOINT_CORRUPT", "checkpoint_writer",
            "In-place truncate-and-write corrupted persistent checkpoints whenever SIGKILL hit mid-flush",
            "Write to state.json.tmp, call os.fsync, and atomically swap via os.replace",
            "Persist agent checkpoint state by opening state.json with mode='w' and streaming JSON directly",
            ["agent checkpoint", "state.json", "mode='w'", "persist state", "streaming JSON"],
        ),
        (
            "Q44", "sangha-bus", "main", "vcs/watcher_daemon.py", 112,
            "E_INDEX_LOCK_COLLISION", "git_monitor",
            "Background git status polls raced with live commits and threw fatal index.lock errors",
            "Use isolated GIT_INDEX_FILE temp index or read-only inotify debouncing",
            "Attach a periodic background git status poller directly onto an active developer working tree",
            ["git status poller", "working tree", "background daemon", "git index", "file watcher"],
        ),
        (
            "Q45", "mandala-os", "main", "auth/perm_cache.py", 84,
            "E_ACL_STALE_REVOCATION", "acl_cache",
            "Keying permission memoization solely on user_id kept revoked branch/tenant access active",
            "Include (user_id, tenant_id, acl_epoch) in cache key with <=30s TTL invalidation",
            "Cache authenticated user permissions in an in-process LRU dict keyed only by user_id",
            ["authenticated user permissions", "LRU dict", "keyed only by user_id", "permission cache"],
        ),
        (
            "Q46", "whitemagic-gen3", "main", "mcp/stdio_transport.py", 45,
            "E_MCP_STDIO_CORRUPT", "mcp_sidecar",
            "Diagnostic prints on stdout corrupted newline-delimited JSON-RPC protocol framing",
            "Route all diagnostic logs strictly to stderr or an out-of-band log file",
            "Expose an MCP stdio sidecar server that prints startup diagnostics to stdout alongside JSON frames",
            ["MCP stdio sidecar", "prints startup diagnostics", "stdout", "JSON frames", "JSON-RPC"],
        ),
        (
            "Q47", "whitemagic-gen3", "main", "dream/commit_gate.rs", 156,
            "E_DREAM_SEDIMENT_DRIFT", "dream_regulator",
            "Un-gated consolidation injected noisy speculative links and dropped wake recall below baseline",
            "Enforce tau_commit >= 0.85 and benchmark against ShamDreaming negative control",
            "Run continuous dream consolidation without an acceptance utility gate or sham control check",
            ["continuous dream consolidation", "without acceptance gate", "sham control", "memory dreaming"],
        ),
        (
            "Q48", "whitemagic-gen3", "main", "store/transcript_q.py", 129,
            "E_FULL_SCAN_LATENCY_SPIKE", "transcript_query",
            "Leading-wildcard LIKE queries over unindexed JSON blobs forced O(N) table scans across sessions",
            "Materialize typed DuckDB columns, index keywords with FTS5, and retrieve compact pointers",
            "Store 10MB session transcripts in SQLite TEXT blobs and search them via leading-wildcard LIKE",
            ["session transcripts", "SQLite TEXT blobs", "leading-wildcard LIKE", "transcript search"],
        ),
    ]

    for idx, (qid, repo, branch, fpath, line, err, comp, summ, res, prompt, triggers) in enumerate(ambient_specs):
        # 3 recurring failure/fix cluster events per anti-pattern across 3 distinct sessions
        cluster_eids: list[str] = []
        prov_rows: list[dict[str, Any]] = []
        for c_i in range(3):
            eid = f"evt_amb_{idx:02d}_{c_i}"
            sid = f"sess_{280 + idx * 3 + c_i:04d}"
            cluster_eids.append(eid)
            ln = line + c_i * 2
            prov_rows.append({"event_id": eid, "file": fpath, "line": ln, "branch": branch})
            events.append(
                EventRow(
                    event_id=eid,
                    session_id=sid,
                    ts=_ts_at(base_ts, 6000 + idx * 60 + c_i * 15),
                    repo=repo,
                    branch=branch,
                    file=fpath,
                    line=ln,
                    kind="fix" if c_i == 2 else "error",
                    payload_json=_payload(
                        error_code=err,
                        component=comp,
                        summary=summ,
                        resolution=res,
                        tags=["anti_pattern", comp, err.lower()],
                    ),
                )
            )
        queries.append(
            BenchmarkQuery(
                query_id=qid,
                query_class="ambient_advising",
                prompt=prompt,
                target_event_ids=tuple(cluster_eids),
                expected_answer=res,
                expected_branch=branch,
                expected_file=fpath,
                expected_line=line,
                post_refs=("#145", "#179"),
            )
        )
        crystals.append(
            DreamCrystal(
                crystal_id=f"crys_amb_{qid.lower()}",
                cluster_kind="anti_pattern",
                title=f"Ambient Anti-Pattern Crystal: {err}",
                task_triggers=tuple(triggers + [prompt]),
                causal_diagnosis=f"Recurring failure cluster ({', '.join(cluster_eids)}) in {fpath}:{line} ({branch}): {summ}",
                actionable_rule=res,
                synthetic_practice_task=f"Practice drill for {err}: test {comp} under load and assert {res}",
                source_event_ids=tuple(cluster_eids),
                provenance=tuple(prov_rows),
                weak_summary=f"Be careful with {comp} configuration to avoid runtime issues.",
            )
        )

    return events, queries, crystals


def generate_dataset(scale: int, seed: int | None = SEED) -> tuple[list[EventRow], list[BenchmarkQuery], list[DreamCrystal]]:
    """Generate deterministic event log of exact `scale` rows across >=240 sessions."""
    effective_seed = SEED if seed is None else int(seed)
    if scale < 200:
        raise ValueError(f"Scale must be >= 200 to embed all signal rows, got {scale}")
    signal_events, queries, crystals = build_signal_spec()
    rng = random.Random(effective_seed + scale)
    base_ts = datetime(2026, 10, 1, 0, 0, 0, tzinfo=timezone.utc)

    # Ensure >= 240 distinct sessions at 1K, scaling cleanly up to 800 at 50K
    num_sessions = 240 if scale <= 1000 else (400 if scale <= 10000 else 800)
    noise_needed = scale - len(signal_events)

    # Domain vocabulary for realistic noise events (shared words so naive lexical search has distractors)
    noise_templates = [
        ("log", "NONE", "Routine HTTP webhook heartbeat flushed cleanly; zero alerts"),
        ("log", "NONE", "Periodic DuckDB analytics snapshot completed within budget"),
        ("log", "NONE", "Scheduled async FastAPI metrics export emitted to stdout"),
        ("log", "NONE", "Read-only LMDB snapshot verified; reader slots nominal"),
        ("log", "NONE", "Developer working tree git status clean; checkpoint synced"),
        ("log", "NONE", "Plugin YAML loader parsed valid schema during startup"),
        ("log", "NONE", "SQLite TEXT blob vacuum skipped; transcript cache warm"),
        ("log", "NONE", "Billing retry worker processed queue batch with zero errors"),
        ("log", "NONE", "Socket overflow guard heartbeat nominal on staging cluster"),
        ("log", "NONE", "User permissions LRU dict hit ratio 98.4% on auth proxy"),
        ("refactor", "NONE", "Refactored helper signature and updated unit test fixtures"),
        ("decision", "NONE", "Retained existing threadpool bounds for background compaction"),
    ]

    noise_events: list[EventRow] = []
    for i in range(noise_needed):
        sess_idx = i % num_sessions
        sid = f"sess_bg_{sess_idx:04d}"
        repo = REPOS[i % len(REPOS)]
        branch = BRANCHES[(i // 3) % len(BRANCHES)]
        comp, fpath = NOISE_COMPONENTS[i % len(NOISE_COMPONENTS)]
        kind, err, msg = noise_templates[i % len(noise_templates)]
        line = 10 + (i % 450)
        eid = f"evt_bg_{scale}_{i:06d}"
        noise_events.append(
            EventRow(
                event_id=eid,
                session_id=sid,
                ts=_ts_at(base_ts, i % 40000),
                repo=repo,
                branch=branch,
                file=fpath,
                line=line,
                kind=kind,
                payload_json=_payload(
                    error_code=err,
                    component=comp,
                    summary=f"{msg} (trace={eid})",
                    resolution="nominal",
                    tags=["routine", repo, comp],
                    metrics={"latency_ms": round(rng.uniform(1.0, 25.0), 2)},
                ),
            )
        )

    # Interleave deterministically so signal events sit at early, middle, and late positions
    all_events = list(noise_events)
    step = max(1, len(all_events) // (len(signal_events) + 1))
    for idx, sev in enumerate(signal_events):
        pos = min(len(all_events), (idx + 1) * step)
        all_events.insert(pos, sev)

    assert len(all_events) == scale
    return all_events, queries, crystals


def save_crystal_fixture(path: Path, crystals: list[DreamCrystal]) -> str:
    """Cache deterministic frontier-dream crystal fixture with SHA-256 provenance."""
    payload = {
        "schema_version": "1.0.0",
        "synthesis_mode": "deterministic_offline_frontier_fixture",
        "policy_note": "Zero Rationalist/EA/Corrigibility rhetoric; Zero Claude models",
        "crystal_count": len(crystals),
        "crystals": [c.to_dict() for c in crystals],
    }
    raw = json.dumps(payload, indent=2, sort_keys=True)
    digest = hashlib.sha256(raw.encode("utf-8")).hexdigest()
    payload["fixture_sha256"] = digest
    path.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return digest


def corpus_sha256(events: list[EventRow]) -> str:
    h = hashlib.sha256()
    for ev in events:
        h.update(f"{ev.event_id}|{ev.session_id}|{ev.branch}|{ev.file}:{ev.line}|{ev.payload_json}\n".encode("utf-8"))
    return h.hexdigest()


if __name__ == "__main__":
    ev1k, qs, crys = generate_dataset(1000)
    sessions = {e.session_id for e in ev1k}
    print(f"1K rows={len(ev1k)} sessions={len(sessions)} queries={len(qs)} crystals={len(crys)}")
    out = Path(__file__).resolve().parent / "dream_crystals_fixture.json"
    sha = save_crystal_fixture(out, crys)
    print(f"Saved fixture sha256={sha}")
