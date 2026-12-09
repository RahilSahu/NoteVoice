/* NoteVoice.ai — local-first console.
 * No build step, no framework, no external requests. Talks only to the
 * gateway on the same origin.
 */
'use strict';

/* ----------------------------------------------------------------- utils */
const el = (sel) => document.querySelector(sel);
const esc = (value) =>
  String(value ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');

const PLATFORM = { name: 'notevoice' };

function fmtDuration(ms) {
  const total = Math.max(0, Math.round((ms || 0) / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  return h > 0 ? `${h}h ${m}m` : `${m}m ${String(s).padStart(2, '0')}s`;
}

function fmtDate(iso) {
  if (!iso) return '—';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function fmtBytes(bytes) {
  if (!bytes) return '0 MB';
  const mb = bytes / (1024 * 1024);
  return mb > 1024 ? `${(mb / 1024).toFixed(1)} GB` : `${mb.toFixed(1)} MB`;
}

let toastTimer = null;
function toast(message, isError = false) {
  const node = el('#toast');
  node.textContent = message;
  node.classList.toggle('error', isError);
  node.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.classList.remove('show'), 3600);
}

function openModal(title, html) {
  el('#modal-title').textContent = title;
  el('#modal-body').innerHTML = html;
  el('#modal').classList.remove('hidden');
}
function closeModal() {
  el('#modal').classList.add('hidden');
  el('#modal-body').innerHTML = '';
}

/* ------------------------------------------------------------------ api */
const state = {
  view: 'dashboard',
  token: localStorage.getItem('notevoice_token') || '',
  info: null,
  engine: null,
  meetings: [],
  meeting: null,
  meetingId: null,
  voices: [],
  generations: [],
  captures: [],
  active: null,
  timer: null,
  sse: null,
  events: [],
  meetingTab: 'summary',
  chatLogs: {},
  meetingQuery: '',
};

async function api(path, options = {}) {
  const headers = { ...(options.headers || {}) };
  if (state.token) headers.Authorization = `Bearer ${state.token}`;
  let body = options.body;
  if (body && !(body instanceof FormData) && typeof body !== 'string') {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(body);
  }
  const response = await fetch(path, { ...options, headers, body });
  if (!response.ok) {
    let message = `${response.status} ${response.statusText}`;
    try {
      const payload = await response.json();
      if (payload && payload.error) message = payload.error;
    } catch (_) {
      /* keep status text */
    }
    const error = new Error(message);
    error.status = response.status;
    throw error;
  }
  return response;
}

const getJson = async (path) => (await api(path)).json();
const postJson = async (path, body, method = 'POST') => (await api(path, { method, body })).json();

async function loadInfo() {
  state.info = await getJson('/api/v1/system/info');
  return state.info;
}

async function loadEngine() {
  try {
    state.engine = await getJson('/api/v1/system/engines');
  } catch (_) {
    state.engine = null;
  }
  return state.engine;
}

/* --------------------------------------------------------------- router */
const VIEW_META = {
  dashboard: ['Home', 'Your local meeting and voice workspace.'],
  record: ['Record', 'Capture this machine’s audio — nothing leaves the room.'],
  meetings: ['Meetings', 'Transcripts, speakers, summaries and grounded answers.'],
  voices: ['Voices', 'Presets and cloned voices with personas.'],
  studio: ['Studio', 'Synthesise speech with effects, takes and versions.'],
  stories: ['Stories', 'Multi-track timeline for conversations, podcasts and narratives.'],
  dubbing: ['Dubbing', 'Re-voice a video in another language — transcribe, translate, voice, mix.'],
  captures: ['Captures', 'Dictation history with local refinement.'],
  actions: ['Actions', 'Every action item from every meeting, with owners and due dates.'],
  models: ['Models', 'Open-source models on this machine — download, verify, go offline.'],
  settings: ['Settings', 'Privacy posture, engines, keys and integrations.'],
};

const VIEW_RENDERERS = {
  dashboard: renderDashboard,
  record: renderRecord,
  meetings: renderMeetings,
  voices: renderVoices,
  studio: renderStudio,
  stories: renderStories,
  dubbing: renderDubbing,
  captures: renderCaptures,
  actions: renderActions,
  models: renderModels,
  settings: renderSettings,
};

function setView(view) {
  state.view = view;
  if (view !== 'meetings') state.meetingId = null;
  if (view !== 'stories') state.storyId = null;
  if (view !== 'dubbing') state.dubId = null;
  document.querySelectorAll('#nav button').forEach((button) => {
    const active = button.dataset.view === view;
    button.classList.toggle('active', active);
    if (active) button.setAttribute('aria-current', 'page');
    else button.removeAttribute('aria-current');
  });
  const [title, subtitle] = VIEW_META[view];
  el('#view-title').textContent = title;
  el('#view-subtitle').textContent = subtitle;
  document.title = `${title} · NoteVoice.ai`;
  render();
}

// Renders overlap whenever the user switches views while a slow request is in
// flight. Only the newest render may own the panel; a stale one that finishes
// later re-renders the current view instead of leaving old content on screen.
let renderSeq = 0;

async function render() {
  const seq = ++renderSeq;
  const renderer = VIEW_RENDERERS[state.view];
  el('#view').innerHTML =
    '<div class="skeleton" aria-hidden="true"><span></span><span></span><span></span></div>';
  try {
    await renderer();
    const needs = { record: ['transcription'], studio: ['speech'], stories: ['speech'], captures: ['dictation'] }[state.view];
    if (needs && seq === renderSeq) readinessBanner(needs);
    if ((state.view === 'dashboard' || state.view === 'record') && seq === renderSeq) topBanners();
  } catch (error) {
    // The view the user moved away from failed: its newer render owns the panel.
    if (seq !== renderSeq) return;
    // A gateway behind a proxy is never a loopback peer, so it always needs a
    // key. Offer the field right here instead of sending users to a Settings
    // page that cannot load without authentication.
    if (error.status === 401) {
      el('#view').innerHTML = `<div class="card narrow">
        <h2>This gateway needs an API key</h2>
        <p class="muted">${esc(error.message)}</p>
        <div class="field mt-3"><label>API key</label>
          <input id="unlock-key" type="password" placeholder="nv_…" value="${esc(state.token)}" />
        </div>
        <div class="row tight">
          <button class="btn primary" id="unlock-save">Unlock</button>
          <button class="btn ghost" id="unlock-help">Where do I get one?</button>
        </div>
        <p class="muted mt-3" id="unlock-note"></p>
      </div>`;
      el('#unlock-save').addEventListener('click', () => {
        const key = el('#unlock-key').value.trim();
        if (!key) return toast('Paste an API key first', true);
        state.token = key;
        try {
          localStorage.setItem('notevoice_token', key);
        } catch (_) {
          /* storage may be disabled */
        }
        toast('Key saved for this browser');
        refreshEnginePill();
        render();
      });
      el('#unlock-help').addEventListener('click', () => {
        el('#unlock-note').textContent =
          'Create one with `notevoice keys --name ui` on the host, or set NOTEVOICE_API_KEY before ' +
          'starting the gateway; it is printed once on first start when auth is required.';
      });
      el('#unlock-key').addEventListener('keydown', (event) => {
        if (event.key === 'Enter') el('#unlock-save').click();
      });
      return;
    }
    el('#view').innerHTML = `<div class="card"><h2>Could not load this view</h2>
      <p class="muted">${esc(error.message)}</p>
      <p class="muted">Check that the gateway is running, and set an API key under Settings if auth is required.</p></div>`;
    return;
  }
  // This renderer has already painted; put the current view back on top of it.
  if (seq !== renderSeq) render();
}

async function refreshEnginePill() {
  const pill = el('#engine-pill');
  pill.className = 'pill';
  pill.textContent = 'engine: checking…';
  try {
    const health = await getJson('/healthz?deep=true');
    const reachable = health.engine && health.engine.reachable;
    pill.textContent = reachable ? 'engine: ready' : 'engine: offline';
    pill.classList.add(reachable ? 'ok' : 'bad');
    if (health.privacy) {
      el('#privacy-line').textContent = `telemetry ${health.privacy.telemetry ? 'on' : 'off'} · no egress`;
    }
  } catch (_) {
    pill.textContent = 'gateway: unreachable';
    pill.classList.add('bad');
  }
}

/* ------------------------------------------------------------ dashboard */
async function renderDashboard() {
  const [info, meetings, readiness, calendar] = await Promise.all([
    loadInfo(),
    getJson('/api/v1/meetings?limit=6'),
    getJson('/api/v1/readiness').catch(() => null),
    calendarCard(),
  ]);
  const stats = info.stats || {};

  const kpis = [
    ['Meetings', stats.meetings || 0],
    ['Transcript lines', stats.segments || 0],
    ['Voice profiles', stats.voices || 0],
    ['Generations', stats.generations || 0],
    ['Audio on disk', fmtBytes(stats.audio_bytes || 0)],
  ];

  const recent = meetings.meetings.length
    ? meetings.meetings
        .map(
          (meeting) => `<div class="item" data-meeting="${esc(meeting.id)}">
            <div><div class="title">${esc(meeting.title)}</div>
            <div class="meta">${fmtDate(meeting.started_at)} · ${fmtDuration(meeting.duration_ms)}</div></div>
            <span class="badge ${meeting.status === 'completed' ? 'ok' : ''}">${esc(meeting.status)}</span>
          </div>`,
        )
        .join('')
    : '<p class="empty">No meetings yet. Start one from Record.</p>';

  el('#view').innerHTML = `
    <div class="hero">
      <div>
        <p class="eyebrow">On this host</p>
        <h2>Good to see you. ${stats.meetings ? `${stats.meetings} meeting${stats.meetings === 1 ? '' : 's'} in your archive.` : 'Start your first meeting.'}</h2>
        <p>Record a call, import a file, or ask a question across past transcripts. Audio, models and answers stay on this machine.</p>
      </div>
      <div class="hero-actions">
        <button class="btn primary" data-action="hero-record">Start recording</button>
        <button class="btn ghost" data-action="hero-search">Search archive</button>
      </div>
    </div>
    <div class="mb-4">${readinessCards(readiness, true)}</div>
    <div class="grid cols-3">${kpis
      .map(([label, value]) => `<div class="card kpi"><strong>${esc(value)}</strong><small>${esc(label)}</small></div>`)
      .join('')}</div>
    <div class="grid cols-2 mt-4">
      <div class="card">
        <div class="card-head"><h2>Recent meetings</h2><button class="btn sm primary" data-action="new-meeting">New meeting</button></div>
        <div class="list">${recent}</div>
      </div>
      ${calendar}
    </div>
    <div class="card mt-4">
      <h2>Privacy posture</h2>
      <div class="grid cols-2">
        <div>
          <p class="muted">Data directory</p>
          <p class="mono">${esc(info.data_dir)}</p>
          <p class="muted">Telemetry</p>
          <p><span class="badge ${info.telemetry ? 'err' : 'ok'}">${info.telemetry ? 'enabled' : 'disabled'}</span></p>
        </div>
        <div>
          <p class="muted">Network egress</p>
          <p>${readiness && readiness.offline
            ? '<span class="badge ok">none</span> offline mode is on — no downloads, no cloud providers.'
            : '<span class="badge ok">none by default</span> only model downloads you start; audio and transcripts never leave.'}</p>
          <p class="muted">Auth</p>
          <p><span class="badge ${info.require_auth ? 'ok' : 'warn'}">${info.require_auth ? 'API key required' : 'loopback trust'}</span></p>
        </div>
      </div>
    </div>`;

  el('#view').querySelectorAll('[data-meeting]').forEach((node) => {
    node.addEventListener('click', () => {
      state.meetingId = node.dataset.meeting;
      setView('meetings');
    });
  });
  bindCalendar(el('#view'));
  bindHubButtons(el('#view'));
  el('#view')
    .querySelectorAll('[data-action="new-meeting"], [data-action="hero-record"]')
    .forEach((button) => button.addEventListener('click', () => setView('record')));
  el('#view')
    .querySelectorAll('[data-action="hero-search"]')
    .forEach((button) => button.addEventListener('click', () => el('#search-open').click()));
}

/* --------------------------------------------------------------- record */
function encodeWav(samples, sampleRate) {
  const buffer = new ArrayBuffer(44 + samples.length * 2);
  const view = new DataView(buffer);
  const writeString = (offset, text) => {
    for (let i = 0; i < text.length; i += 1) view.setUint8(offset + i, text.charCodeAt(i));
  };
  writeString(0, 'RIFF');
  view.setUint32(4, 36 + samples.length * 2, true);
  writeString(8, 'WAVE');
  writeString(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeString(36, 'data');
  view.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i += 1) {
    const clamped = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(44 + i * 2, clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff, true);
  }
  return new Blob([view], { type: 'audio/wav' });
}

function createMicRecorder(options = {}) {
  const onChunk = typeof options.onChunk === 'function' ? options.onChunk : null;
  const onLevel = typeof options.onLevel === 'function' ? options.onLevel : null;
  let streams = [];
  let context = null;
  let processor = null;
  let analyser = null;
  let levelTimer = null;
  let chunks = [];
  let rate = 16000;
  let liveChunks = [];
  let liveSamples = 0;
  let systemActive = false;

  const pushLevel = () => {
    if (!analyser || !onLevel) return;
    const data = new Uint8Array(analyser.fftSize);
    analyser.getByteTimeDomainData(data);
    let sum = 0;
    for (let i = 0; i < data.length; i += 1) {
      const value = (data[i] - 128) / 128;
      sum += value * value;
    }
    onLevel(Math.min(1, Math.sqrt(sum / data.length) * 4));
  };

  return {
    systemActive() {
      return systemActive;
    },
    async start() {
      if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
        throw new Error('Microphone capture needs a secure context (https or localhost).');
      }
      const audioConstraints = { channelCount: 1, echoCancellation: true, noiseSuppression: true };
      if (options.deviceId) audioConstraints.deviceId = { exact: options.deviceId };
      let mic;
      try {
        mic = await navigator.mediaDevices.getUserMedia({ audio: audioConstraints });
      } catch (error) {
        if (!options.deviceId) throw error;
        // The saved microphone is gone (unplugged): fall back to the default one.
        delete audioConstraints.deviceId;
        mic = await navigator.mediaDevices.getUserMedia({ audio: audioConstraints });
      }
      streams = [mic];
      // Optional system audio: the browser routes a shared tab/screen's audio
      // into the same recording, so the other participants are captured too.
      if (options.systemAudio && navigator.mediaDevices.getDisplayMedia) {
        try {
          const display = await navigator.mediaDevices.getDisplayMedia({ audio: true, video: true });
          display.getVideoTracks().forEach((track) => track.stop());
          if (display.getAudioTracks().length) {
            streams.push(display);
            systemActive = true;
          } else {
            display.getTracks().forEach((track) => track.stop());
          }
        } catch (_) {
          // The picker was dismissed: keep capturing the microphone alone.
        }
      }
      context = new AudioContext({ sampleRate: 16000 });
      rate = context.sampleRate || 16000;
      const bus = context.createGain();
      bus.gain.value = 1;
      streams.forEach((stream) => context.createMediaStreamSource(stream).connect(bus));
      analyser = context.createAnalyser();
      analyser.fftSize = 256;
      bus.connect(analyser);
      processor = context.createScriptProcessor(4096, 1, 1);
      chunks = [];
      liveChunks = [];
      liveSamples = 0;
      let pending = [];
      let pendingSamples = 0;
      let seq = 0;
      processor.onaudioprocess = (event) => {
        const block = new Float32Array(event.inputBuffer.getChannelData(0));
        chunks.push(block);
        if (options.recoveryId) {
          pending.push(block);
          pendingSamples += block.length;
          if (pendingSamples >= rate * 2) {
            const pcm = new Int16Array(pendingSamples);
            let at = 0;
            pending.forEach((part) => {
              for (let i = 0; i < part.length; i += 1) pcm[at + i] = Math.max(-32768, Math.min(32767, part[i] * 32767));
              at += part.length;
            });
            pending = [];
            pendingSamples = 0;
            recoveryStore.append(options.recoveryId, seq, pcm, rate);
            seq += 1;
          }
        }
        if (!onChunk) return;
        liveChunks.push(block);
        liveSamples += block.length;
        if (liveSamples < rate * 2) return;
        const merged = new Float32Array(liveSamples);
        let at = 0;
        liveChunks.forEach((part) => {
          merged.set(part, at);
          at += part.length;
        });
        liveChunks = [];
        liveSamples = 0;
        onChunk(encodeWav(merged, rate));
      };
      bus.connect(processor);
      processor.connect(context.destination);
      if (onLevel) levelTimer = setInterval(pushLevel, 110);
    },
    async stop() {
      if (levelTimer) {
        clearInterval(levelTimer);
        levelTimer = null;
      }
      if (processor) processor.disconnect();
      streams.forEach((stream) => stream.getTracks().forEach((track) => track.stop()));
      if (context && context.state !== 'closed') await context.close();
      const total = chunks.reduce((sum, chunk) => sum + chunk.length, 0);
      const samples = new Float32Array(total);
      let offset = 0;
      chunks.forEach((chunk) => {
        samples.set(chunk, offset);
        offset += chunk.length;
      });
      chunks = [];
      return encodeWav(samples, rate);
    },
    seconds() {
      const total = chunks.reduce((sum, chunk) => sum + chunk.length, 0);
      return total / rate;
    },
  };
}

function stopTimer() {
  if (state.timer) {
    clearInterval(state.timer);
    state.timer = null;
  }
}

async function renderRecord() {
  const active = state.active;
  el('#view').innerHTML = active
    ? `<div class="grid cols-2">
        <div class="card">
          <div class="card-head">
            <h2><span class="rec-dot"></span>${esc(active.meeting.title)}</h2>
            <span class="pill" id="rec-timer">${fmtDuration(active.elapsed)}</span>
          </div>
          <p class="muted" id="rec-status">${esc(active.status)}</p>
          <div class="meter" id="rec-meter">${'<span></span>'.repeat(32)}</div>
          <div class="row tight mt-4">
            <button class="btn primary" data-action="stop-record" ${active.stopping ? 'disabled' : ''}>Stop &amp; transcribe</button>
            <button class="btn ghost" data-action="add-line">Add line</button>
            <button class="btn danger" data-action="end-meeting">End meeting</button>
          </div>
          <div class="divider"></div>
          <label>Import audio instead</label>
          <div class="row tight">
            <input type="file" id="audio-upload" accept="audio/*" />
            <button class="btn" data-action="upload-audio">Transcribe file</button>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><h2>Live transcript</h2><span class="badge ok">on-device</span></div>
          <div class="transcript" id="rec-transcript"><p class="empty">Lines appear here as they are recognised. Stop the recording to transcribe the full file.</p></div>
        </div>
      </div>`
    : `<div class="grid cols-2">
        <div class="card">
          <h2>Start a recording</h2>
          <p class="muted">Audio is captured in this browser, transcribed by the local engine and written to your data directory. Nothing is uploaded.</p>
          <div class="field mt-4"><label>Title</label><input id="meeting-title" value="${esc(state.prefillTitle || 'Team sync')}" /></div>
          ${await microphoneOptions()}
          <div class="field"><label>Language</label>
            <select id="meeting-language">
              <option value="auto">Auto-detect</option><option value="en">English</option>
              <option value="es">Spanish</option><option value="fr">French</option>
              <option value="de">German</option><option value="hi">Hindi</option>
              <option value="ja">Japanese</option>
            </select>
          </div>
          <label class="toggle-row"><input type="checkbox" id="live-captions" checked /> Live captions while recording</label>
          <label class="toggle-row"><input type="checkbox" id="system-audio" ${state.prefillSystem ? 'checked' : ''} /> Also capture system audio (share a tab or screen with audio)</label>
          <button class="btn primary mt-2" data-action="start-record">Start recording</button>
        </div>
        <div class="card">
          <h2>Or import a recording</h2>
          <p class="muted">Any WAV, MP3 or M4A from a phone, camera or existing recorder — transcribed and speaker-labelled locally.</p>
          <div class="field mt-4"><input type="file" id="import-audio" accept="audio/*" /></div>
          <button class="btn" data-action="import-only">Transcribe file</button>
          <div class="divider"></div>
          <h3>How capture works here</h3>
          <ul class="muted bullets">
            <li>Browser microphone → 16 kHz WAV → local engine.</li>
            <li>System audio comes from a tab/screen share with audio enabled.</li>
            <li>Everything stays on this host; the gateway is on loopback.</li>
          </ul>
        </div>
      </div>`;

  const view = el('#view');
  const onStart = view.querySelector('[data-action="start-record"]');
  if (onStart) {
    onStart.addEventListener('click', async () => {
      const title = el('#meeting-title').value.trim() || 'Untitled meeting';
      const language = el('#meeting-language').value;
      const micSelect = el('#mic-device');
      const deviceId = micSelect ? micSelect.value : '';
      try {
        localStorage.setItem(MIC_KEY, deviceId);
      } catch (_) {
        /* ignore */
      }
      try {
        const prefilled = state.prefillMeeting;
        state.prefillMeeting = null;
        state.prefillTitle = '';
        state.prefillSystem = false;
        const meeting = prefilled && prefilled.title === title
          ? prefilled
          : await postJson('/api/v1/meetings', { title, language, platform: PLATFORM.name });
        const recoveryId = `rec-${Date.now()}`;
        await recoveryStore.begin({ id: recoveryId, meetingId: meeting.id, title, started: Date.now(), rate: 16000 });
        const liveBox = el('#live-captions');
        const live = !liveBox || liveBox.checked;
        const systemBox = el('#system-audio');
        const wantSystem = Boolean(systemBox && systemBox.checked);
        const onChunk = live ? (blob) => pushLiveChunk(meeting.id, blob) : null;
        const onLevel = (level) => {
          const meter = el('#rec-meter');
          if (!meter) return;
          const bars = meter.children;
          for (let i = 0; i < bars.length; i += 1) {
            const shape = bars.length > 1 ? 1 - Math.abs(i - bars.length / 2) / (bars.length / 2) : 1;
            const height = Math.max(6, Math.min(100, level * 130 * (0.45 + shape * 0.8)));
            bars[i].style.height = `${height}%`;
          }
        };
        state.active = {
          meeting,
          recorder: createMicRecorder({ onChunk, onLevel, systemAudio: wantSystem, deviceId, recoveryId }),
          recoveryId,
          elapsed: 0,
          status: 'Starting microphone…',
          stopping: false,
          live,
        };
        await state.active.recorder.start();
        state.active.status = state.active.recorder.systemActive()
          ? 'Recording microphone + system audio — stop to transcribe'
          : 'Recording locally — stop to transcribe';
        if (wantSystem && !state.active.recorder.systemActive()) {
          toast('System audio was not shared — recording the microphone only');
        }
        stopTimer();
        state.timer = setInterval(() => {
          if (!state.active) return stopTimer();
          state.active.elapsed = state.active.recorder.seconds() * 1000;
          const meter = el('#rec-timer');
          if (meter) meter.textContent = fmtDuration(state.active.elapsed);
        }, 500);
        toast('Recording started');
        render();
      } catch (error) {
        toast(error.message, true);
      }
    });
    const onImport = view.querySelector('[data-action="import-only"]');
    if (onImport) {
      onImport.addEventListener('click', async (event) => {
        const input = el('#import-audio');
        if (!input || !input.files.length) return toast('Choose an audio file first', true);
        const button = event.currentTarget;
        button.disabled = true;
        button.innerHTML = '<span class="spinner"></span>Transcribing';
        try {
          const file = input.files[0];
          const meeting = await postJson('/api/v1/meetings', {
            title: file.name.replace(/\.[^.]+$/, ''),
            platform: PLATFORM.name,
          });
          const form = new FormData();
          form.append('audio', file);
          form.append('diarize', 'true');
          const result = await postJson(`/api/v1/meetings/${meeting.id}/transcribe`, form);
          toast(`Transcribed ${result.segments.length} segment(s)`);
          state.meetingId = meeting.id;
          state.meetingTab = 'transcript';
          setView('meetings');
        } catch (error) {
          toast(error.message, true);
          button.disabled = false;
          button.textContent = 'Transcribe file';
        }
      });
    }
    return;
  }

  // Recording or ended session: show the transcript and wire actions.
  if (active) {
    try {
      const detail = await getJson(`/api/v1/meetings/${active.meeting.id}`);
      const list = el('#rec-transcript');
      if (list && detail.segments.length) {
        list.innerHTML = detail.segments.map(segmentHtml).join('');
      }
    } catch (_) {
      /* transcript is optional */
    }
  }

  const stopButton = view.querySelector('[data-action="stop-record"]');
  if (stopButton) {
    stopButton.addEventListener('click', async () => {
      if (!state.active || state.active.stopping) return;
      state.active.stopping = true;
      state.active.status = 'Transcribing locally…';
      stopTimer();
      render();
      try {
        const blob = await state.active.recorder.stop();
        const form = new FormData();
        form.append('audio', blob, 'recording.wav');
        form.append('language', state.active.meeting.language || 'auto');
        form.append('diarize', 'true');
        const result = await postJson(`/api/v1/meetings/${state.active.meeting.id}/transcribe`, form);
        state.active.status = `Transcribed ${result.segments.length} segment(s) with ${esc(result.model)}`;
        recoveryStore.finish(state.active.recoveryId);
        state.active.stopping = false;
        toast('Transcription complete');
        render();
      } catch (error) {
        state.active.stopping = false;
        state.active.status = 'Transcription failed';
        toast(error.message, true);
        render();
      }
    });
  }

  view.querySelectorAll('[data-action="upload-audio"]').forEach((button) => {
    button.addEventListener('click', async () => {
      const input = el('#audio-upload');
      if (!input || !input.files.length) return toast('Choose an audio file first', true);
      button.disabled = true;
      button.innerHTML = '<span class="spinner"></span>Transcribing';
      try {
        const meeting = state.active
          ? state.active.meeting
          : await postJson('/api/v1/meetings', { title: input.files[0].name, platform: PLATFORM.name });
        const form = new FormData();
        form.append('audio', input.files[0]);
        form.append('diarize', 'true');
        const result = await postJson(`/api/v1/meetings/${meeting.id}/transcribe`, form);
        toast(`Transcribed ${result.segments.length} segment(s)`);
        const detail = await getJson(`/api/v1/meetings/${meeting.id}`);
        const list = el('#rec-transcript');
        if (list) list.innerHTML = detail.segments.map(segmentHtml).join('') || '<p class="empty">No speech detected.</p>';
      } catch (error) {
        toast(error.message, true);
      } finally {
        button.disabled = false;
        button.textContent = 'Transcribe file';
      }
    });
  });

  view.querySelectorAll('[data-action="add-line"]').forEach((button) => {
    button.addEventListener('click', () => {
      if (!state.active) return;
      openModal(
        'Add transcript line',
        `<div class="field"><label>Speaker</label><input id="line-speaker" value="Speaker 1" /></div>
         <div class="field"><label>Text</label><textarea id="line-text" placeholder="What was said"></textarea></div>
         <button class="btn primary" id="line-save">Save line</button>`,
      );
      el('#line-save').addEventListener('click', async () => {
        const text = el('#line-text').value.trim();
        if (!text) return toast('Text is required', true);
        const start = state.active.elapsed || 0;
        try {
          await postJson(`/api/v1/meetings/${state.active.meeting.id}/segments`, {
            start_ms: start,
            end_ms: start + 2500,
            speaker: el('#line-speaker').value.trim() || 'Speaker 1',
            text,
            source: 'manual',
          });
          closeModal();
          toast('Line added');
          render();
        } catch (error) {
          toast(error.message, true);
        }
      });
    });
  });

  view.querySelectorAll('[data-action="end-meeting"]').forEach((button) => {
    button.addEventListener('click', async () => {
      if (!state.active) return;
      stopTimer();
      try {
        if (state.active.recorder && state.active.elapsed === 0) {
          await state.active.recorder.stop().catch(() => {});
        }
        const ended = new Date().toISOString();
        await api(`/api/v1/meetings/${state.active.meeting.id}`, {
          method: 'PATCH',
          body: { ended_at: ended },
        });
        const id = state.active.meeting.id;
        state.active = null;
        state.meetingId = id;
        toast('Meeting saved');
        setView('meetings');
      } catch (error) {
        toast(error.message, true);
      }
    });
  });
}

/// Sends a 2-second chunk to the streaming endpoint and appends new lines as
/// they are recognised. A dropped chunk never interrupts the recording.
async function pushLiveChunk(meetingId, blob) {
  if (!state.active || state.active.stopping) return;
  const form = new FormData();
  form.append('audio', blob, 'chunk.wav');
  form.append('language', state.active.meeting.language || 'auto');
  try {
    const result = await postJson(`/api/v1/meetings/${meetingId}/stream`, form);
    const list = el('#rec-transcript');
    if (!list) return;
    const empty = list.querySelector('.empty');
    if (empty) empty.remove();
    (result.segments || []).forEach((segment) => {
      list.insertAdjacentHTML('beforeend', segmentHtml(segment));
    });
    const status = el('#rec-status');
    if (status && result.partial) status.textContent = result.partial.slice(-180);
  } catch (_) {
    /* live captions are best effort */
  }
}

function segmentHtml(segment) {
  const start = Math.round((segment.start_ms || 0) / 1000);
  const stamp = `${String(Math.floor(start / 60)).padStart(2, '0')}:${String(start % 60).padStart(2, '0')}`;
  return `<div class="segment" data-segment="${esc(segment.id)}">
    <div class="ts">${stamp}</div>
    <div>
      <button type="button" class="speaker speaker-btn" data-rename-speaker="${esc(segment.speaker || 'Speaker')}" title="Rename this speaker everywhere in the meeting">${esc(segment.speaker || 'Speaker')}</button>
      <p>${esc(segment.text)}</p>
      <div class="seg-actions">
        <button class="btn sm ghost" data-seg-edit="${esc(segment.id)}">Edit</button>
        <button class="btn sm ghost" data-seg-delete="${esc(segment.id)}">Delete</button>
      </div>
    </div>
  </div>`;
}

/* ------------------------------------------------------------- meetings */
async function renderMeetings() {
  if (state.meetingId) return renderMeetingDetail(state.meetingId);

  const query = state.meetingQuery || '';
  const data = await getJson(`/api/v1/meetings${query ? `?query=${encodeURIComponent(query)}` : ''}`);
  state.meetings = data.meetings;

  const rows = data.meetings.length
    ? data.meetings
        .map(
          (meeting) => `<div class="item" data-open="${esc(meeting.id)}">
            <div><div class="title">${esc(meeting.title)}</div>
            <div class="meta">${fmtDate(meeting.started_at)} · ${fmtDuration(meeting.duration_ms)} · ${esc(meeting.language)}</div></div>
            <span class="badge ${meeting.status === 'completed' ? 'ok' : ''}">${esc(meeting.status)}</span></div>`,
        )
        .join('')
    : '<p class="empty">No meetings match.</p>';

  el('#view').innerHTML = `
    <div class="card">
      <div class="row tight mb-3">
        <input id="meeting-search" placeholder="Search title or notes" value="${esc(query)}" />
        <button class="btn" data-action="search">Search</button>
        <button class="btn ghost" data-action="clear">Clear</button>
      </div>
      <div class="list">${rows}</div>
    </div>`;

  const view = el('#view');
  view.querySelectorAll('[data-open]').forEach((node) => {
    node.addEventListener('click', () => {
      state.meetingId = node.dataset.open;
      render();
    });
  });
  const runSearch = () => {
    state.meetingQuery = el('#meeting-search').value.trim();
    render();
  };
  view.querySelector('[data-action="search"]').addEventListener('click', runSearch);
  view.querySelector('[data-action="clear"]').addEventListener('click', () => {
    state.meetingQuery = '';
    render();
  });
  el('#meeting-search').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') runSearch();
  });
}

