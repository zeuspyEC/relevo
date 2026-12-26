//! Servidor HTTP para la app del celular y el panel de escritorio.
//!
//! - Siempre escucha en 127.0.0.1 (lo usa el panel de la bandeja).
//! - Si el acceso desde el celular está activo, escucha también en la IP de Tailscale (tráfico cifrado
//!   entre tus dispositivos). Si Tailscale se conecta más tarde o cambia de IP, se ajusta solo.
//! - Cada petición a `/api` exige la clave de emparejamiento; 8 fallos desde una IP la bloquean 15 min.
//! - `/api/desk/*` (ajustes de la PC) solo responde a peticiones desde la propia PC.

use crate::launcher::{self, git};
use crate::{chats, demo, paths, state, system};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path as UrlPath, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

struct Listeners {
    local: Option<(u16, oneshot::Sender<()>)>,
    tailscale: Option<(Ipv4Addr, u16, oneshot::Sender<()>)>,
    awake: bool,
    error: Option<String>,
}

static LISTENERS: Mutex<Listeners> = Mutex::new(Listeners { local: None, tailscale: None, awake: false, error: None });
static FAILURES: LazyLock<Mutex<HashMap<IpAddr, (u32, Instant)>>> = LazyLock::new(Default::default);

fn rt() -> &'static tokio::runtime::Runtime {
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("servidor")
            .build()
            .expect("no se pudo iniciar el servidor")
    })
}

pub fn port() -> u16 {
    state::app().settings.lock().remote_port
}

pub fn local_url() -> String {
    format!("http://127.0.0.1:{}", port())
}

/// Dirección para emparejar el celular (con la clave en el fragmento, que nunca viaja al servidor).
pub fn pair_url() -> Option<String> {
    let l = LISTENERS.lock();
    let (ip, port, _) = l.tailscale.as_ref()?;
    Some(format!("http://{ip}:{port}/#k={}", state::token()))
}

pub fn status() -> (bool, Option<String>, Option<String>) {
    let l = LISTENERS.lock();
    (l.local.is_some(), l.tailscale.as_ref().map(|(ip, p, _)| format!("http://{ip}:{p}")), l.error.clone())
}

fn bind(addr: SocketAddr) -> Result<oneshot::Sender<()>, String> {
    let std_listener = std::net::TcpListener::bind(addr).map_err(|e| format!("No pude abrir {addr}: {e}"))?;
    std_listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (tx, rx) = oneshot::channel::<()>();
    rt().spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(std_listener) {
            Ok(l) => l,
            Err(e) => {
                paths::log(format!("servidor {addr}: {e}"));
                return;
            }
        };
        let app = router().into_make_service_with_connect_info::<SocketAddr>();
        let r = axum::serve(listener, app).with_graceful_shutdown(async { let _ = rx.await; }).await;
        if let Err(e) = r {
            paths::log(format!("servidor {addr}: {e}"));
        }
    });
    paths::log(format!("servidor escuchando en http://{addr}"));
    Ok(tx)
}

/// Ajusta los puntos de escucha a la configuración y a la red actual. Se llama cada 15 s.
pub fn sync() {
    let (want_remote, port) = {
        let s = state::app().settings.lock();
        (s.remote_enabled, s.remote_port)
    };
    let mut l = LISTENERS.lock();
    let mut error = None;

    if l.local.as_ref().is_none_or(|(p, _)| *p != port) {
        if let Some((_, tx)) = l.local.take() {
            let _ = tx.send(());
        }
        match bind(SocketAddr::from(([127, 0, 0, 1], port))) {
            Ok(tx) => l.local = Some((port, tx)),
            Err(e) => error = Some(format!("{e}. ¿Hay otra copia de Relevo abierta?")),
        }
    }

    let ip = if want_remote { system::tailscale_ip() } else { None };
    let current = l.tailscale.as_ref().map(|(i, p, _)| (*i, *p));
    if current != ip.map(|i| (i, port)) {
        if let Some((_, _, tx)) = l.tailscale.take() {
            let _ = tx.send(());
            paths::log("servidor: se deja de escuchar en Tailscale");
        }
        if let Some(ip) = ip {
            match bind(SocketAddr::from((ip, port))) {
                Ok(tx) => l.tailscale = Some((ip, port, tx)),
                Err(e) => error = Some(e),
            }
        }
    }
    if want_remote && ip.is_none() && error.is_none() {
        error = Some("Tailscale no está conectado: el celular no podrá entrar hasta que lo esté.".into());
    }
    l.error = error;

    // La PC no se suspende si el celular puede entrar o si la cola tiene trabajo pendiente.
    let awake = l.tailscale.is_some() || crate::queue::active();
    if awake != l.awake {
        l.awake = awake;
        if let Some(u) = state::ui() {
            (u.keep_awake)(awake);
        }
    }
}

