#![allow(clippy::unwrap_used)] // Deterministic in-memory protocol responses and assertions only.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};
use wf_core::{AgentBackend, AgentEvent, AgentOutcome, AgentSpec, Limits};
use wf_engine::{RunInput, Scheduler, parse_script, run_workflow};

const SOURCE: &str = include_str!("../../../assets/workflows/code-review.js");
#[derive(Clone)]
struct Config {
    empty: bool,
    findings: Vec<Value>,
    rounds: BTreeMap<u64, Vec<Value>>,
    votes: VecDeque<Option<bool>>,
    fail: Option<String>,
    usage: u64,
    scope_error: Option<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            empty: false,
            findings: vec![finding(1)],
            rounds: BTreeMap::new(),
            votes: VecDeque::new(),
            fail: None,
            usage: 1,
            scope_error: None,
        }
    }
}
fn finding(id: u64) -> Value {
    json!({"file":format!("src/file{id}.rs"),"line":3,"severity":"P1","category":"correctness","summary":format!("Bug {id}"),"failureScenario":"A zero input reaches an unchecked division and fails."})
}
struct Backend {
    config: Config,
    votes: Mutex<VecDeque<Option<bool>>>,
    requests: Mutex<Vec<AgentSpec>>,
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
            self.requests.lock().unwrap().push(spec);
            let response = if self.config.fail.as_deref() == Some(task) {
                None
            } else {
                match task {
                    "scope" => Some(
                        json!({"empty":self.config.empty,"files":["src/lib.rs"],"summary":"Fixture scope","error":self.config.scope_error}),
                    ),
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
                    kind: wf_core::FailureKind::Generic,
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
    });
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), budget)
            .unwrap()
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
async fn code_review_low_launches_scope_and_one_reviewer() {
    let (out, backend) = review(json!({"level":"low"}), Config::default(), None).await;
    assert_eq!(out.status, wf_core::RunStatus::Completed);
    assert_eq!(backend.requests.lock().unwrap().len(), 2);
    assert_eq!(out.result["findings"][0]["verdict"], "UNVERIFIED");
    assert_eq!(out.result["status"], "findings");
}
#[tokio::test]
async fn code_review_agent_counts_by_level() {
    for (level, count) in [
        ("low", 2),
        ("medium", 5),
        ("high", 7),
        ("xhigh", 10),
        ("max", 21),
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
        assert_eq!(requests[0].effort.as_deref(), Some("low"));
        assert!(
            requests[1..]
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
async fn code_review_empty_target_launches_one_agent() {
    let (out, backend) = review(
        json!({}),
        Config {
            empty: true,
            ..Config::default()
        },
        None,
    )
    .await;
    assert_eq!(backend.requests.lock().unwrap().len(), 1);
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
    assert_eq!(backend.requests.lock().unwrap().len(), 1);
    assert_eq!(out.result["status"], "incomplete");
    assert_eq!(out.result["coverage"]["stoppedBy"], "scope-error");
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
    assert_eq!(backend.requests.lock().unwrap().len(), 2);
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
        let (out, backend) = review(json!({"target":target}), Config::default(), None).await;
        assert!(
            matches!(out.status,wf_core::RunStatus::Failed {message} if message.contains("PR"))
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
    assert_eq!(backend.requests.lock().unwrap().len(), 11);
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
    assert_eq!(backend.requests.lock().unwrap().len(), 1);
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
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let config = codex_wf::runner::RunConfig::new(temp.path().into(), json!({}), None);
    let dir=codex_wf::commands::prepare_run(&root,"export const meta={name:'parent',description:'Child review'};return await workflow('code-review',{level:'low'});",&config).unwrap();
    let backend = Arc::new(Backend {
        config: Config::default(),
        votes: Mutex::new(VecDeque::new()),
        requests: Mutex::new(vec![]),
    });
    let out = codex_wf::runner::execute(dir, backend.clone())
        .await
        .unwrap();
    assert_eq!(out.result["level"], "low");
    assert_eq!(out.result["findings"][0]["verdict"], "UNVERIFIED");
    assert_eq!(backend.requests.lock().unwrap().len(), 2);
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
async fn code_review_xhigh_skips_critic_when_budget_stopped_in_pipeline() {
    let (out, _) = review(
        json!({"level":"xhigh"}),
        Config {
            usage: 1,
            ..Config::default()
        },
        Some(6),
    )
    .await;
    assert_eq!(out.result["coverage"]["stoppedBy"], "budget");
    assert_eq!(out.result["coverage"]["agents"], 9);
}
