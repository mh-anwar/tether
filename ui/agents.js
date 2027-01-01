// Settings > Agents: what AI agents (Claude Code, Codex, other MCP apps) may do with the phone
// through `tether mcp`, how to connect one, and what they asked for lately. The service enforces
// the switches (crates/tether/src/agents/mod.rs); this page only shows and sets them.
const agents = { status: null, error: '', generation: 0, service: undefined };

async function loadAgents() {
  // A call can finish while its first status update is still on the way.
  const generation = ++agents.generation;
  try {
    const status = await api('agents_status');
    if (generation !== agents.generation) return;
    agents.status = status;
    agents.error = '';
  } catch (e) {
    if (generation !== agents.generation) return;
    agents.status = null;
    agents.error = e.message || String(e);
  }
  if (state.view === 'settings' && settings.tab === 'agents') renderSettings();
}

// A switch that waits on another one: shown but not usable until that one is on.
function dependentSwitch(key, label, hint, off) {
  const row = settingSwitch(key, label, hint);
  if (off) { row.querySelector('input').disabled = true; row.classList.add('disabled'); }
  return row;
}

function agentsPanel(s) {
  // A restarted service has a new identity snapshot and no requests from the old one.
  if (agents.service !== state.me) { agents.service = state.me; loadAgents(); }
  const on = !!s.agents_enabled;
  // Let people withdraw a saved grant before switching access back on.
  const permission = (key, label, hint, available = true) =>
    dependentSwitch(key, label, hint, !s[key] && (!on || !available));
  const pending = agents.status?.pending;
  const requests = pending == null ? (agents.error ? "Couldn't check pending requests." : 'Checking pending requests…')
    : pending === 0 ? 'No pending requests.' : pending === 1 ? '1 pending request.' : `${pending} pending requests.`;
  let access = 'When on, agents like Claude Code and Codex can check phone status and use the permissions selected below.';
  if (s.agents_codes && featureOn('codes')) access += ' This includes two-factor codes.';
  if (s.agents_debug && featureOn('apps')) access += ' Debugging gives agents full control of your phone.';
  return [
    group('', access,
      settingSwitch('agents_enabled', 'Let agents use my phone',
        "Turning this off blocks new requests and cancels pending ones. It can't undo actions already sent to the phone."),
      h('p', { class: 'sub', role: 'status', 'data-key': 'agent-access', text: `Agent access is ${on ? 'on' : 'off'}. ${requests}` })),
    group('What agents can do', on ? '' : 'You can remove permissions while access is off. Turn access on to add permissions.',
      permission('agents_ring', 'Ring my phone', 'Ring at full volume, even when the phone is on silent.'),
      permission('agents_media', 'Control media', featureOn('media')
        ? 'Play, pause, stop, skip, seek and change media volume.' : 'Media control is turned off in Features.', featureOn('media')),
      permission('agents_apps', 'List and open phone apps', featureOn('apps')
        ? 'See available apps and open them in windows on this computer. Set this up on the Apps page.'
        : 'Phone apps are turned off in Features.', featureOn('apps')),
      permission('agents_screen', 'View phone screen', featureOn('apps')
        ? 'Take screenshots while Android shares the screen. This can reveal private messages and codes.'
        : 'Phone apps are turned off in Features.', featureOn('apps')),
      permission('agents_input', 'Control phone screen', featureOn('apps')
        ? 'Tap, swipe, type and navigate while sharing. Agents can send messages or make purchases without asking again.'
        : 'Phone apps are turned off in Features.', featureOn('apps')),
      permission('agents_read', 'Read messages and notifications', 'Texts, notifications, contacts, and WhatsApp, Signal and Telegram chats.'),
      permission('agents_send', 'Send texts', 'From your phone, to any number. Also replies in WhatsApp, Signal and Telegram chats.'),
      dependentSwitch('agents_confirm_send', 'Ask me before an agent sends a text',
        'A pop-up on this computer shows the text or reply with Allow and Deny. No answer within a minute counts as Deny.', !on || !s.agents_send),
      permission('agents_files', 'Files and clipboard', 'Send files and links to your phone, read and set its clipboard.'),
      permission('agents_codes', 'Two-factor codes', featureOn('codes')
        ? 'Sign-in codes from the authenticator in the Tether app on your phone.'
        : 'Two-factor codes are turned off in Features.', featureOn('codes')),
      dependentSwitch('agents_codes_confirm', 'Ask on my phone before an agent gets a code',
        'Your phone shows which account and waits for your yes. No answer within a minute counts as no.', !on || !s.agents_codes || !featureOn('codes')),
      permission('agents_debug', 'Debug my phone', featureOn('apps')
        ? 'For building and testing Android apps. This gives full control of your phone, whatever the switches above say. Needs wireless debugging, set up on the Apps page. While this is on, Tether turns it back on when Android switches it off.'
        : 'Phone apps are turned off in Features.', featureOn('apps')),
      on && s.agents_debug && featureOn('apps') && agents.status?.debug.available ? debugServer(s) : null),
    yggdrasilPanel(s),
    agentSetup(),
    agentActivity()];
}

