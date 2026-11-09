use process_wrap::std::{ChildWrapper, CommandWrap};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wf_core::WorktreeInfo;

#[derive(Debug)]
struct GitChild {
    child: Box<dyn ChildWrapper>,
    active: bool,
}
impl Drop for GitChild {
    fn drop(&mut self) {
        if self.active {
            let _ = self.child.start_kill();
        }
    }
}

/// Execute Git without a shell, with a 20 second timeout and a 64 MiB output limit.
/// # Errors
/// Reports launch, repository, output-limit and timeout errors.
pub fn git_output(cwd: &Path, args: &[&OsStr]) -> Result<Vec<u8>, String> {
    let mut out = tempfile::tempfile().map_err(|e| e.to_string())?;
    let mut err = tempfile::tempfile().map_err(|e| e.to_string())?;
    // Checkout hooks run on the host before AgentBackend's sandbox. Use a private
    // empty directory, not an empty hooksPath (which can resolve to the worktree).
    let hooks = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut hooks_config = OsString::from("core.hooksPath=");
    hooks_config.push(hooks.path());
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .arg("-c")
        .arg(hooks_config)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(out.try_clone().map_err(|e| e.to_string())?)
        .stderr(err.try_clone().map_err(|e| e.to_string())?);
    let mut cmd = CommandWrap::from(cmd);
    #[cfg(windows)]
    {
        cmd.wrap(process_wrap::std::CreationFlags(
            windows::Win32::System::Threading::CREATE_NO_WINDOW,
        ));
        cmd.wrap(process_wrap::std::JobObject);
    }
    #[cfg(unix)]
    cmd.wrap(process_wrap::std::ProcessGroup::leader());
    let mut child = GitChild {
        child: cmd.spawn().map_err(|e| format!("cannot launch Git: {e}"))?,
        active: true,
    };
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if started.elapsed() > Duration::from_secs(20) {
            return Err("Git command exceeded 20 second limit".into());
        }
        if out.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 {
            return Err("Git output exceeded 64 MiB limit".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // try_wait has reaped the process. Do not send a signal to a reusable process-group id.
    child.active = false;
    if out.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 {
        return Err("Git output exceeded 64 MiB limit".into());
    }
    out.rewind().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    out.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if !status.success() {
        err.rewind().map_err(|e| e.to_string())?;
        let mut tail = String::new();
        err.take(64 * 1024)
            .read_to_string(&mut tail)
            .map_err(|e| e.to_string())?;
        return Err(format!("Git command failed ({status}): {tail}"));
    }
    Ok(bytes)
}
fn git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    git_output(cwd, &args.iter().map(OsStr::new).collect::<Vec<_>>())
}
fn head(path: &Path) -> Result<String, String> {
    String::from_utf8(git(path, &["rev-parse", "HEAD"])?)
        .map(|s| s.trim().into())
        .map_err(|e| e.to_string())
}
fn snapshot(path: &Path) -> Result<String, String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hash = Sha256::new();
    hash.update(head(path)?.as_bytes());
    hash.update(git(
        path,
        &["diff", "--no-ext-diff", "--no-textconv", "--binary", "HEAD"],
    )?);
    hash.update(git(
        path,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "--cached",
        ],
    )?);
    // Ignored outputs may be valuable deliverables too; include their content in reuse.
    let untracked = git(path, &["ls-files", "--others", "-z"])?;
    for name in untracked.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        hash.update(name.len().to_le_bytes());
        hash.update(name);
        // Invalid UTF-8 filenames are conservatively non-reusable, never silently renamed.
        let name = std::str::from_utf8(name).map_err(|e| e.to_string())?;
        let file = path.join(name);
        let metadata = fs::symlink_metadata(&file).map_err(|e| e.to_string())?;
        if metadata.file_type().is_symlink() {
            hash.update(
                fs::read_link(&file)
                    .map_err(|e| e.to_string())?
                    .as_os_str()
                    .as_encoded_bytes(),
            );
        } else if metadata.is_file() {
            hash.update(metadata.len().to_le_bytes());
            let mut file = fs::File::open(file).map_err(|e| e.to_string())?;
            let mut buffer = [0; 8192];
            loop {
                let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
        } else {
            return Err("unsupported untracked file type in worktree".into());
        }
    }
    let mut encoded = String::with_capacity(64);
    for byte in hash.finalize() {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    Ok(encoded)
}

#[derive(Debug)]
pub struct Worktree {
    repo: PathBuf,
    path: PathBuf,
    original_head: String,
    finished: bool,
}
impl Worktree {
    /// # Errors
    /// Reports a missing Git repository or unsuccessful worktree creation.
    pub fn create(repo: &Path, path: &Path) -> Result<Self, String> {
        let original_head = head(repo)
            .map_err(|e| format!("worktree requires a Git repository with a commit: {e}"))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        git_output(
            repo,
            &[
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("--detach"),
                path.as_os_str(),
                OsStr::new("HEAD"),
            ],
        )?;
        Ok(Self {
            repo: repo.into(),
            path: path.into(),
            original_head,
            finished: false,
        })
    }
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn finish_inner(&mut self) -> Result<WorktreeInfo, String> {
        let changed = head(&self.path)? != self.original_head
            || !git(
                &self.path,
                &[
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=all",
                    "--ignored",
                ],
            )?
            .is_empty();
        let info = WorktreeInfo {
            path: self.path.clone(),
            branch: "(detached)".into(),
            changed,
            snapshot: Some(snapshot(&self.path)?),
        };
        if !changed {
            git_output(
                &self.repo,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("remove"),
                    self.path.as_os_str(),
                ],
            )?;
        }
        self.finished = true;
        Ok(info)
    }
    /// # Errors
    /// Preserves the tree on inspection or cleanup failure and reports the reason.
    pub fn finish(mut self) -> Result<WorktreeInfo, String> {
        let result = self.finish_inner().map_err(|error| {
            format!(
                "worktree preserved at {} after inspection/cleanup error: {error}",
                self.path.display()
            )
        });
        self.finished = true;
        result
    }
    #[must_use]
    pub fn unchanged(info: &WorktreeInfo) -> bool {
        info.snapshot
            .as_ref()
            .is_some_and(|expected| snapshot(&info.path).is_ok_and(|actual| actual == *expected))
    }
}
impl Drop for Worktree {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.finish_inner();
        }
    }
}
