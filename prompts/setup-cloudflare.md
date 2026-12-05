# After first deploy — Cloudflare (instead of Caddy)

Puts Cloudflare in front of the app: DNS + TLS + edge cache.
Needs a Cloudflare API token with: Zone → DNS → Edit, Zone → Read.
Create one at: https://dash.cloudflare.com/profile/api-tokens
(template: "Edit zone DNS", then add Zone → Read if missing)

Edit the four placeholders below, then paste to your AI agent.
For APP_PORT, use the port the app is actually running on
(check deploy.env or the deploy output).

Set up Cloudflare as the reverse proxy for my app. Here are
the details:

- Cloudflare API token: CLOUDFLARE_API_TOKEN
- Domain: your-domain.com
- Server IP: SERVER_IP
- App port: APP_PORT

Steps:
1. Use the Cloudflare API (https://api.cloudflare.com/client/v4)
   with the token above.
2. Find the zone ID for the domain.
3. Create an A record for the domain pointing to the server IP,
   with proxied: true (orange cloud). If an A record already exists,
   update it instead of creating a duplicate.
4. Set SSL/TLS mode to Flexible (edge terminates TLS, talks HTTP
   to the origin on the app port). Cloudflare forwards the visitor
   scheme in the X-Forwarded-Proto header, which the app already
   honors when marking session cookies Secure (TRUST_PROXY=true is
   already set per the deploy prompt) — no extra config needed.
5. Create TWO cache rules (phase http_request_cache_settings) so only
   static assets are served from the edge — HTML must NEVER be cached
   (pages differ per login state):
   - Rule 1 (`APP_NAME-cache-static`, e.g. `my-app-cache-static`):
     Expression: (http.request.uri.path starts_with "/static/")
     Eligible for cache; Edge TTL: 1 month, Browser TTL: respect
     origin. (Our /static/* files are content-hashed + immutable,
     so long edge TTL is safe.)
   - Rule 2 (`APP_NAME-cache-public`, e.g. `my-app-cache-public`):
     Expression: (http.request.uri.path starts_with "/public/")
     Eligible for cache; Edge TTL: 1 day, Browser TTL: respect
     origin. (/public/* images are plain names, so the edge must not
     outlive the origin's 1-day max-age.)
   HTML and /favicon.ico stay DYNAMIC (no rule matches them).
   Use the Rulesets API: PUT
   zones/:zone_id/rulesets/phases/http_request_cache_settings/entrypoint.
   That endpoint REPLACES all rules in the phase, so first GET the
   existing rules and append — do not wipe rules you did not create.
   (If the phase ruleset does not exist yet, create it first with
   kind "zone" and phase "http_request_cache_settings".)
6. On the server, set up UFW: allow OpenSSH; fetch the Cloudflare IP
   ranges from the API and allow them on the app port only; deny
   everything else on the app port; enable UFW.
7. Verify:
   - curl https://your-domain.com/healthz should return 200.
   - curl -sI https://your-domain.com/static/app.css twice: the
     second response should contain cf-cache-status: HIT (first may
     be MISS while the edge fills). (Find the real hashed filename
     in the HTML: curl -s https://your-domain.com/ | grep -o
     'app\.[0-9a-f]*\.css'.)
   - If the app serves /public/* images: curl -sI one of them twice,
     the second should also be HIT (edge TTL for /public is 1 day,
     matching the origin — a month-old edge entry would mean a
     misconfigured rule, not a stale file).
   - curl -sI https://your-domain.com/ must NOT return
     cf-cache-status: HIT (expect DYNAMIC/BYPASS/MISS — one user's
     HTML must never be served to another user).
   - CSRF smoke test: curl -X POST https://your-domain.com/login
     (no token) must return 400. A real browser login is the
     definitive check.
8. Tell me the status and any issues.
