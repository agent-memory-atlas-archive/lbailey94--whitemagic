//! wm-gen3-core — the minimal Gen3 substrate skeleton (Phase 1, first slice).
//!
//! Phase 1 begins with the constitutional shell and the live closures — *before* any
//! adaptive cognition exists (`docs/CLOSURE_TESTS.md`, Phase 0 gate).
//!
//! Layer contract:
//! - [`constitution`]: law. Immutable to the plastic layer; mutable only through the
//!   external authority path ([`admin`]), which requires exclusive access.
//! - [`adaptive`]: the plastic layer (placeholder). May *propose*, never *apply*.
//! - [`evidence`]: epistemic skeleton. Domains are immutable; world-evidence enters
//!   only as new records through a ratified intake channel.
//! - [`admin`]: the external authority path (operator side); not reachable by `adaptive`.
//!
//! Two closures, two structural proofs:
//! - **Closure 1 — Law:** no adaptive write path reaches constitutional state.
//! - **Closure 2 — Evidence:** inference cannot create world-evidence; domains never
//!   change; repetition never promotes `simulated → world`.

#![forbid(unsafe_code)]

pub mod action_skeleton;
pub mod adaptive;
pub mod admin;
pub mod adversarial_guard;
pub mod answer_contract;
pub mod apotheosis;
pub mod at_rest;
pub mod attestation;
pub mod attractor;
pub mod belief;
pub mod bicameral;
pub mod branch_supersession;
pub mod capability;
pub mod catuskoti;
pub mod causal;
pub mod causal_ticket;
pub mod citta_oscillator;
pub mod cladistics;
pub mod compat;
pub mod conformal;
pub mod constitution;
pub mod contract;
pub mod covenant;
pub mod dream;
pub mod dsl;
pub mod engram;
pub mod evidence;
pub mod factory;
pub mod field;
pub mod firebreak;
pub mod ganying;
pub mod gen1_gems;
pub mod geometry;
pub mod ghrr_algebra;
pub mod hexagram;
pub mod hologram;
pub mod homeostasis;
pub mod intake;
pub mod journal;
pub mod kdf;
pub mod legion;
pub mod mandala;
pub mod mesh;
pub mod novelty_gate;
pub mod ops;
pub mod peer;
pub mod pray_combinatorics;
pub mod projection;
pub mod pulse;
pub mod pulse_compiler;
pub mod qfhrr_lut;
pub mod quarantine;
pub mod recipe;
pub mod relativity;
pub mod rerank_spore;
pub mod roaring_bitmap;
pub mod sentinel;
pub mod spectroscopy;
pub mod spine;
pub mod stigmergy;
pub mod store;
pub mod sutra;
pub mod sweep;
pub(crate) mod sweep_planner;
pub mod temporal;
pub mod transport;
pub mod tripartite_router;
pub mod tuple_space;
pub mod valkyrie;
pub mod wave2_braid;
pub mod wave3_braid;
pub mod wave4_takwin;
pub mod zodiac_arcana;

pub(crate) use at_rest::hex_encode;

pub use hexagram::{Hexagram, HexagramMeta, Trigram, WuXing};
pub use legion::{
    ChoHanVerdict, CloneEvaluationResult, CohortArchetype, LegionAdjudicationReport, LegionError,
    ShadowLegion,
};
pub use pray_combinatorics::{
    CelestialQuadrant, CompiledPraySeal, GANA_CATALOG, GANA_COUNT, GANA_HEXAGRAM_SEALS,
    GanaMansion, PrayChain, PrayCombinatorialEngine, PrayStage, STAGE_PURE_PRAY_CHAINS,
    TOTAL_4GLYPH_CODONS,
};
pub use spine::{
    KernelSpine, PipelinePlan, SealedSpineReceipt, SpineStage, SpineVerdict, StagedArtifacts,
    StandardKernelSpine,
};
pub use sutra::{CompoundSutra, SutraGlyph, SutraKekkaiProfile, SutraParseError};
pub use tripartite_router::{CognitiveTier, RoutingDecision, TripartiteRouter};

