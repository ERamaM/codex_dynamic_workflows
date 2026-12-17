#![allow(clippy::unwrap_used)] // Parsing embedded documentation examples only.
use codex_wf::embedded::{
    CODE_REVIEW_SKILL, ULTRACODE_POLICY, ULTRACODE_SKILL, WORKFLOW_API, WORKFLOW_SKILL,
};
#[test]
fn skill_examples_parse_with_parse_script() {
    let mut count = 0;
    for text in [
        WORKFLOW_SKILL,
        WORKFLOW_API,
        CODE_REVIEW_SKILL,
        ULTRACODE_SKILL,
    ] {
        for block in text.split("```js\n").skip(1) {
            let source = block.split("```").next().unwrap();
            wf_engine::parse_script(source).unwrap();
            count += 1;
        }
    }
    assert!(
        count >= 3,
        "all three workflow patterns must have executable examples"
    );
}
#[test]
fn skill_mentions_only_existing_tools() {
    let server = codex_wf::mcp::McpServer::new(std::path::PathBuf::from("unused"));
    let names = server.tool_names();
    let legacy = ["workflow_prepare", "workflow_start"];
    let mut count = 0;
    for text in [
        WORKFLOW_SKILL,
        WORKFLOW_API,
        CODE_REVIEW_SKILL,
        ULTRACODE_SKILL,
        codex_wf::embedded::MONITOR_SKILL,
        codex_wf::embedded::LOOP_SKILL,
        include_str!("../../../docs/guia.md"),
        include_str!("../../../README.md"),
    ] {
        for word in text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_') {
            if word.starts_with("workflow_") {
                assert!(
                    names.iter().any(|name| name == word) || legacy.contains(&word),
                    "unavailable tool {word}"
                );
                count += 1;
            }
        }
    }
    assert!(count > 0);
}

#[test]
fn embedded_skills_match_repo_and_pass_validation() {
    for (skill, source, limit) in [
        ("workflow", WORKFLOW_SKILL, 55),
        ("code-review", CODE_REVIEW_SKILL, 55),
        ("ultracode", ULTRACODE_SKILL, 55),
        ("monitor", codex_wf::embedded::MONITOR_SKILL, usize::MAX),
        ("loop", codex_wf::embedded::LOOP_SKILL, usize::MAX),
    ] {
        let source_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills")
            .join(skill)
            .join("SKILL.md");
        assert_eq!(source, std::fs::read_to_string(source_path).unwrap());
        assert!(
            source.lines().count() <= limit,
            "{skill} exceeds {limit} lines"
        );
        assert!(
            source.starts_with(&format!("---\nname: {skill}\ndescription: ")),
            "{skill}"
        );
    }
    assert_eq!(
        ULTRACODE_POLICY,
        include_str!("../../../skills/ultracode/agents/openai.yaml")
    );
    assert!(ULTRACODE_POLICY.contains("allow_implicit_invocation: false"));
    assert!(WORKFLOW_API.lines().count() <= 110);
    for api in [
        "agent.try",
        "agent.session",
        "repo.glob",
        "repo.listFiles",
        "repo.read",
        "repo.gitStatus",
        "repo.gitDiff",
        "repo.gitLog",
        "worktree.diff",
        "parallel.settled",
        "concurrency",
        "onError",
        "race",
        "timeoutMs",
        "meta.argsSchema",
        "meta.cacheByRepoState",
        ".ts",
        "budget.usage()",
        "budget_mode",
        "rerun_agents",
        "from_phase",
        "invalidate_repo",
        "resumePlan",
        "planHistory",
        "revise",
        "steer_agent",
        "workflow_save",
    ] {
        assert!(WORKFLOW_API.contains(api), "missing v2 script API {api}");
    }
    for (name, _) in codex_wf::embedded::BUILTIN_WORKFLOWS {
        assert!(
            WORKFLOW_API.contains(name),
            "missing built-in workflow {name}"
        );
    }
}

#[test]
fn launch_skills_require_visible_progress_before_waiting() {
    for skill in [WORKFLOW_SKILL, CODE_REVIEW_SKILL, ULTRACODE_SKILL] {
        for rule in [
            "Before a real launch",
            "wait_seconds: 0",
            "chat update before the first wait",
            "timeout_seconds: 3",
            "workflow_status",
            "phase or agent counts change",
        ] {
            assert!(skill.contains(rule), "missing progress guidance: {rule}");
        }
    }
}

