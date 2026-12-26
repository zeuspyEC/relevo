//! Cola de tareas: escribes varias tareas (desde el celular o la PC) y Relevo las ejecuta una tras
//! otra con el piloto automático, cada una en su propia rama (worktree) si la carpeta usa git.
//!
//! Reglas (para aprovechar el plan sin salirse de sus condiciones):
//! - Cada tarea es de la cuenta que eligió el usuario; nunca se mueve a otra cuenta.
//! - Una tarea a la vez por cuenta.
//! - Si la cuenta no tiene cupo, la tarea espera al reinicio de esa misma cuenta.
//!
//! Ciclo de una tarea:
//! pending → running → (Claude dice FIN) → verifying → verified
//!                                            ↓ fallan comprobaciones (con intentos)
//!                                         fixing → (nuevo FIN) → verifying …
//!                                            ↓ sin intentos / sin cómo comprobar / sin cambios
//!                                         attention (revisión manual)
//! «failed» = la sesión no llegó a abrirse o se cerró antes de terminar.
//! Verificar no gasta tokens; corregir sí, por eso hay un tope de intentos y se respeta el cupo.

use crate::launcher::LaunchState;
use crate::orca::Account;
use crate::usage::UsageInfo;
use crate::verify::{self, Next, Report};
use crate::{demo, launcher, pace, paths, pilot, state, util};
use chrono::Local;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub id: String,
    pub account_id: String,
    /// Carpeta del proyecto (el repositorio; el worktree lo crea el lanzador).
    pub folder: String,
    pub branch: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
    pub title: String,
    /// pending · running · verifying · fixing · verified · attention · failed · cancelled
    /// («done» = terminada sin verificar, de versiones anteriores).
    pub status: String,
    pub note: Option<String>,
    pub launch_id: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// No empezar antes de esta hora (ms). Sirve para «después del reinicio».
    pub not_before: Option<i64>,
    /// Carpeta donde trabajó Claude (worktree) y commit de partida, para verificar.
    pub work_dir: Option<String>,
    pub base: Option<String>,
    /// Intentos de corrección hechos y permitidos.
    pub fixes: u32,
    pub max_fixes: u32,
    /// Continuaciones del piloto elegidas para esta tarea (sin valor: las de siempre).
    pub max_nudges: Option<u32>,
    /// Resultado de cada ronda de verificación (las últimas).
    pub reports: Vec<Report>,
    /// Mensaje de corrección esperando cupo de la cuenta.
    pub fix_pending: Option<String>,
}

const MAX_REPORTS: usize = 6;

impl Task {
    fn finished(&self) -> bool {
        matches!(self.status.as_str(), "done" | "verified" | "failed" | "cancelled" | "attention")
    }
    /// Ocupa la cuenta (una tarea a la vez por cuenta).
    fn busy(&self) -> bool {
        matches!(self.status.as_str(), "running" | "verifying" | "fixing")
    }
    pub fn dto(&self, account_label: Option<String>) -> Value {
        let folder_name = Path::new(&self.folder).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let launch = self.launch_id.as_deref().and_then(launcher::get).map(|l| l.dto());
        json!({
            "id": self.id, "accountId": self.account_id, "account": account_label, "folder": folder_name,
            "branch": self.branch, "model": self.model, "title": self.title, "prompt": self.prompt,
            "status": self.status, "note": self.note, "launchId": self.launch_id, "launch": launch,
            "createdAt": self.created_at, "startedAt": self.started_at, "finishedAt": self.finished_at, "notBefore": self.not_before,
            "fixes": self.fixes, "maxFixes": self.max_fixes, "reports": self.reports,
        })
    }
}

static QUEUE: LazyLock<Mutex<Vec<Task>>> = LazyLock::new(|| Mutex::new(load()));
/// Tareas cuya verificación se está ejecutando ahora mismo (en un hilo aparte).
static INFLIGHT: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

fn file() -> PathBuf {
    paths::root().join("queue.json")
}

fn load() -> Vec<Task> {
    let Ok(text) = std::fs::read_to_string(file()) else { return Vec::new() };
    match serde_json::from_str::<Vec<Task>>(&text) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::rename(file(), file().with_extension("json.dañado"));
            paths::log(format!("cola: archivo dañado ({e}); se guardó aparte y se empieza vacía"));
            Vec::new()
        }
    }
}

