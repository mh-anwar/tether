// ---------- two-factor codes (docs/authenticator.md) ----------
// The accounts and their secrets live on the phone, in the Tether app. This page asks the service for
// the list and the current codes and keeps them in memory only, never in localStorage. Copying goes
// through the service, which clears the clipboard after 30 s and keeps the code out of clipboard sync.

const codes = {
  status: null, // codes_status
  list: null, // accounts from the phone: [{id, issuer, name, type, digits, period, code?, left?, next?}]
  confirm: false, // the phone asks before sending codes to this window
  at: 0, // when `list` came (ms), for the countdowns
  error: null,
  loading: false,
  filter: '',
  shown: new Map(), // account id -> {code, left, period, at}: codes fetched one at a time
  busy: null, // account id being copied
  timer: 0,
  tick: 0,
  refetch: 0,
  pairSent: false,
};

const codeLabel = (a) => (!a.issuer ? a.name : !a.name ? a.issuer : `${a.issuer} (${a.name})`);
const groupCode = (c) => (c.length === 6 ? `${c.slice(0, 3)} ${c.slice(3)}` : c.length === 8 ? `${c.slice(0, 4)} ${c.slice(4)}` : c);

/** The code to show for an account now, with seconds left; null when there is none to show. */
function liveCode(a) {
  const shown = codes.shown.get(a.id);
  const now = Date.now();
  if (shown && shown.code) {
    const left = shown.left - Math.floor((now - shown.at) / 1000);
    if (shown.left === undefined || left > 0) return { code: shown.code, left: shown.left === undefined ? null : left, period: shown.period || a.period };
    codes.shown.delete(a.id);
  }
  if (!a.code) return null;
  let left = a.left - Math.floor((now - codes.at) / 1000);
  if (left > 0) return { code: a.code, left, next: a.next, period: a.period };
  // The phone sent the next code with the current one, so the page doesn't wait on it at the turn.
  left += a.period;
  if (a.next && left > 0) return { code: a.next, left, period: a.period };
  return null;
}

async function pollCodes() {
  clearTimeout(codes.timer);
  if (state.view !== 'codes') return;
  try {
    codes.status = await api('codes_status');
  } catch (e) {
    codes.status = { failed: String(e) };
  }
  if (state.view !== 'codes') return;
  if (codes.status.connected && !codes.list && !codes.loading) loadCodes();
  if (!codes.status.connected) codes.list = null;
  renderCodes();
  codes.timer = setTimeout(pollCodes, codes.status.connected ? 10000 : 2000);
  if (!codes.tick) codes.tick = setInterval(tickCodes, 1000);
}

async function loadCodes() {
  codes.loading = true;
  codes.error = null;
  renderCodes();
  try {
    const r = await api('codes_list', { current: true, from: 'window' });
    codes.list = r.accounts || [];
    codes.confirm = !!r.confirm;
    codes.at = Date.now();
  } catch (e) {
    codes.error = String(e);
  }
  codes.loading = false;
  renderCodes();
}

/** Once a second: the countdowns, and a fresh list when a code ran out. */
function tickCodes() {
  if (state.view !== 'codes') { clearInterval(codes.tick); codes.tick = 0; return; }
  let stale = false;
  for (const a of codes.list || []) {
    const live = liveCode(a);
    if (a.type === 'totp' && !codes.confirm && (!live || live.left <= 1 || !live.next)) stale = stale || !live || live.left <= 1;
    const row = document.querySelector(`[data-code-row="${CSS.escape(a.id)}"]`);
    if (row) fillCodeRow(row, a, live);
  }
  if (stale && !codes.loading && Date.now() - codes.refetch > 3000) {
    codes.refetch = Date.now();
    loadCodes();
  }
}

