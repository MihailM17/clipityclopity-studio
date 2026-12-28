use crate::export::{CINEMA_SOUND_FILTER, STUDIO_SOUND_FILTER};
use crate::media::{analyze_clip_vision, resolve_bin, VisionShotPlan};
use crate::store::{ensure_dirs, exports_dir, load_project, sanitize_filename, unique_path, Project};
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use anyhow::{anyhow, bail, Context, Result};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, Deserialize)]
pub struct CamBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default = "default_cam_split")]
    pub split: f64,
}
fn default_cam_split() -> f64 {
    38.0
}

#[derive(Debug, Clone, Deserialize)]
pub struct QuickExportOpts {
    #[serde(default = "default_aspect")]
    pub aspect: String,
    /// "fill" | "gaming" | "split" | "fit" | "auto"
    #[serde(default = "default_layout")]
    pub layout: String,
    /// Optional caption preset override: "hustle" | "bounce" | "highlight" | "clean" | "cinema" | "karaoke"
    #[serde(default)]
    pub caption_style: Option<String>,
    /// "voice" (denoise + gentle comp + -14 LUFS) | "cinema" (-14 LUFS only, keeps music rich) | "raw"
    #[serde(default)]
    pub audio_mode: Option<String>,
    /// Legacy boolean kept for backwards compatibility
    #[serde(default = "default_true")]
    pub studio_sound: bool,
    /// Automatically tighten dead pauses > 0.78s (leaving natural 0.24s breathing cushion)
    #[serde(default = "default_true")]
    pub tighten_pauses: bool,
    #[serde(default = "default_true")]
    pub burn_captions: bool,
    #[serde(default = "default_true")]
    pub burn_hook: bool,
    #[serde(default = "default_true")]
    pub write_srt: bool,
    #[serde(default)]
    pub watermark: bool,
    #[serde(default)]
    pub cam_box: Option<CamBox>,
}

fn default_aspect() -> String {
    "9:16".to_string()
}
fn default_layout() -> String {
    "auto".to_string()
}
fn default_true() -> bool {
    true
}

impl Default for QuickExportOpts {
    fn default() -> Self {
        Self {
            aspect: "9:16".into(),
            layout: "auto".into(),
            caption_style: None,
            audio_mode: None,
            studio_sound: true,
            tighten_pauses: true,
            burn_captions: true,
            burn_hook: true,
            write_srt: true,
            watermark: false,
            cam_box: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct QuickExportResult {
    pub clip_id: String,
    pub title: String,
    pub layout: String,
    pub audio_mode: String,
    pub mp4_path: String,
    pub mp4_name: String,
    pub size_bytes: u64,
    pub duration_sec: f64,
    pub cuts_count: usize,
    pub render_secs: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub srt_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct KeepSeg {
    pub a: f64,
    pub b: f64,
    pub speed: f64,
}

#[derive(Clone)]
struct TimedWord {
    text: String,
    start: f64, // relative to spliced output timeline
    end: f64,
    is_kw: bool,
}

struct CaptionGroup {
    words: Vec<TimedWord>,
    start: f64,
    end: f64,
}

#[derive(Clone, Copy)]
struct CaptionPreset {
    per_group: usize,
    upper: bool,
    box_active: bool,
    pill_bg: bool,
    karaoke_fill: bool,
    active_pop: f32, // scale boost for currently spoken word (matches web app's activeScale "pop"!)
    scale_factor: f32,
    font_kind: FontKind,
}

#[derive(Clone, Copy)]
enum FontKind {
    Montserrat,
    Oswald,
    Russo,
    Inter,
}

fn preset_for(style: &str) -> CaptionPreset {
    match style.to_lowercase().as_str() {
        "bounce" => CaptionPreset {
            per_group: 2,
            upper: true,
            box_active: false,
            pill_bg: false,
            karaoke_fill: false,
            active_pop: 1.15,
            scale_factor: 1.04,
            font_kind: FontKind::Russo,
        },
        "highlight" => CaptionPreset {
            per_group: 3,
            upper: true,
            box_active: true,
            pill_bg: false,
            karaoke_fill: false,
            active_pop: 1.06,
            scale_factor: 1.06,
            font_kind: FontKind::Oswald,
        },
        "clean" | "deepdive" => CaptionPreset {
            per_group: 6,
            upper: false,
            box_active: false,
            pill_bg: true,
            karaoke_fill: false,
            active_pop: 1.0,
            scale_factor: 0.78,
            font_kind: FontKind::Inter,
        },
        "cinema" => CaptionPreset {
            per_group: 3,
            upper: true,
            box_active: false,
            pill_bg: false,
            karaoke_fill: false,
            active_pop: 1.04,
            scale_factor: 1.12,
            font_kind: FontKind::Oswald,
        },
        "karaoke" => CaptionPreset {
            per_group: 5,
            upper: false,
            box_active: false,
            pill_bg: false,
            karaoke_fill: true,
            active_pop: 1.05,
            scale_factor: 0.88,
            font_kind: FontKind::Montserrat,
        },
        _ => CaptionPreset {
            // "hustle" / "pop" — exact match to the web app's default Pop caption style (no dark background box!)
            per_group: 3,
            upper: true,
            box_active: false,
            pill_bg: false,
            karaoke_fill: false,
            active_pop: 1.12,
            scale_factor: 1.02,
            font_kind: FontKind::Montserrat,
        },
    }
}

fn norm_word(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '\'')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn parse_hex_color(hex: &str, fallback: [u8; 3]) -> [u8; 3] {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&h[0..2], 16),
            u8::from_str_radix(&h[2..4], 16),
            u8::from_str_radix(&h[4..6], 16),
        ) {
            return [r, g, b];
        }
    }
    fallback
}

/// Extracts kept multi-cut pieces `segs: [{a, b, speed?}]` or falls back to single `[start, end]`.
pub fn extract_keep_segs(clip: &Value) -> Vec<KeepSeg> {
    let mut segs = Vec::new();
    if let Some(arr) = clip["segs"].as_array() {
        for s in arr {
            let a = s["a"].as_f64().unwrap_or(0.0).max(0.0);
            let b = s["b"].as_f64().unwrap_or(0.0);
            let speed = s["speed"].as_f64().unwrap_or(1.0).clamp(0.5, 2.5);
            if b > a + 0.1 {
                segs.push(KeepSeg { a, b, speed });
            }
        }
    }
    if segs.is_empty() {
        let start = clip["start"].as_f64().unwrap_or(0.0).max(0.0);
        let end = clip["end"].as_f64().unwrap_or(start + 10.0);
        if end > start + 0.1 {
            segs.push(KeepSeg {
                a: start,
                b: end,
                speed: 1.0,
            });
        }
    }
    segs.sort_by(|x, y| x.a.partial_cmp(&y.a).unwrap_or(std::cmp::Ordering::Equal));
    segs
}

/// Conservatively tightens long unnatural silences (> 0.78s) inside kept segments while preserving a
/// natural 0.24s breathing cushion on each side so speech stays natural and whole.
pub fn tighten_segs_around_silences(segs: Vec<KeepSeg>, silences: &[[f64; 2]]) -> Vec<KeepSeg> {
    const MIN_SILENCE: f64 = 0.78;
    const PAD: f64 = 0.24;
    let mut out = Vec::new();
    for seg in segs {
        let mut cursor = seg.a;
        for &[sa, sb] in silences {
            if sb <= cursor || sa >= seg.b {
                continue;
            }
            let cut_a = (sa + PAD).max(cursor);
            let cut_b = (sb - PAD).min(seg.b);
            if (sb - sa) >= MIN_SILENCE && cut_b - cut_a >= 0.30 {
                if cut_a - cursor >= 0.25 {
                    out.push(KeepSeg {
                        a: cursor,
                        b: cut_a,
                        speed: seg.speed,
                    });
                }
                cursor = cut_b;
            }
        }
        if seg.b - cursor >= 0.20 {
            out.push(KeepSeg {
                a: cursor,
                b: seg.b,
                speed: seg.speed,
            });
        }
    }
    out
}

/// Maps a source video timestamp into the spliced output timeline if it falls within a kept segment.
fn map_word_to_output(ws: f64, we: f64, segs: &[KeepSeg]) -> Option<(f64, f64)> {
    let mid = (ws + we) * 0.5;
    let mut out_acc = 0.0;
    for seg in segs {
        let seg_out_dur = (seg.b - seg.a) / seg.speed;
        if mid >= seg.a && mid <= seg.b {
            let s = out_acc + ((ws.max(seg.a) - seg.a) / seg.speed);
            let e = out_acc + ((we.min(seg.b) - seg.a) / seg.speed);
            return Some((s, e.max(s + 0.04)));
        }
        out_acc += seg_out_dur;
    }
    None
}

fn collect_clip_words(proj: &Project, clip: &Value, segs: &[KeepSeg]) -> Vec<TimedWord> {
    let kw_set: HashSet<String> = clip["kw"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(norm_word)
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let edits = clip["edits"].as_object();
    let mut out = Vec::new();
    let mut global_id = 0usize;

    for seg in &proj.segments {
        for w in &seg.words {
            let wid = global_id;
            global_id += 1;
            let Some((os, oe)) = map_word_to_output(w.s, w.e, segs) else {
                continue;
            };
            let text = edits
                .and_then(|m| m.get(&wid.to_string()))
                .and_then(|v| v.as_str())
                .unwrap_or(&w.w)
                .trim()
                .to_string();
            if text.is_empty() {
                continue;
            }
            let nw = norm_word(&text);
            let is_kw = kw_set.contains(&nw)
                || nw.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false);
            out.push(TimedWord {
                text,
                start: os.max(0.0),
                end: oe.max(os + 0.04),
                is_kw,
            });
        }
    }
    out
}

fn group_words(words: Vec<TimedWord>, per_group: usize) -> Vec<CaptionGroup> {
    let mut groups = Vec::new();
    let mut cur: Vec<TimedWord> = Vec::new();
    for i in 0..words.len() {
        let w = words[i].clone();
        let next_s = words.get(i + 1).map(|n| n.start);
        let ends_punct = w
            .text
            .chars()
            .last()
            .map(|c| matches!(c, '.' | '!' | '?' | ','))
            .unwrap_or(false);
        let gap = next_s.map(|ns| ns - w.end > 0.55).unwrap_or(false);
        cur.push(w);
        if cur.len() >= per_group || (ends_punct && cur.len() >= 2) || gap {
            let s = cur.first().unwrap().start;
            let e = cur.last().unwrap().end;
            groups.push(CaptionGroup {
                words: std::mem::take(&mut cur),
                start: s,
                end: e,
            });
        }
    }
    if !cur.is_empty() {
        let s = cur.first().unwrap().start;
        let e = cur.last().unwrap().end;
        groups.push(CaptionGroup {
            words: cur,
            start: s,
            end: e,
        });
    }
    groups
}

fn build_srt(groups: &[CaptionGroup]) -> String {
    let fmt_ts = |s: f64| -> String {
        let ms_total = (s.max(0.0) * 1000.0).round() as u64;
        let h = ms_total / 3_600_000;
        let m = (ms_total % 3_600_000) / 60_000;
        let sec = (ms_total % 60_000) / 1000;
        let ms = ms_total % 1000;
        format!("{:02}:{:02}:{:02},{:03}", h, m, sec, ms)
    };
    let mut out = String::new();
    for (i, g) in groups.iter().enumerate() {
        let line = g
            .words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            fmt_ts(g.start),
            fmt_ts(g.end),
            line
        ));
    }
    out
}

