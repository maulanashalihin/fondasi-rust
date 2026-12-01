# fondasi-rust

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
See benchmark rationale: [best-framework](https://github.com/maulanashalihin/best-framework).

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
