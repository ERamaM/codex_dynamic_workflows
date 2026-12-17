use super::{
    ProvenanceGraph, ProvenanceNode, ProvenanceRead, ProvenanceReads, ReuseDecision, ReusePolicy,
};
use serde_json::json;
use wf_core::{AgentKey, AgentOutcome, AgentSpec, HostRead, SandboxMode, agent_key};
use wf_store::JournalEntry;

fn digest(byte: char) -> String {
    (0..64).map(|_| byte).collect()
}

fn complete_reads() -> ProvenanceReads {
    ProvenanceReads::complete(
        vec![ProvenanceRead {
            key: digest('1'),
            occurrence: 1,
            sha256: digest('2'),
        }],
        digest('3'),
    )
    .unwrap()
}

fn node(task: &str, prompt: &str, spec: &AgentSpec, key: &AgentKey) -> ProvenanceNode {
    ProvenanceNode::from_spec(task, spec)
        .with_agent_key(key.clone())
        .with_reads(complete_reads())
        .with_dependencies(Vec::new())
        .with_steering(vec![prompt.to_owned()])
}

fn history(specs: &[AgentSpec]) -> Vec<JournalEntry> {
    let mut entries: Vec<_> = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| JournalEntry::AgentStarted {
            seq: (index + 1) as u64,
            agent_id: format!("agent-{}", index + 1),
            key: agent_key(spec, 0),
            sandbox: spec.sandbox,
            isolated: spec.isolation.is_some(),
            phase: spec.phase.clone(),
        })
        .collect();
    let offset = specs.len() as u64;
    entries.extend(
        specs
            .iter()
            .enumerate()
            .map(|(index, _)| JournalEntry::AgentFinished {
                seq: offset + index as u64 + 1,
                agent_id: format!("agent-{}", index + 1),
                outcome: AgentOutcome::Completed {
                    text: format!("result-{index}"),
                    value: None,
                    worktree: None,
                },
                tokens: 1,
                usage: None,
            }),
    );
    entries
}

#[test]
fn dag_change_invalidates_only_proven_descendants() {
    let mut graph = ProvenanceGraph::new();
    let spec = AgentSpec::new("task");
    let key = agent_key(&spec, 0);
    let a = node("A", "a", &spec, &key);
    let b = node("B", "b", &spec, &key).with_dependencies(vec!["A".into()]);
    let c = node("C", "c", &spec, &key);
    let d = node("D", "d", &spec, &key).with_dependencies(vec!["C".into()]);
    for item in [a.clone(), b.clone(), c.clone(), d.clone()] {
        graph.insert(item).unwrap();
    }
    graph.validate().unwrap();

    let mut changed = a;
    changed.prompt.push_str(" changed");
    let affected = graph.update_node(changed).unwrap();
    assert_eq!(affected, vec!["A".to_owned(), "B".to_owned()]);
    assert!(graph.is_valid("C"));
    assert!(graph.is_valid("D"));
    assert!(!graph.is_valid("A"));
    assert!(!graph.is_valid("B"));
    assert!(graph.reusable("C"));
    assert!(graph.reusable("D"));
}

#[test]
fn cycle_and_unknown_dependencies_are_rejected() {
    let spec = AgentSpec::new("cycle");
    let key = agent_key(&spec, 0);
    let mut graph = ProvenanceGraph::new();
    graph
        .insert(node("A", "a", &spec, &key).with_dependencies(vec!["B".into()]))
        .unwrap();
    graph
        .insert(node("B", "b", &spec, &key).with_dependencies(vec!["A".into()]))
        .unwrap();
    assert!(graph.validate().unwrap_err().contains("cycle"));

    let mut dangling = ProvenanceGraph::new();
    dangling
        .insert(node("A", "a", &spec, &key).with_dependencies(vec!["missing".into()]))
        .unwrap();
    assert!(dangling.validate().unwrap_err().contains("unknown"));
}

#[test]
fn incomplete_reads_and_external_effects_are_not_reusable() {
    let spec = AgentSpec::new("free-reader");
    let key = agent_key(&spec, 0);
    let mut graph = ProvenanceGraph::new();
    graph
        .insert(node("A", "a", &spec, &key).with_reads(ProvenanceReads::default()))
        .unwrap();
    graph
        .insert(node("B", "b", &spec, &key).with_external_effect(true))
        .unwrap();
    graph.validate().unwrap();
    assert!(!graph.reusable("A"));
    assert!(!graph.reusable("B"));
}

