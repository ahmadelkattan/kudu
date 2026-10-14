//! Prints what the Windows watcher reads from the system right now, without app names or
//! titles: the session's lock state, whether a display-required request is active, seconds
//! since input, and whether there is a foreground window. `--watch N` repeats every second for
//! N seconds and prints only the foreground app's id when it changes, for checking the hooks.
//!
//!     cargo run -p kudu-capture-windows --example state

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use kudu_capture_windows::win::sys;
    let args: Vec<String> = std::env::args().collect();
    let watch: u64 = args
        .iter()
        .position(|a| a == "--watch")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    println!("session locked: {:?}", sys::session_locked());
    println!("display required: {}", sys::display_required());
    println!("screen saver running: {}", sys::screen_saver_running());
    println!("seconds since input: {:.1}", sys::seconds_since_input());
    println!("foreground window: {}", !sys::foreground().is_invalid());
    for _ in 0..watch {
        std::thread::sleep(std::time::Duration::from_secs(1));
        println!(
            "locked {:?}, display required {}, idle {:.0} s",
            sys::session_locked(),
            sys::display_required(),
            sys::seconds_since_input()
        );
    }
}
