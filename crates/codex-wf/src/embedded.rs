//! Assets shipped inside the native binary; installation performs no download.
pub const WORKFLOW_SKILL: &str = include_str!("../../../skills/workflow/SKILL.md");
pub const WORKFLOW_API: &str = include_str!("../../../skills/workflow/references/api.md");
pub const MONITOR_SKILL: &str = include_str!("../../../skills/monitor/SKILL.md");
pub const LOOP_SKILL: &str = include_str!("../../../skills/loop/SKILL.md");
pub const MCP_CONFIG: &str = include_str!("../../../assets/mcp-server.toml");
pub const AGENT_TYPES: &[(&str, &str)] = &[
    (
        "general-purpose",
        include_str!("../../../assets/agents/general-purpose.toml"),
    ),
    (
        "explore",
        include_str!("../../../assets/agents/explore.toml"),
    ),
    ("plan", include_str!("../../../assets/agents/plan.toml")),
    (
        "code-reviewer",
        include_str!("../../../assets/agents/code-reviewer.toml"),
    ),
];
