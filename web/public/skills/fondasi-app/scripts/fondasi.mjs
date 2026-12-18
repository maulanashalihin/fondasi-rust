#!/usr/bin/env node
// Fondasi app client (skill script, node twin of fondasi.py).
//
// Operate a fondasi-rust instance's todos/notes over REST API v1 with a
// personal API token. Auth is device-flow first (RFC 8628): run --login,
// the user approves in their browser, the token is saved to
// ~/.config/fondasi/credentials.json (mode 0600) — keys never pass
// through chat. Manual alternative: create a key at
// <base>/settings/api-keys and put it in $FONDASI_API_TOKEN.
//
// Usage:
//   fondasi.mjs [--base-url URL] --login [--no-wait]
//   fondasi.mjs [--base-url URL] --login-finish
//   fondasi.mjs [--base-url URL] --check-key
//   fondasi.mjs [--base-url URL] todos list
//   fondasi.mjs [--base-url URL] todos create "TITLE" [--done]
//   fondasi.mjs [--base-url URL] todos update ID [--title T] [--done|--undone]
//   fondasi.mjs [--base-url URL] todos delete ID
//   fondasi.mjs [--base-url URL] notes list
//   fondasi.mjs [--base-url URL] notes create "TITLE" [--body TEXT|--body-file PATH]
//   fondasi.mjs [--base-url URL] notes update ID [--title T] [--body TEXT|--body-file PATH]
//   fondasi.mjs [--base-url URL] notes delete ID

import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const DEFAULT_BASE = "http://localhost:8081";
const USAGE = `Fondasi app client (skill script).

Operate a fondasi-rust instance's todos/notes over REST API v1 with a
personal API token (device-flow first; see fondasi.py / SKILL.md).

Usage:
  fondasi.mjs [--base-url URL] --login [--no-wait]
  fondasi.mjs [--base-url URL] --login-finish
  fondasi.mjs [--base-url URL] --check-key
  fondasi.mjs [--base-url URL] todos|notes list|create|get|update|delete …`;

function die(msg) {
  console.error(`error: ${msg}`);
  process.exit(1);
}

async function call(base, key, method, p, body) {
  const headers = { Accept: "application/json" };
  if (key) headers.Authorization = `Bearer ${key}`;
  let data;
  if (body !== undefined) {
    data = JSON.stringify(body);
    headers["Content-Type"] = "application/json";
  }
  let resp;
  try {
    resp = await fetch(base + p, { method, headers, body: data });
  } catch (e) {
    die(`request to ${base}${p} failed (${e.message}); is --base-url right and the server up?`);
  }
  const text = await resp.text();
  let json = {};
  try {
    json = JSON.parse(text || "{}");
  } catch {
    json = { error: text.trim() || `HTTP ${resp.status}` };
  }
  return [resp.status, json];
}

function configDir() {
  const xdg = (process.env.XDG_CONFIG_HOME || "").trim();
  if (xdg) return path.join(xdg, "fondasi");
  return path.join(os.homedir(), ".config", "fondasi");
}
const credentialsPath = () => path.join(configDir(), "credentials.json");
const pendingPath = () => path.join(configDir(), "device-pending.json");

function writePrivate(p, obj) {
  fs.mkdirSync(path.dirname(p), { recursive: true });
  try { fs.chmodSync(path.dirname(p), 0o700); } catch {}
  fs.writeFileSync(p, JSON.stringify(obj) + "\n", "utf8");
  try { fs.chmodSync(p, 0o600); } catch {}
}

function loadCredentials() {
  try {
    return JSON.parse(fs.readFileSync(credentialsPath(), "utf8"));
  } catch {
    return {};
  }
}

function findKey() {
  const env = (process.env.FONDASI_API_TOKEN || "").trim();
  if (env) return env;
  return String(loadCredentials().api_key || "").trim();
}

const maskedKey = (key) => (key.length > 13 ? `${key.slice(0, 9)}…${key.slice(-4)}` : "fondasi_…");
const saveCredentials = (key, base) => writePrivate(credentialsPath(), { api_key: key, base_url: base });

