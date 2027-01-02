//! The Windows notification-area icon: show/hide on click, a menu, and
//! balloon notifications (GLib can't show notifications on Windows). Lives on
//! its own thread with a hidden window; state arrives through a channel, and
//! clicks go to the GTK side as [`TrayAction`]s.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NOSOUND, NIIF_USER, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
    HICON, IDI_APPLICATION, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
    TPM_NONOTIFY, TPM_RETURNCMD, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
    WNDCLASSW,
};

use super::{TrayAction, TrayState};

/// The icon tells us about clicks with this message.
const WM_ICON: u32 = WM_APP + 1;
/// Something is waiting in the channel.
const WM_WAKE: u32 = WM_APP + 2;

/// The tray's window while it has an icon.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Take the icon away when zchat exits; a dead one would stay until the
/// mouse passes over it.
pub fn remove_icon() {
    let hwnd = WINDOW.swap(0, Ordering::SeqCst);
    if hwnd != 0 {
        let d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd as HWND,
            uID: 1,
            ..Default::default()
        };
        // SAFETY: `d` is initialised; an unknown icon makes this fail only.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
    }
}

enum Cmd {
    State(TrayState),
    Notify {
        title: String,
        body: String,
        buffer: Option<String>,
    },
}

struct Tray {
    hwnd: HWND,
    icon: HICON,
    state: TrayState,
    rx: mpsc::Receiver<Cmd>,
    tx: async_channel::Sender<TrayAction>,
    /// The buffer the last balloon was about.
    balloon: Option<String>,
    /// Explorer restarted: the icon has to be added again.
    taskbar_created: u32,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Copy `s` into a fixed, NUL-terminated field, cutting it at a character.
fn put(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for c in s.chars() {
        if n + c.len_utf16() >= dst.len() {
            break;
        }
        n += c.encode_utf16(&mut dst[n..]).len();
    }
    dst[n] = 0;
}

impl Tray {
    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_ICON,
            hIcon: self.icon,
            ..Default::default()
        };
        put(&mut d.szTip, &self.state.summary());
        d
    }

    fn send(&self, msg: u32, d: &NOTIFYICONDATAW) -> bool {
        // SAFETY: `d` is a fully initialised NOTIFYICONDATAW.
        unsafe { Shell_NotifyIconW(msg, d) != 0 }
    }

    /// Take what the GTK side sent. False when it is gone.
    fn receive(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(Cmd::State(s)) => {
                    self.state = s;
                    self.send(NIM_MODIFY, &self.data());
                }
                Ok(Cmd::Notify {
                    title,
                    body,
                    buffer,
                }) => {
                    let mut d = self.data();
                    d.uFlags |= NIF_INFO;
                    // zchat plays its own sound, if any.
                    d.dwInfoFlags = NIIF_USER | NIIF_NOSOUND;
                    put(&mut d.szInfoTitle, &title);
                    // An empty text would remove the balloon instead.
                    put(&mut d.szInfo, if body.is_empty() { " " } else { &body });
                    self.balloon = buffer;
                    if !self.send(NIM_MODIFY, &d) {
                        log::warn!("tray: could not show a notification");
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        }
    }
}

/// Show the menu and return what was chosen. Runs its own message loop, so
/// TRAY must not be borrowed meanwhile.
fn menu(hwnd: HWND, state: &TrayState) -> Option<TrayAction> {
    let mut actions = Vec::new();
    // SAFETY: plain menu calls on handles made here; strings are
    // NUL-terminated and copied by AppendMenuW. DestroyMenu also frees the
    // attached submenu.
    unsafe {
        let m = CreatePopupMenu();
        let nets = CreatePopupMenu();
        let mut add = |to, label: &str, flags: u32, action: TrayAction| {
            actions.push(action);
            // A "&" would mark a keyboard shortcut.
            let label = wide(&label.replace('&', "&&"));
            AppendMenuW(to, MF_STRING | flags, actions.len(), label.as_ptr());
        };
        if state.window_visible {
            add(m, "Hide zchat", 0, TrayAction::Hide);
        } else {
            add(m, "Show zchat", 0, TrayAction::Show);
        }
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        for (name, connected) in &state.networks {
            let on = if *connected { MF_CHECKED } else { 0 };
            add(nets, name, on, TrayAction::Connect(name.clone()));
        }
        if state.networks.is_empty() {
            AppendMenuW(nets, MF_GRAYED, 0, wide("No networks").as_ptr());
        }
        AppendMenuW(m, MF_POPUP, nets as usize, wide("Networks").as_ptr());
        add(m, "Mark all read", 0, TrayAction::MarkAllRead);
        add(m, "Preferences…", 0, TrayAction::Preferences);
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        add(m, "Quit", 0, TrayAction::Quit);

        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        // Without these two the menu doesn't close on a click elsewhere.
        SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_NONOTIFY,
            p.x,
            p.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(m);
        usize::try_from(id)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| actions.into_iter().nth(i))
    }
}

