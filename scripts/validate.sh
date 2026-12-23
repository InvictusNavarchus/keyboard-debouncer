#!/usr/bin/env bash
# The only list of checks, shared by the pre-release hook, ci.yml, and
# release.yml. It must not modify tracked files: cargo-release would commit the
# changes as part of the release.
set -euo pipefail
cd "$(dirname "$0")/.."

# Use the version in rust-toolchain.toml, not an inherited shell override.
unset RUSTUP_TOOLCHAIN

cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

# These redirect system paths and mock administration commands; they never touch
# the installed service.
python3 tests/service_install.py
python3 tests/install.py

cd scripts
bun install --frozen-lockfile
bun run --bun typecheck
bun run test
