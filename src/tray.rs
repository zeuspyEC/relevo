//! Bandeja de Windows: ícono con menú y avisos, y el panel (ventana sin bordes junto al reloj con la
//! misma interfaz neón del celular, en WebView2). Todo lo de ventanas ocurre en el hilo de interfaz;
//! los demás hilos piden cosas con mensajes (`post`).

use crate::icon;
use parking_lot::Mutex;
use relevo::{launcher, paths, server, state, system};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroIsize;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_RELEVO: u32 = WM_APP + 2;
const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

#[derive(Clone, Copy)]
#[repr(usize)]
enum Cmd {
    Show = 1,
    Hide,
    Toggle,
    Notify,
    Icon,
    AwakeOn,
    AwakeOff,
    Exit,
}

static TRAY: AtomicIsize = AtomicIsize::new(0);
static NOTES: Mutex<VecDeque<(String, String, bool)>> = Mutex::new(VecDeque::new());

fn post(cmd: Cmd) {
    let h = TRAY.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_RELEVO, WPARAM(cmd as usize), LPARAM(0));
        }
    }
}

/// Pide desde cualquier hilo que se muestre el panel.
pub fn request_show() {
    post(Cmd::Show);
}

struct Panel {
    hwnd: HWND,
    webview: Option<Rc<wry::WebView>>,
    hidden_at: Instant,
    visible: bool,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
    static CURRENT_ICON: RefCell<Option<HICON>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: RefCell<u32> = const { RefCell::new(0) };
}

fn fill(dst: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..v.len()].copy_from_slice(&v);
    dst[v.len()] = 0;
}

fn nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn icon_size() -> i32 {
    unsafe { GetSystemMetrics(SM_CXSMICON).max(16) }
}

fn refresh_icon(hwnd: HWND, add: bool) {
    let (pct, enabled, tip) = state::icon_info();
    let Some(hicon) = icon::make(icon_size(), pct, enabled) else { return };
    let mut n = nid(hwnd);
    n.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
    n.uCallbackMessage = WM_TRAY;
    n.hIcon = hicon;
    fill(&mut n.szTip, &tip);
    unsafe {
        if add {
            let _ = Shell_NotifyIconW(NIM_ADD, &n);
            n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &n);
        } else if !Shell_NotifyIconW(NIM_MODIFY, &n).as_bool() {
            // El ícono desapareció (Explorer se reinició): se vuelve a agregar.
            let _ = Shell_NotifyIconW(NIM_ADD, &n);
            n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &n);
        }
    }
    CURRENT_ICON.with(|c| {
        if let Some(old) = c.borrow_mut().replace(hicon) {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    });
}

fn show_balloons(hwnd: HWND) {
    while let Some((title, text, warn)) = NOTES.lock().pop_front() {
        let mut n = nid(hwnd);
        n.uFlags = NIF_INFO;
        n.dwInfoFlags = if warn { NIIF_WARNING } else { NIIF_INFO };
        fill(&mut n.szInfoTitle, &title);
        fill(&mut n.szInfo, &text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
        }
    }
}

fn menu(hwnd: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let enabled = state::app().settings.lock().enabled;
        let _ = AppendMenuW(m, MF_STRING, 1, w!("Abrir panel"));
        let _ = AppendMenuW(m, MF_STRING | if enabled { MF_CHECKED } else { MF_UNCHECKED }, 2, w!("Vigilancia activada"));
        let _ = AppendMenuW(m, MF_STRING, 3, w!("Abrir registro"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, 4, w!("Salir"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, Some(0), hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        match cmd.0 {
            1 => show_panel(),
            2 => state::set_enabled(!enabled),
            3 => system::open(&paths::log_file().to_string_lossy()),
            4 => exit(hwnd),
            _ => {}
        }
    }
}

fn exit(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid(hwnd));
    }
    system::keep_awake(false);
    paths::log("Relevo cerrado por el usuario");
    std::process::exit(0);
}

