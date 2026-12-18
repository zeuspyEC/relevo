'use strict';
// Claude Remoto: app del celular. Habla solo con el servidor de la bandeja en tu PC.

const KEY = 'claudeRemoto.key';
const $ = (id) => document.getElementById(id);
let state = null;
let current = null;      // conversación abierta en la hoja
let chosenAccount = null;
let polling = new Set();

// ── Emparejamiento: la clave llega en el QR como #k=...
(function readKeyFromHash() {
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
  const res = await fetch(path, opts);
  if (res.status === 401) { localStorage.removeItem(KEY); showPair('La clave ya no es válida. Vuelve a escanear el QR.'); throw new Error('401'); }
  if (res.status === 429) throw new Error('Demasiados intentos fallidos. Espera 15 minutos.');
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || ('Error ' + res.status));
  return data;
}

// ── Utilidades de interfaz
function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = v;
    else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const c of children.flat()) if (c != null && c !== false) el.append(c.nodeType ? c : String(c));
  return el;
}

function ago(ms) {
  const s = (Date.now() - ms) / 1000;
  if (s < 60) return 'hace unos segundos';
  if (s < 3600) return 'hace ' + Math.floor(s / 60) + ' min';
  if (s < 86400) return 'hace ' + Math.floor(s / 3600) + ' h';
  return 'hace ' + Math.floor(s / 86400) + ' d';
}

function when(ms) {
  const d = new Date(ms), now = new Date();
  const hm = d.toLocaleTimeString('es', { hour: '2-digit', minute: '2-digit' });
  const tomorrow = new Date(now); tomorrow.setDate(now.getDate() + 1);
  if (d.toDateString() === now.toDateString()) return 'hoy ' + hm;
  if (d.toDateString() === tomorrow.toDateString()) return 'mañana ' + hm;
  return d.toLocaleDateString('es', { weekday: 'short', day: 'numeric' }) + ' ' + hm;
}

function short(label) { return label && label.includes('@') ? label.slice(0, label.indexOf('@')) : (label || '—'); }

function toast(msg) {
  const t = $('toast');
  t.textContent = msg; t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => { t.hidden = true; }, 3500);
}

function bar(title, w) {
  const pct = w && w.pct != null ? w.pct : null;
  const cls = pct == null ? '' : pct >= 90 ? 'bad' : pct >= 70 ? 'warn' : '';
  const detail = pct == null ? 'sin dato' : Math.round(pct) + '%' + (w.resetsAt ? ' · reinicia ' + when(w.resetsAt) : '');
  return h('div', { class: 'bar' },
    h('div', { class: 'bar-label' }, h('span', {}, title), h('b', {}, detail)),
    h('div', { class: 'track' }, h('div', { class: 'fill ' + cls, style: 'width:' + Math.min(100, pct || 0) + '%' })));
}

// ── Vistas
function showPair(msg) {
  $('pair').hidden = false; $('main').hidden = true;
  $('pc').textContent = msg || 'Sin emparejar';
}