function resolveBase(flagBase) {
  if (flagBase) return flagBase.replace(/\/+$/, "");
  const env = (process.env.FONDASI_BASE_URL || "").trim();
  if (env) return env.replace(/\/+$/, "");
  const saved = String(loadCredentials().base_url || "").trim();
  if (saved) return saved.replace(/\/+$/, "");
  return DEFAULT_BASE;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function deviceStart(base) {
  const host = os.hostname() || "this device";
  const clientName = `Fondasi skill — ${host} (${process.platform || "unknown"})`;
  const [code, resp] = await call(base, "", "POST", "/api/v1/device/start", { client_name: clientName });
  if (code !== 200 || !resp.device_code) {
    die(`could not start device login (${code}): ${resp.error || "unknown"}`);
  }
  const pending = {
    device_code: resp.device_code,
    user_code: resp.user_code,
    verification_url: resp.verification_url,
    interval: parseInt(resp.interval || 5, 10),
    expires_at: Math.floor(Date.now() / 1000) + parseInt(resp.expires_in || 600, 10),
    base_url: base,
  };
  writePrivate(pendingPath(), pending);
  console.log("Approve this agent on Fondasi:");
  console.log(`  1. Open: ${pending.verification_url}`);
  console.log(`  2. Check this code matches your screen: ${pending.user_code}`);
  console.log("  3. Click Approve (sign in first if asked), then come back here.");
  console.log("  (Never share this code; it expires in ~10 minutes.)");
  return pending;
}

function loadPending() {
  try {
    return JSON.parse(fs.readFileSync(pendingPath(), "utf8"));
  } catch {
    die("no pending device login found — run: fondasi.mjs --login --no-wait");
  }
}

async function devicePoll(pending, timeoutSecs) {
  const base = pending.base_url || DEFAULT_BASE;
  const interval = parseInt(pending.interval || 5, 10);
  const exp = parseFloat(pending.expires_at || 0);
  const deadline = Math.min(Date.now() / 1000 + timeoutSecs, exp || Date.now() / 1000 + timeoutSecs);
  while (true) {
    const [code, resp] = await call(base, "", "POST", "/api/v1/device/token", { device_code: pending.device_code });
    if (code === 200 && (resp.api_key || resp.access_token)) {
      const key = resp.api_key || resp.access_token;
      saveCredentials(key, base);
      try { fs.unlinkSync(pendingPath()); } catch {}
      console.log(`OK: saved API key (${maskedKey(key)}) to ${credentialsPath()}`);
      return 0;
    }
    const err = resp.error || "";
    if (err === "access_denied") {
      try { fs.unlinkSync(pendingPath()); } catch {}
      die("device login was denied — nothing was saved.");
    }
    if (err === "expired_token") {
      try { fs.unlinkSync(pendingPath()); } catch {}
      die("device code expired or already used — run --login again.");
    }
    if (Date.now() / 1000 >= deadline) {
      die("timed out waiting for approval. If the code is still valid, run --login-finish to keep waiting; otherwise run --login to start over.");
    }
    await sleep((err === "slow_down" ? interval + 5 : interval) * 1000);
  }
}

// Saved key, or start a device login and stop with instructions.
async function ensureKey(base) {
  const key = findKey();
  if (key) return key;
  await deviceStart(base);
  console.error(
    "No API key saved yet, so nothing ran. Approve the device above, then run:\n" +
    "  fondasi.mjs --login-finish\n" +
    `After that, --check-key and resource commands just work. (Manual alternative: create a key at ${base}/settings/api-keys and set $FONDASI_API_TOKEN, or save it to ${credentialsPath()} yourself.)`
  );
  process.exit(1);
}

function printResult(code, resp) {
  if (code >= 400) die(`${resp.error || `HTTP ${code}`} (HTTP ${code})`);
  console.log(JSON.stringify(resp, null, 2));
  return 0;
}

function parseOpts(argv) {
  const pos = [];
  const opt = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (["--base-url", "--title", "--body", "--body-file"].includes(a)) {
      if (i + 1 >= argv.length) die(`${a} needs a value`);
      opt[a.slice(2).replaceAll("-", "_")] = argv[++i];
    } else if (["--done", "--undone", "--check-key", "--login", "--no-wait", "--login-finish"].includes(a)) {
      opt[a.slice(2).replaceAll("-", "_")] = true;
    } else if (a === "-h" || a === "--help") {
      console.log(USAGE);
      process.exit(0);
    } else if (a.startsWith("--")) {
      die(`unknown flag ${a}`);
    } else {
      pos.push(a);
    }
  }
  return [pos, opt];
}

