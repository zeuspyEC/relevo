//! Piloto automático: mantiene la sesión avanzando sin que estés frente a la PC.
//! - Claude Code arranca con `--permission-mode auto`: aprueba solo lo seguro y lo riesgoso lo sigue
//!   preguntando. El piloto NO aprueba esos permisos: avisa para que decidas tú.
//! - Si Claude pregunta algo que debes decidir tú (un menú de opciones o un «¿quieres que…?»), el piloto
//!   NO elige por ti: se detiene en «espera tu decisión», te avisa y sigue solo cuando contestas.
//! - Si Claude termina su turno sin haber acabado, le pide que continúe (con tope y sin bucles:
//!   si responde lo mismo, se detiene).
//! - Si la cuenta llega al límite, espera a que se reinicie esa misma cuenta y sigue. No cambia de cuenta.
//! - Termina cuando Claude responde FIN entre dobles corchetes, o al llegar al tope.

use crate::console::{self, ConsoleProcess, Key};
use crate::launcher::{self, Launch, LaunchState};
use crate::{paths, usage, util};
use regex::Regex;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// Continuaciones por defecto; cada sesión tiene las suyas y se cambian en vivo desde Relevo.
pub const DEFAULT_NUDGES: u32 = 12;
pub const NUDGES_LIMIT: u32 = 999;
pub const NUDGE: &str = "Piloto automático de Relevo: continúa con el siguiente paso de lo que te pedí. \
Si necesitas una decisión mía (técnica, de negocio, de costos o cualquier cosa que no puedas decidir con seguridad), \
pregúntamela claramente y espera mi respuesta; no la decidas por mí. Verifica lo que hagas. \
Cuando todo el trabajo esté terminado y verificado, responde solo la palabra FIN entre dos pares de corchetes.";

pub static BUSY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)esc to interrupt|Compacting conversation").unwrap());
pub static QUESTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)Enter to select|to navigate · Esc").unwrap());
pub static PERMISSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Do you want to (proceed|make this edit|create|allow|run)|Allow this").unwrap());
pub static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)hit your (usage )?limit|usage limit reached|limit reached|out of (extra )?usage|rate limit").unwrap()
});
/// Claude le pide una decisión al usuario (en vez de seguir).
pub static ASKS_USER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)resp[oó]ndeme\b|dime (si|qu[eé]|cu[aá]l)|necesito (tu|que me)|tu (decisi[oó]n|confirmaci[oó]n|aprobaci[oó]n)|esperando tu|¿(quieres|prefieres|deseas|confirmas|te parece|procedo)|let me know|do you want|would you like|should i\b|please confirm|waiting for your|your (decision|confirmation)").unwrap()
});
/// Señales de que la pregunta es delicada y la decide el usuario: opciones, borrar, publicar,
/// producción, dinero, credenciales…
pub static RISKY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(opci[oó]n|opciones|alternativa|elige|elegir|prefieres|cu[aá]l de|borr|elimin|delete|remove|drop|reset|despleg|deploy|publi|release|push|merge|producci[oó]n|production|pag[oa]|cost[oe]|precio|presupuesto|factur|compra|dinero|money|price|billing|credencial|contrase[nñ]a|password|token|api key|secret|migraci[oó]n|base de datos|database|licencia|legal|cliente)").unwrap()
});
/// Claude ofrece trabajo extra opcional después de hacer lo pedido.
pub static OFFER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)¿quieres que (también|adem[aá]s|tambi[eé]n)|si quieres,? (puedo|tambi[eé]n)|¿te gustar[ií]a que|¿agrego tambi[eé]n|would you like me to also|i can also|if you('d| would) like,? i can|want me to also").unwrap()
});
/// Pide permiso para seguir con lo que ya se le pidió.
pub static PROCEED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)¿(contin[uú]o|sigo|procedo|avanzo|empiezo|comienzo)\b|¿quieres que (contin[uú]e|siga|proceda)|should i (continue|proceed|go ahead|start)|shall i (continue|proceed)|do you want me to (continue|proceed|go ahead)|ready to proceed\?").unwrap()
});

