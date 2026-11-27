use super::{WatchPaths, WatcherState};
use crate::runner::{read_json, write_json};
use std::{
    fs::OpenOptions,
    io::Write,
    sync::Arc,
    time::{Duration, SystemTime},
};
use wf_core::{RunEvent, RunStatus, SessionStatus};
use wf_watch::{
    Delivery, DeliveryError, Job, JobAction, JobEnd, wrap_external_event, wrap_scheduled_prompt,
};

fn event(paths: &WatchPaths, event: &RunEvent) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.events())
        .map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file, event).map_err(|e| e.to_string())?;
    file.write_all(b"\n").map_err(|e| e.to_string())
}
fn save(paths: &WatchPaths, job: &Job) -> Result<(), String> {
    write_json(&paths.path().join("job.json"), job)
}
fn request(paths: &WatchPaths, job: &mut Job, last: &mut String) -> Result<(), String> {
    let path = paths.path().join("wakeup.json");
    if path.try_exists().map_err(|e| e.to_string())? {
        let value: serde_json::Value = read_json(&path)?;
        let id = value["requestId"]
            .as_str()
            .ok_or("invalid wakeup request")?;
        if id != last {
            job.schedule_wakeup(
                value
                    .get("requestedAt")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|error| error.to_string())?
                    .unwrap_or_else(SystemTime::now),
                Duration::from_secs(value["delay"].as_u64().ok_or("invalid wakeup delay")?),
                false,
            )
            .map_err(|e| e.to_string())?;
            id.clone_into(last);
            save(paths, job)?;
        }
    }
    Ok(())
}
async fn deliver(paths: &WatchPaths, job: &mut Job, delivery: &dyn Delivery) -> Result<(), String> {
    let action = job.tick(SystemTime::now(), SessionStatus::Idle);
    if let JobAction::Wake { final_notice } = action {
        let message = if final_notice {
            wrap_external_event(
                &job.id,
                "loop expired",
                &[
                    "Seven-day lifetime reached; no further execution of the approved prompt."
                        .into(),
                ],
            )
        } else {
            wrap_scheduled_prompt(&job.id, &job.prompt)
        };
        let send = delivery.send(&job.session, &message);
        let closed = async {
            loop {
                if paths.stop_marker().try_exists().unwrap_or(true)
                    || !delivery.is_alive(&job.session).map_err(|e| e.to_string())?
                {
                    return Ok::<(), String>(());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        let result = tokio::select! {r=send=>r, r=closed=>{r?;return Ok(())}};
        match result {
            Ok(()) => {
                job.delivered(SystemTime::now())
                    .map_err(|e| e.to_string())?;
                event(
                    paths,
                    &RunEvent::Log {
                        message: format!(
                            "Scheduled wake {} accepted; wakes={} limits={:?}",
                            job.id, job.wakes, job.limits
                        ),
                    },
                )?;
            }
            Err(DeliveryError::Busy | DeliveryError::Transient(_)) => {}
            Err(DeliveryError::SessionClosed) => job.stop(JobEnd::SessionClosed),
            Err(e) => return Err(e.to_string()),
        }
        save(paths, job)?;
    }
    Ok(())
}
pub(super) async fn run(
    paths: &WatchPaths,
    mut job: Job,
    delivery: Arc<dyn Delivery>,
) -> Result<(), String> {
    if job.id != paths.id() {
        return Err("loop id changed".into());
    }
    WatcherState {
        status: "running".into(),
        pid: Some(std::process::id()),
        end: None,
    }
    .save(paths)?;
    event(
        paths,
        &RunEvent::RunStarted {
            run_id: job.id.clone(),
            name: format!("Loop: {}", job.prompt),
            phases: vec!["Scheduled loop".into()],
        },
    )?;
    for message in &job.limits {
        event(
            paths,
            &RunEvent::Limit {
                message: message.clone(),
            },
        )?;
    }
    let mut last = String::new();
    let result = async {
        while job.ended().is_none() {
            if paths
                .stop_marker()
                .try_exists()
                .map_err(|e| e.to_string())?
            {
                job.stop(JobEnd::Stopped);
                break;
            }
            if !delivery.is_alive(&job.session).map_err(|e| e.to_string())? {
                job.stop(JobEnd::SessionClosed);
            }
            if job.ended().is_some() {
                break;
            }
            request(paths, &mut job, &mut last)?;
            deliver(paths, &mut job, delivery.as_ref()).await?;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok::<(), String>(())
    }
    .await;
    if result.is_err() {
        job.stop(JobEnd::InvalidState);
    }
    save(paths, &job)?;
    write_json(
        &paths.result(),
        &serde_json::json!({"job":job,"error":result.as_ref().err()}),
    )?;
    let status = if result.is_err() {
        "failed"
    } else {
        match job.ended() {
            Some(JobEnd::SessionClosed) => "session_closed",
            Some(JobEnd::OnceCompleted | JobEnd::MaxWakes | JobEnd::Expired) => "completed",
            _ => "stopped",
        }
    };
    event(
        paths,
        &RunEvent::RunFinished {
            status: if result.is_err() {
                RunStatus::Failed {
                    message: "loop delivery failed; see result.json".into(),
                }
            } else if matches!(job.ended(), Some(JobEnd::Stopped | JobEnd::SessionClosed)) {
                RunStatus::Stopped
            } else {
                RunStatus::Completed
            },
            result: Some(serde_json::to_value(&job).map_err(|e| e.to_string())?),
        },
    )?;
    WatcherState {
        status: status.into(),
        pid: None,
        end: None,
    }
    .save(paths)?;
    result
}
