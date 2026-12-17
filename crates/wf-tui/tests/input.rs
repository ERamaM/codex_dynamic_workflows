#![allow(clippy::unwrap_used)] // Test assertions only.
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use wf_core::{AgentKey, AgentSpec, ControlCommand, RunEvent};
use wf_tui::{AgentFilter, App, Dialog, ProgressRow, RunModel, View};

#[test]
fn back_closes_the_root_without_stopping_a_run() {
    for code in [KeyCode::Esc, KeyCode::Left] {
        let mut single = app();
        single.set_alive("run-test", true);
        let mut multiple = app();
        multiple.extend_runs(vec![RunModel::default()]);
        assert_eq!(multiple.handle_key(key(code)), None);
        assert_eq!(multiple.view, View::Runs);
        assert!(!multiple.quit);
        multiple.handle_key(key(KeyCode::Enter));
        assert_eq!(multiple.view, View::Progress);
        assert_eq!(multiple.handle_key(key(code)), None);
        assert_eq!(multiple.view, View::Runs);
        assert!(!multiple.quit);
        for mut panel in [App::new(vec![]), single, multiple] {
            assert_eq!(panel.handle_key(key(code)), None);
            assert!(panel.quit);
        }
    }
}

fn app() -> App {
    let mut model = RunModel::default();
    model.apply(&RunEvent::RunStarted {
        run_id: "run-test".into(),
        name: "test".into(),
        phases: vec!["Review".into()],
    });
    for id in ["agent-1", "agent-2"] {
        let mut spec = AgentSpec::new(id);
        spec.phase = Some("Review".into());
        model.apply(&RunEvent::AgentStarted {
            id: id.into(),
            key: AgentKey(id.into()),
            spec: Box::new(spec),
            attempt: 1,
            defaults: None,
        });
    }
    model.apply(&RunEvent::AgentFinished {
        id: "agent-2".into(),
        outcome: wf_core::AgentOutcome::Failed {
            reason: "test failure".into(),
            kind: wf_core::FailureKind::Generic,
            retryable: false,
        },
    });
    App::new(vec![model])
}
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn copy_key_works_in_logs_and_approval_views() {
    let mut app = app();
    app.models[0].apply(&RunEvent::Log {
        message: "visible log".into(),
    });
    app.models[0].apply(&RunEvent::Limit {
        message: "visible limit".into(),
    });
    app.view = View::Logs;
    press(&mut app, 'c');
    let copied = app.take_copy_request().unwrap();
    assert!(copied.contains("visible log"));
    assert!(copied.contains("visible limit"));
    app.models[0].apply(&approval_request());
    app.view = View::Approval {
        request: "approve-test".into(),
    };
    press(&mut app, 'c');
    assert_eq!(
        app.take_copy_request().as_deref(),
        Some("write fixture file")
    );
}

#[test]
fn extended_keys_clear_notice_support_capslock_and_block_hidden_approval_deny() {
    let mut app = app();
    app.notice = Some("stale".into());
    press(&mut app, 'J');
    assert_eq!(app.selected, 1);
    assert_eq!(app.notice, None);
    press(&mut app, 'L');
    assert_eq!(app.view, View::Logs);
    app.models[0].apply(&approval_request());
    app.set_alive("run-test", true);
    app.set_viewport(80, 5);
    assert_eq!(app.handle_key(key(KeyCode::Char('d'))), None);
    assert_eq!(app.handle_key(key(KeyCode::Char('D'))), None);
}

fn approval_request() -> RunEvent {
    RunEvent::ApprovalRequested {
        request_id: "approve-test".into(),
        agent_id: "agent-1".into(),
        kind: "shell".into(),
        summary: "write fixture file".into(),
        expires_in_secs: 15,
        allow_for_agent: false,
    }
}

#[test]
fn progress_selects_agent_rows() {
    let mut app = app();
    assert_eq!(
        app.progress_rows(),
        vec![
            ProgressRow::Phase("Review".into()),
            ProgressRow::Agent("agent-1".into()),
            ProgressRow::Agent("agent-2".into())
        ]
    );
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.selected, 1);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.selected, 2);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.selected, 2);
    press(&mut app, 'f');
    assert_eq!(
        app.progress_rows(),
        vec![
            ProgressRow::Phase("Review".into()),
            ProgressRow::Agent("agent-1".into())
        ]
    );
    assert_eq!(app.selected, 1);
}

