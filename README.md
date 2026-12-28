<div align="center">

<img src="web/icons/clipityclopity-logo.png" alt="ClipityClopity Studio" width="112" style="border-radius: 24px;" />

# ClipityClopity Studio

**A local, Apple-Silicon-native AI editorial clipping studio for Bulgarian & multilingual creators.**  
*Zero Electron · Zero Python · Zero Monthly SaaS Fees · 100% Local on Your Mac*

<p>
  <img src="https://img.shields.io/badge/macOS-Apple%20Silicon-5f0c15?style=for-the-badge&logo=apple&logoColor=fbf1e0" alt="Apple Silicon" />
  <img src="https://img.shields.io/badge/Rust-Native%20Server%20%2B%20MCP-8e1b24?style=for-the-badge&logo=rust&logoColor=fbf1e0" alt="Rust" />
  <img src="https://img.shields.io/badge/Swift-Apple%20Vision%20ANE-5f0c15?style=for-the-badge&logo=swift&logoColor=fbf1e0" alt="Apple Vision" />
  <img src="https://img.shields.io/badge/Whisper.cpp-Metal%20GPU-2b1b1c?style=for-the-badge&logoColor=fbf1e0" alt="Metal GPU" />
  <img src="https://img.shields.io/badge/License-MIT-fbf1e0?style=for-the-badge&labelColor=5f0c15" alt="MIT License" />
</p>

<p>
  <a href="#-highlights">Highlights</a> &nbsp;·&nbsp;
  <a href="#-architecture">Architecture</a> &nbsp;·&nbsp;
  <a href="#-benchmarks">Benchmarks</a> &nbsp;·&nbsp;
  <a href="#-quick-start">Quick Start</a> &nbsp;·&nbsp;
  <a href="#-mcp-integration">MCP Setup</a>
</p>

<br />

<img src="docs/showcase-strip.jpg" alt="ClipityClopity Studio — Apple Vision Shot-by-Shot Reframing Showcase" width="100%" />

</div>

---

## Why ClipityClopity Studio?

Most AI clippers blindly slice transcripts by keywords, chop wide visuals in half, mangle Bulgarian & "BG-lish" speech, and charge monthly per-minute fees.

**ClipityClopity Studio** is built as a single **~5.9 MB native Rust binary** paired with a **153 KB Apple Neural Engine Vision tracker** (`clipity-vision`) and a minimal **Google Material 3** Studio UI for **Zen Browser**. It lets an AI editor (via **15 MCP tools**) understand the *entire* video — speech, speakers, hype peaks, and visual storyboards — before cutting a single frame.

---

