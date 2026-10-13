//! Prints the macOS watcher's raw signals for a few seconds: a quick look at what it sees,
//! before the core's privacy rules. Development only; `solo probe` shows what is recorded.
//!
//!     cargo run -p solo-capture-macos --example watch -- [SECONDS]

#[cfg(target_os = "macos")]
fn main() {
    use solo_capture::{Signal, Sink, Watcher};
    use solo_capture_macos::core::Config;
    use solo_capture_macos::macos::{strings, MacOptions, MacWatcher};
    use std::sync::Arc;

    struct Print;
    impl Sink for Print {
        fn send(&self, s: Signal) {
            println!("{}", serde_json::to_string(&s).unwrap());
        }
    }
    let secs: f64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10.0);
    let cfg = Config::new("example", Arc::new(|_: &str| false), strings::doc_strings());
    eprintln!("strings: {:?}", cfg.strings);
    let mut w = MacWatcher::new(cfg, MacOptions::new());
    eprintln!("accessibility: {:?}", w.permission());
    w.start(Arc::new(Print)).unwrap();
    let status = w.status_handle();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
        solo_capture_macos::macos::stop_main_run_loop();
    });
    objc2_core_foundation::CFRunLoop::run();
    w.stop().unwrap();
    eprintln!("status: {:?}", status.lock().unwrap());
}

#[cfg(not(target_os = "macos"))]
fn main() {}
