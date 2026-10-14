//! The Windows layer: one thread with a message-only window that receives everything, turned
//! into calls on [`WatcherCore`].
//!
//! - **The foreground app**: `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`, out of context (no DLL
//!   goes into any process; the system queues the events to this thread).
//! - **Title changes**: `EVENT_OBJECT_NAMECHANGE`, hooked for the foreground app's process only
//!   (never a browser's or an excluded app's), and only the foreground window's own caption
//!   counts. A change marks the window dirty; it is read on the next tick, so a burst costs one
//!   read.
//! - **Lock and fast user switching**: `WTSRegisterSessionNotification`; the state at start
//!   and every 30 ticks from `WTSQuerySessionInformation`.
//! - **Sleep**: suspend and resume (`RegisterSuspendResumeNotification`) and the console
//!   display state (`GUID_CONSOLE_DISPLAY_STATE`), both through callbacks that post to the
//!   window ([`crate::power`]).
//! - **The 1 s tick**: a coalescable timer with 0.5 s of tolerance.
//!
//! No keyboard or mouse hook, ever: idle comes from `GetLastInputInfo`. No UI Automation or
//! MSAA: titles come from `GetWindowTextW`, Office's document from its object model
//! ([`office`]).
//!
//! Every callback queues a [`WinEvent`] and drains the queue, as on macOS: re-entrant
//! callbacks wait their turn.

pub mod office;
pub mod sys;

use crate::doc::{self, office_kind};
use crate::power::{Change, SleepState};
use kudu_capture::{BucketKind, Permission, Sink, Watcher, WatcherError};
use kudu_watcher::core::{
    AppInfo, Config, Os, WatcherCore, WatcherNames, WatcherStatus, WindowRead,
};
use kudu_watcher::doc::WindowSnapshot;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    PowerSettingRegisterNotification, PowerSettingUnregisterNotification,
    RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification,
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
};
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW, GetMessageW,
    KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW, SetCoalescableTimer,
    TranslateMessage, DEVICE_NOTIFY_CALLBACK, EVENT_OBJECT_NAMECHANGE, EVENT_SYSTEM_FOREGROUND,
    HWND_MESSAGE, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    WINDOW_EX_STYLE, WINDOW_STYLE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
    WM_DESTROY, WM_POWERBROADCAST, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSEXW,
};

/// Posted by the power callbacks: `wParam` 1 suspend, 0 resume.
pub const WM_SUSPEND: u32 = WM_APP + 1;
/// Posted by the power callbacks: `wParam` is the display state (0 off, 1 on, 2 dimmed).
pub const WM_DISPLAY: u32 = WM_APP + 2;
/// Stops the watcher's thread.
pub const WM_STOP: u32 = WM_APP + 3;

/// `WM_WTSSESSION_CHANGE` reasons.
pub const WTS_CONSOLE_CONNECT: usize = 1;
pub const WTS_CONSOLE_DISCONNECT: usize = 2;
pub const WTS_REMOTE_CONNECT: usize = 3;
pub const WTS_REMOTE_DISCONNECT: usize = 4;
pub const WTS_SESSION_LOGOFF: usize = 6;
pub const WTS_SESSION_LOCK: usize = 7;
pub const WTS_SESSION_UNLOCK: usize = 8;

const OBJID_WINDOW: i32 = 0;
const CHILDID_SELF: i32 = 0;
const TIMER_ID: usize = 1;

/// Something that happened, queued for the watcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WinEvent {
    Foreground(isize),
    Locked,
    Unlocked,
    SessionActive(bool),
    Suspend,
    Resume,
    Display(u32),
    LogOff,
    Tick,
}

