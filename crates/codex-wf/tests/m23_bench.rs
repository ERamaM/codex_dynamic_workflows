//! Opt-in M23 offline benchmark. It never starts Codex, processes or network I/O.
#![allow(clippy::unwrap_used, clippy::panic)] // Offline benchmark fixtures and assertions only.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use wf_core::{
    AgentEvent, AgentOutcome, EventSink, HostRead, Limits, RunEvent, RunStatus,
    fake::{FakeBackend, FakePlan},
};
use wf_engine::{
    EngineHost, ParsedScript, RepoFuture, RepoProvider, RepoRequest, ReusePolicy, RunInput,
    Scheduler, parse_script, run_workflow,
};
use wf_store::JournalEntry;

const OPT_IN_ENV: &str = "CODEX_WF_BENCH";
const CASE_ENV: &str = "CODEX_WF_BENCH_CASE";
const SERIES_ENV: &str = "CODEX_WF_BENCH_SERIES";
const RESULT_PREFIX: &str = "M23_BENCH_RESULT ";
const WARMUP_RUNS: usize = 1;
const MEASURED_RUNS: usize = 10;
const PARALLEL_AGENTS: usize = 20;
const CANCEL_AGENTS: usize = 16;
const REPLAY_ITEMS: usize = 4096;
const REPLAY_FILES: usize = 4;
const DEFAULT_READ_BYTES: usize = 262_144;
const PLAN_EVENTS: usize = 8;
const CANCEL_DELAY: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaseKind {
    Parallel { concurrency: usize },
    Cancel { concurrency: usize },
    Replay,
}

#[derive(Debug, Clone, Copy)]
struct BenchCase {
    name: &'static str,
    kind: CaseKind,
}

const CASES: [BenchCase; 5] = [
    BenchCase {
        name: "concurrency-1",
        kind: CaseKind::Parallel { concurrency: 1 },
    },
    BenchCase {
        name: "concurrency-6",
        kind: CaseKind::Parallel { concurrency: 6 },
    },
    BenchCase {
        name: "concurrency-16",
        kind: CaseKind::Parallel { concurrency: 16 },
    },
    BenchCase {
        name: "cancel-16",
        kind: CaseKind::Cancel { concurrency: 16 },
    },
    BenchCase {
        name: "replay-4096",
        kind: CaseKind::Replay,
    },
];

struct Prepared {
    case: BenchCase,
    script: ParsedScript,
    limits: Limits,
    plans: Vec<FakePlan>,
    journal: Vec<JournalEntry>,
    expected_terminal: usize,
}

#[derive(Debug, Clone, Copy)]
struct TerminalSummary {
    expected: usize,
    observed: usize,
    losses: usize,
}

#[derive(Debug, Default)]
struct TerminalSink {
    started: Mutex<Vec<String>>,
    finished: Mutex<Vec<(String, AgentOutcome)>>,
}

impl TerminalSink {
    fn summary(&self, expected: usize) -> Result<TerminalSummary, String> {
        let started = self
            .started
            .lock()
            .map_err(|_| "terminal started lock poisoned".to_string())?;
        let finished = self
            .finished
            .lock()
            .map_err(|_| "terminal finished lock poisoned".to_string())?;
        let started_ids: BTreeSet<&String> = started.iter().collect();
        let finished_ids: BTreeSet<&String> = finished.iter().map(|(id, _)| id).collect();
        let unmatched = started_ids.symmetric_difference(&finished_ids).count();
        let duplicate_started = started.len().saturating_sub(started_ids.len());
        let duplicate_finished = finished.len().saturating_sub(finished_ids.len());
        let missing = expected.saturating_sub(finished_ids.len());
        let extra = finished_ids.len().saturating_sub(expected);
        let losses = missing + extra + unmatched + duplicate_started + duplicate_finished;
        Ok(TerminalSummary {
            expected,
            observed: finished.len(),
            losses,
        })
    }

    fn all_stopped(&self) -> Result<bool, String> {
        let finished = self
            .finished
            .lock()
            .map_err(|_| "terminal finished lock poisoned".to_string())?;
        Ok(finished
            .iter()
            .all(|(_, outcome)| matches!(outcome, AgentOutcome::Stopped)))
    }
}

