//! Medidor de consumo para Claude Code.
//!
//! Claude Code ejecuta este programa como `statusLine` y le pasa por stdin un JSON con `rate_limits`
//! (uso de 5 h y semanal), `session_id` y `cwd`. El medidor:
//!   1. guarda una copia del consumo para la cuenta de esta carpeta de configuración, y
//!   2. reenvía el mismo stdin al statusLine original (p. ej. el de Orca) y devuelve su salida,
//!      así no se pierde nada de lo que ya funcionaba.
//! Nunca falla hacia Claude Code: cualquier error se registra y se sale con 0.

use relevo::{meter, paths};
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let mut input = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut input);
    let config_dir = paths::normalize_config_dir(std::env::var("CLAUDE_CONFIG_DIR").ok().as_deref());
    if let Err(e) = record(&input, &config_dir) {
        paths::log_as("medidor", &format!("record: {e}"));
    }
    let code = passthrough(&input, &config_dir).unwrap_or_else(|e| {
        paths::log_as("medidor", &format!("passthrough: {e}"));
        0
    });
    std::process::exit(code);
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Segundos Unix de una marca de tiempo en segundos, milisegundos o texto ISO-8601.
fn epoch(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    if let Some(n) = num(Some(v)) {
        return Some(if n > 1e12 { (n / 1000.0) as i64 } else { n as i64 });
    }
    let s = v.as_str()?;
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(d.timestamp());
    }
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|d| d.and_utc().timestamp())
}

fn window(w: Option<&Value>) -> Value {
    let Some(o) = w.and_then(Value::as_object) else { return Value::Null };
    let pct = num(o.get("used_percentage")).or_else(|| num(o.get("utilization"))).or_else(|| num(o.get("percent_used")));
    let resets = epoch(o.get("resets_at").or_else(|| o.get("reset_at")).or_else(|| o.get("resetsAt")));
    json!({ "pct": pct, "resetsAt": resets })
}

/// Arma el registro de consumo a partir del JSON del statusLine (None si no trae límites).
pub fn usage_record(root: &Map<String, Value>, config_dir: &str, now_ms: i64) -> Option<Value> {
    let rl = root.get("rate_limits")?.as_object()?;
    let model = root.get("model");
    Some(json!({
        "configDir": config_dir,
        "updatedAt": now_ms,
        "sessionId": text(root.get("session_id")),
        "cwd": text(root.get("cwd")).or_else(|| text(root.get("workspace").and_then(|w| w.get("current_dir")))),
        "model": text(model.and_then(|m| m.get("display_name"))).or_else(|| text(model.and_then(|m| m.get("id")))),
        "fiveHour": window(rl.get("five_hour")),
        "sevenDay": window(rl.get("seven_day")),
        "raw": rl,
    }))
}

fn record(input: &[u8], config_dir: &str) -> Result<(), String> {
    if input.is_empty() {
        return Ok(());
    }
    let Value::Object(root) = serde_json::from_slice::<Value>(input).map_err(|e| e.to_string())? else { return Ok(()) };
    let Some(rec) = usage_record(&root, config_dir, chrono::Utc::now().timestamp_millis()) else { return Ok(()) };
    paths::write_atomic(&paths::usage_file_for(config_dir), &rec.to_string()).map_err(|e| e.to_string())
}

/// Reenvía la entrada al statusLine original y copia su salida a la nuestra (máximo 8 s).
fn passthrough(input: &[u8], config_dir: &str) -> Result<i32, String> {
    let Some(original) = meter::get_original(config_dir).filter(|c| !c.trim().is_empty()) else { return Ok(0) };
    if meter::is_ours(Some(&original)) {
        return Ok(0); // nunca llamarse a sí mismo en bucle
    }
    let mut child = Command::new("cmd.exe")
        .raw_arg(format!("/d /s /c \"{original}\""))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(relevo::orca::CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(0),
            Ok(None) if start.elapsed() > Duration::from_secs(8) => {
                let _ = child.kill();
                return Ok(0);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let bytes = reader.join().unwrap_or_default();
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(&bytes);
    let _ = stdout.flush();
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_record_from_statusline_json() {
        let input = r#"{"session_id":"s1","cwd":"C:\\p","model":{"display_name":"Opus"},
            "rate_limits":{"five_hour":{"used_percentage":"37.5","resets_at":1765000000000},
                           "seven_day":{"utilization":12,"resets_at":"2026-12-20T10:00:00Z"}}}"#;
        let Value::Object(root) = serde_json::from_str(input).unwrap() else { panic!() };
        let r = usage_record(&root, "c:\\u\\.claude", 42).unwrap();
        assert_eq!(r["fiveHour"]["pct"], 37.5);
        assert_eq!(r["fiveHour"]["resetsAt"], 1765000000);
        assert_eq!(r["sevenDay"]["pct"], 12.0);
        assert_eq!(r["sevenDay"]["resetsAt"], 1797760800);
        assert_eq!(r["model"], "Opus");
        assert_eq!(r["updatedAt"], 42);
    }

    #[test]
    fn no_limits_no_record() {
        let Value::Object(root) = serde_json::from_str(r#"{"session_id":"s"}"#).unwrap() else { panic!() };
        assert!(usage_record(&root, "x", 1).is_none());
    }
}
