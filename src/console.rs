//! Lee y escribe en la consola de otro proceso (AttachConsole), y abre consolas visibles.
//!
//! Mientras Relevo está enganchado a una consola ajena, si esa consola se cierra Windows también
//! cerraría Relevo: por eso solo se engancha a procesos vivos y durante milisegundos.

use parking_lot::Mutex;
use std::ffi::c_void;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleProcessList, GetConsoleScreenBufferInfo, ReadConsoleOutputCharacterW, SetConsoleCtrlHandler,
    WriteConsoleInputW, CONSOLE_SCREEN_BUFFER_INFO, COORD, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, GetProcessTimes, OpenProcess, TerminateProcess, WaitForSingleObject, CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, STARTUPINFOW,
};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const STILL_ACTIVE: u32 = 259;

/// Una sola consola a la vez: AttachConsole es global al proceso.
static GATE: Mutex<()> = Mutex::new(());

/// Un Ctrl+C en una consola ajena (mientras estamos enganchados) no debe cerrar Relevo.
pub fn ignore_ctrl_events() {
    unsafe { let _ = SetConsoleCtrlHandler(None, true); }
}

/// ¿Sigue vivo el proceso?
pub fn alive(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok();
        let _ = CloseHandle(h);
        ok && code == STILL_ACTIVE
    }
}

/// Hora de inicio del proceso (FILETIME), o `None` si ya no vive. Distingue un pid reutilizado.
pub fn started_at(pid: u32) -> Option<u64> {
    if !alive(pid) { return None; }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut start, mut a, mut b, mut c) = Default::default();
        let ok = GetProcessTimes(h, &mut start, &mut a, &mut b, &mut c).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| (start.dwHighDateTime as u64) << 32 | start.dwLowDateTime as u64)
    }
}

fn open(name: PCWSTR) -> Option<HANDLE> {
    unsafe {
        CreateFileW(name, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None).ok()
    }
}

fn with_console<T>(pid: u32, f: impl FnOnce() -> Option<T>) -> Option<T> {
    if !alive(pid) { return None; }
    let _g = GATE.lock();
    unsafe {
        let _ = FreeConsole();
        if AttachConsole(pid).is_err() { return None; }
        let r = f();
        let _ = FreeConsole();
        r
    }
}

/// Texto de las últimas `lines` líneas visibles de la consola (hasta el cursor).
pub fn read_tail(pid: u32, lines: i32) -> Option<String> {
    with_console(pid, || unsafe {
        let h = open(w!("CONOUT$"))?;
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        let result = (|| {
            GetConsoleScreenBufferInfo(h, &mut info).ok()?;
            let width = info.dwSize.X.max(1) as usize;
            let bottom = (info.srWindow.Bottom as i32).max(info.dwCursorPosition.Y as i32);
            let top = (bottom - lines).max(0);
            let mut out = String::new();
            let mut buf = vec![0u16; width];
            let mut y = top;
            while y <= bottom && y < info.dwSize.Y as i32 {
                let mut read = 0u32;
                if ReadConsoleOutputCharacterW(h, &mut buf, COORD { X: 0, Y: y as i16 }, &mut read).is_ok() {
                    let line = String::from_utf16_lossy(&buf[..(read as usize).min(width)]);
                    out.push_str(line.trim_end());
                    out.push('\n');
                }
                y += 1;
            }
            Some(out)
        })();
        let _ = CloseHandle(h);
        result
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Enter, Down, Up }

fn key_pair(vk: u16, ch: u16) -> [INPUT_RECORD; 2] {
    let rec = |down: bool| INPUT_RECORD {
        EventType: KEY_EVENT as u16,
        Event: INPUT_RECORD_0 {
            KeyEvent: KEY_EVENT_RECORD {
                bKeyDown: down.into(),
                wRepeatCount: 1,
                wVirtualKeyCode: vk,
                wVirtualScanCode: 0,
                uChar: KEY_EVENT_RECORD_0 { UnicodeChar: ch },
                dwControlKeyState: 0,
            },
        },
    };
    [rec(true), rec(false)]
}

/// Escribe en la entrada de la consola, `per` registros por tanda con una pausa entre tandas.
/// Las teclas de control van de a una (2 registros: bajar y soltar): si «flecha abajo» y «Enter»
/// llegan juntas, Claude Code las lee como una sola secuencia que no reconoce.
fn write(pid: u32, records: &[INPUT_RECORD], per: usize, pause_ms: u64) -> bool {
    with_console(pid, || unsafe {
        let h = open(w!("CONIN$"))?;
        for chunk in records.chunks(per.max(1)) {
            let mut written = 0u32;
            if WriteConsoleInputW(h, chunk, &mut written).is_err() { let _ = CloseHandle(h); return None; }
            std::thread::sleep(std::time::Duration::from_millis(pause_ms));
        }
        let _ = CloseHandle(h);
        Some(())
    })
    .is_some()
}

pub fn send_keys(pid: u32, keys: &[Key]) -> bool {
    let recs: Vec<INPUT_RECORD> =
        keys.iter().flat_map(|k| match k { Key::Enter => key_pair(0x0D, 13), Key::Down => key_pair(0x28, 0), Key::Up => key_pair(0x26, 0) }).collect();
    write(pid, &recs, 2, 120)
}

pub fn send_text(pid: u32, text: &str) -> bool {
    let recs: Vec<INPUT_RECORD> = text.encode_utf16().flat_map(|c| key_pair(0, c)).collect();
    // Texto: en tandas, para que uno largo no tarde minutos (se recibe como pegado).
    write(pid, &recs, 64, 10)
}

/// Cierra los procesos de esa consola y ninguno más: la lista la da Windows, no se deduce de quién abrió a quién.
pub fn close(pid: u32) -> bool {
    let Some(pids) = with_console(pid, || unsafe {
        let mut list = vec![0u32; 64];
        let n = GetConsoleProcessList(&mut list) as usize;
        (n > 0 && n <= list.len()).then(|| list[..n].to_vec())
    }) else {
        return false;
    };
    for p in pids.into_iter().filter(|p| *p != std::process::id()) {
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, p) {
                let _ = TerminateProcess(h, 1);
                let _ = CloseHandle(h);
            }
        }
    }
    true
}

