//! Cuentas de Claude a través del CLI de Orca (`orca account list/select`).

use crate::{demo, paths};
use parking_lot::Mutex;
use serde_json::Value;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub config_dir: String,
    pub is_system: bool,
    pub org_uuid: Option<String>,
}

impl Account {
    pub fn normalized_dir(&self) -> String { paths::normalize_config_dir(Some(&self.config_dir)) }
    pub fn label(&self) -> String {
        if demo::on() {
            (if self.is_system { "personal@ejemplo.com" } else { "trabajo@ejemplo.com" }).into()
        } else {
            self.email.clone()
        }
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub accounts: Vec<Account>,
    pub active_id: String,
    pub error: Option<String>,
}

impl Default for Snapshot {
    fn default() -> Self { Self { accounts: vec![], active_id: "system".into(), error: None } }
}

impl Snapshot {
    pub fn active(&self) -> Option<&Account> { self.accounts.iter().find(|a| a.id == self.active_id) }
    pub fn get(&self, id: &str) -> Option<&Account> { self.accounts.iter().find(|a| a.id == id) }
}

pub fn exe_path() -> PathBuf {
    paths::local_app_data().join(r"Programs\orca\resources\bin\orca.exe")
}

pub fn installed() -> bool { exe_path().is_file() }

/// Orca responde mal a dos consultas simultáneas: van de una en una.
static GATE: Mutex<()> = Mutex::new(());

pub struct Output { pub code: i32, pub out: String, pub err: String }

/// Ejecuta cualquier programa sin ventana, con entrada propia (NUL) y tiempo límite.
/// Sin entrada propia, un programa de consola lanzado desde la bandeja falla con
/// «Controlador no válido (os error 6)».
pub fn run_hidden(exe: &std::path::Path, args: &[&str], cwd: Option<&std::path::Path>, timeout: Duration) -> Output {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
    if let Some(d) = cwd { cmd.current_dir(d); }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Output { code: -1, out: String::new(), err: e.to_string() },
    };
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || { let mut b = Vec::new(); let _ = so.read_to_end(&mut b); b });
    let t_err = std::thread::spawn(move || { let mut b = Vec::new(); let _ = se.read_to_end(&mut b); b });
    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(-1),
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Output { code: -1, out: String::new(), err: "no respondió a tiempo".into() };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Output { code: -1, out: String::new(), err: e.to_string() },
        }
    };
    let out = String::from_utf8_lossy(&t_out.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&t_err.join().unwrap_or_default()).into_owned();
    Output { code, out, err }
}

/// Orca a veces devuelve vacío (ocupado, actualizándose, arrancando): se reintenta con espera creciente.
fn run(args: &[&str]) -> Output {
    let _g = GATE.lock();
    let mut last = Output { code: -1, out: String::new(), err: String::new() };
    for attempt in 1..=4u64 {
        last = run_hidden(&exe_path(), args, None, Duration::from_secs(25));
        if !last.out.trim().is_empty() {
            return last;
        }
        paths::log(format!("orca {} {}: salida vacía (intento {attempt}, código {}{})", args[0], args[1], last.code,
            if last.err.trim().is_empty() { String::new() } else { format!(", {}", last.err.trim()) }));
        std::thread::sleep(Duration::from_millis(attempt * 1500));
    }
    last
}

fn s(v: &Value) -> Option<String> { v.as_str().filter(|x| !x.trim().is_empty()).map(str::to_string) }

