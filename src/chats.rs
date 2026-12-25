//! Conversaciones de Claude Code de todos los perfiles del equipo (`~/.claude` y los de Orca, enlazados o no).
//! De cada archivo se lee el principio (dueño, carpeta, primer mensaje) y el final (nombre vigente, último mensaje).

use crate::{console, demo, paths, util};
use chrono::{DateTime, Local};
use parking_lot::Mutex;
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct ChatInfo {
    pub session_id: String,
    pub cwd: Option<String>,
    pub title: String,
    pub owner_org: Option<String>,
    pub last_activity: DateTime<Local>,
    pub last_prompt: Option<String>,
    pub file: PathBuf,
    pub size: u64,
    /// Un proceso de Claude Code la tiene abierta ahora.
    pub open: bool,
}

impl ChatInfo {
    pub fn folder(&self) -> String {
        match &self.cwd {
            None => "(sin carpeta)".into(),
            Some(c) => Path::new(c.trim_end_matches(['\\', '/'])).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| c.clone()),
        }
    }
    /// Abierta en otra ventana, o con actividad en los últimos 2 minutos (probablemente también).
    pub fn active_now(&self) -> bool { self.open || Local::now() - self.last_activity < chrono::Duration::minutes(2) }
}

static CACHE: LazyLock<Mutex<HashMap<PathBuf, (SystemTime, Option<ChatInfo>)>>> = LazyLock::new(Default::default);
static SLASH_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/\S+$").unwrap());
static ATTACHED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"@"[^"]*""#).unwrap());
static PASTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?pasted_content[^>]*>").unwrap());

/// Carpetas de configuración de Claude Code en este equipo: la normal, las `~/.claude-*` y los perfiles de Orca.
fn config_dirs() -> Vec<PathBuf> {
    let subdirs = |p: PathBuf| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path());
    let mut out = vec![paths::system_default_config_dir()];
    out.extend(subdirs(paths::home()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".claude-"))));
    if let Some(roaming) = std::env::var_os("APPDATA") {
        out.extend(subdirs(PathBuf::from(roaming).join(r"orca\claude-profiles")).map(|p| p.join("home")));
    }
    out
}

/// Carpetas `projects` distintas. Orca suele enlazar la de cada perfil a `~/.claude/projects`: esas cuentan una vez.
fn unique_roots(configs: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    configs.iter().map(|c| c.join("projects")).filter(|p| p.canonicalize().is_ok_and(|real| seen.insert(real))).collect()
}

pub fn recent(max: usize) -> Vec<ChatInfo> {
    if demo::on() {
        return demo::chats().into_iter().take(max).collect();
    }
    let configs = config_dirs();
    let mut out = scan(&unique_roots(&configs), max);
    let open = open_sessions(&configs);
    for c in &mut out { c.open = open.contains(&c.session_id); }
    out
}

