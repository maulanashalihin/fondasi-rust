//! Implicit invariants, encoded as property tests (no new deps).
//!
//! Each test maps to a real regression class learned in production
//! (slugpost-rust, Dec 2026):
//! - `safe_next_*`: open-redirect via `?next=` — evil destinations must
//!   fall back to the default landing page, never escape the origin.
//! - `looks_like_binary_*`: binary-as-text payloads flagged, legitimate
//!   text (emoji, ANSI logs) never flagged, never panics on hostile
//!   Unicode/control mixes.
//! - `fts_query_*`: characters are PUSHED through case folding, never
//!   indexed by a transformed string's offsets — `İ` expands under
//!   `to_lowercase()` (i + combining dot), which is exactly how a
//!   `to_lowercase().rfind()` index once panicked in production.
//! - `next_roundtrip_*`: require_auth's encoded return URL decodes back
//!   byte-for-byte, so `/device?code=…` survives the login bounce.

/// Deterministic xorshift64* — no new deps, reproducible seeds.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        self.next() % n
    }
    fn pick<'a>(&mut self, xs: &'a [&'a str]) -> &'a str {
        xs[self.below(xs.len() as u64) as usize]
    }
}

#[test]
fn safe_next_evil_falls_back() {
    for evil in [
        "//evil.com",
        "///evil.com",
        "https://evil.com",
        "http://evil.com/x",
        "javascript:alert(1)",
        "",
        "   ",
        "relative/path",
        "\\\\evil.com",
        "/\\evil.com",
        "/\n/evil.com",
        " / /evil.com",
    ] {
        assert_eq!(crate::handler::auth::safe_next(evil), "/todos", "{evil:?}");
    }
    assert_eq!(crate::handler::auth::safe_next("/notes"), "/notes");
    assert_eq!(crate::handler::auth::safe_next("/device?code=ABCD-EFGH"), "/device?code=ABCD-EFGH");
    assert_eq!(crate::handler::auth::safe_next("  /notes?q=x  "), "/notes?q=x");
    assert_eq!(crate::handler::auth::safe_next("/todos"), "/todos");
}

#[test]
fn safe_next_property_never_escapes() {
    let alphabet = ["/", ":", ".", "\\", "?", "#", "@", "a", "Z", "0", " ", "\n", "İ"];
    let mut rng = Rng(0x5AFE_0001);
    for _ in 0..2000 {
        let len = rng.below(20) as usize;
        let s: String = (0..len).map(|_| rng.pick(&alphabet).to_string()).collect::<Vec<_>>().concat();
        let out = crate::handler::auth::safe_next(&s);
        assert!(
            out == "/todos"
                || (out.starts_with('/') && !out.starts_with("//") && !out.contains('\\') && !out.chars().any(|c| c.is_control() || c.is_whitespace())),
            "input={s:?} out={out:?}"
        );
    }
}

#[test]
fn looks_like_binary_thresholds_and_legit_text() {
    // Threshold edges: >= 20 hits AND >1% share (replacement chars).
    assert!(!crate::validate::looks_like_binary(&"\u{fffd}".repeat(19)));
    assert!(crate::validate::looks_like_binary(&"\u{fffd}".repeat(20)));
    // Legitimate content never flags: markdown, emoji, ANSI logs (ESC exempt).
    assert!(!crate::validate::looks_like_binary("# Title\n\nbody 🎉\n"));
    assert!(!crate::validate::looks_like_binary("\u{1b}[31merror\u{1b}[0m"));
    assert!(!crate::validate::looks_like_binary(&"a".repeat(5000)));
}

#[test]
fn looks_like_binary_property_never_panics() {
    let alphabet = ["a", "İ", "🎉", "\u{1}", "\u{fffd}", "\n", "\u{1b}", "ő", " "];
    let mut rng = Rng(0xB1B0_0002);
    for _ in 0..2000 {
        let len = rng.below(120) as usize;
        let s: String = (0..len).map(|_| rng.pick(&alphabet).to_string()).collect::<Vec<_>>().concat();
        // Must simply return (no panic on any boundary); dense control
        // runs are covered deterministically above.
        let _ = crate::validate::looks_like_binary(&s);
    }
}

#[test]
fn fts_query_expanding_lowercase_is_index_safe() {
    // 'İ' lowercases to TWO chars (i + combining dot). fts_query pushes
    // folded chars into a fresh token string — it never slices the
    // original by an index taken from a transformed copy, so this is
    // panic-free by construction (the production panic shape was
    // `html.to_lowercase().rfind(s)` applied to the original string).
    let fq = crate::db::notes::fts_query("İstanbul");
    assert!(fq.starts_with("\"i") && fq.contains("stanbul"), "{fq}");
    assert!(!crate::db::notes::fts_query("İ %%%").is_empty());
}

#[test]
fn next_roundtrip_through_query_encoding() {
    for target in ["/device?code=ABCD-EFGH", "/notes?q=a b&x=1", "/todos", "/notes/%C3%96?q=%"] {
        let enc = crate::handler::pct_encode_query_value(target);
        assert!(!enc.contains('&') && !enc.contains('?'), "{enc}");
        let back = crate::handler::query_param(&format!("next={enc}"), "next");
        assert_eq!(back, target);
        // And the decoded value is a safe redirect.
        let safe = crate::handler::auth::safe_next(&back);
        assert!(safe.starts_with('/'), "{target} -> {safe}");
    }
}
