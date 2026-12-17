//! Local Git observations without repository-configured subprocesses or index writes.
use git2::{
    Diff, DiffFormat, DiffOptions, DiffStatsFormat, ErrorCode, Repository, Status, StatusOptions,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};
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
        Ok(
            json!({"branch":branch,"head":head,"dirty":!files.is_empty(),"files":files,"prefix":self.prefix}),
        )
    }

    fn diff_options(&self) -> DiffOptions {
        let mut options = DiffOptions::new();
        options.ignore_submodules(true).max_size(16 * 1024 * 1024);
        if !self.prefix.is_empty() {
            options.disable_pathspec_match(true).pathspec(&self.prefix);
        }
        options
    }

    fn fingerprint(&self) -> Result<String, String> {
        use sha2::{Digest, Sha256};
        let commit = self
            .repo
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|e| e.to_string())?;
        let head = commit.tree().map_err(|e| e.to_string())?;
        let head_id = commit.id();
        let mut options = self.diff_options();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true)
            .show_binary(true);
        let diff = self
            .repo
            .diff_tree_to_workdir_with_index(Some(&head), Some(&mut options))
            .map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        hash.update(head_id.as_bytes());
        diff.print(DiffFormat::Patch, |_, _, line| {
            hash.update(u32::from(line.origin()).to_le_bytes());
            hash.update(line.content());
            true
        })
        .map_err(|e| e.to_string())?;
        let encoded = hash.finalize().iter().fold(String::new(), |mut out, byte| {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
            out
        });
        Ok(encoded)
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
        Ok(describe_diff(&diff, stat_only, max)?.into_json(target))
    }

    fn review_diff(
        &self,
        target: Option<&str>,
        stat_only: bool,
        max: usize,
    ) -> Result<Value, String> {
        let mut options = self.diff_options();
        let (diff, kind, path) = match target {
            None => (
                self.review_worktree(None, &mut options)?,
                "working-tree",
                None,
            ),
            Some(value)
                if !value.starts_with("./")
                    && !value.starts_with(".\\")
                    && value.contains("..") =>
            {
                let (base, tip, merge_base) = if let Some((base, tip)) = value.split_once("...") {
                    (base, tip, true)
                } else {
                    let (base, tip) = value.split_once("..").ok_or("invalid Git range")?;
                    (base, tip, false)
                };
                let base = self.review_commit(base)?;
                let tip = self.review_commit(tip)?;
                let base = if merge_base {
                    self.repo
                        .merge_base(base.id(), tip.id())
                        .and_then(|oid| self.repo.find_commit(oid))
                        .map_err(|e| e.to_string())?
                } else {
                    base
                };
                (
                    self.diff_between(Some(&base), &tip, &mut options)?,
                    "range",
                    None,
                )
            }
            Some(value) => {
                let commit = if value == "." || value.starts_with("./") || value.starts_with(".\\")
                {
                    None
                } else {
                    self.review_commit(value).ok()
                };
                if let Some(commit) = commit {
                    let parent = if commit.parent_count() == 0 {
                        None
                    } else {
                        Some(commit.parent(0).map_err(|e| e.to_string())?)
                    };
                    (
                        self.diff_between(parent.as_ref(), &commit, &mut options)?,
                        "revision",
                        None,
                    )
                } else {
                    let path = super::relative(value)?;
                    (
                        self.review_worktree(Some(&path), &mut options)?,
                        "path",
                        Some(path),
                    )
                }
            }
        };
        let files = self.changed_files(&diff)?;
        let mut result = describe_diff(&diff, stat_only, max)?.into_json(target);
        result["scopeKind"] = json!(kind);
        result["scopePath"] = json!(path);
        result["files"] = json!(files);
        Ok(result)
    }

    fn review_commit(&self, target: &str) -> Result<git2::Commit<'_>, String> {
        self.repo
            .revparse_single(revision(target)?)
            .and_then(|object| object.peel_to_commit())
            .map_err(|e| e.to_string())
    }

    fn diff_between(
        &self,
        base: Option<&git2::Commit<'_>>,
        tip: &git2::Commit<'_>,
        options: &mut DiffOptions,
    ) -> Result<Diff<'_>, String> {
        let base = base
            .map(git2::Commit::tree)
            .transpose()
            .map_err(|e| e.to_string())?;
        let tip = tip.tree().map_err(|e| e.to_string())?;
        self.repo
            .diff_tree_to_tree(base.as_ref(), Some(&tip), Some(options))
            .map_err(|e| e.to_string())
    }

    fn review_worktree(
        &self,
        relative: Option<&str>,
        options: &mut DiffOptions,
    ) -> Result<Diff<'_>, String> {
        let head = match self.repo.head() {
            Ok(head) => Some(head.peel_to_tree().map_err(|e| e.to_string())?),
            Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {
                None
            }
            Err(error) => return Err(error.to_string()),
        };
        if let Some(path) = relative.filter(|path| !path.is_empty()) {
            let scoped = if self.prefix.is_empty() {
                path.into()
            } else {
                format!("{}/{path}", self.prefix)
            };
            if !self.review_path_exists(&scoped, head.as_ref())? {
                return Err(format!("unknown Git review target: {path}"));
            }
            // Use only the narrower pathspec. Multiple libgit2 pathspecs are ORed.
            *options = DiffOptions::new();
            options
                .ignore_submodules(true)
                .max_size(16 * 1024 * 1024)
                .disable_pathspec_match(true)
                .pathspec(scoped);
        }
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true);
        self.repo
            .diff_tree_to_workdir_with_index(head.as_ref(), Some(options))
            .map_err(|e| e.to_string())
    }

    fn review_path_exists(
        &self,
        path: &str,
        head: Option<&git2::Tree<'_>>,
    ) -> Result<bool, String> {
        if head.is_some_and(|tree| tree.get_path(Path::new(path)).is_ok()) {
            return Ok(true);
        }
        let below = format!("{path}/");
        let index = self.repo.index().map_err(|e| e.to_string())?;
        if index
            .iter()
            .any(|entry| entry.path == path.as_bytes() || entry.path.starts_with(below.as_bytes()))
        {
            return Ok(true);
        }
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .disable_pathspec_match(true)
            .pathspec(path);
        let statuses = self
            .repo
            .statuses(Some(&mut options))
            .map_err(|e| e.to_string())?;
        Ok(!statuses.is_empty())
    }

    fn changed_files(&self, diff: &Diff<'_>) -> Result<BTreeSet<String>, String> {
        let prefix = if self.prefix.is_empty() {
            String::new()
        } else {
            format!("{}/", self.prefix)
        };
        let mut files = BTreeSet::new();
        for delta in diff.deltas() {
            for bytes in [delta.old_file().path_bytes(), delta.new_file().path_bytes()]
                .into_iter()
                .flatten()
            {
                let path =
                    std::str::from_utf8(bytes).map_err(|_| "Git diff path is not valid UTF-8")?;
                if let Some(path) = path.strip_prefix(&prefix) {
                    files.insert(path.to_owned());
                }
            }
            if files.len() > 4096 {
                return Err("Git diff exceeds 4096 paths".into());
            }
        }
        Ok(files)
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
            None => {
                // Resolve HEAD before revwalk, which can defer a missing reference to iteration.
                let head = match self.repo.head() {
                    Ok(head) => head.peel_to_commit().map_err(|e| e.to_string())?,
                    Err(error)
                        if matches!(
                            error.code(),
                            ErrorCode::UnbornBranch | ErrorCode::NotFound
                        ) =>
                    {
                        return Ok(json!([]));
                    }
                    Err(error) => return Err(error.to_string()),
                };
                walk.push(head.id()).map_err(|e| e.to_string())?;
            }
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

fn describe_diff(diff: &Diff<'_>, stat_only: bool, max: usize) -> Result<PreservedPatch, String> {
    let stat = diff
        .stats()
        .and_then(|counts| counts.to_buf(DiffStatsFormat::SHORT, 80))
        .map_err(|e| e.to_string())?;
    let stat = std::str::from_utf8(&stat).map_err(|e| e.to_string())?;
    let (bytes, truncated) = if stat_only {
        let mut bytes = Vec::new();
        let mut truncated = false;
        append(&mut bytes, stat.as_bytes(), max, &mut truncated);
        (bytes, truncated)
    } else {
        render_patch(diff, max)?
    };
    Ok(PreservedPatch {
        bytes,
        stat: stat.into(),
        truncated,
        empty: diff.deltas().len() == 0,
        files: None,
    })
}

fn preserved_base_oid(repo: &Repository, raw: &str) -> Result<git2::Oid, String> {
    let expected = if matches!(repo.object_format(), git2::ObjectFormat::Sha256) {
        64
    } else {
        40
    };
    if raw.len() != expected || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("preserved worktree base commit must be an exact full object id".into());
    }
    git2::Oid::from_str_ext(raw, repo.object_format()).map_err(|e| e.to_string())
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
            review_scope,
            max_bytes,
        } => {
            if review_scope {
                git.review_diff(target.as_deref(), stat_only, max_bytes)
            } else {
                git.diff(target.as_deref(), stat_only, max_bytes)
            }
        }
        RepoRequest::GitLog { range, limit } => git.log(range.as_deref(), limit),
        _ => Err("invalid Git operation".into()),
    }
}

