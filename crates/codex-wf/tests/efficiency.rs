#![allow(clippy::unwrap_used, clippy::panic)] // Test assertions and owned temporary fixtures only.
use clap::Parser as _;
use codex_wf::{
    cli::{Cli, Command, EfficiencyCommand, EfficiencyHistoryCommand},
    commands::efficiency::{
        ExperimentInput, ExperimentMode, FixtureObservation, PolicyArm, compare_experiments,
        delete_history, evaluate_experiment_file, inspect_run, read_history, recommend_history,
        record_history,
    },
};
use serde_json::json;
use std::path::Path;
use wf_core::{
    AgentEvent, AgentOutcome, AgentSpec, ModelDefaults, ResolvedAgentType, RunEvent, TokenUsage,
    agent_key,
};
use wf_store::{Journal, JournalEntry, RunDir};

const SECRET_PROMPT: &str = "SECRET_PROMPT_SENTINEL";
const SECRET_INSTRUCTIONS: &str = "SECRET_INSTRUCTIONS_SENTINEL";
const SECRET_SCHEMA: &str = "SECRET_SCHEMA_SENTINEL";
const SECRET_RESULT: &str = "SECRET_RESULT_SENTINEL";

fn usage(
    input: u64,
    cached_input: u64,
    cache_write_input: u64,
    output: u64,
    reasoning_output: u64,
) -> TokenUsage {
    TokenUsage {
        input,
        cached_input,
        cache_write_input,
        output,
        reasoning_output,
    }
}

fn parse(args: &[&str]) -> Cli {
    Cli::try_parse_from(args.iter().copied()).unwrap()
}

fn efficiency_command(cli: Cli) -> EfficiencyCommand {
    let Command::Efficiency { command } = cli.command else {
        panic!("expected efficiency command");
    };
    command
}

fn append(dir: &RunDir, event: &RunEvent) {
    wf_store::append_event(dir, event).unwrap();
}

fn started(id: &str, prompt: &str, model: Option<&str>, effort: Option<&str>) -> RunEvent {
    let mut spec = AgentSpec::new(prompt);
    spec.model = model.map(str::to_owned);
    spec.effort = effort.map(str::to_owned);
    let key = agent_key(&spec, 0);
    RunEvent::AgentStarted {
        id: id.into(),
        key,
        spec: Box::new(spec),
        attempt: 1,
        defaults: Some(ModelDefaults::default()),
    }
}

fn build_inspector_fixture(root: &Path) -> RunDir {
    let dir = RunDir::create(root, "inspect-run").unwrap();
    let mut first = AgentSpec::new(SECRET_PROMPT);
    first.model = Some("requested-a".into());
    first.effort = Some("low".into());
    first.resolved_type = Some(ResolvedAgentType {
        name: "reviewer".into(),
        digest: "role-digest".into(),
        source: "role-source".into(),
        instructions: SECRET_INSTRUCTIONS.into(),
    });
    first.schema = Some(json!({"type":"object","title":SECRET_SCHEMA}));
    let first_key = agent_key(&first, 0);
    append(
        &dir,
        &RunEvent::AgentStarted {
            id: "agent-1".into(),
            key: first_key,
            spec: Box::new(first),
            attempt: 1,
            defaults: None,
        },
    );
    append(
        &dir,
        &RunEvent::AgentUpdate {
            id: "agent-1".into(),
            event: AgentEvent::Configured {
                overrides: ModelDefaults {
                    model: Some("override-model".into()),
                    effort: Some("high".into()),
                },
            },
        },
    );
    append(
        &dir,
        &RunEvent::AgentUpdate {
            id: "agent-1".into(),
            event: AgentEvent::Started {
                session_id: Some("session-secret".into()),
                effective_model: Some("confirmed-a".into()),
                effective_effort: Some("high".into()),
            },
        },
    );
    append(
        &dir,
        &RunEvent::AgentUpdate {
            id: "agent-1".into(),
            event: AgentEvent::Tokens {
                usage: usage(100, 40, 5, 20, 7),
            },
        },
    );
    append(
        &dir,
        &RunEvent::AgentFinished {
            id: "agent-1".into(),
            outcome: AgentOutcome::Completed {
                text: SECRET_RESULT.into(),
                value: None,
                worktree: None,
            },
        },
    );
    append(
        &dir,
        &started("agent-2", SECRET_PROMPT, Some("requested-b"), None),
    );
    append(
        &dir,
        &RunEvent::AgentFinished {
            id: "agent-2".into(),
            outcome: AgentOutcome::Failed {
                reason: SECRET_RESULT.into(),
                retryable: false,
                kind: wf_core::FailureKind::Timeout,
            },
        },
    );
    append(&dir, &started("agent-3", SECRET_PROMPT, None, None));
    let mut journal = Journal::open(dir.journal_path()).unwrap();
    journal
        .append(&JournalEntry::AgentFinished {
            seq: 1,
            agent_id: "agent-2".into(),
            outcome: AgentOutcome::Completed {
                text: SECRET_RESULT.into(),
                value: None,
                worktree: None,
            },
            tokens: 50,
            usage: None,
        })
        .unwrap();
    dir
}

