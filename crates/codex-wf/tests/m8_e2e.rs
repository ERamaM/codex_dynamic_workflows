//! Three one-shot M8 native workflows; excluded from ordinary checks.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Authorized acceptance setup and assertions only.
use serde_json::{Value, json};
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentOutcome, AgentSpec, BackendRequest, HostAdminBackend,
    ModelDefaults, RunEvent,
};
static NATIVE_CALLS: AtomicUsize = AtomicUsize::new(0);

struct CappedBackend(wf_codex::CodexBackend);
impl HostAdminBackend for CappedBackend {
    fn manage(
        &self,
        request: BackendRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        self.0.manage(request)
    }
}

impl AgentBackend for CappedBackend {
    fn model_defaults(&self) -> Option<ModelDefaults> {
        self.0.model_defaults()
    }
    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>> {
        if NATIVE_CALLS
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < 20).then_some(n + 1)
            })
            .is_err()
        {
            return Box::pin(async {
                AgentOutcome::Failed {
                    reason: "M8 E2E native call cap 20 reached".into(),
                    kind: wf_core::FailureKind::Generic,
                    retryable: false,
                }
            });
        }
        self.0.run(spec, events, cancel)
    }
}
struct Case {
    root: PathBuf,
    cwd: PathBuf,
}
impl Case {
    fn new(name: &str) -> Self {
        assert_eq!(std::env::var("CODEX_WF_E2E").as_deref(), Ok("1"));
        let base = PathBuf::from(
            std::env::var_os("CODEX_WF_E2E_ROOT").expect("explicit disposable root required"),
        )
        .canonicalize()
        .unwrap();
        let home =
            PathBuf::from(std::env::var_os("CODEX_HOME").expect("temporary CODEX_HOME required"))
                .canonicalize()
                .unwrap();
        assert!(home.starts_with(&base) && home != base);
        let root = base.join(name);
        std::fs::create_dir(&root).expect("fresh one-shot case required");
        let cwd = root.join("project");
        std::fs::create_dir(&cwd).unwrap();
        Self { root, cwd }
    }
    async fn run(
        &self,
        source: &str,
        args: Value,
    ) -> (wf_store::RunDir, wf_engine::RunOutput, Vec<RunEvent>) {
        let config = codex_wf::runner::RunConfig::new(self.cwd.clone(), args, None);
        let dir =
            codex_wf::commands::prepare_run(&self.root.join("state"), source, &config).unwrap();
        codex_wf::commands::show_preview(&codex_wf::commands::preview(&dir, false).unwrap())
            .unwrap();
        let backend = Arc::new(CappedBackend(wf_codex::CodexBackend {
            program: wf_codex::resolve_codex(&wf_codex::Env::current()).unwrap(),
            cwd: self.cwd.clone(),
            run_dir: dir.path().into(),
        }));
        let version = backend.manage(BackendRequest::Version).await.unwrap();
        let before = NATIVE_CALLS.load(Ordering::SeqCst);
        let operation = codex_wf::runner::execute(dir.clone(), backend);
        tokio::pin!(operation);
        let mut timed_out = false;
        let output = tokio::select! {
            output=&mut operation=>output.unwrap(),
            ()=tokio::time::sleep(Duration::from_secs(240))=> {
                timed_out=true;
                let _=codex_wf::control::send(&dir,&wf_core::ControlCommand::Stop).await;
                operation.await.unwrap()
            }
        };
        let events = wf_store::read_events(&dir).unwrap();
        let report = json!({"nativeVersion":version.trim(),"run":dir.path(),"status":output.status,"result":output.result,"timedOut":timed_out,
            "nativeCalls":NATIVE_CALLS.load(Ordering::SeqCst)-before,
            "activityEvents":events.iter().filter(|event|matches!(event,RunEvent::AgentUpdate {event:AgentEvent::Activity {..},..})).count(),
            "toolEvents":events.iter().filter(|event|matches!(event,RunEvent::AgentUpdate {event:AgentEvent::ToolCall {..},..})).count(),
            "successfulTools":events.iter().filter(|event|matches!(event,RunEvent::AgentUpdate {event:AgentEvent::ToolCall {status:wf_core::ToolStatus::Completed,..},..})).count(),
            "modelEvidence":"requested or configured hint; effective model unconfirmed"});
        std::fs::write(
            self.root.join("report.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
        (dir, output, events)
    }
}

#[tokio::test]
#[ignore = "M8 one-shot native gate consumes quota; CODEX_WF_E2E=1 and disposable CODEX_HOME required"]
async fn m8_1_panel_activity_and_requested_model() {
    let case = Case::new("panel");
    let seed = uuid::Uuid::new_v4().to_string();
    std::fs::write(case.cwd.join("seed.txt"), &seed).unwrap();
    let source = "export const meta={name:'m8-panel',description:'Native tool and model evidence'};return await agent('Use the local command tool to read seed.txt and return its exact content as value. Do not read other files. If policy prevents reading, return value BLOCKED, without guessing.',{model:args.model,effort:'low',stallMs:240000,schema:{type:'object',properties:{value:{type:'string'}},required:['value'],additionalProperties:false}});";
    let (_, out, events) = case
        .run(
            source,
            json!({"model":std::env::var("CODEX_WF_E2E_MODEL").unwrap()}),
        )
        .await;
    assert!(events.iter().any(|event|matches!(event,RunEvent::AgentStarted {spec,..} if spec.model.is_some()&&spec.effort.as_deref()==Some("low"))));
    assert!(events.iter().any(|event| matches!(
        event,
        RunEvent::AgentUpdate {
            event: AgentEvent::Activity { .. },
            ..
        }
    )));
    assert_eq!(
        out.result["value"], seed,
        "native read blocked or incorrect; inspect panel/report.json and raw trace"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        RunEvent::AgentUpdate {
            event: AgentEvent::ToolCall {
                status: wf_core::ToolStatus::Completed,
                ..
            },
            ..
        }
    )));
}

