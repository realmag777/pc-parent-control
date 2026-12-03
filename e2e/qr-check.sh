#!/usr/bin/env bash
# QR encoder check: encode with server/panel/qr.js, decode with a real scanner.
# Run from the repo root (Git Bash): bash e2e/qr-check.sh
set -e
OUT="$PWD/e2e/artifacts/qr"
mkdir -p "$OUT"
MSYS_NO_PATHCONV=1 docker run --rm -v "$PWD:/src" -v "$OUT:/out" node:24-alpine node /src/e2e/qr-gen.js
MSYS_NO_PATHCONV=1 docker run --rm -v "$OUT:/out" debian:trixie-slim sh -c '
  apt-get update -qq >/dev/null && apt-get install -y -qq zbar-tools >/dev/null 2>&1
  fails=0
  for f in /out/*.pbm; do
    n=$(basename "$f" .pbm)
    got=$(zbarimg --raw -q "$f" 2>/dev/null)
    if [ "$got" = "$(cat /out/$n.txt)" ]; then echo "ok   $n"; else echo "FAIL $n"; fails=$((fails+1)); fi
  done
  exit $fails'
