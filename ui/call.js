// The call window: a small always-on-top window for the call in progress, like a phone's call screen.
// The main window opens it (calls.js `syncCallWindow`); it reads the same `calls` events from the
// service and closes itself a moment after the last call ends.
'use strict';

const T = window.__TAURI__;
const api = (method, params = {}) => T.core.invoke('call', { method, params });
const root = document.getElementById('call');
const KEYS = [['1', ''], ['2', 'ABC'], ['3', 'DEF'], ['4', 'GHI'], ['5', 'JKL'], ['6', 'MNO'],
  ['7', 'PQRS'], ['8', 'TUV'], ['9', 'WXYZ'], ['*', ''], ['0', '+'], ['#', '']];
const st = { status: null, busy: '', muting: false, keypad: false, keyed: '', tones: Promise.resolve(), last: null, closing: 0, error: '' };

function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === null || v === undefined || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k === 'text') e.textContent = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? '' : v);
  }
  for (const c of children.flat()) if (c !== null && c !== undefined && c !== false) e.append(c instanceof Node ? c : String(c));
  return e;
}

// Contact pictures by number and by the last 9 digits, as the main window matches them.
const photos = new Map();
function photoFor(number) {
  const d = String(number || '').replace(/\D/g, ''), tail = d.slice(-9);
  return (d && photos.get(d)) || (tail.length >= 7 && photos.get(`~${tail}`)) || null;
}

// Same look as the main window's avatars (app.js `avatar`): the contact's picture, or initials on a
// tint of the name's colour.
function avatar(title, number) {
  let hash = 0;
  for (const ch of title) hash = (hash * 31 + ch.codePointAt(0)) >>> 0;
  const words = title.replace(/[^\p{L}\p{N} ]/gu, '').trim().split(/\s+/);
  const text = !words[0] || /^\d/.test(words[0]) ? '#' : (words[0][0] + (words[1] ? words[1][0] : '')).toUpperCase();
  const photo = photoFor(number);
  return el('div', { class: 'avatar xl', style: `--hue:${hash % 360}`, 'aria-hidden': 'true' }, text,
    photo ? el('img', { src: T.core.convertFileSrc(photo), alt: '', onerror: (e) => e.target.remove() }) : null);
}

function pretty(n) {
  const d = String(n || '').replace(/\D/g, '');
  if (d.length === 11 && d.startsWith('1')) return `(${d.slice(1, 4)}) ${d.slice(4, 7)}-${d.slice(7)}`;
  if (d.length === 10) return `(${d.slice(0, 3)}) ${d.slice(3, 6)}-${d.slice(6)}`;
  return n || '';
}
const title = (c) => c.name || (c.number ? pretty(c.number) : 'Unknown caller');
const ringing = (c) => c.state === 'incoming' || c.state === 'waiting';
const STATE = { incoming: 'Incoming call', waiting: 'Call waiting', dialing: 'Calling', alerting: 'Ringing', held: 'On hold' };

function clock(since) {
  const s = Math.max(0, Math.floor((Date.now() - since) / 1000));
  const mm = String(Math.floor(s / 60) % 60).padStart(2, '0'), ss = String(s % 60).padStart(2, '0');
  return s >= 3600 ? `${Math.floor(s / 3600)}:${mm}:${ss}` : `${mm}:${ss}`;
}

async function act(method, params, label) {
  st.busy = label; st.error = '';
  render();
  try { await api(method, params); } catch (e) { st.error = String(e); }
  // The service's next status shows the result; never leave the buttons waiting if none comes.
  setTimeout(() => { if (st.busy === label) { st.busy = ''; render(); } }, 8000);
  if (st.error) { st.busy = ''; render(); }
}

async function setMute(muted) {
  if (st.muting) return;
  st.muting = true; render();
  try { await api('call_mute', { muted }); if (st.status) st.status.muted = muted; } catch (e) { st.error = String(e); }
  st.muting = false; render();
  document.querySelector('[data-key="mute"]')?.focus();
}

function press(k) {
  st.keyed = (st.keyed + k).slice(-20);
  const shown = document.querySelector('.cw-keyed');
  if (shown) shown.textContent = st.keyed;
  st.tones = st.tones.then(() => api('call_tones', { tones: k })).catch((e) => { st.error = String(e); render(); });
}

function control(key, glyph, label, onclick, { pressed = null, disabled = false } = {}) {
  return el('button', { class: 'cw-ctl', 'data-key': key, 'aria-pressed': pressed === null ? null : String(pressed), disabled, onclick },
    el('span', { class: 'cw-ctl-icon' }, icon(glyph)), el('span', { text: label }));
}

