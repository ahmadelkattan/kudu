//! System queries: idle time, power assertions, the session's lock state, the frontmost app,
//! the Accessibility grant and the clocks. None of them can show a dialog.

use crate::assertions::{self, Assertion};
use crate::core::{AppInfo, Now};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use solo_capture::Ms;

extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *mut NSDictionary<NSString, AnyObject>;
}

/// Whether this process is trusted for Accessibility. `AXIsProcessTrusted` never prompts
/// (unlike `AXIsProcessTrustedWithOptions` with the prompt option, which is never used).
pub fn ax_trusted() -> bool {
    unsafe { objc2_application_services::AXIsProcessTrusted() }
}

/// Seconds since the last input event of any kind in this login session.
pub fn seconds_since_input() -> f64 {
    // kCGAnyInputEventType is ~0.
    CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::CombinedSessionState,
        CGEventType(u32::MAX),
    )
}

/// Every power assertion, by process.
pub fn assertions() -> Vec<Assertion> {
    let mut out: *const objc2_core_foundation::CFDictionary = std::ptr::null();
    let rc = unsafe { objc2_io_kit::IOPMCopyAssertionsByProcess(&mut out) };
    if rc != 0 || out.is_null() {
        return Vec::new();
    }
    // Toll-free bridged: CFDictionary<CFNumber, CFArray<CFDictionary>>. Copy rule: we own it.
    let dict: Retained<NSDictionary<NSNumber, NSArray<NSDictionary<NSString, AnyObject>>>> =
        unsafe { Retained::from_raw(out as *mut _) }.expect("non-null");
    let (keys, values) = dict.to_vecs();
    let mut v = Vec::new();
    for (pid, list) in keys.iter().zip(values.iter()) {
        for i in 0..list.count() {
            let a = list.objectAtIndex(i);
            let get = |k: &str| -> Option<String> {
                a.objectForKey(&NSString::from_str(k))
                    .and_then(|o| o.downcast::<NSString>().ok())
                    .map(|s| s.to_string())
            };
            let kind = get("AssertType")
                .or_else(|| get("AssertionTrueType"))
                .unwrap_or_default();
            let on_behalf_of = a
                .objectForKey(&NSString::from_str("AssertionOnBehalfOfPID"))
                .and_then(|o| o.downcast::<NSNumber>().ok())
                .map(|n| n.intValue());
            v.push(Assertion {
                pid: pid.intValue(),
                process: get("Process Name").unwrap_or_default(),
                kind,
                on_behalf_of,
            });
        }
    }
    v
}

/// Whether a call or a video keeps the display awake: an app holds a display assertion (not a
/// keep-awake tool, not a script's headless browser, not us).
pub fn display_sleep_prevented() -> bool {
    assertions::user_is_watching(&assertions(), std::process::id() as i32, |pid| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid).is_some()
    })
}

/// The screen's lock state from the session dictionary.
pub fn screen_locked() -> Option<bool> {
    let raw = unsafe { CGSessionCopyCurrentDictionary() };
    let dict = unsafe { Retained::from_raw(raw) }?;
    let locked = dict
        .objectForKey(&NSString::from_str("CGSSessionScreenIsLocked"))
        .and_then(|o| o.downcast::<NSNumber>().ok())
        .is_some_and(|n| n.boolValue());
    Some(locked)
}

pub fn app_info(app: &NSRunningApplication) -> AppInfo {
    let name = app.localizedName().map(|s| s.to_string());
    let app_id = app
        .bundleIdentifier()
        .map(|s| s.to_string())
        .or_else(|| {
            app.executableURL()
                .and_then(|u| u.lastPathComponent())
                .map(|s| s.to_string())
        })
        .or_else(|| name.clone())
        .unwrap_or_else(|| format!("pid-{}", app.processIdentifier()));
    AppInfo {
        name: name.unwrap_or_else(|| app_id.clone()),
        app_id,
        pid: app.processIdentifier(),
    }
}

pub fn frontmost() -> Option<AppInfo> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|a| app_info(&a))
}

/// Wall time, and a monotonic clock that keeps counting through sleep (`CLOCK_MONOTONIC` is
/// `mach_continuous_time` on macOS; Rust's `Instant` stops during sleep).
pub fn now() -> Now {
    let wall_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as Ms)
        .unwrap_or(0);
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    Now {
        wall_ms,
        mono_ms: ts.tv_sec as Ms * 1000 + ts.tv_nsec as Ms / 1_000_000,
    }
}