/// Qué hacer con una respuesta de Claude que pregunta algo.
#[derive(Debug, PartialEq)]
pub enum Ask {
    /// No pregunta nada.
    None,
    /// Ofrece algo extra opcional: se le dice que no hace falta.
    Offer,
    /// Pide permiso para seguir con lo pedido, sin nada delicado: se le dice que siga.
    Proceed,
    /// Decisión del usuario: no se responde, se espera y se avisa.
    Decision,
}

/// Clasifica la respuesta. Ante la duda, es decisión del usuario.
pub fn classify(reply: &str) -> Ask {
    let asks = ASKS_USER.is_match(reply) || OFFER.is_match(reply) || PROCEED.is_match(reply) || reply.trim_end().ends_with('?');
    if !asks {
        return Ask::None;
    }
    if OFFER.is_match(reply) && !DECISION_WORDS.is_match(reply) {
        return Ask::Offer;
    }
    if PROCEED.is_match(reply) && !RISKY.is_match(reply) && !DECISION_WORDS.is_match(reply) {
        return Ask::Proceed;
    }
    Ask::Decision
}

/// Pide explícitamente una decisión o confirmación del usuario.
static DECISION_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)resp[oó]ndeme|tu (decisi[oó]n|confirmaci[oó]n|aprobaci[oó]n)|esperando tu|necesito (tu|que me)|please confirm|your (decision|confirmation|approval)").unwrap()
});

pub const OFFER_REPLY: &str = "Piloto automático de Relevo: no hace falta nada extra, solo lo que te pedí. \
Si eso ya está terminado y verificado, responde solo la palabra FIN entre dos pares de corchetes; si falta algo, continúa con eso.";
pub const PROCEED_REPLY: &str = "Piloto automático de Relevo: sí, continúa con lo que te pedí. \
Si aparece una decisión que deba tomar yo, pregúntamela y espera. Cuando todo esté terminado y verificado, responde solo la palabra FIN entre dos pares de corchetes.";

pub static DONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[\s*FIN\s*\]\]").unwrap());

/// Tareas en segundo plano que Claude Code anuncia al pie («4 background tasks», «1 shell»…). Mientras las haya,
/// Claude retoma solo cuando terminan. Solo se mira el pie, bajo la última línea: arriba puede ser parte del chat.
pub fn background_tasks(screen: &str) -> Option<String> {
    static TASKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b[1-9]\d* (?:(?:background|local|remote) )?(?:tasks?|shells?|bash(?:es)?|monitors?|agents?|workflows?)\b").unwrap()
    });
    let lines: Vec<&str> = screen.lines().map(str::trim).filter(|x| !x.is_empty()).collect();
    let rule = lines.iter().rposition(|x| x.starts_with("───"))?;
    lines[rule + 1..].iter().find_map(|x| TASKS.find(x)).map(|m| m.as_str().to_string())
}

/// Cambia cuántas veces puede pedir continuar (nunca menos de las ya usadas). Si se había detenido por llegar al
/// tope y ahora hay margen, sigue.
pub fn set_max(s: &mut LaunchState, max: u32) {
    let capped = s.pilot == "stuck" && s.nudges >= s.max_nudges;
    s.max_nudges = max.clamp(1, NUDGES_LIMIT).max(s.nudges);
    if capped && s.nudges < s.max_nudges {
        s.pilot = "waiting".into();
        s.pilot_note = None;
    }
}

/// Enciende o pausa el piloto. Al reactivarlo conserva la cuenta; solo empieza de cero si ya había terminado o
/// si no quedaba ninguna.
pub fn switch(s: &mut LaunchState, on: bool) {
    s.autopilot = on;
    if on && matches!(s.pilot.as_str(), "off" | "stuck" | "done") {
        if s.pilot == "done" || s.nudges >= s.max_nudges {
            s.nudges = 0;
        }
        s.pilot = "waiting".into();
        s.pilot_note = None;
        s.answers = 0;
    }
}

