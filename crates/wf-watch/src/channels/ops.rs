use super::{
    model::{
        Delivery, MAX_ATTEMPTS, MAX_RECORDS, MAX_SUBSCRIPTIONS, STATUS_ACKED, STATUS_FAILED,
        STATUS_PENDING, STATUS_SENT, State, Subscription, dedup_key, is_notify_action,
    },
    validate::{
        CreateInput, EventInput, ensure_fields, parse_create, parse_event, request_object,
        required_str, required_u64,
    },
};
use serde_json::{Value, json};

pub(crate) fn apply(state: &mut State, req: &Value, now_ms: u64) -> Result<(Value, bool), String> {
    let object = request_object(req)?;
    let op = required_str(object, "op")?;
    match op {
        "create" => create(state, object, now_ms),
        "list" => list(state, object),
        "show" => show(state, object),
        "pause" => set_paused(state, object, true),
        "resume" => set_paused(state, object, false),
        "delete" => delete(state, object),
        "pending" => pending(state, object, now_ms),
        "failures" => failures(state, object),
        "claim" => claim(state, object, now_ms),
        "sent" => transition(state, object, now_ms, "sent"),
        "ack" => transition(state, object, now_ms, "ack"),
        "fail" => transition(state, object, now_ms, "fail"),
        "replay" => transition(state, object, now_ms, "replay"),
        "ingest" => ingest(state, object, now_ms),
        _ => Err(format!("unknown channel operation: {op}")),
    }
}

fn create(
    state: &mut State,
    object: &serde_json::Map<String, Value>,
    now_ms: u64,
) -> Result<(Value, bool), String> {
    ensure_fields(
        object,
        &[
            "op",
            "id",
            "sourceId",
            "kinds",
            "filter",
            "expiresAt",
            "action",
        ],
    )?;
    let input = parse_create(object, now_ms)?;
    if state.subscriptions.contains_key(&input.id) {
        return Err("subscription id already exists".into());
    }
    if state.subscriptions.len() >= MAX_SUBSCRIPTIONS {
        return Err("channel subscription limit reached".into());
    }
    let subscription = subscription_from(input);
    let view = subscription.to_json();
    state
        .subscriptions
        .insert(subscription.id.clone(), subscription);
    Ok((json!({"subscription": view}), true))
}

fn subscription_from(input: CreateInput) -> Subscription {
    Subscription {
        id: input.id,
        source_id: input.source_id,
        kinds: input.kinds,
        filter: input.filter,
        expires_at: input.expires_at,
        paused: false,
        action: input.action,
    }
}

fn list(state: &State, object: &serde_json::Map<String, Value>) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op"])?;
    let subscriptions: Vec<Value> = state
        .subscriptions
        .values()
        .map(Subscription::to_json)
        .collect();
    Ok((json!({"subscriptions": subscriptions}), false))
}

fn show(state: &State, object: &serde_json::Map<String, Value>) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op", "id"])?;
    let id = required_str(object, "id")?;
    let subscription = state
        .subscriptions
        .get(id)
        .ok_or_else(|| "subscription not found".to_owned())?;
    Ok((json!({"subscription": subscription.to_json()}), false))
}

fn set_paused(
    state: &mut State,
    object: &serde_json::Map<String, Value>,
    paused: bool,
) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op", "id"])?;
    let id = required_str(object, "id")?;
    let subscription = state
        .subscriptions
        .get_mut(id)
        .ok_or_else(|| "subscription not found".to_owned())?;
    subscription.paused = paused;
    Ok((json!({"subscription": subscription.to_json()}), true))
}

fn delete(
    state: &mut State,
    object: &serde_json::Map<String, Value>,
) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op", "id"])?;
    let id = required_str(object, "id")?;
    let removed = state
        .subscriptions
        .remove(id)
        .ok_or_else(|| "subscription not found".to_owned())?;
    state
        .deliveries
        .retain(|delivery| delivery.subscription_id != id);
    let expired_aliases: Vec<u64> = state
        .aliases
        .keys()
        .copied()
        .filter(|cursor| state.delivery_index(*cursor).is_none())
        .collect();
    for cursor in expired_aliases {
        state.aliases.remove(&cursor);
    }
    Ok((
        json!({"deleted": true, "id": id, "subscription": removed.to_json()}),
        true,
    ))
}

fn pending_cursor(object: &serde_json::Map<String, Value>) -> Result<u64, String> {
    match object.get("cursor") {
        None | Some(Value::Null) => Ok(0),
        Some(value) => value
            .as_u64()
            .ok_or_else(|| "pending cursor must be an unsigned integer".into()),
    }
}

