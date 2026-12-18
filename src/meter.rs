//! Conecta el medidor (`Relevo.Medidor.exe`) como `statusLine` de cada cuenta de Claude Code,
//! guardando el comando anterior para reenviarle todo. Siempre hace copia de `settings.json` antes.

use crate::paths;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub const EXE_NAME: &str = "Relevo.Medidor.exe";

pub fn exe_path() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(EXE_NAME))).unwrap_or_else(|| PathBuf::from(EXE_NAME))
}

/// Comando para el statusLine: con `/` y entre comillas si tiene espacios.
pub fn command() -> String {
    let p = exe_path().to_string_lossy().replace('\\', "/");
    if p.contains(' ') { format!("\"{p}\"") } else { p }
}

fn settings_path(config_dir: &str) -> PathBuf { Path::new(config_dir).join("settings.json") }

fn read_json(path: &Path) -> Result<Map<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) if t.trim().is_empty() => Ok(Map::new()),
        Ok(t) => match serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(_) => Ok(Map::new()),
            // Un settings.json con errores no se toca: mejor avisar que pisar la configuración del usuario.
            Err(e) => Err(format!("{} no es JSON válido ({e}); no lo toco.", path.display())),
        },
        Err(_) => Ok(Map::new()),
    }
}

fn current_command(settings: &Map<String, Value>) -> Option<String> {
    settings.get("statusLine")?.get("command")?.as_str().map(str::to_string)
}

pub fn is_ours(cmd: Option<&str>) -> bool {
    let Some(c) = cmd else { return false };
    let c = c.to_lowercase();
    ["relevo.medidor.exe", "relevo-medidor.exe", "claudebandeja.medidor.exe"].iter().any(|n| c.contains(n))
}

fn backup(path: &Path) {
    if path.exists() {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let _ = std::fs::copy(path, path.with_extension(format!("json.bak-relevo-{stamp}")));
    }
}

fn write_pretty(path: &Path, m: &Map<String, Value>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(m).map_err(|e| e.to_string())?;
    paths::write_atomic(path, &text).map_err(|e| e.to_string())
}

pub fn is_connected(config_dir: &str) -> bool {
    read_json(&settings_path(config_dir)).map(|s| is_ours(current_command(&s).as_deref())).unwrap_or(false)
}

/// Si el statusLine apunta a otra copia del medidor (versión anterior, otra carpeta), lo actualiza.
pub fn upgrade_if_stale(config_dir: &str) -> bool {
    let Ok(s) = read_json(&settings_path(config_dir)) else { return false };
    let cur = current_command(&s);
    if !is_ours(cur.as_deref()) || cur.as_deref() == Some(command().as_str()) || !exe_path().is_file() {
        return false;
    }
    match connect(config_dir) {
        Ok(()) => { paths::log(format!("medidor actualizado en {config_dir}")); true }
        Err(e) => { paths::log(format!("no pude actualizar el medidor en {config_dir}: {e}")); false }
    }
}

pub fn connect(config_dir: &str) -> Result<(), String> {
    if !exe_path().is_file() {
        return Err(format!("Falta {EXE_NAME} junto a la app."));
    }
    let path = settings_path(config_dir);
    let mut settings = read_json(&path)?;
    let cur = current_command(&settings);
    if is_ours(cur.as_deref()) {
        if cur.as_deref() == Some(command().as_str()) { return Ok(()); }
    } else {
        set_original(&paths::normalize_config_dir(Some(config_dir)), cur.as_deref())?;
    }
    backup(&path);
    let mut sl = match settings.remove("statusLine") {
        Some(Value::Object(m)) => m,
        _ => { let mut m = Map::new(); m.insert("type".into(), "command".into()); m }
    };
    sl.insert("command".into(), Value::String(command()));
    settings.insert("statusLine".into(), Value::Object(sl));
    write_pretty(&path, &settings)?;
    paths::log(format!("medidor conectado en {config_dir} (anterior: {})", cur.as_deref().unwrap_or("ninguno")));
    Ok(())
}

pub fn disconnect(config_dir: &str) -> Result<(), String> {
    let path = settings_path(config_dir);
    if !path.exists() { return Ok(()); }
    let mut settings = read_json(&path)?;
    if !is_ours(current_command(&settings).as_deref()) { return Ok(()); }
    let original = get_original(&paths::normalize_config_dir(Some(config_dir)));
    backup(&path);
    match &original {
        None => { settings.remove("statusLine"); }
        Some(o) => {
            if let Some(Value::Object(sl)) = settings.get_mut("statusLine") { sl.insert("command".into(), Value::String(o.clone())); }
        }
    }
    write_pretty(&path, &settings)?;
    paths::log(format!("medidor desconectado en {config_dir} (restaurado: {})", original.as_deref().unwrap_or("ninguno")));
    Ok(())
}

fn read_tap() -> Map<String, Value> {
    std::fs::read_to_string(paths::tap_config_file()).ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| if let Value::Object(m) = v { Some(m) } else { None })
        .unwrap_or_default()
}

fn set_original(normalized: &str, command: Option<&str>) -> Result<(), String> {
    let mut cfg = read_tap();
    let mut originals = match cfg.remove("originals") { Some(Value::Object(m)) => m, _ => Map::new() };
    match command {
        Some(c) => { originals.insert(normalized.into(), Value::String(c.into())); }
        None => { originals.remove(normalized); }
    }
    cfg.insert("originals".into(), Value::Object(originals));
    write_pretty(&paths::tap_config_file(), &cfg)
}

/// Comando original guardado para esa carpeta (lo usa también el medidor para reenviar).
pub fn get_original(normalized: &str) -> Option<String> {
    read_tap().get("originals")?.get(normalized)?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_all_meter_names() {
        assert!(is_ours(Some("C:/x/Relevo.Medidor.exe")));
        assert!(is_ours(Some("\"C:/a b/ClaudeBandeja.Medidor.exe\"")));
        assert!(!is_ours(Some("orca statusline")));
        assert!(!is_ours(None));
    }
}
