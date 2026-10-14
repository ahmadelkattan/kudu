//! The macOS layer: notifications, Accessibility observers and a 1 s timer, all on the main
//! thread's run loop, turned into calls on [`WatcherCore`].
//!
//! Every callback only queues a [`MacEvent`] and drains the queue; the queue makes re-entrant
//! callbacks safe (an event raised while another is being handled waits its turn). The daemon
//! calls [`MacWatcher::start`] on the main thread and then runs the main run loop.

pub mod ax;
pub mod strings;
pub mod sys;

use crate::core::{AppInfo, Config, Os, WatcherCore, WatcherStatus, WindowRead};
use block2::RcBlock;
use kudu_capture::{BucketKind, Permission, Sink, Watcher, WatcherError};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::{
    kCFRunLoopCommonModes, CFAbsoluteTimeGetCurrent, CFRetained, CFRunLoop, CFRunLoopTimer,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSNotificationName,
    NSString,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ptr::NonNull;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// The lock notifications macOS posts.
pub const SCREEN_LOCKED: &str = "com.apple.screenIsLocked";
pub const SCREEN_UNLOCKED: &str = "com.apple.screenIsUnlocked";
/// Test-only names, observed when [`MacOptions::test_notifications`] is set, so end-to-end
/// tests can simulate a lock without other apps reacting to a fake system one.
pub const TEST_SCREEN_LOCKED: &str = kudu_brand::TEST_SCREEN_LOCKED;
pub const TEST_SCREEN_UNLOCKED: &str = kudu_brand::TEST_SCREEN_UNLOCKED;

/// Something that happened, queued for the watcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacEvent {
    Activated(AppInfo),
    ScreenLocked,
    ScreenUnlocked,
    SessionActive(bool),
    WillSleep,
    DidWake,
    Tick,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MacOptions {
    /// Also observe the test-only lock names (`kudu_brand::TEST_NOTIFICATION_PREFIX`), and don't
    /// reconcile the lock state with the session (which would undo a simulated lock).
    pub test_notifications: bool,
    /// Read only this process's own windows (which needs no Accessibility grant), as if
    /// trusted. For the in-process AppKit tests.
    pub self_test: bool,
    /// Timer interval and tolerance, in seconds.
    pub tick_s: f64,
    pub tolerance_s: f64,
}

impl MacOptions {
    pub fn new() -> MacOptions {
        MacOptions {
            test_notifications: false,
            self_test: false,
            tick_s: 1.0,
            tolerance_s: 0.5,
        }
    }
}

/// The real OS.
struct MacOs {
    ax: ax::Ax,
    self_test: bool,
}

impl Os for MacOs {
    fn ax_trusted(&mut self) -> bool {
        self.self_test || sys::ax_trusted()
    }
    fn read_window(&mut self, app: &AppInfo) -> WindowRead {
        self.ax.read(app)
    }
    fn watch(&mut self, app: Option<&AppInfo>) {
        self.ax.watch(app)
    }
    fn seconds_since_input(&mut self) -> f64 {
        sys::seconds_since_input()
    }
    fn display_sleep_prevented(&mut self) -> bool {
        sys::display_sleep_prevented()
    }
    fn screen_locked(&mut self) -> Option<bool> {
        sys::screen_locked()
    }
    fn frontmost(&mut self) -> Option<AppInfo> {
        sys::frontmost()
    }
}

type Token = (
    Retained<NSNotificationCenter>,
    Retained<ProtocolObject<dyn NSObjectProtocol>>,
);

struct MainState {
    core: WatcherCore,
    os: MacOs,
    tokens: Vec<Token>,
    timer: CFRetained<CFRunLoopTimer>,
    status: Arc<Mutex<WatcherStatus>>,
}

thread_local! {
    static STATE: RefCell<Option<MainState>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<MacEvent>> = const { RefCell::new(VecDeque::new()) };
}

/// Queues an event and handles everything queued. Main thread only; a no-op when no watcher is
/// running. Tests use it to inject sleep, wake and lock through the same handlers.
pub fn post(event: MacEvent) {
    QUEUE.with(|q| q.borrow_mut().push_back(event));
    drain();
}

fn drain() {
    STATE.with(|cell| {
        // Already draining further up the stack: that loop will pick the event up.
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return;
        };
        let Some(st) = guard.as_mut() else {
            QUEUE.with(|q| q.borrow_mut().clear());
            return;
        };
        while let Some(ev) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            let now = sys::now();
            if ax::WINDOW_DIRTY.swap(false, Ordering::Relaxed) {
                st.core.window_changed();
            }
            match ev {
                MacEvent::Activated(app) => {
                    st.os.ax.clear_backoff(app.pid);
                    st.core.activated(&mut st.os, now, app)
                }
                MacEvent::ScreenLocked => st.core.lock(&mut st.os, now),
                MacEvent::ScreenUnlocked => st.core.unlock(&mut st.os, now),
                MacEvent::SessionActive(active) => st.core.session_active(&mut st.os, now, active),
                MacEvent::WillSleep => st.core.sleep(now),
                MacEvent::DidWake => st.core.wake(&mut st.os, now),
                MacEvent::Tick => st.core.tick(&mut st.os, now),
            }
        }
        let status = st.core.status();
        let handle = st.status.clone();
        drop(guard);
        if let Ok(mut s) = handle.lock() {
            *s = status;
        };
    });
}

fn observe(
    center: &NSNotificationCenter,
    name: &NSNotificationName,
    handler: impl Fn(&NSNotification) + 'static,
) -> Token {
    let block = RcBlock::new(move |n: NonNull<NSNotification>| handler(unsafe { n.as_ref() }));
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
    };
    (center.retain(), token)
}

