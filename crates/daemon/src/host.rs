//! The host name events are filed under: the Mac's local host name (the Bonjour name, which
//! doesn't follow the network the way `gethostname` can), else `gethostname`.

#[cfg(target_os = "macos")]
fn local_host_name() -> Option<String> {
    use objc2_core_foundation::CFString;
    #[link(name = "SystemConfiguration", kind = "framework")]
    extern "C" {
        fn SCDynamicStoreCopyLocalHostName(store: *const std::ffi::c_void) -> *mut CFString;
    }
    let raw = unsafe { SCDynamicStoreCopyLocalHostName(std::ptr::null()) };
    let s = std::ptr::NonNull::new(raw)?;
    let s = unsafe { objc2_core_foundation::CFRetained::from_raw(s) };
    Some(s.to_string()).filter(|s| !s.is_empty())
}

#[cfg(not(target_os = "macos"))]
fn local_host_name() -> Option<String> {
    None
}

fn gethostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..end]).to_string();
            return Some(name.trim_end_matches(".local").to_string()).filter(|s| !s.is_empty());
        }
    }
    std::env::var("COMPUTERNAME").ok()
}

pub fn host_name() -> String {
    local_host_name()
        .or_else(gethostname)
        .unwrap_or_else(|| "localhost".into())
}
