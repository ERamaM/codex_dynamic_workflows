use super::{
    RepoFuture, RepoProvider, RepoRequest, ReusePolicy, RunInput, RunStatus, Scheduler,
    parse_script, run_workflow,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use wf_core::{Limits, fake::FakeBackend};
use wf_store::{RunDir, RunSink};

struct FakeRepo {
    content: &'static str,
    calls: AtomicUsize,
}
impl RepoProvider for FakeRepo {
    fn read(&self, request: RepoRequest) -> RepoFuture<'_> {
        assert!(matches!(request, RepoRequest::Read { .. }));
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move { Ok(json!({"content":self.content,"call":call})) })
    }
}

async fn run(dir: &RunDir, content: &'static str, invalidate: bool) -> (Value, usize) {
    let sink = Arc::new(RunSink::acquire(dir).unwrap());
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    let repo = Arc::new(FakeRepo {
        content,
        calls: AtomicUsize::new(0),
    });
    let limits = Limits::default();
    let mut scheduler = Scheduler::new(Arc::new(FakeBackend::new(vec![])), limits.clone(), None)
        .unwrap()
        .with_repo_provider(repo.clone())
        .with_sink(sink.clone());
    if !entries.is_empty() {
        scheduler = scheduler
            .with_reuse(ReusePolicy::from_journal(&entries).unwrap())
            .unwrap();
    }
    if invalidate {
        sink.invalidate_repo().unwrap();
        scheduler = scheduler.with_invalidated_repo();
    }
    let source = "export const meta={name:'repo',description:'fixture'}; return await Promise.all([repo.read('a'),repo.read('a',{maxBytes:262144})]);";
    let input = RunInput {
        root_identity: None,
        script: parse_script(source).unwrap(),
        args: Value::Null,
        budget_total: None,
        limits,
    };
    let result = run_workflow(input, Arc::new(scheduler)).await;
    assert_eq!(result.status, RunStatus::Completed);
    (result.result, repo.calls.load(Ordering::SeqCst))
}

#[tokio::test]
async fn repo_calls_are_replayed_deterministically_from_journal_on_resume() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "run-repo-replay").unwrap();
    let (recorded, calls) = run(&dir, "first", false).await;
    assert_eq!(calls, 2);
    assert_eq!(
        recorded,
        json!([{"content":"first","call":1},{"content":"first","call":2}])
    );
    assert_eq!(run(&dir, "changed", false).await, (recorded, 0));
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    assert_eq!(
        entries
            .iter()
            .filter_map(wf_store::JournalEntry::seq)
            .collect::<Vec<_>>(),
        [1, 2]
    );
}

#[tokio::test]
async fn repo_invalidate_flag_re_reads_live_tree_and_propagates_changes() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "run-repo-invalidate").unwrap();
    run(&dir, "old", false).await;
    let (changed, calls) = run(&dir, "now", true).await;
    assert_eq!(calls, 2);
    assert_eq!(changed[0]["content"], "now");
    assert_eq!(run(&dir, "again", false).await, (changed, 0));
}

