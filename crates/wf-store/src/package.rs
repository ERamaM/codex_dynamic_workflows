//! Deterministic local workflow package transport, validation and trust checks.

mod canonical;
mod limits;
mod local;
mod signature;
mod strict_json;
mod transport;
mod validate;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// A workflow package manifest (manifest v1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub manifest_version: u32,
    pub namespace: String,
    pub name: String,
    pub version: String,
    pub min_engine: String,
    pub entry: String,
    pub files: BTreeMap<String, String>,
    pub args_schema: Value,
    pub capabilities: Vec<String>,
    pub sandbox: String,
    pub provenance: String,
    pub dependencies: BTreeMap<String, String>,
    pub license: String,
    pub description: String,
    pub tags: Vec<String>,
    pub example: Value,
}

/// A workflow package with its manifest and raw file payloads.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub manifest: Manifest,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// Reads a `.wfpkg` file or a local package directory containing `manifest.json`.
///
/// # Errors
/// Reports unreadable paths, links, hardlinks, reparse points, malformed
/// manifests, transport limits and validation failures.
pub fn read(path: &Path) -> Result<Package, String> {
    local::read_package(path)
}

/// Encodes a package as canonical, uncompressed JSON with base64 payloads.
///
/// # Errors
/// Rejects invalid packages, serialization failures and size limits.
pub fn encode(pkg: &Package) -> Result<Vec<u8>, String> {
    verify(pkg)?;
    transport::encode_transport(pkg)
}

/// Decodes an uncompressed `.wfpkg` byte transport using strict JSON rules.
///
/// # Errors
/// Rejects malformed JSON, duplicate keys, unknown fields, invalid base64,
/// non-canonical payload encodings, size limits and invalid packages.
pub fn decode(bytes: &[u8]) -> Result<Package, String> {
    transport::decode_transport(bytes)
}

/// Validates manifest fields, paths, versions, sandbox and payload hashes.
///
/// # Errors
/// Reports the first validation failure with a deterministic reason.
pub fn verify(pkg: &Package) -> Result<(), String> {
    validate::verify_package(pkg)
}

/// Returns the lowercase SHA-256 hex digest of `bytes`.
#[must_use]
pub fn digest(bytes: &[u8]) -> String {
    canonical::sha256_hex(bytes)
}

/// Verifies an `Ed25519` signature over raw package bytes with an external key.
///
/// # Errors
/// Rejects malformed hex, invalid public keys or signatures, and bad signatures.
pub fn verify_signature(bytes: &[u8], key_hex: &str, signature_hex: &str) -> Result<(), String> {
    signature::verify_ed25519(bytes, key_hex, signature_hex)
}
