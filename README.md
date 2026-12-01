<p align="center">
  <img src="static/favicon.svg" width="128" alt="fondasi-rust logo">
</p>

# fondasi-rust

[![CI](https://github.com/maulanashalihin/fondasi-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/maulanashalihin/fondasi-rust/actions)
[![Coverage](https://codecov.io/gh/maulanashalihin/fondasi-rust/graph/badge.svg)](https://codecov.io/gh/maulanashalihin/fondasi-rust)
[![Rust](https://img.shields.io/badge/rust-1.85-orange?logo=rust)](https://www.rust-lang.org)
[![SQLite](https://img.shields.io/badge/SQLite-WAL-003B57?logo=sqlite)](https://www.sqlite.org/wal.html)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

> **Safe for non-coders:** you never touch code — describe features in
> words and your AI agent builds, tests, and deploys them. Start here:
> [vibecoder guide](#vibecoder-guide-no-coding-needed).

Rust port of [fondasi](https://github.com/maulanashalihin/fondasi):
`axum + SQLite (rusqlite, bundled — no system libs) + askama + argon2id`,
HTMX/Alpine, refinery migrations.

- Auth: register / login / logout / forgot / reset (SHA256 token, 1h expiry, single-use) + email verification (toggleable via `REQUIRE_EMAIL_VERIFICATION`)
- Example CRUD: per-user todos (HTMX partial + pagination, 10 per page) and searchable notes (`instr`-based search, edit page)
- Session: DB + HttpOnly SameSite cookie; read-once flash messages
- Double-submit-cookie CSRF on all forms (active when `APP_ENV=prod`) + `x-csrf-token` header support
- Type-checked `askama` templates + shared layout, 404/500 pages
- Tailwind CSS via CLI, hashed-asset `manifest.json` + immutable cache for prod, plain names in dev
- Security headers (CSP, nosniff, framing, referrer) + per-IP rate limiting on auth + graceful shutdown
- Tested: `cargo test` (auth + verification E2E, prod CSRF, purge, todos/notes CRUD) + `cargo clippy -- -D warnings` + coverage on Codecov
- Dev manager: auto-reload via cargo watch, lock file `.fondasi/dev.json`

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

## why fondasi?

Most starters optimize for *demo day*. Fondasi optimizes for *year two*:
still boring, still cheap, still secure.

- **One binary, one file.** No Node, no bundler config, no managed-database
  bill. The app is a single binary (Rust, ~megabytes); the database is a
  single SQLite file. A $6 VPS runs it comfortably, and backup is copying
  one file.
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

## start a new app

Use this template (GitHub → **Use this template**), then:

```sh
cp .env.example .env
just dev   # http://localhost:8081 (cargo watch reload)
```

You get a fresh git repo with the starter. Needs Rust (rustup) + git,
nothing else. (`just` via [casey/just](https://github.com/casey/just);
without it, read the recipes in `justfile` — they are plain cargo
commands.)

## vibecoder guide (no coding needed)

You never need to touch code or servers. Your AI agent does everything.

### 1. Develop locally

One-time setup: install Rust (rustup.rs), then open this folder in your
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
  (stop server, delete `data/app.db*`, start again).
- *"run the tests"* — proves nothing broke before you continue.

Notes: password-reset and verification links print in the agent's logs
in dev (`log` driver) — ask the agent to fetch the link for you. Never
run two dev servers at once; if the agent says the port is taken, tell
it to stop the other one first.

### 2. Bring your own design

Don't like the default look? The whole app shares one shell —
`layout.html` in `templates/` — so swapping it re-skins every page at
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
- Sample CSS goes to `static/input.css`, images/fonts under `static/`.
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

## email

`EMAIL_DRIVER=log|smtp|resend|cloudflare` in `.env`:

- `log`: print to stdout via tracing (dev default — links land in the dev log)
- `smtp`: `SMTP_URL=smtp://user:pass@host:587`, `FROM_EMAIL=...`
- `resend`: `RESEND_API_KEY=re_...` → POST `https://api.resend.com/emails`
- `cloudflare`: `CF_API_TOKEN` + `CF_ACCOUNT_ID` → POST `https://api.cloudflare.com/client/v4/accounts/{id}/email/sending/send`

Forgot-password always replies success (prevents user enumeration).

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
| `FROM_EMAIL` | `noreply@example.com` | sender address |
| `SMTP_URL` | — | `smtp://user:pass@host:587` |
| `RESEND_API_KEY` | — | `re_...` |
| `CF_API_TOKEN` / `CF_ACCOUNT_ID` | — | Cloudflare Email Service |

Prod refuses to boot with `EMAIL_DRIVER=log` or a localhost `BASE_URL`.

## structure

```
src/main.rs        # entry: load config → validate → migrate → purge → serve + graceful shutdown
src/config.rs      # validated env config
src/db.rs          # open + r2d2 pool (25) + migrate
src/db/<domain>.rs # ONE typed fn per query, raw SQL (dulak pattern, NOT codegen)
src/auth|mail|cookies|assets|templates
src/middleware/    # flash, session, csrf, security, ratelimit, requestid, recover
src/handler/       # one file per domain: auth, todos, notes, errors (+ testsupport for tests)
migrations/        # refinery, embedded in the binary (V1__init.sql)
templates/         # askama *.html: layout + pages + partials (todos_list, notes_list)
static/            # input.css (source), app.css (built, committed), favicon.svg
build.rs           # dev: plain names; release: hashed copies + manifest.json
justfile           # dev lifecycle (cargo watch wrapper)
```

## run

```sh
cp .env.example .env
just dev
# open http://localhost:8081 — verification + reset links print in the log (log driver)
```

## dev server: human vs agent (auto-reload via cargo watch)

- Human: `just dev` (foreground + auto-reload, Ctrl+C to stop).
- AI agent: `just dev-bg` (detached, lock `.fondasi/dev.json`), check `just dev-status`, logs `just dev-logs`, stop `just dev-stop`, restart `just dev-restart`.
- Editing `*.rs`/`*.html`/`*.css`/`*.svg` rebuilds automatically, no manual restart. Never run both at once: `dev-bg` refuses when the port is taken, `dev` refuses when the agent lock is live.

## testing

```sh
cargo test            # unit + handler E2E (oneshot, temp-file DBs)
cargo clippy --all-targets --tests -- -D warnings
```

Coverage (llvm-cov) uploads to Codecov from CI on every push to `main`.

## deploy

Systemd on a bare VPS (no Docker). Fill the 5 placeholders in the
prompt file, paste the whole file to any coding agent — it deploys
over SSH:

| target | first deploy | routine update |
|---|---|---|
| bare VPS (systemd) | `prompts/deploy-systemd.txt` | `prompts/update-systemd.txt` |
| single container | `prompts/deploy-docker.txt` | `prompts/update-docker.txt` |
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
- [ ] `cargo test` + clippy green on the commit you deploy
