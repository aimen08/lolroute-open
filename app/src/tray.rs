//! Windows notification-area (tray) icon: connect / disconnect, game choice, open the
//! dashboard, start with Windows, quit. It runs its own Win32 message loop on a background
//! thread and hands anything that needs the GPUI view to it through `CMDS`.

use crate::backend::{self, State};
use std::{
    cell::RefCell,
    ffi::c_void,
    mem::zeroed,
    ptr::{null, null_mut},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed},
    },
};
use windows_sys::Win32::{
    Foundation::*,
    System::{Com::*, LibraryLoader::GetModuleHandleW, Registry::*, Threading::*},
    UI::{Shell::*, WindowsAndMessaging::*},
};

/// Requests the dashboard view carries out on its next tick.
pub enum Cmd {
    Toggle,
    Game(&'static str),
}
pub static CMDS: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());

static STATE: OnceLock<State> = OnceLock::new();
static TRAY: AtomicIsize = AtomicIsize::new(0);
static MAIN: AtomicIsize = AtomicIsize::new(0);
static ICON_OFF: AtomicIsize = AtomicIsize::new(0);
static ICON_ON: AtomicIsize = AtomicIsize::new(0);
/// The green dot on the taskbar button.
static DOT: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static HINTED: AtomicBool = AtomicBool::new(false);

const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_MAIN: u32 = WM_APP + 2;
const WM_HINT: u32 = WM_APP + 3;
const CLASS: &str = "LoLRouteOpenTray";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "LoL Route Open";

const ID_TOGGLE: usize = 1;
/// Game number n is ID_GAME + n.
const ID_GAME: usize = 100;
const ID_OPEN: usize = 40;
const ID_AUTOSTART: usize = 41;
const ID_QUIT: usize = 50;

thread_local! {
    /// Last tooltip / connected state pushed to the shell, so the timer only updates on change.
    static LAST: RefCell<(String, Option<bool>)> = RefCell::new((String::new(), None));
    /// The taskbar, what the dot was last set for (window, on screen, connected), and how often to set it again.
    static BUTTON: RefCell<(*mut c_void, (isize, bool, bool), u8)> = const { RefCell::new((null_mut(), (0, false, false), 0)) };
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn fill(dst: &mut [u16], s: &str) {
    let src: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..src.len()].copy_from_slice(&src);
    dst[src.len()] = 0;
}

// ---------------------------------------------------------------- single instance

/// False when another copy is already running; that copy is asked to show its window.
pub fn single_instance() -> bool {
    // Started by `restart`: give the old copy a moment to close.
    let mut tries = if std::env::args().any(|a| a == "--restarted") { 50 } else { 0 };
    unsafe {
        let name = w("Local\\LoLRouteOpenSingleInstance");
        let mut h = CreateMutexW(null(), 0, name.as_ptr());
        let mut taken = !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS;
        while taken && tries > 0 {
            tries -= 1;
            CloseHandle(h);
            std::thread::sleep(std::time::Duration::from_millis(200));
            h = CreateMutexW(null(), 0, name.as_ptr());
            taken = !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS;
        }
        if taken {
            let cls = w(CLASS);
            let other = FindWindowW(cls.as_ptr(), null());
            if !other.is_null() {
                PostMessageW(other, WM_SHOW_MAIN, 0, 0);
            }
            return false;
        }
        true // the mutex handle lives until the process exits
    }
}

/// Close this copy and open a new one. Returns only if the new one could not be started.
pub fn restart() {
    if let Ok(exe) = std::env::current_exe() {
        restart_as(&exe);
    }
}

/// Like `restart`, with the .exe at this path. The new copy waits until this one is gone.
pub fn restart_as(exe: &std::path::Path) {
    let Ok(mut new) = std::process::Command::new(exe).arg("--restarted").spawn() else { return };
    std::thread::sleep(std::time::Duration::from_millis(1500));
    if matches!(new.try_wait(), Ok(None)) {
        unsafe {
            let nid = base(TRAY.load(Relaxed) as HWND);
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        std::process::exit(0);
    }
}

// ---------------------------------------------------------------- main window

fn main_window() -> HWND {
    let cur = MAIN.load(Relaxed);
    if cur != 0 && unsafe { IsWindow(cur as HWND) } != 0 {
        return cur as HWND;
    }
    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> BOOL {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid != unsafe { GetCurrentProcessId() } {
            return 1;
        }
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), 64) };
        if String::from_utf16_lossy(&buf[..n.max(0) as usize]) == "Zed::Window" {
            MAIN.store(h as isize, Relaxed);
            return 0;
        }
        1
    }
    unsafe { EnumWindows(Some(each), 0) };
    MAIN.load(Relaxed) as HWND
}

pub fn show_main() {
    let h = main_window();
    if h.is_null() {
        return;
    }
    unsafe {
        ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(h);
    }
}

