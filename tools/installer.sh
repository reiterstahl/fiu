#!/usr/bin/env bash
# Builds dist/Instalar-Fiu-x.y.z.exe from the programs in a folder. Needs only Docker.
#   tools/installer.sh [folder]   (default: the release build for windows-gnu)
set -euo pipefail
cd "$(dirname "$0")/.."
from=$(realpath --relative-to=installer "${1:-target/x86_64-pc-windows-gnu/release}")
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
docker build -q -t fiu-check tools >/dev/null
mkdir -p dist
docker run --rm --init --user "$(id -u):$(id -g)" -v "$PWD:/src" fiu-check \
  makensis -INPUTCHARSET UTF8 -V2 -WX "-DVERSION=$version" "-DFROM=$from" installer/fiu.nsi
ls -l "dist/Instalar-Fiu-$version.exe"
