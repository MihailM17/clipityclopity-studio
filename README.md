# ClipityClopity Studio (v3)

A **multilingual, Bulgarian-first, Apple-Silicon-accelerated AI editorial clipping studio** — forked from [`bennettc1213/clipmint-app`](https://github.com/bennettc1213/clipmint-app) (MIT License) with **Electron and Python completely removed**, rebuilt around a single native **Rust** binary (`clipmint-studio`) acting as both a **15-tool MCP Server** and a minimal **Google Material 3** Studio UI for **Zen Browser** (or any modern browser).

---

## What Makes v3 Different

- **Whole-Video Editorial Understanding (Not Blind Keyword Clipping):**
  - **Auto-Language Detection (Bulgarian + English + Multilingual):** Uses Apple Silicon Metal GPU `whisper.cpp` (`ggml-large-v3-turbo-q8_0.bin`) + **Silero VAD** (`ggml-silero-v5.1.2.bin`) defaulting to `auto` language detection so captions and hooks match the spoken language naturally (with instant Bulgarian/English translation on request).
  - **Built-In Visual Storyboards (`extract_storyboard`):** Generates fast 4×4 contact-sheet JPGs covering the whole video so the AI actually *sees* framing, webcam/gameplay layouts, reactions, and visual reveals.
  - **Saved Content Map (`save_content_map` / `get_content_map`):** Builds and saves a structured chapter-by-chapter understanding of the whole video (summary, genre, audience appeal, chapters) and displays it cleanly in the Material 3 Studio UI.
  - **Audio Hype Peaks & Speaker Turns:** Native Rust acoustic energy peak detection (`hype_peaks`) and 2-speaker turn clustering (`[Speaker 1]` / `[Speaker 2]`) highlight genuine laugh/reaction moments and back-and-forth podcast exchanges.
- **Story-Preserving Editing & Natural Sound:**
  - **Context-Aware Multi-Cut Splicing (`segs`):** Removes dead middles or tangents with 8 ms anti-click crossfades while keeping the full narrative arc (`setup → tension → payoff`) intact.
  - **Natural Dead-Air Tightening:** Trims only awkwardly long silences (`> 0.78 s`) while keeping a natural `0.24 s` human breathing cushion so cuts never clip consonant tails or sound robotic.
  - **Content-Aware Audio Modes (`voice` / `cinema` / `raw`):** Gentle studio voice polish for talking-head/podcasts (`highpass + light afftdn + smooth compression + -14 LUFS`), or clean loudness-only `cinema` mastering for movies/music/gameplay.
- **5-Second Native Rust Direct Export (`export_clip` / `export_all`):**
  - **4 Smart Vertical Layouts:** `fill` (talking-head / vlog 9:16), `gaming` (webcam stacked above gameplay), `split` (two-speaker stacked podcast), and `fit` (full 16:9 frame centered over cinema-blurred vertical background).
  - **6 Offline Cyrillic + Latin Caption Presets:** `hustle`, `bounce`, `highlight`, `clean`, `cinema`, and `karaoke` rendered natively in Rust (`ab_glyph` + sparse PNG concat) straight into `ffmpeg` Apple Silicon `h264_videotoolbox` (1080×1920, BT.709) + `aac_at` + UTF-8 BOM `.srt` in `~/Downloads/Clipmint/`.
  - **Optional ClipityClopity Watermark:** Clean alpha-keyed mascot silhouette available via 1-click Brand Kit preset or `watermark: true` in chat.
- **Minimal Google Material 3 UI ("ClipityClopity Studio"):**
  - Custom Material 3 tonal palette seeded from ClipityClopity's deep burgundy (`#5f0c15`) and warm cream (`#fbf1e0`), Light/Dark theme toggle, Content Map card, speaker pills in the transcript drawer, TikTok/Reels safe-zone overlay, and Zen Browser WYSIWYG `OfflineAudioContext` + WebSocket hardware export.
- **Pure Native Rust (Zero Electron, Zero Python):** A single ~5.9 MB binary exposing **15 MCP tools**: `ingest_video`, `transcribe_video`, `job_status`, `get_transcript`, `extract_snippet`, `extract_storyboard`, `save_content_map`, `get_content_map`, `update_transcript`, `set_clips`, `update_clip`, `open_studio`, `export_clip`, `export_all`, and `list_projects`.

---

## Requirements (macOS Apple Silicon)

```bash
brew install ffmpeg yt-dlp deno whisper-cpp node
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
