//! Abre Claude Code con Remote Control en una consola visible de la PC y la vigila: detecta el
//! enlace de Remote Control y responde a los avisos de Claude Code según reglas seguras.

use crate::console::{self, ConsoleProcess, Key};
use crate::orca::{self, Account};
use crate::{demo, paths, pilot, util};
use chrono::{DateTime, Local};
use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};

/// Estado cambiante de un lanzamiento (lo leen el servidor y el piloto).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchState {
    pub pid: u32,
    /// starting · copy-needed · trust-needed · copying · ready · remote · closed · error
    pub status: String,
    pub link: Option<String>,
    pub detail: Option<String>,
    pub autopilot: bool,
    /// off · waiting · working · nudged · question · permission · background · limit · done · stuck · stopped
    pub pilot: String,
    pub pilot_note: Option<String>,
    pub nudges: u32,
    /// Cuántas veces puede pedir continuar (lo cambia el usuario, también en vivo).
    pub max_nudges: u32,
    pub answers: u32,
    /// Mensaje que el piloto debe escribirle a Claude en cuanto pueda (p. ej. los errores de la verificación).
    pub inbox: Option<String>,
    /// Opciones del menú que Claude muestra mientras espera tu decisión (para contestarle desde Relevo).
    pub options: Vec<String>,
    /// La pregunta completa de Claude y las alternativas que propone en su texto (para responder con un toque).
    pub question: Option<String>,
    pub suggestions: Vec<String>,
}

#[derive(Debug)]
pub struct Launch {
    pub id: String,
    pub session_id: String,
    pub account_id: String,
    pub account_label: String,
    pub title: String,
    pub started_at: DateTime<Local>,
    pub allow_copy: bool,
    pub allow_trust: bool,
    pub config_dir: String,
    pub is_new: bool,
    pub cwd: Option<String>,
    /// Carpeta donde trabaja Claude (el worktree de la rama, o la del proyecto).
    pub work_dir: String,
    pub prompt: Option<String>,
    pub model: Option<String>,
    pub branch: Option<String>,
    pub st: Mutex<LaunchState>,
    /// Mientras se conserva, Windows no da su número de proceso a otro programa.
    proc: Arc<ConsoleProcess>,
}

impl Launch {
    pub fn set(&self, status: Option<&str>, detail: Option<Option<String>>) {
        let mut s = self.st.lock();
        if let Some(x) = status {
            s.status = x.into();
        }
        if let Some(d) = detail {
            s.detail = d;
        }
    }
    pub fn status(&self) -> String {
        self.st.lock().status.clone()
    }

    pub fn dto(&self) -> Value {
        let s = self.st.lock().clone();
        json!({
            "id": self.id, "sessionId": self.session_id, "title": self.title, "account": self.account_label,
            "status": s.status, "detail": s.detail, "link": s.link, "startedAt": self.started_at.timestamp_millis(),
            "autopilot": s.autopilot, "pilot": s.pilot, "pilotNote": s.pilot_note, "nudges": s.nudges,
            "maxNudges": s.max_nudges, "isNew": self.is_new, "options": s.options, "question": s.question, "suggestions": s.suggestions,
            "canReply": pilot::can_reply(&s.pilot) && s.status == "remote",
        })
    }
}

static ALL: LazyLock<Mutex<HashMap<String, Arc<Launch>>>> = LazyLock::new(Default::default);

type Notifier = Box<dyn Fn(&str, &str) + Send + Sync>;
/// Avisos (título, texto) del piloto o del lanzador para mostrarlos en la bandeja.
static NOTIFIER: OnceLock<Notifier> = OnceLock::new();
pub fn set_notifier(f: impl Fn(&str, &str) + Send + Sync + 'static) {
    let _ = NOTIFIER.set(Box::new(f));
}
pub fn notify(title: &str, text: &str) {
    if let Some(f) = NOTIFIER.get() {
        f(title, text);
    }
}

/// Sigue abierta y sin terminar: se muestra aunque lleve días (proyectos largos).
fn ongoing(l: &Launch) -> bool {
    let s = l.st.lock();
    s.status == "remote" && !matches!(s.pilot.as_str(), "stopped" | "done")
}

pub fn recent() -> Vec<Arc<Launch>> {
    let mut all = ALL.lock();
    let now = Local::now();
    // Se guardan 24 h, o más si la sesión sigue viva (una tarea larga puede esperar un reinicio semanal).
    all.retain(|_, l| {
        now - l.started_at < chrono::Duration::hours(24) || {
            let s = l.st.lock();
            s.status == "remote" && s.pilot != "stopped"
        }
    });
    let mut v: Vec<_> = all.values().filter(|l| now - l.started_at < chrono::Duration::hours(6) || ongoing(l)).cloned().collect();
    v.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    v
}

// ───────────── Las sesiones sobreviven a un reinicio de Relevo ─────────────

/// Lo necesario para volver a vigilar una consola que sigue abierta.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    id: String,
    session_id: String,
    account_id: String,
    account_label: String,
    title: String,
    /// Milisegundos (Unix).
    started_at: i64,
    #[serde(default)]
    allow_copy: bool,
    #[serde(default)]
    allow_trust: bool,
    config_dir: String,
    is_new: bool,
    cwd: Option<String>,
    work_dir: String,
    prompt: Option<String>,
    model: Option<String>,
    branch: Option<String>,
    /// Hora de inicio del proceso: Windows reutiliza los números, y no se debe escribir en la consola de otro.
    process_started: u64,
    state: LaunchState,
}

