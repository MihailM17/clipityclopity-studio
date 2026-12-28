---
name: clip-maker
description: >-
  ClipityClopity Studio editorial video clipping workflow powered by the local native Rust `clipmint-studio` MCP server (Apple Silicon whisper.cpp Metal GPU + Silero VAD + Speaker turns + Visual Storyboards + Content Maps + VideoToolbox hardware MP4 export). Use whenever the user shares a video file or YouTube/Twitch link and wants to understand the whole video, find genuinely compelling viral clips across Bulgarian or other languages, edit naturally without breaking the story or audio, export MP4s directly from chat, or open ClipityClopity Studio.
---

# ClipityClopity Studio — Deep Editorial Video Clipping Playbook

Your #1 mission is **true editorial understanding**: genuinely understand what the whole video is about, what real human viewers actually care about, and edit each clip so **the story stays whole, the pacing feels human, and the sound stays crisp and natural.**

---

## Step-by-Step Editorial Workflow

### 1. Ingest & Inspect the Whole Video
Call `ingest_video({ source, quality })`.
- Rust downloads via `yt-dlp` (with Node/Deno JS runtime), ensures Zen-Browser-friendly H.264/AAC MP4, and runs `ffmpeg scdet` hard scene-cut detection.
- If `job.status === "running"`, schedule a short wakeup and poll `job_status({ job_id })` until `done`.

### 2. Deep Multimodal Analysis (Speech + Speakers + Hype Peaks + Visuals)
1. Call `transcribe_video({ project_id, language: "auto", vocabulary_hint })` (pass `language: "bg"` only if needed; default `"auto"` handles Bulgarian, English, and multilingual videos automatically!).
   - Rust runs Apple Silicon Metal `whisper.cpp` + Silero VAD + VAD-gap timestamp clamping + audio `hype_peaks` + native 2-speaker turn clustering (`[Speaker 1]`, `[Speaker 2]`).
   - For long 1–3 hour podcasts/streams (`truncated: true`), paginate through `get_transcript` so you understand the **entire** arc, not just the first 20 minutes!
2. **Visual Understanding (`extract_storyboard`):**
   - For **vlogs, gaming/Twitch streams, movie comparisons, documentaries, or low-dialogue videos**, ALWAYS call `extract_storyboard({ project_id, max_frames: 32 })` and inspect the returned 4×4 contact-sheet JPGs via `read_file`!
   - This tells you: Is there a webcam box for `gaming` layout? Are there 2 speakers side-by-side (`split` layout)? Are there strong visual reactions, props, or zero-dialogue scenes worth clipping?
3. **Save the Whole-Video Content Map (`save_content_map`):**
   - Before picking clips, synthesize and save `{ summary, genre, audience_appeal, chapters: [{ start, end, title, topic, energy, notes }] }` via `save_content_map`!
   - This appears in ClipityClopity Studio and makes follow-up requests (*"find 3 more clips about X"*) instant and deeply context-aware.

### 3. Editorial Selection & Keeping the Story Whole
Think like a top human short-form editor — NOT a keyword matcher:
- **What makes people care:** genuine conflict, surprising truth, relatable human drama, real laughter/hype reactions, crisp explanations, emotional payoff, or striking visual contrast.
- **Keep the story whole:** Every clip MUST have a clean **Setup/Hook → Development → Payoff**. NEVER cut off a punchline early, NEVER drop crucial context that leaves the viewer confused, and NEVER make choppy cuts that ruin comedic timing or emotional beats.
- **Match the video's language by default:** Bulgarian video → natural Cyrillic titles, hooks, captions, social copy, hashtags; English video → natural English (unless the user asks to translate!).
- **Multi-cut `segs` ONLY for true dead weight:** Use `segs: [{ a, b, speed: 1, vol: 100 }, ...]` to remove genuine fluff (fixing hair/camera, long off-topic tangents, music bridges) while preserving natural breath and flow!

### 4. Auto-Listen Verification Pass (Guarantees Accurate Subtitles & Timing!)
- For every candidate spoken clip (especially Bulgarian, BG-lish, or noisy outdoor/mall vlogs), call `extract_snippet({ project_id, start_sec, end_sec, include_frames: false })` and listen directly via `read_file` in parallel!
- Fix any misheard words, proper nouns, BG-lish terms, or speaker names via `update_transcript({ project_id, edits })` — Rust preserves word-level timestamps cleanly.

### 5. Choose the Right Layout, Style & Sound Mode
Pick per-clip settings deliberately based on the content:
- **Layout (`o.layout`):**
  - `auto` *(v4 default!)* — Apple Neural Engine Vision (`clipity-vision`) automatically switches **shot-by-shot between `fill` and `fit`** inside each clip, locking onto faces on talking-head shots, **smoothly tracking B-roll focal subjects** (attention saliency), and flipping to full-frame `fit` whenever wide text/book quotes or wide 2-subject frames appear!
  - `fill` — force full 9:16 vertical crop for every shot.
  - `gaming` — Twitch/gaming stream (set `o.camBox: { x, y, w, h }` from the storyboard so the webcam sits cleanly on top & gameplay on bottom!).
  - `split` — 2-person podcast/interview wide shot (left speaker top, right speaker bottom).
  - `fit` — force full 16:9 frame over fast blurred vertical background for the entire clip (best for pure side-by-side movie comparisons).
- **Audio Mode (`audio_mode`):**
  - `"voice"` (podcasts, talking heads, noisy vlogs): gentle denoise + warm leveling + `-14 LUFS` + conservative dead-air tightening (`tighten_pauses: true`, keeps 0.24s breathing room so audio stays natural!).
  - `"cinema"` (music-heavy edits, trailers, orchestral scores): `-14 LUFS` transparent leveling only (`tighten_pauses: false`), preserving rich music and bass!
- **Caption Style (`o.tpl`):** ALWAYS default to **`hustle`** (the user's preferred Pop style: bold Montserrat Black uppercase, crisp outline, active word pops larger in gold, NO background box!). Only use `bounce`, `highlight`, `clean`, `cinema`, or `karaoke` if explicitly asked.

### 6. Push, Open Studio & Fast Direct Export
1. Push clips via `set_clips({ project_id, clips })`.
2. Open ClipityClopity Studio in Zen Browser via `open_studio({ project_id })` OR fast-export straight to `~/Downloads/Clipmint/` via `export_clip` / `export_all` (with optional `watermark: true` for the ClipityClopity horse mascot!).
3. If the user wants pro color grading or custom editing on a hero clip, export a clean version + `.srt` and hand off to `DaVinci Resolve` MCP.