impl EventSink for TerminalSink {
    fn emit(&self, event: &RunEvent) -> Result<(), String> {
        match event {
            RunEvent::AgentStarted { id, .. } => self
                .started
                .lock()
                .map_err(|_| "terminal started lock poisoned".to_string())?
                .push(id.clone()),
            RunEvent::AgentFinished { id, outcome } => self
                .finished
                .lock()
                .map_err(|_| "terminal finished lock poisoned".to_string())?
                .push((id.clone(), outcome.clone())),
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Sample {
    elapsed_ms: f64,
    terminal: TerminalSummary,
    max_active: usize,
}

fn completed_outcome() -> AgentOutcome {
    AgentOutcome::Completed {
        text: "ok".into(),
        value: None,
        worktree: None,
    }
}

fn make_plan(delay: Duration) -> FakePlan {
    FakePlan {
        delay,
        events: vec![AgentEvent::Heartbeat; PLAN_EVENTS],
        outcome: completed_outcome(),
    }
}

fn parallel_source(agents: usize) -> String {
    format!(
        "export const meta={{name:'m23bench',description:'offline benchmark'}}; \
         return await parallel(Array.from({{length:{agents}}},(_,i)=>()=>agent('bench-'+i)));"
    )
}

fn replay_source(items: usize) -> String {
    format!(
        "export const meta={{name:'m23bench',description:'offline benchmark'}}; \
         const values=[]; \
         for (let i=0;i<{items};i++) {{ \
           const value=await repo.read('recorded-'+(i%{REPLAY_FILES})+'.txt'); \
           if (value.content!=='recorded-'+i) throw new Error('replay mismatch at '+i); \
           values.push(value.content); \
         }} \
         return values.length;"
    )
}

fn digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Sha256::digest(bytes)
        .iter()
        .flat_map(|byte| {
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 0x0f)]),
            ]
        })
        .collect()
}

fn synthetic_replay_journal(items: usize) -> Result<Vec<JournalEntry>, String> {
    let mut entries = Vec::with_capacity(items);
    for index in 0..items {
        let path = format!("recorded-{}.txt", index % REPLAY_FILES);
        let request = RepoRequest::Read {
            path,
            max_bytes: DEFAULT_READ_BYTES,
            start_line: None,
            end_line: None,
        };
        let key = digest(&serde_json::to_vec(&request).map_err(|error| error.to_string())?);
        let result: Result<Value, String> = Ok(json!({"content": format!("recorded-{index}")}));
        let sha256 = digest(&serde_json::to_vec(&result).map_err(|error| error.to_string())?);
        let occurrence = u32::try_from(index / REPLAY_FILES + 1)
            .map_err(|_| "replay occurrence overflow".to_string())?;
        entries.push(JournalEntry::HostRead {
            seq: u64::try_from(index + 1).map_err(|_| "replay sequence overflow".to_string())?,
            read: HostRead {
                key,
                occurrence,
                sha256,
                result,
            },
        });
    }
    Ok(entries)
}

fn prepare(case: BenchCase) -> Result<Prepared, String> {
    let (source, limits, expected_terminal, plans) = match case.kind {
        CaseKind::Parallel { concurrency } => (
            parallel_source(PARALLEL_AGENTS),
            Limits {
                max_concurrent: concurrency,
                max_agents: PARALLEL_AGENTS,
                ..Limits::default()
            },
            PARALLEL_AGENTS,
            vec![make_plan(Duration::from_millis(5)); PARALLEL_AGENTS],
        ),
        CaseKind::Cancel { concurrency } => (
            parallel_source(CANCEL_AGENTS),
            Limits {
                max_concurrent: concurrency,
                max_agents: CANCEL_AGENTS,
                ..Limits::default()
            },
            CANCEL_AGENTS,
            vec![make_plan(CANCEL_DELAY); CANCEL_AGENTS],
        ),
        CaseKind::Replay => (
            replay_source(REPLAY_ITEMS),
            Limits {
                max_concurrent: 16,
                max_items: REPLAY_ITEMS,
                ..Limits::default()
            },
            0,
            vec![],
        ),
    };
    let script = parse_script(&source).map_err(|error| error.to_string())?;
    let journal = if matches!(case.kind, CaseKind::Replay) {
        synthetic_replay_journal(REPLAY_ITEMS)?
    } else {
        Vec::new()
    };
    Ok(Prepared {
        case,
        script,
        limits,
        plans,
        journal,
        expected_terminal,
    })
}

#[derive(Debug, Default)]
struct FailingRepo {
    calls: AtomicUsize,
}