#[test]
fn enter_on_agent_row_opens_detail() {
    let mut app = app();
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.view,
        View::Detail {
            agent: "agent-1".into()
        }
    );
}

#[test]
fn enter_on_phase_row_opens_agents() {
    let mut app = app();
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.view,
        View::Agents {
            phase: "Review".into()
        }
    );
}

#[test]
fn back_returns_to_same_agent_row() {
    let mut app = app();
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    app.models[0].phases.insert(0, "Inserted".into());
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.view, View::Progress);
    assert_eq!(
        app.progress_rows()[app.selected],
        ProgressRow::Agent("agent-2".into())
    );
}

#[test]
fn selection_follows_identity_when_rows_change() {
    let mut app = app();
    app.handle_key(key(KeyCode::Down));
    app.models[0].phases.insert(0, "Inserted".into());
    app.reconcile_selection();
    assert_eq!(app.selected, 2);
    assert_eq!(
        app.progress_rows()[app.selected],
        ProgressRow::Agent("agent-1".into())
    );
    // A surviving row keeps its identity when the filter removes a different row.
    press(&mut app, 'f');
    assert_eq!(
        app.progress_rows()[app.selected],
        ProgressRow::Agent("agent-1".into())
    );
}

#[test]
fn initial_phase_identity_survives_updates_before_first_key() {
    let mut app = app();
    app.models[0].phases.insert(0, "Inserted".into());
    app.reconcile_selection();
    assert_eq!(
        app.progress_rows()[app.selected],
        ProgressRow::Phase("Review".into())
    );
}

#[test]
fn x_on_agent_row_stops_agent_without_confirmation() {
    let mut app = app();
    app.set_alive("run-test", true);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(
        press(&mut app, 'x'),
        Some(ControlCommand::StopAgent {
            id: "agent-1".into(),
            generation: 1,
        })
    );
    assert_eq!(app.dialog, Dialog::None);
    assert_eq!(
        press(&mut app, 'r'),
        Some(ControlCommand::RestartAgent {
            id: "agent-1".into(),
            generation: 1,
            model_override: None,
            effort_override: None,
        })
    );
}

#[test]
fn x_on_phase_row_requires_confirmation() {
    let mut app = app();
    app.set_alive("run-test", true);
    assert_eq!(press(&mut app, 'x'), None);
    assert_eq!(app.dialog, Dialog::ConfirmStop);
}

#[test]
fn read_only_agent_row_sends_no_commands() {
    let mut app = app();
    app.handle_key(key(KeyCode::Down));
    for ch in ['x', 'r', 'p', 'y'] {
        assert_eq!(press(&mut app, ch), None);
    }
    assert_eq!(app.dialog, Dialog::None);
}
fn press(app: &mut App, ch: char) -> Option<ControlCommand> {
    app.handle_key(key(KeyCode::Char(ch)))
}

