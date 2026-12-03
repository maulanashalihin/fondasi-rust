<p align="center">
  <img src="web/static/favicon.svg" width="128" alt="fondasi-rust logo">
</p>

# fondasi-rust

[![CI](https://github.com/maulanashalihin/fondasi-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/maulanashalihin/fondasi-rust/actions)
[![Coverage](https://codecov.io/gh/maulanashalihin/fondasi-rust/graph/badge.svg)](https://codecov.io/gh/maulanashalihin/fondasi-rust)
[![Rust](https://img.shields.io/badge/rust-1.85-orange?logo=rust)](https://www.rust-lang.org)
[![SQLite](https://img.shields.io/badge/SQLite-WAL-003B57?logo=sqlite)](https://www.sqlite.org/wal.html)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

Production starter for small-team web apps: auth + CRUD + SQLite in
one binary, one file. Rust port of
[fondasi](https://github.com/maulanashalihin/fondasi) —
`axum + SQLite (rusqlite, bundled — no system libs) + askama + argon2id`,
HTMX/Alpine, rusqlite_migration migrations.

> **Safe for non-coders:** you never touch code — describe features in
> words and your AI agent builds, tests, and deploys them. Start here:
> [vibecoder guide](#vibecoder-guide-no-coding-needed).

## first time here? read this first

- **Want an app without coding?** Skip to the
  [vibecoder guide](#vibecoder-guide-no-coding-needed). You only talk,
  the agent does the rest.
- **Want to code / evaluate?** Read [why fondasi?](#why-fondasi) (2 min),
  then [quickstart](#quickstart) to run it locally.
- **Ready to ship?** Jump to [deploy](#deploy).

## why fondasi?

Most templates get you a pretty homepage fast, then leave auth,
security, tests, and maintenance to you. Fondasi does those boring
parts up front, so the app is still cheap, secure, and easy to run
in year two.

- **One binary, one file.** No Node, no npm, no managed-database
  bill. The app is a single binary (Rust, ~megabytes); the database is a
  single SQLite file. A $6 VPS runs it comfortably, and backup is copying
  one file. (Tailwind + esbuild binaries auto-download once into `.tools/`
  for local asset builds only — deploys use the committed outputs.)
- **Safe out of the box.** argon2id passwords, CSRF on every form,
  rate-limited auth, security headers, HttpOnly sessions — the checklist
  items most starters leave as TODO are done *and covered by tests*.
- **Refactor without fear.** Templates (`askama`) are compile-checked:
  rename a field and the build breaks *before* deploy, not in front of
  your users.
- **Built for AI agents — and the humans prompting them.** `AGENTS.md`
  encodes every convention (routes, tests, CSRF, flash), the dev server
  auto-reloads, and `prompts/` ships your VPS while you watch. Describe
  features in words; guardrails are code, not wishes.
- **Boring operations.** `cargo test` + clippy green means shippable. One
  process, one file, `journalctl` — nothing to learn when it breaks at
  2 AM.

## quickstart

**Option A — installer (recommended):**

```sh
cargo install --git https://github.com/maulanashalihin/fondasi-rust fondasi-new
fondasi-new my-app
cd my-app && just dev   # → http://localhost:8081
```

Tracks latest `main` (reproducible pin available: add `--tag vX.Y.Z`).
`main` stays shippable: every push runs the full suite plus a scaffold
smoke test in CI, so installing from HEAD is safe. Already installed once?
Refresh it with `cargo install --force --git https://github.com/maulanashalihin/fondasi-rust fondasi-new`.

**Option B — GitHub template:** click **Use this template**, clone your
copy, then:

```sh
cp .env.example .env
just dev   # → http://localhost:8081 (cargo watch reload)
```

### what to install (one-time)

- Rust 1.85+ via [rustup](https://rustup.rs) (`rustup --version`)
- git (`git --version`)
- just — [casey/just](https://github.com/casey/just)
  (`cargo install just`, `brew install just`,
  Windows: `winget install Casey.Just` or `scoop install just`) — optional but recommended;
  without it, run `cargo run -p fondasi-dev -- <cmd>` directly
- Windows only: [Build Tools for Visual Studio 2022](https://visualstudio.microsoft.com/downloads/)
  with the “Desktop development with C++” workload (provides the `link.exe` linker Rust needs).
  `just` recipes run in PowerShell directly — no Git Bash required.

`cargo-watch` (auto-reload) and the tailwind binary are auto-installed/
auto-downloaded by the dev manager on first use — nothing to do manually.

Verification + reset links print in the terminal in dev (`log` driver).

## vibecoder guide (no coding needed)

You never need to touch code or servers. Your AI agent does everything.

### 1. Develop locally

One-time setup: install the tools in
[what to install](#what-to-install-one-time), then open this folder in your
AI agent and say **"run the dev server"**. The agent starts it and gives
you the URL (usually http://localhost:8081) — keep that tab open.

The daily loop:

1. Describe what you want in plain words, naming the page
   (e.g. *"on the todos page, add a due date under each task"*).
2. The agent implements it, runs the tests, and tells you to refresh.
   No hard-refresh needed in dev — the browser always fetches fresh files.
3. Click through it. If something looks wrong, just describe what you
   see (or paste any error text) — never open code files yourself.

Magic sentences when stuck (the agent knows these):

- *"check server status"* — is exactly one server running?
- *"show me the logs"* — the agent reads the error for you.
- *"restart the dev server"* — fixes 90% of weird states.
- *"reset the database"* — wipes local data and starts fresh
  (the agent runs `just dev-reset`).
- *"run the tests"* — proves nothing broke before you continue.

Notes: password-reset and verification links print in the agent's logs
in dev (`log` driver) — ask the agent to fetch the link for you. Never
run two dev servers at once; if the agent says the port is taken, tell
it to stop the other one first.

### 2. Bring your own design

Don't like the default look? The whole app shares one shell —
`layout.html` in `web/templates/` — so swapping it re-skins every page at
once. Bring any sample (your own `index.html` works), paste it to your
agent, and say:

> *"Apply this file as the new global layout. Keep every page working
> exactly as before — only the look changes."*

What the agent must preserve (remind it if needed):

- `{{ body|safe }}` stays where page content goes.
- The `<meta name="csrf-token">`, htmx/Alpine CDN includes, and
  flash banner block must survive the swap.
- The nav must stay auth-aware (show login/register when logged out,
  email + logout when logged in) — never a static nav.
- Sample CSS goes to `web/assets/input.css`, images/fonts under `web/static/` (served as-is).
  No `onclick="..."` attributes and no inline `<script>` blocks (both
  blocked by our Content-Security-Policy) — use external files +
  `hx-on:` handlers instead.
- React/Vue/Svelte samples **cannot** be pasted as-is — ask for the
  *look* to be rebuilt in askama instead. Check the sample's license
  first (avoid paid kits).

### 3. Ship it

1. Pick the deploy prompt (`prompts/deploy-systemd.txt`), fill its 5
   placeholders (server IP, repo, domain-or-`none`, path, port).
2. Paste the whole file to your agent and answer its questions.
3. Every time you push new code, paste `prompts/update-systemd.txt`.

Stay safe:

- Only ever paste API keys to **your own** agent — never into public
  chats, issues, or demos. Keys live in `deploy.env` (gitignored) and
  on the server, nowhere else.
- Never ask the agent to disable login, auth, or CSRF "just to test" —
  the app refuses prod without real email on purpose.
- Never edit files directly on the server — always update via the
  update prompt (it backs up first).
- If something breaks, send the agent the error text plus the logs
  (`journalctl -u fondasi-rust -e`) — don't guess-fix.
- Before inviting real users, complete [Before you go live](#before-you-go-live).

## what you get

Everything below works out of the box and is covered by tests:

- Auth: register / login (remember-me 90d) / logout / forgot / reset (SHA256-hashed token in DB, 1h expiry, single-use) + email verification (toggleable via `REQUIRE_EMAIL_VERIFICATION`) + per-field validation errors preserved across renders
- Example CRUD: per-user todos (HTMX partial + pagination, 10 per page) and searchable notes (FTS5 prefix + `LIKE` fallback, edit page) + opt-in JSON API (`ENABLE_JSON_API` + `Accept: application/json`)
- Session: DB + HttpOnly SameSite cookie; read-once flash messages; roles + `/admin` overview
- Async mail queue (1s poller, poison-drop) + `just backup` snapshots (`VACUUM INTO` + gzip + prune, S3 hint, `litestream.example.yml` for replication)
- Session: DB + HttpOnly SameSite cookie; read-once flash messages
- Double-submit-cookie CSRF on all forms (active when `APP_ENV=prod`) + `x-csrf-token` header support
- Type-checked `askama` templates + shared layout, 404/500 pages
- Tailwind CSS + esbuild via auto-downloaded CLI binaries, hashed-asset `manifest.json` + immutable cache for prod, plain names in dev
- Security headers (CSP, nosniff, framing, referrer) + per-IP rate limiting on auth + graceful shutdown
- Tested: `cargo test` (auth + verification E2E, prod CSRF, purge, todos/notes CRUD) + `cargo clippy -- -D warnings` + coverage on Codecov
- Dev manager: auto-reload via cargo watch, lock file `.fondasi/dev.json`

## stack

- axum 0.8 router + tokio runtime
- rusqlite (bundled, no system libs) + r2d2 pool + rusqlite_migration (embedded, no codegen)
- askama templates (compiled, type-checked) + HTMX/Alpine.js
- argon2 (RustCrypto, PHC `$argon2id$v=19$m=65536,t=3,p=1`)
- Double-submit-cookie CSRF (prod only) + DB sessions (`fondasi_session`, HttpOnly SameSite, Secure iff prod + TLS/proxy)
- lettre (SMTP) + reqwest (Resend/Cloudflare APIs)
- tracing + JSON subscriber in prod

DB layer follows the [dulak](https://github.com/maulanashalihin/dulak) pattern
(typed functions over raw SQL, one file per domain) — no SQL codegen.

## configuration

`.env` reference:

| var | default | notes |
|---|---|---|
| `PORT` | `8081` | listen port |
| `DB_PATH` | `./data/app.db` | SQLite file (WAL) |
| `BASE_URL` | `http://localhost:8081` | used in email links |
| `APP_ENV` | `dev` | `prod` enables CSRF + Secure cookies |
| `EMAIL_DRIVER` | `log` | `log` \| `smtp` \| `resend` \| `cloudflare` |
| `REQUIRE_EMAIL_VERIFICATION` | `true` | `false` = register logs straight in |
| `ACCESS_LOG` | `true` | `true` \| `false` \| `errors` = per-request access log (`errors` = only 4xx/5xx; quiet prod behind a proxy) |
| `LOG_LEVEL` | `info` | tracing verbosity (`error\|warn\|info\|debug\|trace`, EnvFilter directives allowed). `RUST_LOG`, when set, overrides it |
| `TRUST_PROXY` | `false` | `true` = trust `CF-Connecting-IP` / `X-Forwarded-For` for rate limit (set when behind Cloudflare/Caddy; firewall origin to those proxies so headers can't be spoofed direct) |
| `FROM_EMAIL` | `noreply@example.com` | sender address |
| `SMTP_URL` | — | `smtp://user:pass@host:587` |
| `RESEND_API_KEY` | — | `re_...` |
| `CF_API_TOKEN` / `CF_ACCOUNT_ID` | — | Cloudflare Email Service |

Email drivers (`EMAIL_DRIVER=log|smtp|resend|cloudflare` in `.env`):

- `log`: print to stdout via tracing (dev default — links land in the dev log)
- `smtp`: `SMTP_URL=smtp://user:pass@host:587`, `FROM_EMAIL=...`
- `resend`: `RESEND_API_KEY=re_...` → POST `https://api.resend.com/emails`
- `cloudflare`: `CF_API_TOKEN` + `CF_ACCOUNT_ID` → POST `https://api.cloudflare.com/client/v4/accounts/{id}/email/sending/send`

Forgot-password always replies success (prevents user enumeration).

Prod refuses to boot with `EMAIL_DRIVER=log` or a localhost `BASE_URL`.

## development

### structure

```
src/main.rs        # entry: load config → validate → migrate → purge → serve + graceful shutdown
src/config.rs      # validated env config
src/db.rs          # open + r2d2 pool (10) + migrate
src/db/<domain>.rs # ONE typed fn per query, raw SQL (dulak pattern, NOT codegen)
src/auth|mail|cookies|assets|templates
src/middleware/    # flash, session, csrf, security, ratelimit, requestid, recover
src/handler/       # one file per domain: auth, todos, notes, errors (+ testsupport for tests)
migrations/        # rusqlite_migration, embedded in the binary (V1__init.sql)
web/assets/        # input.css + app.js + theme.js (sources, edited; app.js bundles ESM via `just js`)
web/static/         # app.css (built via `just css`, committed) + app.js + theme.js (built via `just js`, committed) + hashed copies (release-only, gitignored)
web/templates/      # askama *.html: layout + pages + partials (todos_list, notes_list)
build.rs           # dev: plain names; release: hashed copies + manifest.json
justfile           # thin wrapper over tools/dev (pure Rust, cross-platform)
tools/dev          # dev lifecycle manager (background/status/logs/stop/reset/css)
tools/new          # `fondasi-new` app scaffolder (not shipped in scaffolded apps)
```

### dev server: human vs agent (auto-reload, cross-platform)

`just` recipes are thin wrappers over `tools/dev` (pure Rust — works on
Mac/Linux/Windows, including PowerShell/CMD). Without `just`, run
`cargo run -p fondasi-dev -- <cmd>` directly from the repo root.

- Human: `just dev` (foreground + auto-reload, Ctrl+C to stop).
- AI agent: `just dev-bg` (detached, lock `.fondasi/dev.json`), check `just dev-status`, logs `just dev-logs`, stop `just dev-stop`, restart `just dev-restart`, fresh DB `just dev-reset`.
- Extra: `just smoke` (5-step live smoke test), `just css` (rebuild `app.css`; tailwind binary auto-downloads to `.tools/` on first run), `just js` (bundle+minify `app.js`, copy `theme.js`; esbuild binary auto-downloads the same way).
- Editing `*.rs`/`*.html`/`*.css`/`*.svg` rebuilds automatically, no manual restart — including the background server. Never run both at once: `dev-bg` refuses when the port is taken, `dev` refuses when the agent lock is live.

### testing

```sh
cargo test --workspace            # unit + handler E2E (oneshot, temp-file DBs) + tools
cargo clippy --workspace --all-targets --tests -- -D warnings
```

Coverage (llvm-cov) uploads to Codecov from CI on every push to `main`.

## deploy

Systemd on a bare VPS (no Docker). Fill the 5 placeholders in the
prompt file, paste the whole file to any coding agent — it deploys
over SSH:

| target | first deploy | routine update |
|---|---|---|
| bare VPS (systemd, primary) | `prompts/deploy-systemd.txt` | `prompts/update-systemd.txt` |
| single container (secondary) | `prompts/deploy-docker.txt` | `prompts/update-docker.txt` |
| HTTPS afterwards | Cloudflare or Caddy in front | — |

You need: a VPS with SSH access, this repo pushed to GitHub, and
optionally a domain (write `none` in the prompt if you don't have one —
the app will run on `http://SERVER_IP:PORT`).

The first deploy writes `deploy.env` in your project root (SSH address,
paths, port — gitignored, never commit it). Update prompts read it back,
so routine updates need no editing — just paste. No manual SSH or
`systemctl` commands needed from you; the agent does it all.

### Before you go live

- [ ] `EMAIL_DRIVER` is real (`smtp`/`resend`/`cloudflare`) — the app
      refuses to boot in prod with `log`
- [ ] `BASE_URL` is your `https://` domain (also required at boot)
- [ ] Daily backup cron active (set up by the deploy prompt)
- [ ] HTTPS in front (Cloudflare or Caddy) — required for Secure cookies + CSRF
- [ ] `TRUST_PROXY=true` when behind that proxy (else all users share one
      rate-limit bucket) — and the origin port reachable only via the proxy
- [ ] `cargo test` + clippy green on the commit you deploy
