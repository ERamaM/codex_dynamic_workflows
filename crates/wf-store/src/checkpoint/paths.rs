//! Bounded path, link, mode and durable-file operations for checkpoints.

use crate::RunDir;
use same_file::Handle;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub(super) const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_CONTEXT_BYTES: usize = 256 * 1024;
pub(super) const MAX_FILES: usize = 4096;
pub(super) const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
pub(super) const MAX_PATH_LEN: usize = 1024;

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest
        .iter()
        .fold(String::with_capacity(64), |mut output, byte| {
            let _ = write!(output, "{byte:02x}");
            output
        })
}

pub(super) fn is_hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn validate_text_image(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("file image exceeds {MAX_FILE_BYTES} bytes"));
    }
    if bytes.contains(&0) {
        return Err("binary files with NUL bytes are not captured".into());
    }
    if std::str::from_utf8(bytes).is_err() {
        return Err("non-UTF-8 binary files are not captured".into());
    }
    Ok(())
}

fn is_credential_component(component: &str) -> bool {
    let lower = component.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".ssh"
            | ".aws"
            | ".gnupg"
            | ".kube"
            | ".azure"
            | ".docker"
            | ".git"
            | ".env"
            | ".npmrc"
            | ".yarnrc"
            | ".pypirc"
            | ".netrc"
            | ".git-credentials"
            | ".htpasswd"
            | ".gitconfig"
            | ".bash_history"
            | ".zsh_history"
            | "credentials"
            | "credentials.json"
            | "auth.json"
            | "secrets"
            | "secrets.json"
            | "secret.json"
            | "token.json"
            | "token"
            | "token.txt"
            | "secret"
            | "secret.txt"
            | "secrets.txt"
            | "api_key"
            | "apikey"
    ) {
        return true;
    }
    if lower.starts_with(".env.")
        || lower.as_bytes().ends_with(b".env")
        || lower.starts_with("credentials")
        || lower.starts_with("secrets.")
    {
        return true;
    }
    if ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    if let Some((_, extension)) = lower.rsplit_once('.')
        && matches!(
            extension,
            "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "ppk"
        )
    {
        return true;
    }
    false
}

fn unsafe_component(component: &str) -> bool {
    if component.is_empty()
        || component == "."
        || component == ".."
        || component.ends_with('.')
        || component.ends_with(' ')
        || component.starts_with(' ')
        || component.chars().any(|ch| {
            ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*' | ':' | '\\')
        })
    {
        return true;
    }
    let stem = component.split('.').next().unwrap_or(component);
    crate::workflows::is_device_name(component) || crate::workflows::is_device_name(stem)
}

