'use strict';
// Messages: links in texts (clickable, with previews), the actions on a text, search across
// conversations and drawing long conversations quickly. Loaded before app.js; uses its helpers
// (h, api, state, icon, toast, copy, swap...) only inside functions, which run after app.js has.
// Text from the phone is only ever put on screen as text nodes; links become <a> elements whose
// address we built and checked ourselves.

// ---------- finding links ----------
// Bare domains ("example.com/path") only count with a well-known ending, so "e.g.", "Node.js" or
// "file.txt" stay text.
const LINK_TLDS = ['com', 'org', 'net', 'edu', 'gov', 'mil', 'int', 'io', 'co', 'me', 'app', 'dev', 'ai', 'ly',
  'gl', 'gg', 'tv', 'fm', 'info', 'biz', 'xyz', 'online', 'site', 'store', 'shop', 'news', 'blog', 'page', 'link',
  'live', 'cloud', 'tech', 'art', 'studio', 'social', 'email', 'uk', 'us', 'ca', 'de', 'fr', 'au', 'nz', 'ie',
  'nl', 'be', 'es', 'pt', 'it', 'ch', 'at', 'se', 'dk', 'fi', 'pl', 'cz', 'jp', 'kr', 'cn', 'in', 'br', 'mx',
  'ar', 'ru', 'ua', 'za', 'sg', 'hk', 'tw', 'eu'];
const LINK_LABEL = '[\\p{L}\\p{N}](?:[\\p{L}\\p{N}-]{0,61}[\\p{L}\\p{N}])?';
const LINK_PATH = '(?:[/?#][^\\s<>"]*)?';
const LINK_RE = new RegExp(
  '(https?:\\/\\/[^\\s<>"]+)'
  + `|([\\p{L}\\p{N}._%+-]{1,64}@(?:${LINK_LABEL}\\.)+\\p{L}{2,63})(?![\\p{L}\\p{N}-])`
  + `|(www\\.(?:${LINK_LABEL}\\.)+\\p{L}{2,63}(?::\\d{2,5})?${LINK_PATH})`
  + `|((?:${LINK_LABEL}\\.)+(?:${LINK_TLDS.join('|')})(?::\\d{2,5})?(?![\\p{L}\\p{N}@-])${LINK_PATH})`
  + '|(\\+?\\(?\\d[\\d \\u00a0().-]{5,20}\\d)',
  'giu');
const MAX_LINK = 2048;

/** Drops punctuation that ends the sentence rather than the link, keeping balanced brackets. */
function trimLink(s) {
  const count = (c) => s.split(c).length - 1;
  for (;;) {
    const c = s.at(-1);
    if (c && '.,;:!?\'"’”…。，、！？：；*'.includes(c)) { s = s.slice(0, -1); continue; }
    const open = { ')': '(', ']': '[', '}': '{' }[c];
    if (open && count(c) > count(open)) { s = s.slice(0, -1); continue; }
    return s;
  }
}

