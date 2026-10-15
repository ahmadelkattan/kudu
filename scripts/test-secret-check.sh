#!/usr/bin/env bash
# Proves the secret check refuses what it should and lets ordinary code through.
# Fake secrets are assembled at run time so this file never holds one.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
git init -q .
git config user.email t@example.com
git config user.name t
mkdir -p scripts
cp "$root/scripts/check-secrets.sh" scripts/

expect() { # expect <refuse|allow> <file> <content>
  printf '%s\n' "$3" > "$2"
  git add "$2"
  if scripts/check-secrets.sh --staged >/dev/null 2>&1; then got=allow; else got=refuse; fi
  git rm -q --cached "$2"; rm -f "$2"
  if [ "$got" != "$1" ]; then echo "FAIL: expected $1 for $2: $3" >&2; exit 1; fi
  echo "ok: $1 $2"
}

aws="AKIA$(printf 'ABCDEFGHIJKLMNOP')"
gh="ghp_$(printf 'a%.0s' $(seq 1 36))"
hex="$(printf 'ab%.0s' $(seq 1 32))"
expect refuse a.rs "let k = \"$aws\";"
expect refuse b.rs "token: $gh"
expect refuse c.rs "conn.execute(\"PRAGMA key = \\\"x'$hex'\\\"\")"
expect refuse d.txt "$(printf -- '-----BEGIN %s PRIVATE KEY-----' RSA)"
expect refuse e.toml "api_key = \"abcdefghijklmnop\""
expect refuse .env "X=1"
expect refuse store.db "x"
expect refuse dev.key "x"
mkdir -p extension .private
expect refuse extension/key.pem "x"
expect refuse .private/extension.pem "x"
expect refuse e.txt "$(printf -- '-----BEGIN %s-----' 'PRIVATE KEY')"
expect allow  f.rs "let title = \"Vault PLANTED-PM-hunter2\"; // test data"
expect allow  g.rs "let url = \"https://app.example.com/reset?token=PLANTED-TOKEN-xyz\";"
expect allow  h.rs "let k = Key::generate()?;"
expect allow  .env.example "DEV_KEY_FILE="
expect allow  i.rs "let fake = \"$aws\"; // secret-scan: allow"
expect allow  Cargo.lock "checksum = \"$(printf 'ab%.0s' $(seq 1 32))\""
echo "secret check: all cases behave"
