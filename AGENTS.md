# AGENTS.md — fondasi-rust

Guidelines for AI coding agents working on this repository.

## Stack

- **Rust 1.85** — ntex router (tokio backend, single-thread workers), rusqlite (bundled, no system libs): one inline read connection per worker + one writer thread with group commit (no pool, no spawn_blocking per query).
- **askama + HTMX + Alpine.js** — type-checked server templates, hypermedia partials, tiny client interactivity.
- **rusqlite_migration** — migrations in `migrations/` (`00001_users.sql` style, one table per file, `M::up(include_str!(...))` per file in `src/db.rs`), embedded in the binary (no codegen, no `make gen` step).
- **argon2** (RustCrypto PHC `$argon2id$v=19$m=65536,t=3,p=1` — keep these params, hashes must stay verifiable); DB sessions + HttpOnly cookies.
- **dulak pattern, NOT sqlc**: `src/db/<domain>.rs` holds ONE typed function per query over raw SQL. New query = new function + test in the same file.

## Layout

```
src/main.rs        # entry: load config → validate → migrate → purge → serve via ntex (HttpServiceConfig: 120s idle-keepalive reap + 420s write timeout — replaces the old custom serve.rs accept loop) + graceful drain
src/invariants.rs  # cfg(test) only: property tests encoding production-regression invariants (safe_next, binary heuristic, Unicode-expansion safety) — deterministic, no new deps; add new invariants HERE when a bug class is fixed
src/config.rs      # env config (PORT, DB_PATH, BASE_URL, EMAIL_*, TRUST_PROXY, ACCESS_LOG, LOG_LEVEL, SLOW_QUERY_MS) + Problems()/format_problems() table on boot fail
src/db.rs          # open + migrate + query() (inline reads on the per-worker connection) / write() (writes via the single writer thread, group commit) helpers (slow-query warn past threshold); Pool = shared handle (path + writer channel; read-conn count = ntex workers, DB_POOL_SIZE overrides); REGISTERED list (drift-catch: every migrations/*.sql must be registered)
src/db/<domain>.rs # users, sessions, resets, verifications, todos, notes (LIKE + FTS5), jobs, purge, tokens (named API tokens), device (RFC 8628 codes) — hand-written, ONE typed fn per query + test (dulak pattern, no codegen)
src/jobs.rs        # async mail queue: enqueue_mail + send_mail (async w/ sync fallback) + run_once/poison-drop + Start poller
src/auth/          # argon2 hash/verify, session + reset tokens (LOGIN_TTL 24h, REMEMBER_TTL 90d)
src/cookies.rs     # cookie parsing helpers
src/mail.rs        # drivers: log | smtp | resend | cloudflare
src/validate.rs    # form shape: Errors map, Required/IsEmail/MinLen/MaxLen + Register/LoginFormat/PasswordChange/Todo/Note
src/assets.rs      # prod hash manifest (path/file/hashed), plain fallback in dev
src/templates.rs   # Ctx + askama template structs (one per page/partial)
src/middleware/    # flash, session, csrf, security, ratelimit, requestid + ip (real_ip: CF-Connecting-IP > XFF > peer, only when TRUST_PROXY=true) + https (force_https 307 redirect + HSTS, only when BASE_URL is https)
src/handler/       # one file per domain: auth, todos, notes, admin (role-gated), errors, api (REST v1 todos/notes, Bearer), device (device-flow machine endpoints + /device approval page), api_keys (settings page) (+ testsupport for tests)
migrations/        # rusqlite_migration: 00001_name.sql, one table per file, one M::up entry per file in src/db.rs
web/assets/       # ALL hand sources, edited: input.css + app.js (entry, always bundled) + *.ts/*.tsx (each becomes web/static/<stem>.js) + theme.js (sync pre-paint, never bundled) + favicon.svg (hashed by build.rs) + package.json (npm deps, optional) + vendor/ (single-file libs, relative import)
web/static/       # 100% build outputs, committed: app.css (via `just css`) + app.js + theme.js + favicon.svg (via `just js` + build.rs dev copy) + hashed copies + manifest.json (release-only, gitignored) — never place hand files here
web/public/       # hand-placed files, committed sources, served as-is, no build step: images (og-image, thumbnails; 1-day cache via `/public/<name>`) + `skills/` HTTP skill catalog (`index.json` + `fondasi-app/` SKILL.md/references/scripts — agent-operable API client, shipped into scaffolded apps)
web/templates/    # *.html: layout + _*.html shell fragments (brand/nav/sidebar/drawer/header/toast) + pages + _list partials (askama, compiled)
tools/new          # `fondasi-new` app scaffolder (install time only)
tools/dev          # dev lifecycle manager (background/status/logs/stop/reset/css/js, pure Rust, cross-platform)
tools/backup       # `just backup`: VACUUM INTO snapshot + gzip + prune + S3 hint (see litestream.example.yml)
justfile           # thin wrapper: just <cmd> -> cargo run -p fondasi-dev -- <cmd>
```

