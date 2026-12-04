#!/bin/bash
# Creates Onyx's Sparkle update key (EdDSA) and commits-ready public half.
# The PRIVATE key is stored by Sparkle's own `generate_keys` tool in your LOGIN keychain
# (item "https://sparkle-project.org"); this script never reads or prints it, except in the
# explicit --export mode below. The PUBLIC key is written to
#     crates/onyx-app-mac/resources/sparkle-public-key.txt
# which you then commit (replacing the marked placeholder). Releases embed it as SUPublicEDKey.
#
# RUN THIS YOURSELF at the Mac (the Keychain may show a dialog):
#     scripts/make-update-key.sh                       create (or reuse) the key, write the public key
#     scripts/make-update-key.sh --export <file>       write a backup of the private key to <file>
#
# Idempotent: if a key already exists in the Keychain, `generate_keys` reuses it and the public
# key file is only rewritten when it differs. What it does, in order:
#   1. runs `cargo xtask sparkle`: downloads Sparkle 2.10.1 from its official GitHub release,
#      checks the pinned SHA-256, extracts into target/sparkle/ (once; later runs reuse it);
#   2. runs Sparkle's `generate_keys` (creates the key if missing, else reports the existing one);
#   3. runs `generate_keys -p` to print the public key, and checks it is 44 base64 characters;
#   4. writes the public key into sparkle-public-key.txt if it is not already there.
# --export: runs `generate_keys -x <file>` and sets the file to mode 600. THE FILE IS THE PRIVATE
#   KEY. Paste it into a Bitwarden secure note by hand, then delete it with `rm -P <file>`.
#   To restore on another Mac: `generate_keys -f <file>`.
set -euo pipefail

cd "$(dirname "$0")/.."
KEYFILE="crates/onyx-app-mac/resources/sparkle-public-key.txt"

say() { printf '\n==> %s\n' "$*"; }

say "1/4 Fetching and verifying the pinned Sparkle release (cargo xtask sparkle)"
SPARKLE_ROOT="$(cargo xtask sparkle | tail -n 1)"
GEN="$SPARKLE_ROOT/bin/generate_keys"
[ -x "$GEN" ] || { echo "generate_keys not found at $GEN" >&2; exit 1; }

if [ "${1:-}" = "--export" ]; then
  OUT="${2:?usage: make-update-key.sh --export <file>}"
  [ ! -e "$OUT" ] || { echo "$OUT already exists; refusing to overwrite" >&2; exit 1; }
  say "Exporting the PRIVATE key to $OUT (mode 600)"
  "$GEN" -x "$OUT"
  chmod 600 "$OUT"
  echo "Paste the file into a Bitwarden secure note now, then run: rm -P \"$OUT\""
  exit 0
fi

say "2/4 Creating the key, or reusing the one already in your Keychain (generate_keys)"
"$GEN"

say "3/4 Reading the public key"
PUB="$("$GEN" -p | tr -d '[:space:]')"
if [ "${#PUB}" -ne 44 ] || ! printf '%s' "$PUB" | grep -Eq '^[A-Za-z0-9+/]{43}=$'; then
  echo "Unexpected public key output (want 44 base64 characters)." >&2
  exit 1
fi
echo "Public key: $PUB"

say "4/4 Writing $KEYFILE"
if [ -f "$KEYFILE" ] && grep -qx "$PUB" "$KEYFILE"; then
  echo "Already up to date."
else
  printf '%s\n' "$PUB" > "$KEYFILE"
  echo "Written. Commit it:  git add $KEYFILE && git commit -m 'chore: Sparkle public key'"
fi
echo "Next: back up the private key with:  scripts/make-update-key.sh --export ~/Desktop/onyx-update-key.txt"
