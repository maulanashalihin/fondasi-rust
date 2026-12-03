use std::env;

/// Per-request access log mode. `errors` keeps prod quiet behind a proxy
/// while failures (4xx/5xx) stay visible. Old boolean values keep working
/// (`1/true/yes/on` → On, anything else non-empty → Off), so pre-tri-state
/// `.env` files (and the Go port, which only knows on/off) degrade to Off
/// instead of breaking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessLogMode {
    On,
    Off,
    Errors,
}

impl AccessLogMode {
    pub fn parse(s: &str) -> Self {
        match s.to_lowercase().trim() {
            "errors" | "error" => Self::Errors,
            "1" | "true" | "yes" | "on" => Self::On,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone)]
// allow(dead_code): email fields are used in phases 3-4 (mail + verify).
#[allow(dead_code)]
pub struct Config {
    pub port: String,
    pub db_path: String,
    pub base_url: String,
    pub env: String,
    pub email_driver: String,
    pub from_email: String,
    pub smtp_url: String,
    pub resend_key: String,
    pub cf_token: String,
    pub cf_account_id: String,
    pub require_email_verification: bool,
    /// Per-request access log. Default on (Rails/Laravel behavior);
    /// `false` = silence, `errors` = only 4xx/5xx (quiet prod behind a proxy).
    pub access_log: AccessLogMode,
    /// Tracing verbosity (`error|warn|info|debug|trace`, full EnvFilter
    /// directives allowed, e.g. `fondasi_rust=debug`). `RUST_LOG`, when set,
    /// overrides this — same contract the Go port will read as `LOG_LEVEL`.
    pub log_level: String,
    /// Trust proxy headers (`CF-Connecting-IP`, `X-Forwarded-For`) for IP
    /// detection (rate limit). Set TRUST_PROXY=true when behind Cloudflare
    /// or Caddy on the same host. Default false: headers are spoofable on
    /// direct hits, so only the peer address is used.
    pub trust_proxy: bool,
}

fn get(k: &str, def: &str) -> String {
    env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| def.to_string())
}

fn get_bool(k: &str, def: bool) -> bool {
    match env::var(k) {
        Ok(v) if !v.is_empty() => matches!(v.to_lowercase().trim(), "1" | "true" | "yes" | "on"),
        _ => def,
    }
}

impl Config {
    pub fn load() -> Self {
        Self {
            port: get("PORT", "8081"),
            db_path: get("DB_PATH", "./data/app.db"),
            base_url: get("BASE_URL", "http://localhost:8081"),
            env: get("APP_ENV", "dev"),
            email_driver: get("EMAIL_DRIVER", "log"),
            from_email: get("FROM_EMAIL", "noreply@example.com"),
            smtp_url: get("SMTP_URL", ""),
            resend_key: get("RESEND_API_KEY", ""),
            cf_token: get("CF_API_TOKEN", ""),
            cf_account_id: get("CF_ACCOUNT_ID", ""),
            require_email_verification: get_bool("REQUIRE_EMAIL_VERIFICATION", true),
            access_log: match env::var("ACCESS_LOG") {
                Ok(v) if !v.is_empty() => AccessLogMode::parse(&v),
                _ => AccessLogMode::On,
            },
            log_level: get("LOG_LEVEL", "info"),
            trust_proxy: get_bool("TRUST_PROXY", false),
        }
    }

    pub fn is_dev(&self) -> bool {
        self.env != "prod"
    }