fn set(l: &Launch, pilot: &str, note: Option<String>) {
    let mut s = l.st.lock();
    s.pilot = pilot.into();
    s.pilot_note = note;
    if !can_reply(pilot) {
        s.options.clear();
        s.suggestions.clear();
        s.question = None;
    }
}

/// Estados en los que Claude espera algo del usuario y se le puede contestar desde Relevo.
pub fn can_reply(pilot: &str) -> bool {
    matches!(pilot, "decision" | "permission" | "stuck" | "done" | "off" | "background")
}

/// Tu respuesta desde Relevo: elige una opción del menú (por su texto, comprobado en la pantalla
/// actual) o escribe un mensaje. Devuelve un error legible si no se puede.
pub fn reply(l: &Launch, option: Option<&str>, text: Option<&str>) -> Result<String, String> {
    let (pid, pilot) = {
        let s = l.st.lock();
        (s.pid, s.pilot.clone())
    };
    if !can_reply(&pilot) {
        return Err("Claude no está esperando una respuesta ahora.".into());
    }
    if !console::alive(pid) {
        return Err("La consola de esa sesión ya no está abierta.".into());
    }
    let screen = console::read_tail(pid, 45).unwrap_or_default();
    let lines: Vec<&str> = screen.lines().collect();
    let tail = lines[lines.len().saturating_sub(22)..].join("\n");
    if BUSY.is_match(&tail) {
        return Err("Claude está trabajando; espera a que termine.".into());
    }
    let menu = launcher::menu(&tail).filter(|_| launcher::MENU_HINT.is_match(&tail));
    let what = match (option, menu) {
        (Some(want), Some((opts, sel))) => {
            let Some(i) = opts.iter().position(|o| o == want) else {
                return Err("El menú cambió en la PC; actualiza y vuelve a elegir.".into());
            };
            let mut keys = vec![if i > sel { Key::Down } else { Key::Up }; i.abs_diff(sel)];
            keys.push(Key::Enter);
            if !console::send_keys(pid, &keys) {
                return Err("No pude escribir en la consola.".into());
            }
            format!("Elegiste «{want}».")
        }
        (Some(_), None) => return Err("Ese menú ya no está en pantalla.".into()),
        (None, Some(_)) => return Err("Claude muestra un menú: elige una de sus opciones.".into()),
        (None, None) => {
            let t = text.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
            if t.is_empty() {
                return Err("Escribe una respuesta.".into());
            }
            if !console::send_text(pid, &t) {
                return Err("No pude escribir en la consola.".into());
            }
            std::thread::sleep(Duration::from_millis(400));
            console::send_keys(pid, &[Key::Enter]);
            format!("Le respondiste: «{}».", util::trim(&t, 120))
        }
    };
    {
        let mut s = l.st.lock();
        s.options.clear();
        s.suggestions.clear();
        s.question = None;
        if s.autopilot {
            s.pilot = "waiting".into();
            s.nudges = 0;
        }
        s.pilot_note = Some(what.clone());
    }
    paths::log(format!("piloto {}: respuesta del usuario desde Relevo", l.id));
    Ok(what)
}

fn send_nudge(l: &Launch, pid: u32) -> bool {
    send_reply(l, pid, NUDGE, "Le pedí que continúe")
}

/// Escribe una respuesta del piloto (cuenta para el tope de empujones).
fn send_reply(l: &Launch, pid: u32, text: &str, what: &str) -> bool {
    if !console::send_text(pid, text) {
        return false;
    }
    std::thread::sleep(Duration::from_millis(400));
    console::send_keys(pid, &[Key::Enter]);
    let (n, max) = {
        let mut s = l.st.lock();
        s.nudges += 1;
        (s.nudges, s.max_nudges)
    };
    set(l, "nudged", Some(format!("{what} ({n}/{max}).")));
    paths::log(format!("piloto {}: continuar #{n}", l.id));
    true
}

