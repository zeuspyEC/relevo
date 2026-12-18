//! Conversaciones de Claude Code guardadas en `~/.claude/projects` (compartida por las cuentas vía Orca).
//! Solo se lee el principio de cada archivo: dueño, carpeta y primer mensaje útil como título.

use crate::{demo, paths, util};
use chrono::{DateTime, Local};
use parking_lot::Mutex;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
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
}

impl ChatInfo {
    pub fn folder(&self) -> String {
        match &self.cwd {
            None => "(sin carpeta)".into(),
            Some(c) => Path::new(c.trim_end_matches(['\\', '/'])).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| c.clone()),
        }
    }
    /// Con actividad en los últimos 2 minutos: probablemente abierta en otra ventana.
    pub fn active_now(&self) -> bool { Local::now() - self.last_activity < chrono::Duration::minutes(2) }
}

static CACHE: LazyLock<Mutex<HashMap<PathBuf, (SystemTime, Option<ChatInfo>)>>> = LazyLock::new(Default::default);
static SLASH_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/\S+$").unwrap());
static PASTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?pasted_content[^>]*>").unwrap());

pub fn projects_dir() -> PathBuf { paths::home().join(r".claude\projects") }

pub fn recent(max: usize) -> Vec<ChatInfo> {
    if demo::on() {
        return demo::chats().into_iter().take(max).collect();
    }
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    let Ok(dirs) = std::fs::read_dir(projects_dir()) else { return vec![] };
    for d in dirs.flatten() {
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
    let mut out = Vec::new();
    for (stamp, p) in files.into_iter().take(max * 2) {
        if let Some(info) = get(&p, stamp) { out.push(info); }
        if out.len() >= max { break; }
    }
    out
}

pub fn find(session_id: &str) -> Option<ChatInfo> {
    recent(300).into_iter().find(|c| c.session_id.eq_ignore_ascii_case(session_id))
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

fn parse(path: &Path, stamp: SystemTime) -> Option<ChatInfo> {
    let session_id = path.file_stem()?.to_string_lossy().into_owned();
    let (mut cwd, mut owner, mut title, mut custom, mut entry) = (None, None, None, None, None);
    let mut sidechain = false;
    let file = std::fs::File::open(path).ok()?;
    let mut rd = BufReader::new(file);
    let mut buf = Vec::new();
    for _ in 0..400 {
        buf.clear();
        match rd.read_until(b'\n', &mut buf) { Ok(0) | Err(_) => break, Ok(_) => {} }
        if buf.len() > 400_000 { continue; }
        // Una línea a medio escribir o dañada no invalida el resto.
        let Ok(o) = serde_json::from_slice::<Value>(&buf) else { continue };
        let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
        if ty == "session-owner" && owner.is_none() { owner = str_of(&o, "organizationUuid"); }
        if (ty == "custom-title" || ty == "summary") && custom.is_none() { custom = str_of(&o, "customTitle").or_else(|| str_of(&o, "summary")); }
        if cwd.is_none() { cwd = str_of(&o, "cwd"); }
        if entry.is_none() { entry = str_of(&o, "entrypoint"); }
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
        if owner.is_some() && cwd.is_some() && title.is_some() && entry.is_some() { break; }
    }
    if sidechain && title.is_none() { return None; }
    // Solo conversaciones interactivas: fuera las de scripts/SDK y los bots de Orca.
    if let Some(e) = &entry {
        if e.to_lowercase().starts_with("sdk") || e == "orca" { return None; }
    }
    let t = custom.or(title)?;
    Some(ChatInfo { session_id, cwd, title: util::trim(&t, 90), owner_org: owner, last_activity: DateTime::<Local>::from(stamp) })
}

/// Un mensaje sirve como título si dice algo: fuera comandos, avisos internos y textos vacíos.
pub fn clean(text: Option<&str>) -> Option<String> {
    let t = text?.trim();
    if t.is_empty() || t.starts_with('<') || t.starts_with("Caveat:") || t.starts_with("This session is being continued") || t.starts_with("[Request interrupted") {
        return None;
    }
    // Texto pegado: se quitan las marcas y queda el contenido.
    let t = util::squash(&PASTED.replace_all(t, " "));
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
