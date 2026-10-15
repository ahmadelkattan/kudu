//! Accessibility: shallow reads of the frontmost app's focused window, and observers for focus
//! and title changes.
//!
//! Gentle by construction. The only attributes ever read are the application's
//! `AXFocusedWindow`, the window's `AXTitle`, `AXDocument`, `AXEdited` and `AXCloseButton`, and
//! the close button's `AXEdited`. Nothing below the window is walked, nothing is ever set (in
//! particular never `AXEnhancedUserInterface` or `AXManualAccessibility`), and every call has a
//! short timeout so a hung app can't stall the watcher.

use crate::core::{AppInfo, WindowRead};
use crate::doc::WindowSnapshot;
use objc2_application_services::{AXError, AXObserver, AXUIElement};
use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFBoolean, CFNumber, CFRetained, CFRunLoop, CFRunLoopSource, CFString,
    CFType,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Set by the observer callback; the watcher reads the window again on its next tick.
pub static WINDOW_DIRTY: AtomicBool = AtomicBool::new(false);
/// Observer callbacks received, for diagnostics.
pub static NOTIFICATIONS: AtomicU64 = AtomicU64::new(0);

/// A hung app gets one timeout, then no reads for this long (except on activation, which
/// clears it).
const BACKOFF: Duration = Duration::from_secs(10);
/// The longest any Accessibility call may wait for an app to answer.
const MESSAGING_TIMEOUT_S: f32 = 0.5;

fn attr(name: &'static str) -> CFRetained<CFString> {
    CFString::from_static_str(name)
}

/// One attribute, or the error.
fn copy(element: &AXUIElement, name: &'static str) -> Result<CFRetained<CFType>, AXError> {
    let mut value: *const CFType = std::ptr::null();
    let err = unsafe { element.copy_attribute_value(&attr(name), NonNull::from(&mut value)) };
    if err != AXError::Success {
        return Err(err);
    }
    match NonNull::new(value as *mut CFType) {
        // Copy rule: the caller owns the value.
        Some(p) => Ok(unsafe { CFRetained::from_raw(p) }),
        None => Err(AXError::NoValue),
    }
}

fn copy_string(element: &AXUIElement, name: &'static str) -> Option<String> {
    let v = copy(element, name).ok()?;
    v.downcast_ref::<CFString>().map(|s| s.to_string())
}

fn copy_bool(element: &AXUIElement, name: &'static str) -> Option<bool> {
    let v = copy(element, name).ok()?;
    if let Some(b) = v.downcast_ref::<CFBoolean>() {
        return Some(b.as_bool());
    }
    v.downcast_ref::<CFNumber>()
        .and_then(|n| n.as_i64())
        .map(|n| n != 0)
}

fn copy_element(
    element: &AXUIElement,
    name: &'static str,
) -> Result<CFRetained<AXUIElement>, AXError> {
    copy(element, name)?
        .downcast::<AXUIElement>()
        .map_err(|_| AXError::Failure)
}

struct Observed {
    pid: i32,
    observer: CFRetained<AXObserver>,
    source: CFRetained<CFRunLoopSource>,
    app: CFRetained<AXUIElement>,
    /// The window whose title changes are observed.
    window: Option<CFRetained<AXUIElement>>,
}

impl Drop for Observed {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .observer
                .remove_notification(&self.app, &attr("AXFocusedWindowChanged"));
            if let Some(w) = &self.window {
                let _ = self
                    .observer
                    .remove_notification(w, &attr("AXTitleChanged"));
            }
        }
        if let Some(rl) = CFRunLoop::main() {
            rl.remove_source(Some(&self.source), unsafe { kCFRunLoopDefaultMode });
        }
    }
}

unsafe extern "C-unwind" fn on_notification(
    _observer: NonNull<AXObserver>,
    _element: NonNull<AXUIElement>,
    _notification: NonNull<CFString>,
    _refcon: *mut c_void,
) {
    NOTIFICATIONS.fetch_add(1, Ordering::Relaxed);
    WINDOW_DIRTY.store(true, Ordering::Relaxed);
}

/// Reads windows and keeps one app observed. Main thread only.
pub struct Ax {
    observed: Option<Observed>,
    backoff: HashMap<i32, Instant>,
    /// Self-test mode: read only this process's own windows, which needs no grant.
    self_only: bool,
}

