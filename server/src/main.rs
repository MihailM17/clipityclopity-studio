#![recursion_limit = "256"]

mod export;
mod http;
mod mcp;
mod media;
mod quick_export;
mod store;
mod transcribe;

use anyhow::Result;
use futures_util::StreamExt;
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;

fn resolve_web_root(explicit: Option<String>) -> PathBuf {
    if let Some(p) = explicit {
        return PathBuf::from(p);
    }
    if let Ok(env_p) = std::env::var("CLIPMINT_WEB_DIR") {
        if !env_p.trim().is_empty() {
            return PathBuf::from(env_p);
        }
    }
    // Check relative to binary: server/target/release/clipmint-studio -> ../../../web
    if let Ok(exe) = std::env::current_exe() {
        for ancestors in [3usize, 2, 1] {
            if let Some(dir) = exe.ancestors().nth(ancestors) {
                let cand = dir.join("web");
                if cand.join("index.html").exists() {
                    return cand;
                }
            }
        }
    }
    PathBuf::from("web")
}

async fn download_if_missing(url: &str, dest: &PathBuf) -> Result<()> {
    if dest.exists() {
        eprintln!("Already present: {}", dest.display());
        return Ok(());
    }
    eprintln!("Downloading {} -> {} ...", url, dest.display());
    let client = reqwest::Client::new();
    let resp = client.get(url).send().await?.error_for_status()?;
    let tmp = dest.with_extension("bin.part");
    let mut file = tokio::fs::File::create(&tmp).await?;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        file.write_all(&bytes).await?;
    }
    file.flush().await?;
    std::fs::rename(&tmp, dest)?;
    eprintln!("Done: {}", dest.display());
    Ok(())
}

async fn run_setup() -> Result<()> {
    store::ensure_dirs()?;
    download_if_missing(
        transcribe::DEFAULT_MODEL_URL,
        &store::models_dir().join(transcribe::DEFAULT_MODEL_FILE),
    )
    .await?;
    download_if_missing(
        transcribe::VAD_MODEL_URL,
        &store::models_dir().join(transcribe::VAD_MODEL_FILE),
    )
    .await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "serve".to_string());
    let mut port = mcp::DEFAULT_PORT;
    let mut web_root_arg = None;

    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => {
                if let Some(v) = args.next() {
                    port = v.parse().unwrap_or(mcp::DEFAULT_PORT);
                }
            }
            "--web-root" => {
                web_root_arg = args.next();
            }
            _ => {}
        }
    }

    let web_root = resolve_web_root(web_root_arg);

    match cmd.as_str() {
        "serve" => http::run_server(port, web_root).await,
        "mcp" => mcp::run_mcp_stdio(port, web_root).await,
        "setup" => run_setup().await,
        other => {
            eprintln!(
                "Unknown subcommand '{}'. Usage: clipmint-studio [serve|mcp|setup] [--port 4317] [--web-root <dir>]",
                other
            );
            std::process::exit(1);
        }
    }
}
