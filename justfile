# fondasi-rust dev lifecycle (mirrors fondasi Go scripts/dev UX).
# Two-way guard: dev-bg refuses when a human occupies the port; dev refuses
# when the agent lock is live. Lock: .fondasi/dev.json {"pid":N,"port":P}.

PORT := env("PORT", "8081")
LOCK := ".fondasi/dev.json"
LOG  := ".fondasi/dev.log"

# foreground + auto-reload (Ctrl+C stop)
dev:
    #!/usr/bin/env bash
    set -euo pipefail
    set -o allexport; [ -f .env ] && . ./.env; set +o allexport
    if [ -f {{LOCK}} ]; then
      pid=$(python3 -c "import json;print(json.load(open('{{LOCK}}'))['pid'])" 2>/dev/null || true)
      if [ -n "${pid:-}" ] && kill -0 "$pid" 2>/dev/null; then
        echo "refusing: agent server running (pid $pid). Use: just dev-logs / just dev-stop"; exit 1
      fi
    fi
    cargo watch -q -x run

# detached for agents
dev-bg:
    #!/usr/bin/env bash
    set -euo pipefail
    set -o allexport; [ -f .env ] && . ./.env; set +o allexport
    if (echo > /dev/tcp/127.0.0.1/{{PORT}}) 2>/dev/null; then
      echo "refusing: port {{PORT}} taken (human server?). Stop it first."; exit 1
    fi
    mkdir -p .fondasi
    cargo build 2>&1 | tail -1
    nohup ./target/debug/fondasi-rust > {{LOG}} 2>&1 < /dev/null &
    echo "{\"pid\":$!,\"port\":{{PORT}}}" > {{LOCK}}
    sleep 2; tail -3 {{LOG}} | cut -c1-160

dev-status:
    #!/usr/bin/env bash
    if [ -f {{LOCK}} ]; then cat {{LOCK}}; echo; fi
    (echo > /dev/tcp/127.0.0.1/{{PORT}}) 2>/dev/null && echo "port {{PORT}}: LISTEN" || echo "port {{PORT}}: free"

dev-logs:
    tail -50 {{LOG}}

dev-stop:
    #!/usr/bin/env bash
    set -euo pipefail
    pid=$(python3 -c "import json;print(json.load(open('{{LOCK}}'))['pid'])")
    kill "$pid" 2>/dev/null || true
    rm -f {{LOCK}}
    echo stopped

dev-restart: dev-stop dev-bg

test:
    cargo test
    cargo clippy -- -D warnings

build:
    cargo build --release

# rebuild CSS from input (needs tailwind binary in .tools/ — see README)
css:
    ./.tools/tailwindcss -i static/input.css -o static/app.css --minify
