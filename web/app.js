'use strict';
// Relevo: app del celular. Habla solo con el servidor de la bandeja en tu PC (por Tailscale).

const KEY = 'relevo.key';
const OLD_KEY = 'claudeRemoto.key';
const $ = (id) => document.getElementById(id);
const native = window.RelevoNative || null;          // puente de la app Android, si existe
const deskBridge = window.ipc && window.ipc.postMessage ? window.ipc : null; // panel de la bandeja (WebView2)
const inApp = !!native || /RelevoApp/.test(navigator.userAgent);
const ACCENTS = ['#38E1FF', '#7C8CFF', '#EAF6FF', '#FFB547'];
const PAGE = 25;

let state = null;
let current = null;      // conversación abierta en la hoja
let chosenAccount = null;
let shown = PAGE;
let pageVersion = null;  // versión de Relevo que sirvió esta página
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
  const timer = setTimeout(() => ctrl.abort(), opts.timeout || 12000);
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

// ── Secciones: la pantalla es fija y solo se desplaza #app. Cada sección recuerda por dónde ibas.
const scroller = $('app');
const VIEWS = ['inicio', 'chats', 'proyectos'];
const scrollOf = {};
let view = VIEWS.includes(localStorage.getItem('relevo.view')) ? localStorage.getItem('relevo.view') : 'inicio';
function showView(v, top) {
  if (v !== view) scrollOf[view] = scroller.scrollTop;
  const moved = v !== view; view = v;
  localStorage.setItem('relevo.view', v);
  for (const x of VIEWS) $('view-' + x).hidden = x !== v;
  for (const b of document.querySelectorAll('.tabs button')) {
    b.classList.toggle('on', b.dataset.view === v);
    if (b.dataset.view === v) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current');
  }
  if (top) scroller.scrollTop = 0; else if (moved) scroller.scrollTop = scrollOf[v] || 0;
}
for (const b of document.querySelectorAll('.tabs button')) b.addEventListener('click', () => showView(b.dataset.view, b.dataset.view === view));
showView(view);
// Botón Atrás de Android: cierra la hoja abierta o vuelve a Inicio. Devuelve 1 si hizo algo.
window.relevoBack = () => {
  const open = document.querySelectorAll('.sheet:not([hidden])');
  if (open.length) { open.forEach(s => { s.hidden = true; }); return 1; }
  if (!$('main').hidden && view !== 'inicio') { showView('inicio'); return 1; }
  return 0;
};

// Solo se redibuja lo que cambió: redibujar todo cada 15 s hacía saltar la pantalla y perdía toques.
const painted = {};
function changed(what, ...data) {
  const s = JSON.stringify(data);
  if (painted[what] === s) return false;
  painted[what] = s; return true;
}
const minute = () => Math.floor(Date.now() / 60000); // los «hace 3 min» se ponen al día una vez por minuto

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
  $('pair').hidden = false; $('main').hidden = true; $('tabs').hidden = true;
  setPc(msg || 'Sin emparejar', 'off');
}

function render() {
  if (!state) return;
  $('pair').hidden = true; $('main').hidden = false; $('tabs').hidden = false;
  setPc('v' + state.version + ' · ' + state.pc, 'on');
  $('error').hidden = !state.error; $('error').textContent = state.error || '';
  $('get-app').hidden = inApp || !state.apk || state.desk;
  document.body.classList.toggle('desk', !!state.desk);
  if (state.desk) loadDesk(); else $('desk-wrap').hidden = true;

  const acc = $('accounts');
  if (changed('accounts', state.accounts, minute())) { acc.replaceChildren(); for (const a of state.accounts) {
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
        : h('div', { class: 'nodata' }, 'Sin datos todavía: abre Claude Code con esta cuenta.'),
      paceRow(a.pace)));
  } }
  renderQueue();

  const lw = $('launches-wrap'), ll = $('launches');
  lw.hidden = state.launches.length === 0;
  if (!typingIn(ll)) { ll.replaceChildren(); for (const l of state.launches) ll.append(launchCard(l)); }

  $('tab-alert').hidden = !(state.launches.some(l => ['permission', 'decision', 'stuck'].includes(l.pilot)) || (state.queue || []).some(t => ['attention', 'decision'].includes(t.status)));

  if (changed('chats', state.chats, state.accounts.map(a => [a.id, a.label]), minute())) { renderChats(); renderRecent(); }
}

// ── Ritmo: con qué velocidad se está gastando cada ventana y cuándo llegaría al límite
function paceRow(p) {
  if (!p) return null;
  // Lo semanal manda; la ventana de 5 h solo se muestra si está por agotarse antes de reiniciarse.
  const w = p.sevenDay, f = p.fiveHour;
  const pick = f && (f.level === 'over' || f.level === 'full') && !(w && (w.level === 'over' || w.level === 'full')) ? ['5 H', f] : w ? ['SEMANA', w] : f ? ['5 H', f] : null;
  if (!pick) return null;
  const [name, x] = pick;
  return h('div', { class: 'pace ' + x.level },
    h('span', { class: 'pace-k' }, 'RITMO · ' + name),
    h('span', { class: 'pace-t' }, x.message));
}

