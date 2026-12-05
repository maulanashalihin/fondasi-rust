# First deploy — Docker (single container, no compose file needed)

You don't need to understand Docker. Just edit the six placeholders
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
- `/opt/APP_NAME` → where to clone on the server (default `/opt/APP_NAME`)
- `APP_PORT` → pick a port (e.g. 8081, 8085, 9090)

Layout: the repo is cloned to the install path; the SQLite file lives
on the host at /var/lib/APP_NAME/app.db, bind-mounted to
/data/app.db (same path style as a systemd install — one mental model;
the container runs as non-root UID 65532, so the host dir must be
owned by UID 65532).
No .env file needed — config goes in as -e flags (see step 6).
Release build ~5-10 min on a small VPS on first deploy (compiles all
dependencies once; later builds reuse the cached dependency layer).

Deploy my APP_NAME app on my VPS using Docker. Here are the details:

- SSH: ssh USER@SERVER_IP
- App name: APP_NAME
- GitHub repo: https://github.com/YOUR_USER/YOUR_REPO.git
- Domain: your-domain.com (or "none" if no domain yet)
- Install path: /opt/APP_NAME
- App port: APP_PORT

Steps:
1. SSH into the server (any local OS — macOS Terminal, Linux shell,
   or Windows PowerShell with built-in OpenSSH; everything below
   runs on the Linux server).
2. Install Docker if not already installed (docker --version).
3. Check if the app port is already in use (ss -tlnp | grep APP_PORT).
   If it is, pick the next available port and use that instead.
4. Clone the repo to the install path. Create the data dir and give
   it to the container user (the image runs as non-root UID 65532):
   `mkdir -p /var/lib/APP_NAME && chown -R 65532:65532 /var/lib/APP_NAME`.
5. Build the image: `docker build -t APP_NAME:latest .`
   (askama templates + hashed assets + release binary all build inside;
   needs network. A failed build fails HERE, before traffic moves —
   read the output, never assume success).
6. Ask the user for the env values FIRST — do NOT silently default.
   Ask: real `https://...` domain (or `none`)? Email driver — `smtp`
   (need `SMTP_URL` + `FROM_EMAIL`), `resend` (`RESEND_API_KEY`), or
   `cloudflare` (`CF_API_TOKEN` + `CF_ACCOUNT_ID`)? Then run it
   (replace the email vars with the user's answers; smtp recommended):
   ```
   docker run -d --name APP_NAME-app --restart unless-stopped \
     -p APP_PORT:8081 \
     -e APP_ENV=prod -e BASE_URL=https://your-domain.com \
     -e EMAIL_DRIVER=smtp -e SMTP_URL=smtp://user:pass@host:587 \
     -e FROM_EMAIL=noreply@your-domain.com \
     -e REQUIRE_EMAIL_VERIFICATION=true \
     -e TRUST_PROXY=true \
     -e DB_PATH=/data/app.db \
     -v /var/lib/APP_NAME:/data \
     APP_NAME:latest
   ```
   (If no domain yet: BASE_URL=http://SERVER_IP:<port>. Never use
   EMAIL_DRIVER=log in prod — the app refuses to boot with it.
   Behind Cloudflare/Caddy: keep TRUST_PROXY=true.)
7. If the port is not in UFW rules, allow it: sudo ufw allow <port>/tcp.
8. Verify: curl http://localhost:<port>/healthz should return 200, and
   `docker logs APP_NAME-app` should show "listening" with
   no errors. The purge of expired tokens runs on every boot (check the
   log line "purge: removed ..."). Migrations run automatically at boot
   (refinery embeds them in the binary — no migrations dir needed).
9. Set up the daily purge+backup cron (SQLite has no replicas here — this
   is the only safety net). The DB file is directly on the host, so back
   it up live with the host's sqlite3 (`apt install -y sqlite3` if
   missing — the container itself has no sqlite3):
   ```
   (crontab -l 2>/dev/null; echo '0 3 * * * sqlite3 /var/lib/APP_NAME/app.db "DELETE FROM sessions WHERE expires_at < strftime('\%s','\''now'\''); DELETE FROM password_resets WHERE expires_at < strftime('\%s','\''now'\'') OR used_at IS NOT NULL; DELETE FROM email_verifications WHERE expires_at < strftime('\%s','\''now'\'') OR used_at IS NOT NULL;" && sqlite3 /var/lib/APP_NAME/app.db ".backup /var/backups/APP_NAME-daily-$(date +\%F).db" && ls -1t /var/backups/APP_NAME-daily-* | tail -n +8 | xargs -r rm -f') | crontab -
   ```
   Keeps 7 daily dumps. Offsite copy (rclone/restic) is strongly
   recommended on top — say so in your report if you didn't set one up.
10. Save these lines to a file called `deploy.env` in my local
    project root (NOT on the server) and make sure it is gitignored.
    Use the actual values from above (not the placeholders):
    ```
    DEPLOY_SSH=<the USER@SERVER_IP from above>
    DEPLOY_PATH=<the install path from above>
    DEPLOY_CONTAINER=APP_NAME-app
    DEPLOY_PORT=<the port you chose in step 3>
    ```
11. Tell me the status, the port used, and any issues.

> After the agent finishes, your app is live on the chosen port inside a
> container. For HTTPS, paste the setup-caddy.md or setup-cloudflare.md prompt.