fn sessions_file() -> std::path::PathBuf {
    paths::root().join("sesiones.json")
}

/// Guarda las sesiones con la consola abierta, si algo cambió desde la última vez.
pub fn save() {
    static LAST: Mutex<String> = Mutex::new(String::new());
    if demo::on() {
        return;
    }
    let mut last = LAST.lock();
    let mut open: Vec<Saved> = ALL
        .lock()
        .values()
        .filter(|l| !l.proc.exited())
        .filter_map(|l| {
            let state = l.st.lock().clone();
            Some(Saved {
                id: l.id.clone(),
                session_id: l.session_id.clone(),
                account_id: l.account_id.clone(),
                account_label: l.account_label.clone(),
                title: l.title.clone(),
                started_at: l.started_at.timestamp_millis(),
                allow_copy: l.allow_copy,
                allow_trust: l.allow_trust,
                config_dir: l.config_dir.clone(),
                is_new: l.is_new,
                cwd: l.cwd.clone(),
                work_dir: l.work_dir.clone(),
                prompt: l.prompt.clone(),
                model: l.model.clone(),
                branch: l.branch.clone(),
                process_started: console::started_at(l.proc.pid)?,
                state,
            })
        })
        .collect();
    open.sort_by(|a, b| a.id.cmp(&b.id));
    let Ok(text) = serde_json::to_string_pretty(&open) else { return };
    if *last == text {
        return;
    }
    match paths::write_atomic(&sessions_file(), &text) {
        Ok(()) => *last = text,
        Err(e) => paths::log(format!("sesiones: no pude guardar ({e})")),
    }
}

/// Al iniciar: vuelve a vigilar las consolas que abrió la ejecución anterior y siguen abiertas.
pub fn restore() {
    if demo::on() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(sessions_file()) else { return };
    let saved: Vec<Saved> = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return paths::log(format!("sesiones: archivo ilegible ({e}); se empieza sin ellas")),
    };
    for s in saved {
        let Some(proc) = ConsoleProcess::attach(s.state.pid, s.process_started).map(Arc::new) else { continue };
        let mut state = s.state;
        if state.max_nudges == 0 {
            state.max_nudges = pilot::DEFAULT_NUDGES;
        }
        paths::log(format!("lanzamiento {}: sigue abierta, se retoma (pid={}, piloto={} {}/{})", s.id, state.pid, state.pilot, state.nudges, state.max_nudges));
        let l = Arc::new(Launch {
            id: s.id,
            session_id: s.session_id,
            account_id: s.account_id,
            account_label: s.account_label,
            title: s.title,
            started_at: util::from_unix_ms(s.started_at).unwrap_or_else(Local::now),
            allow_copy: s.allow_copy,
            allow_trust: s.allow_trust,
            config_dir: s.config_dir,
            is_new: s.is_new,
            cwd: s.cwd,
            work_dir: s.work_dir,
            prompt: s.prompt,
            model: s.model,
            branch: s.branch,
            st: Mutex::new(state),
            proc,
        });
        ALL.lock().insert(l.id.clone(), l.clone());
        if let Err(e) = spawn_worker(l) {
            paths::log(format!("sesiones: {e}"));
        }
    }
}

/// Hilo que vigila la consola: espera el enlace, envía el primer mensaje y sigue con el piloto.
fn spawn_worker(l: Arc<Launch>) -> Result<(), String> {
    std::thread::Builder::new()
        .name(format!("relevo-{}", l.id))
        .spawn(move || {
            let proc = l.proc.clone();
            match l.status().as_str() {
                "remote" => {} // retomada tras un reinicio: el primer mensaje ya se envió
                "error" | "closed" => return,
                _ => {
                    watch(&l, &proc);
                    if l.status() != "remote" {
                        return;
                    }
                    if let Some(prompt) = l.prompt.as_deref().filter(|p| !p.is_empty()) {
                        std::thread::sleep(Duration::from_millis(1500));
                        console::send_text(proc.pid, prompt);
                        std::thread::sleep(Duration::from_millis(500));
                        console::send_keys(proc.pid, &[Key::Enter]);
                        l.set(None, Some(Some("Primer mensaje enviado. Sigue desde la app de Claude.".into())));
                    }
                }
            }
            pilot::run(&l, &proc);
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Sesión de Relevo todavía abierta para esa conversación (para no abrirla dos veces).
pub fn open_for_session(session_id: &str) -> Option<Arc<Launch>> {
    ALL.lock()
        .values()
        .find(|l| {
            let s = l.st.lock();
            l.session_id == session_id && !matches!(s.status.as_str(), "error" | "closed") && s.pilot != "stopped" && console::alive(s.pid)
        })
        .cloned()
}

pub fn get(id: &str) -> Option<Arc<Launch>> {
    ALL.lock().get(id).cloned()
}

static SAFE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9-]{8,80}$").unwrap());
static SAFE_BRANCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._/-]{0,59}$").unwrap());
pub const MODELS: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];

/// Nombre de rama aceptable (letras, números, . _ / -; sin «..»).
pub fn check_branch(b: &str) -> Result<(), String> {
    if !SAFE_BRANCH.is_match(b) || b.contains("..") || b.ends_with('/') || b.ends_with(".lock") {
        return Err("Nombre de rama no válido (letras, números, . _ / -).".into());
    }
    Ok(())
}

