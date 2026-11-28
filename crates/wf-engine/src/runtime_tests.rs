use crate::{EngineHost, RunInput, RunStatus, parse_script, run_workflow};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use wf_core::Limits;

#[derive(Default)]
struct Host {
    calls: Mutex<Vec<String>>,
    logs: Mutex<Vec<String>>,
    phases: Mutex<Vec<String>>,
    failures: Mutex<usize>,
}

impl EngineHost for Host {
    fn load_workflow(&self, _: &crate::WorkflowRef) -> Result<crate::LoadedChild, String> {
        *self.failures.lock().unwrap() += 1;
        Err("workflow not found".into())
    }

    fn start_agent(
        &self,
        request: crate::AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        Box::pin(async move {
            let spec = request.spec;
            self.calls.lock().unwrap().push(spec.prompt.clone());
            if spec.prompt == "slow" {
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            if spec.prompt == "fast" {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            if spec.prompt == "fail" {
                return Ok(Value::Null);
            }
            if spec.schema.is_some() {
                return Ok(json!({"ok":true}));
            }
            if spec.isolation.is_some() {
                return Ok(
                    json!({"result":spec.prompt,"worktree":{"path":"tree","branch":"test","changed":false}}),
                );
            }
            Ok(json!(spec.prompt))
        })
    }
    fn phase(&self, title: &str) {
        self.phases.lock().unwrap().push(title.into());
    }
    fn log(&self, message: &str) {
        self.logs.lock().unwrap().push(message.into());
    }
    fn spent(&self) -> u64 {
        7
    }
}

async fn run(body: &str) -> crate::RunOutput {
    run_with_host(body, Arc::new(Host::default())).await
}

async fn run_with_host(body: &str, host: Arc<Host>) -> crate::RunOutput {
    run_with_stall(body, host, Duration::from_secs(2)).await
}

async fn run_with_stall(body: &str, host: Arc<Host>, script_stall: Duration) -> crate::RunOutput {
    let script = parse_script(&format!(
        "export const meta={{name:'test',description:'Test'}}; {body}"
    ))
    .unwrap();
    let limits = Limits {
        script_stall,
        ..Limits::default()
    };
    run_workflow(
        RunInput {
            root_identity: None,
            script,
            args: json!({"x":42}),
            budget_total: Some(20),
            limits,
        },
        host,
    )
    .await
}

#[tokio::test]
async fn top_level_return_and_args_and_budget() {
    let out = run("return [args.x,budget.total,budget.spent(),budget.remaining()];").await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result, json!([42, 20, 7, 13]));
}

#[tokio::test]
async fn parallel_returns_null_for_failures_and_keeps_order() {
    let out = run(
        "return await parallel([()=>agent('slow'),()=>{throw Error('bad')},()=>agent('fast')]);",
    )
    .await;
    assert_eq!(out.result, json!(["slow", null, "fast"]));
}

#[tokio::test]
async fn pipeline_does_not_wait_between_items() {
    let out = run("const order=[]; const result=await pipeline(['slow','fast'], (prev)=>agent(prev), (prev,item,i)=>{ order.push(item); return [prev,item,i]; }); return {result,order};").await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result["order"], json!(["fast", "slow"]));
    assert_eq!(
        out.result["result"],
        json!([["slow", "slow", 0], ["fast", "fast", 1]])
    );
}

#[tokio::test]
async fn pipeline_failed_stage_gives_null_and_skips_rest() {
    let out = run("let calls=0; const result=await pipeline([1,2],(v)=>{if(v===1)throw Error('bad');return v;},(v)=>{calls++;return v*2;});return {result,calls};").await;
    assert_eq!(out.result, json!({"result":[null,4],"calls":1}));
}

#[tokio::test]
async fn configured_list_limit_rejects_before_starting_agents() {
    for body in [
        "return await parallel([()=>agent('one'),()=>agent('two')]);",
        "return await pipeline(['one','two'], value=>agent(value));",
    ] {
        let host = Arc::new(Host::default());
        let script = parse_script(&format!(
            "export const meta={{name:'limit',description:'Test'}}; {body}"
        ))
        .unwrap();
        let out = run_workflow(
            RunInput {
                root_identity: None,
                script,
                args: Value::Null,
                budget_total: None,
                limits: Limits {
                    max_items: 1,
                    ..Limits::default()
                },
            },
            host.clone(),
        )
        .await;
        assert!(matches!(out.status, RunStatus::Failed { message } if message.contains("1 items")));
        assert!(host.calls.lock().unwrap().is_empty());
        assert!(
            host.logs
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.contains("1 items"))
        );
    }
}

#[tokio::test]
async fn list_above_4096_is_an_explicit_error() {
    for body in [
        "return await parallel(Array(4097).fill(()=>1));",
        "return await pipeline(Array(4097).fill(1),x=>x);",
    ] {
        let out = run(body).await;
        assert!(matches!(out.status, RunStatus::Failed{message} if message.contains("4096")));
    }
}

