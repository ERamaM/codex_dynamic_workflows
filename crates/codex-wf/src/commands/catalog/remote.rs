use super::MAX_PACKAGE_BYTES;
use std::{io::Read, time::Duration};

/// Built-in hosts allowed for opt-in https package fetches.
pub(super) const ALLOWED_HOSTS: &[&str] = &[
    "raw.githubusercontent.com",
    "github.com",
    "objects.githubusercontent.com",
    "codeload.github.com",
];

/// Fetch a package only from an allowlisted https host, with no redirects and a hard cap.
/// # Errors
/// Rejects disallowed URLs, download/size errors, checksum mismatches and invalid signatures.
pub(super) fn fetch_verified(
    url: &str,
    expected_sha256: &str,
    key_hex: &str,
    signature_hex: &str,
    extra_hosts: &[String],
) -> Result<Vec<u8>, String> {
    let host = validate_https_url(url, extra_hosts)?;
    if key_hex.trim().is_empty() || signature_hex.trim().is_empty() {
        return Err("remote package requires an ed25519 --key-hex and --signature-hex".into());
    }
    let bytes = fetch_bytes(url, &host)?;
    let actual = wf_store::package::digest(&bytes);
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(format!(
            "remote sha256 checksum mismatch: expected {expected_sha256}, got {actual}"
        ));
    }
    wf_store::package::verify_signature(&bytes, key_hex, signature_hex)
        .map_err(|error| format!("remote signature verification failed: {error}"))?;
    Ok(bytes)
}

/// Validate the opt-in remote URL policy without performing any network request.
/// # Errors
/// Rejects non-https schemes, credentials, ports, IP literals and non-allowlisted hosts.
pub(super) fn validate_https_url(url: &str, extra_hosts: &[String]) -> Result<String, String> {
    if url.contains(['?', '#', '\\']) {
        return Err("remote URL cannot contain queries, fragments or backslashes".into());
    }
    if url.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err("remote URL cannot contain whitespace".into());
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return Err("remote package URLs must use https:// (opt-in --remote)".into());
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err("remote URL host cannot include credentials".into());
    }
    let host = authority
        .strip_suffix(":443")
        .unwrap_or(authority)
        .to_ascii_lowercase();
    if authority.contains(':') && !authority.ends_with(":443") {
        return Err("remote URL ports other than 443 are not allowed".into());
    }
    validate_host(&host)?;
    let allowlisted = ALLOWED_HOSTS.contains(&host.as_str())
        || extra_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&host));
    if !allowlisted {
        return Err(format!("remote host is not in the https allowlist: {host}"));
    }
    if rest[authority_end..]
        .split(['/', '?'])
        .any(|segment| segment == ".." || segment.eq_ignore_ascii_case("%2e%2e"))
    {
        return Err("remote URL path cannot contain traversal".into());
    }
    Ok(host)
}

fn validate_host(host: &str) -> Result<(), String> {
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok()
        || host
            .bytes()
            .any(|byte| !(byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-'))
    {
        return Err(format!("invalid remote host: {host}"));
    }
    if host
        .split('.')
        .any(|label| label.is_empty() || label.starts_with('-') || label.ends_with('-'))
    {
        return Err(format!("invalid remote host: {host}"));
    }
    Ok(())
}

fn fetch_bytes(url: &str, host: &str) -> Result<Vec<u8>, String> {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .build();
    let agent: ureq::Agent = config.into();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|_| format!("remote fetch from {host} failed"))?;
    let status = response.status();
    if status.is_redirection() {
        return Err("remote redirects are not allowed".into());
    }
    if !status.is_success() {
        return Err(format!("remote HTTP status {}", status.as_u16()));
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("remote package read failed: {error}"))?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err("remote package exceeds 32 MiB".into());
    }
    Ok(bytes)
}
