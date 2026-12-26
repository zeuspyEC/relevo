//! Estado central de Relevo: cuentas, consumo, medidor, avisos y el ciclo de actualización.
//! Lo comparten la bandeja (hilo de interfaz), el servidor (tokio) y los lanzamientos (hilos propios).

use crate::orca::{self, Snapshot};
use crate::settings::Settings;
use crate::usage::UsageInfo;
use crate::{demo, meter, paths, server, util};
use parking_lot::{Condvar, Mutex, RwLock};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// Lo que el núcleo necesita de la interfaz de bandeja. Todo debe poder llamarse desde cualquier hilo.
pub struct Ui {
    /// Globo de aviso: título, texto, ¿es advertencia?
    pub notify: Box<dyn Fn(&str, &str, bool) + Send + Sync>,
    /// El ícono/tooltip deben redibujarse.
    pub icon_changed: Box<dyn Fn() + Send + Sync>,
    /// Impedir (o volver a permitir) que Windows suspenda la PC.
    pub keep_awake: Box<dyn Fn(bool) + Send + Sync>,
    pub hide_panel: Box<dyn Fn() + Send + Sync>,
    pub exit: Box<dyn Fn() + Send + Sync>,
}

static UI: OnceLock<Ui> = OnceLock::new();
pub fn set_ui(ui: Ui) {
    let _ = UI.set(ui);
}
pub fn ui() -> Option<&'static Ui> {
    UI.get()
}

pub struct App {
    pub settings: Mutex<Settings>,
    pub snap: RwLock<Snapshot>,
    pub usage: RwLock<HashMap<String, Option<UsageInfo>>>,
    pub meters: RwLock<HashMap<String, bool>>,
    pub message: Mutex<Option<String>>,
    pub panel_visible: AtomicBool,
    trigger: Mutex<Option<bool>>,
    cv: Condvar,
    tick: AtomicU64,
}

static APP: OnceLock<App> = OnceLock::new();

pub fn app() -> &'static App {
    APP.get_or_init(|| App {
        settings: Mutex::new(Settings::load()),
        snap: RwLock::new(Snapshot::default()),
        usage: RwLock::new(HashMap::new()),
        meters: RwLock::new(HashMap::new()),
        message: Mutex::new(None),
        panel_visible: AtomicBool::new(false),
        trigger: Mutex::new(None),
        cv: Condvar::new(),
        tick: AtomicU64::new(0),
    })
}

pub fn set_message(msg: impl Into<String>) {
    *app().message.lock() = Some(msg.into());
}

/// Aviso en la bandeja (y en el registro).
pub fn notify(title: &str, text: &str, warning: bool) {
    paths::log(format!("aviso: {title} — {text}"));
    if let Some(u) = ui() {
        (u.notify)(title, text, warning);
    }
}

/// Pide una actualización sin esperar (la hace el hilo de fondo).
pub fn request_refresh(full: bool) {
    let a = app();
    let mut t = a.trigger.lock();
    *t = Some(t.unwrap_or(false) || full);
    a.cv.notify_one();
}

/// Hilo de fondo: actualiza cada 15 s o cuando se pide, y mantiene el servidor al día.
pub fn start_worker() {
    std::thread::Builder::new()
        .name("actualizar".into())
        .spawn(|| {
            let mut first = true;
            loop {
                let full = {
                    let a = app();
                    let mut t = a.trigger.lock();
                    if t.is_none() && !first {
                        a.cv.wait_for(&mut t, Duration::from_secs(15));
                    }
                    t.take().unwrap_or(false) || first
                };
                // Un fallo inesperado no debe matar el hilo: se registra y se sigue.
                let r = std::panic::catch_unwind(|| {
                    refresh(full);
                    crate::queue::tick();
                    crate::launcher::save();
                    server::sync();
                });
                if r.is_err() {
                    paths::log("actualizar: error inesperado (se reintenta en el siguiente ciclo)");
                }
                if first {
                    first = false;
                    remind_meter();
                }
            }
        })
        .expect("no se pudo crear el hilo de actualización");
}

