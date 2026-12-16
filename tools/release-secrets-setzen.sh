#!/usr/bin/env bash
set -euo pipefail
# Setzt die Signierungs-Secrets für dieses Repo (vigil nutzt eigene VIGIL_*-Secrets).
# Aufruf: tools/release-secrets-setzen.sh <release.jks> [alias]
keystore="${1:?Pfad zum Release-Keystore fehlt}"
keyalias="${2:-ble1st}"
repo=$(gh repo view --json nameWithOwner -q .nameWithOwner)
base64 -w0 "$keystore" | gh secret set RELEASE_KEYSTORE_BASE64 --repo "$repo"
read -rsp "Store-Passwort: " storepass; echo
printf '%s' "$storepass" | gh secret set RELEASE_STORE_PASSWORD --repo "$repo"
read -rsp "Key-Passwort: " keypass; echo
printf '%s' "$keypass" | gh secret set RELEASE_KEY_PASSWORD --repo "$repo"
printf '%s' "$keyalias" | gh secret set RELEASE_KEY_ALIAS --repo "$repo"
echo "Secrets gesetzt für $repo."
