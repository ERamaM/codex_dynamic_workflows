use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) const STATE_VERSION: u32 = 1;
pub(crate) const MAX_ATTEMPTS: u32 = 3;
pub(crate) const MAX_RECORDS: usize = 8192;
pub(crate) const MAX_SUBSCRIPTIONS: usize = 256;
pub(crate) const MAX_SEEN: usize = 16_384;
pub(crate) const MAX_ALIASES: usize = 16_384;

pub(crate) const STATUS_PENDING: &str = "pending";
pub(crate) const STATUS_SENT: &str = "sent";
pub(crate) const STATUS_ACKED: &str = "acked";
pub(crate) const STATUS_FAILED: &str = "failed";
pub(crate) const STATUS_COALESCED: &str = "coalesced";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Subscription {
    pub id: String,
    pub source_id: String,
    pub kinds: Vec<String>,
    pub filter: Option<String>,
    pub expires_at: u64,
    pub paused: bool,
    pub action: Value,
}

impl Subscription {
    pub(crate) fn is_active(&self, now_ms: u64) -> bool {
        !self.paused && now_ms < self.expires_at
    }

    pub(crate) fn matches(&self, source_id: &str, kind: &str, subject: &str) -> bool {
        self.source_id == source_id
            && self
                .kinds
                .iter()
                .any(|candidate| candidate == "*" || candidate == kind)
            && self
                .filter
                .as_deref()
                .is_none_or(|prefix| subject.starts_with(prefix))
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "id": &self.id,
            "sourceId": &self.source_id,
            "kinds": &self.kinds,
            "filter": &self.filter,
            "expiresAt": self.expires_at,
            "paused": self.paused,
            "action": &self.action,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delivery {
    pub cursor: u64,
    pub subscription_id: String,
    pub source_id: String,
    pub event_id: String,
    pub occurred_at: u64,
    pub kind: String,
    pub subject: String,
    pub source_cursor: String,
    pub status: String,
    pub attempts: u32,
    pub discarded: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_bytes: Option<u64>,
    #[serde(default)]
    pub causes: Vec<String>,
}

impl Delivery {
    pub(crate) fn to_json(&self) -> Value {
        let mut value = json!({
            "cursor": self.cursor,
            "id": &self.subscription_id,
            "subscriptionId": &self.subscription_id,
            "sourceId": &self.source_id,
            "eventId": &self.event_id,
            "occurredAt": self.occurred_at,
            "kind": &self.kind,
            "subject": &self.subject,
            "sourceCursor": &self.source_cursor,
            "eventCursor": &self.source_cursor,
            "status": &self.status,
            "trust": "untrusted",
            "causedBy":self.causes,
            "attempts": self.attempts,
            "discarded": self.discarded,
            "dropped": self.discarded,
            "coalesced": self.discarded > 0,
            "coalescedCount": self.discarded,
        });
        if let (Some(bytes), Some(object)) = (self.payload_bytes, value.as_object_mut()) {
            object.insert("payloadBytes".into(), json!(bytes));
        }
        value
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct State {
    pub version: u32,
    #[serde(default)]
    pub clock_ms: u64,
    pub next_cursor: u64,
    pub subscriptions: BTreeMap<String, Subscription>,
    pub deliveries: Vec<Delivery>,
    #[serde(default)]
    pub aliases: BTreeMap<u64, u64>,
    #[serde(default)]
    pub seen: BTreeMap<String, u64>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            clock_ms: 0,
            next_cursor: 1,
            subscriptions: BTreeMap::new(),
            deliveries: Vec::new(),
            aliases: BTreeMap::new(),
            seen: BTreeMap::new(),
        }
    }
}

impl State {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.version != STATE_VERSION || self.next_cursor == 0 {
            return Err("unsupported or corrupt channel state".into());
        }
        Ok(())
    }

    pub(crate) fn top_cursor(&self, requested: u64) -> u64 {
        self.next_cursor.saturating_sub(1).max(requested)
    }

    pub(crate) fn resolve_cursor(&self, cursor: u64) -> Option<u64> {
        let mut current = cursor;
        for _ in 0..=self.aliases.len() {
            if let Some(next) = self.aliases.get(&current).copied() {
                if next == current {
                    return None;
                }
                current = next;
            } else {
                return self
                    .deliveries
                    .iter()
                    .any(|delivery| delivery.cursor == current)
                    .then_some(current);
            }
        }
        None
    }

    pub(crate) fn delivery_index(&self, cursor: u64) -> Option<usize> {
        let resolved = self.resolve_cursor(cursor)?;
        self.deliveries
            .iter()
            .position(|delivery| delivery.cursor == resolved)
    }

    pub(crate) fn compact(&mut self) {
        while self.aliases.len() > MAX_ALIASES
            && let Some(first) = self.aliases.keys().next().copied()
        {
            self.aliases.remove(&first);
        }
        while self.seen.len() > MAX_SEEN
            && let Some(first) = self.seen.keys().next().cloned()
        {
            self.seen.remove(&first);
        }
        if self.deliveries.len() < MAX_RECORDS {
            return;
        }
        let excess = self.deliveries.len() + 1 - MAX_RECORDS;
        let mut removable: Vec<(u8, u64)> = self
            .deliveries
            .iter()
            .filter_map(|delivery| {
                let priority = match delivery.status.as_str() {
                    STATUS_ACKED | STATUS_COALESCED => 0,
                    STATUS_FAILED => 1,
                    _ => return None,
                };
                Some((priority, delivery.cursor))
            })
            .collect();
        removable.sort_unstable();
        let remove: Vec<u64> = removable
            .into_iter()
            .take(excess)
            .map(|(_, cursor)| cursor)
            .collect();
        self.deliveries
            .retain(|delivery| !remove.contains(&delivery.cursor));
    }
}

pub(crate) fn dedup_key(subscription: &str, source: &str, event: &str) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}",
        subscription.len(),
        subscription,
        source.len(),
        source,
        event.len(),
        event
    )
}

#[must_use]
pub(crate) fn is_notify_action(action: &Value) -> bool {
    match action {
        Value::String(value) => value == "notify",
        Value::Object(object) => {
            object.get("type").and_then(Value::as_str) == Some("notify")
                || object.get("kind").and_then(Value::as_str) == Some("notify")
                || object.get("action").and_then(Value::as_str) == Some("notify")
        }
        _ => false,
    }
}
