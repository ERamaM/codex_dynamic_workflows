#![allow(clippy::unwrap_used)] // Parsing embedded documentation examples only.
use codex_wf::embedded::{CODE_REVIEW_SKILL, WORKFLOW_API, WORKFLOW_SKILL};
#[test]
fn skill_examples_parse_with_parse_script() {
    let mut count = 0;
    for text in [WORKFLOW_SKILL, WORKFLOW_API, CODE_REVIEW_SKILL] {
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
fn docs_cover_local_plugin_and_legacy_fallback() {
    for text in [
        WORKFLOW_SKILL,
        WORKFLOW_API,
        CODE_REVIEW_SKILL,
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
