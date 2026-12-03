use base64::{Engine, engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}};
use rand::RngCore;
use sha2::{Digest, Sha256};

pub const SESSION_COOKIE: &str = "fondasi_session";
/// Classic session (register auto-login). Mirrors Go `SessionTTL` (30d).
pub const SESSION_TTL_SECS: i64 = 30 * 24 * 3600;
/// Plain login: 24h. `remember=1`: 90d. Mirrors Go LoginPost.
pub const LOGIN_TTL_SECS: i64 = 24 * 3600;
pub const REMEMBER_TTL_SECS: i64 = 90 * 24 * 3600;

/// NewToken: 32 random bytes -> (raw base64url, sha256-base64). Mirrors fondasi.
pub fn new_token() -> (String, String) {
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    let raw = URL_SAFE_NO_PAD.encode(b);
    (raw.clone(), hash_token(&raw))
}

pub fn hash_token(raw: &str) -> String {
    STANDARD.encode(Sha256::digest(raw.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_unique_and_matching() {
        let (r1, h1) = new_token();
        assert!(!r1.is_empty() && !h1.is_empty());
        let (r2, _) = new_token();
        assert_ne!(r1, r2);
        assert_eq!(hash_token(&r1), h1);
    }
}
