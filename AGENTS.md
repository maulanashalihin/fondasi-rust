# AGENTS.md — fondasi-rust (mirror fondasi Go)

## Perintah
- Dev foreground: `just dev` (cargo watch, Ctrl+C berhenti).
- Agent: `just dev-bg` (detached, lock `.fondasi/dev.json`), cek `just dev-status`, log `just dev-logs`, stop `just dev-stop`.
- JANGAN jalan dua-duanya: guard dua arah (dev-bg menolak bila port dipakai manusia; dev menolak bila lock agent hidup).
- Test: `cargo test` harus hijau + `cargo clippy --all-targets --tests -- -D warnings` bersih sebelum selesai.

## Struktur
- `src/main.rs` — entry: load config → validate → migrate → purge → serve + graceful shutdown.
- `src/config.rs` — env; `validate()` menolak prod tanpa email asli / BASE_URL localhost.
- `src/db.rs` — pool r2d2 (25) + `with_init` pragmas **per koneksi** (jangan Exec loop — hanya kena koneksi random, pelajaran best-framework).
- `src/db/<domain>.rs` — SATU fungsi typed per query, SQL mentah (pola dulak, BUKAN sqlc). Query baru = fungsi baru + test di file yang sama.
- `src/handler/routes` via `handler::router()` — dipakai main + test, tidak boleh drift.
- `templates/*.html` — askama; panggil fungsi Rust boleh (`crate::assets::path`), CSS plain tanpa build step kecuali build.rs hashing.
- `build.rs` — NAMA PLAIN di dev, hashed + manifest HANYA saat release (`PROFILE` check, cermin fondasi: dev gampang dibaca, tanpa hash basi). WAJIB `cargo:rerun-if-changed=templates` (cargo tidak tahu askama baca .html — tanpa ini binary basi!).

## Auth flows (jangan rusak)
- Register/login/logout: cookie `fondasi_session`, `Secure` hanya bila prod + TLS langsung/proxy `X-Forwarded-Proto: https`.
- Verifikasi email default on (`REQUIRE_EMAIL_VERIFICATION=false` = auto-login). Token 24 jam single-use; login diblokir bila belum verifikasi.
- Forgot selalu sukses (anti-enumerasi); reset token SHA256 1 jam single-use; ganti password = hapus semua sesi.
- CSRF aktif HANYA di prod (`enforce` flag); test prod via app env=prod + expect 400.

## Testing
- Unit per modul (db, mail dgn fake SMTP/HTTP server, middleware) + E2E handler via oneshot (`handler::testsupport::T`: register→verify→login, cookies otomatis).
- DB test = file temp per test (`test_pool`), JANGAN `:memory:` (tiap koneksi pool = DB beda).
- `cargo test` 34 hijau saat ini; tambah test untuk tiap cabang baru.

## Deploy
- Ikuti `prompts/*.txt` persis (systemd, backup dulu, cron purge+backup harian).
- Migrations di-embed (refinery) — tidak ada folder migrations di server.
- Static dir ikut di-copy (hashed + manifest dari build.rs).
