use anyhow::{Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Word {
    pub w: String,
    pub s: f64,
    pub e: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Segment {
    pub s: f64,
    pub e: f64,
    pub text: String,
    pub words: Vec<Word>,
    #[serde(default)]
    pub peak: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HypePeak {
    pub time: f64,
    pub duration: f64,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub source: String,
    pub video_path: String,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default)]
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub silences: Vec<[f64; 2]>,
    #[serde(default)]
    pub energy: Vec<f32>,
    #[serde(default)]
    pub hype_peaks: Vec<HypePeak>,
    #[serde(default)]
    pub scene_cuts: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_map: Option<Value>,
    /// Clip objects match Clipmint's frontend JSON shape (including optional `o`, `edits`, `segs`, `ov`, `ai`, `sub`, `kw`, `emo`, `coach`).
    #[serde(default)]
    pub clips: Vec<Value>,
    pub created_at: String,
    pub updated_at: String,
}

fn default_lang() -> String {
    "bulgarian".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub id: String,
    pub title: String,
    pub duration: f64,
    pub language: String,
    pub segment_count: usize,
    pub clip_count: usize,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptEdit {
    pub segment_index: usize,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobState {
    pub id: String,
    pub kind: String,
    pub status: String, // "running" | "done" | "error"
    pub stage: String,
    pub progress: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn base_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("CLIPMINT_DATA_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".clipmint-bg")
}

pub fn projects_dir() -> PathBuf {
    base_dir().join("projects")
}

pub fn models_dir() -> PathBuf {
    base_dir().join("models")
}

pub fn exports_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("CLIPMINT_EXPORT_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| base_dir().join("exports"))
        .join("Clipmint")
}

pub fn project_dir(id: &str) -> PathBuf {
    projects_dir().join(id)
}

pub fn project_json_path(id: &str) -> PathBuf {
    project_dir(id).join("project.json")
}

pub fn ensure_dirs() -> Result<()> {
    fs::create_dir_all(projects_dir())?;
    fs::create_dir_all(models_dir())?;
    fs::create_dir_all(exports_dir())?;
    Ok(())
}

pub fn save_project(project: &mut Project) -> Result<()> {
    ensure_dirs()?;
    project.updated_at = Utc::now().to_rfc3339();
    let dir = project_dir(&project.id);
    fs::create_dir_all(&dir)?;
    let path = dir.join("project.json");
    let tmp = dir.join("project.json.tmp");
    let bytes = serde_json::to_vec_pretty(project)?;
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn load_project(id: &str) -> Result<Project> {
    let path = project_json_path(id);
    let data = fs::read_to_string(&path)
        .with_context(|| format!("Project '{}' not found at {}", id, path.display()))?;
    let proj: Project = serde_json::from_str(&data)?;
    Ok(proj)
}

pub fn list_projects() -> Result<Vec<ProjectSummary>> {
    ensure_dirs()?;
    let mut out = Vec::new();
    for entry in fs::read_dir(projects_dir())? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let p = entry.path().join("project.json");
        if !p.exists() {
            continue;
        }
        if let Ok(data) = fs::read_to_string(&p) {
            if let Ok(proj) = serde_json::from_str::<Project>(&data) {
                out.push(ProjectSummary {
                    id: proj.id,
                    title: proj.title,
                    duration: proj.duration,
                    language: proj.language,
                    segment_count: proj.segments.len(),
                    clip_count: proj.clips.len(),
                    updated_at: proj.updated_at,
                });
            }
        }
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(out)
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join("-");
    let trimmed: String = collapsed.chars().take(64).collect();
    if trimmed.is_empty() {
        "clip".to_string()
    } else {
        trimmed
    }
}

pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut candidate = dir.join(format!("{}.{}", stem, ext));
    let mut n = 2usize;
    while candidate.exists() {
        candidate = dir.join(format!("{} ({}).{}", stem, n, ext));
        n += 1;
    }
    candidate
}

/// Aligns proofread Bulgarian/Latin words back onto the existing word-level timestamps
/// of a segment using token-similarity / proportional fallback so timestamps never drift.
pub fn realign_segment_words(seg: &Segment, new_text: &str) -> Segment {
    let new_tokens: Vec<String> = new_text
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();

    if new_tokens.is_empty() {
        return Segment {
            s: seg.s,
            e: seg.e,
            text: String::new(),
            words: Vec::new(),
            peak: seg.peak,
            speaker: seg.speaker.clone(),
        };
    }

    let old_words = &seg.words;
    if old_words.is_empty() {
        let span = (seg.e - seg.s).max(0.2);
        let total_chars: usize = new_tokens
            .iter()
            .map(|w| w.chars().count().max(1))
            .sum::<usize>()
            .max(1);
        let mut t = seg.s;
        let words = new_tokens
            .iter()
            .map(|w| {
                let d = span * (w.chars().count().max(1) as f64) / (total_chars as f64);
                let out = Word {
                    w: w.clone(),
                    s: round3(t),
                    e: round3(t + d),
                };
                t += d;
                out
            })
            .collect();
        return Segment {
            s: seg.s,
            e: seg.e,
            text: new_tokens.join(" "),
            words,
            peak: seg.peak,
            speaker: seg.speaker.clone(),
        };
    }

    // Same word count: direct 1:1 timestamp preservation!
    if old_words.len() == new_tokens.len() {
        let words = new_tokens
            .iter()
            .zip(old_words.iter())
            .map(|(nw, ow)| Word {
                w: nw.clone(),
                s: ow.s,
                e: ow.e,
            })
            .collect();
        return Segment {
            s: seg.s,
            e: seg.e,
            text: new_tokens.join(" "),
            words,
            peak: seg.peak,
            speaker: seg.speaker.clone(),
        };
    }

    // Different word count (e.g., merged or split compound word during proofreading):
    // Find longest common subsequence (LCS) anchors on normalized lowercase tokens,
    // then linearly interpolate timestamps for unmatched spans between anchors.
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect()
    };
    let a: Vec<String> = old_words.iter().map(|w| norm(&w.w)).collect();
    let b: Vec<String> = new_tokens.iter().map(|w| norm(w)).collect();
    let m = a.len();
    let n = b.len();

    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if !a[i].is_empty() && a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut anchors: Vec<(usize, usize)> = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if !a[i].is_empty() && a[i] == b[j] {
            anchors.push((i, j));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }

    let mut out_words: Vec<Option<Word>> = vec![None; n];
    for &(oi, ni) in &anchors {
        out_words[ni] = Some(Word {
            w: new_tokens[ni].clone(),
            s: old_words[oi].s,
            e: old_words[oi].e,
        });
    }

    // Fill gaps between anchors proportionally by character weight
    let mut prev_new = 0usize;
    let mut prev_t = seg.s;
    let mut anchor_bounds: Vec<(usize, f64, f64)> = anchors
        .iter()
        .map(|&(oi, ni)| (ni, old_words[oi].s, old_words[oi].e))
        .collect();
    anchor_bounds.push((n, seg.e, seg.e));

    for (next_new, next_start, next_end) in anchor_bounds {
        if next_new > prev_new {
            let span = (next_start - prev_t).max(0.05);
            let chars: usize = (prev_new..next_new)
                .map(|k| new_tokens[k].chars().count().max(1))
                .sum::<usize>()
                .max(1);
            let mut cur = prev_t;
            for k in prev_new..next_new {
                let d = span * (new_tokens[k].chars().count().max(1) as f64) / (chars as f64);
                out_words[k] = Some(Word {
                    w: new_tokens[k].clone(),
                    s: round3(cur),
                    e: round3((cur + d).max(cur + 0.02)),
                });
                cur += d;
            }
        }
        prev_new = next_new + 1;
        prev_t = next_end;
    }

    let words: Vec<Word> = out_words.into_iter().flatten().collect();
    Segment {
        s: seg.s,
        e: seg.e,
        text: new_tokens.join(" "),
        words,
        peak: seg.peak,
        speaker: seg.speaker.clone(),
    }
}

pub fn apply_transcript_edits(project: &mut Project, edits: &[TranscriptEdit]) -> usize {
    let mut applied = 0usize;
    let mut by_idx: HashMap<usize, &TranscriptEdit> = HashMap::new();
    for e in edits {
        by_idx.insert(e.segment_index, e);
    }
    for (idx, edit) in by_idx {
        if let Some(seg) = project.segments.get_mut(idx) {
            if let Some(ref text) = edit.text {
                *seg = realign_segment_words(seg, text);
            }
            if let Some(ref spk) = edit.speaker {
                let s = spk.trim();
                seg.speaker = if s.is_empty() { None } else { Some(s.to_string()) };
            }
            applied += 1;
        }
    }
    applied
}

pub fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_realign_preserves_timestamps_same_count() {
        let seg = Segment {
            s: 10.0,
            e: 13.0,
            text: "Здравей софия днес".to_string(),
            words: vec![
                Word { w: "Здравей".into(), s: 10.0, e: 10.9 },
                Word { w: "софия".into(), s: 11.0, e: 11.8 },
                Word { w: "днес".into(), s: 12.0, e: 13.0 },
            ],
            peak: false,
            speaker: None,
        };
        let updated = realign_segment_words(&seg, "Здравей, София, днес!");
        assert_eq!(updated.words.len(), 3);
        assert_eq!(updated.words[1].w, "София,");
        assert_eq!(updated.words[1].s, 11.0);
        assert_eq!(updated.words[1].e, 11.8);
    }

    #[test]
    fn test_realign_handles_split_or_merged_words() {
        let seg = Segment {
            s: 1.0,
            e: 5.0,
            text: "това е стартъп проект".to_string(),
            words: vec![
                Word { w: "това".into(), s: 1.0, e: 1.8 },
                Word { w: "е".into(), s: 1.9, e: 2.1 },
                Word { w: "стартъп".into(), s: 2.2, e: 3.8 },
                Word { w: "проект".into(), s: 4.0, e: 5.0 },
            ],
            peak: true,
            speaker: Some("Speaker 1".into()),
        };
        let updated = realign_segment_words(&seg, "Това е AI startup проект.");
        assert_eq!(updated.words.len(), 5);
        assert_eq!(updated.words[0].s, 1.0);
        assert_eq!(updated.words[1].s, 1.9);
        assert_eq!(updated.words[4].s, 4.0);
        assert!(updated.words[2].s >= 2.1 && updated.words[2].e <= updated.words[3].e);
        assert!(updated.words[3].e <= 4.05);
    }

    #[test]
    fn test_sanitize_preserves_cyrillic() {
        assert_eq!(sanitize_filename("Най-големият мит в България!"), "Най-големият-мит-в-България");
    }
}
