//! Windows specifics of the daemon: the user's SID, the named pipe's name and ACL, who is on
//! the other end of a pipe, the login item (`HKCU\…\Run`) and starting a process without a
//! console window.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::OnceLock;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, ERROR_FILE_NOT_FOUND, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Where per-user login items live.
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

fn from_wide_ptr(p: PWSTR) -> String {
    unsafe { p.to_string().unwrap_or_default() }
}

/// The SID of a process's user, as a string (`S-1-5-21-…`).
fn token_user_sid(process: HANDLE) -> io::Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).map_err(io::Error::other)?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let r = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            len,
            &mut len,
        );
        let _ = CloseHandle(token);
        r.map_err(io::Error::other)?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s).map_err(io::Error::other)?;
        let out = from_wide_ptr(s);
        let _ = LocalFree(Some(HLOCAL(s.0.cast())));
        Ok(out)
    }
}

/// This process's user SID, read once.
pub fn user_sid() -> io::Result<String> {
    static SID: OnceLock<Result<String, String>> = OnceLock::new();
    SID.get_or_init(|| token_user_sid(unsafe { GetCurrentProcess() }).map_err(|e| e.to_string()))
        .clone()
        .map_err(io::Error::other)
}

/// The user SID of another process, if this process may ask (fails closed otherwise).
pub fn process_sid(pid: u32) -> io::Result<String> {
    unsafe {
        let h =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(io::Error::other)?;
        let r = token_user_sid(h);
        let _ = CloseHandle(h);
        r
    }
}

/// The rule: only the daemon's own user, compared by SID. SYSTEM and administrators get no
/// exception: they can read the files anyway, but they have no business driving a user's
/// recorder.
pub fn peer_allowed(peer_sid: &str, own_sid: &str) -> bool {
    !own_sid.is_empty() && peer_sid.eq_ignore_ascii_case(own_sid)
}

/// The SID of the process on the client end of a pipe the server holds.
pub fn pipe_client_sid(pipe: &impl AsRawHandle) -> io::Result<String> {
    let mut pid = 0u32;
    unsafe {
        GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut pid)
            .map_err(io::Error::other)?;
    }
    process_sid(pid)
}

/// The SID of the process serving a pipe the client opened (a pipe squatted by another user
/// is refused).
pub fn pipe_server_sid(pipe: &impl AsRawHandle) -> io::Result<String> {
    let mut pid = 0u32;
    unsafe {
        GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid)
            .map_err(io::Error::other)?;
    }
    process_sid(pid)
}

/// The pipe's ACL in SDDL: full access for this user and for SYSTEM (which Windows' own
/// services need), nobody else; inheritance blocked (`P`).
pub fn pipe_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;{user_sid})(A;;GA;;;SY)")
}

/// Security attributes holding [`pipe_sddl`]. The descriptor is freed when this is dropped.
pub struct PipeSecurity {
    pub attrs: SECURITY_ATTRIBUTES,
    sd: PSECURITY_DESCRIPTOR,
}

impl PipeSecurity {
    pub fn new() -> io::Result<PipeSecurity> {
        let sddl = wide(pipe_sddl(&user_sid()?));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .map_err(io::Error::other)?;
        }
        Ok(PipeSecurity {
            attrs: SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            },
            sd,
        })
    }
}

// The descriptor is a LocalAlloc'd block this value owns alone; only the accept thread uses it.
unsafe impl Send for PipeSecurity {}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.sd.0)));
        }
    }
}

/// The owner and DACL of a kernel object (a pipe), in SDDL, for tests and `status`.
pub fn object_sddl(handle: &impl AsRawHandle) -> io::Result<String> {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let info = DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION;
        let r = GetSecurityInfo(
            HANDLE(handle.as_raw_handle()),
            SE_KERNEL_OBJECT,
            info,
            None,
            None,
            None,
            None,
            Some(&mut sd),
        );
        if r.is_err() {
            return Err(io::Error::from_raw_os_error(r.0 as i32));
        }
        let mut s = PWSTR::null();
        let conv = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            info,
            &mut s,
            None,
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        conv.map_err(io::Error::other)?;
        let out = from_wide_ptr(s);
        let _ = LocalFree(Some(HLOCAL(s.0.cast())));
        Ok(out)
    }
}