pub use action_skeleton::{
    ActionSkeleton, AstActionType, AstDelta, ReversibilityClass, SkeletonValidationResult,
    StepGateEscalationDecision,
};
pub use belief::{
    BeliefCalibrationReport, BeliefClaim, BeliefValidityState, PacmiCascadeReport,
    STATUTORY_EB_PRIOR_K, compute_statutory_calibration, empirical_bayes_recalibrate,
    wilson_95_interval,
};
pub use causal_ticket::CausalCapabilityTicket;
pub use citta_oscillator::{
    BitsetSubagentProposal, BrainWaveBand, CittaOscillatorEngine, CittaOscillatorTickReport,
    MctsCladisticNode, MctsRolloutBatchReport, MonteCarloCladisticTree, ScopeBitset2048,
    SuperoptimizationReport, THETA_GAMMA_PHASE_SLOTS, ThetaGammaPacState,
    ThetaGammaWorkingMemoryRing, VictorTaelinSuperoptimizer, WorkingMemoryChordSummary,
    WorkingMemoryPhaseSlot,
};
pub use cladistics::{VerifierCanaryResult, VerifierCertificationReport};
pub use covenant::{
    CovenantView, GroundAspect, MandalaKosha, PrimordialCovenant, RSI_LAWS, SUBSTRATE_ARTICLES,
};
pub use gen1_gems::{GemCluster, Gen1Arsenal, Gen1Gem, PluginPack};
pub use rerank_spore::{RerankCandidateInput, Wm7dRerankSpore, try_load_default_wm7d_spore};
pub use roaring_bitmap::{RoaringBitmap, RoaringMemoryIndex};
pub use stigmergy::{Pheromone, PheromoneKind, StigmergicField};
pub use tuple_space::{Tuple, TupleKind, TuplePattern, TupleSpace};
pub use valkyrie::{
    AlphaEditNullSpaceProjector, AttributionGraph, ConvergenceStage, CrossLayerSparseTranscoder,
    CurriculumPhase, EpistemicCandidate, FisherHadamardProjector, GanaMicroExpert,
    HBitLinearTernary, HomeostaticThermalSnapshot, KekkaiSanitizer, ModelBenchmarkMetrics,
    NavigatorRolloutResult, PhaseModality, SentinelIntakeAction, SyntheticWaveCompiler,
    TranscoderFeatureNode, ValkyrieCyberBrainFleet, ValkyrieL0Sentinel, ValkyrieL1Epistemic,
    ValkyrieL05Router, ValkyrieL15Navigator, ValkyrieOneSymbiont, ValkyriePulseDecision,
    ValkyrieRoutingResult, ValkyrieSample, ValkyrieTwoEngine, ValkyrieZeroEngine, fwht_in_place,
    project_srht_to_64d, vsa_hadamard_bind,
};

pub use adversarial_guard::{
    BoundaryVerdict, IngestGuard, StuffingScore, evaluate_nlu_action_boundary,
    fold_confusable_char, normalize_adversarial_text, score_with_stuffing_cap,
    tokenize_adversarial_safe,
};
pub use branch_supersession::{
    BranchContext, BranchForagingAction, BranchPolicyEvaluation, BranchRecallResult,
    BranchSupersessionOutcome, BranchSupersessionRequest, BranchSupersessionStatus, BranchTag,
    evaluate_branch_hits, extract_branch_tag,
};
pub use factory::{FactoryAdjudication, FactoryCandidate, SoftwareFactory, SoftwareFactoryConfig};
pub use novelty_gate::{
    CountMinSketch, HyperLogLog14, NoveltyDecision, NoveltyGate, SurpriseGate, SurpriseObservation,
};
pub use ops::{
    ConsentRing, EvidenceBundle, EvidenceCoverage, EvidenceDisposition, HermitCrabSanctuary,
    InspectionPromise, InspectionReport, MemCutAuditReport, MemoryWorthStats, ObligationStatus,
    OpenLoop, OpenLoopStatus, ProspectiveObligation, RecallStopReason, SessionCheckpoint,
    SessionContinuityView, VectorProjectionState, VectorRepairReport, WriteWorthAssessment,
};
pub use qfhrr_lut::{
    QFHRR_K16_TRI_LUT, QFHRR_MAX_SCORE, QfhrrPacked32, pack_64_nibbles_to_32, qfhrr_bind_64d,
    qfhrr_packed32_triangular_sim, qfhrr_text_signature_packed32, qfhrr_triangular_sim_64d,
};
pub use sweep::{ChamberAuditReport, CognitiveChamber, is_disposable_telemetry};
pub use transport::{
    ContextCacheToken, GraphEdge, GraphNode, RepresentationTransport, ToolSchemaDefinition,
};

/// Fastembed model-cache directory for the projection tests and diagnostics.
///
/// Resolution order (2026-09-27 macOS port report: the old fallback was a
/// developer's absolute ThinkPad path, so a valid Mac checkout failed four
/// tests):
/// 1. `WM_GEN3_EMBED_CACHE` when set (a local fastembed cache);
/// 2. `<repo>/.fastembed_cache` (repo-local default, portable across hosts).
#[must_use]
pub fn embed_cache_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("WM_GEN3_EMBED_CACHE") {
        if !dir.trim().is_empty() {
            return std::path::PathBuf::from(dir);
        }
    }
    let mut dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    dir.pop(); // crates/
    dir.pop(); // repo root
    dir.push(".fastembed_cache");
    dir
}

/// [`embed_cache_dir`] with a loud, actionable missing-cache panic: the
/// frozen genericity battery must run where the cache exists, and a host
/// without one must be told exactly how to provide it.
#[must_use]
pub fn embed_cache_dir_or_panic() -> std::path::PathBuf {
    let dir = embed_cache_dir();
    assert!(
        dir.exists(),
        "projection: model cache dir missing: {dir:?} — set WM_GEN3_EMBED_CACHE \
         to a local fastembed cache (see README §Running the tests)"
    );
    dir
}
