use crate::media::{
    analyze_samples_16k, assign_speakers_from_samples, detect_hype_peaks, extract_whisper_wav,
    read_wav_samples_16k, resolve_bin,
};
use crate::store::{models_dir, round3, HypePeak, Segment, Word};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use tokio::process::Command;

pub const DEFAULT_MODEL_FILE: &str = "ggml-large-v3-turbo-q8_0.bin";
pub const DEFAULT_MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin";
pub const STUDIO_MODEL_FILE: &str = "ggml-large-v3-q5_0.bin";
pub const VAD_MODEL_FILE: &str = "ggml-silero-v5.1.2.bin";
pub const VAD_MODEL_URL: &str =
    "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin";

pub fn resolve_vad_model() -> Option<PathBuf> {
    let p = models_dir().join(VAD_MODEL_FILE);
    if p.exists() { Some(p) } else { None }
}

pub fn resolve_model_path(model_name: Option<&str>) -> Result<PathBuf> {
    let dir = models_dir();
    if let Some(name) = model_name {
        let trimmed = name.trim();
        if trimmed.eq_ignore_ascii_case("studio") || trimmed.eq_ignore_ascii_case("large-v3") {
            let studio = dir.join(STUDIO_MODEL_FILE);
            if studio.exists() {
                return Ok(studio);
            }
        }
        if !trimmed.is_empty() && trimmed != "turbo" && trimmed != "default" && trimmed != "studio" {
            let p = PathBuf::from(trimmed);
            if p.exists() {
                return Ok(p);
            }
            let in_dir = dir.join(trimmed);
            if in_dir.exists() {
                return Ok(in_dir);
            }
            let with_ext = dir.join(format!("ggml-{}.bin", trimmed));
            if with_ext.exists() {
                return Ok(with_ext);
            }
        }
    }

    let default = dir.join(DEFAULT_MODEL_FILE);
    if default.exists() {
        return Ok(default);
    }

    // Fallback to any .bin model in models_dir
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("bin") {
                return Ok(p);
            }
        }
    }

    bail!(
        "Whisper GGML model not found in {}. Run `clipmint-studio setup` to download {}.",
        dir.display(),
        DEFAULT_MODEL_FILE
    );
}

pub fn normalize_whisper_lang(lang: &str) -> (&'static str, String) {
    match lang.trim().to_lowercase().as_str() {
        "" | "auto" => ("auto", "auto".to_string()),
        "bg" | "bulgarian" | "български" => ("bg", "bulgarian".to_string()),
        "en" | "english" => ("en", "english".to_string()),
        "es" | "spanish" => ("es", "spanish".to_string()),
        "fr" | "french" => ("fr", "french".to_string()),
        "de" | "german" => ("de", "german".to_string()),
        "ru" | "russian" => ("ru", "russian".to_string()),
        "it" | "italian" => ("it", "italian".to_string()),
        "pt" | "portuguese" => ("pt", "portuguese".to_string()),
        other => ("auto", other.to_string()),
    }
}

