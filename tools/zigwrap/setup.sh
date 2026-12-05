#!/bin/sh
# Generate zig cross-compile wrappers under .tools/zigwrap/ (gitignored,
# survives /tmp cleanups — never put these in /tmp).
# Usage: sh tools/zigwrap/setup.sh   (run from the repo root)
set -e
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
DIR="$ROOT/.tools/zigwrap"
mkdir -p "$DIR"
cat > "$DIR/zig-cc" <<'EOF'
#!/bin/sh
T=x86_64-linux-gnu
out=""
for a in "$@"; do
  case "$a" in --target=*) continue;; esac
  out="$out '$a'"
done
eval "exec zig cc -target $T $out"
EOF
sed 's/zig cc/zig c++/' "$DIR/zig-cc" > "$DIR/zig-cxx"
printf '#!/bin/sh\nexec zig ar "$@"\n' > "$DIR/zig-ar"
chmod +x "$DIR/zig-cc" "$DIR/zig-cxx" "$DIR/zig-ar"
echo "wrappers ready in $DIR"
echo "export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=$DIR/zig-cc"
echo "export CC_x86_64_unknown_linux_gnu=$DIR/zig-cc"
echo "export CXX_x86_64_unknown_linux_gnu=$DIR/zig-cxx"
echo "export AR_x86_64_unknown_linux_gnu=$DIR/zig-ar"
