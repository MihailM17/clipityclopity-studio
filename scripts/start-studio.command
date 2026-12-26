#!/bin/bash
# Double-click launcher for Clipmint BG Studio (starts local Rust daemon & opens Zen Browser)
DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$DIR/server/target/release/clipmint-studio"
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"

if ! curl -sf http://127.0.0.1:4317/api/health >/dev/null 2>&1; then
  nohup "$BIN" serve --port 4317 --web-root "$DIR/web" >/tmp/clipmint-studio.log 2>&1 &
  for i in {1..30}; do
    curl -sf http://127.0.0.1:4317/api/health >/dev/null 2>&1 && break
    sleep 0.2
  done
fi

open "http://127.0.0.1:4317/"
