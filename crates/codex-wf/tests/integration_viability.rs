#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline feasibility probes with temporary fixtures only.
use codex_wf::commands::InstallPaths;
use codex_wf::integration::decision::{EvidenceStatus, default_matrix};
use codex_wf::integration::inventory::{SurfaceClassification, build_inventory, parse_observation};
#[path = "support/integration_probe.rs"]
mod integration_probe;
use codex_wf::integration::ui::{
    UiEvidence, VisualStatus, browser_probe, card_resource, classify_visual, negotiate_mcp_app,
    start_demo,
};
use integration_probe::workflow_probe;
use serde_json::json;

fn fixture_paths(root: &std::path::Path) -> InstallPaths {
    let codex_home = root.join("home");
    let state_root = root.join("state");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::create_dir_all(&state_root).unwrap();
    InstallPaths {
        codex_home,
        state_root,
        executable: root.join("codex-wf-fixture"),
    }
}

#[tokio::test]
async fn doctor_integration_inventory() {
    let root = tempfile::tempdir().unwrap();
    let paths = fixture_paths(root.path());

    let initial = build_inventory(&paths, None).unwrap();
    assert_eq!(initial.schema_version, 1);
    assert!(initial.build_id.contains("+sha256:"));
    assert_eq!(initial.protocol.surface, "v2");
    assert!(initial.declared_tools.iter().any(|t| t == "workflow_run"));
    assert!(
        initial
            .declared_tools
            .iter()
            .any(|t| t == "workflow_control")
    );
    assert_eq!(initial.installed.status, "absent");
    assert_eq!(initial.installed.permission, "missing");
    assert_eq!(
        initial.observed.classification,
        SurfaceClassification::Unknown
    );
    assert!(!initial.comparison.observation_present);
    assert_eq!(initial.comparison.protocol_matches_local, None);
    let encoded = serde_json::to_string(&initial).unwrap();
    for secret in [
        root.path().to_string_lossy().into_owned(),
        paths.codex_home.to_string_lossy().into_owned(),
        paths.state_root.to_string_lossy().into_owned(),
    ] {
        assert!(!encoded.contains(&secret), "path leaked in {encoded}");
    }

    let v2 = json!({
        "protocolVersion": "2025-11-25",
        "server": {"version": "0.1.0"},
        "tools": [
            {"name": "workflow_run"},
            {"name": "workflow_control"},
            {"name": "workflow_status"},
            {"name": "workflow_result"},
            {"name": "workflow_wait"}
        ],
        "capabilities": {
            "progress": true,
            "elicitation": false,
            "ui": {"declared": true, "interactionDemonstrated": false}
        }
    });
    let v2_bytes = serde_json::to_vec(&v2).unwrap();
    let observed = parse_observation(&v2_bytes).unwrap();
    assert_eq!(observed.classification, SurfaceClassification::V2);
    assert!(observed.capabilities.run_control);
    assert!(!observed.capabilities.prepare_start);
    assert_eq!(observed.capabilities.ui_declared, Some(true));
    assert_eq!(
        observed.capabilities.ui_interaction_demonstrated,
        Some(false)
    );
    assert!(!observed.capabilities.visual_supported);
    let compared = build_inventory(&paths, Some(&v2_bytes)).unwrap();
    assert!(compared.comparison.observation_present);
    assert_eq!(compared.comparison.protocol_matches_local, Some(true));
    assert_eq!(
        compared.comparison.classification,
        SurfaceClassification::V2
    );

    let legacy = serde_json::to_vec(&json!({
        "protocolVersion": "2025-06-18",
        "tools": [{"name": "workflow_prepare"}, {"name": "workflow_start"}]
    }))
    .unwrap();
    let legacy_observed = parse_observation(&legacy).unwrap();
    assert_eq!(
        legacy_observed.classification,
        SurfaceClassification::Legacy
    );
    assert!(legacy_observed.capabilities.prepare_start);
    assert!(!legacy_observed.capabilities.run_control);

    let mixed = serde_json::to_vec(&json!({
        "protocolVersion": "2025-11-25",
        "tools": [
            {"name": "workflow_prepare"},
            {"name": "workflow_start"},
            {"name": "workflow_run"},
            {"name": "workflow_control"}
        ]
    }))
    .unwrap();
    assert_eq!(
        parse_observation(&mixed).unwrap().classification,
        SurfaceClassification::Mixed
    );

    let duplicate = serde_json::to_vec(&json!({
        "protocolVersion": "2025-11-25",
        "tools": [
            {"name": "workflow_run"},
            {"name": "workflow_control"},
            {"name": "workflow_run"}
        ]
    }))
    .unwrap();
    let duplicates = parse_observation(&duplicate).unwrap();
    assert_eq!(duplicates.classification, SurfaceClassification::Incomplete);
    assert_eq!(duplicates.duplicate_tools, vec!["workflow_run"]);
    assert_ne!(duplicates.warnings.len(), 0);

    let unknown_version = serde_json::to_vec(&json!({
        "protocolVersion": "2099-01-01",
        "server": {"version": "0.1.0"},
        "tools": [{"name": "workflow_run"}, {"name": "workflow_control"}]
    }))
    .unwrap();
    let unknown = parse_observation(&unknown_version).unwrap();
    assert_eq!(unknown.classification, SurfaceClassification::Unknown);
    assert_eq!(unknown.protocol_known, Some(false));
    assert!(
        unknown
            .warnings
            .iter()
            .any(|warning| warning == "unknown_protocol_version")
    );

    std::fs::create_dir_all(paths.installed_binary().parent().unwrap()).unwrap();
    std::fs::write(paths.installed_binary(), b"installed fixture").unwrap();
    let digest = codex_wf::commands::digest(b"installed fixture");
    let manifest = json!({
        "home": paths.codex_home,
        "executable": paths.installed_binary(),
        "server": "[mcp_servers.codex-wf]\ncommand = 'fixture'\n",
        "files": {},
        "config_existed": true,
        "binary_hash": digest,
        "version": env!("CARGO_PKG_VERSION")
    });
    std::fs::write(
        paths.state_root.join("install.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let installed = build_inventory(&paths, Some(&v2_bytes)).unwrap();
    assert_eq!(installed.installed.status, "installed");
    assert_eq!(
        installed.installed.version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    // Same package version and valid manifest, but a different binary.
    assert!(!installed.installed.matches_compiled);
    assert_eq!(installed.installed.permission, "ok");
    assert_eq!(installed.installed.binary_digest_matches, Some(true));
    let encoded = serde_json::to_string(&installed).unwrap();
    assert!(!encoded.contains(&paths.codex_home.to_string_lossy().into_owned()));

    let denied_root = tempfile::tempdir().unwrap();
    let denied_paths = fixture_paths(denied_root.path());
    std::fs::create_dir(denied_paths.state_root.join("install.json")).unwrap();
    let denied = build_inventory(&denied_paths, None).unwrap();
    assert_eq!(denied.installed.status, "unknown");
    assert_eq!(denied.installed.permission, "denied");
    assert!(!denied.installed.matches_compiled);

    let oversized = vec![b' '; 70 * 1024];
    assert!(parse_observation(&oversized).is_err());

    let observation_path = root.path().join("observed.json");
    std::fs::write(&observation_path, serde_json::to_vec(&v2).unwrap()).unwrap();
    let imported =
        codex_wf::commands::integration_inventory_file(&paths, Some(&observation_path)).unwrap();
    assert_eq!(imported.observed.classification, SurfaceClassification::V2);
    let oversized_path = root.path().join("oversized.json");
    std::fs::write(&oversized_path, oversized).unwrap();
    assert!(codex_wf::commands::integration_inventory_file(&paths, Some(&oversized_path)).is_err());
    assert!(
        codex_wf::commands::integration_inventory_file(
            &paths,
            Some(&root.path().join("missing.json"))
        )
        .is_err()
    );
}

#[tokio::test]
async fn workflow_probe_no_window() {
    let report = workflow_probe().await.unwrap();
    assert_eq!(report.transport, "in-memory");
    assert!(report.manual_profile);
    assert_eq!(report.panels_opened, 0);
    assert_eq!(report.preview_agents, 0);
    assert!(report.dry_run);
    assert!(report.discovered_tools >= 8);
    assert!(report.explicit_execution);
    assert!(report.status_checked);
    assert_eq!(report.control_commands, vec!["pause", "continue", "stop"]);
    assert!(report.result_read);
    assert_eq!(report.lost_response_runs, 1);
    assert!(report.disconnected);
    assert!(report.temporary_home);
    assert!(report.cleanup_ok);
}

#[tokio::test]
async fn progress_delivery_unknown() {
    let report = workflow_probe().await.unwrap().progress;
    assert!(report.with_token_emitted >= 1);
    assert_eq!(report.with_token_visible, "unknown");
    assert_eq!(report.without_token_emitted, 0);
    assert_eq!(report.without_token_visible, "unknown");
    assert!(report.explanation.contains("emitted"));
    assert!(report.explanation.contains("visible"));
}

#[tokio::test]
async fn ui_probe_denied_origin() {
    let report = browser_probe().await.unwrap();
    assert_eq!(report.mode, "browser");
    assert!(report.model_url.starts_with("http://127.0.0.1:"));
    assert!(report.model_url.ends_with('/'));
    assert!(!report.model_url.contains("token="));
    assert!(!report.token_leaked);
    assert_ne!(report.manual_viewer.len(), 0);
    assert!(report.synthetic_data);
    assert!(report.origin_rejected);
    assert_eq!(report.origin_status, "403");
    assert!(report.no_renderer_fallback);
    assert!(report.viewer_closed);
    assert!(report.timings.open_ms >= 0.0);
    assert!(report.timings.interaction_ms >= 0.0);
    assert!(report.timings.close_ms >= 0.0);
    let encoded = serde_json::to_string(&report).unwrap();
    assert!(!encoded.contains("token="));
    assert!(!encoded.contains("X-Codex-Wf-Token"));

    let no_renderer = json!({});
    let negotiation = negotiate_mcp_app(&no_renderer);
    assert!(!negotiation.renderer);
    assert_eq!(negotiation.mode, "text-fallback");
    assert!(!negotiation.model_visible_url.contains("token="));

    let resource = card_resource("Run 1", "running", "Synthetic card summary").unwrap();
    assert_eq!(resource.uri, "ui://codex-wf/run-card");
    assert!(resource.html.contains("Synthetic card summary"));
    assert!(resource.text_fallback.contains("Run 1"));
    assert!(!resource.html.contains("token="));
    assert!(!resource.text_fallback.contains("token="));

    let unsupported = classify_visual(
        true,
        &UiEvidence {
            renderer_negotiated: true,
            interaction_demonstrated: false,
            opened: true,
            closed: true,
        },
    );
    assert_eq!(unsupported, VisualStatus::Unknown);
    assert_ne!(unsupported, VisualStatus::Supported);
    let supported = classify_visual(
        true,
        &UiEvidence {
            renderer_negotiated: true,
            interaction_demonstrated: true,
            opened: true,
            closed: true,
        },
    );
    assert_eq!(supported, VisualStatus::Supported);
}

#[tokio::test]
async fn ui_probe_releases_socket_and_temp_after_cancel() {
    let demo = start_demo().await.unwrap();
    let address = demo.address();
    let root = demo.state_root().to_path_buf();
    assert!(tokio::net::TcpStream::connect(address).await.is_ok());
    demo.shutdown().await.unwrap();
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
    assert!(!root.exists());
}

#[tokio::test]
async fn foreign_session_rejected() {
    let simulation = wf_codex::simulation::run_probe().await.unwrap();
    assert!(simulation.initialized);
    assert!(simulation.thread_ownership_enforced);
    assert!(simulation.foreign_session_rejected);
    assert!(simulation.steer_supported);
    assert!(simulation.session_isolation);
    assert_eq!(simulation.cross_session_notifications, 0);
    assert!(
        simulation
            .notifications_delivered
            .iter()
            .any(|method| method == "item/agentMessage/delta")
    );
    assert!(simulation.private_server);
    assert!(!simulation.auto_connect_discovered_sockets);

    let report = codex_wf::integration::server::run_server_probe()
        .await
        .unwrap();
    assert!(!report.agents.documented);
    assert!(!report.hooks.safe_identity_binding);
    assert!(report.socket_policy.keep_private_server);
    assert!(!report.socket_policy.auto_connect_discovered_sockets);
}

#[test]
fn decision_matrix_covers_clients_and_capabilities() {
    let matrix = default_matrix();
    let clients: Vec<_> = matrix.rows.iter().map(|row| row.client.as_str()).collect();
    for expected in ["cli-windows", "cli-wsl", "desktop", "ide-extension"] {
        assert!(clients.contains(&expected), "missing {expected}");
    }
    let columns = [
        "transport",
        "text",
        "progress",
        "form",
        "browser",
        "card",
        "listing",
        "control",
    ];
    for row in &matrix.rows {
        for column in columns {
            let cell = row.cells.get(column).unwrap();
            assert_ne!(cell.evidence.len(), 0);
            assert_ne!(cell.version.len(), 0);
        }
    }
    for row in &matrix.rows {
        for column in ["browser", "card"] {
            let cell = row.cells.get(column).unwrap();
            assert_ne!(
                cell.status,
                EvidenceStatus::Supported,
                "{}:{} lacks native interaction evidence",
                row.client,
                column
            );
        }
    }
    assert_ne!(matrix.commands.len(), 0);
    assert_ne!(matrix.discard_conditions.len(), 0);
    assert_ne!(matrix.manual_path.len(), 0);
}

#[test]
fn doctor_cli_emits_offline_integration_inventory() {
    let root = tempfile::tempdir().unwrap();
    let codex_home = root.path().join("codex-home");
    let state_root = root.path().join("state-root");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::create_dir_all(&state_root).unwrap();
    let observed = root.path().join("observed.json");
    std::fs::write(
        &observed,
        serde_json::to_vec(&json!({
            "protocolVersion": "2025-11-25",
            "tools": [{"name": "workflow_run"}, {"name": "workflow_control"}]
        }))
        .unwrap(),
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .args([
            "doctor",
            "--integration-json",
            "--integration-input",
            observed.to_str().unwrap(),
        ])
        .env("CODEX_HOME", &codex_home)
        .env("CODEX_WF_HOME", &state_root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let inventory: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(inventory["schemaVersion"], 1);
    assert_eq!(inventory["observed"]["classification"], "v2");
    assert_eq!(inventory["comparison"]["observationPresent"], true);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains(&codex_home.to_string_lossy().into_owned()));
    assert!(!text.contains(&state_root.to_string_lossy().into_owned()));
}

#[test]
fn doctor_cli_exposes_integration_json_inventory() {
    use clap::Parser as _;
    assert!(
        codex_wf::cli::Cli::try_parse_from(["codex-wf", "doctor", "--integration-json"]).is_ok()
    );
    assert!(
        codex_wf::cli::Cli::try_parse_from([
            "codex-wf",
            "doctor",
            "--integration-json",
            "--integration-input",
            "observed.json"
        ])
        .is_ok()
    );
}
