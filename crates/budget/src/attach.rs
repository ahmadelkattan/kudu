//! Attach mode: sample an already-running process from outside (`--pid`), for measuring the
//! daemon's resource budget in place of spawning our own load generator.
//!
//! On macOS, sampling uses `proc_pid_rusage` (`RUSAGE_INFO_V4`) directly, which gives CPU time,
//! RSS, physical footprint, wakeups and disk IO for the target process without the sampler
//! itself showing up in those numbers. Wakeups: `ri_interrupt_wkups` counts every time the
//! process was woken by an interrupt (its timers); `ri_pkg_idle_wkups` counts the subset that
//! woke the whole package from idle, the costliest kind. The headline is the first (the
//! superset, so the stricter number); the second is reported beside it, never added to it.
//!
//! On Windows, everything is read as a normal user from a process of the same user: CPU time
//! (`GetProcessTimes`), working set and private bytes (`GetProcessMemoryInfo`), write I/O
//! (`GetProcessIoCounters`, which counts files and pipes alike) and the context switches summed
//! over the process's threads (`NtQuerySystemInformation(SystemProcessInformation)`), the wakeup
//! proxy there since interrupt wakeups need admin rights. The working set goes in the RSS
//! fields; macOS footprint and wakeups are `null`. On other platforms we fall back to `sysinfo`
//! (CPU time and RSS only); everything else is `null`.
//!
//!     kudu-budget --pid PID [--duration SECS (120)] [--interval SECS (1)] [--socket PATH]
//!                 [--json FILE] [--label TEXT]

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use sysinfo::System;

/// Internal daemon targets.
const TARGET_CPU_PERCENT: f64 = 0.5;
const TARGET_RSS_MB: f64 = 30.0;
const TARGET_WAKEUPS_PER_S: f64 = 2.0;
/// The public promise made to users, looser than the internal targets above.
const PROMISE_CPU_PERCENT: f64 = 1.0;
const PROMISE_MEMORY_MB: f64 = 100.0;

/// Parses `--pid` attach-mode flags out of `args` (the same simple style as `main()`), samples
/// the target process, prints the report, optionally writes `--json`, and returns the process
/// exit code (1 if the internal targets were missed, 0 otherwise).
pub fn run(args: &[String]) -> i32 {
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let pid: u32 = flag("--pid")
        .expect("--pid")
        .parse()
        .expect("--pid takes a process id");
    let duration: u64 = flag("--duration")
        .map(|d| d.parse().expect("--duration takes seconds"))
        .unwrap_or(120);
    let interval: f64 = flag("--interval")
        .map(|s| s.parse().expect("--interval takes seconds"))
        .unwrap_or(1.0);
    let socket = flag("--socket").map(PathBuf::from);
    let label = flag("--label");
    let json_path = flag("--json");

    let mut sqlite_note: Option<String> = None;
    let sqlite_before = match &socket {
        Some(p) => match sqlite_pages(p) {
            Ok(v) => Some(v),
            Err(e) => {
                sqlite_note = Some(format!(
                    "note: could not reach the daemon socket at {}: {} \u{2014} SQLite page counts omitted",
                    p.display(),
                    e
                ));
                None
            }
        },
        None => None,
    };

    let (samples, ended_early) = sample_process(pid, duration, interval);
    assert!(
        !samples.is_empty(),
        "could not sample pid {pid} (process not found?)"
    );

    let sqlite_after = if sqlite_before.is_some() {
        socket.as_deref().and_then(|p| sqlite_pages(p).ok())
    } else {
        None
    };
    if let Some(note) = &sqlite_note {
        println!("{note}");
    }
    let sqlite_delta = match (sqlite_before, sqlite_after) {
        (Some(a), Some(b)) => Some(b.saturating_sub(a)),
        _ => None,
    };

    let m = machine_info();
    let report = build_report(
        &samples,
        ended_early,
        pid,
        interval,
        label,
        sqlite_delta,
        m.os,
        m.arch,
        m.cpu,
        m.logical_cpus,
    );
    print_report(&report);
    if let Some(path) = json_path {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap())
            .expect("write --json");
    }
    if report.pass_internal {
        0
    } else {
        1
    }
}

// ---------------------------------------------------------------------------------------
// Machine metadata (same sysinfo calls as the spawn-a-child mode).

