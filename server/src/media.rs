use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub vcodec: String,
    pub acodec: String,
    pub format_name: String,
}

/// Resolves a CLI binary checking standard macOS Homebrew paths first so non-login shells work reliably.
pub fn resolve_bin(name: &str) -> PathBuf {
    let candidates = [
        PathBuf::from("/opt/homebrew/bin").join(name),
        PathBuf::from("/usr/local/bin").join(name),
        PathBuf::from("/usr/bin").join(name),
    ];
    for c in candidates {
        if c.exists() {
            return c;
        }
    }
    PathBuf::from(name)
}

pub async fn probe_video(path: &Path) -> Result<ProbeInfo> {
    let ffprobe = resolve_bin("ffprobe");
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .await
        .context("Failed to run ffprobe")?;

    if !out.status.success() {
        bail!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let duration = v["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let format_name = v["format"]["format_name"]
        .as_str()
        .unwrap_or("")
        .to_string();

    let mut width = 1280u32;
    let mut height = 720u32;
    let mut vcodec = String::new();
    let mut acodec = String::new();

    if let Some(streams) = v["streams"].as_array() {
        for s in streams {
            match s["codec_type"].as_str() {
                Some("video") if vcodec.is_empty() => {
                    vcodec = s["codec_name"].as_str().unwrap_or("").to_string();
                    width = s["width"].as_u64().unwrap_or(1280) as u32;
                    height = s["height"].as_u64().unwrap_or(720) as u32;
                }
                Some("audio") if acodec.is_empty() => {
                    acodec = s["codec_name"].as_str().unwrap_or("").to_string();
                }
                _ => {}
            }
        }
    }

    Ok(ProbeInfo {
        duration,
        width,
        height,
        vcodec,
        acodec,
        format_name,
    })
}

/// Downloads a URL via yt-dlp into `project_dir` as a Zen-Browser-friendly H.264 + AAC MP4.
pub async fn download_url(url: &str, quality: &str, project_dir: &Path) -> Result<(PathBuf, String)> {
    let ytdlp = resolve_bin("yt-dlp");
    let ffmpeg = resolve_bin("ffmpeg");
    let node_bin = resolve_bin("node");
    let deno_bin = resolve_bin("deno");

    // Modern yt-dlp requires an explicit JS runtime for YouTube signature solving
    let js_runtime_arg: Option<String> = if deno_bin.exists() {
        Some(format!("deno:{}", deno_bin.to_string_lossy()))
    } else if node_bin.exists() {
        Some(format!("node:{}", node_bin.to_string_lossy()))
    } else {
        None
    };

    // Fetch video title first (best effort)
    let mut title_cmd = Command::new(&ytdlp);
    title_cmd.args(["--no-playlist", "--no-update", "--print", "title"]);
    if let Some(ref rt) = js_runtime_arg {
        title_cmd.args(["--js-runtimes", rt, "--remote-components", "ejs:github"]);
    }
    let title_out = title_cmd.arg(url).output().await;
    let title = title_out
        .ok()
        .and_then(|o| {
            if o.status.success() {
                let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !s.is_empty() { Some(s) } else { None }
            } else {
                None
            }
        })
        .unwrap_or_else(|| "Downloaded Video".to_string());

    let format_spec = match quality {
        "720" => "bv*[height<=720][vcodec^=avc1]+ba[acodec^=mp4a]/bv*[height<=720]+ba/b[height<=720]/bv*+ba/b",
        "best" => "bv*[vcodec^=avc1]+ba[acodec^=mp4a]/bv*+ba/b",
        _ => "bv*[height<=1080][vcodec^=avc1]+ba[acodec^=mp4a]/bv*[height<=1080]+ba/b[height<=1080]/bv*+ba/b",
    };

    let out_tpl = project_dir.join("source.%(ext)s");
    let mut dl_cmd = Command::new(&ytdlp);
    dl_cmd.args([
        "--no-playlist",
        "--no-update",
        "--ffmpeg-location",
        ffmpeg.to_str().unwrap_or("ffmpeg"),
    ]);
    if let Some(ref rt) = js_runtime_arg {
        dl_cmd.args(["--js-runtimes", rt, "--remote-components", "ejs:github"]);
    }
    let status = dl_cmd
        .args([
            "-f",
            format_spec,
            "--merge-output-format",
            "mp4",
            "-o",
            out_tpl.to_str().ok_or_else(|| anyhow!("Invalid path"))?,
            url,
        ])
        .output()
        .await
        .context("Failed to execute yt-dlp")?;

    if !status.status.success() {
        bail!(
            "yt-dlp download failed: {}",
            String::from_utf8_lossy(&status.stderr)
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }

    let mp4 = project_dir.join("source.mp4");
    if mp4.exists() {
        return Ok((mp4, title));
    }

    // Find whatever file yt-dlp produced
    for entry in std::fs::read_dir(project_dir)? {
        let p = entry?.path();
        if p.file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with("source."))
            .unwrap_or(false)
        {
            return Ok((p, title));
        }
    }

    bail!("yt-dlp finished but no output video was found");
}

/// Ensures the video is a Zen-Browser-friendly H.264/AAC MP4 with `+faststart` moov atom.
/// - If already H.264 + AAC MP4, returns the original path directly (zero copy!).
/// - If H.264 + AAC inside MKV/MOV, does an instant stream-copy remux.
/// - If VP9/AV1/HEVC/Opus, transcodes fast with Apple Silicon `h264_videotoolbox` + `aac_at`.
pub async fn ensure_browser_playable(src: &Path, project_dir: &Path) -> Result<(PathBuf, ProbeInfo)> {
    let info = probe_video(src).await?;
    let is_mp4 = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("mp4"))
        .unwrap_or(false);
    let good_v = info.vcodec == "h264";
    let good_a = info.acodec.is_empty() || info.acodec == "aac" || info.acodec == "mp3";

    if is_mp4 && good_v && good_a {
        return Ok((src.to_path_buf(), info));
    }

    let ffmpeg = resolve_bin("ffmpeg");
    let dest = project_dir.join("video_ready.mp4");

    if good_v && good_a {
        // Instant remux (< 1s)
        let out = Command::new(&ffmpeg)
            .args(["-y", "-i"])
            .arg(src)
            .args(["-c", "copy", "-movflags", "+faststart"])
            .arg(&dest)
            .output()
            .await?;
        if out.status.success() && dest.exists() {
            let new_info = probe_video(&dest).await?;
            return Ok((dest, new_info));
        }
    }

    // Hardware-accelerated Apple Silicon transcode to H.264 + AAC MP4
    let mut cmd = Command::new(&ffmpeg);
    cmd.args(["-y", "-i"]).arg(src);
    if good_v {
        cmd.args(["-c:v", "copy"]);
    } else {
        cmd.args([
            "-c:v",
            "h264_videotoolbox",
            "-b:v",
            "8M",
            "-pix_fmt",
            "yuv420p",
        ]);
    }
    if good_a {
        cmd.args(["-c:a", "copy"]);
    } else {
        cmd.args(["-c:a", "aac_at", "-b:a", "192k", "-ar", "48000"]);
    }
    cmd.args(["-movflags", "+faststart"]).arg(&dest);

    let out = cmd.output().await.context("Failed to run ffmpeg transcode")?;
    if !out.status.success() {
        bail!(
            "ffmpeg remux/transcode failed: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .rev()
                .take(4)
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }

    let new_info = probe_video(&dest).await?;
    Ok((dest, new_info))
}

/// Extracts 16 kHz mono 16-bit PCM WAV for whisper.cpp and RMS energy analysis.
pub async fn extract_whisper_wav(video: &Path, wav_out: &Path) -> Result<()> {
    let ffmpeg = resolve_bin("ffmpeg");
    let out = Command::new(ffmpeg)
        .args(["-y", "-i"])
        .arg(video)
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(wav_out)
        .output()
        .await
        .context("Failed to run ffmpeg for audio extraction")?;

    if !out.status.success() {
        bail!(
            "ffmpeg audio extraction failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

/// Extracts a 48 kHz stereo WAV slice for OfflineAudioContext export in Zen Browser (zero OOM on long videos).
pub async fn extract_audio_slice(
    video: &Path,
    start: f64,
    end: f64,
    wav_out: &Path,
) -> Result<()> {
    let ffmpeg = resolve_bin("ffmpeg");
    let dur = (end - start).max(0.1);
    let out = Command::new(ffmpeg)
        .args([
            "-y",
            "-ss",
            &format!("{:.3}", start.max(0.0)),
            "-t",
            &format!("{:.3}", dur),
            "-i",
        ])
        .arg(video)
        .args([
            "-vn",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(wav_out)
        .output()
        .await
        .context("Failed to extract audio slice")?;

    if !out.status.success() {
        bail!(
            "ffmpeg audio slice failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

/// Extracts an MP3 audio snippet and/or representative JPG frames for AI multimodal inspection.
pub async fn extract_snippet(
    video: &Path,
    start: f64,
    end: f64,
    out_dir: &Path,
    include_frames: bool,
) -> Result<(PathBuf, Vec<PathBuf>)> {
    std::fs::create_dir_all(out_dir)?;
    let ffmpeg = resolve_bin("ffmpeg");
    let dur = (end - start).clamp(0.5, 180.0);
    let tag = format!("{:.0}_{:.0}", start.max(0.0), (start + dur));
    let mp3 = out_dir.join(format!("snippet_{}.mp3", tag));

    let out = Command::new(&ffmpeg)
        .args([
            "-y",
            "-ss",
            &format!("{:.3}", start.max(0.0)),
            "-t",
            &format!("{:.3}", dur),
            "-i",
        ])
        .arg(video)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-b:a", "48k"])
        .arg(&mp3)
        .output()
        .await?;

    if !out.status.success() {
        bail!("Snippet audio extraction failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    let mut frames = Vec::new();
    if include_frames {
        let count = 3usize;
        for i in 0..count {
            let ts = start + dur * ((i as f64 + 0.5) / count as f64);
            let jpg = out_dir.join(format!("frame_{}_{}.jpg", tag, i + 1));
            let fo = Command::new(&ffmpeg)
                .args([
                    "-y",
                    "-ss",
                    &format!("{:.3}", ts.max(0.0)),
                    "-i",
                ])
                .arg(video)
                .args(["-frames:v", "1", "-vf", "scale=640:-2", "-q:v", "4"])
                .arg(&jpg)
                .output()
                .await;
            if let Ok(r) = fo {
                if r.status.success() && jpg.exists() {
                    frames.push(jpg);
                }
            }
        }
    }

    Ok((mp3, frames))
}

/// Detects hard visual scene cuts (seconds) using ffmpeg's `scdet` filter so face reframing snaps cleanly on cuts.
pub async fn detect_scene_cuts(video: &Path, threshold: f64) -> Result<Vec<f64>> {
    let ffmpeg = resolve_bin("ffmpeg");
    // Downscale to 320px wide before scdet so a 15-minute 1080p video scans in ~1-2 seconds!
    let vf = format!("scale=320:-2,scdet=t={:.1}", threshold);
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(video)
        .args(["-vf", &vf, "-an", "-f", "null", "-"])
        .output()
        .await
        .context("Failed to run ffmpeg scdet")?;

    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut cuts = Vec::new();
    for line in stderr.lines() {
        if let Some(pos) = line.find("lavfi.scd.time:") {
            let rest = &line[pos + "lavfi.scd.time:".len()..];
            let num_str = rest.split_whitespace().next().unwrap_or("");
            if let Ok(t) = num_str.parse::<f64>() {
                if t > 0.25 && cuts.last().map(|&prev| t - prev > 0.35).unwrap_or(true) {
                    cuts.push((t * 1000.0).round() / 1000.0);
                }
            }
        }
    }
    Ok(cuts)
}

/// Reads a 16 kHz mono 16-bit PCM WAV file and computes:
/// 1) 50 ms silence intervals `[[start_s, end_s], ...]` (for Clipmint jump-cut pause removal)
/// 2) 1-second normalized RMS loudness curve `Vec<f32>` (0.0..1.0) for `[PEAK]` vocal energy cues.
pub fn analyze_pcm_wav(wav_path: &Path) -> Result<(Vec<[f64; 2]>, Vec<f32>)> {
    let bytes = std::fs::read(wav_path).context("Failed to read WAV file")?;
    if bytes.len() < 44 {
        return Ok((Vec::new(), Vec::new()));
    }

    // Locate the "data" chunk cleanly (ffmpeg can emit LIST/INFO chunks before "data")
    let mut offset = 12usize;
    let mut data_slice: &[u8] = &bytes[44..];
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        offset += 8;
        if id == b"data" {
            let end = (offset + size).min(bytes.len());
            data_slice = &bytes[offset..end];
            break;
        }
        offset = offset.saturating_add(size + (size % 2));
    }

    let sample_count = data_slice.len() / 2;
    let mut samples = Vec::with_capacity(sample_count);
    for chunk in data_slice.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0;
        samples.push(s);
    }

    Ok(analyze_samples_16k(&samples))
}

pub fn analyze_samples_16k(samples: &[f32]) -> (Vec<[f64; 2]>, Vec<f32>) {
    // 50 ms frames at 16 kHz = 800 samples (matches Clipmint's findSilences)
    const FRAME: usize = 800;
    let n_frames = samples.len() / FRAME;
    if n_frames == 0 {
        return (Vec::new(), Vec::new());
    }

    let mut rms = Vec::with_capacity(n_frames);
    for i in 0..n_frames {
        let base = i * FRAME;
        let mut q = 0.0f32;
        for j in (0..FRAME).step_by(2) {
            let v = samples[base + j];
            q += v * v;
        }
        rms.push((q / (FRAME as f32 / 2.0)).sqrt());
    }

    let mut sorted = rms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p80 = sorted[(n_frames * 80) / 100];
    let p98 = sorted[((n_frames * 98) / 100).min(n_frames - 1)].max(0.01);
    let sil_thr = (p80 * 0.12).max(0.004);

    let mut silences = Vec::new();
    let mut st: Option<usize> = None;
    for i in 0..=n_frames {
        let quiet = i < n_frames && rms[i] < sil_thr;
        if quiet && st.is_none() {
            st = Some(i);
        } else if !quiet {
            if let Some(s0) = st.take() {
                if i - s0 >= 8 {
                    // >= 0.4s silence
                    silences.push([(s0 as f64) * 0.05, (i as f64) * 0.05]);
                }
            }
        }
    }

    // 1-second RMS energy curve (20 frames per second), normalized 0.0..1.0
    let secs = (n_frames + 19) / 20;
    let mut energy = Vec::with_capacity(secs);
    for s in 0..secs {
        let a = s * 20;
        let b = (a + 20).min(n_frames);
        let max_v = rms[a..b].iter().copied().fold(0.0f32, f32::max);
        energy.push((max_v / p98).clamp(0.0, 1.0));
    }

    (silences, energy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_analyze_samples_detects_silence_and_energy_peak() {
        // 4 seconds at 16 kHz: 0-1s loud, 1-2s silent, 2-3s normal, 3-4s very loud peak
        let mut samples = vec![0.0f32; 16000 * 4];
        for i in 0..16000 {
            samples[i] = ((i as f32) * 0.1).sin() * 0.25;
        }
        // 1..2s stays 0.0 (silence)
        for i in (16000 * 2)..(16000 * 3) {
            samples[i] = ((i as f32) * 0.1).sin() * 0.20;
        }
        for i in (16000 * 3)..(16000 * 4) {
            samples[i] = ((i as f32) * 0.1).sin() * 0.85;
        }

        let (silences, energy) = analyze_samples_16k(&samples);
        assert_eq!(energy.len(), 4);
        assert!(silences.iter().any(|[a, b]| *a >= 0.9 && *b <= 2.1 && (b - a) >= 0.8));
        assert!(energy[3] > 0.9);
        assert!(energy[1] < 0.05);
    }
}
