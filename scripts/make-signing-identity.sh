#!/bin/bash
# Creates the self-signed code-signing identity "Onyx Signing" in your LOGIN keychain.
# Every Onyx release is signed with this one identity, so an update keeps the same designated
# requirement and macOS keeps the app's camera, microphone and Full Disk Access grants.
#
# RUN THIS YOURSELF at the Mac, in a terminal (it shows system password dialogs):
#     scripts/make-signing-identity.sh
#
# Idempotent: if a valid "Onyx Signing" identity already exists it only says so and exits.
# It never prints or stores a password. What it does, in order:
#   1. checks `security find-identity` for an existing valid "Onyx Signing" identity;
#   2. makes a 10-year self-signed code-signing certificate and key in a private temp folder
#      with openssl (usage: code signing only), packs them into a .p12;
#   3. imports the .p12 into ~/Library/Keychains/login.keychain-db, letting /usr/bin/codesign use the key;
#   4. marks the certificate trusted for code signing (macOS asks for your login password);
#   5. optionally allows codesign to use the key without a prompt per signature
#      (asks for your keychain password; press Return to skip, you then click "Always Allow" once);
#   6. exports a backup ~/Desktop/Onyx-Signing.p12, protected by a passphrase you type.
#      Move it to offline storage and delete the Desktop copy. Losing it means a new
#      identity, and the next update would then reset users' permissions.
#   7. removes the temp folder (it held the unprotected key) and confirms the identity is valid.
set -euo pipefail
# macOS's own LibreSSL: Homebrew's OpenSSL 3+ writes a .p12 the Keychain refuses ("MAC verification failed").

NAME="Onyx Signing"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"
BACKUP="$HOME/Desktop/Onyx-Signing.p12"

say() { printf '\n==> %s\n' "$*"; }

say "1/7 Checking for an existing \"$NAME\" identity"
if security find-identity -p codesigning -v | grep -q "\"$NAME\""; then
  echo "Already installed and valid. Nothing to do."
  exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
chmod 700 "$TMP"
PASS="$(/usr/bin/openssl rand -hex 16)" # protects the temp .p12 only; never printed

say "2/7 Making the certificate and key in a private temp folder (openssl)"
cat > "$TMP/openssl.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $NAME
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$TMP/openssl.cnf" \
  -keyout "$TMP/key.pem" -out "$TMP/cert.pem" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" -name "$NAME" \
  -out "$TMP/id.p12" -passout "pass:$PASS"

say "3/7 Importing into the login keychain (codesign may use the key)"
security import "$TMP/id.p12" -k "$KEYCHAIN" -P "$PASS" -T /usr/bin/codesign

say "4/7 Trusting the certificate for code signing (macOS asks for your login password)"
security add-trusted-cert -r trustRoot -p codeSign -k "$KEYCHAIN" "$TMP/cert.pem"

say "5/7 Optional: let codesign use the key without a prompt each time"
read -rsp "Login keychain password (Return to skip): " KCPASS; echo
if [ -n "$KCPASS" ]; then
  security set-key-partition-list -S apple-tool:,apple: -s -k "$KCPASS" "$KEYCHAIN" >/dev/null
  unset KCPASS
else
  echo "Skipped. The first signing run will ask once: choose \"Always Allow\"."
fi

say "6/7 Exporting an offline backup to $BACKUP"
read -rsp "Choose a passphrase for the backup file (you need it to restore): " BKPASS; echo
[ -n "$BKPASS" ] || { echo "A passphrase is required for the backup." >&2; exit 1; }
export BKPASS
/usr/bin/openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" -name "$NAME" \
  -out "$BACKUP" -passout env:BKPASS
unset BKPASS
chmod 600 "$BACKUP"
echo "Move $BACKUP to offline storage, then delete it from the Desktop."

say "7/7 Confirming (the temp folder is removed on exit)"
security find-identity -p codesigning -v | grep "\"$NAME\"" || {
  echo "The identity is not listed as valid yet; run: security find-identity -p codesigning" >&2
  exit 1
}
echo "Check anytime with: cargo xtask signing-identity"