/// Conversaciones de esas carpetas, de la más reciente a la más antigua. No hay tope de archivos revisados: los
/// resúmenes automáticos se acumulan y dejarían fuera conversaciones reales (lo ya leído sale de la caché).
fn scan(roots: &[PathBuf], max: usize) -> Vec<ChatInfo> {
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    for d in roots.iter().filter_map(|r| std::fs::read_dir(r).ok()).flatten().flatten() {
        if d.file_name().to_string_lossy().to_lowercase().contains("claude-mem-observer") { continue; }
        let Ok(entries) = std::fs::read_dir(d.path()) else { continue };
        for f in entries.flatten() {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "jsonl") {
                if let Ok(m) = f.metadata().and_then(|m| m.modified()) { files.push((m, p)); }
            }
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    // Copias de una misma conversación en perfiles separados: vale la más reciente.
    let mut seen = HashSet::new();
    files.into_iter().filter_map(|(stamp, p)| get(&p, stamp)).filter(|c| seen.insert(c.session_id.to_lowercase())).take(max).collect()
}

pub fn find(session_id: &str) -> Option<ChatInfo> {
    recent(usize::MAX).into_iter().find(|c| c.session_id.eq_ignore_ascii_case(session_id))
}

/// Sesiones abiertas ahora mismo: Claude Code anota cada una en `sessions\<pid>.json` de su perfil.
fn open_sessions(configs: &[PathBuf]) -> HashSet<String> {
    let mut out = HashSet::new();
    for f in configs.iter().filter_map(|c| std::fs::read_dir(c.join("sessions")).ok()).flatten().flatten() {
        if f.path().extension().is_none_or(|e| e != "json") { continue; }
        let Some(v) = std::fs::read(f.path()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
        let (Some(pid), Some(sid)) = (v["pid"].as_u64(), v["sessionId"].as_str()) else { continue };
        // Tras un reinicio quedan anotaciones viejas y Windows reutiliza los pid: se compara la hora de inicio.
        let started = v["procStart"].as_str().and_then(|s| s.parse::<u64>().ok());
        if console::started_at(pid as u32).is_some_and(|t| started.is_none_or(|s| s == t)) { out.insert(sid.to_string()); }
    }
    out
}

/// Deja la conversación al alcance del perfil `config_dir`. Casi siempre ya lo está (carpeta enlazada); si vive solo
/// en otro perfil, se copia y el original no se toca. Nunca pisa una versión con mensajes propios.
pub fn make_visible(chat: &ChatInfo, config_dir: &str) -> Result<(), String> {
    let src = &chat.file;
    let (Some(name), Some(folder)) = (src.file_name(), src.parent().and_then(Path::file_name)) else {
        return Err("Ruta de conversación no válida.".into());
    };
    let dir = Path::new(config_dir).join("projects").join(folder);
    let dst = dir.join(name);
    if dst.is_file() {
        if same_file(src, &dst) { return Ok(()); }
        match is_prefix(&dst, src) {
            Ok(true) => {}
            Ok(false) => return Err("Esa cuenta ya tiene otra versión de esta conversación, con mensajes distintos. Ábrela con la cuenta que la creó.".into()),
            Err(e) => return Err(format!("No pude comparar la conversación: {e}")),
        }
    }
    let copy = || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        let tmp = dst.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::copy(src, &tmp).and_then(|_| std::fs::rename(&tmp, &dst)).inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })?;
        // Resultados largos y subagentes, en una carpeta junto al archivo.
        copy_missing(&src.with_extension(""), &dst.with_extension(""))
    };
    copy().map_err(|e| format!("No pude copiar la conversación al perfil de esa cuenta: {e}"))?;
    paths::log(format!("conversación {} copiada a {}", chat.session_id, dir.display()));
    Ok(())
}

fn same_file(a: &Path, b: &Path) -> bool { matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y) }

/// ¿`short` es el comienzo exacto de `long`? (una copia anterior a la que solo le faltan mensajes)
fn is_prefix(short: &Path, long: &Path) -> std::io::Result<bool> {
    let (a, b) = (std::fs::File::open(short)?, std::fs::File::open(long)?);
    let len = a.metadata()?.len();
    if len > b.metadata()?.len() { return Ok(false); }
    let (mut a, mut b) = (BufReader::with_capacity(1 << 16, a), BufReader::with_capacity(1 << 16, b.take(len)));
    loop {
        let (x, y) = (a.fill_buf()?, b.fill_buf()?);
        let n = x.len().min(y.len());
        if n == 0 { return Ok(x.is_empty() && y.is_empty()); }
        if x[..n] != y[..n] { return Ok(false); }
        a.consume(n);
        b.consume(n);
    }
}

fn copy_missing(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() { return Ok(()); }
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dst = to.join(e.file_name());
        if e.file_type()?.is_dir() { copy_missing(&e.path(), &dst)?; } else if !dst.exists() { std::fs::copy(e.path(), dst)?; }
    }
    Ok(())
}

fn get(path: &Path, stamp: SystemTime) -> Option<ChatInfo> {
    if let Some((s, info)) = CACHE.lock().get(path) {
        if *s == stamp { return info.clone(); }
    }
    let info = parse(path, stamp);
    CACHE.lock().insert(path.to_path_buf(), (stamp, info.clone()));
    info
}

fn str_of(v: &Value, k: &str) -> Option<String> { v.get(k)?.as_str().map(str::to_string) }

/// Datos que Claude Code repite cada tanto en el archivo; vale siempre el último.
#[derive(Default, Debug)]
struct Marks {
    custom: Option<String>,
    ai: Option<String>,
    prompt: Option<String>,
    entry: Option<String>,
}

