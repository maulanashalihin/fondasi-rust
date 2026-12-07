use crate::config::Config;

/// Mirror fondasi Go internal/mail: log | smtp | resend | cloudflare.
pub trait Sender: Send + Sync {
    fn send(&self, to: &str, subject: &str, html: &str, text: &str) -> Result<(), String>;
}

pub fn new_sender(cfg: &Config) -> Box<dyn Sender> {
    match cfg.email_driver.as_str() {
        "smtp" => Box::new(SmtpSender { cfg: cfg.clone() }),
        "resend" => Box::new(ResendSender {
            cfg: cfg.clone(),
            endpoint: "https://api.resend.com/emails".to_string(),
        }),
        "cloudflare" => Box::new(CloudflareSender {
            cfg: cfg.clone(),
            endpoint: format!(
                "https://api.cloudflare.com/client/v4/accounts/{}/email/sending/send",
                cfg.cf_account_id
            ),
        }),
        _ => Box::new(LogSender),
    }
}

// --- log ---
struct LogSender;
impl Sender for LogSender {
    fn send(&self, to: &str, subject: &str, _html: &str, text: &str) -> Result<(), String> {
        tracing::info!("[mail:log] to={to} subject={subject}\n{text}");
        Ok(())
    }
}

// --- smtp (lettre) ---
// SMTP_URL format: smtp://user:pass@host:port (opportunistic STARTTLS:
// upgraded when the server supports it, plaintext otherwise — mirrors
// fondasi Go plaintext behavior) or smtps://... (direct TLS, recommended).
struct SmtpSender {
    cfg: Config,
}

fn smtp_transport_url(raw: &str) -> String {
    if raw.starts_with("smtp://") && !raw.contains("?tls=") {
        format!("{raw}?tls=opportunistic")
    } else {
        raw.to_string()
    }
}

impl Sender for SmtpSender {
    fn send(&self, to: &str, subject: &str, html: &str, text: &str) -> Result<(), String> {
        use lettre::{Message, SmtpTransport, Transport};
        let transport = SmtpTransport::from_url(&smtp_transport_url(&self.cfg.smtp_url))
            .map_err(|e| e.to_string())?
            .build();
        let body = if html.is_empty() { text } else { html };
        let msg = Message::builder()
            .from(self.cfg.from_email.parse().map_err(|e: _| format!("{e:?}"))?)
            .to(to.parse().map_err(|e: _| format!("{e:?}"))?)
            .subject(subject)
            .header(lettre::message::header::ContentType::TEXT_HTML)
            .body(format!("{html}\n\n{body}"))
            .map_err(|e| format!("{e:?}"))?;
        transport.send(&msg).map_err(|e| e.to_string())?;
        Ok(())
    }
}

// --- resend ---
struct ResendSender {
    cfg: Config,
    endpoint: String, // test override (httptest server); default = api.resend.com
}

impl Sender for ResendSender {
    fn send(&self, to: &str, subject: &str, html: &str, text: &str) -> Result<(), String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .post(&self.endpoint)
            .bearer_auth(&self.cfg.resend_key)
            .json(&serde_json::json!({
                "from": self.cfg.from_email, "to": [to],
                "subject": subject, "html": html, "text": text,
            }))
            .send()
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("resend: {}", resp.status()));
        }
        Ok(())
    }
}

// --- cloudflare ---
struct CloudflareSender {
    cfg: Config,
    endpoint: String, // test override; default = api.cloudflare.com
}

impl Sender for CloudflareSender {
    fn send(&self, to: &str, subject: &str, html: &str, text: &str) -> Result<(), String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .post(&self.endpoint)
            .bearer_auth(&self.cfg.cf_token)
            .json(&serde_json::json!({
                "from": self.cfg.from_email, "to": to,
                "subject": subject, "html": html, "text": text,
            }))
            .send()
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("cloudflare: {}", resp.status()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn test_config(driver: &str) -> Config {
        Config {
            port: "0".into(),
            db_path: ":memory:".into(),
            base_url: "http://test".into(),
            env: "dev".into(),
            email_driver: driver.into(),
            from_email: "f@x.id".into(),
            smtp_url: "".into(),
            resend_key: "k".into(),
            cf_token: "t".into(),
            cf_account_id: "a".into(),
            google_client_id: "".into(),
            google_client_secret: "".into(),
            require_email_verification: true,
            access_log: crate::config::AccessLogMode::On,
            slow_query_ms: 0,
            db_pool_size: 0,
            enable_json_api: false,
            log_level: "info".into(),
            trust_proxy: false,
        }
    }

    #[test]
    fn drivers() {
        assert!(new_sender(&test_config("smtp")).send("a@b.c", "s", "<b>h</b>", "t").is_err());
        let mut c = test_config("bogus");
        c.email_driver = "bogus".into();
        assert!(new_sender(&c).send("a@b.c", "s", "h", "t").is_ok());
        // URL normalization: plain smtp -> opportunistic, smtps left as-is
        assert_eq!(smtp_transport_url("smtp://u:p@h:587"), "smtp://u:p@h:587?tls=opportunistic");
        assert_eq!(smtp_transport_url("smtps://u:p@h:465"), "smtps://u:p@h:465");
        assert_eq!(smtp_transport_url("smtp://u:p@h:587?tls=required"), "smtp://u:p@h:587?tls=required");
        // garbage URLs are rejected by from_url
        let mut bad = test_config("smtp");
        bad.smtp_url = "://bad url".into();
        assert!(SmtpSender { cfg: bad }.send("a@b.c", "s", "h", "t").is_err());
        let mut refused = test_config("smtp");
        refused.smtp_url = "smtp://127.0.0.1:1".into();
        assert!(SmtpSender { cfg: refused }.send("a@b.c", "s", "h", "t").is_err());
    }

    #[test]
    fn new_sender_constructs_every_driver() {
        // Each match arm must build without panicking; log/unknown need no network.
        for driver in ["smtp", "resend", "cloudflare", "log", "bogus", ""] {
            let sender = new_sender(&test_config(driver));
            if driver == "log" || driver == "bogus" || driver.is_empty() {
                sender.send("a@b.c", "s", "h", "t").unwrap();
            }
        }
    }

    #[test]
    fn smtp_unknown_command_gets_generic_ok() {
        let (addr, got, h) = fake_smtp();
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.contains("220"), "{line}");
        s.write_all(b"NOOP\r\n").unwrap();
        line.clear();
        r.read_line(&mut line).unwrap();
        assert!(line.contains("250"), "{line}");
        s.write_all(b"QUIT\r\n").unwrap();
        h.join().unwrap();
        assert!(got.lock().unwrap().is_empty());
    }