fn pending(
    state: &State,
    object: &serde_json::Map<String, Value>,
    now_ms: u64,
) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op", "cursor"])?;
    let cursor = pending_cursor(object)?;
    let mut deliveries: Vec<&Delivery> = state
        .deliveries
        .iter()
        .filter(|delivery| {
            delivery.cursor > cursor
                && matches!(
                    delivery.status.as_str(),
                    STATUS_PENDING | "sending" | STATUS_SENT
                )
                && state
                    .subscriptions
                    .get(&delivery.subscription_id)
                    .is_some_and(|subscription| subscription.is_active(now_ms))
        })
        .collect();
    deliveries.sort_by_key(|delivery| delivery.cursor);
    let events: Vec<Value> = deliveries.into_iter().map(Delivery::to_json).collect();
    let next_cursor = state.top_cursor(cursor);
    Ok((json!({"events": events, "cursor": next_cursor}), false))
}

fn failures(
    state: &State,
    object: &serde_json::Map<String, Value>,
) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op"])?;
    let mut deliveries: Vec<&Delivery> = state
        .deliveries
        .iter()
        .filter(|delivery| delivery.status == STATUS_FAILED)
        .collect();
    deliveries.sort_by_key(|delivery| delivery.cursor);
    let events: Vec<Value> = deliveries.into_iter().map(Delivery::to_json).collect();
    let cursor = state.top_cursor(0);
    Ok((
        json!({
            "events": events.clone(),
            "failures": events,
            "cursor": cursor,
        }),
        false,
    ))
}

// A failed dispatch discards the in-memory state, so the batch is claimed atomically.
fn claim(
    state: &mut State,
    object: &serde_json::Map<String, Value>,
    now_ms: u64,
) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op", "cursors"])?;
    let cursors = object["cursors"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 50)
        .ok_or("invalid claim size")?;
    for value in cursors {
        let cursor = value.as_u64().ok_or("invalid delivery cursor")?;
        let delivery = state
            .deliveries
            .iter_mut()
            .find(|d| d.cursor == cursor && d.status == STATUS_PENDING)
            .ok_or("stale or claimed delivery")?;
        let sub = state
            .subscriptions
            .get(&delivery.subscription_id)
            .ok_or("revoked")?;
        if !sub.is_active(now_ms) || !is_notify_action(&sub.action) {
            return Err("inactive notification".into());
        }
        delivery.status = "sending".into();
    }
    Ok((json!({"claimed":cursors.len()}), true))
}

fn transition(
    state: &mut State,
    object: &serde_json::Map<String, Value>,
    now_ms: u64,
    operation: &str,
) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op", "cursor"])?;
    let cursor = required_u64(object, "cursor")?;
    let index = state
        .delivery_index(cursor)
        .ok_or_else(|| "unknown channel event cursor".to_owned())?;
    let subscription = state
        .subscriptions
        .get(&state.deliveries[index].subscription_id)
        .cloned()
        .ok_or_else(|| "delivery subscription was revoked".to_owned())?;
    let delivery = &mut state.deliveries[index];
    match operation {
        "sent" => mark_sent(delivery, &subscription, now_ms)?,
        "ack" => mark_acked(delivery)?,
        "fail" => mark_failed(delivery)?,
        "replay" => mark_replayed(delivery, &subscription, now_ms)?,
        _ => return Err("unknown channel delivery transition".into()),
    }
    let event = delivery.to_json();
    let status = delivery.status.clone();
    Ok((
        json!({"event": event, "cursor": delivery.cursor, "status": status}),
        true,
    ))
}

fn mark_sent(
    delivery: &mut Delivery,
    subscription: &Subscription,
    now_ms: u64,
) -> Result<(), String> {
    if !subscription.is_active(now_ms) {
        return Err("subscription is paused or expired".into());
    }
    match delivery.status.as_str() {
        STATUS_PENDING | "sending" | STATUS_SENT => {
            delivery.status = STATUS_SENT.into();
            Ok(())
        }
        STATUS_ACKED => Err("event already acknowledged".into()),
        STATUS_FAILED => Err("failed delivery requires replay".into()),
        _ => Err("event is not deliverable".into()),
    }
}

fn mark_acked(delivery: &mut Delivery) -> Result<(), String> {
    match delivery.status.as_str() {
        STATUS_PENDING | "sending" | STATUS_SENT | STATUS_FAILED | STATUS_ACKED => {
            delivery.status = STATUS_ACKED.into();
            Ok(())
        }
        _ => Err("event cannot be acknowledged".into()),
    }
}

fn mark_failed(delivery: &mut Delivery) -> Result<(), String> {
    match delivery.status.as_str() {
        STATUS_ACKED => Err("event already acknowledged".into()),
        STATUS_FAILED => Ok(()),
        STATUS_PENDING | "sending" | STATUS_SENT => {
            delivery.attempts = delivery.attempts.saturating_add(1);
            if delivery.attempts >= MAX_ATTEMPTS {
                delivery.status = STATUS_FAILED.into();
            } else {
                delivery.status = STATUS_PENDING.into();
            }
            Ok(())
        }
        _ => Err("event cannot record a delivery failure".into()),
    }
}

