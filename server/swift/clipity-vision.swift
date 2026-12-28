import Foundation
import AVFoundation
import Vision
import CoreGraphics

// ClipityClopity Vision v4 — Native Apple Silicon Neural Engine shot & B-roll camera tracker.
// Uses built-in macOS Vision (zero external models, zero Python):
//   1. VNDetectFaceRectanglesRequest -> tracks active speaker face & detects wide multi-speaker shots
//   2. VNGenerateAttentionBasedSaliencyImageRequest -> content-aware B-roll camera tracking (cars, owls, props, action)
//   3. VNRecognizeTextRequest (.fast) -> detects wide book excerpts / slides / comparison labels -> auto "fit"
//   4. Auto-splits even across soft/dark cuts when visual layout (fill vs fit) changes for >= 2 consecutive samples!

struct TrackPoint: Codable {
    let t: Double
    let x: Double          // normalized 0..1 from left
    let y: Double          // normalized 0..1 from top
    let kind: String       // "face" | "saliency" | "center"
    let faces: Int
    let wide_multi: Bool
    let wide_text: Bool
    let cut: Bool
}

struct ShotPlan: Codable {
    let start: Double
    let end: Double
    let layout: String     // "fill" | "fit"
    let reason: String     // "face" | "broll_saliency" | "wide_text" | "wide_multi"
    let cx: Double
    let cy: Double
    let track: [TrackPoint]
}

struct AnalysisOutput: Codable {
    let ok: Bool
    let duration_ms: Int
    let points: [TrackPoint]
    let shots: [ShotPlan]
}

func argValue(_ flag: String) -> String? {
    let args = CommandLine.arguments
    if let i = args.firstIndex(of: flag), i + 1 < args.count {
        return args[i + 1]
    }
    return nil
}

func clamp(_ v: Double, _ lo: Double, _ hi: Double) -> Double {
    return max(lo, min(hi, v))
}

