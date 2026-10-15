//! When the model may run (docs/CONTEXTS.md, "When it runs"): the daemon's automatic job only
//! on mains power; a job someone starts by hand also on battery, but never below
//! [`BATTERY_MIN_PERCENT`]. Rules never need power: they always run.

/// Below this battery level the model never runs, whoever asks.
pub const BATTERY_MIN_PERCENT: u8 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    /// Mains power (or a machine with no battery).
    Ac,
    Battery {
        percent: u8,
    },
    /// The OS didn't say.
    Unknown,
}

/// Who started the job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The daemon, while the person is away.
    Auto,
    /// The person, from the CLI (`classify`, `label`, `eval`).
    Manual,
}

/// Whether the model may run now, and if not, why not.
pub fn may_run(trigger: Trigger, power: Power, battery_min: u8) -> Result<(), String> {
    match (trigger, power) {
        (_, Power::Ac) => Ok(()),
        (Trigger::Auto, Power::Battery { .. }) => {
            Err("on battery: the automatic job waits for mains power".into())
        }
        (Trigger::Auto, Power::Unknown) => {
            Err("the power source is unknown: the automatic job waits".into())
        }
        (Trigger::Manual, Power::Battery { percent }) if percent < battery_min => Err(format!(
            "the battery is at {percent}%, under {battery_min}%: the model doesn't run (rules still do)"
        )),
        (Trigger::Manual, _) => Ok(()),
    }
}

/// Reads the power source from `pmset -g batt`'s output (macOS).
pub fn parse_pmset(out: &str) -> Power {
    let percent = out
        .split(|c: char| c.is_whitespace() || c == ';')
        .find_map(|w| w.strip_suffix('%').and_then(|n| n.parse::<u8>().ok()));
    if out.contains("'AC Power'") {
        Power::Ac
    } else if out.contains("'Battery Power'") {
        match percent {
            Some(percent) => Power::Battery { percent },
            None => Power::Unknown,
        }
    } else {
        Power::Unknown
    }
}

/// Tests only: `ac` or `battery:NN` in `KUDU_TEST_POWER` stands for the OS's answer, so the
/// battery rule can be tested end to end on a machine that is plugged in.
pub fn from_test_env() -> Option<Power> {
    let v = std::env::var(kudu_brand::env_var("TEST_POWER")).ok()?;
    match v.as_str() {
        "ac" => Some(Power::Ac),
        other => other
            .strip_prefix("battery:")
            .and_then(|n| n.parse().ok())
            .map(|percent| Power::Battery { percent }),
    }
}

/// The power source now.
pub fn current() -> Power {
    if let Some(p) = from_test_env() {
        return p;
    }
    #[cfg(target_os = "macos")]
    {
        match std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "batt"])
            .output()
        {
            Ok(o) if o.status.success() => parse_pmset(&String::from_utf8_lossy(&o.stdout)),
            _ => Power::Unknown,
        }
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut s = SYSTEM_POWER_STATUS::default();
        // SAFETY: `s` is a valid, writable SYSTEM_POWER_STATUS for the call's duration.
        if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
            return Power::Unknown;
        }
        // 128: no system battery (a desktop).
        if s.ACLineStatus == 1 || s.BatteryFlag == 128 {
            Power::Ac
        } else if s.ACLineStatus == 0 && s.BatteryLifePercent <= 100 {
            Power::Battery {
                percent: s.BatteryLifePercent,
            }
        } else {
            Power::Unknown
        }
    }
    #[cfg(target_os = "linux")]
    {
        linux_power(std::path::Path::new("/sys/class/power_supply"))
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        Power::Unknown
    }
}

/// Linux: mains if any `Mains` supply is online, or there is no battery at all.
#[cfg(target_os = "linux")]
fn linux_power(dir: &std::path::Path) -> Power {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Power::Unknown;
    };
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let mut battery = None;
    let mut mains_online = false;
    for e in entries.flatten() {
        let p = e.path();
        match read(p.join("type")).trim() {
            "Mains" => mains_online |= read(p.join("online")).trim() == "1",
            "Battery" => battery = read(p.join("capacity")).trim().parse::<u8>().ok(),
            _ => {}
        }
    }
    match (mains_online, battery) {
        (true, _) | (false, None) => Power::Ac,
        (false, Some(percent)) => Power::Battery { percent },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_automatic_job_runs_only_on_mains() {
        assert!(may_run(Trigger::Auto, Power::Ac, 50).is_ok());
        assert!(may_run(Trigger::Auto, Power::Battery { percent: 100 }, 50).is_err());
        assert!(may_run(Trigger::Auto, Power::Unknown, 50).is_err());
    }

    #[test]
    fn never_on_battery_below_the_threshold() {
        assert!(may_run(Trigger::Manual, Power::Battery { percent: 49 }, 50).is_err());
        assert!(may_run(Trigger::Manual, Power::Battery { percent: 0 }, 50).is_err());
        assert!(may_run(Trigger::Manual, Power::Battery { percent: 50 }, 50).is_ok());
        assert!(may_run(Trigger::Manual, Power::Battery { percent: 80 }, 50).is_ok());
        assert!(may_run(Trigger::Manual, Power::Ac, 50).is_ok());
        assert!(may_run(Trigger::Manual, Power::Unknown, 50).is_ok());
    }

    #[test]
    fn pmset_output() {
        let ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=7602275)\t100%; charged; 0:00 remaining present: true\n";
        assert_eq!(parse_pmset(ac), Power::Ac);
        let batt = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=7602275)\t43%; discharging; 2:10 remaining present: true\n";
        assert_eq!(parse_pmset(batt), Power::Battery { percent: 43 });
        assert_eq!(parse_pmset(""), Power::Unknown);
    }
}
