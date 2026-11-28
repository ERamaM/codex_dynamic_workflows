#![allow(clippy::unwrap_used)] // Deterministic in-memory protocol responses and assertions only.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};
use wf_core::{AgentBackend, AgentEvent, AgentOutcome, AgentSpec, Limits};
use wf_engine::{
    RepoFuture, RepoProvider, RepoRequest, RunInput, Scheduler, parse_script, run_workflow,
};

const SOURCE: &str = include_str!("../../../assets/workflows/code-review.js");
#[derive(Clone)]
struct Config {
    empty: bool,
    findings: Vec<Value>,
    rounds: BTreeMap<u64, Vec<Value>>,
    votes: VecDeque<Option<bool>>,
    fail: Option<String>,
    failure_kind: wf_core::FailureKind,
    usage: u64,
    scope_error: Option<String>,
    verify_together: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            empty: false,
            findings: vec![finding(1)],
            rounds: BTreeMap::new(),
            votes: VecDeque::new(),
            fail: None,
            failure_kind: wf_core::FailureKind::Generic,
            usage: 1,
            scope_error: None,
            verify_together: false,
        }
    }
}
fn finding(id: u64) -> Value {
    json!({"file":format!("src/file{id}.rs"),"line":3,"symbol":null,"severity":"high","category":"correctness","summary":format!("Bug {id}"),"failureScenario":"A zero input reaches an unchecked division and fails."})
}
struct Backend {
    config: Config,
    votes: Mutex<VecDeque<Option<bool>>>,
    requests: Mutex<Vec<AgentSpec>>,
    repo_calls: Arc<Mutex<Vec<&'static str>>>,
    verify_barrier: tokio::sync::Barrier,
}
struct FixtureRepo {
    empty: bool,
    error: Option<String>,
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl RepoProvider for FixtureRepo {
    fn read(&self, request: RepoRequest) -> RepoFuture<'_> {
        Box::pin(async move {
            match request {
                RepoRequest::GitStatus => {
                    self.calls.lock().unwrap().push("status");
                    Ok(json!({"head":"abc","dirty":!self.empty,"files":[]}))
                }
                RepoRequest::GitDiff {
                    stat_only,
                    review_scope,
                    ..
                } => {
                    self.calls.lock().unwrap().push("diff");
                    assert!(stat_only && review_scope);
                    if let Some(error) = &self.error {
                        return Err(error.clone());
                    }
                    let files = if self.empty {
                        vec![]
                    } else {
                        (1..=12).map(|i| format!("src/file{i}.rs")).collect()
                    };
                    Ok(
                        json!({"empty":self.empty,"files":files,"stat":"fixture diff","scopeKind":"working-tree","truncated":false}),
                    )
                }
                RepoRequest::GitLog { .. } => {
                    self.calls.lock().unwrap().push("log");
                    Ok(json!([{"sha":"abc","subject":"fixture commit"}]))
                }
                _ => unreachable!("unexpected repo read: {request:?}"),
            }
        })
    }
}
impl AgentBackend for Backend {
    fn run(
        &self,
        spec: AgentSpec,
        events: tokio::sync::mpsc::Sender<AgentEvent>,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>> {
        Box::pin(async move {
            let prompt: Value = serde_json::from_str(&spec.prompt).unwrap();
            let task = prompt["task"].as_str().unwrap();
            if task == "verify"
                && self.config.verify_together
                && tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    self.verify_barrier.wait(),
                )
                .await
                .is_err()
            {
                return AgentOutcome::Failed {
                    reason: "No concurrent verification".into(),
                    retryable: false,
                    kind: wf_core::FailureKind::Timeout,
                };
            }
            self.requests.lock().unwrap().push(spec);
            let response = if self.config.fail.as_deref() == Some(task) {
                None
            } else {
                match task {
                    "review" => Some(
                        json!({"findings":self.config.rounds.get(&prompt["round"].as_u64().unwrap()).unwrap_or(&self.config.findings)}),
                    ),
                    "verify" => self
                        .votes
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or(Some(false))
                        .map(|refuted| json!({"refuted":refuted,"reason":"Fixture evidence"})),
                    _ => unreachable!(),
                }
            };
            events
                .send(AgentEvent::Tokens {
                    usage: wf_core::TokenUsage::from_counts(self.config.usage, 0),
                })
                .await
                .unwrap();
            response.map_or_else(
                || AgentOutcome::Failed {
                    reason: "Fixture backend failure".into(),
                    kind: self.config.failure_kind,
                    retryable: false,
                },
                |response| AgentOutcome::Completed {
                    text: response.to_string(),
                    value: None,
                    worktree: None,
                },
            )
        })
    }
}
async fn review(
    args: Value,
    config: Config,
    budget: Option<u64>,
) -> (wf_engine::RunOutput, Arc<Backend>) {
    let temp = tempfile::tempdir().unwrap();
    let backend = Arc::new(Backend {
        votes: Mutex::new(config.votes.clone()),
        config,
        requests: Mutex::new(vec![]),
        repo_calls: Arc::new(Mutex::new(vec![])),
        verify_barrier: tokio::sync::Barrier::new(2),
    });
    let fixture_repo = FixtureRepo {
        empty: backend.config.empty,
        error: backend.config.scope_error.clone(),
        calls: backend.repo_calls.clone(),
    };
    let scheduler = Arc::new(
        Scheduler::new(
            backend.clone(),
            Limits {
                max_concurrent: 6,
                ..Limits::default()
            },
            budget,
        )
        .unwrap()
        .with_repo_provider(Arc::new(fixture_repo))
        .with_agent_types(
            Arc::new(wf_store::AgentTypes::new(
                temp.path().join("state"),
                temp.path().into(),
                codex_wf::embedded::AGENT_TYPES,
            )),
            wf_core::SandboxMode::ReadOnly,
        ),
    );
    let out = run_workflow(
        RunInput {
            root_identity: None,
            script: parse_script(SOURCE).unwrap(),
            args,
            budget_total: budget,
            limits: Limits::default(),
        },
        scheduler,
    )
    .await;
    (out, backend)
}