/// Pide al piloto que le escriba `msg` a Claude y siga vigilando hasta el nuevo «FIN».
pub fn request(l: &Launch, msg: String) {
    let mut s = l.st.lock();
    s.inbox = Some(msg);
    s.autopilot = true;
    s.pilot = "waiting".into();
    s.pilot_note = Some("Relevo le enviará los errores de la verificación.".into());
}

/// Claude espera una decisión del usuario: ¿cuál? (menú de opciones en pantalla o una pregunta en su respuesta).
pub fn pending_decision(tail: &str, screen: &str) -> Option<String> {
    if QUESTION.is_match(tail) {
        let q = launcher::SELECTED_OPTION
            .find_iter(tail)
            .last()
            .and_then(|m| launcher::question_above(tail, m.start()))
            .unwrap_or_else(|| "Claude te hace una pregunta con opciones.".into());
        return Some(util::trim(&util::squash(&q), 200));
    }
    reply_text(screen).filter(|r| classify(r) == Ask::Decision).map(|r| util::trim(&util::squash(&r), 200))
}

/// Alternativas que Claude propone en su texto («1. …», «- …»), para ofrecerlas como respuesta rápida.
pub fn suggestions(reply: &str) -> Vec<String> {
    static ITEM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^\s*(?:\d+[.)]|[-•*]|\(?[a-c]\))\s+(?:\*\*)?(?P<t>[^\n]{3,})").unwrap());
    let mut out: Vec<String> = ITEM
        .captures_iter(reply)
        .map(|c| {
            let t = c["t"].replace(['*', '`'], "");
            // «Opción (recomendada): explicación larga» → «Opción (recomendada)».
            let t = match t.find(':') {
                Some(i) if i >= 3 && i <= 90 => t[..i].to_string(),
                _ => t,
            };
            t.trim().trim_end_matches([':', ';', '.']).to_string()
        })
        .filter(|t| t.chars().count() >= 3)
        .collect();
    out.dedup();
    out.truncate(5);
    out.into_iter().map(|t| util::trim(&t, 140)).collect()
}