#[tokio::test]
async fn caught_list_limit_still_appears_in_run_log() {
    let host = Arc::new(Host::default());
    let script=parse_script("export const meta={name:'limit',description:'Test'};try{await parallel(Array(4097).fill(()=>1));}catch{}return 'handled';").unwrap();
    let out = run_workflow(
        RunInput {
            root_identity: None,
            script,
            args: Value::Null,
            budget_total: None,
            limits: Limits::default(),
        },
        host.clone(),
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    assert!(
        host.logs
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.contains("4096"))
    );
}

#[tokio::test]
async fn schema_result_returns_object() {
    let out = run("return await agent('review',{schema:{type:'object'}});").await;
    assert_eq!(out.result, json!({"ok":true}));
}

#[tokio::test]
async fn agent_above_meta_sandbox_throws_even_via_host_function() {
    let out = run(
        "meta.sandbox='workspace-write';return await agent('write',{sandbox:'workspace-write'});",
    )
    .await;
    assert!(matches!(out.status,RunStatus::Failed{message} if message.contains("sandbox")));
}

#[tokio::test]
async fn blocks_date_now_random_and_argless_date() {
    for body in [
        "return Date.now();",
        "return Math.random();",
        "return new Date();",
        "return Date();",
        "return new Date.prototype.constructor();",
    ] {
        assert!(
            matches!(run(body).await.status, RunStatus::Failed { .. }),
            "{body}"
        );
    }
    assert_eq!(run("return new Date(0).getTime();").await.result, json!(0));
}

#[tokio::test]
async fn no_ambient_capabilities() {
    let out=run("return [typeof require,typeof process,typeof fetch,typeof setTimeout,typeof std,typeof os];").await;
    assert_eq!(
        out.result,
        json!([
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined"
        ])
    );
}

#[tokio::test]
async fn script_runs_in_strict_mode_matching_parse_script() {
    let out = run("return typeof this;").await;
    assert_eq!(out.result, json!("undefined"));
}

#[tokio::test]
async fn workflow_result_rejects_non_json_values() {
    let out = run("return { invalid: Infinity };").await;
    assert!(matches!(out.status, RunStatus::Failed { .. }));
}

#[tokio::test]
async fn workflow_result_uses_host_serializer() {
    let out =
        run("JSON.stringify = () => { throw Error('custom serializer'); }; return {answer: 4};")
            .await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result, json!({"answer": 4}));
}

