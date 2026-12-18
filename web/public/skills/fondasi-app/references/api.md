# Fondasi REST API v1 — contract

Base: `<instance>` (e.g. `https://demo.example.com` or `http://localhost:8081`).
Auth: `Authorization: Bearer fondasi_…` on every request below except
device start/poll. No cookies, no CSRF. Success:
`{"success":true, …}`. Error: `{"success":false,"error":"…"}` with
400 (bad body), 401 (missing/unknown/revoked key — indistinguishable),
404 (missing **or other owner's** row), 422 (validation).

Writes accept three encodings, same fields and validation:
`application/json`, `multipart/form-data`, `application/x-www-form-urlencoded`.

## Resources (owner-scoped)

| Route | Body fields | Notes |
|---|---|---|
| `GET /api/v1/todos` | — | `{success, todos:[{id,title,done}], count}` (most recent 100) |
| `POST /api/v1/todos` | `title` req, `done` bool opt | 201 `{success, todo}` |
| `GET /api/v1/todos/{id}` | — | `{success, todo}` |
| `PUT /api/v1/todos/{id}` | `title`, `done` — at least one | partial; `{success, todo}` |
| `DELETE /api/v1/todos/{id}` | — | `{success, deleted:true, id}` |
| `GET /api/v1/notes` | — | `{success, notes:[{id,title,body}], count}` |
| `POST /api/v1/notes` | `title` req, `body` opt | 201 `{success, note}` |
| `GET /api/v1/notes/{id}` | — | `{success, note}` |
| `PUT /api/v1/notes/{id}` | `title`, `body` — at least one | partial; omitted fields preserved |
| `DELETE /api/v1/notes/{id}` | — | `{success, deleted:true, id}` |

Validation (shared with the HTML UI): title required, ≤200 chars;
note body ≤5000 chars; binary-looking payloads rejected
(`title/body appears to be binary data, not text`).

## Device login (RFC 8628)

```bash
# 1. start (any client; rate-limited 30/min/IP)
curl -s -X POST $BASE/api/v1/device/start -H 'Content-Type: application/json' \
  -d '{"client_name":"my agent — host (Linux)"}'
# → {success, device_code, user_code:"ABCD-EFGH",
#    verification_url:"<BASE>/device?code=ABCD-EFGH", expires_in:600, interval:5}

# 2. user opens verification_url, signs in if asked, clicks Approve.

# 3. poll (respect interval; 429 slow_down means back off +5s)
curl -s -X POST $BASE/api/v1/device/token -H 'Content-Type: application/json' \
  -d '{"device_code":"<device_code>"}'
# pending: 428 authorization_pending · denied: 400 access_denied
#          expired/used: 400 expired_token
# approved (exactly once): {success, access_token:"fondasi_…", api_key:"fondasi_…", token_type:"Bearer"}
```

The raw key is parked server-side only between approval and the first
successful poll (cleared on consume/deny/expiry). Save it to a
0600 file (e.g. `~/.config/fondasi/credentials.json` as
`{"api_key":"…"}`) or `$FONDASI_API_TOKEN`; never commit or print it.

## curl-only CRUD (no runtime needed)

```bash
TOKEN=…  # from device login above, in your env — never in chat transcripts you keep
curl -s $BASE/api/v1/todos -H "Authorization: Bearer $TOKEN"
curl -s -X POST $BASE/api/v1/todos -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' -d '{"title":"from curl"}'
curl -s -X PUT $BASE/api/v1/todos/42 -H "Authorization: Bearer $TOKEN" \
  -F done=false   # multipart works too
curl -s -X DELETE $BASE/api/v1/notes/7 -H "Authorization: Bearer $TOKEN"
```

## Tokens

One row per credential (`api_tokens`): manual keys from
`<BASE>/settings/api-keys` or device-minted. Listing shows name +
`fondasi_••••<last4>` + created/last-used only. Revoke per key in
Settings — effective immediately (401 thereafter). `last_used_at`
refreshes at most hourly per token.