#[derive(Clone)]
pub struct WinOptions {
    /// Don't reconcile the lock state with the session, so a lock posted by a test stays.
    pub test_notifications: bool,
    pub tick_ms: u32,
    pub tolerance_ms: u32,
    /// Called (on the watcher's thread) when the session logs off: the daemon flushes and
    /// stops.
    pub on_logoff: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Default for WinOptions {
    fn default() -> Self {
        WinOptions {
            test_notifications: false,
            tick_ms: 1000,
            tolerance_ms: 500,
            on_logoff: None,
        }
    }
}

/// The watcher's status for `kudu status`: the shared counters and Office's. No captured data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WinStatus {
    #[serde(flatten)]
    pub core: WatcherStatus,
    pub office_calls: u64,
    pub office_timeouts: u64,
    pub office_failures: u64,
    pub title_events: u64,
    pub display_off: bool,
}

/// Set by the title hook; read (and cleared) by the next event.
static WINDOW_DIRTY: AtomicBool = AtomicBool::new(false);
static TITLE_EVENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The real OS.
struct WinOs {
    office: office::OfficeReader,
    title_hook: Option<HWINEVENTHOOK>,
}

impl WinOs {
    /// The foreground window, if it belongs to `app`.
    fn window_of(&self, app: &AppInfo) -> Option<HWND> {
        let h = sys::foreground();
        if h.is_invalid() {
            return None;
        }
        let owner = sys::app_of_window(h)?;
        (owner.pid == app.pid).then_some(h)
    }
}

impl Os for WinOs {
    fn ax_trusted(&mut self) -> bool {
        // Windows needs no grant to read another app's caption.
        true
    }

    fn read_window(&mut self, app: &AppInfo) -> WindowRead {
        let Some(h) = self.window_of(app) else {
            // The foreground moved on; its own event follows.
            return WindowRead::Failed;
        };
        let title = sys::caption(h);
        let mut snap = WindowSnapshot {
            title,
            ..Default::default()
        };
        if let Some(kind) = office_kind(&app.app_id) {
            if let Some(d) = self.office.read(h, kind) {
                snap.document = Some(d.full_name);
                snap.app_edited = Some(!d.saved);
                snap.app_untitled = Some(d.never_saved);
            }
        }
        if snap.title.is_none() && snap.document.is_none() {
            return WindowRead::NoWindow;
        }
        WindowRead::Window(snap)
    }

    fn watch(&mut self, app: Option<&AppInfo>) {
        if let Some(h) = self.title_hook.take() {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        if let Some(app) = app {
            let h = unsafe {
                SetWinEventHook(
                    EVENT_OBJECT_NAMECHANGE,
                    EVENT_OBJECT_NAMECHANGE,
                    None,
                    Some(on_title),
                    app.pid as u32,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if !h.is_invalid() {
                self.title_hook = Some(h);
            }
        }
    }

    fn seconds_since_input(&mut self) -> f64 {
        sys::seconds_since_input()
    }

    fn display_sleep_prevented(&mut self) -> bool {
        sys::display_required()
    }

    fn screen_locked(&mut self) -> Option<bool> {
        sys::session_locked()
    }

    fn frontmost(&mut self) -> Option<AppInfo> {
        sys::app_of_window(sys::foreground())
    }
}

struct ThreadState {
    core: WatcherCore,
    os: WinOs,
    sleep: SleepState,
    status: Arc<Mutex<WinStatus>>,
    on_logoff: Option<Arc<dyn Fn() + Send + Sync>>,
}

thread_local! {
    static STATE: RefCell<Option<ThreadState>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<WinEvent>> = const { RefCell::new(VecDeque::new()) };
}

/// Queues an event and handles everything queued. Watcher thread only.
fn post(event: WinEvent) {
    QUEUE.with(|q| q.borrow_mut().push_back(event));
    drain();
}

fn drain() {
    STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return;
        };
        let Some(st) = guard.as_mut() else {
            QUEUE.with(|q| q.borrow_mut().clear());
            return;
        };
        let mut logoff = false;
        while let Some(ev) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            let now = sys::now();
            if WINDOW_DIRTY.swap(false, Ordering::Relaxed) {
                st.core.window_changed();
            }
            let change = match ev {
                WinEvent::Foreground(h) => {
                    if let Some(app) = sys::app_of_window(HWND(h as *mut _)) {
                        st.os.office.clear_backoff();
                        st.core.activated(&mut st.os, now, app);
                    }
                    None
                }
                WinEvent::Locked => {
                    st.core.lock(&mut st.os, now);
                    None
                }
                WinEvent::Unlocked => {
                    st.core.unlock(&mut st.os, now);
                    None
                }
                WinEvent::SessionActive(active) => {
                    st.core.session_active(&mut st.os, now, active);
                    None
                }
                WinEvent::Suspend => st.sleep.suspend(),
                WinEvent::Resume => st.sleep.resume(),
                WinEvent::Display(state) => st.sleep.display(state, now.mono_ms as u64),
                WinEvent::LogOff => {
                    logoff = true;
                    None
                }
                WinEvent::Tick => {
                    let c = st.sleep.input_seen(sys::last_input_ms());
                    apply(st, c, now);
                    st.core.tick(&mut st.os, now);
                    None
                }
            };
            apply(st, change, now);
        }
        let mut status = WinStatus {
            core: st.core.status(),
            office_calls: st.os.office.calls,
            office_timeouts: st.os.office.timeouts,
            office_failures: st.os.office.failures,
            title_events: TITLE_EVENTS.load(Ordering::Relaxed),
            display_off: st.sleep.asleep(),
        };
        status.core.asleep = st.sleep.asleep();
        let handle = st.status.clone();
        let on_logoff = st.on_logoff.clone();
        drop(guard);
        if let Ok(mut s) = handle.lock() {
            *s = status;
        }
        if logoff {
            if let Some(f) = on_logoff {
                f();
            }
        }
    });
}

