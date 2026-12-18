//! Cola de tareas: escribes varias tareas (desde el celular o la PC) y Relevo las ejecuta una tras
//! otra con el piloto automático, cada una en su propia rama (worktree) si la carpeta usa git.
//!
//! Reglas (para aprovechar el plan sin salirse de sus condiciones):
//! - Cada tarea es de la cuenta que eligió el usuario; nunca se mueve a otra cuenta.
//! - Una tarea a la vez por cuenta.
//! - Si la cuenta no tiene cupo, la tarea espera al reinicio de esa misma cuenta.

use crate::orca::Account;
use crate::usage::UsageInfo;
use crate::{demo, launcher, pace, paths, state, util};
use chrono::Local;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub account_id: String,
    /// Carpeta del proyecto (el repositorio; el worktree lo crea el lanzador).
    pub folder: String,
    pub branch: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
    pub title: String,
    /// pending · running · done · attention · failed · cancelled
    pub status: String,
    pub note: Option<String>,
    pub launch_id: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// No empezar antes de esta hora (ms). Sirve para «después del reinicio».
    pub not_before: Option<i64>,
}

impl Task {
    fn finished(&self) -> bool {
        matches!(self.status.as_str(), "done" | "failed" | "cancelled" | "attention")
    }
    pub fn dto(&self, account_label: Option<String>) -> Value {
        let folder_name = Path::new(&self.folder).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let launch = self.launch_id.as_deref().and_then(launcher::get).map(|l| l.dto());
        json!({
            "id": self.id, "accountId": self.account_id, "account": account_label, "folder": folder_name,
            "branch": self.branch, "model": self.model, "title": self.title, "prompt": self.prompt,
            "status": self.status, "note": self.note, "launchId": self.launch_id, "launch": launch,
            "createdAt": self.created_at, "startedAt": self.started_at, "finishedAt": self.finished_at, "notBefore": self.not_before,
        })
    }
}

static QUEUE: LazyLock<Mutex<Vec<Task>>> = LazyLock::new(|| Mutex::new(load()));

fn file() -> std::path::PathBuf {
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
        launch_id: None,
        created_at: now_ms(),
        started_at: None,
        finished_at: None,
        not_before,
    };
    let mut q = QUEUE.lock();
    q.push(task.clone());
    save(&mut q);
    paths::log(format!("cola: nueva tarea {} para {} en {}", task.id, task.account_id, task.folder));
    drop(q);
    state::request_refresh(false);
    Ok(task)
}

/// Lista para la interfaz: lo pendiente y en curso primero, luego lo terminado reciente.
pub fn list() -> Vec<Value> {
    let q = QUEUE.lock().clone();
    let snap = state::app().snap.read().clone();
    let label = |id: &str| snap.get(id).map(|a| a.label());
    let mut open: Vec<&Task> = q.iter().filter(|t| !t.finished()).collect();
    open.sort_by_key(|t| if t.status == "running" { 0 } else { 1 });
    let cutoff = now_ms() - 2 * 86_400_000;
    let mut done: Vec<&Task> = q.iter().filter(|t| t.finished() && t.finished_at.unwrap_or(0) > cutoff).collect();
    done.sort_by_key(|t| std::cmp::Reverse(t.finished_at.unwrap_or(0)));
    open.into_iter().chain(done.into_iter().take(15)).map(|t| t.dto(label(&t.account_id))).collect()
}

