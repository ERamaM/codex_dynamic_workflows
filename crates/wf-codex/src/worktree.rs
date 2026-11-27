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
            let _ = self.child.wait();
        }
    }
}

/// Execute Git without a shell, with a 20 second timeout and a 64 MiB output limit.
/// # Errors
/// Reports launch, repository, output-limit and timeout errors.
pub fn git_output(cwd: &Path, args: &[&OsStr]) -> Result<Vec<u8>, String> {
    git_output_at(cwd, None, args)
}

fn git_output_at(cwd: &Path, git_dir: Option<&Path>, args: &[&OsStr]) -> Result<Vec<u8>, String> {
    let mut out = tempfile::tempfile().map_err(|e| e.to_string())?;
    let mut err = tempfile::tempfile().map_err(|e| e.to_string())?;
    // Checkout hooks run on the host before AgentBackend's sandbox. Use a private
    // empty directory, not an empty hooksPath (which can resolve to the worktree).
    let hooks = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut hooks_config = OsString::from("core.hooksPath=");
    hooks_config.push(hooks.path());
    let mut cmd = Command::new("git");
    cmd.current_dir(git_path(cwd).as_ref());
    if let Some(git_dir) = git_dir {
        cmd.arg("--git-dir")
            .arg(git_path(git_dir).as_ref())
            .arg("--work-tree")
            .arg(git_path(cwd).as_ref());
    }
    cmd.arg("-c")
        .arg(hooks_config)
        .args(["-c", "core.fsmonitor=false", "-c", "gc.auto=0"])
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
        if exceeds_output_bound(&out, &err)? {
            return Err("Git output exceeded 64 MiB limit".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // try_wait has reaped the process. Do not send a signal to a reusable process-group id.
    child.active = false;
    if exceeds_output_bound(&out, &err)? {
        return Err("Git output exceeded 64 MiB limit".into());
    }
    out.rewind().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    out.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if !status.success() {
        err.rewind().map_err(|e| e.to_string())?;
        let mut tail = Vec::new();
        err.take(64 * 1024)
            .read_to_end(&mut tail)
            .map_err(|e| e.to_string())?;
        return Err(format!(
            "Git command failed ({status}): {}",
            String::from_utf8_lossy(&tail)
        ));
    }
    Ok(bytes)
}

fn exceeds_output_bound(out: &fs::File, err: &fs::File) -> Result<bool, String> {
    for file in [out, err] {
        if file.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 {
            return Ok(true);
        }
    }
    Ok(false)
}
#[cfg(windows)]
fn git_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::path::{Component, Prefix};

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return std::borrow::Cow::Borrowed(path);
    };
    // Git for Windows does not accept the verbatim prefixes returned by canonicalize.
    let mut normal = match prefix.kind() {
        Prefix::VerbatimDisk(letter) => PathBuf::from(format!("{}:\\", char::from(letter))),
        Prefix::VerbatimUNC(server, share) => {
            let mut normal = OsString::from(r"\\");
            normal.push(server);
            normal.push("\\");
            normal.push(share);
            normal.push("\\");
            PathBuf::from(normal)
        }
        _ => return std::borrow::Cow::Borrowed(path),
    };
    if components.next() != Some(Component::RootDir) {
        return std::borrow::Cow::Borrowed(path);
    }
    normal.push(components.as_path());
    std::borrow::Cow::Owned(normal)
}

#[cfg(not(windows))]
fn git_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    std::borrow::Cow::Borrowed(path)
}

fn git(cwd: &Path, git_dir: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, String> {
    git_output_at(
        cwd,
        git_dir,
        &args.iter().map(OsStr::new).collect::<Vec<_>>(),
    )
}
fn head(path: &Path, git_dir: Option<&Path>) -> Result<String, String> {
    String::from_utf8(git(path, git_dir, &["rev-parse", "HEAD"])?)
        .map(|s| s.trim().into())
        .map_err(|e| e.to_string())
}
fn snapshot(path: &Path, metadata: &LinkedMetadata) -> Result<Option<String>, String> {
    let mut hash = Sha256::new();
    let git_dir = Some(metadata.git_dir.as_path());
    hash.update(head(path, git_dir)?.as_bytes());
    hash.update(git(
        path,
        git_dir,
        &["diff", "--no-ext-diff", "--no-textconv", "--binary", "HEAD"],
    )?);
    hash.update(git(
        path,
        git_dir,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "--cached",
        ],
    )?);
    // Ignored outputs may be valuable deliverables too; include their content in reuse.
    let untracked = git(path, git_dir, &["ls-files", "--others", "-z"])?;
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
        } else if metadata.is_dir() {
            // Git reports an untracked nested repository as one directory entry.
            // Preserve it without claiming a verified snapshot of its contents.
            return Ok(None);
        } else {
            return Err("unsupported untracked file type in worktree".into());
        }
    }
    Ok(Some(format!(
        "gitfile-v1:{}:{}",
        metadata.identity,
        hex_digest(hash)
    )))
}