fn safe_label(a: &Account) -> String {
    a.label().chars().filter(|c| c.is_alphanumeric() || "@.-_".contains(*c)).collect()
}

struct Spec {
    account: Account,
    session_id: String,
    title: String,
    dir: String,
    args: String,
    allow_copy: bool,
    allow_trust: bool,
    autopilot: bool,
    is_new: bool,
    repo: Option<String>,
    prompt: Option<String>,
    model: Option<String>,
    branch: Option<String>,
}

fn launch(spec: Spec) -> Result<Arc<Launch>, String> {
    let cmdline = format!("cmd.exe /k title Claude - {} & claude {}", safe_label(&spec.account), spec.args);
    // Cada cuenta usa su carpeta de configuración; la del sistema, la predeterminada (~/.claude).
    let cfg = if spec.account.is_system { None } else { Some(spec.account.config_dir.as_str()) };
    let proc = Arc::new(console::spawn_visible(&cmdline, &spec.dir, &[("CLAUDE_CONFIG_DIR", cfg)])?);
    let l = Arc::new(Launch {
        id: util::random_hex(6),
        session_id: spec.session_id,
        account_id: spec.account.id.clone(),
        account_label: spec.account.label(),
        title: spec.title,
        started_at: Local::now(),
        allow_copy: spec.allow_copy,
        allow_trust: spec.allow_trust,
        config_dir: spec.account.config_dir.clone(),
        is_new: spec.is_new,
        cwd: spec.repo,
        work_dir: spec.dir.clone(),
        prompt: spec.prompt,
        model: spec.model,
        branch: spec.branch,
        st: Mutex::new(LaunchState {
            pid: proc.pid,
            status: "starting".into(),
            link: None,
            detail: None,
            autopilot: spec.autopilot,
            pilot: if spec.autopilot { "waiting".into() } else { "off".into() },
            pilot_note: None,
            nudges: 0,
            max_nudges: pilot::DEFAULT_NUDGES,
            answers: 0,
            inbox: None,
            options: Vec::new(),
            question: None,
            suggestions: Vec::new(),
        }),
        proc: proc.clone(),
    });
    ALL.lock().insert(l.id.clone(), l.clone());
    paths::log(format!(
        "lanzamiento {}: {} con {} en {} (copia={}, confianza={}, piloto={}) pid={}",
        l.id,
        if l.is_new { "chat nuevo".to_string() } else { format!("retomar {}", l.session_id) },
        spec.account.id,
        spec.dir,
        l.allow_copy,
        l.allow_trust,
        spec.autopilot,
        proc.pid
    ));
    save();
    spawn_worker(l.clone())?;
    Ok(l)
}

fn home_dir() -> String {
    paths::home().to_string_lossy().into_owned()
}

/// Abre la conversación en una terminal normal de la PC, como `claude --resume <id>`: sin Remote Control y sin que
/// Relevo la vigile ni conteste nada.
pub fn open_terminal(account: &Account, session_id: &str, cwd: Option<&str>) -> Result<(), String> {
    if demo::on() {
        return Err("Modo demo: las conversaciones son de ejemplo y no se pueden abrir.".into());
    }
    if !SAFE_ID.is_match(session_id) {
        return Err("ID de sesión no válido.".into());
    }
    let dir = cwd.filter(|d| Path::new(d).is_dir()).map(str::to_string).unwrap_or_else(home_dir);
    let cmdline = format!("cmd.exe /k title Claude - {} & claude --resume {session_id}", safe_label(account));
    let cfg = if account.is_system { None } else { Some(account.config_dir.as_str()) };
    let proc = console::spawn_visible(&cmdline, &dir, &[("CLAUDE_CONFIG_DIR", cfg)])?;
    paths::log(format!("terminal: {session_id} con {} en {dir} pid={}", account.id, proc.pid));
    Ok(())
}

/// Retoma `session_id` con la cuenta indicada.
pub fn start(
    account: &Account,
    session_id: &str,
    cwd: Option<&str>,
    title: &str,
    allow_copy: bool,
    allow_trust: bool,
    autopilot: bool,
) -> Result<Arc<Launch>, String> {
    if demo::on() {
        return Err("Modo demo: las conversaciones son de ejemplo y no se pueden abrir.".into());
    }
    if !SAFE_ID.is_match(session_id) {
        return Err("ID de sesión no válido.".into());
    }
    let dir = cwd.filter(|d| Path::new(d).is_dir()).map(str::to_string).unwrap_or_else(home_dir);
    launch(Spec {
        account: account.clone(),
        session_id: session_id.into(),
        title: title.into(),
        dir,
        args: format!("--resume {session_id} --remote-control{}", if autopilot { " --permission-mode auto" } else { "" }),
        allow_copy,
        allow_trust,
        autopilot,
        is_new: false,
        repo: cwd.map(str::to_string),
        prompt: None,
        model: None,
        branch: None,
    })
}

