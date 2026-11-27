//! Token counts carried across backend telemetry, journal replay and budgets.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TokenUsage {
    pub input: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub cached_input: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_write_input: u64,
    pub output: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub reasoning_output: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // Serde passes predicates a field reference.
const fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl TokenUsage {
    #[must_use]
    pub const fn from_counts(input: u64, output: u64) -> Self {
        Self {
            input,
            output,
            cached_input: 0,
            cache_write_input: 0,
            reasoning_output: 0,
        }
    }

    #[must_use]
    pub const fn uncached_input(self) -> u64 {
        self.input.saturating_sub(self.cached_input)
    }

    #[must_use]
    pub const fn effective_total(self) -> u64 {
        self.uncached_input().saturating_add(self.output)
    }

    #[must_use]
    pub const fn gross_total(self) -> u64 {
        self.input.saturating_add(self.output)
    }

    #[must_use]
    pub const fn total(self, mode: crate::config::BudgetMode) -> u64 {
        match mode {
            crate::config::BudgetMode::Effective => self.effective_total(),
            crate::config::BudgetMode::Gross => self.gross_total(),
        }
    }

    #[must_use]
    pub const fn since(self, baseline: Self) -> Self {
        Self {
            input: self.input.saturating_sub(baseline.input),
            cached_input: self.cached_input.saturating_sub(baseline.cached_input),
            cache_write_input: self
                .cache_write_input
                .saturating_sub(baseline.cache_write_input),
            output: self.output.saturating_sub(baseline.output),
            reasoning_output: self
                .reasoning_output
                .saturating_sub(baseline.reasoning_output),
        }
    }

    pub fn accumulate(&mut self, observed: Self) {
        self.input = self.input.saturating_add(observed.input);
        self.cached_input = self.cached_input.saturating_add(observed.cached_input);
        self.cache_write_input = self
            .cache_write_input
            .saturating_add(observed.cache_write_input);
        self.output = self.output.saturating_add(observed.output);
        self.reasoning_output = self
            .reasoning_output
            .saturating_add(observed.reasoning_output);
    }

    #[must_use]
    pub fn breakdown(self) -> Value {
        json!({
            "input": self.input,
            "cachedInput": self.cached_input,
            "uncachedInput": self.uncached_input(),
            "cacheWriteInput": self.cache_write_input,
            "output": self.output,
            "reasoningOutput": self.reasoning_output,
            "effectiveTotal": self.effective_total(),
            "grossTotal": self.gross_total(),
        })
    }
}