    /// Fake SMTP: EHLO(+AUTH), MAIL, RCPT, DATA, QUIT. Returns addr + captured body.
    fn fake_smtp() -> (String, Arc<Mutex<String>>, std::thread::JoinHandle<()>) {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = ln.local_addr().unwrap().to_string();
        let got = Arc::new(Mutex::new(String::new()));
        let got2 = got.clone();
        let h = std::thread::spawn(move || {
            let (mut s, _) = ln.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            let mut raw = Vec::new();
            macro_rules! w {
                ($x:expr) => {
                    s.write_all($x).unwrap()
                };
            }
            macro_rules! rd {
                () => {{
                    line.clear();
                    raw.clear();
                    // lossy: some clients send non-UTF8 bytes (e.g. AUTH blobs)
                    r.read_until(b'\n', &mut raw).unwrap();
                    line.push_str(&String::from_utf8_lossy(&raw));
                    line.clone()
                }};
            }
            w!(b"220 fake ESMTP\r\n");
            loop {
                let cmd = rd!();
                if cmd.starts_with("EHLO") || cmd.starts_with("HELO") {
                    w!(b"250-fake\r\n250-AUTH PLAIN\r\n250 OK\r\n");
                } else if cmd.starts_with("AUTH") {
                    w!(b"235 OK\r\n");
                } else if cmd.starts_with("MAIL") || cmd.starts_with("RCPT") {
                    w!(b"250 OK\r\n");
                } else if cmd.starts_with("DATA") {
                    w!(b"354 end with .\r\n");
                    let mut data = String::new();
                    loop {
                        let c = rd!();
                        data.push_str(&c);
                        if data.contains("\r\n.\r\n") {
                            break;
                        }
                    }
                    *got2.lock().unwrap() = data;
                    w!(b"250 OK\r\n");
                } else if cmd.starts_with("QUIT") || cmd.is_empty() {
                    let _ = s.write_all(b"221 bye\r\n");
                    return;
                } else {
                    w!(b"250 OK\r\n");
                }
            }
        });
        (addr, got, h)
    }

    #[test]
    fn smtp_send() {
        let (addr, got, h) = fake_smtp();
        let mut c = test_config("smtp");
        c.smtp_url = format!("smtp://u:p@{addr}");
        SmtpSender { cfg: c }
            .send("to@y.id", "subj", "<b>hi</b>", "hi")
            .unwrap();
        h.join().unwrap();
        let body = got.lock().unwrap().clone();
        assert!(body.contains("Subject: subj") && body.contains("To: to@y.id"), "{body}");
    }

    #[test]
    fn smtp_text_fallback_and_empty() {
        for (html, text) in [("", "plain"), ("", "")] {
            let (addr, _got, h) = fake_smtp();
            let mut c = test_config("smtp");
            c.smtp_url = format!("smtp://{addr}");
            SmtpSender { cfg: c }.send("to@y.id", "s", html, text).unwrap();
            h.join().unwrap();
        }
    }

    /// Minimal HTTP stub: reads request (headers+body), replies with status.
    fn fake_http(status: u16) -> String {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", ln.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = ln.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            let mut line = String::new();
            loop {
                line.clear();
                r.read_line(&mut line).unwrap();
                let t = line.trim().to_lowercase();
                if let Some(v) = t.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut buf = vec![0u8; len];
            r.read_exact(&mut buf).unwrap();
            let _ = s.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
        });
        //url
        // NOTE: return value below
        #[allow(clippy::useless_conversion)]
        let u: String = url;
        u
    }

    #[test]
    fn resend_ok_and_err() {
        let url = fake_http(202);
        let s = ResendSender { cfg: test_config("resend"), endpoint: url };
        s.send("a@b.c", "s", "<b>h</b>", "t").unwrap();
        let url = fake_http(401);
        let s = ResendSender { cfg: test_config("resend"), endpoint: url };
        assert!(s.send("a@b.c", "s", "h", "t").is_err());
        let s = ResendSender { cfg: test_config("resend"), endpoint: "http://127.0.0.1:1/x".into() };
        assert!(s.send("a@b.c", "s", "h", "t").is_err());
    }

    #[test]
    fn cloudflare_ok_and_err() {
        let url = fake_http(200);
        let s = CloudflareSender { cfg: test_config("cloudflare"), endpoint: url };
        s.send("a@b.c", "s", "<b>h</b>", "t").unwrap();
        let url = fake_http(500);
        let s = CloudflareSender { cfg: test_config("cloudflare"), endpoint: url };
        assert!(s.send("a@b.c", "s", "h", "t").is_err());
        let s = CloudflareSender { cfg: test_config("cloudflare"), endpoint: "http://127.0.0.1:1/x".into() };
        assert!(s.send("a@b.c", "s", "h", "t").is_err());
    }
}
