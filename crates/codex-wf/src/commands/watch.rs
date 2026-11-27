use crate::{commands, control, runner};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};
use wf_core::{ControlCommand, RunEvent, RunStatus};
use wf_store::RunDir;
use wf_tui::{App, EventReader, RunModel, terminal::Session};
#[path = "watch/actions.rs"]
mod actions;
mod watches;

#[derive(Debug)]
struct Entry {
    id: String,
    dir: RunDir,
    reader: EventReader,
    index: usize,
    created: Option<SystemTime>,
}
#[derive(Debug)]
pub struct WatchState {
    pub app: App,
    root: PathBuf,
    only: Option<String>,
    entries: Vec<Entry>,
    watches: Vec<watches::WatchEntry>,
    last_discovery: Option<Instant>,
}
impl WatchState {
    /// # Errors
    /// Reports invalid run selection, complete corrupt logs and filesystem failures.
    pub fn open(root: &Path, only: Option<&str>) -> Result<Self, String> {
        let mut state = Self {
            app: App::new(vec![]),
            root: root.into(),
            only: only.map(str::to_owned),
            entries: vec![],
            watches: vec![],
            last_discovery: None,
        };
        state.poll()?;
        Ok(state)
    }
    fn discover(&mut self) -> Result<(), String> {
        let dirs = if let Some(id) = &self.only {
            if commands::watcher::WatchPaths::open(&self.root, id)
                .is_ok_and(|paths| paths.spec().is_file())
                || self.entries.iter().any(|entry| entry.id == *id)
                || self.watches.iter().any(|entry| entry.paths.id() == id)
            {
                vec![]
            } else {
                vec![commands::select_run(&self.root, Some(id))?]
            }
        } else {
            commands::list_runs(&self.root)?
        };
        let mut models = vec![];
        for dir in dirs {
            let id = commands::run_id(&dir)?;
            if self.entries.iter().any(|entry| entry.id == id) {
                continue;
            }
            let mut model = RunModel {
                run_id: id.clone(),
                name: id.clone(),
                max_concurrent: actions::slots(&dir)?,
                ..RunModel::default()
            };
            let meta = dir.path().join("meta.json");
            if meta.is_file() {
                let meta: serde_json::Value = runner::read_json(&meta)?;
                if let Some(name) = meta.get("name").and_then(serde_json::Value::as_str) {
                    name.clone_into(&mut model.name);
                }
                if let Some(phases) = meta.get("phases").and_then(serde_json::Value::as_array) {
                    model.phases = phases
                        .iter()
                        .filter_map(|p| p.get("title").and_then(serde_json::Value::as_str))
                        .map(str::to_owned)
                        .collect();
                }
            }
            self.entries.push(Entry {
                id,
                reader: EventReader::open(dir.events_path()),
                dir,
                index: self.app.models.len() + models.len(),
                created: None,
            });
            models.push(model);
        }
        self.discover_watches(&mut models)?;
        self.app.extend_runs(models);
        Ok(())
    }
    /// # Errors
    /// Waits for missing/partial event files; rejects corrupt complete data and mismatched run ids.
    pub fn poll(&mut self) -> Result<(), String> {
        let discover = self
            .last_discovery
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
            || (self.entries.is_empty() && self.watches.is_empty());
        if discover {
            self.discover()?;
            self.last_discovery = Some(Instant::now());
        }
        for entry in &mut self.entries {
            let model = self
                .app
                .models
                .get_mut(entry.index)
                .ok_or("panel model missing")?;
            if !entry
                .dir
                .state_path()
                .try_exists()
                .map_err(|error| error.to_string())?
            {
                self.app.notice = Some(format!("Run {} was removed", entry.id));
                self.app.set_alive(&entry.id, false);
                continue;
            }
            if !discover && model.terminal.is_some() {
                continue;
            }
            for observed in entry.reader.poll_observed().map_err(|e| e.to_string())? {
                let event = observed.event;
                if let RunEvent::RunStarted { run_id, .. } = &event
                    && *run_id != entry.id
                {
                    return Err("event log run id does not match selected directory".into());
                }
                model.apply_observed(&event, observed.observed_ms);
            }
            if entry.created.is_none() {
                entry.created = std::fs::metadata(entry.dir.events_path())
                    .ok()
                    .and_then(|m| m.created().ok());
            }
            let state = match runner::status(&entry.dir) {
                Ok(state) => state,
                Err(_)
                    if entry
                        .dir
                        .state_path()
                        .try_exists()
                        .is_ok_and(|exists| !exists) =>
                {
                    self.app.notice = Some(format!("Run {} was removed", entry.id));
                    self.app.set_alive(&entry.id, false);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let alive = matches!(state.status.as_str(), "running" | "paused");
            model.paused = state.paused;
            if alive {
                model.started = true;
            } else if model.terminal.is_none() {
                model.terminal = match state.status.as_str() {
                    "completed" => Some(RunStatus::Completed),
                    "stopped" => Some(RunStatus::Stopped),
                    "interrupted" => Some(RunStatus::Interrupted),
                    "failed" => Some(RunStatus::Failed {
                        message: "The runner reported a failure; the final event is missing."
                            .into(),
                    }),
                    _ => None,
                };
            }
            if model.result.is_none()
                && model.terminal.is_some()
                && entry.dir.result_path().is_file()
            {
                model.result = actions::result(&entry.dir)?;
            }
            let controls_ready = alive && model.terminal.is_none();
            self.app.set_alive(&entry.id, controls_ready);
        }
        self.poll_watches(discover)?;
        self.app.reconcile_selection();
        Ok(())
    }
    /// # Errors
    /// Sends only to the run captured by the input action, never a subsequently selected row.
    pub async fn send(&mut self, command: &ControlCommand) -> Result<(), String> {
        let id = self
            .app
            .command_run_id()
            .ok_or("no control action selected")?;
        if self.watches.iter().any(|entry| entry.paths.id() == id) {
            if command != &ControlCommand::Stop {
                return Err("Monitors and loops only support Stop".into());
            }
            return commands::watcher::request_stop(&self.root, id);
        }
        let dir = self
            .entries
            .iter()
            .find(|e| e.id == id)
            .ok_or("selected execution disappeared")?
            .dir
            .clone();
        control::send(&dir, command).await?;
        Ok(())
    }
    fn interactive_target(&self) -> Option<RunDir> {
        if self.app.read_only() {
            return None;
        }
        let id = self.app.selected_run_id()?;
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.dir.clone())
    }

    fn save_requested(&mut self) {
        let Some((id, scope)) = self.app.take_save_request() else {
            return;
        };
        let result = commands::select_run(&self.root, Some(&id)).and_then(|dir| {
            let cwd = runner::RunConfig::load(&dir)?.cwd;
            wf_store::Workflows::new(self.root.clone())
                .save(&dir, scope, &cwd)
                .map_err(|e| e.to_string())
        });
        self.app.notice = Some(match result {
            Ok(path) => format!("Workflow saved: {}", path.display()),
            Err(error) => format!("Could not save workflow: {error}"),
        });
    }
    /// File-backed elapsed time, or unknown when the filesystem has no birth time.
    #[must_use]
    pub fn elapsed(&self) -> Option<Duration> {
        let id = self.app.selected_run_id()?;
        let (events, created) = if let Some(entry) = self.entries.iter().find(|e| e.id == id) {
            (entry.dir.events_path(), entry.created?)
        } else {
            let entry = self.watches.iter().find(|entry| entry.paths.id() == id)?;
            (entry.paths.events(), entry.created?)
        };
        let end = if self.app.read_only() {
            // The final event file timestamp stops archived durations from growing.
            std::fs::metadata(events).ok()?.modified().ok()?
        } else {
            SystemTime::now()
        };
        end.duration_since(created).ok()
    }
}
/// Follow persistent state and send explicitly requested control messages.
/// # Errors
/// Reports terminal and state failures; dropping the panel never stops the runner.
pub async fn run(root: &Path, only: Option<&str>) -> Result<(), String> {
    let mut watch = WatchState::open(root, only)?;
    let mut session = Session::enter().map_err(|e| e.to_string())?;
    let (target, changes) = tokio::sync::watch::channel(None);
    let worker = tokio::spawn(keep_interactive(changes));
    let result = watch_loop(&mut watch, &mut session, &target).await;
    drop(target);
    let finished = session.finish().map_err(|error| error.to_string());
    let _ = worker.await;
    result.and(finished)
}

async fn watch_loop(
    watch: &mut WatchState,
    session: &mut Session,
    target: &tokio::sync::watch::Sender<Option<RunDir>>,
) -> Result<(), String> {
    while !watch.app.quit {
        watch.poll()?;
        let selected = watch.interactive_target();
        target.send_if_modified(|current| {
            if current.as_ref().map(RunDir::path) == selected.as_ref().map(RunDir::path) {
                return false;
            }
            *current = selected;
            true
        });
        let (width, height) = session.viewport().map_err(|e| e.to_string())?;
        if let Some((id, offset)) = watch.app.trace_request() {
            let selected = watch.app.selected_run_id().unwrap_or_default();
            let page = watch
                .entries
                .iter()
                .find(|entry| entry.id == selected)
                .map_or_else(
                    || Err("Trace unavailable for this run.".into()),
                    |entry| actions::trace(&entry.dir, id, offset),
                )
                .unwrap_or_else(|text| wf_tui::TracePage {
                    offset,
                    next: None,
                    text,
                });
            watch.app.set_trace_page(page);
        }
        watch.app.set_viewport(width, height);
        let mut state = watch.app.render_state();
        state.elapsed = watch.elapsed();
        state.monochrome = std::env::var_os("NO_COLOR").is_some();
        session.draw(&state).map_err(|e| e.to_string())?;
        if let Some(key) = session
            .next_key(Duration::from_millis(100))
            .map_err(|e| e.to_string())?
            && let Some(command) = watch.app.handle_key(key)
            && let Err(error) = watch.send(&command).await
        {
            watch.app.notice = Some(error);
        }
        watch.save_requested();
        if let Some(copy) = watch.app.take_copy_request() {
            watch.app.notice = Some(
                session
                    .copy(&copy)
                    .map_or_else(|error| error.to_string(), Into::into),
            );
        }
        if let Some(retry) = watch.app.take_retry_request() {
            watch.app.notice = Some(actions::retry(&watch.root, retry).await.map_or_else(
                |error| format!("Could not resume: {error}"),
                |id| format!("Resuming {id}"),
            ));
        }
    }
    Ok(())
}

async fn keep_interactive(mut target: tokio::sync::watch::Receiver<Option<RunDir>>) {
    let client = uuid::Uuid::new_v4().to_string();
    let mut expiry = tokio::time::interval(Duration::from_secs(5));
    expiry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut current: Option<RunDir> = None;
    loop {
        tokio::select! {
            changed = target.changed() => {
                if let Some(previous) = current.take() {
                    let _ = control::interactive(&previous, &client, false).await;
                }
                if changed.is_err() {
                    break;
                }
                current.clone_from(&target.borrow_and_update());
                expiry.reset_immediately();
            },
            _ = expiry.tick() => {
                if let Some(dir) = &current {
                    let _ = control::interactive(dir, &client, true).await;
                }
            },
        }
    }
}
