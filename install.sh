#!/bin/sh
# fondasi-rust installer.
#
#   curl -fsSL https://fondasi.dev/rust/install.sh | sh
#
# What it does, in order (skips anything already present):
#   1. Rust toolchain via rustup (only if `cargo` is missing)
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
DRY_RUN=0

say() { printf 'fondasi-rust: %s\n' "$*" >&2; }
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

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    die "native Windows is not supported — run this inside WSL2 instead"
    ;;
esac

command -v curl >/dev/null 2>&1 || die "curl is required"
command -v git >/dev/null 2>&1 || die "git is required (https://git-scm.com/downloads)"

if [ "$DRY_RUN" = 1 ]; then
  say "dry run — ref: $REF (nothing will be installed)"
fi

# 1. Rust toolchain.
if command -v cargo >/dev/null 2>&1; then
  say "cargo present: $(cargo --version)"
else
  say "installing Rust via rustup"
  run sh -c 'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable'
  # shellcheck disable=SC1091
  if [ "$DRY_RUN" = 0 ]; then . "$HOME/.cargo/env"; fi
fi

# 2. just command runner.
if command -v just >/dev/null 2>&1; then
  say "just present: $(just --version)"
else
  if command -v brew >/dev/null 2>&1; then
    say "installing just via Homebrew"
    run brew install just
  else
    say "installing just via cargo (takes a minute)"
    run cargo install just --locked
  fi
fi

# 3. fondasi-new scaffolder.
if command -v fondasi-new >/dev/null 2>&1; then
  say "fondasi-new already installed: $(fondasi-new --version 2>/dev/null || echo unknown version)"
  say "refresh it with: cargo install --force --git https://github.com/$REPO fondasi-new"
else
  say "installing fondasi-new from $REPO@$REF (compiles once, takes a few minutes)"
  # shellcheck disable=SC2086
  run cargo install --git "https://github.com/$REPO" --rev "$REF" fondasi-new
fi

case ":${PATH:-}:" in
  *":$HOME/.cargo/bin:"*) ;;
  *)
    say "add Cargo to your PATH (e.g. in ~/.zshrc):"
    say '  export PATH="$HOME/.cargo/bin:$PATH"'
    ;;
esac

say "done. Start a new app with:"
say "  fondasi-new my-app && cd my-app && just dev   # -> http://localhost:8081"