pub fn parse_list(stdout: &str) -> Result<Snapshot, String> {
    let root: Value = serde_json::from_str(stdout).map_err(|e| format!("respuesta no válida de Orca: {e}"))?;
    if root["ok"].as_bool() != Some(true) {
        return Err("Orca no devolvió las cuentas.".into());
    }
    let r = &root["result"];
    let mut snap = Snapshot::default();
    if let Some(email) = s(&r["systemDefaultEmail"]) {
        let home = s(&r["systemDefaultHome"]).unwrap_or_else(|| paths::system_default_config_dir().to_string_lossy().into_owned());
        snap.accounts.push(Account { id: "system".into(), email, config_dir: home, is_system: true, org_uuid: s(&r["systemDefaultOrganizationUuid"]) });
    }
    for a in r["accounts"].as_array().into_iter().flatten() {
        if a["managedAuthRuntime"].as_str().unwrap_or("host") != "host" { continue; }
        let (Some(id), Some(home)) = (s(&a["id"]), s(&a["home"])) else { continue };
        let email = s(&a["email"]).unwrap_or_else(|| id.clone());
        snap.accounts.push(Account { id, email, config_dir: home, is_system: false, org_uuid: s(&a["organizationUuid"]) });
    }
    snap.active_id = s(&r["activeAccountIdsByRuntime"]["host"]).or_else(|| s(&r["activeAccountId"])).unwrap_or_else(|| "system".into());
    Ok(snap)
}

pub fn list() -> Snapshot {
    if !installed() {
        return Snapshot { error: Some("No se encontró Orca en este equipo.".into()), ..Default::default() };
    }
    let o = run(&["account", "list", "--agent", "claude", "--json"]);
    if o.out.trim().is_empty() {
        return Snapshot { error: Some("Orca no respondió (¿se está actualizando o reiniciando?).".into()), ..Default::default() };
    }
    match parse_list(&o.out) {
        Ok(s) if o.code == 0 => s,
        Ok(_) | Err(_) => {
            let why = if o.err.trim().is_empty() { String::new() } else { format!(": {}", o.err.trim()) };
            paths::log(format!("orca list: código {} {}", o.code, crate::util::trim(&o.out, 200)));
            Snapshot { error: Some(format!("Orca no devolvió las cuentas{why}.")), ..Default::default() }
        }
    }
}

/// Selecciona la cuenta que usarán los agentes nuevos de Orca. `Ok` si quedó aplicada.
pub fn select(account_id: &str) -> Result<(), String> {
    let o = run(&["account", "select", "--agent", "claude", "--account", account_id, "--json"]);
    if o.out.trim().is_empty() {
        // Sin respuesta: puede que el cambio se haya aplicado igual. Se comprueba leyendo la lista.
        let check = list();
        if check.error.is_none() && check.active_id == account_id {
            return Ok(());
        }
        return Err("Orca no respondió. Ábrelo en la PC o inténtalo en unos segundos.".into());
    }
    let ok = serde_json::from_str::<Value>(&o.out).ok().and_then(|v| v["ok"].as_bool()) == Some(true);
    if o.code == 0 && ok {
        return Ok(());
    }
    paths::log(format!("orca select {account_id}: código {} salida {} error {}", o.code, o.out.trim(), o.err.trim()));
    Err(if o.err.trim().is_empty() { "Orca rechazó el cambio de cuenta.".into() } else { o.err.trim().to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_accounts() {
        let json = r#"{"ok":true,"result":{"systemDefaultEmail":"a@x.com","systemDefaultHome":"C:\\u\\.claude",
            "systemDefaultOrganizationUuid":"org-a","accounts":[
            {"id":"b1","email":"b@x.com","home":"C:\\o\\b","organizationUuid":"org-b"},
            {"id":"c1","email":"c@x.com","home":"C:\\o\\c","managedAuthRuntime":"wsl"}],
            "activeAccountIdsByRuntime":{"host":"b1"}}}"#;
        let s = parse_list(json).unwrap();
        assert_eq!(s.accounts.len(), 2);
        assert_eq!(s.active_id, "b1");
        assert_eq!(s.active().unwrap().email, "b@x.com");
        assert!(s.accounts[0].is_system);
    }

    #[test]
    fn rejects_not_ok() {
        assert!(parse_list(r#"{"ok":false}"#).is_err());
        assert!(parse_list("no json").is_err());
    }
}
