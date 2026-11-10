#![allow(clippy::unwrap_used)] // Temporary approved fixtures and assertions only.
use codex_wf::mcp::watch::{LoopRequest, MonitorRequest, WatchService};
use std::time::{Duration, Instant, SystemTime};
use wf_watch::{SessionHost, SessionRef};

#[test]
fn monitor_approval_records_canonical_working_directory() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let _host = SessionHost::claim(root.path(), "host", &home, &root.path().join("sock")).unwrap();
    let caller = SessionRef {
        thread_id: "thread".into(),
        host_id: "host".into(),
    };
    let mut service = WatchService::new(root.path().into());
    let prepared = service
        .monitor_prepare(
            MonitorRequest {
                command: "echo hello".into(),
                description: "working directory".into(),
                cwd: home.join("..").join("home"),
                timeout_seconds: 300,
                outside_sandbox: false,
            },
            caller,
        )
        .unwrap();
    let canonical = home.canonicalize().unwrap();
    assert!(
        prepared
            .preview
            .contains(&format!("Cwd: {}\n", canonical.display()))
    );
    let paths = codex_wf::commands::watcher::WatchPaths::open(root.path(), &prepared.id).unwrap();
    let codex_wf::commands::watcher::WatchDefinition::Monitor(spec) = paths.definition().unwrap()
    else {
        panic!("expected a monitor");
    };
    assert_eq!(spec.cwd, canonical);
}

#[cfg(unix)]
#[test]
fn monitor_rejects_linked_working_directory_before_and_after_approval() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let work = root.path().join("work");
    std::fs::create_dir(&home).unwrap();
    std::os::unix::fs::symlink(&home, &work).unwrap();
    let _host = SessionHost::claim(root.path(), "host", &home, &root.path().join("sock")).unwrap();
    let caller = SessionRef {
        thread_id: "thread".into(),
        host_id: "host".into(),
    };
    let request = || MonitorRequest {
        command: "echo hello".into(),
        description: "working directory".into(),
        cwd: work.clone(),
        timeout_seconds: 300,
        outside_sandbox: true,
    };
    let mut service = WatchService::new(root.path().into());
    assert!(service.monitor_prepare(request(), caller.clone()).is_err());
    std::fs::remove_file(&work).unwrap();
    std::fs::create_dir(&work).unwrap();
    let prepared = service.monitor_prepare(request(), caller.clone()).unwrap();
    let pending = service
        .take(&prepared.token, &prepared.preview, &caller, Instant::now())
        .unwrap();
    std::fs::remove_dir(&work).unwrap();
    std::os::unix::fs::symlink(&home, &work).unwrap();
    let launched = std::cell::Cell::new(false);
    assert!(
        pending
            .launch(true, |_| {
                launched.set(true);
                Ok(42)
            })
            .is_err()
    );
    assert!(!launched.get());
}

#[test]
fn monitor_and_loop_require_valid_token_and_own_session() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let host = SessionHost::claim(root.path(), "host", &home, &root.path().join("sock")).unwrap();
    let caller = SessionRef {
        thread_id: "thread".into(),
        host_id: "host".into(),
    };
    let other = SessionRef {
        thread_id: "other".into(),
        host_id: "host".into(),
    };
    let mut service = WatchService::new(root.path().into());
    let request = MonitorRequest {
        command: "echo hello".into(),
        description: "hello".into(),
        cwd: root.path().into(),
        timeout_seconds: 300,
        outside_sandbox: true,
    };
    let prepared = service.monitor_prepare(request, caller.clone()).unwrap();
    assert!(prepared.preview.contains("OUTSIDE SANDBOX"));
    assert!(prepared.preview.contains("16 MiB"));
    assert!(
        service
            .take(&prepared.token, &prepared.preview, &other, Instant::now())
            .is_err()
    );
    assert!(
        service
            .take(&prepared.token, &prepared.preview, &caller, Instant::now())
            .is_err()
    );
    let prepared = service
        .loop_prepare(
            LoopRequest {
                prompt: "one check".into(),
                every: None,
                cron: None,
                at_unix_seconds: None,
                max_wakes: 2,
            },
            caller.clone(),
            SystemTime::now(),
        )
        .unwrap();
    assert!(!prepared.preview.contains("SystemTime"));
    assert!(
        service
            .schedule_wakeup(&prepared.id, &caller, Duration::from_secs(1), false)
            .is_err()
    );
    let pending = service
        .take(&prepared.token, &prepared.preview, &caller, Instant::now())
        .unwrap();
    let id = pending.launch(true, |_| Ok(42)).unwrap();
    assert!(
        service
            .schedule_wakeup(&id, &other, Duration::from_secs(1), false)
            .is_err()
    );
    let job = service
        .schedule_wakeup(&id, &caller, Duration::from_secs(1), false)
        .unwrap();
    assert!(job.limits.iter().any(|s| s.contains("clamped")));
    assert!(service.stop(&id, &other).is_err());
    service.stop(&id, &caller).unwrap();
    assert!(
        service
            .schedule_wakeup(&id, &caller, Duration::from_secs(60), false)
            .is_err()
    );
    drop(host);
    assert!(
        service
            .list(&caller)
            .unwrap()
            .iter()
            .all(|v| v["status"] != "running")
    );
}
#[test]
fn watch_tokens_expire_decline_and_recheck_command_after_approval() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let _host = SessionHost::claim(root.path(), "host", &home, &root.path().join("sock")).unwrap();
    let caller = SessionRef {
        thread_id: "thread".into(),
        host_id: "host".into(),
    };
    let mut service = WatchService::new(root.path().into());
    let request = || MonitorRequest {
        command: "echo approved".into(),
        description: "exact command".into(),
        cwd: root.path().into(),
        timeout_seconds: 300,
        outside_sandbox: true,
    };
    let p = service.monitor_prepare(request(), caller.clone()).unwrap();
    assert!(
        service
            .take(
                &p.token,
                &p.preview,
                &caller,
                Instant::now() + Duration::from_secs(901)
            )
            .is_err()
    );
    let p = service.monitor_prepare(request(), caller.clone()).unwrap();
    let pending = service
        .take(&p.token, &p.preview, &caller, Instant::now())
        .unwrap();
    assert!(
        pending
            .launch(false, |_| {
                std::fs::write(root.path().join("wrong"), "").unwrap();
                Ok(0)
            })
            .is_err()
    );
    assert!(!root.path().join("wrong").exists());
    let p = service.monitor_prepare(request(), caller.clone()).unwrap();
    let pending = service
        .take(&p.token, &p.preview, &caller, Instant::now())
        .unwrap();
    let paths = codex_wf::commands::watcher::WatchPaths::open(root.path(), &p.id).unwrap();
    let mut definition: serde_json::Value = codex_wf::runner::read_json(&paths.spec()).unwrap();
    definition["spec"]["command"] = serde_json::json!("echo changed");
    codex_wf::runner::write_json(&paths.spec(), &definition).unwrap();
    assert!(pending.launch(true, |_| Ok(0)).is_err());
    assert_eq!(paths.saved_state().unwrap().status, "prepared");
}
