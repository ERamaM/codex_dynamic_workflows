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
    finished: Option<SystemTime>,
    result_checked: bool,
    read_failed: bool,
}
#[derive(Debug)]
pub struct WatchState {
    client_id: String,
    pub app: App,
    root: PathBuf,
    only: Option<String>,
    project: Option<(PathBuf, PathBuf)>,
    entries: Vec<Entry>,
    watches: Vec<watches::WatchEntry>,
    last_discovery: Option<Instant>,
}
impl WatchState {
    /// # Errors
    /// Reports invalid run selection, complete corrupt logs and filesystem failures.
    pub fn open(root: &Path, only: Option<&str>) -> Result<Self, String> {
        Self::open_scoped(root, only, None)
    }

    fn open_scoped(
        root: &Path,
        only: Option<&str>,
        project: Option<(PathBuf, PathBuf)>,
    ) -> Result<Self, String> {
        let mut state = Self {
            client_id: uuid::Uuid::new_v4().to_string(),
            app: App::new(vec![]),
            root: root.into(),
            only: only.map(str::to_owned),
            project,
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
            if let Some((cwd, home)) = &self.project
                && !runner::RunConfig::load(&dir).is_ok_and(|config| {
                    matches!(config.owner, Some(runner::WorkflowOwner::DirectThread { codex_home, .. })
                        if codex_home == *home && config.cwd == *cwd)
                })
            {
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
                finished: None,
                result_checked: false,
                read_failed: false,
            });
            models.push(model);
        }
        if self.project.is_none() {
            self.discover_watches(&mut models)?;
        }
        self.app.extend_runs(models);
        Ok(())
    }
    /// # Errors
    /// Waits for missing/partial event files; rejects corrupt complete data and mismatched run ids.
    pub fn poll(&mut self) -> Result<(), String> {
        let discover = self
            .last_discovery
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
            || (self.project.is_none() && self.entries.is_empty() && self.watches.is_empty());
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
            if !discover && model.terminal.is_some() {
                continue;
            }
            let alive = match poll_entry(entry, model) {
                Ok(Some(alive)) => alive,
                Ok(None) => {
                    self.app.notice = Some(format!("Run {} was removed", entry.id));
                    false
                }
                Err(error) if self.only.is_none() => {
                    entry.read_failed = true;
                    model.terminal = Some(RunStatus::Failed { message: error });
                    false
                }
                Err(error) => return Err(error),
            };
            self.app.set_alive(&entry.id, alive);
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
        let bound;
        let command = if let ControlCommand::RespondApproval {
            request_id,
            decision,
            ..
        } = command
        {
            bound = ControlCommand::RespondApproval {
                client_id: self.client_id.clone(),
                request_id: request_id.clone(),
                decision: decision.clone(),
            };
            &bound
        } else {
            command
        };
        let response = control::send(&dir, command).await?;
        if matches!(
            command,
            ControlCommand::InspectAgent { .. } | ControlCommand::SteerAgent { .. }
        ) {
            let agent: wf_core::AgentStatus =
                serde_json::from_value(response.clone()).map_err(|e| e.to_string())?;
            self.app.notice = Some(format!(
                "{} #{}: {} / {} / {}. {}",
                agent.id,
                agent.generation,
                response["status"].as_str().unwrap_or(&agent.state),
                agent.phase.as_deref().unwrap_or("-"),
                agent.activity.as_deref().unwrap_or("-"),
                agent.reason.as_deref().unwrap_or(if agent.can_steer {
                    "Steer available"
                } else {
                    "Steer unavailable"
                })
            ));
        }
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
        let (created, finished) = if let Some(entry) = self.entries.iter().find(|e| e.id == id) {
            (entry.created?, entry.finished)
        } else {
            let entry = self.watches.iter().find(|entry| entry.paths.id() == id)?;
            (entry.created?, entry.finished)
        };
        let end = if self.app.read_only() {
            finished?
        } else {
            SystemTime::now()
        };
        end.duration_since(created).ok()
    }
}
fn poll_entry(entry: &mut Entry, model: &mut RunModel) -> Result<Option<bool>, String> {
    if !entry
        .dir
        .state_path()
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        return Ok(None);
    }
    if std::mem::take(&mut entry.read_failed) {
        model.terminal = None;
    }
    let events = entry
        .reader
        .poll_observed()
        .map_err(|error| format!("Event log: {error}"))?;
    for observed in events {
        if let RunEvent::RunStarted { run_id, .. } = &observed.event {
            if *run_id != entry.id {
                return Err("event log run id does not match selected directory".into());
            }
            entry.result_checked = false;
            entry.finished = None;
        }
        model.apply_observed(&observed.event, observed.observed_ms);
    }
    if entry.created.is_none() {
        entry.created = std::fs::metadata(entry.dir.events_path())
            .ok()
            .and_then(|metadata| metadata.created().ok());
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
            return Ok(None);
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
                message: "The runner reported a failure; the final event is missing.".into(),
            }),
            _ => None,
        };
    }
    if model.terminal.is_some() && !alive {
        entry.finished = entry.finished.or(state.updated_at).or_else(|| {
            std::fs::metadata(entry.dir.events_path())
                .ok()?
                .modified()
                .ok()
        });
        if !entry.result_checked
            && model.result.is_none()
            && state.status != "interrupted"
            && entry.dir.result_path().is_file()
        {
            entry.result_checked = true;
            model.set_result(actions::result(&entry.dir)?);
        }
    }
    Ok(Some(alive && model.terminal.is_none()))
}

