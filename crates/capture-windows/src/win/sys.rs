//! The Win32 calls the watcher makes. None of them injects anything into another process, hooks
//! input, or asks another app for its accessibility tree.

use crate::doc;
use kudu_watcher::core::{AppInfo, Now};
use std::collections::HashMap;
use std::sync::Mutex;
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Power::{CallNtPowerInformation, SystemExecutionState};
use windows::Win32::System::RemoteDesktop::{
    WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW,
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId,
};

/// `ES_DISPLAY_REQUIRED`: some process asks the display to stay on (a call, a video).
const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;
/// The UWP frame that hosts a store app's window.
const FRAME_HOST: &str = "applicationframehost.exe";
const CORE_WINDOW_CLASS: &str = "Windows.UI.Core.CoreWindow";

pub fn now() -> Now {
    Now {
        wall_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
        mono_ms: mono_ms() as i64,
    }
}

/// Milliseconds since boot, counting time asleep and hibernated (so a night asleep is not a
/// clock jump).
pub fn mono_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn wide_to_string(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The window's caption (`GetWindowTextW`: for another process's top-level window, the
/// system's copy of its caption).
pub fn caption(hwnd: HWND) -> Option<String> {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, &mut buf);
        (n > 0).then(|| wide_to_string(&buf[..n as usize]))
    }
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    wide_to_string(&buf[..n.max(0) as usize])
}

pub fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// The full path of a process's executable. Works for elevated processes too
/// (`PROCESS_QUERY_LIMITED_INFORMATION`); `None` for protected ones.
pub fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        let r =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// `FileDescription` from an executable's version resource, cached per path.
fn description(path: &str) -> Option<String> {
    static CACHE: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
    let mut guard = CACHE.lock().ok()?;
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some(d) = cache.get(path) {
        return d.clone();
    }
    let d = read_description(path);
    if cache.len() > 512 {
        cache.clear();
    }
    cache.insert(path.to_string(), d.clone());
    d
}

fn read_description(path: &str) -> Option<String> {
    unsafe {
        let wpath = wide(path);
        let size = GetFileVersionInfoSizeW(PCWSTR(wpath.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wpath.as_ptr()), None, size, data.as_mut_ptr().cast()).ok()?;
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let tq = wide(r"\VarFileInfo\Translation");
        let mut langs: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(tq.as_ptr()),
            &mut ptr,
            &mut len,
        )
        .as_bool()
            && !ptr.is_null()
        {
            let pairs = std::slice::from_raw_parts(ptr as *const u16, (len / 2) as usize);
            for c in pairs.chunks(2) {
                if c.len() == 2 {
                    langs.push((c[0], c[1]));
                }
            }
        }
        langs.push((0x0409, 0x04B0));
        langs.push((0x0409, 0x04E4));
        for (lang, cp) in langs {
            let q = wide(&format!(
                r"\StringFileInfo\{lang:04x}{cp:04x}\FileDescription"
            ));
            if VerQueryValueW(data.as_ptr().cast(), PCWSTR(q.as_ptr()), &mut ptr, &mut len)
                .as_bool()
                && !ptr.is_null()
                && len > 0
            {
                let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
                let s = wide_to_string(s);
                if !s.trim().is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }
}

/// The app that owns a top-level window. A store app's window is hosted by
/// `ApplicationFrameHost.exe`: the app is the owner of its `CoreWindow` child.
pub fn app_of_window(hwnd: HWND) -> Option<AppInfo> {
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = window_pid(hwnd);
    let mut path = process_path(pid)?;
    if doc::app_id_from_exe(&path) == FRAME_HOST {
        if let Some(child_pid) = core_window_pid(hwnd, pid) {
            if let Some(p) = process_path(child_pid) {
                pid = child_pid;
                path = p;
            }
        }
    }
    let app_id = doc::app_id_from_exe(&path);
    Some(AppInfo {
        name: doc::app_name(description(&path).as_deref(), &app_id),
        app_id,
        pid: pid as i32,
    })
}

fn core_window_pid(frame: HWND, frame_pid: u32) -> Option<u32> {
    struct Found {
        frame_pid: u32,
        pid: Option<u32>,
    }
    unsafe extern "system" fn each(child: HWND, lp: LPARAM) -> BOOL {
        let found = &mut *(lp.0 as *mut Found);
        if class_name(child) == CORE_WINDOW_CLASS {
            let pid = window_pid(child);
            if pid != 0 && pid != found.frame_pid {
                found.pid = Some(pid);
                return false.into();
            }
        }
        true.into()
    }
    let mut found = Found {
        frame_pid,
        pid: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(frame),
            Some(each),
            LPARAM(&mut found as *mut Found as isize),
        );
    }
    found.pid
}

