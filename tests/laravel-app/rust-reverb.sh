#!/usr/bin/env bash
# Replace the Laravel app's Reverb (PHP) with Laravel for Rust's Reverb
# server, on the same port and with the same app id, key and secret: the
# Laravel app keeps publishing to it through the Pusher HTTP API.
#
#   tests/laravel-app/rust-reverb.sh <directory given to setup.sh>
set -euo pipefail

app="$(cd "${1:?usage: rust-reverb.sh <laravel app directory>}" && pwd)"
here="$(cd "$(dirname "$0")" && pwd)"
toolchain="${RUST_REVERB_TOOLCHAIN:-1.99}"

rustup toolchain install "$toolchain" --profile minimal >/dev/null
RUSTUP_TOOLCHAIN="$toolchain" cargo build --quiet --manifest-path "$here/rust-reverb/Cargo.toml"

pkill -f 'artisan reverb:start' || true
for _ in $(seq 1 50); do
  curl -s -o /dev/null http://127.0.0.1:8080 || break
  sleep 0.2
done

env_value() { grep "^$1=" "$app/.env" | cut -d= -f2 | tr -d '"'; }
REVERB_APP_ID="$(env_value REVERB_APP_ID)" \
REVERB_APP_KEY="$(env_value REVERB_APP_KEY)" \
REVERB_APP_SECRET="$(env_value REVERB_APP_SECRET)" \
  nohup "$here/rust-reverb/target/debug/rust-reverb" reverb:start --host 127.0.0.1 --port 8080 \
  > "$app/storage/logs/rust-reverb.log" 2>&1 &
for _ in $(seq 1 50); do
  curl -s -o /dev/null http://127.0.0.1:8080 && break
  sleep 0.2
done
curl -s -o /dev/null http://127.0.0.1:8080
