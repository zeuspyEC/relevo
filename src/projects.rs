//! Proyectos: los repositorios git de Documentos y su vínculo con GitHub.
//! - Local: rama, cambios sin guardar, último commit y conversaciones de cada repo (git en solo lectura).
//! - GitHub: tus repositorios (`gh repo list`), marcando cuáles ya están en esta PC.
//! - Clonar: solo repos de esa lista, con `gh repo clone`, en una carpeta nueva de Documentos.

use crate::{chats, paths, util};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REMOTE_TTL: Duration = Duration::from_secs(10 * 60);

fn run(dir: Option<&Path>, exe: &str, args: &[&str]) -> Option<String> {
    let mut c = Command::new(exe);
    // Nunca pedir usuario o contraseña en una consola invisible (se quedaría esperando).
    c.args(args).env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let o = c.output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// «owner/repo» de una URL de GitHub (https o ssh), si lo es.
pub fn github_slug(url: &str) -> Option<String> {
    let u = url.trim().trim_end_matches('/').trim_end_matches(".git");
    let rest = u
        .strip_prefix("https://github.com/")
        .or_else(|| u.strip_prefix("http://github.com/"))
        .or_else(|| u.strip_prefix("git@github.com:"))
        .or_else(|| u.strip_prefix("ssh://git@github.com/"))?;
    let mut parts = rest.split('/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !repo.is_empty() && parts.next().is_none()).then(|| format!("{owner}/{repo}"))
}

/// Carpetas candidatas: Documentos (primer nivel) y la estructura `Documents/github.com/<dueño>/<repo>`.
fn candidates() -> Vec<PathBuf> {
    let docs = paths::documents();
    let mut out = Vec::new();
    let subdirs = |p: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(p).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
    };
    for d in subdirs(&docs) {
        let name = d.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        // Restos de worktrees y carpetas ocultas no son proyectos.
        if name.ends_with(".worktrees") || name.starts_with('.') {
            continue;
        }
        if name == "github.com" {
            for owner in subdirs(&d) {
                out.extend(subdirs(&owner));
            }
        } else {
            out.push(d);
        }
    }
    out
}

pub fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Carpetas de Documentos que se pueden abrir (las del sistema sin acceso, como «Mi música», quedan fuera).
pub fn doc_folders() -> Vec<String> {
    candidates().into_iter().filter(|d| std::fs::read_dir(d).is_ok()).map(|d| d.to_string_lossy().into_owned()).collect()
}

/// Rutas de los proyectos locales (para permitirlas en «Nuevo chat»).
pub fn local_paths() -> Vec<String> {
    candidates().into_iter().filter(|d| is_repo(d)).map(|d| d.to_string_lossy().into_owned()).collect()
}

/// Última vez que se consultó GitHub por cada repo (`git fetch`), para no repetirlo en cada vistazo.
static FETCHED: LazyLock<Mutex<std::collections::HashMap<String, Instant>>> = LazyLock::new(Default::default);

static FETCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// ¿Se está consultando GitHub ahora mismo? (la app vuelve a pedir la lista al terminar).
pub fn checking() -> bool {
    FETCHING.load(std::sync::atomic::Ordering::SeqCst)
}

/// Lanza `fetch_all` en segundo plano (una sola vez a la vez) para no hacer esperar a la app.
fn fetch_in_background(dirs: Vec<PathBuf>) {
    use std::sync::atomic::Ordering;
    if FETCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        fetch_all(&dirs, false);
        FETCHING.store(false, Ordering::SeqCst);
    });
}

/// Trae las referencias de GitHub (solo lectura de tu trabajo: `git fetch` no toca tus archivos ni tu rama).
/// En paralelo y como mucho cada 10 minutos por repo, salvo que se pida.
fn fetch_all(dirs: &[PathBuf], force: bool) {
    let due: Vec<&PathBuf> = {
        let f = FETCHED.lock();
        dirs.iter().filter(|d| force || f.get(&d.to_string_lossy().to_string()).map(|t| t.elapsed() > REMOTE_TTL).unwrap_or(true)).collect()
    };
    std::thread::scope(|sc| {
        for d in due {
            sc.spawn(move || {
                let _ = run(Some(d), "git", &["fetch", "--quiet", "--prune"]);
                FETCHED.lock().insert(d.to_string_lossy().to_string(), Instant::now());
            });
        }
    });
}

