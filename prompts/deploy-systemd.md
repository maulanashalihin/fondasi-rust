# First deploy — APP_NAME on systemd (bare VPS)

You don't need to understand servers. Just edit the six placeholders
below, paste this entire file to your AI agent, and answer its questions.
The agent does every step including verification.

Placeholders to replace:

- `APP_NAME` → your app name = repo folder name, lowercase, no spaces
  (e.g. `my-app`). Must match the `name` in Cargo.toml (the scaffolder
  sets this for you). The system user, service, directories, image, and
  container names all derive from this.
- `USER@SERVER_IP` → your SSH login (e.g. root@203.0.113.5)
- `YOUR_USER/YOUR_REPO` → your GitHub repo (e.g. you/my-app)
- `your-domain.com` → your domain (or "none" if no domain yet)
- `/opt/APP_NAME` → where to install on the server (default `/opt/APP_NAME`)
- `APP_PORT` → pick a high port (e.g. 8085, 9090)

Build strategy: cross-compile LOCALLY with zig (~1 min on a fast laptop,
~12s incremental), then scp the binary up. Never `cargo build` on the
server (slow, and the server needs no Rust toolchain at all — only the
sqlite3 CLI for the backup cron). Total deploy: 1-3 minutes.
Works from macOS, Linux, and Windows (Windows uses cargo-zigbuild +
scp — see steps 5-6; no rsync needed).

Deploy my APP_NAME app on my VPS using systemd (no Docker). Here are
the details:

- SSH: ssh USER@SERVER_IP
- App name: APP_NAME
- GitHub repo: https://github.com/YOUR_USER/YOUR_REPO.git
- Domain: your-domain.com (or "none" if no domain yet)
- Install path: /opt/APP_NAME
- App port: APP_PORT

Steps:
1. Local prerequisites (once per machine — pick your OS):
   - All: `rustup target add x86_64-unknown-linux-gnu`.
   - macOS: `brew install zig`.
   - Linux: install `zig` from your package manager or ziglang.org.
   - Windows (PowerShell): `winget install zig.zig` (or scoop/choco),
     plus `cargo install cargo-zigbuild` (it handles the wrapper
     logic — the `.sh` wrappers in step 5 do not run on native
     Windows). OpenSSH is built into Windows 10+, so `ssh`/`scp`
     work directly in PowerShell.
   Verify: `zig --version` and `rustup target list --installed`
   shows the gnu target.
2. SSH into the server. Install only the sqlite3 CLI:
   `sudo apt-get install -y sqlite3` (backup cron only; the app uses
   bundled SQLite, no Rust toolchain, no build tools needed server-side).
3. Create a system user + directories:
   `useradd -r -s /usr/sbin/nologin APP_NAME`,
   `mkdir -p /opt/APP_NAME /var/lib/APP_NAME /var/backups`,
   `chown -R APP_NAME:APP_NAME /opt/APP_NAME /var/lib/APP_NAME`.
   (No migrations dir needed — migrations are embedded in the binary.
   No git clone on the server — the binary + `web/` are synced from
   local, so there is nothing to pull and no ownership split.)
4. Check if the app port is already in use (ss -tlnp | grep APP_PORT).
   If it is, pick the next available port and use that instead.