/** Whether a run of digits and separators reads as a phone number, not a code, date or amount. */
function phoneOk(raw, before, after) {
  const d = raw.replace(/\D/g, '');
  if (d.length < 7 || d.length > 15) return false;
  if (/[$€£¥#\d]$/u.test(before) || /^[\p{L}\p{N}%]/u.test(after)) return false;
  if ((raw.match(/\(/g) || []).length !== (raw.match(/\)/g) || []).length) return false;
  // A plain run of digits is a code, an amount or an order number unless it is a full number.
  if (!/[ \u00a0().-]/.test(raw)) return raw.startsWith('+') ? d.length >= 8 : d.length >= 10;
  if (/\d[ \u00a0.-]{2,}\d/.test(raw)) return false;
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(raw)) return false; // an IPv4 address
  const groups = raw.replace(/^\+/, '').split(/[ \u00a0().-]+/).filter(Boolean);
  // "1 000 000": thousands, not a number to call.
  if (!raw.startsWith('+') && groups.length > 1 && groups[0].length <= 3 && groups.slice(1).every((g) => g.length === 3) && d.length < 10) return false;
  // Two short groups ("4829 1366") are usually a code; local numbers that short are rare in texts.
  if (groups.length === 2 && d.length < 10 && !raw.startsWith('+')) return false;
  const short = groups.slice(1).some((g) => g.length < 3);
  if ((short || raw.includes('.')) && d.length < 10) return false;
  return true;
}

/**
 * Splits a text into plain parts and links: [{kind: 'text', text}] and [{kind: 'url' | 'email' | 'phone',
 * text, href}]. Web links get an https:// address when written without one; only http(s), mailto
 * and tel addresses come out, so a text can't make a javascript: or file: link.
 */
function linkify(text) {
  const out = [];
  if (!text) return out;
  let last = 0;
  const push = (kind, from, to, href) => {
    if (from > last) out.push({ kind: 'text', text: text.slice(last, from) });
    out.push({ kind, text: text.slice(from, to), href });
    last = to;
  };
  for (const m of text.matchAll(LINK_RE)) {
    const at = m.index;
    const before = text.slice(Math.max(0, at - 2), at);
    // Part of a longer word, address or path that didn't match as a whole.
    if (/[\p{L}\p{N}_@/\\.+-]$/u.test(before)) continue;
    if (m[1] || m[3] || m[4]) {
      const raw = trimLink(m[0]);
      if (raw.length > MAX_LINK) continue;
      const href = m[1] ? raw : `https://${raw}`;
      let url;
      try { url = new URL(href); } catch { continue; }
      if ((url.protocol !== 'http:' && url.protocol !== 'https:') || !url.hostname) continue;
      push('url', at, at + raw.length, url.href);
    } else if (m[2]) {
      push('email', at, at + m[0].length, `mailto:${m[0]}`);
    } else {
      const raw = trimLink(m[0]);
      if (!phoneOk(raw, before, text.slice(at + raw.length, at + raw.length + 1))) continue;
      push('phone', at, at + raw.length, `tel:${raw.startsWith('+') ? '+' : ''}${raw.replace(/\D/g, '')}`);
    }
  }
  if (last < text.length) out.push({ kind: 'text', text: text.slice(last) });
  return out;
}

/** `linkify`, skipped for the many texts with nothing that could be a link. */
const textParts = (text) => (text && /[.@\d]/.test(text) ? linkify(text) : [{ kind: 'text', text: text || '' }]);

/** The nodes of a bubble's text: plain text, and links that open through Tether. */
function linkedText(parts) {
  return parts.map((p) => (p.kind === 'text' ? p.text
    : h('a', { class: 'msg-link', href: p.href, 'data-kind': p.kind, tabindex: '-1', title: p.kind === 'phone' ? 'Call, text or copy' : p.href }, p.text)));
}

const linkHost = (href) => { try { return new URL(href).hostname.replace(/^www\./, ''); } catch { return ''; } };
const telNumber = (href) => href.replace(/^tel:/, '');

async function openLink(href) {
  try { await api('open_url', { url: href }); } catch (e) { toast(e.message || String(e), 'error'); }
}


// ---------- menus ----------
const menu = { el: null, opener: null };

/** A small menu at `anchor` (an element, or {x, y} for a right click). Items: {label, icon, run}. */
function popMenu(anchor, items, label) {
  closeMenu(false);
  const list = items.filter(Boolean);
  if (!list.length) return;
  menu.opener = anchor instanceof Element ? anchor : document.activeElement;
  const el = h('div', { class: 'msg-menu', role: 'menu', 'aria-label': label },
    list.map((it) => h('button', { role: 'menuitem', tabindex: '-1', onclick: () => { closeMenu(true); it.run(); } }, it.icon ? icon(it.icon, 'sm') : null, h('span', { dir: 'auto', text: it.label }))));
  el.addEventListener('keydown', (e) => {
    const buttons = [...el.querySelectorAll('[role="menuitem"]')];
    const i = buttons.indexOf(document.activeElement);
    const next = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: buttons.length - 1 }[e.key];
    if (next !== undefined) { e.preventDefault(); buttons[(next + buttons.length) % buttons.length].focus(); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closeMenu(true); }
    else if (e.key === 'Tab') closeMenu(false);
  });
  document.body.append(el);
  const r = anchor instanceof Element ? anchor.getBoundingClientRect() : { left: anchor.x, right: anchor.x, top: anchor.y, bottom: anchor.y };
  const w = el.offsetWidth, ht = el.offsetHeight;
  el.style.left = `${Math.max(8, Math.min(r.left, innerWidth - w - 8))}px`;
  el.style.top = `${r.bottom + 4 + ht > innerHeight - 8 ? Math.max(8, r.top - ht - 4) : r.bottom + 4}px`;
  menu.el = el;
  el.querySelector('[role="menuitem"]').focus();
}

function closeMenu(refocus) {
  if (!menu.el) return;
  menu.el.remove();
  menu.el = null;
  // The opener may have been redrawn while the menu was open (the sidebar is, on every update).
  const key = menu.opener?.dataset?.key;
  const opener = menu.opener?.isConnected ? menu.opener : key ? document.querySelector(`[data-key="${CSS.escape(key)}"]`) : null;
  if (refocus && opener) opener.focus();
  menu.opener = null;
}

function phoneMenu(anchor, number, shown) {
  const name = nameFor(number);
  popMenu(anchor, [
    { label: 'Send a text', icon: 'message', run: () => openNew({ number, name }) },
    { label: 'Call', icon: 'call', run: () => dialNumber(number, name) },
    { label: 'Copy number', icon: 'copy', run: () => copy(shown || number, 'Number copied') },
  ], `Number ${shown || number}`);
}

/** Everything one can do with a text: open its links, copy it, its link or its code. */
function messageMenu(bubble, at) {
  const row = bubble.closest('.bubble-row');
  const text = bubble.textContent;
  const links = [...bubble.querySelectorAll('a.msg-link')].slice(0, 3);
  const code = row.classList.contains('in') ? findCode(text) : null;
  const items = [];
  for (const a of links) {
    const href = a.getAttribute('href');
    if (a.dataset.kind === 'phone') {
      const n = telNumber(href);
      items.push({ label: `Text ${a.textContent}`, icon: 'message', run: () => openNew({ number: n, name: nameFor(n) }) },
        { label: `Call ${a.textContent}`, icon: 'call', run: () => dialNumber(n, nameFor(n)) });
    } else {
      items.push({ label: a.dataset.kind === 'email' ? `Write to ${a.textContent}` : `Open ${linkHost(href)}`, icon: 'link', run: () => openLink(href) });
    }
  }
  if (code) items.push({ label: `Copy code ${code}`, icon: 'key', run: () => copy(code, 'Code copied') });
  items.push({ label: 'Copy text', icon: 'copy', run: () => copy(text, 'Text copied') });
  if (links.length === 1 && links[0].dataset.kind === 'url') items.push({ label: 'Copy link', icon: 'link', run: () => copy(links[0].getAttribute('href'), 'Link copied') });
  popMenu(at || bubble, items, 'Message actions');
}