## Commands

- Human: `just dev` (foreground + auto-reload, Ctrl+C to stop).
- Agent: `just dev-bg` (detached, lock `.fondasi/dev.json`), check `just dev-status`, logs `just dev-logs`, stop `just dev-stop`, restart `just dev-restart`, fresh DB `just dev-reset`.
- Extra: `just smoke` (5-step live smoke test against the running server), `just css` (rebuild `app.css` from `input.css`).
- All recipes call `tools/dev` (pure Rust, cross-platform — no bash/make needed). Without `just`, run `cargo run -p fondasi-dev -- <cmd>` from the repo root.
- NEVER run both at once: `dev-bg` refuses when a human occupies the port; `dev` refuses when the agent lock is live.
- If any command reports a port/lock conflict: STOP and resolve it (`dev-status`/`dev-stop`) — never work around it with `cargo run`, `cargo watch`, or a repeated manager call. Workarounds spawn orphan servers that fight over the port.
- Test: `cargo test --workspace` must be green + `cargo clippy --workspace --all-targets --tests -- -D warnings` clean before finishing.

## Dev server

- First `dev-bg`/`dev` run may take minutes (one-time `cargo-watch` compile) — wait for "Server ready", do NOT interrupt.
- You never source `.env` by hand — the manager loads it automatically (real env wins).
- Manager auto-downloads the tailwind binary (`.tools/`) on first `just css` — no manual setup.
- **DO NOT restart manually after editing `*.rs`/`*.html`/`*.css`/`*.js`/`*.svg`** — cargo watch auto-rebuilds + restarts, including the background server. Wait 2-3 seconds, then `just dev-status` to confirm.
- **Manual restart ONLY when:** (1) server crash/hang, (2) `.env`/env changed (env is read at startup), (3) files outside the watch scope changed.
- **Fresh DB:** `just dev-reset` (stop, delete local SQLite files, start — migrations re-run).

## Auth flows (do not break)

- Register/login/logout: `fondasi_session` cookie, `Secure` only when prod + direct TLS/proxy `X-Forwarded-Proto: https`.
- Email verification on by default (`REQUIRE_EMAIL_VERIFICATION=false` = auto-login). 24-hour single-use token; login is blocked until verified.
- Forgot always succeeds (anti-enumeration); SHA256 reset token, 1h expiry, single-use; password change = delete all sessions.
- CSRF active except in dev (`enforce` flag); test prod via app env=prod + expect 400.
- Rate limit: 20 req/min per IP on auth routes (anti login brute-force). Behind Cloudflare/Caddy set `TRUST_PROXY=true` so the real client IP (`CF-Connecting-IP`) is used — otherwise all users share the proxy's bucket. Never trust proxy headers on direct hits (spoofable).
- Post-auth redirects go through `handler::auth::safe_next` (same-origin absolute paths only; `//evil`, schemes, backslashes, whitespace/control → `/todos`). `require_auth` bounces to `/login?next=<encoded original URI>` so return flows (e.g. `/device?code=…` approval) survive login. The Google OAuth callback does NOT thread `next` yet (state-cookie work) — it always lands on the default.
- Personal API tokens (`fondasi_…`, SHA256 hashes in `api_tokens`, suffix-only in lists): manual minting/revoking at `/settings/api-keys`, or device-flow minting (`POST /api/v1/device/start` → user approves at `/device` → one poll collects the raw key; `pending_key` cleared on consume/deny/expiry, codes purged hourly). NEVER ask a user/agent to paste a raw key into chat in docs or flows you build — device login first, manual key creation second. `last_used_at` refreshes at most hourly per token.
- User-text validation includes `validate::looks_like_binary` (deterministic binary-as-text heuristic: ≥20 control chars >5% or U+FFFD >1%, ESC exempt) inside `todo`/`note` — the HTML forms and API v1 share it. Tune thresholds there, not per-handler.