5. Cross-compile LOCALLY (from the repo root — never on the server).
   Pick your OS:
   - macOS / Linux: generate the zig wrappers once (they strip the
     `--target=` triple cc-rs appends, which zig cannot parse).
     They live in `.tools/` (gitignored, survives /tmp cleanups)
     via the checked-in script:
     ```
     sh tools/zigwrap/setup.sh
     ```
     Then build (absolute paths — build scripts run with a different
     cwd, so relative paths fail):
     ```
     export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=$PWD/.tools/zigwrap/zig-cc
     export CC_x86_64_unknown_linux_gnu=$PWD/.tools/zigwrap/zig-cc
     export CXX_x86_64_unknown_linux_gnu=$PWD/.tools/zigwrap/zig-cxx
     export AR_x86_64_unknown_linux_gnu=$PWD/.tools/zigwrap/zig-ar
     cargo build --release --target x86_64-unknown-linux-gnu
     ```
   - Windows (PowerShell, repo root): `cargo-zigbuild` handles the
     wrapper logic for you — no `setup.sh` (it cannot run natively
     on Windows):
     ```
     cargo zigbuild --release --target x86_64-unknown-linux-gnu
     ```
   Verify (all OS): `web/static/manifest.json` must exist (a
   dev-profile build wipes it — if missing, rebuild release), and
   record the binary's hash — `md5sum
   target/x86_64-unknown-linux-gnu/release/APP_NAME` on
   macOS/Linux, `Get-FileHash -Algorithm MD5
   target/x86_64-unknown-linux-gnu/release/APP_NAME` on
   Windows. macOS/Linux extra: `file
   target/x86_64-unknown-linux-gnu/release/APP_NAME` must say
   `ELF 64-bit ... x86-64` (no `file` on stock Windows — skip it,
   the server-side hash check in step 6 still catches a bad binary).
   (~1 min; deps are cached after the first build.)
6. Upload the binary ALONE first and verify its hash server-side
   immediately (a multi-file scp once silently skipped the binary
   while reporting success):
   ```
   scp target/x86_64-unknown-linux-gnu/release/APP_NAME <ssh>:/tmp/APP_NAME-server
   ssh <ssh> 'md5sum /tmp/APP_NAME-server'   # must match the step 5 hash
   ```
   Then sync the WHOLE static dir (never single files — hashed assets
   travel as a set with `manifest.json`), PLUS the public dir right after
   (same rule — images travel as a set; the two syncs are one package,
   never update one without the other):
   - macOS / Linux (macOS ships rsync; minimal Linux may need
     `sudo apt install -y rsync` first):
     ```
     rsync -az web/static/ <ssh>:/tmp/APP_NAME-web-static/
     rsync -az web/public/ <ssh>:/tmp/APP_NAME-web-public/
     ```
   - Windows (PowerShell — no native rsync; `scp` ships with Windows):
     ```
     scp -r web/static/ <ssh>:/tmp/APP_NAME-web-static/
     scp -r web/public/ <ssh>:/tmp/APP_NAME-web-public/
     ```
   then on the server:
   ```
   sudo cp /tmp/APP_NAME-server /opt/APP_NAME/server
   sudo cp -r /tmp/APP_NAME-web-static/. /opt/APP_NAME/web/static/
   sudo cp -r /tmp/APP_NAME-web-public/. /opt/APP_NAME/web/public/
   sudo chown APP_NAME:APP_NAME /opt/APP_NAME/server
   sudo chown -R APP_NAME:APP_NAME /opt/APP_NAME/web/static
   sudo chown -R APP_NAME:APP_NAME /opt/APP_NAME/web/public
   sudo chmod 755 /opt/APP_NAME/server
   sudo rm -rf /tmp/APP_NAME-server /tmp/APP_NAME-web-static /tmp/APP_NAME-web-public
   ```
   No rebuild on the server, no toolchain needed there.
7. Ask the user for the env values FIRST — do NOT silently default to
   dev+log. Ask these two questions (stop and wait for the answer):
   - Domain: the real `https://...` domain (or `none` if no domain yet)?
   - Email driver: `smtp` (need `SMTP_URL` + `FROM_EMAIL`), `resend`
     (need `RESEND_API_KEY`), or `cloudflare` (need `CF_API_TOKEN` +
     `CF_ACCOUNT_ID`)?
   Then write /etc/APP_NAME.env (owner APP_NAME:APP_NAME, mode 600):
   - PORT=<the port you chose>
   - DB_PATH=/var/lib/APP_NAME/app.db
   - BASE_URL=https://your-domain.com (or http://SERVER_IP:<port> if none)
   - APP_ENV=prod (refuses to boot with EMAIL_DRIVER=log or a localhost
     BASE_URL — on purpose). Demo only (no domain AND no real email):
     APP_ENV=dev + EMAIL_DRIVER=log + REQUIRE_EMAIL_VERIFICATION=false,
     and warn the user this instance is NOT public-ready.
   - EMAIL_DRIVER + credentials from the user's answer (smtp recommended
     to start; see README). Behind Cloudflare/Caddy proxying: TRUST_PROXY=true.
   - REQUIRE_EMAIL_VERIFICATION=false (demo) or true (production).
   The binary reads env from the environment; the systemd unit passes it.
8. Create /etc/systemd/system/APP_NAME.service (service name is always
   `APP_NAME` regardless of install path):
   ```
   [Unit]
   Description=APP_NAME web app
   After=network.target

   [Service]
   Type=simple
   User=APP_NAME
   WorkingDirectory=/opt/APP_NAME
   EnvironmentFile=/etc/APP_NAME.env
   ExecStart=/opt/APP_NAME/server
   Restart=on-failure
   RestartSec=5
   NoNewPrivileges=true
   ProtectSystem=strict
   ProtectHome=true
   PrivateTmp=true
   ReadWritePaths=/var/lib/APP_NAME

   [Install]
   WantedBy=multi-user.target
   ```
   (WorkingDirectory MUST be /opt/APP_NAME — the app reads ./web/static from there.
   DB writes go to /var/lib/APP_NAME, hence ReadWritePaths.
   Migrations need no working dir — already embedded in the binary.
   High ports need no extra capabilities. If you ever move to port 80,
   add `AmbientCapabilities=CAP_NET_BIND_SERVICE` +
   `CapabilityBoundingSet=CAP_NET_BIND_SERVICE` — NoNewPrivileges=true
   strips file-based setcap, so AmbientCapabilities is the only way.)
9. Enable and start: `systemctl daemon-reload && systemctl enable --now APP_NAME`.
10. If the port is not in UFW rules, allow it: `sudo ufw allow <port>/tcp`.
11. Verify: curl http://localhost:<port>/healthz should return 200, and the
    journal should show "listening" with no errors
    (`journalctl -u APP_NAME -e`). Purge expired tokens runs on every
    boot (check the log line "purge: removed ...").
    - HASHED-ASSET CHECK: fetch the homepage HTML, extract every
      `/static/*.<hash>.*` URL, curl each one: all must be 200.
