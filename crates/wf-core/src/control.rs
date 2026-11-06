use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlCommand {
    Pause,
    Continue,
    Stop,
    StopAgent { id: String },
    RestartAgent { id: String },
    Status,
}
