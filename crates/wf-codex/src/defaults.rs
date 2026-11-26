//! Read-only configuration hints, never proof of the effective project model.

use std::path::{Path, PathBuf};
use wf_core::ModelDefaults;

pub(crate) fn configured() -> Option<ModelDefaults> {
    let home = selected_home(
        std::env::var_os("CODEX_HOME").map(PathBuf::from),
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from),
    )?;
    read_defaults(&home)
}

fn selected_home(codex_home: Option<PathBuf>, user_home: Option<PathBuf>) -> Option<PathBuf> {
    let nonempty = |path: &PathBuf| !path.as_os_str().is_empty();
    codex_home
        .filter(nonempty)
        .or_else(|| user_home.filter(nonempty).map(|home| home.join(".codex")))
}

fn read_defaults(home: &Path) -> Option<ModelDefaults> {
    let config = std::fs::read_to_string(home.join("config.toml")).ok()?;
    let doc = config.parse::<toml_edit::DocumentMut>().ok()?;
    let profile = doc
        .get("profile")
        .and_then(toml_edit::Item::as_str)
        .and_then(|name| {
            doc.get("profiles")?
                .as_table_like()?
                .get(name)?
                .as_table_like()
        });
    let read = |key: &str| -> Option<Option<String>> {
        match profile
            .and_then(|profile| profile.get(key))
            .or_else(|| doc.get(key))
        {
            None => Some(None),
            Some(value) => Some(Some(value.as_str()?.to_owned())),
        }
    };
    let model = read("model")?;
    let effort = read("model_reasoning_effort")?;
    (model.is_some() || effort.is_some()).then_some(ModelDefaults { model, effort })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_profile_overrides_only_configured_defaults() -> Result<(), Box<dyn std::error::Error>>
    {
        let home = tempfile::tempdir()?;
        std::fs::write(
            home.path().join("config.toml"),
            "profile = 'custom'\nmodel = 'base'\nmodel_reasoning_effort = 'low'\n[profiles.custom]\nmodel = 'profile-model'\n",
        )?;
        assert_eq!(
            read_defaults(home.path()),
            Some(ModelDefaults {
                model: Some("profile-model".into()),
                effort: Some("low".into())
            })
        );
        assert_eq!(
            selected_home(Some(PathBuf::new()), Some(home.path().into())),
            Some(home.path().join(".codex"))
        );
        Ok(())
    }

    #[test]
    fn model_defaults_reads_temp_codex_home() -> Result<(), Box<dyn std::error::Error>> {
        if std::env::var_os("WF_DEFAULTS_TEST_CHILD").is_some() {
            use wf_core::AgentBackend;
            let backend = crate::CodexBackend {
                program: "unused".into(),
                cwd: "unused".into(),
                run_dir: "unused".into(),
            };
            assert_eq!(
                backend.model_defaults(),
                Some(ModelDefaults {
                    model: Some("test-model".into()),
                    effort: Some("low".into())
                })
            );
            return Ok(());
        }
        let home = tempfile::tempdir()?;
        std::fs::write(
            home.path().join("config.toml"),
            "model = 'test-model'\nmodel_reasoning_effort = 'low'\n",
        )?;
        let defaults = read_defaults(home.path()).ok_or("no defaults")?;
        assert_eq!(
            selected_home(Some(home.path().into()), Some("ignored".into())).as_deref(),
            Some(home.path())
        );
        assert_eq!(
            selected_home(None, Some(home.path().into())),
            Some(home.path().join(".codex"))
        );
        assert_eq!(defaults.model.as_deref(), Some("test-model"));
        assert_eq!(defaults.effort.as_deref(), Some("low"));
        // A child test process avoids mutating process-global environment or using unsafe.
        assert!(
            std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "defaults::tests::model_defaults_reads_temp_codex_home"
                ])
                .env("WF_DEFAULTS_TEST_CHILD", "1")
                .env("CODEX_HOME", home.path())
                .status()?
                .success()
        );
        Ok(())
    }

    #[test]
    fn invalid_config_yields_no_defaults() -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        assert!(read_defaults(home.path()).is_none());
        for config in [
            "model = [",
            "model = 4\nmodel_reasoning_effort = false",
            "# empty",
        ] {
            std::fs::write(home.path().join("config.toml"), config)?;
            assert!(read_defaults(home.path()).is_none());
        }
        Ok(())
    }

    #[test]
    fn model_defaults_never_modifies_config() -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("config.toml");
        let config =
            b"# retain comments\nmodel = 'test-model'\n[profiles.custom]\nmodel = 'other'\n";
        std::fs::write(&path, config)?;
        let before = std::fs::metadata(&path)?.modified()?;
        assert!(read_defaults(home.path()).is_some());
        assert_eq!(std::fs::read(&path)?, config);
        assert_eq!(std::fs::metadata(&path)?.modified()?, before);
        Ok(())
    }
}
