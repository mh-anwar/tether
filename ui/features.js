// Settings > Features: whole features a person can turn off. Off, the background service stops that
// work (it asks the phone for nothing, keeps nothing and runs nothing for it, and the phone is told
// through the capabilities it gets when it connects); here its page, its Ctrl+K entries and its
// settings go away. The list the service started with comes with `identity` (state.me.features).

const FEATURES = [
  ['messages', 'Messages', 'Your texts on this computer: reading, sending and scheduling them.'],
  ['notifications', 'Notifications', "Your phone's notifications on this computer."],
  ['clipboard', 'Clipboard sync', 'What you copy on one is ready to paste on the other.'],
  ['media', 'Media control', "Your phone's music here, and this computer's players on the phone."],
  ['files', 'Photos and files', "The phone's photos and files, and taking photos with its camera."],
  ['calls', 'Calls', 'Incoming calls shown here, and calls through this computer over Bluetooth.'],
  ['apps', 'Phone apps', 'Phone apps in their own windows on this computer.'],
  ['codes', 'Two-factor codes', 'Sign-in codes from the authenticator in the Tether app on your phone.'],
];

function featureOn(key) { return state.me?.features?.[key] !== false; }

// Pages that belong to one feature.
const VIEW_FEATURE = { messages: 'messages', calls: 'calls', apps: 'apps', photos: 'files', files: 'files', codes: 'codes' };
function viewAllowed(view) { return !VIEW_FEATURE[view] || featureOn(VIEW_FEATURE[view]); }
function homeView() { return featureOn('messages') ? 'messages' : 'devices'; }

// Ctrl+K entries of features that are off, dropped. `feature` is set on the entries that need one.
function featureCommands(cmds) { return cmds.filter((c) => !c.feature || featureOn(c.feature)); }

function featureLabel(key) { return (FEATURES.find(([k]) => k === key) || [key, key])[1]; }

// In a settings tab whose feature is off: what happened and the way back.
function featureOffNote(key) {
  return group('', '', h('div', { class: 'setting row-setting', 'data-key': `feature-off-${key}` },
    h('span', {}, h('b', { text: `${featureLabel(key)} is off` }), h('small', { text: 'Turn it on again in Features.' })),
    h('button', { class: 'btn', onclick: () => { settings.tab = 'features'; savePref('tether.settingsTab', 'features'); renderSettings(); } }, 'Open Features')));
}

function featuresPanel(s) {
  const f = s.features || {};
  const row = ([key, label, hint]) => {
    const on = key === 'clipboard' ? !!s.clipboard_sync : f[key] !== false;
    const change = (e) => saveSettings(key === 'clipboard' ? { clipboard_sync: e.target.checked } : { features: { [key]: e.target.checked } },
      e.target.checked ? `${label} is on` : `${label} is off`);
    return h('label', { class: 'setting check' }, h('span', {}, h('b', { text: label }), h('small', { text: hint })),
      h('input', { type: 'checkbox', role: 'switch', class: 'switch', 'data-key': `feature-${key}`, checked: on, onchange: change }));
  };
  return [group('Features', "Turn off what you don't use. Tether then stops that work completely and its page goes away. Your phone stops sending it too.",
    ...FEATURES.map(row))];
}