async function copyCode(a) {
  if (codes.busy) return;
  codes.busy = a.id;
  renderCodes();
  const wait = codes.confirm ? toast('Confirm on your phone to send the code', 'progress', 70000) : null;
  try {
    const r = await api('code_copy', { account: a.id, from: 'window' });
    wait?.remove();
    codes.shown.set(a.id, { code: r.code, left: r.left, period: r.period, at: Date.now() });
    if (r.copied === false) {
      // No clipboard: the code itself, since asking the phone again would mean a second yes.
      toast(`Code for ${a.issuer || a.name}: ${groupCode(r.code)}. It couldn't be copied: ${r.copyError}`, 'error', 30000);
    } else {
      toast(`Code for ${a.issuer || a.name} copied. It leaves the clipboard in 30 seconds.`);
      announce(`Code for ${codeLabel(a)} copied`);
    }
  } catch (e) {
    wait?.remove();
    toast(String(e), 'error');
  }
  codes.busy = null;
  renderCodes();
  if (state.view === 'codes') document.querySelector(`[data-key="code-${CSS.escape(a.id)}"]`)?.focus();
}

/** Ctrl+K entries: one per account, and the page itself. */
function codeCommands() {
  const out = [{ label: 'Show two-factor codes', icon: 'key', run: () => showView('codes') }];
  if (!codes.list && !codes.loading && codes.status?.connected) loadCodes();
  for (const a of codes.list || []) out.push({ label: `Copy code for ${a.issuer || a.name}`, sub: a.issuer ? a.name : 'Two-factor code', icon: 'key', run: () => copyCode(a) });
  return out;
}

async function codesSendLink(kind) {
  const d = device();
  if (!d?.connected) return toast('Connect your phone first.', 'error');
  try {
    if (kind === 'pair') {
      await api('screen_pair', { device: d.id });
      codes.pairSent = true;
      toast('Pairing link sent. Tap the notification on your phone.');
    } else {
      await api('share_url', { device: d.id, url: SCREEN_DOWNLOAD });
      toast('Download page sent to your phone');
    }
  } catch (e) {
    toast(String(e), 'error');
  }
  pollCodes();
}

function renderCodes() {
  const page = $('.codes-page');
  if (!page || state.view !== 'codes') return;
  const st = codes.status;
  swap(page, () => {
    if (!st) return h('div', { class: 'empty' }, h('div', { class: 'spinner' }), h('p', { text: 'Checking your phone' }));
    if (st.failed) return codesProblem(st.failed);
    if (!st.paired) return codesSetup();
    if (st.outdated) {
      return h('div', { class: 'empty', 'data-key': 'codes-outdated' }, icon('alert'), h('h2', { text: 'Update the Tether app on your phone' }),
        h('p', { text: 'The Tether app on your phone is from before two-factor codes. Install the newest version.' }),
        h('button', { class: 'btn primary', 'data-key': 'codes-download', onclick: () => codesSendLink('download') }, icon('send', 'sm'), 'Send download page to phone'));
    }
    if (!st.connected) {
      if (!st.phoneConnected) {
        return codesProblem('Your phone is out of reach. Codes show up again when it is connected.', false);
      }
      return codesProblem(st.error || 'Waiting for the Tether app on your phone', true);
    }
    if (codes.error) return codesProblem(codes.error, true);
    if (!codes.list) return h('div', { class: 'empty' }, h('div', { class: 'spinner' }), h('p', { text: 'Getting your codes from the phone' }));
    return codesList();
  });
}

function codesProblem(text, offerApp = false) {
  return h('div', { class: 'empty', 'data-key': 'codes-problem' }, icon('alert'), h('h2', { text: "Can't reach your codes" }),
    h('p', { role: 'alert', 'data-key': 'codes-error', text }),
    h('div', { class: 'row' },
      h('button', { class: 'btn primary', 'data-key': 'codes-retry', onclick: () => { codes.error = null; codes.list = null; pollCodes(); } }, icon('refresh', 'sm'), 'Try again'),
      offerApp ? h('button', { class: 'btn', 'data-key': 'codes-download', onclick: () => codesSendLink('download') }, icon('send', 'sm'), 'Get the Tether app') : null));
}

