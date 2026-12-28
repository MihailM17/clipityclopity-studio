use crate::export::{export_stream_ws, save_export_srt, upload_export_audio};
use crate::media::{
    analyze_clip_vision, detect_scene_cuts, download_url, ensure_browser_playable,
    extract_audio_slice, extract_snippet, extract_storyboard, resolve_bin, resolve_vision_bin,
};
use crate::quick_export::{quick_export_clip, QuickExportOpts};
use crate::store::{
    apply_transcript_edits, ensure_dirs, list_projects, load_project, project_dir, save_project,
    JobState, Project, TranscriptEdit,
};
use crate::transcribe::{
    format_ai_transcript, resolve_model_path, resolve_vad_model, run_transcription,
};
use anyhow::Result;
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State, WebSocketUpgrade};
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock, Semaphore};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower::ServiceExt;
use uuid::Uuid;

#[derive(Clone)]
pub struct AppState {
    pub web_root: PathBuf,
    pub jobs: Arc<RwLock<HashMap<String, JobState>>>,
    pub tx: broadcast::Sender<String>,
}

impl AppState {
    pub fn broadcast(&self, payload: Value) {
        let _ = self.tx.send(payload.to_string());
    }

    pub async fn set_job(&self, job: JobState) {
        let msg = json!({ "type": "job_update", "job": &job });
        self.jobs.write().await.insert(job.id.clone(), job);
        self.broadcast(msg);
    }
}

pub fn build_router(state: AppState) -> Router {
    let static_dir = ServeDir::new(&state.web_root).append_index_html_on_directories(true);

    Router::new()
        .route("/api/health", get(api_health))
        .route("/api/projects", get(api_list_projects))
        .route("/api/projects/:id", get(api_get_project).put(api_put_project))
        .route("/api/projects/:id/video", get(api_stream_video))
        .route("/api/projects/:id/audio-slice", get(api_audio_slice))
        .route("/api/projects/:id/transcript", get(api_get_transcript))
        .route("/api/projects/:id/transcript-edits", post(api_transcript_edits))
        .route("/api/projects/:id/clips", post(api_set_clips))
        .route("/api/projects/:id/clips/:clip_id", patch(api_update_clip))
        .route("/api/projects/:id/snippet", post(api_extract_snippet))
        .route("/api/projects/:id/storyboard", post(api_extract_storyboard))
        .route("/api/projects/:id/vision-track", post(api_vision_track))
        .route("/api/projects/:id/content-map", get(api_get_content_map).post(api_save_content_map))
        .route("/api/projects/:id/quick-export", post(api_quick_export))
        .route("/api/ingest", post(api_ingest))
        .route("/api/transcribe", post(api_transcribe))
        .route("/api/jobs/:id", get(api_job_status))
        .route("/api/export-audio/:export_id", post(upload_export_audio))
        .route("/api/export-stream", get(export_stream_ws))
        .route("/api/export-srt", post(save_export_srt))
        .route("/api/reveal", post(api_reveal))
        .route("/api/open", post(api_open_browser))
        .route("/api/ws", get(api_live_ws))
        .fallback_service(static_dir)
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
        .layer(CorsLayer::permissive())
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

async fn security_headers(req: Request<Body>, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    // Cross-origin isolation enables multi-threaded WASM (MediaPipe / fallback Whisper)
    headers.insert(
        header::HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::HeaderName::from_static("cross-origin-embedder-policy"),
        HeaderValue::from_static("credentialless"),
    );
    if !path.starts_with("/api/projects/") || !path.ends_with("/video") {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}

async fn api_health() -> impl IntoResponse {
    let whisper_ready = resolve_bin("whisper-cli").exists();
    let ffmpeg_ready = resolve_bin("ffmpeg").exists();
    let ytdlp_ready = resolve_bin("yt-dlp").exists();
    let model_path = resolve_model_path(None).ok();
    let projects = list_projects().unwrap_or_default();

    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "whisper_ready": whisper_ready,
        "vad_ready": resolve_vad_model().is_some(),
        "model_ready": model_path.is_some(),
        "model_file": model_path.and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string())),
        "ffmpeg_ready": ffmpeg_ready,
        "ytdlp_ready": ytdlp_ready,
        "vision_ready": resolve_vision_bin().is_some(),
        "projects_count": projects.len(),
    }))
}

