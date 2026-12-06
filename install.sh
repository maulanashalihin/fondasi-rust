#!/bin/sh
# fondasi-rust installer.
#
#   curl -fsSL https://fondasi.dev/rust/install.sh | sh
#
# Sets up, in order (skips anything you already have):
#   1. Rust toolchain via rustup (only if `cargo` is missing or too old)
#   2. `just` command runner (only if missing)
#   3. `fondasi-new` app scaffolder from this repo
#
# Environment / flags:
#   FONDASI_REF   git ref to install from (default: main).
#                 Tags work too: FONDASI_REF=v1.2.3
#   --tag vX.Y.Z  same as FONDASI_REF=vX.Y.Z (reproducible pin)
#   --dry-run     print what would happen, change nothing
#   --help        usage
#
# Native Windows is not supported: use WSL2 (same command inside it).
set -eu

REPO="maulanashalihin/fondasi-rust"
REF="${FONDASI_REF:-main}"
RUST_MIN="1.85"
DRY_RUN=0

say() { printf 'fondasi-rust: %s\n' "$*" >&2; }
ok() { printf 'fondasi-rust:   [ok] %s\n' "$*" >&2; }
busy() { printf 'fondasi-rust:   [..] %s\n' "$*" >&2; }
die() { say "error: $*"; exit 1; }

usage() {
  cat <<'USAGE'
usage: install.sh [--tag vX.Y.Z] [--dry-run] [--help]
  --tag vX.Y.Z  install fondasi-new from that tag (default: main)
  --dry-run     print the plan without changing anything
environment: FONDASI_REF (same as --tag)
USAGE
}

while [ $# -gt 0 ]; do
  case "$1" in
    --tag) [ $# -ge 2 ] || die "--tag needs a value"; REF="$2"; shift 2 ;;
    --tag=*) REF="${1#--tag=}"; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; die "unknown argument: $1" ;;
  esac
done

run() {
  if [ "$DRY_RUN" = 1 ]; then
    printf '+ %s\n' "$*" >&2
  else
    "$@"
  fi
}

# Numeric compare on major.minor: ver_num "1.85" -> 1085.
ver_num() {
  _major=$(echo "$1" | cut -d. -f1)
  _minor=$(echo "$1" | cut -d. -f2)
  echo $((_major * 1000 + _minor))
}

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    die "native Windows is not supported — use WSL2 instead (one-time setup in PowerShell): wsl --install -d Ubuntu // then: wsl -e sh -c \"curl -fsSL https://fondasi.dev/rust/install.sh | sh\""
    ;;
esac

command -v curl >/dev/null 2>&1 || die "curl is required"
command -v git >/dev/null 2>&1 || die "git is required (https://git-scm.com/downloads)"

say "setting up: Rust toolchain, just, fondasi-new (ref: $REF)"
if [ "$DRY_RUN" = 1 ]; then
  say "dry run — nothing will be installed"
fi

# 1. Rust toolchain.
if command -v cargo >/dev/null 2>&1; then
  if ! _ver_full=$(cargo --version 2>/dev/null); then
    die "cargo is on PATH but not runnable (rustup misconfigured?) — fix with: rustup default stable"
  fi
  HAVE_RUST=$(echo "$_ver_full" | cut -d' ' -f2 | cut -d. -f1,2)
  if [ "$(ver_num "$HAVE_RUST")" -ge "$(ver_num "$RUST_MIN")" ]; then
    ok "Rust $HAVE_RUST (needs >= $RUST_MIN)"
  else
    busy "Rust $HAVE_RUST is older than $RUST_MIN — updating via rustup"
    command -v rustup >/dev/null 2>&1 || die "rustup not found; update Rust manually (https://rustup.rs), then re-run"
    run rustup update stable
  fi
else
  busy "installing Rust via rustup (one time, takes a few minutes)"
  run sh -c 'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable'
  # shellcheck disable=SC1091
  if [ "$DRY_RUN" = 0 ]; then . "$HOME/.cargo/env"; fi
  ok "Rust $(cargo --version | cut -d' ' -f2)"
fi

# 2. just command runner.
if command -v just >/dev/null 2>&1; then
  ok "just $(just --version | cut -d' ' -f2)"
else
  if command -v brew >/dev/null 2>&1; then
    busy "installing just via Homebrew"
    run brew install just
  else
    busy "installing just via cargo (takes about a minute)"
    run cargo install just --locked
  fi
  ok "just installed"
fi

# 3. fondasi-new scaffolder (always refresh: a stale scaffolder scaffolds
# a stale template — re-running this installer doubles as the repair command).
if command -v fondasi-new >/dev/null 2>&1; then
  busy "refreshing fondasi-new from $REPO@$REF (recompiles, takes a few minutes)"
else
  busy "installing fondasi-new from $REPO@$REF (compiles once, takes a few minutes)"
fi
# shellcheck disable=SC2086
# NOTE: no --rev for the default branch — cargo resolves HEAD itself.
# (--rev <branch> can fail against cargo's cached git checkout.)
if [ "$REF" = "main" ]; then
  run cargo install --force --git "https://github.com/$REPO" fondasi-new
else
  run cargo install --force --git "https://github.com/$REPO" --rev "$REF" fondasi-new
fi
if [ "$DRY_RUN" = 0 ]; then
  ok "fondasi-new $(fondasi-new --version 2>/dev/null || echo installed)"
fi

case ":${PATH:-}:" in
  *":$HOME/.cargo/bin:"*) ;;
  *)
    say "one PATH tweak for future shells (e.g. in ~/.zshrc):"
    say '  export PATH="$HOME/.cargo/bin:$PATH"'
    ;;
esac

say ""
say "You're all set! Create your first app:"
say "  1. fondasi-new my-app"
say "  2. cd my-app && just dev   # -> http://localhost:8081"