/// Proceso lanzado en su propia consola visible.
#[derive(Debug)]
pub struct ConsoleProcess { pub pid: u32, handle: HANDLE }
unsafe impl Send for ConsoleProcess {}
unsafe impl Sync for ConsoleProcess {}

impl ConsoleProcess {
    /// Un proceso ya abierto, solo si es el mismo que empezó en `started` (los números se reutilizan).
    pub fn attach(pid: u32, started: u64) -> Option<Self> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid).ok()? };
        let p = Self { pid, handle };
        (started_at(pid) == Some(started)).then_some(p)
    }
    pub fn exited(&self) -> bool { unsafe { WaitForSingleObject(self.handle, 0) != WAIT_TIMEOUT } }
}

impl Drop for ConsoleProcess {
    fn drop(&mut self) { unsafe { let _ = CloseHandle(self.handle); } }
}

/// Cambio de variable de entorno para el proceso nuevo: `Some` la define, `None` la quita.
pub type EnvChange<'a> = (&'a str, Option<&'a str>);

/// Abre `cmdline` (p. ej. `cmd.exe /k …`) en una consola nueva y visible, en `cwd`.
/// Se usa CreateProcessW directamente: así la consola nueva recibe sus propios manejadores de
/// entrada/salida aunque Relevo (app de bandeja) no tenga consola.
pub fn spawn_visible(cmdline: &str, cwd: &str, env: &[EnvChange]) -> Result<ConsoleProcess, String> {
    let mut vars: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
        .filter(|(k, _)| !env.iter().any(|(n, _)| n.eq_ignore_ascii_case(k)))
        .collect();
    for (k, v) in env {
        if let Some(v) = v { vars.push((k.to_string(), v.to_string())); }
    }
    vars.sort_by_key(|(k, _)| k.to_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in &vars {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);

    let mut cmd: Vec<u16> = cmdline.encode_utf16().chain(Some(0)).collect();
    let dir: Vec<u16> = cwd.encode_utf16().chain(Some(0)).collect();
    let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT,
            Some(block.as_ptr() as *const c_void),
            PCWSTR(dir.as_ptr()),
            &si,
            &mut pi,
        )
        .map_err(|e| format!("No se pudo abrir la consola: {e}"))?;
        let _ = CloseHandle(pi.hThread);
    }
    Ok(ConsoleProcess { pid: pi.dwProcessId, handle: pi.hProcess })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_ends_that_console_and_its_children() {
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        let one = spawn_visible("cmd.exe /k cmd /k title Prueba de Relevo", &dir, &[]).unwrap();
        let other = spawn_visible("cmd.exe /k title Prueba de Relevo, la otra", &dir, &[]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert!(close(one.pid));
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(one.exited());
        assert!(!other.exited(), "no toca otras consolas");
        // Tras un reinicio se retoma esa misma consola, y nunca otra que reutilice su número.
        let started = started_at(other.pid).unwrap();
        assert!(ConsoleProcess::attach(other.pid, started).is_some_and(|p| !p.exited()));
        assert!(ConsoleProcess::attach(other.pid, started + 1).is_none());
        assert!(close(other.pid));
    }
}
