#!/usr/bin/env bash
# Refuses anything that looks like a key, token or secret.
#
#   scripts/check-secrets.sh --staged   # what is about to be committed (the pre-commit hook)
#   scripts/check-secrets.sh --all      # every tracked file (CI)
#
# A line that is a deliberate false positive can carry the marker `secret-scan: allow`.
set -euo pipefail

mode="${1:---staged}"
self="scripts/check-secrets.sh"

patterns=(
  '-----BEGIN [A-Z ]*PRIVATE KEY( BLOCK)?-----'
  '(AKIA|ASIA)[0-9A-Z]{16}'
  'aws_secret_access_key[[:space:]]*[:=]'
  'gh[pousr]_[A-Za-z0-9]{36,}'
  'github_pat_[A-Za-z0-9_]{60,}'
  'xox[abposr]-[A-Za-z0-9-]{10,}'
  'sk-ant-[A-Za-z0-9_-]{20,}'
  'sk-(proj-)?[A-Za-z0-9_-]{32,}'
  'AIza[0-9A-Za-z_-]{35}'
  '(sk|rk)_live_[0-9A-Za-z]{20,}'
  'eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}'
  '["'"'"'][0-9a-fA-F]{64}["'"'"']'
  "x'[0-9a-fA-F]{64}'"
  '(password|passwd|secret|api[_-]?key|access[_-]?token|private[_-]?key)[[:space:]]*[:=][[:space:]]*["'"'"'][^"'"'"'[:space:]]{12,}["'"'"']'
)
# Files that must never be committed, whatever they contain.
forbidden_names='(^|/)(\.env(\.[^/]*)?|id_(rsa|dsa|ecdsa|ed25519)(\.pub)?|[^/]*\.(pem|p12|pfx|key|db|db-wal|db-shm|sqlite3?|gguf|safetensors))$'

args=()
for p in "${patterns[@]}"; do args+=(-e "$p"); done

case "$mode" in
  --staged) files=$(git diff --cached --name-only --diff-filter=ACMR) ;;
  --all) files=$(git ls-files) ;;
  *) echo "usage: $0 [--staged|--all]" >&2; exit 2 ;;
esac

status=0
while IFS= read -r f; do
  [ -z "$f" ] && continue
  if echo "$f" | grep -Eq "$forbidden_names" && ! echo "$f" | grep -q '\.env\.example$'; then
    echo "secret check: refusing to commit $f (file type is never committed)" >&2
    status=1
    continue
  fi
  [ "$f" = "$self" ] && continue
  # Lockfiles hold public SHA-256 checksums of packages, which look like raw keys.
  case "$f" in Cargo.lock|*/Cargo.lock) continue ;; esac
  if [ "$mode" = --staged ]; then
    content=$(git show ":$f" 2>/dev/null || true)
  else
    content=$(cat "$f" 2>/dev/null || true)
  fi
  hits=$(printf '%s\n' "$content" | grep -nIE "${args[@]}" | grep -v 'secret-scan: allow' || true)
  if [ -n "$hits" ]; then
    echo "secret check: $f looks like it holds a secret:" >&2
    printf '%s\n' "$hits" | sed 's/^/    /' | cut -c1-160 >&2
    status=1
  fi
done <<< "$files"

if [ "$status" -ne 0 ]; then
  echo "secret check: commit refused. Remove the secret (and rotate it if it was real)." >&2
fi
exit "$status"