// ───────────── Rutas ─────────────

macro_rules! asset {
    ($path:literal, $file:literal, $mime:literal) => {
        (
            $path,
            get(|| async {
                let mut r = include_bytes!(concat!("../web/", $file)).as_slice().into_response();
                r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static($mime));
                if $mime.starts_with("font/") {
                    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=604800"));
                }
                r
            }),
        )
    };
}

fn router() -> Router {
    let assets = [
        asset!("/", "index.html", "text/html; charset=utf-8"),
        asset!("/app.js", "app.js", "text/javascript; charset=utf-8"),
        asset!("/app.css", "app.css", "text/css; charset=utf-8"),
        asset!("/manifest.webmanifest", "manifest.webmanifest", "application/manifest+json"),
        asset!("/icon.svg", "icon.svg", "image/svg+xml"),
        asset!("/fonts/SpaceGrotesk-Bold.ttf", "fonts/SpaceGrotesk-Bold.ttf", "font/ttf"),
        asset!("/fonts/SpaceGrotesk-Medium.ttf", "fonts/SpaceGrotesk-Medium.ttf", "font/ttf"),
        asset!("/fonts/JetBrainsMono-Regular.ttf", "fonts/JetBrainsMono-Regular.ttf", "font/ttf"),
        asset!("/fonts/JetBrainsMono-Bold.ttf", "fonts/JetBrainsMono-Bold.ttf", "font/ttf"),
    ];
    let mut r = Router::new();
    for (path, handler) in assets {
        r = r.route(path, handler);
    }
    r.route("/relevo.apk", get(apk))
        .route("/api/state", get(api_state))
        .route("/api/select", post(api_select))
        .route("/api/resume", post(api_resume))
        .route("/api/new", post(api_new))
        .route("/api/queue", post(api_queue_add))
        .route("/api/queue/{id}/{action}", post(api_queue_act))
        .route("/api/launch/{id}", get(api_launch))
        .route("/api/launch/{id}/retry", post(api_retry))
        .route("/api/launch/{id}/pilot", post(api_pilot))
        .route("/api/launch/{id}/reply", post(api_reply))
        .route("/api/projects", get(api_projects))
        .route("/api/projects/clone", post(api_projects_clone))
        .route("/api/projects/update", post(api_projects_update))
        .route("/api/projects/hide", post(api_projects_hide))
        .route("/api/desk", get(desk_state))
        .route("/api/desk/qr", get(desk_qr))
        .route("/api/desk/{action}", post(desk_action))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn(auth))
        .layer(middleware::from_fn(security_headers))
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'"),
    );
    h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    r
}

fn token_ok(given: &str, expected: &str) -> bool {
    // Comparación en tiempo constante.
    let (a, b) = (given.as_bytes(), expected.as_bytes());
    if a.len() != b.len() || b.is_empty() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn auth(ConnectInfo(addr): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    if !req.uri().path().starts_with("/api") {
        return next.run(req).await;
    }
    let ip = addr.ip();
    {
        let f = FAILURES.lock();
        if let Some((n, since)) = f.get(&ip) {
            if *n >= 8 && since.elapsed() < Duration::from_secs(15 * 60) {
                return StatusCode::TOO_MANY_REQUESTS.into_response();
            }
        }
    }
    let given = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !token_ok(given, &state::token()) {
        let mut f = FAILURES.lock();
        let e = f.entry(ip).or_insert((0, Instant::now()));
        if e.1.elapsed() > Duration::from_secs(15 * 60) {
            *e = (0, Instant::now());
        }
        e.0 += 1;
        drop(f);
        paths::log(format!("remoto: clave incorrecta desde {ip}"));
        return StatusCode::UNAUTHORIZED.into_response();
    }
    FAILURES.lock().remove(&ip);
    next.run(req).await
}

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({ "error": msg.into() }))).into_response()
}

fn body(bytes: &Bytes) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

