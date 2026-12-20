#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
version="$(awk -F '"' '/^version = / { print $2; exit }' Cargo.toml)"
image="${1:-veydeck/http-test:$version}"
profile="${HTTP_TEST_BUILD_PROFILE:-release}"

pnpm -C frontend install --frozen-lockfile
pnpm -C frontend build
cargo build --locked --profile "$profile"
docker build --build-arg "BUILD_PROFILE=$profile" -t "$image" .