/// FNV-1a, 64 bits: a short, stable tag for a store's path.
fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The pipe for the store at `db`, for the user `sid`. The default store's pipe is
/// `ACTIVE.windows_pipe(<sid>)`; any other store (`--db`, tests) adds a tag of its path, so each
/// store has its own daemon and pipe, as each has its own socket on macOS.
pub fn pipe_name_for(db: &Path, default_db: Option<&Path>, sid: &str) -> String {
    let norm = |p: &Path| {
        std::path::absolute(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_lowercase()
    };
    let me = norm(db);
    if default_db.is_some_and(|d| norm(d) == me) {
        kudu_brand::ACTIVE.windows_pipe(sid)
    } else {
        kudu_brand::ACTIVE.windows_pipe(&format!("{sid}.{:016x}", fnv1a(&me)))
    }
}

// ---------------------------------------------------------------------------------------
// The login item: a value under HKCU's Run key.

fn open_run_key(write: bool) -> io::Result<HKEY> {
    let path = wide(RUN_KEY);
    let mut key = HKEY::default();
    unsafe {
        if write {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_QUERY_VALUE,
                None,
                &mut key,
                None,
            )
            .ok()
            .map_err(io::Error::other)?;
        } else {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                KEY_QUERY_VALUE,
                &mut key,
            )
            .ok()
            .map_err(io::Error::other)?;
        }
    }
    Ok(key)
}

/// The command line of a login item, if there is one.
pub fn run_value(name: &str) -> io::Result<Option<String>> {
    let key = open_run_key(false)?;
    let wname = wide(name);
    let mut len = 0u32;
    let r = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wname.as_ptr()),
            None,
            None,
            None,
            Some(&mut len),
        )
    };
    let out = if r.is_err() || len == 0 {
        None
    } else {
        let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
        let mut bytes = (buf.len() * 2) as u32;
        let r = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(wname.as_ptr()),
                None,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        r.is_ok().then(|| {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        })
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    Ok(out)
}