/* Render the small, predictable subset of Markdown the engine emits
 * (headings, lists, bold/italic, inline code, rules) into safe HTML. The text
 * is escaped first, so summaries can never inject markup. */
function renderMarkdown(source) {
  const lines = String(source || '').replace(/\r\n?/g, '\n').split('\n');
  const out = [];
  let list = null;
  const inline = (text) =>
    esc(text)
      .replace(/`([^`]+)`/g, '<code>$1</code>')
      .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
      .replace(/(^|[\s(])_([^_]+)_(?=[\s).,;:!?]|$)/g, '$1<em>$2</em>');
  const closeList = () => {
    if (list) {
      out.push(`</${list}>`);
      list = null;
    }
  };
  for (const raw of lines) {
    const line = raw.trimEnd();
    if (!line.trim()) {
      closeList();
      continue;
    }
    const heading = /^(#{1,4})\s+(.*)$/.exec(line);
    if (heading) {
      closeList();
      const level = Math.min(3, heading[1].length + 1);
      out.push(`<h${level}>${inline(heading[2])}</h${level}>`);
      continue;
    }
    if (/^(?:-{3,}|\*{3,})$/.test(line.trim())) {
      closeList();
      out.push('<hr />');
      continue;
    }
    const bullet = /^[-*•]\s+(.*)$/.exec(line);
    const numbered = /^\d+[.)]\s+(.*)$/.exec(line);
    if (bullet || numbered) {
      const kind = bullet ? 'ul' : 'ol';
      if (list !== kind) {
        closeList();
        out.push(`<${kind}>`);
        list = kind;
      }
      out.push(`<li>${inline((bullet || numbered)[1])}</li>`);
      continue;
    }
    closeList();
    out.push(`<p>${inline(line)}</p>`);
  }
  closeList();
  return out.join('');
}

async function renderMeetingDetail(id) {
  const [detail, voices, settings] = await Promise.all([
    getJson(`/api/v1/meetings/${id}`),
    getJson('/api/v1/voices'),
    getJson('/api/v1/settings').catch(() => ({})),
  ]);
  let customTemplates = [];
  try {
    customTemplates = JSON.parse(settings['summary.templates'] || '[]');
  } catch (_) {
    customTemplates = [];
  }
  state.meeting = detail;
  state.voices = voices.voices;
  state.chatLogs = state.chatLogs || {};
  if (!state.chatLogs[id]) state.chatLogs[id] = [];
  if (!state.meetingTab) state.meetingTab = 'summary';

  const meeting = detail.meeting;
  const segments = detail.segments;
  const summary = detail.summaries[0];

  const summaryHtml = summary
    ? `<div class="summary-md">${renderMarkdown(summary.content_md)}</div>
       <p class="muted mt-3">${esc(summary.provider)} · ${esc(summary.model)} · ${fmtDate(summary.created_at)}${summary.provider === 'local' ? ' · <a href="#" data-goto="models">install a local LLM for richer minutes</a>' : ''}</p>`
    : '<p class="empty">No summary yet. Generate one from the transcript — it runs on this host.</p>';

  const transcriptHtml = segments.length
    ? segments.map(segmentHtml).join('')
    : '<p class="empty">No transcript yet — import audio below.</p>';

  const log = state.chatLogs[id];
  const bubbles = log
    .map(
      (entry) =>
        `<div class="chat-bubble ${entry.who === 'You' ? 'me' : ''}"><span class="who">${esc(entry.who)}</span>${esc(entry.text)}${
          entry.cites && entry.cites.length
            ? `<ul>${entry.cites.map((cite) => `<li>${esc(cite)}</li>`).join('')}</ul>`
            : ''
        }</div>`,
    )
    .join('');

  el('#view').innerHTML = `
    <div class="detail-head">
      <div>
        <button class="btn ghost sm" data-action="back">← All meetings</button>
        <h2>${esc(meeting.title)}</h2>
        <div class="detail-meta">
          <span class="badge ${meeting.status === 'completed' ? 'ok' : ''}">${esc(meeting.status)}</span>
          <span>${fmtDate(meeting.started_at)}</span>
          <span>${fmtDuration(meeting.duration_ms)}</span>
          <span>${segments.length} lines</span>
          <span>${esc(meeting.language || 'auto')}</span>
        </div>
      </div>
      <div class="row tight">
        <button class="btn sm" data-action="export-md">Markdown</button>
        <button class="btn sm" data-action="export-srt">SRT</button>
        <button class="btn sm" data-action="export-vtt">VTT</button>
        <button class="btn sm" data-action="export-json">JSON</button>
        <button class="btn sm" data-action="export-pdf">PDF</button>
        <button class="btn sm" data-action="export-docx">DOCX</button>
        <button class="btn sm ghost" data-action="redact" title="Hide personal data and secrets">Redact…</button>
        <button class="btn sm ghost" data-action="translate" title="Translate the transcript with your local LLM">Translate…</button>
        <button class="btn sm danger" data-action="delete">Delete</button>
      </div>
    </div>
    <div class="detail-grid">
      <div class="card">
        <div class="tabs" id="detail-tabs">
          <button data-tab="summary" class="${state.meetingTab === 'summary' ? 'active' : ''}">Summary</button>
          <button data-tab="transcript" class="${state.meetingTab === 'transcript' ? 'active' : ''}">Transcript</button>
          <button data-tab="notes" class="${state.meetingTab === 'notes' ? 'active' : ''}">Notes</button>
        </div>
        <div id="detail-panel"></div>
      </div>
      <div class="card chat-panel">
        <div class="card-head"><h2>Ask this meeting</h2><span class="badge ok">on-device</span></div>
        <p class="muted chat-caption">Answers come from this transcript and cite the lines they use.</p>
        <div id="chat-log" class="chat-log">${bubbles || '<p class="chat-hint">Ask about decisions, owners or dates — answers cite the transcript lines they use.</p>'}</div>
        <div class="row tight">
          <input id="chat-question" placeholder="What did we agree about retention?" />
          <button class="btn primary" data-action="chat">Ask</button>
        </div>
        <div class="divider"></div>
        <div class="row tight">
          <select id="speak-voice">${voiceOptions()}</select>
          <button class="btn sm" data-action="speak">Speak transcript</button>
        </div>
      </div>
    </div>`;

  const view = el('#view');
  const go = (action, handler) =>
    view.querySelectorAll(`[data-action="${action}"]`).forEach((node) => node.addEventListener('click', handler));

  const panelHtml = () => {
    if (state.meetingTab === 'transcript') {
      return `<div class="card-head"><h2>Transcript</h2><span class="pill">${segments.length} lines</span></div>
        <div class="transcript" id="detail-transcript">${transcriptHtml}</div>
        <div class="divider"></div>
        <div class="row tight">
          <input type="file" id="detail-audio" accept="audio/*" />
          <button class="btn" data-action="detail-upload">Transcribe audio</button>
        </div>
        <p class="muted">Hover a line to edit its text or delete it. Edits are stored locally.</p>`;
    }
    if (state.meetingTab === 'notes') {
      return `<div class="field"><label>Title</label>
          <div class="row tight">
            <input id="meeting-rename" value="${esc(meeting.title)}" />
            <button class="btn" data-action="rename">Save</button>
          </div>
        </div>
        <div class="field"><label>Private notes</label>
          <textarea id="meeting-notes" placeholder="Decisions, follow-ups, context…">${esc(meeting.notes)}</textarea>
        </div>
        <button class="btn" data-action="save-notes">Save notes</button>`;
    }
    return `<div class="row tight mb-3">
        <select id="summary-template">
          <option value="standard">Standard</option><option value="standup">Standup</option>
          <option value="client-call">Client call</option><option value="interview">Interview</option>
          <option value="retro">Retro</option><option value="one-on-one">One-on-one</option>
          ${customTemplates.length ? `<optgroup label="Your templates">${customTemplates.map((t) => `<option value="custom:${esc(t.id)}">${esc(t.name)}</option>`).join('')}</optgroup>` : ''}
        </select>
        <button class="btn primary" data-action="summarize">Generate summary</button>
        <span class="muted">${summary ? `last generated ${fmtDate(summary.created_at)}` : 'not generated yet'}</span>
      </div>
      <div id="summary-body">${summaryHtml}</div>`;
  };

  const panelHandlers = {
    summarize: async (event) => {
      const button = event.currentTarget;
      button.disabled = true;
      button.innerHTML = '<span class="spinner"></span>Summarising';
      try {
        const template = el('#summary-template').value;
        const created = await postJson(`/api/v1/meetings/${id}/summarize`, { template });
        el('#summary-body').innerHTML = `<div class="summary-md">${renderMarkdown(created.content_md)}</div>
          <p class="muted mt-3">${esc(created.provider)} · ${esc(created.model)}</p>`;
        toast('Summary generated');
        button.disabled = false;
        button.textContent = 'Generate summary';
      } catch (error) {
        toast(error.message, true);
        button.disabled = false;
        button.textContent = 'Generate summary';
      }
    },
    rename: async () => {
      try {
        await api(`/api/v1/meetings/${id}`, {
          method: 'PATCH',
          body: { title: el('#meeting-rename').value.trim() || meeting.title },
        });
        toast('Renamed');
        render();
      } catch (error) {
        toast(error.message, true);
      }
    },
    'save-notes': async () => {
      try {
        await api(`/api/v1/meetings/${id}`, {
          method: 'PATCH',
          body: { notes: el('#meeting-notes').value },
        });
        toast('Notes saved');
      } catch (error) {
        toast(error.message, true);
      }
    },
    'detail-upload': async (event) => {
      const button = event.currentTarget;
      const input = el('#detail-audio');
      if (!input.files.length) return toast('Choose an audio file', true);
      button.disabled = true;
      button.innerHTML = '<span class="spinner"></span>Transcribing';
      try {
        const form = new FormData();
        form.append('audio', input.files[0]);
        form.append('diarize', 'true');
        const result = await postJson(`/api/v1/meetings/${id}/transcribe`, form);
        toast(`Transcribed ${result.segments.length} segment(s)`);
        render();
      } catch (error) {
        toast(error.message, true);
        button.disabled = false;
        button.textContent = 'Transcribe audio';
      }
    },
  };

  const bindPanel = () => {
    el('#detail-panel')
      .querySelectorAll('[data-action]')
      .forEach((node) => node.addEventListener('click', panelHandlers[node.dataset.action]));
  };

  view.querySelectorAll('[data-tab]').forEach((node) => {
    node.addEventListener('click', () => {
      state.meetingTab = node.dataset.tab;
      view.querySelectorAll('[data-tab]').forEach((other) => other.classList.toggle('active', other === node));
      el('#detail-panel').innerHTML = panelHtml();
      bindPanel();
    });
  });
  el('#detail-panel').innerHTML = panelHtml();
  bindPanel();

  go('back', () => {
    state.meetingId = null;
    render();
  });

  const downloadExport = async (format) => {
    try {
      const response = await api(`/api/v1/meetings/${id}/export?format=${format}`);
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      const link = document.createElement('a');
      link.href = url;
      link.download = `${meeting.title || 'meeting'}.${format}`.replace(/[^\w.\- ]+/g, '-');
      link.click();
      URL.revokeObjectURL(url);
    } catch (error) {
      toast(error.message, true);
    }
  };
  go('export-pdf', () => downloadExport('pdf'));
  go('export-docx', () => downloadExport('docx'));

  const exportAs = (format) => {
    const link = document.createElement('a');
    link.href = `/api/v1/meetings/${id}/export?format=${format}${state.token ? `&token=${encodeURIComponent(state.token)}` : ''}`;
    link.download = '';
    document.body.appendChild(link);
    link.click();
    link.remove();
  };
  go('export-md', () => exportAs('md'));

  const REDACT_KINDS = [
    ['email', 'Emails'], ['phone', 'Phone numbers'], ['card', 'Payment cards'], ['iban', 'IBANs'],
    ['aadhaar', 'Aadhaar'], ['pan', 'PAN'], ['ssn', 'SSNs'], ['ip', 'IP addresses'], ['password', 'Spoken passwords'],
    ['api_key', 'API keys'], ['aws_key', 'AWS keys'], ['github_token', 'GitHub tokens'], ['jwt', 'JWTs'], ['private_key', 'Private keys'],
  ];
  go('redact', () => {
    openModal('Redact personal data and secrets', `<p class="muted">Detected items become placeholders like [EMAIL] or [CARD]. Cards, IBANs and Aadhaar numbers are checksum-verified. Everything runs on this host.</p>
      <div class="chips">${REDACT_KINDS.map(([key, label]) => `<label class="toggle-row"><input type="checkbox" data-kind="${key}" checked /> ${label}</label>`).join('')}</div>
      <div class="row tight mt-3"><button class="btn" id="redact-preview">Preview</button>
        <select id="redact-format" aria-label="Export format"><option value="md">Markdown</option><option value="pdf">PDF</option><option value="docx">DOCX</option><option value="txt">Text</option><option value="srt">SRT</option></select>
        <button class="btn" id="redact-export">Export redacted copy</button>
        <button class="btn danger" id="redact-apply">Redact transcript permanently</button></div>
      <div id="redact-result" class="list mt-3"></div>`);
    const kinds = () => [...document.querySelectorAll('#modal-body [data-kind]:checked')].map((node) => node.dataset.kind);
    const run = async (apply) => {
      try {
        const result = await postJson(`/api/v1/meetings/${id}/redact`, { apply, kinds: kinds() });
        const counts = Object.entries(result.report.counts).map(([k, n]) => `<span class="badge">${esc(k)} × ${n}</span>`).join(' ');
        el('#redact-result').innerHTML = `<p>${result.report.total} item(s) in ${result.changed_lines} line(s) ${counts}</p>` +
          result.preview.map((line) => `<div class="item slim"><div><div class="meta mono">${fmtDuration(line.start_ms)}</div><div>${esc(line.text)}</div></div></div>`).join('');
        if (apply) {
          toast('Transcript redacted');
          closeModal();
          render();
        }
      } catch (error) {
        toast(error.message, true);
      }
    };
    el('#redact-preview').addEventListener('click', () => run(false));
    el('#redact-apply').addEventListener('click', () => {
      if (confirm('Replace the detected items in the stored transcript and summaries? This cannot be undone.')) run(true);
    });
    el('#redact-export').addEventListener('click', () => {
      const format = el('#redact-format').value;
      const query = `format=${format}&redact=true&kinds=${encodeURIComponent(kinds().join(','))}`;
      const link = document.createElement('a');
      link.href = withToken(`/api/v1/meetings/${id}/export?${query}`);
      link.download = '';
      document.body.appendChild(link);
      link.click();
      link.remove();
    });
  });

  go('translate', () => {
    openModal('Translate transcript', `<p class="muted">Uses the AI provider from Settings (a local LLM by default). The original stays unchanged.</p>
      <div class="row tight"><select id="translate-target" aria-label="Target language">
        ${['English', 'Hindi', 'Spanish', 'French', 'German', 'Portuguese', 'Japanese', 'Chinese', 'Arabic', 'Tamil', 'Telugu', 'Bengali', 'Marathi'].map((lang) => `<option>${lang}</option>`).join('')}
      </select><button class="btn primary" id="translate-run">Translate</button></div>
      <div id="translate-result" class="transcript mt-3"></div>`);
    el('#translate-run').addEventListener('click', async (event) => {
      const button = event.currentTarget;
      button.disabled = true;
      button.innerHTML = '<span class="spinner"></span>Translating';
      try {
        const result = await postJson(`/api/v1/meetings/${id}/translate`, { target: el('#translate-target').value });
        const stamp = (ms) => new Date(ms).toISOString().slice(11, 23).replace('.', ',');
        const srt = result.lines.map((line, i) => `${i + 1}\n${stamp(line.start_ms)} --> ${stamp(Math.max(line.end_ms, line.start_ms + 1000))}\n${line.text}\n`).join('\n');
        const url = URL.createObjectURL(new Blob([srt], { type: 'application/x-subrip' }));
        el('#translate-result').innerHTML = `<a class="btn sm" href="${url}" download="${esc(meeting.title || 'meeting')}.${esc(result.target.toLowerCase())}.srt">Download SRT</a>` +
          result.lines.map((line) => `<div class="segment"><div class="ts">${fmtDuration(line.start_ms)}</div><div><span class="speaker">${esc(line.speaker)}</span><p>${esc(line.text)}</p></div></div>`).join('');
      } catch (error) {
        toast(error.message, true);
      }
      button.disabled = false;
      button.textContent = 'Translate';
    });
  });
  go('export-srt', () => exportAs('srt'));
  go('export-vtt', () => exportAs('vtt'));
  go('export-json', () => exportAs('json'));

  go('chat', async () => {
    const input = el('#chat-question');
    const question = input.value.trim();
    if (!question) return toast('Ask a question first', true);
    const box = el('#chat-log');
    const empty = box.querySelector('.empty');
    if (empty) empty.remove();
    log.push({ who: 'You', text: question });
    box.insertAdjacentHTML(
      'beforeend',
      `<div class="chat-bubble me"><span class="who">You</span>${esc(question)}</div>`,
    );
    input.value = '';
    box.scrollTop = box.scrollHeight;
    try {
      const answer = await postJson(`/api/v1/meetings/${id}/chat`, { question });
      const cites = (answer.citations || []).map((cite) => cite.text);
      log.push({ who: `Assistant · ${answer.provider || 'local'}`, text: answer.answer, cites });
      box.insertAdjacentHTML(
        'beforeend',
        `<div class="chat-bubble"><span class="who">Assistant · ${esc(answer.provider || 'local')}</span>${esc(answer.answer)}${
          cites.length ? `<ul>${cites.map((cite) => `<li>${esc(cite)}</li>`).join('')}</ul>` : ''
        }</div>`,
      );
      box.scrollTop = box.scrollHeight;
    } catch (error) {
      toast(error.message, true);
    }
  });
  const chatInput = el('#chat-question');
  if (chatInput) {
    chatInput.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') view.querySelector('[data-action="chat"]').click();
    });
  }

  go('delete', async () => {
    if (!confirm('Delete this meeting, its transcript and summaries?')) return;
    try {
      await api(`/api/v1/meetings/${id}`, { method: 'DELETE' });
      state.meetingId = null;
      toast('Meeting deleted');
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });

  go('speak', async () => {
    const text = segments.map((segment) => segment.text).join(' ');
    if (!text) return toast('No transcript to speak', true);
    try {
      const generation = await postJson('/api/v1/tts', {
        text: text.slice(0, 8000),
        voice_id: el('#speak-voice').value || null,
      });
      toast(`Queued generation ${generation.id.slice(0, 8)}…`);
      setView('studio');
    } catch (error) {
      toast(error.message, true);
    }
  });
}

/* --------------------------------------------------------------- voices */
function voiceOptions(selected) {
  return ['<option value="">Default voice</option>']
    .concat(
      state.voices.map(
        (voice) =>
          `<option value="${esc(voice.id)}" ${voice.id === selected ? 'selected' : ''}>${esc(voice.name)} · ${esc(voice.language)}</option>`,
      ),
    )
    .join('');
}

async function renderVoices() {
  const data = await getJson('/api/v1/voices');
  state.voices = data.voices;

  const cards = data.voices
    .map(
      (voice) => `<div class="card voice-card">
        <div class="head">
          <div class="avatar">${esc(voice.name.slice(0, 2).toUpperCase())}</div>
          <div><div class="title">${esc(voice.name)}</div>
            <div class="meta">${esc(voice.engine)} · ${esc(voice.language)}</div></div>
        </div>
        <p class="muted">${esc(voice.description || 'No description')}</p>
        ${voice.persona ? `<p class="muted"><strong>Persona:</strong> ${esc(voice.persona)}</p>` : ''}
        <div>
          <span class="badge ${voice.is_preset ? '' : 'ok'}">${voice.is_preset ? 'preset' : 'cloned'}</span>
          ${voice.sample_path ? '<span class="badge">reference sample</span>' : ''}
          ${voice.default_effects.length ? `<span class="badge warn">${voice.default_effects.length} effect(s)</span>` : ''}
        </div>
        <div class="row tight">
          <button class="btn sm" data-use="${esc(voice.id)}">Use in studio</button>
          <button class="btn sm ghost" data-persona="${esc(voice.id)}">Persona</button>
          ${voice.is_preset ? '' : `<button class="btn sm ghost" data-sample="${esc(voice.id)}">Add sample</button>`}
          ${voice.is_preset ? '' : `<button class="btn sm danger" data-delete="${esc(voice.id)}">Delete</button>`}
        </div>
      </div>`,
    )
    .join('');

  el('#view').innerHTML = `
    <div class="grid cols-2 mb-4">
      <div class="card">
        <h2>Create a voice</h2>
        <div class="field"><label>Name</label><input id="voice-name" placeholder="Boardroom" /></div>
        <div class="row">
          <div class="field"><label>Language</label><input id="voice-language" value="en" /></div>
          <div class="field"><label>Engine</label>
            <select id="voice-engine">
              <option value="kokoro">kokoro</option><option value="piper">piper</option>
              <option value="chatterbox">chatterbox</option><option value="qwen3-tts">qwen3-tts (clone)</option>
              <option value="qwen-customvoice">qwen-customvoice</option>
              <option value="qwen-voicedesign">qwen-voicedesign (describe a voice)</option>
              <option value="omnivoice">omnivoice (non-commercial)</option>
              <option value="mock">demo (offline)</option>
            </select></div>
        </div>
        <div id="design-box" class="design-box hidden">
          <div class="field"><label>Describe the voice</label>
            <div class="chips" id="design-points"></div>
            <textarea id="voice-description" placeholder="A warm, gravelly older man with a slow Scottish lilt"></textarea></div>
          <div class="meta" id="design-details">Details appear as you type.</div>
        </div>
        <div class="field"><label>Persona (optional)</label>
          <textarea id="voice-persona" placeholder="A measured executive voice that never exaggerates."></textarea></div>
        <div class="field"><label>Reference sample (few seconds of speech)</label>
          <input type="file" id="voice-sample" accept="audio/*" /></div>
        <button class="btn primary" data-action="create-voice">Create voice</button>
        <p class="muted mt-3">Cloning uses zero-shot reference audio and runs entirely on this host.</p>
      </div>
      <div class="card">
        <h2>How voices work here</h2>
        <p class="muted">Presets ship with the engine. Cloned voices keep their reference sample in your voice samples directory. Personas are stored with the profile and used for Compose/rewrite before synthesis.</p>
        <ul class="muted">
          <li>Effects chains are per-profile defaults, applied after synthesis.</li>
          <li>Exports are portable JSON with the reference sample embedded.</li>
          <li>Deleting a voice removes its sample from disk.</li>
        </ul>
      </div>
    </div>
    <div class="grid cols-3">${cards || '<p class="empty">No voices yet.</p>'}</div>`;

  const view = el('#view');
  view.querySelectorAll('[data-use]').forEach((node) =>
    node.addEventListener('click', () => {
      state.studioVoice = node.dataset.use;
      setView('studio');
    }),
  );
  view.querySelectorAll('[data-delete]').forEach((node) =>
    node.addEventListener('click', async () => {
      if (!confirm('Delete this voice and its reference sample?')) return;
      try {
        await api(`/api/v1/voices/${node.dataset.delete}`, { method: 'DELETE' });
        toast('Voice deleted');
        render();
      } catch (error) {
        toast(error.message, true);
      }
    }),
  );
  view.querySelectorAll('[data-persona]').forEach((node) =>
    node.addEventListener('click', async () => {
      const voice = state.voices.find((item) => item.id === node.dataset.persona);
      openModal(
        `Persona — ${voice.name}`,
        `<div class="field"><label>Describe this voice</label>
         <textarea id="persona-text">${esc(voice.persona)}</textarea></div>
         <button class="btn primary" id="persona-save">Save persona</button>`,
      );
      el('#persona-save').addEventListener('click', async () => {
        try {
          await api(`/api/v1/voices/${voice.id}`, {
            method: 'PATCH',
            body: { persona: el('#persona-text').value },
          });
          closeModal();
          toast('Persona saved');
          render();
        } catch (error) {
          toast(error.message, true);
        }
      });
    }),
  );

  view.querySelectorAll('[data-sample]').forEach((node) =>
    node.addEventListener('click', () => {
      openModal(
        'Add reference sample',
        `<p class="muted">More samples give the cloner better timbre coverage.</p>
         <div class="field"><label>Audio file</label><input type="file" id="extra-sample" accept="audio/*" /></div>
         <button class="btn primary" id="sample-upload">Upload sample</button>`,
      );
      el('#sample-upload').addEventListener('click', async () => {
        const input = el('#extra-sample');
        if (!input.files.length) return toast('Choose an audio file', true);
        const form = new FormData();
        form.append('sample', input.files[0]);
        try {
          await postJson(`/api/v1/voices/${node.dataset.sample}/samples`, form);
          closeModal();
          toast('Sample added');
          render();
        } catch (error) {
          toast(error.message, true);
        }
      });
    }),
  );

  const engineSelect = el('#voice-engine');
  const syncDesign = async () => {
    const designing = engineSelect.value === 'qwen-voicedesign';
    el('#design-box').classList.toggle('hidden', !designing);
    if (!designing || el('#design-points').dataset.loaded) return;
    try {
      const { starting_points: points } = await getJson('/api/v1/voice-design/starting-points');
      el('#design-points').innerHTML = points
        .map((point) => `<button type="button" class="chip" data-point="${esc(point.description)}">${esc(point.label)}</button>`)
        .join('');
      el('#design-points').dataset.loaded = '1';
      el('#design-points').querySelectorAll('[data-point]').forEach((node) =>
        node.addEventListener('click', () => {
          el('#voice-description').value = node.dataset.point;
          el('#voice-description').dispatchEvent(new Event('input'));
        }),
      );
    } catch (error) {
      el('#design-points').innerHTML = `<span class="muted">${esc(error.message)}</span>`;
    }
  };
  engineSelect.addEventListener('change', syncDesign);
  let describeTimer = null;
  el('#voice-description').addEventListener('input', () => {
    clearTimeout(describeTimer);
    describeTimer = setTimeout(async () => {
      try {
        const result = await postJson('/api/v1/voice-design/describe', { description: el('#voice-description').value });
        const parts = Object.entries(result.details).map(([key, value]) => `<span class="badge">${esc(key)}: ${esc(value)}</span>`);
        el('#design-details').innerHTML = parts.join(' ') + (result.missing.length ? ` <span class="muted">· add ${esc(result.missing.join(', '))}</span>` : '');
      } catch (_) {
        /* the summary is a hint, not a blocker */
      }
    }, 300);
  });

  view.querySelector('[data-action="create-voice"]').addEventListener('click', async (event) => {
    const button = event.currentTarget;
    const name = el('#voice-name').value.trim();
    if (!name) return toast('Name is required', true);
    const file = el('#voice-sample').files[0];
    button.disabled = true;
    button.innerHTML = '<span class="spinner"></span>Creating';
    try {
      if (file) {
        const form = new FormData();
        form.append('sample', file);
        form.append('name', name);
        form.append('language', el('#voice-language').value.trim() || 'en');
        form.append('engine', el('#voice-engine').value);
        form.append('persona', el('#voice-persona').value);
        await postJson('/api/v1/voices/upload', form);
      } else {
        const engine = el('#voice-engine').value;
        const description = el('#voice-description').value.trim();
        if (engine === 'qwen-voicedesign' && description.length < 12) {
          throw new Error('Describe the voice in a sentence (gender, age, pitch, pace, accent)');
        }
        await postJson('/api/v1/voices', {
          name,
          language: el('#voice-language').value.trim() || 'en',
          engine,
          persona: el('#voice-persona').value,
          description: engine === 'qwen-voicedesign' ? description : 'Created in NoteVoice',
        });
      }
      toast('Voice created');
      render();
    } catch (error) {
      toast(error.message, true);
      button.disabled = false;
      button.textContent = 'Create voice';
    }
  });
}

/* --------------------------------------------------------------- studio */
async function renderStudio() {
  const [voices, generations, engine] = await Promise.all([
    getJson('/api/v1/voices'),
    getJson('/api/v1/generations?limit=20'),
    loadEngine(),
  ]);
  state.voices = voices.voices;
  state.generations = generations.generations;

  const ttsEngines = engine && engine.tts ? engine.tts : [];
  const engineOptions = ttsEngines
    .map(
      (entry) =>
        `<option value="${esc(entry.name)}" ${entry.name === 'kokoro' ? 'selected' : ''}>${esc(entry.name)}${entry.available ? '' : ' (not installed)'}</option>`,
    )
    .join('');

  const rows = state.generations.length
    ? state.generations
        .map((generation) => {
          const ready = generation.status === 'completed';
          const badgeClass = ready ? 'ok' : generation.status === 'failed' ? 'err' : 'warn';
          return `<div class="item slim gen-item">
            <div class="gen-head">
              <div class="gen-text"><div class="title">${esc(generation.text.slice(0, 90))}${generation.text.length > 90 ? '…' : ''}</div>
                <div class="meta">${esc(generation.engine)} · take ${generation.take} · ${fmtDuration(generation.duration_ms)} · ${fmtDate(generation.created_at)}</div></div>
              <span class="badge ${badgeClass}">${esc(generation.status)}</span>
            </div>
            ${generation.error ? `<p class="muted">${esc(generation.error)}</p>` : ''}
            <div class="audio-row">
              ${ready ? `<audio controls preload="none" src="/api/v1/generations/${generation.id}/audio${state.token ? `?token=${encodeURIComponent(state.token)}` : ''}"></audio>
                ${downloadMenu(`/api/v1/generations/${generation.id}/audio`, [['wav', 'WAV'], ['mp3', 'MP3'], ['flac', 'FLAC'], ['opus', 'Opus']])}` : ''}
              <div class="audio-actions">
                <button class="btn sm ghost" data-favorite="${generation.id}" data-value="${generation.favorite ? 'false' : 'true'}">${generation.favorite ? '★ Favourite' : '☆ Favourite'}</button>
                <button class="btn sm ghost" data-take="${generation.id}">New take</button>
                <button class="btn sm ghost" data-retry="${generation.id}">${generation.status === 'failed' ? 'Retry' : 'Re-run'}</button>
                <button class="btn sm danger" data-remove="${generation.id}">Delete</button>
              </div>
            </div>
          </div>`;
        })
        .join('')
    : '<p class="empty">No generations yet.</p>';

  el('#view').innerHTML = `
    <div class="grid cols-2">
      <div class="card">
        <h2>Generate speech</h2>
        <div class="field"><label>Text</label>
          <textarea id="tts-text" placeholder="Type or paste up to 50,000 characters. Long text is chunked and crossfaded automatically.">Welcome to NoteVoice. Everything you hear was generated on this machine.</textarea></div>
        <div class="row">
          <div class="field"><label>Voice</label><select id="tts-voice">${voiceOptions(state.studioVoice)}</select></div>
          <div class="field"><label>Engine</label><select id="tts-engine">${engineOptions || '<option value="mock">demo (offline)</option>'}</select></div>
        </div>
        <div class="row">
          <div class="field"><label>Effect preset</label>
            <select id="tts-effect">
              <option value="">None</option><option value="radio">Radio</option><option value="robotic">Robotic</option>
              <option value="echo-chamber">Echo chamber</option><option value="deep-voice">Deep voice</option>
              <option value="telephone">Telephone</option><option value="podcast">Podcast</option>
            </select></div>
          <div class="field"><label>Chunk size (chars)</label><input id="tts-chunk" type="number" value="800" min="80" max="5000" /></div>
          <div class="field"><label>Crossfade (ms)</label><input id="tts-crossfade" type="number" value="45" min="0" max="200" /></div>
        </div>
        <button class="btn primary" data-action="generate">Generate</button>
        <p class="muted mt-3">Synthesis runs in a serial queue on the local engine. If a model is not installed, the deterministic demo engine keeps the workflow testable.</p>
      </div>
      <div class="card">
        <div class="card-head"><h2>Generations</h2><span class="pill">${state.generations.length}</span></div>
        <div class="list" id="generation-list">${rows}</div>
      </div>
    </div>`;

  const view = el('#view');
  view.querySelector('[data-action="generate"]').addEventListener('click', async (event) => {
    const button = event.currentTarget;
    const text = el('#tts-text').value.trim();
    if (!text) return toast('Text is required', true);
    button.disabled = true;
    button.innerHTML = '<span class="spinner"></span>Queued';
    try {
      const effect = el('#tts-effect').value;
      const payload = {
        text,
        voice_id: el('#tts-voice').value || null,
        engine: el('#tts-engine').value || null,
        effects: effect ? [{ kind: effect, amount: 0.6 }] : [],
      };
      const generation = await postJson('/api/v1/tts', payload);
      toast(`Queued ${generation.id.slice(0, 8)}`);
      await waitForGeneration(generation.id);
      render();
    } catch (error) {
      toast(error.message, true);
      button.disabled = false;
      button.textContent = 'Generate';
    }
  });

  const bind = (attribute, handler) => {
    view.querySelectorAll(`[data-${attribute}]`).forEach((node) =>
      node.addEventListener('click', () => handler(node)),
    );
  };
  bind('favorite', async (node) => {
    try {
      await api(`/api/v1/generations/${node.dataset.favorite}/favorite`, {
        method: 'PATCH',
        body: { favorite: node.dataset.value === 'true' },
      });
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  bind('take', async (node) => {
    try {
      const created = await postJson(`/api/v1/generations/${node.dataset.take}/variation`, {});
      toast('New take queued');
      await waitForGeneration(created.id);
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  bind('retry', async (node) => {
    try {
      await postJson(`/api/v1/generations/${node.dataset.retry}/retry`, {});
      await waitForGeneration(node.dataset.retry);
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  bind('remove', async (node) => {
    try {
      await api(`/api/v1/generations/${node.dataset.remove}`, { method: 'DELETE' });
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
}

async function waitForGeneration(id) {
  for (let attempt = 0; attempt < 240; attempt += 1) {
    const generation = await getJson(`/api/v1/generations/${id}`);
    if (generation.status === 'completed') return generation;
    if (generation.status === 'failed') throw new Error(generation.error || 'generation failed');
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error('generation timed out');
}

/* ------------------------------------------------------------- captures */
/* ---------------------------------------------------------------- stories */
async function renderStories() {
  if (state.storyId) return renderStoryEditor(state.storyId);
  const data = await getJson('/api/v1/stories');
  const rows = data.stories.length
    ? data.stories
        .map(
          (story) => `<div class="item" data-story="${esc(story.id)}">
            <div><div class="title">${esc(story.title)}</div>
            <div class="meta">${fmtDate(story.created_at)} · ${story.duration_ms ? fmtDuration(story.duration_ms) : 'not rendered'}</div></div>
            <span class="badge ${story.status === 'completed' ? 'ok' : story.status === 'failed' ? 'err' : ''}">${esc(story.status)}</span></div>`,
        )
        .join('')
    : '<p class="empty">No stories yet.</p>';

  el('#view').innerHTML = `
    <div class="grid cols-2">
      <div class="card">
        <h2>New story</h2>
        <div class="field"><label>Title</label><input id="story-title" placeholder="Product launch trailer" /></div>
        <div class="field"><label>Language</label><input id="story-language" value="en" /></div>
        <button class="btn primary" data-action="create-story">Create story</button>
        <p class="muted mt-3">Stories mix several voices on a timeline. Every clip is synthesised locally and the result is mixed into a single WAV.</p>
      </div>
      <div class="card"><h2>Stories</h2><div class="list">${rows}</div></div>
    </div>`;

  const view = el('#view');
  view.querySelector('[data-action="create-story"]').addEventListener('click', async () => {
    const title = el('#story-title').value.trim() || 'Untitled story';
    try {
      const created = await postJson('/api/v1/stories', {
        title,
        language: el('#story-language').value.trim() || 'en',
      });
      state.storyId = created.story.id;
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  view.querySelectorAll('[data-story]').forEach((node) =>
    node.addEventListener('click', () => {
      state.storyId = node.dataset.story;
      render();
    }),
  );
}

async function renderStoryEditor(id) {
  const [detail, voices] = await Promise.all([
    getJson(`/api/v1/stories/${id}`),
    getJson('/api/v1/voices'),
  ]);
  const story = detail.story;
  const clips = detail.clips;
  const PX_PER_SECOND = 42;
  const durationMs = Math.max(
    12000,
    story.duration_ms,
    ...clips.map((clip) => clip.position_ms + Math.max(clip.duration_ms, 4000)),
  );
  const width = Math.max(680, Math.round((durationMs / 1000) * PX_PER_SECOND));
  const trackCount = Math.max(1, ...clips.map((clip) => clip.track + 1));
  const lanes = Array.from({ length: trackCount }, (_, track) => {
    const blocks = clips
      .filter((clip) => clip.track === track)
      .map((clip) => {
        const left = (clip.position_ms / 1000) * PX_PER_SECOND;
        const blockWidth = Math.max(70, (Math.max(clip.duration_ms, 1500) / 1000) * PX_PER_SECOND);
        return `<button class="clip" data-clip="${esc(clip.id)}" style="left:${left}px;width:${blockWidth}px" title="${esc(clip.text)}">
          <span>${esc(clip.text.slice(0, 60))}</span></button>`;
      })
      .join('');
    return `<div class="lane"><span class="lane-label">Track ${track + 1}</span>
      <div class="lane-body" style="width:${width}px">${blocks}</div></div>`;
  }).join('');

  const voiceOpts = ['<option value="">default voice</option>']
    .concat(
      voices.voices.map(
        (voice) => `<option value="${esc(voice.id)}">${esc(voice.name)}</option>`,
      ),
    )
    .join('');
  const tokenSuffix = state.token ? `?token=${encodeURIComponent(state.token)}` : '';

  el('#view').innerHTML = `
    <div class="row tight mb-3">
      <button class="btn ghost" data-action="back">← All stories</button>
      <button class="btn primary" data-action="render">Render story</button>
      <button class="btn danger" data-action="delete-story">Delete</button>
      <span class="badge ${story.status === 'completed' ? 'ok' : story.status === 'failed' ? 'err' : ''}">${esc(story.status)}</span>
    </div>
    <div class="grid cols-2">
      <div class="card">
        <h2>${esc(story.title)}</h2>
        <p class="muted">${clips.length} clip(s) · ${story.duration_ms ? fmtDuration(story.duration_ms) : 'not rendered'}</p>
        ${story.error ? `<p class="muted danger">${esc(story.error)}</p>` : ''}
        ${story.status === 'completed' ? `<audio class="audio-wide" controls src="/api/v1/stories/${id}/audio${tokenSuffix}"></audio>
          <div class="row tight mt-2">${downloadMenu(`/api/v1/stories/${id}/audio`, [['wav', 'WAV'], ['mp3', 'MP3'], ['m4b', 'Audiobook (M4B, chapters)']], 'Export')}</div>` : ''}
        <div class="divider"></div>
        <h3>Add clip</h3>
        <div class="row">
          <div class="field"><label>Track</label><input id="clip-track" type="number" min="1" value="1" /></div>
          <div class="field"><label>Start (seconds)</label><input id="clip-position" type="number" min="0" value="0" step="0.5" /></div>
        </div>
        <div class="field"><label>Voice</label><select id="clip-voice">${voiceOpts}</select></div>
        <div class="field"><label>Line</label><textarea id="clip-text" placeholder="Welcome to the show."></textarea></div>
        <button class="btn primary" data-action="add-clip">Add clip</button>
      </div>
      <div class="card">
        <h2>Timeline</h2>
        <p class="muted">Click a clip to edit it. Tracks are layers; clips can overlap to create dialogue.</p>
        <div class="timeline">${lanes}</div>
      </div>
    </div>`;

  const view = el('#view');
  view.querySelector('[data-action="back"]').addEventListener('click', () => {
    state.storyId = null;
    render();
  });
  view.querySelector('[data-action="add-clip"]').addEventListener('click', async () => {
    const text = el('#clip-text').value.trim();
    if (!text) return toast('Clip text is required', true);
    try {
      await postJson(`/api/v1/stories/${id}/clips`, {
        track: Math.max(0, Number(el('#clip-track').value || 1) - 1),
        position_ms: Math.round(Number(el('#clip-position').value || 0) * 1000),
        text,
        voice_id: el('#clip-voice').value || null,
      });
      toast('Clip added');
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  view.querySelector('[data-action="render"]').addEventListener('click', async (event) => {
    const button = event.currentTarget;
    button.disabled = true;
    button.innerHTML = '<span class="spinner"></span>Rendering';
    try {
      const rendered = await postJson(`/api/v1/stories/${id}/render`, {});
      toast(`Rendered ${fmtDuration(rendered.duration_ms)}`);
      render();
    } catch (error) {
      toast(error.message, true);
      button.disabled = false;
      button.textContent = 'Render story';
    }
  });
  view.querySelector('[data-action="delete-story"]').addEventListener('click', async () => {
    if (!confirm('Delete this story and its rendered audio?')) return;
    try {
      await api(`/api/v1/stories/${id}`, { method: 'DELETE' });
      state.storyId = null;
      toast('Story deleted');
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });

  view.querySelectorAll('[data-clip]').forEach((node) =>
    node.addEventListener('click', () => {
      const clip = clips.find((item) => item.id === node.dataset.clip);
      openModal(
        'Edit clip',
        `<div class="row">
           <div class="field"><label>Track</label><input id="edit-track" type="number" min="1" value="${clip.track + 1}" /></div>
           <div class="field"><label>Start (seconds)</label><input id="edit-position" type="number" min="0" step="0.5" value="${(clip.position_ms / 1000).toFixed(1)}" /></div>
         </div>
         <div class="field"><label>Line</label><textarea id="edit-text">${esc(clip.text)}</textarea></div>
         <div class="row tight">
           <button class="btn primary" id="edit-save">Save</button>
           <button class="btn danger" id="edit-delete">Delete clip</button>
         </div>`,
      );
      el('#edit-save').addEventListener('click', async () => {
        try {
          await api(`/api/v1/stories/${id}/clips/${clip.id}`, {
            method: 'PATCH',
            body: {
              track: Math.max(0, Number(el('#edit-track').value || 1) - 1),
              position_ms: Math.round(Number(el('#edit-position').value || 0) * 1000),
              text: el('#edit-text').value,
            },
          });
          closeModal();
          render();
        } catch (error) {
          toast(error.message, true);
        }
      });
      el('#edit-delete').addEventListener('click', async () => {
        try {
          await api(`/api/v1/stories/${id}/clips/${clip.id}`, { method: 'DELETE' });
          closeModal();
          render();
        } catch (error) {
          toast(error.message, true);
        }
      });
    }),
  );
}

async function renderCaptures() {
  const data = await getJson('/api/v1/captures');
  state.captures = data.captures;

  const rows = state.captures.length
    ? state.captures
        .map(
          (capture) => `<div class="item slim capture-item">
            <div class="capture-head">
              <div class="meta">${fmtDate(capture.created_at)} · ${esc(capture.stt_model)} · ${fmtDuration(capture.duration_ms)}</div>
              <div><span class="badge">${esc(capture.language)}</span></div>
            </div>
            <p>${esc(capture.transcript) || '<span class="muted">Empty transcript</span>'}</p>
            ${capture.refined ? `<p class="muted"><strong>Refined:</strong> ${esc(capture.refined)}</p>` : ''}
            <div class="row tight">
              <button class="btn sm" data-refine="${capture.id}">Refine</button>
              <button class="btn sm ghost" data-retranscribe="${capture.id}">Retranscribe</button>
              <button class="btn sm ghost" data-speak="${capture.id}">Speak</button>
              <button class="btn sm ghost" data-edit="${capture.id}">Edit</button>
              <button class="btn sm danger" data-remove="${capture.id}">Delete</button>
              ${downloadMenu(`/api/v1/captures/${capture.id}/transcript`, [['srt', 'SRT'], ['vtt', 'VTT'], ['txt', 'TXT']], 'Export')}
            </div>
          </div>`,
        )
        .join('')
    : '<p class="empty">No captures yet.</p>';

  el('#view').innerHTML = `
    <div class="card mb-4">
      <h2>New capture</h2>
      <p class="muted">Upload audio to transcribe, clean up the fillers locally, then speak it back in any voice.</p>
      <div class="row tight">
        <input type="file" id="capture-audio" accept="audio/*" />
        <label class="toggle-row">
          <input type="checkbox" id="capture-refine" checked /> clean up fillers
        </label>
        <button class="btn primary" data-action="transcribe">Transcribe</button>
      </div>
    </div>
    <div class="card"><div class="card-head"><h2>History</h2><span class="pill">${state.captures.length}</span></div>
      <div class="list">${rows}</div></div>`;

  const view = el('#view');
  view.querySelector('[data-action="transcribe"]').addEventListener('click', async (event) => {
    const button = event.currentTarget;
    const input = el('#capture-audio');
    if (!input.files.length) return toast('Choose an audio file', true);
    button.disabled = true;
    button.innerHTML = '<span class="spinner"></span>Transcribing';
    try {
      const form = new FormData();
      form.append('audio', input.files[0]);
      form.append('refine', el('#capture-refine').checked ? 'true' : 'false');
      await postJson('/api/v1/transcribe', form);
      toast('Capture saved');
      render();
    } catch (error) {
      toast(error.message, true);
      button.disabled = false;
      button.textContent = 'Transcribe';
    }
  });

  const bind = (attribute, handler) => {
    view.querySelectorAll(`[data-${attribute}]`).forEach((node) =>
      node.addEventListener('click', () => handler(node)),
    );
  };
  bind('refine', async (node) => {
    node.disabled = true;
    try {
      await postJson(`/api/v1/captures/${node.dataset.refine}/refine`, { level: 'dictation' });
      toast('Refined');
      render();
    } catch (error) {
      toast(error.message, true);
      node.disabled = false;
    }
  });
  bind('retranscribe', async (node) => {
    node.disabled = true;
    node.innerHTML = '<span class="spinner"></span>';
    try {
      await postJson(`/api/v1/captures/${node.dataset.retranscribe}/retranscribe`, {});
      toast('Retranscribed');
      render();
    } catch (error) {
      toast(error.message, true);
      node.disabled = false;
      node.textContent = 'Retranscribe';
    }
  });
  bind('speak', async (node) => {
    try {
      await postJson(`/api/v1/captures/${node.dataset.speak}/speak`, {});
      toast('Speech queued — see Voice studio');
      setView('studio');
    } catch (error) {
      toast(error.message, true);
    }
  });
  bind('edit', (node) => {
    const capture = state.captures.find((item) => item.id === node.dataset.edit);
    openModal(
      'Edit capture',
      `<div class="field"><label>Transcript</label><textarea id="cap-transcript">${esc(capture.transcript)}</textarea></div>
       <div class="field"><label>Refined</label><textarea id="cap-refined">${esc(capture.refined)}</textarea></div>
       <button class="btn primary" id="cap-save">Save</button>`,
    );
    el('#cap-save').addEventListener('click', async () => {
      try {
        await api(`/api/v1/captures/${capture.id}`, {
          method: 'PATCH',
          body: {
            transcript: el('#cap-transcript').value,
            refined: el('#cap-refined').value,
          },
        });
        closeModal();
        toast('Capture updated');
        render();
      } catch (error) {
        toast(error.message, true);
      }
    });
  });
  bind('remove', async (node) => {
    if (!confirm('Delete this capture?')) return;
    try {
      await api(`/api/v1/captures/${node.dataset.remove}`, { method: 'DELETE' });
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
}

/* ------------------------------------------------------------- settings */
async function renderSettings() {
  const [info, keys, engine, audit, models, settings, policy] = await Promise.all([
    loadInfo(),
    getJson('/api/v1/keys').catch(() => ({ keys: [], denied: true })),
    loadEngine(),
    getJson('/api/v1/audit').catch(() => ({ entries: [] })),
    getJson('/api/v1/models').catch(() => null),
    getJson('/api/v1/settings').catch(() => ({})),
    getJson('/api/v1/hub/policy').catch(() => ({})),
  ]);

  const engineSection = (label, entries) =>
    `<h3>${label}</h3>` +
    (entries && entries.length
      ? entries
          .map(
            (entry) => `<div class="item slim"><div>
              <div class="title">${esc(entry.name)} ${entry.model ? `<span class="muted">· ${esc(entry.model)}</span>` : ''}</div>
              <div class="meta">${esc(entry.reason || entry.description || '')}</div></div>
              <span class="badge ${entry.available ? 'ok' : 'warn'}">${entry.available ? 'ready' : 'unavailable'}</span></div>`,
          )
          .join('')
      : '<p class="empty">Engine unreachable.</p>');

  const keyRows = keys.keys.length
    ? keys.keys
        .map(
          (key) => `<div class="item slim"><div><div class="title">${esc(key.name)}</div>
            <div class="meta">${esc(key.scopes.join(', '))} · last used ${key.last_used_at ? fmtDate(key.last_used_at) : 'never'}</div></div>
            <button class="btn sm danger" data-key="${esc(key.id)}">Revoke</button></div>`,
        )
        .join('')
    : keys.denied
      ? '<p class="empty">Key management needs an admin-scoped key.</p>'
      : '<p class="empty">No API keys. Loopback requests are trusted.</p>';

  const auditRows = audit.entries.slice(0, 12).map(
    (entry) => `<div class="item slim"><div><div class="title">${esc(entry.action)} · ${esc(/^[0-9a-f-]{32,36}$/.test(entry.target) ? entry.target.slice(0, 8) : entry.target.slice(0, 48))}</div>
      <div class="meta">${fmtDate(entry.at)} · ${esc(entry.actor)} ${entry.detail ? `· ${esc(entry.detail)}` : ''}</div></div></div>`,
  );

  const mcpSnippet = `claude mcp add notevoice \\\n  --transport http \\\n  --url ${location.origin}/mcp${state.token ? ` \\\n  --header "Authorization: Bearer $NOTEVOICE_API_KEY"` : ''}`;

  el('#view').innerHTML = `
    <div class="grid cols-2">
      <div class="card">
        <h2>Deployment</h2>
        <p class="muted">Version ${esc(info.version)} · ${esc(info.edition)} edition</p>
        <div class="divider"></div>
        <p class="muted">Data directory</p><p class="mono">${esc(info.data_dir)}</p>
        <p class="muted">Bind address</p><p class="mono">${esc(info.bind)}</p>
        <p class="muted">Retention</p><p>${info.retention_days ? `${info.retention_days} days` : 'keep everything until deleted'}</p>
        <p class="muted">Telemetry</p><p><span class="badge ${info.telemetry ? 'err' : 'ok'}">${info.telemetry ? 'enabled' : 'never'}</span></p>
        <p class="muted">Export formats</p><p>${info.export_formats.map((f) => `<span class="badge">${esc(f)}</span>`).join(' ')}</p>
      </div>
      <div class="card">
        <h2>Authentication</h2>
        <p class="muted">${info.require_auth ? 'Every request needs an API key.' : 'Loopback requests are trusted; set NOTEVOICE_REQUIRE_AUTH=true before exposing this port.'}</p>
        <div class="field"><label>Session API key (stored in this browser only)</label>
          <input id="token-input" type="password" placeholder="nv_…" value="${esc(state.token)}" /></div>
        <div class="row tight">
          <button class="btn" data-action="save-token">Save key</button>
          <button class="btn ghost" data-action="clear-token">Clear</button>
        </div>
        <div class="divider"></div>
        <h3>API keys</h3>
        <div class="list">${keyRows}</div>
        <div class="row tight mt-3">
          <input id="key-name" placeholder="key name (e.g. ci)" />
          <select id="key-scope" aria-label="Key scope">
            <option value="read">read — view and export</option>
            <option value="write" selected>write — record, generate, edit</option>
            <option value="admin">admin — keys, settings, models</option>
          </select>
          <button class="btn" data-action="create-key">Create key</button>
        </div>
      </div>
    </div>
    <div class="grid cols-2 mt-4">
      ${providersCard(settings, Boolean(policy.offline))}
      <div class="card">
        <div class="card-head"><h2>Models</h2>
          <span class="pill">${models && models.disk ? fmtBytes(models.disk.models_bytes) : 'engine offline'}</span></div>
        <p class="muted">${models ? `${models.models.filter((m) => m.installed).length} installed · offline mode ${policy.offline ? '<strong>on</strong>' : 'off'}` : 'Start the engine to manage models.'}</p>
        <div class="row tight"><button class="btn primary" data-goto="models">Open Models</button>
          <button class="btn ghost" data-action="run-setup">Run setup again</button></div>
      </div>
    </div>
    <div class="grid cols-2 mt-4">
      <div class="card">
        <h2>Local engines</h2>
        ${engineSection('Text to speech', engine && engine.tts)}
        ${engineSection('Speech to text', engine && engine.stt)}
        ${engineSection('Language models', engine && engine.llm)}
      </div>
      <div class="card">
        <h2>Agent access (MCP)</h2>
        <p class="muted">Point any MCP client at the gateway. Tools: speak, transcribe, list captures, list profiles, search meetings, summarise, get transcript.</p>
        <pre id="mcp-snippet">${esc(mcpSnippet)}</pre>
        <button class="btn ghost" data-action="copy-mcp">Copy snippet</button>
        <div class="divider"></div>
        <h3>Audit log</h3>
        <div class="list">${auditRows.join('') || '<p class="empty">No activity yet.</p>'}</div>
      </div>
    </div>
