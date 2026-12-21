use sha2::{Digest, Sha256};

/// Stable lowercase SHA-256 for audit records and operation fingerprints.
pub(crate) fn sha256_hex(input: impl AsRef<[u8]>) -> String {
    hex(Sha256::digest(input))
}

/// Bound diagnostic memory independently of the size of an installed image.
pub(crate) fn file_sha256(path: &std::path::Path) -> anyhow::Result<String> {
    use std::io::Read;
    crate::reject_symlink(path)?;
    anyhow::ensure!(
        std::fs::metadata(path)?.is_file(),
        "expected a regular installation file"
    );
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 32768];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hex(hasher.finalize()))
}

fn hex(bytes: impl IntoIterator<Item = u8>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(64);
    for byte in bytes {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 0x0f) as usize] as char);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_preserves_standard_vectors_and_leading_zeroes() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }
}
