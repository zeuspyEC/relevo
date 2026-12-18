//! Piloto automático: mantiene la sesión avanzando sin que estés frente a la PC.
//! - Claude Code arranca con `--permission-mode auto`: aprueba solo lo seguro y lo riesgoso lo sigue
//!   preguntando. El piloto NO aprueba esos permisos: avisa para que decidas tú.
//! - Si Claude hace una pregunta de opciones, elige la marcada (la recomendada).
//! - Si Claude termina su turno sin haber acabado, le pide que continúe (con tope y sin bucles).
//! - Si la cuenta llega al límite, espera a que se reinicie esa misma cuenta y sigue. No cambia de cuenta.
//! - Termina cuando Claude responde FIN entre dobles corchetes, o al llegar al tope.

use crate::console::{self, ConsoleProcess, Key};
use crate::launcher::{self, Launch};
use crate::{paths, usage, util};
use regex::Regex;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub const MAX_NUDGES: u32 = 40;
pub const MAX_ANSWERS: u32 = 40;
pub const NUDGE: &str = "Piloto automático de Relevo: continúa con el siguiente paso sin esperar mi confirmación. \
Si hay que elegir, elige la opción que recomiendes y sigue. Verifica lo que hagas. \
Cuando todo el trabajo esté terminado y verificado, responde solo la palabra FIN entre dos pares de corchetes.";

pub static BUSY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)esc to interrupt|Compacting conversation").unwrap());
pub static QUESTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)Enter to select|to navigate · Esc").unwrap());
pub static PERMISSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Do you want to (proceed|make this edit|create|allow|run)|Allow this").unwrap());
pub static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)hit your (usage )?limit|usage limit reached|limit reached|out of (extra )?usage|rate limit").unwrap()
});
pub static DONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[\s*FIN\s*\]\]").unwrap());

fn set(l: &Launch, pilot: &str, note: Option<String>) {
    let mut s = l.st.lock();
    s.pilot = pilot.into();
    s.pilot_note = note;
}

fn send_nudge(l: &Launch, pid: u32) -> bool {
    if !console::send_text(pid, NUDGE) {
        return false;
    }
    std::thread::sleep(Duration::from_millis(400));
    console::send_keys(pid, &[Key::Enter]);
    let n = {
        let mut s = l.st.lock();
        s.nudges += 1;
        s.nudges
    };
    set(l, "nudged", Some(format!("Le pedí que continúe ({n}/{MAX_NUDGES}).")));
    paths::log(format!("piloto {}: continuar #{n}", l.id));
    true
}

fn stuck(l: &Launch, why: &str) {
    if l.st.lock().pilot == "stuck" {
        return;
    }
    set(l, "stuck", Some(why.into()));
    launcher::notify("Piloto automático", &format!("Piloto en pausa en «{}»: {why}", l.title));
}

fn notice(key: &str, msg: String, noticed: &mut String) {
    if noticed == key {
        return;
    }
    *noticed = key.into();
    launcher::notify("Piloto automático", &msg);
}

pub fn run(l: &Launch, p: &ConsoleProcess) {
    let mut last_screen: Option<String> = None;
    let mut stable_since = Instant::now();
    let mut last_action = Instant::now();
    let mut idle_in_row = 0;
    let mut noticed = String::new();
    let mut footer_logged = false;

    loop {
        std::thread::sleep(Duration::from_secs(3));
        if p.exited() {
            set(l, "stopped", Some("La consola se cerró.".into()));
            return;
        }
        let (auto, pilot) = {
            let s = l.st.lock();
            (s.autopilot, s.pilot.clone())
        };
        if !auto {
            if pilot != "done" && pilot != "stuck" {
                set(l, "off", None);
            }
            continue;
        }
        if pilot == "done" {
            continue;
        }

        let Some(screen) = console::read_tail(p.pid, 45) else { continue };
        let lines: Vec<&str> = screen.lines().collect();
        let tail = lines[lines.len().saturating_sub(22)..].join("\n");
        if !footer_logged {
            footer_logged = true;
            let foot: Vec<&str> = lines.iter().map(|x| x.trim()).filter(|x| !x.is_empty()).collect();
            paths::log(format!("piloto {}: pie de la consola → {}", l.id, foot[foot.len().saturating_sub(2)..].join(" | ")));
        }
        if last_screen.as_deref() != Some(screen.as_str()) {
            last_screen = Some(screen.clone());
            stable_since = Instant::now();
        }
        let stable_for = stable_since.elapsed();

        if BUSY.is_match(&tail) {
            set(l, "working", Some("Claude está trabajando.".into()));
            idle_in_row = 0;
            noticed.clear();
            continue;
        }
        if LIMIT.is_match(&tail) {
            let resume = usage::resume_time(&l.config_dir);
            let note = match resume {
                Some(r) => format!("Cuenta al límite. Sigo sola cuando se reinicie ({}).", util::when(r)),
                None => "Cuenta al límite. Sigo cuando se reinicie.".into(),
            };
            set(l, "limit", Some(note));
            notice("limit", format!("{} llegó al límite. El piloto seguirá al reiniciarse.", l.account_label), &mut noticed);
            let wait = match resume {
                Some(at) => chrono::Local::now() < at + chrono::Duration::minutes(1),
                None => last_action.elapsed() < Duration::from_secs(30 * 60),
            };
            if wait || !send_nudge(l, p.pid) {
                continue;
            }
            last_action = Instant::now();
            noticed.clear();
            continue;
        }
        if PERMISSION.is_match(&tail) {
            let note = "Claude pide permiso para algo que el modo auto considera delicado. Apruébalo tú desde la app de Claude o la PC.";
            set(l, "permission", Some(note.into()));
            notice("perm", format!("Claude pide permiso en «{}». Revísalo desde la app de Claude.", l.title), &mut noticed);
            continue;
        }
        if QUESTION.is_match(&tail) {
            if stable_for < Duration::from_secs(4) {
                continue;
            }
            let answers = {
                let mut s = l.st.lock();
                s.answers += 1;
                s.answers
            };
            if answers > MAX_ANSWERS {
                stuck(l, "Demasiadas preguntas seguidas.");
                continue;
            }
            set(l, "question", Some("Claude preguntó: elegí la opción recomendada.".into()));
            console::send_keys(p.pid, &[Key::Enter]);
            last_action = Instant::now();
            continue;
        }
        // Turno terminado: pantalla quieta, sin trabajo en curso.
        if stable_for < Duration::from_secs(12) || last_action.elapsed() < Duration::from_secs(20) {
            continue;
        }
        if DONE.is_match(&tail) {
            set(l, "done", Some("Claude dio el trabajo por terminado.".into()));
            notice("done", format!("«{}» terminó.", l.title), &mut noticed);
            continue;
        }
        if l.st.lock().nudges >= MAX_NUDGES {
            stuck(l, &format!("Llegué al tope de {MAX_NUDGES} empujones."));
            continue;
        }
        if idle_in_row >= 3 {
            stuck(l, "Claude se detiene sin avanzar; necesita que lo revises.");
            continue;
        }
        if send_nudge(l, p.pid) {
            last_action = Instant::now();
            idle_in_row += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detectors() {
        assert!(BUSY.is_match("✻ Thinking… (esc to interrupt)"));
        assert!(LIMIT.is_match("You've hit your usage limit · resets 5pm"));
        assert!(PERMISSION.is_match("Do you want to proceed?"));
        assert!(DONE.is_match("● [[FIN]]"));
        assert!(DONE.is_match("[[ FIN ]]"));
        // El texto del empujón no debe disparar el fin por sí solo.
        assert!(!DONE.is_match(NUDGE));
    }
}
