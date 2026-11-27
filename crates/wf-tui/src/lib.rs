//! Replayable terminal state, independent of terminal I/O and the agent engine.
mod app;
mod input;
mod model;
mod reader;
pub mod terminal;
mod theme;
pub mod views;
pub use app::{App, RetryRequest};
pub use model::{AgentModel, AgentState, PhaseCounts, RunModel, ToolCall};
pub use reader::{EventReader, ObservedEvent};
pub use views::{AgentFilter, Dialog, ProgressRow, RenderState, TracePage, View, render};
