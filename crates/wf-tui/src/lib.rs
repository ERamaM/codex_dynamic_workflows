//! Replayable terminal state, independent of terminal I/O and the agent engine.
mod model;
mod reader;
pub use model::{AgentModel, AgentState, PhaseCounts, RunModel, ToolCall};
pub use reader::EventReader;