extern "system" fn tray_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar = TASKBAR_CREATED.with(|t| *t.borrow());
    match msg {
        WM_TRAY => {
            match (lp.0 & 0xFFFF) as u32 {
                NIN_SELECT | NIN_KEYSELECT => toggle_panel(),
                NIN_BALLOONUSERCLICK => show_panel(),
                WM_CONTEXTMENU | WM_RBUTTONUP => menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_RELEVO => {
            match wp.0 {
                x if x == Cmd::Show as usize => show_panel(),
                x if x == Cmd::Hide as usize => hide_panel(),
                x if x == Cmd::Toggle as usize => toggle_panel(),
                x if x == Cmd::Notify as usize => show_balloons(hwnd),
                x if x == Cmd::Icon as usize => refresh_icon(hwnd, false),
                x if x == Cmd::AwakeOn as usize => system::keep_awake(true),
                x if x == Cmd::AwakeOff as usize => system::keep_awake(false),
                x if x == Cmd::Exit as usize => exit(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        m if m == taskbar && taskbar != 0 => {
            refresh_icon(hwnd, true);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // Como los menús de la bandeja: al hacer clic fuera, el panel se oculta.
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            hide_panel();
            LRESULT(0)
        }
        WM_CLOSE => {
            hide_panel();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

struct Hwnd(HWND);
impl raw_window_handle::HasWindowHandle for Hwnd {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let raw = raw_window_handle::Win32WindowHandle::new(NonZeroIsize::new(self.0 .0 as isize).ok_or(raw_window_handle::HandleError::Unavailable)?);
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw.into()) })
    }
}

/// Tamaño y posición del panel: abajo a la derecha del área de trabajo (encima de la barra de tareas).
fn panel_rect() -> (i32, i32, i32, i32) {
    let scale = unsafe { GetDpiForSystem() } as f64 / 96.0;
    let mut work = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    let margin = (10.0 * scale) as i32;
    let w = ((420.0 * scale) as i32).min(work.right - work.left - 2 * margin);
    let h = ((720.0 * scale) as i32).min(work.bottom - work.top - 2 * margin);
    (work.right - w - margin, work.bottom - h - margin, w, h)
}

fn create_webview(hwnd: HWND, w: i32, h: i32) -> Option<wry::WebView> {
    let origin = server::local_url();
    let url = format!("{origin}/#k={}", state::token());
    let ctx = Box::leak(Box::new(wry::WebContext::new(Some(paths::webview_dir()))));
    let nav_origin = origin.clone();
    let built = wry::WebViewBuilder::new_with_web_context(ctx)
        .with_url(url)
        .with_background_color((4, 6, 10, 255))
        .with_devtools(false)
        .with_bounds(wry::Rect { position: wry::dpi::PhysicalPosition::new(0, 0).into(), size: wry::dpi::PhysicalSize::new(w as u32, h as u32).into() })
        .with_ipc_handler(|req| {
            let body = req.body().as_str();
            if body == "hide" {
                post(Cmd::Hide);
            } else if let Some(url) = body.strip_prefix("open:") {
                if url.starts_with("https://") {
                    system::open(url);
                }
            }
        })
        // Enlaces externos (p. ej. «Abrir en Claude») se abren en el navegador, no dentro del panel.
        .with_navigation_handler(move |url| {
            if url.starts_with(&nav_origin) || url.starts_with("about:") {
                return true;
            }
            if url.starts_with("https://") || url.starts_with("http://") {
                system::open(&url);
            }
            false
        })
        .with_new_window_req_handler(|url, _| {
            if url.starts_with("https://") || url.starts_with("http://") {
                system::open(&url);
            }
            wry::NewWindowResponse::Deny
        })
        .build(&Hwnd(hwnd));
    match built {
        Ok(v) => Some(v),
        Err(e) => {
            paths::log(format!("panel: no pude crear WebView2 ({e}); abro el panel en el navegador"));
            None
        }
    }
}

fn ensure_panel() {
    // Crear WebView2 atiende mensajes mientras espera: otro clic en el ícono no debe crear un segundo panel.
    static BUILDING: AtomicBool = AtomicBool::new(false);
    if BUILDING.swap(true, Ordering::Relaxed) {
        return;
    }
    build_panel();
    BUILDING.store(false, Ordering::Relaxed);
}

fn build_panel() {
    PANEL.with(|p| {
        if p.borrow().is_some() {
            return;
        }
        let (x, y, w, h) = panel_rect();
        unsafe {
            let inst = GetModuleHandleW(None).unwrap_or_default();
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("RelevoPanel"),
                w!("Relevo"),
                WS_POPUP | WS_CLIPCHILDREN,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(inst.into()),
                None,
            );
            let Ok(hwnd) = hwnd else { return };
            let webview = create_webview(hwnd, w, h).map(Rc::new);
            *p.borrow_mut() = Some(Panel { hwnd, webview, hidden_at: Instant::now() - std::time::Duration::from_secs(5), visible: false });
        }
    });
}

fn show_panel() {
    ensure_panel();
    // Mostrar u ocultar una ventana hace que Windows llame a `panel_proc` ahí mismo, que vuelve a pedir PANEL: nunca se
    // llama a Windows con el préstamo abierto (cerraba Relevo con «RefCell already borrowed»).
    let target = PANEL.with(|p| {
        let mut b = p.borrow_mut();
        let panel = b.as_mut()?;
        let wv = panel.webview.clone()?;
        panel.visible = true;
        Some((panel.hwnd, wv))
    });
    if let Some((hwnd, wv)) = &target {
        state::app().panel_visible.store(true, Ordering::Relaxed);
        let (x, y, w, h) = panel_rect();
        unsafe {
            let _ = SetWindowPos(*hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
            let _ = wv.set_bounds(wry::Rect { position: wry::dpi::PhysicalPosition::new(0, 0).into(), size: wry::dpi::PhysicalSize::new(w as u32, h as u32).into() });
            let _ = ShowWindow(*hwnd, SW_SHOW);
            let _ = SetForegroundWindow(*hwnd);
        }
        let _ = wv.focus();
        let _ = wv.evaluate_script("window.relevoReload && window.relevoReload()");
    } else {
        system::open(&format!("{}/#k={}", server::local_url(), state::token()));
        return;
    }
    state::request_refresh(true);
}

fn hide_panel() {
    let shown = PANEL.with(|p| {
        let mut b = p.borrow_mut();
        let panel = b.as_mut().filter(|x| x.visible)?;
        panel.visible = false;
        panel.hidden_at = Instant::now();
        Some(panel.hwnd)
    });
    if let Some(hwnd) = shown {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    state::app().panel_visible.store(false, Ordering::Relaxed);
}

fn toggle_panel() {
    let (visible, recently_hidden) = PANEL.with(|p| match p.borrow().as_ref() {
        Some(panel) => (panel.visible, panel.hidden_at.elapsed().as_millis() < 300),
        None => (false, false),
    });
    // Al hacer clic en el ícono con el panel abierto, el panel ya se ocultó al perder el foco.
    if visible {
        hide_panel();
    } else if !recently_hidden {
        show_panel();
    }
}

fn register(name: PCWSTR, proc_: WNDPROC) {
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: proc_,
            hInstance: inst.into(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

/// Bucle de la interfaz. No vuelve (salvo error al crear la ventana).
pub fn run(show_on_start: bool) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    register(w!("RelevoTray"), Some(tray_proc));
    register(w!("RelevoPanel"), Some(panel_proc));
    let hwnd = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("RelevoTray"), w!("Relevo"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, None, None)
    };
    let Ok(hwnd) = hwnd else {
        paths::log("no se pudo crear la ventana de la bandeja");
        return;
    };
    TRAY.store(hwnd.0 as isize, Ordering::Relaxed);
    TASKBAR_CREATED.with(|t| *t.borrow_mut() = unsafe { RegisterWindowMessageW(&HSTRING::from("TaskbarCreated")) });

    state::set_ui(state::Ui {
        notify: Box::new(|title, text, warn| {
            NOTES.lock().push_back((relevo::util::trim(title, 63), relevo::util::trim(text, 255), warn));
            post(Cmd::Notify);
        }),
        icon_changed: Box::new(|| post(Cmd::Icon)),
        keep_awake: Box::new(|on| post(if on { Cmd::AwakeOn } else { Cmd::AwakeOff })),
        hide_panel: Box::new(|| post(Cmd::Hide)),
        exit: Box::new(|| post(Cmd::Exit)),
    });
    launcher::set_notifier(|title, text| state::notify(title, text, false));
    // Antes que la cola y el servidor: así ninguna sesión abierta aparece como perdida.
    launcher::restore();
    refresh_icon(hwnd, true);
    system::listen_show(request_show);
    server::sync();
    state::start_worker();
    if show_on_start {
        post(Cmd::Show);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[allow(dead_code)]
pub fn toggle() {
    post(Cmd::Toggle);
}
