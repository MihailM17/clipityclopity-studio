use anyhow::{anyhow, Result};
use reqwest::Client;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub const DEFAULT_PORT: u16 = 4317;

pub async fn ensure_daemon_running(port: u16, web_root: &PathBuf) -> Result<()> {
    let client = Client::new();
    let health_url = format!("http://127.0.0.1:{}/api/health", port);
    if client
        .get(&health_url)
        .timeout(std::time::Duration::from_millis(800))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
    {
        return Ok(());
    }

    // Spawn detached `clipmint-studio serve` so Studio tabs stay alive across Antigravity sessions
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("serve")
        .arg("--port")
        .arg(port.to_string())
        .arg("--web-root")
        .arg(web_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                // Create a new session so daemon survives parent stdio MCP shutdown
                libc_setsid();
                Ok(())
            });
        }
    }

    let _child = cmd.spawn()?;

    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(125)).await;
        if client
            .get(&health_url)
            .timeout(std::time::Duration::from_millis(500))
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false)
        {
            return Ok(());
        }
    }
    Err(anyhow!("Timed out waiting for clipmint-studio daemon on port {}", port))
}

#[cfg(unix)]
fn libc_setsid() {
    extern "C" {
        fn setsid() -> i32;
    }
    unsafe {
        setsid();
    }
}

