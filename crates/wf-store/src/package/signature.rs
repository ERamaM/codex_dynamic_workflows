use ed25519_dalek::{Signature, VerifyingKey};

pub(crate) fn verify_ed25519(
    bytes: &[u8],
    key_hex: &str,
    signature_hex: &str,
) -> Result<(), String> {
    let key_bytes: [u8; 32] = decode_hex("public key", key_hex)?;
    let verifying_key = VerifyingKey::from_bytes(&key_bytes)
        .map_err(|error| format!("invalid Ed25519 public key: {error}"))?;
    let signature_bytes: [u8; 64] = decode_hex("signature", signature_hex)?;
    let signature = Signature::from_bytes(&signature_bytes);
    verifying_key
        .verify_strict(bytes, &signature)
        .map_err(|_| "Ed25519 package signature verification failed".to_owned())
}

fn decode_hex<const N: usize>(label: &str, text: &str) -> Result<[u8; N], String> {
    let expected = N * 2;
    if text.len() != expected {
        return Err(format!("{label} must be {expected} hex characters"));
    }
    let bytes = text.as_bytes();
    let mut output = [0u8; N];
    for (index, slot) in output.iter_mut().enumerate() {
        let high = hex_nibble(bytes[index * 2])
            .ok_or_else(|| format!("{label} contains non-hex characters"))?;
        let low = hex_nibble(bytes[index * 2 + 1])
            .ok_or_else(|| format!("{label} contains non-hex characters"))?;
        *slot = (high << 4) | low;
    }
    Ok(output)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