#[test]
fn navigation_moves_between_levels() {
    let mut app = app();
    assert_eq!(app.view, View::Progress);
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.view,
        View::Agents {
            phase: "Review".into()
        }
    );
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.view,
        View::Detail {
            agent: "agent-1".into()
        }
    );
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.view, View::Agents { .. }));
    app.handle_key(key(KeyCode::Left));
    assert_eq!(app.view, View::Progress);
    let mut second = app.models[0].clone();
    second.run_id = "run-second".into();
    let mut app = App::new(vec![app.models[0].clone(), second]);
    assert_eq!(app.view, View::Runs);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.selected_run_id(), Some("run-second"));
    app.handle_key(key(KeyCode::Right));
    assert_eq!(app.view, View::Progress);
}
#[test]
fn filter_cycles_statuses() {
    let mut app = app();
    app.view = View::Agents {
        phase: "Review".into(),
    };
    for filter in [
        AgentFilter::Running,
        AgentFilter::Completed,
        AgentFilter::Failed,
        AgentFilter::Stopped,
        AgentFilter::All,
    ] {
        press(&mut app, 'f');
        assert_eq!(app.filter, filter);
        if filter == AgentFilter::Running {
            assert_eq!(app.visible_agent_ids(), vec!["agent-1"]);
        }
        if filter == AgentFilter::Failed {
            assert_eq!(app.visible_agent_ids(), vec!["agent-2"]);
        }
    }
}
#[test]
fn p_toggles_pause_command() {
    let mut app = app();
    app.set_alive("run-test", true);
    assert_eq!(press(&mut app, 'p'), Some(ControlCommand::Pause));
    app.models[0].apply(&RunEvent::Paused { paused: true });
    assert_eq!(press(&mut app, 'p'), Some(ControlCommand::Continue));
}
#[test]
fn r_restarts_selected_active_agent() {
    let mut app = app();
    app.set_alive("run-test", true);
    app.view = View::Agents {
        phase: "Review".into(),
    };
    assert_eq!(
        press(&mut app, 'r'),
        Some(ControlCommand::RestartAgent {
            id: "agent-1".into(),
            generation: 1,
            model_override: None,
            effort_override: None,
        })
    );
    app.handle_key(key(KeyCode::Down));
    assert_eq!(press(&mut app, 'r'), None);
}
#[test]
fn x_on_run_requires_confirmation() {
    let mut app = app();
    app.set_alive("run-test", true);
    assert_eq!(press(&mut app, 'x'), None);
    assert_eq!(app.dialog, Dialog::ConfirmStop);
    assert_eq!(press(&mut app, 'p'), None);
    assert_eq!(press(&mut app, 'n'), None);
    assert_eq!(app.dialog, Dialog::None);
    press(&mut app, 'x');
    assert_eq!(press(&mut app, 'y'), Some(ControlCommand::Stop));
}
#[test]
fn x_on_agent_needs_no_confirmation() {
    let mut app = app();
    app.set_alive("run-test", true);
    app.view = View::Agents {
        phase: "Review".into(),
    };
    assert_eq!(
        press(&mut app, 'x'),
        Some(ControlCommand::StopAgent {
            id: "agent-1".into(),
            generation: 1,
        })
    );
    assert_eq!(app.dialog, Dialog::None);
}
#[test]
fn read_only_when_runner_dead_sends_no_commands() {
    let mut app = app();
    for ch in ['p', 'r', 'x', 'y'] {
        assert_eq!(press(&mut app, ch), None);
    }
    assert_eq!(app.dialog, Dialog::None);
    app.set_alive("run-test", true);
    press(&mut app, 'x');
    app.set_alive("run-test", false);
    assert_eq!(press(&mut app, 'y'), None);
    app.view = View::Agents {
        phase: "Review".into(),
    };
    assert_eq!(press(&mut app, 'x'), None);
}
#[test]
fn q_and_control_c_close_only_the_panel() {
    let mut app = app();
    app.set_alive("run-test", true);
    press(&mut app, 'x');
    assert_eq!(press(&mut app, 'q'), None);
    assert!(app.quit);
    assert_eq!(app.models[0].terminal, None);
    let mut other = self::app();
    assert_eq!(
        other.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        None
    );
    assert!(other.quit);
}
#[test]
fn detail_expands_scrolls_and_offers_save_scope() {
    let mut app = app();
    app.view = View::Detail {
        agent: "agent-1".into(),
    };
    app.handle_key(key(KeyCode::Enter));
    assert!(app.expanded);
    press(&mut app, 'j');
    assert_eq!(app.scroll, 1);
    press(&mut app, 'k');
    assert_eq!(app.scroll, 0);
    assert_eq!(press(&mut app, 's'), None);
    assert_eq!(app.dialog, wf_tui::Dialog::SaveWorkflow);
    assert!(app.take_save_request().is_none());
}
#[test]
fn release_and_repeat_do_not_duplicate_control_actions() {
    let mut app = app();
    app.set_alive("run-test", true);
    let mut event = key(KeyCode::Char('p'));
    event.kind = KeyEventKind::Release;
    assert_eq!(app.handle_key(event), None);
    event.kind = KeyEventKind::Repeat;
    assert_eq!(app.handle_key(event), None);
}

#[test]
fn confirmation_stays_bound_to_the_original_run() {
    let mut original = app();
    let mut second = original.models[0].clone();
    second.run_id = "run-second".into();
    original.extend_runs(vec![second]);
    original.view = View::Runs;
    original.set_alive("run-test", true);
    original.set_alive("run-second", true);
    press(&mut original, 'x');
    original.selected = 1;
    assert_eq!(press(&mut original, 'y'), Some(ControlCommand::Stop));
    assert_eq!(original.command_run_id(), Some("run-test"));
}

#[test]
fn detail_scroll_stops_at_the_end_and_moves_back_immediately() {
    let mut app = app();
    app.models[0].agents.get_mut("agent-1").unwrap().spec.prompt = "line\n".repeat(100);
    app.view = View::Detail {
        agent: "agent-1".into(),
    };
    app.expanded = true;
    app.set_viewport(60, 10);
    for _ in 0..200 {
        press(&mut app, 'j');
    }
    let end = app.scroll;
    assert!(end > 0 && end < 200);
    press(&mut app, 'k');
    assert_eq!(app.scroll, end - 1);
}

