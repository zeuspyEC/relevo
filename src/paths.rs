//! Rutas compartidas entre la app de bandeja y el medidor, y el registro de eventos.

use sha1::{Digest, Sha1};
use std::io::Write;
use std::path::{Path, PathBuf};

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn home() -> PathBuf {
    env_dir("USERPROFILE").unwrap_or_else(|| PathBuf::from(r"C:\"))
}

pub fn local_app_data() -> PathBuf {
    env_dir("LOCALAPPDATA").unwrap_or_else(|| home().join(r"AppData\Local"))
}

pub fn documents() -> PathBuf {
    // La carpeta Documentos puede estar redirigida (OneDrive): se pregunta a Windows.
    crate::system::known_documents().unwrap_or_else(|| home().join("Documents"))
}

pub fn root() -> PathBuf {
    // Las pruebas automáticas no escriben en los datos reales del usuario.
    if cfg!(test) {
        return std::env::temp_dir().join("relevo-pruebas");
    }
    local_app_data().join("Relevo")
}
pub fn usage_dir() -> PathBuf { root().join("usage") }
pub fn tap_config_file() -> PathBuf { root().join("tap.json") }
pub fn settings_file() -> PathBuf { root().join("settings.json") }
pub fn log_file() -> PathBuf { root().join("bandeja.log") }
pub fn webview_dir() -> PathBuf { root().join("webview") }

/// Carpeta de configuración que usa Claude Code cuando `CLAUDE_CONFIG_DIR` no está definida.
pub fn system_default_config_dir() -> PathBuf { home().join(".claude") }

/// Normaliza una carpeta de configuración para usarla como clave estable
/// (mismo resultado que la versión anterior: ruta completa, `\`, sin barra final, minúsculas).
pub fn normalize_config_dir(dir: Option<&str>) -> String {
    let raw = match dir {
        Some(d) if !d.trim().is_empty() => d.replace('/', "\\"),
        _ => system_default_config_dir().to_string_lossy().into_owned(),
    };
    let full = std::path::absolute(&raw).map(|p| p.to_string_lossy().into_owned()).unwrap_or(raw);
    full.trim_end_matches(['\\', '/']).to_lowercase()
}

/// Nombre corto y estable para una carpeta normalizada (12 hex del SHA-1).
pub fn key_for(normalized: &str) -> String {
    let hash = Sha1::digest(normalized.as_bytes());
    hash.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

pub fn usage_file_for(normalized: &str) -> PathBuf {
    usage_dir().join(format!("{}.json", key_for(normalized)))
}

/// Escritura atómica: archivo temporal y luego reemplazo (nunca queda un JSON a medias).
pub fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, content.as_bytes())?;
    // Otro proceso puede estar leyendo el archivo justo ahora: se reintenta unas veces.
    let mut last = None;
    for _ in 0..5 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(last.unwrap())
}

/// Escribe una línea en el registro (`bandeja.log`). Nunca falla: el registro es secundario.
pub fn log_as(source: &str, msg: &str) {
    let path = log_file();
    let _ = std::fs::create_dir_all(root());
    // Rotación simple: más de 4 MB pasa a .old.
    if std::fs::metadata(&path).map(|m| m.len() > 4 * 1024 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(f, "{now} [{source}] {msg}");
    }
}

pub fn log(msg: impl AsRef<str>) { log_as("relevo", msg.as_ref()); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_is_stable() {
        assert_eq!(normalize_config_dir(Some(r"C:/Users/Ana/.claude/")), r"c:\users\ana\.claude");
        assert_eq!(normalize_config_dir(Some(r"C:\Users\Ana\.claude")), r"c:\users\ana\.claude");
    }

    #[test]
    fn key_matches_previous_version() {
        // Mismo algoritmo que la versión en C#: SHA-1 UTF-8, primeros 6 bytes en hex minúscula.
        assert_eq!(key_for("abc"), "a9993e364706");
    }
}