fn save(q: &mut Vec<Task>) {
    // Lo terminado hace más de 7 días ya no hace falta.
    let cutoff = Local::now().timestamp_millis() - 7 * 86_400_000;
    q.retain(|t| !t.finished() || t.finished_at.unwrap_or(t.created_at) > cutoff);
    match serde_json::to_string_pretty(&*q) {
        Ok(s) => {
            if let Err(e) = paths::write_atomic(&file(), &s) {
                paths::log(format!("cola: no pude guardar ({e})"));
            }
        }
        Err(e) => paths::log(format!("cola: no pude serializar ({e})")),
    }
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

/// Rama automática a partir del texto: `relevo/arregla-el-login-3f2a`.
pub fn auto_branch(prompt: &str, id: &str) -> String {
    let mut slug = String::new();
    for c in prompt.to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "tarea" } else { slug };
    format!("relevo/{slug}-{}", &id[..4.min(id.len())])
}

pub struct NewTask<'a> {
    pub account: &'a Account,
    pub folder: String,
    pub branch: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
    pub after_reset: bool,
    pub max_nudges: Option<u32>,
}

/// Agrega una tarea al final de la cola.
pub fn add(t: NewTask) -> Result<Task, String> {
    let prompt = util::trim(&util::squash(&t.prompt), 4000);
    if prompt.chars().count() < 3 {
        return Err("Escribe qué tiene que hacer la tarea.".into());
    }
    if !Path::new(&t.folder).is_dir() {
        return Err("La carpeta no existe en la PC.".into());
    }
    if let Some(m) = &t.model {
        if !launcher::MODELS.contains(&m.as_str()) {
            return Err("Modelo no válido.".into());
        }
    }
    let id = util::random_hex(6);
    let git = launcher::is_git_repo(Path::new(&t.folder));
    let branch = match t.branch.filter(|b| !b.trim().is_empty()) {
        Some(b) if !git => return Err(format!("La carpeta no usa git: no se puede usar la rama «{b}».")),
        Some(b) => Some(b.trim().to_string()),
        // Con git, cada tarea en su rama: no se pisan entre sí ni tocan tu carpeta.
        None if git => Some(auto_branch(&prompt, &id)),
        None => None,
    };
    if let Some(b) = &branch {
        launcher::check_branch(b)?;
    }
    let not_before = if t.after_reset {
        crate::usage::resume_time(&t.account.config_dir).map(|r| r.timestamp_millis() + 60_000)
    } else {
        None
    };
    let task = Task {
        id,
        account_id: t.account.id.clone(),
        folder: t.folder,
        branch,
        model: t.model,
        title: util::trim(&prompt, 80),
        prompt,
        status: "pending".into(),
        note: Some(match not_before.and_then(util::from_unix_ms) {
            Some(at) => format!("Programada para después del reinicio ({}).", util::when(at)),
            None => "En cola.".into(),
        }),
        created_at: now_ms(),
        not_before,
        max_fixes: verify::DEFAULT_MAX_FIXES,
        max_nudges: t.max_nudges,
        ..Default::default()
    };
    let mut q = QUEUE.lock();
    q.push(task.clone());
    save(&mut q);
    paths::log(format!("cola: nueva tarea {} para {} en {}", task.id, task.account_id, task.folder));
    drop(q);
    state::request_refresh(false);
    Ok(task)
}

/// Lista para la interfaz: lo activo primero, luego lo pendiente y lo terminado reciente.
pub fn list() -> Vec<Value> {
    let q = QUEUE.lock().clone();
    let snap = state::app().snap.read().clone();
    let label = |id: &str| snap.get(id).map(|a| a.label());
    let mut open: Vec<&Task> = q.iter().filter(|t| !t.finished()).collect();
    open.sort_by_key(|t| if t.busy() { 0 } else { 1 });
    let cutoff = now_ms() - 2 * 86_400_000;
    let mut done: Vec<&Task> = q.iter().filter(|t| t.finished() && t.finished_at.unwrap_or(0) > cutoff).collect();
    done.sort_by_key(|t| std::cmp::Reverse(t.finished_at.unwrap_or(0)));
    open.into_iter().chain(done.into_iter().take(15)).map(|t| t.dto(label(&t.account_id))).collect()
}

/// ¿Hay trabajo pendiente? (para que la PC no se suspenda).
pub fn active() -> bool {
    QUEUE.lock().iter().any(|t| t.status == "pending" || t.busy())
}

