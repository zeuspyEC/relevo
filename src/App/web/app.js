'use strict';
// Relevo: app del celular. Habla solo con el servidor de la bandeja en tu PC (por Tailscale).

const KEY = 'relevo.key';
const OLD_KEY = 'claudeRemoto.key';
const $ = (id) => document.getElementById(id);
const native = window.RelevoNative || null;          // puente de la app Android, si existe
const inApp = !!native || /RelevoApp/.test(navigator.userAgent);
const ACCENTS = ['#38E1FF', '#7C8CFF', '#EAF6FF', '#FFB547'];
const PAGE = 25;

let state = null;
let current = null;      // conversación abierta en la hoja
let chosenAccount = null;
let shown = PAGE;
const polling = new Set();

// ── Emparejamiento: la clave llega en el QR como #k=...
(function readKeyFromHash() {
  if (!localStorage.getItem(KEY) && localStorage.getItem(OLD_KEY)) localStorage.setItem(KEY, localStorage.getItem(OLD_KEY));
  localStorage.removeItem(OLD_KEY);
  const m = location.hash.match(/k=([A-Za-z0-9_-]{16,})/);
  if (m) {
    localStorage.setItem(KEY, m[1]);
    history.replaceState(null, '', location.pathname);
  }
})();

function key() { return localStorage.getItem(KEY); }

async function api(path, options) {
  const opts = Object.assign({ headers: {} }, options || {});
  opts.headers.Authorization = 'Bearer ' + key();
  if (opts.body && typeof opts.body !== 'string') {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(opts.body);
  }
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 12000);
  let res;
  try { res = await fetch(path, Object.assign(opts, { signal: ctrl.signal })); }
  catch { throw new Error('offline'); }
  finally { clearTimeout(timer); }
  if (res.status === 401) {
    localStorage.removeItem(KEY);
    if (native && native.unpair) native.unpair();
    showPair('La clave ya no es válida');
    throw new Error('401');
  }
  if (res.status === 429) throw new Error('Demasiados intentos fallidos. Espera 15 minutos.');
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || ('Error ' + res.status));
  return data;
}

// ── Utilidades
function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = v;
    else if (k === 'style') el.style.cssText = v;
    else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const c of children.flat()) if (c != null && c !== false) el.append(c.nodeType ? c : String(c));
  return el;
}
function svg(markup, cls) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('viewBox', '0 0 24 24'); s.setAttribute('aria-hidden', 'true');
  if (cls) s.setAttribute('class', cls);
  s.innerHTML = markup;
  return s;
}

function ago(ms) {
  const s = (Date.now() - ms) / 1000;
  if (s < 60) return 'ahora';
  if (s < 3600) return Math.floor(s / 60) + ' min';
  if (s < 86400) return Math.floor(s / 3600) + ' h';
  return Math.floor(s / 86400) + ' d';
}
function when(ms) {
  const d = new Date(ms), now = new Date();
  const hm = d.toLocaleTimeString('es', { hour: '2-digit', minute: '2-digit' });
  const tomorrow = new Date(now); tomorrow.setDate(now.getDate() + 1);
  if (d.toDateString() === now.toDateString()) return 'hoy ' + hm;
  if (d.toDateString() === tomorrow.toDateString()) return 'mañana ' + hm;
  return d.toLocaleDateString('es', { weekday: 'short', day: 'numeric' }).replace('.', '') + ' ' + hm;
}
function short(label) { return label && label.includes('@') ? label.slice(0, label.indexOf('@')) : (label || '—'); }
function initials(label) { const s = short(label).replace(/[^A-Za-z0-9]/g, ''); return (s.slice(0, 2) || '??').toUpperCase(); }
function accent(id) {
  const i = state ? state.accounts.findIndex(a => a.id === id) : -1;
  return i >= 0 ? ACCENTS[i % ACCENTS.length] : '#5B7091';
}
function pctOf(w) { return w && w.pct != null ? w.pct : null; }