`;
  bindProviders(el('#view'), settings);
  el('#view').querySelector('[data-action="run-setup"]').addEventListener('click', () => setupWizard.open());
  el('#view').querySelectorAll('[data-goto]').forEach((node) =>
    node.addEventListener('click', () => setView(node.dataset.goto)),
  );

  const view = el('#view');
  view.querySelector('[data-action="save-token"]').addEventListener('click', () => {
    state.token = el('#token-input').value.trim();
    if (state.token) localStorage.setItem('notevoice_token', state.token);
    else localStorage.removeItem('notevoice_token');
    toast('Key saved for this browser');
    refreshEnginePill();
    render();
  });
  view.querySelector('[data-action="clear-token"]').addEventListener('click', () => {
    state.token = '';
    localStorage.removeItem('notevoice_token');
    toast('Key cleared');
    render();
  });
  view.querySelector('[data-action="copy-mcp"]').addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(mcpSnippet);
      toast('MCP snippet copied');
    } catch (_) {
      toast('Copy failed — select the snippet manually', true);
    }
  });
  view.querySelector('[data-action="create-key"]').addEventListener('click', async () => {
    const name = el('#key-name').value.trim();
    if (!name) return toast('Key name is required', true);
    try {
      const created = await postJson('/api/v1/keys', { name, scopes: [el('#key-scope').value] });
      openModal(
        'Copy this key now',
        `<p class="muted">It is shown once and stored hashed.</p><pre>${esc(created.secret)}</pre>`,
      );
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  view.querySelectorAll('[data-key]').forEach((node) =>
    node.addEventListener('click', async () => {
      if (!confirm('Revoke this key?')) return;
      try {
        await api(`/api/v1/keys/${node.dataset.key}`, { method: 'DELETE' });
        toast('Key revoked');
        render();
      } catch (error) {
        toast(error.message, true);
      }
    }),
  );

}

/* -------------------------------------------- recording crash recovery */
// Every ~2 s of a recording is written to IndexedDB as 16-bit PCM, so a
// crashed tab, a closed laptop lid or a dead gateway never loses the meeting.
const recoveryStore = {
  db: null,
  async open() {
    if (this.db || typeof indexedDB === 'undefined') return this.db;
    this.db = await new Promise((resolve) => {
      const request = indexedDB.open('notevoice-recovery', 1);
      request.onupgradeneeded = () => {
        const db = request.result;
        if (!db.objectStoreNames.contains('sessions')) db.createObjectStore('sessions', { keyPath: 'id' });
        if (!db.objectStoreNames.contains('blocks')) db.createObjectStore('blocks', { keyPath: ['session', 'seq'] });
      };
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => resolve(null);
    });
    return this.db;
  },
  async tx(stores, mode, work) {
    const db = await this.open();
    if (!db) return null;
    return new Promise((resolve, reject) => {
      const transaction = db.transaction(stores, mode);
      const result = work(transaction);
      transaction.oncomplete = () => resolve(result);
      transaction.onerror = () => reject(transaction.error);
    });
  },
  async begin(session) {
    await this.tx(['sessions'], 'readwrite', (t) => t.objectStore('sessions').put({ ...session, samples: 0, updated: Date.now() }));
  },
  async append(id, seq, int16, rate) {
    try {
      await this.tx(['sessions', 'blocks'], 'readwrite', (t) => {
        t.objectStore('blocks').put({ session: id, seq, pcm: int16.buffer, rate });
        const sessions = t.objectStore('sessions');
        const get = sessions.get(id);
        get.onsuccess = () => {
          if (get.result) sessions.put({ ...get.result, samples: (get.result.samples || 0) + int16.length, updated: Date.now() });
        };
      });
    } catch (_) {
      /* quota or private mode: recovery is best effort */
    }
  },
  async list() {
    const db = await this.open();
    if (!db) return [];
    return new Promise((resolve) => {
      const request = db.transaction('sessions').objectStore('sessions').getAll();
      request.onsuccess = () => resolve(request.result || []);
      request.onerror = () => resolve([]);
    });
  },
  async assemble(id) {
    const db = await this.open();
    const blocks = await new Promise((resolve) => {
      const range = IDBKeyRange.bound([id, 0], [id, Number.MAX_SAFE_INTEGER]);
      const request = db.transaction('blocks').objectStore('blocks').getAll(range);
      request.onsuccess = () => resolve(request.result || []);
      request.onerror = () => resolve([]);
    });
    blocks.sort((a, b) => a.seq - b.seq);
    const total = blocks.reduce((sum, block) => sum + block.pcm.byteLength / 2, 0);
    const samples = new Float32Array(total);
    let offset = 0;
    blocks.forEach((block) => {
      const view = new Int16Array(block.pcm);
      for (let i = 0; i < view.length; i += 1) samples[offset + i] = view[i] / 32768;
      offset += view.length;
    });
    return encodeWav(samples, blocks.length ? blocks[0].rate : 16000);
  },
  async finish(id) {
    await this.tx(['sessions', 'blocks'], 'readwrite', (t) => {
      t.objectStore('sessions').delete(id);
      t.objectStore('blocks').delete(IDBKeyRange.bound([id, 0], [id, Number.MAX_SAFE_INTEGER]));
    }).catch(() => {});
  },
};

async function recoveryBanner() {
  const sessions = (await recoveryStore.list()).filter((s) => !(state.active && state.active.recoveryId === s.id) && s.samples > 16000);
  if (!sessions.length) return '';
  return sessions
    .map((s) => `<div class="banner warn mb-3" data-recovery="${esc(s.id)}">
      <strong>Unsaved recording found:</strong>
      <span class="muted">${esc(s.title)} · ${fmtDuration((s.samples / (s.rate || 16000)) * 1000)} · ${fmtDate(new Date(s.started).toISOString())}</span>
      <button class="btn sm primary" data-recover="${esc(s.id)}">Recover &amp; transcribe</button>
      <button class="btn sm ghost" data-discard="${esc(s.id)}">Discard</button></div>`)
    .join('');
}

function bindRecovery(root) {
  root.querySelectorAll('[data-recover]').forEach((node) =>
    node.addEventListener('click', async () => {
      const sessions = await recoveryStore.list();
      const session = sessions.find((s) => s.id === node.dataset.recover);
      if (!session) return;
      node.disabled = true;
      node.innerHTML = '<span class="spinner"></span>Recovering';
      try {
        const wav = await recoveryStore.assemble(session.id);
        let meetingId = session.meetingId;
        try {
          await getJson(`/api/v1/meetings/${meetingId}`);
        } catch (_) {
          meetingId = (await postJson('/api/v1/meetings', { title: `${session.title} (recovered)`, platform: PLATFORM.name })).id;
        }
        const form = new FormData();
        form.append('audio', wav, 'recovered.wav');
        form.append('diarize', 'true');
        await postJson(`/api/v1/meetings/${meetingId}/transcribe`, form);
        await api(`/api/v1/meetings/${meetingId}`, { method: 'PATCH', body: { status: 'completed' } }).catch(() => {});
        await recoveryStore.finish(session.id);
        toast('Recording recovered and transcribed');
        state.meetingId = meetingId;
        state.meetingTab = 'transcript';
        setView('meetings');
      } catch (error) {
        toast(`Recovery failed: ${error.message} — the audio is still kept`, true);
        node.disabled = false;
        node.textContent = 'Retry recovery';
      }
    }),
  );
  root.querySelectorAll('[data-discard]').forEach((node) =>
    node.addEventListener('click', async () => {
      if (!confirm('Discard this unsaved recording permanently?')) return;
      await recoveryStore.finish(node.dataset.discard);
      render();
    }),
  );
}

/* --------------------------------------------- microphone selection */
const MIC_KEY = 'notevoice_mic';

async function microphoneOptions() {
  if (!navigator.mediaDevices || !navigator.mediaDevices.enumerateDevices) return '';
  let devices = [];
  try {
    devices = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'audioinput');
  } catch (_) {
    return '';
  }
  let saved = '';
  try {
    saved = localStorage.getItem(MIC_KEY) || '';
  } catch (_) {
    saved = '';
  }
  const options = devices
    .map((device, index) => `<option value="${esc(device.deviceId)}" ${device.deviceId === saved ? 'selected' : ''}>${esc(device.label || `Microphone ${index + 1}`)}</option>`)
    .join('');
  return `<div class="field"><label>Microphone</label><select id="mic-device"><option value="">System default</option>${options}</select>
    ${devices.length && !devices[0].label ? '<small class="muted">Device names appear after the first recording grants access.</small>' : ''}</div>`;
}

/* -------------------------------------------- meeting-app detection */
async function presenceBanner() {
  if (state.active) return '';
  let presence;
  try {
    presence = await getJson('/api/v1/presence');
  } catch (_) {
    return '';
  }
  const live = presence.apps.filter((app) => app.mic_active === true);
  const running = presence.apps.filter((app) => app.mic_active !== false);
  const pick = live[0] || (presence.apps.length && presence.apps.every((a) => a.mic_active === null) ? running[0] : null);
  if (!pick) return '';
  let dismissed = '';
  try {
    dismissed = sessionStorage.getItem('notevoice_presence_dismissed') || '';
  } catch (_) {
    dismissed = '';
  }
  if (dismissed === pick.id) return '';
  return `<div class="banner ok mb-3" data-presence="${esc(pick.id)}">
    <strong>${esc(pick.name)} ${pick.mic_active ? 'is in a call' : 'is running'}.</strong>
    <span class="muted">Record it locally — nothing leaves this machine.</span>
    <button class="btn sm primary" data-presence-record="${esc(pick.name)}">Record this meeting</button>
    <button class="btn sm ghost" data-presence-dismiss="${esc(pick.id)}">Not now</button></div>`;
}

function bindPresence(root) {
  root.querySelectorAll('[data-presence-record]').forEach((node) =>
    node.addEventListener('click', () => {
      state.prefillTitle = `${node.dataset.presenceRecord} meeting`;
      state.prefillSystem = true;
      setView('record');
    }),
  );
  root.querySelectorAll('[data-presence-dismiss]').forEach((node) =>
    node.addEventListener('click', () => {
      try {
        sessionStorage.setItem('notevoice_presence_dismissed', node.dataset.presenceDismiss);
      } catch (_) {
        /* ignore */
      }
      node.closest('.banner').remove();
    }),
  );
}

async function topBanners() {
  const seq = renderSeq;
  const [recovery, presence] = await Promise.all([recoveryBanner().catch(() => ''), presenceBanner().catch(() => '')]);
  if (seq !== renderSeq || !(recovery || presence)) return;
  const view = el('#view');
  view.insertAdjacentHTML('afterbegin', `<div class="banners top-banners">${recovery}${presence}</div>`);
  const box = view.querySelector('.top-banners');
  bindRecovery(box);
  bindPresence(box);
}

/* ------------------------------------------------------- calendar card */
async function calendarCard() {
  let data = { events: [] };
  try {
    data = await getJson('/api/v1/calendar/upcoming?days=7');
  } catch (_) {
    /* optional */
  }
  const now = Date.now();
  const rows = data.events.slice(0, 6).map((event) => {
    const start = new Date(event.starts_at);
    const soon = start.getTime() - now < 15 * 60000 && new Date(event.ends_at).getTime() > now;
    return `<div class="item slim"><div>
        <div class="title">${esc(event.title)}${soon ? ' <span class="badge ok">now</span>' : ''}</div>
        <div class="meta">${start.toLocaleString([], { weekday: 'short', hour: '2-digit', minute: '2-digit', month: 'short', day: 'numeric' })}
          ${event.attendees && event.attendees.length ? ` · ${esc(event.attendees.slice(0, 3).join(', '))}${event.attendees.length > 3 ? '…' : ''}` : ''}</div></div>
      <div class="row tight">${event.url ? `<a class="btn sm ghost" href="${esc(event.url)}" target="_blank" rel="noopener noreferrer">Join</a>` : ''}
        <button class="btn sm ${soon ? 'primary' : ''}" data-cal-start="${esc(event.id)}">${event.meeting_id ? 'Open' : 'Record'}</button></div></div>`;
  });
  return `<div class="card">
    <div class="card-head"><h2>Upcoming</h2>
      <label class="btn sm ghost file-btn">Import .ics<input type="file" id="ics-file" accept=".ics,text/calendar" /></label></div>
    <div class="list">${rows.join('') || '<p class="empty">Import an .ics export from Outlook, Google or Apple Calendar to see your next meetings here. Nothing signs in to a cloud calendar.</p>'}</div>
  </div>`;
}

function bindCalendar(root) {
  const input = root.querySelector('#ics-file');
  if (input) input.addEventListener('change', async () => {
    if (!input.files.length) return;
    const form = new FormData();
    form.append('file', input.files[0]);
    try {
      const result = await postJson('/api/v1/calendar/import', form);
      toast(`Imported ${result.imported} event(s)`);
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  root.querySelectorAll('[data-cal-start]').forEach((node) =>
    node.addEventListener('click', async () => {
      try {
        const result = await postJson(`/api/v1/calendar/${node.dataset.calStart}/start`, {});
        if (result.existing) {
          state.meetingId = result.meeting.id;
          setView('meetings');
          return;
        }
        state.prefillTitle = result.meeting.title;
        state.prefillMeeting = result.meeting;
        setView('record');
      } catch (error) {
        toast(error.message, true);
      }
    }),
  );
}

/* --------------------------------------------------------- action items */
async function renderActions() {
  const filter = state.actionFilter || 'open';
  const data = await getJson(`/api/v1/actions?status=${filter}`);
  const groups = new Map();
  data.actions.forEach((item) => {
    const key = item.owner || 'Unassigned';
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(item);
  });
  el('#view').innerHTML = `
    <div class="card">
      <div class="card-head"><h2>${filter === 'open' ? `${data.open} open action item(s)` : 'Action items'}</h2>
        <div class="tabs">${['open', 'done', 'all'].map((key) => `<button type="button" data-action-filter="${key}" class="${key === filter ? 'active' : ''}">${key[0].toUpperCase() + key.slice(1)}</button>`).join('')}</div></div>
      <p class="muted">Collected from the latest summary of every meeting. Owners and due dates come from what was said.</p>
      ${[...groups.entries()].map(([owner, items]) => `<h3 class="mt-4">${esc(owner)}</h3><div class="list">${items.map((item) => `
        <div class="item slim"><div>
          <div class="title">${esc(item.task)}</div>
          <div class="meta">${item.due ? `due ${esc(item.due)} · ` : ''}<a href="#" data-open-meeting="${esc(item.meeting_id)}">${esc(item.meeting_title)}</a></div></div>
          <div class="row tight"><span class="badge ${item.status === 'done' ? 'ok' : item.status === 'open' ? 'warn' : ''}">${esc(item.status)}</span>
            ${item.status !== 'done' ? `<button class="btn sm" data-action-done="${esc(item.summary_id)}:${item.index}">Done</button>` : `<button class="btn sm ghost" data-action-open="${esc(item.summary_id)}:${item.index}">Reopen</button>`}
          </div></div>`).join('')}</div>`).join('') || '<p class="empty mt-3">Nothing here. Summarise a meeting to collect its action items.</p>'}
    </div>`;
  const view = el('#view');
  view.querySelectorAll('[data-action-filter]').forEach((node) =>
    node.addEventListener('click', () => {
      state.actionFilter = node.dataset.actionFilter;
      render();
    }),
  );
  const setStatus = async (key, status) => {
    const [summary, index] = key.split(':');
    try {
      await api(`/api/v1/actions/${summary}/${index}`, { method: 'PATCH', body: { status } });
      render();
    } catch (error) {
      toast(error.message, true);
    }
  };
  view.querySelectorAll('[data-action-done]').forEach((node) => node.addEventListener('click', () => setStatus(node.dataset.actionDone, 'done')));
  view.querySelectorAll('[data-action-open]').forEach((node) => node.addEventListener('click', () => setStatus(node.dataset.actionOpen, 'open')));
  view.querySelectorAll('[data-open-meeting]').forEach((node) =>
    node.addEventListener('click', (event) => {
      event.preventDefault();
      state.meetingId = node.dataset.openMeeting;
      setView('meetings');
    }),
  );
}

/* -------------------------------------------------------------- dubbing */
const DUB_ACTIVE = new Set(['queued', 'running']);

async function pollDubJob(jobId, onDone) {
  for (;;) {
    let job;
    try {
      job = (await getJson(`/api/v1/dub/jobs/${jobId}`)).job;
    } catch (error) {
      toast(error.message, true);
      return null;
    }
    const bar = el('#dub-progress');
    if (bar && DUB_ACTIVE.has(job.state)) bar.innerHTML = `${progressHtml({ percent: (job.progress || 0) * 100 })}<div class="meta">${esc(job.step || job.kind)}</div>`;
    if (!DUB_ACTIVE.has(job.state)) {
      if (bar) bar.innerHTML = '';
      if (job.state === 'failed') toast(`${job.kind} failed: ${job.error}`, true);
      if (onDone) onDone(job);
      return job;
    }
    await new Promise((resolve) => setTimeout(resolve, 800));
  }
}

async function renderDubbing() {
  if (state.dubId) return renderDubEditor(state.dubId);
  const [{ projects, jobs }, langs, voices] = await Promise.all([
    getJson('/api/v1/dub/projects'),
    getJson('/api/v1/dub/languages'),
    loadEngine(),
  ]);
  const languages = Object.entries(langs.languages).sort((a, b) => a[1].localeCompare(b[1]));
  const ttsEngines = (voices && voices.tts ? voices.tts : []).filter((e) => e.available && e.name !== 'mock');
  el('#view').innerHTML = `
    ${langs.ffmpeg ? '' : '<div class="banner warn mb-4"><strong>ffmpeg is not installed.</strong> <span class="muted">Dubbing needs it to read video and write MP4 — install ffmpeg or set NOTEVOICE_FFMPEG.</span></div>'}
    <div class="grid cols-2">
      <div class="card">
        <h2>New dub</h2>
        <p class="muted">Import a video or recording; it is transcribed into timed lines, translated by your local LLM, and voiced line by line — all on this machine.</p>
        <div class="field"><label>Video or audio file</label><input type="file" id="dub-file" accept="video/*,audio/*" /></div>
        <div class="row">
          <div class="field"><label>Translate into</label><select id="dub-target">${languages.map(([code, name]) => `<option value="${code}" ${code === 'hi' ? 'selected' : ''}>${esc(name)}</option>`).join('')}</select></div>
          <div class="field"><label>Spoken language</label><select id="dub-source"><option value="auto">Detect</option>${languages.map(([code, name]) => `<option value="${code}">${esc(name)}</option>`).join('')}</select></div>
        </div>
        <div class="field"><label>Voice</label><select id="dub-voice-mode">
          <option value="clone">Clone the speaker (needs their consent)</option>
          <option value="library">A library voice</option></select></div>
        <div class="field hidden" id="dub-engine-field"><label>Library engine</label><select id="dub-engine">
          ${ttsEngines.map((e) => `<option value="${esc(e.name)}">${esc(e.name)}</option>`).join('') || '<option value="">no voice engine installed</option>'}</select></div>
        <label class="toggle-row" id="dub-consent-row"><input type="checkbox" id="dub-consent" /> The speaker agreed to having their voice cloned for this dub</label>
        <div class="field"><label>Mix</label><select id="dub-mix">
          <option value="voiceover">Voice-over: original ducked under the dub</option>
          <option value="replace">Replace: dub only</option></select></div>
        <div class="field"><label>Glossary (optional)</label><input id="dub-glossary" placeholder="NoteVoice, Priya, ISO 27001" /></div>
        <button class="btn primary" data-action="dub-create">Import &amp; analyse</button>
        <div id="dub-progress" class="mt-3"></div>
      </div>
      <div class="card">
        <h2>Dub projects</h2>
        <div class="list">${projects.map((p) => `<div class="item slim"><div>
            <div class="title">${esc(p.title)}</div>
            <div class="meta">${esc(langs.languages[p.target_language] || p.target_language)} · ${fmtDuration(p.duration_ms)} · ${p.lines} lines · ${p.translated} translated · ${p.voiced} voiced${p.needs_fix ? ` · <span class="danger">${p.needs_fix} need fixing</span>` : ''}</div></div>
            <div class="row tight"><span class="badge">${esc(p.status)}</span><button class="btn sm" data-dub-open="${esc(p.id)}">Open</button></div></div>`).join('') || '<p class="empty">No dub projects yet.</p>'}</div>
        ${(jobs || []).filter((j) => DUB_ACTIVE.has(j.state)).length ? '<p class="muted mt-3">A job is running…</p>' : ''}
      </div>
    </div>`;
  const mode = el('#dub-voice-mode');
  const syncMode = () => {
    el('#dub-engine-field').classList.toggle('hidden', mode.value !== 'library');
    el('#dub-consent-row').classList.toggle('hidden', mode.value !== 'clone');
  };
  mode.addEventListener('change', syncMode);
  syncMode();
  document.querySelectorAll('[data-dub-open]').forEach((node) =>
    node.addEventListener('click', () => {
      state.dubId = node.dataset.dubOpen;
      render();
    }),
  );
  el('#view').querySelector('[data-action="dub-create"]').addEventListener('click', async (event) => {
    const file = el('#dub-file').files[0];
    if (!file) return toast('Choose a video or audio file', true);
    if (mode.value === 'clone' && !el('#dub-consent').checked) return toast('Cloning needs the speaker’s consent', true);
    const form = new FormData();
    form.append('file', file);
    form.append('target_language', el('#dub-target').value);
    form.append('source_language', el('#dub-source').value);
    form.append('voice_mode', mode.value);
    form.append('engine', mode.value === 'library' ? el('#dub-engine').value : '');
    form.append('mix', el('#dub-mix').value);
    form.append('consent', el('#dub-consent').checked ? 'true' : 'false');
    form.append('glossary', el('#dub-glossary').value);
    const button = event.currentTarget;
    button.disabled = true;
    button.innerHTML = '<span class="spinner"></span>Uploading';
    try {
      const created = await postJson('/api/v1/dub/projects', form);
      button.innerHTML = '<span class="spinner"></span>Analysing';
      await pollDubJob(created.job.id, () => {
        state.dubId = created.project.id;
        render();
      });
    } catch (error) {
      toast(error.message, true);
      button.disabled = false;
      button.textContent = 'Import & analyse';
    }
  });
}

async function renderDubEditor(id) {
  const [{ project, jobs }, langs] = await Promise.all([getJson(`/api/v1/dub/projects/${id}`), getJson('/api/v1/dub/languages')]);
  const running = (jobs || []).find((job) => DUB_ACTIVE.has(job.state));
  const filter = state.dubFilter || 'all';
  const lines = project.lines.filter((line) => filter === 'all'
    || (filter === 'fix' && ((line.take && !line.take.fits) || line.stale || !line.text)));
  const suffix = state.token ? `?token=${encodeURIComponent(state.token)}` : '';
  el('#view').innerHTML = `
    <div class="row tight mb-3">
      <button class="btn ghost" data-action="dub-back">← All dubs</button>
      <h2 class="grow">${esc(project.title)} → ${esc(langs.languages[project.target_language] || project.target_language)}</h2>
      <span class="badge">${esc(project.status)}</span>
    </div>
    ${project.last_warning ? `<div class="banner warn mb-3">${esc(project.last_warning)}</div>` : ''}
    ${project.last_error ? `<div class="banner bad mb-3">${esc(project.last_error)}</div>` : ''}
    <div class="card">
      <div class="row tight">
        <button class="btn" data-action="dub-translate" ${running ? 'disabled' : ''}>Translate lines</button>
        <button class="btn primary" data-action="dub-generate" ${running ? 'disabled' : ''}>Generate voices</button>
        <button class="btn ghost" data-action="dub-paste">Paste or import subtitles</button>
        <select id="dub-filter" aria-label="Filter lines"><option value="all">All lines</option><option value="fix" ${filter === 'fix' ? 'selected' : ''}>Needs fixing</option></select>
        <span class="grow"></span>
        <select id="dub-format" aria-label="Export format">
          ${project.source.has_video ? '<option value="mp4">MP4 video</option>' : ''}
          <option value="wav">WAV</option><option value="mp3">MP3</option><option value="srt">SRT</option><option value="vtt">VTT</option><option value="txt">TXT</option></select>
        <label class="toggle-row"><input type="checkbox" id="dub-keep" /> keep original track</label>
        <button class="btn" data-action="dub-export" ${running ? 'disabled' : ''}>Export</button>
      </div>
      <div id="dub-progress" class="mt-3"></div>
      ${(project.exports || []).length ? `<div class="row tight mt-3">${project.exports.map((e) => `<a class="btn sm ghost" download href="/api/v1/dub/projects/${id}/files/${encodeURIComponent(e.name)}${suffix}">${esc(e.name)} · ${fmtBytes(e.bytes)}</a>`).join('')}</div>` : ''}
    </div>
    <div class="card mt-4">
      <div class="dub-lines">${lines.map((line) => {
        const take = line.take;
        const status = !line.text ? '<span class="badge warn">untranslated</span>'
          : line.stale ? '<span class="badge warn">changed — regenerate</span>'
          : take ? (take.fits ? `<span class="badge ok">fits${take.speed > 1.01 ? ` · ${take.speed}×` : ''}</span>` : '<span class="badge err">too long</span>')
          : '<span class="badge">not voiced</span>';
        return `<div class="dub-line" data-line="${esc(line.id)}">
          <div class="dub-time mono">${fmtDuration(line.start_ms)}–${fmtDuration(line.end_ms)}</div>
          <div class="dub-source">${esc(line.source_text)}</div>
          <textarea class="dub-text" data-line-text="${esc(line.id)}" ${line.locked ? 'disabled' : ''} placeholder="translation">${esc(line.text || '')}</textarea>
          <div class="dub-actions">${status}
            ${take && !line.stale ? `<audio controls preload="none" src="/api/v1/dub/projects/${id}/takes/${esc(line.id)}${suffix}"></audio>` : ''}
            <button class="btn sm ghost" data-line-gen="${esc(line.id)}">Generate</button>
            <button class="btn sm ghost" data-line-short="${esc(line.id)}">Shorten</button>
            <button class="btn sm ghost" data-line-lock="${esc(line.id)}">${line.locked ? 'Unlock' : 'Lock'}</button>
          </div></div>`;
      }).join('') || '<p class="empty">No lines match.</p>'}</div>
    </div>`;
  const view = el('#view');
  const after = () => render();
  if (running) pollDubJob(running.id, after);
  view.querySelector('[data-action="dub-back"]').addEventListener('click', () => {
    state.dubId = null;
    render();
  });
  el('#dub-filter').addEventListener('change', (event) => {
    state.dubFilter = event.currentTarget.value;
    render();
  });
  const start = async (path, body) => {
    try {
      const { job } = await postJson(path, body || {});
      pollDubJob(job.id, after);
      view.querySelectorAll('[data-action^="dub-"]').forEach((node) => {
        if (node.dataset.action !== 'dub-back') node.disabled = true;
      });
    } catch (error) {
      toast(error.message, true);
    }
  };
  view.querySelector('[data-action="dub-translate"]').addEventListener('click', () => start(`/api/v1/dub/projects/${id}/translate`));
  view.querySelector('[data-action="dub-generate"]').addEventListener('click', () => start(`/api/v1/dub/projects/${id}/generate`));
  view.querySelector('[data-action="dub-export"]').addEventListener('click', () => start(`/api/v1/dub/projects/${id}/export`, {
    format: el('#dub-format').value, keep_original_track: el('#dub-keep').checked, skip_stale: false,
  }));
  view.querySelectorAll('[data-line-text]').forEach((node) =>
    node.addEventListener('change', async () => {
      try {
        await api(`/api/v1/dub/projects/${id}/lines/${node.dataset.lineText}`, { method: 'PATCH', body: { text: node.value } });
        toast('Line saved');
      } catch (error) {
        toast(error.message, true);
      }
    }),
  );
  view.querySelectorAll('[data-line-gen]').forEach((node) =>
    node.addEventListener('click', () => start(`/api/v1/dub/projects/${id}/generate`, { line_ids: [node.dataset.lineGen], force: true })),
  );
  view.querySelectorAll('[data-line-lock]').forEach((node) =>
    node.addEventListener('click', async () => {
      const line = project.lines.find((item) => item.id === node.dataset.lineLock);
      await api(`/api/v1/dub/projects/${id}/lines/${line.id}`, { method: 'PATCH', body: { locked: !line.locked } }).catch((e) => toast(e.message, true));
      render();
    }),
  );
  view.querySelectorAll('[data-line-short]').forEach((node) =>
    node.addEventListener('click', async () => {
      node.disabled = true;
      try {
        const result = await postJson(`/api/v1/dub/projects/${id}/lines/${node.dataset.lineShort}/shorten`, {});
        openModal('Shorter line', `<p class="muted">Current (${result.current.length} chars)</p><p>${esc(result.current)}</p>
          <p class="muted mt-3">Suggestion (${result.suggestion.length} chars)</p><textarea id="short-text">${esc(result.suggestion)}</textarea>
          <button class="btn primary mt-3" id="short-use">Use it</button>`);
        el('#short-use').addEventListener('click', async () => {
          await api(`/api/v1/dub/projects/${id}/lines/${result.line_id}`, { method: 'PATCH', body: { text: el('#short-text').value } });
          closeModal();
          render();
        });
      } catch (error) {
        toast(error.message, true);
      }
      node.disabled = false;
    }),
  );
  view.querySelector('[data-action="dub-paste"]').addEventListener('click', () => {
    openModal('Paste a translation', `<p class="muted">Paste an SRT or VTT file (cues go to the line they overlap most), numbered lines, or one line per line.</p>
      <textarea id="paste-text" rows="10"></textarea><div class="row tight mt-3"><button class="btn" id="paste-preview">Preview</button><button class="btn primary" id="paste-apply">Apply</button></div>
      <div id="paste-result" class="list mt-3"></div>`);
    const run = async (apply) => {
      try {
        const result = await postJson(`/api/v1/dub/projects/${id}/paste`, { text: el('#paste-text').value, apply });
        el('#paste-result').innerHTML = result.changes.map((c) => `<div class="item slim"><div><div class="meta mono">${esc(c.line_id)}${result.skipped_locked.includes(c.line_id) ? ' · locked, skipped' : ''}</div><div>${esc(c.after)}</div></div></div>`).join('') || '<p class="empty">No changes.</p>';
        if (apply) {
          closeModal();
          render();
        }
      } catch (error) {
        toast(error.message, true);
      }
    };
    el('#paste-preview').addEventListener('click', () => run(false));
    el('#paste-apply').addEventListener('click', () => run(true));
  });
}

/* ------------------------------------------------------ download menus */
function withToken(url) {
  if (!state.token) return url;
  return `${url}${url.includes('?') ? '&' : '?'}token=${encodeURIComponent(state.token)}`;
}

function downloadMenu(base, formats, label = 'Download') {
  return `<span class="download-menu"><span class="muted">${esc(label)}</span>${formats
    .map(([format, text]) => `<a class="btn sm ghost" href="${esc(withToken(`${base}${base.includes('?') ? '&' : '?'}format=${format}`))}" download>${esc(text)}</a>`)
    .join('')}</span>`;
}

/* ------------------------------------------------------------ model hub */
const HUB_TABS = [
  ['recommended', 'Recommended'],
  ['stt', 'Transcription'],
  ['tts', 'Voices'],
  ['piper', 'Piper voices'],
  ['llm', 'Writing (LLM)'],
  ['runtime', 'Runtime'],
  ['installed', 'Installed'],
];
const CAPABILITY_LABELS = {
  speech: ['Speech', 'Text to speech in the Studio, Stories and agents'],
  transcription: ['Transcription', 'Meeting transcripts and imports'],
  dictation: ['Dictation', 'Push-to-talk and captures'],
  writing: ['Writing help', 'Summaries, meeting chat and polish'],
};
const STATE_TEXT = {
  ready: 'Ready',
  demo: 'Demo engine only',
  basic: 'Basic (no LLM)',
  not_downloaded: 'Not downloaded',
  downloading: 'Downloading…',
  needs_runtime: 'Runtime missing',
};

function fmtEta(seconds) {
  if (seconds == null) return '';
  if (seconds < 60) return `${seconds}s left`;
  if (seconds < 3600) return `${Math.round(seconds / 60)} min left`;
  return `${(seconds / 3600).toFixed(1)} h left`;
}

function progressHtml(job) {
  const pct = Math.max(0, Math.min(100, job.percent || 0));
  const parts = [`${pct.toFixed(1)}%`];
  if (job.speed_bps) parts.push(`${fmtBytes(job.speed_bps)}/s`);
  if (job.eta_seconds != null) parts.push(fmtEta(job.eta_seconds));
  if (job.state === 'verifying') parts.push('verifying checksum');
  return `<div class="progress" role="progressbar" aria-valuenow="${Math.round(pct)}" aria-valuemin="0" aria-valuemax="100">
      <span style="width:${pct}%"></span></div>
    <div class="meta">${esc(parts.join(' · '))}</div>`;
}

function modelActions(model, policy) {
  if (model.job) {
    return `<div class="model-progress">${progressHtml(model.job)}</div>
      <button class="btn sm ghost" data-hub-cancel="${esc(model.job.id)}">Cancel</button>`;
  }
  const installed = model.state === 'installed' || model.state === 'manual';
  if (installed) {
    const runtimeNote = model.runtime_ready && !model.runtime_ready.ready
      ? `<span class="badge warn" title="${esc(model.runtime_ready.missing)}">needs runtime</span>`
      : '<span class="badge ok">installed</span>';
    return `${runtimeNote}
      ${model.state === 'manual' ? '<span class="badge" title="Placed by hand; not checksum-verified">manual</span>' : ''}
      <button class="btn sm ghost" data-hub-unload="${esc(model.id)}" title="Free memory, keep files">Unload</button>
      <button class="btn sm danger" data-hub-delete="${esc(model.id)}">Delete</button>`;
  }
  const blocked = !policy.downloads_allowed;
  const label = model.state === 'partial' ? 'Resume' : 'Download';
  return `<button class="btn sm primary" data-hub-install="${esc(model.id)}" ${blocked ? 'disabled' : ''}
      title="${blocked ? 'Offline mode is on' : `Download ${fmtBytes(model.size_bytes)} and verify`}">${label} · ${fmtBytes(model.size_bytes)}</button>`;
}

function modelCard(model, policy) {
  const langs = (model.languages || []).slice(0, 8).join(', ') + ((model.languages || []).length > 8 ? '…' : '');
  const nc = model.commercial === false;
  return `<div class="model-card" data-model="${esc(model.id)}">
    <div class="model-head">
      <div><div class="title">${esc(model.name)}</div>
        <div class="meta">${esc(model.family)}${langs ? ` · ${esc(langs)}` : ''}</div></div>
      ${model.tier ? `<span class="badge tier-${esc(model.tier)}">${esc(model.tier)}</span>` : ''}
    </div>
    <p class="muted">${esc(model.description)}</p>
    <div class="model-tags">
      <span class="badge ${nc ? 'err' : ''}" title="Weights licence">${esc(model.license)}${nc ? ' · non-commercial' : ''}</span>
      ${model.ram_mb ? `<span class="badge" title="Approximate memory while loaded">RAM ${fmtBytes(model.ram_mb * 1048576)}</span>` : ''}
      ${model.pinned ? '<span class="badge ok" title="Every file is pinned to a SHA-256 and verified">verified</span>' : ''}
      ${model.recommended ? '<span class="badge warn">recommended</span>' : ''}
    </div>
    <div class="model-foot">${modelActions(model, policy)}</div>
  </div>`;
}

function readinessCards(report, compact = false) {
  if (!report || report.engine_running === false || !report.capabilities) {
    return `<div class="banner bad"><strong>The NoteVoice engine isn't running.</strong>
      <span class="muted">Start it with <span class="mono">make dev</span> or the desktop app, then retry.</span>
      <button class="btn sm" data-action="retry-readiness">Retry</button></div>`;
  }
  return `<div class="readiness ${compact ? 'compact' : ''}">${Object.entries(CAPABILITY_LABELS)
    .map(([key, [label, hint]]) => {
      const cap = report.capabilities[key];
      if (!cap) return '';
      const ok = cap.state === 'ready';
      const fix = cap.fix && !ok && cap.state !== 'downloading'
        ? `<button class="btn sm primary" data-hub-install="${esc(cap.fix.install)}">Get ${esc(cap.fix.label.split(' (')[0])} · ${fmtBytes(cap.fix.bytes)}</button>`
        : '';
      return `<div class="cap ${ok ? 'ok' : 'warn'}">
        <div class="cap-head"><span class="dot" aria-hidden="true"></span><strong>${label}</strong>
          <span class="badge ${ok ? 'ok' : 'warn'}">${esc(STATE_TEXT[cap.state] || cap.state)}</span></div>
        <div class="meta">${ok ? esc(`${cap.engine}${cap.model ? ` · ${cap.model}` : ''}`) : esc(hint)}</div>
        ${fix}
      </div>`;
    })
    .join('')}</div>`;
}

function filterModels(models, tab, query, lang) {
  const q = query.trim().toLowerCase();
  return models.filter((model) => {
    const installed = model.state === 'installed' || model.state === 'manual';
    let keep = true;
    if (tab === 'recommended') keep = model.recommended || installed || Boolean(model.job);
    else if (tab === 'tts') keep = model.kind === 'tts' && model.family !== 'piper';
    else if (tab === 'piper') keep = model.family === 'piper' && (!lang || (model.languages || [])[0] === lang);
    else if (tab === 'installed') keep = installed;
    else keep = model.kind === tab;
    if (!keep) return false;
    if (!q) return true;
    return `${model.id} ${model.name} ${model.description} ${(model.languages || []).join(' ')}`.toLowerCase().includes(q);
  });
}

async function hubInstall(id, button) {
  if (button) {
    button.disabled = true;
    button.innerHTML = '<span class="spinner"></span>Queued';
  }
  try {
    await postJson('/api/v1/hub/install', { id });
    toast('Download started — it keeps going if you leave this page');
    startHubPolling();
    if (state.view === 'models') render();
  } catch (error) {
    toast(error.message, true);
    if (button) {
      button.disabled = false;
      button.textContent = 'Download';
    }
  }
}

function startHubPolling() {
  if (state.hubPoll) return;
  const known = new Map();
  state.hubPoll = setInterval(async () => {
    let jobs = [];
    try {
      jobs = (await getJson('/api/v1/hub/jobs')).jobs || [];
    } catch (_) {
      return;
    }
    const active = jobs.filter((job) => ['queued', 'running', 'verifying'].includes(job.state));
    let finished = false;
    for (const job of jobs) {
      const before = known.get(job.id);
      if (before && ['queued', 'running', 'verifying'].includes(before) && !['queued', 'running', 'verifying'].includes(job.state)) {
        finished = true;
        if (job.state === 'done') toast(`${job.model_id} installed and verified`);
        if (job.state === 'failed') toast(`${job.model_id}: ${job.error}`, true);
      }
      known.set(job.id, job.state);
      const card = document.querySelector(`.model-card[data-model="${CSS.escape ? CSS.escape(job.model_id) : job.model_id}"] .model-progress`);
      if (card && ['queued', 'running', 'verifying'].includes(job.state)) card.innerHTML = progressHtml(job);
    }
    const wizardBar = el('#setup-progress');
    if (wizardBar && active.length) {
      const total = active.reduce((sum, job) => sum + (job.bytes_total || 0), 0);
      const done = active.reduce((sum, job) => sum + (job.bytes_done || 0), 0);
      wizardBar.innerHTML = progressHtml({ percent: total ? (100 * done) / total : 0, speed_bps: active.reduce((s, j) => s + (j.speed_bps || 0), 0) });
    }
    if (finished && state.view === 'models') render();
    if (!active.length) {
      clearInterval(state.hubPoll);
      state.hubPoll = null;
      if (finished) {
        if (['studio', 'record', 'captures'].includes(state.view)) render();
        document.dispatchEvent(new CustomEvent('hub-idle'));
      }
    }
  }, 1000);
}

async function renderModels() {
  const [catalog, readiness, packs] = await Promise.all([
    getJson('/api/v1/hub/catalog'),
    getJson('/api/v1/readiness').catch(() => null),
    getJson('/api/v1/hub/packs').catch(() => ({ packs: [] })),
  ]);
  const policy = catalog.policy || {};
  const disk = catalog.disk || {};
  const tab = state.hubTab || 'recommended';
  const lang = state.hubLang || '';
  const query = state.hubQuery || '';
  const models = filterModels(catalog.models, tab, query, lang);
  if (catalog.models.some((model) => model.job)) startHubPolling();

  const piperLangs = [...new Map(
    catalog.models
      .filter((model) => model.family === 'piper')
      .map((model) => [model.languages[0], model.name.replace(/^Piper /, '').split(' — ')[0]]),
  ).entries()].sort((a, b) => a[1].localeCompare(b[1]));
  const installed = catalog.models.filter((model) => model.state === 'installed');
  const usedPct = disk.disk_total_bytes ? 100 * (1 - disk.disk_free_bytes / disk.disk_total_bytes) : 0;

  el('#view').innerHTML = `
    <div class="card hub-top">
      <div class="hub-network">
        <div>
          <h2>${policy.offline ? 'Offline mode is on' : 'Models download only when you ask'}</h2>
          <p class="muted">${policy.offline
            ? 'No downloads and no cloud providers. Everything installed keeps working without internet.'
            : 'Every file is pinned to a checksum and verified. Turn on offline mode to block all network access.'}</p>
        </div>
        <label class="switch" title="${policy.offline_locked ? 'Locked by NOTEVOICE_OFFLINE on this host' : 'Airplane mode for NoteVoice'}">
          <input type="checkbox" id="offline-switch" ${policy.offline ? 'checked' : ''} ${policy.offline_locked ? 'disabled' : ''} />
          <span class="slider" aria-hidden="true"></span><span>Offline mode</span>
        </label>
      </div>
      <div class="hub-disk">
        <div class="progress thin"><span style="width:${usedPct.toFixed(1)}%"></span></div>
        <div class="meta">${fmtBytes(disk.models_bytes || 0)} of models · ${fmtBytes(disk.disk_free_bytes || 0)} free ·
          <span class="mono">${esc(disk.models_dir || '')}</span>${policy.hf_endpoint && !policy.hf_endpoint.includes('huggingface.co') ? ` · mirror ${esc(policy.hf_endpoint)}` : ''}</div>
      </div>
    </div>
    <div class="mt-4">${readinessCards(readiness)}</div>
    <div class="card mt-4">
      <div class="hub-filters">
        <div class="tabs" role="tablist">${HUB_TABS.map(([key, label]) =>
          `<button type="button" role="tab" data-hub-tab="${key}" class="${key === tab ? 'active' : ''}" aria-selected="${key === tab}">${label}</button>`).join('')}</div>
        <div class="row tight">
          ${tab === 'piper' ? `<select id="hub-lang" aria-label="Language"><option value="">All ${piperLangs.length} languages</option>
            ${piperLangs.map(([code, name]) => `<option value="${esc(code)}" ${code === lang ? 'selected' : ''}>${esc(name)}</option>`).join('')}</select>` : ''}
          <input id="hub-search" type="search" placeholder="Filter: hindi, whisper, 4b…" value="${esc(query)}" aria-label="Filter models" />
        </div>
      </div>
      <div class="model-grid mt-3">${models.map((model) => modelCard(model, policy)).join('') || '<p class="empty">Nothing matches this filter.</p>'}</div>
    </div>
    <div class="grid cols-2 mt-4">
      <div class="card">
        <h2>Move models to an air-gapped machine</h2>
        <p class="muted">Export installed models to a <span class="mono">.nvpack</span>, carry it over, and import it there. Imports are checked against the pinned catalogue hashes, so a pack cannot carry altered weights.</p>
        <div class="list pick-list">${installed.filter((m) => m.kind !== 'runtime').map((model) => `<label class="toggle-row"><input type="checkbox" data-pack-id="${esc(model.id)}" /> ${esc(model.name)} <span class="muted">· ${fmtBytes(model.size_on_disk || model.size_bytes)}</span></label>`).join('') || '<p class="empty">Install a model first.</p>'}</div>
        <div class="row tight mt-3"><button class="btn" data-action="pack-export">Export selected</button></div>
        <div class="list mt-3">${(packs.packs || []).slice(0, 5).map((pack) => `<div class="item slim"><div><div class="title mono">${esc(pack.name)}</div>
          <div class="meta">${fmtBytes(pack.bytes)} · ${fmtDate(new Date(pack.modified * 1000).toISOString())}</div></div>
          <a class="btn sm ghost" href="/api/v1/hub/packs/${encodeURIComponent(pack.name)}${state.token ? `?token=${encodeURIComponent(state.token)}` : ''}" download>Download</a></div>`).join('')}</div>
      </div>
      <div class="card">
        <h2>Import without internet</h2>
        <div class="field"><label>Model pack file on this host</label><input id="pack-path" placeholder="/media/usb/notevoice-models.nvpack" /></div>
        <button class="btn" data-action="pack-import">Import pack</button>
        <div class="divider"></div>
        <div class="field"><label>Or a folder with downloaded model files</label><input id="scan-path" placeholder="~/Downloads" /></div>
        <p class="muted">Files are recognised by size and SHA-256, whatever they are named.</p>
        <div class="row tight"><button class="btn ghost" data-action="scan-preview">Find models</button>
          <button class="btn" data-action="scan-apply">Copy them in</button></div>
        <div id="scan-result" class="list mt-3"></div>
      </div>
    </div>`;

  const view = el('#view');
  view.querySelectorAll('[data-hub-tab]').forEach((node) =>
    node.addEventListener('click', () => {
      state.hubTab = node.dataset.hubTab;
      render();
    }),
  );
  const search = el('#hub-search');
  search.addEventListener('input', () => {
    clearTimeout(state.hubSearchTimer);
    state.hubSearchTimer = setTimeout(() => {
      state.hubQuery = search.value;
      render();
    }, 250);
  });
  const langSelect = el('#hub-lang');
  if (langSelect) langSelect.addEventListener('change', () => {
    state.hubLang = langSelect.value;
    render();
  });
  el('#offline-switch').addEventListener('change', async (event) => {
    try {
      const result = await postJson('/api/v1/hub/policy', { offline: event.currentTarget.checked });
      toast(result.offline ? 'Offline mode on — nothing leaves this machine' : 'Offline mode off');
      render();
    } catch (error) {
      toast(error.message, true);
      render();
    }
  });
  bindHubButtons(view);
  view.querySelector('[data-action="pack-export"]').addEventListener('click', async (event) => {
    const ids = [...view.querySelectorAll('[data-pack-id]:checked')].map((node) => node.dataset.packId);
    if (!ids.length) return toast('Tick at least one model', true);
    const button = event.currentTarget;
    button.disabled = true;
    button.innerHTML = '<span class="spinner"></span>Packing';
    try {
      const result = await postJson('/api/v1/hub/packs/export', { ids });
      toast(`Wrote ${fmtBytes(result.bytes)} pack`);
      render();
    } catch (error) {
      toast(error.message, true);
      button.disabled = false;
      button.textContent = 'Export selected';
    }
  });
  view.querySelector('[data-action="pack-import"]').addEventListener('click', async () => {
    const path = el('#pack-path').value.trim();
    if (!path) return toast('Enter the path of a .nvpack file', true);
    try {
      const result = await postJson('/api/v1/hub/packs/import', { path });
      toast(`Imported ${result.imported.length} model(s), every file verified`);
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  const scan = async (apply) => {
    const path = el('#scan-path').value.trim();
    if (!path) return toast('Enter a folder path', true);
    el('#scan-result').innerHTML = '<p class="muted"><span class="spinner"></span>Hashing candidate files…</p>';
    try {
      const result = await postJson('/api/v1/hub/scan', { path, apply });
      el('#scan-result').innerHTML = result.matches.length
        ? result.matches.map((match) => `<div class="item slim"><div><div class="title">${esc(match.model)}</div><div class="meta mono">${esc(match.found)}</div></div></div>`).join('')
        : '<p class="empty">No catalogue files found there.</p>';
      if (apply) {
        toast(`Installed ${result.installed.length} model(s)`);
        render();
      }
    } catch (error) {
      el('#scan-result').innerHTML = '';
      toast(error.message, true);
    }
  };
  view.querySelector('[data-action="scan-preview"]').addEventListener('click', () => scan(false));
  view.querySelector('[data-action="scan-apply"]').addEventListener('click', () => scan(true));
}

function bindHubButtons(root) {
  root.querySelectorAll('[data-hub-install]').forEach((node) =>
    node.addEventListener('click', () => hubInstall(node.dataset.hubInstall, node)),
  );
  root.querySelectorAll('[data-hub-cancel]').forEach((node) =>
    node.addEventListener('click', async () => {
      try {
        await api(`/api/v1/hub/jobs/${node.dataset.hubCancel}`, { method: 'DELETE' });
        toast('Download cancelled — partial data is kept so it can resume');
        setTimeout(render, 400);
      } catch (error) {
        toast(error.message, true);
      }
    }),
  );
  root.querySelectorAll('[data-hub-delete]').forEach((node) =>
    node.addEventListener('click', async () => {
      if (!confirm(`Delete ${node.dataset.hubDelete} from disk? You can download it again later.`)) return;
      try {
        const result = await api(`/api/v1/hub/models/${node.dataset.hubDelete}`, { method: 'DELETE' }).then((r) => r.json());
        toast(`Deleted · ${fmtBytes(result.freed_bytes || 0)} freed`);
        render();
      } catch (error) {
        toast(error.message, true);
      }
    }),
  );
  root.querySelectorAll('[data-hub-unload]').forEach((node) =>
    node.addEventListener('click', async () => {
      try {
        const result = await postJson(`/api/v1/models/${node.dataset.hubUnload}/unload`, {});
        toast(result.unloaded && result.unloaded.length ? `Freed memory: ${result.unloaded.join(', ')}` : 'Nothing was loaded');
      } catch (error) {
        toast(error.message, true);
      }
    }),
  );
  root.querySelectorAll('[data-action="retry-readiness"]').forEach((node) =>
    node.addEventListener('click', () => render()),
  );
}

/* Readiness banner shown at the top of pages that need a capability. */
async function readinessBanner(capabilities) {
  const seq = renderSeq;
  let report;
  try {
    report = await getJson('/api/v1/readiness');
  } catch (_) {
    return;
  }
  if (seq !== renderSeq) return;
  const missing = capabilities
    .map((key) => [key, report.capabilities && report.capabilities[key]])
    .filter(([, cap]) => cap && cap.state !== 'ready' && !(cap.state === 'basic'));
  if (report.engine_running === false) {
    el('#view').insertAdjacentHTML('afterbegin', `<div class="banner bad mb-4"><strong>The NoteVoice engine isn't running.</strong>
      <span class="muted">Generate and transcribe are paused until it is back.</span></div>`);
    return;
  }
  if (!missing.length) return;
  const html = missing
    .map(([key, cap]) => {
      const [label] = CAPABILITY_LABELS[key];
      const fix = cap.fix
        ? `<button class="btn sm primary" data-hub-install="${esc(cap.fix.install)}">Download ${esc(cap.fix.label.split(' (')[0])} (${fmtBytes(cap.fix.bytes)})</button>`
        : '';
      const detail = cap.state === 'demo'
        ? 'Using the offline demo engine (placeholder output).'
        : cap.state === 'downloading' ? 'A model is downloading.' : (cap.detail || '');
      return `<div class="banner warn mb-3"><strong>${label} isn't ready:</strong> <span class="muted">${esc(detail)}</span>
        ${fix}<button class="btn sm ghost" data-goto="models">Choose another</button></div>`;
    })
    .join('');
  const view = el('#view');
  view.insertAdjacentHTML('afterbegin', `<div class="banners">${html}</div>`);
  bindHubButtons(view.querySelector('.banners'));
  view.querySelectorAll('.banners [data-goto]').forEach((node) =>
    node.addEventListener('click', () => setView(node.dataset.goto)),
  );
}

/* ---------------------------------------------------- first-run setup */
const setupWizard = {
  step: 0,
  check: null,
  tier: '',
  async open() {
    this.step = 0;
    openModal('Set up NoteVoice', '<div class="skeleton" aria-hidden="true"><span></span><span></span></div>');
    el('#modal').classList.add('wide');
    try {
      this.check = await getJson('/api/v1/hub/system');
      this.tier = this.check.recommended_tier;
    } catch (error) {
      el('#modal-body').innerHTML = `<p class="muted">${esc(error.message)}</p>`;
      return;
    }
    this.paint();
  },
  steps: ['Check', 'Starter models', 'Privacy', 'Try it'],
  paint() {
    const c = this.check;
    const header = `<ol class="steps">${this.steps.map((name, i) => `<li class="${i === this.step ? 'active' : i < this.step ? 'done' : ''}">${name}</li>`).join('')}</ol>`;
    let body = '';
    if (this.step === 0) {
      const runtimes = Object.entries(c.runtimes).map(([name, ok]) => `<span class="badge ${ok ? 'ok' : ''}">${esc(name)}</span>`).join(' ');
      body = `<div class="grid cols-3">
          <div class="kpi"><small>Memory</small><strong>${fmtBytes(c.ram_mb * 1048576)}</strong></div>
          <div class="kpi"><small>Processor</small><strong>${c.cpu_cores} cores</strong></div>
          <div class="kpi"><small>Accelerator</small><strong>${esc(c.gpu.kind === 'cpu' ? 'CPU only' : c.gpu.name || c.gpu.kind)}</strong></div>
          <div class="kpi"><small>Free disk</small><strong>${fmtBytes(c.disk.disk_free_bytes)}</strong></div>
        </div>
        <p class="muted mt-3">${esc(c.os)} · models go to <span class="mono">${esc(c.disk.models_dir)}</span></p>
        <p class="muted">Runtimes: ${runtimes}</p>
        <p class="muted">Network: ${c.network.offline ? 'offline mode is on — downloads are blocked' : c.model_host_reachable === null ? 'not checked' : c.model_host_reachable ? 'model host reachable' : 'model host NOT reachable (proxy or firewall?)'}</p>
        <div class="row tight mt-3"><button class="btn ghost" data-setup="probe">Check the model host</button>
          <button class="btn primary" data-setup="next">Continue</button></div>`;
    } else if (this.step === 1) {
      body = `<p class="muted">Every starter is commercially licensed and runs on CPU. You can add or remove models any time in Models.</p>
        <div class="tier-grid">${Object.entries(c.tiers).map(([key, tier]) => `
          <label class="tier ${key === this.tier ? 'active' : ''} ${tier.disabled_reason ? 'disabled' : ''}">
            <input type="radio" name="tier" value="${key}" ${key === this.tier ? 'checked' : ''} ${tier.disabled_reason ? 'disabled' : ''} />
            <strong>${esc(tier.label)}${key === c.recommended_tier ? ' <span class="badge ok">recommended</span>' : ''}</strong>
            <span class="muted">${esc(tier.summary)}</span>
            <span class="meta">${tier.download_bytes ? `Download ${fmtBytes(tier.download_bytes)}` : 'Already installed'}</span>
            <span class="meta">${tier.models.map(esc).join(' · ')}</span>
            ${tier.disabled_reason ? `<span class="badge warn">${esc(tier.disabled_reason)}</span>` : ''}
          </label>`).join('')}</div>
        <div id="setup-progress" class="mt-3"></div>
        <div class="row tight mt-3"><button class="btn ghost" data-setup="skip">Skip for now</button>
          <button class="btn primary" data-setup="install">Download &amp; continue</button></div>`;
    } else if (this.step === 2) {
      body = `<p>Your models are on this machine. Meetings, voices and transcripts are stored in your data folder and never uploaded.</p>
        <label class="toggle-row mt-3"><input type="checkbox" id="setup-offline" ${c.network.offline ? 'checked' : ''} />
          Turn on offline mode now (blocks every download and cloud provider; recommended for confidential work)</label>
        <label class="toggle-row"><input type="checkbox" id="setup-llm" checked />
          Use the local LLM for summaries and meeting chat when one is installed</label>
        <div class="row tight mt-3"><button class="btn primary" data-setup="privacy">Continue</button></div>`;
    } else {
      body = `<p>Hear your starter voice and see it transcribed back — both on this machine.</p>
        <div class="row tight mt-3"><button class="btn primary" data-setup="try">Play a welcome line</button></div>
        <div id="setup-try" class="mt-3"></div>
        <div class="row tight mt-4"><button class="btn" data-setup="finish">Finish</button></div>`;
    }
    el('#modal-body').innerHTML = header + body;
    this.bind();
  },
  bind() {
    const body = el('#modal-body');
    body.querySelectorAll('input[name="tier"]').forEach((node) =>
      node.addEventListener('change', () => {
        this.tier = node.value;
        this.paint();
      }),
    );
    const on = (name, handler) => {
      const node = body.querySelector(`[data-setup="${name}"]`);
      if (node) node.addEventListener('click', handler);
    };
    on('next', () => { this.step = 1; this.paint(); });
    on('probe', async () => {
      this.check = await getJson('/api/v1/hub/system?probe=true');
      this.paint();
    });
    on('skip', () => { this.step = 2; this.paint(); });
    on('install', async (event) => {
      const tier = this.check.tiers[this.tier];
      const todo = tier.models.filter((id) => !tier.installed.includes(id));
      event.currentTarget.disabled = true;
      try {
        for (const id of todo) await postJson('/api/v1/hub/install', { id });
      } catch (error) {
        toast(error.message, true);
        event.currentTarget.disabled = false;
        return;
      }
      if (!todo.length) {
        this.step = 2;
        return this.paint();
      }
      el('#setup-progress').innerHTML = progressHtml({ percent: 0 });
      startHubPolling();
      const done = async () => {
        document.removeEventListener('hub-idle', done);
        this.check = await getJson('/api/v1/hub/system');
        const missing = this.check.tiers[this.tier].models.filter((id) => !this.check.tiers[this.tier].installed.includes(id));
        if (missing.length) {
          toast(`Some downloads did not finish: ${missing.join(', ')} — retry from Models`, true);
        }
        this.step = 2;
        this.paint();
      };
      document.addEventListener('hub-idle', done);
    });
    on('privacy', async () => {
      try {
        const values = { 'setup.tier': this.tier };
        if (el('#setup-llm').checked) values['llm.provider'] = 'auto';
        await api('/api/v1/settings', { method: 'PATCH', body: { values } });
        if (el('#setup-offline').checked !== this.check.network.offline) {
          await postJson('/api/v1/hub/policy', { offline: el('#setup-offline').checked });
        }
      } catch (error) {
        toast(error.message, true);
      }
      this.step = 3;
      this.paint();
    });
    on('try', async (event) => {
      const button = event.currentTarget;
      button.disabled = true;
      button.innerHTML = '<span class="spinner"></span>Rendering';
      const target = el('#setup-try');
      try {
        const generation = await postJson('/api/v1/tts', {
          text: 'Welcome to NoteVoice. Everything you hear was generated on this computer.',
        });
        await waitForGeneration(generation.id);
        const suffix = state.token ? `?token=${encodeURIComponent(state.token)}` : '';
        target.innerHTML = `<audio controls autoplay src="/api/v1/generations/${generation.id}/audio${suffix}"></audio>`;
        button.textContent = 'Play again';
        button.disabled = false;
      } catch (error) {
        target.innerHTML = `<p class="muted">${esc(error.message)}</p>`;
        button.disabled = false;
        button.textContent = 'Retry';
      }
    });
    on('finish', async () => {
      try {
        await api('/api/v1/settings', { method: 'PATCH', body: { values: { 'setup.completed': 'true' } } });
      } catch (_) {
        /* a read-only key can still use the app */
      }
      try {
        localStorage.setItem('notevoice_setup_seen', '1');
      } catch (_) {
        /* ignore */
      }
      el('#modal').classList.remove('wide');
      closeModal();
      toast('Setup complete');
      render();
    });
  },
};

async function maybeRunSetup() {
  try {
    if (localStorage.getItem('notevoice_setup_seen') === '1') return;
  } catch (_) {
    /* storage disabled: fall through */
  }
  try {
    const [settings, readiness] = await Promise.all([getJson('/api/v1/settings'), getJson('/api/v1/readiness')]);
    if (settings['setup.completed'] === 'true' || readiness.engine_running === false) return;
    const caps = readiness.capabilities || {};
    const needs = ['speech', 'transcription'].some((key) => caps[key] && caps[key].state !== 'ready');
    if (needs) {
      try {
        localStorage.setItem('notevoice_setup_seen', '1');
      } catch (_) {
        /* ignore */
      }
      setupWizard.open();
    }
  } catch (_) {
    /* auth required or engine down: the normal views explain it */
  }
}

/* ------------------------------------------------------ AI providers */
const LLM_PROVIDERS = [
  ['auto', 'Automatic — best local model available', false],
  ['local', 'Built-in extractive (no model, always offline)', false],
  ['llamacpp', 'Local GGUF model (llama.cpp, from Models)', false],
  ['ollama', 'Ollama on this machine', false],
  ['openai-compatible', 'Local OpenAI-compatible server (vLLM, LM Studio)', false],
  ['anthropic', 'Anthropic Claude — cloud', true],
  ['openai', 'OpenAI — cloud', true],
  ['groq', 'Groq — cloud', true],
  ['openrouter', 'OpenRouter — cloud', true],
];

function providersCard(settings, offline) {
  const current = settings['llm.provider'] || 'auto';
  const isCloud = (LLM_PROVIDERS.find(([key]) => key === current) || [])[2];
  const keyName = (provider) => `llm.${provider.replace('-', '_')}.api_key`;
  const templates = (() => {
    try {
      return JSON.parse(settings['summary.templates'] || '[]');
    } catch (_) {
      return [];
    }
  })();
  return `<div class="card">
    <h2>AI providers</h2>
    <p class="muted">Summaries, meeting chat, dictation polish and dubbing translation. Local options never leave this machine; cloud options send transcript <em>text</em> (never audio) and are disabled in offline mode.</p>
    <div class="field"><label>Provider</label><select id="llm-provider">${LLM_PROVIDERS.map(([key, label, cloud]) =>
      `<option value="${key}" ${key === current ? 'selected' : ''} ${cloud && offline ? 'disabled' : ''}>${esc(label)}${cloud && offline ? ' (offline mode)' : ''}</option>`).join('')}</select></div>
    ${isCloud ? `<div class="banner warn mb-3">Cloud provider selected: transcript text will be sent to ${esc(current)} when you summarise or chat.</div>` : ''}
    <div class="field"><label>Model (optional)</label><input id="llm-model" placeholder="leave empty for the default" value="${esc(settings[`llm.${current.replace('-', '_')}.model`] || '')}" /></div>
    ${current === 'openai-compatible' ? `<div class="field"><label>Base URL</label><input id="llm-base" placeholder="http://127.0.0.1:8000/v1" value="${esc(settings['llm.openai_compatible.base_url'] || '')}" /></div>` : ''}
    ${isCloud || current === 'openai-compatible' ? `<div class="field"><label>API key (stored in the local database, never shown again)</label>
      <input id="llm-key" type="password" autocomplete="off" placeholder="paste a key" value="${esc(settings[keyName(current)] || '')}" /></div>` : ''}
    <button class="btn" data-action="save-provider">Save provider</button>
    <div class="divider"></div>
    <h3>Summary templates</h3>
    <p class="muted">Write the sections you want; they appear in the meeting summary menu as custom templates.</p>
    <div class="list">${templates.map((t) => `<div class="item slim"><div><div class="title">${esc(t.name)}</div><div class="meta">${esc(t.prompt.slice(0, 90))}</div></div>
      <button class="btn sm danger" data-template-delete="${esc(t.id)}">Delete</button></div>`).join('') || '<p class="empty">No custom templates yet.</p>'}</div>
    <div class="field mt-3"><label>Name</label><input id="tpl-name" placeholder="Security review" /></div>
    <div class="field"><label>Sections</label><textarea id="tpl-prompt" placeholder="## Findings (severity, asset)\n## Risk accepted\n## Remediation owners and dates"></textarea></div>
    <button class="btn ghost" data-action="add-template">Add template</button>
  </div>`;
}

function bindProviders(view, settings) {
  const select = view.querySelector('#llm-provider');
  if (!select) return;
  select.addEventListener('change', async () => {
    await api('/api/v1/settings', { method: 'PATCH', body: { values: { 'llm.provider': select.value } } }).catch((error) => toast(error.message, true));
    render();
  });
  view.querySelector('[data-action="save-provider"]').addEventListener('click', async () => {
    const provider = select.value;
    const name = provider.replace('-', '_');
    const values = { 'llm.provider': provider, [`llm.${name}.model`]: el('#llm-model').value.trim() };
    if (el('#llm-base')) values['llm.openai_compatible.base_url'] = el('#llm-base').value.trim();
    if (el('#llm-key')) values[`llm.${name}.api_key`] = el('#llm-key').value.trim();
    try {
      await api('/api/v1/settings', { method: 'PATCH', body: { values } });
      toast('Provider saved');
      render();
    } catch (error) {
      toast(error.message, true);
    }
  });
  const templates = (() => {
    try {
      return JSON.parse(settings['summary.templates'] || '[]');
    } catch (_) {
      return [];
    }
  })();
  const saveTemplates = async (list) => {
    await api('/api/v1/settings', { method: 'PATCH', body: { values: { 'summary.templates': JSON.stringify(list) } } });
    render();
  };
  view.querySelector('[data-action="add-template"]').addEventListener('click', async () => {
    const name = el('#tpl-name').value.trim();
    const prompt = el('#tpl-prompt').value.trim();
    if (!name || !prompt) return toast('Give the template a name and sections', true);
    const id = name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 40) || `t${Date.now()}`;
    try {
      await saveTemplates([...templates.filter((t) => t.id !== id), { id, name, prompt }]);
      toast('Template added');
    } catch (error) {
      toast(error.message, true);
    }
  });
  view.querySelectorAll('[data-template-delete]').forEach((node) =>
    node.addEventListener('click', () => saveTemplates(templates.filter((t) => t.id !== node.dataset.templateDelete)).catch((e) => toast(e.message, true))),
  );
}

/* ----------------------------------------------------------------- init */
function startEvents() {
  if (state.sse || typeof EventSource === 'undefined') return;
  const suffix = state.token ? `?token=${encodeURIComponent(state.token)}` : '';
  const source = new EventSource(`/api/v1/events${suffix}`);
  source.addEventListener('generation', (event) => {
    try {
      const payload = JSON.parse(event.data);
      state.events.unshift(payload);
      state.events = state.events.slice(0, 20);
      if (payload.status === 'completed') toast('Speech generation ready');
      if (payload.status === 'failed') toast(payload.detail || 'Generation failed', true);
      if (state.view === 'studio') render();
    } catch (_) {
      /* ignore malformed frames */
    }
  });
  source.onerror = () => {
    source.close();
    state.sse = null;
  };
  state.sse = source;
}

document.querySelectorAll('#nav button').forEach((button) => {
  button.addEventListener('click', () => setView(button.dataset.view));
});

/* ---------------------------------------------------------------- theme */
const THEME_KEY = 'notevoice_theme';
function applyTheme(theme) {
  document.documentElement.dataset.theme = theme === 'night' ? 'night' : 'warm';
  const button = el('#theme-toggle');
  if (button) {
    button.title = theme === 'night' ? 'Switch to the warm light theme' : 'Switch to the dark theme';
  }
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) meta.content = theme === 'night' ? '#12100e' : '#f6f2ec';
  try {
    localStorage.setItem(THEME_KEY, theme);
  } catch (_) {
    /* storage can be disabled; the theme still applies */
  }
}
try {
  applyTheme(localStorage.getItem(THEME_KEY) || 'warm');
} catch (_) {
  applyTheme('warm');
}
el('#theme-toggle').addEventListener('click', () =>
  applyTheme(document.documentElement.dataset.theme === 'night' ? 'warm' : 'night'),
);

/* ------------------------------------------------------ command palette */
{
  const mac = /mac|iphone|ipad/i.test(navigator.userAgentData?.platform || navigator.platform || '');
  const hint = document.getElementById('palette-hint');
  if (hint) hint.textContent = mac ? '⌘K' : 'Ctrl K';
}
const palette = {
  hits: [],
  index: 0,
  timer: null,
  isOpen() {
    return !el('#palette').classList.contains('hidden');
  },
  open() {
    el('#palette').classList.remove('hidden');
    const input = el('#palette-input');
    input.value = '';
    el('#palette-results').innerHTML = '<p class="palette-empty">Type to search your local archive.</p>';
    this.hits = [];
    this.index = 0;
    setTimeout(() => input.focus(), 20);
  },
  close() {
    el('#palette').classList.add('hidden');
  },
  render() {
    const box = el('#palette-results');
    if (!this.hits.length) {
      box.innerHTML = '<p class="palette-empty">No matches in meetings, notes or transcripts.</p>';
      return;
    }
    box.innerHTML = this.hits
      .map(
        (hit, position) => `<div class="palette-row ${position === this.index ? 'active' : ''}" data-hit="${position}">
          <div><div class="k">${esc(hit.kind)}</div><div class="t">${esc(hit.title || 'Untitled')}</div>
          <div class="s">${esc(String(hit.snippet || '').slice(0, 120))}</div></div>
          <span class="muted">${hit.at ? fmtDate(hit.at) : ''}</span>
        </div>`,
      )
      .join('');
    box.querySelectorAll('[data-hit]').forEach((node) =>
      node.addEventListener('click', () => this.pick(Number(node.dataset.hit))),
    );
  },
  async search(query) {
    if (!query.trim()) {
      this.hits = [];
      el('#palette-results').innerHTML = '<p class="palette-empty">Type to search your local archive.</p>';
      return;
    }
    try {
      const data = await getJson(`/api/v1/search?q=${encodeURIComponent(query)}`);
      this.hits = data.hits || [];
      this.index = 0;
      this.render();
    } catch (error) {
      el('#palette-results').innerHTML = `<p class="palette-empty">${esc(error.message)}</p>`;
    }
  },
  move(delta) {
    if (!this.hits.length) return;
    this.index = (this.index + delta + this.hits.length) % this.hits.length;
    this.render();
  },
  pick(position) {
    const hit = this.hits[position];
    if (!hit || !hit.meeting_id) return;
    this.close();
    state.meetingId = hit.meeting_id;
    state.meetingTab = hit.kind === 'segment' ? 'transcript' : 'summary';
    setView('meetings');
  },
};

el('#search-open').addEventListener('click', () => palette.open());
el('#quick-record').addEventListener('click', () => setView('record'));
el('#palette').addEventListener('click', (event) => {
  if (event.target === el('#palette')) palette.close();
});
el('#palette-input').addEventListener('input', (event) => {
  const query = event.currentTarget.value;
  clearTimeout(palette.timer);
  palette.timer = setTimeout(() => palette.search(query), 200);
});
document.addEventListener('keydown', (event) => {
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
    event.preventDefault();
    if (palette.isOpen()) palette.close();
    else palette.open();
    return;
  }
  if (!palette.isOpen()) return;
  if (event.key === 'Escape') palette.close();
  if (event.key === 'ArrowDown') {
    event.preventDefault();
    palette.move(1);
  }
  if (event.key === 'ArrowUp') {
    event.preventDefault();
    palette.move(-1);
  }
  if (event.key === 'Enter') {
    event.preventDefault();
    palette.pick(palette.index);
  }
});

/* --------------------------------------------------- transcript editing */
document.addEventListener('click', async (event) => {
  const editButton = event.target.closest('[data-seg-edit]');
  if (editButton) {
    const row = editButton.closest('.segment');
    const speaker = row.querySelector('.speaker').textContent.trim();
    const text = row.querySelector('p').textContent.trim();
    openModal(
      'Edit transcript line',
      `<div class="field"><label>Speaker</label><input id="seg-speaker" value="${esc(speaker)}" /></div>
       <div class="field"><label>Text</label><textarea id="seg-text">${esc(text)}</textarea></div>
       <button class="btn primary" id="seg-save">Save line</button>`,
    );
    el('#seg-save').addEventListener('click', async () => {
      try {
        await api(`/api/v1/segments/${editButton.dataset.segEdit}`, {
          method: 'PATCH',
          body: {
            speaker: el('#seg-speaker').value.trim() || speaker,
            text: el('#seg-text').value.trim(),
          },
        });
        closeModal();
        toast('Line updated');
        render();
      } catch (error) {
        toast(error.message, true);
      }
    });
    return;
  }
  const renameButton = event.target.closest('[data-rename-speaker]');
  if (renameButton && state.meetingId) {
    const from = renameButton.dataset.renameSpeaker;
    const to = prompt(`Rename "${from}" on every line of this meeting to:`, from);
    if (!to || to.trim() === from) return;
    try {
      const result = await postJson(`/api/v1/meetings/${state.meetingId}/speakers/rename`, { from, to: to.trim() });
      toast(`Renamed ${result.renamed} line(s)`);
      render();
    } catch (error) {
      toast(error.message, true);
    }
    return;
  }
  const deleteButton = event.target.closest('[data-seg-delete]');
  if (deleteButton) {
    if (!confirm('Delete this transcript line?')) return;
    try {
      await api(`/api/v1/segments/${deleteButton.dataset.segDelete}`, { method: 'DELETE' });
      render();
    } catch (error) {
      toast(error.message, true);
    }
  }
});
document.addEventListener('click', (event) => {
  const link = event.target.closest('a[data-goto]');
  if (link) {
    event.preventDefault();
    setView(link.dataset.goto);
  }
});
el('#refresh').addEventListener('click', async () => {
  await refreshEnginePill();
  render();
  toast('Refreshed');
});
el('#modal-close').addEventListener('click', closeModal);
el('#modal').addEventListener('click', (event) => {
  if (event.target === el('#modal')) closeModal();
});

refreshEnginePill();
startEvents();
render();
maybeRunSetup();
setInterval(refreshEnginePill, 45000);
