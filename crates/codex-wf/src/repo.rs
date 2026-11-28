use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
pub(crate) mod git;

use wf_engine::{RepoFuture, RepoProvider, RepoRequest};

#[derive(Clone)]
pub(crate) struct NativeRepo {
    cwd: PathBuf,
    root: Arc<Dir>,
    worktree_root: Option<PathBuf>,
}

impl NativeRepo {
    pub(crate) fn new(cwd: &Path) -> Result<Self, String> {
        let cwd = cwd.canonicalize().map_err(|e| e.to_string())?;
        let root =
            Arc::new(Dir::open_ambient_dir(&cwd, ambient_authority()).map_err(|e| e.to_string())?);
        Ok(Self {
            cwd,
            root,
            worktree_root: None,
        })
    }
}

impl NativeRepo {
    pub(crate) fn with_worktrees(mut self, root: PathBuf) -> Self {
        self.worktree_root = Some(root);
        self
    }

    pub(crate) async fn fingerprint(&self) -> Result<String, String> {
        let repo = self.clone();
        blocking(move || git::fingerprint(&repo.cwd)).await
    }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::time::timeout(Duration::from_secs(20), async {
        static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
        let permit = READERS.acquire().await.map_err(|error| error.to_string())?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            task()
        })
        .await
        .map_err(|error| error.to_string())?
    })
    .await
    .map_err(|_| "repository read exceeded 20 second limit".to_owned())?
}

impl RepoProvider for NativeRepo {
    fn read(&self, request: RepoRequest) -> RepoFuture<'_> {
        let repo = self.clone();
        Box::pin(blocking(move || execute(&repo, request)))
    }

    fn worktree_diff(&self, tree: wf_core::WorktreeInfo, max_bytes: usize) -> RepoFuture<'_> {
        let repo = self.clone();
        Box::pin(blocking(move || {
            if !tree.changed {
                return Ok(
                    serde_json::json!({"target": tree.base_commit, "content":"", "stat":"", "bytes":0, "truncated":false, "empty":true, "files":[]}),
                );
            }
            let root = repo
                .worktree_root
                .as_deref()
                .ok_or("worktree root unavailable")?;
            let patch = git::preserved_patch(&repo.cwd, root, &tree, max_bytes, true)?;
            Ok(patch.into_json(tree.base_commit.as_deref()))
        }))
    }
}

const READ_SECONDS: Duration = Duration::from_secs(10);
const MAX_SCAN_BYTES: usize = 64 * 1024 * 1024;
const MAX_VISITED: usize = 100_000;

fn execute(repo: &NativeRepo, request: RepoRequest) -> Result<Value, String> {
    match request {
        RepoRequest::Glob {
            pattern,
            max_results,
            include_ignored,
        } => {
            let matcher = globset::GlobBuilder::new(&pattern)
                .literal_separator(true)
                .backslash_escape(false)
                .build()
                .map_err(|e| e.to_string())?
                .compile_matcher();
            list(repo, "", max_results, include_ignored, |path| {
                matcher.is_match(path)
            })
        }
        RepoRequest::ListFiles {
            dir,
            max_results,
            include_ignored,
        } => list(repo, &relative(&dir)?, max_results, include_ignored, |_| {
            true
        }),
        RepoRequest::Read {
            path,
            max_bytes,
            start_line,
            end_line,
        } => read_text(
            &repo.root,
            &relative(&path)?,
            max_bytes,
            start_line.unwrap_or(1),
            end_line.unwrap_or(usize::MAX),
        ),
        request => git::read(&repo.cwd, request),
    }
}

fn relative(path: &str) -> Result<String, String> {
    let path = path.replace('\\', "/");
    if path.starts_with('/') || path.contains([':', '\0']) {
        return Err("repository path must be relative to cwd".into());
    }
    let mut segments = Vec::new();
    for segment in path.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if !safe_component(segment) {
            return Err("repository path contains a prohibited component".into());
        }
        segments.push(segment);
    }
    Ok(segments.join("/"))
}

fn safe_component(name: &str) -> bool {
    !(name.eq_ignore_ascii_case(".git")
        || name.ends_with(['.', ' '])
        || name.contains([':', '\\', '/', '\0'])
        || cfg!(windows) && windows_reserved(name))
}

