//! Integración con Windows: inicio automático, vigía, migración, una sola instancia, red de Tailscale.

use crate::{orca, paths};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject,
    EVENT_MODIFY_STATE, INFINITE,
};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
use windows::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, ShellExecuteW, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, SW_SHOWNORMAL};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

pub fn exe() -> PathBuf { std::env::current_exe().unwrap_or_else(|_| PathBuf::from("Relevo.exe")) }
pub fn exe_dir() -> PathBuf { exe().parent().map(Path::to_path_buf).unwrap_or_default() }

pub fn known_documents() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Abre un archivo, carpeta o enlace con el programa predeterminado.
pub fn open(target: &str) {
    unsafe {
        ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(target), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Mientras el celular tenga acceso, Windows no suspende la PC (la pantalla sí puede apagarse).
/// Debe llamarse siempre desde el mismo hilo (el de la interfaz).
pub fn keep_awake(on: bool) {
    unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }); }
}

/// IP de Tailscale de esta PC (rango 100.64.0.0/10), si está conectada.
pub fn tailscale_ip() -> Option<Ipv4Addr> {
    if_addrs::get_if_addrs().ok()?.into_iter().find_map(|i| match i.addr {
        if_addrs::IfAddr::V4(v4) => {
            let o = v4.ip.octets();
            (o[0] == 100 && (64..=127).contains(&o[1])).then_some(v4.ip)
        }
        _ => None,
    })
}

// ───────────── Una sola instancia ─────────────

const MUTEX: &str = r"Local\Relevo.SingleInstance";
const SHOW_EVENT: &str = r"Local\Relevo.ShowPanel";

pub enum Instance { First(HANDLE), Other }

pub fn claim_instance() -> Instance {
    unsafe {
        match CreateMutexW(None, true, &HSTRING::from(MUTEX)) {
            Ok(h) if GetLastError() != ERROR_ALREADY_EXISTS => Instance::First(h),
            Ok(h) => { let _ = CloseHandle(h); Instance::Other }
            Err(_) => Instance::Other,
        }
    }
}

/// Pide a la instancia abierta que muestre su panel.
pub fn signal_show() {
    unsafe {
        let _ = AllowSetForegroundWindow(u32::MAX); // ASFW_ANY: deja que la otra instancia pase al frente
        if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(SHOW_EVENT)) {
            let _ = SetEvent(h);
            let _ = CloseHandle(h);
        }
    }
}

/// Llama a `f` cada vez que otra instancia pide mostrar el panel.
pub fn listen_show(f: impl Fn() + Send + 'static) {
    let Ok(h) = (unsafe { CreateEventW(None, false, false, &HSTRING::from(SHOW_EVENT)) }) else { return };
    let raw = h.0 as isize;
    std::thread::Builder::new().name("mostrar-panel".into()).spawn(move || loop {
        let h = HANDLE(raw as *mut _);
        unsafe { WaitForSingleObject(h, INFINITE); }
        f();
    }).ok();
}

// ───────────── Inicio con Windows y vigía ─────────────

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "Relevo";
const LEGACY_NAME: &str = "ClaudeBandeja";
const TASK: &str = "Relevo (vigia)";

fn run_value() -> String { format!("\"{}\"", exe().display()) }

pub fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN_KEY).ok()
        .and_then(|k| k.get_value::<String, _>(RUN_NAME).ok())
        .is_some_and(|v| v.to_lowercase().contains(&exe().to_string_lossy().to_lowercase()))
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY).map_err(|e| e.to_string())?;
    if on { k.set_value(RUN_NAME, &run_value()).map_err(|e| e.to_string())?; } else { let _ = k.delete_value(RUN_NAME); }
    sync_watchdog();
    Ok(())
}

/// Vigía: tarea programada que cada 5 min abre Relevo con `--quiet`. Si ya está abierta no hace nada;
/// si se cerró (corte, cierre inesperado), la vuelve a abrir. Va de la mano con «Iniciar con Windows».
pub fn sync_watchdog() {
    let schtasks = Path::new("schtasks.exe");
    let o = if autostart_enabled() {
        let tr = format!("\"{}\" --quiet", exe().display());
        orca::run_hidden(schtasks, &["/Create", "/F", "/SC", "MINUTE", "/MO", "5", "/IT", "/TN", TASK, "/TR", &tr], None, Duration::from_secs(20))
    } else {
        orca::run_hidden(schtasks, &["/Delete", "/F", "/TN", TASK], None, Duration::from_secs(20))
    };
    if o.code != 0 && autostart_enabled() {
        paths::log(format!("vigía: schtasks devolvió {} {}", o.code, o.err.trim()));
    }
}

/// Trae datos e inicio con Windows de versiones anteriores, y corrige rutas viejas.
pub fn migrate() {
    let legacy = paths::local_app_data().join("ClaudeBandeja");
    if legacy.is_dir() && !paths::root().exists() {
        match std::fs::rename(&legacy, paths::root()) {
            Ok(()) => paths::log("datos migrados desde ClaudeBandeja"),
            Err(e) => paths::log(format!("migración de datos: {e}")),
        }
    }
    if let Ok((k, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY) {
        let had_legacy = k.get_value::<String, _>(LEGACY_NAME).is_ok();
        if had_legacy { let _ = k.delete_value(LEGACY_NAME); }
        // Si «Iniciar con Windows» apunta a otro exe (versión anterior en otra carpeta), se actualiza.
        let current: Option<String> = k.get_value(RUN_NAME).ok();
        if had_legacy || current.as_deref().is_some_and(|v| v != run_value()) {
            let _ = k.set_value(RUN_NAME, &run_value());
            paths::log("inicio con Windows apuntado a este Relevo");
        }
    }
}
