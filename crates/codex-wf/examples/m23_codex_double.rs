//! Offline fake Codex double for M23 publication checks.
//!
//! Supports only `--version` and `mcp add codex-wf -- <executable> mcp`.
//! Registration writes a fresh `config.toml` into a synthetic temporary
//! `CODEX_HOME` and a sibling
//! `CODEX_WF_HOME` state directory carrying the `.m23-test-home` sentinel. It never spawns processes or uses network.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use toml_edit::{Array, DocumentMut, Item, Table, value};

const VERSION: &str = "codex-cli 0.167.0\n";
const SENTINEL: &str = ".m23-test-home";

enum Command {
    Version,
    RegisterMcp { executable: PathBuf },
}

fn main() -> ExitCode {
    match run_command(env::args_os().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "m23_codex_double: {error}");
            ExitCode::from(2u8)
        }
    }
}

fn run_command(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let args: Vec<OsString> = args.into_iter().collect();
    match parse_args(&args)? {
        Command::Version => write_version(),
        Command::RegisterMcp { executable } => register_mcp(&executable),
    }
}

fn parse_args(args: &[OsString]) -> Result<Command, String> {
    if args.len() == 1 && args[0].as_os_str() == OsStr::new("--version") {
        return Ok(Command::Version);
    }
    if args.len() == 6
        && args[0].as_os_str() == OsStr::new("mcp")
        && args[1].as_os_str() == OsStr::new("add")
        && args[2].as_os_str() == OsStr::new("codex-wf")
        && args[3].as_os_str() == OsStr::new("--")
        && args[5].as_os_str() == OsStr::new("mcp")
    {
        if args[4].is_empty() {
            return Err("executable path cannot be empty".into());
        }
        return Ok(Command::RegisterMcp {
            executable: PathBuf::from(args[4].clone()),
        });
    }
    Err("expected --version or mcp add codex-wf -- <executable> mcp".into())
}

fn write_version() -> Result<(), String> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(VERSION.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|error| format!("cannot write --version output: {error}"))
}

fn register_mcp(executable: &Path) -> Result<(), String> {
    let codex_home = required_env("CODEX_HOME")?;
    let state_root = required_env("CODEX_WF_HOME")?;
    register_mcp_in(&codex_home, &state_root, executable)
}

fn required_env(name: &str) -> Result<PathBuf, String> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is required"))
}

fn register_mcp_in(codex_home: &Path, state_root: &Path, executable: &Path) -> Result<(), String> {
    let config = validate_home(codex_home, state_root)?;
    let command = executable
        .to_str()
        .ok_or("executable path is not valid Unicode")?;
    let contents = config_toml(command);
    create_config(&config, contents.as_bytes())
}

fn validate_home(codex_home: &Path, state_root: &Path) -> Result<PathBuf, String> {
    if !codex_home.is_absolute() || !state_root.is_absolute() {
        return Err("CODEX_HOME and CODEX_WF_HOME must be absolute paths".into());
    }
    reject_links(codex_home)?;
    reject_links(state_root)?;
    let codex_meta = fs::symlink_metadata(codex_home)
        .map_err(|error| format!("CODEX_HOME is not accessible: {error}"))?;
    if !codex_meta.is_dir() || codex_meta.file_type().is_symlink() {
        return Err("CODEX_HOME must be a real directory".into());
    }
    let state_meta = fs::symlink_metadata(state_root)
        .map_err(|error| format!("CODEX_WF_HOME is not accessible: {error}"))?;
    if !state_meta.is_dir() || state_meta.file_type().is_symlink() {
        return Err("CODEX_WF_HOME must be a real directory".into());
    }
    let temp = env::temp_dir()
        .canonicalize()
        .map_err(|error| format!("system temp directory is not accessible: {error}"))?;
    let codex_canonical = codex_home
        .canonicalize()
        .map_err(|error| format!("CODEX_HOME cannot be resolved: {error}"))?;
    let state_canonical = state_root
        .canonicalize()
        .map_err(|error| format!("CODEX_WF_HOME cannot be resolved: {error}"))?;
    if !codex_canonical.starts_with(&temp) || codex_canonical == temp {
        return Err("CODEX_HOME must be inside the system temp directory".into());
    }
    if !state_canonical.starts_with(&temp) || state_canonical == temp {
        return Err("CODEX_WF_HOME must be inside the system temp directory".into());
    }
    if codex_canonical.parent() != state_canonical.parent() || codex_canonical == state_canonical {
        return Err("CODEX_WF_HOME must be a sibling of CODEX_HOME".into());
    }
    if fs::read_dir(codex_home)
        .map_err(|error| error.to_string())?
        .next()
        .is_some()
    {
        return Err("disposable home must be empty".into());
    }
    let sentinel_meta = fs::symlink_metadata(state_root.join(SENTINEL))
        .map_err(|error| format!("sentinel is not accessible: {error}"))?;
    if !sentinel_meta.is_file() || wf_core::is_symlink_metadata(&sentinel_meta) {
        return Err("synthetic home sentinel must be a regular file".into());
    }
    Ok(codex_home.join("config.toml"))
}

