#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
if (( $# )); then
  echo "镜像版本由 Cargo.toml 决定，请使用 IMAGE_REPOSITORY 指定仓库。" >&2
  exit 1
fi
version="$(./set-version.sh --print)"
image="${IMAGE_REPOSITORY:-veydeck/http-test}:$version"
profile="${HTTP_TEST_BUILD_PROFILE:-release}"

pnpm -C frontend install --frozen-lockfile
pnpm -C frontend build
cargo build --locked --profile "$profile"
docker build --build-arg "BUILD_PROFILE=$profile" -t "$image" .