12. Backups: a purge cron (ALWAYS) + one replica decision (ask first).
    a. Install the purge cron — token hygiene, always needed whether or not
       there are backups (the app also purges on boot, but a long-running
       server needs this). Needs sqlite3 on the server:
       ```
       (crontab -l 2>/dev/null; echo '0 3 * * * sqlite3 /var/lib/APP_NAME/app.db "DELETE FROM sessions WHERE expires_at < strftime('\''\%s'\'','\''now'\''); DELETE FROM password_resets WHERE expires_at < strftime('\''\%s'\'','\''now'\'') OR used_at IS NOT NULL; DELETE FROM email_verifications WHERE expires_at < strftime('\''\%s'\'','\''now'\'') OR used_at IS NOT NULL;"') | crontab -
       ```
    b. Ask the user (stop and wait — like step 7). Litestream replicates
       SQLite continuously: point-in-time recovery with seconds of data loss
       instead of a day. The repo ships the config template
       (`litestream.example.yml`). Options:
       - `none` — local dumps only (default for demo, no signup; but the
         backups die together with the VPS).
       - `file` — replica on the same server (`file:///var/backups/litestream`).
         No signup, instant local point-in-time recovery, survives DB
         corruption — but NOT disk/VPS loss.
       - `s3` — true offsite (survives VPS loss). Needs endpoint + bucket +
         keys. Cheap options: **R2 (recommended** — free ~10 GB, zero egress
         fees so restores cost nothing, `region: auto`; natural if Cloudflare
         is already in front) / **B2** (cheap, small free tier) / other
         S3-compatible (needs its endpoint URL). Wrong fit: Wasabi for WAL
         (90-day minimum-retention billing vs a ~72h retention window — you
         pay for already-deleted segments; it suits static dumps, not litestream).
    c. If the answer is `none`: this is the ONLY safety net — add the daily
       full dump (keep all 7):
       ```
       (crontab -l 2>/dev/null; echo '0 4 * * * sqlite3 /var/lib/APP_NAME/app.db ".backup /var/backups/APP_NAME-daily-$(date +\%F).db" && ls -1t /var/backups/APP_NAME-daily-* | tail -n +8 | xargs -r rm -f') | crontab -
       ```
    d. If the answer is `file` or `s3`: NO local daily dumps — litestream
       (step 13) is the safety net. Remember the choice for step 14:
       DEPLOY_LITESTREAM=none/file/s3.
13. Litestream setup — ONLY if step 12 answer was `file` or `s3`
    (skip entirely if `none`).
    a. Install: fetch the pinned release tarball (linux-amd64) from
       github.com/benbjohnson/litestream releases (check litestream.io for
       the latest stable; record the version in your report). Extract the
       `litestream` binary to /usr/local/bin, `chmod +x`, verify
       `litestream version`.
    b. Config: follow the repo's `litestream.example.yml` into
       /etc/litestream.yml (owner APP_NAME:APP_NAME, mode 600 —
       it holds secrets):
       - path: /var/lib/APP_NAME/app.db, sync-interval 10s,
         retention 72h (same as the example).
       - `file`: one replica `url: file:///var/backups/litestream`
         (`mkdir -p`, chown APP_NAME:APP_NAME).
       - `s3`: one replica `url: s3://<bucket>/app.db` with the endpoint +
         keys from the user's answers (R2: https://<account>.r2.cloudflarestorage.com
         with `region: auto`).
    c. Service /etc/systemd/system/litestream.service:
       ```
       [Unit]
       Description=litestream SQLite replication
       After=network.target APP_NAME.service

       [Service]
       Type=simple
       User=APP_NAME
       ExecStart=/usr/local/bin/litestream replicate -config /etc/litestream.yml
       Restart=on-failure
       RestartSec=5

       [Install]
       WantedBy=multi-user.target
       ```
       Then `systemctl daemon-reload && systemctl enable --now litestream`.
    d. Verify (do not skip): `systemctl is-active litestream` → active;
       `litestream snapshots -config /etc/litestream.yml` must list snapshots
       (if flags differ by version, consult `litestream --help`);
       restore drill: restore to /tmp/litestream-restore-test.db (see
       `litestream restore --help`), confirm
       `sqlite3 /tmp/litestream-restore-test.db 'PRAGMA integrity_check'`
       → ok, then delete the test file. If ANY of this fails, fall back to
       `none` (install the daily-dump cron from step 12c) and say so in the
       report — never leave a half-working replicator behind.
14. Save these five lines to `deploy.env` in the project root (gitignored):
    ```
    DEPLOY_SSH=<USER@SERVER_IP>
    DEPLOY_PATH=/opt/APP_NAME
    DEPLOY_SERVICE=APP_NAME
    DEPLOY_PORT=<port>
    DEPLOY_LITESTREAM=<none|file|s3 from step 12>
    ```
15. Tell me the status, the port used, the backup setup (none + 7 daily dumps,
    or litestream file/s3 + snapshots verified), and any issues.

> After the agent finishes, your app is live on the chosen port.
> For HTTPS, paste the setup-caddy.md or setup-cloudflare.md prompt.
