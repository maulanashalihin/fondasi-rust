//! Async job queue (mirrors fondasi Go internal/jobs): handlers enqueue
//! mail delivery and return fast; a poller sends in the background.
//! Enqueue failure falls back to sync send so dev/tests without a running
//! poller still deliver (log driver is instant).
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{db, mail};

#[derive(Serialize, Deserialize)]
pub struct MailPayload {
    pub to: String,
    pub subject: String,
    pub html: String,
    pub text: String,
}

/// Enqueue mail for the background poller.
pub async fn enqueue_mail(pool: &db::Pool, to: &str, subject: &str, html: &str, text: &str) -> Result<(), String> {
    let p = MailPayload { to: to.into(), subject: subject.into(), html: html.into(), text: text.into() };
    let payload = serde_json::to_string(&p).map_err(|e| e.to_string())?;
    let pool = pool.clone();
    db::write(&pool, move |c| db::jobs::enqueue(c, db::jobs::KIND_MAIL, &payload)).await?;
    Ok(())
}

/// Handler helper: async delivery, sync fallback (mirrors Go sendMail).
pub async fn send_mail(pool: &db::Pool, sender: &Arc<dyn mail::Sender>, to: &str, subject: &str, html: &str, text: &str) {
    if enqueue_mail(pool, to, subject, html, text).await.is_err() {
        let _ = sender.send(to, subject, html, text);
    }
}

/// Claim a single job and execute it. Returns true if a job ran.
/// Poison (failing >= MAX_ATTEMPTS times) is dropped, like Go.
pub async fn run_once(pool: &db::Pool, sender: &Arc<dyn mail::Sender>) -> bool {
    let pool2 = pool.clone();
    let job = match db::write(&pool2, move |c| db::jobs::claim(c)).await {
        Ok(j) => j,
        Err(_) => return false,
    };
    let Some(job) = job else { return false };
    if job.kind != db::jobs::KIND_MAIL {
        let pool3 = pool.clone();
        let id = job.id;
        let _ = db::write(&pool3, move |c| db::jobs::delete(c, id)).await;
        return true;
    }
    let payload: MailPayload = match serde_json::from_str(&job.payload) {
        Ok(p) => p,
        Err(_) => {
            let pool3 = pool.clone();
            let id = job.id;
            let _ = db::write(&pool3, move |c| db::jobs::delete(c, id)).await;
            return true;
        }
    };
    // Mail drivers are blocking (lettre/reqwest::blocking): never run them
    // on the async worker — hop to the blocking pool like db::blocking does.
    let s = sender.clone();
    let sent = tokio::task::spawn_blocking(move || s.send(&payload.to, &payload.subject, &payload.html, &payload.text))
        .await
        .map(|r| r.is_ok())
        .unwrap_or(false);
    let pool4 = pool.clone();
    if sent {
        let id = job.id;
        let _ = db::write(&pool4, move |c| db::jobs::delete(c, id)).await;
    } else if job.attempts >= db::jobs::MAX_ATTEMPTS {
        tracing::warn!(id = job.id, kind = job.kind.as_str(), "job poison, dropping");
        let id = job.id;
        let _ = db::write(&pool4, move |c| db::jobs::delete(c, id)).await;
    } else {
        tracing::warn!(id = job.id, attempts = job.attempts, "job mail failed, backing off");
        let id = job.id;
        let _ = db::write(&pool4, move |c| db::jobs::fail(c, id)).await;
    }
    true
}

