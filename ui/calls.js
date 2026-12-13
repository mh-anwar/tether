// The Calls page: recent calls as Tether saw them, and a dialer that finds contacts by name or number.
// The history comes from the service (tether-core telephony.rs, cached with the phone's texts); calls
// themselves go through Bluetooth (app.js `dialNumber`, crates/tether/src/calls.rs).
// Loaded after app.js and uses its helpers (h, swap, icon, avatar, state, api, dialNumber...).

const callPage = { query: '', pick: null, filter: 'all', seen: loadPref('tether.callsSeen', 0) };

const CALL_KIND = {
  incoming: ['call-in', 'Incoming'],
  outgoing: ['call-out', 'Outgoing'],
  missed: ['call-missed', 'Missed'],
  declined: ['call-declined', 'Declined'],
};

/** Missed calls since the Calls page was last open, for the count beside it in the sidebar. */
function missedCalls() {
  return (state.callLog || []).filter((c) => c.kind === 'missed' && c.at > callPage.seen).length;
}

function talkTime(s) {
  if (!s) return '';
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** The contact's name when the number is in the phone's contacts, else what the phone said, else the number. */
function callerName(c) {
  if (!c.number) return c.name || 'Unknown number';
  const known = nameFor(c.number);
  return known !== prettyNumber(c.number) ? known : c.name || prettyNumber(c.number);
}

function callRow(c) {
  const title = callerName(c);
  const [glyph, word] = CALL_KIND[c.kind] || CALL_KIND.incoming;
  const named = title !== prettyNumber(c.number || '') ? title : '';
  return h('li', { class: `call-row ${c.kind}` },
    avatar(title, false, '', c.number),
    h('div', { class: 'grow' },
      h('b', { dir: 'auto', text: title }),
      h('span', { class: 'kind' }, icon(glyph, 'sm'), h('span', { text: [word, talkTime(c.duration)].filter(Boolean).join(' · ') }))),
    h('time', { datetime: new Date(c.at).toISOString(), text: new Date(c.at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) }),
    h('div', { class: 'row-acts' },
      c.number ? h('button', { class: 'btn ghost icon-only', title: `Call ${title}`, 'aria-label': `Call ${title}`, onclick: () => dialNumber(c.number, named) }, icon('call')) : null,
      c.number ? h('button', { class: 'btn ghost icon-only', title: `Text ${title}`, 'aria-label': `Text ${title}`, onclick: () => openNew({ number: digits(c.number), name: named }) }, icon('message')) : null));
}

function callHistory() {
  const d = device();
  const log = state.callLog || [];
  const shown = callPage.filter === 'missed' ? log.filter((c) => c.kind === 'missed' || c.kind === 'declined') : log;
  const tab = (key, label) => h('button', { role: 'tab', 'aria-selected': String(callPage.filter === key), 'data-key': `calls-${key}`,
    onclick: () => { callPage.filter = key; renderCalls(); } }, label);
  let body;
  if (!shown.length) {
    const offline = !(d && d.connected);
    body = h('div', { class: 'empty' }, icon('call'),
      h('h2', { text: callPage.filter === 'missed' && log.length ? 'No missed calls' : 'No calls yet' }),
      h('p', { text: offline ? 'Calls show up here once your phone is in reach.'
        : 'Calls your phone makes and gets while Tether is connected show up here.' }),
      readinessHint('telephony'));
  } else {
    const items = [];
    let day = null;
    for (const c of shown) {
      const label = dayLabel(c.at);
      if (label !== day) { items.push(h('li', { class: 'call-day', role: 'presentation', text: label })); day = label; }
      items.push(callRow(c));
    }
    body = h('ul', { class: 'call-list', 'aria-label': 'Recent calls' }, items);
  }
  return [
    h('header', { class: 'calls-head' },
      h('div', {}, h('h1', { text: 'Calls' }), h('p', { class: 'sub', text: d ? `Recent calls on ${d.name}` : 'Recent calls' })),
      h('div', { class: 'calls-head-acts' },
        h('div', { class: 'tabs', role: 'tablist', 'aria-label': 'Which calls' }, tab('all', 'All'), tab('missed', 'Missed')),
        h('button', { class: 'btn ghost', 'data-key': 'calls-contacts', onclick: () => showView('contacts') }, icon('user', 'sm'), 'Contacts'))),
    body];
}

/** Contacts whose name has every typed word, or whose number has the typed digits. */
function dialMatches(q) {
  q = q.trim().toLowerCase();
  if (!q) return [];
  const words = q.split(/\s+/);
  const num = digits(q);
  const byName = /\p{L}/u.test(q);
  return state.contacts.filter((c) => (byName ? words.every((w) => c.name.toLowerCase().includes(w)) : num.length >= 2 && c.number.includes(num))).slice(0, byName ? 6 : 3);
}

function dialTarget() {
  if (callPage.pick) return callPage.pick;
  const n = callPage.query.trim();
  return n && !/\p{L}/u.test(n) && digits(n) ? { number: n, name: '' } : null;
}

function placeCall() {
  const t = dialTarget();
  if (!t) return $('#dial-input')?.focus();
  dialNumber(t.number, t.name);
}

const dialShown = () => (callPage.pick ? callPage.pick.name || prettyNumber(callPage.pick.number) : callPage.query);

function setDial(query, pick = null) {
  callPage.query = query;
  callPage.pick = pick;
  swap($('.calls-page .dialer'), dialer);
  // swap() puts back what a focused field held; keys and picks change it from outside.
  const input = $('#dial-input');
  if (input && input.value !== dialShown()) input.value = dialShown();
}

function pressDial(k) {
  const base = callPage.pick ? '' : callPage.query;
  setDial((/\p{L}/u.test(base) ? '' : base) + k);
}

function dialer() {
  const q = callPage.query;
  const matches = callPage.pick ? [] : dialMatches(q);
  const byName = /\p{L}/u.test(q) && !callPage.pick;
  const target = dialTarget();
  const blocked = calls.status?.blocker;
  const input = h('input', { id: 'dial-input', 'data-key': 'dial-input', type: 'search', placeholder: 'Name or number', 'aria-label': 'Name or number',
    autocomplete: 'off', value: dialShown(),
    oninput: (e) => setDial(e.target.value),
    onkeydown: (e) => {
      if (e.key === 'Enter') { e.preventDefault(); if (byName && matches.length === 1) setDial('', matches[0]); else placeCall(); }
      else if (e.key === 'ArrowDown') { e.preventDefault(); $('.dial-matches button')?.focus(); }
      else if (e.key === 'Escape' && (q || callPage.pick)) { e.preventDefault(); e.stopPropagation(); setDial(''); }
    } });
  const display = callPage.pick
    ? h('div', { class: 'dial-who' }, avatar(callPage.pick.name || callPage.pick.number, false, 'lg', callPage.pick.number),
      h('b', { dir: 'auto', text: callPage.pick.name || prettyNumber(callPage.pick.number) }), h('span', { text: prettyNumber(callPage.pick.number) }))
    : target ? h('div', { class: 'dial-number', 'aria-live': 'polite', text: prettyNumber(digits(target.number)) === digits(target.number) ? target.number.trim() : prettyNumber(digits(target.number)) })
      : null;
  return [
    h('label', { class: 'search' }, icon('search', 'sm'), input),
    matches.length ? h('ul', { class: 'dial-matches', 'aria-label': 'Contacts', onkeydown: (e) => {
      const items = [...document.querySelectorAll('.dial-matches button')];
      const i = items.indexOf(document.activeElement);
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); (items[i + (e.key === 'ArrowDown' ? 1 : -1)] || (e.key === 'ArrowUp' ? input : null))?.focus(); }
    } }, matches.map((c) => h('li', {}, h('button', { onclick: () => { setDial('', { name: c.name, number: c.number }); $('#dial-call')?.focus(); } },
      avatar(c.name, false, 'sm', c.number), h('span', { class: 'grow' }, h('b', { dir: 'auto', text: c.name }), h('span', { text: prettyNumber(c.number) })))))) : null,
    byName && !matches.length ? h('p', { class: 'dial-none', text: state.contacts.length ? `No contact matches "${q.trim()}".` : 'Your phone\'s contacts haven\'t arrived yet. Type a number instead.' }) : null,
    !byName ? h('div', { class: 'dial-display' }, display || h('p', { class: 'dial-hint', text: 'Type a number, or search your contacts by name.' })) : null,
    !byName ? h('div', { class: 'keypad dial-keys', role: 'group', 'aria-label': 'Keypad', onkeydown: (e) => {
      if (e.ctrlKey || e.altKey || e.metaKey) return;
      if (/^[0-9*#+]$/.test(e.key)) { e.preventDefault(); pressDial(e.key); $(`[data-key="dial-${e.key === '+' ? '0' : e.key}"]`)?.focus(); }
      else if (e.key === 'Backspace') { e.preventDefault(); setDial(callPage.query.slice(0, -1)); }
      else if (e.key === 'Enter' && e.target.closest('.dial-keys') && !e.target.matches('button')) placeCall();
    } },
    KEYPAD.map(([k, sub]) => h('button', { 'data-key': `dial-${k}`, 'aria-label': k, onclick: () => pressDial(k) },
      h('span', { class: 'digit', text: k }), h('span', { class: 'letters', 'aria-hidden': 'true', text: sub })))) : null,
    h('div', { class: 'dial-actions' },
      h('button', { id: 'dial-call', class: 'btn answer dial-call', 'data-key': 'dial-call', disabled: !target, onclick: placeCall }, icon('call', 'sm'), 'Call'),
      h('button', { class: 'btn ghost icon-only', 'data-key': 'dial-back', title: 'Delete the last digit', 'aria-label': 'Delete the last digit', disabled: !(q || callPage.pick),
        onclick: () => (callPage.pick ? setDial('') : setDial(q.slice(0, -1))) }, icon('backspace'))),
    blocked ? h('div', { class: 'dial-setup', role: 'note' },
      h('p', { text: 'Calls from this computer go through your phone over Bluetooth, the way a car or headset does. That isn\'t set up yet.' }),
      h('button', { class: 'btn small', onclick: () => callSetupDialog() }, 'Show me how')) : null];
}

function renderCalls() {
  const page = $('.calls-page');
  if (!page) return;
  // Opening the page counts as having seen the missed calls.
  const newest = (state.callLog || [])[0]?.at || 0;
  if (newest > callPage.seen) { callPage.seen = newest; savePref('tether.callsSeen', newest); renderRail(); }
  // Two regions drawn on their own: typing in the dialer leaves the list (and where it is scrolled) alone.
  if (!$('.call-history', page)) {
    page.replaceChildren(h('section', { class: 'call-history', 'aria-label': 'Recent calls' }), h('section', { class: 'dialer', 'aria-label': 'Dialer' }));
  }
  swap($('.call-history', page), callHistory);
  swap($('.dialer', page), dialer);
}

function onCallLog(list) {
  state.callLog = Array.isArray(list) ? list : [];
  if (state.view === 'calls') renderCalls(); else renderRail();
}

// ---------- the call window ----------
// A small always-on-top window (call.html) carries a call that is under way while Tether isn't the
// window in front, and on request from the call card. While it is open, the card here steps aside.
// Ringing calls don't open it: they already pop up with Answer and Decline (calls/popup.rs).
const callWin = { open: false, auto: true, seen: new Set() };

async function openCallWindow() {
  try {
    await T.core.invoke('call_window', { open: true });
    callWin.open = true;
    renderCallBanner();
  } catch (e) {
    toast(`The call window didn't open: ${e}`, 'error');
  }
}

function syncCallWindow() {
  const live = liveCalls();
  if (!live.length) { callWin.seen.clear(); return; }
  const fresh = live.filter((c) => c.state !== 'incoming' && c.state !== 'waiting' && !callWin.seen.has(c.id));
  for (const c of fresh) callWin.seen.add(c.id);
  if (fresh.length && callWin.auto && !callWin.open && !document.hasFocus()) openCallWindow();
}

function popOutButton() {
  return h('button', { class: 'btn ghost icon-only pop-out', 'data-key': 'pop-out', title: 'Show in a small window that stays on top',
    'aria-label': 'Show in a small window', onclick: openCallWindow }, icon('popout', 'sm'));
}

T.event.listen('call-window', (e) => { callWin.open = !!e.payload?.open; renderCallBanner(); }).catch(() => {});
