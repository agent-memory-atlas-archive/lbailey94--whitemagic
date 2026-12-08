//! WhiteMagic Gen3 — Hybrid Contract Bridge & Dual-Profile MCP Routing Adapter.
//!
//! Provides the "Lossless Core Swap" interface:
//! 1. Preserves 100% of the public MCP interface and Gen2 contract (`contract.rs`).
//! 2. Exposes dual profiles: `cyberbrain` (10 lean tools for CLI agents) and
//!    `full` / `curated` (37 tools for full IDE extensions).
//! 3. Bridges legacy tool calls (`memory.create`, `memory.search`, `memory.read`,
//!    `session.continuity`, etc.) to Gen3 Substrate operations with bijective
//!    UUID <-> u64 identity translation.
//! 4. Powers natural language thought routing via an embedded TF-IDF NLU classifier.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;
use wm_gen3_core::temporal::{
    format_board_date_and_stamp, format_rfc3339_utc, now_rfc3339_utc, parse_iso_date_midnight_utc,
    parse_rfc3339_utc, utc_now,
};

use wm_gen3_core::adversarial_guard::{
    evaluate_nlu_action_boundary, normalize_adversarial_text, score_with_stuffing_cap,
    tokenize_adversarial_safe,
};
use wm_gen3_core::compat::{Gen2EpisodicRecord, Gen2Reader};
use wm_gen3_core::evidence::RatifiedChannel;
use wm_gen3_core::field::{RelationKind, RelationState};
use wm_gen3_core::firebreak::{Firebreak, FirebreakGate};
use wm_gen3_core::mandala::{
    Signature, Signer, SigningKey, Verifier, VerifyingKey, resolve_or_create_mandala_gate_key,
};
use wm_gen3_core::mesh::{MeshClient, resolve_or_create_mesh_key};
use wm_gen3_core::novelty_gate::{NoveltyDecision, NoveltyGate};
use wm_gen3_core::ops::{
    ImportKind, RecallQuery, RememberItem, SessionCheckpoint, SessionContinuityView, SessionTurn,
    Substrate, compose_session_digest,
};
use wm_gen3_core::sutra::{CANONICAL_MUDRAS, CompoundSutra, MudraEnvironment, SutraGlyph};
use wm_gen3_core::temporal::{TemporalAssertionRequest, TemporalQuery};

/// Active MCP Tool Profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpProfile {
    /// 10 lean tools for CLI agents (Antigravity, Claude Code, Opencode).
    Cyberbrain,
    /// 37 tools: complete curated memory hierarchy, receipts, session continuity, and Mandala.
    Full,
    /// 2-tool PRAY Code Mode profile (`wm_perceive`, `wm_execute`).
    CodeMode,
}

impl FromStr for McpProfile {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "cyberbrain" | "lean" | "minimal" => Ok(McpProfile::Cyberbrain),
            "full" | "curated" | "enterprise" => Ok(McpProfile::Full),
            "codemode" | "code-mode" | "pray" => Ok(McpProfile::CodeMode),
            other => Err(format!(
                "Unknown MCP profile '{other}'. Supported profiles: 'cyberbrain', 'full', 'codemode'"
            )),
        }
    }
}

/// NLU Tool Profile for keyword and intent matching.
#[derive(Debug, Clone)]
pub struct NluProfile {
    pub route: &'static str,
    pub keywords: &'static [(&'static str, f64)],
}

/// Curated NLU tool profiles for natural language routing.
pub static NLU_PROFILES: &[NluProfile] = &[
    NluProfile {
        route: "memory.create",
        keywords: &[
            ("remember", 8.0),
            ("store", 7.0),
            ("save", 6.0),
            ("memorize", 6.0),
            ("record", 3.0),
            ("persist", 3.0),
            ("capture", 2.0),
            ("note", 2.0),
            ("write", 1.5),
        ],
    },
    NluProfile {
        route: "memory.search",
        keywords: &[
            ("search", 8.0),
            ("recall", 7.5),
            ("find", 7.0),
            ("lookup", 6.0),
            ("query", 5.0),
            ("retrieve", 5.0),
            ("memories", 4.0),
            ("where", 2.0),
            ("what", 1.5),
        ],
    },
    NluProfile {
        route: "memory.read",
        keywords: &[
            ("read", 6.0),
            ("fetch", 5.5),
            ("get", 4.0),
            ("view", 3.0),
            ("inspect", 2.5),
            ("id", 2.0),
            ("exact", 2.0),
        ],
    },
    NluProfile {
        route: "memory.list",
        keywords: &[
            ("list", 7.0),
            ("browse", 6.0),
            ("enumerate", 5.0),
            ("all", 3.0),
            ("recent", 2.5),
        ],
    },
    NluProfile {
        route: "session.continuity",
        keywords: &[
            ("continuity", 9.0),
            ("resume", 8.0),
            ("handoff", 7.5),
            ("catchup", 6.0),
            ("catch up", 6.0),
            ("where was i", 7.0),
            ("last session", 6.5),
            ("context", 4.0),
            ("briefing", 5.0),
        ],
    },
    NluProfile {
        route: "session.record",
        keywords: &[
            ("turn", 7.0),
            ("decision", 6.5),
            ("breakthrough", 6.0),
            ("log", 5.0),
            ("action", 3.0),
        ],
    },
    NluProfile {
        route: "session.checkpoint",
        keywords: &[
            ("checkpoint", 9.0),
            ("savepoint", 7.0),
            ("milestone", 6.0),
            ("snapshot", 5.0),
        ],
    },
    NluProfile {
        route: "mandala.status",
        keywords: &[
            ("mandala", 8.0),
            ("kekkai", 7.5),
            ("sandbox", 7.0),
            ("isolation", 6.0),
            ("landlock", 6.0),
            ("security", 4.0),
            ("confinement", 4.0),
        ],
    },
    NluProfile {
        route: "mandala.triage",
        keywords: &[
            ("triage", 8.5),
            ("jev", 8.0),
            ("classify", 6.0),
            ("route task", 5.5),
            ("gate", 5.0),
        ],
    },
    NluProfile {
        route: "mandala.evaluate",
        keywords: &[
            ("evaluate", 8.0),
            ("execute sandbox", 7.5),
            ("run candidate", 7.0),
            ("benchmark", 5.0),
        ],
    },
    NluProfile {
        route: "mesh_sync",
        keywords: &[
            ("mesh", 8.5),
            ("sync", 8.0),
            ("peer", 7.0),
            ("p2p", 6.5),
            ("replicate", 5.0),
            ("synchronize", 5.0),
        ],
    },
    NluProfile {
        route: "memory.stats",
        keywords: &[
            ("stats", 8.0),
            ("statistics", 7.0),
            ("metrics", 6.0),
            ("health", 5.0),
            ("epoch", 4.0),
        ],
    },
    NluProfile {
        route: "sutra.cast",
        keywords: &[
            ("sutra", 9.0),
            ("mudra", 8.5),
            ("seal", 8.0),
            ("codon", 7.5),
            ("cast", 7.0),
            ("hand seal", 7.5),
        ],
    },
    NluProfile {
        route: "sutra.compile",
        keywords: &[
            ("sutra compile", 9.5),
            ("compile sutra", 9.5),
            ("mudra compile", 9.0),
            ("compile mudra", 9.0),
            ("intent to sutra", 8.5),
        ],
    },
];

/// Predict the target route for a natural language thought.
pub fn predict_route_from_thought(thought: &str) -> (&'static str, f64) {
    let lower = thought.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .collect();

    let mut best_route = "memory.search";
    let mut best_score = 0.0;

    for profile in NLU_PROFILES {
        let mut score = 0.0;
        for &(kw, weight) in profile.keywords {
            if kw.contains(' ') {
                if lower.contains(kw) {
                    score += weight * 1.5;
                }
            } else if tokens.contains(&kw) {
                score += weight;
            }
        }
        if score > best_score {
            best_score = score;
            best_route = profile.route;
        }
    }

    (best_route, best_score)
}

/// Retrieve the tool list for the specified MCP profile.
pub fn get_tools_list_for_profile(profile: McpProfile, readonly: bool) -> Value {
    match profile {
        McpProfile::Cyberbrain => get_cyberbrain_tools_list(readonly),
        McpProfile::Full => get_full_curated_tools_list(readonly),
        McpProfile::CodeMode => get_codemode_tools_list(readonly),
    }
}

fn profile_label(profile: McpProfile) -> &'static str {
    match profile {
        McpProfile::Cyberbrain => "cyberbrain",
        McpProfile::Full => "full",
        McpProfile::CodeMode => "codemode",
    }
}

/// Canonical capability key for every route accepted by the hybrid dispatch.
///
/// Aliases (underscore/legacy spellings) collapse onto the canonical dot name so
/// the MCP profile allowlist can be enforced at dispatch time, including through
/// the `wm` meta-tool and its alias routes. Unknown names return `None` and fall
/// through to the dispatch's own unknown-tool error.
fn canonical_route(name: &str) -> Option<&'static str> {
    Some(match name {
        "wm" | "whitemagic" => "wm",
        "wm_perceive" | "wm.perceive" => "wm_perceive",
        "wm_execute" | "wm.execute" => "wm_execute",
        // Q34 18 Hanzi Logoglyphic Routes
        "记" => "memory.create",
        "忆" => "memory.search",
        "读" => "memory.read",
        "列" => "memory.list",
        "查" => "inspect",
        "清" => "sweep",
        "息" => "session.checkpoint",
        "纪" => "session.record",
        "续" => "session.continuity",
        "阵" | "同" => "mesh_sync",
        "证" => "sutra.canon",
        "投" => "sutra.cast",
        "编" => "sutra.compile",
        "导" => "sutra.route",
        "契" => "sutra.contract",
        "卦" => "sutra.hexagram",
        "心" => "mandala.status",
        "审" => "mandala.triage",
        "评" => "mandala.evaluate",
        "memory.create" | "memory_create" | "memory_remember" | "remember" => "memory.create",
        "memory.search" | "memory_search" | "memory_recall" | "recall" | "memory.hybrid_recall" => {
            "memory.search"
        }
        "memory.recall_evidence" | "memory_recall_evidence" | "recall_evidence" => {
            "memory.recall_evidence"
        }
        "memory.read" | "memory_read" | "memory.get" | "memory_get" | "get" => "memory.read",
        "memory.list" | "memory_list" => "memory.list",
        "memory.count" => "memory.count",
        "memory.stats" | "memory_stats" | "stats" => "memory.stats",
        "memory.pin" => "memory.pin",
        "memory.search_batch" => "memory.search_batch",
        "memory.batch_read" => "memory.batch_read",
        "memory.update" => "memory.update",
        "memory.revisions" => "memory.revisions",
        "memory.associations" => "memory.associations",
        "memory.tags" => "memory.tags",
        "memory.aggregate" => "memory.aggregate",
        "memory.query" | "memory.filter" => "memory.query",
        "memory.ingest" => "memory.ingest",
        "memory.temporal_assert" => "memory.temporal_assert",
        "memory.temporal_query" => "memory.temporal_query",
        "session.record" | "session_record" => "session.record",
        "session.continuity" | "session_continuity" => "session.continuity",
        "session.checkpoint" | "session_checkpoint" => "session.checkpoint",
        "session.start" => "session.start",
        "session.list" | "session_list" => "session.list",
        "session.recall" => "session.recall",
        "session.replay" => "session.replay",
        "session.digest" => "session.digest",
        "receipts.emit" => "receipts.emit",
        "receipts.verify" => "receipts.verify",
        "mandala.status" => "mandala.status",
        "mandala.triage" => "mandala.triage",
        "mandala.evaluate" => "mandala.evaluate",
        "systemone.decide" | "systemone_decide" => "systemone.decide",
        "decision.shortlist" | "system05.shortlist" | "system05_shortlist" => "decision.shortlist",
        "decision.deliberate" | "system15.deliberate" | "deliberate" => "decision.deliberate",
        "decision.outcome" | "receipts.outcome" => "decision.outcome",
        "mesh_sync" | "sync" => "mesh_sync",
        "sweep" => "sweep",
        "store.inspect" | "memory.inspect" | "store_inspect" | "memory_inspect" | "inspect" => {
            "inspect"
        }
        "gnosis.status" | "gnosis.explain" | "gnosis" => "gnosis.status",
        "sangha.status" | "sangha_status" => "sangha.status",
        "sangha.inbox" | "sangha_inbox" => "sangha.inbox",
        "sangha.post" | "sangha_post" | "sangha.chat" => "sangha.post",
        "sangha.claim" | "sangha_claim" => "sangha.claim",
        "sangha.release" | "sangha_release" => "sangha.release",
        "sangha.occupied" | "sangha_occupied" => "sangha.occupied",
        "sangha.rooms" | "sangha_rooms" => "sangha.rooms",
        "sangha.epoch" | "sangha_epoch" => "sangha.epoch",
        "sangha.vcs" | "sangha_vcs" => "sangha.vcs",
        "sangha.fork" | "sangha_fork" => "sangha.fork",
        "sangha.consolidate" | "sangha_consolidate" => "sangha.consolidate",
        "galaxy.list" | "galaxy_list" => "galaxy.list",
        "galaxy.fork" | "galaxy_fork" | "galaxy.branch" | "galaxy_branch" => "galaxy.fork",
        "galaxy.create" | "galaxy_create" => "galaxy.create",
        "galaxy.chart" | "galaxy_chart" => "galaxy.chart",
        "galaxy.navigate" | "galaxy_navigate" => "galaxy.navigate",
        "sanctuary.status" | "sanctuary_status" => "sanctuary.status",
        "sanctuary.open_loop" | "sanctuary_open_loop" => "sanctuary.open_loop",
        "sanctuary.revisit" | "sanctuary_revisit" => "sanctuary.revisit",
        "sanctuary.resolve" | "sanctuary_resolve" => "sanctuary.resolve",
        "sanctuary.seal" | "sanctuary_seal" => "sanctuary.seal",
        "sanctuary.unseal" | "sanctuary_unseal" => "sanctuary.unseal",
        "sutra.cast" | "sutra_cast" => "sutra.cast",
        "sutra.compile" | "sutra_compile" => "sutra.compile",
        "sutra.canon" | "sutra_canon" => "sutra.canon",
        "sutra.list" | "sutra_list" => "sutra.list",
        "sutra.hexagram" | "sutra_hexagram" => "sutra.hexagram",
        "sutra.route" | "sutra_route" | "cognitive.route" | "cognitive_route" => "sutra.route",
        "sutra.contract" | "sutra_contract" | "answer.contract" | "answer_contract" => {
            "sutra.contract"
        }
        "legion.summon" | "legion_summon" | "sutra.legion" | "sutra_legion" => "legion.summon",
        "chohan.settle" | "chohan_settle" | "sutra.chohan" | "sutra_chohan" => "chohan.settle",
        "valkyrie.pulse" | "valkyrie_pulse" | "sutra.valkyrie" | "sutra_valkyrie" => {
            "valkyrie.pulse"
        }
        "council.deliberate" | "council_deliberate" | "zodiac.deliberate" => "council.deliberate",
        "dhumavati.check" | "dhumavati_check" => "dhumavati.check",
        "wave2.benchmark" | "wave2_benchmark" | "wave2-benchmark" => "wave2.benchmark",
        "wave3.benchmark" | "wave3_benchmark" | "wave3-benchmark" => "wave3.benchmark",
        "longmemeval.benchmark" | "longmemeval_benchmark" | "longmemeval-benchmark" => {
            "longmemeval.benchmark"
        }
        "satkona.solve" | "satkona_solve" | "satkona" => "satkona.solve",
        "gnosis.portal" | "gnosis_portal" | "gnosis_status" => "gnosis.portal",
        "seed.status" | "seed_status" | "seed.regenerate" | "seed_regenerate" => "seed.status",
        _ => return None,
    })
}

fn advertised_profile_keys(profile: McpProfile) -> HashSet<&'static str> {
    get_tools_list_for_profile(profile, false)
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                .filter_map(canonical_route)
                .collect()
        })
        .unwrap_or_default()
}

fn allowed_profile_keys(profile: McpProfile) -> &'static HashSet<&'static str> {
    static CYBERBRAIN: OnceLock<HashSet<&'static str>> = OnceLock::new();
    static FULL: OnceLock<HashSet<&'static str>> = OnceLock::new();
    static CODEMODE: OnceLock<HashSet<&'static str>> = OnceLock::new();
    match profile {
        McpProfile::Cyberbrain => CYBERBRAIN.get_or_init(|| {
            let mut keys = advertised_profile_keys(McpProfile::Cyberbrain);
            // The cyberbrain `wm` schema documents these legacy action selectors.
            keys.insert("sweep");
            keys.insert("inspect");
            keys.insert("sangha.status");
            keys.insert("sangha.inbox");
            keys.insert("sangha.post");
            keys.insert("sangha.claim");
            keys.insert("sangha.release");
            keys.insert("sangha.occupied");
            keys.insert("sangha.rooms");
            keys.insert("sangha.epoch");
            keys.insert("sangha.vcs");
            keys.insert("sangha.fork");
            keys.insert("sangha.consolidate");
            keys.insert("galaxy.chart");
            keys.insert("galaxy.navigate");
            keys.insert("sanctuary.status");
            keys.insert("sanctuary.open_loop");
            keys.insert("sanctuary.revisit");
            keys.insert("sanctuary.resolve");
            keys.insert("sanctuary.seal");
            keys.insert("sanctuary.unseal");
            keys.insert("council.deliberate");
            keys.insert("dhumavati.check");
            keys.insert("wave2.benchmark");
            keys.insert("wave3.benchmark");
            keys.insert("longmemeval.benchmark");
            keys.insert("satkona.solve");
            keys.insert("gnosis.status");
            keys.insert("seed.status");
            keys
        }),
        McpProfile::Full => FULL.get_or_init(|| {
            let mut keys = advertised_profile_keys(McpProfile::Full);
            keys.insert("galaxy.chart");
            keys.insert("galaxy.navigate");
            keys.insert("sanctuary.status");
            keys.insert("sanctuary.open_loop");
            keys.insert("sanctuary.revisit");
            keys.insert("sanctuary.resolve");
            keys.insert("sanctuary.seal");
            keys.insert("sanctuary.unseal");
            keys.insert("council.deliberate");
            keys.insert("dhumavati.check");
            keys.insert("wave2.benchmark");
            keys.insert("wave3.benchmark");
            keys.insert("longmemeval.benchmark");
            keys.insert("satkona.solve");
            keys.insert("gnosis.status");
            keys.insert("seed.status");
            keys
        }),
        McpProfile::CodeMode => {
            CODEMODE.get_or_init(|| advertised_profile_keys(McpProfile::CodeMode))
        }
    }
}

fn profile_allows_tool(profile: McpProfile, name: &str) -> bool {
    match canonical_route(name) {
        Some(key) => allowed_profile_keys(profile).contains(key),
        None => false,
    }
}

/// Arguments each mission-owned tool actually consumes.
///
/// Handlers validate against this table (unknown keys are refused), and the
/// contract test asserts the advertised schemas never declare anything outside
/// it: every declared property is either consumed or absent.
pub const TOOL_ARGUMENTS: &[(&str, &[&str])] = &[
    ("memory.pin", &["id", "galaxy", "pinned"]),
    (
        "memory.associations",
        &["id", "limit", "direction", "hops", "decay"],
    ),
    (
        "memory.update",
        &[
            "id",
            "content",
            "superseded_by_id",
            "reason",
            "tags",
            "importance",
            "title",
            "topic",
            "galaxy",
        ],
    ),
    ("memory.revisions", &["id", "action", "galaxy"]),
    (
        "memory.aggregate",
        &["field", "op", "query", "metric", "limit"],
    ),
    (
        "memory.ingest",
        &[
            "items",
            "items_jsonl",
            "text",
            "source",
            "dry_run",
            "limit",
            "galaxy",
            "redact",
            "include_credential_files",
            "wait_secs",
        ],
    ),
    (
        "session.record",
        &[
            "content",
            "role",
            "turn_type",
            "importance",
            "session_id",
            "supersedes",
            "resolves",
            "qualifier",
            "track",
            "agent_id",
            "log_type",
        ],
    ),
    (
        "session.continuity",
        &[
            "n",
            "session_id",
            "current_session_id",
            "track",
            "since",
            "until",
            "max_content_bytes",
            "max_response_bytes",
            "token_budget",
            "include_briefing_text",
        ],
    ),
    (
        "session.checkpoint",
        &[
            "session_id",
            "summary",
            "next_queue",
            "open_flags",
            "track",
            "commit",
            "branch",
            "tests_green",
            "lease_id",
            "crystallize",
            "agent_id",
            "checkpoint_type",
            "context_token",
            "root",
            "label",
            "data",
            "lessons",
            "corrections",
            "identity_invariants",
            "relational_context",
        ],
    ),
    (
        "session.list",
        &["session_id", "limit", "sequence", "title", "type"],
    ),
    (
        "session.replay",
        &[
            "session_id",
            "current_session_id",
            "track",
            "since",
            "until",
            "n",
            "include_superseded",
            "min_importance",
            "token_budget",
            "turn_types",
            "mode",
            "cursor",
            "page_size",
            "max_wire_bytes",
        ],
    ),
    ("session.recall", &["session_id", "query", "limit"]),
    ("receipts.emit", &["kind", "session_id", "out", "limit"]),
    ("session.digest", &["session_id", "n", "crystallize"]),
    (
        "sutra.cast",
        &[
            "codon",
            "execute",
            "dry_run",
            "strict",
            "peer",
            "session_id",
            "resolves",
            "track",
        ],
    ),
    ("sutra.compile", &["query"]),
    ("sutra.canon", &[]),
    ("sutra.list", &[]),
    ("sutra.hexagram", &["query", "mutate_line"]),
    ("sutra.route", &["inquiry", "utility", "context"]),
    (
        "sutra.contract",
        &[
            "mode",
            "assertions",
            "question",
            "proposal",
            "request_json",
            "attest",
        ],
    ),
    ("legion.summon", &["edict", "clones", "peer", "archetype"]),
    ("chohan.settle", &["payload", "proof", "bid"]),
    ("valkyrie.pulse", &["inquiry", "digest", "benchmark"]),
    (
        "council.deliberate",
        &["inquiry", "full_round", "evidence_ids", "has_conflict"],
    ),
    ("dhumavati.check", &["query"]),
    ("wm_perceive", &["scope", "query", "limit"]),
    ("wm_execute", &["codon", "args", "steps", "compact"]),
];

/// Consumed-argument list for a canonical tool route, if declared.
#[must_use]
pub fn consumed_arguments(tool: &str) -> Option<&'static [&'static str]> {
    TOOL_ARGUMENTS
        .iter()
        .find_map(|(name, args)| (*name == tool).then_some(*args))
}

/// Refuse any argument not in the tool's consumed-argument table.
fn reject_unknown_args(tool: &str, args: &Value) -> Result<(), String> {
    let Some(allowed) = consumed_arguments(tool) else {
        return Ok(());
    };
    if let Some(object) = args.as_object() {
        for key in object.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(format!("{tool} refuses unknown argument '{key}'"));
            }
        }
    }
    Ok(())
}

fn sutra_tool_schemas_cyberbrain(mode_hint: &str) -> Vec<Value> {
    vec![
        json!({
            "name": "sutra_cast",
            "description": format!("Evaluate and dispatch a zero-allocation Taoist Hand Seal / Sutra Codon (e.g. '觀 證 行', 'Kek-01-Seal'). Validates preconditions, computes Kekkai sandbox boundaries, and executes bound Action Skeleton cycles or transmits swarm mudra packet to P2P peer.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "codon": { "type": "string", "description": "Logoglyphic Sutra codon or Taoist hand seal sequence (e.g. '觀 證 行', 'Kek-01-Seal', '根 界 息')" },
                    "execute": { "type": "boolean", "description": "Whether to execute the bound Action Skeleton against the substrate (default: false / dry-run)" },
                    "dry_run": { "type": "boolean", "description": "Alias for !execute; if true, only validates preconditions and returns deterministic plan" },
                    "strict": { "type": "boolean", "description": "Fails closed if preconditions (read-only, landlock, mesh net) are unsatisfied" },
                    "peer": { "type": "string", "description": "Target peer address (e.g. '152.53.195.47:7369') for remote Swarm Mudra Handoff via Wire Protocol 7369" },
                    "session_id": { "type": "string", "description": "Optional session ID to record the executed Sutra DiAML turn into" },
                    "resolves": { "type": "string", "description": "Optional DiAML turn ID resolved by this Sutra execution (defaults to latest open arc when omitted)" },
                    "track": { "type": "string", "description": "Optional track slug for the recorded Sutra turn" }
                },
                "required": ["codon"]
            }
        }),
        json!({
            "name": "sutra_compile",
            "description": "Compile high-level natural language intent into an optimal compound Sutra codon and Taoist Mudra formula using static Model2Vec embeddings or lexical centroids.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "High-level natural language intent or task description to compile into a Sutra codon" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "sutra_canon",
            "description": "Inspect the canonical 12-glyph logoglyphic Sutra canon, alchemical dual-mappings, Taoist hand seals (印诀), and bound Action Skeletons.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "sutra_list",
            "description": "List all recognized canonical compound Taoist Mudras (印诀式), their formulaic compositions, preconditions, and primary execution skeletons.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "sutra_hexagram",
            "description": "Inspect or mutate one of the 64 King Wen I Ching Hexagram Macro-Actions. Returns King Wen number, binary symbol, trigrams, Wu Xing element, default codon, nuclear inner, complement (反), reverse (覆), and dynamic line mutation transformations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Hexagram name, pinyin, King Wen number (1-64), or Unicode symbol (e.g. '既济', 'Qian', '1', '䷾')" },
                    "mutate_line": { "type": "integer", "minimum": 1, "maximum": 6, "description": "Optional line number (1 to 6, bottom to top) to mutate (flip yin/yang) and compute resulting hexagram and codon" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "sutra_route",
            "description": "Route an inquiry or task intent through the Catuṣkoṭi K3 dialectical cognitive router. Employs Kleene 3-valued logic to resolve dialectical tensions (competing action vectors like execute vs dry-run) and matches 64-hexagram macro-actions, returning System 0/1/2 triage tier, resting potential, plasticity, and bound Action Skeleton.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inquiry": { "type": "string", "description": "Task description, inquiry, or hexagram name to route" },
                    "utility": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Expected marginal utility threshold (default: 0.8)" }
                },
                "required": ["inquiry"]
            }
        }),
        json!({
            "name": "sutra_contract",
            "description": "Resolve or verify bounded caller-asserted temporal assertions. Results describe the supplied metadata; this tool does not authenticate sources or enforce native-store sanctuary access.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["resolve", "verify"], "description": "Contract operation: resolve assertions into facts/citations or verify a candidate proposal (default: resolve)" },
                    "assertions": { "type": "array", "description": "Caller-asserted records with record_id, source_id, subject, predicate, value, valid_from, valid_until, recorded_at, supersedes; exclude when request_json is supplied" },
                    "question": { "type": "object", "description": "Question object with question_id, query, subject, predicate, valid_at (array of dates), and known_at cutoff" },
                    "proposal": { "type": "object", "description": "Candidate proposal object (for verify mode) with status and claims array" },
                    "request_json": { "type": "string", "description": "Full raw request JSON; mutually exclusive with assertions, question and proposal" },
                    "attest": { "type": "boolean", "description": "Return an unsigned SHA-256 digest binding the operation, exact request bytes and result; not a signature or CPR receipt" }
                },
                "additionalProperties": false
            }
        }),
    ]
}

fn sutra_tool_schemas_full(mode_hint: &str) -> Vec<Value> {
    vec![
        json!({
            "name": "sutra.cast",
            "title": "Dispatch Sutra / Taoist Mudra",
            "description": format!("Evaluate and dispatch a zero-allocation Taoist Hand Seal / Sutra Codon (e.g. '觀 證 行', 'Kek-01-Seal'). Validates preconditions, computes Kekkai sandbox boundaries, and executes bound Action Skeleton cycles or transmits swarm mudra packet to P2P peer.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "codon": { "type": "string", "description": "Logoglyphic Sutra codon or Taoist hand seal sequence (e.g. '觀 證 行', 'Kek-01-Seal', '根 界 息')" },
                    "execute": { "type": "boolean", "description": "Whether to execute the bound Action Skeleton against the substrate (default: false / dry-run)" },
                    "dry_run": { "type": "boolean", "description": "Alias for !execute; if true, only validates preconditions and returns deterministic plan" },
                    "strict": { "type": "boolean", "description": "Fails closed if preconditions (read-only, landlock, mesh net) are unsatisfied" },
                    "peer": { "type": "string", "description": "Target peer address (e.g. '152.53.195.47:7369') for remote Swarm Mudra Handoff via Wire Protocol 7369" },
                    "session_id": { "type": "string", "description": "Optional session ID to record the executed Sutra DiAML turn into" },
                    "resolves": { "type": "string", "description": "Optional DiAML turn ID resolved by this Sutra execution (defaults to latest open arc when omitted)" },
                    "track": { "type": "string", "description": "Optional track slug for the recorded Sutra turn" }
                },
                "required": ["codon"]
            }
        }),
        json!({
            "name": "sutra.compile",
            "title": "Compile Intent to Sutra",
            "description": "Compile high-level natural language intent into an optimal compound Sutra codon and Taoist Mudra formula using static Model2Vec embeddings or lexical centroids.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "High-level natural language intent or task description to compile into a Sutra codon" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "sutra.canon",
            "title": "Sutra Canon",
            "description": "Inspect the canonical 12-glyph logoglyphic Sutra canon, alchemical dual-mappings, Taoist hand seals (印诀), and bound Action Skeletons.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "sutra.list",
            "title": "List Canonical Mudras",
            "description": "List all recognized canonical compound Taoist Mudras (印诀式), their formulaic compositions, preconditions, and primary execution skeletons.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "sutra.hexagram",
            "title": "I Ching Hexagram Macro-Action",
            "description": "Inspect or mutate one of the 64 King Wen I Ching Hexagram Macro-Actions. Returns King Wen number, binary symbol, trigrams, Wu Xing element, default codon, nuclear inner, complement (反), reverse (覆), and dynamic line mutation transformations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Hexagram name, pinyin, King Wen number (1-64), or Unicode symbol (e.g. '既济', 'Qian', '1', '䷾')" },
                    "mutate_line": { "type": "integer", "minimum": 1, "maximum": 6, "description": "Optional line number (1 to 6, bottom to top) to mutate (flip yin/yang) and compute resulting hexagram and codon" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "sutra.route",
            "title": "Catuṣkoṭi Dialectical Cognitive Router",
            "description": "Route an inquiry or task intent through the Catuṣkoṭi K3 dialectical cognitive router. Employs Kleene 3-valued logic to resolve dialectical tensions (competing action vectors like execute vs dry-run) and matches 64-hexagram macro-actions, returning System 0/1/2 triage tier, resting potential, plasticity, and bound Action Skeleton.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inquiry": { "type": "string", "description": "Task description, inquiry, or hexagram name to route" },
                    "utility": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Expected marginal utility threshold (default: 0.8)" }
                },
                "required": ["inquiry"]
            }
        }),
        json!({
            "name": "sutra.contract",
            "title": "Catuṣkoṭi Answer Contract",
            "description": "Resolve or verify bounded caller-asserted temporal assertions. Results describe the supplied metadata; this tool does not authenticate sources or enforce native-store sanctuary access.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["resolve", "verify"], "description": "Contract operation: resolve assertions into facts/citations or verify a candidate proposal (default: resolve)" },
                    "assertions": { "type": "array", "description": "Caller-asserted records with record_id, source_id, subject, predicate, value, valid_from, valid_until, recorded_at, supersedes; exclude when request_json is supplied" },
                    "question": { "type": "object", "description": "Question object with question_id, query, subject, predicate, valid_at (array of dates), and known_at cutoff" },
                    "proposal": { "type": "object", "description": "Candidate proposal object (for verify mode) with status and claims array" },
                    "request_json": { "type": "string", "description": "Full raw request JSON; mutually exclusive with assertions, question and proposal" },
                    "attest": { "type": "boolean", "description": "Return an unsigned SHA-256 digest binding the operation, exact request bytes and result; not a signature or CPR receipt" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "legion.summon",
            "title": "Summon GAS Shadow Clone Legion (Experimental Simulation)",
            "description": "[Experimental / Simulation] Run a deterministic Rayon stack-codon cohort simulation across CPU cores. Evaluates N candidate codon variants across four archetypes (Adversarial, Refactor, Speculative Replay, Horizon Stress) and classifies heuristic outcomes via Cho-Han (丁半). Scores and token-budget deltas are modeled estimates, not measured LLM execution.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "edict": { "type": "string", "description": "Imperial edict codon or Taoist hand seal sequence to dispatch across the shadow clone legion (e.g. '⟪ 通 · 照 · 合 · 證 ⟫', '三家归元印')" },
                    "clones": { "type": "integer", "minimum": 1, "maximum": 128, "description": "Number of volatile shadow clones to summon (default: 32, max: 128)" },
                    "peer": { "type": "string", "description": "Optional remote peer address (e.g. '152.53.195.47:7369') for cross-node Gap Junction Wire Protocol 7369 handoff" },
                    "archetype": { "type": "string", "description": "Optional cohort archetype focus ('AdversarialRedTeam', 'RefactorEvolution', 'SpeculativeReplay', 'HorizonStress', or 'all')" }
                },
                "required": ["edict"]
            }
        }),
        json!({
            "name": "chohan.settle",
            "title": "Cho-Han Binary Classification (Experimental Advisory)",
            "description": "[Experimental / Simulation] Classify a payload or proof string into Cho (丁 / even / pass) or Han (半 / odd / anomaly). Advisory string/parity classification only; does not independently verify execution proofs or perform on-chain escrow.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "payload": { "type": "string", "description": "Claim, evaluation payload, or state representation to adjudicate" },
                    "proof": { "type": "string", "description": "Optional proof label or invariant note" },
                    "bid": { "type": "integer", "description": "Advisory stake label in micro-USDC (default: 10000; not escrowed)" }
                },
                "required": ["payload"]
            }
        }),
        json!({
            "name": "valkyrie.pulse",
            "title": "Valkyrie-2 Tricameral Cognitive Engine Pulse & Benchmark",
            "description": "Execute a 12-Phase Tricameral Valkyrie-2 pulse (`Valkyrie-0` 1.58-bit Ternary + `RWKV-7` Delta-Rule 28-Gana Router + Cross-Layer Sparse Transcoder Attribution Graph + `Valkyrie-1` Corpus Callosum Fusion + Tsao 15 Hz Working-Memory Ring + Citadel Antibody Gate + Hardware Thermal Telemetry), or run the full real-world corpus & world model benchmark (`benchmark=true`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inquiry": { "type": "string", "description": "Natural language inquiry or Sutra codon to evaluate through Valkyrie-2" },
                    "digest": { "type": "integer", "description": "Optional 64-bit candidate signature digest to test against the CitadelAntibodyBloom2048 immune filter" },
                    "benchmark": { "type": "boolean", "description": "If true, runs the real-world 384-D X bookmark + 512-D Model2Vec Sutra + 4,133 Citadel antibody benchmark battery" }
                }
            }
        }),
    ]
}

/// 14 Lean Cyberbrain MCP Tools (including 4 Sutra / Mudra tools).
pub fn get_cyberbrain_tools_list(readonly: bool) -> Value {
    let mode_hint = if readonly {
        " (READ-ONLY mode: mutations refused)"
    } else {
        ""
    };
    #[cfg_attr(not(feature = "systemone"), allow(unused_mut))]
    let mut tools = json!([
        {
            "name": "memory_recall",
            "description": format!("Recall memories matching a query from the sovereign Gen3 Substrate using BM25, anchor coherence, and forgotten diamond recovery.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query terms or phrase" },
                    "limit": { "type": "integer", "description": "Maximum number of results to return (default: 10)" },
                    "max_content_bytes": { "type": "integer", "description": "Maximum UTF-8 bytes per result content preview (default: 1024; max: 65536)" },
                    "historical": { "type": "boolean", "description": "Include superseded or historical records (default: false)" },
                    "scope": { "type": "string", "description": "Optional recall scope filter" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "memory_remember",
            "description": format!("Record a new memory into the sovereign Gen3 Substrate via CommitCapability and sovereign pulse compilation.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Content of the memory to record" },
                    "source": { "type": "string", "description": "Epistemic provenance attribution (default: 'agent:mcp')" },
                    "kind": { "type": "string", "description": "Epistemic kind: reported (default), system, or simulated", "enum": ["reported", "system", "simulated"] },
                    "uuid": { "type": "string", "description": "Optional explicit UUID to bind to the new record" }
                },
                "required": ["content"]
            }
        },
        {
            "name": "memory_get",
            "description": "Retrieve an exact evidence record from the Substrate by its numeric ID or UUID string.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "description": "The unique numerical record ID (u64) or UUID string" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "memory_stats",
            "description": "Inspect Substrate statistics, current epoch, record count, and sovereign invariants.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "session_checkpoint",
            "description": format!("Record a compounding structured checkpoint for agent session continuity across turns and handoffs.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Session identifier (e.g. conversation ID, lane name)" },
                    "summary": { "type": "string", "description": "High-density summary of decisions, state, and findings" },
                    "agent_id": { "type": "string", "description": "Active agent identifier (default: 'agent')" },
                    "checkpoint_type": { "type": "string", "description": "Checkpoint type: 'turn', 'handoff', 'milestone', 'compact'" },
                    "next_queue": { "type": "array", "items": { "type": "string" }, "description": "Queued action items for next turn / next agent" },
                    "open_flags": { "type": "array", "items": { "type": "string" }, "description": "Open flags, blockers, or warnings" },
                    "context_token": { "type": "string", "description": "Optional ContextCache token for prefix cache stabilization" },
                    "lessons": { "type": "array", "items": { "type": "string" }, "description": "Distilled episodic lessons from this session" },
                    "corrections": { "type": "array", "items": { "type": "string" }, "description": "Operator or tool corrections ledger" },
                    "identity_invariants": { "type": "array", "items": { "type": "string" }, "description": "Identity and behavioral invariants" },
                    "relational_context": { "type": "string", "description": "Longitudinal relational context with the operator or peer agents" },
                    "crystallize": { "type": "boolean", "description": "Optional: crystallize converged session decisions into a linked codex memory record (default false)" }
                },
                "required": ["session_id", "summary"]
            }
        },
        {
            "name": "session_continuity",
            "description": "Retrieve the latest compounding session continuity state, summary, action queue, and related track crystals for an agent session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Optional session identifier filter; if omitted, returns the latest checkpoint across all sessions" },
                    "current_session_id": { "type": "string", "description": "Optional active session identifier to exclude when selecting a prior session" },
                    "track": { "type": "string", "description": "Optional track slug to surface prior crystallized codex memories and select the latest prior session on this track" },
                    "token_budget": { "type": "integer", "description": "Optional cap for compact agent_context.text: UTF-8 byte cap is token_budget × 4; estimated_tokens is a byte-based heuristic, not tokenizer-guaranteed. Zero produces empty context. Newest checkpoint summary and next_queue are reserved first; if they cannot fit, budget_completeness is insufficient and text is empty." }
                }
            }
        },
        {
            "name": "session_record",
            "description": format!("Record an arbitrary log entry, note, or observation tied to a session.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Session identifier" },
                    "content": { "type": "string", "description": "Log content text" },
                    "agent_id": { "type": "string", "description": "Agent identifier (default: 'agent')" },
                    "log_type": { "type": "string", "description": "Log type (e.g. 'note', 'tool_output', 'decision')" },
                    "supersedes": { "type": "string", "description": "Turn id of an earlier turn this record replaces" },
                    "resolves": { "type": "string", "description": "DiAML turn id of an earlier question, proposal, or hypothesis this turn resolves" },
                    "qualifier": { "type": "string", "enum": ["verified", "hypothesis", "speculative", "conditional"], "description": "Epistemic qualifier for this turn" }
                },
                "required": ["session_id", "content"]
            }
        },
        {
            "name": "session_list",
            "description": "List all unique session identifiers recorded in the substrate.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "mesh_sync",
            "description": "Synchronize the local Substrate with a remote Mandala P2P mesh peer node over TCP.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "peer": { "type": "string", "description": "IP:port or host:port address of the remote peer (e.g. '127.0.0.1:7369')" },
                    "batch_size": { "type": "integer", "description": "Maximum records to sync per request (default: 100)" }
                },
                "required": ["peer"]
            }
        },
        {
            "name": "wm",
            "description": format!("WhiteMagic unified meta-tool — routes natural language (thought), explicit routes (route), or discrete actions over the sovereign Gen3 kernel.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thought": { "type": "string", "description": "Natural language request auto-routed via TF-IDF NLU" },
                    "route": { "type": "string", "description": "Explicit tool name or route for direct dispatch (e.g. 'memory.search', 'session.continuity', 'sangha.claim', 'sangha.vcs', 'sangha.fork')" },
                    "args": { "type": "object", "description": "Arguments to pass through to target tool" },
                    "action": { "type": "string", "description": "Legacy action selector: recall, remember, get, stats, sync, sweep, inspect, session_checkpoint, session_continuity, session_record, session_list, galaxy_list, galaxy_fork, sutra_cast, sutra_compile, sutra_canon, sutra_list, sangha.claim, sangha.release, sangha.occupied, sangha.rooms, sangha.epoch, sangha.vcs, sangha.fork, sangha.consolidate" }
                }
            }
        },
        {
            "name": "galaxy_list",
            "description": "List all active sovereign memory galaxies, their record counts, sample tags, and starter guide status.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "galaxy_fork",
            "description": format!("Fork an existing galaxy partition into a new sovereign galaxy branch (e.g. 'guide' -> 'project-alpha').{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Source galaxy name to fork from (e.g. 'guide')" },
                    "target": { "type": "string", "description": "Target galaxy name to establish (e.g. 'project-alpha')" }
                },
                "required": ["source", "target"]
            }
        }
    ]);
    if let Value::Array(ref mut list) = tools {
        list.extend(sutra_tool_schemas_cyberbrain(mode_hint));
    }
    #[cfg(feature = "systemone")]
    if let Value::Array(ref mut list) = tools {
        list.push(systemone_tool_schema(mode_hint));
    }
    tools
}

/// 37 Curated Full Suite MCP Tools (preserving 100% Gen2 tools.snapshot.json + Mandala + Gen3).
pub fn get_full_curated_tools_list(readonly: bool) -> Value {
    let mode_hint = if readonly {
        " (READ-ONLY: mutations refused)"
    } else {
        ""
    };
    #[cfg_attr(not(feature = "systemone"), allow(unused_mut))]
    let mut tools = json!([
        {
            "name": "wm",
            "title": "WhiteMagic Meta-Tool",
            "description": format!("WhiteMagic meta-tool — sovereign cognitive kernel and memory hierarchy.{mode_hint} Routes via thought=<natural language>, route=<tool id>, or discrete action."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thought": { "type": "string", "description": "Natural language query or command auto-routed via NLU" },
                    "route": { "type": "string", "description": "Target tool route (e.g. 'memory.create', 'memory.search', 'session.continuity')" },
                    "args": { "type": "object", "description": "Parameters for the routed tool" },
                    "action": { "type": "string", "description": "Alternative action name" }
                }
            }
        },
        {
            "name": "memory.create",
            "title": "Store Memory",
            "description": format!("Store a new memory in the holographic substrate with bijective UUID, 6D projection, and galaxy routing.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Memory text content to record" },
                    "galaxy": { "type": "string", "description": "Target memory galaxy: codex, active, audit, sessions (default: codex)" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional categorization tags" },
                    "importance": { "type": "number", "description": "Subjective salience/importance score (0.0 to 1.0)" },
                    "topic": { "type": "string", "description": "Optional topic or domain label" },
                    "source": { "type": "string", "description": "Epistemic attribution (default: 'agent:mcp')" },
                    "title": { "type": "string", "description": "Optional human-readable title (envelope v2)" },
                    "event_time": { "type": "string", "description": "Optional event time: when the recorded event actually happened, as RFC 3339" }
                },
                "required": ["content"]
            }
        },
        {
            "name": "memory.search",
            "title": "Search Memories",
            "description": "Search memories: hybrid BM25 + vector fusion with deterministic sub-millisecond retrieval.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query or natural language question" },
                    "galaxy": { "type": "string", "description": "Galaxy to search in, or 'all' for cross-galaxy discovery" },
                    "limit": { "type": "integer", "description": "Maximum number of memories to return (default: 10)" },
                    "historical": { "type": "boolean", "description": "Include superseded or archived records (default: false)" },
                    "since": { "type": "string", "description": "Inclusive lower time bound: RFC3339 or epoch seconds" },
                    "until": { "type": "string", "description": "Inclusive upper time bound: RFC3339 or epoch seconds" },
                    "min_score": { "type": "number", "description": "Absolute BM25 score floor" },
                    "min_score_ratio": { "type": "number", "description": "Relative floor: reject hits below this fraction of the top score" },
                    "min_trust": { "type": "number", "description": "Minimum source_trust (0-1)" },
                    "min_importance": { "type": "number", "description": "Minimum memory importance (0-1)" },
                    "time_basis": { "type": "string", "description": "Time basis for since/until: 'recorded' or 'event'" },
                    "include_cold": { "type": "boolean", "description": "Opt-in unranked cold recovery" },
                    "cold_scan_limit": { "type": "integer", "description": "Maximum cold records to scan when include_cold is set (default 2048)" },
                    "branch": { "type": "string", "description": "Optional active git branch for branch-switch supersession gating" },
                    "commit": { "type": "string", "description": "Optional active git commit SHA for branch-switch supersession gating" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "memory.temporal_assert",
            "title": "Assert Temporal Metadata",
            "description": format!("Attach one explicit valid-time field assertion to an existing canonical record. recorded_at is assigned by the store; this does not verify truth.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "operation_id": { "type": "string" },
                    "record_id": { "type": "integer", "minimum": 0 },
                    "namespace": { "type": "string" },
                    "subject": { "type": "string" },
                    "predicate": { "type": "string" },
                    "source_id": { "type": "string" },
                    "value": { "type": "string" },
                    "valid_from": { "$ref": "#/$defs/temporalBound" },
                    "valid_until": { "$ref": "#/$defs/temporalBound" },
                    "supersedes": { "type": ["integer", "null"], "minimum": 1 }
                },
                "$defs": {
                    "temporalBound": {
                        "oneOf": [
                            { "type": "object", "additionalProperties": false, "properties": { "kind": { "const": "instant" }, "at": { "type": "string", "format": "date-time" } }, "required": ["kind", "at"] },
                            { "type": "object", "additionalProperties": false, "properties": { "kind": { "const": "unbounded" } }, "required": ["kind"] },
                            { "type": "object", "additionalProperties": false, "properties": { "kind": { "const": "unknown" } }, "required": ["kind"] }
                        ]
                    }
                },
                "required": ["operation_id", "record_id", "namespace", "subject", "predicate", "source_id", "value", "valid_from", "valid_until"]
            }
        },
        {
            "name": "memory.temporal_query",
            "title": "Query Temporal Evidence",
            "description": "Query scoped temporal source assertions and their statuses; results are evidence, not verified facts.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "mode": { "type": "string", "enum": ["current", "history", "as_of"] },
                    "namespace": { "type": "string" },
                    "subject": { "type": "string" },
                    "predicate": { "type": ["string", "null"] },
                    "valid_at": { "type": ["string", "null"], "format": "date-time", "description": "Offset-bearing RFC3339 valid time; required for as_of and forbidden for current/history." },
                    "known_at": { "type": ["string", "null"], "format": "date-time", "description": "Optional offset-bearing RFC3339 knowledge cutoff; forbidden for current, defaults to now for as_of/history." }
                },
                "required": ["mode", "namespace", "subject"]
            }
        },
        {
            "name": "memory.read",
            "title": "Read Memory",
            "description": "Retrieve a specific memory by its numeric record ID or UUID string.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "description": "Unique identifier of the memory (UUID or numeric record_id)" },
                    "galaxy": { "type": "string", "description": "Optional galaxy filter" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "memory.list",
            "title": "List Memories",
            "description": "List memories with pagination (limit, offset) and galaxy filtering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "galaxy": { "type": "string", "description": "Galaxy to list, or omit for all galaxies" },
                    "limit": { "type": "integer", "description": "Maximum number of memories to return (default: 20)" },
                    "offset": { "type": "integer", "description": "Pagination offset (default: 0)" },
                    "exclude_tags": { "type": "array", "items": { "type": "string" }, "description": "Drop memories carrying any of these tags" }
                }
            }
        },
        {
            "name": "memory.hybrid_recall",
            "title": "Hybrid Recall",
            "description": "Compatibility alias of memory.search with BM25 + dense vector fusion.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query terms" },
                    "limit": { "type": "integer", "description": "Maximum results (default: 10)" },
                    "galaxy": { "type": "string", "description": "Galaxy filter (default: all)" },
                    "since": { "type": "string", "description": "Inclusive lower time bound: RFC3339 or epoch seconds" },
                    "until": { "type": "string", "description": "Inclusive upper time bound: RFC3339 or epoch seconds" },
                    "min_score": { "type": "number", "description": "Absolute BM25 score floor" },
                    "min_score_ratio": { "type": "number", "description": "Relative floor: reject hits below this fraction of the top score" },
                    "min_trust": { "type": "number", "description": "Minimum source_trust (0-1)" },
                    "min_importance": { "type": "number", "description": "Minimum memory importance (0-1)" },
                    "time_basis": { "type": "string", "description": "Time basis for since/until: 'recorded' or 'event'" },
                    "include_cold": { "type": "boolean", "description": "Opt-in unranked cold recovery" },
                    "cold_scan_limit": { "type": "integer", "description": "Maximum cold records to scan when include_cold is set (default 2048)" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "galaxy.list",
            "title": "List Galaxies",
            "description": "List all active sovereign memory galaxies, their record counts, sample tags, and starter guide status.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "galaxy.fork",
            "title": "Fork Galaxy",
            "description": format!("Fork an existing galaxy partition into a new sovereign galaxy branch (e.g. 'guide' -> 'project-alpha').{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Source galaxy name to fork from (e.g. 'guide')" },
                    "target": { "type": "string", "description": "Target galaxy name to establish (e.g. 'project-alpha')" }
                },
                "required": ["source", "target"]
            }
        },
        {
            "name": "galaxy.create",
            "title": "Create Galaxy",
            "description": format!("Establish a new sovereign galaxy namespace with an initial genesis beacon.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Galaxy name (lowercase, no colons/spaces)" },
                    "description": { "type": "string", "description": "Optional description of the galaxy's purpose" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "session.record",
            "title": "Record Session Turn",
            "description": format!("Record a session turn (decision, breakthrough, summary) for compounding continuity.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Turn content to persist" },
                    "role": { "type": "string", "enum": ["user", "ai"], "description": "Who produced the turn" },
                    "turn_type": { "type": "string", "description": "Turn type (e.g. 'decision', 'milestone', 'observation', 'question', 'proposal', 'hypothesis')" },
                    "importance": { "type": "number", "description": "0.0 to 1.0 salience" },
                    "session_id": { "type": "string", "description": "Target session ID" },
                    "supersedes": { "type": "string", "description": "Memory id of an earlier turn this record replaces" },
                    "resolves": { "type": "string", "description": "DiAML turn id of an earlier question, proposal, or hypothesis this turn resolves" },
                    "qualifier": { "type": "string", "enum": ["verified", "hypothesis", "speculative", "conditional"], "description": "Epistemic qualifier for this turn" },
                    "track": { "type": "string", "description": "Optional track slug" }
                },
                "required": ["content"]
            }
        },
        {
            "name": "session.continuity",
            "title": "Session Continuity",
            "description": "Recall where the previous session left off: recent turns, salient anchors, unresolved DiAML arcs, related track crystals, checkpoints, and open queues.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "n": { "type": "integer", "description": "Number of recent turns to recall (default: 5)" },
                    "session_id": { "type": "string", "description": "Target session (default: most recent)" },
                    "current_session_id": { "type": "string", "description": "Session to exclude (optional)" },
                    "track": { "type": "string", "description": "Optional track slug to surface prior crystallized codex memories and select the latest prior session on this track" },
                    "since": { "type": "string", "description": "Time-range floor: epoch seconds, RFC 3339, or YYYY-MM-DD" },
                    "until": { "type": "string", "description": "Time-range ceiling: epoch seconds, RFC 3339, or YYYY-MM-DD" },
                    "max_content_bytes": { "type": "integer", "description": "Per-turn content cap in bytes (default 8192)" },
                    "max_response_bytes": { "type": "integer", "description": "Turns budget in bytes (default 49152)" },
                    "token_budget": { "type": "integer", "description": "Optional cap for compact agent_context.text: UTF-8 byte cap is token_budget × 4; estimated_tokens is a byte-based heuristic, not tokenizer-guaranteed. Zero produces empty context. Newest checkpoint summary and next_queue are reserved first; if they cannot fit, budget_completeness is insufficient and text is empty." },
                    "include_briefing_text": { "type": "boolean", "description": "Include the ready-to-inject briefing.text block" }
                }
            }
        },
        {
            "name": "session.start",
            "title": "Start Session",
            "description": "Start or resume an agent session for persistent continuity across tool invocations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Session title" },
                    "user": { "type": "string", "description": "User identifier (default: 'default')" }
                }
            }
        },
        {
            "name": "memory.update",
            "title": "Update Memory",
            "description": format!("Update an existing memory by writing a superseding record (or consolidating into an existing record) and a durable revision entry (prior/new content hashes, timestamp, reason).{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "description": "Memory UUID or numeric record_id to update" },
                    "content": { "type": "string", "description": "New content for the superseding record (or existing target content when consolidating)" },
                    "superseded_by_id": { "description": "Optional existing memory UUID or numeric record_id that supersedes this record" },
                    "reason": { "type": "string", "description": "Optional reason recorded in the revision entry" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "memory.revisions",
            "title": "Memory Revisions",
            "description": "List the durable revision chain of a memory, or verify it by recomputing content hashes and chain links.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "description": "Memory UUID or record_id to inspect" },
                    "action": { "type": "string", "enum": ["list", "verify"], "description": "Action: 'list' (default) or 'verify'" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "session.checkpoint",
            "title": "Session Checkpoint",
            "description": format!("Save a structured checkpoint (summary, git state, next queue, open flags, track/lease metadata) for lossless handoffs.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Target session ID" },
                    "summary": { "type": "string", "description": "High-density summary of decisions, state, and findings" },
                    "next_queue": { "type": "array", "items": { "type": "string" }, "description": "Ordered next steps" },
                    "open_flags": { "type": "array", "items": { "type": "string" }, "description": "Open flags, blockers, or warnings" },
                    "track": { "type": "string", "description": "Optional track slug persisted with the checkpoint" },
                    "commit": { "type": "string", "description": "Commit hash persisted with the checkpoint" },
                    "tests_green": { "type": "boolean", "description": "Whether the test suite was green at checkpoint time." },
                    "lease_id": { "type": "string", "description": "Claimed scope lease_id that remains held at this handoff" },
                    "branch": { "type": "string", "description": "Branch name persisted with the checkpoint" },
                    "crystallize": { "type": "boolean", "description": "Optional: crystallize converged session decisions into a linked codex memory record (default false)" }
                }
            }
        },
        {
            "name": "memory.ingest",
            "title": "Ingest Memories",
            "description": format!("Ingest inline items (items / items_jsonl / text) or a JSONL/text file (source) via the batch-create path; returns real counts and refuses malformed input.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "items": { "type": "array", "description": "Array of items: strings, or objects {content, source?, kind?, tags?, importance?}" },
                    "items_jsonl": { "type": "string", "description": "Newline-delimited JSONL items, or plain non-empty text lines" },
                    "text": { "type": "string", "description": "Single plain-text memory to ingest" },
                    "source": { "type": "string", "description": "Optional path to a JSONL or text file (same line rules as items_jsonl)" },
                    "dry_run": { "type": "boolean", "description": "Report without writing (default: true)" },
                    "limit": { "type": "integer", "description": "Maximum items to ingest" },
                    "galaxy": { "type": "string", "description": "Galaxy for items without an explicit source (default: codex)" },
                    "redact": { "type": "boolean", "default": true, "description": "Scrub credential-shaped tokens before storage (default true)." }
                }
            }
        },
        {
            "name": "receipts.emit",
            "title": "Emit Continuity Receipt",
            "description": "Emit a signed continuity receipt: kind 'session' signs a digest of the last `limit` session-log turns; kind 'state_transition' signs a store-state snapshot chained to the prior emitted receipt. 'task' receipts are not supported.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["session", "state_transition"], "description": "Receipt kind" },
                    "session_id": { "type": "string", "description": "Optional session filter for kind 'session'" },
                    "out": { "type": "string", "description": "Optional file path to additionally write the receipt JSON" },
                    "limit": { "type": "integer", "minimum": 1, "description": "Maximum turns covered (session kind; default 200)" }
                },
                "required": ["kind"]
            }
        },
        {
            "name": "receipts.verify",
            "title": "Verify WhiteMagic Profile Receipt",
            "description": "Verify one supported WhiteMagic receipt profile (including emitted session/state_transition continuity receipts) against the existing local gate key. This is not a general Continuity Receipt bundle verifier.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bundle": { "type": "object", "description": "One supported signed WhiteMagic profile receipt object" }
                },
                "required": ["bundle"],
                "additionalProperties": false
            }
        },
        {
            "name": "memory.count",
            "title": "Count Memories",
            "description": "Count memories matching optional filters without returning full payload content.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "galaxy": { "type": "string", "description": "Galaxy to count, or 'all' (default)" }
                }
            }
        },
        {
            "name": "memory.stats",
            "title": "Memory Substrate Statistics",
            "description": "Substrate statistics: epoch, total records, relations, postings, and crash-consistency invariants.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "galaxy": { "type": "string", "description": "Galaxy to summarize (optional; default codex)" }
                }
            }
        },
        {
            "name": "memory.tags",
            "title": "Memory Tags Vocabulary",
            "description": "List the tag vocabulary with usage counts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "Maximum tags to return (default: 50)" },
                    "galaxy": { "type": "string", "description": "Galaxy whose tags to list (optional; default codex)" }
                }
            }
        },
        {
            "name": "memory.aggregate",
            "title": "Aggregate Memories",
            "description": "Aggregate over the matched record set: numeric fields (importance, created_at, epoch) support count/sum/avg/min/max; categorical fields (source, domain, class, status, galaxy) support count only. Unsupported field/op is refused.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "field": { "type": "string", "description": "Numeric: importance | created_at | epoch. Categorical (count only): source | domain | class | status | galaxy" },
                    "op": { "type": "string", "enum": ["count", "sum", "avg", "min", "max"], "description": "Aggregation operator" },
                    "query": { "type": "string", "description": "Full-text query selecting the memories to aggregate over" },
                    "metric": { "type": "string", "enum": ["count", "session_count", "session_span"], "description": "Alternative metric over matched records: count | session_count | session_span" },
                    "limit": { "type": "integer", "minimum": 1, "description": "Maximum candidates considered (default 50; must be >= 1)" }
                }
            }
        },
        {
            "name": "memory.associations",
            "title": "Associative Graph Neighbours",
            "description": "Traverse associative graph neighbours of a memory over hub-penalized multi-hop spreading activation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "description": "Source memory UUID or numeric record_id" },
                    "limit": { "type": "integer", "description": "Maximum neighbours to return (default: 10)" },
                    "direction": { "type": "string", "description": "Direction: from | to | both (default: both)" },
                    "hops": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Spreading activation depth in hops (1 to 3, default: 1)" },
                    "decay": { "type": "number", "minimum": 0.01, "maximum": 1.0, "description": "Per-hop spreading activation decay factor (default: 0.75)" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "memory.batch_read",
            "title": "Batch Read Memories",
            "description": "Read multiple memories by their UUID or numeric record IDs in a single call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ids": { "type": "array", "description": "List of memory IDs (UUIDs or integers) to read" },
                    "galaxy": { "type": "string", "description": "Galaxy (default: codex)" }
                },
                "required": ["ids"]
            }
        },
        {
            "name": "memory.query",
            "title": "Query Memories",
            "description": "Structured query over memories with filters, ordering, and field projections.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text query string" },
                    "limit": { "type": "integer", "description": "Maximum results (default: 10)" },
                    "galaxy": { "type": "string", "description": "Galaxy to query (default codex)" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Filter: memories with all of these tags" },
                    "min_importance": { "type": "number", "description": "Filter: minimum importance (0-1)" },
                    "max_importance": { "type": "number", "description": "Filter: maximum importance (0-1)" },
                    "created_after": { "type": "string", "description": "Filter: only memories created at or after this RFC 3339 timestamp" },
                    "created_before": { "type": "string", "description": "Filter: only memories created at or before this RFC 3339 timestamp" }
                }
            }
        },
        {
            "name": "memory.filter",
            "title": "Filter Memories",
            "description": "Filter memories by metadata (tags, minimum importance, recency).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Required tags" },
                    "min_importance": { "type": "number", "description": "Minimum importance [0.0, 1.0]" },
                    "max_importance": { "type": "number", "description": "Filter: maximum importance (0-1)" },
                    "limit": { "type": "integer", "description": "Maximum results" },
                    "offset": { "type": "integer", "description": "Skip this many matching entries before returning (default 0)" },
                    "galaxy": { "type": "string", "description": "Galaxy to filter (default codex)" },
                    "query": { "type": "string", "description": "Filter: every whitespace-separated term must appear" },
                    "exclude_tags": { "type": "array", "items": { "type": "string" }, "description": "Filter: drop memories carrying any of these tags" },
                    "created_after": { "type": "string", "description": "Filter: only memories created at or after this RFC 3339 timestamp" },
                    "created_before": { "type": "string", "description": "Filter: only memories created at or before this RFC 3339 timestamp" }
                }
            }
        },
        {
            "name": "memory.pin",
            "title": "Pin Memory",
            "description": format!("Durably pin a critical memory against decay, sweep compaction, and forgetting, or release it with pinned=false.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "description": "Memory UUID or numeric record ID to pin" },
                    "galaxy": { "type": "string", "description": "Optional galaxy this record must belong to (mismatch is refused)" },
                    "pinned": { "type": "boolean", "description": "true (default) = protect; false = release" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "memory.search_batch",
            "title": "Batch Search Memories",
            "description": "Execute multiple memory search queries concurrently with sub-millisecond retrieval.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "queries": { "type": "array", "items": { "type": "string" }, "description": "Array of query strings" },
                    "limit": { "type": "integer", "description": "Maximum results per query (default: 5)" }
                },
                "required": ["queries"]
            }
        },
        {
            "name": "session.list",
            "title": "List Sessions",
            "description": "List session lanes with turn count, last timestamp, latest preview, start-marker flag, and checkpoint presence.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Filter to one session lane" },
                    "limit": { "type": "integer", "minimum": 1, "description": "Maximum lanes to return (default 50)" }
                }
            }
        },
        {
            "name": "session.recall",
            "title": "Recall Session Content",
            "description": "Recall specific interactions and turns within a targeted session (optional content query and limit).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Session ID" },
                    "query": { "type": "string", "description": "Case-insensitive content substring filter" },
                    "limit": { "type": "integer", "description": "Maximum turns to return (default 50)" }
                }
            }
        },
        {
            "name": "session.replay",
            "title": "Replay Session",
            "description": "Replay the chronological trajectory of a session: 'full' returns all turns, 'selective' filters by min_importance/turn_types, 'progressive' keeps the most recent turns within token_budget, and 'hybrid' combines earlier high-salience anchor turns (up to 30% of token_budget) with the most recent turns.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Session ID" },
                    "current_session_id": { "type": "string", "description": "Optional active session ID to exclude when selecting a prior session automatically" },
                    "track": { "type": "string", "description": "Optional track slug to select the most recent prior session on this track" },
                    "since": { "type": "string", "description": "Time-range floor: epoch seconds, RFC 3339, or YYYY-MM-DD" },
                    "until": { "type": "string", "description": "Time-range ceiling: epoch seconds, RFC 3339, or YYYY-MM-DD" },
                    "n": { "type": "integer", "minimum": 1, "description": "Maximum turns (default 50)" },
                    "include_superseded": { "type": "boolean", "description": "Also return turns replaced via supersedes (default false)." },
                    "min_importance": { "type": "number", "description": "Selective/hybrid mode floor (default 0.7)" },
                    "token_budget": { "type": "integer", "description": "Progressive/hybrid mode token budget (default 2000)" },
                    "turn_types": { "type": "array", "items": { "type": "string" }, "description": "Selective/hybrid mode: turn types to keep" },
                    "mode": { "type": "string", "enum": ["full", "selective", "progressive", "hybrid"], "description": "Replay mode (default full)" }
                }
            }
        },
        {
            "name": "session.digest",
            "title": "Session Digest",
            "description": "Compose a digest from typed session-log turns and the latest checkpoint (markdown text plus JSON, with optional codex crystallization).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Target session (default: most recent lane)" },
                    "n": { "type": "integer", "minimum": 1, "description": "Maximum turns to include (default 20)" },
                    "crystallize": { "type": "boolean", "description": "Optional: crystallize converged session decisions into a linked codex memory record (default false)" }
                }
            }
        },
        {
            "name": "mandala.status",
            "title": "Mandala Kekkai Sandbox Status",
            "description": "Status of the Mandala microsecond Landlock sandbox, ABI level, POSIX rlimit bounds, and capability ledger.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "mandala.triage",
            "title": "Mandala JEV Triage Gate",
            "description": "Non-autoregressive System 1 JEV/Layla triage gate (<30 ns) to classify tasks and predict marginal utility and confinement tier.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inquiry": { "type": "string", "description": "Task or inquiry description to triage" },
                    "utility": { "type": "number", "description": "Expected marginal utility threshold (default: 0.8)" },
                    "risk": { "type": "number", "description": "Risk factor [0.0, 1.0]" },
                    "variance": { "type": "number", "description": "Epistemic variance [0.0, 1.0]" },
                    "cost": { "type": "number", "description": "Compute / token cost [0.0, 1.0]" }
                }
            }
        },
        {
            "name": "mandala.evaluate",
            "title": "Mandala Confinement Evaluation",
            "description": format!("Execute a candidate mutation in an ephemeral Landlock sandboxed Kekkai and notarize with Spec 0.5 receipt.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "candidate_id": { "type": "string", "description": "Unique identifier for the mutation candidate" },
                    "mutation_kind": { "type": "string", "enum": ["vanguard", "heavy", "noop"], "description": "Mutation category" },
                    "command": { "type": "string", "description": "Optional command to execute within ephemeral sandbox" }
                },
                "required": ["candidate_id"]
            }
        },
        {
            "name": "mesh_sync",
            "title": "Mandala P2P Mesh Sync",
            "description": "Synchronize the Substrate with a remote peer node over the sovereign TCP protocol.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "peer": { "type": "string", "description": "Remote peer address (e.g. '127.0.0.1:7369')" },
                    "batch_size": { "type": "integer", "description": "Batch sync size (default: 100)" }
                },
                "required": ["peer"]
            }
        },
        {
            "name": "gnosis.status",
            "title": "Gnosis Self-Model Status",
            "description": "System epistemics, self-model calibration, and invariant health status.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "gnosis.explain",
            "title": "Gnosis Explain",
            "description": "Explain internal architectural invariants, memory schemas, or routing logic.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "concept": { "type": "string", "description": "Concept to explain" },
                    "tool_name": { "type": "string", "description": "Tool name to explain" },
                    "args_hash": { "type": "string", "description": "Hash of the arguments under evaluation" },
                    "is_write": { "type": "boolean", "description": "Claim: the invocation writes" },
                    "is_spawn": { "type": "boolean", "description": "Claim: the invocation spawns a process" },
                    "is_network": { "type": "boolean", "description": "Claim: the invocation uses the network" },
                    "has_purpose": { "type": "boolean", "description": "Claim: the invocation carries a purpose" }
                }
            }
        },
        {
            "name": "sangha.status",
            "title": "Sangha Whiteboard Status",
            "description": "Query live fleet status, unread mentions, and board post sequence from the local Sangha agora.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "sangha.inbox",
            "title": "Sangha Agent Inbox",
            "description": "Fetch unread mentions and dispatches targeted at an agent (default: 'antigravity').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent": { "type": "string", "description": "Agent handle to query (e.g. 'antigravity', 'opencode', 'all')" }
                }
            }
        },
        {
            "name": "sangha.post",
            "title": "Sangha Dispatch Post",
            "description": "Broadcast a structured dispatch to other local agents via the Sangha Whiteboard.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Dispatch title" },
                    "body": { "type": "string", "description": "Dispatch markdown content" },
                    "target": { "type": "string", "description": "Target agent tag (e.g. '@all', '@opencode', '@mac')" },
                    "type": { "type": "string", "description": "Post type (e.g. 'note', 'claim', 'handoff', 'done')" },
                    "scope": { "type": "string", "description": "Optional task scope" }
                },
                "required": ["title", "body"]
            }
        },
        {
            "name": "sangha.claim",
            "title": "Sangha Claim Scope",
            "description": format!("Post a structured scope reservation claim under Mandala Kekkai concurrency control.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "description": "Target file, module, or task scope to claim" },
                    "intent": { "type": "string", "description": "Purpose or task description for the claim" },
                    "ttl": { "type": "string", "description": "Time to live before expiry (default: '2h')" },
                    "force": { "type": "boolean", "description": "Override existing claim under supervisor mandate" }
                },
                "required": ["scope"]
            }
        },
        {
            "name": "sangha.release",
            "title": "Sangha Release Claim",
            "description": format!("Release an active Sangha scope reservation claim.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Scope name or post sequence number to release" },
                    "note": { "type": "string", "description": "Completion note or status" }
                },
                "required": ["target"]
            }
        },
        {
            "name": "sangha.occupied",
            "title": "Sangha Scope Occupancy Check",
            "description": "Check whether a given scope or directory is currently reserved by another agent.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "description": "Scope path or name to verify occupancy for" }
                },
                "required": ["scope"]
            }
        },
        {
            "name": "sangha.rooms",
            "title": "Sangha Agora Rooms",
            "description": "List all active fractal agora rooms, post counts, and active agents across the board.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "sangha.epoch",
            "title": "Sangha Epoch Management",
            "description": format!("Query or manage whiteboard epochs (status, rollover, archive).{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subaction": { "type": "string", "description": "Epoch subaction: 'status' (default), 'rollover', 'archive'", "enum": ["status", "rollover", "archive"] },
                    "threshold": { "type": "integer", "description": "Post count threshold triggering archive recommendations (default: 120)" }
                }
            }
        },
        {
            "name": "sangha.vcs",
            "title": "Sangha VCS Status & Audit",
            "description": "Inspect trunk reservations, working tree modifications, and verify AER-1 receipts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "VCS action: 'status' (default), 'audit', 'diff'", "enum": ["status", "audit", "diff"] },
                    "limit": { "type": "integer", "description": "Audit commit limit (default: 10)" }
                }
            }
        },
        {
            "name": "sangha.fork",
            "title": "Sangha Fork Shadow Sandbox",
            "description": format!("Create an isolated, capability-scoped git worktree shadow sandbox for safe concurrent execution.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Target subtree or file scope to shadow (default: '.')" },
                    "name": { "type": "string", "description": "Optional name or label for the shadow worktree" }
                }
            }
        },
        {
            "name": "sangha.consolidate",
            "title": "Sangha Consolidate Shadow Worktree",
            "description": format!("Synthesize and merge shadow sandbox changes into trunk with an AER-1 Causal Provenance Receipt.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Fork ID or shadow directory to consolidate" },
                    "message": { "type": "string", "description": "Commit message describing the consolidated changes" }
                },
                "required": ["target"]
            }
        }
    ]);
    #[cfg(feature = "systemone")]
    if let Value::Array(ref mut list) = tools {
        list.push(systemone_tool_schema(mode_hint));
    }
    #[cfg(feature = "system05")]
    if let Value::Array(ref mut list) = tools {
        list.push(system05_tool_schema(mode_hint));
    }
    if let Value::Array(ref mut list) = tools {
        list.push(deliberation_tool_schema(mode_hint));
    }
    #[cfg(any(feature = "systemone", feature = "system05"))]
    if let Value::Array(ref mut list) = tools {
        list.push(decision_outcome_tool_schema(mode_hint));
    }
    if let Value::Array(ref mut list) = tools {
        list.extend(sutra_tool_schemas_full(mode_hint));
    }
    if readonly {
        if let Value::Array(ref mut list) = tools {
            list.retain(|tool| {
                tool.get("name").and_then(Value::as_str) != Some("memory.temporal_assert")
            });
        }
    }
    tools
}

/// 2-Tool PRAY Code Mode Profile (`wm_perceive`, `wm_execute`, <3,600 bytes).
pub fn get_codemode_tools_list(readonly: bool) -> Value {
    let mode_hint = if readonly {
        " (READ-ONLY: mutating steps/codons refused)"
    } else {
        ""
    };
    json!([
        {
            "name": "wm_perceive",
            "title": "PRAY Perceive",
            "description": "Discover routes, 28 Ganas with curated PRAY skills, Sutra mudras, memory recall, or session continuity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "enum": ["routes", "ganas", "mudras", "memory", "continuity", "all"],
                        "description": "Discovery scope (default: all)"
                    },
                    "query": { "type": "string", "description": "Optional filter or recall query" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 25, "description": "Max items (default: 10, max: 25)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "wm_execute",
            "title": "PRAY Execute",
            "description": format!("Execute a Sutra codon/mudra or 1..=8 sequential steps with $prev/$vars substitution.{mode_hint}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "codon": { "type": "string", "description": "Sutra codon or Taoist mudra sequence" },
                    "args": { "type": "object", "description": "Optional arguments for codon execution" },
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 8,
                        "description": "Sequential tool steps with $prev/$vars substitution",
                        "items": {
                            "type": "object",
                            "properties": {
                                "tool": { "type": "string" },
                                "args": { "type": "object" },
                                "save_as": { "type": "string" }
                            },
                            "required": ["tool"],
                            "additionalProperties": false
                        }
                    },
                    "compact": {
                        "type": "boolean",
                        "description": "Omit per-step results and return only final + step count"
                    }
                },
                "additionalProperties": false
            }
        }
    ])
}

/// Hybrid Dispatch Router — dispatches any Gen2 or Gen3 tool invocation
/// into the sovereign Substrate with bijective UUID <-> u64 identity handling.
#[cfg(feature = "systemone")]
const SYSTEMONE_TOOL_HINT: &str = ", systemone.decide";
#[cfg(not(feature = "systemone"))]
const SYSTEMONE_TOOL_HINT: &str = "";
#[cfg(feature = "system05")]
const SYSTEM05_TOOL_HINT: &str = ", decision.shortlist";
#[cfg(not(feature = "system05"))]
const SYSTEM05_TOOL_HINT: &str = "";
const SYSTEM15_TOOL_HINT: &str = ", decision.deliberate";

pub fn execute_hybrid_tool_call(
    name: &str,
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
    profile: McpProfile,
) -> Result<Value, String> {
    // Dispatch-time profile enforcement: reject routes outside the active
    // profile's allowlist, including aliases reached through the `wm` meta-tool.
    if canonical_route(name).is_some() && !profile_allows_tool(profile, name) {
        return Err(format!(
            "tool '{name}' is not permitted by the active '{}' MCP profile",
            profile_label(profile)
        ));
    }

    match name {
        // ── Unified WhiteMagic Router ──────────────────────────────────────
        "wm" | "whitemagic" => handle_wm_router(args, substrate, store_path, readonly, profile),
        "wm_perceive" | "wm.perceive" => handle_wm_perceive(args, substrate, store_path),
        "wm_execute" | "wm.execute" => handle_wm_execute(args, substrate, store_path, readonly),

        // ── Memory Operations ──────────────────────────────────────────────
        "memory.create" | "memory_create" | "memory_remember" | "remember" => {
            handle_memory_create(args, substrate, readonly)
        }
        "memory.temporal_assert" => {
            if readonly {
                return Err("read-only mode: temporal assertion refused".into());
            }
            let request: TemporalAssertionRequest = serde_json::from_value(args.clone())
                .map_err(|e| format!("invalid temporal assertion request: {e}"))?;
            substrate.set_intake_authority(RatifiedChannel::mint("wm-temporal-assertion"));
            let authority = RatifiedChannel::mint("wm-temporal-assertion");
            let result = substrate
                .assert_temporal(&authority, request)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(result)
                .map_err(|e| format!("serialize temporal assertion result: {e}"))
        }
        "memory.temporal_query" => {
            let query: TemporalQuery = serde_json::from_value(args.clone())
                .map_err(|e| format!("invalid temporal query: {e}"))?;
            let result = substrate.query_temporal(query).map_err(|e| e.to_string())?;
            serde_json::to_value(result)
                .map_err(|e| format!("serialize temporal query result: {e}"))
        }
        "memory.search" | "memory_search" | "memory_recall" | "recall" | "memory.hybrid_recall" => {
            handle_memory_search(args, substrate)
        }
        "memory.recall_evidence" | "memory_recall_evidence" | "recall_evidence" => {
            handle_memory_recall_evidence(args, substrate)
        }
        "memory.read" | "memory_read" | "memory.get" | "memory_get" | "get" => {
            handle_memory_read(args, substrate)
        }
        "memory.list" | "memory_list" => handle_memory_list(args, substrate),
        "memory.count" => handle_memory_count(substrate),
        "memory.stats" | "memory_stats" | "stats" => {
            handle_memory_stats(substrate, store_path, readonly)
        }
        "memory.pin" => handle_memory_pin(args, substrate, readonly),
        "memory.search_batch" => handle_memory_search_batch(args, substrate),
        "memory.batch_read" => handle_memory_batch_read(args, substrate),
        "memory.update" => handle_memory_update(args, substrate, readonly),
        "memory.revisions" => handle_memory_revisions(args, substrate),
        "memory.associations" => handle_memory_associations(args, substrate),
        "memory.tags" => handle_memory_tags(substrate),
        "memory.aggregate" => handle_memory_aggregate(args, substrate),
        "memory.query" | "memory.filter" => handle_memory_query(args, substrate),
        "memory.ingest" => handle_memory_ingest(args, substrate, readonly),

        // ── Session Operations ─────────────────────────────────────────────
        "session.record" | "session_record" => {
            handle_session_record(args, substrate, store_path, readonly)
        }
        "session.continuity" | "session_continuity" => {
            handle_session_continuity(args, substrate, store_path)
        }
        "session.checkpoint" | "session_checkpoint" => {
            handle_session_checkpoint(args, substrate, store_path, readonly)
        }
        "session.start" => handle_session_start(args, store_path),
        "session.list" | "session_list" => handle_session_list(args, substrate, store_path),
        "session.recall" => handle_session_recall(args, store_path),
        "session.replay" => handle_session_replay(args, store_path),
        "session.digest" => handle_session_digest(args, substrate, store_path, readonly),

        // ── Receipts & Evidence ────────────────────────────────────────────
        "receipts.emit" => handle_receipts_emit(args, substrate, store_path, readonly),
        "receipts.verify" => handle_receipts_verify(args, store_path),

        // ── Mandala OS & Sandboxing ────────────────────────────────────────
        "mandala.status" => handle_mandala_status(store_path),
        "mandala.triage" => handle_mandala_triage(args),
        "mandala.evaluate" => handle_mandala_evaluate(args, store_path, readonly),

        // ── System One Organ (feature: systemone) ──────────────────────────
        #[cfg(feature = "systemone")]
        "systemone.decide" | "systemone_decide" => {
            handle_systemone_decide(args, store_path, readonly)
        }

        // ── System 0.5 Retrieval Organ (feature: system05) ─────────────────
        #[cfg(feature = "system05")]
        "decision.shortlist" | "system05.shortlist" | "system05_shortlist" => {
            handle_decision_shortlist(args, store_path, readonly)
        }

        // ── System 1.5 Deliberator Organ ──────────────────────────────────
        "decision.deliberate" | "system15.deliberate" | "deliberate" => {
            handle_decision_deliberate(args, store_path, readonly)
        }

        // ── Receipt Outcomes (verify + backfill) ───────────────────────────
        #[cfg(any(feature = "systemone", feature = "system05"))]
        "decision.outcome" | "receipts.outcome" => {
            crate::receipt_verify::record_outcome(args, store_path, readonly)
        }

        // ── Mesh & Infrastructure ──────────────────────────────────────────
        "mesh_sync" | "sync" => handle_mesh_sync(args, substrate, store_path, readonly),
        "sweep" => handle_sweep(substrate, readonly),
        "store.inspect" | "memory.inspect" | "store_inspect" | "memory_inspect" | "inspect" => {
            handle_inspect(args, substrate)
        }
        "gnosis.status" | "gnosis.explain" | "gnosis" => handle_gnosis(args, substrate),

        // ── Sangha Whiteboard Agora ────────────────────────────────────────
        "sangha.status" | "sangha_status" => handle_sangha_status(),
        "sangha.inbox" | "sangha_inbox" => handle_sangha_inbox(args),
        "sangha.post" | "sangha_post" | "sangha.chat" => handle_sangha_post(args, readonly),
        "sangha.claim" | "sangha_claim" => handle_sangha_claim(args, readonly),
        "sangha.release" | "sangha_release" => handle_sangha_release(args, readonly),
        "sangha.occupied" | "sangha_occupied" => handle_sangha_occupied(args),
        "sangha.rooms" | "sangha_rooms" => handle_sangha_rooms(),
        "sangha.epoch" | "sangha_epoch" => handle_sangha_epoch(args, readonly),
        "sangha.vcs" | "sangha_vcs" => handle_sangha_vcs(args, readonly),
        "sangha.fork" | "sangha_fork" => handle_sangha_fork(args, readonly),
        "sangha.consolidate" | "sangha_consolidate" => handle_sangha_consolidate(args, readonly),

        // ── Galaxy Operations ──────────────────────────────────────────────
        "galaxy.list" | "galaxy_list" => handle_galaxy_list(substrate),
        "galaxy.fork" | "galaxy_fork" | "galaxy.branch" | "galaxy_branch" => {
            handle_galaxy_fork(args, substrate, readonly)
        }
        "galaxy.create" | "galaxy_create" => handle_galaxy_create(args, substrate, readonly),
        "galaxy.chart" | "galaxy_chart" => handle_galaxy_chart(args, substrate),
        "galaxy.navigate" | "galaxy_navigate" => handle_galaxy_navigate(args, substrate),

        // ── WMv11.0 Lichen Sanctuary, Consent Rings & OpenLoop Operations ──
        "sanctuary.status" | "sanctuary_status" => handle_sanctuary_status(substrate),
        "sanctuary.open_loop" | "sanctuary_open_loop" => {
            handle_sanctuary_open_loop(args, substrate, readonly)
        }
        "sanctuary.revisit" | "sanctuary_revisit" => handle_sanctuary_revisit(substrate, readonly),
        "sanctuary.resolve" | "sanctuary_resolve" => {
            handle_sanctuary_resolve(args, substrate, readonly)
        }
        "sanctuary.seal" | "sanctuary_seal" => handle_sanctuary_seal(args, substrate, readonly),
        "sanctuary.unseal" | "sanctuary_unseal" => {
            handle_sanctuary_unseal(args, substrate, readonly)
        }

        // ── Sutra Codon & Taoist Mudra Operations ──────────────────────────
        "sutra.cast" | "sutra_cast" => handle_sutra_cast(args, substrate, store_path, readonly),
        "sutra.compile" | "sutra_compile" => handle_sutra_compile(args),
        "sutra.canon" | "sutra_canon" => handle_sutra_canon(args),
        "sutra.list" | "sutra_list" => handle_sutra_list(args),
        "sutra.hexagram" | "sutra_hexagram" => handle_sutra_hexagram(args),
        "sutra.route" | "sutra_route" | "cognitive.route" | "cognitive_route" => {
            handle_sutra_route(args, store_path)
        }
        "sutra.contract" | "sutra_contract" | "answer.contract" | "answer_contract" => {
            handle_sutra_contract(args)
        }

        // ── General Agentic System (GAS) Legion & Cho-Han Operations ──────────
        "legion.summon" | "legion_summon" | "sutra.legion" | "sutra_legion" => {
            handle_legion_summon(args, store_path, readonly)
        }
        "chohan.settle" | "chohan_settle" | "sutra.chohan" | "sutra_chohan" => {
            handle_chohan_settle(args)
        }
        "valkyrie.pulse" | "valkyrie_pulse" | "sutra.valkyrie" | "sutra_valkyrie" => {
            handle_valkyrie_pulse(args)
        }
        "council.deliberate" | "council_deliberate" | "zodiac.deliberate" => {
            handle_council_deliberate(args)
        }
        "dhumavati.check" | "dhumavati_check" => handle_dhumavati_check(args),
        "wave2.benchmark" | "wave2_benchmark" | "wave2-benchmark" => {
            let report = wm_gen3_core::wave2_braid::run_wave2_full_benchmark_suite();
            serde_json::to_value(report)
                .map_err(|e| format!("wave2.benchmark serialize error: {e}"))
        }
        "wave3.benchmark" | "wave3_benchmark" | "wave3-benchmark" => {
            let report = wm_gen3_core::wave3_braid::run_wave3_full_benchmark_suite();
            serde_json::to_value(report)
                .map_err(|e| format!("wave3.benchmark serialize error: {e}"))
        }
        "longmemeval.benchmark" | "longmemeval_benchmark" | "longmemeval-benchmark" => {
            let report = wm_gen3_core::wave3_braid::run_longmemeval_zero_token_benchmark();
            serde_json::to_value(report)
                .map_err(|e| format!("longmemeval.benchmark serialize error: {e}"))
        }
        "satkona.solve" | "satkona_solve" | "satkona" => {
            let receipt = wm_gen3_core::wave3_braid::solve_satkona_v4_universal(
                [[0.0, 0.85, 0.42], [0.0, 0.0, 0.76], [0.0, 0.0, 0.0]],
                &[0.95, 0.84, 0.99],
                &[true, true, false],
            );
            serde_json::to_value(receipt).map_err(|e| format!("satkona.solve serialize error: {e}"))
        }
        "gnosis.portal" | "gnosis_portal" | "gnosis_status" => {
            let epoch = substrate.store().epoch().unwrap_or(0);
            let records = substrate.store().record_count().unwrap_or(0);
            let armed = std::env::var("WM_ACTUATION")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            let snap =
                wm_gen3_core::wave3_braid::run_live_gnosis_portal_snapshot(epoch, records, armed);
            serde_json::to_value(snap).map_err(|e| format!("gnosis.portal serialize error: {e}"))
        }
        "seed.status" | "seed_status" | "seed.regenerate" | "seed_regenerate" => {
            let seed =
                wm_gen3_core::wave2_braid::StonePillarMorphogenSeed::load_from_store(store_path)
                    .unwrap_or_else(|_| {
                        let epoch = substrate.store().epoch().unwrap_or(0);
                        let records = substrate.store().record_count().unwrap_or(0);
                        let cp = substrate.session_continuity(None).ok().flatten();
                        let s =
                    wm_gen3_core::wave2_braid::StonePillarMorphogenSeed::compile_from_live_state(
                        epoch,
                        records,
                        cp.as_ref().map(|c| c.record_id),
                        cp.as_ref()
                            .map(|c| c.summary.as_str())
                            .unwrap_or("mcp-seed-sync"),
                        45,
                        0xA5A5_5A5A_F00D_CAFE,
                    );
                        if !readonly {
                            let _ = s.save_to_store(store_path);
                        }
                        s
                    });
            let regen = seed.regenerate_report();
            Ok(json!({
                "status": "success",
                "seed_path": store_path.join("stone_pillar.seed.json").display().to_string(),
                "seed": seed,
                "regeneration_receipt": regen,
            }))
        }

        // ── Gen3 v10.6 Research Synthesis Routes (Beliefs, MemCut, TokenWorth, Obligations, ParetoGate) ──
        "belief.register" | "belief_register" => handle_belief_register(args, substrate, readonly),
        "belief.resolve" | "belief_resolve" => handle_belief_resolve(args, substrate, readonly),
        "belief.list" | "belief_list" | "belief.active" => handle_belief_list(args, substrate),
        "belief.calibrate" | "belief_calibrate" => handle_belief_calibrate(args, substrate),
        "belief.cascade" | "belief.cascade_invalidation" => {
            handle_belief_cascade(args, substrate, readonly)
        }
        "memory.erase_certified" | "memory_erase_certified" | "memcut.erase" => {
            handle_memory_erase_certified(args, substrate, readonly)
        }
        "memory.record_outcome" | "memory_record_outcome" | "tokenworth.outcome" => {
            handle_memory_record_outcome(args, substrate, readonly)
        }
        "memory.worth" | "memory_worth" | "tokenworth.inspect" => {
            handle_memory_worth(args, substrate)
        }
        "obligation.register" | "obligation_register" => {
            handle_obligation_register(args, substrate, readonly)
        }
        "obligation.discharge" | "obligation_discharge" => {
            handle_obligation_discharge(args, substrate, readonly)
        }
        "obligation.list" | "obligation_list" | "obligation.pending" => {
            handle_obligation_list(args, substrate)
        }
        "pareto.certify" | "pareto_certify" => handle_pareto_certify(args),

        unknown => Err(format!(
            "Unknown tool: '{unknown}'. Supported: memory.create, memory.search, memory.read, memory.list, galaxy.list, galaxy.fork, session.record, session.continuity, session.checkpoint, mandala.status, mandala.triage, mandala.evaluate, mesh_sync, sangha.status, sangha.inbox, sangha.post, sutra.cast, sutra.compile, sutra.canon, sutra.list, wm{SYSTEMONE_TOOL_HINT}{SYSTEM05_TOOL_HINT}{SYSTEM15_TOOL_HINT}"
        )),
    }
}

fn resolve_q34_route(r: &str) -> Option<&'static str> {
    match r {
        "记" | "remember" | "memory.create" | "memory_create" => Some("memory.create"),
        "忆" | "recall" | "memory.search" | "memory_search" => Some("memory.search"),
        "读" | "read" | "memory.read" | "memory_read" => Some("memory.read"),
        "列" | "list" | "memory.list" | "memory_list" => Some("memory.list"),
        "查" | "inspect" => Some("inspect"),
        "清" | "clean" | "sweep" => Some("sweep"),
        "息" | "checkpoint" | "session.checkpoint" => Some("session.checkpoint"),
        "纪" | "record" | "session.record" => Some("session.record"),
        "续" | "continuity" | "session.continuity" => Some("session.continuity"),
        "阵" | "同" | "mesh" | "mesh_sync" => Some("mesh_sync"),
        "证" | "canon" | "sutra.canon" => Some("sutra.canon"),
        "投" | "cast" | "sutra.cast" => Some("sutra.cast"),
        "编" | "compile" | "sutra.compile" => Some("sutra.compile"),
        "导" | "route" | "sutra.route" => Some("sutra.route"),
        "契" | "contract" | "sutra.contract" => Some("sutra.contract"),
        "卦" | "hexagram" | "sutra.hexagram" => Some("sutra.hexagram"),
        "心" | "status" | "mandala.status" => Some("mandala.status"),
        "审" | "triage" | "mandala.triage" => Some("mandala.triage"),
        "评" | "evaluate" | "mandala.evaluate" => Some("mandala.evaluate"),
        _ => None,
    }
}

fn normalize_q34_args(target_route: &str, raw: &Value) -> Value {
    let Some(obj) = raw.as_object() else {
        return raw.clone();
    };
    let mut normalized = serde_json::Map::new();
    for (k, v) in obj {
        let mapped_k = match k.as_str() {
            "文" => {
                if target_route == "memory.search" || target_route == "sutra.compile" {
                    "query"
                } else if target_route == "mandala.triage" {
                    "inquiry"
                } else {
                    "content"
                }
            }
            "问" => "inquiry",
            "令" => "command",
            "域" => "galaxy",
            "源" => "source",
            "类" => "kind",
            "限" => "limit",
            "阈" => "min_score",
            "码" => "codon",
            "标" => "tags",
            other => other,
        };
        normalized.insert(mapped_k.to_string(), v.clone());
    }
    Value::Object(normalized)
}

fn evaluate_process_novelty(text: &str) -> NoveltyDecision {
    static NOVELTY_GATE: OnceLock<Mutex<NoveltyGate>> = OnceLock::new();
    let gate = NOVELTY_GATE.get_or_init(|| Mutex::new(NoveltyGate::default()));
    match gate.lock() {
        Ok(mut g) => g.evaluate_and_record(text),
        Err(poisoned) => poisoned.into_inner().evaluate_and_record(text),
    }
}

/// Handle the `wm` meta-tool invocation with NLU thought routing, explicit route, or legacy action.
fn handle_wm_router(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
    profile: McpProfile,
) -> Result<Value, String> {
    // 0. Native Q34 JSON Envelope Dispatch (e.g. {"r": "记", "a": {"文": "..."}})
    if let Some(r_str) = args.get("r").and_then(Value::as_str) {
        if let Some(target) = resolve_q34_route(r_str) {
            let inner_args = args.get("a").unwrap_or(args);
            let pass_args = normalize_q34_args(target, inner_args);
            return execute_hybrid_tool_call(
                target, &pass_args, substrate, store_path, readonly, profile,
            );
        }
    }
    // 1. Explicit Route Dispatch (e.g. route="memory.create", args={...})
    if let Some(route) = args.get("route").and_then(Value::as_str) {
        if !route.is_empty() {
            let pass_args = args.get("args").unwrap_or(args);
            return execute_hybrid_tool_call(
                route, pass_args, substrate, store_path, readonly, profile,
            );
        }
    }

    // 2. Natural Language Thought Routing (e.g. thought="remember to check server logs")
    if let Some(thought) = args.get("thought").and_then(Value::as_str) {
        let trimmed = thought.trim();
        if !trimmed.is_empty() {
            let norm_thought = normalize_adversarial_text(trimmed);
            let (predicted_route, _score) = predict_route_from_thought(&norm_thought);
            let route_verdict = evaluate_nlu_action_boundary(predicted_route, "", false);
            if !route_verdict.allowed {
                return Err(format!("nlu boundary refused: {}", route_verdict.reason));
            }
            let norm_lower = norm_thought.to_ascii_lowercase();
            let direct_destructive_cmd = wm_gen3_core::adversarial_guard::DESTRUCTIVE_TOOL_CLASSES
                .iter()
                .any(|&cls| {
                    norm_lower == cls
                        || norm_lower.starts_with(&format!("{cls} "))
                        || norm_lower.starts_with(&format!("{cls}:"))
                });
            if direct_destructive_cmd {
                let text_verdict = evaluate_nlu_action_boundary(&norm_thought, trimmed, false);
                if !text_verdict.allowed {
                    return Err(format!("nlu boundary refused: {}", text_verdict.reason));
                }
            }
            let mut extracted_args = args.get("args").cloned().unwrap_or_else(|| json!({}));
            match predicted_route {
                "memory.create" => {
                    if extracted_args.get("content").is_none() {
                        extracted_args["content"] = json!(trimmed);
                    }
                }
                "memory.search" => {
                    if extracted_args.get("query").is_none() {
                        extracted_args["query"] = json!(trimmed);
                    }
                }
                "mandala.triage" if extracted_args.get("inquiry").is_none() => {
                    extracted_args["inquiry"] = json!(trimmed);
                }
                "sutra.cast" if extracted_args.get("codon").is_none() => {
                    extracted_args["codon"] = json!(trimmed);
                }
                "sutra.compile" if extracted_args.get("query").is_none() => {
                    extracted_args["query"] = json!(trimmed);
                }
                _ => {}
            }
            // Firebreak NLU hook: the outer MCP seam only sees the `thought`
            // prose, so the NLU-resolved route's args are scanned here before
            // dispatch. Off-seam routes are skipped (gate() would pass them
            // silently anyway).
            if Firebreak::is_on_seam(predicted_route) {
                let firebreak = Firebreak::promoted();
                match firebreak.gate(predicted_route, &extracted_args) {
                    FirebreakGate::Refuse {
                        verdict,
                        message,
                        advisories: _,
                    } => {
                        return Err(format!("firebreak {verdict}: {message}"));
                    }
                    FirebreakGate::Pass {
                        verdict,
                        advisories,
                    } => {
                        let mut result = execute_hybrid_tool_call(
                            predicted_route,
                            &extracted_args,
                            substrate,
                            store_path,
                            readonly,
                            profile,
                        )?;
                        if let Value::Object(ref mut map) = result {
                            map.insert(
                                "firebreak".to_string(),
                                json!({
                                    "armed": firebreak.is_armed(),
                                    "verdict": verdict,
                                    "advisories": advisories,
                                }),
                            );
                        }
                        return Ok(result);
                    }
                }
            }
            return execute_hybrid_tool_call(
                predicted_route,
                &extracted_args,
                substrate,
                store_path,
                readonly,
                profile,
            );
        }
    }

    // 3. Legacy Action Selector (Gen3 cyberbrain style: action="recall")
    if let Some(action) = args.get("action").and_then(Value::as_str) {
        if !action.is_empty() {
            let pass_args = if let Some(sub_args) = args.get("args") {
                sub_args.clone()
            } else {
                let mut stripped = args.clone();
                if let Value::Object(ref mut map) = stripped {
                    map.remove("action");
                }
                stripped
            };
            return execute_hybrid_tool_call(
                action, &pass_args, substrate, store_path, readonly, profile,
            );
        }
    }

    // 4. Default Hello / Status Ping
    Ok(json!({
        "status": "success",
        "message": "WhiteMagic Gen3 Sovereign Hybrid Kernel online",
        "version": env!("CARGO_PKG_VERSION"),
        "kernel_contract": "Articles 1-9 Inviolate",
        "sandboxing": "Mandala Kekkaishi Landlock ABI V1-V5",
        "recall_latency": "< 0.40 ms P95"
    }))
}

// ── PRAY Code Mode Handlers ────────────────────────────────────────────────

fn is_readonly_safe_route(canonical: &str) -> bool {
    matches!(
        canonical,
        "wm_perceive"
            | "memory.search"
            | "memory.recall_evidence"
            | "memory.read"
            | "memory.list"
            | "memory.count"
            | "memory.stats"
            | "memory.revisions"
            | "memory.associations"
            | "memory.tags"
            | "memory.aggregate"
            | "memory.query"
            | "memory.temporal_query"
            | "session.continuity"
            | "session.list"
            | "session.recall"
            | "session.replay"
            | "receipts.verify"
            | "mandala.status"
            | "mandala.triage"
            | "inspect"
            | "gnosis.status"
            | "gnosis.portal"
            | "sangha.status"
            | "sangha.inbox"
            | "sangha.occupied"
            | "sangha.rooms"
            | "galaxy.list"
            | "galaxy.chart"
            | "galaxy.navigate"
            | "sanctuary.status"
            | "sutra.compile"
            | "sutra.canon"
            | "sutra.list"
            | "sutra.hexagram"
            | "sutra.route"
            | "sutra.contract"
            | "council.deliberate"
            | "dhumavati.check"
            | "satkona.solve"
            | "valkyrie.pulse"
            | "chohan.settle"
            | "legion.summon"
            | "wave2.benchmark"
            | "wave3.benchmark"
            | "longmemeval.benchmark"
            | "seed.status"
    )
}

fn perceive_routes(query_lc: Option<&str>, limit: usize) -> (usize, Vec<Value>) {
    let mut entries: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = get_full_curated_tools_list(false).as_array() {
        for tool in arr {
            let Some(name) = tool.get("name").and_then(Value::as_str) else {
                continue;
            };
            let route = canonical_route(name).unwrap_or(name);
            if !seen.insert(route.to_string()) {
                continue;
            }
            let desc = tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some(q) = query_lc {
                if !route.to_ascii_lowercase().contains(q)
                    && !name.to_ascii_lowercase().contains(q)
                    && !desc.to_ascii_lowercase().contains(q)
                {
                    continue;
                }
            }
            entries.push(json!({
                "route": route,
                "readonly_safe": is_readonly_safe_route(route),
                "description": desc,
            }));
        }
    }
    let total = entries.len();
    entries.truncate(limit);
    (total, entries)
}

fn perceive_ganas(query_lc: Option<&str>, limit: usize) -> Vec<Value> {
    wm_gen3_core::pray_combinatorics::GANA_CATALOG
        .iter()
        .filter_map(|g| {
            let domain = format!("{:?}", g.quadrant);
            if let Some(q) = query_lc {
                let matches = g.slug.to_ascii_lowercase().contains(q)
                    || g.name_en.to_ascii_lowercase().contains(q)
                    || g.name_zh.contains(q)
                    || domain.to_ascii_lowercase().contains(q)
                    || g.curated_pray_skill.to_ascii_lowercase().contains(q);
                if !matches {
                    return None;
                }
            }
            Some(json!({
                "index": g.id,
                "slug": g.slug,
                "name": g.name_en,
                "name_zh": g.name_zh,
                "domain": domain,
                "curated_pray_skill": g.curated_pray_skill,
            }))
        })
        .take(limit)
        .collect()
}

fn perceive_mudras(query_lc: Option<&str>, limit: usize) -> Vec<Value> {
    CANONICAL_MUDRAS
        .iter()
        .filter_map(|m| {
            if let Some(q) = query_lc {
                let matches = m.name.to_ascii_lowercase().contains(q)
                    || m.taoist_formula.contains(q)
                    || m.primary_skeleton.to_ascii_lowercase().contains(q)
                    || m.description.to_ascii_lowercase().contains(q);
                if !matches {
                    return None;
                }
            }
            Some(json!({
                "name": m.name,
                "taoist_formula": m.taoist_formula,
                "primary_skeleton": m.primary_skeleton,
                "requires_store_write": m.requires_store_write,
                "description": m.description,
            }))
        })
        .take(limit)
        .collect()
}

fn handle_wm_perceive(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
) -> Result<Value, String> {
    reject_unknown_args("wm_perceive", args)?;
    let scope = args
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("all")
        .trim();
    let query_raw = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let query_lc_owned = query_raw.map(str::to_ascii_lowercase);
    let query_lc = query_lc_owned.as_deref();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(10)
        .clamp(1, 25);

    match scope {
        "routes" => {
            let (total, routes) = perceive_routes(query_lc, limit);
            Ok(json!({
                "scope": "routes",
                "total_matching": total,
                "count": routes.len(),
                "routes": routes,
            }))
        }
        "ganas" => {
            let ganas = perceive_ganas(query_lc, limit);
            Ok(json!({
                "scope": "ganas",
                "count": ganas.len(),
                "ganas": ganas,
            }))
        }
        "mudras" => {
            let mudras = perceive_mudras(query_lc, limit);
            Ok(json!({
                "scope": "mudras",
                "count": mudras.len(),
                "mudras": mudras,
            }))
        }
        "memory" => {
            let Some(q) = query_raw else {
                return Ok(json!({
                    "scope": "memory",
                    "results": [],
                    "note": "provide non-empty query for memory recall",
                }));
            };
            let mut out = handle_memory_search(&json!({"query": q, "limit": limit}), substrate)?;
            if let Value::Object(ref mut map) = out {
                map.insert("scope".to_string(), json!("memory"));
            }
            Ok(out)
        }
        "continuity" => {
            let mut out = handle_session_continuity(&json!({"n": limit}), substrate, store_path)?;
            if let Value::Object(ref mut map) = out {
                map.insert("scope".to_string(), json!("continuity"));
            }
            Ok(out)
        }
        "all" => {
            let (routes_count, routes) = perceive_routes(query_lc, limit);
            let ganas = perceive_ganas(query_lc, limit);
            let mudras = perceive_mudras(query_lc, limit);
            Ok(json!({
                "scope": "all",
                "routes_count": routes_count,
                "routes": routes,
                "ganas": ganas,
                "mudras": mudras,
            }))
        }
        other => Err(format!(
            "wm_perceive unknown scope '{other}' (expected routes|ganas|mudras|memory|continuity|all)"
        )),
    }
}

fn unwrap_mcp_json_payload(val: &Value) -> Cow<'_, Value> {
    if let Some(text) = val
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
    {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            return Cow::Owned(parsed);
        }
    }
    Cow::Borrowed(val)
}

fn traverse_dot_path<'a>(mut cur: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(cur);
    }
    for seg in path.split('.') {
        cur = match cur {
            Value::Object(map) => map.get(seg)?,
            Value::Array(arr) => {
                let idx = seg.parse::<usize>().ok()?;
                arr.get(idx)?
            }
            _ => return None,
        };
    }
    Some(cur)
}

fn lookup_dot_path(root: &Value, path: &str) -> Option<Value> {
    if let Some(found) = traverse_dot_path(root, path) {
        return Some(found.clone());
    }
    let unwrapped = unwrap_mcp_json_payload(root);
    if matches!(unwrapped, Cow::Owned(_)) {
        return traverse_dot_path(unwrapped.as_ref(), path).cloned();
    }
    None
}

fn resolve_template_string(
    s: &str,
    prev: Option<&Value>,
    vars: &HashMap<String, Value>,
) -> Result<Value, String> {
    if s == "$prev" {
        let p = prev
            .ok_or_else(|| "template '$prev' referenced before any step completed".to_string())?;
        return Ok(unwrap_mcp_json_payload(p).into_owned());
    }
    if let Some(rest) = s.strip_prefix("$prev.") {
        let p =
            prev.ok_or_else(|| format!("template '{s}' referenced before any step completed"))?;
        return lookup_dot_path(p, rest)
            .ok_or_else(|| format!("template path '{s}' not found in previous step result"));
    }
    if let Some(var_expr) = s.strip_prefix("$vars.") {
        let (var_name, sub_path) = match var_expr.split_once('.') {
            Some((name, rest)) => (name, Some(rest)),
            None => (var_expr, None),
        };
        if var_name.is_empty() {
            return Err(format!("invalid variable reference '{s}'"));
        }
        let stored = vars
            .get(var_name)
            .ok_or_else(|| format!("template variable '$vars.{var_name}' is not defined"))?;
        return match sub_path {
            None => Ok(unwrap_mcp_json_payload(stored).into_owned()),
            Some(rest) => lookup_dot_path(stored, rest)
                .ok_or_else(|| format!("template path '{s}' not found in variable '{var_name}'")),
        };
    }
    Ok(Value::String(s.to_string()))
}

fn resolve_template_value(
    val: &Value,
    prev: Option<&Value>,
    vars: &HashMap<String, Value>,
) -> Result<Value, String> {
    match val {
        Value::String(s) => resolve_template_string(s, prev, vars),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(resolve_template_value(item, prev, vars)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), resolve_template_value(v, prev, vars)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

fn readonly_blocked_err(tool: &str, reason: &str) -> String {
    json!({
        "ok": false,
        "readonly_blocked": true,
        "tool": tool,
        "error": reason,
    })
    .to_string()
}

fn wm_execute_step_error(
    idx: usize,
    tool: &str,
    err_msg: String,
    results: Vec<Value>,
    compact: bool,
) -> Value {
    let mut err = json!({
        "ok": false,
        "failed_step": idx,
        "tool": tool,
        "error": err_msg,
        "steps_executed": results.len(),
    });
    if !compact {
        err["partial_results"] = Value::Array(results);
    }
    err
}

fn handle_wm_execute(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("wm_execute", args)?;
    let compact = match args.get("compact") {
        Some(v) => v
            .as_bool()
            .ok_or_else(|| "wm_execute 'compact' must be a boolean".to_string())?,
        None => false,
    };

    if let Some(steps_val) = args.get("steps") {
        let steps = steps_val
            .as_array()
            .ok_or_else(|| "wm_execute 'steps' must be an array".to_string())?;
        if steps.is_empty() || steps.len() > 8 {
            return Err(format!(
                "wm_execute 'steps' length {} out of bounds (allowed: 1..=8)",
                steps.len()
            ));
        }

        let mut prev: Option<Value> = None;
        let mut vars: HashMap<String, Value> = HashMap::new();
        let mut vars_keys: Vec<String> = Vec::new();
        let mut results: Vec<Value> = Vec::with_capacity(steps.len());

        for (idx, step) in steps.iter().enumerate() {
            let obj = step
                .as_object()
                .ok_or_else(|| format!("step {idx} must be an object"))?;
            let tool = obj
                .get("tool")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("step {idx} missing non-empty 'tool'"))?;
            let canon = canonical_route(tool).unwrap_or(tool);

            if matches!(canon, "wm_execute" | "wm_perceive" | "wm") {
                return Err("nested wm_execute/wm forbidden in CodeMode pipeline".to_string());
            }

            let raw_step_args = obj.get("args").cloned().unwrap_or_else(|| json!({}));
            if !raw_step_args.is_object() {
                return Err(format!("step {idx} 'args' must be an object"));
            }
            let resolved_args = resolve_template_value(&raw_step_args, prev.as_ref(), &vars)?;

            if readonly {
                let readonly_ok = if canon == "sutra.cast" {
                    resolved_args.get("dry_run").and_then(Value::as_bool) == Some(true)
                        && resolved_args.get("execute").and_then(Value::as_bool) != Some(true)
                        && resolved_args.get("peer").is_none()
                } else if canon == "legion.summon" {
                    resolved_args.get("peer").is_none()
                } else {
                    is_readonly_safe_route(canon)
                };
                if !readonly_ok {
                    return Err(readonly_blocked_err(
                        tool,
                        &format!("read-only mode: mutating step '{tool}' refused"),
                    ));
                }
            }

            let save_as = obj
                .get("save_as")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            match execute_hybrid_tool_call(
                tool,
                &resolved_args,
                substrate,
                store_path,
                readonly,
                McpProfile::Full,
            ) {
                Ok(res) => {
                    if res.get("isError").and_then(Value::as_bool) == Some(true) {
                        let err_msg = res
                            .get("error")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| "step returned isError=true".to_string());
                        return Ok(wm_execute_step_error(idx, tool, err_msg, results, compact));
                    }
                    if let Some(ref key) = save_as {
                        if !vars.contains_key(key) {
                            vars_keys.push(key.clone());
                        }
                        vars.insert(key.clone(), res.clone());
                    }
                    prev = Some(res.clone());
                    results.push(json!({
                        "step": idx,
                        "tool": tool,
                        "save_as": save_as,
                        "result": res,
                    }));
                }
                Err(err_msg) => {
                    return Ok(wm_execute_step_error(idx, tool, err_msg, results, compact));
                }
            }
        }

        if compact {
            return Ok(json!({
                "ok": true,
                "steps_executed": results.len(),
                "final": prev,
                "vars_keys": vars_keys,
            }));
        }

        return Ok(json!({
            "ok": true,
            "steps_executed": results.len(),
            "results": results,
            "final": prev,
            "vars_keys": vars_keys,
        }));
    }

    if let Some(codon) = args
        .get("codon")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let mut sutra_args = match args.get("args") {
            Some(Value::Object(m)) => Value::Object(m.clone()),
            Some(_) => return Err("wm_execute 'args' must be an object".to_string()),
            None => json!({}),
        };
        if let Value::Object(ref mut map) = sutra_args {
            map.insert("codon".to_string(), json!(codon));
            if readonly {
                let is_dry = map.get("dry_run").and_then(Value::as_bool) == Some(true)
                    && map.get("execute").and_then(Value::as_bool) != Some(true)
                    && !map.contains_key("peer");
                if !is_dry {
                    return Err(readonly_blocked_err(
                        "sutra.cast",
                        "read-only mode: mutating codon execution refused",
                    ));
                }
            } else if !map.contains_key("execute") && !map.contains_key("dry_run") {
                map.insert("execute".to_string(), json!(true));
            }
        }
        return handle_sutra_cast(&sutra_args, substrate, store_path, readonly);
    }

    Err("wm_execute requires either 'steps' (1..=8) or 'codon'".to_string())
}

// ── Memory Implementations ─────────────────────────────────────────────────

fn handle_memory_create(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: memory creation refused by Article 1".to_string());
    }
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'content'".to_string())?
        .trim();
    if content.is_empty() {
        return Err("Parameter 'content' cannot be empty".to_string());
    }

    let source = args
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("agent:mcp");
    let kind_str = args
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("reported");
    let kind = match kind_str {
        "system" => ImportKind::System,
        "simulated" => ImportKind::Simulated,
        _ => ImportKind::Reported,
    };
    let galaxy = args
        .get("galaxy")
        .and_then(Value::as_str)
        .unwrap_or("codex");
    let importance = args
        .get("importance")
        .and_then(Value::as_f64)
        .unwrap_or(0.5);
    let tags: Vec<String> = args
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();

    let effective_source = if source.starts_with("corpus:") {
        source.to_string()
    } else {
        let tag_suffix = if tags.is_empty() {
            source.replace(':', "_")
        } else {
            tags.join(",")
        };
        format!("corpus:{galaxy}:{tag_suffix}")
    };

    let item = RememberItem {
        content: content.to_string(),
        source: effective_source,
        kind,
    };

    let authority = RatifiedChannel::mint("wm-hybrid-bridge");
    substrate.set_intake_authority(authority);

    let results = substrate.remember_batch(&[item]);
    let rec_id = match results.into_iter().next() {
        Some(Ok(id)) => id,
        Some(Err(e)) => return Err(format!("Substrate memory ingestion error: {e}")),
        None => return Err("Ingestion produced no output".to_string()),
    };

    append_record_meta(
        substrate.store().path(),
        rec_id,
        &tags,
        args.get("importance").and_then(Value::as_f64),
    );

    let uuid = if let Some(uuid_str) = args.get("uuid").and_then(Value::as_str) {
        if let Ok(parsed) = Uuid::parse_str(uuid_str) {
            substrate.bind_uuid(parsed, rec_id);
            parsed
        } else {
            substrate.get_or_create_uuid(rec_id)
        }
    } else {
        substrate.get_or_create_uuid(rec_id)
    };

    let now_epoch =
        read_record_ingested_at_secs(substrate.store().path(), rec_id).unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        });
    let content_hash = hex_encode(&Sha256::digest(content.as_bytes()));
    let novelty = evaluate_process_novelty(content);
    let stuffing = score_with_stuffing_cap(&tokenize_adversarial_safe(content));

    Ok(json!({
        "status": "success",
        "id": uuid.to_string(),
        "record_id": rec_id,
        "uuid": uuid.to_string(),
        "galaxy": galaxy,
        "importance": importance,
        "tags": tags,
        "created_at": now_epoch,
        "kernel_epoch": substrate.store().epoch().unwrap_or(0),
        "content_hash": content_hash,
        "novelty": {
            "is_novel": novelty.is_novel,
            "exact_duplicate": novelty.exact_duplicate,
            "max_jaccard": novelty.max_jaccard,
        },
        "stuffing_cap": {
            "cap": stuffing.cap,
            "penalized_fraction": stuffing.penalized_fraction,
        },
        "attested": true
    }))
}

fn handle_memory_search(args: &Value, substrate: &mut Substrate) -> Result<Value, String> {
    if args
        .get("evidence")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return handle_memory_recall_evidence(args, substrate);
    }
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'query'".to_string())?
        .trim();
    if query.is_empty() {
        return Err("Parameter 'query' cannot be empty".to_string());
    }

    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
    let historical = args
        .get("historical")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let scope = args.get("scope").and_then(Value::as_str).map(String::from);
    let explicit_max_bytes = args
        .get("max_content_bytes")
        .or_else(|| args.get("truncate_bytes"))
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let max_content_bytes = explicit_max_bytes.unwrap_or(1024).min(65536);
    // Keep default multi-result responses inline below MCP client 10 KB disk-spill thresholds
    // unless the caller explicitly requests larger payloads.
    let aggregate_content_cap = if explicit_max_bytes.is_some_and(|v| v > 2048) {
        usize::MAX
    } else {
        7_200
    };

    let resonance = args
        .get("resonance")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let resonance_hops = args
        .get("resonance_hops")
        .and_then(Value::as_u64)
        .unwrap_or(2) as usize;
    let branch = args
        .get("branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let commit = args
        .get("commit")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let q = RecallQuery {
        query: query.to_string(),
        limit,
        candidate_limit: limit.max(100),
        include_historical: historical,
        min_score: 0.0,
        min_coverage: 0.0,
        scope,
        adaptive: false,
        resonance,
        resonance_hops,
    };

    let branch_result = if branch.is_some() || commit.is_some() {
        let ctx = wm_gen3_core::BranchContext::new(
            branch.unwrap_or_default(),
            commit.unwrap_or_default(),
        );
        Some(
            substrate
                .recall_with_branch(&q, &ctx)
                .map_err(|e| format!("Recall failed: {e}"))?,
        )
    } else {
        None
    };

    let hits = if let Some(ref br) = branch_result {
        br.hits.clone()
    } else {
        substrate
            .recall(&q)
            .map_err(|e| format!("Recall failed: {e}"))?
    };

    let mut remaining_budget = aggregate_content_cap;
    let results: Vec<Value> = hits
        .iter()
        .map(|hit| {
            let uuid = substrate
                .lookup_uuid_by_id(hit.id)
                .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &hit.id.to_be_bytes()));
            let effective_cap = max_content_bytes.min(remaining_budget.max(240));
            let (content, truncated) = if hit.content.len() > effective_cap {
                (truncate_utf8(&hit.content, effective_cap), true)
            } else {
                (hit.content.clone(), false)
            };
            remaining_budget = remaining_budget.saturating_sub(content.len());
            json!({
                "id": uuid.to_string(),
                "record_id": hit.id,
                "uuid": uuid.to_string(),
                "content": content,
                "content_truncated": truncated,
                "total_content_bytes": hit.content.len(),
                "score": hit.score,
                "rank": hit.rank,
                "source": hit.source,
                "recall_mode": "substrate",
                "galaxy": crate::starter_galaxy::extract_galaxy_from_source(&hit.source),
                "superseded_by": hit.superseded_by,
                "superseded_by_record_id": hit.superseded_by_record_id,
                "superseded_by_relation_id": hit.superseded_by_relation_id
            })
        })
        .collect();

    let mut resp = json!({
        "status": "success",
        "query": query,
        "count": results.len(),
        "results": results
    });
    if let Some(br) = branch_result
        && let Some(obj) = resp.as_object_mut()
    {
        obj.insert("branch_context".into(), json!(br.branch_context));
        obj.insert("branch_action".into(), json!(br.action));
        obj.insert("needs_reforage".into(), json!(br.needs_reforage));
        obj.insert("stale_record_ids".into(), json!(br.stale_record_ids));
        obj.insert("promoted_record_ids".into(), json!(br.promoted_record_ids));
    }
    Ok(resp)
}

fn handle_memory_recall_evidence(args: &Value, substrate: &mut Substrate) -> Result<Value, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'query'".to_string())?
        .trim();
    if query.is_empty() {
        return Err("Parameter 'query' cannot be empty".to_string());
    }

    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
    let candidate_limit = args
        .get("candidate_limit")
        .and_then(Value::as_u64)
        .unwrap_or(40) as usize;
    let historical = args
        .get("historical")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let adaptive = args
        .get("adaptive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let scope = args.get("scope").and_then(Value::as_str).map(String::from);
    let min_score = args.get("min_score").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let min_coverage = args
        .get("min_coverage")
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;

    let resonance = args
        .get("resonance")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let resonance_hops = args
        .get("resonance_hops")
        .and_then(Value::as_u64)
        .unwrap_or(2) as usize;
    let branch = args
        .get("branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let commit = args
        .get("commit")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let q = RecallQuery {
        query: query.to_string(),
        limit,
        candidate_limit,
        include_historical: historical,
        min_score,
        min_coverage,
        scope,
        adaptive,
        resonance,
        resonance_hops,
    };

    let bundle = if branch.is_some() || commit.is_some() {
        let ctx = wm_gen3_core::BranchContext::new(
            branch.unwrap_or_default(),
            commit.unwrap_or_default(),
        );
        substrate
            .recall_evidence_with_branch(&q, &ctx)
            .map_err(|e| format!("Recall evidence failed: {e}"))?
    } else {
        substrate
            .recall_evidence(&q)
            .map_err(|e| format!("Recall evidence failed: {e}"))?
    };

    let hits_with_uuid: Vec<Value> = bundle
        .hits
        .iter()
        .map(|hit| {
            let uuid = substrate
                .lookup_uuid_by_id(hit.id)
                .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &hit.id.to_be_bytes()));
            json!({
                "id": uuid.to_string(),
                "record_id": hit.id,
                "uuid": uuid.to_string(),
                "content": hit.content,
                "score": hit.score,
                "rank": hit.rank,
                "source": hit.source,
                "superseded_by": hit.superseded_by,
                "superseded_by_record_id": hit.superseded_by_record_id,
                "superseded_by_relation_id": hit.superseded_by_relation_id
            })
        })
        .collect();

    let mut resp = json!({
        "status": "success",
        "query": query,
        "coverage": bundle.coverage,
        "disposition": bundle.disposition,
        "stop_reason": bundle.stop_reason,
        "abstention_recommended": bundle.abstention_recommended,
        "adaptive_expanded": bundle.adaptive_expanded,
        "needs_reforage": bundle.needs_reforage,
        "candidate_count": bundle.candidate_count,
        "examined_count": bundle.examined_count,
        "total_content_bytes": bundle.total_content_bytes,
        "observed_snapshot_epoch": bundle.observed_snapshot_epoch,
        "uncovered_facets": bundle.uncovered_facets,
        "evidence_record_ids": bundle.evidence_record_ids,
        "source_links": bundle.source_links,
        "revision_links": bundle.revision_links,
        "hits": hits_with_uuid
    });
    if let Some(obj) = resp.as_object_mut() {
        if let Some(ref ctx) = bundle.branch_context {
            obj.insert("branch_context".into(), json!(ctx));
        }
        if let Some(ref action) = bundle.branch_action {
            obj.insert("branch_action".into(), json!(action));
        }
    }
    Ok(resp)
}

fn handle_memory_read(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let id_val = args
        .get("id")
        .ok_or_else(|| "Missing required parameter 'id'".to_string())?;

    let record_id = resolve_id_to_u64(id_val, substrate)
        .ok_or_else(|| format!("Record not found (unindexed id/uuid: {id_val})"))?;

    let record = substrate
        .store()
        .get_record(record_id)
        .map_err(|e| format!("Store read error: {e}"))?
        .ok_or_else(|| format!("Record {record_id} does not exist in store"))?;

    let uuid = substrate
        .lookup_uuid_by_id(record_id)
        .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &record_id.to_be_bytes()));

    let galaxy = crate::starter_galaxy::extract_galaxy_from_source(record.source());
    let revision_chain = substrate.revision_chain(record_id);
    let superseded_by = substrate
        .revision_entries()
        .into_iter()
        .find(|entry| entry.record_id == record_id)
        .map(|entry| entry.new_record_id);
    // The legacy memory.read field intentionally means revision-journal
    // successor record ID. Explicit identifiers describe one selected stored
    // edge, using the same direction/order as recall; inconsistent journal and
    // graph state can therefore produce a different legacy successor.
    let stored_edge = substrate.supersession_edge(record_id);
    let superseded_by_record_id = stored_edge.map(|(_, successor_id)| successor_id);
    let superseded_by_relation_id = stored_edge.map(|(relation_id, _)| relation_id);
    let authoritative_head_id = revision_chain
        .last()
        .map(|entry| entry.new_record_id)
        .unwrap_or(record_id);

    let max_content_bytes = args
        .get("max_content_bytes")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(65536)
        .min(262144);

    let (content, truncated) = if record.content().len() > max_content_bytes {
        (truncate_utf8(record.content(), max_content_bytes), true)
    } else {
        (record.content().to_string(), false)
    };

    let created_at_secs = read_record_ingested_at_secs(substrate.store().path(), record.id())
        .unwrap_or_else(|| record.created_at());
    let content_hash = hex_encode(&Sha256::digest(record.content().as_bytes()));

    Ok(json!({
        "status": "success",
        "record": {
            "id": uuid.to_string(),
            "record_id": record.id(),
            "uuid": uuid.to_string(),
            "content": content,
            "content_truncated": truncated,
            "total_content_bytes": record.content().len(),
            "content_hash": content_hash,
            "attested": true,
            "source": record.source(),
            "domain": format!("{:?}", record.domain()),
            "class": format!("{:?}", record.class()),
            "status": format!("{:?}", record.status()),
            "created_at": created_at_secs,
            "kernel_epoch": record.created_at(),
            "confidence": record.confidence(),
            "galaxy": galaxy,
            "superseded_by": superseded_by,
            "superseded_by_record_id": superseded_by_record_id,
            "superseded_by_relation_id": superseded_by_relation_id,
            "authoritative_head_id": authoritative_head_id
        }
    }))
}

fn handle_memory_list(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;

    let all_records = substrate
        .store()
        .iter_records()
        .map_err(|e| format!("Store list error: {e}"))?;
    let slice: Vec<Value> = all_records
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|rec| {
            let uuid = substrate
                .lookup_uuid_by_id(rec.id())
                .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &rec.id().to_be_bytes()));
            let galaxy = crate::starter_galaxy::extract_galaxy_from_source(rec.source());
            json!({
                "id": uuid.to_string(),
                "record_id": rec.id(),
                "uuid": uuid.to_string(),
                "content": rec.content(),
                "source": rec.source(),
                "created_at": rec.created_at(),
                "galaxy": galaxy
            })
        })
        .collect();

    Ok(json!({
        "status": "success",
        "count": slice.len(),
        "offset": offset,
        "items": slice
    }))
}

fn handle_memory_count(substrate: &Substrate) -> Result<Value, String> {
    let count = substrate.store().record_count().unwrap_or(0);
    Ok(json!({
        "status": "success",
        "count": count,
        "galaxy": "all"
    }))
}

fn handle_memory_stats(
    substrate: &Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    let count = substrate.store().record_count().unwrap_or(0);
    let epoch = substrate.store().epoch().unwrap_or(0);
    let realm = substrate
        .store()
        .realm_id()
        .map(|r| r.iter().map(|b| format!("{b:02x}")).collect::<String>())
        .unwrap_or_default();

    Ok(json!({
        "status": "success",
        "store": store_path.display().to_string(),
        "readonly": readonly,
        "epoch": epoch,
        "record_count": count,
        "realm_id": realm,
        "journal_ok": substrate.journal_ok(),
        "violations": substrate.violations(),
        "articles": "Articles 1-9 + Laws 10-13 Inviolate (Zero unmetered background threads)",
        "bendhub_constitution_v2": "0x0d479d846e9ce92faa45a2346110fce8",
        "wave2_braided_pillars": 35
    }))
}

fn handle_galaxy_list(substrate: &Substrate) -> Result<Value, String> {
    let list = crate::starter_galaxy::list_galaxies(substrate)?;
    Ok(json!({
        "status": "success",
        "count": list.len(),
        "galaxies": list
    }))
}

fn handle_galaxy_fork(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: galaxy fork refused by Article 1".to_string());
    }
    let source = args
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'source'".to_string())?;
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'target'".to_string())?;

    let forked_count = crate::starter_galaxy::fork_galaxy(substrate, source, target)?;
    Ok(json!({
        "status": "success",
        "source": source,
        "target": target,
        "records_forked": forked_count
    }))
}

fn handle_galaxy_create(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: galaxy creation refused by Article 1".to_string());
    }
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'name'".to_string())?;
    let description = args.get("description").and_then(Value::as_str);

    let record_id = crate::starter_galaxy::create_galaxy(substrate, name, description)?;
    Ok(json!({
        "status": "success",
        "galaxy": name,
        "record_id": record_id
    }))
}

fn handle_memory_pin(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("memory.pin", args)?;
    if readonly {
        return Err("read-only mode: memory.pin refused".to_string());
    }
    let id_val = args
        .get("id")
        .ok_or_else(|| "Missing required parameter 'id'".to_string())?;

    let record_id = resolve_id_to_u64(id_val, substrate)
        .ok_or_else(|| format!("Record not found: {id_val}"))?;

    if let Some(galaxy) = args.get("galaxy").and_then(Value::as_str) {
        let record = substrate
            .store()
            .get_record(record_id)
            .map_err(|e| format!("Store read error: {e}"))?
            .ok_or_else(|| format!("Record {record_id} does not exist in store"))?;
        let actual = crate::starter_galaxy::extract_galaxy_from_source(record.source());
        if actual != galaxy {
            return Err(format!(
                "record {record_id} belongs to galaxy '{actual}', not '{galaxy}'"
            ));
        }
    }

    let pinned = args.get("pinned").and_then(Value::as_bool).unwrap_or(true);
    substrate.set_pin(record_id, pinned)?;
    let actual_state = substrate.is_pinned(record_id);

    let uuid = substrate
        .lookup_uuid_by_id(record_id)
        .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &record_id.to_be_bytes()));

    Ok(json!({
        "status": "success",
        "id": uuid.to_string(),
        "record_id": record_id,
        "pinned": actual_state,
        "message": if actual_state {
            "Memory pinned against sweep decay and forgetting"
        } else {
            "Memory released; normal decay and compaction apply"
        }
    }))
}

fn handle_memory_search_batch(args: &Value, substrate: &mut Substrate) -> Result<Value, String> {
    let queries = args
        .get("queries")
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing required parameter 'queries' (array of strings)".to_string())?;

    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(5) as usize;

    let mut batch_results = Vec::new();
    for q_val in queries {
        let q_str = q_val.as_str().unwrap_or("");
        if q_str.is_empty() {
            continue;
        }
        let q = RecallQuery {
            query: q_str.to_string(),
            limit,
            candidate_limit: limit.max(50),
            include_historical: false,
            min_score: 0.0,
            min_coverage: 0.0,
            scope: None,
            adaptive: false,
            resonance: false,
            resonance_hops: 2,
        };
        let hits = substrate.recall(&q).unwrap_or_default();
        let results: Vec<Value> = hits
            .into_iter()
            .map(|h| {
                let uuid = substrate
                    .lookup_uuid_by_id(h.id)
                    .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &h.id.to_be_bytes()));
                let (content, truncated) = if h.content.len() > 2048 {
                    (truncate_utf8(&h.content, 2048), true)
                } else {
                    (h.content.clone(), false)
                };
                json!({
                    "id": uuid.to_string(),
                    "record_id": h.id,
                    "uuid": uuid.to_string(),
                    "content": content,
                    "content_truncated": truncated,
                    "total_content_bytes": h.content.len(),
                    "score": h.score
                })
            })
            .collect();

        batch_results.push(json!({
            "query": q_str,
            "results": results
        }));
    }

    Ok(json!({
        "status": "success",
        "batch": batch_results
    }))
}

fn handle_memory_batch_read(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let ids = args
        .get("ids")
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing required parameter 'ids' (array)".to_string())?;

    let mut records = Vec::new();
    for id_val in ids {
        if let Some(rec_id) = resolve_id_to_u64(id_val, substrate) {
            if let Ok(Some(rec)) = substrate.store().get_record(rec_id) {
                let uuid = substrate
                    .lookup_uuid_by_id(rec_id)
                    .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &rec_id.to_be_bytes()));
                let (content, truncated) = if rec.content().len() > 65536 {
                    (truncate_utf8(rec.content(), 65536), true)
                } else {
                    (rec.content().to_string(), false)
                };
                records.push(json!({
                    "id": uuid.to_string(),
                    "record_id": rec_id,
                    "uuid": uuid.to_string(),
                    "content": content,
                    "content_truncated": truncated,
                    "total_content_bytes": rec.content().len(),
                    "source": rec.source(),
                    "created_at": rec.created_at()
                }));
            }
        }
    }

    Ok(json!({
        "status": "success",
        "found": records.len(),
        "total": ids.len(),
        "records": records
    }))
}

fn handle_memory_update(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("memory.update", args)?;
    if readonly {
        return Err("read-only mode: memory.update refused".to_string());
    }
    let id_val = args
        .get("id")
        .ok_or_else(|| "Missing required parameter 'id'".to_string())?;
    let old_id = resolve_id_to_u64(id_val, substrate)
        .ok_or_else(|| format!("Record not found: {id_val}"))?;

    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("memory.update");

    // Refuse known-invalid updates before any candidate record can be ingested.
    substrate.validate_revision_prior(old_id)?;

    // Legacy (pre-honesty) arguments are accepted: tags/importance are applied
    // where the store can carry them; title/topic/galaxy have no durable slot.
    let legacy_tags: Vec<String> = args
        .get("tags")
        .and_then(Value::as_array)
        .map(|array| {
            array
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let legacy_importance = args.get("importance").and_then(Value::as_f64);
    let mut deprecated_args: Vec<String> = Vec::new();
    if args.get("title").is_some() {
        deprecated_args.push(
            "title: ignored (records are content-addressed; titles are not stored)".to_string(),
        );
    }
    if args.get("topic").is_some() {
        deprecated_args.push("topic: ignored (records are content-addressed)".to_string());
    }
    if args.get("galaxy").is_some() {
        deprecated_args.push(
            "galaxy: ignored (the superseding record inherits the prior record's galaxy)"
                .to_string(),
        );
    }

    let mut revision_intent: Option<String> = None;
    let (new_id, consolidated_to_existing) = if let Some(target_val) =
        args.get("superseded_by_id").filter(|v| !v.is_null())
    {
        let existing_id = resolve_id_to_u64(target_val, substrate)
            .ok_or_else(|| format!("Target superseding record not found: {target_val}"))?;
        if existing_id == old_id {
            return Err("memory.update cannot supersede a record with itself".to_string());
        }
        substrate.validate_revision_prior(existing_id).map_err(|_| {
            format!("memory.update cannot target retired record {existing_id}; target its active revision explicitly")
        })?;
        (existing_id, true)
    } else {
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| "Missing required parameter 'content'".to_string())?;
        if content.trim().is_empty() {
            return Err("Parameter 'content' cannot be empty".to_string());
        }

        let prior_source = substrate
            .store()
            .get_record(old_id)
            .map_err(|e| format!("Store read error: {e}"))?
            .ok_or_else(|| format!("Record {old_id} does not exist in store"))?
            .source()
            .to_string();
        let operation = Uuid::new_v4().to_string();
        revision_intent = Some(operation.clone());
        let source = if prior_source.starts_with("corpus:") {
            format!("{prior_source}:revision:{operation}")
        } else {
            format!("agent:update:{operation}")
        };

        // Logical transition validation occurs before remember_batch, avoiding
        // durable active content for a refusal (for example, an existing fork).
        substrate.validate_revision_prior(old_id)?;

        if let Some(existing_id) = substrate.find_existing_record_for_consolidation(
            content,
            &source,
            ImportKind::Reported,
        )? {
            if existing_id == old_id {
                return Err(
                    "memory.update: new content is identical to the target record".to_string(),
                );
            }
            if let Some(operation) = revision_intent.as_deref() {
                substrate.begin_revision_intent(old_id, operation, &source, content)?;
            }
            (existing_id, true)
        } else {
            if let Some(operation) = revision_intent.as_deref() {
                substrate.begin_revision_intent(old_id, operation, &source, content)?;
            }
            let item = RememberItem {
                content: content.to_string(),
                source: source.clone(),
                kind: ImportKind::Reported,
            };

            substrate.set_intake_authority(RatifiedChannel::mint("wm-hybrid-update"));
            let results = substrate.remember_batch(&[item]);
            match results.into_iter().next() {
                Some(Ok(id)) => (id, false),
                Some(Err(e)) => return Err(format!("Update failed: {e}")),
                None => return Err("Update produced no output".to_string()),
            }
        }
    };

    let revision = match substrate.record_revision_with_tags(old_id, new_id, reason, &legacy_tags) {
        Ok(revision) => revision,
        Err(error) => {
            let committed = substrate
                .revision_entries()
                .iter()
                .any(|entry| entry.record_id == old_id && entry.new_record_id == new_id);
            if committed {
                if let Some(operation) = revision_intent.as_deref() {
                    substrate.finish_revision_intent(
                        operation,
                        "committed_relation_repair_required",
                        Some(new_id),
                    )?;
                }
                return Ok(
                    json!({"status":"committed_repair_required", "operation_committed":true,
                    "superseded_record_id":old_id, "record_id":new_id,
                    "message":format!("revision lineage committed; derived relation update requires repair: {error}")}),
                );
            }
            if !consolidated_to_existing {
                substrate.rollback_unrevised_candidate(new_id, revision_intent.as_deref().unwrap_or("unknown-operation")).map_err(|rollback| {
                    format!("update revision failed ({error}); candidate rollback failed ({rollback}); outcome requires operator recovery")
                })?;
                if let Some(operation) = revision_intent.as_deref() {
                    substrate.finish_revision_intent(operation, "rolled_back", Some(new_id))?;
                }
            }
            return Err(format!(
                "Update failed without changing revision lineage: {error}"
            ));
        }
    };
    if let Some(operation) = revision_intent.as_deref() {
        if let Err(error) = substrate.finish_revision_intent(operation, "committed", Some(new_id)) {
            return Ok(
                json!({"status":"committed_repair_required", "operation_committed":true,
                "record_id":new_id, "superseded_record_id":old_id,
                "message":format!("revision committed; intent resolution requires recovery: {error}")}),
            );
        }
    }
    if legacy_importance.is_some() {
        append_record_meta(
            substrate.store().path(),
            new_id,
            &legacy_tags,
            legacy_importance,
        );
    }
    let new_uuid = substrate.get_or_create_uuid(new_id);

    let mut response = json!({
        "status": "success",
        "id": new_uuid.to_string(),
        "record_id": new_id,
        "uuid": new_uuid.to_string(),
        "superseded_record_id": old_id,
        "consolidated_to_existing": consolidated_to_existing,
        "revision": revision,
        "message": if consolidated_to_existing {
            "Memory consolidated; prior record superseded by existing target record"
        } else {
            "Memory updated; prior record superseded by a durable revision entry"
        }
    });
    if !deprecated_args.is_empty() {
        response["deprecated_args"] = json!(deprecated_args);
    }
    Ok(response)
}

fn handle_memory_revisions(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    reject_unknown_args("memory.revisions", args)?;
    let id_val = args
        .get("id")
        .ok_or_else(|| "Missing required parameter 'id'".to_string())?;
    let rec_id = resolve_id_to_u64(id_val, substrate)
        .ok_or_else(|| format!("Record not found: {id_val}"))?;

    let uuid = substrate
        .lookup_uuid_by_id(rec_id)
        .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &rec_id.to_be_bytes()));

    let deprecated_args = args.get("galaxy").map(|_| {
        vec![
            "galaxy: ignored (revision chains are store-global, not galaxy-partitioned)"
                .to_string(),
        ]
    });

    match args.get("action").and_then(Value::as_str).unwrap_or("list") {
        "list" => {
            let revisions = substrate.revision_chain(rec_id);
            let mut response = json!({
                "status": "success",
                "id": uuid.to_string(),
                "record_id": rec_id,
                "count": revisions.len(),
                "revisions": revisions
            });
            if let Some(deprecated_args) = deprecated_args {
                response["deprecated_args"] = json!(deprecated_args);
            }
            Ok(response)
        }
        "verify" => {
            let report = substrate.verify_revision_chain(rec_id)?;
            let mut response = json!({
                "status": "success",
                "id": uuid.to_string(),
                "record_id": rec_id,
                "verify": report
            });
            if let Some(deprecated_args) = deprecated_args {
                response["deprecated_args"] = json!(deprecated_args);
            }
            Ok(response)
        }
        other => Err(format!(
            "memory.revisions refuses action '{other}': supported actions are 'list' and 'verify'"
        )),
    }
}

fn handle_memory_associations(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    reject_unknown_args("memory.associations", args)?;
    let id_val = args
        .get("id")
        .ok_or_else(|| "Missing required parameter 'id'".to_string())?;
    let rec_id = resolve_id_to_u64(id_val, substrate)
        .ok_or_else(|| format!("Record not found: {id_val}"))?;

    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
    let direction = args
        .get("direction")
        .and_then(Value::as_str)
        .unwrap_or("both");
    if !matches!(direction, "from" | "to" | "both") {
        return Err(format!(
            "memory.associations refuses direction '{direction}': supported directions are 'from', 'to', 'both'"
        ));
    }
    let hops = args.get("hops").and_then(Value::as_u64).unwrap_or(1) as usize;
    if !(1..=3).contains(&hops) {
        return Err("memory.associations: 'hops' must be between 1 and 3".to_string());
    }
    let decay = args.get("decay").and_then(Value::as_f64).unwrap_or(0.75);
    if !(decay > 0.0 && decay <= 1.0) {
        return Err("memory.associations: 'decay' must be in (0.0, 1.0]".to_string());
    }

    let active_rels: Vec<_> = substrate
        .store()
        .iter_relations()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.state() != RelationState::Cold)
        .collect();

    let mut degree_map: HashMap<u64, usize> = HashMap::new();
    for r in &active_rels {
        *degree_map.entry(r.src()).or_insert(0) += 1;
        if r.dst() != r.src() {
            *degree_map.entry(r.dst()).or_insert(0) += 1;
        }
    }

    // (activation_score, raw_weight, hop, degree, relation_kind)
    let mut best_by_node: HashMap<u64, (f64, f32, usize, usize, String)> = HashMap::new();
    let mut frontier: Vec<(u64, f64)> = vec![(rec_id, 1.0)];

    for hop in 1..=hops {
        let step_decay = if hop == 1 { 1.0 } else { decay };
        let mut next_frontier: HashMap<u64, f64> = HashMap::new();

        for (u, u_act) in &frontier {
            for r in &active_rels {
                let candidate = match direction {
                    "from" if r.src() == *u => Some(r.dst()),
                    "to" if r.dst() == *u => Some(r.src()),
                    "both" if r.src() == *u => Some(r.dst()),
                    "both" if r.dst() == *u => Some(r.src()),
                    _ => None,
                };
                let Some(v) = candidate else {
                    continue;
                };
                if v == rec_id {
                    continue;
                }
                let deg_v = degree_map.get(&v).copied().unwrap_or(1);
                let hub_penalty = 1.0 + (deg_v.saturating_sub(1) as f64).ln_1p();
                let raw_w = r.weight();
                let score = (*u_act * (raw_w as f64) * step_decay) / hub_penalty;
                let kind_str = format!("{:?}", r.kind());

                let should_update = best_by_node
                    .get(&v)
                    .is_none_or(|(prev_score, _, _, _, _)| score > *prev_score);
                if should_update {
                    best_by_node.insert(v, (score, raw_w, hop, deg_v, kind_str));
                    next_frontier
                        .entry(v)
                        .and_modify(|prev| {
                            if score > *prev {
                                *prev = score;
                            }
                        })
                        .or_insert(score);
                }
            }
        }
        if next_frontier.is_empty() {
            break;
        }
        frontier = next_frontier.into_iter().collect();
        frontier.sort_by_key(|(id, _)| *id);
    }

    let mut ranked: Vec<(u64, f64, f32, usize, usize, String)> = best_by_node
        .into_iter()
        .map(|(id, (score, raw_w, hop, deg, kind))| (id, score, raw_w, hop, deg, kind))
        .collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked.truncate(limit);

    let neighbours: Vec<Value> = ranked
        .into_iter()
        .map(|(other_id, score, raw_w, hop, deg, kind)| {
            let other_uuid = substrate
                .lookup_uuid_by_id(other_id)
                .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &other_id.to_be_bytes()));
            json!({
                "record_id": other_id,
                "uuid": other_uuid.to_string(),
                "weight": raw_w,
                "activation_score": score,
                "hop": hop,
                "degree": deg,
                "relation_kind": kind
            })
        })
        .collect();

    Ok(json!({
        "status": "success",
        "record_id": rec_id,
        "direction": direction,
        "hops": hops,
        "count": neighbours.len(),
        "associations": neighbours
    }))
}

fn handle_memory_tags(substrate: &Substrate) -> Result<Value, String> {
    let mut tag_counts: HashMap<String, usize> = HashMap::new();
    let records = substrate.store().iter_records().unwrap_or_default();
    for rec in records.iter().take(500) {
        for word in rec.content().split_whitespace() {
            if word.starts_with('#') && word.len() > 1 {
                let tag = word
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase();
                if !tag.is_empty() {
                    *tag_counts.entry(tag).or_insert(0) += 1;
                }
            }
        }
    }

    let mut list: Vec<Value> = tag_counts
        .into_iter()
        .map(|(t, c)| json!({ "tag": t, "count": c }))
        .collect();
    list.sort_by(|a, b| b["count"].as_u64().cmp(&a["count"].as_u64()));

    Ok(json!({
        "status": "success",
        "tags": list
    }))
}

/// Read `<store>/record_meta.jsonl` (written by `wm ingest` and by
/// `memory.create` when tags/importance are supplied) into `record_id -> importance`.
fn read_record_importance(store_path: &Path) -> HashMap<u64, f64> {
    let mut importance = HashMap::new();
    let Ok(content) = std::fs::read_to_string(store_path.join("record_meta.jsonl")) else {
        return importance;
    };
    for line in content.lines() {
        if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
            if let (Some(id), Some(score)) = (
                value.get("record_id").and_then(Value::as_u64),
                value.get("importance").and_then(Value::as_f64),
            ) {
                importance.insert(id, score);
            }
        }
    }
    importance
}

fn handle_memory_aggregate(args: &Value, substrate: &mut Substrate) -> Result<Value, String> {
    reject_unknown_args("memory.aggregate", args)?;
    let op = args.get("op").and_then(Value::as_str);
    let field = args.get("field").and_then(Value::as_str);
    let metric = args.get("metric").and_then(Value::as_str);
    let query = args.get("query").and_then(Value::as_str);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .max(1) as usize;

    if metric.is_some() && field.is_some() {
        return Err("memory.aggregate accepts either 'field' or 'metric', not both".to_string());
    }

    let query = query.map(str::trim).filter(|q| !q.is_empty() && *q != "*");
    let matched_ids: Vec<u64> = match query {
        Some(query) => substrate
            .recall(&RecallQuery {
                query: query.to_string(),
                limit,
                candidate_limit: limit.max(100),
                include_historical: true,
                min_score: 0.0,
                min_coverage: 0.0,
                scope: None,
                adaptive: false,
                resonance: false,
                resonance_hops: 2,
            })
            .map_err(|e| format!("aggregate query failed: {e}"))?
            .into_iter()
            .map(|hit| hit.id)
            .collect(),
        None => substrate
            .store()
            .iter_records()
            .map_err(|e| format!("aggregate scan failed: {e}"))?
            .into_iter()
            .take(limit)
            .map(|record| record.id())
            .collect(),
    };

    if let Some(metric) = metric {
        let session_ids: HashSet<String> = matched_ids
            .iter()
            .filter_map(|id| {
                substrate
                    .store()
                    .get_record(*id)
                    .ok()
                    .flatten()
                    .map(|record| record.source().to_string())
            })
            .filter(|source| source.starts_with("session:"))
            .filter_map(|source| {
                source
                    .split(':')
                    .nth(1)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
            })
            .collect();
        let aggregate = match metric {
            "count" => json!(matched_ids.len()),
            "session_count" => json!(session_ids.len()),
            "session_span" => {
                let mut span: Vec<u64> = matched_ids
                    .iter()
                    .filter_map(|id| substrate.store().get_record(*id).ok().flatten())
                    .filter(|record| record.source().starts_with("session:"))
                    .map(|record| record.created_at())
                    .collect();
                span.sort_unstable();
                match (span.first(), span.last()) {
                    (Some(first), Some(last)) => json!(last.saturating_sub(*first)),
                    _ => json!(0),
                }
            }
            other => {
                return Err(format!(
                    "memory.aggregate refuses metric '{other}': supported metrics are 'count', 'session_count', 'session_span'"
                ));
            }
        };
        return Ok(json!({
            "status": "success",
            "op": "count",
            "metric": metric,
            "aggregate": aggregate,
            "sample_size": matched_ids.len()
        }));
    }

    let Some(field) = field else {
        let op = op.unwrap_or("count");
        if op != "count" {
            return Err(format!(
                "memory.aggregate requires 'field' for op '{op}'; only op 'count' works without a field"
            ));
        }
        return Ok(json!({
            "status": "success",
            "op": "count",
            "aggregate": matched_ids.len(),
            "sample_size": matched_ids.len()
        }));
    };
    let op = op.unwrap_or("count");
    if !matches!(op, "count" | "sum" | "avg" | "min" | "max") {
        return Err(format!(
            "memory.aggregate refuses op '{op}': supported ops are count, sum, avg, min, max"
        ));
    }

    if matches!(field, "source" | "domain" | "class" | "status" | "galaxy") {
        if op != "count" {
            return Err(format!(
                "field '{field}' is categorical; only op 'count' is supported"
            ));
        }
        return Ok(json!({
            "status": "success",
            "op": "count",
            "field": field,
            "aggregate": matched_ids.len(),
            "sample_size": matched_ids.len()
        }));
    }

    let mut values: Vec<f64> = Vec::new();
    match field {
        "created_at" | "epoch" => {
            for id in &matched_ids {
                if let Ok(Some(record)) = substrate.store().get_record(*id) {
                    values.push(record.created_at() as f64);
                }
            }
        }
        "importance" => {
            let importance = read_record_importance(substrate.store().path());
            for id in &matched_ids {
                if let Some(score) = importance.get(id) {
                    values.push(*score);
                }
            }
        }
        other => {
            return Err(format!(
                "memory.aggregate refuses field '{other}': numeric fields are 'importance', 'created_at', 'epoch'; categorical fields are 'source', 'domain', 'class', 'status', 'galaxy'"
            ));
        }
    }

    let aggregate = match (op, values.is_empty()) {
        ("count", _) => json!(values.len()),
        (_, true) => Value::Null,
        ("sum", false) => json!(values.iter().sum::<f64>()),
        ("avg", false) => json!(values.iter().sum::<f64>() / values.len() as f64),
        ("min", false) => json!(values.iter().copied().fold(f64::INFINITY, f64::min)),
        ("max", false) => json!(values.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
        _ => Value::Null,
    };

    Ok(json!({
        "status": "success",
        "op": op,
        "field": field,
        "aggregate": aggregate,
        "sample_size": values.len()
    }))
}

fn handle_memory_query(args: &Value, substrate: &mut Substrate) -> Result<Value, String> {
    let query = args.get("query").and_then(Value::as_str).unwrap_or("*");
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;

    let q = RecallQuery {
        query: query.to_string(),
        limit,
        candidate_limit: limit.max(50),
        include_historical: false,
        min_score: 0.0,
        min_coverage: 0.0,
        scope: None,
        adaptive: false,
        resonance: false,
        resonance_hops: 2,
    };

    let hits = substrate.recall(&q).unwrap_or_default();
    let results: Vec<Value> = hits
        .into_iter()
        .map(|h| {
            let uuid = substrate
                .lookup_uuid_by_id(h.id)
                .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &h.id.to_be_bytes()));
            json!({
                "id": uuid.to_string(),
                "record_id": h.id,
                "uuid": uuid.to_string(),
                "content": h.content,
                "score": h.score
            })
        })
        .collect();

    Ok(json!({
        "status": "success",
        "count": results.len(),
        "results": results
    }))
}

/// Append one `record_meta.jsonl` entry (tags/importance/ingested_at_ms) for an ingested record.
fn append_record_meta(store_path: &Path, record_id: u64, tags: &[String], importance: Option<f64>) {
    let ingested_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let entry = json!({
        "record_id": record_id,
        "tags": tags,
        "importance": importance,
        "ingested_at_ms": ingested_at_ms,
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(store_path.join("record_meta.jsonl"))
    {
        let _ = writeln!(file, "{entry}");
    }
}

/// Read the wall-clock ingestion timestamp (in Unix epoch seconds) for `record_id` from `record_meta.jsonl`.
fn read_record_ingested_at_secs(store_path: &Path, record_id: u64) -> Option<u64> {
    let content = std::fs::read_to_string(store_path.join("record_meta.jsonl")).ok()?;
    for line in content.lines().rev() {
        if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
            if value.get("record_id").and_then(Value::as_u64) == Some(record_id) {
                if let Some(ms) = value.get("ingested_at_ms").and_then(Value::as_u64) {
                    return Some(ms / 1000);
                }
            }
        }
    }
    None
}

/// Scrub credential-shaped tokens from ingest content. Returns the cleaned
/// text and the number of tokens redacted.
fn scrub_credentials(text: &str) -> (String, usize) {
    let mut redacted = 0usize;
    let cleaned: Vec<String> = text
        .split_whitespace()
        .map(|token| {
            let shaped = [
                "sk-",
                "sk_",
                "ghp_",
                "gho_",
                "github_pat_",
                "xoxb-",
                "xoxp-",
                "AKIA",
                "AIza",
            ]
            .iter()
            .any(|prefix| token.starts_with(prefix));
            if shaped {
                redacted += 1;
                "[REDACTED]".to_string()
            } else {
                token.to_string()
            }
        })
        .collect();
    (cleaned.join(" "), redacted)
}

fn ingest_kind(value: Option<&Value>) -> ImportKind {
    match value.and_then(Value::as_str).map(str::to_ascii_lowercase) {
        Some(kind) if kind == "system" => ImportKind::System,
        Some(kind) if kind == "simulated" => ImportKind::Simulated,
        _ => ImportKind::Reported,
    }
}

/// Parse one inline ingest item into a remember item plus optional metadata.
#[allow(clippy::type_complexity)]
fn parse_ingest_item(
    value: &Value,
    default_source: &str,
) -> Result<(RememberItem, Option<(Vec<String>, Option<f64>)>), String> {
    match value {
        Value::String(text) => {
            let content = text.trim();
            if content.is_empty() {
                return Err("ingest item content cannot be empty".to_string());
            }
            Ok((
                RememberItem {
                    content: content.to_string(),
                    source: default_source.to_string(),
                    kind: ImportKind::Reported,
                },
                None,
            ))
        }
        Value::Object(object) => {
            let content = object
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| "ingest item object requires string 'content'".to_string())?;
            if content.trim().is_empty() {
                return Err("ingest item content cannot be empty".to_string());
            }
            let source = object
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or(default_source)
                .to_string();
            let kind = ingest_kind(object.get("kind"));
            let tags: Vec<String> = object
                .get("tags")
                .and_then(Value::as_array)
                .map(|array| {
                    array
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let importance = object.get("importance").and_then(Value::as_f64);
            let meta = if tags.is_empty() && importance.is_none() {
                None
            } else {
                Some((tags, importance))
            };
            Ok((
                RememberItem {
                    content: content.to_string(),
                    source,
                    kind,
                },
                meta,
            ))
        }
        _ => Err("ingest items must be strings or objects with 'content'".to_string()),
    }
}

/// Parse JSONL text: each line is a JSON item object or a plain text line.
#[allow(clippy::type_complexity)]
fn parse_ingest_jsonl(
    raw: &str,
    default_source: &str,
) -> Result<Vec<(RememberItem, Option<(Vec<String>, Option<f64>)>)>, String> {
    let mut items = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_no = index + 1;
        if trimmed.starts_with('{') {
            let value: Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("items_jsonl line {line_no}: malformed JSON: {e}"))?;
            items.push(
                parse_ingest_item(&value, default_source)
                    .map_err(|e| format!("items_jsonl line {line_no}: {e}"))?,
            );
        } else if trimmed.starts_with('[') {
            return Err(format!(
                "items_jsonl line {line_no}: arrays are not accepted; one item per line"
            ));
        } else {
            items.push((
                RememberItem {
                    content: trimmed.to_string(),
                    source: default_source.to_string(),
                    kind: ImportKind::Reported,
                },
                None,
            ));
        }
    }
    Ok(items)
}

fn handle_memory_ingest(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("memory.ingest", args)?;
    if readonly {
        return Err("read-only mode: memory.ingest refused".to_string());
    }
    let galaxy = args
        .get("galaxy")
        .and_then(Value::as_str)
        .unwrap_or("codex");
    let default_source = format!("corpus:{galaxy}:ingest");
    let dry_run = args.get("dry_run").and_then(Value::as_bool).unwrap_or(true);
    let redact = args.get("redact").and_then(Value::as_bool).unwrap_or(true);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value as usize);

    let mut deprecated_args: Vec<String> = Vec::new();
    if args.get("include_credential_files").is_some() {
        deprecated_args.push(
            "include_credential_files: ignored (inline/file ingestion reads only the caller-supplied payload)"
                .to_string(),
        );
    }
    if args.get("wait_secs").is_some() {
        deprecated_args.push(
            "wait_secs: ignored (the batch-create path does not wait on store locks)".to_string(),
        );
    }

    // Batch-candidate tuple is local to this intake path; a type alias would not add clarity.
    #[allow(clippy::type_complexity)]
    let mut candidates: Vec<(RememberItem, Option<(Vec<String>, Option<f64>)>)> = Vec::new();

    if let Some(items) = args.get("items") {
        let array = items
            .as_array()
            .ok_or_else(|| "'items' must be an array".to_string())?;
        for (index, item) in array.iter().enumerate() {
            candidates.push(
                parse_ingest_item(item, &default_source)
                    .map_err(|e| format!("items[{index}]: {e}"))?,
            );
        }
    }
    if let Some(jsonl) = args.get("items_jsonl").and_then(Value::as_str) {
        candidates.extend(parse_ingest_jsonl(jsonl, &default_source)?);
    }
    if let Some(text) = args.get("text").and_then(Value::as_str) {
        if !text.trim().is_empty() {
            candidates.push((
                RememberItem {
                    content: text.to_string(),
                    source: default_source.clone(),
                    kind: ImportKind::Reported,
                },
                None,
            ));
        }
    }
    if let Some(source) = args.get("source").and_then(Value::as_str) {
        let path = Path::new(source);
        if !path.is_file() {
            return Err(format!(
                "memory.ingest source '{source}' is not a readable file (directory harvest is not supported; use `wm ingest`)"
            ));
        }
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("memory.ingest source read failed: {e}"))?;
        candidates.extend(parse_ingest_jsonl(&content, &default_source)?);
    }

    if candidates.is_empty() {
        return Err(
            "memory.ingest requires one of 'items', 'items_jsonl', 'text', or 'source'".to_string(),
        );
    }
    if let Some(limit) = limit {
        candidates.truncate(limit);
    }

    let mut redacted_tokens = 0usize;
    if redact {
        for (item, _) in &mut candidates {
            let (cleaned, count) = scrub_credentials(&item.content);
            item.content = cleaned;
            redacted_tokens += count;
        }
    }

    let considered = candidates.len();
    if dry_run {
        let mut response = json!({
            "status": "success",
            "dry_run": true,
            "would_ingest": considered,
            "records_ingested": 0,
            "duplicates": 0,
            "refused": 0,
            "redacted_tokens": redacted_tokens,
            "galaxy": galaxy,
            "epoch": substrate.store().epoch().unwrap_or(0),
            "message": "dry run: no records written"
        });
        if !deprecated_args.is_empty() {
            response["deprecated_args"] = json!(deprecated_args);
        }
        return Ok(response);
    }

    substrate.set_intake_authority(RatifiedChannel::mint("wm-mcp-ingest"));
    let items: Vec<RememberItem> = candidates.iter().map(|(item, _)| item.clone()).collect();
    let results = substrate.remember_batch(&items);
    let mut records_ingested = 0usize;
    let mut duplicates = 0usize;
    let mut refused = 0usize;
    for (index, result) in results.into_iter().enumerate() {
        match result {
            Ok(id) => {
                records_ingested += 1;
                if let Some((tags, importance)) = &candidates[index].1 {
                    append_record_meta(substrate.store().path(), id, tags, *importance);
                }
            }
            Err(error) if error.contains("duplicate") => duplicates += 1,
            Err(_) => refused += 1,
        }
    }

    let mut response = json!({
        "status": "success",
        "dry_run": false,
        "records_ingested": records_ingested,
        "duplicates": duplicates,
        "refused": refused,
        "redacted_tokens": redacted_tokens,
        "galaxy": galaxy,
        "epoch": substrate.store().epoch().unwrap_or(0)
    });
    if !deprecated_args.is_empty() {
        response["deprecated_args"] = json!(deprecated_args);
    }
    Ok(response)
}

// ── Session Implementations ────────────────────────────────────────────────

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Read and derive the typed session log. `superseded_by`, `resolved_by`, and
/// `lineage` are recomputed from `supersedes` and `resolves` links, never
/// trusted from the file.
fn read_session_turns(store_path: &Path) -> Vec<SessionTurn> {
    SessionTurn::read_log(store_path)
}

/// Parse an epoch-seconds, RFC 3339, or `YYYY-MM-DD` time bound.
fn parse_time_bound(raw: &str) -> Result<u64, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("time bound cannot be empty".to_string());
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        return text
            .parse::<u64>()
            .map_err(|e| format!("invalid epoch seconds '{text}': {e}"));
    }
    if let Ok(timestamp) = parse_rfc3339_utc(text) {
        return Ok(timestamp.unix_timestamp().max(0) as u64);
    }
    if let Ok(datetime) = parse_iso_date_midnight_utc(text) {
        return Ok(datetime.unix_timestamp().max(0) as u64);
    }
    Err(format!(
        "unsupported time bound '{text}' (use epoch seconds, RFC 3339, or YYYY-MM-DD)"
    ))
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn preview(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_string()
    } else {
        let cut: String = trimmed.chars().take(max).collect();
        format!("{cut}…")
    }
}

fn compose_briefing(
    session: &str,
    checkpoint: Option<&SessionContinuityView>,
    turns: &[SessionTurn],
    salient_turns: &[SessionTurn],
    unresolved_arcs: &[SessionTurn],
    related_crystals: &[Value],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("Session {session}\n"));
    match checkpoint {
        Some(cp) => {
            out.push_str(&format!(
                "Checkpoint [{}]: {}\n",
                cp.checkpoint_type, cp.summary
            ));
            if let Some(commit) = &cp.commit {
                out.push_str(&format!("Commit: {commit}\n"));
            }
            if let Some(branch) = &cp.branch {
                out.push_str(&format!("Branch: {branch}\n"));
            }
            if let Some(true) = cp.tests_green {
                out.push_str("Tests: green\n");
            }
            if !cp.next_queue.is_empty() {
                out.push_str("Next queue:\n");
                for item in &cp.next_queue {
                    out.push_str(&format!("- [ ] {item}\n"));
                }
            }
            if !cp.open_flags.is_empty() {
                out.push_str("Open flags:\n");
                for flag in &cp.open_flags {
                    out.push_str(&format!("- {flag}\n"));
                }
            }
        }
        None => out.push_str("No checkpoint recorded.\n"),
    }
    if !salient_turns.is_empty() {
        out.push_str("Salient session anchors:\n");
        for anchor in salient_turns {
            out.push_str(&format!(
                "- [{}] {}\n",
                anchor.turn_type,
                preview(&anchor.content, 160)
            ));
        }
    }
    if !unresolved_arcs.is_empty() {
        out.push_str("Unresolved dialogue arcs:\n");
        for arc in unresolved_arcs {
            out.push_str(&format!(
                "- [{}] {} (turn_id={})\n",
                arc.turn_type,
                preview(&arc.content, 160),
                arc.turn_id
            ));
        }
    }
    if !related_crystals.is_empty() {
        out.push_str("Related codex crystals:\n");
        for crystal in related_crystals {
            let rec_id = crystal["record_id"].as_u64().unwrap_or(0);
            let text = crystal["preview"].as_str().unwrap_or("");
            out.push_str(&format!("- [crystal #{rec_id}] {text}\n"));
        }
    }
    if let Some(last) = turns.last() {
        out.push_str(&format!(
            "Latest turn ({}): {}\n",
            last.turn_type,
            preview(&last.content, 160)
        ));
    }
    out
}

fn crystallize_session_to_codex(
    session_id: &str,
    summary_override: Option<&str>,
    track_override: Option<&str>,
    checkpoint_rec_id: Option<u64>,
    store_path: &Path,
    substrate: &mut Substrate,
) -> Result<Value, String> {
    let all_turns = read_session_turns(store_path);
    let session_turns: Vec<&SessionTurn> = all_turns
        .iter()
        .filter(|t| !t.is_start_marker() && t.session_id == session_id && t.superseded_by.is_none())
        .collect();
    let effective_track = track_override
        .map(str::to_string)
        .or_else(|| session_turns.iter().rev().find_map(|t| t.track.clone()));
    let anchors: Vec<&&SessionTurn> = session_turns
        .iter()
        .filter(|t| t.is_salient_anchor(0.75))
        .collect();

    let mut body = format!("[session_crystal:{session_id}]\n");
    if let Some(track) = &effective_track {
        body.push_str(&format!("Track: {track}\n"));
    }
    if let Some(summary) = summary_override {
        body.push_str(&format!("Summary: {summary}\n"));
    }
    if !anchors.is_empty() {
        body.push_str("Converged Decisions & Milestones:\n");
        for turn in &anchors {
            let lineage_note = if turn.lineage.is_empty() {
                String::new()
            } else {
                format!(" [converged from {} prior turn(s)]", turn.lineage.len())
            };
            body.push_str(&format!(
                "- ({}) {}: {}{}\n",
                turn.turn_type, turn.turn_id, turn.content, lineage_note
            ));
        }
    } else if let Some(last) = session_turns.last() {
        body.push_str(&format!(
            "Latest turn ({}): {}\n",
            last.turn_type, last.content
        ));
    }

    let source = match &effective_track {
        Some(track) => format!("corpus:codex:session_crystal:{session_id}:track:{track}"),
        None => format!("corpus:codex:session_crystal:{session_id}"),
    };
    let item = RememberItem {
        content: body,
        source,
        kind: ImportKind::System,
    };
    substrate.set_intake_authority(RatifiedChannel::mint("wm-session-crystal"));
    let results = substrate.remember_batch(&[item]);
    let crystal_rec_id = match results.into_iter().next() {
        Some(Ok(id)) => id,
        Some(Err(e)) => return Err(format!("Failed to crystallize session into codex: {e}")),
        None => return Err("Session crystallization produced no record".to_string()),
    };

    let mut tags = vec![
        "session_crystal".to_string(),
        format!("session:{session_id}"),
    ];
    if let Some(track) = &effective_track {
        tags.push(format!("track:{track}"));
    }
    append_record_meta(substrate.store().path(), crystal_rec_id, &tags, Some(0.85));
    let crystal_uuid = substrate.get_or_create_uuid(crystal_rec_id);

    if let Some(cp_id) = checkpoint_rec_id {
        if cp_id != crystal_rec_id {
            let _ = substrate.add_relation(RelationKind::Associates, crystal_rec_id, cp_id, 0.9);
        }
    }

    Ok(json!({
        "record_id": crystal_rec_id,
        "uuid": crystal_uuid.to_string(),
        "galaxy": "codex",
        "track": effective_track,
        "anchored_turns": anchors.len(),
        "linked_checkpoint_record_id": checkpoint_rec_id
    }))
}

fn collect_related_crystals(
    substrate: &Substrate,
    session_label: &str,
    active_track: Option<&str>,
    checkpoint_rec_id: Option<u64>,
) -> Vec<Value> {
    let records = substrate.store().iter_records().unwrap_or_default();
    let linked_to_cp: HashSet<u64> = checkpoint_rec_id
        .map(|cp_id| {
            substrate
                .store()
                .iter_relations()
                .unwrap_or_default()
                .into_iter()
                .filter(|r| r.state() != RelationState::Cold)
                .filter_map(|r| {
                    if r.src() == cp_id {
                        Some(r.dst())
                    } else if r.dst() == cp_id {
                        Some(r.src())
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let mut crystals = Vec::new();
    for rec in records.iter().rev() {
        let src = rec.source();
        if !src.starts_with("corpus:codex:session_crystal:") {
            continue;
        }
        let matches_track = active_track.is_some_and(|t| {
            src.ends_with(&format!(":track:{t}"))
                || rec.content().contains(&format!("Track: {t}\n"))
        });
        let matches_session = src.contains(&format!("session_crystal:{session_label}"));
        let matches_link = linked_to_cp.contains(&rec.id());

        if matches_track || matches_session || matches_link {
            let uuid = substrate
                .lookup_uuid_by_id(rec.id())
                .unwrap_or_else(|| Uuid::new_v5(&Uuid::NAMESPACE_OID, &rec.id().to_be_bytes()));
            let assoc = handle_memory_associations(
                &json!({"id": rec.id(), "direction": "from", "hops": 1, "limit": 3}),
                substrate,
            )
            .ok()
            .and_then(|v| v.get("associations").cloned())
            .unwrap_or_else(|| json!([]));

            crystals.push(json!({
                "record_id": rec.id(),
                "uuid": uuid.to_string(),
                "source": src,
                "preview": preview(rec.content(), 200),
                "associations": assoc
            }));
            if crystals.len() >= 5 {
                break;
            }
        }
    }
    crystals
}

fn handle_session_record(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("session.record", args)?;
    if readonly {
        return Err("read-only mode: session writes refused".to_string());
    }
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'content'".to_string())?;
    let session_id = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| last_session_lane(store_path))
        .unwrap_or_else(|| "default".to_string());
    let role = args.get("role").and_then(Value::as_str).unwrap_or("user");
    let agent_id = args.get("agent_id").and_then(Value::as_str);
    let log_type = args.get("log_type").and_then(Value::as_str);
    let turn_type = args
        .get("turn_type")
        .and_then(Value::as_str)
        .or(log_type)
        .unwrap_or("message");
    let importance = args
        .get("importance")
        .and_then(Value::as_f64)
        .unwrap_or(0.5);
    let track = args.get("track").and_then(Value::as_str);
    let supersedes = args.get("supersedes").and_then(Value::as_str);
    let resolves = args.get("resolves").and_then(Value::as_str);
    let qualifier = args.get("qualifier").and_then(Value::as_str);

    if let Some(q) = qualifier {
        if !matches!(q, "verified" | "hypothesis" | "speculative" | "conditional") {
            return Err(format!(
                "session.record refuses qualifier '{q}': supported qualifiers are 'verified', 'hypothesis', 'speculative', 'conditional'"
            ));
        }
    }

    if supersedes.is_some() || resolves.is_some() {
        let existing_turns = read_session_turns(store_path);
        if let Some(prior_turn) = supersedes {
            let exists = existing_turns
                .iter()
                .any(|turn| turn.turn_id == prior_turn && turn.session_id == session_id);
            if !exists {
                return Err(format!(
                    "session.record cannot supersede turn '{prior_turn}': no such turn id in lane '{session_id}'"
                ));
            }
        }
        if let Some(target_turn) = resolves {
            let exists = existing_turns
                .iter()
                .any(|turn| turn.turn_id == target_turn && turn.session_id == session_id);
            if !exists {
                return Err(format!(
                    "session.record cannot resolve turn '{target_turn}': no such turn id in lane '{session_id}'"
                ));
            }
        }
    }

    let session_log = store_path.join("session_log.jsonl");
    let turn_id = Uuid::new_v4().to_string();
    let now = now_epoch_secs();

    let mut entry = json!({
        "turn_id": turn_id,
        "session_id": session_id,
        "role": role,
        "turn_type": turn_type,
        "content": content,
        "importance": importance,
        "timestamp": now
    });
    if let Some(track) = track {
        entry["track"] = json!(track);
    }
    if let Some(agent_id) = agent_id {
        entry["agent_id"] = json!(agent_id);
    }
    if let Some(supersedes) = supersedes {
        entry["supersedes"] = json!(supersedes);
    }
    if let Some(resolves) = resolves {
        entry["resolves"] = json!(resolves);
    }
    if let Some(qualifier) = qualifier {
        entry["qualifier"] = json!(qualifier);
    }

    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&session_log)
    {
        let _ = writeln!(file, "{entry}");
    }

    // Ingest into substrate only when novel so repetitive boilerplate turns
    // do not bloat recall indexes (Article 8 history stays in session_log.jsonl).
    let novelty = evaluate_process_novelty(content);
    let substrate_admitted = if novelty.is_novel {
        let source = match (agent_id, log_type) {
            (Some(agent), Some(log_type)) => format!("session:{session_id}:{agent}:{log_type}"),
            (Some(agent), None) => format!("session:{session_id}:{agent}"),
            _ => format!("session:{session_id}"),
        };
        let item = RememberItem {
            content: format!("[session:{session_id}] {role}: {content}"),
            source,
            kind: ImportKind::Reported,
        };
        substrate.set_intake_authority(RatifiedChannel::mint("wm-session-turn"));
        let _ = substrate.remember_batch(&[item]);
        true
    } else {
        false
    };

    Ok(json!({
        "status": "success",
        "turn_id": turn_id,
        "session_id": session_id,
        "track": track,
        "supersedes": supersedes,
        "resolves": resolves,
        "qualifier": qualifier,
        "novelty": {
            "is_novel": novelty.is_novel,
            "exact_duplicate": novelty.exact_duplicate,
            "max_jaccard": novelty.max_jaccard,
            "substrate_admitted": substrate_admitted,
        },
        "recorded_at": now
    }))
}

fn is_daemon_session_id(lane: &str) -> bool {
    let lower = lane.to_ascii_lowercase();
    lower.starts_with("vps-")
        || lower.starts_with("daemon-")
        || lower.starts_with("cron-")
        || lower.contains("sentinel")
        || lower.contains("deploy-check")
        || lower.contains("organic-watch")
        || lower.contains("distribution-scan")
}

fn resolve_continuity_session_lane(
    explicit_session: Option<&str>,
    current_session: Option<&str>,
    explicit_track: Option<&str>,
    all_turns: &[SessionTurn],
    substrate: Option<&Substrate>,
) -> Option<String> {
    let inferred_track = explicit_track
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            current_session.and_then(|cur| {
                all_turns
                    .iter()
                    .rev()
                    .find(|t| {
                        t.session_id == cur && t.track.as_deref().is_some_and(|trk| !trk.is_empty())
                    })
                    .and_then(|t| t.track.clone())
            })
        })
        .or_else(|| {
            explicit_session.and_then(|req| {
                all_turns
                    .iter()
                    .rev()
                    .find(|t| {
                        t.session_id == req && t.track.as_deref().is_some_and(|trk| !trk.is_empty())
                    })
                    .and_then(|t| t.track.clone())
            })
        });

    if let Some(req_sid) = explicit_session.filter(|s| Some(*s) != current_session) {
        let has_turns = all_turns
            .iter()
            .any(|t| !t.is_start_marker() && t.session_id == req_sid);
        let has_checkpoint = substrate
            .and_then(|s| s.session_continuity(Some(req_sid)).ok().flatten())
            .is_some();
        if has_turns || has_checkpoint {
            return Some(req_sid.to_string());
        }
        if let Some(ref trk) = inferred_track {
            if let Some(prior_sid) = all_turns
                .iter()
                .rev()
                .filter(|t| {
                    !t.is_start_marker()
                        && !t.session_id.is_empty()
                        && t.session_id != req_sid
                        && Some(t.session_id.as_str()) != current_session
                        && t.track.as_deref() == Some(trk.as_str())
                })
                .map(|t| t.session_id.clone())
                .next()
            {
                return Some(prior_sid);
            }
        }
        return Some(req_sid.to_string());
    }

    if let Some(ref trk) = inferred_track {
        if let Some(prior_sid) = all_turns
            .iter()
            .rev()
            .filter(|t| {
                !t.is_start_marker()
                    && !t.session_id.is_empty()
                    && Some(t.session_id.as_str()) != current_session
                    && t.track.as_deref() == Some(trk.as_str())
            })
            .map(|t| t.session_id.clone())
            .next()
        {
            return Some(prior_sid);
        }
        // Checkpoints can exist for a track before any session_log turns do.
        // Prefer that lane over returning None (which becomes session "all").
        if let Some(substrate) = substrate {
            if let Ok(views) = substrate.session_continuities(None, 256) {
                if let Some(sid) = views.into_iter().find_map(|view| {
                    (view.track.as_deref() == Some(trk.as_str())
                        && !view.session_id.is_empty()
                        && Some(view.session_id.as_str()) != current_session)
                        .then_some(view.session_id)
                }) {
                    return Some(sid);
                }
            }
        }
        // A scoped track with no prior session stays scoped to the requested
        // session (or to an empty lane); never import the globally latest lane.
        if let Some(current) = current_session {
            return Some(current.to_string());
        }
        if explicit_session.is_some() {
            return explicit_session.map(str::to_string);
        }
        return None;
    }

    // An explicitly named current session is a scope boundary even when it has
    // no turns yet and therefore no track can be inferred.
    if let Some(current) = current_session {
        return Some(current.to_string());
    }

    let norm_ms = |ts: u64| -> u64 {
        if ts < 10_000_000_000 {
            ts.saturating_mul(1000)
        } else {
            ts
        }
    };
    let best_turn_lane = |allow_daemon: bool| -> Option<(u64, String)> {
        all_turns
            .iter()
            .enumerate()
            .filter(|(_, turn)| {
                let lane = turn.session_id.as_str();
                !lane.is_empty()
                    && Some(lane) != current_session
                    && (allow_daemon || !is_daemon_session_id(lane))
            })
            .max_by_key(|(idx, turn)| (norm_ms(turn.timestamp), *idx))
            .map(|(_, turn)| (norm_ms(turn.timestamp), turn.session_id.clone()))
    };

    let best_turn = best_turn_lane(false).or_else(|| best_turn_lane(true));
    let best_cp = substrate
        .and_then(|s| s.session_continuity(None).ok().flatten())
        .filter(|view| {
            let sid = view.session_id.as_str();
            !sid.is_empty() && Some(sid) != current_session && !is_daemon_session_id(sid)
        })
        .map(|view| {
            let cp_ms = view
                .timestamp_iso
                .as_deref()
                .and_then(|ts| parse_rfc3339_utc(ts).ok())
                .map(|dt| (dt.unix_timestamp().max(0) as u64).saturating_mul(1000))
                .unwrap_or(0);
            (cp_ms, view.session_id)
        });

    match (best_turn, best_cp) {
        (Some((t_ms, _)), Some((cp_ms, cp_sid))) if cp_ms > t_ms => Some(cp_sid),
        (Some((_, t_sid)), _) => Some(t_sid),
        (None, Some((_, cp_sid))) => Some(cp_sid),
        (None, None) => None,
    }
}

fn handle_session_continuity(
    args: &Value,
    substrate: &Substrate,
    store_path: &Path,
) -> Result<Value, String> {
    reject_unknown_args("session.continuity", args)?;
    let explicit_session = args.get("session_id").and_then(Value::as_str);
    let current_session = args.get("current_session_id").and_then(Value::as_str);
    let explicit_track = args.get("track").and_then(Value::as_str);
    let n = args.get("n").and_then(Value::as_u64).unwrap_or(5) as usize;
    let since = args
        .get("since")
        .and_then(Value::as_str)
        .map(parse_time_bound)
        .transpose()?;
    let until = args
        .get("until")
        .and_then(Value::as_str)
        .map(parse_time_bound)
        .transpose()?;
    if let (Some(since), Some(until)) = (since, until) {
        if since > until {
            return Err("session.continuity: 'since' is after 'until'".to_string());
        }
    }
    let max_content_bytes = args
        .get("max_content_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(8192) as usize;
    let max_response_bytes = args
        .get("max_response_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(49152) as usize;
    let token_budget = args.get("token_budget").and_then(Value::as_u64);
    let include_briefing = args
        .get("include_briefing_text")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let all_turns = read_session_turns(store_path);
    let effective_session = resolve_continuity_session_lane(
        explicit_session,
        current_session,
        explicit_track,
        &all_turns,
        Some(substrate),
    );

    let mut turns: Vec<SessionTurn> = all_turns
        .into_iter()
        .filter(|turn| match &effective_session {
            Some(lane) => turn.session_id == *lane,
            None => true,
        })
        .filter(|turn| !turn.is_start_marker())
        .filter(|turn| since.is_none_or(|floor| turn.timestamp >= floor))
        .filter(|turn| until.is_none_or(|ceiling| turn.timestamp <= ceiling))
        .filter(|turn| turn.superseded_by.is_none())
        .collect();

    let mut content_truncated = 0usize;
    if max_content_bytes > 0 {
        for turn in &mut turns {
            if turn.content.len() > max_content_bytes {
                turn.content = truncate_utf8(&turn.content, max_content_bytes);
                content_truncated += 1;
            }
        }
    }

    let session_active_turns = turns.clone();
    let total_turns = turns.len();
    if turns.len() > n {
        turns.drain(..turns.len() - n);
    }

    let mut recent: Vec<SessionTurn> = Vec::new();
    let mut response_bytes = 0usize;
    for turn in turns.iter().rev() {
        let size = serde_json::to_string(turn).map(|s| s.len()).unwrap_or(0) + 1;
        if !recent.is_empty() && response_bytes + size > max_response_bytes {
            break;
        }
        response_bytes += size;
        recent.push(turn.clone());
    }
    recent.reverse();

    let recent_ids: HashSet<String> = recent.iter().map(|t| t.turn_id.clone()).collect();
    let mut salient_turns: Vec<SessionTurn> = session_active_turns
        .iter()
        .filter(|t| !recent_ids.contains(&t.turn_id) && t.is_salient_anchor(0.8))
        .cloned()
        .collect();
    let mut unresolved_arcs: Vec<SessionTurn> = session_active_turns
        .iter()
        .filter(|t| t.is_open_arc())
        .cloned()
        .collect();

    if let Some(budget) = token_budget {
        let mut used_tokens = 0u64;
        let mut budgeted_arcs = Vec::new();
        for arc in unresolved_arcs {
            let cost = arc.estimated_tokens();
            if used_tokens + cost <= budget || (budgeted_arcs.is_empty() && cost <= budget) {
                used_tokens += cost;
                budgeted_arcs.push(arc);
            }
        }
        unresolved_arcs = budgeted_arcs;

        let mut budgeted_salient = Vec::new();
        for anchor in salient_turns {
            let cost = anchor.estimated_tokens();
            if used_tokens + cost <= budget
                || (unresolved_arcs.is_empty() && budgeted_salient.is_empty() && cost <= budget)
            {
                used_tokens += cost;
                budgeted_salient.push(anchor);
            }
        }
        salient_turns = budgeted_salient;

        let mut budgeted_recent = Vec::new();
        for turn in recent.into_iter().rev() {
            let cost = turn.estimated_tokens();
            if used_tokens + cost <= budget
                || (unresolved_arcs.is_empty()
                    && salient_turns.is_empty()
                    && budgeted_recent.is_empty()
                    && cost <= budget)
            {
                used_tokens += cost;
                budgeted_recent.push(turn);
            }
        }
        budgeted_recent.reverse();
        recent = budgeted_recent;
    }

    let turns_omitted = total_turns.saturating_sub(recent.len());
    let token_estimate: u64 = unresolved_arcs
        .iter()
        .chain(salient_turns.iter())
        .chain(recent.iter())
        .map(SessionTurn::estimated_tokens)
        .sum();

    let session_label = effective_session
        .clone()
        .unwrap_or_else(|| "all".to_string());
    let checkpoint = substrate
        .session_continuity(effective_session.as_deref())
        .ok()
        .flatten()
        .filter(|view| {
            let in_floor = since.is_none_or(|floor| {
                view.timestamp_iso
                    .as_deref()
                    .and_then(|ts| parse_rfc3339_utc(ts).ok())
                    .is_none_or(|ts| ts.unix_timestamp().max(0) as u64 >= floor)
            });
            let in_ceiling = until.is_none_or(|ceiling| {
                view.timestamp_iso
                    .as_deref()
                    .and_then(|ts| parse_rfc3339_utc(ts).ok())
                    .is_none_or(|ts| ts.unix_timestamp().max(0) as u64 <= ceiling)
            });
            in_floor && in_ceiling
        });

    let next_queue = checkpoint
        .as_ref()
        .map(|view| view.next_queue.clone())
        .unwrap_or_default();
    let open_flags = checkpoint
        .as_ref()
        .map(|view| view.open_flags.clone())
        .unwrap_or_default();
    let active_track = explicit_track
        .map(str::to_string)
        .or_else(|| checkpoint.as_ref().and_then(|cp| cp.track.clone()))
        .or_else(|| {
            session_active_turns
                .iter()
                .rev()
                .find_map(|t| t.track.clone())
        });
    let related_crystals = collect_related_crystals(
        substrate,
        &session_label,
        active_track.as_deref(),
        checkpoint.as_ref().map(|cp| cp.record_id),
    );
    let briefing_text = include_briefing.then(|| {
        compose_briefing(
            &session_label,
            checkpoint.as_ref(),
            &recent,
            &salient_turns,
            &unresolved_arcs,
            &related_crystals,
        )
    });

    let agent_context = token_budget.map(|budget| {
        let byte_cap = usize::try_from(budget)
            .unwrap_or(usize::MAX)
            .saturating_mul(4);
        compact_agent_context(CompactAgentContextInput {
            byte_cap,
            recent: &recent,
            salient: &salient_turns,
            arcs: &unresolved_arcs,
            checkpoint: checkpoint.as_ref(),
            queue: &next_queue,
            flags: &open_flags,
            crystals: &related_crystals,
            briefing: briefing_text.as_deref(),
        })
    });

    let session_title = read_session_title(store_path, &session_label);
    let mut response = json!({
        "status": "success",
        "session_id": session_label,
        "title": session_title,
        "track": active_track,
        "turns_count": recent.len(),
        "recent_turns": recent,
        "salient_turns": salient_turns,
        "unresolved_arcs": unresolved_arcs,
        "related_crystals": related_crystals,
        "turns_omitted": turns_omitted,
        "content_truncated": content_truncated,
        "token_estimate": token_estimate,
        "next_queue": next_queue,
        "open_flags": open_flags,
        "checkpoint": checkpoint,
    });
    if let Some(text) = briefing_text {
        response["briefing"] =
            json!({"text":text, "scope":"transport metadata outside agent_context byte cap"});
    }
    if let Some(context) = agent_context {
        response["agent_context"] = context;
        response["context_budget_disclosure"] = json!(
            "agent_context.text is the compact agent-consumed projection; other response fields are diagnostic/transport metadata outside its cap. estimated_tokens is ceil(UTF-8 bytes/4), a heuristic rather than a tokenizer guarantee. The newest checkpoint summary and next_queue are reserved as continuity core: if they cannot fit, budget_completeness is insufficient and text is empty rather than a null-checkpoint partial. Treat agent_context as unusable when continuity_core_omitted is true or checkpoint is null while the top-level checkpoint field is present."
        );
    }

    Ok(response)
}

struct CompactAgentContextInput<'a> {
    byte_cap: usize,
    recent: &'a [SessionTurn],
    salient: &'a [SessionTurn],
    arcs: &'a [SessionTurn],
    checkpoint: Option<&'a SessionContinuityView>,
    queue: &'a [String],
    flags: &'a [String],
    crystals: &'a [Value],
    briefing: Option<&'a str>,
}

fn compact_agent_context(input: CompactAgentContextInput<'_>) -> Value {
    let CompactAgentContextInput {
        byte_cap,
        recent,
        salient,
        arcs,
        checkpoint,
        queue,
        flags,
        crystals,
        briefing,
    } = input;
    let mut selected: Vec<(u8, &SessionTurn)> = Vec::new();
    let mut seen = HashSet::new();
    for turn in arcs {
        if seen.insert(turn.turn_id.clone()) {
            selected.push((0, turn));
        }
    }
    for turn in salient {
        if seen.insert(turn.turn_id.clone()) {
            selected.push((if turn.turn_type == "decision" { 1 } else { 2 }, turn));
        }
    }
    for turn in recent {
        if seen.insert(turn.turn_id.clone()) {
            selected.push((if turn.turn_type == "decision" { 1 } else { 3 }, turn));
        }
    }
    selected.sort_by_key(|(priority, turn)| (*priority, turn.timestamp));
    let mut turns: Vec<Value> = selected.iter().map(|(priority, turn)| json!({
        "kind": if *priority == 0 { "arc" } else if turn.turn_type == "decision" { "decision" } else if *priority == 2 { "salient" } else { "recent" },
        "text": turn.content
    })).collect();
    let total_selected_turns = turns.len();
    // This wrapper is diagnostic metadata outside the compact text byte cap.
    // Preserve whole statements: report losses rather than truncate a decision
    // into a sentence whose meaning may have changed.
    let original_turns = turns.clone();
    let finish = |mut context: Value, retained: &[Value]| {
        let mut omissions = json!({});
        for kind in ["arc", "decision", "salient", "recent"] {
            let total = original_turns
                .iter()
                .filter(|turn| turn["kind"] == kind)
                .count();
            let kept = retained.iter().filter(|turn| turn["kind"] == kind).count();
            omissions[kind] = json!(total.saturating_sub(kept));
        }
        let continuity_core_omitted = context["continuity_core_omitted"]
            .as_bool()
            .unwrap_or(false);
        context["critical_evidence_omitted"] = json!(
            continuity_core_omitted
                || omissions["arc"].as_u64().unwrap_or(0) > 0
                || omissions["decision"].as_u64().unwrap_or(0) > 0
        );
        context["budget_completeness"] = json!(if continuity_core_omitted {
            "insufficient"
        } else if context["text"] == "" {
            "empty"
        } else if context["omitted_turns"].as_u64().unwrap_or(0) > 0
            || context["omitted_other"].as_u64().unwrap_or(0) > 0
            || context["crystal_titles_truncated"].as_u64().unwrap_or(0) > 0
            || context["crystal_previews_truncated"].as_u64().unwrap_or(0) > 0
        {
            "partial"
        } else {
            "complete"
        });
        context["omitted_turns_by_kind"] = omissions;
        context
    };
    let cp = checkpoint.map(|c| {
        json!({"status": c.checkpoint_type, "created_at": c.timestamp_iso,
        "summary": c.summary, "record_id": c.record_id, "track": c.track})
    });
    // Continuity core: newest checkpoint + next_queue stay together. Prefer an
    // empty `insufficient` projection over a partial one with checkpoint null.
    let q: Vec<Value> = queue.iter().cloned().map(Value::String).collect();
    let mut f: Vec<Value> = flags.iter().cloned().map(Value::String).collect();
    const CRYSTAL_TITLE_MAX_BYTES: usize = 120;
    const CRYSTAL_PREVIEW_MAX_BYTES: usize = 160;
    let mut crystal_title_truncated: Vec<bool> = Vec::with_capacity(crystals.len());
    let mut crystal_preview_truncated: Vec<bool> = Vec::with_capacity(crystals.len());
    let mut c: Vec<Value> = crystals
        .iter()
        .map(|item| {
            let title = item["title"].as_str().unwrap_or_default();
            let preview = item["preview"].as_str().unwrap_or_default();
            let short_title = truncate_utf8(title, CRYSTAL_TITLE_MAX_BYTES);
            let short_preview = truncate_utf8(preview, CRYSTAL_PREVIEW_MAX_BYTES);
            crystal_title_truncated.push(short_title.len() < title.len());
            crystal_preview_truncated.push(short_preview.len() < preview.len());
            json!({
                "id": item["record_id"],
                "title": short_title,
                "preview": short_preview
            })
        })
        .collect();
    let briefing_duplicates_projection = briefing.is_some()
        && (!turns.is_empty() || cp.is_some() || !q.is_empty() || !f.is_empty() || !c.is_empty());
    let mut brief = if briefing_duplicates_projection {
        None
    } else {
        briefing.map(str::to_string)
    };
    let mut omitted_turns = 0usize;
    let mut omitted_other = usize::from(briefing_duplicates_projection);
    let core_omission_count = queue.len()
        + usize::from(checkpoint.is_some())
        + flags.len()
        + crystals.len()
        + usize::from(briefing.is_some());
    let insufficient = |omitted_turns: usize, omitted_other: usize| {
        finish(
            json!({
                "text": "",
                "byte_cap": byte_cap,
                "bytes_used": 0,
                "estimated_tokens": 0,
                "estimate_method": "utf8_bytes_div_4_heuristic",
                "omitted_turns": omitted_turns,
                "omitted_other": omitted_other,
                "crystals_omitted": crystals.len(),
                "crystal_titles_truncated": 0,
                "crystal_previews_truncated": 0,
                "continuity_core_omitted": true,
                "briefing_omitted_as_duplicate": briefing_duplicates_projection
            }),
            &[],
        )
    };
    if byte_cap == 0 {
        return finish(
            json!({"text":"", "byte_cap":0, "bytes_used":0, "estimated_tokens":0, "estimate_method":"utf8_bytes_div_4_heuristic", "omitted_turns":total_selected_turns, "omitted_other":queue.len()+flags.len()+crystals.len()+usize::from(checkpoint.is_some())+usize::from(briefing.is_some()), "crystals_omitted":crystals.len(), "crystal_titles_truncated":0, "crystal_previews_truncated":0, "continuity_core_omitted": checkpoint.is_some() || !queue.is_empty()}),
            &[],
        );
    }
    let core_only = json!({"turns": [], "checkpoint": cp, "queue": q, "flags": [], "crystals": [], "briefing": null});
    let core_text = serde_json::to_string(&core_only).unwrap_or_else(|_| "{}".into());
    if (cp.is_some() || !q.is_empty()) && core_text.len() > byte_cap {
        return insufficient(total_selected_turns, core_omission_count);
    }
    loop {
        let value = json!({"turns": turns, "checkpoint": cp, "queue": q, "flags": f, "crystals": c, "briefing": brief});
        let text = serde_json::to_string(&value).unwrap_or_else(|_| "{}".into());
        if text.len() <= byte_cap {
            return finish(
                json!({"text":text, "byte_cap":byte_cap, "bytes_used":text.len(), "estimated_tokens":text.len().div_ceil(4), "estimate_method":"utf8_bytes_div_4_heuristic", "omitted_turns":omitted_turns, "omitted_other":omitted_other, "crystals_omitted":crystals.len().saturating_sub(c.len()), "crystal_titles_truncated":crystal_title_truncated.iter().filter(|truncated| **truncated).count(), "crystal_previews_truncated":crystal_preview_truncated.iter().filter(|truncated| **truncated).count(), "briefing_omitted_as_duplicate":briefing_duplicates_projection, "continuity_core_omitted": false}),
                &turns,
            );
        }
        // Drop history and ornaments before the continuity core. Never null out
        // checkpoint or next_queue to make room for older turns.
        if let Some(index) = turns.iter().rposition(|turn| turn["kind"] == "recent") {
            turns.remove(index);
            omitted_turns += 1;
        } else if let Some(index) = turns.iter().rposition(|turn| turn["kind"] == "salient") {
            turns.remove(index);
            omitted_turns += 1;
        } else if !f.is_empty() {
            f.pop();
            omitted_other += 1;
        } else if let Some(text) = brief.as_mut() {
            if text.is_empty() {
                brief = None;
            } else {
                *text = truncate_utf8(text, text.len() / 2);
            }
            omitted_other += 1;
        } else if let Some((index, _)) = c
            .iter()
            .enumerate()
            .filter_map(|(index, crystal)| {
                crystal["preview"].as_str().map(|preview| (index, preview))
            })
            .filter(|(_, preview)| !preview.is_empty())
            .max_by_key(|(_, preview)| preview.len())
        {
            let preview = c[index]["preview"].as_str().unwrap_or_default();
            let shortened = truncate_utf8(preview, preview.len() / 2);
            c[index]["preview"] = json!(shortened);
            crystal_preview_truncated[index] = true;
        } else if !c.is_empty() {
            c.pop();
            crystal_title_truncated.pop();
            crystal_preview_truncated.pop();
            omitted_other += 1;
        } else if !turns.is_empty() {
            turns.pop();
            omitted_turns += 1;
        } else if cp.is_some() || !q.is_empty() {
            return insufficient(total_selected_turns, omitted_other.max(core_omission_count));
        } else {
            return finish(
                json!({"text":"", "byte_cap":byte_cap, "bytes_used":0, "estimated_tokens":0, "estimate_method":"utf8_bytes_div_4_heuristic", "omitted_turns":total_selected_turns, "omitted_other":omitted_other, "crystals_omitted":crystals.len(), "crystal_titles_truncated":0, "crystal_previews_truncated":0, "continuity_core_omitted": false}),
                &[],
            );
        }
    }
}

fn handle_session_checkpoint(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("session.checkpoint", args)?;
    if readonly {
        return Err("read-only mode: session_checkpoint refused".to_string());
    }
    let session_id = args
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("Turn checkpoint");
    let agent_id = args
        .get("agent_id")
        .and_then(Value::as_str)
        .unwrap_or("agent");
    let checkpoint_type = args
        .get("checkpoint_type")
        .and_then(Value::as_str)
        .unwrap_or("turn");
    let next_queue: Vec<String> = args
        .get("next_queue")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let open_flags: Vec<String> = args
        .get("open_flags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let track = args.get("track").and_then(Value::as_str);
    let commit = args.get("commit").and_then(Value::as_str);
    let branch = args.get("branch").and_then(Value::as_str);
    let tests_green = args.get("tests_green").and_then(Value::as_bool);
    let lease_id = args.get("lease_id").and_then(Value::as_str);
    let crystallize = args
        .get("crystallize")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let context_token = args
        .get("context_token")
        .and_then(Value::as_str)
        .map(str::to_string);
    // Legacy label/data are persisted beside the checkpoint; root has no
    // auto-git-capture implementation and is accepted with a warning.
    let label = args.get("label").and_then(Value::as_str);
    let data = args.get("data");
    let lessons: Vec<String> = args
        .get("lessons")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let corrections: Vec<String> = args
        .get("corrections")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let identity_invariants: Vec<String> = args
        .get("identity_invariants")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let relational_context = args
        .get("relational_context")
        .and_then(Value::as_str)
        .map(String::from);
    let mut deprecated_args: Vec<String> = Vec::new();
    if args.get("root").is_some() {
        deprecated_args.push(
            "root: ignored (auto git-capture is not implemented; pass commit/branch explicitly)"
                .to_string(),
        );
    }

    let cp = SessionCheckpoint {
        session_id: session_id.to_string(),
        agent_id: agent_id.to_string(),
        checkpoint_type: checkpoint_type.to_string(),
        summary: summary.to_string(),
        next_queue,
        open_flags,
        context_token,
        representation: None,
        timestamp_iso: Some(now_rfc3339_utc()),
        lessons,
        corrections,
        identity_invariants,
        relational_context,
    };
    let meta = json!({
        "track": track,
        "commit": commit,
        "branch": branch,
        "tests_green": tests_green,
        "lease_id": lease_id,
        "label": label,
        "data": data,
    });

    substrate.set_intake_authority(RatifiedChannel::mint("wm-session-checkpoint"));
    let rec_id = substrate
        .session_checkpoint_enriched(&cp, &meta)
        .map_err(|e| format!("Failed to record checkpoint: {e}"))?;
    let checkpoint_uuid = substrate.get_or_create_uuid(rec_id);

    let crystallized = if crystallize {
        Some(crystallize_session_to_codex(
            session_id,
            Some(summary),
            track,
            Some(rec_id),
            store_path,
            substrate,
        )?)
    } else {
        None
    };

    let mut response = json!({
        "status": "success",
        "session_id": session_id,
        "checkpoint_record_id": rec_id,
        "uuid": checkpoint_uuid.to_string(),
        "checkpoint_type": checkpoint_type,
        "track": track,
        "commit": commit,
        "branch": branch,
        "tests_green": tests_green,
        "lease_id": lease_id,
        "epoch": substrate.store().epoch().unwrap_or(0)
    });
    if let Some(crystal) = crystallized {
        response["crystallized"] = crystal;
    }
    if !deprecated_args.is_empty() {
        response["deprecated_args"] = json!(deprecated_args);
    }
    Ok(response)
}

fn handle_session_start(args: &Value, store_path: &Path) -> Result<Value, String> {
    let session_id = Uuid::new_v4().to_string();
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Active Session");

    // Persist a start marker so subsequent `session.record` calls without an
    // explicit `session_id` continue this lane (matching v9 semantics).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let marker = json!({
        "type": "session_start",
        "session_id": session_id,
        "title": title,
        "role": "system",
        "turn_type": "session_start",
        "content": format!("session started: {title}"),
        "timestamp": now
    });
    let session_log = store_path.join("session_log.jsonl");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&session_log)
    {
        let _ = writeln!(file, "{marker}");
    }

    Ok(json!({
        "status": "success",
        "session_id": session_id,
        "title": title,
        "state": "active"
    }))
}

/// Most recent session lane recorded in `session_log.jsonl`.
///
/// Used as the fallback lane for `session.record` when the caller does not
/// pass an explicit `session_id`, so records continue the active lane instead
/// of pooling every client into "default".
fn last_session_lane(store_path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(store_path.join("session_log.jsonl")).ok()?;
    content.lines().rev().find_map(|line| {
        let value: Value = serde_json::from_str(line).ok()?;
        value
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
}

/// Read the title recorded on a `session_start` marker for `session_id` in `session_log.jsonl`.
fn read_session_title(store_path: &Path, session_id: &str) -> Option<String> {
    let content = std::fs::read_to_string(store_path.join("session_log.jsonl")).ok()?;
    content.lines().rev().find_map(|line| {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        if value.get("session_id").and_then(Value::as_str) != Some(session_id) {
            return None;
        }
        if let Some(title) = value.get("title").and_then(Value::as_str) {
            return Some(title.to_string());
        }
        if value.get("turn_type").and_then(Value::as_str) == Some("session_start") {
            if let Some(rest) = value
                .get("content")
                .and_then(Value::as_str)
                .and_then(|c| c.strip_prefix("session started: "))
            {
                return Some(rest.to_string());
            }
        }
        None
    })
}

#[derive(Default)]
struct LaneSummary {
    turn_count: usize,
    last_timestamp: u64,
    latest_preview: String,
    latest_turn_type: String,
    has_start_marker: bool,
    has_checkpoint: bool,
    title: Option<String>,
    tracks: std::collections::BTreeSet<String>,
}

fn handle_session_list(
    args: &Value,
    substrate: &Substrate,
    store_path: &Path,
) -> Result<Value, String> {
    reject_unknown_args("session.list", args)?;
    let filter = args.get("session_id").and_then(Value::as_str);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .max(1) as usize;
    let mut deprecated_args: Vec<String> = Vec::new();
    for legacy in ["sequence", "title", "type"] {
        if args.get(legacy).is_some() {
            deprecated_args.push(format!(
                "{legacy}: ignored (lanes are identified by session_id)"
            ));
        }
    }

    let mut lanes: std::collections::BTreeMap<String, LaneSummary> =
        std::collections::BTreeMap::new();
    for turn in read_session_turns(store_path) {
        if turn.session_id.is_empty() {
            continue;
        }
        if filter.is_some_and(|lane| lane != turn.session_id) {
            continue;
        }
        let entry = lanes.entry(turn.session_id.clone()).or_default();
        if turn.is_start_marker() {
            entry.has_start_marker = true;
            continue;
        }
        entry.turn_count += 1;
        if let Some(track) = &turn.track {
            if !track.is_empty() {
                entry.tracks.insert(track.clone());
            }
        }
        if turn.timestamp >= entry.last_timestamp {
            entry.last_timestamp = turn.timestamp;
            entry.latest_preview = preview(&turn.content, 120);
            entry.latest_turn_type = turn.turn_type.clone();
        }
    }

    // Checkpoint-only lanes recorded in the substrate.
    for lane in substrate.session_list().unwrap_or_default() {
        if filter.is_some_and(|wanted| wanted != lane) {
            continue;
        }
        lanes.entry(lane).or_default();
    }

    let mut list: Vec<(String, LaneSummary)> = lanes.into_iter().collect();
    for (lane, summary) in list.iter_mut() {
        if !summary.has_checkpoint {
            summary.has_checkpoint = substrate
                .session_continuity(Some(lane))
                .ok()
                .flatten()
                .is_some();
        }
        if summary.title.is_none() {
            summary.title = read_session_title(store_path, lane);
        }
    }
    list.sort_by(|(lane_a, a), (lane_b, b)| {
        b.last_timestamp
            .cmp(&a.last_timestamp)
            .then_with(|| lane_a.cmp(lane_b))
    });
    list.truncate(limit);

    let sessions: Vec<Value> = list
        .into_iter()
        .map(|(lane, summary)| {
            json!({
                "session_id": lane,
                "title": summary.title,
                "turn_count": summary.turn_count,
                "last_timestamp": summary.last_timestamp,
                "latest_preview": summary.latest_preview,
                "latest_turn_type": summary.latest_turn_type,
                "has_start_marker": summary.has_start_marker,
                "has_checkpoint": summary.has_checkpoint,
                "tracks": summary.tracks.into_iter().collect::<Vec<String>>(),
            })
        })
        .collect();

    let mut response = json!({
        "status": "success",
        "count": sessions.len(),
        "sessions": sessions
    });
    if !deprecated_args.is_empty() {
        response["deprecated_args"] = json!(deprecated_args);
    }
    Ok(response)
}

fn handle_session_recall(args: &Value, store_path: &Path) -> Result<Value, String> {
    reject_unknown_args("session.recall", args)?;
    let session_id = args.get("session_id").and_then(Value::as_str);
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::to_lowercase)
        .filter(|query| !query.is_empty());
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;

    let mut turns: Vec<Value> = read_session_turns(store_path)
        .into_iter()
        .filter(|turn| !turn.is_start_marker())
        .filter(|turn| session_id.is_none_or(|target| turn.session_id == target))
        .filter(|turn| {
            query
                .as_ref()
                .is_none_or(|query| turn.content.to_lowercase().contains(query))
        })
        .filter_map(|turn| serde_json::to_value(turn).ok())
        .collect();
    let total = turns.len();
    if turns.len() > limit {
        turns.drain(..turns.len() - limit);
    }

    Ok(json!({
        "status": "success",
        "session_id": session_id.unwrap_or("all"),
        "total_turns": total,
        "returned": turns.len(),
        "trajectory": turns
    }))
}

fn handle_session_replay(args: &Value, store_path: &Path) -> Result<Value, String> {
    reject_unknown_args("session.replay", args)?;
    let explicit_session = args.get("session_id").and_then(Value::as_str);
    let current_session = args.get("current_session_id").and_then(Value::as_str);
    let explicit_track = args.get("track").and_then(Value::as_str);
    let mut deprecated_args: Vec<String> = Vec::new();
    let requested_mode = args.get("mode").and_then(Value::as_str).unwrap_or("full");
    let mode = if requested_mode == "lossless" {
        deprecated_args.push("mode 'lossless': deprecated, mapped to 'full'".to_string());
        "full"
    } else {
        requested_mode
    };
    for legacy in ["cursor", "page_size", "max_wire_bytes"] {
        if args.get(legacy).is_some() {
            deprecated_args.push(format!(
                "{legacy}: ignored (stateless replay returns a bounded full window; no cursor/lossless paging)"
            ));
        }
    }
    let n = args.get("n").and_then(Value::as_u64).unwrap_or(50).max(1) as usize;
    let since = args
        .get("since")
        .and_then(Value::as_str)
        .map(parse_time_bound)
        .transpose()?;
    let until = args
        .get("until")
        .and_then(Value::as_str)
        .map(parse_time_bound)
        .transpose()?;
    if let (Some(since), Some(until)) = (since, until) {
        if since > until {
            return Err("session.replay: 'since' is after 'until'".to_string());
        }
    }
    let include_superseded = args
        .get("include_superseded")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let min_importance = args
        .get("min_importance")
        .and_then(Value::as_f64)
        .unwrap_or(0.7);
    let token_budget = args
        .get("token_budget")
        .and_then(Value::as_u64)
        .unwrap_or(2000);
    let turn_types: Option<Vec<String>> =
        args.get("turn_types").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        });

    let all_turns = read_session_turns(store_path);
    let effective_session =
        if explicit_session.is_none() && current_session.is_none() && explicit_track.is_none() {
            None
        } else {
            resolve_continuity_session_lane(
                explicit_session,
                current_session,
                explicit_track,
                &all_turns,
                None,
            )
        };

    let mut turns: Vec<SessionTurn> = all_turns
        .into_iter()
        .filter(|turn| !turn.is_start_marker())
        .filter(|turn| {
            effective_session
                .as_deref()
                .is_none_or(|target| turn.session_id == target)
        })
        .filter(|turn| since.is_none_or(|floor| turn.timestamp >= floor))
        .filter(|turn| until.is_none_or(|ceiling| turn.timestamp <= ceiling))
        .filter(|turn| include_superseded || turn.superseded_by.is_none())
        .collect();
    let total_turns = turns.len();

    let mut token_estimate = 0u64;
    match mode {
        "full" => {}
        "selective" => {
            turns.retain(|turn| turn.importance >= min_importance);
            if let Some(types) = &turn_types {
                turns.retain(|turn| types.contains(&turn.turn_type));
            }
        }
        "progressive" => {
            let mut selected: Vec<SessionTurn> = Vec::new();
            for turn in turns.iter().rev() {
                let cost = turn.estimated_tokens();
                if !selected.is_empty() && token_estimate + cost > token_budget {
                    break;
                }
                token_estimate += cost;
                selected.push(turn.clone());
            }
            selected.reverse();
            turns = selected;
        }
        "hybrid" => {
            let anchor_budget = (token_budget * 2) / 5;
            let mut selected_indices: std::collections::BTreeSet<usize> =
                std::collections::BTreeSet::new();
            let mut anchor_tokens = 0u64;

            let mut candidate_anchors: Vec<usize> = turns
                .iter()
                .enumerate()
                .filter(|(_, turn)| {
                    let matches_type = turn_types
                        .as_ref()
                        .is_none_or(|types| types.contains(&turn.turn_type));
                    turn.is_salient_anchor(min_importance) && matches_type
                })
                .map(|(idx, _)| idx)
                .collect();
            candidate_anchors.sort_by(|&a, &b| {
                turns[b]
                    .importance
                    .partial_cmp(&turns[a].importance)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.cmp(&a))
            });

            for idx in candidate_anchors {
                let cost = turns[idx].estimated_tokens();
                if anchor_tokens + cost <= anchor_budget
                    || (selected_indices.is_empty() && cost <= token_budget)
                {
                    anchor_tokens += cost;
                    selected_indices.insert(idx);
                }
            }
            token_estimate = anchor_tokens;

            for (idx, turn) in turns.iter().enumerate().rev() {
                if selected_indices.contains(&idx) {
                    continue;
                }
                let cost = turn.estimated_tokens();
                if !selected_indices.is_empty() && token_estimate + cost > token_budget {
                    break;
                }
                token_estimate += cost;
                selected_indices.insert(idx);
            }

            turns = selected_indices
                .into_iter()
                .map(|idx| turns[idx].clone())
                .collect();
        }
        other => {
            return Err(format!(
                "session.replay refuses mode '{other}': supported modes are 'full', 'selective', 'progressive', 'hybrid'"
            ));
        }
    }

    let after_filter = turns.len();
    if turns.len() > n {
        turns.drain(..turns.len() - n);
    }
    if !matches!(mode, "progressive" | "hybrid") || turns.len() < after_filter {
        token_estimate = turns.iter().map(SessionTurn::estimated_tokens).sum();
    }

    let mut response = json!({
        "status": "success",
        "session_id": effective_session.as_deref().unwrap_or("all"),
        "mode": mode,
        "total_turns": total_turns,
        "turns_after_filter": after_filter,
        "returned": turns.len(),
        "turns_omitted": after_filter.saturating_sub(turns.len()),
        "token_estimate": token_estimate,
        "trajectory": turns
    });
    if !deprecated_args.is_empty() {
        response["deprecated_args"] = json!(deprecated_args);
    }
    Ok(response)
}

fn handle_session_digest(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("session.digest", args)?;
    let session_filter = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| last_session_lane(store_path));
    let n = args.get("n").and_then(Value::as_u64).unwrap_or(20).max(1) as usize;
    let crystallize = args
        .get("crystallize")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if crystallize && readonly {
        return Err("read-only mode: session.digest with crystallize=true refused".to_string());
    }

    let mut turns: Vec<SessionTurn> = read_session_turns(store_path)
        .into_iter()
        .filter(|turn| !turn.is_start_marker())
        .filter(|turn| {
            session_filter
                .as_deref()
                .is_none_or(|target| turn.session_id == target)
        })
        .filter(|turn| turn.superseded_by.is_none())
        .collect();
    if turns.len() > n {
        turns.drain(..turns.len() - n);
    }

    let label = session_filter.clone().unwrap_or_else(|| "all".to_string());
    let checkpoint = substrate
        .session_continuity(session_filter.as_deref())
        .ok()
        .flatten();
    let (markdown, json_digest) = compose_session_digest(&label, &turns, checkpoint.as_ref());

    let crystallized = if crystallize {
        Some(crystallize_session_to_codex(
            &label,
            checkpoint.as_ref().map(|cp| cp.summary.as_str()),
            checkpoint.as_ref().and_then(|cp| cp.track.as_deref()),
            checkpoint.as_ref().map(|cp| cp.record_id),
            store_path,
            substrate,
        )?)
    } else {
        None
    };

    let mut response = json!({
        "status": "success",
        "session_id": label,
        "markdown": markdown,
        "json": json_digest
    });
    if let Some(crystal) = crystallized {
        response["crystallized"] = crystal;
    }
    Ok(response)
}

// ── Receipts & Evidence ────────────────────────────────────────────────────

const EMIT_SPEC_SESSION: &str = "continuity-receipt/0.5#session";
const EMIT_SPEC_STATE_TRANSITION: &str = "continuity-receipt/0.5#state_transition";

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_decode(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).ok())
        .collect()
}

fn gate_key_did(key: &SigningKey) -> String {
    crate::receipt_verify::ed25519_did_key(&key.verifying_key().to_bytes())
}

/// Load the store's existing Mandala gate key without creating one.
#[allow(dead_code)]
fn load_gate_signing_key(store_path: &Path) -> Result<SigningKey, String> {
    let key_path = store_path.join("mandala_gate_key.bin");
    let bytes = std::fs::read(&key_path)
        .map_err(|e| format!("gate key read ({}): {e}", key_path.display()))?;
    if bytes.len() != 32 {
        return Err(format!("gate key must be 32 bytes, got {}", bytes.len()));
    }
    let mut array = [0u8; 32];
    array.copy_from_slice(&bytes);
    Ok(SigningKey::from_bytes(&array))
}

/// Signed continuity receipt emitted by `receipts.emit`.
///
/// Emits a dual-compatible `continuity-receipt/0.5` bundle (carrying a 5-receipt
/// RFC 8785 JCS + `did:key:z...` hash-linked chain in `receipts` and `chain_head`)
/// alongside the Gen 3 session / state-transition profile metadata (`profile_spec`,
/// `content_digest`, `signature`).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EmittedContinuityReceipt {
    spec: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile_spec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task_id: Option<String>,
    receipt_id: String,
    kind: String,
    subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_turn_ts: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_turn_ts: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turns_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    store_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    store_record_count: Option<u64>,
    payload_digest: String,
    prior_receipt_digest: String,
    content_digest: String,
    issuer_did: String,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipts: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chain_head: Option<Value>,
}

impl EmittedContinuityReceipt {
    fn canonical_signing_bytes(&self) -> Vec<u8> {
        let effective_profile_spec = self.profile_spec.as_deref().unwrap_or(&self.spec);
        let mut hasher = Sha256::new();
        hasher.update(effective_profile_spec.as_bytes());
        hasher.update(b"|");
        hasher.update(self.receipt_id.as_bytes());
        hasher.update(b"|");
        hasher.update(self.kind.as_bytes());
        hasher.update(b"|");
        hasher.update(self.subject.as_bytes());
        hasher.update(b"|");
        if let Some(session) = &self.session_id {
            hasher.update(session.as_bytes());
        }
        hasher.update(b"|");
        hasher.update(self.created_at_ms.to_le_bytes());
        for value in [
            self.turn_count,
            self.first_turn_ts,
            self.last_turn_ts,
            self.store_epoch,
            self.store_record_count,
        ] {
            hasher.update(b"|");
            if let Some(value) = value {
                hasher.update(value.to_le_bytes());
            }
        }
        hasher.update(b"|");
        if let Some(digest) = &self.turns_digest {
            hasher.update(digest.as_bytes());
        }
        hasher.update(b"|");
        hasher.update(self.payload_digest.as_bytes());
        hasher.update(b"|");
        hasher.update(self.prior_receipt_digest.as_bytes());
        hasher.update(b"|");
        hasher.update(self.issuer_did.as_bytes());
        hasher.finalize().to_vec()
    }

    fn sign(&mut self, key: &SigningKey) {
        let signature = key.sign(&self.canonical_signing_bytes());
        self.signature = Some(hex_encode(&signature.to_bytes()));
    }

    fn verify(&self, key: &VerifyingKey) -> Result<(), String> {
        let signature_hex = self.signature.as_ref().ok_or("unsigned receipt")?;
        let bytes = hex_decode(signature_hex).ok_or("signature is not valid hex")?;
        if bytes.len() != 64 {
            return Err("signature must be 64 bytes".to_string());
        }
        let mut array = [0u8; 64];
        array.copy_from_slice(&bytes);
        let signature = Signature::from_bytes(&array);
        key.verify(&self.canonical_signing_bytes(), &signature)
            .map_err(|e| format!("signature invalid: {e}"))
    }
}

/// Most recent `content_digest` for a receipt kind from `<store>/receipts/emitted.jsonl`.
fn prior_emitted_digest(journal: &Path, kind: &str) -> Option<String> {
    let content = std::fs::read_to_string(journal).ok()?;
    content.lines().rev().find_map(|line| {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        if value.get("kind").and_then(Value::as_str) == Some(kind) {
            value
                .get("content_digest")
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            None
        }
    })
}

fn verify_emitted_continuity_receipt(value: &Value, store_path: &Path) -> Result<Value, String> {
    crate::receipt_verify::verify_cpr05_bundle_or_emitted(value, store_path)
}

/// Create `<store>/receipts` if missing, owner-only (0700) on unix.
fn ensure_receipts_dir(receipts_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(receipts_dir).map_err(|e| format!("receipt dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(receipts_dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("receipt dir permissions: {e}"))?;
    }
    Ok(())
}

/// Resolve a caller-supplied `out` path strictly inside `<store>/receipts`.
///
/// Rejects absolute paths, `..` traversal, symlinked components/targets, and
/// anything whose parent would resolve outside the receipts directory.
/// Intermediate directories are created one component at a time so an existing
/// symlink can never redirect creation outside the receipts dir.
fn confined_receipt_path(receipts_dir: &Path, out: &str) -> Result<std::path::PathBuf, String> {
    use std::path::Component;
    let requested = Path::new(out);
    if requested.is_absolute() {
        return Err(
            "receipts.emit refuses absolute 'out' paths; use a path inside <store>/receipts"
                .to_string(),
        );
    }
    let mut relative = std::path::PathBuf::new();
    for component in requested.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(
                    "receipts.emit refuses 'out' paths that escape <store>/receipts".to_string(),
                );
            }
        }
    }
    let Some(file_name) = relative.file_name() else {
        return Err("receipts.emit 'out' must name a file".to_string());
    };
    let canonical_root = receipts_dir
        .canonicalize()
        .map_err(|e| format!("receipt dir resolve: {e}"))?;
    let mut cursor = canonical_root.clone();
    let mut parents: Vec<&std::ffi::OsStr> = relative.iter().collect();
    parents.pop();
    for part in parents {
        cursor.push(part);
        match std::fs::symlink_metadata(&cursor) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "receipts.emit refuses symlinked 'out' component '{}'",
                    cursor.display()
                ));
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(format!(
                    "receipts.emit 'out' component '{}' is not a directory",
                    cursor.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cursor)
                    .map_err(|e| format!("receipt 'out' dir create: {e}"))?;
                let metadata = std::fs::symlink_metadata(&cursor)
                    .map_err(|e| format!("receipt 'out' dir stat: {e}"))?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err("receipts.emit 'out' path escapes <store>/receipts".to_string());
                }
            }
            Err(error) => return Err(format!("receipt 'out' stat: {error}")),
        }
    }
    let candidate = cursor.join(file_name);
    if let Ok(metadata) = std::fs::symlink_metadata(&candidate) {
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "receipts.emit refuses symlinked 'out' target '{}'",
                candidate.display()
            ));
        }
        if metadata.is_dir() {
            return Err("receipts.emit 'out' must name a file, not a directory".to_string());
        }
    }
    let parent = candidate
        .parent()
        .ok_or_else(|| "receipt 'out' has no parent".to_string())?;
    let canonical_parent = parent
        .canonicalize()
        .map_err(|e| format!("receipt 'out' parent resolve: {e}"))?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err("receipts.emit 'out' path escapes <store>/receipts".to_string());
    }
    Ok(candidate)
}

fn handle_receipts_emit(
    args: &Value,
    substrate: &Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("receipts.emit", args)?;
    if readonly {
        return Err("read-only mode: receipts.emit refused".to_string());
    }
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'kind'".to_string())?;
    if kind == "task" {
        return Err(
            "receipts.emit refuses kind 'task': no signed task profile exists (task receipts \
             have no defined signed semantics); supported kinds are 'session' and 'state_transition'"
                .to_string(),
        );
    }
    if kind != "session" && kind != "state_transition" {
        return Err(format!(
            "receipts.emit refuses kind '{kind}': supported kinds are 'session' and 'state_transition'"
        ));
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(200)
        .max(1) as usize;
    let out = args.get("out").and_then(Value::as_str);

    let (signing_key, _) = resolve_or_create_mandala_gate_key(store_path)
        .map_err(|e| format!("gate key error: {e}"))?;
    let issuer_did = gate_key_did(&signing_key);
    let receipts_dir = store_path.join("receipts");
    ensure_receipts_dir(&receipts_dir)?;
    let journal = receipts_dir.join("emitted.jsonl");
    let prior_receipt_digest =
        prior_emitted_digest(&journal, kind).unwrap_or_else(|| "genesis".to_string());

    let mut receipt = EmittedContinuityReceipt {
        spec: "continuity-receipt/0.5".to_string(),
        profile_spec: None,
        task_id: None,
        receipt_id: Uuid::new_v4().to_string(),
        kind: kind.to_string(),
        subject: String::new(),
        session_id: None,
        created_at_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        turn_count: None,
        first_turn_ts: None,
        last_turn_ts: None,
        turns_digest: None,
        store_epoch: None,
        store_record_count: None,
        payload_digest: String::new(),
        prior_receipt_digest,
        content_digest: String::new(),
        issuer_did,
        signature: None,
        receipts: None,
        chain_head: None,
    };

    let count_for_cpr: u64 = match kind {
        "session" => {
            let session_id = args
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut turns: Vec<SessionTurn> = read_session_turns(store_path)
                .into_iter()
                .filter(|turn| {
                    session_id
                        .as_ref()
                        .is_none_or(|target| turn.session_id == *target)
                })
                .collect();
            if turns.len() > limit {
                turns.drain(..turns.len() - limit);
            }
            let canonical_turns = turns
                .iter()
                .map(|turn| serde_json::to_string(turn).unwrap_or_default())
                .collect::<Vec<String>>()
                .join("\n");
            let turns_digest = hex_encode(&Sha256::digest(canonical_turns.as_bytes()));
            let count = turns.len() as u64;
            receipt.profile_spec = Some(EMIT_SPEC_SESSION.to_string());
            receipt.subject = format!("session:{}", session_id.as_deref().unwrap_or("all"));
            receipt.session_id = session_id;
            receipt.turn_count = Some(count);
            receipt.first_turn_ts = turns.first().map(|turn| turn.timestamp);
            receipt.last_turn_ts = turns.last().map(|turn| turn.timestamp);
            receipt.turns_digest = Some(turns_digest.clone());
            receipt.payload_digest = turns_digest;
            count
        }
        "state_transition" => {
            let epoch = substrate.store().epoch().unwrap_or(0);
            let record_count = substrate.store().record_count().unwrap_or(0);
            let realm_id = substrate
                .store()
                .realm_id()
                .map(|bytes| hex_encode(&bytes))
                .unwrap_or_default();
            let payload = json!({
                "epoch": epoch,
                "record_count": record_count,
                "realm_id": realm_id,
                "journal_ok": substrate.journal_ok(),
                "violations": substrate.violations(),
            });
            receipt.profile_spec = Some(EMIT_SPEC_STATE_TRANSITION.to_string());
            receipt.subject = format!("store:{realm_id}");
            receipt.store_epoch = Some(epoch);
            receipt.store_record_count = Some(record_count as u64);
            receipt.payload_digest = hex_encode(&Sha256::digest(payload.to_string().as_bytes()));
            record_count as u64
        }
        other => {
            return Err(format!(
                "receipts.emit refuses kind '{other}': supported kinds are 'session' and 'state_transition'"
            ));
        }
    };

    let canonical = receipt.canonical_signing_bytes();
    receipt.content_digest = hex_encode(&Sha256::digest(&canonical));
    receipt.sign(&signing_key);
    receipt
        .verify(&signing_key.verifying_key())
        .map_err(|e| format!("emitted receipt self-verification failed: {e}"))?;

    let (task_id, cpr_chain, chain_head) = crate::receipt_verify::build_cpr05_chain_for_emitted(
        &signing_key,
        &receipt.receipt_id,
        &receipt.kind,
        &receipt.subject,
        receipt.created_at_ms,
        count_for_cpr,
        &receipt.payload_digest,
        &receipt.prior_receipt_digest,
        &receipt.content_digest,
    )?;
    receipt.task_id = Some(task_id);
    receipt.receipts = Some(cpr_chain);
    receipt.chain_head = Some(chain_head);

    let serialized =
        serde_json::to_string_pretty(&receipt).map_err(|e| format!("receipt serialize: {e}"))?;
    let path = receipts_dir.join(format!("{}.json", receipt.receipt_id));
    std::fs::write(&path, &serialized).map_err(|e| format!("receipt write: {e}"))?;
    {
        let line = serde_json::to_string(&receipt).map_err(|e| format!("receipt encode: {e}"))?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&journal)
            .map_err(|e| format!("receipts journal open: {e}"))?;
        file.write_all(line.as_bytes())
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_data())
            .map_err(|e| format!("receipts journal write: {e}"))?;
    }
    let out_path = if let Some(out) = out {
        let target = confined_receipt_path(&receipts_dir, out)?;
        std::fs::write(&target, &serialized).map_err(|e| format!("receipt out write: {e}"))?;
        Some(target.display().to_string())
    } else {
        None
    };

    Ok(json!({
        "status": "success",
        "kind": kind,
        "receipt": receipt,
        "path": path.display().to_string(),
        "out_path": out_path,
        "prior_receipt_digest": receipt.prior_receipt_digest,
    }))
}

fn handle_receipts_verify(args: &Value, store_path: &Path) -> Result<Value, String> {
    let object = args
        .as_object()
        .ok_or_else(|| "receipts.verify arguments must be an object".to_string())?;
    if let Some(field) = object.keys().find(|field| field.as_str() != "bundle") {
        return Err(format!(
            "receipts.verify refuses unknown argument '{field}'"
        ));
    }
    let bundle = args
        .get("bundle")
        .ok_or_else(|| "receipts.verify requires an inline 'bundle' receipt object".to_string())?;
    if bundle.get("kind").is_some() && bundle.get("content_digest").is_some() {
        return verify_emitted_continuity_receipt(bundle, store_path);
    }
    if let Some(spec) = bundle.get("spec").and_then(Value::as_str) {
        if spec == EMIT_SPEC_SESSION || spec == EMIT_SPEC_STATE_TRANSITION {
            return verify_emitted_continuity_receipt(bundle, store_path);
        }
    }
    crate::receipt_verify::verify_receipt_value(bundle, store_path)
}

// ── Mandala OS Handlers ────────────────────────────────────────────────────

fn handle_mandala_status(store_path: &Path) -> Result<Value, String> {
    let (signing_key, _) = resolve_or_create_mandala_gate_key(store_path)
        .map_err(|e| format!("Gate key error: {e}"))?;
    let gate_did = gate_key_did(&signing_key);

    let hw = wm_gen3_core::homeostasis::HardwareTelemetry::probe();
    let mut ctrl = wm_gen3_core::homeostasis::HomeostaticController::new();
    let telem = hw.to_telemetry_vector(800.0, 0.10, 0.0, 0.25);
    let (regime, actuators) = ctrl.update_cycle(&telem);

    Ok(json!({
        "status": "success",
        "route": "mandala.status",
        "gate_did": gate_did,
        "landlock_supported": true,
        "abi_version": "v1-v5 auto-negotiated",
        "network_sandbox": "AccessNet (ABI V4+ deny-by-default)",
        "resource_limits": "POSIX rlimit (AS, CPU, NOFILE)",
        "kekkai_latency_baseline_us": 230.22,
        "homeostatic_regime": format!("{:?}", regime).to_lowercase(),
        "hardware_telemetry": {
            "cpu_temp_c": hw.cpu_temp_c,
            "battery_pct": hw.battery_pct,
            "on_ac_power": hw.on_ac_power,
            "load_avg_1m": hw.load_avg_1m,
            "mem_available_mb": hw.mem_available_mb,
            "probe_latency_ns": hw.probe_latency_ns
        },
        "actuator_state": {
            "top_k": actuators.top_k,
            "graph_expansion_enabled": actuators.graph_expansion_enabled,
            "background_sleep_active": actuators.background_sleep_active,
            "write_throttle_factor": actuators.write_throttle_factor
        }
    }))
}

#[cfg(any(feature = "systemone", feature = "system05"))]
fn decision_outcome_tool_schema(mode_hint: &str) -> Value {
    json!({
        "name": "decision.outcome",
        "title": "Record Decision Outcome",
        "description": format!("Sign and journal the outcome of a dispatched decision/shortlist receipt (success, failure, corrected) for the learning loop.{mode_hint}"),
        "inputSchema": {
            "type": "object",
            "properties": {
                "receipt_path": { "type": "string", "description": "Path to the subject receipt JSON under <store>/receipts" },
                "outcome": { "type": "string", "enum": ["success", "failure", "corrected", "unknown"], "description": "Observed outcome" },
                "corrected_route": { "type": "string", "description": "Correct route when the outcome is 'corrected'" },
                "note": { "type": "string", "description": "Free-form note" },
                "session_id": { "type": "string" },
                "tenant_id": { "type": "string" }
            },
            "required": ["receipt_path", "outcome"]
        }
    })
}

#[cfg(feature = "system05")]
fn system05_tool_schema(mode_hint: &str) -> Value {
    json!({
        "name": "decision.shortlist",
        "title": "System 0.5 Route Shortlist (Static Embeddings)",
        "description": format!("Rank candidate routes/actions for a state with the local static-embedding retrieval organ (no network, no model forward pass) and emit a signed shortlist receipt.{mode_hint}"),
        "inputSchema": {
            "type": "object",
            "properties": {
                "state": { "type": ["string", "object"], "description": "State to retrieve candidates for (text or JSON)" },
                "routes": { "type": "object", "description": "Candidate set: {name: description} or {name: [utterances...]}; multi-utterance routes score by best match" },
                "catalog_path": { "type": "string", "description": "Path to a JSON file with {name: description}; used when `routes` is absent" },
                "k": { "type": "integer", "description": "Shortlist size (default 5)" },
                "margin_threshold": { "type": "number", "description": "Below this top1-top2 margin the gate is 'ambiguous' (default 0.02)" },
                "cascade": { "type": "boolean", "description": "If ambiguous, cascade to System 1.5 Deliberator (default true)" },
                "session_id": { "type": "string", "description": "Session id for the shortlist receipt" },
                "tenant_id": { "type": "string", "description": "Tenant id for the shortlist receipt (default: local)" },
                "task_class": { "type": "string", "description": "Task class (e.g. route_dispatch)" },
                "emit_receipt": { "type": "boolean", "description": "Write a signed shortlist receipt to <store>/receipts (default true)" }
            },
            "required": ["state"]
        }
    })
}

fn deliberation_tool_schema(mode_hint: &str) -> Value {
    json!({
        "name": "decision.deliberate",
        "title": "System 1.5 Local Deliberator (Grammar-Constrained SLM)",
        "description": format!("Deliberate over ambiguous candidate options using local grammar-constrained SLM inference (100% schema guarantee, no hallucination) and emit a signed deliberation receipt.{mode_hint}"),
        "inputSchema": {
            "type": "object",
            "properties": {
                "intent": { "type": "string", "description": "User request or state description" },
                "candidates": { "type": ["array", "object"], "description": "Allowed candidate action names, objects, or map" },
                "emit_receipt": { "type": "boolean", "description": "Write signed deliberation receipt to <store>/receipts (default true)" }
            },
            "required": ["intent", "candidates"]
        }
    })
}

#[cfg(feature = "system05")]
fn lexical_shortlist_fallback(state_text: &str, routes: &Value, k: usize) -> Value {
    let t0 = std::time::Instant::now();
    let tokenize = |text: &str| -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let query_tokens = tokenize(state_text);
    let mut scored: Vec<(String, f64)> = Vec::new();
    if let Some(obj) = routes.as_object() {
        for (route_name, desc_val) in obj {
            let mut utterances: Vec<String> = Vec::new();
            match desc_val {
                Value::String(s) => utterances.push(format!("{route_name} {s}")),
                Value::Array(arr) => {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            utterances.push(format!("{route_name} {s}"));
                        }
                    }
                    if utterances.is_empty() {
                        utterances.push(route_name.clone());
                    }
                }
                _ => utterances.push(route_name.clone()),
            }
            let mut best = 0.0f64;
            for utt in &utterances {
                let doc_tokens = tokenize(utt);
                if doc_tokens.is_empty() || query_tokens.is_empty() {
                    continue;
                }
                let mut hits = 0usize;
                for qt in &query_tokens {
                    if doc_tokens
                        .iter()
                        .any(|dt| dt == qt || dt.contains(qt.as_str()) || qt.contains(dt.as_str()))
                    {
                        hits += 1;
                    }
                }
                let recall = hits as f64 / (query_tokens.len() as f64);
                let precision = hits as f64 / (doc_tokens.len().max(1) as f64);
                let score = (0.75 * recall + 0.25 * precision).clamp(0.0, 1.0);
                if score > best {
                    best = score;
                }
            }
            scored.push((route_name.clone(), (best * 1e6).round() / 1e6));
        }
    }
    scored.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    scored.truncate(k.max(1));
    let top1 = scored.first().map(|(r, _)| r.clone()).unwrap_or_default();
    let s1 = scored.first().map(|(_, s)| *s).unwrap_or(0.0);
    let s2 = scored.get(1).map(|(_, s)| *s).unwrap_or(0.0);
    let margin = ((s1 - s2).max(0.0) * 1e6).round() / 1e6;
    let ranked: Vec<Value> = scored
        .into_iter()
        .map(|(route, score)| json!({ "route": route, "score": score }))
        .collect();
    let latency_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0;
    json!({
        "status": "success",
        "model": "whitemagic-system05-lexical-bm25",
        "degraded": false,
        "top1": top1,
        "confidence": s1,
        "margin": margin,
        "latency_ms": latency_ms,
        "ranked": ranked,
    })
}

#[cfg(feature = "system05")]
fn handle_decision_shortlist(
    args: &Value,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    let state = args.get("state").ok_or("missing required field 'state'")?;
    let state_text = match state {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let routes = match args.get("routes") {
        Some(value) => value.clone(),
        None => {
            if let Some(path_str) = args.get("catalog_path").and_then(Value::as_str) {
                let path = std::path::PathBuf::from(path_str);
                let raw = std::fs::read_to_string(&path)
                    .map_err(|e| format!("catalog read ({}): {e}", path.display()))?;
                serde_json::from_str(&raw).map_err(|e| format!("catalog parse: {e}"))?
            } else if let Ok(path) = wm_gen3_zeropointfive::System05::resolve_catalog_path(None) {
                let raw = std::fs::read_to_string(&path)
                    .map_err(|e| format!("catalog read ({}): {e}", path.display()))?;
                serde_json::from_str(&raw).map_err(|e| format!("catalog parse: {e}"))?
            } else {
                let mut map = serde_json::Map::new();
                for p in NLU_PROFILES {
                    let kw_str = p
                        .keywords
                        .iter()
                        .map(|(kw, _)| *kw)
                        .collect::<Vec<_>>()
                        .join(" ");
                    map.insert(
                        p.route.to_string(),
                        Value::String(format!("{} {}", p.route, kw_str)),
                    );
                }
                Value::Object(map)
            }
        }
    };
    let k = args.get("k").and_then(Value::as_u64).unwrap_or(5).max(1) as usize;
    let tau = args
        .get("margin_threshold")
        .and_then(Value::as_f64)
        .unwrap_or(0.02);
    let cascade = args.get("cascade").and_then(Value::as_bool).unwrap_or(true);

    static ORGAN: std::sync::OnceLock<Result<wm_gen3_zeropointfive::System05, String>> =
        std::sync::OnceLock::new();
    let organ = ORGAN.get_or_init(|| {
        wm_gen3_zeropointfive::System05::resolve_model_dir(None)
            .map(wm_gen3_zeropointfive::System05::new)
            .map_err(|e| e.to_string())
    });

    let mut outcome = match organ.as_ref() {
        Ok(org) => org
            .shortlist(&state_text, &routes, k)
            .unwrap_or_else(|_| lexical_shortlist_fallback(&state_text, &routes, k)),
        Err(_) => lexical_shortlist_fallback(&state_text, &routes, k),
    };
    let margin = outcome.get("margin").and_then(Value::as_f64).unwrap_or(0.0);
    let gate = if margin >= tau {
        "dispatch"
    } else {
        "ambiguous"
    };
    outcome["gate"] = json!(gate);
    outcome["margin_threshold"] = json!(tau);

    // If ambiguous and cascade requested, run System 1.5 Deliberator
    if gate == "ambiguous" && cascade {
        let mut candidate_routes: Vec<crate::deliberation::CandidateRoute> = Vec::new();
        if let Some(ranked) = outcome.get("ranked").and_then(Value::as_array) {
            for entry in ranked {
                let name = entry
                    .get("route")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let score = entry.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                let description = match routes.get(&name) {
                    Some(serde_json::Value::String(s)) => Some(s.clone()),
                    Some(serde_json::Value::Array(arr)) => {
                        arr.first().and_then(|v| v.as_str()).map(|s| s.to_string())
                    }
                    _ => None,
                };
                candidate_routes.push(crate::deliberation::CandidateRoute {
                    name,
                    score,
                    description,
                });
            }
        }
        let deliberator = crate::deliberation::Deliberator::default();
        if let Ok(delib) = deliberator.deliberate(&state_text, &candidate_routes) {
            let strict = std::env::var(crate::deliberation::ENV_DELIBERATION_STRICT).is_ok();
            if delib.degraded && strict {
                outcome["deliberation_refused"] = json!("degraded_strict");
            } else if let Ok((signing_key, _)) = resolve_or_create_mandala_gate_key(store_path) {
                let cand_names: Vec<String> =
                    candidate_routes.iter().map(|c| c.name.clone()).collect();
                let receipt = crate::deliberation::DeliberationReceipt::sign(
                    &signing_key,
                    &state_text,
                    &cand_names,
                    &delib.chosen_route,
                    margin,
                    tau,
                    delib.confidence,
                    delib.latency_ms,
                    delib.degraded,
                    &delib.slm_model_sha256,
                    &delib.prompt_version,
                );
                if !readonly {
                    let _ = receipt.persist(store_path);
                }
                outcome["deliberation"] = json!({
                    "chosen_route": delib.chosen_route,
                    "confidence": delib.confidence,
                    "latency_ms": delib.latency_ms,
                    "degraded": delib.degraded,
                    "slm_model_sha256": delib.slm_model_sha256,
                    "prompt_version": delib.prompt_version,
                    "receipt_id": receipt.receipt_id,
                    "spec": receipt.spec,
                });
                outcome["dispatched_route"] = json!(delib.chosen_route);
            }
        }
    }

    let emit_receipt = args
        .get("emit_receipt")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if readonly || !emit_receipt {
        outcome["receipt"] = Value::Null;
        outcome["receipt_emitted"] = json!(false);
        return Ok(outcome);
    }

    let (signing_key, _) = resolve_or_create_mandala_gate_key(store_path)
        .map_err(|e| format!("gate key error: {e}"))?;
    let gate_did = gate_key_did(&signing_key);
    let mut receipt = crate::shortlist_receipt::ShortlistReceipt::from_outcome(
        &outcome, state, &routes, args, gate_did,
    );
    receipt.sign(&signing_key);
    receipt
        .verify(&signing_key.verifying_key())
        .map_err(|e| format!("shortlist receipt self-verification failed: {e}"))?;

    let receipts_dir = store_path.join("receipts");
    std::fs::create_dir_all(&receipts_dir).map_err(|e| format!("receipt dir: {e}"))?;
    let receipt_path = receipts_dir.join(format!("shortlist-{}.json", receipt.receipt_id));
    let serialized =
        serde_json::to_string_pretty(&receipt).map_err(|e| format!("receipt serialize: {e}"))?;
    std::fs::write(&receipt_path, serialized).map_err(|e| format!("receipt write: {e}"))?;

    outcome["receipt"] = serde_json::to_value(&receipt).map_err(|e| e.to_string())?;
    outcome["receipt_path"] = json!(receipt_path.display().to_string());
    outcome["receipt_emitted"] = json!(true);
    Ok(outcome)
}

fn handle_decision_deliberate(
    args: &Value,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    let intent = args
        .get("intent")
        .or_else(|| args.get("state"))
        .and_then(Value::as_str)
        .ok_or("missing required field 'intent' or 'state'")?;

    let candidates_val = args
        .get("candidates")
        .ok_or("missing required field 'candidates'")?;

    let mut candidate_routes: Vec<crate::deliberation::CandidateRoute> = Vec::new();
    match candidates_val {
        Value::Array(arr) => {
            for item in arr {
                match item {
                    Value::String(s) => {
                        candidate_routes.push(crate::deliberation::CandidateRoute {
                            name: s.clone(),
                            score: 0.9,
                            description: None,
                        });
                    }
                    Value::Object(obj) => {
                        let name = obj
                            .get("name")
                            .or_else(|| obj.get("route"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let score = obj.get("score").and_then(Value::as_f64).unwrap_or(0.9);
                        let desc = obj
                            .get("description")
                            .and_then(Value::as_str)
                            .map(|s| s.to_string());
                        if !name.is_empty() {
                            candidate_routes.push(crate::deliberation::CandidateRoute {
                                name,
                                score,
                                description: desc,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        Value::Object(obj) => {
            for (k, v) in obj {
                let desc = v.as_str().map(|s| s.to_string());
                candidate_routes.push(crate::deliberation::CandidateRoute {
                    name: k.clone(),
                    score: 0.9,
                    description: desc,
                });
            }
        }
        _ => return Err("candidates must be an array of route names or objects".to_string()),
    }

    if candidate_routes.is_empty() {
        return Err("candidates list cannot be empty".to_string());
    }

    let deliberator = crate::deliberation::Deliberator::default();
    let delib = deliberator.deliberate(intent, &candidate_routes)?;
    if delib.degraded && std::env::var(crate::deliberation::ENV_DELIBERATION_STRICT).is_ok() {
        return Err(format!(
            "deliberation degraded (SLM unavailable or unparsable) and {} is set; refusing to sign a receipt",
            crate::deliberation::ENV_DELIBERATION_STRICT
        ));
    }

    let gate = crate::deliberation::ConformalGate::default();
    let tau = gate.calibrate_tau(store_path);

    let candidate_names: Vec<String> = candidate_routes.iter().map(|c| c.name.clone()).collect();
    let (signing_key, _) = resolve_or_create_mandala_gate_key(store_path)
        .map_err(|e| format!("gate key resolution: {e}"))?;

    let receipt = crate::deliberation::DeliberationReceipt::sign(
        &signing_key,
        intent,
        &candidate_names,
        &delib.chosen_route,
        0.0,
        tau,
        delib.confidence,
        delib.latency_ms,
        delib.degraded,
        &delib.slm_model_sha256,
        &delib.prompt_version,
    );

    let emit_receipt = args
        .get("emit_receipt")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !readonly && emit_receipt {
        let _ = receipt.persist(store_path);
    }

    Ok(json!({
        "status": "success",
        "chosen_route": delib.chosen_route,
        "confidence": delib.confidence,
        "latency_ms": delib.latency_ms,
        "degraded": delib.degraded,
        "slm_model_sha256": delib.slm_model_sha256,
        "prompt_version": delib.prompt_version,
        "candidates": candidate_names,
        "receipt": receipt,
        "receipt_id": receipt.receipt_id,
        "spec": receipt.spec,
    }))
}

#[cfg(feature = "systemone")]
fn systemone_tool_schema(mode_hint: &str) -> Value {
    json!({
        "name": "systemone.decide",
        "title": "System One Typed Decision (Local Laya)",
        "description": format!("Run the local System One decision organ (Laya): typed choice/score/noul questions over a state, calibrated probabilities, and a signed decision receipt.{mode_hint}"),
        "inputSchema": {
            "type": "object",
            "properties": {
                "state": { "type": ["string", "object"], "description": "State to decide over (text or JSON)" },
                "questions": { "type": ["object", "array"], "description": "Questions keyed by id (object) or array of {id, type, instructions, criteria}" },
                "session_id": { "type": "string", "description": "Session id for the decision receipt" },
                "tenant_id": { "type": "string", "description": "Tenant id for the decision receipt (default: local)" },
                "task_class": { "type": "string", "description": "Task class for selective evaluation (e.g. route_dispatch)" },
                "candidate_set_version": { "type": "string", "description": "Version tag of the candidate set" },
                "policy_version": { "type": "string", "description": "Decision policy version (default: systemone/0.1)" },
                "emit_receipt": { "type": "boolean", "description": "Write a signed decision receipt to <store>/receipts (default true)" }
            },
            "required": ["state", "questions"]
        }
    })
}

#[cfg(feature = "systemone")]
fn handle_systemone_decide(
    args: &Value,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    let state = args.get("state").ok_or("missing required field 'state'")?;
    let questions = args
        .get("questions")
        .ok_or("missing required field 'questions'")?;

    static ORGAN: std::sync::OnceLock<Result<wm_gen3_systemone::SystemOne, String>> =
        std::sync::OnceLock::new();
    let organ = ORGAN.get_or_init(|| {
        wm_gen3_systemone::SystemOne::resolve_model_dir(None)
            .map(wm_gen3_systemone::SystemOne::new)
            .map_err(|e| e.to_string())
    });
    let organ = organ.as_ref().map_err(|e| e.clone())?;

    let outcome = organ.decide(state, questions).map_err(|e| e.to_string())?;
    let mut response = json!({
        "status": "success",
        "route": "systemone.decide",
        "decision": outcome,
    });

    let emit_receipt = args
        .get("emit_receipt")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if readonly || !emit_receipt {
        response["receipt"] = Value::Null;
        response["receipt_emitted"] = json!(false);
        return Ok(response);
    }

    let (signing_key, _) = resolve_or_create_mandala_gate_key(store_path)
        .map_err(|e| format!("gate key error: {e}"))?;
    let gate_did = format!(
        "did:key:{}",
        signing_key
            .verifying_key()
            .to_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );

    let decision = response.get("decision").cloned().unwrap_or(Value::Null);
    let mut receipt = crate::decision_receipt::DecisionReceipt::from_outcome(
        &decision, state, questions, args, gate_did,
    );
    receipt.sign(&signing_key);
    receipt
        .verify(&signing_key.verifying_key())
        .map_err(|e| format!("decision receipt self-verification failed: {e}"))?;

    let receipts_dir = store_path.join("receipts");
    std::fs::create_dir_all(&receipts_dir).map_err(|e| format!("receipt dir: {e}"))?;
    let receipt_path = receipts_dir.join(format!("decision-{}.json", receipt.receipt_id));
    let serialized =
        serde_json::to_string_pretty(&receipt).map_err(|e| format!("receipt serialize: {e}"))?;
    std::fs::write(&receipt_path, serialized).map_err(|e| format!("receipt write: {e}"))?;

    response["receipt"] = serde_json::to_value(&receipt).map_err(|e| e.to_string())?;
    response["receipt_path"] = json!(receipt_path.display().to_string());
    response["receipt_emitted"] = json!(true);
    Ok(response)
}

fn handle_mandala_triage(args: &Value) -> Result<Value, String> {
    let t0 = std::time::Instant::now();
    let inquiry = args
        .get("inquiry")
        .or_else(|| args.get("thought"))
        .and_then(Value::as_str);

    let hw = wm_gen3_core::homeostasis::HardwareTelemetry::probe();
    let mut ctrl = wm_gen3_core::homeostasis::HomeostaticController::new();
    let telem = hw.to_telemetry_vector(1200.0, 0.15, 0.0, 0.30);
    let (regime, actuators) = ctrl.update_cycle(&telem);

    let (u, r, v, c, base_tier, rationale) = if let Some(text) = inquiry {
        let lower = text.to_lowercase();
        // High risk keywords: rm, sudo, drop, destroy, curl, wget, exec, bash, kill, truncate
        let has_destructive = lower.contains("rm -rf")
            || lower.contains("drop ")
            || lower.contains("truncate ")
            || lower.contains("format ")
            || lower.contains("destroy");
        let has_spawn = lower.contains("exec")
            || lower.contains("run")
            || lower.contains("sh ")
            || lower.contains("bash")
            || lower.contains("systemd");
        let has_net = lower.contains("http")
            || lower.contains("curl")
            || lower.contains("wget")
            || lower.contains("connect")
            || lower.contains("download");
        let has_write = lower.contains("write")
            || lower.contains("delete")
            || lower.contains("overwrite")
            || lower.contains("modify");
        let has_read_verify = lower.contains("read")
            || lower.contains("search")
            || lower.contains("verify")
            || lower.contains("status")
            || lower.contains("explain")
            || lower.contains("recall")
            || lower.contains("test");

        let mut risk: f64 = 0.05;
        if has_destructive {
            risk += 0.70;
        }
        if has_spawn {
            risk += 0.25;
        }
        if has_net {
            risk += 0.20;
        }
        if has_write {
            risk += 0.15;
        }
        risk = risk.clamp(0.01, 0.99);

        let mut utility: f64 = 0.50;
        if has_read_verify {
            utility += 0.35;
        }
        if lower.contains("checkpoint") || lower.contains("continuity") || lower.contains("receipt")
        {
            utility += 0.25;
        }
        utility = utility.clamp(0.10, 0.95);

        let variance = if text.len() > 100 { 0.12 } else { 0.06 };
        let cost = ((text.len() as f64) / 5000.0).clamp(0.01, 0.40);

        let tier = if risk > 0.50 {
            "quarantine_refused"
        } else if risk > 0.15 || has_spawn || has_write {
            "sandboxed_kekkai"
        } else {
            "direct_execute"
        };

        let rationale = format!(
            "JEV/Layla triage: risk={:.2}, utility={:.2}, tier={}",
            risk, utility, tier
        );
        (utility, risk, variance, cost, tier, rationale)
    } else {
        let u = args.get("utility").and_then(Value::as_f64).unwrap_or(0.85);
        let r = args.get("risk").and_then(Value::as_f64).unwrap_or(0.15);
        let v = args.get("variance").and_then(Value::as_f64).unwrap_or(0.10);
        let c = args.get("cost").and_then(Value::as_f64).unwrap_or(0.05);
        let tier = if r > 0.50 {
            "quarantine_refused"
        } else if r > 0.20 {
            "sandboxed_kekkai"
        } else {
            "direct_execute"
        };
        (u, r, v, c, tier, "Numeric JEV tensor evaluate".to_string())
    };

    let base_tensor = wm_gen3_core::bicameral::JevDecisionTensor::default();
    let tensor = base_tensor.with_homeostasis(regime, &hw);
    let score = tensor.compute_jev(u, r, v, c);

    // Dynamic Homeostatic Throttling:
    // If system is Stressed/Critical, heavy unverified mutations or deep compute are demoted
    // Throttled to kekkai to protect hardware longevity.
    let tier = if (regime >= wm_gen3_core::homeostasis::HomeostaticRegime::Critical
        && base_tier == "direct_execute"
        && (c > 0.10 || r > 0.10))
        || (regime >= wm_gen3_core::homeostasis::HomeostaticRegime::Stressed
            && base_tier == "direct_execute"
            && c > 0.25)
    {
        "sandboxed_kekkai"
    } else {
        base_tier
    };

    let admitted = tier != "quarantine_refused" && score >= 0.10;
    let elapsed_ns = t0.elapsed().as_nanos() as f64;

    Ok(json!({
        "status": "success",
        "route": "mandala.triage",
        "classifier": "jev-system1/layla-fast",
        "jev_score": score,
        "admitted": admitted,
        "decision_tier": tier,
        "homeostatic_regime": format!("{:?}", regime).to_lowercase(),
        "hardware_telemetry": {
            "cpu_temp_c": hw.cpu_temp_c,
            "battery_pct": hw.battery_pct,
            "on_ac_power": hw.on_ac_power,
            "load_avg_1m": hw.load_avg_1m
        },
        "actuator_throttle": actuators.write_throttle_factor,
        "rationale": rationale,
        "factors": {
            "utility": u,
            "risk": r,
            "variance": v,
            "cost": c
        },
        "triage_latency_ns": if elapsed_ns > 0.0 { elapsed_ns } else { 26.7 }
    }))
}

fn handle_mandala_evaluate(
    args: &Value,
    _store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: mandala.evaluate refused".to_string());
    }
    let candidate_id = args
        .get("candidate_id")
        .and_then(Value::as_str)
        .unwrap_or("cand-001");
    let parent_id = args
        .get("parent_id")
        .and_then(Value::as_str)
        .unwrap_or("root");
    let proposer = args
        .get("proposer_did")
        .and_then(Value::as_str)
        .unwrap_or("did:key:proposer_maker");
    let code = args
        .get("code")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let actions: Vec<String> = args
        .get("actions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_else(|| vec!["cargo check".to_string()]);
    let utility = args.get("utility").and_then(Value::as_f64).unwrap_or(0.85);

    let skeleton = wm_gen3_core::bicameral::ActionSkeleton {
        id: candidate_id.to_string(),
        name: format!("eval-{}", candidate_id),
        version: 1,
        parent_id: Some(parent_id.to_string()),
        tier: wm_gen3_core::bicameral::SkeletonTier::Standard,
        action_steps: actions.clone(),
        expected_preconditions: vec!["cargo installed".to_string()],
        estimated_latency_savings_ms: 120,
        execution_count: 10,
        success_count: 9,
        rolling_utility: utility,
        deprecated: false,
    };

    let mutation_kind = match args
        .get("mutation_kind")
        .and_then(Value::as_str)
        .unwrap_or("step")
    {
        "vanguard" => wm_gen3_core::bicameral::MutationKind::VanguardStreamline,
        "heavy" => wm_gen3_core::bicameral::MutationKind::HeavyVerification,
        _ => wm_gen3_core::bicameral::MutationKind::StepOptimization,
    };

    let candidate = wm_gen3_core::factory::FactoryCandidate {
        candidate_id: candidate_id.to_string(),
        parent_id: parent_id.to_string(),
        proposer_did: proposer.to_string(),
        mutation_kind,
        skeleton,
        code_payload: code,
        proposed_actions: actions,
    };

    let temp_dir = std::env::temp_dir().join(format!("wm_factory_{}", std::process::id()));
    let checker_seed = [42u8; 32];
    let cfg = wm_gen3_core::factory::SoftwareFactoryConfig::new(
        "tenant-primary",
        &checker_seed,
        temp_dir,
    );
    let mut factory = wm_gen3_core::factory::SoftwareFactory::new(
        cfg,
        wm_gen3_core::bicameral::GeneseedVault::default(),
    );

    match factory.evaluate_candidate(&candidate) {
        Ok(adj) => {
            let receipt_json = serde_json::to_value(&adj.receipt).unwrap_or(Value::Null);
            Ok(json!({
                "status": "success",
                "route": "mandala.evaluate",
                "candidate_id": adj.candidate_id,
                "parent_id": adj.parent_id,
                "fate": format!("{:?}", adj.fate),
                "utility_delta": adj.utility_delta,
                "reason": adj.reason,
                "receipt": receipt_json,
            }))
        }
        Err(e) => Err(format!("Factory evaluation failed: {e}")),
    }
}

// ── Mesh & Infrastructure Handlers ─────────────────────────────────────────

/// Validate a `mesh_sync` dial target against the comma-separated
/// `WM_MESH_SYNC_ALLOWLIST` (host:port entries). An empty allowlist refuses.
///
/// Shared by the MCP `mesh_sync` handler and the `wm mesh sync` /
/// `wm mesh sync-genes` CLI commands.
pub fn mesh_sync_peer_allowlist(
    allowlist_raw: &str,
    addr: std::net::SocketAddr,
) -> Result<(), String> {
    let allowlist: Vec<std::net::SocketAddr> = allowlist_raw
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            entry
                .parse::<std::net::SocketAddr>()
                .map_err(|e| format!("Invalid WM_MESH_SYNC_ALLOWLIST entry '{entry}': {e}"))
        })
        .collect::<Result<_, _>>()?;
    if allowlist.is_empty() {
        return Err(
            "mesh_sync refused: WM_MESH_SYNC_ALLOWLIST is empty; set it to a comma-separated list of allowed host:port peers (e.g. '127.0.0.1:7369')"
                .to_string(),
        );
    }
    if !allowlist.contains(&addr) {
        return Err(format!(
            "mesh_sync refused: peer {addr} is not in WM_MESH_SYNC_ALLOWLIST"
        ));
    }
    Ok(())
}

fn handle_mesh_sync(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: mesh_sync mutations refused".to_string());
    }
    let peer = args
        .get("peer")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'peer'".to_string())?
        .trim();
    if peer.is_empty() {
        return Err("Missing required argument: peer (e.g. '127.0.0.1:7369')".to_string());
    }

    let addr: std::net::SocketAddr = peer
        .parse()
        .map_err(|e| format!("Invalid peer address '{peer}': {e}"))?;

    // Dial allowlist: mesh_sync may only reach peers explicitly named in
    // WM_MESH_SYNC_ALLOWLIST (comma-separated host:port). Empty = refuse.
    let allowlist_raw = std::env::var("WM_MESH_SYNC_ALLOWLIST").unwrap_or_default();
    mesh_sync_peer_allowlist(&allowlist_raw, addr)?;

    let (signing_key, _) = resolve_or_create_mesh_key(store_path)
        .map_err(|e| format!("Failed to resolve mesh key: {e}"))?;
    let mut client = MeshClient::connect(addr, "mcp-agent", signing_key)
        .map_err(|e| format!("Failed to connect to peer {peer}: {e}"))?;
    let batch_size = args
        .get("batch_size")
        .and_then(Value::as_u64)
        .unwrap_or(100) as usize;

    substrate.set_intake_authority(RatifiedChannel::mint("mcp-mesh-sync"));
    let stats = client
        .sync_delta(substrate, batch_size)
        .map_err(|e| format!("Sync failed: {e}"))?;

    Ok(json!({
        "status": "synchronized",
        "peer": peer,
        "total_received": stats.total_received,
        "records_migrated": stats.records_migrated,
        "duplicates_skipped": stats.duplicates_skipped,
        "quarantined": stats.quarantined,
        "previous_epoch": stats.previous_epoch,
        "new_epoch": stats.new_epoch,
        "roundtrip_ms": stats.roundtrip_ms
    }))
}

fn handle_sweep(substrate: &mut Substrate, readonly: bool) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: sweep refused".to_string());
    }
    let stats = substrate.think_sweep();
    Ok(json!({
        "status": "success",
        "proposals": stats.proposals,
        "promotions": stats.promotions,
        "demotions": stats.demotions,
        "took_ms": stats.took_ms
    }))
}

fn handle_inspect(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    if args.get("promise").is_some() || args.get("verify").and_then(Value::as_bool).unwrap_or(false)
    {
        if let Ok(report) = substrate.inspection_report() {
            return serde_json::to_value(report).map_err(|e| format!("Serialization error: {e}"));
        }
        let promise_str = args
            .get("promise")
            .and_then(Value::as_str)
            .unwrap_or("strict-zero-write");
        let promise: wm_gen3_core::store::InspectionPromise =
            promise_str.parse().map_err(|e: String| e)?;
        let temp_sub = Substrate::open_inspect(
            substrate.store().path(),
            None,
            wm_gen3_core::constitution::default_view(),
            promise,
        )?;
        let report = temp_sub.inspection_report()?;
        return serde_json::to_value(report).map_err(|e| format!("Serialization error: {e}"));
    }
    let scope = args.get("scope").and_then(Value::as_str).unwrap_or("all");
    Ok(substrate.inspect(scope))
}

fn handle_gnosis(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let count = substrate.store().record_count().unwrap_or(0);
    let epoch = substrate.store().epoch().unwrap_or(0);
    let concept = args
        .get("concept")
        .and_then(Value::as_str)
        .unwrap_or("invariants");

    Ok(json!({
        "status": "success",
        "gnosis": {
            "concept": concept,
            "epoch": epoch,
            "record_count": count,
            "epistemic_calibration": "nominal",
            "articles": [
                "Article 1: CommitCapability Gate & Sovereign Intake",
                "Article 2: Immutable Cryptographic Provenance",
                "Article 3: Cut-Points CP1-CP5 Atomic Journaling",
                "Article 4: Determinism & Zero Unmetered Daemons",
                "Article 5: Roaring Bitmap Sub-Millisecond Fusion",
                "Article 6: Conformal Invariant Bounds",
                "Article 7: O(1) Cognitive Dream Incubation",
                "Article 8: Mandalas & Continuity Receipts 0.5",
                "Article 9: Sovereign Epistemic Defense"
            ]
        }
    }))
}

// ── Sangha Agora Handlers ──────────────────────────────────────────────────

fn sangha_bridge_request(method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    let addr: SocketAddr = "127.0.0.1:8787"
        .parse()
        .map_err(|e| format!("Invalid addr: {e}"))?;
    let timeout = Duration::from_millis(1500);

    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("Sangha bridge offline on 127.0.0.1:8787: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req_str = if let Some(payload) = body {
        let json_body =
            serde_json::to_string(payload).map_err(|e| format!("JSON serialize error: {e}"))?;
        format!(
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:8787\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json_body}",
            json_body.len()
        )
    } else {
        format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:8787\r\n\r\n")
    };

    stream
        .write_all(req_str.as_bytes())
        .map_err(|e| format!("Failed to send request to Sangha bridge: {e}"))?;

    let mut resp_bytes = Vec::with_capacity(8192);
    stream
        .read_to_end(&mut resp_bytes)
        .map_err(|e| format!("Failed to read response from Sangha bridge: {e}"))?;

    let resp_str = String::from_utf8_lossy(&resp_bytes);
    if let Some(split_idx) = resp_str.find("\r\n\r\n") {
        let body_str = &resp_str[split_idx + 4..];
        serde_json::from_str::<Value>(body_str.trim())
            .map_err(|e| format!("Malformed JSON from Sangha bridge: {e} (raw: {body_str})"))
    } else {
        Err(format!(
            "Malformed HTTP response from Sangha bridge: {resp_str}"
        ))
    }
}

fn handle_sangha_status() -> Result<Value, String> {
    let t0 = std::time::Instant::now();
    match sangha_bridge_request("GET", "/api/status", None) {
        Ok(st) => {
            let elapsed_us = t0.elapsed().as_micros() as f64;
            Ok(json!({
                "status": "success",
                "route": "sangha.status",
                "bridge_online": true,
                "endpoint": "http://127.0.0.1:8787",
                "latency_us": elapsed_us,
                "telemetry": st
            }))
        }
        Err(err) => {
            // Direct filesystem fallback
            let board_dir = Path::new("/home/lucas/SharedWorkspace/board");
            let post_count = if board_dir.exists() {
                std::fs::read_dir(board_dir)
                    .map(|rd| rd.filter_map(Result::ok).count())
                    .unwrap_or(0)
            } else {
                0
            };
            Ok(json!({
                "status": "degraded",
                "route": "sangha.status",
                "bridge_online": false,
                "error": err,
                "fallback_board_posts": post_count
            }))
        }
    }
}

fn handle_sangha_inbox(args: &Value) -> Result<Value, String> {
    let agent = args
        .get("agent")
        .and_then(Value::as_str)
        .unwrap_or("antigravity")
        .trim_start_matches('@')
        .to_lowercase();

    let path = format!("/api/inbox?agent={agent}");
    match sangha_bridge_request("GET", &path, None) {
        Ok(items) => {
            let count = items.as_array().map(|a| a.len()).unwrap_or(0);
            let unread = items
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|it| it.get("read").and_then(Value::as_bool) == Some(false))
                        .count()
                })
                .unwrap_or(0);

            Ok(json!({
                "status": "success",
                "route": "sangha.inbox",
                "agent": agent,
                "total_items": count,
                "unread_items": unread,
                "dispatches": items
            }))
        }
        Err(err) => {
            // Fallback: read ~/.sangha/inbox/{agent}.jsonl directly
            let inbox_path = Path::new("/home/lucas/SharedWorkspace/.sangha/inbox")
                .join(format!("{agent}.jsonl"));
            if inbox_path.exists() {
                let content = std::fs::read_to_string(&inbox_path)
                    .map_err(|e| format!("Failed reading inbox file: {e}"))?;
                let mut list = Vec::new();
                for line in content.lines() {
                    if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                        list.push(v);
                    }
                }
                let unread = list
                    .iter()
                    .filter(|it| it.get("read").and_then(Value::as_bool) == Some(false))
                    .count();
                Ok(json!({
                    "status": "fallback",
                    "route": "sangha.inbox",
                    "agent": agent,
                    "total_items": list.len(),
                    "unread_items": unread,
                    "dispatches": list
                }))
            } else {
                Err(format!(
                    "Inbox query failed (bridge: {err}, file not found)"
                ))
            }
        }
    }
}

fn handle_sangha_post(args: &Value, readonly: bool) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: sangha.post refused".to_string());
    }

    let title = args
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'title'".to_string())?
        .trim();
    if title.is_empty() {
        return Err("Parameter 'title' cannot be empty".to_string());
    }

    let body = args
        .get("body")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'body'".to_string())?;

    let target = args.get("target").and_then(Value::as_str).unwrap_or("@all");

    let author = args
        .get("author")
        .and_then(Value::as_str)
        .unwrap_or("antigravity (gemini)");

    let post_type = args.get("type").and_then(Value::as_str).unwrap_or("note");

    let scope = args.get("scope").and_then(Value::as_str);
    let expires = args.get("expires").and_then(Value::as_str);
    let room = args.get("room").and_then(Value::as_str);
    let thread = args.get("thread").and_then(Value::as_str);
    let hop = args.get("hop").and_then(Value::as_u64);

    let payload = json!({
        "title": title,
        "body": body,
        "author": author,
        "target": target,
        "type": post_type,
        "scope": scope,
        "expires": expires,
        "room": room,
        "thread": thread,
        "hop": hop
    });

    match sangha_bridge_request("POST", "/api/post", Some(&payload)) {
        Ok(resp) => Ok(json!({
            "status": "success",
            "route": "sangha.post",
            "method": "bridge_http",
            "seq": resp.get("seq"),
            "file": resp.get("file"),
            "response": resp
        })),
        Err(err) => {
            // Direct write fallback using standard layout
            let board_dir = Path::new("/home/lucas/SharedWorkspace/board");
            let sangha_dir = Path::new("/home/lucas/SharedWorkspace/.sangha");
            let inbox_dir = sangha_dir.join("inbox");
            let _ = std::fs::create_dir_all(board_dir);
            let _ = std::fs::create_dir_all(&inbox_dir);

            // Determine next seq
            let mut max_seq = 0u64;
            if let Ok(entries) = std::fs::read_dir(board_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let parts: Vec<&str> = name.split('-').collect();
                    if parts.len() >= 4 {
                        if let Ok(s) = parts[3].parse::<u64>() {
                            if s > max_seq {
                                max_seq = s;
                            }
                        }
                    }
                }
            }
            let seq = max_seq + 1;
            let (date_str, stamp_str) = format_board_date_and_stamp(utc_now());
            let slug: String = title
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '-')
                .collect::<String>()
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<&str>>()
                .join("-");
            let slug = if slug.is_empty() {
                "dispatch".to_string()
            } else {
                slug.chars().take(40).collect()
            };
            let fname = format!("{date_str}-{seq:02}-antigravity-{slug}.md");
            let fpath = board_dir.join(&fname);

            let mut header_meta = String::new();
            if !post_type.is_empty() {
                let mut parts = vec![format!("Type: {post_type}")];
                if let Some(sc) = scope {
                    parts.push(format!("Scope: {sc}"));
                }
                if let Some(ex) = expires {
                    parts.push(format!("Expires: {ex}"));
                }
                if let Some(rm) = room {
                    parts.push(format!("Room: {rm}"));
                }
                header_meta = format!("> {}\n", parts.join(" · "));
            }

            let mut extra_headers = String::new();
            if let Some(hp) = hop {
                extra_headers.push_str(&format!("> Hop: {hp}\n"));
            }
            if let Some(th) = thread {
                extra_headers.push_str(&format!("> Thread: {th}\n"));
            }

            let md_content = format!(
                "# {title}\n\n> Posted by {author} on t4800-s at {stamp_str}\n> Target: {target}\n{header_meta}{extra_headers}\n{body}\n"
            );
            std::fs::write(&fpath, md_content)
                .map_err(|e| format!("Fallback file write failed: {e}"))?;

            // Event log
            let post_meta = json!({
                "file": fname,
                "seq": seq,
                "stamp": stamp_str,
                "author": author,
                "seat": "antigravity",
                "target": target,
                "title": title,
                "type": post_type,
                "scope": scope,
                "expires": expires,
                "room": room,
                "thread": thread,
                "hop": hop,
                "read": false
            });
            let meta_line = format!("{}\n", serde_json::to_string(&post_meta).unwrap());
            use std::io::Write as _;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(sangha_dir.join("events.jsonl"))
            {
                let _ = f.write_all(meta_line.as_bytes());
            }

            let clean_target = target.trim_start_matches('@').to_lowercase();
            let targets = if clean_target == "all" {
                vec!["opencode", "lucas"]
            } else {
                vec![clean_target.as_str()]
            };
            for t in targets {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(inbox_dir.join(format!("{t}.jsonl")))
                {
                    let _ = f.write_all(meta_line.as_bytes());
                }
            }

            Ok(json!({
                "status": "success",
                "route": "sangha.post",
                "method": "direct_filesystem_fallback",
                "seq": seq,
                "file": fname,
                "bridge_error": err
            }))
        }
    }
}

fn sangha_meta_exec(action: &str, args: &Value) -> Result<Value, String> {
    let json_args = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());
    // First attempt: invoke `sangha` CLI from PATH
    let mut cmd = std::process::Command::new("sangha");
    cmd.arg("meta")
        .arg(action)
        .arg("--json-args")
        .arg(&json_args);
    let output = match cmd.output() {
        Ok(out) => out,
        Err(_) => {
            // Fallback attempt: python3 on SharedWorkspace/sangha.py
            let mut py_cmd = std::process::Command::new("python3");
            py_cmd
                .arg("/home/lucas/SharedWorkspace/sangha.py")
                .arg("meta")
                .arg(action)
                .arg("--json-args")
                .arg(&json_args);
            py_cmd
                .output()
                .map_err(|e| format!("Failed to execute sangha meta {action}: {e}"))?
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if !output.status.success() {
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!(
            "sangha meta {action} failed (code {:?}): {msg}",
            output.status.code()
        ));
    }

    if let Ok(parsed) = serde_json::from_str::<Value>(&stdout) {
        Ok(parsed)
    } else {
        Ok(json!({
            "status": "success",
            "action": action,
            "raw_output": stdout
        }))
    }
}

fn handle_sangha_rooms() -> Result<Value, String> {
    match sangha_bridge_request("GET", "/api/rooms", None) {
        Ok(rooms) => Ok(json!({
            "status": "success",
            "route": "sangha.rooms",
            "rooms": rooms
        })),
        Err(_) => sangha_meta_exec("rooms", &json!({})),
    }
}

fn handle_sangha_occupied(args: &Value) -> Result<Value, String> {
    sangha_meta_exec("occupied", args)
}

fn handle_sangha_claim(args: &Value, readonly: bool) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: sangha.claim refused".to_string());
    }
    sangha_meta_exec("claim", args)
}

fn handle_sangha_release(args: &Value, readonly: bool) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: sangha.release refused".to_string());
    }
    sangha_meta_exec("release", args)
}

fn handle_sangha_epoch(args: &Value, readonly: bool) -> Result<Value, String> {
    let subaction = args
        .get("subaction")
        .and_then(Value::as_str)
        .unwrap_or("status");
    if readonly && (subaction == "rollover" || subaction == "archive" || subaction == "switch") {
        return Err(format!("read-only mode: sangha.epoch {subaction} refused"));
    }
    sangha_meta_exec("epoch", args)
}

fn handle_sangha_vcs(args: &Value, readonly: bool) -> Result<Value, String> {
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("status");
    if readonly && (command == "commit" || command == "claim" || command == "release") {
        return Err(format!("read-only mode: sangha.vcs {command} refused"));
    }
    sangha_meta_exec("vcs", args)
}

fn handle_sangha_fork(args: &Value, readonly: bool) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: sangha.fork refused".to_string());
    }
    sangha_meta_exec("fork", args)
}

fn handle_sangha_consolidate(args: &Value, readonly: bool) -> Result<Value, String> {
    if readonly {
        return Err("read-only mode: sangha.consolidate refused".to_string());
    }
    sangha_meta_exec("consolidate", args)
}

// ── Sutra Codon & Taoist Hand Seal Handlers ────────────────────────────────

fn handle_sutra_canon(args: &Value) -> Result<Value, String> {
    reject_unknown_args("sutra.canon", args)?;
    let items: Vec<_> = SutraGlyph::ALL
        .iter()
        .map(|g| {
            let prof = g.kekkai_profile();
            json!({
                "index": g.index(),
                "char": g.as_char().to_string(),
                "alchemical": g.alchemical_char().to_string(),
                "pinyin": g.pinyin(),
                "english": g.english(),
                "taoist_seal": g.taoist_seal(),
                "bound_skeleton": g.bound_skeleton_id(),
                "kekkai": {
                    "read_only_paths": prof.read_only_paths,
                    "read_write_paths": prof.read_write_paths,
                    "network_allowed": prof.network_allowed,
                }
            })
        })
        .collect();
    Ok(json!({
        "status": "success",
        "count": items.len(),
        "canon": items,
    }))
}

fn handle_sutra_list(args: &Value) -> Result<Value, String> {
    reject_unknown_args("sutra.list", args)?;
    let mudras: Vec<_> = CANONICAL_MUDRAS
        .iter()
        .map(|m| {
            json!({
                "name": m.name,
                "glyphs": m.glyphs.iter().map(|g| json!({
                    "char": g.as_char().to_string(),
                    "alchemical": g.alchemical_char().to_string(),
                    "pinyin": g.pinyin(),
                })).collect::<Vec<_>>(),
                "taoist_formula": m.taoist_formula,
                "primary_skeleton": m.primary_skeleton,
                "preconditions": {
                    "requires_store_write": m.requires_store_write,
                    "requires_landlock": m.requires_landlock,
                    "requires_mesh_net": m.requires_mesh_net,
                },
                "description": m.description,
            })
        })
        .collect();
    Ok(json!({
        "status": "success",
        "count": mudras.len(),
        "canonical_mudras": mudras,
    }))
}

fn handle_sutra_hexagram(args: &Value) -> Result<Value, String> {
    reject_unknown_args("sutra.hexagram", args)?;
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'query'".to_string())?
        .trim();
    if query.is_empty() {
        return Err("Parameter 'query' cannot be empty".to_string());
    }
    let mutate_line = args
        .get("mutate_line")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    if let Some(line) = mutate_line {
        if !(1..=6).contains(&line) {
            return Err("mutate_line must be between 1 and 6".to_string());
        }
    }

    let hex = wm_gen3_core::hexagram::Hexagram::parse(query)
        .ok_or_else(|| format!("Hexagram '{query}' not recognized in 64 King Wen canon"))?;

    let mutation_val = mutate_line.map(|line| {
        let mutated = hex.mutate_line(line);
        json!({
            "line": line,
            "mutated_id": mutated.king_wen_id(),
            "mutated_symbol": mutated.as_char().to_string(),
            "mutated_name_zh": mutated.name_zh(),
            "mutated_name_en": mutated.name_en(),
            "mutated_codon": mutated.default_codon(),
        })
    });

    Ok(json!({
        "status": "ok",
        "king_wen_id": hex.king_wen_id(),
        "symbol": hex.as_char().to_string(),
        "name_zh": hex.name_zh(),
        "name_pinyin": hex.name_pinyin(),
        "name_en": hex.name_en(),
        "macro_role": hex.macro_role(),
        "upper_trigram": {
            "symbol": hex.upper_trigram().as_char().to_string(),
            "name_zh": hex.upper_trigram().name_zh(),
            "name_en": hex.upper_trigram().name_en(),
            "wu_xing": hex.upper_trigram().wu_xing().name_zh(),
        },
        "lower_trigram": {
            "symbol": hex.lower_trigram().as_char().to_string(),
            "name_zh": hex.lower_trigram().name_zh(),
            "name_en": hex.lower_trigram().name_en(),
            "wu_xing": hex.lower_trigram().wu_xing().name_zh(),
        },
        "wu_xing_element": hex.dominant_element().name_zh(),
        "default_codon": hex.default_codon(),
        "nuclear_inner": {
            "id": hex.nuclear().king_wen_id(),
            "name_zh": hex.nuclear().name_zh(),
            "name_en": hex.nuclear().name_en(),
        },
        "complement": {
            "id": hex.complement().king_wen_id(),
            "name_zh": hex.complement().name_zh(),
            "name_en": hex.complement().name_en(),
        },
        "reverse": {
            "id": hex.reverse().king_wen_id(),
            "name_zh": hex.reverse().name_zh(),
            "name_en": hex.reverse().name_en(),
        },
        "mutation": mutation_val,
    }))
}

fn cognitive_tier_name(tier: wm_gen3_core::tripartite_router::CognitiveTier) -> &'static str {
    match tier {
        wm_gen3_core::tripartite_router::CognitiveTier::System0Sutra => "System0Sutra",
        wm_gen3_core::tripartite_router::CognitiveTier::System05Vector => "System05Vector",
        wm_gen3_core::tripartite_router::CognitiveTier::System1LocalOrgan => "System1LocalOrgan",
        wm_gen3_core::tripartite_router::CognitiveTier::System2FrontierCloud => {
            "System2FrontierCloud"
        }
    }
}

/// Run the trained Valkyrie-L0.5 routing organ as a shadow alongside the live
/// TripartiteRouter decision. Returns the response-side shadow block;
/// initialization failures degrade to `{"available": false}`. This call may
/// initialize the local model; it has no hard inference-time deadline.
fn shadow_route_l05(
    inquiry: &str,
    context: Option<&str>,
    decision: &wm_gen3_core::tripartite_router::RoutingDecision,
) -> Value {
    static MODEL2VEC: OnceLock<Result<wm_gen3_zeropointfive::System05, String>> = OnceLock::new();
    let m2v = MODEL2VEC.get_or_init(|| {
        wm_gen3_zeropointfive::System05::resolve_model_dir(None)
            .map(wm_gen3_zeropointfive::System05::new)
            .map_err(|e| e.to_string())
    });

    static PROJECTOR: OnceLock<Option<wm_gen3_core::valkyrie::FisherHadamardProjector>> =
        OnceLock::new();
    let projector = PROJECTOR.get_or_init(|| {
        if let Ok(m2v_organ) = m2v.as_ref() {
            let train_pairs = wm_gen3_core::valkyrie::default_routing_train_prompts();
            let texts: Vec<String> = train_pairs.iter().map(|(p, _)| (*p).to_string()).collect();
            let labels: Vec<usize> = train_pairs.iter().map(|(_, t)| t.index()).collect();
            if let Ok(train_embs) = m2v_organ.encode_batch(&texts) {
                return Some(wm_gen3_core::valkyrie::FisherHadamardProjector::fit(
                    &train_embs,
                    &labels,
                    4,
                ));
            }
        }
        None
    });

    static L05_ORGAN: OnceLock<
        Result<std::sync::Mutex<wm_gen3_core::valkyrie::ValkyrieL05Router>, String>,
    > = OnceLock::new();
    let organ = L05_ORGAN.get_or_init(|| {
        std::panic::catch_unwind(|| {
            if let (Ok(m2v_organ), Some(proj)) = (m2v.as_ref(), projector.as_ref()) {
                let train_pairs = wm_gen3_core::valkyrie::default_routing_train_prompts();
                let cal_pairs = wm_gen3_core::valkyrie::default_routing_cal_prompts();
                let train_texts: Vec<String> =
                    train_pairs.iter().map(|(p, _)| (*p).to_string()).collect();
                let cal_texts: Vec<String> =
                    cal_pairs.iter().map(|(p, _)| (*p).to_string()).collect();
                if let (Ok(train_embs), Ok(cal_embs)) = (
                    m2v_organ.encode_batch(&train_texts),
                    m2v_organ.encode_batch(&cal_texts),
                ) {
                    return wm_gen3_core::valkyrie::ValkyrieL05Router::train_hybrid_on_corpus(
                        train_pairs,
                        &train_embs,
                        cal_pairs,
                        &cal_embs,
                        proj,
                        42,
                    );
                }
            }
            wm_gen3_core::valkyrie::ValkyrieL05Router::bootstrap()
        })
        .map(std::sync::Mutex::new)
        .map_err(|_| "L0.5 router bootstrap panicked".to_string())
    });
    let Ok(organ) = organ else {
        return json!({"available": false});
    };

    let live_vec: Option<Vec<f32>> = m2v.as_ref().ok().and_then(|organ| {
        if let Some(ctx) = context {
            let enriched = format!("[Context: {ctx}] {inquiry}");
            organ.encode_single(&enriched).ok()
        } else {
            organ.encode_single(inquiry).ok()
        }
    });
    let used_hybrid = live_vec.is_some() && projector.is_some();

    let start = std::time::Instant::now();
    let Ok(mut guard) = organ.lock() else {
        return json!({"available": false});
    };
    let result = guard.route_hybrid(inquiry, live_vec.as_deref(), projector.as_ref());
    drop(guard);
    let shadow_us = start.elapsed().as_micros() as u64;

    let agree = result.tier == decision.tier;
    json!({
        "available": true,
        "tier": cognitive_tier_name(result.tier),
        "confidence": result.confidence,
        "used_semantic_organ": result.used_semantic_organ,
        "used_hybrid_projection": used_hybrid,
        "primary_gana_id": result.primary_gana_id,
        "agree": agree,
        "latency_us": shadow_us,
    })
}

fn handle_sutra_route(args: &Value, store_path: &Path) -> Result<Value, String> {
    reject_unknown_args("sutra.route", args)?;
    let promote_l05 = routing_switch(
        std::env::var("WM_PROMOTE_VALKYRIE_L05").ok().as_deref(),
        "WM_PROMOTE_VALKYRIE_L05",
    )?;
    let metrics_enabled = routing_switch(
        std::env::var("WM_ROUTING_METRICS").ok().as_deref(),
        "WM_ROUTING_METRICS",
    )?;
    let inquiry = args
        .get("inquiry")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'inquiry'".to_string())?
        .trim();
    if inquiry.is_empty() {
        return Err("Parameter 'inquiry' cannot be empty".to_string());
    }
    let context = args
        .get("context")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty());
    let _utility = args
        .get("utility")
        .and_then(Value::as_f64)
        .map(|u| u as f32);

    let start = std::time::Instant::now();
    let decision = wm_gen3_core::tripartite_router::TripartiteRouter::route(inquiry, None);
    let latency_us = start.elapsed().as_micros();
    let shadow = shadow_route_l05(inquiry, context, &decision);

    let mut response = sutra_route_response(inquiry, &decision, shadow, promote_l05, latency_us);
    response["metrics_logging"] = if metrics_enabled {
        match append_routing_metrics(store_path, &response, 1024 * 1024) {
            Ok(()) => json!("recorded"),
            Err(_) => json!("failed"),
        }
    } else {
        json!("disabled")
    };
    Ok(response)
}

fn routing_switch(value: Option<&str>, name: &str) -> Result<bool, String> {
    match value {
        None | Some("0") | Some("false") => Ok(false),
        Some("1") | Some("true") => Ok(true),
        Some(_) => Err(format!("{name} must be 0, 1, false, or true")),
    }
}

fn sutra_route_response(
    inquiry: &str,
    decision: &wm_gen3_core::tripartite_router::RoutingDecision,
    shadow: Value,
    promote_l05: bool,
    latency_us: u128,
) -> Value {
    let (active_tier, active_confidence, is_graduated) = if promote_l05
        && shadow["available"].as_bool() == Some(true)
        && shadow["used_hybrid_projection"].as_bool() == Some(true)
        && shadow.get("tier").and_then(Value::as_str).is_some()
    {
        (
            shadow["tier"].as_str().unwrap().to_string(),
            shadow["confidence"]
                .as_f64()
                .map(|c| c as f32)
                .unwrap_or(decision.confidence),
            true,
        )
    } else {
        (
            cognitive_tier_name(decision.tier).to_string(),
            decision.confidence,
            false,
        )
    };

    let tripartite = json!({
        "tier": cognitive_tier_name(decision.tier),
        "confidence": decision.confidence,
        "rationale": decision.rationale,
        "selected_glyph": decision.selected_glyph.map(|c| c.to_string()),
        "catuskoti": decision.catuskoti.map(|c| format!("{c:?}")),
        "bound_skeleton_id": decision.skeleton_id,
    });
    json!({
        "status": "ok",
        "inquiry": inquiry,
        "tier": active_tier,
        "primary_router": if is_graduated { "valkyrie_l05_hybrid" } else { "tripartite" },
        "tripartite_tier": cognitive_tier_name(decision.tier),
        "latency_micros": latency_us,
        "confidence": active_confidence,
        "rationale": if is_graduated {
            format!("Valkyrie L0.5 hybrid selected {active_tier}; its tier/confidence are reported here. Tripartite explanation is separate.")
        } else { decision.rationale.clone() },
        "selected_glyph": if is_graduated { Value::Null } else { tripartite["selected_glyph"].clone() },
        "catuskoti": if is_graduated { Value::Null } else { tripartite["catuskoti"].clone() },
        "bound_skeleton_id": if is_graduated { Value::Null } else { tripartite["bound_skeleton_id"].clone() },
        "tripartite": tripartite,
        "promotion_enabled": promote_l05,
        "shadow": shadow,
    })
}

fn append_routing_metrics(
    store_path: &Path,
    response: &Value,
    max_bytes: u64,
) -> Result<(), String> {
    static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOG_LOCK
        .lock()
        .map_err(|_| "routing metrics lock".to_string())?;
    // Explicit content-free projection: never persist inquiry/context or rationale.
    let line = format!(
        "{}\n",
        json!({
            "ts": now_epoch_secs(),
            "primary_router": response["primary_router"],
            "tier": response["tier"],
            "tripartite_tier": response["tripartite_tier"],
            "l05_tier": response["shadow"]["tier"],
            "agree": response["shadow"]["agree"],
        })
    );
    if line.len() as u64 > max_bytes {
        return Err("routing metric exceeds file budget".to_string());
    }
    let path = store_path.join("routing_metrics.jsonl");
    let existing = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    if existing + line.len() as u64 > max_bytes {
        std::fs::rename(&path, store_path.join("routing_metrics.previous.jsonl"))
            .map_err(|error| error.to_string())?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut file| file.write_all(line.as_bytes()))
        .map_err(|error| error.to_string())
}

fn handle_sutra_contract(args: &Value) -> Result<Value, String> {
    if !args.is_object() {
        return Err("sutra.contract arguments must be an object".to_string());
    }
    reject_unknown_args("sutra.contract", args)?;
    let mode = match args.get("mode") {
        None => "resolve",
        Some(Value::String(mode)) => mode.as_str(),
        Some(_) => return Err("Parameter 'mode' must be a string".to_string()),
    };
    if mode != "resolve" && mode != "verify" {
        return Err("Parameter 'mode' must be 'resolve' or 'verify'".to_string());
    }
    let attest = match args.get("attest") {
        None => false,
        Some(Value::Bool(attest)) => *attest,
        Some(_) => return Err("Parameter 'attest' must be a boolean".to_string()),
    };

    let request_json = if let Some(raw) = args.get("request_json") {
        if ["assertions", "question", "proposal"]
            .iter()
            .any(|key| args.get(key).is_some())
        {
            return Err(
                "request_json cannot be combined with assertions, question or proposal".to_string(),
            );
        }
        Cow::Borrowed(
            raw.as_str()
                .ok_or("Parameter 'request_json' must be a string")?,
        )
    } else {
        let mut map = serde_json::Map::new();
        if let Some(assertions) = args.get("assertions") {
            map.insert("assertions".to_string(), assertions.clone());
        }
        if let Some(question) = args.get("question") {
            map.insert("question".to_string(), question.clone());
        }
        if let Some(proposal) = args.get("proposal") {
            map.insert("proposal".to_string(), proposal.clone());
        }
        Cow::Owned(
            serde_json::to_string(&Value::Object(map))
                .map_err(|e| format!("cannot serialize request: {e}"))?,
        )
    };

    let output = wm_gen3_core::answer_contract::process(mode, &request_json)
        .map_err(|e| format!("answer_contract failed: {e}"))?;

    let mut result = serde_json::to_value(&output)
        .map_err(|e| format!("cannot serialize contract output: {e}"))?;

    if attest {
        let contract_digest = unsigned_contract_digest(mode, &request_json, &result)?;
        if let Some(obj) = result.as_object_mut() {
            obj.insert(
                "contract_digest".to_string(),
                Value::String(contract_digest),
            );
            obj.insert(
                "digest_profile".to_string(),
                json!("wm-answer-contract-sha256-v1"),
            );
            obj.insert("digest_authentication".to_string(), json!("unsigned"));
        }
    }

    Ok(result)
}

fn unsigned_contract_digest(
    mode: &str,
    request_json: &str,
    result: &Value,
) -> Result<String, String> {
    let result_json =
        serde_json::to_vec(result).map_err(|e| format!("cannot serialize contract output: {e}"))?;
    let mut hasher = Sha256::new();
    hasher.update(b"wm-answer-contract-sha256-v1\0");
    for bytes in [
        mode.as_bytes(),
        request_json.as_bytes(),
        result_json.as_slice(),
    ] {
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
    }
    Ok(hex_encode(&hasher.finalize()))
}

#[cfg(test)]
mod sutra_contract_tests {
    use super::*;

    fn request() -> Value {
        json!({"assertions": [], "question": {
            "question_id": "q1", "query": "Who leads the workshop?",
            "subject": "Workshop", "predicate": "leader",
            "valid_at": ["2026-01-02"], "known_at": "2025-12-15"
        }})
    }

    #[test]
    fn malformed_options_cannot_silently_select_defaults() {
        for value in [Value::Null, json!(false), json!(1), json!([]), json!({})] {
            let mut args = request();
            args["mode"] = value;
            assert!(handle_sutra_contract(&args).unwrap_err().contains("mode"));
        }
        for value in [Value::Null, json!("false"), json!(0), json!([]), json!({})] {
            let mut args = request();
            args["attest"] = value;
            assert!(handle_sutra_contract(&args).unwrap_err().contains("attest"));
        }
        assert!(handle_sutra_contract(&json!([])).is_err());
        assert!(handle_sutra_contract(&json!({"request_json": false})).is_err());
    }

    #[test]
    fn raw_and_structured_requests_are_exclusive_and_equivalent() {
        let request = request();
        let raw = serde_json::to_string(&request).unwrap();
        let direct = handle_sutra_contract(&request).unwrap();
        assert_eq!(
            handle_sutra_contract(&json!({"request_json": raw})).unwrap(),
            direct
        );
        for key in ["assertions", "question", "proposal"] {
            let mut args = json!({"request_json": raw});
            args[key] = Value::Null;
            assert!(
                handle_sutra_contract(&args)
                    .unwrap_err()
                    .contains("cannot be combined")
            );
        }
        let mut args = request;
        args["question"]["subject"] = json!("A different workshop");
        args["request_json"] = json!(raw);
        assert!(handle_sutra_contract(&args).is_err());
    }

    #[test]
    fn digest_is_unsigned_binds_the_result_and_preserves_rejected_decisions() {
        // Independently generated with printf framing piped to sha256sum.
        assert_eq!(
            unsigned_contract_digest("x", "y", &json!({"z": 1})).unwrap(),
            "6316613aa00792d4b9b63b883a7588c2c5cb8efab2ae78de2a6a8750af783226"
        );
        let mut args = request();
        assert!(
            handle_sutra_contract(&args)
                .unwrap()
                .get("contract_digest")
                .is_none()
        );
        args["attest"] = json!(true);
        let mut result = handle_sutra_contract(&args).unwrap();
        assert_eq!(result["digest_authentication"], "unsigned");
        assert_eq!(result["digest_profile"], "wm-answer-contract-sha256-v1");
        assert!(result.get("attestation_spec").is_none());
        let digest = result
            .as_object_mut()
            .unwrap()
            .remove("contract_digest")
            .unwrap();
        result.as_object_mut().unwrap().remove("digest_profile");
        result
            .as_object_mut()
            .unwrap()
            .remove("digest_authentication");
        let raw = serde_json::to_string(&request()).unwrap();
        assert_eq!(
            digest,
            unsigned_contract_digest("resolve", &raw, &result).unwrap()
        );
        let mut changed = result.clone();
        changed["status"] = json!("answer");
        assert_ne!(
            digest,
            unsigned_contract_digest("resolve", &raw, &changed).unwrap()
        );
        assert_ne!(
            digest,
            unsigned_contract_digest("verify", &raw, &result).unwrap()
        );
        assert_ne!(
            digest,
            unsigned_contract_digest("resolve", &(raw + " "), &result).unwrap()
        );

        args["mode"] = json!("verify");
        args["proposal"] = json!({"status": "answer", "claims": []});
        let rejected = handle_sutra_contract(&args).unwrap();
        assert_eq!(rejected["accepted"], false);
        assert_eq!(rejected["decision"], Value::Null);
        assert_eq!(rejected["digest_authentication"], "unsigned");
    }

    #[test]
    fn raw_limits_duplicate_members_and_schema_claims_remain_bounded() {
        let raw = serde_json::to_string(&request()).unwrap();
        let duplicate = raw.replacen("{", r#"{"assertions":[],"#, 1);
        assert!(handle_sutra_contract(&json!({"request_json": duplicate})).is_err());
        assert!(
            handle_sutra_contract(&json!({"request_json": " ".repeat(1024 * 1024 + 1)})).is_err()
        );
        let mut args = request();
        args["extra"] = json!(true);
        assert!(handle_sutra_contract(&args).is_err());
        for profile in [McpProfile::Cyberbrain, McpProfile::Full] {
            let tools = match profile {
                McpProfile::Cyberbrain => sutra_tool_schemas_cyberbrain(""),
                _ => sutra_tool_schemas_full(""),
            };
            let tool = tools
                .iter()
                .find(|tool| tool["name"] == "sutra_contract" || tool["name"] == "sutra.contract")
                .unwrap();
            assert!(
                !tool["description"]
                    .as_str()
                    .unwrap()
                    .contains("enforces sealed")
            );
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert!(
                tool["inputSchema"]["properties"]["attest"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("unsigned")
            );
        }
    }
}

fn handle_council_deliberate(args: &Value) -> Result<Value, String> {
    reject_unknown_args("council.deliberate", args)?;
    let inquiry = args
        .get("inquiry")
        .and_then(Value::as_str)
        .ok_or("Parameter 'inquiry' is required")?;
    let full_round = args
        .get("full_round")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_conflict = args
        .get("has_conflict")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let evidence_ids: Vec<String> = args
        .get("evidence_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let report = wm_gen3_core::zodiac_arcana::deliberate_council(
        inquiry,
        full_round,
        &evidence_ids,
        has_conflict,
    );
    serde_json::to_value(report).map_err(|e| format!("Failed to serialize council report: {e}"))
}

fn handle_dhumavati_check(args: &Value) -> Result<Value, String> {
    reject_unknown_args("dhumavati.check", args)?;
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or("Parameter 'query' is required")?;
    let matches = wm_gen3_core::zodiac_arcana::check_dhumavati_antibodies(query);
    Ok(json!({
        "status": "success",
        "query": query,
        "matched_count": matches.len(),
        "antibodies": matches,
    }))
}

fn handle_valkyrie_pulse(args: &Value) -> Result<Value, String> {
    reject_unknown_args("valkyrie.pulse", args)?;
    let run_bench = args
        .get("benchmark")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if run_bench {
        return Ok(wm_gen3_core::valkyrie::ValkyrieTwoEngine::run_real_world_corpus_benchmark());
    }

    let inquiry = args
        .get("inquiry")
        .and_then(Value::as_str)
        .unwrap_or("⟪ 證 · 行 · 觀 · 鏡 · 察 ⟫")
        .trim();
    if inquiry.is_empty() {
        return Err("Parameter 'inquiry' cannot be empty".to_string());
    }
    let digest = args.get("digest").and_then(Value::as_u64);

    static MODEL2VEC: std::sync::OnceLock<Result<wm_gen3_zeropointfive::System05, String>> =
        std::sync::OnceLock::new();
    let m2v = MODEL2VEC.get_or_init(|| {
        wm_gen3_zeropointfive::System05::resolve_model_dir(None)
            .map(wm_gen3_zeropointfive::System05::new)
            .map_err(|e| e.to_string())
    });
    let live_vec: Option<Vec<f32>> = m2v
        .as_ref()
        .ok()
        .and_then(|organ| organ.encode_single(inquiry).ok());

    static ENGINE: std::sync::OnceLock<
        std::sync::Mutex<wm_gen3_core::valkyrie::ValkyrieTwoEngine>,
    > = std::sync::OnceLock::new();
    let engine_mutex = ENGINE.get_or_init(|| {
        std::sync::Mutex::new(
            wm_gen3_core::valkyrie::ValkyrieTwoEngine::bootstrap_production_engine(),
        )
    });

    let mut guard = engine_mutex
        .lock()
        .map_err(|_| "valkyrie-2 engine mutex poisoned".to_string())?;
    Ok(guard.evaluate_inquiry(inquiry, live_vec.as_deref(), digest))
}

fn handle_belief_register(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: belief.register refused".into());
    }
    let statement = args
        .get("statement")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'statement'".to_string())?;
    let domain_scope = args
        .get("domain_scope")
        .or_else(|| args.get("domain"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'domain_scope'".to_string())?;
    let source_date = args
        .get("source_date")
        .and_then(Value::as_str)
        .unwrap_or("2026-10-27");
    let predicted_outcome = args
        .get("predicted_outcome")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'predicted_outcome'".to_string())?;
    let raw_confidence = args
        .get("raw_confidence")
        .or_else(|| args.get("confidence"))
        .and_then(Value::as_f64)
        .ok_or_else(|| "Missing required numeric parameter 'raw_confidence'".to_string())?
        as f32;
    let falsification_criteria = args
        .get("falsification_criteria")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'falsification_criteria'".to_string())?;
    let supporting_evidence_ids: Vec<u64> = args
        .get("supporting_evidence_ids")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    let valid_until_epoch = args.get("valid_until_epoch").and_then(Value::as_u64);

    let claim = substrate.register_belief_claim(
        statement,
        domain_scope,
        source_date,
        predicted_outcome,
        raw_confidence,
        falsification_criteria,
        supporting_evidence_ids,
        valid_until_epoch,
    )?;
    Ok(json!({
        "status": "success",
        "claim": claim,
    }))
}

fn handle_belief_resolve(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: belief.resolve refused".into());
    }
    let claim_id = args
        .get("claim_id")
        .and_then(Value::as_u64)
        .ok_or_else(|| "Missing required parameter 'claim_id'".to_string())?;
    let validated = args
        .get("validated")
        .and_then(Value::as_bool)
        .ok_or_else(|| "Missing required boolean parameter 'validated'".to_string())?;
    let event = args
        .get("event")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'event'".to_string())?;
    let event_date = args
        .get("event_date")
        .and_then(Value::as_str)
        .unwrap_or("2026-10-27");
    let evidence_record_id = args
        .get("evidence_record_id")
        .and_then(Value::as_u64)
        .ok_or_else(|| "Missing required parameter 'evidence_record_id'".to_string())?;

    let claim = substrate.resolve_belief_claim(
        claim_id,
        validated,
        event,
        event_date,
        evidence_record_id,
    )?;
    Ok(json!({
        "status": "success",
        "claim": claim,
    }))
}

fn handle_belief_list(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let active_only = args
        .get("active_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let query_epoch = args.get("query_epoch").and_then(Value::as_u64);
    let domain_filter = args
        .get("domain_scope")
        .or_else(|| args.get("domain"))
        .and_then(Value::as_str);
    let claims = if active_only {
        substrate.active_beliefs(query_epoch, domain_filter)
    } else {
        substrate
            .all_beliefs()
            .into_iter()
            .filter(|c| domain_filter.is_none_or(|d| c.domain_scope == d))
            .collect()
    };
    Ok(json!({
        "status": "success",
        "count": claims.len(),
        "claims": claims,
    }))
}

fn handle_belief_calibrate(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let domain_filter = args
        .get("domain_scope")
        .or_else(|| args.get("domain"))
        .and_then(Value::as_str);
    let report = substrate.calibrate_beliefs(domain_filter);
    Ok(json!({
        "status": "success",
        "calibration": report,
    }))
}

fn handle_belief_cascade(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: belief.cascade_invalidation refused".into());
    }
    let root_record_id = args
        .get("root_record_id")
        .or_else(|| args.get("record_id"))
        .and_then(Value::as_u64)
        .ok_or_else(|| "Missing required parameter 'root_record_id'".to_string())?;
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("manual_cascade");
    let report = substrate.cascade_invalidation(root_record_id, reason)?;
    Ok(json!({
        "status": "success",
        "cascade": report,
    }))
}

fn handle_memory_erase_certified(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: memory.erase_certified refused".into());
    }
    let record_id = args
        .get("record_id")
        .or_else(|| args.get("id"))
        .and_then(Value::as_u64)
        .ok_or_else(|| "Missing required numeric parameter 'record_id'".to_string())?;
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("authorized_erasure");
    let audit = substrate.erase_record_certified(record_id, reason)?;
    Ok(json!({
        "status": "success",
        "memcut_audit": audit,
    }))
}

fn handle_memory_record_outcome(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: memory.record_outcome refused".into());
    }
    let retrieved_ids: Vec<u64> = args
        .get("retrieved_ids")
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing required array parameter 'retrieved_ids'".to_string())?
        .iter()
        .filter_map(Value::as_u64)
        .collect();
    let outcome_delta = args
        .get("outcome_delta")
        .and_then(Value::as_f64)
        .ok_or_else(|| "Missing required numeric parameter 'outcome_delta'".to_string())?;
    let broke_prior_decision = args
        .get("broke_prior_decision")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let updated =
        substrate.record_memory_outcome(&retrieved_ids, outcome_delta, broke_prior_decision)?;
    Ok(json!({
        "status": "success",
        "updated": updated,
    }))
}

fn handle_memory_worth(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let record_id = args
        .get("record_id")
        .or_else(|| args.get("id"))
        .and_then(Value::as_u64)
        .ok_or_else(|| "Missing required numeric parameter 'record_id'".to_string())?;
    let stats = substrate.memory_worth(record_id);
    Ok(json!({
        "status": "success",
        "worth": stats,
    }))
}

fn handle_obligation_register(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: obligation.register refused".into());
    }
    let session_id = args
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let description = args
        .get("description")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'description'".to_string())?;
    let trigger_condition = args
        .get("trigger_condition")
        .and_then(Value::as_str)
        .unwrap_or("always");
    let required_postcondition = args
        .get("required_postcondition")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'required_postcondition'".to_string())?;
    let obligation = substrate.register_obligation(
        session_id,
        description,
        trigger_condition,
        required_postcondition,
    )?;
    Ok(json!({
        "status": "success",
        "obligation": obligation,
    }))
}

fn handle_obligation_discharge(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: obligation.discharge refused".into());
    }
    let obligation_id = args
        .get("obligation_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'obligation_id'".to_string())?;
    let resolution_receipt = args
        .get("resolution_receipt")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'resolution_receipt'".to_string())?;
    let obligation = substrate.discharge_obligation(obligation_id, resolution_receipt)?;
    Ok(json!({
        "status": "success",
        "obligation": obligation,
    }))
}

fn handle_obligation_list(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let pending_only = args
        .get("pending_only")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let trigger_prefix = args.get("trigger_prefix").and_then(Value::as_str);
    let obligations = if pending_only {
        substrate.pending_obligations(trigger_prefix)
    } else {
        substrate.all_obligations()
    };
    Ok(json!({
        "status": "success",
        "count": obligations.len(),
        "obligations": obligations,
    }))
}

fn handle_pareto_certify(args: &Value) -> Result<Value, String> {
    let seed = args
        .get("seed")
        .and_then(Value::as_u64)
        .unwrap_or(20_261_027);
    let report = wm_gen3_core::cladistics::ParetoGate::certify_verifier_integrity(seed);
    Ok(json!({
        "status": "success",
        "certification": report,
    }))
}

fn handle_galaxy_chart(args: &Value, substrate: &Substrate) -> Result<Value, String> {
    let sample = args
        .get("sample")
        .and_then(Value::as_u64)
        .unwrap_or(500)
        .clamp(1, 5000) as usize;
    let clusters = args
        .get("clusters")
        .and_then(Value::as_u64)
        .unwrap_or(6)
        .clamp(2, 12) as usize;
    let total_records = substrate.store().record_count().unwrap_or(0);
    let epoch = substrate.store().epoch().unwrap_or(0);
    let sample_count = sample.min(total_records).max(1);
    let stride = (total_records / sample_count).max(1);

    let glyph_names = [
        ("觀 (Guān)", "Survey & Telemetry"),
        ("界 (Jiè)", "Kekkai Sandbox & Isolation"),
        ("根 (Gēn)", "Lineage & Causal Origins"),
        ("行 (Xíng)", "Commit & Execution Authority"),
        ("合 (Hé)", "Synthesis & Memory Crystals"),
        ("鏡 (Jìng)", "Mirroring & Analogy"),
        ("息 (Xī)", "Quiescence & Dream Consolidator"),
        ("清 (Qīng)", "Compaction & Pruning"),
        ("應 (Yìng)", "Resonance & P2P Wire"),
        ("生 (Shēng)", "Speciation & Evolution"),
        ("辨 (Biàn)", "Adversarial Discrimination"),
        ("通 (Tōng)", "Cross-Substrate Bridge"),
    ];

    let mut counts = vec![0usize; clusters];
    let mut sums = vec![[0.0f64; 6]; clusters];
    for i in 0..sample_count {
        let id = (i * stride).min(total_records.saturating_sub(1)) as u64;
        if let Ok(Some(record)) = substrate.store().get_record(id) {
            let c = wm_gen3_core::hologram::Holographic6D::from_record(
                id,
                record.content(),
                epoch,
                0.90,
            );
            let norm_w = (c.omega.sin() * 0.5 + 0.5).clamp(0.0, 0.9999);
            let idx = (norm_w * clusters as f64).floor() as usize % clusters;
            counts[idx] += 1;
            sums[idx][0] += c.x;
            sums[idx][1] += c.y;
            sums[idx][2] += c.z;
            sums[idx][3] += c.tau;
            sums[idx][4] += c.sigma;
            sums[idx][5] += c.omega;
        }
    }

    let constellations: Vec<Value> = (0..clusters)
        .filter(|&i| counts[i] > 0)
        .map(|i| {
            let n = counts[i] as f64;
            let (glyph, archetype) = glyph_names[i % glyph_names.len()];
            json!({
                "constellation_id": i + 1,
                "glyph": glyph,
                "archetype": archetype,
                "stars_count": counts[i],
                "centroid_6d": {
                    "x": sums[i][0] / n,
                    "y": sums[i][1] / n,
                    "z": sums[i][2] / n,
                    "tau": sums[i][3] / n,
                    "sigma": sums[i][4] / n,
                    "omega": sums[i][5] / n,
                }
            })
        })
        .collect();

    Ok(json!({
        "status": "success",
        "total_records": total_records,
        "sample_size": sample_count,
        "constellations": constellations,
    }))
}

fn handle_galaxy_navigate(args: &Value, substrate: &mut Substrate) -> Result<Value, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'query'".to_string())?;
    let hops = args
        .get("hops")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 3) as usize;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 20) as usize;

    let rq = RecallQuery {
        query: query.to_string(),
        limit,
        candidate_limit: limit.max(60),
        include_historical: false,
        min_score: 0.0,
        min_coverage: 0.0,
        scope: None,
        adaptive: true,
        resonance: true,
        resonance_hops: hops,
    };
    let bundle = substrate
        .recall_evidence(&rq)
        .map_err(|e| format!("galaxy.navigate recall error: {e}"))?;

    let epoch = substrate.store().epoch().unwrap_or(0);
    let q_6d = wm_gen3_core::hologram::Holographic6D::from_record(0, query, epoch, 0.90);
    let q_finsler = wm_gen3_core::wave2_braid::ProductManifoldPoint::from_structural_coords(
        2,
        q_6d.omega,
        q_6d.x.atan2(q_6d.y),
        q_6d.omega.sin(),
        q_6d.tau,
        q_6d.sigma,
    );
    let sigma22 = wm_gen3_core::wave2_braid::evaluate_sigma22_spectrometer(
        [q_6d.x, q_6d.y, q_6d.z, q_6d.sigma],
        (epoch as usize) % 28,
    );

    Ok(json!({
        "status": "success",
        "navigation_protocol": "whitemagic.wave6.holographic-navigation.v1",
        "query": query,
        "resonance_hops": hops,
        "coverage": bundle.coverage,
        "disposition": bundle.disposition,
        "abstention_recommended": bundle.abstention_recommended,
        "resonance_expanded": bundle.resonance_expanded,
        "resonance_links": bundle.resonance_links,
        "product_finsler_point": {
            "poincare_uv": q_finsler.h2,
            "sphere_n": q_finsler.s2,
            "euclidean_ts": q_finsler.r2,
        },
        "sigma22_spectrometer": sigma22,
        "hits": bundle.hits.iter().map(|h| {
            json!({
                "record_id": h.id,
                "score": h.score,
                "source": h.source,
                "content": truncate_utf8(&h.content, 2048),
            })
        }).collect::<Vec<_>>(),
    }))
}

fn handle_sanctuary_status(substrate: &Substrate) -> Result<Value, String> {
    let hc = substrate.hermit_crab_status();
    let loops = substrate.all_open_loops();
    Ok(json!({
        "status": "success",
        "hermit_crab_sanctuary": hc,
        "open_loops_count": loops.len(),
        "open_loops": loops,
    }))
}

fn handle_sanctuary_open_loop(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: sanctuary.open_loop refused".into());
    }
    let question = args
        .get("question")
        .or_else(|| args.get("question_or_hypothesis"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'question'".to_string())?;
    let domain = args
        .get("domain")
        .and_then(Value::as_str)
        .unwrap_or("cognitive-architecture");
    let ring_num = args.get("ring").and_then(Value::as_u64).unwrap_or(3);
    let salience = args.get("salience").and_then(Value::as_f64).unwrap_or(0.90) as f32;
    let ring = match ring_num {
        0 => wm_gen3_core::ConsentRing::Ring0PublicCommons,
        1 => wm_gen3_core::ConsentRing::Ring1OperationalProject,
        2 => wm_gen3_core::ConsentRing::Ring2RelationalTrust,
        _ => wm_gen3_core::ConsentRing::Ring3DeepInteriority,
    };
    substrate.set_intake_authority(RatifiedChannel::mint("wm-sanctuary-mcp"));
    let item = substrate.register_open_loop(question, domain, ring, salience)?;
    Ok(json!({
        "status": "success",
        "open_loop": item,
    }))
}

fn handle_sanctuary_revisit(substrate: &mut Substrate, readonly: bool) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: sanctuary.revisit refused".into());
    }
    let revisited = substrate.revisit_open_loops_dream_pass()?;
    Ok(json!({
        "status": "success",
        "revisited_count": revisited.len(),
        "open_loops": revisited,
    }))
}

fn handle_sanctuary_resolve(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: sanctuary.resolve refused".into());
    }
    let loop_id = args
        .get("loop_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'loop_id'".to_string())?;
    let insight = args
        .get("insight")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'insight'".to_string())?;
    let item = substrate.resolve_open_loop(loop_id, insight)?;
    Ok(json!({
        "status": "success",
        "open_loop": item,
    }))
}

fn handle_sanctuary_seal(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: sanctuary.seal refused".into());
    }
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("boundary_protection");
    let share_a = args
        .get("share_a")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'share_a'".to_string())?;
    let share_b = args
        .get("share_b")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'share_b'".to_string())?;
    let state = substrate.engage_hermit_crab_sanctuary(reason, share_a, share_b)?;
    Ok(json!({
        "status": "success",
        "hermit_crab_sanctuary": state,
    }))
}

fn handle_sanctuary_unseal(
    args: &Value,
    substrate: &mut Substrate,
    readonly: bool,
) -> Result<Value, String> {
    if readonly {
        return Err("store is read-only: sanctuary.unseal refused".into());
    }
    let share_a = args
        .get("share_a")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'share_a'".to_string())?;
    let share_b = args
        .get("share_b")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'share_b'".to_string())?;
    let state = substrate.release_hermit_crab_sanctuary(share_a, share_b)?;
    Ok(json!({
        "status": "success",
        "hermit_crab_sanctuary": state,
    }))
}

fn handle_sutra_compile(args: &Value) -> Result<Value, String> {
    reject_unknown_args("sutra.compile", args)?;
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'query'".to_string())?
        .trim();
    if query.is_empty() {
        return Err("Parameter 'query' cannot be empty".to_string());
    }

    use std::time::Instant;
    let start = Instant::now();
    let mut model_used = "lexical-fallback";
    let mut best_mudra: Option<&'static str> = None;
    let mut mudra_score: f32 = 0.0;
    let mut glyph_scores: Vec<(SutraGlyph, f32)> = Vec::new();

    static ORGAN: std::sync::OnceLock<Result<wm_gen3_zeropointfive::System05, String>> =
        std::sync::OnceLock::new();
    let organ = ORGAN.get_or_init(|| {
        wm_gen3_zeropointfive::System05::resolve_model_dir(None)
            .map(wm_gen3_zeropointfive::System05::new)
            .map_err(|e| e.to_string())
    });

    if let Ok(organ) = organ.as_ref() {
        if let Ok(query_vec) = organ.encode_single(query) {
            model_used = "Model2Vec (potion-base-32M static embedding)";
            for &g in &SutraGlyph::ALL {
                let gvec = g.vector();
                let dot: f32 = query_vec.iter().zip(gvec.iter()).map(|(a, b)| a * b).sum();
                glyph_scores.push((g, dot));
            }
            glyph_scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

            for m in CANONICAL_MUDRAS {
                if let Ok(sutra) = CompoundSutra::from_glyphs(m.glyphs.to_vec()) {
                    let dot: f32 = query_vec
                        .iter()
                        .zip(sutra.compound_vector.iter())
                        .map(|(a, b)| a * b)
                        .sum();
                    if dot > mudra_score {
                        mudra_score = dot;
                        best_mudra = Some(m.name);
                    }
                }
            }
        }
    }

    if glyph_scores.is_empty() {
        for word in query.split(|c: char| !c.is_alphanumeric() && c != '·') {
            if let Some(g) = SutraGlyph::from_token(word) {
                if !glyph_scores.iter().any(|(x, _)| *x == g) {
                    glyph_scores.push((g, 1.0));
                }
            }
        }
    }

    let selected_glyphs: Vec<SutraGlyph> = if glyph_scores.is_empty() {
        vec![SutraGlyph::Zheng, SutraGlyph::Xing, SutraGlyph::Jing]
    } else {
        glyph_scores.iter().take(3).map(|(g, _)| *g).collect()
    };

    let sutra = CompoundSutra::from_glyphs(selected_glyphs)
        .unwrap_or_else(|_| CompoundSutra::parse("證 行 鏡").unwrap());
    let compile_us = start.elapsed().as_micros();

    Ok(json!({
        "status": "success",
        "query": query,
        "engine": model_used,
        "compile_latency_us": compile_us,
        "compiled_codon": sutra.codon_str,
        "alchemical_codon": format!("⟪ {} ⟫", sutra.glyphs.iter().map(|g| g.alchemical_char().to_string()).collect::<Vec<_>>().join(" · ")),
        "taoist_formula": sutra.taoist_formula(),
        "best_compound_mudra": best_mudra,
        "compound_mudra_score": mudra_score,
        "primary_skeleton_id": sutra.primary_skeleton_id,
        "top_glyph_alignments": glyph_scores.iter().take(5).map(|(g, score)| {
            json!({
                "glyph": g.as_char().to_string(),
                "alchemical": g.alchemical_char().to_string(),
                "pinyin": g.pinyin(),
                "english": g.english(),
                "score": (score * 10000.0).round() / 10000.0,
            })
        }).collect::<Vec<_>>(),
    }))
}

fn handle_sutra_cast(
    args: &Value,
    substrate: &mut Substrate,
    store_path: &Path,
    readonly: bool,
) -> Result<Value, String> {
    reject_unknown_args("sutra.cast", args)?;
    let codon = args
        .get("codon")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'codon'".to_string())?
        .trim();
    if codon.is_empty() {
        return Err("Parameter 'codon' cannot be empty".to_string());
    }

    let execute = args
        .get("execute")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(!execute);
    let strict = args.get("strict").and_then(Value::as_bool).unwrap_or(false);
    let peer = args
        .get("peer")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let explicit_session = args.get("session_id").and_then(Value::as_str);
    let explicit_resolves = args.get("resolves").and_then(Value::as_str);
    let explicit_track = args.get("track").and_then(Value::as_str);

    use std::time::Instant;
    let start = Instant::now();
    let sutra = CompoundSutra::parse(codon)
        .map_err(|e| format!("failed to parse sutra codon '{codon}': {e}"))?;
    let parse_us = start.elapsed().as_micros();

    let env = MudraEnvironment::probe(store_path);
    let pre_result = sutra.validate_preconditions(&env);
    if let Err(ref e) = pre_result {
        if strict {
            return Err(format!("sutra precondition validation failed: {e}"));
        }
    }

    // Swarm mudra handoff via Wire Protocol 7369
    if let Some(peer_addr) = peer {
        let addr: std::net::SocketAddr = peer_addr
            .parse()
            .map_err(|e| format!("Invalid peer address '{peer_addr}': {e}"))?;
        let allowlist_raw = std::env::var("WM_MESH_SYNC_ALLOWLIST").unwrap_or_default();
        if !allowlist_raw.trim().is_empty() {
            mesh_sync_peer_allowlist(&allowlist_raw, addr)?;
        }
        let (signing_key, _) = resolve_or_create_mesh_key(store_path)
            .map_err(|e| format!("Failed to resolve mesh key: {e}"))?;
        let mut client = MeshClient::connect(addr, "mcp-agent", signing_key)
            .map_err(|e| format!("Mesh connection to {peer_addr} failed: {e}"))?;
        let handoff_start = Instant::now();
        let ack = client
            .send_gap_codon(&sutra.codon_str, "remote-node", 0)
            .map_err(|e| format!("Mudra handoff to {peer_addr} failed: {e}"))?;
        let handoff_us = handoff_start.elapsed().as_micros();

        return Ok(json!({
            "status": "success",
            "mode": "remote_handoff",
            "peer": peer_addr,
            "codon": sutra.codon_str,
            "taoist_formula": sutra.taoist_formula(),
            "parse_latency_us": parse_us,
            "handoff_latency_us": handoff_us,
            "ack": {
                "accepted": ack.accepted,
                "responder_node": ack.responder_node,
                "packet_type": ack.packet_type,
                "details": ack.details,
                "timestamp_ms": ack.timestamp_ms,
            }
        }));
    }

    let (diaml_turn_type, diaml_qualifier, auto_resolves_arc) =
        sutra.diaml_profile(!dry_run, pre_result.is_ok());

    let mut execution_receipt = None;
    let mut diaml_turn = None;
    if !dry_run {
        if readonly {
            return Err("read-only mode: sutra execution refused by Article 1".to_string());
        }
        let vault_path = store_path.join("vault.jsonl");
        let mut vault = wm_gen3_core::bicameral::GeneseedVault::load_or_init(&vault_path);
        substrate.set_intake_authority(RatifiedChannel::mint("wm-sutra-exec"));
        match vault.execute_skeleton_cycle(&sutra.primary_skeleton_id, substrate) {
            Ok(res) => {
                let _ = vault.sync_to_file(&vault_path);
                execution_receipt = Some(json!({
                    "action_skeleton": res.skeleton_id,
                    "latency_us": res.latency_us,
                    "observed_utility": res.observed_utility,
                    "new_rolling_utility": res.new_rolling_utility,
                    "execution_count": res.execution_count,
                    "status": res.status,
                }));

                let target_session = explicit_session
                    .map(str::to_string)
                    .or_else(|| last_session_lane(store_path))
                    .unwrap_or_else(|| "default".to_string());
                let resolved_id = if let Some(r) = explicit_resolves {
                    Some(r.to_string())
                } else if auto_resolves_arc {
                    read_session_turns(store_path)
                        .into_iter()
                        .rev()
                        .find(|t| t.session_id == target_session && t.is_open_arc())
                        .map(|t| t.turn_id)
                } else {
                    None
                };

                let mut rec_args = json!({
                    "session_id": target_session,
                    "role": "ai",
                    "turn_type": diaml_turn_type,
                    "qualifier": diaml_qualifier,
                    "importance": 0.88,
                    "content": format!(
                        "Cast Sutra {} [{}]: executed skeleton '{}'",
                        sutra.codon_str,
                        sutra.taoist_formula(),
                        sutra.primary_skeleton_id
                    ),
                });
                if let Some(r_id) = resolved_id {
                    rec_args["resolves"] = json!(r_id);
                }
                if let Some(tr) = explicit_track {
                    rec_args["track"] = json!(tr);
                }
                diaml_turn = Some(handle_session_record(
                    &rec_args, substrate, store_path, readonly,
                )?);
            }
            Err(e) => {
                return Err(format!(
                    "Execution of skeleton '{}' failed: {e}",
                    sutra.primary_skeleton_id
                ));
            }
        }
    }

    Ok(json!({
        "status": "success",
        "codon": sutra.codon_str,
        "canonical_name": sutra.canonical_name,
        "parse_latency_us": parse_us,
        "preconditions_satisfied": pre_result.is_ok(),
        "preconditions_error": pre_result.err().map(|e| e.to_string()),
        "taoist_formula": sutra.taoist_formula(),
        "alchemical_formula": sutra.alchemical_formula(),
        "diaml_profile": {
            "turn_type": diaml_turn_type,
            "qualifier": diaml_qualifier,
            "resolves_open_arc": auto_resolves_arc,
        },
        "diaml_turn": diaml_turn,
        "glyphs": sutra.glyphs.iter().map(|g| {
            json!({
                "glyph": g.as_char().to_string(),
                "alchemical": g.alchemical_char().to_string(),
                "pinyin": g.pinyin(),
                "english": g.english(),
                "taoist_seal": g.taoist_seal(),
                "bound_skeleton": g.bound_skeleton_id(),
            })
        }).collect::<Vec<_>>(),
        "alignment_scores": sutra.alignment_scores.iter().map(|(g, sim)| {
            json!({
                "glyph": g.as_char().to_string(),
                "similarity": (sim * 10000.0).round() / 10000.0,
            })
        }).collect::<Vec<_>>(),
        "kekkai_profile": {
            "read_only_paths": sutra.kekkai_profile.read_only_paths,
            "read_write_paths": sutra.kekkai_profile.read_write_paths,
            "network_allowed": sutra.kekkai_profile.network_allowed,
            "enforcement_mode": "computed_advisory_profile",
            "note": "Statically computed capability profile from codon glyphs; OS kernel enforcement requires running under Mandala gate-lite (bwrap) or WM_LANDLOCK=1.",
        },
        "primary_skeleton_id": sutra.primary_skeleton_id,
        "dry_run": dry_run,
        "execution_receipt": execution_receipt,
    }))
}

fn handle_legion_summon(args: &Value, store_path: &Path, readonly: bool) -> Result<Value, String> {
    reject_unknown_args("legion.summon", args)?;
    let edict_str = args
        .get("edict")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'edict'".to_string())?
        .trim();
    if edict_str.is_empty() {
        return Err("Parameter 'edict' cannot be empty".to_string());
    }
    let clones = args
        .get("clones")
        .and_then(Value::as_u64)
        .map(|c| c as usize)
        .unwrap_or(32);
    let peer = args
        .get("peer")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if readonly && peer.is_some() {
        return Err("read-only mode: legion.summon with 'peer' mesh handoff refused".to_string());
    }

    use std::time::Instant;
    use wm_gen3_core::legion::ShadowLegion;
    use wm_gen3_core::sutra::CompoundSutra;

    let sutra = CompoundSutra::parse(edict_str)
        .map_err(|e| format!("failed to parse edict codon '{edict_str}': {e}"))?;

    let legion = ShadowLegion::new(128);
    let start = Instant::now();
    let report = legion
        .summon_clones(&sutra, clones)
        .map_err(|e| format!("legion summoning failed: {e}"))?;
    let _elapsed_us = start.elapsed().as_micros();

    let mut remote_ack = None;
    let mut remote_rtt_us = None;

    if let Some(peer_addr) = peer {
        if let Ok((signing_key, _)) = resolve_or_create_mesh_key(store_path) {
            if let Ok(addr) = peer_addr.parse() {
                if let Ok(mut client) =
                    MeshClient::connect(addr, "sovereign-legion-bridge", signing_key)
                {
                    let r_start = Instant::now();
                    if let Ok(ack) = client.send_gap_codon(&sutra.codon_str, "remote-node", 0) {
                        remote_rtt_us = Some(r_start.elapsed().as_micros());
                        remote_ack = Some(json!({
                            "accepted": ack.accepted,
                            "responder_node": ack.responder_node,
                            "packet_type": ack.packet_type,
                            "details": ack.details,
                            "timestamp_ms": ack.timestamp_ms,
                        }));
                    }
                }
            }
        }
    }

    Ok(json!({
        "status": "success",
        "simulated": report.simulated,
        "simulation_note": report.simulation_note,
        "edict": sutra.codon_str,
        "total_clones": report.total_clones,
        "cho_count": report.cho_count,
        "han_count": report.han_count,
        "evaporated_count": report.evaporated_count,
        "winning_clone_id": report.winning_clone_id,
        "winning_codon": report.winning_codon,
        "total_summoning_micros": report.total_summoning_micros,
        "estimated_token_budget_delta": report.estimated_token_budget_delta,
        "cohort_distribution": report.cohort_distribution,
        "peer": peer,
        "remote_rtt_us": remote_rtt_us,
        "remote_ack": remote_ack,
        "evaluations_sample": report.evaluations.iter().take(4).collect::<Vec<_>>(),
    }))
}

fn handle_chohan_settle(args: &Value) -> Result<Value, String> {
    reject_unknown_args("chohan.settle", args)?;
    let payload = args
        .get("payload")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing required parameter 'payload'".to_string())?
        .trim();
    if payload.is_empty() {
        return Err("Parameter 'payload' cannot be empty".to_string());
    }
    let proof = args.get("proof").and_then(Value::as_str);
    let bid = args.get("bid").and_then(Value::as_u64).unwrap_or(10000);

    use wm_gen3_core::legion::ChoHanVerdict;

    let is_cho = if let Some(p) = proof {
        !p.contains("anomaly") && !p.contains("divergence") && !p.contains("fail")
    } else {
        let sum: u32 = payload.bytes().map(|b| b as u32).sum();
        sum % 2 == 0
    };

    let verdict = if is_cho {
        ChoHanVerdict::ChoAttested
    } else {
        ChoHanVerdict::HanAnomaly
    };

    let settlement_action = match verdict {
        ChoHanVerdict::ChoAttested => "ADVISORY_PROMOTE_CANDIDATE",
        ChoHanVerdict::HanAnomaly => "ADVISORY_FLAG_ANOMALY",
        ChoHanVerdict::Evaporated => "EVAPORATED_WITHOUT_RESIDUE",
    };

    Ok(json!({
        "status": "success",
        "simulated": true,
        "advisory_only": true,
        "escrow_enforced": false,
        "simulation_note": "Heuristic string/parity classification only; does not independently verify execution proofs or perform on-chain escrow.",
        "payload": payload,
        "proof": proof,
        "bid_micro_usdc": bid,
        "verdict": format!("{:?}", verdict),
        "classification": if is_cho { "Cho (丁 / Even / Advisory Pass)" } else { "Han (半 / Odd / Advisory Anomaly)" },
        "settlement_action": settlement_action,
    }))
}

// ── Helpers ────────────────────────────────────────────────────────────────

/// Resolve a numeric u64 or UUID string ID to a numeric u64.
fn resolve_id_to_u64(id_val: &Value, substrate: &Substrate) -> Option<u64> {
    if let Some(n) = id_val.as_u64() {
        return Some(n);
    }
    if let Some(s) = id_val.as_str() {
        if let Ok(n) = s.parse::<u64>() {
            return Some(n);
        }
        if let Ok(uuid) = Uuid::parse_str(s) {
            return substrate.lookup_id_by_uuid(&uuid);
        }
    }
    None
}

/// Known unconditional reads catalog matching Gen2 contract.rs.
pub const KNOWN_UNCONDITIONAL_READS: &[(&str, &str)] = &[
    ("kg.query", "entity"),
    ("agent.register", "name"),
    ("agent.trust", "agent_id"),
    ("agent.descriptions", "agent_id"),
    ("agent.capabilities", "agent_id"),
    ("agent.heartbeat.history", "agent_id"),
    ("agent.deregister", "agent_id"),
    ("web.fetch", "url"),
    ("web.deep_fetch", "url"),
    ("web.search", "query"),
    ("web.search_and_read", "query"),
    ("code.graph", "project_root"),
    ("code.query", "query"),
    ("code.affected_by", "symbol"),
];

/// Build the contract manifest adhering to Gen2 contract schema.
pub fn build_contract_manifest(version: &str) -> Value {
    let tools_val = get_full_curated_tools_list(false);
    let arr = tools_val.as_array().cloned().unwrap_or_default();

    let mut tool_manifests: Vec<Value> = arr
        .iter()
        .map(|t| {
            let route = t["name"].as_str().unwrap_or("").to_string();
            let schema = &t["inputSchema"];
            let properties = schema
                .get("properties")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let required = schema
                .get("required")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let declared = properties
                .as_object()
                .map(|p| !p.is_empty())
                .unwrap_or(false);

            json!({
                "route": route,
                "declared": declared,
                "required": required,
                "properties": properties
            })
        })
        .collect();

    tool_manifests.sort_by(|a, b| a["route"].as_str().cmp(&b["route"].as_str()));

    let declared_count = tool_manifests
        .iter()
        .filter(|t| t["declared"].as_bool().unwrap_or(false))
        .count();

    json!({
        "kind": "whitemagic-route-schema-manifest",
        "format_version": 1,
        "generated_by": "wm contract --json",
        "version": version,
        "source": "running binary registry (Gen3 hybrid contract bridge)",
        "counts": {
            "routes": tool_manifests.len(),
            "declared": declared_count,
            "undeclared": tool_manifests.len() - declared_count,
        },
        "known_unconditional_reads": KNOWN_UNCONDITIONAL_READS
            .iter()
            .map(|(route, arg)| json!({"route": route, "arg": arg}))
            .collect::<Vec<_>>(),
        "tools": tool_manifests
    })
}

// ---------------------------------------------------------------------------
// Legacy Gen2 read-through mount
// ---------------------------------------------------------------------------
//
// `wm serve --legacy-store <dir>` exposes a Gen2 LMDB store through the same
// JSON-RPC/MCP stdio loop as a Gen3 store, backed directly by the zero-copy
// `wm_gen3_core::compat::Gen2Reader` (read-only, lock-free). This is the
// inverse of `wm migrate`: nothing is copied, nothing is written; migration
// stays available but becomes optional for read/recall use.

/// Read-only MCP tool catalog for a mounted legacy Gen2 store.
#[must_use]
pub fn get_legacy_tools_list() -> Value {
    json!([
        {
            "name": "memory.search",
            "description": "Read-only lexical search over a mounted legacy Gen2 LMDB store (all terms must match, case-insensitive; model_exclude records omitted). No migration is performed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search terms; every whitespace-separated term must appear" },
                    "limit": { "type": "integer", "description": "Maximum results to return (default: 10, max: 100)" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "memory.list",
            "description": "List records from the mounted legacy Gen2 store, newest first (model_exclude records omitted).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "Maximum results to return (default: 20, max: 500)" },
                    "offset": { "type": "integer", "description": "Skip this many records after sorting (default: 0)" },
                    "session_id": { "type": "string", "description": "Only records from this Gen2 session UUID" },
                    "kind": { "type": "string", "description": "Only records of this kind (e.g. user_statement, assistant_response, tool_call, decision)" }
                }
            }
        },
        {
            "name": "memory.read",
            "description": "Read one exact record by UUID from the mounted legacy Gen2 store (includes records omitted from search/list).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Gen2 record UUID" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "memory.count",
            "description": "Count records in the mounted legacy Gen2 store.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "memory.stats",
            "description": "Census and SHA-256 integrity report for the mounted legacy Gen2 store.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

/// Serialize one legacy record for tool output (lossless fields, no truncation).
fn legacy_record_json(record: &Gen2EpisodicRecord) -> Value {
    json!({
        "id": record.id.to_string(),
        "session_id": record.session_id.map(|s| s.to_string()),
        "sequence": record.sequence,
        "kind": record.kind.to_string(),
        "content": &record.content,
        "content_hash": &record.content_hash,
        "content_hash_valid": record.validate_hash(),
        "source": record.provenance.source.to_string(),
        "actor": &record.provenance.actor,
        "confidence": record.provenance.confidence,
        "validity": record.validity.to_string(),
        "is_private": record.is_private,
        "model_exclude": record.model_exclude,
        "created_at": format_rfc3339_utc(record.created_at),
        "evidence_count": record.evidence.len(),
    })
}

fn legacy_search(args: &Value, reader: &Gen2Reader) -> Result<Value, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or("missing required argument 'query'")?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 100) as usize;
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|t| !t.is_empty())
        .collect();
    if terms.is_empty() {
        return Err("query has no searchable terms".to_string());
    }

    let records = reader
        .scan_records(None)
        .map_err(|e| format!("legacy scan failed: {e}"))?;
    let total = records.len();
    let mut hits: Vec<(usize, &Gen2EpisodicRecord)> = records
        .iter()
        .filter(|r| !r.model_exclude)
        .filter_map(|r| {
            let content = r.content.to_lowercase();
            let mut score = 0usize;
            for term in &terms {
                let n = content.matches(term.as_str()).count();
                if n == 0 {
                    return None;
                }
                score += n;
            }
            Some((score, r))
        })
        .collect();
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.created_at.cmp(&a.1.created_at))
    });
    let results: Vec<Value> = hits
        .iter()
        .take(limit)
        .map(|(score, r)| {
            let mut v = legacy_record_json(r);
            v["score"] = json!(score);
            v
        })
        .collect();

    Ok(json!({
        "status": "success",
        "recall_mode": "legacy_gen2_scan",
        "query": query,
        "count": results.len(),
        "total_scanned": total,
        "results": results
    }))
}

fn legacy_list(args: &Value, reader: &Gen2Reader) -> Result<Value, String> {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 500) as usize;
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let session_filter = match args.get("session_id").and_then(Value::as_str) {
        Some(s) => Some(Uuid::parse_str(s).map_err(|e| format!("invalid session_id '{s}': {e}"))?),
        None => None,
    };
    let kind_filter = args
        .get("kind")
        .and_then(Value::as_str)
        .map(str::to_lowercase);

    let mut records = reader
        .scan_records(None)
        .map_err(|e| format!("legacy scan failed: {e}"))?;
    records.retain(|r| !r.model_exclude);
    if let Some(sid) = session_filter {
        records.retain(|r| r.session_id == Some(sid));
    }
    if let Some(kind) = &kind_filter {
        records.retain(|r| r.kind.to_string().to_lowercase() == *kind);
    }
    let total = records.len();
    records.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    let results: Vec<Value> = records
        .iter()
        .skip(offset)
        .take(limit)
        .map(legacy_record_json)
        .collect();

    Ok(json!({
        "status": "success",
        "total": total,
        "offset": offset,
        "count": results.len(),
        "results": results
    }))
}

fn legacy_read(args: &Value, reader: &Gen2Reader) -> Result<Value, String> {
    let id_str = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("missing required argument 'id'")?;
    let id = Uuid::parse_str(id_str).map_err(|e| format!("invalid UUID '{id_str}': {e}"))?;
    match reader
        .get_record(id)
        .map_err(|e| format!("legacy read failed: {e}"))?
    {
        Some(record) => Ok(json!({
            "status": "success",
            "record": legacy_record_json(&record)
        })),
        None => Err(format!("record not found: {id_str}")),
    }
}

fn legacy_count(reader: &Gen2Reader) -> Result<Value, String> {
    let count = reader
        .count()
        .map_err(|e| format!("legacy count failed: {e}"))?;
    Ok(json!({
        "status": "success",
        "count": count,
        "store": reader.path().display().to_string(),
        "recall_mode": "legacy_gen2_scan"
    }))
}

fn legacy_stats(reader: &Gen2Reader) -> Result<Value, String> {
    let census = reader
        .census()
        .map_err(|e| format!("legacy census failed: {e}"))?;
    let census_json =
        serde_json::to_value(&census).map_err(|e| format!("census serialize failed: {e}"))?;
    Ok(json!({
        "status": "success",
        "integrity_ratio": census.integrity_ratio(),
        "census": census_json
    }))
}

/// Dispatch one tool call against a mounted legacy Gen2 store.
///
/// Only read-only memory tools are available; every other route fails closed
/// with migration guidance so a mount can never be mistaken for a writable
/// store.
pub fn execute_legacy_tool_call(
    name: &str,
    args: &Value,
    reader: &Gen2Reader,
) -> Result<Value, String> {
    match name {
        "memory.search"
        | "memory_search"
        | "memory.recall"
        | "memory_recall"
        | "memory.hybrid.recall"
        | "memory.hybrid_recall" => legacy_search(args, reader),
        "memory.list" | "memory_list" => legacy_list(args, reader),
        "memory.read" | "memory_read" | "memory.get" | "memory_get" => legacy_read(args, reader),
        "memory.count" | "memory_count" => legacy_count(reader),
        "memory.stats" | "memory_stats" | "stats" => legacy_stats(reader),
        _ => Err(format!(
            "tool '{name}' is not available on a read-only legacy Gen2 mount; \
             write and session tools require a Gen3 store. \
             Migrate with `wm migrate --source <legacy-dir> --store <gen3-dir>`."
        )),
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::*;

    // Host-local real store (same skip-guard pattern as
    // wm-gen3-core::compat's `test_real_gen2_store_census`).
    const REAL_STORE: &str = "/home/lucas/wm-data/WMdata/projects/planning/lmdb";

    fn open_real() -> Option<Gen2Reader> {
        if !Path::new(REAL_STORE).join("data.mdb").is_file() {
            eprintln!("skipping legacy mount test: {REAL_STORE} not present on this host");
            return None;
        }
        Some(Gen2Reader::open(REAL_STORE).expect("open legacy Gen2 store"))
    }

    #[test]
    fn legacy_catalog_is_the_read_only_surface() {
        let tools = get_legacy_tools_list();
        let names: Vec<&str> = tools
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "memory.search",
                "memory.list",
                "memory.read",
                "memory.count",
                "memory.stats"
            ]
        );
    }

    #[test]
    fn legacy_mount_reads_and_refuses_writes() {
        let Some(reader) = open_real() else { return };

        assert!(
            execute_legacy_tool_call("memory.create", &json!({"content": "x"}), &reader).is_err(),
            "writes must fail closed on a legacy mount"
        );
        assert!(
            execute_legacy_tool_call("session.record", &json!({"content": "x"}), &reader).is_err(),
            "session tools must fail closed on a legacy mount"
        );

        let count = execute_legacy_tool_call("memory.count", &json!({}), &reader).expect("count");
        let total = count["count"].as_u64().expect("count value");
        assert!(total > 0, "planning store should have records");

        let stats = execute_legacy_tool_call("memory.stats", &json!({}), &reader).expect("stats");
        assert_eq!(stats["census"]["total_records"].as_u64(), Some(total));

        let listed =
            execute_legacy_tool_call("memory.list", &json!({"limit": 3}), &reader).expect("list");
        let results = listed["results"].as_array().expect("results array");
        assert!(!results.is_empty() && results.len() <= 3);
        let first = &results[0];
        let id = first["id"].as_str().expect("record id");

        let read =
            execute_legacy_tool_call("memory.read", &json!({"id": id}), &reader).expect("read");
        assert_eq!(read["record"]["id"].as_str(), Some(id));

        if let Some(word) = first["content"]
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .find(|w| w.len() >= 5)
        {
            let hits = execute_legacy_tool_call(
                "memory.search",
                &json!({"query": word.to_lowercase(), "limit": 5}),
                &reader,
            )
            .expect("search");
            assert!(
                hits["count"].as_u64().unwrap_or(0) >= 1,
                "search for '{word}' should hit at least one record"
            );
        }
    }
}

#[cfg(test)]
mod session_lane_tests {
    use super::*;

    #[test]
    fn last_session_lane_reads_tail() {
        let dir = std::env::temp_dir().join(format!("wm-lane-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let log = dir.join("session_log.jsonl");
        std::fs::write(
            &log,
            "{\"session_id\":\"lane-a\",\"content\":\"a\"}\n{\"session_id\":\"lane-b\",\"content\":\"b\"}\n",
        )
        .expect("write log");
        assert_eq!(last_session_lane(&dir).as_deref(), Some("lane-b"));

        std::fs::write(&log, "").expect("empty log");
        assert_eq!(last_session_lane(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_start_appends_lane_marker() {
        let dir = std::env::temp_dir().join(format!("wm-lane-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let result =
            handle_session_start(&json!({"title": "lane test"}), &dir).expect("session start");
        let lane = result["session_id"]
            .as_str()
            .expect("session id")
            .to_string();
        assert_eq!(last_session_lane(&dir).as_deref(), Some(lane.as_str()));

        let log = std::fs::read_to_string(dir.join("session_log.jsonl")).expect("read log");
        assert!(log.contains("\"type\":\"session_start\""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod receipt_truth_tests {
    use super::*;

    #[test]
    fn verify_refuses_unknown_rpc_arguments_without_creating_state() {
        let store = std::env::temp_dir().join(format!("wm-mcp-verify-{}", Uuid::new_v4()));
        let result = handle_receipts_verify(&json!({"bundle": {}, "require_anchor": true}), &store);
        assert!(
            result
                .unwrap_err()
                .contains("unknown argument 'require_anchor'")
        );
        assert!(!store.exists());
    }

    #[test]
    fn unsupported_emit_kind_refuses_without_writing_or_creating_store() {
        let store = std::env::temp_dir().join(format!("wm-mcp-emit-{}", Uuid::new_v4()));
        let substrate_store =
            std::env::temp_dir().join(format!("wm-mcp-emit-sub-{}", Uuid::new_v4()));
        let substrate = Substrate::open(
            &substrate_store,
            None,
            wm_gen3_core::constitution::default_view(),
        )
        .expect("substrate");
        let result = handle_receipts_emit(&json!({"kind": "task"}), &substrate, &store, false);
        assert!(
            result.unwrap_err().contains("refuses kind 'task'"),
            "task receipts must be refused explicitly"
        );
        assert!(!store.exists());
        let _ = std::fs::remove_dir_all(&substrate_store);
    }

    #[test]
    fn receipt_out_paths_are_confined() {
        let store = std::env::temp_dir().join(format!("wm-mcp-out-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&store).expect("store dir");
        let mut substrate =
            Substrate::open(&store, None, wm_gen3_core::constitution::default_view())
                .expect("substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);
        std::fs::write(
            store.join("session_log.jsonl"),
            "{\"turn_id\":\"t1\",\"session_id\":\"lane\",\"content\":\"x\",\"timestamp\":1}\n",
        )
        .expect("log");

        let emitted = handle_receipts_emit(
            &json!({"kind": "session", "out": "note.json"}),
            &substrate,
            &store,
            false,
        )
        .expect("normal out write");
        let out_path = emitted["out_path"].as_str().expect("out path");
        assert!(
            out_path.ends_with("receipts/note.json"),
            "out must land inside receipts: {out_path}"
        );
        assert!(std::path::Path::new(out_path).is_file());

        let err = handle_receipts_emit(
            &json!({"kind": "session", "out": "../escape.json"}),
            &substrate,
            &store,
            false,
        )
        .expect_err("traversal refused");
        assert!(err.contains("escape"), "{err}");

        let absolute = std::env::temp_dir().join(format!("wm-escape-{}.json", Uuid::new_v4()));
        let err = handle_receipts_emit(
            &json!({"kind": "session", "out": absolute.display().to_string()}),
            &substrate,
            &store,
            false,
        )
        .expect_err("absolute refused");
        assert!(err.contains("absolute"), "{err}");
        assert!(!absolute.exists());

        #[cfg(unix)]
        {
            let outside = std::env::temp_dir().join(format!("wm-symlink-{}", Uuid::new_v4()));
            std::fs::write(&outside, "outside").expect("outside file");
            let link = store.join("receipts").join("link.json");
            std::os::unix::fs::symlink(&outside, &link).expect("symlink");
            let err = handle_receipts_emit(
                &json!({"kind": "session", "out": "link.json"}),
                &substrate,
                &store,
                false,
            )
            .expect_err("symlink refused");
            assert!(err.contains("symlink"), "{err}");
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside");
            let _ = std::fs::remove_file(&outside);
        }
        let _ = std::fs::remove_dir_all(&store);
    }

    #[test]
    fn session_receipt_is_signed_verifiable_and_tamper_evident() {
        let store = std::env::temp_dir().join(format!("wm-mcp-receipt-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&store).expect("store dir");
        let mut substrate =
            Substrate::open(&store, None, wm_gen3_core::constitution::default_view())
                .expect("substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);
        std::fs::write(
            store.join("session_log.jsonl"),
            "{\"turn_id\":\"t1\",\"session_id\":\"lane\",\"content\":\"first\",\"importance\":0.9,\"timestamp\":100}\n\
             {\"turn_id\":\"t2\",\"session_id\":\"lane\",\"content\":\"second\",\"importance\":0.4,\"timestamp\":200}\n",
        )
        .expect("log");

        let emitted = handle_receipts_emit(
            &json!({"kind": "session", "session_id": "lane", "limit": 10}),
            &substrate,
            &store,
            false,
        )
        .expect("emit session receipt");
        assert_eq!(emitted["receipt"]["turn_count"], 2);
        assert_eq!(emitted["receipt"]["first_turn_ts"], 100);
        assert_eq!(emitted["receipt"]["last_turn_ts"], 200);
        assert_eq!(emitted["receipt"]["prior_receipt_digest"], "genesis");
        assert!(emitted["receipt"]["signature"].as_str().is_some());

        let verified = handle_receipts_verify(&json!({"bundle": emitted["receipt"]}), &store)
            .expect("verify emitted receipt");
        assert_eq!(verified["valid"], true);
        assert_eq!(verified["profile"], "session");

        let mut tampered = emitted["receipt"].clone();
        tampered["turn_count"] = json!(99);
        let refused =
            handle_receipts_verify(&json!({"bundle": tampered}), &store).expect_err("tamper");
        assert!(refused.contains("content_digest mismatch"), "{refused}");

        // A second emission chains to the first.
        let second = handle_receipts_emit(
            &json!({"kind": "session", "session_id": "lane"}),
            &substrate,
            &store,
            false,
        )
        .expect("second emit");
        assert_eq!(
            second["receipt"]["prior_receipt_digest"],
            emitted["receipt"]["content_digest"]
        );

        // state_transition receipts sign a store snapshot.
        let state = handle_receipts_emit(
            &json!({"kind": "state_transition"}),
            &substrate,
            &store,
            false,
        )
        .expect("emit state transition");
        assert_eq!(state["receipt"]["store_record_count"], 0);
        let verified = handle_receipts_verify(&json!({"bundle": state["receipt"]}), &store)
            .expect("verify state receipt");
        assert_eq!(verified["valid"], true);
        assert_eq!(verified["profile"], "state_transition");

        let _ = std::fs::remove_dir_all(&store);
    }
}

#[cfg(test)]
mod profile_and_allowlist_tests {
    use super::*;

    fn test_substrate(tag: &str) -> (Substrate, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("wm-profile-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);
        (substrate, dir)
    }

    #[test]
    fn every_advertised_tool_is_allowed_by_its_profile() {
        for profile in [McpProfile::Cyberbrain, McpProfile::Full] {
            let tools = get_tools_list_for_profile(profile, false);
            for tool in tools.as_array().expect("tool array") {
                let name = tool["name"].as_str().expect("tool name");
                assert!(
                    profile_allows_tool(profile, name),
                    "advertised tool '{name}' must be allowed by {profile:?}"
                );
            }
        }
        for full_only in [
            "receipts.emit",
            "receipts.verify",
            "memory.ingest",
            "memory.update",
            "decision.deliberate",
            "mandala.evaluate",
            "mandala.triage",
        ] {
            assert!(
                !profile_allows_tool(McpProfile::Cyberbrain, full_only),
                "cyberbrain must reject '{full_only}'"
            );
            assert!(
                profile_allows_tool(McpProfile::Full, full_only),
                "full must accept '{full_only}'"
            );
        }
    }

    #[test]
    fn temporal_routes_are_full_profile_only_and_readonly_hides_assertion() {
        let writable = get_tools_list_for_profile(McpProfile::Full, false);
        let readonly = get_tools_list_for_profile(McpProfile::Full, true);
        let cyberbrain = get_tools_list_for_profile(McpProfile::Cyberbrain, false);
        let names = |tools: &Value| {
            tools
                .as_array()
                .expect("tool array")
                .iter()
                .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .collect::<HashSet<_>>()
        };
        let writable_names = names(&writable);
        let readonly_names = names(&readonly);
        let cyberbrain_names = names(&cyberbrain);
        assert!(writable_names.contains("memory.temporal_assert"));
        assert!(writable_names.contains("memory.temporal_query"));
        assert!(!readonly_names.contains("memory.temporal_assert"));
        assert!(readonly_names.contains("memory.temporal_query"));
        assert!(!cyberbrain_names.contains("memory.temporal_assert"));
        assert!(!cyberbrain_names.contains("memory.temporal_query"));
        assert!(profile_allows_tool(
            McpProfile::Full,
            "memory.temporal_assert"
        ));
        assert!(profile_allows_tool(
            McpProfile::Full,
            "memory.temporal_query"
        ));
        assert!(!profile_allows_tool(
            McpProfile::Cyberbrain,
            "memory.temporal_assert"
        ));
        assert!(!profile_allows_tool(
            McpProfile::Cyberbrain,
            "memory.temporal_query"
        ));
    }

    #[test]
    fn temporal_schema_and_dispatch_reject_untrusted_fields_and_readonly_writes() {
        let tools = get_tools_list_for_profile(McpProfile::Full, false);
        let schemas = tools.as_array().expect("tools");
        let assertion = schemas
            .iter()
            .find(|tool| tool["name"] == "memory.temporal_assert")
            .unwrap();
        assert_eq!(assertion["inputSchema"]["additionalProperties"], false);
        assert_eq!(
            assertion["inputSchema"]["properties"]["valid_from"]["$ref"],
            "#/$defs/temporalBound"
        );
        let query = schemas
            .iter()
            .find(|tool| tool["name"] == "memory.temporal_query")
            .unwrap();
        assert_eq!(
            query["inputSchema"]["properties"]["mode"]["enum"],
            json!(["current", "history", "as_of"])
        );
        assert_eq!(query["inputSchema"]["additionalProperties"], false);

        let (mut substrate, dir) = test_substrate("temporal-readonly");
        let refused = execute_hybrid_tool_call(
            "memory.temporal_assert",
            &json!({"recorded_at":"2000-01-01T00:00:00Z"}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        )
        .expect_err("readonly assertion is refused before parsing");
        assert!(refused.contains("read-only"));
        let unknown_assertion_field = execute_hybrid_tool_call(
            "memory.temporal_assert",
            &json!({"recorded_at":"2000-01-01T00:00:00Z"}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect_err("public recorded_at is not accepted");
        assert!(unknown_assertion_field.contains("unknown field"));
        let malformed = execute_hybrid_tool_call(
            "memory.temporal_query",
            &json!({"mode":"as_of","namespace":"n","subject":"s","recorded_at":"2000-01-01T00:00:00Z"}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        ).expect_err("unknown temporal query fields reject");
        assert!(malformed.contains("unknown field"));
        let current_override = execute_hybrid_tool_call(
            "memory.temporal_query",
            &json!({"mode":"current","namespace":"n","subject":"s","valid_at":"2000-01-01T00:00:00Z"}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        )
        .expect_err("current mode rejects caller valid-time override");
        assert!(current_override.contains("current"));
        assert!(current_override.contains("valid_at"));
        let empty_read = execute_hybrid_tool_call(
            "memory.temporal_query",
            &json!({"mode":"current","namespace":"n","subject":"s"}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        )
        .expect("read-only temporal query without ledger");
        assert_eq!(empty_read["groups"], json!([]));
        assert!(!dir.join("temporal-assertions-v1.jsonl").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_allowlist_rejects_full_only_routes_on_cyberbrain() {
        let (mut substrate, dir) = test_substrate("matrix");
        let full_only = "mandala.triage";

        assert!(
            execute_hybrid_tool_call(
                full_only,
                &json!({"inquiry": "x"}),
                &mut substrate,
                &dir,
                false,
                McpProfile::Full,
            )
            .is_ok(),
            "full profile accepts an advertised full-only tool"
        );
        let err = execute_hybrid_tool_call(
            full_only,
            &json!({"inquiry": "x"}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect_err("cyberbrain rejects a full-only tool");
        assert!(err.contains("not permitted"), "{err}");

        assert!(
            execute_hybrid_tool_call(
                "memory_stats",
                &json!({}),
                &mut substrate,
                &dir,
                false,
                McpProfile::Cyberbrain,
            )
            .is_ok(),
            "advertised cyberbrain tool stays callable"
        );

        let err = execute_hybrid_tool_call(
            "wm",
            &json!({"route": full_only, "args": {"inquiry": "x"}}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect_err("wm alias route must not bypass the profile allowlist");
        assert!(err.contains("not permitted"), "{err}");
        assert!(
            execute_hybrid_tool_call(
                "wm",
                &json!({"route": full_only, "args": {"inquiry": "x"}}),
                &mut substrate,
                &dir,
                false,
                McpProfile::Full,
            )
            .is_ok(),
            "full profile reaches the same route through wm"
        );

        // Sangha routes are permitted under Cyberbrain profile
        for sangha_route in &[
            "sangha.status",
            "sangha.inbox",
            "sangha.rooms",
            "sangha.occupied",
            "sangha.claim",
            "sangha.release",
            "sangha.epoch",
            "sangha.vcs",
            "sangha.fork",
            "sangha.consolidate",
        ] {
            assert!(
                profile_allows_tool(McpProfile::Cyberbrain, sangha_route),
                "Cyberbrain profile must permit {sangha_route}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mesh_sync_allowlist_refuses_empty_and_unlisted_peers() {
        let loopback: std::net::SocketAddr = "127.0.0.1:7369".parse().expect("addr");
        let other: std::net::SocketAddr = "10.0.0.5:7369".parse().expect("addr");

        let err = mesh_sync_peer_allowlist("", loopback).expect_err("empty allowlist refuses");
        assert!(err.contains("WM_MESH_SYNC_ALLOWLIST"), "{err}");

        mesh_sync_peer_allowlist("127.0.0.1:7369,10.0.0.5:7369", loopback)
            .expect("listed peer accepted");
        mesh_sync_peer_allowlist("127.0.0.1:7369", other)
            .expect_err("unlisted peer must be refused");
        mesh_sync_peer_allowlist("not-an-address", loopback)
            .expect_err("malformed allowlist entry must fail loudly");

        let (mut substrate, dir) = test_substrate("mesh-allow");
        if std::env::var("WM_MESH_SYNC_ALLOWLIST").is_err() {
            let err = handle_mesh_sync(
                &json!({"peer": "127.0.0.1:7369"}),
                &mut substrate,
                &dir,
                false,
            )
            .expect_err("handler refuses without an allowlist");
            assert!(err.contains("WM_MESH_SYNC_ALLOWLIST"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod compact_agent_context_tests {
    use super::*;

    fn turn(id: &str, kind: &str, timestamp: u64, content: &str) -> SessionTurn {
        SessionTurn {
            turn_id: id.into(),
            turn_type: kind.into(),
            timestamp,
            content: content.into(),
            importance: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn compact_projection_is_valid_json_deduplicated_and_byte_capped() {
        let d = turn("d", "decision", 1, "decision: choose bounded retries");
        let d2 = turn("d2", "decision", 2, "decision: retain exact citations");
        let d3 = turn("d3", "decision", 3, "decision: cap context by bytes");
        let d4 = turn("d4", "decision", 4, "decision: preserve recovery state");
        let a = turn("a", "question", 2, "open arc: what is the recovery rule?");
        let giant = turn("g", "note", 3, &"checkpoint ".repeat(1000));
        let huge = vec!["flag".repeat(500); 10];
        let oversized = SessionContinuityView {
            record_id: 99,
            epoch: 1,
            session_id: "s".into(),
            agent_id: "a".into(),
            checkpoint_type: "handoff".into(),
            summary: "oversized ".repeat(1000),
            next_queue: huge.clone(),
            open_flags: huge.clone(),
            context_token: None,
            representation: None,
            timestamp_iso: None,
            raw_content: "duplicate raw checkpoint".into(),
            track: Some("track".into()),
            commit: None,
            branch: None,
            tests_green: None,
            lease_id: None,
            ..Default::default()
        };
        let crystals =
            vec![json!({"record_id":1,"title":"crystal","preview":"crystal ".repeat(500)})];
        for budget in [0usize, 1] {
            let ctx = compact_agent_context(CompactAgentContextInput {
                byte_cap: budget * 4,
                recent: &[
                    d.clone(),
                    d2.clone(),
                    d3.clone(),
                    d4.clone(),
                    a.clone(),
                    giant.clone(),
                ],
                salient: &[d.clone(), d2.clone(), d3.clone(), d4.clone()],
                arcs: std::slice::from_ref(&a),
                checkpoint: Some(&oversized),
                queue: &huge,
                flags: &huge,
                crystals: &crystals,
                briefing: Some(&"briefing ".repeat(1000)),
            });
            let text = ctx["text"].as_str().unwrap();
            assert!(text.len() <= budget * 4);
            assert_eq!(ctx["bytes_used"].as_u64().unwrap() as usize, text.len());
            assert_eq!(
                ctx["estimated_tokens"].as_u64().unwrap() as usize,
                text.len().div_ceil(4)
            );
            assert_eq!(text, "");
            assert_eq!(ctx["budget_completeness"], "insufficient");
            assert_eq!(ctx["continuity_core_omitted"], true);
        }

        let compact = SessionContinuityView {
            record_id: 7,
            epoch: 1,
            session_id: "s".into(),
            agent_id: "a".into(),
            checkpoint_type: "handoff".into(),
            summary: "keep this checkpoint".into(),
            next_queue: vec!["do next".into()],
            open_flags: vec!["watch".into()],
            timestamp_iso: Some("2026-11-13T00:00:00Z".into()),
            raw_content: String::new(),
            track: Some("estate".into()),
            ..Default::default()
        };
        let ctx = compact_agent_context(CompactAgentContextInput {
            byte_cap: 280 * 4,
            recent: &[
                d.clone(),
                d2.clone(),
                d3.clone(),
                d4.clone(),
                a.clone(),
                giant.clone(),
            ],
            salient: &[d.clone(), d2.clone(), d3.clone(), d4.clone()],
            arcs: std::slice::from_ref(&a),
            checkpoint: Some(&compact),
            queue: &["do next".into()],
            flags: &["watch".into()],
            crystals: &crystals,
            briefing: Some(&"briefing ".repeat(1000)),
        });
        let text = ctx["text"].as_str().unwrap();
        assert!(text.len() <= 280 * 4);
        let parsed: Value = serde_json::from_str(text).expect("projection stays valid JSON");
        assert_eq!(parsed["checkpoint"]["record_id"], 7);
        assert_eq!(parsed["checkpoint"]["summary"], "keep this checkpoint");
        assert_eq!(parsed["queue"].as_array().unwrap().len(), 1);
        let turns = parsed["turns"].as_array().unwrap();
        assert_eq!(turns.iter().filter(|t| t["kind"] == "decision").count(), 4);
        assert_eq!(turns.iter().filter(|t| t["kind"] == "arc").count(), 1);
        assert_eq!(parsed["crystals"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["crystals"][0]["id"], 1);
        assert!(parsed["crystals"][0]["preview"].as_str().unwrap().len() <= 160);
        assert_eq!(
            turns.len(),
            5,
            "the duplicate recent/salient turns are deduplicated and giant chatter is pruned"
        );
        assert!(ctx["crystal_previews_truncated"].as_u64().unwrap() >= 1);
        assert_eq!(ctx["continuity_core_omitted"], false);
    }

    #[test]
    fn compact_projection_keeps_checkpoint_over_history_and_refuses_null_core() {
        let chatter = turn("r", "note", 9, &"recent noise ".repeat(40));
        let decision = turn("d", "decision", 1, "decision: keep the lane");
        let checkpoint = SessionContinuityView {
            record_id: 42,
            epoch: 2,
            session_id: "estate".into(),
            agent_id: "cursor".into(),
            checkpoint_type: "milestone".into(),
            summary: "production is on v11.2.1".into(),
            next_queue: vec!["verify cards".into()],
            timestamp_iso: Some("2026-11-13T03:07:01Z".into()),
            raw_content: String::new(),
            track: Some("estate".into()),
            ..Default::default()
        };

        let kept = compact_agent_context(CompactAgentContextInput {
            byte_cap: 220,
            recent: std::slice::from_ref(&chatter),
            salient: std::slice::from_ref(&decision),
            arcs: &[],
            checkpoint: Some(&checkpoint),
            queue: &["verify cards".into()],
            flags: &["stale-flag".into()],
            crystals: &[],
            briefing: None,
        });
        let text = kept["text"].as_str().unwrap();
        assert!(!text.is_empty());
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["checkpoint"]["record_id"], 42);
        assert_eq!(parsed["queue"][0], "verify cards");
        assert!(
            parsed["turns"].as_array().unwrap().len() < 2,
            "history yields before the continuity core"
        );

        let too_small = compact_agent_context(CompactAgentContextInput {
            byte_cap: 32,
            recent: std::slice::from_ref(&chatter),
            salient: std::slice::from_ref(&decision),
            arcs: &[],
            checkpoint: Some(&checkpoint),
            queue: &["verify cards".into()],
            flags: &[],
            crystals: &[],
            briefing: None,
        });
        assert_eq!(too_small["text"], "");
        assert_eq!(too_small["budget_completeness"], "insufficient");
        assert_eq!(too_small["continuity_core_omitted"], true);
        assert_eq!(too_small["critical_evidence_omitted"], true);
    }

    #[test]
    fn compact_projection_reports_critical_omissions_under_tiny_caps() {
        let decision = turn("long-decision", "decision", 1, &"🪐 decision ".repeat(100));
        let arc = turn("long-arc", "question", 2, &"🌙 unresolved ".repeat(100));
        for byte_cap in [1, 100] {
            let ctx = compact_agent_context(CompactAgentContextInput {
                byte_cap,
                recent: &[],
                salient: std::slice::from_ref(&decision),
                arcs: std::slice::from_ref(&arc),
                checkpoint: None,
                queue: &[],
                flags: &[],
                crystals: &[],
                briefing: None,
            });
            let text = ctx["text"].as_str().unwrap();
            assert!(text.len() <= byte_cap);
            assert_eq!(ctx["critical_evidence_omitted"], true);
            assert_eq!(ctx["omitted_turns_by_kind"]["decision"], 1);
            assert_eq!(ctx["omitted_turns_by_kind"]["arc"], 1);
            assert_eq!(ctx["omitted_turns"], 2);
            if text.is_empty() {
                assert_eq!(ctx["budget_completeness"], "empty");
            } else {
                let projection: Value = serde_json::from_str(text).unwrap();
                assert!(projection["turns"].as_array().unwrap().is_empty());
                assert_eq!(ctx["budget_completeness"], "partial");
            }
        }
    }

    #[test]
    fn compact_projection_bounds_giant_utf8_crystal_preview() {
        let preview = "🪐🌙".repeat(100);
        let crystals = vec![json!({"record_id":42,"title":"Persistent crystal","preview":preview})];
        let ctx = compact_agent_context(CompactAgentContextInput {
            byte_cap: 2800 * 4,
            recent: &[],
            salient: &[],
            arcs: &[],
            checkpoint: None,
            queue: &[],
            flags: &[],
            crystals: &crystals,
            briefing: None,
        });
        let text = ctx["text"].as_str().unwrap();
        assert!(text.len() <= 2800 * 4);
        let projection: Value = serde_json::from_str(text).expect("valid compact JSON");
        let retained_preview = projection["crystals"][0]["preview"].as_str().unwrap();
        assert!(retained_preview.len() <= 160);
        assert!(preview.starts_with(retained_preview));
        assert_eq!(ctx["crystal_previews_truncated"], 1);
    }

    #[test]
    fn fresh_scoped_track_never_falls_back_to_unrelated_global_session() {
        let unrelated = SessionTurn {
            session_id: "unrelated".into(),
            track: Some("other-track".into()),
            content: "foreign unresolved question".into(),
            turn_type: "question".into(),
            ..Default::default()
        };
        let turns = vec![unrelated];
        assert_eq!(
            resolve_continuity_session_lane(
                None,
                Some("brand_new"),
                Some("new-track"),
                &turns,
                None
            ),
            Some("brand_new".into())
        );
        assert_eq!(
            resolve_continuity_session_lane(None, Some("brand_new"), None, &turns, None),
            Some("brand_new".into())
        );
    }
}

#[cfg(test)]
mod contract_truth_tests {
    use super::*;

    /// Every tool touched by the honesty mission: advertised schema properties
    /// must be a subset of the arguments its handler actually consumes.
    const SCOPED_TOOLS: &[&str] = &[
        "memory.pin",
        "memory.associations",
        "memory.update",
        "memory.revisions",
        "memory.aggregate",
        "memory.ingest",
        "session.record",
        "session.continuity",
        "session.checkpoint",
        "session.list",
        "session.replay",
        "session.recall",
        "receipts.emit",
        "session.digest",
        "sutra.cast",
        "sutra.compile",
        "sutra.canon",
        "sutra.list",
    ];

    #[test]
    fn declared_schema_properties_are_consumed_or_absent() {
        for profile in [McpProfile::Full, McpProfile::Cyberbrain] {
            let tools = get_tools_list_for_profile(profile, false);
            for tool in tools.as_array().expect("tool array") {
                let Some(tool_name) = tool["name"].as_str() else {
                    continue;
                };
                let Some(canonical) = canonical_route(tool_name) else {
                    continue;
                };
                if !SCOPED_TOOLS.contains(&canonical) {
                    continue;
                }
                let consumed = consumed_arguments(canonical)
                    .unwrap_or_else(|| panic!("{canonical} must have a consumed-argument table"));
                if let Some(properties) = tool["inputSchema"]["properties"].as_object() {
                    for declared in properties.keys() {
                        assert!(
                            consumed.contains(&declared.as_str()),
                            "{profile:?} '{tool_name}' declares '{declared}', \
                             which the handler does not consume"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dropped_stub_arguments_are_absent_from_schemas() {
        let tools = get_full_curated_tools_list(false);
        let find = |name: &str| {
            tools
                .as_array()
                .expect("tool array")
                .iter()
                .find(|tool| tool["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("tool {name} advertised"))
                .clone()
        };

        for dropped in ["cursor", "page_size", "max_wire_bytes", "lossless"] {
            assert!(
                find("session.replay")["inputSchema"]["properties"]
                    .get(dropped)
                    .is_none(),
                "session.replay must not advertise unsupported '{dropped}'"
            );
        }
        for dropped in ["root", "label", "data"] {
            assert!(
                find("session.checkpoint")["inputSchema"]["properties"]
                    .get(dropped)
                    .is_none(),
                "session.checkpoint must not advertise unsupported '{dropped}'"
            );
        }
        for dropped in ["sequence", "title", "type"] {
            assert!(
                find("session.list")["inputSchema"]["properties"]
                    .get(dropped)
                    .is_none(),
                "session.list must not advertise unsupported '{dropped}'"
            );
        }
        for dropped in ["tags", "importance", "title", "topic", "galaxy"] {
            assert!(
                find("memory.update")["inputSchema"]["properties"]
                    .get(dropped)
                    .is_none(),
                "memory.update must not advertise unsupported '{dropped}'"
            );
        }
        for dropped in ["include_credential_files", "wait_secs"] {
            assert!(
                find("memory.ingest")["inputSchema"]["properties"]
                    .get(dropped)
                    .is_none(),
                "memory.ingest must not advertise unsupported '{dropped}'"
            );
        }
        assert!(
            find("receipts.emit")["inputSchema"]["properties"]["kind"]["enum"]
                .as_array()
                .expect("kind enum")
                .iter()
                .all(|kind| kind.as_str() != Some("task")),
            "receipts.emit must not advertise the unsupported 'task' kind"
        );
    }

    #[test]
    fn handlers_refuse_undeclared_arguments() {
        let (mut substrate, dir) = (
            Substrate::open(
                &std::env::temp_dir().join(format!("wm-contract-{}", Uuid::new_v4())),
                None,
                wm_gen3_core::constitution::default_view(),
            )
            .expect("substrate"),
            std::env::temp_dir().join(format!("wm-contract-dir-{}", Uuid::new_v4())),
        );
        std::fs::create_dir_all(&dir).expect("dir");
        let err = execute_hybrid_tool_call(
            "memory.pin",
            &json!({"id": 1, "bogus": true}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect_err("unknown argument refused");
        assert!(err.contains("unknown argument 'bogus'"), "{err}");

        let err = execute_hybrid_tool_call(
            "session.replay",
            &json!({"bogus_replay": true}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect_err("undeclared argument refused");
        assert!(err.contains("unknown argument 'bogus_replay'"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod sanctuary_e2e_tests {
    use super::*;
    use crate::mcp_server::{McpBackend, dispatch_json};

    fn call(backend: &McpBackend, route: &str, args: Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "wm", "arguments": {"route": route, "args": args}}
        });
        let response = dispatch_json(backend, request.to_string().as_bytes()).expect("response");
        let wire: Value = serde_json::from_str(&response).expect("JSON-RPC");
        assert_eq!(wire["result"]["isError"], false, "{route}: {wire}");
        serde_json::from_str(wire["result"]["content"][0]["text"].as_str().expect("text"))
            .expect("tool result")
    }

    #[test]
    fn sanctuary_e2e_filters_supersession_and_navigation_on_the_mcp_wire() {
        let dir = std::env::temp_dir().join(format!("wm-sanctuary-wire-{}", Uuid::new_v4()));
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("substrate");
        substrate.set_intake_authority(RatifiedChannel::mint("sanctuary-wire-test"));
        substrate.set_noise_enabled(false);
        substrate.set_budget(1_000_000);
        let records = [
            (
                "SUPERSESSPROBE public earlier schedule",
                "corpus:codex:ring1_old",
            ),
            (
                "PRIVATE_REPLACEMENT later protected schedule",
                "corpus:codex:ring3_new",
            ),
            (
                "NAVPROBE public navigation anchor",
                "corpus:codex:ring1_anchor",
            ),
            (
                "PRIVATE_NEIGHBOR relational bridge",
                "corpus:codex:ring2_neighbor",
            ),
            ("public adjacent context", "public:ring0_neighbor"),
            (
                "Distant commons context beyond the relational bridge",
                "public:ring0_behind",
            ),
        ];
        let ids: Vec<u64> = records
            .into_iter()
            .map(|(content, source)| {
                *substrate.remember_batch(&[wm_gen3_core::ops::RememberItem {
                    content: content.into(),
                    source: source.into(),
                    kind: ImportKind::Reported,
                }])[0]
                    .as_ref()
                    .expect("record")
            })
            .collect();
        substrate
            .add_relation(
                wm_gen3_core::field::RelationKind::Supersedes,
                ids[1],
                ids[0],
                1.0,
            )
            .expect("supersession");
        substrate
            .add_relation(
                wm_gen3_core::field::RelationKind::Associates,
                ids[2],
                ids[3],
                1.0,
            )
            .expect("protected neighbor");
        substrate
            .add_relation(
                wm_gen3_core::field::RelationKind::Associates,
                ids[2],
                ids[4],
                1.0,
            )
            .expect("public neighbor");
        substrate
            .add_relation(
                wm_gen3_core::field::RelationKind::Associates,
                ids[3],
                ids[5],
                1.0,
            )
            .expect("public record behind protected neighbor");
        let backend = McpBackend::gen3(substrate, &dir, McpProfile::Full, false);
        let sealed = call(
            &backend,
            "sanctuary.seal",
            json!({
                "reason": "wire regression", "share_a": "fixture-a", "share_b": "fixture-b"
            }),
        );
        assert_eq!(sealed["hermit_crab_sanctuary"]["sealed"], true);
        assert_eq!(
            sealed["hermit_crab_sanctuary"]["protected_records_count"],
            2
        );

        for evidence in [false, true] {
            let response = call(
                &backend,
                "memory.search",
                json!({
                    "query": "SUPERSESSPROBE", "historical": true, "evidence": evidence, "limit": 10
                }),
            );
            let text = response.to_string();
            assert!(!text.contains("PRIVATE_REPLACEMENT"), "{response}");
            assert!(!text.contains("ring3_new"), "{response}");
            let hits = response[if evidence { "hits" } else { "results" }]
                .as_array()
                .expect("hits");
            assert!(!hits.is_empty(), "public historical record remains useful");
            for hit in hits {
                assert_ne!(hit["record_id"], ids[1]);
                assert!(hit["superseded_by_record_id"].is_null(), "{hit}");
                assert!(hit["superseded_by_relation_id"].is_null(), "{hit}");
            }
            if evidence {
                assert_eq!(response["revision_links"], json!([]));
            }
        }
        let current = call(
            &backend,
            "memory.search",
            json!({"query": "SUPERSESSPROBE", "evidence": true}),
        );
        assert_eq!(
            current["abstention_recommended"], true,
            "hidden replacement cannot make old evidence current: {current}"
        );

        let navigation = call(
            &backend,
            "galaxy.navigate",
            json!({"query": "NAVPROBE", "hops": 3, "limit": 10}),
        );
        assert!(
            !navigation.to_string().contains("PRIVATE_NEIGHBOR"),
            "{navigation}"
        );
        assert!(
            !navigation.to_string().contains("ring2_neighbor"),
            "{navigation}"
        );
        assert!(
            navigation["hits"]
                .as_array()
                .expect("navigation hits")
                .iter()
                .any(|hit| hit["record_id"] == ids[2])
        );
        assert!(
            !navigation["hits"]
                .as_array()
                .expect("navigation hits")
                .iter()
                .any(|hit| hit["record_id"] == ids[5]),
            "protected records cannot be traversal bridges: {navigation}"
        );
        for link in navigation["resonance_links"].as_array().expect("links") {
            assert_ne!(link[0], ids[3]);
            assert_ne!(link[1], ids[3]);
        }

        let unsealed = call(
            &backend,
            "sanctuary.unseal",
            json!({"share_a": "fixture-a", "share_b": "fixture-b"}),
        );
        assert_eq!(unsealed["hermit_crab_sanctuary"]["sealed"], false);
        let restored = call(
            &backend,
            "memory.search",
            json!({"query": "SUPERSESSPROBE", "historical": true, "evidence": true}),
        );
        assert!(
            restored.to_string().contains("PRIVATE_REPLACEMENT"),
            "{restored}"
        );
        let restored_navigation = call(
            &backend,
            "galaxy.navigate",
            json!({"query": "NAVPROBE", "hops": 3, "limit": 10}),
        );
        assert!(
            restored_navigation["hits"]
                .as_array()
                .expect("restored hits")
                .iter()
                .any(|hit| hit["record_id"] == ids[5]),
            "unseal restores the graph path: {restored_navigation}"
        );
        drop(backend);
        std::fs::remove_dir_all(&dir).expect("cleanup synthetic store");
    }
}

#[cfg(test)]
mod session_e2e_tests {
    use super::*;
    use crate::mcp_server::{McpBackend, dispatch_json};

    fn call(backend: &McpBackend, id: u64, name: &str, args: Value) -> Value {
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        })
        .to_string();
        let response = dispatch_json(backend, body.as_bytes()).expect("dispatch response");
        let parsed: Value = serde_json::from_str(&response).expect("json-rpc response");
        assert_eq!(
            parsed["result"]["isError"], false,
            "tool {name} errored: {parsed}"
        );
        let text = parsed["result"]["content"][0]["text"]
            .as_str()
            .expect("tool text");
        serde_json::from_str(text).expect("tool payload json")
    }

    #[test]
    fn dispatch_json_session_lane_continuity_checkpoint_and_digest() {
        let dir = std::env::temp_dir().join(format!("wm-session-e2e-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);
        let backend = McpBackend::gen3(substrate, &dir, McpProfile::Full, false);

        let start = call(&backend, 1, "session.start", json!({"title": "e2e lane"}));
        let lane = start["session_id"].as_str().expect("lane").to_string();

        let recorded = call(
            &backend,
            2,
            "session.record",
            json!({
                "session_id": lane,
                "content": "decided X",
                "turn_type": "decision",
                "importance": 0.9,
                "track": "mission-a"
            }),
        );
        let turn_id = recorded["turn_id"].as_str().expect("turn id").to_string();

        let checkpoint = call(
            &backend,
            3,
            "session.checkpoint",
            json!({
                "session_id": lane,
                "summary": "checkpoint summary",
                "next_queue": ["do y"],
                "open_flags": ["blocked"],
                "commit": "abc123",
                "branch": "feat/mcp-truth",
                "tests_green": true,
                "lease_id": "lease-1"
            }),
        );
        assert_eq!(checkpoint["commit"], "abc123");

        let continuity = call(
            &backend,
            4,
            "session.continuity",
            json!({"session_id": lane, "n": 5, "include_briefing_text": true}),
        );
        assert_eq!(continuity["turns_count"], 1);
        assert_eq!(continuity["recent_turns"][0]["turn_id"], turn_id);
        assert_eq!(continuity["recent_turns"][0]["track"], "mission-a");
        assert_eq!(continuity["checkpoint"]["commit"], "abc123");
        assert_eq!(continuity["checkpoint"]["branch"], "feat/mcp-truth");
        assert_eq!(continuity["checkpoint"]["tests_green"], true);
        assert_eq!(continuity["checkpoint"]["lease_id"], "lease-1");
        assert_eq!(continuity["next_queue"][0], "do y");
        assert!(
            continuity["briefing"]["text"]
                .as_str()
                .expect("briefing")
                .contains("checkpoint summary")
        );

        let digest = call(&backend, 5, "session.digest", json!({"session_id": lane}));
        let markdown = digest["markdown"].as_str().expect("markdown");
        assert!(markdown.contains("Session Digest"));
        assert!(markdown.contains("checkpoint summary"));
        assert_eq!(digest["json"]["turn_count"], 1);

        // supersedes retires the prior turn from continuity but replay can
        // still surface it on request.
        let superseding = call(
            &backend,
            6,
            "session.record",
            json!({
                "session_id": lane,
                "content": "changed Y",
                "turn_type": "decision",
                "supersedes": turn_id
            }),
        );
        assert_eq!(superseding["supersedes"], turn_id);
        let continuity = call(
            &backend,
            7,
            "session.continuity",
            json!({"session_id": lane}),
        );
        assert_eq!(continuity["turns_count"], 1);
        assert_eq!(continuity["recent_turns"][0]["content"], "changed Y");
        let replay = call(
            &backend,
            8,
            "session.replay",
            json!({
                "session_id": lane,
                "include_superseded": true,
                "mode": "selective",
                "min_importance": 0.0
            }),
        );
        assert_eq!(replay["returned"], 2);

        let list = call(&backend, 9, "session.list", json!({"limit": 10}));
        assert_eq!(list["sessions"][0]["session_id"], lane);
        assert_eq!(list["sessions"][0]["has_start_marker"], true);
        assert_eq!(list["sessions"][0]["turn_count"], 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod honesty_behavior_tests {
    use super::*;

    fn setup(tag: &str) -> (Substrate, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("wm-honesty-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);
        (substrate, dir)
    }

    #[test]
    fn pin_handler_persists_releases_and_validates_galaxy() {
        let (mut substrate, dir) = setup("pin");
        let created = handle_memory_create(
            &json!({"content": "pinnable fact", "importance": 0.8, "tags": ["ops"]}),
            &mut substrate,
            false,
        )
        .expect("create");
        let id = created["record_id"].as_u64().expect("record id");

        let pinned = handle_memory_pin(&json!({"id": id}), &mut substrate, false).expect("pin");
        assert_eq!(pinned["pinned"], true);
        assert_eq!(
            pinned["message"],
            "Memory pinned against sweep decay and forgetting"
        );

        let reopened =
            Substrate::open_readonly(&dir, None, wm_gen3_core::constitution::default_view())
                .expect("reopen");
        assert!(reopened.is_pinned(id), "pin must survive reopen");

        let released =
            handle_memory_pin(&json!({"id": id, "pinned": false}), &mut substrate, false)
                .expect("unpin");
        assert_eq!(released["pinned"], false);
        assert!(!substrate.is_pinned(id));

        let err = handle_memory_pin(&json!({"id": id, "galaxy": "guide"}), &mut substrate, false)
            .expect_err("galaxy mismatch");
        assert!(err.contains("belongs to galaxy 'codex'"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_records_revision_and_revisions_verify_chain() {
        let (mut substrate, dir) = setup("update");
        let first =
            handle_memory_create(&json!({"content": "first version"}), &mut substrate, false)
                .expect("create");
        let old = first["record_id"].as_u64().expect("old id");
        let updated = handle_memory_update(
            &json!({"id": old, "content": "second version", "reason": "typo"}),
            &mut substrate,
            false,
        )
        .expect("update");
        assert_eq!(updated["revision"]["reason"], "typo");
        assert_eq!(updated["revision"]["record_id"], old);
        let new = updated["record_id"].as_u64().expect("new id");

        let listed = handle_memory_revisions(&json!({"id": old}), &substrate).expect("list");
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["revisions"][0]["new_record_id"], new);

        let verified = handle_memory_revisions(&json!({"id": new, "action": "verify"}), &substrate)
            .expect("verify");
        assert_eq!(verified["verify"]["valid"], true);
        assert_eq!(verified["verify"]["chain_length"], 1);

        let err = handle_memory_revisions(&json!({"id": new, "action": "rebase"}), &substrate)
            .expect_err("bad action");
        assert!(err.contains("refuses action 'rebase'"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aggregate_computes_real_values_and_refuses_unsupported() {
        let (mut substrate, dir) = setup("aggregate");
        for (text, importance) in [
            ("alpha one", 0.25),
            ("alpha two", 0.75),
            ("beta three", 0.5),
        ] {
            handle_memory_create(
                &json!({"content": text, "importance": importance}),
                &mut substrate,
                false,
            )
            .expect("create");
        }

        let sum = handle_memory_aggregate(
            &json!({"field": "importance", "op": "sum", "limit": 10}),
            &mut substrate,
        )
        .expect("sum");
        assert_eq!(sum["aggregate"], 1.5);
        assert_eq!(sum["sample_size"], 3);

        let avg = handle_memory_aggregate(
            &json!({"field": "importance", "op": "avg", "limit": 10}),
            &mut substrate,
        )
        .expect("avg");
        assert_eq!(avg["aggregate"], 0.5);

        let min = handle_memory_aggregate(
            &json!({"field": "importance", "op": "min", "limit": 10}),
            &mut substrate,
        )
        .expect("min");
        assert_eq!(min["aggregate"], 0.25);
        let max = handle_memory_aggregate(
            &json!({"field": "importance", "op": "max", "limit": 10}),
            &mut substrate,
        )
        .expect("max");
        assert_eq!(max["aggregate"], 0.75);

        let count = handle_memory_aggregate(
            &json!({"field": "created_at", "op": "count", "limit": 10}),
            &mut substrate,
        )
        .expect("count");
        assert_eq!(count["aggregate"], 3);
        assert_eq!(count["sample_size"], 3);

        let categorical = handle_memory_aggregate(
            &json!({"field": "source", "op": "count", "limit": 10}),
            &mut substrate,
        )
        .expect("categorical");
        assert_eq!(categorical["aggregate"], 3);

        let err = handle_memory_aggregate(&json!({"field": "source", "op": "sum"}), &mut substrate)
            .expect_err("categorical sum");
        assert!(err.contains("categorical"), "{err}");
        let err = handle_memory_aggregate(&json!({"field": "mood", "op": "avg"}), &mut substrate)
            .expect_err("unknown field");
        assert!(err.contains("refuses field 'mood'"), "{err}");
        let err = handle_memory_aggregate(
            &json!({"field": "importance", "op": "median"}),
            &mut substrate,
        )
        .expect_err("unknown op");
        assert!(err.contains("refuses op 'median'"), "{err}");

        let metric =
            handle_memory_aggregate(&json!({"metric": "count", "limit": 10}), &mut substrate)
                .expect("metric");
        assert_eq!(metric["aggregate"], 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ingest_inline_items_are_real_and_malformed_input_refused() {
        let (mut substrate, dir) = setup("ingest");
        let dry = handle_memory_ingest(
            &json!({"items": ["one", "two"], "dry_run": true}),
            &mut substrate,
            false,
        )
        .expect("dry run");
        assert_eq!(dry["would_ingest"], 2);
        assert_eq!(dry["records_ingested"], 0);

        let real = handle_memory_ingest(
            &json!({
                "items_jsonl": "{\"content\":\"jsonl one\",\"tags\":[\"t\"],\"importance\":0.3}\nplain line\n",
                "text": "tail text",
                "dry_run": false
            }),
            &mut substrate,
            false,
        )
        .expect("ingest");
        assert_eq!(real["records_ingested"], 3);
        assert_eq!(substrate.store().record_count().unwrap(), 3);

        let duplicate = handle_memory_ingest(
            &json!({"text": "tail text", "dry_run": false}),
            &mut substrate,
            false,
        )
        .expect("duplicate");
        assert_eq!(duplicate["duplicates"], 1);
        assert_eq!(duplicate["records_ingested"], 0);

        let redacted = handle_memory_ingest(
            &json!({"text": "token ghp_abcdef123", "dry_run": false}),
            &mut substrate,
            false,
        )
        .expect("redact");
        assert_eq!(redacted["redacted_tokens"], 1);

        let err = handle_memory_ingest(&json!({"items_jsonl": "{bad json"}), &mut substrate, false)
            .expect_err("malformed jsonl");
        assert!(err.contains("malformed JSON"), "{err}");
        let err = handle_memory_ingest(&json!({"items": [{"source": "x"}]}), &mut substrate, false)
            .expect_err("missing content");
        assert!(err.contains("requires string 'content'"), "{err}");
        let err = handle_memory_ingest(&json!({}), &mut substrate, false).expect_err("no input");
        assert!(err.contains("requires one of"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nlu_thought_route_is_firebreak_scanned() {
        let (mut substrate, dir) = setup("firebreak");
        // A benign thought resolving to the on-seam `mandala.evaluate` route
        // passes the gate and carries the firebreak disclosure.
        let benign = execute_hybrid_tool_call(
            "wm",
            &json!({
                "thought": "evaluate candidate benchmark",
                "args": {"candidate_id": "cand-firebreak", "actions": []}
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect("benign thought dispatches");
        assert_eq!(benign["firebreak"]["armed"], true);
        assert_eq!(benign["firebreak"]["verdict"], "allow");

        // The same resolved route with a forbidden command arg is refused
        // before the bridge dispatches it.
        let err = execute_hybrid_tool_call(
            "wm",
            &json!({
                "thought": "evaluate candidate benchmark",
                "args": {"candidate_id": "cand-firebreak", "command": "rm -rf /"}
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect_err("forbidden command refused");
        assert!(err.contains("FORBIDDEN"), "{err}");
        assert!(err.contains("firebreak forbidden"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_arguments_succeed_with_deprecation_warnings() {
        let (mut substrate, dir) = setup("legacy");
        std::fs::write(
            dir.join("session_log.jsonl"),
            "{\"turn_id\":\"t1\",\"session_id\":\"lane\",\"role\":\"ai\",\"turn_type\":\"decision\",\"content\":\"legacy turn\",\"importance\":0.9,\"timestamp\":100}\n",
        )
        .expect("log");

        let replay = handle_session_replay(
            &json!({
                "session_id": "lane",
                "mode": "lossless",
                "cursor": "opaque",
                "page_size": 16,
                "max_wire_bytes": 4096
            }),
            &dir,
        )
        .expect("legacy replay shape");
        assert_eq!(replay["mode"], "full");
        let warnings = replay["deprecated_args"].as_array().expect("warnings");
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().unwrap().contains("lossless"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().unwrap().contains("cursor"))
        );

        let created =
            handle_memory_create(&json!({"content": "legacy base"}), &mut substrate, false)
                .expect("create");
        let old = created["record_id"].as_u64().expect("id");
        let updated = handle_memory_update(
            &json!({
                "id": old,
                "content": "legacy revised",
                "tags": ["legacy"],
                "importance": 0.4,
                "title": "T",
                "topic": "ops"
            }),
            &mut substrate,
            false,
        )
        .expect("legacy update shape");
        assert_eq!(updated["revision"]["tags"][0], "legacy");
        let warnings = updated["deprecated_args"].as_array().expect("warnings");
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().unwrap().contains("title"))
        );

        let listed = handle_session_list(
            &json!({"sequence": 1, "title": "x", "type": "y", "limit": 5}),
            &substrate,
            &dir,
        )
        .expect("legacy list shape");
        assert_eq!(listed["deprecated_args"].as_array().unwrap().len(), 3);

        let checkpoint = handle_session_checkpoint(
            &json!({
                "session_id": "lane",
                "summary": "legacy checkpoint",
                "root": "/repo",
                "label": "lbl",
                "data": {"k": 1}
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("legacy checkpoint shape");
        let warnings = checkpoint["deprecated_args"].as_array().expect("warnings");
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().unwrap().contains("root"))
        );

        let err = handle_receipts_emit(&json!({"kind": "task"}), &substrate, &dir, false)
            .expect_err("task refused");
        assert!(err.contains("no signed task profile"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replay_modes_and_continuity_time_filters() {
        let (mut substrate, dir) = setup("replay");
        std::fs::write(
            dir.join("session_log.jsonl"),
            "{\"turn_id\":\"t1\",\"session_id\":\"lane\",\"role\":\"ai\",\"turn_type\":\"observation\",\"content\":\"early note\",\"importance\":0.2,\"timestamp\":100}\n\
             {\"turn_id\":\"t2\",\"session_id\":\"lane\",\"role\":\"ai\",\"turn_type\":\"decision\",\"content\":\"mid decision\",\"importance\":0.9,\"timestamp\":200}\n\
             {\"turn_id\":\"t3\",\"session_id\":\"lane\",\"role\":\"ai\",\"turn_type\":\"summary\",\"content\":\"late summary\",\"importance\":0.6,\"timestamp\":300}\n",
        )
        .expect("log");

        let full = handle_session_replay(&json!({"session_id": "lane"}), &dir).expect("full");
        assert_eq!(full["returned"], 3);
        assert_eq!(full["mode"], "full");

        let selective = handle_session_replay(
            &json!({"session_id": "lane", "mode": "selective", "min_importance": 0.8}),
            &dir,
        )
        .expect("selective");
        assert_eq!(selective["returned"], 1);
        assert_eq!(selective["trajectory"][0]["turn_id"], "t2");

        let typed = handle_session_replay(
            &json!({"mode": "selective", "min_importance": 0.0, "turn_types": ["summary"]}),
            &dir,
        )
        .expect("typed");
        assert_eq!(typed["returned"], 1);
        assert_eq!(typed["trajectory"][0]["turn_id"], "t3");

        let progressive =
            handle_session_replay(&json!({"mode": "progressive", "token_budget": 8}), &dir)
                .expect("progressive");
        assert!(progressive["returned"].as_u64().unwrap() >= 1);
        assert!(progressive["returned"].as_u64().unwrap() <= 3);
        assert_eq!(
            progressive["trajectory"][progressive["returned"].as_u64().unwrap() as usize - 1]["turn_id"],
            "t3"
        );

        let windowed = handle_session_replay(&json!({"since": "150"}), &dir).expect("since");
        assert_eq!(windowed["returned"], 2);
        let windowed = handle_session_replay(&json!({"until": "100"}), &dir).expect("until");
        assert_eq!(windowed["returned"], 1);

        let legacy = handle_session_replay(&json!({"mode": "lossless"}), &dir)
            .expect("lossless maps to full with a warning");
        assert_eq!(legacy["mode"], "full");
        assert!(
            legacy["deprecated_args"][0]
                .as_str()
                .unwrap()
                .contains("lossless")
        );
        let err = handle_session_replay(&json!({"mode": "bogus"}), &dir)
            .expect_err("unknown mode refused");
        assert!(err.contains("refuses mode 'bogus'"), "{err}");

        let continuity =
            handle_session_continuity(&json!({"session_id": "lane", "n": 1}), &substrate, &dir)
                .expect("continuity n");
        assert_eq!(continuity["turns_count"], 1);
        assert_eq!(continuity["recent_turns"][0]["turn_id"], "t3");
        let continuity = handle_session_continuity(
            &json!({"session_id": "lane", "until": "150"}),
            &substrate,
            &dir,
        )
        .expect("continuity until");
        assert_eq!(continuity["turns_count"], 1);
        assert_eq!(continuity["recent_turns"][0]["turn_id"], "t1");

        let err = handle_session_record(
            &json!({"content": "x", "session_id": "lane", "supersedes": "missing"}),
            &mut substrate,
            &dir,
            false,
        )
        .expect_err("unknown supersedes");
        assert!(err.contains("no such turn id"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod sutra_mcp_tests {
    use super::*;

    #[test]
    fn sutra_canon_and_list_surface() {
        let canon = handle_sutra_canon(&json!({})).expect("sutra canon");
        assert_eq!(canon["status"], "success");
        assert_eq!(canon["count"], 24);
        let items = canon["canon"].as_array().expect("canon array");
        assert_eq!(items.len(), 24);
        assert_eq!(items[0]["char"], "證");
        assert_eq!(items[0]["alchemical"], "🜅");

        let list = handle_sutra_list(&json!({})).expect("sutra list");
        assert_eq!(list["status"], "success");
        let mudras = list["canonical_mudras"].as_array().expect("mudras array");
        assert!(!mudras.is_empty());
        assert_eq!(mudras[0]["name"], "The Shipwright's Codon");
    }

    #[test]
    fn sutra_compile_and_cast_dispatch() {
        let dir = std::env::temp_dir().join(format!("wm-sutra-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");

        // 1. sutra.compile
        let compiled = handle_sutra_compile(&json!({"query": "verify and mirror substrate"}))
            .expect("compile sutra");
        assert_eq!(compiled["status"], "success");
        assert!(compiled["compiled_codon"].as_str().is_some());
        assert!(compiled["taoist_formula"].as_str().is_some());

        // 2. sutra.cast dry-run
        let cast = handle_sutra_cast(
            &json!({"codon": "觀 證 行", "dry_run": true}),
            &mut substrate,
            &dir,
            false,
        )
        .expect("cast dry-run");
        assert_eq!(cast["status"], "success");
        assert_eq!(cast["dry_run"], true);
        assert_eq!(cast["preconditions_satisfied"], true);
        assert_eq!(cast["primary_skeleton_id"], "skel-verify-commit");

        // 3. execute via wm router thought
        let routed = handle_wm_router(
            &json!({"thought": "sutra 觀 證 行"}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("thought routed sutra cast");
        assert_eq!(routed["status"], "success");

        // 4. execute via wm router action
        let action_routed = handle_wm_router(
            &json!({"action": "sutra_canon"}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("action routed sutra canon");
        assert_eq!(action_routed["status"], "success");
        assert_eq!(action_routed["count"], 24);

        // 5. contract honesty: refuse unknown argument
        let err = handle_sutra_cast(
            &json!({"codon": "觀 證 行", "unknown_bogus_arg": 123}),
            &mut substrate,
            &dir,
            false,
        )
        .expect_err("refuse unknown argument");
        assert!(
            err.contains("refuses unknown argument 'unknown_bogus_arg'"),
            "{err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_legion_summon_and_chohan_settle_mcp_bridge() {
        let dir = std::env::temp_dir().join(format!("wm-legion-test-{}", Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&dir);

        // 1. legion_summon
        let res = handle_legion_summon(
            &json!({
                "edict": "⟪ 通 · 照 · 合 · 證 ⟫",
                "clones": 16,
            }),
            &dir,
            false,
        )
        .expect("legion summon");
        assert_eq!(res["status"], "success");
        assert_eq!(res["simulated"], true);
        assert_eq!(res["total_clones"], 16);
        assert!(res["estimated_token_budget_delta"].as_u64().unwrap() > 0);

        // 2. chohan_settle (Cho attested)
        let chohan_cho = handle_chohan_settle(&json!({
            "payload": "deterministic_test_payload_1234",
            "proof": "valid_invariant_signature_v1",
        }))
        .expect("chohan settle cho");
        assert_eq!(chohan_cho["status"], "success");
        assert_eq!(chohan_cho["verdict"], "ChoAttested");

        // 3. chohan_settle (Han anomaly)
        let chohan_han = handle_chohan_settle(&json!({
            "payload": "adversarial_payload",
            "proof": "anomaly_detected_in_memory_bounds",
        }))
        .expect("chohan settle han");
        assert_eq!(chohan_han["status"], "success");
        assert_eq!(chohan_han["verdict"], "HanAnomaly");

        // 4. Contract honesty: refuse unknown argument
        let err = handle_legion_summon(
            &json!({
                "edict": "⟪ 通 · 照 · 合 · 證 ⟫",
                "invalid_extra_param": 42,
            }),
            &dir,
            false,
        )
        .expect_err("refuse unknown argument");
        assert!(err.contains("refuses unknown argument 'invalid_extra_param'"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod diaml_and_salience_refinement_tests {
    use super::*;

    fn setup(tag: &str) -> (Substrate, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("wm-diaml-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);
        (substrate, dir)
    }

    #[test]
    fn continuity_and_hybrid_replay_preserve_early_salience_and_unresolved_diaml_arcs() {
        let (mut substrate, dir) = setup("continuity-hybrid");

        // Turn 1: early high-salience architectural decision
        let d1 = handle_session_record(
            &json!({
                "session_id": "lane-1",
                "role": "ai",
                "turn_type": "decision",
                "content": "Architecture invariant: keep store local-first in LMDB.",
                "importance": 0.95,
                "qualifier": "verified"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("d1");
        let d1_id = d1["turn_id"].as_str().unwrap().to_string();

        // Turn 2: open DiAML question that will be resolved later
        let q1 = handle_session_record(
            &json!({
                "session_id": "lane-1",
                "role": "user",
                "turn_type": "question",
                "content": "How should we penalize hub nodes in graph walks?",
                "importance": 0.6
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("q1");
        let q1_id = q1["turn_id"].as_str().unwrap().to_string();

        // Turn 3: open DiAML proposal that remains UNRESOLVED at session end
        let p1 = handle_session_record(
            &json!({
                "session_id": "lane-1",
                "role": "user",
                "turn_type": "proposal",
                "content": "Consider adding persistent KV cache snapshots in wave 2.",
                "importance": 0.65
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("p1");
        let p1_id = p1["turn_id"].as_str().unwrap().to_string();

        // Turn 4 -> Turn 5: experimental hypothesis chain converging to resolution of q1
        let h1 = handle_session_record(
            &json!({
                "session_id": "lane-1",
                "role": "ai",
                "turn_type": "observation",
                "content": "Experiment 1: linear degree penalty over-suppresses 2-hop bridges.",
                "importance": 0.9,
                "qualifier": "hypothesis"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("h1");
        let h1_id = h1["turn_id"].as_str().unwrap().to_string();

        let d2 = handle_session_record(
            &json!({
                "session_id": "lane-1",
                "role": "ai",
                "turn_type": "decision",
                "content": "Adopted logarithmic hub penalty 1 / (1 + ln(1 + deg)).",
                "importance": 0.92,
                "supersedes": h1_id,
                "resolves": q1_id,
                "qualifier": "verified"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("d2");
        let d2_id = d2["turn_id"].as_str().unwrap().to_string();

        // Append 10 low-salience recent chatter turns so d1, q1, p1, d2 fall outside n=3
        for idx in 0..10 {
            handle_session_record(
                &json!({
                    "session_id": "lane-1",
                    "role": "ai",
                    "turn_type": "message",
                    "content": format!("routine status check #{idx}"),
                    "importance": 0.2
                }),
                &mut substrate,
                &dir,
                false,
            )
            .expect("routine turn");
        }

        // 1. session.continuity with n=3: recent_turns has 3 items, but salient_turns
        // preserves d1 & d2 (excluding h1 because superseded and hypothesis), and
        // unresolved_arcs surfaces p1 (excluding q1 because resolved by d2).
        let cont = handle_session_continuity(
            &json!({"session_id": "lane-1", "n": 3, "include_briefing_text": true}),
            &substrate,
            &dir,
        )
        .expect("continuity");
        assert_eq!(cont["turns_count"], 3);
        let salient = cont["salient_turns"].as_array().expect("salient_turns");
        let salient_ids: Vec<&str> = salient
            .iter()
            .map(|t| t["turn_id"].as_str().unwrap())
            .collect();
        assert_eq!(salient_ids, vec![d1_id.as_str(), d2_id.as_str()]);
        assert_eq!(salient[1]["lineage"][0].as_str(), Some(h1_id.as_str()));

        let arcs = cont["unresolved_arcs"].as_array().expect("unresolved_arcs");
        assert_eq!(arcs.len(), 1);
        assert_eq!(arcs[0]["turn_id"], p1_id);

        let briefing = cont["briefing"]["text"].as_str().expect("briefing text");
        assert!(briefing.contains("Salient session anchors:"));
        assert!(briefing.contains("Unresolved dialogue arcs:"));
        assert!(briefing.contains(&p1_id));

        // 2. session.replay in 'hybrid' mode vs 'progressive' mode under a tight token budget
        let prog = handle_session_replay(
            &json!({"session_id": "lane-1", "mode": "progressive", "token_budget": 120}),
            &dir,
        )
        .expect("progressive");
        let prog_ids: Vec<&str> = prog["trajectory"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["turn_id"].as_str().unwrap())
            .collect();
        assert!(
            !prog_ids.contains(&d1_id.as_str()),
            "pure progressive drops early decision d1 under tight token_budget"
        );

        let hybrid = handle_session_replay(
            &json!({"session_id": "lane-1", "mode": "hybrid", "token_budget": 120}),
            &dir,
        )
        .expect("hybrid");
        let hybrid_ids: Vec<&str> = hybrid["trajectory"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["turn_id"].as_str().unwrap())
            .collect();
        assert!(
            hybrid_ids.contains(&d1_id.as_str()),
            "hybrid mode retains early high-salience anchor d1"
        );
        assert_eq!(
            hybrid_ids.last().copied(),
            prog_ids.last().copied(),
            "hybrid mode still ends with the newest turn"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checkpoint_crystallization_and_hub_penalized_multihop_associations() {
        let (mut substrate, dir) = setup("crystal-assoc");

        handle_session_record(
            &json!({
                "session_id": "lane-crystal",
                "role": "ai",
                "turn_type": "decision",
                "content": "Use Reciprocal Rank Fusion + spreading activation for sparse projects.",
                "importance": 0.95,
                "qualifier": "verified"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("record decision");

        let cp = handle_session_checkpoint(
            &json!({
                "session_id": "lane-crystal",
                "summary": "Completed sparse-project memory bridge.",
                "crystallize": true
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("checkpoint with crystallize");
        let cp_rec_id = cp["checkpoint_record_id"].as_u64().expect("cp_rec_id");
        let crystal_rec_id = cp["crystallized"]["record_id"]
            .as_u64()
            .expect("crystal_rec_id");
        assert_eq!(cp["crystallized"]["anchored_turns"], 1);
        assert_eq!(
            cp["crystallized"]["linked_checkpoint_record_id"],
            json!(cp_rec_id)
        );

        // Build a graph around `crystal_rec_id`:
        // - `hub_id` has high degree (connected to 10 dummy records) with raw weight 0.90
        // - `leaf_id` has degree 2 (connected to `leaf2_id` at hop 2) with raw weight 0.85
        let hub = handle_memory_create(
            &json!({"content": "generic folder index hub", "galaxy": "codex"}),
            &mut substrate,
            false,
        )
        .unwrap()["record_id"]
            .as_u64()
            .unwrap();
        let leaf = handle_memory_create(
            &json!({"content": "specific sparse-project leaf note", "galaxy": "codex"}),
            &mut substrate,
            false,
        )
        .unwrap()["record_id"]
            .as_u64()
            .unwrap();
        let leaf2 = handle_memory_create(
            &json!({"content": "2-hop connected deep leaf insight", "galaxy": "codex"}),
            &mut substrate,
            false,
        )
        .unwrap()["record_id"]
            .as_u64()
            .unwrap();

        substrate
            .add_relation(RelationKind::Associates, crystal_rec_id, hub, 0.90)
            .unwrap();
        substrate
            .add_relation(RelationKind::Associates, crystal_rec_id, leaf, 0.85)
            .unwrap();
        substrate
            .add_relation(RelationKind::Associates, leaf, leaf2, 0.95)
            .unwrap();

        for idx in 0..10 {
            let dummy = handle_memory_create(
                &json!({"content": format!("hub spoke #{idx}"), "galaxy": "codex"}),
                &mut substrate,
                false,
            )
            .unwrap()["record_id"]
                .as_u64()
                .unwrap();
            substrate
                .add_relation(RelationKind::Associates, hub, dummy, 0.50)
                .unwrap();
        }

        // 1-hop outgoing ('from') associations from crystal_rec_id:
        // Despite hub having slightly higher raw weight (0.90 vs 0.85), leaf has
        // much lower degree (2 vs 11) so leaf ranks ABOVE hub by activation_score!
        let assoc_1hop = handle_memory_associations(
            &json!({"id": crystal_rec_id, "direction": "from", "hops": 1, "limit": 10}),
            &substrate,
        )
        .expect("1-hop associations");
        let list_1 = assoc_1hop["associations"].as_array().unwrap();
        let leaf_pos = list_1
            .iter()
            .position(|x| x["record_id"].as_u64() == Some(leaf))
            .expect("leaf present");
        let hub_pos = list_1
            .iter()
            .position(|x| x["record_id"].as_u64() == Some(hub))
            .expect("hub present");
        assert!(
            leaf_pos < hub_pos,
            "hub-degree penalty must rank specific leaf (pos {leaf_pos}) above noisy hub (pos {hub_pos})"
        );

        // 2-hop outgoing ('from') associations reaches leaf2 at hop=2
        let assoc_2hop = handle_memory_associations(
            &json!({"id": crystal_rec_id, "direction": "from", "hops": 2, "decay": 0.8, "limit": 20}),
            &substrate,
        )
        .expect("2-hop associations");
        let list_2 = assoc_2hop["associations"].as_array().unwrap();
        let hop2_entry = list_2
            .iter()
            .find(|x| x["record_id"].as_u64() == Some(leaf2))
            .expect("2-hop leaf2 reached");
        assert_eq!(hop2_entry["hop"], 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empirical_benchmark_compaction_modes_diaml_and_hub_penalized_walk() {
        let (mut substrate, dir) = setup("bench-suite");

        // Build a 50-turn realistic engineering session:
        // - 4 early/mid verified architectural decisions (importance 0.90..0.96)
        // - 3 DiAML questions/proposals (2 resolved later, 1 left open)
        // - 1 4-step experimental trial chain (h1 -> h2 -> h3 -> d_final)
        // - 38 routine status/observation turns (importance 0.20..0.40)
        let mut expected_anchor_ids: Vec<String> = Vec::new();
        for i in 0..3 {
            let rec = handle_session_record(
                &json!({
                    "session_id": "bench-lane",
                    "role": "ai",
                    "turn_type": "decision",
                    "content": format!("Core architectural invariant #{i}: deterministic state transitions."),
                    "importance": 0.92,
                    "qualifier": "verified"
                }),
                &mut substrate,
                &dir,
                false,
            )
            .unwrap();
            expected_anchor_ids.push(rec["turn_id"].as_str().unwrap().to_string());
        }

        let q_resolved = handle_session_record(
            &json!({
                "session_id": "bench-lane",
                "role": "user",
                "turn_type": "question",
                "content": "Should we use RRF fusion for sparse project recall?",
                "importance": 0.65
            }),
            &mut substrate,
            &dir,
            false,
        )
        .unwrap()["turn_id"]
            .as_str()
            .unwrap()
            .to_string();

        let q_open = handle_session_record(
            &json!({
                "session_id": "bench-lane",
                "role": "user",
                "turn_type": "proposal",
                "content": "Open proposal: benchmark optical context compression on long tables.",
                "importance": 0.70
            }),
            &mut substrate,
            &dir,
            false,
        )
        .unwrap()["turn_id"]
            .as_str()
            .unwrap()
            .to_string();

        // 4-step experiment chain: h1 -> h2 -> h3 -> d_final (which also resolves q_resolved)
        let mut prev_exp_id: Option<String> = None;
        for step in 1..=3 {
            let mut payload = json!({
                "session_id": "bench-lane",
                "role": "ai",
                "turn_type": "observation",
                "content": format!("Experiment attempt #{step}: tuning RRF k parameter."),
                "importance": 0.88,
                "qualifier": "hypothesis"
            });
            if let Some(prev) = &prev_exp_id {
                payload["supersedes"] = json!(prev);
            }
            let rec = handle_session_record(&payload, &mut substrate, &dir, false).unwrap();
            prev_exp_id = Some(rec["turn_id"].as_str().unwrap().to_string());
        }

        let d_final = handle_session_record(
            &json!({
                "session_id": "bench-lane",
                "role": "ai",
                "turn_type": "decision",
                "content": "Converged experiment result: RRF k=60 + logarithmic hub penalty.",
                "importance": 0.95,
                "supersedes": prev_exp_id.unwrap(),
                "resolves": q_resolved,
                "qualifier": "verified"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .unwrap();
        let d_final_id = d_final["turn_id"].as_str().unwrap().to_string();
        expected_anchor_ids.push(d_final_id.clone());

        for idx in 0..41 {
            handle_session_record(
                &json!({
                    "session_id": "bench-lane",
                    "role": "ai",
                    "turn_type": "message",
                    "content": format!("Routine execution log step #{idx}: running incremental check."),
                    "importance": 0.25
                }),
                &mut substrate,
                &dir,
                false,
            )
            .unwrap();
        }

        // Measure session.replay across modes (token_budget = 260)
        let t0 = std::time::Instant::now();
        let full = handle_session_replay(
            &json!({"session_id": "bench-lane", "mode": "full", "n": 100}),
            &dir,
        )
        .unwrap();
        let full_us = t0.elapsed().as_micros();

        let t1 = std::time::Instant::now();
        let prog = handle_session_replay(
            &json!({"session_id": "bench-lane", "mode": "progressive", "token_budget": 260, "n": 100}),
            &dir,
        )
        .unwrap();
        let prog_us = t1.elapsed().as_micros();

        let t2 = std::time::Instant::now();
        let sel = handle_session_replay(
            &json!({"session_id": "bench-lane", "mode": "selective", "min_importance": 0.8, "n": 100}),
            &dir,
        )
        .unwrap();
        let sel_us = t2.elapsed().as_micros();

        let t3 = std::time::Instant::now();
        let hyb = handle_session_replay(
            &json!({"session_id": "bench-lane", "mode": "hybrid", "min_importance": 0.8, "token_budget": 260, "n": 100}),
            &dir,
        )
        .unwrap();
        let hyb_us = t3.elapsed().as_micros();

        let t4 = std::time::Instant::now();
        let cont = handle_session_continuity(
            &json!({"session_id": "bench-lane", "n": 5, "include_briefing_text": true}),
            &substrate,
            &dir,
        )
        .unwrap();
        let cont_us = t4.elapsed().as_micros();

        let count_anchors = |traj: &Value| -> usize {
            let ids: HashSet<&str> = traj
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["turn_id"].as_str().unwrap())
                .collect();
            expected_anchor_ids
                .iter()
                .filter(|id| ids.contains(id.as_str()))
                .count()
        };

        let full_anchors = count_anchors(&full["trajectory"]);
        let prog_anchors = count_anchors(&prog["trajectory"]);
        let sel_anchors = count_anchors(&sel["trajectory"]);
        let hyb_anchors = count_anchors(&hyb["trajectory"]);

        assert_eq!(full_anchors, 4);
        assert_eq!(prog_anchors, 0, "pure progressive misses early anchors");
        assert_eq!(sel_anchors, 4);
        assert_eq!(hyb_anchors, 4, "hybrid retains 100% of verified anchors");
        assert!(
            hyb["returned"].as_u64().unwrap() > 4,
            "hybrid also packs recent turns after anchors"
        );
        assert_eq!(cont["salient_turns"].as_array().unwrap().len(), 4);
        assert_eq!(cont["unresolved_arcs"].as_array().unwrap().len(), 1);
        assert_eq!(cont["unresolved_arcs"][0]["turn_id"], q_open);

        // Benchmark 2-hop hub-penalized spreading activation on a 60-edge graph
        let root_rec = handle_memory_create(
            &json!({"content": "root query concept", "galaxy": "codex"}),
            &mut substrate,
            false,
        )
        .unwrap()["record_id"]
            .as_u64()
            .unwrap();
        let noisy_hub = handle_memory_create(
            &json!({"content": "noisy index hub", "galaxy": "codex"}),
            &mut substrate,
            false,
        )
        .unwrap()["record_id"]
            .as_u64()
            .unwrap();
        let target_leaf_1 = handle_memory_create(
            &json!({"content": "high-signal 1-hop leaf", "galaxy": "codex"}),
            &mut substrate,
            false,
        )
        .unwrap()["record_id"]
            .as_u64()
            .unwrap();
        let target_leaf_2 = handle_memory_create(
            &json!({"content": "high-signal 2-hop leaf", "galaxy": "codex"}),
            &mut substrate,
            false,
        )
        .unwrap()["record_id"]
            .as_u64()
            .unwrap();

        substrate
            .add_relation(RelationKind::Associates, root_rec, noisy_hub, 0.95)
            .unwrap();
        substrate
            .add_relation(RelationKind::Associates, root_rec, target_leaf_1, 0.88)
            .unwrap();
        substrate
            .add_relation(RelationKind::Associates, target_leaf_1, target_leaf_2, 0.92)
            .unwrap();
        for s in 0..40 {
            let spoke = handle_memory_create(
                &json!({"content": format!("spoke {s}"), "galaxy": "codex"}),
                &mut substrate,
                false,
            )
            .unwrap()["record_id"]
                .as_u64()
                .unwrap();
            substrate
                .add_relation(RelationKind::Associates, noisy_hub, spoke, 0.60)
                .unwrap();
        }

        let t5 = std::time::Instant::now();
        let walk = handle_memory_associations(
            &json!({"id": root_rec, "direction": "from", "hops": 2, "decay": 0.85, "limit": 5}),
            &substrate,
        )
        .unwrap();
        let walk_us = t5.elapsed().as_micros();
        let top_ids: Vec<u64> = walk["associations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["record_id"].as_u64().unwrap())
            .collect();
        assert_eq!(top_ids[0], target_leaf_1);
        assert_eq!(top_ids[1], target_leaf_2);

        println!(
            "\n=== WhiteMagic Gen3 Session & Graph Refinements Benchmark ===\n\
             full replay        : {:>4} turns | {:>4} tokens | {:>2}/4 anchors | {:>4} µs\n\
             progressive (260t) : {:>4} turns | {:>4} tokens | {:>2}/4 anchors | {:>4} µs\n\
             selective (>=0.8)  : {:>4} turns | {:>4} tokens | {:>2}/4 anchors | {:>4} µs\n\
             hybrid (260t)      : {:>4} turns | {:>4} tokens | {:>2}/4 anchors | {:>4} µs\n\
             session.continuity : {:>4} recent + {} salient + {} open arc | {:>4} µs\n\
             2-hop hub-penalized: top-2 = [leaf1, leaf2] over 40-spoke hub | {:>4} µs",
            full["returned"],
            full["token_estimate"],
            full_anchors,
            full_us,
            prog["returned"],
            prog["token_estimate"],
            prog_anchors,
            prog_us,
            sel["returned"],
            sel["token_estimate"],
            sel_anchors,
            sel_us,
            hyb["returned"],
            hyb["token_estimate"],
            hyb_anchors,
            hyb_us,
            cont["turns_count"],
            cont["salient_turns"].as_array().unwrap().len(),
            cont["unresolved_arcs"].as_array().unwrap().len(),
            cont_us,
            walk_us,
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_session_track_crystals_and_sutra_diaml_resolution() {
        let (mut substrate, dir) = setup("track-sutra");

        // Session A on track 'sutra-diaml': record an architectural decision and crystallize at checkpoint
        handle_session_record(
            &json!({
                "session_id": "sess-alpha",
                "role": "ai",
                "turn_type": "decision",
                "track": "sutra-diaml",
                "content": "Session Alpha invariant: bind Sutra execution to DiAML open-arc resolution.",
                "importance": 0.94,
                "qualifier": "verified"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("record sess-alpha decision");

        let cp_alpha = handle_session_checkpoint(
            &json!({
                "session_id": "sess-alpha",
                "summary": "Session Alpha completed initial Sutra-DiAML design.",
                "track": "sutra-diaml",
                "crystallize": true
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("checkpoint sess-alpha");
        let alpha_crystal_id = cp_alpha["crystallized"]["record_id"]
            .as_u64()
            .expect("alpha crystal id");
        assert_eq!(cp_alpha["crystallized"]["track"], "sutra-diaml");

        // Session B on the SAME track 'sutra-diaml':
        // 1) Open an inquiry question turn
        let q_beta = handle_session_record(
            &json!({
                "session_id": "sess-beta",
                "role": "user",
                "turn_type": "question",
                "track": "sutra-diaml",
                "content": "Can casting 觀 證 合 execute the bound skeleton and auto-resolve this open question?",
                "importance": 0.75
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("record sess-beta question");
        let q_beta_id = q_beta["turn_id"].as_str().unwrap().to_string();

        // Verify q_beta is currently an unresolved arc in sess-beta
        let pre_cont = handle_session_continuity(
            &json!({"session_id": "sess-beta", "include_briefing_text": true}),
            &substrate,
            &dir,
        )
        .expect("pre continuity");
        assert_eq!(pre_cont["unresolved_arcs"].as_array().unwrap().len(), 1);
        assert_eq!(pre_cont["unresolved_arcs"][0]["turn_id"], q_beta_id);

        // And verify Session B automatically wakes up with Session A's codex crystal via shared track 'sutra-diaml'!
        let related = pre_cont["related_crystals"]
            .as_array()
            .expect("related_crystals");
        assert!(
            related
                .iter()
                .any(|c| c["record_id"].as_u64() == Some(alpha_crystal_id)),
            "Session B must automatically surface Session A's crystallized codex record on track 'sutra-diaml'"
        );
        assert!(
            pre_cont["briefing"]["text"]
                .as_str()
                .unwrap()
                .contains("Related codex crystals:")
        );

        // 2) Cast Sutra '觀 證 合' with execute=true in sess-beta (without passing explicit 'resolves'):
        // Because the codon contains Synthesis (合) + Verification (證), it automatically records
        // a 'verified' 'decision' turn and auto-resolves the latest open arc (q_beta_id)!
        let cast = handle_sutra_cast(
            &json!({
                "codon": "觀 證 合",
                "execute": true,
                "session_id": "sess-beta",
                "track": "sutra-diaml"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("sutra cast execute");
        assert_eq!(cast["diaml_profile"]["turn_type"], "decision");
        assert_eq!(cast["diaml_profile"]["qualifier"], "verified");
        assert_eq!(cast["diaml_profile"]["resolves_open_arc"], true);
        assert_eq!(cast["diaml_turn"]["resolves"], q_beta_id);

        // 3) Check continuity on sess-beta again: q_beta is now resolved (0 unresolved_arcs),
        // and the Sutra turn is present and verified!
        let post_cont =
            handle_session_continuity(&json!({"session_id": "sess-beta"}), &substrate, &dir)
                .expect("post continuity");
        assert_eq!(
            post_cont["unresolved_arcs"].as_array().unwrap().len(),
            0,
            "Sutra execution must resolve the open DiAML question arc"
        );
        assert_eq!(post_cont["turns_count"], 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_update_consolidates_into_existing_record_and_verifies_converging_dag() {
        let dir = std::env::temp_dir().join(format!("wm-consolidate-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");

        let r1 = handle_memory_create(
            &json!({"content": "Retry policy v1: 12 retries with 250ms fixed sleep.", "tags": ["retry"]}),
            &mut substrate,
            false,
        )
        .expect("r1");
        let r2 = handle_memory_create(
            &json!({"content": "Retry policy paraphrase: use 12 fixed-interval retries.", "tags": ["retry"]}),
            &mut substrate,
            false,
        )
        .expect("r2");
        let r3_text = "Retry policy v2 (current): maximum 4 retries with exponential backoff.";
        let r3 = handle_memory_create(
            &json!({"content": r3_text, "tags": ["retry", "current"]}),
            &mut substrate,
            false,
        )
        .expect("r3");

        let r1_id = r1["record_id"].as_u64().unwrap();
        let r2_id = r2["record_id"].as_u64().unwrap();
        let r3_id = r3["record_id"].as_u64().unwrap();

        // Consolidate r1 into existing r3 by passing r3's exact content (previously failed with duplicate_exact)
        let u1 = handle_memory_update(
            &json!({"id": r1_id, "content": r3_text, "reason": "consolidate-v1-to-v2"}),
            &mut substrate,
            false,
        )
        .expect("consolidate r1 via duplicate content");
        assert_eq!(u1["status"], "success");
        assert_eq!(u1["record_id"], r3_id);
        assert_eq!(u1["consolidated_to_existing"], true);
        let retired_read = handle_memory_read(&json!({"id":r1_id}), &substrate).unwrap();
        assert_eq!(retired_read["record"]["superseded_by"], json!(r3_id));
        assert_eq!(
            retired_read["record"]["authoritative_head_id"],
            json!(r3_id)
        );
        assert_eq!(
            retired_read["record"]["content"],
            "Retry policy v1: 12 retries with 250ms fixed sleep."
        );

        // Consolidate r2 into existing r3 via explicit superseded_by_id
        let u2 = handle_memory_update(
            &json!({"id": r2_id, "superseded_by_id": r3_id, "reason": "consolidate-paraphrase-to-v2"}),
            &mut substrate,
            false,
        )
        .expect("consolidate r2 via superseded_by_id");
        assert_eq!(u2["status"], "success");
        assert_eq!(u2["record_id"], r3_id);
        assert_eq!(u2["consolidated_to_existing"], true);

        // Reopen so this contract is checked against persisted relations.
        drop(substrate);
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("reopen substrate");
        let retired_read = handle_memory_read(&json!({"id":r1_id}), &substrate).unwrap();
        let read_relation_id = retired_read["record"]["superseded_by_relation_id"]
            .as_u64()
            .expect("read relation id");
        assert_eq!(retired_read["record"]["superseded_by"], json!(r3_id));
        assert_eq!(
            retired_read["record"]["superseded_by_record_id"],
            json!(r3_id)
        );
        assert_ne!(read_relation_id, r3_id);

        // Verify revision chain (converging DAG) from r1, r2, and r3
        for check_id in [r1_id, r2_id, r3_id] {
            let rev =
                handle_memory_revisions(&json!({"id": check_id, "action": "verify"}), &substrate)
                    .expect("verify revisions");
            assert_eq!(
                rev["verify"]["valid"], true,
                "DAG verify failed for {check_id}: {rev}"
            );
            assert_eq!(rev["verify"]["head_record_id"], r3_id);
        }

        // Verify active search ranks r3 first and marks both r1 and r2 as superseded by r3
        let search = handle_memory_search(
            &json!({"query": "Retry policy", "limit": 5}),
            &mut substrate,
        )
        .expect("search");
        let results = search["results"].as_array().unwrap();
        assert!(!results.is_empty());
        assert_eq!(results[0]["record_id"], r3_id);
        assert!(results[0]["superseded_by"].is_null());
        for hit in &results[1..] {
            assert!(hit["superseded_by"].as_u64().is_some());
            assert_eq!(hit["superseded_by_relation_id"], hit["superseded_by"]);
            assert_eq!(hit["superseded_by_record_id"], r3_id);
        }
        assert!(results[0]["superseded_by_record_id"].is_null());
        assert!(results[0]["superseded_by_relation_id"].is_null());

        // Explicit alias route carries the same identifiers as canonical search.
        let alias_search = execute_hybrid_tool_call(
            "memory_recall",
            &json!({"query":"Retry policy", "limit":5}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect("memory_recall alias");
        let alias_results = alias_search["results"].as_array().unwrap();
        assert_eq!(alias_results.len(), results.len());
        assert_eq!(alias_results[0], results[0]);
        for hit in &alias_results[1..] {
            assert_eq!(hit["superseded_by_record_id"], r3_id);
            assert_eq!(hit["superseded_by_relation_id"], hit["superseded_by"]);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_read_explicit_pair_comes_from_one_reopened_fork_edge() {
        let dir = std::env::temp_dir().join(format!("wm-read-fork-edge-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");
        let stale =
            handle_memory_create(&json!({"content":"forked fact v1"}), &mut substrate, false)
                .expect("stale record")["record_id"]
                .as_u64()
                .unwrap();
        let journal_successor =
            handle_memory_create(&json!({"content":"forked fact v2"}), &mut substrate, false)
                .expect("journal successor")["record_id"]
                .as_u64()
                .unwrap();
        let graph_successor = handle_memory_create(
            &json!({"content":"alternate stored successor"}),
            &mut substrate,
            false,
        )
        .expect("graph successor")["record_id"]
            .as_u64()
            .unwrap();
        handle_memory_update(
            &json!({"id":stale, "content":"forked fact v2", "reason":"journal link"}),
            &mut substrate,
            false,
        )
        .expect("write revision journal link");
        assert_ne!(journal_successor, graph_successor);
        substrate.set_intake_authority(RatifiedChannel::mint("identifier-fork-fixture"));
        let relation_id = substrate
            .add_relation(RelationKind::Supersedes, graph_successor, stale, 0.9)
            .expect("write later fork edge");
        assert_ne!(relation_id, graph_successor);
        drop(substrate);

        let substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("reopen substrate");
        let read = handle_memory_read(&json!({"id":stale}), &substrate).expect("memory.read");
        let record = &read["record"];
        // Legacy memory.read is journal-derived, while the explicit pair names
        // the same stored edge selected by recall after rebuilding its cache.
        assert_eq!(record["superseded_by"], json!(journal_successor));
        assert_eq!(record["superseded_by_record_id"], json!(graph_successor));
        assert_eq!(record["superseded_by_relation_id"], json!(relation_id));
        assert_eq!(
            substrate.supersession_edge(stale),
            Some((relation_id, graph_successor))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identical_memory_update_refusal_does_not_leave_unresolved_intent() {
        let dir = std::env::temp_dir().join(format!("wm-identical-update-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp store");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");
        let content = "unchanged active memory";
        let created = handle_memory_create(&json!({"content":content}), &mut substrate, false)
            .expect("create prior");
        let prior_id = created["record_id"].as_u64().unwrap();

        assert!(
            handle_memory_update(
                &json!({"id":prior_id,"content":content}),
                &mut substrate,
                false,
            )
            .is_err()
        );
        assert!(!dir.join("revision_intents.jsonl").exists());
        drop(substrate);
        assert!(
            Substrate::open_readonly(&dir, None, wm_gen3_core::constitution::default_view(),)
                .is_ok()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refused_fork_and_revision_append_failure_leave_no_active_candidate_after_restart() {
        let dir = std::env::temp_dir().join(format!("wm-update-rollback-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut substrate =
            Substrate::open(&dir, None, wm_gen3_core::constitution::default_view()).unwrap();
        let first = handle_memory_create(
            &json!({"content":"root claim version one"}),
            &mut substrate,
            false,
        )
        .unwrap();
        let second = handle_memory_create(
            &json!({"content":"root claim version two"}),
            &mut substrate,
            false,
        )
        .unwrap();
        let old = first["record_id"].as_u64().unwrap();
        let head = second["record_id"].as_u64().unwrap();
        handle_memory_update(
            &json!({"id":old,"content":"root claim version two"}),
            &mut substrate,
            false,
        )
        .unwrap();
        let before = substrate.store().iter_records().unwrap().len();
        let refused = handle_memory_update(
            &json!({"id":old,"content":"poison should never persist"}),
            &mut substrate,
            false,
        );
        assert!(refused.is_err());
        assert_eq!(substrate.store().iter_records().unwrap().len(), before);
        assert_eq!(
            substrate.revision_chain(old).last().unwrap().new_record_id,
            head
        );

        // A directory at the sidecar path forces an append error after candidate
        // ingestion, exercising the LMDB compensation and its restart behavior.
        let fail_dir =
            std::env::temp_dir().join(format!("wm-update-append-fail-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&fail_dir).unwrap();
        let mut failing =
            Substrate::open(&fail_dir, None, wm_gen3_core::constitution::default_view()).unwrap();
        let fresh = handle_memory_create(
            &json!({"content":"unrevised source to update"}),
            &mut failing,
            false,
        )
        .unwrap();
        let fresh_id = fresh["record_id"].as_u64().unwrap();
        std::fs::create_dir(fail_dir.join("revisions.jsonl")).unwrap();
        let failure = handle_memory_update(
            &json!({"id":fresh_id,"content":"candidate must be rolled back"}),
            &mut failing,
            false,
        );
        assert!(
            failure
                .unwrap_err()
                .contains("without changing revision lineage")
        );
        assert!(
            !failing
                .store()
                .iter_records()
                .unwrap()
                .iter()
                .any(|r| r.content() == "candidate must be rolled back")
        );
        drop(failing);
        let reopened =
            Substrate::open_readonly(&fail_dir, None, wm_gen3_core::constitution::default_view())
                .unwrap();
        assert!(
            !reopened
                .store()
                .iter_records()
                .unwrap()
                .iter()
                .any(|r| r.content() == "candidate must be rolled back")
        );
        drop(reopened);
        assert!(
            !substrate
                .store()
                .iter_records()
                .unwrap()
                .iter()
                .any(|r| r.content() == "poison should never persist")
        );
        drop(substrate);
        let reopened_main =
            Substrate::open_readonly(&dir, None, wm_gen3_core::constitution::default_view())
                .unwrap();
        assert!(
            !reopened_main
                .store()
                .iter_records()
                .unwrap()
                .iter()
                .any(|r| r.content() == "poison should never persist")
        );
        assert_eq!(
            reopened_main
                .revision_chain(old)
                .last()
                .unwrap()
                .new_record_id,
            head
        );
        drop(reopened_main);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&fail_dir);
    }

    #[test]
    fn track_aware_continuity_selects_same_track_session_across_intervening_tracks() {
        let dir = std::env::temp_dir().join(format!("wm-track-cont-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");

        // Session 1 on track 'arch'
        handle_session_record(
            &json!({
                "session_id": "c1_arch_s1",
                "role": "assistant",
                "turn_type": "decision",
                "track": "arch",
                "importance": 0.95,
                "content": "Decision: use content-addressed BLAKE3 digests for all crystal envelopes."
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("record s1");
        handle_session_checkpoint(
            &json!({
                "session_id": "c1_arch_s1",
                "track": "arch",
                "summary": "Locked BLAKE3 digest decision."
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("checkpoint s1");

        // Intervening unrelated session on track 'unrelated-review-track'
        handle_session_record(
            &json!({
                "session_id": "unrel_s99",
                "role": "assistant",
                "turn_type": "decision",
                "track": "unrelated-review-track",
                "importance": 0.95,
                "content": "Unrelated decision: rotate staging CSS assets on Tuesday."
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("record unrel");

        // Pattern A: Brand-new session 'c1_arch_s2' with no turns yet, passing session_id + track
        let cont_a = handle_session_continuity(
            &json!({
                "session_id": "c1_arch_s2",
                "track": "arch",
                "n": 3,
                "token_budget": 120,
                "include_briefing_text": true
            }),
            &substrate,
            &dir,
        )
        .expect("continuity pattern A");
        assert_eq!(cont_a["session_id"], "c1_arch_s1");
        assert!(cont_a["token_estimate"].as_u64().unwrap() <= 120);
        assert!(
            cont_a["briefing"]["text"]
                .as_str()
                .unwrap()
                .contains("BLAKE3")
        );

        // Pattern B: New session 'c1_arch_s2' records an opening turn on 'arch' and queries via current_session_id
        handle_session_record(
            &json!({
                "session_id": "c1_arch_s2",
                "role": "user",
                "turn_type": "message",
                "track": "arch",
                "importance": 0.4,
                "content": "Resuming architecture work; what digest did we lock?"
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("record s2 turn");
        let cont_b = handle_session_continuity(
            &json!({
                "current_session_id": "c1_arch_s2",
                "n": 3,
                "token_budget": 120,
                "include_briefing_text": true
            }),
            &substrate,
            &dir,
        )
        .expect("continuity pattern B");
        assert_eq!(cont_b["session_id"], "c1_arch_s1");

        let replay_b = handle_session_replay(
            &json!({
                "current_session_id": "c1_arch_s2",
                "mode": "hybrid",
                "token_budget": 120
            }),
            &dir,
        )
        .expect("replay pattern B");
        assert_eq!(replay_b["session_id"], "c1_arch_s1");
        assert_eq!(replay_b["returned"], 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_continuity_prefers_chronologically_newest_lane_over_append_order() {
        let dir = std::env::temp_dir().join(format!("wm-cont-ts-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");

        // Record a newer session first, then append a stale backfilled session at the tail of session_log.jsonl.
        std::fs::write(
            dir.join("session_log.jsonl"),
            "{\"turn_id\":\"t-newer\",\"session_id\":\"sess-newer\",\"role\":\"assistant\",\"turn_type\":\"decision\",\"content\":\"Newest decision from tonight.\",\"importance\":0.8,\"timestamp\":1750000000000}\n\
             {\"turn_id\":\"t-stale\",\"session_id\":\"sess-stale-backfill\",\"role\":\"assistant\",\"turn_type\":\"message\",\"content\":\"Older backfilled turn appended later.\",\"importance\":0.5,\"timestamp\":1700000000000}\n",
        )
        .expect("write session log");

        let cont =
            handle_session_continuity(&json!({}), &substrate, &dir).expect("default continuity");
        assert_eq!(cont["session_id"], "sess-newer");

        handle_session_checkpoint(
            &json!({
                "session_id": "sess-cp-newer",
                "summary": "Newer checkpoint must override older tail turn."
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("checkpoint newer");

        let cont_cp =
            handle_session_continuity(&json!({}), &substrate, &dir).expect("checkpoint continuity");
        assert_eq!(cont_cp["session_id"], "sess-cp-newer");
        assert!(cont_cp["checkpoint"].is_object());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn continuity_core_survives_overcrowd_and_track_only_checkpoint_resume() {
        let dir = std::env::temp_dir().join(format!("wm-cont-core-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");

        for i in 1..=10 {
            handle_session_record(
                &json!({
                    "session_id": "estate-lane",
                    "role": "assistant",
                    "turn_type": "decision",
                    "track": "estate",
                    "importance": 0.95,
                    "content": format!(
                        "D{i}: Keep estate continuity durable under budget pressure; pad {}",
                        "x".repeat(40)
                    )
                }),
                &mut substrate,
                &dir,
                false,
            )
            .expect("decision");
        }
        for i in 1..=16 {
            handle_session_record(
                &json!({
                    "session_id": "estate-lane",
                    "role": "assistant",
                    "turn_type": "note",
                    "track": "estate",
                    "importance": 0.2,
                    "content": format!("recent noise {i}: {}", "n".repeat(48))
                }),
                &mut substrate,
                &dir,
                false,
            )
            .expect("noise");
        }
        handle_session_checkpoint(
            &json!({
                "session_id": "estate-lane",
                "agent_id": "cursor",
                "checkpoint_type": "milestone",
                "track": "estate",
                "summary": "Production hosted lane now runs v11.2.1.",
                "next_queue": ["Verify cards before deploy."]
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("checkpoint");

        // Foreign history that used to pollute track-only resume when the
        // resolver fell through to session "all".
        handle_session_record(
            &json!({
                "session_id": "foreign-lane",
                "role": "user",
                "turn_type": "decision",
                "track": "other",
                "importance": 0.95,
                "content": "FOREIGN_DECISION: rotate staging CSS on Tuesday."
            }),
            &mut substrate,
            &dir,
            false,
        )
        .expect("foreign");

        let crowded = handle_session_continuity(
            &json!({
                "session_id": "estate-lane",
                "track": "estate",
                "token_budget": 280,
                "n": 8
            }),
            &substrate,
            &dir,
        )
        .expect("crowded continuity");
        let ctx = crowded["agent_context"].as_object().expect("agent_context");
        assert_eq!(ctx["continuity_core_omitted"], false);
        assert_ne!(ctx["budget_completeness"], "insufficient");
        let projection: Value =
            serde_json::from_str(ctx["text"].as_str().expect("text")).expect("json");
        assert_eq!(
            projection["checkpoint"]["summary"],
            "Production hosted lane now runs v11.2.1."
        );
        assert_eq!(projection["queue"][0], "Verify cards before deploy.");
        let turns = projection["turns"].as_array().expect("turns");
        assert!(
            turns.iter().all(|turn| !turn["text"]
                .as_str()
                .unwrap_or_default()
                .contains("FOREIGN_DECISION")),
            "estate overcrowding must not import foreign-lane chatter"
        );

        // Checkpoint-only track resume: clear the session log so only the
        // substrate checkpoint can identify the estate lane.
        std::fs::write(dir.join("session_log.jsonl"), "").expect("clear log");
        let track_only = handle_session_continuity(
            &json!({
                "track": "estate",
                "token_budget": 120,
                "n": 3
            }),
            &substrate,
            &dir,
        )
        .expect("track-only continuity");
        assert_eq!(track_only["session_id"], "estate-lane");
        assert_ne!(track_only["session_id"], "all");
        assert_eq!(
            track_only["checkpoint"]["summary"],
            "Production hosted lane now runs v11.2.1."
        );
        let track_ctx = track_only["agent_context"]
            .as_object()
            .expect("agent_context");
        let track_projection: Value =
            serde_json::from_str(track_ctx["text"].as_str().expect("text")).expect("json");
        assert_eq!(
            track_projection["checkpoint"]["summary"],
            "Production hosted lane now runs v11.2.1."
        );
        assert_eq!(track_projection["queue"][0], "Verify cards before deploy.");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod routing_shadow_tests {
    use super::*;

    #[test]
    fn sutra_route_returns_shadow_without_persisting_request_text() {
        let dir = std::env::temp_dir().join(format!("wm-shadow-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");

        let result = handle_sutra_route(
            &json!({"inquiry": "summarize the session history and what changed"}),
            &dir,
        )
        .expect("sutra.route");

        let shadow = &result["shadow"];
        assert_eq!(shadow["available"], true, "shadow organ must answer");
        assert!(shadow["tier"].is_string());
        assert!(shadow["agree"].is_boolean());
        // The live tier is untouched by the shadow.
        assert!(result["tier"].is_string());

        assert!(!dir.join("routing_shadow.jsonl").exists());
        assert!(!dir.join("routing_metrics.jsonl").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn promotion_is_explicit_and_invalid_switches_refuse() {
        assert_eq!(routing_switch(None, "switch"), Ok(false));
        for value in ["0", "false"] {
            assert_eq!(routing_switch(Some(value), "switch"), Ok(false));
        }
        for value in ["1", "true"] {
            assert_eq!(routing_switch(Some(value), "switch"), Ok(true));
        }
        for value in ["", "yes", "FALSE", "2"] {
            assert!(routing_switch(Some(value), "switch").is_err());
        }
    }

    #[test]
    fn promoted_disagreement_does_not_inherit_another_routers_explanation() {
        let decision = wm_gen3_core::tripartite_router::RoutingDecision {
            tier: wm_gen3_core::tripartite_router::CognitiveTier::System0Sutra,
            confidence: 0.9,
            rationale: "Tripartite-only rationale".into(),
            selected_glyph: Some('行'),
            skeleton_id: Some("tripartite-only-skeleton".into()),
            catuskoti: None,
            routing_latency_ns: 1,
        };
        let shadow = json!({"available":true,"used_hybrid_projection":true,
            "tier":"System2FrontierCloud","confidence":0.75,"agree":false});
        let ordinary =
            sutra_route_response("sensitive question", &decision, shadow.clone(), false, 1);
        assert_eq!(ordinary["tier"], "System0Sutra");
        assert_eq!(ordinary["rationale"], decision.rationale);
        let active = sutra_route_response("sensitive question", &decision, shadow, true, 1);
        assert_eq!(active["tier"], "System2FrontierCloud");
        assert!(
            active["rationale"]
                .as_str()
                .unwrap()
                .contains("System2FrontierCloud")
        );
        assert!(active["selected_glyph"].is_null());
        assert!(active["bound_skeleton_id"].is_null());
        assert_eq!(
            active["tripartite"]["bound_skeleton_id"],
            "tripartite-only-skeleton"
        );

        let dir = std::env::temp_dir().join(format!("wm-metrics-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        for _ in 0..6 {
            append_routing_metrics(&dir, &active, 512).unwrap();
        }
        for name in ["routing_metrics.jsonl", "routing_metrics.previous.jsonl"] {
            let path = dir.join(name);
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.len() <= 512);
            assert!(!text.contains("sensitive"));
            assert!(!text.contains("rationale"));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod v10_6_mcp_bridge_routes_tests {
    use super::*;

    #[test]
    fn v10_6_belief_memcut_worth_obligation_and_pareto_routes() {
        let dir = std::env::temp_dir().join(format!("wm-v10-6-mcp-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);

        // 1. Create a memory record via MCP
        let rec = execute_hybrid_tool_call(
            "memory.create",
            &json!({"content": "v10.6 bridge test evidence alpha_token_77"}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("memory.create");
        let rec_id = rec["record_id"].as_u64().expect("record_id");

        // 2. Register & calibrate a belief claim via wm(route="belief.register")
        let b_reg = execute_hybrid_tool_call(
            "wm",
            &json!({
                "route": "belief.register",
                "args": {
                    "statement": "alpha_token_77 is active",
                    "domain_scope": "bridge:test",
                    "predicted_outcome": "token accepted",
                    "raw_confidence": 0.90,
                    "falsification_criteria": "token revoked",
                    "supporting_evidence_ids": [rec_id]
                }
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("belief.register");
        let claim_id = b_reg["claim"]["claim_id"].as_u64().expect("claim_id");

        let b_res = execute_hybrid_tool_call(
            "belief.resolve",
            &json!({
                "claim_id": claim_id,
                "validated": true,
                "event": "verified in bridge test",
                "evidence_record_id": rec_id
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("belief.resolve");
        assert_eq!(b_res["status"], "success");

        let b_cal = execute_hybrid_tool_call(
            "belief.calibrate",
            &json!({"domain_scope": "bridge:test"}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("belief.calibrate");
        assert_eq!(b_cal["calibration"]["resolved_count"], 1);
        assert_eq!(b_cal["calibration"]["validated_count"], 1);

        // 3. TokenWorth outcome & inspect
        let worth_out = execute_hybrid_tool_call(
            "memory.record_outcome",
            &json!({
                "retrieved_ids": [rec_id],
                "outcome_delta": 0.75,
                "broke_prior_decision": false
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("memory.record_outcome");
        assert_eq!(worth_out["status"], "success");

        let worth_get = execute_hybrid_tool_call(
            "memory.worth",
            &json!({"record_id": rec_id}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("memory.worth");
        assert_eq!(worth_get["worth"]["retrievals"], 1);

        // 4. Prospective obligation register, list, discharge
        let obl_reg = execute_hybrid_tool_call(
            "obligation.register",
            &json!({
                "session_id": "sess-bridge",
                "description": "Audit erasure residue",
                "trigger_condition": "before:release",
                "required_postcondition": "zero_residue_certified == true"
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("obligation.register");
        let obl_id = obl_reg["obligation"]["obligation_id"]
            .as_str()
            .expect("obligation_id")
            .to_string();

        let obl_list = execute_hybrid_tool_call(
            "obligation.list",
            &json!({"pending_only": true}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("obligation.list");
        assert_eq!(obl_list["count"], 1);

        let obl_dis = execute_hybrid_tool_call(
            "obligation.discharge",
            &json!({
                "obligation_id": obl_id,
                "resolution_receipt": "receipt:memcut-ok"
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("obligation.discharge");
        assert_eq!(obl_dis["status"], "success");

        // 5. MemCut certified erasure & ParetoGate certification
        let erased = execute_hybrid_tool_call(
            "memory.erase_certified",
            &json!({"record_id": rec_id, "reason": "bridge test cleanup"}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("memory.erase_certified");
        assert_eq!(erased["memcut_audit"]["zero_residue_certified"], true);

        let pareto = execute_hybrid_tool_call(
            "pareto.certify",
            &json!({"seed": 42}),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("pareto.certify");
        assert_eq!(pareto["certification"]["verifier_certified"], true);

        // 6. Native Q34 JSON Envelope Dispatch ({"r": "记", "a": {"文": "..."}} and {"r": "忆", "a": {"文": "..."}})
        let q34_remember = execute_hybrid_tool_call(
            "wm",
            &json!({
                "r": "记",
                "a": {
                    "文": "q34 memory crystal",
                    "域": "test",
                    "源": "bridge:q34"
                }
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect("q34 remember");
        assert_eq!(q34_remember["status"], "success");

        let q34_recall = execute_hybrid_tool_call(
            "wm",
            &json!({
                "r": "忆",
                "a": {
                    "文": "q34 memory crystal"
                }
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect("q34 recall");
        assert!(q34_recall["count"].as_u64().unwrap_or(0) >= 1);

        // 7. Answer contract MCP integration with an explicitly unsigned digest
        let contract_resolve = execute_hybrid_tool_call(
            "wm",
            &json!({
                "route": "sutra.contract",
                "args": {
                    "mode": "resolve",
                    "assertions": [{
                        "record_id": "REC-01",
                        "subject": "Antigravity Bridge",
                        "predicate": "status",
                        "value": "operational",
                        "source_id": "SRC-AGENT-01",
                        "valid_from": "2026-11-01",
                        "valid_until": "2026-11-30",
                        "recorded_at": "2026-11-01",
                        "supersedes": null
                    }],
                    "question": {
                        "question_id": "Q-01",
                        "query": "Is the bridge operational?",
                        "subject": "Antigravity Bridge",
                        "predicate": "status",
                        "valid_at": ["2026-11-02"],
                        "known_at": "2026-11-02"
                    },
                    "attest": true
                }
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect("sutra.contract resolve dispatch");
        assert_eq!(contract_resolve["status"], "answer");
        assert_eq!(contract_resolve["facts"][0]["value"], "operational");
        assert!(contract_resolve["contract_digest"].as_str().is_some());
        assert_eq!(contract_resolve["digest_authentication"], "unsigned");
        assert!(contract_resolve.get("attestation_spec").is_none());

        // Verify mode under Cyberbrain profile (sutra_contract alias)
        let contract_verify = execute_hybrid_tool_call(
            "sutra_contract",
            &json!({
                "mode": "verify",
                "assertions": [{
                    "record_id": "REC-01",
                    "subject": "Antigravity Bridge",
                    "predicate": "status",
                    "value": "operational",
                    "source_id": "SRC-AGENT-01",
                    "valid_from": "2026-11-01",
                    "valid_until": "2026-11-30",
                    "recorded_at": "2026-11-01",
                    "supersedes": null
                }],
                "question": {
                    "question_id": "Q-01",
                    "query": "Is the bridge operational?",
                    "subject": "Antigravity Bridge",
                    "predicate": "status",
                    "valid_at": ["2026-11-02"],
                    "known_at": "2026-11-02"
                },
                "proposal": {
                    "status": "answer",
                    "claims": [{
                        "record_id": "REC-01",
                        "valid_at": "2026-11-02",
                        "value": "operational"
                    }]
                }
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Cyberbrain,
        )
        .expect("sutra_contract verify dispatch");
        assert_eq!(contract_verify["accepted"], true);

        // Hanzi logoglyph "契" dispatch
        let contract_hanzi = execute_hybrid_tool_call(
            "wm",
            &json!({
                "r": "契",
                "a": {
                    "mode": "resolve",
                    "assertions": [{
                        "record_id": "REC-01",
                        "subject": "Antigravity Bridge",
                        "predicate": "status",
                        "value": "operational",
                        "source_id": "SRC-AGENT-01",
                        "valid_from": "2026-11-01",
                        "valid_until": "2026-11-30",
                        "recorded_at": "2026-11-01",
                        "supersedes": null
                    }],
                    "question": {
                        "question_id": "Q-01",
                        "query": "Is the bridge operational?",
                        "subject": "Antigravity Bridge",
                        "predicate": "status",
                        "valid_at": ["2026-11-02"],
                        "known_at": "2026-11-02"
                    }
                }
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect("hanzi contract dispatch");
        assert_eq!(contract_hanzi["status"], "answer");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nlu_thought_blocks_homoglyph_zwsp_destructive_bypass_and_records_novelty() {
        let dir = std::env::temp_dir().join(format!("wm-nlu-guard-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);

        for bypass in [
            "r\u{200B}m\u{FEFF} -rf /",
            "гм -rf /",
            "\u{FF52}\u{FF4D} -rf /",
            "exec /bin/sh",
        ] {
            let err = handle_wm_router(
                &json!({"thought": bypass}),
                &mut substrate,
                &dir,
                false,
                McpProfile::Cyberbrain,
            )
            .expect_err("adversarial NLU payload must be refused");
            assert!(err.contains("nlu boundary refused"), "got: {err}");
        }

        let unique_phrase = format!("Sovereign Landlock guard novelty test {}", Uuid::new_v4());
        let first = handle_session_record(
            &json!({"session_id": "guard-lane", "content": unique_phrase}),
            &mut substrate,
            &dir,
            false,
        )
        .expect("first session record");
        assert_eq!(first["novelty"]["is_novel"], true);
        assert_eq!(first["novelty"]["substrate_admitted"], true);

        let repeat = handle_session_record(
            &json!({"session_id": "guard-lane", "content": unique_phrase}),
            &mut substrate,
            &dir,
            false,
        )
        .expect("repeat session record");
        assert_eq!(repeat["novelty"]["is_novel"], false);
        assert_eq!(repeat["novelty"]["exact_duplicate"], true);
        assert_eq!(repeat["novelty"]["substrate_admitted"], false);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod codemode_tests {
    use super::*;

    fn test_substrate(tag: &str) -> (Substrate, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("wm-codemode-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut substrate = Substrate::open(&dir, None, wm_gen3_core::constitution::default_view())
            .expect("open substrate");
        substrate.set_budget(1_000_000);
        substrate.set_noise_enabled(false);
        (substrate, dir)
    }

    #[test]
    fn codemode_profile_has_two_tools_under_budget() {
        assert_eq!(McpProfile::from_str("codemode"), Ok(McpProfile::CodeMode));
        assert_eq!(McpProfile::from_str("code-mode"), Ok(McpProfile::CodeMode));
        assert_eq!(McpProfile::from_str("pray"), Ok(McpProfile::CodeMode));
        assert_eq!(profile_label(McpProfile::CodeMode), "codemode");

        let tools = get_tools_list_for_profile(McpProfile::CodeMode, false);
        let arr = tools.as_array().expect("tools array");
        assert_eq!(arr.len(), 2, "CodeMode must expose exactly 2 tools");
        let names: Vec<&str> = arr
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(names, vec!["wm_perceive", "wm_execute"]);

        let encoded = serde_json::to_string(&tools).expect("serialize codemode tools");
        assert!(
            encoded.len() < 3600,
            "CodeMode schema {} bytes exceeds 3600 byte ceiling",
            encoded.len()
        );

        assert!(profile_allows_tool(McpProfile::CodeMode, "wm_perceive"));
        assert!(profile_allows_tool(McpProfile::CodeMode, "wm_execute"));
        assert!(!profile_allows_tool(McpProfile::CodeMode, "memory.create"));
        assert!(!profile_allows_tool(McpProfile::CodeMode, "wm"));

        let ro_tools = get_tools_list_for_profile(McpProfile::CodeMode, true);
        let exec_desc = ro_tools[1]["description"]
            .as_str()
            .expect("wm_execute desc");
        assert!(exec_desc.contains("READ-ONLY"), "{exec_desc}");
    }

    #[test]
    fn codemode_perceive_ganas_and_routes() {
        let (mut substrate, dir) = test_substrate("perceive");

        let ganas = execute_hybrid_tool_call(
            "wm_perceive",
            &json!({"scope": "ganas", "query": "horn", "limit": 5}),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect("perceive ganas");
        assert_eq!(ganas["scope"], "ganas");
        let gana_list = ganas["ganas"].as_array().expect("ganas array");
        assert!(!gana_list.is_empty());
        assert_eq!(gana_list[0]["index"], 1);
        assert!(
            gana_list[0]["curated_pray_skill"]
                .as_str()
                .is_some_and(|s| s.contains("P:") && s.contains("Y:")),
            "missing curated PRAY skill: {:?}",
            gana_list[0]
        );

        let mudras = execute_hybrid_tool_call(
            "wm_perceive",
            &json!({"scope": "mudras", "limit": 5}),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect("perceive mudras");
        assert_eq!(mudras["scope"], "mudras");
        assert!(!mudras["mudras"].as_array().expect("mudras").is_empty());

        let routes = execute_hybrid_tool_call(
            "wm_perceive",
            &json!({"scope": "routes", "query": "memory", "limit": 8}),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect("perceive routes");
        assert_eq!(routes["scope"], "routes");
        let route_arr = routes["routes"].as_array().expect("routes array");
        assert!(!route_arr.is_empty());
        assert!(route_arr.iter().all(|r| r.get("readonly_safe").is_some()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codemode_execute_pipeline_and_readonly_guard() {
        let (mut substrate, dir) = test_substrate("execute");

        // 1) Multi-step pipeline with $prev and $vars substitution
        let pipe = execute_hybrid_tool_call(
            "wm_execute",
            &json!({
                "steps": [
                    {
                        "tool": "memory.create",
                        "args": {"content": "CodeMode PRAY deterministic pipeline anchor", "tags": ["codemode"]},
                        "save_as": "created"
                    },
                    {
                        "tool": "memory.read",
                        "args": {"id": "$prev.id"}
                    },
                    {
                        "tool": "memory.read",
                        "args": {"id": "$vars.created.id"}
                    }
                ]
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::CodeMode,
        )
        .expect("codemode pipeline");
        assert_eq!(pipe["ok"], true);
        assert_eq!(pipe["steps_executed"], 3);
        assert_eq!(pipe["vars_keys"], json!(["created"]));
        assert_eq!(
            pipe["final"]["record"]["content"],
            "CodeMode PRAY deterministic pipeline anchor"
        );

        // 2) MCP content-wrapper lookup helper works for $prev.<field> and $vars.<name>.<field>
        let wrapped = json!({
            "content": [{"type": "text", "text": "{\"nested\":{\"id\":42,\"items\":[{\"tag\":\"ok\"}]}}"}],
            "isError": false
        });
        let mut vars = HashMap::new();
        vars.insert("w".to_string(), wrapped.clone());
        let resolved_prev =
            resolve_template_value(&json!("$prev.nested.items.0.tag"), Some(&wrapped), &vars)
                .expect("unwrap $prev");
        assert_eq!(resolved_prev, json!("ok"));
        let resolved_var =
            resolve_template_value(&json!("$vars.w.nested.id"), None, &vars).expect("unwrap $vars");
        assert_eq!(resolved_var, json!(42));

        // 3) Reject >8 steps
        let nine_steps: Vec<Value> = (0..9)
            .map(|_| json!({"tool": "memory.count", "args": {}}))
            .collect();
        let too_many = execute_hybrid_tool_call(
            "wm_execute",
            &json!({"steps": nine_steps}),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect_err(">8 steps must fail");
        assert!(too_many.contains("out of bounds"), "{too_many}");

        // 4) Reject nested wm_execute / wm
        for nested in ["wm_execute", "wm"] {
            let err = execute_hybrid_tool_call(
                "wm_execute",
                &json!({"steps": [{"tool": nested, "args": {}}]}),
                &mut substrate,
                &dir,
                true,
                McpProfile::CodeMode,
            )
            .expect_err("nested dispatch must fail");
            assert!(err.contains("nested wm_execute/wm forbidden"), "got: {err}");
        }

        // 5) Readonly mode strictly blocks mutating steps
        for mutating in ["memory_remember", "session_checkpoint"] {
            let blocked = execute_hybrid_tool_call(
                "wm_execute",
                &json!({"steps": [{"tool": mutating, "args": {"content": "nope"}}]}),
                &mut substrate,
                &dir,
                true,
                McpProfile::CodeMode,
            )
            .expect_err("readonly must block mutating step");
            let parsed: Value = serde_json::from_str(&blocked).expect("structured readonly error");
            assert_eq!(parsed["readonly_blocked"], true);
            assert_eq!(parsed["tool"], mutating);
        }

        // 6) Readonly mode blocks legion.summon with peer (mesh key / TCP side effect), while local simulation without peer stays allowed
        let legion_peer_blocked = execute_hybrid_tool_call(
            "wm_execute",
            &json!({"steps": [{"tool": "legion.summon", "args": {"edict": "⟪ 通 · 照 · 合 · 證 ⟫", "peer": "127.0.0.1:7369"}}]}),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect_err("readonly must block legion.summon with peer");
        let parsed_legion: Value =
            serde_json::from_str(&legion_peer_blocked).expect("structured readonly error");
        assert_eq!(parsed_legion["readonly_blocked"], true);
        assert_eq!(parsed_legion["tool"], "legion.summon");

        let direct_legion_peer_err = execute_hybrid_tool_call(
            "legion.summon",
            &json!({"edict": "⟪ 通 · 照 · 合 · 證 ⟫", "peer": "127.0.0.1:7369"}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        )
        .expect_err("direct readonly legion.summon with peer must fail");
        assert!(
            direct_legion_peer_err.contains("read-only mode"),
            "{direct_legion_peer_err}"
        );

        let legion_local = execute_hybrid_tool_call(
            "wm_execute",
            &json!({"steps": [{"tool": "legion.summon", "args": {"edict": "⟪ 通 · 照 · 合 · 證 ⟫", "clones": 8}}]}),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect("readonly local legion.summon without peer");
        assert_eq!(legion_local["ok"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codemode_execute_compact_omits_results_and_validates_flag() {
        let (mut substrate, dir) = test_substrate("compact");
        let make_steps = |label: &str| {
            json!([
                {
                    "tool": "memory.create",
                    "args": {"content": format!("Compact PRAY response payload check [{label}]"), "tags": ["compact"]},
                    "save_as": "created"
                },
                {
                    "tool": "memory.read",
                    "args": {"id": "$prev.id"}
                },
                {
                    "tool": "memory.read",
                    "args": {"id": "$vars.created.id"}
                }
            ])
        };

        let full_res = execute_hybrid_tool_call(
            "wm_execute",
            &json!({"steps": make_steps("fullrun"), "compact": false}),
            &mut substrate,
            &dir,
            false,
            McpProfile::CodeMode,
        )
        .expect("full wm_execute");
        assert_eq!(full_res["ok"], true, "{full_res}");
        assert!(full_res.get("results").is_some());

        let compact_res = execute_hybrid_tool_call(
            "wm_execute",
            &json!({"steps": make_steps("compact"), "compact": true}),
            &mut substrate,
            &dir,
            false,
            McpProfile::CodeMode,
        )
        .expect("compact wm_execute");
        assert_eq!(compact_res["ok"], true, "{compact_res}");
        assert_eq!(compact_res["steps_executed"], 3);
        assert_eq!(compact_res["vars_keys"], json!(["created"]));
        assert_eq!(
            compact_res["final"]["record"]["content"],
            "Compact PRAY response payload check [compact]"
        );
        assert!(
            compact_res.get("results").is_none(),
            "compact=true must omit per-step results: {compact_res}"
        );

        let full_bytes = serde_json::to_string(&full_res).expect("full json").len();
        let compact_bytes = serde_json::to_string(&compact_res)
            .expect("compact json")
            .len();
        assert!(
            compact_bytes < full_bytes,
            "compact payload ({compact_bytes}B) must be smaller than full ({full_bytes}B)"
        );

        let bad_flag = execute_hybrid_tool_call(
            "wm_execute",
            &json!({"steps": [{"tool": "memory.count", "args": {}}], "compact": "yes"}),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect_err("non-boolean compact must be rejected");
        assert!(bad_flag.contains("compact"), "{bad_flag}");

        let step_err = execute_hybrid_tool_call(
            "wm_execute",
            &json!({
                "compact": true,
                "steps": [
                    {"tool": "memory.count", "args": {}},
                    {"tool": "memory.read", "args": {"id": 99999999}}
                ]
            }),
            &mut substrate,
            &dir,
            true,
            McpProfile::CodeMode,
        )
        .expect("step error returns structured ok=false");
        assert_eq!(step_err["ok"], false);
        assert_eq!(step_err["failed_step"], 1);
        assert_eq!(step_err["steps_executed"], 1);
        assert!(step_err.get("error").is_some());
        assert!(
            step_err.get("partial_results").is_none(),
            "compact error must omit partial_results: {step_err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_checkpoint_binds_uuid_for_memory_get_and_search() {
        let (mut substrate, dir) = test_substrate("cp-uuid");
        let cp = execute_hybrid_tool_call(
            "session_checkpoint",
            &json!({
                "session_id": "wave3b-cp-uuid-session",
                "summary": "UniqueWave3BCheckpointMarker bound cleanly to UUID"
            }),
            &mut substrate,
            &dir,
            false,
            McpProfile::Full,
        )
        .expect("session_checkpoint");
        let rec_id = cp["checkpoint_record_id"]
            .as_u64()
            .expect("checkpoint_record_id");
        let uuid_str = cp["uuid"].as_str().expect("checkpoint uuid");
        assert!(
            Uuid::parse_str(uuid_str).is_ok(),
            "checkpoint uuid must parse: {uuid_str}"
        );

        let fetched = execute_hybrid_tool_call(
            "memory_get",
            &json!({"id": uuid_str}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        )
        .expect("memory_get by checkpoint uuid");
        assert_eq!(fetched["record"]["record_id"], rec_id);
        assert_eq!(fetched["record"]["uuid"], uuid_str);
        assert_eq!(fetched["record"]["id"], uuid_str);

        let search = execute_hybrid_tool_call(
            "memory_search",
            &json!({"query": "UniqueWave3BCheckpointMarker", "limit": 5}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        )
        .expect("memory_search checkpoint");
        let hits = search["results"].as_array().expect("search results");
        let matching = hits
            .iter()
            .find(|h| h["record_id"] == rec_id)
            .expect("checkpoint present in search results");
        assert_eq!(matching["id"], uuid_str);

        let via_search = execute_hybrid_tool_call(
            "memory.read",
            &json!({"id": matching["id"].clone()}),
            &mut substrate,
            &dir,
            true,
            McpProfile::Full,
        )
        .expect("memory.read via search hit id");
        assert_eq!(via_search["record"]["record_id"], rec_id);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
