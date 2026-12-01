# AGENTS.md — fondasi-rust (mirrors fondasi Go)

## Commands
- Dev foreground: `just dev` (cargo watch, Ctrl+C stops).
- Agent: `just dev-bg` (detached, lock `.fondasi/dev.json`), check `just dev-status`, logs `just dev-logs`, stop `just dev-stop`.
- NEVER run both at once: two-way guard (dev-bg refuses when a human occupies the port; dev refuses when the agent lock is live).
- Test: `cargo test` must be green + `cargo clippy --all-targets --tests -- -D warnings` clean before finishing.

## Structure
- `src/main.rs` — entry: load config → validate → migrate → purge → serve + graceful shutdown.
- `src/config.rs` — env; `validate()` rejects prod without a real email / localhost BASE_URL.
- `src/db.rs` — r2d2 pool (25) + `with_init` pragmas **per connection** (no Exec loop — that only hits a random connection, lesson from best-framework).
- `src/db/<domain>.rs` — ONE typed function per query, raw SQL (dulak pattern, NOT sqlc). New query = new function + test in the same file.
- `src/handler/routes` via `handler::router()` — shared by main + tests, must not drift.
- `templates/*.html` — askama; calling Rust functions is allowed (`crate::assets::path`), plain CSS with no build step except build.rs hashing.
- `build.rs` — PLAIN names in dev, hashed + manifest ONLY on release (`PROFILE` check, mirrors fondasi: dev stays readable, no stale hashes). MUST have `cargo:rerun-if-changed=templates` (cargo doesn't know askama reads .html — without this the binary goes stale!).

## Auth flows (do not break)
- Register/login/logout: `fondasi_session` cookie, `Secure` only when prod + direct TLS/proxy `X-Forwarded-Proto: https`.
- Email verification on by default (`REQUIRE_EMAIL_VERIFICATION=false` = auto-login). 24-hour single-use token; login is blocked until verified.
- Forgot always succeeds (anti-enumeration); SHA256 reset token, 1h expiry, single-use; password change = delete all sessions.
- CSRF active ONLY in prod (`enforce` flag); test prod via app env=prod + expect 400.

## Testing
- Unit per module (db, mail with fake SMTP/HTTP server, middleware) + handler E2E via oneshot (`handler::testsupport::T`: register→verify→login, automatic cookies).
- Test DB = temp file per test (`test_pool`), NEVER `:memory:` (each pool connection = a different DB).
- `cargo test` is 34 green right now; add a test for every new branch.

## Deploy
- Follow `prompts/*.txt` exactly (systemd, back up first, daily purge+backup cron).
- Migrations are embedded (refinery) — no migrations folder on the server.
- Static dir is copied along (hashed + manifest from build.rs).