// ── Cola de tareas
const QSTATUS = {
  pending: 'EN COLA', running: 'EN EJECUCIÓN', verifying: 'EJECUTANDO PRUEBAS', fixing: 'CORRIGIENDO ERRORES',
  verified: 'VERIFICADA', attention: 'REQUIERE REVISIÓN', failed: 'FALLIDA', cancelled: 'CANCELADA', done: 'TERMINADA · SIN VERIFICAR',
};
const CHECK_ICON = { passed: '✓', failed: '✗', timeout: '⏱', error: '!' };
function fmtMs(ms) { return ms < 1000 ? ms + ' ms' : ms < 60000 ? (ms / 1000).toFixed(1) + ' s' : Math.round(ms / 60000) + ' min'; }
// Resultado de la verificación: qué se ejecutó, qué pasó y qué falló (con la salida).
// Lo que Claude te pregunta, a la vista, y la respuesta desde aquí mismo (sin abrir la app de Claude).
function decisionBox(t) { return t.launch ? replyBox(t.launch) : null; }
const drafts = {};
function replyBox(l) {
  const asks = l.pilot === 'decision' || l.pilot === 'permission' || l.pilot === 'stuck';
  // Detenido por el máximo: no hay pregunta de Claude, basta con subirlo.
  if (!asks || !l.canReply || (l.pilot === 'stuck' && l.nudges >= l.maxNudges)) return null;
  const m = (l.pilotNote || '').match(/«([\s\S]*)»/);
  const full = (l.question || (m ? m[1] : l.pilotNote) || '').replace(/^●\s*/, '');
  // Pregunta breve: la frase con «?» (o el comienzo); el resto, plegado.
  // La última pregunta (donde Claude pide la decisión); si no hay «?», su última frase.
  const sentences = full.replace(/\n\s*\d+[.)]\s[^\n]*/g, ' ').split(/(?<=[.?!])\s+|\n+/).map(x => x.trim()).filter(Boolean);
  const q = [...sentences].reverse().find(x => x.includes('?')) || sentences[sentences.length - 1] || full;
  const brief = l.pilot === 'permission' ? 'Claude pide permiso para una acción delicada.' : (q.length > 220 ? q.slice(0, 220) + '…' : q);
  const opts = l.options || [];
  const sugg = l.suggestions || [];
  const parts = [h('span', { class: 'qask-k' }, l.pilot === 'permission' ? 'Claude pide permiso' : 'Claude pregunta'), h('p', {}, brief)];
  if (full.length > brief.length + 20) parts.push(h('details', { class: 'qask-full' }, h('summary', {}, 'Ver completa'), h('div', {}, full)));
  // Solo se marca como recomendada la que Claude recomienda de verdad.
  const best = (list) => list.findIndex(o => /recomend/i.test(o));
  if (opts.length) {
    // Menú en pantalla: un toque elige esa opción.
    const b = best(opts);
    parts.push(h('div', { class: 'qask-opts' }, opts.map((o, i) => h('button', {
      class: 'qopt' + (i === b ? ' first' : ''),
      onclick: () => { if (l.pilot !== 'permission' || confirm('¿Elegir «' + o + '»?')) sendReply(l, { option: o }); },
    }, o))));
  } else {
    // Recomendaciones de Claude (de su propio texto) y, debajo, tu respuesta libre.
    const list = sugg.length ? sugg : ['Sí, adelante', 'No, déjalo así'];
    const b = sugg.length ? best(sugg) : -1;
    parts.push(h('div', { class: 'qask-opts' }, list.map((o, i) => h('button', {
      class: 'qopt' + (i === b ? ' first' : ''), onclick: () => sendReply(l, { text: o }) }, i === b ? o.replace(/\s*\((recomendad[oa]|recommended)\)/i, '') : o))));
    const ta = h('textarea', { class: 'qask-input', rows: 2, placeholder: 'O escribe tu respuesta…', 'aria-label': 'Respuesta para Claude', 'data-k': l.id,
      oninput: (e) => { drafts[l.id] = e.target.value; },
      onkeydown: (e) => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); send(); } } });
    ta.value = drafts[l.id] || '';
    const send = () => { const v = (drafts[l.id] || '').trim(); if (v) sendReply(l, { text: v }); else ta.focus(); };
    parts.push(h('div', { class: 'qask-send' }, ta, h('button', { class: 'qask-go', onclick: send, 'aria-label': 'Enviar respuesta' }, 'Enviar')));
  }
  return h('div', { class: 'qask', role: 'group', 'aria-label': 'Responder a Claude' }, parts);
}
async function sendReply(l, body) {
  try {
    const n = await api('/api/launch/' + l.id + '/reply', { method: 'POST', body });
    delete drafts[l.id];
    toast('Respuesta enviada a Claude');
    const i = state.launches.findIndex(x => x.id === n.id); if (i >= 0) state.launches[i] = n;
    for (const t of state.queue || []) if (t.launch && t.launch.id === n.id) t.launch = n;
    const el = document.getElementById('launch-' + n.id); if (el) el.replaceWith(launchCard(n));
    renderQueue();
    if (n.autopilot) watchPilot(n.id);
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}
// No redibujar mientras escribes una respuesta (se perdería el foco).
function typingIn(el) { const a = document.activeElement; return !!(el && a && a.classList && (a.classList.contains('qask-input') || a.classList.contains('pilot-num')) && el.contains(a)); }
function swap(el, node) { if (!typingIn(el)) el.replaceWith(node); }
function verifyBox(t) {
  const reps = t.reports || [];
  if (!reps.length) return null;
  const last = reps[reps.length - 1];
  const failed = last.checks.filter(c => c.status !== 'passed').length;
  const rounds = reps.map(r => { const f = r.checks.filter(c => c.status !== 'passed').length; return 'R' + r.round + (f ? ' ✗' + f : ' ✓'); }).join(' → ');
  const changes = last.changedFiles + ' archivo' + (last.changedFiles === 1 ? '' : 's') + ' cambiado' + (last.changedFiles === 1 ? '' : 's') + (last.newCommits ? ' · ' + last.newCommits + ' commit' + (last.newCommits === 1 ? '' : 's') : '');
  return h('details', { class: 'vbox' + (failed ? ' bad' : ' ok') },
    h('summary', {},
      h('span', { class: 'vsum' }, failed ? failed + ' de ' + last.checks.length + ' fallaron' : 'Pasaron ' + last.checks.length + ' de ' + last.checks.length),
      h('span', { class: 'vrounds' }, rounds + (t.maxFixes ? ' · correcciones ' + t.fixes + '/' + t.maxFixes : ''))),
    h('div', { class: 'vmeta' }, changes),
    last.checks.map(c => h('details', { class: 'vcheck ' + c.status },
      h('summary', {},
        h('span', { class: 'vicon' }, CHECK_ICON[c.status] || '?'),
        h('span', { class: 'vname' }, c.command || c.name),
        h('span', { class: 'vtime' }, (c.code != null && c.status !== 'passed' ? 'código ' + c.code + ' · ' : '') + fmtMs(c.ms))),
      h('div', { class: 'vsrc' }, 'origen: ' + c.source),
      c.tail ? h('pre', { class: 'vtail' }, c.tail) : null)));
}
function renderQueue() {
  const q = state.queue || [];
  $('queue-wrap').hidden = q.length === 0;
  const open = q.filter(t => ['pending', 'running', 'verifying', 'fixing'].includes(t.status)).length;
  $('queue-count').textContent = open ? open + ' activa' + (open === 1 ? '' : 's') : '';
  const box = $('queue');
  if (typingIn(box)) return;
  // Conserva qué detalles estaban abiertos al refrescar.
  const wasOpen = new Set([...box.querySelectorAll('details[open]')].map(d => d.dataset.k));
  box.replaceChildren();
  for (const t of q) box.append(queueCard(t));
  for (const card of box.querySelectorAll('.qtask')) {
    card.querySelectorAll('details').forEach((d, i) => { d.dataset.k = card.dataset.id + ':' + i; if (wasOpen.has(d.dataset.k)) d.open = true; });
  }
}
function queueCard(t) {
  const meta = [short(t.account), t.folder, t.branch, t.model ? t.model.toUpperCase() : null].filter(Boolean).join(' · ');
  const link = t.launch && t.launch.link;
  const btns = [];
  if (t.status === 'pending') {
    btns.push(h('button', { class: 'btn-sm', onclick: () => queueDo(t, 'up'), 'aria-label': 'Subir en la cola' }, '↑ Subir'));
    btns.push(h('button', { class: 'btn-sm', onclick: () => queueDo(t, 'cancel') }, 'Cancelar'));
  } else if (t.status === 'running' || t.status === 'verifying' || t.status === 'fixing') {
    if (link) btns.push(h('a', { class: 'btn-sm', href: link, target: '_blank', rel: 'noopener', onclick: (e) => openExternal(e, link) }, 'Abrir en Claude'));
    btns.push(h('button', { class: 'btn-sm', onclick: () => { if (confirm('¿Cancelar la tarea? El piloto se apaga y la consola queda abierta en la PC.')) queueDo(t, 'cancel'); } }, 'Cancelar'));
  } else {
    if (link && t.status !== 'failed') btns.push(h('a', { class: 'btn-sm', href: link, target: '_blank', rel: 'noopener', onclick: (e) => openExternal(e, link) }, 'Ver en Claude'));
    if (t.status !== 'cancelled' && t.status !== 'failed') btns.push(h('button', { class: 'btn-sm', onclick: () => queueDo(t, 'verify') }, 'Verificar de nuevo'));
    btns.push(h('button', { class: 'btn-sm', onclick: () => { if (confirm('¿Repetir la tarea desde cero? Se abrirá una sesión nueva en su rama.')) queueDo(t, 'retry'); } }, 'Repetir'));
    btns.push(h('button', { class: 'btn-sm', onclick: () => queueDo(t, 'remove') }, 'Quitar'));
  }
  return h('div', { class: 'qtask ' + t.status + (t.launch && t.launch.pilot === 'decision' ? ' decision' : ''), 'data-id': t.id },
    h('div', { class: 'qhead' },
      h('span', { class: 'qstate' }, t.launch && t.launch.pilot === 'decision' && t.status !== 'verified' ? 'ESPERA TU DECISIÓN' : (QSTATUS[t.status] || t.status)),
      h('span', { class: 'qtime' }, (t.status === 'running' || t.status === 'verifying' || t.status === 'fixing') && t.startedAt ? 'desde ' + ago(t.startedAt)
        : t.finishedAt ? ago(t.finishedAt) : t.notBefore ? 'desde ' + when(t.notBefore) : ago(t.createdAt))),
    h('div', { class: 't' }, t.title),
    h('div', { class: 'meta' }, meta),
    t.note ? h('div', { class: 'qnote' }, t.note) : null,
    decisionBox(t),
    verifyBox(t),
    h('div', { class: 'qbtns' }, btns));
}
async function queueDo(t, action) {
  try {
    const r = await api('/api/queue/' + t.id + '/' + action, { method: 'POST' });
    state.queue = r.queue; renderQueue();
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}

function renderChats() {
  const q = $('search').value.trim().toLowerCase();
  const words = q.split(/\s+/).filter(Boolean);
  const list = $('chats'); list.replaceChildren();
  const all = state.chats.filter(c => {
    // Todas las palabras, en cualquier dato: título, último mensaje, ruta de la carpeta, archivo o ID.
    const text = [c.title, c.lastPrompt, c.folder, c.cwd, c.file, c.sessionId].join(' ').toLowerCase();
    return words.every(w => text.includes(w));
  });
  $('count').textContent = all.length ? String(all.length).padStart(2, '0') : '';
  if (all.length === 0) { list.append(h('div', { class: 'empty' }, q ? 'Sin resultados para «' + q + '».' : 'Aún no hay conversaciones de Claude Code en esta PC.')); return; }
  for (const c of all.slice(0, shown)) list.append(chatRow(c));
  if (all.length > shown) list.append(h('button', { class: 'ghost more', onclick: () => { shown += PAGE; renderChats(); } }, 'Ver más (' + (all.length - shown) + ')'));
}
function chatRow(c) {
  const owner = state.accounts.find(a => a.id === c.ownerId);
  return h('button', { class: 'chat', onclick: () => openSheet(c) },
      h('span', { class: 'rail', style: 'background:' + accent(c.ownerId) + ';box-shadow:0 0 8px ' + accent(c.ownerId) + '88' }),
      h('span', { class: 'body' },
        h('span', { class: 't' }, c.title),
        c.lastPrompt && c.lastPrompt !== c.title ? h('span', { class: 'last' }, c.lastPrompt) : null,
        h('span', { class: 'm' },
          c.activeNow ? h('span', { class: 'live' }, c.open ? 'abierta' : 'activa') : null,
          h('span', { class: 'folder' }, c.folder),
          h('span', {}, '· ' + (owner ? short(owner.label) : 'otra cuenta')),
          c.activeNow ? null : h('span', {}, '· ' + ago(c.lastActivity)))),
      svg('<path d="m9 6 6 6-6 6"/>', 'chev'));
}
// Los últimos chats, a un toque desde Inicio.
function renderRecent() {
  const last = state.chats.slice(0, 4);
  $('recent-wrap').hidden = last.length === 0;
  $('recent').replaceChildren(...last.map(chatRow));
}
$('recent-all').addEventListener('click', () => { $('search').value = ''; shown = PAGE; renderChats(); showView('chats', true); });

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
  background: 'Espera sus tareas', done: 'Trabajo terminado', stuck: 'Piloto en pausa', stopped: 'Piloto detenido', decision: 'Espera tu decisión',
};
function pilotRow(l) {
  const cls = l.pilot === 'permission' || l.pilot === 'stuck' || l.pilot === 'decision' ? ' alert' : l.pilot === 'done' ? ' done' : l.autopilot ? ' on' : '';
  return h('div', { class: 'pilot' + cls },
    h('div', { class: 'pilot-head' },
      h('span', { class: 'pilot-dot' }),
      h('span', { class: 'pilot-name' }, 'PILOTO'),
      h('span', { class: 'pilot-state' }, PILOT[l.pilot] || l.pilot),
      h('button', { class: 'btn-sm', onclick: () => setPilot(l, !l.autopilot) }, l.autopilot ? 'Pausar' : 'Activar')),
    l.pilot === 'stopped' ? null : maxRow(l),
    l.pilotNote && !replyBox(l) ? h('div', { class: 'pilot-note' }, l.pilotNote) : null,
    replyBox(l));
}
// Cuántas veces puede pedir continuar: se cambia en vivo, con el piloto activo o en pausa.
const NUDGES_LIMIT = 999;
const maxEdits = {};     // cambios todavía sin enviar: id → { value, timer }
function maxRow(l) {
  const low = Math.max(1, l.nudges || 0);
  const input = h('input', { class: 'pilot-num', type: 'number', inputmode: 'numeric', min: low, max: NUDGES_LIMIT, 'aria-label': 'Máximo de continuaciones',
    onfocus: (e) => e.target.select(), onchange: (e) => edit(parseInt(e.target.value, 10)),
    onkeydown: (e) => { if (e.key === 'Enter') e.target.blur(); } });
  const now = () => (maxEdits[l.id] ? maxEdits[l.id].value : l.maxNudges);
  const edit = (n) => {
    const value = Number.isFinite(n) ? Math.min(NUDGES_LIMIT, Math.max(low, n)) : now();
    input.value = value;
    if (maxEdits[l.id]) clearTimeout(maxEdits[l.id].timer);
    // Varios toques seguidos se envían juntos.
    maxEdits[l.id] = { value, timer: setTimeout(() => sendPilot(l, {}), 600) };
  };
  input.value = now();
  return h('div', { class: 'pilot-max' },
    h('span', { class: 'pilot-max-k' }, 'Continuaciones', h('b', {}, (l.nudges || 0) + ' de')),
    h('span', { class: 'stepper' },
      h('button', { type: 'button', 'aria-label': 'Una menos', onclick: () => edit(now() - 1) }, '−'), input,
      h('button', { type: 'button', 'aria-label': 'Una más', onclick: () => edit(now() + 1) }, '+')));
}
async function sendPilot(l, body) {
  const pending = maxEdits[l.id];
  if (pending) { clearTimeout(pending.timer); body.maxNudges = pending.value; }
  let n;
  try { n = await api('/api/launch/' + l.id + '/pilot', { method: 'POST', body }); }
  catch (e) {
    if (maxEdits[l.id] === pending) delete maxEdits[l.id];
    if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message);
    render();
    return null;
  }
  if (maxEdits[l.id] === pending) delete maxEdits[l.id];
  const i = state.launches.findIndex(x => x.id === n.id); if (i >= 0) state.launches[i] = n;
  const el = document.getElementById('launch-' + n.id); if (el) swap(el, launchCard(n));
  if (n.autopilot) watchPilot(n.id);
  return n;
}
async function setPilot(l, on) {
  if (await sendPilot(l, { on })) toast(on ? 'Piloto automático activado' : 'Piloto en pausa');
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
  else if (deskBridge) { e.preventDefault(); deskBridge.postMessage('open:' + url); }
}