## ✨ Highlights

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🧠 Whole-Video Editorial Brain</h3>
      <ul>
        <li><b>Auto-Language Metal GPU Transcription:</b> <code>whisper.cpp</code> (<code>large-v3-turbo-q8_0</code>) + Silero VAD with voiced-timeline word re-anchoring (zero drift across silences).</li>
        <li><b>Visual Storyboards:</b> Built-in 4×4 contact-sheet generator so AI actually <i>sees</i> framing, reactions, webcam corners, and wide text.</li>
        <li><b>Saved Content Map:</b> Structured chapter-by-chapter video understanding rendered cleanly in the Material 3 Studio UI.</li>
        <li><b>Bulgarian-First NLP:</b> Offline Cyrillic typography, 80+ Cyrillic stem-to-emoji rules, hallucination filtering, and audio-snippet proofreading.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>🎬 Apple Vision Pro Reframing</h3>
      <ul>
        <li><b>Shot-by-Shot <code>fill ↔ fit</code> Switching:</b> Talking heads fill the 9:16 screen; wide book excerpts, slides, and 2-subject wide shots auto-switch to full-frame <code>fit</code> inside the same clip.</li>
        <li><b>Content-Aware B-Roll Tracking:</b> Uses macOS Vision Attention Saliency on the Neural Engine to smoothly follow focal subjects (cars, props, food, action) when no faces are present.</li>
        <li><b>Smooth Pop Captions:</b> Rounded anti-aliased outlines, soft blurred drop shadows, active-word gold pop scaling, and millisecond word sync.</li>
        <li><b>Natural Sound Modes:</b> Gentle <code>voice</code> polish + 0.24s breathing-cushion silence tightening, or transparent <code>cinema</code> leveling for scores &amp; gameplay.</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>⚡ Native Apple Silicon Speed</h3>
      <ul>
        <li><b>3-Way Parallel Hardware Export:</b> Encodes up to 3 concurrent 14 Mbps BT.709 <code>h264_videotoolbox</code> streams with <code>-hwaccel videotoolbox</code> decode.</li>
        <li><b>Fast Cinema Blur &amp; Parallel PNGs:</b> 1/16th-res optical-quality background blur (~8× faster) + multi-core caption rendering.</li>
        <li><b>Zero Electron, Zero Python:</b> Instant startup, tiny RAM footprint, zero dependency breakage.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>🎨 Minimal Material 3 Studio UI</h3>
      <ul>
        <li><b>Zen Browser / Gecko Native:</b> Offline-bundled Cyrillic fonts, <code>OfflineAudioContext</code> + WebSocket VideoToolbox export, and artefact-free filmic zooms blocked near cuts.</li>
        <li><b>Live MCP Sync:</b> Edit clips from chat and watch the browser studio update instantaneously via WebSocket.</li>
        <li><b>Brand Kit &amp; Safe Zones:</b> 1-click ClipityClopity horse watermark, TikTok/Reels/Shorts safe-zone ghost overlay, and Light/Dark M3 theme toggle.</li>
      </ul>
    </td>
  </tr>
</table>

---

## 🏗 Architecture

```mermaid
flowchart LR
    A["YouTube / Twitch / Local Video"] --> B["Rust Ingest & Hardware scdet"]
    B --> C["Metal GPU whisper.cpp + Silero VAD"]
    B --> D["4×4 Visual Storyboards"]
    C --> E["15-Tool MCP Server"]
    D --> E
    E --> F["Content Map + Editorial Cuts"]
    F --> G["Apple Vision ANE Tracker<br/>(Faces · B-Roll Saliency · Wide Text)"]
    G --> H["3-Way Parallel VideoToolbox Export<br/>(1080×1920 BT.709 MP4 + UTF-8 SRT)"]
    F <-->|"Live WebSocket"| I["Material 3 Studio UI<br/>(Zen Browser)"]
```

---

## ⏱ Benchmarks

Measured live on an **Apple MacBook Pro (M2 Pro, 16 GB RAM)** processing a real 21.5-minute 1080p video essay:

| Stage | Performance | Notes |
| :--- | :---: | :--- |
| **Apple Vision Shot + B-Roll Analysis** | **~1.8s** / 60s clip | Native Swift `VNDetectFace` + `VNGenerateAttentionBasedSaliency` + `VNRecognizeText` |
| **Single Vertical Clip Export (Pop + Smart `fill/fit`)** | **~11.0s** / 53s clip | 1080×1920 H.264 VideoToolbox (14 Mbps BT.709) + AAC + smooth rounded captions + watermark |
| **Batch Export (5 Full Clips, 5.4 min total)** | **~53.2s** wall time | 3-way parallel Apple Silicon media engines (~6× real-time effective throughput) |
| **Hardware Scene-Cut Scan (21.5 min 1080p)** | **~2–3s** | `-hwaccel videotoolbox` + `fps=4,scale=320:-2,scdet` |

---

## 🚀 Quick Start

### 1. Prerequisites (macOS Apple Silicon)

```bash
brew install ffmpeg yt-dlp deno whisper-cpp node
```

