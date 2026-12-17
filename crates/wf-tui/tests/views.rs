#![allow(clippy::unwrap_used)] // Test assertions and in-memory terminal fixtures only.
use ratatui::{Terminal, backend::TestBackend};
use wf_core::{AgentEvent, AgentKey, AgentOutcome, AgentSpec, RunEvent, ToolStatus};
use wf_tui::{AgentState, RenderState, RunModel, View, render};

fn fixture() -> Vec<RunModel> {
    let mut model = RunModel::default();
    model.apply(&RunEvent::RunStarted {
        run_id: "run-audit".into(),
        name: "audit-endpoints".into(),
        phases: vec!["Scan".into(), "Review".into()],
    });
    for (index, label, phase) in [
        (1, "auth.ts", "Scan"),
        (2, "users.ts", "Review"),
        (3, "legacy.ts", "Review"),
        (4, "admin.ts", "Review"),
    ] {
        let id = format!("agent-{index}");
        let mut spec = AgentSpec::new(format!("Review {label} and return actionable findings."));
        spec.label = Some(label.into());
        spec.phase = Some(phase.into());
        model.apply(&RunEvent::AgentStarted {
            id: id.clone(),
            key: AgentKey(id.clone()),
            spec: Box::new(spec),
            attempt: 1,
            defaults: None,
        });
        if index < 4 {
            model.apply(&RunEvent::AgentUpdate {
                id: id.clone(),
                event: AgentEvent::Tokens {
                    usage: wf_core::TokenUsage::from_counts(1200 * index, 30),
                },
            });
        }
        if index == 1 {
            model.apply(&RunEvent::AgentFinished {
                id: id.clone(),
                outcome: AgentOutcome::Completed {
                    text: "No findings".into(),
                    value: Some(serde_json::json!({"findings":[]})),
                    worktree: None,
                },
            });
        }
        if index == 2 {
            model.apply(&RunEvent::AgentUpdate {
                id: id.clone(),
                event: AgentEvent::ToolCall {
                    name: "read users.ts".into(),
                    status: ToolStatus::Completed,
                    detail: None,
                },
            });
        }
        if index == 3 {
            model.apply(&RunEvent::AgentFinished {
                id: id.clone(),
                outcome: AgentOutcome::Failed {
                    reason: "sandbox denied write".into(),
                    kind: wf_core::FailureKind::Generic,
                    retryable: false,
                },
            });
        }
        if index == 4 {
            model.agents.get_mut(&id).unwrap().state = AgentState::Queued;
        }
    }
    model.apply(&RunEvent::Limit {
        message: "A write was denied by the read-only sandbox".into(),
    });
    vec![model]
}
fn draw(models: &[RunModel], view: &View, width: u16, height: u16, monochrome: bool) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut state = RenderState::new(models, view);
    state.monochrome = monochrome;
    let trace = wf_tui::TracePage {
        offset: 0,
        next: Some(32768),
        text: "{\"method\":\"item/agentMessage/delta\",\"delta\":\"Inspection in progress\"}\n"
            .into(),
    };
    if matches!(view, View::Trace { .. }) {
        state.trace = Some(&trace);
    }
    if models
        .first()
        .is_some_and(|model| !model.approvals.is_empty())
    {
        state.alive = vec![true; models.len()];
    }
    terminal.draw(|frame| render(frame, &state)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut output = String::new();
    for y in 0..height {
        let mut line = String::new();
        for x in 0..width {
            line.push_str(buffer.cell((x, y)).unwrap().symbol());
        }
        output.push_str(line.trim_end());
        output.push('\n');
    }
    output
}

#[test]
fn four_views_at_60_and_120_columns() {
    let models = fixture();
    let mut runs = models.clone();
    let mut second = models[0].clone();
    second.name = "second workflow".into();
    second.run_id = "run-second".into();
    runs.push(second);
    for width in [60, 120] {
        for (name, view) in [
            ("runs", View::Runs),
            ("progress", View::Progress),
            (
                "agents",
                View::Agents {
                    phase: "Review".into(),
                },
            ),
            (
                "detail",
                View::Detail {
                    agent: "agent-1".into(),
                },
            ),
        ] {
            let data = if matches!(view, View::Runs) {
                &runs[..]
            } else {
                &models[..]
            };
            insta::assert_snapshot!(
                format!("{name}_{width}"),
                draw(data, &view, width, 20, false)
            );
        }
    }
}

