#!/usr/bin/env sh
# One-step setup for the engine on Linux and macOS: installs Rust if missing (rustup), checks Node,
# runs the tests, builds the addon, and optionally installs it into a FlashMemory checkout.
#
#   sh scripts/setup.sh                          test + build
#   sh scripts/setup.sh --skip-tests             build only
#   sh scripts/setup.sh --install ../xgmem       ...then copy the build to ../xgmem/server/engine/
#
# Windows: install Rust from https://rustup.rs (with the MSVC build tools) and Node 20+, then run
# `npm test` and `npm run build` in this folder.
set -eu
cd "$(dirname "$0")/.."

skip_tests=0
install_to=""
while [ $# -gt 0 ]; do
  case "$1" in
    --skip-tests) skip_tests=1 ;;
    --install) install_to="${2:?--install needs the path of a FlashMemory checkout}"; shift ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

say() { printf '\n==> %s\n' "$*"; }

# 1. A C toolchain (the linker Rust uses)
if ! command -v cc >/dev/null 2>&1; then
  case "$(uname -s)" in
    Darwin) echo "Install the Xcode command line tools first: xcode-select --install" >&2 ;;
    *) echo "Install a C toolchain first, e.g. sudo apt-get install -y build-essential (Debian/Ubuntu) or sudo dnf groupinstall 'Development Tools'" >&2 ;;
  esac
  exit 1
fi

# 2. Rust (the version in rust-toolchain.toml is installed on first use)
if ! command -v cargo >/dev/null 2>&1; then
  if [ -f "$HOME/.cargo/env" ]; then
    . "$HOME/.cargo/env"
  else
    say "Installing Rust with rustup (https://rustup.rs)"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    . "$HOME/.cargo/env"
  fi
fi
say "Rust: $(rustc --version)"

# 3. Node 20+ (builds and tests the addon)
if ! command -v node >/dev/null 2>&1; then
  echo "Install Node.js 20 or newer (https://nodejs.org) and run this again." >&2
  exit 1
fi
major=$(node -p 'process.versions.node.split(".")[0]')
if [ "$major" -lt 20 ]; then
  echo "Node $(node --version) is too old: the engine needs Node 20 or newer." >&2
  exit 1
fi
say "Node: $(node --version)"

# 4. Test and build
if [ "$skip_tests" -eq 1 ]; then
  say "Building"
  node scripts/build.mjs
else
  say "Testing and building (cargo test, release build, Node API tests)"
  npm test
fi
file=$(ls -t flashmemory-engine.*.node | head -n 1)
say "Built $file"

# 5. Install into a FlashMemory checkout
if [ -n "$install_to" ]; then
  dest="$install_to/server/engine"
  [ -d "$install_to/server" ] || { echo "$install_to does not look like a FlashMemory checkout (no server/ folder)" >&2; exit 1; }
  mkdir -p "$dest"
  # copy then rename: a running server keeps the file it loaded instead of crashing on a rewrite
  name="$file"
  # a server from before the rename looks for xgmem-engine.*
  grep -q flashmemory-engine "$install_to/server/src/knowledge/engine.ts" 2>/dev/null || name="xgmem-engine.${file#flashmemory-engine.}"
  cp "$file" "$dest/.$name.tmp"
  mv -f "$dest/.$name.tmp" "$dest/$name"
  say "Installed to $dest/$name (restart the server to load it)"
fi