impl Marks {
    fn take(&mut self, o: &Value) {
        let text = |k: &str| str_of(o, k).map(|t| util::squash(&t)).filter(|t| !t.is_empty());
        match o.get("type").and_then(Value::as_str).unwrap_or("") {
            "custom-title" => self.custom = text("customTitle").or(self.custom.take()),
            "ai-title" => self.ai = text("aiTitle").or(self.ai.take()),
            "summary" => self.ai = text("summary").or(self.ai.take()),
            "last-prompt" => self.prompt = str_of(o, "lastPrompt").and_then(|t| clean(Some(&t))).or(self.prompt.take()),
            _ => {}
        }
        if let Some(e) = str_of(o, "entrypoint") { self.entry = Some(e); }
    }
}

/// Lee los últimos `bytes` del archivo. Solo interpreta las líneas que importan: hay conversaciones de cientos de MB.
fn read_marks(file: &mut std::fs::File, bytes: u64) -> std::io::Result<Marks> {
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(bytes)))?;
    let mut buf = Vec::new();
    file.take(bytes).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let mut marks = Marks::default();
    // Dentro de un mensaje las comillas van escapadas: estos patrones solo aparecen en los campos de verdad.
    for line in text.lines() {
        if [r#""type":"custom-title""#, r#""type":"ai-title""#, r#""type":"summary""#, r#""type":"last-prompt""#].iter().any(|k| line.contains(k)) {
            if let Ok(o) = serde_json::from_str::<Value>(line) { marks.take(&o); }
        }
    }
    let key = r#""entrypoint":""#;
    marks.entry = text.rfind(key).and_then(|i| text[i + key.len()..].split('"').next()).map(str::to_string);
    Ok(marks)
}

fn parse(path: &Path, stamp: SystemTime) -> Option<ChatInfo> {
    let session_id = path.file_stem()?.to_string_lossy().into_owned();
    let (mut cwd, mut owner, mut title) = (None, None, None);
    let mut head = Marks::default();
    let mut sidechain = false;
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut rd = BufReader::new(&mut file);
    let mut buf = Vec::new();
    for _ in 0..400 {
        buf.clear();
        match rd.read_until(b'\n', &mut buf) { Ok(0) | Err(_) => break, Ok(_) => {} }
        if buf.len() > 400_000 { continue; }
        // Una línea a medio escribir o dañada no invalida el resto.
        let Ok(o) = serde_json::from_slice::<Value>(&buf) else { continue };
        let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
        if ty == "session-owner" && owner.is_none() { owner = str_of(&o, "organizationUuid"); }
        head.take(&o);
        if cwd.is_none() { cwd = str_of(&o, "cwd"); }
        if o.get("isSidechain").and_then(Value::as_bool) == Some(true) { sidechain = true; }
        let flag = |k: &str| o.get(k).and_then(Value::as_bool) == Some(true);
        if title.is_none() && ty == "user" && !flag("isMeta") && !flag("isCompactSummary") {
            let content = &o["message"]["content"];
            let text = match content {
                Value::String(s) => Some(s.clone()),
                Value::Array(parts) => parts.iter().find(|p| p["type"] == "text").and_then(|p| p["text"].as_str()).map(str::to_string),
                _ => None,
            };
            title = clean(text.as_deref());
        }
        if owner.is_some() && cwd.is_some() && title.is_some() && head.entry.is_some() { break; }
    }
    drop(rd);
    // El nombre vigente está al final; si ahí solo hay salidas enormes, se mira un tramo mayor.
    let mut tail = read_marks(&mut file, 512 * 1024).unwrap_or_default();
    if tail.custom.is_none() && tail.ai.is_none() && size > 512 * 1024 {
        tail = read_marks(&mut file, 6 * 1024 * 1024).unwrap_or(tail);
    }
    // Solo conversaciones interactivas: fuera las de scripts/SDK y los bots de Orca (salvo que alguien las haya seguido a mano).
    if let Some(e) = tail.entry.or(head.entry) {
        if e.to_lowercase().starts_with("sdk") || e == "orca" { return None; }
    }
    // Mismo nombre que muestran Orca y `claude --resume`; sin nombre, el primer mensaje útil o el último.
    let last_prompt = tail.prompt.or(head.prompt);
    let named = tail.custom.or(tail.ai).or(head.custom).or(head.ai);
    if sidechain && title.is_none() && named.is_none() { return None; }
    let t = named.or(title).or_else(|| last_prompt.clone())?;
    Some(ChatInfo {
        session_id,
        cwd,
        title: util::trim(&t, 90),
        last_prompt: last_prompt.map(|p| util::trim(&p, 140)),
        owner_org: owner,
        last_activity: DateTime::<Local>::from(stamp),
        file: path.to_path_buf(),
        size,
        open: false,
    })
}