## Forms, CSRF, flash (required for every new page)

- Every `method=POST` `<form>` MUST include `<input type="hidden" name="csrf_token" value="{{ csrf }}"/>` (rejected without it → 400, except in dev). Bare `hx-post` buttons without a form must send the `x-csrf-token` header instead (the token is exposed via `<meta name="csrf-token">` in layout).
- New pages build `templates::Ctx { title, desc, user, csrf, flash }` and render with `templates::page(&ctx, body)`; handlers get all of it from the `Ctx` extractor (`user`/`csrf`/`flash` + headers for cookies and TLS detection).
- Validation lives in `src/validate.rs` (`Errors` map + `Required`/`IsEmail`/`MinLen`/`MaxLen` + `Register`/`LoginFormat`/`PasswordChange`/`Todo`/`Note`). Handlers validate shape first, then DB. Auth pages use per-field errors (`email_err`/`password_err` + `top`) so input is preserved and errors show inline with `aria-invalid` + `role=alert`. HTMX failures return 200 + `@ErrorFragment`-style fragment (`ErrorFragmentT`), never a bare 4xx (htmx ignores 4xx silently). With `ENABLE_JSON_API` + `Accept: application/json`, mutations return JSON (`422 {"error"}` on validation).
- Read-once messages: `mw::flash::set_flash(&mut headers, "success"|"error"|"info", msg)` BEFORE redirect; rendered automatically by the flash block in layout. Never pass messages via query params.
- Reads run INLINE on the handler's per-worker connection (`s.read(|c| ...)` / `db::query`) — ntex workers are single-threaded, so the connection never hops threads; statements are cached by rusqlite. WRITES go through `db::write(&pool, |c| ...)` (single writer thread, group commit; closures must use `savepoint()`, never `transaction()`). Never call rusqlite on a connection from another worker/thread.
- Two route groups (split by `handler::is_machine_path` in the filters): `machine` (`/healthz`, `/events`, `/static`, `/public`, `/.well-known/*`, `/api/v1/*`, bench — no HTML, minimal security headers, NO flash/session/CSRF) vs `html` (everything else, full stack). New HTML pages are HTML by default; only add a path to `is_machine_path` what renders no HTML and needs no session. `/static` serves `web/static/` (hashed JS/CSS, immutable 1 year); `/public` serves `web/public/` (plain images — bounded 1-day shared cache, browser + Cloudflare HIT). API v1 lives in machine: Bearer `fondasi_…` named tokens only (no cookie/CSRF), owner-scoped 404s, JSON+multipart+urlencoded writes through one field-map + the same `validate::*` the HTML forms use; device start/poll are additionally IP-rate-limited (30/min).

## HTMX vs Alpine (decision rule)

- **HTMX (default):** anything needing the server — form submits, live search, pagination (`?page=N`), toggles/deletes, partial loads (`todos_list`), polling. Rule of thumb: *touches the database or needs fresh HTML from the server → HTMX.*
- **Alpine.js (sprinkles only):** purely local UI state with no round-trip — dropdowns, modals, tabs, show/hide, dismissible alerts, confirm dialogs, character counters. Rule: *no server data + nothing to persist → Alpine.* Alpine-gated markup MUST carry `x-cloak` (+ the `[x-cloak]` CSS rule) so nothing flashes unstyled before Alpine boots.
- **Never:** render lists from client-side JSON fetch (duplicates the partials — use HTMX partials), client-side routing, or business logic / security-relevant validation in Alpine (validate server-side; Alpine is progressive enhancement only). No `onclick="..."` attributes and no inline `<script>` blocks — both are blocked by our Content-Security-Policy; use external files + `hx-on:` handlers instead.

## Rendering rule (full page vs partial)