/// Lee un campo aceptando camelCase o PascalCase (los clientes anteriores usaban ambos).
fn field<'a>(v: &'a Value, name: &str) -> &'a Value {
    let pascal: String = name.chars().take(1).flat_map(char::to_uppercase).chain(name.chars().skip(1)).collect();
    match v.get(name) {
        Some(x) if !x.is_null() => x,
        _ => v.get(&pascal).unwrap_or(&Value::Null),
    }
}
fn s_of(v: &Value, k: &str) -> Option<String> {
    field(v, k).as_str().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string)
}
fn b_of(v: &Value, k: &str) -> bool {
    field(v, k).as_bool().unwrap_or(false)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("tarea interrumpida")
}

fn apk_path() -> std::path::PathBuf {
    system::exe_dir().join("relevo.apk")
}

async fn apk() -> Response {
    match tokio::fs::read(apk_path()).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/vnd.android.package-archive"),
                (header::CONTENT_DISPOSITION, "attachment; filename=Relevo.apk"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn window_dto(w: &Option<crate::usage::UsageWindow>) -> Value {
    match w {
        None => Value::Null,
        Some(w) => json!({
            "pct": w.effective(),
            "resetsAt": if w.has_reset() { None } else { w.resets_at.map(|t| t.timestamp_millis()) },
        }),
    }
}

/// Carpetas donde se puede abrir un chat nuevo: las de tus conversaciones y Documentos.
fn allowed_folders() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let docs = paths::documents().to_string_lossy().into_owned();
    let cwds = chats::recent(200).into_iter().filter_map(|c| c.cwd);
    // Documentos, las carpetas de tus conversaciones, tus proyectos git y el resto de carpetas de Documentos.
    for d in std::iter::once(docs).chain(cwds).chain(crate::projects::local_paths()).chain(crate::projects::doc_folders()) {
        let d = d.trim_end_matches('\\').to_string();
        if Path::new(&d).is_dir() && !out.iter().any(|x| x.eq_ignore_ascii_case(&d)) {
            out.push(d);
        }
        if out.len() >= 80 {
            break;
        }
    }
    out
}

fn folder_name(d: &str) -> String {
    Path::new(d).file_name().map(|f| f.to_string_lossy().into_owned()).filter(|f| !f.is_empty()).unwrap_or_else(|| d.to_string())
}

fn is_local(addr: &SocketAddr) -> bool {
    addr.ip().is_loopback()
}

async fn api_state(ConnectInfo(addr): ConnectInfo<SocketAddr>) -> Response {
    let desk = is_local(&addr);
    let v = blocking(move || {
        let a = state::app();
        let snap = a.snap.read().clone();
        let accounts: Vec<Value> = snap
            .accounts
            .iter()
            .map(|x| {
                let u = crate::usage::UsageInfo::load(&x.normalized_dir());
                json!({
                    "id": x.id, "label": x.label(), "isSystem": x.is_system, "active": x.id == snap.active_id,
                    "updatedAt": u.as_ref().map(|u| u.updated_at.timestamp_millis()),
                    "fiveHour": window_dto(&u.as_ref().and_then(|u| u.five_hour.clone())),
                    "sevenDay": window_dto(&u.as_ref().and_then(|u| u.seven_day.clone())),
                    "pace": pace_dto(u.as_ref()),
                })
            })
            .collect();
        let chats: Vec<Value> = chats::recent(500)
            .into_iter()
            .map(|c| {
                let owner = snap.accounts.iter().find(|x| x.org_uuid.is_some() && x.org_uuid == c.owner_org).map(|x| x.id.clone());
                json!({
                    "sessionId": c.session_id, "title": c.title, "folder": c.folder(), "ownerId": owner,
                    "lastActivity": c.last_activity.timestamp_millis(), "activeNow": c.active_now(), "open": c.open,
                    "lastPrompt": c.last_prompt, "cwd": c.cwd, "file": c.file.to_string_lossy(), "size": c.size,
                })
            })
            .collect();
        let launches: Vec<Value> = launcher::recent().iter().take(10).map(|l| l.dto()).collect();
        let folders: Vec<Value> = if demo::on() {
            ["tienda-web", "api-reservas", "app-movil"].iter().map(|n| json!({ "path": format!(r"C:\proyectos\{n}"), "name": n, "git": true })).collect()
        } else {
            allowed_folders().iter().map(|d| json!({ "path": d, "name": folder_name(d), "git": launcher::is_git_repo(Path::new(d)) })).collect()
        };
        let pc = if demo::on() { "MI-PC".to_string() } else { std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into()) };
        json!({
            "pc": pc, "error": snap.error, "apk": apk_path().is_file(), "accounts": accounts, "chats": chats,
            "launches": launches, "queue": crate::queue::list(), "folders": folders, "models": launcher::MODELS, "desk": desk, "version": crate::VERSION,
        })
    })
    .await;
    Json(v).into_response()
}