pub fn is_git_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Chat nuevo en `dir` (opcional: modelo, rama en un worktree aparte, primer mensaje y piloto).
pub fn start_new(
    account: &Account,
    dir: &str,
    prompt: &str,
    autopilot: bool,
    model: Option<&str>,
    branch: Option<&str>,
) -> Result<Arc<Launch>, String> {
    if demo::on() {
        return Err("Modo demo: no se pueden abrir chats.".into());
    }
    if !Path::new(dir).is_dir() {
        return Err("La carpeta no existe en la PC.".into());
    }
    let model = model.map(|m| m.trim().to_lowercase()).filter(|m| !m.is_empty());
    if let Some(m) = &model {
        if !MODELS.contains(&m.as_str()) {
            return Err("Modelo no válido.".into());
        }
    }
    let branch = branch.map(str::trim).filter(|b| !b.is_empty()).map(str::to_string);
    if let Some(b) = &branch {
        check_branch(b)?;
        if !is_git_repo(Path::new(dir)) {
            return Err("Esa carpeta no es un repositorio git: deja la rama vacía.".into());
        }
    }
    // Una sola línea: un salto de línea enviaría el mensaje a medias.
    let prompt = util::trim(&util::squash(prompt), 4000);
    let work_dir = match &branch {
        Some(b) => git::ensure_worktree(dir, b)?,
        None => dir.to_string(),
    };
    let folder = Path::new(dir.trim_end_matches(['\\', '/']))
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = if prompt.is_empty() { format!("Chat nuevo en {folder}") } else { util::trim(&prompt, 80) };
    let mut args = String::from("--remote-control");
    if autopilot {
        args.push_str(" --permission-mode auto");
    }
    if let Some(m) = &model {
        args.push_str(&format!(" --model {m}"));
    }
    launch(Spec {
        account: account.clone(),
        session_id: "nuevo".into(),
        title,
        dir: work_dir,
        args,
        allow_copy: false,
        allow_trust: true,
        autopilot,
        is_new: true,
        repo: Some(dir.into()),
        prompt: Some(prompt),
        model,
        branch,
    })
}

/// Vuelve a intentar un lanzamiento con los mismos datos.
pub fn retry(old: &Launch, account: &Account, cwd: Option<&str>) -> Result<Arc<Launch>, String> {
    let s = old.st.lock().clone();
    let auto = s.autopilot || s.pilot != "off";
    // El intento fallido deja su consola detenida en la pregunta, con Claude Code ocupando memoria. Se cierra solo si
    // sigue ahí: si alguien la contestó en la PC, no se toca.
    if s.link.is_none() && s.status != "starting" && !old.proc.exited() && console::read_tail(s.pid, 70).is_some_and(|t| stuck_in_menu(&t)) {
        paths::log(format!("lanzamiento {}: se cierra su consola para reintentar", old.id));
        console::close(s.pid);
    }
    let new = if old.is_new {
        start_new(
            account,
            old.cwd.as_deref().or(cwd).unwrap_or_default(),
            old.prompt.as_deref().unwrap_or(""),
            auto,
            old.model.as_deref(),
            old.branch.as_deref(),
        )
    } else {
        start(account, &old.session_id, cwd.or(old.cwd.as_deref()), &old.title, old.allow_copy, old.allow_trust, auto)
    }?;
    pilot::set_max(&mut new.st.lock(), s.max_nudges);
    // El nuevo ocupa su lugar en la lista.
    if s.link.is_none() {
        ALL.lock().remove(&old.id);
    }
    Ok(new)
}

// ───────────── Vigilancia de la consola ─────────────

pub static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https://claude\.ai/code/session_[A-Za-z0-9_-]+").unwrap());
static COPY_OPTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^Copy to \S+").unwrap());
static UI_READY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Claude Code v\d|mode on|for shortcuts|/rc active").unwrap());
/// Aviso de confianza de Claude Code (según la versión dice «folder» o «repository»).
pub static TRUST_PROMPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Yes, I trust this (folder|repository|directory|project)").unwrap());
pub static SELECTED_OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*[>❯›]\s*(?:\d+\.\s*)?(?P<opt>\S.*)$").unwrap());
pub static MENU_HINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Enter to (confirm|select|continue)|to navigate|Esc to (cancel|exit)").unwrap());
pub static UNSAFE_CHOICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(exit|cancel|no|quit|abort|delete|discard|skip|salir|cancelar)\b").unwrap());
pub static SHELL_PROMPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z]:\\[^>]*>\s*$").unwrap());

fn is_rule(x: &str) -> bool {
    x.chars().all(|c| "─━-═│ ".contains(c))
}

pub fn last_line(screen: Option<&str>) -> Option<String> {
    screen?.lines().map(str::trim).filter(|x| x.chars().count() > 3 && !is_rule(x)).last().map(|x| util::trim(x, 160))
}

/// Menú numerado en pantalla («❯ 1. Sí» / «  2. No»): sus opciones y cuál está marcada.
pub fn menu(screen: &str) -> Option<(Vec<String>, usize)> {
    static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?P<sel>[>❯›])?\s*(?P<n>\d+)\.\s+(?P<opt>\S.*?)\s*$").unwrap());
    // Solo el último bloque de opciones consecutivas (el menú activo, al pie de la pantalla).
    let mut block: Vec<(bool, u32, String)> = Vec::new();
    for line in screen.lines() {
        if let Some(c) = ITEM.captures(line) {
            let n: u32 = c["n"].parse().ok()?;
            if n == 1 {
                block.clear();
            }
            if block.last().map(|b| b.1 + 1 == n).unwrap_or(n == 1) {
                block.push((c.name("sel").is_some(), n, c["opt"].to_string()));
            }
        }
    }
    let selected = block.iter().position(|b| b.0)?;
    (block.len() >= 2).then(|| (block.into_iter().map(|b| b.2).collect(), selected))
}

