#!/usr/bin/env bash
# Build a release folder: out/deploy-pc-parent-control/deploy-<version>/ (+ .zip).
# Run from the repo root in Git Bash. Everything is built in Docker.
set -euo pipefail
VER=$(grep -m1 '^version' agent/Cargo.toml | cut -d'"' -f2)
DEST="out/deploy-pc-parent-control/deploy-$VER"
rm -rf "$DEST" && mkdir -p "$DEST/server"
MSYS_NO_PATHCONV=1 docker run --rm -v "$PWD:/src" -v pcpc-cargo:/usr/local/cargo/registry -v pcpc-target:/src/agent/target \
  -w /src/agent pcpc-builder:dev sh -c "cargo build --release --target x86_64-pc-windows-gnu && cp target/x86_64-pc-windows-gnu/release/pc-parent-control.exe /src/$DEST/pc-parent-control.exe"
cp -r server/src server/panel server/Dockerfile server/docker-compose.yml server/package.json server/.env.example server/Caddyfile.example "$DEST/server/"
rm -f "$DEST/server/panel/.keep"
cp DEPLOY.md README.md "$DEST/"
( cd "$DEST" && sha256sum pc-parent-control.exe > pc-parent-control.exe.sha256 )
powershell.exe -NoProfile -Command "Compress-Archive -Path '$DEST\*' -DestinationPath '$DEST.zip' -Force"
echo "release: $DEST (+ .zip)"
ls -la "$DEST"
