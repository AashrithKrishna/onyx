#!/bin/bash
# Builds Onyx from this checkout into dist/Onyx.app for this Mac (ad hoc signed: no
# `Onyx Signing` identity needed). Run from anywhere: scripts/build-local-app.sh
set -euo pipefail
cd "$(dirname "$0")/.."

if ! xcode-select -p >/dev/null 2>&1; then
  echo "Apple's command line tools are missing. A system window will offer to install them."
  xcode-select --install || true
  echo "Run this script again once that install finishes."
  exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
  if [ -x "$HOME/.cargo/bin/cargo" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
  else
    echo "Rust isn't installed. Install it with the one command at https://rustup.rs, then run this again."
    exit 1
  fi
fi

# rust-toolchain.toml pins the version; this installs it the first time.
rustup show active-toolchain

echo "Building Onyx (the first build takes 10 to 20 minutes, later ones a few)…"
cargo xtask bundle --release

echo
echo "Done: $(pwd)/dist/Onyx.app"
echo "It shares ~/Library/Application Support/Onyx with any other Onyx you have."
echo "In this build, search Settings for \"Check for updates automatically\" and turn it off,"
echo "or an update from the official release will replace it."
open -R dist/Onyx.app
