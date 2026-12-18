//! Preferencias de la app (mismo archivo y formato que la versión anterior: no se pierde el emparejamiento).

use crate::paths;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub enabled: bool,
    pub alert_percent: i32,
    pub remote_enabled: bool,
    pub remote_port: u16,
    pub remote_token: Option<String>,
    pub notified: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: true, alert_percent: 85, remote_enabled: false, remote_port: 8787, remote_token: None, notified: vec![] }
    }
}

impl Settings {
    pub fn load() -> Self {
        let path = paths::settings_file();
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Settings>(text.trim_start_matches('\u{feff}')) {
                Ok(s) => s.sanitized(),
                Err(e) => {
                    // Archivo dañado: se guarda aparte y se empieza de cero en vez de no abrir.
                    paths::log(format!("settings dañado ({e}); se guarda una copia y se usan valores por defecto"));
                    let _ = std::fs::copy(&path, path.with_extension("json.dañado"));
                    Settings::default()
                }
            },
            Err(_) => Settings::default(),
        }
    }

    fn sanitized(mut self) -> Self {
        if !(1..=100).contains(&self.alert_percent) { self.alert_percent = 85; }
        if self.remote_port < 1024 { self.remote_port = 8787; }
        if self.remote_token.as_deref().is_some_and(|t| t.len() < 16) { self.remote_token = None; }
        self
    }

    pub fn save(&mut self) {
        if self.notified.len() > 60 {
            let extra = self.notified.len() - 60;
            self.notified.drain(..extra);
        }
        match serde_json::to_string_pretty(self) {
            Ok(json) => {
                if let Err(e) = paths::write_atomic(&paths::settings_file(), &json) {
                    paths::log(format!("no pude guardar settings: {e}"));
                }
            }
            Err(e) => paths::log(format!("settings: {e}")),
        }
    }
}

/// Clave nueva de emparejamiento: 24 bytes aleatorios en base64 URL sin relleno.
pub fn new_token() -> String {
    use base64::Engine;
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("sin fuente de aleatoriedad");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_previous_format() {
        let s: Settings = serde_json::from_str(r#"{"Enabled":false,"AlertPercent":90,"RemoteEnabled":true,"RemotePort":8787,"RemoteToken":"abcdefghijklmnopqrstuvwx","Notified":["a"]}"#).unwrap();
        assert!(!s.enabled && s.remote_enabled && s.alert_percent == 90);
        assert_eq!(s.remote_token.as_deref(), Some("abcdefghijklmnopqrstuvwx"));
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.enabled && s.remote_port == 8787);
    }

    #[test]
    fn token_is_url_safe() {
        let t = new_token();
        assert_eq!(t.len(), 32);
        assert!(t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