fn wait_decision(l: &Launch, question: &str, tail: &str, full: Option<&str>, noticed: &mut String) {
    set(l, "decision", Some(format!("Espera tu decisión: «{question}». Contéstale desde Relevo o la app de Claude; el piloto sigue cuando respondas.")));
    {
        let mut s = l.st.lock();
        s.options = launcher::menu(tail).map(|m| m.0).unwrap_or_default();
        s.question = Some(util::trim(full.unwrap_or(question), 1500));
        s.suggestions = if s.options.is_empty() { full.map(suggestions).unwrap_or_default() } else { Vec::new() };
    }
    notice(&format!("decision:{question}"), format!("Hay una decisión que requiere tu atención en «{}»: {question}", l.title), noticed);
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
    // Última respuesta de Claude antes de pedirle que continúe: si repite lo mismo, empujar más solo gasta tokens.
    let mut last_reply: Option<String> = None;
    let mut noticed = String::new();
    let mut footer_logged = false;
    // Al arrancar, Claude tarda en empezar con el primer mensaje: no se le pide continuar hasta que trabaje
    // (o pasen 90 s). Antes se gastaba un «continúa» innecesario al inicio de cada sesión.
    let mut awaiting_busy: Option<Instant> = Some(Instant::now());
    // Pregunta que espera tu decisión (tal como se detectó, para saber cuándo contestaste).
    let mut decision_q: Option<String> = None;
    // Desde cuándo espera a sus tareas en segundo plano.
    let mut background_since: Option<Instant> = None;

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
            // Al reactivarlo se mira la sesión de nuevo, sin arrastrar lo de antes de la pausa.
            idle_in_row = 0;
            last_reply = None;
            background_since = None;
            noticed.clear();
            continue;
        }
        // Mensaje pendiente de Relevo (los errores de la verificación): se escribe en la misma sesión,
        // así Claude conserva todo el contexto de la tarea.
        let inbox = l.st.lock().inbox.take();
        if let Some(msg) = inbox {
            if console::send_text(p.pid, &msg) {
                std::thread::sleep(Duration::from_millis(400));
                console::send_keys(p.pid, &[Key::Enter]);
                set(l, "working", Some("Le envié los errores de la verificación para que los corrija.".into()));
                paths::log(format!("piloto {}: envié el resultado de la verificación", l.id));
            } else {
                set(l, "stopped", Some("No pude escribir en la consola para pedir la corrección.".into()));
            }
            last_action = Instant::now();
            idle_in_row = 0;
            noticed.clear();
            last_reply = None;
            awaiting_busy = Some(Instant::now());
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
            // Si esperaba tu decisión y Claude volvió a trabajar, es que ya contestaste.
            if pilot == "decision" {
                paths::log(format!("piloto {}: el usuario respondió, sigo", l.id));
                decision_q = None;
                last_reply = None;
                last_action = Instant::now();
            }
            awaiting_busy = None;
            background_since = None;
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
            let note = "Claude pide permiso para algo que el modo auto considera delicado. Decide tú desde Relevo, la app de Claude o la PC.";
            set(l, "permission", Some(note.into()));
            l.st.lock().options = launcher::menu(&tail).map(|m| m.0).unwrap_or_default();
            notice("perm", format!("Claude pide permiso en «{}». Decide desde Relevo.", l.title), &mut noticed);
            continue;
        }
        // Esperando tu decisión: no se toca nada hasta que contestes (Claude vuelve a trabajar o cambia su respuesta).
        if pilot == "decision" {
            // Sigue la misma pregunta en pantalla (comparada igual que cuando se detectó): se espera.
            let still = pending_decision(&tail, &screen);
            let same = match (&still, &decision_q) {
                (Some(q), Some(prev)) => q == prev || similar(q, prev),
                (Some(_), None) => true,
                (None, _) => stable_for < Duration::from_secs(12),
            };
            if same {
                continue;
            }
            set(l, "waiting", Some("Respondiste: el piloto sigue.".into()));
            decision_q = None;
            last_reply = None;
            last_action = Instant::now();
            continue;
        }
        // Menú de opciones: es una decisión tuya, el piloto no elige.
        if QUESTION.is_match(&tail) {
            if stable_for < Duration::from_secs(4) {
                continue;
            }
            if let Some(q) = pending_decision(&tail, &screen) {
                decision_q = Some(q.clone());
                wait_decision(l, &q, &tail, None, &mut noticed);
            }
            continue;
        }
        // Tras enviar un mensaje, el «FIN» anterior sigue en pantalla: no cuenta hasta que Claude
        // empiece a trabajar (o pase un rato prudente).
        if let Some(since) = awaiting_busy {
            if since.elapsed() < Duration::from_secs(90) {
                continue;
            }
            awaiting_busy = None;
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
        let full = reply_text(&screen);
        let ask = full.as_deref().map(classify).unwrap_or(Ask::None);
        // Terminó el turno pero espera sus propias tareas (pruebas, compilaciones…) y no pregunta nada: retoma solo
        // cuando acaben. Escribirle solo gastaría tokens y continuaciones.
        if let Some(tasks) = background_tasks(&screen).filter(|_| ask == Ask::None) {
            let since = *background_since.get_or_insert_with(Instant::now);
            set(l, "background", Some(format!("Claude espera sus tareas en segundo plano ({tasks}) y seguirá solo. No le escribo.")));
            if since.elapsed() > Duration::from_secs(60 * 60) {
                notice("background", format!("«{}» lleva más de una hora esperando tareas en segundo plano.", l.title), &mut noticed);
            }
            continue;
        }
        background_since = None;
        let (nudges, max) = {
            let s = l.st.lock();
            (s.nudges, s.max_nudges)
        };
        if nudges >= max {
            stuck(l, &format!("Llegué al tope de {max} continuaciones. Súbelo con + y sigo."));
            continue;
        }
        if idle_in_row >= 3 {
            stuck(l, "Claude se detiene sin avanzar; necesita que lo revises.");
            continue;
        }
        let reply = reply_signature(&screen);
        // Un solo intento basta: si responde lo mismo que la vez anterior, se para.
        if let (Some(now), Some(before)) = (&reply, &last_reply) {
            if similar(now, before) {
                stuck(l, &format!("Claude repite la misma respuesta: «{}»", util::trim(now, 160)));
                continue;
            }
        }
        last_reply = reply.clone();
        // ¿Pregunta algo? Se decide desde la primera vez qué hacer.
        let sent = match ask {
            Ask::Decision => {
                let q = pending_decision(&tail, &screen).unwrap_or_else(|| util::trim(reply.as_deref().unwrap_or_default(), 200));
                decision_q = Some(q.clone());
                wait_decision(l, &q, &tail, full.as_deref(), &mut noticed);
                continue;
            }
            Ask::Offer => send_reply(l, p.pid, OFFER_REPLY, "Ofreció algo extra: le dije que no hace falta"),
            Ask::Proceed => send_reply(l, p.pid, PROCEED_REPLY, "Preguntó si seguía: le dije que sí"),
            Ask::None => send_nudge(l, p.pid),
        };
        if sent {
            last_action = Instant::now();
            idle_in_row += 1;
        }
    }
}

