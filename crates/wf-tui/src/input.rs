use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Up,
    Down,
    ScrollUp,
    ScrollDown,
    Enter,
    Back,
    Filter,
    Pause,
    Stop,
    Restart,
    Inspect,
    Steer,
    Save,
    SaveProject,
    SavePersonal,
    Quit,
    Confirm,
    Cancel,
}
pub(crate) fn action(key: KeyEvent) -> Option<Action> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let code = match key.code {
        KeyCode::Char(ch) => KeyCode::Char(ch.to_ascii_lowercase()),
        code => code,
    };
    if key.modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
        return Some(Action::Quit);
    }
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }
    let action = match code {
        KeyCode::Up => Action::Up,
        KeyCode::Down => Action::Down,
        KeyCode::Enter | KeyCode::Right => Action::Enter,
        KeyCode::Esc | KeyCode::Left => Action::Back,
        KeyCode::Char('j') => Action::ScrollDown,
        KeyCode::Char('k') => Action::ScrollUp,
        KeyCode::Char('f') => Action::Filter,
        KeyCode::Char('p') => Action::Pause,
        KeyCode::Char('x') => Action::Stop,
        KeyCode::Char('r') => Action::Restart,
        KeyCode::Char('i') => Action::Inspect,
        KeyCode::Char('m' | 'e') => Action::Steer,
        KeyCode::Char('s') => Action::Save,
        KeyCode::Char('1') => Action::SaveProject,
        KeyCode::Char('2') => Action::SavePersonal,
        KeyCode::Char('q') => Action::Quit,
        KeyCode::Char('y') => Action::Confirm,
        KeyCode::Char('n') => Action::Cancel,
        _ => return None,
    };
    if key.kind == KeyEventKind::Repeat
        && !matches!(
            action,
            Action::Up | Action::Down | Action::ScrollUp | Action::ScrollDown
        )
    {
        None
    } else {
        Some(action)
    }
}
