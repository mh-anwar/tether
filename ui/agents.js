// Settings > Agents: what AI agents (Claude Code, Codex, other MCP apps) may do with the phone
// through `tether mcp`, how to connect one, and what they asked for lately. The service enforces
// the switches (crates/tether/src/agents.rs); this page only shows and sets them.
const agents = { status: null, error: '', loading: false };

async function loadAgents() {
  agents.loading = true;
  try { agents.status = await api('agents_status'); agents.error = ''; } catch (e) { agents.error = e.message || String(e); }
  agents.loading = false;
  if (state.view === 'settings' && settings.tab === 'agents') renderSettings();
}

// A switch that waits on another one: shown but not usable until that one is on.
function dependentSwitch(key, label, hint, off) {
  const row = settingSwitch(key, label, hint);
  if (off) { row.querySelector('input').disabled = true; row.classList.add('disabled'); }
  return row;
}

function agentsPanel(s) {
  if (!agents.status && !agents.loading && !agents.error) loadAgents();
  const on = !!s.agents_enabled;
  return [
    group('', 'AI agents on this computer, like Claude Code or Codex, can use your phone through Tether. You choose what they may do.',
      settingSwitch('agents_enabled', 'Let agents use my phone',
        on ? 'They can see its battery and signal, ring it, control what it plays and open its apps.' : "Off: agents can't reach your phone.")),
    group('What agents can do', on ? '' : 'Turn on "Let agents use my phone" first.',
      dependentSwitch('agents_read', 'Read messages and notifications', 'Texts, notifications, contacts, and WhatsApp, Signal and Telegram chats.', !on),
      dependentSwitch('agents_send', 'Send texts', 'From your phone, to any number. Also replies in WhatsApp, Signal and Telegram chats.', !on),
      dependentSwitch('agents_confirm_send', 'Ask me before an agent sends a text',
        'A pop-up on this computer shows the text or reply with Allow and Deny. No answer within a minute counts as Deny.', !on || !s.agents_send),
      dependentSwitch('agents_files', 'Files and clipboard', "Send files and links to your phone, read and set its clipboard.", !on),
      featureOn('codes')
        ? dependentSwitch('agents_codes', 'Two-factor codes', 'Sign-in codes from the authenticator in the Tether app on your phone.', !on)
        : dependentSwitch('agents_codes', 'Two-factor codes', 'Two-factor codes are turned off in Features.', true),
      dependentSwitch('agents_codes_confirm', 'Ask on my phone before an agent gets a code',
        'Your phone shows which account and waits for your yes. No answer within a minute counts as no.', !on || !s.agents_codes || !featureOn('codes')),
      dependentSwitch('agents_debug', 'Debug my phone', featureOn('apps')
        ? 'For building and testing Android apps. This gives full control of your phone, whatever the switches above say. Needs wireless debugging, set up on the Apps page. While this is on, Tether turns it back on when Android switches it off.'
        : 'Phone apps are turned off in Features.', !on || !featureOn('apps')),
      on && s.agents_debug && featureOn('apps') && agents.status?.debug.available ? debugServer(s) : null),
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

const OUTCOMES = { allowed: 'Allowed', denied: 'Denied', failed: "Didn't work" };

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
