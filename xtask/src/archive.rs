use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};
pub const FILES: [&str; 5] = [
    "LEEME.md",
    "install.cmd",
    "install.sh",
    "bin/windows-x86_64/codex-wf.exe",
    "bin/linux-x86_64/codex-wf",
];
const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_TOTAL: u64 = 256 * 1024 * 1024;
#[derive(Debug)]
pub struct VerifiedPackage {
    pub version: String,
    pub commit: String,
    pub files: BTreeMap<String, Vec<u8>>,
}
#[must_use]
pub fn digest(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        result.push(char::from(HEX[usize::from(byte >> 4)]));
        result.push(char::from(HEX[usize::from(byte & 15)]));
    }
    result
}
fn valid_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}
fn validate_files(files: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    if files.len() != FILES.len() || FILES.iter().any(|name| !files.contains_key(*name)) {
        return Err("package must contain exactly the five approved payload files".into());
    }
    let mut total = 0_u64;
    for bytes in files.values() {
        let length = u64::try_from(bytes.len()).map_err(|e| e.to_string())?;
        total = total.checked_add(length).ok_or("package size overflow")?;
        if length > MAX_FILE || total > MAX_TOTAL {
            return Err("package payload exceeds 128 MiB/file or 256 MiB total".into());
        }
    }
    Ok(())
}
pub(super) fn safe_output(path: &Path) -> Result<(), String> {
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(meta) => {
                let linked = meta.file_type().is_symlink();
                #[cfg(windows)]
                let linked = {
                    use std::os::windows::fs::MetadataExt;
                    linked || meta.file_attributes() & 0x400 != 0
                };
                if linked {
                    return Err("package output cannot contain links/reparse points".into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}
/// # Errors
/// Writes only the exact portable package layout, with source provenance and SHA-256.
pub fn write_archive(
    output: &Path,
    version: &str,
    commit: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    semver::Version::parse(version).map_err(|e| e.to_string())?;
    if !valid_commit(commit) {
        return Err("invalid source commit".into());
    }
    validate_files(files)?;
    let output = std::path::absolute(output).map_err(|error| error.to_string())?;
    safe_output(&output)?;
    let parent = output.parent().ok_or("package output has no parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    {
        let mut writer = ZipWriter::new(temporary.as_file_mut());
        let prefix = format!("codex-wf-{version}");
        let mut sums = format!("# source-commit: {commit}\n");
        for (name, bytes) in files {
            let mode = if name == "install.sh" || name.starts_with("bin/") {
                0o755
            } else {
                0o644
            };
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .compression_level(Some(6))
                .unix_permissions(mode);
            writer
                .start_file(format!("{prefix}/{name}"), options)
                .map_err(|e| e.to_string())?;
            writer.write_all(bytes).map_err(|e| e.to_string())?;
            sums.push_str(&digest(bytes));
            sums.push_str("  ");
            sums.push_str(name);
            sums.push('\n');
        }
        writer
            .start_file(
                format!("{prefix}/SHA256SUMS"),
                SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .unix_permissions(0o644),
            )
            .map_err(|e| e.to_string())?;
        writer
            .write_all(sums.as_bytes())
            .map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    temporary.as_file().sync_all().map_err(|e| e.to_string())?;
    temporary.persist(output).map_err(|e| e.to_string())?;
    Ok(())
}
fn checksums(sums: &[u8], files: &BTreeMap<String, Vec<u8>>) -> Result<String, String> {
    let text = std::str::from_utf8(sums).map_err(|e| e.to_string())?;
    let mut lines = text.lines();
    let commit = lines
        .next()
        .and_then(|s| s.strip_prefix("# source-commit: "))
        .filter(|s| valid_commit(s))
        .ok_or("missing source commit in SHA256SUMS")?;
    let mut checked = std::collections::BTreeSet::new();
    for line in lines {
        let (hash, name) = line.split_once("  ").ok_or("invalid checksum line")?;
        let bytes = files
            .get(name)
            .ok_or("checksum references unexpected file")?;
        if !checked.insert(name) || hash != digest(bytes) {
            return Err(format!("checksum mismatch or duplicate for {name}"));
        }
    }
    if checked.len() != FILES.len() {
        return Err("missing payload checksum".into());
    }
    Ok(commit.into())
}
/// # Errors
/// Rejects wrong hashes, extra/duplicate files, links, path traversal and oversized archives.
pub fn read_archive(path: &Path) -> Result<VerifiedPackage, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_TOTAL {
        return Err("compressed package exceeds 256 MiB".into());
    }
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    if archive.len() != FILES.len() + 1 {
        return Err("unexpected package entry count".into());
    }
    let mut files = BTreeMap::new();
    let mut prefix = None;
    let mut sums = None;
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let entry_name = entry.name().map_err(|e| e.to_string())?;
        let (folder, name) = entry_name
            .split_once('/')
            .ok_or("package must have one versioned root")?;
        let folder = folder.to_string();
        let name = name.to_string();
        drop(entry_name);
        if prefix.as_ref().is_some_and(|old| *old != folder) {
            return Err("mixed package roots".into());
        }
        prefix = Some(folder);
        if entry.is_dir()
            || entry
                .unix_mode()
                .is_some_and(|m| m & 0o170_000 == 0o120_000)
            || entry.size() > MAX_FILE
        {
            return Err("directory/link/oversized package entry".into());
        }
        if name != "SHA256SUMS" && !FILES.contains(&name.as_str()) {
            return Err("unexpected package path".into());
        }
        let mut bytes = vec![];
        entry
            .take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let length = u64::try_from(bytes.len()).map_err(|e| e.to_string())?;
        total = total.checked_add(length).ok_or("archive size overflow")?;
        if length > MAX_FILE || total > MAX_TOTAL {
            return Err("uncompressed package exceeds bounds".into());
        }
        if name == "SHA256SUMS" {
            if sums.replace(bytes).is_some() {
                return Err("duplicate checksums".into());
            }
        } else if files.insert(name, bytes).is_some() {
            return Err("duplicate package file".into());
        }
    }
    let prefix = prefix.ok_or("empty package")?;
    let version = prefix
        .strip_prefix("codex-wf-")
        .ok_or("invalid package root")?
        .to_string();
    semver::Version::parse(&version).map_err(|e| e.to_string())?;
    validate_files(&files)?;
    let commit = checksums(&sums.ok_or("SHA256SUMS missing")?, &files)?;
    Ok(VerifiedPackage {
        version,
        commit,
        files,
    })
}