impl RepoProvider for FailingRepo {
    fn read(&self, _request: RepoRequest) -> RepoFuture<'_> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move { Err(format!("unexpected live repository read #{call}")) })
    }
}

fn run_input(prepared: &Prepared) -> RunInput {
    RunInput {
        root_identity: None,
        script: prepared.script.clone(),
        args: Value::Null,
        budget_total: None,
        limits: prepared.limits.clone(),
    }
}

async fn run_parallel(prepared: &Prepared) -> Result<Sample, String> {
    let backend = Arc::new(FakeBackend::new(prepared.plans.clone()));
    let sink = Arc::new(TerminalSink::default());
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), prepared.limits.clone(), None)?.with_sink(sink.clone()),
    );
    let started = Instant::now();
    let output = run_workflow(run_input(prepared), scheduler).await;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    if output.status != RunStatus::Completed {
        return Err(format!("parallel case failed: {:?}", output.status));
    }
    let results = output
        .result
        .as_array()
        .ok_or_else(|| "parallel result is not an array".to_string())?;
    if results.len() != PARALLEL_AGENTS {
        return Err(format!("parallel returned {} items", results.len()));
    }
    let requests = backend.requests()?;
    if requests.len() != PARALLEL_AGENTS {
        return Err(format!("parallel launched {} agents", requests.len()));
    }
    let CaseKind::Parallel { concurrency } = prepared.case.kind else {
        return Err("parallel runner received another case".into());
    };
    let max_active = backend.max_active();
    if max_active != concurrency {
        return Err(format!(
            "parallel max_active {max_active} != concurrency {concurrency}"
        ));
    }
    let terminal = sink.summary(prepared.expected_terminal)?;
    if terminal.losses != 0 {
        return Err(format!("parallel terminal event losses: {terminal:?}"));
    }
    Ok(Sample {
        elapsed_ms,
        terminal,
        max_active,
    })
}

async fn wait_until_all_active(backend: &FakeBackend, agents: usize) -> Result<(), String> {
    for _ in 0..100_000 {
        if backend.active() == agents && backend.requests()?.len() == agents {
            return Ok(());
        }
        tokio::task::yield_now().await;
    }
    Err(format!(
        "only {} of {agents} agents became active",
        backend.active()
    ))
}

async fn run_cancel_local(prepared: &Prepared) -> Result<Sample, String> {
    let backend = Arc::new(FakeBackend::new(prepared.plans.clone()));
    let sink = Arc::new(TerminalSink::default());
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), prepared.limits.clone(), None)?.with_sink(sink.clone()),
    );
    let host: Arc<dyn EngineHost> = scheduler.clone();
    let input = run_input(prepared);
    let task = tokio::task::spawn_local(async move { run_workflow(input, host).await });
    wait_until_all_active(&backend, CANCEL_AGENTS).await?;
    let started = Instant::now();
    scheduler.stop();
    let output = task.await.map_err(|error| error.to_string())?;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    if output.status != RunStatus::Stopped {
        return Err(format!("cancel case returned {:?}", output.status));
    }
    if backend.active() != 0 {
        return Err(format!("cancel left {} agents active", backend.active()));
    }
    let terminal = sink.summary(prepared.expected_terminal)?;
    if terminal.losses != 0 {
        return Err(format!("cancel terminal event losses: {terminal:?}"));
    }
    if !sink.all_stopped()? {
        return Err("cancel case produced a non-stopped terminal outcome".into());
    }
    Ok(Sample {
        elapsed_ms,
        terminal,
        max_active: backend.max_active(),
    })
}

async fn run_cancel(prepared: &Prepared) -> Result<Sample, String> {
    let local = tokio::task::LocalSet::new();
    local.run_until(run_cancel_local(prepared)).await
}

