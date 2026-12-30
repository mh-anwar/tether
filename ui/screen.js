// The Phone screen window for Tether Screen. Shows the phone's picture from the background service's
// local feed (an image stream) and sends clicks, drags, the wheel and typing back as taps, swipes
// and text. TETHER_SCREEN ({url, token}) is set by the window before this page loads.
'use strict';

const S = window.TETHER_SCREEN || {};
const base = S.url || '';
const token = encodeURIComponent(S.token || '');
const img = document.getElementById('screen');
const stage = document.getElementById('stage');
const statusBox = document.getElementById('status');
const statusText = document.getElementById('status-text');
const statusSpinner = document.getElementById('status-spinner');
const statusAction = document.getElementById('status-action');

let last = { connected: false, sharing: 'off' };
let feed = 0;
let hasPicture = false;

function startFeed() {
  hasPicture = false;
  img.classList.add('empty');
  img.src = `${base}/frames?t=${token}&n=${++feed}`;
}

img.addEventListener('load', () => { hasPicture = true; img.classList.remove('empty'); render(); });
// The feed ends when the background service restarts; start it again once it answers.
img.addEventListener('error', () => { hasPicture = false; img.classList.add('empty'); setTimeout(startFeed, 1500); });

function send(path, body) {
  // text/plain keeps this a simple request (no CORS preflight); the service reads it as JSON.
  return fetch(`${base}${path}?t=${token}`, { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: JSON.stringify(body || {}) })
    .then((r) => r.json()).catch(() => ({ ok: false }));
}

function setStatus(text, { busy = false, action = null } = {}) {
  statusBox.hidden = false;
  statusText.textContent = text;
  statusSpinner.hidden = !busy;
  statusAction.hidden = !action;
  if (action) statusAction.textContent = action;
}

/** The button in Android's own sharing question: "Start now" up to Android 13, "Start" on 14,
 *  "Share screen" from 15 (Setup.startWord on the phone). */
const startWord = (s) => (!s.android || s.android >= 35 ? 'Share screen' : s.android === 34 ? 'Start' : 'Start now');

// Taps and typing only go to the phone while its picture is live: on an old picture they would
// land blind, and a click on the status card's button would be taken for a tap.
const live = () => last.connected && last.sharing === 'on' && hasPicture;

// The phone reports its dimensions once at connection time. Only the live picture
// reflects a later rotation. Leave a manual resize alone until the next rotation.
let landscape;
function fitWindow() {
  const { naturalWidth: w, naturalHeight: h } = img;
  if (!live() || !w || !h || !window.__TAURI__ || landscape === (w > h)) return;
  landscape = w > h;
  const bar = document.querySelector('.bar').offsetHeight;
  const scale = Math.min(820 / Math.max(w, h), screen.availWidth / w, (screen.availHeight - bar - 48) / h);
  const size = new window.__TAURI__.dpi.LogicalSize(Math.round(w * scale), Math.round(h * scale) + bar);
  window.__TAURI__.window.getCurrentWindow().setSize(size).catch((e) => console.warn('Could not resize the phone window', e));
}

function render() {
  const s = last;
  fitWindow();
  img.classList.toggle('stale', !live());
  if (!s.connected) {
    setStatus(s.error || 'Connecting to your phone', { busy: !s.error });
  } else if (s.sharing === 'asking') {
    setStatus(`On your phone, tap ${startWord(s)} to share its screen.`, { busy: true });
  } else if (s.sharing === 'denied') {
    setStatus(`Sharing was turned down on the phone. Choose Share again, then tap ${startWord(s)} on the phone.`, { action: 'Share again' });
  } else if (s.sharing === 'stopped') {
    setStatus('Your phone stopped sharing its screen, for example because it locked or Stop sharing was tapped.', { action: 'Share again' });
  } else if (s.sharing !== 'on') {
    setStatus('Asking your phone to share its screen', { busy: true });
  } else if (!hasPicture) {
    setStatus('Waiting for the first picture', { busy: true });
  } else {
    statusBox.hidden = true;
  }
}

statusAction.addEventListener('click', () => { send('/share'); last = { ...last, sharing: 'off' }; render(); });