// The same connection for an agent on another computer, over SSH (crates/tether/src/debuglink.rs).
function debugServer(s) {
  const { state: link, phone, error } = agents.status.debug;
  const row = settingText('debug_server', 'Also from a server',
    'For an agent that runs on another computer. Type it as you would for SSH, like me@myserver, or leave it empty. Agents there use the command tether-adb.');
  if (!s.debug_server || link === 'off') return row;
  const text = link === 'connecting' ? 'Connecting'
    : link === 'failed' ? `${error} Trying again by itself.`
      : phone ? 'Connected. Agents there can reach your phone.'
        : 'Connected to the server, but not to your phone. Turn on Wireless debugging on the phone.';
  row.append(h('p', { class: `debug-link ${link}`, role: 'status', 'data-key': 'debug-link' },
    link === 'connecting' ? h('span', { class: 'spinner', 'aria-hidden': 'true' }) : icon(link === 'connected' && phone ? 'check' : 'alert', 'sm'), text));
  return row;
}

function agentsRetry() {
  return h('div', { class: 'setting' }, h('b', { text: "Couldn't load this part" }), h('small', { text: agents.error }),
    h('div', { class: 'field-row' }, h('button', { class: 'btn', 'data-key': 'agents-retry', onclick: () => { agents.error = ''; loadAgents(); renderSettings(); } }, icon('refresh', 'sm'), 'Try again')));
}

const agentsLoading = () => h('div', { class: 'setting row-setting' }, h('small', { text: 'Loading' }), h('div', { class: 'spinner', 'aria-hidden': 'true' }));

function agentSetup() {
  const st = agents.status;
  const row = (key, name, hint, text) => h('div', { class: 'setting agent-setup' },
    h('span', {}, h('b', { text: name }), h('small', { text: hint })),
    h('pre', { class: 'agent-cmd', 'data-key': `agent-cmd-${key}`, text }),
    h('button', { class: 'btn', 'data-key': `agent-copy-${key}`, 'aria-label': `Copy the ${name} setup`, onclick: () => copy(text, 'Copied') }, icon('copy', 'sm'), 'Copy'));
  const rows = st ? [
    row('claude', 'Claude Code', 'Run this once in a terminal.', st.setup.claude),
    row('codex', 'Codex', 'Run this once in a terminal.', st.setup.codex),
    row('json', 'Other apps', "Claude Desktop, Cursor and other apps that use MCP: add this to the app's MCP settings.", st.setup.json)]
    : [agents.error ? agentsRetry() : agentsLoading()];
  return group('Connect an agent', st?.setup.flatpak ? 'These start Tether through Flatpak, the way it is installed here.' : '', ...rows);
}

const OUTCOMES = { allowed: 'Allowed', denied: 'Denied', cancelled: 'Cancelled', failed: "Didn't work" };

