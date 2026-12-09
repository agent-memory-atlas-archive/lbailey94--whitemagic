//! Branch-switch stale-memory supersession policy (#191).
//!
//! Prevents stale branch/commit memories from silently serving as top-1 after a
//! git branch or commit switch:
//! - Extracts `branch` and `commit` metadata from JSON payloads or `branch=` / `commit=` tokens.
//! - Evaluates hits against the active [`BranchContext`].
//! - Promotes active live-branch successors via `superseded_by_record_id` / revision chains.
//! - Demotes stale hits with no live successor and signals `needs_reforage = true`.
//! - Provides atomic [`BranchSupersessionRequest`] types for [`crate::ops::Substrate::supersede_branch_record`].

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::ops::{Hit, RevisionEntry};
use crate::temporal::TemporalAssertionResult;

/// Active git branch and commit context for branch-aware recall and foraging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchContext {
    pub branch: String,
    pub commit: String,
}

impl BranchContext {
    #[must_use]
    pub fn new(branch: impl Into<String>, commit: impl Into<String>) -> Self {
        Self {
            branch: branch.into(),
            commit: commit.into(),
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.branch.trim().is_empty() && self.commit.trim().is_empty()
    }

    /// Evaluate a record's content against this active branch context.
    #[must_use]
    pub fn evaluate_content(&self, content: &str) -> BranchSupersessionStatus {
        let tag = extract_branch_tag(content);
        self.evaluate_tag(&tag)
    }

    /// Evaluate an extracted [`BranchTag`] against this active branch context.
    #[must_use]
    pub fn evaluate_tag(&self, tag: &BranchTag) -> BranchSupersessionStatus {
        if tag.branch.is_none() && tag.commit.is_none() {
            return BranchSupersessionStatus::Unscoped;
        }
        let branch_mismatch = match (&tag.branch, self.branch.trim()) {
            (Some(rec_b), act_b) if !act_b.is_empty() => rec_b != act_b,
            _ => false,
        };
        let commit_mismatch = match (&tag.commit, self.commit.trim()) {
            (Some(rec_c), act_c) if !act_c.is_empty() => !commits_match(rec_c, act_c),
            _ => false,
        };
        if branch_mismatch || commit_mismatch {
            BranchSupersessionStatus::StaleMismatch {
                recorded_branch: tag.branch.clone(),
                recorded_commit: tag.commit.clone(),
            }
        } else {
            BranchSupersessionStatus::Current
        }
    }
}

/// Extracted branch and commit tags from a memory record's content.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchTag {
    pub branch: Option<String>,
    pub commit: Option<String>,
}

/// Classification of a memory record relative to the active [`BranchContext`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BranchSupersessionStatus {
    Current,
    StaleMismatch {
        recorded_branch: Option<String>,
        recorded_commit: Option<String>,
    },
    Unscoped,
}

/// Policy outcome for branch-aware recall / foraging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BranchForagingAction {
    ServeCurrent,
    PromoteSuccessor {
        stale_record_ids: Vec<u64>,
        promoted_record_ids: Vec<u64>,
    },
    ReforageRequired {
        stale_record_ids: Vec<u64>,
        reason: String,
    },
}

/// Structured result from [`crate::ops::Substrate::recall_with_branch`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchRecallResult {
    pub branch_context: BranchContext,
    pub hits: Vec<Hit>,
    pub action: BranchForagingAction,
    pub needs_reforage: bool,
    pub stale_record_ids: Vec<u64>,
    pub promoted_record_ids: Vec<u64>,
}

/// Request to atomically record a new live-branch memory, revision link, and temporal assertion.
#[derive(Debug, Clone)]
pub struct BranchSupersessionRequest {
    pub prior_record_id: u64,
    pub new_content: String,
    pub new_source: Option<String>,
    pub reason: String,
    pub branch_context: BranchContext,
    pub namespace: String,
    pub subject: String,
    pub predicate: String,
    pub source_id: String,
    pub value: String,
    pub valid_from_rfc3339: Option<String>,
    pub prior_assertion_id: Option<u64>,
    pub operation_id: Option<String>,
}

/// Outcome returned by [`crate::ops::Substrate::supersede_branch_record`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchSupersessionOutcome {
    pub prior_record_id: u64,
    pub new_record_id: u64,
    pub revision: RevisionEntry,
    pub temporal_assertion: TemporalAssertionResult,
}

/// Output of [`evaluate_branch_hits`].
#[derive(Debug, Clone)]
pub struct BranchPolicyEvaluation {
    pub hits: Vec<Hit>,
    pub action: BranchForagingAction,
    pub needs_reforage: bool,
    pub stale_record_ids: Vec<u64>,
    pub promoted_record_ids: Vec<u64>,
}

