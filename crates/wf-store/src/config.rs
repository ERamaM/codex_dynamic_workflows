use serde_json::{Map, Value};
use std::{
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};
use wf_core::config::WorkflowConfig;

const MAX_CONFIG_BYTES: u64 = 64 * 1024;

/// Load global settings alone for commands whose scope is the entire state root.
/// # Errors
/// Reports invalid configuration, linked paths, and filesystem failures.
pub fn load_global(root: &Path) -> Result<WorkflowConfig, String> {
    let path = root.join("config.toml");
    let mut config = base_settings()?;
    read_into(&path, &mut config)?;
    decode(config, &path)
}

/// # Errors
/// Reports unreadable or invalid configuration, linked project paths and policy violations.
pub fn load(root: &Path, cwd: &Path) -> Result<WorkflowConfig, String> {
    let global = load_global(root)?;
    let Some(path) = project_file(cwd)? else {
        return Ok(global);
    };
    let mut settings = serde_json::to_value(&global).map_err(|error| error.to_string())?;
    if !read_into(&path, &mut settings)? {
        return Ok(global);
    }
    let effective = decode(settings, &path)?;
    if effective.auto_resume_quota && !global.auto_resume_quota
        || effective.cache_warmup && !global.cache_warmup
        || effective.routing_policy != global.routing_policy
    {
        return Err(
            "project cannot enable quota recovery or cache warmup, or change global model routing"
                .into(),
        );
    }
    if effective.approvals.interactive && !global.approvals.interactive {
        return Err(format!(
            "{}: project cannot enable interactive approvals",
            path.display()
        ));
    }
    if effective.retention.clean_days().is_some_and(|days| {
        global
            .retention
            .clean_days()
            .is_none_or(|global_days| days < global_days)
    }) {
        return Err(format!(
            "{}: project retention cannot be more aggressive than global retention",
            path.display()
        ));
    }
    Ok(effective)
}

fn base_settings() -> Result<Value, String> {
    serde_json::to_value(WorkflowConfig::default()).map_err(|error| error.to_string())
}

fn decode(settings: Value, path: &Path) -> Result<WorkflowConfig, String> {
    let config: WorkflowConfig =
        serde_json::from_value(settings).map_err(|error| format!("{}: {error}", path.display()))?;
    config
        .validate()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(config)
}

fn read_into(path: &Path, settings: &mut Value) -> Result<bool, String> {
    crate::refuse_links(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!("{}: configuration exceeds 64 KiB", path.display()));
    }
    let values: Map<String, Value> =
        toml_edit::de::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    merge(settings, Value::Object(values));
    Ok(true)
}

fn merge(base: &mut Value, overrides: Value) {
    match (base, overrides) {
        (Value::Object(base), Value::Object(overrides)) => {
            for (key, value) in overrides {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, overrides) => *base = overrides,
    }
}
fn project_file(cwd: &Path) -> Result<Option<PathBuf>, String> {
    if !cwd.is_absolute() {
        return Err("project configuration requires an absolute working directory".into());
    }
    crate::refuse_links(cwd).map_err(|error| error.to_string())?;
    for candidate in cwd.ancestors() {
        let marker = candidate.join(".git");
        match fs::symlink_metadata(&marker) {
            Ok(meta) if meta.is_file() || meta.is_dir() => {
                crate::refuse_links(&marker).map_err(|error| error.to_string())?;
                return Ok(Some(candidate.join(".codex-wf/config.toml")));
            }
            Ok(_) => return Err(format!("invalid Git marker: {}", marker.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", marker.display())),
        }
    }
    Ok(None)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests use temporary config files and Git markers.
mod tests {
    use super::*;

    fn repository(root: &Path) -> PathBuf {
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir(repo.join(".codex-wf")).unwrap();
        fs::create_dir(repo.join("nested")).unwrap();
        repo
    }

    #[test]
    fn config_loads_global_and_project_override_with_precedence() {
        let root = tempfile::tempdir().unwrap();
        let repo = repository(root.path());
        fs::write(
            root.path().join("config.toml"),
            "[limits]\nmax_concurrent=3\n[defaults]\nmodel='fixture'\n[panel]\nauto_open=false\n",
        )
        .unwrap();
        fs::write(
            repo.join(".codex-wf/config.toml"),
            "[limits]\nmax_concurrent=2\n[panel]\npreferred='manual'\nsplit_size=0.6\n",
        )
        .unwrap();
        let effective = load(root.path(), &repo.join("nested")).unwrap();
        assert_eq!(effective.limits.max_concurrent, 2);
        assert_eq!(effective.defaults.model.as_deref(), Some("fixture"));
        assert!(!effective.panel.auto_open);
        assert_eq!(
            effective.panel.preferred,
            wf_core::config::PanelPreference::Manual
        );
        assert!((effective.panel.split_size - 0.6).abs() < f64::EPSILON);
        assert_eq!(load_global(root.path()).unwrap().limits.max_concurrent, 3);
    }

    #[test]
    fn project_config_cannot_exceed_security_ceilings_or_use_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let repo = repository(root.path());
        fs::write(
            root.path().join("config.toml"),
            "[approvals]\ninteractive=false\n[retention]\nauto_clean_days=30\n",
        )
        .unwrap();
        let path = repo.join(".codex-wf/config.toml");
        for (text, expected) in [
            ("auto_resume_quota=true", "cannot enable"),
            ("cache_warmup=true", "cannot enable"),
            ("[limits]\nmax_concurrent=17", "max_concurrent"),
            ("[approvals]\ninteractive=true", "cannot enable"),
            ("[retention]\nauto_clean_days=29", "more aggressive"),
            ("[limits]\nmax_agents=1001", "unknown field"),
        ] {
            fs::write(&path, text).unwrap();
            assert!(load(root.path(), &repo).unwrap_err().contains(expected));
        }
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(root.path().join("config.toml"), &path).unwrap();
            assert!(load(root.path(), &repo).is_err());
        }
    }

    #[test]
    fn unknown_config_field_produces_clear_error() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("config.toml"), "[panel]\nautoOpen=true").unwrap();
        let error = load_global(root.path()).unwrap_err();
        assert!(
            error.contains("config.toml")
                && error.contains("unknown field")
                && error.contains("autoOpen")
        );
    }

    #[test]
    fn missing_config_uses_defaults_silently() {
        let root = tempfile::tempdir().unwrap();
        let repo = repository(root.path());
        assert_eq!(load(root.path(), &repo).unwrap(), WorkflowConfig::default());
    }
}