// The conversation is one stop for Tab: arrows move between texts, Enter or the menu key opens
// a text's actions, Ctrl+C copies the text when nothing is selected.
function threadKeys(e) {
  const b = e.target.closest?.('.bubble');
  if (!b) return;
  const all = () => [...e.currentTarget.querySelectorAll('.bubble')];
  const move = (to) => {
    if (!to) return;
    e.preventDefault();
    b.tabIndex = -1;
    setTabStop(to);
    to.focus();
    to.scrollIntoView({ block: 'nearest' });
  };
  if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
    const list = all();
    move(list[list.indexOf(b) + (e.key === 'ArrowUp' ? -1 : 1)]);
  } else if (e.key === 'Home' || e.key === 'End') {
    const list = all();
    move(e.key === 'Home' ? list[0] : list.at(-1));
  } else if (e.key === 'Enter' || e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
    e.preventDefault();
    messageMenu(b);
  } else if ((e.ctrlKey || e.metaKey) && e.key === 'c' && !String(getSelection())) {
    e.preventDefault();
    copy(b.textContent, 'Text copied');
  }
}

/** The one text in the conversation that Tab reaches. */
function setTabStop(bubble) {
  if (thread.stop && thread.stop !== bubble) thread.stop.tabIndex = -1;
  thread.stop = bubble;
  if (bubble) bubble.tabIndex = 0;
}

function threadContextMenu(e) {
  const b = e.target.closest?.('.bubble-row')?.querySelector('.bubble');
  // Selected text keeps the usual menu (Copy).
  if (!b || String(getSelection())) return;
  e.preventDefault();
  const a = e.target.closest('a.msg-link');
  if (a?.dataset.kind === 'phone') return phoneMenu({ x: e.clientX, y: e.clientY }, telNumber(a.getAttribute('href')), a.textContent);
  messageMenu(b, { x: e.clientX, y: e.clientY });
}

// ---------- link previews ----------
// Every link gets a preview, like Google Messages, unless "Show link previews" is off (owner's
// decision, 2026-12-12; docs/decisions.md). Fetching one tells the site the link was opened, from
// this computer's address; the service keeps the fetch itself safe (linkpreview.rs).
const previews = new Map(); // address -> { state: 'loading' | 'ready' | 'none', data, wait }
const linkPrefs = { on: null, asked: false, version: 0 };

/** Whether previews show: true, false, or null while the setting isn't known yet. */
function previewsOn() {
  if (typeof settings.data?.link_previews === 'boolean') return settings.data.link_previews;
  if (!linkPrefs.asked && state.daemon) {
    linkPrefs.asked = true;
    api('settings_get').then((s) => { linkPrefs.on = s.link_previews !== false; refreshPreviews(); })
      .catch(() => { linkPrefs.asked = false; });
  }
  return linkPrefs.on;
}

/** Redraws the open conversation's texts after the preview setting changed. */
function refreshPreviews() {
  linkPrefs.version++;
  invalidate('thread');
}

async function setPreviews(on) {
  // In force at once, before the save comes back; a failed save reloads the real value.
  linkPrefs.on = on;
  if (settings.data) settings.data.link_previews = on;
  refreshPreviews();
  if (await saveSettings({ link_previews: on })) refreshPreviews();
}

function messagesSettings(s) {
  return group('Messages', '',
    h('label', { class: 'setting check' },
      h('span', {}, h('b', { text: 'Show link previews' }),
        h('small', { text: 'To show one, this computer opens the link, so the website can tell it was opened.' })),
      h('input', { type: 'checkbox', role: 'switch', class: 'switch', 'data-key': 'set-link_previews', checked: s.link_previews !== false,
        onchange: (e) => setPreviews(e.target.checked) })),
    h('label', { class: 'setting check' },
      h('span', {}, h('b', { text: 'Filter spam' }),
        h('small', { text: 'Texts from strangers that look like spam go to a Spam list. It is sorted on this computer, and nothing is deleted from your phone.' })),
      h('input', { type: 'checkbox', role: 'switch', class: 'switch', 'data-key': 'set-filter_spam', checked: s.filter_spam !== false,
        onchange: (e) => setSpamFilter(e.target.checked) })),
    h('label', { class: 'setting check' },
      h('span', {}, h('b', { text: 'Chats from other apps' }),
        h('small', { text: 'Shows WhatsApp, Signal and Telegram messages that arrive as notifications on your phone. Tether keeps them on this computer for 30 days, disappearing messages too. Turning this off deletes them here.' })),
      h('input', { type: 'checkbox', role: 'switch', class: 'switch', 'data-key': 'set-chats', checked: s.chats !== false,
        onchange: (e) => setChats(e.target.checked) })));
}

