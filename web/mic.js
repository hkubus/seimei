// Dictation in the composer (docs/asr.md): tap the mic, talk, tap the square; the text lands at the cursor.
// seimei transcribes it with the open chat's words; nothing is sent on its own.
// When /api/asr/ws is available, audio streams live and words appear as you talk; otherwise phrases.js falls back to POST /api/asr.
import { $, S, post, snack, say, toLogin } from './util.js';
import { Phrases } from './phrases.js';
import { Down, FRAME, toPcm16 } from './pcm.js';

const BARS = 24;
// A whole dictation at most, and how long it listens without a phrase.
const MAX_MS = 600000, IDLE_MS = 60000;
// A phrase not back by then goes again, and the first answer wins: one call in about 25 takes seconds upstream.
const SLOW_MS = 6000;
// Cap early frames kept while waiting for /api/asr/ws ready, in case dictation falls back to POST /api/asr.
const PRE_FRAMES_MAX = 250;

let asrEnabled = false, canStream = false, asrMode = 'transcribe', dictated = '';
const instances = new Set();

const WAV_RATE = 16000;
const VOICE_NOTE_RMS = 0.005;
const LITTLE_ENDIAN = new Uint8Array(new Uint16Array([1]).buffer)[0] === 1;

// Frame one or more 16 kHz mono Int16 chunks into a PCM16 WAV ArrayBuffer.
export function encodeWav16(chunks, sampleRate = WAV_RATE) {
  const list = Array.isArray(chunks) ? chunks : [chunks];
  let n = 0;
  for (const c of list) n += c.length;
  const buf = new ArrayBuffer(44 + n * 2);
  const v = new DataView(buf);
  const str = (at, t) => { for (let i = 0; i < t.length; i++) v.setUint8(at + i, t.charCodeAt(i)); };
  str(0, 'RIFF'); v.setUint32(4, 36 + n * 2, true); str(8, 'WAVE');
  str(12, 'fmt '); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, sampleRate, true); v.setUint32(28, sampleRate * 2, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
  str(36, 'data'); v.setUint32(40, n * 2, true);
  if (LITTLE_ENDIAN) {
    const out = new Int16Array(buf, 44, n);
    let off = 0;
    for (const c of list) {
      out.set(c, off);
      off += c.length;
    }
  } else {
    let off = 44;
    for (const c of list) {
      for (let i = 0; i < c.length; i++, off += 2) v.setInt16(off, c[i], true);
    }
  }
  return buf;
}

// A phrase, resampled to 16 kHz mono via Down, as s16 PCM in a WAV header.
function toWav(samples, rate) {
  const down = rate === WAV_RATE ? samples : new Down(rate).push(samples);
  return encodeWav16([toPcm16(down)], WAV_RATE);
}