struct Machine {
    os: String,
    arch: String,
    cpu: String,
    logical_cpus: usize,
}

fn machine_info() -> Machine {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut cpu_sys = System::new();
    cpu_sys.refresh_cpu_all();
    Machine {
        os: format!(
            "{} {}",
            System::name().unwrap_or_default(),
            System::os_version().unwrap_or_default()
        ),
        arch: std::env::consts::ARCH.into(),
        cpu: cpu_sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .unwrap_or_default(),
        logical_cpus: logical,
    }
}

// ---------------------------------------------------------------------------------------
// SQLite page writes, read from the daemon's status socket.

#[cfg(unix)]
fn sqlite_pages(socket: &Path) -> Result<u64, String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(b"{\"cmd\":\"status\"}\n")
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let reply: serde_json::Value = serde_json::from_str(line.trim()).map_err(|e| e.to_string())?;
    reply
        .get("data")
        .and_then(|d| d.get("pages_written"))
        .and_then(|p| p.as_u64())
        .ok_or_else(|| "no \"data.pages_written\" in the reply".to_string())
}

/// On Windows the daemon serves a named pipe and `socket` is the pipe name
/// (`\\.\pipe\...`). A pipe opens like a file; there are no timeouts, so a daemon that never
/// answers would block here.
#[cfg(windows)]
fn sqlite_pages(socket: &Path) -> Result<u64, String> {
    use std::io::{BufRead, BufReader, Write};
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(socket)
        .map_err(|e| e.to_string())?;
    let reader = pipe.try_clone().map_err(|e| e.to_string())?;
    pipe.write_all(b"{\"cmd\":\"status\"}\n")
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(reader)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let reply: serde_json::Value = serde_json::from_str(line.trim()).map_err(|e| e.to_string())?;
    reply
        .get("data")
        .and_then(|d| d.get("pages_written"))
        .and_then(|p| p.as_u64())
        .ok_or_else(|| "no \"data.pages_written\" in the reply".to_string())
}

#[cfg(not(any(unix, windows)))]
fn sqlite_pages(_socket: &Path) -> Result<u64, String> {
    Err("the SQLite status socket is only supported on Unix and Windows".to_string())
}

// ---------------------------------------------------------------------------------------
// Sampling.

/// One sample of the target process, taken `elapsed` after the first sample.
struct RawSample {
    elapsed: Duration,
    cpu_ns: u64,
    rss_bytes: u64,
    footprint_bytes: Option<u64>,
    interrupt_wkups: Option<u64>,
    pkg_idle_wkups: Option<u64>,
    diskio_bytes: Option<u64>,
    /// Windows only: private bytes (commit charge), beside the working set in `rss_bytes`.
    private_bytes: Option<u64>,
    /// Windows only: cumulative context switches of all the process's threads (a running total
    /// that does not drop when a thread exits).
    context_switches: Option<u64>,
}

#[cfg(target_os = "macos")]
fn read_rusage(pid: u32) -> Option<libc::rusage_info_v4> {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let ret = unsafe {
        libc::proc_pid_rusage(
            pid as libc::c_int,
            libc::RUSAGE_INFO_V4,
            &mut info as *mut _ as *mut libc::rusage_info_t,
        )
    };
    if ret == 0 {
        Some(info)
    } else {
        None
    }
}

/// `libc::mach_timebase_info` is deprecated in favor of the `mach2` crate, but it is the API
/// this module was asked to use; the deprecation warning is suppressed here, at the one call
/// site.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn mach_timebase() -> (u128, u128) {
    let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
    unsafe { libc::mach_timebase_info(&mut info) };
    (info.numer as u128, info.denom as u128)
}