fn remind_meter() {
    let a = app();
    let snap = a.snap.read();
    let meters = a.meters.read();
    if !demo::on() && !snap.accounts.is_empty() && snap.accounts.iter().any(|x| meters.get(&x.id) != Some(&true)) {
        notify("Falta conectar el medidor", "Abre Relevo y pulsa «Conectar medidor» para ver el consumo de tus cuentas.", false);
    }
}

pub fn refresh(full: bool) {
    let a = app();
    let tick = a.tick.fetch_add(1, Ordering::Relaxed) + 1;
    let enabled = a.settings.lock().enabled;
    if !enabled && !full && !a.panel_visible.load(Ordering::Relaxed) {
        return;
    }
    let empty = a.snap.read().accounts.is_empty();
    if full || tick % 4 == 0 || empty {
        let fresh = orca::list();
        // Un fallo puntual de Orca no vacía el panel: se conserva la última lista buena.
        if fresh.error.is_none() || empty {
            *a.snap.write() = fresh;
        } else {
            paths::log(format!("orca: {} (se mantiene la lista anterior)", fresh.error.unwrap_or_default()));
        }
        demo::set_orgs(a.snap.read().accounts.iter().map(|x| x.org_uuid.clone()).collect());
    }
    let accounts = a.snap.read().accounts.clone();
    let usage: HashMap<_, _> = accounts.iter().map(|x| (x.id.clone(), UsageInfo::load(&x.normalized_dir()))).collect();
    if !demo::on() {
        for x in &accounts {
            meter::upgrade_if_stale(&x.config_dir);
        }
    }
    let meters: HashMap<_, _> = accounts.iter().map(|x| (x.id.clone(), demo::on() || meter::is_connected(&x.config_dir))).collect();
    *a.usage.write() = usage;
    *a.meters.write() = meters;
    if enabled {
        check_alerts();
    }
    if let Some(u) = ui() {
        (u.icon_changed)();
    }
}

fn once(key: String) -> bool {
    let mut s = app().settings.lock();
    if s.notified.contains(&key) {
        return false;
    }
    s.notified.push(key);
    s.save();
    true
}

fn check_alerts() {
    let a = app();
    let accounts = a.snap.read().accounts.clone();
    let usage = a.usage.read().clone();
    let alert = a.settings.lock().alert_percent as f64;
    for acct in &accounts {
        let Some(Some(u)) = usage.get(&acct.id) else { continue };
        if chrono::Local::now() - u.updated_at > chrono::Duration::hours(12) {
            continue;
        }
        for (name, w) in [("de 5 horas", &u.five_hour), ("semanal", &u.seven_day)] {
            let Some(w) = w else { continue };
            let Some(p) = w.effective() else { continue };
            let reset_key = w.resets_at.map(|r| r.timestamp()).unwrap_or(0);
            let reset_txt = w.resets_at.map(|r| format!(" Se reinicia {}.", util::when(r))).unwrap_or_default();
            if p >= 100.0 {
                if once(format!("{}|{name}|full|{reset_key}", acct.id)) {
                    let others = others_summary(&acct.id, &accounts, &usage);
                    notify(
                        &format!("Límite {name} alcanzado"),
                        &format!("{} llegó al límite.{reset_txt}{others} Abre el panel para cambiar de cuenta y retomar la sesión.", acct.label()),
                        true,
                    );
                }
            } else if p >= alert && once(format!("{}|{name}|warn|{reset_key}", acct.id)) {
                notify(
                    &format!("{p:.0}% del límite {name}"),
                    &format!("{} se acerca al límite.{reset_txt} Buen momento para cerrar la tarea en curso.", acct.label()),
                    false,
                );
                continue;
            }
            // Ritmo semanal: avisa una vez por semana si al ritmo actual se acabaría antes del reinicio.
            if name == "semanal" {
                if let Some(f) = crate::pace::forecast(w, crate::pace::SEVEN_DAYS, chrono::Local::now()) {
                    if f.level == crate::pace::Level::Over && once(format!("{}|pace|{reset_key}", acct.id)) {
                        notify(&format!("Ritmo de {}", acct.label()), &f.message, false);
                    }
                }
            }
        }
    }
}

