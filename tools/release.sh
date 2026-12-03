#!/usr/bin/env bash
# Build a release folder: out/deploy-blocker/deploy-<version>/ (+ .zip).
# Run from the repo root in Git Bash. Everything is built in Docker.
set -euo pipefail
VER=$(grep -m1 '^version' agent/Cargo.toml | cut -d'"' -f2)
DEST="out/deploy-blocker/deploy-$VER"
rm -rf "$DEST" && mkdir -p "$DEST/server"
MSYS_NO_PATHCONV=1 docker run --rm -v "$PWD:/src" -v blocker-cargo:/usr/local/cargo/registry -v blocker-target:/src/agent/target \
  -w /src/agent blocker-builder:dev sh -c "cargo build --release --target x86_64-pc-windows-gnu && cp target/x86_64-pc-windows-gnu/release/blocker.exe /src/$DEST/blocker.exe"
cp -r server/src server/panel server/Dockerfile server/docker-compose.yml server/package.json server/.env.example server/Caddyfile.example "$DEST/server/"
rm -f "$DEST/server/panel/.keep"
cp DEPLOY.md README.md "$DEST/"
( cd "$DEST" && sha256sum blocker.exe > blocker.exe.sha256 )
powershell.exe -NoProfile -Command "Compress-Archive -Path '$DEST\*' -DestinationPath '$DEST.zip' -Force"
echo "release: $DEST (+ .zip)"
ls -la "$DEST"