#[test]
fn detail_follows_tail_only_when_at_bottom() {
    let mut app = app();
    app.view = View::Detail {
        agent: "agent-1".into(),
    };
    app.expanded = true;
    app.models[0].agents.get_mut("agent-1").unwrap().spec.prompt = "line\n".repeat(30);
    app.set_viewport(60, 12);
    for _ in 0..100 {
        press(&mut app, 'j');
    }
    let before = app.scroll;
    app.models[0].apply(&RunEvent::AgentUpdate {
        id: "agent-1".into(),
        event: wf_core::AgentEvent::Activity {
            kind: wf_core::ActivityKind::Message,
            text: "additional\n".repeat(10),
            truncated: false,
        },
    });
    app.set_viewport(60, 12);
    assert!(app.scroll > before);
    press(&mut app, 'k');
    let scrolled_up = app.scroll;
    app.models[0].apply(&RunEvent::AgentUpdate {
        id: "agent-1".into(),
        event: wf_core::AgentEvent::Activity {
            kind: wf_core::ActivityKind::Reasoning,
            text: "more\n".repeat(10),
            truncated: false,
        },
    });
    app.set_viewport(60, 12);
    assert_eq!(app.scroll, scrolled_up);
}
#[test]
fn run_filters_keep_commands_bound_to_the_visible_selection() {
    let mut app = app();
    let mut done = app.models[0].clone();
    done.run_id = "run-done".into();
    done.apply(&RunEvent::RunFinished {
        status: wf_core::RunStatus::Completed,
        result: None,
    });
    app.extend_runs(vec![done]);
    app.view = View::Runs;
    app.set_alive("run-test", true);
    press(&mut app, 'f');
    assert_eq!(app.selected_run_id(), Some("run-test"));
    assert_eq!(press(&mut app, 'p'), Some(ControlCommand::Pause));
    assert_eq!(app.command_run_id(), Some("run-test"));
    press(&mut app, 'f');
    assert_eq!(app.selected_run_id(), Some("run-done"));
    assert_eq!(press(&mut app, 'p'), None);
}

#[test]
fn uppercase_and_control_shift_c_work() {
    let mut panel = app();
    panel.handle_key(key(KeyCode::Char('Q')));
    assert!(panel.quit);
    let mut panel = app();
    panel.handle_key(KeyEvent::new(
        KeyCode::Char('C'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));
    assert!(panel.quit);
}

#[test]
fn agent_commands_use_generation_from_attempt_retry_and_inspect() {
    let mut app = app();
    app.set_alive("run-test", true);
    app.view = View::Agents {
        phase: "Review".into(),
    };
    assert_eq!(
        press(&mut app, 'i'),
        Some(ControlCommand::InspectAgent {
            id: "agent-1".into(),
            generation: 1,
        })
    );
    app.models[0].apply(&RunEvent::Retry {
        id: "agent-1".into(),
        attempt: 2,
        reason: "transient".into(),
    });
    assert_eq!(app.models[0].agents["agent-1"].attempt, 2);
    assert_eq!(app.models[0].agents["agent-1"].generation(), 2);
    assert_eq!(
        press(&mut app, 'x'),
        Some(ControlCommand::StopAgent {
            id: "agent-1".into(),
            generation: 2,
        })
    );
    assert_eq!(
        press(&mut app, 'r'),
        Some(ControlCommand::RestartAgent {
            id: "agent-1".into(),
            generation: 2,
            model_override: None,
            effort_override: None,
        })
    );
    assert_eq!(
        press(&mut app, 'i'),
        Some(ControlCommand::InspectAgent {
            id: "agent-1".into(),
            generation: 2,
        })
    );
}

#[test]
fn inspect_requires_a_selected_agent_in_a_live_run() {
    let mut app = app();
    app.handle_key(key(KeyCode::Down));
    assert_eq!(press(&mut app, 'i'), None);
    assert!(
        app.notice
            .as_deref()
            .is_some_and(|notice| notice.contains("Read-only"))
    );
    app.set_alive("run-test", true);
    assert_eq!(
        press(&mut app, 'i'),
        Some(ControlCommand::InspectAgent {
            id: "agent-1".into(),
            generation: 1,
        })
    );
    press(&mut app, 'x');
    press(&mut app, 'y');
    assert_eq!(
        press(&mut app, 'i'),
        Some(ControlCommand::InspectAgent {
            id: "agent-1".into(),
            generation: 1,
        })
    );
}

#[test]
fn steer_input_is_bounded_bound_to_generation_and_can_be_cancelled() {
    let mut app = app();
    app.set_alive("run-test", true);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(press(&mut app, 'm'), None);
    assert_eq!(app.dialog, Dialog::SteerAgent);
    for ch in "focus on auth".chars() {
        press(&mut app, ch);
    }
    app.handle_key(key(KeyCode::Backspace));
    app.handle_key(key(KeyCode::Left));
    assert_eq!(app.dialog, Dialog::SteerAgent);
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.dialog, Dialog::None);
    press(&mut app, 'm');
    assert_eq!(app.handle_key(key(KeyCode::Enter)), None);
    assert_eq!(app.dialog, Dialog::SteerAgent);
}

