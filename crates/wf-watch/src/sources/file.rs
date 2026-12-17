use super::{
    FILE_CHANGED_KIND, build_event, encode_digest, sanitize_text, stable_event_id,
    validate_source_id,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Component, Path, PathBuf},
};

/// Maximum file size hashed by the bounded file source.
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RELATIVE_BYTES: usize = 1024;
const HASH_BUFFER_BYTES: usize = 8 * 1024;

/// Poll one file inside a canonical repository and return a deterministic
/// `file.changed` channel event.
///
/// The path is confined to `project`, every component and the final target
/// must not be a symbolic link or junction, and the file is hashed in bounded
/// streaming chunks. Polling unchanged content returns the same `eventId` so
/// `channels::dispatch` deduplicates it.
///
/// # Errors
/// Rejects non-absolute or missing projects, unsafe/out-of-repo/relative paths,
/// linked files, files over [`MAX_FILE_BYTES`] and unreadable files.
pub fn poll_file(
    project: &Path,
    source_id: &str,
    relative: &str,
    now_ms: u64,
) -> Result<serde_json::Value, String> {
    validate_source_id(source_id)?;
    let root = safe_project(project)?;
    let relative_path = safe_relative(relative)?;
    let candidate = root.join(&relative_path);
    crate::session::refuse_links(&candidate)?;
    let canonical = candidate
        .canonicalize()
        .map_err(|_| "file source target is not accessible".to_string())?;
    if !canonical.starts_with(&root) {
        return Err("file source path escapes the project".into());
    }
    let metadata = fs::symlink_metadata(&canonical).map_err(|_| "file source target missing")?;
    if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
        return Err("file source target must be a regular file".into());
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err("file source exceeds 16 MiB limit".into());
    }
    let (size, digest) = hash_file(&canonical)?;
    verify_still_safe(&root, &candidate, &canonical)?;
    let relative_text = normalized_relative(&relative_path)?;
    let subject = sanitize_text(&relative_text, 1024);
    let material = format!("{relative_text}\n{size}\n{digest}");
    let event_id = stable_event_id(FILE_CHANGED_KIND, &subject, &material);
    build_event(
        source_id,
        &event_id,
        now_ms,
        FILE_CHANGED_KIND,
        &subject,
        Some(json!({
            "path": relative_text,
            "size": size,
            "sha256": digest,
        })),
    )
}

fn safe_project(project: &Path) -> Result<PathBuf, String> {
    if !project.is_absolute() {
        return Err("file source project must be absolute".into());
    }
    crate::session::refuse_links(project)?;
    let root = project
        .canonicalize()
        .map_err(|_| "file source project is not accessible".to_string())?;
    if !root.is_dir() {
        return Err("file source project must be a directory".into());
    }
    Ok(root)
}

fn safe_relative(relative: &str) -> Result<PathBuf, String> {
    if relative.is_empty()
        || relative.len() > MAX_RELATIVE_BYTES
        || relative.contains('\0')
        || relative.chars().any(char::is_control)
    {
        return Err("invalid relative file path".into());
    }
    let path = Path::new(relative);
    if path.is_absolute() {
        return Err("relative file path cannot be absolute".into());
    }
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let name = part.to_string_lossy().to_ascii_lowercase();
                if name.starts_with('.')
                    || name.contains(':')
                    || name.starts_with("id_rsa")
                    || name.starts_with("id_ed25519")
                    || name.starts_with("credentials")
                    || name.starts_with("secrets")
                    || ["pem", "key", "pfx", "p12"]
                        .contains(&name.rsplit('.').next().unwrap_or_default())
                {
                    return Err("protected file source".into());
                }
                if part.is_empty() {
                    return Err("invalid relative file path".into());
                }
                output.push(part);
            }
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err("relative file path cannot contain . or .. components".into());
            }
        }
    }
    if output.as_os_str().is_empty() {
        return Err("invalid relative file path".into());
    }
    Ok(output)
}

fn normalized_relative(path: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for component in path.components() {
        let Component::Normal(part) = component else {
            return Err("invalid relative file path".into());
        };
        parts.push(
            part.to_str()
                .ok_or_else(|| "relative file path must be valid UTF-8".to_string())?,
        );
    }
    Ok(parts.join("/"))
}

fn open_nofollow(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT prevents following a final reparse point.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options
        .open(path)
        .map_err(|_| "file source target is not readable without following links".to_string())
}

fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let file = open_nofollow(path)?;
    let metadata = file
        .metadata()
        .map_err(|_| "cannot inspect file source target".to_string())?;
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return Err("file source target must be a regular file".into());
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err("file source exceeds 16 MiB limit".into());
    }
    let mut hasher = Sha256::new();
    let mut reader = file;
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut total = 0_u64;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|_| "cannot read file source target".to_string())?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(u64::try_from(read).map_err(|_| "file source size overflow".to_string())?)
            .ok_or_else(|| "file source size overflow".to_string())?;
        if total > MAX_FILE_BYTES {
            return Err("file source exceeds 16 MiB limit".into());
        }
        hasher.update(&buffer[..read]);
    }
    Ok((total, encode_digest(&hasher.finalize())))
}

fn verify_still_safe(root: &Path, candidate: &Path, previous: &Path) -> Result<(), String> {
    crate::session::refuse_links(candidate)?;
    let current = candidate
        .canonicalize()
        .map_err(|_| "file source target disappeared during read".to_string())?;
    if current != previous || !current.starts_with(root) {
        return Err("file source target changed during read".into());
    }
    Ok(())
}
