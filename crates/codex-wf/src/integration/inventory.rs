//! Offline inventory of the compiled, installed and observed integration surfaces.
use crate::commands::InstallPaths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, fs, io::Read, path::Path};

pub const SCHEMA_VERSION: u32 = 1;
pub const BUILD_ID: &str = concat!(env!("CARGO_PKG_NAME"), "@", env!("CARGO_PKG_VERSION"));
pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";
pub const MAX_OBSERVATION_BYTES: usize = 64 * 1024;
pub const MAX_OBSERVED_TOOLS: usize = 128;
const SUPPORTED_MCP_PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
const LEGACY_PREPARE: &str = "workflow_prepare";
const LEGACY_START: &str = "workflow_start";
const V2_RUN: &str = "workflow_run";
const V2_CONTROL: &str = "workflow_control";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceClassification {
    Legacy,
    #[serde(rename = "v2")]
    V2,
    Mixed,
    Incomplete,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProtocol {
    pub transport: String,
    pub mcp_version: String,
    pub surface: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledState {
    pub status: String,
    pub version: Option<String>,
    pub matches_compiled: bool,
    pub permission: String,
    pub binary_digest_matches: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // Independent wire capabilities can coexist.
pub struct ObservedCapabilities {
    pub prepare_start: bool,
    pub run_control: bool,
    pub wait: bool,
    pub result: bool,
    pub progress: Option<bool>,
    pub elicitation: Option<bool>,
    pub ui_declared: Option<bool>,
    pub ui_interaction_demonstrated: Option<bool>,
    pub visual_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedState {
    pub source: String,
    pub protocol_version: Option<String>,
    pub protocol_known: Option<bool>,
    pub server_version: Option<String>,
    pub tools: Vec<String>,
    pub duplicate_tools: Vec<String>,
    pub capabilities: ObservedCapabilities,
    pub classification: SurfaceClassification,
    pub warnings: Vec<String>,
}

impl ObservedState {
    #[must_use]
    pub fn unknown() -> Self {
        Self {
            source: "none".into(),
            protocol_version: None,
            protocol_known: None,
            server_version: None,
            tools: Vec::new(),
            duplicate_tools: Vec::new(),
            capabilities: ObservedCapabilities::default(),
            classification: SurfaceClassification::Unknown,
            warnings: vec!["observation_missing".into()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryComparison {
    pub observation_present: bool,
    pub protocol_matches_local: Option<bool>,
    pub missing_from_observed: Vec<String>,
    pub extra_in_observed: Vec<String>,
    pub classification: SurfaceClassification,
    pub visual_supported: bool,
}

impl Default for InventoryComparison {
    fn default() -> Self {
        Self {
            observation_present: false,
            protocol_matches_local: None,
            missing_from_observed: Vec::new(),
            extra_in_observed: Vec::new(),
            classification: SurfaceClassification::Unknown,
            visual_supported: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInventory {
    pub schema_version: u32,
    pub build_id: String,
    pub protocol: LocalProtocol,
    pub declared_tools: Vec<String>,
    pub installed: InstalledState,
    pub observed: ObservedState,
    pub comparison: InventoryComparison,
}

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileError {
    Missing,
    Denied,
    Unsafe,
    TooLarge,
    Io,
}

fn open_regular(path: &Path) -> Result<fs::File, FileError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(FileError::Missing);
        }
        Err(_) => return Err(FileError::Denied),
    };
    if !metadata.file_type().is_file() || wf_core::is_symlink_metadata(&metadata) {
        return Err(FileError::Unsafe);
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Linux O_NOFOLLOW and O_NONBLOCK protect against a last-moment
        // replacement with a symlink or a FIFO on supported x86_64 hosts.
        options.custom_flags(0o400_000 | 0o4_000);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT opens links/reparse points themselves.
        options.custom_flags(0x0020_0000);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(FileError::Missing);
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(FileError::Denied);
        }
        Err(_) => return Err(FileError::Unsafe),
    };
    let opened = file.metadata().map_err(|_| FileError::Denied)?;
    if !opened.file_type().is_file() || wf_core::is_symlink_metadata(&opened) {
        return Err(FileError::Unsafe);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.dev() != opened.dev() || metadata.ino() != opened.ino() {
            return Err(FileError::Unsafe);
        }
    }
    Ok(file)
}

fn bounded_read(reader: &mut impl Read, limit: usize) -> Result<Vec<u8>, FileError> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; READ_CHUNK_BYTES];
    loop {
        let remaining = limit.saturating_sub(bytes.len());
        let wanted = if remaining == 0 {
            1
        } else {
            remaining.min(buffer.len())
        };
        let read = reader
            .read(&mut buffer[..wanted])
            .map_err(|_| FileError::Io)?;
        if read == 0 {
            return Ok(bytes);
        }
        if bytes.len().saturating_add(read) > limit {
            return Err(FileError::TooLarge);
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
}

fn read_bounded_path(path: &Path, limit: usize) -> Result<Vec<u8>, FileError> {
    let mut file = open_regular(path)?;
    bounded_read(&mut file, limit)
}

fn streamed_sha256_path(path: &Path) -> Result<String, FileError> {
    use sha2::{Digest, Sha256};
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut file = open_regular(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; STREAM_CHUNK_BYTES];
    loop {
        let read = file.read(&mut buffer).map_err(|_| FileError::Io)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let mut encoded = String::with_capacity(64);
    for byte in hasher.finalize() {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    Ok(encoded)
}

fn running_executable_digest() -> Result<String, String> {
    let path =
        std::env::current_exe().map_err(|_| "compiled executable is unavailable".to_owned())?;
    streamed_sha256_path(&path).map_err(|_| "compiled executable is unreadable".to_owned())
}

fn build_id_with_digest(digest: &str) -> String {
    format!("{BUILD_ID}+sha256:{digest}")
}

fn sanitize_version(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 64
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'+'))
    {
        return None;
    }
    Some(raw.to_owned())
}

/// Read a bounded synthetic tools/list export without following links.
///
/// # Errors
/// Reports missing, linked, non-regular or oversized input files.
pub fn read_observation_file(path: &Path) -> Result<Vec<u8>, String> {
    read_bounded_path(path, MAX_OBSERVATION_BYTES).map_err(|error| match error {
        FileError::Missing | FileError::Denied => {
            "integration observation file is unavailable".to_owned()
        }
        FileError::Unsafe => "integration observation must be a regular non-linked file".to_owned(),
        FileError::TooLarge => "integration observation exceeds 64 KiB".to_owned(),
        FileError::Io => "integration observation is unreadable".to_owned(),
    })
}

/// Import a bounded synthetic tools/list observation and classify its surface.
///
/// # Errors
/// Reports invalid JSON, oversized input, invalid tool names or an absent tools list.
pub fn parse_observation(bytes: &[u8]) -> Result<ObservedState, String> {
    if bytes.len() > MAX_OBSERVATION_BYTES {
        return Err("integration observation exceeds 64 KiB".into());
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| "integration observation is not valid JSON".to_owned())?;
    let (protocol_version, server_version, tools_value, capabilities, interaction) = match &value {
        Value::Array(tools) => (None, None, tools, None, None),
        Value::Object(root) => {
            let (tools, scope) = match root.get("result") {
                Some(Value::Object(result)) => {
                    let tools = result
                        .get("tools")
                        .and_then(Value::as_array)
                        .or_else(|| root.get("tools").and_then(Value::as_array))
                        .ok_or_else(|| {
                            "integration observation must include a tools array".to_owned()
                        })?;
                    (tools, result)
                }
                Some(Value::Array(tools)) => (tools, root),
                Some(_) => {
                    return Err(
                        "integration observation result must be an object or tools array".into(),
                    );
                }
                None => {
                    let tools = root.get("tools").and_then(Value::as_array).ok_or_else(|| {
                        "integration observation must include a tools array".to_owned()
                    })?;
                    (tools, root)
                }
            };
            let lookup = |key: &str| scope.get(key).or_else(|| root.get(key));
            let protocol = lookup("protocolVersion")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let server = lookup("serverVersion")
                .and_then(Value::as_str)
                .or_else(|| {
                    lookup("serverInfo")
                        .and_then(|info| info.get("version"))
                        .and_then(Value::as_str)
                })
                .or_else(|| {
                    lookup("server")
                        .and_then(|info| info.get("version"))
                        .and_then(Value::as_str)
                })
                .map(str::to_owned);
            let capabilities = lookup("capabilities").and_then(Value::as_object);
            let interaction = lookup("interaction").and_then(Value::as_object);
            (protocol, server, tools, capabilities, interaction)
        }
        _ => return Err("integration observation must be an object or tools array".into()),
    };
    let protocol_version = checked_version(protocol_version)?;
    let server_version = checked_version(server_version)?;
    let (tools, duplicate_tools) = parse_tools(tools_value)?;
    let mut capabilities = observed_capabilities(&tools, capabilities, interaction);
    let protocol_known = protocol_version
        .as_deref()
        .map(|version| SUPPORTED_MCP_PROTOCOLS.contains(&version));
    let mut warnings = Vec::new();
    if protocol_version.is_none() {
        warnings.push("protocol_version_missing".into());
    }
    if protocol_known == Some(false) {
        warnings.push("unknown_protocol_version".into());
    }
    if !duplicate_tools.is_empty() {
        warnings.push("duplicate_tool_name".into());
    }
    let classification = if protocol_known == Some(false) {
        SurfaceClassification::Unknown
    } else {
        classify_surface(&tools, &duplicate_tools)
    };
    if classification == SurfaceClassification::Incomplete && warnings.is_empty() {
        warnings.push("incomplete_surface".into());
    }
    // Synthetic tools/list input can declare UI support but never proves it.
    capabilities.visual_supported = false;
    Ok(ObservedState {
        source: "synthetic-tools-list".into(),
        protocol_version,
        protocol_known,
        server_version,
        tools,
        duplicate_tools,
        capabilities,
        classification,
        warnings,
    })
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn observed_capabilities(
    tools: &[String],
    capabilities: Option<&serde_json::Map<String, Value>>,
    interaction: Option<&serde_json::Map<String, Value>>,
) -> ObservedCapabilities {
    let has = |name: &str| tools.iter().any(|tool| tool == name);
    let mut observed = ObservedCapabilities {
        prepare_start: has(LEGACY_PREPARE) && has(LEGACY_START),
        run_control: has(V2_RUN) && has(V2_CONTROL),
        wait: has("workflow_wait"),
        result: has("workflow_result"),
        ..ObservedCapabilities::default()
    };
    if let Some(capabilities) = capabilities {
        observed.progress = capabilities.get("progress").and_then(Value::as_bool);
        observed.elicitation = capabilities.get("elicitation").and_then(|value| {
            value
                .as_bool()
                .or_else(|| value.as_object().map(|object| !object.is_empty()))
        });
        if let Some(ui) = capabilities.get("ui") {
            observed.ui_declared = ui
                .as_bool()
                .or_else(|| ui.get("declared").and_then(Value::as_bool));
            observed.ui_interaction_demonstrated = ui
                .get("interactionDemonstrated")
                .and_then(Value::as_bool)
                .or_else(|| ui.get("interaction").and_then(Value::as_bool));
        }
    }
    if let Some(interaction) = interaction
        && let Some(demonstrated) = interaction.get("demonstrated").and_then(Value::as_bool)
    {
        observed.ui_interaction_demonstrated = Some(demonstrated);
    }
    observed
}

fn classify_surface(tools: &[String], duplicates: &[String]) -> SurfaceClassification {
    if !duplicates.is_empty() || tools.is_empty() {
        return SurfaceClassification::Incomplete;
    }
    let has = |name: &str| tools.iter().any(|tool| tool == name);
    let legacy_any = has(LEGACY_PREPARE) || has(LEGACY_START);
    let legacy_complete = has(LEGACY_PREPARE) && has(LEGACY_START);
    let v2_any = has(V2_RUN) || has(V2_CONTROL);
    let v2_complete = has(V2_RUN) && has(V2_CONTROL);
    if legacy_any && v2_any {
        if legacy_complete && v2_complete {
            SurfaceClassification::Mixed
        } else {
            SurfaceClassification::Incomplete
        }
    } else if legacy_complete {
        SurfaceClassification::Legacy
    } else if v2_complete {
        SurfaceClassification::V2
    } else {
        SurfaceClassification::Incomplete
    }
}

fn installed_state(paths: &InstallPaths, running_digest: Option<&str>) -> InstalledState {
    let manifest_path = paths.state_root.join("install.json");
    let bytes = match read_bounded_path(&manifest_path, MAX_MANIFEST_BYTES) {
        Ok(bytes) => bytes,
        Err(FileError::Missing) => {
            return InstalledState {
                status: "absent".into(),
                version: None,
                matches_compiled: false,
                permission: "missing".into(),
                binary_digest_matches: None,
            };
        }
        Err(_) => {
            return InstalledState {
                status: "unknown".into(),
                version: None,
                matches_compiled: false,
                permission: "denied".into(),
                binary_digest_matches: None,
            };
        }
    };
    let Ok(manifest) = serde_json::from_slice::<Value>(&bytes) else {
        return InstalledState {
            status: "unknown".into(),
            version: None,
            matches_compiled: false,
            permission: "ok".into(),
            binary_digest_matches: None,
        };
    };
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .and_then(sanitize_version);
    let version_matches = version.as_deref() == Some(env!("CARGO_PKG_VERSION"));
    let expected_hash = manifest.get("binary_hash").and_then(Value::as_str);
    let binary = paths.installed_binary();
    match streamed_sha256_path(&binary) {
        Ok(actual) => {
            let binary_digest_matches = expected_hash.map(|hash| hash == actual.as_str());
            let matches_compiled = version_matches
                && binary_digest_matches == Some(true)
                && running_digest.is_some_and(|running| actual.as_str() == running);
            InstalledState {
                status: if binary_digest_matches == Some(false) {
                    "unknown".into()
                } else {
                    "installed".into()
                },
                version,
                matches_compiled,
                permission: "ok".into(),
                binary_digest_matches,
            }
        }
        Err(FileError::Missing) => InstalledState {
            status: "unknown".into(),
            version,
            matches_compiled: false,
            permission: "missing".into(),
            binary_digest_matches: None,
        },
        Err(_) => InstalledState {
            status: "unknown".into(),
            version,
            matches_compiled: false,
            permission: "denied".into(),
            binary_digest_matches: None,
        },
    }
}

/// Build the offline inventory without reading environment values or emitting paths.
///
/// # Errors
/// Reports invalid or oversized synthetic tools/list data.
pub fn build_inventory(
    paths: &InstallPaths,
    observation: Option<&[u8]>,
) -> Result<IntegrationInventory, String> {
    let running_digest = running_executable_digest()?;
    let installed = installed_state(paths, Some(&running_digest));
    let declared_tools = crate::mcp::McpServer::declared_tool_names(false);
    let observed = match observation {
        Some(bytes) => parse_observation(bytes)?,
        None => ObservedState::unknown(),
    };
    let comparison = if observation.is_some() {
        let protocol_matches_local = observed
            .protocol_version
            .as_deref()
            .map(|version| version == MCP_PROTOCOL_VERSION);
        let declared: BTreeSet<&str> = declared_tools.iter().map(String::as_str).collect();
        let observed_set: BTreeSet<&str> = observed.tools.iter().map(String::as_str).collect();
        let missing_from_observed = declared
            .difference(&observed_set)
            .map(|name| (*name).to_owned())
            .collect();
        let extra_in_observed = observed_set
            .difference(&declared)
            .map(|name| (*name).to_owned())
            .collect();
        InventoryComparison {
            observation_present: true,
            protocol_matches_local,
            missing_from_observed,
            extra_in_observed,
            classification: observed.classification.clone(),
            visual_supported: observed.capabilities.visual_supported,
        }
    } else {
        InventoryComparison::default()
    };
    Ok(IntegrationInventory {
        schema_version: SCHEMA_VERSION,
        build_id: build_id_with_digest(&running_digest),
        protocol: LocalProtocol {
            transport: "stdio".into(),
            mcp_version: MCP_PROTOCOL_VERSION.into(),
            surface: "v2".into(),
        },
        declared_tools,
        installed,
        observed,
        comparison,
    })
}

fn checked_version(raw: Option<String>) -> Result<Option<String>, String> {
    raw.map(|value| {
        sanitize_version(&value).ok_or_else(|| "invalid version in observation".to_owned())
    })
    .transpose()
}

fn parse_tools(tools_value: &[Value]) -> Result<(Vec<String>, Vec<String>), String> {
    if tools_value.len() > MAX_OBSERVED_TOOLS {
        return Err(format!(
            "integration observation exceeds {MAX_OBSERVED_TOOLS} tools"
        ));
    }
    let mut tools = Vec::with_capacity(tools_value.len());
    for tool in tools_value {
        let name = match tool {
            Value::String(name) => name.as_str(),
            Value::Object(map) => map
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "every observed tool needs a string name".to_owned())?,
            _ => return Err("observed tools must be objects or strings".into()),
        };
        if !valid_tool_name(name) {
            return Err("observed tool name is invalid or exceeds 128 bytes".into());
        }
        tools.push(name.to_owned());
    }
    let mut seen = BTreeSet::new();
    let mut duplicate_tools = BTreeSet::new();
    for tool in &tools {
        if !seen.insert(tool.as_str()) {
            duplicate_tools.insert(tool.as_str());
        }
    }
    let duplicate_tools: Vec<String> = duplicate_tools.into_iter().map(str::to_owned).collect();
    Ok((tools, duplicate_tools))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Disposable filesystem fixtures and assertions only.

    use super::*;
    use std::io::{self, Read};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct GrowingReader {
        remaining: usize,
        delivered: AtomicUsize,
    }

    impl Read for GrowingReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.remaining == 0 {
                return Ok(0);
            }
            let count = buf.len().min(self.remaining).min(1024);
            buf[..count].fill(b'x');
            self.remaining -= count;
            self.delivered.fetch_add(count, Ordering::SeqCst);
            Ok(count)
        }
    }

    fn test_paths(dir: &tempfile::TempDir) -> InstallPaths {
        InstallPaths {
            codex_home: dir.path().join("codex"),
            state_root: dir.path().join("state"),
            executable: dir.path().join("current-exe"),
        }
    }

    fn write_manifest(paths: &InstallPaths, manifest: &Value) {
        fs::create_dir_all(&paths.state_root).unwrap();
        fs::write(
            paths.state_root.join("install.json"),
            serde_json::to_vec(manifest).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn bounded_read_caps_concurrent_growth_at_limit_plus_one() {
        let mut reader = GrowingReader {
            remaining: 1_000_000,
            delivered: AtomicUsize::new(0),
        };
        assert_eq!(bounded_read(&mut reader, 4096), Err(FileError::TooLarge));
        assert!(reader.delivered.load(Ordering::SeqCst) <= 4097);
    }

    #[test]
    fn streamed_sha256_matches_digest_for_large_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("payload.bin");
        let bytes: Vec<u8> = (0u8..251).cycle().take(200 * 1024).collect();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            streamed_sha256_path(&path).unwrap(),
            crate::commands::digest(&bytes)
        );
    }

    #[test]
    fn versions_with_paths_or_free_text_are_rejected() {
        assert_eq!(
            sanitize_version("1.2.3-beta.1+build.5").as_deref(),
            Some("1.2.3-beta.1+build.5")
        );
        assert_eq!(sanitize_version("/home/user/secret"), None);
        assert_eq!(sanitize_version("C:\\Users\\secret"), None);
        assert_eq!(sanitize_version("version one"), None);
        assert_eq!(sanitize_version(""), None);
        assert_eq!(sanitize_version(&"1".repeat(65)), None);
        let err = parse_observation(
            br#"{"protocolVersion":"/tmp/secret","tools":["workflow_run","workflow_control"]}"#,
        )
        .unwrap_err();
        assert!(!err.contains("secret"));
        let err = parse_observation(
            br#"{"protocolVersion":"2025-11-25","serverVersion":"C:\\secret\\codex","tools":["workflow_run","workflow_control"]}"#,
        )
        .unwrap_err();
        assert!(!err.contains("secret"));
    }

    #[test]
    fn manifest_version_with_path_is_not_emitted() {
        let dir = tempfile::tempdir().unwrap();
        let paths = test_paths(&dir);
        write_manifest(
            &paths,
            &serde_json::json!({
                "version": "/home/private/secret",
                "binary_hash": "deadbeef"
            }),
        );
        let installed = installed_state(&paths, None);
        assert_eq!(installed.version, None);
        assert_eq!(installed.binary_digest_matches, None);
        assert!(!installed.matches_compiled);
        let json = serde_json::to_string(&installed).unwrap();
        assert!(!json.contains("secret"));
        assert!(!json.contains("/home"));
    }

    #[test]
    fn installed_matches_compiled_requires_manifest_installed_and_running_digests() {
        let dir = tempfile::tempdir().unwrap();
        let paths = test_paths(&dir);
        fs::create_dir_all(paths.state_root.join("bin")).unwrap();
        let bytes = b"installed binary bytes";
        fs::write(paths.installed_binary(), bytes).unwrap();
        let hash = crate::commands::digest(bytes);
        write_manifest(
            &paths,
            &serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "binary_hash": hash
            }),
        );
        let matching = installed_state(&paths, Some(&hash));
        assert_eq!(matching.status, "installed");
        assert_eq!(matching.binary_digest_matches, Some(true));
        assert!(matching.matches_compiled);

        let other = crate::commands::digest(b"different running executable");
        let other_running = installed_state(&paths, Some(&other));
        assert_eq!(other_running.binary_digest_matches, Some(true));
        assert!(!other_running.matches_compiled);

        let unknown_running = installed_state(&paths, None);
        assert!(!unknown_running.matches_compiled);

        write_manifest(
            &paths,
            &serde_json::json!({"version": env!("CARGO_PKG_VERSION")}),
        );
        let missing_manifest_hash = installed_state(&paths, Some(&hash));
        assert_eq!(missing_manifest_hash.binary_digest_matches, None);
        assert!(!missing_manifest_hash.matches_compiled);

        write_manifest(
            &paths,
            &serde_json::json!({
                "version": "0.0.0-other",
                "binary_hash": hash
            }),
        );
        let version_mismatch = installed_state(&paths, Some(&hash));
        assert_eq!(version_mismatch.binary_digest_matches, Some(true));
        assert!(!version_mismatch.matches_compiled);

        write_manifest(
            &paths,
            &serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "binary_hash": hash
            }),
        );
        fs::remove_file(paths.installed_binary()).unwrap();
        let missing_binary = installed_state(&paths, Some(&hash));
        assert_eq!(missing_binary.binary_digest_matches, None);
        assert!(!missing_binary.matches_compiled);
    }

    #[test]
    fn parses_json_rpc_result_tools_and_classifies_v2() {
        let input = br#"{
            "jsonrpc": "2.0",
            "id": 7,
            "result": {
                "protocolVersion": "2025-06-18",
                "serverInfo": {"name": "fixture", "version": "2.1.0"},
                "tools": [
                    {"name": "workflow_run"},
                    {"name": "workflow_control"},
                    {"name": "workflow_wait"},
                    {"name": "workflow_result"}
                ]
            }
        }"#;
        let observed = parse_observation(input).unwrap();
        assert_eq!(observed.protocol_version.as_deref(), Some("2025-06-18"));
        assert_eq!(observed.server_version.as_deref(), Some("2.1.0"));
        assert_eq!(observed.classification, SurfaceClassification::V2);
        assert!(observed.capabilities.run_control);
        assert!(observed.capabilities.wait);
        assert!(observed.capabilities.result);
        assert_eq!(observed.protocol_known, Some(true));
    }

    #[test]
    fn synthetic_observation_never_proves_visual_support() {
        let input = br#"{
            "protocolVersion": "2025-11-25",
            "capabilities": {"ui": {"declared": true, "interactionDemonstrated": true}},
            "interaction": {"demonstrated": true},
            "tools": ["workflow_run", "workflow_control"]
        }"#;
        let observed = parse_observation(input).unwrap();
        assert_eq!(observed.capabilities.ui_declared, Some(true));
        assert!(!observed.capabilities.visual_supported);
    }

    #[test]
    fn build_id_derives_from_running_executable_digest() {
        let digest = running_executable_digest().unwrap();
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let id = build_id_with_digest(&digest);
        assert!(id.starts_with(BUILD_ID));
        assert!(id.contains(&digest));
    }

    #[test]
    fn read_observation_rejects_directories_links_and_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path().join("obs");
        fs::create_dir_all(&directory).unwrap();
        let err = read_observation_file(&directory).unwrap_err();
        assert!(err.contains("regular non-linked"));

        let oversized = dir.path().join("oversized.json");
        fs::write(&oversized, vec![b' '; MAX_OBSERVATION_BYTES + 1]).unwrap();
        let err = read_observation_file(&oversized).unwrap_err();
        assert!(err.contains("exceeds 64 KiB"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let target = dir.path().join("target.json");
            fs::write(&target, b"[]").unwrap();
            let link = dir.path().join("link.json");
            symlink(&target, &link).unwrap();
            let err = read_observation_file(&link).unwrap_err();
            assert!(err.contains("regular non-linked"));

            let socket = dir.path().join("observation.sock");
            let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let err = read_observation_file(&socket).unwrap_err();
            assert!(err.contains("regular non-linked"));
        }
    }

    #[test]
    fn manifest_rejects_special_or_linked_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = test_paths(&dir);
        fs::create_dir_all(paths.state_root.join("install.json")).unwrap();
        let state = installed_state(&paths, None);
        assert_eq!(state.status, "unknown");
        assert_eq!(state.version, None);
        assert!(!state.matches_compiled);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            fs::remove_dir(paths.state_root.join("install.json")).unwrap();
            let target = dir.path().join("real.json");
            fs::write(&target, br#"{"version":"0.1.0"}"#).unwrap();
            symlink(&target, paths.state_root.join("install.json")).unwrap();
            let state = installed_state(&paths, None);
            assert_eq!(state.status, "unknown");
            assert_eq!(state.version, None);
            assert!(!state.matches_compiled);
        }
    }
}