fn reject_links(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if wf_core::is_symlink_metadata(&metadata) => {
                return Err(format!(
                    "links are not allowed in synthetic home paths: {}",
                    ancestor.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn config_toml(command: &str) -> String {
    let mut args = Array::new();
    args.push("mcp");
    let mut server = Table::new();
    server.insert("command", value(command));
    server.insert("args", value(args));
    let mut servers = Table::new();
    servers.set_implicit(true);
    servers.insert("codex-wf", Item::Table(server));
    let mut document = DocumentMut::new();
    document.insert("mcp_servers", Item::Table(servers));
    document.to_string()
}

fn create_config(path: &Path, contents: &[u8]) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Err("config.toml already exists; refusing to overwrite".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(path)
        .map_err(|error| format!("cannot create config.toml safely: {error}"))?;
    let result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(path);
        return Err(format!("cannot write config.toml: {error}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    type TestResult = Result<(), Box<dyn Error>>;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn synthetic_home() -> Result<(tempfile::TempDir, PathBuf, PathBuf), Box<dyn Error>> {
        let root = tempfile::tempdir()?;
        let codex_home = root.path().join("codex-home");
        let state_root = root.path().join("state");
        fs::create_dir(&codex_home)?;
        fs::create_dir(&state_root)?;
        fs::write(state_root.join(SENTINEL), b"synthetic")?;
        Ok((root, codex_home, state_root))
    }

    #[test]
    fn version_matches_production_minimum() {
        let parsed = parse_args(&args(&["--version"]));
        assert!(matches!(parsed, Ok(Command::Version)));
        assert_eq!(VERSION, "codex-cli 0.167.0\n");
    }

    #[test]
    fn rejects_unsupported_commands() {
        let cases: &[&[&str]] = &[
            &[],
            &["exec", "--json"],
            &["mcp"],
            &["mcp", "add", "other", "--", "codex-wf", "mcp"],
            &["mcp", "add", "codex-wf", "--", "codex-wf", "other"],
            &["mcp", "add", "codex-wf", "codex-wf", "mcp"],
            &["mcp", "add", "codex-wf", "--", "codex-wf", "mcp", "extra"],
            &["--version", "extra"],
        ];
        for values in cases {
            assert!(parse_args(&args(*values)).is_err(), "{values:?}");
        }
    }

    #[test]
    fn parses_exact_registration_command() -> TestResult {
        let parsed = parse_args(&args(&[
            "mcp",
            "add",
            "codex-wf",
            "--",
            "C:\\Tools\\codex wf\\codex-wf.exe",
            "mcp",
        ]));
        let executable = match parsed {
            Ok(Command::RegisterMcp { executable }) => executable,
            _ => return Err("expected exact registration command".into()),
        };
        assert_eq!(
            executable,
            PathBuf::from("C:\\Tools\\codex wf\\codex-wf.exe")
        );
        Ok(())
    }

    #[test]
    fn registers_untouched_synthetic_home_with_escaped_command() -> TestResult {
        let (_root, codex_home, state_root) = synthetic_home()?;
        let executable = PathBuf::from("C:\\Tools\\codex wf café\\codex-wf.exe");
        if let Err(error) = register_mcp_in(&codex_home, &state_root, &executable) {
            return Err(io::Error::other(error).into());
        }
        let text = fs::read_to_string(codex_home.join("config.toml"))?;
        let document = text.parse::<DocumentMut>()?;
        let server = document
            .get("mcp_servers")
            .and_then(|servers| servers.get("codex-wf"))
            .ok_or("missing codex-wf server")?;
        assert_eq!(
            server.get("command").and_then(Item::as_str),
            executable.to_str()
        );
        let server_args = server
            .get("args")
            .and_then(Item::as_array)
            .ok_or("missing args array")?;
        assert_eq!(server_args.len(), 1);
        assert_eq!(
            server_args.get(0).and_then(toml_edit::Value::as_str),
            Some("mcp")
        );
        #[cfg(unix)]
        {
            let metadata = fs::metadata(codex_home.join("config.toml"))?;
            let mode = std::os::unix::fs::PermissionsExt::mode(&metadata.permissions());
            assert_eq!(mode & 0o777, 0o600);
        }
        Ok(())
    }

    #[test]
    fn refuses_to_overwrite_or_touch_nonempty_home() -> TestResult {
        let (_root, codex_home, state_root) = synthetic_home()?;
        let config = codex_home.join("config.toml");
        fs::write(&config, b"original = true\n")?;
        let result = register_mcp_in(&codex_home, &state_root, Path::new("codex-wf"));
        assert!(result.is_err());
        assert_eq!(fs::read(&config)?, b"original = true\n");
        Ok(())
    }

    #[test]
    fn rejects_missing_directory_or_symlink_sentinel() -> TestResult {
        let root = tempfile::tempdir()?;
        let codex_home = root.path().join("codex-home");
        let state_root = root.path().join("state");
        fs::create_dir(&codex_home)?;
        fs::create_dir(&state_root)?;
        assert!(register_mcp_in(&codex_home, &state_root, Path::new("codex-wf")).is_err());
        assert!(!codex_home.join("config.toml").exists());

        fs::create_dir(state_root.join(SENTINEL))?;
        assert!(register_mcp_in(&codex_home, &state_root, Path::new("codex-wf")).is_err());
        assert!(!codex_home.join("config.toml").exists());
        Ok(())
    }

    #[test]
    fn rejects_state_directory_that_is_not_a_sibling() -> TestResult {
        let root = tempfile::tempdir()?;
        let codex_home = root.path().join("one").join("codex-home");
        let state_root = root.path().join("two").join("state");
        fs::create_dir_all(&codex_home)?;
        fs::create_dir_all(&state_root)?;
        fs::write(state_root.join(SENTINEL), b"synthetic")?;
        assert!(register_mcp_in(&codex_home, &state_root, Path::new("codex-wf")).is_err());
        assert!(!codex_home.join("config.toml").exists());
        Ok(())
    }

    #[test]
    fn rejects_relative_home_paths() {
        assert!(
            register_mcp_in(
                Path::new("relative-codex-home"),
                Path::new("relative-state"),
                Path::new("codex-wf")
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_synthetic_home() -> TestResult {
        let root = tempfile::tempdir()?;
        let real_home = root.path().join("real-home");
        let linked_home = root.path().join("linked-home");
        let state_root = root.path().join("state");
        fs::create_dir(&real_home)?;
        fs::create_dir(&state_root)?;
        fs::write(state_root.join(SENTINEL), b"synthetic")?;
        std::os::unix::fs::symlink(&real_home, &linked_home)?;
        assert!(register_mcp_in(&linked_home, &state_root, Path::new("codex-wf")).is_err());
        assert!(!real_home.join("config.toml").exists());
        Ok(())
    }
}