/// Window X / Alt+F4: hide to the tray instead of quitting, so the relay keeps working.
pub fn hide_main() {
    let h = main_window();
    if !h.is_null() {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
    if !HINTED.swap(true, Relaxed) {
        unsafe { PostMessageW(TRAY.load(Relaxed) as HWND, WM_HINT, 0, 0) };
    }
}

pub fn main_visible() -> bool {
    let h = main_window();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0 && unsafe { IsIconic(h) } == 0
}

// ---------------------------------------------------------------- start with Windows

fn autostart() -> bool {
    let (k, v) = (w(RUN_KEY), w(RUN_VALUE));
    unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut()) == ERROR_SUCCESS }
}

fn set_autostart(on: bool) {
    let (k, v) = (w(RUN_KEY), w(RUN_VALUE));
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return };
            let data = w(&format!("\"{}\" --tray", exe.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), REG_SZ, data.as_ptr() as *const c_void, (data.len() * 2) as u32);
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr());
        }
    }
}

// ---------------------------------------------------------------- state snapshot

struct Snap {
    connected: bool,
    busy: Option<&'static str>,
    ping: Option<u32>,
    game: String,
}

fn snap() -> Snap {
    let s = STATE.get().unwrap().lock().unwrap();
    Snap {
        connected: backend::is_live(&s),
        busy: s.busy,
        ping: s.shown.back().copied().flatten(),
        game: s.settings.game.clone(),
    }
}

fn game_name(g: &str) -> &'static str {
    crate::games::by_id(g).name
}

fn status(s: &Snap) -> String {
    let ping = s.ping.map(|p| format!(" {p} ms")).unwrap_or_default();
    match (s.busy, s.connected) {
        (Some("CONNECTING"), _) => "Connecting... approve the admin prompt".into(),
        (Some("SWITCHING"), _) => "Switching...".into(),
        (Some(_), true) => "Disconnecting...".into(),
        (Some(b), false) => format!("{}...", b.to_lowercase()),
        (None, true) => format!("Connected{ping} ({})", game_name(&s.game)),
        (None, false) => format!("Not connected ({})", game_name(&s.game)),
    }
}

// ---------------------------------------------------------------- tray thread

pub fn start(state: State) {
    if STATE.set(state).is_err() {
        return;
    }
    std::thread::spawn(|| unsafe { run() });
}

unsafe fn load_icon(file: &str) -> HICON {
    unsafe {
        let path = w(&crate::widgets::assets_dir().join(file).to_string_lossy());
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let h = LoadImageW(null_mut(), path.as_ptr(), IMAGE_ICON, cx, cy, LR_LOADFROMFILE);
        if !h.is_null() {
            return h as HICON;
        }
        // Fall back to the icon embedded in the .exe, then to the stock one.
        let h = LoadIconW(GetModuleHandleW(null()), 1 as _);
        if !h.is_null() { h } else { LoadIconW(null_mut(), IDI_APPLICATION) }
    }
}

unsafe fn base(h: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = h;
    nid.uID = 1;
    nid
}

unsafe fn push_icon(h: HWND, msg: NOTIFY_ICON_MESSAGE, force: bool) {
    let s = snap();
    let tip = format!("LoL Route - {}", status(&s));
    let changed = LAST.with(|l| {
        let mut l = l.borrow_mut();
        let was = l.1;
        let changed = force || l.0 != tip || was != Some(s.connected);
        // While the window is hidden, say so when protection turns on or off.
        if let Some(was) = was {
            if was != s.connected && s.busy.is_none() && !main_visible() {
                unsafe { balloon(h, if s.connected { "Connected" } else { "Disconnected" }, &status(&s)) };
            }
        }
        *l = (tip.clone(), Some(s.connected));
        changed
    });
    if !changed {
        return;
    }
    unsafe {
        let mut nid = base(h);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = (if s.connected { ICON_ON.load(Relaxed) } else { ICON_OFF.load(Relaxed) }) as HICON;
        fill(&mut nid.szTip, &tip);
        Shell_NotifyIconW(msg, &nid);
    }
}

/// Green dot on the taskbar button while connected. The button is new each time the window comes back from
/// the tray, and a moment later than the window, so the dot is set a few times after every change.
unsafe fn dot(anew: bool) {
    type Unknown = *mut *const [usize; 21]; // ITaskbarList3
    BUTTON.with_borrow_mut(|(bar, was, again)| unsafe {
        let h = main_window();
        let now = (h as isize, !h.is_null() && IsWindowVisible(h) != 0, snap().connected);
        if anew || now != *was {
            (*was, *again) = (now, 3);
        }
        if *again == 0 || !now.1 {
            return;
        }
        *again -= 1;
        if bar.is_null() {
            let class = windows_sys::core::GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
            let list3 = windows_sys::core::GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);
            if CoCreateInstance(&class, null_mut(), CLSCTX_INPROC_SERVER, &list3, bar) < 0 || bar.is_null() {
                *bar = null_mut();
                return;
            }
            let start: unsafe extern "system" fn(*mut c_void) -> i32 = std::mem::transmute((**(*bar as Unknown))[3]);
            start(*bar);
        }
        let set: unsafe extern "system" fn(*mut c_void, HWND, HICON, *const u16) -> i32 = std::mem::transmute((**(*bar as Unknown))[18]);
        let icon = if now.2 { DOT.load(Relaxed) } else { 0 };
        set(*bar, h, icon as HICON, w("Connected").as_ptr());
    });
}