fn commits_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let a_hex = a.len() >= 7 && a.bytes().all(|c| c.is_ascii_hexdigit());
    let b_hex = b.len() >= 7 && b.bytes().all(|c| c.is_ascii_hexdigit());
    if a_hex && b_hex {
        let a_low = a.to_ascii_lowercase();
        let b_low = b.to_ascii_lowercase();
        return a_low.starts_with(&b_low) || b_low.starts_with(&a_low);
    }
    false
}

/// Extract `"branch"` / `"commit"` from JSON payloads or `branch=` / `commit=` key-value tokens.
#[must_use]
pub fn extract_branch_tag(content: &str) -> BranchTag {
    let mut tag = BranchTag::default();

    // 1. Try parsing full content as JSON first (common for structured assertions/records).
    let trimmed = content.trim();
    if trimmed.starts_with('{')
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        extract_from_json_value(&val, &mut tag);
    }

    // 2. Scan embedded JSON `"branch": "..."` / `"commit": "..."` pairs if still missing.
    if tag.branch.is_none() {
        tag.branch = extract_json_string_field(content, "branch");
    }
    if tag.commit.is_none() {
        tag.commit = extract_json_string_field(content, "commit");
    }

    // 3. Scan `branch=<token>` / `commit=<token>` key-value tokens if still missing.
    if tag.branch.is_none() {
        tag.branch = extract_kv_token(content, "branch");
    }
    if tag.commit.is_none() {
        tag.commit = extract_kv_token(content, "commit");
    }

    tag
}

fn extract_from_json_value(val: &serde_json::Value, tag: &mut BranchTag) {
    match val {
        serde_json::Value::Object(map) => {
            if tag.branch.is_none()
                && let Some(b) = map.get("branch").and_then(serde_json::Value::as_str)
            {
                let b = b.trim();
                if !b.is_empty() {
                    tag.branch = Some(b.to_string());
                }
            }
            if tag.commit.is_none()
                && let Some(c) = map.get("commit").and_then(serde_json::Value::as_str)
            {
                let c = c.trim();
                if !c.is_empty() {
                    tag.commit = Some(c.to_string());
                }
            }
            if tag.branch.is_none() || tag.commit.is_none() {
                for v in map.values() {
                    extract_from_json_value(v, tag);
                    if tag.branch.is_some() && tag.commit.is_some() {
                        break;
                    }
                }
            }
        }
        serde_json::Value::Array(items) => {
            for v in items {
                extract_from_json_value(v, tag);
                if tag.branch.is_some() && tag.commit.is_some() {
                    break;
                }
            }
        }
        _ => {}
    }
}

fn extract_json_string_field(content: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut rest = content;
    while let Some(idx) = rest.find(&needle) {
        let after_key = &rest[idx + needle.len()..];
        let trimmed = after_key.trim_start();
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let after_colon = after_colon.trim_start();
            if let Some(after_quote) = after_colon.strip_prefix('"')
                && let Some(end_quote) = find_unescaped_quote(after_quote)
            {
                let raw = &after_quote[..end_quote];
                let val = raw.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
        rest = &rest[idx + needle.len()..];
    }
    None
}

fn find_unescaped_quote(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn extract_kv_token(content: &str, key: &str) -> Option<String> {
    let pattern = format!("{key}=");
    let bytes = content.as_bytes();
    let mut offset = 0usize;
    while let Some(rel_idx) = content[offset..].find(&pattern) {
        let abs_idx = offset + rel_idx;
        let boundary_ok = if abs_idx == 0 {
            true
        } else {
            let prev = bytes[abs_idx - 1];
            !prev.is_ascii_alphanumeric() && prev != b'_' && prev != b'-'
        };
        if boundary_ok {
            let val_start = abs_idx + pattern.len();
            let val_slice = &content[val_start..];
            let token = if let Some(quoted) = val_slice.strip_prefix('"') {
                quoted
                    .find('"')
                    .map(|end| &quoted[..end])
                    .unwrap_or("")
                    .trim()
            } else if let Some(quoted) = val_slice.strip_prefix('\'') {
                quoted
                    .find('\'')
                    .map(|end| &quoted[..end])
                    .unwrap_or("")
                    .trim()
            } else {
                let end = val_slice
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '}' | '"' | '\'')
                    })
                    .unwrap_or(val_slice.len());
                val_slice[..end].trim()
            };
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
        offset = abs_idx + pattern.len();
    }
    None
}

