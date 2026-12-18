---
name: fondasi-app
description: Operate a fondasi-rust instance (todos + notes) from an AI agent or CLI over REST API v1, using one-click device login (RFC 8628) — no API key ever passes through chat. Use when the user asks an agent to create/list/update/delete their todos or notes on a Fondasi instance, to sync agent work into the app, or to log an agent in. Do not use for building/deploying the app itself (use the repo's prompts), managing users/admin, or any data beyond todos/notes.
---

# Fondasi App (agent operations via REST API v1)

A fondasi-rust instance is agent-operable out of the box: personal API
tokens (`fondasi_…`) authenticate `GET|POST /api/v1/todos` and
`/api/v1/notes` CRUD, and the **device flow** mints a token after the
user approves in their browser — the key is never typed into chat, never
shown in a page, and can be revoked per-device under
`<base>/settings/api-keys`.

## Bootstrap (copied-prompt / URL mode)

If you were loaded from a local skill directory (the `scripts/` and
`references/` paths below exist next to this file), skip this section.
If you fetched this file from a URL, bootstrap the supporting files
from the **same base URL** (replace the `SKILL.md` filename):

```bash
BASE=<base-url-of-this-file>   # e.g. https://your-instance.example/public/skills/fondasi-app/
mkdir -p scripts references
curl -fsSL "$BASE/scripts/fondasi.py" -o scripts/fondasi.py
curl -fsSL "$BASE/scripts/fondasi.mjs" -o scripts/fondasi.mjs
curl -fsSL "$BASE/references/api.md" -o references/api.md
```

`fondasi.py` (python3) and `fondasi.mjs` (node ≥18; bun works too) are
identical-CLI twins — use whichever runtime exists. **No-runtime lane:**
`references/api.md` documents the identical flow as raw curl commands.

<Base URL resolution (first hit wins): `--base-url` flag →
`$FONDASI_BASE_URL` → base saved at device login → `http://localhost:8081`.>

## Auth — device login first (never ask the user to paste a key)

```bash
python3 scripts/fondasi.py --base-url <BASE> --login --no-wait
# → prints a verification URL + short user code. Show BOTH to the user and stop.
# …user signs in (if asked) and clicks Approve, matching the code…

python3 scripts/fondasi.py --login-finish     # collects the token once, saves it mode-0600
python3 scripts/fondasi.py --check-key        # → OK: key fondasi_…XXXX works …
```

Rules:

- **Never** ask the user to paste an API key into the chat, and never
  print a full key back. Report only the masked form (`fondasi_…wxyz`).
- One-shot form (`--login` without `--no-wait`) blocks polling until
  approval/timeout — prefer the two-step above in agent sessions so you
  can hand off and resume cleanly. The pending login lives in
  `~/.config/fondasi/device-pending.json` (0600) for `--login-finish`.
- Manual fallback (user prefers): they create a key at
  `<BASE>/settings/api-keys`, then either export `FONDASI_API_TOKEN`
  in the script's environment or save `{"api_key": "…"}` to
  `~/.config/fondasi/credentials.json`. Env var wins over the file.
- Revocation is the user's call: Settings → API keys → revoke. A
  revoked/mistyped key is indistinguishable from an unknown one (401).

## Using the API

```bash
python3 scripts/fondasi.py todos list
python3 scripts/fondasi.py todos create "ship the release" --done
python3 scripts/fondasi.py todos update 42 --undone
python3 scripts/fondasi.py notes create "meeting" --body-file notes.md
python3 scripts/fondasi.py notes update 7 --title "meeting (moved)"
python3 scripts/fondasi.py notes delete 7
```

- Every command prints the API's JSON response on stdout; errors go to
  stderr as `error: … (HTTP NNN)` with a non-zero exit. Validation is
  **422** (`title required`, length/binary checks — see `references/api.md`).
- Rows are owner-scoped: another account's id is a **404**, not a 403.
- PUT is partial: omitted fields keep their current values; an update
  with no fields is a 422 (`nothing to update`).
- Confirmation discipline: `create`/`update` are idempotent-safe to
  show the user before running; `delete` is destructive — name the id
  and title you are about to delete and get a yes first when a human
  asked vaguely ("clean up my list" is not consent for a specific row).

## Contract

Full endpoint/field/error reference: `references/api.md` (bootstrap it
with the scripts above). Highlights: base path `/api/v1/`, bearer auth
header `Authorization: Bearer fondasi_…`, JSON or
`multipart/form-data` or urlencoded bodies on writes, success envelope
`{"success":true, …}`, error envelope `{"success":false,"error":"…"}`.