async fn api_select(bytes: Bytes) -> Response {
    let v = body(&bytes);
    let Some(id) = s_of(&v, "accountId") else { return err(StatusCode::BAD_REQUEST, "Cuenta desconocida.") };
    if state::app().snap.read().get(&id).is_none() {
        return err(StatusCode::BAD_REQUEST, "Cuenta desconocida.");
    }
    match blocking(move || state::select_account(&id)).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_resume(bytes: Bytes) -> Response {
    let v = body(&bytes);
    let acct = s_of(&v, "accountId").and_then(|id| state::app().snap.read().get(&id).cloned());
    let Some(acct) = acct else { return err(StatusCode::BAD_REQUEST, "Cuenta desconocida.") };
    let Some(sid) = s_of(&v, "sessionId") else { return err(StatusCode::NOT_FOUND, "No encontré esa conversación en la PC.") };
    let (copy, trust, auto, force) = (b_of(&v, "allowCopy"), b_of(&v, "allowTrust"), b_of(&v, "autopilot"), b_of(&v, "force"));
    let terminal = b_of(&v, "terminal");
    blocking(move || {
        // La carpeta y el título salen del disco, nunca del cliente.
        let Some(chat) = chats::find(&sid) else { return err(StatusCode::NOT_FOUND, "No encontré esa conversación en la PC.") };
        // Control: Relevo solo interviene donde se lo pides. No abre una conversación que ya maneja,
        // ni una que está en uso en otra ventana salvo confirmación expresa.
        if let Some(open) = launcher::open_for_session(&chat.session_id) {
            return err(StatusCode::CONFLICT, format!("Esa conversación ya está abierta por Relevo («{}»).", open.title));
        }
        if chat.active_now() && !force {
            return err(StatusCode::CONFLICT, "Esa conversación está en uso en otra ventana de la PC. Confirma para abrirla igual.");
        }
        if !demo::on() {
            if let Err(e) = chats::make_visible(&chat, &acct.config_dir) {
                return err(StatusCode::CONFLICT, e);
            }
        }
        if terminal {
            return match launcher::open_terminal(&acct, &chat.session_id, chat.cwd.as_deref()) {
                Ok(()) => Json(json!({ "ok": true })).into_response(),
                Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
            };
        }
        match launcher::start(&acct, &chat.session_id, chat.cwd.as_deref(), &chat.title, copy, trust, auto) {
            Ok(l) => {
                if let Some(n) = max_nudges_of(&v) {
                    crate::pilot::set_max(&mut l.st.lock(), n);
                }
                state::notify("Relevo", &format!("Desde el celular: «{}» se abrió con {}.", chat.title, acct.label()), false);
                Json(l.dto()).into_response()
            }
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    })
    .await
}

/// Nombre de carpeta nueva: letras, números, espacio, - _ . (sin rutas).
pub fn safe_folder_name(raw: &str) -> Option<String> {
    let name: String = raw.trim().chars().filter(|c| c.is_alphanumeric() || " -_.".contains(*c)).collect();
    let name = name.trim_matches([' ', '.']).to_string();
    (!name.is_empty() && name.chars().count() <= 60).then_some(name)
}

/// Pronóstico de ritmo de una cuenta (5 h y semana).
fn pace_dto(u: Option<&crate::usage::UsageInfo>) -> Value {
    let now = chrono::Local::now();
    let f = |w: Option<&crate::usage::UsageWindow>, len| w.and_then(|w| crate::pace::forecast(w, len, now)).map(|f| f.dto());
    json!({
        "fiveHour": f(u.and_then(|u| u.five_hour.as_ref()), crate::pace::FIVE_HOURS),
        "sevenDay": f(u.and_then(|u| u.seven_day.as_ref()), crate::pace::SEVEN_DAYS),
    })
}

/// Carpeta pedida por el cliente: una de la lista permitida, o una nueva dentro de Documentos
/// (con git si se pidió). Nunca una ruta arbitraria.
fn resolve_dir(v: &Value) -> Result<String, Response> {
    let dir = if let Some(raw) = s_of(v, "newFolder") {
        let Some(name) = safe_folder_name(&raw) else {
            return Err(err(StatusCode::BAD_REQUEST, "Nombre de carpeta no válido (letras, números, espacio, - _ .)."));
        };
        if demo::on() {
            return Err(err(StatusCode::INTERNAL_SERVER_ERROR, "Modo demo: no se crean carpetas."));
        }
        let d = paths::documents().join(name);
        std::fs::create_dir_all(&d).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("No pude crear la carpeta: {e}")))?;
        d.to_string_lossy().into_owned()
    } else {
        let want = s_of(v, "folder").unwrap_or_default();
        match allowed_folders().into_iter().find(|d| d.eq_ignore_ascii_case(want.trim_end_matches('\\'))) {
            Some(d) => d,
            None => return Err(err(StatusCode::BAD_REQUEST, "Elige una carpeta de la lista.")),
        }
    };
    // Proyecto desde cero: si se pidió, se inicia git para poder trabajar en ramas.
    if b_of(v, "gitInit") && !launcher::is_git_repo(Path::new(&dir)) {
        git::init(&dir).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }
    Ok(dir)
}