async function poll() {
  try {
    const r = await fetch(`${base}/state?t=${token}`);
    const s = await r.json();
    // Back from "stopped" or a reconnect without a picture: the old feed may be finished.
    if (s.sharing === 'on' && last.sharing !== 'on' && !hasPicture) startFeed();
    last = s;
  } catch {
    last = { connected: false, sharing: 'off', error: "Tether's background service isn't answering." };
  }
  render();
  setTimeout(poll, 700);
}

// ---- input ----

/** The point under the mouse as 0..1 of the phone's screen, or null outside the picture. */
function toPhone(e) {
  const r = img.getBoundingClientRect();
  const nw = img.naturalWidth, nh = img.naturalHeight;
  if (!nw || !nh) return null;
  const scale = Math.min(r.width / nw, r.height / nh);
  const w = nw * scale, h = nh * scale;
  const x = (e.clientX - r.left - (r.width - w) / 2) / w;
  const y = (e.clientY - r.top - (r.height - h) / 2) / h;
  return { x, y, inside: x >= 0 && x <= 1 && y >= 0 && y <= 1 };
}

const clamp = (v) => Math.min(1, Math.max(0, v));
let down = null;

stage.addEventListener('pointerdown', (e) => {
  if (e.button !== 0 || !live() || statusBox.contains(e.target)) return;
  const p = toPhone(e);
  if (!p?.inside) return;
  down = { p, x: e.clientX, y: e.clientY, t: performance.now() };
  stage.setPointerCapture(e.pointerId);
  stage.focus();
  e.preventDefault();
});

stage.addEventListener('pointerup', (e) => {
  if (!live()) down = null;
  if (!down) return;
  const p = toPhone(e) || down.p;
  const moved = Math.hypot(e.clientX - down.x, e.clientY - down.y);
  const ms = Math.round(performance.now() - down.t);
  if (moved < 8) {
    send('/input', { type: ms > 500 ? 'longpress' : 'tap', x: clamp(down.p.x), y: clamp(down.p.y) });
  } else {
    send('/input', { type: 'swipe', x1: clamp(down.p.x), y1: clamp(down.p.y), x2: clamp(p.x), y2: clamp(p.y), ms: Math.min(3000, Math.max(60, ms)) });
  }
  down = null;
});

stage.addEventListener('pointercancel', () => { down = null; });

let wheelAt = 0;
stage.addEventListener('wheel', (e) => {
  e.preventDefault();
  const now = performance.now();
  if (!live() || now - wheelAt < 250 || !e.deltaY) return;
  wheelAt = now;
  const p = toPhone(e);
  const x = p?.inside ? clamp(p.x) : 0.5, y = p?.inside ? clamp(p.y) : 0.5;
  // Wheel down scrolls the content up, like a finger moving up the screen.
  const dy = e.deltaY > 0 ? -0.25 : 0.25;
  send('/input', { type: 'swipe', x1: x, y1: y, x2: x, y2: clamp(y + dy), ms: 200 });
}, { passive: false });

// Typed characters go out as text, a few at a time, so fast typing doesn't become one call per key.
let pending = '';
let flushTimer = 0;
function flushText() {
  clearTimeout(flushTimer);
  if (pending && live()) send('/input', { type: 'text', text: pending });
  pending = '';
}

stage.addEventListener('keydown', (e) => {
  // Keys on the status card's button are the button's own.
  if (e.ctrlKey || e.metaKey || e.altKey || e.target !== stage || !live()) return;
  const keys = { Enter: 'enter', Backspace: 'backspace', Escape: 'back' };
  if (keys[e.key]) {
    e.preventDefault();
    flushText();
    send('/input', { type: 'key', key: keys[e.key] });
  } else if (e.key.length === 1) {
    e.preventDefault();
    pending += e.key;
    clearTimeout(flushTimer);
    flushTimer = setTimeout(flushText, 120);
  }
});

stage.addEventListener('paste', (e) => {
  if (!live()) return;
  const text = e.clipboardData?.getData('text');
  if (text) { e.preventDefault(); flushText(); send('/input', { type: 'text', text: text.slice(0, 4096) }); }
});

document.querySelectorAll('.bar [data-key]').forEach((b) => b.addEventListener('click', () => {
  flushText();
  send('/input', { type: 'key', key: b.dataset.key });
}));

startFeed();
poll();
stage.focus();
