use crate::{archive, inspect};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
mod environment;
pub use environment::verify as verify_path;
#[derive(Debug, clap::Args)]
pub struct SmokeOptions {
    #[arg(long)]
    pub package: PathBuf,
    /// A fresh, private evidence directory. Never an existing home.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Authentication is copied only into the private temporary `CODEX_HOME`.
    #[arg(long)]
    pub auth_file: Option<PathBuf>,
    #[arg(long)]
    pub codex: PathBuf,
    #[arg(long)]
    pub model: Option<String>,
}
#[derive(Debug)]
struct Smoke {
    root: PathBuf,
    env: BTreeMap<OsString, OsString>,
    auth: PathBuf,
}
impl Drop for Smoke {
    fn drop(&mut self) {
        if self.auth.exists() {
            let _ = fs::remove_file(&self.auth);
        }
    }
}
impl Smoke {
    fn command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .envs(&self.env)
            .current_dir(&self.root)
            .stdin(Stdio::null());
        cmd
    }
    fn run(&self, mut command: Command, label: &str) -> Result<String, String> {
        let stdout = self.root.join(format!("{label}.stdout"));
        let stderr = self.root.join(format!("{label}.stderr"));
        command
            .stdout(fs::File::create(&stdout).map_err(|e| e.to_string())?)
            .stderr(fs::File::create(&stderr).map_err(|e| e.to_string())?);
        let mut child = command.spawn().map_err(|e| format!("{label}: {e}"))?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                if !status.success() {
                    return Err(format!("{label}: {status}; see private stderr"));
                }
                return fs::read_to_string(stdout).map_err(|e| e.to_string());
            }
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label}: 60 second command timeout"));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    fn cli(&self, binary: &Path, args: &[&std::ffi::OsStr], label: &str) -> Result<String, String> {
        let mut cmd = self.command(binary);
        cmd.args(args);
        self.run(cmd, label)
    }
    fn workflow(
        &self,
        binary: &Path,
        source: &str,
        label: &str,
        expected: &Value,
    ) -> Result<Value, String> {
        let script = self.root.join(format!("{label}.js"));
        fs::write(&script, source).map_err(|e| e.to_string())?;
        let id = self.cli(
            binary,
            &[
                "run".as_ref(),
                script.as_os_str(),
                "--cwd".as_ref(),
                self.root.as_os_str(),
                "--yes".as_ref(),
            ],
            label,
        )?;
        let id = id.trim();
        if !id.starts_with("run-") || id.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '-')) {
            return Err("invalid workflow id".into());
        }
        let result = self.root.join("state/runs").join(id).join("result.json");
        let start = Instant::now();
        let lock = result.with_file_name("runner.lock");
        let state_path = result.with_file_name("state.json");
        let mut runner_seen = false;
        loop {
            let active = runner_holds_lock(&lock)?;
            runner_seen |= active;
            let state: Value = read_state(&state_path)?;
            let status = state["status"].as_str().unwrap_or("unknown");
            if !active
                && result.is_file()
                && matches!(status, "completed" | "failed" | "stopped" | "interrupted")
            {
                break;
            }
            if !active && (runner_seen || matches!(status, "failed" | "stopped" | "interrupted")) {
                return Err(format!(
                    "{label}: runner exited in state {status} without a terminal result; see private stderr"
                ));
            }
            if !active && status == "prepared" && startup_exited(&state_path)? {
                return Err(format!(
                    "{label}: runner exited before acquiring its lock; see runner.log"
                ));
            }
            if start.elapsed() > Duration::from_secs(180) {
                let _ = self.cli(binary, &["stop".as_ref(), id.as_ref()], "timeout-stop");
                return Err(format!("{label}: workflow exceeded 180 seconds"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let value: Value = serde_json::from_slice(&fs::read(&result).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        fs::write(
            self.root.join(format!("{label}-result.json")),
            serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let failures = failure_summaries(
            &fs::read_to_string(result.with_file_name("events.jsonl"))
                .map_err(|e| e.to_string())?,
        )?;
        fs::write(
            self.root.join(format!("{label}-failures.json")),
            serde_json::to_vec_pretty(&failures).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        if value["status"]["type"] != "completed" || &value["result"] != expected {
            return Err(format!(
                "{label}: workflow failed or result differs: {failures:?}; see private result"
            ));
        }
        Ok(json!({"id":id,"status":"passed"}))
    }
}
fn runner_holds_lock(path: &Path) -> Result<bool, String> {
    let lock = match fs::File::open(path) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
    };
    match lock.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(error)) => Err(error.to_string()),
    }
}

fn read_state(path: &Path) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match fs::read(path) {
            Ok(bytes) => return serde_json::from_slice(&bytes).map_err(|error| error.to_string()),
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(5 | 32))
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn startup_exited(state_path: &Path) -> Result<bool, String> {
    let startup = state_path.with_file_name("starting.json");
    let marker = match read_state(&startup) {
        Ok(marker) => marker,
        Err(error) if !startup.exists() => {
            // The launcher can discard the marker between reading state and this probe.
            // Check again before concluding a prepared run has no child.
            let _ = error;
            return Ok(read_state(state_path)?["status"] == "prepared" && !startup.exists());
        }
        Err(error) => return Err(error),
    };
    let pid = marker["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0);
    match pid {
        Some(pid) => environment::process_alive(pid).map(|alive| !alive),
        None => Ok(false),
    }
}

fn record(results: &mut BTreeMap<String, Value>, name: &str, result: Result<Value, String>) {
    results.insert(
        name.into(),
        match result {
            Ok(value) => value,
            Err(error) => json!({"error":error}),
        },
    );
}
/// # Errors
/// Refuses unverified archives and reports actual clean-machine/model failures.
pub fn run(workspace: &Path, options: &SmokeOptions) -> Result<PathBuf, String> {
    let package = archive::read_archive(&options.package)?;
    let smoke = Smoke::new(workspace, options)?;
    let root = smoke.root.clone();
    let extracted = extract(&root, &package)?;
    let relative = if cfg!(windows) {
        "bin/windows-x86_64/codex-wf.exe"
    } else {
        "bin/linux-x86_64/codex-wf"
    };
    let source = extracted.join(relative);
    let installed = root.join("state/bin").join(if cfg!(windows) {
        "codex-wf.exe"
    } else {
        "codex-wf"
    });
    let mut results = BTreeMap::new();
    record(
        &mut results,
        "path",
        environment::verify(&smoke.env)
            .map(|()| json!({"status":"passed","developmentTools":false})),
    );
    let static_result = if cfg!(windows) {
        inspect::windows(&source).map(|imports| json!({"status":"passed","imports":imports}))
    } else {
        inspect::linux(&source).map(|ldd| json!({"status":"passed","ldd":ldd}))
    };
    record(&mut results, "static", static_result);
    record(
        &mut results,
        "install",
        smoke.install(&extracted, &source, &installed),
    );
    record(
        &mut results,
        "doctor",
        smoke
            .cli(&installed, &["doctor".as_ref()], "doctor")
            .map(|_| json!({"status":"passed"})),
    );
    record(&mut results,"quickjs",smoke.workflow(&installed,"export const meta={name:'smoke-zero',description:'Packaged runtime'}; return {answer:42};","quickjs",&json!({"answer":42})));
    record(&mut results, "agent", smoke.model(&installed, options));
    record(
        &mut results,
        "uninstall",
        smoke.uninstall(&installed, &source),
    );
    drop(smoke);
    let auth_removed = !root.join("codex-home/auth.json").exists();
    let passed = auth_removed && results.values().all(|v| v.get("error").is_none());
    let report = root.join("report.json");
    fs::write(&report,serde_json::to_vec_pretty(&json!({"passed":passed,"platform":std::env::consts::OS,"packageSha256":archive::digest(&fs::read(&options.package).map_err(|e|e.to_string())?),"sourceCommit":package.commit,"version":package.version,"temporaryAuthRemoved":auth_removed,"checks":results})).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    println!("Smoke evidence: {}", report.display());
    if passed {
        Ok(report)
    } else {
        Err(format!("smoke failed; inspect {}", report.display()))
    }
}

impl Smoke {
    fn install(&self, extracted: &Path, source: &Path, installed: &Path) -> Result<Value, String> {
        let install = if cfg!(windows) {
            let shell = environment::system_shell()?;
            let mut command = self.command(&shell);
            command
                .current_dir(extracted)
                .args(["/d", "/c", "install.cmd"]);
            self.run(command, "install")
        } else {
            let mut command = self.command(Path::new("/bin/sh"));
            command.arg(extracted.join("install.sh"));
            self.run(command, "install")
        };
        install.and_then(|_| {
            let bytes = fs::read(installed).map_err(|e| e.to_string())?;
            if archive::digest(&bytes)
                != archive::digest(&fs::read(source).map_err(|e| e.to_string())?)
            {
                return Err("installed binary checksum mismatch".into());
            }
            Ok(json!({"status":"passed"}))
        })
    }
    fn model(&self, installed: &Path, options: &SmokeOptions) -> Result<Value, String> {
        if std::env::var("CODEX_WF_E2E").as_deref() != Ok("1") {
            return Err("real-agent gate requires explicit CODEX_WF_E2E=1".into());
        }
        let auth = options
            .auth_file
            .as_ref()
            .ok_or("real-agent gate requires --auth-file (read only source)")?;
        fs::copy(auth, &self.auth).map_err(|e| format!("temporary auth copy: {e}"))?;
        let model = options
            .model
            .as_ref()
            .map_or_else(String::new, |m| format!(",model:{}", json!(m)));
        let script = format!(
            "export const meta={{name:'smoke-one',description:'One authorized read-only packaged agent',sandbox:'read-only'}}; return await agent('Return exactly JSON {{\"ok\":true}}. No tools, files or commands.',{{schema:{{type:'object',properties:{{ok:{{const:true}}}},required:['ok'],additionalProperties:false}},effort:'low'{model}}});"
        );
        self.workflow(installed, &script, "agent", &json!({"ok":true}))
    }
    fn uninstall(&self, installed: &Path, source: &Path) -> Result<Value, String> {
        self.cli(
            installed,
            &["uninstall".as_ref(), "--purge".as_ref()],
            "uninstall",
        )
        .and_then(|_| {
            let start = Instant::now();
            while installed.exists() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(50));
            }
            if installed.exists() || self.root.join("codex-home/config.toml").exists() {
                return Err("owned binary or MCP config remains after uninstall".into());
            }
            if !source.is_file() {
                return Err("uninstall removed the extracted package".into());
            }
            let runs = self.root.join("state/runs");
            if runs.is_dir()
                && fs::read_dir(runs)
                    .map_err(|e| e.to_string())?
                    .next()
                    .is_some()
            {
                return Err("purge left normal smoke runs".into());
            }
            Ok(json!({"status":"passed","sourcePreserved":true}))
        })
    }
}

impl Smoke {
    fn new(workspace: &Path, options: &SmokeOptions) -> Result<Self, String> {
        let codex = options
            .codex
            .canonicalize()
            .map_err(|e| format!("native Codex required: {e}"))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        let root = options.root.clone().unwrap_or_else(|| {
            workspace
                .join(".test-homes")
                .join(format!("m7-smoke-{stamp}"))
        });
        if let Some(parent) = root.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::create_dir(&root).map_err(|e| format!("smoke requires a fresh evidence root: {e}"))?;
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let root = PathBuf::from(
            root.to_str()
                .ok_or("smoke root must be Unicode")?
                .strip_prefix(r"\\?\")
                .unwrap_or(root.to_str().ok_or("smoke root must be Unicode")?),
        );
        environment::private(&root)?;
        let env = environment::isolated(&root, &codex)?;
        Ok(Self {
            auth: root.join("codex-home/auth.json"),
            root: root.clone(),
            env,
        })
    }
}
fn extract(root: &Path, package: &archive::VerifiedPackage) -> Result<PathBuf, String> {
    let extracted = root
        .join("package with spaces")
        .join(format!("codex-wf-{}", package.version));
    for (name, bytes) in &package.files {
        let path = extracted.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&path, bytes).map_err(|e| e.to_string())?;
    }
    Ok(extracted)
}

/// Return only normalized terminal failure fields, never streamed reasoning.
/// # Errors
/// Rejects invalid event records rather than hiding a corrupt diagnostic log.
pub fn failure_summaries(events: &str) -> Result<Vec<Value>, String> {
    let mut failures = Vec::new();
    for line in events.lines() {
        let value: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if value["type"] == "agent_finished" && value["outcome"]["type"] == "failed" {
            failures.push(json!({"id":value["id"],"reason":value["outcome"]["reason"],"retryable":value["outcome"]["retryable"]}));
        }
    }
    Ok(failures)
}

#[cfg(test)]
mod runner_probe_tests {
    use super::*;

    #[test]
    fn smoke_lock_probe_uses_shared_lock_and_fails_fast_on_pre_lock_crash()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("runner.lock");
        let holder = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        holder.try_lock_shared()?;
        assert!(!runner_holds_lock(&path)?);
        holder.unlock()?;
        holder.try_lock()?;
        assert!(runner_holds_lock(&path)?);
        let state = root.path().join("state.json");
        fs::write(&state, br#"{"status":"prepared"}"#)?;
        let marker = state.with_file_name("starting.json");
        fs::write(
            &marker,
            serde_json::to_vec(&json!({"pid":std::process::id()}))?,
        )?;
        assert!(!startup_exited(&state)?);
        let work = if cfg!(windows) {
            Command::new(environment::system_shell()?)
                .args(["/d", "/c", "exit", "0"])
                .spawn()
        } else {
            Command::new("true").spawn()
        };
        let mut child = work?;
        let pid = child.id();
        child.wait()?;
        fs::write(marker, serde_json::to_vec(&json!({"pid":pid}))?)?;
        assert!(startup_exited(&state)?);
        Ok(())
    }
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used)] // Native shell fixture only; no Codex, auth, or models.
mod shell_tests {
    #[test]
    fn cmd_wrapper_runs_with_isolated_environment_and_file_streams() {
        let root = tempfile::Builder::new()
            .prefix("wf smoke ")
            .tempdir()
            .unwrap();
        super::environment::private(root.path()).unwrap();
        let env =
            super::environment::isolated(root.path(), &std::env::current_exe().unwrap()).unwrap();
        let cwd = root.path().join("package with spaces");
        std::fs::create_dir(&cwd).unwrap();
        std::fs::write(
            cwd.join("install.cmd"),
            b"@echo off\r\necho SMOKE_CMD_READY\r\n",
        )
        .unwrap();
        let smoke = super::Smoke {
            root: root.path().into(),
            auth: root.path().join("no-auth"),
            env,
        };
        let mut command = smoke.command(&super::environment::system_shell().unwrap());
        command.current_dir(&cwd).args(["/d", "/c", "install.cmd"]);
        let result = smoke.run(command, "wrapper");
        assert!(
            result.is_ok(),
            "{:?}; stderr={}",
            result,
            std::fs::read_to_string(root.path().join("wrapper.stderr")).unwrap()
        );
        assert!(result.unwrap().contains("SMOKE_CMD_READY"));
    }
}