#[test]
fn steer_submits_message_and_rejects_empty_or_stale_generation() {
    let mut app = app();
    app.set_alive("run-test", true);
    app.handle_key(key(KeyCode::Down));
    press(&mut app, 'm');
    assert_eq!(app.handle_key(key(KeyCode::Enter)), None);
    assert_eq!(app.dialog, Dialog::SteerAgent);
    assert!(
        app.notice
            .as_deref()
            .is_some_and(|notice| notice.contains("1 to 8192"))
    );
    for ch in "focus on auth".chars() {
        press(&mut app, ch);
    }
    assert_eq!(
        app.handle_key(key(KeyCode::Enter)),
        Some(ControlCommand::SteerAgent {
            id: "agent-1".into(),
            generation: 1,
            message: "focus on auth".into(),
        })
    );
    assert_eq!(app.dialog, Dialog::None);
    assert_eq!(press(&mut app, 'm'), None);
    for ch in "next".chars() {
        press(&mut app, ch);
    }
    app.models[0].apply(&RunEvent::Retry {
        id: "agent-1".into(),
        attempt: 2,
        reason: "restart".into(),
    });
    assert_eq!(app.handle_key(key(KeyCode::Enter)), None);
    assert_eq!(app.dialog, Dialog::None);
    assert!(
        app.notice
            .as_deref()
            .is_some_and(|notice| notice.contains("generation"))
    );
}

#[test]
fn steer_is_unavailable_read_only_and_when_not_running() {
    let mut app = app();
    app.handle_key(key(KeyCode::Down));
    assert_eq!(press(&mut app, 'm'), None);
    assert_eq!(app.dialog, Dialog::None);
    assert!(app.notice.is_some());
    app.set_alive("run-test", true);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(press(&mut app, 'm'), None);
    assert_eq!(app.dialog, Dialog::None);
    assert!(app.notice.is_some());
}

#[test]
fn agent_selection_stays_bound_to_stable_id_when_order_changes() {
    let mut app = app();
    app.view = View::Agents {
        phase: "Review".into(),
    };
    app.reconcile_selection();
    assert_eq!(app.selected, 0);
    assert_eq!(
        app.visible_agent_ids()
            .get(app.selected)
            .map(String::as_str),
        Some("agent-1")
    );
    let mut extra = wf_core::AgentSpec::new("extra");
    extra.phase = Some("Review".into());
    app.models[0].apply(&RunEvent::AgentStarted {
        id: "agent-0".into(),
        key: AgentKey("agent-0".into()),
        spec: Box::new(extra),
        attempt: 1,
        defaults: None,
    });
    app.models[0].agent_order.insert(0, "agent-0".into());
    app.reconcile_selection();
    assert_eq!(
        app.visible_agent_ids()
            .get(app.selected)
            .map(String::as_str),
        Some("agent-1")
    );
}

#[test]
fn resolved_or_missing_approval_never_emits_a_response() {
    let mut app = app();
    app.set_alive("run-test", true);
    app.models[0].apply(&approval_request());
    app.view = View::Approval {
        request: "approve-test".into(),
    };
    app.models[0].apply(&RunEvent::ApprovalResolved {
        request_id: "approve-test".into(),
        agent_id: "agent-1".into(),
        decision: wf_core::ApprovalDecision::Deny { reason: None },
    });
    assert_eq!(press(&mut app, 'a'), None);
    assert!(app.notice.is_some());
}
