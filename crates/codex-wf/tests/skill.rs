#![allow(clippy::unwrap_used)] // Parsing embedded documentation examples only.
use codex_wf::embedded::{WORKFLOW_API, WORKFLOW_SKILL};
#[test]
fn skill_examples_parse_with_parse_script() {
    let mut count = 0;
    for text in [WORKFLOW_SKILL, WORKFLOW_API] {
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
    let mut count = 0;
    for text in [WORKFLOW_SKILL, WORKFLOW_API] {
        for word in text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_') {
            if word.starts_with("workflow_") {
                assert!(
                    names.iter().any(|name| name == word),
                    "unavailable tool {word}"
                );
                count += 1;
            }
        }
    }
    assert!(count > 0);
}