#[tokio::test]
async fn worktree_diff_replays_from_journal_and_parallel_repo_reads_run_concurrently() {
    struct ConcurrentRepo(tokio::sync::Barrier);
    impl RepoProvider for ConcurrentRepo {
        fn read(&self, request: RepoRequest) -> RepoFuture<'_> {
            Box::pin(async move {
                let RepoRequest::Read { path, .. } = request else {
                    return Err("unexpected request".into());
                };
                tokio::time::timeout(std::time::Duration::from_millis(500), self.0.wait())
                    .await
                    .map_err(|_| "host serialized the repository reads")?;
                Ok(json!(path))
            })
        }
        fn worktree_diff(&self, worktree: wf_core::WorktreeInfo, _: usize) -> RepoFuture<'_> {
            Box::pin(async move { Ok(json!({"path":worktree.path,"content":"fixture"})) })
        }
    }
    struct Unchanged;
    impl crate::WorktreeVerifier for Unchanged {
        fn unchanged(&self, tree: &wf_core::WorktreeInfo) -> bool {
            tree.path == std::path::Path::new("fixture-tree")
        }
    }
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "worktree-replay").unwrap();
    let tree = wf_core::WorktreeInfo {
        path: "fixture-tree".into(),
        base_commit: Some("base".into()),
        branch: "codex-wf/test/tree".into(),
        changed: true,
        snapshot: None,
    };
    let source = "export const meta={name:'parallel',description:'test',sandbox:'workspace-write'}; const reads = await Promise.all([repo.read('a'),repo.read('b')]); const output=await agent.try('test',{isolation:'worktree'}); return {reads,patch:await worktree.diff(output.worktree)};";
    let limits = Limits::default();
    let backend = Arc::new(FakeBackend::new(vec![wf_core::fake::FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: wf_core::AgentOutcome::Completed {
            text: "done".into(),
            value: None,
            worktree: Some(tree),
        },
    }]));
    let scheduler = Scheduler::new(backend, limits.clone(), None)
        .unwrap()
        .with_sink(Arc::new(RunSink::acquire(&dir).unwrap()))
        .with_repo_provider(Arc::new(ConcurrentRepo(tokio::sync::Barrier::new(2))));
    let input = RunInput {
        root_identity: None,
        script: parse_script(source).unwrap(),
        args: Value::Null,
        budget_total: None,
        limits,
    };
    let out = run_workflow(input.clone(), Arc::new(scheduler)).await;
    assert_eq!(out.status, RunStatus::Completed, "{out:?}");
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    assert!(entries.iter().any(|entry| matches!(entry,wf_store::JournalEntry::HostRead {read,..} if read.result.as_ref().is_ok_and(|value| value["content"]=="fixture"))));
    assert_eq!(out.result["reads"], json!(["a", "b"]));
    let backend = Arc::new(FakeBackend::new(vec![]));
    let replay = Scheduler::new(backend.clone(), input.limits.clone(), None)
        .unwrap()
        .with_reuse(
            ReusePolicy::from_journal(&entries)
                .unwrap()
                .with_verifier(Arc::new(Unchanged)),
        )
        .unwrap();
    assert_eq!(run_workflow(input, Arc::new(replay)).await, out);
    assert_eq!(backend.requests().unwrap(), [] as [wf_core::AgentSpec; 0]);
}

#[tokio::test]
async fn worktree_diff_accepts_only_a_worktree_returned_by_the_run() {
    struct WorktreeFixture;
    impl RepoProvider for WorktreeFixture {
        fn read(&self, _: RepoRequest) -> RepoFuture<'_> {
            Box::pin(async { Err("repo should not be called".into()) })
        }

        fn worktree_diff(&self, worktree: wf_core::WorktreeInfo, max: usize) -> RepoFuture<'_> {
            Box::pin(async move { Ok(json!({"path": worktree.path, "bytes": max})) })
        }
    }
    let tree = wf_core::WorktreeInfo {
        base_commit: Some("base".into()),
        path: "verified".into(),
        branch: "codex-wf/test/agent-1".into(),
        changed: true,
        snapshot: None,
    };
    let backend = Arc::new(FakeBackend::new(vec![wf_core::fake::FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: wf_core::AgentOutcome::Completed {
            text: "done".into(),
            value: None,
            worktree: Some(tree),
        },
    }]));
    let limits = Limits::default();
    let scheduler = Scheduler::new(backend, limits.clone(), None)
        .unwrap()
        .with_repo_provider(Arc::new(WorktreeFixture));
    let source = "export const meta={name:'tree',description:'test',sandbox:'workspace-write'}; let bad; try {await worktree.diff({path:'outside'})} catch(err) {bad=String(err)} const response=await agent.try('test',{isolation:'worktree'}); return {bad, diff:await worktree.diff(response.worktree,{maxBytes:40})};";
    let input = RunInput {
        root_identity: None,
        script: parse_script(source).unwrap(),
        args: Value::Null,
        budget_total: None,
        limits,
    };
    let output = run_workflow(input, Arc::new(scheduler)).await;
    assert_eq!(output.status, RunStatus::Completed);
    assert!(
        output.result["bad"]
            .as_str()
            .unwrap()
            .contains("not registered")
    );
    assert_eq!(output.result["diff"], json!({"path":"verified","bytes":40}));
}