function bodyText(opt) {
  if (opt.body_file !== undefined) {
    try {
      return fs.readFileSync(opt.body_file, "utf8");
    } catch (e) {
      die(`cannot read --body-file: ${e.message}`);
    }
  }
  return opt.body || "";
}

async function main(argv) {
  const [pos, opt] = parseOpts(argv);
  const base = resolveBase(opt.base_url || "");

  if (opt.login) {
    const pending = await deviceStart(base);
    if (opt.no_wait) {
      console.log("OK: device login started (--no-wait). Approve it, then run: fondasi.mjs --login-finish");
      return 0;
    }
    return devicePoll(pending, 660);
  }
  if (opt.login_finish) {
    return devicePoll(loadPending(), 660);
  }
  if (opt.check_key) {
    const key = await ensureKey(base);
    const [code, resp] = await call(base, key, "GET", "/api/v1/todos");
    if (code !== 200) die(`key check failed: ${resp.error || `HTTP ${code}`} (HTTP ${code})`);
    console.log(`OK: key ${maskedKey(key)} works against ${base} (${resp.count || 0} todos visible)`);
    return 0;
  }

  if (pos.length < 2) {
    console.error(USAGE);
    return 2;
  }
  const resource = pos[0];
  const action = pos[1];
  if (!["todos", "notes"].includes(resource)) {
    die(`unknown resource ${JSON.stringify(resource)} (want todos|notes)`);
  }
  const key = await ensureKey(base);
  const basePath = `/api/v1/${resource}`;

  if (action === "list") {
    const [c, r] = await call(base, key, "GET", basePath);
    return printResult(c, r);
  }
  if (action === "create") {
    if (pos.length < 3) die(`${resource} create needs a title: fondasi.mjs ${resource} create "TITLE"`);
    const payload = { title: pos[2] };
    if (resource === "todos") {
      if (opt.done) payload.done = true;
    } else {
      payload.body = bodyText(opt);
    }
    const [c, r] = await call(base, key, "POST", basePath, payload);
    return printResult(c, r);
  }
  if (["update", "delete", "get"].includes(action)) {
    if (pos.length < 3 || !/^\d+$/.test(pos[2])) die(`${resource} ${action} needs a numeric id`);
    const p = `${basePath}/${pos[2]}`;
    if (action === "delete") {
      const [c, r] = await call(base, key, "DELETE", p);
      return printResult(c, r);
    }
    if (action === "get") {
      const [c, r] = await call(base, key, "GET", p);
      return printResult(c, r);
    }
    const payload = {};
    if (opt.title !== undefined) payload.title = opt.title;
    if (resource === "todos") {
      if (opt.done) payload.done = true;
      if (opt.undone) payload.done = false;
    } else if (opt.body !== undefined || opt.body_file !== undefined) {
      payload.body = bodyText(opt);
    }
    if (Object.keys(payload).length === 0) {
      die(`${resource} update needs --title/--done/--undone (todos) or --title/--body (notes)`);
    }
    const [c, r] = await call(base, key, "PUT", p, payload);
    return printResult(c, r);
  }
  die(`unknown action ${JSON.stringify(action)} (want list|create|get|update|delete)`);
}

main(process.argv.slice(2)).then(
  (code) => process.exit(code ?? 0),
  (e) => die(e.message || String(e))
);