    /// Mirror fondasi Go Validate(): refuse to boot in footgun configs.
    pub fn validate(&self) -> Result<(), String> {
        if self.env == "prod" && self.email_driver == "log" {
            return Err("refusing to boot: APP_ENV=prod with EMAIL_DRIVER=log drops all outgoing mail (password resets go nowhere) — set EMAIL_DRIVER to smtp, resend, or cloudflare".to_string());
        }
        if self.env == "prod"
            && (self.base_url.is_empty() || self.base_url == "http://localhost:8081")
        {
            return Err("refusing to boot: APP_ENV=prod needs a real https BASE_URL".to_string());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Cargo runs tests in parallel threads and process env is global:
    // every env-mutating test below must hold this lock and restore vars.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn saved(key: &str) -> Option<String> {
        env::var(key).ok()
    }

    fn restore(key: &str, val: Option<String>) {
        match val {
            Some(v) => env::set_var(key, v),
            None => env::remove_var(key),
        }
    }

    fn test_cfg(env_name: &str, driver: &str, base_url: &str) -> Config {
        Config {
            port: "8081".into(),
            db_path: "./data/app.db".into(),
            base_url: base_url.into(),
            env: env_name.into(),
            email_driver: driver.into(),
            from_email: "noreply@example.com".into(),
            smtp_url: "".into(),
            resend_key: "".into(),
            cf_token: "".into(),
            cf_account_id: "".into(),
            require_email_verification: true,
            access_log: AccessLogMode::On,
            log_level: "info".into(),
            trust_proxy: false,
        }
    }

    #[test]
    fn get_bool_truthy_values() {
        let _guard = lock();
        let key = "FONDASI_TEST_GET_BOOL";
        let prev = saved(key);
        for v in ["1", "true", "TRUE", "True", "yes", "YES", "on", "On", "  yes  "] {
            env::set_var(key, v);
            assert!(get_bool(key, false), "expected truthy for {v:?}");
        }
        restore(key, prev);
    }

    #[test]
    fn get_bool_falsy_and_default_values() {
        let _guard = lock();
        let key = "FONDASI_TEST_GET_BOOL";
        let prev = saved(key);
        // Non-empty but not truthy -> false, even when the default is true.
        for v in ["0", "false", "FALSE", "no", "off", "OFF", "maybe", "2", "trueish"] {
            env::set_var(key, v);
            assert!(!get_bool(key, true), "expected falsy for {v:?}");
            assert!(!get_bool(key, false), "expected falsy for {v:?}");
        }
        // Empty and unset fall back to the default.
        env::set_var(key, "");
        assert!(get_bool(key, true));
        assert!(!get_bool(key, false));
        env::remove_var(key);
        assert!(get_bool(key, true));
        assert!(!get_bool(key, false));
        restore(key, prev);
    }

    #[test]
    fn load_reads_env_and_defaults() {
        let _guard = lock();
        let keys = ["PORT", "DB_PATH", "BASE_URL", "APP_ENV", "EMAIL_DRIVER", "REQUIRE_EMAIL_VERIFICATION", "ACCESS_LOG", "LOG_LEVEL", "TRUST_PROXY"];
        let prev: Vec<(String, Option<String>)> =
            keys.iter().map(|k| (k.to_string(), saved(k))).collect();
        env::set_var("PORT", "9999");
        env::set_var("DB_PATH", "/tmp/x.db");
        env::set_var("BASE_URL", "https://example.com");
        env::set_var("APP_ENV", "prod");
        env::set_var("EMAIL_DRIVER", "smtp");
        env::set_var("REQUIRE_EMAIL_VERIFICATION", "false");
        env::set_var("ACCESS_LOG", "false");
        env::set_var("LOG_LEVEL", "warn");
        env::set_var("TRUST_PROXY", "true");
        let cfg = Config::load();
        assert_eq!(cfg.port, "9999");
        assert_eq!(cfg.db_path, "/tmp/x.db");
        assert_eq!(cfg.base_url, "https://example.com");
        assert_eq!(cfg.env, "prod");
        assert_eq!(cfg.email_driver, "smtp");
        assert!(!cfg.require_email_verification);
        assert_eq!(cfg.access_log, AccessLogMode::Off);
        assert_eq!(cfg.log_level, "warn");
        assert!(cfg.trust_proxy);
        // Empty values fall back to defaults.
        env::set_var("PORT", "");
        env::remove_var("REQUIRE_EMAIL_VERIFICATION");
        env::remove_var("ACCESS_LOG");
        env::remove_var("LOG_LEVEL");
        let cfg = Config::load();
        assert_eq!(cfg.port, "8081");
        assert!(cfg.require_email_verification);
        assert_eq!(cfg.access_log, AccessLogMode::On);
        assert_eq!(cfg.log_level, "info");
        for (k, v) in prev {
            restore(&k, v);
        }
    }

    #[test]
    fn access_log_mode_parse() {
        assert_eq!(AccessLogMode::parse("true"), AccessLogMode::On);
        assert_eq!(AccessLogMode::parse("1"), AccessLogMode::On);
        assert_eq!(AccessLogMode::parse("YES"), AccessLogMode::On);
        assert_eq!(AccessLogMode::parse("false"), AccessLogMode::Off);
        assert_eq!(AccessLogMode::parse("0"), AccessLogMode::Off);
        assert_eq!(AccessLogMode::parse("off"), AccessLogMode::Off);
        assert_eq!(AccessLogMode::parse("errors"), AccessLogMode::Errors);
        assert_eq!(AccessLogMode::parse("ERROR"), AccessLogMode::Errors);
        // old boolean files keep working: unknown non-empty degrades to Off
        assert_eq!(AccessLogMode::parse("bogus"), AccessLogMode::Off);
    }

    #[test]
    fn access_log_errors_value_loads() {
        let _guard = lock();
        let prev = saved("ACCESS_LOG");
        env::set_var("ACCESS_LOG", "errors");
        assert_eq!(Config::load().access_log, AccessLogMode::Errors);
        restore("ACCESS_LOG", prev);
    }

    #[test]
    fn is_dev_true_for_non_prod() {
        assert!(test_cfg("dev", "log", "http://localhost:8081").is_dev());
        assert!(test_cfg("test", "log", "").is_dev());
        assert!(!test_cfg("prod", "smtp", "https://example.com").is_dev());
    }

    #[test]
    fn validate_rejects_prod_log_driver() {
        let err = test_cfg("prod", "log", "https://example.com").validate().unwrap_err();
        assert!(err.contains("EMAIL_DRIVER"), "{err}");
    }

    #[test]
    fn validate_rejects_prod_localhost_base_url() {
        let err = test_cfg("prod", "smtp", "http://localhost:8081").validate().unwrap_err();
        assert!(err.contains("BASE_URL"), "{err}");
    }

    #[test]
    fn validate_rejects_prod_empty_base_url() {
        let err = test_cfg("prod", "smtp", "").validate().unwrap_err();
        assert!(err.contains("BASE_URL"), "{err}");
    }

    #[test]
    fn validate_accepts_prod_https_and_dev() {
        assert!(test_cfg("prod", "smtp", "https://example.com").validate().is_ok());
        assert!(test_cfg("prod", "resend", "https://example.com").validate().is_ok());
        assert!(test_cfg("dev", "log", "http://localhost:8081").validate().is_ok());
        assert!(test_cfg("dev", "log", "").validate().is_ok());
    }
}