#[test]
fn cli_parses_efficiency_inspector_experiment_and_history_commands() {
    let inspect = efficiency_command(parse(&["codex-wf", "efficiency", "inspect", "run-a"]));
    assert!(matches!(
        inspect,
        EfficiencyCommand::Inspect { run_id: Some(_) }
    ));
    let experiment = efficiency_command(parse(&[
        "codex-wf",
        "efficiency",
        "experiment",
        "experiment.json",
    ]));
    assert!(matches!(experiment, EfficiencyCommand::Experiment { .. }));
    let record = parse(&[
        "codex-wf",
        "efficiency",
        "history",
        "record",
        "experiment.json",
        "--opt-in",
    ]);
    let EfficiencyCommand::History { command } = efficiency_command(record) else {
        panic!("expected history command");
    };
    assert!(matches!(
        command,
        EfficiencyHistoryCommand::Record { opt_in: true, .. }
    ));
    assert!(Cli::try_parse_from(["codex-wf", "efficiency", "history", "list"]).is_ok());
    let recommend = [
        "codex-wf",
        "efficiency",
        "history",
        "recommend",
        "--role",
        "review",
    ];
    assert!(Cli::try_parse_from(recommend).is_ok());
    assert!(Cli::try_parse_from(["codex-wf", "efficiency", "history", "delete"]).is_ok());
}

#[test]
fn inspector_reports_components_overlaps_models_usage_without_raw_content() {
    let root = tempfile::tempdir().unwrap();
    let dir = build_inspector_fixture(root.path());
    let report = inspect_run(&dir).unwrap();
    assert_eq!(report.agents.len(), 3);
    let first = &report.agents[0];
    assert_eq!(first.id, "agent-1");
    assert_eq!(first.requested_model.as_deref(), Some("override-model"));
    assert_eq!(first.requested_effort.as_deref(), Some("high"));
    assert_eq!(first.confirmed_model.as_deref(), Some("confirmed-a"));
    assert_eq!(first.confirmed_effort.as_deref(), Some("high"));
    assert!(first.confirmation_observed);
    assert!(first.usage_known);
    assert_eq!(first.usage.gross_total, 120);
    assert_eq!(first.usage.effective_total, 80);
    assert_eq!(first.usage.reasoning_output, 7);
    assert_eq!(first.components.len(), 3);
    assert!(
        first
            .components
            .iter()
            .all(|component| component.digest.len() == 64)
    );
    let second = &report.agents[1];
    assert_eq!(second.requested_model.as_deref(), Some("requested-b"));
    assert_eq!(second.confirmed_model, None);
    assert!(!second.confirmation_observed);
    assert!(!second.usage_known);
    assert_eq!(second.unclassified_tokens, 50);
    assert_eq!(second.failure_kind.as_deref(), Some("timeout"));
    let third = &report.agents[2];
    assert!(third.usage_missing);
    assert_eq!(third.requested_model, None);
    assert_eq!(third.confirmed_model, None);
}

