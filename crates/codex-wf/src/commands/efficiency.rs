//! Local, private-safe efficiency inspection, reproducible A/B experiments and opt-in history.
use crate::commands::digest;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};
use wf_core::{AgentEvent, AgentOutcome, AgentSpec, FailureKind, RunEvent, TokenUsage};
use wf_store::{JournalEntry, RunDir};

const MAX_EXPERIMENT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_HISTORY_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ENTRIES: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageView {
    pub input: u64,
    pub cached_input: u64,
    pub cache_write_input: u64,
    pub output: u64,
    pub reasoning_output: u64,
    pub uncached_input: u64,
    pub effective_total: u64,
    pub gross_total: u64,
}

impl From<TokenUsage> for UsageView {
    fn from(usage: TokenUsage) -> Self {
        Self {
            input: usage.input,
            cached_input: usage.cached_input,
            cache_write_input: usage.cache_write_input,
            output: usage.output,
            reasoning_output: usage.reasoning_output,
            uncached_input: usage.uncached_input(),
            effective_total: usage.effective_total(),
            gross_total: usage.gross_total(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentStat {
    pub name: String,
    pub bytes: u64,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentSummary {
    pub name: String,
    pub occurrences: u64,
    pub total_bytes: u64,
    pub unique_bytes: u64,
    pub duplicate_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DigestOverlap {
    pub digest: String,
    pub bytes: u64,
    pub occurrences: u64,
    pub duplicate_bytes: u64,
    pub components: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub known_tokens: u64,
    pub unknown_tokens: u64,
    pub gross_tokens: u64,
    pub effective_tokens: u64,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub missing_usage_agents: u64,
    pub usage_complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // Independent private-safe per-agent flags are part of the JSON contract.
pub struct AgentInspection {
    pub id: String,
    pub requested_model: Option<String>,
    pub requested_effort: Option<String>,
    pub confirmed_model: Option<String>,
    pub confirmed_effort: Option<String>,
    pub confirmation_observed: bool,
    pub outcome: String,
    pub failure_kind: Option<String>,
    pub reused: bool,
    pub components: Vec<ComponentStat>,
    pub usage: UsageView,
    pub usage_known: bool,
    pub unclassified_tokens: u64,
    pub usage_missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorReport {
    pub run_id: String,
    pub content_included: bool,
    pub agents: Vec<AgentInspection>,
    pub components: Vec<ComponentSummary>,
    pub digest_overlaps: Vec<DigestOverlap>,
    pub usage: UsageSummary,
}

#[derive(Debug, Default, Clone)]
struct AgentState {
    requested_model: Option<String>,
    requested_effort: Option<String>,
    confirmed_model: Option<String>,
    confirmed_effort: Option<String>,
    confirmation_observed: bool,
    outcome: String,
    failure_kind: Option<String>,
    reused: bool,
    components: Vec<ComponentStat>,
    usage: TokenUsage,
    usage_known: bool,
    unclassified_tokens: u64,
}

fn byte_len(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

fn component_stat(name: &str, bytes: &[u8]) -> ComponentStat {
    ComponentStat {
        name: name.to_owned(),
        bytes: byte_len(bytes),
        digest: digest(bytes),
    }
}

fn component_stats(spec: &AgentSpec) -> Result<Vec<ComponentStat>, String> {
    let mut components = vec![component_stat("prompt", spec.prompt.as_bytes())];
    if let Some(resolved) = &spec.resolved_type {
        components.push(component_stat(
            "instructions",
            resolved.instructions.as_bytes(),
        ));
    }
    if let Some(schema) = &spec.schema {
        let bytes = serde_json::to_vec(schema)
            .map_err(|error| format!("cannot measure agent schema: {error}"))?;
        components.push(component_stat("schema", &bytes));
    }
    Ok(components)
}

fn failure_class(kind: FailureKind) -> &'static str {
    if matches!(kind, FailureKind::Generic) {
        "generic"
    } else if matches!(kind, FailureKind::Budget) {
        "budget"
    } else if matches!(kind, FailureKind::RateLimit { .. }) {
        "rate_limit"
    } else if matches!(kind, FailureKind::QuotaExhausted) {
        "quota_exhausted"
    } else if matches!(kind, FailureKind::SandboxDenied) {
        "sandbox_denied"
    } else if matches!(kind, FailureKind::Timeout) {
        "timeout"
    } else if matches!(kind, FailureKind::SchemaInvalid) {
        "schema_invalid"
    } else {
        "other"
    }
}

fn apply_agent_started(
    state: &mut BTreeMap<String, AgentState>,
    id: &str,
    spec: &AgentSpec,
) -> Result<(), String> {
    let agent = state.entry(id.to_owned()).or_default();
    agent.requested_model.clone_from(&spec.model);
    agent.requested_effort.clone_from(&spec.effort);
    agent.confirmed_model = None;
    agent.confirmed_effort = None;
    agent.confirmation_observed = false;
    agent.outcome = "started".into();
    agent.failure_kind = None;
    agent.reused = false;
    agent.components = component_stats(spec)?;
    Ok(())
}

fn apply_outcome(agent: &mut AgentState, outcome: &AgentOutcome) {
    match outcome {
        AgentOutcome::Completed { .. } => {
            agent.outcome = "completed".into();
            agent.failure_kind = None;
        }
        AgentOutcome::Failed { kind, .. } => {
            agent.outcome = "failed".into();
            agent.failure_kind = Some(failure_class(*kind).into());
        }
        AgentOutcome::Stopped => {
            agent.outcome = "stopped".into();
            agent.failure_kind = None;
        }
    }
}

fn apply_agent_update(agent: &mut AgentState, event: &AgentEvent) {
    match event {
        AgentEvent::Configured { overrides } => {
            if overrides.model.is_some() {
                agent.requested_model.clone_from(&overrides.model);
            }
            if overrides.effort.is_some() {
                agent.requested_effort.clone_from(&overrides.effort);
            }
        }
        AgentEvent::Started {
            effective_model,
            effective_effort,
            ..
        } => {
            agent.confirmed_model.clone_from(effective_model);
            agent.confirmed_effort.clone_from(effective_effort);
            agent.confirmation_observed = true;
        }
        AgentEvent::Tokens { usage } => {
            agent.usage.accumulate(*usage);
            agent.usage_known = true;
            agent.unclassified_tokens = 0;
        }
        _ => {}
    }
}

fn collect_event_state(events: &[RunEvent]) -> Result<BTreeMap<String, AgentState>, String> {
    let mut state: BTreeMap<String, AgentState> = BTreeMap::new();
    for event in events {
        match event {
            RunEvent::AgentStarted { id, spec, .. } => {
                apply_agent_started(&mut state, id, spec)?;
            }
            RunEvent::AgentUpdate { id, event } => {
                let agent = state.entry(id.clone()).or_default();
                apply_agent_update(agent, event);
            }
            RunEvent::AgentFinished { id, outcome } => {
                let agent = state.entry(id.clone()).or_default();
                apply_outcome(agent, outcome);
            }
            RunEvent::AgentReused { id, .. } => {
                let agent = state.entry(id.clone()).or_default();
                agent.reused = true;
                agent.outcome = "reused".into();
                agent.usage_known = true;
            }
            _ => {}
        }
    }
    Ok(state)
}

fn read_journal_optional(dir: &RunDir) -> Result<Vec<JournalEntry>, String> {
    let path = dir.journal_path();
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !wf_core::is_symlink_metadata(&metadata) => {
            wf_store::read_journal(&path).map_err(|error| error.to_string())
        }
        Ok(_) => Err("run journal is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(error) => Err(error.to_string()),
    }
}

fn fill_journal_usage(
    dir: &RunDir,
    state: &mut BTreeMap<String, AgentState>,
) -> Result<(), String> {
    for entry in read_journal_optional(dir)? {
        let JournalEntry::AgentFinished {
            agent_id,
            tokens,
            usage,
            ..
        } = entry
        else {
            continue;
        };
        let Some(agent) = state.get_mut(&agent_id) else {
            continue;
        };
        if agent.reused || agent.usage_known {
            continue;
        }
        if let Some(usage) = usage {
            agent.usage = usage;
            agent.usage_known = true;
            agent.unclassified_tokens = 0;
        } else if tokens > 0 && agent.unclassified_tokens == 0 {
            agent.unclassified_tokens = tokens;
        }
    }
    Ok(())
}

fn inspection_from_state(id: String, agent: AgentState) -> AgentInspection {
    let usage_missing = !agent.reused && !agent.usage_known && agent.unclassified_tokens == 0;
    AgentInspection {
        id,
        requested_model: agent.requested_model,
        requested_effort: agent.requested_effort,
        confirmed_model: agent.confirmed_model,
        confirmed_effort: agent.confirmed_effort,
        confirmation_observed: agent.confirmation_observed,
        outcome: agent.outcome,
        failure_kind: agent.failure_kind,
        reused: agent.reused,
        components: agent.components,
        usage: UsageView::from(agent.usage),
        usage_known: agent.usage_known,
        unclassified_tokens: agent.unclassified_tokens,
        usage_missing,
    }
}

struct ComponentAccum {
    occurrences: u64,
    total_bytes: u64,
    unique: BTreeMap<String, u64>,
}

struct DigestAccum {
    bytes: u64,
    occurrences: u64,
    components: BTreeSet<String>,
}

fn component_rollups(agents: &[AgentInspection]) -> (Vec<ComponentSummary>, Vec<DigestOverlap>) {
    let mut by_component: BTreeMap<String, ComponentAccum> = BTreeMap::new();
    let mut by_digest: BTreeMap<String, DigestAccum> = BTreeMap::new();
    for agent in agents {
        for component in &agent.components {
            let summary = by_component
                .entry(component.name.clone())
                .or_insert_with(|| ComponentAccum {
                    occurrences: 0,
                    total_bytes: 0,
                    unique: BTreeMap::new(),
                });
            summary.occurrences = summary.occurrences.saturating_add(1);
            summary.total_bytes = summary.total_bytes.saturating_add(component.bytes);
            summary
                .unique
                .entry(component.digest.clone())
                .or_insert(component.bytes);
            let overlap = by_digest
                .entry(component.digest.clone())
                .or_insert_with(|| DigestAccum {
                    bytes: component.bytes,
                    occurrences: 0,
                    components: BTreeSet::new(),
                });
            overlap.occurrences = overlap.occurrences.saturating_add(1);
            overlap.components.insert(component.name.clone());
        }
    }
    let components = by_component
        .into_iter()
        .map(|(name, summary)| {
            let unique_bytes = summary
                .unique
                .values()
                .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes));
            ComponentSummary {
                name,
                occurrences: summary.occurrences,
                total_bytes: summary.total_bytes,
                unique_bytes,
                duplicate_bytes: summary.total_bytes.saturating_sub(unique_bytes),
            }
        })
        .collect();
    let overlaps = by_digest
        .into_iter()
        .filter(|(_, overlap)| overlap.occurrences > 1)
        .map(|(digest, overlap)| DigestOverlap {
            digest,
            bytes: overlap.bytes,
            occurrences: overlap.occurrences,
            duplicate_bytes: overlap
                .bytes
                .saturating_mul(overlap.occurrences.saturating_sub(1)),
            components: overlap.components.into_iter().collect(),
        })
        .collect();
    (components, overlaps)
}

fn usage_summary(agents: &[AgentInspection]) -> UsageSummary {
    let mut totals = TokenUsage::default();
    let mut unknown_tokens = 0_u64;
    let mut missing = 0_u64;
    for agent in agents {
        if agent.usage_known {
            let view = &agent.usage;
            let usage = TokenUsage {
                input: view.input,
                cached_input: view.cached_input,
                cache_write_input: view.cache_write_input,
                output: view.output,
                reasoning_output: view.reasoning_output,
            };
            totals.accumulate(usage);
        } else if agent.unclassified_tokens > 0 {
            unknown_tokens = unknown_tokens.saturating_add(agent.unclassified_tokens);
        } else if agent.usage_missing {
            missing = missing.saturating_add(1);
        }
    }
    UsageSummary {
        known_tokens: totals.gross_total(),
        unknown_tokens,
        gross_tokens: totals.gross_total(),
        effective_tokens: totals.effective_total(),
        input_tokens: totals.input,
        cached_input_tokens: totals.cached_input,
        cache_write_input_tokens: totals.cache_write_input,
        output_tokens: totals.output,
        reasoning_output_tokens: totals.reasoning_output,
        missing_usage_agents: missing,
        usage_complete: unknown_tokens == 0 && missing == 0,
    }
}

/// Inspect durable local events and journal usage without exposing raw content.
///
/// # Errors
/// Reports corrupt event/journal data or unreadable run directories.
pub fn inspect_run(dir: &RunDir) -> Result<InspectorReport, String> {
    let events = wf_store::read_events(dir).map_err(|error| error.to_string())?;
    let mut state = collect_event_state(&events)?;
    fill_journal_usage(dir, &mut state)?;
    let agents: Vec<AgentInspection> = state
        .into_iter()
        .map(|(id, agent)| inspection_from_state(id, agent))
        .collect();
    let (components, digest_overlaps) = component_rollups(&agents);
    let usage = usage_summary(&agents);
    Ok(InspectorReport {
        run_id: crate::commands::run_id(dir)?,
        content_included: false,
        agents,
        components,
        digest_overlaps,
        usage,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentMode {
    Simulation,
    Observed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentInput {
    pub mode: ExperimentMode,
    #[serde(default)]
    pub role: Option<String>,
    pub base: PolicyArm,
    pub candidate: PolicyArm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyArm {
    pub policy: String,
    pub fixtures: Vec<FixtureObservation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FixtureObservation {
    pub fixture: String,
    pub snapshot: String,
    #[serde(default)]
    pub quality: Option<f64>,
    #[serde(default)]
    pub errors: u32,
    pub latency_ms: u64,
    #[serde(default)]
    pub usage: TokenUsage,
    #[serde(default)]
    pub unknown_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArmReport {
    pub policy: String,
    pub fixture_count: u64,
    pub quality_count: u64,
    pub quality_mean: Option<f64>,
    pub total_errors: u64,
    pub fixtures_with_errors: u64,
    pub latency_p50_ms: u64,
    pub latency_p95_ms: u64,
    pub known_tokens: u64,
    pub unknown_tokens: u64,
    pub gross_tokens: u64,
    pub effective_tokens: u64,
    pub usage: UsageView,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureMetrics {
    pub quality: Option<f64>,
    pub errors: u64,
    pub latency_ms: u64,
    pub effective_tokens: u64,
    pub gross_tokens: u64,
    pub unknown_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairReport {
    pub fixture: String,
    pub snapshot: String,
    pub base: FixtureMetrics,
    pub candidate: FixtureMetrics,
    pub quality_delta: Option<f64>,
    pub errors_delta: i64,
    pub latency_delta_ms: i64,
    pub effective_savings: i64,
    pub gross_savings: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonReport {
    pub quality_delta: Option<f64>,
    pub errors_delta: i64,
    pub fixtures_with_errors_delta: i64,
    pub latency_p50_delta_ms: i64,
    pub latency_p95_delta_ms: i64,
    pub effective_savings: i64,
    pub gross_savings: i64,
    pub known_savings: i64,
    pub unknown_tokens_delta: i64,
    pub negative_savings: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentReport {
    pub mode: ExperimentMode,
    pub simulation: bool,
    pub observed: bool,
    pub role: Option<String>,
    pub input_digest: String,
    pub fixture_count: u64,
    pub paired_count: u64,
    pub base_policy: String,
    pub candidate_policy: String,
    pub base: ArmReport,
    pub candidate: ArmReport,
    pub comparison: ComparisonReport,
    pub pairs: Vec<PairReport>,
}

fn validate_text(kind: &str, value: &str, max: usize) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{kind} must be nonempty and contain at most {max} bytes without control characters"
        ));
    }
    Ok(())
}

fn validate_arm(arm: &PolicyArm, label: &str) -> Result<(), String> {
    validate_text(&format!("{label} policy"), &arm.policy, 128)?;
    let mut ids = BTreeSet::new();
    for fixture in &arm.fixtures {
        validate_text("fixture id", &fixture.fixture, 256)?;
        validate_text("fixture snapshot", &fixture.snapshot, 256)?;
        if fixture.quality.is_some_and(|quality| !quality.is_finite()) {
            return Err(format!(
                "fixture {} quality must be finite",
                fixture.fixture
            ));
        }
        if !ids.insert(fixture.fixture.as_str()) {
            return Err(format!("duplicate fixture id: {}", fixture.fixture));
        }
    }
    Ok(())
}

fn normalize_input(input: &ExperimentInput) -> Result<ExperimentInput, String> {
    if let Some(role) = &input.role {
        validate_text("role", role, 128)?;
    }
    validate_arm(&input.base, "base")?;
    validate_arm(&input.candidate, "candidate")?;
    if input.base.fixtures.is_empty() {
        return Err("experiment requires at least one fixture".into());
    }
    let mut normalized = input.clone();
    normalized
        .base
        .fixtures
        .sort_by(|left, right| left.fixture.cmp(&right.fixture));
    normalized
        .candidate
        .fixtures
        .sort_by(|left, right| left.fixture.cmp(&right.fixture));
    let base_ids: BTreeSet<&str> = normalized
        .base
        .fixtures
        .iter()
        .map(|fixture| fixture.fixture.as_str())
        .collect();
    let candidate_ids: BTreeSet<&str> = normalized
        .candidate
        .fixtures
        .iter()
        .map(|fixture| fixture.fixture.as_str())
        .collect();
    if base_ids != candidate_ids {
        return Err("base and candidate must cover the same fixture set".into());
    }
    for (base, candidate) in normalized
        .base
        .fixtures
        .iter()
        .zip(&normalized.candidate.fixtures)
    {
        if base.fixture != candidate.fixture || base.snapshot != candidate.snapshot {
            return Err(format!(
                "base and candidate must use the same snapshot for fixture {}",
                base.fixture
            ));
        }
    }
    Ok(normalized)
}

fn percentile_nearest_rank(values: &[u64], percent: usize) -> u64 {
    if values.is_empty() {
        return 0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let len = sorted.len();
    let rank = (len.saturating_mul(percent).div_ceil(100)).max(1);
    sorted[rank.saturating_sub(1).min(len.saturating_sub(1))]
}

fn summarize_arm(policy: &str, fixtures: &[FixtureObservation]) -> Result<ArmReport, String> {
    let mut usage = TokenUsage::default();
    let mut quality_sum = 0.0_f64;
    let mut quality_count = 0_u64;
    let mut total_errors = 0_u64;
    let mut fixtures_with_errors = 0_u64;
    let mut unknown_tokens = 0_u64;
    let mut latencies = Vec::with_capacity(fixtures.len());
    for fixture in fixtures {
        usage.accumulate(fixture.usage);
        latencies.push(fixture.latency_ms);
        total_errors = total_errors.saturating_add(u64::from(fixture.errors));
        if fixture.errors > 0 {
            fixtures_with_errors = fixtures_with_errors.saturating_add(1);
        }
        unknown_tokens = unknown_tokens.saturating_add(fixture.unknown_tokens);
        if let Some(quality) = fixture.quality {
            quality_sum += quality;
            quality_count = quality_count.saturating_add(1);
        }
    }
    let quality_mean = if quality_count == 0 {
        None
    } else {
        let count = u32::try_from(quality_count)
            .map_err(|_| "experiment contains too many quality samples".to_owned())?;
        let mean = quality_sum / f64::from(count);
        if !mean.is_finite() {
            return Err("quality mean is not finite".into());
        }
        Some(mean)
    };
    let fixture_count = u64::try_from(fixtures.len()).unwrap_or(u64::MAX);
    Ok(ArmReport {
        policy: policy.to_owned(),
        fixture_count,
        quality_count,
        quality_mean,
        total_errors,
        fixtures_with_errors,
        latency_p50_ms: percentile_nearest_rank(&latencies, 50),
        latency_p95_ms: percentile_nearest_rank(&latencies, 95),
        known_tokens: usage.gross_total(),
        unknown_tokens,
        gross_tokens: usage.gross_total(),
        effective_tokens: usage.effective_total(),
        usage: UsageView::from(usage),
    })
}

fn fixture_metrics(fixture: &FixtureObservation) -> FixtureMetrics {
    FixtureMetrics {
        quality: fixture.quality,
        errors: u64::from(fixture.errors),
        latency_ms: fixture.latency_ms,
        effective_tokens: fixture.usage.effective_total(),
        gross_tokens: fixture.usage.gross_total(),
        unknown_tokens: fixture.unknown_tokens,
    }
}

fn signed_delta(lhs: u64, rhs: u64) -> i64 {
    if lhs >= rhs {
        i64::try_from(lhs - rhs).unwrap_or(i64::MAX)
    } else {
        -i64::try_from(rhs - lhs).unwrap_or(i64::MAX)
    }
}

fn quality_delta(base: Option<f64>, candidate: Option<f64>) -> Option<f64> {
    base.zip(candidate)
        .map(|(base, candidate)| candidate - base)
}

fn build_pair(base: &FixtureObservation, candidate: &FixtureObservation) -> PairReport {
    let base_metrics = fixture_metrics(base);
    let candidate_metrics = fixture_metrics(candidate);
    PairReport {
        fixture: base.fixture.clone(),
        snapshot: base.snapshot.clone(),
        quality_delta: quality_delta(base.quality, candidate.quality),
        errors_delta: signed_delta(candidate_metrics.errors, base_metrics.errors),
        latency_delta_ms: signed_delta(candidate_metrics.latency_ms, base_metrics.latency_ms),
        effective_savings: signed_delta(
            base_metrics.effective_tokens,
            candidate_metrics.effective_tokens,
        ),
        gross_savings: signed_delta(base_metrics.gross_tokens, candidate_metrics.gross_tokens),
        base: base_metrics,
        candidate: candidate_metrics,
    }
}

fn build_comparison(base: &ArmReport, candidate: &ArmReport) -> ComparisonReport {
    let effective_savings = signed_delta(base.effective_tokens, candidate.effective_tokens);
    let gross_savings = signed_delta(base.gross_tokens, candidate.gross_tokens);
    ComparisonReport {
        quality_delta: quality_delta(base.quality_mean, candidate.quality_mean),
        errors_delta: signed_delta(candidate.total_errors, base.total_errors),
        fixtures_with_errors_delta: signed_delta(
            candidate.fixtures_with_errors,
            base.fixtures_with_errors,
        ),
        latency_p50_delta_ms: signed_delta(candidate.latency_p50_ms, base.latency_p50_ms),
        latency_p95_delta_ms: signed_delta(candidate.latency_p95_ms, base.latency_p95_ms),
        effective_savings,
        gross_savings,
        known_savings: signed_delta(base.known_tokens, candidate.known_tokens),
        unknown_tokens_delta: signed_delta(candidate.unknown_tokens, base.unknown_tokens),
        negative_savings: effective_savings < 0 || gross_savings < 0,
    }
}

/// Compare base and candidate policies over the same sorted fixture snapshots.
///
/// # Errors
/// Rejects mismatched, duplicate or incomplete fixture pairs and invalid values.
pub fn compare_experiments(input: &ExperimentInput) -> Result<ExperimentReport, String> {
    let normalized = normalize_input(input)?;
    let encoded = serde_json::to_vec(&normalized).map_err(|error| error.to_string())?;
    let input_digest = digest(&encoded);
    let base = summarize_arm(&normalized.base.policy, &normalized.base.fixtures)?;
    let candidate = summarize_arm(&normalized.candidate.policy, &normalized.candidate.fixtures)?;
    let pairs = normalized
        .base
        .fixtures
        .iter()
        .zip(&normalized.candidate.fixtures)
        .map(|(base, candidate)| build_pair(base, candidate))
        .collect();
    let comparison = build_comparison(&base, &candidate);
    let simulation = normalized.mode == ExperimentMode::Simulation;
    Ok(ExperimentReport {
        mode: normalized.mode,
        simulation,
        observed: !simulation,
        role: normalized.role,
        input_digest,
        fixture_count: base.fixture_count,
        paired_count: base.fixture_count,
        base_policy: normalized.base.policy,
        candidate_policy: normalized.candidate.policy,
        base,
        candidate,
        comparison,
        pairs,
    })
}

fn read_experiment_input(path: &Path) -> Result<ExperimentInput, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return Err("experiment input must be a regular file".into());
    }
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_EXPERIMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_EXPERIMENT_BYTES {
        return Err("experiment input exceeds 4 MiB".into());
    }
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

/// Load an experiment fixture file and return its reproducible report.
///
/// # Errors
/// Reports linked, oversized, malformed or invalid fixture inputs.
pub fn evaluate_experiment_file(path: &Path) -> Result<ExperimentReport, String> {
    compare_experiments(&read_experiment_input(path)?)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub mode: ExperimentMode,
    pub role: Option<String>,
    pub base_policy: String,
    pub candidate_policy: String,
    pub fixture_count: u64,
    pub base_quality: Option<f64>,
    pub candidate_quality: Option<f64>,
    pub base_errors: u64,
    pub candidate_errors: u64,
    pub base_latency_p50_ms: u64,
    pub candidate_latency_p50_ms: u64,
    pub base_latency_p95_ms: u64,
    pub candidate_latency_p95_ms: u64,
    pub base_effective_tokens: u64,
    pub candidate_effective_tokens: u64,
    pub base_unknown_tokens: u64,
    pub candidate_unknown_tokens: u64,
    pub effective_savings: i64,
    pub gross_savings: i64,
    pub negative_savings: bool,
    pub input_digest: String,
}

fn history_path(root: &Path) -> PathBuf {
    root.join("efficiency").join("history.jsonl")
}

fn history_entry_from_report(report: &ExperimentReport) -> HistoryEntry {
    HistoryEntry {
        mode: report.mode,
        role: report.role.clone(),
        base_policy: report.base_policy.clone(),
        candidate_policy: report.candidate_policy.clone(),
        fixture_count: report.fixture_count,
        base_quality: report.base.quality_mean,
        candidate_quality: report.candidate.quality_mean,
        base_errors: report.base.total_errors,
        candidate_errors: report.candidate.total_errors,
        base_latency_p50_ms: report.base.latency_p50_ms,
        candidate_latency_p50_ms: report.candidate.latency_p50_ms,
        base_latency_p95_ms: report.base.latency_p95_ms,
        candidate_latency_p95_ms: report.candidate.latency_p95_ms,
        base_effective_tokens: report.base.effective_tokens,
        candidate_effective_tokens: report.candidate.effective_tokens,
        base_unknown_tokens: report.base.unknown_tokens,
        candidate_unknown_tokens: report.candidate.unknown_tokens,
        effective_savings: report.comparison.effective_savings,
        gross_savings: report.comparison.gross_savings,
        negative_savings: report.comparison.negative_savings,
        input_digest: report.input_digest.clone(),
    }
}

/// Explicitly opt in to local history and append aggregate experiment metrics.
///
/// # Errors
/// Refuses missing opt-in, linked paths, oversized history and filesystem failures.
pub fn record_history(
    root: &Path,
    report: &ExperimentReport,
    opt_in: bool,
) -> Result<HistoryEntry, String> {
    if !opt_in {
        return Err("recording efficiency history requires explicit opt-in (--opt-in)".into());
    }
    let entry = history_entry_from_report(report);
    let directory = root.join("efficiency");
    wf_store::refuse_links(root).map_err(|error| error.to_string())?;
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    wf_store::refuse_links(&directory).map_err(|error| error.to_string())?;
    let path = history_path(root);
    wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
                return Err("history path is not a regular file".into());
            }
            if metadata.len() > MAX_HISTORY_BYTES {
                return Err("efficiency history exceeds 2 MiB; delete it explicitly".into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(|error| error.to_string())?;
    let mut bytes = serde_json::to_vec(&entry).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(entry)
}

/// Read all explicit opt-in local history entries.
///
/// # Errors
/// Refuses linked or oversized files and reports corrupt history lines.
pub fn read_history(root: &Path) -> Result<Vec<HistoryEntry>, String> {
    let path = history_path(root);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return Err("history path is not a regular file".into());
    }
    if metadata.len() > MAX_HISTORY_BYTES {
        return Err("efficiency history exceeds 2 MiB; delete it explicitly".into());
    }
    wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for (index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let entry: HistoryEntry = serde_json::from_slice(line).map_err(|error| {
            format!(
                "invalid efficiency history at line {}: {error}",
                index.saturating_add(1)
            )
        })?;
        entries.push(entry);
    }
    if u64::try_from(entries.len()).unwrap_or(u64::MAX) > MAX_ENTRIES {
        return Err("efficiency history exceeds 10000 entries; delete it explicitly".into());
    }
    Ok(entries)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryListReport {
    pub entries: Vec<HistoryEntry>,
    pub count: u64,
}

/// List local opt-in history with an explicit count.
///
/// # Errors
/// Reports corrupt or inaccessible history storage.
pub fn list_history(root: &Path) -> Result<HistoryListReport, String> {
    let entries = read_history(root)?;
    let count = u64::try_from(entries.len()).unwrap_or(u64::MAX);
    Ok(HistoryListReport { entries, count })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDeleteReport {
    pub removed_entries: u64,
    pub history_exists: bool,
}

/// Delete all local efficiency history explicitly requested by the user.
///
/// # Errors
/// Refuses linked paths and reports filesystem failures.
pub fn delete_history(root: &Path) -> Result<HistoryDeleteReport, String> {
    let path = history_path(root);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HistoryDeleteReport {
                removed_entries: 0,
                history_exists: false,
            });
        }
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return Err("history path is not a regular file".into());
    }
    wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    let removed = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .count();
    fs::remove_file(&path).map_err(|error| error.to_string())?;
    Ok(HistoryDeleteReport {
        removed_entries: u64::try_from(removed).unwrap_or(u64::MAX),
        history_exists: false,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub role: Option<String>,
    pub policy: String,
    pub samples: u64,
    pub fixture_count: u64,
    pub total_errors: u64,
    pub quality_mean: Option<f64>,
    pub latency_p50_mean_ms: u64,
    pub latency_p95_mean_ms: u64,
    pub effective_tokens_per_fixture: u64,
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRecommendationReport {
    pub source: String,
    pub preferences_changed: bool,
    pub entries_considered: u64,
    pub simulation_entries_excluded: u64,
    pub recommendations: Vec<Recommendation>,
}

struct PolicyAccum {
    samples: u64,
    fixture_count: u64,
    total_errors: u64,
    quality_sum: f64,
    quality_samples: u64,
    latency_p50_sum: u64,
    latency_p95_sum: u64,
    effective_tokens_sum: u64,
}

#[derive(Clone, Copy)]
struct ArmSample {
    fixture_count: u64,
    errors: u64,
    quality: Option<f64>,
    latency_p50_ms: u64,
    latency_p95_ms: u64,
    effective_tokens: u64,
}

impl PolicyAccum {
    fn add(&mut self, sample: ArmSample) {
        self.samples = self.samples.saturating_add(1);
        self.fixture_count = self.fixture_count.saturating_add(sample.fixture_count);
        self.total_errors = self.total_errors.saturating_add(sample.errors);
        if let Some(quality) = sample.quality {
            self.quality_sum += quality;
            self.quality_samples = self.quality_samples.saturating_add(1);
        }
        self.latency_p50_sum = self.latency_p50_sum.saturating_add(sample.latency_p50_ms);
        self.latency_p95_sum = self.latency_p95_sum.saturating_add(sample.latency_p95_ms);
        self.effective_tokens_sum = self
            .effective_tokens_sum
            .saturating_add(sample.effective_tokens);
    }

    fn recommendation(&self, role: Option<String>, policy: &str) -> Recommendation {
        let quality_mean = if self.quality_samples == 0 {
            None
        } else {
            let count = f64::from(u32::try_from(self.quality_samples).unwrap_or(u32::MAX));
            Some(self.quality_sum / count.max(1.0))
        };
        Recommendation {
            role,
            policy: policy.to_owned(),
            samples: self.samples,
            fixture_count: self.fixture_count,
            total_errors: self.total_errors,
            quality_mean,
            latency_p50_mean_ms: self.latency_p50_sum / self.samples.max(1),
            latency_p95_mean_ms: self.latency_p95_sum / self.samples.max(1),
            effective_tokens_per_fixture: self
                .effective_tokens_sum
                .checked_div(self.fixture_count)
                .unwrap_or(0),
            rationale: "lowest errors per fixture, then highest quality, lowest effective tokens per fixture, lowest p95 latency and policy name".into(),
        }
    }
}

fn entry_sample(
    fixture_count: u64,
    errors: u64,
    quality: Option<f64>,
    latency_p50_ms: u64,
    latency_p95_ms: u64,
    effective_tokens: u64,
) -> ArmSample {
    ArmSample {
        fixture_count,
        errors,
        quality,
        latency_p50_ms,
        latency_p95_ms,
        effective_tokens,
    }
}

fn ratio_order(left_num: u64, left_den: u64, right_num: u64, right_den: u64) -> Ordering {
    let left = u128::from(left_num).saturating_mul(u128::from(right_den));
    let right = u128::from(right_num).saturating_mul(u128::from(left_den));
    left.cmp(&right)
}

fn quality_order(left: Option<f64>, right: Option<f64>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => right.total_cmp(&left),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn recommendation_order(left: &Recommendation, right: &Recommendation) -> Ordering {
    ratio_order(
        left.total_errors,
        left.fixture_count,
        right.total_errors,
        right.fixture_count,
    )
    .then_with(|| quality_order(left.quality_mean, right.quality_mean))
    .then_with(|| {
        left.effective_tokens_per_fixture
            .cmp(&right.effective_tokens_per_fixture)
    })
    .then_with(|| left.latency_p95_mean_ms.cmp(&right.latency_p95_mean_ms))
    .then_with(|| left.policy.cmp(&right.policy))
}

/// Derive recommendations from observed local opt-in history without changing preferences.
///
/// # Errors
/// Reports corrupt or inaccessible history and non-finite history values.
pub fn recommend_history(
    root: &Path,
    role_filter: Option<&str>,
) -> Result<HistoryRecommendationReport, String> {
    let entries = read_history(root)?;
    let mut grouped: BTreeMap<Option<String>, BTreeMap<String, PolicyAccum>> = BTreeMap::new();
    let mut considered = 0_u64;
    let mut excluded = 0_u64;
    for entry in entries {
        if role_filter.is_some() && entry.role.as_deref() != role_filter {
            continue;
        }
        if entry.mode != ExperimentMode::Observed {
            excluded = excluded.saturating_add(1);
            continue;
        }
        considered = considered.saturating_add(1);
        for (policy, sample) in [
            (
                &entry.base_policy,
                entry_sample(
                    entry.fixture_count,
                    entry.base_errors,
                    entry.base_quality,
                    entry.base_latency_p50_ms,
                    entry.base_latency_p95_ms,
                    entry.base_effective_tokens,
                ),
            ),
            (
                &entry.candidate_policy,
                entry_sample(
                    entry.fixture_count,
                    entry.candidate_errors,
                    entry.candidate_quality,
                    entry.candidate_latency_p50_ms,
                    entry.candidate_latency_p95_ms,
                    entry.candidate_effective_tokens,
                ),
            ),
        ] {
            grouped
                .entry(entry.role.clone())
                .or_default()
                .entry(policy.clone())
                .or_insert_with(|| PolicyAccum {
                    samples: 0,
                    fixture_count: 0,
                    total_errors: 0,
                    quality_sum: 0.0,
                    quality_samples: 0,
                    latency_p50_sum: 0,
                    latency_p95_sum: 0,
                    effective_tokens_sum: 0,
                })
                .add(sample);
        }
    }
    let mut recommendations = Vec::new();
    for (role, policies) in grouped {
        let candidates: Vec<Recommendation> = policies
            .iter()
            .map(|(policy, accum)| accum.recommendation(role.clone(), policy))
            .collect();
        for candidate in &candidates {
            if candidate
                .quality_mean
                .is_some_and(|quality| !quality.is_finite())
            {
                return Err("history quality mean is not finite".into());
            }
        }
        if let Some(best) = candidates.into_iter().min_by(recommendation_order) {
            recommendations.push(best);
        }
    }
    Ok(HistoryRecommendationReport {
        source: "local-opt-in-history".into(),
        preferences_changed: false,
        entries_considered: considered,
        simulation_entries_excluded: excluded,
        recommendations,
    })
}