/// Tecla que acerca el menú activo a la opción `target`: moverse hasta ella o, si ya está marcada, confirmarla.
/// No supone cuál viene marcada: Claude Code lo ha cambiado entre versiones. `None` si ese menú no está al pie
/// de la pantalla (el mismo texto puede aparecer más arriba, dentro de la conversación).
pub fn key_towards(screen: &str, target: &Regex) -> Option<Key> {
    let lines: Vec<&str> = screen.lines().map(str::trim).filter(|x| !x.is_empty() && !is_rule(x)).collect();
    let foot = &lines[lines.len().saturating_sub(9)..];
    let marker = |x: &str| x.starts_with(['>', '❯', '›']);
    let option = |x: &str| target.is_match(x.trim_start_matches(['>', '❯', '›', ' ']));
    let selected = foot.iter().rposition(|x| marker(x))?;
    let wanted = foot.iter().rposition(|x| option(x))?;
    Some(match wanted.cmp(&selected) {
        std::cmp::Ordering::Greater => Key::Down,
        std::cmp::Ordering::Less => Key::Up,
        std::cmp::Ordering::Equal => Key::Enter,
    })
}

/// La consola sigue detenida en una pregunta de Claude Code.
fn stuck_in_menu(screen: &str) -> bool {
    let foot: Vec<&str> = screen.lines().map(str::trim).filter(|x| !x.is_empty() && !is_rule(x)).collect();
    foot[foot.len().saturating_sub(2)..].iter().any(|x| MENU_HINT.is_match(x))
}

pub fn question_above(screen: &str, index: usize) -> Option<String> {
    let before: Vec<&str> = screen[..index].lines().map(str::trim).filter(|x| x.chars().count() > 3 && !is_rule(x)).collect();
    before.iter().rev().find(|x| x.ends_with('?') || x.ends_with(':')).or(before.last()).map(|x| x.to_string())
}

fn log_screen(l: &Launch, screen: Option<&str>) {
    let Some(s) = screen else { return };
    let lines: Vec<&str> = s.lines().map(str::trim_end).filter(|x| !x.is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(15)..];
    paths::log(format!("lanzamiento {} ({}): últimas líneas de la consola:\n    {}", l.id, l.status(), tail.join("\n    ")));
}

fn send_line(pid: u32, text: &str) {
    console::send_text(pid, text);
    std::thread::sleep(Duration::from_millis(400));
    console::send_keys(pid, &[Key::Enter]);
}

