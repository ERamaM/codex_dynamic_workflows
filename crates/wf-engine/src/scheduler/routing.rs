//! Explicit, opt-in model routing by role and declared task complexity.
use wf_core::{AgentSpec, config::RoutingPolicy};

pub(super) fn apply(
    policy: Option<&RoutingPolicy>,
    spec: &mut AgentSpec,
    role: Option<&str>,
) -> Result<(), String> {
    let Some(policy) = policy else {
        return Ok(());
    };
    policy.validate()?;
    let complexity = policy.classify(&spec.prompt, spec.schema.is_some());
    let Some(selection) = policy.resolve(role, complexity) else {
        return Ok(());
    };
    if spec.model.is_none() {
        spec.model = Some(selection.model.clone());
    }
    if spec.effort.is_none() {
        spec.effort.clone_from(&selection.effort);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::Scheduler;
    use serde_json::{Value, json};
    use std::{sync::Arc, time::Duration};
    use wf_core::config::{
        AgentDefaults, RoutingComplexity, RoutingPolicy, RoutingRule, WorkflowConfig,
    };
    use wf_core::{
        AgentEvent, AgentOutcome, AgentSpec, AgentTypeDef, AgentTypeRegistry, Limits, RunEvent,
        agent_key,
        fake::{FakeBackend, FakePlan},
    };

    fn completed(text: &str) -> FakePlan {
        FakePlan {
            delay: Duration::ZERO,
            events: vec![],
            outcome: AgentOutcome::Completed {
                text: text.into(),
                value: None,
                worktree: None,
            },
        }
    }

    fn rule(
        role: Option<&str>,
        complexity: Option<RoutingComplexity>,
        model: &str,
        effort: Option<&str>,
    ) -> RoutingRule {
        RoutingRule {
            role: role.map(str::to_owned),
            complexity,
            model: model.into(),
            effort: effort.map(str::to_owned),
        }
    }

    fn policy() -> RoutingPolicy {
        RoutingPolicy {
            allowed_models: vec!["fast".into(), "deep".into()],
            rules: vec![
                rule(
                    Some("explore"),
                    Some(RoutingComplexity::Low),
                    "fast",
                    Some("low"),
                ),
                rule(
                    Some("explore"),
                    Some(RoutingComplexity::High),
                    "deep",
                    Some("max"),
                ),
                rule(None, Some(RoutingComplexity::High), "deep", Some("high")),
                rule(None, None, "deep", None),
            ],
            ..RoutingPolicy::default()
        }
    }

    struct Roles {
        model: Option<&'static str>,
    }

    impl AgentTypeRegistry for Roles {
        fn resolve(&self, name: &str) -> Result<AgentTypeDef, String> {
            Ok(AgentTypeDef {
                name: name.to_owned(),
                description: String::new(),
                instructions: String::new(),
                model: self.model.map(str::to_owned),
                effort: None,
                sandbox: None,
                source: "test".into(),
                digest: "role-digest".into(),
            })
        }
    }

    #[test]
    fn efficiency_options_default_off_and_validate_routing_policy() {
        let config = WorkflowConfig::default();
        assert!(!config.auto_resume_quota);
        assert!(!config.cache_warmup);
        assert!(config.routing_policy.is_none());
        config.validate().unwrap();

        let parsed: WorkflowConfig = serde_json::from_value(json!({
            "auto_resume_quota": true,
            "cache_warmup": true,
            "routing_policy": {
                "allowed_models": ["fast", "deep"],
                "rules": [
                    {"role": "explore", "complexity": "low", "model": "fast"}
                ]
            }
        }))
        .unwrap();
        parsed.validate().unwrap();
        assert!(parsed.auto_resume_quota);
        assert!(parsed.cache_warmup);

        let mut invalid = config;
        invalid.routing_policy = Some(RoutingPolicy {
            allowed_models: vec!["fast".into()],
            rules: vec![rule(None, None, "deep", None)],
            ..RoutingPolicy::default()
        });
        assert!(invalid.validate().unwrap_err().contains("not allowed"));
    }

    #[tokio::test]
    async fn disabled_policy_keeps_configured_default_model() {
        let backend = Arc::new(FakeBackend::new(vec![completed("ok")]));
        let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_configured_defaults(AgentDefaults {
                model: Some("configured".into()),
                effort: None,
            })
            .with_routing_policy(None)
            .with_cache_warmup(true);
        scheduler
            .start_agent(AgentSpec::new("short task"))
            .await
            .unwrap();
        let requests = backend.requests().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].model.as_deref(), Some("configured"));
    }

    #[tokio::test]
    async fn routes_by_role_and_complexity_before_defaults_and_cache_key() {
        let backend = Arc::new(FakeBackend::new(vec![
            completed("low"),
            completed("{}"),
            completed("high other"),
        ]));
        let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_configured_defaults(AgentDefaults {
                model: Some("configured".into()),
                effort: None,
            })
            .with_agent_types(
                Arc::new(Roles { model: None }),
                wf_core::SandboxMode::WorkspaceWrite,
            )
            .with_routing_policy(Some(policy()));

        let mut low = AgentSpec::new("short");
        low.agent_type = Some("explore".into());
        scheduler.start_agent(low).await.unwrap();

        let mut high = AgentSpec::new("short");
        high.agent_type = Some("explore".into());
        high.schema = Some(json!({"type": "object"}));
        scheduler.start_agent(high).await.unwrap();

        let mut other = AgentSpec::new("x".repeat(5000));
        other.agent_type = Some("review".into());
        scheduler.start_agent(other).await.unwrap();

        let requests = backend.requests().unwrap();
        assert_eq!(requests[0].model.as_deref(), Some("fast"));
        assert_eq!(requests[0].effort.as_deref(), Some("low"));
        assert_eq!(requests[1].model.as_deref(), Some("deep"));
        assert_eq!(requests[1].effort.as_deref(), Some("max"));
        assert_eq!(requests[2].model.as_deref(), Some("deep"));
        assert_eq!(requests[2].effort.as_deref(), Some("high"));

        let events = scheduler.events().unwrap();
        let started = events
            .iter()
            .find_map(|event| match event {
                RunEvent::AgentStarted { key, spec, .. }
                    if spec.model.as_deref() == Some("fast") =>
                {
                    Some((key.clone(), spec.clone()))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(started.0, agent_key(&started.1, 0));
        let mut unrouted = (*started.1).clone();
        unrouted.model = None;
        assert_ne!(started.0, agent_key(&unrouted, 0));
    }

    #[tokio::test]
    async fn explicit_model_and_role_model_override_policy() {
        let backend = Arc::new(FakeBackend::new(vec![
            completed("manual"),
            completed("role"),
        ]));
        let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_agent_types(
                Arc::new(Roles {
                    model: Some("role-model"),
                }),
                wf_core::SandboxMode::WorkspaceWrite,
            )
            .with_routing_policy(Some(policy()));

        let mut manual = AgentSpec::new("short");
        manual.agent_type = Some("explore".into());
        manual.model = Some("manual".into());
        manual.effort = Some("max".into());
        scheduler.start_agent(manual).await.unwrap();

        let mut role = AgentSpec::new("short");
        role.agent_type = Some("explore".into());
        scheduler.start_agent(role).await.unwrap();

        let requests = backend.requests().unwrap();
        assert_eq!(requests[0].model.as_deref(), Some("manual"));
        assert_eq!(requests[0].effort.as_deref(), Some("max"));
        assert_eq!(requests[1].model.as_deref(), Some("role-model"));
    }

    #[tokio::test]
    async fn invalid_policy_is_rejected_without_starting_an_agent() {
        let backend = Arc::new(FakeBackend::new(vec![completed("unexpected")]));
        let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_routing_policy(Some(RoutingPolicy {
                allowed_models: vec!["fast".into()],
                rules: vec![rule(None, None, "deep", None)],
                ..RoutingPolicy::default()
            }));
        let error = scheduler
            .start_agent(AgentSpec::new("short"))
            .await
            .unwrap_err();
        assert!(error.contains("not allowed"), "{error}");
        assert_eq!(backend.requests().unwrap(), [] as [wf_core::AgentSpec; 0]);
    }

    #[tokio::test]
    async fn routed_failure_does_not_fallback_to_another_model() {
        let backend = Arc::new(FakeBackend::new(vec![
            FakePlan {
                delay: Duration::ZERO,
                events: vec![],
                outcome: AgentOutcome::Failed {
                    reason: "route failed".into(),
                    kind: wf_core::FailureKind::Generic,
                    retryable: false,
                },
            },
            completed("fallback must not run"),
        ]));
        let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_configured_defaults(AgentDefaults {
                model: Some("deep".into()),
                effort: None,
            })
            .with_agent_types(
                Arc::new(Roles { model: None }),
                wf_core::SandboxMode::WorkspaceWrite,
            )
            .with_routing_policy(Some(policy()));
        let mut spec = AgentSpec::new("short");
        spec.agent_type = Some("explore".into());
        assert_eq!(scheduler.start_agent(spec).await.unwrap(), Value::Null);
        let requests = backend.requests().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].model.as_deref(), Some("fast"));
    }

    #[tokio::test]
    async fn requested_model_is_recorded_separately_from_confirmed_evidence() {
        let mut confirmed = completed("with evidence");
        confirmed.events.push(AgentEvent::Started {
            session_id: None,
            effective_model: Some("confirmed-model".into()),
            effective_effort: Some("high".into()),
        });
        let backend = Arc::new(FakeBackend::new(vec![
            confirmed,
            completed("without evidence"),
        ]));
        let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_agent_types(
                Arc::new(Roles { model: None }),
                wf_core::SandboxMode::WorkspaceWrite,
            )
            .with_routing_policy(Some(policy()));
        for prompt in ["first", "second"] {
            let mut spec = AgentSpec::new(prompt);
            spec.agent_type = Some("explore".into());
            scheduler.start_agent(spec).await.unwrap();
        }
        let events = scheduler.events().unwrap();
        let started_specs: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                RunEvent::AgentStarted { spec, .. } => Some(spec.model.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            started_specs,
            vec![Some("fast".into()), Some("fast".into())]
        );
        let confirmed_updates: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                RunEvent::AgentUpdate {
                    event:
                        AgentEvent::Started {
                            effective_model, ..
                        },
                    ..
                } => Some(effective_model.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(confirmed_updates, vec![Some("confirmed-model".into())]);
    }
}
