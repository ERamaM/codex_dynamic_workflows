#![allow(clippy::unwrap_used)] // Small real shell fixtures and fake delivery assertions only.
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use wf_watch::{
    Delivery, DeliveryError, MonitorEnd, MonitorEnvironment, MonitorSpec, SessionRef, run_monitor,
};
#[derive(Debug, Default)]
struct Inbox {
    messages: Mutex<Vec<String>>,
    closed: AtomicBool,
    busy: AtomicBool,
}
impl Delivery for Inbox {
    fn is_alive(&self, _: &SessionRef) -> Result<bool, DeliveryError> {
        Ok(!self.closed.load(Ordering::SeqCst))
    }
    fn send<'a>(
        &'a self,
        _: &'a SessionRef,
        message: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), DeliveryError>> + Send + 'a>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(DeliveryError::SessionClosed);
            }
            if self.busy.load(Ordering::SeqCst) {
                return Err(DeliveryError::Busy);
            }
            self.messages.lock().unwrap().push(message.into());
            Ok(())
        })
    }
}
fn spec(root: &std::path::Path, windows: &str, linux: &str) -> MonitorSpec {
    MonitorSpec {
        id: "monitor-test".into(),
        description: "test output".into(),
        command: if cfg!(windows) { windows } else { linux }.into(),
        timeout: Duration::from_secs(10),
        session: SessionRef {
            thread_id: "thread".into(),
            host_id: "host".into(),
        },
        cwd: root.into(),
        codex_home: root.into(),
        stderr_path: root.join("stderr.log"),
        environment: MonitorEnvironment::OutsideSandbox,
    }
}
#[tokio::test]
async fn each_stdout_line_is_an_event_and_lines_within_200ms_are_batched() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let end = run_monitor(
        spec(
            root.path(),
            "Write-Output 'first'; Write-Output 'second'",
            "printf 'first\nsecond\n'",
        ),
        inbox.clone(),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        end,
        MonitorEnd::Exited {
            code: Some(0),
            events: 2
        }
    ));
    let messages = inbox.messages.lock().unwrap();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("first") && messages[0].contains("second"));
}
#[tokio::test]
async fn stderr_does_not_trigger_events_and_exit_code_is_reported() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let end = run_monitor(
        spec(
            root.path(),
            "[Console]::Error.WriteLine('diagnostic'); exit 7",
            "printf 'diagnostic\n' >&2; exit 7",
        ),
        inbox.clone(),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        end,
        MonitorEnd::Exited {
            code: Some(7),
            events: 0
        }
    ));
    assert!(
        std::fs::read_to_string(root.path().join("stderr.log"))
            .unwrap()
            .contains("diagnostic")
    );
    assert!(
        !inbox
            .messages
            .lock()
            .unwrap()
            .iter()
            .any(|text| text.contains("diagnostic"))
    );
}
#[tokio::test]
async fn timeout_sends_one_notice_with_count() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let mut request = spec(
        root.path(),
        "Write-Output 'ready'; Start-Sleep -Seconds 60",
        "printf 'ready\n'; sleep 60",
    );
    request.timeout = Duration::from_secs(3);
    let end = run_monitor(request, inbox.clone(), CancellationToken::new()).await;
    assert!(matches!(end, MonitorEnd::TimedOut { .. }));
    assert_eq!(
        inbox
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|text| text.contains("timed out"))
            .count(),
        1
    );
}
#[tokio::test]
async fn long_line_is_truncated_and_reported() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let end = run_monitor(
        spec(
            root.path(),
            "[Console]::WriteLine('x'*6000)",
            "printf '%6000s\\n' x",
        ),
        inbox.clone(),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(end, MonitorEnd::Exited { events: 1, .. }));
    let messages = inbox.messages.lock().unwrap();
    assert!(
        messages
            .iter()
            .any(|text| text.contains("truncated at 4096 bytes"))
    );
    assert!(messages.iter().all(|text| text.len() < 6000));
}
#[tokio::test]
async fn partial_line_at_exit_is_delivered_and_non_utf8_does_not_crash() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let end = run_monitor(
        spec(
            root.path(),
            "$s=[Console]::OpenStandardOutput(); $s.Write([byte[]](255,120),0,2); $s.Flush()",
            "printf '\\377x'",
        ),
        inbox.clone(),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(end, MonitorEnd::Exited { events: 1, .. }));
    assert!(
        inbox
            .messages
            .lock()
            .unwrap()
            .iter()
            .any(|text| text.contains('x'))
    );
}
#[tokio::test]
async fn closed_session_stops_a_quiet_monitor() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let request = spec(root.path(), "Start-Sleep -Seconds 60", "sleep 60");
    let setter = inbox.clone();
    let close = async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        setter.closed.store(true, Ordering::SeqCst);
    };
    let (end, ()) = tokio::join!(run_monitor(request, inbox, CancellationToken::new()), close);
    assert!(matches!(end, MonitorEnd::SessionClosed));
}
#[tokio::test]
async fn events_stream_before_command_exits() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let request = spec(
        root.path(),
        "Write-Output 'live'; Start-Sleep -Seconds 60",
        "printf 'live\n'; sleep 60",
    );
    let cancel = CancellationToken::new();
    let monitor = run_monitor(request, inbox.clone(), cancel.clone());
    tokio::pin!(monitor);
    let received = async {
        loop {
            if !inbox.messages.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let early = tokio::select! { _=&mut monitor=>false,result=tokio::time::timeout(Duration::from_secs(5),received)=>result.is_ok() };
    cancel.cancel();
    assert!(
        early,
        "stdout event must be delivered while its command is still running"
    );
    assert_eq!(monitor.await, MonitorEnd::Cancelled);
}
#[test]
fn flood_is_suppressed_then_stopped() {
    use wf_watch::{MonitorRate, RateDecision};
    let mut rate = MonitorRate::default();
    for window in 0..3 {
        let now = Duration::from_secs(window * 60);
        for _ in 0..60 {
            assert_eq!(rate.observe(now), RateDecision::Accept);
        }
        assert_eq!(
            rate.observe(now),
            if window == 2 {
                RateDecision::Stop
            } else {
                RateDecision::SuppressAndWarn
            }
        );
        assert_eq!(
            rate.observe(now),
            if window == 2 {
                RateDecision::Stop
            } else {
                RateDecision::Suppress
            }
        );
    }
}
#[tokio::test]
async fn cancel_kills_process_tree() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(Inbox::default());
    let windows = "$child=Start-Process -FilePath powershell.exe -ArgumentList @('-NoProfile','-NonInteractive','-Command','Start-Sleep -Seconds 60') -WindowStyle Hidden -PassThru; Write-Output ('child:'+$child.Id); Wait-Process -Id $child.Id";
    let linux = "sleep 60 & child=$!; printf 'child:%s\\n' \"$child\"; wait";
    let request = spec(root.path(), windows, linux);
    let cancel = CancellationToken::new();
    let monitor = run_monitor(request, inbox.clone(), cancel.clone());
    tokio::pin!(monitor);
    let received = async {
        loop {
            if let Some(message) = inbox.messages.lock().unwrap().first().cloned() {
                break message;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let message = tokio::select! {_=&mut monitor=>None,result=tokio::time::timeout(Duration::from_secs(5),received)=>result.ok()};
    cancel.cancel();
    assert!(
        message.is_some(),
        "child pid must arrive before cancellation"
    );
    let message = message.unwrap();
    let data = message
        .split("<codex-wf-data>\n")
        .nth(1)
        .unwrap()
        .split("\n</codex-wf-data>")
        .next()
        .unwrap();
    let data: serde_json::Value = serde_json::from_str(data).unwrap();
    let pid = data["lines"][0]
        .as_str()
        .unwrap()
        .strip_prefix("child:")
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    assert_eq!(monitor.await, MonitorEnd::Cancelled);
    if cfg!(windows) {
        let command = format!(
            "$targetPid={pid}; try {{ $p=[Diagnostics.Process]::GetProcessById($targetPid); if (!$p.HasExited) {{exit 1}} }} catch {{}}; exit 0"
        );
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .status()
            .unwrap();
        assert!(status.success(), "monitor grandchild remains alive");
    } else {
        let path = format!("/proc/{pid}/stat");
        if let Ok(stat) = std::fs::read_to_string(path) {
            assert!(
                stat.split(')')
                    .nth(1)
                    .unwrap_or("")
                    .trim_start()
                    .starts_with('Z'),
                "monitor grandchild remains alive"
            );
        }
    }
}