async fn run_replay(prepared: &Prepared) -> Result<Sample, String> {
    let backend = Arc::new(FakeBackend::new(vec![]));
    let repo = Arc::new(FailingRepo::default());
    let sink = Arc::new(TerminalSink::default());
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), prepared.limits.clone(), None)?
            .with_sink(sink.clone())
            .with_repo_provider(repo.clone())
            .with_reuse(ReusePolicy::from_journal(&prepared.journal)?)?,
    );
    let started = Instant::now();
    let output = run_workflow(run_input(prepared), scheduler).await;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    if output.status != RunStatus::Completed {
        return Err(format!("replay case failed: {:?}", output.status));
    }
    if output.result != json!(REPLAY_ITEMS) {
        return Err(format!("replay returned {} items", output.result));
    }
    if !backend.requests()?.is_empty() || backend.max_active() != 0 {
        return Err("replay case launched an agent".into());
    }
    if repo.calls.load(Ordering::SeqCst) != 0 {
        return Err("replay case made a live repository read".into());
    }
    let terminal = sink.summary(prepared.expected_terminal)?;
    if terminal.losses != 0 {
        return Err(format!("replay terminal event losses: {terminal:?}"));
    }
    Ok(Sample {
        elapsed_ms,
        terminal,
        max_active: 0,
    })
}

async fn run_once(prepared: &Prepared) -> Result<Sample, String> {
    match prepared.case.kind {
        CaseKind::Parallel { .. } => run_parallel(prepared).await,
        CaseKind::Cancel { .. } => run_cancel(prepared).await,
        CaseKind::Replay => run_replay(prepared).await,
    }
}

fn case_metadata(case: BenchCase) -> (usize, Option<usize>, Value) {
    match case.kind {
        CaseKind::Parallel { concurrency } => (PARALLEL_AGENTS, Some(concurrency), Value::Null),
        CaseKind::Cancel { concurrency } => (CANCEL_AGENTS, Some(concurrency), Value::Null),
        CaseKind::Replay => (0, None, json!(REPLAY_ITEMS)),
    }
}

async fn run_case(case: BenchCase, series: u64) -> Result<Value, String> {
    let prepared = prepare(case)?;
    let warmup = run_once(&prepared).await?;
    let mut samples = Vec::with_capacity(MEASURED_RUNS);
    let mut max_active = warmup.max_active;
    let mut terminal_observed = warmup.terminal.observed;
    let mut terminal_losses = warmup.terminal.losses;
    for _ in 0..MEASURED_RUNS {
        let sample = run_once(&prepared).await?;
        samples.push(sample.elapsed_ms);
        max_active = max_active.max(sample.max_active);
        terminal_observed = terminal_observed.min(sample.terminal.observed);
        terminal_losses += sample.terminal.losses;
    }
    if terminal_losses != 0 {
        return Err(format!(
            "{} lost {terminal_losses} terminal events",
            case.name
        ));
    }
    let (agents, concurrency, replay_items) = case_metadata(case);
    let metric = match case.kind {
        CaseKind::Cancel { .. } => "cancel_ms",
        CaseKind::Parallel { .. } | CaseKind::Replay => "elapsed_ms",
    };
    Ok(json!({
        "case": case.name,
        "series": series,
        "metric": metric,
        "warmup_runs": WARMUP_RUNS,
        "repetitions": MEASURED_RUNS,
        "warmup_ms": warmup.elapsed_ms,
        "samples_ms": samples,
        "agents": agents,
        "concurrency": concurrency,
        "max_active": max_active,
        "replay_items": replay_items,
        "terminal_expected": warmup.terminal.expected,
        "terminal_observed": terminal_observed,
        "terminal_losses": terminal_losses,
    }))
}

fn select_cases(selected: &str) -> Result<Vec<BenchCase>, String> {
    if selected == "all" {
        return Ok(CASES.to_vec());
    }
    let case = CASES
        .iter()
        .copied()
        .find(|case| case.name == selected)
        .ok_or_else(|| format!("unknown benchmark case: {selected}"))?;
    Ok(vec![case])
}

async fn bench_main() -> Result<(), String> {
    if env::var(OPT_IN_ENV).as_deref() != Ok("1") {
        println!("M23_BENCH_SKIPPED: set {OPT_IN_ENV}=1 to run the offline benchmark");
        return Ok(());
    }
    let selected = env::var(CASE_ENV).unwrap_or_else(|_| "all".into());
    let series = match env::var(SERIES_ENV) {
        Ok(raw) => raw
            .parse::<u64>()
            .map_err(|error| format!("invalid {SERIES_ENV}: {error}"))?,
        Err(_) => 1,
    };
    for case in select_cases(&selected)? {
        let value = run_case(case, series).await?;
        let encoded = serde_json::to_string(&value).map_err(|error| error.to_string())?;
        println!("{RESULT_PREFIX}{encoded}");
    }
    Ok(())
}

#[tokio::test]
async fn m23_bench() {
    if let Err(error) = bench_main().await {
        panic!("{error}");
    }
}