#[test]
fn detail_and_agent_line_show_confirmed_model_without_unconfirmed_label() {
    let mut models = fixture();
    let agent = models[0].agents.get_mut("agent-1").unwrap();
    agent.spec.model = None;
    agent.spec.effort = None;
    agent.defaults = Some(wf_core::ModelDefaults {
        model: Some("configured-model".into()),
        effort: Some("low".into()),
    });
    agent.confirmed_model = Some("confirmed-model".into());
    agent.confirmed_effort = Some("high".into());
    let separate = draw(
        &models,
        &View::Detail {
            agent: "agent-1".into(),
        },
        120,
        35,
        false,
    );
    assert!(
        separate.contains("Model: confirmed-model (confirmed)"),
        "{separate}"
    );
    assert!(separate.contains("Effort: high (confirmed)"));
    assert!(!separate.contains("unconfirmed"));
    let list = draw(
        &models,
        &View::Agents {
            phase: "Scan".into(),
        },
        120,
        20,
        false,
    );
    assert!(list.contains("confirmed-model/high"), "{list}");
}

#[test]
fn agent_line_shows_requested_model_and_effort() {
    let mut models = fixture();
    let agent = models[0].agents.get_mut("agent-2").unwrap();
    agent.spec.model = Some("gpt-6-luna".into());
    agent.spec.effort = Some("low".into());
    let text = draw(
        &models,
        &View::Agents {
            phase: "Review".into(),
        },
        120,
        20,
        false,
    );
    assert!(text.contains("gpt-6-luna/low"));
    let text = draw(
        &models,
        &View::Detail {
            agent: "agent-2".into(),
        },
        120,
        25,
        false,
    );
    assert!(text.contains("Requested model: gpt-6-luna · effort low"));
}

#[test]
fn completed_script_surfaces_its_incomplete_result_and_reason() {
    let mut models = fixture();
    models[0].apply(&RunEvent::RunFinished {
        status: wf_core::RunStatus::Completed,
        result: Some(serde_json::json!({
            "status": "incomplete",
            "limits": ["Budget prevented the integration critic"]
        })),
    });
    let text = draw(&models, &View::Progress, 120, 25, false);
    assert!(text.contains("incomplete result"));
    assert!(text.contains("Budget prevented the integration critic"));
    assert!(text.contains("archived"));
    assert!(!text.contains("✓ script finished"));
}

#[test]
fn empty_terminal_phases_distinguish_unentered_and_agent_free_work() {
    let mut model = RunModel::default();
    model.apply(&RunEvent::RunStarted {
        run_id: "run-empty-phases".into(),
        name: "phase-truthfulness".into(),
        phases: vec!["Cross-check".into(), "Report".into()],
    });
    model.apply(&RunEvent::Phase {
        title: "Report".into(),
    });
    model.apply(&RunEvent::RunFinished {
        status: wf_core::RunStatus::Completed,
        result: Some(serde_json::json!({"status":"incomplete"})),
    });
    let text = draw(&[model], &View::Progress, 120, 20, false);
    assert!(text.contains("Cross-check · not entered"));
    assert!(text.contains("Report · no agents"));
    assert!(!text.contains("0/0"));
}

#[test]
fn agent_line_shows_default_when_inherited() {
    let text = draw(
        &fixture(),
        &View::Agents {
            phase: "Review".into(),
        },
        120,
        20,
        false,
    );
    assert!(text.contains("default"));
}

#[test]
fn detail_marks_inherited_model_as_unconfirmed() {
    let mut models = fixture();
    models[0].agents.get_mut("agent-1").unwrap().defaults = Some(wf_core::ModelDefaults {
        model: Some("configured-model".into()),
        effort: Some("high".into()),
    });
    let view = View::Detail {
        agent: "agent-1".into(),
    };
    let text = draw(&models, &view, 120, 25, false);
    assert!(text.contains("Model: default (configured: configured-model, unconfirmed)"));
    assert!(text.contains("Effort: default (configured: high, unconfirmed)"));
    models[0].agents.get_mut("agent-1").unwrap().defaults = None;
    let text = draw(&models, &view, 120, 25, false);
    assert!(text.contains("Model: default (unavailable)"));
}