#[test]
fn inspector_groups_component_sizes_and_digest_overlap() {
    let root = tempfile::tempdir().unwrap();
    let dir = build_inspector_fixture(root.path());
    let report = inspect_run(&dir).unwrap();
    let prompt = report
        .components
        .iter()
        .find(|component| component.name == "prompt")
        .unwrap();
    let prompt_bytes = u64::try_from(SECRET_PROMPT.len()).unwrap();
    assert_eq!(prompt.occurrences, 3);
    assert_eq!(prompt.total_bytes, prompt_bytes * 3);
    assert_eq!(prompt.unique_bytes, prompt_bytes);
    assert_eq!(prompt.duplicate_bytes, prompt_bytes * 2);
    let overlap = report
        .digest_overlaps
        .iter()
        .find(|overlap| overlap.occurrences == 3)
        .unwrap();
    assert_eq!(overlap.bytes, prompt_bytes);
    assert_eq!(overlap.duplicate_bytes, prompt_bytes * 2);
    assert_eq!(overlap.components, vec!["prompt".to_owned()]);
    assert_eq!(report.usage.known_tokens, 120);
    assert_eq!(report.usage.unknown_tokens, 50);
    assert_eq!(report.usage.missing_usage_agents, 1);
    assert!(!report.usage.usage_complete);
    assert_eq!(report.usage.reasoning_output_tokens, 7);
    assert_eq!(report.usage.effective_tokens, 80);
}

#[test]
fn inspector_is_private_safe_for_serialized_reports() {
    let root = tempfile::tempdir().unwrap();
    let dir = build_inspector_fixture(root.path());
    let encoded = serde_json::to_string(&inspect_run(&dir).unwrap()).unwrap();
    for secret in [
        SECRET_PROMPT,
        SECRET_INSTRUCTIONS,
        SECRET_SCHEMA,
        SECRET_RESULT,
        "session-secret",
        "role-source",
    ] {
        assert!(
            !encoded.contains(secret),
            "private field leaked into output"
        );
    }
    assert!(encoded.contains("\"contentIncluded\":false"));
}

fn base_input(mode: ExperimentMode) -> ExperimentInput {
    ExperimentInput {
        mode,
        role: Some("review".into()),
        base: PolicyArm {
            policy: "base-policy".into(),
            fixtures: vec![
                FixtureObservation {
                    fixture: "fixture-a".into(),
                    snapshot: "snap-a".into(),
                    quality: Some(0.5),
                    errors: 1,
                    latency_ms: 100,
                    usage: usage(100, 20, 0, 30, 5),
                    unknown_tokens: 5,
                },
                FixtureObservation {
                    fixture: "fixture-b".into(),
                    snapshot: "snap-b".into(),
                    quality: Some(0.7),
                    errors: 0,
                    latency_ms: 200,
                    usage: usage(60, 0, 10, 20, 0),
                    unknown_tokens: 0,
                },
            ],
        },
        candidate: PolicyArm {
            policy: "candidate-policy".into(),
            fixtures: vec![
                FixtureObservation {
                    fixture: "fixture-a".into(),
                    snapshot: "snap-a".into(),
                    quality: Some(0.9),
                    errors: 0,
                    latency_ms: 80,
                    usage: usage(50, 50, 0, 10, 0),
                    unknown_tokens: 0,
                },
                FixtureObservation {
                    fixture: "fixture-b".into(),
                    snapshot: "snap-b".into(),
                    quality: Some(0.8),
                    errors: 1,
                    latency_ms: 150,
                    usage: usage(70, 10, 0, 20, 0),
                    unknown_tokens: 2,
                },
            ],
        },
    }
}