/** The first web link of a text gets a place for its preview under the bubble. */
function previewSlot(m, out, parts) {
  const link = parts.find((p) => p.kind === 'url');
  // Opening a spammer's link, even for a preview, tells them someone is reading. Links in chats stay
  // between the people in them.
  if (!link || state.spam.has(m.thread_id) || state.chats.has(m.thread_id)) return null;
  const slot = h('div', { class: 'link-preview', 'data-url': link.href });
  const known = previews.get(link.href);
  // Already fetched: drawn at once, so opening a conversation again doesn't shift it.
  if (known?.state === 'ready' && previewsOn()) showCard(slot, known.data, false);
  return slot;
}

let slotObserver = null;
let observedBox = null;

/** Fills preview places as they come into view (with a margin), never for texts far off screen. */
function observeSlots(box) {
  if (observedBox !== box) {
    slotObserver?.disconnect();
    observedBox = box;
    slotObserver = new IntersectionObserver((entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        slotObserver.unobserve(e.target);
        fillSlot(e.target);
      }
    }, { root: box, rootMargin: '400px 0px' });
  }
  // Waiting ones too: a rebuilt pane moves kept rows into a new box with a new observer
  // (observing one twice is harmless).
  for (const slot of box.querySelectorAll('.link-preview:not([data-state]), .link-preview[data-state="waiting"]')) {
    slot.dataset.state = 'waiting';
    slotObserver.observe(slot);
  }
}

function fillSlot(slot) {
  const on = previewsOn();
  if (on === null) { delete slot.dataset.state; setTimeout(() => slot.isConnected && observeSlots(observedBox), 300); return; }
  if (!on) { slot.dataset.state = 'off'; return; }
  const known = previews.get(slot.dataset.url);
  if (known?.state === 'none') { slot.dataset.state = 'none'; return; }
  return known?.state === 'ready' ? showCard(slot, known.data, true) : loadPreview(slot);
}

function fetchPreview(url) {
  let p = previews.get(url);
  if (!p) {
    p = { state: 'loading', data: null };
    p.wait = api('link_preview', { url })
      .then((data) => Object.assign(p, data ? { state: 'ready', data } : { state: 'none' }))
      .catch(() => Object.assign(p, { state: 'none' }));
    previews.set(url, p);
  }
  return p.wait || Promise.resolve(p);
}

async function loadPreview(slot) {
  slot.dataset.state = 'loading';
  const p = await fetchPreview(slot.dataset.url);
  if (!slot.isConnected) return;
  if (p.state === 'ready') showCard(slot, p.data, true);
  else { slot.dataset.state = 'none'; changeHeight(slot, () => slot.replaceChildren()); }
}

function showCard(slot, p, live) {
  slot.dataset.state = 'ready';
  const big = p.image && p.width >= 280 && p.width / p.height >= 1.3;
  const host = linkHost(slot.dataset.url);
  // A small card: picture, title and site. The description goes into the tooltip.
  const card = h('a', { class: `link-card ${big ? 'big' : ''}`, href: slot.dataset.url, 'data-kind': 'url', tabindex: '-1', title: p.description ? `${p.description}\n${slot.dataset.url}` : slot.dataset.url },
    p.image ? h('img', { src: T.core.convertFileSrc(p.image), alt: '', width: p.width, height: p.height, decoding: 'async' }) : null,
    h('span', { class: 'lc-text' },
      p.title ? h('span', { class: 'lc-title', dir: 'auto', text: p.title }) : null,
      h('span', { class: 'lc-host', text: host })));
  if (live) changeHeight(slot, () => slot.replaceChildren(card));
  else slot.replaceChildren(card);
}

/**
 * Changes something inside the conversation without moving what is being read: at the bottom it
 * stays at the bottom; a change above the screen moves the view by the same height.
 */
function changeHeight(el, change) {
  const box = el.closest('.messages');
  if (!box) return change();
  const atBottom = thread.atBottom;
  const before = el.offsetHeight;
  const above = el.getBoundingClientRect().bottom <= box.getBoundingClientRect().top;
  change();
  if (atBottom) box.scrollTop = box.scrollHeight;
  else if (above) box.scrollTop += el.offsetHeight - before;
}

// ---------- drawing a conversation ----------
// Only the newest THREAD_FIRST texts are drawn at first (a screenful several times over);
// scrolling up draws THREAD_STEP more each time, then asks the phone for older ones. Rows are
// kept and reused while they look the same, so a new text adds one row instead of rebuilding
// hundreds.
const THREAD_FIRST = 60;
const THREAD_STEP = 120;
const thread = { id: null, limit: THREAD_FIRST, rows: new Map(), days: new Map(), asked: new Map(), older: null, jump: null, stop: null, box: null, atBottom: true };

function drawThread(box, id, msgs, rebuild) {
  if (rebuild) closeMenu(false);
  // Whether the view is at the bottom comes from the last scroll, not from measuring now: the
  // list was just redrawn, and measuring here would lay the whole window out an extra time.
  const atBottom = rebuild || thread.box !== box || thread.atBottom;
  const anchor = atBottom ? null : firstVisible(box);
  swap(box, () => messageNodes(id, msgs));
  if (anchor?.el.isConnected) box.scrollTop += anchor.el.offsetTop - anchor.top;
  else if (atBottom) box.scrollTop = box.scrollHeight;
  if (atBottom) Object.assign(thread, { box, atBottom: true });
  observeSlots(box);
  if (thread.jump) jumpTo(box);
}