fn hex_digest(hash: Sha256) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in hash.finalize() {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    encoded
}

#[derive(Debug, PartialEq, Eq)]
struct LinkedMetadata {
    git_dir: PathBuf,
    identity: String,
}

impl LinkedMetadata {
    fn read(worktree: &Path) -> Result<Self, String> {
        let gitfile = worktree.join(".git");
        let metadata = fs::symlink_metadata(&gitfile).map_err(|error| error.to_string())?;
        let regular = metadata.is_file() && !metadata.file_type().is_symlink();
        #[cfg(windows)]
        let regular = {
            use std::os::windows::fs::MetadataExt;
            regular && metadata.file_attributes() & 0x400 == 0
        };
        if !regular || metadata.len() > 64 * 1024 {
            return Err("expected a regular linked Git metadata file".into());
        }
        let mut bytes = Vec::new();
        fs::File::open(&gitfile)
            .map_err(|error| error.to_string())?
            .take(64 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > 64 * 1024 {
            return Err("linked Git metadata file exceeds 64 KiB".into());
        }
        let name = std::str::from_utf8(&bytes)
            .map_err(|error| error.to_string())?
            .strip_prefix("gitdir: ")
            .map(|value| value.trim_end_matches(['\r', '\n']))
            .filter(|value| !value.is_empty() && !value.contains(['\r', '\n', '\0']))
            .ok_or("invalid linked Git metadata file")?;
        let git_dir = worktree
            .join(name)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let mut hash = Sha256::new();
        hash.update(&bytes);
        hash.update(git_dir.as_os_str().as_encoded_bytes());
        Ok(Self {
            git_dir,
            identity: hex_digest(hash),
        })
    }
}

fn checked_out_branch(repo: &Path, branch: &str) -> Result<Option<PathBuf>, String> {
    let listing = git(repo, None, &["worktree", "list", "--porcelain", "-z"])?;
    let reference = format!("branch refs/heads/{branch}");
    let mut path = None;
    for field in listing.split(|byte| *byte == 0) {
        if let Some(name) = field.strip_prefix(b"worktree ") {
            path = Some(name);
        } else if field.is_empty() {
            path = None;
        } else if field == reference.as_bytes() {
            let path = path.ok_or("worktree listing has no path for the branch")?;
            let path = std::str::from_utf8(path).map_err(|e| e.to_string())?;
            return Ok(Some(PathBuf::from(path)));
        }
    }
    Ok(None)
}

fn archive_branch(path: &Path, metadata: &LinkedMetadata, branch: &str) -> Result<String, String> {
    let archived = format!("{branch}-attempt-{}", uuid::Uuid::new_v4().simple());
    git(
        path,
        Some(&metadata.git_dir),
        &["branch", "-m", "--", branch, &archived],
    )?;
    Ok(archived)
}

#[derive(Debug)]
pub struct Worktree {
    repo: PathBuf,
    path: PathBuf,
    original_head: String,
    branch: String,
    metadata: LinkedMetadata,
    finished: bool,
}
impl Worktree {
    /// # Errors
    /// Reports a missing Git repository or unsuccessful worktree creation.
    pub fn create(repo: &Path, path: &Path) -> Result<Self, String> {
        Self::create_named(
            repo,
            path,
            &format!("codex-wf/standalone/{}", uuid::Uuid::new_v4().simple()),
        )
    }

