//! Local Git observations without repository-configured subprocesses or index writes.
use git2::{
    DiffFormat, DiffOptions, DiffStatsFormat, ErrorCode, Repository, Status, StatusOptions,
};
use serde_json::{Value, json};
use std::path::Path;
use wf_engine::RepoRequest;

pub(super) struct ScopedGit {
    repo: Repository,
    prefix: String,
}

impl ScopedGit {
    pub(super) fn discover(cwd: &Path) -> Result<Self, git2::Error> {
        let cwd = wf_store::windows_display_path(cwd);
        let repo = Repository::discover(cwd.as_ref())?;
        let workdir = repo
            .workdir()
            .ok_or_else(|| git2::Error::from_str("bare Git repository"))?;
        let workdir = workdir
            .canonicalize()
            .map_err(|e| git2::Error::from_str(&e.to_string()))?;
        let prefix = cwd
            .as_ref()
            .canonicalize()
            .ok()
            .and_then(|cwd| cwd.strip_prefix(workdir).ok().map(Path::to_owned))
            .and_then(|path| path.to_str().map(|s| s.replace('\\', "/")))
            .ok_or_else(|| git2::Error::from_str("Git worktree does not contain cwd"))?;
        Ok(Self { repo, prefix })
    }

    pub(super) fn ignored(&self, path: &str) -> Result<bool, String> {
        let scoped = if self.prefix.is_empty() {
            path.into()
        } else {
            format!("{}/{path}", self.prefix)
        };
        self.repo
            .status_should_ignore(Path::new(&scoped))
            .map_err(|e| e.to_string())
    }

    fn status(&self) -> Result<Value, String> {
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .exclude_submodules(true);
        if !self.prefix.is_empty() {
            options.disable_pathspec_match(true).pathspec(&self.prefix);
        }
        let list = self
            .repo
            .statuses(Some(&mut options))
            .map_err(|e| e.to_string())?;
        let head = self.repo.head().ok();
        let branch = head
            .as_ref()
            .filter(|head| head.is_branch())
            .and_then(|head| head.shorthand().ok());
        let head = head
            .as_ref()
            .and_then(git2::Reference::target)
            .map(|oid| oid.to_string());
        let prefix = if self.prefix.is_empty() {
            String::new()
        } else {
            format!("{}/", self.prefix)
        };
        let mut files = Vec::new();
        for entry in &list {
            let path = std::str::from_utf8(entry.path_bytes())
                .map_err(|_| "Git status path is not valid UTF-8")?;
            let Some(path) = path.strip_prefix(&prefix) else {
                continue;
            };
            let status = entry.status();
            let untracked = status.contains(Status::WT_NEW);
            let staged = status.intersects(
                Status::INDEX_NEW
                    | Status::INDEX_MODIFIED
                    | Status::INDEX_DELETED
                    | Status::INDEX_RENAMED
                    | Status::INDEX_TYPECHANGE,
            );
            files.push((path.to_owned(), json!({"path":path,"status":status_code(status),"staged":staged,"untracked":untracked})));
            if files.len() > 4096 {
                return Err("Git status exceeds 4096 results".into());
            }
        }
        files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let files: Vec<_> = files.into_iter().map(|(_, value)| value).collect();
        Ok(json!({"branch":branch,"head":head,"dirty":!files.is_empty(),"files":files}))
    }

    fn diff_options(&self) -> DiffOptions {
        let mut options = DiffOptions::new();
        options.ignore_submodules(true).max_size(16 * 1024 * 1024);
        if !self.prefix.is_empty() {
            options.disable_pathspec_match(true).pathspec(&self.prefix);
        }
        options
    }

