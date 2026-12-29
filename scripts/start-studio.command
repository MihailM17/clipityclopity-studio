#!/bin/bash
# Double-click launcher for ClipityClopity Studio (starts local Rust daemon & opens browser)
DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$DIR/server/target/release/clipmint-studio"
VIS="$DIR/server/target/release/clipity-vision"
export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.cargo/bin:$PATH"

# Auto-build native Vision tracker if missing
if [ ! -x "$VIS" ] && command -v swiftc >/dev/null 2>&1 && [ -f "$DIR/server/swift/clipity-vision.swift" ]; then
  mkdir -p "$DIR/server/target/release"
  swiftc -O "$DIR/server/swift/clipity-vision.swift" -o "$VIS" >/dev/null 2>&1 || true
fi

if ! curl -sf http://127.0.0.1:4317/api/health >/dev/null 2>&1; then
  nohup "$BIN" serve --port 4317 --web-root "$DIR/web" >/tmp/clipity-studio.log 2>&1 &
  for i in {1..30}; do
    curl -sf http://127.0.0.1:4317/api/health >/dev/null 2>&1 && break
    sleep 0.2
  done
fi

open -a "Zen" "http://127.0.0.1:4317/" 2>/dev/null || open "http://127.0.0.1:4317/"