function codesSetup() {
  const d = device();
  return h('div', { class: 'apps-setup narrow', 'data-key': 'codes-setup' },
    h('div', { class: 'apps-intro' }, h('h1', { text: 'Your two-factor codes on this computer' }),
      h('p', { text: 'Sign-in codes stay on your phone, in the Tether app. This computer shows them and copies them when you need one.' })),
    !d?.connected ? h('p', { class: 'note error', role: 'alert' }, icon('alert', 'sm'), 'Connect your phone first.') : null,
    h('ol', { class: 'steps' },
      h('li', {}, h('b', { text: 'Install the Tether app on your phone. ' }), 'Open the download page on the phone and install the app file. If Android asks, allow your browser to install apps.',
        h('div', { class: 'row' }, h('button', { class: 'btn', 'data-key': 'codes-download', disabled: !d?.connected, onclick: () => codesSendLink('download') }, icon('send', 'sm'), 'Send download page to phone'))),
      h('li', {}, h('b', { text: 'Pair it with this computer. ' }), 'Send the pairing link, tap the notification on your phone, then tap Allow.',
        h('div', { class: 'row' }, h('button', { class: 'btn primary', 'data-key': 'codes-pair', disabled: !d?.connected, onclick: () => codesSendLink('pair') }, icon('link', 'sm'), codes.pairSent ? 'Send a new pairing link' : 'Send pairing link'))),
      h('li', {}, h('b', { text: 'Finish on the phone. ' }), 'Open Tether there and follow its steps; allow notifications and background use so codes reach this computer while the phone sleeps. Screen sharing is optional for codes: tap Skip on that step if you only want codes.')),
    codes.pairSent ? h('div', { class: 'row' }, h('span', { class: 'spinner sm', 'aria-hidden': 'true' }), h('span', { class: 'hint', text: 'Waiting for you to tap Allow on your phone' })) : null);
}

function codesList() {
  const q = codes.filter.trim().toLowerCase();
  const shown = codes.list.filter((a) => !q || `${a.issuer} ${a.name}`.toLowerCase().includes(q));
  const d = device();
  const head = h('header', { class: 'codes-head' },
    h('div', { class: 'row' },
      h('div', {}, h('h1', { text: 'Codes' }), h('p', { class: 'sub', text: `Two-factor codes kept on ${d?.name || 'your phone'}` })),
      h('button', { class: 'btn', 'data-key': 'codes-add', onclick: openAddCodes }, icon('plus', 'sm'), 'Add accounts')),
    codes.list.length ? h('label', { class: 'search' }, icon('search', 'sm'),
      h('input', { type: 'search', 'data-key': 'codes-filter', placeholder: 'Search accounts', 'aria-label': 'Search accounts', value: codes.filter,
        oninput: (e) => { codes.filter = e.target.value; renderCodes(); },
        onkeydown: (e) => {
          if (e.key === 'ArrowDown') { e.preventDefault(); $('.code-row')?.focus(); }
          else if (e.key === 'Enter') { const a = codes.list.find((x) => `${x.issuer} ${x.name}`.toLowerCase().includes(codes.filter.trim().toLowerCase())); if (a) { e.preventDefault(); copyCode(a); } }
          else if (e.key === 'Escape' && codes.filter) { e.preventDefault(); e.stopPropagation(); codes.filter = ''; renderCodes(); }
        } })) : null,
    codes.confirm ? h('p', { class: 'note', 'data-key': 'codes-confirm-note' }, icon('phone', 'sm'), 'Your phone asks before it sends each code. Choose an account to ask.') : null);
  if (!codes.list.length) {
    return [head, h('div', { class: 'empty', 'data-key': 'codes-empty' }, icon('key'), h('h2', { text: 'No accounts yet' }),
      h('p', { text: 'When a website turns on two-factor sign-in it shows a QR code. Scan it with the Tether app on your phone, or add it here: scan it on this screen, paste its setup link, or import an export from Aegis, 2FAS, Google Authenticator or another app.' }),
      h('button', { class: 'btn primary', 'data-key': 'codes-add-empty', onclick: openAddCodes }, icon('plus', 'sm'), 'Add accounts'))];
  }
  if (!shown.length) return [head, h('div', { class: 'empty' }, h('p', { text: `No accounts match "${codes.filter.trim()}"` }))];
  return [head, h('div', { class: 'codes-list', role: 'list', 'aria-label': 'Accounts', onkeydown: codesKeys }, shown.map(codeRow))];
}

