use crate::media::resolve_bin;
use crate::store::{base_dir, ensure_dirs, exports_dir, sanitize_filename, unique_path};
use anyhow::{Context, Result};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path as AxumPath, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub fn tmp_export_dir() -> PathBuf {
    base_dir().join("tmp")
}

pub fn export_audio_path(export_id: &str) -> PathBuf {
    let safe: String = export_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    tmp_export_dir().join(format!("audio_{}.wav", safe))
}

/// Uploads the OfflineAudioContext-rendered 48 kHz WAV before frame streaming starts.
pub async fn upload_export_audio(
    AxumPath(export_id): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    if let Err(e) = std::fs::create_dir_all(tmp_export_dir()) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        );
    }
    let path = export_audio_path(&export_id);
    match tokio::fs::write(&path, &body).await {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "bytes": body.len() })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
pub struct ExportSrtRequest {
    pub title: String,
    pub srt: String,
}

/// Saves a proper UTF-8 `.srt` subtitle file directly into ~/Downloads/Clipmint/
pub async fn save_export_srt(Json(req): Json<ExportSrtRequest>) -> impl IntoResponse {
    if let Err(e) = ensure_dirs() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        );
    }
    let dir = exports_dir();
    let stem = sanitize_filename(&req.title);
    let path = unique_path(&dir, &stem, "srt");
    // Prepend UTF-8 BOM so DaVinci Resolve / Premiere / VLC always detect Cyrillic cleanly
    let content = if req.srt.starts_with('\u{feff}') {
        req.srt
    } else {
        format!("\u{feff}{}", req.srt)
    };
    match tokio::fs::write(&path, content.as_bytes()).await {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "path": path.to_string_lossy(),
                "name": path.file_name().unwrap_or_default().to_string_lossy(),
            })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct ExportStartMsg {
    export_id: String,
    title: String,
    #[serde(default = "default_fps")]
    fps: u32,
    #[serde(default)]
    has_audio: bool,
    #[serde(default = "default_true")]
    studio_sound: bool,
    #[serde(default = "default_bitrate")]
    bitrate_mbps: u32,
}

fn default_true() -> bool {
    true
}

fn default_fps() -> u32 {
    30
}
fn default_bitrate() -> u32 {
    10
}

#[allow(dead_code)]
#[derive(Debug, Serialize)]
pub struct ExportResult {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub frames: u64,
}

pub async fn export_stream_ws(ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.max_message_size(32 * 1024 * 1024)
        .on_upgrade(handle_export_socket)
}

async fn handle_export_socket(mut socket: WebSocket) {
    // 1. Wait for JSON start header
    let start_msg: ExportStartMsg = loop {
        match socket.next().await {
            Some(Ok(Message::Text(txt))) => match serde_json::from_str::<ExportStartMsg>(&txt) {
                Ok(m) => break m,
                Err(e) => {
                    let _ = socket
                        .send(Message::Text(
                            json!({"type":"error","message":format!("Invalid start payload: {}", e)}).to_string(),
                        ))
                        .await;
                    return;
                }
            },
            Some(Ok(Message::Ping(p))) => {
                let _ = socket.send(Message::Pong(p)).await;
            }
            _ => return,
        }
    };

    if let Err(e) = ensure_dirs() {
        let _ = socket
            .send(Message::Text(
                json!({"type":"error","message":e.to_string()}).to_string(),
            ))
            .await;
        return;
    }

    let dir = exports_dir();
    let stem = sanitize_filename(&start_msg.title);
    let out_path = unique_path(&dir, &stem, "mp4");
    let audio_path = export_audio_path(&start_msg.export_id);
    let use_audio = start_msg.has_audio && audio_path.exists();

    let mut child = match spawn_ffmpeg_encoder(
        start_msg.fps.clamp(15, 60),
        start_msg.bitrate_mbps.clamp(4, 30),
        if use_audio { Some(&audio_path) } else { None },
        start_msg.studio_sound,
        &out_path,
    ) {
        Ok(c) => c,
        Err(e) => {
            let _ = socket
                .send(Message::Text(
                    json!({"type":"error","message":e.to_string()}).to_string(),
                ))
                .await;
            return;
        }
    };

    let mut stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            let _ = socket
                .send(Message::Text(
                    json!({"type":"error","message":"Could not open ffmpeg stdin"}).to_string(),
                ))
                .await;
            return;
        }
    };

    // Signal ready to receive frames
    if socket
        .send(Message::Text(json!({"type":"ready"}).to_string()))
        .await
        .is_err()
    {
        let _ = child.kill().await;
        return;
    }

    let mut frames_written = 0u64;
    let mut aborted = false;

    while let Some(msg) = socket.next().await {
        match msg {
            Ok(Message::Binary(frame_bytes)) => {
                if let Err(e) = stdin.write_all(&frame_bytes).await {
                    let _ = socket
                        .send(Message::Text(
                            json!({"type":"error","message":format!("ffmpeg pipe write failed: {}", e)}).to_string(),
                        ))
                        .await;
                    aborted = true;
                    break;
                }
                frames_written += 1;
                if frames_written % 4 == 0 {
                    let _ = socket
                        .send(Message::Text(
                            json!({"type":"ack","frames":frames_written}).to_string(),
                        ))
                        .await;
                }
            }
            Ok(Message::Text(txt)) => {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                    match v["type"].as_str() {
                        Some("finish") => break,
                        Some("abort") => {
                            aborted = true;
                            break;
                        }
                        _ => {}
                    }
                }
            }
            Ok(Message::Close(_)) | Err(_) => {
                aborted = true;
                break;
            }
            _ => {}
        }
    }

    // Close stdin so ffmpeg flushes & finalizes the MP4 moov atom
    let _ = stdin.flush().await;
    drop(stdin);

    if aborted {
        let _ = child.kill().await;
        let _ = tokio::fs::remove_file(&out_path).await;
        if use_audio {
            let _ = tokio::fs::remove_file(&audio_path).await;
        }
        return;
    }

    let output = child.wait_with_output().await;
    if use_audio {
        let _ = tokio::fs::remove_file(&audio_path).await;
    }

    match output {
        Ok(o) if o.status.success() && out_path.exists() => {
            let size = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
            let name = out_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let _ = socket
                .send(Message::Text(
                    json!({
                        "type": "done",
                        "path": out_path.to_string_lossy(),
                        "name": name,
                        "size": size,
                        "frames": frames_written
                    })
                    .to_string(),
                ))
                .await;
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr)
                .lines()
                .rev()
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ");
            let _ = tokio::fs::remove_file(&out_path).await;
            let _ = socket
                .send(Message::Text(
                    json!({"type":"error","message":format!("ffmpeg export failed: {}", err)}).to_string(),
                ))
                .await;
        }
        Err(e) => {
            let _ = socket
                .send(Message::Text(
                    json!({"type":"error","message":e.to_string()}).to_string(),
                ))
                .await;
        }
    }
}