- **GET navigation always full-renders** (layout + body): search, pagination, edit pages, and every direct URL visit. URLs must work standalone — shareable, refresh-safe, no-JS.
- **Live updates swap partials:** `hx-get`/`hx-post` + server checks the `hx-request` header → returns the fragment only, else the full page. Same handler serves both — never a separate JSON endpoint.
- **State in the URL stays in the URL:** interactive filters use `hx-push-url="true"` so back-button/bookmark keep working (e.g. live search pushes `?q=`).
- **Forms always keep `method` + `action`** (plain-POST fallback). htmx is enhancement, not the only path — register/login/search must work with JS disabled.
- **Empty states live in the partial**, not the page shell — otherwise an hx swap wipes the message and shows a blank list.

## Testing

- `cargo test --workspace` must be green + `cargo clippy --workspace --all-targets --tests -- -D warnings` clean before finishing.
- Harness is `handler::testsupport::T` (async: `T::new`/`T::anon` are `.await`ed): `T::login(email)` = register→verify→login with automatic cookie jar; `get`/`post`/`hx_post` helpers; `T::anon(&state)` for logged-out cases; `q(&state, sql)` for scalar DB assertions.
- Tests run in dev mode (CSRF not enforced, so `post()` needs no token). Prod CSRF is tested by swapping `state.cfg` to `env="prod"` + a non-`log` email driver, rebuilding the router, and expecting 400 (see `prod_csrf` in `handler/auth.rs`).
- Test DB = temp file per test (`db::testutil::test_pool` / `Shared::test_with`), NEVER `:memory:` (each connection = a different DB). Static dir is also temp (`Shared.static_dir`).
- Cross-cutting invariants (open-redirect, binary heuristic thresholds, Unicode-expansion safety, next-encoding roundtrip) live in `src/invariants.rs` as dependency-free property tests — when you fix a bug class in production code, encode its invariant there next to the fix.
- NEVER index/slice a string using offsets taken from a TRANSFORMED copy of it. `to_lowercase()` can EXPAND characters (`İ` → i + combining dot, 2 bytes become 3), shifting every later byte index — applying such an index to the original panics (production slugpost-rust, Dec 2026). For case-insensitive search prefer `to_ascii_lowercase()` (byte-length preserving) or push folded chars into a fresh string as `fts_query` does; transforms used only for whole-string equality/display are fine.
- `handler::app()` is shared by main and tests — new routes/middleware are automatically covered, no drift possible.
- `cargo test --workspace` stays green; new features MUST add tests following the `T` pattern (register → act → assert DB + response, see `todos_ops`/`notes_ops`).

## Adding a feature (example: Posts)

Same 6 steps every time. Example: CRUD posts.

1. **DB**: `migrations/00007_posts.sql` + one `M::up(include_str!(...))` entry in `src/db.rs` (`Migrations::new`), then typed functions in `src/db/posts.rs` + unit tests in the same file (dulak pattern — one function per query, raw SQL). DB functions take `&Connection` and stay path-agnostic; rusqlite's per-connection statement cache does the reuse (per-worker reads and the writer thread each own their connection), with `db::exec_cached` available for fixed-SQL hot spots. Fast-forward only: no `down` — rollback = restore the SQLite file + redeploy the previous binary. NEVER edit a shipped migration (`00001_users.sql` is immutable once deployed) — always add a new `0000N_name.sql`, e.g. adding a column:
   ```sql
   -- migrations/00007_todo_due_date.sql
   ALTER TABLE todos ADD COLUMN due_date TEXT NOT NULL DEFAULT '';
   ```
   then append `M::up(include_str!("../migrations/00007_todo_due_date.sql"))` to `Migrations::new` in `src/db.rs`. SQLite `ALTER TABLE` is limited (no DROP COLUMN on old versions, no IF NOT EXISTS for ADD COLUMN) — one statement per file keeps failures obvious.
2. **Handlers**: `src/handler/posts.rs` — handler fns ONLY (take `&WorkerState` + `HttpRequest`, build `Ctx::from_request(&req)`; reads via `s.read`, writes via `db::write`), no route registration.
3. **Routes**: add a `register(cfg)` in the handler file, called from `handler::app()` (the single registry — never register elsewhere). One URL namespace per file; private pages are gated by the `is_authed_path` guard filter in `handler.rs`.
4. **Templates**: `templates/posts.html` (+ `templates/posts_list.html` partial for HTMX swaps). New pages use `templates::Ctx` + `page()`; every POST form gets the hidden `csrf_token` input.
5. **Tests**: `src/handler/` test using `testsupport::T` (`T::login` → act → assert DB + response, see `todos_ops`).
6. **Verify**: `cargo clippy --workspace --all-targets --tests -- -D warnings`, `cargo test --workspace`, manual check on dev server (auto-reloads — just wait 2-3s and refresh). Performance changes get A/B'd with the bench harness first: boot release with `ENABLE_BENCH=true`, seed user id 1, `wrk` read + write on `/bench/notes` (see `src/handler/bench.rs` header) — numbers before/after, no guessing.

