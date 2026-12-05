# Routine update — APP_NAME on systemd (no Docker)

Paste this file to your AI agent after pushing new code to GitHub.
The agent reads connection details from ./deploy.env (gitignored).
It backs up the DB first, then cross-builds locally + restarts.
Expect 1-3 minutes (local cross-compile is fast; upload + restart).
Local OS: macOS, Linux, or Windows (Windows uses cargo-zigbuild +
scp — see step 3).

Update my APP_NAME app. Read ./deploy.env for SSH, path, service, port.

APP_NAME in the commands below = your app name (last segment of DEPLOY_PATH,
same as DEPLOY_SERVICE).

Key facts (learned the hard way — do not improvise around these):
- The binary on the server is a LOCAL cross-compile product, NOT a
  server build. Never `cargo build` on the server (no toolchain there,
  no `target/` bloat, no waiting on a small VPS).
- A running binary cannot be overwritten ("Text file busy"): STOP the
  service BEFORE `cp`, START after. `restart` is not enough.
- `/opt/APP_NAME` holds only runtime artifacts (binary + `web/`),
  both synced from local. No git clone is kept on the server, so
  there is nothing to pull and no ownership split to maintain.
- Hashed web assets travel as a SET: `manifest.json` + every
  `web/static/*.<hash>.*` file. Syncing the manifest without its files
  (or vice versa) produces 404s on hashed URLs — and a hashed-URL 404
  used to be cached by the edge for a year (poison-404; the app now
  sends no-store on misses, but the edge may still hold old entries).
  NEVER cherry-pick individual static files. Always sync the whole
  `web/static/` dir.
- A dev-profile build (`cargo test`, `cargo clippy`, `just dev`) DELETES
  `web/static/manifest.json` + all hashed files (build.rs dev branch
  cleans them). So the release build must be the LAST local build step
  before upload. If you run any test/clippy after it, rebuild release
  again — and re-verify the manifest exists before uploading.
- Litestream (if set up at deploy — see DEPLOY_LITESTREAM in deploy.env):
  it tails the WAL, so a brief app stop during update is harmless. Never
  stop, disable, or remove it during an update; just verify it is still
  active in step 5.
- Windows locals: use `cargo zigbuild` instead of the `.sh` wrappers,
  `Get-FileHash -Algorithm MD5` instead of `md5sum`, and `scp -r`
  instead of `rsync` (see prompts/deploy-systemd.md steps 5-6 for
  the exact commands).

Steps:
1. SSH into the server. Verify the service is currently active
   (`systemctl is-active APP_NAME`). Check DEPLOY_LITESTREAM in
   deploy.env (none/file/s3) to know whether litestream should be
   running too. Rollback = the previous
   binary (step 4 keeps one), not git — record the local commit hash
   (`git rev-parse --short HEAD` on your machine) for the report.
2. BACKUP FIRST:
   the app sets a 5s busy timeout, so a live backup is safe.
   (`/etc/APP_NAME.env` is mode 600 and the DB dir is root-owned,
   so every command here needs sudo — without it `DB` comes out
   empty and the backup silently never happens.)
   ```
   DB=$(sudo grep DB_PATH /etc/APP_NAME.env | cut -d= -f2)
   sudo mkdir -p /var/backups
   sudo sqlite3 "$DB" ".backup /var/backups/APP_NAME-pre-$(date +%F-%H%M).db"
   ```
   Keep max 3 pre-update backups; delete the oldest in the same cycle:
   `ls -1t /var/backups/APP_NAME-pre-* | tail -n +4 | xargs -r rm -f`.
3. Cross-compile LOCALLY (repo root). Pick your OS:
   - macOS / Linux: generate the zig wrappers if missing
     (`sh tools/zigwrap/setup.sh` — they live in gitignored
     `.tools/`, never /tmp), export the four env vars from
     prompts/deploy-systemd.md step 5 (with `$PWD/.tools/zigwrap/`
     absolute paths — relative paths fail inside dependency build
     scripts). Then:
     ```
     cargo build --release --target x86_64-unknown-linux-gnu
     ```
   - Windows (PowerShell, repo root): no wrappers needed:
     ```
     cargo zigbuild --release --target x86_64-unknown-linux-gnu
     ```
   Verify `file target/.../release/APP_NAME` says ELF x86-64
   (macOS/Linux only — skip `file` on Windows), record the hash
   of the fresh binary (`md5sum` on macOS/Linux,
   `Get-FileHash -Algorithm MD5` on Windows), AND verify the web
   set is complete: `web/static/manifest.json` exists and every
   file it maps to exists on disk. If the manifest is missing,
   a dev build wiped it after your release build — rebuild release
   and check again.
   From here on: NO more cargo test/clippy/dev until after the upload.