/// Run `f` on the tray unless it's gone or (re-entrantly) in use.
fn with<R>(f: impl FnOnce(&mut Tray) -> R) -> Option<R> {
    TRAY.with(|t| t.try_borrow_mut().ok()?.as_mut().map(f))
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ICON => {
            let action = match lp as u32 {
                WM_LBUTTONUP => Some(TrayAction::Toggle),
                WM_RBUTTONUP => with(|t| t.state.clone()).and_then(|s| menu(hwnd, &s)),
                NIN_BALLOONUSERCLICK => with(|t| t.balloon.take()).map(|b| match b {
                    Some(buffer) => TrayAction::OpenBuffer(buffer),
                    None => TrayAction::Show,
                }),
                _ => None,
            };
            if let Some(a) = action {
                with(|t| t.tx.try_send(a));
            }
            0
        }
        WM_WAKE => {
            if with(Tray::receive) == Some(false) {
                DestroyWindow(hwnd);
            }
            0
        }
        // Only the GTK side ends the tray.
        WM_CLOSE => 0,
        WM_DESTROY => {
            with(|t| t.send(NIM_DELETE, &t.data()));
            PostQuitMessage(0);
            0
        }
        _ => {
            if with(|t| t.taskbar_created == msg && msg != 0) == Some(true) {
                with(|t| t.send(NIM_ADD, &t.data()));
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }
}

/// The tray thread: make the window and the icon, report the window (0 when
/// that failed), then handle messages until the GTK side is gone.
fn run(
    rx: mpsc::Receiver<Cmd>,
    tx: async_channel::Sender<TrayAction>,
    ready: &mpsc::Sender<isize>,
) {
    let class = wide("zchat-tray");
    // SAFETY: the class name and window procedure outlive the window, which
    // belongs to this thread; messages are handled here only.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        // The program's own icon (packaging/windows/zchat.rc), resource 1.
        let mut icon = LoadIconW(instance, std::ptr::without_provenance(1));
        if icon.is_null() {
            icon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        }
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            hIcon: icon,
            ..Default::default()
        };
        RegisterClassW(&wc);
        // A hidden top-level window, not a message-only one: those don't get
        // the "TaskbarCreated" broadcast.
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(0);
            return;
        }
        let tray = Tray {
            hwnd,
            icon,
            state: TrayState::default(),
            rx,
            tx,
            balloon: None,
            taskbar_created: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
        };
        let added = tray.send(NIM_ADD, &tray.data());
        TRAY.with(|t| *t.borrow_mut() = Some(tray));
        if !added {
            let _ = ready.send(0);
            DestroyWindow(hwnd);
            return;
        }
        WINDOW.store(hwnd as isize, Ordering::SeqCst);
        let _ = ready.send(hwnd as isize);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Handle for pushing state and notifications to the tray thread.
pub struct TrayHandle {
    /// None only while dropping.
    tx: Option<mpsc::Sender<Cmd>>,
    hwnd: isize,
}

impl TrayHandle {
    /// Start the tray thread. `None` (and a log line) without a taskbar.
    pub fn spawn(actions: async_channel::Sender<TrayAction>) -> Option<TrayHandle> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("zchat-tray".into())
            .spawn(move || run(rx, actions, &ready_tx))
            .ok()?;
        match ready_rx.recv() {
            Ok(hwnd) if hwnd != 0 => Some(TrayHandle { tx: Some(tx), hwnd }),
            _ => {
                log::warn!("tray: no notification area");
                None
            }
        }
    }

    fn wake(&self) {
        // SAFETY: posting to a window that is gone just fails.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_WAKE, 0, 0);
        }
    }

    fn send(&self, c: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(c);
        }
        self.wake();
    }

    pub fn update(&self, state: TrayState) {
        self.send(Cmd::State(state));
    }

    /// Show a notification; clicking it opens `buffer` (a buffer key).
    pub fn notify(&self, title: &str, body: &str, buffer: Option<String>) {
        self.send(Cmd::Notify {
            title: title.to_string(),
            body: body.to_string(),
            buffer,
        });
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        // Hang up, and wake the thread so it notices.
        remove_icon();
        self.tx = None;
        self.wake();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_texts_are_cut_at_a_character() {
        let mut b = [1u16; 4];
        super::put(&mut b, "ab🦀");
        assert_eq!(b, [97, 98, 0, 1]);
        super::put(&mut b, "a🦀");
        assert_eq!(b[3], 0);
        super::put(&mut b, "");
        assert_eq!(b[0], 0);
    }
}