## Design judgment (port, don't photocopy)

Existing app behavior (flows, auth semantics, copy, edge cases) is the
**functional** reference — never the visual spec. Blind 1:1 copies ship
decade-old taste. Rules:

- **Match behavior, judge visuals.** Copy flows/copy/edge-cases from the
  existing app; design every pixel as new work against the template's
  design language (see below).
- **Flag dated patterns BEFORE shipping.** If an existing pattern looks old
  (tinted full-width banners, bare error text, sharp boxes in a rounded
  system), say so up front and propose the modern alternative — never ship
  it and wait for screenshot complaints.
- **Note every visual deviation** (commit message is enough) so diffs
  stay intentional, never accidental.
- **Match the vibe of the current shell layout.** Whatever you make must
  look like it belongs to the existing shell (`web/templates/layout.html`):
  light, clean, subtle borders, black primary buttons, no foreign objects.
  A dark floating card in a light airy shell is a violation, not a feature —
  adapt the pattern to the shell, never the other way around.

### Follow the template's design language

The initial shell layout defines the language. New work must speak it:

- The visual language is beUI's token layer in `web/assets/input.css`
  (semantic tokens — `bg-background`, `text-foreground`, `border-border`,
  `bg-card`, `bg-primary`, `text-muted-foreground`, `text-destructive`,
  `bg-success`…). Use tokens only: never `gray-*`/`red-*`/`green-*` palette
  classes or `dark:` variants for themed surfaces (tokens flip under
  `.dark`; sole exception is the `dark:hidden`/`dark:block` theme-icon swap).
  Read `.agents/skills/beui-fondasi-rust/SKILL.md` before building or editing
  UI or porting a be-ui component — extend its page patterns/recipes, never
  invent new spacing/radius/shadow values — and stay server-rendered HTML
  (Askama + Alpine/HTMX), never a client component framework.
- If the current default is already consistent with it, keep it. Don't
  redesign for its own sake.
- Only exception: the user brings a new layout template — then follow
  that template instead.
- Prove it in the browser (light + dark + 360px) before calling it done.

## UX bar (must feel like a React app)

SSR + htmx/Alpine is an implementation choice, not a UX excuse. Every page
the agent generates MUST meet this bar:

- **In-place response.** Mutations and filters (create/toggle/delete/live
  search) swap only the affected region (`hx-target` + `hx-swap`) — never a
  full reload. Navigational state (pagination `?page=`, edit pages) may
  full-render since the URL itself changes.
- **Focus never stolen.** Live regions re-render around the focused input,
  never the input itself (swap `#list`, not the form). Test by typing in
  search while results update.
- **Loading is visible.** Any action that can take >~300ms gets an
  `hx-indicator` element; the `.htmx-indicator` CSS hook already exists in
  `web/assets/input.css`. No silent dead clicks.
- **Errors surface.** htmx swaps only 2xx — a 4xx/5xx leaves the UI
  unchanged and silent. Validate early (HTML `required`, lengths), and for
  server failures return a swappable error fragment (200 with an error
  banner partial), never a bare status the user can't see.
- **Every control has hover, focus-visible, active, and disabled states.**
  Disabled = `disabled:` styles + actually disabled, not just grey paint.
- **No emojis in UI.** No 🎉 ✅ ⚠️ in pages, buttons, flash messages, or
  empty states — it reads as AI slop. Use words, color, and spacing for
  tone; geometric glyphs (✓ ↩ × →) are fine when they function as icons.
- **Looks current, not cloned.** No Bootstrap-era tinted banners, no bare
  unstyled error text, no sharp boxes inside a rounded system. When in
  doubt, pick the modern pattern (see Design judgment above) and note the
  deviation.

## UI definition of done (no "asal jadi")