/// Poller: drains the queue each tick, backs off when idle (mirrors Go jobs.Start).
/// Busy stays at ~1s latency; long-idle settles at 10s so the DB gets quiet
/// windows (and litestream gets clean frames). Clone the pool + sender and
/// tokio::spawn this at boot.
pub async fn start(pool: db::Pool, sender: Arc<dyn mail::Sender>) {
    let mut idle: u32 = 0;
    loop {
        let mut worked = false;
        while run_once(&pool, &sender).await {
            worked = true;
        }
        if worked {
            idle = 0;
        } else {
            idle = idle.saturating_add(1);
            let delay = match idle {
                0..=2 => 1,
                3..=5 => 2,
                6..=8 => 5,
                _ => 10,
            };
            tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::test_pool;

    struct OkSender;
    impl mail::Sender for OkSender {
        fn send(&self, _to: &str, _s: &str, _h: &str, _t: &str) -> Result<(), String> {
            Ok(())
        }
    }

    struct FailSender;
    impl mail::Sender for FailSender {
        fn send(&self, _to: &str, _s: &str, _h: &str, _t: &str) -> Result<(), String> {
            Err("smtp down".into())
        }
    }

    fn state(pool: db::Pool) -> (db::Pool, Arc<dyn mail::Sender>) {
        (pool, Arc::new(OkSender))
    }

    #[tokio::test]
    async fn enqueue_and_run() {
        let (pool, _conn) = test_pool();
        let (pool, sender) = state(pool);
        enqueue_mail(&pool, "a@t.id", "hi", "<p>hi</p>", "hi").await.unwrap();
        let p2 = pool.clone();
        assert_eq!(db::blocking(&p2, |c| db::jobs::count(c)).await.unwrap(), 1);
        assert!(run_once(&pool, &sender).await);
        let p3 = pool.clone();
        assert_eq!(db::blocking(&p3, |c| db::jobs::count(c)).await.unwrap(), 0);
        assert!(!run_once(&pool, &sender).await);
    }

    #[tokio::test]
    async fn run_once_retries_then_drops_poison() {
        let (pool, _conn) = test_pool();
        enqueue_mail(&pool, "a@t.id", "hi", "<p>hi</p>", "hi").await.unwrap();
        let fail: Arc<dyn mail::Sender> = Arc::new(FailSender);
        // attempts 1..=4: fail + back off, row stays
        for _ in 0..4 {
            assert!(run_once(&pool, &fail).await);
            // force due again (backoff is 5 min)
            let p = pool.clone();
            db::blocking(&p, |c| c.execute("UPDATE jobs SET run_at = datetime('now', '-1 minute')", [])).await.unwrap();
        }
        let p = pool.clone();
        assert_eq!(db::blocking(&p, |c| db::jobs::count(c)).await.unwrap(), 1);
        // 5th failure: poison, dropped
        assert!(run_once(&pool, &fail).await);
        let p = pool.clone();
        assert_eq!(db::blocking(&p, |c| db::jobs::count(c)).await.unwrap(), 0);
        assert!(!run_once(&pool, &fail).await);
    }

    struct FlagSender {
        sent: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }
    impl mail::Sender for FlagSender {
        fn send(&self, _to: &str, _s: &str, _h: &str, _t: &str) -> Result<(), String> {
            self.sent.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn send_mail_falls_back_to_sync_on_enqueue_failure() {
        let (pool, _conn) = test_pool();
        let p = pool.clone();
        db::blocking(&p, |c| c.execute_batch("DROP TABLE jobs")).await.unwrap();
        // enqueue fails (no table) -> sync send path instead
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sender: Arc<dyn mail::Sender> = Arc::new(FlagSender { sent: flag.clone() });
        send_mail(&pool, &sender, "a@t.id", "hi", "<p>h</p>", "t").await;
        assert!(flag.load(std::sync::atomic::Ordering::SeqCst), "sync fallback must send");
    }

    #[tokio::test]
    async fn run_once_false_when_claim_fails() {
        let (pool, _conn) = test_pool();
        let p = pool.clone();
        db::blocking(&p, |c| c.execute_batch("DROP TABLE jobs")).await.unwrap();
        let (pool, sender) = state(pool);
        assert!(!run_once(&pool, &sender).await);
    }

    #[tokio::test]
    async fn start_polls_until_cancelled() {
        let (pool, _conn) = test_pool();
        enqueue_mail(&pool, "a@t.id", "hi", "<p>h</p>", "hi").await.unwrap();
        let (pool, sender) = state(pool);
        let poller = tokio::spawn(start(pool.clone(), sender));
        // let the 1s ticker fire at least once, then stop it
        tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
        poller.abort();
        let p = pool.clone();
        assert_eq!(db::blocking(&p, |c| db::jobs::count(c)).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn corrupt_and_unknown_payloads_are_dropped() {
        let (pool, _conn) = test_pool();
        let (pool, sender) = state(pool);
        let p = pool.clone();
        db::blocking(&p, |c| db::jobs::enqueue(c, db::jobs::KIND_MAIL, "{oops")).await.unwrap();
        assert!(run_once(&pool, &sender).await);
        let p = pool.clone();
        db::blocking(&p, |c| db::jobs::enqueue(c, "bogus-kind", "{}")).await.unwrap();
        assert!(run_once(&pool, &sender).await);
        let p = pool.clone();
        assert_eq!(db::blocking(&p, |c| db::jobs::count(c)).await.unwrap(), 0);
    }
}