/** The first row on screen and where it is, found by halving (rows are in order). */
function firstVisible(box) {
  const kids = box.children;
  let lo = 0, hi = kids.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (kids[mid].offsetTop + kids[mid].offsetHeight <= box.scrollTop) lo = mid + 1; else hi = mid;
  }
  return kids[lo] ? { el: kids[lo], top: kids[lo].offsetTop } : null;
}

function messageNodes(id, msgs) {
  if (thread.id !== id) Object.assign(thread, { id, limit: THREAD_FIRST, rows: new Map(), days: new Map(), older: null, stop: null });
  const chat = state.chats.get(id);
  const group = chat ? chat.group : (msgs[0]?.addresses || []).length > 1;
  const all = [...msgs, ...state.pending.filter((p) => p.thread === id && p.device === state.deviceId).map((p) => ({ ...p, type: 2, _pending: true }))];
  if (thread.jump) {
    const i = all.findIndex((m) => m._id === thread.jump);
    if (i >= 0) thread.limit = Math.max(thread.limit, all.length - i + 10);
  }
  if (thread.older && msgs[0] && msgs[0].date < thread.asked.get(id)) thread.older = null;
  const start = Math.max(0, all.length - thread.limit);
  const nodes = [];
  if ((state.loadingThread === id && msgs.length < 3) || thread.older === id) nodes.push(loadingNote());
  if (chat && start === 0) nodes.push(h('div', { class: 'day', text: `Messages from before Tether saw this chat are in ${chat.app}.` }));
  const senderOf = (m) => (m.type === 2 ? '' : m.sender || m.addresses?.[0]?.address || '');
  const rows = new Map();
  const days = new Map();
  let stop = null;
  for (let i = start; i < all.length; i++) {
    const m = all[i];
    const prev = all[i - 1];
    const next = all[i + 1];
    const day = new Date(m.date).toDateString();
    if (i === start || !prev || day !== new Date(prev.date).toDateString()) {
      const label = dayLabel(m.date);
      const el = thread.days.get(day + label) || h('div', { class: 'day', text: label });
      days.set(day + label, el);
      nodes.push(el);
    }
    const out = m.type === 2;
    const sender = senderOf(m);
    const first = !prev || prev.type !== m.type || m.date - prev.date > 10 * 60e3 || (group && senderOf(prev) !== sender);
    const last = !next || next.type !== m.type || next.date - m.date > 10 * 60e3 || (group && senderOf(next) !== sender);
    const name = group && !out ? m.sender || nameFor(sender) : '';
    const key = m._pending ? m.key : `m${m._id}`;
    const src = m._pending ? m.state : m;
    const sig = `${first}|${last}|${name}|${linkPrefs.version}`;
    const old = thread.rows.get(key);
    const row = old && old.src === src && old.sig === sig ? old : { src, sig, el: bubbleRow(m, { out, first, last, group, name }) };
    rows.set(key, row);
    nodes.push(row.el);
    stop = row.el.querySelector('.bubble') || stop;
  }
  thread.rows = rows;
  thread.days = days;
  // One text in the conversation is reachable with Tab: the one last focused, else the newest.
  if (!thread.stop || ![...rows.values()].some((r) => r.el.contains(thread.stop))) setTabStop(stop);
  nodes.push(...scheduledNodes(id, msgs));
  return nodes;
}

function loadingNote() {
  return thread.loadingEl || (thread.loadingEl = h('div', { class: 'day', role: 'status' }, 'Loading earlier messages'));
}

function bubbleRow(m, { out, first, last, group, name }) {
  const row = h('div', { class: `bubble-row ${out ? 'out' : 'in'} ${first ? 'first' : ''} ${last ? 'last' : ''} ${m._pending ? m.state : ''} ${group && !out ? 'grouped' : ''}`, 'data-id': m._pending ? null : m._id });
  if (group && !out && first) row.append(h('div', { class: 'sender', dir: 'auto', text: name }));
  if (group && !out && last) row.append(h('div', { class: 'sender-avatar', 'aria-hidden': 'true' }, avatar(name, false, 'xs')));
  const parts = textParts(m.body);
  if (m.body || !(m.attachments?.length || m.files?.length)) row.append(h('div', { class: 'bubble', dir: 'auto', tabindex: '-1' }, linkedText(parts)));
  if (m.attachments?.length) row.append(h('div', { class: 'attachments' }, m.attachments.map(attachmentThumb)));
  if (m.files?.length) row.append(h('div', { class: 'attachments' }, m.files.map(sendingThumb)));
  const slot = previewSlot(m, out, parts);
  if (slot) row.append(slot);
  const code = !out && findCode(m.body);
  if (code) row.append(h('div', { class: 'chips' }, h('button', { class: 'chip code', onclick: () => copy(code, 'Code copied') }, icon('key', 'sm'), `Copy ${code}`)));
  if (m._pending) {
    row.append(h('div', { class: 'stamp' }, m.state === 'failed'
      ? ['Not sent. ', h('button', { class: 'link-retry', onclick: () => retry(m) }, 'Try again')]
      : m.state === 'unconfirmed'
        ? ['Your phone hasn\'t confirmed this yet. ', h('button', { class: 'link-retry', onclick: () => retry(m) }, 'Send again')]
        : 'Sending'));
  } else if (last) {
    row.append(h('div', { class: 'stamp', text: new Date(m.date).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) }));
  }
  return row;
}