pub(super) fn validate_rel_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > MAX_PATH_LEN {
        return Err("checkpoint path length is invalid".into());
    }
    if path.contains('\\') || path.contains(':') {
        return Err("checkpoint path must use relative forward-slash components".into());
    }
    if !path.starts_with("worktrees/") {
        return Err("checkpoint path must start with worktrees/".into());
    }
    let components: Vec<&str> = path.split('/').collect();
    if components.len() < 2 || components.first().copied() != Some("worktrees") {
        return Err("checkpoint path must name a file below worktrees/".into());
    }
    for (index, component) in components.iter().enumerate() {
        if unsafe_component(component) {
            return Err(format!("unsafe checkpoint path component: {component}"));
        }
        if index > 0
            && (is_credential_component(component) || component.eq_ignore_ascii_case(".git"))
        {
            return Err(format!(
                "credential or repository file is not captured: {component}"
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_op_rel(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > 256 || path.contains('\\') || path.contains(':') {
        return Err("invalid checkpoint operation path".into());
    }
    for component in path.split('/') {
        if unsafe_component(component) || component == ".." {
            return Err("invalid checkpoint operation path".into());
        }
    }
    Ok(())
}

pub(super) fn is_valid_checkpoint_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        && !crate::workflows::is_device_name(id)
}

pub(super) fn validate_owner(owner: &str) -> Result<(), String> {
    if owner.is_empty() || owner.len() > 256 || owner.chars().any(char::is_control) {
        return Err("invalid checkpoint owner".into());
    }
    Ok(())
}

pub(super) fn validate_kind(kind: &str) -> Result<(), String> {
    if kind.trim().is_empty() || kind.len() > 128 || kind.chars().any(char::is_control) {
        return Err("invalid checkpoint kind".into());
    }
    Ok(())
}

pub(super) fn run_id(dir: &RunDir) -> Result<String, String> {
    dir.path()
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "invalid run directory for checkpoint".into())
}

pub(super) fn refuse_links(path: &Path) -> Result<(), String> {
    crate::refuse_links(path).map_err(|error| error.to_string())
}

// Unix permission and sync calls can fail. Windows shares the same signature.
#[cfg_attr(windows, allow(clippy::unnecessary_wraps))]
fn check_private_mode(label: &str, metadata: &fs::Metadata) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o7777;
        if mode & 0o077 != 0 || mode & 0o7000 != 0 {
            return Err(format!("unsafe permissions on checkpoint {label}"));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (label, metadata);
    }
    Ok(())
}

// Unix permission and sync calls can fail. Windows shares the same signature.
#[cfg_attr(windows, allow(clippy::unnecessary_wraps))]
pub(super) fn set_private_dir_mode(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("cannot secure checkpoint directory: {error}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

// Unix permission and sync calls can fail. Windows shares the same signature.
#[cfg_attr(windows, allow(clippy::unnecessary_wraps))]
fn set_private_file_mode(file: &File) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("cannot secure checkpoint file: {error}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
    Ok(())
}

pub(super) fn existing_private_dir(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
                return Err("checkpoint path must be an unlinked directory".into());
            }
            check_private_mode("directory", &metadata)?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot inspect checkpoint directory: {error}")),
    }
}

pub(super) fn ensure_private_dir(path: &Path) -> Result<(), String> {
    if existing_private_dir(path)? {
        return Ok(());
    }
    refuse_links(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "checkpoint directory has no parent".to_owned())?;
    if !parent.is_dir() {
        return Err("checkpoint parent directory is missing".into());
    }
    fs::create_dir(path).map_err(|error| format!("cannot create checkpoint directory: {error}"))?;
    set_private_dir_mode(path)?;
    refuse_links(path)?;
    Ok(())
}

// Unix permission and sync calls can fail. Windows shares the same signature.
#[cfg_attr(windows, allow(clippy::unnecessary_wraps))]
pub(super) fn sync_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let dir =
            File::open(path).map_err(|error| format!("cannot open directory for sync: {error}"))?;
        dir.sync_all()
            .map_err(|error| format!("cannot sync directory: {error}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub(super) fn read_private_bounded(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    refuse_links(path)?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect checkpoint file: {error}"))?;
    if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
        return Err("checkpoint file must be a regular unlinked file".into());
    }
    check_private_mode("file", &metadata)?;

    if metadata.len() > max as u64 {
        return Err("checkpoint file exceeds its byte budget".into());
    }
    let mut file =
        File::open(path).map_err(|error| format!("cannot open checkpoint file: {error}"))?;
    check_not_hardlink("checkpoint file", &file)?;
    let handle = file
        .try_clone()
        .and_then(Handle::from_file)
        .map_err(|error| format!("cannot identify checkpoint file: {error}"))?;
    let current = Handle::from_path(path)
        .map_err(|error| format!("cannot identify checkpoint path: {error}"))?;
    if handle != current {
        return Err("checkpoint file was replaced while reading".into());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read checkpoint file: {error}"))?;
    if bytes.len() > max {
        return Err("checkpoint file exceeds its byte budget".into());
    }
    let after = Handle::from_path(path)
        .map_err(|error| format!("cannot identify checkpoint path: {error}"))?;
    if handle != after {
        return Err("checkpoint file was replaced while reading".into());
    }
    Ok(bytes)
}

pub(super) fn write_private_atomic_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_links(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "checkpoint file has no parent".to_owned())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create checkpoint temp file: {error}"))?;
    temp.write_all(bytes)
        .map_err(|error| format!("cannot write checkpoint temp file: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush checkpoint temp file: {error}"))?;
    set_private_file_mode(temp.as_file())?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("cannot sync checkpoint temp file: {error}"))?;
    temp.persist_noclobber(path).map_err(|error| {
        let source = error.error;
        format!("cannot persist checkpoint file: {source}")
    })?;
    sync_dir(parent)
}

pub(super) fn write_private_atomic_replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_links(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "checkpoint file has no parent".to_owned())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create checkpoint temp file: {error}"))?;
    temp.write_all(bytes)
        .map_err(|error| format!("cannot write checkpoint temp file: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush checkpoint temp file: {error}"))?;
    set_private_file_mode(temp.as_file())?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("cannot sync checkpoint temp file: {error}"))?;
    temp.persist(path).map_err(|error| {
        let source = error.error;
        format!("cannot persist checkpoint file: {source}")
    })?;
    sync_dir(parent)
}