#[test]
fn docs_cover_local_plugin_and_legacy_fallback() {
    for text in [
        WORKFLOW_SKILL,
        WORKFLOW_API,
        CODE_REVIEW_SKILL,
        ULTRACODE_SKILL,
        include_str!("../../../docs/guia.md"),
        include_str!("../../../README.md"),
    ] {
        for expected in [
            "workflow_capabilities",
            "workflow_prepare",
            "workflow_start",
        ] {
            assert!(text.contains(expected), "missing {expected} guidance");
        }
    }
    for text in [
        include_str!("../../../docs/guia.md"),
        include_str!("../../../README.md"),
    ] {
        for expected in [
            "--plugin",
            ".codex-plugin/plugin.json",
            ".mcp.json",
            "mcpServers",
        ] {
            assert!(text.contains(expected), "missing {expected} documentation");
        }
    }
}

#[test]
fn ultracode_skill_documents_explicit_use_controls_and_opt_in_saving() {
    for expected in [
        "workflow_capabilities",
        "workflow_run",
        "workflow_prepare",
        "workflow_start",
        "workflow_control",
        "inspect_agent",
        "steer_agent",
        "workflow_save",
        "project",
        "personal",
        "budget",
        "distribution",
        "workspace-write",
        "read-only",
        "incomplete",
        "planHistory",
        "explicit",
    ] {
        assert!(ULTRACODE_SKILL.contains(expected), "missing {expected}");
    }
    assert!(ULTRACODE_SKILL.contains("never") || ULTRACODE_SKILL.contains("Never"));
    for expected in ["policy:", "allow_implicit_invocation: false"] {
        assert!(ULTRACODE_POLICY.contains(expected));
    }
}

#[test]
fn ultracode_documented_examples_are_valid_json_args() {
    for (source, expected_mode) in [
        (include_str!("../../../docs/ultracode-audit.json"), "review"),
        (
            include_str!("../../../docs/ultracode-implement.json"),
            "implement",
        ),
    ] {
        let value: serde_json::Value = serde_json::from_str(source).unwrap();
        let object = value.as_object().unwrap();
        let allowed = [
            "goal",
            "scope",
            "constraints",
            "acceptance",
            "mode",
            "distribution",
            "model",
        ];
        for key in object.keys() {
            assert!(allowed.contains(&key.as_str()), "unexpected arg {key}");
        }
        assert!(
            !object.contains_key("budget"),
            "default budget must stay unset"
        );
        assert_ne!(object["goal"].as_str().unwrap(), "");
        assert_eq!(object["mode"].as_str(), Some(expected_mode));
        for field in ["scope", "acceptance"] {
            let list = object[field].as_array().unwrap();
            assert!(!list.is_empty(), "{field} must be nonempty");
            assert!(
                list.iter()
                    .all(|item| item.as_str().is_some_and(|text| !text.is_empty()))
            );
        }
        assert!(object["constraints"].as_array().is_some());
        for path in object["scope"].as_array().unwrap() {
            let path = path.as_str().unwrap();
            assert!(
                path == "."
                    || (!path.starts_with('/')
                        && !path.starts_with('\\')
                        && !path.contains(':')
                        && !path.contains(".."))
            );
        }
        if let Some(distribution) = object.get("distribution") {
            let workers = distribution["workers"].as_u64().unwrap();
            let parallelism = distribution["parallelism"].as_u64().unwrap();
            assert!((1..=16).contains(&workers));
            assert!((1..=16).contains(&parallelism));
            assert!(parallelism <= workers);
        }
        if let Some(model) = object.get("model") {
            assert!(model.as_str().is_some_and(|name| !name.is_empty()));
        }
    }
}

#[test]
fn ultracode_usage_is_documented_in_spanish_and_readme() {
    let guide = include_str!("../../../docs/guia.md");
    for expected in [
        "ultracode",
        "docs/ultracode-audit.json",
        "docs/ultracode-implement.json",
        "workflow_save",
        "steer_agent",
        "explica ultracode",
        "workspace-write",
    ] {
        assert!(guide.contains(expected), "guide missing {expected}");
    }
    let readme = include_str!("../../../README.md");
    for expected in [
        "ultracode",
        "docs/ultracode-audit.json",
        "docs/ultracode-implement.json",
    ] {
        assert!(readme.contains(expected), "README missing {expected}");
    }
}

#[test]
fn workspace_ci_excludes_archived_m0_probe() {
    let manifest = include_str!("../../../Cargo.toml")
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    let members = manifest["workspace"]["members"].as_array().unwrap();
    assert!(
        !members
            .iter()
            .any(|member| member.as_str() == Some("spikes/m0/mcp"))
    );
}
