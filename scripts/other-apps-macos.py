#!/usr/bin/env python3
"""Does the daemon make other apps heavier? Compares each app's CPU over N minutes while it is
frontmost, with the daemon running and with it stopped (booted out of launchd), in turn.

    python3 scripts/other-apps-macos.py [--minutes 5] [--label LABEL] (default: this build's label)

Apps: an Electron app (VS Code, Slack, else Claude), and a separate Chrome instance on a local
page (closed afterwards). Each app's CPU is the sum over its whole process tree (helpers and
renderers included), from `ps` CPU time. The daemon reads only shallow attributes of the
focused window and nothing at all from browsers, so the difference should be noise; a heavier
app would point at its accessibility mode being switched on (Chrome and Electron build their
whole accessibility tree when an assistive app asks deeply).

Switching pauses while someone is using the Mac. Prints a table and writes JSON next to it.
"""
import json, os, re, subprocess, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN_PATH = os.path.join(ROOT, "target/release/kudu")
if not os.path.exists(BIN_PATH):
    subprocess.run(["cargo", "build", "--release", "-q", "-p", "kudu-cli"], cwd=ROOT, check=True)
B = json.loads(subprocess.run([BIN_PATH, "brand", "--json"], capture_output=True, text=True, check=True).stdout)

MIN = 5.0
LABEL = B["LAUNCHD_LABEL"]
args = sys.argv[1:]
if "--minutes" in args:
    MIN = float(args[args.index("--minutes") + 1])
if "--label" in args:
    LABEL = args[args.index("--label") + 1]
OUT = os.environ.get(B["ENV_PREFIX"] + "BUDGET_OUT", "target")
UID = os.getuid()
PLIST = os.path.expanduser(f"~/Library/LaunchAgents/{LABEL}.plist")


def sh(*cmd, check=False):
    return subprocess.run(cmd, capture_output=True, text=True, check=check)


def hid_idle():
    out = sh("ioreg", "-c", "IOHIDSystem").stdout
    m = re.search(r'"HIDIdleTime" = (\d+)', out)
    return int(m.group(1)) / 1e9 if m else 0


def activate_pid(pid):
    sh("osascript", "-l", "JavaScript", "-e",
       f"ObjC.import('AppKit'); var a = $.NSRunningApplication.runningApplicationWithProcessIdentifier({pid}); if (a) {{ a.activateWithOptions(2) }}")


def tree_cpu(match):
    """Total CPU seconds of every process whose command line contains `match`."""
    total = 0.0
    for line in sh("ps", "-axo", "time=,command=").stdout.splitlines():
        t, _, cmd = line.strip().partition(" ")
        if match in cmd:
            parts = [float(x) for x in re.split("[:]", t)]
            secs = 0.0
            for p in parts:
                secs = secs * 60 + p
            total += secs
    return total


def daemon(running):
    if running:
        sh("launchctl", "bootstrap", f"gui/{UID}", PLIST)
    else:
        sh("launchctl", "bootout", f"gui/{UID}/{LABEL}")
    time.sleep(3)


def measure(name, pid, match):
    """Keeps `pid` frontmost for MIN minutes (pausing while someone uses the Mac) and returns
    its tree's CPU as % of one core."""
    activate_pid(pid)
    time.sleep(2)
    c0, t0 = tree_cpu(match), time.time()
    paused = 0.0
    while time.time() - t0 < MIN * 60:
        if hid_idle() < 180:
            paused += 10
            time.sleep(10)
            continue
        activate_pid(pid)
        time.sleep(10)
    c1, t1 = tree_cpu(match), time.time()
    return {"app": name, "cpu_percent": (c1 - c0) / (t1 - t0) * 100, "seconds": t1 - t0, "paused_s": paused}


def main():
    if not os.path.exists(PLIST):
        sys.exit(f"no login item {LABEL}: install the daemon first")
    front = sh("lsappinfo", "front").stdout.strip()
    apps = []
    for name, path in [("VS Code", "/Applications/Visual Studio Code.app"), ("Slack", "/Applications/Slack.app"), ("Claude (Electron)", "/Applications/Claude.app")]:
        if os.path.isdir(path):
            out = sh("pgrep", "-f", f"{path}/Contents/MacOS/").stdout.split()
            if out:
                apps.append((name, int(out[0]), f"{os.path.basename(path)}/Contents"))
                break
    scratch = tempfile.mkdtemp(prefix=f"{B['BIN']}-other-apps.")
    chrome_pid = None
    if os.path.isdir("/Applications/Google Chrome.app"):
        with open(f"{scratch}/page.html", "w") as f:
            f.write("<!doctype html><title>other-apps page</title><h1>left open</h1>")
        sh("open", "-g", "-n", "-a", "Google Chrome", "--args", f"--user-data-dir={scratch}/profile",
           "--no-first-run", "--no-default-browser-check", "--disable-sync", f"file://{scratch}/page.html")
        time.sleep(8)
        # Chrome brings its new window forward even with `open -g`: give the focus back.
        m = re.search(r'"(.*?)"', sh("lsappinfo", "info", "-only", "bundleid", front).stdout)
        if m:
            sh("osascript", "-l", "JavaScript", "-e", f"ObjC.import('AppKit'); var a = $.NSRunningApplication.runningApplicationsWithBundleIdentifier('{m.group(1)}'); if (a.count > 0) {{ a.objectAtIndex(0).activateWithOptions(2) }}")
        out = sh("pgrep", "-f", f"MacOS/Google Chrome --user-data-dir={scratch}/profile").stdout.split()
        if out:
            chrome_pid = int(out[0])
            apps.append(("Chrome (test instance)", chrome_pid, f"--user-data-dir={scratch}/profile"))
    results = []
    try:
        for name, pid, match in apps:
            for running in (True, False):
                daemon(running)
                r = measure(name, pid, match)
                r["daemon"] = "running" if running else "stopped"
                results.append(r)
                print(f"{name:<24} daemon {r['daemon']:<8} {r['cpu_percent']:7.2f}% of one core over {r['seconds']:.0f} s (paused {r['paused_s']:.0f} s)", flush=True)
    finally:
        daemon(True)
        if chrome_pid:
            os.kill(chrome_pid, 15)
            time.sleep(3)
        sh("rm", "-rf", scratch)
        m = re.search(r'"(.*?)"', sh("lsappinfo", "info", "-only", "bundleid", front).stdout)
        if m:
            sh("osascript", "-l", "JavaScript", "-e", f"ObjC.import('AppKit'); var a = $.NSRunningApplication.runningApplicationsWithBundleIdentifier('{m.group(1)}'); if (a.count > 0) {{ a.objectAtIndex(0).activateWithOptions(2) }}")
    os.makedirs(OUT, exist_ok=True)
    with open(os.path.join(OUT, "other-apps.json"), "w") as f:
        json.dump(results, f, indent=2)


if __name__ == "__main__":
    main()