#[tokio::test]
async fn oversized_log_and_phase_are_bounded() {
    let host = Arc::new(Host::default());
    let out = run_with_host(
        "log('あ'.repeat(3200)); phase('あ'.repeat(100));",
        host.clone(),
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    let logs = host.logs.lock().unwrap();
    assert!(logs[0].len() <= 8192 && logs[0].ends_with("[truncated]"));
    let phases = host.phases.lock().unwrap();
    assert!(phases[0].len() <= 256 && phases[0].ends_with("[truncated]"));
}

#[tokio::test]
async fn many_consecutive_host_errors_fail_the_run() {
    let host = Arc::new(Host::default());
    let out = run_with_host(
        "for (let i = 0; i < 300; i++) { try { await workflow('absent'); } catch {} }",
        host.clone(),
    )
    .await;
    assert!(matches!(out.status, RunStatus::Failed { .. }));
    assert!(*host.failures.lock().unwrap() <= 256);
}

#[tokio::test]
async fn out_of_range_stall_ms_is_rejected_before_backend() {
    let host = Arc::new(Host::default());
    let out = run_with_host("return await agent('short', {stallMs: 999});", host.clone()).await;
    assert!(matches!(out.status, RunStatus::Failed { message } if message.contains("stallMs")));
    assert!(host.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stops_infinite_loop() {
    let out = run_with_stall(
        "while(true){}",
        Arc::new(Host::default()),
        Duration::from_millis(40),
    )
    .await;
    assert!(matches!(out.status, RunStatus::Failed { message } if message.contains("interrupt")));
}

#[tokio::test]
async fn worktree_result_has_result_and_worktree() {
    let script=parse_script("export const meta={name:'tree',description:'Test',sandbox:'workspace-write'};return await agent('edit',{isolation:'worktree'});").unwrap();
    let out = run_workflow(
        RunInput {
            root_identity: None,
            script,
            args: Value::Null,
            budget_total: None,
            limits: Limits::default(),
        },
        Arc::new(Host::default()),
    )
    .await;
    assert_eq!(
        out.result,
        json!({"result":"edit","worktree":{"path":"tree","branch":"test","changed":false}})
    );
}

#[tokio::test]
async fn stops_memory_exhaustion() {
    let script=parse_script("export const meta={name:'memory',description:'Test'};const a=[];while(true){a.push(new Array(100000).fill(42));}").unwrap();
    let input = RunInput {
        root_identity: None,
        script,
        args: Value::Null,
        budget_total: None,
        limits: Limits {
            script_memory: 8 * 1024 * 1024,
            script_stall: Duration::from_secs(2),
            ..Limits::default()
        },
    };
    let out = run_workflow(input, Arc::new(Host::default())).await;
    assert!(
        matches!(&out.status,RunStatus::Failed{message} if message.contains("memory")),
        "{out:?}"
    );
}

#[test]
fn rejects_vm_syntax_before_any_agent() {
    assert!(parse_script("export const meta={name:'syntax',description:'Test'};const value=1;const value=2;agent('must not run');").is_err());
}

#[tokio::test]
async fn runtime_does_not_expose_original_clock_or_host_bridge() {
    let out = run("return [typeof __OriginalDate,typeof __invoke,typeof __wfAgent];").await;
    assert_eq!(out.result, json!(["undefined", "undefined", "undefined"]));
}

#[tokio::test]
async fn script_error_fails_run_with_message() {
    let out = run("throw Error('meaningful failure');").await;
    assert!(
        matches!(out.status,RunStatus::Failed{message} if message.contains("meaningful failure"))
    );
}

#[tokio::test]
async fn parallel_settled_preserves_error_details_without_collapsing_to_null() {
    let out = run("return await parallel.settled([()=>agent('good'),()=>{throw Error('fixture detail')},()=>null],{concurrency:1});").await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result[0], json!({"ok":true,"value":"good"}));
    assert_eq!(out.result[1]["ok"], false);
    assert!(
        out.result[1]["error"]
            .as_str()
            .unwrap()
            .contains("fixture detail")
    );
    assert_eq!(out.result[2], json!({"ok":true,"value":null}));
}

#[tokio::test]
async fn pipeline_on_error_supplies_item_and_stage_then_continues() {
    let out = run("return await pipeline([1,2], (value)=>{if(value===1)throw Error('bad');return value;}, (value)=>value+10, {concurrency:1,onError:(error,item,index)=>item+index+20});").await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result, json!([31, 12]));
}

#[tokio::test]
async fn repo_operations_use_the_host_boundary() {
    let output =
        run("try { return await repo.gitStatus(); } catch (error) { return String(error); }").await;
    assert!(
        output
            .result
            .as_str()
            .unwrap()
            .contains("repo provider unavailable"),
        "{:?}",
        output.result
    );
}

#[tokio::test]
async fn typescript_workflow_strips_types_and_executes_in_quickjs() {
    let result = run("interface Input { value: number }\n type Make<T> = (input: T) => T;\n const identity: Make<Input> = (input: Input): Input => input;\n return identity({value:42} as Input).value;").await;
    assert_eq!(result.status, RunStatus::Completed);
    assert_eq!(result.result, 42);
}

#[tokio::test]
async fn typescript_runtime_errors_map_back_to_original_line() {
    let out = run(
        "interface Type {\n name: string;\n}\nconst name: string = 'x';\nthrow new Error(name);",
    )
    .await;
    let RunStatus::Failed { message } = out.status else {
        panic!("expected runtime error")
    };
    assert!(message.contains("workflow.ts:5"), "{message}");
}

#[tokio::test]
async fn meta_args_schema_rejects_invalid_args_before_starting_agents() {
    let host = Arc::new(Host::default());
    let script = parse_script("export const meta={name:'schema',description:'test',argsSchema:{type:'object',properties:{count:{type:'integer'}},required:['count']}};return agent('must not start');").unwrap();
    let out = run_workflow(
        RunInput {
            root_identity: None,
            script,
            args: json!({"count":"invalid"}),
            budget_total: None,
            limits: Limits::default(),
        },
        host.clone(),
    )
    .await;
    let RunStatus::Failed { message } = out.status else {
        panic!("arguments should fail")
    };
    assert!(message.contains("/count"), "{message}");
    assert!(host.calls.lock().unwrap().is_empty());
}
#[tokio::test]
async fn date_proxy_cannot_leak_original_constructor_via_reflect_construct() {
    let out = run("Reflect.construct = () => { throw Error('modified reflection'); }; return new Date(0).getTime();").await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result, json!(0));
}

#[tokio::test]
async fn script_logs_do_not_hide_host_limit_notices() {
    let host = Arc::new(Host::default());
    let out = run_with_host("for (let i=0;i<10002;i++) log('fixture'); try {await parallel(Array(4097).fill(()=>null))} catch {} return 1;",host.clone()).await;
    assert_eq!(out.status, RunStatus::Completed);
    let logs = host.logs.lock().unwrap();
    assert!(
        logs.iter()
            .any(|message| message.contains("script message limit"))
    );
    assert!(
        logs.iter()
            .any(|message| message.contains("list exceeds 4096 items"))
    );
}
