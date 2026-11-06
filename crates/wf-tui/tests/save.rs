use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use wf_tui::{App, RunModel};
fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}
#[test]
fn save_requires_scope_and_captures_archived_run() {
    let mut app = App::new(vec![RunModel {
        run_id: "archive".into(),
        ..RunModel::default()
    }]);
    assert!(app.read_only());
    app.handle_key(key('s'));
    assert!(app.take_save_request().is_none());
    app.handle_key(key('2'));
    assert_eq!(
        app.take_save_request(),
        Some(("archive".into(), wf_store::Scope::Personal))
    );
    app.handle_key(key('s'));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.take_save_request().is_none());
}