function view() {
  const s = st.status || {};
  const list = s.calls || [];
  if (!list.length) {
    const c = st.last;
    return [el('div', { class: 'cw-who' }, c ? avatar(title(c), c.number) : null, el('h1', { text: c ? title(c) : 'Call' }), el('p', { class: 'cw-state', text: 'Call ended' }))];
  }
  const main = list.find((c) => c.state === 'active') || list.find(ringing) || list[0];
  const others = list.filter((c) => c !== main);
  st.last = main;
  const named = main.name && main.number;
  const status = main.state === 'active' && main.since
    ? el('p', { class: 'cw-state cw-timer', 'data-since': String(main.since), text: clock(main.since) })
    : el('p', { class: 'cw-state', text: STATE[main.state] || '' });
  const where = main.state === 'active' ? el('p', { class: 'cw-where' }, icon(s.audio_here ? 'speaker' : 'phone', 'sm'),
    s.audio_here ? 'Sound on this computer' : 'Sound on your phone') : null;
  const busy = st.busy ? el('div', { class: 'cw-busy', role: 'status' }, el('div', { class: 'spinner', 'aria-hidden': 'true' }), el('span', { text: st.busy })) : null;
  let controls;
  if (ringing(main)) {
    controls = el('div', { class: 'cw-answer' },
      el('button', { class: 'btn hangup cw-big', disabled: !!st.busy, onclick: () => act('call_hangup', { id: main.id }, 'Declining') }, icon('hangup', 'sm'), 'Decline'),
      el('button', { class: 'btn answer cw-big', disabled: !!st.busy, onclick: () => act('call_answer', { id: main.id }, 'Answering') }, icon('call', 'sm'), 'Answer'));
  } else {
    const live = main.state === 'active';
    controls = [
      st.keypad && live ? el('div', { class: 'cw-keypad' },
        el('div', { class: 'cw-keyed', 'aria-label': 'Keys sent', text: st.keyed }),
        el('div', { class: 'keypad', role: 'group', 'aria-label': 'Keypad' }, KEYS.map(([k, sub]) => el('button', { 'data-key': `key-${k}`, 'aria-label': k, onclick: () => press(k) },
          el('span', { class: 'digit', text: k }), el('span', { class: 'letters', 'aria-hidden': 'true', text: sub }))))) : null,
      el('div', { class: 'cw-controls' },
        s.can_mute ? control('mute', s.muted ? 'mic-off' : 'mic', s.muted ? 'Unmute' : 'Mute', () => setMute(!s.muted), { pressed: !!s.muted, disabled: st.muting || main.state === 'held' }) : null,
        control('keys', 'dialpad', 'Keypad', () => { st.keypad = !st.keypad; st.keyed = ''; render(); document.querySelector(st.keypad ? '.cw-keypad button' : '[data-key="keys"]')?.focus(); },
          { pressed: st.keypad && live, disabled: !live }),
        // Only offered while the sound is on the phone: the service can bring it here, not send it back.
        live && !s.audio_here ? control('sound', 'speaker', 'Use computer', () => act('call_audio_here', {}, 'Moving the sound here'), { disabled: !!st.busy }) : null),
      el('button', { class: 'btn hangup cw-big cw-end', disabled: !!st.busy, onclick: () => act('call_hangup', { id: main.id }, 'Hanging up') }, icon('hangup', 'sm'), 'Hang up'),
    ];
  }
  return [
    el('div', { class: 'cw-who' }, avatar(title(main), main.number),
      el('h1', { dir: 'auto', text: title(main) }),
      named ? el('p', { class: 'cw-number', text: pretty(main.number) }) : null,
      status, where, s.muted && main.state !== 'held' && !ringing(main) ? el('p', { class: 'cw-muted', text: 'Microphone off' }) : null),
    ...others.map((c) => el('div', { class: 'cw-other' },
      el('div', { class: 'grow' }, el('b', { dir: 'auto', text: title(c) }), el('span', { text: STATE[c.state] || '' })),
      ringing(c) ? el('button', { class: 'btn answer small', onclick: () => act('call_answer', { id: c.id }, 'Answering') }, 'Answer') : null,
      c.state === 'held' ? el('button', { class: 'btn small', onclick: () => act('call_swap', { id: c.id }, 'Switching') }, 'Switch') : null,
      el('button', { class: 'btn hangup small', 'aria-label': `${ringing(c) ? 'Decline' : 'Hang up on'} ${title(c)}`, onclick: () => act('call_hangup', { id: c.id }, 'Hanging up') }, ringing(c) ? 'Decline' : 'End'))),
    busy,
    st.error ? el('p', { class: 'cw-error', role: 'alert', text: st.error }) : null,
    controls,
  ];
}

function render() {
  const focused = document.activeElement?.dataset?.key;
  root.replaceChildren(...view().flat().filter(Boolean));
  if (focused) document.querySelector(`[data-key="${CSS.escape(focused)}"]`)?.focus();
  const calls = st.status?.calls || [];
  clearTimeout(st.closing);
  // Long enough to read "Call ended"; a new call arriving meanwhile keeps the window.
  if (st.status && !calls.length) st.closing = setTimeout(() => T.core.invoke('call_window', { open: false }).catch(() => window.close()), 2500);
}

function onStatus(s) {
  const prev = st.status;
  st.status = s;
  // A pressed button waits for the phone: the call changes state or ends, or the sound moves.
  if (st.busy && (!prev || JSON.stringify(prev.calls) !== JSON.stringify(s.calls) || prev.audio_here !== s.audio_here)) st.busy = '';
  if (!(s.calls || []).some((c) => c.state === 'active')) st.keypad = false;
  render();
}

setInterval(() => { for (const t of document.querySelectorAll('.cw-timer')) t.textContent = clock(Number(t.dataset.since)); }, 1000);

document.addEventListener('keydown', (e) => {
  if (e.ctrlKey || e.altKey || e.metaKey) return;
  if (st.keypad && /^[0-9*#]$/.test(e.key)) { e.preventDefault(); press(e.key); }
  else if (st.keypad && e.key === 'Escape') { st.keypad = false; render(); document.querySelector('[data-key="keys"]')?.focus(); }
});

T.event.listen('tether', (e) => { if (e.payload?.event === 'calls') onStatus(e.payload); });
api('devices').then((ds) => {
  const d = ds.find((x) => x.pair === 'paired' && x.connected) || ds.find((x) => x.pair === 'paired');
  return d ? api('contacts', { device: d.id }) : [];
}).then((list) => {
  for (const c of list) if (c.photo) { photos.set(c.number, c.photo); photos.set(`~${c.number.slice(-9)}`, c.photo); }
  if (photos.size && st.status) render();
}).catch(() => { /* initials it is */ });
api('call_status').then(onStatus).catch((e) => { st.error = String(e); st.status = { calls: [] }; render(); });
