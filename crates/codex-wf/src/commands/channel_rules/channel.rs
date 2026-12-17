use super::Call;
use serde_json::{Value, json};

pub(crate) fn show(call: &Call<'_>, id: &str, now_ms: u64) -> Result<Value, String> {
    let response = wf_watch::channels::dispatch(
        call.root,
        call.owner,
        call.project,
        call.session,
        &json!({"op":"show","id":id}),
        now_ms,
    )?;
    let subscription = response
        .get("subscription")
        .cloned()
        .ok_or_else(|| "channel show response is missing subscription".to_owned())?;
    if subscription.get("id").and_then(Value::as_str) != Some(id) {
        return Err("subscription identity mismatch".into());
    }
    match subscription.get("paused") {
        Some(Value::Bool(true)) => return Err("subscription is paused".into()),
        Some(Value::Bool(false)) | None => {}
        Some(_) => return Err("subscription paused flag is invalid".into()),
    }
    let expires = subscription
        .get("expiresAt")
        .and_then(Value::as_u64)
        .ok_or_else(|| "subscription expiry is missing".to_owned())?;
    if expires <= now_ms {
        return Err("subscription expired".into());
    }
    if let Some(owner) = subscription.get("owner").and_then(Value::as_str)
        && owner != call.owner
    {
        return Err("subscription owner mismatch".into());
    }
    if let Some(session) = subscription.get("session").and_then(Value::as_str)
        && session != call.session
    {
        return Err("subscription session mismatch".into());
    }
    Ok(subscription)
}

pub(crate) fn fetch_pending_event(
    call: &Call<'_>,
    id: &str,
    cursor: u64,
    now_ms: u64,
) -> Result<Value, String> {
    let mut attempts = vec![
        json!({"op":"pending","cursor":cursor}),
        json!({"op":"pending"}),
    ];
    if cursor != 0 {
        attempts.push(json!({"op":"pending","cursor":0}));
    }
    let mut last_error = None;
    for request in attempts {
        match wf_watch::channels::dispatch(
            call.root,
            call.owner,
            call.project,
            call.session,
            &request,
            now_ms,
        ) {
            Ok(response) => {
                if let Some(event) = find_event(&response, id, cursor)? {
                    return Ok(event);
                }
            }
            Err(error) => last_error = Some(error),
        }
    }
    if let Some(error) = last_error {
        return Err(format!("pending dispatch failed: {error}"));
    }
    Err(format!(
        "pending event at cursor {cursor} was not found for subscription {id}"
    ))
}

fn find_event(response: &Value, id: &str, cursor: u64) -> Result<Option<Value>, String> {
    let events = response
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| "pending response is missing events".to_owned())?;
    let mut found = None;
    for event in events {
        if event.get("id").and_then(Value::as_str) != Some(id) {
            continue;
        }
        if event_cursor(event) != Some(cursor) {
            continue;
        }
        if !is_pending_status(event)? {
            continue;
        }
        if found.is_some() {
            return Err("ambiguous pending events for the same cursor".into());
        }
        found = Some(event.clone());
    }
    Ok(found)
}

fn is_pending_status(event: &Value) -> Result<bool, String> {
    match event.get("status").and_then(Value::as_str) {
        None | Some("pending" | "queued" | "received" | "new") => Ok(true),
        Some("sent" | "acked" | "confirmed" | "failed" | "delivered") => Ok(false),
        Some(_) => Err("pending event has an unrecognized status".into()),
    }
}

#[must_use]
pub(crate) fn event_cursor(value: &Value) -> Option<u64> {
    let cursor = value.get("cursor")?;
    cursor
        .as_u64()
        .or_else(|| cursor.as_str().and_then(|text| text.parse().ok()))
}

pub(crate) fn pause_quietly(call: &Call<'_>, id: &str, now_ms: u64) {
    let _ = wf_watch::channels::dispatch(
        call.root,
        call.owner,
        call.project,
        call.session,
        &json!({"op":"pause","id":id}),
        now_ms,
    );
}
