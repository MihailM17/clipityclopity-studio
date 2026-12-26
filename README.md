# ClipStudio BG

A **Bulgarian-first, Apple-Silicon-accelerated AI video clipper** — forked from [`bennettc1213/clipmint-app`](https://github.com/bennettc1213/clipmint-app) (MIT License) with **Electron and Python completely removed**, rebuilt around a single native **Rust** binary (`clipmint-studio`) acting as both an **MCP Server** and a local Studio backend for **Zen Browser** (or any modern browser).

---

## Key Upgrades Over Upstream Clipmint

- **Pure Native Rust Backend (Zero Electron, Zero Python):** A single ~5.5 MB native Rust binary (`server/`) replaces Electron and handles video ingestion, `whisper.cpp` transcription, hard scene-cut detection, live WebSocket sync, project persistence, and hardware MP4 export.
- **MCP-Powered AI Editing (No Extra API Keys):** Exposes 12 Model Context Protocol (MCP) tools (`ingest_video`, `transcribe_video`, `job_status`, `get_transcript`, `extract_snippet`, `update_transcript`, `set_clips`, `update_clip`, `open_studio`, `export_clip`, `export_all`, `list_projects`) so an AI coding/chat assistant (such as Google Antigravity) acts as the multimodal viral editor — including listening to audio snippets to catch subtle Bulgarian & "BG-lish" words.
- **Fast Bulgarian Speech Recognition on Apple Silicon Metal GPU:** Uses Homebrew `whisper.cpp` (`ggml-large-v3-turbo-q8_0.bin`) + **Silero VAD** (`ggml-silero-v5.1.2.bin`, `-mc 0 -sns`) with Rust Cyrillic BPE token merging, DTW word-level timestamps, VAD-gap timestamp clamping, and LCS diff word-timestamp realignment when proofreading.
- **Context-Aware Multi-Cut Editing (`segs`):** Splices out boring middles, pauses, hair-fixing, and tangents cleanly with 8 ms anti-click audio crossfades and remapped Cyrillic subtitles.
- **5-Second Hardware MP4 Export (`h264_videotoolbox` + Studio Sound):**
  - **Direct Rust Export (`export_clip` / `export_all`):** Native Rust Cyrillic caption + Hook Banner renderer (`ab_glyph` + sparse PNG concat) composited straight into `ffmpeg` Apple Silicon `h264_videotoolbox` (1080×1920, BT.709) + `aac_at` + **Studio Sound** (`highpass + afftdn denoise + acompressor + loudnorm -14 LUFS`) + UTF-8 BOM `.srt` directly to `~/Downloads/Clipmint/`.
  - **Zen Browser Studio Export:** `OfflineAudioContext` + localhost WebSocket frame stream to `ffmpeg h264_videotoolbox` — 100% WYSIWYG across Firefox/Gecko-based browsers without WebCodecs/WebM limits.
- **Full Offline Cyrillic Caption Typography & Bulgarian NLP (`web/bg.js`):**
  - 28+ bundled offline Cyrillic + Latin `.woff2`/`.ttf` fonts across all 9 animated caption templates (`Montserrat`, `Russo One`, `Oswald`, `Manrope`, `Caveat`, `Inter`) + horizontal auto-fit for long uppercase Bulgarian words.
  - Bulgarian spoken filler detection, hook vocabulary, 80+ Cyrillic stem-to-emoji rules, and Bulgarian Whisper hallucination filters.
- **Creator Studio Polish:**
  - Preview-only **TikTok / Reels / Shorts Safe-Zone overlay** toggle.
  - **Scene-cut-aware face reframing** (`ffmpeg scdet` hard-cut snapping so vertical framing never slides awkwardly across cuts).
  - Custom **ClipStudio BG** brand mark + warm obsidian/ivory palette with a 1-click header accent color switcher.

---

## Requirements (macOS Apple Silicon)

```bash
brew install ffmpeg yt-dlp whisper-cpp node
```

Rust toolchain (`rustc` / `cargo`) via [rustup](https://rustup.rs).

---

## Build & Setup

```bash
# 1. Build the native Rust MCP & Studio binary
cd server && cargo build --release

# 2. Download Whisper large-v3-turbo-q8_0 (~834 MB) + Silero VAD (~864 KB) into ~/.clipmint-bg/models/
./target/release/clipmint-studio setup

# 3. Run unit & hardware VideoToolbox export tests
cargo test
cd .. && node --test tests/bg-nlp.test.mjs
```

### Launching Standalone Studio UI
Double-click `scripts/start-studio.command` or run:

```bash
./server/target/release/clipmint-studio serve --port 4317 --web-root ./web
open http://127.0.0.1:4317/
```

### Connecting as an MCP Server (e.g. Antigravity)
Add to `~/.gemini/config/mcp_config.json`:

```json
{
  "mcpServers": {
    "clipmint-studio": {
      "command": "/ABSOLUTE/PATH/TO/server/target/release/clipmint-studio",
      "args": ["mcp"],
      "env": {
        "CLIPMINT_WEB_DIR": "/ABSOLUTE/PATH/TO/web"
      }
    }
  }
}
```

---

## Credits & License

Forked from [`bennettc1213/clipmint-app`](https://github.com/bennettc1213/clipmint-app) by Bennett Church ([BencStudio](https://www.youtube.com/@BencStudio)).  
Third-party components and OFL Cyrillic fonts are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).  
Licensed under the **MIT License** — see [LICENSE](LICENSE).