async function copy(text, done = 'Enlace copiado') {
  if (native && native.copy) { native.copy(text); toast(done); return; }
  try { await navigator.clipboard.writeText(text); toast(done); }
  catch { prompt('Copia el texto:', text); }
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
  renderWhere(chat);
  renderSheetAccounts();
  $('sheet').hidden = false;
}

// Dónde está guardada y cómo abrirla a mano
function renderWhere(chat) {
  const size = chat.size >= 1048576 ? Math.round(chat.size / 1048576) + ' MB' : Math.max(1, Math.round(chat.size / 1024)) + ' KB';
  const item = (k, v) => h('div', { class: 'where-item' }, h('span', { class: 'k' }, k), h('span', { class: 'v' }, v));
  const cmd = 'claude --resume ' + chat.sessionId;
  $('sheet-where').open = false;
  $('where-body').replaceChildren(
    chat.lastPrompt ? item('Último mensaje', chat.lastPrompt) : '',
    item('Carpeta', chat.cwd || 'sin carpeta'),
    item('ID', chat.sessionId),
    item('Archivo · ' + size, chat.file),
    h('button', { class: 'btn-sm', onclick: () => copy(cmd, 'Comando copiado') }, 'Copiar «claude --resume»'));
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
  warn.textContent = current.open ? 'Está abierta ahora en otra ventana de la PC. Ciérrala allí antes de seguir aquí: dos ventanas a la vez mezclan la conversación.' : current.activeNow ? 'Tuvo actividad hace menos de 2 minutos: puede que siga abierta en otra ventana de la PC.' : '';
}