/// Runs native Homebrew `whisper-cli` (Apple Silicon Metal GPU) + Rust RMS audio analysis + speaker turns.
pub async fn run_transcription(
    video_path: &Path,
    project_dir: &Path,
    language: &str,
    model_name: Option<&str>,
    vocabulary_hint: Option<&str>,
) -> Result<(Vec<Segment>, Vec<[f64; 2]>, Vec<f32>, Vec<HypePeak>, String)> {
    let model_path = resolve_model_path(model_name)?;
    let wav_path = project_dir.join("audio_16k.wav");
    extract_whisper_wav(video_path, &wav_path).await?;

    let samples = read_wav_samples_16k(&wav_path)?;
    let (silences, energy) = analyze_samples_16k(&samples);
    let hype_peaks = detect_hype_peaks(&energy);
    let (lang_code, mut canonical_lang) = normalize_whisper_lang(language);

    let whisper = resolve_bin("whisper-cli");
    let out_prefix = project_dir.join("whisper_out");
    let out_json = project_dir.join("whisper_out.json");
    let _ = std::fs::remove_file(&out_json);

    let base_prompt = if lang_code == "bg" {
        "Транскрипция на български език с правилна пунктуация, главни букви и естествени английски термини, когато се използват в речта."
    } else {
        ""
    };
    let full_prompt = match vocabulary_hint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(hint) if !base_prompt.is_empty() => format!("{} Ключови имена и термини: {}", base_prompt, hint),
        Some(hint) => hint.to_string(),
        None => base_prompt.to_string(),
    };

    let model_file_str = model_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let dtw_preset = if model_file_str.contains("large-v3-turbo") {
        Some("large.v3.turbo")
    } else if model_file_str.contains("large-v3") {
        Some("large.v3")
    } else {
        None
    };

    let vad_model = resolve_vad_model();
    let run_once = |use_dtw: bool, use_vad: bool| {
        let mut cmd = Command::new(&whisper);
        cmd.arg("-m")
            .arg(&model_path)
            .arg("-f")
            .arg(&wav_path)
            .arg("-l")
            .arg(lang_code)
            .arg("-ojf")
            .arg("-of")
            .arg(&out_prefix)
            .args([
                "-t", "6",
                "-bs", "1",
                "-bo", "1",
                "-sns",
                "--no-speech-thold", "0.65",
                "--entropy-thold", "2.4",
                "--max-context", "0",
            ]);
        if use_vad {
            if let Some(ref vm) = vad_model {
                cmd.arg("--vad")
                    .arg("-vm")
                    .arg(vm)
                    .args(["-vt", "0.50", "-vsd", "180", "-vp", "60"]);
            }
        }
        if use_dtw {
            if let Some(preset) = dtw_preset {
                cmd.args(["-dtw", preset]);
            }
        }
        if !full_prompt.is_empty() {
            cmd.args(["--prompt", &full_prompt]);
        }
        cmd
    };

    let mut out = run_once(dtw_preset.is_some(), vad_model.is_some())
        .output()
        .await
        .context("Failed to execute whisper-cli (is `brew install whisper-cpp` installed?)")?;

    // If -dtw + --vad fails on a custom model, retry with VAD only, then plain
    if (!out.status.success() || !out_json.exists()) && dtw_preset.is_some() {
        out = run_once(false, vad_model.is_some())
            .output()
            .await
            .context("Failed to execute whisper-cli fallback")?;
    }
    if (!out.status.success() || !out_json.exists()) && vad_model.is_some() {
        out = run_once(false, false)
            .output()
            .await
            .context("Failed to execute whisper-cli plain fallback")?;
    }

    if !out.status.success() || !out_json.exists() {
        bail!(
            "whisper-cli failed: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .rev()
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }

    let raw_json: Value = serde_json::from_slice(&std::fs::read(&out_json)?)
        .context("Failed to parse whisper-cli JSON output")?;

    // If language was "auto", adopt Whisper's detected language
    if canonical_lang == "auto" {
        if let Some(det) = raw_json["result"]["language"].as_str() {
            let (_, mapped) = normalize_whisper_lang(det);
            if mapped != "auto" {
                canonical_lang = mapped;
            }
        }
    }

    let mut segments = parse_whisper_json(&raw_json);
    clamp_vad_stretched_segments(&mut segments, &silences);
    mark_energy_peaks(&mut segments, &energy);
    assign_speakers_from_samples(&samples, &mut segments);

    // Clean up heavy temporary 16k WAV (keep whisper_out.json for debugging)
    let _ = std::fs::remove_file(&wav_path);

    Ok((segments, silences, energy, hype_peaks, canonical_lang))
}

fn is_special_token(text: &str) -> bool {
    let t = text.trim();
    t.is_empty() || (t.starts_with("[_") && t.ends_with(']'))
}

fn is_hallucination_line(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    let low = t.to_lowercase();
    let junk_exact = [
        "thank you.",
        "thank you",
        "thanks for watching!",
        "thanks for watching.",
        "thanks for watching",
        "thank you for watching!",
        "thank you for watching.",
        "благодаря за гледането!",
        "благодаря за гледането.",
        "благодаря за гледането",
        "благодаря ви за гледането.",
        "благодаря ви за гледането!",
        "абонирайте се за канала.",
        "абонирайте се за канала!",
        "абонирайте се!",
        "абонирайте се.",
        "субтитри:",
        "продължението следва...",
        "продолжение следует...",
        "субтитры создавал",
        "музыка",
        "музыка.",
        "музика",
        "музика.",
        "...",
        "you",
        "bye.",
    ];
    if junk_exact.contains(&low.as_str()) {
        return true;
    }
    if low.starts_with("субтитри ")
        || low.starts_with("субтитрите ")
        || low.starts_with("превод и субтитри")
        || low.starts_with("редактор на субтитри")
        || low.starts_with("subtitles by")
        || low.starts_with("субтитры ")
        || low.starts_with("музиката:")
        || low.starts_with("музика:")
    {
        return true;
    }
    // Brackets-only stage directions like [музика], (смях), ♪
    if (t.starts_with('[') && t.ends_with(']'))
        || (t.starts_with('(') && t.ends_with(')'))
        || t.chars().all(|c| c == '♪' || c == '.' || c.is_whitespace())
    {
        return true;
    }
    false
}