func analyzeFrame(_ cgImage: CGImage, t: Double, isCut: Bool) -> TrackPoint {
    let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
    let faceReq = VNDetectFaceRectanglesRequest()
    let salReq = VNGenerateAttentionBasedSaliencyImageRequest()
    let textReq = VNRecognizeTextRequest()
    textReq.recognitionLevel = .fast
    textReq.usesLanguageCorrection = false
    textReq.minimumTextHeight = 0.018

    try? handler.perform([faceReq, salReq, textReq])

    let faces = (faceReq.results ?? []).filter { $0.boundingBox.width >= 0.045 && $0.boundingBox.height >= 0.06 }
    var wideMulti = false
    if faces.count >= 2 {
        let sorted = faces.sorted { ($0.boundingBox.width * $0.boundingBox.height) > ($1.boundingBox.width * $1.boundingBox.height) }
        let f0 = sorted[0].boundingBox
        let f1 = sorted[1].boundingBox
        let minX = min(f0.minX, f1.minX)
        let maxX = max(f0.maxX, f1.maxX)
        if (maxX - minX) > 0.50 && (f1.width * f1.height) > (f0.width * f0.height) * 0.22 {
            wideMulti = true
        }
    }

    let textObs = (textReq.results ?? []).filter { $0.confidence >= 0.35 }
    var wideText = false
    if textObs.count >= 4 {
        var minTX = 1.0
        var maxTX = 0.0
        var wideLines = 0
        for obs in textObs {
            let b = obs.boundingBox
            if b.width > 0.26 && b.midY > 0.14 && b.midY < 0.90 {
                wideLines += 1
            }
            if b.midY > 0.14 && b.midY < 0.90 {
                minTX = min(minTX, Double(b.minX))
                maxTX = max(maxTX, Double(b.maxX))
            }
        }
        if wideLines >= 3 || (textObs.count >= 6 && (maxTX - minTX) > 0.54) {
            wideText = true
        }
    }

    var salX = 0.5
    var salY = 0.45
    var salSpanW = 0.0
    var hasSaliency = false
    if let salRes = salReq.results?.first, let objs = salRes.salientObjects, !objs.isEmpty {
        var sumW = 0.0
        var wx = 0.0
        var wy = 0.0
        var sMinX = 1.0
        var sMaxX = 0.0
        for obj in objs {
            let b = obj.boundingBox
            let area = Double(b.width * b.height)
            let w = max(0.01, area * Double(obj.confidence))
            wx += Double(b.midX) * w
            wy += Double(1.0 - b.midY) * w
            sumW += w
            if area > 0.025 {
                sMinX = min(sMinX, Double(b.minX))
                sMaxX = max(sMaxX, Double(b.maxX))
            }
        }
        if sumW > 0 {
            salX = clamp(wx / sumW, 0.14, 0.86)
            salY = clamp(wy / sumW, 0.20, 0.72)
            salSpanW = max(0.0, sMaxX - sMinX)
            hasSaliency = true
        }
    }

    // Single face far off-center + wide opposite-side subject (e.g. Snape far left + Quirrell turned away on right!)
    if !wideMulti && faces.count == 1 && hasSaliency {
        let f0 = faces[0].boundingBox
        if (Double(f0.midX) < 0.34 || Double(f0.midX) > 0.66) && salSpanW > 0.52 {
            wideMulti = true
        }
    }

    if !faces.isEmpty {
        let best = faces.max(by: { ($0.boundingBox.width * $0.boundingBox.height) < ($1.boundingBox.width * $1.boundingBox.height) })!
        let b = best.boundingBox
        let fx = clamp(Double(b.midX), 0.16, 0.84)
        let fy = clamp(Double(1.0 - b.midY), 0.22, 0.66)
        return TrackPoint(t: t, x: fx, y: fy, kind: "face", faces: faces.count, wide_multi: wideMulti, wide_text: wideText, cut: isCut)
    } else if hasSaliency {
        return TrackPoint(t: t, x: salX, y: salY, kind: "saliency", faces: 0, wide_multi: wideMulti, wide_text: wideText, cut: isCut)
    } else {
        return TrackPoint(t: t, x: 0.5, y: 0.45, kind: "center", faces: 0, wide_multi: wideMulti, wide_text: wideText, cut: isCut)
    }
}

func pointLayout(_ p: TrackPoint) -> (String, String) {
    if p.wide_text { return ("fit", "wide_text") }
    if p.wide_multi { return ("fit", "wide_multi") }
    if p.kind == "face" { return ("fill", "face") }
    return ("fill", "broll_saliency")
}

func smoothPointsInShot(_ pts: [TrackPoint]) -> [TrackPoint] {
    guard pts.count > 1 else { return pts }
    var out: [TrackPoint] = []
    var curX = pts[0].x
    var curY = pts[0].y
    for (idx, p) in pts.enumerated() {
        if idx == 0 {
            out.append(p)
            continue
        }
        let dx = p.x - curX
        let dy = p.y - curY
        if abs(dx) > 0.035 { curX += dx * 0.42 }
        if abs(dy) > 0.04 { curY += dy * 0.35 }
        out.append(TrackPoint(
            t: p.t,
            x: (curX * 1000).rounded() / 1000,
            y: (curY * 1000).rounded() / 1000,
            kind: p.kind,
            faces: p.faces,
            wide_multi: p.wide_multi,
            wide_text: p.wide_text,
            cut: p.cut
        ))
    }
    return out
}

func median(_ vals: [Double]) -> Double {
    guard !vals.isEmpty else { return 0.5 }
    let s = vals.sorted()
    return s[s.count / 2]
}

let t0 = DispatchTime.now()
guard let videoPath = argValue("--video") else {
    fputs("Usage: clipity-vision --video <path> [--start 0] [--end 30] [--cuts 1.2,5.4] [--step 0.75]\n", stderr)
    exit(2)
}