/** Scrolling near the top draws older texts, then asks the phone for the ones before them. */
function threadScroll(e) {
  closeMenu(false);
  const box = e.currentTarget;
  thread.box = box;
  thread.atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  const id = state.selected;
  if (box.scrollTop > 300 || typeof id !== 'number' || thread.id !== id) return;
  const t = state.threads.get(id);
  const total = (t ? t.size : 0) + state.pending.filter((p) => p.thread === id).length;
  if (total > thread.limit) {
    thread.limit += THREAD_STEP;
    renderThreadPane(false);
    return;
  }
  const oldest = t ? Math.min(...[...t.values()].map((m) => m.date)) : 0;
  if (!oldest || thread.asked.get(id) === oldest || thread.older || !device()?.connected) return;
  thread.asked.set(id, oldest);
  thread.older = id;
  thread.limit = total + 100;
  api('request_thread', { device: state.deviceId, thread_id: id, before: oldest, count: 100 }).catch(() => { thread.older = null; });
  // The phone sends nothing when there is nothing older.
  setTimeout(() => { if (thread.older === id) { thread.older = null; renderThreadPane(false); } }, 8000);
  renderThreadPane(false);
}

/** Fills a conversation from what the service already has (its cache or earlier this session). */
function loadThreadFromService(id) {
  const dev = state.deviceId;
  api('thread', { device: dev, thread_id: id }).then((list) => {
    if (!list?.length || state.deviceId !== dev) return;
    mergeMessages(list);
    if (state.selected === id) invalidate('thread');
  }).catch(() => {});
}

// ---------- search across conversations ----------
const search = { q: '', results: null, timer: 0, seq: 0, rows: new Map() };

/** Texts that contain the search, under the matching conversations. `fallback` when there are none. */
function textSearch(q, fallback = null) {
  const none = fallback ? [fallback] : [];
  if (q.length < 2) { search.q = ''; return none; }
  if (search.q !== q) {
    Object.assign(search, { q, results: null, rows: new Map() });
    clearTimeout(search.timer);
    search.timer = setTimeout(runSearch, 120, q);
  }
  if (!search.results) return fallback ? [h('div', { class: 'empty', role: 'status' }, h('div', { class: 'spinner' }), h('p', { text: 'Searching texts' }))] : [];
  if (!search.results.length) return none;
  const rows = new Map();
  const nodes = search.results.map((m) => {
    const key = `${m.thread_id}:${m._id}`;
    const row = search.rows.get(key) || hitRow(m, q);
    rows.set(key, row);
    return row;
  });
  search.rows = rows;
  return [h('div', { class: 'list-section', role: 'presentation', text: search.results.length === 1 ? '1 text' : `${search.results.length} texts` }), ...nodes];
}

async function runSearch(q) {
  const seq = ++search.seq;
  let found = [];
  try { found = await api('sms_search', { device: state.deviceId, query: q, limit: 50 }); } catch { /* shown as no results */ }
  if (seq !== search.seq || search.q !== q) return;
  search.results = found;
  search.rows = new Map();
  renderList();
}

/** The search's results start over (new phone, cleared search). */
function resetSearch() { Object.assign(search, { q: '', results: null, seq: search.seq + 1, rows: new Map() }); clearTimeout(search.timer); }

function snippet(body, q) {
  const i = body.toLowerCase().indexOf(q);
  if (i < 0) return [body.slice(0, 80)];
  // A few words before the match, starting at a word, so the match shows in a narrow list.
  let from = Math.max(0, i - 18);
  const space = body.indexOf(' ', from);
  if (from > 0 && space >= 0 && space < i) from = space + 1;
  const to = Math.min(body.length, i + q.length + 60);
  return [from > 0 ? '…' : '', body.slice(from, i), h('mark', { text: body.slice(i, i + q.length) }), body.slice(i + q.length, to), to < body.length ? '…' : ''];
}

function hitRow(m, q) {
  const title = threadTitle(m.addresses);
  return h('button', { class: 'thread-item search-hit', role: 'option', 'aria-selected': 'false', 'data-key': `s${m._id}`, onclick: () => openHit(m) },
    avatar(title, m.addresses.length > 1),
    h('div', { style: 'min-width:0' }, h('div', { class: 'who', dir: 'auto', text: title }),
      h('div', { class: 'preview', dir: 'auto' }, m.type === 2 ? 'You: ' : '', snippet(m.body, q))),
    h('div', { class: 'meta' }, h('time', { text: shortTime(m.date) })));
}

function openHit(m) {
  mergeMessages([m]);
  thread.jump = m._id;
  selectThread(m.thread_id);
}

