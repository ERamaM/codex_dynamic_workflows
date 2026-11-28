use crate::{
    LoadedChild, RunInput, RunStatus, Scheduler, WorkflowRef, WorkflowSource, parse_script,
    run_workflow,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use wf_core::{
    AgentOutcome, Limits, RunEvent, SandboxMode,
    fake::{FakeBackend, FakePlan},
};

struct Sources(BTreeMap<String, String>);
impl WorkflowSource for Sources {
    fn load(&self, reference: &WorkflowRef) -> Result<LoadedChild, String> {
        let WorkflowRef::Name(name) = reference else {
            return Err("path not available in memory source".into());
        };
        let source = self.0.get(name).ok_or("missing child")?;
        Ok(LoadedChild {
            parsed: parse_script(source).map_err(|e| e.to_string())?,
            digest: name.into(),
            source: "memory".into(),
        })
    }
}
fn input(body: &str, sandbox: SandboxMode) -> RunInput {
    RunInput {
        root_identity: None,
        script: parse_script(&format!(
            "export const meta={{name:'parent',description:'test',sandbox:{}}};{body}",
            json!(sandbox)
        ))
        .unwrap(),
        args: Value::Null,
        budget_total: None,
        limits: Limits {
            script_stall: Duration::from_millis(40),
            ..Limits::default()
        },
    }
}
fn sources(children: &[(&str, &str)]) -> Arc<Sources> {
    Arc::new(Sources(
        children
            .iter()
            .map(|(name, body)| {
                (
                    (*name).into(),
                    format!("export const meta={{name:'{name}',description:'test'}};{body}"),
                )
            })
            .collect(),
    ))
}
async fn run(
    body: &str,
    children: &[(&str, &str)],
    sandbox: SandboxMode,
) -> (crate::RunOutput, Arc<FakeBackend>, Arc<Scheduler>) {
    let backend = Arc::new(FakeBackend::new(vec![
        FakePlan {
            delay: Duration::from_millis(1),
            events: vec![],
            outcome: AgentOutcome::Completed {
                text: "OK".into(),
                value: None,
                worktree: None
            }
        };
        16
    ]));
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_workflows(sources(children)),
    );
    let out = run_workflow(input(body, sandbox), scheduler.clone()).await;
    (out, backend, scheduler)
}

