//! Prints the power assertions the idle rule looks at, and its verdict. Development only.

#[cfg(target_os = "macos")]
fn main() {
    use kudu_capture_macos::macos::sys;
    for a in sys::assertions() {
        println!("{:>6} {:<28} {}", a.pid, a.process, a.kind);
    }
    println!("seconds since input: {:.1}", sys::seconds_since_input());
    println!(
        "display sleep prevented (user watching): {}",
        sys::display_sleep_prevented()
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {}