/* ---------- Pure Rust Cyrillic Caption & Hook Banner Rasterizer ---------- */

fn blend_px(img: &mut RgbaImage, x: i32, y: i32, color: [u8; 3], alpha: f32) {
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 || alpha <= 0.002 {
        return;
    }
    let px = img.get_pixel_mut(x as u32, y as u32);
    let sa = alpha.clamp(0.0, 1.0);
    let da = px[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.001 {
        return;
    }
    let mix = |sc: u8, dc: u8| -> u8 {
        ((sc as f32 * sa + dc as f32 * da * (1.0 - sa)) / out_a)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    *px = Rgba([
        mix(color[0], px[0]),
        mix(color[1], px[1]),
        mix(color[2], px[2]),
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]);
}

fn fill_rounded_rect(
    img: &mut RgbaImage,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    r: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let ix0 = x0.floor().max(0.0) as i32;
    let iy0 = y0.floor().max(0.0) as i32;
    let ix1 = (x0 + w).ceil().min(img.width() as f32) as i32;
    let iy1 = (y0 + h).ceil().min(img.height() as f32) as i32;
    for y in iy0..iy1 {
        let py = y as f32 + 0.5;
        for x in ix0..ix1 {
            let px = x as f32 + 0.5;
            let cx = if px < x0 + r {
                x0 + r
            } else if px > x0 + w - r {
                x0 + w - r
            } else {
                px
            };
            let cy = if py < y0 + r {
                y0 + r
            } else if py > y0 + h - r {
                y0 + h - r
            } else {
                py
            };
            let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            if dist <= r + 0.5 {
                let edge = (r + 0.5 - dist).clamp(0.0, 1.0);
                blend_px(img, x, y, color, alpha * edge);
            }
        }
    }
}

fn measure_text(font: &FontRef, text: &str, px: f32) -> f32 {
    let scaled = font.as_scaled(PxScale::from(px));
    let mut w = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            w += scaled.kern(p, gid);
        }
        w += scaled.h_advance(gid);
        prev = Some(gid);
    }
    w
}

fn draw_text_plain(
    img: &mut RgbaImage,
    font: &FontRef,
    text: &str,
    x_start: f32,
    baseline_y: f32,
    px: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let scaled = font.as_scaled(PxScale::from(px));
    let mut pen_x = x_start;
    let mut prev = None;
    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let glyph =
            gid.with_scale_and_position(PxScale::from(px), ab_glyph::point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bb = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let tx = bb.min.x as i32 + gx as i32;
                let ty = bb.min.y as i32 + gy as i32;
                blend_px(img, tx, ty, color, cov * alpha);
            });
        }
        pen_x += scaled.h_advance(gid);
        prev = Some(gid);
    }
}

