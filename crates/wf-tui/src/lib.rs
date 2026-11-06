//! Replayable terminal state, independent of terminal I/O and the agent engine.
mod model;
mod reader;
mod theme;
pub mod views;
pub use model::{AgentModel, AgentState, PhaseCounts, RunModel, ToolCall};
pub use reader::EventReader;
pub use views::{AgentFilter, Dialog, RenderState, View, render};
