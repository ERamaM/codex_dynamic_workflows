use super::Client;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wf_core::{AgentEvent, ApprovalDecision, ApprovalRequest};

const COMMAND: &str = "item/commandExecution/requestApproval";
const FILE_CHANGE: &str = "item/fileChange/requestApproval";
const PERMISSIONS: &str = "item/permissions/requestApproval";

pub(super) fn policy(interactive: bool) -> Value {
    if interactive {
        // Only rule prompts are passed to the operator. The server rejects
        // shell requests to override the current filesystem/network sandbox.
        json!({"granular":{
            "sandbox_approval":false,
            "rules":true,
            "skill_approval":false,
            "request_permissions":false,
            "mcp_elicitations":false,
        }})
    } else {
        json!("never")
    }
}

pub(super) fn is_review(method: &str) -> bool {
    matches!(method, COMMAND | FILE_CHANGE | PERMISSIONS)
}

pub(super) fn response(id: &Value, method: &str, allowed: bool) -> Value {
    match method {
        COMMAND => {
            json!({"id":id,"result":{"decision":if allowed { "accept" } else { "decline" }}})
        }
        FILE_CHANGE => json!({"id":id,"result":{"decision":"decline"}}),
        PERMISSIONS => json!({"id":id,"result":{"permissions":{},"scope":"turn"}}),
        _ => json!({"id":id,"error":{"code":-32601,"message":"unsupported workflow request"}}),
    }
}

pub(super) fn request(frame: &Value, agent: &str, interactive: bool) -> ApprovalRequest {
    let method = frame["method"].as_str().unwrap_or_default();
    let params = &frame["params"];
    let kind = params["kind"].as_str().unwrap_or("command");
    let command = params["command"].as_str();
    let cwd = params["cwd"].as_str();
    let mut blocked = if method == COMMAND
        && matches!(kind, "command" | "humanCommand")
        && params["networkApprovalContext"].is_null()
        && (params["additionalPermissions"].is_null()
            || params["additionalPermissions"]
                .as_object()
                .is_some_and(serde_json::Map::is_empty))
        && !command.is_none_or(str::is_empty)
        && !cwd.is_none_or(str::is_empty)
    {
        None
    } else {
        Some("request cannot be confirmed within the workflow sandbox".to_owned())
    };
    let description = format!(
        "{}\nDirectory: {}",
        command.unwrap_or(method),
        cwd.unwrap_or("(not reported)")
    );
    if description.len() > 4096 {
        blocked = Some("approval description exceeds 4096 bytes".into());
    }
    if !interactive {
        blocked = Some("interactive approvals are disabled".into());
    }
    let reuse_key = (blocked.is_none() && kind == "command")
        .then(|| json!([command, cwd, params["environmentId"], params["reason"]]).to_string());
    ApprovalRequest {
        agent_id: agent.into(),
        kind: if method == COMMAND {
            kind.into()
        } else {
            method.into()
        },
        summary: description[..description.floor_char_boundary(description.len().min(4096))].into(),
        blocked,
        reuse_key,
    }
}

pub(super) async fn review(
    client: &Client,
    frame: Value,
    agent: Option<&str>,
    events: &mpsc::Sender<AgentEvent>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let (Some(handler), Some(agent)) = (&client.approvals, agent) else {
        return client.respond(&frame, false).await;
    };
    let request = request(&frame, agent, client.interactive());
    let blocked = request.blocked.is_some();
    let decision = handler.review(request, cancel.clone()).await;
    let allowed = !blocked
        && !cancel.is_cancelled()
        && matches!(
            decision,
            ApprovalDecision::ApproveOnce | ApprovalDecision::ApproveForAgent
        );
    let reply = client.respond(&frame, allowed).await;
    if let ApprovalDecision::Deny { reason } = decision {
        let _ = events
            .send(AgentEvent::Diagnostic {
                message: reason.unwrap_or_else(|| "operator denied tool approval".into()),
            })
            .await;
    }
    reply
}

pub(super) fn same_policy(actual: &Value, expected: &Value) -> bool {
    let Some(required) = expected["granular"].as_object() else {
        return actual == expected;
    };
    let Some(reported) = actual["granular"].as_object() else {
        return false;
    };
    required
        .iter()
        .all(|(name, value)| reported.get(name) == Some(value))
}