unsafe fn balloon(h: HWND, title: &str, text: &str) {
    unsafe {
        let mut nid = base(h);
        nid.uFlags = NIF_INFO;
        fill(&mut nid.szInfoTitle, title);
        fill(&mut nid.szInfo, text);
        nid.dwInfoFlags = NIIF_INFO;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn run() {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let cls = w(CLASS);
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = cls.as_ptr();
        RegisterClassW(&wc);
        let h = CreateWindowExW(0, cls.as_ptr(), cls.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null());
        TRAY.store(h as isize, Relaxed);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w("TaskbarCreated").as_ptr()), Relaxed);
        ICON_OFF.store(load_icon("icon-off.ico") as isize, Relaxed);
        let on = load_icon("icon.ico");
        ICON_ON.store(if on.is_null() { ICON_OFF.load(Relaxed) } else { on as isize }, Relaxed);
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        DOT.store(load_icon("icons/dot.ico") as isize, Relaxed);
        push_icon(h, NIM_ADD, true);
        SetTimer(h, 1, 1000, None);
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAY => {
                match (lp as u32) & 0xFFFF {
                    WM_LBUTTONUP => show_main(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => menu(h),
                    _ => {}
                }
                0
            }
            WM_SHOW_MAIN => {
                show_main();
                0
            }
            WM_HINT => {
                balloon(h, "LoL Route is still running", "Right-click this icon to connect or quit.");
                0
            }
            WM_TIMER => {
                push_icon(h, NIM_MODIFY, false);
                dot(false);
                0
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Relaxed) => {
                push_icon(h, NIM_ADD, true); // Explorer restarted: put the icon back
                dot(true);
                0
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

unsafe fn add(m: HMENU, id: usize, text: &str, flags: u32) {
    let t = w(text);
    unsafe { AppendMenuW(m, MF_STRING | flags, id, t.as_ptr()) };
}

unsafe fn menu(h: HWND) {
    unsafe {
        let s = snap();
        let chk = |on: bool| if on { MF_CHECKED } else { 0 };

        let m = CreatePopupMenu();
        add(m, 0, &status(&s), MF_GRAYED);
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        let toggle = match (s.busy, s.connected) {
            (Some(_), _) => "Working...",
            (None, true) => "Disconnect",
            (None, false) => "Connect",
        };
        add(m, ID_TOGGLE, toggle, if s.busy.is_some() { MF_GRAYED } else { 0 });

        let g = CreatePopupMenu();
        // the long rest of the list is in the window
        let near = |(i, g): &(usize, &crate::games::Game)| *i < crate::games::MAIN || s.game == g.id || crate::games::is_open(g.id);
        for (i, game) in crate::games::GAMES.iter().enumerate().filter(near) {
            let name = if crate::games::is_open(game.id) { format!("{} (open)", game.name) } else { game.name.into() };
            add(g, ID_GAME + i, &name, chk(s.game == game.id) | if s.busy.is_some() { MF_GRAYED } else { 0 });
        }
        let gl = w(&format!("Game: {}", game_name(&s.game)));
        AppendMenuW(m, MF_POPUP, g as usize, gl.as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        add(m, ID_OPEN, "Open dashboard", 0);
        SetMenuDefaultItem(m, ID_OPEN as u32, 0);
        add(m, ID_AUTOSTART, "Start with Windows", chk(autostart()));
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        add(m, ID_QUIT, if s.connected { "Disconnect and quit" } else { "Quit" }, if s.busy.is_some() { MF_GRAYED } else { 0 });

        let mut pt: POINT = zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(h); // so the menu closes when clicking elsewhere
        let id = TrackPopupMenu(m, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, h, null()) as usize;
        PostMessageW(h, WM_NULL, 0, 0);
        DestroyMenu(m);

        let queue = |c: Cmd| CMDS.lock().unwrap().push(c);
        match id {
            ID_TOGGLE => queue(Cmd::Toggle),
            ID_GAME.. => queue(Cmd::Game(crate::games::GAMES[id - ID_GAME].id)),
            ID_OPEN => show_main(),
            ID_AUTOSTART => set_autostart(!autostart()),
            ID_QUIT => quit(h, s.connected),
            _ => {}
        }
    }
}

/// Quit. A tunnel left up without this process would have no duplicator behind it and cut the
/// game (or all) traffic, so disconnect first; if that is refused, keep running.
unsafe fn quit(h: HWND, connected: bool) {
    unsafe {
        if connected {
            balloon(h, "Disconnecting", "Press Yes when Windows asks.");
            if !backend::disconnect_blocking(STATE.get().unwrap()) {
                balloon(h, "Still running", "Could not disconnect, so LoL Route stays open.");
                return;
            }
        }
        let nid = base(h);
        Shell_NotifyIconW(NIM_DELETE, &nid);
        std::process::exit(0);
    }
}