Make sure you have [Rust (`cargo`)](https://rustup.rs) and Xcode Command Line Tools (`swiftc`).

### 2. Build Both Native Binaries & Download Models

```bash
# Build the native Rust MCP + Studio binary (~5.9 MB)
cd server && cargo build --release

# Build the native Apple Neural Engine Vision tracker (~153 KB)
swiftc -O swift/clipity-vision.swift -o target/release/clipity-vision

# Download Whisper large-v3-turbo-q8_0 (~834 MB) + Silero VAD (~864 KB) into ~/.clipmint-bg/models/
./target/release/clipmint-studio setup
```

### 3. Run Verification Tests

```bash
# Rust unit tests + real VideoToolbox BT.709 MP4 export test
cargo test

# Bulgarian NLP test suite
cd .. && node --test tests/bg-nlp.test.mjs
```

### 4. Launch ClipityClopity Studio

Double-click [`scripts/start-studio.command`](scripts/start-studio.command) or run:

```bash
./server/target/release/clipmint-studio serve --port 4317 --web-root ./web
open http://127.0.0.1:4317/
```

---

## 🔌 MCP Integration

Connect `clipmint-studio` to Google Antigravity (or any MCP-compatible assistant) by adding this entry to `~/.gemini/config/mcp_config.json`:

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

<details>
<summary><b>View all 15 exposed MCP tools</b></summary>

| Tool | Purpose |
| :--- | :--- |
| `ingest_video` | Download YouTube/Twitch URL or import local video + hardware scene-cut scan |
| `transcribe_video` | Metal GPU `whisper.cpp` (auto-language) + Silero VAD + hype peaks + speaker turns |
| `job_status` | Poll background ingest/transcribe jobs |
| `get_transcript` | Paginated transcript with word timestamps, speakers, and energy peaks |
| `extract_snippet` | Extract short MP3 + frames to listen & visually verify tricky words/moments |
| `extract_storyboard` | Generate 4×4 contact-sheet JPGs covering the whole video |
| `save_content_map` | Save whole-video editorial summary, genre, audience appeal, and chapters |
| `get_content_map` | Retrieve saved Content Map + project analysis metadata |
| `update_transcript` | Proofread subtitle text while preserving word-level timestamps via LCS diff |
| `set_clips` | Push whole-story clips (including multi-cut `segs` splices) + live Studio sync |
| `update_clip` | Patch a single clip's timing, hook, caption style, or layout live |
| `open_studio` | Open the project directly in Zen Browser / default browser |
| `export_clip` | Direct Rust hardware MP4 + `.srt` export (`auto`/`fill`/`fit`/`gaming`/`split`) |
| `export_all` | 3-way parallel hardware batch export of all project clips to `~/Downloads/Clipmint/` |
| `list_projects` | List all saved local Studio projects |

</details>

<details>
<summary><b>Layouts, Caption Presets &amp; Audio Modes</b></summary>

- **Layouts:** `auto` *(Apple Vision shot-by-shot `fill ↔ fit` + B-roll tracking)* · `fill` · `fit` · `gaming` *(webcam top + gameplay bottom)* · `split` *(2-speaker stacked)*
- **Caption Presets:** `pop` / `hustle` *(default — bold Montserrat Black + smooth rounded outline + gold active pop)* · `bounce` · `highlight` · `clean` · `cinema` · `karaoke`
- **Audio Modes:** `voice` *(gentle denoise + smooth leveling + -14 LUFS + natural silence tightening)* · `cinema` *(-14 LUFS transparent loudness for movie scores/gameplay)* · `raw`

</details>

---

## 📄 Credits & License

Forked from [`bennettc1213/clipmint-app`](https://github.com/bennettc1213/clipmint-app) by Bennett Church ([BencStudio](https://www.youtube.com/@BencStudio)).  
Third-party libraries and bundled OFL Cyrillic fonts are documented in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).  
Released under the **MIT License** — see [LICENSE](LICENSE).