/// Un mensaje sirve como título si dice algo: fuera comandos, avisos internos y textos vacíos.
pub fn clean(text: Option<&str>) -> Option<String> {
    let t = text?.trim();
    if t.is_empty() || t.starts_with('<') || t.starts_with("Caveat:") || t.starts_with("This session is being continued") || t.starts_with("[Request interrupted") {
        return None;
    }
    // Texto pegado: se quitan las marcas y queda el contenido. De un adjunto (@"ruta") no queda nada.
    let t = util::squash(&ATTACHED.replace_all(&PASTED.replace_all(t, " "), " "));
    if t.chars().filter(|c| c.is_alphanumeric()).count() < 4 || SLASH_ONLY.is_match(&t) { return None; }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_rejects_noise() {
        for bad in ["", "ok", ".", "/login", "<command-name>/x</command-name>", "Caveat: algo", "[Request interrupted by user]", "This session is being continued from"] {
            assert_eq!(clean(Some(bad)), None, "{bad}");
        }
        assert_eq!(clean(Some("  Arregla   el\nlogin ")), Some("Arregla el login".into()));
        assert_eq!(clean(Some(r#"@"C:\x\foto.png""#)), None);
        assert_eq!(clean(Some(r#"@"C:\x\foto.png" revisa esto"#)), Some("revisa esto".into()));
        assert_eq!(clean(Some("haz esto: <pasted_content id=\"b5c6\"> AutoLab ESPE")), Some("haz esto: AutoLab ESPE".into()));
    }

    #[test]
    fn parses_session_file() {
        let dir = std::env::temp_dir().join(format!("relevo-test-{}", util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("1234abcd-0000.jsonl");
        std::fs::write(&f, concat!(
            r#"{"type":"session-owner","organizationUuid":"org-1"}"#, "\n",
            "{roto\n",
            r#"{"type":"user","cwd":"C:\\p\\demo","entrypoint":"cli","message":{"content":"ok"}}"#, "\n",
            r#"{"type":"user","message":{"content":[{"type":"text","text":"Haz la página de inicio"}]}}"#, "\n",
        )).unwrap();
        let c = parse(&f, SystemTime::now()).unwrap();
        assert_eq!(c.title, "Haz la página de inicio");
        assert_eq!(c.owner_org.as_deref(), Some("org-1"));
        assert_eq!(c.folder(), "demo");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn lab() -> PathBuf {
        let d = std::env::temp_dir().join(format!("relevo-test-{}", util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn put(root: &Path, id: &str, body: &str) -> PathBuf {
        let f = root.join(r"projects\C--p-demo").join(format!("{id}.jsonl"));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, body).unwrap();
        f
    }
    const USER: &str = "{\"type\":\"user\",\"cwd\":\"C:\\\\p\\\\demo\",\"entrypoint\":\"cli\",\"message\":{\"content\":\"Primer mensaje largo\"}}\n";

    #[test]
    fn uses_the_current_name_from_the_end() {
        let dir = lab();
        // Relleno mayor que el primer tramo: el nombre vigente queda lejos del principio y del final.
        let fill = format!("{{\"type\":\"assistant\",\"x\":\"{}\"}}\n", "a".repeat(700_000));
        let ai = |t: &str| format!("{{\"type\":\"ai-title\",\"aiTitle\":\"{t}\"}}\n");
        let f = put(&dir, "s1", &format!("{USER}{}{fill}{}{{\"type\":\"last-prompt\",\"lastPrompt\":\"Y ahora publica\"}}\n{fill}", ai("Viejo"), ai("Vigente")));
        let c = parse(&f, SystemTime::now()).unwrap();
        assert_eq!(c.title, "Vigente");
        assert_eq!(c.last_prompt.as_deref(), Some("Y ahora publica"));
        // El nombre puesto a mano gana; un texto que lo menciona dentro de un mensaje no cuenta.
        let f = put(&dir, "s2", &format!("{USER}{{\"type\":\"custom-title\",\"customTitle\":\"El mío\"}}\n{}{{\"type\":\"user\",\"message\":{{\"content\":\"\\\"type\\\":\\\"custom-title\\\"\"}}}}\n", ai("Automático")));
        assert_eq!(parse(&f, SystemTime::now()).unwrap().title, "El mío");
        // Sin nombre ni primer mensaje útil: el último mensaje. Sin nada: no es una conversación.
        let f = put(&dir, "s3", "{\"type\":\"last-prompt\",\"lastPrompt\":\"Sigue con la tesis\"}\n");
        assert_eq!(parse(&f, SystemTime::now()).unwrap().title, "Sigue con la tesis");
        assert!(parse(&put(&dir, "s4", "{\"type\":\"mode\"}\n"), SystemTime::now()).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn automatic_sessions_never_push_out_real_ones() {
        let dir = lab();
        put(&dir, "real", USER);
        std::thread::sleep(std::time::Duration::from_millis(30));
        for i in 0..30 { put(&dir, &format!("auto{i}"), &USER.replace("cli", "sdk-cli")); }
        let list = scan(&[dir.join("projects")], 5);
        assert_eq!(list.iter().map(|c| c.session_id.as_str()).collect::<Vec<_>>(), ["real"]);
        // Empezada por un script y seguida a mano: sí es una conversación.
        let f = put(&dir, "mixta", &format!("{}{USER}", USER.replace("cli", "sdk-cli")));
        assert!(parse(&f, SystemTime::now()).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn separate_profiles_are_joined_and_copied_without_losing_messages() {
        let (a, b) = (lab(), lab());
        let src = put(&a, "s1", &format!("{USER}{USER}"));
        put(&b, "s2", USER);
        let roots = unique_roots(&[a.clone(), b.clone(), a.clone(), a.join("no-existe")]);
        assert_eq!(roots.len(), 2);
        assert_eq!(scan(&roots, 10).len(), 2);

        let chat = parse(&src, SystemTime::now()).unwrap();
        let dst = b.join(r"projects\C--p-demo\s1.jsonl");
        let b_dir = b.to_string_lossy();
        make_visible(&chat, &a.to_string_lossy()).unwrap();
        make_visible(&chat, &b_dir).unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), std::fs::read(&dst).unwrap());
        assert_eq!(scan(&roots, 10).len(), 2, "la copia no se lista dos veces");
        // Copia atrasada: se pone al día. Con mensajes propios: no se toca.
        std::fs::write(&dst, USER).unwrap();
        make_visible(&chat, &b_dir).unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), std::fs::read(&dst).unwrap());
        std::fs::write(&dst, "otra cosa").unwrap();
        assert!(make_visible(&chat, &b_dir).is_err());
        assert_eq!(std::fs::read(&dst).unwrap(), b"otra cosa");
        for d in [a, b] { let _ = std::fs::remove_dir_all(d); }
    }

    #[test]
    fn detects_open_sessions() {
        let dir = lab();
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let pid = std::process::id();
        let real = console::started_at(pid).unwrap();
        let w = |n: &str, id: &str, start: u64| std::fs::write(dir.join("sessions").join(n), format!("{{\"pid\":{pid},\"sessionId\":\"{id}\",\"procStart\":\"{start}\"}}")).unwrap();
        w("1.json", "abierta", real);
        w("2.json", "pid-reutilizado", real - 1);
        assert_eq!(open_sessions(&[dir.clone()]), HashSet::from(["abierta".to_string()]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn skips_sdk_sessions() {
        let dir = std::env::temp_dir().join(format!("relevo-test-{}", util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("sdk.jsonl");
        std::fs::write(&f, r#"{"type":"user","entrypoint":"sdk-ts","message":{"content":"Resume este texto largo"}}"#).unwrap();
        assert!(parse(&f, SystemTime::now()).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