    fn diff(&self, target: Option<&str>, stat_only: bool, max: usize) -> Result<Value, String> {
        let mut options = self.diff_options();
        let diff = match target {
            Some(target) => {
                let tree = self
                    .repo
                    .revparse_single(revision(target)?)
                    .and_then(|r| r.peel_to_tree())
                    .map_err(|e| e.to_string())?;
                self.repo
                    .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options))
                    .map_err(|e| e.to_string())?
            }
            None => self
                .repo
                .diff_index_to_workdir(None, Some(&mut options))
                .map_err(|e| e.to_string())?,
        };
        let stat = diff
            .stats()
            .and_then(|counts| counts.to_buf(DiffStatsFormat::SHORT, 80))
            .map_err(|e| e.to_string())?;
        let stat = std::str::from_utf8(&stat).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        let mut truncated = false;
        if stat_only {
            append(&mut bytes, stat.as_bytes(), max, &mut truncated);
        } else {
            let printed = diff.print(DiffFormat::Patch, |_, _, line| {
                if matches!(line.origin(), '+' | '-' | ' ') {
                    append(
                        &mut bytes,
                        &[u8::try_from(u32::from(line.origin())).unwrap_or(b' ')],
                        max,
                        &mut truncated,
                    );
                }
                append(&mut bytes, line.content(), max, &mut truncated);
                !truncated
            });
            if !truncated {
                printed.map_err(|e| e.to_string())?;
            }
        }
        let empty = diff.deltas().len() == 0;
        let content = String::from_utf8_lossy(&bytes);
        Ok(
            json!({"target":target,"content":content,"stat":stat,"bytes":bytes.len(),"truncated":truncated,"empty":empty}),
        )
    }

    fn log(&self, range: Option<&str>, limit: usize) -> Result<Value, String> {
        let mut walk = self.repo.revwalk().map_err(|e| e.to_string())?;
        walk.set_sorting(git2::Sort::TIME | git2::Sort::TOPOLOGICAL)
            .map_err(|e| e.to_string())?;
        match range {
            Some(range) if range.contains("...") => {
                return Err("Git log accepts a reference or a two-dot revision range".into());
            }
            Some(range) if range.contains("..") => {
                walk.push_range(revision(range)?)
                    .map_err(|e| e.to_string())?;
            }
            Some(rev) => walk
                .push(
                    self.repo
                        .revparse_single(revision(rev)?)
                        .map_err(|e| e.to_string())?
                        .id(),
                )
                .map_err(|e| e.to_string())?,
            None => match walk.push_head() {
                Err(error)
                    if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) =>
                {
                    return Ok(json!([]));
                }
                result => result.map_err(|e| e.to_string())?,
            },
        }
        let mut result = Vec::new();
        for oid in walk.take(100_000) {
            if result.len() >= limit {
                break;
            }
            let oid = oid.map_err(|e| e.to_string())?;
            let commit = self.repo.find_commit(oid).map_err(|e| e.to_string())?;
            if !self.prefix.is_empty() && !self.touches_scope(&commit)? {
                continue;
            }
            let sha = oid.to_string();
            result.push(json!({"sha":sha,"shortSha":&sha[..12],"author":String::from_utf8_lossy(commit.author().name_bytes()),"date":commit.time().seconds(),"subject":String::from_utf8_lossy(commit.summary_bytes().unwrap_or_default())}));
        }
        Ok(json!(result))
    }

    fn touches_scope(&self, commit: &git2::Commit<'_>) -> Result<bool, String> {
        let tree = commit.tree().map_err(|e| e.to_string())?;
        let path = Path::new(&self.prefix);
        let current = tree.get_path(path).ok().map(|entry| entry.id());
        for parent in commit.parents() {
            let parent = parent.tree().map_err(|e| e.to_string())?;
            if parent.get_path(path).ok().map(|entry| entry.id()) != current {
                return Ok(true);
            }
        }
        Ok(commit.parent_count() == 0 && current.is_some())
    }
}

fn revision(rev: &str) -> Result<&str, String> {
    if rev.is_empty() || rev.len() > 512 || rev.starts_with('-') || rev.contains([':', '\0', '\\'])
    {
        return Err("invalid Git revision".into());
    }
    Ok(rev)
}

fn status_code(status: Status) -> String {
    if status.is_conflicted() {
        return "UU".into();
    }
    if status.contains(Status::WT_NEW) {
        return "??".into();
    }
    let code = |flags: [Status; 5]| {
        flags
            .into_iter()
            .zip(['A', 'M', 'D', 'R', 'T'])
            .find_map(|(flag, label)| status.contains(flag).then_some(label))
            .unwrap_or(' ')
    };
    [
        code([
            Status::INDEX_NEW,
            Status::INDEX_MODIFIED,
            Status::INDEX_DELETED,
            Status::INDEX_RENAMED,
            Status::INDEX_TYPECHANGE,
        ]),
        code([
            Status::WT_NEW,
            Status::WT_MODIFIED,
            Status::WT_DELETED,
            Status::WT_RENAMED,
            Status::WT_TYPECHANGE,
        ]),
    ]
    .iter()
    .collect()
}

fn append(out: &mut Vec<u8>, bytes: &[u8], max: usize, truncated: &mut bool) {
    let take = bytes.len().min(max - out.len());
    out.extend_from_slice(&bytes[..take]);
    *truncated |= take < bytes.len();
}

pub(super) fn read(cwd: &Path, request: RepoRequest) -> Result<Value, String> {
    let git = ScopedGit::discover(cwd).map_err(|e| e.to_string())?;
    match request {
        RepoRequest::GitStatus => git.status(),
        RepoRequest::GitDiff {
            target,
            stat_only,
            max_bytes,
        } => git.diff(target.as_deref(), stat_only, max_bytes),
        RepoRequest::GitLog { range, limit } => git.log(range.as_deref(), limit),
        _ => Err("invalid Git operation".into()),
    }
}