/// Acciones del usuario sobre una tarea.
pub fn act(id: &str, action: &str) -> Result<(), String> {
    let mut q = QUEUE.lock();
    let Some(i) = q.iter().position(|t| t.id == id) else { return Err("Esa tarea ya no existe.".into()) };
    match action {
        "cancel" => {
            if q[i].finished() {
                return Err("La tarea ya terminó.".into());
            }
            // Si estaba corriendo, se apaga el piloto; la consola queda abierta para que la revises.
            if let Some(l) = q[i].launch_id.as_deref().and_then(launcher::get) {
                let mut s = l.st.lock();
                s.autopilot = false;
                s.inbox = None;
            }
            let t = &mut q[i];
            t.fix_pending = None;
            finish(t, "cancelled", "Cancelada.".into());
        }
        "retry" => {
            if !q[i].finished() {
                return Err("La tarea sigue en la cola.".into());
            }
            let t = &mut q[i];
            *t = Task {
                status: "pending".into(),
                note: Some("De vuelta en la cola.".into()),
                max_fixes: verify::DEFAULT_MAX_FIXES,
                id: t.id.clone(),
                account_id: t.account_id.clone(),
                folder: t.folder.clone(),
                branch: t.branch.clone(),
                model: t.model.clone(),
                prompt: t.prompt.clone(),
                title: t.title.clone(),
                created_at: t.created_at,
                max_nudges: t.max_nudges,
                ..Default::default()
            };
        }
        "verify" => {
            // Verificar otra vez (p. ej. después de arreglarlo tú a mano). No gasta tokens.
            let t = &mut q[i];
            if !t.finished() || t.status == "cancelled" {
                return Err("Solo se verifican tareas terminadas.".into());
            }
            if t.work_dir.as_deref().is_none_or(|d| !Path::new(d).is_dir()) {
                return Err("No sé en qué carpeta trabajó esta tarea.".into());
            }
            t.status = "verifying".into();
            t.finished_at = None;
            t.note = Some("Ejecutando las comprobaciones del proyecto…".into());
        }
        "remove" => {
            if q[i].busy() {
                return Err("Cancélala primero.".into());
            }
            q.remove(i);
        }
        "up" => {
            // Sube por encima de la tarea pendiente anterior.
            if q[i].status != "pending" {
                return Err("Solo se reordenan tareas pendientes.".into());
            }
            if let Some(j) = q[..i].iter().rposition(|t| t.status == "pending") {
                let t = q.remove(i);
                q.insert(j, t);
            }
        }
        _ => return Err("Acción desconocida.".into()),
    }
    save(&mut q);
    paths::log(format!("cola: {action} {id}"));
    drop(q);
    state::request_refresh(false);
    Ok(())
}

fn finish(t: &mut Task, status: &str, note: String) {
    t.status = status.into();
    t.note = Some(note);
    t.finished_at = Some(now_ms());
}

type Notice = Option<(String, String)>;

fn last_failures(t: &Task) -> String {
    match t.reports.last() {
        Some(r) if !r.failed().is_empty() => format!(
            " Fallaba: {}.",
            r.failed().iter().map(|c| if c.command.is_empty() { c.name.clone() } else { c.command.clone() }).collect::<Vec<_>>().join(", ")
        ),
        _ => String::new(),
    }
}