fn activated_app(n: &NSNotification) -> Option<AppInfo> {
    let info = n.userInfo()?;
    let app = unsafe { info.objectForKey(NSWorkspaceApplicationKey) }?;
    let app: &AnyObject = &app;
    app.downcast_ref::<NSRunningApplication>()
        .map(sys::app_info)
}

/// The macOS watcher. [`Watcher::start`] must be called on the main thread, which must then run
/// its run loop (`CFRunLoopRun`).
pub struct MacWatcher {
    cfg: Option<Config>,
    options: MacOptions,
    status: Arc<Mutex<WatcherStatus>>,
}

impl MacWatcher {
    pub fn new(cfg: Config, options: MacOptions) -> MacWatcher {
        MacWatcher {
            cfg: Some(cfg),
            options,
            status: Arc::new(Mutex::new(WatcherStatus::default())),
        }
    }

    /// The watcher's own status, updated after every event. Readable from any thread.
    pub fn status_handle(&self) -> Arc<Mutex<WatcherStatus>> {
        self.status.clone()
    }
}

impl Watcher for MacWatcher {
    fn name(&self) -> &str {
        "mac"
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
        if self.options.self_test || sys::ax_trusted() {
            Permission::Granted
        } else {
            Permission::Denied
        }
    }

    fn start(&mut self, sink: Arc<dyn Sink>) -> Result<(), WatcherError> {
        if MainThreadMarker::new().is_none() {
            return Err(WatcherError::Failed(
                "the macOS watcher must start on the main thread".into(),
            ));
        }
        let mut cfg = self
            .cfg
            .take()
            .ok_or_else(|| WatcherError::Failed("already started".into()))?;
        if self.options.test_notifications {
            cfg.lock_poll_ticks = 0;
        }
        let now = sys::now();
        let mut os = MacOs {
            ax: ax::Ax::new(self.options.self_test),
            self_test: self.options.self_test,
        };
        let mut core = WatcherCore::new(cfg, sink, now);
        core.start(&mut os, now);

        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let mut tokens = vec![
            observe(
                &workspace,
                unsafe { NSWorkspaceDidActivateApplicationNotification },
                |n| {
                    if let Some(app) = activated_app(n) {
                        post(MacEvent::Activated(app));
                    }
                },
            ),
            observe(
                &workspace,
                unsafe { NSWorkspaceWillSleepNotification },
                |_| post(MacEvent::WillSleep),
            ),
            observe(
                &workspace,
                unsafe { NSWorkspaceDidWakeNotification },
                |_| post(MacEvent::DidWake),
            ),
            observe(
                &workspace,
                unsafe { NSWorkspaceSessionDidResignActiveNotification },
                |_| post(MacEvent::SessionActive(false)),
            ),
            observe(
                &workspace,
                unsafe { NSWorkspaceSessionDidBecomeActiveNotification },
                |_| post(MacEvent::SessionActive(true)),
            ),
        ];
        let distributed = NSDistributedNotificationCenter::defaultCenter();
        let mut lock_names = vec![(SCREEN_LOCKED, true), (SCREEN_UNLOCKED, false)];
        if self.options.test_notifications {
            lock_names.push((TEST_SCREEN_LOCKED, true));
            lock_names.push((TEST_SCREEN_UNLOCKED, false));
        }
        for (name, locked) in lock_names {
            tokens.push(observe(
                &distributed,
                &NSString::from_str(name),
                move |_| {
                    post(if locked {
                        MacEvent::ScreenLocked
                    } else {
                        MacEvent::ScreenUnlocked
                    })
                },
            ));
        }

        let tick = RcBlock::new(|_t: *mut CFRunLoopTimer| post(MacEvent::Tick));
        let timer = unsafe {
            CFRunLoopTimer::with_handler(
                None,
                CFAbsoluteTimeGetCurrent() + self.options.tick_s,
                self.options.tick_s,
                0,
                0,
                Some(&tick),
            )
        }
        .ok_or_else(|| WatcherError::Failed("could not create the timer".into()))?;
        // Tolerance lets the OS coalesce this wakeup with others.
        unsafe { timer.set_tolerance(self.options.tolerance_s) };
        let main =
            CFRunLoop::main().ok_or_else(|| WatcherError::Failed("no main run loop".into()))?;
        main.add_timer(Some(&timer), unsafe { kCFRunLoopCommonModes });

        if let Ok(mut s) = self.status.lock() {
            *s = core.status();
        }
        STATE.with(|cell| {
            *cell.borrow_mut() = Some(MainState {
                core,
                os,
                tokens: std::mem::take(&mut tokens),
                timer,
                status: self.status.clone(),
            });
        });
        drain();
        Ok(())
    }

    fn stop(&mut self) -> Result<(), WatcherError> {
        if MainThreadMarker::new().is_none() {
            return Err(WatcherError::Failed(
                "the macOS watcher must stop on the main thread".into(),
            ));
        }
        let state = STATE.with(|cell| cell.borrow_mut().take());
        if let Some(mut st) = state {
            st.timer.invalidate();
            for (center, token) in st.tokens.drain(..) {
                unsafe { center.removeObserver(token.as_ref()) };
            }
            st.os.ax.watch(None);
        }
        Ok(())
    }
}

/// Observer callbacks received since start, for diagnostics.
pub fn ax_notifications() -> u64 {
    ax::NOTIFICATIONS.load(Ordering::Relaxed)
}

/// Stops the main thread's run loop. Callable from any thread (`CFRunLoopStop` is thread-safe);
/// the daemon's signal thread uses it on SIGTERM.
pub fn stop_main_run_loop() {
    if let Some(main) = CFRunLoop::main() {
        main.stop();
        main.wake_up();
    }
}