/// Samples `pid` roughly every `interval` seconds for `duration` seconds (there is no warm-up:
/// the first sample is taken immediately). Returns the samples and whether sampling stopped
/// early because the process went away.
#[cfg(target_os = "macos")]
fn sample_process(pid: u32, duration: u64, interval: f64) -> (Vec<RawSample>, bool) {
    let (numer, denom) = mach_timebase();
    let start = Instant::now();
    let mut samples = Vec::new();
    let mut ended_early = false;
    let mut n: u64 = 0;
    loop {
        let due = start + Duration::from_secs_f64(interval * n as f64);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let Some(info) = read_rusage(pid) else {
            ended_early = true;
            break;
        };
        let cpu_ticks = info.ri_user_time + info.ri_system_time;
        let cpu_ns = (cpu_ticks as u128 * numer / denom) as u64;
        samples.push(RawSample {
            elapsed: Instant::now().duration_since(start),
            cpu_ns,
            rss_bytes: info.ri_resident_size,
            footprint_bytes: Some(info.ri_phys_footprint),
            interrupt_wkups: Some(info.ri_interrupt_wkups),
            pkg_idle_wkups: Some(info.ri_pkg_idle_wkups),
            diskio_bytes: Some(info.ri_diskio_byteswritten),
            private_bytes: None,
            context_switches: None,
        });
        n += 1;
        if Instant::now().duration_since(start).as_secs_f64() >= duration as f64 {
            break;
        }
    }
    (samples, ended_early)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn sample_process(pid: u32, duration: u64, interval: f64) -> (Vec<RawSample>, bool) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate};
    let target = Pid::from_u32(pid);
    let mut sys = System::new();
    let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
    let start = Instant::now();
    let mut samples = Vec::new();
    let mut ended_early = false;
    let mut n: u64 = 0;
    loop {
        let due = start + Duration::from_secs_f64(interval * n as f64);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[target]), true, kind);
        let Some(p) = sys.process(target) else {
            ended_early = true;
            break;
        };
        samples.push(RawSample {
            elapsed: Instant::now().duration_since(start),
            // sysinfo reports accumulated CPU time in milliseconds.
            cpu_ns: p.accumulated_cpu_time() * 1_000_000,
            rss_bytes: p.memory(),
            footprint_bytes: None,
            interrupt_wkups: None,
            pkg_idle_wkups: None,
            diskio_bytes: None,
            private_bytes: None,
            context_switches: None,
        });
        n += 1;
        if Instant::now().duration_since(start).as_secs_f64() >= duration as f64 {
            break;
        }
    }
    (samples, ended_early)
}

