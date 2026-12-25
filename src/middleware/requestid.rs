/// Request ID: honor an incoming X-Request-ID (cross-service tracing),
/// generate one when empty. Always echoed on the response (by the
/// request-id middleware in handler.rs).
pub use crate::config::AccessLogMode;

pub fn resolve_id(incoming: Option<&str>) -> String {
    match incoming {
        Some(v) if !v.is_empty() => v.to_string(),
        _ => new_id(),
    }
}

pub fn new_id() -> String {
    use rand::RngCore;
    // Table hex, ONE allocation: the old version did 8x format! + collect
    // (9 allocations) on every request — this runs on the hot path.
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut b = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut b);
    let mut s = String::with_capacity(16);
    for x in b {
        s.push(HEX[(x >> 4) as usize] as char);
        s.push(HEX[(x & 15) as usize] as char);
    }
    s
}

/// Access log config: `mode` selects the stream (`errors` = only 4xx/5xx),
/// `trust_proxy` decides whether `CF-Connecting-IP` / `X-Forwarded-For`
/// may supply the logged `client_ip`.
#[derive(Clone, Copy)]
pub struct AccessLog {
    pub mode: AccessLogMode,
    pub trust_proxy: bool,
}

/// True when this response should emit an access line.
pub fn should_log(mode: AccessLogMode, status: u16) -> bool {
    match mode {
        AccessLogMode::On => true,
        AccessLogMode::Off => false,
        AccessLogMode::Errors => status >= 400,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_log_modes() {
        assert!(should_log(AccessLogMode::On, 200));
        assert!(should_log(AccessLogMode::On, 500));
        assert!(!should_log(AccessLogMode::Off, 200));
        assert!(!should_log(AccessLogMode::Off, 500));
        assert!(!should_log(AccessLogMode::Errors, 200));
        assert!(!should_log(AccessLogMode::Errors, 301));
        assert!(should_log(AccessLogMode::Errors, 400));
        assert!(should_log(AccessLogMode::Errors, 429));
        assert!(should_log(AccessLogMode::Errors, 500));
    }

    #[test]
    fn resolve_id_echoes_or_generates() {
        assert_eq!(resolve_id(Some("abc-123")).as_str(), "abc-123");
        assert!(!resolve_id(None).is_empty());
        assert!(!resolve_id(Some("")).is_empty());
        assert_ne!(resolve_id(None), resolve_id(None));
    }
}
