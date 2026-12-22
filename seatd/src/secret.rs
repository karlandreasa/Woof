//! Användarnas koder och lösenord. Sparas bara som hash (PBKDF2-HMAC-SHA256 med eget salt).

use crate::packets::to_hex;
use std::io::Read;

const ROUNDS: u32 = 200_000;

pub fn random_salt() -> anyhow::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(to_hex(&b))
}

pub fn hash(salt: &str, secret: &str) -> String {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(secret.as_bytes(), salt.as_bytes(), ROUNDS, &mut out);
    to_hex(&out)
}

/// Jämför utan att avbryta vid första skillnaden.
pub fn check(salt: &str, expected: &str, secret: &str) -> bool {
    let got = hash(salt, secret);
    got.len() == expected.len()
        && got
            .bytes()
            .zip(expected.bytes())
            .fold(0, |d, (a, b)| d | (a ^ b))
            == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_secret() {
        let salt = random_salt().unwrap();
        let h = hash(&salt, "9663");
        assert!(check(&salt, &h, "9663"));
        assert!(!check(&salt, &h, "9664") && !check(&salt, "", "9663"));
        assert_ne!(h, hash(&random_salt().unwrap(), "9663"));
    }
}
