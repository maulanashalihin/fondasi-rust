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
    } else if looks_like_binary(title) {
        add(&mut e, "title", "title appears to be binary data, not text");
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
    } else if looks_like_binary(title) {
        add(&mut e, "title", "title appears to be binary data, not text");
    }
    if !max_len(body, 5000) {
        add(&mut e, "body", "body too long (max 5000)");
    } else if looks_like_binary(body) {
        add(&mut e, "body", "body appears to be binary data, not text");
    }
    e
}

/// Deterministic binary-payload check (no AI): user text whose "body" is
/// a file's raw bytes (images-as-text abuse: a PNG submitted as a note)
/// carries a heavy load of control characters and/or U+FFFD replacement
/// chars from lossy decoding. Legitimate text — markdown, emoji,
/// ANSI-colored logs — has essentially none: ESC is exempt (color
/// codes), and both signals need >= 20 hits plus a 1% (replacement) /
/// 5% (control) share of the whole body. Ported from slugpost-rust,
/// where this flagged real production abuse (Dec 2026).
pub fn looks_like_binary(content: &str) -> bool {
    let (mut ctrl, mut repl, mut n) = (0usize, 0usize, 0usize);
    for c in content.chars() {
        n += 1;
        if c == '\u{fffd}' {
            repl += 1;
        } else if (c < '\u{20}' && !matches!(c, '\n' | '\r' | '\t' | '\u{1b}')) || c == '\u{7f}' {
            ctrl += 1;
        }
    }
    (repl >= 20 && repl * 100 > n) || (ctrl >= 20 && ctrl * 20 > n)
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
    fn binary_payloads_flagged() {
        // Lossy-decoded bytes: dense U+FFFD + control chars.
        let latin1: String = (0..300).map(|i| if i % 3 == 0 { '\u{fffd}' } else { (i % 31) as u8 as char }).collect();
        assert!(looks_like_binary(&latin1));
        assert!(get(&note("ok", &latin1), "body").contains("binary"));
        let ctrl_title = "\u{1}".repeat(100);
        assert!(get(&todo(&ctrl_title), "title").contains("binary"), "{:?}", todo(&ctrl_title));
        // Legit text, emoji, and ANSI-colored logs pass (ESC exempt).
        assert!(!looks_like_binary("# Roadmap\n\n- ship it 🎉\n```sh\ncargo test\n```"));
        assert!(!looks_like_binary("\u{1b}[31merror\u{1b}[0m: something failed"));
        assert!(!looks_like_binary(""));
        assert!(!looks_like_binary("short"));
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