function toast(msg) {
  const t = $('toast');
  t.textContent = msg; t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => { t.hidden = true; }, 3500);
}

function setPc(text, mode) {
  $('pc-text').textContent = text;
  $('pc').className = 'pc' + (mode ? ' ' + mode : '');
}

function meter(title, w) {
  const pct = pctOf(w);
  const cls = pct == null ? '' : pct >= 90 ? ' bad' : pct >= 70 ? ' warn' : '';
  return h('div', { class: 'meter' + cls },
    h('div', { class: 'k' }, h('span', {}, title)),
    h('div', { class: 'v' }, pct == null ? '—' : Math.round(pct), pct == null ? null : h('small', {}, '%')),
    h('div', { class: 'seg' }, h('i', { style: 'width:' + Math.min(100, pct || 0) + '%' })),
    h('div', { class: 'reset' }, w && w.resetsAt ? '↻ ' + when(w.resetsAt) : 'sin dato'));
}

// ── Vistas
function showPair(msg) {
  $('pair').hidden = false; $('main').hidden = true;
  setPc(msg || 'Sin emparejar', 'off');
}

function render() {
  if (!state) return;
  $('pair').hidden = true; $('main').hidden = false;
  setPc(state.pc + ' · en línea', 'on');
  $('error').hidden = !state.error; $('error').textContent = state.error || '';
  $('get-app').hidden = inApp || !state.apk;

  const acc = $('accounts'); acc.replaceChildren();
  for (const a of state.accounts) {
    const color = accent(a.id);
    acc.append(h('div', { class: 'acct' + (a.active ? ' active' : '') },
      h('div', { class: 'acct-head' },
        h('div', { class: 'avatar', style: 'background:' + color + ';box-shadow:0 0 14px ' + color + '55' }, initials(a.label)),
        h('div', { class: 'who' },
          h('div', { class: 'name' }, a.label),
          h('div', { class: 'sub' }, (a.isSystem ? 'windows' : 'orca') + (a.updatedAt ? ' · dato ' + ago(a.updatedAt) : ''))),
        a.active ? h('span', { class: 'tag' }, 'EN USO')
                 : h('button', { class: 'btn-sm', onclick: () => selectAccount(a) }, 'Usar')),
      a.fiveHour || a.sevenDay
        ? h('div', { class: 'meters' }, meter('5 HORAS', a.fiveHour), meter('SEMANA', a.sevenDay))
        : h('div', { class: 'nodata' }, 'Sin datos todavía: abre Claude Code con esta cuenta.')));
  }

  const lw = $('launches-wrap'), ll = $('launches');
  ll.replaceChildren();
  lw.hidden = state.launches.length === 0;
  for (const l of state.launches) ll.append(launchCard(l));

  renderChats();
}

function renderChats() {
  const q = $('search').value.trim().toLowerCase();
  const list = $('chats'); list.replaceChildren();
  const all = state.chats.filter(c => !q || c.title.toLowerCase().includes(q) || (c.folder || '').toLowerCase().includes(q));
  $('count').textContent = all.length ? String(all.length).padStart(2, '0') : '';
  if (all.length === 0) { list.append(h('div', { class: 'empty' }, q ? 'Sin resultados para «' + q + '».' : 'Aún no hay conversaciones de Claude Code en esta PC.')); return; }
  for (const c of all.slice(0, shown)) {
    const owner = state.accounts.find(a => a.id === c.ownerId);
    list.append(h('button', { class: 'chat', onclick: () => openSheet(c) },
      h('span', { class: 'rail', style: 'background:' + accent(c.ownerId) + ';box-shadow:0 0 8px ' + accent(c.ownerId) + '88' }),
      h('span', { class: 'body' },
        h('span', { class: 't' }, c.title),
        h('span', { class: 'm' },
          c.activeNow ? h('span', { class: 'live' }, 'activa') : null,
          h('span', { class: 'folder' }, c.folder),
          h('span', {}, '· ' + (owner ? short(owner.label) : 'otra cuenta')),
          c.activeNow ? null : h('span', {}, '· ' + ago(c.lastActivity)))),
      svg('<path d="m9 6 6 6-6 6"/>', 'chev')));
  }
  if (all.length > shown) list.append(h('button', { class: 'ghost more', onclick: () => { shown += PAGE; renderChats(); } }, 'Ver más (' + (all.length - shown) + ')'));
}