/// Texto de la última respuesta de Claude en pantalla (el bloque que empieza con «●»).
pub fn reply_signature(screen: &str) -> Option<String> {
    reply_text(screen).map(|t| util::trim(&util::squash(&t), 400))
}

/// La última respuesta de Claude completa, con sus saltos de línea (para clasificarla y sacar sus opciones:
/// la pregunta suele ir al final, después de las opciones).
pub fn reply_text(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().collect();
    let start = lines.iter().rposition(|l| l.trim_start().starts_with('●'))?;
    let mut out: Vec<&str> = Vec::new();
    for l in &lines[start..] {
        let t = l.trim();
        if !out.is_empty() && (t.starts_with('✻') || t.starts_with('❯') || t.starts_with('─') || t.starts_with('>')) {
            break;
        }
        out.push(t.trim_start_matches('●').trim());
    }
    let text = out.join("\n").trim().to_string();
    (!text.is_empty()).then(|| util::trim(&text, 3000))
}

/// ¿Son prácticamente la misma respuesta? (iguales, o con casi todas las palabras en común).
pub fn similar(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let words = |s: &str| s.to_lowercase().split_whitespace().map(str::to_string).collect::<std::collections::HashSet<_>>();
    let (x, y) = (words(a), words(b));
    let union = x.union(&y).count();
    union > 0 && x.intersection(&y).count() as f64 / union as f64 >= 0.85
}

#[cfg(test)]
mod tests {
    const REAL_SCREEN: &str = "● No respondo FIN. Sigue pendiente tu decisión sobre CHANGELOG.md, sin la cual scripts/qa.js falla.\n\n  Respóndeme \"sí, edita CHANGELOG.md\" o \"no, déjalo así\".\n\n✻ Cogitated for 9s · done 15:14\n\n────────────\n❯\n────────────\n\n  ⏵⏵ auto mode on (shift+tab to cycle)\n";

