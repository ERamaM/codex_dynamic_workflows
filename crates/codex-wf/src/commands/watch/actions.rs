use crate::{commands, control, runner};
use serde_json::Value;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};
use wf_store::{RunDir, RunLock};
use wf_tui::{RetryRequest, TracePage};

const PAGE_BYTES: u32 = 32 * 1024;

pub(super) fn slots(dir: &RunDir) -> Result<Option<usize>, String> {
    let config = runner::RunConfig::load(dir)?;
    Ok(config.max_concurrent.or_else(|| {
        config
            .settings
            .map(|settings| settings.limits.max_concurrent)
    }))
}

pub(super) fn result(dir: &RunDir) -> Result<Option<Value>, String> {
    wf_store::refuse_links(&dir.result_path()).map_err(|error| error.to_string())?;
    let mut saved: Value = runner::read_json(&dir.result_path())?;
    Ok(saved
        .as_object_mut()
        .and_then(|object| object.remove("result")))
}

pub(super) fn trace(dir: &RunDir, agent: &str, offset: u64) -> Result<TracePage, String> {
    if agent.is_empty()
        || agent.len() > 128
        || !agent
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err("Invalid trace identifier.".into());
    }
    let path = dir.path().join("agents").join(format!("{agent}.jsonl"));
    wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
    let mut file = File::open(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "No trace was recorded for this agent.".into()
        } else {
            format!("Could not open trace: {error}")
        }
    })?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || offset > metadata.len() {
        return Err("Trace was replaced or shortened.".into());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(u64::from(PAGE_BYTES) + 4)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let mut length = bytes
        .len()
        .min(usize::try_from(PAGE_BYTES).map_err(|error| error.to_string())?);
    let boundary = length;
    for _ in 0..3 {
        if length > 1 && matches!(bytes.get(length), Some(0x80..=0xbf)) {
            length -= 1;
        } else {
            break;
        }
    }
    if matches!(bytes.get(length), Some(0x80..=0xbf)) {
        // A malformed stream can have more than three consecutive continuation bytes.
        length = boundary;
    }
    let text = String::from_utf8_lossy(&bytes[..length]).into_owned();
    let next = (length < bytes.len()).then_some(offset + length as u64);
    Ok(TracePage { offset, next, text })
}

pub(super) async fn retry(root: &Path, request: RetryRequest) -> Result<String, String> {
    let dir = commands::select_run(root, Some(&request.run_id))?;
    let state = runner::status(&dir)?;
    if request.live && matches!(state.status.as_str(), "running" | "paused") {
        control::send(&dir, &control::ControlCommand::Stop).await?;
    }
    tokio::time::timeout(Duration::from_secs(15), async {
        while RunLock::is_held(&dir).map_err(|error| error.to_string())? {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, String>(())
    })
    .await
    .map_err(|_| "runner is still finishing")??;
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        let request = crate::mcp::RunWorkflowRequest {
            resume_from: Some(request.run_id),
            force: true,
            rerun_agents: vec![request.agent_id],
            rerun_override: request.overrides,
            ..crate::mcp::RunWorkflowRequest::default()
        };
        crate::mcp::inspect(&root, request, None)?.launch(commands::launch_runner)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_pagination_makes_forward_progress_on_invalid_utf8_continuation_bytes() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "trace-continues").unwrap();
        let length = usize::try_from(PAGE_BYTES).unwrap();
        std::fs::write(
            dir.path().join("agents/agent-1.jsonl"),
            vec![0x80; length + 5],
        )
        .unwrap();
        let page = trace(&dir, "agent-1", 0).unwrap();
        assert!(page.next.is_some_and(|offset| offset > 0));
        let after = trace(&dir, "agent-1", page.next.unwrap()).unwrap();
        assert_eq!(after.next, None);
    }

    #[test]
    fn trace_pages_preserve_multibyte_text_and_reject_path_traversal() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "trace-pages").unwrap();
        let traces = dir.path().join("agents");
        let pad = "x".repeat(32 * 1024 - 1);
        let raw = format!("{pad}\u{754c}\nlast line\n");
        std::fs::write(traces.join("agent-1.jsonl"), &raw).unwrap();
        let first = trace(&dir, "agent-1", 0).unwrap();
        assert_eq!(first.text, pad);
        let second = trace(&dir, "agent-1", first.next.unwrap()).unwrap();
        assert_eq!(second.text, "\u{754c}\nlast line\n");
        assert_eq!(second.next, None);
        assert!(trace(&dir, "../outside", 0).is_err());
    }
}
