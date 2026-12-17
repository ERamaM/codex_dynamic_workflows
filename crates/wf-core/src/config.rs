use crate::Limits;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkflowConfig {
    pub limits: LimitConfig,
    pub defaults: AgentDefaults,
    pub backend: BackendConfig,
    pub budget: BudgetConfig,
    pub approvals: ApprovalConfig,
    pub panel: PanelConfig,
    pub retention: RetentionConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimitConfig {
    pub max_concurrent: usize,
    pub max_child_depth: usize,
    pub large_warning: usize,
    pub default_stall_ms: u64,
    pub default_timeout_ms: u64,
}

impl Default for LimitConfig {
    fn default() -> Self {
        let limits = Limits::default();
        Self {
            max_concurrent: limits.max_concurrent,
            max_child_depth: limits.max_child_depth,
            large_warning: limits.large_warning,
            default_stall_ms: limits.default_agent_stall_ms,
            default_timeout_ms: 0,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentDefaults {
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendMode {
    #[default]
    Auto,
    AppServer,
    Exec,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackendConfig {
    pub mode: BackendMode,
}

impl BackendMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::AppServer => "app-server",
            Self::Exec => "exec",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetMode {
    #[default]
    Effective,
    Gross,
}

impl BudgetMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Effective => "effective",
            Self::Gross => "gross",
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BudgetConfig {
    pub mode: BudgetMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApprovalConfig {
    pub interactive: bool,
    pub timeout_secs: u64,
}

impl Default for ApprovalConfig {
    fn default() -> Self {
        Self {
            interactive: true,
            timeout_secs: 120,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelPreference {
    #[default]
    Auto,
    Wt,
    Tmux,
    Wezterm,
    Kitty,
    Ghostty,
    Zellij,
    Web,
    Manual,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelSurface {
    #[default]
    Auto,
    Text,
    Inline,
    Browser,
    External,
}

impl PanelSurface {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Text => "text",
            Self::Inline => "inline",
            Self::Browser => "browser",
            Self::External => "external",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PanelConfig {
    pub auto_open: bool,
    pub preferred: PanelPreference,
    pub split_size: f64,
    /// Optional M15 integrated surface profile. Absent keeps the v2 behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<PanelSurface>,
}

impl Default for PanelConfig {
    fn default() -> Self {
        Self {
            auto_open: true,
            preferred: PanelPreference::Auto,
            split_size: 0.45,
            surface: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionConfig {
    pub auto_clean_days: Option<u64>,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            auto_clean_days: Some(30),
        }
    }
}

impl RetentionConfig {
    #[must_use]
    pub fn clean_days(&self) -> Option<u64> {
        self.auto_clean_days.filter(|days| *days != 0)
    }
}

impl WorkflowConfig {
    #[must_use]
    pub fn engine_limits(&self) -> Limits {
        Limits {
            max_concurrent: self.limits.max_concurrent,
            max_child_depth: self.limits.max_child_depth,
            large_warning: self.limits.large_warning,
            default_agent_stall_ms: self.limits.default_stall_ms,
            ..Limits::default()
        }
    }
    /// # Errors
    /// Reports values outside the fixed runtime bounds.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=16).contains(&self.limits.max_concurrent) {
            return Err("limits.max_concurrent must be between 1 and 16".into());
        }
        if self.limits.max_child_depth > 4 {
            return Err("limits.max_child_depth must be at most 4".into());
        }
        if !(1..=1000).contains(&self.limits.large_warning) {
            return Err("limits.large_warning must be between 1 and 1000".into());
        }
        if !(1_000..=86_400_000).contains(&self.limits.default_stall_ms) {
            return Err("limits.default_stall_ms must be between 1000 and 86400000".into());
        }
        if self.limits.default_timeout_ms != 0
            && !(1_000..=86_400_000).contains(&self.limits.default_timeout_ms)
        {
            return Err("limits.default_timeout_ms must be 0 or between 1000 and 86400000".into());
        }
        if !(10..=600).contains(&self.approvals.timeout_secs) {
            return Err("approvals.timeout_secs must be between 10 and 600".into());
        }
        if !(0.2..=0.7).contains(&self.panel.split_size) {
            return Err("panel.split_size must be between 0.2 and 0.7".into());
        }
        if self
            .retention
            .clean_days()
            .is_some_and(|days| days.checked_mul(86_400).is_none())
        {
            return Err("retention.auto_clean_days overflows".into());
        }
        if self.defaults.model.as_ref().is_some_and(|model| {
            model.trim().is_empty() || model.len() > 128 || model.chars().any(char::is_control)
        }) {
            return Err("defaults.model must be a nonempty model name of at most 128 bytes".into());
        }
        if self.defaults.effort.as_deref().is_some_and(|effort| {
            !matches!(
                effort,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        }) {
            return Err("defaults.effort is invalid".into());
        }
        Ok(())
    }
}