    #[test]
    fn repeated_replies() {
        let sig = super::reply_signature(REAL_SCREEN).unwrap();
        assert!(sig.starts_with("No respondo FIN"));
        assert!(sig.ends_with("déjalo así\"."), "{sig}");
        assert!(!sig.contains("Cogitated") && !sig.contains("auto mode"));
        let other = REAL_SCREEN.replace("Cogitated for 9s · done 15:14", "Worked for 5s · done 15:13");
        assert!(super::similar(&sig, &super::reply_signature(&other).unwrap()));
        assert!(!super::similar(&sig, "Listo: agregué dividir con su prueba y todo pasa."));
        assert!(super::reply_signature("sin respuestas\n❯").is_none());
        assert!(super::ASKS_USER.is_match(&sig));
        assert!(super::ASKS_USER.is_match("¿Quieres que también actualice el README?"));
        assert!(super::ASKS_USER.is_match("Should I proceed with the migration?"));
        assert!(!super::ASKS_USER.is_match("Agregué dividir y su prueba; npm test pasa."));
        assert!(!super::ASKS_USER.is_match(super::NUDGE));
        // El «continúa» ya no le dice que elija por ti.
        assert!(!super::NUDGE.contains("elige la opción"));
        assert!(super::NUDGE.contains("no la decidas por mí"));
        // La pantalla real queda como «espera tu decisión».
        assert!(super::pending_decision("", REAL_SCREEN).unwrap().contains("CHANGELOG.md"));
        // Un menú de opciones también.
        let menu = "¿Qué base de datos uso para producción?\n❯ 1. PostgreSQL (recomendado)\n  2. SQLite\nEnter to select · ↑/↓ to navigate · Esc to cancel";
        assert_eq!(super::pending_decision(menu, menu).as_deref(), Some("¿Qué base de datos uso para producción?"));
        // Clasificación desde la primera vez.
        use super::{classify, Ask};
        assert_eq!(classify("Agregué dividir y su prueba; npm test pasa (2/2). ¿Quieres que también actualice el README?"), Ask::Offer);
        assert_eq!(classify("Si quieres, puedo agregar más pruebas."), Ask::Offer);
        assert_eq!(classify("Terminé el paso 1. ¿Continúo con el paso 2?"), Ask::Proceed);
        assert_eq!(classify("Should I proceed with the next step?"), Ask::Proceed);
        assert_eq!(classify("¿Continúo y borro la tabla de usuarios?"), Ask::Decision);
        assert_eq!(classify("¿Procedo a desplegar en producción?"), Ask::Decision);
        assert_eq!(classify("¿Uso PostgreSQL o SQLite?"), Ask::Decision);
        assert_eq!(classify("¿Qué precio le pongo al plan premium?"), Ask::Decision);
        assert_eq!(classify(&super::reply_signature(REAL_SCREEN).unwrap()), Ask::Decision);
        assert_eq!(classify("Listo: agregué dividir y su prueba; npm test pasa."), Ask::None);
        for r in [super::NUDGE, super::OFFER_REPLY, super::PROCEED_REPLY] {
            assert!(!super::DONE.is_match(r), "no debe parecer el fin");
        }
        // Alternativas propuestas en el texto, listas para un toque.
        let sug = super::suggestions("● ¿Qué hago con decimales negativos?\n  1. Lanzar un RangeError (recomendado)\n  2. Devolver el número sin cambios\n¿Cuál prefieres?");
        assert_eq!(sug, ["Lanzar un RangeError (recomendado)", "Devolver el número sin cambios"]);
        assert!(super::suggestions("● ¿Sigo?").is_empty());
        // Respuesta real de Claude: opciones largas y la pregunta al final, lejos del comienzo.
        let real = "● Ya revisé los dos archivos. math.js solo tiene sumar(a, b) exportada, y math.test.js la prueba con node:test. Antes de\n  escribir código, necesito que elijas cómo tratar los exponentes negativos:\n\n  1. Devolver el recíproco (recomendada): potencia(2, -3) devuelve 0.125, es decir, 1 / 2³. Es la definición matemática\n  estándar y es lo que hace Math.pow en JavaScript. Una función de cálculo general no debería fallar aquí.\n  2. Lanzar un RangeError: potencia(2, -3) lanza un error con un mensaje como \"exponente no puede ser negativo\". Es más\n  restrictiva y útil si el caso de uso solo espera exponentes enteros no negativos.\n  3. Devolver NaN: no lanza error y tampoco da un valor útil. Es fácil pasarla por alto en el código que la llama, así que no\n   la recomiendo.\n\n  Dime qué opción quieres (1, 2 o 3) y escribo la función, su prueba y el commit.\n\n✻ Worked for 21s\n\n──────────\n❯ \n──────────";
        let full = super::reply_text(real).unwrap();
        assert_eq!(classify(&full), Ask::Decision, "la pregunta va al final de una respuesta larga");
        assert_eq!(super::suggestions(&full), ["Devolver el recíproco (recomendada)", "Lanzar un RangeError", "Devolver NaN"]);
        assert!(super::pending_decision("", real).is_some());
        // Una respuesta normal no.
        assert!(super::pending_decision("", "● Listo: agregué dividir y su prueba; npm test pasa.\n✻ Worked for 3s").is_none());
    }