/// Follow persistent state and send explicitly requested control messages.
/// # Errors
/// Reports terminal and state failures; dropping the panel never stops the runner.
pub async fn run(root: &Path, only: Option<&str>) -> Result<(), String> {
    show(WatchState::open(root, only)?).await
}

/// Open the interactive project list without including unrelated monitors or profiles.
/// # Errors
/// Returns directory, configuration and terminal errors.
pub async fn run_project(root: &Path) -> Result<(), String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let home = commands::InstallPaths::current(root.into())?.codex_home;
    let project = (
        wf_store::canonicalize_display(&cwd).map_err(|e| e.to_string())?,
        wf_store::canonicalize_display(&home).map_err(|e| e.to_string())?,
    );
    show(WatchState::open_scoped(root, None, Some(project))?).await
}

async fn show(mut watch: WatchState) -> Result<(), String> {
    let mut session = Session::enter().map_err(|e| e.to_string())?;
    let (target, changes) = tokio::sync::watch::channel(None);
    let worker = tokio::spawn(keep_interactive(changes, watch.client_id.clone()));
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
    let mut retry = RetryTask::default();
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
        retry.poll(watch).await;
    }
    Ok(())
}

#[derive(Default)]
struct RetryTask(Option<tokio::task::JoinHandle<Result<String, String>>>);

impl RetryTask {
    async fn poll(&mut self, watch: &mut WatchState) {
        if self
            .0
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
            && let Some(task) = self.0.take()
        {
            let outcome = task.await.unwrap_or_else(|error| Err(error.to_string()));
            watch.app.notice = Some(outcome.map_or_else(
                |error| format!("Could not resume: {error}"),
                |id| format!("Resuming {id}"),
            ));
        }
        if let Some(request) = watch.app.take_retry_request() {
            if self.0.is_some() {
                watch.app.notice = Some("A retry is already waiting for the runner.".into());
            } else if !watch.app.quit {
                watch.app.notice = Some(format!("Waiting to resume {}...", request.run_id));
                let root = watch.root.clone();
                self.0 = Some(tokio::spawn(
                    async move { actions::retry(&root, request).await },
                ));
            }
        }
    }
}

impl Drop for RetryTask {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

async fn keep_interactive(
    mut target: tokio::sync::watch::Receiver<Option<RunDir>>,
    client: String,
) {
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

#[cfg(test)]
mod project_tests {
    use super::*;

    #[test]
    fn project_picker_excludes_foreign_profiles_and_directories() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = temp.path();
        let cwd = root.join("project");
        let home = root.join("profile");
        let mut wanted = String::new();
        for (dir, profile) in [
            (cwd.clone(), Some(home.clone())),
            (cwd.clone(), Some(root.join("other"))),
            (root.join("elsewhere"), Some(home.clone())),
            (cwd.clone(), None),
        ] {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let mut cfg = runner::RunConfig::new(dir, serde_json::Value::Null, None);
            cfg.owner = profile.map(|codex_home| runner::WorkflowOwner::DirectThread {
                codex_home,
                thread_id: "example".into(),
            });
            let run = commands::prepare_run(
                root,
                "export const meta={name:'example',description:'test'};return 1;",
                &cfg,
            )?;
            if wanted.is_empty() {
                wanted = commands::run_id(&run)?;
            }
        }
        let watch = WatchState::open_scoped(root, None, Some((cwd, home)))?;
        assert_eq!(watch.app.models.len(), 1);
        assert_eq!(watch.app.models[0].run_id, wanted);
        Ok(())
    }
}