pub(super) fn fingerprint(cwd: &Path) -> Result<String, String> {
    ScopedGit::discover(cwd)
        .map_err(|e| e.to_string())?
        .fingerprint()
}

pub(crate) struct PreservedPatch {
    pub(crate) bytes: Vec<u8>,
    pub(crate) stat: String,
    pub(crate) truncated: bool,
    pub(crate) empty: bool,
    pub(crate) files: Option<BTreeSet<String>>,
}

impl PreservedPatch {
    pub(crate) fn into_json(self, target: Option<&str>) -> Value {
        let maximum = self.bytes.len();
        let content = String::from_utf8_lossy(&self.bytes);
        let end = content.floor_char_boundary(maximum.min(content.len()));
        let mut value = json!({"target":target,"content":&content[..end],"stat":self.stat,"bytes":end,"truncated":self.truncated || content.len()>maximum,"empty":self.empty});
        if let Some(files) = self.files {
            value["files"] = json!(files);
        }
        value
    }
}

pub(crate) fn preserved_patch(
    cwd: &Path,
    tree_root: &Path,
    tree: &wf_core::WorktreeInfo,
    max: usize,
    include_files: bool,
) -> Result<PreservedPatch, String> {
    wf_store::refuse_links(tree_root).map_err(|e| e.to_string())?;
    wf_store::refuse_links(&tree.path).map_err(|e| e.to_string())?;
    let root = tree_root.canonicalize().map_err(|e| e.to_string())?;
    let path = tree.path.canonicalize().map_err(|e| e.to_string())?;
    if path.parent() != Some(root.as_path()) {
        return Err("preserved worktree is outside the run worktree directory".into());
    }
    let source = ScopedGit::discover(&path).map_err(|e| e.to_string())?;
    let destination = ScopedGit::discover(cwd).map_err(|e| e.to_string())?;
    let common_dir = |repo: &Repository| repo.commondir().canonicalize().map_err(|e| e.to_string());
    if !source.repo.is_worktree()
        || !source.prefix.is_empty()
        || common_dir(&source.repo)? != common_dir(&destination.repo)?
    {
        return Err("preserved worktree belongs to a different repository".into());
    }
    let expected = format!("refs/heads/{}", tree.branch);
    let head = source.repo.head().map_err(|e| e.to_string())?;
    if head.name().ok() != Some(expected.as_str()) || !tree.branch.starts_with("codex-wf/") {
        return Err("preserved worktree does not check out its recorded workflow branch".into());
    }
    let base = tree
        .base_commit
        .as_deref()
        .ok_or("preserved worktree has no recorded base commit")?;
    let base = preserved_base_oid(&source.repo, base)?;
    let base = source
        .repo
        .find_commit(base)
        .and_then(|commit| commit.tree())
        .map_err(|e| e.to_string())?;
    let mut options = source.diff_options();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .show_binary(true);
    let diff = source
        .repo
        .diff_tree_to_workdir_with_index(Some(&base), Some(&mut options))
        .map_err(|e| e.to_string())?;
    let empty = diff.deltas().len() == 0;
    let stat = diff
        .stats()
        .and_then(|counts| counts.to_buf(DiffStatsFormat::SHORT, 80))
        .map_err(|e| e.to_string())?;
    let stat = String::from_utf8_lossy(&stat).trim().to_owned();
    let (bytes, truncated) = render_patch(&diff, max)?;
    Ok(PreservedPatch {
        bytes,
        stat,
        truncated,
        empty,
        files: include_files
            .then(|| source.changed_files(&diff))
            .transpose()?,
    })
}

fn render_patch(diff: &git2::Diff<'_>, max: usize) -> Result<(Vec<u8>, bool), String> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let printed = diff.print(DiffFormat::Patch, |_, _, line| {
        let prefix = match line.origin() {
            '+' => b"+".as_slice(),
            '-' => b"-".as_slice(),
            ' ' => b" ".as_slice(),
            _ => b"".as_slice(),
        };
        append(&mut bytes, prefix, max, &mut truncated);
        append(&mut bytes, line.content(), max, &mut truncated);
        !truncated
    });
    if !truncated {
        printed.map_err(|e| e.to_string())?;
    }
    Ok((bytes, truncated))
}

pub(crate) fn apply_destination(
    cwd: &Path,
    allow_dirty: bool,
) -> Result<std::path::PathBuf, String> {
    let mut git = ScopedGit::discover(cwd).map_err(|e| e.to_string())?;
    git.prefix.clear();
    if !allow_dirty && git.status()?["dirty"] == true {
        return Err(
            "destination Git worktree is dirty; use --force to check or apply anyway".into(),
        );
    }
    git.repo
        .workdir()
        .ok_or("bare Git repository")?
        .canonicalize()
        .map_err(|e| e.to_string())
}