fn activity(models: &mut [RunModel], id: &str, text: &str) {
    models[0].apply(&RunEvent::AgentUpdate {
        id: id.into(),
        event: AgentEvent::Activity {
            kind: wf_core::ActivityKind::Reasoning,
            text: text.into(),
            truncated: false,
        },
    });
}

#[test]
fn running_agent_shows_activity_preview() {
    let mut models = fixture();
    activity(
        &mut models,
        "agent-2",
        &format!("working\n{}END", "界".repeat(100)),
    );
    for width in [60, 120] {
        for view in [
            View::Progress,
            View::Agents {
                phase: "Review".into(),
            },
        ] {
            let text = draw(&models, &view, width, 24, false);
            assert!(text.contains("working"));
            assert!(text.contains('…'));
            assert!(!text.contains("END"));
        }
    }
}

#[test]
fn finished_agent_has_no_preview_line() {
    let mut models = fixture();
    activity(&mut models, "agent-1", "NO_PREVIEW_FOR_COMPLETED");
    let text = draw(&models, &View::Progress, 120, 24, false);
    assert!(!text.contains("NO_PREVIEW_FOR_COMPLETED"));
}

#[test]
fn detail_lists_recent_activity_and_expands() {
    let mut models = fixture();
    for index in 0..25 {
        activity(
            &mut models,
            "agent-2",
            &format!("ENTRY{index:02} {}ENDMARKER", "x".repeat(340)),
        );
    }
    let view = View::Detail {
        agent: "agent-2".into(),
    };
    let text = draw(&models, &view, 120, 100, false);
    assert!(text.contains("Activity"));
    assert!(text.contains("Reasoning: ENTRY05"));
    assert!(!text.contains("ENTRY04"));
    assert!(!text.contains("ENDMARKER"));
    let mut state = RenderState::new(&models, &view);
    state.expanded = true;
    let mut terminal = Terminal::new(TestBackend::new(120, 120)).unwrap();
    terminal.draw(|frame| render(frame, &state)).unwrap();
    let expanded = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(expanded.contains("ENDMARKER"));
    assert!(expanded.contains("agents/agent-2.jsonl"));
}

#[test]
fn tool_line_shows_exit_code_and_files() {
    let mut models = fixture();
    for (name, detail) in [
        (
            "cargo test",
            wf_core::ToolDetail {
                exit_code: Some(101),
                ..Default::default()
            },
        ),
        (
            "file_change",
            wf_core::ToolDetail {
                files: vec![
                    "src/a.rs".into(),
                    "src/b.rs".into(),
                    "c".into(),
                    "d".into(),
                    "e".into(),
                ],
                ..Default::default()
            },
        ),
    ] {
        models[0].apply(&RunEvent::AgentUpdate {
            id: "agent-2".into(),
            event: AgentEvent::ToolCall {
                name: name.into(),
                status: if name == "cargo test" {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Completed
                },
                detail: Some(detail),
            },
        });
    }
    let text = draw(
        &models,
        &View::Detail {
            agent: "agent-2".into(),
        },
        120,
        40,
        false,
    );
    assert!(text.contains("✗ cargo test (exit 101)"));
    assert!(text.contains("✓ file_change: src/a.rs, src/b.rs (+3)"));
}

#[test]
fn control_sequences_in_output_are_escaped() {
    let mut models = fixture();
    models[0].apply(&RunEvent::AgentUpdate {
        id: "agent-2".into(),
        event: AgentEvent::ToolCall {
            name: "evil\u{1b}[2J".into(),
            status: ToolStatus::Failed,
            detail: Some(wf_core::ToolDetail {
                output_tail: Some("OUT\u{1b}]52;c;payload\u{7}".into()),
                files: vec!["\u{1b}[31mfile".into()],
                truncated: true,
                ..Default::default()
            }),
        },
    });
    let view = View::Detail {
        agent: "agent-2".into(),
    };
    assert!(!draw(&models, &view, 120, 40, false).contains("OUT"));
    let mut state = RenderState::new(&models, &view);
    state.expanded = true;
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|frame| render(frame, &state)).unwrap();
    let text = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("OUT"));
    assert!(text.contains("truncated"));
    assert!(!text.chars().any(char::is_control));
}