function render() {
  if (!state) return;
  $('pair').hidden = true; $('main').hidden = false;
  $('pc').textContent = 'PC: ' + state.pc;
  $('error').hidden = !state.error; $('error').textContent = state.error || '';

  const acc = $('accounts'); acc.replaceChildren();
  for (const a of state.accounts) {
    acc.append(h('div', { class: 'card' },
      h('div', { class: 'card-head' },
        h('div', { class: 'name' }, a.label),
        a.active ? h('span', { class: 'badge' }, 'En uso')
                 : h('button', { onclick: () => selectAccount(a) }, 'Usar esta')),
      h('p', { class: 'muted' }, (a.isSystem ? 'Sesión de Windows' : 'Perfil de Orca') + (a.updatedAt ? ' · dato ' + ago(a.updatedAt) : '')),
      a.fiveHour || a.sevenDay ? [bar('Sesión de 5 horas', a.fiveHour), bar('Semanal', a.sevenDay)]
                               : h('p', { class: 'muted' }, 'Sin datos todavía.')));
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
  const chats = state.chats.filter(c => !q || c.title.toLowerCase().includes(q) || (c.folder || '').toLowerCase().includes(q));
  if (chats.length === 0) { list.append(h('div', { class: 'empty' }, q ? 'Sin resultados.' : 'No hay conversaciones.')); return; }
  for (const c of chats) {
    const owner = state.accounts.find(a => a.id === c.ownerId);
    list.append(h('button', { class: 'chat', onclick: () => openSheet(c) },
      h('div', { class: 't' }, c.title),
      h('div', { class: 'm' },
        c.activeNow ? h('span', { class: 'dot' }) : null,
        h('span', {}, [c.activeNow ? 'activa ahora' : null, c.folder, owner ? short(owner.label) : 'otra cuenta', c.activeNow ? null : ago(c.lastActivity)]
          .filter(Boolean).join(' · ')))));
  }
}

const STEPS = { starting: 1, 'trust-needed': 1, 'copy-needed': 1, copying: 2, ready: 3, remote: 4, closed: 0, error: 0 };
const TEXT = {
  starting: 'Abriendo Claude Code en la PC…',
  copying: 'Copiando la conversación a la cuenta…',
  ready: 'Conversación cargada, activando Remote Control…',
  remote: 'Remote Control activo.',
  'copy-needed': 'Claude pide confirmar la copia en la PC.',
  'trust-needed': 'Claude pide confiar en la carpeta en la PC.',
  closed: 'La consola se cerró.',
  error: 'Algo falló.',
};

function launchCard(l) {
  const n = STEPS[l.status] || 0;
  const failed = l.status === 'error' || l.status === 'closed';
  return h('div', { class: 'card launch', id: 'launch-' + l.id },
    h('div', { class: 'card-head' },
      h('div', { class: 'name' }, l.title),
      l.status === 'remote' ? h('span', { class: 'badge' }, 'Remoto') : h('span', { class: 'badge live' }, failed ? 'Detenido' : 'En curso')),
    h('p', { class: 'muted' }, short(l.account) + ' · ' + ago(l.startedAt)),
    h('div', { class: 'steps' }, [1, 2, 3, 4].map(i => h('span', { class: failed ? 'err' : (i <= n ? 'on' : '') }))),
    h('div', { class: 'status' }, l.detail || TEXT[l.status] || l.status),
    l.link ? h('div', { class: 'actions' },
      h('a', { class: 'primary', href: l.link, target: '_blank', rel: 'noopener' }, 'Abrir en Claude'),
      h('button', { onclick: () => copy(l.link) }, 'Copiar enlace')) : null);
}

async function copy(text) {
  try { await navigator.clipboard.writeText(text); toast('Enlace copiado'); }
  catch { prompt('Copia el enlace:', text); }
}

// ── Hoja para retomar una conversación
function openSheet(chat) {
  current = chat;
  const owner = state.accounts.find(a => a.id === chat.ownerId);
  const usable = (a) => !(a.fiveHour && a.fiveHour.pct >= 100) && !(a.sevenDay && a.sevenDay.pct >= 100);
  // Por defecto: la cuenta dueña si aún tiene cupo (no hace falta copiar); si no, la que tenga más margen.
  chosenAccount = owner && usable(owner) ? owner
    : state.accounts.slice().sort((x, y) => ((x.fiveHour && x.fiveHour.pct) || 0) - ((y.fiveHour && y.fiveHour.pct) || 0))[0];

  $('sheet-title').textContent = chat.title;
  $('sheet-sub').textContent = chat.folder + ' · ' + (owner ? 'creada con ' + short(owner.label) : 'cuenta desconocida') + ' · ' + ago(chat.lastActivity);
  renderSheetAccounts();
  $('sheet').hidden = false;
}

function renderSheetAccounts() {
  const box = $('sheet-accounts'); box.replaceChildren();
  for (const a of state.accounts) {
    const pct = a.fiveHour && a.fiveHour.pct != null ? Math.round(a.fiveHour.pct) + '% (5 h)' : 'sin dato';
    const full = (a.fiveHour && a.fiveHour.pct >= 100) || (a.sevenDay && a.sevenDay.pct >= 100);
    box.append(h('label', { class: 'option' + (chosenAccount && chosenAccount.id === a.id ? ' sel' : '') },
      h('input', { type: 'radio', name: 'acct', checked: chosenAccount && chosenAccount.id === a.id, onchange: () => { chosenAccount = a; renderSheetAccounts(); } }),
      h('div', { class: 'grow' },
        h('div', { class: 'name' }, a.label),
        h('div', { class: 'muted' }, pct + (full ? ' · límite alcanzado' : '') + (current.ownerId === a.id ? ' · dueña' : '')))));
  }
  const needsCopy = !chosenAccount || current.ownerId !== chosenAccount.id;
  $('sheet-copy').hidden = !needsCopy;
  const warn = $('sheet-warn');
  warn.hidden = !current.activeNow;
  warn.textContent = current.activeNow ? 'Esta conversación tuvo actividad hace menos de 2 minutos: puede que siga abierta en otra ventana de la PC.' : '';
}

function closeSheet() { $('sheet').hidden = true; current = null; }

async function startRemote() {
  if (!current || !chosenAccount) return;
  const btn = $('sheet-go'); btn.disabled = true;
  try {
    const needsCopy = current.ownerId !== chosenAccount.id;
    const l = await api('/api/resume', {
      method: 'POST',
      body: { sessionId: current.sessionId, accountId: chosenAccount.id, allowCopy: needsCopy && $('allow-copy').checked, allowTrust: $('allow-trust').checked },
    });
    closeSheet();
    toast('Abriendo en la PC…');
    state.launches.unshift(l);
    render();
    poll(l.id);
    window.scrollTo({ top: 0, behavior: 'smooth' });
  } catch (e) { if (e.message !== '401') toast(e.message); }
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
      if (l.status === 'remote') { toast('Listo: pulsa «Abrir en Claude»'); polling.delete(id); return; }
      if (l.status === 'error' || l.status === 'closed') { polling.delete(id); return; }
    } catch (e) { /* reintenta */ }
    setTimeout(tick, 1500);
  };
  tick();
}

async function selectAccount(a) {
  try {
    await api('/api/select', { method: 'POST', body: { accountId: a.id } });
    toast('Cuenta en uso: ' + short(a.label));
    await load();
  } catch (e) { if (e.message !== '401') toast(e.message); }
}

async function load() {
  if (!key()) { showPair(); return; }
  const btn = $('refresh'); btn.classList.add('spin');
  try {
    state = await api('/api/state');
    render();
    for (const l of state.launches) if (!['remote', 'error', 'closed'].includes(l.status)) poll(l.id);
  } catch (e) {
    if (e.message !== '401') $('pc').textContent = 'Sin conexión con la PC: ' + e.message;
  } finally { btn.classList.remove('spin'); }
}

// ── Eventos
$('refresh').addEventListener('click', load);
$('search').addEventListener('input', () => state && renderChats());
$('sheet-cancel').addEventListener('click', closeSheet);
$('sheet-go').addEventListener('click', startRemote);
$('sheet').addEventListener('click', (e) => { if (e.target === $('sheet')) closeSheet(); });
$('pair-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const v = $('pair-key').value.trim();
  if (v) { localStorage.setItem(KEY, v); load(); }
});
document.addEventListener('visibilitychange', () => { if (!document.hidden) load(); });
setInterval(() => { if (!document.hidden && key()) load(); }, 15000);

load();