let url = URL(fileURLWithPath: videoPath)
let asset = AVURLAsset(url: url)
let dur: Double = {
    let sem = DispatchSemaphore(value: 0)
    var d = 0.0
    Task {
        if let cm = try? await asset.load(.duration) { d = CMTimeGetSeconds(cm) }
        sem.signal()
    }
    sem.wait()
    return d
}()

let startSec = max(0.0, Double(argValue("--start") ?? "0") ?? 0.0)
let endSec = min(dur > 0 ? dur : 36000.0, Double(argValue("--end") ?? String(dur)) ?? dur)
let stepSec = max(0.3, Double(argValue("--step") ?? "0.75") ?? 0.75)
let cutsRaw = argValue("--cuts") ?? ""
let cuts = cutsRaw
    .split(separator: ",")
    .compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
    .filter { $0 > startSec + 0.35 && $0 < endSec - 0.35 }
    .sorted()

var cleanCuts: [Double] = []
for c in cuts {
    if cleanCuts.last.map({ c - $0 >= 0.45 }) ?? true {
        cleanCuts.append(c)
    }
}

let boundaries = [startSec] + cleanCuts + [endSec]
var sampleMeta: [(Double, Bool, Int)] = []
for sIdx in 0..<(boundaries.count - 1) {
    let a = boundaries[sIdx]
    let b = boundaries[sIdx + 1]
    if b - a < 0.05 { continue }
    var t = min(b - 0.04, a + 0.14)
    var first = true
    while t < b - 0.02 {
        sampleMeta.append((t, first && sIdx > 0, sIdx))
        first = false
        t += stepSec
    }
}

// Extract frames sequentially on VideoToolbox, then run Vision across parallel cores!
let gen = AVAssetImageGenerator(asset: asset)
gen.appliesPreferredTrackTransform = true
gen.requestedTimeToleranceBefore = CMTime(seconds: 0.10, preferredTimescale: 600)
gen.requestedTimeToleranceAfter = CMTime(seconds: 0.10, preferredTimescale: 600)
gen.maximumSize = CGSize(width: 512, height: 288)

let cmTimes = sampleMeta.map { NSValue(time: CMTime(seconds: $0.0, preferredTimescale: 600)) }
var images: [CGImage?] = Array(repeating: nil, count: sampleMeta.count)
let extractSem = DispatchSemaphore(value: 0)
let lock = NSLock()
var remaining = sampleMeta.count
if remaining > 0 {
    // Map requested time -> index cleanly
    var reqIdx = 0
    gen.generateCGImagesAsynchronously(forTimes: cmTimes) { _, cg, _, _, _ in
        lock.lock()
        let i = reqIdx
        reqIdx += 1
        if i < images.count { images[i] = cg }
        remaining -= 1
        let done = (remaining == 0)
        lock.unlock()
        if done { extractSem.signal() }
    }
    extractSem.wait()
}

var analyzed: [TrackPoint?] = Array(repeating: nil, count: sampleMeta.count)
DispatchQueue.concurrentPerform(iterations: sampleMeta.count) { i in
    if let cg = images[i] {
        let meta = sampleMeta[i]
        analyzed[i] = analyzeFrame(cg, t: (meta.0 * 1000).rounded() / 1000, isCut: meta.1)
    }
}

var shotBuckets: [Int: [TrackPoint]] = [:]
for i in 0..<sampleMeta.count {
    if let pt = analyzed[i] {
        shotBuckets[sampleMeta[i].2, default: []].append(pt)
    }
}

