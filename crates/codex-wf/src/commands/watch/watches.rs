use super::{EventReader, RunEvent, RunModel, RunStatus, WatchState, commands};
use commands::watcher::{self, WatchDefinition, WatchPaths};
use std::time::SystemTime;
#[derive(Debug)]
pub(super) struct WatchEntry {
    pub(super) paths: WatchPaths,
    reader: EventReader,
    index: usize,
    pub(super) created: Option<SystemTime>,
    pub(super) finished: Option<SystemTime>,
}
impl WatchState {
    pub(super) fn discover_watches(&mut self, models: &mut Vec<RunModel>) -> Result<(), String> {
        for paths in watcher::list(&self.root)? {
            if self.only.as_ref().is_some_and(|id| id != paths.id())
                || self
                    .watches
                    .iter()
                    .any(|entry| entry.paths.id() == paths.id())
            {
                continue;
            }
            let definition = paths.definition()?;
            let name = match definition {
                WatchDefinition::Monitor(spec) => format!("Monitor: {}", spec.description),
                WatchDefinition::Loop(job) => format!("Loop: {}", job.prompt),
            };
            models.push(RunModel {
                watcher: true,
                run_id: paths.id().into(),
                name,
                ..RunModel::default()
            });
            self.watches.push(WatchEntry {
                reader: EventReader::open(paths.events()),
                paths,
                index: self.app.models.len() + models.len() - 1,
                created: None,
                finished: None,
            });
        }
        Ok(())
    }
    pub(super) fn poll_watches(&mut self, discover: bool) -> Result<(), String> {
        for entry in &mut self.watches {
            let model = self
                .app
                .models
                .get_mut(entry.index)
                .ok_or("watcher panel model missing")?;
            if !discover && model.terminal.is_some() {
                continue;
            }
            if !entry
                .paths
                .state()
                .try_exists()
                .map_err(|error| error.to_string())?
            {
                self.app.notice = Some(format!("Watcher {} was removed", entry.paths.id()));
                self.app.set_alive(entry.paths.id(), false);
                continue;
            }
            let events = match entry.reader.poll() {
                Ok(events) => events,
                Err(error) if self.only.is_none() => {
                    model.terminal = Some(RunStatus::Failed {
                        message: format!("Event log: {error}"),
                    });
                    self.app.set_alive(entry.paths.id(), false);
                    continue;
                }
                Err(error) => return Err(error.to_string()),
            };
            for event in events {
                if matches!(&event,RunEvent::RunStarted{run_id,..} if run_id!=entry.paths.id()) {
                    return Err("watcher log id mismatch".into());
                }
                model.apply(&event);
            }
            if entry.created.is_none() {
                entry.created = std::fs::metadata(entry.paths.events())
                    .ok()
                    .and_then(|metadata| metadata.created().ok());
            }
            let state = match watcher::status(&self.root, entry.paths.id()) {
                Ok(state) => state,
                Err(_) if entry.paths.state().try_exists().is_ok_and(|exists| !exists) => {
                    self.app.set_alive(entry.paths.id(), false);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let alive = state.status == "running";
            if !alive
                && !matches!(state.status.as_str(), "prepared" | "approved")
                && model.terminal.is_none()
            {
                model.terminal = Some(if state.status == "failed" {
                    RunStatus::Failed {
                        message: "Watcher failed; inspect result.json/stderr.log".into(),
                    }
                } else {
                    RunStatus::Stopped
                });
            }
            if !alive && model.terminal.is_some() && entry.finished.is_none() {
                entry.finished = std::fs::metadata(entry.paths.events())
                    .ok()
                    .and_then(|meta| meta.modified().ok());
            }
            self.app.set_alive(entry.paths.id(), alive);
        }
        Ok(())
    }
}