/// Sigue una tarea en curso (running/fixing) según el estado de su sesión. `None` = la sesión ya
/// no existe (Relevo se reinició).
pub(crate) fn follow(t: &mut Task, s: Option<&LaunchState>) -> Notice {
    let Some(s) = s else {
        // Recuperación: si sabemos dónde trabajó, se verifica lo que quedó (sin poder pedir correcciones).
        if t.work_dir.is_some() {
            t.status = "verifying".into();
            t.fix_pending = None;
            t.note = Some("Relevo se reinició durante la tarea: verifico lo que quedó.".into());
            return None;
        }
        finish(t, "attention", "Relevo se reinició mientras corría: revisa la consola en la PC o vuelve a ponerla en cola.".into());
        return Some(("Cola: necesita tu revisión".into(), format!("«{}»: Relevo se reinició mientras corría.", t.title)));
    };
    match (s.status.as_str(), s.pilot.as_str()) {
        ("error" | "closed", _) => {
            let why = s.detail.clone().unwrap_or_else(|| "La sesión se cerró.".into());
            if t.status == "fixing" {
                let msg = format!("La sesión se cerró mientras corregía.{}", last_failures(t));
                finish(t, "attention", msg.clone());
                Some(("Cola: necesita tu revisión".into(), format!("«{}»: {msg}", t.title)))
            } else {
                finish(t, "failed", why.clone());
                Some(("Cola: tarea fallida".into(), format!("«{}»: {}", t.title, util::trim(&why, 140))))
            }
        }
        // Claude dice que terminó: eso no basta, se verifica.
        (_, "done") if t.fix_pending.is_none() && s.inbox.is_none() => {
            t.status = "verifying".into();
            t.note = Some("Claude dio la tarea por terminada: ejecutando las comprobaciones del proyecto…".into());
            None
        }
        (_, "stuck" | "stopped") => {
            let why = s.pilot_note.clone().unwrap_or_else(|| "El piloto se detuvo.".into());
            let msg = format!("{why}{}", if t.status == "fixing" { last_failures(t) } else { String::new() });
            finish(t, "attention", msg.clone());
            Some(("Cola: necesita tu revisión".into(), format!("«{}»: {}", t.title, util::trim(&msg, 140))))
        }
        _ => {
            if t.fix_pending.is_none() {
                let note = s.pilot_note.clone().or(s.detail.clone());
                t.note = match (t.status.as_str(), note) {
                    ("fixing", Some(n)) => Some(format!("Corrigiendo (intento {}/{}): {n}", t.fixes, t.max_fixes)),
                    (_, n) => n,
                };
            }
            None
        }
    }
}

/// Aplica el resultado de una verificación. `can_fix` = la sesión de Claude sigue abierta.
pub(crate) fn after_report(t: &mut Task, r: Report, max_fixes: u32, can_fix: bool) -> Notice {
    t.max_fixes = max_fixes;
    let next = verify::decide(&r, t.fixes, max_fixes, can_fix);
    let summary = r.summary();
    t.reports.push(r);
    if t.reports.len() > MAX_REPORTS {
        let extra = t.reports.len() - MAX_REPORTS;
        t.reports.drain(..extra);
    }
    match next {
        Next::Verified => {
            finish(t, "verified", format!("Verificada: {summary}."));
            Some(("Cola: tarea verificada".into(), format!("«{}» pasó todas las comprobaciones.", t.title)))
        }
        Next::Fix(msg) => {
            t.fixes += 1;
            t.status = "fixing".into();
            t.fix_pending = Some(msg);
            t.note = Some(format!("{summary}: le pido a Claude que corrija (intento {}/{max_fixes}).", t.fixes));
            None
        }
        Next::Review(why) => {
            finish(t, "attention", why.clone());
            Some(("Cola: necesita tu revisión".into(), format!("«{}»: {}", t.title, util::trim(&why, 160))))
        }
    }
}

fn room_for(acct: Option<&Account>) -> bool {
    let Some(acct) = acct else { return false };
    let u = UsageInfo::load(&acct.normalized_dir());
    pace::has_room(u.as_ref().and_then(|u| u.five_hour.as_ref()), u.as_ref().and_then(|u| u.seven_day.as_ref()))
}

fn session_open(launch_id: Option<&str>) -> bool {
    launch_id.and_then(launcher::get).is_some_and(|l| {
        let s = l.st.lock();
        s.status == "remote" && s.pilot != "stopped"
    })
}

/// Resultado de una verificación terminada (lo llama el hilo de verificación).
fn apply_report(id: &str, r: Report, max_fixes: u32) {
    let notice = {
        let mut q = QUEUE.lock();
        let Some(t) = q.iter_mut().find(|t| t.id == id) else { return };
        let notice = if t.status != "verifying" {
            // Cancelada mientras se verificaba: se guarda el resultado y nada más.
            t.reports.push(r);
            None
        } else {
            let can_fix = session_open(t.launch_id.as_deref());
            after_report(t, r, max_fixes, can_fix)
        };
        save(&mut q);
        notice
    };
    if let Some((title, text)) = notice {
        state::notify(&title, &text, false);
    }
    state::request_refresh(false);
}