/// Renders crisp, smooth vector-style stroked text with true rounded corners (`lineJoin: round`)
/// and a soft blurred drop shadow by rasterizing the glyph alpha mask once and applying a
/// sub-pixel circular dilation + separable box-blur shadow (zero blocky corners!).
fn draw_text_stroked(
    img: &mut RgbaImage,
    font: &FontRef,
    text: &str,
    x_start: f32,
    baseline_y: f32,
    px: f32,
    fill: [u8; 3],
    stroke_r: i32,
) {
    if stroke_r <= 0 {
        draw_text_plain(img, font, text, x_start, baseline_y + (px * 0.06), px, [0, 0, 0], 0.45);
        draw_text_plain(img, font, text, x_start, baseline_y, px, fill, 1.0);
        return;
    }

    let scaled = font.as_scaled(PxScale::from(px));
    let mut pen_x = x_start;
    let mut prev = None;
    let mut glyphs = Vec::new();
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let glyph =
            gid.with_scale_and_position(PxScale::from(px), ab_glyph::point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bb = outlined.px_bounds();
            min_x = min_x.min(bb.min.x.floor() as i32);
            min_y = min_y.min(bb.min.y.floor() as i32);
            max_x = max_x.max(bb.max.x.ceil() as i32);
            max_y = max_y.max(bb.max.y.ceil() as i32);
            glyphs.push(outlined);
        }
        pen_x += scaled.h_advance(gid);
        prev = Some(gid);
    }
    if glyphs.is_empty() || max_x <= min_x || max_y <= min_y {
        return;
    }

    let r = stroke_r.clamp(1, 14);
    let sh_blur = ((px * 0.065).round() as i32).clamp(2, 8);
    let sh_dy = ((px * 0.075).round() as i32).clamp(2, 10);
    let pad = r + sh_blur + sh_dy + 2;

    let ox = min_x - pad;
    let oy = min_y - pad;
    let bw = (max_x - min_x + pad * 2) as usize;
    let bh = (max_y - min_y + pad * 2) as usize;

    // 1. Rasterize glyph alpha coverage once into local buffer
    let mut glyph_a = vec![0.0f32; bw * bh];
    for g in &glyphs {
        let bb = g.px_bounds();
        let bx = bb.min.x as i32;
        let by = bb.min.y as i32;
        g.draw(|gx, gy, cov| {
            let lx = bx + gx as i32 - ox;
            let ly = by + gy as i32 - oy;
            if lx >= 0 && ly >= 0 && (lx as usize) < bw && (ly as usize) < bh {
                let idx = (ly as usize) * bw + (lx as usize);
                if cov > glyph_a[idx] {
                    glyph_a[idx] = cov;
                }
            }
        });
    }

    // 2. Smooth circular anti-aliased dilation (true rounded corners on every letter!)
    let rf = r as f32;
    let mut disk: Vec<(i32, i32, f32)> = Vec::new();
    let ri = r + 1;
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d <= rf + 0.75 {
                let edge_w = (rf + 0.75 - d).clamp(0.0, 1.0);
                disk.push((dx, dy, edge_w));
            }
        }
    }

    let mut stroke_a = vec![0.0f32; bw * bh];
    for y in 0..bh {
        let row = y * bw;
        for x in 0..bw {
            let a = glyph_a[row + x];
            if a <= 0.01 {
                continue;
            }
            for &(dx, dy, ew) in &disk {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx >= 0 && ny >= 0 && (nx as usize) < bw && (ny as usize) < bh {
                    let v = (a * ew).min(1.0);
                    let ni = (ny as usize) * bw + (nx as usize);
                    if v > stroke_a[ni] {
                        stroke_a[ni] = v;
                    }
                }
            }
        }
    }

    // 3. Soft 2-pass separable box blur over stroke mask for natural drop shadow
    let mut tmp = vec![0.0f32; bw * bh];
    let mut shadow_a = vec![0.0f32; bw * bh];
    let br = sh_blur as usize;
    let win = (br * 2 + 1) as f32;
    for y in 0..bh {
        let row = y * bw;
        for x in 0..bw {
            let mut sum = 0.0f32;
            let x0 = x.saturating_sub(br);
            let x1 = (x + br).min(bw - 1);
            for xx in x0..=x1 {
                sum += stroke_a[row + xx];
            }
            tmp[row + x] = sum / win;
        }
    }
    for y in 0..bh {
        let row = y * bw;
        let y0 = y.saturating_sub(br);
        let y1 = (y + br).min(bh - 1);
        for x in 0..bw {
            let mut sum = 0.0f32;
            for yy in y0..=y1 {
                sum += tmp[yy * bw + x];
            }
            shadow_a[row + x] = sum / win;
        }
    }

    // 4. Composite: soft drop shadow -> smooth rounded black outline -> crisp glyph fill
    for y in 0..bh {
        let row = y * bw;
        let iy = oy + y as i32;
        for x in 0..bw {
            let sa = shadow_a[row + x];
            if sa > 0.01 {
                blend_px(img, ox + x as i32, iy + sh_dy, [0, 0, 0], sa * 0.45);
            }
        }
    }
    for y in 0..bh {
        let row = y * bw;
        let iy = oy + y as i32;
        for x in 0..bw {
            let oa = stroke_a[row + x];
            if oa > 0.01 {
                blend_px(img, ox + x as i32, iy, [0, 0, 0], oa * 0.96);
            }
        }
    }
    for y in 0..bh {
        let row = y * bw;
        let iy = oy + y as i32;
        for x in 0..bw {
            let ga = glyph_a[row + x];
            if ga > 0.005 {
                blend_px(img, ox + x as i32, iy, fill, ga);
            }
        }
    }
}

