//! Windows: an icon in the notification area (Shell_NotifyIcon) owned by a hidden window, whose
//! message loop runs on the main thread while the watcher runs on its own.

use super::{open_folder, TITLE};
use crate::autostart;
use crate::icon::{self, Level};
use crate::status::Shared;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, HICON, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG,
    SM_CXSMICON, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_STATUS: u32 = WM_APP + 2;
/// The watcher has ended (an update started the new version): close.
const WM_DONE: u32 = WM_APP + 3;
const ID_PAUSE: usize = 10;
const ID_AUTOSTART: usize = 11;
const ID_OPEN: usize = 12;
const ID_QUIT: usize = 13;
const ID_UPDATE: usize = 14;

struct Ctx {
    shared: Arc<Shared>,
    state_dir: PathBuf,
    taskbar_created: u32,
    watcher: Mutex<Option<JoinHandle<()>>>,
    /// The HICON shown now.
    icon: AtomicUsize,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Shows the icon and runs `watch` on a thread of its own until the user quits.
pub fn run(shared: Arc<Shared>, state_dir: PathBuf, watch: impl FnOnce() + Send + 'static) {
    let class = wide("larp-rpc-tray");
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        )
    };
    if hwnd.is_null() {
        log!("no tray icon (cannot create its window); running without one");
        watch();
        return;
    }
    let taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    let ctx = CTX.get_or_init(|| Ctx {
        shared: shared.clone(),
        state_dir,
        taskbar_created,
        watcher: Mutex::new(None),
        icon: AtomicUsize::new(0),
    });
    update_icon(hwnd, ctx, NIM_ADD);
    let target = hwnd as usize;
    shared.on_change(Box::new(move || unsafe {
        PostMessageW(target as HWND, WM_STATUS, 0, 0);
    }));
    *ctx.watcher.lock().unwrap() = Some(std::thread::spawn(move || {
        watch();
        unsafe { PostMessageW(target as HWND, WM_DONE, 0, 0) };
    }));

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(ctx) = CTX.get() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_TRAY => {
            let event = (lp as u32) & 0xFFFF;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP || event == WM_CONTEXTMENU {
                show_menu(hwnd, ctx);
            }
            0
        }
        WM_STATUS => {
            update_icon(hwnd, ctx, NIM_MODIFY);
            0
        }
        WM_DONE => {
            Shell_NotifyIconW(NIM_DELETE, &notify_data(hwnd));
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        // Explorer restarted: the icon has to be added again
        m if m == ctx.taskbar_created && m != 0 => {
            update_icon(hwnd, ctx, NIM_ADD);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn notify_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

fn update_icon(hwnd: HWND, ctx: &Ctx, op: u32) {
    let s = ctx.shared.status();
    let icon = make_icon(s.level);
    let mut nid = notify_data(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon;
    let tip: Vec<u16> = format!("larp-rpc\n{}\n{}", s.game, s.discord)
        .encode_utf16()
        .collect();
    let n = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    unsafe { Shell_NotifyIconW(op, &nid) };
    let old = ctx.icon.swap(icon as usize, Ordering::SeqCst);
    if old != 0 {
        unsafe { DestroyIcon(old as HICON) };
    }
}

fn make_icon(level: Level) -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    let bgra: Vec<u8> = icon::rgba(size, level)
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    // the AND mask is unused when the colour image has alpha, but must be there
    let mask = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
    unsafe {
        CreateIcon(
            null_mut(),
            size as i32,
            size as i32,
            1,
            32,
            mask.as_ptr(),
            bgra.as_ptr(),
        )
    }
}

fn show_menu(hwnd: HWND, ctx: &Ctx) {
    let s = ctx.shared.status();
    let cmd = unsafe {
        let menu = CreatePopupMenu();
        let item = |flags: u32, id: usize, text: &str| {
            let w = wide(text);
            AppendMenuW(menu, flags, id, w.as_ptr());
        };
        item(MF_STRING | MF_GRAYED, 0, TITLE);
        item(MF_STRING | MF_GRAYED, 0, &s.game);
        item(MF_STRING | MF_GRAYED, 0, &s.discord);
        if !s.update.is_empty() {
            item(MF_STRING | MF_GRAYED, 0, &s.update);
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let check = |on: bool| if on { MF_CHECKED } else { 0 };
        item(
            MF_STRING | check(!ctx.shared.paused()),
            ID_PAUSE,
            "Show in Discord",
        );
        item(
            MF_STRING | check(autostart::enabled()),
            ID_AUTOSTART,
            "Start with Windows",
        );
        item(MF_STRING, ID_UPDATE, "Check for updates");
        item(MF_STRING, ID_OPEN, "Open log folder");
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        item(MF_STRING, ID_QUIT, "Quit");

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // without this the menu does not close when clicking elsewhere
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        cmd as usize
    };
    match cmd {
        ID_PAUSE => {
            ctx.shared.paused.fetch_xor(true, Ordering::SeqCst);
        }
        ID_AUTOSTART => match autostart::set(!autostart::enabled()) {
            Ok(msg) => log!("{msg}"),
            Err(e) => log!("autostart: {e}"),
        },
        ID_OPEN => open_folder(&ctx.state_dir),
        ID_UPDATE => ctx.shared.check_updates.store(true, Ordering::SeqCst),
        ID_QUIT => {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &notify_data(hwnd)) };
            ctx.shared.quit.store(true, Ordering::SeqCst);
            if let Some(w) = ctx.watcher.lock().unwrap().take() {
                let _ = w.join();
            }
            unsafe { DestroyWindow(hwnd) };
        }
        _ => {}
    }
}