const STEP_OF = { starting: 1, 'trust-needed': 1, 'copy-needed': 1, copying: 2, ready: 3, remote: 4 };
const STEP_NAMES = ['ABRIR', 'COPIAR', 'CARGAR', 'REMOTO'];
const TEXT = {
  starting: 'Abriendo Claude Code en la PC…',
  copying: 'Copiando la conversación a la cuenta…',
  ready: 'Conversación cargada, activando Remote Control…',
  remote: 'Remote Control activo. Sigue desde la app de Claude.',
  'copy-needed': 'Claude pide confirmar la copia en la PC.',
  'trust-needed': 'Claude pide confiar en la carpeta en la PC.',
  closed: 'La consola se cerró.',
  error: 'Algo falló.',
};

function launchCard(l) {
  const n = STEP_OF[l.status] || 0;
  const failed = l.status === 'error' || l.status === 'closed';
  return h('div', { class: 'launch' + (failed ? ' failed' : ''), id: 'launch-' + l.id },
    h('div', { class: 't' }, l.title),
    h('div', { class: 'meta' }, short(l.account) + ' · ' + ago(l.startedAt)),
    h('div', { class: 'track4' }, STEP_NAMES.map((name, i) =>
      h('div', { class: failed ? (i < Math.max(n, 1) ? 'err' : '') : (i + 1 < n || l.status === 'remote' ? 'on' : i + 1 === n ? 'on now' : '') }, name))),
    h('div', { class: 'status' }, l.detail || TEXT[l.status] || l.status),
    l.status === 'remote' ? pilotRow(l) : null,
    failed ? h('div', { class: 'actions' }, h('button', { class: 'primary', onclick: () => retry(l) }, 'Reintentar'), h('span')) : null,
    l.link ? h('div', { class: 'actions' },
      h('a', { class: 'primary', href: l.link, target: '_blank', rel: 'noopener', onclick: (e) => openExternal(e, l.link) }, 'Abrir en Claude'),
      h('button', { class: 'ghost', onclick: () => copy(l.link) }, 'Copiar')) : null);
}