impl Ax {
    pub fn new(self_only: bool) -> Ax {
        // The system-wide element's timeout applies to every element this process talks to.
        unsafe {
            let system = AXUIElement::new_system_wide();
            let _ = system.set_messaging_timeout(MESSAGING_TIMEOUT_S);
        }
        Ax {
            observed: None,
            backoff: HashMap::new(),
            self_only,
        }
    }

    fn allowed(&self, pid: i32) -> bool {
        if self.self_only {
            pid == std::process::id() as i32
        } else {
            super::sys::ax_trusted()
        }
    }

    /// Activation of `pid` clears its back-off: the user is looking at it now.
    pub fn clear_backoff(&mut self, pid: i32) {
        self.backoff.remove(&pid);
    }

    pub fn read(&mut self, app: &AppInfo) -> WindowRead {
        if self.self_only && app.pid != std::process::id() as i32 {
            // Self-test mode reads only its own windows; another app reads as windowless.
            return WindowRead::NoWindow;
        }
        if !self.allowed(app.pid) {
            return WindowRead::NotAllowed;
        }
        if self
            .backoff
            .get(&app.pid)
            .is_some_and(|until| Instant::now() < *until)
        {
            return WindowRead::Failed;
        }
        let app_el = unsafe { AXUIElement::new_application(app.pid) };
        let window = match copy_element(&app_el, "AXFocusedWindow") {
            Ok(w) => w,
            Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => {
                return WindowRead::NoWindow
            }
            Err(e) if e == AXError::APIDisabled => return WindowRead::NotAllowed,
            Err(e) => {
                if e == AXError::CannotComplete {
                    self.backoff.insert(app.pid, Instant::now() + BACKOFF);
                }
                return WindowRead::Failed;
            }
        };
        let close_button_edited = copy_element(&window, "AXCloseButton")
            .ok()
            .and_then(|b| copy_bool(&b, "AXEdited"));
        let snap = WindowSnapshot {
            title: copy_string(&window, "AXTitle"),
            document: copy_string(&window, "AXDocument"),
            close_button_edited,
            window_edited: copy_bool(&window, "AXEdited"),
            ..Default::default()
        };
        self.follow_window(app.pid, window);
        WindowRead::Window(snap)
    }

    /// Moves the title observation to the focused window when focus moved.
    fn follow_window(&mut self, pid: i32, window: CFRetained<AXUIElement>) {
        let Some(obs) = self.observed.as_mut().filter(|o| o.pid == pid) else {
            return;
        };
        if obs.window.as_deref() == Some(&*window) {
            return;
        }
        unsafe {
            if let Some(old) = obs.window.take() {
                let _ = obs
                    .observer
                    .remove_notification(&old, &attr("AXTitleChanged"));
            }
            let _ = obs.observer.add_notification(
                &window,
                &attr("AXTitleChanged"),
                std::ptr::null_mut(),
            );
        }
        obs.window = Some(window);
    }

    /// Observes `app` (focus changes on the app, title changes on its focused window), or
    /// nothing.
    pub fn watch(&mut self, app: Option<&AppInfo>) {
        if self.observed.as_ref().map(|o| o.pid) == app.map(|a| a.pid) {
            return;
        }
        self.observed = None;
        let Some(app) = app else { return };
        if !self.allowed(app.pid) {
            return;
        }
        let mut raw: *mut AXObserver = std::ptr::null_mut();
        let err =
            unsafe { AXObserver::create(app.pid, Some(on_notification), NonNull::from(&mut raw)) };
        let Some(ptr) = NonNull::new(raw).filter(|_| err == AXError::Success) else {
            return;
        };
        let observer = unsafe { CFRetained::from_raw(ptr) };
        let app_el = unsafe { AXUIElement::new_application(app.pid) };
        unsafe {
            let _ = observer.add_notification(
                &app_el,
                &attr("AXFocusedWindowChanged"),
                std::ptr::null_mut(),
            );
        }
        let source = unsafe { observer.run_loop_source() };
        if let Some(rl) = CFRunLoop::main() {
            rl.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
        }
        self.observed = Some(Observed {
            pid: app.pid,
            observer,
            source,
            app: app_el,
            window: None,
        });
    }
}
