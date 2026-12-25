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
`ntex + SQLite (rusqlite, bundled — no system libs) + askama + argon2id`,
HTMX/Alpine, rusqlite_migration migrations.

**Deploy in under a second — or let your AI agent do it.**
Cross-compiled locally, hash-verified upload, measured 0.27s swap,
instant rollback. No toolchain on the server.

**Live demo: [https://demo-rust.fondasi.dev](https://demo-rust.fondasi.dev)** — log in with `demo@fondasi.dev` / `demo1234` (email verification is off on the demo so you can try instantly; it stays on by default).

> **Safe for non-coders:** you never touch code — describe features in
> words and your AI agent builds, tests, and deploys them. Start here:
> [vibecoder guide](#vibecoder-guide-no-coding-needed).

## first time here? read this first

- **Want an app without coding?** Skip to the
  [vibecoder guide](#vibecoder-guide-no-coding-needed). You only talk,
  the agent does the rest.
- **Want to code / evaluate?** Read [why fondasi?](#why-fondasi) (2 min),
  then [quickstart](#quickstart) to run it locally.
- **Coming from fondasi Go?** Jump to
  [Go vs Rust](#go-vs-rust-which-to-pick) — same flows, different tradeoffs.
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

macOS & Linux:

```sh
curl -fsSL https://fondasi.dev/install.sh | sh -s -- --rust
fondasi new rust my-app
# open my-app in your AI agent and say "run the dev server"
# or run it yourself: cd my-app && just dev   # → http://localhost:8081
```

Windows (PowerShell):

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://fondasi.dev/install.ps1 | iex"
```

then `fondasi new rust my-app` — same steps as above from there.

One command installs the `fondasi` helper plus Rust (via rustup, if missing),
`just`, and `fondasi-new`. Tracks latest `main` (reproducible pin available:
add `-- --tag vX.Y.Z`). `main` stays shippable: every push runs the full
suite plus a scaffold smoke test in CI, so installing from HEAD is safe.
Refresh the scaffolder later with `fondasi setup --rust`.

Full install guide (both OSes, verifying, updating, troubleshooting):
[maulanashalihin/fondasi-cli](https://github.com/maulanashalihin/fondasi-cli).

<details>
<summary>What the installer does (and if something fails)</summary>

- Installs only what's missing: Rust stable (via rustup), `just`, `fondasi-new`.
- Needs `curl` + `git` already present; on Windows the ps1 installer works natively.
- Verify anytime: `fondasi doctor`. Update the CLI itself: `fondasi self-update`.
- `command not found` after install? Open a new terminal so `~/.local/bin`
  (and `~/.cargo/bin`, or `%USERPROFILE%\.fondasi\bin` on Windows) land on
  your `PATH`, or export them manually.
</details>

**Option B — GitHub template:** click **Use this template**, clone your
copy, then:

```sh
cp .env.example .env
just dev   # → http://localhost:8081 (cargo watch reload)
```

Use this template (not a plain `git clone`) when the code is yours to
keep: you get your own repo with no fork relationship, ready to push —
and the deploy flow assumes exactly that (your repo on GitHub, `deploy.env`
pointing at your server). A raw `git clone` keeps `origin` pointed at the
template, so pushes go nowhere useful.

Just looking around (no GitHub account, no new repo)? This is enough to
read, run, and test:

```sh
git clone https://github.com/maulanashalihin/fondasi-rust.git
cd fondasi-rust && cp .env.example .env && just dev
```

Building a real app? Prefer Option A — the scaffolder also renames the
crate and strips template-only tooling (`tools/new`, template lockfile,
build outputs) that a manual clone keeps.

### what to install (one-time)

- Rust 1.85+ via [rustup](https://rustup.rs) (`rustup --version`)
- git (`git --version`)
- just — [casey/just](https://github.com/casey/just)
  (`cargo install just`, `brew install just`,
  Windows: `winget install Casey.Just` or `scoop install just`) — optional but recommended;
  without it, run `cargo run -p fondasi-dev -- <cmd>` directly
- Windows (native, easiest) — paste this in PowerShell:

  `powershell -ExecutionPolicy Bypass -c "irm https://fondasi.dev/install.ps1 | iex"`

  Installs `fondasi.exe`, Rust via rustup-init, and `just` via winget.
  Requires
  [Build Tools for Visual Studio 2022](https://visualstudio.microsoft.com/downloads/)
  with the “Desktop development with C++” workload (provides the `link.exe`
  linker Rust needs); `just` recipes run in PowerShell directly — no Git Bash required.
- Windows alternative (WSL2) — `wsl --install -d Ubuntu`, then run the
  `install.sh` one-liner inside Ubuntu. Local builds are Linux so they match
  the deploy target with no cross-compilation.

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
- Sample CSS goes to `web/assets/input.css`, favicon to `web/assets/favicon.svg`, images and fonts: drop them under `web/public/` (served as-is; reference via `/public/<name>` for 1-day browser+edge cache — version font filenames, e.g. `inter-v1.woff2`, so a new file busts the cache).
  No `onclick="..."` attributes and no inline `<script>` blocks (both
  blocked by our Content-Security-Policy) — use external files +
  `hx-on:` handlers instead.
- React/Vue/Svelte samples **cannot** be pasted as-is — ask for the
  *look* to be rebuilt in askama instead. Check the sample's license
  first (avoid paid kits).

### 3. Ship it

1. Pick the deploy prompt (`prompts/deploy-systemd.md`), fill its 6
   placeholders (app name, server IP, repo, domain-or-`none`, path, port).
2. Point your agent at the file (`@prompts/deploy-systemd.md` in terminal, or paste its contents in web chat) and answer its questions.
3. Every time you push new code, do the same with `prompts/update-systemd.md` — no editing, no placeholders.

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

- Auth: register / login (remember-me 90d) / logout / forgot / reset (SHA256-hashed token in DB, 1h expiry, single-use) + email verification (toggleable via `REQUIRE_EMAIL_VERIFICATION`) + Google OAuth register-or-login (`GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET`, button hidden when unset; OAuth users are auto-verified (unverified Google emails are rejected) and can set a password later via forgot-password) + per-field validation errors preserved across renders
- Example CRUD: per-user todos (HTMX partial + pagination, 10 per page) and searchable notes (FTS5 prefix + `LIKE` fallback, edit page) + opt-in JSON API (`ENABLE_JSON_API` + `Accept: application/json`)
- Agent-ready API: REST API v1 for the same todos/notes (`Bearer fondasi_…` named tokens, JSON + multipart + urlencoded writes, owner-scoped 404s) with one-click **device login** (RFC 8628 — approve in the browser, no key ever passes through chat) and a token settings page (`/settings/api-keys`). The HTTP skill catalog at `/public/skills/` (`fondasi-app`: SKILL.md + identical python/node client twins) teaches any agent the flow from a single copied URL
- Session: DB + HttpOnly SameSite cookie; read-once flash messages; roles + `/admin` overview
- Async mail queue (1s poller, poison-drop) + `just backup` snapshots (`VACUUM INTO` + gzip + prune, S3 hint, `litestream.example.yml` for replication)
- Double-submit-cookie CSRF on all forms (active when `APP_ENV=prod`) + `x-csrf-token` header support
- Type-checked `askama` templates + shared layout, 404/500 pages
- Tailwind CSS + esbuild via auto-downloaded CLI binaries, hashed-asset `manifest.json` + immutable cache for prod (hashed JS/CSS), 1-day shared cache for `/public` images, plain names in dev
- Security headers (CSP, HSTS on HTTPS, nosniff, framing, referrer) + HTTP→HTTPS 307 redirect when `BASE_URL` is `https://` + per-IP rate limiting on auth + graceful shutdown
- Tested: `cargo test` (auth + verification E2E, prod CSRF, purge, todos/notes CRUD) + `cargo clippy -- -D warnings` + coverage on Codecov (99% line coverage, public badge)
- Dev manager: auto-reload via cargo watch, lock file `.fondasi/dev.json`

Not ported from the Go version (on purpose): SSE `/events`, the
`SLOW_QUERY_MS` slow-query log, and JSON `/healthz` — add them if your
app needs them; the middleware/handler patterns to build on are the
same.

## stack

Same fondasi DX and auth flows as the Go version, rebuilt on Rust:

| fondasi Go | fondasi-rust |
|---|---|
| chi | ntex 4 (tokio backend) |
| modernc/sqlite + sqlc + goose | rusqlite (bundled) + per-worker read connections + single-writer group commit + rusqlite_migration (embedded) |
| templ | askama (compiled, type-checked) |
| argon2id | argon2 (RustCrypto, same PHC `$argon2id$v=19$m=65536,t=3,p=1`) |
| nosurf CSRF | Double-Submit-Cookie middleware (on, except `APP_ENV=dev`) |
| session cookie | same `fondasi_session` semantics (HttpOnly, SameSite, Secure iff prod + TLS/proxy) |
| mail log/smtp/resend/cloudflare | lettre (SMTP) + reqwest (APIs) |
| slog JSON | tracing + JSON subscriber in prod |

DB layer follows the [dulak](https://github.com/maulanashalihin/dulak) pattern
(typed functions over raw SQL, one file per domain) — no SQL codegen.

## Go vs Rust: which to pick?

Same features, same `.env` names, same deploy mechanics (Dec 2026):
both cross-compile locally and upload hash-verified artifacts — no
toolchain on the server — with sub-second measured swaps (see live
update check below). From the full-app numbers below: Rust serves the
real app faster and ships a smaller release binary; Go builds much
faster and iterates quicker.

### Starter scorecard (Dec 2026)

| criterion | Go (`fondasi`) | Rust (`fondasi-rust`) | edge |
|---|---|---|---|
| Correctness & security | argon2id, CSRF/ratelimit/headers, auth E2E tested, CI green | same checklist, auth E2E tested, `cargo audit` in CI, CI green | Tie |
| DX | `make dev-bg/status/logs`, air reload, scaffolder | `just dev-bg/status/logs`, watch reload, css-if-changed, scaffolder | Tie |
| Operability | local `GOOS/GOARCH` build + hash-verified upload, 0.27s swap, <0.5s downtime measured | local zig build + hash-verified upload, 0.27s swap, <1s downtime measured, `server.prev` rollback live-tested | Tie (parity since Dec 2026) |
| Frontend | templ + HTMX partials, hashed manifest + immutable cache, UX bar | askama + HTMX partials, hashed manifest + immutable cache, UX bar | Tie |
| Performance | trivial endpoints tie; 18.4MB binary | SSR render ~1.4×; 10.9MB binary | Rust, slight |
| Maintainability | sqlc codegen (fast query iteration); CI ~1 min | dulak hand-written queries (no codegen drift); CI ~9 min | Tradeoff |

Bottom line: operations are at parity — pick by language and iteration
style, not by checklist.

### Full-app benchmark (Dec 2026)

Same apps, same machine (Apple M4, 10 cores, localhost), release binaries,
`wrk -t4 -c100 -d10s`, `APP_ENV=dev` (no CSRF), fresh file DB,
100 seeded todos for the DB tests (authed via cookie). Re-benched after
middleware scoping (Dec 2026); trivial-endpoint numbers move ±15% run to
run on a laptop — read deltas, not absolutes:

| endpoint | Go (`fondasi`) | Rust (`fondasi-rust`) |
|---|---|---|
| `GET /healthz` (2B + DB ping) | 111k rps | 93k rps |
| `GET /.well-known/security.txt` | 112k rps | 118k rps |
| `POST /logout` (form + redirect, rate-limit dominated) | 104k rps | 85k rps |
| `GET /` (SSR home) | 104k rps | 106k rps |
| `GET /static/favicon.svg` | 84k rps | 77k rps |
| `GET /todos` (2× SELECT + SSR) | 47k rps | 59k rps |
| `POST /todos` (INSERT, successful/s, count-verified) | ~10k/s | ~28k/s |

| build | Go | Rust |
|---|---|---|
| cold build | 5.5s | 32.4s (release) / 15.7s (debug) |
| incremental rebuild | 0.15s | 5.4s (release) / 1.6s (debug) |
| binary | 16MB | 9.8MB (release) / 29MB (debug) |

Takeaways: trivial endpoints tie within run variance (both saturate,
neither taxes the framework); the DB-backed page favors Rust (+26% todos
list) and concurrent writes favor Rust ~2.8× in count-verified inserts/s.
Scoping flash/session/CSRF/CSP off the machine endpoints (same-day, same
protocol) lifted `/healthz` 90k→93k and `security.txt` 103k→118k — the
remaining gap to a bare route is header bytes and the always-on
observability layers (request-id, access log), not the DB layer.
Flipping the new `ACCESS_LOG=false` knob confirms it (94k→137k, matching
the fully-bare 135k ablation).
An earlier run also
caught Go silently dropping ~95% of concurrent writes (SQLite pragmas landed on
random pool connections only) — fixed via `_pragma` in the DSN, alongside a
static-path traversal guard and write-error propagation in both apps.

### Deploy parity + live update check (Dec 2026)

Both repos now deploy the same way: cross-compile on your machine
(Go: `GOOS/GOARCH`, pure-Go sqlite — no extra toolchain; Rust: rustls
+ zig wrappers), upload binary + `web/` + `migrations/` to `/tmp`,
verify the hash, stop, keep `server.prev`, swap, start. Nothing is
ever built on the server. Live-tested on the same VPS box:

| | Go (`fondasi`) | Rust (`fondasi-rust`) |
|---|---|---|
| stop → start | 0.27s | 0.27s |
| user-visible downtime | <0.5s (2 of 246 origin probes failed) | <1s (1 of 242 probes via Cloudflare failed) |
| rollback | `server.prev` in prompt (mechanism live-tested on Rust) | `server.prev` live-tested |

Quick perf spot-check the same day (release binaries, same Apple
Silicon 10-core box, `wrk -t4 -c50 -d15s`, anon pages, empty DB —
narrower than the full-app table above, read as confirmation not
replacement): `/healthz` ~89k rps (Go) vs ~93k (Rust); `/` ~71k vs
~101k. Same conclusion: trivial endpoints tie, SSR render favors Rust.

Older micro-benchmarks ([best-framework](https://github.com/maulanashalihin/best-framework))
point the same way: trivial endpoints tie, SSR render favors askama ~2.5x.

## configuration

Same names as fondasi Go (`.env` files are interchangeable):

| var | default | notes |
|---|---|---|
| `PORT` | `8081` | listen port |
| `DB_PATH` | `./data/app.db` | SQLite file (WAL) |
| `BASE_URL` | `http://localhost:8081` | used in email links; `https://` also turns on the HTTP→HTTPS redirect + HSTS |
| `APP_ENV` | `dev` | `prod` enables CSRF + Secure cookies |
| `EMAIL_DRIVER` | `log` | `log` \| `smtp` \| `resend` \| `cloudflare` |
| `REQUIRE_EMAIL_VERIFICATION` | `true` | `false` = register logs straight in |
| `ACCESS_LOG` | `true` | `true` \| `false` \| `errors` = per-request access log (`errors` = only 4xx/5xx; quiet prod behind a proxy). Old boolean files keep working; Go port reads it as on/off |
| `LOG_LEVEL` | `info` | tracing verbosity (`error\|warn\|info\|debug\|trace`, EnvFilter directives allowed). `RUST_LOG`, when set, overrides it — same contract the Go port will adopt |
| `TRUST_PROXY` | `false` | `true` = trust `CF-Connecting-IP` / `X-Forwarded-For` for rate limit (set when behind Cloudflare/Caddy; firewall origin to those proxies so headers can't be spoofed direct) |
| `FROM_EMAIL` | `noreply@example.com` | sender address |
| `SMTP_URL` | — | `smtp://user:pass@host:587` |
| `RESEND_API_KEY` | — | `re_...` |
| `CF_API_TOKEN` / `CF_ACCOUNT_ID` | — | Cloudflare Email Service |
| `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` | — | Google OAuth (both or none; unset = button hidden) |

Email drivers (`EMAIL_DRIVER=log|smtp|resend|cloudflare` in `.env`):

- `log`: print to stdout via tracing (dev default — links land in the dev log)
- `smtp`: `SMTP_URL=smtp://user:pass@host:587`, `FROM_EMAIL=...`
- `resend`: `RESEND_API_KEY=re_...` → POST `https://api.resend.com/emails`
- `cloudflare`: `CF_API_TOKEN` + `CF_ACCOUNT_ID` → POST `https://api.cloudflare.com/client/v4/accounts/{id}/email/sending/send`

Forgot-password always replies success (prevents user enumeration).

Google OAuth setup (optional — login button hidden when unset):

1. [Google Cloud Console](https://console.cloud.google.com/) → APIs & Services → Credentials → Create Credentials → OAuth client ID (Web application).
2. Authorized redirect URI: `{BASE_URL}/auth/google/callback` (e.g. `http://localhost:8081/auth/google/callback` in dev).
3. Set `GOOGLE_CLIENT_ID` + `GOOGLE_CLIENT_SECRET` in `.env` (both or none — half-configured refuses to boot).

Prod refuses to boot with `EMAIL_DRIVER=log` or a localhost `BASE_URL`.

## development

### structure

```
src/main.rs        # entry: load config → validate → migrate → purge → serve + graceful shutdown
src/config.rs      # validated env config
src/db.rs          # open + per-worker read connections + single-writer thread (group commit) + migrate; ntex HttpServiceConfig does idle-reap (120s) / write timeout (420s)
src/db/<domain>.rs # ONE typed fn per query, raw SQL (dulak pattern, NOT codegen)
src/auth|mail|cookies|assets|templates
src/middleware/    # flash, session, csrf, security, ratelimit, requestid
src/handler/       # one file per domain: auth, todos, notes, errors, api (REST v1), device (RFC 8628), api_keys (+ testsupport for tests)
migrations/        # rusqlite_migration, embedded in the binary (00001–00012)
web/assets/        # input.css + app.js + theme.js + favicon.svg + package.json (sources, edited; app.js always bundled, *.ts/*.tsx each become a bundle, npm opt-in via `just js`)
web/static/         # build outputs, committed (app.css via `just css`, app.js + theme.js + favicon.svg via `just js`/build.rs) + hashed copies + manifest.json (release-only, gitignored) — never place hand files here
web/public/         # hand-placed files (images via `/public/<name>`; `skills/` HTTP agent skill catalog — committed, served as-is, no build step)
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
- Extra: `just smoke` (5-step live smoke test), `just css` (rebuild `app.css`; tailwind binary auto-downloads to `.tools/` on first run), `just js` (bundle `app.js` + any `*.ts`/`*.tsx` entries, copy `theme.js`; esbuild binary auto-downloads the same way; `npm install` in `web/assets/` only needed when you import npm packages).
- Editing `*.rs`/`*.html`/`*.css`/`*.svg` rebuilds automatically, no manual restart — including the background server. Never run both at once: `dev-bg` refuses when the port is taken, `dev` refuses when the agent lock is live.

### testing

```sh
cargo test --workspace            # unit + handler E2E (oneshot, temp-file DBs) + tools
cargo clippy --workspace --all-targets --tests -- -D warnings
```

Coverage (llvm-cov) uploads to Codecov from CI on every push to `main`
— public badge, currently 99% line coverage.

## deploy

You need: a VPS with SSH access, this repo pushed to GitHub, and
optionally a domain (write `none` in the prompt if you don't have one —
the app will run on `http://SERVER_IP:PORT`).

### How it works — deploy theory in 30 seconds

The server is deliberately dumb: it only stores the finished app
(binary + web files + database) and runs it. Nothing is ever built or
edited on the server — no toolchain, no git clone, no surprises.

Every deploy and update follows the same parcel analogy:

1. **Build at home.** Your machine cross-compiles the Linux binary and
   bundles the web assets, then checks the parcel is complete (binary
   hash + every hashed file listed in `manifest.json`).
2. **Ship, then verify.** The agent uploads to `/tmp` on the server and
   re-checks the hash — a corrupted upload is caught before anything stops.
3. **Swap in under a second.** Stop the service, keep the old binary as
   `server.prev`, move the new files in, start. Measured stop-to-start:
   0.27s; users notice <1s.
4. **Rollback is one copy.** If health checks fail, the previous binary
   is restored in seconds. The database was backed up first, so data can
   come back too.

### prompts/: the checklist above, ready to reference

That whole flow lives in `prompts/` — one file per job. Pick by target:

| target | first deploy | routine update |
|---|---|---|
| bare VPS (systemd, primary) | `prompts/deploy-systemd.md` | `prompts/update-systemd.md` |
| single container (secondary) | `prompts/deploy-docker.md` | `prompts/update-docker.md` |
| HTTPS afterwards | `prompts/setup-caddy.md` or `prompts/setup-cloudflare.md` | — |

First-deploy prompts open with placeholders for you to fill (app name,
server IP, repo, domain-or-`none`, path, port); update prompts need no
editing at all — the first deploy wrote `deploy.env` (SSH address,
paths, port — gitignored, never commit it) and update prompts read it
back. Reference the file from your agent (`@prompts/...` in terminal,
or paste its contents in web chat), answer its questions,
read the green checks (matching hashes, healthz 200, all hashed assets
200, backup kept). Rollback steps are inside if anything is red — no
manual SSH or `systemctl` from you, ever.

The hard-won lessons live in the prompts, not in your head: stop
before overwriting (a running binary can't be replaced), verify the
hash before stopping anything, keep `server.prev` for instant
rollback, sync hashed assets as a set, and back up the DB exactly when
the deploy can change the schema or lose data (migration-manifest
gated — plain code deploys roll back by binary alone). Prompts are
versioned with the code, so instructions never go stale when the app
changes. If you can point at a file, you can deploy.

### Before you go live

- [ ] `EMAIL_DRIVER` is real (`smtp`/`resend`/`cloudflare`) — the app
      refuses to boot in prod with `log`
- [ ] `BASE_URL` is your `https://` domain (also required at boot)
- [ ] Backup safety net active per deploy prompt (daily dumps when
      litestream=none, else litestream file/s3) + pre-deploy snapshot
- [ ] Restore drill done once: copy the newest backup to `/tmp`, run
      `PRAGMA integrity_check` → ok (a backup you never restored is a guess)
- [ ] HTTPS in front (Cloudflare or Caddy) — required for Secure cookies + CSRF
- [ ] `TRUST_PROXY=true` when behind that proxy (else all users share one
      rate-limit bucket) — and the origin port reachable only via the proxy
- [ ] `cargo test` + clippy green on the commit you deploy