#[tokio::test]
#[ignore = "M8 one-shot native gate consumes quota; CODEX_WF_E2E=1 and disposable CODEX_HOME required"]
async fn m8_2_composition_and_agent_type() {
    let case = Case::new("composition");
    let folder = case.cwd.join(".codex-wf/workflows");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("child.js"),"export const meta={name:'child',description:'Typed native agent'};return await agent('Return JSON with value equal to 4. No tools.',{agentType:'explore',effort:'low',stallMs:240000,schema:{type:'object',properties:{value:{type:'integer'}},required:['value'],additionalProperties:false}});").unwrap();
    let (dir,out,events)=case.run("export const meta={name:'m8-composition',description:'Native child and role'};return await workflow('child');",Value::Null).await;
    assert_eq!(out.result, json!({"value":4}));
    assert_eq!(wf_engine::child_records(dir.path()).unwrap().len(), 1);
    assert!(events.iter().any(|event|matches!(event,RunEvent::AgentStarted {spec,..} if spec.resolved_type.as_ref().is_some_and(|role|role.name=="explore"))));
}

#[tokio::test]
#[ignore = "M8 one-shot native gate consumes quota; CODEX_WF_E2E=1 and disposable CODEX_HOME required"]
async fn m8_3_review_low_finds_seeded_bug() {
    let case = Case::new("review");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&case.cwd)
            .args([
                "-c",
                "user.name=codex-wf-e2e",
                "-c",
                "user.email=codex-wf-e2e@example.invalid",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "--initial-branch=main"]);
    std::fs::write(case.cwd.join("math_utils.py"),"def average(values):\n    if not values:\n        return 0\n    return sum(values) / len(values)\n").unwrap();
    git(&["add", "math_utils.py"]);
    git(&["commit", "-m", "Seed baseline"]);
    std::fs::write(
        case.cwd.join("math_utils.py"),
        "def average(values):\n    return sum(values) / len(values)\n",
    )
    .unwrap();
    let (_, out, _) = case
        .run(
            codex_wf::embedded::CODE_REVIEW_WORKFLOW,
            json!({"level":"low"}),
        )
        .await;
    assert_eq!(
        out.result["status"], "findings",
        "native review unavailable/incomplete; inspect review/report.json and raw trace"
    );
    assert!(
        out.result["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| {
                let scenario = finding["failureScenario"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase();
                finding["file"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("math_utils.py"))
                    && finding["line"] == 2
                    && ["empty", "zero", "[]", "division", "vac", "cero"]
                        .iter()
                        .any(|word| scenario.contains(word))
            })
    );
}