pub fn tools_list_json() -> Value {
    json!({
        "tools": [
            {
                "name": "ingest_video",
                "description": "Download a YouTube/Twitch URL (via yt-dlp) or ingest a local video file, auto-remuxing into a Zen-Browser-friendly H.264/AAC MP4. Waits up to 25s; for very large downloads returns a running job_id to poll via job_status.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "source": { "type": "string", "description": "YouTube/Twitch URL or absolute local file path" },
                        "quality": { "type": "string", "enum": ["720", "1080", "best"], "default": "1080" }
                    },
                    "required": ["source"]
                }
            },
            {
                "name": "transcribe_video",
                "description": "Transcribe a project's video locally on Apple Silicon Metal GPU using whisper-cpp + Silero VAD with real DTW word-level timestamps, Cyrillic BPE merging, automatic speaker-turn labels, silence detection, and audio hype_peaks. Defaults to auto language detection (Bulgarian, English, etc.).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "language": { "type": "string", "default": "auto", "description": "'auto' (recommended), 'bg', 'en', etc." },
                        "model": { "type": "string", "description": "Optional model: 'turbo' (default) or 'studio' (large-v3)" },
                        "vocabulary_hint": { "type": "string", "description": "Optional speaker names, brands, or terms to improve accuracy" }
                    },
                    "required": ["project_id"]
                }
            },
            {
                "name": "job_status",
                "description": "Check the progress or final result of an async ingest_video or transcribe_video job.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "job_id": { "type": "string" }
                    },
                    "required": ["job_id"]
                }
            },
            {
                "name": "get_transcript",
                "description": "Read or search a project's timestamped transcript with [PEAK] and [PAUSE] cues (paginated for 2-4 hour podcasts).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "start_sec": { "type": "number" },
                        "end_sec": { "type": "number" },
                        "search": { "type": "string" },
                        "only_peaks": { "type": "boolean", "default": false }
                    },
                    "required": ["project_id"]
                }
            },
            {
                "name": "extract_snippet",
                "description": "Extract a short MP3 audio clip and 3 representative JPG frames from a time range so you can inspect vocal tone, laughter, or visual framing with read_file.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "start_sec": { "type": "number" },
                        "end_sec": { "type": "number" },
                        "include_frames": { "type": "boolean", "default": true }
                    },
                    "required": ["project_id", "start_sec", "end_sec"]
                }
            },
            {
                "name": "extract_storyboard",
                "description": "Generate 4x4 visual contact-sheet storyboard JPGs across the whole video or a time range so you can literally SEE scenes, gaming HUDs/webcams, reactions, and zero-dialogue moments via read_file.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "start_sec": { "type": "number" },
                        "end_sec": { "type": "number" },
                        "max_frames": { "type": "integer", "default": 32 }
                    },
                    "required": ["project_id"]
                }
            },
            {
                "name": "save_content_map",
                "description": "Save your structured editorial understanding of the whole video (summary, genre, audience appeal, chapters, story arcs) into the project so follow-up clip requests have deep context with low token cost.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "content_map": {
                            "type": "object",
                            "description": "{ summary, genre, audience_appeal, chapters: [{ start, end, title, topic, energy, notes }] }"
                        }
                    },
                    "required": ["project_id", "content_map"]
                }
            },
            {
                "name": "get_content_map",
                "description": "Read a project's saved Content Map, detected speakers, audio hype_peaks, and scene cut count.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" }
                    },
                    "required": ["project_id"]
                }
            },
            {
                "name": "update_transcript",
                "description": "Apply proofreading text fixes and/or speaker labels to transcript segments by segment_index while preserving exact word-level timestamps.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "edits": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "segment_index": { "type": "integer" },
                                    "text": { "type": "string" },
                                    "speaker": { "type": "string" }
                                },
                                "required": ["segment_index"]
                            }
                        }
                    },
                    "required": ["project_id", "edits"]
                }
            },
            {
                "name": "set_clips",
                "description": "Save AI-selected clips into the project and push a live update to Clipmint Studio in Zen Browser.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "clips": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "start": { "type": "number" },
                                    "end": { "type": "number" },
                                    "title": { "type": "string" },
                                    "hookText": { "type": "string" },
                                    "score": { "type": "integer" },
                                    "sub": {
                                        "type": "object",
                                        "properties": {
                                            "Hook": { "type": "number" },
                                            "Flow": { "type": "number" },
                                            "Value": { "type": "number" },
                                            "Trend": { "type": "number" }
                                        }
                                    },
                                    "why": { "type": "string" },
                                    "caption": { "type": "string" },
                                    "tags": { "type": "array", "items": { "type": "string" } },
                                    "kw": { "type": "array", "items": { "type": "string" }, "description": "Exact words copied from the clip transcript to color-highlight" },
                                    "emo": {
                                        "type": "array",
                                        "items": {
                                            "type": "object",
                                            "properties": {
                                                "word": { "type": "string" },
                                                "emoji": { "type": "string" }
                                            }
                                        }
                                    },
                                    "ai": { "type": "object" },
                                    "segs": {
                                        "type": "array",
                                        "description": "Optional context-aware multi-cut kept pieces [{a, b, speed?, vol?}] to splice out boring middles, pauses, hair-fixing, or tangents while keeping hook + payoff tight!",
                                        "items": {
                                            "type": "object",
                                            "properties": {
                                                "a": { "type": "number" },
                                                "b": { "type": "number" },
                                                "speed": { "type": "number", "default": 1.0 },
                                                "vol": { "type": "number", "default": 100 }
                                            },
                                            "required": ["a", "b"]
                                        }
                                    },
                                    "o": { "type": "object", "description": "Optional style overrides such as { tpl: 'hustle'|'bounce'|'highlight'|'neon'|'deepdive'|'karaoke'|'cinema'|'marker'|'clean' }" }
                                },
                                "required": ["start", "end", "title"]
                            }
                        }
                    },
                    "required": ["project_id", "clips"]
                }
            },
            {
                "name": "update_clip",
                "description": "Patch a single clip (e.g., trim start/end, rewrite Bulgarian hook/title, change caption template/colors) and live-update Zen Browser.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "clip_id": { "type": "string" },
                        "patch": { "type": "object" }
                    },
                    "required": ["project_id", "clip_id", "patch"]
                }
            },
            {
                "name": "open_studio",
                "description": "Open Clipmint BG Studio in the user's default browser (Zen Browser) loaded with the specified project.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" }
                    }
                }
            },
            {
                "name": "export_clip",
                "description": "Fast direct hardware export (no browser needed!): renders a single clip to 1080p H.264 BT.709 MP4 + UTF-8 SRT directly in ~/Downloads/Clipmint/ with multi-cut segs, natural dead-air tightening, gaming/split/fill/fit layouts, 6 Cyrillic caption styles, voice/cinema audio modes, and optional ClipityClopity watermark.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "clip_id": { "type": "string", "description": "Clip id such as 'c0', 'c1', etc." },
                        "aspect": { "type": "string", "enum": ["9:16", "1:1", "16:9"], "default": "9:16" },
                        "layout": { "type": "string", "enum": ["auto", "fill", "gaming", "split", "fit"], "default": "auto" },
                        "caption_style": { "type": "string", "enum": ["hustle", "bounce", "highlight", "clean", "cinema", "karaoke"] },
                        "audio_mode": { "type": "string", "enum": ["voice", "cinema", "raw"], "default": "voice" },
                        "tighten_pauses": { "type": "boolean", "default": true },
                        "burn_captions": { "type": "boolean", "default": true },
                        "burn_hook": { "type": "boolean", "default": true },
                        "write_srt": { "type": "boolean", "default": true },
                        "watermark": { "type": "boolean", "default": false },
                        "cam_box": { "type": "object", "description": "Optional gaming webcam crop {x, y, w, h, split?}" }
                    },
                    "required": ["project_id", "clip_id"]
                }
            },
            {
                "name": "export_all",
                "description": "Fast direct hardware export of ALL clips in a project straight to ~/Downloads/Clipmint/ (MP4 + UTF-8 SRT, no browser needed).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string" },
                        "aspect": { "type": "string", "enum": ["9:16", "1:1", "16:9"], "default": "9:16" },
                        "layout": { "type": "string", "enum": ["auto", "fill", "gaming", "split", "fit"], "default": "auto" },
                        "caption_style": { "type": "string", "enum": ["hustle", "bounce", "highlight", "clean", "cinema", "karaoke"] },
                        "audio_mode": { "type": "string", "enum": ["voice", "cinema", "raw"], "default": "voice" },
                        "tighten_pauses": { "type": "boolean", "default": true },
                        "burn_captions": { "type": "boolean", "default": true },
                        "burn_hook": { "type": "boolean", "default": true },
                        "write_srt": { "type": "boolean", "default": true },
                        "watermark": { "type": "boolean", "default": false }
                    },
                    "required": ["project_id"]
                }
            },
            {
                "name": "list_projects",
                "description": "List all saved Clipmint BG Studio video projects on disk.",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            }
        ]
    })
}