- Every interactive element MUST be clicked/toggled in a real browser
  (mobile 360px + desktop) before the work is called done — dropdowns,
  toggles, deletes, pagination, validation messages. Snapshots don't count.
- Console MUST be zero-error — check it in a real browser per the
  global browser ladder. A blocked CDN (wrong SRI, CSP) silently kills
  all JS behavior — this is how a dead dropdown shipped.
- After any CSS/template change, confirm each new utility exists in the
  BUILT CSS (`grep` `web/static/app.css`) and measure the affected
  computed spacing/size in the browser. Classes that live only in Rust
  strings are never scanned/generated — a footer once sat flush against
  its cards this way (`pb-12` existed only in `templates.rs`); the guard
  test `no_tailwind_classes_in_rust_sources` fails the suite if a utility
  string reappears in `src/**/*.rs`.
- Every control needs visible verified states: default, hover, focus
  (`focus-visible` ring), active/pressed, disabled, and empty. Screenshot
  the states, don't assume.
- Core flows (register/login/logout) MUST work with JS disabled.
  Enhanced flows (htmx swaps) MUST fail safe: no dead buttons, no
  invisible content when JS/CDN fails (`x-cloak` for Alpine-gated UI).

## File splitting rules

- `src/handler/`: one file per domain (`auth.rs`, `todos.rs`, `notes.rs`, `errors.rs`). Split past ±500 lines of non-test code — tests stay colocated in the same file (idiomatic Rust); all auth flows live in `auth.rs` as one unit, don't split by flow.
- `web/templates/`: one file per domain + `_list` partials for HTMX (`todos.html` vs `todos_list.html`). Full page vs partial: distinct suffixes, never generic names.
- CSS: source lives only in `web/assets/input.css`; `web/static/app.css` is build output (committed, rebuilt via `just css`) — never edit it by hand. Only `web/templates/**/*.html` is scanned (explicit `@source` + `@source not` for everything else in `input.css`); if you add a new text extension tailwind can read, add its `@source not` glob too, or prose words leak into `app.css` as junk utilities.
- JS: entries live in `web/assets/`: `app.js` (always bundled) + any `*.ts`/`*.tsx` (each bundles to `web/static/<stem>.js`; esbuild strips types WITHOUT type-checking — keep them simple) + `theme.js` (sync pre-paint, never bundled). All `web/static/*.js` are build outputs (committed, rebuilt via `just js` — esbuild binary auto-downloads to `.tools/` on first run, like tailwind; bundling falls back to plain copy so it never blocks dev) — never edit them by hand. npm is opt-in: one-time `npm install` in `web/assets/` (needs `node_modules/`; `package.json` + lockfile committed, `node_modules/` gitignored). Bare npm imports fail without it — `just js` then prints the hint and falls back to copy. Rule of thumb: single-file lib → drop it under `web/assets/vendor/` and import relatively; dependency graph (editor, charts, …) → `npm install` it. No Node on the server, no Dockerfile change (static outputs are committed).
- Scaffolder `tools/new` mirrors this layout: new gitignored build-output dirs or repo-only files go in its strip list; new build-relevant renames go in its `rename_crate` (currently `Cargo.toml` + `justfile` + `Dockerfile` + workspace members); new prose-heavy dirs also go in `input.css` `@source not`.
- Production assets: `build.rs` hashes every plain `*.js`/`*.css`/`*.svg` in `web/static/` (favicon.svg sourced from `web/assets/`, refreshed every build; theme.js included — never *bundled* but still hashed) → `manifest.json` ONLY on release builds; templates use `assets::path()` so output is plain (dev) or hashed (prod). New `just js` entries are picked up with no code change. Hashed files + `manifest.json` are build output — don't commit or edit them. `build.rs` MUST keep `cargo:rerun-if-changed=web/templates` (cargo doesn't know askama reads `.html` — without this the binary goes stale!).

## Deploy

- Follow `prompts/*.md` exactly (systemd or Docker; pre-deploy DB backup is migration-manifest-GATED in the update prompts — backup only when migrations changed or the change set can lose data, record the manifest only after step-5 checks pass; no purge cron — hourly in-app purge covers it).
- Migrations are embedded (rusqlite_migration) — no migrations folder on the server.
- Static dir is copied along (hashed + manifest from build.rs).
