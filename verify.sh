#!/bin/sh
set -eu
cd "$(dirname "$0")"

echo "verify: cargo fmt --check"
cargo fmt --all -- --check

echo "verify: cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings

echo "verify: cargo test"
cargo test --workspace

echo "verify: generated TypeScript contracts are current"
cargo run -q -p retro-tsgen -- --check

echo "verify: feature-gated backend builds"
cargo check -q -p retro-backends --no-default-features --features chip8
cargo check -q -p retro-backends --no-default-features --features qwen8080
cargo check -q -p retro-daemon --no-default-features --features chip8
cargo check -q -p retro-daemon --no-default-features --features qwen8080

if command -v npm >/dev/null 2>&1; then
  echo "verify: desktop UI tests and production build"
  (cd apps/desktop/ui && npm test && npm run build)
fi

if [ -f apps/desktop/src-tauri/Cargo.toml ]; then
  echo "verify: Tauri host check"
  cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml
fi

echo "verify: OK"