#[test]
fn experiment_compares_paired_fixtures_and_signed_savings() {
    let report = compare_experiments(&base_input(ExperimentMode::Observed)).unwrap();
    assert_eq!(report.mode, ExperimentMode::Observed);
    assert!(!report.simulation);
    assert!(report.observed);
    assert_eq!(report.fixture_count, 2);
    assert_eq!(report.paired_count, 2);
    assert_eq!(report.input_digest.len(), 64);
    assert_eq!(report.base.total_errors, 1);
    assert_eq!(report.candidate.total_errors, 1);
    assert!((report.base.quality_mean.unwrap() - 0.6).abs() < 1e-9);
    assert!((report.candidate.quality_mean.unwrap() - 0.85).abs() < 1e-9);
    assert_eq!(report.base.latency_p50_ms, 100);
    assert_eq!(report.base.latency_p95_ms, 200);
    assert_eq!(report.candidate.latency_p50_ms, 80);
    assert_eq!(report.candidate.latency_p95_ms, 150);
    assert_eq!(report.base.effective_tokens, 190);
    assert_eq!(report.candidate.effective_tokens, 90);
    assert_eq!(report.base.known_tokens, 210);
    assert_eq!(report.candidate.known_tokens, 150);
    assert_eq!(report.base.unknown_tokens, 5);
    assert_eq!(report.candidate.unknown_tokens, 2);
    assert_eq!(report.comparison.effective_savings, 100);
    assert_eq!(report.comparison.gross_savings, 60);
    assert_eq!(report.comparison.latency_p50_delta_ms, -20);
    assert_eq!(report.comparison.latency_p95_delta_ms, -50);
    assert_eq!(report.comparison.errors_delta, 0);
    assert!(!report.comparison.negative_savings);
    assert_eq!(report.pairs.len(), 2);
    assert_eq!(report.pairs[0].fixture, "fixture-a");
    assert_eq!(report.pairs[0].effective_savings, 100);
}

#[test]
fn experiment_is_reproducible_when_fixture_order_changes() {
    let first = compare_experiments(&base_input(ExperimentMode::Observed)).unwrap();
    let mut reordered = base_input(ExperimentMode::Observed);
    reordered.base.fixtures.reverse();
    reordered.candidate.fixtures.reverse();
    let second = compare_experiments(&reordered).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.input_digest, second.input_digest);
}

#[test]
fn experiment_marks_simulation_and_reports_negative_savings() {
    let simulated = compare_experiments(&base_input(ExperimentMode::Simulation)).unwrap();
    assert_eq!(simulated.mode, ExperimentMode::Simulation);
    assert!(simulated.simulation);
    assert!(!simulated.observed);
    let mut worse = base_input(ExperimentMode::Observed);
    worse.candidate.fixtures[0].usage = usage(900, 0, 0, 300, 0);
    worse.candidate.fixtures[1].usage = usage(900, 0, 0, 300, 0);
    let report = compare_experiments(&worse).unwrap();
    assert!(report.comparison.effective_savings < 0);
    assert!(report.comparison.gross_savings < 0);
    assert!(report.comparison.negative_savings);
    assert!(report.pairs[0].effective_savings < 0);
}

#[test]
fn experiment_rejects_mismatched_fixtures_snapshots_duplicates_and_raw_fields() {
    let mut missing = base_input(ExperimentMode::Observed);
    missing.candidate.fixtures.pop();
    assert!(compare_experiments(&missing).is_err());
    let mut snapshot = base_input(ExperimentMode::Observed);
    snapshot.candidate.fixtures[0].snapshot = "other-snap".into();
    assert!(compare_experiments(&snapshot).is_err());
    let mut duplicate = base_input(ExperimentMode::Observed);
    duplicate.base.fixtures[1].fixture = "fixture-a".into();
    assert!(compare_experiments(&duplicate).is_err());
    let mut empty = base_input(ExperimentMode::Observed);
    empty.base.fixtures.clear();
    empty.candidate.fixtures.clear();
    assert!(compare_experiments(&empty).is_err());
    let raw = json!({
        "mode": "observed",
        "base": {"policy": "b", "fixtures": [], "prompt": SECRET_PROMPT},
        "candidate": {"policy": "c", "fixtures": []}
    });
    assert!(serde_json::from_value::<ExperimentInput>(raw).is_err());
    let mut nan = base_input(ExperimentMode::Observed);
    nan.base.fixtures[0].quality = Some(f64::NAN);
    assert!(compare_experiments(&nan).is_err());
}

