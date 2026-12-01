use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{SaltString, rand_core::OsRng},
};

// Same as fondasi Go: m=65536 KiB, t=3, p=2, 16-byte salt, 32-byte key.
pub fn hash(password: &str) -> Result<String, String> {
    let params = argon2::Params::new(65536, 3, 2, Some(32)).map_err(|e| e.to_string())?;
    let a = Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let salt = SaltString::generate(&mut OsRng);
    a.hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// verify() never panics: a corrupt hash reads as false (mirrors fondasi).
pub fn verify(phc: &str, password: &str) -> bool {
    let parsed = match PasswordHash::new(phc) {
        Ok(p) => p,
        Err(_) => return false,
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_verify_roundtrip() {
        let h = hash("password123").unwrap();
        assert!(h.starts_with("$argon2id$v=19$m=65536,t=3,p=2$"));
        assert!(verify(&h, "password123"));
        assert!(!verify(&h, "wrong"));
        // random salt: same input yields different hashes
        assert_ne!(h, hash("password123").unwrap());
        assert!(!verify("not-a-phc", "password123"));
        assert!(!verify("$argon2id$v=19$m=1,t=1,p=1$salt", "x"));
        assert!(!verify("$argon2id$v=19$m=1,t=1,p=1$!!!$???", "x"));
    }
}