async fn api_queue_add(bytes: Bytes) -> Response {
    let v = body(&bytes);
    let acct = s_of(&v, "accountId").and_then(|id| state::app().snap.read().get(&id).cloned());
    let Some(acct) = acct else { return err(StatusCode::BAD_REQUEST, "Cuenta desconocida.") };
    blocking(move || {
        if demo::on() {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "Modo demo: la cola no ejecuta tareas.");
        }
        let dir = match resolve_dir(&v) {
            Ok(d) => d,
            Err(r) => return r,
        };
        let task = crate::queue::NewTask {
            account: &acct,
            folder: dir,
            branch: s_of(&v, "branch"),
            model: s_of(&v, "model").map(|m| m.to_lowercase()),
            prompt: s_of(&v, "prompt").unwrap_or_default(),
            after_reset: b_of(&v, "afterReset"),
            max_nudges: max_nudges_of(&v),
        };
        match crate::queue::add(task) {
            Ok(t) => Json(t.dto(Some(acct.label()))).into_response(),
            Err(e) => err(StatusCode::BAD_REQUEST, e),
        }
    })
    .await
}

async fn api_queue_act(UrlPath((id, action)): UrlPath<(String, String)>) -> Response {
    match blocking(move || crate::queue::act(&id, &action)).await {
        Ok(()) => Json(json!({ "ok": true, "queue": blocking(crate::queue::list).await })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_new(bytes: Bytes) -> Response {
    let v = body(&bytes);
    let acct = s_of(&v, "accountId").and_then(|id| state::app().snap.read().get(&id).cloned());
    let Some(acct) = acct else { return err(StatusCode::BAD_REQUEST, "Cuenta desconocida.") };
    blocking(move || {
        if demo::on() {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "Modo demo: no se pueden abrir chats.");
        }
        let dir = match resolve_dir(&v) {
            Ok(d) => d,
            Err(r) => return r,
        };
        let prompt = s_of(&v, "prompt").unwrap_or_default();
        let (model, branch) = (s_of(&v, "model"), s_of(&v, "branch"));
        match launcher::start_new(&acct, &dir, &prompt, b_of(&v, "autopilot"), model.as_deref(), branch.as_deref()) {
            Ok(l) => {
                if let Some(n) = max_nudges_of(&v) {
                    crate::pilot::set_max(&mut l.st.lock(), n);
                }
                state::notify("Relevo", &format!("Desde el celular: chat nuevo en «{}» con {}.", folder_name(&dir), acct.label()), false);
                Json(l.dto()).into_response()
            }
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    })
    .await
}

async fn api_launch(UrlPath(id): UrlPath<String>) -> Response {
    match launcher::get(&id) {
        Some(l) => Json(l.dto()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn api_retry(UrlPath(id): UrlPath<String>) -> Response {
    let Some(old) = launcher::get(&id) else { return err(StatusCode::NOT_FOUND, "Ese relevo ya no existe.") };
    let Some(acct) = state::app().snap.read().get(&old.account_id).cloned() else {
        return err(StatusCode::BAD_REQUEST, "La cuenta ya no está disponible.");
    };
    blocking(move || {
        let cwd = if old.is_new { None } else { chats::find(&old.session_id).and_then(|c| c.cwd) };
        match launcher::retry(&old, &acct, cwd.as_deref()) {
            Ok(l) => Json(l.dto()).into_response(),
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    })
    .await
}

/// Proyectos de Documentos y tus repos de GitHub (`?refresh=1` vuelve a consultar GitHub).
async fn api_projects(req: Request) -> Response {
    let force = req.uri().query().map(|q| q.contains("refresh=1")).unwrap_or(false);
    if demo::on() {
        return Json(json!({ "local": [], "github": [], "githubError": null })).into_response();
    }
    Json(blocking(move || crate::projects::list(force)).await).into_response()
}

/// Clona en Documentos un repo de tu lista de GitHub.
async fn api_projects_clone(bytes: Bytes) -> Response {
    if demo::on() {
        return err(StatusCode::FORBIDDEN, "Modo demo: no se clona nada.");
    }
    let Some(repo) = s_of(&body(&bytes), "repo") else { return err(StatusCode::BAD_REQUEST, "Falta el repositorio.") };
    match blocking(move || crate::projects::clone(&repo)).await {
        Ok(path) => Json(json!({ "ok": true, "path": path, "projects": crate::projects::list(false) })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e),
    }
}

/// Oculta (`hide: true`) o vuelve a mostrar un proyecto por su nombre.
async fn api_projects_hide(bytes: Bytes) -> Response {
    let v = body(&bytes);
    let Some(name) = s_of(&v, "name") else { return err(StatusCode::BAD_REQUEST, "Falta el proyecto.") };
    let hide = b_of(&v, "hide");
    match blocking(move || crate::projects::set_hidden(&name, hide).map(|_| crate::projects::list(false))).await {
        Ok(projects) => Json(json!({ "ok": true, "projects": projects })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

/// Actualiza un proyecto con lo último de GitHub, solo si es seguro (ver projects::update).
async fn api_projects_update(bytes: Bytes) -> Response {
    if demo::on() {
        return err(StatusCode::FORBIDDEN, "Modo demo: no se actualiza nada.");
    }
    let Some(path) = s_of(&body(&bytes), "path") else { return err(StatusCode::BAD_REQUEST, "Falta el proyecto.") };
    match blocking(move || crate::projects::update(&path).map(|m| (m, crate::projects::list(false)))).await {
        Ok((msg, projects)) => Json(json!({ "ok": true, "message": msg, "projects": projects })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e),
    }
}

/// Contestarle a Claude desde Relevo: una opción del menú en pantalla o un mensaje.
async fn api_reply(UrlPath(id): UrlPath<String>, bytes: Bytes) -> Response {
    if demo::on() {
        return err(StatusCode::FORBIDDEN, "Modo demo: no se escribe en la PC.");
    }
    let Some(l) = launcher::get(&id) else { return StatusCode::NOT_FOUND.into_response() };
    let v = body(&bytes);
    let option = v.get("option").and_then(Value::as_str).map(str::to_string);
    let text = v.get("text").and_then(Value::as_str).map(|t| t.chars().take(4000).collect::<String>());
    let l2 = l.clone();
    let r = blocking(move || crate::pilot::reply(&l2, option.as_deref(), text.as_deref())).await;
    match r {
        Ok(_) => Json(l.dto()).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e),
    }
}

/// Enciende o pausa el piloto (`on`) y/o cambia cuántas veces puede pedir continuar (`maxNudges`), también en vivo.
async fn api_pilot(UrlPath(id): UrlPath<String>, bytes: Bytes) -> Response {
    let Some(l) = launcher::get(&id) else { return StatusCode::NOT_FOUND.into_response() };
    let v = body(&bytes);
    let (on, max) = (field(&v, "on").as_bool(), max_nudges_of(&v));
    if on.is_none() && max.is_none() {
        return err(StatusCode::BAD_REQUEST, "Falta qué cambiar del piloto.");
    }
    let note = {
        let mut s = l.st.lock();
        if let Some(n) = max {
            crate::pilot::set_max(&mut s, n);
        }
        if let Some(on) = on {
            crate::pilot::switch(&mut s, on);
        }
        format!("piloto {id}: {} ({}/{})", if s.autopilot { "encendido" } else { "pausado" }, s.nudges, s.max_nudges)
    };
    paths::log(note);
    blocking(launcher::save).await;
    Json(l.dto()).into_response()
}

fn max_nudges_of(v: &Value) -> Option<u32> {
    field(v, "maxNudges").as_u64().map(|n| n.min(crate::pilot::NUDGES_LIMIT as u64) as u32)
}

// ───────────── Panel de escritorio (solo desde esta PC) ─────────────

fn desk_json() -> Value {
    let a = state::app();
    let (local_ok, remote_url, error) = status();
    let s = a.settings.lock().clone();
    let snap = a.snap.read().clone();
    let meters = a.meters.read().clone();
    json!({
        "enabled": s.enabled,
        "autostart": system::autostart_enabled(),
        "alertPercent": s.alert_percent,
        "remote": { "on": s.remote_enabled, "url": remote_url, "tailscale": system::tailscale_ip().is_some(), "error": error, "local": local_ok },
        "meters": snap.accounts.iter().map(|x| json!({ "id": x.id, "label": x.label(), "connected": meters.get(&x.id).copied().unwrap_or(false) })).collect::<Vec<_>>(),
        "message": a.message.lock().clone(),
        "logFile": paths::log_file().to_string_lossy(),
        "version": crate::VERSION,
        "demo": demo::on(),
    })
}

async fn desk_state(ConnectInfo(addr): ConnectInfo<SocketAddr>) -> Response {
    if !is_local(&addr) {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(blocking(desk_json).await).into_response()
}

async fn desk_qr(ConnectInfo(addr): ConnectInfo<SocketAddr>) -> Response {
    if !is_local(&addr) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(url) = pair_url() else {
        return err(StatusCode::CONFLICT, "Activa el acceso desde el celular y conecta Tailscale para ver el QR.");
    };
    match qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M) {
        Ok(code) => {
            let svg = code
                .render::<qrcode::render::svg::Color>()
                .min_dimensions(260, 260)
                .dark_color(qrcode::render::svg::Color("#04060A"))
                .light_color(qrcode::render::svg::Color("#EAF6FF"))
                .quiet_zone(true)
                .build();
            let shown = url.split("#k=").next().unwrap_or("").to_string();
            Json(json!({ "svg": svg, "url": shown })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn desk_action(ConnectInfo(addr): ConnectInfo<SocketAddr>, UrlPath(action): UrlPath<String>, bytes: Bytes) -> Response {
    if !is_local(&addr) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let on = b_of(&body(&bytes), "on");
    let r: Result<Value, String> = blocking(move || {
        let ui = state::ui();
        match action.as_str() {
            "watch" => state::set_enabled(on),
            "autostart" => system::set_autostart(on)?,
            "remote" => state::set_remote(on),
            "newkey" => {
                let token = state::new_key();
                return Ok(json!({ "token": token, "desk": desk_json() }));
            }
            "meter" => {
                state::connect_meter(on);
            }
            "refresh" => state::refresh(true),
            "dismiss" => *state::app().message.lock() = None,
            "log" => system::open(&paths::log_file().to_string_lossy()),
            "hide" => {
                if let Some(u) = ui {
                    (u.hide_panel)();
                }
            }
            "exit" => {
                if let Some(u) = ui {
                    (u.exit)();
                }
            }
            _ => return Err("Acción desconocida.".into()),
        }
        Ok(desk_json())
    })
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(safe_folder_name("  mi app ").as_deref(), Some("mi app"));
        assert_eq!(safe_folder_name("..\\..\\Windows").as_deref(), Some("Windows"));
        assert_eq!(safe_folder_name("...").as_deref(), None);
        assert_eq!(safe_folder_name("a/b:c*d").as_deref(), Some("abcd"));
    }

    #[test]
    fn constant_time_token() {
        assert!(token_ok("abcdefghijklmnop", "abcdefghijklmnop"));
        assert!(!token_ok("abcdefghijklmnoq", "abcdefghijklmnop"));
        assert!(!token_ok("", ""));
        assert!(!token_ok("abc", "abcd"));
    }

    #[test]
    fn fields_accept_both_cases() {
        let v: Value = serde_json::from_str(r#"{"AccountId":"x","allowCopy":true}"#).unwrap();
        assert_eq!(s_of(&v, "accountId").as_deref(), Some("x"));
        assert!(b_of(&v, "allowCopy"));
        assert!(!b_of(&v, "autopilot"));
    }
}
