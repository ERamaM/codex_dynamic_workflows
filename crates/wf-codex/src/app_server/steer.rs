use super::Client;
use futures_util::FutureExt;
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, time::Duration};
use tokio::sync::{mpsc, oneshot};
use wf_core::{SteerReceipt, SteerRequest};

const MAX_MESSAGE_BYTES: usize = 8192;
const STEER_DEADLINE: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub(super) enum SteerRpcResult {
    Reply {
        result: Result<Value, String>,
        sequence: u64,
    },
    Failed(String),
    TimedOut,
}

pub(super) struct PendingSteer<'a> {
    expected_turn: String,
    reply: Option<oneshot::Sender<SteerReceipt>>,
    rpc: Pin<Box<dyn Future<Output = SteerRpcResult> + Send + 'a>>,
}

impl<'a> PendingSteer<'a> {
    pub(super) fn start(
        client: &'a Client,
        thread: &str,
        expected_turn: &str,
        message: &str,
        reply: oneshot::Sender<SteerReceipt>,
    ) -> Self {
        let params = json!({
            "threadId": thread,
            "expectedTurnId": expected_turn,
            "input": [{"type": "text", "text": message, "text_elements": []}],
        });
        let call = client.call_ordered("turn/steer", params);
        let rpc = Box::pin(async move {
            match tokio::time::timeout(STEER_DEADLINE, call).await {
                Ok(Ok((result, sequence))) => SteerRpcResult::Reply { result, sequence },
                Ok(Err(error)) => SteerRpcResult::Failed(error),
                Err(_) => SteerRpcResult::TimedOut,
            }
        });
        Self {
            expected_turn: expected_turn.to_owned(),
            reply: Some(reply),
            rpc,
        }
    }

    pub(super) async fn result(&mut self) -> SteerRpcResult {
        self.rpc.as_mut().await
    }

    pub(super) fn complete(self, result: Option<SteerRpcResult>) {
        let receipt = result.map_or(SteerReceipt::Uncertain, |result| {
            classify(&self.expected_turn, result)
        });
        self.settle(receipt);
    }

    pub(super) fn complete_before_terminal(self, completion_sequence: u64) {
        let mut pending = self;
        let ready = pending.rpc.as_mut().now_or_never();
        let receipt = if let Some(SteerRpcResult::Reply { result, sequence }) = ready
            && sequence < completion_sequence
        {
            classify(
                &pending.expected_turn,
                SteerRpcResult::Reply { result, sequence },
            )
        } else {
            SteerReceipt::Uncertain
        };
        pending.settle(receipt);
    }

    pub(super) fn uncertain(self) {
        self.settle(SteerReceipt::Uncertain);
    }

    fn settle(mut self, receipt: SteerReceipt) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(receipt);
        }
    }
}

impl Drop for PendingSteer<'_> {
    fn drop(&mut self) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(SteerReceipt::Uncertain);
        }
    }
}

fn classify(expected_turn: &str, result: SteerRpcResult) -> SteerReceipt {
    match result {
        SteerRpcResult::TimedOut => SteerReceipt::Uncertain,
        SteerRpcResult::Failed(error) => classify_error(&error),
        SteerRpcResult::Reply { result, .. } => classify_response(expected_turn, result),
    }
}

fn classify_response(expected_turn: &str, result: Result<Value, String>) -> SteerReceipt {
    match result {
        Ok(value) => match value.get("turnId").and_then(Value::as_str) {
            Some(turn) if !expected_turn.is_empty() && turn == expected_turn => {
                SteerReceipt::Accepted
            }
            _ => SteerReceipt::Uncertain,
        },
        Err(error) => classify_error(&error),
    }
}

fn classify_error(error: &str) -> SteerReceipt {
    let error = error.to_ascii_lowercase();
    if error.contains("unsupported")
        || error.contains("not supported")
        || error.contains("method not found")
        || error.contains("method_not_found")
        || error.contains("unknown method")
        || error.contains("not implemented")
        || error.contains("not_implemented")
    {
        SteerReceipt::Unsupported
    } else if error.contains("timeout")
        || error.contains("timed out")
        || error.contains("connection")
        || error.contains("disconnect")
        || error.contains("closed")
        || error.contains("broken pipe")
    {
        SteerReceipt::Uncertain
    } else {
        SteerReceipt::Rejected
    }
}

pub(super) fn message_valid(message: &str) -> bool {
    !message.is_empty() && message.len() <= MAX_MESSAGE_BYTES
}

pub(super) fn reject(reply: oneshot::Sender<SteerReceipt>) {
    let _ = reply.send(SteerReceipt::Rejected);
}

pub(super) fn reject_pending(steering: &mut Option<mpsc::Receiver<SteerRequest>>) {
    if let Some(receiver) = steering.as_mut() {
        receiver.close();
        while let Ok(request) = receiver.try_recv() {
            reject(request.reply);
        }
    }
    *steering = None;
}

pub(super) async fn next_received(
    steering: &mut Option<mpsc::Receiver<SteerRequest>>,
) -> Option<SteerRequest> {
    match steering {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

pub(super) async fn next_turn_request(
    steering: &tokio::sync::Mutex<Option<mpsc::Receiver<SteerRequest>>>,
) -> Option<SteerRequest> {
    let mut guard = steering.lock().await;
    match guard.as_mut() {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

pub(super) async fn pending_result(
    pending: &mut Option<PendingSteer<'_>>,
) -> Option<SteerRpcResult> {
    match pending {
        Some(pending) => Some(pending.result().await),
        None => std::future::pending().await,
    }
}
