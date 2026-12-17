use super::limits::{
    MAX_ENCODED_FILE_BYTES, MAX_ENCODED_TOTAL_BYTES, MAX_FILES, MAX_TOTAL_BYTES,
    MAX_TRANSPORT_BYTES,
};
use super::strict_json;
use super::{Manifest, Package};
use crate::package::canonical::canonical_json;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transport {
    manifest: Manifest,
    files: BTreeMap<String, String>,
}

pub(crate) fn encode_transport(pkg: &Package) -> Result<Vec<u8>, String> {
    let manifest_value = serde_json::to_value(&pkg.manifest)
        .map_err(|error| format!("cannot serialize package manifest: {error}"))?;
    let mut payloads = Map::new();
    for (path, bytes) in &pkg.files {
        payloads.insert(path.clone(), Value::String(STANDARD.encode(bytes)));
    }
    let mut root = Map::new();
    root.insert("manifest".to_owned(), manifest_value);
    root.insert("files".to_owned(), Value::Object(payloads));
    let text = canonical_json(&Value::Object(root))?;
    let bytes = text.into_bytes();
    if bytes.len() > MAX_TRANSPORT_BYTES {
        return Err("package transport exceeds 48 MiB limit".into());
    }
    Ok(bytes)
}

pub(crate) fn decode_transport(bytes: &[u8]) -> Result<Package, String> {
    if bytes.len() > MAX_TRANSPORT_BYTES {
        return Err("package transport exceeds 48 MiB limit".into());
    }
    let value = strict_json::parse(bytes)?;
    let transport: Transport = serde_json::from_value(value)
        .map_err(|error| format!("invalid package transport: {error}"))?;
    decode_transport_fields(transport)
}

fn decode_transport_fields(transport: Transport) -> Result<Package, String> {
    if transport.files.len() > MAX_FILES {
        return Err("package exceeds 512 file entries".into());
    }
    check_encoded_limits(&transport.files)?;
    let files = decode_payloads(transport.files)?;
    let package = Package {
        manifest: transport.manifest,
        files,
    };
    super::verify(&package)?;
    Ok(package)
}

fn check_encoded_limits(files: &BTreeMap<String, String>) -> Result<(), String> {
    let mut encoded_total = 0usize;
    for payload in files.values() {
        if payload.len() > MAX_ENCODED_FILE_BYTES {
            return Err("package payload exceeds 32 MiB expansion limit".into());
        }
        encoded_total = encoded_total
            .checked_add(payload.len())
            .ok_or_else(|| "package expansion limit overflow".to_owned())?;
        if encoded_total > MAX_ENCODED_TOTAL_BYTES {
            return Err("package expansion exceeds 32 MiB limit".into());
        }
    }
    Ok(())
}

fn decode_payloads(files: BTreeMap<String, String>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut decoded_files = BTreeMap::new();
    let mut decoded_total = 0usize;
    for (path, payload) in files {
        let decoded = STANDARD
            .decode(payload.as_bytes())
            .map_err(|error| format!("invalid base64 payload for {path}: {error}"))?;
        if STANDARD.encode(&decoded) != payload {
            return Err(format!("non-canonical base64 payload for {path}"));
        }
        decoded_total = decoded_total
            .checked_add(decoded.len())
            .ok_or_else(|| "package expansion limit overflow".to_owned())?;
        if decoded_total > MAX_TOTAL_BYTES {
            return Err("package expands beyond 32 MiB limit".into());
        }
        decoded_files.insert(path, decoded);
    }
    Ok(decoded_files)
}