fn apply(st: &mut ThreadState, change: Option<Change>, now: kudu_watcher::core::Now) {
    match change {
        Some(Change::Sleep) => st.core.sleep(now),
        Some(Change::Wake) => st.core.wake(&mut st.os, now),
        None => {}
    }
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND && !hwnd.is_invalid() {
        post(WinEvent::Foreground(hwnd.0 as isize));
    }
}

unsafe extern "system" fn on_title(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Only the foreground window's own caption: not a button's, a tab's or a list item's.
    if event == EVENT_OBJECT_NAMECHANGE
        && id_object == OBJID_WINDOW
        && id_child == CHILDID_SELF
        && hwnd == sys::foreground()
    {
        TITLE_EVENTS.fetch_add(1, Ordering::Relaxed);
        WINDOW_DIRTY.store(true, Ordering::Relaxed);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => post(WinEvent::Tick),
        WM_WTSSESSION_CHANGE => match wp.0 {
            WTS_SESSION_LOCK => post(WinEvent::Locked),
            WTS_SESSION_UNLOCK => post(WinEvent::Unlocked),
            WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => post(WinEvent::SessionActive(true)),
            WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => post(WinEvent::SessionActive(false)),
            WTS_SESSION_LOGOFF => post(WinEvent::LogOff),
            _ => {}
        },
        // Delivered to a window registered for it, or posted by a test.
        WM_POWERBROADCAST => match wp.0 as u32 {
            PBT_APMSUSPEND => post(WinEvent::Suspend),
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => post(WinEvent::Resume),
            _ => {}
        },
        WM_SUSPEND => post(if wp.0 == 1 {
            WinEvent::Suspend
        } else {
            WinEvent::Resume
        }),
        WM_DISPLAY => post(WinEvent::Display(wp.0 as u32)),
        WM_STOP => {
            let _ = DestroyWindow(hwnd);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// The power callbacks run on a system thread: they only post to the window.
unsafe extern "system" fn on_suspend_resume(
    context: *const core::ffi::c_void,
    kind: u32,
    _setting: *const core::ffi::c_void,
) -> u32 {
    let hwnd = HWND(context as *mut _);
    let wp = match kind {
        PBT_APMSUSPEND => Some(1),
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Some(0),
        _ => None,
    };
    if let Some(wp) = wp {
        let _ = PostMessageW(Some(hwnd), WM_SUSPEND, WPARAM(wp), LPARAM(0));
    }
    0
}

unsafe extern "system" fn on_display(
    context: *const core::ffi::c_void,
    _kind: u32,
    setting: *const core::ffi::c_void,
) -> u32 {
    if setting.is_null() {
        return 0;
    }
    let s = &*(setting as *const POWERBROADCAST_SETTING);
    if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && s.DataLength >= 4 {
        let state = std::ptr::read_unaligned(s.Data.as_ptr() as *const u32);
        let hwnd = HWND(context as *mut _);
        let _ = PostMessageW(Some(hwnd), WM_DISPLAY, WPARAM(state as usize), LPARAM(0));
    }
    0
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The watcher's window class: one name per build (`kudu_brand`), so tests can find a
/// daemon's window and post the session and power messages to it, and to nothing else.
pub fn window_class() -> String {
    kudu_brand::ACTIVE.windows_window_class()
}

/// Every watcher window of the process `pid` (message-only windows of [`window_class`]).
pub fn watcher_windows(pid: u32) -> Vec<isize> {
    let class = wide(&window_class());
    let mut out = Vec::new();
    let mut after: Option<HWND> = None;
    unsafe {
        while let Ok(h) = FindWindowExW(
            Some(HWND_MESSAGE),
            after,
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
        ) {
            if h.is_invalid() {
                break;
            }
            if sys::window_pid(h) == pid {
                out.push(h.0 as isize);
            }
            after = Some(h);
        }
    }
    out
}

/// Posts a message to a watcher window (tests: a lock, an unlock, a suspend, a resume).
pub fn post_to(hwnd: isize, msg: u32, wparam: usize) -> bool {
    unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(wparam), LPARAM(0)).is_ok() }
}

/// The Windows watcher. It runs on a thread of its own from [`Watcher::start`] until
/// [`Watcher::stop`].
pub struct WinWatcher {
    cfg: Option<Config>,
    options: WinOptions,
    status: Arc<Mutex<WinStatus>>,
    hwnd: Arc<AtomicIsize>,
    thread: Option<JoinHandle<()>>,
}

impl WinWatcher {
    /// `cfg` gets the Windows names and rules here.
    pub fn new(mut cfg: Config, options: WinOptions) -> WinWatcher {
        cfg.names = WatcherNames::WINDOWS;
        cfg.describe_window = doc::window_obs;
        if options.test_notifications {
            cfg.lock_poll_ticks = 0;
        }
        WinWatcher {
            cfg: Some(cfg),
            options,
            status: Arc::new(Mutex::new(WinStatus::default())),
            hwnd: Arc::new(AtomicIsize::new(0)),
            thread: None,
        }
    }

    pub fn status_handle(&self) -> Arc<Mutex<WinStatus>> {
        self.status.clone()
    }

    /// The watcher's message-only window, once started.
    pub fn hwnd(&self) -> isize {
        self.hwnd.load(Ordering::SeqCst)
    }
}

/// Registrations to undo when the thread ends.
struct Registrations {
    hwnd: HWND,
    foreground: HWINEVENTHOOK,
    suspend: Option<HPOWERNOTIFY>,
    display: Option<*mut core::ffi::c_void>,
    session: bool,
}

impl Drop for Registrations {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.foreground);
            if let Some(h) = self.suspend.take() {
                let _ = UnregisterSuspendResumeNotification(h);
            }
            if let Some(h) = self.display.take() {
                let _ = PowerSettingUnregisterNotification(HPOWERNOTIFY(h as _));
            }
            if self.session {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
            }
            let _ = KillTimer(Some(self.hwnd), TIMER_ID);
        }
    }
}

