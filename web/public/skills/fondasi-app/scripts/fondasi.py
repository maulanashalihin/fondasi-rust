#!/usr/bin/env python3
"""Fondasi app client (skill script, python3 twin of fondasi.mjs).

Operate a fondasi-rust instance's todos/notes over REST API v1 with a
personal API token. Auth is device-flow first (RFC 8628): run --login,
the user approves in their browser, the token is saved to
~/.config/fondasi/credentials.json (mode 0600) — keys never pass
through chat. Manual alternative: create a key at
<base>/settings/api-keys and put it in $FONDASI_API_TOKEN.

Usage:
  fondasi.py [--base-url URL] --login [--no-wait]
  fondasi.py [--base-url URL] --login-finish
  fondasi.py [--base-url URL] --check-key
  fondasi.py [--base-url URL] todos list
  fondasi.py [--base-url URL] todos create "TITLE" [--done]
  fondasi.py [--base-url URL] todos update ID [--title T] [--done|--undone]
  fondasi.py [--base-url URL] todos delete ID
  fondasi.py [--base-url URL] notes list
  fondasi.py [--base-url URL] notes create "TITLE" [--body TEXT|--body-file PATH]
  fondasi.py [--base-url URL] notes update ID [--title T] [--body TEXT|--body-file PATH]
  fondasi.py [--base-url URL] notes delete ID
"""

import json
import os
import platform
import socket
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

DEFAULT_BASE = "http://localhost:8081"
USAGE = __doc__.strip()


def die(msg: str) -> None:
    print(f"error: {msg}", file=sys.stderr)
    sys.exit(1)


def call(base: str, key: str, method: str, path: str, body=None):
    data = None
    headers = {"Accept": "application/json"}
    if key:
        headers["Authorization"] = f"Bearer {key}"
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8") or "{}")
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            err = json.loads(raw).get("error", raw.strip())
        except Exception:
            err = raw.strip() or f"HTTP {e.code}"
        return e.code, {"error": err}
    except Exception as e:  # DNS, refused, TLS, timeout
        die(f"request to {base}{path} failed ({e}); is --base-url right and the server up?")


def config_dir() -> Path:
    xdg = os.environ.get("XDG_CONFIG_HOME", "").strip()
    if xdg:
        return Path(xdg) / "fondasi"
    return Path.home() / ".config" / "fondasi"


def credentials_path() -> Path:
    return config_dir() / "credentials.json"


def pending_path() -> Path:
    return config_dir() / "device-pending.json"


def write_private(path: Path, obj) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.chmod(path.parent, 0o700)
    except OSError:
        pass
    path.write_text(json.dumps(obj) + "\n", encoding="utf-8")
    try:
        os.chmod(path, 0o600)
    except OSError:
        pass


def load_credentials() -> dict:
    try:
        return json.loads(credentials_path().read_text(encoding="utf-8"))
    except Exception:
        return {}


def find_key() -> str:
    env = os.environ.get("FONDASI_API_TOKEN", "").strip()
    if env:
        return env
    return str(load_credentials().get("api_key", "")).strip()


def masked_key(key: str) -> str:
    return f"{key[:9]}…{key[-4:]}" if len(key) > 13 else "fondasi_…"


def save_credentials(key: str, base: str) -> None:
    write_private(credentials_path(), {"api_key": key, "base_url": base})


def resolve_base(flag_base: str) -> str:
    if flag_base:
        return flag_base.rstrip("/")
    env = os.environ.get("FONDASI_BASE_URL", "").strip()
    if env:
        return env.rstrip("/")
    saved = str(load_credentials().get("base_url", "")).strip()
    if saved:
        return saved.rstrip("/")
    return DEFAULT_BASE


def device_start(base: str) -> dict:
    host = socket.gethostname() or "this device"
    client_name = f"Fondasi skill — {host} ({platform.system() or 'unknown'})"
    code, resp = call(base, "", "POST", "/api/v1/device/start", {"client_name": client_name})
    if code != 200 or not resp.get("device_code"):
        die(f"could not start device login ({code}): {resp.get('error', 'unknown')}")
    pending = {
        "device_code": resp["device_code"],
        "user_code": resp["user_code"],
        "verification_url": resp["verification_url"],
        "interval": int(resp.get("interval") or 5),
        "expires_at": int(time.time()) + int(resp.get("expires_in") or 600),
        "base_url": base,
    }
    write_private(pending_path(), pending)
    print("Approve this agent on Fondasi:")
    print(f"  1. Open: {pending['verification_url']}")
    print(f"  2. Check this code matches your screen: {pending['user_code']}")
    print("  3. Click Approve (sign in first if asked), then come back here.")
    print("  (Never share this code; it expires in ~10 minutes.)")
    return pending


def load_pending() -> dict:
    try:
        return json.loads(pending_path().read_text(encoding="utf-8"))
    except Exception:
        sys.exit("error: no pending device login found — run: fondasi.py --login --no-wait")