#[test]
fn reused_agent_without_activity_says_so() {
    let mut models = fixture();
    models[0].agents.get_mut("agent-1").unwrap().reused = true;
    assert!(
        draw(
            &models,
            &View::Detail {
                agent: "agent-1".into()
            },
            120,
            40,
            false
        )
        .contains("Reused: no activity in this run")
    );
}

#[test]
fn old_run_without_activity_renders() {
    let text = draw(
        &fixture(),
        &View::Detail {
            agent: "agent-1".into(),
        },
        60,
        35,
        false,
    );
    assert!(text.contains("No activity recorded"));
    assert!(text.contains("agents/agent-1.jsonl"));
}

#[test]
fn detail_shows_type_origin_and_only_expands_instructions() {
    let mut models = fixture();
    models[0]
        .agents
        .get_mut("agent-1")
        .unwrap()
        .spec
        .resolved_type = Some(wf_core::ResolvedAgentType {
        name: "explore".into(),
        source: "project: role.toml".into(),
        instructions: "ROLE_INSTRUCTIONS\u{1b}[2J".into(),
        digest: "digest".into(),
    });
    let view = View::Detail {
        agent: "agent-1".into(),
    };
    let text = draw(&models, &view, 120, 35, false);
    assert!(text.contains("Type: explore · origin: project: role.toml"));
    assert!(!text.contains("ROLE_INSTRUCTIONS"));
    let mut state = RenderState::new(&models, &view);
    state.expanded = true;
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    terminal.draw(|frame| render(frame, &state)).unwrap();
    let expanded = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(expanded.contains("ROLE_INSTRUCTIONS"));
    assert!(!expanded.chars().any(char::is_control));
}
#[test]
fn does_not_panic_at_20x5_or_resize() {
    let models = fixture();
    for (width, height) in [(20, 5), (0, 0), (1, 1), (120, 32), (60, 10), (20, 5)] {
        for view in [
            View::Runs,
            View::Progress,
            View::Agents {
                phase: "Review".into(),
            },
            View::Detail {
                agent: "agent-1".into(),
            },
        ] {
            let _ = draw(&models, &view, width, height, false);
        }
    }
}
#[test]
fn state_is_visible_without_color() {
    let text = draw(&fixture(), &View::Progress, 120, 25, true);
    for symbol in ["✓", "●", "✗", "○"] {
        assert!(text.contains(symbol), "missing {symbol}: {text}");
    }
    assert!(text.contains("no live runner"));
    assert!(text.contains("● Review"));
}
#[test]
fn single_run_skips_run_list() {
    let models = fixture();
    assert_eq!(
        draw(&models, &View::Runs, 60, 20, false),
        draw(&models, &View::Progress, 60, 20, false)
    );
}
#[test]
fn long_prompt_and_unicode_do_not_break_layout() {
    let mut models = fixture();
    let agent = models[0].agents.get_mut("agent-1").unwrap();
    agent.spec.prompt = "café 界 👩‍💻 e\u{301}\n".repeat(5000);
    agent.spec.label = Some("partitura 日本語 🎼".repeat(80));
    for width in [20, 60, 120] {
        let text = draw(
            &models,
            &View::Detail {
                agent: "agent-1".into(),
            },
            width,
            20,
            false,
        );
        assert!(!text.contains('\u{fffd}'));
    }
}
#[test]
fn missing_usage_is_visible_as_unknown() {
    let models = fixture();
    let text = draw(
        &models,
        &View::Agents {
            phase: "Review".into(),
        },
        120,
        20,
        false,
    );
    assert!(text.contains("tokens ?"));
}

#[test]
fn renderer_never_emits_terminal_control_sequences() {
    let mut models = fixture();
    models[0].name = "\u{1b}]52;c;payload\u{7}".into();
    models[0].logs.push("unsafe \u{1b}[2J log".into());
    let agent = models[0].agents.get_mut("agent-1").unwrap();
    agent.spec.prompt = "text\t\u{1b}[2J\u{7}\nnext".into();
    agent.spec.label = Some("\u{1b}[31m label".into());
    for view in [
        View::Progress,
        View::Agents {
            phase: "Scan".into(),
        },
        View::Detail {
            agent: "agent-1".into(),
        },
    ] {
        let text = draw(&models, &view, 120, 25, false);
        assert!(!text.chars().any(|ch| ch.is_control() && ch != '\n'));
    }
}