const PILOT = {
  off: 'Piloto apagado', waiting: 'Piloto listo', working: 'Claude trabajando', nudged: 'Pidió continuar',
  question: 'Respondió una pregunta', permission: 'Espera tu permiso', limit: 'Esperando reinicio del límite',
  done: 'Trabajo terminado', stuck: 'Piloto en pausa', stopped: 'Piloto detenido',
};
function pilotRow(l) {
  const cls = l.pilot === 'permission' || l.pilot === 'stuck' ? ' alert' : l.pilot === 'done' ? ' done' : l.autopilot ? ' on' : '';
  return h('div', { class: 'pilot' + cls },
    h('div', { class: 'pilot-head' },
      h('span', { class: 'pilot-dot' }),
      h('span', { class: 'pilot-name' }, 'PILOTO'),
      h('span', { class: 'pilot-state' }, PILOT[l.pilot] || l.pilot),
      h('span', { class: 'pilot-count' }, l.nudges ? l.nudges + '/' + l.maxNudges : ''),
      h('button', { class: 'btn-sm', onclick: () => setPilot(l, !l.autopilot) }, l.autopilot ? 'Pausar' : 'Activar')),
    l.pilotNote ? h('div', { class: 'pilot-note' }, l.pilotNote) : null);
}
async function setPilot(l, on) {
  try {
    const n = await api('/api/launch/' + l.id + '/pilot', { method: 'POST', body: { on } });
    const el = document.getElementById('launch-' + l.id);
    if (el) el.replaceWith(launchCard(n));
    toast(on ? 'Piloto automático activado' : 'Piloto en pausa');
    if (on) watchPilot(l.id);
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}

async function retry(l) {
  try {
    const n = await api('/api/launch/' + l.id + '/retry', { method: 'POST' });
    toast('Reintentando en la PC…');
    state.launches.unshift(n);
    render();
    poll(n.id);
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}

function openExternal(e, url) {
  if (native && native.open) { e.preventDefault(); native.open(url); }
}

async function copy(text) {
  if (native && native.copy) { native.copy(text); toast('Enlace copiado'); return; }
  try { await navigator.clipboard.writeText(text); toast('Enlace copiado'); }
  catch { prompt('Copia el enlace:', text); }
}

// ── Hoja para retomar una conversación
function openSheet(chat) {
  current = chat;
  const owner = state.accounts.find(a => a.id === chat.ownerId);
  const usable = (a) => !(pctOf(a.fiveHour) >= 100) && !(pctOf(a.sevenDay) >= 100);
  // Por defecto: la cuenta dueña si aún tiene cupo (no hace falta copiar); si no, la que tenga más margen.
  chosenAccount = owner && usable(owner) ? owner
    : state.accounts.slice().sort((x, y) => (pctOf(x.fiveHour) || 0) - (pctOf(y.fiveHour) || 0))[0];

  $('sheet-title').textContent = chat.title;
  $('sheet-sub').textContent = chat.folder + ' · ' + (owner ? 'de ' + short(owner.label) : 'cuenta desconocida') + ' · ' + ago(chat.lastActivity);
  renderSheetAccounts();
  $('sheet').hidden = false;
}

function renderSheetAccounts() {
  const box = $('sheet-accounts'); box.replaceChildren();
  for (const a of state.accounts) {
    const p5 = pctOf(a.fiveHour), p7 = pctOf(a.sevenDay);
    const full = p5 >= 100 || p7 >= 100;
    const sel = chosenAccount && chosenAccount.id === a.id;
    box.append(h('label', { class: 'option' + (sel ? ' sel' : '') },
      h('input', { type: 'radio', name: 'acct', checked: sel, onchange: () => { chosenAccount = a; renderSheetAccounts(); } }),
      h('span', { class: 'radio' }),
      h('div', { class: 'avatar', style: 'background:' + accent(a.id) }, initials(a.label)),
      h('div', { class: 'grow' },
        h('div', { class: 'name' }, a.label),
        h('div', { class: 'mini' },
          '5h ' + (p5 == null ? '—' : Math.round(p5) + '%') + ' · sem ' + (p7 == null ? '—' : Math.round(p7) + '%'),
          full ? h('span', { class: 'full' }, ' · al límite') : null,
          current.ownerId === a.id ? h('span', { class: 'own' }, ' · dueña') : null))));
  }
  const needsCopy = !chosenAccount || current.ownerId !== chosenAccount.id;
  $('sheet-copy').hidden = !needsCopy;
  const warn = $('sheet-warn');
  warn.hidden = !current.activeNow;
  warn.textContent = current.activeNow ? 'Tuvo actividad hace menos de 2 minutos: puede que siga abierta en otra ventana de la PC.' : '';
}

function closeSheet() { $('sheet').hidden = true; current = null; }

async function startRemote() {
  if (!current || !chosenAccount) return;
  const btn = $('sheet-go'); btn.disabled = true;
  try {
    const needsCopy = current.ownerId !== chosenAccount.id;
    const l = await api('/api/resume', {
      method: 'POST',
      body: { sessionId: current.sessionId, accountId: chosenAccount.id, allowCopy: needsCopy && $('allow-copy').checked, allowTrust: $('allow-trust').checked, autopilot: $('autopilot').checked },
    });
    closeSheet();
    toast('Abriendo en la PC…');
    state.launches.unshift(l);
    render();
    poll(l.id);
    window.scrollTo({ top: 0, behavior: 'smooth' });
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
  finally { btn.disabled = false; }
}

function poll(id) {
  if (polling.has(id)) return;
  polling.add(id);
  const tick = async () => {
    try {
      const l = await api('/api/launch/' + id);
      const i = state.launches.findIndex(x => x.id === id);
      if (i >= 0) state.launches[i] = l; else state.launches.unshift(l);
      const el = document.getElementById('launch-' + id);
      if (el) el.replaceWith(launchCard(l)); else render();
      if (l.status === 'remote') {
        toast('Listo: pulsa «Abrir en Claude»');
        if (native && native.vibrate) native.vibrate();
        polling.delete(id);
        if (l.autopilot) watchPilot(id);
        return;
      }
      if (l.status === 'error' || l.status === 'closed') { polling.delete(id); return; }
    } catch (e) { if (e.message === '401') { polling.delete(id); return; } }
    setTimeout(tick, 1500);
  };
  tick();
}

// Mientras el piloto esté activo, refresca su estado cada 5 s.
const pilots = new Set();
function watchPilot(id) {
  if (pilots.has(id)) return;
  pilots.add(id);
  const tick = async () => {
    if (document.hidden) { setTimeout(tick, 5000); return; }
    try {
      const l = await api('/api/launch/' + id);
      const i = state.launches.findIndex(x => x.id === id);
      if (i >= 0) state.launches[i] = l;
      const el = document.getElementById('launch-' + id);
      if (el) el.replaceWith(launchCard(l));
      if (!l.autopilot || ['done', 'stopped'].includes(l.pilot) || l.status === 'closed') { pilots.delete(id); return; }
    } catch (e) { if (e.message === '401') { pilots.delete(id); return; } }
    setTimeout(tick, 5000);
  };
  tick();
}

async function selectAccount(a) {
  try {
    await api('/api/select', { method: 'POST', body: { accountId: a.id } });
    toast('Cuenta en uso: ' + short(a.label));
    await load();
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}

async function load() {
  if (!key()) { showPair(); return; }
  const btn = $('refresh'); btn.classList.add('spin');
  try {
    state = await api('/api/state');
    render();
    for (const l of state.launches) {
      if (!['remote', 'error', 'closed'].includes(l.status)) poll(l.id);
      else if (l.status === 'remote' && l.autopilot) watchPilot(l.id);
    }
  } catch (e) {
    if (e.message === 'offline') {
      setPc('PC fuera de alcance · ¿Tailscale activo?', 'off');
      if (native && native.offline) native.offline();
    } else if (e.message !== '401') setPc(e.message, 'off');
  } finally { btn.classList.remove('spin'); }
}

// ── Nuevo chat
let newAccount = null, newModel = '';
const NEW_FOLDER = '__new__';
function openNew() {
  if (!state) return;
  const sel = $('new-folder'); sel.replaceChildren();
  sel.append(h('option', { value: NEW_FOLDER }, '+ Carpeta nueva en Documentos'));
  for (const f of state.folders || []) sel.append(h('option', { value: f.path, 'data-git': f.git ? '1' : '' }, f.name + (f.git ? '  · git' : '')));
  sel.value = (state.folders && state.folders[1]) ? state.folders[1].path : NEW_FOLDER;
  newAccount = state.accounts.slice().sort((x, y) => (pctOf(x.fiveHour) || 0) - (pctOf(y.fiveHour) || 0))[0] || null;
  newModel = '';
  $('new-branch').value = ''; $('new-prompt').value = ''; $('new-folder-name').value = '';
  renderNew();
  $('new-sheet').hidden = false;
}
function renderNew() {
  const sel = $('new-folder');
  const isNew = sel.value === NEW_FOLDER;
  const opt = sel.selectedOptions[0];
  const git = isNew ? $('new-git').checked : !!(opt && opt.dataset.git);
  $('new-folder-name').hidden = !isNew;
  $('new-git-wrap').hidden = !isNew;
  $('new-branch-wrap').hidden = !git;

  const box = $('new-accounts'); box.replaceChildren();
  for (const a of state.accounts) {
    const p5 = pctOf(a.fiveHour), p7 = pctOf(a.sevenDay), on = newAccount && newAccount.id === a.id;
    box.append(h('label', { class: 'option' + (on ? ' sel' : '') },
      h('input', { type: 'radio', name: 'new-acct', checked: on, onchange: () => { newAccount = a; renderNew(); } }),
      h('span', { class: 'radio' }),
      h('div', { class: 'avatar', style: 'background:' + accent(a.id) }, initials(a.label)),
      h('div', { class: 'grow' }, h('div', { class: 'name' }, a.label),
        h('div', { class: 'mini' }, '5h ' + (p5 == null ? '—' : Math.round(p5) + '%') + ' · sem ' + (p7 == null ? '—' : Math.round(p7) + '%')))));
  }
  const chips = $('new-models'); chips.replaceChildren();
  for (const m of [''].concat(state.models || [])) {
    chips.append(h('button', { class: 'chip' + (newModel === m ? ' sel' : ''), onclick: () => { newModel = m; renderNew(); } }, m ? m.toUpperCase() : 'PREDETERMINADO'));
  }
}
async function createNew() {
  if (!newAccount) return;
  const sel = $('new-folder'), isNew = sel.value === NEW_FOLDER;
  if (isNew && !$('new-folder-name').value.trim()) { toast('Ponle nombre a la carpeta nueva'); $('new-folder-name').focus(); return; }
  const btn = $('new-go'); btn.disabled = true;
  try {
    const gitOn = isNew ? $('new-git').checked : !!(sel.selectedOptions[0] && sel.selectedOptions[0].dataset.git);
    const l = await api('/api/new', { method: 'POST', body: {
      accountId: newAccount.id,
      folder: isNew ? null : sel.value,
      newFolder: isNew ? $('new-folder-name').value.trim() : null,
      gitInit: isNew && $('new-git').checked,
      branch: gitOn ? $('new-branch').value.trim() || null : null,
      model: newModel || null,
      prompt: $('new-prompt').value,
      autopilot: $('new-autopilot').checked,
    } });
    $('new-sheet').hidden = true;
    toast('Creando el chat en la PC…');
    state.launches.unshift(l);
    render();
    poll(l.id);
    window.scrollTo({ top: 0, behavior: 'smooth' });
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
  finally { btn.disabled = false; }
}
$('new-chat').addEventListener('click', openNew);
$('new-folder').addEventListener('change', renderNew);
$('new-git').addEventListener('change', renderNew);
$('new-cancel').addEventListener('click', () => { $('new-sheet').hidden = true; });
$('new-go').addEventListener('click', createNew);
$('new-sheet').addEventListener('click', (e) => { if (e.target === $('new-sheet')) $('new-sheet').hidden = true; });

// ── Eventos
$('refresh').addEventListener('click', load);
$('search').addEventListener('input', () => { shown = PAGE; if (state) renderChats(); });
$('sheet-cancel').addEventListener('click', closeSheet);
$('sheet-go').addEventListener('click', startRemote);
$('sheet').addEventListener('click', (e) => { if (e.target === $('sheet')) closeSheet(); });
document.addEventListener('keydown', (e) => { if (e.key !== 'Escape') return; if (!$('sheet').hidden) closeSheet(); $('new-sheet').hidden = true; });
$('pair-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const v = $('pair-key').value.trim();
  if (v) { localStorage.setItem(KEY, v); load(); }
});
document.addEventListener('visibilitychange', () => { if (!document.hidden) load(); });
setInterval(() => { if (!document.hidden && key()) load(); }, 15000);
window.relevoReload = load; // la app Android lo llama al volver a primer plano

load();