#[test]
fn experiment_reads_bounded_fixture_file_from_disk() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("experiment.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&base_input(ExperimentMode::Observed)).unwrap(),
    )
    .unwrap();
    let report = evaluate_experiment_file(&path).unwrap();
    assert_eq!(report.paired_count, 2);
    assert!(evaluate_experiment_file(root.path()).is_err());
}

fn assert_absent_history(root: &Path) {
    assert!(!root.join("efficiency").join("history.jsonl").exists());
}

#[test]
fn history_requires_explicit_opt_in_and_never_touches_config() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    std::fs::write(&config, "panel =\n").unwrap();
    let before = std::fs::read(&config).unwrap();
    let report = compare_experiments(&base_input(ExperimentMode::Observed)).unwrap();
    let error = record_history(root.path(), &report, false).unwrap_err();
    assert!(error.to_lowercase().contains("opt-in"));
    assert_eq!(read_history(root.path()).unwrap().len(), 0);
    assert_absent_history(root.path());
    let rec = recommend_history(root.path(), None).unwrap();
    assert_eq!(rec.entries_considered, 0);
    assert!(!rec.preferences_changed);
    assert_eq!(rec.recommendations.len(), 0);
    record_history(root.path(), &report, true).unwrap();
    assert_eq!(std::fs::read(&config).unwrap(), before);
}

#[test]
fn history_records_recommends_only_observed_and_deletes_entries() {
    let root = tempfile::tempdir().unwrap();
    let observed = compare_experiments(&base_input(ExperimentMode::Observed)).unwrap();
    let simulated = compare_experiments(&base_input(ExperimentMode::Simulation)).unwrap();
    record_history(root.path(), &observed, true).unwrap();
    record_history(root.path(), &simulated, true).unwrap();
    let entries = read_history(root.path()).unwrap();
    assert_eq!(entries.len(), 2);
    let rec = recommend_history(root.path(), None).unwrap();
    assert_eq!(rec.entries_considered, 1);
    assert_eq!(rec.simulation_entries_excluded, 1);
    assert_eq!(rec.source, "local-opt-in-history");
    assert!(!rec.preferences_changed);
    assert_eq!(rec.recommendations.len(), 1);
    assert_eq!(rec.recommendations[0].role.as_deref(), Some("review"));
    assert_eq!(rec.recommendations[0].policy, "candidate-policy");
    assert_eq!(rec.recommendations[0].samples, 1);
    let other = recommend_history(root.path(), Some("other")).unwrap();
    assert_eq!(other.recommendations.len(), 0);
    let deleted = delete_history(root.path()).unwrap();
    assert_eq!(deleted.removed_entries, 2);
    assert!(!deleted.history_exists);
    assert_eq!(read_history(root.path()).unwrap().len(), 0);
    let second = delete_history(root.path()).unwrap();
    assert_eq!(second.removed_entries, 0);
    let after = recommend_history(root.path(), None).unwrap();
    assert_eq!(after.recommendations.len(), 0);
}

#[test]
fn history_serializes_only_aggregates_without_raw_content() {
    let root = tempfile::tempdir().unwrap();
    let report = compare_experiments(&base_input(ExperimentMode::Observed)).unwrap();
    let entry = record_history(root.path(), &report, true).unwrap();
    let encoded = serde_json::to_string(&entry).unwrap();
    assert!(!encoded.contains(SECRET_PROMPT));
    assert!(!encoded.contains("prompt"));
    assert!(encoded.contains("effectiveSavings"));
    assert!(encoded.contains("negativeSavings"));
}