#[test]
fn missing_runner_and_missing_events_are_not_reported_as_running() {
    let text = draw(&fixture(), &View::Progress, 120, 20, false);
    assert!(text.contains("interrupted"));
    let text = draw(&[RunModel::default()], &View::Progress, 120, 20, false);
    assert!(text.contains("waiting for events"));
    assert!(!text.contains("running"));
}

#[test]
fn key_bar_keeps_controls_visible_at_sixty_columns() {
    for view in [
        View::Progress,
        View::Agents {
            phase: "Review".into(),
        },
        View::Detail {
            agent: "agent-1".into(),
        },
    ] {
        let text = draw(&fixture(), &view, 60, 20, false);
        let footer = text.lines().skip(18).collect::<Vec<_>>().join(" ");
        for key in ["p pause", "x stop", "r restart", "s save", "q close"] {
            assert!(footer.contains(key), "missing {key}: {footer}");
        }
    }
}

#[test]
fn expanded_detail_can_scroll_beyond_sixteen_bit_rows() {
    let mut models = fixture();
    models[0].agents.get_mut("agent-1").unwrap().spec.prompt = "line\n".repeat(70_000) + "THE_END";
    let view = View::Detail {
        agent: "agent-1".into(),
    };
    let mut state = RenderState::new(&models, &view);
    state.expanded = true;
    state.scroll = 70_004;
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    terminal.draw(|frame| render(frame, &state)).unwrap();
    let text = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("THE_END"));
}

#[test]
fn same_terminal_resizes_repeatedly_without_losing_controls() {
    let models = fixture();
    let view = View::Progress;
    let state = RenderState::new(&models, &view);
    let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
    for (width, height) in [(60, 20), (0, 0), (120, 32), (20, 5), (60, 20)] {
        terminal.backend_mut().resize(width, height);
        terminal.draw(|frame| render(frame, &state)).unwrap();
        if width >= 60 {
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>();
            assert!(text.contains("q close panel"));
        }
    }
}

#[test]
fn progress_error_remains_visible_when_prior_log_wraps_and_limits_are_deduped() {
    let mut models = fixture();
    models[0].limits.clear();
    let notice = "same notice ".repeat(20);
    models[0].logs.push(notice.clone());
    models[0].limits.push(notice);
    models[0].terminal = Some(wf_core::RunStatus::Failed {
        message: "inspect failure".into(),
    });
    let screen = draw(&models, &View::Progress, 45, 12, true);
    assert!(screen.contains("Error: inspect failure"), "{screen}");
    assert!(screen.contains("same notice"));
    assert!(
        screen.contains("latest 1 of 2") || screen.contains("latest 2 of 2"),
        "{screen}"
    );
}

#[test]
fn confirm_stop_and_footer_fit_short_and_cjk_terminals() {
    let mut models = fixture();
    let screen = draw(&models, &View::Progress, 80, 5, true);
    assert!(
        screen.lines().last().unwrap().contains("q quit"),
        "{screen}"
    );
    models[0].name = "稽古の音楽と楽譜".repeat(8);
    let mut state = RenderState::new(&models, &View::Progress);
    state.dialog = wf_tui::Dialog::ConfirmStop;
    state.confirm_target = Some(&models[0].run_id);
    let mut terminal = Terminal::new(TestBackend::new(28, 5)).unwrap();
    terminal.draw(|frame| render(frame, &state)).unwrap();
    let footer = (0..28)
        .map(|x| terminal.backend().buffer().cell((x, 4)).unwrap().symbol())
        .collect::<String>();
    assert!(footer.contains("y/n"), "{footer}");
    assert!(footer.contains('?'), "{footer}");
}

#[test]
fn approval_dialog_emits_respond_approval_command() {
    use wf_tui::{
        App,
        terminal::{KeyCode, KeyEvent, KeyModifiers},
    };
    let mut models = fixture();
    models[0].apply(&RunEvent::ApprovalRequested {
        request_id: "approval-7".into(),
        agent_id: "agent-2".into(),
        kind: "command".into(),
        summary: "git status".into(),
        expires_in_secs: 120,
        allow_for_agent: true,
    });
    let mut app = App::new(models);
    app.set_alive("run-audit", true);
    let command = app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    assert_eq!(
        command,
        Some(wf_core::ControlCommand::RespondApproval {
            client_id: String::new(),
            request_id: "approval-7".into(),
            decision: wf_core::ApprovalDecision::ApproveOnce,
        })
    );
    assert_eq!(app.command_run_id(), Some("run-audit"));
}

