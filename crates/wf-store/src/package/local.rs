use super::limits::{MAX_FILES, MAX_MANIFEST_BYTES, MAX_TOTAL_BYTES, MAX_TRANSPORT_BYTES};
use super::strict_json;
use super::validate::validate_manifest_structure;
use super::{Manifest, Package};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub(crate) fn read_package(path: &Path) -> Result<Package, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect package path {}: {error}", path.display()))?;
    if is_link_or_reparse(&metadata) {
        return Err(format!(
            "package path cannot be a link or reparse point: {}",
            path.display()
        ));
    }
    if metadata.is_dir() {
        read_directory(path)
    } else if metadata.is_file() {
        let bytes = read_regular_file(path, MAX_TRANSPORT_BYTES, "package file")?;
        super::decode(&bytes)
    } else {
        Err(format!(
            "package path must be a regular file or directory: {}",
            path.display()
        ))
    }
}

fn read_directory(root: &Path) -> Result<Package, String> {
    let manifest_path = root.join("manifest.json");
    let manifest_bytes =
        read_regular_file(&manifest_path, MAX_MANIFEST_BYTES, "package manifest.json")?;
    let value = strict_json::parse(&manifest_bytes)?;
    let manifest: Manifest = serde_json::from_value(value)
        .map_err(|error| format!("invalid package manifest: {error}"))?;
    validate_manifest_structure(&manifest)?;
    let actual = collect_directory_entries(root)?;
    compare_entries(&manifest, &actual)?;
    let files = read_directory_files(&manifest, actual)?;
    let package = Package { manifest, files };
    super::verify(&package)?;
    Ok(package)
}

fn collect_directory_entries(root: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut actual = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = fs::read_dir(&directory).map_err(|error| {
            format!(
                "cannot read package directory {}: {error}",
                directory.display()
            )
        })?;
        for entry in entries {
            let entry =
                entry.map_err(|error| format!("cannot read package directory entry: {error}"))?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| {
                format!("cannot inspect package entry {}: {error}", path.display())
            })?;
            if is_link_or_reparse(&metadata) {
                return Err(format!(
                    "package directory cannot contain links or reparse points: {}",
                    path.display()
                ));
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                let relative = relative_key(root, &path)?;
                if relative == "manifest.json" {
                    continue;
                }
                if actual.insert(relative, path).is_some() {
                    return Err("duplicate package directory entry".into());
                }
                if actual.len() > MAX_FILES {
                    return Err("package directory exceeds 512 file entries".into());
                }
            } else {
                return Err(format!(
                    "package directory contains an unsupported entry: {}",
                    path.display()
                ));
            }
        }
    }
    Ok(actual)
}

fn relative_key(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "package entry escapes its root".to_owned())?;
    let mut parts = Vec::new();
    for component in relative.components() {
        let Component::Normal(value) = component else {
            return Err("package entry has an invalid path component".into());
        };
        let value = value
            .to_str()
            .ok_or_else(|| "package entry path is not valid UTF-8".to_owned())?;
        parts.push(value);
    }
    if parts.is_empty() {
        return Err("package entry path is empty".into());
    }
    Ok(parts.join("/"))
}

fn compare_entries(manifest: &Manifest, actual: &BTreeMap<String, PathBuf>) -> Result<(), String> {
    for key in manifest.files.keys() {
        if !actual.contains_key(key) {
            if let Some(actual_key) = actual
                .keys()
                .find(|candidate| candidate.eq_ignore_ascii_case(key))
            {
                return Err(format!(
                    "case-colliding package path: manifest has {key} but directory has {actual_key}"
                ));
            }
            return Err(format!("package manifest lists missing file: {key}"));
        }
    }
    for key in actual.keys() {
        if !manifest.files.contains_key(key) {
            if let Some(manifest_key) = manifest
                .files
                .keys()
                .find(|candidate| candidate.eq_ignore_ascii_case(key))
            {
                return Err(format!(
                    "case-colliding package path: {key} has same case as {manifest_key}"
                ));
            }
            return Err(format!("package directory contains unlisted file: {key}"));
        }
    }
    Ok(())
}

fn read_directory_files(
    manifest: &Manifest,
    actual: BTreeMap<String, PathBuf>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    for (key, path) in actual {
        if !manifest.files.contains_key(&key) {
            continue;
        }
        let remaining = MAX_TOTAL_BYTES.saturating_sub(total);
        let budget =
            u64::try_from(remaining).map_err(|_| "package size limit overflow".to_owned())?;
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect package file {key}: {error}"))?;
        if metadata.len() > budget {
            return Err("package expands beyond 32 MiB limit".into());
        }
        let bytes = read_regular_file(&path, remaining, &format!("package file {key}"))?;
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| "package size overflow".to_owned())?;
        if total > MAX_TOTAL_BYTES {
            return Err("package expands beyond 32 MiB limit".into());
        }
        files.insert(key, bytes);
    }
    Ok(files)
}

fn read_regular_file(path: &Path, limit: usize, label: &str) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
    if is_link_or_reparse(&metadata) {
        return Err(format!("{label} cannot be a link or reparse point"));
    }
    if !metadata.is_file() {
        return Err(format!("{label} must be a regular file"));
    }
    let budget = u64::try_from(limit).map_err(|_| format!("{label} size limit overflow"))?;
    if metadata.len() > budget {
        return Err(format!("{label} exceeds {limit} byte limit"));
    }
    let file = fs::File::open(path)
        .map_err(|error| format!("cannot open {label} {}: {error}", path.display()))?;
    check_not_hardlink(&file, label)?;
    let mut limited = file.take(budget.saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {label} {}: {error}", path.display()))?;
    if bytes.len() > limit {
        return Err(format!("{label} exceeds {limit} byte limit"));
    }
    Ok(bytes)
}

fn is_link_or_reparse(metadata: &fs::Metadata) -> bool {
    if wf_core::is_symlink_metadata(metadata) {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn check_not_hardlink(file: &fs::File, label: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file
            .metadata()
            .map_err(|error| format!("cannot inspect {label}: {error}"))?;
        if metadata.nlink() > 1 {
            return Err(format!("{label} cannot be a hard link"));
        }
    }
    #[cfg(windows)]
    {
        let information = winapi_util::file::information(file)
            .map_err(|error| format!("cannot inspect {label}: {error}"))?;
        if information.number_of_links() > 1 {
            return Err(format!("{label} cannot be a hard link"));
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, label);
    }
    Ok(())
}