/// Vigila la consola hasta tener el enlace de Remote Control. Reglas para que nada lo trabe:
/// - Avisos conocidos (otra cuenta, confiar en la carpeta): se responden solo si se autorizaron.
/// - Cualquier otro menú: si la opción marcada es segura se confirma; si es «salir», «cancelar», «no»…
///   se deja quieto y se muestra la pregunta en el celular.
/// - Si Claude Code se cierra (vuelve el símbolo de cmd) o la consola se cierra, se informa la causa.
/// - El plazo se alarga mientras la pantalla cambie: falla tras 4 min sin cambios o 15 min en total.
fn watch(l: &Launch, p: &ConsoleProcess) {
    let started = Instant::now();
    let mut last_change = Instant::now();
    let mut last_screen: Option<String> = None;
    let (mut asked_link, mut asked_again, mut saw_claude) = (false, false, false);
    // Teclas enviadas a los avisos conocidos y cuándo fue la última.
    let (mut key_at, mut keys_sent) = (None::<Instant>, 0u32);
    let mut answered: HashSet<String> = HashSet::new();
    let mut quiet_since: Option<Instant> = None;

    while started.elapsed() < Duration::from_secs(15 * 60) && last_change.elapsed() < Duration::from_secs(4 * 60) {
        std::thread::sleep(Duration::from_secs(1));
        if p.exited() {
            let detail = match last_line(last_screen.as_deref()) {
                Some(x) => format!("La consola se cerró. Última línea: «{x}»"),
                None => "La consola se cerró.".into(),
            };
            l.set(Some("closed"), Some(Some(detail)));
            log_screen(l, last_screen.as_deref());
            return;
        }
        let Some(text) = console::read_tail(p.pid, 70) else { continue };
        if last_screen.as_deref() != Some(text.as_str()) {
            last_screen = Some(text.clone());
            last_change = Instant::now();
        }

        if let Some(m) = LINK.find_iter(&text).last() {
            let mut s = l.st.lock();
            s.link = Some(m.as_str().to_string());
            s.status = "remote".into();
            s.detail = None;
            return;
        }

        if UI_READY.is_match(&text) || text.to_lowercase().contains("claude") {
            saw_claude = true;
        }
        let tail: Vec<&str> = text.lines().map(str::trim_end).filter(|x| !x.is_empty()).collect();
        if saw_claude && started.elapsed() > Duration::from_secs(8) && tail.last().is_some_and(|x| SHELL_PROMPT.is_match(x)) {
            let cause = tail[..tail.len() - 1].iter().rev().find(|x| !SHELL_PROMPT.is_match(x));
            let detail = match cause {
                Some(c) => format!("Claude Code se cerró: «{}»", util::trim(c.trim(), 160)),
                None => "Claude Code se cerró.".into(),
            };
            l.set(Some("error"), Some(Some(detail)));
            log_screen(l, Some(&text));
            return;
        }

        let mut dialog = false;
        // Una tecla por vuelta, mirando la pantalla entre una y otra. Si confirmar no surte efecto, se repite a los 5 s.
        let mut press = |key: Key| {
            let wait = Duration::from_secs(if key == Key::Enter { 5 } else { 1 });
            let confirmed = key == Key::Enter;
            if keys_sent < 20 && key_at.is_none_or(|t| t.elapsed() >= wait) {
                keys_sent += 1;
                // Tras moverse, la confirmación no espera: solo se espera entre dos confirmaciones.
                key_at = confirmed.then(Instant::now);
                console::send_keys(p.pid, &[key]);
            }
        };
        if let Some(key) = key_towards(&text, &COPY_OPTION).filter(|_| text.contains("This session belongs to another account")) {
            dialog = true;
            if l.allow_copy {
                l.set(
                    Some("copying"),
                    Some(Some(format!("Copiando la conversación a {}… (las grandes tardan unos minutos)", l.account_label))),
                );
                press(key);
            } else {
                l.set(Some("copy-needed"), Some(Some("La sesión es de otra cuenta: Claude pide confirmar la copia en la PC.".into())));
            }
        } else if let Some(key) = key_towards(&text, &TRUST_PROMPT) {
            dialog = true;
            if l.allow_trust {
                l.set(None, Some(Some("Confirmando la carpeta del proyecto…".into())));
                press(key);
            } else {
                l.set(Some("trust-needed"), Some(Some("Claude pide confiar en la carpeta en la PC.".into())));
            }
        } else if MENU_HINT.is_match(&text) {
            if let Some(sel) = SELECTED_OPTION.captures_iter(&text).last() {
                // Menú desconocido (p. ej. «retomar desde un resumen» en sesiones grandes, avisos de versión…).
                dialog = true;
                let opt = sel["opt"].trim().to_string();
                let question = question_above(&text, sel.get(0).unwrap().start()).unwrap_or_default();
                if last_change.elapsed() < Duration::from_secs(2) {
                    continue; // que termine de dibujarse
                }
                if UNSAFE_CHOICE.is_match(&opt) {
                    let q = if question.is_empty() { opt.as_str() } else { question.as_str() };
                    l.set(
                        None,
                        Some(Some(format!(
                            "Claude Code pregunta en la PC: «{}». La opción marcada es «{}»; no la elegí por seguridad.",
                            util::trim(q, 140),
                            util::trim(&opt, 60)
                        ))),
                    );
                } else if answered.insert(format!("{question}|{opt}")) {
                    l.set(None, Some(Some(format!("Claude Code preguntó «{}»: elegí «{}».", util::trim(&question, 100), util::trim(&opt, 60)))));
                    paths::log(format!("lanzamiento {}: menú «{question}» → «{opt}»", l.id));
                    console::send_keys(p.pid, &[Key::Enter]);
                }
            }
        }
        if dialog {
            quiet_since = None;
            continue;
        }

        // La interfaz de Claude Code ya está dibujada: conversación cargada.
        if !UI_READY.is_match(&text) {
            continue;
        }
        if matches!(l.status().as_str(), "starting" | "copying") {
            l.set(Some("ready"), Some(Some("Conversación cargada; activando Remote Control…".into())));
        }
        let q = *quiet_since.get_or_insert_with(Instant::now);
        // Sin avisos: se pide el enlace cuando la interfaz está quieta unos segundos, y una vez más a los 40 s.
        if !asked_link && q.elapsed() > Duration::from_secs(6) {
            asked_link = true;
            send_line(p.pid, "/remote-control");
        } else if asked_link && !asked_again && q.elapsed() > Duration::from_secs(46) {
            asked_again = true;
            l.set(None, Some(Some("Pidiendo el enlace de Remote Control otra vez…".into())));
            send_line(p.pid, "/remote-control");
        }
    }
    if l.st.lock().link.is_none() {
        let detail = match last_line(last_screen.as_deref()) {
            Some(x) => format!("No apareció el enlace de Remote Control. En pantalla: «{x}»"),
            None => "No apareció el enlace de Remote Control.".into(),
        };
        l.set(Some("error"), Some(Some(detail)));
        log_screen(l, last_screen.as_deref());
    }
}

// ───────────── git ─────────────

pub mod git {
    use super::*;

    const ID: [&str; 4] = ["-c", "user.name=Relevo", "-c", "user.email=relevo@localhost"];

    pub fn run(dir: &str, args: &[&str]) -> Result<String, String> {
        let o = orca::run_hidden(Path::new("git"), args, Some(Path::new(dir)), Duration::from_secs(30));
        if o.code != 0 {
            let why = if o.err.trim().is_empty() { "falló".to_string() } else { o.err.trim().to_string() };
            return Err(format!("git {}: {why}", args.first().unwrap_or(&"")));
        }
        Ok(o.out)
    }

    fn empty_commit(dir: &str, msg: &str) -> Result<(), String> {
        // Si el usuario ya configuró su nombre en git, se usa ese; si no, uno genérico.
        let has_identity = run(dir, &["config", "user.email"]).is_ok_and(|s| !s.trim().is_empty());
        let mut args: Vec<&str> = if has_identity { vec![] } else { ID.to_vec() };
        args.extend(["commit", "--allow-empty", "-m", msg]);
        run(dir, &args).map(|_| ())
    }