fn others_summary(except: &str, accounts: &[orca::Account], usage: &HashMap<String, Option<UsageInfo>>) -> String {
    let parts: Vec<String> = accounts
        .iter()
        .filter(|x| x.id != except)
        .map(|x| match usage.get(&x.id).and_then(|u| u.as_ref()).and_then(|u| u.five_hour.as_ref()).and_then(|w| w.effective()) {
            Some(p) => format!("{}: {p:.0}% usado (5 h)", x.label()),
            None => format!("{}: sin datos", x.label()),
        })
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!(" {}.", parts.join("; "))
    }
}

/// Datos para el ícono: % de 5 h de la cuenta activa, vigilancia encendida y texto del tooltip.
pub fn icon_info() -> (Option<f64>, bool, String) {
    let a = app();
    let enabled = a.settings.lock().enabled;
    let snap = a.snap.read();
    let usage = a.usage.read();
    let pct_txt = |p: Option<f64>| p.map(|x| format!("{x:.0}%")).unwrap_or_else(|| "—".into());
    let (pct, mut tip) = match snap.active() {
        Some(act) => match usage.get(&act.id).and_then(|u| u.as_ref()) {
            Some(u) => {
                let p5 = u.five_hour.as_ref().and_then(|w| w.effective());
                let p7 = u.seven_day.as_ref().and_then(|w| w.effective());
                (p5, format!("{}\n5 h: {} · semana: {}", util::trim(&act.label(), 40), pct_txt(p5), pct_txt(p7)))
            }
            None => (None, format!("{}\nsin datos de consumo", util::trim(&act.label(), 40))),
        },
        None => (None, "Relevo".to_string()),
    };
    if !enabled {
        tip.push_str("\n(en pausa)");
    }
    (pct, enabled, tip)
}

// ───────────── Acciones (desde la bandeja, el panel o el celular) ─────────────

pub fn set_enabled(on: bool) {
    {
        let mut s = app().settings.lock();
        if s.enabled == on {
            return;
        }
        s.enabled = on;
        s.save();
    }
    paths::log(format!("vigilancia {}", if on { "activada" } else { "en pausa" }));
    if let Some(u) = ui() {
        (u.icon_changed)();
    }
    if on {
        request_refresh(true);
    }
}

/// Cambia la cuenta activa de Orca (bloquea: llamar fuera del hilo de interfaz).
pub fn select_account(id: &str) -> Result<(), String> {
    let r = orca::select(id);
    paths::log(format!("cambio de cuenta a {id}: {}", r.as_ref().err().map(String::as_str).unwrap_or("ok")));
    request_refresh(true);
    r
}

pub fn connect_meter(on: bool) -> String {
    let accounts = app().snap.read().accounts.clone();
    let mut errors = vec![];
    for x in &accounts {
        let r = if on { meter::connect(&x.config_dir) } else { meter::disconnect(&x.config_dir) };
        if let Err(e) = r {
            errors.push(format!("{}: {e}", x.label()));
        }
    }
    request_refresh(false);
    let msg = if !errors.is_empty() {
        format!("Algunas cuentas fallaron: {}", errors.join("; "))
    } else if on {
        "Medidor conectado. El consumo aparecerá con la próxima respuesta de Claude en cada cuenta.".into()
    } else {
        "Medidor desconectado: se restauró el statusLine original de cada cuenta.".into()
    };
    set_message(msg.clone());
    msg
}

pub fn set_remote(on: bool) {
    {
        let mut s = app().settings.lock();
        s.remote_enabled = on;
        if s.remote_token.is_none() {
            s.remote_token = Some(crate::settings::new_token());
        }
        s.save();
    }
    paths::log(format!("acceso desde el celular {}", if on { "activado" } else { "desactivado" }));
    server::sync();
}

/// Clave nueva: los celulares emparejados tendrán que escanear el QR otra vez.
pub fn new_key() -> String {
    let token = crate::settings::new_token();
    {
        let mut s = app().settings.lock();
        s.remote_token = Some(token.clone());
        s.save();
    }
    paths::log("clave de emparejamiento renovada");
    set_message("Clave nueva creada: los celulares emparejados antes tendrán que escanear el QR otra vez.");
    token
}

pub fn token() -> String {
    let mut s = app().settings.lock();
    if s.remote_token.is_none() {
        s.remote_token = Some(crate::settings::new_token());
        s.save();
    }
    s.remote_token.clone().unwrap_or_default()
}