/// Collapses Whisper repetition loops (e.g., "и така, и така, и така, и така")
fn collapse_loops(text: &str) -> String {
    let mut words: Vec<String> = text.split_whitespace().map(|s| s.to_string()).collect();
    let norm = |slice: &[String]| -> String {
        slice
            .iter()
            .map(|w| {
                w.chars()
                    .filter(|c| c.is_alphanumeric())
                    .flat_map(|c| c.to_lowercase())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ")
    };

    for n in 1..=6 {
        let mut i = 0;
        while i + n * 3 <= words.len() {
            let key = norm(&words[i..i + n]);
            if key.trim().is_empty() {
                i += 1;
                continue;
            }
            let mut r = 1;
            while i + (r + 1) * n <= words.len() && norm(&words[i + r * n..i + (r + 1) * n]) == key
            {
                r += 1;
            }
            if r >= if n == 1 { 4 } else { 3 } {
                words.drain(i + n..i + r * n);
            } else {
                i += 1;
            }
        }
    }
    words.join(" ")
}

#[derive(Debug, Clone)]
pub struct RawToken {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// Merges Whisper BPE subword tokens (including multi-byte Cyrillic pieces like `" Бъл"`, `"гар"`, `"ия"`)
/// into whole words with accurate monotonic timestamps.
pub fn merge_whisper_tokens(tokens: &[RawToken], seg_start: f64, seg_end: f64) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();

    for tok in tokens {
        if is_special_token(&tok.text) {
            continue;
        }
        let starts_with_space = tok.text.starts_with(' ') || tok.text.starts_with('\t') || tok.text.starts_with('\n');
        let piece = tok.text.trim();
        if piece.is_empty() {
            continue;
        }

        // Punctuation-only tokens attach to the previous word
        let is_pure_punct = piece.chars().all(|c| !c.is_alphanumeric());

        if let Some(last) = words.last_mut() {
            if !starts_with_space || is_pure_punct {
                last.w.push_str(piece);
                if tok.end > last.e {
                    last.e = tok.end;
                }
                continue;
            }
        }

        let s = tok.start.clamp(seg_start, seg_end);
        let e = tok.end.clamp(s, seg_end);
        words.push(Word {
            w: piece.to_string(),
            s,
            e,
        });
    }

    // Ensure every word has positive duration and monotonic non-overlapping bounds
    let n = words.len();
    for i in 0..n {
        if words[i].e <= words[i].s {
            let next_s = if i + 1 < n { words[i + 1].s } else { seg_end };
            let fallback_e = if next_s > words[i].s + 0.04 {
                next_s
            } else {
                (words[i].s + 0.15).min(seg_end.max(words[i].s + 0.05))
            };
            words[i].e = fallback_e;
        }
        if i + 1 < n && words[i].e > words[i + 1].s {
            if words[i + 1].s > words[i].s + 0.03 {
                words[i].e = words[i + 1].s;
            } else {
                words[i + 1].s = words[i].e;
            }
        }
        words[i].s = round3(words[i].s);
        words[i].e = round3(words[i].e.max(words[i].s + 0.03));
    }

    words
}

/// Parses `whisper-cli -ojf` full JSON format into clean word-aligned Segments.
pub fn parse_whisper_json(raw: &Value) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let Some(items) = raw["transcription"].as_array() else {
        return out;
    };

    for item in items {
        let seg_s = item["offsets"]["from"].as_f64().unwrap_or(0.0) / 1000.0;
        let seg_e = item["offsets"]["to"].as_f64().unwrap_or(seg_s + 0.5) / 1000.0;
        let raw_text = item["text"].as_str().unwrap_or("").trim();
        let cleaned_text = collapse_loops(raw_text);
        if is_hallucination_line(&cleaned_text) {
            continue;
        }

        let mut raw_tokens = Vec::new();
        if let Some(toks) = item["tokens"].as_array() {
            for tk in toks {
                let txt = tk["text"].as_str().unwrap_or("");
                if is_special_token(txt) {
                    continue;
                }
                let from_ms = tk["offsets"]["from"].as_f64().unwrap_or(seg_s * 1000.0);
                let to_ms = tk["offsets"]["to"].as_f64().unwrap_or(from_ms + 80.0);
                let dtw_ms = tk["t_dtw"].as_f64().unwrap_or(-1.0);
                // Use DTW timestamp when valid (>= 0) for sharper word alignment
                let s = if dtw_ms >= 0.0 {
                    (dtw_ms / 1000.0).clamp(seg_s, seg_e)
                } else {
                    from_ms / 1000.0
                };
                let e = (to_ms / 1000.0).max(s);
                raw_tokens.push(RawToken {
                    text: txt.to_string(),
                    start: s,
                    end: e,
                });
            }
        }

        let mut words = merge_whisper_tokens(&raw_tokens, seg_s, seg_e);

        // If loop collapsing changed text noticeably or tokens were empty, spread words evenly
        if words.is_empty() || cleaned_text != raw_text {
            let dummy = Segment {
                s: round3(seg_s),
                e: round3(seg_e.max(seg_s + 0.2)),
                text: cleaned_text.clone(),
                words,
                peak: false,
                speaker: None,
            };
            words = crate::store::realign_segment_words(&dummy, &cleaned_text).words;
        }

        if words.is_empty() {
            continue;
        }

        let text = words.iter().map(|w| w.w.as_str()).collect::<Vec<_>>().join(" ");
        if is_hallucination_line(&text) {
            continue;
        }

        // Deduplicate identical consecutive lines (common Whisper stutter)
        if let Some(prev) = out.last_mut() {
            if prev.text.eq_ignore_ascii_case(&text) && (seg_e - seg_s) < 2.5 {
                prev.e = round3(prev.e.max(seg_e));
                continue;
            }
        }

        out.push(Segment {
            s: round3(seg_s),
            e: round3(seg_e.max(seg_s + 0.1)),
            text,
            words,
            peak: false,
            speaker: None,
        });
    }

    // Prevent segment overlap
    for i in 0..out.len().saturating_sub(1) {
        if out[i].e > out[i + 1].s {
            out[i].e = round3((out[i + 1].s).max(out[i].s + 0.1));
        }
    }

    out
}

/// When `whisper-cli --vad` skips a long music/silence montage, the first line spoken right after
/// the gap can inherit the pre-gap `offsets.from` (e.g. a 3-word sentence spanning 40+ seconds).
/// Snap such stretched segments forward onto their real spoken window right before `seg.e`.
pub fn clamp_vad_stretched_segments(segments: &mut [Segment], silences: &[[f64; 2]]) {
    for seg in segments.iter_mut() {
        let n_words = seg.words.len().max(1);
        let dur = seg.e - seg.s;
        let max_plausible = (n_words as f64 * 0.85).max(3.5);
        if dur <= max_plausible {
            continue;
        }
        // If there is a long silence inside [seg.s, seg.e], snap start after the last silence before seg.e
        let mut new_s = seg.e - (n_words as f64 * 0.52).clamp(1.2, max_plausible);
        for &[a, b] in silences {
            if a > seg.s + 0.3 && b < seg.e - 0.4 && (b - a) >= 0.8 {
                new_s = new_s.max(b - 0.1);
            }
        }
        new_s = round3(new_s.clamp(seg.s, (seg.e - 0.4).max(seg.s)));
        if new_s > seg.s + 0.5 {
            seg.s = new_s;
            // Re-spread word timestamps cleanly over the snapped spoken window
            let span = (seg.e - seg.s).max(0.2);
            let total_chars: usize = seg
                .words
                .iter()
                .map(|w| w.w.chars().count().max(1))
                .sum::<usize>()
                .max(1);
            let mut cur = seg.s;
            for w in &mut seg.words {
                let d = span * (w.w.chars().count().max(1) as f64) / (total_chars as f64);
                w.s = round3(cur);
                w.e = round3((cur + d).max(cur + 0.04));
                cur += d;
            }
        }
    }
}

pub fn mark_energy_peaks(segments: &mut [Segment], energy: &[f32]) {
    if energy.is_empty() {
        return;
    }
    let avg: f32 = energy.iter().sum::<f32>() / (energy.len() as f32);
    let peak_thr = (avg * 1.45).clamp(0.55, 0.85);
    for seg in segments.iter_mut() {
        let a = (seg.s.floor() as usize).min(energy.len().saturating_sub(1));
        let b = (seg.e.ceil() as usize).min(energy.len());
        let max_e = energy[a..b.max(a + 1)]
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        seg.peak = max_e >= peak_thr;
    }
}

/// Formats segments into a compact AI-ready transcript with `[index] [start-end] [PEAK]` lines.
pub fn format_ai_transcript(
    segments: &[Segment],
    start_sec: Option<f64>,
    end_sec: Option<f64>,
    search: Option<&str>,
    only_peaks: bool,
    max_chars: usize,
) -> (String, usize, usize, bool) {
    let q = search.map(|s| s.to_lowercase());
    let mut lines = Vec::new();
    let mut total_chars = 0usize;
    let mut first_idx = None;
    let mut last_idx = 0usize;
    let mut truncated = false;
    let mut prev_end = 0.0f64;

    for (idx, seg) in segments.iter().enumerate() {
        if let Some(s0) = start_sec {
            if seg.e < s0 {
                prev_end = seg.e;
                continue;
            }
        }
        if let Some(e0) = end_sec {
            if seg.s > e0 {
                break;
            }
        }
        if only_peaks && !seg.peak {
            prev_end = seg.e;
            continue;
        }
        if let Some(ref needle) = q {
            if !seg.text.to_lowercase().contains(needle) {
                prev_end = seg.e;
                continue;
            }
        }

        let pause_tag = if idx > 0 && seg.s - prev_end >= 1.5 {
            format!(" [PAUSE {:.1}s]", seg.s - prev_end)
        } else {
            String::new()
        };
        let spk_tag = seg
            .speaker
            .as_deref()
            .map(|s| format!(" [{}]", s))
            .unwrap_or_default();
        let peak_tag = if seg.peak { " [PEAK]" } else { "" };
        let line = format!(
            "#{} [{:.1}-{:.1}]{}{}{} {}",
            idx, seg.s, seg.e, spk_tag, pause_tag, peak_tag, seg.text
        );

        if total_chars + line.len() + 1 > max_chars && !lines.is_empty() {
            truncated = true;
            break;
        }
        if first_idx.is_none() {
            first_idx = Some(idx);
        }
        last_idx = idx;
        total_chars += line.len() + 1;
        lines.push(line);
        prev_end = seg.e;
    }

    (
        lines.join("\n"),
        first_idx.unwrap_or(0),
        last_idx,
        truncated,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_cyrillic_bpe_token_merging() {
        let tokens = vec![
            RawToken { text: " Здра".into(), start: 0.10, end: 0.30 },
            RawToken { text: "вей".into(), start: 0.30, end: 0.55 },
            RawToken { text: ",".into(), start: 0.55, end: 0.60 },
            RawToken { text: " Бъл".into(), start: 0.70, end: 0.90 },
            RawToken { text: "гар".into(), start: 0.90, end: 1.10 },
            RawToken { text: "ия".into(), start: 1.10, end: 1.35 },
            RawToken { text: "!".into(), start: 1.35, end: 1.40 },
        ];
        let words = merge_whisper_tokens(&tokens, 0.0, 2.0);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].w, "Здравей,");
        assert_eq!(words[0].s, 0.1);
        assert_eq!(words[0].e, 0.6);
        assert_eq!(words[1].w, "България!");
        assert_eq!(words[1].s, 0.7);
        assert_eq!(words[1].e, 1.4);
    }

    #[test]
    fn test_filters_bulgarian_hallucinations() {
        let raw = json!({
            "transcription": [
                {
                    "offsets": { "from": 0, "to": 1500 },
                    "text": " Благодаря за гледането!",
                    "tokens": [
                        { "text": " Благодаря", "offsets": { "from": 0, "to": 600 } },
                        { "text": " за", "offsets": { "from": 600, "to": 800 } },
                        { "text": " гледането!", "offsets": { "from": 800, "to": 1500 } }
                    ]
                },
                {
                    "offsets": { "from": 2000, "to": 4500 },
                    "text": " Това е най-важният урок.",
                    "tokens": [
                        { "text": "[_BEG_]", "offsets": { "from": 2000, "to": 2000 } },
                        { "text": " Това", "offsets": { "from": 2000, "to": 2400 } },
                        { "text": " е", "offsets": { "from": 2400, "to": 2600 } },
                        { "text": " най", "offsets": { "from": 2600, "to": 2900 } },
                        { "text": "-важ", "offsets": { "from": 2900, "to": 3300 } },
                        { "text": "ният", "offsets": { "from": 3300, "to": 3700 } },
                        { "text": " урок", "offsets": { "from": 3700, "to": 4300 } },
                        { "text": ".", "offsets": { "from": 4300, "to": 4500 } }
                    ]
                }
            ]
        });
        let segs = parse_whisper_json(&raw);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "Това е най-важният урок.");
        assert_eq!(segs[0].words.len(), 4);
        assert_eq!(segs[0].words[2].w, "най-важният");
    }
}