fn wrap_lines(font: &FontRef, text: &str, px: f32, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for w in text.split_whitespace() {
        let cand = if cur.is_empty() {
            w.to_string()
        } else {
            format!("{} {}", cur, w)
        };
        if measure_text(font, &cand, px) > max_w && !cur.is_empty() {
            lines.push(cur);
            cur = w.to_string();
        } else {
            cur = cand;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn draw_hook_banner(
    img: &mut RgbaImage,
    font: &FontRef,
    hook_text: &str,
    w: u32,
    h: u32,
    accent: [u8; 3],
) {
    let upper = hook_text.to_uppercase();
    let mut px = (w as f32) * 0.056;
    let max_w = (w as f32) * 0.76;
    let lines = wrap_lines(font, &upper, px, max_w);
    if lines.is_empty() {
        return;
    }
    let widest = lines
        .iter()
        .map(|l| measure_text(font, l, px))
        .fold(0.0f32, f32::max);
    if widest > max_w {
        px *= max_w / widest;
    }
    let final_widest = lines
        .iter()
        .map(|l| measure_text(font, l, px))
        .fold(0.0f32, f32::max);

    let lh = px * 1.18;
    let pad_x = px * 0.7;
    let pad_y = px * 0.45;
    let box_w = final_widest + pad_x * 2.0;
    let box_h = lines.len() as f32 * lh + pad_y * 2.0;
    let x0 = ((w as f32) - box_w) * 0.5;
    let y0 = (h as f32) * 0.135;

    fill_rounded_rect(img, x0 + 4.0, y0 + 8.0, box_w, box_h, px * 0.36, [0, 0, 0], 0.35);
    fill_rounded_rect(img, x0, y0, box_w, box_h, px * 0.36, [251, 241, 224], 0.98);
    fill_rounded_rect(
        img,
        x0 + px * 0.15,
        y0 + box_h - px * 0.20,
        box_w - px * 0.30,
        px * 0.16,
        px * 0.08,
        accent,
        1.0,
    );

    let scaled = font.as_scaled(PxScale::from(px));
    let asc = scaled.ascent();
    for (i, line) in lines.iter().enumerate() {
        let lw = measure_text(font, line, px);
        let lx = ((w as f32) - lw) * 0.5;
        let ly = y0 + pad_y + (i as f32) * lh + asc * 0.92;
        draw_text_plain(img, font, line, lx, ly, px, [28, 12, 14], 1.0);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_caption_group(
    img: &mut RgbaImage,
    font: &FontRef,
    group: &CaptionGroup,
    active_word_idx: Option<usize>,
    w: u32,
    h: u32,
    hi: [u8; 3],
    hi2: [u8; 3],
    preset: CaptionPreset,
    y_ratio: f32,
) {
    let mut px = (w as f32) * 0.074 * preset.scale_factor;
    let max_w = (w as f32) * 0.80;
    let words_txt: Vec<String> = group
        .words
        .iter()
        .map(|wd| {
            if preset.upper {
                wd.text.to_uppercase()
            } else {
                wd.text.clone()
            }
        })
        .collect();
    let pop_pad = if preset.active_pop > 1.01 { px * 0.12 } else { 0.0 };
    let space = measure_text(font, " ", px).max(px * 0.30) + pop_pad;

    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut cur = Vec::new();
    let mut lw = 0.0f32;
    for (idx, txt) in words_txt.iter().enumerate() {
        let mw = measure_text(font, txt, px);
        if lw + mw > max_w && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            lw = 0.0;
        }
        cur.push(idx);
        lw += mw + space;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }

    let widest = lines
        .iter()
        .map(|idxs| {
            let sum: f32 = idxs
                .iter()
                .map(|&i| measure_text(font, &words_txt[i], px))
                .sum();
            sum + space * (idxs.len().saturating_sub(1) as f32)
        })
        .fold(0.0f32, f32::max);
    if widest > max_w && widest > 1.0 {
        px *= max_w / widest;
    }

    let pop_pad = if preset.active_pop > 1.01 { px * 0.12 } else { 0.0 };
    let space = measure_text(font, " ", px).max(px * 0.30) + pop_pad;
    let lh = px * 1.24;
    let cy = (h as f32) * y_ratio;
    let scaled = font.as_scaled(PxScale::from(px));
    let asc = scaled.ascent();
    let stroke_r = if preset.pill_bg {
        0
    } else {
        ((px * 0.095).round() as i32).clamp(3, 10)
    };

    let total_h = lines.len() as f32 * lh;
    let start_y = cy - total_h * 0.5;

    if preset.pill_bg {
        let bw = (widest.min(max_w) + px * 1.1).min(w as f32 * 0.90);
        let bh = total_h + px * 0.65;
        fill_rounded_rect(
            img,
            ((w as f32) - bw) * 0.5,
            start_y - px * 0.25,
            bw,
            bh,
            px * 0.35,
            [18, 12, 13],
            0.72,
        );
    }

    let mut kw_alt = 0usize;
    for (li, idxs) in lines.iter().enumerate() {
        let line_w: f32 = idxs
            .iter()
            .map(|&i| measure_text(font, &words_txt[i], px))
            .sum::<f32>()
            + space * (idxs.len().saturating_sub(1) as f32);
        let mut x = ((w as f32) - line_w) * 0.5;
        let baseline_y = start_y + (li as f32) * lh + asc * 0.92;

        for &wi in idxs {
            let txt = &words_txt[wi];
            let mw = measure_text(font, txt, px);
            let is_active = active_word_idx == Some(wi);
            let is_spoken = active_word_idx.map(|a| wi <= a).unwrap_or(false);
            let is_kw = group.words[wi].is_kw;

            let mut fill = [255, 255, 255];
            if preset.karaoke_fill && is_spoken {
                fill = hi;
            } else if is_active {
                fill = hi;
            }
            if is_kw {
                fill = if kw_alt % 2 == 1 { hi } else { hi2 };
                kw_alt += 1;
            }

            if preset.box_active && is_active {
                let pad = px * 0.18;
                fill_rounded_rect(
                    img,
                    x - pad,
                    baseline_y - asc - pad * 0.45,
                    mw + pad * 2.0,
                    px * 1.15,
                    px * 0.18,
                    if is_kw { hi2 } else { hi },
                    0.96,
                );
                draw_text_plain(img, font, txt, x, baseline_y, px, [14, 14, 14], 1.0);
            } else if is_active && preset.active_pop > 1.01 {
                // Pop the currently spoken word larger & centered around its slot (matches web app Hustle/Pop!)
                let pop_px = px * preset.active_pop;
                let pop_mw = measure_text(font, txt, pop_px);
                let pop_x = x - (pop_mw - mw) * 0.5;
                let pop_y = baseline_y + (pop_px - px) * 0.25;
                let pop_stroke = ((pop_px * 0.105).round() as i32).clamp(4, 11);
                draw_text_stroked(img, font, txt, pop_x, pop_y, pop_px, fill, pop_stroke);
            } else {
                draw_text_stroked(img, font, txt, x, baseline_y, px, fill, stroke_r);
            }
            x += mw + space;
        }
    }
}

fn load_font_bytes(web_root: &Path, kind: FontKind) -> Result<Vec<u8>> {
    let primary = match kind {
        FontKind::Montserrat => "fonts/Montserrat-Black.ttf",
        FontKind::Oswald => "fonts/Oswald-Bold.ttf",
        FontKind::Russo => "fonts/RussoOne-Regular.ttf",
        FontKind::Inter => "fonts/PTSans-Bold.ttf",
    };
    let candidates = [
        web_root.join(primary),
        web_root.join("fonts/Inter-Bold.ttf"),
        web_root.join("fonts/Montserrat-Black.ttf"),
        PathBuf::from("/System/Library/Fonts/Supplemental/Arial Bold.ttf"),
    ];
    for c in candidates {
        if c.exists() {
            return std::fs::read(&c).with_context(|| format!("Reading font {}", c.display()));
        }
    }
    bail!("No Cyrillic TTF font found in {}/fonts/", web_root.display());
}

/// Builds the FFmpeg video reframing filtergraph for fill / gaming / split / fit layouts.
fn build_layout_filter(
    layout: &str,
    in_label: &str,
    out_label: &str,
    out_w: u32,
    out_h: u32,
    center_x: f64,
    cam_box: Option<&CamBox>,
) -> String {
    match layout {
        "gaming" => {
            let cb = cam_box.cloned().unwrap_or(CamBox {
                x: 0.72,
                y: 0.02,
                w: 0.26,
                h: 0.26,
                split: 38.0,
            });
            let top_h = (((out_h as f64) * (cb.split.clamp(22.0, 55.0) / 100.0)).round() as u32) & !1;
            let bot_h = out_h.saturating_sub(top_h);
            format!(
                "[{in_l}]split=2[gcam][ggame];\
                 [gcam]crop=iw*{cw:.4}:ih*{ch:.4}:iw*{cx:.4}:ih*{cy:.4},scale={w}:{th}:force_original_aspect_ratio=increase,crop={w}:{th}[top];\
                 [ggame]scale={w}:{bh}:force_original_aspect_ratio=increase,crop={w}:{bh}[bot];\
                 [top][bot]vstack=inputs=2,drawbox=x=0:y={dy}:w={w}:h=6:color=0x8e1b24@0.95:t=fill[{out_l}]",
                in_l = in_label,
                cw = cb.w.clamp(0.08, 0.95),
                ch = cb.h.clamp(0.08, 0.95),
                cx = cb.x.clamp(0.0, 0.92),
                cy = cb.y.clamp(0.0, 0.92),
                w = out_w,
                th = top_h,
                bh = bot_h,
                dy = top_h.saturating_sub(3),
                out_l = out_label,
            )
        }
        "split" => {
            let half_h = (out_h / 2) & !1;
            format!(
                "[{in_l}]split=2[sl][sr];\
                 [sl]crop=iw*0.5:ih:0:0,scale={w}:{hh}:force_original_aspect_ratio=increase,crop={w}:{hh}[top];\
                 [sr]crop=iw*0.5:ih:iw*0.5:0,scale={w}:{hh}:force_original_aspect_ratio=increase,crop={w}:{hh}[bot];\
                 [top][bot]vstack=inputs=2,drawbox=x=0:y={dy}:w={w}:h=6:color=0x8e1b24@0.95:t=fill[{out_l}]",
                in_l = in_label,
                w = out_w,
                hh = half_h,
                dy = half_h.saturating_sub(3),
                out_l = out_label,
            )
        }
        "fit" => {
            // Fast 1/16th-resolution cinema blur (270x480 -> gblur -> bilinear upscale): visually identical & ~8x faster!
            let bw = ((out_w / 4).max(160)) & !1;
            let bh = ((out_h / 4).max(160)) & !1;
            format!(
                "[{in_l}]split=2[fbg][ffg];\
                 [fbg]scale={bw}:{bh}:force_original_aspect_ratio=increase,crop={bw}:{bh},gblur=sigma=7,scale={w}:{h}:flags=bilinear,eq=brightness=-0.18[bgb];\
                 [ffg]scale={w}:{h}:force_original_aspect_ratio=decrease[fgb];\
                 [bgb][fgb]overlay=(W-w)/2:(H-h)/2,setsar=1[{out_l}]",
                in_l = in_label,
                bw = bw,
                bh = bh,
                w = out_w,
                h = out_h,
                out_l = out_label,
            )
        }
        _ => {
            format!(
                "[{in_l}]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}:(iw-{w})*{cx:.3}:(ih-{h})*0.42,setsar=1[{out_l}]",
                in_l = in_label,
                w = out_w,
                h = out_h,
                cx = center_x,
                out_l = out_label,
            )
        }
    }
}

#[derive(Debug, Clone)]
struct RenderShot {
    a: f64,
    b: f64,
    speed: f64,
    layout: String, // "fill" | "fit"
    x0: f64,
    x1: f64,
    cy: f64,
}

fn intersect_segs_with_vision(segs: &[KeepSeg], shots: &[VisionShotPlan]) -> Vec<RenderShot> {
    if shots.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for seg in segs {
        let mut cursor = seg.a;
        for sh in shots {
            let a = seg.a.max(sh.start);
            let b = seg.b.min(sh.end);
            if b <= a + 0.08 {
                continue;
            }
            if a > cursor + 0.08 {
                out.push(RenderShot {
                    a: cursor,
                    b: a,
                    speed: seg.speed,
                    layout: "fill".into(),
                    x0: 0.5,
                    x1: 0.5,
                    cy: 0.42,
                });
            }
            // Extract smooth start/end focus within this shot (enables gentle B-roll content tracking!)
            let in_pts: Vec<_> = sh
                .track
                .iter()
                .filter(|p| p.t >= a - 0.5 && p.t <= b + 0.5)
                .collect();
            let (x0, x1) = if in_pts.len() >= 3 && sh.layout == "fill" {
                let first_x = in_pts.first().unwrap().x.clamp(0.15, 0.85);
                let last_x = in_pts.last().unwrap().x.clamp(0.15, 0.85);
                if (last_x - first_x).abs() >= 0.06 {
                    (first_x, last_x)
                } else {
                    (sh.cx.clamp(0.15, 0.85), sh.cx.clamp(0.15, 0.85))
                }
            } else {
                (sh.cx.clamp(0.15, 0.85), sh.cx.clamp(0.15, 0.85))
            };
            out.push(RenderShot {
                a,
                b,
                speed: seg.speed,
                layout: sh.layout.clone(),
                x0,
                x1,
                cy: sh.cy.clamp(0.25, 0.62),
            });
            cursor = b;
        }
        if seg.b > cursor + 0.08 {
            out.push(RenderShot {
                a: cursor,
                b: seg.b,
                speed: seg.speed,
                layout: "fill".into(),
                x0: 0.5,
                x1: 0.5,
                cy: 0.42,
            });
        }
    }
    out
}

/// Renders a single clip directly in Rust + Apple Silicon VideoToolbox (no browser required!).
pub async fn quick_export_clip(
    project_id: &str,
    clip_id: &str,
    web_root: &Path,
    opts: &QuickExportOpts,
) -> Result<QuickExportResult> {
    let t0 = std::time::Instant::now();
    ensure_dirs()?;
    let proj = load_project(project_id)?;
    let clip = proj
        .clips
        .iter()
        .find(|c| c["id"].as_str() == Some(clip_id))
        .ok_or_else(|| anyhow!("Clip '{}' not found in project '{}'", clip_id, project_id))?
        .clone();

    let mut segs = extract_keep_segs(&clip);
    if segs.is_empty() {
        bail!("Clip '{}' has no valid kept segments", clip_id);
    }

    // Resolve audio mode ("voice" | "cinema" | "raw")
    let audio_mode = if let Some(ref m) = opts.audio_mode {
        m.to_lowercase()
    } else if clip["o"]["studioSound"].as_bool() == Some(false) || !opts.studio_sound {
        "cinema".to_string()
    } else {
        "voice".to_string()
    };

    // Conservatively tighten long dead silences (> 0.78s) when in voice mode + tighten_pauses enabled
    let should_tighten = opts.tighten_pauses
        && audio_mode == "voice"
        && !proj.segments.is_empty()
        && !proj.silences.is_empty();
    if should_tighten {
        let tightened = tighten_segs_around_silences(segs.clone(), &proj.silences);
        if !tightened.is_empty() {
            segs = tightened;
        }
    }

    let first_a = segs.first().unwrap().a;
    let last_b = segs.last().unwrap().b;
    let dur: f64 = segs.iter().map(|s| (s.b - s.a) / s.speed).sum();
    let multi_cut = segs.len() > 1 || (segs[0].speed - 1.0).abs() > 0.01;

    let title = clip["title"].as_str().unwrap_or("clip").to_string();
    let hook_text = clip["hookText"].as_str().unwrap_or(&title).to_string();

    // Resolve layout ("smart" | "fill" | "gaming" | "split" | "fit")
    // Default "auto" uses Apple Vision per-shot fill<->fit switching + face/B-roll saliency tracking on 9:16!
    let clip_layout = clip["o"]["layout"].as_str().unwrap_or("auto");
    let resolved_layout = if opts.layout != "auto" {
        opts.layout.as_str()
    } else if clip_layout != "auto" {
        clip_layout
    } else if opts.cam_box.is_some() || clip["o"]["camBox"].is_object() {
        "gaming"
    } else if opts.aspect == "9:16" {
        "smart"
    } else {
        "fill"
    };

    let mut vision_shots: Vec<RenderShot> = Vec::new();
    if resolved_layout == "smart" {
        if let Ok(vis) = analyze_clip_vision(
            Path::new(&proj.video_path),
            first_a,
            last_b,
            &proj.scene_cuts,
        )
        .await
        {
            vision_shots = intersect_segs_with_vision(&segs, &vis.shots);
        }
    }
    let effective_layout_label = if !vision_shots.is_empty() {
        let has_fit = vision_shots.iter().any(|s| s.layout == "fit");
        let has_fill = vision_shots.iter().any(|s| s.layout == "fill");
        if has_fit && has_fill {
            "smart(fill+fit)"
        } else if has_fit {
            "fit"
        } else {
            "smart(tracked)"
        }
    } else if resolved_layout == "smart" {
        "fill"
    } else {
        resolved_layout
    };

    // Resolve camBox from opts or saved clip metadata
    let effective_cam: Option<CamBox> = opts.cam_box.clone().or_else(|| {
        let cb = &clip["o"]["camBox"];
        if cb.is_object() {
            Some(CamBox {
                x: cb["x"].as_f64().unwrap_or(0.72),
                y: cb["y"].as_f64().unwrap_or(0.02),
                w: cb["w"].as_f64().unwrap_or(0.26),
                h: cb["h"].as_f64().unwrap_or(0.26),
                split: clip["o"]["camSplit"].as_f64().unwrap_or(38.0),
            })
        } else {
            None
        }
    });

    let style_name = opts
        .caption_style
        .as_deref()
        .or_else(|| clip["o"]["tpl"].as_str())
        .unwrap_or("hustle");
    let preset = preset_for(style_name);
    let hi = parse_hex_color(clip["o"]["hi"].as_str().unwrap_or("#ffd600"), [255, 214, 0]);
    let hi2 = parse_hex_color(clip["o"]["hi2"].as_str().unwrap_or("#2bff88"), [43, 255, 136]);

    let (out_w, out_h): (u32, u32) = match opts.aspect.as_str() {
        "1:1" => (1080, 1080),
        "16:9" => (1920, 1080),
        _ => (1080, 1920),
    };

    let words = collect_clip_words(&proj, &clip, &segs);
    let groups = group_words(words, preset.per_group);

    let out_dir = exports_dir();
    let stem = sanitize_filename(&title);
    let mp4_path = unique_path(&out_dir, &stem, "mp4");
    let srt_path = if opts.write_srt && !groups.is_empty() {
        let p = mp4_path.with_extension("srt");
        let srt = format!("\u{feff}{}", build_srt(&groups));
        tokio::fs::write(&p, srt.as_bytes()).await?;
        Some(p)
    } else {
        None
    };

    let tmp_dir = std::env::temp_dir().join(format!("cm_qexp_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir)?;

    let has_caps = opts.burn_captions && !groups.is_empty();
    let use_overlay = has_caps || opts.burn_hook;
    let concat_path = tmp_dir.join("overlay.ffconcat");

    // Position captions cleanly at the divider for split/gaming layouts, or 68% safe zone for fill
    let caption_y_ratio: f32 = match resolved_layout {
        "split" => 0.50,
        "gaming" => (effective_cam.as_ref().map(|c| c.split).unwrap_or(38.0) as f32 / 100.0) + 0.04,
        _ => 0.68,
    };

    if use_overlay {
        let cap_font_bytes = load_font_bytes(web_root, preset.font_kind)?;
        let hook_font_bytes = load_font_bytes(web_root, FontKind::Oswald)?;
        let hook_str = if opts.burn_hook { Some(hook_text.clone()) } else { None };
        let tmp_clone = tmp_dir.clone();
        let concat_clone = concat_path.clone();

        tokio::task::spawn_blocking(move || -> Result<()> {
            let cap_font = FontRef::try_from_slice(&cap_font_bytes)
                .map_err(|e| anyhow!("Invalid caption font: {:?}", e))?;
            let hook_font = FontRef::try_from_slice(&hook_font_bytes)
                .map_err(|e| anyhow!("Invalid hook font: {:?}", e))?;

            let mut cuts: Vec<f64> = vec![0.0, dur];
            if hook_str.is_some() && 3.0 < dur {
                cuts.push(3.0);
            }
            if has_caps {
                for g in &groups {
                    cuts.push(g.start.clamp(0.0, dur));
                    cuts.push((g.end + 0.35).min(dur));
                    for w in &g.words {
                        cuts.push(w.start.clamp(0.0, dur));
                        cuts.push(w.end.clamp(0.0, dur));
                    }
                }
            }
            cuts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut uniq: Vec<f64> = Vec::new();
            for t in cuts {
                if uniq.last().map(|&p| t - p > 0.035).unwrap_or(true) {
                    uniq.push(t);
                }
            }
            if uniq.last().map(|&p| (dur - p).abs() > 0.01).unwrap_or(true) {
                uniq.push(dur);
            }

            let n_frames = uniq.len().saturating_sub(1);
            let mut entries: Vec<(usize, String, f64, f64)> = Vec::with_capacity(n_frames);
            for idx in 0..n_frames {
                let t0 = uniq[idx];
                let t1 = uniq[idx + 1];
                let dt = (t1 - t0).max(0.034);
                let tm = (t0 + t1) * 0.5;
                entries.push((idx, format!("ov_{:04}.png", idx), dt, tm));
            }

            // Render & PNG-encode caption frames in parallel across M-series Performance cores (~5x faster!)
            let n_workers = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 6))
                .unwrap_or(4);
            let chunk_size = (entries.len() + n_workers - 1) / n_workers;
            let err_slot = std::sync::Mutex::new(None::<String>);
            std::thread::scope(|scope| {
                for chunk in entries.chunks(chunk_size.max(1)) {
                    let cap_f = &cap_font;
                    let hook_f = &hook_font;
                    let hook_s = &hook_str;
                    let grps = &groups;
                    let tmp_d = &tmp_clone;
                    let err_m = &err_slot;
                    scope.spawn(move || {
                        for (idx, fname, _dt, tm) in chunk {
                            let _ = idx;
                            let mut img = RgbaImage::new(out_w, out_h);
                            if let Some(ref ht) = hook_s {
                                if *tm < 3.0 {
                                    draw_hook_banner(&mut img, hook_f, ht, out_w, out_h, [142, 27, 36]);
                                }
                            }
                            if has_caps {
                                // Switch cleanly to the next group at its exact start time (never let previous group linger +0.35s over it!)
                                let active_grp = grps.iter().enumerate().find(|(gi, g)| {
                                    let next_s = grps.get(gi + 1).map(|n| n.start).unwrap_or(g.end + 0.45);
                                    let win_end = (g.end + 0.35).min(next_s);
                                    *tm >= g.start && *tm < win_end
                                }).map(|(_, g)| g);
                                if let Some(g) = active_grp {
                                    // Highlight the exact word being spoken right now (or hold last spoken word until next starts)
                                    let active = g
                                        .words
                                        .iter()
                                        .enumerate()
                                        .rev()
                                        .find(|(_, w)| *tm >= w.start - 0.015)
                                        .map(|(i, _)| i);
                                    draw_caption_group(
                                        &mut img,
                                        cap_f,
                                        g,
                                        active,
                                        out_w,
                                        out_h,
                                        hi,
                                        hi2,
                                        preset,
                                        caption_y_ratio,
                                    );
                                }
                            }
                            let fpath = tmp_d.join(fname);
                            if let Err(e) = img.save(&fpath) {
                                if let Ok(mut g) = err_m.lock() {
                                    *g = Some(e.to_string());
                                }
                                break;
                            }
                        }
                    });
                }
            });
            if let Some(err_msg) = err_slot.into_inner().unwrap_or(None) {
                bail!("Overlay PNG write failed: {}", err_msg);
            }

            let mut concat_txt = String::from("ffconcat version 1.0\n");
            for (_, fname, dt, _) in &entries {
                concat_txt.push_str(&format!("file '{}'\nduration {:.4}\n", fname, dt));
            }
            if let Some((_, last, _, _)) = entries.last() {
                concat_txt.push_str(&format!("file '{}'\n", last));
            }
            std::fs::write(&concat_clone, concat_txt)?;
            Ok(())
        })
        .await??;
    }

    let center_x = clip["track"]
        .as_array()
        .and_then(|arr| {
            if arr.is_empty() {
                None
            } else {
                let sum: f64 = arr.iter().filter_map(|p| p["x"].as_f64()).sum();
                Some((sum / arr.len() as f64).clamp(0.2, 0.8))
            }
        })
        .unwrap_or(0.5);

    let wm_path = web_root.join("icons/clipityclopity-watermark.png");
    let use_wm = opts.watermark && wm_path.exists();

    let ffmpeg = resolve_bin("ffmpeg");
    let mut cmd = Command::new(ffmpeg);
    let span_dur = (last_b - first_a).max(0.2);
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-hwaccel",
        "videotoolbox",
        "-ss",
        &format!("{:.3}", first_a),
        "-t",
        &format!("{:.3}", span_dur),
        "-i",
        &proj.video_path,
    ]);

    let mut next_input_idx = 1usize;
    let ov_idx = if use_overlay {
        cmd.args(["-f", "concat", "-safe", "0", "-i"])
            .arg(&concat_path);
        let idx = next_input_idx;
        next_input_idx += 1;
        Some(idx)
    } else {
        None
    };
    let wm_idx = if use_wm {
        cmd.arg("-i").arg(&wm_path);
        let idx = next_input_idx;
        Some(idx)
    } else {
        None
    };

    let audio_filter = match audio_mode.as_str() {
        "voice" => Some(STUDIO_SOUND_FILTER),
        "cinema" => Some(CINEMA_SOUND_FILTER),
        _ => None,
    };

    let mut fc = String::new();
    let use_vision_shots = !vision_shots.is_empty();

    // 1. Build video stream: either per-shot Apple Vision fill<->fit + B-roll camera tracking,
    //    or single-layout reframing across segs.
    if use_vision_shots {
        let bw = ((out_w / 4).max(160)) & !1;
        let bh = ((out_h / 4).max(160)) & !1;
        let mut v_concat = String::new();
        for (k, sh) in vision_shots.iter().enumerate() {
            let ra = (sh.a - first_a).max(0.0);
            let rb = (sh.b - first_a).max(ra + 0.05);
            let sdur = ((rb - ra) / sh.speed).max(0.05);
            let speed_v = if (sh.speed - 1.0).abs() > 0.01 {
                format!("*(1/{:.4})", sh.speed)
            } else {
                String::new()
            };
            fc.push_str(&format!(
                "[0:v]trim=start={:.3}:end={:.3},setpts=(PTS-STARTPTS){}[vs{}];",
                ra, rb, speed_v, k
            ));
            if sh.layout == "fit" {
                fc.push_str(&format!(
                    "[vs{k}]split=2[fb{k}][ff{k}];\
                     [fb{k}]scale={bw}:{bh}:force_original_aspect_ratio=increase,crop={bw}:{bh},gblur=sigma=7,scale={w}:{h}:flags=bilinear,eq=brightness=-0.18[bb{k}];\
                     [ff{k}]scale={w}:{h}:force_original_aspect_ratio=decrease[fg{k}];\
                     [bb{k}][fg{k}]overlay=(W-w)/2:(H-h)/2,setsar=1[vr{k}];",
                    k = k, bw = bw, bh = bh, w = out_w, h = out_h
                ));
            } else {
                let dx = sh.x1 - sh.x0;
                if dx.abs() >= 0.06 && sdur >= 1.1 {
                    // Smooth content-aware B-roll / subject camera pan across the shot!
                    fc.push_str(&format!(
                        "[vs{k}]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}:x='(iw-{w})*min(max({x0:.4}+({dx:.4})*(t/{sdur:.3}),0),1)':y='(ih-{h})*{cy:.3}',setsar=1[vr{k}];",
                        k = k, w = out_w, h = out_h, x0 = sh.x0, dx = dx, sdur = sdur, cy = sh.cy
                    ));
                } else {
                    fc.push_str(&format!(
                        "[vs{k}]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}:(iw-{w})*{x0:.4}:(ih-{h})*{cy:.3},setsar=1[vr{k}];",
                        k = k, w = out_w, h = out_h, x0 = sh.x0, cy = sh.cy
                    ));
                }
            }
            v_concat.push_str(&format!("[vr{}]", k));
        }
        if vision_shots.len() == 1 {
            fc.push_str("[vr0]null[vlay];");
        } else {
            fc.push_str(&format!(
                "{}concat=n={}:v=1:a=0[vlay];",
                v_concat,
                vision_shots.len()
            ));
        }

        // Audio stays 100% continuous on segs (zero audio cuts on visual shot switches!)
        if multi_cut {
            let mut a_concat = String::new();
            for (k, s) in segs.iter().enumerate() {
                let ra = (s.a - first_a).max(0.0);
                let rb = (s.b - first_a).max(ra + 0.05);
                let sdur = (rb - ra) / s.speed;
                let fade_out_st = (sdur - 0.010).max(0.0);
                let speed_a = if (s.speed - 1.0).abs() > 0.01 {
                    format!(",atempo={:.4}", s.speed.clamp(0.5, 2.0))
                } else {
                    String::new()
                };
                fc.push_str(&format!(
                    "[0:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS{},afade=t=in:d=0.010,afade=t=out:st={:.3}:d=0.010[a{}];",
                    ra, rb, speed_a, fade_out_st, k
                ));
                a_concat.push_str(&format!("[a{}]", k));
            }
            fc.push_str(&format!("{}concat=n={}:v=0:a=1[acat];", a_concat, segs.len()));
        }
    } else if multi_cut {
        let mut concat_inputs = String::new();
        for (k, s) in segs.iter().enumerate() {
            let ra = (s.a - first_a).max(0.0);
            let rb = (s.b - first_a).max(ra + 0.05);
            let sdur = (rb - ra) / s.speed;
            let fade_out_st = (sdur - 0.010).max(0.0);
            let speed_v = if (s.speed - 1.0).abs() > 0.01 {
                format!("*(1/{:.4})", s.speed)
            } else {
                String::new()
            };
            let speed_a = if (s.speed - 1.0).abs() > 0.01 {
                format!(",atempo={:.4}", s.speed.clamp(0.5, 2.0))
            } else {
                String::new()
            };
            fc.push_str(&format!(
                "[0:v]trim=start={:.3}:end={:.3},setpts=(PTS-STARTPTS){}[v{}];",
                ra, rb, speed_v, k
            ));
            fc.push_str(&format!(
                "[0:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS{},afade=t=in:d=0.010,afade=t=out:st={:.3}:d=0.010[a{}];",
                ra, rb, speed_a, fade_out_st, k
            ));
            concat_inputs.push_str(&format!("[v{}][a{}]", k, k));
        }
        fc.push_str(&format!(
            "{}concat=n={}:v=1:a=1[vcat][acat];",
            concat_inputs,
            segs.len()
        ));
        fc.push_str(&build_layout_filter(
            resolved_layout,
            "vcat",
            "vlay",
            out_w,
            out_h,
            center_x,
            effective_cam.as_ref(),
        ));
        fc.push(';');
    } else {
        fc.push_str(&build_layout_filter(
            resolved_layout,
            "0:v",
            "vlay",
            out_w,
            out_h,
            center_x,
            effective_cam.as_ref(),
        ));
        fc.push(';');
    }
    let a_src_label = if multi_cut { "acat" } else { "0:a" };
    let mut cur_v = "vlay".to_string();

    if let Some(oi) = ov_idx {
        fc.push_str(&format!(
            "[{}][{}:v]overlay=0:0:shortest=1[vov];",
            cur_v, oi
        ));
        cur_v = "vov".to_string();
    }
    if let Some(wi) = wm_idx {
        let wm_w = (out_w as f32 * 0.12).round() as u32;
        fc.push_str(&format!(
            "[{wi}:v]scale={ww}:-1,format=rgba,colorchannelmixer=aa=0.82[wm];[{cv}][wm]overlay=W-w-44:44[vwm];",
            wi = wi,
            ww = wm_w,
            cv = cur_v
        ));
        cur_v = "vwm".to_string();
    }
    fc.push_str(&format!("[{}]format=yuv420p[vout]", cur_v));

    if multi_cut {
        if let Some(af) = audio_filter {
            fc.push_str(&format!(";[{}]{}[aout]", a_src_label, af));
        } else {
            fc.push_str(&format!(";[{}]anull[aout]", a_src_label));
        }
        cmd.args(["-filter_complex", &fc, "-map", "[vout]", "-map", "[aout]"]);
    } else {
        cmd.args(["-filter_complex", &fc, "-map", "[vout]", "-map", "0:a?"]);
        if let Some(af) = audio_filter {
            cmd.args(["-af", af]);
        }
    }

    cmd.args([
        "-c:v",
        "h264_videotoolbox",
        "-b:v",
        "14M",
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
        "-c:a",
        "aac_at",
        "-b:a",
        "192k",
        "-ar",
        "48000",
        "-movflags",
        "+faststart",
    ])
    .arg(&mp4_path);

    let out = cmd
        .output()
        .await
        .context("Failed to execute ffmpeg quick export")?;
    let _ = std::fs::remove_dir_all(&tmp_dir);

    if !out.status.success() || !mp4_path.exists() {
        bail!(
            "Quick export failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let size_bytes = std::fs::metadata(&mp4_path).map(|m| m.len()).unwrap_or(0);
    let mp4_name = mp4_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    Ok(QuickExportResult {
        clip_id: clip_id.to_string(),
        title,
        layout: effective_layout_label.to_string(),
        audio_mode,
        mp4_path: mp4_path.to_string_lossy().to_string(),
        mp4_name,
        size_bytes,
        duration_sec: (dur * 100.0).round() / 100.0,
        cuts_count: segs.len().saturating_sub(1),
        render_secs: (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        srt_path: srt_path.map(|p| p.to_string_lossy().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_multi_cut_word_remapping_drops_deleted_middle() {
        let clip = json!({
            "start": 10.0,
            "end": 30.0,
            "segs": [
                { "a": 10.0, "b": 14.0, "speed": 1.0 },
                { "a": 20.0, "b": 30.0, "speed": 1.0 }
            ]
        });
        let segs = extract_keep_segs(&clip);
        assert_eq!(segs.len(), 2);
        assert_eq!(map_word_to_output(11.0, 12.0, &segs), Some((1.0, 2.0)));
        assert_eq!(map_word_to_output(15.0, 18.0, &segs), None);
        assert_eq!(map_word_to_output(22.0, 23.0, &segs), Some((6.0, 7.0)));
    }

    #[test]
    fn test_tighten_silences_preserves_breathing_cushion() {
        let segs = vec![KeepSeg { a: 0.0, b: 10.0, speed: 1.0 }];
        // 2.0s dead silence from 3.0 to 5.0 -> should cut 3.24..4.76, keeping 0..3.24 and 4.76..10.0
        let tightened = tighten_segs_around_silences(segs, &[[3.0, 5.0]]);
        assert_eq!(tightened.len(), 2);
        assert!((tightened[0].b - 3.24).abs() < 0.01);
        assert!((tightened[1].a - 4.76).abs() < 0.01);
    }
}
