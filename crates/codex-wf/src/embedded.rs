//! Assets shipped inside the native binary; installation performs no download.
pub const WORKFLOW_SKILL: &str = include_str!("../../../skills/workflow/SKILL.md");
pub const WORKFLOW_API: &str = include_str!("../../../skills/workflow/references/api.md");
pub const MONITOR_SKILL: &str = include_str!("../../../skills/monitor/SKILL.md");
pub const LOOP_SKILL: &str = include_str!("../../../skills/loop/SKILL.md");
pub const MCP_CONFIG: &str = include_str!("../../../assets/mcp-server.toml");
pub const CODE_REVIEW_WORKFLOW: &str = wf_store::CODE_REVIEW_WORKFLOW;
pub use wf_store::BUILTIN_WORKFLOWS;
pub const CODE_REVIEW_SKILL: &str = include_str!("../../../skills/code-review/SKILL.md");
pub const CODE_REVIEW_POLICY: &str = include_str!("../../../skills/code-review/agents/openai.yaml");
pub const ULTRACODE_SKILL: &str = include_str!("../../../skills/ultracode/SKILL.md");
pub const ULTRACODE_POLICY: &str = include_str!("../../../skills/ultracode/agents/openai.yaml");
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