pub fn set_run_value(name: &str, command: &str) -> io::Result<()> {
    let key = open_run_key(true)?;
    let wname = wide(name);
    let data = wide(command);
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), data.len() * 2) };
    let r = unsafe { RegSetValueExW(key, PCWSTR(wname.as_ptr()), None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    r.ok().map_err(io::Error::other)
}

/// Removes a login item. `Ok(false)` if there was none.
pub fn delete_run_value(name: &str) -> io::Result<bool> {
    if run_value(name)?.is_none() {
        return Ok(false);
    }
    let key = open_run_key(true)?;
    let wname = wide(name);
    let r = unsafe { RegDeleteValueW(key, PCWSTR(wname.as_ptr())) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    r.ok().map_err(io::Error::other)?;
    Ok(true)
}

/// One argument quoted for a Windows command line (the rules `CommandLineToArgvW` and the
/// Rust runtime parse).
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in a.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// A command line from a program and its arguments.
pub fn command_line(program: &Path, args: &[String]) -> String {
    let mut s = quote_arg(&program.to_string_lossy());
    for a in args {
        s.push(' ');
        s.push_str(&quote_arg(a));
    }
    s
}

/// Process creation flags.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const DETACHED_PROCESS: u32 = 0x0000_0008;
pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
pub const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Starts `exe` with `args` with no console, no window and no standard handles, outside the
/// caller's job if the job allows it (a terminal's job may kill its children when the terminal
/// closes). Returns its pid.
///
/// It inherits no handle at all. `std::process::Command` always lets a child inherit every
/// inheritable handle of its parent, and a long-lived supervisor holding one open breaks
/// whoever waits for it to close: a script reading `install`'s output through a pipe (that pipe
/// is inheritable in this process even when it isn't this process's own stdout) waited forever.
pub fn spawn_detached(exe: &Path, args: &[String]) -> io::Result<u32> {
    use windows::Win32::System::Threading::{
        CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
    };
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let line = command_line(exe, args);
    let start = |flags: u32| -> io::Result<PROCESS_INFORMATION> {
        // CreateProcessW may write into the command line: a fresh copy for each attempt.
        let mut cmd: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        unsafe {
            CreateProcessW(
                PCWSTR(app.as_ptr()),
                Some(PWSTR(cmd.as_mut_ptr())),
                None,
                None,
                false,
                PROCESS_CREATION_FLAGS(flags),
                None,
                PCWSTR::null(),
                &si,
                &mut pi,
            )
        }
        .map_err(|_| io::Error::last_os_error())?;
        Ok(pi)
    };
    let pi = match start(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB) {
        Ok(pi) => pi,
        // The job doesn't allow breaking away: start inside it.
        Err(e) if e.raw_os_error() == Some(5) => {
            start(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)?
        }
        Err(e) => return Err(e),
    };
    unsafe {
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    Ok(pi.dwProcessId)
}

/// Whether this process has a console window of its own (started from Explorer or the Run key
/// rather than from a terminal or detached).
pub fn has_console_window() -> bool {
    use windows::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    unsafe {
        if GetConsoleWindow().is_invalid() {
            return false;
        }
        let mut pids = [0u32; 4];
        // Alone on the console: it was made for this process.
        GetConsoleProcessList(&mut pids) == 1
    }
}

// ---------------------------------------------------------------------------------------
// The browser extension's native-messaging host (I4): one subkey per browser under HKCU,
// its default value the manifest file's path (crates/daemon/src/browsers.rs).

fn create_key(subkey: &str) -> io::Result<HKEY> {
    let path = wide(subkey);
    let mut key = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()
        .map_err(io::Error::other)?;
    }
    Ok(key)
}

/// Sets `subkey`'s default (unnamed) value to `value`, creating the key if needed.
pub fn set_key_default(subkey: &str, value: &str) -> io::Result<()> {
    let key = create_key(subkey)?;
    let data = wide(value);
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), data.len() * 2) };
    let r = unsafe { RegSetValueExW(key, PCWSTR::null(), None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    r.ok().map_err(io::Error::other)
}

/// Deletes `subkey` under HKCU. `Ok(false)` if it didn't exist.
pub fn delete_key(subkey: &str) -> io::Result<bool> {
    let path = wide(subkey);
    let r = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    r.ok().map_err(io::Error::other)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_user_may_connect() {
        let me = "S-1-5-21-1-2-3-1001";
        assert!(peer_allowed(me, me));
        assert!(
            peer_allowed("s-1-5-21-1-2-3-1001", me),
            "SIDs compare without case"
        );
        assert!(
            !peer_allowed("S-1-5-21-1-2-3-1002", me),
            "another user is refused"
        );
        assert!(!peer_allowed("S-1-5-18", me), "SYSTEM is refused too");
        assert!(
            !peer_allowed("S-1-5-32-544", me),
            "administrators are refused"
        );
        assert!(!peer_allowed("", ""), "no SID, no access");
    }

    #[test]
    fn the_pipe_acl_names_only_the_user_and_system() {
        let sddl = pipe_sddl("S-1-5-21-1-2-3-1001");
        assert!(sddl.starts_with("D:P"), "inheritance blocked: {sddl}");
        assert!(sddl.contains("(A;;GA;;;S-1-5-21-1-2-3-1001)"));
        assert!(sddl.contains("(A;;GA;;;SY)"));
        for broad in ["WD", "AU", "BU", "AN", "IU", "NU", "BA"] {
            assert!(!sddl.contains(&format!(";;;{broad})")), "{broad} in {sddl}");
        }
    }

    #[test]
    fn each_store_has_its_own_pipe() {
        let sid = "S-1-5-21-9";
        let default = Path::new(r"C:\Users\a\AppData\Roaming\x\db");
        let a = pipe_name_for(default, Some(default), sid);
        assert_eq!(a, kudu_brand::ACTIVE.windows_pipe(sid));
        let b = pipe_name_for(Path::new(r"C:\t\one\db"), Some(default), sid);
        let c = pipe_name_for(Path::new(r"C:\t\two\db"), Some(default), sid);
        assert!(b.starts_with(&kudu_brand::ACTIVE.windows_pipe(sid)) && b != a);
        assert_ne!(b, c);
        assert_eq!(
            b,
            pipe_name_for(Path::new(r"C:\T\ONE\DB"), Some(default), sid),
            "paths ignore case"
        );
        assert!(b.starts_with(r"\\.\pipe\"));
    }

    #[test]
    fn arguments_are_quoted_for_the_command_line() {
        assert_eq!(quote_arg("daemon"), "daemon");
        assert_eq!(
            quote_arg(r"C:\Program Files\x\a.exe"),
            r#""C:\Program Files\x\a.exe""#
        );
        assert_eq!(quote_arg(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(quote_arg(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_arg(""), r#""""#);
    }

    #[test]
    fn this_process_has_a_user_sid() {
        let sid = user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert_eq!(process_sid(std::process::id()).unwrap(), sid);
    }
}