async fn dispatch_tool(
    client: &Client,
    port: u16,
    name: &str,
    args: Value,
) -> Result<Value> {
    let base = format!("http://127.0.0.1:{}", port);
    match name {
        "ingest_video" => {
            let res: Value = client
                .post(format!("{}/api/ingest", base))
                .json(&json!({
                    "source": args["source"],
                    "quality": args["quality"].as_str().unwrap_or("1080"),
                    "wait_secs": 25
                }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "transcribe_video" => {
            let res: Value = client
                .post(format!("{}/api/transcribe", base))
                .json(&json!({
                    "project_id": args["project_id"],
                    "language": args["language"].as_str().unwrap_or("auto"),
                    "model": args["model"],
                    "vocabulary_hint": args["vocabulary_hint"],
                    "wait_secs": 25
                }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "job_status" => {
            let id = args["job_id"].as_str().unwrap_or("");
            let res: Value = client
                .get(format!("{}/api/jobs/{}", base, id))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "get_transcript" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let mut params: Vec<(&str, String)> = Vec::new();
            if let Some(v) = args["start_sec"].as_f64() {
                params.push(("start_sec", v.to_string()));
            }
            if let Some(v) = args["end_sec"].as_f64() {
                params.push(("end_sec", v.to_string()));
            }
            if let Some(v) = args["search"].as_str() {
                params.push(("search", v.to_string()));
            }
            if let Some(v) = args["only_peaks"].as_bool() {
                params.push(("only_peaks", v.to_string()));
            }
            let res: Value = client
                .get(format!("{}/api/projects/{}/transcript", base, pid))
                .query(&params)
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "extract_snippet" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .post(format!("{}/api/projects/{}/snippet", base, pid))
                .json(&json!({
                    "start_sec": args["start_sec"],
                    "end_sec": args["end_sec"],
                    "include_frames": args["include_frames"].as_bool().unwrap_or(true)
                }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "extract_storyboard" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .post(format!("{}/api/projects/{}/storyboard", base, pid))
                .json(&json!({
                    "start_sec": args["start_sec"],
                    "end_sec": args["end_sec"],
                    "max_frames": args["max_frames"]
                }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "save_content_map" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .post(format!("{}/api/projects/{}/content-map", base, pid))
                .json(&json!({ "content_map": args["content_map"] }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "get_content_map" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .get(format!("{}/api/projects/{}/content-map", base, pid))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "update_transcript" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .post(format!("{}/api/projects/{}/transcript-edits", base, pid))
                .json(&json!({ "edits": args["edits"] }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "set_clips" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .post(format!("{}/api/projects/{}/clips", base, pid))
                .json(&json!({ "clips": args["clips"] }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "update_clip" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let cid = args["clip_id"].as_str().unwrap_or("");
            let res: Value = client
                .patch(format!("{}/api/projects/{}/clips/{}", base, pid, cid))
                .json(&args["patch"])
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "open_studio" => {
            let res: Value = client
                .post(format!("{}/api/open", base))
                .json(&json!({
                    "project_id": args["project_id"],
                    "port": port
                }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "export_clip" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .post(format!("{}/api/projects/{}/quick-export", base, pid))
                .json(&json!({
                    "clip_id": args["clip_id"],
                    "aspect": args["aspect"].as_str().unwrap_or("9:16"),
                    "layout": args["layout"].as_str().unwrap_or("auto"),
                    "caption_style": args["caption_style"],
                    "audio_mode": args["audio_mode"],
                    "tighten_pauses": args["tighten_pauses"].as_bool().unwrap_or(true),
                    "burn_captions": args["burn_captions"].as_bool().unwrap_or(true),
                    "burn_hook": args["burn_hook"].as_bool().unwrap_or(true),
                    "write_srt": args["write_srt"].as_bool().unwrap_or(true),
                    "watermark": args["watermark"].as_bool().unwrap_or(false),
                    "cam_box": args["cam_box"],
                }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "export_all" => {
            let pid = args["project_id"].as_str().unwrap_or("");
            let res: Value = client
                .post(format!("{}/api/projects/{}/quick-export", base, pid))
                .timeout(std::time::Duration::from_secs(300))
                .json(&json!({
                    "clip_id": Value::Null,
                    "aspect": args["aspect"].as_str().unwrap_or("9:16"),
                    "layout": args["layout"].as_str().unwrap_or("auto"),
                    "caption_style": args["caption_style"],
                    "audio_mode": args["audio_mode"],
                    "tighten_pauses": args["tighten_pauses"].as_bool().unwrap_or(true),
                    "burn_captions": args["burn_captions"].as_bool().unwrap_or(true),
                    "burn_hook": args["burn_hook"].as_bool().unwrap_or(true),
                    "write_srt": args["write_srt"].as_bool().unwrap_or(true),
                    "watermark": args["watermark"].as_bool().unwrap_or(false),
                }))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        "list_projects" => {
            let res: Value = client
                .get(format!("{}/api/projects", base))
                .send()
                .await?
                .json()
                .await?;
            Ok(res)
        }
        other => Err(anyhow!("Unknown tool: {}", other)),
    }
}

pub async fn run_mcp_stdio(port: u16, web_root: PathBuf) -> Result<()> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(70))
        .build()?;

    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                stdout.write_all(format!("{}\n", err).as_bytes()).await?;
                stdout.flush().await?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req["method"].as_str().unwrap_or("");

        // JSON-RPC notifications have no id and expect no response
        if id.is_none() {
            continue;
        }
        let id = id.unwrap();

        let response = match method {
            "initialize" => {
                let proto = req["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or("2024-11-05");
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": proto,
                        "capabilities": { "tools": {} },
                        "serverInfo": {
                            "name": "clipmint-studio",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({ "jsonrpc": "2.0", "id": id, "result": tools_list_json() }),
            "tools/call" => {
                let tool_name = req["params"]["name"].as_str().unwrap_or("");
                let tool_args = req["params"]["arguments"].clone();
                if let Err(e) = ensure_daemon_running(port, &web_root).await {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": format!("Failed to start Clipmint Studio daemon: {}", e) }]
                        }
                    })
                } else {
                    match dispatch_tool(&client, port, tool_name, tool_args).await {
                        Ok(val) => {
                            let is_err = val["ok"].as_bool() == Some(false)
                                || val["job"]["status"].as_str() == Some("error");
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "isError": is_err,
                                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val).unwrap_or_default() }]
                                }
                            })
                        }
                        Err(e) => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "isError": true,
                                "content": [{ "type": "text", "text": format!("Tool error: {}", e) }]
                            }
                        }),
                    }
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {}", method) }
            }),
        };

        stdout
            .write_all(format!("{}\n", response).as_bytes())
            .await?;
        stdout.flush().await?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tools_list_contains_all_expected_tools() {
        let list = tools_list_json();
        let names: Vec<&str> = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "ingest_video",
            "transcribe_video",
            "job_status",
            "get_transcript",
            "extract_snippet",
            "extract_storyboard",
            "save_content_map",
            "get_content_map",
            "update_transcript",
            "set_clips",
            "update_clip",
            "open_studio",
            "export_clip",
            "export_all",
            "list_projects",
        ] {
            assert!(names.contains(&expected), "Missing MCP tool: {}", expected);
        }
    }
}
