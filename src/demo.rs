//! Modo demo (`--demo`): datos de ejemplo para capturas públicas. Correos, títulos, nombre del
//! equipo e IP se sustituyen; no se puede abrir nada en la PC.

use crate::chats::ChatInfo;
use chrono::{Duration, Local};
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);
static ORGS: RwLock<Vec<Option<String>>> = RwLock::new(Vec::new());

pub fn on() -> bool { ON.load(Ordering::Relaxed) }
pub fn set(v: bool) { ON.store(v, Ordering::Relaxed) }
pub fn set_orgs(orgs: Vec<Option<String>>) { *ORGS.write() = orgs; }

pub fn chats() -> Vec<ChatInfo> {
    let orgs = ORGS.read().clone();
    let org = |i: usize| if orgs.is_empty() { None } else { orgs[i % orgs.len()].clone() };
    let now = Local::now();
    let c = |id: &str, cwd: &str, title: &str, o: usize, ago: Duration| ChatInfo {
        session_id: format!("00000000-demo-{id}"),
        cwd: Some(cwd.into()),
        title: title.into(),
        owner_org: org(o),
        last_activity: now - ago,
        last_prompt: Some("Continúa con lo que falta y corre las pruebas".into()),
        file: format!(r"C:\Users\demo\.claude\projects\demo\00000000-demo-{id}.jsonl").into(),
        size: 2_400_000,
        open: ago < Duration::minutes(1),
    };
    vec![
        c("0001", r"C:\proyectos\tienda-web", "Agrega el carrito de compras con pago en Stripe", 1, Duration::seconds(40)),
        c("0002", r"C:\proyectos\api-reservas", "Revisa por qué fallan los tests de reservas", 0, Duration::minutes(18)),
        c("0003", r"C:\proyectos\app-movil", "Migra la pantalla de perfil a Jetpack Compose", 1, Duration::hours(3)),
        c("0004", r"C:\proyectos\tesis", "Redacta el capítulo de resultados con las gráficas", 0, Duration::hours(26)),
        c("0005", r"C:\proyectos\scripts", "Automatiza el respaldo diario a la nube", 0, Duration::days(2)),
    ]
}
