# Routine update — Docker

No editing needed. The first deploy created deploy.env in your
project root (SSH address, server path, container, port).
Paste this to your AI agent each time you push new code.

Note: the app files live in a host bind mount
(/var/lib/APP_NAME), so sqlite3 on the HOST can back up live —
no container stop needed for backups (the app sets a 5s busy
timeout). Downtime (~1 minute) only happens at the swap in step 4;
say so up front.

APP_NAME in the commands below = your app name (the image/container
name prefix recorded at deploy: DEPLOY_CONTAINER is APP_NAME-app).

Read deploy.env, then update the app: SSH in and run everything below.
Stop on any failure, report — never force. `git status --short` in
DEPLOY_PATH must be EMPTY (no local mods) or stop.
(Local OS does not matter — every command below runs on the Linux
server over SSH; PowerShell, Terminal, or any shell is fine.)

1. Pre-flight (stop on any failure, report — never force):
   `git status --short` in DEPLOY_PATH must be EMPTY (no local mods)
   or stop. Record the active commit (`git rev-parse --short HEAD`)
   for rollback and the current image id (`docker images -q
   APP_NAME:latest` — the old image is your instant rollback). Then
   `git fetch` and check whether migrations ship:
   `git diff --name-only HEAD FETCH_HEAD -- migrations/` — remember
   the result for step 3.
2. Zero-impact build (old container keeps serving): `git pull`,
   `docker build -t APP_NAME:latest .` (askama + hashed assets +
   release binary all build inside; a failed build fails HERE, before
   traffic moves — read the output, never assume success).
3. Backup — ONLY if step 1 showed `migrations/*.sql` changes;
   code-only deploys skip this. The DB file is on the host
   (/var/lib/APP_NAME/app.db via bind mount), so back it up live —
   no container stop needed. If sqlite3 exists on the host, run:
   `mkdir -p /var/backups && sqlite3 /var/lib/APP_NAME/app.db
   ".backup /var/backups/APP_NAME-pre-$(date +%F-%H%M).db"`.
   Otherwise stop the container first and copy the whole dir:
   `docker stop $DEPLOY_CONTAINER && cp -r /var/lib/APP_NAME
   /tmp/APP_NAME-backup-$(date +%F-%H%M)`. Either way, keep max 3
   backups and delete the oldest in the same cycle.
4. Swap + gated verify: read the old container's exact config
   (`docker inspect $DEPLOY_CONTAINER` works on stopped containers
   too — env vars, volume mounts, port mappings; deploy.env does NOT
   store secrets, so read them here). Then remove the old container
   (`docker rm -f $DEPLOY_CONTAINER`) and re-run with identical -e
   flags, -v volume, and -p mapping. Poll
   http://localhost:$DEPLOY_PORT/healthz until 200 (retry, not a
   single shot); `docker logs` must show "listening" with no
   restart loop. Then spot-check `/` (200) and the login page.
5. Rollback (if 4 fails): `git checkout <commit from step 1>`,
   rebuild + recreate as in step 3, re-verify. As a faster fallback,
   `docker tag <image-id from step 1> APP_NAME:latest` + recreate skips
   the rebuild. Report.