#[test]
fn logs_and_result_views_scroll_and_search_without_clipping() {
    use wf_tui::{
        App,
        terminal::{KeyCode, KeyEvent, KeyModifiers},
    };
    let mut models = fixture();
    for index in 0..18 {
        models[0].apply(&RunEvent::Log {
            message: format!(
                "Line {index} fan out over a repository longer than the terminal width"
            ),
        });
    }
    models[0].result =
        Some(serde_json::json!({"audit":"Model output","reason":"fewer duplicates"}));
    let mut app = App::new(models);
    app.set_viewport(60, 14);
    let press = |app: &mut App, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    press(&mut app, KeyCode::Char('l'));
    assert_eq!(format!("{:?}", app.view), "Logs");
    for ch in "/Line 17".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.scroll > 0);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('o'));
    assert_eq!(format!("{:?}", app.view), "Result");
}

#[test]
fn retry_key_works_on_failed_and_stopped_agents_and_supports_override() {
    use wf_tui::{
        App,
        terminal::{KeyCode, KeyEvent, KeyModifiers},
    };
    let mut models = fixture();
    models[0].agents.get_mut("agent-4").unwrap().state = AgentState::Stopped;
    for id in ["agent-3", "agent-4"] {
        let mut app = App::new(models.clone());
        app.view = View::Detail { agent: id.into() };
        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        assert_eq!(format!("{:?}", app.dialog), "RetryOptions");
    }
}

#[test]
fn detail_shows_phase_generation_retry_attempt_and_control_availability() {
    let mut models = fixture();
    models[0].apply(&RunEvent::Retry {
        id: "agent-2".into(),
        attempt: 3,
        reason: "restarted".into(),
    });
    let view = View::Detail {
        agent: "agent-2".into(),
    };
    let read_only = draw(&models, &view, 120, 40, false);
    assert!(read_only.contains("Phase: Review"), "{read_only}");
    assert!(read_only.contains("Attempt 3"), "{read_only}");
    assert!(read_only.contains("generation 3"), "{read_only}");
    assert!(read_only.contains("Controls unavailable"), "{read_only}");
    assert!(read_only.contains("read-only"), "{read_only}");
    let mut state = RenderState::new(&models, &view);
    state.alive = vec![true];
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|frame| render(frame, &state)).unwrap();
    let live = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(live.contains("Controls available"), "{live}");
    assert!(live.contains("inspect"), "{live}");
    assert!(live.contains("steer"), "{live}");
}

#[test]
fn header_displays_slots_elapsed_and_cached_vs_fresh_tokens() {
    let mut models = fixture();
    models[0]
        .agents
        .get_mut("agent-2")
        .unwrap()
        .usage
        .cached_input = 1000;
    let text = draw(&models, &View::Progress, 120, 20, false);
    assert!(
        text.contains("fresh") && text.contains("cached") && text.contains("slots"),
        "{text}"
    );
}

#[test]
fn inspector_views_at_60_and_120_columns() {
    let mut models = fixture();
    models[0].apply(&RunEvent::Log {
        message: "Used the journal snapshot for the completed scan.".into(),
    });
    models[0].result = Some(
        serde_json::json!({"findings":[{"file":"legacy.ts","line":17}],"status":"incomplete"}),
    );
    let mut approval = models.clone();
    approval[0].apply(&RunEvent::ApprovalRequested {
        request_id: "approval-test".into(),
        agent_id: "agent-2".into(),
        kind: "command".into(),
        summary: "git status --short\nDirectory: /workspace".into(),
        expires_in_secs: 120,
        allow_for_agent: true,
    });
    for width in [60, 120] {
        insta::assert_snapshot!(
            format!("approval_{width}"),
            draw(&approval, &View::Progress, width, 20, false)
        );

        for (name, view) in [
            ("logs", View::Logs),
            ("result", View::Result),
            (
                "trace",
                View::Trace {
                    agent: "agent-2".into(),
                },
            ),
        ] {
            insta::assert_snapshot!(
                format!("{name}_{width}"),
                draw(&models, &view, width, 20, false)
            );
        }
    }
}