/// The Win32 calls behind Windows attach mode. All of them work as a normal user on a process of
/// the same user (`PROCESS_QUERY_LIMITED_INFORMATION` is enough).
#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use windows::Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SystemProcessInformation,
    };
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, STATUS_INFO_LENGTH_MISMATCH};
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessIoCounters, GetProcessTimes, OpenProcess, IO_COUNTERS,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::System::WindowsProgramming::{
        SYSTEM_PROCESS_INFORMATION, SYSTEM_THREAD_INFORMATION,
    };

    /// `GetExitCodeProcess` reports this while the process is still running.
    const STILL_ACTIVE: u32 = 259;

    /// What one look at a live process yields, apart from context switches.
    pub struct Counters {
        pub cpu_ns: u64,
        pub working_set: u64,
        pub private_bytes: u64,
        pub write_bytes: u64,
    }

    /// An open handle on the target, closed on drop.
    pub struct Process {
        handle: HANDLE,
    }

    impl Process {
        pub fn open(pid: u32) -> Option<Process> {
            let handle =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
            Some(Process { handle })
        }

        /// `None` once the process has exited (or any of the calls fails).
        pub fn counters(&self) -> Option<Counters> {
            unsafe {
                let mut code = 0u32;
                GetExitCodeProcess(self.handle, &mut code).ok()?;
                if code != STILL_ACTIVE {
                    return None;
                }

                let mut ignored = FILETIME::default();
                let mut kernel = FILETIME::default();
                let mut user = FILETIME::default();
                GetProcessTimes(
                    self.handle,
                    &mut ignored,
                    &mut ignored,
                    &mut kernel,
                    &mut user,
                )
                .ok()?;
                // FILETIME counts 100 ns units.
                let ticks =
                    |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);

                let mut mem = PROCESS_MEMORY_COUNTERS_EX {
                    cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                    ..Default::default()
                };
                GetProcessMemoryInfo(
                    self.handle,
                    (&mut mem as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
                    mem.cb,
                )
                .ok()?;

                let mut io = IO_COUNTERS::default();
                GetProcessIoCounters(self.handle, &mut io).ok()?;

                Some(Counters {
                    cpu_ns: (ticks(kernel) + ticks(user)) * 100,
                    working_set: mem.WorkingSetSize as u64,
                    private_bytes: mem.PrivateUsage as u64,
                    write_bytes: io.WriteTransferCount,
                })
            }
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.handle) };
        }
    }

    /// Sums the `ContextSwitches` of every thread of one process, from the system process list.
    /// A thread that exits takes its counter with it, so the running total adds each thread's
    /// increase since the last look rather than re-summing: it never goes down.
    pub struct ContextSwitches {
        /// `u64` so the buffer is 8-aligned, as the structs in it are.
        buf: Vec<u64>,
        last: HashMap<u32, u32>,
        total: u64,
    }

    impl ContextSwitches {
        pub fn new() -> ContextSwitches {
            ContextSwitches {
                buf: vec![0; (1 << 20) / 8],
                last: HashMap::new(),
                total: 0,
            }
        }

        /// The running total after looking at `pid` now; `None` if the process list can't be
        /// read or the process is not in it.
        pub fn sample(&mut self, pid: u32) -> Option<u64> {
            let threads = self.threads(pid)?;
            let mut seen = HashMap::with_capacity(threads.len());
            for (tid, count) in threads {
                self.total += match self.last.get(&tid) {
                    Some(&before) => u64::from(count.saturating_sub(before)),
                    // The first look at the process counts everything (an arbitrary baseline,
                    // only differences are used); a thread born since then counts in full.
                    None => u64::from(count),
                };
                seen.insert(tid, count);
            }
            self.last = seen;
            Some(self.total)
        }

        /// `(thread id, context switches)` for each thread of `pid`.
        fn threads(&mut self, pid: u32) -> Option<Vec<(u32, u32)>> {
            let mut returned = 0u32;
            let mut attempts = 0;
            loop {
                let status = unsafe {
                    NtQuerySystemInformation(
                        SystemProcessInformation,
                        self.buf.as_mut_ptr().cast(),
                        (self.buf.len() * 8) as u32,
                        &mut returned,
                    )
                };
                if status == STATUS_INFO_LENGTH_MISMATCH {
                    attempts += 1;
                    if attempts > 8 {
                        return None;
                    }
                    // The list can grow between calls: ask for some slack.
                    let want = (returned as usize + (64 << 10)).div_ceil(8);
                    self.buf.resize(want.max(self.buf.len() * 2), 0);
                    continue;
                }
                if status.is_err() {
                    return None;
                }
                break;
            }

            let base = self.buf.as_ptr().cast::<u8>();
            let len = self.buf.len() * 8;
            let proc_size = size_of::<SYSTEM_PROCESS_INFORMATION>();
            let thread_size = size_of::<SYSTEM_THREAD_INFORMATION>();
            let mut offset = 0usize;
            loop {
                if offset + proc_size > len {
                    return None;
                }
                // SAFETY: bounds checked above; the kernel wrote a SYSTEM_PROCESS_INFORMATION
                // here, and the read is unaligned-tolerant.
                let info = unsafe {
                    std::ptr::read_unaligned(base.add(offset).cast::<SYSTEM_PROCESS_INFORMATION>())
                };
                if info.UniqueProcessId.0 as usize == pid as usize {
                    let first = offset + proc_size;
                    let n = info.NumberOfThreads as usize;
                    if first + n * thread_size > len {
                        return None;
                    }
                    let mut out = Vec::with_capacity(n);
                    for i in 0..n {
                        // SAFETY: bounds checked above. The array of threads follows the
                        // process struct; the crate's `Reserved3` is the thread's
                        // `ContextSwitches` (it sits between BasePriority and ThreadState).
                        let t = unsafe {
                            std::ptr::read_unaligned(
                                base.add(first + i * thread_size)
                                    .cast::<SYSTEM_THREAD_INFORMATION>(),
                            )
                        };
                        out.push((t.ClientId.UniqueThread.0 as usize as u32, t.Reserved3));
                    }
                    return Some(out);
                }
                if info.NextEntryOffset == 0 {
                    return None;
                }
                offset += info.NextEntryOffset as usize;
            }
        }
    }
}