/** Brings the text a search result points at into view and marks it for a moment. */
function jumpTo(box) {
  const row = box.querySelector(`.bubble-row[data-id="${CSS.escape(String(thread.jump))}"]`);
  if (!row) return;
  thread.jump = null;
  requestAnimationFrame(() => {
    row.scrollIntoView({ block: 'center' });
    row.classList.add('found');
    setTimeout(() => row.classList.remove('found'), 2000);
    const b = row.querySelector('.bubble');
    if (b) setTabStop(b);
  });
}

// ---------- pictures ----------
/** The picture viewer's switch between fitting the window and the picture's own size. */
function zoomButton() {
  const label = (full) => [icon(full ? 'image' : 'search', 'sm'), full ? 'Fit to window' : 'Full size'];
  const btn = h('button', { class: 'btn', 'aria-pressed': 'false', onclick: () => {
    const viewer = btn.closest('.viewer');
    const full = !viewer.classList.contains('full');
    viewer.classList.toggle('full', full);
    btn.setAttribute('aria-pressed', String(full));
    btn.replaceChildren(...label(full));
  } }, ...label(false));
  return btn;
}

// ---------- chats from other apps ----------
// WhatsApp, Signal and Telegram as the phone's notifications show them (chats.rs). In the list and the
// conversation they are texts with a string for a thread id; only answering differs.
function mergeChats(list) {
  const ids = new Set(list.map((c) => c.id));
  for (const id of state.chats.keys()) if (!ids.has(id)) state.threads.delete(id);
  if (typeof state.selected === 'string' && state.chats.has(state.selected) && !ids.has(state.selected)) state.selected = null;
  state.chats = new Map(list.map(({ messages, ...c }) => [c.id, c]));
  for (const c of list) {
    const old = state.threads.get(c.id);
    // The same objects for the same messages, so an unchanged row isn't drawn again.
    state.threads.set(c.id, new Map(c.messages.map((m) => [m.id, old?.get(m.id) || {
      _id: m.id, thread_id: c.id, body: m.text, date: m.date, type: m.out ? 2 : 1, sender: m.sender || '',
      read: 0, addresses: [{ address: c.title, name: c.title }], attachments: [],
    }])));
    // Read or cleared on the phone: read here too.
    const last = c.messages[c.messages.length - 1];
    if (!c.can_reply && last) state.seen[c.id] = Math.max(state.seen[c.id] || 0, last.date);
  }
  headsCache = null;
  if (state.appFilter && !appsInList().includes(state.appFilter)) state.appFilter = '';
}

async function loadChats() {
  const id = state.deviceId;
  try {
    const list = await api('chats', { device: id });
    if (state.deviceId !== id) return;
    const before = state.selected, could = state.chats.get(before)?.can_reply;
    mergeChats(list);
    if (before !== state.selected || (state.chats.has(before) && state.chats.get(before).can_reply !== could)) renderThreadPane(true);
    markSelectedSeen();
    invalidate('list', 'rail', 'thread', 'feed');
  } catch { /* the next message asks again */ }
}

/** The apps with conversations, texts first. */
function appsInList() {
  return state.chats.size ? ['texts', ...[...new Set([...state.chats.values()].map((c) => c.app))].sort()] : [];
}
function inAppFilter(m) {
  return !state.appFilter || (state.chats.get(m.thread_id)?.app || 'texts') === state.appFilter;
}

function renderAppFilter(searching) {
  const bar = $('.app-filter');
  if (!bar) return;
  const list = appsInList();
  bar.hidden = !!searching || !list.length || state.spamOpen;
  swap(bar, () => (bar.hidden ? [] : ['', ...list].map((a) => h('button', {
    'data-key': `app-filter-${a || 'all'}`, 'aria-pressed': String(state.appFilter === a),
    onclick: () => { state.appFilter = a; listLimit = LIST_STEP; renderList(); },
  }, a === '' ? 'All' : a === 'texts' ? 'Texts' : a))));
}

function openChatApp(chat) { return openApp({ package: chat.package, name: chat.app }); }

function chatHead(chat) {
  return [
    avatar(chat.title, chat.group),
    h('div', { class: 'title' }, h('b', { dir: 'auto', text: chat.title }), h('span', { text: chat.app })),
    h('div', { class: 'actions' }, featureOn('apps') ? h('button', { class: 'btn ghost', 'data-key': 'chat-open', onclick: () => openChatApp(chat) }, icon('popout', 'sm'), `Open ${chat.app}`) : null),
  ];
}

function chatComposer(id) {
  const chat = state.chats.get(id);
  if (!chat.can_reply) {
    return h('div', { class: 'composer' }, h('p', { class: 'chat-closed', text: `The notification has left your phone, so reply in ${chat.app}. You can answer here again when a new message comes.` }));
  }
  const online = !!device()?.connected;
  const ta = h('textarea', { rows: 1, 'data-key': 'composer', placeholder: online ? `Reply on ${chat.app}` : 'Your phone is out of reach', 'aria-label': `Reply on ${chat.app}`, disabled: !online,
    oninput: () => { keepDraft(id, ta.value); ta.style.height = 'auto'; ta.style.height = Math.min(140, ta.scrollHeight) + 'px'; },
    onkeydown: (e) => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); sendChat(id, ta); } } });
  return h('div', { class: 'composer' }, h('div', { class: 'composer-box' }, ta,
    h('button', { class: 'btn primary icon-only', 'aria-label': 'Send', title: 'Send (Enter)', disabled: !online, onclick: () => sendChat(id, ta) }, icon('send'))));
}