    /// Proyecto desde cero: `git init` y un commit vacío (los worktrees necesitan al menos uno).
    pub fn init(dir: &str) -> Result<(), String> {
        run(dir, &["init"])?;
        empty_commit(dir, "Proyecto creado con Relevo")
    }

    /// Carpeta de un worktree para `branch`: «<repo>.worktrees\<rama>». Se reutiliza si existe;
    /// si la rama existe se usa, si no se crea desde el HEAD actual.
    pub fn ensure_worktree(repo: &str, branch: &str) -> Result<String, String> {
        let repo = repo.trim_end_matches(['\\', '/']);
        let rp = Path::new(repo);
        let name = rp.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
        let path = rp.parent().unwrap_or(rp).join(format!("{name}.worktrees")).join(branch.replace('/', "-"));
        let ps = path.to_string_lossy().into_owned();
        if path.join(".git").exists() {
            return Ok(ps);
        }
        // El repositorio necesita al menos un commit para crear ramas.
        if run(repo, &["rev-parse", "--verify", "HEAD"]).is_err() {
            empty_commit(repo, "Inicio")?;
        }
        let exists = !run(repo, &["branch", "--list", branch])?.trim().is_empty();
        if exists {
            run(repo, &["worktree", "add", &ps, branch])?;
        } else {
            run(repo, &["worktree", "add", "-b", branch, &ps])?;
        }
        paths::log(format!("worktree {branch} en {ps}"));
        Ok(ps)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn menu_options() {
        let s = "¿Qué base de datos uso?\n❯ 1. PostgreSQL (recomendado)\n  2. SQLite\n  3. Type something.\nEnter to select · ↑/↓ to navigate · Esc to cancel";
        let (opts, sel) = super::menu(s).unwrap();
        assert_eq!(opts, ["PostgreSQL (recomendado)", "SQLite", "Type something."]);
        assert_eq!(sel, 0);
        let perm = " Do you want to proceed?\n   1. Yes\n ❯ 2. Yes, and don't ask again for git commands\n   3. No, and tell Claude what to do differently (esc)";
        let (opts, sel) = super::menu(perm).unwrap();
        assert_eq!((opts.len(), sel), (3, 1));
        // Una lista numerada en la respuesta de Claude no es un menú (nada marcado).
        assert!(super::menu("● Pasos:\n 1. Crear la tabla\n 2. Migrar").is_none());
    }

    #[test]
    fn trust_prompt_variants() {
        let new = " Trust this repository?\n\n ❯ No, exit\n   Yes, I trust this repository\n\n enter to confirm · esc to cancel";
        let old = " ❯ No, exit\n   Yes, I trust this folder";
        for t in [new, old] {
            assert_eq!(key_towards(t, &TRUST_PROMPT), Some(Key::Down));
        }
        let marked = "   No, exit\n ❯ Yes, I trust this folder\n\n enter to confirm · esc to cancel";
        assert_eq!(key_towards(marked, &TRUST_PROMPT), Some(Key::Enter));
        assert_eq!(key_towards("● Listo, npm test pasa.", &TRUST_PROMPT), None);
    }

    /// Menú de «otra cuenta» con la opción `sel` marcada, en el orden que usa cada versión de Claude Code.
    fn account_menu(options: &[&str], sel: usize) -> String {
        let opts: String = options.iter().enumerate().map(|(i, o)| format!("  {} {o}\n", if i == sel { '❯' } else { ' ' })).collect();
        format!("  charla anterior\n▔▔▔▔\n  This session belongs to another account\n\n  Started as    another account\n  Logged in as  ana@ejemplo.com\n\n{opts}\n  enter to confirm · esc to exit\n")
    }

    #[test]
    fn copy_is_reached_wherever_the_menu_starts() {
        let new = ["Exit Claude Code", "Change login", "Copy to ana@ejemplo.com and continue"];
        let old = ["Copy to ana@ejemplo.com and continue", "Change login", "Exit Claude Code"];
        for options in [new, old] {
            let copy = options.iter().position(|o| o.starts_with("Copy")).unwrap();
            for start in 0..3 {
                let mut sel = start;
                for _ in 0..3 {
                    match key_towards(&account_menu(&options, sel), &COPY_OPTION).unwrap() {
                        Key::Down => sel += 1,
                        Key::Up => sel -= 1,
                        Key::Enter => break,
                    }
                }
                assert_eq!(sel, copy, "desde {start}");
                assert_eq!(key_towards(&account_menu(&options, sel), &COPY_OPTION), Some(Key::Enter));
            }
        }
        assert!(stuck_in_menu(&account_menu(&new, 0)));
    }

    /// A mano, sobre una consola de verdad detenida en el aviso: llega hasta copiar y no confirma.
    /// `RELEVO_PID=<pid> cargo test real_menu -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_menu() {
        let pid: u32 = std::env::var("RELEVO_PID").unwrap().parse().unwrap();
        for _ in 0..6 {
            let key = key_towards(&console::read_tail(pid, 70).unwrap(), &COPY_OPTION).expect("no está el aviso");
            println!("{key:?}");
            if key == Key::Enter {
                return;
            }
            console::send_keys(pid, &[key]);
            std::thread::sleep(Duration::from_secs(1));
        }
        panic!("no llegó");
    }

