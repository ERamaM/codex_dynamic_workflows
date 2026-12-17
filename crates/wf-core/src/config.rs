use crate::Limits;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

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
    pub auto_resume_quota: bool,
    pub cache_warmup: bool,
    pub routing_policy: Option<RoutingPolicy>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingComplexity {
    #[default]
    Low,
    Medium,
    High,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoutingRule {
    pub role: Option<String>,
    pub complexity: Option<RoutingComplexity>,
    pub model: String,
    pub effort: Option<String>,
}

impl RoutingRule {
    fn matches(&self, role: Option<&str>, complexity: RoutingComplexity) -> bool {
        let role_matches = match &self.role {
            Some(expected) => role.is_some_and(|actual| actual.eq_ignore_ascii_case(expected)),
            None => true,
        };
        role_matches
            && self
                .complexity
                .is_none_or(|expected| expected == complexity)
    }

    fn specificity(&self) -> u8 {
        u8::from(self.role.is_some()) * 2 + u8::from(self.complexity.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoutingPolicy {
    pub allowed_models: Vec<String>,
    pub rules: Vec<RoutingRule>,
    pub medium_complexity_bytes: usize,
    pub high_complexity_bytes: usize,
}

impl Default for RoutingPolicy {
    fn default() -> Self {
        Self {
            allowed_models: Vec::new(),
            rules: Vec::new(),
            medium_complexity_bytes: 512,
            high_complexity_bytes: 4096,
        }
    }
}

impl RoutingPolicy {
    /// # Errors
    /// Rejects empty or duplicate allowlists, unsupported models, invalid
    /// selectors, non-monotonic complexity thresholds and duplicate rules.
    pub fn validate(&self) -> Result<(), String> {
        if self.allowed_models.is_empty() {
            return Err("routing_policy.allowed_models must not be empty".into());
        }
        let mut allowed = BTreeSet::new();
        for model in &self.allowed_models {
            if !valid_model_name(model) {
                return Err(
                    "routing_policy.allowed_models entries must be valid model names".into(),
                );
            }
            if !allowed.insert(model.as_str()) {
                return Err(format!("routing_policy.allowed_models duplicates {model}"));
            }
        }
        if self.medium_complexity_bytes == 0
            || self.high_complexity_bytes <= self.medium_complexity_bytes
        {
            return Err(
                "routing_policy complexity thresholds must be positive and high must exceed medium"
                    .into(),
            );
        }
        if self.rules.is_empty() {
            return Err("routing_policy.rules must not be empty".into());
        }
        let mut seen = BTreeSet::new();
        for rule in &self.rules {
            validate_rule(rule, &allowed, &mut seen)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn classify(&self, prompt: &str, has_schema: bool) -> RoutingComplexity {
        if has_schema || prompt.len() >= self.high_complexity_bytes {
            RoutingComplexity::High
        } else if prompt.len() >= self.medium_complexity_bytes {
            RoutingComplexity::Medium
        } else {
            RoutingComplexity::Low
        }
    }

    #[must_use]
    pub fn resolve(
        &self,
        role: Option<&str>,
        complexity: RoutingComplexity,
    ) -> Option<&RoutingRule> {
        let mut selected: Option<(u8, &RoutingRule)> = None;
        for rule in &self.rules {
            if !rule.matches(role, complexity) {
                continue;
            }
            let score = rule.specificity();
            if selected.is_none_or(|(best, _)| score > best) {
                selected = Some((score, rule));
            }
        }
        selected.map(|(_, rule)| rule)
    }
}

fn validate_rule(
    rule: &RoutingRule,
    allowed: &BTreeSet<&str>,
    seen: &mut BTreeSet<(Option<String>, Option<RoutingComplexity>)>,
) -> Result<(), String> {
    if let Some(role) = &rule.role
        && (role.trim().is_empty()
            || role != role.trim()
            || role.len() > 128
            || role.chars().any(char::is_control))
    {
        return Err("routing_policy rule role must be a nonempty name of at most 128 bytes".into());
    }
    if !valid_model_name(&rule.model) {
        return Err("routing_policy rule model must be a valid model name".into());
    }
    if !allowed.contains(rule.model.as_str()) {
        return Err(format!(
            "routing_policy rule model is not allowed: {}",
            rule.model
        ));
    }
    if rule
        .effort
        .as_deref()
        .is_some_and(|effort| !valid_effort(effort))
    {
        return Err("routing_policy rule effort is invalid".into());
    }
    let selector = (
        rule.role.as_ref().map(|role| role.to_ascii_lowercase()),
        rule.complexity,
    );
    if !seen.insert(selector) {
        return Err("routing_policy has duplicate rule selectors".into());
    }
    Ok(())
}

fn valid_model_name(model: &str) -> bool {
    !model.trim().is_empty() && model.len() <= 128 && !model.chars().any(char::is_control)
}

fn valid_effort(effort: &str) -> bool {
    matches!(
        effort,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    )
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
        if self
            .defaults
            .model
            .as_deref()
            .is_some_and(|model| !valid_model_name(model))
        {
            return Err("defaults.model must be a nonempty model name of at most 128 bytes".into());
        }
        if self
            .defaults
            .effort
            .as_deref()
            .is_some_and(|effort| !valid_effort(effort))
        {
            return Err("defaults.effort is invalid".into());
        }
        if let Some(policy) = &self.routing_policy {
            policy.validate()?;
        }
        Ok(())
    }
}