4. Upload + install (server). ORDER MATTERS — stop first.
   Upload the binary ALONE first and verify its hash server-side
   immediately (a multi-file scp once silently skipped the binary
   while reporting success):
   ```
   scp target/x86_64-unknown-linux-gnu/release/APP_NAME <ssh>:/tmp/APP_NAME-server
   ssh <ssh> 'md5sum /tmp/APP_NAME-server'   # must match step 3
   ```
   Then sync the WHOLE static dir (never single files), PLUS the public
   dir right after (same rule — images travel as a set; the two syncs are
   one package, never update one without the other):
   - macOS / Linux (macOS ships rsync; minimal Linux may need
     `sudo apt install -y rsync` first):
     ```
     rsync -az web/static/ <ssh>:/tmp/APP_NAME-web-static/
     rsync -az web/public/ <ssh>:/tmp/APP_NAME-web-public/
     ```
   - Windows (PowerShell — no native rsync):
     ```
     scp -r web/static/ <ssh>:/tmp/APP_NAME-web-static/
     scp -r web/public/ <ssh>:/tmp/APP_NAME-web-public/
     ```
   then on the server (stop first, and keep the running binary for
   instant rollback BEFORE overwriting it):
   ```
   sudo systemctl stop APP_NAME
   sudo cp /opt/APP_NAME/server /opt/APP_NAME/server.prev
   sudo cp /tmp/APP_NAME-server /opt/APP_NAME/server
   sudo cp -r /tmp/APP_NAME-web-static/. /opt/APP_NAME/web/static/
   sudo cp -r /tmp/APP_NAME-web-public/. /opt/APP_NAME/web/public/
   sudo chown APP_NAME:APP_NAME /opt/APP_NAME/server /opt/APP_NAME/server.prev
   sudo chown -R APP_NAME:APP_NAME /opt/APP_NAME/web/static
   sudo chown -R APP_NAME:APP_NAME /opt/APP_NAME/web/public
   sudo chmod 755 /opt/APP_NAME/server
   sudo rm -rf /tmp/APP_NAME-server /tmp/APP_NAME-web-static /tmp/APP_NAME-web-public
   sudo systemctl start APP_NAME
   ```
   No rebuild on the server, no toolchain needed there.
5. Wait 5s, verify:
   - `systemctl is-active APP_NAME` → active
   - hash of `/opt/APP_NAME/server` matches the local hash from
     step 3 (`md5sum` on macOS/Linux, `Get-FileHash` on Windows)
   - if litestream was set up at deploy: `systemctl is-active litestream`
     → active
   - `curl http://localhost:<port>/healthz` → 200
   - journal shows the new boot + purge line (`journalctl -u APP_NAME -n 5`)
   - spot-check one public page (e.g. `/login` → 200).
   - HASHED-ASSET CHECK (catches an incomplete web sync — do not skip):
     fetch the homepage HTML through Cloudflare, extract every
     `/static/*.<hash>.*` URL, and curl each one: all must be 200.
     Any 404 here means the web sync missed files — re-sync step 4 (rsync / scp -r),
     then check whether the edge cached the 404 (origin
     `curl http://127.0.0.1/<url>` → 200 but public still 404 =
     stale edge entry → purge those URLs in Cloudflare dashboard →
     Caching → Purge Cache → Custom Purge).
6. If anything fails: `sudo cp /opt/APP_NAME/server.prev
   /opt/APP_NAME/server && sudo systemctl start APP_NAME`
   revives the previous version in seconds. If the DB is suspect,
   stop, restore the newest pre-update backup over the DB path,
   start, and report what broke (paste the journal). If that backup
   is also bad AND litestream exists, restore from the replica instead
   (`litestream restore` to the DB path while the app is stopped — see
   `litestream restore --help`), then start. Report which restore
   source was used.
7. Tell me the local commit hash, the matching hashes, health check
   results, hashed-asset check results, and backup kept.
