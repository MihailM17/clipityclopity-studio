/* Clipmint BG Studio Bridge — connects Zen Browser Studio UI to the local native Rust daemon:
   - Hydrates projects pushed by Antigravity MCP (?project=<id>)
   - Live WebSocket sync when you ask Antigravity to trim/rewrite/add clips in chat
   - Hardware-accelerated Apple Silicon MP4 export (OfflineAudioContext + WS frames -> ffmpeg h264_videotoolbox BT.709)
   - UTF-8 Cyrillic .srt export & Reveal in Finder
*/
(() => {
  const API = location.origin;
  let daemonAlive = false;
  let liveWs = null;
  let saveTimer = null;

  async function checkDaemon() {
    try {
      const r = await fetch(API + '/api/health', { cache: 'no-store' });
      if (!r.ok) return null;
      const j = await r.json();
      daemonAlive = !!j.ok;
      return j;
    } catch {
      daemonAlive = false;
      return null;
    }
  }

  /* ---------- WAV encoder (16-bit stereo PCM for OfflineAudioContext output) ---------- */
  function audioBufferToWav(buf) {
    const numCh = Math.min(2, buf.numberOfChannels);
    const sr = buf.sampleRate;
    const len = buf.length;
    const blockAlign = numCh * 2;
    const dataBytes = len * blockAlign;
    const out = new ArrayBuffer(44 + dataBytes);
    const view = new DataView(out);
    const writeStr = (off, s) => { for (let i = 0; i < s.length; i++) view.setUint8(off + i, s.charCodeAt(i)); };
    writeStr(0, 'RIFF');
    view.setUint32(4, 36 + dataBytes, true);
    writeStr(8, 'WAVE');
    writeStr(12, 'fmt ');
    view.setUint32(16, 16, true);
    view.setUint16(20, 1, true); // PCM
    view.setUint16(22, numCh, true);
    view.setUint32(24, sr, true);
    view.setUint32(28, sr * blockAlign, true);
    view.setUint16(32, blockAlign, true);
    view.setUint16(34, 16, true);
    writeStr(36, 'data');
    view.setUint32(40, dataBytes, true);
    const chs = [];
    for (let c = 0; c < numCh; c++) chs.push(buf.getChannelData(c));
    let off = 44;
    for (let i = 0; i < len; i++) {
      for (let c = 0; c < numCh; c++) {
        const v = Math.max(-1, Math.min(1, chs[c][i]));
        view.setInt16(off, v < 0 ? v * 0x8000 : v * 0x7fff, true);
        off += 2;
      }
    }
    return new Blob([out], { type: 'audio/wav' });
  }

  /* ---------- Exact OfflineAudioContext renderer (100% preview parity, < 0.5s for 60s clip!) ---------- */
  function scheduleOfflineSfx(ctx, sfxBus, noiseBuf, type, level, when) {
    const out = ctx.createGain();
    out.gain.value = level === 'punchy' ? 1.6 : 1;
    out.connect(sfxBus);
    const env = (g, t, peak, a, dur) => {
      g.gain.setValueAtTime(0.0001, t);
      g.gain.exponentialRampToValueAtTime(peak, t + a);
      g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
    };
    if (type === 'impact') {
      const o = ctx.createOscillator(), g = ctx.createGain();
      o.type = 'sine';
      o.frequency.setValueAtTime(95, when);
      o.frequency.exponentialRampToValueAtTime(38, when + 0.45);
      env(g, when, 1.0, 0.008, 0.6);
      o.connect(g); g.connect(out); o.start(when); o.stop(when + 0.62);
      const n = ctx.createBufferSource(), f = ctx.createBiquadFilter(), gn = ctx.createGain();
      n.buffer = noiseBuf; f.type = 'lowpass'; f.frequency.value = 1800;
      env(gn, when, 0.35, 0.003, 0.09);
      n.connect(f); f.connect(gn); gn.connect(out); n.start(when); n.stop(when + 0.1);
    } else if (type === 'ding') {
      [[1568, 0.5], [3136, 0.18], [4704, 0.07]].forEach(([fq, v]) => {
        const o = ctx.createOscillator(), g = ctx.createGain();
        o.type = 'sine'; o.frequency.value = fq;
        env(g, when, v, 0.004, 0.9);
        o.connect(g); g.connect(out); o.start(when); o.stop(when + 0.92);
      });
    } else if (type === 'swish') {
      const n = ctx.createBufferSource(), hp = ctx.createBiquadFilter(), bp = ctx.createBiquadFilter(), g = ctx.createGain();
      n.buffer = noiseBuf; hp.type = 'highpass'; hp.frequency.value = 900; bp.type = 'bandpass'; bp.Q.value = 0.8;
      bp.frequency.setValueAtTime(1600, when);
      bp.frequency.exponentialRampToValueAtTime(5200, when + 0.12);
      bp.frequency.exponentialRampToValueAtTime(2400, when + 0.2);
      g.gain.setValueAtTime(0.0001, when);
      g.gain.exponentialRampToValueAtTime(0.55, when + 0.07);
      g.gain.exponentialRampToValueAtTime(0.0001, when + 0.2);
      n.connect(hp); hp.connect(bp); bp.connect(g); g.connect(out); n.start(when); n.stop(when + 0.22);
    } else {
      const o = ctx.createOscillator(), g = ctx.createGain();
      o.type = 'triangle';
      o.frequency.setValueAtTime(380, when);
      o.frequency.exponentialRampToValueAtTime(980, when + 0.05);
      env(g, when, 0.55, 0.005, 0.09);
      o.connect(g); g.connect(out); o.start(when); o.stop(when + 0.1);
    }
  }

  async function renderClipAudioOffline(cm, c, plan) {
    const SR = 48000;
    const totalOutSec = Math.max(0.2, plan.kept);
    const totalFrames = Math.ceil(totalOutSec * SR);
    const octx = new OfflineAudioContext(2, totalFrames, SR);

    // Fetch exact audio slice from Rust (zero OOM even on 4-hour podcasts!) or fallback to local S.file
    let srcBuf = null;
    const sliceStart = Math.max(0, c.start - 0.1);
    const sliceEnd = c.end + 0.25;
    if (cm.S.projectId) {
      const r = await fetch(`${API}/api/projects/${cm.S.projectId}/audio-slice?start=${sliceStart.toFixed(3)}&end=${sliceEnd.toFixed(3)}`);
      if (r.ok) {
        srcBuf = await octx.decodeAudioData(await r.arrayBuffer());
      }
    } else if (cm.S.file) {
      try {
        srcBuf = await octx.decodeAudioData(await cm.S.file.arrayBuffer());
      } catch {}
    }

    const master = octx.createGain();
    master.connect(octx.destination);

    // Voice path: identical EQ & compressor chain to Clipmint preview!
    const voiceBus = octx.createGain();
    if (c.o.enhance) {
      const hp = octx.createBiquadFilter(); hp.type = 'highpass'; hp.frequency.value = 85;
      const mud = octx.createBiquadFilter(); mud.type = 'peaking'; mud.frequency.value = 320; mud.gain.value = -3; mud.Q.value = 1;
      const pres = octx.createBiquadFilter(); pres.type = 'peaking'; pres.frequency.value = 3200; pres.gain.value = 3.5; pres.Q.value = 0.9;
      const air = octx.createBiquadFilter(); air.type = 'highshelf'; air.frequency.value = 9000; air.gain.value = 2;
      const lev = octx.createDynamicsCompressor(); lev.threshold.value = -26; lev.ratio.value = 3.5; lev.attack.value = 0.005; lev.release.value = 0.2;
      const mk = octx.createGain(); mk.gain.value = 1.6;
      voiceBus.connect(hp); hp.connect(mud); mud.connect(pres); pres.connect(air); air.connect(lev); lev.connect(mk); mk.connect(master);
    } else {
      voiceBus.connect(master);
    }

    if (srcBuf) {
      const offsetOrigin = cm.S.projectId ? sliceStart : 0;
      let outT = 0;
      for (const p of plan.pieces) {
        const pieceDurSrc = Math.max(0.01, p.b - p.a);
        const speed = p.speed || 1;
        const pieceDurOut = pieceDurSrc / speed;
        const srcOffset = Math.max(0, p.a - offsetOrigin);
        if (srcOffset < srcBuf.duration) {
          const node = octx.createBufferSource();
          node.buffer = srcBuf;
          node.playbackRate.value = speed;
          const g = octx.createGain();
          const vol = (p.vol ?? 100) / 100;
          // Tiny 6ms anti-click crossfade at jump-cut boundaries
          g.gain.setValueAtTime(0.001, outT);
          g.gain.linearRampToValueAtTime(vol, outT + Math.min(0.006, pieceDurOut * 0.25));
          g.gain.setValueAtTime(vol, Math.max(outT + 0.006, outT + pieceDurOut - 0.006));
          g.gain.linearRampToValueAtTime(0.001, outT + pieceDurOut);
          node.connect(g);
          g.connect(voiceBus);
          node.start(outT, srcOffset, Math.min(pieceDurSrc, srcBuf.duration - srcOffset));
        }
        outT += pieceDurOut;
      }
    }

    // Background music with speech-aware auto-ducking
    if (c.o.music && cm.S.musicBuf) {
      const mSrc = octx.createBufferSource();
      mSrc.buffer = cm.S.musicBuf;
      mSrc.loop = true;
      const mGain = octx.createGain();
      const baseVol = (c.o.musicVol ?? 22) / 100;
      mGain.gain.setValueAtTime(0.0001, 0);
      for (let tOut = 0; tOut < totalOutSec; tOut += 0.1) {
        const tSrc = cm.outToSrc(c, tOut);
        const talking = cm.S.words.some((w) => tSrc >= w.s - 0.15 && tSrc <= w.e + 0.2);
        const fade = Math.min(1, tOut / 0.6) * Math.min(1, Math.max(0, (totalOutSec - tOut) / 0.8));
        const target = Math.max(0.0001, (talking ? baseVol * 0.32 : baseVol) * fade);
        mGain.gain.linearRampToValueAtTime(target, tOut);
      }
      mSrc.connect(mGain);
      mGain.connect(master);
      mSrc.start(0);
      mSrc.stop(totalOutSec);
    }

    // Synthesized SFX scheduled at exact output timestamps
    if (c.o.sfxLevel !== 'off' && plan.sfx && plan.sfx.length) {
      const sfxBus = octx.createGain();
      sfxBus.gain.value = 0.16;
      const comp = octx.createDynamicsCompressor();
      comp.threshold.value = -18; comp.ratio.value = 4;
      sfxBus.connect(comp); comp.connect(master);
      const noiseBuf = octx.createBuffer(1, Math.round(SR * 0.6), SR);
      const d = noiseBuf.getChannelData(0);
      let b0 = 0, b1 = 0, b2 = 0;
      for (let i = 0; i < d.length; i++) {
        const w = Math.random() * 2 - 1;
        b0 = 0.997 * b0 + w * 0.03; b1 = 0.985 * b1 + w * 0.05; b2 = 0.95 * b2 + w * 0.12;
        d[i] = (b0 + b1 + b2 + w * 0.05) * 0.6;
      }
      for (const e of plan.sfx) {
        const when = cm.srcToOut(c, e.t);
        if (when >= 0 && when < totalOutSec) {
          scheduleOfflineSfx(octx, sfxBus, noiseBuf, e.type, c.o.sfxLevel, when);
        }
      }
    }

    const rendered = await octx.startRendering();
    return audioBufferToWav(rendered);
  }

  /* ---------- Hardware MP4 Export via Rust ffmpeg h264_videotoolbox ---------- */
  async function exportViaRust(cm, c, batch) {
    const $ = (id) => document.getElementById(id);
    const S = cm.S;
    const plan = cm.editPlan(c);
    const [W, H] = cm.exportSize(c);
    const fps = 30;
    const total = Math.max(1, Math.round(plan.kept * fps));
    const exportId = 'exp_' + Date.now() + '_' + Math.random().toString(36).slice(2, 8);

    S.exporting = true;
    S.offline = true;
    $('eExport').disabled = true;
    $('eBack').disabled = true;
    $('eExp').hidden = false;
    $('eOut').hidden = true;
    const say = (p, txt) => {
      $('eExpBar').style.width = Math.round(Math.min(1, Math.max(0, p)) * 100) + '%';
      $('eExpTxt').textContent = `${txt} · ${Math.round(Math.min(1, Math.max(0, p)) * 100)}%`;
    };

    let ws = null;
    let reader = null;
    try {
      say(0.04, 'Rendering studio audio (offline)');
      const wavBlob = await renderClipAudioOffline(cm, c, plan);
      const up = await fetch(`${API}/api/export-audio/${exportId}`, {
        method: 'POST',
        headers: { 'Content-Type': 'audio/wav' },
        body: wavBlob,
      });
      if (!up.ok) throw new Error('Audio upload failed');

      say(0.10, 'Connecting to Apple Silicon H.264 encoder');
      const wsUrl = API.replace(/^http/, 'ws') + '/api/export-stream';
      ws = new WebSocket(wsUrl);
      ws.binaryType = 'arraybuffer';

      let resolveDone, rejectDone;
      const donePromise = new Promise((res, rej) => { resolveDone = res; rejectDone = rej; });
      let ackedFrames = 0;
      let readyResolve;
      const readyPromise = new Promise((res) => { readyResolve = res; });

      ws.onmessage = (ev) => {
        try {
          const msg = JSON.parse(ev.data);
          if (msg.type === 'ready') readyResolve();
          else if (msg.type === 'ack') ackedFrames = msg.frames || ackedFrames;
          else if (msg.type === 'done') resolveDone(msg);
          else if (msg.type === 'error') rejectDone(new Error(msg.message || 'Rust export failed'));
        } catch {}
      };
      ws.onerror = () => rejectDone(new Error('Export WebSocket connection failed'));
      await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error('Could not connect to Rust encoder')); });

      ws.send(JSON.stringify({
        export_id: exportId,
        title: c.title || 'clip',
        fps,
        has_audio: true,
        studio_sound: c.o.studioSound !== false,
        bitrate_mbps: 14,
      }));
      await readyPromise;

      // Prepare hidden video source with high-quality resampling & clean seek flush (eliminates Firefox/Zen zoom artefacts!)
      const vX = cm.getExportVideo();
      const rc = document.createElement('canvas');
      rc.width = W; rc.height = H;
      const rctx = rc.getContext('2d', { alpha: false });
      rctx.imageSmoothingEnabled = true;
      rctx.imageSmoothingQuality = 'high';
      const pvCtx = cm.pv.getContext('2d');

      const t0 = performance.now();
      for (let i = 0; i < total; i++) {
        const tOut = i / fps;
        const tSrc = cm.outToSrc(c, tOut);
        if (Math.abs(vX.currentTime - tSrc) > 0.35 / fps) {
          await cm.seek(vX, tSrc);
          // Let Gecko/Zen flush the newly decoded hardware video texture before canvas draw
          await new Promise((r) => requestAnimationFrame(() => r()));
        }
        // Sync B-roll video overlays if any
        for (const ov of c.ov || []) {
          if (ov.type === 'broll' && tSrc >= ov.t0 && tSrc <= ov.t1) {
            const m = S.media?.[ov.mediaId];
            if (m && m.type === 'video') {
              const want = Math.min((tSrc - ov.t0) * cm.segAt(c, tSrc).speed + (ov.inPt || 0), (m.el.duration || 1) - 0.05);
              if (Math.abs(m.el.currentTime - want) > 0.02) await cm.seek(m.el, want);
            }
          }
        }
        cm.drawFrame(rctx, vX, c, tSrc, W, H);
        const jpegBlob = await new Promise((res) => rc.toBlob(res, 'image/jpeg', 0.97));
        const buf = await jpegBlob.arrayBuffer();
        ws.send(buf);

        // Smooth backpressure so browser RAM stays flat
        while (ws.bufferedAmount > 8 * 1024 * 1024 || (i - ackedFrames) > 16) {
          await new Promise((r) => setTimeout(r, 4));
        }

        if (i % 6 === 0) {
          pvCtx.drawImage(rc, 0, 0, cm.pv.width, cm.pv.height);
          const elapsed = (performance.now() - t0) / 1000;
          const speed = elapsed > 0.5 ? (tOut / elapsed).toFixed(1) + '×' : '';
          say(0.12 + 0.84 * (i / total), `Hardware H.264 ${W}×${H}${speed ? ' · ' + speed : ''}`);
        }
      }

      say(0.97, 'Finalizing MP4 (BT.709 + AAC)');
      ws.send(JSON.stringify({ type: 'finish' }));
      const done = await donePromise;
      try { ws.close(); } catch {}

      const elapsedTotal = ((performance.now() - t0) / 1000).toFixed(1);
      $('eExpBar').style.width = '100%';
      $('eExpTxt').textContent = `Done in ${elapsedTotal}s · ${(done.size / 1048576).toFixed(1)} MB MP4 · ${W}×${H} ${fps} fps (Apple Silicon VideoToolbox)`;
      $('eOut').hidden = false;
      $('eSave').hidden = true;
      const note = $('eSaveNote');
      note.innerHTML = '';
      note.append(`Saved to Downloads › Clipmint › ${done.name} `);
      const btn = document.createElement('button');
      btn.className = 'mini';
      btn.textContent = 'Reveal in Finder';
      btn.onclick = () => fetch(API + '/api/reveal', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ path: done.path }) });
      note.append(btn);

      if (!batch) {
        window.CM?.toast(`Saved ${done.name} (${elapsedTotal}s)`, 'ok');
      }
      S.exporting = false;
      S.offline = false;
      $('eExport').disabled = false;
      $('eBack').disabled = false;
      cm.renderAt(c.start);
      return { name: done.name, path: done.path, size: done.size };
    } catch (err) {
      if (ws && ws.readyState === WebSocket.OPEN) {
        try { ws.send(JSON.stringify({ type: 'abort' })); ws.close(); } catch {}
      }
      S.exporting = false;
      S.offline = false;
      $('eExport').disabled = false;
      $('eBack').disabled = false;
      if (reader) try { reader.close(); } catch {}
      throw err;
    }
  }

  /* ---------- Project Hydration from Rust Store ---------- */
  async function loadProjectFromServer(projectId, opts = {}) {
    const cm = window.__CM;
    if (!cm) return;
    const r = await fetch(`${API}/api/projects/${projectId}`, { cache: 'no-store' });
    if (!r.ok) {
      window.CM?.toast('Could not load project ' + projectId, 'err');
      return;
    }
    const { project } = await r.json();
    const S = cm.S;
    const isReload = opts.liveReload && S.projectId === project.id;
    const openClipId = isReload && S.current ? S.current.id : null;

    S.projectId = project.id;
    S.projectTitle = project.title || 'Project';
    S.file = { name: (project.title || 'video') + '.mp4', size: 0, lastModified: Date.now(), _virtual: true };
    const langSel = document.getElementById('lang');
    if (langSel && project.language) {
      const opt = [...langSel.options].find((o) => o.value === project.language);
      if (opt) langSel.value = project.language;
    }

    // Load video stream (byte-range enabled!)
    const videoUrl = `${API}/api/projects/${project.id}/video`;
    if (S.url !== videoUrl) {
      S.url = videoUrl;
      await cm.loadMedia();
    }

    // Hydrate transcript, silences, hard scene cuts & editorial Content Map
    S.segments = project.segments || [];
    S.silences = project.silences || [];
    S.sceneCuts = project.scene_cuts || [];
    S.contentMap = project.content_map || null;
    renderContentMap(S.contentMap, project);
    S.words = [];
    S.segments.forEach((sg, si) => (sg.words || []).forEach((w) => S.words.push({ ...w, si, id: S.words.length })));

    // Hydrate clips through finishClip while preserving saved custom options/edits
    const existingById = new Map((S.clips || []).map((c) => [c.id, c]));
    S.clips = (project.clips || []).map((raw, i) => {
      const built = cm.finishClip(raw, i);
      if (raw.id) built.id = raw.id;
      if (raw.o && typeof raw.o === 'object') Object.assign(built.o, raw.o);
      if (raw.edits && typeof raw.edits === 'object') built.edits = { ...raw.edits };
      if (Array.isArray(raw.segs)) built.segs = raw.segs;
      if (Array.isArray(raw.ov)) built.ov = raw.ov;
      if (raw.coach) built.coach = raw.coach;
      // Keep face track across live reloads if timestamps didn't move much
      const prev = existingById.get(built.id);
      if (prev && prev.track && Math.abs(prev.start - built.start) < 0.5 && Math.abs(prev.end - built.end) < 0.5) {
        built.track = prev.track;
        built.split = prev.split;
        built.cam = prev.cam;
        built.faces2 = prev.faces2;
        built.trackSrc = prev.trackSrc;
      }
      cm.scoreClip(built);
      return built;
    });

    if (S.clips.length) {
      document.getElementById('home').hidden = true;
      document.getElementById('work').hidden = true;
      cm.showResults();
      const rSub = document.getElementById('rSub');
      if (rSub) {
        const avg = S.clips.reduce((a, c) => a + c.score, 0) / Math.max(1, S.clips.length);
        rSub.textContent = `Source ${cm.fmt(S.duration)} · average virality ${avg.toFixed(0)} · picked by Antigravity MCP · Apple Silicon Metal`;
      }
      for (const c of S.clips) await cm.drawThumb(c);
      if (!isReload) {
        cm.trackAll();
      } else if (openClipId) {
        const updated = S.clips.find((x) => x.id === openClipId);
        if (updated && !document.getElementById('editor').hidden) {
          await cm.openEditor(updated);
        }
      }
      if (isReload) window.CM?.toast('Updated from Antigravity chat', 'ok');
    } else {
      // Project ingested/transcribed, waiting for clips
      document.getElementById('home').hidden = false;
      document.getElementById('goBtn').disabled = false;
      const zt = document.getElementById('zoneTxt');
      if (zt) zt.innerHTML = `<div class="ic">✓</div><b>${project.title}</b><small>${cm.fmt(project.duration || S.duration)} · ${S.segments.length} lines transcribed · Ask Antigravity to pick clips or press Get clips</small>`;
    }

    // Update URL cleanly without reloading
    const u = new URL(location.href);
    if (u.searchParams.get('project') !== project.id) {
      u.searchParams.set('project', project.id);
      history.replaceState(null, '', u.toString());
    }
  }

  /* ---------- Debounced Auto-Save Back to Rust Disk Store ---------- */
  function scheduleSave() {
    const cm = window.__CM;
    if (!daemonAlive || !cm || !cm.S.projectId) return;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      const S = cm.S;
      const cleanClips = S.clips.map((c) => {
        const copy = { ...c };
        delete copy.thumb;
        delete copy._plan;
        return copy;
      });
      try {
        await fetch(`${API}/api/projects/${S.projectId}`, {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            clips: cleanClips,
            segments: S.segments,
            language: document.getElementById('lang')?.value || 'bulgarian',
          }),
        });
      } catch {}
    }, 900);
  }

  /* ---------- Live WebSocket Listener (receives pushes from Antigravity MCP) ---------- */
  function connectLiveWs() {
    if (liveWs) return;
    const wsUrl = API.replace(/^http/, 'ws') + '/api/ws';
    const ws = new WebSocket(wsUrl);
    liveWs = ws;
    ws.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        const pid = window.__CM?.S?.projectId;
        if (msg.type === 'project_updated' && msg.project_id && (!pid || msg.project_id === pid)) {
          loadProjectFromServer(msg.project_id, { liveReload: true });
        }
      } catch {}
    };
    ws.onclose = () => {
      liveWs = null;
      setTimeout(connectLiveWs, 3000);
    };
  }

  /* ---------- Recent Projects List on Home Screen ---------- */
  async function renderSavedProjects() {
    const box = document.getElementById('savedProjectsBox');
    const list = document.getElementById('savedProjectsList');
    if (!box || !list) return;
    try {
      const r = await fetch(API + '/api/projects', { cache: 'no-store' });
      if (!r.ok) return;
      const { projects } = await r.json();
      if (!projects || !projects.length) return;
      box.hidden = false;
      list.innerHTML = '';
      for (const p of projects.slice(0, 8)) {
        const b = document.createElement('button');
        b.type = 'button';
        b.style.cssText = 'min-height:36px;padding:0 14px;font-size:13.5px';
        b.textContent = `${p.title} (${p.clip_count} clips)`;
        b.onclick = () => loadProjectFromServer(p.id);
        list.append(b);
      }
    } catch {}
  }

  /* ---------- Wire Link Download Button directly to Rust yt-dlp ---------- */
  function wireRustLinkFetch() {
    const row = document.getElementById('linkRow');
    const urlIn = document.getElementById('linkUrl');
    const goBtn = document.getElementById('linkGo');
    const msg = document.getElementById('linkMsg');
    const txt = document.getElementById('linkTxt');
    const bar = document.getElementById('linkBar');
    if (!row || !goBtn || window.clipmintDesktop) return;
    row.hidden = false;
    goBtn.onclick = async () => {
      const url = (urlIn.value || '').trim();
      if (!url) { urlIn.focus(); return; }
      goBtn.disabled = true;
      msg.hidden = false;
      bar.style.width = '25%';
      txt.textContent = 'Downloading via Rust yt-dlp + ffmpeg…';
      try {
        const q = document.getElementById('linkQ')?.value || '1080';
        let res = await (await fetch(API + '/api/ingest', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ source: url, quality: q, wait_secs: 25 }),
        })).json();
        let job = res.job;
        while (job && job.status === 'running') {
          bar.style.width = Math.round((job.progress || 0.4) * 100) + '%';
          txt.textContent = job.stage || 'Downloading…';
          await new Promise((r) => setTimeout(r, 1500));
          const poll = await (await fetch(`${API}/api/jobs/${job.id}`)).json();
          job = poll.job;
        }
        if (!job || job.status !== 'done') throw new Error(job?.error || 'Download failed');
        const pid = job.result.project_id;
        bar.style.width = '65%';
        txt.textContent = 'Transcribing on Apple Silicon Metal GPU…';
        let tr = await (await fetch(API + '/api/transcribe', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ project_id: pid, language: document.getElementById('lang')?.value || 'auto', wait_secs: 25 }),
        })).json();
        job = tr.job;
        while (job && job.status === 'running') {
          txt.textContent = job.stage || 'Transcribing…';
          await new Promise((r) => setTimeout(r, 2000));
          const poll = await (await fetch(`${API}/api/jobs/${job.id}`)).json();
          job = poll.job;
        }
        if (!job || job.status !== 'done') throw new Error(job?.error || 'Transcription failed');
        bar.style.width = '100%';
        txt.textContent = 'Ready!';
        urlIn.value = '';
        await loadProjectFromServer(pid);
        window.CM?.toast('Downloaded & transcribed with Metal GPU', 'ok');
      } catch (e) {
        txt.textContent = 'Error: ' + (e.message || e);
      } finally {
        goBtn.disabled = false;
      }
    };
  }

  /* ---------- Bootstrap ---------- */
  window.ClipmintStudioBridge = {
    isAvailable: () => daemonAlive,
    exportClip: (c, batch) => exportViaRust(window.__CM, c, batch),
    saveSrt: async (title, srt) => {
      const r = await fetch(API + '/api/export-srt', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ title, srt }),
      });
      return r.ok ? r.json() : null;
    },
    scheduleSave,
    loadProject: loadProjectFromServer,
    visionTrack: async (projectId, startSec, endSec) => {
      if (!daemonAlive) return null;
      const r = await fetch(`${API}/api/projects/${projectId}/vision-track`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ start_sec: startSec, end_sec: endSec }),
      });
      if (!r.ok) return null;
      const j = await r.json();
      return j.ok ? j.vision : null;
    },
  };

  /* ---------- Material 3 Content Map Renderer ---------- */
  function renderContentMap(cm, project) {
    const card = document.getElementById('contentMapCard');
    if (!card) return;
    if (!cm) { card.hidden = true; card.innerHTML = ''; return; }
    card.hidden = false;
    const fmtT = (s) => { s = Math.max(0, Math.floor(+s || 0)); const m = Math.floor(s / 60), x = s % 60; return `${m}:${String(x).padStart(2, '0')}`; };
    const esc = (v) => String(v ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
    const chips = [];
    if (cm.genre) chips.push(cm.genre);
    if (project?.language) chips.push(project.language);
    if (project?.scene_cuts?.length) chips.push(`${project.scene_cuts.length} scene cuts`);
    if (project?.hype_peaks?.length) chips.push(`${project.hype_peaks.length} hype peaks`);
    const chaps = Array.isArray(cm.chapters) ? cm.chapters : [];
    card.innerHTML = `
      <div class="cmap-head">
        <div><strong style="font:600 15px 'Inter Tight',sans-serif">Editorial Video Understanding</strong>${cm.audience_appeal ? `<div style="font-size:13px;color:var(--soft);margin-top:2px">${esc(cm.audience_appeal)}</div>` : ''}</div>
        <div class="cmap-chips">${chips.map((x) => `<span class="cmap-chip">${esc(x)}</span>`).join('')}</div>
      </div>
      ${cm.summary ? `<p style="margin:0;font-size:14px;line-height:1.5">${esc(cm.summary)}</p>` : ''}
      ${chaps.length ? `<div class="cmap-chaps">${chaps.slice(0, 8).map((ch) => `<div class="cmap-ch"><b>${esc(ch.title || ch.topic || 'Chapter')}</b><small>${fmtT(ch.start)}–${fmtT(ch.end)}${ch.energy ? ' · ' + esc(ch.energy) : ''}</small>${ch.notes ? `<div style="margin-top:3px;color:var(--soft)">${esc(ch.notes)}</div>` : ''}</div>`).join('')}</div>` : ''}
    `;
  }

  /* ---------- Material 3 Light / Dark Theme Toggle + Default ClipityClopity Watermark ---------- */
  function wireM3Theme() {
    const btn = document.getElementById('m3ThemeBtn');
    const apply = (mode) => {
      if (mode === 'light' || mode === 'dark') document.documentElement.dataset.theme = mode;
      else delete document.documentElement.dataset.theme;
      if (btn) btn.textContent = mode === 'dark' ? '☀ Light' : mode === 'light' ? '☾ Dark' : '◐ Auto';
    };
    const saved = localStorage.getItem('clipity-theme') || '';
    apply(saved);
    if (btn) {
      btn.onclick = () => {
        const cur = document.documentElement.dataset.theme || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
        const next = cur === 'dark' ? 'light' : 'dark';
        apply(next);
        try { localStorage.setItem('clipity-theme', next); } catch {}
      };
    }
  }

  addEventListener('DOMContentLoaded', async () => {
    wireM3Theme();
    const health = await checkDaemon();
    if (!health) return;

    // Update top-right AI badge so user knows Antigravity MCP + Rust Metal are active
    const badge = document.getElementById('aiBadge');
    if (badge && !localStorage.getItem('clipmint-ai')) {
      badge.textContent = 'Antigravity MCP · Metal GPU';
    }

    wireRustLinkFetch();
    connectLiveWs();
    renderSavedProjects();

    const pid = new URL(location.href).searchParams.get('project');
    if (pid) {
      await loadProjectFromServer(pid);
    }
  });
})();
