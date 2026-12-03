//! Form validation (mirrors fondasi Go internal/validate).
//! Shape checks only — handlers still hit the DB; wrong credentials stay a
//! top-level error so login never leaks which field failed.
use std::collections::HashMap;

/// Field name -> message. Empty map = no errors.
pub type Errors = HashMap<String, String>;

fn add(e: &mut Errors, field: &str, msg: &str) {
    if msg.is_empty() {
        return;
    }
    e.entry(field.to_string()).or_insert_with(|| msg.to_string());
}

pub fn get<'a>(e: &'a Errors, field: &str) -> &'a str {
    e.get(field).map(String::as_str).unwrap_or("")
}

/// Non-blank check (whitespace-only is empty).
pub fn required(v: &str) -> bool {
    !v.trim().is_empty()
}

/// Pragmatic format check, not RFC-complete. Handlers still look up the DB;
/// this only catches typos early.
pub fn is_email(v: &str) -> bool {
    let v = v.trim();
    if v.len() < 3 || v.len() > 254 || v.contains(' ') {
        return false;
    }
    let Some(at) = v.rfind('@') else { return false };
    if at < 1 || at == v.len() - 1 {
        return false;
    }
    let rest = &v[at + 1..];
    let Some(dot) = rest.rfind('.') else { return false };
    dot > 0 && dot < rest.len() - 1
}

pub fn min_len(v: &str, n: usize) -> bool {
    v.trim().chars().count() >= n
}

pub fn max_len(v: &str, n: usize) -> bool {
    v.chars().count() <= n
}

/// Register form. Messages keep legacy substrings ("email required",
/// "password min 8") so existing tests and UX copy keep matching.
pub fn register(email: &str, password: &str) -> Errors {
    let mut e = Errors::new();
    if !required(email) {
        add(&mut e, "email", "email required");
    } else if !max_len(email, 254) {
        add(&mut e, "email", "email too long (max 254)");
    } else if !is_email(email) {
        add(&mut e, "email", "email invalid");
    }
    if !required(password) {
        add(&mut e, "password", "password required");
    } else if !min_len(password, 8) {
        add(&mut e, "password", "password min 8");
    } else if !max_len(password, 200) {
        add(&mut e, "password", "password too long (max 200)");
    }
    e
}

/// Login shape check. Wrong credentials stay top-level ("wrong email or
/// password") to avoid leaking which field failed.
pub fn login_format(email: &str, password: &str) -> Errors {
    let mut e = Errors::new();
    if !required(email) {
        add(&mut e, "email", "email required");
    } else if !is_email(email) {
        add(&mut e, "email", "email invalid");
    }
    if !required(password) {
        add(&mut e, "password", "password required");
    }
    e
}

/// Reset/new password + token presence.
pub fn password_change(token: &str, password: &str) -> Errors {
    let mut e = Errors::new();
    if !required(token) {
        add(&mut e, "token", "invalid token/password");
    }
    if !required(password) {
        add(&mut e, "password", "password required");
    } else if !min_len(password, 8) {
        add(&mut e, "password", "password min 8");
    } else if !max_len(password, 200) {
        add(&mut e, "password", "password too long (max 200)");
    }
    e
}

/// Todo title (max 200, like Go).
pub fn todo(title: &str) -> Errors {
    let mut e = Errors::new();
    if !required(title) {
        add(&mut e, "title", "title required");
    } else if !max_len(title, 200) {
        add(&mut e, "title", "title too long (max 200)");
    }
    e
}

/// Note title + optional body (max 5000).
pub fn note(title: &str, body: &str) -> Errors {
    let mut e = Errors::new();
    if !required(title) {
        add(&mut e, "title", "title required");
    } else if !max_len(title, 200) {
        add(&mut e, "title", "title too long (max 200)");
    }
    if !max_len(body, 5000) {
        add(&mut e, "body", "body too long (max 5000)");
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_format() {
        for v in ["a@t.id", "e2e@t.id", "user+tag@example.com"] {
            assert!(is_email(v), "{v} must be valid");
        }
        for v in ["", "nope", "a@", "@t.id", "a@t", "a @t.id", "a@t .id"] {
            assert!(!is_email(v), "{v} must be invalid");
        }
    }

    #[test]
    fn register_flags_both_fields() {
        assert!(register("e2e@t.id", "password123").is_empty());
        let e = register("", "short");
        assert!(!get(&e, "email").is_empty());
        assert!(get(&e, "password").contains("password min 8"), "{e:?}");
        let e = register("not-an-email", "password123");
        assert!(get(&e, "email").contains("invalid"), "{e:?}");
    }

    #[test]
    fn login_format_shape_only() {
        assert!(login_format("e2e@t.id", "x").is_empty());
        let e = login_format("bad", "");
        assert!(!get(&e, "email").is_empty() && !get(&e, "password").is_empty());
    }

    #[test]
    fn todo_and_note_limits() {
        assert!(!get(&todo(""), "title").is_empty());
        assert!(get(&todo(&"x".repeat(201)), "title").contains("too long"));
        assert!(!get(&note("", ""), "title").is_empty());
        assert!(!get(&note("ok", &"x".repeat(5001)), "body").is_empty());
    }

    #[test]
    fn edge_branches() {
        // add(): empty message and nil-map are silent no-ops
        let mut e = Errors::new();
        add(&mut e, "f", "");
        assert!(e.is_empty());
        // register edges
        assert!(get(&register("e2e@t.id", ""), "password").contains("required"));
        assert!(get(&register("e2e@t.id", &"x".repeat(201)), "password").contains("too long"));
        assert!(get(&register(&format!("{}@t.id", "a".repeat(250)), "password123"), "email").contains("too long"));
        assert!(get(&login_format("", "x"), "email").contains("required"));
        // password_change branches
        assert!(password_change("tok", "password123").is_empty());
        let e = password_change("tok", "");
        assert!(get(&e, "password").contains("required"));
        let e = password_change("tok", &"x".repeat(201));
        assert!(get(&e, "password").contains("too long"));
        // note title too long (body covered elsewhere)
        assert!(get(&note(&"y".repeat(201), "b"), "title").contains("too long"));
    }

    #[test]
    fn helpers() {
        assert!(required(" x ") && !required("   "));
        assert!(min_len("12345678", 8) && !min_len("1234567", 8));
        assert!(max_len(&"x".repeat(200), 200) && !max_len(&"x".repeat(201), 200));
        let e = password_change("", "short");
        assert!(!get(&e, "token").is_empty() && get(&e, "password").contains("min 8"));
    }
}
