use wf_core::{ControlCommand, ModelDefaults};

/// Maximum accepted steering message size in UTF-8 bytes.
pub(crate) const MAX_MESSAGE_BYTES: usize = 8192;
const MAX_AGENT_ID_BYTES: usize = 128;

/// # Errors
/// Rejects empty, oversized or control-bearing agent identifiers.
pub(crate) fn validate_agent_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > MAX_AGENT_ID_BYTES
        || id.trim() != id
        || id.chars().any(char::is_control)
    {
        return Err(
            "agent_id must be nonempty, at most 128 bytes, with no surrounding whitespace or control characters"
                .into(),
        );
    }
    Ok(())
}

/// # Errors
/// Rejects the non-positive first generation value.
pub(crate) fn validate_generation(generation: u32) -> Result<(), String> {
    if generation == 0 {
        return Err("generation must be at least 1".into());
    }
    Ok(())
}

/// # Errors
/// Rejects steering messages outside 1 to 8192 UTF-8 bytes.
pub(crate) fn validate_message(message: &str) -> Result<(), String> {
    if message.is_empty() || message.len() > MAX_MESSAGE_BYTES {
        return Err("message must contain between 1 and 8192 UTF-8 bytes".into());
    }
    Ok(())
}

/// # Errors
/// Rejects invalid explicit model or reasoning effort overrides.
pub(crate) fn validate_overrides(model: Option<&str>, effort: Option<&str>) -> Result<(), String> {
    ModelDefaults {
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
    }
    .validate()
}

/// # Errors
/// Rejects invalid identities, generations, messages or overrides in agent commands.
pub(crate) fn validate_agent_command(command: &ControlCommand) -> Result<(), String> {
    match command {
        ControlCommand::InspectAgent { id, generation }
        | ControlCommand::StopAgent { id, generation } => {
            validate_agent_id(id)?;
            validate_generation(*generation)
        }
        ControlCommand::RestartAgent {
            id,
            generation,
            model_override,
            effort_override,
        } => {
            validate_agent_id(id)?;
            validate_generation(*generation)?;
            validate_overrides(model_override.as_deref(), effort_override.as_deref())
        }
        ControlCommand::SteerAgent {
            id,
            generation,
            message,
        } => {
            validate_agent_id(id)?;
            validate_generation(*generation)?;
            validate_message(message)
        }
        ControlCommand::Pause
        | ControlCommand::Continue
        | ControlCommand::Stop
        | ControlCommand::Status
        | ControlCommand::RespondApproval { .. }
        | ControlCommand::RegisterInteractive { .. } => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_limit_is_measured_in_utf8_bytes() {
        assert!(validate_message("a").is_ok());
        assert!(validate_message(&"x".repeat(MAX_MESSAGE_BYTES)).is_ok());
        assert!(validate_message(&"x".repeat(MAX_MESSAGE_BYTES + 1)).is_err());
        assert!(validate_message(&"é".repeat(MAX_MESSAGE_BYTES / 2)).is_ok());
        assert!(validate_message(&"é".repeat(MAX_MESSAGE_BYTES / 2 + 1)).is_err());
        assert!(validate_message("").is_err());
    }

    #[test]
    fn agent_commands_validate_generation_identity_and_overrides() {
        assert!(validate_generation(0).is_err());
        assert!(validate_generation(1).is_ok());
        assert!(validate_agent_id("").is_err());
        assert!(validate_agent_id(" agent-1").is_err());
        assert!(validate_agent_id("agent-1").is_ok());
        assert!(
            validate_agent_command(&ControlCommand::StopAgent {
                id: "agent-1".into(),
                generation: 0,
            })
            .is_err()
        );
        assert!(
            validate_agent_command(&ControlCommand::RestartAgent {
                id: "agent-1".into(),
                generation: 1,
                model_override: None,
                effort_override: Some("invalid".into()),
            })
            .is_err()
        );
        assert!(
            validate_agent_command(&ControlCommand::SteerAgent {
                id: "agent-1".into(),
                generation: 1,
                message: "x".repeat(MAX_MESSAGE_BYTES + 1),
            })
            .is_err()
        );
    }
}