def device_poll(pending: dict, timeout_secs: float) -> int:
    base = pending.get("base_url") or DEFAULT_BASE
    interval = int(pending.get("interval") or 5)
    deadline = min(time.time() + timeout_secs, float(pending.get("expires_at") or 0) or time.time() + timeout_secs)
    while True:
        code, resp = call(base, "", "POST", "/api/v1/device/token", {"device_code": pending["device_code"]})
        if code == 200 and (resp.get("api_key") or resp.get("access_token")):
            key = resp.get("api_key") or resp.get("access_token")
            save_credentials(key, base)
            try:
                pending_path().unlink()
            except OSError:
                pass
            print(f"OK: saved API key ({masked_key(key)}) to {credentials_path()}")
            return 0
        err = resp.get("error", "")
        if err == "access_denied":
            try:
                pending_path().unlink()
            except OSError:
                pass
            die("device login was denied — nothing was saved.")
        if err == "expired_token":
            try:
                pending_path().unlink()
            except OSError:
                pass
            die("device code expired or already used — run --login again.")
        if time.time() >= deadline:
            die(
                "timed out waiting for approval. If the code is still valid, "
                "run --login-finish to keep waiting; otherwise run --login to start over."
            )
        time.sleep(interval + 5 if err == "slow_down" else interval)


def ensure_key(base: str) -> str:
    """Saved key, or start a device login and stop with instructions."""
    key = find_key()
    if key:
        return key
    device_start(base)
    sys.exit(
        "No API key saved yet, so nothing ran. Approve the device above, then run:\n"
        "  fondasi.py --login-finish\n"
        "After that, --check-key and resource commands just work. (Manual alternative: create a key at "
        f"{base}/settings/api-keys and set $FONDASI_API_TOKEN, or save it to {credentials_path()} yourself.)"
    )


def print_result(code: int, resp: dict) -> int:
    if code >= 400:
        die(f"{resp.get('error', f'HTTP {code}')} (HTTP {code})")
    print(json.dumps(resp, indent=2, ensure_ascii=False))
    return 0


def parse_opts(args: list) -> tuple[list, dict]:
    """Split positionals from --flags; flags may appear anywhere."""
    pos, opt = [], {}
    i = 0
    while i < len(args):
        a = args[i]
        if a in ("--base-url", "--title", "--body", "--body-file"):
            if i + 1 >= len(args):
                die(f"{a} needs a value")
            opt[a[2:].replace("-", "_")] = args[i + 1]
            i += 2
        elif a in ("--done", "--undone", "--check-key", "--login", "--no-wait", "--login-finish"):
            opt[a[2:].replace("-", "_")] = True
            i += 1
        elif a in ("-h", "--help"):
            print(USAGE)
            sys.exit(0)
        elif a.startswith("--"):
            die(f"unknown flag {a}")
        else:
            pos.append(a)
            i += 1
    return pos, opt


def body_text(opt: dict) -> str:
    if "body_file" in opt:
        try:
            return Path(opt["body_file"]).read_text(encoding="utf-8")
        except Exception as e:
            die(f"cannot read --body-file: {e}")
    return opt.get("body", "")


def main(argv: list) -> int:
    pos, opt = parse_opts(argv)
    base = resolve_base(opt.get("base_url", ""))

    if opt.get("login"):
        pending = device_start(base)
        if opt.get("no_wait"):
            print("OK: device login started (--no-wait). Approve it, then run: fondasi.py --login-finish")
            return 0
        return device_poll(pending, timeout_secs=660)
    if opt.get("login_finish"):
        return device_poll(load_pending(), timeout_secs=660)
    if opt.get("check_key"):
        key = ensure_key(base)
        code, resp = call(base, key, "GET", "/api/v1/todos")
        if code != 200:
            die(f"key check failed: {resp.get('error', f'HTTP {code}')} (HTTP {code})")
        print(f"OK: key {masked_key(key)} works against {base} ({resp.get('count', 0)} todos visible)")
        return 0

    if len(pos) < 2:
        print(USAGE, file=sys.stderr)
        return 2
    resource, action = pos[0], pos[1]
    if resource not in ("todos", "notes"):
        die(f"unknown resource {resource!r} (want todos|notes)")
    key = ensure_key(base)
    item = "todo" if resource == "todos" else "note"
    base_path = f"/api/v1/{resource}"

    if action == "list":
        return print_result(*call(base, key, "GET", base_path))
    if action == "create":
        if len(pos) < 3:
            die(f'{resource} create needs a title: fondasi.py {resource} create "TITLE"')
        payload: dict = {"title": pos[2]}
        if resource == "todos":
            if opt.get("done"):
                payload["done"] = True
        else:
            payload["body"] = body_text(opt)
        return print_result(*call(base, key, "POST", base_path, payload))
    if action in ("update", "delete", "get"):
        if len(pos) < 3 or not pos[2].isdigit():
            die(f"{resource} {action} needs a numeric id")
        path = f"{base_path}/{pos[2]}"
        if action == "delete":
            return print_result(*call(base, key, "DELETE", path))
        if action == "get":
            return print_result(*call(base, key, "GET", path))
        payload = {}
        if "title" in opt:
            payload["title"] = opt["title"]
        if resource == "todos":
            if opt.get("done"):
                payload["done"] = True
            if opt.get("undone"):
                payload["done"] = False
        else:
            if "body" in opt or "body_file" in opt:
                payload["body"] = body_text(opt)
        if not payload:
            die(f"{resource} update needs --title/--done/--undone (todos) or --title/--body (notes)")
        return print_result(*call(base, key, "PUT", path, payload))
    die(f"unknown action {action!r} (want list|create|get|update|delete)")


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
