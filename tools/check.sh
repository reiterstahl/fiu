#!/usr/bin/env bash
# Format, lints for Windows and the tests that do not need Windows. Needs only Docker.
set -euo pipefail
cd "$(dirname "$0")/.."
docker build -q -t fiu-check tools >/dev/null
mkdir -p .cache/cargo
docker run --rm --init --memory=2500m --memory-swap=2500m --cpus=3 --user "$(id -u):$(id -g)" \
  -v "$PWD:/src" -v "$PWD/.cache:/cache" fiu-check sh -ec '
    cargo fmt --all --check
    cargo clippy --locked --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
    cargo test --locked --workspace'