async function sendChat(id, ta) {
  const message = ta.value.trim();
  if (!message) return;
  ta.value = ''; ta.style.height = 'auto'; keepDraft(id, '');
  try {
    await api('chat_reply', { device: state.deviceId, chat: id, message });
  } catch (e) {
    // The words come back, unless something else is being written already.
    if (!ta.value) { ta.value = message; keepDraft(id, message); }
    toast(String(e), 'error');
  }
}

async function setChats(on) {
  if (settings.data) settings.data.chats = on;
  if (await saveSettings({ chats: on })) loadChats();
}

// ---------- spam ----------
// The service sorts the conversations (spam.rs); the window shows its answer and sends the user's own
// choices. Nothing on the phone changes.
let spamTimer = 0;
function refreshSpam() {
  clearTimeout(spamTimer);
  spamTimer = setTimeout(async () => {
    const id = state.deviceId;
    if (!id) return;
    try {
      const list = await api('spam_list', { device: id });
      if (state.deviceId === id) setSpam(list);
    } catch { /* the next text asks again */ }
  }, 150);
}

function setSpam(list) {
  if (list.length === state.spam.size && list.every((t) => state.spam.has(t))) return;
  state.spam = new Set(list);
  if (!list.length) state.spamOpen = false;
  invalidate('list', 'rail', 'thread', 'feed');
}

async function markSpam(threadId, spam) {
  try {
    setSpam(await api('spam_mark', { device: state.deviceId, thread_id: threadId, spam }));
  } catch (e) { return toast(String(e), 'error'); }
  toast(spam ? 'Moved to Spam' : 'Moved to your conversations');
  if (spam && state.selected === threadId) state.selected = null;
  if (!spam) state.spamOpen = false;
  renderList(); renderRail(); renderThreadPane(true);
}

/** In a conversation's header: for strangers, and for anything already in Spam. */
function spamButton(id, addrs) {
  const spam = state.spam.has(id);
  const known = addrs.some((a) => nameFor(a.address) !== prettyNumber(a.address));
  if (!addrs.length || state.chats.has(id) || (known && !spam)) return null;
  return h('button', { class: 'btn ghost', 'data-key': 'spam-mark', onclick: () => markSpam(id, !spam),
    title: spam ? 'Show this conversation with the others again' : 'Move this conversation to Spam on this computer' }, spam ? 'Not spam' : 'Spam');
}

function openSpam(open) {
  state.spamOpen = open;
  listLimit = LIST_STEP;
  renderList();
  $('.threads').scrollTop = 0;
  $('.spam-bar button')?.focus();
}

/** Above the list: the way into the Spam folder while it has something, and back out. */
function renderSpamBar(searching) {
  const bar = $('.spam-bar');
  if (!bar) return;
  const n = state.spam.size;
  bar.hidden = !!searching || (!n && !state.spamOpen);
  swap(bar, () => (bar.hidden ? [] : state.spamOpen
    ? [h('button', { class: 'btn ghost', 'data-key': 'spam-back', onclick: () => openSpam(false) }, icon('back', 'sm'), 'All conversations'),
      h('p', { text: 'Texts from strangers that look like spam. Nothing is deleted from your phone.' })]
    : h('button', { class: 'btn ghost', 'data-key': 'spam-open', onclick: () => openSpam(true) }, `Spam (${n})`)));
}

async function setSpamFilter(on) {
  if (settings.data) settings.data.filter_spam = on;
  if (await saveSettings({ filter_spam: on })) refreshSpam();
}

// ---------- unread state ----------
// The phone doesn't say when a text is read there; asking for the conversations again brings
// each one's newest text with its read mark. Done when the window comes to the front, at most
// every few minutes.

let headsAskedAt = Date.now();
function askHeadsAgain() {
  if (!state.daemon || !device()?.connected || Date.now() - headsAskedAt < 3 * 60e3) return;
  headsAskedAt = Date.now();
  api('request_threads', { device: state.deviceId }).catch(() => {});
}

function setupMessageEvents() {
  // Links and preview cards never navigate the window itself: a click goes to the browser (or
  // the phone-number menu). Middle clicks and drags of a link go nowhere.
  const linkAt = (e) => e.target.closest?.('a.msg-link, a.link-card');
  document.addEventListener('click', (e) => {
    const a = linkAt(e);
    if (!a) return;
    e.preventDefault();
    if (a.dataset.kind === 'phone') phoneMenu(a, telNumber(a.getAttribute('href')), a.textContent);
    else openLink(a.getAttribute('href'));
  }, true);
  document.addEventListener('auxclick', (e) => { if (linkAt(e)) e.preventDefault(); }, true);
  document.addEventListener('dragstart', (e) => { if (linkAt(e)) e.preventDefault(); }, true);
  document.addEventListener('mousedown', (e) => { if (menu.el && !menu.el.contains(e.target)) closeMenu(false); }, true);
  window.addEventListener('blur', () => closeMenu(false));
  window.addEventListener('focus', askHeadsAgain);
}

if (typeof document !== 'undefined') setupMessageEvents();
if (typeof module === 'object' && module.exports) module.exports = { linkify, trimLink, phoneOk };