function codeRow(a) {
  const row = h('button', { class: 'code-row', type: 'button', 'data-key': `code-${a.id}`, 'data-code-row': a.id, onclick: () => copyCode(a) },
    avatar(a.issuer || a.name || '?', false),
    h('span', { class: 'who' }, h('b', { dir: 'auto', text: a.issuer || a.name }), a.issuer && a.name ? h('span', { dir: 'auto', text: a.name }) : null),
    h('span', { class: 'digits' }),
    h('span', { class: 'time' }));
  fillCodeRow(row, a, liveCode(a));
  return h('div', { role: 'listitem' }, row);
}

/** The parts that change every second, so the row itself (and focus) stays put. */
function fillCodeRow(row, a, live) {
  const digits = row.querySelector('.digits');
  const time = row.querySelector('.time');
  const busy = codes.busy === a.id;
  let label;
  if (live) {
    digits.textContent = groupCode(live.code);
    digits.classList.remove('hidden');
    if (live.left !== null) {
      const soon = live.left <= 5;
      const frac = Math.max(0, Math.min(1, live.left / (live.period || 30)));
      time.replaceChildren(...[ring(frac, soon), h('span', { text: `${live.left} s` }),
        soon && live.next ? h('span', { class: 'next', text: `Next ${groupCode(live.next)}` }) : null].filter(Boolean));
      label = `${codeLabel(a)}, code ${live.code.split('').join(' ')}, ${live.left} seconds left. Press Enter to copy.`;
    } else {
      time.replaceChildren();
      label = `${codeLabel(a)}, code ${live.code.split('').join(' ')}. Press Enter to copy.`;
    }
  } else {
    digits.textContent = busy ? 'Asking your phone' : a.type === 'hotp' ? 'New code on request' : codes.confirm ? 'Ask for code' : '';
    digits.classList.add('hidden');
    time.replaceChildren(busy ? h('span', { class: 'spinner sm', 'aria-hidden': 'true' }) : icon('copy', 'sm'));
    label = `${codeLabel(a)}. Press Enter to ${codes.confirm ? 'ask your phone for the code' : 'get and copy a code'}.`;
  }
  row.setAttribute('aria-label', label);
  row.title = live ? 'Copy the code' : 'Get the code';
}

/** The time left as a ring; the seconds next to it say the same in words. */
function ring(frac, soon) {
  const c = 2 * Math.PI * 8;
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 20 20');
  svg.setAttribute('class', `ring ${soon ? 'soon' : ''}`);
  svg.setAttribute('aria-hidden', 'true');
  svg.innerHTML = `<circle cx="10" cy="10" r="8" class="track"/><circle cx="10" cy="10" r="8" class="left" stroke-dasharray="${c.toFixed(2)}" stroke-dashoffset="${(c * (1 - frac)).toFixed(2)}" transform="rotate(-90 10 10)"/>`;
  return svg;
}