// Binds dictation to one composer's controls.
export function createMic({ input, field, attach, mic, drop, level, time, live, chat = 'seimei', screen = 'chat', onVoiceNote = null }) {
  let rec = null, busy = false, starting = false, destroyed = false, fadeTimer = 0, tickTimer = 0;

  level.replaceChildren();
  for (let i = 0; i < BARS; i++) level.append(document.createElement('i'));

  function syncAvailable() {
    if (destroyed) return;
    mic.hidden = !asrEnabled;
  }

  function show(mode) {
    if (destroyed) return;
    const recording = mode === 'rec';
    field.classList.toggle('rec', recording);
    if (attach) attach.hidden = recording;
    input.hidden = recording;
    drop.hidden = level.hidden = time.hidden = !recording;
    if (!recording) live.hidden = true;
    mic.classList.toggle('on', recording);
    mic.classList.toggle('busy', mode === 'busy');
    mic.disabled = mode === 'busy';
    mic.setAttribute('aria-label', recording ? 'Stop and transcribe' : mode === 'busy' ? 'Transcribing' : 'Dictate');
    // The field was hidden while the texts went in: it sizes itself again.
    if (!recording) input.dispatchEvent(new Event('input'));
  }

  // The draft as it will be, with the newest phrase (or live partial) tinted and dots while audio is in flight.
  function paint(s) {
    if (destroyed) return;
    const v = input.value;
    const waiting = [...s.slots].some(([seq, slot]) => seq >= s.next && !slot.cancelled) || (!!s.ws && !s.wsReady);
    const mark = document.createElement('span');
    mark.className = 'wait';
    if (waiting) mark.append(...[0, 1, 2].map(() => document.createElement('i')));
    const fresh = document.createElement('span');
    fresh.className = 'new';
    fresh.textContent = v.slice(s.fresh, s.at);
    const parts = [v.slice(0, s.fresh), fresh];
    if (s.partial) {
      const before = v.slice(0, s.at);
      const lead = before && !/\s$/.test(before) ? ' ' : '';
      const partial = document.createElement('span');
      partial.className = 'new';
      partial.textContent = lead + s.partial;
      parts.push(partial);
    }
    parts.push(mark, v.slice(s.at));
    live.replaceChildren(...parts);
    live.hidden = !v && !s.partial && !waiting;
    // Keep where the text goes in view.
    live.scrollTop = Math.max(0, mark.offsetTop + mark.offsetHeight + 8 - live.clientHeight);
  }

  function openStream(s) {
    const url = new URL('api/asr/ws', location.href);
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
    const ws = new WebSocket(url);
    ws.binaryType = 'arraybuffer';
    s.ws = ws;
    ws.onopen = () => {
      if (s.dropped || s.ws !== ws) return;
      const draft = input.value.slice(0, s.at).slice(-2000);
      const chatId = typeof chat === 'function' ? chat() : chat;
      ws.send(JSON.stringify({ type: 'start', client: 'web', chat: chatId, screen, draft }));
    };
    ws.onmessage = (e) => {
      if (s.dropped || s.ws !== ws || typeof e.data !== 'string') return;
      let m;
      try { m = JSON.parse(e.data); } catch { return; }
      if (m.type === 'ready') {
        s.wsReady = true;
        s.rawFrames = [];
        for (const b of s.wsBuf) {
          if (ws.readyState === WebSocket.OPEN) ws.send(b);
        }
        s.wsBuf = [];
        if (s.ending && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ type: 'end' }));
        if (s.recording) paint(s);
      } else if (m.type === 'partial') {
        s.partial = (m.text || '').trim();
        s.heard = performance.now();
        if (s.recording) paint(s);
      } else if (m.type === 'final') {
        s.partial = '';
        s.heard = performance.now();
        const text = (m.text || '').trim();
        if (text) insert(text, s);
        if (s.recording) paint(s);
      } else if (m.type === 'done') {
        finishStream(s);
      } else if (m.type === 'error') {
        if (!s.wsReady) fallbackToPhrases(s);
        else {
          snack(m.text || "Couldn't transcribe");
          finishStream(s);
        }
      }
    };
    ws.onerror = () => {
      if (s.dropped || s.ws !== ws) return;
      if (!s.wsReady) fallbackToPhrases(s);
    };
    ws.onclose = (e) => {
      if (s.dropped || s.ws !== ws) return;
      if (!s.wsReady) {
        if (e.code === 1006) {
          fetch('api/asr').then((r) => { if (r.status === 401) toLogin(); }).catch(() => {});
        }
        fallbackToPhrases(s);
      } else if (s.ending) {
        finishStream(s);
      }
    };
  }

  function fallbackToPhrases(s) {
    if (!s.ws) return;
    const ws = s.ws;
    s.ws = null;
    s.wsReady = false;
    s.wsBuf = [];
    try { ws.close(); } catch {}
    if (s.dropped) return;
    s.cut = new Phrases({ send: (seq, frames) => send(s, seq, frames), cancel: (seq) => cancel(s, seq) });
    for (const f of s.rawFrames) s.cut.push(f);
    s.rawFrames = [];
    if (s.ending) {
      s.ending = false;
      clearTimeout(s.endTimer);
      s.cut.end();
      flush(s);
    } else if (s.recording) {
      paint(s);
    }
  }

  function finishStream(s) {
    if (s.streamFinished || s.dropped) return;
    s.streamFinished = true;
    clearTimeout(s.endTimer);
    if (s.ws) {
      try { s.ws.close(); } catch {}
      s.ws = null;
    }
    if (s.partial) {
      const t = s.partial;
      s.partial = '';
      insert(t, s);
    }
    dictated = `${dictated} ${s.said}`.trim();
    busy = false;
    show('idle');
    if (s.said && !destroyed && document.activeElement !== input) {
      input.focus();
      input.setSelectionRange(s.at, s.at);
    }
  }

  async function start() {
    if (busy || rec || starting || destroyed || input.disabled) return;
    starting = true;
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
    } catch {
      snack('Allow the microphone to dictate');
      starting = false;
      return;
    }
    if (destroyed) {
      stream.getTracks().forEach((t) => t.stop());
      starting = false;
      return;
    }
    let ctx = null;
    try {
      ctx = new AudioContext();
      const src = ctx.createMediaStreamSource(stream);
      const an = ctx.createAnalyser();
      an.fftSize = 1024;
      src.connect(an);
      // The raw samples, in 20 ms frames for streaming or the phrase cutter; it runs only while connected, and writes silence.
      const proc = ctx.createScriptProcessor(2048, 1, 1);
      src.connect(proc);
      proc.connect(ctx.destination);
      const s = {
        stream, ctx, an, anBuf: new Float32Array(an.fftSize), proc, t0: performance.now(), heard: performance.now(), levels: Array(BARS).fill(0), lastSec: -1,
        rate: ctx.sampleRate, per: Math.round(ctx.sampleRate / 50), carry: new Float32Array(0),
        down: new Down(ctx.sampleRate), pcmCarry: new Float32Array(0),
        voiceNote: asrMode === 'voice_note', chunks: [], samples: 0,
        abort: new AbortController(),
        ws: null, wsReady: false, wsBuf: [], rawFrames: [], partial: '', ending: false, streamFinished: false, endTimer: 0,
        recording: true, slots: new Map(), next: 0, failed: [], cut: null,
        at: input.selectionEnd ?? input.value.length,
        draft: input.value, said: '',
      };
      s.fresh = s.at;
      if (s.voiceNote) {
        // Voice-note mode streams 16 kHz Int16 chunks locally and frames a WAV attachment on stop.
      } else if (canStream) {
        openStream(s);
      } else {
        s.cut = new Phrases({ send: (seq, frames) => send(s, seq, frames), cancel: (seq) => cancel(s, seq) });
      }
      proc.onaudioprocess = (e) => frames(s, e.inputBuffer.getChannelData(0));
      rec = s;
      s.cap = setTimeout(() => finish(true), MAX_MS);
      show('rec');
      paint(s);
      clearTimeout(tickTimer);
      tickTimer = 0;
      tick();
    } catch {
      stream.getTracks().forEach((t) => t.stop());
      ctx?.close().catch(() => {});
    } finally {
      starting = false;
    }
  }

  function frames(s, x) {
    if (rec !== s) return;
    if (s.voiceNote) {
      const down = s.down.push(x);
      if (down.length) {
        const pcm16 = toPcm16(down);
        s.chunks.push(pcm16);
        s.samples += pcm16.length;
      }
      let sum = 0;
      for (let i = 0; i < x.length; i++) sum += x[i] * x[i];
      const now = performance.now();
      if (Math.sqrt(sum / Math.max(1, x.length)) > VOICE_NOTE_RMS) s.heard = now;
      else if (now - s.heard > IDLE_MS) finish(true);
      return;
    }
    if (s.ws) {
      if (!s.wsReady) {
        const buf = new Float32Array(s.carry.length + x.length);
        buf.set(s.carry);
        buf.set(x, s.carry.length);
        let i = 0;
        for (; i + s.per <= buf.length; i += s.per) {
          if (s.rawFrames.length < PRE_FRAMES_MAX) s.rawFrames.push(buf.slice(i, i + s.per));
        }
        s.carry = buf.slice(i);
      }
      const down = s.down.push(x);
      const pbuf = new Float32Array(s.pcmCarry.length + down.length);
      pbuf.set(s.pcmCarry);
      pbuf.set(down, s.pcmCarry.length);
      let j = 0;
      for (; j + FRAME <= pbuf.length; j += FRAME) {
        const chunk = toPcm16(pbuf.subarray(j, j + FRAME)).buffer;
        if (s.wsReady && s.ws.readyState === WebSocket.OPEN) {
          s.ws.send(chunk);
        } else if (s.wsBuf.length < PRE_FRAMES_MAX) {
          s.wsBuf.push(chunk);
        }
      }
      s.pcmCarry = pbuf.slice(j);
      const now = performance.now();
      if (now - s.heard > IDLE_MS) finish(true);
      return;
    }
    const buf = new Float32Array(s.carry.length + x.length);
    buf.set(s.carry);
    buf.set(x, s.carry.length);
    let i = 0;
    for (; i + s.per <= buf.length; i += s.per) s.cut.push(buf.slice(i, i + s.per));
    s.carry = buf.slice(i);
    const now = performance.now();
    if (s.cut.phrase) s.heard = now;
    else if (now - s.heard > IDLE_MS) finish(true);
  }

  function tick() {
    tickTimer = 0;
    if (!rec || destroyed) return;
    if (document.hidden) {
      tickTimer = setTimeout(tick, 500);
      return;
    }
    const buf = rec.anBuf;
    rec.an.getFloatTimeDomainData(buf);
    let sum = 0;
    for (let i = 0; i < buf.length; i++) sum += buf[i] * buf[i];
    const rms = Math.sqrt(sum / buf.length);
    rec.levels.shift();
    rec.levels.push(Math.min(1, Math.max(0, (20 * Math.log10(rms + 1e-9) + 60) / 50)));
    for (let i = 0; i < BARS; i++) {
      level.children[i].style.transform = `scaleY(${(4 + 26 * rec.levels[i]) / 30})`;
    }
    const sec = Math.floor((performance.now() - rec.t0) / 1000);
    if (sec !== rec.lastSec) {
      rec.lastSec = sec;
      time.textContent = `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, '0')}`;
    }
    tickTimer = setTimeout(tick, 80);
  }

  async function finish(keep) {
    const s = rec;
    if (!s) return;
    rec = null;
    clearTimeout(s.cap);
    clearTimeout(tickTimer);
    tickTimer = 0;
    s.proc.onaudioprocess = null;
    s.proc.disconnect();
    s.stream.getTracks().forEach((t) => t.stop());
    s.ctx.close();
    s.recording = false;
    if (!keep) {
      s.dropped = true;
      s.abort?.abort();
      clearTimeout(s.endTimer);
      if (s.ws) {
        if (s.ws.readyState === WebSocket.OPEN) s.ws.send(JSON.stringify({ type: 'drop' }));
        try { s.ws.close(); } catch {}
        s.ws = null;
      }
      s.chunks = [];
      s.samples = 0;
      s.slots.clear();
      s.failed = [];
      s.partial = '';
      if (!destroyed && input.value === s.value) input.value = s.draft;
      return show('idle');
    }
    if (s.voiceNote) {
      const chunks = s.chunks;
      const total = s.samples;
      s.chunks = [];
      s.samples = 0;
      if (total < Math.round(WAV_RATE * 0.2)) return show('idle');
      busy = true;
      show('busy');
      try {
        const wav = encodeWav16(chunks, WAV_RATE);
        chunks.length = 0;
        const file = new File([wav], 'voice-note.wav', { type: 'audio/wav' });
        if (onVoiceNote) onVoiceNote(file);
        else window.dispatchEvent(new CustomEvent('seimei:voice-note', { detail: file }));
      } catch {
        snack("Couldn't encode the voice note");
      } finally {
        busy = false;
        show('idle');
      }
      return;
    }
    busy = true;
    show('busy');
    if (s.ws) {
      s.ending = true;
      if (s.wsReady && s.ws.readyState === WebSocket.OPEN) {
        s.ws.send(JSON.stringify({ type: 'end' }));
      }
      s.endTimer = setTimeout(() => finishStream(s), 3000);
      return;
    }
    s.cut.end();
    flush(s);
  }

  function send(s, seq, frames) {
    const slot = { done: false, cancelled: false, shown: false, text: '', wav: null };
    s.slots.set(seq, slot);
    if (s.recording) paint(s);
    let pcm = new Float32Array(frames.length * s.per);
    frames.forEach((f, i) => pcm.set(f, i * s.per));
    frames = null;
    (async () => {
      try {
        const wav = await toWav(pcm, s.rate);
        pcm = null;
        if (s.dropped || slot.cancelled) return;
        slot.wav = wav;
        slot.text = await ask(wav, s);
        slot.wav = null;
      } catch {
        pcm = null;
        slot.failed = true;
      }
      slot.done = true;
      flush(s);
    })();
  }

  function cancel(s, seq) {
    const slot = s.slots.get(seq);
    if (!slot || slot.shown) return false;
    slot.cancelled = true;
    slot.wav = null;
    if (s.recording) paint(s);
    return true;
  }

  function flush(s) {
    if (s.dropped) return;
    while (s.slots.has(s.next)) {
      const slot = s.slots.get(s.next);
      if (!slot.cancelled) {
        if (!slot.done) return;
        slot.shown = true;
        if (slot.failed) s.failed.push(slot.wav);
        else if (slot.text) insert(slot.text, s);
      }
      slot.wav = null;
      s.slots.delete(s.next);
      s.next++;
    }
    if (s.recording) return paint(s);
    if (s.next < s.cut.seq) return;
    dictated = `${dictated} ${s.said}`.trim();
    busy = false;
    show('idle');
    if (s.said && !destroyed && document.activeElement !== input) {
      input.focus();
      input.setSelectionRange(s.at, s.at);
    }
    const lost = s.failed.filter(Boolean);
    if (lost.length) snack(lost.length > 1 ? `Couldn't transcribe ${lost.length} phrases` : "Couldn't transcribe", { label: 'Retry', run: () => retry(lost) });
    else if (s.failed.length) snack("Couldn't read the recording");
  }

  async function retry(wavs) {
    if (busy || rec || destroyed) return;
    busy = true;
    show('busy');
    const s = { at: input.selectionEnd ?? input.value.length };
    const lost = [];
    for (const w of wavs) {
      try {
        const text = await ask(w, s);
        if (text) {
          insert(text, s);
          dictated = `${dictated} ${text}`.trim();
        }
      } catch {
        lost.push(w);
      }
    }
    busy = false;
    show('idle');
    if (lost.length) snack("Couldn't transcribe", { label: 'Retry', run: () => retry(lost) });
  }

  async function ask(wav, s) {
    const signal = s.abort?.signal;
    if (signal?.aborted) throw new Error('aborted');
    const draft = input.value.slice(0, s.at).slice(-2000);
    const chatId = typeof chat === 'function' ? chat() : chat;
    const hint = { client: 'web', chat: chatId, screen, draft };
    const h = JSON.stringify(hint).replace(/[\u0080-\uffff]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
    const go = async () => {
      const r = await fetch('api/asr', { method: 'POST', headers: { 'Content-Type': 'audio/wav', 'X-Seimei-Asr': h }, body: wav, signal });
      if (r.status === 401) toLogin();
      if (!r.ok) throw new Error(`${r.status}`);
      return ((await r.json()).text || '').trim();
    };
    const first = go();
    let slowTimer = 0;
    const late = new Promise((ok) => { slowTimer = setTimeout(ok, SLOW_MS, null); });
    const r = await Promise.race([first.then((text) => ({ text }), () => ({ failed: true })), late]);
    clearTimeout(slowTimer);
    if (signal?.aborted) throw new Error('aborted');
    if (r?.text !== undefined) return r.text;
    return r ? go() : Promise.any([first, go()]);
  }

  function insert(text, s) {
    if (destroyed) return;
    const at = Math.min(s.at, input.value.length);
    const before = input.value.slice(0, at), after = input.value.slice(at);
    const lead = before && !/\s$/.test(before) ? ' ' : '', trail = after && !/^\s/.test(after) ? ' ' : '';
    input.value = before + lead + text + trail + after;
    s.fresh = at + lead.length;
    s.at = s.fresh + text.length;
    s.said = `${s.said || ''} ${text}`.trim();
    s.value = input.value;
    say(`Dictated: ${text}`);
    if (s.recording) return input.dispatchEvent(new Event('input'));
    input.focus();
    input.setSelectionRange(s.at, s.at);
    input.dispatchEvent(new Event('input'));
    field.classList.add('fresh');
    clearTimeout(fadeTimer);
    fadeTimer = setTimeout(() => field.classList.remove('fresh'), 2000);
  }

  mic.addEventListener('click', () => (rec ? finish(true) : start()));
  drop.addEventListener('click', () => finish(false));
  const onUnload = () => { if (rec) finish(false); };
  if (typeof window !== 'undefined') window.addEventListener('pagehide', onUnload);

  const api = {
    syncAvailable,
    destroy() {
      destroyed = true;
      clearTimeout(fadeTimer);
      clearTimeout(tickTimer);
      tickTimer = 0;
      if (typeof window !== 'undefined') window.removeEventListener('pagehide', onUnload);
      instances.delete(api);
      if (rec) finish(false);
    },
  };
  instances.add(api);
  syncAvailable();
  return api;
}

// A message went out: if part of it was dictated, the server compares what the user changed.
export function sentDictated(text) {
  if (!dictated) return;
  const said = dictated;
  dictated = '';
  if (said !== text.trim()) post('api/asr/edit', { dictated: said, sent: text }).catch(() => {});
}

// Main chat composer binding.
const mainInput = typeof document !== 'undefined' ? $('input') : null;
if (mainInput) {
  createMic({
    input: mainInput,
    field: mainInput.closest('.field'),
    attach: $('attach'),
    mic: $('mic'),
    drop: $('mic-drop'),
    level: $('mic-level'),
    time: $('mic-time'),
    live: $('mic-live'),
    chat: () => S.activeThread || 'seimei',
    screen: 'chat',
  });
}

// The mic shows when the server has a key and the browser can record (https or localhost).
if (typeof window !== 'undefined' && window.isSecureContext && navigator.mediaDevices?.getUserMedia && window.AudioContext) {
  fetch('api/asr').then((r) => (r.ok ? r.json() : {})).then((j) => {
    asrEnabled = !!j.enabled;
    canStream = !!j.streaming;
    asrMode = j.mode || 'transcribe';
    for (const inst of instances) inst.syncAvailable();
  }).catch(() => {});
}
