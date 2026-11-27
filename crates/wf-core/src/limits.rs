//! Explicit execution limits, independent of a process or terminal.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub max_concurrent: usize,
    pub max_agents: usize,
    pub max_items: usize,
    pub max_child_depth: usize,
    pub large_warning: usize,
    pub script_memory: usize,
    pub script_stall: Duration,
    pub default_agent_stall_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        Self {
            max_concurrent: default_concurrency(cpus),
            max_agents: 1000,
            max_items: 4096,
            max_child_depth: 4,
            large_warning: 25,
            script_memory: 64 * 1024 * 1024,
            script_stall: Duration::from_secs(30),
            default_agent_stall_ms: 600_000,
        }
    }
}

#[must_use]
pub fn default_concurrency(cpus: usize) -> usize {
    cpus.saturating_sub(2).clamp(1, 6)
}