/// Samples `pid` roughly every `interval` seconds for `duration` seconds (there is no warm-up:
/// the first sample is taken immediately). Returns the samples and whether sampling stopped
/// early because the process went away (or could not be opened at all).
#[cfg(windows)]
fn sample_process(pid: u32, duration: u64, interval: f64) -> (Vec<RawSample>, bool) {
    let Some(process) = win::Process::open(pid) else {
        return (Vec::new(), true);
    };
    let mut switches = win::ContextSwitches::new();
    let start = Instant::now();
    let mut samples = Vec::new();
    let mut ended_early = false;
    let mut n: u64 = 0;
    loop {
        let due = start + Duration::from_secs_f64(interval * n as f64);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let Some(c) = process.counters() else {
            ended_early = true;
            break;
        };
        samples.push(RawSample {
            elapsed: Instant::now().duration_since(start),
            cpu_ns: c.cpu_ns,
            rss_bytes: c.working_set,
            footprint_bytes: None,
            interrupt_wkups: None,
            pkg_idle_wkups: None,
            diskio_bytes: Some(c.write_bytes),
            private_bytes: Some(c.private_bytes),
            context_switches: switches.sample(pid),
        });
        n += 1;
        if Instant::now().duration_since(start).as_secs_f64() >= duration as f64 {
            break;
        }
    }
    (samples, ended_early)
}

/// For a series of `(elapsed_seconds, cumulative_value)` points, the rate (value per second)
/// over each successive window of at least `window_secs` seconds. Pure and OS-independent so
/// it can be unit tested without a real process to sample.
fn windowed_rate(points: &[(f64, u64)], window_secs: f64) -> Vec<f64> {
    let mut out = Vec::new();
    let Some(&first) = points.first() else {
        return out;
    };
    let mut start = first;
    for &p in &points[1..] {
        let wall = p.0 - start.0;
        if wall >= window_secs {
            out.push((p.1 - start.1) as f64 / wall);
            start = p;
        }
    }
    out
}

fn sorted(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v
}

// ---------------------------------------------------------------------------------------
// The report.

#[derive(Serialize)]
struct Report {
    os: String,
    arch: String,
    cpu: String,
    logical_cpus: usize,
    pid: u32,
    label: Option<String>,
    duration_s: f64,
    interval_s: f64,
    ended_early: bool,
    cpu_avg_percent: f64,
    cpu_avg_percent_of_machine: f64,
    cpu_p50_percent: f64,
    cpu_p95_percent: f64,
    cpu_max_percent: f64,
    rss_p50_mb: f64,
    rss_p95_mb: f64,
    rss_max_mb: f64,
    footprint_max_mb: Option<f64>,
    private_bytes_p50_mb: Option<f64>,
    private_bytes_max_mb: Option<f64>,
    context_switches_per_s: Option<f64>,
    context_switches_p95_per_s: Option<f64>,
    wakeups_per_s: Option<f64>,
    interrupt_wakeups_per_s: Option<f64>,
    pkg_idle_wakeups_per_s: Option<f64>,
    wakeups_p95_per_s: Option<f64>,
    disk_written_kb_per_min: Option<f64>,
    sqlite_pages_written: Option<u64>,
    sqlite_pages_per_min: Option<f64>,
    target_cpu_percent: f64,
    target_rss_mb: f64,
    target_wakeups_per_s: f64,
    promise_cpu_percent: f64,
    promise_memory_mb: f64,
    pass_internal: bool,
    pass_promise: bool,
}