pub fn foreground() -> HWND {
    unsafe { GetForegroundWindow() }
}

/// The tick count (ms, 32 bits, wrapping) of the last keyboard or mouse input in this session.
pub fn last_input_tick() -> u32 {
    let mut lii = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe {
        if !GetLastInputInfo(&mut lii).as_bool() {
            return 0;
        }
    }
    lii.dwTime
}

/// The last input as a 64-bit tick count, comparable with [`mono_ms`].
pub fn last_input_ms() -> u64 {
    let now = mono_ms();
    let since = (now as u32).wrapping_sub(last_input_tick()) as u64;
    now.saturating_sub(since)
}

pub fn seconds_since_input() -> f64 {
    let now = mono_ms() as u32;
    now.wrapping_sub(last_input_tick()) as f64 / 1000.0
}

/// Whether any process asks the display to stay on (`SetThreadExecutionState` or a power
/// request with display required): a call or a video. Read without admin rights through
/// `CallNtPowerInformation(SystemExecutionState)`. It can't tell who asks: a keep-awake tool
/// that keeps the display on counts too (docs/WINDOWS_SIGNALS.md).
pub fn display_required() -> bool {
    let mut state: u32 = 0;
    let status = unsafe {
        CallNtPowerInformation(
            SystemExecutionState,
            None,
            0,
            Some(&mut state as *mut u32 as *mut core::ffi::c_void),
            std::mem::size_of::<u32>() as u32,
        )
    };
    status.is_ok() && state & ES_DISPLAY_REQUIRED != 0
}

/// Whether a screen saver has the screen: Windows' own (`SPI_GETSCREENSAVERRUNNING`), or any
/// that switched the input to its own desktop ("Screen-saver"), as a vendor's OLED-care saver
/// does. Nothing of the desktop can be seen then.
pub fn screen_saver_running() -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_ACCESS_FLAGS,
        DESKTOP_CONTROL_FLAGS, UOI_NAME,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETSCREENSAVERRUNNING, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut running = windows::core::BOOL(0);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENSAVERRUNNING,
            0,
            Some(&mut running as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() && running.as_bool() {
        return true;
    }
    unsafe {
        // DESKTOP_READOBJECTS: enough to read the input desktop's name.
        let Ok(desk) = OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(0x0001),
        ) else {
            return false;
        };
        let mut buf = [0u16; 64];
        let mut need = 0u32;
        let named = GetUserObjectInformationW(
            windows::Win32::Foundation::HANDLE(desk.0),
            UOI_NAME,
            Some(buf.as_mut_ptr().cast()),
            (buf.len() * 2) as u32,
            Some(&mut need),
        )
        .is_ok();
        let _ = CloseDesktop(desk);
        named && wide_to_string(&buf).eq_ignore_ascii_case("Screen-saver")
    }
}

/// The session's lock state (`WTSSessionInfoEx`): `Some(true)` when locked.
pub fn session_locked() -> Option<bool> {
    // WTS_SESSIONSTATE_LOCK and _UNLOCK (the values are the other way round only on Windows 7
    // and Server 2008 R2, which this doesn't run on).
    const LOCK: i32 = 0;
    const UNLOCK: i32 = 1;
    unsafe {
        let mut buf = PWSTR::null();
        let mut bytes = 0u32;
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buf,
            &mut bytes,
        )
        .ok()?;
        let info = &*(buf.0 as *const WTSINFOEXW);
        let flags = if info.Level == 1 {
            Some(info.Data.WTSInfoExLevel1.SessionFlags)
        } else {
            None
        };
        WTSFreeMemory(buf.0.cast());
        match flags? {
            LOCK => Some(true),
            UNLOCK => Some(false),
            _ => None,
        }
    }
}

/// The current window's class, caption and app, for diagnostics only (`watch` example).
pub fn describe_foreground() -> Option<(AppInfo, String)> {
    let h = foreground();
    Some((app_of_window(h)?, class_name(h)))
}

#[allow(dead_code)]
const _PATH: u32 = MAX_PATH;