#[tokio::test]
async fn code_review_keeps_highest_severity_on_merge_and_does_not_mark_only_refuted_plausible() {
    let mut low = finding(1);
    low["severity"] = json!("low");
    let mut medium = low.clone();
    medium["line"] = json!(6);
    medium["severity"] = json!("medium");
    let (out, _) = review(
        json!({"level":"high"}),
        Config {
            findings: vec![low, medium],
            votes: [Some(true), None, None].into(),
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.result["findings"][0]["severity"], "medium");
    assert_eq!(out.result["findings"][0]["verdict"], "UNVERIFIED");
}

#[tokio::test]
async fn code_review_max_transitive_merge_does_not_count_productive_round_as_dry() {
    let at = |line| {
        let mut defect = finding(1);
        defect["line"] = json!(line);
        defect
    };
    let (out, _) = review(
        json!({"level":"max"}),
        Config {
            findings: vec![],
            rounds: BTreeMap::from([(1, vec![at(3), at(13)]), (3, vec![at(8)])]),
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.result["coverage"]["rounds"], 5);
    assert_eq!(out.result["findings"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn code_review_verifies_multiple_findings_in_parallel() {
    let (out, _) = review(
        json!({"level":"medium"}),
        Config {
            findings: vec![finding(1), finding(2)],
            verify_together: true,
            ..Config::default()
        },
        None,
    )
    .await;
    assert!(
        out.result["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["verdict"] == "PLAUSIBLE")
    );
}

#[tokio::test]
async fn code_review_v2_computes_scope_deterministically_with_zero_scope_agents() {
    let (out, backend) = review(
        json!({"level":"low","exclude":["src/file2.rs"]}),
        Config::default(),
        None,
    )
    .await;
    assert_eq!(out.status, wf_core::RunStatus::Completed);
    assert_eq!(
        *backend.repo_calls.lock().unwrap(),
        ["status", "diff", "log"]
    );
    let requests = backend.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let prompt: Value = serde_json::from_str(&requests[0].prompt).unwrap();
    assert_eq!(prompt["task"], "review");
    assert_eq!(prompt["scope"]["diffStat"], "fixture diff");
    assert_eq!(prompt["scope"]["files"].as_array().unwrap().len(), 11);
    assert!(
        !prompt["scope"]["files"]
            .as_array()
            .unwrap()
            .contains(&json!("src/file2.rs"))
    );
    assert!(
        out.result["summary"]
            .as_str()
            .unwrap()
            .contains("fixture commit")
    );
}

#[tokio::test]
async fn code_review_v2_merges_adjacent_line_findings_before_verification() {
    let mut adjacent = finding(1);
    adjacent["file"] = json!(".\\src\\file1.rs");
    adjacent["line"] = json!(8);
    adjacent["category"] = json!("resource lifetime");
    adjacent["summary"] = json!("Additional evidence at cleanup");
    let (out, backend) = review(
        json!({"level":"high"}),
        Config {
            findings: vec![finding(1), adjacent],
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.status, wf_core::RunStatus::Completed);
    assert_eq!(out.result["findings"].as_array().unwrap().len(), 1);
    assert!(
        out.result["findings"][0]["summary"]
            .as_str()
            .unwrap()
            .contains("Additional evidence")
    );
    let requests = backend.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|spec| spec.phase.as_deref() == Some("Verification"))
            .count(),
        3
    );
}

#[tokio::test]
async fn code_review_v2_assigns_distinct_verification_strategies_and_keeps_reasons() {
    let (out, backend) = review(json!({"level":"high"}), Config::default(), None).await;
    let requests = backend.requests.lock().unwrap();
    let strategies: std::collections::BTreeSet<_> = requests
        .iter()
        .filter(|spec| spec.phase.as_deref() == Some("Verification"))
        .map(|spec| {
            serde_json::from_str::<Value>(&spec.prompt).unwrap()["strategy"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(strategies.len(), 3);
    let records = out.result["findings"][0]["verifications"]
        .as_array()
        .unwrap();
    assert_eq!(records.len(), 3);
    let mut ids = std::collections::BTreeSet::new();
    for record in records {
        assert_eq!(record["refuted"], false);
        assert_eq!(record["reason"], "Fixture evidence");
        assert!(ids.insert(record["agentId"].as_str().unwrap()));
    }
}

#[test]
fn code_review_v2_validates_args_via_meta_args_schema() {
    let meta = parse_script(SOURCE).unwrap().meta;
    for args in [
        json!({"level":"unknown"}),
        json!({"focus":4}),
        json!({"exclude":"src"}),
        json!({"unknown":true}),
    ] {
        assert!(meta.validate_args(&args).is_err(), "{args}");
    }
    assert!(
        meta.validate_args(
            &json!({"target":"base..topic","focus":"error handling","exclude":["vendor/"]})
        )
        .is_ok()
    );
    assert!(meta.validate_args(&Value::Null).is_ok());
}

#[tokio::test]
async fn code_review_low_launches_one_reviewer() {
    let (out, backend) = review(json!({"level":"low"}), Config::default(), None).await;
    assert_eq!(out.status, wf_core::RunStatus::Completed);
    assert_eq!(backend.requests.lock().unwrap().len(), 1);
    assert_eq!(out.result["findings"][0]["verdict"], "UNVERIFIED");
    assert_eq!(out.result["status"], "findings");
}
#[tokio::test]
async fn code_review_agent_counts_by_level() {
    for (level, count) in [
        ("low", 1),
        ("medium", 4),
        ("high", 6),
        ("xhigh", 9),
        ("max", 20),
    ] {
        let (out, backend) = review(json!({"level":level}), Config::default(), None).await;
        assert_eq!(
            out.status,
            wf_core::RunStatus::Completed,
            "{level}: {out:?}"
        );
        assert_eq!(backend.requests.lock().unwrap().len(), count, "{level}");
        assert_eq!(out.result["coverage"]["failedAgents"], 0);
    }
}
#[tokio::test]
async fn code_review_uses_expected_effort_by_level() {
    for (level, effort) in [
        ("low", "low"),
        ("medium", "medium"),
        ("high", "high"),
        ("xhigh", "xhigh"),
        ("max", "xhigh"),
    ] {
        let (_, backend) = review(json!({"level":level}), Config::default(), None).await;
        let requests = backend.requests.lock().unwrap();
        assert!(
            requests
                .iter()
                .all(|request| request.effort.as_deref() == Some(effort))
        );
        assert!(
            requests
                .iter()
                .all(|request| request.sandbox == wf_core::SandboxMode::ReadOnly)
        );
    }
}
#[tokio::test]
async fn code_review_empty_target_launches_no_agents() {
    let (out, backend) = review(
        json!({}),
        Config {
            empty: true,
            ..Config::default()
        },
        None,
    )
    .await;
    assert!(backend.requests.lock().unwrap().is_empty());
    assert_eq!(out.result["status"], "nothing-to-review");
}

#[tokio::test]
async fn code_review_scope_error_stops_with_explicit_incomplete_status() {
    let (out, backend) = review(
        json!({}),
        Config {
            scope_error: Some("Policy denied local reads".into()),
            ..Config::default()
        },
        None,
    )
    .await;
    assert!(backend.requests.lock().unwrap().is_empty());
    assert_eq!(out.result["status"], "incomplete");
    assert_eq!(out.result["coverage"]["stoppedBy"], "scope-error");
    assert_eq!(
        out.result["coverage"]["failures"][0]["reason"],
        "repository"
    );
}

#[tokio::test]
async fn code_review_low_reports_finding_limit_without_silent_cut() {
    let (out, backend) = review(
        json!({"level":"low"}),
        Config {
            findings: (1..=10).map(finding).collect(),
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(backend.requests.lock().unwrap().len(), 1);
    assert_eq!(out.result["findings"].as_array().unwrap().len(), 5);
    assert_eq!(out.result["status"], "incomplete");
    assert_ne!(out.result["coverage"]["limits"], json!([]));
}
#[tokio::test]
async fn code_review_rejects_ultra_and_unknown_levels_without_agents() {
    for level in ["ultra", "unknown"] {
        let (out, backend) = review(json!({"level":level}), Config::default(), None).await;
        assert!(matches!(out.status, wf_core::RunStatus::Failed { .. }));
        assert_eq!(backend.requests.lock().unwrap().len(), 0);
        if level == "ultra" {
            assert!(
                matches!(out.status,wf_core::RunStatus::Failed {message} if message.contains("Anthropic")&&message.contains("max"))
            );
        }
    }
}
#[tokio::test]
async fn code_review_rejects_pr_number_without_agents() {
    for target in [json!("123"), json!("#123"), json!(123)] {
        let expected = if target.is_number() {
            "invalid workflow args"
        } else {
            "PR"
        };
        let (out, backend) = review(json!({"target":target}), Config::default(), None).await;
        assert!(
            matches!(out.status,wf_core::RunStatus::Failed {message} if message.contains(expected))
        );
        assert_eq!(backend.requests.lock().unwrap().len(), 0);
    }
}
#[tokio::test]
async fn single_verifier_is_plausible_not_confirmed() {
    let (out, _) = review(json!({"level":"medium"}), Config::default(), None).await;
    assert_eq!(out.result["findings"][0]["verdict"], "PLAUSIBLE");
}
#[tokio::test]
async fn failed_verifiers_never_drop_a_finding() {
    for (votes, verdict) in [
        (vec![Some(true), Some(false), None], "PLAUSIBLE"),
        (vec![None, None, None], "UNVERIFIED"),
    ] {
        let (out, _) = review(
            json!({"level":"high"}),
            Config {
                votes: votes.into(),
                ..Config::default()
            },
            None,
        )
        .await;
        assert_eq!(out.result["findings"].as_array().unwrap().len(), 1);
        assert_eq!(out.result["findings"][0]["verdict"], verdict);
        assert_eq!(out.result["status"], "incomplete");
    }
}

#[tokio::test]
async fn refuted_findings_are_dropped_by_majority() {
    let (out, _) = review(
        json!({"level":"high"}),
        Config {
            votes: vec![Some(true), Some(true), Some(false)].into(),
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.result["findings"], json!([]));
    assert_eq!(out.result["status"], "clean");
}
#[tokio::test]
async fn max_keeps_refuted_finding_with_one_supporting_vote() {
    let (out, _) = review(
        json!({"level":"max"}),
        Config {
            votes: vec![Some(true), Some(true), Some(true), Some(true), Some(false)].into(),
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.result["findings"][0]["verdict"], "PLAUSIBLE");
    assert_eq!(out.result["findings"][0]["votes"]["notRefuted"], 1);
}
#[tokio::test]
async fn max_drops_finding_when_no_vote_supports_it() {
    let (out, _) = review(
        json!({"level":"max"}),
        Config {
            votes: vec![Some(true); 5].into(),
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.result["findings"], json!([]));
    assert_eq!(out.result["status"], "clean");
}
#[tokio::test]
async fn code_review_max_stops_after_two_dry_rounds() {
    let (out, backend) = review(
        json!({"level":"max"}),
        Config {
            findings: vec![],
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.result["coverage"]["rounds"], 2);
    assert_eq!(out.result["coverage"]["stoppedBy"], "two-dry-rounds");
    assert_eq!(backend.requests.lock().unwrap().len(), 10);
}
#[tokio::test]
async fn code_review_dedups_across_rounds() {
    let config = Config {
        findings: vec![],
        rounds: BTreeMap::from([
            (1, vec![finding(1)]),
            (2, vec![finding(2)]),
            (3, vec![finding(1)]),
        ]),
        ..Config::default()
    };
    let (out, _) = review(json!({"level":"max"}), config, None).await;
    assert_eq!(out.result["findings"].as_array().unwrap().len(), 2);
    assert_eq!(out.result["coverage"]["rounds"], 4);
}
#[tokio::test]
async fn code_review_max_reports_round_limit() {
    let config = Config {
        rounds: (1..=5).map(|round| (round, vec![finding(round)])).collect(),
        ..Config::default()
    };
    let (out, _) = review(json!({"level":"max"}), config, None).await;
    assert_eq!(out.result["coverage"]["rounds"], 5);
    assert_eq!(out.result["coverage"]["stoppedBy"], "round-limit");
    assert_eq!(out.result["status"], "incomplete");
    assert_ne!(out.result["coverage"]["limits"], json!([]));
}
#[tokio::test]
async fn failed_agent_makes_status_incomplete_never_clean() {
    let (out, _) = review(
        json!({"level":"high"}),
        Config {
            fail: Some("review".into()),
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.result["status"], "incomplete");
    assert_eq!(out.result["coverage"]["failedAgents"], 3);
}
#[tokio::test]
async fn code_review_reports_typed_agent_failures_with_trace_identity() {
    for (kind, reason) in [
        (wf_core::FailureKind::Timeout, "timeout"),
        (wf_core::FailureKind::SandboxDenied, "sandbox"),
        (wf_core::FailureKind::SchemaInvalid, "schema"),
    ] {
        let (out, _) = review(
            json!({"level":"low"}),
            Config {
                fail: Some("review".into()),
                failure_kind: kind,
                ..Config::default()
            },
            None,
        )
        .await;
        assert_eq!(out.result["status"], "incomplete");
        let failure = &out.result["coverage"]["failures"][0];
        assert_eq!(failure["reason"], reason);
        assert!(failure["agentId"].as_str().unwrap().starts_with("agent-"));
    }
}
#[tokio::test]
async fn budget_exhaustion_makes_status_incomplete() {
    let (out, backend) = review(
        json!({"level":"high"}),
        Config {
            usage: 10,
            ..Config::default()
        },
        Some(11),
    )
    .await;
    assert_eq!(out.result["status"], "incomplete");
    assert_eq!(out.result["coverage"]["stoppedBy"], "budget");
    assert!(
        backend
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|spec| spec.phase.as_deref() == Some("Review"))
    );
    assert!(
        out.result["coverage"]["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| failure["reason"] == "budget")
    );
    let (out, backend) = review(
        json!({"level":"high"}),
        Config {
            usage: 8,
            ..Config::default()
        },
        Some(10),
    )
    .await;
    assert_eq!(out.result["status"], "incomplete");
    assert!(
        backend
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|spec| serde_json::from_str::<Value>(&spec.prompt).unwrap()["task"] != "verify")
    );
}

#[tokio::test]
async fn code_review_runs_as_child_workflow() {
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let root = temp.path().join("state");
    let repo = temp.path().join("repo");
    let _git = git2::Repository::init(&repo).unwrap();
    std::fs::create_dir(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/file1.rs"), "pub fn get() -> u32 { 1 }\n").unwrap();
    let config = codex_wf::runner::RunConfig::new(repo, json!({}), None);
    let dir=codex_wf::commands::prepare_run(&root,"export const meta={name:'parent',description:'Child review'};return await workflow('code-review',{level:'low'});",&config).unwrap();
    let backend = Arc::new(Backend {
        config: Config::default(),
        votes: Mutex::new(VecDeque::new()),
        requests: Mutex::new(vec![]),
        repo_calls: Arc::new(Mutex::new(vec![])),
        verify_barrier: tokio::sync::Barrier::new(2),
    });
    let out = codex_wf::runner::execute(dir, backend.clone())
        .await
        .unwrap();
    assert_eq!(out.result["level"], "low");
    assert_eq!(
        out.result["findings"][0]["verdict"], "UNVERIFIED",
        "{}",
        out.result
    );
    assert_eq!(backend.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn code_review_dedup_normalizes_paths_and_category_case() {
    let original = finding(1);
    let mut variant = original.clone();
    variant["file"] = json!(".\\src\\file1.rs");
    variant["category"] = json!("Correctness");
    let (out, _) = review(
        json!({"level":"low","target":"1234567"}),
        Config {
            findings: vec![original, variant],
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(out.status, wf_core::RunStatus::Completed);
    assert_eq!(out.result["findings"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn code_review_max_passes_already_seen_on_round_two_and_retains_verifier_reasons() {
    let (out, backend) = review(json!({"level":"max"}), Config::default(), None).await;
    let specs = backend.requests.lock().unwrap();
    let prompts: Vec<Value> = specs
        .iter()
        .map(|spec| serde_json::from_str(&spec.prompt).unwrap())
        .collect();
    assert!(
        prompts
            .iter()
            .filter(|prompt| prompt["task"] == "review" && prompt["round"] == 2)
            .all(|prompt| prompt["alreadySeen"] == json!([finding(1)]))
    );
    assert_eq!(
        out.result["findings"][0]["reasons"],
        json!(vec!["Fixture evidence"; 5])
    );
    assert!(
        specs
            .iter()
            .any(|spec| spec.label.as_deref() == Some("verify src/file1.rs:3 (1/5)"))
    );
}

#[tokio::test]
async fn code_review_xhigh_skips_critic_when_budget_stops_review() {
    let (out, backend) = review(
        json!({"level":"xhigh"}),
        Config {
            usage: 1,
            ..Config::default()
        },
        Some(5),
    )
    .await;
    assert_eq!(out.result["coverage"]["stoppedBy"], "budget");
    assert!(backend.requests.lock().unwrap().iter().all(|spec| {
        spec.phase.as_deref() == Some("Review")
            && !spec.label.as_deref().unwrap().contains("critic")
    }));
}
