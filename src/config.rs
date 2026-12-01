use std::env;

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