// Split any bucket that has a sustained internal layout change (>= 2 consecutive samples flipped)
func splitByLayout(_ a: Double, _ b: Double, _ pts: [TrackPoint]) -> [(Double, Double, [TrackPoint])] {
    guard pts.count >= 4 else { return [(a, b, pts)] }
    var runs: [(String, [TrackPoint])] = []
    for p in pts {
        let lay = pointLayout(p).0
        if var last = runs.last, last.0 == lay {
            last.1.append(p)
            runs[runs.count - 1] = last
        } else {
            runs.append((lay, [p]))
        }
    }
    // Absorb single-frame glitches into neighbors
    var cleaned: [(String, [TrackPoint])] = []
    for r in runs {
        if r.1.count == 1 && !cleaned.isEmpty {
            cleaned[cleaned.count - 1].1.append(contentsOf: r.1)
        } else if let last = cleaned.last, last.0 == r.0 {
            cleaned[cleaned.count - 1].1.append(contentsOf: r.1)
        } else {
            cleaned.append(r)
        }
    }
    if cleaned.count <= 1 { return [(a, b, pts)] }
    var res: [(Double, Double, [TrackPoint])] = []
    for (idx, r) in cleaned.enumerated() {
        let sa = idx == 0 ? a : (r.1.first!.t - stepSec * 0.45)
        let sb = idx == cleaned.count - 1 ? b : (cleaned[idx + 1].1.first!.t - stepSec * 0.45)
        if sb > sa + 0.25 {
            res.append((max(a, sa), min(b, sb), r.1))
        }
    }
    return res.isEmpty ? [(a, b, pts)] : res
}

var allPoints: [TrackPoint] = []
var rawShots: [ShotPlan] = []
for sIdx in 0..<(boundaries.count - 1) {
    let a = boundaries[sIdx]
    let b = boundaries[sIdx + 1]
    if b - a < 0.05 { continue }
    let subShots = splitByLayout(a, b, shotBuckets[sIdx] ?? [])
    for (sa, sb, rawPts) in subShots {
        let pts = smoothPointsInShot(rawPts)
        allPoints.append(contentsOf: pts)
        let n = max(1, pts.count)
        let textFrac = Double(pts.filter { $0.wide_text }.count) / Double(n)
        let multiFrac = Double(pts.filter { $0.wide_multi }.count) / Double(n)
        let faceFrac = Double(pts.filter { $0.kind == "face" }.count) / Double(n)
        let cx = (median(pts.map { $0.x }) * 1000).rounded() / 1000
        let cy = (median(pts.map { $0.y }) * 1000).rounded() / 1000

        let layout: String
        let reason: String
        if textFrac >= 0.42 {
            layout = "fit"; reason = "wide_text"
        } else if multiFrac >= 0.42 {
            layout = "fit"; reason = "wide_multi"
        } else if faceFrac >= 0.35 {
            layout = "fill"; reason = "face"
        } else {
            layout = "fill"; reason = "broll_saliency"
        }

        rawShots.append(ShotPlan(
            start: (sa * 1000).rounded() / 1000,
            end: (sb * 1000).rounded() / 1000,
            layout: layout,
            reason: reason,
            cx: cx,
            cy: cy,
            track: pts
        ))
    }
}

var mergedShots: [ShotPlan] = []
for sh in rawShots {
    if let prev = mergedShots.last {
        let sameLayout = prev.layout == sh.layout
        let closeFocus = prev.layout == "fit" || (abs(prev.cx - sh.cx) < 0.11 && abs(prev.cy - sh.cy) < 0.14)
        if sameLayout && closeFocus {
            let combined = prev.track + sh.track
            mergedShots[mergedShots.count - 1] = ShotPlan(
                start: prev.start,
                end: sh.end,
                layout: prev.layout,
                reason: prev.reason,
                cx: (median(combined.map { $0.x }) * 1000).rounded() / 1000,
                cy: (median(combined.map { $0.y }) * 1000).rounded() / 1000,
                track: combined
            )
            continue
        }
    }
    mergedShots.append(sh)
}

let elapsedMs = Int((DispatchTime.now().uptimeNanoseconds - t0.uptimeNanoseconds) / 1_000_000)
let out = AnalysisOutput(ok: true, duration_ms: elapsedMs, points: allPoints, shots: mergedShots)
let enc = JSONEncoder()
if let data = try? enc.encode(out), let jsonStr = String(data: data, encoding: .utf8) {
    print(jsonStr)
}