    use super::*;

    fn paused(pilot: &str, nudges: u32, max: u32) -> LaunchState {
        LaunchState { pilot: pilot.into(), nudges, max_nudges: max, ..Default::default() }
    }

    #[test]
    fn background_work_is_not_idle() {
        // Pantalla real: terminó el turno contando cómo va, con pruebas corriendo.
        let screen = "● Sigo trabajando. Esto es lo que hay:\n\n  Cuando terminen las pruebas, reviso la lista y subo el código.\n\n✻ Worked for 28m 54s · done 0:06 · 2 shells still running\n\n──────── PROYECTO ─\n>\n────────────\n\n  ⏵⏵ auto mode on · 4 background tasks · ↓ to manage\n";
        assert_eq!(background_tasks(screen).as_deref(), Some("4 background tasks"));
        assert_eq!(classify(&reply_text(screen).unwrap()), Ask::None);
        assert!(background_tasks(&screen.replace("4 background tasks", "1 shell")).is_some());
        // Ya no corre nada (el «still running» de arriba quedó escrito) o solo se menciona en el chat.
        assert!(background_tasks(&screen.replace(" · 4 background tasks · ↓ to manage", " (shift+tab to cycle)")).is_none());
        assert!(background_tasks("● Lancé 3 agents y 2 shells.\n────────\n>\n────────\n  ⏵⏵ auto mode on").is_none());
        assert!(background_tasks("").is_none());
    }

    #[test]
    fn limit_changes_live() {
        // En pausa con 8 de 12: subir el tope y reactivar conserva la cuenta.
        let mut s = paused("off", 8, 12);
        set_max(&mut s, 22);
        switch(&mut s, true);
        assert_eq!((s.nudges, s.max_nudges, s.pilot.as_str(), s.autopilot), (8, 22, "waiting", true));
        // Nunca por debajo de lo usado, ni cero, ni sin límite.
        set_max(&mut s, 3);
        assert_eq!(s.max_nudges, 8);
        let mut s = paused("off", 0, 12);
        set_max(&mut s, 0);
        assert_eq!(s.max_nudges, 1);
        set_max(&mut s, u32::MAX);
        assert_eq!(s.max_nudges, NUDGES_LIMIT);
        // Detenido por el tope: con margen sigue solo. Detenido por otra causa, no.
        let mut s = paused("stuck", 12, 12);
        set_max(&mut s, 13);
        assert_eq!(s.pilot, "waiting");
        let mut s = paused("stuck", 5, 12);
        set_max(&mut s, 20);
        assert_eq!(s.pilot, "stuck");
        // Sin continuaciones restantes, o tras terminar, activar empieza otra tanda.
        for pilot in ["stuck", "done"] {
            let mut s = paused(pilot, 12, 12);
            switch(&mut s, true);
            assert_eq!((s.nudges, s.pilot.as_str()), (0, "waiting"));
        }
    }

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