#[test]
fn serde_roundtrip_validates_keys_reads_and_unknown_fields() {
    let spec = AgentSpec::new("serialize");
    let key = agent_key(&spec, 0);
    let mut graph = ProvenanceGraph::new();
    graph.insert(node("A", "a", &spec, &key)).unwrap();
    graph.validate().unwrap();
    let encoded = graph.to_json().unwrap();
    assert_eq!(ProvenanceGraph::from_json(&encoded).unwrap(), graph);

    let unknown = encoded.replacen('{', "{\"unknown\":true,", 1);
    assert!(ProvenanceGraph::from_json(&unknown).is_err());
    let future = encoded.replacen("\"version\":1", "\"version\":2", 1);
    assert!(ProvenanceGraph::from_json(&future).is_err());
    let bad_read = encoded.replacen(&digest('1'), &"z".repeat(64), 1);
    assert!(ProvenanceGraph::from_json(&bad_read).is_err());

    let host = HostRead {
        key: digest('a'),
        occurrence: 1,
        sha256: digest('b'),
        result: Ok(json!({"ok": true})),
    };
    assert!(ProvenanceRead::from_host_read(&host).is_ok());
    let mut reserved = host.clone();
    reserved.occurrence = 0;
    assert!(ProvenanceRead::from_host_read(&reserved).is_err());
    let mut malformed = host;
    malformed.key = "short".into();
    assert!(ProvenanceRead::from_host_read(&malformed).is_err());
}

#[test]
fn policy_uses_proven_dag_and_invalidates_only_descendants() {
    let mut writer = AgentSpec::new("A");
    writer.sandbox = SandboxMode::WorkspaceWrite;
    let follower = AgentSpec::new("B");
    let mut independent = AgentSpec::new("C");
    independent.sandbox = SandboxMode::WorkspaceWrite;
    let reviewer = AgentSpec::new("D");
    let specs = [
        writer.clone(),
        follower.clone(),
        independent.clone(),
        reviewer.clone(),
    ];
    let keys: Vec<_> = specs.iter().map(|spec| agent_key(spec, 0)).collect();

    let mut graph = ProvenanceGraph::new();
    let writer_node = node("A", "A", &writer, &keys[0]);
    graph.insert(writer_node.clone()).unwrap();
    graph
        .insert(node("B", "B", &follower, &keys[1]).with_dependencies(vec!["A".into()]))
        .unwrap();
    graph
        .insert(node("C", "C", &independent, &keys[2]))
        .unwrap();
    graph
        .insert(node("D", "D", &reviewer, &keys[3]).with_dependencies(vec!["C".into()]))
        .unwrap();

    let mut changed = writer_node;
    changed.prompt.push_str(" changed");
    graph.update_node(changed).unwrap();

    let mut policy = ReusePolicy::from_journal(&history(&specs))
        .unwrap()
        .with_provenance(graph)
        .unwrap();
    let mut changed_spec = writer;
    changed_spec.prompt.push_str(" changed");
    assert_eq!(
        policy.decide(&agent_key(&changed_spec, 0), &changed_spec),
        ReuseDecision::Run
    );
    assert_eq!(policy.decide(&keys[1], &follower), ReuseDecision::Run);
    assert!(matches!(
        policy.decide(&keys[2], &independent),
        ReuseDecision::Reuse(_)
    ));
    assert!(matches!(
        policy.decide(&keys[3], &reviewer),
        ReuseDecision::Reuse(_)
    ));
}

#[test]
fn opaque_script_keeps_v2_barrier_without_provenance_graph() {
    let mut writer = AgentSpec::new("A");
    writer.sandbox = SandboxMode::WorkspaceWrite;
    let observer = AgentSpec::new("C");
    let specs = [writer.clone(), observer.clone()];
    let mut policy = ReusePolicy::from_journal(&history(&specs)).unwrap();
    let mut changed = writer;
    changed.prompt.push_str(" changed");
    assert_eq!(
        policy.decide(&agent_key(&changed, 0), &changed),
        ReuseDecision::Run
    );
    assert_eq!(
        policy.decide(&agent_key(&observer, 0), &observer),
        ReuseDecision::Run
    );
}

#[test]
fn policy_never_reuses_external_effect_node() {
    let spec = AgentSpec::new("effect");
    let key = agent_key(&spec, 0);
    let mut graph = ProvenanceGraph::new();
    graph
        .insert(node("effect", "effect", &spec, &key).with_external_effect(true))
        .unwrap();
    let mut policy = ReusePolicy::from_journal(&history(std::slice::from_ref(&spec)))
        .unwrap()
        .with_provenance(graph)
        .unwrap();
    assert_eq!(policy.decide(&key, &spec), ReuseDecision::Run);
}

#[test]
fn policy_denies_proven_reuse_without_complete_read_fingerprint() {
    let spec = AgentSpec::new("reader");
    let key = agent_key(&spec, 0);
    let mut graph = ProvenanceGraph::new();
    graph
        .insert(
            ProvenanceNode::from_spec("reader", &spec)
                .with_agent_key(key.clone())
                .with_reads(ProvenanceReads::default()),
        )
        .unwrap();
    let mut policy = ReusePolicy::from_journal(&history(std::slice::from_ref(&spec)))
        .unwrap()
        .with_provenance(graph)
        .unwrap();
    assert_eq!(policy.decide(&key, &spec), ReuseDecision::Run);
}