function codesKeys(e) {
  const rows = [...document.querySelectorAll('.code-row')];
  const i = rows.indexOf(document.activeElement);
  if (i < 0) return;
  let to = null;
  if (e.key === 'ArrowDown') to = Math.min(rows.length - 1, i + 1);
  else if (e.key === 'ArrowUp') { if (i === 0) { e.preventDefault(); $('[data-key="codes-filter"]')?.focus(); return; } to = i - 1; }
  else if (e.key === 'Home') to = 0;
  else if (e.key === 'End') to = rows.length - 1;
  if (to !== null) { e.preventDefault(); rows[to].focus(); }
}

// ---------- adding accounts ----------
// Paste links, pick an export file, or read a QR code off the screen. The phone reads and previews
// them (its importer is the only one) and adds them; nothing is kept here.
function openAddCodes() {
  const s = { step: 'start', source: null, password: '', preview: null, error: '', wrong: false, format: '' };
  const call = async (save) => api('codes_import', { ...s.source, password: s.password || undefined, save });
  const read = async (source) => {
    s.source = source;
    s.step = 'busy';
    s.error = '';
    draw('Reading');
    try {
      const r = await call(false);
      if (r.needsPassword) { s.step = 'password'; s.wrong = !!r.wrongPassword; s.format = r.format; }
      else { s.step = 'preview'; s.preview = r; }
    } catch (e) {
      s.step = 'start';
      s.error = String(e);
    }
    draw();
  };
  const scan = async () => {
    s.step = 'busy';
    s.error = '';
    draw('Looking for a QR code on the screen');
    // The window steps aside so it doesn't cover the code.
    const win = T.window?.getCurrentWindow?.();
    let hidden = false;
    try { await win?.minimize(); hidden = !!win; await new Promise((r) => setTimeout(r, 600)); } catch { /* stays where it is */ }
    try {
      const r = await api('codes_scan_screen');
      s.source = { token: r.token };
      s.step = 'preview';
      s.preview = r;
    } catch (e) {
      s.step = 'start';
      s.error = String(e);
    }
    if (hidden) { try { await win.unminimize(); await win.setFocus(); } catch { /* the person brings it back */ } }
    draw();
  };
  const pick = async () => {
    let paths;
    try { paths = await T.core.invoke('choose_files', { title: 'Choose an authenticator export' }); } catch (e) { s.error = `The file picker didn't open: ${e}`; draw(); return; }
    if (paths?.length) read({ path: paths[0] });
  };
  const add = async () => {
    s.step = 'busy';
    draw('Adding to your phone');
    try {
      const r = await call(true);
      closeModal($('[data-key="codes-add"]'));
      const n = r.added || 0;
      toast(n === 1 ? '1 account added to your phone' : `${n} accounts added to your phone`);
      codes.list = null;
      loadCodes();
    } catch (e) {
      s.step = 'preview';
      s.error = String(e);
      draw();
    }
  };

  const box = h('div', { class: 'palette call-dialog codes-add', role: 'dialog', 'aria-modal': 'true', 'aria-label': 'Add accounts', tabindex: '-1' });
  const draw = (busyText) => {
    const err = s.error ? h('p', { class: 'note error', role: 'alert', 'data-key': 'codes-add-error' }, icon('alert', 'sm'), s.error) : null;
    let body;
    if (s.step === 'busy') {
      body = [h('div', { class: 'row' }, h('span', { class: 'spinner sm', 'aria-hidden': 'true' }), h('span', { text: busyText || 'Working' }))];
      // The field that had focus is gone; keep it in the dialog so Escape still closes it.
      setTimeout(() => box.focus());
    } else if (s.step === 'password') {
      const pw = h('input', { type: 'password', 'data-key': 'codes-password', 'aria-label': 'Password', placeholder: 'Password', autocomplete: 'off',
        onkeydown: (e) => { if (e.key === 'Enter') { e.preventDefault(); s.password = pw.value; read(s.source); } } });
      body = [h('p', { text: `This ${s.format} export is protected with a password. Enter the one you chose when you exported it.` }),
        s.wrong ? h('p', { class: 'note error', role: 'alert' }, icon('alert', 'sm'), "That password doesn't open it.") : null,
        pw, err,
        h('div', { class: 'row end' },
          h('button', { class: 'btn', 'data-key': 'codes-cancel', onclick: () => closeModal() }, 'Cancel'),
          h('button', { class: 'btn primary', 'data-key': 'codes-password-open', onclick: () => { s.password = pw.value; read(s.source); } }, 'Open'))];
      setTimeout(() => pw.focus());
    } else if (s.step === 'preview') {
      const p = s.preview;
      const fresh = (p.accounts || []).filter((a) => !a.duplicate);
      body = [h('p', { text: p.part ? `From ${p.format}, QR code ${p.part} of ${p.parts}:` : `From ${p.format}:` }),
        h('ul', { class: 'codes-preview', 'data-key': 'codes-preview' }, (p.accounts || []).map((a) => h('li', { class: a.duplicate ? 'dup' : '' },
          h('span', { dir: 'auto', text: codeLabel(a) }), a.duplicate ? h('span', { class: 'hint', text: 'Already on your phone' }) : null))),
        p.skipped?.length ? h('p', { class: 'note' }, `Left out, not supported: ${p.skipped.join(', ')}.`) : null,
        p.part ? h('p', { class: 'note' }, 'Google Authenticator split your accounts over several QR codes. Add these, then show the next one and scan again.') : null,
        err,
        h('div', { class: 'row end' },
          h('button', { class: 'btn', 'data-key': 'codes-cancel', onclick: () => closeModal() }, 'Cancel'),
          fresh.length ? h('button', { class: 'btn primary', 'data-key': 'codes-add-confirm', onclick: add }, fresh.length === 1 ? 'Add 1 account to your phone' : `Add ${fresh.length} accounts to your phone`)
            : h('span', { class: 'hint', text: 'Everything here is already on your phone.' }))];
      // Into the dialog, so Escape and Tab work: Add, or Cancel when there is nothing to add.
      setTimeout(() => (box.querySelector('[data-key="codes-add-confirm"]') || box.querySelector('[data-key="codes-cancel"]'))?.focus());
    } else {
      const ta = h('textarea', { 'data-key': 'codes-paste', rows: '3', 'aria-label': 'Setup link', spellcheck: 'false', autocomplete: 'off',
        placeholder: 'Paste an otpauth:// or otpauth-migration:// link',
        onkeydown: (e) => { if (e.key === 'Enter' && (e.ctrlKey || !e.shiftKey)) { e.preventDefault(); if (ta.value.trim()) read({ text: ta.value }); } } });
      body = [
        h('p', { text: 'Accounts go straight to your phone; this computer keeps nothing.' }),
        h('div', { class: 'codes-ways' },
          h('button', { class: 'btn', 'data-key': 'codes-scan', onclick: scan }, icon('camera', 'sm'), 'Scan a QR code on this screen'),
          h('button', { class: 'btn', 'data-key': 'codes-file', onclick: pick }, icon('folder', 'sm'), 'Import an export file')),
        h('p', { class: 'hint', text: 'Reads exports from Aegis, 2FAS, andOTP, FreeOTP+, Ente Auth, Proton Authenticator, Bitwarden and Google Authenticator. Password-protected Aegis, 2FAS and andOTP exports work too.' }),
        ta, err,
        h('div', { class: 'row end' },
          h('button', { class: 'btn', 'data-key': 'codes-cancel', onclick: () => closeModal() }, 'Cancel'),
          h('button', { class: 'btn primary', 'data-key': 'codes-read', onclick: () => { if (ta.value.trim()) read({ text: ta.value }); else { s.error = 'Paste a link first.'; draw(); } } }, 'Read link'))];
      setTimeout(() => ta.focus());
    }
    box.replaceChildren(h('h2', { text: 'Add accounts' }), ...body.filter(Boolean));
  };
  draw();
  openModal(box);
}