async fn api_list_projects() -> impl IntoResponse {
    match list_projects() {
        Ok(list) => (StatusCode::OK, Json(json!({ "ok": true, "projects": list }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn api_get_project(AxumPath(id): AxumPath<String>) -> impl IntoResponse {
    match load_project(&id) {
        Ok(proj) => (StatusCode::OK, Json(json!({ "ok": true, "project": proj }))),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct PutProjectBody {
    clips: Option<Vec<Value>>,
    segments: Option<Vec<crate::store::Segment>>,
    language: Option<String>,
    title: Option<String>,
}

async fn api_put_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<PutProjectBody>,
) -> impl IntoResponse {
    let mut proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    if let Some(clips) = body.clips {
        proj.clips = clips;
    }
    if let Some(segs) = body.segments {
        proj.segments = segs;
    }
    if let Some(lang) = body.language {
        proj.language = lang;
    }
    if let Some(title) = body.title {
        proj.title = title;
    }
    match save_project(&mut proj) {
        Ok(_) => {
            state.broadcast(json!({ "type": "project_saved", "project_id": id }));
            (StatusCode::OK, Json(json!({ "ok": true })))
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

/// Streams project video with full HTTP 206 Byte-Range support for instant scrubbing in Zen Browser.
async fn api_stream_video(
    AxumPath(id): AxumPath<String>,
    req: Request<Body>,
) -> Response {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(_) => return (StatusCode::NOT_FOUND, "Project not found").into_response(),
    };
    let path = PathBuf::from(&proj.video_path);
    if !path.exists() {
        return (StatusCode::NOT_FOUND, "Video file not found on disk").into_response();
    }
    match ServeFile::new(path).oneshot(req).await {
        Ok(res) => res.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct AudioSliceQuery {
    start: f64,
    end: f64,
}

async fn api_audio_slice(
    AxumPath(id): AxumPath<String>,
    Query(q): Query<AudioSliceQuery>,
) -> Response {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => return (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    };
    let tmp = std::env::temp_dir().join(format!("cm_slice_{}_{}.wav", id, Uuid::new_v4()));
    if let Err(e) = extract_audio_slice(Path::new(&proj.video_path), q.start, q.end, &tmp).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let bytes = match tokio::fs::read(&tmp).await {
        Ok(b) => b,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let _ = tokio::fs::remove_file(&tmp).await;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "audio/wav")],
        bytes,
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct TranscriptQuery {
    start_sec: Option<f64>,
    end_sec: Option<f64>,
    search: Option<String>,
    #[serde(default)]
    only_peaks: bool,
    max_chars: Option<usize>,
}

async fn api_get_transcript(
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TranscriptQuery>,
) -> impl IntoResponse {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    let max_chars = q.max_chars.unwrap_or(32_000).clamp(2_000, 120_000);
    let (text, first_idx, last_idx, truncated) = format_ai_transcript(
        &proj.segments,
        q.start_sec,
        q.end_sec,
        q.search.as_deref(),
        q.only_peaks,
        max_chars,
    );
    let next_start_sec = if truncated {
        proj.segments.get(last_idx + 1).map(|s| s.s)
    } else {
        None
    };

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "project_id": proj.id,
            "title": proj.title,
            "duration": proj.duration,
            "language": proj.language,
            "total_segments": proj.segments.len(),
            "returned_range": [first_idx, last_idx],
            "truncated": truncated,
            "next_start_sec": next_start_sec,
            "transcript": text,
        })),
    )
}

#[derive(Debug, Deserialize)]
struct TranscriptEditsBody {
    edits: Vec<TranscriptEdit>,
}

async fn api_transcript_edits(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<TranscriptEditsBody>,
) -> impl IntoResponse {
    let mut proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    let applied = apply_transcript_edits(&mut proj, &body.edits);
    match save_project(&mut proj) {
        Ok(_) => {
            state.broadcast(json!({ "type": "project_updated", "project_id": id, "reason": "transcript" }));
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "applied": applied, "total_segments": proj.segments.len() })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct SetClipsBody {
    clips: Vec<Value>,
}

async fn api_set_clips(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<SetClipsBody>,
) -> impl IntoResponse {
    let mut proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    let mut normalized = Vec::with_capacity(body.clips.len());
    for (i, mut c) in body.clips.into_iter().enumerate() {
        if let Some(obj) = c.as_object_mut() {
            if !obj.contains_key("id") {
                obj.insert("id".to_string(), Value::String(format!("c{}", i)));
            }
        }
        normalized.push(c);
    }
    proj.clips = normalized;
    match save_project(&mut proj) {
        Ok(_) => {
            state.broadcast(json!({ "type": "project_updated", "project_id": id, "reason": "clips" }));
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "clip_count": proj.clips.len() })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn api_update_clip(
    State(state): State<AppState>,
    AxumPath((id, clip_id)): AxumPath<(String, String)>,
    Json(patch): Json<Value>,
) -> impl IntoResponse {
    let mut proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };

    let mut found = false;
    for c in &mut proj.clips {
        if c["id"].as_str() == Some(clip_id.as_str()) {
            if let (Some(target), Some(src)) = (c.as_object_mut(), patch.as_object()) {
                for (k, v) in src {
                    if k == "o" && v.is_object() {
                        if let Some(existing_o) = target.get_mut("o").and_then(|x| x.as_object_mut()) {
                            for (ok, ov) in v.as_object().unwrap() {
                                existing_o.insert(ok.clone(), ov.clone());
                            }
                            continue;
                        }
                    }
                    target.insert(k.clone(), v.clone());
                }
            }
            found = true;
            break;
        }
    }

    if !found {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": format!("Clip '{}' not found", clip_id) })),
        );
    }

    match save_project(&mut proj) {
        Ok(_) => {
            state.broadcast(json!({ "type": "project_updated", "project_id": id, "reason": "clip_patch", "clip_id": clip_id }));
            (StatusCode::OK, Json(json!({ "ok": true, "clip_id": clip_id })))
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct SnippetBody {
    start_sec: f64,
    end_sec: f64,
    #[serde(default = "default_true")]
    include_frames: bool,
}
fn default_true() -> bool {
    true
}

async fn api_extract_snippet(
    AxumPath(id): AxumPath<String>,
    Json(body): Json<SnippetBody>,
) -> impl IntoResponse {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    let out_dir = project_dir(&id).join("snippets");
    match extract_snippet(
        Path::new(&proj.video_path),
        body.start_sec,
        body.end_sec,
        &out_dir,
        body.include_frames,
    )
    .await
    {
        Ok((mp3, frames)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "audio_path": mp3.to_string_lossy(),
                "frame_paths": frames.iter().map(|f| f.to_string_lossy().to_string()).collect::<Vec<_>>(),
            })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct StoryboardBody {
    start_sec: Option<f64>,
    end_sec: Option<f64>,
    max_frames: Option<usize>,
}

async fn api_extract_storyboard(
    AxumPath(id): AxumPath<String>,
    Json(body): Json<StoryboardBody>,
) -> impl IntoResponse {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    let out_dir = project_dir(&id).join("snippets");
    match extract_storyboard(
        Path::new(&proj.video_path),
        proj.duration,
        &out_dir,
        body.start_sec,
        body.end_sec,
        body.max_frames,
    )
    .await
    {
        Ok(res) => (StatusCode::OK, Json(json!({ "ok": true, "storyboard": res }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct VisionTrackBody {
    start_sec: f64,
    end_sec: f64,
}

async fn api_vision_track(
    AxumPath(id): AxumPath<String>,
    Json(body): Json<VisionTrackBody>,
) -> impl IntoResponse {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    match analyze_clip_vision(
        Path::new(&proj.video_path),
        body.start_sec,
        body.end_sec,
        &proj.scene_cuts,
    )
    .await
    {
        Ok(vis) => (StatusCode::OK, Json(json!({ "ok": true, "vision": vis }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn api_get_content_map(AxumPath(id): AxumPath<String>) -> impl IntoResponse {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    let mut speakers: Vec<String> = proj
        .segments
        .iter()
        .filter_map(|s| s.speaker.clone())
        .collect();
    speakers.sort();
    speakers.dedup();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "project_id": proj.id,
            "title": proj.title,
            "duration": proj.duration,
            "language": proj.language,
            "speakers": speakers,
            "hype_peaks": proj.hype_peaks,
            "scene_cuts_count": proj.scene_cuts.len(),
            "content_map": proj.content_map,
        })),
    )
}

#[derive(Debug, Deserialize)]
struct SaveContentMapBody {
    content_map: Value,
}

async fn api_save_content_map(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<SaveContentMapBody>,
) -> impl IntoResponse {
    let mut proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };
    proj.content_map = Some(body.content_map);
    match save_project(&mut proj) {
        Ok(_) => {
            state.broadcast(json!({ "type": "project_updated", "project_id": id, "reason": "content_map" }));
            (StatusCode::OK, Json(json!({ "ok": true })))
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct QuickExportBody {
    /// Omit or pass null to export ALL clips in the project.
    clip_id: Option<String>,
    #[serde(flatten)]
    opts: QuickExportOpts,
}

async fn api_quick_export(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<QuickExportBody>,
) -> impl IntoResponse {
    let proj = match load_project(&id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };

    let targets: Vec<String> = match body.clip_id {
        Some(ref cid) if !cid.trim().is_empty() => vec![cid.trim().to_string()],
        _ => proj
            .clips
            .iter()
            .filter_map(|c| c["id"].as_str().map(|s| s.to_string()))
            .collect(),
    };

    if targets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "No clips to export in this project" })),
        );
    }

    // Run up to 3 Apple Silicon VideoToolbox exports concurrently while preserving clip order!
    let sem = Arc::new(Semaphore::new(3));
    let mut set = tokio::task::JoinSet::new();
    for (idx, cid) in targets.into_iter().enumerate() {
        let permit_sem = sem.clone();
        let pid = id.clone();
        let web_root = state.web_root.clone();
        let opts = body.opts.clone();
        set.spawn(async move {
            let _permit = permit_sem.acquire_owned().await;
            let res = quick_export_clip(&pid, &cid, &web_root, &opts).await;
            (idx, cid, res)
        });
    }

    let mut indexed_ok = Vec::new();
    let mut errors = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((idx, _cid, Ok(res))) => indexed_ok.push((idx, res)),
            Ok((_idx, cid, Err(e))) => errors.push(json!({ "clip_id": cid, "error": e.to_string() })),
            Err(e) => errors.push(json!({ "clip_id": "unknown", "error": e.to_string() })),
        }
    }
    indexed_ok.sort_by_key(|(idx, _)| *idx);
    let exported: Vec<_> = indexed_ok.into_iter().map(|(_, r)| r).collect();

    (
        StatusCode::OK,
        Json(json!({
            "ok": errors.is_empty(),
            "exported": exported,
            "errors": errors,
        })),
    )
}

#[derive(Debug, Deserialize)]
struct IngestBody {
    source: String,
    #[serde(default = "default_quality")]
    quality: String,
    #[serde(default = "default_wait")]
    wait_secs: u64,
}
fn default_quality() -> String {
    "1080".to_string()
}
fn default_wait() -> u64 {
    25
}

async fn api_ingest(
    State(state): State<AppState>,
    Json(body): Json<IngestBody>,
) -> impl IntoResponse {
    if let Err(e) = ensure_dirs() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        );
    }

    let job_id = Uuid::new_v4().to_string();
    let project_id = Uuid::new_v4().to_string()[..8].to_string();
    let source = body.source.trim().to_string();
    let quality = body.quality.clone();

    state
        .set_job(JobState {
            id: job_id.clone(),
            kind: "ingest".into(),
            status: "running".into(),
            stage: "Starting ingest…".into(),
            progress: 0.05,
            project_id: Some(project_id.clone()),
            result: None,
            error: None,
        })
        .await;

    let st = state.clone();
    let jid = job_id.clone();
    let pid = project_id.clone();

    tokio::spawn(async move {
        let dir = project_dir(&pid);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            st.set_job(JobState {
                id: jid,
                kind: "ingest".into(),
                status: "error".into(),
                stage: "Failed".into(),
                progress: 0.0,
                project_id: Some(pid),
                result: None,
                error: Some(e.to_string()),
            })
            .await;
            return;
        }

        let is_url = source.starts_with("http://") || source.starts_with("https://");
        let raw_res = if is_url {
            st.set_job(JobState {
                id: jid.clone(),
                kind: "ingest".into(),
                status: "running".into(),
                stage: "Downloading video with yt-dlp…".into(),
                progress: 0.25,
                project_id: Some(pid.clone()),
                result: None,
                error: None,
            })
            .await;
            download_url(&source, &quality, &dir).await
        } else {
            let p = PathBuf::from(&source);
            if !p.exists() {
                Err(anyhow::anyhow!("Local file does not exist: {}", source))
            } else {
                let title = p
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                Ok((p, title))
            }
        };

        let (raw_path, title) = match raw_res {
            Ok(v) => v,
            Err(e) => {
                st.set_job(JobState {
                    id: jid,
                    kind: "ingest".into(),
                    status: "error".into(),
                    stage: "Download/ingest failed".into(),
                    progress: 0.0,
                    project_id: Some(pid),
                    result: None,
                    error: Some(e.to_string()),
                })
                .await;
                return;
            }
        };

        st.set_job(JobState {
            id: jid.clone(),
            kind: "ingest".into(),
            status: "running".into(),
            stage: "Checking Zen Browser codec compatibility…".into(),
            progress: 0.75,
            project_id: Some(pid.clone()),
            result: None,
            error: None,
        })
        .await;

        let (ready_path, info) = match ensure_browser_playable(&raw_path, &dir).await {
            Ok(v) => v,
            Err(e) => {
                st.set_job(JobState {
                    id: jid,
                    kind: "ingest".into(),
                    status: "error".into(),
                    stage: "Remux/probe failed".into(),
                    progress: 0.0,
                    project_id: Some(pid),
                    result: None,
                    error: Some(e.to_string()),
                })
                .await;
                return;
            }
        };

        st.set_job(JobState {
            id: jid.clone(),
            kind: "ingest".into(),
            status: "running".into(),
            stage: "Detecting hard scene cuts…".into(),
            progress: 0.88,
            project_id: Some(pid.clone()),
            result: None,
            error: None,
        })
        .await;
        let scene_cuts = detect_scene_cuts(&ready_path, 14.0).await.unwrap_or_default();

        let now = Utc::now().to_rfc3339();
        let mut proj = Project {
            id: pid.clone(),
            title: title.clone(),
            source: source.clone(),
            video_path: ready_path.to_string_lossy().to_string(),
            duration: info.duration,
            width: info.width,
            height: info.height,
            language: "bulgarian".into(),
            segments: Vec::new(),
            silences: Vec::new(),
            energy: Vec::new(),
            hype_peaks: Vec::new(),
            scene_cuts,
            content_map: None,
            clips: Vec::new(),
            created_at: now.clone(),
            updated_at: now,
        };

        if let Err(e) = save_project(&mut proj) {
            st.set_job(JobState {
                id: jid,
                kind: "ingest".into(),
                status: "error".into(),
                stage: "Save failed".into(),
                progress: 0.0,
                project_id: Some(pid),
                result: None,
                error: Some(e.to_string()),
            })
            .await;
            return;
        }

        st.set_job(JobState {
            id: jid,
            kind: "ingest".into(),
            status: "done".into(),
            stage: "Ready".into(),
            progress: 1.0,
            project_id: Some(pid.clone()),
            result: Some(json!({
                "project_id": pid,
                "title": title,
                "duration": info.duration,
                "width": info.width,
                "height": info.height,
                "video_path": ready_path.to_string_lossy(),
            })),
            error: None,
        })
        .await;
    });

    let final_state = wait_for_job(&state, &job_id, body.wait_secs.min(55)).await;
    (StatusCode::OK, Json(json!({ "ok": true, "job": final_state })))
}

#[derive(Debug, Deserialize)]
struct TranscribeBody {
    project_id: String,
    #[serde(default = "default_auto_lang")]
    language: String,
    model: Option<String>,
    vocabulary_hint: Option<String>,
    #[serde(default = "default_wait")]
    wait_secs: u64,
}
fn default_auto_lang() -> String {
    "auto".to_string()
}

async fn api_transcribe(
    State(state): State<AppState>,
    Json(body): Json<TranscribeBody>,
) -> impl IntoResponse {
    let proj = match load_project(&body.project_id) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
        }
    };

    let job_id = Uuid::new_v4().to_string();
    state
        .set_job(JobState {
            id: job_id.clone(),
            kind: "transcribe".into(),
            status: "running".into(),
            stage: "Extracting audio & running Metal whisper-cli…".into(),
            progress: 0.15,
            project_id: Some(proj.id.clone()),
            result: None,
            error: None,
        })
        .await;

    let st = state.clone();
    let jid = job_id.clone();
    let pid = proj.id.clone();
    let video_path = PathBuf::from(&proj.video_path);
    let language = body.language.clone();
    let model = body.model.clone();
    let vocab = body.vocabulary_hint.clone();

    tokio::spawn(async move {
        let dir = project_dir(&pid);
        match run_transcription(&video_path, &dir, &language, model.as_deref(), vocab.as_deref())
            .await
        {
            Ok((segments, silences, energy, hype_peaks, canonical_lang)) => {
                let mut proj = match load_project(&pid) {
                    Ok(p) => p,
                    Err(e) => {
                        st.set_job(JobState {
                            id: jid,
                            kind: "transcribe".into(),
                            status: "error".into(),
                            stage: "Failed to reload project".into(),
                            progress: 0.0,
                            project_id: Some(pid),
                            result: None,
                            error: Some(e.to_string()),
                        })
                        .await;
                        return;
                    }
                };
                proj.segments = segments;
                proj.silences = silences;
                proj.energy = energy;
                proj.hype_peaks = hype_peaks;
                proj.language = canonical_lang;
                let _ = save_project(&mut proj);

                let (compact, first_idx, last_idx, truncated) =
                    format_ai_transcript(&proj.segments, None, None, None, false, 32_000);
                let next_start_sec = if truncated {
                    proj.segments.get(last_idx + 1).map(|s| s.s)
                } else {
                    None
                };
                let peak_count = proj.segments.iter().filter(|s| s.peak).count();
                let mut speakers: Vec<String> = proj
                    .segments
                    .iter()
                    .filter_map(|s| s.speaker.clone())
                    .collect();
                speakers.sort();
                speakers.dedup();

                st.broadcast(json!({ "type": "project_updated", "project_id": pid, "reason": "transcript" }));
                st.set_job(JobState {
                    id: jid,
                    kind: "transcribe".into(),
                    status: "done".into(),
                    stage: format!("Transcribed {} lines", proj.segments.len()),
                    progress: 1.0,
                    project_id: Some(pid.clone()),
                    result: Some(json!({
                        "project_id": pid,
                        "title": proj.title,
                        "duration": proj.duration,
                        "language": proj.language,
                        "speakers": speakers,
                        "hype_peaks": proj.hype_peaks,
                        "total_segments": proj.segments.len(),
                        "peak_segments": peak_count,
                        "returned_range": [first_idx, last_idx],
                        "truncated": truncated,
                        "next_start_sec": next_start_sec,
                        "transcript": compact,
                    })),
                    error: None,
                })
                .await;
            }
            Err(e) => {
                st.set_job(JobState {
                    id: jid,
                    kind: "transcribe".into(),
                    status: "error".into(),
                    stage: "Transcription failed".into(),
                    progress: 0.0,
                    project_id: Some(pid),
                    result: None,
                    error: Some(e.to_string()),
                })
                .await;
            }
        }
    });

    let final_state = wait_for_job(&state, &job_id, body.wait_secs.min(55)).await;
    (StatusCode::OK, Json(json!({ "ok": true, "job": final_state })))
}

async fn wait_for_job(state: &AppState, job_id: &str, wait_secs: u64) -> JobState {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(wait_secs);
    loop {
        if let Some(j) = state.jobs.read().await.get(job_id).cloned() {
            if j.status != "running" || tokio::time::Instant::now() >= deadline {
                return j;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

async fn api_job_status(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    match state.jobs.read().await.get(&id).cloned() {
        Some(j) => (StatusCode::OK, Json(json!({ "ok": true, "job": j }))),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "Job not found" })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct RevealBody {
    path: String,
}

async fn api_reveal(Json(body): Json<RevealBody>) -> impl IntoResponse {
    let p = PathBuf::from(&body.path);
    if !p.exists() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "File not found" })),
        );
    }
    let res = tokio::process::Command::new("open")
        .arg("-R")
        .arg(&p)
        .status()
        .await;
    match res {
        Ok(s) if s.success() => (StatusCode::OK, Json(json!({ "ok": true }))),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Failed to reveal in Finder" })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct OpenBody {
    project_id: Option<String>,
    port: Option<u16>,
}

async fn api_open_browser(Json(body): Json<OpenBody>) -> impl IntoResponse {
    let port = body.port.unwrap_or(4317);
    let url = match body.project_id {
        Some(ref id) if !id.is_empty() => format!("http://127.0.0.1:{}/?project={}", port, id),
        _ => format!("http://127.0.0.1:{}/", port),
    };
    let mut cmd = tokio::process::Command::new("open");
    if let Ok(browser) = std::env::var("CLIPMINT_BROWSER") {
        if !browser.trim().is_empty() {
            cmd.arg("-a").arg(browser.trim());
        }
    }
    cmd.arg(&url);
    match cmd.status().await {
        Ok(s) if s.success() => (StatusCode::OK, Json(json!({ "ok": true, "url": url }))),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Could not open browser", "url": url })),
        ),
    }
}

async fn api_live_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_live_ws(state, socket))
}

async fn handle_live_ws(state: AppState, socket: WebSocket) {
    let (mut sender, mut receiver) = socket.split();
    let mut rx = state.tx.subscribe();

    let send_task = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
            if sender.send(Message::Text(msg)).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = receiver.next().await {
        if matches!(msg, Message::Close(_)) {
            break;
        }
    }
    send_task.abort();
}

pub async fn run_server(port: u16, web_root: PathBuf) -> Result<()> {
    ensure_dirs()?;
    let (tx, _) = broadcast::channel::<String>(64);
    let state = AppState {
        web_root,
        jobs: Arc::new(RwLock::new(HashMap::new())),
        tx,
    };
    let app = build_router(state);
    let addr = format!("127.0.0.1:{}", port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("Clipmint BG Studio daemon listening on http://{}", addr);
    axum::serve(listener, app).await?;
    Ok(())
}