/// Evaluate candidate hits against `ctx`, promoting live-branch successors and
/// demoting stale branch/commit traps when `!include_historical`.
pub fn evaluate_branch_hits<F>(
    ctx: &BranchContext,
    hits: Vec<Hit>,
    limit: usize,
    mut resolve_live_successor: F,
) -> BranchPolicyEvaluation
where
    F: FnMut(u64) -> Option<Hit>,
{
    if ctx.is_empty() {
        return BranchPolicyEvaluation {
            hits,
            action: BranchForagingAction::ServeCurrent,
            needs_reforage: false,
            stale_record_ids: Vec::new(),
            promoted_record_ids: Vec::new(),
        };
    }

    let mut current_hits: Vec<Hit> = Vec::new();
    let mut unscoped_hits: Vec<Hit> = Vec::new();
    let mut demoted_stale_hits: Vec<Hit> = Vec::new();
    let mut seen_ids: HashSet<u64> = HashSet::new();
    let mut stale_record_ids: Vec<u64> = Vec::new();
    let mut stale_without_successor: Vec<u64> = Vec::new();
    let mut promoted_record_ids: Vec<u64> = Vec::new();
    let mut promoted_candidates: Vec<(f32, Hit)> = Vec::new();

    // Index any hits already present by ID so we can preserve original score if promoted.
    let existing_scores: HashMap<u64, f32> = hits.iter().map(|h| (h.id, h.score)).collect();

    for hit in hits {
        match ctx.evaluate_content(&hit.content) {
            BranchSupersessionStatus::Current => {
                if seen_ids.insert(hit.id) {
                    current_hits.push(hit);
                }
            }
            BranchSupersessionStatus::Unscoped => {
                if seen_ids.insert(hit.id) {
                    unscoped_hits.push(hit);
                }
            }
            BranchSupersessionStatus::StaleMismatch { .. } => {
                stale_record_ids.push(hit.id);
                if let Some(mut succ) = resolve_live_successor(hit.id) {
                    let succ_status = ctx.evaluate_content(&succ.content);
                    if !matches!(succ_status, BranchSupersessionStatus::StaleMismatch { .. }) {
                        // Promote live successor above stale hits; preserve/elevate score.
                        let boosted_score = existing_scores
                            .get(&succ.id)
                            .copied()
                            .unwrap_or(hit.score)
                            .max(hit.score);
                        succ.score = boosted_score;
                        promoted_record_ids.push(succ.id);
                        promoted_candidates.push((boosted_score, succ));
                        // Filter the superseded stale hit when its live successor is promoted.
                        continue;
                    }
                }
                stale_without_successor.push(hit.id);
                let mut demoted = hit;
                demoted.score *= 0.25;
                if seen_ids.insert(demoted.id) {
                    demoted_stale_hits.push(demoted);
                }
            }
        }
    }

    // Merge promoted successors into current_hits (deduplicating against already-seen current hits).
    for (_score, succ) in promoted_candidates {
        if matches!(
            ctx.evaluate_content(&succ.content),
            BranchSupersessionStatus::Current
        ) {
            if let Some(existing) = current_hits.iter_mut().find(|h| h.id == succ.id) {
                if succ.score > existing.score {
                    existing.score = succ.score;
                }
            } else if seen_ids.insert(succ.id) {
                current_hits.push(succ);
            }
        } else if let Some(existing) = unscoped_hits.iter_mut().find(|h| h.id == succ.id) {
            if succ.score > existing.score {
                existing.score = succ.score;
            }
        } else if seen_ids.insert(succ.id) {
            unscoped_hits.push(succ);
        }
    }

    current_hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.id.cmp(&a.id))
    });
    unscoped_hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.id.cmp(&a.id))
    });
    demoted_stale_hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.id.cmp(&a.id))
    });

    let has_current = !current_hits.is_empty();
    let mut final_hits =
        Vec::with_capacity(current_hits.len() + unscoped_hits.len() + demoted_stale_hits.len());
    final_hits.extend(current_hits);
    final_hits.extend(unscoped_hits);
    final_hits.extend(demoted_stale_hits);

    let effective_limit = if limit == 0 { 10 } else { limit };
    final_hits.truncate(effective_limit);
    for (idx, h) in final_hits.iter_mut().enumerate() {
        h.rank = idx + 1;
    }

    let needs_reforage = if final_hits.is_empty() {
        true
    } else {
        !stale_without_successor.is_empty() && !has_current
    };

    let action = if needs_reforage {
        let reason = if stale_without_successor.is_empty() {
            "no_branch_matching_evidence".to_string()
        } else {
            "branch_or_commit_mismatch_without_live_successor".to_string()
        };
        BranchForagingAction::ReforageRequired {
            stale_record_ids: stale_without_successor,
            reason,
        }
    } else if !promoted_record_ids.is_empty() {
        BranchForagingAction::PromoteSuccessor {
            stale_record_ids: stale_record_ids.clone(),
            promoted_record_ids: promoted_record_ids.clone(),
        }
    } else {
        BranchForagingAction::ServeCurrent
    };

    BranchPolicyEvaluation {
        hits: final_hits,
        action,
        needs_reforage,
        stale_record_ids,
        promoted_record_ids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constitution::default_view;
    use crate::evidence::RatifiedChannel;
    use crate::ops::{RecallQuery, RememberItem, Substrate};
    use crate::temporal::{TemporalAssertionRequest, TemporalBound, TemporalMode, TemporalQuery};

    struct TempStoreDir(std::path::PathBuf);

    impl TempStoreDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "wm_branch_sup_{}_{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&p).expect("create temp store dir");
            Self(p)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempStoreDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open_test_substrate() -> (TempStoreDir, Substrate) {
        let dir = TempStoreDir::new();
        let journal = dir.path().join("journal.jsonl");
        let mut s =
            Substrate::open(dir.path(), Some(&journal), default_view()).expect("open substrate");
        s.set_intake_authority(RatifiedChannel::stub("core-unit-tests"));
        (dir, s)
    }

    #[test]
    fn extract_branch_tag_handles_json_and_kv_tokens() {
        let json_rec = r#"{"branch":"feat/wave2","commit":"a1b2c3d4e5f6","api":"v2"}"#;
        assert_eq!(
            extract_branch_tag(json_rec),
            BranchTag {
                branch: Some("feat/wave2".into()),
                commit: Some("a1b2c3d4e5f6".into()),
            }
        );

        let kv_rec = "scenario=auth branch=main commit=11223344 spec=legacy";
        assert_eq!(
            extract_branch_tag(kv_rec),
            BranchTag {
                branch: Some("main".into()),
                commit: Some("11223344".into()),
            }
        );

        assert_eq!(
            extract_branch_tag("plain fact without branch metadata"),
            BranchTag::default()
        );
    }

    #[test]
    fn same_branch_hit_stays_top_1() {
        let (_dir, mut s) = open_test_substrate();
        let ids = s.remember_batch(&[RememberItem {
            content: "auth_service contract branch=feat/v2 commit=deadbeef1234 token_ttl=900"
                .to_string(),
            source: "corpus:repo:auth".to_string(),
            kind: crate::ops::ImportKind::Reported,
        }]);
        let current_id = ids[0].as_ref().copied().expect("insert current");

        let ctx = BranchContext::new("feat/v2", "deadbeef1234");
        let q = RecallQuery {
            query: "auth_service contract token_ttl".to_string(),
            limit: 5,
            ..RecallQuery::default()
        };
        let res = s.recall_with_branch(&q, &ctx).expect("recall_with_branch");
        assert!(!res.needs_reforage);
        assert_eq!(res.action, BranchForagingAction::ServeCurrent);
        assert_eq!(res.hits[0].id, current_id);

        s.set_branch_context(ctx);
        let bundle = s.recall_evidence(&q).expect("recall_evidence");
        assert!(!bundle.needs_reforage);
        assert_eq!(bundle.hits[0].id, current_id);
    }

    #[test]
    fn branch_switch_mismatch_demotes_stale_hit_and_signals_reforage() {
        let (_dir, mut s) = open_test_substrate();
        let ids = s.remember_batch(&[RememberItem {
            content:
                r#"{"branch":"main","commit":"11111111","symbol":"billing_charge","sig":"v1"}"#
                    .to_string(),
            source: "corpus:repo:billing".to_string(),
            kind: crate::ops::ImportKind::Reported,
        }]);
        let stale_id = ids[0].as_ref().copied().expect("insert stale");

        let new_ctx = BranchContext::new("feat/billing-v2", "22222222");
        let q = RecallQuery {
            query: "billing_charge".to_string(),
            limit: 5,
            ..RecallQuery::default()
        };

        let res = s
            .recall_with_branch(&q, &new_ctx)
            .expect("recall_with_branch");
        assert!(res.needs_reforage);
        assert_eq!(res.stale_record_ids, vec![stale_id]);
        assert!(matches!(
            res.action,
            BranchForagingAction::ReforageRequired { .. }
        ));

        let bundle = s
            .recall_evidence_with_branch(&q, &new_ctx)
            .expect("recall_evidence_with_branch");
        assert!(bundle.needs_reforage);
        assert!(bundle.abstention_recommended);
        assert_eq!(
            bundle.disposition,
            crate::ops::EvidenceDisposition::StaleOnly
        );

        let journal_text =
            std::fs::read_to_string(s.journal_path().expect("journal path")).expect("read journal");
        assert!(journal_text.contains("\"needs_reforage\":true"));
    }

    #[test]
    fn supersede_branch_record_promotes_live_successor_and_historical_still_works() {
        let (_dir, mut s) = open_test_substrate();
        let authority = RatifiedChannel::stub("core-unit-tests");
        let ids = s.remember_batch(&[RememberItem {
            content: "endpoint_router branch=main commit=aaaa1111 path=/v1/orders".to_string(),
            source: "corpus:repo:router".to_string(),
            kind: crate::ops::ImportKind::Reported,
        }]);
        let old_id = ids[0].as_ref().copied().expect("insert old");

        let a1 = s
            .assert_temporal(
                &authority,
                TemporalAssertionRequest {
                    operation_id: "op-branch-1".into(),
                    record_id: old_id,
                    namespace: "repo".into(),
                    subject: "endpoint_router".into(),
                    predicate: "route".into(),
                    source_id: "git:main".into(),
                    value: r#"{"branch":"main","commit":"aaaa1111","path":"/v1/orders"}"#.into(),
                    valid_from: TemporalBound::Instant {
                        at: "2026-12-08T10:00:00Z".into(),
                    },
                    valid_until: TemporalBound::Unbounded,
                    supersedes: None,
                },
            )
            .expect("initial temporal assertion");

        let feat_ctx = BranchContext::new("feat/orders-v2", "bbbb2222");
        let outcome = s
            .supersede_branch_record(
                &authority,
                BranchSupersessionRequest {
                    prior_record_id: old_id,
                    new_content:
                        "endpoint_router branch=feat/orders-v2 commit=bbbb2222 path=/v2/orders"
                            .to_string(),
                    new_source: Some("corpus:repo:router".to_string()),
                    reason: "branch_switch:main->feat/orders-v2".to_string(),
                    branch_context: feat_ctx.clone(),
                    namespace: "repo".to_string(),
                    subject: "endpoint_router".to_string(),
                    predicate: "route".to_string(),
                    source_id: "git:main".to_string(),
                    value: r#"{"branch":"feat/orders-v2","commit":"bbbb2222","path":"/v2/orders"}"#
                        .to_string(),
                    valid_from_rfc3339: Some("2026-12-08T11:00:00Z".to_string()),
                    prior_assertion_id: Some(a1.assertion_id),
                    operation_id: Some("op-branch-2".to_string()),
                },
            )
            .expect("supersede_branch_record");

        assert_ne!(outcome.new_record_id, old_id);
        assert_eq!(outcome.revision.record_id, old_id);
        assert_eq!(outcome.revision.new_record_id, outcome.new_record_id);

        s.set_branch_context(feat_ctx.clone());
        let q = RecallQuery {
            query: "endpoint_router".to_string(),
            limit: 5,
            ..RecallQuery::default()
        };

        let hits = s.recall(&q).expect("recall");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].id, outcome.new_record_id);
        assert!(!hits.iter().any(|h| h.id == old_id));

        let bundle = s.recall_evidence(&q).expect("recall_evidence");
        assert!(!bundle.needs_reforage);
        assert_eq!(bundle.hits[0].id, outcome.new_record_id);
        assert!(!bundle.hits.iter().any(|h| h.id == old_id));

        // Temporal query current returns the v2 assertion.
        let tq = s
            .query_temporal(TemporalQuery {
                mode: TemporalMode::Current,
                namespace: "repo".into(),
                subject: "endpoint_router".into(),
                predicate: Some("route".into()),
                valid_at: None,
                known_at: None,
            })
            .expect("temporal query");
        assert_eq!(tq.groups[0].evidence[0].record_id, outcome.new_record_id);

        // include_historical=true still returns historical records.
        let hist_q = RecallQuery {
            query: "endpoint_router".to_string(),
            limit: 10,
            include_historical: true,
            ..RecallQuery::default()
        };
        let hist_hits = s.recall(&hist_q).expect("historical recall");
        assert!(hist_hits.iter().any(|h| h.id == old_id));
        assert!(hist_hits.iter().any(|h| h.id == outcome.new_record_id));
    }
}