    #[test]
    fn the_same_text_inside_the_chat_is_not_a_menu() {
        // Una conversación que habla de este aviso, con la interfaz normal al pie.
        let chat = format!("{}● Ya lo corregí.\n  Falta probarlo.\n  Uno\n  Dos\n  Tres\n  Cuatro\n────\n❯ \n────\n  ? for shortcuts\n", account_menu(&["Exit Claude Code", "Copy to ana@ejemplo.com and continue"], 0));
        assert_eq!(key_towards(&chat, &COPY_OPTION), None);
        assert!(!stuck_in_menu(&chat));
    }

    use super::*;

    /// Reinicio de Relevo con una consola de verdad abierta: se retoma con su piloto y su cuenta.
    #[test]
    fn open_sessions_survive_a_restart() {
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        let shell = console::spawn_visible("cmd.exe /k title Prueba de Relevo, reinicio", &dir, &[]).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        let started = console::started_at(shell.pid).unwrap();
        // El formato que deja la versión anterior: sin los campos que no conocía.
        let entry = |id: &str, started: u64| {
            json!({ "id": id, "session_id": "prueba-1234", "account_id": "system", "account_label": "ana", "title": "Largo", "started_at": 1_798_260_000_000i64,
                "config_dir": dir, "is_new": false, "cwd": dir, "work_dir": dir, "prompt": null, "model": null, "branch": null, "process_started": started,
                "state": { "pid": shell.pid, "status": "remote", "link": null, "autopilot": false, "pilot": "off", "nudges": 8, "max_nudges": 22 } })
        };
        paths::write_atomic(&sessions_file(), &json!([entry("sigue", started), entry("otro-proceso", started + 1)]).to_string()).unwrap();
        restore();
        let l = get("sigue").expect("no se retomó");
        let s = l.st.lock().clone();
        assert_eq!((s.nudges, s.max_nudges, s.pilot.as_str(), s.autopilot), (8, 22, "off", false));
        assert_eq!(l.started_at.timestamp_millis(), 1_798_260_000_000);
        assert!(get("otro-proceso").is_none(), "ese número ya es de otro proceso");
        // Un cambio en vivo queda guardado para el siguiente reinicio.
        pilot::set_max(&mut l.st.lock(), 30);
        save();
        let again: Vec<Saved> = serde_json::from_str(&std::fs::read_to_string(sessions_file()).unwrap()).unwrap();
        assert_eq!(again.iter().find(|x| x.id == "sigue").unwrap().state.max_nudges, 30);
        console::close(shell.pid);
        ALL.lock().remove("sigue");
        let _ = std::fs::remove_file(sessions_file());
    }

    #[test]
    fn finds_link() {
        let t = "algo\n/rc active · https://claude.ai/code/session_01AbC-x_9\n";
        assert_eq!(LINK.find(t).unwrap().as_str(), "https://claude.ai/code/session_01AbC-x_9");
    }

    #[test]
    fn menu_rules() {
        let screen = "Resume from summary?\n❯ 1. Resume from summary (recommended)\n  2. Resume full session\nEnter to confirm · Esc to cancel\n";
        assert!(MENU_HINT.is_match(screen));
        let sel = SELECTED_OPTION.captures_iter(screen).last().unwrap();
        assert_eq!(sel["opt"].trim(), "Resume from summary (recommended)");
        assert!(!UNSAFE_CHOICE.is_match(&sel["opt"]));
        assert_eq!(question_above(screen, sel.get(0).unwrap().start()).as_deref(), Some("Resume from summary?"));
        assert!(UNSAFE_CHOICE.is_match("No, exit"));
        assert!(UNSAFE_CHOICE.is_match("Cancelar"));
        assert!(!UNSAFE_CHOICE.is_match("Yes, continue"));
    }

    #[test]
    fn shell_prompt_detected() {
        assert!(SHELL_PROMPT.is_match(r"C:\Users\Ana\proyecto>"));
        assert!(!SHELL_PROMPT.is_match("> escribe algo"));
    }

    #[test]
    fn last_line_skips_rules() {
        assert_eq!(last_line(Some("hola mundo\n────────\n  \n")).as_deref(), Some("hola mundo"));
    }

    #[test]
    fn git_worktree_flow() {
        let base = std::env::temp_dir().join(format!("relevo-git-{}", util::random_hex(4)));
        let repo = base.join("proyecto");
        std::fs::create_dir_all(&repo).unwrap();
        let r = repo.to_string_lossy().into_owned();
        if git::run(&r, &["--version"]).is_err() {
            return; // sin git en el equipo de pruebas
        }
        git::init(&r).unwrap();
        let wt = git::ensure_worktree(&r, "feature/demo").unwrap();
        assert!(Path::new(&wt).join(".git").exists());
        assert_eq!(git::ensure_worktree(&r, "feature/demo").unwrap(), wt); // se reutiliza
        let _ = git::run(&r, &["worktree", "remove", "--force", &wt]);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn rejects_bad_input() {
        let a = Account { id: "x".into(), email: "x@y".into(), config_dir: "C:\\x".into(), is_system: true, org_uuid: None };
        assert!(start(&a, "../../etc", None, "t", false, false, false).is_err());
        assert!(start_new(&a, "C:\\no\\existe\\nunca", "", false, None, None).is_err());
        let tmp = std::env::temp_dir();
        let t = tmp.to_string_lossy();
        assert!(start_new(&a, &t, "", false, Some("gpt"), None).is_err());
        assert!(start_new(&a, &t, "", false, None, Some("../x")).is_err());
    }
}