/// Avanza la cola (lo llama el hilo de fondo cada ~15 s).
pub fn tick() {
    if demo::on() {
        return;
    }
    let accounts = state::app().snap.read().accounts.clone();
    let mut notes: Vec<(String, String)> = Vec::new();
    let mut to_start: Vec<(Task, Account)> = Vec::new();
    let mut to_verify: Vec<(String, u32, String, Option<String>)> = Vec::new();
    {
        let mut q = QUEUE.lock();
        let before = q.clone();

        // 1. Seguir las tareas en curso.
        for t in q.iter_mut().filter(|t| t.status == "running" || t.status == "fixing") {
            let l = t.launch_id.as_deref().and_then(launcher::get);
            let s = l.as_ref().map(|l| l.st.lock().clone());
            notes.extend(follow(t, s.as_ref()));
            // Corrección pendiente: se envía solo si la cuenta tiene cupo (si no, espera su reinicio).
            if t.status == "fixing" {
                if let Some(msg) = t.fix_pending.clone() {
                    let acct = accounts.iter().find(|a| a.id == t.account_id);
                    match l.as_ref() {
                        Some(l) if room_for(acct) => {
                            pilot::request(l, msg);
                            t.fix_pending = None;
                            t.note = Some(format!("Le envié los errores a Claude (intento {}/{}).", t.fixes, t.max_fixes));
                            paths::log(format!("cola: {} pide corrección {}/{}", t.id, t.fixes, t.max_fixes));
                        }
                        Some(_) => t.note = Some("Esperando cupo de la cuenta para pedir la corrección.".into()),
                        None => {
                            let msg = format!("La sesión ya no está abierta para corregir.{}", last_failures(t));
                            finish(t, "attention", msg);
                        }
                    }
                }
            }
        }

        // 2. Verificaciones por hacer (también las que quedaron a medias si Relevo se reinició).
        {
            let mut inflight = INFLIGHT.lock();
            for t in q.iter_mut().filter(|t| t.status == "verifying") {
                if inflight.contains(&t.id) {
                    continue;
                }
                match t.work_dir.clone().filter(|d| Path::new(d).is_dir()) {
                    Some(dir) => {
                        inflight.insert(t.id.clone());
                        to_verify.push((t.id.clone(), t.reports.len() as u32 + 1, dir, t.base.clone()));
                    }
                    None => finish(t, "attention", "No encuentro la carpeta de la tarea para verificarla.".into()),
                }
            }
        }

        // 3. Empezar la siguiente tarea de cada cuenta libre.
        let now = now_ms();
        for acct in &accounts {
            if q.iter().any(|t| t.busy() && t.account_id == acct.id) {
                continue;
            }
            let busy_dirs: Vec<String> = q.iter().filter(|t| t.busy() && t.branch.is_none()).map(|t| t.folder.to_lowercase()).collect();
            let Some(t) = q.iter_mut().find(|t| {
                t.status == "pending"
                    && t.account_id == acct.id
                    && t.not_before.is_none_or(|nb| nb <= now)
                    && !(t.branch.is_none() && busy_dirs.contains(&t.folder.to_lowercase()))
            }) else {
                continue;
            };
            if !room_for(Some(acct)) {
                let note = match crate::usage::resume_time(&acct.config_dir) {
                    Some(r) => format!("Esperando cupo de {}: se reinicia {}.", acct.label(), util::when(r)),
                    None => format!("Esperando cupo de {}.", acct.label()),
                };
                t.note = Some(note);
                continue;
            }
            t.status = "running".into();
            t.started_at = Some(now);
            t.note = Some("Abriendo en la PC…".into());
            to_start.push((t.clone(), acct.clone()));
        }

        // Las tareas de cuentas que ya no existen quedan esperando con un aviso claro.
        for t in q.iter_mut().filter(|t| t.status == "pending" && !accounts.iter().any(|a| a.id == t.account_id)) {
            t.note = Some("La cuenta de esta tarea no está disponible en Orca.".into());
        }
        if *q != before {
            save(&mut q);
        }
    }

    // Verificar en hilos aparte: las pruebas pueden tardar minutos y no deben frenar la cola.
    for (id, round, dir, base) in to_verify {
        std::thread::Builder::new()
            .name(format!("verificar-{id}"))
            .spawn(move || {
                let r = std::panic::catch_unwind(|| verify::run(&id, round, Path::new(&dir), base.as_deref()));
                match r {
                    Ok((report, max)) => apply_report(&id, report, max),
                    Err(_) => {
                        paths::log(format!("verificación {id}: error inesperado"));
                        let mut q = QUEUE.lock();
                        if let Some(t) = q.iter_mut().find(|t| t.id == id) {
                            finish(t, "attention", "La verificación falló de forma inesperada; revisa el registro.".into());
                        }
                        save(&mut q);
                    }
                }
                INFLIGHT.lock().remove(&id);
            })
            .ok();
    }

    // Abrir fuera del candado: crear el worktree y la consola tarda unos segundos.
    for (t, acct) in to_start {
        let r = launcher::start_new(&acct, &t.folder, &t.prompt, true, t.model.as_deref(), t.branch.as_deref());
        let mut q = QUEUE.lock();
        if let Some(x) = q.iter_mut().find(|x| x.id == t.id) {
            match r {
                Ok(l) => {
                    if let Some(n) = t.max_nudges {
                        crate::pilot::set_max(&mut l.st.lock(), n);
                    }
                    x.launch_id = Some(l.id.clone());
                    x.work_dir = Some(l.work_dir.clone());
                    // Commit de partida: después se cuentan los commits que haga la tarea.
                    x.base = verify::head(Path::new(&l.work_dir));
                    paths::log(format!("cola: empieza {} con {} (lanzamiento {})", t.id, acct.id, l.id));
                    notes.push(("Cola: empieza una tarea".into(), format!("«{}» con {}.", t.title, acct.label())));
                }
                Err(e) => {
                    finish(x, "failed", e.clone());
                    notes.push(("Cola: no pude empezar".into(), format!("«{}»: {}", t.title, util::trim(&e, 140))));
                }
            }
        }
        save(&mut q);
    }

    for (title, text) in notes {
        state::notify(&title, &text, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::CheckResult;

    fn task(status: &str) -> Task {
        Task {
            id: "abc123".into(),
            account_id: "system".into(),
            folder: r"C:\proyectos\demo".into(),
            branch: Some("relevo/x-abc1".into()),
            title: "hola".into(),
            prompt: "hola".into(),
            status: status.into(),
            launch_id: Some("l1".into()),
            work_dir: Some(r"C:\proyectos\demo.worktrees\x".into()),
            max_fixes: 2,
            ..Default::default()
        }
    }

    fn session(status: &str, pilot: &str) -> LaunchState {
        LaunchState {
            pid: 1,
            status: status.into(),
            link: None,
            detail: Some("detalle".into()),
            autopilot: true,
            pilot: pilot.into(),
            pilot_note: Some("nota del piloto".into()),
            nudges: 0,
            max_nudges: 12,
            answers: 0,
            inbox: None,
            options: Vec::new(),
            question: None,
            suggestions: Vec::new(),
        }
    }

    fn report(pass: bool) -> Report {
        let c = |name: &str, status: &str, source: &str| CheckResult {
            name: name.into(),
            command: name.into(),
            source: source.into(),
            status: status.into(),
            code: Some(if status == "passed" { 0 } else { 1 }),
            ms: 10,
            tail: "salida".into(),
        };
        Report {
            round: 1,
            at: 0,
            checks: vec![c("npm test", if pass { "passed" } else { "failed" }, "package.json"), c("conflictos", "passed", "relevo")],
            changed_files: 2,
            new_commits: 0,
            log: None,
        }
    }

    #[test]
    fn branch_names() {
        assert_eq!(auto_branch("Arregla el login de la página", "3f2a9c"), "relevo/arregla-el-login-de-la-pagina-3f2a");
        assert_eq!(auto_branch("¿¿??", "abcd12"), "relevo/tarea-abcd");
        let long = auto_branch(&"palabra ".repeat(20), "ffff00");
        assert!(long.len() <= "relevo/".len() + 33 + 5);
        assert!(launcher::check_branch(&long).is_ok());
    }

    #[test]
    fn task_roundtrip_and_old_files() {
        let t = task("pending");
        let s = serde_json::to_string(&vec![t.clone()]).unwrap();
        assert!(s.contains("\"accountId\"") && s.contains("\"workDir\""));
        let back: Vec<Task> = serde_json::from_str(&s).unwrap();
        assert_eq!(back[0], t);
        // Un queue.json de la versión anterior (sin los campos nuevos) se sigue leyendo.
        let old = r#"[{"id":"x1","accountId":"system","folder":"C:\\p","branch":null,"model":null,"prompt":"p","title":"p","status":"done","note":null,"launchId":null,"createdAt":1,"startedAt":null,"finishedAt":2,"notBefore":null}]"#;
        let v: Vec<Task> = serde_json::from_str(old).unwrap();
        assert_eq!(v[0].status, "done");
        assert!(v[0].reports.is_empty() && v[0].fixes == 0);
    }

    #[test]
    fn claude_done_is_not_enough() {
        let mut t = task("running");
        assert!(follow(&mut t, Some(&session("remote", "working"))).is_none());
        assert_eq!(t.status, "running");
        follow(&mut t, Some(&session("remote", "done")));
        assert_eq!(t.status, "verifying", "FIN de Claude → se verifica, no se da por terminada");
    }

    #[test]
    fn pass_first_time() {
        let mut t = task("verifying");
        let n = after_report(&mut t, report(true), 2, true);
        assert_eq!(t.status, "verified");
        assert!(n.unwrap().1.contains("pasó"));
        assert_eq!(t.fixes, 0, "sin correcciones: no se gastan tokens");
        assert!(t.fix_pending.is_none());
    }

    #[test]
    fn fail_fix_then_pass() {
        let mut t = task("verifying");
        after_report(&mut t, report(false), 2, true);
        assert_eq!(t.status, "fixing");
        assert_eq!(t.fixes, 1);
        assert!(t.fix_pending.as_deref().unwrap().contains("npm test"));
        // Mientras la corrección no se envió, un «done» viejo no dispara otra verificación.
        follow(&mut t, Some(&session("remote", "done")));
        assert_eq!(t.status, "fixing");
        // Enviada (el piloto la tiene en su bandeja): tampoco.
        t.fix_pending = None;
        let mut s = session("remote", "waiting");
        s.inbox = Some("x".into());
        follow(&mut t, Some(&s));
        assert_eq!(t.status, "fixing");
        // Claude corrige y vuelve a decir FIN → nueva verificación, que pasa.
        follow(&mut t, Some(&session("remote", "done")));
        assert_eq!(t.status, "verifying");
        after_report(&mut t, report(true), 2, true);
        assert_eq!(t.status, "verified");
        assert_eq!(t.reports.len(), 2);
    }

    #[test]
    fn retries_are_limited() {
        let mut t = task("verifying");
        for i in 1..=2 {
            after_report(&mut t, report(false), 2, true);
            assert_eq!(t.status, "fixing");
            assert_eq!(t.fixes, i);
            t.fix_pending = None;
            follow(&mut t, Some(&session("remote", "done")));
        }
        let n = after_report(&mut t, report(false), 2, true);
        assert_eq!(t.status, "attention");
        assert!(t.note.as_deref().unwrap().contains("npm test"));
        assert!(n.is_some());
        assert_eq!(t.fixes, 2, "nunca más intentos que el tope");
    }

    #[test]
    fn session_problems() {
        // La sesión no abrió: fallida.
        let mut t = task("running");
        follow(&mut t, Some(&session("error", "waiting")));
        assert_eq!(t.status, "failed");
        // Se cerró mientras corregía: revisión, con lo que fallaba.
        let mut t = task("verifying");
        after_report(&mut t, report(false), 2, true);
        t.fix_pending = None;
        follow(&mut t, Some(&session("closed", "stopped")));
        assert_eq!(t.status, "attention");
        assert!(t.note.as_deref().unwrap().contains("npm test"));
        // Piloto atascado: revisión.
        let mut t = task("running");
        follow(&mut t, Some(&session("remote", "stuck")));
        assert_eq!(t.status, "attention");
        // Falla y la sesión ya no está: no hay corrección posible.
        let mut t = task("verifying");
        after_report(&mut t, report(false), 2, false);
        assert_eq!(t.status, "attention");
    }

    #[test]
    fn recovery_after_restart() {
        // Relevo se reinició: la sesión ya no existe, pero se sabe la carpeta → se verifica.
        let mut t = task("running");
        assert!(follow(&mut t, None).is_none());
        assert_eq!(t.status, "verifying");
        // Sin carpeta conocida (tareas antiguas) → revisión manual.
        let mut t = task("running");
        t.work_dir = None;
        follow(&mut t, None);
        assert_eq!(t.status, "attention");
    }

    #[test]
    fn report_history_is_bounded() {
        let mut t = task("verifying");
        t.max_fixes = 50;
        for _ in 0..10 {
            t.status = "verifying".into();
            after_report(&mut t, report(false), 50, true);
        }
        assert_eq!(t.reports.len(), MAX_REPORTS);
    }
}