fn mark_replayed(
    delivery: &mut Delivery,
    subscription: &Subscription,
    now_ms: u64,
) -> Result<(), String> {
    if !subscription.is_active(now_ms) {
        return Err("subscription is paused or expired".into());
    }
    if !is_notify_action(&subscription.action) {
        return Err("only notification deliveries can be replayed".into());
    }
    match delivery.status.as_str() {
        STATUS_PENDING | "sending" | STATUS_SENT | STATUS_ACKED | STATUS_FAILED => {
            delivery.status = STATUS_PENDING.into();
            delivery.attempts = 0;
            Ok(())
        }
        _ => Err("event cannot be replayed".into()),
    }
}

fn ingest(
    state: &mut State,
    object: &serde_json::Map<String, Value>,
    now_ms: u64,
) -> Result<(Value, bool), String> {
    ensure_fields(object, &["op", "event"])?;
    let event = object
        .get("event")
        .ok_or_else(|| "ingest requires event".to_owned())?;
    let event = parse_event(event)?;
    ingest_event(state, &event, now_ms)
}

fn ingest_event(
    state: &mut State,
    event: &EventInput,
    now_ms: u64,
) -> Result<(Value, bool), String> {
    let matching: Vec<String> = state
        .subscriptions
        .values()
        .filter(|subscription| {
            subscription.is_active(now_ms)
                && subscription.matches(&event.source_id, &event.kind, &event.subject)
        })
        .map(|subscription| subscription.id.clone())
        .collect();
    let mut queued: u32 = 0;
    let mut duplicates: u32 = 0;
    for subscription_id in &matching {
        let key = dedup_key(subscription_id, &event.source_id, &event.event_id);
        if state.seen.contains_key(&key) {
            duplicates = duplicates.saturating_add(1);
            continue;
        }
        enqueue(state, subscription_id, event, key)?;
        queued = queued.saturating_add(1);
    }
    state.compact();
    let duplicate = queued == 0 && duplicates > 0;
    let response = json!({
        "accepted": true,
        "queued": queued,
        "matched": matching.len(),
        "duplicates": duplicates,
        "duplicate": duplicate,
    });
    Ok((response, queued > 0))
}

fn enqueue(
    state: &mut State,
    subscription_id: &str,
    event: &EventInput,
    key: String,
) -> Result<(), String> {
    let coalesce_index = state.deliveries.iter().position(|delivery| {
        state
            .subscriptions
            .get(subscription_id)
            .is_some_and(|s| is_notify_action(&s.action))
            && delivery.subscription_id == subscription_id
            && delivery.source_id == event.source_id
            && delivery.kind == event.kind
            && delivery.subject == event.subject
            && delivery.status == STATUS_PENDING
            && delivery.attempts == 0
    });
    if let Some(index) = coalesce_index {
        let old_cursor = state.deliveries[index].cursor;
        let old_discarded = state.deliveries[index].discarded;
        let cursor = state.next_cursor;
        state.next_cursor = state
            .next_cursor
            .checked_add(1)
            .ok_or_else(|| "channel cursor overflow".to_owned())?;
        state.deliveries.remove(index);
        state.aliases.insert(old_cursor, cursor);
        state.seen.insert(key, cursor);
        state.deliveries.push(Delivery {
            cursor,
            subscription_id: subscription_id.to_owned(),
            source_id: event.source_id.clone(),
            event_id: event.event_id.clone(),
            occurred_at: event.occurred_at,
            kind: event.kind.clone(),
            subject: event.subject.clone(),
            source_cursor: event.source_cursor.clone(),
            status: STATUS_PENDING.into(),
            attempts: 0,
            discarded: old_discarded.saturating_add(1),
            payload_bytes: event.payload_bytes,
            causes: event.causes.clone(),
        });
        return Ok(());
    }
    if state.deliveries.len() >= MAX_RECORDS {
        state.compact();
        if state.deliveries.len() >= MAX_RECORDS {
            return Err("channel outbox capacity exceeded".into());
        }
    }
    let cursor = state.next_cursor;
    state.next_cursor = state
        .next_cursor
        .checked_add(1)
        .ok_or_else(|| "channel cursor overflow".to_owned())?;
    state.seen.insert(key, cursor);
    state.deliveries.push(Delivery {
        cursor,
        subscription_id: subscription_id.to_owned(),
        source_id: event.source_id.clone(),
        event_id: event.event_id.clone(),
        occurred_at: event.occurred_at,
        kind: event.kind.clone(),
        subject: event.subject.clone(),
        source_cursor: event.source_cursor.clone(),
        status: STATUS_PENDING.into(),
        attempts: 0,
        discarded: 0,
        payload_bytes: event.payload_bytes,
        causes: event.causes.clone(),
    });
    Ok(())
}
