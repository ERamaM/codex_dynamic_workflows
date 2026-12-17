//! Integrated surface selection and accessible fallback actions (M15).
use crate::integration::ui::negotiate_mcp_app;
use serde::Serialize;
use serde_json::{Value, json};
use wf_core::config::{PanelConfig, PanelPreference};

pub const SURFACES: [&str; 4] = ["text", "inline", "browser", "external"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceDecision {
    pub configured: String,
    pub selected: String,
    pub renderer: bool,
    pub external: bool,
    pub manual: bool,
    pub fallback: String,
    pub command: String,
    pub warning: Option<String>,
}

#[must_use]
pub fn actions() -> Vec<Value> {
    vec![
        json!({"id":"pause","label":"Pause","ariaLabel":"Pause workflow","tool":"workflow_control","action":"pause"}),
        json!({"id":"continue","label":"Continue","ariaLabel":"Continue workflow","tool":"workflow_control","action":"continue"}),
        json!({"id":"stop","label":"Stop","ariaLabel":"Stop workflow","tool":"workflow_control","action":"stop"}),
        json!({"id":"detail","label":"Detail","ariaLabel":"Show workflow detail","tool":"workflow_status","detail":true}),
    ]
}

fn manual_command(run_id: &str, subcommand: &str) -> String {
    format!("codex-wf {subcommand} {run_id}")
}

#[must_use]
pub fn decide(
    panel: &PanelConfig,
    client_capabilities: &Value,
    explicit: bool,
    run_id: &str,
) -> SurfaceDecision {
    let negotiation = negotiate_mcp_app(client_capabilities);
    let renderer = negotiation.renderer;
    let configured = panel.surface.map_or("v2", |surface| surface.as_str());
    let mut decision = SurfaceDecision {
        configured: configured.into(),
        selected: "text".into(),
        renderer,
        external: false,
        manual: false,
        fallback: "text".into(),
        command: manual_command(run_id, "watch"),
        warning: None,
    };
    match panel.surface {
        None => {
            decision.selected = match panel.preferred {
                PanelPreference::Web => "browser",
                PanelPreference::Manual => "text",
                _ if !explicit && !panel.auto_open => "text",
                _ => "external",
            }
            .into();
            if decision.selected == "browser" {
                decision.command = manual_command(run_id, "ui");
                decision.manual = true;
            } else if decision.selected == "external" {
                decision.external = explicit || panel.auto_open;
                decision.manual = !decision.external;
            } else {
                decision.manual = true;
            }
        }
        Some(wf_core::config::PanelSurface::Auto) => {
            if explicit {
                decision.selected = "external".into();
                decision.external = true;
            } else if renderer {
                decision.selected = "inline".into();
            } else {
                decision.selected = "text".into();
            }
        }
        Some(wf_core::config::PanelSurface::Text) => {
            decision.selected = "text".into();
            decision.manual = true;
        }
        Some(wf_core::config::PanelSurface::Inline) => {
            if renderer {
                decision.selected = "inline".into();
            } else {
                decision.selected = "text".into();
                decision.warning =
                    Some("inline renderer unavailable; using bounded text fallback".into());
            }
        }
        Some(wf_core::config::PanelSurface::Browser) => {
            decision.selected = "browser".into();
            decision.manual = true;
            decision.command = manual_command(run_id, "ui");
            decision.warning = Some(
                "open the local dashboard manually; the session token is printed only to the local terminal"
                    .into(),
            );
        }
        Some(wf_core::config::PanelSurface::External) => {
            decision.selected = "external".into();
            decision.external = explicit || panel.auto_open;
            decision.manual = !decision.external;
        }
    }
    decision
}

#[must_use]
pub fn has_renderer(client_capabilities: &Value) -> bool {
    negotiate_mcp_app(client_capabilities).renderer
}