    /// # Errors
    /// Rejects an invalid or occupied workflow branch and reports Git errors.
    pub fn create_named(repo: &Path, path: &Path, branch: &str) -> Result<Self, String> {
        if !branch.starts_with("codex-wf/")
            || branch.len() > 256
            || branch
                .bytes()
                .any(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'/')))
        {
            return Err("invalid named workflow branch".into());
        }
        let original_head = head(repo, None)
            .map_err(|e| format!("worktree requires a Git repository with a commit: {e}"))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        git_output(
            repo,
            &[
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("-b"),
                OsStr::new(branch),
                OsStr::new("--"),
                git_path(path).as_os_str(),
                OsStr::new(&original_head),
            ],
        )?;
        let metadata = LinkedMetadata::read(path).map_err(|error| {
            format!(
                "worktree preserved at {} after metadata error: {error}",
                path.display()
            )
        })?;
        Ok(Self {
            repo: repo.into(),
            path: path.into(),
            original_head,
            branch: branch.into(),
            metadata,
            finished: false,
        })
    }
    pub(crate) fn create_attempt(repo: &Path, path: &Path, branch: &str) -> Result<Self, String> {
        // A backend success can still fail scheduler schema validation. Preserve
        // its tree under an attempt branch before reusing the same logical ID.
        if let Some(previous) = checked_out_branch(repo, branch)? {
            let parent = path.parent().ok_or("worktree parent missing")?;
            let parent = parent.canonicalize().map_err(|e| e.to_string())?;
            let previous = previous.canonicalize().map_err(|e| e.to_string())?;
            if previous.parent() != Some(parent.as_path()) {
                return Err(
                    "workflow branch is occupied outside its run worktree directory".into(),
                );
            }
            let metadata = LinkedMetadata::read(&previous)?;
            archive_branch(&previous, &metadata, branch)?;
        }
        Self::create_named(repo, path, branch)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn finish_inner(&mut self, successful: bool) -> Result<WorktreeInfo, String> {
        if !LinkedMetadata::read(&self.path).is_ok_and(|current| current == self.metadata) {
            return Err("linked Git metadata changed after worktree creation".into());
        }
        let git_dir = Some(self.metadata.git_dir.as_path());
        let changed = head(&self.path, git_dir)? != self.original_head
            || !git(
                &self.path,
                git_dir,
                &[
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=all",
                    "--ignored",
                ],
            )?
            .is_empty();
        if changed && !successful {
            self.branch = archive_branch(&self.path, &self.metadata, &self.branch)?;
        }
        let info = WorktreeInfo {
            base_commit: Some(self.original_head.clone()),
            path: self.path.clone(),
            branch: self.branch.clone(),
            changed,
            snapshot: if changed {
                snapshot(&self.path, &self.metadata)?
            } else {
                Some(format!("removed-clean-v1:{}", self.original_head))
            },
        };
        if !changed {
            git_output(
                &self.repo,
                &[
                    OsStr::new("worktree"),
                    OsStr::new("remove"),
                    OsStr::new("--"),
                    git_path(&self.path).as_os_str(),
                ],
            )?;
            git(
                &self.repo,
                None,
                &[
                    "update-ref",
                    "-d",
                    &format!("refs/heads/{}", self.branch),
                    &self.original_head,
                ],
            )?;
        }
        self.finished = true;
        Ok(info)
    }
    /// Clean, removed worktrees can be reused when the current repository still has their base HEAD.
    #[must_use]
    pub fn unchanged_in(info: &WorktreeInfo, repo: &Path) -> bool {
        if !info.changed
            && let Some(expected) = info
                .snapshot
                .as_deref()
                .and_then(|value| value.strip_prefix("removed-clean-v1:"))
        {
            return fs::symlink_metadata(&info.path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                && head(repo, None).is_ok_and(|actual| actual == expected);
        }
        Self::unchanged(info)
    }
    /// # Errors
    /// Preserves the tree on inspection or cleanup failure and reports the reason.
    pub fn finish(self) -> Result<WorktreeInfo, String> {
        self.finish_attempt(true)
    }

    pub(crate) fn finish_attempt(mut self, successful: bool) -> Result<WorktreeInfo, String> {
        let result = self.finish_inner(successful).map_err(|error| {
            if self.path.exists() {
                format!(
                    "worktree preserved at {} after inspection/cleanup error: {error}",
                    self.path.display()
                )
            } else {
                format!(
                    "worktree cleanup incomplete for branch {}: {error}",
                    self.branch
                )
            }
        });
        self.finished = true;
        result
    }
    #[must_use]
    pub fn unchanged(info: &WorktreeInfo) -> bool {
        let Some(expected) = &info.snapshot else {
            return false;
        };
        let Some((identity, _)) = expected
            .strip_prefix("gitfile-v1:")
            .and_then(|value| value.split_once(':'))
        else {
            return false;
        };
        LinkedMetadata::read(&info.path).is_ok_and(|metadata| {
            metadata.identity == identity
                && snapshot(&info.path, &metadata)
                    .is_ok_and(|actual| actual.as_ref() == Some(expected))
        })
    }
}
impl Drop for Worktree {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.finish_inner(false);
        }
    }
}