#[allow(clippy::too_many_arguments)]
fn build_report(
    samples: &[RawSample],
    ended_early: bool,
    pid: u32,
    interval: f64,
    label: Option<String>,
    sqlite_pages_delta: Option<u64>,
    os: String,
    arch: String,
    cpu: String,
    logical_cpus: usize,
) -> Report {
    let first = samples.first().expect("at least one sample");
    let last = samples.last().expect("at least one sample");
    let total_wall_s = last.elapsed.as_secs_f64() - first.elapsed.as_secs_f64();

    let cpu_avg = (last.cpu_ns - first.cpu_ns) as f64 / (total_wall_s * 1e9) * 100.0;
    let cpu_points: Vec<(f64, u64)> = samples
        .iter()
        .map(|s| (s.elapsed.as_secs_f64(), s.cpu_ns))
        .collect();
    let cpu_windows = sorted(
        windowed_rate(&cpu_points, super::CPU_WINDOW_SECS as f64)
            .into_iter()
            .map(|ns_per_s| ns_per_s / 1e7)
            .collect(),
    );

    let rss_mb = sorted(
        samples
            .iter()
            .map(|s| s.rss_bytes as f64 / 1_048_576.0)
            .collect(),
    );
    let footprint_max_mb = samples
        .iter()
        .map(|s| s.footprint_bytes)
        .collect::<Option<Vec<_>>>()
        .map(|bytes| {
            bytes
                .into_iter()
                .map(|b| b as f64 / 1_048_576.0)
                .fold(0.0, f64::max)
        });

    let private_mb = samples
        .iter()
        .map(|s| s.private_bytes)
        .collect::<Option<Vec<_>>>()
        .map(|bytes| sorted(bytes.into_iter().map(|b| b as f64 / 1_048_576.0).collect()));

    // Windows' wakeup proxy: context switches, as a rate overall and its p95 over windows.
    let context_switches = samples
        .iter()
        .map(|s| s.context_switches.map(|c| (s.elapsed.as_secs_f64(), c)))
        .collect::<Option<Vec<(f64, u64)>>>()
        .map(|points| {
            let total = points[points.len() - 1].1.saturating_sub(points[0].1);
            let windows = sorted(windowed_rate(&points, super::CPU_WINDOW_SECS as f64));
            (total as f64 / total_wall_s, super::percentile(&windows, 95))
        });

    let wakeups = match (
        first.interrupt_wkups,
        first.pkg_idle_wkups,
        last.interrupt_wkups,
        last.pkg_idle_wkups,
    ) {
        (Some(fi), Some(fp), Some(li), Some(lp)) => {
            let interrupt_per_s = (li - fi) as f64 / total_wall_s;
            let pkg_idle_per_s = (lp - fp) as f64 / total_wall_s;
            // Package-idle wakeups are a subset of interrupt wakeups: never add them.
            let wk_points: Vec<(f64, u64)> = samples
                .iter()
                .map(|s| (s.elapsed.as_secs_f64(), s.interrupt_wkups.unwrap_or(0)))
                .collect();
            let wk_windows = sorted(windowed_rate(&wk_points, super::CPU_WINDOW_SECS as f64));
            Some((
                interrupt_per_s,
                pkg_idle_per_s,
                super::percentile(&wk_windows, 95),
            ))
        }
        _ => None,
    };

    let disk_written_kb_per_min = match (first.diskio_bytes, last.diskio_bytes) {
        (Some(a), Some(b)) => Some((b - a) as f64 / 1024.0 / (total_wall_s / 60.0)),
        _ => None,
    };
    let sqlite_pages_per_min = sqlite_pages_delta.map(|p| p as f64 / (total_wall_s / 60.0));

    let logical = logical_cpus.max(1);
    let rss_max = rss_mb.last().copied().unwrap_or(0.0);
    let pass_internal = cpu_avg < TARGET_CPU_PERCENT
        && rss_max < TARGET_RSS_MB
        && wakeups
            .map(|(i, _, _)| i < TARGET_WAKEUPS_PER_S)
            .unwrap_or(true);
    let pass_promise = cpu_avg < PROMISE_CPU_PERCENT && rss_max < PROMISE_MEMORY_MB;

    Report {
        os,
        arch,
        cpu,
        logical_cpus,
        pid,
        label,
        duration_s: total_wall_s,
        interval_s: interval,
        ended_early,
        cpu_avg_percent: cpu_avg,
        cpu_avg_percent_of_machine: cpu_avg / logical as f64,
        cpu_p50_percent: super::percentile(&cpu_windows, 50),
        cpu_p95_percent: super::percentile(&cpu_windows, 95),
        cpu_max_percent: cpu_windows.last().copied().unwrap_or(0.0),
        rss_p50_mb: super::percentile(&rss_mb, 50),
        rss_p95_mb: super::percentile(&rss_mb, 95),
        rss_max_mb: rss_max,
        footprint_max_mb,
        private_bytes_p50_mb: private_mb.as_ref().map(|v| super::percentile(v, 50)),
        private_bytes_max_mb: private_mb
            .as_ref()
            .map(|v| v.last().copied().unwrap_or(0.0)),
        context_switches_per_s: context_switches.map(|(r, _)| r),
        context_switches_p95_per_s: context_switches.map(|(_, p)| p),
        wakeups_per_s: wakeups.map(|(i, _, _)| i),
        interrupt_wakeups_per_s: wakeups.map(|(i, _, _)| i),
        pkg_idle_wakeups_per_s: wakeups.map(|(_, p, _)| p),
        wakeups_p95_per_s: wakeups.map(|(_, _, p95)| p95),
        disk_written_kb_per_min,
        sqlite_pages_written: sqlite_pages_delta,
        sqlite_pages_per_min,
        target_cpu_percent: TARGET_CPU_PERCENT,
        target_rss_mb: TARGET_RSS_MB,
        target_wakeups_per_s: TARGET_WAKEUPS_PER_S,
        promise_cpu_percent: PROMISE_CPU_PERCENT,
        promise_memory_mb: PROMISE_MEMORY_MB,
        pass_internal,
        pass_promise,
    }
}