pub const STUDIO_SOUND_FILTER: &str =
    "highpass=f=80,afftdn=nf=-28,acompressor=threshold=-20dB:ratio=2.5:attack=8:release=180,loudnorm=I=-14:TP=-1.5:LRA=11";
pub const CINEMA_SOUND_FILTER: &str = "loudnorm=I=-14:TP=-1.5:LRA=13";

pub fn spawn_ffmpeg_encoder(
    fps: u32,
    bitrate_mbps: u32,
    audio_wav: Option<&PathBuf>,
    studio_sound: bool,
    out_path: &PathBuf,
) -> Result<tokio::process::Child> {
    let ffmpeg = resolve_bin("ffmpeg");
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "-framerate",
        &fps.to_string(),
        "-i",
        "pipe:0",
    ]);
    if let Some(wav) = audio_wav {
        cmd.arg("-i").arg(wav);
    }
    // Convert JPEG full-range (yuvj420p) cleanly to BT.709 TV-range yuv420p for accurate QuickTime/iOS colors
    cmd.args([
        "-vf",
        "scale=in_range=full:out_range=tv,format=yuv420p",
        "-c:v",
        "h264_videotoolbox",
        "-b:v",
        &format!("{}M", bitrate_mbps),
        "-profile:v",
        "high",
        "-color_range",
        "tv",
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
    ]);
    if audio_wav.is_some() {
        if studio_sound {
            cmd.args(["-af", STUDIO_SOUND_FILTER]);
        }
        cmd.args(["-c:a", "aac_at", "-b:a", "192k", "-ar", "48000", "-shortest"]);
    } else {
        cmd.arg("-an");
    }
    cmd.args(["-movflags", "+faststart"])
        .arg(out_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    cmd.spawn().context("Failed to spawn ffmpeg encoder")
}

/// Helper used in automated verification tests to encode synthetic JPEG frames + WAV directly.
#[cfg(test)]
pub async fn encode_frames_to_mp4(
    frames: &[Vec<u8>],
    fps: u32,
    audio_wav: Option<&PathBuf>,
    out_path: &PathBuf,
) -> Result<()> {
    let mut child = spawn_ffmpeg_encoder(fps, 8, audio_wav, true, out_path)?;
    let mut stdin = child.stdin.take().context("missing stdin")?;
    for f in frames {
        stdin.write_all(f).await?;
    }
    stdin.flush().await?;
    drop(stdin);
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        anyhow::bail!(
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::probe_video;

    #[tokio::test]
    async fn test_videotoolbox_bt709_mp4_export() {
        let tmp = std::env::temp_dir().join(format!("cm_exp_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let jpg_path = tmp.join("frame.jpg");
        let wav_path = tmp.join("tone.wav");
        let mp4_path = tmp.join("out.mp4");

        let ffmpeg = resolve_bin("ffmpeg");
        // Generate 1 vertical 1080x1920 JPEG frame + 1s 48kHz stereo WAV tone
        let s1 = Command::new(&ffmpeg)
            .args([
                "-y", "-f", "lavfi", "-i", "color=c=0x12b76a:s=1080x1920:d=0.04",
                "-frames:v", "1", "-q:v", "3",
            ])
            .arg(&jpg_path)
            .status()
            .await
            .unwrap();
        assert!(s1.success());

        let s2 = Command::new(&ffmpeg)
            .args([
                "-y", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
                "-ac", "2", "-c:a", "pcm_s16le",
            ])
            .arg(&wav_path)
            .status()
            .await
            .unwrap();
        assert!(s2.success());

        let frame = std::fs::read(&jpg_path).unwrap();
        let frames: Vec<Vec<u8>> = (0..30).map(|_| frame.clone()).collect();
        encode_frames_to_mp4(&frames, 30, Some(&wav_path), &mp4_path)
            .await
            .unwrap();

        let info = probe_video(&mp4_path).await.unwrap();
        assert_eq!(info.vcodec, "h264");
        assert_eq!(info.acodec, "aac");
        assert_eq!(info.width, 1080);
        assert_eq!(info.height, 1920);
        assert!(info.duration >= 0.9 && info.duration <= 1.2);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