function agentActivity() {
  const st = agents.status;
  const list = st?.activity || [];
  const when = (ms) => {
    const d = new Date(ms);
    const time = d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
    const day = sameDay(d, new Date()) ? '' : `${shortTime(ms)} `;
    return `${day}${time}`;
  };
  const body = !st ? (agents.error ? agentsRetry() : agentsLoading())
    : list.length ? h('ul', { class: 'agent-activity', 'aria-label': 'Recent agent activity' }, list.map((e) =>
      h('li', {}, h('span', { class: 'when', text: when(e.at) }),
        h('span', { class: 'what' }, h('b', { text: e.title }), h('small', { text: e.note ? `${e.client}. ${e.note}` : e.client })),
        h('span', { class: `outcome ${e.outcome}` }, icon(e.outcome === 'allowed' ? 'check' : 'alert', 'sm'), OUTCOMES[e.outcome] || e.outcome))))
      : h('p', { class: 'sub', text: 'Nothing yet. When an agent uses Tether, it shows here.' });
  return group('Recent activity', "What agents asked for, newest first. What they read or sent isn't kept.", body);
}

// The only window that can inspect or answer this request is the installed
// Tether desktop. The daemon never broadcasts the request or its choices.
let reviewingSignIn = false;
async function reviewSignIn() {
  if (reviewingSignIn) return;
  reviewingSignIn = true;
  const popup = h('dialog', { class: 'file-dialog', 'aria-label': 'Approve a sign-in code' });
  const plain = value => String(value).replace(/[\p{Cc}\p{Cf}]/gu, ' ');
  let revision, request, pending = false;
  async function answer(value) {
    if (pending) return;
    pending = true;
    try { await api('yggdrasil_dialog', { id: request, answer: value }); }
    catch { popup.close(); }
    finally { pending = false; }
  }
  popup.oncancel = e => { e.preventDefault(); answer('refuse'); };
  try {
    for (;;) {
      const q = await api('yggdrasil_dialog');
      if (!q) break;
      if (revision !== q.id + q.phase) {
        revision = q.id + q.phase;
        request = q.id;
        const waiting = q.phase === 'waiting';
        const refuse = h('button', { type: 'button', class: 'btn', onclick: () => answer('refuse') }, waiting ? 'Cancel' : 'Refuse');
        const buttons = h('div', { class: 'row' }, refuse);
        const form = h('form', { onsubmit: e => e.preventDefault() },
          h('h2', { text: waiting ? 'Waiting for the code' : 'Use the code from your phone?' }),
          h('p', {}, 'Yggdrasil wants a sign-in code for ', h('strong', { text: q.site }), ' for ', h('bdi', { text: plain(q.agent) }), '.'),
          h('p', { class: 'sub', text: 'The requesting program supplied the site and agent. Only approve a sign-in you just started.' }));
        if (!waiting) {
          const choices = q.choices ? q.choices.map((label, i) => [String(i), plain(label)])
            : [['app', 'Authenticator'], ...(q.sms ? [['sms', 'Text message']] : [])];
          const select = h('select', { 'aria-label': 'Code source' },
            q.choices ? h('option', { value: '', text: 'Choose one' }) : null,
            choices.map(([value, text]) => h('option', { value, text })));
          const use = h('button', { type: 'button', class: 'btn primary', disabled: true,
            onclick: () => { if (document.hasFocus() && select.value) answer(select.value); } }, 'Use code');
          form.append(select);
          if (q.choices && q.remember) form.append(h('p', { text: 'Use this account for this login next time. You will still be asked.' }));
          buttons.append(use);
          setTimeout(() => { use.disabled = false; }, 1000);
        }
        form.append(buttons);
        popup.replaceChildren(form);
        if (!popup.open) { document.body.append(popup); popup.showModal(); }
        refuse.focus();
      }
      await new Promise(resolve => setTimeout(resolve, 300));
      if (!popup.open) break;
    }
  } catch { /* Older service or the connection closed. */ }
  finally { popup.remove(); reviewingSignIn = false; }
}

function yggdrasilPanel(s) {
  const hint = !s.yggdrasil_available
    ? 'Unavailable. Use a native installation with the matching Tether window and service together.'
    : !featureOn('codes') ? 'Turn on Two-factor codes in Features first.'
    : 'Tether asks you every time. Texts also need Messages in Features.';
  return group('Yggdrasil', 'This gives agents no access to your phone. Agent permissions can stay off.',
    dependentSwitch('agents_yggdrasil', 'Approve codes for Yggdrasil', hint,
      !s.agents_yggdrasil && (!s.yggdrasil_available || !featureOn('codes'))));
}