fn windows_reserved(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    base.starts_with("GIT~")
        || matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1"
                        | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                        | "\u{b9}"
                        | "\u{b2}"
                        | "\u{b3}"
                )
            })
}

fn linked(metadata: &cap_std::fs::Metadata) -> bool {
    // The capability handle is retained, using its equivalent of std::fs::FileType.
    metadata.file_type().is_symlink()
}

fn open_dir(parent: &Dir, name: &str) -> Result<Dir, String> {
    let entry = parent.open_dir_nofollow(name).map_err(|e| e.to_string())?;
    if linked(&entry.dir_metadata().map_err(|e| e.to_string())?) {
        return Err("linked repository directory rejected".into());
    }
    Ok(entry)
}

fn scoped_dir(root: &Dir, relative: &str) -> Result<Dir, String> {
    let mut dir = root.try_clone().map_err(|e| e.to_string())?;
    for name in relative.split('/').filter(|name| !name.is_empty()) {
        dir = open_dir(&dir, name)?;
    }
    Ok(dir)
}

fn list(
    repo: &NativeRepo,
    relative: &str,
    maximum: usize,
    include_ignored: bool,
    matches: impl Fn(&str) -> bool,
) -> Result<Value, String> {
    let directory = scoped_dir(&repo.root, relative)?;
    let git = if include_ignored {
        None
    } else {
        git::ScopedGit::discover(&repo.cwd).ok()
    };
    let started = Instant::now();
    let mut pending = vec![relative.to_owned()];
    let mut paths = Vec::new();
    let mut visited = 0;
    while let Some(prefix) = pending.pop() {
        if paths.len() >= maximum {
            break;
        }
        let dir = if prefix == relative {
            directory.try_clone().map_err(|e| e.to_string())?
        } else {
            scoped_dir(&repo.root, &prefix)?
        };
        let mut names = Vec::new();
        for entry in dir.entries().map_err(|e| e.to_string())? {
            visited += 1;
            if visited > MAX_VISITED || started.elapsed() > READ_SECONDS {
                return Err("repository walk exceeded its entry or time limit".into());
            }
            let entry = entry.map_err(|e| e.to_string())?;
            if let Ok(name) = entry.file_name().into_string()
                && safe_component(&name)
            {
                names.push(name);
            }
        }
        names.sort_unstable();
        for name in names {
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let metadata = dir.symlink_metadata(&name).map_err(|e| e.to_string())?;
            if linked(&metadata) {
                continue;
            }
            if let Some(git) = &git
                && git.ignored(&path)?
            {
                continue;
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() && matches(&path) {
                paths.push(path);
                if paths.len() >= maximum {
                    break;
                }
            }
        }
    }
    paths.sort_unstable();
    Ok(serde_json::json!(paths))
}

fn read_text(
    root: &Dir,
    path: &str,
    max_bytes: usize,
    start: usize,
    end: usize,
) -> Result<Value, String> {
    let (prefix, name) = path.rsplit_once('/').unwrap_or(("", path));
    if name.is_empty() {
        return Err("repository read requires a regular file".into());
    }
    let dir = scoped_dir(root, prefix)?;
    let metadata = dir.symlink_metadata(name).map_err(|e| e.to_string())?;
    if !metadata.is_file() || linked(&metadata) {
        return Err("repository read requires a regular unlinked file".into());
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    cap_fs_ext::OpenOptionsSyncExt::nonblock(&mut options, true);
    let file = dir.open_with(name, &options).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || linked(&metadata) {
        return Err("repository read requires a regular unlinked file".into());
    }
    let count_all = metadata.len() <= MAX_SCAN_BYTES as u64;
    let (bytes, truncated, lines) =
        selected_bytes(BufReader::new(file), max_bytes, start, end, count_all)?;
    let content = decode(bytes, truncated)?;
    Ok(
        serde_json::json!({"path":path,"bytes":content.len(),"content":content,"truncated":truncated,"totalLines":lines}),
    )
}

fn selected_bytes(
    mut reader: impl BufRead,
    maximum: usize,
    start: usize,
    end: usize,
    count_all: bool,
) -> Result<(Vec<u8>, bool, Option<usize>), String> {
    let started = Instant::now();
    let mut result = Vec::new();
    let mut line = 1;
    let mut scanned = 0;
    let mut truncated = false;
    let mut has_tail = false;
    loop {
        let buffer = reader.fill_buf().map_err(|e| e.to_string())?;
        if buffer.is_empty() {
            break;
        }
        let len = buffer.len();
        scanned += len;
        if scanned > MAX_SCAN_BYTES || started.elapsed() > READ_SECONDS {
            return Err("repository text scan exceeded its size or time limit".into());
        }
        for chunk in buffer.split_inclusive(|byte| *byte == b'\n') {
            if (start..=end).contains(&line) {
                let take = chunk.len().min(maximum - result.len());
                result.extend_from_slice(&chunk[..take]);
                truncated |= take < chunk.len();
            }
            has_tail = chunk.last() != Some(&b'\n');
            if !has_tail {
                line += 1;
            }
            if !count_all && (line > end || truncated) {
                return Ok((result, truncated, None));
            }
        }
        reader.consume(len);
    }
    Ok((result, truncated, Some(line - 1 + usize::from(has_tail))))
}

fn decode(mut bytes: Vec<u8>, truncated: bool) -> Result<String, String> {
    if truncated
        && let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
    {
        bytes.truncate(error.valid_up_to());
    }
    String::from_utf8(bytes).map_err(|_| "repository content is not valid UTF-8".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn execute(root: &Path, request: RepoRequest) -> Result<Value, String> {
        super::execute(&NativeRepo::new(root)?, request)
    }

    #[test]
    fn repo_glob_and_read_stay_inside_cwd_and_reject_symlinks_and_traversal() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fixture.path().join("root");
        fs::create_dir(&root).unwrap();
        let git = git2::Repository::init(&root).unwrap();
        fs::write(root.join(".gitignore"), "ignore.txt\nbuild/\n").unwrap();
        fs::create_dir(root.join("build")).unwrap();
        fs::write(root.join("build/nested.txt"), "generated").unwrap();
        fs::write(root.join("ok.txt"), "hello").unwrap();
        fs::write(root.join("ignore.txt"), "ignored").unwrap();
        fs::write(fixture.path().join("outside.txt"), "outside").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(fixture.path().join("outside.txt"), root.join("link.txt"))
            .unwrap();
        let hits = execute(
            &root,
            RepoRequest::Glob {
                pattern: "**/*.txt".into(),
                max_results: 10,
                include_ignored: false,
            },
        )
        .unwrap();
        assert_eq!(hits, json!(["ok.txt"]));
        for bad in [
            "../outside.txt",
            ".git/config",
            "/absolute",
            "C:/absolute",
            "ok.txt:stream",
        ] {
            assert!(execute(&root, read(bad, 32)).is_err(), "{bad}");
        }
        #[cfg(unix)]
        assert!(execute(&root, read("link.txt", 32)).is_err());
        drop(git);
    }

    fn read(path: &str, max_bytes: usize) -> RepoRequest {
        RepoRequest::Read {
            path: path.into(),
            max_bytes,
            start_line: None,
            end_line: None,
        }
    }

    #[test]
    fn repo_read_and_diff_enforce_max_bytes_with_explicit_truncation() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fixture.path();
        fs::write(root.join("one.txt"), "abcdef\nsecond\nthird").unwrap();
        let result = execute(root, read("one.txt", 4)).unwrap();
        assert_eq!(
            result,
            json!({"path":"one.txt","content":"abcd","bytes":4,"truncated":true,"totalLines":3})
        );
        let result = execute(
            root,
            RepoRequest::Read {
                path: "one.txt".into(),
                max_bytes: 32,
                start_line: Some(2),
                end_line: Some(2),
            },
        )
        .unwrap();
        assert_eq!(result["content"], "second\n");
        assert_eq!(result["truncated"], false);
        let (git, _sha) = git_fixture(root);
        fs::write(root.join("yes.txt"), "different\n").unwrap();
        let diff = execute(
            root,
            RepoRequest::GitDiff {
                target: None,
                stat_only: false,
                review_scope: false,
                max_bytes: 4,
            },
        )
        .unwrap();
        assert_eq!(diff["bytes"], 4);
        assert_eq!(diff["truncated"], true);
        drop(git);
    }

    #[test]
    fn repo_read_head_of_large_file_stops_without_scanning_to_eof() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fixture.path();
        let path = root.join("large.txt");
        fs::write(&path, "first\nsecond\nthird\n").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_SCAN_BYTES as u64 + 1)
            .unwrap();
        let result = execute(
            root,
            RepoRequest::Read {
                path: "large.txt".into(),
                max_bytes: 1024,
                start_line: Some(1),
                end_line: Some(2),
            },
        )
        .unwrap();
        assert_eq!(result["content"], "first\nsecond\n");
        assert!(result["totalLines"].is_null());
        assert_eq!(result["truncated"], false);
    }

    fn git_fixture(root: &Path) -> (git2::Repository, git2::Oid) {
        let git = git2::Repository::init(root).unwrap();
        fs::write(root.join("yes.txt"), "initial\n").unwrap();
        let mut idx = git.index().unwrap();
        idx.add_path(Path::new("yes.txt")).unwrap();
        idx.write().unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let oid = idx.write_tree().unwrap();
        let sha = {
            let tree = git.find_tree(oid).unwrap();
            git.commit(Some("HEAD"), &sig, &sig, "fixture commit", &tree, &[])
                .unwrap()
        };
        (git, sha)
    }

    #[test]
    fn repo_git_status_and_diff_work_without_launching_any_agent() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fixture.path();
        let (git, sha) = git_fixture(root);
        fs::write(root.join("yes.txt"), "edited\n").unwrap();
        fs::write(root.join("new.txt"), "new\n").unwrap();
        let status = execute(root, RepoRequest::GitStatus).unwrap();
        assert_eq!(status["head"], sha.to_string());
        assert_eq!(status["dirty"], true);
        assert_eq!(status["files"][0]["path"], "new.txt");
        assert_eq!(status["files"][0]["untracked"], true);
        let diff = execute(
            root,
            RepoRequest::GitDiff {
                target: Some("HEAD".into()),
                stat_only: false,
                review_scope: false,
                max_bytes: 4096,
            },
        )
        .unwrap();
        assert_eq!(diff["empty"], false);
        assert!(diff["content"].as_str().unwrap().contains("+edited"));
        let log = execute(
            root,
            RepoRequest::GitLog {
                limit: 1,
                range: None,
            },
        )
        .unwrap();
        assert_eq!(log[0]["subject"], "fixture commit");
        drop(git);
    }
    #[test]
    fn git_observations_are_scoped_to_a_workflow_in_a_subdirectory() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fixture.path();
        let (git, parent) = git_fixture(root);
        let cwd = root.join("nested");
        fs::create_dir(&cwd).unwrap();
        fs::write(cwd.join("local.txt"), "nested first\n").unwrap();
        let mut index = git.index().unwrap();
        index.add_path(Path::new("nested/local.txt")).unwrap();
        index.write().unwrap();
        let tree = git.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let parent = git.find_commit(parent).unwrap();
        git.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "nested fixture",
            &tree,
            &[&parent],
        )
        .unwrap();
        fs::write(cwd.join("local.txt"), "nested edit\n").unwrap();
        fs::write(root.join("yes.txt"), "sibling edit\n").unwrap();
        let status = execute(&cwd, RepoRequest::GitStatus).unwrap();
        assert_eq!(status["files"].as_array().unwrap().len(), 1);
        assert_eq!(status["files"][0]["path"], "local.txt");
        let diff = execute(
            &cwd,
            RepoRequest::GitDiff {
                target: None,
                stat_only: false,
                review_scope: false,
                max_bytes: 4096,
            },
        )
        .unwrap();
        let diff = diff["content"].as_str().unwrap();
        assert!(diff.contains("nested edit"), "{diff}");
        assert!(!diff.contains("sibling edit"), "{diff}");
        let log = execute(
            &cwd,
            RepoRequest::GitLog {
                range: None,
                limit: 2,
            },
        )
        .unwrap();
        assert_eq!(log.as_array().unwrap().len(), 1);
        assert_eq!(log[0]["subject"], "nested fixture");
    }

    #[test]
    fn review_scope_validates_targets_and_distinguishes_changes_from_history() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fixture.path();
        let (git, first) = git_fixture(root);
        let second_path = root.join("nested/second.txt");
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(&second_path, "second commit\n").unwrap();
        let mut index = git.index().unwrap();
        index.add_path(Path::new("nested/second.txt")).unwrap();
        index.write().unwrap();
        let tree = git.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let parent = git.find_commit(first).unwrap();
        let second = git
            .commit(Some("HEAD"), &sig, &sig, "second", &tree, &[&parent])
            .unwrap();
        fs::write(root.join("yes.txt"), "working edit\n").unwrap();
        fs::write(root.join("new.txt"), "working untracked\n").unwrap();
        let diff = |cwd: &Path, target: Option<&str>| {
            execute(
                cwd,
                serde_json::from_value(json!({
                    "op":"gitDiff", "target":target, "statOnly":true, "reviewScope":true
                }))
                .unwrap(),
            )
        };
        assert_eq!(
            diff(root, None).unwrap()["files"],
            json!(["new.txt", "yes.txt"])
        );
        assert_eq!(
            diff(root, Some("./yes.txt")).unwrap()["files"],
            json!(["yes.txt"])
        );
        assert_eq!(diff(root, Some("nested")).unwrap()["empty"], true);
        assert_eq!(
            diff(root, Some("HEAD")).unwrap()["files"],
            json!(["nested/second.txt"])
        );
        let range = format!("{first}..{second}");
        let scoped = diff(&root.join("nested"), Some(&range)).unwrap();
        assert_eq!(scoped["scopeKind"], "range");
        assert_eq!(scoped["files"], json!(["second.txt"]));
        assert!(diff(root, Some("../outside")).is_err());
        assert!(diff(root, Some("does-not-exist")).is_err());
    }

    #[test]
    fn review_scope_reads_untracked_files_on_an_unborn_branch() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fixture.path();
        let _git = git2::Repository::init(root).unwrap();
        fs::write(root.join("new.txt"), "first lines\n").unwrap();
        let diff = execute(
            root,
            RepoRequest::GitDiff {
                target: None,
                stat_only: true,
                review_scope: true,
                max_bytes: 1024,
            },
        )
        .unwrap();
        assert_eq!(diff["files"], json!(["new.txt"]));
        assert_eq!(
            execute(
                root,
                RepoRequest::GitLog {
                    range: None,
                    limit: 1
                }
            )
            .unwrap(),
            json!([])
        );
    }

    #[tokio::test]
    async fn worktree_diff_reports_all_changed_files_even_when_patch_text_is_truncated() {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let repo = fixture.path().join("source");
        fs::create_dir(&repo).unwrap();
        let (git, base) = git_fixture(&repo);
        let branch = "codex-wf/fixture/agent";
        let reference = git
            .reference(&format!("refs/heads/{branch}"), base, false, "fixture")
            .unwrap();
        let root = fixture.path().join("worktrees");
        fs::create_dir(&root).unwrap();
        let path = root.join("fixture");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        let _worktree = git.worktree("fixture", &path, Some(&options)).unwrap();
        fs::write(path.join("yes.txt"), "edited in worktree\n").unwrap();
        fs::write(path.join("with space.txt"), "a new file\n").unwrap();

        let provider = NativeRepo::new(&repo).unwrap().with_worktrees(root);
        let tree = wf_core::WorktreeInfo {
            path: path.clone(),
            base_commit: Some(base.to_string()),
            branch: branch.into(),
            changed: true,
            snapshot: None,
        };
        let diff = provider.worktree_diff(tree, 10).await.unwrap();
        assert_eq!(diff["files"], json!(["with space.txt", "yes.txt"]));
        assert_eq!(diff["truncated"], true);
        assert_eq!(
            fs::read_to_string(repo.join("yes.txt")).unwrap(),
            "initial\n"
        );
        assert!(path.join("with space.txt").is_file());
    }
}