fn run_thread(
    cfg: Config,
    options: WinOptions,
    sink: Arc<dyn Sink>,
    status: Arc<Mutex<WinStatus>>,
    hwnd_out: Arc<AtomicIsize>,
    ready: mpsc::Sender<Result<(), String>>,
) {
    let class = wide(&window_class());
    let hwnd = unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            let _ = ready.send(Err("no module handle".into()));
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        // A second watcher in the same process finds the class already registered.
        RegisterClassExW(&wc);
        match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(module.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                let _ = ready.send(Err(format!("cannot create the watcher's window: {e}")));
                return;
            }
        }
    };
    hwnd_out.store(hwnd.0 as isize, Ordering::SeqCst);

    let now = sys::now();
    let mut os = WinOs {
        office: office::OfficeReader::new(),
        title_hook: None,
    };
    let mut core = WatcherCore::new(cfg, sink, now);
    core.start(&mut os, now);

    // The power callbacks' parameters must outlive the registrations: they live on this
    // thread's stack until it ends.
    let suspend_params = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(on_suspend_resume),
        Context: hwnd.0 as *mut _,
    };
    let display_params = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(on_display),
        Context: hwnd.0 as *mut _,
    };
    let regs = unsafe {
        let foreground = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let suspend = RegisterSuspendResumeNotification(
            HANDLE(&suspend_params as *const _ as *mut _),
            DEVICE_NOTIFY_CALLBACK,
        )
        .ok();
        let mut display: *mut core::ffi::c_void = std::ptr::null_mut();
        let display_ok = PowerSettingRegisterNotification(
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_CALLBACK,
            HANDLE(&display_params as *const _ as *mut _),
            &mut display,
        )
        .is_ok();
        let session = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_ok();
        SetCoalescableTimer(
            Some(hwnd),
            TIMER_ID,
            options.tick_ms,
            None,
            options.tolerance_ms,
        );
        Registrations {
            hwnd,
            foreground,
            suspend,
            display: display_ok.then_some(display),
            session,
        }
    };
    if regs.foreground.is_invalid() {
        let _ = ready.send(Err("SetWinEventHook(EVENT_SYSTEM_FOREGROUND) failed".into()));
        return;
    }

    if let Ok(mut s) = status.lock() {
        s.core = core.status();
    }
    STATE.with(|cell| {
        *cell.borrow_mut() = Some(ThreadState {
            core,
            os,
            sleep: SleepState::default(),
            status: status.clone(),
            on_logoff: options.on_logoff.clone(),
        });
    });
    drain();
    let _ = ready.send(Ok(()));

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(regs);
    let state = STATE.with(|cell| cell.borrow_mut().take());
    if let Some(mut st) = state {
        st.os.watch(None);
    }
    hwnd_out.store(0, Ordering::SeqCst);
}