fn check_not_hardlink(label: &str, file: &File) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata().map_err(|e| e.to_string())?.nlink() > 1 {
            return Err(format!("{label} cannot be a hard link"));
        }
    }
    #[cfg(windows)]
    {
        if winapi_util::file::information(file)
            .map_err(|e| e.to_string())?
            .number_of_links()
            > 1
        {
            return Err(format!("{label} cannot be a hard link"));
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (label, file);
    }
    Ok(())
}

// Unix permission and sync calls can fail. Windows shares the same signature.
#[cfg_attr(windows, allow(clippy::unnecessary_wraps))]
fn check_directory_mode(metadata: &fs::Metadata) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o7777;
        if mode & 0o7000 != 0 || mode & 0o022 != 0 {
            return Err("workspace directory has unsafe permissions".into());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
    }
    Ok(())
}

fn check_target_mode(metadata: &fs::Metadata) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o7777;
        if mode & 0o7000 != 0 {
            return Err("target file has unsafe special permission bits".into());
        }
        if mode & 0o022 != 0 {
            return Err("target file has group/world-writable permissions".into());
        }
        if mode & 0o200 == 0 {
            return Err("target file is not owner-writable".into());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 1 != 0 {
            return Err("target file is read-only".into());
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
    }
    Ok(())
}

fn mode_signature(metadata: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        u64::from(metadata.permissions().mode() & 0o7777)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        u64::from(metadata.file_attributes())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        0
    }
}

#[derive(Debug)]
pub(super) enum WorkspaceRead {
    Missing,
    Present {
        bytes: Vec<u8>,
        sha256: String,
        mode: u64,
    },
}

pub(super) fn read_workspace_file(
    dir: &RunDir,
    rel: &str,
    allow_binary: bool,
) -> Result<WorkspaceRead, String> {
    validate_rel_path(rel)?;
    refuse_links(dir.path())?;
    let components: Vec<&str> = rel.split('/').collect();
    let last_index = components.len().saturating_sub(1);
    let mut current = dir.path().to_path_buf();
    let mut metadata = None;
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        let entry = match fs::symlink_metadata(&current) {
            Ok(entry) => entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(WorkspaceRead::Missing);
            }
            Err(error) => return Err(format!("cannot inspect workspace path: {error}")),
        };
        if wf_core::is_symlink_metadata(&entry) {
            return Err("workspace path contains a symlink or junction".into());
        }
        if index < last_index {
            if !entry.is_dir() {
                return Err("workspace path component is not a directory".into());
            }
            check_directory_mode(&entry)?;
        } else {
            if !entry.is_file() {
                return Err("workspace target is not a regular file".into());
            }

            check_target_mode(&entry)?;
            metadata = Some(entry);
        }
    }
    let entry = metadata.ok_or_else(|| "workspace target metadata missing".to_owned())?;
    if entry.len() > MAX_FILE_BYTES as u64 {
        return Err("workspace file exceeds the capture size bound".into());
    }
    let mut file =
        File::open(&current).map_err(|error| format!("cannot open workspace file: {error}"))?;
    let opened = file
        .metadata()
        .map_err(|error| format!("cannot inspect workspace file: {error}"))?;
    if !opened.is_file() || wf_core::is_symlink_metadata(&opened) {
        return Err("workspace target is not a regular file".into());
    }
    check_not_hardlink("workspace file", &file)?;
    check_target_mode(&opened)?;
    let handle = file
        .try_clone()
        .and_then(Handle::from_file)
        .map_err(|error| format!("cannot identify workspace file: {error}"))?;
    let current_handle = Handle::from_path(&current)
        .map_err(|error| format!("cannot identify workspace path: {error}"))?;
    if handle != current_handle {
        return Err("workspace file changed while reading".into());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read workspace file: {error}"))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err("workspace file exceeds the capture size bound".into());
    }
    let after_handle = Handle::from_path(&current)
        .map_err(|error| format!("cannot identify workspace path: {error}"))?;
    if handle != after_handle {
        return Err("workspace file changed while reading".into());
    }
    if !allow_binary {
        validate_text_image(&bytes)?;
    }
    let sha256 = sha256_hex(&bytes);
    Ok(WorkspaceRead::Present {
        bytes,
        sha256,
        mode: mode_signature(&opened),
    })
}

