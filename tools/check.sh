#!/usr/bin/env bash
# Local CI for the Rust port. Fails if formatting, clippy or tests fail.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
# The concurrency tests assert on wall-clock lock waits and share global
# in-process table locks, so interleaving across test threads is not
# deterministic. Run them serially by default; callers may override.
RUST_TEST_THREADS="${RUST_TEST_THREADS:-1}" cargo test --workspace