/// (commits tuyos sin subir, commits de GitHub que te faltan) respecto a la rama remota; None sin rama remota.
fn ahead_behind(d: &Path) -> Option<(u32, u32)> {
    let s = run(Some(d), "git", &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"])?;
    let mut it = s.split_whitespace().map(|x| x.parse::<u32>().unwrap_or(0));
    Some((it.next()?, it.next()?))
}

fn local(fetch: bool) -> Vec<Value> {
    let recent = chats::recent(400);
    let repos: Vec<PathBuf> = candidates().into_iter().filter(|d| is_repo(d)).collect();
    if fetch {
        let due = {
            let f = FETCHED.lock();
            repos.iter().any(|d| f.get(&d.to_string_lossy().to_string()).map(|t| t.elapsed() > REMOTE_TTL).unwrap_or(true))
        };
        if due {
            fetch_in_background(repos.clone());
        }
    }
    // Un hilo por repo: cada comando git tarda ~0,15 s en Windows y en serie se acumulan.
    let recent = &recent;
    let mut out: Vec<(i64, Value)> = std::thread::scope(|sc| {
        let hs: Vec<_> = repos.into_iter().map(|d| sc.spawn(move || repo_info(&d, recent))).collect();
        hs.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|x| x.1).collect()
}

struct Status {
    branch: String,
    sync: Option<(u32, u32)>,
    dirty: usize,
}

/// Lee `git status --porcelain=v2 --branch`.
fn parse_status(s: &str) -> Status {
    let mut st = Status { branch: String::new(), sync: None, dirty: 0 };
    for l in s.lines() {
        if let Some(b) = l.strip_prefix("# branch.head ") {
            st.branch = if b == "(detached)" { "HEAD".into() } else { b.to_string() };
        } else if let Some(ab) = l.strip_prefix("# branch.ab ") {
            let mut it = ab.split_whitespace().map(|x| x.trim_start_matches(['+', '-']).parse::<u32>().unwrap_or(0));
            st.sync = Some((it.next().unwrap_or(0), it.next().unwrap_or(0)));
        } else if !l.starts_with('#') && !l.trim().is_empty() {
            st.dirty += 1;
        }
    }
    st
}

fn repo_info(d: &Path, recent: &[chats::ChatInfo]) -> (i64, Value) {
    {
        let p = d.to_string_lossy().into_owned();
        // Una sola llamada da rama, adelanto/atraso frente a GitHub y archivos cambiados.
        let st = parse_status(&run(Some(d), "git", &["status", "--porcelain=v2", "--branch"]).unwrap_or_default());
        let (branch, dirty) = (st.branch, st.dirty);
        let remote = run(Some(d), "git", &["config", "--get", "remote.origin.url"]);
        let (last_at, subject) = run(Some(d), "git", &["log", "-1", "--format=%ct%x1f%s"])
            .and_then(|s| s.split_once('\u{1f}').map(|(a, b)| (a.parse::<i64>().unwrap_or(0), b.to_string())))
            .unwrap_or((0, String::new()));
        let lower = p.to_lowercase();
        let inside = format!("{lower}\\");
        let worktrees = format!("{lower}.worktrees");
        let n_chats = recent
            .iter()
            .filter(|c| {
                c.cwd.as_deref().map(|w| {
                    let w = w.to_lowercase();
                    w == lower || w.starts_with(&inside) || w.starts_with(&worktrees)
                }) == Some(true)
            })
            .count();
        let github = remote.as_deref().and_then(github_slug);
        let sync = st.sync;
        // Estado frente a GitHub: al día, atrasado (se puede actualizar sin riesgo), con cambios propios…
        let state = match (sync, dirty) {
            (None, _) => "sin-remoto",
            (Some((0, 0)), _) => "al-dia",
            (Some((0, _)), 0) => "atrasado",
            (Some((0, _)), _) => "atrasado-con-cambios",
            (Some((_, 0)), _) => "sin-subir",
            _ => "divergente",
        };
        (
            last_at,
            json!({
                "name": d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "path": p, "branch": branch, "remote": remote.map(|r| util::trim(&r, 200)), "github": github,
                "dirty": dirty, "ahead": sync.map(|x| x.0), "behind": sync.map(|x| x.1), "sync": state, "lastAt": last_at * 1000, "lastSubject": util::trim(&subject, 120), "chats": n_chats,
            }),
        )
    }
}

struct RemoteCache {
    at: Option<Instant>,
    repos: Vec<Value>,
    error: Option<String>,
}
static REMOTE: LazyLock<Mutex<RemoteCache>> = LazyLock::new(|| Mutex::new(RemoteCache { at: None, repos: vec![], error: None }));

/// Tus repositorios de GitHub (requiere `gh` con sesión iniciada en esta PC). Se guardan 10 minutos.
fn remote(force: bool) -> (Vec<Value>, Option<String>) {
    {
        let c = REMOTE.lock();
        // Un error se reintenta al minuto; una lista buena se guarda 10 minutos.
        let ttl = if c.error.is_some() { Duration::from_secs(60) } else { REMOTE_TTL };
        if !force && c.at.map(|t| t.elapsed() < ttl).unwrap_or(false) {
            return (c.repos.clone(), c.error.clone());
        }
    }
    let fields = "name,nameWithOwner,url,description,isPrivate,primaryLanguage,updatedAt";
    let out = Command::new("gh")
        .args(["repo", "list", "--limit", "100", "--json", fields])
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let result = match out {
        Err(_) => Err("Para ver tus repos de GitHub instala GitHub CLI (gh) en la PC e inicia sesión con «gh auth login».".to_string()),
        Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
        Ok(o) => {
            let e = String::from_utf8_lossy(&o.stderr).to_lowercase();
            Err(if e.contains("auth login") || e.contains("not logged") {
                "GitHub CLI no tiene sesión: en la PC ejecuta «gh auth login».".to_string()
            } else if e.contains("connect") || e.contains("timeout") || e.contains("resolve") {
                "La PC no pudo conectarse con GitHub ahora; se reintenta en un minuto.".to_string()
            } else {
                format!("GitHub CLI falló: {}", util::trim(e.trim(), 200))
            })
        }
    };
    let (repos, error) = match result.map_err(Some) {
        Ok(s) => match serde_json::from_str::<Vec<Value>>(&s) {
            Ok(list) => (
                list.into_iter()
                    .map(|r| {
                        json!({
                            "name": r["name"], "nameWithOwner": r["nameWithOwner"], "url": r["url"],
                            "description": r["description"].as_str().map(|d| util::trim(d, 160)),
                            "private": r["isPrivate"], "language": r["primaryLanguage"]["name"], "updatedAt": r["updatedAt"],
                        })
                    })
                    .collect(),
                None,
            ),
            Err(_) => (vec![], Some("No entendí la respuesta de GitHub CLI.".to_string())),
        },
        Err(e) => (vec![], e),
    };
    let mut c = REMOTE.lock();
    *c = RemoteCache { at: Some(Instant::now()), repos: repos.clone(), error: error.clone() };
    (repos, error)
}

/// Proyectos ocultos por el usuario (nombre en minúsculas), en `%LOCALAPPDATA%\Relevo\proyectos-ocultos.json`.
fn hidden_path() -> PathBuf {
    paths::root().join("proyectos-ocultos.json")
}
fn hidden() -> Vec<String> {
    std::fs::read_to_string(hidden_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Oculta o vuelve a mostrar un proyecto por su nombre (afecta a la pestaña local y a la de GitHub).
pub fn set_hidden(name: &str, hide: bool) -> Result<(), String> {
    let n = name.trim().to_lowercase();
    if n.is_empty() || n.len() > 120 {
        return Err("Nombre de proyecto no válido.".into());
    }
    let mut h = hidden();
    h.retain(|x| x != &n);
    if hide {
        h.push(n);
    }
    std::fs::write(hidden_path(), serde_json::to_string_pretty(&h).unwrap_or_default()).map_err(|e| format!("No pude guardar: {e}"))
}

/// Lista completa: proyectos locales y repos de GitHub, vinculados por «dueño/repo».
pub fn list(force: bool) -> Value {
    if force {
        FETCHED.lock().clear();
    }
    let local = local(true);
    let (mut repos, error) = remote(force);
    for r in &mut repos {
        let slug = r["nameWithOwner"].as_str().unwrap_or_default().to_lowercase();
        let here = local.iter().find(|l| l["github"].as_str().map(|g| g.to_lowercase() == slug).unwrap_or(false));
        r["local"] = here.map(|l| l["path"].clone()).unwrap_or(Value::Null);
        // Carpeta con el mismo nombre en Documentos pero sin ese repo (p. ej. sin git): no se puede clonar encima.
        if here.is_none() {
            let d = paths::documents().join(r["name"].as_str().unwrap_or_default());
            if r["name"].as_str().map(|n| !n.is_empty()).unwrap_or(false) && d.is_dir() {
                r["folder"] = json!(d.to_string_lossy());
            }
        }
    }
    let hid = hidden();
    let is_hidden = |v: &Value| v["name"].as_str().map(|n| hid.contains(&n.to_lowercase())).unwrap_or(false);
    let (local, repos): (Vec<Value>, Vec<Value>) = (local.into_iter().filter(|v| !is_hidden(v)).collect(), repos.into_iter().filter(|v| !is_hidden(v)).collect());
    json!({ "local": local, "github": repos, "githubError": error, "hidden": hid, "checking": checking() })
}

/// Clona en Documentos un repo de TU lista de GitHub (nunca una URL arbitraria).
pub fn clone(name_with_owner: &str) -> Result<String, String> {
    let (repos, error) = remote(false);
    if let Some(e) = error {
        return Err(e);
    }
    let Some(r) = repos.iter().find(|r| r["nameWithOwner"].as_str() == Some(name_with_owner)) else {
        return Err("Ese repositorio no está en tu lista de GitHub.".into());
    };
    let name = r["name"].as_str().unwrap_or_default();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) || name.starts_with('.') {
        return Err("Nombre de repositorio no válido.".into());
    }
    let dest = paths::documents().join(name);
    if dest.exists() {
        return Err(format!("Ya existe una carpeta «{name}» en Documentos."));
    }
    let d = dest.to_string_lossy().into_owned();
    let o = Command::new("gh")
        .args(["repo", "clone", name_with_owner, &d])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("No pude ejecutar gh: {e}"))?;
    if !o.status.success() {
        return Err(format!("No se pudo clonar: {}", util::trim(String::from_utf8_lossy(&o.stderr).trim(), 300)));
    }
    paths::log(format!("proyectos: clonado {name_with_owner} en {d}"));
    Ok(d)
}

/// Trae lo nuevo de GitHub a tu copia, solo si es seguro: sin cambios sin guardar y sin commits propios
/// sin subir (`git pull --ff-only`: nunca mezcla ni pisa tu trabajo).
pub fn update(path: &str) -> Result<String, String> {
    let Some(d) = local_paths().into_iter().find(|p| p.eq_ignore_ascii_case(path)) else {
        return Err("Ese proyecto no está en Documentos.".into());
    };
    let d = PathBuf::from(d);
    let dirty = run(Some(&d), "git", &["status", "--porcelain"]).map(|s| s.lines().any(|l| !l.trim().is_empty())).unwrap_or(true);
    if dirty {
        return Err("Tienes cambios sin guardar en ese proyecto: no actualizo para no pisarlos. Haz commit o guárdalos primero.".into());
    }
    let _ = run(Some(&d), "git", &["fetch", "--quiet", "--prune"]);
    match ahead_behind(&d) {
        None => return Err("La rama no sigue a una rama de GitHub.".into()),
        Some((0, 0)) => return Ok("Ya estaba al día.".into()),
        Some((a, _)) if a > 0 => return Err(format!("Tienes {a} commit(s) sin subir: no actualizo para no mezclar. Súbelos o resuélvelo en la PC.")),
        _ => {}
    }
    let o = Command::new("git")
        .args(["pull", "--ff-only", "--quiet"])
        .current_dir(&d)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("No pude ejecutar git: {e}"))?;
    if !o.status.success() {
        return Err(format!("No se pudo actualizar: {}", util::trim(String::from_utf8_lossy(&o.stderr).trim(), 300)));
    }
    FETCHED.lock().remove(&d.to_string_lossy().to_string());
    paths::log(format!("proyectos: actualizado {}", d.display()));
    Ok("Actualizado con lo último de GitHub.".into())
}

#[cfg(test)]
mod tests {
    use super::github_slug;

    #[test]
    fn status_v2() {
        let st = super::parse_status("# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -5\n1 .M N... 100644 100644 100644 a b src/x.rs\n? nuevo.txt\n");
        assert_eq!((st.branch.as_str(), st.sync, st.dirty), ("main", Some((2, 5)), 2));
        let st = super::parse_status("# branch.oid abc\n# branch.head solo-local\n");
        assert_eq!((st.sync, st.dirty), (None, 0));
    }

    #[test]
    fn slugs() {
        assert_eq!(github_slug("https://github.com/ana/relevo.git").as_deref(), Some("ana/relevo"));
        assert_eq!(github_slug("git@github.com:ana/relevo.git").as_deref(), Some("ana/relevo"));
        assert_eq!(github_slug("https://github.com/ana/relevo/").as_deref(), Some("ana/relevo"));
        assert_eq!(github_slug("https://gitlab.com/ana/relevo"), None);
        assert_eq!(github_slug("https://github.com/ana"), None);
    }
}
