#!/bin/bash
# One-command setup for ClipityClopity Studio on macOS Apple Silicon
set -euo pipefail

DIR="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.cargo/bin:$PATH"

echo "🐎 ClipityClopity Studio — Apple Silicon Setup"
echo "=============================================="

# 1. Check required CLI tools
MISSING=()
for tool in ffmpeg yt-dlp whisper-cli node cargo swiftc; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    MISSING+=("$tool")
  fi
done
if [ ${#MISSING[@]} -gt 0 ]; then
  echo "❌ Missing tools: ${MISSING[*]}"
  echo "   Install Homebrew dependencies with:"
  echo "   brew install ffmpeg yt-dlp deno whisper-cpp node"
  echo "   Install Rust via https://rustup.rs and Xcode CLT via: xcode-select --install"
  exit 1
fi

# 2. Build native Rust MCP & Studio binary
echo "🦀 Building native Rust server (release)..."
(cd "$DIR/server" && cargo build --release)

# 3. Build native Apple Neural Engine Vision tracker
echo "👁️  Building native Apple Vision tracker (clipity-vision)..."
swiftc -O "$DIR/server/swift/clipity-vision.swift" -o "$DIR/server/target/release/clipity-vision"

# 4. Download Whisper large-v3-turbo-q8_0 + Silero VAD into ~/.clipmint-bg/models/
echo "🎙️  Checking / downloading Metal GPU Whisper + Silero VAD models..."
"$DIR/server/target/release/clipmint-studio" setup

# 5. Quick verification
echo "✅ Running test suites..."
(cd "$DIR/server" && cargo test --quiet)
(cd "$DIR" && node --test tests/bg-nlp.test.mjs)

echo ""
echo "🎉 All set! Launch Studio anytime with:"
echo "   open \"$DIR/scripts/start-studio.command\""
echo ""
echo "🔌 Or connect MCP in ~/.gemini/config/mcp_config.json:"
echo "   command: $DIR/server/target/release/clipmint-studio"
echo "   args:    [\"mcp\"]"
echo "   env:     { \"CLIPMINT_WEB_DIR\": \"$DIR/web\" }"
