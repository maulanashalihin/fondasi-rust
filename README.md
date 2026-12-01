<p align="center">
  <img src="static/favicon.svg" width="128" alt="fondasi-rust logo">
</p>

# fondasi-rust

[![CI](https://github.com/maulanashalihin/fondasi-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/maulanashalihin/fondasi-rust/actions)
[![Rust](https://img.shields.io/badge/rust-1.85-orange?logo=rust)](https://www.rust-lang.org)
[![SQLite](https://img.shields.io/badge/SQLite-WAL-003B57?logo=sqlite)](https://www.sqlite.org/wal.html)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

Rust port of [fondasi](https://github.com/maulanashalihin/fondasi): `axum + SQLite (rusqlite, bundled — no system libs) + askama + argon2id`, HTMX/Alpine, refinery migrations.

> **Safe for non-coders:** you never touch code — describe features in
> words and your AI agent builds, tests, and deploys them. Start here:
> [vibecoder guide](#vibecoder-guide-no-coding-needed).

## stack

| fondasi Go | fondasi-rust |
|---|---|
| chi | axum 0.8 |
| modernc/sqlite + sqlc + goose | rusqlite (bundled) + r2d2 pool + refinery (embedded migrations) |
| templ | askama (compiled, type-checked) |
| argon2id | argon2 (RustCrypto, same PHC `$argon2id$v=19$m=65536,t=3,p=1`) |
| nosurf CSRF | Double-Submit-Cookie middleware (prod only) |
| session cookie | same `fondasi_session` semantics (HttpOnly, SameSite, Secure iff prod + TLS/proxy) |
| mail log/smtp/resend/cloudflare | lettre (SMTP) + reqwest (APIs) |
| slog JSON | tracing + JSON subscriber in prod |

DB layer follows the [dulak](https://github.com/maulanashalihin/dulak) pattern
(typed functions over raw SQL, one file per domain) — no SQL codegen.

## why a Rust port?

This port exists because of
[best-framework](https://github.com/maulanashalihin/best-framework) —
honest benchmarks for realistic SQLite apps (Go stdlib/chi/echo/gin/fiber
vs Rust axum + rusqlite, same SQLite file in WAL mode with
`busy_timeout=5000`, pool of 25, 5000 seeded rows, identical endpoints:
`/hello`, `GET /users/:id`, `POST /users`, a 512KB static file, and an
SSR page of 100 todos).

What the numbers said (Mac localhost, 5s per scenario):

- Raw HTTP: axum is fastest (138k rps hello) but everything does >120k —
  irrelevant for real apps (DB + auth + JSON dominate).
- SQLite read/write: Go wins across the board. Framework + driver
  efficiency matter more than language here.
- SSR: askama renders ~3x faster than templ (12 vs 37µs for 100 items,
  83k vs 30–38k rps served) — real, but noise next to 0.1–1ms of DB work.
- Static files: loopback-saturating everywhere (7–8GB/s, echo/gin ~5GB/s). On a real VPS everything
  saturates a 1Gbps NIC first — cache headers (`immutable`) matter, not
  the framework.
- Binaries: 3.7MB (axum) vs 15–34MB (Go); clean build 19s vs 6–9s.
- Hard lesson: SQLite pragmas must be set **per connection**
  (`with_init` / DSN `_pragma`). A pooled `Exec` loop only hits random
  connections and causes mass `SQLITE_BUSY` — see `src/db.rs`.

So `fondasi-rust` is the production version of the `rust-axum` benchmark
harness: same fondasi DX and auth flows, rebuilt on axum + rusqlite
(bundled, no system libs) + askama + refinery. Pick it for the tiny
binary and compile-checked templates — not for mythical DB speed (Go
still wins there).

## start a new app

Use this template (GitHub → **Use this template**), then:

```sh
cp .env.example .env
just dev   # http://localhost:8081 (cargo watch reload)
```

CSS uses Tailwind (mirrors fondasi): source `static/input.css`, output
`static/app.css` (committed, no build step). After editing run:
`just css` (needs `.tools/tailwindcss`, download the standalone binary from
tailwindcss releases if missing).

## auth

register / login / logout / forgot / reset (SHA256 token, 1h expiry,
single-use) + email verification (toggle via `REQUIRE_EMAIL_VERIFICATION`,
default on; `log` driver prints links to stdout in dev).

## configuration

Same names as fondasi Go (`.env` files are interchangeable):

| var | default | notes |
|---|---|---|
| `PORT` | `8081` | listen port |
| `DB_PATH` | `./data/app.db` | SQLite file (WAL) |
| `BASE_URL` | `http://localhost:8081` | used in email links |
| `APP_ENV` | `dev` | `prod` enables CSRF + Secure cookies |
| `EMAIL_DRIVER` | `log` | `log` \| `smtp` \| `resend` \| `cloudflare` |
| `REQUIRE_EMAIL_VERIFICATION` | `true` | `false` = register logs straight in |

Prod refuses to boot with `EMAIL_DRIVER=log` or a localhost `BASE_URL`.

## testing

```sh
cargo test            # unit + handler E2E (oneshot, temp-file DBs)
cargo clippy --all-targets --tests -- -D warnings
```

## deploy

Pick `prompts/deploy-systemd.txt`, fill the 5 placeholders, paste the
whole file to your agent. Routine updates: `prompts/update-systemd.txt`
(backups first, always).

## vibecoder guide (no coding needed)

1. Describe the feature in plain words ("add an archive page with
   search") — the agent writes code + tests + docs.
2. Never paste API keys anywhere except to your own agent. Keys live in
   `.env` / `/etc/fondasi-rust.env`, nowhere else.
3. Every code change must keep `cargo test` + `cargo clippy -- -D warnings` green.
4. Deploy = paste the update prompt. Never edit files on the server.
