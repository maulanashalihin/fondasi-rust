# fondasi-rust dev lifecycle — thin wrapper over tools/dev (pure Rust,
# cross-platform: Mac/Linux/Windows, PowerShell/CMD/Git Bash all fine).
# Manager: cargo run -p fondasi-dev -- <cmd>. Without just, run that
# command directly from the repo root instead.

# Windows: run recipes in PowerShell so Git Bash is NOT required.
set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

dev:
    cargo run -q -p fondasi-dev -- run

dev-bg:
    cargo run -q -p fondasi-dev -- background

dev-status:
    cargo run -q -p fondasi-dev -- status

dev-logs:
    cargo run -q -p fondasi-dev -- logs

dev-stop:
    cargo run -q -p fondasi-dev -- stop

dev-restart: dev-stop dev-bg

dev-reset:
    cargo run -q -p fondasi-dev -- reset

smoke:
    cargo run -q -p fondasi-dev -- smoke

test:
    cargo test --workspace
    cargo clippy --workspace --all-targets --tests -- -D warnings

build:
    cargo build --release

backup:
    cargo run -q -p fondasi-backup

css:
    cargo run -q -p fondasi-dev -- css

js:
    cargo run -q -p fondasi-dev -- js