pub(super) fn workspace_target(dir: &RunDir, rel: &str) -> Result<PathBuf, String> {
    validate_rel_path(rel)?;
    refuse_links(dir.path())?;
    let components: Vec<&str> = rel.split('/').collect();
    let last_index = components.len().saturating_sub(1);
    let mut current = dir.path().to_path_buf();
    let mut missing = false;
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        if missing {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(entry) => {
                if wf_core::is_symlink_metadata(&entry) {
                    return Err("workspace path contains a symlink or junction".into());
                }
                if index < last_index {
                    if !entry.is_dir() {
                        return Err("workspace path component is not a directory".into());
                    }
                    check_directory_mode(&entry)?;
                } else if !entry.is_file() {
                    return Err("workspace target is not a regular file".into());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing = true;
            }
            Err(error) => return Err(format!("cannot inspect workspace path: {error}")),
        }
    }
    Ok(current)
}

pub(super) fn validate_existing_workspace_target(dir: &RunDir, rel: &str) -> Result<(), String> {
    let path = workspace_target(dir, rel)?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
                return Err("workspace target is not a regular file".into());
            }
            check_not_hardlink(
                "workspace file",
                &File::open(&path).map_err(|e| e.to_string())?,
            )?;
            check_target_mode(&metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot inspect workspace target: {error}")),
    }
}

pub(super) fn ensure_workspace_parents(dir: &RunDir, rel: &str) -> Result<PathBuf, String> {
    validate_rel_path(rel)?;
    refuse_links(dir.path())?;
    let components: Vec<&str> = rel.split('/').collect();
    let last_index = components.len().saturating_sub(1);
    let mut current = dir.path().to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        if index == last_index {
            break;
        }
        match fs::symlink_metadata(&current) {
            Ok(entry) => {
                if wf_core::is_symlink_metadata(&entry) || !entry.is_dir() {
                    return Err("workspace parent is not an unlinked directory".into());
                }
                check_directory_mode(&entry)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                refuse_links(&current)?;
                fs::create_dir(&current)
                    .map_err(|error| format!("cannot create workspace directory: {error}"))?;
                set_private_dir_mode(&current)?;
                refuse_links(&current)?;
            }
            Err(error) => return Err(format!("cannot inspect workspace parent: {error}")),
        }
    }
    Ok(current)
}

pub(super) fn check_workspace_parents_existing(dir: &RunDir, rel: &str) -> Result<PathBuf, String> {
    validate_rel_path(rel)?;
    refuse_links(dir.path())?;
    let components: Vec<&str> = rel.split('/').collect();
    let last_index = components.len().saturating_sub(1);
    let mut current = dir.path().to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        if index == last_index {
            match fs::symlink_metadata(&current) {
                Ok(entry) => {
                    if wf_core::is_symlink_metadata(&entry) {
                        return Err("workspace target contains a symlink or junction".into());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!("cannot inspect workspace target: {error}"));
                }
            }
            break;
        }
        let entry = fs::symlink_metadata(&current)
            .map_err(|_| "workspace parent directory is missing".to_owned())?;
        if wf_core::is_symlink_metadata(&entry) || !entry.is_dir() {
            return Err("workspace parent is not an unlinked directory".into());
        }
        check_directory_mode(&entry)?;
    }
    Ok(current)
}

pub(super) fn new_temp_file(
    parent: &Path,
    bytes: &[u8],
    permissions: Option<fs::Permissions>,
) -> Result<tempfile::NamedTempFile, String> {
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create private restore temp file: {error}"))?;
    temp.write_all(bytes)
        .map_err(|error| format!("cannot write restore temp file: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush restore temp file: {error}"))?;
    if let Some(permissions) = permissions {
        temp.as_file()
            .set_permissions(permissions)
            .map_err(|error| format!("cannot set restore permissions: {error}"))?;
    } else {
        set_private_file_mode(temp.as_file())?;
    }
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("cannot sync restore temp file: {error}"))?;
    Ok(temp)
}

pub(super) fn persist_temp_file(
    temp: tempfile::NamedTempFile,
    target: &Path,
    create: bool,
) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "workspace target has no parent".to_owned())?;
    if create {
        temp.persist_noclobber(target)
    } else {
        temp.persist(target)
    }
    .map_err(|error| {
        let source = error.error;
        format!("cannot persist restored file: {source}")
    })?;
    sync_dir(parent)
}

pub(super) fn remove_target(target: &Path) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "workspace target has no parent".to_owned())?;
    fs::remove_file(target).map_err(|error| format!("cannot remove workspace file: {error}"))?;
    sync_dir(parent)
}