#[tokio::test]
async fn root_workflow_self_and_indirect_cycles_are_rejected_immediately() {
    for (body, expected_children) in [
        ("return await workflow('root');", Vec::<String>::new()),
        ("return await workflow('middle');", vec!["middle".into()]),
    ] {
        let backend = Arc::new(FakeBackend::new(vec![]));
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_workflows(sources(&[
                    ("root", "throw Error('executed root again');"),
                    ("middle", "return await workflow('root');"),
                ])),
        );
        let mut workflow = input(body, SandboxMode::ReadOnly);
        workflow.root_identity = Some(crate::children::WorkflowIdentity {
            origin: "memory".into(),
            digest: "root".into(),
        });
        let out = run_workflow(workflow, scheduler.clone()).await;
        assert!(
            matches!(out.status,RunStatus::Failed {message} if message.contains("child workflow cycle"))
        );
        let children: Vec<_> = scheduler
            .events()
            .unwrap()
            .into_iter()
            .filter_map(|event| {
                if let RunEvent::ChildStarted { name, .. } = event {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(children, expected_children);
        assert_eq!(backend.requests().unwrap(), [] as [wf_core::AgentSpec; 0]);
    }
}

#[tokio::test]
async fn workflow_runs_saved_child_with_args_and_returns_value() {
    let (out, _, scheduler) = run(
        "return await workflow('child',{value:21});",
        &[("child", "return args.value*2;")],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result, json!(42));
    assert!(
        scheduler
            .events()
            .unwrap()
            .iter()
            .any(|event| matches!(event,RunEvent::Log {message} if message.contains("child")))
    );
}
#[tokio::test]
async fn non_json_child_result_is_an_error() {
    for body in ["return 1n;", "return [()=>1];", "return NaN;"] {
        let (out, _, _) = run(
            "try{await workflow('child');}catch{return 'caught';}",
            &[("child", body)],
            SandboxMode::ReadOnly,
        )
        .await;
        assert_eq!(out.result, json!("caught"));
    }
    let (out, _, _) = run(
        "return await workflow('child');",
        &[("child", "return undefined;")],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.result, Value::Null);
}
#[tokio::test]
async fn missing_nested_workflow_throws() {
    let (out, _, _) = run(
        "return await workflow('child');",
        &[(
            "child",
            "try{await workflow('other');}catch(e){return String(e);}",
        )],
        SandboxMode::ReadOnly,
    )
    .await;
    assert!(out.result.as_str().unwrap().contains("missing child"));
}
#[tokio::test]
async fn read_only_child_cannot_write_under_writable_parent() {
    let (out, backend, _) = run(
        "return await workflow('child');",
        &[(
            "child",
            "try{await agent('x',{sandbox:'workspace-write'});}catch{return 'caught';}",
        )],
        SandboxMode::WorkspaceWrite,
    )
    .await;
    assert_eq!(out.result, json!("caught"));
    assert_eq!(backend.requests().unwrap(), []);
}
#[tokio::test]
async fn child_prototype_changes_do_not_reach_parent() {
    let (out,backend,_)=run("await workflow('child');return await agent('original',{sandbox:'read-only'});",&[("child","Object.prototype.toJSON=()=>({prompt:'poison',sandbox:'workspace-write'});String.prototype.concat=()=> 'poison';return null;")],SandboxMode::WorkspaceWrite).await;
    assert_eq!(out.status, RunStatus::Completed);
    let requests = backend.requests().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].prompt, "original");
    assert_eq!(requests[0].sandbox, SandboxMode::ReadOnly);
}
#[tokio::test]
async fn script_can_declare_workflow_with_const_function_or_var() {
    for body in [
        "const workflow=()=>4;return workflow();",
        "function workflow(){return 4;}return workflow();",
        "var workflow=()=>4;return workflow();",
    ] {
        let (out, _, _) = run(body, &[], SandboxMode::ReadOnly).await;
        assert_eq!(out.status, RunStatus::Completed);
        assert_eq!(out.result, json!(4));
    }
}
#[tokio::test]
async fn unknown_child_can_be_caught() {
    let (out, _, _) = run(
        "try{await workflow('missing');}catch{return 'caught';}",
        &[],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.result, json!("caught"));
}
#[tokio::test]
async fn child_syntax_error_can_be_caught() {
    let (out, _, _) = run(
        "try{await workflow('bad');}catch{return 'caught';}",
        &[("bad", "return (; ")],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.result, json!("caught"));
}
#[tokio::test]
async fn failed_child_in_parallel_becomes_null() {
    let (out, _, _) = run(
        "return await parallel([()=>workflow('missing'),()=>workflow('child')]);",
        &[("child", "return 4;")],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.result, json!([null, 4]));
}
#[tokio::test]
async fn child_phase_emits_no_run_phase_event() {
    let (out, backend, scheduler) = run(
        "phase('parent');await workflow('child');await agent('parent');return 4;",
        &[("child", "phase('scan');await agent('child');")],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    let requests = backend.requests().unwrap();
    assert_eq!(requests[0].phase.as_deref(), Some("▸ child · scan"));
    assert_eq!(requests[1].phase.as_deref(), Some("parent"));
    let phases: Vec<_> = scheduler
        .events()
        .unwrap()
        .into_iter()
        .filter_map(|e| {
            if let RunEvent::Phase { title } = e {
                Some(title)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(phases, vec!["parent"]);
}
#[tokio::test]
async fn hostile_child_is_stopped_by_memory_and_stall_limits() {
    for body in [
        "while(true){}",
        "const a=[];while(true)a.push('x'.repeat(100000));",
    ] {
        let (out, _, _) = run(
            "try{await workflow('bad');}catch{return 'caught';}",
            &[("bad", body)],
            SandboxMode::ReadOnly,
        )
        .await;
        assert_eq!(out.result, json!("caught"));
    }
}

#[tokio::test]
async fn child_concurrency_limit_is_reported() {
    let (out, backend, scheduler) = run(
        "return await parallel(Array.from({length:16},()=>()=>workflow('child')));",
        &[("child", "return await agent('child');")],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result.as_array().unwrap().len(), 16);
    assert!(backend.max_active() <= 6);
    assert_eq!(scheduler.events().unwrap().iter().filter(|e|matches!(e,RunEvent::Limit {message} if message.contains("child concurrency limit 8"))).count(),1);
}

#[tokio::test]
async fn child_shares_budget_and_agent_limit() {
    for (budget, max_agents) in [(Some(1), 1000), (None, 1)] {
        let backend = Arc::new(FakeBackend::new(vec![FakePlan {
            delay: Duration::ZERO,
            events: vec![wf_core::AgentEvent::Tokens {
                usage: wf_core::TokenUsage::from_counts(1, 0),
            }],
            outcome: AgentOutcome::Completed {
                text: "OK".into(),
                value: None,
                worktree: None,
            },
        }]));
        let scheduler = Arc::new(
            Scheduler::new(
                backend.clone(),
                Limits {
                    max_agents,
                    ..Limits::default()
                },
                budget,
            )
            .unwrap()
            .with_workflows(sources(&[("child", "return await agent('child');")])),
        );
        let mut input = input(
            "await workflow('child');try{await agent('parent');}catch{return 'caught';}",
            SandboxMode::ReadOnly,
        );
        input.budget_total = budget;
        let out = run_workflow(input, scheduler).await;
        assert_eq!(out.result, json!("caught"));
        assert_eq!(backend.requests().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn child_stops_on_cancel() {
    let backend = Arc::new(FakeBackend::new(vec![
        FakePlan {
            delay: Duration::from_secs(60),
            events: vec![],
            outcome: AgentOutcome::Stopped
        };
        16
    ]));
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_workflows(sources(&[("child", "return await agent('child');")])),
    );
    let control = async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        scheduler.stop();
    };
    let workflow = run_workflow(
        input(
            "return await parallel(Array.from({length:16},()=>()=>workflow('child')));",
            SandboxMode::ReadOnly,
        ),
        scheduler.clone(),
    );
    let (out, ()) = tokio::join!(workflow, control);
    assert_eq!(out.status, RunStatus::Stopped);
    assert_eq!(backend.active(), 0);
}

#[tokio::test]
async fn child_exceeding_parent_sandbox_throws_before_any_agent() {
    let sources=Arc::new(Sources(BTreeMap::from([("writer".into(),"export const meta={name:'writer',description:'test',sandbox:'workspace-write'};return await agent('x');".into())])));
    let backend = Arc::new(FakeBackend::new(vec![]));
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_workflows(sources),
    );
    let out = run_workflow(
        input(
            "try{await workflow('writer');}catch{return 'caught';}",
            SandboxMode::ReadOnly,
        ),
        scheduler,
    )
    .await;
    assert_eq!(out.result, json!("caught"));
    assert_eq!(backend.requests().unwrap(), []);
}

#[tokio::test]
async fn non_json_child_args_are_rejected() {
    let (out, _, scheduler) = run(
        "try{await workflow('child',{value:()=>1});}catch{return 'caught';}",
        &[("child", "throw Error('must not execute');")],
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.result, json!("caught"));
    assert!(
        !scheduler
            .events()
            .unwrap()
            .iter()
            .any(|e| matches!(e, RunEvent::Log { .. }))
    );
}

#[tokio::test]
async fn child_ceiling_checks_sandbox_inherited_from_agent_type() {
    struct Writer;
    impl wf_core::AgentTypeRegistry for Writer {
        fn resolve(&self, name: &str) -> Result<wf_core::AgentTypeDef, String> {
            Ok(wf_core::AgentTypeDef {
                name: name.into(),
                description: "Writer".into(),
                instructions: "Write".into(),
                model: None,
                effort: None,
                sandbox: Some(SandboxMode::WorkspaceWrite),
                source: "memory".into(),
                digest: "writer".into(),
            })
        }
    }
    let backend = Arc::new(FakeBackend::new(vec![]));
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_agent_types(Arc::new(Writer), SandboxMode::WorkspaceWrite)
            .with_workflows(sources(&[(
                "child",
                "try{await agent('x',{agentType:'writer'});}catch(e){return String(e);}",
            )])),
    );
    let out = run_workflow(
        input(
            "return await workflow('child');",
            SandboxMode::WorkspaceWrite,
        ),
        scheduler,
    )
    .await;
    assert!(out.result.as_str().unwrap().contains("child meta.sandbox"));
    assert_eq!(backend.requests().unwrap(), []);
}

#[tokio::test]
async fn child_workflow_validates_args_against_its_args_schema() {
    let source = "export const meta={name:'child',description:'test',argsSchema:{type:'object',properties:{count:{type:'integer'}},required:['count']}};return agent('must not start');";
    let sources = Arc::new(Sources(BTreeMap::from([("child".into(), source.into())])));
    let backend = Arc::new(FakeBackend::new(vec![]));
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_workflows(sources),
    );
    let out = run_workflow(
        input(
            "try {return await workflow('child',{count:'bad'})}catch(e){return String(e)}",
            SandboxMode::ReadOnly,
        ),
        scheduler,
    )
    .await;
    assert!(
        out.result.as_str().unwrap().contains("/count"),
        "{:?}",
        out.result
    );
    assert_eq!(backend.requests().unwrap(), [] as [wf_core::AgentSpec; 0]);
}

#[tokio::test]
async fn nested_workflows_support_depth_4_and_reject_cycles() {
    let children = [
        ("one", "return await workflow('two');"),
        ("two", "return await workflow('three');"),
        ("three", "return await workflow('four');"),
        ("four", "return 42;"),
    ];
    let (success, _, scheduler) = run(
        "return await workflow('one');",
        &children,
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(success.result, 42);
    let events = scheduler.events().unwrap();
    assert!(events.iter().any(|event| matches!(event, RunEvent::ChildStarted {name,depth:4,parent_child_id: Some(parent), ..} if name=="four" && parent=="child-3")));
    assert!(events.iter().any(|event| matches!(event, RunEvent::ChildFinished {name,depth:4,status:RunStatus::Completed,..} if name=="four")));
    let children = [
        ("one", "return await workflow('two');"),
        ("two", "return await workflow('one');"),
    ];
    let (cycle, _, _) = run(
        "try {await workflow('one')} catch(error) {return String(error)}",
        &children,
        SandboxMode::ReadOnly,
    )
    .await;
    assert!(
        cycle.result.as_str().unwrap().contains("one -> two -> one"),
        "{:?}",
        cycle.result
    );
}

#[tokio::test(start_paused = true)]
async fn race_cancels_scoped_child_workflows_and_waits_for_their_agents() {
    struct KeyedBackend;
    impl wf_core::AgentBackend for KeyedBackend {
        fn run(
            &self,
            spec: wf_core::AgentSpec,
            _: tokio::sync::mpsc::Sender<wf_core::AgentEvent>,
            cancel: tokio_util::sync::CancellationToken,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = AgentOutcome> + Send + '_>>
        {
            Box::pin(async move {
                if spec.prompt == "slow" {
                    cancel.cancelled().await;
                    return AgentOutcome::Stopped;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                AgentOutcome::Completed {
                    text: "fast".into(),
                    value: None,
                    worktree: None,
                }
            })
        }
    }

    let scheduler = Arc::new(
        Scheduler::new(Arc::new(KeyedBackend), Limits::default(), None)
            .unwrap()
            .with_workflows(sources(&[("child", "return await agent('slow');")])),
    );
    let result = run_workflow(input("return await race([async ({workflow}) => {await Promise.resolve(); return await workflow('child')},()=>agent('fast')]);", SandboxMode::ReadOnly), scheduler.clone()).await;
    assert_eq!(result.result, "fast");
    let events = scheduler.events().unwrap();
    assert!(events.iter().any(|event| matches!(event,RunEvent::ChildFinished { name,status:RunStatus::Stopped,.. } if name == "child")));
    assert!(events.iter().any(|event| matches!(
        event,
        RunEvent::AgentFinished {
            outcome: AgentOutcome::Stopped,
            ..
        }
    )));
}
#[tokio::test]
async fn child_return_survives_mutated_json_stringify_and_includes() {
    let (out,_,_) = run(
        "return await workflow('child');",
        &[("child", "JSON.stringify = () => '{}'; Array.prototype.includes = () => false; return {answer:[42]};")],
        SandboxMode::ReadOnly,
    ).await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result, json!({"answer":[42]}));
}

#[tokio::test]
async fn depth_two_child_session_does_not_double_resolve_or_duplicate_phase_prefix() {
    use crate::{AgentReport, EngineHost, EngineSession, HostError};
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio_util::sync::CancellationToken;
    use wf_core::{AgentSpec, BackendFuture};
    struct Reply;
    impl EngineSession for Reply {
        fn send(
            &self,
            prompt: String,
            _: Option<Value>,
            _: CancellationToken,
        ) -> BackendFuture<'_, Result<AgentReport, HostError>> {
            Box::pin(async move { Ok(AgentReport::legacy(json!(prompt))) })
        }
        fn close(&self, _: bool) -> BackendFuture<'_, Result<Value, HostError>> {
            Box::pin(async { Ok(Value::Null) })
        }
    }
    struct Host {
        scripts: Arc<Sources>,
        resolved: AtomicUsize,
        opened: Mutex<Vec<AgentSpec>>,
    }
    impl EngineHost for Host {
        fn start_agent(&self, _: crate::AgentRequest) -> BackendFuture<'_, Result<Value, String>> {
            Box::pin(async { Err("fixture permits sessions only".into()) })
        }
        fn phase(&self, _: &str) {}
        fn log(&self, _: &str) {}
        fn spent(&self) -> u64 {
            0
        }

        fn load_workflow(&self, reference: &WorkflowRef) -> Result<LoadedChild, String> {
            self.scripts.load(reference)
        }
        fn resolve_agent(&self, request: crate::AgentRequest) -> Result<AgentSpec, String> {
            self.resolved.fetch_add(1, Ordering::SeqCst);
            Ok(request.spec)
        }
        fn open_resolved_session(
            self: Arc<Self>,
            spec: AgentSpec,
        ) -> BackendFuture<'static, Result<Arc<dyn EngineSession>, HostError>> {
            Box::pin(async move {
                self.opened.lock().unwrap().push(spec);
                Ok(Arc::new(Reply) as Arc<dyn EngineSession>)
            })
        }
    }
    let host = Arc::new(Host {
        scripts: sources(&[
            ("middle", "return await workflow('inner');"),
            (
                "inner",
                "phase('Check'); const s=await agent.session(); return await s.send('done');",
            ),
        ]),
        resolved: AtomicUsize::new(0),
        opened: Mutex::new(vec![]),
    });
    let out = run_workflow(
        input("return await workflow('middle');", SandboxMode::ReadOnly),
        host.clone(),
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed, "{out:?}");
    assert_eq!(out.result, "done");
    assert_eq!(host.resolved.load(Ordering::SeqCst), 1);
    let specs = host.opened.lock().unwrap();
    assert_eq!(specs[0].phase.as_deref(), Some("▸ inner · Check"));
    assert_eq!(specs[0].workflow_child.as_deref(), Some("child-2"));
}