/// ¿Hay trabajo pendiente? (para que la PC no se suspenda).
pub fn active() -> bool {
    QUEUE.lock().iter().any(|t| matches!(t.status.as_str(), "pending" | "running"))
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
                l.st.lock().autopilot = false;
            }
            let t = &mut q[i];
            t.status = "cancelled".into();
            t.finished_at = Some(now_ms());
            t.note = Some("Cancelada.".into());
        }
        "retry" => {
            if !q[i].finished() {
                return Err("La tarea sigue en la cola.".into());
            }
            let t = &mut q[i];
            t.status = "pending".into();
            t.launch_id = None;
            t.started_at = None;
            t.finished_at = None;
            t.not_before = None;
            t.note = Some("De vuelta en la cola.".into());
        }
        "remove" => {
            if q[i].status == "running" {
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
    Ok(())
}

fn finish(t: &mut Task, status: &str, note: String) {
    t.status = status.into();
    t.note = Some(note);
    t.finished_at = Some(now_ms());
}

/// Avanza la cola (lo llama el hilo de fondo cada ~15 s).
pub fn tick() {
    if demo::on() {
        return;
    }
    let accounts = state::app().snap.read().accounts.clone();
    let mut notes: Vec<(String, String)> = Vec::new();
    let mut to_start: Vec<(Task, Account)> = Vec::new();
    {
        let mut q = QUEUE.lock();
        let before = q.clone();

        // 1. Seguir las tareas en curso.
        for t in q.iter_mut().filter(|t| t.status == "running") {
            let Some(l) = t.launch_id.as_deref().and_then(launcher::get) else {
                finish(t, "attention", "Relevo se reinició mientras corría: revisa la consola en la PC o vuelve a ponerla en cola.".into());
                continue;
            };
            let s = l.st.lock().clone();
            match (s.status.as_str(), s.pilot.as_str()) {
                ("error" | "closed", _) => {
                    let why = s.detail.unwrap_or_else(|| "No se pudo abrir.".into());
                    finish(t, "failed", why.clone());
                    notes.push(("Cola: tarea fallida".into(), format!("«{}»: {}", t.title, util::trim(&why, 140))));
                }
                (_, "done") => {
                    finish(t, "done", "Terminada.".into());
                    notes.push(("Cola: tarea terminada".into(), format!("«{}» terminó.", t.title)));
                }
                (_, "stuck" | "stopped") => {
                    let why = s.pilot_note.unwrap_or_else(|| "El piloto se detuvo.".into());
                    finish(t, "attention", why.clone());
                    notes.push(("Cola: necesita tu revisión".into(), format!("«{}»: {}", t.title, util::trim(&why, 140))));
                }
                _ => {
                    t.note = s.pilot_note.or(s.detail);
                }
            }
        }

        // 2. Empezar la siguiente tarea de cada cuenta libre.
        let now = now_ms();
        for acct in &accounts {
            if q.iter().any(|t| t.status == "running" && t.account_id == acct.id) {
                continue;
            }
            let busy_dirs: Vec<String> = q.iter().filter(|t| t.status == "running" && t.branch.is_none()).map(|t| t.folder.to_lowercase()).collect();
            let Some(t) = q.iter_mut().find(|t| {
                t.status == "pending"
                    && t.account_id == acct.id
                    && t.not_before.is_none_or(|nb| nb <= now)
                    && !(t.branch.is_none() && busy_dirs.contains(&t.folder.to_lowercase()))
            }) else {
                continue;
            };
            let u = UsageInfo::load(&acct.normalized_dir());
            let (five, week) = (u.as_ref().and_then(|u| u.five_hour.as_ref()), u.as_ref().and_then(|u| u.seven_day.as_ref()));
            if !pace::has_room(five, week) {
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

    // Abrir fuera del candado: crear el worktree y la consola tarda unos segundos.
    for (t, acct) in to_start {
        let r = launcher::start_new(&acct, &t.folder, &t.prompt, true, t.model.as_deref(), t.branch.as_deref());
        let mut q = QUEUE.lock();
        if let Some(x) = q.iter_mut().find(|x| x.id == t.id) {
            match r {
                Ok(l) => {
                    x.launch_id = Some(l.id.clone());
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

    #[test]
    fn branch_names() {
        assert_eq!(auto_branch("Arregla el login de la página", "3f2a9c"), "relevo/arregla-el-login-de-la-pagina-3f2a");
        assert_eq!(auto_branch("¿¿??", "abcd12"), "relevo/tarea-abcd");
        let long = auto_branch(&"palabra ".repeat(20), "ffff00");
        assert!(long.len() <= "relevo/".len() + 33 + 5);
        assert!(launcher::check_branch(&long).is_ok());
    }

    #[test]
    fn task_roundtrip() {
        let t = Task {
            id: "abc123".into(),
            account_id: "system".into(),
            folder: r"C:\proyectos\demo".into(),
            branch: Some("relevo/x-abc1".into()),
            model: Some("haiku".into()),
            prompt: "hola".into(),
            title: "hola".into(),
            status: "pending".into(),
            note: None,
            launch_id: None,
            created_at: 1,
            started_at: None,
            finished_at: None,
            not_before: None,
        };
        let s = serde_json::to_string(&vec![t.clone()]).unwrap();
        assert!(s.contains("\"accountId\""));
        let back: Vec<Task> = serde_json::from_str(&s).unwrap();
        assert_eq!(back[0], t);
        assert!(!t.finished());
    }
}