impl Watcher for WinWatcher {
    fn name(&self) -> &str {
        "win"
    }

    fn kinds(&self) -> &[BucketKind] {
        &[
            BucketKind::App,
            BucketKind::Window,
            BucketKind::Afk,
            BucketKind::System,
        ]
    }

    fn permission(&self) -> Permission {
        Permission::NotRequired
    }

    fn start(&mut self, sink: Arc<dyn Sink>) -> Result<(), WatcherError> {
        let cfg = self
            .cfg
            .take()
            .ok_or_else(|| WatcherError::Failed("already started".into()))?;
        let (tx, rx) = mpsc::channel();
        let options = self.options.clone();
        let status = self.status.clone();
        let hwnd = self.hwnd.clone();
        let thread = std::thread::Builder::new()
            .name("watcher".into())
            .spawn(move || run_thread(cfg, options, sink, status, hwnd, tx))
            .map_err(|e| WatcherError::Failed(e.to_string()))?;
        match rx.recv() {
            Ok(Ok(())) => {
                self.thread = Some(thread);
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(WatcherError::Failed(e))
            }
            Err(_) => Err(WatcherError::Failed("the watcher's thread ended".into())),
        }
    }

    fn stop(&mut self) -> Result<(), WatcherError> {
        let h = self.hwnd.load(Ordering::SeqCst);
        if h != 0 {
            post_to(h, WM_STOP, 0);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        Ok(())
    }
}