fn print_report(r: &Report) {
    let label = r
        .label
        .as_deref()
        .map(|l| format!(" ({l})"))
        .unwrap_or_default();
    println!(
        "kudu-budget: attached to pid {} for {:.0} s{} on {} {} ({}, {} logical CPUs)",
        r.pid, r.duration_s, label, r.os, r.arch, r.cpu, r.logical_cpus
    );
    println!(
        "  CPU       avg {:.3}% of one core ({:.3}% of the machine); per {} s window p50 {:.3}%, p95 {:.3}%, max {:.3}%   target avg < {}% (promise < {}%)",
        r.cpu_avg_percent,
        r.cpu_avg_percent_of_machine,
        super::CPU_WINDOW_SECS,
        r.cpu_p50_percent,
        r.cpu_p95_percent,
        r.cpu_max_percent,
        r.target_cpu_percent,
        r.promise_cpu_percent,
    );
    let footprint = r
        .footprint_max_mb
        .map(|v| format!("{v:.1} MB"))
        .unwrap_or_else(|| "n/a".to_string());
    // Private bytes are only read on Windows, where the RSS fields hold the working set.
    if let (Some(p50), Some(max)) = (r.private_bytes_p50_mb, r.private_bytes_max_mb) {
        println!(
            "  memory    working set p50 {:.1} MB, p95 {:.1} MB, max {:.1} MB; private bytes p50 {:.1} MB, max {:.1} MB   target < {} MB (promise < {} MB)",
            r.rss_p50_mb, r.rss_p95_mb, r.rss_max_mb, p50, max, r.target_rss_mb, r.promise_memory_mb,
        );
    } else {
        println!(
            "  memory    RSS p50 {:.1} MB, p95 {:.1} MB, max {:.1} MB; footprint max {}   target < {} MB (promise < {} MB)",
            r.rss_p50_mb, r.rss_p95_mb, r.rss_max_mb, footprint, r.target_rss_mb, r.promise_memory_mb,
        );
    }
    match (
        r.wakeups_per_s,
        r.interrupt_wakeups_per_s,
        r.pkg_idle_wakeups_per_s,
        r.wakeups_p95_per_s,
    ) {
        (Some(w), Some(_), Some(p), Some(p95)) => println!(
            "  wakeups   {:.2}/s from interrupts (of which {:.2}/s woke the idle package); per {} s window p95 {:.2}/s   target < {}/s",
            w, p, super::CPU_WINDOW_SECS, p95, r.target_wakeups_per_s,
        ),
        _ => match (r.context_switches_per_s, r.context_switches_p95_per_s) {
            (Some(c), Some(p95)) => println!(
                "  context switches  {:.1}/s (per {} s window p95 {:.1}/s), the wakeup proxy on Windows (no target: the {}/s wakeup target is for macOS interrupt wakeups)",
                c, super::CPU_WINDOW_SECS, p95, r.target_wakeups_per_s,
            ),
            _ => println!(
                "  wakeups   n/a (not available on this platform)   target < {}/s",
                r.target_wakeups_per_s
            ),
        },
    }
    let pages = r
        .sqlite_pages_written
        .map(|p| p.to_string())
        .unwrap_or_else(|| "n/a".to_string());
    let pages_per_min = r
        .sqlite_pages_per_min
        .map(|p| format!("{p:.1} a minute"))
        .unwrap_or_else(|| "n/a".to_string());
    let disk = r
        .disk_written_kb_per_min
        .map(|d| format!("{d:.0} KB a minute"))
        .unwrap_or_else(|| "n/a".to_string());
    // Windows counts every write I/O (files and pipes), not just physical disk writes.
    let disk_label = if r.private_bytes_max_mb.is_some() {
        "I/O writes"
    } else {
        "OS physical writes"
    };
    println!(
        "  writes    SQLite {} pages ({}); {} {}",
        pages, pages_per_min, disk_label, disk
    );
    println!(
        "  verdict   internal targets {}; public promise {}",
        if r.pass_internal { "PASS" } else { "FAIL" },
        if r.pass_promise { "PASS" } else { "FAIL" },
    );
    if r.ended_early {
        println!(
            "  note      the process exited before the requested run finished; only {:.0} s were measured",
            r.duration_s
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windowed_rate_computes_rate_per_window() {
        let points: Vec<(f64, u64)> = (0..=10).map(|i| (i as f64, i as u64 * 10)).collect();
        let rates = windowed_rate(&points, 5.0);
        assert_eq!(rates.len(), 2);
        for r in rates {
            assert!((r - 10.0).abs() < 1e-9, "{r}");
        }
    }

    #[test]
    fn windowed_rate_empty_when_too_short() {
        let points: Vec<(f64, u64)> = vec![(0.0, 0), (1.0, 5)];
        assert!(windowed_rate(&points, 5.0).is_empty());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn samples_self_process_under_load() {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let burner = std::thread::spawn(move || {
            let mut x: u64 = 1;
            while !stop2.load(Ordering::Relaxed) {
                x = x.wrapping_mul(2_654_435_761).wrapping_add(1);
            }
            x
        });

        let pid = std::process::id();
        let (samples, ended_early) = sample_process(pid, 2, 0.5);
        stop.store(true, Ordering::Relaxed);
        let _ = burner.join();

        assert!(!ended_early);
        assert!(samples.len() >= 2, "{}", samples.len());
        let report = build_report(
            &samples,
            ended_early,
            pid,
            0.5,
            None,
            None,
            "test-os".into(),
            std::env::consts::ARCH.into(),
            "test-cpu".into(),
            1,
        );
        assert!(report.cpu_avg_percent > 0.0, "{}", report.cpu_avg_percent);
        assert!(report.rss_max_mb > 0.0, "{}", report.rss_max_mb);
        assert!(
            matches!(report.wakeups_per_s, Some(w) if w >= 0.0),
            "{:?}",
            report.wakeups_per_s
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn samples_self_process_under_load() {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let burner = std::thread::spawn(move || {
            let mut x: u64 = 1;
            while !stop2.load(Ordering::Relaxed) {
                x = x.wrapping_mul(2_654_435_761).wrapping_add(1);
            }
            x
        });

        let pid = std::process::id();
        let (samples, ended_early) = sample_process(pid, 2, 0.5);
        stop.store(true, Ordering::Relaxed);
        let _ = burner.join();

        assert!(!ended_early);
        assert!(samples.len() >= 2, "{}", samples.len());
        let report = build_report(
            &samples,
            ended_early,
            pid,
            0.5,
            None,
            None,
            "test-os".into(),
            std::env::consts::ARCH.into(),
            "test-cpu".into(),
            1,
        );
        assert!(report.cpu_avg_percent > 0.0, "{}", report.cpu_avg_percent);
        assert!(report.rss_max_mb > 0.0, "{}", report.rss_max_mb);
        assert!(
            matches!(report.private_bytes_max_mb, Some(p) if p > 0.0),
            "{:?}",
            report.private_bytes_max_mb
        );
        assert!(
            matches!(report.context_switches_per_s, Some(c) if c >= 0.0),
            "{:?}",
            report.context_switches_per_s
        );
        assert!(report.wakeups_per_s.is_none());
        assert!(report.footprint_max_mb.is_none());
        assert!(report.disk_written_kb_per_min.is_some());
        print_report(&report);
    }

    #[test]
    fn missing_pid_ends_early_with_no_samples() {
        let (samples, ended_early) = sample_process(0xFFFF_FFF0, 2, 0.5);
        assert!(samples.is_empty());
        assert!(ended_early);
    }

    #[test]
    fn exited_process_ends_early_with_no_samples() {
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit 0"])
            .spawn()
            .expect("spawn cmd");
        let pid = child.id();
        child.wait().unwrap();
        let (samples, ended_early) = sample_process(pid, 2, 0.5);
        assert!(samples.is_empty());
        assert!(ended_early);
    }
}