function closeSheet() { $('sheet').hidden = true; current = null; }

// terminal = true: solo una ventana en la PC, como `claude --resume`; si no, con Remote Control para el celular.
async function startRemote(terminal) {
  if (!current || !chosenAccount) return;
  // Relevo no se mete en una conversación que alguien puede estar usando, salvo que lo confirmes.
  const force = current.activeNow && confirm(current.open ? 'Esta conversación está abierta en otra ventana de la PC. ¿Abrirla igual?' : 'Esta conversación tuvo actividad hace menos de 2 minutos: puede que alguien la esté usando en otra ventana. ¿Abrirla igual?');
  if (current.activeNow && !force) return;
  const btns = [$('sheet-go'), $('sheet-term')]; btns.forEach(b => { b.disabled = true; });
  try {
    const needsCopy = current.ownerId !== chosenAccount.id;
    const l = await api('/api/resume', {
      method: 'POST',
      body: { sessionId: current.sessionId, accountId: chosenAccount.id, allowCopy: needsCopy && $('allow-copy').checked, allowTrust: $('allow-trust').checked, autopilot: $('autopilot').checked, maxNudges: stepValue('autopilot-max'), force, terminal },
    });
    closeSheet();
    if (terminal) { toast('Abierta en una terminal de la PC'); return; }
    toast('Abriendo en la PC…');
    state.launches.unshift(l);
    render();
    poll(l.id);
    showView('inicio', true);
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
  finally { btns.forEach(b => { b.disabled = false; }); }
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
      if (el) swap(el, launchCard(l)); else render();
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
      if (el) swap(el, launchCard(l));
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

async function load(ev) {
  if (!key()) { showPair(); return; }
  const btn = $('refresh'); if (ev) btn.classList.add('spin'); // gira solo si lo pides tú
  try {
    state = await api('/api/state');
    // Relevo se actualizó en la PC y esta página sigue siendo la anterior (la app del celular la conserva abierta
    // de fondo): se recarga, salvo que haya una hoja abierta o algo a medio escribir.
    pageVersion = pageVersion || state.version;
    const busy = document.querySelector('.sheet:not([hidden])') || /^(INPUT|TEXTAREA)$/.test((document.activeElement || {}).tagName);
    if (state.version !== pageVersion && !busy) { location.reload(); return; }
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

// ── Esta PC (solo en el panel del escritorio: la API responde únicamente a la propia PC)
let desk = null;
function sw(on, label, fn) {
  return h('button', { class: 'switch' + (on ? ' on' : ''), role: 'switch', 'aria-checked': on ? 'true' : 'false', 'aria-label': label, onclick: fn });
}
async function loadDesk() {
  try { desk = await api('/api/desk'); if (changed('desk', desk)) renderDesk(); } catch { /* sin panel de escritorio */ }
}
async function deskDo(action, body) {
  try {
    const r = await api('/api/desk/' + action, { method: 'POST', body: body || {} });
    if (r.token) { localStorage.setItem(KEY, r.token); desk = r.desk; } else desk = r;
    renderDesk();
    return r;
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Relevo no responde' : e.message); }
}
function renderDesk() {
  if (!desk) return;
  $('desk-wrap').hidden = false;
  const notice = $('desk-notice'); notice.replaceChildren();
  const missing = desk.meters.filter(m => !m.connected);
  if (desk.message) notice.append(h('div', { class: 'notice' }, h('span', { class: 'grow' }, desk.message),
    h('button', { 'aria-label': 'Descartar', onclick: () => deskDo('dismiss') }, '×')));
  else if (missing.length && !desk.demo) notice.append(h('div', { class: 'notice' },
    h('span', { class: 'grow' }, 'Conecta el medidor para ver el consumo de ' + missing.map(m => short(m.label)).join(' y ') + '.'),
    h('button', { class: 'btn-sm', onclick: () => deskDo('meter', { on: true }) }, 'Conectar')));

  const r = desk.remote;
  const remoteText = !r.on ? 'Apagado: el celular no puede entrar.'
    : r.url ? 'Activo en ' + r.url.replace('http://', '') + ' (Tailscale)'
    : (r.error || 'Esperando a Tailscale…');
  const metersOk = desk.meters.length > 0 && desk.meters.every(m => m.connected);
  const box = $('desk'); box.replaceChildren(
    h('div', { class: 'desk-card' },
      h('div', { class: 'row-set' },
        h('div', { class: 'grow' }, h('div', { class: 't' }, 'Vigilar consumo'), h('div', { class: 'd' }, 'Avisa al ' + desk.alertPercent + '% y al llegar al límite')),
        sw(desk.enabled, 'Vigilar consumo', () => deskDo('watch', { on: !desk.enabled }))),
      h('div', { class: 'row-set' },
        h('div', { class: 'grow' }, h('div', { class: 't' }, 'Acceso desde el celular'), h('div', { class: 'd' + (r.on && !r.url ? ' bad' : r.url ? ' ok' : '') }, remoteText)),
        sw(r.on, 'Acceso desde el celular', () => deskDo('remote', { on: !r.on }))),
      r.on ? h('div', { class: 'btn-row' },
        h('button', { class: 'btn-sm', disabled: !r.url, onclick: showQr }, 'Mostrar QR'),
        h('button', { class: 'btn-sm', onclick: () => { if (confirm('¿Crear una clave nueva? Los celulares emparejados tendrán que escanear el QR otra vez.')) deskDo('newkey'); } }, 'Nueva clave')) : null,
      h('div', { class: 'row-set' },
        h('div', { class: 'grow' }, h('div', { class: 't' }, 'Medidor de consumo'),
          h('div', { class: 'd' + (metersOk ? ' ok' : ' bad') }, desk.meters.length === 0 ? 'Sin cuentas todavía' :
            desk.meters.map(m => short(m.label) + (m.connected ? ' ✓' : ' ✗')).join(' · '))),
        h('button', { class: 'btn-sm', onclick: () => deskDo('meter', { on: !metersOk }) }, metersOk ? 'Desconectar' : 'Conectar')),
      h('div', { class: 'row-set' },
        h('div', { class: 'grow' }, h('div', { class: 't' }, 'Iniciar con Windows'), h('div', { class: 'd' }, 'Y reabrir Relevo si se cierra')),
        sw(desk.autostart, 'Iniciar con Windows', () => deskDo('autostart', { on: !desk.autostart })))),
    h('div', { class: 'desk-foot' },
      h('span', { class: 'grow' }, 'Relevo ' + desk.version + ' · hecho en Rust'),
      h('button', { class: 'btn-sm', onclick: () => deskDo('log') }, 'Registro'),
      h('button', { class: 'btn-sm', onclick: () => { if (confirm('¿Cerrar Relevo? El celular dejará de tener acceso.')) deskDo('exit'); } }, 'Salir')));
}
async function showQr() {
  try {
    const q = await api('/api/desk/qr');
    $('qr-box').innerHTML = q.svg;
    $('qr-url').textContent = q.url + '/relevo.apk';
    $('qr-sheet').hidden = false;
  } catch (e) { if (e.message !== '401') toast(e.message); }
}
$('qr-close').addEventListener('click', () => { $('qr-sheet').hidden = true; });
$('qr-sheet').addEventListener('click', (e) => { if (e.target === $('qr-sheet')) $('qr-sheet').hidden = true; });
$('close-panel').addEventListener('click', () => { if (deskBridge) deskBridge.postMessage('hide'); });
scroller.addEventListener('scroll', () => { document.querySelector('.top').classList.toggle('scrolled', scroller.scrollTop > 4); }, { passive: true });

// ── Nuevo chat
let newAccount = null, newModel = '';
const NEW_FOLDER = '__new__';
function openNew(folder) {
  if (!state) return;
  const sel = $('new-folder'); sel.replaceChildren();
  sel.append(h('option', { value: NEW_FOLDER }, '+ Carpeta nueva en Documentos'));
  for (const f of state.folders || []) sel.append(h('option', { value: f.path, 'data-git': f.git ? '1' : '' }, f.name + (f.git ? '  · git' : '')));
  sel.value = (state.folders && state.folders[1]) ? state.folders[1].path : NEW_FOLDER;
  if (typeof folder === 'string' && [...sel.options].some(o => o.value.toLowerCase() === folder.toLowerCase())) sel.value = [...sel.options].find(o => o.value.toLowerCase() === folder.toLowerCase()).value;
  newAccount = state.accounts.slice().sort((x, y) => (pctOf(x.fiveHour) || 0) - (pctOf(y.fiveHour) || 0))[0] || null;
  newModel = '';
  $('new-branch').value = ''; $('new-prompt').value = ''; $('new-folder-name').value = ''; $('new-after-reset').checked = false;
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
function newBody() {
  const sel = $('new-folder'), isNew = sel.value === NEW_FOLDER;
  if (isNew && !$('new-folder-name').value.trim()) { toast('Ponle nombre a la carpeta nueva'); $('new-folder-name').focus(); return null; }
  const gitOn = isNew ? $('new-git').checked : !!(sel.selectedOptions[0] && sel.selectedOptions[0].dataset.git);
  return {
    accountId: newAccount.id,
    folder: isNew ? null : sel.value,
    newFolder: isNew ? $('new-folder-name').value.trim() : null,
    gitInit: isNew && $('new-git').checked,
    branch: gitOn ? $('new-branch').value.trim() || null : null,
    model: newModel || null,
    prompt: $('new-prompt').value,
    autopilot: $('new-autopilot').checked,
    maxNudges: stepValue('new-autopilot-max'),
    afterReset: $('new-after-reset').checked,
  };
}
async function queueNew() {
  if (!newAccount) return;
  const body = newBody(); if (!body) return;
  if (body.prompt.trim().length < 3) { toast('Escribe qué tiene que hacer la tarea'); $('new-prompt').focus(); return; }
  const btn = $('new-queue'); btn.disabled = true;
  try {
    const t = await api('/api/queue', { method: 'POST', body });
    $('new-sheet').hidden = true;
    toast('Tarea en cola' + (t.branch ? ' (rama ' + t.branch + ')' : ''));
    state.queue = [t].concat((state.queue || []).filter(x => x.id !== t.id));
    renderQueue();
    showView('inicio'); $('queue-wrap').scrollIntoView({ behavior: 'smooth', block: 'start' });
    setTimeout(load, 1500);
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
  finally { btn.disabled = false; }
}
async function createNew() {
  if (!newAccount) return;
  const body = newBody(); if (!body) return;
  const btn = $('new-go'); btn.disabled = true;
  try {
    const l = await api('/api/new', { method: 'POST', body });
    $('new-sheet').hidden = true;
    toast('Creando el chat en la PC…');
    state.launches.unshift(l);
    render();
    poll(l.id);
    showView('inicio', true);
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
  finally { btn.disabled = false; }
}
$('new-chat').addEventListener('click', () => openNew());
$('new-folder').addEventListener('change', renderNew);
$('new-git').addEventListener('change', renderNew);
$('new-cancel').addEventListener('click', () => { $('new-sheet').hidden = true; });
$('new-go').addEventListener('click', createNew);
$('new-queue').addEventListener('click', queueNew);
$('new-sheet').addEventListener('click', (e) => { if (e.target === $('new-sheet')) $('new-sheet').hidden = true; });

// ── Eventos
function stepValue(id, by = 0) { return Math.min(NUDGES_LIMIT, Math.max(1, (parseInt($(id).value, 10) || 12) + by)); }
for (const b of document.querySelectorAll('[data-step]')) b.addEventListener('click', () => { $(b.dataset.for).value = stepValue(b.dataset.for, Number(b.dataset.step)); });
$('refresh').addEventListener('click', load);
$('search').addEventListener('input', () => { shown = PAGE; if (state) renderChats(); });
$('sheet-cancel').addEventListener('click', closeSheet);
$('sheet-go').addEventListener('click', () => startRemote(false));
$('sheet-term').addEventListener('click', () => startRemote(true));
$('sheet').addEventListener('click', (e) => { if (e.target === $('sheet')) closeSheet(); });
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  const open = ['sheet', 'new-sheet', 'qr-sheet'].some(id => !$(id).hidden);
  if (!$('sheet').hidden) closeSheet();
  $('new-sheet').hidden = true; $('qr-sheet').hidden = true;
  if (!open && deskBridge) deskBridge.postMessage('hide');
});
$('pair-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const v = $('pair-key').value.trim();
  if (v) { localStorage.setItem(KEY, v); load(); loadProjects(false); }
});
document.addEventListener('visibilitychange', () => { if (!document.hidden) load(); });
setInterval(() => { if (!document.hidden && key()) load(); }, 15000);
// ───── Proyectos: tus repos de Documentos y de GitHub ─────
let projects = null, ptab = 'local', pshown = 6, ploading = false;
const SYNC = {
  'al-dia': ['Al día con GitHub', 'ok'], 'atrasado': ['Hay cambios nuevos en GitHub', 'warn'],
  'atrasado-con-cambios': ['GitHub tiene cambios nuevos y tú, cambios sin guardar', 'warn'],
  'sin-subir': ['Tienes commits sin subir', 'info'], 'divergente': ['Tu rama y GitHub se separaron', 'bad'], 'sin-remoto': ['Solo en esta PC', 'dim'],
};
async function loadProjects(force) {
  if (ploading) return; ploading = true;
  const btn = $('proj-refresh'); btn.disabled = true; btn.textContent = 'Revisando…';
  try {
    projects = await api('/api/projects' + (force ? '?refresh=1' : ''), { timeout: 30000 }); if (changed('projects', { ...projects, checking: 0 }, minute())) renderProjects();
    // Mientras la PC consulta GitHub (git fetch en segundo plano), se vuelve a pedir la lista.
    if (projects.checking) setTimeout(() => loadProjects(false), 4000);
  }
  catch (e) { if (e.message !== '401') $('projects').replaceChildren(h('div', { class: 'empty' }, 'No pude leer los proyectos: ' + e.message)); }
  finally { ploading = false; btn.disabled = false; btn.textContent = projects && projects.checking ? 'Comparando…' : 'Revisar GitHub'; }
}
function setTab(t) {
  ptab = t; pshown = 6;
  for (const x of ['local', 'github']) { const b = $('ptab-' + x); b.classList.toggle('on', x === t); b.setAttribute('aria-selected', String(x === t)); }
  renderProjects();
}
function renderProjects() {
  const box = $('projects'); if (!projects) return;
  const loc = projects.local || [], gh = projects.github || [];
  $('proj-count').textContent = loc.length ? String(loc.length).padStart(2, '0') : '';
  $('ptab-github').textContent = 'En GitHub' + (gh.length ? ' · ' + gh.length : '');
  $('ptab-local').textContent = 'En esta PC' + (loc.length ? ' · ' + loc.length : '');
  box.replaceChildren();
  const list = ptab === 'local' ? loc : gh;
  if (ptab === 'github' && projects.githubError) box.append(h('div', { class: 'empty' }, projects.githubError));
  if (!list.length) { hiddenRow(box); if (!(ptab === 'github' && projects.githubError)) box.append(h('div', { class: 'empty' }, ptab === 'local' ? 'No hay repositorios git en Documentos.' : 'No hay repositorios en tu GitHub.')); return; }
  for (const p of list.slice(0, pshown)) box.append(ptab === 'local' ? localCard(p) : githubCard(p));
  if (list.length > pshown) box.append(h('button', { class: 'ghost more', onclick: () => { pshown += 10; renderProjects(); } }, 'Ver más (' + (list.length - pshown) + ')'));
  hiddenRow(box);
}
function localCard(p) {
  let [label, tone] = SYNC[p.sync] || ['', 'dim'];
  const n = (k, w) => k + ' commit' + (k === 1 ? '' : 's') + ' ' + w;
  if (p.sync === 'atrasado' || p.sync === 'atrasado-con-cambios') label = 'GitHub tiene ' + n(p.behind, p.behind === 1 ? 'nuevo' : 'nuevos');
  if (p.sync === 'sin-subir') label = n(p.ahead, 'sin subir');
  if (p.sync === 'divergente') label = n(p.ahead, 'tuyos') + ' y ' + n(p.behind, 'de GitHub') + ': se separaron';
  const btns = [h('button', { class: 'btn-sm primary-sm', onclick: () => openNew(p.path) }, 'Nuevo chat')];
  if (p.sync === 'atrasado') btns.unshift(h('button', { class: 'btn-sm warn-sm', onclick: () => updateProject(p) }, 'Actualizar'));
  if (p.chats) btns.push(h('button', { class: 'btn-sm', onclick: () => { $('search').value = p.name; shown = PAGE; renderChats(); showView('chats', true); } }, p.chats + (p.chats === 1 ? ' conversación' : ' conversaciones')));
  if (p.github) { const url = 'https://github.com/' + p.github; btns.push(h('a', { class: 'btn-sm', href: url, target: '_blank', rel: 'noopener', onclick: (e) => openExternal(e, url) }, 'GitHub')); }
  return h('div', { class: 'proj' },
    projHead(p.name, p.branch, p.name),
    h('div', { class: 'proj-sync ' + tone }, label, p.dirty ? h('span', { class: 'proj-dirty' }, ' · ' + p.dirty + ' archivo' + (p.dirty === 1 ? '' : 's') + ' sin guardar') : null),
    p.lastAt ? h('div', { class: 'meta' }, ago(p.lastAt) + ' · ' + p.lastSubject) : null,
    p.sync === 'atrasado-con-cambios' || p.sync === 'divergente' ? h('div', { class: 'proj-tip' }, 'Para traer lo de GitHub, primero guarda o sube tus cambios en la PC; Relevo no los pisa.') : null,
    h('div', { class: 'qbtns' }, btns));
}
function githubCard(r) {
  const btns = [];
  if (r.local) btns.push(h('button', { class: 'btn-sm primary-sm', onclick: () => openNew(r.local) }, 'Nuevo chat'));
  else if (r.folder) btns.push(h('button', { class: 'btn-sm primary-sm', onclick: () => openNew(r.folder) }, 'Nuevo chat en la carpeta'));
  else btns.push(h('button', { class: 'btn-sm primary-sm', onclick: () => cloneProject(r) }, 'Clonar en Documentos'));
  btns.push(h('a', { class: 'btn-sm', href: r.url, target: '_blank', rel: 'noopener', onclick: (e) => openExternal(e, r.url) }, 'GitHub'));
  return h('div', { class: 'proj' },
    projHead(r.nameWithOwner, r.private ? 'privado' : '', r.name),
    h('div', { class: 'proj-sync ' + (r.local ? 'ok' : r.folder ? 'warn' : 'dim') }, r.local ? 'En esta PC' : r.folder ? 'Hay una carpeta «' + r.name + '» en Documentos, pero no es este repo' : 'No está en esta PC'),
    r.description ? h('div', { class: 'meta' }, r.description) : null,
    h('div', { class: 'meta' }, [r.language, r.updatedAt ? 'actualizado ' + ago(Date.parse(r.updatedAt)) : null].filter(Boolean).join(' · ')),
    h('div', { class: 'qbtns' }, btns));
}
function projHead(title, tag, hideName) {
  return h('div', { class: 'proj-head' }, h('span', { class: 't', title }, title), tag ? h('span', { class: 'proj-branch' }, tag) : null,
    h('button', { class: 'proj-hide', title: 'Ocultar este proyecto', 'aria-label': 'Ocultar ' + title, onclick: () => hideProject(hideName, true) }, 'Ocultar'));
}
function hiddenRow(box) {
  const hid = projects.hidden || [];
  if (!hid.length || box.querySelector('.proj-hidden')) return;
  const d = h('details', { class: 'proj-hidden' }, h('summary', {}, 'Ocultos (' + hid.length + ')'),
    h('div', { class: 'qbtns' }, hid.map(n => h('button', { class: 'btn-sm', title: 'Volver a mostrar', onclick: () => hideProject(n, false) }, 'Mostrar ' + n))));
  box.append(d);
}
async function hideProject(name, hide) {
  if (hide && !confirm('¿Ocultar «' + name + '» de Proyectos? Podrás mostrarlo de nuevo desde «Ocultos».')) return;
  try { const r = await api('/api/projects/hide', { method: 'POST', body: { name, hide } }); projects = r.projects; renderProjects(); toast(hide ? 'Oculto: ' + name : 'Visible de nuevo: ' + name); }
  catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}
async function updateProject(p) {
  try { const r = await api('/api/projects/update', { method: 'POST', body: { path: p.path }, timeout: 180000 }); projects = r.projects; renderProjects(); toast(r.message); }
  catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}
async function cloneProject(r) {
  if (!confirm('¿Clonar ' + r.nameWithOwner + ' en Documentos?')) return;
  toast('Clonando ' + r.name + '…');
  try {
    const x = await api('/api/projects/clone', { method: 'POST', body: { repo: r.nameWithOwner }, timeout: 600000 });
    projects = x.projects; renderProjects(); toast('Listo: ' + r.name + ' está en Documentos');
    await load(); openNew(x.path);
  } catch (e) { if (e.message !== '401') toast(e.message === 'offline' ? 'Sin conexión con la PC' : e.message); }
}
$('ptab-local').addEventListener('click', () => setTab('local'));
$('ptab-github').addEventListener('click', () => setTab('github'));
$('proj-refresh').addEventListener('click', () => loadProjects(true));
if (key()) loadProjects(false);

window.relevoReload = () => load(); // la app Android lo llama al volver a primer plano

load();
